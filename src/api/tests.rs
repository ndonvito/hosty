//! End-to-end tests of the API, the deploy pipeline and the proxy. Docker is
//! replaced by a fake whose "containers" are small local web servers.
use super::*;
use crate::{
    config::Config,
    deploy,
    docker::{Engine, Managed, RunSpec, Status, Terminal},
    proxy::{self, Entry},
};
use anyhow::bail;
use async_trait::async_trait;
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
    let app = Router::new().fallback(move |h: HeaderMap| async move {
        let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("-").to_owned();
        assert!(!h.contains_key("cf-connecting-ip"), "a forged header reached the app");
        format!("{image}|{}|{}|{}", get("x-forwarded-for"), get("x-forwarded-proto"), get("host"))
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
            cloudflare_api: "http://127.0.0.1:1".into(),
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
        let s = Self::bare().await;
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
    for (m, p) in [("POST", "/api/apps"), ("GET", "/api/apps/x/env"), ("PUT", "/api/shield"), ("PUT", "/api/server"), ("DELETE", "/api/apps/x"), ("POST", "/api/apps/x/actions/deploy")] {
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
const FILTERED: &[&str] = &["/api/overview", "/api/analytics", "/api/engines", "/api/templates", "/api/git", "/api/account/password", "/api/account/totp"];
fn all_routes() -> Vec<&'static str> {
    [include_str!("mod.rs"), include_str!("apps.rs"), include_str!("data.rs"), include_str!("server.rs"), include_str!("settings.rs"), include_str!("team.rs"), include_str!("templates.rs"), include_str!("terminal.rs")]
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
            "endpoint": "https://x.example.com", "region": "auto", "bucket": "x", "key": "x", "current": "correct horse", "new": "correct horse", "allow": [], "block": [],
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
    assert_eq!(s.call("DELETE", &format!("/api/projects/{}", p.as_str().unwrap()), json!({})).await.0, 400);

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
    let channel = |url: &str| json!({"kind": "webhook", "name": "Mine", "events": ["deploy_failed"], "url": url});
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
