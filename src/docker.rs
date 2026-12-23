//! Everything hosty asks of Docker, behind a trait so deploys can be tested
//! without it.
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use bollard::{
    Docker,
    container::LogOutput,
    errors::Error as DockerError,
    models::{
        ContainerCreateBody, EndpointSettings, ExecConfig, HostConfig, HostConfigLogConfig, Mount,
        MountType, NetworkCreateRequest, NetworkingConfig, PortBinding, RestartPolicy, RestartPolicyNameEnum,
        VolumeCreateRequest,
    },
    exec::{ResizeExecOptions, StartExecOptions, StartExecResults},
    query_parameters::{
        CreateContainerOptionsBuilder, CreateImageOptionsBuilder, EventsOptionsBuilder,
        ListContainersOptionsBuilder, LogsOptionsBuilder, RemoveContainerOptionsBuilder,
        PruneBuildOptionsBuilder, PruneImagesOptionsBuilder, RemoveImageOptionsBuilder, RemoveVolumeOptions, StopContainerOptionsBuilder,
    },
};
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use std::{collections::HashMap, net::IpAddr, path::PathBuf, pin::Pin, time::Duration};

pub const LABEL_APP: &str = "hosty.app";
pub const LABEL_DEPLOYMENT: &str = "hosty.deployment";
pub const LABEL_DATABASE: &str = "hosty.database";
const LABEL_VOLUME: &str = "hosty.volume";

#[derive(Clone, Debug, Default)]
pub struct RunSpec {
    pub name: String,
    pub image: String,
    pub network: String,
    /// Name other apps of the project can use to reach this one.
    pub alias: String,
    pub env: Vec<String>,
    pub start_cmd: String,
    /// (Docker volume, path in the container)
    pub volumes: Vec<(String, String)>,
    pub cpus: Option<f64>,
    pub memory_mb: Option<i64>,
    pub app: String,
    pub deployment: String,
    /// Set for databases, which have no app.
    pub database: String,
    /// (port of the server, port of the container)
    pub publish: Option<(u16, u16)>,
}
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub running: bool,
    pub ip: Option<IpAddr>,
    pub pid: Option<i64>,
    pub exit_code: i64,
    pub out_of_memory: bool,
    pub restarts: i64,
}
pub struct Managed {
    pub id: String,
    /// The app, or the database.
    pub app: String,
    pub name: String,
    pub running: bool,
}
/// A container that runs now, whoever started it.
pub struct Running {
    pub id: String,
    pub name: String,
    pub owner: Owner,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    App(String),
    Database(String),
    /// Not made by hosty.
    None,
}
/// A volume on this server's own disk.
#[derive(Clone, Debug)]
pub struct Volume {
    pub name: String,
    /// The Compose project that made it.
    pub compose: Option<String>,
    /// Made by hosty for an app or a database.
    pub ours: bool,
    pub path: PathBuf,
}
/// An open shell inside a container.
pub struct Terminal {
    pub id: String,
    pub output: BoxStream<'static, bytes::Bytes>,
    pub input: Pin<Box<dyn tokio::io::AsyncWrite + Send>>,
}
const MAX_OUTPUT: usize = 64 * 1024;

#[async_trait]
pub trait Engine: Send + Sync {
    async fn ping(&self) -> Result<String>;
    async fn ensure_network(&self, name: &str) -> Result<()>;
    async fn ensure_volume(&self, name: &str) -> Result<()>;
    async fn remove_volume(&self, name: &str) -> Result<()>;
    async fn run(&self, spec: &RunSpec) -> Result<String>;
    /// None when the container does not exist.
    async fn inspect(&self, id: &str) -> Result<Option<Status>>;
    async fn start(&self, id: &str) -> Result<()>;
    async fn stop(&self, id: &str) -> Result<()>;
    async fn remove(&self, id: &str) -> Result<()>;
    async fn list(&self) -> Result<Vec<Managed>>;
    async fn databases(&self) -> Result<Vec<Managed>>;
    async fn running(&self) -> Result<Vec<Running>>;
    async fn volumes(&self) -> Result<Vec<Volume>>;
    /// Slow: every file is looked at.
    async fn volume_size(&self, v: &Volume) -> Result<i64>;
    /// Bytes that containers wrote outside their volumes.
    async fn written(&self) -> Result<Vec<(Owner, i64)>>;
    /// Whether containers go on while Docker itself restarts.
    async fn keeps_containers(&self) -> bool;
    async fn pause(&self, id: &str) -> Result<()>;
    async fn unpause(&self, id: &str) -> Result<()>;
    /// Runs a shell command in a container: (exit code, last output).
    async fn exec(&self, id: &str, command: &str, limit: Duration) -> Result<(i64, String)>;
    async fn terminal(&self, id: &str) -> Result<Terminal>;
    async fn resize(&self, terminal: &str, columns: u16, rows: u16) -> Result<()>;
    /// Removes images that no container uses and nothing names, and old build
    /// data. Returns the bytes freed.
    async fn clean(&self) -> Result<i64>;
    async fn exposed_ports(&self, image: &str) -> Result<Vec<u16>>;
    async fn pull(&self, image: &str) -> Result<()>;
    async fn tag(&self, image: &str, tag: &str) -> Result<()>;
    async fn remove_image(&self, image: &str) -> Result<()>;
    /// TCP ports a process listens on: (port, reachable from outside).
    async fn listening(&self, pid: i64) -> Vec<(u16, bool)>;
    fn logs(&self, id: &str, tail: u32, follow: bool) -> BoxStream<'static, String>;
    /// Yields whenever one of our containers starts or stops.
    fn events(&self) -> BoxStream<'static, ()>;
}

pub struct RealDocker(Docker);

fn missing(e: &DockerError) -> bool {
    matches!(e, DockerError::DockerResponseServerError { status_code: 404, .. })
}
fn unchanged(e: &DockerError) -> bool {
    matches!(e, DockerError::DockerResponseServerError { status_code: 304 | 404, .. })
}

fn owner(labels: Option<HashMap<String, String>>) -> Owner {
    let mut l = labels.unwrap_or_default();
    match (l.remove(LABEL_APP).or_else(|| l.remove("hosty.compose")), l.remove(LABEL_DATABASE)) {
        (_, Some(d)) => Owner::Database(d),
        (Some(a), _) => Owner::App(a),
        _ => Owner::None,
    }
}

impl RealDocker {
    pub fn connect() -> Result<Self> {
        Ok(Self(Docker::connect_with_local_defaults().context("cannot connect to Docker")?))
    }
    async fn labelled(&self, label: &str) -> Result<Vec<Managed>> {
        let f = HashMap::from([("label".to_string(), vec![label.to_string()])]);
        let o = ListContainersOptionsBuilder::default().all(true).filters(&f).build();
        let all = self.0.list_containers(Some(o)).await?.into_iter();
        Ok(all
            .filter_map(|c| {
                Some(Managed {
                    running: c.state.is_some_and(|s| s.to_string() == "running" || s.to_string() == "paused"),
                    name: c.names.and_then(|n| n.into_iter().next()).unwrap_or_default().trim_start_matches('/').into(),
                    id: c.id?,
                    app: c.labels?.remove(label)?,
                })
            })
            .collect())
    }
}

#[async_trait]
impl Engine for RealDocker {
    async fn ping(&self) -> Result<String> {
        Ok(self.0.version().await?.version.unwrap_or_default())
    }
    async fn ensure_network(&self, name: &str) -> Result<()> {
        match self.0.inspect_network(name, None).await {
            Ok(_) => return Ok(()),
            Err(e) if missing(&e) => {}
            Err(e) => return Err(e.into()),
        }
        self.0
            .create_network(NetworkCreateRequest {
                name: name.into(),
                driver: Some("bridge".into()),
                ..Default::default()
            })
            .await?;
        Ok(())
    }
    async fn ensure_volume(&self, name: &str) -> Result<()> {
        // Docker returns the existing volume when there is one.
        self.0
            .create_volume(VolumeCreateRequest {
                name: Some(name.into()),
                labels: Some(HashMap::from([(LABEL_VOLUME.into(), "1".into())])),
                ..Default::default()
            })
            .await?;
        Ok(())
    }
    async fn remove_volume(&self, name: &str) -> Result<()> {
        match self.0.remove_volume(name, None::<RemoveVolumeOptions>).await {
            Err(e) if !missing(&e) => Err(e.into()),
            _ => Ok(()),
        }
    }
    async fn run(&self, s: &RunSpec) -> Result<String> {
        let mounts = s.volumes.iter().map(|(v, p)| Mount {
            target: Some(p.clone()),
            source: Some(v.clone()),
            typ: Some(MountType::VOLUME),
            ..Default::default()
        });
        let memory = s.memory_mb.map(|m| m * 1024 * 1024);
        let body = ContainerCreateBody {
            image: Some(s.image.clone()),
            env: Some(s.env.clone()),
            cmd: (!s.start_cmd.is_empty()).then(|| vec![s.start_cmd.clone()]),
            entrypoint: (!s.start_cmd.is_empty()).then(|| vec!["/bin/sh".into(), "-c".into()]),
            labels: Some(if s.database.is_empty() {
                HashMap::from([(LABEL_APP.into(), s.app.clone()), (LABEL_DEPLOYMENT.into(), s.deployment.clone())])
            } else {
                HashMap::from([(LABEL_DATABASE.into(), s.database.clone())])
            }),
            exposed_ports: s.publish.map(|(_, c)| vec![format!("{c}/tcp")]),
            host_config: Some(HostConfig {
                mounts: Some(mounts.collect()),
                memory,
                memory_swap: memory.map(|m| m * 2),
                nano_cpus: s.cpus.map(|c| (c * 1e9) as i64),
                pids_limit: Some(4096),
                port_bindings: s.publish.map(|(host, c)| {
                    HashMap::from([(format!("{c}/tcp"), Some(vec![PortBinding { host_ip: None, host_port: Some(host.to_string()) }]))])
                }),
                network_mode: Some(s.network.clone()),
                restart_policy: Some(RestartPolicy {
                    name: Some(RestartPolicyNameEnum::UNLESS_STOPPED),
                    maximum_retry_count: None,
                }),
                log_config: Some(HostConfigLogConfig {
                    typ: Some("local".into()),
                    config: Some(HashMap::from([
                        ("max-size".into(), "10m".into()),
                        ("max-file".into(), "3".into()),
                    ])),
                }),
                ..Default::default()
            }),
            networking_config: Some(NetworkingConfig {
                endpoints_config: Some(HashMap::from([(
                    s.network.clone(),
                    EndpointSettings {
                        aliases: Some(vec![s.alias.clone()]),
                        ..Default::default()
                    },
                )])),
            }),
            ..Default::default()
        };
        let opts = CreateContainerOptionsBuilder::default().name(&s.name).build();
        let id = self.0.create_container(Some(opts), body).await?.id;
        if let Err(e) = self.0.start_container(&id, None).await {
            _ = self.remove(&id).await;
            bail!("the container could not start: {e}");
        }
        Ok(id)
    }
    async fn inspect(&self, id: &str) -> Result<Option<Status>> {
        let c = match self.0.inspect_container(id, None).await {
            Ok(c) => c,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let st = c.state.unwrap_or_default();
        let ip = c
            .network_settings
            .and_then(|n| n.networks)
            .and_then(|n| n.into_values().find_map(|e| e.ip_address?.parse().ok()));
        Ok(Some(Status {
            running: st.running.unwrap_or(false) && !st.restarting.unwrap_or(false),
            ip,
            pid: st.pid.filter(|p| *p > 0),
            exit_code: st.exit_code.unwrap_or(0),
            out_of_memory: st.oom_killed.unwrap_or(false),
            restarts: c.restart_count.unwrap_or(0),
        }))
    }
    async fn start(&self, id: &str) -> Result<()> {
        self.0.start_container(id, None).await?;
        Ok(())
    }
    async fn stop(&self, id: &str) -> Result<()> {
        let o = StopContainerOptionsBuilder::default().t(20).build();
        match self.0.stop_container(id, Some(o)).await {
            Err(e) if !unchanged(&e) => Err(e.into()),
            _ => Ok(()),
        }
    }
    async fn remove(&self, id: &str) -> Result<()> {
        let o = RemoveContainerOptionsBuilder::default().force(true).build();
        match self.0.remove_container(id, Some(o)).await {
            Err(e) if !missing(&e) => Err(e.into()),
            _ => Ok(()),
        }
    }
    async fn list(&self) -> Result<Vec<Managed>> {
        self.labelled(LABEL_APP).await
    }
    async fn databases(&self) -> Result<Vec<Managed>> {
        self.labelled(LABEL_DATABASE).await
    }
    async fn keeps_containers(&self) -> bool {
        self.0.info().await.is_ok_and(|i| i.live_restore_enabled == Some(true))
    }
    async fn running(&self) -> Result<Vec<Running>> {
        let all = self.0.list_containers(None::<bollard::query_parameters::ListContainersOptions>).await?;
        Ok(all
            .into_iter()
            .filter_map(|c| {
                let owner = owner(c.labels);
                Some(Running { id: c.id?, name: c.names.and_then(|n| n.into_iter().next()).unwrap_or_default().trim_start_matches('/').into(), owner })
            })
            .collect())
    }
    async fn volumes(&self) -> Result<Vec<Volume>> {
        let all = self.0.list_volumes(None::<bollard::query_parameters::ListVolumesOptions>).await?.volumes.unwrap_or_default();
        // Those with options can be on another computer.
        Ok(all
            .into_iter()
            .filter(|v| v.driver == "local" && v.options.is_empty())
            .map(|mut v| Volume { ours: v.labels.contains_key(LABEL_VOLUME), compose: v.labels.remove("com.docker.compose.project"), path: v.mountpoint.into(), name: v.name })
            .collect())
    }
    async fn volume_size(&self, v: &Volume) -> Result<i64> {
        let p = v.path.clone();
        Ok(tokio::task::spawn_blocking(move || crate::disk::folder(&p)).await?)
    }
    async fn written(&self) -> Result<Vec<(Owner, i64)>> {
        // Adding this up takes longer than other questions to Docker.
        let slow = self.0.clone().with_timeout(Duration::from_secs(1800));
        let all = slow.list_containers(Some(ListContainersOptionsBuilder::default().all(true).size(true).build())).await?;
        Ok(all.into_iter().filter_map(|c| Some((owner(c.labels), c.size_rw?))).collect())
    }
    async fn pause(&self, id: &str) -> Result<()> {
        Ok(self.0.pause_container(id).await?)
    }
    async fn unpause(&self, id: &str) -> Result<()> {
        match self.0.unpause_container(id).await {
            // Not paused, or gone.
            Err(e) if !missing(&e) && !matches!(&e, DockerError::DockerResponseServerError { status_code: 409 | 500, .. }) => Err(e.into()),
            _ => Ok(()),
        }
    }
    async fn exec(&self, id: &str, command: &str, limit: Duration) -> Result<(i64, String)> {
        let x = ExecConfig {
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            cmd: Some(vec!["/bin/sh".into(), "-c".into(), command.into()]),
            ..Default::default()
        };
        let x = self.0.create_exec(id, x).await?.id;
        let StartExecResults::Attached { mut output, .. } = self.0.start_exec(&x, None).await? else { bail!("cannot read the command's output") };
        let mut out = vec![];
        let read = async {
            while let Some(l) = output.next().await {
                let Ok(l) = l else { break };
                out.extend_from_slice(&l.into_bytes());
                if out.len() > 2 * MAX_OUTPUT {
                    out.drain(..out.len() - MAX_OUTPUT);
                }
            }
        };
        let in_time = tokio::time::timeout(limit, read).await.is_ok();
        let start = out.len().saturating_sub(MAX_OUTPUT);
        let text = String::from_utf8_lossy(&out[start..]).trim().to_owned();
        if !in_time {
            bail!("the command did not finish within {} seconds. {text}", limit.as_secs());
        }
        Ok((self.0.inspect_exec(&x).await?.exit_code.unwrap_or(-1), text))
    }
    async fn terminal(&self, id: &str) -> Result<Terminal> {
        let x = ExecConfig {
            attach_stdin: Some(true),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            tty: Some(true),
            env: Some(vec!["TERM=xterm-256color".into()]),
            cmd: Some(vec!["/bin/sh".into(), "-c".into(), "command -v bash >/dev/null && exec bash || exec sh".into()]),
            ..Default::default()
        };
        let x = self.0.create_exec(id, x).await?.id;
        let o = StartExecOptions { tty: true, ..Default::default() };
        let StartExecResults::Attached { output, input } = self.0.start_exec(&x, Some(o)).await? else { bail!("cannot open a terminal") };
        let output = output.take_while(|l| std::future::ready(l.is_ok())).filter_map(|l| async { l.ok().map(LogOutput::into_bytes) }).boxed();
        Ok(Terminal { id: x, output, input })
    }
    async fn resize(&self, terminal: &str, columns: u16, rows: u16) -> Result<()> {
        Ok(self.0.resize_exec(terminal, ResizeExecOptions { height: rows, width: columns }).await?)
    }
    async fn clean(&self) -> Result<i64> {
        let f = HashMap::from([("dangling", vec!["true"])]);
        let images = self.0.prune_images(Some(PruneImagesOptionsBuilder::default().filters(&f).build())).await?;
        let f = HashMap::from([("until", vec!["168h"])]);
        let build = self.0.prune_build(Some(PruneBuildOptionsBuilder::default().all(true).filters(&f).build())).await?;
        Ok(images.space_reclaimed.unwrap_or(0) + build.space_reclaimed.unwrap_or(0))
    }
    async fn exposed_ports(&self, image: &str) -> Result<Vec<u16>> {
        let i = self.0.inspect_image(image, None::<bollard::query_parameters::InspectImageOptions>).await?;
        let mut p: Vec<u16> = i
            .config
            .and_then(|c| c.exposed_ports)
            .unwrap_or_default()
            .iter()
            .filter_map(|p| p.strip_suffix("/tcp").unwrap_or(p).parse().ok())
            .collect();
        p.sort_unstable();
        Ok(p)
    }
    async fn pull(&self, image: &str) -> Result<()> {
        // Without a tag Docker would download every tag of the repository.
        let last = image.rsplit('/').next().unwrap_or(image);
        let full = if last.contains([':', '@']) { image.into() } else { format!("{image}:latest") };
        let o = CreateImageOptionsBuilder::default().from_image(&full).build();
        self.0.create_image(Some(o), None, None).try_for_each(|_| async { Ok(()) }).await?;
        Ok(())
    }
    async fn tag(&self, image: &str, tag: &str) -> Result<()> {
        let (repo, t) = tag.rsplit_once(':').context("a tag needs a name and a version")?;
        let o = bollard::query_parameters::TagImageOptionsBuilder::default().repo(repo).tag(t).build();
        self.0.tag_image(image, Some(o)).await?;
        Ok(())
    }
    async fn remove_image(&self, image: &str) -> Result<()> {
        let o = RemoveImageOptionsBuilder::default().build();
        match self.0.remove_image(image, Some(o), None).await {
            Err(e) if !missing(&e) => Err(e.into()),
            _ => Ok(()),
        }
    }
    async fn listening(&self, pid: i64) -> Vec<(u16, bool)> {
        let mut out = vec![];
        for f in ["tcp", "tcp6"] {
            if let Ok(t) = tokio::fs::read_to_string(format!("/proc/{pid}/net/{f}")).await {
                out.extend(parse_listening(&t));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
    fn logs(&self, id: &str, tail: u32, follow: bool) -> BoxStream<'static, String> {
        let o = LogsOptionsBuilder::default()
            .stdout(true)
            .stderr(true)
            .follow(follow)
            .timestamps(true)
            .tail(&tail.to_string())
            .build();
        let (docker, id) = (self.0.clone(), id.to_owned());
        futures_util::stream::once(async move { docker.logs(&id, Some(o)).boxed() })
            .flatten()
            .filter_map(|l| async move {
                Some(String::from_utf8_lossy(&l.ok()?.into_bytes()).trim_end().to_owned())
            })
            .boxed()
    }
    fn events(&self) -> BoxStream<'static, ()> {
        let f = HashMap::from([
            ("type".to_string(), vec!["container".to_string()]),
            ("event".to_string(), vec!["start".into(), "die".into()]),
            ("label".to_string(), vec![LABEL_APP.to_string()]),
        ]);
        let o = EventsOptionsBuilder::default().filters(&f).build();
        let docker = self.0.clone();
        futures_util::stream::once(async move { docker.events(Some(o)).boxed() })
            .flatten()
            .take_while(|e| std::future::ready(e.is_ok()))
            .map(|_| ())
            .boxed()
    }
}

/// Reads /proc/<pid>/net/tcp. State 0A means listening.
fn parse_listening(t: &str) -> Vec<(u16, bool)> {
    t.lines()
        .skip(1)
        .filter_map(|l| {
            let mut f = l.split_whitespace().skip(1);
            let (addr, port) = f.next()?.split_once(':')?;
            (f.nth(1)? == "0A").then_some(())?;
            // Docker's own DNS helper listens on 127.0.0.11.
            (addr != "0B00007F").then_some(())?;
            let local = addr == "0100007F" || addr == "00000000000000000000000001000000";
            Some((u16::from_str_radix(port, 16).ok()?, !local))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_proc_net_tcp() {
        let t = "  sl  local_address rem_address   st\n\
                 0: 00000000:0BB8 00000000:0000 0A 0\n\
                 1: 0100007F:1F90 00000000:0000 0A 0\n\
                 2: 0B00007F:A1B2 00000000:0000 0A 0\n\
                 3: 0500000A:0BB8 0100000A:C001 01 0\n";
        assert_eq!(super::parse_listening(t), [(3000, true), (8080, false)]);
    }
}
