#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:/opt/android-sdk/platform-tools:${PATH}"
export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-/opt/android-sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME}/ndk/27.0.12077973}"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:-${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android31-clang}"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="${CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER:-${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin/armv7a-linux-androideabi31-clang}"

test -x "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}"

cargo build --workspace --target aarch64-linux-android --offline --locked
