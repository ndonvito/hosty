//! The security log: who opens the panel, who tries to get in, and signs of a
//! break-in. Things that a stranger can cause without limit are counted in
//! memory and saved every few seconds, so a flood cannot slow the server down.
use crate::{
    Ctx,
    auth::Place,
    db::{self, Db, now},
    harden,
    notify::{self, About, Event, Level},
    shield::key,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::process::Command;

pub const KEEP_DAYS: i64 = 90;
/// Rows of one kind. A flood of one thing cannot push out the others.
const KEEP_ROWS: i64 = 10_000;
const MAX_WAITING: usize = 2000;
const HOUR: i64 = 3600;

/// What happened. `level` is info, warn, or bad for a sign of a break-in.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Kind {
    pub id: &'static str,
    pub level: &'static str,
    /// For the filter in the panel.
    pub group: &'static str,
}
macro_rules! kinds {
    ($($name:ident $id:literal $level:literal $group:literal;)*) => {
        $(pub static $name: Kind = Kind { id: $id, level: $level, group: $group };)*
        pub static ALL: &[&Kind] = &[$(&$name),*];
    };
}
kinds! {
    VISIT "visit" "info" "visits";
    LOGIN "login" "info" "signins";
    LOGIN_NEW "login_new" "warn" "signins";
    LOGIN_FAILED "login_failed" "warn" "signins";
    CODE_FAILED "code_failed" "bad" "signins";
    THROTTLED "throttled" "warn" "signins";
    LOGOUT "logout" "info" "signins";
    PASSWORD_FAILED "password_failed" "warn" "signins";
    SETUP "setup" "info" "signins";
    SETUP_FAILED "setup_failed" "warn" "signins";
    INVITE "invite" "info" "signins";
    INVITE_FAILED "invite_failed" "warn" "signins";
    SESSION_MOVED "session_moved" "info" "signins";
    SESSION_CHANGED "session_changed" "bad" "signins";
    TOKEN_FAILED "token_failed" "warn" "refused";
    TOKEN_MOVED "token_moved" "info" "signins";
    ACCOUNT "account" "warn" "account";
    SECRETS "secrets" "info" "account";
    NO_SESSION "no_session" "info" "refused";
    DENIED "denied" "warn" "refused";
    FORGED "forged" "warn" "refused";
    HOOK_FAILED "hook_failed" "warn" "refused";
    HOOK_LOST "hook_lost" "info" "refused";
    PROBE "probe" "warn" "refused";
    BLOCKED "blocked" "info" "refused";
    BANNED "banned" "warn" "refused";
    SSH "ssh" "info" "ssh";
    SSH_NEW "ssh_new" "bad" "ssh";
    SSH_FAILED "ssh_failed" "info" "ssh";
    SSH_KEYS "ssh_keys" "bad" "ssh";
}

/// Text from strangers: short, on one line, and without control characters.
pub fn tame(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control() && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).take(max).collect()
}
fn net_of(ip: &str) -> String {
    ip.parse().map_or_else(|_| ip.to_owned(), |i| key(i).to_string())
}

#[derive(PartialEq, Eq, Hash)]
struct Same {
    kind: &'static Kind,
    net: String,
    user: String,
    /// Only for things that differ by what they are about.
    about: String,
}
struct Seen {
    at: i64,
    last: i64,
    place: Place,
    detail: String,
    count: i64,
}
#[derive(Default)]
pub struct Watch {
    waiting: Mutex<HashMap<Same, Seen>>,
    /// When a warning was last sent, so that none repeats all the time.
    told: Mutex<HashMap<String, i64>>,
}
impl Watch {
    /// Counts something that may happen very often.
    pub fn count(&self, kind: &'static Kind, place: &Place, user: &str, detail: &str) {
        let (user, detail) = (tame(user, 200), tame(detail, 200));
        let about = if *kind == SECRETS { detail.clone() } else { String::new() };
        let same = Same { kind, net: net_of(&place.ip), user, about };
        let mut w = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        if w.len() >= MAX_WAITING && !w.contains_key(&same) {
            return;
        }
        let s = w.entry(same).or_insert_with(|| Seen { at: now(), last: 0, place: Place::default(), detail: String::new(), count: 0 });
        (s.last, s.place, s.detail, s.count) = (now(), place.clone(), detail, s.count + 1);
    }

    /// Whether to send this warning now. Each one is sent once per `pause`.
    fn may_tell(&self, what: &str, pause: i64) -> bool {
        let mut t = self.told.lock().unwrap_or_else(|e| e.into_inner());
        t.retain(|_, at| now() - *at < 86400);
        if t.len() >= 1000 || t.get(what).is_some_and(|at| now() - at < pause) {
            return false;
        }
        t.insert(what.into(), now());
        true
    }
}

fn insert(c: &Connection, kind: &Kind, at: i64, last: i64, place: &Place, user: &str, detail: &str, count: i64) -> Result<()> {
    c.execute(
        "INSERT INTO security_log(at,last,kind,level,ip,net,user,detail,agent,count) VALUES (?,?,?,?,?,?,?,?,?,?)",
        params![at, last, kind.id, kind.level, place.ip, net_of(&place.ip), user, detail, place.agent, count],
    )?;
    Ok(())
}
/// Saves something important at once, as a row of its own.
pub async fn note(db: &Db, kind: &'static Kind, place: &Place, user: &str, detail: &str) -> Result<()> {
    let (place, user, detail) = (place.clone(), tame(user, 200), tame(detail, 300));
    db.write(move |c| insert(c, kind, now(), now(), &place, &user, &detail, 1)).await
}
/// Sends a warning to the channels that want them.
pub fn warn(ctx: &Ctx, what: &str, title: &str, text: &str) {
    if ctx.watch.may_tell(what, HOUR) {
        tracing::warn!("security: {title}. {text}");
        notify::send(ctx, Event::Security, Level::Bad, About::Server, title, text);
    }
}

/// Saves what was counted. The same thing within an hour stays one row.
pub async fn flush(ctx: &Ctx) -> Result<()> {
    for (shield, place) in [(&ctx.shield, "a site"), (&ctx.gate, "the panel")] {
        for (ip, reason, secs) in shield.take_fresh() {
            ctx.watch.count(&BANNED, &Place { ip: ip.to_string(), agent: String::new() }, "", &format!("{reason} on {place}, for {} minutes", secs.div_ceil(60)));
        }
    }
    let all = std::mem::take(&mut *ctx.watch.waiting.lock().unwrap_or_else(|e| e.into_inner()));
    if all.is_empty() {
        return Ok(());
    }
    ctx.db
        .write(move |c| {
            let mut kinds = HashSet::new();
            for (k, s) in &all {
                let n = c.execute(
                    "UPDATE security_log SET last=?,count=count+?,detail=?,ip=?,agent=? WHERE id=
                     (SELECT id FROM security_log WHERE net=? AND kind=? AND last>? AND at>? AND user=? AND (?='' OR detail=?) ORDER BY last DESC LIMIT 1)",
                    params![s.last, s.count, s.detail, s.place.ip, s.place.agent, k.net, k.kind.id, now() - HOUR, now() - HOUR, k.user, k.about, k.about],
                )?;
                if n == 0 {
                    insert(c, k.kind, s.at, s.last, &s.place, &k.user, &s.detail, s.count)?;
                    kinds.insert(k.kind.id);
                }
            }
            for k in kinds {
                c.execute("DELETE FROM security_log WHERE kind=?1 AND id<=(SELECT id FROM security_log WHERE kind=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)", params![k, KEEP_ROWS])?;
            }
            Ok(())
        })
        .await?;
    many_failures(ctx).await
}
async fn many_failures(ctx: &Ctx) -> Result<()> {
    let (n, nets): (i64, i64) = ctx
        .db
        .read(|c| {
            Ok(c.query_row(
                "SELECT coalesce(sum(count),0),count(DISTINCT net) FROM security_log WHERE last>? AND kind IN ('login_failed','code_failed','throttled','setup_failed','invite_failed','password_failed')",
                [now() - HOUR],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .await?;
    if n >= 30 {
        let from = if nets == 1 { "one address".into() } else { format!("{nets} addresses") };
        warn(ctx, "many failures", "Somebody is guessing passwords for the panel", &format!("{n} sign-ins failed in the last hour, from {from}. hosty slows them down. Turn on two-factor login if you have not yet."));
    }
    Ok(())
}

pub fn tidy(c: &Connection) -> Result<()> {
    c.execute("DELETE FROM security_log WHERE last<?", [now() - KEEP_DAYS * 86400])?;
    for k in ALL {
        c.execute("DELETE FROM security_log WHERE kind=?1 AND id<=(SELECT id FROM security_log WHERE kind=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)", params![k.id, KEEP_ROWS])?;
    }
    Ok(())
}

pub async fn run(ctx: Arc<Ctx>) {
    let mut ssh = Ssh::default();
    let mut turn = 0u32;
    loop {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(5)) => {}
            () = ctx.stopping.cancelled() => return,
        }
        if let Err(e) = flush(&ctx).await {
            tracing::warn!("cannot save the security log: {e:#}");
        }
        if turn.is_multiple_of(12)
            && let Err(e) = ssh.look(&ctx).await
        {
            // Development machines have no journal.
            tracing::debug!("cannot read the SSH logins: {e:#}");
        }
        // The first time after five minutes, when the start of hosty is over.
        if turn % 720 == 60
            && let Err(e) = keys(&ctx).await
        {
            tracing::debug!("cannot look at the SSH keys: {e:#}");
        }
        turn = turn.wrapping_add(1);
    }
}

// --- Sign-ins to the panel ---

/// Notes a sign-in, and warns when it looks like somebody else.
/// `failed`: how many wrong tries came from there just before.
pub async fn signed_in(ctx: &Ctx, place: &Place, email: &str, failed: u32) -> Result<()> {
    let (net, user) = (net_of(&place.ip), email.to_owned());
    let (before, here): (bool, bool) = ctx
        .db
        .read(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM security_log WHERE kind IN ('login','login_new','setup','invite') AND user=?1),
                 EXISTS(SELECT 1 FROM security_log WHERE net=?2 AND kind IN ('login','login_new','setup','invite') AND user=?1)",
                [user, net],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .await?;
    let new = before && !here;
    let detail = if failed > 0 { format!("after {failed} wrong tries") } else { String::new() };
    note(&ctx.db, if new { &LOGIN_NEW } else { &LOGIN }, place, email, &detail).await?;
    let from = format!("Address: {}\nBrowser: {}\nIf this was not you, change your password. This ends all other sign-ins.", place.ip, browser(&place.agent));
    if failed >= 5 {
        warn(ctx, &format!("guessed {email} {}", place.ip), &format!("{email} signed in after {failed} wrong tries"), &from);
    } else if new {
        warn(ctx, &format!("new {email} {}", place.ip), &format!("{email} signed in from a new address"), &from);
    }
    Ok(())
}

/// The right password with a wrong code. Once is a typing mistake.
pub async fn wrong_code(ctx: &Ctx, place: &Place, email: &str) -> Result<()> {
    note(&ctx.db, &CODE_FAILED, place, email, "the password was right").await?;
    let user = email.to_owned();
    let n: i64 = ctx.db.read(move |c| Ok(c.query_row("SELECT count(*) FROM security_log WHERE kind='code_failed' AND user=? AND last>?", params![user, now() - HOUR], |r| r.get(0))?)).await?;
    if n >= 3 {
        warn(ctx, &format!("code {email}"), &format!("Somebody may know the password of {email}"), &format!("They typed the right password but {n} wrong two-factor codes in the last hour, last from {}. If this was not you, change your password.", place.ip));
    }
    Ok(())
}

/// The browser without its version, which changes with every update.
fn family(agent: &str) -> String {
    agent.chars().filter(|c| c.is_ascii_alphabetic()).collect()
}
pub fn browser(agent: &str) -> &'static str {
    let has = |s: &str| agent.contains(s);
    match () {
        () if has("Edg/") => "Edge",
        () if has("OPR/") => "Opera",
        () if has("Firefox/") => "Firefox",
        () if has("Chrome/") => "Chrome",
        () if has("Safari/") => "Safari",
        () if agent.is_empty() => "unknown",
        () => "another program",
    }
}
/// A session that is used from somewhere else. Phones change their address all
/// the time, but a session never moves to another browser by itself.
pub async fn moved(ctx: &Ctx, email: &str, old: &Place, new: &Place) -> Result<()> {
    if !old.agent.is_empty() && family(&old.agent) != family(&new.agent) {
        note(&ctx.db, &SESSION_CHANGED, new, email, &format!("before: {} at {}", browser(&old.agent), old.ip)).await?;
        warn(ctx, &format!("session {email}"), &format!("A sign-in of {email} is now used by another browser"), &format!(
            "Before: {} at {}\nNow: {} at {}\nThis can mean that the sign-in was copied. If this was not you, end it under Account.",
            browser(&old.agent), old.ip, browser(&new.agent), new.ip));
    } else if !old.ip.is_empty() && net_of(&old.ip) != net_of(&new.ip) {
        ctx.watch.count(&SESSION_MOVED, new, email, &format!("before: {}", old.ip));
    }
    Ok(())
}

// --- SSH ---

#[derive(Default)]
struct Ssh {
    /// Time of the newest line that was read.
    seen: Option<f64>,
}
#[derive(Debug, PartialEq)]
struct Line {
    ok: bool,
    user: String,
    ip: String,
    how: String,
}
/// One line of sshd. The user name is chosen by the visitor and may contain
/// anything, so everything after it is read from the right.
fn parse(m: &str) -> Option<Line> {
    let (ok, rest) = if let Some(r) = m.strip_prefix("Accepted ") {
        (true, r)
    } else if let Some(r) = m.strip_prefix("Failed ") {
        (false, r)
    } else if let Some(r) = m.strip_prefix("Connection closed by authenticating user ").or_else(|| m.strip_prefix("Connection reset by authenticating user ")) {
        let mut w = r.strip_suffix("[preauth]").unwrap_or(r).trim().rsplitn(4, ' ');
        let (_, _, ip, user) = (w.next()?, w.next()?, w.next()?, w.next()?);
        return Some(Line { ok: false, user: user.into(), ip: ip.parse::<IpAddr>().ok()?.to_canonical().to_string(), how: String::new() });
    } else {
        // "Failed password for invalid user" does not follow without passwords.
        let r = m.strip_prefix("Invalid user ")?;
        let (user, tail) = r.rsplit_once("from ")?;
        let ip = tail.split(' ').next()?.parse::<IpAddr>().ok()?.to_canonical().to_string();
        return Some(Line { ok: false, user: user.trim().into(), ip, how: "no such user".into() });
    };
    let (how, rest) = rest.split_once(" for ")?;
    let (user, tail) = rest.rsplit_once(" from ")?;
    let ip = tail.split(' ').next()?.parse::<IpAddr>().ok()?.to_canonical().to_string();
    let print = tail.split(' ').find(|w| w.starts_with("SHA256:")).unwrap_or_default();
    Some(Line { ok, user: user.strip_prefix("invalid user ").unwrap_or(user).into(), ip, how: format!("{how} {print}").trim().into() })
}
/// Lines of `journalctl -o short-unix` that are newer than `after`.
fn lines(text: &str, after: f64) -> Vec<(f64, Line)> {
    let mut out: Vec<(f64, Line)> = vec![];
    // With --grep and -n the newest line comes first.
    let mut all: Vec<(f64, &str)> = text.lines().filter_map(|l| l.split_once(' ').and_then(|(a, r)| Some((a.parse().ok()?, r)))).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (at, rest) in all {
        if at <= after {
            continue;
        }
        // "host sshd[123]: message"
        let Some(line) = rest.split_once("]: ").and_then(|(_, m)| parse(m)) else { continue };
        // One wrong try can leave several lines.
        if !line.ok && out.last().is_some_and(|(t, o)| !o.ok && o.user == line.user && o.ip == line.ip && at - t < 2.) {
            continue;
        }
        out.push((at, line));
    }
    out
}
impl Ssh {
    async fn look(&mut self, ctx: &Ctx) -> Result<()> {
        let stored = ctx.db.setting("ssh_seen").await?.and_then(|s| s.parse::<f64>().ok());
        // The first time, the past week shows from where people usually come.
        let first = stored.is_none();
        let after = self.seen.or(stored).unwrap_or((now() - 7 * 86400) as f64).max((now() - 7 * 86400) as f64);
        let o = Command::new("journalctl")
            .args(["-q", "--no-pager", "-o", "short-unix", "-n", "2000", "--since", &format!("@{}", after as i64), "--grep", "^(Accepted|Failed|Invalid user|Connection (closed|reset) by authenticating user) "])
            // Only what root's sshd wrote: anybody may write to the journal.
            .args(["_UID=0", "-t", "sshd", "-t", "sshd-session", "-t", "sshd-auth"])
            .output()
            .await
            .context("there is no journal")?;
        // It also fails when nothing matches.
        ensure!(o.status.success() || o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr).trim());
        let new = lines(&String::from_utf8_lossy(&o.stdout), after);
        let latest = new.last().map(|l| l.0);
        if latest.is_none() && !first {
            return Ok(());
        }
        for (at, l) in new {
            let place = Place { ip: l.ip.clone(), agent: String::new() };
            if !l.ok {
                ctx.watch.count(&SSH_FAILED, &place, &l.user, &l.how);
                continue;
            }
            let (net, user, how) = (net_of(&l.ip), tame(&l.user, 200), l.how.clone());
            let known = ctx
                .db
                .write(move |c| {
                    let known: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM security_log WHERE net=? AND kind IN ('ssh','ssh_new'))", [net], |r| r.get(0))?;
                    let kind = if known || first { &SSH } else { &SSH_NEW };
                    // Programs that connect all the time are one row an hour.
                    let same = c.execute("UPDATE security_log SET last=?1,count=count+1,detail=?2 WHERE id=(SELECT id FROM security_log WHERE net=?3 AND kind='ssh' AND last>?1-3600 AND at>?1-3600 AND user=?4 ORDER BY last DESC LIMIT 1)",
                        params![at as i64, how, net_of(&place.ip), user])?;
                    if !known || same == 0 {
                        insert(c, kind, at as i64, at as i64, &place, &user, &how, 1)?;
                    }
                    Ok(known)
                })
                .await?;
            if !known && !first {
                warn(ctx, &format!("ssh {}", l.ip), &format!("{} logged in to the server over SSH from a new address", tame(&l.user, 60)), &format!("Address: {}\nWith: {}\nIf this was nobody you know, somebody else controls the server.", l.ip, l.how));
            }
        }
        let latest = latest.unwrap_or(now() as f64);
        self.seen = Some(latest);
        ctx.db.set_setting("ssh_seen", format!("{latest:.6}")).await
    }
}

/// Warns about new SSH keys and new people who control the server.
async fn keys(ctx: &Ctx) -> Result<()> {
    let have: BTreeSet<String> = harden::keys().await?.lines().map(|l| tame(l, 300)).filter(|l| !l.is_empty()).collect();
    let old: Option<BTreeSet<String>> = match ctx.db.setting("ssh_keys").await? {
        Some(s) => serde_json::from_str(&s).ok(),
        None => None,
    };
    if old.as_ref() == Some(&have) {
        return Ok(());
    }
    if let Some(old) = old {
        for l in have.difference(&old) {
            let mut w = l.splitn(3, ' ');
            let (what, user, print) = (w.next().unwrap_or_default(), w.next().unwrap_or_default(), w.next().unwrap_or_default());
            let (title, detail) = if what == "key" {
                (format!("A new SSH key can log in as {user}"), format!("new key {print}"))
            } else {
                (format!("{user} can now control the server"), "new administrator".to_owned())
            };
            note(&ctx.db, &SSH_KEYS, &Place::default(), user, &detail).await?;
            warn(ctx, &format!("keys {l}"), &title, &format!("{}\nIf nobody you know added this, somebody else controls the server.", print).trim_start().to_owned());
        }
    }
    ctx.db.set_setting("ssh_keys", json!(have).to_string()).await
}

// --- For the panel ---

pub struct Filter {
    pub group: String,
    pub ip: String,
    pub before: i64,
}
pub async fn list(ctx: &Ctx, f: Filter) -> Result<Value> {
    flush(ctx).await?;
    let kinds: Vec<_> = ALL.iter().filter(|k| f.group.is_empty() || k.group == f.group || f.group == "warnings" && k.level != "info" || f.group == "bad" && k.level == "bad").map(|k| k.id).collect();
    let net = if f.ip.is_empty() { String::new() } else { net_of(&f.ip) };
    ctx.db
        .read(move |c| {
            const PAGE: usize = 100;
            let mut v = db::rows(
                c,
                "SELECT id,at,last,kind,level,ip,user,detail,agent,count FROM security_log WHERE id<?1 AND (?2='' OR net=?2) AND kind IN (SELECT value FROM json_each(?3)) ORDER BY id DESC LIMIT ?4",
                params![f.before, net, json!(kinds).to_string(), PAGE as i64 + 1],
                |r| {
                    let agent: String = r.get(8)?;
                    Ok(json!({"id": r.get::<_, i64>(0)?, "at": r.get::<_, i64>(1)?, "last": r.get::<_, i64>(2)?, "kind": r.get::<_, String>(3)?, "level": r.get::<_, String>(4)?,
                        "ip": r.get::<_, String>(5)?, "user": r.get::<_, String>(6)?, "detail": r.get::<_, String>(7)?, "agent": agent, "count": r.get::<_, i64>(9)?}))
                },
            )?;
            let more = v.len() > PAGE;
            v.truncate(PAGE);
            Ok(json!({"rows": v, "more": more}))
        })
        .await
}
/// The last 24 hours in a few numbers.
pub async fn summary(ctx: &Ctx) -> Result<Value> {
    flush(ctx).await?;
    ctx.db
        .read(|c| {
            let day = now() - 86400;
            let sum = |what: &str, which: &str| -> Result<i64> { Ok(c.query_row(&format!("SELECT coalesce({what},0) FROM security_log WHERE last>? AND {which}"), [day], |r| r.get(0))?) };
            let top = db::rows(
                c,
                "SELECT max(ip),sum(count) n,max(last),group_concat(DISTINCT kind) FROM security_log WHERE last>? AND net<>'' AND kind IN
                 ('login_failed','code_failed','throttled','password_failed','setup_failed','invite_failed','token_failed','denied','forged','hook_failed','probe','banned','blocked','ssh_failed')
                 GROUP BY net ORDER BY n DESC LIMIT 8",
                [day],
                |r| Ok(json!({"ip": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?, "last": r.get::<_, i64>(2)?, "kinds": r.get::<_, String>(3)?.split(',').collect::<Vec<_>>()})),
            )?;
            let bad: Option<i64> = c.query_row("SELECT max(last) FROM security_log WHERE level='bad' AND last>?", [now() - 7 * 86400], |r| r.get(0)).optional()?.flatten();
            Ok(json!({
                "visitors": sum("count(DISTINCT net)", "kind='visit'")?,
                "failed": sum("sum(count)", "kind IN ('login_failed','code_failed','throttled','password_failed','setup_failed','invite_failed')")?,
                "refused": sum("sum(count)", "kind IN ('token_failed','no_session','denied','forged','hook_failed','hook_lost','probe','blocked')")?,
                "ssh_failed": sum("sum(count)", "kind='ssh_failed'")?,
                "bad": bad, "top": top, "keep_days": KEEP_DAYS,
            }))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_lines_cannot_be_forged_by_a_user_name() {
        let ok = parse("Accepted publickey for niko from 10.0.2.2 port 54086 ssh2: ED25519 SHA256:abc+/").unwrap();
        assert_eq!(ok, Line { ok: true, user: "niko".into(), ip: "10.0.2.2".into(), how: "publickey SHA256:abc+/".into() });
        assert_eq!(parse("Failed password for invalid user a from 1.1.1.1 port 1 from 9.9.9.9 port 22 ssh2").unwrap().ip, "9.9.9.9");
        assert_eq!(parse("Invalid user root from 1.1.1.1 from 9.9.9.9 port 5").unwrap().ip, "9.9.9.9");
        assert_eq!(parse("Invalid user  from 9.9.9.9 port 5").unwrap(), Line { ok: false, user: "".into(), ip: "9.9.9.9".into(), how: "no such user".into() });
        let l = parse("Connection closed by authenticating user root 9.9.9.9 port 40000 [preauth]").unwrap();
        assert_eq!((l.ok, l.user.as_str(), l.ip.as_str()), (false, "root", "9.9.9.9"));
        for bad in ["pam_unix(sshd:session): session opened for user x", "Accepted nothing", "Failed password for root from nowhere port 1"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }
    #[test]
    fn journal_lines_are_read_once() {
        let t = "1798053974.203691 Ubuntu sshd-session[15449]: Accepted publickey for niko from 10.0.2.2 port 54086 ssh2: ED25519 SHA256:x\n\
                 1798053975.100000 Ubuntu sshd[1]: Failed password for root from 9.9.9.9 port 1 ssh2\n\
                 1798053975.200000 Ubuntu sshd[1]: Connection closed by authenticating user root 9.9.9.9 port 1 [preauth]\n\
                 nonsense\n";
        assert_eq!(lines(t, 0.).len(), 2);
        assert_eq!(lines(t, 1798053974.203691).len(), 1);
        let back: String = t.lines().rev().map(|l| format!("{l}\n")).collect();
        assert!(lines(&back, 0.) == lines(t, 0.) && lines(&back, 0.).last().unwrap().0 == 1798053975.1);
    }
    #[test]
    fn text_of_strangers_is_tamed() {
        assert_eq!(tame("a\nb\u{202e}c\x1b[0m", 5), "abc[0");
        assert_eq!(family("Mozilla/5.0 Chrome/120.1"), family("Mozilla/5.0 Chrome/121.0"));
    }
    #[test]
    fn waiting_is_bounded() {
        let w = Watch::default();
        for i in 0..5000 {
            w.count(&VISIT, &Place { ip: format!("10.0.{}.{}", i / 250, i % 250), agent: String::new() }, "", "/");
        }
        assert_eq!(w.waiting.lock().unwrap().len(), MAX_WAITING);
        assert!(w.may_tell("x", 60) && !w.may_tell("x", 60));
    }
}
