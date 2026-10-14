#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/check-result.sh
source "${repo_root}/scripts/check-result.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

printf '%s\n' 'SC_BINDINGS_ANDROID_AAR_UNAVAILABLE: Java skipped' 'real clean-consumer failure' > "${tmp}/bindings.log"
result="$(classify_check_result check-bindings.sh 1 "${tmp}/bindings.log")"
[ "${result}" = 'FAIL' ] || { printf 'expected composite binding failure to stay FAIL, got %s\n' "${result}" >&2; exit 1; }

printf '%s\n' 'SC_ANDROID_GRADLE_MISSING: Gradle absent' > "${tmp}/aar.log"
result="$(classify_check_result check-android-aar.sh 1 "${tmp}/aar.log")"
[ "${result}" = 'SKIP' ] || { printf 'expected direct missing AAR toolchain to be SKIP, got %s\n' "${result}" >&2; exit 1; }

printf '%s\n' 'SC_ANDROID_GRADLE_MISSING: Gradle absent' 'later unexpected failure' > "${tmp}/aar-failure.log"
result="$(classify_check_result check-android-aar.sh 1 "${tmp}/aar-failure.log")"
[ "${result}" = 'FAIL' ] || { printf 'expected failure after skip marker to stay FAIL, got %s\n' "${result}" >&2; exit 1; }

printf '%s\n' 'SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN' > "${tmp}/partial.log"
result="$(classify_check_result check-android-aar.sh 0 "${tmp}/partial.log")"
[ "${result}" = 'PARTIAL' ] || { printf 'expected successful host check with runtime skip to be PARTIAL, got %s\n' "${result}" >&2; exit 1; }

printf '%s\n' 'ordinary success' > "${tmp}/pass.log"
result="$(classify_check_result check-c.sh 0 "${tmp}/pass.log")"
[ "${result}" = 'PASS' ] || { printf 'expected ordinary success to be PASS, got %s\n' "${result}" >&2; exit 1; }

set +e
RUSTUP="${tmp}/missing-rustup" "${repo_root}/scripts/check-msrv.sh" > "${tmp}/msrv.log" 2>&1
code=$?
set -e
result="$(classify_check_result check-msrv.sh "${code}" "${tmp}/msrv.log")"
[ "${result}" = 'SKIP' ] || { printf 'expected missing rustup to be SKIP, got %s\n' "${result}" >&2; exit 1; }

printf '%s\n' 'check-all classification self-test passed'
