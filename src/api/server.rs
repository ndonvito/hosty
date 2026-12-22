//! Upgrades, statistics, notifications, Cloudflare and other server-wide things.
use super::*;
use crate::{
    cloudflare,
    notify::{self, Event},
    scheduler, stats, upgrade,
};
use axum::{
    Extension,
    extract::{Path, Query},
    routing::delete,
};

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/upgrade", get(status).post(start))
        .route("/api/upgrade/latest", get(latest))
        .route("/api/upgrade/points", post(point))
        .route("/api/upgrade/restore/{id}", post(restore))
        .route("/api/master-key", post(master_key))
        .route("/api/clean", post(clean))
        .route("/api/analytics", get(analytics))
        .route("/api/history", get(server_history))
        .route("/api/apps/{id}/analytics", get(app_analytics))
        .route("/api/apps/{id}/history", get(app_history))
        .route("/api/databases/{id}/history", get(database_history))
        .route("/api/channels", get(channels).post(channel_add))
        .route("/api/channels/{id}", delete(channel_remove).post(channel_test).put(channel_events))
        .route("/api/cloudflare", get(cf_get).put(cf_put).delete(cf_remove))
        .route("/api/cloudflare/zones", get(cf_zones))
}

/// For the restore point script, which runs on this server.
async fn health(State(ctx): Cx, Extension(v): Extension<Visitor>) -> Out {
    if !(v.direct && v.ip.is_loopback()) {
        return Err(not_found());
    }
    let wanted: i64 = ctx.db.read(|c| Ok(c.query_row("SELECT count(*) FROM apps WHERE desired='running' AND container_id IS NOT NULL", [], |r| r.get(0))?)).await?;
    let up = ctx.pids().len();
    Ok(Json(json!({"version": upgrade::VERSION, "apps_up": up, "apps_wanted": wanted})))
}

// --- Upgrades ---

async fn status(State(ctx): Cx, _: Admin) -> Out {
    Ok(Json(upgrade::status(&ctx.cfg)))
}
async fn latest(State(ctx): Cx, _: Admin) -> Out {
    let v = upgrade::latest(&ctx.cfg).await?;
    Ok(Json(json!({"latest": v, "newer": upgrade::newer(&v, upgrade::VERSION)})))
}
async fn start(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>) -> Out {
    audit(&ctx, &u, &v, "started upgrade", "").await?;
    let to = upgrade::start(&ctx.cfg, &ctx.db, None).await?;
    Ok(Json(json!({"version": to})))
}
async fn point(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>) -> Out {
    upgrade::create_point().await?;
    audit(&ctx, &u, &v, "saved restore point", "").await?;
    ok()
}
async fn restore(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    audit(&ctx, &u, &v, "went back to restore point", &id).await?;
    upgrade::restore(&id).await?;
    ok()
}

/// Backups of hosty are useless without this key, so the owner has to keep it.
#[derive(Deserialize)]
struct Confirm {
    password: String,
}
async fn master_key(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<Confirm>) -> Out {
    settings::confirm_password(&ctx, &u, b.password).await?;
    audit(&ctx, &u, &v, "viewed the master key", "").await?;
    let k = std::fs::read_to_string(&ctx.cfg.key_file).context("cannot read the key")?;
    Ok(Json(json!({"key": k.trim(), "file": ctx.cfg.key_file.display().to_string()})))
}
async fn clean(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>) -> Out {
    let freed = scheduler::clean(&ctx).await?;
    audit(&ctx, &u, &v, "cleaned up the disk", "").await?;
    Ok(Json(json!({"freed": freed})))
}

// --- Statistics ---

#[derive(Deserialize)]
struct Days {
    #[serde(default = "week")]
    days: i64,
}
fn week() -> i64 {
    7
}
async fn report(ctx: &Ctx, apps: Vec<String>, days: i64) -> Out {
    Ok(Json(ctx.db.read(move |c| stats::report(c, &apps, days)).await?))
}
async fn analytics(State(ctx): Cx, Viewer(u): Viewer, Query(q): Query<Days>) -> Out {
    let apps: Vec<(String, String)> = ctx.db.read(|c| db::rows(c, "SELECT id,project_id FROM apps", [], |r| Ok((r.get(0)?, r.get(1)?)))).await?;
    report(&ctx, apps.into_iter().filter(|a| u.may_see(&a.1)).map(|a| a.0).collect(), q.days).await
}
async fn app_analytics(State(ctx): Cx, Viewer(u): Viewer, Path(id): Path<String>, Query(q): Query<Days>) -> Out {
    apps::load(&ctx, &u, &id).await?;
    report(&ctx, vec![id], q.days).await
}
#[derive(Deserialize)]
struct Hours {
    #[serde(default = "day")]
    hours: i64,
}
fn day() -> i64 {
    24
}
async fn server_history(State(ctx): Cx, Viewer(u): Viewer, Query(q): Query<Hours>) -> Out {
    whole(&u)?;
    Ok(Json(json!(scheduler::history(&ctx, "server".into(), q.hours).await?)))
}
async fn app_history(State(ctx): Cx, Viewer(u): Viewer, Path(id): Path<String>, Query(q): Query<Hours>) -> Out {
    apps::load(&ctx, &u, &id).await?;
    Ok(Json(json!(scheduler::history(&ctx, id, q.hours).await?)))
}
async fn database_history(State(ctx): Cx, Viewer(u): Viewer, Path(id): Path<String>, Query(q): Query<Hours>) -> Out {
    data::load(&ctx, &u, &id).await?;
    Ok(Json(json!(scheduler::history(&ctx, id, q.hours).await?)))
}

// --- Notifications ---

async fn channels(State(ctx): Cx, _: Admin) -> Out {
    let v = ctx
        .db
        .read(|c| {
            db::rows(c, "SELECT id,kind,name,events FROM channels ORDER BY created_at", [], |r| {
                let events: String = r.get(3)?;
                Ok(json!({"id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "events": events.split(',').collect::<Vec<_>>()}))
            })
        })
        .await?;
    Ok(Json(json!(v)))
}
#[derive(Deserialize)]
struct NewChannel {
    kind: String,
    name: String,
    events: Vec<String>,
    #[serde(flatten)]
    target: notify::Target,
}
fn check_events(e: &[String]) -> Result<String> {
    ensure!(!e.is_empty() && e.iter().all(|e| Event::ALL.contains(&e.as_str())), "choose at least one event");
    Ok(e.join(","))
}
async fn channel_add(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<NewChannel>) -> Out {
    let name = settings::check_name(&b.name)?;
    let events = check_events(&b.events)?;
    notify::check(&b.kind, &b.target)?;
    notify::deliver(&ctx, &b.kind, &b.target, "test", "hosty is connected", "Messages from your server will arrive here.").await.context("the test message could not be sent")?;
    let id = crypto::id();
    let data = ctx.crypto.encrypt(&format!("channel:{id}"), &serde_json::to_string(&b.target).context("invalid channel")?);
    let n = name.clone();
    ctx.db.write(move |c| Ok(c.execute("INSERT INTO channels VALUES (?,?,?,?,?,?)", params![id, b.kind, n, data, events, now()])?)).await?;
    audit(&ctx, &u, &v, "added notifications", &name).await?;
    ok()
}
#[derive(Deserialize)]
struct Events {
    events: Vec<String>,
}
async fn channel_events(State(ctx): Cx, _: Admin, Path(id): Path<String>, Json(b): Json<Events>) -> Out {
    let events = check_events(&b.events)?;
    ctx.db.write(move |c| Ok(c.execute("UPDATE channels SET events=? WHERE id=?", params![events, id])?)).await?;
    ok()
}
async fn channel_test(State(ctx): Cx, _: Admin, Path(id): Path<String>) -> Out {
    let i = id.clone();
    let row: Option<(String, String)> = ctx.db.read(move |c| Ok(c.query_row("SELECT kind,data FROM channels WHERE id=?", [i], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)).await?;
    let (kind, data) = row.ok_or_else(not_found)?;
    let t: notify::Target = serde_json::from_str(&ctx.crypto.decrypt(&format!("channel:{id}"), &data)?).context("the stored channel is damaged")?;
    notify::deliver(&ctx, &kind, &t, "test", "This is a test", "Messages from your server arrive here.").await?;
    ok()
}
async fn channel_remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    ctx.db.write(move |c| Ok(c.execute("DELETE FROM channels WHERE id=?", [id])?)).await?;
    audit(&ctx, &u, &v, "removed notifications", "").await?;
    ok()
}

// --- Cloudflare ---

async fn cf_get(State(ctx): Cx, Viewer(u): Viewer) -> Out {
    whole(&u)?;
    Ok(Json(json!({"connected": cloudflare::token(&ctx).await?.is_some()})))
}
#[derive(Deserialize)]
struct CfToken {
    token: String,
}
async fn cf_put(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<CfToken>) -> Out {
    let t = b.token.trim().to_owned();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "enter an API token".into()));
    }
    let zones = cloudflare::zones(&ctx, &t).await?;
    if zones.is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "this token cannot see any domain. Give it Zone: Read and DNS: Edit for the domains you want to use.".into()));
    }
    ctx.db.set_setting("cloudflare", ctx.crypto.encrypt("cloudflare", &t)).await?;
    audit(&ctx, &u, &v, "connected Cloudflare", "").await?;
    ctx.cert_wake.notify_one();
    Ok(Json(json!({"zones": zones})))
}
async fn cf_remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>) -> Out {
    ctx.db.set_setting("cloudflare", String::new()).await?;
    audit(&ctx, &u, &v, "disconnected Cloudflare", "").await?;
    ok()
}
async fn cf_zones(State(ctx): Cx, Deployer(u): Deployer) -> Out {
    whole(&u)?;
    Ok(Json(match cloudflare::token(&ctx).await? {
        Some(t) => json!(cloudflare::zones(&ctx, &t).await?),
        None => json!([]),
    }))
}
