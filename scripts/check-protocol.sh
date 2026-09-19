#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$repo_root"

export CARGO_NET_OFFLINE=true
cargo test -p sc-protocol --offline --locked
cargo clippy -p sc-protocol --all-targets --all-features --offline --locked -- -D warnings
echo "SC_PROTOCOL_WIRE_OK"
