//! Apps made of several containers, described by a Compose file. Docker's own
//! compose command does the work; hosty checks the file, connects the service
//! that answers visitors to the proxy and keeps ports off the internet.
use crate::{
    Ctx,
    build::{self, Log},
    crypto,
    deploy::{self, App},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// A service with this label may open its ports to the internet.
const PUBLISH: &str = "hosty.publish";
const NAMES: [&str; 4] = ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"];

pub fn is(app: &App) -> bool {
    app.source_kind == "compose" || app.build_type == "compose"
}
/// Files next to the Compose file stay between deployments, because services
/// may keep data there.
pub fn dir(ctx: &Ctx, app: &str) -> PathBuf {
    ctx.cfg.data_dir.join("compose").join(app)
}
pub fn project(slug: &str) -> String {
    format!("hosty-{slug}")
}
fn docker(app: &App) -> Command {
    let mut c = Command::new("docker");
    c.args(["compose", "--progress=plain", "--project-name", &project(&app.slug)]);
    c
}

/// The quoting rules of Compose's .env files.
fn env_file(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .map(|(k, v)| {
            let v = v.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$").replace('\n', "\\n").replace('\r', "\\r");
            format!("{k}=\"{v}\"\n")
        })
        .collect()
}

/// Finds the service that answers visitors.
fn web(services: &serde_json::Map<String, Value>, wanted: &str) -> Result<String> {
    if !wanted.is_empty() {
        ensure!(services.contains_key(wanted), "there is no service named {wanted}. The file has: {}", services.keys().cloned().collect::<Vec<_>>().join(", "));
        return Ok(wanted.into());
    }
    let open = |s: &Value| s["ports"].as_array().is_some_and(|p| !p.is_empty());
    let common = ["web", "app", "frontend", "server", "nginx"];
    services
        .iter()
        .find(|(n, s)| common.contains(&n.as_str()) && open(s))
        .or_else(|| services.iter().find(|(_, s)| open(s)))
        .or_else(|| services.iter().find(|(n, _)| common.contains(&n.as_str())))
        .or_else(|| services.iter().next())
        .map(|(n, _)| n.clone())
        .context("the Compose file has no services")
}

/// Changes a normalised Compose file for hosty. Returns the web service, its
/// port if the file names one, and what the log should mention.
fn adapt(file: &mut Value, app: &App) -> Result<(String, Option<u16>, Vec<String>)> {
    let services = file["services"].as_object_mut().context("the Compose file has no services")?;
    let name = web(services, &app.service)?;
    let port = app.port.or_else(|| {
        let s = &services[&name];
        let number = |v: &Value| v.as_u64().or_else(|| v.as_str()?.split('/').next()?.parse().ok()).and_then(|p| p.try_into().ok());
        s["ports"][0]["target"].as_u64().and_then(|p| p.try_into().ok()).or_else(|| number(&s["expose"][0]))
    });
    let mut notes = vec![];
    for (n, s) in services.iter_mut() {
        let allowed = s["labels"][PUBLISH].as_str() == Some("true");
        if !allowed && let Some(p) = s.as_object_mut().and_then(|s| s.remove("ports")).filter(|p| p.as_array().is_some_and(|p| !p.is_empty())) {
            let list: Vec<_> = p.as_array().into_iter().flatten().map(|p| p["published"].as_str().map(Into::into).unwrap_or(p["target"].to_string())).collect();
            if *n != name {
                notes.push(format!("Port {} of {n} stays closed to the internet. Other services still reach it. To open it, give the service the label {PUBLISH}: \"true\".", list.join(", ")));
            }
        }
        if s["labels"].is_null() {
            s["labels"] = json!({});
        }
        s["labels"]["hosty.compose"] = json!(app.id);
        if s["logging"].is_null() {
            s["logging"] = json!({"driver": "local", "options": {"max-size": "10m", "max-file": "3"}});
        }
    }
    let s = &mut services[&name];
    ensure!(s["network_mode"].is_null(), "the service {name} sets network_mode, so hosty cannot reach it. Remove that line.");
    if s["restart"].is_null() {
        s["restart"] = json!("unless-stopped");
    }
    if s["networks"].is_null() {
        s["networks"] = json!({"default": null});
    }
    s["networks"]["hosty"] = json!({"aliases": [app.slug]});
    if file["networks"].is_null() {
        file["networks"] = json!({});
    }
    file["networks"]["hosty"] = json!({"name": deploy::network(&app.project_id), "external": true});
    Ok((name, port, notes))
}

/// Starts or updates all services. Returns the container that answers
/// visitors and the port the file names for it.
pub async fn up(ctx: &Ctx, app: &App, env: &BTreeMap<String, String>, log: &Log, cancel: &CancellationToken) -> Result<(String, Option<u16>)> {
    let dir = dir(ctx, &app.id);
    let from_git = app.source_kind == "git";
    let base = if from_git {
        build::inside(&dir.join("src"), &app.root_dir)?
    } else {
        tokio::fs::create_dir_all(dir.join("src")).await?;
        dir.join("src").canonicalize()?
    };
    let file = if from_git {
        let named = Some(app.dockerfile.as_str()).filter(|f| *f != "Dockerfile");
        let found = named.or_else(|| NAMES.into_iter().find(|n| base.join(n).is_file()));
        build::inside(&base, found.context("there is no Compose file in the repository")?)?
    } else {
        let f = base.join("compose.yaml");
        crypto::write_private(&f, app.compose.as_bytes())?;
        f
    };
    let vars = dir.join("env");
    crypto::write_private(&vars, env_file(env).as_bytes())?;
    let o = docker(app).arg("--env-file").arg(&vars).arg("--project-directory").arg(&base).arg("--file").arg(&file).args(["config", "--format", "json"]).output().await?;
    ensure!(o.status.success(), "the Compose file is not valid: {}", String::from_utf8_lossy(&o.stderr).trim());
    let mut config: Value = serde_json::from_slice(&o.stdout)?;
    let (name, port, notes) = adapt(&mut config, app)?;
    for n in notes {
        log.line(&n).await;
    }
    let ready = dir.join("hosty.json");
    crypto::write_private(&ready, config.to_string().as_bytes())?;
    ctx.docker.ensure_network(&deploy::network(&app.project_id)).await?;
    if app.cache_epoch != app.cache_built {
        log.step("Building without the cache").await;
        let mut c = docker(app);
        c.arg("--project-directory").arg(&base).arg("--file").arg(&ready).args(["build", "--no-cache"]);
        build::run(c, log, cancel).await.context("the build failed")?;
    }
    let mut c = docker(app);
    c.arg("--project-directory").arg(&base).arg("--file").arg(&ready).args(["up", "--detach", "--build", "--remove-orphans"]);
    if from_git {
        // Files from the repository may have changed inside running containers.
        c.arg("--force-recreate");
    } else {
        c.arg("--pull=always");
    }
    build::run(c, log, cancel).await.context("the services could not start")?;
    let o = docker(app).args(["ps", "--all", "--quiet", "--no-trunc", &name]).output().await?;
    let id = String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or_default().to_owned();
    ensure!(!id.is_empty(), "the service {name} did not start");
    log.line(&format!("Visitors reach the service {name}")).await;
    Ok((id, port))
}

async fn command(app: &App, args: &[&str]) -> Result<()> {
    let o = docker(app).args(args).output().await?;
    ensure!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}
pub async fn set_running(app: &App, run: bool) -> Result<()> {
    command(app, &[if run { "start" } else { "stop" }]).await
}
pub async fn restart(app: &App) -> Result<()> {
    command(app, &["restart"]).await
}
pub async fn down(ctx: &Ctx, app: &App, with_data: bool) -> Result<()> {
    let mut args = vec!["down", "--remove-orphans"];
    if with_data {
        args.push("--volumes");
    }
    command(app, &args).await?;
    remove_files(&dir(ctx, &app.id), with_data).await
}
/// Services can keep data in the folder, so it stays when the data should.
async fn remove_files(dir: &Path, with_data: bool) -> Result<()> {
    if with_data && dir.exists() {
        tokio::fs::remove_dir_all(dir).await?;
    }
    Ok(())
}
/// (service, running) of every container, for the page of the app.
pub async fn services(app: &App) -> Result<Vec<Value>> {
    let o = docker(app).args(["ps", "--all", "--format", "json"]).output().await?;
    Ok(String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| json!({"name": v["Service"], "state": v["State"], "image": v["Image"], "status": v["Status"], "id": v["ID"]}))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adapts_a_file() {
        let app = App { id: "a1".into(), slug: "shop".into(), project_id: "p1".into(), ..Default::default() };
        let file = json!({"services": {
            "db": {"image": "postgres", "ports": [{"target": 5432, "published": "5432"}], "networks": {"default": null}},
            "web": {"image": "x", "ports": [{"target": 3000, "published": "80"}], "networks": {"default": null}},
        }, "networks": {"default": {"name": "x_default"}}});
        let mut f = file.clone();
        let (name, port, notes) = adapt(&mut f, &app).unwrap();
        assert_eq!((name.as_str(), port, notes.len()), ("web", Some(3000), 1));
        assert!(f["services"]["db"]["ports"].is_null() && f["services"]["web"]["ports"].is_null());
        assert_eq!(f["services"]["web"]["networks"]["hosty"]["aliases"][0], "shop");
        assert!(f["services"]["db"]["networks"]["hosty"].is_null());
        assert_eq!(f["networks"]["hosty"]["name"], "hosty-p1");
        let mut f = file.clone();
        f["services"]["db"]["labels"] = json!({"hosty.publish": "true"});
        adapt(&mut f, &app).unwrap();
        assert!(f["services"]["db"]["ports"].is_array());
        assert!(adapt(&mut file.clone(), &App { service: "nope".into(), ..app }).is_err());
    }
    #[test]
    fn env_quoting() {
        let e = BTreeMap::from([("A".to_owned(), "a\"b$c\\d\ne'f #g".to_owned())]);
        assert_eq!(env_file(&e), "A=\"a\\\"b\\$c\\\\d\\ne'f #g\"\n");
    }
}
