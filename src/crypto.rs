use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use rand::{Rng, RngCore};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Encrypts secrets at rest. `context` binds a ciphertext to the place it is
/// stored, so an encrypted value cannot be moved to another row or field.
pub struct Crypto(XChaCha20Poly1305);

impl Crypto {
    pub fn new(key: &[u8; 32]) -> Self {
        Self(XChaCha20Poly1305::new(key.into()))
    }

    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut key = [0u8; 32];
            rand::rng().fill_bytes(&mut key);
            write_private(path, B64.encode(key).as_bytes())?;
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let key: [u8; 32] = B64
            .decode(raw.trim())?
            .try_into()
            .map_err(|_| anyhow!("{} is not a valid key", path.display()))?;
        Ok(Self::new(&key))
    }

    pub fn encrypt(&self, context: &str, plain: &str) -> String {
        let mut nonce = [0u8; 24];
        rand::rng().fill_bytes(&mut nonce);
        let payload = Payload {
            msg: plain.as_bytes(),
            aad: context.as_bytes(),
        };
        let mut out = nonce.to_vec();
        out.extend(
            self.0
                .encrypt(XNonce::from_slice(&nonce), payload)
                .expect("encryption cannot fail for in-memory data"),
        );
        B64.encode(out)
    }

    pub fn decrypt(&self, context: &str, data: &str) -> Result<String> {
        let raw = B64.decode(data)?;
        if raw.len() < 24 {
            bail!("encrypted value is too short");
        }
        let payload = Payload {
            msg: &raw[24..],
            aad: context.as_bytes(),
        };
        let plain = self
            .0
            .decrypt(XNonce::from_slice(&raw[..24]), payload)
            .map_err(|_| anyhow!("cannot decrypt {context}: was the master key changed?"))?;
        Ok(String::from_utf8(plain)?)
    }
}

/// Creates or replaces a file that only its owner can read.
pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

pub fn sha256_hex(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn random(alphabet: &[u8], len: usize) -> String {
    let mut r = rand::rng();
    (0..len)
        .map(|_| alphabet[r.random_range(0..alphabet.len())] as char)
        .collect()
}
/// Short identifier, safe in URLs, hostnames and Docker names.
pub fn id() -> String {
    random(b"abcdefghijkmnpqrstuvwxyz23456789", 12)
}
/// About 238 bits of randomness.
pub fn token() -> String {
    random(
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
        40,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_context_binding() {
        let c = Crypto::new(&[7; 32]);
        let e = c.encrypt("env:a:KEY", "sécret");
        assert_eq!(c.decrypt("env:a:KEY", &e).unwrap(), "sécret");
        assert!(c.decrypt("env:b:KEY", &e).is_err());
        assert!(Crypto::new(&[8; 32]).decrypt("env:a:KEY", &e).is_err());
        assert_ne!(e, c.encrypt("env:a:KEY", "sécret"));
    }
}
