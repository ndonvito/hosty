#!/usr/bin/env bash
# Removes hosty. Apps, their data and Docker stay unless --delete-everything.
set -euo pipefail
[[ $EUID -eq 0 ]] || { echo "Run this with sudo" >&2; exit 1; }
all=no
[[ ${1:-} != --delete-everything ]] || all=yes
if [[ $all == yes ]]; then
  read -r -p "This deletes every app, database, volume and backup managed by hosty. Type DELETE to go on: " a </dev/tty
  [[ $a == DELETE ]] || exit 1
fi
systemctl disable -q --now hosty.service hosty-http.socket hosty-https.socket hosty-panel.socket || true
systemctl stop hostybuild.slice || true
rm -f /etc/systemd/system/hosty*.s* /usr/local/bin/hosty /usr/local/bin/railpack
rm -rf /usr/local/lib/hosty
rm -f /etc/fail2ban/filter.d/hosty.conf /etc/fail2ban/jail.d/hosty.conf
systemctl daemon-reload
systemctl try-restart fail2ban 2>/dev/null || true
if [[ $all == yes ]]; then
  projects=$(docker ps -a --filter label=hosty.compose --format '{{.Label "com.docker.compose.project"}}' | sort -u)
  for l in app database compose; do
    docker ps -aq --filter "label=hosty.$l" | xargs -r docker rm -f >/dev/null
  done
  docker volume ls -q --filter label=hosty.volume | xargs -r docker volume rm >/dev/null
  for p in $projects; do
    docker volume ls -q --filter "label=com.docker.compose.project=$p" | xargs -r docker volume rm >/dev/null
  done
  docker network ls -q --filter 'name=^hosty-' | xargs -r docker network rm >/dev/null || true
  docker images 'hosty/*' -q | sort -u | xargs -r docker rmi -f >/dev/null
  rm -rf /var/lib/hosty /etc/hosty
  echo "hosty and all its apps are gone. Docker, swap and the firewall stay."
else
  echo "hosty is gone. Apps still run but no longer receive visitors."
  echo "Data is in /var/lib/hosty and Docker volumes; the key is in /etc/hosty. Installing again brings everything back."
fi
