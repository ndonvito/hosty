use anyhow::{Context, Result};
use std::{net::SocketAddr, path::PathBuf};

/// Read from the environment (systemd loads /etc/hosty/hosty.env).
#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub key_file: PathBuf,
    pub http: SocketAddr,
    pub https: SocketAddr,
    pub panel: SocketAddr,
    pub public_ip: String,
    pub acme_directory: String,
    /// Certificate of a private certificate authority, for testing or company networks.
    pub acme_ca: Option<PathBuf>,
    pub cloudflare_api: String,
    pub github_api: String,
    /// Where new versions are published.
    pub releases: String,
}

fn var(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.into())
}

impl Config {
    pub fn load() -> Result<Self> {
        let addr = |n: &str, d: &str| -> Result<SocketAddr> {
            var(n, d)
                .parse()
                .with_context(|| format!("{n} is not a valid address"))
        };
        Ok(Self {
            data_dir: var("HOSTY_DATA_DIR", "/var/lib/hosty").into(),
            key_file: var("HOSTY_KEY_FILE", "/etc/hosty/master.key").into(),
            http: addr("HOSTY_HTTP", "[::]:80")?,
            https: addr("HOSTY_HTTPS", "[::]:443")?,
            panel: addr("HOSTY_PANEL", "[::]:8443")?,
            public_ip: var("HOSTY_PUBLIC_IP", "127.0.0.1"),
            acme_directory: var(
                "HOSTY_ACME_DIRECTORY",
                "https://acme-v02.api.letsencrypt.org/directory",
            ),
            acme_ca: Some(PathBuf::from(var("HOSTY_ACME_CA", ""))).filter(|p| !p.as_os_str().is_empty()),
            cloudflare_api: var("HOSTY_CLOUDFLARE_API", "https://api.cloudflare.com/client/v4"),
            github_api: var("HOSTY_GITHUB_API", "https://api.github.com").trim_end_matches('/').into(),
            releases: var("HOSTY_RELEASES", "https://github.com/NDonvito/hosty/releases").trim_end_matches('/').into(),
        })
    }
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("hosty.db")
    }
    pub fn log_path(&self, deployment: &str) -> PathBuf {
        self.data_dir.join("logs").join(format!("{deployment}.log"))
    }
    pub fn setup_token_path(&self) -> PathBuf {
        self.data_dir.join("setup-token")
    }
    /// Free hostname that resolves to this server without any DNS setup.
    pub fn default_host(&self, slug: &str) -> String {
        format!("{slug}.{}.sslip.io", self.public_ip.replace([':', '.'], "-"))
    }
}
