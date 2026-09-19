#!/usr/bin/env bash
set -euo pipefail

./scripts/check-node.sh
SC_CONTENT_NODE_ADDON="${PWD}/target/node-conformance/sc_content_node.node" \
  node --test test-sources/webview-node/http-range/http-range.test.js
