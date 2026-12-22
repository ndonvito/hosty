//! DNS records and wildcard certificates through Cloudflare.
use crate::{Ctx, db};
use anyhow::{Context, Result, bail, ensure};
use reqwest::Method;
use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};

/// Marks records in Cloudflare's own list. hosty itself remembers their ids.
const COMMENT: &str = "Created by hosty";

#[derive(Serialize, Clone)]
pub struct Zone {
    pub id: String,
    pub name: String,
}

pub async fn token(ctx: &Ctx) -> Result<Option<String>> {
    match ctx.db.setting("cloudflare").await?.filter(|s| !s.is_empty()) {
        Some(s) => Ok(Some(ctx.crypto.decrypt("cloudflare", &s)?)),
        None => Ok(None),
    }
}
pub async fn call(ctx: &Ctx, token: &str, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
    let mut r = ctx.web.request(method, format!("{}{path}", ctx.cfg.cloudflare_api)).bearer_auth(token);
    if let Some(b) = body {
        r = r.json(&b);
    }
    let r = r.send().await.context("cannot reach Cloudflare")?;
    let status = r.status();
    let mut v: Value = r.json().await.unwrap_or_default();
    if !status.is_success() || v["success"] != true {
        let why = v["errors"][0]["message"].as_str().unwrap_or("no details").to_owned();
        match status.as_u16() {
            401 | 403 => bail!("Cloudflare refused the token: {why}. It needs Zone: Read and DNS: Edit."),
            _ => bail!("Cloudflare answered {status}: {why}"),
        }
    }
    Ok(v["result"].take())
}

pub async fn zones(ctx: &Ctx, token: &str) -> Result<Vec<Zone>> {
    let mut out = vec![];
    for page in 1..=20 {
        let v = call(ctx, token, Method::GET, &format!("/zones?per_page=50&status=active&page={page}"), None).await?;
        let list = v.as_array().cloned().unwrap_or_default();
        out.extend(list.iter().filter_map(|z| Some(Zone { id: z["id"].as_str()?.into(), name: z["name"].as_str()?.into() })));
        if list.len() < 50 {
            break;
        }
    }
    Ok(out)
}
/// The connected zone that holds a hostname, with the token. None when
/// Cloudflare is not connected or does not manage it.
pub async fn zone_of(ctx: &Ctx, host: &str) -> Result<Option<(String, Zone)>> {
    let Some(t) = token(ctx).await? else { return Ok(None) };
    let z = zones(ctx, &t).await?.into_iter().filter(|z| host == z.name || host.ends_with(&format!(".{}", z.name))).max_by_key(|z| z.name.len());
    Ok(z.map(|z| (t, z)))
}
fn safe(id: &str) -> Result<&str> {
    ensure!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()), "unexpected id from Cloudflare");
    Ok(id)
}

/// Creates the address record for a domain and returns "zone/record". Never
/// touches a record that is already there.
pub async fn create_record(ctx: &Ctx, host: &str, proxied: bool) -> Result<String> {
    let (t, z) = zone_of(ctx, host).await?.with_context(|| format!("the connected Cloudflare account does not manage {host}"))?;
    let zone = safe(&z.id)?;
    let there = call(ctx, &t, Method::GET, &format!("/zones/{zone}/dns_records?per_page=100&name={host}"), None).await?;
    let kind = if ctx.cfg.public_ip.contains(':') { "AAAA" } else { "A" };
    for r in there.as_array().into_iter().flatten() {
        let (k, v) = (r["type"].as_str().unwrap_or_default(), r["content"].as_str().unwrap_or_default());
        if k == kind && v == ctx.cfg.public_ip {
            // Right already, made by somebody else: use it, but do not claim it.
            return Ok(String::new());
        }
        if matches!(k, "A" | "AAAA" | "CNAME") {
            bail!("{host} already has a record ({k}) pointing to {v}. hosty does not change records it did not create; edit it at Cloudflare.");
        }
    }
    let body = json!({"type": kind, "name": host, "content": ctx.cfg.public_ip, "ttl": 1, "proxied": proxied, "comment": COMMENT});
    let r = call(ctx, &t, Method::POST, &format!("/zones/{zone}/dns_records"), Some(body)).await?;
    Ok(format!("{zone}/{}", safe(r["id"].as_str().unwrap_or_default())?))
}
/// Works only for records that hosty created, because only their ids are stored.
fn path(record: &str) -> Result<String> {
    let (z, r) = record.split_once('/').context("this record was not created by hosty")?;
    Ok(format!("/zones/{}/dns_records/{}", safe(z)?, safe(r)?))
}
pub async fn delete_record(ctx: &Ctx, record: &str) -> Result<()> {
    let Some(t) = token(ctx).await? else { return Ok(()) };
    match call(ctx, &t, Method::DELETE, &path(record)?, None).await {
        // Somebody removed it at Cloudflare already.
        Err(e) if e.to_string().starts_with("Cloudflare answered 404") => Ok(()),
        r => r.map(|_| ()),
    }
}
pub async fn record(ctx: &Ctx, record: &str) -> Result<Value> {
    let t = token(ctx).await?.context("Cloudflare is not connected")?;
    call(ctx, &t, Method::GET, &path(record)?, None).await
}
pub async fn set_proxied(ctx: &Ctx, record: &str, on: bool) -> Result<()> {
    let t = token(ctx).await?.context("Cloudflare is not connected")?;
    call(ctx, &t, Method::PATCH, &path(record)?, Some(json!({"proxied": on}))).await?;
    Ok(())
}
/// "off", "flexible", "full" or "strict". None without the permission to see it.
pub async fn ssl_mode(ctx: &Ctx, host: &str) -> Option<String> {
    let (t, z) = zone_of(ctx, host).await.ok()??;
    let v = call(ctx, &t, Method::GET, &format!("/zones/{}/settings/ssl", safe(&z.id).ok()?), None).await.ok()?;
    v["value"].as_str().map(Into::into)
}

/// Adds the TXT record that proves control over a domain. Returns "zone/record".
pub async fn add_proof(ctx: &Ctx, host: &str, value: &str) -> Result<String> {
    let base = host.trim_start_matches("*.");
    let (t, z) = zone_of(ctx, base).await?.with_context(|| format!("the connected Cloudflare account does not manage {base}"))?;
    let body = json!({"type": "TXT", "name": format!("_acme-challenge.{base}"), "content": format!("\"{value}\""), "ttl": 60, "comment": COMMENT});
    let r = call(ctx, &t, Method::POST, &format!("/zones/{}/dns_records", safe(&z.id)?), Some(body)).await?;
    Ok(format!("{}/{}", z.id, safe(r["id"].as_str().unwrap_or_default())?))
}

/// Removes the records of the given domains, before they are deleted here.
pub async fn forget(ctx: &Ctx, app: &str) -> Result<()> {
    let a = app.to_owned();
    let all: Vec<String> = ctx.db.read(move |c| db::rows(c, "SELECT cf_record FROM domains WHERE app_id=? AND cf_record<>''", params![a], |r| r.get(0))).await?;
    for r in all {
        if let Err(e) = delete_record(ctx, &r).await {
            tracing::warn!("cannot remove a DNS record: {e:#}");
        }
    }
    Ok(())
}
