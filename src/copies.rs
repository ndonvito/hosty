//! Copies of public pages, for visitors who come while an app does not answer.
//! hosty saves what passes through it anyway and never asks an app for more.
//!
//! A copy is shown to everybody, so only answers that everybody gets are saved:
//! the visitor sent no login and no cookies, and the app set none and did not
//! call the answer private.
use crate::{Ctx, crypto, db};
use anyhow::{Context, Result};
use axum::body::Body;
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode, Uri,
    header::{self, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAX_FILE: usize = 2 << 20;
const MAX_APP: u64 = 20 << 20;
const MAX_FILES: usize = 1000;
/// Room that saving copies leaves on the disk.
const SPARE_DISK: u64 = 1 << 30;
/// How long a copy counts as new.
const FRESH: Duration = Duration::from_secs(3600);
/// Kept with a copy, because browsers show it differently without them.
const HEADERS: [&str; 6] = ["content-type", "content-security-policy", "content-language", "access-control-allow-origin", "x-frame-options", "referrer-policy"];
/// Cookies of statistics and of Cloudflare. They change nothing about a page.
const HARMLESS: [&str; 9] = ["_ga", "_gid", "_gat", "_fbp", "_pk_", "_clck", "_clsk", "__cf", "cf_clearance"];
/// Parameters that only say where a visitor comes from.
const HARMLESS_QUERY: [&str; 5] = ["utm_", "fbclid", "gclid", "msclkid", "mc_"];

pub struct Copies {
    root: PathBuf,
    /// When something was last saved, by a number for its address.
    seen: Mutex<HashMap<String, Instant>>,
    /// Pages are held in memory while they are saved, so only a few at once.
    slots: Arc<Semaphore>,
    /// Held while files are written or cleared away.
    turn: Arc<Mutex<()>>,
}

#[derive(Serialize, Deserialize)]
struct Head {
    at: i64,
    headers: Vec<(String, String)>,
}

/// What a visitor asked for.
pub struct Ask {
    name: String,
    /// Without parameters that could change the answer.
    plain: bool,
    head: bool,
    /// Whether the answer to this visitor may be saved.
    public: bool,
}
impl Ask {
    pub fn new<B>(host: &str, req: &Request<B>) -> Option<Self> {
        let head = req.method() == Method::HEAD;
        (head || req.method() == Method::GET).then(|| Self {
            name: crypto::sha256_hex(&format!("{host}\n{}", req.uri().path())),
            plain: plain(req.uri()),
            head,
            public: !head && public(req.headers()),
        })
    }
}
fn plain(u: &Uri) -> bool {
    u.query().is_none_or(|q| q.split('&').all(|p| p.is_empty() || HARMLESS_QUERY.iter().any(|h| p.starts_with(h))))
}
fn public(h: &HeaderMap) -> bool {
    // A part of a file, or only the news that nothing changed, is no copy.
    // The Cloudflare header means that people have to log in there first.
    let private = [header::AUTHORIZATION, header::RANGE, header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE, header::UPGRADE, HeaderName::from_static("cf-access-jwt-assertion")];
    !private.iter().any(|k| h.contains_key(k))
        && h.get_all(header::COOKIE).iter().all(|c| c.to_str().is_ok_and(|c| c.split(';').all(|c| c.trim().is_empty() || HARMLESS.iter().any(|h| c.trim().starts_with(h)))))
}

/// Style sheets, scripts and fonts. Their parameters are versions, so one copy fits all.
fn code(kind: &str) -> bool {
    kind.starts_with("text/css") || kind.contains("javascript") || kind.starts_with("font/") || kind.contains("font-woff") || kind.contains("opentype") || kind.contains("ms-fontobject")
}
fn page(kind: &str) -> bool {
    kind.starts_with("text/html")
}
fn suits(status: StatusCode, h: &HeaderMap, plain: bool) -> bool {
    let get = |k: HeaderName| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let kind = get(header::CONTENT_TYPE);
    let control = get(header::CACHE_CONTROL);
    status == StatusCode::OK
        && !h.contains_key(header::SET_COOKIE)
        && matches!(get(header::CONTENT_ENCODING).as_str(), "" | "identity")
        && !control.contains("private")
        && !control.contains("no-store")
        && get(header::VARY).trim() != "*"
        && get(header::CONTENT_LENGTH).parse().unwrap_or(0) <= MAX_FILE
        && (code(&kind) || plain && (page(&kind) || kind.starts_with("image/")))
}

/// Collects an answer while it is sent, and saves it when it is complete.
pub struct Writer {
    to: PathBuf,
    head: Head,
    body: Vec<u8>,
    turn: Arc<Mutex<()>>,
    root: PathBuf,
    _slot: OwnedSemaphorePermit,
}
impl Writer {
    /// False when it became too long to keep.
    pub fn push(&mut self, data: &[u8]) -> bool {
        let fits = self.body.len() + data.len() <= MAX_FILE;
        if fits {
            self.body.extend_from_slice(data);
        }
        fits
    }
    pub fn finish(self) {
        if self.body.is_empty() {
            return;
        }
        tokio::task::spawn_blocking(move || {
            if let Err(e) = self.save() {
                tracing::warn!("cannot save a copy of a page: {e:#}");
            }
        });
    }
    fn save(&self) -> Result<()> {
        if crate::monitor::server(&self.root).disk.is_some_and(|(used, all)| all.saturating_sub(used) < SPARE_DISK) {
            return Ok(());
        }
        let _turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.to.parent().context("no folder")?;
        std::fs::create_dir_all(dir)?;
        let mut all = serde_json::to_vec(&self.head)?;
        all.push(b'\n');
        all.extend_from_slice(&self.body);
        let new = self.to.with_extension("new");
        std::fs::write(&new, all)?;
        std::fs::rename(&new, &self.to)?;
        trim(dir, MAX_APP, MAX_FILES)
    }
}
/// Deletes the oldest copies of an app when they take too much room.
fn trim(dir: &Path, size: u64, count: usize) -> Result<()> {
    let mut all: Vec<_> = std::fs::read_dir(dir)?.flatten().filter_map(|f| f.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), f.path())))).collect();
    let (mut n, mut sum) = (all.len(), all.iter().map(|f| f.1).sum::<u64>());
    if n <= count && sum <= size {
        return Ok(());
    }
    all.sort();
    for (_, len, path) in all {
        // Some room at once, so this is not needed after every page.
        if n <= count / 10 * 9 && sum <= size / 10 * 9 {
            break;
        }
        std::fs::remove_file(path)?;
        n -= 1;
        sum -= len;
    }
    Ok(())
}

impl Copies {
    pub fn new(data_dir: &Path) -> Self {
        Self { root: data_dir.join("copies"), seen: Mutex::default(), slots: Arc::new(Semaphore::new(4)), turn: Arc::default() }
    }
    /// Whether the answer to this request should be saved: now and then, one
    /// visitor's page also becomes the copy.
    pub fn due(&self, app: &str, ask: &Ask) -> Option<OwnedSemaphorePermit> {
        if !ask.public {
            return None;
        }
        let slot = self.slots.clone().try_acquire_owned().ok()?;
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let key = format!("{app}{}", &ask.name[..16]);
        if seen.get(&key).is_some_and(|t| t.elapsed() < FRESH) {
            return None;
        }
        if seen.len() >= 5000 {
            seen.clear();
        }
        seen.insert(key, Instant::now());
        Some(slot)
    }
    pub fn writer(&self, slot: OwnedSemaphorePermit, app: &str, ask: &Ask, status: StatusCode, h: &HeaderMap) -> Option<Writer> {
        suits(status, h, ask.plain).then(|| Writer {
            to: self.root.join(app).join(&ask.name),
            head: Head { at: db::now(), headers: HEADERS.iter().filter_map(|k| Some(((*k).to_owned(), h.get(*k)?.to_str().ok()?.to_owned()))).collect() },
            body: vec![],
            turn: self.turn.clone(),
            root: self.root.parent().unwrap_or(&self.root).to_owned(),
            _slot: slot,
        })
    }
    /// The copy for a visitor, if there is one.
    pub async fn find(&self, app: &str, ask: &Ask) -> Option<Response<Body>> {
        let all = tokio::fs::read(self.root.join(app).join(&ask.name)).await.ok()?;
        let end = all.iter().position(|b| *b == b'\n')?;
        let head: Head = serde_json::from_slice(&all[..end]).ok()?;
        let kind = head.headers.iter().find(|h| h.0 == "content-type").map_or("", |h| h.1.as_str()).to_ascii_lowercase();
        if !ask.plain && !code(&kind) {
            return None;
        }
        let mut body = all[end + 1..].to_vec();
        let mut r = Response::new(Body::empty());
        for (k, v) in &head.headers {
            if let (Ok(k), Ok(v)) = (k.parse::<HeaderName>(), HeaderValue::from_str(v)) {
                r.headers_mut().insert(k, v);
            }
        }
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if page(&kind) {
            // Search engines and monitors should know. Browsers show the page
            // all the same, but they would not use a style sheet with this.
            *r.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
            r.headers_mut().insert(header::RETRY_AFTER, 120.into());
            body.extend_from_slice(note(head.at).as_bytes());
        }
        if !ask.head {
            *r.body_mut() = Body::from(body);
        }
        Some(r)
    }
    pub async fn forget(&self, app: &str) {
        let (dir, turn, id) = (self.root.join(app), self.turn.clone(), app.to_owned());
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).retain(|k, _| !k.starts_with(&id));
        _ = tokio::task::spawn_blocking(move || {
            let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
            _ = std::fs::remove_dir_all(dir);
        })
        .await;
    }
    /// Removes what was still being saved when its app was deleted.
    pub async fn tidy(&self, ctx: &Ctx) -> Result<()> {
        let keep: HashSet<String> = ctx.db.read(|c| Ok(db::rows(c, "SELECT id FROM apps WHERE offline_copy=1", [], |r| r.get(0))?.into_iter().collect())).await?;
        let found: Vec<String> = std::fs::read_dir(&self.root).into_iter().flatten().flatten().filter_map(|f| f.file_name().into_string().ok()).collect();
        for app in found.iter().filter(|f| !keep.contains(*f)) {
            self.forget(app).await;
        }
        Ok(())
    }
}

/// Added at the end of a page. Browsers put it into the body.
fn note(at: i64) -> String {
    let (y, m, d) = crate::cron::date(at.div_euclid(86400));
    let month = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][m as usize - 1];
    format!(
        "\n<div role=\"status\" style=\"all:initial;position:fixed;z-index:2147483647;left:50%;bottom:16px;transform:translateX(-50%);box-sizing:border-box;width:max-content;max-width:calc(100% - 32px);padding:10px 16px;border-radius:10px;background:#18181b;color:#f3f3f5;font:14px/1.45 system-ui,sans-serif;box-shadow:0 4px 16px rgb(0 0 0/.35)\">This site is offline at the moment. You see a copy from {d} {month} {y}.</div>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ask(uri: &str, headers: &[(&'static str, &str)]) -> Ask {
        let mut r = Request::get(uri);
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        Ask::new("a.example.com", &r.body(()).unwrap()).unwrap()
    }
    #[test]
    fn only_what_everybody_sees_is_saved() {
        assert!(ask("/", &[]).public && ask("/", &[("cookie", "_ga=1; _ga_X=2")]).public);
        for (k, v) in [("cookie", "_ga=1; session=2"), ("authorization", "Basic x"), ("range", "bytes=0-1"), ("if-none-match", "x"), ("cf-access-jwt-assertion", "x")] {
            assert!(!ask("/", &[(k, v)]).public, "{k}");
        }
        assert!(Ask::new("a", &Request::post("/").body(()).unwrap()).is_none());
        let is = |headers: &[(&'static str, &str)], plain| {
            let h = headers.iter().map(|(k, v)| (HeaderName::from_static(k), HeaderValue::from_str(v).unwrap())).collect();
            suits(StatusCode::OK, &h, plain)
        };
        let html = ("content-type", "text/html; charset=utf-8");
        assert!(is(&[html], true) && is(&[html, ("cache-control", "max-age=0, must-revalidate")], true));
        assert!(!is(&[html], false), "parameters can choose the page");
        assert!(is(&[("content-type", "text/css")], false) && !is(&[("content-type", "image/png")], false));
        for bad in [("set-cookie", "a=b"), ("cache-control", "Private"), ("cache-control", "no-store"), ("content-encoding", "br"), ("vary", "*"), ("content-length", "99999999")] {
            assert!(!is(&[html, bad], true), "{bad:?}");
        }
        assert!(!is(&[("content-type", "application/json")], true));
        assert!(ask("/?utm_source=x&fbclid=1", &[]).plain && !ask("/?utm_source=x&id=1", &[]).plain);
        assert_eq!(ask("/a?utm_source=x", &[]).name, ask("/a", &[]).name);
    }
    #[test]
    fn the_oldest_copies_make_room() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..10u64 {
            let p = d.path().join(i.to_string());
            std::fs::write(&p, [0; 100]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1000 + i)).unwrap();
        }
        trim(d.path(), 1000, 10).unwrap();
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 10);
        trim(d.path(), 500, 10).unwrap();
        assert!(!d.path().join("5").exists() && d.path().join("6").exists() && d.path().join("9").exists());
    }
}
