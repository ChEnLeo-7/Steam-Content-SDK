#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:/opt/android-sdk/platform-tools:${PATH}"
export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME}/ndk/27.0.12077973}"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:-${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android26-clang}"
export CARGO_TARGET_DIR="${PWD}/target/android-conformance"

test -x "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}"
command -v adb >/dev/null

device_count="$(adb devices | grep -c $'\tdevice$' || true)"
if [ "${device_count}" -ne 1 ]; then
  printf 'expected exactly one connected Android device, found %s\n' "${device_count}" >&2
  exit 1
fi

device_abis="$(adb shell getprop ro.product.cpu.abilist | tr -d '\r')"
case ",${device_abis}," in
  *,arm64-v8a,*) ;;
  *)
    printf 'connected Android device is not ARM64; reported ABIs: %s\n' "${device_abis}" >&2
    exit 1
    ;;
esac

cargo build \
  --manifest-path test-sources/android/rust-conformance/Cargo.toml \
  --target aarch64-linux-android \
  --offline \
  --locked

local_binary="${CARGO_TARGET_DIR}/aarch64-linux-android/debug/sc-android-conformance"
remote_binary="/data/local/tmp/sc-android-conformance-$$"
cleanup() {
  adb shell rm -f "${remote_binary}" >/dev/null 2>&1 || true
}
trap cleanup EXIT INT TERM
adb push "${local_binary}" "${remote_binary}" >/dev/null
adb shell chmod 700 "${remote_binary}"
output="$(adb shell "${remote_binary}")"
printf '%s\n' "${output}"
case "${output}" in
  SC_ANDROID_CONFORMANCE_OK*) ;;
  *) exit 1 ;;
esac
