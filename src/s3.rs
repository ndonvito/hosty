//! A small client for S3 and everything that speaks its language: R2, B2,
//! Wasabi, MinIO, Hetzner and others.
use crate::{crypto::hex, db::now};
use anyhow::{Context, Result, bail, ensure};
use hmac::{Hmac, Mac};
use reqwest::{Method, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Files are sent in parts of this size, one at a time, to keep memory low.
const PART: u64 = 8 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Bucket {
    /// https://s3.eu-central-1.amazonaws.com
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
    pub key: String,
    pub secret: String,
}

fn mac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any key length works");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}
fn encode(s: &str, slash: bool) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            b'/' if slash => "/".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let rest = &xml[xml.find(&format!("<{name}>"))? + name.len() + 2..];
    Some(&rest[..rest.find("</")?])
}

/// AWS signature version 4: (Authorization header, its signed headers).
fn sign(b: &Bucket, method: &str, host: &str, path: &str, query: &str, stamp: &str, body: &str) -> String {
    let day = &stamp[..8];
    let request = format!(
        "{method}\n{path}\n{query}\nhost:{host}\nx-amz-content-sha256:{body}\nx-amz-date:{stamp}\n\nhost;x-amz-content-sha256;x-amz-date\n{body}"
    );
    let scope = format!("{day}/{}/s3/aws4_request", b.region);
    let text = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", hex(&Sha256::digest(request)));
    let k = mac(format!("AWS4{}", b.secret).as_bytes(), day);
    let k = mac(&mac(&mac(&k, &b.region), "s3"), "aws4_request");
    format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={}", b.key, hex(&mac(&k, &text)))
}

impl Bucket {
    pub fn check(&self) -> Result<()> {
        let u = url::Url::parse(&self.endpoint).ok().context("enter the address of the storage service, starting with https://")?;
        ensure!(matches!(u.scheme(), "https" | "http") && u.host_str().is_some() && u.path() == "/", "enter only the address of the storage service, such as https://s3.eu-central-1.amazonaws.com");
        ensure!(!self.bucket.is_empty() && self.bucket.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)), "enter the bucket's name");
        ensure!(!self.key.is_empty() && !self.secret.is_empty(), "enter the access key and its secret");
        ensure!(!self.region.is_empty() && !self.region.contains(char::is_whitespace), "enter the region; many services accept \"auto\"");
        ensure!(!self.prefix.split('/').any(|p| p == ".." || p == "."), "the folder is not valid");
        Ok(())
    }
    /// `query` must be sorted by name.
    async fn send(&self, web: &reqwest::Client, method: Method, name: &str, query: &[(&str, &str)], body: Vec<u8>) -> Result<Response> {
        let u = url::Url::parse(&self.endpoint)?;
        let host = u.host_str().unwrap_or_default().to_owned() + &u.port().map(|p| format!(":{p}")).unwrap_or_default();
        let key = format!("{}/{name}", self.prefix.trim_matches('/'));
        let path = format!("/{}/{}", self.bucket, encode(key.trim_start_matches('/'), true));
        let query = query.iter().map(|(k, v)| format!("{}={}", encode(k, false), encode(v, false))).collect::<Vec<_>>().join("&");
        let stamp = crate::cron::stamp(now());
        let hash = hex(&Sha256::digest(&body));
        let auth = sign(self, method.as_str(), &host, &path, &query, &stamp, &hash);
        let url = format!("{}://{host}{path}{}{query}", u.scheme(), if query.is_empty() { "" } else { "?" });
        let r = web
            .request(method, url)
            .header("authorization", auth)
            .header("x-amz-date", stamp)
            .header("x-amz-content-sha256", hash)
            .timeout(Duration::from_secs(900))
            .body(body)
            .send()
            .await
            .context("cannot reach the storage service")?;
        if r.status().is_success() {
            return Ok(r);
        }
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        let why = [tag(&text, "Code"), tag(&text, "Message")].into_iter().flatten().collect::<Vec<_>>().join(": ");
        bail!("the storage service answered {status}. {}", why.chars().take(300).collect::<String>())
    }
    /// Three tries, for connections that drop now and then.
    async fn put(&self, web: &reqwest::Client, name: &str, query: &[(&str, &str)], body: &[u8]) -> Result<Response> {
        let mut n = 0;
        loop {
            n += 1;
            match self.send(web, Method::PUT, name, query, body.to_vec()).await {
                Err(e) if n < 3 => {
                    tracing::warn!("upload failed, trying again: {e:#}");
                    tokio::time::sleep(Duration::from_secs(3 * n)).await;
                }
                r => return r,
            }
        }
    }

    pub async fn upload(&self, web: &reqwest::Client, name: &str, file: &Path) -> Result<()> {
        let mut f = tokio::fs::File::open(file).await?;
        let size = f.metadata().await?.len();
        // A file may have at most 10000 parts.
        let part = PART.max(size / 9000 + 1);
        if size <= part {
            let mut all = vec![];
            f.read_to_end(&mut all).await?;
            self.put(web, name, &[], &all).await?;
            return Ok(());
        }
        let start = self.send(web, Method::POST, name, &[("uploads", "")], vec![]).await?.text().await?;
        let id = tag(&start, "UploadId").context("the storage service did not start the upload")?.to_owned();
        let sent = async {
            let mut parts = String::new();
            for n in 1.. {
                let mut buf = Vec::with_capacity(part as usize);
                (&mut f).take(part).read_to_end(&mut buf).await?;
                if buf.is_empty() {
                    break;
                }
                let r = self.put(web, name, &[("partNumber", &n.to_string()), ("uploadId", &id)], &buf).await?;
                let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).context("the storage service did not confirm a part")?;
                parts += &format!("<Part><PartNumber>{n}</PartNumber><ETag>{etag}</ETag></Part>");
            }
            let body = format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>");
            let end = self.send(web, Method::POST, name, &[("uploadId", &id)], body.into_bytes()).await?.text().await?;
            // An error can hide behind status 200 here.
            ensure!(!end.contains("<Error>"), "the storage service could not finish the upload. {}", tag(&end, "Message").unwrap_or_default());
            Ok(())
        }
        .await;
        if sent.is_err() {
            _ = self.send(web, Method::DELETE, name, &[("uploadId", &id)], vec![]).await;
        }
        sent
    }
    pub async fn get(&self, web: &reqwest::Client, name: &str) -> Result<Response> {
        self.send(web, Method::GET, name, &[], vec![]).await
    }
    pub async fn download(&self, web: &reqwest::Client, name: &str, to: &Path) -> Result<()> {
        let mut r = self.get(web, name).await?;
        let mut f = tokio::fs::File::create(to).await?;
        while let Some(c) = r.chunk().await? {
            f.write_all(&c).await?;
        }
        f.sync_all().await?;
        Ok(())
    }
    pub async fn delete(&self, web: &reqwest::Client, name: &str) -> Result<()> {
        self.send(web, Method::DELETE, name, &[], vec![]).await?;
        Ok(())
    }
    /// Writes, reads and deletes a small file.
    pub async fn test(&self, web: &reqwest::Client) -> Result<()> {
        self.send(web, Method::PUT, "hosty-test.txt", &[], b"hosty".to_vec()).await?;
        let back = self.get(web, "hosty-test.txt").await?.text().await?;
        self.delete(web, "hosty-test.txt").await.context("files can be written but not deleted")?;
        ensure!(back == "hosty", "the storage service returned something else than what was stored");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signature_matches_awss_example() {
        // "GET Bucket Lifecycle" from the S3 documentation.
        let b = Bucket {
            region: "us-east-1".into(),
            key: "AKIAIOSFODNN7EXAMPLE".into(),
            secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            ..Default::default()
        };
        let empty = hex(&Sha256::digest(b""));
        let a = sign(&b, "GET", "examplebucket.s3.amazonaws.com", "/", "lifecycle=", "20130524T000000Z", &empty);
        assert!(a.ends_with("fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543"), "{a}");
    }
    #[test]
    fn helpers() {
        assert_eq!(encode("a b/ü+", true), "a%20b/%C3%BC%2B");
        assert_eq!(tag("<X><UploadId>abc</UploadId></X>", "UploadId"), Some("abc"));
        assert_eq!(tag("<X></X>", "UploadId"), None);
    }
}
