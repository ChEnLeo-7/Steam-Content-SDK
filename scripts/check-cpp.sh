#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:${PATH}"

command -v c++ >/dev/null
command -v readelf >/dev/null

c++ -std=c++20 -Wall -Wextra -Werror -pedantic -DSC_STATIC \
  -I bindings/cpp/include \
  -fsyntax-only test-sources/bindings/cpp/static_syntax.cpp

cargo build -p sc-content-ffi --offline --locked

temporary_dir="$(mktemp -d)"
trap 'rm -rf "${temporary_dir}"' EXIT
c++ -std=c++20 -Wall -Wextra -Werror -pedantic \
  -I bindings/cpp/include \
  test-sources/bindings/cpp/runtime_conformance.cpp \
  -L target/debug -lsc_content_ffi \
  -Wl,-rpath,"${PWD}/target/debug" \
  -o "${temporary_dir}/sc-cpp-conformance"

dynamic_entries="$(readelf -d "${temporary_dir}/sc-cpp-conformance")"
case "${dynamic_entries}" in
  *libsc_content_ffi.so*) ;;
  *)
    printf '%s\n' "C++ conformance executable did not link the shared sc-content-ffi library" >&2
    exit 1
    ;;
esac

"${temporary_dir}/sc-cpp-conformance"
