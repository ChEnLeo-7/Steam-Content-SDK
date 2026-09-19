#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v node >/dev/null
command -v rustfmt >/dev/null

root_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

node "$root_dir/tools/schema/fetch.js" check-lock
node --test "$root_dir/test-sources/harness/schema/self-test.js"
node "$root_dir/tools/schema/generate.js" check
