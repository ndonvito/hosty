//! Databases and backups.
use super::*;
use crate::{
    backups::{self, Backup},
    cron,
    databases::{self, Database, New},
    s3::Bucket,
};
use axum::{
    Extension,
    extract::{Path, Query},
    response::sse::Event,
    routing::{delete, put},
};
use futures_util::StreamExt;

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/engines", get(engines))
        .route("/api/databases", post(create))
        .route("/api/databases/{id}", get(detail).patch(update).delete(remove))
        .route("/api/databases/{id}/connection", get(connection))
        .route("/api/databases/{id}/actions/{action}", post(action))
        .route("/api/databases/{id}/logs", get(logs))
        .route("/api/databases/{id}/usage", get(usage))
        .route("/api/backups", get(list).post(start))
        .route("/api/backups/{id}", delete(backup_remove))
        .route("/api/backups/{id}/restore", post(restore))
        .route("/api/backups/{id}/download", get(download))
        .route("/api/backup-plans", put(plan_put))
        .route("/api/backup-plans/{id}", delete(plan_remove))
        .route("/api/backup-places", get(places).post(place_add))
        .route("/api/backup-places/{id}", delete(place_remove))
}

pub async fn load(ctx: &Ctx, u: &User, id: &str) -> Result<Database, ApiError> {
    let d = databases::load(ctx, id).await.map_err(|_| not_found())?;
    project(u, &d.project_id)?;
    Ok(d)
}

async fn engines(_: Viewer) -> Out {
    Ok(Json(json!(databases::ENGINES.iter().map(|e| json!({"id": e.id, "versions": e.versions, "port": e.port})).collect::<Vec<_>>())))
}

#[derive(Deserialize)]
struct Create {
    project_id: String,
    name: String,
    engine: String,
    #[serde(default)]
    version: String,
}
async fn create(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Json(b): Json<Create>) -> Out {
    whole(&u)?;
    let name = settings::check_name(&b.name)?;
    let (n, c2) = (name.clone(), ctx.clone());
    let d = ctx
        .db
        .write(move |c| {
            let project = settings::project_for(c, &b.project_id)?;
            let slug = apps::slugify(&n);
            databases::insert(&c2, c, &New { project, slug, name: n, engine: b.engine, version: b.version, memory: None })
        })
        .await?;
    databases::create(&ctx, d.id.clone());
    audit(&ctx, &u, &v, "created database", &name).await?;
    Ok(Json(json!({"id": d.id})))
}

async fn detail(State(ctx): Cx, Viewer(u): Viewer, Path(id): Path<String>) -> Out {
    let d = load(&ctx, &u, &id).await?;
    let up = match &d.container_id {
        Some(c) => ctx.docker.inspect(c).await?.is_some_and(|s| s.running),
        None => false,
    };
    let p = d.project_id.clone();
    let (project, apps) = ctx
        .db
        .read(move |c| {
            let apps = db::rows(c, "SELECT id,name FROM apps WHERE project_id=? AND parent_id IS NULL ORDER BY name", [&p], |r| {
                Ok(json!({"id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?}))
            })?;
            Ok((c.query_row("SELECT name FROM projects WHERE id=?", [&p], |r| r.get::<_, String>(0))?, apps))
        })
        .await?;
    let versions = databases::engine(&d.engine)?.versions;
    Ok(Json(json!({"database": d, "up": up, "project": project, "apps": apps, "versions": versions})))
}
async fn connection(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, headers: HeaderMap, Path(id): Path<String>) -> Out {
    let d = load(&ctx, &u, &id).await?;
    ctx.watch.count(&watch::SECRETS, &place(&v, &headers), &u.email, &format!("password of the database {}", d.name));
    Ok(Json(json!({
        "url": d.url(&ctx, false)?,
        "outside": d.url(&ctx, true).ok(),
        "host": d.slug,
        "port": databases::engine(&d.engine)?.port,
        "user": if d.engine == "redis" { "default" } else { "app" },
        "password": d.password(&ctx)?,
    })))
}

async fn update(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<Value>) -> Out {
    let mut d = load(&ctx, &u, &id).await?;
    let before = (d.mem_limit_mb, d.cpu_limit, d.public_port);
    if let Some(n) = b["name"].as_str() {
        d.name = settings::check_name(n)?;
    }
    if let Some(m) = b.get("mem_limit_mb") {
        d.mem_limit_mb = m.as_i64();
        if d.mem_limit_mb.is_some_and(|m| !(64..=4_000_000).contains(&m)) {
            return Err(ApiError(StatusCode::BAD_REQUEST, "a database needs at least 64 MB".into()));
        }
    }
    if let Some(x) = b.get("cpu_limit") {
        d.cpu_limit = x.as_f64();
        if d.cpu_limit.is_some_and(|x| !(0.05..=256.).contains(&x)) {
            return Err(ApiError(StatusCode::BAD_REQUEST, "enter a CPU limit of at least 0.05".into()));
        }
    }
    if let Some(x) = b.get("disk_warn_mb") {
        d.disk_warn_mb = x.as_i64();
        apps::check_disk(d.disk_warn_mb)?;
    }
    if let Some(p) = b.get("public_port") {
        // Docker opens published ports past the firewall.
        if u.role < Role::Admin {
            return Err(ApiError(StatusCode::FORBIDDEN, "only admins can open a database to the internet".into()));
        }
        d.public_port = p.as_u64().and_then(|p| p.try_into().ok());
        if let Some(p) = d.public_port {
            if p < 1024 || p == ctx.cfg.panel.port() {
                return Err(ApiError(StatusCode::BAD_REQUEST, "choose a port between 1024 and 65535 that hosty does not use".into()));
            }
            if before.2 != Some(p) && std::net::TcpListener::bind(("0.0.0.0", p)).is_err() {
                return Err(ApiError(StatusCode::BAD_REQUEST, format!("port {p} is already in use")));
            }
        }
    }
    let (i, name) = (id.clone(), d.name.clone());
    let changed = before != (d.mem_limit_mb, d.cpu_limit, d.public_port);
    ctx.db
        .write(move |c| {
            let taken: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM databases WHERE public_port=? AND id<>?)", params![d.public_port, i], |r| r.get(0))?;
            ensure!(!taken, "another database uses this port");
            c.execute("UPDATE databases SET name=?,mem_limit_mb=?,cpu_limit=?,public_port=?,disk_warned=disk_warned AND disk_warn_mb IS ?,disk_warn_mb=? WHERE id=?", params![d.name, d.mem_limit_mb, d.cpu_limit, d.public_port, d.disk_warn_mb, d.disk_warn_mb, i])?;
            Ok(())
        })
        .await?;
    if changed {
        databases::create(&ctx, id);
    }
    audit(&ctx, &u, &v, "changed database", &name).await?;
    ok()
}
#[derive(Deserialize)]
struct Remove {
    #[serde(default)]
    delete_data: bool,
}
async fn remove(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Query(q): Query<Remove>) -> Out {
    let d = load(&ctx, &u, &id).await?;
    owner(&u, &d.project_id)?;
    databases::delete(&ctx, &d, q.delete_data).await?;
    audit(&ctx, &u, &v, if q.delete_data { "deleted database and its data" } else { "deleted database" }, &d.name).await?;
    ok()
}
async fn action(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path((id, action)): Path<(String, String)>) -> Out {
    let d = load(&ctx, &u, &id).await?;
    let done = match action.as_str() {
        "start" => {
            databases::set_running(&ctx, &d, true).await?;
            "started database"
        }
        "stop" => {
            databases::set_running(&ctx, &d, false).await?;
            "stopped database"
        }
        // Also fetches the newest image of the same major version.
        "restart" => {
            databases::create(&ctx, id);
            "restarted database"
        }
        _ => return Err(not_found()),
    };
    audit(&ctx, &u, &v, done, &d.name).await?;
    ok()
}
async fn logs(State(ctx): Cx, Viewer(u): Viewer, who: apps::Reader, Path(id): Path<String>) -> Result<impl IntoResponse, ApiError> {
    let d = load(&ctx, &u, &id).await?;
    let c = d.container_id.context("the database is not ready yet")?;
    let lines = ctx.docker.logs(&c, 300, true).map(|l| Event::default().data(l));
    let end = futures_util::stream::once(async { apps::the_end() });
    Ok(apps::sse(&ctx, who, d.project_id, lines.chain(end)))
}
async fn usage(State(ctx): Cx, Viewer(u): Viewer, Path(id): Path<String>) -> Out {
    let d = load(&ctx, &u, &id).await?;
    let s = match &d.container_id {
        Some(c) => ctx.docker.inspect(c).await?,
        None => None,
    };
    Ok(Json(json!(s.filter(|s| s.running).and_then(|s| s.pid).map(crate::monitor::container))))
}

// --- Backups ---

#[derive(Deserialize, Default)]
struct Target {
    kind: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    place: String,
}
/// The project a backup belongs to decides who may see it.
async fn check_target(ctx: &Ctx, u: &User, kind: &str, target: &str) -> Result<(), ApiError> {
    if kind == "server" {
        return if u.role == Role::Admin { Ok(()) } else { Err(ApiError(StatusCode::FORBIDDEN, "your role does not allow this".into())) };
    }
    if u.projects.is_none() {
        return Ok(());
    }
    let (k, t) = (kind.to_owned(), target.to_owned());
    let p: Option<String> = ctx
        .db
        .read(move |c| {
            let sql = if k == "database" { "SELECT project_id FROM databases WHERE id=?" } else { "SELECT a.project_id FROM volumes v JOIN apps a ON a.id=v.app_id WHERE v.docker_name=?" };
            Ok(c.query_row(sql, [t], |r| r.get(0)).optional()?)
        })
        .await?;
    project(u, &p.ok_or_else(not_found)?)
}
/// Backups, schedules and the last restore of one database or volume.
/// Without a target: everything, for admins.
#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    target: String,
}
async fn list(State(ctx): Cx, Viewer(u): Viewer, Query(q): Query<Which>) -> Out {
    if q.kind.is_empty() {
        if u.role < Role::Admin {
            return Err(ApiError(StatusCode::FORBIDDEN, "your role does not allow this".into()));
        }
    } else {
        check_target(&ctx, &u, &q.kind, &q.target).await?;
    }
    let restore = ctx.restores().get(&q.target).map(|(state, error, at)| json!({"state": state, "error": error, "at": at}));
    let (backups, plans, places) = ctx
        .db
        .read(move |c| {
            let b = db::rows(c, "SELECT * FROM backups WHERE ?1='' OR kind=?1 AND target=?2 ORDER BY created_at DESC,rowid DESC LIMIT 200", params![q.kind, q.target], Backup::from_row)?;
            let p = db::rows(c, "SELECT id,kind,target,place,schedule,keep,last_run FROM backup_plans WHERE ?1='' OR kind=?1 AND target=?2 ORDER BY created_at", params![q.kind, q.target], |r| {
                let schedule: String = r.get(4)?;
                let next = cron::Schedule::parse(&schedule).ok().and_then(|s| s.next(now()));
                Ok(json!({"id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "target": r.get::<_, String>(2)?, "place": r.get::<_, String>(3)?,
                    "schedule": schedule, "keep": r.get::<_, i64>(5)?, "last_run": r.get::<_, i64>(6)?, "next": next}))
            })?;
            let l = db::rows(c, "SELECT id,name FROM backup_places ORDER BY created_at", [], |r| Ok(json!({"id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?})))?;
            Ok((b, p, l))
        })
        .await?;
    Ok(Json(json!({"backups": backups, "plans": plans, "places": places, "restore": restore})))
}
async fn check_place(ctx: &Ctx, place: &str) -> Result<()> {
    if !place.is_empty() {
        backups::place(ctx, place).await?;
    }
    Ok(())
}
async fn start(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Json(b): Json<Target>) -> Out {
    check_target(&ctx, &u, &b.kind, &b.target).await?;
    check_place(&ctx, &b.place).await?;
    let id = backups::start(&ctx, &b.kind, &b.target, &b.place, "").await?;
    let name = backups::load(&ctx, &id).await?.name;
    audit(&ctx, &u, &v, "started backup", &name).await?;
    Ok(Json(json!({"id": id})))
}
async fn backup_remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    let b = backups::load(&ctx, &id).await?;
    backups::delete(&ctx, &b).await?;
    audit(&ctx, &u, &v, "deleted backup", &b.name).await?;
    ok()
}
#[derive(Deserialize)]
struct Into {
    into: Option<String>,
}
async fn restore(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<Into>) -> Out {
    let name = backups::load(&ctx, &id).await?.name;
    backups::restore(&ctx, &id, b.into).await?;
    audit(&ctx, &u, &v, "restored backup", &name).await?;
    ok()
}
async fn download(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let b = backups::load(&ctx, &id).await?;
    let body = backups::open(&ctx, &b).await?;
    audit(&ctx, &u, &v, "downloaded backup", &b.name).await?;
    let name = b.file.rsplit('/').next().unwrap_or("backup").to_owned();
    Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
        .body(body)
        .map_err(|_| not_found())
}

#[derive(Deserialize)]
struct Plan {
    #[serde(flatten)]
    target: Target,
    schedule: String,
    keep: i64,
}
async fn plan_put(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<Plan>) -> Out {
    check_target(&ctx, &u, &b.target.kind, &b.target.target).await?;
    check_place(&ctx, &b.target.place).await?;
    cron::Schedule::parse(&b.schedule)?;
    if !(1..=365).contains(&b.keep) || !["database", "volume", "server"].contains(&b.target.kind.as_str()) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "keep between 1 and 365 backups".into()));
    }
    ctx.db
        .write(move |c| {
            c.execute(
                "INSERT INTO backup_plans(id,kind,target,place,schedule,keep,created_at) VALUES (?,?,?,?,?,?,?)
                 ON CONFLICT(kind,target,place) DO UPDATE SET schedule=excluded.schedule,keep=excluded.keep,last_run=max(last_run,excluded.created_at)",
                params![crypto::id(), b.target.kind, b.target.target, b.target.place, b.schedule.trim(), b.keep, now()],
            )?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "scheduled backups", "").await?;
    ok()
}
async fn plan_remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    ctx.db.write(move |c| Ok(c.execute("DELETE FROM backup_plans WHERE id=?", [id])?)).await?;
    audit(&ctx, &u, &v, "stopped scheduled backups", "").await?;
    ok()
}

async fn places(State(ctx): Cx, _: Admin) -> Out {
    let ids: Vec<(String, String)> = ctx.db.read(|c| db::rows(c, "SELECT id,name FROM backup_places ORDER BY created_at", [], |r| Ok((r.get(0)?, r.get(1)?)))).await?;
    let mut out = vec![];
    for (id, name) in ids {
        let b = backups::place(&ctx, &id).await?;
        out.push(json!({"id": id, "name": name, "endpoint": b.endpoint, "region": b.region, "bucket": b.bucket, "prefix": b.prefix}));
    }
    Ok(Json(json!(out)))
}
#[derive(Deserialize)]
struct NewPlace {
    name: String,
    #[serde(flatten)]
    bucket: Bucket,
}
async fn place_add(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(mut b): Json<NewPlace>) -> Out {
    let name = settings::check_name(&b.name)?;
    b.bucket.endpoint = b.bucket.endpoint.trim().trim_end_matches('/').into();
    b.bucket.check()?;
    b.bucket.test(&ctx.web).await?;
    let id = crypto::id();
    let data = ctx.crypto.encrypt(&format!("place:{id}"), &serde_json::to_string(&b.bucket).context("invalid storage")?);
    let (i, n) = (id.clone(), name.clone());
    ctx.db.write(move |c| Ok(c.execute("INSERT INTO backup_places VALUES (?,?,?,?)", params![i, n, data, now()])?)).await?;
    audit(&ctx, &u, &v, "added backup storage", &name).await?;
    Ok(Json(json!({"id": id})))
}
async fn place_remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    ctx.db
        .write(move |c| {
            let n: i64 = c.query_row("SELECT count(*) FROM backup_plans WHERE place=?", [&id], |r| r.get(0))?;
            ensure!(n == 0, "scheduled backups still use this storage. Stop them first.");
            c.execute("DELETE FROM backup_places WHERE id=?", [&id])?;
            // The files stay in the bucket, but hosty can no longer reach them.
            c.execute("DELETE FROM backups WHERE place=?", [id])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "removed backup storage", "").await?;
    ok()
}
