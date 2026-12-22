//! Ready-made apps, each built from an image, volumes and maybe a database.
use super::*;
use crate::{
    databases::{self, Database, New},
    deploy,
};
use axum::{Extension, extract::Path};
use std::{collections::BTreeMap, sync::LazyLock, time::Duration};

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new().route("/api/templates", get(list)).route("/api/templates/{id}", post(install))
}

#[derive(Deserialize, serde::Serialize)]
pub struct Template {
    id: String,
    pub name: String,
    text: String,
    website: String,
    pub image: String,
    port: u16,
    #[serde(default)]
    database: String,
    #[serde(default)]
    volumes: Vec<String>,
    /// {url}, {host}, {secret} and, with a database, {db.host}, {db.password} and {db.url}.
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    start_cmd: String,
    #[serde(default)]
    health_path: String,
    /// What to know after the start, such as the first login.
    #[serde(default)]
    note: String,
}
pub static ALL: LazyLock<Vec<Template>> = LazyLock::new(|| serde_json::from_str(include_str!("../../templates.json")).expect("templates.json is checked by a test"));

async fn list(_: Viewer) -> Out {
    Ok(Json(json!(*ALL)))
}

#[derive(Deserialize)]
struct Install {
    project_id: String,
    name: String,
}
async fn install(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, Path(id): Path<String>, Json(b): Json<Install>) -> Out {
    whole(&u)?;
    let t = ALL.iter().find(|t| t.id == id).ok_or_else(not_found)?;
    let name = settings::check_name(&b.name)?;
    let (c2, n) = (ctx.clone(), name.clone());
    let (app, database) = ctx
        .db
        .write(move |c| {
            let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)", [&b.project_id], |r| r.get(0))?;
            ensure!(exists, "that project no longer exists");
            let (base, id) = (apps::slugify(&n), crypto::id());
            let mut slug = base.clone();
            while c.query_row("SELECT EXISTS(SELECT 1 FROM apps WHERE slug=?1) OR EXISTS(SELECT 1 FROM databases WHERE slug=?1)", [&slug], |r| r.get::<_, bool>(0))? {
                slug = format!("{base}-{}", &crypto::id()[..4]);
            }
            let host = c2.cfg.default_host(&slug);
            c.execute(
                "INSERT INTO apps(id,project_id,name,slug,source_kind,image,port,start_cmd,health_path,health_timeout,webhook_secret,created_at) VALUES (?,?,?,?,'image',?,?,?,?,300,?,?)",
                params![id, b.project_id, n, slug, t.image, t.port, t.start_cmd, t.health_path, crypto::token(), now()],
            )?;
            c.execute("INSERT INTO domains(id,app_id,host,https,created_at) VALUES (?,?,?,0,?)", params![crypto::id(), id, host, now()])?;
            for path in &t.volumes {
                let vid = crypto::id();
                c.execute("INSERT INTO volumes VALUES (?,?,?,?,?)", params![vid, id, format!("hosty-{slug}-{vid}"), path, now()])?;
            }
            let db = if t.database.is_empty() {
                None
            } else {
                let new = New { project: b.project_id.clone(), name: format!("{n} database"), slug: format!("{slug}-db"), engine: t.database.clone(), version: String::new(), memory: None };
                Some(databases::insert(&c2, c, &new)?)
            };
            for (k, v) in &t.env {
                let v = fill(&c2, v, &host, db.as_ref())?;
                c.execute("INSERT INTO env_vars VALUES (?,?,?)", params![id, k, c2.crypto.encrypt(&format!("env:{id}:{k}"), &v)])?;
            }
            Ok((id, db.map(|d| d.id)))
        })
        .await?;
    deploy::refresh_routes(&ctx).await?;
    audit(&ctx, &u, &v, "created app from template", &name).await?;
    let a = app.clone();
    tokio::spawn(async move {
        if let Some(d) = database {
            databases::create(&ctx, d.clone());
            // Apps give up when their database is not there yet.
            for _ in 0..900 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                match databases::load(&ctx, &d).await {
                    Ok(d) if d.state == "creating" => {}
                    _ => break,
                }
            }
        }
        if let Err(e) = deploy::enqueue(&ctx, &a, "first deploy", None).await {
            tracing::error!("cannot deploy a new app: {e:#}");
        }
    });
    Ok(Json(json!({"id": app, "note": t.note})))
}
fn fill(ctx: &Ctx, text: &str, host: &str, db: Option<&Database>) -> Result<String> {
    let mut out = text.replace("{url}", &format!("http://{host}")).replace("{host}", host);
    while out.contains("{secret}") {
        out = out.replacen("{secret}", &crypto::token()[..32], 1);
    }
    if let Some(d) = db {
        out = out.replace("{db.host}", &d.slug).replace("{db.password}", &d.password(ctx)?).replace("{db.url}", &d.url(ctx, false)?);
    }
    ensure!(!out.contains("{db."), "this template needs a database");
    Ok(out)
}

#[cfg(test)]
mod check {
    use super::*;
    #[test]
    fn templates_are_valid() {
        let mut ids = std::collections::HashSet::new();
        for t in ALL.iter() {
            assert!(ids.insert(&t.id) && t.port > 0 && t.image.contains(':'), "{}", t.id);
            assert!(t.database.is_empty() || databases::engine(&t.database).is_ok(), "{}", t.id);
            assert!(!t.database.is_empty() || t.env.values().all(|v| !v.contains("{db.")), "{}", t.id);
            assert!(t.volumes.iter().all(|v| v.starts_with('/')) && t.website.starts_with("https://"), "{}", t.id);
        }
    }
}
