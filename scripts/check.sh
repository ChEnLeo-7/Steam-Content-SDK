#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

./scripts/check-secrets.sh
./scripts/check-docs.sh
cargo fmt --all -- --check
# sc-download deliberately owns one process-wide governor. Its tests share that authority, so run this crate
# serially instead of letting the Rust test harness make independent fixtures consume each other's capacity.
cargo test -p sc-download --all-features --offline --locked -- --test-threads=1
cargo test --workspace --exclude sc-download --all-features --offline --locked
cargo clippy --workspace --all-targets --all-features --offline --locked -- -D warnings
