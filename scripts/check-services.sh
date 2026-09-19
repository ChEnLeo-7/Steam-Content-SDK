#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$repo_root"

export CARGO_NET_OFFLINE=true
cargo test -p sc-services --offline --locked
cargo clippy -p sc-services --all-targets --all-features --offline --locked -- -D warnings
echo "SC_SERVICES_CONTROL_PLANE_OK"
