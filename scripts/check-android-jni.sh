#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${root_dir}"

node --test test-sources/android/jni-secret-hygiene.test.js

android_home="${ANDROID_HOME:-/opt/android-sdk}"
ndk_home="${ANDROID_NDK_HOME:-${android_home}/ndk/27.0.12077973}"
clang="${ndk_home}/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android26-clang"
if [ ! -x "${clang}" ]; then
  printf '%s\n' "SC_ANDROID_TOOLCHAIN_MISSING: no NDK compiler at ${clang}; source hygiene passed but C syntax was not compiled" >&2
  exit 0
fi

"${clang}" -fsyntax-only -O2 -std=c11 -Wall -Wextra -Werror \
  -I"${ndk_home}/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/include" \
  -Ibindings/cpp/include \
  bindings/android/src/main/c/sc_content_jni.c

printf '%s\n' 'SC_ANDROID_JNI_HYGIENE=OK'
