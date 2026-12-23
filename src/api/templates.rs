//! Templates: apps that are ready to install, each built from an image, volumes and maybe a database.
use super::*;
use crate::{
    databases::{self, Database, New},
    deploy, git,
};
use axum::{Extension, extract::Path};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new().route("/api/templates", get(list)).route("/api/templates/{id}", get(info).post(install)).route("/api/templates/{id}/images/{n}", get(image))
}

#[derive(Deserialize, serde::Serialize)]
pub struct Template {
    id: String,
    pub name: String,
    text: String,
    about: String,
    website: String,
    /// Where it is developed on GitHub.
    repo: String,
    /// Addresses of screenshots. The panel gets them through hosty.
    images: Vec<String>,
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
    /// Memory and disk in MB for a quiet installation, with its database. Measured.
    memory_mb: u64,
    disk_mb: u64,
    /// What to know after the start, such as the first login.
    #[serde(default)]
    note: String,
}
pub static ALL: LazyLock<Vec<Template>> = LazyLock::new(|| serde_json::from_str(include_str!("../../templates.json")).expect("templates.json is checked by a test"));

/// Room that has to stay free on the disk, in MB. Upgrades need it too.
const SPARE_DISK: u64 = 1000;

/// Whether a template suits a server, and why not. Sizes in MB; memory and disk
/// are (free, all). It only informs: an app may use less than expected.
fn fit(t: &Template, memory: Option<(u64, u64)>, disk: Option<(u64, u64)>) -> (&'static str, String) {
    if let Some((_, all)) = memory
        && t.memory_mb > all * 3 / 4
    {
        return ("no", format!("It needs about {} MB of memory, and this server has {all} MB in all.", t.memory_mb));
    }
    if let Some((free, _)) = disk
        && t.disk_mb + SPARE_DISK > free
    {
        return ("no", format!("It needs about {} MB of disk, and {free} MB are free. Some room has to stay free for upgrades and builds.", t.disk_mb));
    }
    if let Some((free, _)) = memory
        && t.memory_mb > free
    {
        return ("tight", format!("It needs about {} MB of memory, and {free} MB are free. The server may become slow.", t.memory_mb));
    }
    if memory.is_none() || disk.is_none() {
        return ("unknown", String::new());
    }
    ("yes", String::new())
}

async fn list(State(ctx): Cx, _: Viewer) -> Out {
    let s = crate::monitor::server(&ctx.cfg.data_dir);
    let free = |x: Option<(u64, u64)>| x.map(|(used, all)| (all.saturating_sub(used) >> 20, all >> 20));
    let (memory, disk) = (free(s.memory), free(s.disk));
    let all = ALL.iter().map(|t| {
        let mut v = json!(t);
        let (fits, why) = fit(t, memory, disk);
        v["fits"] = json!(fits);
        v["why"] = json!(why);
        v["images"] = json!(t.images.len());
        v
    });
    Ok(Json(all.collect()))
}

/// What GitHub said last, and when.
static NEWS: LazyLock<Mutex<HashMap<&str, (Instant, Value)>>> = LazyLock::new(Mutex::default);

/// The newest release. GitHub answers only 60 questions an hour, so it is asked
/// when somebody wants to know, and seldom.
async fn info(State(ctx): Cx, _: Viewer, Path(id): Path<String>) -> Out {
    let t = ALL.iter().find(|t| t.id == id).ok_or_else(not_found)?;
    let known = NEWS.lock().unwrap_or_else(|e| e.into_inner()).get(t.id.as_str()).cloned();
    if let Some((at, v)) = known
        && at.elapsed() < Duration::from_secs(if v["at"].is_null() { 300 } else { 6 * 3600 })
    {
        return Ok(Json(v));
    }
    let ask = async |path: String| git::github(&ctx, reqwest::Method::GET, &path, "", None).await;
    let v = match ask(format!("/repos/{}/releases/latest", t.repo)).await.map(|r| json!({"version": r["tag_name"], "at": r["published_at"]})) {
        Ok(v) => v,
        // Not everybody makes releases there.
        Err(_) => match ask(format!("/repos/{}", t.repo)).await {
            Ok(r) => json!({"version": null, "at": r["pushed_at"]}),
            Err(e) => {
                tracing::info!("cannot ask GitHub about {}: {e:#}", t.name);
                json!({"version": null, "at": null})
            }
        },
    };
    NEWS.lock().unwrap_or_else(|e| e.into_inner()).insert(&t.id, (Instant::now(), v.clone()));
    Ok(Json(v))
}

const MAX_IMAGE: usize = 4 << 20;
/// A screenshot from the project's own site. It comes through hosty, so the
/// panel needs nothing from elsewhere and nobody there learns who looks at it.
async fn image(State(ctx): Cx, _: Viewer, Path((id, n)): Path<(String, usize)>) -> Result<Response, ApiError> {
    let url = ALL.iter().find(|t| t.id == id).and_then(|t| t.images.get(n)).ok_or_else(not_found)?;
    let mut r = ctx.web.get(url).send().await.and_then(reqwest::Response::error_for_status).context("this picture is not available")?;
    let given = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    // Never something that could run in the panel.
    let kind = ["image/png", "image/jpeg", "image/webp"].into_iter().find(|k| given.starts_with(k)).context("this is not a picture")?;
    let mut all = vec![];
    while let Some(part) = r.chunk().await.context("this picture is not available")? {
        if all.len() + part.len() > MAX_IMAGE {
            return Err(ApiError(StatusCode::BAD_GATEWAY, "this picture is too large".into()));
        }
        all.extend_from_slice(&part);
    }
    Ok(([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, max-age=604800")], all).into_response())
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
            let project = settings::project_for(c, &b.project_id)?;
            let (base, id) = (apps::slugify(&n), crypto::id());
            let mut slug = base.clone();
            while c.query_row("SELECT EXISTS(SELECT 1 FROM apps WHERE slug=?1) OR EXISTS(SELECT 1 FROM databases WHERE slug=?1)", [&slug], |r| r.get::<_, bool>(0))? {
                slug = format!("{base}-{}", &crypto::id()[..4]);
            }
            let host = c2.cfg.default_host(&slug);
            c.execute(
                "INSERT INTO apps(id,project_id,name,slug,source_kind,image,port,start_cmd,health_path,health_timeout,webhook_secret,created_at) VALUES (?,?,?,?,'image',?,?,?,?,600,?,?)",
                params![id, project, n, slug, t.image, t.port, t.start_cmd, t.health_path, crypto::token(), now()],
            )?;
            c.execute("INSERT INTO domains(id,app_id,host,https,created_at) VALUES (?,?,?,0,?)", params![crypto::id(), id, host, now()])?;
            for path in &t.volumes {
                let vid = crypto::id();
                c.execute("INSERT INTO volumes VALUES (?,?,?,?,?)", params![vid, id, format!("hosty-{slug}-{vid}"), path, now()])?;
            }
            let db = if t.database.is_empty() {
                None
            } else {
                let new = New { project: project.clone(), name: format!("{n} database"), slug: format!("{slug}-db"), engine: t.database.clone(), version: String::new(), memory: None };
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
    fn says_what_fits() {
        let t = Template { memory_mb: 600, disk_mb: 2000, ..serde_json::from_value(json!(ALL[0])).unwrap() };
        let is = |memory, disk| fit(&t, memory, disk).0;
        assert_eq!(is(Some((1500, 2000)), Some((9000, 20000))), "yes");
        assert_eq!(is(Some((500, 2000)), Some((9000, 20000))), "tight");
        assert_eq!(is(Some((600, 700)), Some((9000, 20000))), "no", "the system needs memory too");
        assert_eq!(is(Some((1500, 2000)), Some((2500, 20000))), "no");
        assert_eq!(is(None, None), "unknown");
    }
    #[test]
    fn templates_are_valid() {
        let mut ids = std::collections::HashSet::new();
        for t in ALL.iter() {
            assert!(t.memory_mb > 0 && t.disk_mb > 0, "{}", t.id);
            assert!(ids.insert(&t.id) && t.port > 0 && t.image.contains(':'), "{}", t.id);
            assert!(t.database.is_empty() || databases::engine(&t.database).is_ok(), "{}", t.id);
            assert!(!t.database.is_empty() || t.env.values().all(|v| !v.contains("{db.")), "{}", t.id);
            assert!(t.volumes.iter().all(|v| v.starts_with('/')) && t.website.starts_with("https://"), "{}", t.id);
            assert!(t.repo.split('/').count() == 2 && !t.about.is_empty() && t.images.iter().all(|i| i.starts_with("https://")), "{}", t.id);
        }
    }
}
