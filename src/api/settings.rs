//! Account, Git connections, protection and server settings.
use super::*;
use crate::{certs, databases, deploy, git, net, shield};
use axum::{
    Extension,
    extract::{Path, Query},
    response::Redirect,
    routing::{delete, put},
};

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/account/password", post(password))
        .route("/api/account/totp", post(totp_start).put(totp_enable).delete(totp_disable))
        .route("/api/projects", post(project_create))
        .route("/api/projects/{id}", put(project_rename).delete(project_delete))
        .route("/api/git", get(git_list).post(git_token))
        .route("/api/git/{id}", delete(git_delete))
        .route("/api/git/{id}/repos", get(repos))
        .route("/api/git/branches", post(branches))
        .route("/api/git/github", post(github_manifest))
        .route("/api/git/github/callback", get(github_callback))
        .route("/api/shield", get(shield_get).put(shield_put))
        .route("/api/shield/bans/{ip}", delete(unban))
        .route("/api/server", get(server).put(server_put))
        .route("/api/metrics", get(metrics))
        .route("/api/audit", get(audit_list))
}

#[derive(Deserialize)]
struct Password {
    current: String,
    new: String,
}
/// Asks again before something that a borrowed session must not do.
pub async fn confirm_password(ctx: &Ctx, user: &User, v: &Visitor, headers: &HeaderMap, given: String) -> Result<(), ApiError> {
    if given.len() > 200 {
        return Err(ApiError(StatusCode::BAD_REQUEST, "that password is too long".into()));
    }
    let from = place(v, headers);
    may_try(ctx, v, &from, &user.email)?;
    let id = user.id.clone();
    let hash: String = ctx
        .db
        .read(move |c| Ok(c.query_row("SELECT password_hash FROM users WHERE id=?", [id], |r| r.get(0))?))
        .await?;
    let _slot = ctx.hashing.acquire().await.context("shutting down")?;
    let good = tokio::task::spawn_blocking(move || auth::verify_password(&given, &hash))
        .await
        .context("password check failed")?;
    if !good {
        ctx.watch.count(&watch::PASSWORD_FAILED, &from, &user.email, "wrong password while signed in");
        log_refusal(v);
        return Err(ApiError(StatusCode::FORBIDDEN, "your current password is not right".into()));
    }
    ctx.logins.succeeded(v.ip);
    Ok(())
}
async fn password(State(ctx): Cx, Viewer(u): Viewer, Extension(v): Extension<Visitor>, headers: HeaderMap, Json(b): Json<Password>) -> Out {
    check_password(&b.new)?;
    confirm_password(&ctx, &u, &v, &headers, b.current).await?;
    let hash = hashed(&ctx, b.new).await?;
    let (id, keep) = (u.id.clone(), crypto::sha256_hex(cookie(&headers).unwrap_or_default()));
    ctx.db
        .write(move |c| {
            c.execute("UPDATE users SET password_hash=? WHERE id=?", params![hash, &id])?;
            c.execute("DELETE FROM sessions WHERE user_id=? AND token_hash<>?", params![id, keep])?;
            c.execute("DELETE FROM api_tokens WHERE user_id=?", [&id])?;
            Ok(())
        })
        .await?;
    account(&ctx, &u, &v, &headers, "changed password").await?;
    ok()
}

/// For the activity and the security log.
async fn account(ctx: &Ctx, u: &User, v: &Visitor, headers: &HeaderMap, what: &'static str) -> Result<()> {
    audit(ctx, u, v, what, "").await?;
    watch::note(&ctx.db, &watch::ACCOUNT, &place(v, headers), &u.email, what).await
}

async fn totp_start(State(ctx): Cx, Viewer(u): Viewer) -> Out {
    if u.totp {
        return Err(ApiError(StatusCode::CONFLICT, "two-factor login is already on".into()));
    }
    let secret = auth::new_totp_secret();
    let url = format!("otpauth://totp/hosty:{}?secret={secret}&issuer=hosty", u.email.replace(['?', '&', '#', '%'], ""));
    let svg = qrcode::QrCode::new(url.as_bytes())
        .context("cannot draw the code")?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(200, 200)
        .build();
    // The browser returns the secret when it confirms the first code.
    let sealed = ctx.crypto.encrypt(&format!("totp-new:{}", u.id), &secret);
    Ok(Json(json!({"secret": secret, "svg": svg, "sealed": sealed})))
}
#[derive(Deserialize)]
struct TotpEnable {
    sealed: String,
    code: String,
    password: String,
}
async fn totp_enable(State(ctx): Cx, Viewer(u): Viewer, Extension(v): Extension<Visitor>, headers: HeaderMap, Json(b): Json<TotpEnable>) -> Out {
    if u.totp {
        return Err(ApiError(StatusCode::CONFLICT, "two-factor login is already on".into()));
    }
    // Otherwise somebody at an open browser could lock the owner out.
    confirm_password(&ctx, &u, &v, &headers, b.password).await?;
    let secret = ctx.crypto.decrypt(&format!("totp-new:{}", u.id), &b.sealed)?;
    let step = auth::verify_totp(&secret, &b.code, 0).context("that code is not right")?;
    let (id, s) = (u.id.clone(), ctx.crypto.encrypt(&format!("totp:{}", u.id), &secret));
    let keep = crypto::sha256_hex(cookie(&headers).unwrap_or_default());
    ctx.db
        .write(move |c| {
            let n = c.execute("UPDATE users SET totp_secret=?,totp_last_step=? WHERE id=? AND totp_secret IS NULL", params![s, step, &id])?;
            ensure!(n == 1, "two-factor login is already on");
            // Whoever signed in with only the password has to come again with a code.
            c.execute("DELETE FROM sessions WHERE user_id=? AND token_hash<>?", params![id, keep])?;
            Ok(())
        })
        .await?;
    account(&ctx, &u, &v, &headers, "turned on two-factor login").await?;
    ok()
}
#[derive(Deserialize)]
struct Confirm {
    password: String,
}
async fn totp_disable(State(ctx): Cx, Viewer(u): Viewer, Extension(v): Extension<Visitor>, headers: HeaderMap, Json(b): Json<Confirm>) -> Out {
    confirm_password(&ctx, &u, &v, &headers, b.password).await?;
    let id = u.id.clone();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE users SET totp_secret=NULL WHERE id=?", [id])?;
            Ok(())
        })
        .await?;
    account(&ctx, &u, &v, &headers, "turned off two-factor login").await?;
    watch::warn(&ctx, &format!("totp {}", u.id), &format!("{} turned off two-factor login", u.email), &format!("From {}. If this was not you, change your password.", v.ip));
    ok()
}

// --- Projects ---

#[derive(Deserialize)]
struct Name {
    name: String,
}
pub fn check_name(n: &str) -> Result<String> {
    let n = n.trim();
    ensure!(!n.is_empty() && n.chars().count() <= 60 && !n.chars().any(char::is_control), "enter a name of up to 60 characters");
    Ok(n.into())
}
async fn project_create(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<Name>) -> Out {
    let name = check_name(&b.name)?;
    let id = crypto::id();
    let (i, n) = (id.clone(), name.clone());
    ctx.db
        .write(move |c| {
            c.execute("INSERT INTO projects(id,name,created_at) VALUES (?,?,?)", params![i, n, now()])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "created project", &name).await?;
    Ok(Json(json!({"id": id})))
}
async fn project_rename(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<Name>) -> Out {
    let name = check_name(&b.name)?;
    let n = name.clone();
    ctx.db
        .write(move |c| {
            c.execute("UPDATE projects SET name=? WHERE id=?", params![n, id])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "renamed project", &name).await?;
    ok()
}
/// The project for something new. Without any project, the first one is made.
pub fn project_for(c: &rusqlite::Connection, id: &str) -> Result<String> {
    let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)", [id], |r| r.get(0))?;
    if exists {
        return Ok(id.into());
    }
    let none: bool = c.query_row("SELECT NOT EXISTS(SELECT 1 FROM projects)", [], |r| r.get(0))?;
    ensure!(none && id.is_empty(), "that project no longer exists");
    let id = crypto::id();
    c.execute("INSERT INTO projects(id,name,created_at) VALUES (?,'My project',?)", params![id, now()])?;
    Ok(id)
}
#[derive(Deserialize)]
struct RemoveProject {
    #[serde(default)]
    delete_data: bool,
}
/// Deletes a project with everything in it. When one part fails, the project
/// stays with what is left, so that it can be tried again.
async fn project_delete(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Query(q): Query<RemoveProject>) -> Out {
    owner(&u, &id)?;
    let i = id.clone();
    let (name, apps, databases) = ctx
        .db
        .read(move |c| {
            let name: Option<String> = c.query_row("SELECT name FROM projects WHERE id=?", [&i], |r| r.get(0)).optional()?;
            // Previews go with their app.
            let apps = db::rows(c, "SELECT * FROM apps WHERE project_id=? AND parent_id IS NULL ORDER BY created_at", [&i], deploy::App::from_row)?;
            let databases = db::rows(c, "SELECT * FROM databases WHERE project_id=? ORDER BY created_at", [&i], databases::Database::from_row)?;
            Ok((name, apps, databases))
        })
        .await?;
    let name = name.ok_or_else(not_found)?;
    let stuck = |what: &str| format!("{what} could not be deleted, so the project is still there with what is left. Try again");
    // Apps first, because they use the databases.
    for a in &apps {
        deploy::delete(&ctx, a, q.delete_data).await.with_context(|| stuck(&a.name))?;
    }
    for d in &databases {
        databases::delete(&ctx, d, q.delete_data).await.with_context(|| stuck(&d.name))?;
    }
    ctx.db
        .write(move |c| {
            let new: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM apps WHERE project_id=?1) OR EXISTS(SELECT 1 FROM databases WHERE project_id=?1)", [&id], |r| r.get(0))?;
            ensure!(!new, "something was added to this project meanwhile, so it is still there");
            c.execute("DELETE FROM projects WHERE id=?", [id])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, if q.delete_data { "deleted project and its data" } else { "deleted project" }, &name).await?;
    ok()
}

// --- Git connections ---

async fn git_list(State(ctx): Cx, Viewer(u): Viewer) -> Out {
    if u.projects.is_some() {
        return Ok(Json(json!([])));
    }
    let v = ctx
        .db
        .read(|c| {
            db::rows(c, "SELECT id,kind,name,host FROM git_sources ORDER BY created_at", [], |r| {
                Ok(json!({"id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "host": r.get::<_, String>(3)?}))
            })
        })
        .await?;
    Ok(Json(json!(v)))
}
#[derive(Deserialize)]
struct NewToken {
    name: String,
    host: String,
    #[serde(default)]
    username: String,
    token: String,
}
async fn git_token(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<NewToken>) -> Out {
    let name = check_name(&b.name)?;
    let host = net::clean_host(b.host.trim().trim_start_matches("https://").trim_end_matches('/')).context("enter the Git server's name, such as gitlab.com")?;
    let token = b.token.trim().to_owned();
    if token.is_empty() || token.chars().chain(b.username.chars()).any(char::is_control) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "enter an access token".into()));
    }
    let id = crypto::id();
    let data = serde_json::to_string(&git::TokenSource { username: b.username.trim().into(), token }).context("invalid token")?;
    let data = ctx.crypto.encrypt(&format!("git:{id}"), &data);
    let (i, n) = (id.clone(), name.clone());
    ctx.db
        .write(move |c| {
            c.execute("INSERT INTO git_sources VALUES (?,'token',?,?,?,?)", params![i, n, host, data, now()])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "added Git connection", &name).await?;
    Ok(Json(json!({"id": id})))
}
async fn git_delete(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    let i = id.clone();
    ctx.db
        .write(move |c| {
            c.execute("DELETE FROM git_sources WHERE id=?", [i])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "removed Git connection", &id).await?;
    ok()
}
async fn repos(State(ctx): Cx, Deployer(u): Deployer, Path(id): Path<String>) -> Out {
    whole(&u)?;
    Ok(Json(json!(git::repositories(&ctx, &id).await?)))
}
#[derive(Deserialize)]
struct Branches {
    url: String,
    source_id: Option<String>,
}
async fn branches(State(ctx): Cx, Deployer(u): Deployer, Json(b): Json<Branches>) -> Out {
    whole(&u)?;
    let url = git::check_url(&b.url)?;
    let p = git::locate(&ctx, b.source_id.as_deref(), &url, None).await?;
    Ok(Json(json!(git::branches(&p.url, p.login.as_ref()).await?)))
}

/// The browser posts this description to GitHub, which creates the app and
/// sends the owner back to the callback below.
#[derive(Deserialize)]
struct Origin {
    origin: String,
}
async fn github_manifest(State(ctx): Cx, Admin(u): Admin, Json(b): Json<Origin>) -> Out {
    let o = url::Url::parse(&b.origin).context("unexpected address")?.origin().ascii_serialization();
    let panel = ctx.db.setting("panel_domain").await?.filter(|p| ctx.certs.has(p));
    let hooks = panel.map_or_else(|| format!("http://{}", ctx.cfg.public_ip), |p| format!("https://{p}"));
    let state = ctx.crypto.encrypt("github-state", &format!("{}:{}", u.id, now()));
    Ok(Json(json!({
        "state": state,
        "manifest": {
            "name": format!("hosty-{}", &crypto::id()[..6]),
            "url": o,
            "hook_attributes": {"url": format!("{hooks}/api/hooks/github"), "active": true},
            "redirect_url": format!("{o}/api/git/github/callback"),
            "setup_url": format!("{o}/settings/git"),
            "public": false,
            "default_permissions": {"contents": "read", "metadata": "read", "pull_requests": "read"},
            "default_events": ["push", "pull_request"],
        }
    })))
}
#[derive(Deserialize)]
struct Callback {
    code: String,
    state: String,
}
async fn github_callback(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Query(q): Query<Callback>) -> Result<Redirect, ApiError> {
    let s = ctx.crypto.decrypt("github-state", &q.state).context("this link is not valid, start again")?;
    let (id, at) = s.split_once(':').context("this link is not valid")?;
    if id != u.id || now() - at.parse::<i64>().unwrap_or(0) > 3600 {
        return Err(ApiError(StatusCode::BAD_REQUEST, "this link has expired, start again".into()));
    }
    let to = git::finish_github_app(&ctx, &q.code).await?;
    audit(&ctx, &u, &v, "added Git connection", "GitHub App").await?;
    Ok(Redirect::to(&to))
}

// --- Protection ---

async fn shield_get(State(ctx): Cx, Viewer(u): Viewer) -> Out {
    whole(&u)?;
    use std::sync::atomic::Ordering::Relaxed;
    let lists: shield::Lists = match ctx.db.setting("shield_lists").await? {
        Some(s) => serde_json::from_str(&s).context("stored lists are damaged")?,
        None => Default::default(),
    };
    // An address can be banned from the sites and from the panel.
    let mut bans = ctx.shield.bans();
    for b in ctx.gate.bans() {
        if !bans.iter().any(|x| x.ip == b.ip) {
            bans.push(b);
        }
    }
    Ok(Json(json!({
        "lists": lists,
        "bans": bans,
        "limited": ctx.shield.limited.load(Relaxed) + ctx.gate.limited.load(Relaxed),
        "blocked": ctx.shield.blocked.load(Relaxed) + ctx.gate.blocked.load(Relaxed),
    })))
}
async fn shield_put(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(l): Json<shield::Lists>) -> Out {
    if let Some(bad) = l.allow.iter().chain(&l.block).find(|s| net::Cidr::parse(s).is_none()) {
        return Err(ApiError(StatusCode::BAD_REQUEST, format!("\"{bad}\" is not an address or range")));
    }
    let has = |list: &[String]| list.iter().filter_map(|s| net::Cidr::parse(s)).any(|c| c.contains(v.ip));
    if has(&l.block) && !has(&l.allow) {
        return Err(ApiError(StatusCode::BAD_REQUEST, format!("the block list contains your own address, {}. You would lock yourself out", v.ip)));
    }
    let s = serde_json::to_string(&l).context("invalid lists")?;
    ctx.db.set_setting("shield_lists", s).await?;
    ctx.shield.set_lists(&l);
    ctx.gate.set_lists(&l);
    audit(&ctx, &u, &v, "changed protection lists", "").await?;
    ok()
}
async fn unban(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(ip): Path<std::net::IpAddr>) -> Out {
    whole(&u)?;
    ctx.shield.unban(ip);
    ctx.gate.unban(ip);
    audit(&ctx, &u, &v, "let address in again", &ip.to_string()).await?;
    ok()
}

// --- Server ---

async fn server(State(ctx): Cx, Viewer(u): Viewer) -> Out {
    whole(&u)?;
    let panel = ctx.db.setting("panel_domain").await?.unwrap_or_default();
    let p = panel.clone();
    let error: Option<String> = ctx
        .db
        .read(move |c| Ok(c.query_row("SELECT error FROM certs WHERE host=?", [p], |r| r.get(0)).optional()?))
        .await?;
    Ok(Json(json!({
        "public_ip": ctx.cfg.public_ip,
        "docker": ctx.docker.ping().await.map_err(|e| format!("{e:#}")),
        "panel_domain": panel,
        "root_redirect": ctx.db.setting("root_redirect").await?.unwrap_or_default(),
        "panel_ready": ctx.certs.has(&panel),
        "panel_error": error,
        "panel_dns": if panel.is_empty() { None } else { Some(certs::dns_state(&ctx, &panel).await) },
    })))
}
#[derive(Deserialize)]
struct ServerPut {
    /// Left out means unchanged, for both.
    panel_domain: Option<String>,
    root_redirect: Option<String>,
}
async fn server_put(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<ServerPut>) -> Out {
    let old = ctx.db.setting("panel_domain").await?.unwrap_or_default();
    let host = match &b.panel_domain {
        None => old.clone(),
        Some(d) if d.trim().is_empty() => String::new(),
        Some(d) => net::clean_host(d).context("that is not a valid domain")?,
    };
    let to = match &b.root_redirect {
        None => ctx.db.setting("root_redirect").await?.unwrap_or_default(),
        Some(t) => t.trim().to_owned(),
    };
    if !to.is_empty() {
        let url = to.parse::<axum::http::Uri>().ok().filter(|x| matches!(x.scheme_str(), Some("http" | "https")));
        let there = url.as_ref().and_then(|x| x.host()).context("enter a full web address, such as https://example.com")?.to_ascii_lowercase();
        // It would send visitors round in circles.
        if there == host || there == ctx.cfg.public_ip {
            return Err(ApiError(StatusCode::BAD_REQUEST, "that address is this panel. Choose another website".into()));
        }
    }
    let (h, t) = (host.clone(), to.clone());
    ctx.db
        .write(move |c| {
            let n: i64 = c.query_row("SELECT count(*) FROM domains WHERE host=?", [&h], |r| r.get(0))?;
            ensure!(n == 0, "an app already uses this domain");
            db::set_setting(c, "panel_domain", &h)?;
            db::set_setting(c, "root_redirect", &t)?;
            c.execute("UPDATE certs SET retry_at=0 WHERE host=?", [h])?;
            Ok(())
        })
        .await?;
    if b.panel_domain.is_some() {
        crate::deploy::refresh_routes(&ctx).await?;
        ctx.cert_wake.notify_one();
        audit(&ctx, &u, &v, "changed panel domain", &host).await?;
    }
    if b.root_redirect.is_some() {
        audit(&ctx, &u, &v, "changed where strangers are sent", &to).await?;
    }
    ok()
}
async fn metrics(State(ctx): Cx, Viewer(u): Viewer) -> Out {
    whole(&u)?;
    Ok(Json(json!(crate::monitor::server(&ctx.cfg.data_dir))))
}
async fn audit_list(State(ctx): Cx, _: Admin) -> Out {
    let v = ctx
        .db
        .read(|c| {
            db::rows(c, "SELECT at,user,ip,action,target FROM audit_log ORDER BY id DESC LIMIT 200", [], |r| {
                Ok(json!({"at": r.get::<_, i64>(0)?, "user": r.get::<_, String>(1)?, "ip": r.get::<_, String>(2)?, "action": r.get::<_, String>(3)?, "target": r.get::<_, String>(4)?}))
            })
        })
        .await?;
    Ok(Json(json!(v)))
}
