//! How much of the disk each app and database uses: its volumes, the files its
//! containers wrote, and for Compose apps the folder next to the Compose file.
//! Images are not counted, because several apps can share them.
use crate::{
    Ctx, compose,
    db::{self, now},
    docker::{Owner, Volume},
    notify::{self, About, Event, Level},
};
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

const MB: i64 = 1_048_576;

struct Thing {
    id: String,
    name: String,
    database: bool,
    slug: String,
    volumes: Vec<String>,
    warn_mb: Option<i64>,
    warned: bool,
}

/// Files with holes, such as disk images, take less than their length.
#[cfg(unix)]
fn taken(m: &std::fs::Metadata) -> i64 {
    std::os::unix::fs::MetadataExt::blocks(m) as i64 * 512
}
#[cfg(not(unix))]
fn taken(m: &std::fs::Metadata) -> i64 {
    m.len() as i64
}
/// Bytes that the files in a folder take, without following links.
pub fn folder(p: &Path) -> i64 {
    let Ok(all) = std::fs::read_dir(p) else { return 0 };
    all.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => folder(&e.path()),
            Ok(m) => taken(&m),
            Err(_) => 0,
        })
        .sum()
}

/// Measures everything, remembers it and warns. Every file of every volume
/// is looked at for this, so once an hour is enough.
pub async fn measure(ctx: &Ctx) -> Result<()> {
    let (all, written) = (ctx.docker.volumes().await?, ctx.docker.written().await?);
    let things: Vec<Thing> = ctx
        .db
        .read(|c| {
            db::rows(
                c,
                "SELECT id,name,0,slug,(SELECT json_group_array(docker_name) FROM volumes WHERE app_id=apps.id),disk_warn_mb,disk_warned FROM apps
                 UNION ALL SELECT id,name,1,slug,json_array(docker_volume),disk_warn_mb,disk_warned FROM databases",
                [],
                |r| {
                    let volumes: String = r.get(4)?;
                    Ok(Thing { id: r.get(0)?, name: r.get(1)?, database: r.get(2)?, slug: r.get(3)?, volumes: serde_json::from_str(&volumes).unwrap_or_default(), warn_mb: r.get(5)?, warned: r.get(6)? })
                },
            )
        })
        .await?;
    let mut containers: HashMap<String, i64> = HashMap::new();
    for (owner, n) in written {
        if let Owner::App(id) | Owner::Database(id) = owner {
            *containers.entry(id).or_default() += n;
        }
    }
    let mut rows = vec![];
    for t in things {
        let project = compose::project(&t.slug);
        let mut volumes = 0;
        // One after the other, so that the disk has time for the apps.
        for v in all.iter().filter(|v| t.volumes.contains(&v.name) || !t.database && v.compose.as_deref() == Some(&project)) {
            volumes += ctx.docker.volume_size(v).await?;
        }
        let dir = compose::dir(ctx, &t.id);
        let files = if t.database { 0 } else { tokio::task::spawn_blocking(move || folder(&dir)).await? };
        let used = volumes + files + containers.get(&t.id).copied().unwrap_or(0);
        let warned = warn(ctx, &t, used);
        rows.push((t.id, t.database, used, warned, t.warn_mb));
    }
    ctx.db
        .write(move |c| {
            for (id, database, used, warned, limit) in rows {
                let table = if database { "databases" } else { "apps" };
                // A limit changed meanwhile starts anew.
                c.execute(&format!("UPDATE {table} SET disk_used=?1,disk_warned=CASE WHEN disk_warn_mb IS ?3 THEN ?2 ELSE 0 END WHERE id=?4"), params![used, warned, limit, id])?;
            }
            Ok(())
        })
        .await?;
    ctx.db.set_setting("disk_measured", now().to_string()).await
}

/// Tells the owner once when something passes its limit, and once when it is
/// well below again. Returns whether the owner knows about it.
fn warn(ctx: &Ctx, t: &Thing, used: i64) -> bool {
    let Some(limit) = t.warn_mb else { return false };
    let name = if t.database { format!("Database {}", t.name) } else { t.name.clone() };
    let about = if t.database { About::Database(t.id.clone()) } else { About::App(t.id.clone()) };
    let text = format!("It uses {} MB; you asked for a message at {limit} MB.", used / MB);
    if !t.warned && used >= limit * MB {
        notify::send(ctx, Event::Disk, Level::Bad, about, &format!("{name} uses a lot of disk space"), &format!("{text} Nothing is stopped or deleted."));
        return true;
    }
    if t.warned && used < limit * MB / 10 * 9 {
        notify::send(ctx, Event::Disk, Level::Good, about, &format!("{name} uses less disk space again"), &text);
        return false;
    }
    t.warned
}

// --- Data that stayed when its app or database was deleted ---

/// Remembers what it belonged to; Docker only knows the name of the volume.
pub fn keep(c: &Connection, key: &str, label: &str) -> Result<()> {
    c.execute("INSERT OR REPLACE INTO kept_data VALUES (?,?,?)", params![key, label, now()])?;
    Ok(())
}
#[derive(Serialize)]
pub struct Kept {
    /// A volume, or the id of an app whose Compose files are still there.
    pub key: String,
    pub label: Option<String>,
    pub at: Option<i64>,
    pub size: i64,
}
enum Place {
    Volume(Volume),
    Files(PathBuf),
}
/// Volumes and folders made by hosty that nothing uses any more.
async fn unused(ctx: &Ctx) -> Result<Vec<(String, Place)>> {
    // Before asking the database: something new is in there before it has a volume.
    let all = ctx.docker.volumes().await?;
    let root = compose::dir(ctx, "");
    let folders: Vec<String> = std::fs::read_dir(&root).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    let (used, apps) = ctx
        .db
        .read(|c| {
            let used = db::rows(c, "SELECT docker_name FROM volumes UNION SELECT docker_volume FROM databases", [], |r| r.get::<_, String>(0))?;
            let apps = db::rows(c, "SELECT id,slug FROM apps", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            Ok((used.into_iter().collect::<HashSet<_>>(), apps))
        })
        .await?;
    let projects: HashSet<String> = apps.iter().map(|a| compose::project(&a.1)).collect();
    let volumes = all.into_iter().filter(|v| match &v.compose {
        Some(p) => p.starts_with("hosty-") && !projects.contains(p),
        None => v.ours && !used.contains(&v.name),
    });
    let folders = folders.into_iter().filter(|f| !apps.iter().any(|a| a.0 == *f));
    Ok(volumes.map(|v| (v.name.clone(), Place::Volume(v))).chain(folders.map(|f| { let p = root.join(&f); (f, Place::Files(p)) })).collect())
}
pub async fn kept(ctx: &Ctx) -> Result<Vec<Kept>> {
    let labels: HashMap<String, (String, i64)> = ctx.db.read(|c| Ok(db::rows(c, "SELECT key,label,at FROM kept_data", [], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.into_iter().collect())).await?;
    let mut out = vec![];
    for (key, place) in unused(ctx).await? {
        let (project, size) = match place {
            Place::Volume(v) => (v.compose.clone(), ctx.docker.volume_size(&v).await?),
            Place::Files(p) => (None, tokio::task::spawn_blocking(move || folder(&p)).await?),
        };
        let from = labels.get(&key).or_else(|| labels.get(&project?)).cloned();
        out.push(Kept { key, size, at: from.as_ref().map(|f| f.1), label: from.map(|f| f.0) });
    }
    out.sort_by_key(|k| std::cmp::Reverse(k.size));
    Ok(out)
}
/// Looks again first, so that only something unused is ever deleted.
pub async fn forget(ctx: &Ctx, key: &str) -> Result<()> {
    let (_, place) = unused(ctx).await?.into_iter().find(|k| k.0 == key).context("this data is in use or already gone")?;
    match place {
        Place::Volume(v) => ctx.docker.remove_volume(&v.name).await?,
        Place::Files(p) => tokio::fs::remove_dir_all(p).await?,
    }
    let key = key.to_owned();
    ctx.db.write(move |c| Ok(c.execute("DELETE FROM kept_data WHERE key=?", [key])?)).await?;
    Ok(())
}
