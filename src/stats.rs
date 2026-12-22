//! Visitor statistics, measured by the proxy. Counted in memory, saved every
//! minute, and capped, so an attack cannot fill the memory or the disk.
//! Addresses are never stored: visitors are told apart by a hash whose salt
//! changes every day and is then forgotten.
use crate::{
    Ctx, crypto,
    db::{self, now},
};
use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

const DAY: i64 = 86400;
const KEEP_DAYS: i64 = 90;
/// Different values per app, day and list. The rest counts as "(other)".
const MAX_VALUES: usize = 300;
const MAX_SEEN: usize = 200_000;
const OTHER: &str = "(other)";
/// Upper ends of the response time groups, in milliseconds.
const LATENCY: [u32; 20] = [2, 5, 10, 20, 35, 50, 75, 100, 150, 200, 300, 500, 750, 1000, 1500, 2500, 5000, 10000, 30000, u32::MAX];

#[derive(Default)]
struct Hour {
    visitors: u32,
    views: u32,
    requests: u32,
    bots: u32,
    status: [u32; 4],
    latency: [u32; LATENCY.len()],
}
#[derive(Default)]
struct App {
    hours: HashMap<i64, Hour>,
    top: HashMap<(i64, &'static str, String), (u32, u64)>,
    sent: Arc<AtomicU64>,
}
#[derive(Default)]
struct Inner {
    day: i64,
    salt: String,
    apps: HashMap<String, App>,
    seen: HashSet<(String, i64)>,
    new: Vec<(String, i64)>,
}
#[derive(Default)]
pub struct Stats(Mutex<Inner>);

/// What the proxy knows about a request once the app has answered.
pub struct Hit<'a> {
    pub app: &'a str,
    pub ip: IpAddr,
    pub host: &'a str,
    pub path: &'a str,
    pub agent: &'a str,
    pub referrer: &'a str,
    pub country: &'a str,
    pub status: u16,
    pub millis: u32,
    /// A page a person opened, not an image, script or background request.
    pub page: bool,
    /// The response never ends by itself, such as a WebSocket or live updates.
    pub endless: bool,
}

pub fn is_bot(agent: &str) -> bool {
    let a = agent.to_ascii_lowercase();
    a.len() < 12
        || [
            "bot", "crawl", "spider", "slurp", "curl", "wget", "python", "http-client", "httpclient", "headless", "scan", "monitor", "preview", "facebookexternalhit",
            "java/", "okhttp", "axios", "node", "libwww", "scrapy", "uptime", "lighthouse", "feed",
        ]
        .iter()
        .any(|x| a.contains(x))
}
fn browser(a: &str) -> &'static str {
    let has = |s: &str| a.contains(s);
    if has("Edg/") || has("EdgA/") || has("EdgiOS/") {
        "Edge"
    } else if has("OPR/") || has("Opera") {
        "Opera"
    } else if has("SamsungBrowser") {
        "Samsung Internet"
    } else if has("Firefox/") || has("FxiOS/") {
        "Firefox"
    } else if has("Chrome/") || has("CriOS/") {
        "Chrome"
    } else if has("Safari/") {
        "Safari"
    } else {
        "Other"
    }
}
fn system(a: &str) -> &'static str {
    let has = |s: &str| a.contains(s);
    if has("iPhone") || has("iPad") {
        "iOS"
    } else if has("Android") {
        "Android"
    } else if has("Windows") {
        "Windows"
    } else if has("Mac OS X") {
        "macOS"
    } else if has("CrOS") {
        "ChromeOS"
    } else if has("Linux") {
        "Linux"
    } else {
        "Other"
    }
}
fn device(a: &str) -> &'static str {
    if a.contains("iPad") || a.contains("Tablet") || a.contains("Android") && !a.contains("Mobile") {
        "Tablet"
    } else if a.contains("Mobi") {
        "Phone"
    } else {
        "Computer"
    }
}
fn cut(s: &str, max: usize) -> String {
    s[..s.floor_char_boundary(max)].to_owned()
}

impl Stats {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Bytes sent by an app; the proxy adds to it while it streams.
    pub fn sent(&self, app: &str) -> Arc<AtomicU64> {
        self.lock().apps.entry(app.into()).or_default().sent.clone()
    }

    pub fn record(&self, h: &Hit) {
        self.record_at(h, now());
    }
    fn record_at(&self, h: &Hit, at: i64) {
        let bot = is_bot(h.agent);
        let (day, hour) = (at - at.rem_euclid(DAY), at - at.rem_euclid(3600));
        let mut all = self.lock();
        let all = &mut *all;
        let app = match all.apps.get_mut(h.app) {
            Some(a) => a,
            None => all.apps.entry(h.app.into()).or_default(),
        };
        let slot = app.hours.entry(hour).or_default();
        slot.requests += 1;
        slot.status[usize::from(h.status / 100).clamp(2, 5) - 2] += 1;
        if !h.endless {
            slot.latency[LATENCY.iter().position(|l| h.millis <= *l).unwrap_or(LATENCY.len() - 1)] += 1;
        }
        if bot {
            slot.bots += 1;
        }
        let path = cut(h.path, 200);
        if h.page && !bot {
            slot.views += 1;
            // Until the salt of the day is ready, for a moment around midnight, nobody is new.
            if all.day == day && all.seen.len() < MAX_SEEN {
                let d = Sha256::digest(format!("{}|{}|{}|{}", all.salt, h.app, h.ip, h.agent));
                let key = (h.app.to_owned(), i64::from_be_bytes(d[..8].try_into().unwrap_or_default()));
                if all.seen.insert(key.clone()) {
                    all.new.push(key);
                    slot.visitors += 1;
                    let referrer = url::Url::parse(h.referrer).ok().and_then(|u| Some(u.host_str()?.trim_start_matches("www.").to_owned()));
                    let referrer = match referrer {
                        Some(r) if r == h.host.trim_start_matches("www.") => None,
                        Some(r) => Some(cut(&r, 100)),
                        None => Some("Direct".to_owned()),
                    };
                    let country = Some(h.country).filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphanumeric()));
                    let lists = [
                        ("referrer", referrer),
                        ("country", country.map(Into::into)),
                        ("browser", Some(browser(h.agent).into())),
                        ("system", Some(system(h.agent).into())),
                        ("device", Some(device(h.agent).into())),
                    ];
                    for (kind, value) in lists {
                        if let Some(v) = value {
                            count(app, day, kind, v, 0);
                        }
                    }
                }
            }
            count(app, day, "page", path.clone(), 0);
        }
        if !h.endless && h.millis >= 20 {
            count(app, day, "slow", path.clone(), h.millis.into());
        }
        if h.status >= 500 || h.status == 404 && !bot {
            count(app, day, "error", format!("{} {path}", h.status), 0);
        }
    }

    /// Reads today's salt and visitors, so a restart does not count anyone twice.
    pub async fn load(&self, ctx: &Ctx) -> Result<()> {
        let day = now() - now().rem_euclid(DAY);
        let fresh = format!("{day}:{}", crypto::token());
        let (salt, seen) = ctx
            .db
            .write(move |c| {
                let stored = db::get_setting(c, "stats_salt")?.filter(|s| s.starts_with(&format!("{day}:")));
                if stored.is_none() {
                    db::set_setting(c, "stats_salt", &fresh)?;
                }
                c.execute("DELETE FROM stats_seen WHERE day<>?", [day])?;
                let seen = db::rows(c, "SELECT app_id,hash FROM stats_seen", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok((stored.unwrap_or(fresh), seen))
            })
            .await?;
        let mut all = self.lock();
        all.day = day;
        all.salt = salt;
        all.seen = seen.into_iter().collect();
        all.new.clear();
        Ok(())
    }

    /// Saves what was counted since the last time.
    pub async fn flush(&self, ctx: &Ctx) -> Result<()> {
        let day = now() - now().rem_euclid(DAY);
        let (apps, new, old_day) = {
            let mut all = self.lock();
            let apps: Vec<_> = all
                .apps
                .iter_mut()
                .map(|(id, a)| (id.clone(), std::mem::take(&mut a.hours), std::mem::take(&mut a.top), a.sent.swap(0, Relaxed)))
                .filter(|a| !a.1.is_empty() || a.3 > 0)
                .collect();
            (apps, std::mem::take(&mut all.new), all.day)
        };
        if !apps.is_empty() {
            ctx.db.write(move |c| save(c, apps, &new, old_day)).await?;
        }
        if old_day != day {
            self.load(ctx).await?;
        }
        Ok(())
    }
    pub fn forget(&self, app: &str) {
        self.lock().apps.remove(app);
    }
}

fn count(app: &mut App, day: i64, kind: &'static str, value: String, ms: u64) {
    let key = (day, kind, value);
    if !app.top.contains_key(&key) && app.top.len() >= 5 * MAX_VALUES {
        let e = app.top.entry((day, kind, OTHER.into())).or_default();
        *e = (e.0 + 1, e.1 + ms);
        return;
    }
    let e = app.top.entry(key).or_default();
    *e = (e.0 + 1, e.1 + ms);
}

type Taken = (String, HashMap<i64, Hour>, HashMap<(i64, &'static str, String), (u32, u64)>, u64);
fn save(c: &Connection, apps: Vec<Taken>, seen: &[(String, i64)], day: i64) -> Result<()> {
    for (app, mut hours, top, sent) in apps {
        if !c.query_row("SELECT EXISTS(SELECT 1 FROM apps WHERE id=?)", [&app], |r| r.get::<_, bool>(0))? {
            continue;
        }
        if sent > 0 && hours.is_empty() {
            hours.insert(now() - now().rem_euclid(3600), Hour::default());
        }
        let last = hours.keys().max().copied();
        for (hour, h) in hours {
            let stored: Option<String> = rusqlite::OptionalExtension::optional(c.query_row("SELECT latency FROM stats_hour WHERE app_id=? AND hour=?", params![app, hour], |r| r.get(0)))?;
            let before: Vec<u32> = stored.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            let latency: Vec<u32> = h.latency.iter().enumerate().map(|(i, n)| n + before.get(i).unwrap_or(&0)).collect();
            let bytes = if Some(hour) == last { sent } else { 0 };
            c.prepare_cached(
                "INSERT INTO stats_hour VALUES (?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT DO UPDATE SET visitors=visitors+excluded.visitors,
                 views=views+excluded.views,requests=requests+excluded.requests,bots=bots+excluded.bots,bytes=bytes+excluded.bytes,
                 s2=s2+excluded.s2,s3=s3+excluded.s3,s4=s4+excluded.s4,s5=s5+excluded.s5,latency=excluded.latency",
            )?
            .execute(params![app, hour, h.visitors, h.views, h.requests, h.bots, bytes as i64, h.status[0], h.status[1], h.status[2], h.status[3], serde_json::to_string(&latency)?])?;
        }
        let mut sizes: HashMap<(i64, &str), usize> = HashMap::new();
        for ((day, kind, value), (n, ms)) in top {
            let changed = c
                .prepare_cached("UPDATE stats_top SET count=count+?,ms=ms+? WHERE app_id=? AND day=? AND kind=? AND value=?")?
                .execute(params![n, ms as i64, app, day, kind, value])?;
            if changed == 1 {
                continue;
            }
            let size = match sizes.get_mut(&(day, kind)) {
                Some(s) => s,
                None => {
                    let s: i64 = c.query_row("SELECT count(*) FROM stats_top WHERE app_id=? AND day=? AND kind=?", params![app, day, kind], |r| r.get(0))?;
                    sizes.entry((day, kind)).or_insert(s as usize)
                }
            };
            let value = if *size >= MAX_VALUES { OTHER.to_owned() } else { value };
            *size += 1;
            c.prepare_cached("INSERT INTO stats_top VALUES (?,?,?,?,?,?) ON CONFLICT DO UPDATE SET count=count+excluded.count,ms=ms+excluded.ms")?
                .execute(params![app, day, kind, value, n, ms as i64])?;
        }
    }
    for (app, hash) in seen {
        c.prepare_cached("INSERT OR IGNORE INTO stats_seen VALUES (?,?,?)")?.execute(params![day, app, hash])?;
    }
    Ok(())
}
pub fn trim(c: &Connection) -> Result<()> {
    let old = now() - KEEP_DAYS * DAY;
    c.execute("DELETE FROM stats_hour WHERE hour<?", [old])?;
    c.execute("DELETE FROM stats_top WHERE day<?", [old])?;
    Ok(())
}

/// The response time that `part` of the requests stayed under.
fn percentile(latency: &[u64], part: f64) -> Option<u32> {
    let all: u64 = latency.iter().sum();
    if all == 0 {
        return None;
    }
    let want = all as f64 * part;
    let (mut sum, mut from) = (0., 0u32);
    for (n, to) in latency.iter().zip(LATENCY) {
        let n = *n as f64;
        if n > 0. && sum + n >= want {
            let to = to.min(60_000);
            return Some(from + (f64::from(to - from) * ((want - sum) / n)).round() as u32);
        }
        sum += n;
        from = to;
    }
    Some(from)
}

/// Totals, a timeline and lists for one app, or for the given apps together.
pub fn report(c: &Connection, apps: &[String], days: i64) -> Result<Value> {
    let days = days.clamp(1, KEEP_DAYS);
    let step = if days <= 2 { 3600 } else { DAY };
    let end = now() - now().rem_euclid(step) + step;
    let from = end - days * DAY;
    let ids = serde_json::to_string(apps)?;
    let one = "app_id IN (SELECT value FROM json_each(?1))";
    let empty = || json!({"visitors": 0, "views": 0, "requests": 0, "bots": 0, "bytes": 0, "s2": 0, "s3": 0, "s4": 0, "s5": 0});
    let mut line: Vec<Value> = (0..days * DAY / step).map(|i| { let mut e = empty(); e["at"] = json!(from + i * step); e }).collect();
    let (mut total, mut latency) = (empty(), vec![0u64; LATENCY.len()]);
    let names = ["visitors", "views", "requests", "bots", "bytes", "s2", "s3", "s4", "s5"];
    let rows = db::rows(c, &format!("SELECT hour,latency,{} FROM stats_hour WHERE {one} AND hour>=?2", names.join(",")), params![ids, from], |r| {
        let v: Vec<i64> = (0..names.len()).map(|i| r.get(i + 2)).collect::<rusqlite::Result<_>>()?;
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, v))
    })?;
    for (hour, l, v) in rows {
        for (i, n) in serde_json::from_str::<Vec<u64>>(&l).unwrap_or_default().into_iter().enumerate().take(latency.len()) {
            latency[i] += n;
        }
        let slot = line.get_mut(((hour - from) / step) as usize);
        for (name, n) in names.iter().zip(&v) {
            total[name] = json!(total[name].as_i64().unwrap_or(0) + n);
        }
        if let Some(s) = slot {
            for (name, n) in names.iter().zip(&v) {
                s[name] = json!(s[name].as_i64().unwrap_or(0) + n);
            }
        }
    }
    let before: (i64, i64) = c.query_row(
        &format!("SELECT coalesce(sum(visitors),0),coalesce(sum(views),0) FROM stats_hour WHERE {one} AND hour>=?2 AND hour<?3"),
        params![ids, from - days * DAY, from],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut lists = json!({});
    let first_day = from - from.rem_euclid(DAY);
    for kind in ["page", "referrer", "country", "browser", "system", "device", "error"] {
        lists[kind] = json!(db::rows(
            c,
            &format!("SELECT value,sum(count) n FROM stats_top WHERE {one} AND day>=?2 AND kind=?3 GROUP BY value ORDER BY n DESC,value LIMIT 10"),
            params![ids, first_day, kind],
            |r| Ok(json!({"name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?})),
        )?);
    }
    lists["slow"] = json!(db::rows(
        c,
        &format!("SELECT value,sum(count) n,sum(ms)/sum(count) avg FROM stats_top WHERE {one} AND day>=?2 AND kind='slow' AND value<>'{OTHER}' GROUP BY value HAVING n>=3 ORDER BY avg DESC LIMIT 10"),
        params![ids, first_day],
        |r| Ok(json!({"name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?, "ms": r.get::<_, i64>(2)?})),
    )?);
    let deploys = db::rows(
        c,
        &format!("SELECT finished_at,commit_msg,reason FROM deployments WHERE {one} AND status IN ('live','superseded') AND finished_at>=?2 ORDER BY finished_at DESC LIMIT 50"),
        params![ids, from],
        |r| Ok(json!({"at": r.get::<_, i64>(0)?, "message": r.get::<_, String>(1)?, "reason": r.get::<_, String>(2)?})),
    )?;
    Ok(json!({
        "step": step, "total": total, "before": {"visitors": before.0, "views": before.1}, "timeline": line, "lists": lists, "deploys": deploys,
        "latency": {"p50": percentile(&latency, 0.5), "p95": percentile(&latency, 0.95), "p99": percentile(&latency, 0.99)},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    const CHROME: &str = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
    #[test]
    fn agents() {
        assert_eq!((browser(CHROME), system(CHROME), device(CHROME)), ("Chrome", "Android", "Phone"));
        let safari = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
        assert_eq!((browser(safari), system(safari), device(safari)), ("Safari", "macOS", "Computer"));
        assert!(!is_bot(CHROME) && !is_bot(safari) && is_bot("curl/8.0") && is_bot("") && is_bot("Mozilla/5.0 (compatible; Googlebot/2.1)"));
    }
    #[test]
    fn percentiles() {
        let mut l = vec![0; LATENCY.len()];
        assert_eq!(percentile(&l, 0.5), None);
        l[2] = 90;
        l[13] = 10;
        assert!((5..=10).contains(&percentile(&l, 0.5).unwrap()));
        assert!((750..=1000).contains(&percentile(&l, 0.95).unwrap()));
    }
    #[test]
    fn counts_visitors_once_and_caps_lists() {
        let s = Stats::default();
        let day = now() - now().rem_euclid(DAY);
        s.lock().day = day;
        let ip = "192.0.2.1".parse().unwrap();
        for i in 0..5000 {
            let path = format!("/{i}");
            s.record_at(&Hit { app: "a", ip, host: "x.com", path: &path, agent: CHROME, referrer: "https://www.google.com/x", country: "PT", status: 200, millis: 1, page: true, endless: false }, day);
        }
        s.record_at(&Hit { app: "a", ip, host: "x.com", path: "/", agent: "curl/8", referrer: "", country: "", status: 503, millis: 1, page: true, endless: false }, day);
        let all = s.lock();
        let a = &all.apps["a"];
        let h = &a.hours[&day];
        assert_eq!((h.visitors, h.views, h.requests, h.bots, h.status), (1, 5000, 5001, 1, [5000, 0, 0, 1]));
        assert!(a.top.len() < 5 * MAX_VALUES + 10);
        assert_eq!(a.top[&(day, "referrer", "google.com".into())].0, 1);
    }
}
