//! The security log, blocked addresses, and where people are signed in.
use super::*;
use axum::{
    Extension,
    extract::{Path, Query},
    routing::delete,
};
use std::net::IpAddr;

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/security/log", get(log))
        .route("/api/security/summary", get(summary))
        .route("/api/shield/blocks", post(block))
        .route("/api/account/sessions", get(sessions).delete(end_others))
        .route("/api/account/sessions/{id}", delete(end))
}

#[derive(Deserialize)]
struct Asked {
    #[serde(default)]
    group: String,
    #[serde(default)]
    ip: String,
    before: Option<i64>,
}
async fn log(State(ctx): Cx, _: Admin, Query(q): Query<Asked>) -> Out {
    Ok(Json(watch::list(&ctx, watch::Filter { group: q.group, ip: q.ip.trim().into(), before: q.before.unwrap_or(i64::MAX) }).await?))
}
async fn summary(State(ctx): Cx, _: Admin) -> Out {
    Ok(Json(watch::summary(&ctx).await?))
}

#[derive(Deserialize)]
struct Block {
    ip: IpAddr,
}
/// Adds one address to the block list, for all sites and the panel.
async fn block(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<Block>) -> Out {
    let net = shield::key(b.ip);
    let entry = if net.is_ipv6() { format!("{net}/64") } else { net.to_string() };
    if net == shield::key(v.ip) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "this is your own address. You would lock yourself out".into()));
    }
    if b.ip.is_loopback() || crate::net::is_cloudflare(b.ip) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "many visitors share this address, so it cannot be blocked".into()));
    }
    let e = entry.clone();
    let lists = ctx
        .db
        .write(move |c| {
            let mut l: shield::Lists = match db::get_setting(c, "shield_lists")? {
                Some(s) => serde_json::from_str(&s).context("stored lists are damaged")?,
                None => Default::default(),
            };
            if !l.block.contains(&e) {
                l.block.push(e);
            }
            db::set_setting(c, "shield_lists", &serde_json::to_string(&l)?)?;
            Ok(l)
        })
        .await?;
    ctx.shield.set_lists(&lists);
    ctx.gate.set_lists(&lists);
    audit(&ctx, &u, &v, "blocked address", &entry).await?;
    ok()
}

// --- Sessions ---

/// The start of the stored hash names a session. It cannot be used to sign in.
const ID: usize = 16;
fn mine(headers: &HeaderMap) -> String {
    crypto::sha256_hex(cookie(headers).unwrap_or_default())
}
async fn sessions(State(ctx): Cx, Viewer(u): Viewer, headers: HeaderMap) -> Out {
    let current = mine(&headers);
    let v = ctx
        .db
        .read(move |c| {
            db::rows(c, "SELECT token_hash,created_at,last_seen,ip,agent FROM sessions WHERE user_id=? AND expires_at>? AND last_seen>? ORDER BY last_seen DESC", params![u.id, now(), now() - auth::IDLE_DAYS * 86400], |r| {
                let hash: String = r.get(0)?;
                Ok(json!({"id": hash[..ID], "current": hash == current, "created_at": r.get::<_, i64>(1)?, "last_seen": r.get::<_, i64>(2)?,
                    "ip": r.get::<_, String>(3)?, "agent": r.get::<_, String>(4)?}))
            })
        })
        .await?;
    Ok(Json(json!(v)))
}
async fn end(State(ctx): Cx, Viewer(u): Viewer, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    let user = u.id.clone();
    let n = ctx.db.write(move |c| Ok(c.execute("DELETE FROM sessions WHERE user_id=? AND substr(token_hash,1,16)=?", params![user, id])?)).await?;
    if n == 0 {
        return Err(not_found());
    }
    audit(&ctx, &u, &v, "ended a sign-in", "").await?;
    ok()
}
async fn end_others(State(ctx): Cx, Viewer(u): Viewer, Extension(v): Extension<Visitor>, headers: HeaderMap) -> Out {
    let (user, keep) = (u.id.clone(), mine(&headers));
    ctx.db.write(move |c| Ok(c.execute("DELETE FROM sessions WHERE user_id=? AND token_hash<>?", params![user, keep])?)).await?;
    audit(&ctx, &u, &v, "ended all other sign-ins", "").await?;
    ok()
}
