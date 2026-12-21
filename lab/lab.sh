#!/bin/sh
set -eu
cd "$(dirname "$0")"
state=$PWD/.state

case "${1:-}" in
  up)
    mkdir -p "$state/hostkeys/target"
    chmod 700 "$state"
    [ -f "$state/lab_key" ] || ssh-keygen -q -t ed25519 -N '' -C ember-lab -f "$state/lab_key"
    docker compose up -d --build --wait
    i=0
    while [ ! -f "$state/hostkeys/target/ssh_host_ed25519_key.pub" ]; do
      i=$((i + 1)); [ "$i" -lt 50 ] || { echo "the target made no host key" >&2; exit 1; }
      sleep 0.1
    done
    printf '[127.0.0.1]:2201 %s\n' "$(cut -d' ' -f1,2 "$state/hostkeys/target/ssh_host_ed25519_key.pub")" > "$state/known_hosts"
    cat > "$state/ssh_config" <<CONF
Host ember-target
  HostName 127.0.0.1
  Port 2201
  User ops
  IdentityFile $state/lab_key
  IdentitiesOnly yes
  UserKnownHostsFile $state/known_hosts
  StrictHostKeyChecking yes
CONF
    echo "lab is up; ssh config: $state/ssh_config"
    ;;
  down)
    docker compose down --volumes
    ;;
  *)
    echo "usage: lab/lab.sh up|down" >&2
    exit 2
    ;;
esac
