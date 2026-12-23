//! Everything that happens on a clock: samples, cron jobs, backups, alerts and
//! cleaning up.
use crate::{
    Ctx, auth, backups, cron,
    db::{self, now},
    disk, git, harden, monitor,
    notify::{self, About, Event, Level},
    stats, upgrade, watch,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

const KEEP_METRICS: i64 = 7 * 86400;

const INTERRUPTED: &str = "hosty restarted while this ran";

#[derive(Default)]
struct Memory {
    /// CPU time at the last sample: microseconds, or (busy, all) ticks.
    cpu: HashMap<String, (i64, u64)>,
    server_cpu: Option<(u64, u64)>,
    /// How many minutes in a row an app has been down.
    down: HashMap<String, u32>,
    /// Running databases, unless Docker did not answer.
    databases: Option<HashSet<String>>,
    disk_full: bool,
    /// How many minutes in a row there has been too little memory.
    memory_full: u32,
    /// When the disk use of apps was last measured, and whether that still goes on.
    measured: Option<i64>,
    measuring: Arc<AtomicBool>,
}

pub async fn run(ctx: Arc<Ctx>) {
    if let Err(e) = ctx.stats.load(&ctx).await {
        tracing::error!("cannot load the statistics: {e:#}");
    }
    let mut m = Memory::default();
    let mut last = now();
    let mut started = false;
    loop {
        tokio::time::sleep(Duration::from_secs((60 - now().rem_euclid(60)).max(1) as u64)).await;
        let at = now();
        // A step can fail, for example while Docker restarts, without holding up the others.
        for (what, r) in [
            ("save statistics", ctx.stats.flush(&ctx).await),
            ("measure usage", sample(&ctx, &mut m, at).await),
            ("check apps", alerts(&ctx, &mut m).await),
            ("start cron jobs", crons(&ctx, last, at).await),
            ("start backups", plans(&ctx, at).await),
        ] {
            if let Err(e) = r {
                tracing::warn!("cannot {what}: {e:#}");
            }
        }
        if !started {
            started = true;
            upgrade::settle(&ctx).await;
            if let Err(e) = news(&ctx).await {
                tracing::warn!("cannot tell what is new: {e:#}");
            }
            let ctx = ctx.clone();
            tokio::spawn(async move {
                // Development machines have none of this.
                if let Err(e) = harden::status(&ctx).await {
                    tracing::info!("cannot look at the security of this server: {e:#}");
                }
                look(&ctx).await;
                git::follow_all(&ctx).await;
            });
        }
        if m.measured.is_none_or(|t| at - t >= 3600) && !m.measuring.swap(true, Relaxed) {
            m.measured = Some(at);
            let (ctx, busy) = (ctx.clone(), m.measuring.clone());
            tokio::spawn(async move {
                if let Err(e) = disk::measure(&ctx).await {
                    tracing::warn!("cannot measure the disk use of apps: {e:#}");
                }
                busy.store(false, Relaxed);
            });
        }
        if at.div_euclid(86400) != last.div_euclid(86400)
            && let Err(e) = tidy(&ctx).await
        {
            tracing::warn!("cannot clean up: {e:#}");
        }
        last = at;
    }
}

/// Stores one row per running container and one for the server.
async fn sample(ctx: &Ctx, m: &mut Memory, at: i64) -> Result<()> {
    let s = monitor::server(&ctx.cfg.data_dir);
    let mut rows: Vec<(String, f64, i64, i64)> = vec![];
    if let (Some(cpu), Some(memory)) = (s.cpu, s.memory) {
        if let Some(b) = m.server_cpu.filter(|b| cpu.1 > b.1) {
            let busy = cpu.0.saturating_sub(b.0) as f64 / (cpu.1 - b.1) as f64;
            rows.push(("server".into(), busy * 100., memory.0 as i64, s.disk.map_or(0, |d| d.0 as i64)));
        }
        m.server_cpu = Some(cpu);
    }
    m.databases = None;
    let mut up = HashSet::new();
    let mut pids = ctx.pids().clone();
    let databases = ctx.db.read(|c| db::rows(c, "SELECT id,container_id FROM databases WHERE container_id IS NOT NULL AND desired='running'", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))).await?;
    for (id, container) in databases {
        if let Some(pid) = ctx.docker.inspect(&container).await?.filter(|s| s.running).and_then(|s| s.pid) {
            up.insert(id.clone());
            pids.insert(id, pid);
        }
    }
    m.databases = Some(up);
    m.cpu.retain(|k, _| pids.contains_key(k));
    for (id, pid) in pids {
        let u = monitor::container(pid);
        let (Some(cpu), Some(memory)) = (u.cpu_usec, u.memory) else { continue };
        // Percent of one core. The total starts again with a new container.
        if let Some((t, before)) = m.cpu.insert(id.clone(), (at, cpu)).filter(|(t, b)| *t < at && *b <= cpu) {
            rows.push((id, (cpu - before) as f64 / (at - t) as f64 / 10_000., memory as i64, 0));
        }
    }
    ctx.db
        .write(move |c| {
            let mut s = c.prepare_cached("INSERT OR REPLACE INTO metrics VALUES (?1,?2,?3,?4,coalesce((SELECT disk_used FROM apps WHERE id=?1),(SELECT disk_used FROM databases WHERE id=?1),?5))")?;
            for (id, cpu, memory, disk) in rows {
                s.execute(params![id, at - at.rem_euclid(60), cpu, memory, disk])?;
            }
            Ok(())
        })
        .await
}

async fn alerts(ctx: &Ctx, m: &mut Memory) -> Result<()> {
    let apps: Vec<(String, String)> = ctx
        .db
        .read(|c| {
            db::rows(
                c,
                "SELECT id,name FROM apps a WHERE desired='running' AND container_id IS NOT NULL AND NOT EXISTS
                 (SELECT 1 FROM deployments WHERE app_id=a.id AND status='running')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .await?;
    let mut up = ctx.pids().keys().cloned().collect::<HashSet<_>>();
    let mut all: Vec<_> = apps.into_iter().map(|(id, name)| (About::App(id.clone()), id, name)).collect();
    if let Some(running) = &m.databases {
        up.extend(running.iter().cloned());
        let databases: Vec<(String, String)> = ctx.db.read(|c| db::rows(c, "SELECT id,name FROM databases WHERE desired='running' AND state='ready'", [], |r| Ok((r.get(0)?, r.get(1)?)))).await?;
        let restoring: HashSet<String> = ctx.restores().iter().filter(|r| r.1.0 == "running").map(|r| r.0.clone()).collect();
        all.extend(databases.into_iter().filter(|d| !restoring.contains(&d.0)).map(|(id, name)| (About::Database(id.clone()), id, format!("Database {name}"))));
        m.down.retain(|id, _| all.iter().any(|a| a.1 == *id));
    }
    for (about, id, name) in all {
        if up.contains(&id) {
            if m.down.remove(&id).is_some_and(|n| n >= 2) {
                notify::send(ctx, Event::Down, Level::Good, about, &format!("{name} is running again"), "");
            }
            continue;
        }
        let n = m.down.entry(id).or_insert(0);
        *n += 1;
        if *n == 2 {
            notify::send(ctx, Event::Down, Level::Bad, about, &format!("{name} is down"), "It stopped and did not come back by itself. Its log in hosty shows why.");
        }
    }
    let s = monitor::server(&ctx.cfg.data_dir);
    if let Some((used, all)) = s.memory.filter(|d| d.1 > 0) {
        let part = used * 100 / all;
        // A short peak is normal, for example during a build.
        if part >= 95 || m.memory_full >= 5 && part >= 85 {
            m.memory_full += 1;
        } else {
            m.memory_full = 0;
        }
        if m.memory_full == 5 {
            notify::send(ctx, Event::Server, Level::Bad, About::Server, "The server is running out of memory", &format!("{part}% has been in use for 5 minutes. Apps become slow, or are stopped by the system."));
        }
    }
    if let Some((used, all)) = s.disk.filter(|d| d.1 > 0) {
        let part = used * 100 / all;
        if part >= 90 && !m.disk_full {
            m.disk_full = true;
            notify::send(ctx, Event::Server, Level::Bad, About::Server, "The server's disk is almost full", &format!("{part}% is in use. Builds, databases and backups fail when it is full."));
            clean(ctx).await?;
        } else if part < 85 {
            m.disk_full = false;
        }
    }
    Ok(())
}

pub async fn clean(ctx: &Ctx) -> Result<i64> {
    let _slot = ctx.build_slot.acquire().await?;
    ctx.docker.clean().await
}

async fn crons(ctx: &Arc<Ctx>, last: i64, at: i64) -> Result<()> {
    let all: Vec<(String, String)> = ctx
        .db
        .read(|c| {
            db::rows(
                c,
                "SELECT c.id,c.schedule FROM crons c JOIN apps a ON a.id=c.app_id WHERE c.enabled=1 AND c.running=0 AND a.desired='running' AND a.container_id IS NOT NULL",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .await?;
    // After a pause, such as a sleeping laptop, missed minutes are skipped.
    let since = last.max(at - 120);
    for (id, schedule) in all {
        if cron::Schedule::parse(&schedule).ok().and_then(|s| s.next(since)).is_some_and(|n| n <= at) {
            let ctx = ctx.clone();
            tokio::spawn(async move {
                if let Err(e) = run_cron(&ctx, &id).await {
                    tracing::warn!("cron job failed: {e:#}");
                }
            });
        }
    }
    Ok(())
}
/// Runs a cron job inside its app's container.
pub async fn run_cron(ctx: &Ctx, id: &str) -> Result<()> {
    let i = id.to_owned();
    let (container, app, command, failed) = ctx
        .db
        .write(move |c| {
            let n = c.execute("UPDATE crons SET running=1,last_run=? WHERE id=? AND running=0", params![now(), i])?;
            ensure!(n == 1, "this job is still running");
            Ok(c.query_row(
                "SELECT a.container_id,a.id,c.command,coalesce(c.last_code,0)<>0 AND c.last_output<>? FROM crons c JOIN apps a ON a.id=c.app_id WHERE c.id=?",
                [INTERRUPTED, &i],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, bool>(3)?)),
            )?)
        })
        .await?;
    let r = match container {
        Some(c) => ctx.docker.exec(&c, &command, Duration::from_secs(3600)).await,
        None => Err(anyhow::anyhow!("the app has not been deployed yet")),
    };
    let (code, out) = r.unwrap_or_else(|e| (-1, format!("{e:#}")));
    // Only when it changes, because a job may run every minute.
    let short: String = command.chars().take(80).collect();
    if code != 0 && !failed {
        let end = &out[out.floor_char_boundary(out.len().saturating_sub(600))..];
        notify::send(ctx, Event::Cron, Level::Bad, About::App(app), &format!("Cron job failed: {short}"), &format!("{end}\nThe next message comes when it works again."));
    } else if code == 0 && failed {
        notify::send(ctx, Event::Cron, Level::Good, About::App(app), &format!("Cron job works again: {short}"), "");
    }
    let start = out.floor_char_boundary(out.len().saturating_sub(4000));
    let (i, out) = (id.to_owned(), out[start..].to_owned());
    ctx.db
        .write(move |c| {
            c.execute("UPDATE crons SET running=0,last_code=?,last_output=? WHERE id=?", params![code, out, i])?;
            Ok(())
        })
        .await
}

async fn plans(ctx: &Arc<Ctx>, at: i64) -> Result<()> {
    let all: Vec<(String, String, String, String, String, i64)> = ctx
        .db
        .read(|c| {
            db::rows(c, "SELECT id,kind,target,place,schedule,max(last_run,created_at) FROM backup_plans", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
        })
        .await?;
    for (id, kind, target, place, schedule, last) in all {
        // A backup missed while the server was off is made now.
        if cron::Schedule::parse(&schedule)?.next(last).is_some_and(|n| n <= at) {
            let i = id.clone();
            ctx.db.write(move |c| Ok(c.execute("UPDATE backup_plans SET last_run=? WHERE id=?", params![at, i])?)).await?;
            if let Err(e) = backups::start(ctx, &kind, &target, &place, &id).await {
                tracing::warn!("cannot start a backup: {e:#}");
                notify::send(ctx, Event::Backup, Level::Bad, About::backup(&kind, &target), "A backup could not start", &format!("{e:#}"));
            }
        }
    }
    Ok(())
}

/// What happened to the server while hosty was not running.
async fn news(ctx: &Ctx) -> Result<()> {
    let boot = tokio::fs::read_to_string("/proc/sys/kernel/random/boot_id").await.unwrap_or_default().trim().to_owned();
    let say = |title: &str, text: &str| notify::send(ctx, Event::News, Level::Info, About::Server, title, text);
    if ctx.db.setting("boot").await?.is_some_and(|b| b != boot) {
        say("The server restarted", "hosty is running again.");
    }
    let version = env!("CARGO_PKG_VERSION");
    if let Some(old) = ctx.db.setting("version").await?.filter(|v| upgrade::newer(version, v)) {
        say(&format!("hosty was upgraded to {version}"), &format!("From version {old}."));
    }
    ctx.db.set_setting("boot", boot).await?;
    ctx.db.set_setting("version", version.into()).await?;
    let last = upgrade::status(&ctx.cfg)["last"].take();
    let at = last["at"].to_string();
    if last["state"] == "failed" && last["at"].as_i64().is_some_and(|a| a > now() - 3600) && ctx.db.setting("upgrade_failed").await?.as_deref() != Some(&at) {
        notify::send(ctx, Event::Server, Level::Bad, About::Upgrade, "Upgrading hosty failed", last["message"].as_str().unwrap_or_default());
        ctx.db.set_setting("upgrade_failed", at).await?;
    }
    Ok(())
}

/// Asks for a new version of hosty. It is only offered, never installed unasked.
async fn look(ctx: &Ctx) {
    if let Err(e) = upgrade::look(ctx).await {
        tracing::info!("cannot look for a new version of hosty: {e:#}");
    }
}

/// Once a day.
async fn tidy(ctx: &Arc<Ctx>) -> Result<()> {
    let c = ctx.clone();
    tokio::spawn(async move {
        look(&c).await;
        git::follow_all(&c).await;
    });
    let logs = ctx
        .db
        .write(|c| {
            c.execute("DELETE FROM metrics WHERE at<?", [now() - KEEP_METRICS])?;
            c.execute("DELETE FROM sessions WHERE expires_at<? OR last_seen<?", [now(), now() - auth::IDLE_DAYS * 86400])?;
            watch::tidy(c)?;
            c.execute("DELETE FROM invites WHERE expires_at<?", [now()])?;
            c.execute("DELETE FROM gone_hosts WHERE at<?", [now() - 365 * 86400])?;
            // Certificates of deleted apps stay until they expire.
            c.execute("DELETE FROM certs WHERE not_after<? AND host NOT IN (SELECT host FROM domains) AND host NOT IN (SELECT value FROM settings WHERE key='panel_domain')", [now()])?;
            stats::trim(c)?;
            // The last 100 deployments of an app are plenty.
            let old = db::rows(
                c,
                "SELECT id FROM (SELECT id,status,image,row_number() OVER (PARTITION BY app_id ORDER BY created_at DESC) n FROM deployments)
                 WHERE n>100 AND image='' AND status NOT IN ('live','queued','running')",
                [],
                |r| r.get::<_, String>(0),
            )?;
            for id in &old {
                c.execute("DELETE FROM deployments WHERE id=?", [id])?;
            }
            Ok(old)
        })
        .await?;
    for id in logs {
        _ = tokio::fs::remove_file(ctx.cfg.log_path(&id)).await;
    }
    ctx.copies.tidy(ctx).await?;
    ctx.db.optimize().await?;
    let freed = clean(ctx).await?;
    if freed > 0 {
        tracing::info!("cleaned up {} MB of old images and build data", freed / 1_000_000);
    }
    Ok(())
}

/// Samples for a chart: (time, CPU percent, memory, disk), at most 180 points.
pub async fn history(ctx: &Ctx, target: String, hours: i64) -> Result<Vec<(i64, f64, i64, i64)>> {
    let from = now() - hours.clamp(1, 168) * 3600;
    let step = ((now() - from) / 180).max(60);
    ctx.db
        .read(move |c| {
            db::rows(
                c,
                "SELECT at/?3*?3 t,avg(cpu),cast(avg(memory) AS INTEGER),max(disk) FROM metrics WHERE target=?1 AND at>=?2 GROUP BY t ORDER BY t",
                params![target, from, step],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
        })
        .await
}

/// Jobs that were running when hosty stopped.
pub async fn recover(ctx: &Ctx) -> Result<()> {
    ctx.db.write(|c| Ok(c.execute("UPDATE crons SET running=0,last_code=-1,last_output=? WHERE running=1", [INTERRUPTED])?)).await?;
    Ok(())
}
pub async fn cron_app(ctx: &Ctx, id: &str) -> Result<String> {
    let i = id.to_owned();
    ctx.db.read(move |c| Ok(c.query_row("SELECT app_id FROM crons WHERE id=?", [i], |r| r.get(0)).optional()?)).await?.context("this job no longer exists")
}
