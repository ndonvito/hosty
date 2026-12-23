//! In-place upgrades and restore points. The work itself is done by a shell
//! script outside this process (packaging/lib/restore-point), because it has to
//! go on when hosty stops, and to work when hosty does not start.
use crate::{
    Ctx,
    config::Config,
    db::{Db, now},
    notify,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use tokio::process::Command;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const SCRIPT: &str = "/usr/local/lib/hosty/restore-point";
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

/// 1.2.3 or 1.2.3-beta.4. The last number is the beta; the finished version comes after all of them.
fn parts(v: &str) -> Option<[u64; 4]> {
    let v = v.trim().trim_start_matches('v');
    let (v, beta) = match v.split_once("-beta.") {
        Some((v, n)) => (v, n.parse().ok().filter(|n| *n < u64::MAX)?),
        None => (v, u64::MAX),
    };
    let mut p = v.split('.').map(|x| x.parse().ok());
    let out = [p.next()??, p.next()??, p.next()??, beta];
    p.next().is_none().then_some(out)
}
pub fn newer(a: &str, b: &str) -> bool {
    matches!((parts(a), parts(b)), (Some(a), Some(b)) if a > b)
}

fn client() -> Result<reqwest::Client> {
    // GitHub sends downloads on to another host.
    Ok(reqwest::Client::builder()
        .user_agent("hosty")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()?)
}
async fn text(url: &str) -> Result<String> {
    let r = client()?.get(url).timeout(Duration::from_secs(20)).send().await.context("cannot reach the release server")?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        bail!("no release has been published yet");
    }
    ensure!(r.status().is_success(), "the release server answered {}", r.status());
    let t = r.text().await?;
    ensure!(t.len() < 10_000, "unexpected answer from the release server");
    Ok(t)
}

/// Whether this server also wants versions that are still being tested.
pub async fn beta(db: &Db) -> Result<bool> {
    Ok(db.setting("beta").await?.as_deref() == Some("on"))
}
pub async fn set_beta(ctx: &Ctx, on: bool) -> Result<()> {
    ctx.db.set_setting("beta", if on { "on" } else { "off" }.into()).await?;
    // What was found before may be a beta.
    ctx.db.set_setting("latest_version", String::new()).await
}
/// The newest published version. GitHub does not count betas as the latest one,
/// so the newest of them is also written to a release with the name "beta".
pub async fn latest(cfg: &Config, beta: bool) -> Result<String> {
    let stable = published(cfg, "latest/download").await?;
    if beta {
        match published(cfg, "download/beta").await {
            Ok(b) if newer(&b, &stable) => return Ok(b),
            Err(e) => tracing::info!("no beta version found: {e:#}"),
            _ => {}
        }
    }
    Ok(stable)
}
async fn published(cfg: &Config, place: &str) -> Result<String> {
    let v = text(&format!("{}/{place}/VERSION", cfg.releases)).await?;
    let v = v.trim().trim_start_matches('v').to_owned();
    ensure!(parts(&v).is_some(), "the release server sent no version");
    Ok(v)
}

/// Looks for a new version and remembers it, so the panel can offer it.
pub async fn look(ctx: &Ctx) -> Result<String> {
    let v = latest(&ctx.cfg, beta(&ctx.db).await?).await?;
    found(ctx, &v).await?;
    Ok(v)
}
/// Remembers the newest version, and tells about it once.
pub async fn found(ctx: &Ctx, v: &str) -> Result<()> {
    let before = ctx.db.setting("latest_version").await?;
    ctx.db.set_setting("latest_version", v.into()).await?;
    if newer(v, VERSION) && before.as_deref() != Some(v) {
        let text = format!("This server runs {VERSION}. Install it under Upgrades; your sites stay online.");
        notify::send(ctx, notify::Event::News, notify::Level::Info, notify::About::Upgrade, &format!("hosty {v} is available"), &text);
    }
    Ok(())
}
/// The version to offer, if a newer one was found.
pub async fn offer(ctx: &Ctx) -> Result<Option<String>> {
    Ok(ctx.db.setting("latest_version").await?.filter(|v| newer(v, VERSION)))
}

/// Downloads a release and compares it with its published checksum.
async fn download(cfg: &Config, version: &str, to: &Path) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" };
    let name = format!("hosty-linux-{arch}.tar.gz");
    let base = format!("{}/download/v{version}", cfg.releases);
    let sums = text(&format!("{base}/SHA256SUMS")).await?;
    let want = sums
        .lines()
        .find_map(|l| l.split_once(char::is_whitespace).filter(|(_, n)| n.trim() == name).map(|x| x.0.to_owned()))
        .with_context(|| format!("this release has no build for {arch}"))?;
    let mut r = client()?.get(format!("{base}/{name}")).send().await?.error_for_status().context("cannot download the release")?;
    let (mut f, mut hash, mut size) = (tokio::fs::File::create(to).await?, Sha256::new(), 0);
    while let Some(c) = r.chunk().await? {
        size += c.len() as u64;
        ensure!(size < MAX_DOWNLOAD, "the release is unexpectedly large");
        hash.update(&c);
        f.write_all(&c).await?;
    }
    f.sync_all().await?;
    ensure!(crate::crypto::hex(&hash.finalize()) == want.to_lowercase(), "the download is damaged or was changed, so it was not used");
    Ok(())
}

/// Unpacks a release into the data folder and returns its version.
async fn unpack(cfg: &Config, archive: &Path) -> Result<(std::path::PathBuf, String)> {
    let dir = cfg.data_dir.join("upgrade");
    _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await?;
    let o = Command::new("tar").arg("-xzf").arg(archive).arg("-C").arg(&dir).args(["--no-same-owner"]).output().await?;
    ensure!(o.status.success(), "cannot unpack the release: {}", String::from_utf8_lossy(&o.stderr).trim());
    // Archives made on Windows carry no permission to run.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("hosty"), std::fs::Permissions::from_mode(0o755)).context("this is not a hosty release")?;
    }
    let o = Command::new(dir.join("hosty")).arg("version").output().await.context("this release does not run on this server")?;
    let v = String::from_utf8_lossy(&o.stdout).trim().to_owned();
    ensure!(o.status.success() && parts(&v).is_some(), "this release does not run on this server");
    Ok((dir, v))
}

/// Starts the upgrade outside hosty. `file` is a local release archive.
pub async fn start(cfg: &Config, db: &Db, file: Option<&Path>) -> Result<String> {
    ensure!(!busy().await, "an upgrade is already running");
    let deploying: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM deployments WHERE status='running'", [], |r| r.get(0))?)).await?;
    ensure!(deploying == 0, "a deployment is running. Try again when it is finished.");
    let backing_up: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM backups WHERE status='running'", [], |r| r.get(0))?)).await?;
    ensure!(backing_up == 0, "a backup is running. Try again when it is finished.");
    let free = crate::monitor::server(&cfg.data_dir).disk.map(|(used, all)| all.saturating_sub(used));
    ensure!(free.is_none_or(|f| f > 500_000_000), "less than 500 MB of the disk is free. Make some room first, for example under Server settings.");
    let (dir, version) = if let Some(f) = file {
        unpack(cfg, f).await?
    } else {
        let v = latest(cfg, beta(db).await?).await?;
        ensure!(newer(&v, VERSION), "this is already the newest version");
        let archive = cfg.data_dir.join("upgrade.tar.gz");
        download(cfg, &v, &archive).await?;
        let (dir, found) = unpack(cfg, &archive).await?;
        _ = tokio::fs::remove_file(&archive).await;
        ensure!(found == v, "the release says it is version {found}, not {v}");
        (dir, found)
    };
    ensure!(!newer(VERSION, &version), "version {version} is older than this one. To go back, use a restore point.");
    detached("hosty-upgrade", &["upgrade", &dir.to_string_lossy()]).await?;
    Ok(version)
}

pub async fn restore(id: &str) -> Result<()> {
    ensure!(!busy().await, "an upgrade is running");
    ensure!(id.len() == 15 && id.bytes().all(|b| b.is_ascii_digit() || b == b'-'), "there is no such restore point");
    detached("hosty-upgrade", &["restore", id]).await
}
pub async fn create_point() -> Result<()> {
    let o = Command::new("systemd-run").args(["-q", "--collect", "--wait", "--pipe", "bash", SCRIPT, "create", "Made by hand"]).output().await?;
    ensure!(o.status.success(), "cannot save a restore point: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}
pub async fn busy() -> bool {
    Command::new("systemctl").args(["is-active", "-q", "hosty-upgrade.service"]).status().await.is_ok_and(|s| s.success())
}
/// systemd runs the script on its own, so stopping hosty does not stop it.
async fn detached(unit: &str, args: &[&str]) -> Result<()> {
    let o = Command::new("systemd-run")
        .args(["-q", "--collect", &format!("--unit={unit}"), "bash", SCRIPT])
        .args(args)
        .output()
        .await
        .context("cannot start the upgrade")?;
    ensure!(o.status.success(), "cannot start the upgrade: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

/// Runs the restore point script in the foreground.
pub fn script(args: &[&str]) -> Result<()> {
    let s = std::process::Command::new("bash").arg(SCRIPT).args(args).status()?;
    ensure!(s.success(), "that did not work");
    Ok(())
}
/// `hosty upgrade` on the command line: starts it and shows how it goes.
pub async fn from_terminal(file: Option<std::path::PathBuf>) -> Result<()> {
    let cfg = Config::load()?;
    let db = crate::db::Db::attach(&cfg.db_path())?;
    let version = start(&cfg, &db, file.as_deref()).await?;
    println!("Upgrading to {version}");
    let mut last = String::new();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let s = status(&cfg)["last"].take();
        let text = s["message"].as_str().unwrap_or_default().to_owned();
        if text != last {
            println!("  {text}");
            last = text;
        }
        if !busy().await {
            ensure!(s["state"] == "done", "the upgrade did not succeed");
            return Ok(());
        }
    }
}

/// Stops hosty from running with another key than the one its data was
/// encrypted with.
pub async fn check_key(ctx: &Ctx) -> Result<()> {
    match ctx.db.setting("key_check").await? {
        Some(s) => {
            ctx.crypto.decrypt("key", &s).with_context(|| format!("{} is not the key this data was encrypted with", ctx.cfg.key_file.display()))?;
            Ok(())
        }
        None => ctx.db.set_setting("key_check", ctx.crypto.encrypt("key", "hosty")).await,
    }
}

/// Puts a backup of hosty on this server, for example a new one. Apps are
/// deployed again; databases and volumes come back from their own backups.
pub fn restore_backup(file: &Path) -> Result<()> {
    let run = |c: &str, args: &[&str]| -> Result<()> {
        let s = std::process::Command::new(c).args(args).status().with_context(|| format!("cannot run {c}"))?;
        ensure!(s.success(), "{c} failed");
        Ok(())
    };
    let cfg = Config::load()?;
    let work = cfg.data_dir.join("restore-backup");
    _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let (from, to) = (file.to_string_lossy(), work.to_string_lossy());
    run("tar", &["-xzf", &from, "-C", &to, "--no-same-owner", "./hosty.db"]).context("this is not a backup of hosty")?;
    let new = work.join("hosty.db");
    let c = rusqlite::Connection::open(&new)?;
    let ok: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    ensure!(ok == "ok", "the backup is damaged: {ok}");
    let check = crate::db::get_setting(&c, "key_check")?.context("this is not a backup of hosty")?;
    drop(c);
    crate::crypto::Crypto::load_or_create(&cfg.key_file)?
        .decrypt("key", &check)
        .with_context(|| format!("the backup was encrypted with another key. Put the key you saved into {} first", cfg.key_file.display()))?;
    run("systemctl", &["stop", "hosty.service"])?;
    let old = cfg.data_dir.join("before-restore");
    _ = std::fs::remove_dir_all(&old);
    std::fs::create_dir_all(&old)?;
    for f in ["hosty.db", "hosty.db-wal", "hosty.db-shm"] {
        if cfg.data_dir.join(f).exists() {
            std::fs::rename(cfg.data_dir.join(f), old.join(f))?;
        }
    }
    std::fs::rename(&new, cfg.db_path())?;
    _ = std::fs::remove_dir_all(&work);
    run("systemctl", &["start", "hosty.service"])?;
    println!("The backup is in place. Your apps are being deployed again; open the panel to follow them.");
    println!("Databases and volumes are empty until you restore their own backups there.");
    Ok(())
}

pub fn status(cfg: &Config) -> Value {
    let read = |p: &Path| std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let mut points: Vec<Value> = std::fs::read_dir(cfg.data_dir.join("restore-points"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| read(&e.path().join("info.json")))
        .collect();
    points.sort_by_key(|p| std::cmp::Reverse(p["at"].as_i64()));
    json!({"version": VERSION, "last": read(&cfg.data_dir.join("upgrade.json")), "points": points})
}

/// An upgrade whose script was cut off, for example by a reboot, but whose
/// new version works. Called once hosty has run for a while.
pub async fn settle(ctx: &Ctx) {
    let pending = ctx.cfg.data_dir.join("upgrade-pending");
    if !pending.exists() || busy().await {
        return;
    }
    _ = std::fs::remove_file(ctx.cfg.data_dir.join("upgrade-pending.tries"));
    _ = std::fs::remove_file(&pending);
    let last = status(&ctx.cfg)["last"].take();
    let s = if last["to"] == VERSION {
        json!({"state": "done", "message": format!("Version {VERSION} is running. The server restarted during the upgrade, but nothing is missing."), "from": last["from"], "to": VERSION, "at": now()})
    } else {
        json!({"state": "failed", "message": format!("The server restarted before the upgrade was complete, so version {VERSION} is still running. You can try again."), "from": VERSION, "to": last["to"], "at": now()})
    };
    _ = crate::crypto::write_private(&ctx.cfg.data_dir.join("upgrade.json"), s.to_string().as_bytes());
}

/// A consistent copy of the database, also while hosty is running, whatever
/// version wrote it. A copy that is there already is replaced only by a good one.
pub fn snapshot(cfg: &Config, to: &Path) -> Result<()> {
    let new = to.with_extension("new");
    _ = std::fs::remove_file(&new);
    let made = copy_database(cfg, &new).and_then(|()| Ok(std::fs::rename(&new, to)?));
    if made.is_err() {
        _ = std::fs::remove_file(&new);
    }
    made
}
fn copy_database(cfg: &Config, to: &Path) -> Result<()> {
    let c = rusqlite::Connection::open_with_flags(
        cfg.db_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    c.busy_timeout(Duration::from_secs(20))?;
    c.execute("VACUUM INTO ?", [to.to_string_lossy()]).context("cannot copy the database")?;
    let copy = rusqlite::Connection::open(to)?;
    let ok: String = copy.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    ensure!(ok == "ok", "the copy of the database is damaged: {ok}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(newer("1.10.0", "1.9.9") && newer("v2.0.0", "1.0.0"));
        assert!(!newer("1.0.0", "1.0.0") && !newer("1.0", "0.9.0") && !newer("1.0.0-rc1", "0.1.0"));
        assert!(newer("0.6.0-beta.1", "0.5.9") && newer("0.6.0-beta.10", "0.6.0-beta.9") && newer("0.6.0", "0.6.0-beta.10"));
        assert!(!newer("0.6.0-beta.1", "0.6.0") && !newer("0.6.0-beta.", "0.1.0"));
    }
    #[test]
    fn a_failed_copy_keeps_the_one_before() {
        let dir = std::env::temp_dir().join(format!("hosty-snapshot-{}", crate::crypto::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = Config { data_dir: dir.clone(), ..Config::load().unwrap() };
        rusqlite::Connection::open(cfg.db_path()).unwrap().execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)").unwrap();
        let copy = dir.join("copy.db");
        snapshot(&cfg, &copy).unwrap();
        let good = std::fs::read(&copy).unwrap();
        std::fs::write(cfg.db_path(), "this is not a database, but long enough to look at").unwrap();
        assert!(snapshot(&cfg, &copy).is_err());
        assert_eq!(std::fs::read(&copy).unwrap(), good);
        assert!(!dir.join("copy.new").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
