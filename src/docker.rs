//! Everything hosty asks of Docker, behind a trait so deploys can be tested
//! without it.
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use bollard::{
    Docker,
    errors::Error as DockerError,
    models::{
        ContainerCreateBody, EndpointSettings, HostConfig, HostConfigLogConfig, Mount,
        MountType, NetworkCreateRequest, NetworkingConfig, RestartPolicy, RestartPolicyNameEnum,
        VolumeCreateRequest,
    },
    query_parameters::{
        CreateContainerOptionsBuilder, CreateImageOptionsBuilder, EventsOptionsBuilder,
        ListContainersOptionsBuilder, LogsOptionsBuilder, RemoveContainerOptionsBuilder,
        RemoveImageOptionsBuilder, RemoveVolumeOptions, StopContainerOptionsBuilder,
    },
};
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use std::{collections::HashMap, net::IpAddr};

pub const LABEL_APP: &str = "hosty.app";
pub const LABEL_DEPLOYMENT: &str = "hosty.deployment";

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
    pub app: String,
}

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

impl RealDocker {
    pub fn connect() -> Result<Self> {
        Ok(Self(Docker::connect_with_local_defaults().context("cannot connect to Docker")?))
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
                labels: Some(HashMap::from([("hosty.volume".into(), "1".into())])),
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
            labels: Some(HashMap::from([
                (LABEL_APP.into(), s.app.clone()),
                (LABEL_DEPLOYMENT.into(), s.deployment.clone()),
            ])),
            host_config: Some(HostConfig {
                mounts: Some(mounts.collect()),
                memory,
                memory_swap: memory.map(|m| m * 2),
                nano_cpus: s.cpus.map(|c| (c * 1e9) as i64),
                pids_limit: Some(4096),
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
        let f = HashMap::from([("label".to_string(), vec![LABEL_APP.to_string()])]);
        let o = ListContainersOptionsBuilder::default().all(true).filters(&f).build();
        Ok(self
            .0
            .list_containers(Some(o))
            .await?
            .into_iter()
            .filter_map(|c| {
                Some(Managed {
                    id: c.id?,
                    app: c.labels?.remove(LABEL_APP)?,
                })
            })
            .collect())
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
