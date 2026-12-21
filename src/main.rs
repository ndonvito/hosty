mod api;
mod auth;
mod build;
mod certs;
mod config;
mod crypto;
mod db;
mod deploy;
mod docker;
mod git;
mod monitor;
mod net;
mod proxy;
mod shield;

use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, OnceLock, atomic::AtomicUsize},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

type Live = HashMap<String, (String, Arc<AtomicUsize>)>;

/// Everything the parts of hosty share.
pub struct Ctx {
    pub cfg: config::Config,
    pub db: db::Db,
    pub crypto: crypto::Crypto,
    pub docker: Arc<dyn docker::Engine>,
    pub routes: proxy::Routes,
    pub http: proxy::HttpClient,
    pub web: reqwest::Client,
    pub certs: Arc<certs::CertStore>,
    pub shield: Arc<shield::Shield>,
    pub logins: auth::LoginGuard,
    /// Password hashing needs 19 MB each time, so only a few run at once.
    pub hashing: tokio::sync::Semaphore,
    pub build_slot: tokio::sync::Semaphore,
    pub route_turn: tokio::sync::Mutex<()>,
    pub deploy_wake: Notify,
    pub cert_wake: Notify,
    pub router: OnceLock<axum::Router>,
    running: Mutex<HashMap<String, CancellationToken>>,
    live: Mutex<Live>,
    acme_tokens: Mutex<HashMap<String, String>>,
}

impl Ctx {
    pub fn new(cfg: config::Config, docker: Arc<dyn docker::Engine>) -> Result<Self> {
        std::fs::create_dir_all(cfg.data_dir.join("logs"))
            .with_context(|| format!("cannot create {}", cfg.data_dir.display()))?;
        Ok(Self {
            db: db::Db::open(&cfg.db_path())?,
            crypto: crypto::Crypto::load_or_create(&cfg.key_file)?,
            docker,
            routes: Default::default(),
            http: proxy::client(),
            web: reqwest::Client::builder()
                .user_agent(concat!("hosty/", env!("CARGO_PKG_VERSION")))
                .timeout(std::time::Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            certs: Arc::new(certs::CertStore::new(&cfg.public_ip)?),
            shield: Arc::new(shield::Shield::new()),
            logins: Default::default(),
            hashing: tokio::sync::Semaphore::new(2),
            build_slot: tokio::sync::Semaphore::new(1),
            route_turn: Default::default(),
            deploy_wake: Notify::new(),
            cert_wake: Notify::new(),
            router: OnceLock::new(),
            running: Default::default(),
            live: Default::default(),
            acme_tokens: Default::default(),
            cfg,
        })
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
  hosty version";

fn main() -> Result<()> {
    _ = tls_provider().install_default();
    let filter = tracing_subscriber::EnvFilter::try_from_env("HOSTY_LOG").unwrap_or_else(|_| "info".into());
    // The journal adds its own timestamps.
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).without_time().with_ansi(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)))
        .enable_all()
        .build()?;
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["serve"] => rt.block_on(serve()),
        ["reset-password", email] => rt.block_on(reset_password(email.to_owned())),
        ["doctor"] => rt.block_on(doctor()),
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
    let ctx = Arc::new(Ctx::new(config::Config::load()?, Arc::new(docker::RealDocker::connect()?))?);
    _ = ctx.router.set(api::router(ctx.clone()));
    api::ensure_setup_token(&ctx).await?;
    if let Some(l) = ctx.db.setting("shield_lists").await? {
        ctx.shield.set_lists(&serde_json::from_str(&l)?);
    }
    ctx.certs.reload(&ctx).await?;
    // Know the routes before accepting visitors.
    if let Err(e) = deploy::recover(&ctx).await {
        tracing::error!("cannot check running apps: {e:#}");
        deploy::refresh_routes(&ctx).await?;
    }
    for (entry, l) in proxy::listeners(&ctx)? {
        tracing::info!("listening on {}", l.local_addr()?);
        tokio::spawn(proxy::serve(ctx.clone(), entry, l));
    }
    tokio::spawn(deploy::worker(ctx.clone()));
    tokio::spawn(deploy::watch(ctx.clone()));
    tokio::spawn(certs::run(ctx.clone()));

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
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    Ok(())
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
            Ok(c.execute("UPDATE users SET password_hash=?,totp_secret=NULL WHERE email=?", [&hash, &e])?)
        })
        .await?;
    anyhow::ensure!(n == 1, "there is no user {email}");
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
