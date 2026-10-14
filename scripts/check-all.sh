#!/usr/bin/env bash
#
# The full verification sweep.
#
# `./scripts/check.sh` is the fast canonical gate that `AGENTS.md` requires. This script runs every
# specialized check in the repository as well, because a check that nothing runs is a check that rots: two
# standalone harnesses had stopped building after a `HttpRequest` field change, the static ABI allowlist
# comparison had picked up a third-party *local* symbol as a public one, and both had gone unnoticed for
# several commits.
#
# A check whose toolchain is absent prints its own `SC_*` marker; that is reported here as SKIP, never as a
# pass, so a missing toolchain can never be read as evidence. Device conformance scripts are deliberately
# not in this list because `AGENTS.md` requires them to be run only with exactly one device attached.
set -uo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${root_dir}"
export PATH="/root/.cargo/bin:${PATH}"

log_dir="${root_dir}/target/full-check"
mkdir -p "${log_dir}"

checks=(
  check-secrets.sh
  check-docs.sh
  check.sh
  check-msrv.sh
  check-protocol.sh
  check-services.sh
  check-schema.sh
  check-supply-chain.sh
  check-c.sh
  check-cpp.sh
  check-dotnet.sh
  check-node.sh
  check-node-range.sh
  check-http-fault.sh
  check-process-resume.sh
  check-auth-live.sh
  check-android-jni.sh
  check-android.sh
  check-android-aar.sh
  check-bindings.sh
)

# Markers that mean "this environment cannot run the check", reported as SKIP rather than as a failure.
skip_markers='SC_MSRV_TOOLCHAIN_MISSING|SC_ANDROID_GRADLE_MISSING|SC_ANDROID_TOOLCHAIN_MISSING|SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN|SC_BINDINGS_ANDROID_AAR_UNAVAILABLE'

failed=0
skipped=0
partial=0
printf '%-24s %-16s %s\n' CHECK RESULT LOG
for check in "${checks[@]}"; do
  log="${log_dir}/${check}.log"
  started="$(date +%s)"
  ./scripts/"${check}" >"${log}" 2>&1
  code=$?
  elapsed=$(( $(date +%s) - started ))
  if [ "${code}" -eq 0 ] && grep -qE "${skip_markers}" "${log}"; then
    result="PASS (with skip)"
    partial=$(( partial + 1 ))
  elif [ "${code}" -eq 0 ]; then
    result="PASS"
  elif grep -qE "${skip_markers}" "${log}"; then
    result="SKIP (env)"
    skipped=$(( skipped + 1 ))
  else
    result="FAIL (${code})"
    failed=$(( failed + 1 ))
  fi
  printf '%-24s %-16s %ss  %s\n' "${check}" "${result}" "${elapsed}" "${log}"
done

printf '%s\n' "full sweep: $(( ${#checks[@]} - failed - skipped - partial )) pass, ${partial} pass with an environment skip inside, ${skipped} skipped for the environment, ${failed} failed"
if [ "${failed}" -ne 0 ]; then
  printf '%s\n' 'a check failed; read its log above' >&2
  exit 1
fi
