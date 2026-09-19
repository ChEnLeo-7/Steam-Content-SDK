#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v cargo >/dev/null
command -v node >/dev/null

node --test test-sources/harness/supply-chain/self-test.js
node test-sources/harness/supply-chain/inventory.js
