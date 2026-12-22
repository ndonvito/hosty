//! TLS certificates: storage, selection by hostname, issuing and renewal.
use crate::{
    Ctx, cloudflare,
    db::{self, now},
    net,
    notify::{self, About, Event, Level},
};
use anyhow::{Context, Result, anyhow, bail};
use arc_swap::ArcSwap;
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
    NewOrder, OrderStatus, RetryPolicy,
};
use rusqlite::params;
use rustls::{
    crypto::ring::sign::any_supported_type,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::{ClientHello, ResolvesServerCert},
    sign::CertifiedKey,
};
use std::{collections::HashMap, sync::Arc, time::Duration};

#[derive(Debug)]
struct Cert {
    key: Arc<CertifiedKey>,
    /// When two thirds of the lifetime have passed.
    renew_at: i64,
    until: i64,
}

#[derive(Debug)]
pub struct CertStore {
    fallback: Arc<CertifiedKey>,
    by_host: ArcSwap<HashMap<String, Cert>>,
}

impl ResolvesServerCert for CertStore {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let certs = self.by_host.load();
        let found = hello.server_name().and_then(|n| {
            let n = n.to_ascii_lowercase();
            certs.get(&n).or_else(|| certs.get(&format!("*.{}", n.split_once('.')?.1)))
        });
        Some(found.map_or_else(|| self.fallback.clone(), |c| c.key.clone()))
    }
}

fn certified(cert: &str, key: &str) -> Result<(CertifiedKey, i64, i64)> {
    let chain: Vec<CertificateDer> =
        CertificateDer::pem_slice_iter(cert.as_bytes()).collect::<Result<_, _>>()?;
    let leaf = chain.first().context("the certificate file is empty")?;
    let (_, x) = x509_parser::parse_x509_certificate(leaf)?;
    let (from, to) = (x.validity().not_before.timestamp(), x.validity().not_after.timestamp());
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes())?;
    let ck = CertifiedKey::new(chain, any_supported_type(&key)?);
    ck.keys_match().context("the private key does not belong to this certificate")?;
    Ok((ck, from, to))
}

impl CertStore {
    pub fn new(public_ip: &str) -> Result<Self> {
        let c = rcgen::generate_simple_self_signed(vec![public_ip.into(), "localhost".into()])?;
        let (key, ..) = certified(&c.cert.pem(), &c.signing_key.serialize_pem())?;
        Ok(Self {
            fallback: Arc::new(key),
            by_host: ArcSwap::default(),
        })
    }
    pub fn has(&self, host: &str) -> bool {
        self.by_host.load().contains_key(host) || self.has_wildcard(host)
    }
    fn has_wildcard(&self, host: &str) -> bool {
        host.split_once('.').is_some_and(|(_, d)| self.by_host.load().contains_key(&format!("*.{d}")))
    }
    /// Fewer than ten days left.
    fn expires_soon(&self, host: &str) -> bool {
        self.by_host.load().get(host).is_some_and(|c| c.until < now() + 10 * 86400)
    }
    pub async fn reload(&self, ctx: &Ctx) -> Result<()> {
        let stored = ctx
            .db
            .read(|c| {
                db::rows(c, "SELECT host,cert_pem,key_pem FROM certs WHERE cert_pem<>''", [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })
            })
            .await?;
        let mut map = HashMap::new();
        for (host, cert, key) in stored {
            let parsed = ctx
                .crypto
                .decrypt(&format!("cert:{host}"), &key)
                .and_then(|k| certified(&cert, &k));
            match parsed {
                Ok((key, from, to)) if to > now() => {
                    map.insert(host, Cert { key: Arc::new(key), renew_at: from + (to - from) * 2 / 3, until: to });
                }
                Ok(_) => tracing::warn!("certificate for {host} has expired"),
                Err(e) => tracing::error!("cannot load certificate for {host}: {e:#}"),
            }
        }
        self.by_host.store(Arc::new(map));
        Ok(())
    }
}

/// Hostnames that should have a certificate.
async fn wanted(ctx: &Ctx) -> Result<Vec<String>> {
    ctx.db
        .read(|c| {
            db::rows(
                c,
                "SELECT host FROM domains WHERE https=1
                 UNION SELECT value FROM settings WHERE key='panel_domain' AND value<>''
                 EXCEPT SELECT host FROM certs WHERE retry_at>?",
                [now()],
                |r| r.get(0),
            )
        })
        .await
}

/// Issues and renews forever. Wakes every 10 minutes, or at once when a domain
/// changes.
pub async fn run(ctx: Arc<Ctx>) {
    loop {
        match wanted(&ctx).await {
            Ok(hosts) => {
                for host in hosts {
                    let due = ctx.certs.by_host.load().get(&host).is_none_or(|c| c.renew_at < now());
                    if due && !ctx.certs.has_wildcard(&host) {
                        issue_and_record(&ctx, &host).await;
                    }
                }
            }
            Err(e) => tracing::error!("cannot list domains: {e:#}"),
        }
        tokio::select! {
            () = ctx.cert_wake.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(600)) => {}
        }
    }
}

async fn issue_and_record(ctx: &Ctx, host: &str) {
    tracing::info!("requesting a certificate for {host}");
    // Cloudflare can prove control through DNS, which works for wildcards and
    // whatever the domain points to.
    let ready = match cloudflare::zone_of(ctx, host.trim_start_matches("*.")).await {
        Ok(Some(_)) => Ok(true),
        _ if host.starts_with("*.") => Err(anyhow!("a wildcard certificate needs the domain's Cloudflare account. Connect it in the settings.")),
        _ => check_dns(ctx, host).await.map(|()| false),
    };
    let result = match ready {
        // DNS is still wrong. Nothing was sent to Let's Encrypt, so try again soon.
        Err(e) => Err((e, false)),
        Ok(dns) => tokio::time::timeout(Duration::from_secs(240), issue(ctx, host, dns))
            .await
            .unwrap_or_else(|_| Err(anyhow!("the certificate authority did not answer in time")))
            .map_err(|e| (e, true)),
    };
    let h = host.to_owned();
    let saved = match result {
        Ok((cert, key)) => {
            let key = ctx.crypto.encrypt(&format!("cert:{host}"), &key);
            let until = certified_until(&cert);
            // GitHub should now call the panel's own domain.
            if ctx.db.setting("panel_domain").await.ok().flatten().as_deref() == Some(host)
                && let Err(e) = crate::git::update_hooks(ctx, &format!("https://{host}")).await
            {
                tracing::warn!("cannot update the GitHub webhook address: {e:#}");
            }
            ctx.db
                .write(move |c| {
                    c.execute(
                        "INSERT INTO certs(host,cert_pem,key_pem,not_after) VALUES (?,?,?,?)
                         ON CONFLICT(host) DO UPDATE SET cert_pem=excluded.cert_pem,key_pem=excluded.key_pem,
                         not_after=excluded.not_after,error='',failures=0,retry_at=0",
                        params![h, cert, key, until],
                    )?;
                    Ok(())
                })
                .await
        }
        Err((e, count)) => {
            tracing::warn!("certificate for {host} failed: {e:#}");
            let msg = format!("{e:#}");
            // A certificate that still works, but not for long.
            if ctx.certs.expires_soon(host) {
                notify::send(ctx, Event::Certificate, Level::Bad, About::Host(host.into()), &format!("The certificate of {host} cannot be renewed"), &msg);
            }
            ctx.db
                .write(move |c| {
                    c.execute(
                        "INSERT INTO certs(host) VALUES (?) ON CONFLICT DO NOTHING",
                        [&h],
                    )?;
                    // 10 min, 20, 40... up to a day, to respect rate limits.
                    c.execute(
                        "UPDATE certs SET error=?2, failures=failures+?3,
                         retry_at=?4 + CASE WHEN ?3=0 THEN 120 ELSE min(86400, 600 << min(failures,8)) END
                         WHERE host=?1",
                        params![h, msg, i64::from(count), now()],
                    )?;
                    Ok(())
                })
                .await
        }
    };
    if let Err(e) = saved {
        tracing::error!("cannot save certificate state: {e:#}");
    }
    if let Err(e) = ctx.certs.reload(ctx).await {
        tracing::error!("cannot reload certificates: {e:#}");
    }
}

fn certified_until(pem: &str) -> i64 {
    CertificateDer::from_pem_slice(pem.as_bytes())
        .ok()
        .and_then(|d| Some(x509_parser::parse_x509_certificate(&d).ok()?.1.validity().not_after.timestamp()))
        .unwrap_or(0)
}

#[derive(serde::Serialize)]
pub struct DnsState {
    pub ok: bool,
    pub cloudflare: bool,
    pub found: Vec<String>,
    pub expected: String,
}
pub async fn dns_state(ctx: &Ctx, host: &str) -> DnsState {
    let found: Vec<_> = tokio::net::lookup_host((host, 80))
        .await
        .map(|i| i.map(|a| net::canonical(a.ip())).collect())
        .unwrap_or_default();
    let cloudflare = !found.is_empty() && found.iter().all(|i| net::is_cloudflare(*i));
    let mut found: Vec<_> = found.iter().map(ToString::to_string).collect();
    found.sort();
    found.dedup();
    DnsState {
        ok: cloudflare || found.contains(&ctx.cfg.public_ip),
        cloudflare,
        found,
        expected: ctx.cfg.public_ip.clone(),
    }
}
async fn check_dns(ctx: &Ctx, host: &str) -> Result<()> {
    let d = dns_state(ctx, host).await;
    if d.ok {
        return Ok(());
    }
    if d.found.is_empty() {
        bail!("{host} has no DNS record yet. Add an A record pointing to {}.", d.expected);
    }
    bail!("{host} points to {} instead of {}.", d.found.join(", "), d.expected)
}

fn builder(ctx: &Ctx) -> Result<instant_acme::AccountBuilder> {
    Ok(match &ctx.cfg.acme_ca {
        Some(p) => Account::builder_with_root(p)?,
        None => Account::builder()?,
    })
}
async fn account(ctx: &Ctx) -> Result<Account> {
    // Staging and production accounts are separate.
    let stored = ctx.db.setting("acme_account").await?;
    if let Some(s) = stored.filter(|s| !s.is_empty()) {
        let v: serde_json::Value = serde_json::from_str(&ctx.crypto.decrypt("acme", &s)?)?;
        if v["directory"] == ctx.cfg.acme_directory.as_str() {
            let creds: AccountCredentials = serde_json::from_value(v["credentials"].clone())?;
            return Ok(builder(ctx)?.from_credentials(creds).await?);
        }
    }
    let (account, creds) = builder(ctx)?
        .create(
            &NewAccount {
                contact: &[],
                terms_of_service_agreed: true,
                only_return_existing: false,
            },
            ctx.cfg.acme_directory.clone(),
            None,
        )
        .await?;
    let v = serde_json::json!({"directory": ctx.cfg.acme_directory, "credentials": creds});
    ctx.db
        .set_setting("acme_account", ctx.crypto.encrypt("acme", &v.to_string()))
        .await?;
    Ok(account)
}

async fn issue(ctx: &Ctx, host: &str, dns: bool) -> Result<(String, String)> {
    let ids = [Identifier::Dns(host.into())];
    let mut order = match account(ctx).await?.new_order(&NewOrder::new(&ids)).await {
        // The authority no longer knows us, for example after a long time.
        Err(instant_acme::Error::Api(p)) if p.r#type.as_deref().is_some_and(|t| t.ends_with(":accountDoesNotExist")) => {
            ctx.db.set_setting("acme_account", String::new()).await?;
            account(ctx).await?.new_order(&NewOrder::new(&ids)).await?
        }
        r => r?,
    };
    let (mut tokens, mut proofs) = (vec![], vec![]);
    let result = async {
        let mut auths = order.authorizations();
        while let Some(a) = auths.next().await {
            let mut a = a?;
            if a.status == AuthorizationStatus::Valid {
                continue;
            }
            if dns {
                let mut ch = a.challenge(ChallengeType::Dns01).context("the certificate authority offered no DNS check")?;
                proofs.push(cloudflare::add_proof(ctx, host, &ch.key_authorization().dns_value()).await?);
                // Cloudflare's own servers have a new record within seconds.
                tokio::time::sleep(Duration::from_secs(10)).await;
                ch.set_ready().await?;
                continue;
            }
            let mut ch = a
                .challenge(ChallengeType::Http01)
                .context("the certificate authority offered no HTTP check")?;
            let token = ch.token.clone();
            ctx.acme_tokens().insert(token.clone(), ch.key_authorization().as_str().into());
            tokens.push(token);
            ch.set_ready().await?;
        }
        let retry = RetryPolicy::new().timeout(Duration::from_secs(90));
        let status = order.poll_ready(&retry).await?;
        if status != OrderStatus::Ready {
            let mut why = String::new();
            let mut auths = order.authorizations();
            while let Some(Ok(a)) = auths.next().await {
                for c in &a.challenges {
                    if let Some(e) = &c.error {
                        why = e.to_string();
                    }
                }
            }
            bail!("the domain check failed. {why}");
        }
        let key = order.finalize().await?;
        let cert = order.poll_certificate(&retry).await?;
        Ok((cert, key))
    }
    .await;
    for p in proofs {
        if let Err(e) = cloudflare::delete_record(ctx, &p).await {
            tracing::warn!("cannot remove the DNS record of a finished check: {e:#}");
        }
    }
    let mut m = ctx.acme_tokens();
    for t in tokens {
        m.remove(&t);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_a_key_from_another_certificate() {
        _ = crate::tls_provider().install_default();
        let a = rcgen::generate_simple_self_signed(vec!["a.com".into()]).unwrap();
        let b = rcgen::generate_simple_self_signed(vec!["b.com".into()]).unwrap();
        assert!(certified(&a.cert.pem(), &a.signing_key.serialize_pem()).is_ok());
        assert!(certified(&a.cert.pem(), &b.signing_key.serialize_pem()).is_err());
    }
}
