//! In-memory protection against spam, scanners and small floods. All tables
//! have a fixed maximum size, so an attack cannot exhaust the server's RAM.
use crate::net::Cidr;
use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    net::{IpAddr, Ipv6Addr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

const SHARDS: usize = 16;
const PER_SHARD: usize = 4096;
const MAX_CONNECTIONS: u32 = 128;
const FORGET: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Preset {
    Off,
    Standard,
    Strict,
}
impl Preset {
    pub fn parse(s: &str) -> Self {
        match s {
            "off" => Self::Off,
            "strict" => Self::Strict,
            _ => Self::Standard,
        }
    }
    /// (requests per second, burst) for all requests, then for form posts.
    fn limits(self) -> ((f32, f32), (f32, f32)) {
        match self {
            Self::Strict => ((15., 80.), (0.1, 5.)),
            _ => ((50., 300.), (0.3, 15.)),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Too fast. Seconds to wait.
    Slow(u64),
    Banned(u64),
    Blocked,
}

struct Entry {
    seen: Instant,
    all: f32,
    forms: f32,
    strikes: f32,
    bans: u8,
    until: Option<Instant>,
    reason: &'static str,
    connections: u32,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Lists {
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub block: Vec<String>,
    #[serde(default)]
    pub block_bad_bots: bool,
}
#[derive(Default)]
struct Rules {
    allow: Vec<Cidr>,
    block: Vec<Cidr>,
    bots: bool,
}

#[derive(Serialize)]
pub struct Ban {
    pub ip: String,
    pub reason: &'static str,
    pub seconds_left: u64,
}

pub struct Shield {
    shards: [Mutex<HashMap<IpAddr, Entry>>; SHARDS],
    hasher: RandomState,
    rules: ArcSwap<Rules>,
    pub limited: AtomicU64,
    pub blocked: AtomicU64,
    /// New bans that the security log does not know yet.
    fresh: Mutex<Vec<Banned>>,
}
/// (address, reason, seconds)
pub type Banned = (IpAddr, &'static str, u64);

pub struct Connection(Arc<Shield>, IpAddr);
impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(e) = self.0.shard(self.1).get_mut(&self.1) {
            e.connections = e.connections.saturating_sub(1);
        }
    }
}

/// One home connection usually owns a whole /64 of IPv6.
pub fn key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v) => Ipv6Addr::from_bits(v.to_bits() & (!0u128 << 64)).into(),
        v4 => v4,
    }
}

/// Never legitimate on a public site.
fn is_secret_file(path: &str) -> bool {
    path.split('/').any(|s| {
        matches!(s, ".git" | ".svn" | ".aws" | ".ssh" | ".DS_Store" | ".htpasswd")
            || s == ".env"
            || s.starts_with(".env.")
    })
}
/// Common probes. They count only when the app itself has no such page, so a
/// real WordPress site keeps working.
fn is_probe(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [
        "/wp-login.php", "/wp-admin", "/xmlrpc.php", "/wp-content", "/wp-includes", "/phpmyadmin",
        "/pma", "/cgi-bin", "/vendor/phpunit", "/actuator", "/boaform", "/owa/", "/hnap1",
        "/solr/", "/manager/html", "/_ignition", "/config.json", "/server-status", "/shell",
        "/setup.php", "/eval-stdin.php", "/telescope/requests",
    ]
    .iter()
    .any(|x| p.contains(x))
        || p.ends_with(".sql")
        || p.ends_with(".bak")
}
/// Pages of other software that the panel certainly does not have. Its own pages
/// are all below a few known names, such as /templates/phpmyadmin.
pub fn is_panel_probe(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    if ["/api/", "/apps/", "/databases/", "/templates/", "/settings/", "/assets/"].iter().any(|x| p.starts_with(x)) {
        return is_secret_file(path);
    }
    is_secret_file(path)
        || is_probe(path)
        || [".php", ".asp", ".aspx", ".jsp", ".cgi", ".sql", ".bak", ".env", ".yml", ".zip", ".tar.gz"].iter().any(|x| p.ends_with(x))
}
fn is_form(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [
        "login", "signin", "sign-in", "signup", "sign-up", "register", "password", "contact",
        "comment", "subscribe", "newsletter", "otp",
    ]
    .iter()
    .any(|x| p.contains(x))
}
fn is_bad_bot(ua: &str) -> bool {
    let u = ua.to_ascii_lowercase();
    [
        "ahrefsbot", "semrushbot", "mj12bot", "dotbot", "petalbot", "bytespider", "blexbot",
        "dataforseobot", "masscan", "zgrab", "nikto", "sqlmap", "nuclei", "wpscan",
    ]
    .iter()
    .any(|x| u.contains(x))
}

impl Shield {
    pub fn new() -> Self {
        Self {
            shards: Default::default(),
            hasher: RandomState::new(),
            rules: ArcSwap::default(),
            limited: AtomicU64::new(0),
            blocked: AtomicU64::new(0),
            fresh: Mutex::default(),
        }
    }
    pub fn take_fresh(&self) -> Vec<Banned> {
        std::mem::take(&mut *self.fresh.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn set_lists(&self, l: &Lists) {
        let p = |v: &[String]| v.iter().filter_map(|s| Cidr::parse(s)).collect();
        self.rules.store(Arc::new(Rules {
            allow: p(&l.allow),
            block: p(&l.block),
            bots: l.block_bad_bots,
        }));
    }

    fn shard(&self, k: IpAddr) -> std::sync::MutexGuard<'_, HashMap<IpAddr, Entry>> {
        self.shards[self.hasher.hash_one(k) as usize % SHARDS]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn with<T>(&self, ip: IpAddr, f: impl FnOnce(&mut Entry) -> T) -> T {
        let k = key(ip);
        let mut s = self.shard(k);
        if s.len() >= PER_SHARD && !s.contains_key(&k) {
            let now = Instant::now();
            s.retain(|_, e| {
                e.connections > 0
                    || e.until.is_some_and(|u| u > now)
                    || (e.bans > 0 && e.seen.elapsed() < FORGET)
                    || e.seen.elapsed() < Duration::from_secs(30)
            });
            // Still full: forget arbitrary quarter rather than grow.
            if s.len() >= PER_SHARD {
                let drop: Vec<_> = s.keys().take(PER_SHARD / 4).copied().collect();
                for k in drop {
                    s.remove(&k);
                }
            }
        }
        f(s.entry(k).or_insert_with(|| Entry {
            seen: Instant::now(),
            all: 80.,
            forms: 5.,
            strikes: 0.,
            bans: 0,
            until: None,
            reason: "",
            connections: 0,
        }))
    }

    /// Like `with`, and notes when this leads to a ban.
    fn judge<T>(&self, ip: IpAddr, f: impl FnOnce(&mut Entry) -> T) -> T {
        let (out, ban) = self.with(ip, |e| {
            let before = e.until;
            let out = f(e);
            (out, e.until.filter(|_| e.until != before).map(|u| (ip, e.reason, u.duration_since(Instant::now()).as_secs() + 1)))
        });
        if let Some(b) = ban {
            let mut fresh = self.fresh.lock().unwrap_or_else(|e| e.into_inner());
            if fresh.len() < 500 {
                fresh.push(b);
            }
        }
        out
    }

    fn strike(e: &mut Entry, weight: f32, reason: &'static str) {
        e.strikes += weight;
        if e.strikes >= 10. {
            // 10 minutes, then 20, 40... up to a day.
            let secs = (600u64 << e.bans.min(8)).min(86400);
            e.bans = e.bans.saturating_add(1);
            e.strikes = 0.;
            e.until = Some(Instant::now() + Duration::from_secs(secs));
            e.reason = reason;
        }
    }

    pub fn check(&self, ip: IpAddr, preset: Preset, method: &str, path: &str, ua: &str) -> Verdict {
        let v = self.evaluate(ip, preset, method, path, ua);
        match v {
            Verdict::Allow => {}
            Verdict::Slow(_) => _ = self.limited.fetch_add(1, Relaxed),
            _ => _ = self.blocked.fetch_add(1, Relaxed),
        }
        v
    }

    fn evaluate(&self, ip: IpAddr, preset: Preset, method: &str, path: &str, ua: &str) -> Verdict {
        let rules = self.rules.load();
        if rules.allow.iter().any(|c| c.contains(ip)) {
            return Verdict::Allow;
        }
        if rules.block.iter().any(|c| c.contains(ip)) {
            return Verdict::Blocked;
        }
        if preset == Preset::Off {
            return Verdict::Allow;
        }
        if rules.bots && is_bad_bot(ua) {
            return Verdict::Blocked;
        }
        let ((rate, burst), (form_rate, form_burst)) = preset.limits();
        let post = method == "POST" && is_form(path);
        self.judge(ip, |e| {
            let now = Instant::now();
            if let Some(u) = e.until {
                if u > now {
                    return Verdict::Banned((u - now).as_secs() + 1);
                }
                e.until = None;
            }
            let dt = now.duration_since(e.seen).as_secs_f32();
            if dt > FORGET.as_secs_f32() {
                e.bans = 0;
            }
            e.seen = now;
            e.all = (e.all + dt * rate).min(burst);
            e.forms = (e.forms + dt * form_rate).min(form_burst);
            e.strikes = (e.strikes - dt / 60.).max(0.);
            if is_secret_file(path) {
                Self::strike(e, 3.5, "looking for secret files");
                return Verdict::Blocked;
            }
            if e.all < 1. {
                Self::strike(e, 0.05, "too many requests");
                return Verdict::Slow(1);
            }
            e.all -= 1.;
            if post {
                if e.forms < 1. {
                    Self::strike(e, 0.5, "form spam");
                    return Verdict::Slow((1. / form_rate).ceil() as u64);
                }
                e.forms -= 1.;
            }
            Verdict::Allow
        })
    }

    /// Called with the app's answer, to recognise scanners.
    pub fn observe(&self, ip: IpAddr, preset: Preset, path: &str, status: u16) {
        if preset != Preset::Off && matches!(status, 403 | 404) && is_probe(path) {
            self.judge(ip, |e| Self::strike(e, 2.5, "scanning for vulnerabilities"));
        }
    }
    /// Somebody asked the panel for a page of other software.
    pub fn probed(&self, ip: IpAddr) {
        let rules = self.rules.load();
        if !ip.is_loopback() && !rules.allow.iter().any(|c| c.contains(ip)) {
            self.judge(ip, |e| Self::strike(e, 3.5, "scanning for vulnerabilities"));
        }
    }

    /// A signed-in person was too fast: let them go on, and hold nothing against
    /// others who share their address.
    pub fn trust(&self, ip: IpAddr) {
        self.with(ip, |e| (e.all, e.strikes) = (80., 0.));
    }

    /// Admits a TCP connection, or None when this address holds too many.
    pub fn connect(self: &Arc<Self>, ip: IpAddr) -> Option<Connection> {
        if ip.is_loopback() {
            return Some(Connection(self.clone(), ip));
        }
        self.with(ip, |e| {
            (e.connections < MAX_CONNECTIONS).then(|| e.connections += 1)
        })?;
        Some(Connection(self.clone(), key(ip)))
    }

    pub fn bans(&self) -> Vec<Ban> {
        let now = Instant::now();
        let rules = self.rules.load();
        let mut out = vec![];
        for s in &self.shards {
            let s = s.lock().unwrap_or_else(|e| e.into_inner());
            out.extend(s.iter().filter_map(|(ip, e)| {
                let left = e.until?.checked_duration_since(now)?;
                if rules.allow.iter().any(|c| c.contains(*ip)) {
                    return None;
                }
                Some(Ban {
                    ip: ip.to_string(),
                    reason: e.reason,
                    seconds_left: left.as_secs(),
                })
            }));
        }
        out.sort_by_key(|b| std::cmp::Reverse(b.seconds_left));
        out.truncate(500);
        out
    }
    pub fn unban(&self, ip: IpAddr) {
        self.with(ip, |e| {
            e.until = None;
            e.bans = 0;
            e.strikes = 0.;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }
    #[test]
    fn floods_are_limited_then_banned() {
        let s = Shield::new();
        let a = ip("1.1.1.1");
        let allowed = (0..200)
            .filter(|_| s.check(a, Preset::Strict, "GET", "/", "") == Verdict::Allow)
            .count();
        assert!((80..95).contains(&allowed), "{allowed}");
        for _ in 0..400 {
            s.check(a, Preset::Strict, "GET", "/", "");
        }
        assert!(matches!(s.check(a, Preset::Strict, "GET", "/", ""), Verdict::Banned(_)));
        assert_eq!(s.check(ip("2.2.2.2"), Preset::Strict, "GET", "/", ""), Verdict::Allow);
        assert_eq!(s.bans().len(), 1);
        s.unban(a);
        assert!(s.bans().is_empty());
    }
    #[test]
    fn scanners_are_banned_but_real_wordpress_is_not() {
        let s = Shield::new();
        for _ in 0..4 {
            s.observe(ip("3.3.3.3"), Preset::Standard, "/wp-login.php", 200);
            s.observe(ip("4.4.4.4"), Preset::Standard, "/wp-login.php", 404);
        }
        let c = |i| s.check(ip(i), Preset::Standard, "GET", "/", "");
        assert_eq!(c("3.3.3.3"), Verdict::Allow);
        assert!(matches!(c("4.4.4.4"), Verdict::Banned(_)));
        assert_eq!(s.check(ip("5.5.5.5"), Preset::Standard, "GET", "/.env", ""), Verdict::Blocked);
        assert_eq!(s.check(ip("5.5.5.5"), Preset::Standard, "GET", "/.well-known/x", ""), Verdict::Allow);
    }
    #[test]
    fn the_panel_knows_its_own_pages() {
        for p in ["/wp-login.php", "/.env", "/.git/config", "/index.php", "/phpmyadmin/", "/apps/.env", "/backup.sql"] {
            assert!(is_panel_probe(p), "{p}");
        }
        for p in ["/", "/apps/1/logs", "/templates/phpmyadmin", "/settings/security", "/api/apps/1/env", "/api/templates/wordpress", "/favicon.svg", "/robots.txt", "/invite", "/mcp"] {
            assert!(!is_panel_probe(p), "{p}");
        }
    }
    #[test]
    fn new_bans_are_told_once() {
        let s = Shield::new();
        (0..4).for_each(|_| s.probed(ip("3.3.3.3")));
        let b = s.take_fresh();
        assert!(b.len() == 1 && b[0].0 == ip("3.3.3.3") && b[0].2 >= 599, "{b:?}");
        s.check(ip("3.3.3.3"), Preset::Standard, "GET", "/", "");
        assert!(s.take_fresh().is_empty());
        (0..9).for_each(|_| s.probed(ip("127.0.0.1")));
        assert!(s.bans().len() == 1);
    }
    #[test]
    fn form_spam_is_slowed_but_api_posts_are_not() {
        let s = Shield::new();
        let hits = |p: &str, i| {
            (0..30)
                .filter(|_| s.check(ip(i), Preset::Standard, "POST", p, "") == Verdict::Allow)
                .count()
        };
        assert!(hits("/contact", "6.6.6.6") < 16);
        assert_eq!(hits("/api/graphql", "7.7.7.7"), 30);
    }
    #[test]
    fn memory_is_bounded() {
        let s = Shield::new();
        for i in 0..200_000u32 {
            s.check(IpAddr::V4((0x0b00_0000 + i).into()), Preset::Standard, "GET", "/", "");
        }
        let n: usize = s.shards.iter().map(|m| m.lock().unwrap().len()).sum();
        assert!(n <= SHARDS * PER_SHARD);
    }
    #[test]
    fn lists_and_connections() {
        let s = Arc::new(Shield::new());
        s.set_lists(&Lists {
            allow: vec!["9.0.0.0/8".into()],
            block: vec!["8.8.8.8".into()],
            block_bad_bots: true,
        });
        assert_eq!(s.check(ip("8.8.8.8"), Preset::Off, "GET", "/", ""), Verdict::Blocked);
        assert_eq!(s.check(ip("9.1.1.1"), Preset::Strict, "GET", "/.env", ""), Verdict::Allow);
        assert_eq!(s.check(ip("7.1.1.1"), Preset::Standard, "GET", "/", "AhrefsBot/7"), Verdict::Blocked);
        let held: Vec<_> = (0..200).filter_map(|_| s.connect(ip("6.1.1.1"))).collect();
        assert_eq!(held.len(), MAX_CONNECTIONS as usize);
        drop(held);
        assert!(s.connect(ip("6.1.1.1")).is_some());
    }
}
