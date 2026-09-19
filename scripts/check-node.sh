#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v node >/dev/null
command -v c++ >/dev/null
if [[ "$(node -p 'process.platform')" != "linux" || "$(node -p 'process.arch')" != "x64" ]]; then
  echo "the Node N-API preview currently supports only Linux x64" >&2
  exit 1
fi
cargo build -p sc-content-ffi --offline --locked

node_include="$(dirname "$(dirname "$(command -v node)")")/include/node"
if [[ ! -f "${node_include}/node_api.h" ]]; then
  echo "installed Node N-API header not found at ${node_include}/node_api.h" >&2
  exit 1
fi

output_dir="${PWD}/target/node-conformance"
mkdir -p "${output_dir}"
cp "${PWD}/target/debug/libsc_content_ffi.so" "${output_dir}/libsc_content_ffi.so"
c++ -std=c++17 -shared -fPIC -Wall -Wextra -Werror \
  -I "${node_include}" \
  -I "${PWD}/bindings/cpp/include" \
  "${PWD}/bindings/node/native/addon.cc" \
  -L "${output_dir}" -lsc_content_ffi \
  -Wl,-rpath,'$ORIGIN' \
  -o "${output_dir}/sc_content_node.node"

SC_CONTENT_NODE_ADDON="${output_dir}/sc_content_node.node" \
  node --test test-sources/bindings/node/*.test.js
