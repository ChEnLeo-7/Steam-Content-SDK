#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
workspace="${repo_root}/test-sources/core/process-resume"
mkdir -p "${repo_root}/target/process-resume"
run_dir="$(mktemp -d "${repo_root}/target/process-resume/run.XXXXXX")"
trap 'rm -rf "${run_dir}"' EXIT

command -v cargo >/dev/null
command -v timeout >/dev/null
CARGO_TARGET_DIR="${repo_root}/target/process-resume/cargo-target" \
  timeout 30s cargo run --offline --locked --manifest-path "${workspace}/Cargo.toml" --quiet -- parent "${run_dir}"
printf '%s\n' 'process-resume check passed'
