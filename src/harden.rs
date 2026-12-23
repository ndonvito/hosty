//! Security of the server itself: firewall, updates, fail2ban and SSH. The
//! work is done by packaging/lib/harden, which the installer uses too.
use crate::Ctx;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::process::Command;

const SCRIPT: &str = "/usr/local/lib/hosty/harden";
const STEPS: [&str; 4] = ["firewall", "updates", "fail2ban", "ssh"];

/// hosty itself may not touch these things, so systemd runs the script.
async fn run(unit: Option<&str>, args: &[&str]) -> Result<String> {
    let mut c = Command::new("systemd-run");
    c.args(["-q", "--collect", "--wait", "--pipe"]);
    if let Some(u) = unit {
        c.arg(format!("--unit={u}"));
    }
    let o = c.arg("bash").arg(SCRIPT).args(args).output().await.context("this server cannot be secured from here")?;
    let error = String::from_utf8_lossy(&o.stderr);
    ensure!(o.status.success(), "{}", error.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("that did not work").trim());
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

pub async fn status(ctx: &Ctx) -> Result<Value> {
    let s: Value = serde_json::from_str(&run(None, &["status"]).await?).context("cannot read the state of this server")?;
    ctx.db.set_setting("secured", if secured(&s) { "yes" } else { "no" }.into()).await?;
    Ok(s)
}
/// Who controls the server and which SSH keys open it, one per line.
pub async fn keys() -> Result<String> {
    run(None, &["keys"]).await
}
/// Whether the steps that everybody should take are done. fail2ban adds little
/// once SSH only takes keys, and it needs memory.
fn secured(s: &Value) -> bool {
    let firewall = s["firewall"]["on"] == true || s["firewall"]["other"].as_str().is_some_and(|o| !o.is_empty());
    firewall && s["updates"]["on"] == true && s["ssh"]["state"] == "keys"
}

pub fn check(step: &str, action: &str) -> Result<()> {
    ensure!(STEPS.contains(&step), "there is no such step");
    ensure!(matches!(action, "on" | "off") || step == "ssh" && action == "keep", "this step cannot do that");
    Ok(())
}
/// One at a time, because they install packages and change the same files.
pub async fn apply(step: &str, action: &str) -> Result<()> {
    check(step, action)?;
    let busy = Command::new("systemctl").args(["is-active", "-q", "hosty-harden.service"]).status().await.is_ok_and(|s| s.success());
    ensure!(!busy, "another step is still running. Wait until it is done.");
    run(Some("hosty-harden"), &[step, action]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_known_steps_run() {
        assert!(check("ssh", "keep").is_ok() && check("firewall", "off").is_ok());
        assert!(check("firewall", "keep").is_err() && check("status", "").is_err() && check("ssh", "on; reboot").is_err());
    }
    #[test]
    fn a_trial_is_not_done_yet() {
        let s = |on: bool, other: &str, ssh: &str| json!({"firewall": {"on": on, "other": other}, "updates": {"on": true}, "fail2ban": {"on": false}, "ssh": {"state": ssh}});
        assert!(secured(&s(true, "", "keys")) && secured(&s(false, "firewalld", "keys")));
        assert!(!secured(&s(true, "", "trial")) && !secured(&s(false, "", "keys")));
    }
}
