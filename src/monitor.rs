//! Live resource use, read straight from the kernel. CPU values are running
//! totals: the dashboard compares two samples, so nothing is kept here.
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Default, Debug, PartialEq)]
pub struct Server {
    pub cores: usize,
    /// Clock ticks since boot: (busy, all).
    pub cpu: Option<(u64, u64)>,
    /// Bytes: (used, total).
    pub memory: Option<(u64, u64)>,
    pub disk: Option<(u64, u64)>,
    pub uptime: Option<u64>,
}
#[derive(Serialize, Default)]
pub struct Usage {
    /// Microseconds of CPU time since the container started.
    pub cpu_usec: Option<u64>,
    pub memory: Option<u64>,
    /// Bytes: (received, sent).
    pub network: Option<(u64, u64)>,
}

fn read(p: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(p).ok()
}
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse().ok())
}

fn cpu(stat: &str) -> Option<(u64, u64)> {
    // user nice system idle iowait irq softirq steal
    let v: Vec<u64> = stat.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    let all = v.iter().sum();
    Some((all - v.get(3)? - v.get(4)?, all))
}
fn memory(info: &str) -> Option<(u64, u64)> {
    let total = field(info, "MemTotal:")? * 1024;
    Some((total.saturating_sub(field(info, "MemAvailable:")? * 1024), total))
}
fn network(dev: &str) -> (u64, u64) {
    dev.lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(name, _)| name.trim() != "lo")
        .fold((0, 0), |(r, s), (_, v)| {
            let v: Vec<u64> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            (r + v.first().unwrap_or(&0), s + v.get(8).unwrap_or(&0))
        })
}

#[cfg(unix)]
fn disk(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs only writes to the struct we pass, and `c` is a valid path.
    let s = unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c.as_ptr(), &mut s) == 0).then_some(s)?
    };
    #[allow(clippy::unnecessary_cast)]
    let (unit, all, free) = (s.f_frsize as u64, s.f_blocks as u64, s.f_bfree as u64);
    Some(((all - free) * unit, all * unit))
}
#[cfg(not(unix))]
fn disk(_: &Path) -> Option<(u64, u64)> {
    None
}

pub fn server(data_dir: &Path) -> Server {
    Server {
        cores: std::thread::available_parallelism().map_or(1, Into::into),
        cpu: read("/proc/stat").and_then(|s| cpu(&s)),
        memory: read("/proc/meminfo").and_then(|s| memory(&s)),
        disk: disk(data_dir),
        uptime: read("/proc/uptime").and_then(|s| s.split('.').next()?.parse().ok()),
    }
}
pub fn container(pid: i64) -> Usage {
    let path = read(format!("/proc/{pid}/cgroup")).and_then(|s| Some(s.lines().find_map(|l| l.strip_prefix("0::/"))?.to_owned()));
    Usage {
        network: read(format!("/proc/{pid}/net/dev")).map(|s| network(&s)),
        ..path.and_then(|p| group(&p)).unwrap_or_default()
    }
}
/// The group Docker made for a container. None when it is somewhere else.
pub fn container_group(id: &str) -> Option<Usage> {
    group(&format!("system.slice/docker-{id}.scope")).or_else(|| group(&format!("docker/{id}")))
}
/// What all processes of a control group use together.
pub fn group(path: &str) -> Option<Usage> {
    let get = |f: &str| read(format!("/sys/fs/cgroup/{path}/{f}"));
    let current = get("memory.current")?.trim().parse::<u64>().ok()?;
    let memory = current.saturating_sub(get("memory.stat").map_or(0, |s| cache(&s)));
    Some(Usage { cpu_usec: get("cpu.stat").and_then(|s| field(&s, "usage_usec ")), memory: Some(memory), network: None })
}
/// Copies of files that the kernel drops when memory is needed. They do not
/// count as used, just as in the number for the whole server.
fn cache(stat: &str) -> u64 {
    ["inactive_file ", "active_file ", "slab_reclaimable "].iter().filter_map(|f| field(stat, f)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_kernel_files() {
        assert_eq!(cpu("cpu  10 0 20 60 10 0 0 0 5 0\ncpu0 1"), Some((30, 100)));
        assert_eq!(memory("MemTotal: 100 kB\nMemFree: 5 kB\nMemAvailable: 40 kB\n"), Some((61440, 102400)));
        assert_eq!(cache("anon 5\nfile 90\ninactive_file 10\nactive_file 20\nslab_reclaimable 3\nslab 9\n"), 33);
        let dev = "Inter-| Receive\n face |bytes\n    lo: 9 0 0 0 0 0 0 0 9 0\n  eth0: 100 1 0 0 0 0 0 0 250 2\n";
        assert_eq!(network(dev), (100, 250));
    }
}
