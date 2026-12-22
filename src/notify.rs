//! Messages to the owner: email, chat services and webhooks.
use crate::{Ctx, db};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    DeployFailed,
    Deployed,
    Down,
    Backup,
    Server,
}
impl Event {
    pub const ALL: [&'static str; 5] = ["deploy_failed", "deployed", "down", "backup", "server"];
    fn id(self) -> &'static str {
        Self::ALL[self as usize]
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Target {
    /// Webhook address of Discord, Slack or anything else.
    pub url: String,
    /// Telegram bot token, or the SMTP password.
    pub secret: String,
    /// Telegram chat, or the email address to write to.
    pub to: String,
    pub from: String,
    /// server:port
    pub smtp: String,
    pub username: String,
}

pub fn check(kind: &str, t: &Target) -> Result<()> {
    match kind {
        "discord" | "slack" | "webhook" => {
            let u = url::Url::parse(&t.url).ok().context("enter the full webhook address")?;
            ensure!(u.scheme() == "https" || kind == "webhook" && u.scheme() == "http", "the address must start with https://");
        }
        "telegram" => {
            ensure!(!t.to.is_empty(), "enter the chat id");
            ensure!(!t.secret.is_empty() && t.secret.bytes().all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b)), "enter the bot token");
        }
        "email" => {
            _ = message(t, "Test", "Test")?;
            ensure!(t.smtp.split_once(':').is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok()), "enter the mail server with its port, such as smtp.example.com:587");
        }
        _ => anyhow::bail!("unknown kind of notification"),
    }
    Ok(())
}

fn message(t: &Target, title: &str, text: &str) -> Result<lettre::Message> {
    lettre::Message::builder()
        .from(t.from.parse().context("the sender is not a valid email address")?)
        .to(t.to.parse().context("the recipient is not a valid email address")?)
        .subject(title)
        .body(format!("{text}\n\nSent by hosty\n"))
        .context("cannot write the email")
}
async fn email(t: &Target, title: &str, text: &str) -> Result<()> {
    use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor, transport::smtp::authentication::Credentials};
    let (host, port) = t.smtp.split_once(':').context("the mail server is not valid")?;
    let port: u16 = port.parse()?;
    // 465 encrypts from the start; the others switch to encryption, or fail.
    let b = if port == 465 { AsyncSmtpTransport::<Tokio1Executor>::relay(host)? } else { AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)? };
    let mut b = b.port(port).timeout(Some(Duration::from_secs(20)));
    if !t.username.is_empty() {
        b = b.credentials(Credentials::new(t.username.clone(), t.secret.clone()));
    }
    b.build().send(message(t, title, text)?).await?;
    Ok(())
}

pub async fn deliver(ctx: &Ctx, kind: &str, t: &Target, event: &str, title: &str, text: &str) -> Result<()> {
    let (url, body) = match kind {
        "email" => return email(t, title, text).await,
        // No pings: a commit message could contain @everyone.
        "discord" => (t.url.clone(), json!({"content": cut(&format!("**{title}**\n{text}"), 1900), "allowed_mentions": {"parse": []}})),
        "slack" => (t.url.clone(), json!({"text": cut(&format!("*{title}*\n{text}"), 3000).replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")})),
        "telegram" => (format!("https://api.telegram.org/bot{}/sendMessage", t.secret), json!({"chat_id": t.to, "text": cut(&format!("{title}\n{text}"), 4000)})),
        _ => (t.url.clone(), json!({"event": event, "title": title, "text": text})),
    };
    // The address can hold a secret, so errors must not repeat it.
    let r = ctx.web.post(url).json(&body).timeout(Duration::from_secs(15)).send().await.map_err(|e| e.without_url())?;
    ensure!(r.status().is_success(), "the service answered {}", r.status());
    Ok(())
}
fn cut(s: &str, max: usize) -> String {
    s[..s.floor_char_boundary(max)].to_owned()
}

/// Tells every channel that wants this kind of event. Never waits or fails.
pub fn send(ctx: &Ctx, event: Event, title: &str, text: &str) {
    let Some(ctx) = ctx.me.upgrade() else { return };
    let (title, text) = (title.to_owned(), text.to_owned());
    tokio::spawn(async move {
        if let Err(e) = send_all(&ctx, event, &title, &text).await {
            tracing::warn!("cannot send notifications: {e:#}");
        }
    });
}
async fn send_all(ctx: &Arc<Ctx>, event: Event, title: &str, text: &str) -> Result<()> {
    let all: Vec<(String, String, String, String)> = ctx
        .db
        .read(|c| db::rows(c, "SELECT id,kind,data,events FROM channels", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))))
        .await?;
    for (id, kind, data, events) in all {
        if !events.split(',').any(|e| e == event.id()) {
            continue;
        }
        let r = async {
            let t: Target = serde_json::from_str(&ctx.crypto.decrypt(&format!("channel:{id}"), &data)?)?;
            deliver(ctx, &kind, &t, event.id(), title, text).await
        }
        .await;
        if let Err(e) = r {
            tracing::warn!("cannot send a {kind} notification: {e:#}");
        }
    }
    Ok(())
}
