//! The deploy pipeline: queue, build, start, health check, switch, clean up.
use crate::{
    Ctx,
    build::{self, Log},
    cloudflare, compose, crypto,
    db::{self, now},
    docker::RunSpec,
    git,
    notify::{self, About, Event, Level},
    proxy::{self, AppRoute, Route, Target},
    shield::Preset,
};
use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const KEEP_IMAGES: usize = 3;
/// Reason for a deployment that reuses the live image with changed settings.
pub const APPLY: &str = "settings";

#[derive(Clone, Debug, Serialize, Default)]
pub struct App {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub slug: String,
    pub source_kind: String,
    pub repo_url: String,
    #[serde(skip)]
    pub repo_id: Option<i64>,
    pub source_id: Option<String>,
    pub branch: String,
    pub image: String,
    pub build_type: String,
    pub root_dir: String,
    pub dockerfile: String,
    pub static_dir: String,
    pub build_cmd: String,
    pub start_cmd: String,
    pub port: Option<u16>,
    pub health_path: String,
    pub health_timeout: u64,
    pub auto_deploy: bool,
    pub watch_paths: String,
    pub cpu_limit: Option<f64>,
    /// Send a message when it uses this much of the disk.
    pub disk_warn_mb: Option<i64>,
    /// Bytes, measured every hour.
    pub disk_used: Option<i64>,
    pub mem_limit_mb: Option<i64>,
    pub shield: String,
    pub strategy: String,
    #[serde(skip)]
    pub compose: String,
    pub service: String,
    pub previews: bool,
    /// Show visitors a saved copy while the app does not answer.
    pub offline_copy: bool,
    pub parent_id: Option<String>,
    pub pr: Option<i64>,
    pub desired: String,
    pub container_id: Option<String>,
    pub live_port: Option<u16>,
    pub live_deployment: Option<String>,
    /// Goes up when somebody clears the build cache.
    #[serde(skip)]
    pub cache_epoch: i64,
    /// The last one that a build finished with.
    #[serde(skip)]
    pub cache_built: i64,
    #[serde(skip)]
    pub webhook_secret: String,
}
impl App {
    pub fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            project_id: r.get("project_id")?,
            name: r.get("name")?,
            slug: r.get("slug")?,
            source_kind: r.get("source_kind")?,
            repo_url: r.get("repo_url")?,
            repo_id: r.get("repo_id")?,
            source_id: r.get("source_id")?,
            branch: r.get("branch")?,
            image: r.get("image")?,
            build_type: r.get("build_type")?,
            root_dir: r.get("root_dir")?,
            dockerfile: r.get("dockerfile")?,
            static_dir: r.get("static_dir")?,
            build_cmd: r.get("build_cmd")?,
            start_cmd: r.get("start_cmd")?,
            port: r.get("port")?,
            health_path: r.get("health_path")?,
            health_timeout: r.get("health_timeout")?,
            auto_deploy: r.get("auto_deploy")?,
            watch_paths: r.get("watch_paths")?,
            cpu_limit: r.get("cpu_limit")?,
            disk_warn_mb: r.get("disk_warn_mb")?,
            disk_used: r.get("disk_used")?,
            mem_limit_mb: r.get("mem_limit_mb")?,
            shield: r.get("shield")?,
            strategy: r.get("strategy")?,
            compose: r.get("compose")?,
            service: r.get("service")?,
            previews: r.get("previews")?,
            offline_copy: r.get("offline_copy")?,
            parent_id: r.get("parent_id")?,
            pr: r.get("pr")?,
            desired: r.get("desired")?,
            container_id: r.get("container_id")?,
            live_port: r.get("live_port")?,
            live_deployment: r.get("live_deployment")?,
            cache_epoch: r.get("cache_epoch")?,
            cache_built: r.get("cache_built")?,
            webhook_secret: r.get("webhook_secret")?,
        })
    }
    pub fn get(c: &Connection, id: &str) -> Result<Option<Self>> {
        Ok(c.query_row("SELECT * FROM apps WHERE id=?", [id], Self::from_row).optional()?)
    }
}

/// What a container was started with, kept so a rollback restores it exactly.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Snapshot {
    env: BTreeMap<String, String>,
    start_cmd: String,
    port: Option<u16>,
    health_path: String,
}

pub async fn env(ctx: &Ctx, app: &str) -> Result<BTreeMap<String, String>> {
    let id = app.to_owned();
    let rows: Vec<(String, String)> = ctx
        .db
        .read(move |c| db::rows(c, "SELECT key,value FROM env_vars WHERE app_id=?", [id], |r| Ok((r.get(0)?, r.get(1)?))))
        .await?;
    rows.into_iter()
        .map(|(k, v)| Ok((k.clone(), ctx.crypto.decrypt(&format!("env:{app}:{k}"), &v)?)))
        .collect()
}

/// Queues a deployment. An older one still waiting for the same app is replaced.
pub async fn enqueue(ctx: &Ctx, app: &str, reason: &str, rollback_of: Option<String>) -> Result<String> {
    let (id, app, reason) = (crypto::id(), app.to_owned(), reason.to_owned());
    let out = id.clone();
    ctx.db
        .write(move |c| {
            c.execute(
                "UPDATE deployments SET status='canceled',error='replaced by a newer deployment',finished_at=? WHERE app_id=? AND status='queued'",
                params![now(), app],
            )?;
            c.execute(
                "INSERT INTO deployments(id,app_id,status,reason,rollback_of,created_at) VALUES (?,?,'queued',?,?,?)",
                params![id, app, reason, rollback_of, now()],
            )?;
            Ok(())
        })
        .await?;
    ctx.deploy_wake.notify_one();
    Ok(out)
}

/// Makes the next build start from nothing. It stays asked for until a build
/// succeeds, also when a push replaces the deployment that wanted it.
pub async fn clear_cache(ctx: &Ctx, app: &str) -> Result<()> {
    let id = app.to_owned();
    ctx.db.write(move |c| Ok(c.execute("UPDATE apps SET cache_epoch=cache_epoch+1 WHERE id=?", [id])?)).await?;
    Ok(())
}
/// A cleared cache is a new one for tools that keep files between builds.
fn cache_key(app: &App) -> String {
    if app.cache_epoch == 0 { app.id.clone() } else { format!("{}-{}", app.id, app.cache_epoch) }
}
async fn cache_ready(ctx: &Ctx, app: &App) -> Result<()> {
    let (id, n) = (app.id.clone(), app.cache_epoch);
    ctx.db.write(move |c| Ok(c.execute("UPDATE apps SET cache_built=? WHERE id=?", params![n, id])?)).await?;
    Ok(())
}

pub async fn cancel(ctx: &Ctx, deployment: &str) -> Result<()> {
    if let Some(t) = ctx.running().get(deployment) {
        t.cancel();
        return Ok(());
    }
    let id = deployment.to_owned();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE deployments SET status='canceled',finished_at=? WHERE id=? AND status='queued'", params![now(), id])?;
            Ok(())
        })
        .await
}

/// Starts queued deployments: one at a time per app. Builds additionally share
/// one slot, so a rollback never waits behind another app's build.
pub async fn worker(ctx: Arc<Ctx>) {
    loop {
        let next = ctx
            .db
            .write(|c| {
                let id: Option<(String, String)> = c
                    .query_row(
                        "SELECT id,app_id FROM deployments d WHERE status='queued' AND NOT EXISTS
                         (SELECT 1 FROM deployments r WHERE r.app_id=d.app_id AND r.status='running')
                         ORDER BY created_at LIMIT 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((id, _)) = &id {
                    c.execute("UPDATE deployments SET status='running',started_at=? WHERE id=?", params![now(), id])?;
                }
                Ok(id)
            })
            .await;
        match next {
            Ok(Some((id, app))) => {
                let token = CancellationToken::new();
                ctx.running().insert(id.clone(), token.clone());
                let ctx = ctx.clone();
                tokio::spawn(async move {
                    // A separate task, so that a panic still ends in "failed".
                    let (c2, i2, a2) = (ctx.clone(), id.clone(), app.clone());
                    if let Err(e) = tokio::spawn(async move { execute(&c2, &i2, &a2, &token).await }).await {
                        notify::send(&ctx, Event::DeployFailed, Level::Bad, About::App(app), "A deployment failed", &format!("internal error: {e}"));
                        _ = finish(&ctx, &id, "failed", &format!("internal error: {e}"), "").await;
                    }
                    ctx.running().remove(&id);
                    ctx.deploy_wake.notify_one();
                });
            }
            Ok(None) => {
                tokio::select! {
                    () = ctx.deploy_wake.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(60)) => {}
                }
            }
            Err(e) => {
                tracing::error!("cannot read the deploy queue: {e:#}");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

async fn finish(ctx: &Ctx, id: &str, status: &'static str, error: &str, hint: &str) -> Result<()> {
    let (id, error, hint) = (id.to_owned(), error.to_owned(), hint.to_owned());
    ctx.db
        .write(move |c| {
            c.execute(
                "UPDATE deployments SET status=?,error=?,hint=?,finished_at=? WHERE id=?",
                params![status, error, hint, now(), id],
            )?;
            Ok(())
        })
        .await
}
async fn step(ctx: &Ctx, id: &str, name: &'static str) -> Result<()> {
    let id = id.to_owned();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE deployments SET step=? WHERE id=?", params![name, id])?;
            Ok(())
        })
        .await
}

async fn execute(ctx: &Arc<Ctx>, id: &str, app_id: &str, cancel: &CancellationToken) {
    let path = ctx.cfg.log_path(id);
    let work = ctx.cfg.data_dir.join("builds").join(id);
    let about = async || {
        let i = id.to_owned();
        let q = "SELECT a.name,d.reason,a.branch,d.commit_msg,substr(d.commit_sha,1,7),d.started_at FROM deployments d JOIN apps a ON a.id=d.app_id WHERE d.id=?";
        let r = ctx.db.read(move |c| Ok(c.query_row(q, [i], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).optional()?)).await;
        r.ok().flatten()
    };
    let tell = |event, level, title: String, text: &str| notify::send(ctx, event, level, About::App(app_id.to_owned()), &title, text);
    type Facts = (String, String, String, String, String, i64);
    if let Some((name, reason, branch, ..)) = about().await as Option<Facts> {
        let why = match reason.as_str() {
            "push" => format!("After a push to {branch}"),
            "manual" => "Started by hand".into(),
            "rollback" => "Going back to an earlier version".into(),
            APPLY => "With new settings".into(),
            "pull request" => format!("For a pull request from {branch}"),
            _ => String::new(),
        };
        tell(Event::DeployStarted, Level::Info, format!("Deploying {name}"), &why);
    }
    let result = async {
        let log = Log::create(&path).await?;
        let r = pipeline(ctx, id, app_id, &work, &log, cancel).await;
        match &r {
            Ok(()) => log.step("Live").await,
            Err(e) => log.step(&format!("Stopped: {e:#}")).await,
        }
        r
    }
    .await;
    _ = tokio::fs::remove_dir_all(&work).await;
    // Nothing when the app was deleted in the meantime: nobody needs to hear about it then.
    let facts: Option<Facts> = about().await;
    let tell = |event, level, title: &str, text: &str| {
        if let Some((name, _, _, message, sha, _)) = &facts {
            let commit = [sha.as_str(), message].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let text = [text, &commit].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            tell(event, level, title.replace("{}", name), &text);
        }
    };
    let saved = match result {
        Ok(()) => {
            if let Err(e) = prune_images(ctx, app_id).await {
                tracing::warn!("cannot remove old images: {e:#}");
            }
            let took = now() - facts.as_ref().map_or_else(now, |f| f.5);
            tell(Event::Deployed, Level::Good, "{} was deployed", &format!("Took {}", if took < 60 { format!("{took} s") } else { format!("{} min {} s", took / 60, took % 60) }));
            Ok(())
        }
        Err(_) if cancel.is_cancelled() => {
            tell(Event::DeployStarted, Level::Info, "Deploying {} was canceled", "");
            finish(ctx, id, "canceled", "", "").await
        }
        Err(e) => {
            let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
            let start = text.floor_char_boundary(text.len().saturating_sub(6000));
            let error = format!("{e:#}");
            let hint = e.downcast_ref::<Hinted>().map_or_else(|| build::hint(&text[start..]).to_owned(), |h| h.hint.clone());
            tracing::warn!("deployment {id} failed: {error}");
            tell(Event::DeployFailed, Level::Bad, "Deploying {} failed", format!("{error}\n{hint}").trim());
            finish(ctx, id, "failed", &error, &hint).await
        }
    };
    if let Err(e) = saved {
        tracing::error!("cannot save deployment state: {e:#}");
    }
    // Whatever happened, make the proxy match the containers that exist.
    if let Err(e) = refresh_routes(ctx).await {
        tracing::error!("cannot update routes: {e:#}");
    }
}

/// An error that already knows how to fix itself.
#[derive(Debug)]
struct Hinted {
    error: String,
    hint: String,
}
impl std::fmt::Display for Hinted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}
impl std::error::Error for Hinted {}
fn hinted(error: impl Into<String>, hint: impl Into<String>) -> anyhow::Error {
    Hinted { error: error.into(), hint: hint.into() }.into()
}

async fn pipeline(ctx: &Arc<Ctx>, id: &str, app_id: &str, work: &std::path::Path, log: &Log, cancel: &CancellationToken) -> Result<()> {
    let (a, d) = (app_id.to_owned(), id.to_owned());
    let (app, reason, rollback) = ctx
        .db
        .read(move |c| {
            let app = App::get(c, &a)?.context("the app was deleted")?;
            let old: Option<(String, String, String, String)> = c
                .query_row(
                    "SELECT o.image,o.snapshot,o.commit_sha,o.commit_msg FROM deployments d JOIN deployments o ON o.id=d.rollback_of WHERE d.id=?",
                    [&d],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let reason: String = c.query_row("SELECT reason FROM deployments WHERE id=?", [&d], |r| r.get(0))?;
            Ok((app, reason, old))
        })
        .await?;

    let tag = format!("hosty/{}:{id}", app.slug);
    let current = Snapshot {
        env: env(ctx, app_id).await?,
        start_cmd: app.start_cmd.clone(),
        port: app.port,
        health_path: app.health_path.clone(),
    };
    if compose::is(&app) {
        return release_compose(ctx, id, &app, &current, log, cancel).await;
    }
    let snap;
    if let Some((image, stored, sha, msg)) = rollback {
        log.step(if reason == APPLY { "Applying the new settings" } else { "Rolling back to an earlier version" }).await;
        anyhow::ensure!(!image.is_empty(), "that version is no longer stored on the server");
        snap = if reason == APPLY { current } else { serde_json::from_str(&ctx.crypto.decrypt("snapshot", &stored)?)? };
        ctx.docker.tag(&image, &tag).await?;
        save_commit(ctx, id, sha, msg).await?;
    } else {
        snap = current;
        if app.source_kind == "image" {
            step(ctx, id, "pull").await?;
            log.step(&format!("Downloading {}", app.image)).await;
            tokio::select! {
                r = ctx.docker.pull(&app.image) => r.map_err(|e| hinted(format!("cannot download the image: {e:#}"), "Check the image name and tag. Private registries are not supported yet."))?,
                () = cancel.cancelled() => bail!("canceled"),
            }
            ctx.docker.tag(&app.image, &tag).await?;
        } else {
            build_from_git(ctx, id, &app, &snap, &tag, work, log, cancel).await?;
        }
    }
    let encrypted = ctx.crypto.encrypt("snapshot", &serde_json::to_string(&snap)?);
    let (i, t) = (id.to_owned(), tag.clone());
    ctx.db
        .write(move |c| {
            c.execute("UPDATE deployments SET image=?,snapshot=? WHERE id=?", params![t, encrypted, i])?;
            Ok(())
        })
        .await?;
    if cancel.is_cancelled() {
        bail!("canceled");
    }
    release(ctx, id, &app, &snap, &tag, log, cancel).await
}

async fn save_commit(ctx: &Ctx, id: &str, sha: String, msg: String) -> Result<()> {
    let id = id.to_owned();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE deployments SET commit_sha=?,commit_msg=? WHERE id=?", params![sha, msg, id])?;
            Ok(())
        })
        .await
}

async fn build_turn<'a>(ctx: &'a Ctx, id: &str, log: &Log, cancel: &CancellationToken) -> Result<tokio::sync::SemaphorePermit<'a>> {
    step(ctx, id, "wait").await?;
    if ctx.build_slot.available_permits() == 0 {
        log.step("Waiting for another build to finish").await;
    }
    tokio::select! {
        s = ctx.build_slot.acquire() => Ok(s?),
        () = cancel.cancelled() => bail!("canceled"),
    }
}

/// Downloads the app's branch into `work`/src.
async fn checkout(ctx: &Ctx, id: &str, app: &App, work: &std::path::Path, log: &Log, cancel: &CancellationToken) -> Result<std::path::PathBuf> {
    step(ctx, id, "clone").await?;
    let place = git::locate(ctx, app.source_id.as_deref(), &git::check_url(&app.repo_url)?, app.repo_id).await?;
    git::moved(ctx, app, &place.url, place.id).await?;
    log.step(&format!("Downloading {} ({})", place.url, app.branch)).await;
    tokio::fs::create_dir_all(work).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(work, std::fs::Permissions::from_mode(0o700))?;
    }
    let src = work.join("src");
    build::run(git::clone(&place.url, &app.branch, &src, place.login.as_ref()), log, cancel)
        .await
        .map_err(|e| hinted(format!("cannot download the repository: {e:#}"), "Check that the branch exists and that the Git connection has access to this repository."))?;
    let (sha, msg) = git::head(&src).await?;
    log.line(&format!("{} {msg}", &sha[..sha.len().min(8)])).await;
    save_commit(ctx, id, sha, msg).await?;
    Ok(src)
}

#[allow(clippy::too_many_arguments)]
async fn build_from_git(ctx: &Ctx, id: &str, app: &App, snap: &Snapshot, tag: &str, work: &std::path::Path, log: &Log, cancel: &CancellationToken) -> Result<()> {
    let _slot = build_turn(ctx, id, log, cancel).await?;
    let src = checkout(ctx, id, app, work, log, cancel).await?;
    step(ctx, id, "build").await?;
    build::image(
        &build::Request {
            checkout: &src,
            work,
            root_dir: &app.root_dir,
            build_type: &app.build_type,
            dockerfile: &app.dockerfile,
            static_dir: &app.static_dir,
            build_cmd: &app.build_cmd,
            start_cmd: &app.start_cmd,
            env: &snap.env,
            tag,
            cache_key: &cache_key(app),
            fresh: app.cache_epoch != app.cache_built,
        },
        log,
        cancel,
    )
    .await?;
    cache_ready(ctx, app).await
}

pub fn network(project: &str) -> String {
    format!("hosty-{project}")
}

/// Compose replaces the services itself, so there is no way back to the
/// version before other than deploying it again.
async fn release_compose(ctx: &Arc<Ctx>, id: &str, app: &App, snap: &Snapshot, log: &Log, cancel: &CancellationToken) -> Result<()> {
    let _slot = build_turn(ctx, id, log, cancel).await?;
    if app.source_kind == "git" {
        let dir = compose::dir(ctx, &app.id);
        let work = ctx.cfg.data_dir.join("builds").join(id);
        let src = checkout(ctx, id, app, &work, log, cancel).await?;
        tokio::fs::create_dir_all(dir.join("src")).await?;
        // Updates the files in place: services may keep their own data in between.
        let mut c = tokio::process::Command::new("cp");
        c.args(["-a", "--no-target-directory", "--remove-destination"]).arg(&src).arg(dir.join("src"));
        build::run(c, log, cancel).await?;
    }
    step(ctx, id, "build").await?;
    log.step("Starting the services").await;
    let (container, port) = compose::up(ctx, app, &snap.env, log, cancel).await?;
    cache_ready(ctx, app).await?;
    step(ctx, id, "check").await?;
    log.step("Waiting until it answers").await;
    let expected = port.unwrap_or(3000);
    let limit = Duration::from_secs(app.health_timeout.clamp(5, 900));
    let healthy = tokio::select! {
        r = healthy(ctx, &container, expected, port.is_some(), &app.health_path, limit) => r,
        () = cancel.cancelled() => Err(anyhow!("canceled")),
    };
    if healthy.is_err() {
        log.line("--- last output of the service ---").await;
        let mut out = ctx.docker.logs(&container, 60, false);
        while let Some(l) = out.next().await {
            log.line(&l).await;
        }
    }
    // Even an unhealthy service is the one that runs now.
    let port = healthy.as_ref().copied().unwrap_or(expected);
    let (a, d, good) = (app.id.clone(), id.to_owned(), healthy.is_ok());
    ctx.db
        .write(move |c| {
            c.execute("UPDATE apps SET container_id=?,live_port=?,live_deployment=?,desired='running' WHERE id=?", params![container, port, d, a])?;
            c.execute("UPDATE deployments SET status='superseded' WHERE app_id=? AND status='live'", [&a])?;
            if good {
                c.execute("UPDATE deployments SET status='live',step='',finished_at=? WHERE id=?", params![now(), d])?;
            }
            Ok(())
        })
        .await?;
    healthy?;
    refresh_routes(ctx).await
}

/// Starts the new container and moves traffic to it. On any failure the
/// previous container keeps, or resumes, serving.
async fn release(ctx: &Arc<Ctx>, id: &str, app: &App, snap: &Snapshot, image: &str, log: &Log, cancel: &CancellationToken) -> Result<()> {
    step(ctx, id, "start").await?;
    let app_id = app.id.clone();
    let volumes: Vec<(String, String)> = ctx
        .db
        .read(move |c| db::rows(c, "SELECT docker_name,mount_path FROM volumes WHERE app_id=?", [app_id], |r| Ok((r.get(0)?, r.get(1)?))))
        .await?;
    let net = network(&app.project_id);
    ctx.docker.ensure_network(&net).await?;
    for (v, _) in &volumes {
        ctx.docker.ensure_volume(v).await?;
    }
    let exposed = ctx.docker.exposed_ports(image).await?;
    let expected = snap.port.or(exposed.first().copied()).unwrap_or(3000);
    let mut env = snap.env.clone();
    env.entry("PORT".into()).or_insert_with(|| expected.to_string());
    let expected = snap.port.or_else(|| env["PORT"].parse().ok()).unwrap_or(expected);
    let spec = RunSpec {
        name: format!("hosty-{}-{id}", app.slug),
        image: image.into(),
        network: net,
        alias: app.slug.clone(),
        env: env.iter().map(|(k, v)| format!("{k}={v}")).collect(),
        start_cmd: snap.start_cmd.clone(),
        cpus: app.cpu_limit,
        memory_mb: app.mem_limit_mb,
        app: app.id.clone(),
        deployment: id.into(),
        volumes,
        ..Default::default()
    };
    let recreate = match app.strategy.as_str() {
        "rolling" => false,
        "recreate" => true,
        // Two copies writing to the same files can corrupt them.
        _ => !spec.volumes.is_empty(),
    };
    let old = app.container_id.clone();
    if let (true, Some(o)) = (recreate, &old) {
        log.step("Stopping the previous version, because the app has a volume").await;
        ctx.docker.stop(o).await?;
    }
    let started = async {
        log.step("Starting the new version").await;
        let new = ctx.docker.run(&spec).await?;
        step(ctx, id, "check").await?;
        log.step("Waiting until it answers").await;
        let limit = Duration::from_secs(app.health_timeout.clamp(5, 900));
        let healthy = tokio::select! {
            r = healthy(ctx, &new, expected, snap.port.is_some(), &snap.health_path, limit) => r,
            () = cancel.cancelled() => Err(anyhow!("canceled")),
        };
        match healthy {
            Ok(port) => Ok((new, port)),
            Err(e) => {
                log.line("--- last output of the app ---").await;
                let mut out = ctx.docker.logs(&new, 60, false);
                while let Some(l) = out.next().await {
                    log.line(&l).await;
                }
                _ = ctx.docker.remove(&new).await;
                Err(e)
            }
        }
    }
    .await;
    let (new, port) = match started {
        Ok(x) => x,
        Err(e) => {
            if let (true, Some(o)) = (recreate && app.desired == "running", &old) {
                log.step("Starting the previous version again").await;
                ctx.docker.start(o).await.context("the previous version could not be started again")?;
            }
            return Err(e);
        }
    };
    log.step(&format!("Answering on port {port}. Switching traffic")).await;
    let previous = match ctx.live().get(&app.id) {
        Some((c, counter)) if Some(c) == old.as_ref() => Some(counter.clone()),
        _ => None,
    };
    let (a, d, n) = (app.id.clone(), id.to_owned(), new.clone());
    let switched = ctx
        .db
        .write(move |c| {
            let changed = c.execute(
                "UPDATE apps SET container_id=?,live_port=?,live_deployment=?,desired='running' WHERE id=?",
                params![n, port, d, a],
            )?;
            anyhow::ensure!(changed == 1, "the app was deleted during the deployment");
            c.execute("UPDATE deployments SET status='superseded' WHERE app_id=? AND status='live'", [&a])?;
            c.execute("UPDATE deployments SET status='live',step='',finished_at=? WHERE id=?", params![now(), d])?;
            Ok(())
        })
        .await;
    if let Err(e) = switched {
        _ = ctx.docker.remove(&new).await;
        return Err(e);
    }
    refresh_routes(ctx).await?;
    if let Some(o) = old {
        if let Some(p) = previous {
            proxy::drain(&p, Duration::from_secs(30)).await;
        }
        // The switch is done; a leftover container is not a failed deployment.
        if let Err(e) = async { ctx.docker.stop(&o).await?; ctx.docker.remove(&o).await }.await {
            tracing::warn!("cannot remove the previous container: {e:#}");
        }
    }
    Ok(())
}

/// Waits until the app accepts connections and returns the port it uses.
async fn healthy(ctx: &Ctx, id: &str, expected: u16, fixed: bool, path: &str, limit: Duration) -> Result<u16> {
    let end = Instant::now() + limit;
    let mut other: Option<(u16, Instant)> = None;
    let mut seen = vec![];
    let mut last = String::new();
    loop {
        let s = ctx.docker.inspect(id).await?.context("the container disappeared")?;
        if s.out_of_memory {
            return Err(hinted("the app ran out of memory while starting", "Raise the app's memory limit in its settings."));
        }
        if s.restarts > 0 || !s.running {
            return Err(hinted(
                // Docker forgets the code once it has started the app again.
                if s.exit_code == 0 && s.restarts > 0 {
                    "the app keeps exiting while starting".into()
                } else {
                    format!("the app exited while starting (code {})", s.exit_code)
                },
                "Read the app's last output in the log. A missing environment variable or a wrong start command are the usual causes.",
            ));
        }
        if let (Some(ip), Some(pid)) = (s.ip, s.pid) {
            seen = ctx.docker.listening(pid).await;
            let mut port = seen.contains(&(expected, true)).then_some(expected);
            if port.is_none() && seen.is_empty() && proxy::can_connect(SocketAddr::new(ip, expected)).await {
                port = Some(expected);
            }
            // The app may ignore PORT. Accept another port once it is stable.
            if port.is_none() && !fixed {
                match (seen.iter().find(|p| p.1), other) {
                    (Some((p, _)), Some((o, since))) if *p == o => {
                        port = (since.elapsed() > Duration::from_secs(3)).then_some(o);
                    }
                    (Some((p, _)), _) => other = Some((*p, Instant::now())),
                    (None, _) => other = None,
                }
            }
            if let Some(port) = port {
                if path.is_empty() {
                    return Ok(port);
                }
                let r = ctx
                    .web
                    .get(format!("http://{}{path}", SocketAddr::new(ip, port)))
                    .timeout(Duration::from_secs(5))
                    .send()
                    .await;
                match r {
                    Ok(r) if r.status().is_success() || r.status().is_redirection() => return Ok(port),
                    Ok(r) => last = format!("{path} answered {}", r.status()),
                    Err(_) => last = format!("{path} did not answer"),
                }
            }
        }
        if Instant::now() >= end {
            let secs = limit.as_secs();
            if !last.is_empty() {
                return Err(hinted(format!("the health check failed for {secs} seconds: {last}"), "Check the health check path in the app's settings."));
            }
            if let Some((p, _)) = seen.iter().find(|p| !p.1) {
                return Err(hinted(
                    format!("the app listens on port {p}, but only for itself (127.0.0.1)"),
                    "Make the app listen on 0.0.0.0. Many frameworks accept a HOST or --host option.",
                ));
            }
            if let Some((p, _)) = seen.first() {
                return Err(hinted(format!("the app listens on port {p}, not on {expected}"), format!("Set the port to {p} in the app's settings, or clear it to detect it automatically.")));
            }
            return Err(hinted(format!("nothing listened on port {expected} within {secs} seconds"), "Make the app listen on the port in the PORT variable, or set its port in the settings."));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Keeps the newest images for rollback and deletes the rest.
async fn prune_images(ctx: &Ctx, app: &str) -> Result<()> {
    let id = app.to_owned();
    let old: Vec<(String, String)> = ctx
        .db
        .read(move |c| {
            db::rows(
                c,
                "SELECT id,image FROM deployments WHERE app_id=? AND image<>'' AND status IN ('live','superseded','failed','canceled')
                 ORDER BY status='live' DESC, status='superseded' DESC, created_at DESC",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .await?;
    for (dep, image) in old.into_iter().skip(KEEP_IMAGES) {
        ctx.docker.remove_image(&image).await?;
        ctx.db
            .write(move |c| {
                c.execute("UPDATE deployments SET image='',snapshot='' WHERE id=?", [dep])?;
                Ok(())
            })
            .await?;
    }
    Ok(())
}

/// Rebuilds the proxy's table from the database and the running containers.
pub async fn refresh_routes(ctx: &Ctx) -> Result<()> {
    // One at a time: an older view must never overwrite a newer one.
    let _turn = ctx.route_turn.lock().await;
    let (apps, domains, gone, panel) = ctx
        .db
        .read(|c| {
            let apps = db::rows(c, "SELECT * FROM apps", [], App::from_row)?;
            let domains = db::rows(c, "SELECT app_id,host,https,redirect_to FROM domains", [], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, String>(3)?))
            })?;
            let gone = db::rows(c, "SELECT host,https FROM gone_hosts", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?;
            Ok((apps, domains, gone, db::get_setting(c, "panel_domain")?))
        })
        .await?;
    let mut by_app = HashMap::new();
    let mut pids = HashMap::new();
    for a in apps {
        let mut addr = None;
        let mut counter = Arc::new(AtomicUsize::new(0));
        if let (Some(cid), Some(port)) = (&a.container_id, a.live_port) {
            match ctx.docker.inspect(cid).await {
                Ok(s) => {
                    let s = s.filter(|s| s.running);
                    if let Some(pid) = s.as_ref().and_then(|s| s.pid) {
                        pids.insert(a.id.clone(), pid);
                    }
                    addr = s.and_then(|s| Some(SocketAddr::new(s.ip?, port)));
                }
                Err(e) => {
                    // Docker is restarting: keep the last known address.
                    tracing::warn!("cannot inspect {}: {e:#}", a.slug);
                    if let Some(p) = ctx.pids().get(&a.id) {
                        pids.insert(a.id.clone(), *p);
                    }
                    addr = ctx.routes.load().values().find_map(|r| match &r.target {
                        Target::App(x) if x.app_id == a.id => x.addr,
                        _ => None,
                    });
                }
            }
            let mut live = ctx.live();
            match live.get(&a.id) {
                Some((c, n)) if c == cid => counter = n.clone(),
                _ => _ = live.insert(a.id.clone(), (cid.clone(), counter.clone())),
            }
        }
        let route = AppRoute {
            app_id: a.id.clone(),
            addr,
            preset: Preset::parse(&a.shield),
            in_flight: counter,
            sent: ctx.stats.sent(&a.id),
            copies: a.offline_copy,
        };
        by_app.insert(a.id, Arc::new(route));
    }
    let mut map = HashMap::new();
    for (app, host, https, redirect) in domains {
        let target = if redirect.is_empty() {
            let Some(a) = by_app.get(&app) else { continue };
            Target::App(a.clone())
        } else {
            Target::Redirect(redirect)
        };
        map.insert(host, Route { target, https });
    }
    if let Some(p) = panel.filter(|p| !p.is_empty()) {
        map.insert(p, Route { target: Target::Panel, https: true });
    }
    for (host, https) in gone {
        // Another app can have taken over the address since.
        let covered = host.split_once('.').is_some_and(|(_, d)| map.contains_key(&format!("*.{d}")));
        if !covered {
            map.entry(host).or_insert(Route { target: Target::Gone, https });
        }
    }
    ctx.live().retain(|k, _| by_app.contains_key(k));
    *ctx.pids() = pids;
    ctx.routes.store(Arc::new(map));
    Ok(())
}

/// After a restart: ends interrupted deployments, removes leftovers and starts
/// apps that should be running.
pub async fn recover(ctx: &Ctx) -> Result<()> {
    move_addresses(ctx).await?;
    let mut apps = ctx
        .db
        .write(|c| {
            c.execute(
                "UPDATE deployments SET status='failed',error='hosty restarted during this deployment',hint='Deploy again.',finished_at=? WHERE status='running'",
                [now()],
            )?;
            db::rows(c, "SELECT * FROM apps", [], App::from_row)
        })
        .await?;
    _ = tokio::fs::remove_dir_all(ctx.cfg.data_dir.join("builds")).await;
    let mut found = ctx.docker.list().await?;
    // After going back to a restore point, an app can have a newer container than
    // the database knows. It works, so keep it.
    for a in apps.iter_mut().filter(|a| !compose::is(a) && a.container_id.as_ref().is_some_and(|c| !found.iter().any(|f| f.id == *c))) {
        if let Some(f) = found.iter().find(|f| f.app == a.id && f.running) {
            tracing::info!("{} continues with the container that is running", a.slug);
            a.container_id = Some(f.id.clone());
            let (id, c2) = (a.id.clone(), f.id.clone());
            ctx.db.write(move |c| Ok(c.execute("UPDATE apps SET container_id=? WHERE id=?", params![c2, id])?)).await?;
        }
    }
    let current: HashSet<_> = apps.iter().filter_map(|a| a.container_id.clone()).collect();
    found.retain(|c| !current.contains(&c.id));
    for c in found {
        tracing::info!("removing a leftover container of app {}", c.app);
        ctx.docker.remove(&c.id).await?;
    }
    for a in apps.iter().filter(|a| a.desired == "running") {
        let Some(c) = &a.container_id else { continue };
        match ctx.docker.inspect(c).await? {
            None => {
                tracing::warn!("{} has no container any more, deploying it again", a.slug);
                enqueue(ctx, &a.id, "container was missing", None).await?;
            }
            Some(s) if !s.running => {
                let r = if compose::is(a) { compose::set_running(a, true).await } else { ctx.docker.start(c).await };
                if let Err(e) = r {
                    tracing::error!("cannot start {}: {e:#}", a.slug);
                }
            }
            _ => {}
        }
    }
    refresh_routes(ctx).await
}

/// The free addresses contain the server's own, which can change, for example
/// when a backup is restored on another server.
async fn move_addresses(ctx: &Ctx) -> Result<()> {
    let end = |ip: &str| format!(".{}.sslip.io", ip.replace([':', '.'], "-"));
    let (ip, old) = (ctx.cfg.public_ip.clone(), ctx.db.setting("public_ip").await?);
    if old.as_ref() == Some(&ip) {
        return Ok(());
    }
    ctx.db
        .write(move |c| {
            if let Some(o) = old {
                c.execute(
                    "UPDATE OR IGNORE domains SET host=replace(host,?1,?2) WHERE host LIKE '%'||?1",
                    params![end(&o), end(&ip)],
                )?;
            }
            db::set_setting(c, "public_ip", &ip)
        })
        .await
}

/// Containers get a new address when they restart. Follow Docker's events, and
/// check every minute in case one was missed.
pub async fn watch(ctx: Arc<Ctx>) {
    loop {
        let mut ev = ctx.docker.events();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(60), ev.next()).await;
            if let Err(e) = refresh_routes(&ctx).await {
                tracing::error!("cannot update routes: {e:#}");
            }
            if matches!(next, Ok(None)) {
                break;
            }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

pub async fn set_running(ctx: &Ctx, app: &App, run: bool) -> Result<()> {
    let c = app.container_id.as_ref().context("deploy the app first")?;
    if compose::is(app) {
        compose::set_running(app, run).await?;
    } else if run {
        ctx.docker.start(c).await?;
    } else {
        ctx.docker.stop(c).await?;
    }
    let id = app.id.clone();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE apps SET desired=? WHERE id=?", params![if run { "running" } else { "stopped" }, id])?;
            Ok(())
        })
        .await?;
    refresh_routes(ctx).await
}

/// Restarts the same container, with the version and settings it has.
pub async fn restart(ctx: &Ctx, app: &App) -> Result<()> {
    let c = app.container_id.as_ref().context("deploy the app first")?;
    anyhow::ensure!(app.desired == "running", "the app is stopped, so start it instead");
    let id = app.id.clone();
    let busy: bool = ctx.db.read(move |c| Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM deployments WHERE app_id=? AND status='running')", [id], |r| r.get(0))?)).await?;
    anyhow::ensure!(!busy, "a deployment is under way, and it restarts the app anyway");
    if compose::is(app) {
        compose::restart(app).await?;
    } else {
        ctx.docker.stop(c).await?;
        ctx.docker.start(c).await?;
    }
    refresh_routes(ctx).await
}

/// Deletes an app. Its volumes stay on the server unless `with_data` is set.
pub async fn delete(ctx: &Ctx, app: &App, with_data: bool) -> Result<()> {
    let parent = app.id.clone();
    for p in ctx.db.read(move |c| db::rows(c, "SELECT * FROM apps WHERE parent_id=?", [parent], App::from_row)).await? {
        Box::pin(delete(ctx, &p, true)).await?;
    }
    cloudflare::forget(ctx, &app.id).await?;
    let id = app.id.clone();
    let site = app.parent_id.is_none();
    let (name, project) = (app.name.clone(), compose::is(app).then(|| compose::project(&app.slug)));
    let (images, volumes, deployments): (Vec<String>, Vec<String>, Vec<(String, String)>) = ctx
        .db
        .write(move |c| {
            let i = db::rows(c, "SELECT image FROM deployments WHERE app_id=? AND image<>''", [&id], |r| r.get(0))?;
            let v = db::rows(c, "SELECT docker_name FROM volumes WHERE app_id=?", [&id], |r| r.get(0))?;
            let d = db::rows(c, "SELECT id,status FROM deployments WHERE app_id=?", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if !with_data {
                for (volume, path) in db::rows(c, "SELECT docker_name,mount_path FROM volumes WHERE app_id=?", [&id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
                    crate::disk::keep(c, &volume, &format!("{name}, {path}"))?;
                }
                if let Some(p) = project {
                    crate::disk::keep(c, &p, &name)?;
                    crate::disk::keep(c, &id, &name)?;
                }
            }
            // Visitors of a deleted site read that it is gone. Its certificate
            // stays until it expires, or browsers would show a warning instead.
            if site {
                c.execute("INSERT OR REPLACE INTO gone_hosts SELECT host,https,?2 FROM domains WHERE app_id=?1", params![id, now()])?;
            }
            c.execute("DELETE FROM certs WHERE host IN (SELECT host FROM domains WHERE app_id=?1) AND (?2=0 OR cert_pem='')", params![id, site])?;
            c.execute("DELETE FROM backup_plans WHERE kind='volume' AND target IN (SELECT docker_name FROM volumes WHERE app_id=?)", [&id])?;
            c.execute("DELETE FROM metrics WHERE target=?", [&id])?;
            c.execute("DELETE FROM apps WHERE id=?", [&id])?;
            Ok((i, v, d))
        })
        .await?;
    for (d, _) in &deployments {
        if let Some(t) = ctx.running().get(d) {
            t.cancel();
        }
        _ = tokio::fs::remove_file(ctx.cfg.log_path(d)).await;
    }
    refresh_routes(ctx).await?;
    ctx.stats.forget(&app.id);
    ctx.copies.forget(&app.id).await;
    if compose::is(app) {
        compose::down(ctx, app, with_data).await?;
    }
    for c in ctx.docker.list().await?.iter().filter(|c| c.app == app.id) {
        ctx.docker.remove(&c.id).await?;
    }
    for i in images {
        _ = ctx.docker.remove_image(&i).await;
    }
    if with_data {
        for v in volumes {
            ctx.docker.remove_volume(&v).await?;
        }
    }
    Ok(())
}
