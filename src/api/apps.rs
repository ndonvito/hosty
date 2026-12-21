//! Apps, deployments, variables, volumes, domains, logs and webhooks.
use super::*;
use crate::{
    certs,
    deploy::{self, App},
    git, net,
};
use axum::{
    Extension,
    body::Bytes,
    extract::{Path, Query},
    response::sse::{Event, KeepAlive, Sse},
    routing::delete,
};
use futures_util::{Stream, StreamExt};
use std::{collections::BTreeMap, convert::Infallible, time::Duration};
use tokio::io::AsyncReadExt;

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/overview", get(overview))
        .route("/api/apps", post(create))
        .route("/api/apps/{id}", get(detail).patch(update).delete(remove))
        .route("/api/apps/{id}/actions/{action}", post(action))
        .route("/api/apps/{id}/env", get(env_get).put(env_put))
        .route("/api/apps/{id}/volumes", post(volume_add))
        .route("/api/apps/{id}/volumes/{vid}", delete(volume_remove))
        .route("/api/apps/{id}/domains", post(domain_add))
        .route("/api/apps/{id}/domains/{did}", get(domain_check).patch(domain_edit).delete(domain_remove))
        .route("/api/apps/{id}/logs", get(logs))
        .route("/api/apps/{id}/usage", get(usage))
        .route("/api/apps/{id}/webhook", get(webhook_info))
        .route("/api/deployments/{id}", get(deployment))
        .route("/api/deployments/{id}/log", get(deployment_log))
        .route("/api/deployments/{id}/cancel", post(cancel))
        .route("/api/deployments/{id}/rollback", post(rollback))
        .route("/api/hooks/github", post(hook_github))
        .route("/api/hooks/app/{id}", post(hook_app))
}

async fn load(ctx: &Ctx, id: &str) -> Result<App, ApiError> {
    let i = id.to_owned();
    ctx.db.read(move |c| App::get(c, &i)).await?.ok_or_else(not_found)
}

const DEPLOYMENT: &str = "json_object('id',d.id,'app_id',d.app_id,'status',d.status,'step',d.step,'reason',d.reason,
 'commit_sha',d.commit_sha,'commit_msg',d.commit_msg,'error',d.error,'hint',d.hint,'can_rollback',d.image<>'',
 'created_at',d.created_at,'started_at',d.started_at,'finished_at',d.finished_at)";
fn parsed(s: Option<String>) -> Value {
    s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

async fn overview(State(ctx): Cx, _: Viewer) -> Out {
    let apps = ctx
        .db
        .read(|c| {
            db::rows(
                c,
                &format!(
                    "SELECT a.id,a.project_id,a.name,a.source_kind,a.repo_url,a.branch,a.image,a.desired,a.container_id IS NOT NULL,
                     (SELECT host FROM domains WHERE app_id=a.id AND redirect_to=''
                      ORDER BY host IN (SELECT host FROM certs WHERE cert_pem<>'') DESC,https,created_at LIMIT 1),
                     (SELECT {DEPLOYMENT} FROM deployments d WHERE d.app_id=a.id ORDER BY created_at DESC,rowid DESC LIMIT 1)
                     FROM apps a ORDER BY a.created_at"
                ),
                [],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?, "project_id": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?,
                        "source_kind": r.get::<_, String>(3)?, "repo_url": r.get::<_, String>(4)?, "branch": r.get::<_, String>(5)?,
                        "image": r.get::<_, String>(6)?, "desired": r.get::<_, String>(7)?, "deployed": r.get::<_, bool>(8)?,
                        "host": r.get::<_, Option<String>>(9)?, "latest": parsed(r.get(10)?),
                    }))
                },
            )
        })
        .await?;
    let up = up_apps(&ctx);
    let apps: Vec<Value> = apps
        .into_iter()
        .map(|mut a| {
            a["up"] = json!(a["id"].as_str().is_some_and(|i| up.contains(i)));
            a["https"] = json!(a["host"].as_str().is_some_and(|h| ctx.certs.has(h)));
            a
        })
        .collect();
    Ok(Json(json!({"projects": projects(&ctx).await?, "apps": apps})))
}
fn up_apps(ctx: &Ctx) -> std::collections::HashSet<String> {
    ctx.routes
        .load()
        .values()
        .filter_map(|r| match &r.target {
            crate::proxy::Target::App(a) if a.addr.is_some() => Some(a.app_id.clone()),
            _ => None,
        })
        .collect()
}

fn slugify(name: &str) -> String {
    let s: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let s = s[..s.len().min(30)].trim_matches('-').to_owned();
    if s.is_empty() { "app".into() } else { s }
}

#[derive(Deserialize)]
struct Create {
    project_id: String,
    name: String,
    #[serde(default)]
    repo_url: String,
    source_id: Option<String>,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    image: String,
    #[serde(default)]
    root_dir: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
}
fn check_image(i: &str) -> Result<()> {
    ensure!(
        !i.is_empty() && i.len() < 300 && !i.starts_with('-') && i.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/:@".contains(&b)),
        "enter an image such as nginx:1.27"
    );
    Ok(())
}
fn check_env_name(k: &str) -> Result<()> {
    let ok = !k.is_empty()
        && k.len() <= 200
        && !k.as_bytes()[0].is_ascii_digit()
        && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    ensure!(ok, "\"{k}\" is not a valid variable name. Use letters, digits and underscores.");
    Ok(())
}

async fn create(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Json(b): Json<Create>) -> Out {
    let name = settings::check_name(&b.name)?;
    let git_app = b.image.trim().is_empty();
    let (mut repo, mut branch) = (String::new(), String::new());
    if git_app {
        repo = git::check_url(&b.repo_url)?.to_string();
        branch = b.branch.trim().into();
        git::check_branch(&branch)?;
    } else {
        check_image(b.image.trim())?;
    }
    for k in b.env.keys() {
        check_env_name(k)?;
    }
    let id = crypto::id();
    let env: Vec<_> = b.env.iter().map(|(k, v)| (k.clone(), ctx.crypto.encrypt(&format!("env:{id}:{k}"), v))).collect();
    let (i, n, base, cfg) = (id.clone(), name.clone(), slugify(&name), ctx.cfg.clone());
    ctx.db
        .write(move |c| {
            let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)", [&b.project_id], |r| r.get(0))?;
            ensure!(exists, "that project no longer exists");
            let mut slug = base.clone();
            while c.query_row("SELECT EXISTS(SELECT 1 FROM apps WHERE slug=?)", [&slug], |r| r.get::<_, bool>(0))? {
                slug = format!("{base}-{}", &crypto::id()[..4]);
            }
            c.execute(
                "INSERT INTO apps(id,project_id,name,slug,source_kind,repo_url,source_id,branch,image,root_dir,webhook_secret,created_at)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
                params![i, b.project_id, n, slug, if git_app { "git" } else { "image" }, repo, b.source_id, branch, b.image.trim(), b.root_dir.trim(), crypto::token(), now()],
            )?;
            for (k, v) in env {
                c.execute("INSERT INTO env_vars VALUES (?,?,?)", params![i, k, v])?;
            }
            c.execute(
                "INSERT INTO domains(id,app_id,host,https,created_at) VALUES (?,?,?,0,?)",
                params![crypto::id(), i, cfg.default_host(&slug), now()],
            )?;
            Ok(())
        })
        .await?;
    deploy::refresh_routes(&ctx).await?;
    let d = deploy::enqueue(&ctx, &id, "first deploy", None).await?;
    audit(&ctx, &u, &v, "created app", &name).await?;
    Ok(Json(json!({"id": id, "deployment": d})))
}

async fn detail(State(ctx): Cx, _: Viewer, Path(id): Path<String>) -> Out {
    let app_id = load(&ctx, &id).await?.id;
    let (volumes, mut domains, deployments, project, created) = ctx
        .db
        .read(move |c| {
            let v = db::rows(c, "SELECT id,docker_name,mount_path FROM volumes WHERE app_id=? ORDER BY created_at", [&id], |r| {
                Ok(json!({"id": r.get::<_, String>(0)?, "docker_name": r.get::<_, String>(1)?, "mount_path": r.get::<_, String>(2)?}))
            })?;
            let d = db::rows(
                c,
                "SELECT d.id,d.host,d.https,d.redirect_to,coalesce(c.error,''),coalesce(c.not_after,0) FROM domains d
                 LEFT JOIN certs c ON c.host=d.host WHERE d.app_id=? ORDER BY d.https DESC,d.created_at",
                [&id],
                |r| {
                    Ok(json!({"id": r.get::<_, String>(0)?, "host": r.get::<_, String>(1)?, "https": r.get::<_, bool>(2)?,
                        "redirect_to": r.get::<_, String>(3)?, "cert_error": r.get::<_, String>(4)?, "cert_until": r.get::<_, i64>(5)?}))
                },
            )?;
            let p = db::rows(c, &format!("SELECT {DEPLOYMENT} FROM deployments d WHERE app_id=? ORDER BY created_at DESC,rowid DESC LIMIT 30"), [&id], |r| {
                Ok(parsed(r.get(0)?))
            })?;
            let (project, created): (String, i64) =
                c.query_row("SELECT p.name,a.created_at FROM apps a JOIN projects p ON p.id=a.project_id WHERE a.id=?", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok((v, d, p, project, created))
        })
        .await?;
    for d in &mut domains {
        d["cert"] = json!(d["host"].as_str().is_some_and(|h| ctx.certs.has(h)));
    }
    // Read last, so a deployment that just finished never shows next to the app's old state.
    let app = load(&ctx, &app_id).await?;
    let up = up_apps(&ctx).contains(&app.id);
    Ok(Json(json!({"app": app, "up": up, "volumes": volumes, "domains": domains, "deployments": deployments, "project": project, "created_at": created})))
}

fn check_app(a: &App) -> Result<()> {
    if a.source_kind == "git" {
        git::check_url(&a.repo_url)?;
        git::check_branch(&a.branch)?;
    } else {
        check_image(&a.image)?;
    }
    ensure!(["auto", "dockerfile", "railpack", "static"].contains(&a.build_type.as_str()), "unknown build type");
    ensure!(["auto", "rolling", "recreate"].contains(&a.strategy.as_str()), "unknown deploy strategy");
    ensure!(["off", "standard", "strict"].contains(&a.shield.as_str()), "unknown protection level");
    ensure!(a.health_path.is_empty() || (a.health_path.starts_with('/') && !a.health_path.contains(char::is_whitespace)), "the health check path must start with /");
    ensure!((5..=900).contains(&a.health_timeout), "the start timeout must be between 5 and 900 seconds");
    ensure!(a.port != Some(0), "enter a port between 1 and 65535");
    ensure!(a.cpu_limit.is_none_or(|c| (0.05..=256.).contains(&c)), "enter a CPU limit of at least 0.05");
    ensure!(a.mem_limit_mb.is_none_or(|m| (16..=4_000_000).contains(&m)), "enter a memory limit of at least 16 MB");
    ensure!(!a.dockerfile.is_empty(), "enter the Dockerfile's name");
    let long = [&a.root_dir, &a.dockerfile, &a.static_dir, &a.build_cmd, &a.start_cmd, &a.watch_paths].iter().any(|s| s.len() > 4000);
    ensure!(!long, "one of the values is too long");
    Ok(())
}

async fn update(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<Value>) -> Out {
    let mut a = load(&ctx, &id).await?;
    let text = |k: &str, f: &mut String| {
        if let Some(s) = b[k].as_str() {
            *f = s.trim().into();
        }
    };
    text("name", &mut a.name);
    text("repo_url", &mut a.repo_url);
    text("branch", &mut a.branch);
    text("image", &mut a.image);
    text("build_type", &mut a.build_type);
    text("root_dir", &mut a.root_dir);
    text("dockerfile", &mut a.dockerfile);
    text("static_dir", &mut a.static_dir);
    text("build_cmd", &mut a.build_cmd);
    text("start_cmd", &mut a.start_cmd);
    text("health_path", &mut a.health_path);
    text("watch_paths", &mut a.watch_paths);
    text("shield", &mut a.shield);
    text("strategy", &mut a.strategy);
    if let Some(x) = b.get("source_id") {
        a.source_id = x.as_str().filter(|s| !s.is_empty()).map(Into::into);
    }
    if let Some(x) = b.get("port") {
        a.port = match x {
            Value::Null => None,
            x => Some(x.as_u64().and_then(|p| p.try_into().ok()).context("enter a port between 1 and 65535")?),
        };
    }
    if let Some(x) = b.get("cpu_limit") {
        a.cpu_limit = x.as_f64();
    }
    if let Some(x) = b.get("mem_limit_mb") {
        a.mem_limit_mb = x.as_i64();
    }
    if let Some(x) = b["health_timeout"].as_u64() {
        a.health_timeout = x;
    }
    if let Some(x) = b["auto_deploy"].as_bool() {
        a.auto_deploy = x;
    }
    a.name = settings::check_name(&a.name)?;
    check_app(&a)?;
    let name = a.name.clone();
    ctx.db
        .write(move |c| {
            c.execute(
                "UPDATE apps SET name=?,repo_url=?,source_id=?,branch=?,image=?,build_type=?,root_dir=?,dockerfile=?,static_dir=?,build_cmd=?,
                 start_cmd=?,port=?,health_path=?,health_timeout=?,auto_deploy=?,watch_paths=?,cpu_limit=?,mem_limit_mb=?,shield=?,strategy=? WHERE id=?",
                params![
                    a.name, a.repo_url, a.source_id, a.branch, a.image, a.build_type, a.root_dir, a.dockerfile, a.static_dir, a.build_cmd,
                    a.start_cmd, a.port, a.health_path, a.health_timeout, a.auto_deploy, a.watch_paths, a.cpu_limit, a.mem_limit_mb, a.shield, a.strategy, a.id
                ],
            )?;
            Ok(())
        })
        .await?;
    // Protection takes effect at once; the rest with the next deployment.
    deploy::refresh_routes(&ctx).await?;
    audit(&ctx, &u, &v, "changed app", &name).await?;
    ok()
}

#[derive(Deserialize)]
struct Remove {
    #[serde(default)]
    delete_data: bool,
}
async fn remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>, Query(q): Query<Remove>) -> Out {
    let app = load(&ctx, &id).await?;
    deploy::delete(&ctx, &app, q.delete_data).await?;
    audit(&ctx, &u, &v, if q.delete_data { "deleted app and its data" } else { "deleted app" }, &app.name).await?;
    ok()
}

async fn action(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path((id, action)): Path<(String, String)>) -> Out {
    let app = load(&ctx, &id).await?;
    let mut out = json!({"ok": true});
    let done = match action.as_str() {
        "deploy" => {
            out["deployment"] = json!(deploy::enqueue(&ctx, &id, "manual", None).await?);
            "deployed app"
        }
        "apply" => {
            let live = app.live_deployment.clone().context("deploy the app first")?;
            out["deployment"] = json!(deploy::enqueue(&ctx, &id, deploy::APPLY, Some(live)).await?);
            "restarted app"
        }
        "stop" => {
            deploy::set_running(&ctx, &app, false).await?;
            "stopped app"
        }
        "start" => {
            deploy::set_running(&ctx, &app, true).await?;
            "started app"
        }
        _ => return Err(not_found()),
    };
    audit(&ctx, &u, &v, done, &app.name).await?;
    Ok(Json(out))
}

// --- Variables ---

async fn env_get(State(ctx): Cx, _: Deployer, Path(id): Path<String>) -> Out {
    load(&ctx, &id).await?;
    Ok(Json(json!(deploy::env(&ctx, &id).await?)))
}
async fn env_put(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<BTreeMap<String, String>>) -> Out {
    let app = load(&ctx, &id).await?;
    for (k, v) in &b {
        check_env_name(k)?;
        if v.contains('\0') {
            return Err(ApiError(StatusCode::BAD_REQUEST, format!("the value of {k} contains an invalid character")));
        }
    }
    let rows: Vec<_> = b.into_iter().map(|(k, v)| { let e = ctx.crypto.encrypt(&format!("env:{id}:{k}"), &v); (k, e) }).collect();
    ctx.db
        .write(move |c| {
            c.execute("DELETE FROM env_vars WHERE app_id=?", [&id])?;
            for (k, v) in rows {
                c.execute("INSERT INTO env_vars VALUES (?,?,?)", params![id, k, v])?;
            }
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "changed variables", &app.name).await?;
    ok()
}

// --- Volumes ---

#[derive(Deserialize)]
struct NewVolume {
    mount_path: String,
}
fn check_mount(p: &str) -> Result<String> {
    let p = p.trim().trim_end_matches('/');
    ensure!(
        p.starts_with('/') && p.len() < 300 && !p.contains([':', ',', '\0', '\n']) && !p.split('/').any(|s| s == ".." || s == "."),
        "enter a folder inside the container, such as /app/data"
    );
    let top = p.split('/').nth(1).unwrap_or_default();
    ensure!(!["proc", "sys", "dev", "bin", "sbin", "lib", "lib64", ""].contains(&top) && !["/etc", "/usr"].contains(&p), "{p} belongs to the system; choose another folder");
    Ok(p.into())
}
async fn volume_add(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<NewVolume>) -> Out {
    let app = load(&ctx, &id).await?;
    let path = check_mount(&b.mount_path)?;
    let (p, vid) = (path.clone(), crypto::id());
    let docker = format!("hosty-{}-{vid}", app.slug);
    ctx.db
        .write(move |c| {
            let taken: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM volumes WHERE app_id=? AND mount_path=?)", [&id, &p], |r| r.get(0))?;
            ensure!(!taken, "there is already a volume at {p}");
            c.execute("INSERT INTO volumes VALUES (?,?,?,?,?)", params![vid, id, docker, p, now()])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "added volume", &format!("{} {path}", app.name)).await?;
    ok()
}
/// Detaches a volume. The data goes only when asked, and only once no
/// container uses it, which Docker enforces.
async fn volume_remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path((id, vid)): Path<(String, String)>, Query(q): Query<Remove>) -> Out {
    let app = load(&ctx, &id).await?;
    let (i, x) = (id.clone(), vid.clone());
    let name: Option<String> = ctx
        .db
        .read(move |c| Ok(c.query_row("SELECT docker_name FROM volumes WHERE app_id=? AND id=?", [i, x], |r| r.get(0)).optional()?))
        .await?;
    let name = name.ok_or_else(not_found)?;
    if q.delete_data {
        ctx.docker
            .remove_volume(&name)
            .await
            .context("the volume is still in use. Detach it without deleting, apply the change, then delete the app's data")?;
    }
    ctx.db
        .write(move |c| {
            c.execute("DELETE FROM volumes WHERE id=? AND app_id=?", [vid, id])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, if q.delete_data { "deleted volume" } else { "detached volume" }, &format!("{} {name}", app.name)).await?;
    ok()
}

// --- Domains ---

#[derive(Deserialize)]
struct NewDomain {
    host: String,
    /// Send visitors to the app's other domain instead of serving the app.
    #[serde(default)]
    redirect_to: String,
}
async fn domain_add(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<NewDomain>) -> Out {
    load(&ctx, &id).await?;
    let host = net::clean_host(b.host.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/')).context("enter a domain such as example.com")?;
    let to = if b.redirect_to.is_empty() { String::new() } else { format!("https://{}", net::clean_host(&b.redirect_to).context("choose a valid domain to redirect to")?) };
    let did = crypto::id();
    let (d, h) = (did.clone(), host.clone());
    ctx.db
        .write(move |c| {
            let taken: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM domains WHERE host=?1) OR EXISTS(SELECT 1 FROM settings WHERE key='panel_domain' AND value=?1)",
                [&h],
                |r| r.get(0),
            )?;
            ensure!(!taken, "{h} is already in use on this server");
            c.execute("INSERT INTO domains VALUES (?,?,?,1,?,?)", params![d, id, h, to, now()])?;
            c.execute("UPDATE certs SET retry_at=0,failures=0 WHERE host=?", [h])?;
            Ok(())
        })
        .await?;
    deploy::refresh_routes(&ctx).await?;
    ctx.cert_wake.notify_one();
    audit(&ctx, &u, &v, "added domain", &host).await?;
    Ok(Json(json!({"id": did})))
}
async fn domain_host(ctx: &Ctx, app: &str, id: &str) -> Result<String, ApiError> {
    let (a, i) = (app.to_owned(), id.to_owned());
    let h: Option<String> = ctx
        .db
        .read(move |c| Ok(c.query_row("SELECT host FROM domains WHERE app_id=? AND id=?", [a, i], |r| r.get(0)).optional()?))
        .await?;
    h.ok_or_else(not_found)
}
async fn domain_check(State(ctx): Cx, _: Viewer, Path((id, did)): Path<(String, String)>) -> Out {
    let host = domain_host(&ctx, &id, &did).await?;
    Ok(Json(json!(certs::dns_state(&ctx, &host).await)))
}
#[derive(Deserialize)]
struct EditDomain {
    https: Option<bool>,
}
/// Turns HTTPS on or off, and asks for a certificate again right away.
async fn domain_edit(State(ctx): Cx, _: Deployer, Path((id, did)): Path<(String, String)>, Json(b): Json<EditDomain>) -> Out {
    let host = domain_host(&ctx, &id, &did).await?;
    ctx.db
        .write(move |c| {
            if let Some(h) = b.https {
                c.execute("UPDATE domains SET https=? WHERE id=?", params![h, did])?;
            }
            c.execute("UPDATE certs SET retry_at=0 WHERE host=?", [host])?;
            Ok(())
        })
        .await?;
    deploy::refresh_routes(&ctx).await?;
    ctx.cert_wake.notify_one();
    ok()
}
async fn domain_remove(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path((id, did)): Path<(String, String)>) -> Out {
    let host = domain_host(&ctx, &id, &did).await?;
    let h = host.clone();
    ctx.db
        .write(move |c| {
            c.execute("DELETE FROM domains WHERE id=?", [did])?;
            c.execute("DELETE FROM certs WHERE host=?", [h])?;
            Ok(())
        })
        .await?;
    ctx.certs.reload(&ctx).await?;
    deploy::refresh_routes(&ctx).await?;
    audit(&ctx, &u, &v, "removed domain", &host).await?;
    ok()
}

// --- Logs ---

type Events = Sse<KeepAliveStream>;
type KeepAliveStream = std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>;
fn sse(s: impl Stream<Item = Event> + Send + 'static) -> impl IntoResponse {
    let s: KeepAliveStream = Box::pin(s.map(Ok));
    let e: Events = Sse::new(s);
    e.keep_alive(KeepAlive::default())
}

async fn logs(State(ctx): Cx, _: Viewer, Path(id): Path<String>) -> Result<impl IntoResponse, ApiError> {
    let app = load(&ctx, &id).await?;
    let c = app.container_id.context("the app has not been deployed yet")?;
    let lines = ctx.docker.logs(&c, 300, true).map(|l| Event::default().data(l));
    // Tell the page that the container ended, so it can reconnect to the next.
    let end = futures_util::stream::once(async { Event::default().event("end").data("") });
    Ok(sse(lines.chain(end)))
}

async fn usage(State(ctx): Cx, _: Viewer, Path(id): Path<String>) -> Out {
    let app = load(&ctx, &id).await?;
    let status = match &app.container_id {
        Some(c) => ctx.docker.inspect(c).await?,
        None => None,
    };
    let pid = status.filter(|s| s.running).and_then(|s| s.pid);
    Ok(Json(json!(pid.map(crate::monitor::container))))
}

async fn deployment(State(ctx): Cx, _: Viewer, Path(id): Path<String>) -> Out {
    Ok(Json(one_deployment(&ctx, &id).await?))
}
async fn one_deployment(ctx: &Ctx, id: &str) -> Result<Value, ApiError> {
    let id = id.to_owned();
    let s: Option<String> = ctx
        .db
        .read(move |c| Ok(c.query_row(&format!("SELECT {DEPLOYMENT} FROM deployments d WHERE id=?"), [id], |r| r.get(0)).optional()?))
        .await?;
    s.map(|s| parsed(Some(s))).ok_or_else(not_found)
}

/// Follows a deployment's log file until the deployment ends.
async fn deployment_log(State(ctx): Cx, _: Viewer, Path(id): Path<String>) -> Result<impl IntoResponse, ApiError> {
    one_deployment(&ctx, &id).await?;
    let path = ctx.cfg.log_path(&id);
    struct Tail {
        file: Option<tokio::fs::File>,
        rest: Vec<u8>,
        done: bool,
    }
    let start = Tail { file: None, rest: vec![], done: false };
    let s = futures_util::stream::unfold(start, move |mut t| {
        let (ctx, id, path) = (ctx.clone(), id.clone(), path.clone());
        async move {
            loop {
                if t.done {
                    return None;
                }
                // Ask before reading, so nothing written in between is missed.
                let active = one_deployment(&ctx, &id)
                    .await
                    .is_ok_and(|d| matches!(d["status"].as_str(), Some("queued" | "running")));
                if t.file.is_none() {
                    t.file = tokio::fs::File::open(&path).await.ok();
                }
                let mut buf = vec![0; 64 * 1024];
                let n = match &mut t.file {
                    Some(f) => f.read(&mut buf).await.unwrap_or(0),
                    None => 0,
                };
                if n > 0 {
                    t.rest.extend_from_slice(&buf[..n]);
                    if let Some(end) = t.rest.iter().rposition(|b| *b == b'\n') {
                        let text = String::from_utf8_lossy(&t.rest[..end]).into_owned();
                        t.rest.drain(..=end);
                        return Some((Event::default().data(text), t));
                    }
                } else if active {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                } else {
                    t.done = true;
                    return Some((Event::default().event("end").data(""), t));
                }
            }
        }
    });
    Ok(sse(s))
}

async fn cancel(State(ctx): Cx, _: Deployer, Path(id): Path<String>) -> Out {
    one_deployment(&ctx, &id).await?;
    deploy::cancel(&ctx, &id).await?;
    ok()
}
async fn rollback(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    let d = one_deployment(&ctx, &id).await?;
    if d["can_rollback"].as_i64() != Some(1) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "that version is no longer stored on the server".into()));
    }
    let app = d["app_id"].as_str().unwrap_or_default();
    let n = deploy::enqueue(&ctx, app, "rollback", Some(id)).await?;
    audit(&ctx, &u, &v, "rolled back app", app).await?;
    Ok(Json(json!({"deployment": n})))
}

// --- Webhooks ---

async fn webhook_info(State(ctx): Cx, _: Deployer, Path(id): Path<String>) -> Out {
    let app = load(&ctx, &id).await?;
    let panel = ctx.db.setting("panel_domain").await?.filter(|p| ctx.certs.has(p));
    let base = panel.map_or_else(|| format!("http://{}", ctx.cfg.public_ip), |p| format!("https://{p}"));
    Ok(Json(json!({"url": format!("{base}/api/hooks/app/{id}"), "secret": app.webhook_secret})))
}

fn header<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("")
}
fn repo_path(url: &str) -> String {
    url::Url::parse(url).map(|u| u.path().trim_matches('/').trim_end_matches(".git").to_lowercase()).unwrap_or_default()
}

/// One address for all repositories shared with a GitHub App.
async fn hook_github(State(ctx): Cx, h: HeaderMap, body: Bytes) -> Out {
    let sig = header(&h, "x-hub-signature-256");
    let source = git::github_apps(&ctx)
        .await?
        .into_iter()
        .find(|(_, a)| git::signature_ok(&a.webhook_secret, &body, sig))
        .ok_or_else(|| ApiError(StatusCode::FORBIDDEN, "wrong signature".into()))?
        .0;
    if header(&h, "x-github-event") != "push" {
        return ok();
    }
    let v: Value = serde_json::from_slice(&body).context("invalid JSON")?;
    let Some(push) = git::parse_push(&v) else { return ok() };
    let apps = ctx
        .db
        .read(move |c| {
            db::rows(c, "SELECT * FROM apps WHERE source_kind='git' AND auto_deploy=1 AND source_id=? AND branch=?", params![source, push.branch], App::from_row)
                .map(|a| (a, push))
        })
        .await?;
    let (apps, push) = apps;
    let mut n = 0;
    for a in apps {
        if repo_path(&a.repo_url) == push.repo.to_lowercase() && git::touches(&a.watch_paths, push.files.as_deref()) {
            deploy::enqueue(&ctx, &a.id, "push", None).await?;
            n += 1;
        }
    }
    Ok(Json(json!({"deployed": n})))
}

/// Per-app address for GitLab, Gitea, Bitbucket and plain GitHub webhooks.
async fn hook_app(State(ctx): Cx, Path(id): Path<String>, h: HeaderMap, body: Bytes) -> Out {
    use subtle::ConstantTimeEq;
    let denied = || ApiError(StatusCode::FORBIDDEN, "wrong signature".into());
    let app = load(&ctx, &id).await.map_err(|_| denied())?;
    let gitlab = header(&h, "x-gitlab-token");
    let good = bool::from(gitlab.as_bytes().ct_eq(app.webhook_secret.as_bytes()))
        || ["x-hub-signature-256", "x-hub-signature", "x-gitea-signature"]
            .iter()
            .any(|k| git::signature_ok(&app.webhook_secret, &body, header(&h, k)));
    if !good {
        return Err(denied());
    }
    let v: Value = serde_json::from_slice(&body).context("the webhook must send JSON")?;
    let Some(push) = git::parse_push(&v) else { return ok() };
    let wanted = app.source_kind == "git" && app.auto_deploy && push.branch == app.branch && git::touches(&app.watch_paths, push.files.as_deref());
    if wanted {
        deploy::enqueue(&ctx, &id, "push", None).await?;
    }
    Ok(Json(json!({"deployed": i32::from(wanted)})))
}
