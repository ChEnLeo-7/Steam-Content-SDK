#!/usr/bin/env bash
#
# Build and test the live account harness without contacting Steam.
#
# The harness depends on the same public Rust API an application uses, so a field or signature change can
# break it exactly as one broke the HTTP fault client. Its own tests are pure parsing checks, and building
# the binary is what an operator needs before a live run, so this check keeps the live path compilable
# between runs. It performs no network action and reads no credential.
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v cargo >/dev/null
manifest="test-sources/harness/auth-live/Cargo.toml"

cargo test --offline --locked --manifest-path "${manifest}"
cargo build --release --offline --locked --manifest-path "${manifest}"

printf '%s\n' "auth-live harness builds and its parsing tests pass (no network action)"
