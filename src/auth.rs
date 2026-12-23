use crate::{crypto, db::now, shield::key};
use anyhow::{Result, anyhow};
use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{SaltString, rand_core::OsRng},
};
use hmac::{Hmac, Mac};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

pub const SESSION_DAYS: i64 = 30;
/// A session that nobody uses ends earlier.
pub const IDLE_DAYS: i64 = 14;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Deployer,
    Admin,
}
impl Role {
    pub fn parse(s: &str) -> Self {
        match s {
            "admin" => Self::Admin,
            "deployer" => Self::Deployer,
            _ => Self::Viewer,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct User {
    pub id: String,
    pub email: String,
    pub role: Role,
    pub totp: bool,
    /// The only projects this person may see. None means all.
    pub projects: Option<Vec<String>>,
    /// Projects this person may delete. Admins may delete all.
    pub owns: Vec<String>,
}
impl User {
    pub fn may_see(&self, project: &str) -> bool {
        self.projects.as_ref().is_none_or(|p| p.iter().any(|x| x == project))
    }
    /// Whether they may delete this project, or an app or database in it.
    pub fn may_delete(&self, project: &str) -> bool {
        self.role == Role::Admin || self.role == Role::Deployer && self.may_see(project) && self.owns.iter().any(|x| x == project)
    }
}

pub fn hash_password(p: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(p.as_bytes(), &salt)
        .map_err(|e| anyhow!("cannot hash password: {e}"))?
        .to_string())
}
pub fn verify_password(p: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .is_ok_and(|h| Argon2::default().verify_password(p.as_bytes(), &h).is_ok())
}

/// Where somebody is: their address and browser.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Place {
    pub ip: String,
    pub agent: String,
}
pub fn create_session(c: &Connection, user: &str, from: &Place) -> Result<String> {
    let t = crypto::token();
    c.execute("DELETE FROM sessions WHERE expires_at<? OR last_seen<?", [now(), now() - IDLE_DAYS * 86400])?;
    c.execute(
        "INSERT INTO sessions(token_hash,user_id,created_at,expires_at,ip,agent,last_seen) VALUES (?1,?2,?3,?4,?5,?6,?3)",
        params![crypto::sha256_hex(&t), user, now(), now() + SESSION_DAYS * 86400, from.ip, from.agent],
    )?;
    Ok(t)
}
pub struct Session {
    pub user: User,
    /// Where it was last used, and when.
    pub place: Place,
    pub last_seen: i64,
}
pub fn session(c: &Connection, token: &str) -> Result<Option<Session>> {
    Ok(c.query_row(
        "SELECT u.id,u.email,u.role,u.totp_secret IS NOT NULL,CASE WHEN u.role<>'admin' AND u.all_projects=0
         THEN (SELECT json_group_array(project_id) FROM user_projects WHERE user_id=u.id) END,
         (SELECT json_group_array(project_id) FROM project_owners WHERE user_id=u.id),s.ip,s.agent,s.last_seen FROM sessions s JOIN users u ON u.id=s.user_id
         WHERE s.token_hash=? AND s.expires_at>? AND s.last_seen>?",
        params![crypto::sha256_hex(token), now(), now() - IDLE_DAYS * 86400],
        |r| {
            let user = User {
                id: r.get(0)?,
                email: r.get(1)?,
                role: Role::parse(&r.get::<_, String>(2)?),
                totp: r.get(3)?,
                // Anything unreadable means no project, never all of them.
                projects: r.get::<_, Option<String>>(4)?.map(|p| serde_json::from_str(&p).unwrap_or_default()),
                owns: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
            };
            Ok(Session { user, place: Place { ip: r.get(6)?, agent: r.get(7)? }, last_seen: r.get(8)? })
        },
    )
    .optional()?)
}

// --- TOTP (RFC 6238, SHA-1, 6 digits, 30 seconds) ---

fn totp_at(secret: &[u8], step: u64) -> u32 {
    let mut m = Hmac::<sha1::Sha1>::new_from_slice(secret).expect("any key length works");
    m.update(&step.to_be_bytes());
    let h = m.finalize().into_bytes();
    let o = (h[19] & 15) as usize;
    (u32::from_be_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]) & 0x7fff_ffff) % 1_000_000
}
/// Returns the matched time step. The caller stores it so a code works once.
pub fn verify_totp(secret_b32: &str, code: &str, last_step: i64) -> Option<i64> {
    let secret = base32_decode(secret_b32)?;
    let code: u32 = code
        .trim()
        .parse()
        .ok()
        .filter(|_| code.trim().len() == 6)?;
    let step = now() / 30;
    (step - 1..=step + 1).find(|s| *s > last_step && totp_at(&secret, *s as u64) == code)
}
#[cfg(test)]
pub fn totp_now(secret_b32: &str) -> String {
    format!("{:06}", totp_at(&base32_decode(secret_b32).unwrap(), now() as u64 / 30))
}
const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
pub fn new_totp_secret() -> String {
    // 32 base32 characters are 160 bits.
    let mut raw = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rng(), &mut raw);
    raw.iter().map(|b| B32[(b & 31) as usize] as char).collect()
}
fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let (mut acc, mut bits, mut out) = (0u32, 0, vec![]);
    for ch in s.bytes() {
        acc = (acc << 5) | B32.iter().position(|b| *b == ch.to_ascii_uppercase())? as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Slows password guessing: 5 tries per address, then a wait that doubles up
/// to 15 minutes. It is keyed on the address only, so an attacker cannot lock
/// the owner out of their own account. fail2ban adds a firewall ban on top.
#[derive(Default)]
pub struct LoginGuard(Mutex<HashMap<IpAddr, Tries>>);
struct Tries {
    n: u32,
    at: Instant,
    /// The account they were for, or None when there were several.
    who: Option<String>,
}

const FREE_TRIES: u32 = 5;
const FORGET: Duration = Duration::from_secs(3600);
impl LoginGuard {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<IpAddr, Tries>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Call before looking at the password. The try counts at once, so many
    /// guesses at the same moment cannot slip through together. Otherwise
    /// returns the seconds to wait.
    pub fn attempt(&self, ip: IpAddr, who: &str) -> Result<(), u64> {
        let who = who.trim().to_lowercase();
        let mut m = self.map();
        if m.len() >= 4096 && !m.contains_key(&key(ip)) {
            m.retain(|_, t| t.at.elapsed() < Duration::from_secs(900));
            if m.len() >= 4096 {
                m.clear();
            }
        }
        let t = m.entry(key(ip)).or_insert_with(|| Tries { n: 0, at: Instant::now(), who: Some(who.clone()) });
        if t.n == 0 || t.at.elapsed() >= FORGET {
            *t = Tries { n: 0, at: Instant::now(), who: Some(who.clone()) };
        }
        if t.n >= FREE_TRIES {
            let wait = Duration::from_secs((15u64 << (t.n - FREE_TRIES).min(6)).min(900));
            if let Some(left) = wait.checked_sub(t.at.elapsed()) {
                return Err(left.as_secs() + 1);
            }
        }
        if t.who.as_ref() != Some(&who) {
            t.who = None;
        }
        (t.n, t.at) = (t.n + 1, Instant::now());
        Ok(())
    }
    /// The last try was no guess after all.
    pub fn undo(&self, ip: IpAddr) {
        if let Some(t) = self.map().get_mut(&key(ip)) {
            t.n = t.n.saturating_sub(1);
        }
    }
    /// Forgets the tries, but only if all were for this account: otherwise
    /// anybody with an account could guess the password of another one forever.
    /// Returns how many wrong ones came before.
    pub fn succeeded(&self, ip: IpAddr) -> u32 {
        let mut m = self.map();
        let Some(t) = m.get_mut(&key(ip)) else { return 0 };
        t.n = t.n.saturating_sub(1);
        let before = t.n;
        if t.who.is_some() {
            m.remove(&key(ip));
        }
        before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn totp_matches_rfc6238_and_blocks_replay() {
        assert_eq!(totp_at(b"12345678901234567890", 59 / 30), 287082);
        assert_eq!(totp_at(b"12345678901234567890", 1111111109 / 30), 81804);
        let s = new_totp_secret();
        let step = now() / 30;
        let code = format!("{:06}", totp_at(&base32_decode(&s).unwrap(), step as u64));
        let used = verify_totp(&s, &code, 0).unwrap();
        assert!(verify_totp(&s, &code, used).is_none());
        assert!(verify_totp(&s, "12", 0).is_none());
    }
    #[test]
    fn passwords() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!verify_password("x", "garbage"));
    }
    #[test]
    fn login_guard_locks_and_clears() {
        let g = LoginGuard::default();
        let ip = "1.2.3.4".parse().unwrap();
        for _ in 0..5 {
            assert!(g.attempt(ip, "a@b.co").is_ok());
        }
        assert!(g.attempt(ip, "a@b.co").is_err());
        assert!(g.attempt("9.9.9.9".parse().unwrap(), "a@b.co").is_ok());
        // One customer usually holds a whole /64 of IPv6 addresses.
        for i in 1..=5 {
            assert!(g.attempt(format!("2001:db8::{i}").parse().unwrap(), "a@b.co").is_ok());
        }
        assert!(g.attempt("2001:db8::ffff".parse().unwrap(), "a@b.co").is_err());
        assert!(g.attempt("2001:db8:0:1::1".parse().unwrap(), "a@b.co").is_ok());
    }
    #[test]
    fn an_own_account_does_not_help_to_guess_another_password() {
        let g = LoginGuard::default();
        let ip = "1.2.3.4".parse().unwrap();
        for _ in 0..4 {
            g.attempt(ip, "admin@b.co").unwrap();
        }
        g.attempt(ip, "viewer@b.co").unwrap();
        assert_eq!(g.succeeded(ip), 4);
        g.attempt(ip, "admin@b.co").unwrap();
        assert!(g.attempt(ip, "admin@b.co").is_err());
        // The owner's own typing mistakes are forgotten.
        let ip = "4.3.2.1".parse().unwrap();
        for _ in 0..4 {
            g.attempt(ip, "me@b.co").unwrap();
        }
        g.attempt(ip, "ME@b.co ").unwrap();
        g.succeeded(ip);
        for _ in 0..5 {
            assert!(g.attempt(ip, "me@b.co").is_ok());
        }
    }
}
