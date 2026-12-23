//! Messages to the owner: email, chat services and webhooks.
use crate::{Ctx, db};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    DeployStarted,
    Deployed,
    DeployFailed,
    Down,
    Certificate,
    Cron,
    Backup,
    BackupDone,
    Disk,
    Server,
    News,
    Security,
}
impl Event {
    pub const ALL: [&'static str; 12] =
        ["deploy_started", "deployed", "deploy_failed", "down", "certificate", "cron", "backup", "backup_done", "disk", "server", "news", "security"];
    /// These never belong to a project.
    pub const SERVER: [&'static str; 3] = ["server", "news", "security"];
    fn id(self) -> &'static str {
        Self::ALL[self as usize]
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Good,
    Bad,
    Info,
}

/// What a message is about. This decides which channels hear of it.
#[derive(Clone, Debug)]
pub enum About {
    Server,
    /// Versions of hosty.
    Upgrade,
    App(String),
    Database(String),
    /// By its Docker name.
    Volume(String),
    /// A domain of an app, or of hosty itself.
    Host(String),
}
impl About {
    /// `kind` and `target` as backups store them.
    pub fn backup(kind: &str, target: &str) -> Self {
        match kind {
            "database" => Self::Database(target.into()),
            "volume" => Self::Volume(target.into()),
            _ => Self::Server,
        }
    }
    /// The project as (id, name), and the page to open.
    async fn find(&self, ctx: &Ctx, event: Event) -> Result<(Option<(String, String)>, String)> {
        let (from, id, page) = match self {
            Self::Server => return Ok((None, if event == Event::Backup || event == Event::BackupDone { "/backups" } else if event == Event::Security { "/settings/security-log" } else { "/monitoring" }.into())),
            Self::Upgrade => return Ok((None, "/settings/upgrades".into())),
            Self::App(i) => ("apps x WHERE x.id=?", i, if matches!(event, Event::Down) { "/logs" } else if event == Event::Cron { "/crons" } else if event == Event::Disk { "/storage" } else { "/deployments" }),
            Self::Database(i) => ("databases x WHERE x.id=?", i, if matches!(event, Event::Down) { "/logs" } else if event == Event::Disk { "/monitoring" } else { "/backups" }),
            Self::Volume(n) => ("apps x JOIN volumes v ON v.app_id=x.id WHERE v.docker_name=?", n, "/storage"),
            Self::Host(h) => ("apps x JOIN domains d ON d.app_id=x.id WHERE d.host=?", h, "/domains"),
        };
        let (id, base) = (id.clone(), if matches!(self, Self::Database(_)) { "/databases/" } else { "/apps/" });
        let found: Option<(String, String, String)> = ctx
            .db
            .read(move |c| Ok(c.query_row(&format!("SELECT x.id,x.project_id,(SELECT name FROM projects WHERE id=x.project_id) FROM {from}"), [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?))
            .await?;
        // Something that is gone, or hosty's own domain, only concerns the whole server.
        Ok(found.map_or((None, "/".into()), |(id, project, name)| (Some((project, name)), format!("{base}{id}{page}"))))
    }
}

pub struct Message {
    pub event: &'static str,
    pub level: Level,
    pub title: String,
    pub text: String,
    pub project: Option<String>,
    /// Address of the page in the dashboard.
    pub link: Option<String>,
}
impl Message {
    pub fn test(title: &str, text: &str) -> Self {
        Self { event: "test", level: Level::Info, title: title.into(), text: text.into(), project: None, link: None }
    }
    /// Text with everything a plain message needs.
    fn plain(&self) -> String {
        let mut v = vec![];
        v.extend(Some(self.text.trim().to_owned()).filter(|t| !t.is_empty()));
        v.extend(self.project.as_ref().map(|p| format!("Project: {p}")));
        v.extend(self.link.clone());
        v.join("\n")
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
            let host = u.host_str().unwrap_or_default();
            let discord = ["discord.com", "discordapp.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) && u.path().starts_with("/api/webhooks/");
            ensure!(kind != "discord" || discord, "this is not a Discord webhook. In Discord, open the channel's settings, then Integrations, then Webhooks, and copy the webhook URL");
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
    let letter = message(t, title, text)?;
    let r = b.build().send(letter).await;
    // Nothing answered at all: usually the server's provider, not a typing mistake.
    if r.as_ref().is_err_and(|e| e.is_timeout() || e.to_string().to_lowercase().starts_with("connection error")) {
        bail!("{host} does not answer on port {port}. Check the name. Many hosting providers block the mail ports 25, 465 and 587: ask yours to open them, or use another port that the mail service offers, such as 2525.");
    }
    r?;
    Ok(())
}

/// What Discord shows: a card with a coloured edge.
fn discord(m: &Message) -> Value {
    let mut card = json!({
        "title": cut(&unformatted(&m.title), 250),
        "color": match m.level { Level::Good => 0x2ea06b, Level::Bad => 0xd9383a, Level::Info => 0x7c5cff },
    });
    if !m.text.trim().is_empty() {
        card["description"] = json!(cut(&unformatted(m.text.trim()), 3000));
    }
    if let Some(l) = &m.link {
        card["url"] = json!(l);
    }
    if let Some(p) = &m.project {
        card["fields"] = json!([{"name": "Project", "value": cut(&unformatted(p), 250), "inline": true}]);
    }
    // No pings: a commit message could contain @everyone.
    json!({"username": "hosty", "embeds": [card], "allowed_mentions": {"parse": []}})
}
/// Error texts and commit messages are shown as they are.
fn unformatted(s: &str) -> String {
    s.chars().flat_map(|c| "\\*_~`|[]#>".contains(c).then_some('\\').into_iter().chain([c])).collect()
}

/// `patient`: try again when the service is busy.
pub async fn deliver(ctx: &Ctx, kind: &str, t: &Target, m: &Message, patient: bool) -> Result<()> {
    let title = &m.title;
    let (url, body) = match kind {
        "email" => return email(t, title, &m.plain()).await,
        "discord" => (t.url.clone(), discord(m)),
        "slack" => (t.url.clone(), json!({"text": cut(&format!("*{title}*\n{}", m.plain()), 3000).replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")})),
        "telegram" => (format!("https://api.telegram.org/bot{}/sendMessage", t.secret), json!({"chat_id": t.to, "text": cut(&format!("{title}\n{}", m.plain()), 4000)})),
        _ => (t.url.clone(), json!({"event": m.event, "level": m.level, "title": title, "text": m.text, "project": m.project, "link": m.link})),
    };
    for turn in 1.. {
        // The address can hold a secret, so errors must not repeat it.
        let r = ctx.web.post(&url).json(&body).timeout(Duration::from_secs(15)).send().await.map_err(|e| e.without_url());
        let busy = r.as_ref().map_or(true, |r| r.status() == 429 || r.status().is_server_error());
        if !(patient && busy && turn < 3) {
            let s = r?.status();
            ensure!(s.is_success(), "the service answered {s}");
            break;
        }
        let wait = r.ok().and_then(|r| r.headers().get("retry-after")?.to_str().ok()?.parse::<f64>().ok()).unwrap_or(5.);
        tokio::time::sleep(Duration::from_secs_f64(wait.clamp(1., 60.))).await;
    }
    Ok(())
}
fn cut(s: &str, max: usize) -> String {
    s[..s.floor_char_boundary(max)].to_owned()
}

/// Tells every channel that wants this kind of event. Never waits or fails.
pub fn send(ctx: &Ctx, event: Event, level: Level, about: About, title: &str, text: &str) {
    let Some(ctx) = ctx.me.upgrade() else { return };
    let (title, text) = (title.to_owned(), text.to_owned());
    tokio::spawn(async move {
        if let Err(e) = send_all(&ctx, event, level, about, title, text).await {
            tracing::warn!("cannot send notifications: {e:#}");
        }
    });
}
async fn send_all(ctx: &Arc<Ctx>, event: Event, level: Level, about: About, title: String, text: String) -> Result<()> {
    let (project, page) = about.find(ctx, event).await?;
    let (id, name) = project.unzip();
    // Without a project only channels for the whole server match.
    let all: Vec<(String, String, String, String)> = ctx
        .db
        .read(|c| {
            db::rows(
                c,
                "SELECT id,kind,data,events FROM channels WHERE all_projects OR id IN (SELECT channel_id FROM channel_projects WHERE project_id=?)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
        })
        .await?;
    // An address without a certificate would only lead to a warning.
    let panel = ctx.db.setting("panel_domain").await?.filter(|p| ctx.certs.has(p));
    let m = Arc::new(Message { event: event.id(), level, title, text, project: name, link: panel.map(|p| format!("https://{p}{page}")) });
    for (id, kind, data, events) in all {
        if !events.split(',').any(|e| e == event.id()) {
            continue;
        }
        let (ctx, m) = (ctx.clone(), m.clone());
        // One slow service must not hold up the others.
        tokio::spawn(async move {
            let r = async {
                let t: Target = serde_json::from_str(&ctx.crypto.decrypt(&format!("channel:{id}"), &data)?)?;
                deliver(&ctx, &kind, &t, &m, true).await
            }
            .await;
            if let Err(e) = r {
                tracing::warn!("cannot send a {kind} notification: {e:#}");
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discord_cards() {
        let m = Message { event: "deployed", level: Level::Good, title: "my_app was deployed".into(), text: "@everyone [x](https://evil.example)\n".into(), project: Some("Shop".into()), link: None };
        let v = discord(&m);
        assert_eq!(v["embeds"][0]["title"], "my\\_app was deployed");
        assert_eq!(v["embeds"][0]["description"], "@everyone \\[x\\](https://evil.example)");
        assert_eq!((&v["embeds"][0]["fields"][0]["value"], &v["allowed_mentions"]["parse"]), (&json!("Shop"), &json!([])));
        assert!(v["embeds"][0].get("url").is_none());
        let t = |url: &str| check("discord", &Target { url: url.into(), ..Default::default() }).is_ok();
        assert!(t("https://discord.com/api/webhooks/1/x") && t("https://ptb.discord.com/api/webhooks/1/x"));
        assert!(!t("https://discord.gg/abc") && !t("https://notdiscord.com/api/webhooks/1/x") && !t("http://discord.com/api/webhooks/1/x"));
        assert_eq!(Event::News.id(), "news");
        assert_eq!(Event::Down.id(), "down");
        assert_eq!(Event::Disk.id(), "disk");
        assert_eq!(Event::Security.id(), "security");
    }
}
