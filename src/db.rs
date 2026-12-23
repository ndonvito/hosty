use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_init.sql"),
    include_str!("../migrations/002_core.sql"),
    include_str!("../migrations/003_scopes.sql"),
    include_str!("../migrations/004_tokens.sql"),
    include_str!("../migrations/005_database_cpu.sql"),
    include_str!("../migrations/006_disk.sql"),
    include_str!("../migrations/007_owners.sql"),
    include_str!("../migrations/008_copies.sql"),
    include_str!("../migrations/009_build_cache.sql"),
    include_str!("../migrations/010_security.sql"),
];

/// One writer connection and two readers. SQLite in WAL mode lets readers work
/// while a write is in progress.
#[derive(Clone)]
pub struct Db {
    writer: Arc<Mutex<Connection>>,
    readers: Arc<[Mutex<Connection>; 2]>,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn open(path: &Path) -> Result<Connection> {
    let c = Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    c.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;
         PRAGMA cache_size=-2000; PRAGMA temp_store=MEMORY;",
    )?;
    Ok(c)
}

fn lock(m: &Mutex<Connection>) -> std::sync::MutexGuard<'_, Connection> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let mut w = open(path)?;
        let current: usize = w.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        anyhow::ensure!(
            current <= MIGRATIONS.len(),
            "the database was created by a newer version of hosty"
        );
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            let tx = w.transaction()?;
            tx.execute_batch(sql)
                .with_context(|| format!("migration {} failed", i + 1))?;
            tx.pragma_update(None, "user_version", i + 1)?;
            tx.commit()?;
        }
        Ok(Self {
            writer: Arc::new(Mutex::new(w)),
            readers: Arc::new([Mutex::new(open(path)?), Mutex::new(open(path)?)]),
        })
    }

    /// Opens the database of a running hosty without changing its structure.
    pub fn attach(path: &Path) -> Result<Self> {
        anyhow::ensure!(path.exists(), "hosty has no data on this server");
        Ok(Self {
            writer: Arc::new(Mutex::new(open(path)?)),
            readers: Arc::new([Mutex::new(open(path)?), Mutex::new(open(path)?)]),
        })
    }

    /// Runs `f` in a transaction. An error rolls everything back.
    pub async fn write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let w = self.writer.clone();
        tokio::task::spawn_blocking(move || {
            let mut c = lock(&w);
            let tx = c.transaction()?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        })
        .await?
    }

    pub async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let r = self.readers.clone();
        tokio::task::spawn_blocking(move || {
            if let Ok(c) = r[0].try_lock() {
                return f(&c);
            }
            f(&lock(&r[1]))
        })
        .await?
    }

    /// Refreshes the statistics SQLite plans queries with.
    pub async fn optimize(&self) -> Result<()> {
        let w = self.writer.clone();
        tokio::task::spawn_blocking(move || Ok(lock(&w).execute_batch("PRAGMA optimize")?)).await?
    }
    pub async fn setting(&self, key: &'static str) -> Result<Option<String>> {
        self.read(move |c| get_setting(c, key)).await
    }
    pub async fn set_setting(&self, key: &'static str, value: String) -> Result<()> {
        self.write(move |c| set_setting(c, key, &value)).await
    }
}

pub fn get_setting(c: &Connection, key: &str) -> Result<Option<String>> {
    Ok(c.query_row("SELECT value FROM settings WHERE key=?", [key], |r| {
        r.get(0)
    })
    .optional()?)
}
pub fn set_setting(c: &Connection, key: &str, value: &str) -> Result<()> {
    c.execute(
        "INSERT INTO settings VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Collects a query into a vector.
pub fn rows<T>(
    c: &Connection,
    sql: &str,
    p: impl rusqlite::Params,
    f: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut s = c.prepare_cached(sql)?;
    let v = s.query_map(p, f)?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn migrates_and_rolls_back() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.db");
        let db = Db::open(&p).unwrap();
        db.set_setting("a", "1".into()).await.unwrap();
        let failed: Result<()> = db
            .write(|c| {
                set_setting(c, "a", "2")?;
                anyhow::bail!("stop")
            })
            .await;
        assert!(failed.is_err());
        assert_eq!(db.setting("a").await.unwrap().as_deref(), Some("1"));
        drop(db);
        Db::open(&p).unwrap();
    }
    #[test]
    fn older_channels_keep_what_they_had() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.db");
        let c = Connection::open(&p).unwrap();
        for m in &MIGRATIONS[..2] {
            c.execute_batch(m).unwrap();
        }
        c.execute_batch("INSERT INTO channels VALUES ('a','discord','A','x','down,server',1),('b','discord','B','x','down',1); PRAGMA user_version=2;").unwrap();
        drop(c);
        Db::open(&p).unwrap();
        let c = Connection::open(&p).unwrap();
        let v = rows(&c, "SELECT events,all_projects FROM channels ORDER BY id", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))).unwrap();
        assert_eq!(v, [("down,server,certificate,disk,security".into(), true), ("down,disk".into(), true)]);
    }
}
