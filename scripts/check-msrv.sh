#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"
msrv="1.85.0"

command -v rustup >/dev/null
if ! rustup toolchain list | grep -q "^${msrv}-"; then
  printf 'SC_MSRV_TOOLCHAIN_MISSING: install Rust %s with rustup\n' "${msrv}" >&2
  exit 1
fi

cargo "+${msrv}" check --workspace --all-targets --all-features --locked --offline
printf 'SC_MSRV_OK rust=%s\n' "${msrv}"
