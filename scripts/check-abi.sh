#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v cc >/dev/null
command -v nm >/dev/null
command -v readelf >/dev/null
command -v python3 >/dev/null

python3 test-sources/native/abi/check-interface-ledger.py
cargo build -p sc-content-ffi --offline --locked

temporary_dir="$(mktemp -d)"
trap 'rm -rf "${temporary_dir}"' EXIT

cc -std=c11 -Wall -Wextra -Werror -pedantic \
  -I bindings/cpp/include test-sources/native/abi/abi_layout.c \
  -o "${temporary_dir}/abi-layout"
"${temporary_dir}/abi-layout"

expected="test-sources/native/abi/public-symbols.txt"
expected_symbols="${temporary_dir}/expected-symbols.txt"
awk '/^sc_/ { print }' "${expected}" | sort -u > "${expected_symbols}"

actual="${temporary_dir}/public-symbols-nm.txt"
nm -D --defined-only --format=posix target/debug/libsc_content_ffi.so \
  | awk '$1 ~ /^sc_/ { print $1 }' | sort -u > "${actual}"
if ! diff -u "${expected_symbols}" "${actual}"; then
  printf '%s\n' "public sc_* symbol set differs from the source-controlled allowlist" >&2
  exit 1
fi

actual="${temporary_dir}/public-symbols-readelf.txt"
readelf --dyn-syms --wide --no-demangle target/debug/libsc_content_ffi.so \
  | awk '$NF ~ /^sc_/ { print $NF }' | sort -u > "${actual}"
if ! diff -u "${expected_symbols}" "${actual}"; then
  printf '%s\n' "readelf public sc_* symbol set differs from the source-controlled allowlist" >&2
  exit 1
fi

# A static archive bundles every dependency's objects, and a dependency may define a local helper whose
# name happens to share the prefix - `ring`'s curve25519 C code defines a local `sc_muladd`, for instance.
# Only global definitions can be part of a public ABI, so the static set is filtered to them; the dynamic
# comparisons above need no filter because a dynamic symbol table has no local entries.
actual="${temporary_dir}/public-symbols-static.txt"
nm --defined-only --format=posix target/debug/libsc_content_ffi.a \
  | awk '$1 ~ /^sc_/ && $2 ~ /^[A-Z]$/ { print $1 }' | sort -u > "${actual}"
if ! diff -u "${expected_symbols}" "${actual}"; then
  printf '%s\n' "static public sc_* symbol set differs from the source-controlled allowlist" >&2
  exit 1
fi

if nm -D --defined-only --format=posix target/debug/libsc_content_ffi.so \
  | awk '$1 ~ /^_Z/ || $1 ~ /^\?/ { found = 1 } END { exit found ? 0 : 1 }'; then
  printf '%s\n' "C ABI exports contain C++-mangled symbols" >&2
  exit 1
fi

cc -std=c11 -Wall -Wextra -Werror -pedantic \
  -I bindings/cpp/include test-sources/native/abi/abi_runtime.c \
  -L target/debug -lsc_content_ffi -Wl,-rpath,"${PWD}/target/debug" \
  -o "${temporary_dir}/abi-shared"
"${temporary_dir}/abi-shared"

cc -std=c11 -Wall -Wextra -Werror -pedantic -DSC_STATIC \
  -I bindings/cpp/include test-sources/native/abi/abi_runtime.c \
  target/debug/libsc_content_ffi.a -lpthread -ldl -lm \
  -o "${temporary_dir}/abi-static"
"${temporary_dir}/abi-static"

printf '%s\n' "ABI conformance passed (layout, symbols, shared/static linkage, version, errors, C names)"
