# hosty

A small PaaS for one server. Push to Git, and your app is live with HTTPS. One Rust binary with SQLite; your apps run in Docker.

> Early development. Not ready for production.

## What works

- Apps from GitHub, any Git server, or a Docker image. Pick a branch; every push to it deploys.
- Builds with your Dockerfile, with Railpack (detects the language), or as a static site.
- Deploys without downtime, automatic return to the old version on failure, one-click rollback.
- Domains with automatic Let's Encrypt certificates, plus a free address for every app.
- Encrypted variables, persistent volumes, memory and CPU limits, live logs.
- Protection against floods, form spam and scanners. fail2ban for SSH and the panel.

Next: Cloudflare, analytics, databases, Docker Compose, backups, metrics, terminal, cron jobs, notifications.

## Install

Ubuntu 22.04+ or Debian 12+, x86-64 or arm64, on a server where ports 80, 443 and 8443 are free. Until the first release, build it yourself:

```sh
packaging/release.sh x86_64
scp dist/hosty-linux-x86_64.tar.gz root@server:
ssh root@server 'mkdir -p hosty && tar xzf hosty-linux-x86_64.tar.gz -C hosty && HOSTY_BINARY=hosty/hosty bash hosty/install.sh'
```

Running it again upgrades. `uninstall.sh` removes hosty and keeps your data.

| | |
|---|---|
| Settings | `/etc/hosty/hosty.env` |
| Data | `/var/lib/hosty` |
| Key for all stored secrets | `/etc/hosty/master.key`. Keep a copy somewhere safe. |
| Log | `journalctl -u hosty` |
| Check the installation | `hosty doctor` |
| Locked out | `sudo hosty reset-password you@example.com` |

## Development

```sh
cd web && npm install && npm run build && cd ..
cargo test
cargo test demo -- --ignored --nocapture   # the dashboard with fake containers, no Docker needed
```
