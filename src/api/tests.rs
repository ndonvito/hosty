//! End-to-end tests of the API, the deploy pipeline and the proxy. Docker is
//! replaced by a fake whose "containers" are small local web servers.
use super::*;
use crate::{
    config::Config,
    deploy,
    docker::{Engine, Managed, RunSpec, Status},
    proxy::{self, Entry},
};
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
        Ok(c.iter().map(|(id, c)| Managed { id: id.clone(), app: c.spec.app.clone() }).collect())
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
            build_memory_mb: 512,
            build_cpus: 1.,
        };
        let docker = Arc::new(Fake::default());
        let ctx = Arc::new(Ctx::new(cfg, docker.clone()).unwrap());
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
        let r = self.web.get(format!("http://{}{path}", self.http)).header("host", host).header("x-forwarded-for", "6.6.6.6").send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }
}
const HOST: &str = "my-site.10-1-2-3.sslip.io";

#[tokio::test]
async fn setup_login_and_access_rules() {
    let s = Server::bare().await;
    assert_eq!(s.ok("GET", "/api/state", json!({})).await["setup_needed"], true);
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
