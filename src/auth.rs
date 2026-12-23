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

pub fn create_session(c: &Connection, user: &str) -> Result<String> {
    let t = crypto::token();
    c.execute("DELETE FROM sessions WHERE expires_at<?", [now()])?;
    c.execute(
        "INSERT INTO sessions VALUES (?,?,?,?)",
        params![
            crypto::sha256_hex(&t),
            user,
            now(),
            now() + SESSION_DAYS * 86400
        ],
    )?;
    Ok(t)
}
pub fn session_user(c: &Connection, token: &str) -> Result<Option<User>> {
    Ok(c.query_row(
        "SELECT u.id,u.email,u.role,u.totp_secret IS NOT NULL,CASE WHEN u.role<>'admin' AND u.all_projects=0
         THEN (SELECT json_group_array(project_id) FROM user_projects WHERE user_id=u.id) END,
         (SELECT json_group_array(project_id) FROM project_owners WHERE user_id=u.id) FROM sessions s JOIN users u ON u.id=s.user_id
         WHERE s.token_hash=? AND s.expires_at>?",
        params![crypto::sha256_hex(token), now()],
        |r| {
            Ok(User {
                id: r.get(0)?,
                email: r.get(1)?,
                role: Role::parse(&r.get::<_, String>(2)?),
                totp: r.get(3)?,
                // Anything unreadable means no project, never all of them.
                projects: r.get::<_, Option<String>>(4)?.map(|p| serde_json::from_str(&p).unwrap_or_default()),
                owns: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
            })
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

/// Slows password guessing: 5 failures per address, then a wait that doubles up
/// to 15 minutes. It is keyed on the address only, so an attacker cannot lock
/// the owner out of their own account. fail2ban adds a firewall ban on top.
#[derive(Default)]
pub struct LoginGuard(Mutex<HashMap<IpAddr, (u32, Instant)>>);

const FREE_TRIES: u32 = 5;
impl LoginGuard {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<IpAddr, (u32, Instant)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn retry_after(&self, ip: IpAddr) -> Option<u64> {
        let (n, at) = *self.map().get(&key(ip))?;
        if n < FREE_TRIES {
            return None;
        }
        let wait = Duration::from_secs((15u64 << (n - FREE_TRIES).min(6)).min(900));
        Some(wait.checked_sub(at.elapsed())?.as_secs() + 1)
    }
    pub fn failed(&self, ip: IpAddr) {
        let mut m = self.map();
        if m.len() >= 4096 {
            m.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(900));
            if m.len() >= 4096 {
                m.clear();
            }
        }
        let e = m.entry(key(ip)).or_insert((0, Instant::now()));
        *e = (e.0 + 1, Instant::now());
    }
    pub fn succeeded(&self, ip: IpAddr) {
        self.map().remove(&key(ip));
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
        for _ in 0..4 {
            g.failed(ip);
        }
        assert!(g.retry_after(ip).is_none());
        g.failed(ip);
        assert!(g.retry_after(ip).is_some());
        assert!(g.retry_after("9.9.9.9".parse().unwrap()).is_none());
        g.succeeded(ip);
        assert!(g.retry_after(ip).is_none());
        // One customer usually holds a whole /64 of IPv6 addresses.
        for i in 1..=5 {
            g.failed(format!("2001:db8::{i}").parse().unwrap());
        }
        assert!(g.retry_after("2001:db8::ffff".parse().unwrap()).is_some());
        assert!(g.retry_after("2001:db8:0:1::1".parse().unwrap()).is_none());
    }
}
