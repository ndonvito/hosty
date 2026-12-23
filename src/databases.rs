//! Managed databases: one container and one volume each, reachable by name
//! from the apps of the same project.
use crate::{
    Ctx,
    db::{self, now},
    deploy,
    docker::RunSpec,
    notify::{self, About, Event, Level},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use std::{sync::Arc, time::Duration};

pub struct Engine {
    pub id: &'static str,
    /// The newest first; it is the default.
    pub versions: &'static [&'static str],
    pub port: u16,
    path: &'static str,
}
pub const ENGINES: &[Engine] = &[
    Engine { id: "postgres", versions: &["17", "16"], port: 5432, path: "/var/lib/postgresql/data" },
    Engine { id: "mysql", versions: &["8.4"], port: 3306, path: "/var/lib/mysql" },
    Engine { id: "mariadb", versions: &["11.8", "11.4"], port: 3306, path: "/var/lib/mysql" },
    Engine { id: "mongodb", versions: &["8.0", "7.0"], port: 27017, path: "/data/db" },
    Engine { id: "redis", versions: &["8", "7.4"], port: 6379, path: "/data" },
];
pub fn engine(id: &str) -> Result<&'static Engine> {
    ENGINES.iter().find(|e| e.id == id).context("unknown database type")
}

#[derive(Clone, Serialize)]
pub struct Database {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub slug: String,
    pub engine: String,
    pub version: String,
    #[serde(skip)]
    password: String,
    pub docker_volume: String,
    pub container_id: Option<String>,
    pub desired: String,
    pub state: String,
    pub error: String,
    pub mem_limit_mb: Option<i64>,
    pub cpu_limit: Option<f64>,
    /// Send a message when it uses this much of the disk.
    pub disk_warn_mb: Option<i64>,
    /// Bytes, measured every hour.
    pub disk_used: Option<i64>,
    pub public_port: Option<u16>,
    pub created_at: i64,
}
impl Database {
    pub fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            project_id: r.get("project_id")?,
            name: r.get("name")?,
            slug: r.get("slug")?,
            engine: r.get("engine")?,
            version: r.get("version")?,
            password: r.get("password")?,
            docker_volume: r.get("docker_volume")?,
            container_id: r.get("container_id")?,
            desired: r.get("desired")?,
            state: r.get("state")?,
            error: r.get("error")?,
            mem_limit_mb: r.get("mem_limit_mb")?,
            cpu_limit: r.get("cpu_limit")?,
            disk_warn_mb: r.get("disk_warn_mb")?,
            disk_used: r.get("disk_used")?,
            public_port: r.get("public_port")?,
            created_at: r.get("created_at")?,
        })
    }
    pub fn get(c: &Connection, id: &str) -> Result<Option<Self>> {
        Ok(c.query_row("SELECT * FROM databases WHERE id=?", [id], Self::from_row).optional()?)
    }
    pub fn password(&self, ctx: &Ctx) -> Result<String> {
        ctx.crypto.decrypt(&format!("database:{}", self.id), &self.password)
    }
    /// The address apps use. `outside` is for connections from other computers.
    pub fn url(&self, ctx: &Ctx, outside: bool) -> Result<String> {
        let (host, port) = match (outside, self.public_port) {
            (true, Some(p)) => (ctx.cfg.public_ip.clone(), p),
            (true, None) => bail!("this database is not reachable from outside"),
            _ => (self.slug.clone(), engine(&self.engine)?.port),
        };
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        let p = self.password(ctx)?;
        Ok(match self.engine.as_str() {
            "postgres" => format!("postgres://app:{p}@{host}:{port}/app"),
            "mongodb" => format!("mongodb://app:{p}@{host}:{port}/app?authSource=admin"),
            "redis" => format!("redis://default:{p}@{host}:{port}/0"),
            _ => format!("mysql://app:{p}@{host}:{port}/app"),
        })
    }
}

pub async fn load(ctx: &Ctx, id: &str) -> Result<Database> {
    let i = id.to_owned();
    ctx.db.read(move |c| Database::get(c, &i)).await?.context("this database no longer exists")
}

/// How each engine runs. Settings aim at small servers.
fn spec(d: &Database, password: &str) -> Result<RunSpec> {
    let e = engine(&d.engine)?;
    let v = &d.version;
    let (image, env, cmd) = match d.engine.as_str() {
        "postgres" => (format!("postgres:{v}-alpine"), vec!["POSTGRES_USER=app".into(), "POSTGRES_DB=app".into(), format!("POSTGRES_PASSWORD={password}")], String::new()),
        "mysql" => (
            format!("mysql:{v}"),
            vec!["MYSQL_USER=app".into(), "MYSQL_DATABASE=app".into(), format!("MYSQL_PASSWORD={password}"), format!("MYSQL_ROOT_PASSWORD={password}")],
            "exec docker-entrypoint.sh mysqld --performance-schema=OFF --innodb-buffer-pool-size=64M --skip-log-bin".into(),
        ),
        "mariadb" => (
            format!("mariadb:{v}"),
            vec!["MARIADB_USER=app".into(), "MARIADB_DATABASE=app".into(), format!("MARIADB_PASSWORD={password}"), format!("MARIADB_ROOT_PASSWORD={password}"), "MARIADB_AUTO_UPGRADE=1".into()],
            "exec docker-entrypoint.sh mariadbd --innodb-buffer-pool-size=64M".into(),
        ),
        "mongodb" => (
            format!("mongo:{v}"),
            vec!["MONGO_INITDB_ROOT_USERNAME=app".into(), format!("MONGO_INITDB_ROOT_PASSWORD={password}"), format!("PASSWORD={password}")],
            "exec docker-entrypoint.sh mongod --wiredTigerCacheSizeGB 0.25 --quiet".into(),
        ),
        "redis" => (
            format!("redis:{v}-alpine"),
            vec![format!("REDISCLI_AUTH={password}")],
            r#"exec docker-entrypoint.sh redis-server --requirepass "$REDISCLI_AUTH" --appendonly yes --save 300 1"#.into(),
        ),
        _ => bail!("unknown database type"),
    };
    Ok(RunSpec {
        name: format!("hosty-db-{}-{}", d.slug, &crate::crypto::id()[..5]),
        image,
        network: deploy::network(&d.project_id),
        alias: d.slug.clone(),
        env,
        start_cmd: cmd,
        volumes: vec![(d.docker_volume.clone(), e.path.into())],
        memory_mb: d.mem_limit_mb,
        cpus: d.cpu_limit,
        database: d.id.clone(),
        publish: d.public_port.map(|p| (p, e.port)),
        ..Default::default()
    })
}

/// Succeeds once the server accepts connections. While they create their first
/// database, the images run a server that only listens on a local socket.
fn ping(engine: &str) -> &'static str {
    match engine {
        "postgres" => "pg_isready -q -h 127.0.0.1 -U app -d app",
        "mysql" => r#"MYSQL_PWD="$MYSQL_ROOT_PASSWORD" mysqladmin ping --silent -h 127.0.0.1 -u root"#,
        "mariadb" => r#"MYSQL_PWD="$MARIADB_ROOT_PASSWORD" mariadb-admin ping --silent -h 127.0.0.1 -u root"#,
        "mongodb" => r#"mongosh --quiet "mongodb://app:$PASSWORD@127.0.0.1/admin" --eval 'db.runCommand("ping").ok' | grep -q 1"#,
        _ => "redis-cli ping | grep -q PONG",
    }
}
/// Commands that write a full copy to stdout and read one from stdin. Redis has
/// none: its files are copied instead.
pub fn dump(engine: &str) -> Option<(&'static str, &'static str)> {
    Some(match engine {
        // Restores into a new database and swaps it in, so a damaged file changes nothing.
        "postgres" => (
            "exec pg_dump -U app -d app --no-owner --no-privileges",
            "set -e; q() { psql -U app -d postgres -v ON_ERROR_STOP=1 -qc \"$1\"; }
             q 'DROP DATABASE IF EXISTS app_restore'; q 'CREATE DATABASE app_restore'
             psql -U app -d app_restore -v ON_ERROR_STOP=1 -q -o /dev/null
             q 'DROP DATABASE app WITH (FORCE)'; q 'ALTER DATABASE app_restore RENAME TO app'",
        ),
        "mysql" => (
            r#"MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysqldump -u root --single-transaction --routines --triggers --no-tablespaces --set-gtid-purged=OFF app"#,
            r#"set -e; export MYSQL_PWD="$MYSQL_ROOT_PASSWORD"; mysql -u root -e 'DROP DATABASE IF EXISTS app; CREATE DATABASE app'; mysql -u root app"#,
        ),
        "mariadb" => (
            r#"MYSQL_PWD="$MARIADB_ROOT_PASSWORD" exec mariadb-dump -u root --single-transaction --routines --triggers app"#,
            r#"set -e; export MYSQL_PWD="$MARIADB_ROOT_PASSWORD"; mariadb -u root -e 'DROP DATABASE IF EXISTS app; CREATE DATABASE app'; mariadb -u root app"#,
        ),
        "mongodb" => (
            r#"exec mongodump --quiet --uri "mongodb://app:$PASSWORD@127.0.0.1/?authSource=admin" --archive"#,
            // Collections made after the backup have to go too.
            r#"set -e; mongosh --quiet "mongodb://app:$PASSWORD@127.0.0.1/admin" --eval 'db.getMongo().getDBNames().filter(n => !["admin", "config", "local"].includes(n)).forEach(n => db.getSiblingDB(n).dropDatabase())' </dev/null >&2
             exec mongorestore --quiet --uri "mongodb://app:$PASSWORD@127.0.0.1/?authSource=admin" --archive --drop --stopOnError --nsExclude 'admin.*' --nsExclude 'config.*'"#,
        ),
        _ => return None,
    })
}

async fn set_state(ctx: &Ctx, id: &str, state: &'static str, error: String, container: Option<String>) -> Result<()> {
    let id = id.to_owned();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE databases SET state=?,error=?,container_id=coalesce(?,container_id) WHERE id=?", params![state, error, container, id])?;
            Ok(())
        })
        .await
}

/// Creates the container from what is stored, replacing one that exists. The
/// data lives in the volume and stays. Runs in the background.
pub fn create(ctx: &Arc<Ctx>, id: String) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let turn = ctx.database_turn(&id);
        let _turn = turn.lock().await;
        // Deleted while it was waiting.
        let Ok(d) = load(&ctx, &id).await else { return };
        if let Err(e) = start_new(&ctx, &d).await {
            tracing::warn!("database {} failed: {e:#}", d.slug);
            _ = set_state(&ctx, &id, "failed", format!("{e:#}"), None).await;
            notify::send(&ctx, Event::Down, Level::Bad, About::Database(id.clone()), &format!("Database {} could not start", d.name), &format!("{e:#}"));
        }
    });
}
async fn start_new(ctx: &Ctx, d: &Database) -> Result<()> {
    set_state(ctx, &d.id, "creating", String::new(), None).await?;
    let s = spec(d, &d.password(ctx)?)?;
    // The old container keeps running while a newer image is downloaded.
    if let Err(e) = ctx.docker.pull(&s.image).await {
        // Without internet, an image that is already here is good enough.
        ctx.docker.exposed_ports(&s.image).await.map_err(|_| e.context("cannot download the database"))?;
    }
    ctx.docker.ensure_network(&s.network).await?;
    ctx.docker.ensure_volume(&d.docker_volume).await?;
    for c in ctx.docker.databases().await?.iter().filter(|c| c.app == d.id) {
        ctx.docker.stop(&c.id).await?;
        ctx.docker.remove(&c.id).await?;
    }
    let container = ctx.docker.run(&s).await?;
    set_state(ctx, &d.id, "creating", String::new(), Some(container.clone())).await?;
    wait_ready(ctx, &container, &d.engine).await?;
    set_state(ctx, &d.id, "ready", String::new(), None).await?;
    if d.desired == "stopped" {
        ctx.docker.stop(&container).await?;
    }
    Ok(())
}
pub async fn wait_ready(ctx: &Ctx, container: &str, engine: &str) -> Result<()> {
    let end = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let s = ctx.docker.inspect(container).await?.context("the container disappeared")?;
        if s.restarts > 2 || !s.running && s.exit_code != 0 {
            use futures_util::StreamExt;
            let out: Vec<_> = ctx.docker.logs(container, 5, false).collect().await;
            bail!("the database keeps stopping. Its last output: {}", out.join(" / "));
        }
        if s.running && ctx.docker.exec(container, ping(engine), Duration::from_secs(20)).await.is_ok_and(|r| r.0 == 0) {
            return Ok(());
        }
        ensure!(tokio::time::Instant::now() < end, "the database did not answer within 3 minutes");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

pub async fn set_running(ctx: &Ctx, d: &Database, run: bool) -> Result<()> {
    let c = d.container_id.as_ref().context("the database is not ready yet")?;
    if run {
        ctx.docker.start(c).await?;
    } else {
        ctx.docker.stop(c).await?;
    }
    let id = d.id.clone();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE databases SET desired=? WHERE id=?", params![if run { "running" } else { "stopped" }, id])?;
            Ok(())
        })
        .await
}

pub async fn delete(ctx: &Ctx, d: &Database, with_data: bool) -> Result<()> {
    let turn = ctx.database_turn(&d.id);
    let _turn = turn.lock().await;
    for c in ctx.docker.databases().await?.iter().filter(|c| c.app == d.id) {
        ctx.docker.stop(&c.id).await?;
        ctx.docker.remove(&c.id).await?;
    }
    if with_data {
        ctx.docker.remove_volume(&d.docker_volume).await?;
    }
    let id = d.id.clone();
    let kept = (!with_data).then(|| (d.docker_volume.clone(), format!("Database {}", d.name)));
    ctx.db
        .write(move |c| {
            if let Some((volume, label)) = kept {
                crate::disk::keep(c, &volume, &label)?;
            }
            c.execute("DELETE FROM backup_plans WHERE kind='database' AND target=?", [&id])?;
            c.execute("DELETE FROM metrics WHERE target=?", [&id])?;
            c.execute("DELETE FROM databases WHERE id=?", [id])?;
            Ok(())
        })
        .await
}

/// After a restart: removes leftovers, starts what should run and creates what
/// is missing, for example on a new server.
pub async fn recover(ctx: &Arc<Ctx>) -> Result<()> {
    let all = ctx.db.read(|c| db::rows(c, "SELECT * FROM databases", [], Database::from_row)).await?;
    let found = ctx.docker.databases().await?;
    for c in &found {
        if !all.iter().any(|d| d.id == c.app) {
            tracing::info!("stopping the container of a database that hosty does not know");
            ctx.docker.stop(&c.id).await?;
        }
    }
    for d in all {
        let state = match &d.container_id {
            Some(c) => ctx.docker.inspect(c).await?,
            None => None,
        };
        match state {
            Some(s) if d.state == "ready" => {
                if !s.running && d.desired == "running" {
                    ctx.docker.start(d.container_id.as_deref().unwrap_or_default()).await?;
                }
            }
            _ if d.state != "failed" || state.is_none() => create(ctx, d.id),
            _ => {}
        }
    }
    Ok(())
}

pub struct New {
    pub project: String,
    pub name: String,
    pub slug: String,
    pub engine: String,
    pub version: String,
    pub memory: Option<i64>,
}
/// Stores a database. Call `create` afterwards.
pub fn insert(ctx: &Ctx, c: &Connection, n: &New) -> Result<Database> {
    let e = engine(&n.engine)?;
    let version = if n.version.is_empty() { e.versions[0] } else { &n.version };
    ensure!(e.versions.contains(&version), "that version is not available");
    let id = crate::crypto::id();
    let mut slug = n.slug.clone();
    // Apps and databases of a project share one network, and so their names.
    while c.query_row("SELECT EXISTS(SELECT 1 FROM apps WHERE slug=?1) OR EXISTS(SELECT 1 FROM databases WHERE slug=?1)", [&slug], |r| r.get::<_, bool>(0))? {
        slug = format!("{}-{}", n.slug, &crate::crypto::id()[..4]);
    }
    let password = ctx.crypto.encrypt(&format!("database:{id}"), &crate::crypto::token()[..28]);
    c.execute(
        "INSERT INTO databases(id,project_id,name,slug,engine,version,password,docker_volume,mem_limit_mb,created_at) VALUES (?,?,?,?,?,?,?,?,?,?)",
        params![id, n.project, n.name, slug, n.engine, version, password, format!("hosty-db-{slug}-{id}"), n.memory, now()],
    )?;
    Database::get(c, &id)?.context("the database was not saved")
}
