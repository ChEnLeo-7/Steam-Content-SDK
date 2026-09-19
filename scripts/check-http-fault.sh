#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v node >/dev/null
command -v cargo >/dev/null
command -v timeout >/dev/null

root_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
target_dir="$root_dir/target/http-fault"
client_manifest="$root_dir/test-sources/harness/http-fault/rust-client/Cargo.toml"
origin_file=$(mktemp /tmp/sc-http-fault-origin.XXXXXX)
server_log=$(mktemp /tmp/sc-http-fault-server.XXXXXX)
server_pid=

cleanup() {
  if [[ -n "$server_pid" ]] && kill -0 "$server_pid" 2>/dev/null; then
    kill "$server_pid" 2>/dev/null || true
    for _ in {1..20}; do
      if ! kill -0 "$server_pid" 2>/dev/null; then
        break
      fi
      sleep 0.05
    done
    if kill -0 "$server_pid" 2>/dev/null; then
      kill -KILL "$server_pid" 2>/dev/null || true
    fi
    wait "$server_pid" 2>/dev/null || true
  fi
  rm -f -- "$origin_file" "$server_log"
}
trap cleanup EXIT INT TERM

mkdir -p -- "$target_dir"

timeout 10s node --test "$root_dir/test-sources/harness/http-fault/self-test.js"

node "$root_dir/test-sources/harness/http-fault/server.js" 0 >"$origin_file" 2>"$server_log" &
server_pid=$!

origin=
for _ in {1..100}; do
  if ! kill -0 "$server_pid" 2>/dev/null; then
    printf 'HTTP fault server exited before reporting its origin\n' >&2
    while IFS= read -r line; do printf '%s\n' "$line" >&2; done <"$server_log"
    exit 1
  fi
  if IFS= read -r origin <"$origin_file" && [[ -n "$origin" ]]; then
    break
  fi
  sleep 0.05
done

if [[ ! "$origin" =~ ^http://127\.0\.0\.1:([1-9][0-9]{0,4})$ ]]; then
  printf 'HTTP fault server reported an unsafe or invalid origin: %s\n' "$origin" >&2
  exit 1
fi
port=${BASH_REMATCH[1]}
if (( port > 65535 )); then
  printf 'HTTP fault server reported an invalid port: %s\n' "$port" >&2
  exit 1
fi

export CARGO_TARGET_DIR="$target_dir"
timeout 60s cargo test --manifest-path "$client_manifest" --locked --offline
SC_HTTP_FAULT_ORIGIN="$origin" timeout 20s cargo run \
  --manifest-path "$client_manifest" --locked --offline
