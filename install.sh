#!/usr/bin/env bash
# Installs or upgrades hosty.
#
#   curl -fsSL https://raw.githubusercontent.com/NDonvito/hosty/main/install.sh | sudo bash
#   ... | sudo bash -s -- --harden        also secure the server, without asking
#   ... | sudo bash -s -- --no-harden     do not ask
#
# Running it again upgrades. That first saves a restore point, and goes back to
# it when the new version does not work.
#
# HOSTY_BINARY=/path/to/hosty installs a local build instead of downloading.
# HOSTY_PUBLIC_IP=1.2.3.4 skips the detection of the public address.
set -Eeuo pipefail

REPO=NDonvito/hosty
RAILPACK=0.46.1
# shellcheck disable=SC2034 # chosen by name in railpack()
RAILPACK_SHA_x86_64=3430e5a918f53b8a55aa3a9ee7f8265c1438947ecc587bc7491397cf1d372a60
# shellcheck disable=SC2034
RAILPACK_SHA_arm64=caec7d54b001862d87df480fe6b1d27991bc91910c16dfbc4cb4e65179d355ba

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
note() { printf '  %s\n' "$*"; }
die() { printf '\n\033[31mError: %s\033[0m\n' "$*" >&2; exit 1; }
trap 'die "the installation stopped at line $LINENO. Fix the problem above and run it again; that is safe."' ERR

# The whole script is one function, so a download cut short runs nothing.
main() {
  local harden=ask
  while (($#)); do
    case $1 in
      --harden) harden=yes ;;
      --no-harden) harden=no ;;
      # Used by packaging/lib/restore-point, which checks the result itself.
      --upgrade) harden=no ;;
      *) die "unknown option $1" ;;
    esac
    shift
  done
  WORK=$(mktemp -d)
  trap 'rm -rf "$WORK"' EXIT

  preflight
  packages
  if [[ -x /usr/local/bin/hosty && -z ${HOSTY_RESTORE_POINT:-} ]]; then
    upgrade_installed
    if [[ $harden == yes ]]; then secure; fi
    finish
    return
  fi
  swap
  docker_engine
  railpack
  hosty
  if [[ $harden == ask ]]; then
    harden=no
    if [[ ! -f /etc/hosty/hardened ]] && ask "Secure this server too (firewall, fail2ban, automatic security updates)?"; then
      harden=yes
    fi
  fi
  if [[ $harden == yes ]]; then secure; fi
  # During an upgrade, the outer run of this script says how it went.
  if [[ -z ${HOSTY_RESTORE_POINT:-} ]]; then finish; fi
}

# Piped scripts have no keyboard input of their own, so read the terminal.
ask() {
  local a
  { : >/dev/tty; } 2>/dev/null || return 1
  printf '\n%s [y/N] ' "$1" >/dev/tty
  read -r a </dev/tty || return 1
  [[ $a == [yY]* ]]
}

preflight() {
  say "Checking this server"
  [[ $EUID -eq 0 ]] || die "run this with sudo"
  [[ -d /run/systemd/system ]] || die "hosty needs a server that uses systemd"
  . /etc/os-release
  case "$ID:${VERSION_ID:-0}" in
    ubuntu:22.* | ubuntu:24.* | ubuntu:26.* | debian:12* | debian:13*) ;;
    *) die "hosty supports Ubuntu 22.04 or newer and Debian 12 or newer, not ${PRETTY_NAME:-$ID}" ;;
  esac
  OS=$ID CODENAME=$VERSION_CODENAME
  case $(uname -m) in
    x86_64) ARCH=x86_64 ;;
    aarch64) ARCH=arm64 ;;
    *) die "unsupported processor $(uname -m)" ;;
  esac
  [[ $(stat -fc %T /sys/fs/cgroup) == cgroup2fs ]] || die "this system uses cgroup v1; hosty needs cgroup v2"
  FREE_MB=$(df -Pm / | awk 'NR==2 {print $4}')
  RAM_MB=$(awk '/^MemTotal/ {print int($2/1024)}' /proc/meminfo)
  local need=4000
  [[ ! -x /usr/local/bin/hosty ]] || need=500
  ((FREE_MB > need)) || die "only $FREE_MB MB of disk space is free; at least $need MB are needed"
  if ! systemctl is-active -q hosty-http.socket; then
    local p busy
    for p in 80 443 8443; do
      busy=$(ss -Hltnp "sport = :$p" | grep -o 'users:.*' | head -1 || true)
      [[ -z $busy && -z $(ss -Hltn "sport = :$p") ]] || die "port $p is already in use: ${busy:-unknown program}. Stop that program first."
    done
  fi
  note "$PRETTY_NAME, $ARCH, $RAM_MB MB of memory, $((FREE_MB / 1024)) GB free"
}

packages() {
  say "Installing basic packages"
  export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
  apt-get -qq -o DPkg::Lock::Timeout=300 update
  apt-get -qq -o DPkg::Lock::Timeout=300 install -y ca-certificates curl git jq openssl >/dev/null
}

swap() {
  say "Setting up swap"
  if [[ -n $(swapon --noheadings --show) ]]; then
    note "already there"
    return
  fi
  if systemd-detect-virt -cq; then
    note "skipped: this is a container, so its host manages swap"
    return
  fi
  local fs size
  fs=$(stat -fc %T /)
  if [[ $fs != ext2/ext3 && $fs != xfs ]]; then
    note "skipped: swap files need special care on $fs"
    return
  fi
  size=4096
  if ((RAM_MB <= 2048)); then size=$((RAM_MB * 2 < 2048 ? 2048 : RAM_MB * 2)); fi
  if ((size > FREE_MB / 5)); then size=$((FREE_MB / 5)); fi
  fallocate -l "${size}M" /swapfile || dd if=/dev/zero of=/swapfile bs=1M count="$size" status=none
  chmod 600 /swapfile
  mkswap /swapfile >/dev/null
  if ! swapon /swapfile; then
    rm -f /swapfile
    note "skipped: this server does not allow swap"
    return
  fi
  grep -q '^/swapfile ' /etc/fstab || echo '/swapfile none swap sw 0 0' >>/etc/fstab
  echo 'vm.swappiness=10' >/etc/sysctl.d/99-hosty.conf
  sysctl -q -p /etc/sysctl.d/99-hosty.conf
  note "$size MB"
}

docker_engine() {
  say "Setting up Docker"
  local fresh=no
  if ! command -v docker >/dev/null; then
    fresh=yes
    install -m 0755 -d /etc/apt/keyrings
    curl -fsSL "https://download.docker.com/linux/$OS/gpg" -o /etc/apt/keyrings/docker.asc
    chmod a+r /etc/apt/keyrings/docker.asc
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/$OS $CODENAME stable" \
      >/etc/apt/sources.list.d/docker.list
    apt-get -qq -o DPkg::Lock::Timeout=300 update
    apt-get -qq -o DPkg::Lock::Timeout=300 install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin >/dev/null
  fi
  docker buildx version >/dev/null 2>&1 && docker compose version >/dev/null 2>&1 ||
    die "this Docker has no buildx or compose plugin. Install Docker from docs.docker.com, then run this again."

  # Settings that are already there win over ours.
  local cur=/etc/docker/daemon.json new=$WORK/daemon.json
  mkdir -p /etc/docker
  { [[ -s $cur ]] && cat "$cur" || echo '{}'; } |
    jq '{"live-restore": true, "log-driver": "local", "log-opts": {"max-size": "10m", "max-file": "3"},
         "builder": {"gc": {"enabled": true, "defaultKeepStorage": "5GB"}}} as $ours
        | if has("log-driver") then ($ours | del(."log-driver", ."log-opts")) + . else $ours + . end' >"$new"
  if ! cmp -s "$new" "$cur"; then
    if dockerd --validate --config-file "$new" >/dev/null 2>&1; then
      [[ ! -e $cur ]] || cp -a "$cur" "$cur.before-hosty.$(date +%s)"
      install -m 644 "$new" "$cur"
      # Reloading keeps other people's containers running.
      if [[ $fresh == yes ]]; then systemctl restart docker; else systemctl reload docker; fi
    else
      note "kept the existing Docker settings"
    fi
  fi
  systemctl enable -q --now docker
  note "Docker $(docker version -f '{{.Server.Version}}')"
}

fetch() { # url, checksum, file
  curl -fsSL --retry 3 "$1" -o "$3"
  echo "$2  $3" | sha256sum -c --quiet - || die "the download from $1 is damaged or was changed"
}

railpack() {
  [[ $(railpack_version) != "$RAILPACK" ]] || return 0
  say "Installing Railpack $RAILPACK"
  local sha=RAILPACK_SHA_$ARCH
  fetch "https://github.com/railwayapp/railpack/releases/download/v$RAILPACK/railpack-v$RAILPACK-$ARCH-unknown-linux-musl.tar.gz" "${!sha}" "$WORK/railpack.tgz"
  mkdir "$WORK/railpack"
  tar -xzf "$WORK/railpack.tgz" -C "$WORK/railpack"
  install -m 755 "$WORK/railpack/railpack" /usr/local/bin/railpack
}
railpack_version() { { /usr/local/bin/railpack --version 2>/dev/null || true; } | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -1 || true; }

public_ip() {
  local ip u
  # The address of the default route, unless the provider hides it behind NAT.
  ip=$(ip -4 route get 1.1.1.1 2>/dev/null | grep -oP 'src \K\S+' || true)
  if [[ -z $ip || $ip =~ ^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.) ]]; then
    for u in https://api.ipify.org https://ipv4.icanhazip.com; do
      ip=$(curl -4fsS --max-time 8 "$u" 2>/dev/null | tr -d '[:space:]' || true)
      [[ ! $ip =~ ^[0-9]+(\.[0-9]+){3}$ ]] || break
    done
  fi
  if [[ ! $ip =~ ^[0-9]+(\.[0-9]+){3}$ ]]; then
    ip=$(curl -6fsS --max-time 8 https://ipv6.icanhazip.com 2>/dev/null | tr -d '[:space:]' || true)
  fi
  echo "$ip"
}

# Puts the program in $WORK/hosty and its files in $WORK/packaging.
get_hosty() {
  local src=$WORK/hosty
  [[ ! -e $src ]] || return 0
  if [[ -n ${HOSTY_BINARY:-} ]]; then
    cp "$HOSTY_BINARY" "$src"
    cp -R "$(dirname "${BASH_SOURCE[0]:-$0}")/packaging" "$WORK/packaging"
  else
    local base=https://github.com/$REPO/releases/latest/download name=hosty-linux-$ARCH.tar.gz sum
    curl -fsSL --retry 3 "$base/SHA256SUMS" -o "$WORK/sums" || die "cannot download hosty from $base"
    sum=$(awk -v n="$name" '$2 == n {print $1}' "$WORK/sums")
    [[ -n $sum ]] || die "this release has no build for $ARCH"
    fetch "$base/$name" "$sum" "$WORK/hosty.tgz"
    tar -xzf "$WORK/hosty.tgz" -C "$WORK"
  fi
  chmod 755 "$src"
  "$src" version >/dev/null || die "this build of hosty does not run on this server"
}

# hosty is here already: the same steps as an upgrade from the panel.
upgrade_installed() {
  say "Upgrading hosty"
  get_hosty
  # A download holds its own installer.
  [[ -f $WORK/install.sh ]] || cp "${BASH_SOURCE[0]}" "$WORK/install.sh"
  local script=$WORK/packaging/lib/restore-point
  [[ ! -f /usr/local/lib/hosty/restore-point ]] || script=/usr/local/lib/hosty/restore-point
  cp "$script" "$WORK/restore-point"
  trap - ERR
  if ! bash "$WORK/restore-point" upgrade "$WORK"; then
    die "$(jq -r .message /var/lib/hosty/upgrade.json)"
  fi
}

hosty() {
  say "Installing hosty"
  get_hosty
  local src=$WORK/hosty
  install -d -m 700 /etc/hosty /var/lib/hosty /var/lib/hosty/home /var/lib/hosty/docker
  # Builds may use most of the memory, but not all of it.
  local build=$((RAM_MB * 6 / 10))
  if ((build < 768)); then build=768; fi
  if [[ ! -f /etc/hosty/hosty.env ]]; then
    local ip=${HOSTY_PUBLIC_IP:-$(public_ip)}
    [[ -n $ip ]] || die "cannot find the public address. Run again with HOSTY_PUBLIC_IP=1.2.3.4"
    (umask 077 && cat >/etc/hosty/hosty.env) <<EOF
# Read when hosty starts: systemctl restart hosty
HOSTY_PUBLIC_IP=$ip
HOSTY_BUILD_LIMIT=slice
HOSTY_BUILD_MEMORY_MB=$build
HOSTY_RAILPACK_VERSION=v$RAILPACK
HOSTY_RELEASES=https://github.com/$REPO/releases
EOF
  else
    sed -i "s/^HOSTY_RAILPACK_VERSION=.*/HOSTY_RAILPACK_VERSION=v$RAILPACK/" /etc/hosty/hosty.env
  fi
  if [[ -n ${HOSTY_RESTORE_POINT:-} ]]; then
    # Copy the database again with hosty stopped, so nothing is missing from the
    # restore point. The sockets stay open: visitors wait instead of failing.
    systemctl stop hosty.service
    /usr/local/bin/hosty snapshot "$HOSTY_RESTORE_POINT/hosty.db"
  fi
  install -d /usr/local/lib/hosty
  install -m 755 "$WORK"/packaging/lib/* /usr/local/lib/hosty/
  # Replacing by rename is safe while the old one runs.
  install -m 755 "$src" /usr/local/bin/hosty.new
  mv -f /usr/local/bin/hosty.new /usr/local/bin/hosty
  install -m 644 "$WORK"/packaging/hosty*.s* /etc/systemd/system/
  # On disk before the first start, so a power cut leaves the old or the new one.
  sync -f /usr/local/bin/hosty
  systemctl daemon-reload
  systemctl enable -q hosty-http.socket hosty-https.socket hosty-panel.socket hosty.service
  systemctl start hosty-http.socket hosty-https.socket hosty-panel.socket
  systemctl restart hosty.service

  for _ in {1..30}; do
    if curl -ksf --max-time 3 https://127.0.0.1:8443/api/state >/dev/null; then
      note "hosty $(/usr/local/bin/hosty version) is running"
      return
    fi
    # Sites are unreachable while hosty crashes, so do not wait for a miracle.
    (($(systemctl show -P NRestarts hosty.service) < 3)) || break
    sleep 1
  done
  journalctl -u hosty -n 20 --no-pager >&2
  die "hosty did not start"
}

secure() {
  say "Securing the server"
  apt-get -qq -o DPkg::Lock::Timeout=300 install -y ufw fail2ban python3-systemd unattended-upgrades >/dev/null

  # Every port where SSH listens now, whatever the configuration says.
  local ports p
  ports=$({
    sshd -T 2>/dev/null | awk '$1 == "port" {print $2}'
    ss -Hltnp | awk '/"sshd"/ {n = split($4, a, ":"); print a[n]}'
  } | sort -un)
  if [[ -z $ports ]]; then
    note "firewall skipped: cannot tell which port SSH uses"
  else
    for p in $ports 80 443 8443; do ufw allow "$p/tcp" >/dev/null; done
    ufw default deny incoming >/dev/null
    ufw default allow outgoing >/dev/null
    ufw --force enable >/dev/null
    note "firewall: only ports $(echo $ports) (SSH), 80, 443 and 8443 are open"
  fi

  install -m 644 "$WORK/packaging/fail2ban-filter.conf" /etc/fail2ban/filter.d/hosty.conf
  sed "s/@SSH_PORTS@/$(echo ${ports:-ssh} | tr ' ' ',')/" "$WORK/packaging/fail2ban-jail.conf" >/etc/fail2ban/jail.d/hosty.conf
  systemctl enable -q fail2ban
  systemctl restart fail2ban
  note "fail2ban: guards SSH and the hosty login"

  cat >/etc/apt/apt.conf.d/20auto-upgrades <<'EOF'
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
EOF
  note "security updates: installed automatically"
  touch /etc/hosty/hardened
  ssh_keys_only
}

# Turns off SSH passwords, but only when a key is there, and it turns them on
# again after 10 minutes unless somebody confirms that logging in still works.
ssh_keys_only() {
  local conf=/etc/ssh/sshd_config.d/00-hosty.conf user=${SUDO_USER:-root} home
  [[ ! -f $conf ]] || return 0
  home=$(getent passwd "$user" | cut -d: -f6)
  if ! grep -qsE '^[^#]*(ssh-|ecdsa-|sk-)' "$home/.ssh/authorized_keys"; then
    note "SSH passwords stay on: $user has no SSH key yet. Add one, then run this again with --harden."
    rm -f /etc/hosty/hardened
    return 0
  fi
  if ! grep -qi '^passwordauthentication yes' <<<"$(sshd -T)"; then
    note "SSH: passwords are already off"
    return 0
  fi
  mkdir -p /etc/ssh/sshd_config.d
  printf '# Written by hosty\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin prohibit-password\n' >"$conf"
  if ! sshd -t || ! grep -qi '^passwordauthentication no' <<<"$(sshd -T)"; then
    rm -f "$conf"
    note "SSH passwords stay on: the SSH configuration did not accept the change"
    return 0
  fi
  systemctl stop hosty-ssh-revert.timer 2>/dev/null || true
  systemd-run -q --unit=hosty-ssh-revert --on-active=10min \
    /bin/sh -c "rm -f $conf; systemctl reload ssh"
  systemctl reload ssh
  note "SSH: passwords are off, only keys work"
  if ask "Open a second terminal and log in with SSH. Did it work?"; then
    systemctl stop hosty-ssh-revert.timer
  else
    note "Passwords come back in 10 minutes. To keep them off, log in again and run:"
    note "  sudo systemctl stop hosty-ssh-revert.timer"
  fi
}

finish() {
  local ip
  ip=$(sed -n 's/^HOSTY_PUBLIC_IP=//p' /etc/hosty/hosty.env)
  [[ $ip != *:* ]] || ip="[$ip]"
  say "hosty is ready"
  note "Open   https://$ip:8443"
  note "Your browser warns about the certificate until you give the panel a domain. That is expected."
  if [[ -s /var/lib/hosty/setup-token ]]; then
    note "Setup token   $(cat /var/lib/hosty/setup-token)"
  fi
  echo
}

main "$@"
