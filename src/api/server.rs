//! Upgrades, statistics, notifications, Cloudflare and other server-wide things.
use super::*;
use crate::{
    cloudflare, disk,
    notify::{self, Event, Message},
    harden, scheduler, services, stats, upgrade,
};
use axum::{
    Extension,
    extract::{Path, Query},
    routing::delete,
};

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/upgrade", get(status).post(start).put(channel))
        .route("/api/kept", get(kept))
        .route("/api/kept/{key}", delete(kept_remove))
        .route("/api/upgrade/latest", get(latest))
        .route("/api/upgrade/points", post(point))
        .route("/api/upgrade/restore/{id}", post(restore))
        .route("/api/master-key", post(master_key))
        .route("/api/clean", post(clean))
        .route("/api/consumers", get(consumers))
        .route("/api/services", get(service_list))
        .route("/api/services/{id}", post(service_restart))
        .route("/api/security", get(security))
        .route("/api/security/{step}/{action}", post(secure))
        .route("/api/checklist", get(checklist).delete(checklist_hide))
        .route("/api/analytics", get(analytics))
        .route("/api/history", get(server_history))
        .route("/api/apps/{id}/analytics", get(app_analytics))
        .route("/api/apps/{id}/history", get(app_history))
        .route("/api/databases/{id}/history", get(database_history))
        .route("/api/channels", get(channels).post(channel_add))
        .route("/api/channels/{id}", delete(channel_remove).post(channel_test).put(channel_change))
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

// --- Services ---

async fn consumers(State(ctx): Cx, Viewer(u): Viewer) -> Out {
    whole(&u)?;
    Ok(Json(json!(services::consumers(&ctx).await?)))
}
async fn service_list(State(ctx): Cx, _: Admin) -> Out {
    let boot = tokio::fs::read_to_string("/proc/sys/kernel/random/boot_id").await.unwrap_or_default();
    Ok(Json(json!({
        "services": services::list().await,
        "boot": boot.trim(),
        "uptime": crate::monitor::server(&ctx.cfg.data_dir).uptime,
        "busy": services::busy(&ctx).await?,
        "keeps_apps": ctx.docker.keeps_containers().await,
    })))
}
async fn service_restart(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    services::restart(&ctx, &id).await?;
    services::announce(&ctx, &id, &u.email);
    audit(&ctx, &u, &v, "restarted", &id).await?;
    ok()
}

// --- Security of the server, and the first steps ---

async fn security(State(ctx): Cx, _: Admin) -> Out {
    Ok(Json(harden::status(&ctx).await?))
}
async fn secure(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path((step, action)): Path<(String, String)>) -> Out {
    harden::check(&step, &action)?;
    audit(&ctx, &u, &v, "changed server security", &format!("{step} {action}")).await?;
    harden::apply(&step, &action).await?;
    Ok(Json(harden::status(&ctx).await?))
}
/// What is worth doing after the installation, until somebody hides it.
async fn checklist(State(ctx): Cx, _: Admin) -> Out {
    let v = ctx
        .db
        .read(|c| {
            let set = |k: &str| Ok::<_, anyhow::Error>(db::get_setting(c, k)?.unwrap_or_default());
            let some = |q: &str| c.query_row(q, [], |r| r.get::<_, bool>(0));
            Ok(json!({
                "hidden": set("checklist")? == "hidden",
                "address": !set("panel_domain")?.is_empty(),
                "security": set("secured")? == "yes",
                "messages": some("SELECT EXISTS(SELECT 1 FROM channels)")?,
                "backups": some("SELECT EXISTS(SELECT 1 FROM backup_plans)")?,
            }))
        })
        .await?;
    Ok(Json(v))
}
async fn checklist_hide(State(ctx): Cx, _: Admin) -> Out {
    ctx.db.set_setting("checklist", "hidden".into()).await?;
    ok()
}

// --- Upgrades ---

async fn status(State(ctx): Cx, _: Admin) -> Out {
    let mut s = upgrade::status(&ctx.cfg);
    s["beta"] = json!(upgrade::beta(&ctx.db).await?);
    s["offer"] = json!(upgrade::offer(&ctx).await?);
    Ok(Json(s))
}
#[derive(Deserialize)]
struct Beta {
    beta: bool,
}
async fn channel(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<Beta>) -> Out {
    upgrade::set_beta(&ctx, b.beta).await?;
    audit(&ctx, &u, &v, if b.beta { "turned on beta versions" } else { "turned off beta versions" }, "").await?;
    // The choice counts even when nothing answers now; hosty looks again every day.
    if let Err(e) = upgrade::look(&ctx).await {
        tracing::info!("cannot look for a new version of hosty: {e:#}");
    }
    ok()
}
async fn latest(State(ctx): Cx, _: Admin) -> Out {
    let v = upgrade::look(&ctx).await?;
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
async fn master_key(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, headers: HeaderMap, Json(b): Json<Confirm>) -> Out {
    settings::confirm_password(&ctx, &u, &v, &headers, b.password).await?;
    audit(&ctx, &u, &v, "viewed the master key", "").await?;
    watch::note(&ctx.db, &watch::ACCOUNT, &place(&v, &headers), &u.email, "viewed the master key").await?;
    let k = std::fs::read_to_string(&ctx.cfg.key_file).context("cannot read the key")?;
    Ok(Json(json!({"key": k.trim(), "file": ctx.cfg.key_file.display().to_string()})))
}
async fn clean(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>) -> Out {
    let freed = scheduler::clean(&ctx).await?;
    audit(&ctx, &u, &v, "cleaned up the disk", "").await?;
    Ok(Json(json!({"freed": freed})))
}

async fn kept(State(ctx): Cx, _: Admin) -> Out {
    Ok(Json(json!(disk::kept(&ctx).await?)))
}
async fn kept_remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(key): Path<String>) -> Out {
    disk::forget(&ctx, &key).await?;
    audit(&ctx, &u, &v, "deleted kept data", &key).await?;
    ok()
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
            db::rows(
                c,
                "SELECT id,kind,name,events,all_projects,(SELECT json_group_array(project_id) FROM channel_projects WHERE channel_id=channels.id) FROM channels ORDER BY created_at",
                [],
                |r| {
                    let (events, projects): (String, String) = (r.get(3)?, r.get(5)?);
                    let projects = (!r.get::<_, bool>(4)?).then(|| serde_json::from_str::<Value>(&projects).unwrap_or_default());
                    Ok(json!({"id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?,
                        "events": events.split(',').collect::<Vec<_>>(), "projects": projects}))
                },
            )
        })
        .await?;
    Ok(Json(json!(v)))
}
/// What a channel hears about.
#[derive(Deserialize)]
struct Scope {
    name: String,
    events: Vec<String>,
    /// Ids, or null for all projects and the server itself.
    projects: Option<Vec<String>>,
}
impl Scope {
    fn check(&self) -> Result<(String, String)> {
        ensure!(self.events.iter().all(|e| Event::ALL.contains(&e.as_str())), "unknown event");
        let mut events = self.events.clone();
        if let Some(p) = &self.projects {
            ensure!(!p.is_empty(), "choose at least one project");
            events.retain(|e| !Event::SERVER.contains(&e.as_str()));
        }
        ensure!(!events.is_empty(), "choose at least one event");
        Ok((settings::check_name(&self.name)?, events.join(",")))
    }
}
fn set_scope(c: &rusqlite::Connection, id: &str, projects: Option<&[String]>) -> Result<()> {
    c.execute("UPDATE channels SET all_projects=? WHERE id=?", params![projects.is_none(), id])?;
    c.execute("DELETE FROM channel_projects WHERE channel_id=?", [id])?;
    let mut n = 0;
    for p in projects.unwrap_or_default() {
        n += c.execute("INSERT OR IGNORE INTO channel_projects SELECT ?,id FROM projects WHERE id=?", [id, p])?;
    }
    ensure!(projects.is_none() || n > 0, "the project no longer exists");
    Ok(())
}
#[derive(Deserialize)]
struct NewChannel {
    kind: String,
    #[serde(flatten)]
    scope: Scope,
    #[serde(flatten)]
    target: notify::Target,
}
async fn channel_add(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<NewChannel>) -> Out {
    let (name, events) = b.scope.check()?;
    notify::check(&b.kind, &b.target)?;
    let hello = Message::test("hosty is connected", "Messages from your server will arrive here.");
    notify::deliver(&ctx, &b.kind, &b.target, &hello, false).await.context("the test message could not be sent")?;
    let id = crypto::id();
    let data = ctx.crypto.encrypt(&format!("channel:{id}"), &serde_json::to_string(&b.target).context("invalid channel")?);
    let n = name.clone();
    ctx.db
        .write(move |c| {
            c.execute("INSERT INTO channels(id,kind,name,data,events,created_at) VALUES (?,?,?,?,?,?)", params![id, b.kind, n, data, events, now()])?;
            set_scope(c, &id, b.scope.projects.as_deref())
        })
        .await?;
    audit(&ctx, &u, &v, "added notifications", &name).await?;
    ok()
}
async fn channel_change(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<Scope>) -> Out {
    let (name, events) = b.check()?;
    let n = name.clone();
    let found = ctx
        .db
        .write(move |c| {
            if c.execute("UPDATE channels SET name=?,events=? WHERE id=?", params![n, events, id])? == 0 {
                return Ok(false);
            }
            set_scope(c, &id, b.projects.as_deref())?;
            Ok(true)
        })
        .await?;
    if !found {
        return Err(not_found());
    }
    audit(&ctx, &u, &v, "changed notifications", &name).await?;
    ok()
}
async fn channel_test(State(ctx): Cx, _: Admin, Path(id): Path<String>) -> Out {
    let i = id.clone();
    let row: Option<(String, String)> = ctx.db.read(move |c| Ok(c.query_row("SELECT kind,data FROM channels WHERE id=?", [i], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)).await?;
    let (kind, data) = row.ok_or_else(not_found)?;
    let t: notify::Target = serde_json::from_str(&ctx.crypto.decrypt(&format!("channel:{id}"), &data)?).context("the stored channel is damaged")?;
    notify::deliver(&ctx, &kind, &t, &Message::test("This is a test", "Messages from your server arrive here."), false).await?;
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
