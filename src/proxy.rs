//! The reverse proxy: accepts connections, picks the app by hostname and
//! forwards the request to its container.
use crate::{
    Ctx, copies, net,
    shield::{Connection, Preset, Verdict},
    stats::Hit,
};
use anyhow::{Context as _, Result};
use arc_swap::ArcSwap;
use axum::body::Body;
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode, Version,
    body::{Body as HttpBody, Frame, Incoming, SizeHint},
    header::{self, HeaderName, HeaderValue},
    service::service_fn,
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioIo, TokioTimer},
    server::conn::auto,
};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::{Relaxed, SeqCst}},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};
use tower::ServiceExt;

pub struct AppRoute {
    pub app_id: String,
    pub addr: Option<SocketAddr>,
    pub preset: Preset,
    pub in_flight: Arc<AtomicUsize>,
    pub sent: Arc<AtomicU64>,
    /// Whether to save pages and show them while the app does not answer.
    pub copies: bool,
}
#[derive(Clone)]
pub enum Target {
    App(Arc<AppRoute>),
    Redirect(String),
    Panel,
    /// Its app was deleted.
    Gone,
}
#[derive(Clone)]
pub struct Route {
    pub target: Target,
    pub https: bool,
}
pub type Routes = ArcSwap<HashMap<String, Route>>;
pub type HttpClient = Client<HttpConnector, Body>;

pub fn client() -> HttpClient {
    let mut c = HttpConnector::new();
    c.set_connect_timeout(Some(Duration::from_secs(5)));
    c.set_nodelay(true);
    Client::builder(TokioExecutor::new())
        .pool_idle_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(32)
        .pool_timer(TokioTimer::new())
        .build(c)
}

/// The visitor as the control panel sees them.
#[derive(Clone, Copy)]
pub struct Visitor {
    pub ip: IpAddr,
    /// False when the request came through Cloudflare.
    pub direct: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Entry {
    Http,
    Https,
    Panel,
}

/// Counts a request as in flight until its response body is finished.
struct InFlight(Arc<AtomicUsize>);
impl InFlight {
    fn new(c: &Arc<AtomicUsize>) -> Self {
        c.fetch_add(1, SeqCst);
        Self(c.clone())
    }
}
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}
/// Also adds up the bytes sent, and hands them on to be saved.
struct Guarded {
    body: Incoming,
    _guard: InFlight,
    sent: Arc<AtomicU64>,
    copy: Option<copies::Writer>,
}
impl HttpBody for Guarded {
    type Data = bytes::Bytes;
    type Error = hyper::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let f = Pin::new(&mut self.body).poll_frame(cx);
        if let Poll::Ready(Some(Ok(f))) = &f
            && let Some(d) = f.data_ref()
        {
            self.sent.fetch_add(d.len() as u64, Relaxed);
            if self.copy.as_mut().is_some_and(|c| !c.push(d)) {
                self.copy = None;
            }
        }
        match &f {
            Poll::Ready(Some(Err(_))) => self.copy = None,
            // Whoever sends this does not have to ask again after the last part.
            Poll::Ready(f) if f.is_none() || self.body.is_end_stream() => {
                if let Some(c) = self.copy.take() {
                    c.finish();
                }
            }
            _ => {}
        }
        f
    }
    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// Listening sockets handed over by systemd, by name, or freshly bound ones.
/// systemd keeps its sockets open while hosty restarts, so visitors wait for a
/// moment instead of being refused.
pub fn listeners(ctx: &Ctx) -> Result<Vec<(Entry, TcpListener)>> {
    #[allow(unused_mut)]
    let mut out: Vec<(Entry, std::net::TcpListener)> = vec![];
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        let mine = std::env::var("LISTEN_PID").is_ok_and(|p| p == std::process::id().to_string());
        let n: i32 = std::env::var("LISTEN_FDS").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
        if mine && n > 0 {
            let names = std::env::var("LISTEN_FDNAMES").unwrap_or_default();
            for (fd, name) in (3..3 + n).zip(names.split(':')) {
                let entry = match name {
                    "http" => Entry::Http,
                    "https" => Entry::Https,
                    "panel" => Entry::Panel,
                    _ => continue,
                };
                // SAFETY: systemd passed this descriptor to us and nothing else owns it.
                unsafe {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                    out.push((entry, std::net::TcpListener::from_raw_fd(fd)));
                }
            }
        }
    }
    for (entry, addr) in [
        (Entry::Http, ctx.cfg.http),
        (Entry::Https, ctx.cfg.https),
        (Entry::Panel, ctx.cfg.panel),
    ] {
        if !out.iter().any(|(e, _)| *e == entry) {
            let l = std::net::TcpListener::bind(addr)
                .with_context(|| format!("cannot listen on {addr}. Is another web server running?"))?;
            out.push((entry, l));
        }
    }
    out.into_iter()
        .map(|(e, l)| {
            l.set_nonblocking(true)?;
            Ok((e, TcpListener::from_std(l)?))
        })
        .collect()
}

pub async fn serve(ctx: Arc<Ctx>, entry: Entry, listener: TcpListener) {
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(crate::tls_provider()))
        .with_safe_default_protocol_versions()
        .expect("the provider supports TLS 1.2 and 1.3")
        .with_no_client_auth()
        .with_cert_resolver(ctx.certs.clone());
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    loop {
        let Ok(slot) = ctx.connections.clone().acquire_owned().await else { return };
        let accepted = tokio::select! {
            a = listener.accept() => a,
            // New visitors now wait in systemd's socket for the next hosty.
            () = ctx.stopping.cancelled() => return,
        };
        let (tcp, peer) = match accepted {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("cannot accept a connection: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let peer = net::canonical(peer.ip());
        // Cloudflare carries many visitors on few addresses.
        let held: Option<Connection> = if net::is_cloudflare(peer) {
            None
        } else {
            match ctx.shield.connect(peer) {
                Some(c) => Some(c),
                None => continue,
            }
        };
        let (ctx, tls) = (ctx.clone(), tls.clone());
        tokio::spawn(async move {
            let _keep = (slot, held);
            _ = tcp.set_nodelay(true);
            if entry == Entry::Http {
                connection(ctx, entry, tcp, peer).await;
            } else if let Ok(Ok(s)) =
                tokio::time::timeout(Duration::from_secs(10), tls.accept(tcp)).await
            {
                connection(ctx, entry, s, peer).await;
            }
        });
    }
}

async fn connection(
    ctx: Arc<Ctx>,
    entry: Entry,
    io: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    peer: IpAddr,
) {
    let stopping = ctx.stopping.clone();
    let used = Arc::new(AtomicBool::new(false));
    let used2 = used.clone();
    let svc = service_fn(move |req: Request<Incoming>| {
        used2.store(true, Relaxed);
        let ctx = ctx.clone();
        async move { Ok::<_, std::convert::Infallible>(handle(&ctx, req, peer, entry).await) }
    });
    let mut b = auto::Builder::new(TokioExecutor::new());
    b.http1()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(20));
    b.http2()
        .timer(TokioTimer::new())
        .max_concurrent_streams(128)
        .keep_alive_interval(Duration::from_secs(30));
    let c = b.serve_connection_with_upgrades(TokioIo::new(io), svc);
    tokio::pin!(c);
    tokio::select! {
        _ = c.as_mut() => {}
        // Finishes the requests that are under way, then closes.
        () = stopping.cancelled() => {
            // Somebody who has just connected is about to ask for something.
            if !used.load(Relaxed) {
                tokio::select! {
                    _ = c.as_mut() => return,
                    () = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            }
            c.as_mut().graceful_shutdown();
            _ = c.await;
        }
    }
}

/// What visitors see when hosty answers instead of an app. It names nobody, so
/// it fits every site. All text is ours, so nothing has to be escaped.
fn page(status: StatusCode, title: &str, text: &str) -> Response<Body> {
    // These often end by themselves, for example after a restart.
    let retry = matches!(status, StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE);
    let (refresh, note) = if retry { ("<meta http-equiv=refresh content=20>", "<p class=n>This page tries again by itself.</p>") } else { ("", "") };
    let html = include_str!("error.html")
        .replace("{refresh}", refresh)
        .replace("{code}", status.as_str())
        .replace("{title}", title)
        .replace("{text}", text)
        .replace("{note}", note);
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(html))
        .expect("static response is valid")
}
fn redirect(status: StatusCode, to: &str) -> Response<Body> {
    let mut r = Response::new(Body::empty());
    match HeaderValue::from_str(to) {
        Ok(v) => {
            *r.status_mut() = status;
            r.headers_mut().insert(header::LOCATION, v);
        }
        Err(_) => *r.status_mut() = StatusCode::BAD_REQUEST,
    }
    r
}
fn slow_down(status: StatusCode, secs: u64) -> Response<Body> {
    let mut r = page(status, "Too many requests", "Many requests came from your address in a short time. Wait a moment, then try again.");
    r.headers_mut().insert(header::RETRY_AFTER, secs.into());
    r
}

/// What somebody sees whom the shield does not let through.
pub fn refusal(v: &Verdict) -> Option<Response<Body>> {
    match v {
        Verdict::Allow => None,
        Verdict::Slow(s) => Some(slow_down(StatusCode::TOO_MANY_REQUESTS, *s)),
        Verdict::Banned(s) => Some(slow_down(StatusCode::FORBIDDEN, *s)),
        Verdict::Blocked => Some(page(StatusCode::FORBIDDEN, "Not allowed", "This site does not answer requests like this one.")),
    }
}

async fn panel(ctx: &Ctx, req: Request<Incoming>, visitor: Visitor) -> Response<Body> {
    let Some(router) = ctx.router.get() else {
        return page(StatusCode::SERVICE_UNAVAILABLE, "Starting", "Hosty is starting.");
    };
    let mut req = req.map(Body::new);
    req.extensions_mut().insert(visitor);
    match router.clone().oneshot(req).await {
        Ok(r) => r,
        Err(e) => match e {},
    }
}

async fn handle(ctx: &Arc<Ctx>, req: Request<Incoming>, peer: IpAddr, entry: Entry) -> Response<Body> {
    let ip = net::client_ip(peer, req.headers());
    let visitor = Visitor { ip, direct: ip == peer };
    if entry == Entry::Panel {
        return panel(ctx, req, visitor).await;
    }
    let raw_host = req
        .uri()
        .authority()
        .map(ToString::to_string)
        .or_else(|| Some(req.headers().get(header::HOST)?.to_str().ok()?.to_owned()))
        .unwrap_or_default();
    let host = raw_host
        .rsplit_once(':')
        .filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit()))
        .map_or(raw_host.as_str(), |(h, _)| h)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let path = req.uri().path();

    if entry == Entry::Http
        && let Some(token) = path.strip_prefix("/.well-known/acme-challenge/")
    {
        let answer = ctx.acme_tokens().get(token).cloned();
        if let Some(a) = answer {
            return Response::new(Body::from(a));
        }
    }
    // Git hosts reject our self-signed address, so webhooks also work over
    // plain HTTP on the bare IP. Each one carries its own signature.
    if host == ctx.cfg.public_ip && path.starts_with("/api/hooks/") {
        return panel(ctx, req, visitor).await;
    }

    let route = {
        let routes = ctx.routes.load();
        let found = routes.get(&host).or_else(|| routes.get(&format!("*.{}", host.split_once('.')?.1)));
        found.cloned()
    };
    let Some(route) = route else {
        return page(
            StatusCode::NOT_FOUND,
            "There is no site here",
            "The address works, but no site uses it. Check it for typing mistakes. If it is yours, add it to your app under Domains.",
        );
    };
    if entry == Entry::Http && route.https && ctx.certs.has(&host) {
        let q = req.uri().path_and_query().map_or("/", |p| p.as_str());
        return redirect(StatusCode::PERMANENT_REDIRECT, &format!("https://{host}{q}"));
    }
    match route.target {
        Target::Panel if entry == Entry::Https => panel(ctx, req, visitor).await,
        Target::Panel => page(
            StatusCode::SERVICE_UNAVAILABLE,
            "Certificate pending",
            "The panel opens here as soon as its certificate is ready.",
        ),
        Target::Gone => page(StatusCode::GONE, "This site was removed", "Its owner took it down, so there is nothing to see at this address any more."),
        Target::Redirect(to) => {
            let q = req.uri().path_and_query().map_or("/", |p| p.as_str());
            redirect(StatusCode::PERMANENT_REDIRECT, &format!("{to}{q}"))
        }
        Target::App(app) => {
            let ua = req
                .headers()
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if let Some(no) = refusal(&ctx.shield.check(ip, app.preset, req.method().as_str(), path, ua)) {
                return no;
            }
            let (path, agent) = (path.to_owned(), ua.to_owned());
            let text = |k: &str| req.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
            // Browsers say when they only fetch a page for a script, a frame or in advance.
            let page = req.method() == Method::GET && matches!(text("sec-fetch-dest").as_str(), "" | "document") && !text("sec-purpose").contains("prefetch");
            let (referrer, country) = (text("referer"), if visitor.direct { String::new() } else { text("cf-ipcountry") });
            let start = std::time::Instant::now();
            let r = forward(ctx, &app, req, &visitor, &host, entry == Entry::Https).await;
            let status = r.status().as_u16();
            ctx.shield.observe(ip, app.preset, &path, status);
            let kind = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
            ctx.stats.record(&Hit {
                app: &app.app_id,
                ip,
                host: &host,
                path: &path,
                agent: &agent,
                referrer: &referrer,
                country: &country,
                status,
                millis: start.elapsed().as_millis().try_into().unwrap_or(u32::MAX),
                page: page && (status == 304 || status < 300 && kind.starts_with("text/html")),
                endless: status == 101 || kind.starts_with("text/event-stream"),
            });
            r
        }
    }
}

const HOP_BY_HOP: [HeaderName; 6] = [
    header::CONNECTION,
    header::PROXY_AUTHENTICATE,
    header::PROXY_AUTHORIZATION,
    header::TE,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
];
fn strip_hop_by_hop(h: &mut HeaderMap) {
    let named: Vec<HeaderName> = h
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    for n in named.iter().chain(&HOP_BY_HOP) {
        h.remove(n);
    }
    h.remove("keep-alive");
}

async fn forward(
    ctx: &Ctx,
    app: &AppRoute,
    mut req: Request<Incoming>,
    visitor: &Visitor,
    host: &str,
    https: bool,
) -> Response<Body> {
    let guard = InFlight::new(&app.in_flight);
    let copy = app.copies.then(|| copies::Ask::new(host, &req)).flatten();
    let Some(addr) = app.addr else {
        return offline(ctx, app, copy.as_ref(), StatusCode::SERVICE_UNAVAILABLE, "This site is offline", "It is stopped or has not been published yet. If it is yours, start it in your panel.").await;
    };
    let upgrade = (req.version() == Version::HTTP_11 && req.method() == Method::GET)
        .then(|| req.headers().get(header::UPGRADE).cloned())
        .flatten();
    let inbound = upgrade.is_some().then(|| hyper::upgrade::on(&mut req));

    let path = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let Ok(uri) = format!("http://{addr}{path}").parse() else {
        return page(StatusCode::BAD_REQUEST, "This address is not valid", "Check it for typing mistakes.");
    };
    let (mut parts, body) = req.into_parts();
    parts.uri = uri;
    parts.version = Version::HTTP_11;
    let h = &mut parts.headers;
    strip_hop_by_hop(h);
    if let Some(u) = &upgrade {
        h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        h.insert(header::UPGRADE, u.clone());
    }
    // HTTP/2 may split cookies; HTTP/1.1 apps expect one header.
    if h.get_all(header::COOKIE).iter().count() > 1 {
        let all: Vec<_> = h.get_all(header::COOKIE).iter().map(HeaderValue::as_bytes).collect();
        if let Ok(v) = HeaderValue::from_bytes(&all.join(&b"; "[..])) {
            h.insert(header::COOKIE, v);
        }
    }
    net::drop_forged(h, visitor.direct);
    let ip = visitor.ip.to_string();
    for (name, value) in [
        ("host", host),
        ("x-forwarded-host", host),
        ("x-forwarded-proto", if https { "https" } else { "http" }),
        ("x-forwarded-for", &ip),
        ("x-real-ip", &ip),
    ] {
        if let Ok(v) = HeaderValue::from_str(value) {
            h.insert(HeaderName::from_static(name), v);
        }
    }

    let slot = copy.as_ref().and_then(|c| ctx.copies.due(&app.app_id, c));
    if slot.is_some() {
        // A compressed page could not get the note that it is a copy.
        h.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    }

    let mut res = match ctx.http.request(Request::from_parts(parts, Body::new(body))).await {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!("{} did not answer: {e}", app.app_id);
            return offline(ctx, app, copy.as_ref(), StatusCode::BAD_GATEWAY, "This site is not answering", "It may be starting or have a problem. If it is yours, its logs show more.").await;
        }
    };
    if res.status() == StatusCode::SWITCHING_PROTOCOLS
        && let Some(inbound) = inbound
    {
        let outbound = hyper::upgrade::on(&mut res);
        tokio::spawn(async move {
            let _guard = guard;
            if let (Ok(a), Ok(b)) = tokio::join!(inbound, outbound) {
                _ = tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b)).await;
            }
        });
        let (p, _) = res.into_parts();
        return Response::from_parts(p, Body::empty());
    }
    strip_hop_by_hop(res.headers_mut());
    let (mut p, b) = res.into_parts();
    p.version = Version::default();
    let copy = slot.zip(copy).and_then(|(s, c)| ctx.copies.writer(s, &app.app_id, &c, p.status, &p.headers));
    Response::from_parts(p, Body::new(Guarded { body: b, _guard: guard, sent: app.sent.clone(), copy }))
}
/// A saved copy of what was asked for, or else a page that says why there is none.
async fn offline(ctx: &Ctx, app: &AppRoute, ask: Option<&copies::Ask>, status: StatusCode, title: &str, text: &str) -> Response<Body> {
    if let Some(a) = ask
        && let Some(r) = ctx.copies.find(&app.app_id, a).await
    {
        return r;
    }
    page(status, title, text)
}

/// Waits until requests to a replaced container are finished.
pub async fn drain(counter: &AtomicUsize, limit: Duration) {
    let end = tokio::time::Instant::now() + limit;
    // Give requests that already picked the old route time to be counted.
    tokio::time::sleep(Duration::from_secs(1)).await;
    while counter.load(SeqCst) > 0 && tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub async fn can_connect(addr: SocketAddr) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}
