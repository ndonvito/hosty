//! End-to-end tests of the API, the deploy pipeline and the proxy. Docker is
//! replaced by a fake whose "containers" are small local web servers.
use super::*;
use crate::{
    config::Config,
    deploy,
    docker::{Engine, Managed, Owner, RunSpec, Running, Status, Terminal, Volume},
    proxy::{self, Entry},
};
use anyhow::bail;
use async_trait::async_trait;
use axum::extract::{Path, Query};
use futures_util::stream::{self, BoxStream, StreamExt};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::net::TcpListener;

struct Container {
    spec: RunSpec,
    port: u16,
    running: bool,
    task: Option<tokio::task::JoinHandle<()>>,
}
#[derive(Default)]
struct Fake {
    containers: Mutex<HashMap<String, Container>>,
    next: AtomicUsize,
    broken: AtomicBool,
    history: Mutex<Vec<String>>,
    /// With their sizes.
    volumes: Mutex<Vec<(Volume, i64)>>,
    written: Mutex<Vec<(Owner, i64)>>,
    /// Containers of this app or database cannot be removed.
    stuck: Mutex<String>,
}
impl Fake {
    fn note(&self, s: String) {
        self.history.lock().unwrap().push(s);
    }
    fn running(&self) -> Vec<RunSpec> {
        self.containers.lock().unwrap().values().filter(|c| c.running).map(|c| c.spec.clone()).collect()
    }
}
/// Answers every request with the image name, and echoes some headers.
async fn web(l: TcpListener, image: String) {
    let app = Router::new().fallback(move |u: Uri, h: HeaderMap| async move {
        let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("-").to_owned();
        assert!(!h.contains_key("cf-connecting-ip"), "a forged header reached the app");
        let text = format!("{image}|{}|{}|{}", get("x-forwarded-for"), get("x-forwarded-proto"), get("host"));
        let kind = if ["/page", "/account", "/set-"].iter().any(|p| u.path().starts_with(p)) { "text/html" } else { "text/plain" };
        let cookie = u.path().starts_with("/set-").then_some([("set-cookie", "a=b")]);
        ([("content-type", kind)], cookie.map(axum::response::AppendHeaders), text)
    });
    _ = axum::serve(l, app).await;
}
#[async_trait]
impl Engine for Fake {
    async fn ping(&self) -> Result<String> {
        Ok("fake".into())
    }
    async fn ensure_network(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn ensure_volume(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn remove_volume(&self, n: &str) -> Result<()> {
        self.volumes.lock().unwrap().retain(|v| v.0.name != n);
        self.note(format!("remove volume {n}"));
        Ok(())
    }
    async fn run(&self, s: &RunSpec) -> Result<String> {
        let id = format!("c{}", self.next.fetch_add(1, SeqCst));
        self.note(format!("run {id}"));
        let l = TcpListener::bind("127.0.0.1:0").await?;
        let port = l.local_addr()?.port();
        let ok = !self.broken.load(SeqCst);
        let c = Container {
            spec: s.clone(),
            port,
            running: ok,
            task: ok.then(|| tokio::spawn(web(l, s.env.join(",")))),
        };
        self.containers.lock().unwrap().insert(id.clone(), c);
        Ok(id)
    }
    async fn inspect(&self, id: &str) -> Result<Option<Status>> {
        Ok(self.containers.lock().unwrap().get(id).map(|c| Status {
            running: c.running,
            ip: Some("127.0.0.1".parse().unwrap()),
            pid: Some(c.port.into()),
            exit_code: 1,
            ..Default::default()
        }))
    }
    async fn start(&self, id: &str) -> Result<()> {
        self.note(format!("start {id}"));
        self.containers.lock().unwrap().get_mut(id).context("no container")?.running = true;
        Ok(())
    }
    async fn stop(&self, id: &str) -> Result<()> {
        self.note(format!("stop {id}"));
        if let Some(c) = self.containers.lock().unwrap().get_mut(id) {
            c.running = false;
        }
        Ok(())
    }
    async fn remove(&self, id: &str) -> Result<()> {
        let stuck = self.stuck.lock().unwrap().clone();
        if !stuck.is_empty() && self.containers.lock().unwrap().get(id).is_some_and(|c| c.spec.app == stuck || c.spec.database == stuck) {
            bail!("Docker does not answer");
        }
        self.note(format!("remove {id}"));
        if let Some(t) = self.containers.lock().unwrap().remove(id).and_then(|c| c.task) {
            t.abort();
        }
        Ok(())
    }
    async fn list(&self) -> Result<Vec<Managed>> {
        let c = self.containers.lock().unwrap();
        Ok(c.iter().filter(|(_, c)| c.spec.database.is_empty()).map(|(id, c)| Managed { id: id.clone(), app: c.spec.app.clone(), name: c.spec.name.clone(), running: c.running }).collect())
    }
    async fn databases(&self) -> Result<Vec<Managed>> {
        let c = self.containers.lock().unwrap();
        Ok(c.iter().filter(|(_, c)| !c.spec.database.is_empty()).map(|(id, c)| Managed { id: id.clone(), app: c.spec.database.clone(), name: c.spec.name.clone(), running: c.running }).collect())
    }
    async fn keeps_containers(&self) -> bool {
        true
    }
    async fn running(&self) -> Result<Vec<Running>> {
        let c = self.containers.lock().unwrap();
        let owner = |s: &RunSpec| if s.database.is_empty() { Owner::App(s.app.clone()) } else { Owner::Database(s.database.clone()) };
        Ok(c.iter().filter(|(_, c)| c.running).map(|(id, c)| Running { id: id.clone(), name: c.spec.name.clone(), owner: owner(&c.spec) }).collect())
    }
    async fn volumes(&self) -> Result<Vec<Volume>> {
        Ok(self.volumes.lock().unwrap().iter().map(|v| v.0.clone()).collect())
    }
    async fn volume_size(&self, v: &Volume) -> Result<i64> {
        Ok(self.volumes.lock().unwrap().iter().find(|x| x.0.name == v.name).map_or(0, |x| x.1))
    }
    async fn written(&self) -> Result<Vec<(Owner, i64)>> {
        Ok(self.written.lock().unwrap().clone())
    }
    async fn pause(&self, id: &str) -> Result<()> {
        self.note(format!("pause {id}"));
        Ok(())
    }
    async fn unpause(&self, id: &str) -> Result<()> {
        self.note(format!("unpause {id}"));
        Ok(())
    }
    async fn exec(&self, _: &str, command: &str, _: Duration) -> Result<(i64, String)> {
        Ok((0, format!("ran {command}")))
    }
    async fn terminal(&self, _: &str) -> Result<Terminal> {
        bail!("no terminal here")
    }
    async fn resize(&self, _: &str, _: u16, _: u16) -> Result<()> {
        Ok(())
    }
    async fn clean(&self) -> Result<i64> {
        Ok(0)
    }
    async fn exposed_ports(&self, _: &str) -> Result<Vec<u16>> {
        Ok(vec![80])
    }
    async fn pull(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn tag(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    async fn remove_image(&self, i: &str) -> Result<()> {
        self.note(format!("remove image {i}"));
        Ok(())
    }
    /// The pid is the port. Apps ignore PORT, so this also tests detection.
    async fn listening(&self, pid: i64) -> Vec<(u16, bool)> {
        vec![(pid as u16, true)]
    }
    fn logs(&self, _: &str, _: u32, _: bool) -> BoxStream<'static, String> {
        stream::iter(["Error: DATABASE_URL is not set".to_string()]).boxed()
    }
    fn events(&self) -> BoxStream<'static, ()> {
        stream::pending().boxed()
    }
}

struct Server {
    ctx: Arc<Ctx>,
    docker: Arc<Fake>,
    http: std::net::SocketAddr,
    cookie: Mutex<String>,
    web: reqwest::Client,
    _dir: tempfile::TempDir,
}
impl Server {
    async fn bare() -> Self {
        Self::with("http://127.0.0.1:1").await
    }
    /// `api` stands in for GitHub and Cloudflare.
    async fn with(api: &str) -> Self {
        _ = crate::tls_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let any = "127.0.0.1:0".parse().unwrap();
        let cfg = Config {
            data_dir: dir.path().join("data"),
            key_file: dir.path().join("key"),
            http: any,
            https: any,
            panel: any,
            public_ip: "10.1.2.3".into(),
            acme_directory: "http://127.0.0.1:1/".into(),
            acme_ca: None,
            cloudflare_api: api.into(),
            github_api: api.into(),
            releases: "http://127.0.0.1:1".into(),
        };
        let docker = Arc::new(Fake::default());
        let ctx = Ctx::new(cfg, docker.clone()).unwrap();
        _ = ctx.router.set(router(ctx.clone()));
        ensure_setup_token(&ctx).await.unwrap();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = l.local_addr().unwrap();
        tokio::spawn(proxy::serve(ctx.clone(), Entry::Http, l));
        tokio::spawn(deploy::worker(ctx.clone()));
        Self {
            ctx,
            docker,
            http,
            cookie: Mutex::default(),
            web: reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap(),
            _dir: dir,
        }
    }
    async fn new() -> Self {
        Self::bare().await.ready().await
    }
    async fn ready(self) -> Self {
        let s = self;
        let token = std::fs::read_to_string(s.ctx.cfg.setup_token_path()).unwrap();
        let (st, _) = s.call("POST", "/api/setup", json!({"token": token, "email": "me@example.com", "password": "correct horse"})).await;
        assert_eq!(st, 200);
        s
    }
    async fn raw(&self, req: axum::http::Request<Body>) -> Response {
        use tower::ServiceExt;
        let mut req = req;
        req.extensions_mut().insert(Visitor { ip: "192.0.2.1".parse().unwrap(), direct: true });
        self.ctx.router.get().unwrap().clone().oneshot(req).await.unwrap()
    }
    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let req = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("x-hosty", "1")
            .header("cookie", self.cookie.lock().unwrap().clone())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let r = self.raw(req).await;
        if let Some(c) = r.headers().get("set-cookie") {
            *self.cookie.lock().unwrap() = c.to_str().unwrap().split(';').next().unwrap().into();
        }
        let st = r.status().as_u16();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (st, serde_json::from_slice(&b).unwrap_or_default())
    }
    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (s, v) = self.call(method, path, body).await;
        assert_eq!(s, 200, "{method} {path}: {v}");
        v
    }
    async fn app(&self, env: Value) -> (String, String) {
        let o = self.ok("GET", "/api/overview", json!({})).await;
        let v = self
            .ok("POST", "/api/apps", json!({"project_id": o["projects"][0]["id"], "name": "My Site!", "image": "nginx:1", "env": env}))
            .await;
        (v["id"].as_str().unwrap().into(), v["deployment"].as_str().unwrap().into())
    }
    async fn wait(&self, deployment: &str) -> Value {
        for _ in 0..300 {
            let d = self.ok("GET", &format!("/api/deployments/{deployment}"), json!({})).await;
            if !matches!(d["status"].as_str().unwrap(), "queued" | "running") {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("deployment did not finish");
    }
    async fn visit(&self, host: &str, path: &str) -> (u16, String) {
        let r = self.web.get(format!("http://{}{path}", self.http)).header("host", host).header("x-forwarded-for", "6.6.6.6").header("cf-connecting-ip", "6.6.6.6").send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }
}
const HOST: &str = "my-site.10-1-2-3.sslip.io";

#[tokio::test]
async fn setup_login_and_access_rules() {
    let s = Server::bare().await;
    let state = s.ok("GET", "/api/state", json!({})).await;
    assert_eq!((&state["setup_needed"], &state["version"]), (&json!(true), &json!(null)));
    let bad = json!({"token": "nope", "email": "a@b.co", "password": "correct horse"});
    assert_eq!(s.call("POST", "/api/setup", bad).await.0, 403);
    assert_eq!(s.call("GET", "/api/overview", json!({})).await.0, 401);
    let token = std::fs::read_to_string(s.ctx.cfg.setup_token_path()).unwrap();
    let good = json!({"token": token, "email": "me@example.com", "password": "correct horse"});
    s.ok("POST", "/api/setup", good.clone()).await;
    assert!(!s.ctx.cfg.setup_token_path().exists());
    assert_eq!(s.call("POST", "/api/setup", good).await.0, 403);
    s.ok("GET", "/api/overview", json!({})).await;
    s.ok("POST", "/api/logout", json!({})).await;
    assert_eq!(s.call("GET", "/api/overview", json!({})).await.0, 401);
    s.ok("POST", "/api/login", json!({"email": "ME@example.com", "password": "correct horse"})).await;
    s.ok("GET", "/api/overview", json!({})).await;

    // Changes need our header, which other websites cannot send.
    let forged = axum::http::Request::post("/api/projects")
        .header("cookie", s.cookie.lock().unwrap().clone())
        .header("content-type", "application/json")
        .body(Body::from(r#"{"name":"x"}"#))
        .unwrap();
    assert_eq!(s.raw(forged).await.status(), 403);

    // A viewer may look, but not change anything or read variables.
    s.ctx.db.write(|c| Ok(c.execute("UPDATE users SET role='viewer'", [])?)).await.unwrap();
    s.ok("GET", "/api/overview", json!({})).await;
    for (m, p) in [("POST", "/api/apps"), ("GET", "/api/apps/x/env"), ("PUT", "/api/shield"), ("PUT", "/api/server"), ("DELETE", "/api/apps/x"), ("GET", "/api/services"), ("POST", "/api/services/server"), ("POST", "/api/apps/x/actions/deploy")] {
        assert_eq!(s.call(m, p, json!({"project_id":"","name":"","panel_domain":""})).await.0, 403, "{m} {p}");
    }
    // Guessing is slowed down.
    for _ in 0..6 {
        s.call("POST", "/api/login", json!({"email": "me@example.com", "password": "wrong"})).await;
    }
    assert_eq!(s.call("POST", "/api/login", json!({"email": "me@example.com", "password": "correct horse"})).await.0, 429);
}

#[tokio::test]
async fn deploys_routes_and_rolls_back() {
    let s = Server::new().await;
    let (app, d1) = s.app(json!({"V": "one"})).await;
    let d = s.wait(&d1).await;
    assert_eq!(d["status"], "live", "{d}");
    let (st, body) = s.visit(HOST, "/x?y=1").await;
    assert_eq!(st, 200);
    // The visitor cannot choose their own forwarded address.
    assert!(body.contains("V=one") && body.contains("|127.0.0.1|http|") && body.ends_with(HOST), "{body}");
    assert_eq!(s.visit("other.example.com", "/").await.0, 404);

    // New settings reuse the image.
    s.ok("PUT", &format!("/api/apps/{app}/env"), json!({"V": "two"})).await;
    let v = s.ok("POST", &format!("/api/apps/{app}/actions/apply"), json!({})).await;
    assert_eq!(s.wait(v["deployment"].as_str().unwrap()).await["status"], "live");
    assert!(s.visit(HOST, "/").await.1.contains("V=two"));
    assert_eq!(s.ok("GET", &format!("/api/deployments/{d1}"), json!({})).await["status"], "superseded");

    // A rollback brings back the variables of that time.
    let v = s.ok("POST", &format!("/api/deployments/{d1}/rollback"), json!({})).await;
    assert_eq!(s.wait(v["deployment"].as_str().unwrap()).await["status"], "live");
    assert!(s.visit(HOST, "/").await.1.contains("V=one"));

    s.ok("POST", &format!("/api/apps/{app}/actions/stop"), json!({})).await;
    assert_eq!(s.visit(HOST, "/").await.0, 503);
}

#[tokio::test]
async fn restarts_and_new_domains_need_no_deployment() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({"V": "one"})).await;
    s.wait(&d).await;
    let count = async || s.ok("GET", &format!("/api/apps/{app}"), json!({})).await["deployments"].as_array().unwrap().len();
    s.docker.history.lock().unwrap().clear();

    // A domain only changes where the proxy sends visitors.
    let added = s.ok("POST", &format!("/api/apps/{app}/domains"), json!({"host": "new.example.com"})).await;
    let path = format!("/api/apps/{app}/domains/{}", added["id"].as_str().unwrap());
    s.ok("PATCH", &path, json!({"https": false})).await;
    assert!(s.visit("new.example.com", "/").await.1.contains("V=one"));
    s.ok("DELETE", &path, json!({})).await;
    assert_eq!(s.visit("new.example.com", "/").await.0, 404);
    assert!(s.docker.history.lock().unwrap().is_empty(), "the container must not be touched");

    // The same container again. Changed variables wait for "apply".
    s.ok("PUT", &format!("/api/apps/{app}/env"), json!({"V": "two"})).await;
    s.ok("POST", &format!("/api/apps/{app}/actions/restart"), json!({})).await;
    let h = s.docker.history.lock().unwrap().clone();
    assert!(h.len() == 2 && h[0].starts_with("stop ") && h[1] == h[0].replace("stop", "start"), "{h:?}");
    assert!(s.visit(HOST, "/").await.1.contains("V=one"));
    assert_eq!(count().await, 1);

    s.ok("POST", &format!("/api/apps/{app}/actions/stop"), json!({})).await;
    assert_eq!(s.call("POST", &format!("/api/apps/{app}/actions/restart"), json!({})).await.0, 400);
    s.ok("POST", &format!("/api/apps/{app}/actions/start"), json!({})).await;

    // The live version stays in the list after many failed ones.
    let id = app.clone();
    s.ctx.db.write(move |c| {
        for i in 0..35 {
            c.execute("INSERT INTO deployments(id,app_id,status,reason,created_at) VALUES (?,?,'failed','push',?)", rusqlite::params![format!("f{i}"), id, crate::db::now() + 1])?;
        }
        Ok(())
    }).await.unwrap();
    let list = s.ok("GET", &format!("/api/apps/{app}"), json!({})).await["deployments"].as_array().unwrap().clone();
    assert!(list.len() == 31 && list[30]["status"] == "live", "{}", list.len());

    // Clearing the cache is a normal deployment, and is asked for until a build succeeds.
    let v = s.ok("POST", &format!("/api/apps/{app}/actions/rebuild"), json!({})).await;
    assert_eq!(s.wait(v["deployment"].as_str().unwrap()).await["status"], "live");
    let id = app.clone();
    let (epoch, built): (i64, i64) = s.ctx.db.read(move |c| Ok(c.query_row("SELECT cache_epoch,cache_built FROM apps WHERE id=?", [id], |r| Ok((r.get(0)?, r.get(1)?)))?)).await.unwrap();
    assert_eq!((epoch, built), (1, 0), "an image is not built here");
}

#[tokio::test]
async fn a_broken_version_leaves_the_old_one_serving() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({"V": "good"})).await;
    s.wait(&d).await;
    s.docker.broken.store(true, SeqCst);
    let v = s.ok("POST", &format!("/api/apps/{app}/actions/deploy"), json!({})).await;
    let d = s.wait(v["deployment"].as_str().unwrap()).await;
    assert_eq!(d["status"], "failed");
    assert!(d["error"].as_str().unwrap().contains("exited while starting"), "{d}");
    assert!(!d["hint"].as_str().unwrap().is_empty());
    assert!(s.visit(HOST, "/").await.1.contains("V=good"));
    assert_eq!(s.docker.running().len(), 1);

    // With a volume the old version stops first, and comes back on failure.
    s.docker.broken.store(false, SeqCst);
    s.ok("POST", &format!("/api/apps/{app}/volumes"), json!({"mount_path": "/data/"})).await;
    let v = s.ok("POST", &format!("/api/apps/{app}/actions/apply"), json!({})).await;
    assert_eq!(s.wait(v["deployment"].as_str().unwrap()).await["status"], "live");
    assert_eq!(s.docker.running()[0].volumes[0].1, "/data");
    s.docker.broken.store(true, SeqCst);
    s.docker.history.lock().unwrap().clear();
    let v = s.ok("POST", &format!("/api/apps/{app}/actions/apply"), json!({})).await;
    assert_eq!(s.wait(v["deployment"].as_str().unwrap()).await["status"], "failed");
    let h = s.docker.history.lock().unwrap().clone();
    let verbs: Vec<_> = h.iter().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(verbs, ["stop", "run", "remove", "start"], "{h:?}");
    assert_eq!(s.visit(HOST, "/").await.0, 200);
}

#[tokio::test]
async fn no_request_fails_during_a_redeploy() {
    let s = Arc::new(Server::new().await);
    s.ctx.shield.set_lists(&crate::shield::Lists { allow: vec!["127.0.0.1".into()], ..Default::default() });
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let stop = Arc::new(AtomicBool::new(false));
    let load: Vec<_> = (0..8)
        .map(|_| {
            let (s, stop) = (s.clone(), stop.clone());
            tokio::spawn(async move {
                let (mut good, mut bad) = (0, 0);
                while !stop.load(SeqCst) {
                    if s.visit(HOST, "/").await.0 == 200 { good += 1 } else { bad += 1 }
                }
                (good, bad)
            })
        })
        .collect();
    for _ in 0..2 {
        let v = s.ok("POST", &format!("/api/apps/{app}/actions/deploy"), json!({})).await;
        assert_eq!(s.wait(v["deployment"].as_str().unwrap()).await["status"], "live");
    }
    stop.store(true, SeqCst);
    let (mut good, mut bad) = (0, 0);
    for l in load {
        let r = l.await.unwrap();
        good += r.0;
        bad += r.1;
    }
    assert!(good > 100 && bad == 0, "{good} good, {bad} bad");
}

#[tokio::test]
async fn deleting_keeps_data_unless_asked() {
    let s = Server::new().await;
    for delete_data in [false, true] {
        let (app, d) = s.app(json!({})).await;
        s.wait(&d).await;
        s.ok("POST", &format!("/api/apps/{app}/volumes"), json!({"mount_path": "/data"})).await;
        s.docker.history.lock().unwrap().clear();
        s.ok("DELETE", &format!("/api/apps/{app}?delete_data={delete_data}"), json!({})).await;
        let removed = s.docker.history.lock().unwrap().iter().any(|h| h.starts_with("remove volume"));
        assert_eq!(removed, delete_data);
        assert!(s.docker.running().is_empty());
    }
    // Closing the page does not stop it halfway.
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let gone = async { while !s.docker.running().is_empty() { tokio::time::sleep(Duration::from_millis(10)).await } };
    assert!(futures_util::FutureExt::now_or_never(s.call("DELETE", &format!("/api/apps/{app}"), json!({}))).is_none());
    tokio::time::timeout(Duration::from_secs(5), gone).await.expect("the app is deleted");
}

#[tokio::test]
async fn recovery_cleans_up_and_restarts() {
    let s = Server::new().await;
    let (_, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let live = s.docker.list().await.unwrap()[0].id.clone();
    s.docker.stop(&live).await.unwrap();
    let orphan = s.docker.run(&RunSpec { app: "gone".into(), ..Default::default() }).await.unwrap();
    deploy::recover(&s.ctx).await.unwrap();
    assert!(s.docker.inspect(&orphan).await.unwrap().is_none());
    assert_eq!(s.visit(HOST, "/").await.0, 200);
}

#[tokio::test]
async fn webhooks_deploy_only_the_chosen_branch() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let a = app.clone();
    s.ctx
        .db
        .write(move |c| Ok(c.execute("UPDATE apps SET source_kind='git',repo_url='http://127.0.0.1:1/me/site.git',branch='main' WHERE id=?", [a])?))
        .await
        .unwrap();
    let secret = s.ok("GET", &format!("/api/apps/{app}/webhook"), json!({})).await["secret"].as_str().unwrap().to_owned();
    let push = async |token: &str, branch: &str| {
        let r = s
            .web
            .post(format!("http://{}/api/hooks/app/{app}", s.http))
            .header("host", "10.1.2.3")
            .header("x-gitlab-token", token)
            .body(json!({"ref": format!("refs/heads/{branch}")}).to_string())
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap()["deployed"].as_i64())
    };
    assert_eq!(push("wrong", "main").await.0, 403);
    assert_eq!(push("", "main").await.0, 403);
    assert_eq!(push(&secret, "dev").await, (200, Some(0)));
    assert_eq!(push(&secret, "main").await, (200, Some(1)));
    // Only webhooks are reachable on the bare address.
    assert_eq!(s.visit("10.1.2.3", "/api/state").await.0, 404);
}

#[tokio::test]
async fn input_is_checked() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let p = format!("/api/apps/{app}");
    for b in [json!({"port": 0}), json!({"port": 70000}), json!({"shield": "x"}), json!({"health_path": "x"}), json!({"image": "--rm"}), json!({"name": " "})] {
        assert_eq!(s.call("PATCH", &p, b.clone()).await.0, 400, "{b}");
    }
    s.ok("PATCH", &p, json!({"port": 8080, "mem_limit_mb": 256})).await;
    s.ok("PATCH", &p, json!({"port": null})).await;
    assert_eq!(s.ok("GET", &p, json!({})).await["app"]["mem_limit_mb"], 256);
    for m in ["data", "/", "/proc/x", "/a:b", "/a/../etc"] {
        assert_eq!(s.call("POST", &format!("{p}/volumes"), json!({"mount_path": m})).await.0, 400, "{m}");
    }
    assert_eq!(s.call("PUT", &format!("{p}/env"), json!({"BAD NAME": "x"})).await.0, 400);
    assert_eq!(s.call("POST", &format!("{p}/domains"), json!({"host": "not a domain"})).await.0, 400);
    s.ok("POST", &format!("{p}/domains"), json!({"host": "https://Shop.Example.com/"})).await;
    assert_eq!(s.call("POST", &format!("{p}/domains"), json!({"host": "shop.example.com"})).await.0, 400);
    assert_eq!(s.call("PUT", "/api/server", json!({"panel_domain": "shop.example.com"})).await.0, 400);
    // Secrets are encrypted in the database.
    s.ok("PUT", &format!("{p}/env"), json!({"KEY": "very-secret"})).await;
    let raw: String = s.ctx.db.read(|c| Ok(c.query_row("SELECT value FROM env_vars", [], |r| r.get(0))?)).await.unwrap();
    assert!(!raw.contains("very-secret"));
}

/// Every route is either listed here or refuses people without access.
const OPEN: &[&str] = &["/api/state", "/api/setup", "/api/login", "/api/logout", "/api/invite", "/api/invite/accept", "/api/hooks/github", "/api/hooks/app/{id}", "/api/health"];
/// Answers for anybody signed in, but only about their own account or projects.
const FILTERED: &[&str] = &["/api/overview", "/api/analytics", "/api/engines", "/api/templates", "/api/templates/{id}/images/{n}", "/api/git", "/api/account/password", "/api/account/totp", "/api/account/tokens", "/api/account/tokens/{id}", "/api/account/sessions", "/api/account/sessions/{id}"];
fn all_routes() -> Vec<&'static str> {
    [include_str!("mod.rs"), include_str!("apps.rs"), include_str!("data.rs"), include_str!("security.rs"), include_str!("server.rs"), include_str!("settings.rs"), include_str!("team.rs"), include_str!("templates.rs"), include_str!("terminal.rs")]
        .iter()
        .flat_map(|f| f.split(".route(\"").skip(1).filter_map(|r| r.split('"').next()))
        .collect()
}

#[tokio::test]
async fn limited_people_reach_only_their_projects() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({"SECRET": "x"})).await;
    s.wait(&d).await;
    let hidden = s.ok("GET", "/api/overview", json!({})).await["projects"][0]["id"].clone();
    let mine = s.ok("POST", "/api/projects", json!({"name": "Shared"})).await["id"].clone();
    let database = s.ok("POST", "/api/databases", json!({"project_id": hidden, "name": "db", "engine": "postgres"})).await["id"].as_str().unwrap().to_owned();
    s.ok("POST", &format!("/api/apps/{app}/volumes"), json!({"mount_path": "/data"})).await;
    let info = s.ok("GET", &format!("/api/apps/{app}"), json!({})).await;
    let volume = info["volumes"][0]["docker_name"].as_str().unwrap().to_owned();
    let (vid, domain) = (info["volumes"][0]["id"].as_str().unwrap().to_owned(), info["domains"][0]["id"].as_str().unwrap().to_owned());
    let owner = s.cookie.lock().unwrap().clone();

    for role in ["viewer", "deployer"] {
        *s.cookie.lock().unwrap() = owner.clone();
        let email = format!("{role}@example.com");
        let link = s.ok("POST", "/api/team/invites", json!({"email": email, "role": role, "projects": [mine]})).await;
        let token = link["path"].as_str().unwrap().split('#').nth(1).unwrap().to_owned();
        s.cookie.lock().unwrap().clear();
        assert_eq!(s.ok("POST", "/api/invite", json!({"token": token})).await["email"], email);
        s.ok("POST", "/api/invite/accept", json!({"token": token, "password": "battery staple"})).await;
        assert_eq!(s.call("POST", "/api/invite/accept", json!({"token": token, "password": "battery staple"})).await.0, 404, "an invitation works once");

        let o = s.ok("GET", "/api/overview", json!({})).await;
        assert_eq!((o["projects"].as_array().unwrap().len(), &o["projects"][0]["id"]), (1, &mine));
        assert!(o["apps"].as_array().unwrap().is_empty() && o["databases"].as_array().unwrap().is_empty());
        assert_eq!(s.ok("GET", "/api/analytics", json!({})).await["total"]["requests"], 0);

        // One body that fits every request, so that only access rules refuse it.
        let body = json!({
            "project_id": hidden, "name": "X", "names": [], "image": "nginx:1", "engine": "postgres", "kind": "volume", "target": volume, "schedule": "0 3 * * *", "keep": 3,
            "command": "id", "host": "x.example.com", "mount_path": "/x", "database": database, "email": "z@example.com", "role": "viewer", "projects": null, "events": ["down"],
            "token": "x", "panel_domain": "x.example.com", "origin": "https://x.example.com", "url": "https://x.example.com/a/b", "password": "correct horse", "to": "x", "secret": "x",
            "endpoint": "https://x.example.com", "region": "auto", "bucket": "x", "key": "x", "current": "correct horse", "new": "correct horse", "allow": [], "block": [], "ip": "1.2.3.4",
        });
        let mut tried = 0;
        for route in all_routes().into_iter().filter(|r| !OPEN.contains(r) && !FILTERED.contains(r)) {
            let path = route
                .replace("{did}", &domain)
                .replace("{vid}", &vid)
                .replace("{cid}", "x")
                .replace("{action}", if route.contains("databases") { "stop" } else { "deploy" })
                .replace("{ip}", "1.2.3.4")
                .replace("{email}", "z@example.com");
            let id = if route.contains("databases") { &database } else if route.contains("deployments") { &d } else if route.contains("projects") { hidden.as_str().unwrap() } else { &app };
            let mut path = path.replace("{id}", id);
            if route == "/api/backups" {
                path += &format!("?kind=volume&target={volume}");
            }
            if route.contains("callback") {
                path += "?code=x&state=x";
            }
            for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
                let (st, v) = s.call(method, &path, if path.ends_with("/env") { json!({"A": "b"}) } else { body.clone() }).await;
                assert!(matches!(st, 403..=405) || path.ends_with("terminal") && st == 400, "{role}: {method} {path} answered {st}: {v}");
                tried += 1;
            }
        }
        assert!(tried > 250, "{tried}");
    }
    *s.cookie.lock().unwrap() = owner;
    s.ok("GET", &format!("/api/databases/{database}"), json!({})).await;
    s.ok("GET", &format!("/api/apps/{app}"), json!({})).await;

    // The last admin cannot lock everybody out, and access ends at once.
    let team = s.ok("GET", "/api/team", json!({})).await;
    let id = |e: &str| team["users"].as_array().unwrap().iter().find(|u| u["email"] == e).unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(s.call("PATCH", &format!("/api/team/{}", id("me@example.com")), json!({"role": "viewer"})).await.0, 400);
    assert_eq!(s.call("DELETE", &format!("/api/team/{}", id("me@example.com")), json!({})).await.0, 400);
    let removed = id("viewer@example.com");
    s.ok("DELETE", &format!("/api/team/{removed}"), json!({})).await;
    s.ok("POST", "/api/logout", json!({})).await;
    assert_eq!(s.call("POST", "/api/login", json!({"email": "viewer@example.com", "password": "battery staple"})).await.0, 401);
}

#[tokio::test]
async fn databases_start_connect_and_keep_their_data() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let p = s.ok("GET", "/api/overview", json!({})).await["projects"][0]["id"].clone();
    assert_eq!(s.call("POST", "/api/databases", json!({"project_id": p, "name": "x", "engine": "oracle"})).await.0, 400);
    let id = s.ok("POST", "/api/databases", json!({"project_id": p, "name": "My Site!", "engine": "postgres"})).await["id"].as_str().unwrap().to_owned();
    let path = format!("/api/databases/{id}");
    let ready = async || {
        for _ in 0..200 {
            let v = s.ok("GET", &path, json!({})).await;
            if v["database"]["state"] == "ready" && v["up"] == true {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the database did not start")
    };
    let v = ready().await;
    // The app already uses the name my-site on the same network.
    let slug = v["database"]["slug"].as_str().unwrap().to_owned();
    assert!(slug.starts_with("my-site-") && v.to_string().find("password").is_none());
    let c = s.ok("GET", &format!("{path}/connection"), json!({})).await;
    assert_eq!(c["url"], format!("postgres://app:{}@{slug}:5432/app", c["password"].as_str().unwrap()));
    s.ok("POST", &format!("/api/apps/{app}/link"), json!({"database": id, "name": "DATABASE_URL"})).await;
    assert_eq!(s.ok("GET", &format!("/api/apps/{app}/env"), json!({})).await["DATABASE_URL"], c["url"]);

    // Changing the memory replaces the container but not the volume.
    let volume = v["database"]["docker_volume"].clone();
    s.ok("PATCH", &path, json!({"mem_limit_mb": 512})).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(ready().await["database"]["docker_volume"], volume);
    let run: Vec<_> = s.docker.running().into_iter().filter(|r| !r.database.is_empty()).collect();
    assert_eq!((run.len(), run[0].memory_mb, run[0].publish), (1, Some(512), None));
    assert_eq!(s.call("PATCH", &path, json!({"public_port": 80})).await.0, 400);

    // A container that vanished comes back at the next start.
    let c = s.docker.databases().await.unwrap()[0].id.clone();
    s.docker.remove(&c).await.unwrap();
    crate::databases::recover(&s.ctx).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    ready().await;
    s.docker.history.lock().unwrap().clear();
    s.ok("DELETE", &path, json!({})).await;
    assert!(!s.docker.history.lock().unwrap().iter().any(|h| h.starts_with("remove volume")));
    assert!(s.docker.databases().await.unwrap().is_empty());
}

#[tokio::test]
async fn pull_requests_get_previews() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({"V": "one"})).await;
    s.wait(&d).await;
    let a = app.clone();
    s.ctx.db.write(move |c| Ok(c.execute("UPDATE apps SET source_kind='git',repo_url='http://127.0.0.1:1/me/site.git',branch='main' WHERE id=?", [a])?)).await.unwrap();
    let secret = s.ok("GET", &format!("/api/apps/{app}/webhook"), json!({})).await["secret"].as_str().unwrap().to_owned();
    let hook = async |action: &str, number: i64, fork: bool, base: &str| {
        let head = json!({"ref": "feature", "repo": {"id": if fork { 2 } else { 1 }, "full_name": if fork { "evil/site" } else { "me/site" }}});
        let b = json!({"action": action, "number": number, "repository": {"id": 1, "full_name": "me/site"}, "pull_request": {"title": "t", "base": {"ref": base}, "head": head}});
        let r = s.web.post(format!("http://{}/api/hooks/app/{app}", s.http)).header("host", "10.1.2.3").header("x-gitlab-token", &secret).body(b.to_string()).send().await.unwrap();
        assert_eq!(r.status(), 200);
    };
    let list = async || s.ok("GET", &format!("/api/apps/{app}"), json!({})).await["previews"].clone();
    hook("opened", 1, false, "main").await;
    assert_eq!(list().await, json!([]), "previews are off at first");
    s.ok("PATCH", &format!("/api/apps/{app}"), json!({"previews": true})).await;
    hook("opened", 1, true, "main").await;
    hook("opened", 1, false, "dev").await;
    assert_eq!(list().await, json!([]), "forks and other branches get none");
    hook("opened", 1, false, "main").await;
    hook("synchronize", 1, false, "main").await;
    let l = list().await;
    assert_eq!(l.as_array().unwrap().len(), 1);
    let id = l[0]["id"].as_str().unwrap();
    let p = s.ok("GET", &format!("/api/apps/{id}"), json!({})).await;
    assert_eq!((&p["app"]["branch"], &p["app"]["auto_deploy"], &p["domains"][0]["host"]), (&json!("feature"), &json!(false), &json!("my-site-pr-1.10-1-2-3.sslip.io")));
    assert_eq!(s.ok("GET", &format!("/api/apps/{id}/env"), json!({})).await["V"], "one");
    for n in 2..9 {
        hook("opened", n, false, "main").await;
    }
    assert_eq!(list().await.as_array().unwrap().len(), 5);
    hook("closed", 1, false, "main").await;
    assert_eq!(s.call("GET", &format!("/api/apps/{id}"), json!({})).await.0, 404);
    s.ok("PATCH", &format!("/api/apps/{app}"), json!({"previews": false})).await;
    assert_eq!(list().await, json!([]));
}

#[tokio::test]
async fn only_admins_shape_compose_apps() {
    let s = Server::new().await;
    let p = s.ok("GET", "/api/overview", json!({})).await["projects"][0]["id"].clone();
    let file = "services:\n  web:\n    image: nginx\n    volumes: ['/:/host']\n";
    let new = json!({"project_id": p, "name": "Stack", "compose": file});
    let (app, _) = s.app(json!({})).await;
    let stack = s.ok("POST", "/api/apps", new.clone()).await["id"].as_str().unwrap().to_owned();
    let job = json!({"schedule": "0 4 * * *", "command": "rm -r /host", "enabled": true});
    let crons = format!("/api/apps/{stack}/crons");
    s.ok("POST", &crons, job.clone()).await;
    let one = format!("{crons}/{}", s.ok("GET", &crons, json!({})).await[0]["id"].as_str().unwrap());
    s.ctx.db.write(|c| Ok(c.execute("UPDATE users SET role='deployer'", [])?)).await.unwrap();
    assert_eq!(s.call("POST", "/api/apps", new).await.0, 403);
    assert_eq!(s.call("POST", "/api/apps", json!({"project_id": p, "name": "G", "repo_url": "https://x.com/a/b", "branch": "main", "build_type": "compose"})).await.0, 403);
    for (id, body) in [(&stack, json!({"name": "other"})), (&stack, json!({"compose": file})), (&app, json!({"build_type": "compose"}))] {
        assert_eq!(s.call("PATCH", &format!("/api/apps/{id}"), body).await.0, 403);
    }
    // Commands would run inside containers that may see the server's files.
    for (method, path) in [("POST", &crons), ("PATCH", &one), ("POST", &one)] {
        assert_eq!(s.call(method, path, job.clone()).await.0, 403);
    }
    // A variable could end up in a folder that is mounted.
    assert_eq!(s.call("PUT", &format!("/api/apps/{stack}/env"), json!({"A": "/"})).await.0, 403);
}

#[tokio::test]
async fn visits_are_counted_and_jobs_run() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    s.ctx.stats.load(&s.ctx).await.unwrap();
    for _ in 0..3 {
        s.visit(HOST, "/shop?token=private").await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    s.ctx.stats.flush(&s.ctx).await.unwrap();
    s.visit(HOST, "/shop").await;
    s.ctx.stats.flush(&s.ctx).await.unwrap();
    let r = s.ok("GET", &format!("/api/apps/{app}/analytics?days=1"), json!({})).await;
    // reqwest sends no browser name, so these are robots.
    assert_eq!((&r["total"]["requests"], &r["total"]["bots"], &r["total"]["views"], &r["total"]["s2"]), (&json!(4), &json!(4), &json!(0), &json!(4)));
    assert!(r["total"]["bytes"].as_i64().unwrap() > 50 && r["timeline"].as_array().unwrap().len() == 24 && r["latency"]["p95"].is_number());
    assert_eq!(r["deploys"].as_array().unwrap().len(), 1);

    let p = format!("/api/apps/{app}/crons");
    assert_eq!(s.call("POST", &p, json!({"schedule": "61 * * * *", "command": "x"})).await.0, 400);
    s.ok("POST", &p, json!({"schedule": "*/5 * * * *", "command": "echo hi"})).await;
    let id = s.ok("GET", &p, json!({})).await[0]["id"].as_str().unwrap().to_owned();
    s.ok("POST", &format!("{p}/{id}"), json!({})).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let c = s.ok("GET", &p, json!({})).await[0].clone();
    assert_eq!((&c["last_code"], &c["last_output"], &c["running"]), (&json!(0), &json!("ran echo hi"), &json!(false)));
    let (other, _) = s.app(json!({})).await;
    assert_eq!(s.call("DELETE", &format!("/api/apps/{other}/crons/{id}"), json!({})).await.0, 404);
}

/// GitHub's API for one repository of an account that was renamed from
/// "old" to "new". The App can reach repository 7, and nothing else.
async fn renamed_github() -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let b = base.clone();
    let app = Router::new().fallback(move |req: axum::extract::Request| {
        let b = b.clone();
        async move {
            let path = req.uri().path().to_lowercase();
            let who = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
            let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let repo = json!({"id": 7, "full_name": "new/site"});
            let answer = |s: u16, v: Value| (StatusCode::from_u16(s).unwrap(), Json(v)).into_response();
            match (path.as_str(), who.as_str()) {
                ("/app", "Bearer jwt") => answer(200, json!({"slug": "hosty-x", "owner": {"login": "new"}})),
                ("/app/installations", "Bearer jwt") => answer(200, json!([{"id": 1}, {"id": 2}])),
                // The first installation has no access to the repository.
                ("/app/installations/1/access_tokens" | "/app/installations/2/access_tokens", "Bearer jwt") => {
                    let ok = body.is_null() || body["repository_ids"] == json!([7]) && path.contains("/2/");
                    if ok { answer(201, json!({"token": "secret"})) } else { answer(422, json!({"message": "no access"})) }
                }
                ("/repos/old/site", "Bearer secret" | "") => (StatusCode::MOVED_PERMANENTLY, [("location", format!("{b}/repositories/7"))]).into_response(),
                ("/repos/new/site" | "/repositories/7", "Bearer secret" | "") => answer(200, repo),
                ("/repos/evil/site", _) => (StatusCode::MOVED_PERMANENTLY, [("location", "http://127.0.0.1:1/steal")]).into_response(),
                _ => answer(404, json!({"message": "Not Found"})),
            }
        }
    });
    tokio::spawn(async move { axum::serve(l, app).await });
    base
}

#[tokio::test]
async fn apps_follow_a_renamed_github_account() {
    let s = Server::with(&renamed_github().await).await.ready().await;
    // Builds wait, so nothing is downloaded.
    let _slot = s.ctx.build_slot.acquire().await.unwrap();
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let github = crate::git::GithubApp { app_id: 1, slug: "hosty-x".into(), pem: String::new(), webhook_secret: "s3cret".into() };
    let data = s.ctx.crypto.encrypt("git:g1", &serde_json::to_string(&github).unwrap());
    let a = app.clone();
    s.ctx
        .db
        .write(move |c| {
            c.execute("INSERT INTO git_sources VALUES ('g1','github_app','old','github.com',?,0)", [data])?;
            Ok(c.execute("UPDATE apps SET source_kind='git',repo_url='https://github.com/Old/site.git',source_id='g1',branch='main',previews=1 WHERE id=?", [a])?)
        })
        .await
        .unwrap();
    let hook = async |event: &str, mut b: Value| {
        use hmac::Mac;
        b["ref"] = json!("refs/heads/main");
        let b = b.to_string();
        let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(b"s3cret").unwrap();
        m.update(b.as_bytes());
        let sig = format!("sha256={}", crypto::hex(&m.finalize().into_bytes()));
        let r = s.web.post(format!("http://{}/api/hooks/github", s.http)).header("host", "10.1.2.3").header("x-github-event", event).header("x-hub-signature-256", sig).body(b).send().await.unwrap();
        assert_eq!(r.status(), 200);
        r.json::<Value>().await.unwrap()["deployed"].as_i64()
    };
    let push = async |id: i64, name: &str| hook("push", json!({"repository": {"id": id, "full_name": name}})).await;
    let now = async || {
        let a = app.clone();
        s.ctx.db.read(move |c| Ok(c.query_row("SELECT repo_url,repo_id FROM apps WHERE id=?", [a], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))?)).await.unwrap()
    };
    // The app was made before hosty knew the number, and the account already has its new name.
    assert_eq!(push(8, "new/other").await, Some(0));
    assert_eq!(now().await, ("https://github.com/new/site.git".into(), Some(7)), "it was looked up");
    assert_eq!(push(7, "new/site").await, Some(1));
    // Renamed again: the number is enough, without asking GitHub.
    assert_eq!(push(7, "newer/shop").await, Some(1));
    assert_eq!(now().await.0, "https://github.com/newer/shop.git");
    // Somebody else took the old name.
    assert_eq!(push(99, "old/site").await, Some(0));
    // Pull requests are found in the same way, and the preview gets the new address.
    let part = json!({"ref": "feature", "repo": {"id": 7, "full_name": "new/site"}});
    hook("pull_request", json!({"action": "opened", "number": 3, "repository": {"id": 7, "full_name": "new/site"}, "pull_request": {"title": "t", "base": {"ref": "main"}, "head": part}})).await;
    let p = s.ok("GET", &format!("/api/apps/{app}"), json!({})).await["previews"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(s.ok("GET", &format!("/api/apps/{p}"), json!({})).await["app"]["repo_url"], "https://github.com/new/site.git");
    // The connection shows the new name too.
    crate::git::follow_owners(&s.ctx).await.unwrap();
    assert_eq!(s.ok("GET", "/api/git", json!({})).await[0]["name"], "new");
    // A deployment asks for the credentials by number, whatever name is stored.
    let url = |n: &str| crate::git::check_url(&format!("https://github.com/{n}")).unwrap();
    for (n, id) in [("old/site", None), ("old/site", Some(7)), ("gone/gone", Some(7)), ("new/site.git", Some(5))] {
        let p = crate::git::locate(&s.ctx, Some("g1"), &url(n), id).await.unwrap();
        assert!(p.id == Some(7) && p.url.path().starts_with("/new/site") && p.login.is_some(), "{n}");
    }
    assert!(crate::git::locate(&s.ctx, Some("g1"), &url("gone/gone"), None).await.is_err());
    // Without a connection a rename is followed as well, but never to another server.
    assert_eq!(crate::git::locate(&s.ctx, None, &url("old/site"), None).await.unwrap().url.path(), "/new/site.git");
    assert_eq!(crate::git::locate(&s.ctx, None, &url("evil/site"), None).await.unwrap().url.path(), "/evil/site");
    // Another repository starts without a number.
    s.ok("PATCH", &format!("/api/apps/{app}"), json!({"repo_url": "https://github.com/new/second"})).await;
    assert_eq!(now().await.1, None);
}

#[tokio::test]
async fn browsers_see_the_end_of_a_log() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    // Followed from the start until it ends by itself.
    let r = axum::http::Request::get(format!("/api/deployments/{d}/log")).header("cookie", s.cookie.lock().unwrap().clone()).body(Body::empty()).unwrap();
    let b = axum::body::to_bytes(s.raw(r).await.into_body(), 1 << 20).await.unwrap();
    assert!(String::from_utf8_lossy(&b).contains("==> Live"), "{b:?}");
    s.wait(&d).await;
    for path in [format!("/api/deployments/{d}/log"), format!("/api/apps/{app}/logs")] {
        let r = axum::http::Request::get(&path).header("cookie", s.cookie.lock().unwrap().clone()).body(Body::empty()).unwrap();
        let b = axum::body::to_bytes(s.raw(r).await.into_body(), 1 << 20).await.unwrap();
        assert!(String::from_utf8_lossy(&b).ends_with("event: end\ndata: end\n\n"), "{path}: {b:?}");
    }
}

#[tokio::test]
async fn channels_hear_only_about_their_projects() {
    let s = Server::new().await;
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let got: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let g = got.clone();
    tokio::spawn(async move {
        let app = Router::new().route("/{who}", post(async move |axum::extract::Path(w): axum::extract::Path<String>, Json(v): Json<Value>| g.lock().unwrap().push((w, v))));
        axum::serve(l, app).await
    });
    let first = s.ok("GET", "/api/overview", json!({})).await["projects"][0]["id"].clone();
    let second = s.ok("POST", "/api/projects", json!({"name": "Shop"})).await["id"].clone();
    let add = async |who: &str, events: Value, projects: Value| {
        s.call("POST", "/api/channels", json!({"kind": "webhook", "name": who, "events": events, "projects": projects, "url": format!("{base}/{who}")})).await.0
    };
    let events = json!(["deploy_started", "deployed", "deploy_failed", "server", "news"]);
    assert_eq!(add("all", events.clone(), Value::Null).await, 200);
    assert_eq!(add("first", events.clone(), json!([first])).await, 200);
    assert_eq!(add("second", events.clone(), json!([second])).await, 200);
    assert_eq!(add("both", events.clone(), json!([first, second])).await, 200);
    assert_eq!(add("none", events.clone(), json!([])).await, 400);
    assert_eq!(add("gone", events.clone(), json!(["nope"])).await, 400);
    assert_eq!(add("server", json!(["news"]), json!([first])).await, 400);
    got.lock().unwrap().clear();
    let heard = async || {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let mut v: Vec<_> = got.lock().unwrap().drain(..).map(|(w, v)| format!("{w} {}", v["event"].as_str().unwrap())).collect();
        v.sort();
        v
    };
    let (_, d) = s.app(json!({})).await;
    s.wait(&d).await;
    assert_eq!(heard().await, ["all deploy_started", "all deployed", "both deploy_started", "both deployed", "first deploy_started", "first deployed"]);
    use crate::notify::{About, Event, Level};
    crate::notify::send(&s.ctx, Event::Server, Level::Bad, About::Server, "Disk", "");
    // Something that is gone does not end up with the wrong people.
    crate::notify::send(&s.ctx, Event::DeployFailed, Level::Bad, About::App("gone".into()), "Gone", "");
    assert_eq!(heard().await, ["all deploy_failed", "all server"]);
    let list = s.ok("GET", "/api/channels", json!({})).await;
    assert_eq!((&list[0]["projects"], &list[1]["projects"], &list[1]["events"]), (&Value::Null, &json!([first]), &json!(["deploy_started", "deployed", "deploy_failed"])));
    // Moved to the other project, then left without any.
    let id = list[1]["id"].as_str().unwrap();
    s.ok("PUT", &format!("/api/channels/{id}"), json!({"name": "Mine", "events": ["deployed"], "projects": [second]})).await;
    s.ok("DELETE", &format!("/api/projects/{}", second.as_str().unwrap()), json!({})).await;
    let c = s.ok("GET", "/api/channels", json!({})).await[1].clone();
    assert_eq!((&c["name"], &c["projects"], &c["events"]), (&json!("Mine"), &json!([]), &json!(["deployed"])), "it does not hear about everything now");
    assert_eq!(s.call("PUT", "/api/channels/nope", json!({"name": "x", "events": ["deployed"], "projects": null})).await.0, 404);
}

#[tokio::test]
async fn messages_arrive_and_secrets_stay_out() {
    let s = Server::new().await;
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook-secret", l.local_addr().unwrap());
    let got: Arc<Mutex<Vec<Value>>> = Arc::default();
    let g = got.clone();
    tokio::spawn(async move {
        let app = Router::new().route("/hook-secret", post(async move |Json(v): Json<Value>| g.lock().unwrap().push(v)));
        axum::serve(l, app).await
    });
    let channel = |url: &str| json!({"kind": "webhook", "name": "Mine", "events": ["deploy_failed"], "projects": null, "url": url});
    let (st, e) = s.call("POST", "/api/channels", channel("http://127.0.0.1:1/hook-secret")).await;
    assert!(st == 400 && !e.to_string().contains("hook-secret"), "{e}");
    s.ok("POST", "/api/channels", channel(&url)).await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    s.docker.broken.store(true, SeqCst);
    let v = s.ok("POST", &format!("/api/apps/{app}/actions/deploy"), json!({})).await;
    s.wait(v["deployment"].as_str().unwrap()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let events: Vec<_> = got.lock().unwrap().iter().map(|v| v["event"].as_str().unwrap().to_owned()).collect();
    assert_eq!(events, ["test", "deploy_failed"]);
    let stored: String = s.ctx.db.read(|c| Ok(c.query_row("SELECT data FROM channels", [], |r| r.get(0))?)).await.unwrap();
    assert!(!stored.contains("hook-secret") && !s.ok("GET", "/api/channels", json!({})).await.to_string().contains("hook-secret"));
}

#[tokio::test]
async fn domains_get_and_lose_their_cloudflare_record() {
    // (name, content, proxied) by id
    type Records = Arc<Mutex<std::collections::BTreeMap<String, Value>>>;
    let all: Records = Arc::default();
    all.lock().unwrap().insert("old1".into(), json!({"id": "old1", "type": "A", "name": "there.example.com", "content": "10.1.2.3", "proxied": false}));
    all.lock().unwrap().insert("old2".into(), json!({"id": "old2", "type": "A", "name": "used.example.com", "content": "9.9.9.9", "proxied": false}));
    let good = |v: Value| Json(json!({"success": true, "result": v}));
    let (a, b, c, d) = (all.clone(), all.clone(), all.clone(), all.clone());
    let one = axum::routing::patch(async move |Path((_, id)): Path<(String, String)>, Json(v): Json<Value>| {
        b.lock().unwrap().get_mut(&id).unwrap()["proxied"] = v["proxied"].clone();
        good(json!({}))
    })
    .delete(async move |Path((_, id)): Path<(String, String)>| match c.lock().unwrap().remove(&id) {
        Some(_) => (StatusCode::OK, good(json!({}))),
        None => (StatusCode::NOT_FOUND, Json(json!({"success": false, "errors": [{"message": "Record does not exist."}]}))),
    });
    let list = axum::routing::get(async move |Query(q): Query<HashMap<String, String>>| good(a.lock().unwrap().values().filter(|r| r["name"] == q["name"]).cloned().collect()))
        .post(async move |Json(mut v): Json<Value>| {
            let id = format!("new{}", d.lock().unwrap().len());
            v["id"] = json!(id);
            d.lock().unwrap().insert(id, v.clone());
            good(v)
        });
    let app = Router::new()
        .route("/zones", axum::routing::get(async move || good(json!([{"id": "z1", "name": "example.com"}]))))
        .route("/zones/{z}/dns_records", list)
        .route("/zones/{z}/dns_records/{id}", one);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    let s = Server::with(&url).await.ready().await;
    s.ok("PUT", "/api/cloudflare", json!({"token": "secret"})).await;
    let (app, _) = s.app(json!({})).await;
    let p = format!("/api/apps/{app}/domains");
    let find = |name: &str| all.lock().unwrap().values().find(|r| r["name"] == name).cloned();
    let managed = async |id: &str| {
        let v = s.ok("GET", &format!("/api/apps/{app}"), json!({})).await;
        v["domains"].as_array().unwrap().iter().find(|d| d["id"] == id).unwrap()["dns_by_hosty"].clone()
    };
    // Added without a record, which comes later.
    let id = s.ok("POST", &p, json!({"host": "www.example.com"})).await["id"].as_str().unwrap().to_owned();
    assert!(find("www.example.com").is_none());
    let one = format!("{p}/{id}");
    s.ok("PATCH", &one, json!({"dns": true, "proxied": true})).await;
    let r = find("www.example.com").unwrap();
    assert_eq!((&r["content"], &r["proxied"], managed(&id).await), (&json!("10.1.2.3"), &json!(true), json!(true)));
    s.ok("PATCH", &one, json!({"dns": true, "proxied": false})).await;
    assert_eq!(find("www.example.com").unwrap()["proxied"], false);
    // Changing something else leaves the record alone.
    s.ok("PATCH", &one, json!({"https": false})).await;
    assert!(find("www.example.com").is_some());
    s.ok("PATCH", &one, json!({"dns": false})).await;
    assert!(find("www.example.com").is_none() && managed(&id).await == false);
    // Removed at Cloudflare by hand: turning it off here still works.
    s.ok("PATCH", &one, json!({"dns": true})).await;
    all.lock().unwrap().retain(|_, r| r["name"] != "www.example.com");
    s.ok("PATCH", &one, json!({"dns": false})).await;
    // Records of other people are used or refused, but never changed.
    let v = s.ok("POST", &p, json!({"host": "there.example.com", "create_dns": true, "proxied": true})).await;
    assert_eq!((&v["not_ours"], managed(v["id"].as_str().unwrap()).await), (&json!(true), json!(false)));
    let v = s.ok("POST", &p, json!({"host": "used.example.com"})).await;
    let (st, e) = s.call("PATCH", &format!("{p}/{}", v["id"].as_str().unwrap()), json!({"dns": true})).await;
    assert!(st == 400 && e.to_string().contains("already has a record (A)"), "{e}");
    s.ok("DELETE", &format!("{p}/{}", v["id"].as_str().unwrap()), json!({})).await;
    assert_eq!((find("there.example.com").unwrap()["proxied"].clone(), find("used.example.com").unwrap()["content"].clone()), (json!(false), json!("9.9.9.9")));
}

#[tokio::test]
async fn shows_what_uses_the_server_and_restarts_only_when_safe() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let c = s.ok("GET", "/api/consumers", json!({})).await;
    assert!(c["cores"].as_u64().unwrap() > 0 && c["items"].is_array(), "{c}");
    // Without control groups there is nothing to measure.
    #[cfg(target_os = "linux")]
    assert!(c["items"].as_array().unwrap().iter().all(|i| i["id"] != "" && i["memory"].is_u64()), "{c}");
    assert_eq!(s.ok("GET", "/api/services", json!({})).await["busy"]["restoring"], false);
    let (st, e) = s.call("POST", "/api/services/ssh", json!({})).await;
    assert!(st == 400 && e.to_string().contains("nothing with this name"), "{e}");
    s.ctx.restores().insert(app, ("running", String::new(), 0));
    for id in ["server", "hosty", "docker"] {
        let (st, e) = s.call("POST", &format!("/api/services/{id}"), json!({})).await;
        assert!(st == 400 && e.to_string().contains("being restored"), "{id}: {e}");
    }
}

#[tokio::test]
async fn an_older_database_adopts_newer_containers() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({"V": "new"})).await;
    s.wait(&d).await;
    let live = s.docker.list().await.unwrap()[0].id.clone();
    let a = app.clone();
    s.ctx.db.write(move |c| Ok(c.execute("UPDATE apps SET container_id='gone' WHERE id=?", [a])?)).await.unwrap();
    deploy::recover(&s.ctx).await.unwrap();
    assert!(s.docker.inspect(&live).await.unwrap().is_some() && s.visit(HOST, "/").await.1.contains("V=new"));
    // With no container at all, the app is deployed again.
    s.docker.remove(&live).await.unwrap();
    deploy::recover(&s.ctx).await.unwrap();
    for _ in 0..100 {
        if s.visit(HOST, "/").await.0 == 200 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the app did not come back");
}

#[tokio::test]
async fn local_details_stay_local() {
    let s = Server::new().await;
    // The test's visitor comes from outside.
    assert_eq!(s.call("GET", "/api/health", json!({})).await.0, 404);
    let mut r = axum::http::Request::get("/api/health").body(Body::empty()).unwrap();
    r.extensions_mut().insert(Visitor { ip: "127.0.0.1".parse().unwrap(), direct: true });
    use tower::ServiceExt;
    assert_eq!(s.ctx.router.get().unwrap().clone().oneshot(r).await.unwrap().status(), 200);
    // A key that does not belong to the data stops hosty instead of losing secrets.
    crate::upgrade::check_key(&s.ctx).await.unwrap();
    s.ctx.db.set_setting("key_check", crate::crypto::Crypto::new(&[1; 32]).encrypt("key", "hosty")).await.unwrap();
    assert!(crate::upgrade::check_key(&s.ctx).await.is_err());
}

#[tokio::test]
async fn a_new_version_is_offered_to_admins() {
    let s = Server::new().await;
    let offer = async || s.ok("GET", "/api/state", json!({})).await["upgrade"].clone();
    assert!(offer().await.is_null());
    for (found, offered) in [("99.0.0", json!("99.0.0")), (crate::upgrade::VERSION, Value::Null), ("0.0.1", Value::Null)] {
        s.ctx.db.set_setting("latest_version", found.into()).await.unwrap();
        assert_eq!(offer().await, offered, "{found}");
        assert_eq!(s.ok("GET", "/api/upgrade", json!({})).await["offer"], offered, "{found}");
    }
    s.ctx.db.set_setting("latest_version", "99.0.0".into()).await.unwrap();
    s.ctx.db.write(|c| Ok(c.execute("UPDATE users SET role='viewer'", [])?)).await.unwrap();
    assert!(offer().await.is_null());
}

#[tokio::test]
async fn databases_get_cpu_limits() {
    let s = Server::new().await;
    let project = s.ok("GET", "/api/overview", json!({})).await["projects"][0]["id"].clone();
    let id = s.ok("POST", "/api/databases", json!({"project_id": project, "name": "Data", "engine": "redis", "version": "8"})).await["id"].as_str().unwrap().to_owned();
    let p = format!("/api/databases/{id}");
    s.ok("PATCH", &p, json!({"cpu_limit": 0.5})).await;
    assert_eq!(s.ok("GET", &p, json!({})).await["database"]["cpu_limit"], 0.5);
    // Leaving it out keeps it; null removes it.
    s.ok("PATCH", &p, json!({"name": "Cache"})).await;
    assert_eq!(s.ok("GET", &p, json!({})).await["database"]["cpu_limit"], 0.5);
    s.ok("PATCH", &p, json!({"cpu_limit": null})).await;
    assert!(s.ok("GET", &p, json!({})).await["database"]["cpu_limit"].is_null());
    assert_eq!(s.call("PATCH", &p, json!({"cpu_limit": 0})).await.0, 400);
}

#[tokio::test]
async fn a_new_version_is_told_once() {
    let got: Arc<Mutex<Vec<Value>>> = Arc::default();
    let g = got.clone();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/x", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, Router::new().route("/x", post(async move |Json(v): Json<Value>| g.lock().unwrap().push(v)))).await });
    let s = Server::new().await;
    s.ok("POST", "/api/channels", json!({"kind": "webhook", "name": "Mine", "events": ["news"], "projects": null, "url": url})).await;
    got.lock().unwrap().clear();
    for v in ["0.0.1", crate::upgrade::VERSION, "98.0.0", "98.0.0", "99.0.0"] {
        crate::upgrade::found(&s.ctx, v).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let titles: Vec<_> = got.lock().unwrap().iter().map(|v| v["title"].as_str().unwrap().to_owned()).collect();
    assert_eq!(titles, ["hosty 98.0.0 is available", "hosty 99.0.0 is available"]);
}

fn made(name: &str, compose: Option<&str>, ours: bool) -> Volume {
    Volume { name: name.into(), compose: compose.map(Into::into), ours, path: name.into() }
}

#[tokio::test]
async fn projects_go_with_everything_in_them() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    s.ok("POST", &format!("/api/apps/{app}/volumes"), json!({"mount_path": "/data"})).await;
    let volume = s.ok("GET", &format!("/api/apps/{app}"), json!({})).await["volumes"][0]["docker_name"].as_str().unwrap().to_owned();
    let project = s.ok("GET", "/api/overview", json!({})).await["projects"][0]["id"].as_str().unwrap().to_owned();
    let page = format!("/api/projects/{project}");
    let db = s.ok("POST", "/api/databases", json!({"project_id": project, "name": "Orders", "engine": "postgres"})).await["id"].as_str().unwrap().to_owned();
    let info = async || s.ok("GET", &format!("/api/databases/{db}"), json!({})).await["database"].clone();
    for _ in 0..100 {
        if !info().await["container_id"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let data = info().await["docker_volume"].as_str().unwrap().to_owned();
    *s.docker.volumes.lock().unwrap() =
        vec![(made(&volume, None, true), 5), (made(&data, None, true), 7), (made("hosty-old_x", Some("hosty-old"), false), 3), (made("somebody-elses", None, false), 9), (made("other_x", Some("other"), false), 9)];
    let kept = async || s.ok("GET", "/api/kept", json!({})).await;
    assert_eq!(kept().await.as_array().unwrap().len(), 1, "only what nothing uses: {}", kept().await);
    assert_eq!(s.call("DELETE", &format!("/api/kept/{volume}"), json!({})).await.0, 400, "in use");
    assert_eq!(s.call("DELETE", "/api/kept/somebody-elses", json!({})).await.0, 400, "not ours");

    // One part fails: the project stays with what is left.
    *s.docker.stuck.lock().unwrap() = db.clone();
    let (st, e) = s.call("DELETE", &page, json!({})).await;
    assert!(st == 400 && e["error"].as_str().unwrap().contains("Orders could not be deleted"), "{e}");
    let o = s.ok("GET", "/api/overview", json!({})).await;
    assert_eq!((o["projects"].as_array().unwrap().len(), o["databases"].as_array().unwrap().len(), o["apps"].as_array().unwrap().len()), (1, 1, 0));
    s.docker.stuck.lock().unwrap().clear();
    s.ok("DELETE", &page, json!({})).await;
    assert_eq!(s.call("DELETE", &page, json!({})).await.0, 404);
    assert!(s.docker.running().is_empty());

    // The data is still there, with the name of what it belonged to.
    let all = kept().await;
    let labels: Vec<_> = all.as_array().unwrap().iter().map(|k| (k["label"].as_str().unwrap_or("-").to_owned(), k["size"].as_i64().unwrap())).collect();
    assert_eq!(labels, [("Database Orders".to_owned(), 7), ("My Site!, /data".to_owned(), 5), ("-".to_owned(), 3)]);
    s.ok("DELETE", &format!("/api/kept/{data}"), json!({})).await;
    assert_eq!(kept().await.as_array().unwrap().len(), 2);

    // It was the only project; the next app makes a new one.
    assert_eq!(s.call("POST", "/api/apps", json!({"project_id": project, "name": "a", "image": "nginx:1"})).await.0, 400);
    let id = s.ok("POST", "/api/apps", json!({"project_id": "", "name": "New", "image": "nginx:1"})).await["id"].as_str().unwrap().to_owned();
    let o = s.ok("GET", "/api/overview", json!({})).await;
    assert_eq!(o["projects"][0]["name"], "My project");
    s.ok("POST", &format!("/api/apps/{id}/volumes"), json!({"mount_path": "/data"})).await;
    let volume = s.ok("GET", &format!("/api/apps/{id}"), json!({})).await["volumes"][0]["docker_name"].as_str().unwrap().to_owned();
    s.docker.volumes.lock().unwrap().push((made(&volume, None, true), 1));
    s.ok("DELETE", &format!("/api/projects/{}?delete_data=true", o["projects"][0]["id"].as_str().unwrap()), json!({})).await;
    assert!(!kept().await.to_string().contains(&volume));
}

#[tokio::test]
async fn owners_delete_their_projects_and_no_others() {
    let s = Server::new().await;
    let (hidden, _) = s.app(json!({})).await;
    let first = s.ok("GET", "/api/overview", json!({})).await["projects"][0]["id"].clone();
    let mut ids = vec![];
    for name in ["Mine", "Shared"] {
        let p = s.ok("POST", "/api/projects", json!({"name": name})).await["id"].as_str().unwrap().to_owned();
        let a = s.ok("POST", "/api/apps", json!({"project_id": p, "name": name, "image": "nginx:1"})).await["id"].as_str().unwrap().to_owned();
        ids.push((p, a));
    }
    let [(mine, my_app), (shared, shared_app)] = &ids[..] else { unreachable!() };
    let invite = |role: &str, projects: Value, owns: Value| json!({"email": "o@example.com", "role": role, "projects": projects, "owns": owns});
    for bad in [invite("viewer", json!([mine]), json!([mine])), invite("deployer", json!([shared]), json!([mine])), invite("admin", Value::Null, json!([mine]))] {
        assert_eq!(s.call("POST", "/api/team/invites", bad).await.0, 400);
    }
    let link = s.ok("POST", "/api/team/invites", invite("deployer", json!([mine, shared]), json!([mine]))).await;
    let token = link["path"].as_str().unwrap().split('#').nth(1).unwrap().to_owned();
    let admin = std::mem::take(&mut *s.cookie.lock().unwrap());
    s.ok("POST", "/api/invite/accept", json!({"token": token, "password": "battery staple"})).await;
    assert_eq!(s.ok("GET", "/api/state", json!({})).await["user"]["owns"], json!([mine]));
    for (path, want) in [
        (format!("/api/projects/{shared}"), 403),
        (format!("/api/apps/{shared_app}"), 403),
        (format!("/api/projects/{}", first.as_str().unwrap()), 404),
        (format!("/api/apps/{hidden}"), 404),
        ("/api/kept/x".into(), 403),
        (format!("/api/apps/{my_app}"), 200),
        (format!("/api/projects/{mine}"), 200),
    ] {
        assert_eq!(s.call("DELETE", &path, json!({})).await.0, want, "{path}");
    }
    // Somebody who becomes a viewer owns nothing.
    *s.cookie.lock().unwrap() = admin;
    let team = s.ok("GET", "/api/team", json!({})).await;
    let id = team["users"].as_array().unwrap().iter().find(|u| u["email"] == "o@example.com").unwrap()["id"].as_str().unwrap().to_owned();
    s.ok("PATCH", &format!("/api/team/{id}"), json!({"role": "deployer", "projects": null, "owns": [shared]})).await;
    s.ok("PATCH", &format!("/api/team/{id}"), json!({"role": "viewer", "projects": null})).await;
    let team = s.ok("GET", "/api/team", json!({})).await;
    assert_eq!(team["users"].as_array().unwrap().iter().find(|u| u["id"] == id.as_str()).unwrap()["owns"], json!([]));
}

#[tokio::test]
async fn betas_are_offered_only_when_asked_for() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let releases = format!("http://{}", l.local_addr().unwrap());
    let r = Router::new().route("/latest/download/VERSION", get(async || "98.0.0\n")).route("/download/beta/VERSION", get(async || "99.0.0-beta.2\n"));
    tokio::spawn(async move { axum::serve(l, r).await });
    let cfg = Config { releases, ..Config::load().unwrap() };
    assert_eq!(crate::upgrade::latest(&cfg, false).await.unwrap(), "98.0.0");
    assert_eq!(crate::upgrade::latest(&cfg, true).await.unwrap(), "99.0.0-beta.2");
    // Without any beta release, the finished one is offered.
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = Config { releases: format!("http://{}", l.local_addr().unwrap()), ..cfg };
    tokio::spawn(async move { axum::serve(l, Router::new().route("/latest/download/VERSION", get(async || "98.0.0"))).await });
    assert_eq!(crate::upgrade::latest(&cfg, true).await.unwrap(), "98.0.0");

    let s = Server::new().await;
    assert_eq!(s.ok("GET", "/api/upgrade", json!({})).await["beta"], false);
    crate::upgrade::set_beta(&s.ctx, true).await.unwrap();
    s.ctx.db.set_setting("latest_version", "99.0.0-beta.2".into()).await.unwrap();
    assert_eq!(s.ok("GET", "/api/upgrade", json!({})).await["beta"], true);
    crate::upgrade::set_beta(&s.ctx, false).await.unwrap();
    assert!(s.ok("GET", "/api/state", json!({})).await["upgrade"].is_null(), "a beta found before is no longer offered");
}

#[tokio::test]
async fn apps_that_fill_the_disk_are_told_about_once() {
    const MB: i64 = 1_048_576;
    let got: Arc<Mutex<Vec<Value>>> = Arc::default();
    let g = got.clone();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/x", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, Router::new().route("/x", post(async move |Json(v): Json<Value>| g.lock().unwrap().push(v)))).await });
    let s = Server::new().await;
    s.ok("POST", "/api/channels", json!({"kind": "webhook", "name": "Mine", "events": ["disk"], "projects": null, "url": url})).await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let page = format!("/api/apps/{app}");
    s.ok("POST", &format!("{page}/volumes"), json!({"mount_path": "/data"})).await;
    let volume = s.ok("GET", &page, json!({})).await["volumes"][0]["docker_name"].as_str().unwrap().to_owned();
    let slug = s.ok("GET", &page, json!({})).await["app"]["slug"].as_str().unwrap().to_owned();
    assert_eq!(s.call("PATCH", &page, json!({"disk_warn_mb": 0})).await.0, 400);
    s.ok("PATCH", &page, json!({"disk_warn_mb": 100})).await;
    got.lock().unwrap().clear();
    for mb in [50, 120, 130, 95, 40, 200] {
        *s.docker.volumes.lock().unwrap() =
            vec![(made(&volume, None, true), (mb - 2) * MB), (made("x", Some(&format!("hosty-{slug}")), false), MB), (made("somebody-elses", None, false), 9000 * MB)];
        *s.docker.written.lock().unwrap() = vec![(Owner::App(app.clone()), MB), (Owner::None, 9000 * MB)];
        crate::disk::measure(&s.ctx).await.unwrap();
        assert_eq!(s.ok("GET", &page, json!({})).await["app"]["disk_used"], mb * MB);
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let levels: Vec<_> = got.lock().unwrap().iter().map(|v| v["level"].as_str().unwrap().to_owned()).collect();
    assert_eq!(levels, ["bad", "good", "bad"]);
    // Another limit starts anew.
    s.ok("PATCH", &page, json!({"disk_warn_mb": 150})).await;
    crate::disk::measure(&s.ctx).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(got.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn the_first_steps_disappear() {
    let s = Server::new().await;
    let c = s.ok("GET", "/api/checklist", json!({})).await;
    assert_eq!(c, json!({"hidden": false, "address": false, "security": false, "messages": false, "backups": false}));
    s.ok("DELETE", "/api/checklist", json!({})).await;
    assert_eq!(s.ok("GET", "/api/checklist", json!({})).await["hidden"], true);
    assert_eq!(s.call("POST", "/api/security/ssh/reboot", json!({})).await.0, 400);
}

#[tokio::test]
async fn visitors_get_a_readable_error_page() {
    let s = Server::new().await;
    let (status, body) = s.visit("nobody.example.com", "/").await;
    assert_eq!(status, 404);
    assert!(body.contains("There is no site here") && !body.contains("http-equiv=refresh"), "{body}");
    for hole in ["{refresh}", "{code}", "{title}", "{text}", "{note}"] {
        assert!(!body.contains(hole), "{hole}");
    }
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    s.ok("POST", &format!("/api/apps/{app}/actions/stop"), json!({})).await;
    let (status, body) = s.visit(HOST, "/").await;
    assert!(status == 503 && body.contains("This site is offline") && body.contains("http-equiv=refresh"), "{status} {body}");
}

#[tokio::test]
async fn visitors_see_a_copy_while_an_app_is_offline() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({})).await;
    s.wait(&d).await;
    let dir = s.ctx.cfg.data_dir.join("copies").join(&app);
    let saved = |n: usize| {
        let dir = dir.clone();
        async move {
            for _ in 0..100 {
                if std::fs::read_dir(&dir).map_or(0, |d| d.flatten().filter(|f| f.path().extension().is_none()).count()) == n {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("not {n} copies");
        }
    };
    let ask = |path: &str, cookie: &str| s.web.get(format!("http://{}{path}", s.http)).header("host", HOST).header("cookie", cookie.to_owned()).send();
    // Only the first of these is the same for everybody.
    s.visit(HOST, "/page").await;
    ask("/account", "session=1").await.unwrap();
    s.visit(HOST, "/page2?id=7").await;
    s.visit(HOST, "/set-cookie").await;
    saved(1).await;
    s.ok("POST", &format!("/api/apps/{app}/actions/stop"), json!({})).await;
    let r = ask("/page?utm_source=x", "session=1").await.unwrap();
    assert_eq!((r.status().as_u16(), r.headers()["cache-control"].to_str().unwrap()), (503, "no-store"));
    let body = r.text().await.unwrap();
    assert!(body.contains("You see a copy from") && !body.contains("This site is offline</h1>"), "{body}");
    for path in ["/account", "/page2?id=7", "/set-cookie", "/page?id=1", "/other"] {
        assert!(s.visit(HOST, path).await.1.contains("<h1>This site is offline</h1>"), "{path}");
    }
    // Turned off, the copies are gone for good.
    let set = async |on: bool| s.ok("PATCH", &format!("/api/apps/{app}"), json!({"offline_copy": on})).await;
    set(false).await;
    assert!(!dir.exists());
    set(true).await;
    assert!(s.visit(HOST, "/page").await.1.contains("<h1>This site is offline</h1>"));

    // A deleted site says so, until somebody uses its address again.
    s.ok("POST", &format!("/api/apps/{app}/actions/start"), json!({})).await;
    s.visit(HOST, "/page").await;
    saved(1).await;
    s.ok("DELETE", &format!("/api/apps/{app}"), json!({})).await;
    assert!(!dir.exists());
    let (status, body) = s.visit(HOST, "/page").await;
    assert!(status == 410 && body.contains("This site was removed") && !body.contains("http-equiv=refresh"), "{status} {body}");
    let (_, d) = s.app(json!({})).await;
    s.wait(&d).await;
    assert_eq!(s.visit(HOST, "/page").await.0, 200);
}

/// Not a test: serves the dashboard with fake containers, for trying the
/// interface without Linux or Docker. Run with:
///   cargo test demo -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs until stopped"]
async fn demo() {
    let s = Server::new().await;
    let l = TcpListener::bind("127.0.0.1:8443").await.unwrap();
    tokio::spawn(proxy::serve(s.ctx.clone(), Entry::Panel, l));
    let (_, d) = s.app(json!({"API_KEY": "demo", "DATABASE_URL": "postgres://u:p@db/app"})).await;
    s.wait(&d).await;
    for (name, image) in [("Shop API", "ghcr.io/me/shop-api:3"), ("Shop web", "ghcr.io/me/shop-web:3")] {
        let p = s.ok("GET", "/api/overview", json!({})).await["projects"].as_array().unwrap().last().unwrap()["id"].clone();
        let p = if name == "Shop API" { s.ok("POST", "/api/projects", json!({"name": "Storefront"})).await["id"].clone() } else { p };
        s.ok("POST", "/api/apps", json!({"project_id": p, "name": name, "image": image})).await;
    }
    println!("https://localhost:8443  me@example.com / correct horse");
    tokio::signal::ctrl_c().await.unwrap();
}

#[tokio::test]
async fn assistants_reach_the_api_with_a_token_and_no_further() {
    let s = Server::new().await;
    let (app, d) = s.app(json!({"SECRET": "very-secret"})).await;
    s.wait(&d).await;

    let new = json!({"name": "laptop", "read_only": false, "password": "wrong password"});
    assert_eq!(s.call("POST", "/api/account/tokens", new).await.0, 403, "a session alone cannot make a token");
    let full = s.ok("POST", "/api/account/tokens", json!({"name": "laptop", "read_only": false, "password": "correct horse"})).await["token"].as_str().unwrap().to_owned();
    let read = s.ok("POST", "/api/account/tokens", json!({"name": "phone", "read_only": true, "password": "correct horse"})).await["token"].as_str().unwrap().to_owned();

    let send = async |token: &str, origin: Option<&str>, body: Value| {
        let mut req = axum::http::Request::builder().method("POST").uri("/mcp").header("host", "panel.example.com").header("authorization", format!("Bearer {token}"));
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        let r = s.raw(req.body(Body::from(body.to_string())).unwrap()).await;
        let status = r.status().as_u16();
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice::<Value>(&bytes).unwrap_or_default())
    };
    let rpc = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let tool = async |token: &str, name: &str, args: Value| {
        let (st, r) = send(token, None, rpc("tools/call", json!({"name": name, "arguments": args}))).await;
        assert_eq!(st, 200, "{r}");
        r
    };

    assert_eq!(send("hosty_wrong", None, rpc("ping", json!({}))).await.0, 401);
    assert_eq!(send(&full, Some("https://evil.example"), rpc("ping", json!({}))).await.0, 403);
    assert_eq!(send(&full, Some("https://panel.example.com"), rpc("ping", json!({}))).await.0, 200);
    let hello = send(&full, None, rpc("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}}))).await.1;
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(send(&full, None, json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await.0, 202);

    let names = async |token: &str| -> Vec<String> {
        let r = send(token, None, rpc("tools/list", json!({}))).await.1;
        r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
    };
    let (all, few) = (names(&full).await, names(&read).await);
    assert!(all.iter().any(|n| n == "app_action") && !few.iter().any(|n| n == "app_action" || n == "variable_names"));
    assert!(tool(&read, "app_action", json!({"id": app, "action": "stop"})).await["error"].is_object(), "a read-only token changes nothing");

    let text = |r: &Value| r["result"]["content"][0]["text"].as_str().unwrap().to_owned();
    assert!(text(&tool(&read, "overview", json!({})).await).contains(&app));
    let log = tool(&full, "deployment_log", json!({"id": d})).await;
    assert!(!text(&log).is_empty() && !text(&log).contains("data:"), "{}", text(&log));

    // Variables change one by one, and their values are never shown.
    let r = tool(&full, "change_variables", json!({"id": app, "set": {"ADDED": "1"}})).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert_eq!(s.ok("GET", &format!("/api/apps/{app}/env"), json!({})).await, json!({"SECRET": "very-secret", "ADDED": "1"}));
    let seen = text(&tool(&full, "variable_names", json!({"id": app})).await);
    assert!(seen.contains("SECRET") && !seen.contains("very-secret"));
    assert!(text(&tool(&full, "update_app", json!({"id": app, "compose": "services:"})).await).contains("unknown argument"));
    let audit = s.ok("GET", "/api/audit", json!({})).await;
    assert!(audit[0]["user"].as_str().unwrap().contains("(token laptop)"), "{audit}");

    // The newest revision names itself in every request.
    let meta = json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}}});
    assert_eq!(send(&full, None, rpc("tools/list", meta.clone())).await.1["error"]["code"], -32020, "its headers are required");

    // Changing the password ends all tokens.
    s.ok("POST", "/api/account/password", json!({"current": "correct horse", "new": "battery staple"})).await;
    assert_eq!(send(&full, None, rpc("ping", json!({}))).await.0, 401);
}

/// A request from another address and browser, without touching the shared cookie.
async fn from(s: &Server, ip: &str, agent: &str, method: &str, path: &str, cookie: &str, body: Value) -> (u16, String, HeaderMap) {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("x-hosty", "1")
        .header("user-agent", agent)
        .header("cookie", cookie)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut().insert(Visitor { ip: ip.parse().unwrap(), direct: true });
    let r = s.ctx.router.get().unwrap().clone().oneshot(req).await.unwrap();
    let (st, h) = (r.status().as_u16(), r.headers().clone());
    let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    (st, String::from_utf8_lossy(&b).into_owned(), h)
}
async fn kinds(s: &Server, query: &str) -> Vec<(String, String, i64)> {
    let v = s.ok("GET", &format!("/api/security/log{query}"), json!({})).await;
    v["rows"].as_array().unwrap().iter().map(|r| (r["kind"].as_str().unwrap().into(), r["ip"].as_str().unwrap().into(), r["count"].as_i64().unwrap())).collect()
}

#[tokio::test]
async fn the_security_log_shows_who_comes_and_who_is_refused() {
    let s = Server::new().await;
    let login = |p: &str| json!({"email": "me@example.com", "password": p});
    for _ in 0..3 {
        assert_eq!(from(&s, "7.7.7.7", "curl", "POST", "/api/login", "", login("wrong")).await.0, 401);
    }
    assert_eq!(from(&s, "7.7.7.7", "curl", "POST", "/api/login", "", json!({"email": "my secret password", "password": "x"})).await.0, 401);
    assert_eq!(from(&s, "7.7.7.8", "curl", "GET", "/api/apps/x", "", json!({})).await.0, 401);
    assert_eq!(from(&s, "7.7.7.8", "curl", "POST", "/api/hooks/app/x", "", json!({})).await.0, 403);
    assert_eq!(from(&s, "7.7.7.7", "Firefox/1", "POST", "/api/login", "", login("correct horse")).await.0, 200);

    let all = kinds(&s, "?ip=7.7.7.7").await;
    assert!(all.contains(&("login_failed".into(), "7.7.7.7".into(), 3)) && all.contains(&("login_failed".into(), "7.7.7.7".into(), 1)), "{all:?}");
    assert!(all.iter().any(|k| k.0 == "login_new"), "{all:?}");
    let other = kinds(&s, "?ip=7.7.7.8").await;
    assert!(other.iter().any(|k| k.0 == "no_session") && other.iter().any(|k| k.0 == "hook_failed"), "{other:?}");
    assert!(kinds(&s, "?group=visits").await.iter().all(|k| k.0 == "visit"));
    // What was typed into the wrong field is not kept.
    assert!(!s.ok("GET", "/api/security/log", json!({})).await.to_string().contains("my secret"));
    let sum = s.ok("GET", "/api/security/summary", json!({})).await;
    assert!(sum["failed"] == 4 && sum["top"][0]["ip"] == "7.7.7.7", "{sum}");
    // Things that count up stay one row; an hour of guessing is not a thousand lines.
    from(&s, "7.7.7.7", "curl", "POST", "/api/login", "", login("wrong")).await;
    assert!(kinds(&s, "?ip=7.7.7.7").await.contains(&("login_failed".into(), "7.7.7.7".into(), 4)));
}

#[tokio::test]
async fn webhooks_for_another_program_are_not_called_forged() {
    let s = Server::new().await;
    for (ip, extra) in [("7.7.7.1", None), ("7.7.7.2", Some("cookie")), ("7.7.7.3", Some("origin")), ("7.7.7.4", Some("sec-fetch-site"))] {
        let mut req = axum::http::Request::post("/api/v1/webhooks/github").header("x-github-event", "push");
        if let Some(k) = extra {
            req = req.header(k, "x");
        }
        let mut req = req.body(Body::empty()).unwrap();
        req.extensions_mut().insert(Visitor { ip: ip.parse().unwrap(), direct: true });
        assert_eq!(tower::ServiceExt::oneshot(s.ctx.router.get().unwrap().clone(), req).await.unwrap().status(), 403);
        let kind = if extra.is_none() { "hook_lost" } else { "forged" };
        assert_eq!(kinds(&s, &format!("?ip={ip}")).await, [(kind.into(), ip.into(), 1)]);
    }
}

#[tokio::test]
async fn many_guesses_at_once_do_not_slip_through() {
    let s = Server::new().await;
    let all = futures_util::future::join_all((0..20).map(|_| from(&s, "7.7.7.7", "", "POST", "/api/login", "", json!({"email": "me@example.com", "password": "wrong"})))).await;
    assert_eq!(all.iter().filter(|r| r.0 == 401).count(), 5);
    // A borrowed session cannot guess the password either.
    let cookie = s.cookie.lock().unwrap().clone();
    let mut seen = vec![];
    for _ in 0..7 {
        seen.push(from(&s, "7.7.7.9", "", "POST", "/api/master-key", &cookie, json!({"password": "wrong"})).await.0);
    }
    assert_eq!(seen, [403, 403, 403, 403, 403, 429, 429]);
}

#[tokio::test]
async fn scanners_and_blocked_addresses_do_not_reach_the_panel() {
    let s = Server::new().await;
    let cookie = s.cookie.lock().unwrap().clone();
    // Pictures on another website cannot get a visitor banned.
    for _ in 0..9 {
        let mut req = axum::http::Request::get("/.env").header("sec-fetch-site", "cross-site").body(Body::empty()).unwrap();
        req.extensions_mut().insert(Visitor { ip: "7.7.7.5".parse().unwrap(), direct: true });
        let r = tower::ServiceExt::oneshot(s.ctx.router.get().unwrap().clone(), req).await.unwrap();
        assert_eq!(r.status(), 404);
    }
    assert!(s.ctx.gate.bans().is_empty());
    for p in ["/wp-login.php", "/index.php", "/phpmyadmin/"] {
        assert_eq!(from(&s, "7.7.7.7", "", "GET", p, "", json!({})).await.0, 404, "{p}");
    }
    assert_eq!(from(&s, "7.7.7.7", "", "GET", "/api/state", "", json!({})).await.0, 403, "banned");
    assert_eq!(from(&s, "7.7.7.7", "", "GET", "/api/state", &cookie, json!({})).await.0, 200, "whoever is signed in stays");
    assert!(kinds(&s, "?ip=7.7.7.7").await.iter().any(|k| k.0 == "banned"));
    assert_eq!(s.ok("GET", "/api/shield", json!({})).await["bans"][0]["ip"], "7.7.7.7");
    s.ok("DELETE", "/api/shield/bans/7.7.7.7", json!({})).await;
    assert_eq!(from(&s, "7.7.7.7", "", "GET", "/api/state", "", json!({})).await.0, 200);

    s.ok("POST", "/api/shield/blocks", json!({"ip": "7.7.7.7"})).await;
    assert_eq!(from(&s, "7.7.7.7", "", "GET", "/api/state", &cookie, json!({})).await.0, 403);
    // Nobody locks themselves out.
    assert_eq!(s.call("POST", "/api/shield/blocks", json!({"ip": "192.0.2.1"})).await.0, 400);
    assert_eq!(s.call("PUT", "/api/shield", json!({"allow": [], "block": ["192.0.2.0/24"]})).await.0, 400);
    s.ok("PUT", "/api/shield", json!({"allow": ["192.0.2.1"], "block": ["192.0.2.0/24"]})).await;
    let h = from(&s, "7.7.7.6", "", "GET", "/api/state", "", json!({})).await.2;
    assert!(h.contains_key("strict-transport-security") && h.contains_key("permissions-policy"));
}

#[tokio::test]
async fn sessions_can_be_seen_and_ended() {
    let s = Server::new().await;
    let r = from(&s, "7.7.7.7", "Firefox/1", "POST", "/api/login", "", json!({"email": "me@example.com", "password": "correct horse"})).await;
    let other = r.2["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let list = s.ok("GET", "/api/account/sessions", json!({})).await;
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2);
    let theirs = list.iter().find(|x| x["current"] == false).unwrap();
    assert_eq!((&theirs["ip"], &theirs["agent"]), (&json!("7.7.7.7"), &json!("Firefox/1")));

    // The same session in another browser is a sign that it was copied.
    s.ctx.db.write(|c| Ok(c.execute("UPDATE sessions SET last_seen=last_seen-100", [])?)).await.unwrap();
    assert_eq!(from(&s, "7.7.7.8", "curl/8", "GET", "/api/overview", &other, json!({})).await.0, 200);
    assert_eq!(kinds(&s, "?group=bad").await[0].0, "session_changed");

    s.ok("DELETE", &format!("/api/account/sessions/{}", theirs["id"].as_str().unwrap()), json!({})).await;
    assert_eq!(from(&s, "7.7.7.8", "curl/8", "GET", "/api/overview", &other, json!({})).await.0, 401);
    assert_eq!(s.call("DELETE", "/api/account/sessions/nope", json!({})).await.0, 404);
    s.ok("DELETE", "/api/account/sessions", json!({})).await;
    s.ok("GET", "/api/overview", json!({})).await;
    // Nobody used it for two weeks.
    s.ctx.db.write(|c| Ok(c.execute("UPDATE sessions SET last_seen=last_seen-15*86400", [])?)).await.unwrap();
    assert_eq!(s.call("GET", "/api/overview", json!({})).await.0, 401);
}

#[tokio::test]
async fn two_factor_login_cannot_be_taken_over() {
    let s = Server::new().await;
    let new = s.ok("POST", "/api/account/totp", json!({})).await;
    let code = || auth::totp_now(new["secret"].as_str().unwrap());
    let body = |p: &str| json!({"sealed": new["sealed"], "code": code(), "password": p});
    let r = from(&s, "7.7.7.7", "", "POST", "/api/login", "", json!({"email": "me@example.com", "password": "correct horse"})).await;
    let other = r.2["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    assert_eq!(s.call("PUT", "/api/account/totp", body("wrong")).await.0, 403);
    s.ok("PUT", "/api/account/totp", body("correct horse")).await;
    assert_eq!(s.call("PUT", "/api/account/totp", body("correct horse")).await.0, 409, "an old secret cannot replace the new one");
    assert_eq!(from(&s, "7.7.7.7", "", "GET", "/api/overview", &other, json!({})).await.0, 401, "sign-ins without a code end");

    let login = |code: &str| json!({"email": "me@example.com", "password": "correct horse", "code": code});
    assert!(from(&s, "7.7.7.7", "", "POST", "/api/login", "", login("")).await.1.contains("code_needed"));
    assert_eq!(from(&s, "7.7.7.7", "", "POST", "/api/login", "", login("000000")).await.0, 401);
    assert_eq!(kinds(&s, "?group=bad").await[0].0, "code_failed");
    // The same code at the same moment works once.
    s.ctx.db.write(|c| Ok(c.execute("UPDATE users SET totp_last_step=0", [])?)).await.unwrap();
    let c = code();
    let both = futures_util::future::join_all((0..4).map(|i| {
        let (s, l) = (&s, login(&c));
        async move { from(s, &format!("8.8.4.{i}"), "", "POST", "/api/login", "", l).await.0 }
    }))
    .await;
    assert_eq!(both.iter().filter(|x| **x == 200).count(), 1, "{both:?}");
}

#[tokio::test]
async fn strangers_can_be_sent_elsewhere() {
    let s = Server::new().await;
    let cookie = s.cookie.lock().unwrap().clone();
    let get = |path: &'static str, cookie: String| {
        let s = &s;
        async move { from(s, "7.7.7.7", "Firefox/1", "GET", path, &cookie, json!({})).await }
    };
    // Nothing changes until an address is chosen.
    assert_ne!(get("/", String::new()).await.0, 302);
    for bad in ["example.com", "javascript:alert(1)", "/elsewhere"] {
        assert_eq!(s.call("PUT", "/api/server", json!({"root_redirect": bad})).await.0, 400, "{bad}");
    }
    s.ok("PUT", "/api/server", json!({"panel_domain": "panel.example.com"})).await;
    assert_eq!(s.call("PUT", "/api/server", json!({"root_redirect": "https://Panel.example.com/x"})).await.0, 400);
    s.ok("PUT", "/api/server", json!({"root_redirect": "https://example.org"})).await;
    // Saving one setting keeps the other.
    let now = s.ok("GET", "/api/server", json!({})).await;
    assert_eq!((now["panel_domain"].as_str(), now["root_redirect"].as_str()), (Some("panel.example.com"), Some("https://example.org")));
    for path in ["/", "/index.html", "/apps/1", "/anything"] {
        let r = get(path, String::new()).await;
        assert_eq!((r.0, r.2["location"].to_str().unwrap()), (302, "https://example.org"), "{path}");
        assert_ne!(get(path, cookie.clone()).await.0, 302, "{path}");
    }
    for path in ["/_login", "/invite", "/api/state"] {
        assert_ne!(get(path, String::new()).await.0, 302, "{path}");
    }
    assert_eq!(get("/", "__Host-hosty=made-up".into()).await.0, 302);
}
