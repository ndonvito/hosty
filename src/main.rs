mod api;
mod auth;
mod backups;
mod build;
mod certs;
mod cloudflare;
mod compose;
mod copies;
mod config;
mod cron;
mod crypto;
mod databases;
mod db;
mod deploy;
mod disk;
mod docker;
mod git;
mod harden;
mod monitor;
mod net;
mod notify;
mod previews;
mod proxy;
mod s3;
mod scheduler;
mod services;
mod shield;
mod stats;
mod upgrade;
mod watch;

use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, Weak, atomic::AtomicUsize},
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

type Live = HashMap<String, (String, Arc<AtomicUsize>)>;
/// (state, error, time) of the last restore of a database or volume.
type Restores = HashMap<String, (&'static str, String, i64)>;

/// Everything the parts of hosty share.
pub struct Ctx {
    pub me: Weak<Ctx>,
    pub cfg: config::Config,
    pub db: db::Db,
    pub crypto: crypto::Crypto,
    pub docker: Arc<dyn docker::Engine>,
    pub routes: proxy::Routes,
    pub http: proxy::HttpClient,
    pub web: reqwest::Client,
    pub certs: Arc<certs::CertStore>,
    pub shield: Arc<shield::Shield>,
    /// The same for the panel. Kept apart, so a ban on a site never locks the owner out.
    pub gate: Arc<shield::Shield>,
    pub watch: watch::Watch,
    pub stats: stats::Stats,
    pub copies: copies::Copies,
    pub logins: auth::LoginGuard,
    /// Password hashing needs 19 MB each time, so only a few run at once.
    pub hashing: tokio::sync::Semaphore,
    pub build_slot: tokio::sync::Semaphore,
    pub backup_slot: tokio::sync::Semaphore,
    /// One permit for each open connection.
    pub connections: Arc<tokio::sync::Semaphore>,
    pub stopping: CancellationToken,
    pub started: std::time::Instant,
    pub route_turn: tokio::sync::Mutex<()>,
    pub deploy_wake: Notify,
    pub cert_wake: Notify,
    pub router: OnceLock<axum::Router>,
    running: Mutex<HashMap<String, CancellationToken>>,
    live: Mutex<Live>,
    acme_tokens: Mutex<HashMap<String, String>>,
    /// Main process of every running app.
    pids: Mutex<HashMap<String, i64>>,
    restores: Mutex<Restores>,
    database_turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}
const MAX_CONNECTIONS: usize = 10_000;

impl Ctx {
    pub fn new(cfg: config::Config, docker: Arc<dyn docker::Engine>) -> Result<Arc<Self>> {
        std::fs::create_dir_all(cfg.data_dir.join("logs"))
            .with_context(|| format!("cannot create {}", cfg.data_dir.display()))?;
        let db = db::Db::open(&cfg.db_path())?;
        let crypto = crypto::Crypto::load_or_create(&cfg.key_file)?;
        let web = reqwest::Client::builder()
            .user_agent(concat!("hosty/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let certs = Arc::new(certs::CertStore::new(&cfg.public_ip)?);
        Ok(Arc::new_cyclic(|me| Self {
            me: me.clone(),
            db,
            crypto,
            docker,
            routes: Default::default(),
            http: proxy::client(),
            web,
            certs,
            stats: Default::default(),
            copies: copies::Copies::new(&cfg.data_dir),
            shield: Arc::new(shield::Shield::new()),
            gate: Arc::new(shield::Shield::new()),
            watch: Default::default(),
            logins: Default::default(),
            hashing: tokio::sync::Semaphore::new(2),
            build_slot: tokio::sync::Semaphore::new(1),
            backup_slot: tokio::sync::Semaphore::new(1),
            connections: Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS)),
            stopping: CancellationToken::new(),
            started: std::time::Instant::now(),
            route_turn: Default::default(),
            deploy_wake: Notify::new(),
            cert_wake: Notify::new(),
            router: OnceLock::new(),
            running: Default::default(),
            live: Default::default(),
            acme_tokens: Default::default(),
            pids: Default::default(),
            restores: Default::default(),
            database_turns: Default::default(),
            cfg,
        }))
    }
    pub fn pids(&self) -> MutexGuard<'_, HashMap<String, i64>> {
        self.pids.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn restores(&self) -> MutexGuard<'_, Restores> {
        self.restores.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Held while a database's container is created or deleted.
    pub fn database_turn(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut all = self.database_turns.lock().unwrap_or_else(|e| e.into_inner());
        all.entry(id.to_owned()).or_default().clone()
    }
    pub fn running(&self) -> MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn acme_tokens(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.acme_tokens.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// ring builds on every platform we target without extra tools.
#[allow(deprecated)]
pub fn tls_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

const HELP: &str = "hosty: a small PaaS for one server

  hosty serve                     run the server (systemd does this)
  hosty reset-password <email>    set a new random password and turn off 2FA
  hosty doctor                    check the installation

  hosty upgrade [file]            install the newest version, or a downloaded one;
                                  saves a restore point first
  hosty restore-points            list the restore points
  hosty restore [id]              go back to a restore point, or to the newest
  hosty restore-backup <file>     put a backup of hosty itself on this server

  hosty version";

fn main() -> Result<()> {
    _ = tls_provider().install_default();
    let filter = tracing_subscriber::EnvFilter::try_from_env("HOSTY_LOG").unwrap_or_else(|_| "info".into());
    // The journal adds its own timestamps.
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).without_time().with_ansi(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(unix)]
    if matches!(args.first().map(String::as_str), Some("reset-password" | "doctor" | "upgrade" | "restore-points" | "restore" | "restore-backup")) {
        // SAFETY: this only asks for a number.
        anyhow::ensure!(unsafe { libc::geteuid() } == 0, "run this with sudo");
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)))
        .enable_all()
        .build()?;
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["serve"] => rt.block_on(serve()),
        ["reset-password", email] => rt.block_on(reset_password(email.to_owned())),
        ["doctor"] => rt.block_on(doctor()),
        ["snapshot", to] => upgrade::snapshot(&config::Config::load()?, Path::new(to)),
        ["upgrade"] => rt.block_on(upgrade::from_terminal(None)),
        ["upgrade", file] => rt.block_on(upgrade::from_terminal(Some(PathBuf::from(file)))),
        ["restore-points"] => upgrade::script(&["list"]),
        ["restore"] => upgrade::script(&["restore"]),
        ["restore", id] => upgrade::script(&["restore", id]),
        ["restore-backup", file] => upgrade::restore_backup(Path::new(file)),
        ["version" | "--version"] => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}

async fn serve() -> Result<()> {
    let ctx = Ctx::new(config::Config::load()?, Arc::new(docker::RealDocker::connect()?))?;
    _ = ctx.router.set(api::router(ctx.clone()));
    api::ensure_setup_token(&ctx).await?;
    if let Some(l) = ctx.db.setting("shield_lists").await? {
        let l = serde_json::from_str(&l)?;
        ctx.shield.set_lists(&l);
        ctx.gate.set_lists(&l);
    }
    upgrade::check_key(&ctx).await?;
    ctx.certs.reload(&ctx).await?;
    scheduler::recover(&ctx).await?;
    if let Err(e) = backups::recover(&ctx).await {
        tracing::error!("cannot clean up after interrupted backups: {e:#}");
    }
    // Know the routes before accepting visitors.
    if let Err(e) = deploy::recover(&ctx).await {
        tracing::error!("cannot check running apps: {e:#}");
        deploy::refresh_routes(&ctx).await?;
    }
    if let Err(e) = databases::recover(&ctx).await {
        tracing::error!("cannot check the databases: {e:#}");
    }
    for (entry, l) in proxy::listeners(&ctx)? {
        tracing::info!("listening on {}", l.local_addr()?);
        tokio::spawn(proxy::serve(ctx.clone(), entry, l));
    }
    tokio::spawn(deploy::worker(ctx.clone()));
    tokio::spawn(deploy::watch(ctx.clone()));
    tokio::spawn(certs::run(ctx.clone()));
    tokio::spawn(scheduler::run(ctx.clone()));
    tokio::spawn(watch::run(ctx.clone()));

    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    tracing::info!("stopping");
    // Kill running build commands; apps keep running on their own.
    for t in ctx.running().values() {
        t.cancel();
    }
    // New visitors already wait for the next start; finish the requests of the
    // current ones. Live updates never end, so there is a limit.
    ctx.stopping.cancel();
    let done = ctx.connections.acquire_many(MAX_CONNECTIONS as u32);
    _ = tokio::time::timeout(Duration::from_secs(5), done).await;
    watch::flush(&ctx).await?;
    ctx.stats.flush(&ctx).await
}

async fn reset_password(email: String) -> Result<()> {
    let db = db::Db::open(&config::Config::load()?.db_path())?;
    let password = crypto::token()[..20].to_owned();
    let hash = auth::hash_password(&password)?;
    let e = email.clone();
    let n = db
        .write(move |c| {
            c.execute(
                "DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE email=?)",
                [&e],
            )?;
            c.execute("DELETE FROM api_tokens WHERE user_id IN (SELECT id FROM users WHERE email=?)", [&e])?;
            Ok(c.execute("UPDATE users SET password_hash=?,totp_secret=NULL WHERE email=?", [&hash, &e])?)
        })
        .await?;
    anyhow::ensure!(n == 1, "there is no user {email}");
    watch::note(&db, &watch::ACCOUNT, &Default::default(), &email, "password reset in the terminal, two-factor login off").await?;
    println!("New password for {email}: {password}\nTwo-factor login is off. Change both in the panel.");
    Ok(())
}

async fn doctor() -> Result<()> {
    let cfg = config::Config::load()?;
    let mut bad = false;
    let mut report = |name: &str, r: Result<String>| match r {
        Ok(s) => println!("ok    {name}: {s}"),
        Err(e) => {
            bad = true;
            println!("FAIL  {name}: {e:#}");
        }
    };
    report("database", db::Db::open(&cfg.db_path()).map(|_| cfg.db_path().display().to_string()));
    report(
        "master key",
        std::fs::metadata(&cfg.key_file)
            .map(|_| cfg.key_file.display().to_string())
            .context("missing"),
    );
    let d = match docker::RealDocker::connect() {
        Ok(d) => docker::Engine::ping(&d).await,
        Err(e) => Err(e),
    };
    report("docker", d);
    for (bin, args) in [("git", &["--version"][..]), ("docker", &["buildx", "version"]), ("docker", &["compose", "version"]), ("railpack", &["--version"])] {
        let out = tokio::process::Command::new(bin).args(args).output().await;
        report(
            &format!("{bin} {}", args[0].trim_start_matches('-')),
            out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).context("not installed"),
        );
    }
    anyhow::ensure!(!bad, "some checks failed");
    Ok(())
}
