//! Backups of databases, volumes and hosty itself, on this server or in S3.
use crate::{
    Ctx, crypto,
    databases::{self, Database},
    db::{self, now},
    notify::{self, About, Event, Level},
    s3::Bucket,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Serialize, Clone)]
pub struct Backup {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub name: String,
    pub engine: String,
    pub place: String,
    pub plan: String,
    #[serde(skip)]
    pub file: String,
    pub size: i64,
    pub sha256: String,
    pub status: String,
    pub note: String,
    pub error: String,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}
impl Backup {
    pub fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            kind: r.get("kind")?,
            target: r.get("target")?,
            name: r.get("name")?,
            engine: r.get("engine")?,
            place: r.get("place")?,
            plan: r.get("plan")?,
            file: r.get("file")?,
            size: r.get("size")?,
            sha256: r.get("sha256")?,
            status: r.get("status")?,
            note: r.get("note")?,
            error: r.get("error")?,
            created_at: r.get("created_at")?,
            finished_at: r.get("finished_at")?,
        })
    }
}
pub async fn load(ctx: &Ctx, id: &str) -> Result<Backup> {
    let i = id.to_owned();
    ctx.db
        .read(move |c| Ok(c.query_row("SELECT * FROM backups WHERE id=?", [i], Backup::from_row).optional()?))
        .await?
        .context("this backup no longer exists")
}
pub async fn place(ctx: &Ctx, id: &str) -> Result<Bucket> {
    let i = id.to_owned();
    let data: Option<String> = ctx.db.read(move |c| Ok(c.query_row("SELECT data FROM backup_places WHERE id=?", [i], |r| r.get(0)).optional()?)).await?;
    Ok(serde_json::from_str(&ctx.crypto.decrypt(&format!("place:{id}"), &data.context("this backup's storage was removed from hosty")?)?)?)
}
fn dir(ctx: &Ctx) -> PathBuf {
    ctx.cfg.data_dir.join("backups")
}
fn temporary(ctx: &Ctx, id: &str) -> PathBuf {
    dir(ctx).join(format!(".{id}"))
}

/// What a backup is about, for people: the database's or the app's name.
fn describe(c: &Connection, kind: &str, target: &str) -> Result<(String, String)> {
    Ok(match kind {
        "database" => {
            let d = Database::get(c, target)?.context("this database no longer exists")?;
            (d.name, d.engine)
        }
        "volume" => {
            let found: Option<(String, String)> = c
                .query_row("SELECT a.name,v.mount_path FROM volumes v JOIN apps a ON a.id=v.app_id WHERE v.docker_name=?", [target], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let (app, path) = found.context("this volume no longer exists")?;
            (format!("{app} {path}"), String::new())
        }
        "server" => ("hosty".into(), String::new()),
        _ => bail!("unknown kind of backup"),
    })
}

/// Stores a backup's record and makes the backup in the background.
pub async fn start(ctx: &Arc<Ctx>, kind: &str, target: &str, place: &str, plan: &str) -> Result<String> {
    let id = record(ctx, kind, target, place, plan, "").await?;
    let (ctx, i) = (ctx.clone(), id.clone());
    tokio::spawn(async move { perform(&ctx, &i).await });
    Ok(id)
}
async fn record(ctx: &Ctx, kind: &str, target: &str, place: &str, plan: &str, note: &'static str) -> Result<String> {
    let id = crypto::id();
    let (i, k, t, p, n) = (id.clone(), kind.to_owned(), target.to_owned(), place.to_owned(), plan.to_owned());
    ctx.db
        .write(move |c| {
            let (name, engine) = describe(c, &k, &t)?;
            let busy: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM backups WHERE kind=? AND target=? AND status='running')", [&k, &t], |r| r.get(0))?;
            ensure!(!busy, "a backup of {name} is already running");
            let clean: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            let end = match (k.as_str(), engine.as_str()) {
                ("database", "redis") | ("volume" | "server", _) => "tar.gz",
                ("database", "mongodb") => "archive.gz",
                _ => "sql.gz",
            };
            let file = format!("{k}/{}-{}-{i}.{end}", clean.trim_matches('-'), crate::cron::stamp(now()));
            c.execute(
                "INSERT INTO backups(id,kind,target,name,engine,place,plan,file,status,note,created_at) VALUES (?,?,?,?,?,?,?,?,'running',?,?)",
                params![i, k, t, name, engine, p, n, file, note, now()],
            )?;
            Ok(())
        })
        .await?;
    Ok(id)
}

/// Makes a recorded backup and saves how it went.
async fn perform(ctx: &Arc<Ctx>, id: &str) -> Result<()> {
    let Ok(_slot) = ctx.backup_slot.acquire().await else { bail!("hosty is stopping") };
    let b = load(ctx, id).await?;
    let temp = temporary(ctx, id);
    let made = async {
        tokio::fs::create_dir_all(dir(ctx).join(&b.kind)).await?;
        write(ctx, &b, &temp).await?;
        let (size, sum) = checksum(&temp).await?;
        ensure!(size > 30, "the backup is empty");
        if b.place.is_empty() {
            tokio::fs::rename(&temp, dir(ctx).join(&b.file)).await?;
        } else {
            place(ctx, &b.place).await?.upload(&ctx.web, &b.file, &temp).await?;
        }
        Ok::<_, anyhow::Error>((size, sum))
    }
    .await;
    _ = tokio::fs::remove_file(&temp).await;
    let i = id.to_owned();
    match made {
        Ok((size, sum)) => {
            ctx.db
                .write(move |c| {
                    c.execute("UPDATE backups SET status='done',size=?,sha256=?,finished_at=? WHERE id=?", params![size as i64, sum, now(), i])?;
                    Ok(())
                })
                .await?;
            let text = format!("{} MB, {}", (size as f64 / 1e6 * 10.).ceil() / 10., if b.place.is_empty() { "on this server" } else { "on the S3 storage" });
            notify::send(ctx, Event::BackupDone, Level::Good, About::backup(&b.kind, &b.target), &format!("{} was backed up", b.name), &text);
            if let Err(e) = rotate(ctx, &b.plan).await {
                tracing::warn!("cannot delete old backups: {e:#}");
            }
            Ok(())
        }
        Err(e) => {
            tracing::warn!("backup of {} failed: {e:#}", b.name);
            let text = format!("{e:#}");
            notify::send(ctx, Event::Backup, Level::Bad, About::backup(&b.kind, &b.target), &format!("Backup of {} failed", b.name), &text);
            ctx.db
                .write(move |c| {
                    c.execute("UPDATE backups SET status='failed',error=?,finished_at=? WHERE id=?", params![text, now(), i])?;
                    Ok(())
                })
                .await?;
            Err(e)
        }
    }
}

async fn checksum(p: &Path) -> Result<(u64, String)> {
    let mut f = tokio::fs::File::open(p).await?;
    let (mut hash, mut size, mut buf) = (Sha256::new(), 0, vec![0; 256 * 1024]);
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            return Ok((size, crypto::hex(&hash.finalize())));
        }
        hash.update(&buf[..n]);
        size += n as u64;
    }
}

/// Runs a shell script; its arguments never become part of the script.
async fn shell(script: &str, args: &[&str]) -> Result<String> {
    let o = Command::new("bash")
        .args(["-euo", "pipefail", "-c", script, "hosty"])
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if !o.status.success() {
        let e = String::from_utf8_lossy(&o.stderr);
        let e: Vec<_> = e.lines().filter(|l| !l.trim().is_empty()).collect();
        bail!("{}", e[e.len().saturating_sub(3)..].join(" ").chars().take(600).collect::<String>());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
}
/// The same outside hosty's sandbox, which may not write to Docker's volumes.
async fn shell_outside(script: &str, args: &[&str]) -> Result<String> {
    let mut all = vec!["-q", "--collect", "--wait", "--pipe", "bash", "-euo", "pipefail", "-c", script, "hosty"];
    all.extend(args);
    let o = Command::new("systemd-run").args(all).stdin(Stdio::null()).output().await?;
    ensure!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr).trim().chars().take(600).collect::<String>());
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
}
async fn mountpoint(volume: &str) -> Result<String> {
    shell(r#"docker volume inspect -f '{{.Mountpoint}}' -- "$1""#, &[volume]).await.context("this volume does not exist yet")
}
async fn users_of(volume: &str) -> Result<Vec<String>> {
    Ok(shell(r#"docker ps -q --no-trunc --filter "volume=$1""#, &[volume]).await?.lines().map(Into::into).collect())
}

async fn write(ctx: &Ctx, b: &Backup, to: &Path) -> Result<()> {
    let file = to.to_string_lossy();
    // The file can hold anything the database holds.
    crypto::write_private(to, b"")?;
    match b.kind.as_str() {
        "database" => {
            let d = databases::load(ctx, &b.target).await?;
            let Some((dump, _)) = databases::dump(&d.engine) else { return copy_volume(ctx, &d.docker_volume, &file).await };
            let c = d.container_id.context("the database is not running")?;
            ensure!(ctx.docker.inspect(&c).await?.is_some_and(|s| s.running), "the database is not running");
            shell(r#"nice docker exec "$1" sh -c "$2" | nice gzip >"$3""#, &[&c, dump, &file]).await?;
        }
        "volume" => copy_volume(ctx, &b.target, &file).await?,
        _ => {
            let work = to.with_extension("files");
            _ = tokio::fs::remove_dir_all(&work).await;
            tokio::fs::create_dir_all(&work).await?;
            let (cfg, copy) = (ctx.cfg.clone(), work.join("hosty.db"));
            let made = async {
                tokio::task::spawn_blocking(move || crate::upgrade::snapshot(&cfg, &copy)).await??;
                let env = ctx.cfg.key_file.with_file_name("hosty.env");
                shell(r#"[[ ! -f $3 ]] || cp "$3" "$1/hosty.env"; tar -cz -C "$1" . >"$2""#, &[&work.to_string_lossy(), &file, &env.to_string_lossy()]).await
            }
            .await;
            _ = tokio::fs::remove_dir_all(&work).await;
            made?;
        }
    }
    Ok(())
}
/// Containers are paused while their files are copied, so the copy is
/// consistent. Requests wait during that time.
async fn copy_volume(ctx: &Ctx, volume: &str, file: &str) -> Result<()> {
    let path = mountpoint(volume).await?;
    let users = users_of(volume).await?;
    for c in &users {
        ctx.docker.pause(c).await?;
    }
    let r = shell(r#"tar -cp --numeric-owner -C "$1" . | gzip -1 >"$2""#, &[&path, file]).await;
    for c in &users {
        ctx.docker.unpause(c).await?;
    }
    r?;
    Ok(())
}

/// Deletes what a schedule no longer keeps.
async fn rotate(ctx: &Ctx, plan: &str) -> Result<()> {
    if plan.is_empty() {
        return Ok(());
    }
    let p = plan.to_owned();
    let old: Vec<String> = ctx
        .db
        .read(move |c| {
            let keep: Option<i64> = c.query_row("SELECT keep FROM backup_plans WHERE id=?", [&p], |r| r.get(0)).optional()?;
            let mut old = match keep {
                Some(k) => db::rows(c, "SELECT id FROM backups WHERE plan=? AND status='done' ORDER BY created_at DESC,rowid DESC LIMIT -1 OFFSET ?", params![p, k], |r| r.get(0))?,
                None => vec![],
            };
            old.extend(db::rows(c, "SELECT id FROM backups WHERE plan=? AND status='failed' ORDER BY created_at DESC LIMIT -1 OFFSET 5", [&p], |r| r.get(0))?);
            Ok(old)
        })
        .await?;
    for id in old {
        delete(ctx, &load(ctx, &id).await?).await?;
    }
    Ok(())
}
pub async fn delete(ctx: &Ctx, b: &Backup) -> Result<()> {
    ensure!(b.status != "running", "this backup is still being made");
    if b.status == "done" {
        if b.place.is_empty() {
            match tokio::fs::remove_file(dir(ctx).join(&b.file)).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        } else if let Ok(p) = place(ctx, &b.place).await {
            // Storage that was removed from hosty keeps its files.
            p.delete(&ctx.web, &b.file).await?;
        }
    }
    let id = b.id.clone();
    ctx.db
        .write(move |c| {
            c.execute("DELETE FROM backups WHERE id=?", [id])?;
            Ok(())
        })
        .await
}

/// The backup's file and whether it is a temporary copy.
async fn fetch(ctx: &Ctx, b: &Backup) -> Result<(PathBuf, bool)> {
    let (path, temp) = if b.place.is_empty() {
        (dir(ctx).join(&b.file), false)
    } else {
        let t = temporary(ctx, &format!("{}-back", b.id));
        crypto::write_private(&t, b"")?;
        place(ctx, &b.place).await?.download(&ctx.web, &b.file, &t).await?;
        (t, true)
    };
    let (_, sum) = checksum(&path).await.context("the backup's file is missing")?;
    if sum != b.sha256 {
        if temp {
            _ = tokio::fs::remove_file(&path).await;
        }
        bail!("the backup's file is damaged, so nothing was changed");
    }
    Ok((path, temp))
}
/// Opens a backup for download.
pub async fn open(ctx: &Ctx, b: &Backup) -> Result<axum::body::Body> {
    ensure!(b.status == "done", "this backup is not finished");
    if b.place.is_empty() {
        let f = tokio::fs::File::open(dir(ctx).join(&b.file)).await.context("the backup's file is missing")?;
        return Ok(axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(f)));
    }
    let r = place(ctx, &b.place).await?.get(&ctx.web, &b.file).await?;
    let s = futures_util::stream::unfold(r, |mut r| async move { r.chunk().await.transpose().map(|c| (c, r)) });
    Ok(axum::body::Body::from_stream(s))
}

/// Puts a backup back in the background. What is there now is saved first.
/// `into` names another database or volume than the original.
pub async fn restore(ctx: &Arc<Ctx>, id: &str, into: Option<String>) -> Result<()> {
    let mut b = load(ctx, id).await?;
    b.target = into.unwrap_or(b.target);
    ensure!(b.status == "done", "this backup is not finished");
    ensure!(b.kind != "server", "restore hosty itself on the server with: sudo hosty restore-backup <file>");
    let (k, t) = (b.kind.clone(), b.target.clone());
    ctx.db.read(move |c| describe(c, &k, &t)).await?;
    let mut all = ctx.restores();
    ensure!(all.get(&b.target).is_none_or(|s| s.0 != "running"), "a restore is already running");
    all.insert(b.target.clone(), ("running", String::new(), now()));
    drop(all);
    let ctx = ctx.clone();
    tokio::spawn(async move {
        // A separate task, so that a panic cannot leave it running forever.
        let (c2, b2) = (ctx.clone(), b.clone());
        let r = tokio::spawn(async move { put_back(&c2, &b2).await }).await.unwrap_or_else(|e| Err(e.into()));
        let state = match r {
            Ok(()) => ("done", String::new(), now()),
            Err(e) => {
                tracing::warn!("restoring {} failed: {e:#}", b.name);
                notify::send(&ctx, Event::Backup, Level::Bad, About::backup(&b.kind, &b.target), &format!("Restoring {} failed", b.name), &format!("{e:#}"));
                ("failed", format!("{e:#}"), now())
            }
        };
        ctx.restores().insert(b.target.clone(), state);
    });
    Ok(())
}
async fn put_back(ctx: &Arc<Ctx>, b: &Backup) -> Result<()> {
    let (file, temp) = fetch(ctx, b).await?;
    let r = async {
        let safety = record(ctx, &b.kind, &b.target, "", "", "Made before a restore").await?;
        perform(ctx, &safety).await.context("the current data could not be saved first, so nothing was changed")?;
        let _slot = ctx.backup_slot.acquire().await?;
        let path = file.to_string_lossy();
        if b.kind == "database" {
            let d = databases::load(ctx, &b.target).await?;
            ensure!(d.engine == b.engine, "this backup is from {}, but the database is {}", b.engine, d.engine);
            let c = d.container_id.context("the database is not running")?;
            if let Some((_, back)) = databases::dump(&d.engine) {
                shell(r#"gzip -dc "$1" | docker exec -i "$2" sh -c "$3""#, &[&path, &c, back]).await?;
                return Ok(());
            }
            return swap_volume(ctx, &d.docker_volume, &path).await;
        }
        swap_volume(ctx, &b.target, &path).await
    }
    .await;
    if temp {
        _ = tokio::fs::remove_file(&file).await;
    }
    r
}
/// Unpacks next to the current files and swaps them only when all went well.
async fn swap_volume(ctx: &Ctx, volume: &str, file: &str) -> Result<()> {
    let path = mountpoint(volume).await?;
    let new = format!("{path}.hosty-new");
    shell_outside(r#"rm -rf "$2"; mkdir "$2"; tar -xzp --numeric-owner -C "$2" -f "$1""#, &[file, &new]).await.context("cannot unpack the backup, so nothing was changed")?;
    let users = users_of(volume).await?;
    for c in &users {
        ctx.docker.stop(c).await?;
    }
    let r = shell_outside(r#"rm -rf "$1.hosty-old"; mv "$1" "$1.hosty-old"; mv "$2" "$1" || { mv "$1.hosty-old" "$1"; exit 1; }; rm -rf "$1.hosty-old""#, &[&path, &new]).await;
    for c in &users {
        ctx.docker.start(c).await?;
    }
    r?;
    Ok(())
}

/// Backups cut off by a restart, and containers they left paused.
pub async fn recover(ctx: &Ctx) -> Result<()> {
    let n = ctx.db.write(|c| Ok(c.execute("UPDATE backups SET status='failed',error='hosty restarted during this backup',finished_at=? WHERE status='running'", [now()])?)).await?;
    if n > 0 {
        for c in ctx.docker.list().await?.iter().chain(&ctx.docker.databases().await?) {
            ctx.docker.unpause(&c.id).await?;
        }
    }
    if let Ok(mut all) = tokio::fs::read_dir(dir(ctx)).await {
        while let Some(f) = all.next_entry().await? {
            if f.file_name().to_string_lossy().starts_with('.') {
                _ = if f.file_type().await?.is_dir() { tokio::fs::remove_dir_all(f.path()).await } else { tokio::fs::remove_file(f.path()).await };
            }
        }
    }
    Ok(())
}
