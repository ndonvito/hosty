//! The control panel's HTTP interface.
mod apps;
mod data;
mod mcp;
mod server;
mod settings;
mod team;
mod templates;
mod terminal;
#[cfg(test)]
mod tests;

use crate::{
    Ctx,
    auth::{self, Role, User},
    crypto,
    db::{self, now},
    proxy::Visitor,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, FromRequestParts, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub type Cx = State<Arc<Ctx>>;
pub type Out = Result<Json<Value>, ApiError>;

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        if e.chain().any(|c| c.is::<rusqlite::Error>()) {
            tracing::error!("database: {e:#}");
            return Self(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong. See the hosty log.".into());
        }
        Self(StatusCode::BAD_REQUEST, format!("{e:#}"))
    }
}
pub fn not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "not found".into())
}
pub fn ok() -> Out {
    Ok(Json(json!({"ok": true})))
}

/// Signed-in users with at least the given role. Roles are ordered.
pub struct Viewer(#[allow(dead_code)] pub User);
pub struct Deployer(pub User);
pub struct Admin(pub User);
/// For things that concern the whole server: refuses people who may only see
/// some of its projects.
pub fn whole(u: &User) -> Result<(), ApiError> {
    if u.projects.is_some() {
        return Err(ApiError(StatusCode::FORBIDDEN, "you only have access to some projects".into()));
    }
    Ok(())
}
pub fn project(u: &User, id: &str) -> Result<(), ApiError> {
    if u.may_see(id) { Ok(()) } else { Err(not_found()) }
}

/// For deleting: only admins and the owners of the project.
pub fn owner(u: &User, id: &str) -> Result<(), ApiError> {
    project(u, id)?;
    if u.may_delete(id) {
        return Ok(());
    }
    Err(ApiError(StatusCode::FORBIDDEN, "only admins and the owners of this project can delete it or what is in it".into()))
}

async fn signed_in(headers: &HeaderMap, agent: Option<&mcp::Agent>, ctx: &Ctx, need: Role) -> Result<User, ApiError> {
    let denied = || ApiError(StatusCode::UNAUTHORIZED, "please sign in".into());
    let user = match agent {
        Some(agent) => agent.0.clone(),
        None => {
            let token = cookie(headers).ok_or_else(denied)?.to_owned();
            ctx.db.read(move |c| auth::session_user(c, &token)).await?.ok_or_else(denied)?
        }
    };
    if user.role < need {
        return Err(ApiError(StatusCode::FORBIDDEN, "your role does not allow this".into()));
    }
    Ok(user)
}
macro_rules! role_extractor {
    ($t:ident) => {
        impl FromRequestParts<Arc<Ctx>> for $t {
            type Rejection = ApiError;
            async fn from_request_parts(p: &mut Parts, ctx: &Arc<Ctx>) -> Result<Self, ApiError> {
                signed_in(&p.headers, p.extensions.get(), ctx, Role::$t).await.map(Self)
            }
        }
    };
}
role_extractor!(Viewer);
role_extractor!(Deployer);
role_extractor!(Admin);

const COOKIE: &str = "__Host-hosty";
fn cookie(h: &HeaderMap) -> Option<&str> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|p| p.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}
fn set_cookie(value: &str, age: i64) -> [(header::HeaderName, String); 1] {
    [(
        header::SET_COOKIE,
        format!("{COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={age}"),
    )]
}

pub async fn audit(ctx: &Ctx, user: &User, v: &Visitor, action: &'static str, target: &str) -> Result<()> {
    let (u, ip, t) = (user.email.clone(), v.ip.to_string(), target.to_owned());
    ctx.db
        .write(move |c| {
            c.execute("INSERT INTO audit_log(at,user,ip,action,target) VALUES (?,?,?,?,?)", params![now(), u, ip, action, t])?;
            c.execute("DELETE FROM audit_log WHERE id<=(SELECT max(id) FROM audit_log)-5000", [])?;
            Ok(())
        })
        .await
}

pub fn router(ctx: Arc<Ctx>) -> Router {
    Router::new()
        .route("/api/state", get(state))
        .route("/api/setup", post(setup))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .merge(apps::routes())
        .merge(data::routes())
        .merge(mcp::routes())
        .merge(server::routes())
        .merge(settings::routes())
        .merge(team::routes())
        .merge(templates::routes())
        .merge(terminal::routes())
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .fallback(assets)
        .layer(middleware::from_fn(protect))
        .with_state(ctx)
}

/// Refuses changes requested by other websites, and adds security headers.
async fn protect(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let safe = matches!(*req.method(), Method::GET | Method::HEAD);
    // Browsers only send a custom header to other sites after asking, and we
    // never give permission.
    if !safe && !path.starts_with("/api/hooks/") && path != "/mcp" && !req.headers().contains_key("x-hosty") {
        return ApiError(StatusCode::FORBIDDEN, "missing x-hosty header".into()).into_response();
    }
    let api = path.starts_with("/api/") || path == "/mcp";
    let mut r = if safe {
        next.run(req).await
    } else {
        // When somebody closes the page, a change must not stop halfway.
        tokio::spawn(next.run(req)).await.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    };
    let h = r.headers_mut();
    for (k, v) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; form-action 'self' https://github.com; frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    if api {
        h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    }
    r
}

#[derive(rust_embed::RustEmbed)]
#[folder = "web/dist"]
#[allow_missing = true]
struct Dist;

/// The dashboard. Its files are stored compressed (see web/vite.config.ts).
async fn assets(uri: Uri) -> Response {
    let p = uri.path().trim_start_matches('/');
    if p.starts_with("api/") {
        return not_found().into_response();
    }
    let (name, file) = match Dist::get(&format!("{p}.gz")) {
        Some(f) if !p.is_empty() => (p, f),
        _ => match Dist::get("index.html.gz") {
            Some(f) => ("index.html", f),
            None => return (StatusCode::NOT_FOUND, "The dashboard was not built into this binary.").into_response(),
        },
    };
    let cache = if name.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    Response::builder()
        .header(header::CONTENT_TYPE, mime_guess::from_path(name).first_or_octet_stream().as_ref())
        .header(header::CONTENT_ENCODING, "gzip")
        .header(header::CACHE_CONTROL, cache)
        .body(Body::from(file.data))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

// --- First start and sign-in ---

async fn user_count(ctx: &Ctx) -> Result<i64> {
    ctx.db.read(|c| Ok(c.query_row("SELECT count(*) FROM users", [], |r| r.get(0))?)).await
}
/// Until the first account exists, a one-time token proves access to the server.
pub async fn ensure_setup_token(ctx: &Ctx) -> Result<()> {
    let p = ctx.cfg.setup_token_path();
    if user_count(ctx).await? > 0 {
        _ = std::fs::remove_file(p);
    } else if !p.exists() {
        crypto::write_private(&p, crypto::token().as_bytes())?;
    }
    Ok(())
}

async fn state(State(ctx): Cx, headers: HeaderMap) -> Out {
    let mut user = None;
    if let Some(t) = cookie(&headers).map(str::to_owned) {
        user = ctx.db.read(move |c| auth::session_user(c, &t)).await?;
    }
    // Strangers do not need to know which version runs here.
    let version = user.as_ref().map(|_| env!("CARGO_PKG_VERSION"));
    // Only admins can upgrade.
    let offer = if user.as_ref().is_some_and(|u| u.role == Role::Admin) { crate::upgrade::offer(&ctx).await? } else { None };
    Ok(Json(json!({"setup_needed": user_count(&ctx).await? == 0, "user": user, "version": version, "upgrade": offer})))
}

pub fn check_password(p: &str) -> Result<()> {
    ensure!(p.chars().count() >= 10, "use a password of at least 10 characters");
    ensure!(p.len() <= 200, "that password is too long");
    Ok(())
}

pub fn check_email(e: &str) -> Result<String> {
    let e = e.trim();
    let good = e.len() < 200 && !e.contains(char::is_whitespace) && e.split_once('@').is_some_and(|(a, d)| !a.is_empty() && d.contains('.'));
    ensure!(good, "enter a valid email address");
    Ok(e.into())
}

#[derive(Deserialize)]
struct Setup {
    token: String,
    email: String,
    password: String,
}
async fn setup(State(ctx): Cx, axum::Extension(v): axum::Extension<Visitor>, Json(b): Json<Setup>) -> Result<Response, ApiError> {
    use subtle::ConstantTimeEq;
    if let Some(s) = ctx.logins.retry_after(v.ip) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, format!("too many attempts, wait {s} seconds")));
    }
    let real = std::fs::read_to_string(ctx.cfg.setup_token_path()).unwrap_or_default();
    if real.is_empty() || !bool::from(real.trim().as_bytes().ct_eq(b.token.trim().as_bytes())) {
        ctx.logins.failed(v.ip);
        return Err(ApiError(StatusCode::FORBIDDEN, "that setup token is not right. On the server, run: sudo cat /var/lib/hosty/setup-token".into()));
    }
    let email = check_email(&b.email)?;
    check_password(&b.password)?;
    let hash = auth::hash_password(&b.password)?;
    let t = ctx
        .db
        .write(move |c| {
            let n: i64 = c.query_row("SELECT count(*) FROM users", [], |r| r.get(0))?;
            ensure!(n == 0, "this server is already set up");
            let id = crypto::id();
            c.execute(
                "INSERT INTO users(id,email,password_hash,role,created_at) VALUES (?,?,?,'admin',?)",
                params![id, email, hash, now()],
            )?;
            c.execute("INSERT INTO projects(id,name,created_at) VALUES (?,'My project',?)", params![crypto::id(), now()])?;
            auth::create_session(c, &id)
        })
        .await?;
    _ = std::fs::remove_file(ctx.cfg.setup_token_path());
    Ok((set_cookie(&t, auth::SESSION_DAYS * 86400), Json(json!({"ok": true}))).into_response())
}

#[derive(Deserialize)]
struct Login {
    email: String,
    password: String,
    #[serde(default)]
    code: String,
}
/// fail2ban reads these lines. Proxied visitors get another wording: a
/// firewall ban cannot reach them and could hit Cloudflare instead.
fn log_refusal(v: &Visitor) {
    if v.direct {
        tracing::warn!("login failed from {}", v.ip);
    } else {
        tracing::warn!("login failed for proxied visitor {}", v.ip);
    }
}
async fn login(State(ctx): Cx, axum::Extension(v): axum::Extension<Visitor>, Json(b): Json<Login>) -> Result<Response, ApiError> {
    if let Some(s) = ctx.logins.retry_after(v.ip) {
        // Counted too, or somebody who hurries would never reach fail2ban's limit.
        log_refusal(&v);
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, format!("too many attempts, wait {s} seconds")));
    }
    if b.password.len() > 200 {
        return Err(ApiError(StatusCode::BAD_REQUEST, "that password is too long".into()));
    }
    let email = b.email.trim().to_owned();
    let found: Option<(String, String, Option<String>, i64)> = ctx
        .db
        .read(move |c| {
            Ok(c.query_row("SELECT id,password_hash,totp_secret,totp_last_step FROM users WHERE email=?", [email], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?)
        })
        .await?;
    // Always hash, so the time taken does not reveal whether an account exists.
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let hash = found.as_ref().map(|f| f.1.clone());
    let good = {
        let _slot = ctx.hashing.acquire().await.context("shutting down")?;
        tokio::task::spawn_blocking(move || {
            let dummy = DUMMY.get_or_init(|| auth::hash_password("unused").unwrap_or_default());
            auth::verify_password(&b.password, hash.as_ref().unwrap_or(dummy)) && hash.is_some()
        })
        .await
        .context("password check failed")?
    };
    let refuse = |msg: &str| {
        ctx.logins.failed(v.ip);
        log_refusal(&v);
        ApiError(StatusCode::UNAUTHORIZED, msg.into())
    };
    let Some((id, _, totp, last)) = found.filter(|_| good) else {
        return Err(refuse("wrong email or password"));
    };
    let mut step = last;
    if let Some(s) = totp {
        if b.code.is_empty() {
            return Ok(Json(json!({"code_needed": true})).into_response());
        }
        let secret = ctx.crypto.decrypt(&format!("totp:{id}"), &s)?;
        step = auth::verify_totp(&secret, &b.code, last).ok_or_else(|| refuse("that code is not right"))?;
    }
    ctx.logins.succeeded(v.ip);
    let t = ctx
        .db
        .write(move |c| {
            c.execute("UPDATE users SET totp_last_step=? WHERE id=?", params![step, id])?;
            auth::create_session(c, &id)
        })
        .await?;
    Ok((set_cookie(&t, auth::SESSION_DAYS * 86400), Json(json!({"ok": true}))).into_response())
}

async fn logout(State(ctx): Cx, headers: HeaderMap) -> Result<Response, ApiError> {
    if let Some(t) = cookie(&headers).map(crypto::sha256_hex) {
        ctx.db
            .write(move |c| {
                c.execute("DELETE FROM sessions WHERE token_hash=?", [t])?;
                Ok(())
            })
            .await?;
    }
    Ok((set_cookie("", 0), Json(json!({"ok": true}))).into_response())
}

pub async fn projects(ctx: &Ctx, u: &User) -> Result<Vec<Value>> {
    let mut all = ctx
        .db
        .read(|c| {
            db::rows(c, "SELECT id,name FROM projects ORDER BY created_at", [], |r| {
                Ok(json!({"id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?}))
            })
        })
        .await?;
    all.retain(|p| p["id"].as_str().is_some_and(|i| u.may_see(i)));
    Ok(all)
}
