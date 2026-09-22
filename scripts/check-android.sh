#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:/opt/android-sdk/platform-tools:${PATH}"
export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-/opt/android-sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME}/ndk/27.0.12077973}"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:-${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android26-clang}"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="${CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER:-${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin/armv7a-linux-androideabi26-clang}"

# NDK r27 ships only API-suffixed tool wrappers, while some build scripts look for the bare
# `aarch64-linux-android-clang` name. Point cc-rs and cargo at the real tools explicitly.
ndk_bin="$(dirname "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}")"
export CC_aarch64_linux_android="${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}"
export CXX_aarch64_linux_android="${ndk_bin}/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="${ndk_bin}/llvm-ar"
export CC_armv7_linux_androideabi="${CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER}"
export CXX_armv7_linux_androideabi="${ndk_bin}/armv7a-linux-androideabi26-clang++"
export AR_armv7_linux_androideabi="${ndk_bin}/llvm-ar"

if [ ! -x "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}" ]; then
  printf '%s\n' "SC_ANDROID_TOOLCHAIN_MISSING: no NDK linker at ${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}; install the Android NDK or set ANDROID_NDK_HOME" >&2
  exit 1
fi

cargo build --workspace --target aarch64-linux-android --offline --locked
