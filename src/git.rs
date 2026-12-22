//! Git access: credentials, branches, checkouts, the GitHub App.
use crate::{Ctx, db::now};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD},
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::process::Command;

#[derive(Clone, Debug)]
pub struct Login {
    host: String,
    user: String,
    secret: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct GithubApp {
    pub app_id: i64,
    pub slug: String,
    pub pem: String,
    pub webhook_secret: String,
}
#[derive(Serialize, Deserialize)]
pub struct TokenSource {
    pub username: String,
    pub token: String,
}

/// Accepts only addresses that git fetches over HTTP(S).
pub fn check_url(url: &str) -> Result<url::Url> {
    let u = url::Url::parse(url.trim()).map_err(|_| anyhow!("enter the full address, starting with https://"))?;
    ensure!(matches!(u.scheme(), "https" | "http"), "only https:// repository addresses are supported");
    ensure!(u.username().is_empty() && u.password().is_none(), "do not put a password in the address; add a Git connection instead");
    ensure!(u.host_str().is_some() && u.path().len() > 1, "that is not a repository address");
    Ok(u)
}
pub fn check_branch(b: &str) -> Result<()> {
    ensure!(
        !b.is_empty() && b.len() <= 200 && !b.starts_with('-') && !b.contains("..")
            && !b.chars().any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c)),
        "that is not a valid branch name"
    );
    Ok(())
}

pub async fn source(ctx: &Ctx, id: &str) -> Result<(String, String, String)> {
    let i = id.to_owned();
    let (kind, host, data) = ctx
        .db
        .read(move |c| {
            Ok(c.query_row("SELECT kind,host,data FROM git_sources WHERE id=?", [i], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })
            .optional()?)
        })
        .await?
        .context("the Git connection no longer exists")?;
    let data = ctx.crypto.decrypt(&format!("git:{id}"), &data)?;
    Ok((kind, host, data))
}

pub async fn login(ctx: &Ctx, source_id: Option<&str>, repo: &url::Url) -> Result<Option<Login>> {
    let Some(id) = source_id else { return Ok(None) };
    let (kind, host, data) = source(ctx, id).await?;
    // Never send a credential to a server it was not created for.
    ensure!(repo.host_str() == Some(&host), "the selected Git connection is for {host}, not for this repository");
    ensure!(repo.scheme() == "https", "credentials are only sent over https://");
    let (user, secret) = if kind == "github_app" {
        let app: GithubApp = serde_json::from_str(&data)?;
        let full = repo.path().trim_matches('/').trim_end_matches(".git").to_owned();
        ("x-access-token".into(), installation_token(ctx, &app, Some(&full)).await?.0)
    } else {
        let t: TokenSource = serde_json::from_str(&data)?;
        let user = if t.username.is_empty() { "oauth2".into() } else { t.username };
        (user, t.token)
    };
    Ok(Some(Login { host, user, secret }))
}

/// A git command that never prompts, and gets credentials through its
/// environment so they stay out of the process list and .git/config.
fn git(login: Option<&Login>) -> Command {
    let mut c = Command::new("git");
    c.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https:http")
        .env("GIT_LFS_SKIP_SMUDGE", "0")
        .kill_on_drop(true);
    if let Some(l) = login {
        let v = B64.encode(format!("{}:{}", l.user, l.secret));
        c.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", format!("http.https://{}/.extraHeader", l.host))
            .env("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {v}"));
    }
    c
}
fn friendly(stderr: &str) -> anyhow::Error {
    let s = stderr.to_lowercase();
    if s.contains("authentication failed") || s.contains("could not read username") || s.contains("403") || s.contains("not found") {
        anyhow!("the repository was not found or is private. Check the address and the Git connection.")
    } else if s.contains("remote branch") {
        anyhow!("the branch does not exist in this repository")
    } else {
        anyhow!("git failed: {}", stderr.lines().rev().take(3).collect::<Vec<_>>().join(" "))
    }
}

/// Branch names, the default branch first.
pub async fn branches(url: &url::Url, login: Option<&Login>) -> Result<Vec<String>> {
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        git(login).args(["ls-remote", "--symref", "--", url.as_str(), "HEAD", "refs/heads/*"]).output(),
    )
    .await
    .context("the Git server did not answer in time")??;
    if !out.status.success() {
        return Err(friendly(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(parse_branches(&String::from_utf8_lossy(&out.stdout)))
}
fn parse_branches(s: &str) -> Vec<String> {
    let default = s.lines().find_map(|l| l.strip_prefix("ref: refs/heads/")?.split('\t').next());
    let mut v: Vec<String> = s
        .lines()
        .filter_map(|l| l.split_once("\trefs/heads/").map(|x| x.1.to_owned()))
        .collect();
    v.sort_by_key(|b| (Some(b.as_str()) != default, b.clone()));
    v
}

/// Command that checks out the newest commit of a branch.
pub fn clone(url: &url::Url, branch: &str, dir: &Path, login: Option<&Login>) -> Command {
    let mut c = git(login);
    c.args(["clone", "--depth=1", "--single-branch", "--recurse-submodules", "--shallow-submodules", "--branch", branch, "--"])
        .arg(url.as_str())
        .arg(dir);
    c
}
/// (commit id, first line of the message)
pub async fn head(dir: &Path) -> Result<(String, String)> {
    let o = git(None).arg("-C").arg(dir).args(["log", "-1", "--format=%H%n%s"]).output().await?;
    let s = String::from_utf8_lossy(&o.stdout);
    let mut l = s.lines();
    Ok((
        l.next().unwrap_or_default().into(),
        l.next().unwrap_or_default().chars().take(200).collect(),
    ))
}

// --- GitHub App ---

fn app_jwt(app: &GithubApp) -> Result<String> {
    use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
    let key = match PrivateKeyDer::from_pem_slice(app.pem.as_bytes())? {
        PrivateKeyDer::Pkcs1(k) => ring::signature::RsaKeyPair::from_der(k.secret_pkcs1_der()),
        PrivateKeyDer::Pkcs8(k) => ring::signature::RsaKeyPair::from_pkcs8(k.secret_pkcs8_der()),
        _ => bail!("unexpected key type for the GitHub App"),
    }
    .map_err(|e| anyhow!("the GitHub App key is not valid: {e}"))?;
    let part = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let msg = format!(
        "{}.{}",
        part(json!({"alg":"RS256","typ":"JWT"})),
        part(json!({"iat": now()-60, "exp": now()+540, "iss": app.app_id.to_string()}))
    );
    let mut sig = vec![0; key.public().modulus_len()];
    key.sign(&ring::signature::RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), msg.as_bytes(), &mut sig)
        .map_err(|_| anyhow!("cannot sign the GitHub request"))?;
    Ok(format!("{msg}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

pub async fn github(ctx: &Ctx, method: reqwest::Method, path: &str, token: &str, body: Option<Value>) -> Result<Value> {
    let mut r = ctx
        .web
        .request(method, format!("https://api.github.com{path}"))
        .header("accept", "application/vnd.github+json");
    if !token.is_empty() {
        r = r.bearer_auth(token);
    }
    if let Some(b) = body {
        r = r.json(&b);
    }
    let r = r.send().await.context("cannot reach GitHub")?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or_default();
    ensure!(status.is_success(), "GitHub answered {status}: {}", v["message"].as_str().unwrap_or("no details"));
    Ok(v)
}

/// A one-hour token, limited to one repository when `repo` is given.
async fn installation_token(ctx: &Ctx, app: &GithubApp, repo: Option<&str>) -> Result<(String, i64)> {
    let jwt = app_jwt(app)?;
    let id = match repo {
        Some(r) => {
            github(ctx, reqwest::Method::GET, &format!("/repos/{r}/installation"), &jwt, None)
                .await
                .with_context(|| format!("the GitHub App has no access to {r}. Add the repository to its installation"))?["id"]
                .as_i64()
        }
        None => github(ctx, reqwest::Method::GET, "/app/installations", &jwt, None).await?[0]["id"].as_i64(),
    }
    .context("the GitHub App is not installed on any account yet")?;
    let body = repo.map(|r| json!({"repositories": [r.rsplit('/').next()]}));
    let t = github(ctx, reqwest::Method::POST, &format!("/app/installations/{id}/access_tokens"), &jwt, body).await?;
    Ok((t["token"].as_str().context("GitHub sent no token")?.into(), id))
}

#[derive(Serialize)]
pub struct Repo {
    pub name: String,
    pub url: String,
    pub private: bool,
    pub default_branch: String,
}
pub async fn repositories(ctx: &Ctx, source_id: &str) -> Result<Vec<Repo>> {
    let (kind, _, data) = source(ctx, source_id).await?;
    ensure!(kind == "github_app", "repository lists are only available for GitHub");
    let app: GithubApp = serde_json::from_str(&data)?;
    let jwt = app_jwt(&app)?;
    let installs = github(ctx, reqwest::Method::GET, "/app/installations?per_page=100", &jwt, None).await?;
    let mut out = vec![];
    for i in installs.as_array().into_iter().flatten().filter_map(|i| i["id"].as_i64()) {
        let t = github(ctx, reqwest::Method::POST, &format!("/app/installations/{i}/access_tokens"), &jwt, None).await?;
        let token = t["token"].as_str().unwrap_or_default();
        for page in 1..=10 {
            let r = github(ctx, reqwest::Method::GET, &format!("/installation/repositories?per_page=100&page={page}"), token, None).await?;
            let list = r["repositories"].as_array().cloned().unwrap_or_default();
            out.extend(list.iter().map(|r| Repo {
                name: r["full_name"].as_str().unwrap_or_default().into(),
                url: r["clone_url"].as_str().unwrap_or_default().into(),
                private: r["private"].as_bool().unwrap_or(false),
                default_branch: r["default_branch"].as_str().unwrap_or("main").into(),
            }));
            if list.len() < 100 {
                break;
            }
        }
    }
    out.sort_by_key(|r| r.name.to_lowercase());
    Ok(out)
}

/// Finishes the one-click GitHub App creation. Returns the page where the
/// owner chooses which repositories to share.
pub async fn finish_github_app(ctx: &Ctx, code: &str) -> Result<String> {
    ensure!(code.len() < 100 && code.bytes().all(|b| b.is_ascii_alphanumeric()), "unexpected code from GitHub");
    let v = github(ctx, reqwest::Method::POST, &format!("/app-manifests/{code}/conversions"), "", None).await?;
    let text = |k: &str| -> Result<String> {
        Ok(v[k].as_str().with_context(|| format!("GitHub sent no {k}"))?.to_owned())
    };
    let app = GithubApp {
        app_id: v["id"].as_i64().context("GitHub sent no id")?,
        slug: text("slug")?,
        pem: text("pem")?,
        webhook_secret: text("webhook_secret")?,
    };
    let id = crate::crypto::id();
    let data = ctx.crypto.encrypt(&format!("git:{id}"), &serde_json::to_string(&app)?);
    let name = v["owner"]["login"].as_str().unwrap_or("GitHub").to_owned();
    ctx.db
        .write(move |c| {
            c.execute(
                "INSERT INTO git_sources VALUES (?,'github_app',?,'github.com',?,?)",
                params![id, name, data, now()],
            )?;
            Ok(())
        })
        .await?;
    Ok(format!("https://github.com/apps/{}/installations/new", app.slug))
}

/// Every stored GitHub App with its connection id.
pub async fn github_apps(ctx: &Ctx) -> Result<Vec<(String, GithubApp)>> {
    let rows: Vec<(String, String)> = ctx
        .db
        .read(|c| {
            crate::db::rows(c, "SELECT id,data FROM git_sources WHERE kind='github_app'", [], |r| Ok((r.get(0)?, r.get(1)?)))
        })
        .await?;
    rows.into_iter()
        .map(|(id, d)| {
            let app = serde_json::from_str(&ctx.crypto.decrypt(&format!("git:{id}"), &d)?)?;
            Ok((id, app))
        })
        .collect()
}
pub async fn update_hooks(ctx: &Ctx, base: &str) -> Result<()> {
    for (_, app) in github_apps(ctx).await? {
        let body = json!({"url": format!("{base}/api/hooks/github"), "content_type": "json"});
        github(ctx, reqwest::Method::PATCH, "/app/hook/config", &app_jwt(&app)?, Some(body)).await?;
    }
    Ok(())
}

// --- Webhooks ---

#[derive(Debug, PartialEq)]
pub struct Push {
    pub branch: String,
    pub repo: String,
    /// None when the host does not list them.
    pub files: Option<Vec<String>>,
}
/// Understands GitHub, GitLab, Gitea and Bitbucket. None for anything that is
/// not a push to a branch.
pub fn parse_push(v: &Value) -> Option<Push> {
    let bitbucket = v["push"]["changes"][0]["new"]["name"].as_str();
    let branch = match bitbucket {
        Some(b) => b,
        None => v["ref"].as_str()?.strip_prefix("refs/heads/")?,
    };
    if v["deleted"].as_bool() == Some(true) || v["after"].as_str().is_some_and(|a| !a.is_empty() && a.bytes().all(|b| b == b'0')) {
        return None;
    }
    let files = v["commits"].as_array().filter(|c| !c.is_empty() && c.len() < 20).map(|c| {
        c.iter()
            .flat_map(|c| ["added", "modified", "removed"].map(|k| c[k].as_array()))
            .flatten()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_owned))
            .collect::<Vec<_>>()
    });
    Some(Push {
        branch: branch.into(),
        repo: v["repository"]["full_name"].as_str().unwrap_or_default().into(),
        files: files.filter(|f| !f.is_empty()),
    })
}
#[derive(Debug, PartialEq)]
pub struct Pull {
    pub repo: String,
    pub number: i64,
    pub branch: String,
    pub base: String,
    pub title: String,
    pub open: bool,
}
/// A pull request that opened, changed or closed, from GitHub or Gitea. None
/// when it comes from a fork: a stranger's code must never run here.
pub fn parse_pull(v: &Value) -> Option<Pull> {
    let p = v["pull_request"].as_object()?;
    let open = match v["action"].as_str()? {
        "opened" | "reopened" | "synchronize" | "synchronized" => true,
        "closed" => false,
        _ => return None,
    };
    let repo = v["repository"]["full_name"].as_str().filter(|r| !r.is_empty())?;
    let head = &p["head"];
    // Both the name and the id, so a renamed fork cannot pass as the original.
    if head["repo"]["full_name"].as_str() != Some(repo) || head["repo"]["id"] != v["repository"]["id"] || head["repo"]["id"].is_null() {
        return None;
    }
    Some(Pull {
        repo: repo.into(),
        number: v["number"].as_i64().or_else(|| p["number"].as_i64())?,
        branch: head["ref"].as_str()?.into(),
        base: p["base"]["ref"].as_str()?.into(),
        title: p["title"].as_str().unwrap_or_default().into(),
        open,
    })
}
/// `watch` holds one path per line; empty means everything.
pub fn touches(watch: &str, files: Option<&[String]>) -> bool {
    let mut w = watch.lines().map(|l| l.trim().trim_matches('/').trim_end_matches("/**").trim_end_matches("/*")).filter(|l| !l.is_empty()).peekable();
    let (Some(files), true) = (files, w.peek().is_some()) else { return true };
    w.any(|p| files.iter().any(|f| f == p || f.strip_prefix(p).is_some_and(|r| r.starts_with('/'))))
}
pub fn signature_ok(secret: &str, body: &[u8], signature: &str) -> bool {
    use hmac::Mac;
    let Some(sig) = signature.strip_prefix("sha256=").or(Some(signature)).filter(|s| s.len() == 64 && s.is_ascii()) else {
        return false;
    };
    let raw: Option<Vec<u8>> = (0..32).map(|i| u8::from_str_radix(&sig[i * 2..i * 2 + 2], 16).ok()).collect();
    let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).expect("any key length works");
    m.update(body);
    raw.is_some_and(|r| m.verify_slice(&r).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls_and_branches() {
        assert!(check_url("https://github.com/a/b.git").is_ok());
        for bad in ["file:///etc", "ext::sh -c id", "git@github.com:a/b", "https://u:p@x.com/a", "https://x.com", "--upload-pack=x"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert!(check_branch("feature/new-ui").is_ok());
        for bad in ["", "--exec", "a b", "a..b", "a:b"] {
            assert!(check_branch(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn default_branch_comes_first() {
        let s = "ref: refs/heads/main\tHEAD\nabc\tHEAD\nabc\trefs/heads/dev\nabc\trefs/heads/main\nabc\trefs/heads/a/b\n";
        assert_eq!(parse_branches(s), ["main", "a/b", "dev"]);
    }
    #[test]
    fn pushes() {
        let gh = json!({"ref":"refs/heads/main","after":"abc","repository":{"full_name":"me/site"},
            "commits":[{"added":[],"modified":["web/a.js"],"removed":[]}]});
        let p = parse_push(&gh).unwrap();
        assert_eq!((p.branch.as_str(), p.repo.as_str()), ("main", "me/site"));
        assert!(touches("web/\napi", p.files.as_deref()));
        assert!(!touches("api\nwebsite", p.files.as_deref()));
        assert!(touches("", p.files.as_deref()) && touches("api", None));
        assert!(parse_push(&json!({"ref":"refs/tags/v1"})).is_none());
        assert!(parse_push(&json!({"ref":"refs/heads/x","deleted":true})).is_none());
        let bb = json!({"push":{"changes":[{"new":{"name":"dev"}}]},"repository":{"full_name":"a/b"}});
        assert_eq!(parse_push(&bb).unwrap().branch, "dev");
    }
    #[test]
    fn pulls() {
        let pr = |head: i64, action: &str| {
            json!({"action": action, "number": 7, "repository": {"id": 1, "full_name": "me/site"}, "pull_request": {"title": "New", "base": {"ref": "main"},
                "head": {"ref": "new", "repo": {"id": head, "full_name": "me/site"}}}})
        };
        let p = parse_pull(&pr(1, "opened")).unwrap();
        assert_eq!((p.number, p.branch.as_str(), p.base.as_str(), p.open), (7, "new", "main", true));
        assert!(!parse_pull(&pr(1, "closed")).unwrap().open);
        assert!(parse_pull(&pr(2, "opened")).is_none() && parse_pull(&pr(1, "labeled")).is_none());
        let mut fork = pr(1, "opened");
        fork["pull_request"]["head"]["repo"]["full_name"] = json!("evil/site");
        assert!(parse_pull(&fork).is_none());
        fork["pull_request"]["head"]["repo"] = Value::Null;
        assert!(parse_pull(&fork).is_none());
    }
    #[test]
    fn signatures() {
        // Example from GitHub's documentation.
        let ok = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        assert!(signature_ok("It's a Secret to Everybody", b"Hello, World!", ok));
        assert!(!signature_ok("other", b"Hello, World!", ok));
        assert!(!signature_ok("x", b"", "") && !signature_ok("x", b"", &"é".repeat(32)));
    }
}
