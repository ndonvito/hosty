//! The programs hosty depends on, what everything on the server uses, and
//! restarting any of it.
use crate::{Ctx, db, docker::Owner, monitor, notify, upgrade};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::collections::HashMap;
use tokio::process::Command;

/// (id, systemd unit)
const UNITS: [(&str, &str); 3] = [("hosty", "hosty.service"), ("docker", "docker.service"), ("fail2ban", "fail2ban.service")];

#[derive(Serialize, Debug, PartialEq)]
pub struct Service {
    pub id: &'static str,
    /// What systemd says: active, activating, inactive, failed...
    pub state: String,
    /// Changes with every start.
    pub started: String,
}

/// What this server has of them, from the output of `systemctl show`.
fn parse(text: &str) -> Vec<Service> {
    text.split("\n\n")
        .filter_map(|block| {
            let get = |k: &str| block.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).unwrap_or_default();
            let (id, _) = UNITS.into_iter().find(|u| u.1 == get("Id"))?;
            (get("LoadState") == "loaded").then(|| Service { id, state: get("ActiveState").into(), started: get("ActiveEnterTimestampMonotonic").into() })
        })
        .collect()
}
pub async fn list() -> Vec<Service> {
    let o = Command::new("systemctl").args(["show", "-p", "Id,LoadState,ActiveState,ActiveEnterTimestampMonotonic"]).args(UNITS.map(|u| u.1)).output().await;
    o.map(|o| parse(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

/// Work that a restart would interrupt.
#[derive(Serialize)]
pub struct Busy {
    pub deployments: i64,
    pub backups: i64,
    pub restoring: bool,
    pub upgrading: bool,
}
pub async fn busy(ctx: &Ctx) -> Result<Busy> {
    let (deployments, backups) = ctx
        .db
        .read(|c| {
            let n = |q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0));
            Ok((n("SELECT count(*) FROM deployments WHERE status='running'")?, n("SELECT count(*) FROM backups WHERE status='running'")?))
        })
        .await?;
    let restoring = ctx.restores().values().any(|r| r.0 == "running");
    Ok(Busy { deployments, backups, restoring, upgrading: upgrade::busy().await })
}

pub async fn restart(ctx: &Ctx, id: &str) -> Result<()> {
    let args: Vec<&str> = match UNITS.iter().find(|u| u.0 == id) {
        Some(u) => vec!["restart", u.1],
        None if id == "server" => vec!["reboot"],
        None => bail!("there is nothing with this name to restart"),
    };
    let b = busy(ctx).await?;
    ensure!(!b.upgrading, "hosty is being upgraded. Wait until that is done.");
    ensure!(!b.restoring || id == "fail2ban", "a backup is being restored, and stopping it could damage the data. Wait until that is done.");
    // hosty is not allowed to do this itself, and must not stop its own command.
    let mut c = Command::new("systemd-run");
    c.args(["-q", "--collect", &format!("--unit=hosty-restart-{id}")]);
    // These two end this program; the others report whether they worked.
    if id != "hosty" && id != "server" {
        c.args(["--wait", "--pipe"]);
    } else {
        // Time for the answer to reach the browser.
        c.args(["--on-active=1", "--timer-property=AccuracySec=100ms"]);
    }
    let o = c.arg("systemctl").args(args).output().await.context("cannot ask the system to restart it")?;
    ensure!(o.status.success(), "restarting did not work: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

/// One thing that runs on this server.
#[derive(Serialize, Debug, PartialEq, Clone)]
pub struct Item {
    /// app, database, container, service or build
    pub kind: &'static str,
    pub id: String,
    pub name: String,
    pub project: String,
    /// Microseconds since it started, so two answers give the current use.
    pub cpu_usec: u64,
    pub memory: u64,
}
#[derive(Serialize)]
pub struct Consumers {
    /// Microseconds on the server's own clock.
    pub at: u64,
    pub cores: usize,
    /// CPU time of the whole server, in microseconds.
    pub cpu_usec: Option<u64>,
    pub memory: Option<(u64, u64)>,
    pub items: Vec<Item>,
}

pub async fn consumers(ctx: &Ctx) -> Result<Consumers> {
    // Without Docker the rest is still worth showing.
    let containers = ctx.docker.running().await.unwrap_or_default();
    let names: HashMap<String, (String, String)> = ctx
        .db
        .read(|c| {
            let q = "SELECT x.id,x.name,p.name FROM (SELECT id,name,project_id FROM apps UNION ALL SELECT id,name,project_id FROM databases) x JOIN projects p ON p.id=x.project_id";
            Ok(db::rows(c, q, [], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?.into_iter().collect())
        })
        .await?;
    let mut items: Vec<Item> = vec![];
    for c in containers {
        let u = match monitor::container_group(&c.id) {
            Some(u) => u,
            None => match ctx.docker.inspect(&c.id).await.ok().flatten().and_then(|s| s.pid) {
                Some(p) => monitor::container(p),
                None => continue,
            },
        };
        let (kind, id) = match c.owner {
            Owner::App(id) => ("app", id),
            Owner::Database(id) => ("database", id),
            Owner::None => ("container", c.name.clone()),
        };
        add(&mut items, kind, id, c.name, &names, &u);
    }
    for (kind, id, path) in [
        ("service", "hosty", "system.slice/hosty.service"),
        ("service", "docker", "system.slice/docker.service"),
        ("service", "docker", "system.slice/containerd.service"),
        ("service", "fail2ban", "system.slice/fail2ban.service"),
        ("build", "build", "hostybuild.slice"),
    ] {
        if let Some(u) = monitor::group(path) {
            add(&mut items, kind, id.into(), id.into(), &names, &u);
        }
    }
    let s = monitor::server(&ctx.cfg.data_dir);
    // The kernel counts in hundredths of a second.
    Ok(Consumers { at: ctx.started.elapsed().as_micros() as u64, cores: s.cores, cpu_usec: s.cpu.map(|c| c.0 * 10_000), memory: s.memory, items })
}
/// Several containers of one app count together.
fn add(items: &mut Vec<Item>, kind: &'static str, id: String, name: String, names: &HashMap<String, (String, String)>, u: &monitor::Usage) {
    let (cpu, memory) = (u.cpu_usec.unwrap_or(0), u.memory.unwrap_or(0));
    if let Some(i) = items.iter_mut().find(|i| i.kind == kind && i.id == id) {
        i.cpu_usec += cpu;
        i.memory += memory;
        return;
    }
    let (name, project) = names.get(&id).cloned().unwrap_or((name, String::new()));
    items.push(Item { kind, id, name, project, cpu_usec: cpu, memory });
}

/// Tells the owner's channels, because the sites may be away for a moment.
pub fn announce(ctx: &Ctx, id: &str, who: &str) {
    let what = match id {
        "server" => "The server is being restarted",
        "docker" => "Docker is being restarted",
        "hosty" => "hosty is being restarted",
        _ => return,
    };
    notify::send(ctx, notify::Event::News, notify::Level::Info, notify::About::Server, what, &format!("By {who}."));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_what_systemd_says() {
        let t = "Id=hosty.service\nLoadState=loaded\nActiveState=active\nActiveEnterTimestampMonotonic=5\n\nId=docker.service\nLoadState=loaded\nActiveState=failed\nActiveEnterTimestampMonotonic=0\n\nId=fail2ban.service\nLoadState=not-found\nActiveState=inactive\n";
        let v = parse(t);
        assert_eq!(v.len(), 2, "fail2ban is not installed");
        assert_eq!((v[0].id, v[0].started.as_str(), v[1].state.as_str()), ("hosty", "5", "failed"));
    }
    #[test]
    fn containers_of_one_app_count_together() {
        let names = HashMap::from([("a".to_string(), ("Shop".to_string(), "Mine".to_string()))]);
        let mut v = vec![];
        let u = |m| monitor::Usage { cpu_usec: Some(3), memory: Some(m), network: None };
        add(&mut v, "app", "a".into(), "a-web".into(), &names, &u(10));
        add(&mut v, "app", "a".into(), "a-db".into(), &names, &u(5));
        add(&mut v, "container", "other".into(), "other".into(), &names, &u(1));
        assert_eq!(v[0], Item { kind: "app", id: "a".into(), name: "Shop".into(), project: "Mine".into(), cpu_usec: 6, memory: 15 });
        assert_eq!((v.len(), v[1].name.as_str()), (2, "other"));
    }
}
