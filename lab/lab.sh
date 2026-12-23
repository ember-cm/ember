#!/bin/sh
set -eu
cd "$(dirname "$0")"
state=$PWD/.state

case "${1:-}" in
  up)
    mkdir -p "$state/hostkeys/target" "$state/hostkeys/systemd"
    chmod 700 "$state"
    [ -f "$state/lab_key" ] || ssh-keygen -q -t ed25519 -N '' -C ember-lab -f "$state/lab_key"
    docker compose up -d --build --wait
    i=0
    for host in target systemd; do
      while [ ! -f "$state/hostkeys/$host/ssh_host_ed25519_key.pub" ]; do
        i=$((i + 1)); [ "$i" -lt 100 ] || { echo "$host made no host key" >&2; exit 1; }
        sleep 0.1
      done
    done
    {
      printf '[127.0.0.1]:2201 %s\n' "$(cut -d' ' -f1,2 "$state/hostkeys/target/ssh_host_ed25519_key.pub")"
      printf '[127.0.0.1]:2202 %s\n' "$(cut -d' ' -f1,2 "$state/hostkeys/systemd/ssh_host_ed25519_key.pub")"
    } > "$state/known_hosts"
    cat > "$state/ssh_config" <<CONF
Host ember-target
  HostName 127.0.0.1
  Port 2201
  User ops
  IdentityFile $state/lab_key
  IdentitiesOnly yes
  UserKnownHostsFile $state/known_hosts
  StrictHostKeyChecking yes

Host ember-systemd
  HostName 127.0.0.1
  Port 2202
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
  agent)
    profile=${2:-debug}
    case $profile in
      debug) flags= ;;
      release) flags=--release ;;
      *) echo "usage: lab/lab.sh agent [debug|release]" >&2; exit 2 ;;
    esac
    mkdir -p "$state/cargo"
    docker build -q -t ember-agent-build ./agent >/dev/null
    out=../target/x86_64-unknown-linux-musl/$profile
    mkdir -p "$out"
    for variant in ember-agent ember-agent-wasm; do
      features=
      [ "$variant" = ember-agent-wasm ] && features="--features wasm"
      docker run --rm -u "$(id -u):$(id -g)" \
        -e CARGO_HOME=/state/cargo -e CARGO_TARGET_DIR=/src/target/container \
        -v "$PWD/..:/src" -v "$state/cargo:/state/cargo" -w /src \
        ember-agent-build cargo build --locked $flags $features -p ember-agent --target x86_64-unknown-linux-musl
      cp "../target/container/x86_64-unknown-linux-musl/$profile/ember-agent" "$out/$variant.new"
      mv -f "$out/$variant.new" "$out/$variant"
      echo "agent: target/x86_64-unknown-linux-musl/$profile/$variant"
    done
    ;;
  *)
    echo "usage: lab/lab.sh up|down|agent [debug|release]" >&2
    exit 2
    ;;
esac
