//! People: invitations, roles and access to single projects.
use super::*;
use axum::{
    Extension,
    extract::Path,
    routing::{delete, patch},
};

const DAYS: i64 = 7;

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new()
        .route("/api/team", get(list))
        .route("/api/team/invites", post(invite))
        .route("/api/team/invites/{email}", delete(uninvite))
        .route("/api/team/{id}", patch(change).delete(remove))
        .route("/api/invite", post(look))
        .route("/api/invite/accept", post(accept))
}

async fn list(State(ctx): Cx, _: Admin) -> Out {
    let v = ctx
        .db
        .read(|c| {
            let users = db::rows(
                c,
                "SELECT id,email,role,totp_secret IS NOT NULL,created_at,all_projects,(SELECT json_group_array(project_id) FROM user_projects WHERE user_id=users.id),
                 (SELECT json_group_array(project_id) FROM project_owners WHERE user_id=users.id) FROM users ORDER BY created_at",
                [],
                |r| {
                    let projects: String = r.get(6)?;
                    let projects = (!r.get::<_, bool>(5)?).then(|| serde_json::from_str::<Value>(&projects).unwrap_or_default());
                    Ok(json!({"id": r.get::<_, String>(0)?, "email": r.get::<_, String>(1)?, "role": r.get::<_, String>(2)?, "totp": r.get::<_, bool>(3)?,
                        "created_at": r.get::<_, i64>(4)?, "projects": projects, "owns": serde_json::from_str::<Value>(&r.get::<_, String>(7)?).unwrap_or_default()}))
                },
            )?;
            let invites = db::rows(c, "SELECT email,role,expires_at FROM invites WHERE expires_at>? ORDER BY expires_at", [now()], |r| {
                Ok(json!({"email": r.get::<_, String>(0)?, "role": r.get::<_, String>(1)?, "expires_at": r.get::<_, i64>(2)?}))
            })?;
            Ok(json!({"users": users, "invites": invites}))
        })
        .await?;
    Ok(Json(v))
}

/// `projects` is a list of ids, or null for all projects.
#[derive(Deserialize)]
struct Access {
    role: String,
    projects: Option<Vec<String>>,
    /// Projects they may delete, with what is in them.
    #[serde(default)]
    owns: Vec<String>,
}
impl Access {
    fn check(&self) -> Result<()> {
        ensure!(["admin", "deployer", "viewer"].contains(&self.role.as_str()), "choose a role");
        ensure!(self.role != "admin" || self.projects.is_none(), "admins always have access to all projects");
        ensure!(self.projects.as_ref().is_none_or(|p| !p.is_empty()), "choose at least one project");
        ensure!(self.owns.is_empty() || self.role == "deployer", "only deployers can own projects; admins may delete all of them");
        ensure!(self.owns.iter().all(|o| self.projects.as_ref().is_none_or(|p| p.contains(o))), "an owner needs access to the project");
        Ok(())
    }
}
fn set_projects(c: &rusqlite::Connection, user: &str, projects: Option<&[String]>, owns: &[String]) -> Result<()> {
    c.execute("UPDATE users SET all_projects=? WHERE id=?", params![projects.is_none(), user])?;
    c.execute("DELETE FROM user_projects WHERE user_id=?", [user])?;
    for p in projects.unwrap_or_default() {
        // A project deleted in the meantime gives access to nothing.
        c.execute("INSERT OR IGNORE INTO user_projects SELECT ?,id FROM projects WHERE id=?", [user, p])?;
    }
    c.execute("DELETE FROM project_owners WHERE user_id=?", [user])?;
    for p in owns {
        c.execute("INSERT OR IGNORE INTO project_owners SELECT id,? FROM projects WHERE id=?", [user, p])?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Invite {
    email: String,
    #[serde(flatten)]
    access: Access,
}
async fn invite(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Json(b): Json<Invite>) -> Out {
    let email = check_email(&b.email)?;
    b.access.check()?;
    let token = crypto::token();
    let (e, hash) = (email.clone(), crypto::sha256_hex(&token));
    ctx.db
        .write(move |c| {
            let there: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE email=?)", [&e], |r| r.get(0))?;
            ensure!(!there, "{e} already has an account");
            c.execute("DELETE FROM invites WHERE email=? COLLATE NOCASE OR expires_at<?", params![e, now()])?;
            let projects = b.access.projects.map(|p| json!(p).to_string()).unwrap_or_default();
            c.execute("INSERT INTO invites(token_hash,email,role,projects,expires_at,owns) VALUES (?,?,?,?,?,?)", params![hash, e, b.access.role, projects, now() + DAYS * 86400, json!(b.access.owns).to_string()])?;
            Ok(())
        })
        .await?;
    audit(&ctx, &u, &v, "invited", &email).await?;
    // Only shown now: the server keeps a hash. The part after # never reaches a log.
    Ok(Json(json!({"path": format!("/invite#{token}")})))
}
async fn uninvite(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(email): Path<String>) -> Out {
    let e = email.clone();
    ctx.db.write(move |c| Ok(c.execute("DELETE FROM invites WHERE email=?", [e])?)).await?;
    audit(&ctx, &u, &v, "withdrew the invitation of", &email).await?;
    ok()
}

fn keep_an_admin(c: &rusqlite::Connection) -> Result<()> {
    let n: i64 = c.query_row("SELECT count(*) FROM users WHERE role='admin'", [], |r| r.get(0))?;
    ensure!(n > 0, "the server needs at least one admin");
    Ok(())
}
async fn change(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<Access>) -> Out {
    b.check()?;
    let email: String = ctx
        .db
        .write(move |c| {
            let email = c.query_row("SELECT email FROM users WHERE id=?", [&id], |r| r.get(0)).optional()?.context("this account no longer exists")?;
            c.execute("UPDATE users SET role=? WHERE id=?", params![b.role, id])?;
            set_projects(c, &id, b.projects.as_deref(), &b.owns)?;
            keep_an_admin(c)?;
            Ok(email)
        })
        .await?;
    audit(&ctx, &u, &v, "changed access of", &email).await?;
    ok()
}
async fn remove(State(ctx): Cx, Admin(u): Admin, Extension(v): Extension<Visitor>, Path(id): Path<String>) -> Out {
    let email: String = ctx
        .db
        .write(move |c| {
            let email = c.query_row("SELECT email FROM users WHERE id=?", [&id], |r| r.get(0)).optional()?.context("this account no longer exists")?;
            c.execute("DELETE FROM users WHERE id=?", [id])?;
            keep_an_admin(c)?;
            Ok(email)
        })
        .await?;
    audit(&ctx, &u, &v, "removed", &email).await?;
    ok()
}

#[derive(Deserialize)]
struct Token {
    token: String,
}
type Found = (String, String, String, String);
fn find(c: &rusqlite::Connection, token: &str) -> Result<Option<Found>> {
    Ok(c.query_row("SELECT email,role,projects,owns FROM invites WHERE token_hash=? AND expires_at>?", params![crypto::sha256_hex(token), now()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?)
}
const GONE: &str = "this invitation has expired or was already used. Ask for a new one.";
fn unknown(ctx: &Ctx, v: &Visitor, from: &auth::Place) -> ApiError {
    ctx.watch.count(&watch::INVITE_FAILED, from, "", "unknown or expired invitation");
    log_refusal(v);
    ApiError(StatusCode::NOT_FOUND, GONE.into())
}
async fn look(State(ctx): Cx, Extension(v): Extension<Visitor>, headers: HeaderMap, Json(b): Json<Token>) -> Out {
    let from = place(&v, &headers);
    may_try(&ctx, &v, &from, "")?;
    match ctx.db.read(move |c| find(c, &b.token)).await? {
        Some((email, role, ..)) => {
            ctx.logins.undo(v.ip);
            Ok(Json(json!({"email": email, "role": role})))
        }
        None => Err(unknown(&ctx, &v, &from)),
    }
}
#[derive(Deserialize)]
struct Accept {
    token: String,
    password: String,
}
async fn accept(State(ctx): Cx, Extension(v): Extension<Visitor>, headers: HeaderMap, Json(b): Json<Accept>) -> Result<Response, ApiError> {
    check_password(&b.password)?;
    let from = place(&v, &headers);
    may_try(&ctx, &v, &from, "")?;
    let t = b.token.clone();
    if ctx.db.read(move |c| find(c, &t)).await?.is_none() {
        return Err(unknown(&ctx, &v, &from));
    }
    ctx.logins.undo(v.ip);
    let hash = hashed(&ctx, b.password).await?;
    let p = from.clone();
    let (session, email) = ctx
        .db
        .write(move |c| {
            let (email, role, projects, owns) = find(c, &b.token)?.context(GONE)?;
            c.execute("DELETE FROM invites WHERE email=?", [&email])?;
            let id = crypto::id();
            c.execute("INSERT INTO users(id,email,password_hash,role,created_at) VALUES (?,?,?,?,?)", params![id, &email, hash, role, now()])?;
            let projects: Option<Vec<String>> = if projects.is_empty() { None } else { Some(serde_json::from_str(&projects)?) };
            set_projects(c, &id, projects.as_deref(), &serde_json::from_str::<Vec<String>>(&owns)?)?;
            Ok((auth::create_session(c, &id, &p)?, email))
        })
        .await?;
    watch::note(&ctx.db, &watch::INVITE, &from, &email, "accepted an invitation").await?;
    Ok((set_cookie(&session, auth::SESSION_DAYS * 86400), Json(json!({"ok": true}))).into_response())
}
