//! Turns a checkout into a Docker image.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;

const MAX_LOG: u64 = 8 * 1024 * 1024;

/// A deployment's log file. Viewers follow the file itself.
pub struct Log {
    file: Mutex<tokio::fs::File>,
    size: AtomicU64,
}
impl Log {
    pub async fn create(path: &Path) -> Result<Self> {
        if let Some(d) = path.parent() {
            tokio::fs::create_dir_all(d).await?;
        }
        Ok(Self {
            file: Mutex::new(tokio::fs::File::create(path).await?),
            size: AtomicU64::new(0),
        })
    }
    pub async fn line(&self, s: &str) {
        let n = s.len() as u64 + 1;
        let before = self.size.fetch_add(n, Relaxed);
        let text = if before + n <= MAX_LOG {
            format!("{s}\n")
        } else if before <= MAX_LOG {
            "[log truncated: too long]\n".into()
        } else {
            return;
        };
        let mut f = self.file.lock().await;
        _ = f.write_all(text.as_bytes()).await;
        _ = f.flush().await;
    }
    pub async fn step(&self, s: &str) {
        self.line(&format!("==> {s}")).await;
    }
}

/// Runs a command, copying its output to the log. Cancelling kills the command
/// and everything it started.
pub async fn run(mut cmd: Command, log: &Log, cancel: &CancellationToken) -> Result<()> {
    let name = cmd.as_std().get_program().to_string_lossy().into_owned();
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().with_context(|| format!("cannot run {name}. Is it installed?"))?;
    #[cfg(unix)]
    let group = child.id();
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let copy = async {
        tokio::join!(pump(out, log), pump(err, log));
        child.wait().await
    };
    tokio::select! {
        s = copy => {
            let s = s?;
            ensure!(s.success(), "{name} failed ({s})");
            Ok(())
        }
        () = cancel.cancelled() => {
            #[cfg(unix)]
            if let Some(g) = group {
                // SAFETY: plain system call; the group belongs to our child.
                unsafe { libc::kill(-(g as i32), libc::SIGKILL) };
            }
            bail!("canceled")
        }
    }
}
async fn pump(r: Option<impl tokio::io::AsyncRead + Unpin>, log: &Log) {
    let Some(r) = r else { return };
    let mut r = BufReader::new(r);
    let mut buf = vec![];
    while let Ok(n) = r.read_until(b'\n', &mut buf).await {
        if n == 0 {
            break;
        }
        let s = String::from_utf8_lossy(&buf);
        // Progress bars redraw with carriage returns; keep the last state.
        let s = s.trim_end().rsplit('\r').next().unwrap_or_default();
        log.line(s).await;
        buf.clear();
    }
}

/// Resolves a path inside the checkout; links that lead outside are refused.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let root = root.canonicalize()?;
    let p = root
        .join(rel.trim_start_matches(['/', '\\']))
        .canonicalize()
        .with_context(|| format!("\"{rel}\" does not exist in the repository"))?;
    ensure!(p.starts_with(&root), "\"{rel}\" is outside the repository");
    Ok(p)
}

type Links = Vec<(PathBuf, PathBuf)>;
/// Removes the links that lead out of the checkout, and returns them.
fn take_links(root: &Path) -> Result<Links> {
    let root = root.canonicalize()?;
    let (mut away, mut todo) = (Links::new(), vec![root.clone()]);
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir)? {
            let e = e?;
            let kind = e.file_type()?;
            if kind.is_dir() {
                todo.push(e.path());
            } else if kind.is_symlink() && !e.path().canonicalize().is_ok_and(|p| p.starts_with(&root)) {
                away.push((e.path(), std::fs::read_link(e.path())?));
                std::fs::remove_file(e.path())?;
            }
        }
    }
    Ok(away)
}
fn put_links(all: &Links) -> Result<()> {
    #[cfg(unix)]
    for (at, to) in all {
        std::os::unix::fs::symlink(to, at)?;
    }
    #[cfg(not(unix))]
    let _ = all;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dockerfile,
    Railpack,
    Static,
}
fn detect(dir: &Path, dockerfile: &str) -> Kind {
    if dir.join(dockerfile).is_file() {
        Kind::Dockerfile
    } else if dir.join("index.html").is_file() && !dir.join("package.json").exists() {
        Kind::Static
    } else {
        Kind::Railpack
    }
}

pub struct Request<'a> {
    pub checkout: &'a Path,
    pub work: &'a Path,
    pub root_dir: &'a str,
    pub build_type: &'a str,
    pub dockerfile: &'a str,
    pub static_dir: &'a str,
    pub build_cmd: &'a str,
    pub start_cmd: &'a str,
    pub env: &'a BTreeMap<String, String>,
    pub tag: &'a str,
    pub cache_key: &'a str,
    /// Uses nothing from earlier builds.
    pub fresh: bool,
}

pub async fn image(r: &Request<'_>, log: &Log, cancel: &CancellationToken) -> Result<Kind> {
    let dir = inside(r.checkout, r.root_dir)?;
    let kind = match r.build_type {
        "dockerfile" => Kind::Dockerfile,
        "railpack" => Kind::Railpack,
        "static" => Kind::Static,
        _ => detect(&dir, r.dockerfile),
    };
    log.step(match kind {
        Kind::Dockerfile => "Building with the repository's Dockerfile",
        Kind::Railpack => "Building with Railpack",
        Kind::Static => "Building a static site",
    })
    .await;
    let mut c = Command::new("docker");
    c.args(["buildx", "build", "--builder=default", "--progress=plain", "--load", "--provenance=false", "--tag", r.tag]);
    if r.fresh {
        log.step("Building without the cache").await;
        c.arg("--no-cache");
    }
    c.args(limits());
    match kind {
        Kind::Dockerfile => {
            let file = inside(&dir, r.dockerfile)?;
            // The Dockerfile chooses which variables it needs by declaring them.
            for name in declared_args(&tokio::fs::read_to_string(&file).await?) {
                if let Some(v) = r.env.get(&name) {
                    c.arg("--build-arg").arg(format!("{name}={v}"));
                }
            }
            c.arg("--file").arg(file);
        }
        Kind::Static => {
            let file = r.work.join("static.Dockerfile");
            tokio::fs::write(&file, static_dockerfile(&dir, r.static_dir, r.build_cmd, r.cache_key)?).await?;
            c.arg("--file").arg(file);
        }
        Kind::Railpack => {
            let plan = r.work.join("railpack-plan.json");
            let mut env = r.env.clone();
            for (k, v) in [("RAILPACK_BUILD_CMD", r.build_cmd), ("RAILPACK_START_CMD", r.start_cmd)] {
                if !v.is_empty() {
                    env.insert(k.into(), v.into());
                }
            }
            let mut p = Command::new("railpack");
            p.arg("prepare").arg(&dir).arg("--plan-out").arg(&plan);
            for (k, v) in &env {
                // Never put user-defined names in the environment of a command
                // that runs as root: LD_PRELOAD or DOCKER_HOST would take it over.
                p.arg("--env").arg(format!("{k}={v}"));
            }
            // It reads the files here, as root, so no link may lead it to files of
            // the server. The build itself only sees the repository.
            let root = r.checkout.to_owned();
            let away = tokio::task::spawn_blocking(move || take_links(&root)).await??;
            let done = run(p, log, cancel).await;
            put_links(&away)?;
            done.context("Railpack could not work out how to build this app")?;
            let version = std::env::var("HOSTY_RAILPACK_VERSION").unwrap_or_else(|_| "latest".into());
            c.arg("--build-arg")
                .arg(format!("BUILDKIT_SYNTAX=ghcr.io/railwayapp/railpack-frontend:{version}"));
            let all: String = env.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
            c.arg("--build-arg").arg(format!("secrets-hash={}", crate::crypto::sha256_hex(&all)));
            c.arg("--build-arg").arg(format!("cache-key={}", r.cache_key));
            for (i, (k, v)) in env.iter().enumerate() {
                let f = r.work.join(format!("secret-{i}"));
                crate::crypto::write_private(&f, v.as_bytes())?;
                c.arg("--secret").arg(format!("id={k},src={}", f.display()));
            }
            c.arg("--file").arg(plan);
        }
    }
    c.arg(&dir);
    run(c, log, cancel).await.context("the build failed")?;
    Ok(kind)
}

/// Keeps builds from starving running apps: hosty.service starts this systemd
/// slice and sets its limits.
fn limits() -> Option<&'static str> {
    std::env::var("HOSTY_BUILD_LIMIT").is_ok_and(|v| v == "slice").then_some("--cgroup-parent=hostybuild.slice")
}

fn declared_args(dockerfile: &str) -> Vec<String> {
    dockerfile
        .lines()
        .filter_map(|l| {
            let (word, rest) = l.trim().split_once(char::is_whitespace)?;
            word.eq_ignore_ascii_case("ARG").then_some(rest)
        })
        .flat_map(str::split_whitespace)
        .filter_map(|a| a.split('=').next().map(str::to_owned))
        .collect()
}

const NGINX: &str = r#"RUN printf 'server {\n listen 80;\n root /site;\n gzip on;\n gzip_types text/css application/javascript application/json image/svg+xml;\n location / { try_files $uri $uri.html $uri/ /index.html =404; }\n}\n' > /etc/nginx/conf.d/default.conf
EXPOSE 80
"#;
fn static_dockerfile(dir: &Path, out: &str, build_cmd: &str, cache_key: &str) -> Result<String> {
    let safe = |s: &str| s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)) && !s.split('/').any(|p| p == "..");
    ensure!(safe(out), "the output folder may only contain letters, digits, dots, dashes and slashes");
    ensure!(!build_cmd.contains(['\n', '\r']), "the build command must be a single line");
    let out = out.trim_matches('/');
    if build_cmd.is_empty() {
        let from = if out.is_empty() { "." } else { out };
        return Ok(format!("FROM nginx:alpine\nCOPY {from} /site\nRUN rm -rf /site/.git\n{NGINX}"));
    }
    // Downloaded packages stay in a cache of the app. Yarn 2 and newer can run
    // from its cache, so it must stay in the image.
    let old_yarn = std::fs::read_to_string(dir.join("yarn.lock")).is_ok_and(|l| l.contains("# yarn lockfile v1"));
    let (install, lock) = if dir.join("pnpm-lock.yaml").exists() {
        ("corepack enable && pnpm install --frozen-lockfile --store-dir /cache/pnpm", true)
    } else if old_yarn {
        ("corepack enable && yarn install --cache-folder /cache/yarn", true)
    } else if dir.join("yarn.lock").exists() {
        ("corepack enable && yarn install", true)
    } else if dir.join("package-lock.json").exists() {
        ("npm ci --cache /cache/npm", true)
    } else {
        ("npm install --cache /cache/npm", dir.join("package.json").exists())
    };
    let install = if lock { format!("RUN --mount=type=cache,id=hosty-{cache_key},target=/cache {install}\n") } else { String::new() };
    let out = if out.is_empty() { "dist" } else { out };
    Ok(format!(
        "FROM node:22-alpine AS build\nWORKDIR /src\nCOPY . .\n{install}RUN {build_cmd}\nFROM nginx:alpine\nCOPY --from=build /src/{out} /site\n{NGINX}"
    ))
}

/// Suggests a fix for common failures, from the end of the log.
pub fn hint(log: &str) -> &'static str {
    let l = log.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    if has(&["heap out of memory", "exit code: 137", "signal: killed", "cannot allocate memory", "oom"]) {
        "The build ran out of memory. Raise HOSTY_BUILD_MEMORY_MB in /etc/hosty/hosty.env and run systemctl restart hosty, or add swap."
    } else if has(&["no space left on device"]) {
        "The disk is full. Remove unused apps or images, then deploy again."
    } else if has(&["npm ci` can only install", "lockfile is not up to date", "frozen-lockfile", "err_pnpm_outdated_lockfile"]) {
        "The lock file does not match package.json. Run an install locally and commit the updated lock file."
    } else if has(&["no start command", "could not determine how to build", "railpack could not"]) {
        "Hosty could not detect how to run this app. Set a start command or the folder it lives in, or add a Dockerfile."
    } else if has(&["toomanyrequests", "rate limit"]) {
        "Docker Hub is limiting downloads from this server. Wait a while, then deploy again."
    } else if has(&["pull access denied", "manifest unknown", "manifest for"]) {
        "The image does not exist or is private. Check its name and tag."
    } else if has(&["is not set", "missing env", "undefined environment", "environment variable"]) {
        "The app may be missing an environment variable. Check the Variables tab."
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn links_out_of_the_checkout_are_away_while_root_reads_it() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir(p.join("sub")).unwrap();
        std::fs::write(p.join("real"), "x").unwrap();
        symlink("../real", p.join("sub/good")).unwrap();
        symlink("/etc/passwd", p.join("sub/bad")).unwrap();
        symlink("sub/bad", p.join("chain")).unwrap();
        symlink("/etc", p.join("dir")).unwrap();
        let away = take_links(p).unwrap();
        assert!(away.len() == 3 && p.join("sub/good").exists());
        assert!(["sub/bad", "chain", "dir"].iter().all(|l| p.join(l).symlink_metadata().is_err()));
        put_links(&away).unwrap();
        assert_eq!(std::fs::read_link(p.join("sub/bad")).unwrap(), Path::new("/etc/passwd"));
    }
    #[test]
    fn detection() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        assert_eq!(detect(p, "Dockerfile"), Kind::Railpack);
        std::fs::write(p.join("index.html"), "").unwrap();
        assert_eq!(detect(p, "Dockerfile"), Kind::Static);
        std::fs::write(p.join("package.json"), "").unwrap();
        assert_eq!(detect(p, "Dockerfile"), Kind::Railpack);
        std::fs::write(p.join("Dockerfile"), "").unwrap();
        assert_eq!(detect(p, "Dockerfile"), Kind::Dockerfile);
    }
    #[test]
    fn paths_stay_inside() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        std::fs::create_dir_all(repo.join("web")).unwrap();
        assert!(inside(&repo, "web").is_ok() && inside(&repo, "").is_ok());
        assert!(inside(&repo, "../").is_err() && inside(&repo, "nope").is_err());
    }
    #[test]
    fn args_and_static() {
        assert_eq!(declared_args("FROM x\nARG A=1 B\n  arg C\nRUN ARG"), ["A", "B", "C"]);
        let d = tempfile::tempdir().unwrap();
        assert!(static_dockerfile(d.path(), "../etc", "", "k").is_err());
        assert!(static_dockerfile(d.path(), "dist", "x\nUSER root", "k").is_err());
        assert!(static_dockerfile(d.path(), "", "", "k").unwrap().contains("COPY . /site"));
        std::fs::write(d.path().join("package-lock.json"), "").unwrap();
        let f = static_dockerfile(d.path(), "", "npm run build", "k").unwrap();
        assert!(f.contains("RUN --mount=type=cache,id=hosty-k,target=/cache npm ci --cache /cache/npm\n"), "{f}");
    }
    #[tokio::test]
    async fn cancel_stops_a_command() {
        let d = tempfile::tempdir().unwrap();
        let log = Log::create(&d.path().join("l")).await.unwrap();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            c2.cancel();
        });
        let mut c = Command::new(if cfg!(windows) { "ping" } else { "sleep" });
        c.args(if cfg!(windows) { &["-n", "30", "127.0.0.1"][..] } else { &["30"] });
        let e = tokio::time::timeout(std::time::Duration::from_secs(5), run(c, &log, &cancel)).await;
        assert_eq!(e.unwrap().unwrap_err().to_string(), "canceled");
    }
}
