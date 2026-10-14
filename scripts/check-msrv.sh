#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"
msrv="1.85.0"

rustup_bin="${RUSTUP:-$(command -v rustup || true)}"
if [ -z "${rustup_bin}" ] || [ ! -x "${rustup_bin}" ]; then
  printf 'SC_MSRV_TOOLCHAIN_MISSING: rustup is unavailable; install rustup and Rust %s\n' "${msrv}" >&2
  exit 1
fi
if ! "${rustup_bin}" toolchain list | grep -q "^${msrv}-"; then
  printf 'SC_MSRV_TOOLCHAIN_MISSING: install Rust %s with rustup\n' "${msrv}" >&2
  exit 1
fi

cargo "+${msrv}" check --workspace --all-targets --all-features --locked --offline
printf 'SC_MSRV_OK rust=%s\n' "${msrv}"
