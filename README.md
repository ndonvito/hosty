# hosty

A small PaaS for one server. Push to Git, and your app is live with HTTPS. One Rust binary with SQLite; your apps run in Docker.

> Early development. It has been tested on virtual machines and briefly on one small real server, not yet with real users. See [what has not been tested](#not-tested-yet).

## What it does

**Apps**
- From GitHub, any Git server, a Docker image, a Compose file, or one of 22 templates (WordPress, Ghost, Nextcloud, n8n, Umami and more), with pictures, their latest update and whether they fit your server.
- Pick a branch; every push to it deploys. Pull requests can get their own temporary copy.
- Builds with your Dockerfile, with Railpack (detects the language), or as a static site.
- Restart, stop or resume an app without deploying it again. Builds reuse a cache, which you can clear when you redeploy.
- Deploys without downtime, returns to the old version when the new one fails, and rolls back in one click.
- Encrypted variables, persistent volumes, memory and CPU limits, live logs, a terminal and cron jobs.

**Domains**
- Add or change domains while the app keeps running; nothing restarts.
- Automatic Let's Encrypt certificates, plus a free address for every app before you own a domain.
- Cloudflare: creates DNS records with a switch at each domain, controls the proxy, issues wildcard certificates and shows visitors' real addresses.
- When an app is offline, visitors get a saved copy of its public pages, or a friendly message. The address of a deleted app says that the site was removed. Copies can be turned off for each app.

**Data**
- PostgreSQL, MySQL, MariaDB, MongoDB and Redis, private unless you open them.
- Backups of databases, volumes and hosty itself, on the server or in S3, on a schedule, with restore.

**Insight and protection**
- Analytics without scripts or cookies, usage charts, and a list of what uses memory and CPU right now: every app and database, hosty, Docker and the system.
- Messages to Discord, Slack, Telegram, email or your own webhook about deployments, outages, backups, cron jobs, certificates and the server. Each channel hears about everything, or only about the projects you choose.
- Restart the server, hosty (with its proxy), Docker or fail2ban from the panel.
- Limits against floods, form spam and scanners. fail2ban for SSH and the panel.
- A security log: who opens the panel and from where, failed sign-ins, scanners, refused requests, SSH logins and new SSH keys, with a message when something looks like a break-in. See and end your own sign-ins.
- Keep the sign-in page out of sight: send visitors who are not signed in to another website, and sign in at `/_login`.
- Secure the server from the panel: firewall, automatic security updates, fail2ban, and SSH by key only. The SSH change undoes itself after 10 minutes unless you confirm that you can still log in.
- Delete an app, a database or a whole project from its "…" menu, with or without its data. Data that you keep stays listed until you delete it. Only admins and the owners of a project can do this.
- Beta versions, if you turn them on under Upgrades.
- Disk use of every app and database, with a message when one passes the size you choose. It warns only; it does not stop anything.
- Team members as admin, deployer or viewer, for the whole server or some projects.

**AI assistants**
- A built-in [MCP](https://modelcontextprotocol.io) server at `/mcp`: assistants such as Claude can read apps, logs and analytics, deploy, and change settings.

**Small**
- After an hour idle with 10 small apps, hosty used 27 MB of memory, and hosty, Docker and fail2ban together about 240 MB. Ubuntu itself and your apps come on top; that test server showed 575 to 600 MB in use. Databases, when idle: Redis about 7 MB, PostgreSQL 30 to 50, MariaDB 120, MongoDB 170, MySQL 270.

## Install

Ubuntu 22.04+ or Debian 12+, x86-64 or arm64, on a server where ports 80, 443 and 8443 are free.

```sh
curl -fsSL https://raw.githubusercontent.com/NDonvito/hosty/main/install.sh | sudo bash
```

To install a build of your own:

```sh
packaging/release.sh x86_64
scp dist/hosty-linux-x86_64.tar.gz root@server:
ssh root@server 'mkdir -p hosty && tar xzf hosty-linux-x86_64.tar.gz -C hosty && HOSTY_BINARY=hosty/hosty bash hosty/install.sh'
```

The installer adds swap, Docker and the services, and offers to secure the server: firewall, fail2ban, automatic security updates and SSH by key only. You can also do that later in the panel, under Security.

| | |
|---|---|
| Settings | `/etc/hosty/hosty.env` |
| Data | `/var/lib/hosty` |
| Key for all stored secrets | `/etc/hosty/master.key`. **Keep a copy somewhere safe**: backups are useless without it. |
| Log | `journalctl -u hosty` |
| Check the installation | `sudo hosty doctor` |
| Locked out | `sudo hosty reset-password you@example.com` |

`uninstall.sh` removes hosty and keeps your data. With `--delete-everything` it deletes that too.

## AI assistants (MCP)

Under Account, create a token and add the server to your assistant. For Claude Code:

```sh
claude mcp add --transport http hosty https://panel.example.com/mcp --header "Authorization: Bearer hosty_..."
```

The panel needs a domain: assistants refuse the self-signed certificate of `https://IP:8443`. A token acts as its owner, with the same role and projects; a read-only one acts as a viewer. Deleting apps or data, secrets, people, upgrades and the server itself are not offered. Changing your password removes your tokens.

## Upgrades and restore points

Hosty looks for a new release on GitHub once a day and offers it to admins in the panel. One click installs it, and so does `sudo hosty upgrade`. `sudo hosty upgrade file.tar.gz` installs a release you copied to the server.

Every upgrade:

1. saves a restore point: program, settings, key, services and a checked copy of the database
2. installs the new version, while systemd holds new connections
3. checks that it answers and that your apps are up; if not, it goes back by itself

If a problem shows only later, go back yourself. The last three restore points are kept.

```sh
sudo hosty restore-points
sudo hosty restore                                         # the newest one
sudo /usr/local/lib/hosty/restore-point restore            # when hosty does not start at all
```

A restore point holds hosty, not your apps' data. Apps, databases and volumes keep running and are not changed. Settings you changed after the restore point are lost; the database from before going back stays in `/var/lib/hosty/before-restore`.

## Moving to another server

1. Install hosty there and put your saved key into `/etc/hosty/master.key`.
2. Run `sudo hosty restore-backup <file>` with a backup of hosty. Your apps are deployed again.
3. Restore databases and volumes from their own backups in the panel. Backups in S3 are there right away; for backups kept on the old server, first copy its folder `/var/lib/hosty/backups`.

## Security

What to know before you trust it with something important:

- The security log keeps addresses and browsers for 90 days, on this server only, and only admins see them. Whoever becomes root can delete it, so let the warnings go to a channel outside the server.
- Warnings about SSH come from the system's journal, once a minute; new SSH keys are looked for once an hour. This finds careless intruders, not somebody who hides from the system itself.
- The panel bans scanners and slows down password guessing by address. An attack from many addresses still gets a few tries from each, so turn on two-factor login.
- An access token is as powerful as your account, apart from what MCP does not offer. Logs and analytics hold text written by strangers, which may try to steer an assistant; use a read-only token unless it has to change things.
- hosty runs as root, because controlling Docker is the same as being root. An admin of the panel owns the server.
- A deployer can run code in containers and make the server fetch any Git address. Only admins can use Compose files, or run commands in Compose apps, because those can reach the server's own files.
- Previews run with the app's variables, so only branches of your own repository get one, never forks.
- Build variables are visible to other users of the server while a build runs.
- Backups are not encrypted, except for the secrets inside a backup of hosty. Use a private bucket.
- Releases are checked against a SHA-256 list from the same place, which finds damaged downloads but not a hijacked release page. They are not signed yet.
- Published database ports go around ufw, because Docker opens them itself. The panel warns about it.
- The antispam stops scanners and small floods. A large attack has to be stopped before it reaches the server, for example by Cloudflare.

## Limits

- One server. No clusters, no private Docker registries, no Buildpacks.
- An app with a volume pauses for a moment during a deployment, so two versions never write to the same files.
- Compose apps are replaced service by service: no rollback and a short pause.
- Analytics do not see page changes inside single-page apps, or pages answered by Cloudflare's cache.
- Restarting hosty closes open WebSockets.

## Not tested yet

These work against stand-ins or are only covered by automated tests: following a renamed GitHub account, messages to Discord, Slack, Telegram and email, S3 at a real provider, arm64, and every system other than Ubuntu 26.04.

## Development

```sh
cd web && npm install && npm run build && cd ..
cargo test
cargo test demo -- --ignored --nocapture   # the dashboard with fake containers, no Docker needed
cd web && npm run check && bun test src/lib
```

To publish a release, raise `version` in `Cargo.toml`, run `cargo check` so `Cargo.lock` follows, commit, and push a tag with the same number. GitHub Actions tests, builds and publishes it, and servers can upgrade to it:

```sh
git tag v1.2.3 && git push origin main v1.2.3
```

A new API endpoint has to be offered to assistants in `src/api/mcp.rs` or listed there as left out; `cargo test` fails until it is.
