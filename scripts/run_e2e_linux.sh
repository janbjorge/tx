#!/bin/sh
# Run the Linux backend tests in Docker (ubuntu:26.04, bubblewrap 0.11 or later).
# Docker needs seccomp=unconfined for bwrap. TX_RUN_NO_PROC drops --proc, which
# cannot be mounted with --unshare-pid inside a container.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
cache=${TX_E2E_CACHE:-$HOME/.cache/tx-run-e2e-linux}
mkdir -p "$cache"
chmod 777 "$cache"

docker run --rm --init --security-opt seccomp=unconfined \
    -v "$repo":/repo:ro -v "$cache":/cache ubuntu:26.04 sh -eu -c '
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq bubblewrap cargo rustc procps ca-certificates gcc git >/dev/null
getent passwd 1000 >/dev/null || useradd -m -u 1000 dev
user=$(id -nu 1000)
mkdir -p /cache/home /cache/cargo /cache/target
chown -R 1000 /cache
bwrap --version
exec runuser -u "$user" -- env HOME=/cache/home CARGO_HOME=/cache/cargo \
TX_RUN_NO_PROC=${TX_RUN_NO_PROC:-1} sh -eu -c "
cd /repo
cargo test --target-dir /cache/target -p tx-sandbox --locked --lib linux::
cargo test --target-dir /cache/target -p tx-sandbox --locked --test linux_e2e -- --ignored --test-threads=1
cargo test --target-dir /cache/target -p tx-cli --locked --test run -- --ignored --test-threads=1
"
'
