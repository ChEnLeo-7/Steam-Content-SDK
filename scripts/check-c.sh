#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v cc >/dev/null
cargo build -p sc-content-ffi --offline --locked

temporary_dir="$(mktemp -d)"
trap 'rm -rf "${temporary_dir}"' EXIT
cc -std=c11 -Wall -Wextra -Werror \
  -I bindings/cpp/include \
  test-sources/native/c/c_smoke.c \
  -L target/debug -lsc_content_ffi \
  -Wl,-rpath,"${PWD}/target/debug" \
  -o "${temporary_dir}/sc-c-smoke"
"${temporary_dir}/sc-c-smoke"
