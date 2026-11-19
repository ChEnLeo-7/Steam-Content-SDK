#!/usr/bin/env bash
set -euo pipefail

export PATH="/root/.cargo/bin:/opt/android-sdk/platform-tools:${PATH}"
export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-${ANDROID_HOME}}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME}/ndk/27.0.12077973}"
# The NDK ships one prebuilt toolchain per host, so the default has to name this host's tag; a worker
# on another host sets CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER itself and the tag only matters for the
# derived CC/CXX/AR names below.
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    ndk_host_tag="windows-x86_64"
    ndk_tool_suffix=".cmd"
    ;;
  Darwin)
    ndk_host_tag="darwin-x86_64"
    ndk_tool_suffix=""
    ;;
  *)
    ndk_host_tag="linux-x86_64"
    ndk_tool_suffix=""
    ;;
esac
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:-${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/${ndk_host_tag}/bin/aarch64-linux-android26-clang${ndk_tool_suffix}}"
# `ring` and other build-script crates compile C/assembly through cc-rs, which reads the
# `CC_<target>`/`CXX_<target>`/`AR_<target>` variables rather than the cargo linker variable,
# so the NDK tools must also be exported under those names for the cross build to succeed.
ndk_bin="$(dirname "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}")"
# The ELF checks need a reader. A Linux host has binutils; the Windows worker only has the NDK's
# llvm-readelf, which reads the same headers.
readelf_bin="${READELF:-}"
if [ -z "${readelf_bin}" ]; then
  if command -v readelf >/dev/null 2>&1; then
    readelf_bin="$(command -v readelf)"
  elif [ -f "${ndk_bin}/llvm-readelf.exe" ]; then
    readelf_bin="${ndk_bin}/llvm-readelf"
  elif [ -f "${ndk_bin}/llvm-readelf" ]; then
    readelf_bin="${ndk_bin}/llvm-readelf"
  else
    printf '%s\n' "SC_ANDROID_READELF_MISSING: no readelf and no llvm-readelf under ${ndk_bin}; set READELF" >&2
    exit 1
  fi
fi
export CC_aarch64_linux_android="${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}"
export CXX_aarch64_linux_android="${ndk_bin}/aarch64-linux-android26-clang++${ndk_tool_suffix}"
export AR_aarch64_linux_android="${ndk_bin}/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="${CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS:+${CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS} }-C link-arg=-Wl,-z,max-page-size=16384"
export CARGO_TARGET_DIR="${PWD}/target/build/android-aar/rust"
# A caller that wants the resolved dependencies to survive the run points this at a persistent directory;
# the default stays inside `target/`, which is what a one-shot host wants.
export GRADLE_USER_HOME="${SC_AAR_GRADLE_USER_HOME:-${PWD}/target/build/android-aar/gradle-user-home}"
export GRADLE_RO_DEP_CACHE="${GRADLE_RO_DEP_CACHE:-/root/.gradle/caches}"

gradle="${GRADLE:-/root/.gradle/wrapper/dists/gradle-8.12.1-bin/eumc4uhoysa37zql93vfjkxy0/gradle-8.12.1/bin/gradle}"
native_dir="${PWD}/target/build/android-aar/jniLibs/arm64-v8a"
aar="${PWD}/target/build/android-aar/gradle/outputs/aar/sc-content-android-preview-release.aar"
classes="${PWD}/target/build/android-aar/verify/classes"
local_maven="${PWD}/target/build/android-aar/local-maven/org/jetbrains/kotlin"
project_cache="${PWD}/target/build/android-aar/project-cache"

expected_ndk_revision="27.0.12077973"
ndk_revision="$(sed -n 's/^Pkg.Revision = //p' "${ANDROID_NDK_HOME}/source.properties" 2>/dev/null || true)"
if [ "${ndk_revision}" != "${expected_ndk_revision}" ]; then
  printf 'SC_ANDROID_NDK_UNSUPPORTED: expected NDK %s at ANDROID_NDK_HOME, found %s\n' \
    "${expected_ndk_revision}" "${ndk_revision:-unknown}" >&2
  exit 1
fi

# The NDK ships target wrappers as `.cmd` files on Windows. MSYS does not report their execute bit,
# so the gate checks file presence. The Gradle shell wrapper has the same constraint on Windows.
if [ ! -f "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}" ]; then
  printf '%s\n' "SC_ANDROID_TOOLCHAIN_MISSING: no NDK linker at ${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}; install the Android NDK or set ANDROID_NDK_HOME" >&2
  exit 1
fi
if [ ! -f "${gradle}" ]; then
  printf '%s\n' "SC_ANDROID_GRADLE_MISSING: no Gradle at ${gradle}; set GRADLE to an installed Gradle 8.x" >&2
  exit 1
fi
test -f "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}"
test -f "${gradle}"
# The AAR project compiles to JVM 17 bytecode; any JDK from 17 to 21 can do that, and a worker that
# only has 21 (Zulu 21 here) must not be refused.
case "$(javac -version 2>&1)" in
  'javac 17.'* | 'javac 18.'* | 'javac 19.'* | 'javac 20.'* | 'javac 21.'*) ;;
  *) printf 'JDK 17-21 is required; found %s\n' "$(javac -version 2>&1)" >&2; exit 1 ;;
esac
mkdir -p "${native_dir}" "${classes}" \
  "${local_maven}/kotlin-stdlib/1.9.24" \
  "${local_maven}/kotlin-reflect/1.9.24"

# Seeding the local Maven layout from the host's Gradle cache is what lets the Gradle build run offline, so
# it is done when the cache holds the jars. A host whose cache does not have them yet is not an error: the
# build resolves them itself, and with `SC_AAR_GRADLE_OFFLINE=0` (or a warm persistent GRADLE_USER_HOME)
# the next run finds them here.
dep_cache="${GRADLE_RO_DEP_CACHE}"
kotlin_cache="${dep_cache}/modules-2/files-2.1/org.jetbrains.kotlin"
if [ -d "${kotlin_cache}/kotlin-stdlib/1.9.24" ] && [ -d "${kotlin_cache}/kotlin-reflect/1.9.24" ]; then
  cp "${kotlin_cache}"/kotlin-stdlib/1.9.24/*/kotlin-stdlib-1.9.24.jar \
    "${local_maven}/kotlin-stdlib/1.9.24/"
  cp "${kotlin_cache}"/kotlin-stdlib/1.9.24/*/kotlin-stdlib-1.9.24.pom \
    "${local_maven}/kotlin-stdlib/1.9.24/"
  cp "${kotlin_cache}"/kotlin-reflect/1.9.24/*/kotlin-reflect-1.9.24.jar \
    "${local_maven}/kotlin-reflect/1.9.24/"
  cp "${kotlin_cache}"/kotlin-reflect/1.9.24/*/kotlin-reflect-1.9.24.pom \
    "${local_maven}/kotlin-reflect/1.9.24/"
else
  printf '%s\n' "SC_ANDROID_JAR_CACHE_ABSENT: no Kotlin 1.9.24 under ${kotlin_cache}; the Gradle build resolves it itself"
fi
gradle_offline="--offline"
if [ "${SC_AAR_GRADLE_OFFLINE:-1}" = "0" ]; then
  gradle_offline=""
fi

# An optimized, stripped core. This used to build the dev profile, which compiled the code unoptimized and
# linked 92.6 MiB of DWARF into a 104 MiB library - 89% of every published APK, and debug information the
# loader never reads. The exported symbols live in the dynamic table, which stripping keeps.
node --test test-sources/android/elf-16k.test.js
cargo build -p sc-content-ffi --release --target aarch64-linux-android --offline --locked
cp "${CARGO_TARGET_DIR}/aarch64-linux-android/release/libsc_content_ffi.so" "${native_dir}/"

# Strip the debug information here rather than relying on the profile, so the published artifact is lean
# whatever the toolchain's own strip support is. --strip-debug leaves the dynamic symbol table alone, which is
# what the loader resolves the exported calls through and what the ABI conformance check reads.
strip_bin="${ndk_bin}/llvm-strip"
if [ ! -x "${strip_bin}" ] && [ -x "${strip_bin}.exe" ]; then
  strip_bin="${strip_bin}.exe"
fi
if [ -x "${strip_bin}" ]; then
  "${strip_bin}" --strip-debug "${native_dir}/libsc_content_ffi.so"
  printf '%s\n' "SC_ANDROID_AAR_STRIP=OK libsc_content_ffi.so"
else
  printf '%s\n' "SC_ANDROID_AAR_STRIP=SKIPPED no llvm-strip under ${ndk_bin}; the library keeps its debug information" >&2
fi

"${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER}" \
  -shared -fPIC -O2 -Wall -Wextra -Werror \
  -I"${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/${ndk_host_tag}/sysroot/usr/include" \
  -I"${PWD}/bindings/cpp/include" \
  "${PWD}/bindings/android/src/main/c/sc_content_jni.c" \
  -L"${native_dir}" -lsc_content_ffi \
  -Wl,--no-undefined -Wl,-z,defs -Wl,-z,max-page-size=16384 -Wl,-soname,libsc_content_jni.so \
  -o "${native_dir}/libsc_content_jni.so"
if [ -x "${strip_bin}" ]; then
  "${strip_bin}" --strip-debug "${native_dir}/libsc_content_jni.so"
fi
node scripts/check-android-elf-16k.js "${native_dir}/libsc_content_ffi.so" "${native_dir}/libsc_content_jni.so"

"${gradle}" ${gradle_offline} --no-daemon --project-cache-dir "${project_cache}" -p bindings/android clean
typedef_dir="${PWD}/target/build/android-aar/gradle/intermediates/annotations_typedef_file/release/extractReleaseAnnotations"
mkdir -p "${typedef_dir}"
: > "${typedef_dir}/typedefs.txt"
"${gradle}" ${gradle_offline} --no-daemon --project-cache-dir "${project_cache}" \
  -p bindings/android testReleaseUnitTest assembleRelease

test -f "${aar}"
unzip -Z1 "${aar}" | LC_ALL=C sort > "${PWD}/target/build/android-aar/verify/aar-entries.txt"
grep -Fx 'classes.jar' "${PWD}/target/build/android-aar/verify/aar-entries.txt"
awk '
  $0 == "jni/arm64-v8a/libsc_content_ffi.so" { ffi++ }
  $0 == "jni/arm64-v8a/libsc_content_jni.so" { jni++ }
  END {
    if (ffi != 1 || jni != 1) {
      print "Expected exactly one entry for each Android native library" > "/dev/stderr"
      exit 1
    }
  }
' "${PWD}/target/build/android-aar/verify/aar-entries.txt"

aar_native_verify="$(mktemp -d "${PWD}/target/build/android-aar/verify/native.XXXXXXXX")"
trap 'rm -rf "${aar_native_verify}"' EXIT
unzip -p "${aar}" jni/arm64-v8a/libsc_content_ffi.so > "${aar_native_verify}/libsc_content_ffi.so"
unzip -p "${aar}" jni/arm64-v8a/libsc_content_jni.so > "${aar_native_verify}/libsc_content_jni.so"
node scripts/check-android-elf-16k.js "${aar_native_verify}/libsc_content_ffi.so" "${aar_native_verify}/libsc_content_jni.so"

rm -rf "${classes}"
mkdir -p "${classes}"
unzip -p "${aar}" classes.jar > "${PWD}/target/build/android-aar/verify/classes.jar"
javac -cp "${PWD}/target/build/android-aar/verify/classes.jar" \
  -d "${classes}" \
  "${PWD}/test-sources/android/aar-conformance/src/main/java/io/steamcontent/sdk/conformance/JavaConsumer.java"

"${readelf_bin}" -h "${native_dir}/libsc_content_ffi.so" | grep -E 'Class:[[:space:]]+ELF64'
"${readelf_bin}" -h "${native_dir}/libsc_content_ffi.so" | grep -E 'Machine:[[:space:]]+AArch64'
"${readelf_bin}" -h "${native_dir}/libsc_content_jni.so" | grep -E 'Machine:[[:space:]]+AArch64'
"${readelf_bin}" -d "${native_dir}/libsc_content_jni.so" | grep 'libsc_content_ffi.so'

# Stage the AAR in a Maven layout under this repository's own target directory. A consuming
# repository copies this directory into its local repository; this script never writes into a
# sibling WallHub checkout. The version is bumped whenever the artifact content changes, because a
# Gradle consumer caches a static version and would otherwise keep using the previous AAR.
aar_version="${SC_ANDROID_AAR_VERSION:-0.1.20}"
maven_out="${PWD}/target/build/android-aar/maven/io/steamcontent/sdk/sc-content-android-preview/${aar_version}"
mkdir -p "${maven_out}"
staged_aar="${maven_out}/sc-content-android-preview-${aar_version}.aar"
if [ -f "${staged_aar}" ] && ! cmp -s "${aar}" "${staged_aar}"; then
  printf 'SC_ANDROID_AAR_VERSION_IMMUTABLE: %s already contains different bytes; bump SC_ANDROID_AAR_VERSION\n' \
    "${staged_aar}" >&2
  exit 1
fi
cp "${aar}" "${staged_aar}"
cat > "${maven_out}/sc-content-android-preview-${aar_version}.pom" <<POM
<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0"
         xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 http://maven.apache.org/xsd/maven-4.0.0.xsd">
  <modelVersion>4.0.0</modelVersion>
  <groupId>io.steamcontent.sdk</groupId>
  <artifactId>sc-content-android-preview</artifactId>
  <version>${aar_version}</version>
  <packaging>aar</packaging>
  <description>Local preview of the Steam Content SDK Android AAR (arm64-v8a). Not published.</description>
  <dependencies>
    <dependency>
      <groupId>org.jetbrains.kotlinx</groupId>
      <artifactId>kotlinx-coroutines-core</artifactId>
      <version>1.9.0</version>
      <scope>compile</scope>
    </dependency>
  </dependencies>
</project>
POM

printf 'SC_ANDROID_AAR_BUILD_OK %s\n' "${aar}"
printf 'SC_ANDROID_AAR_MAVEN_OK %s\n' "${maven_out}"
printf 'SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN\n'
