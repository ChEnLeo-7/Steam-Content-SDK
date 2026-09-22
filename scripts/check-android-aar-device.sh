#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="/root/.cargo/bin:/opt/android-sdk/platform-tools:${PATH}"
export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-${ANDROID_HOME}}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME}/ndk/27.0.12077973}"
export GRADLE_USER_HOME="${root}/target/build/android-aar-device/gradle-user-home"
export GRADLE_RO_DEP_CACHE="${GRADLE_RO_DEP_CACHE:-/root/.gradle/caches}"

gradle="${GRADLE:-/root/.gradle/wrapper/dists/gradle-8.12.1-bin/eumc4uhoysa37zql93vfjkxy0/gradle-8.12.1/bin/gradle}"
project="${root}/test-sources/android/aar-device"
output="${root}/target/build/android-aar-device"
project_cache="${output}/project-cache"
apk="${output}/gradle/outputs/apk/debug/sc-content-aar-device-conformance-debug.apk"
package="io.steamcontent.sdk.conformance.device"
runner="${package}/io.steamcontent.sdk.conformance.device.ConformanceInstrumentation"
entries="${output}/verify/apk-entries.txt"
build_tools="${ANDROID_SDK_ROOT}/build-tools/35.0.0"

if [ ! -x "${gradle}" ]; then
  printf '%s\n' "SC_ANDROID_GRADLE_MISSING: no Gradle executable at ${gradle}; set GRADLE to an installed Gradle 8.x" >&2
  exit 1
fi
if [ ! -x "${build_tools}/aapt" ] || [ ! -x "${build_tools}/apksigner" ]; then
  printf '%s\n' "SC_ANDROID_BUILD_TOOLS_MISSING: no aapt/apksigner under ${build_tools}; install the Android SDK build tools" >&2
  exit 1
fi
mkdir -p "${output}/verify"

aar_output="$("${root}/scripts/check-android-aar.sh")"
printf '%s\n' "${aar_output}" | grep -v '^SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN$'
"${gradle}" --offline --no-daemon --project-cache-dir "${project_cache}" -p "${project}" clean assembleDebug

test -f "${apk}"
unzip -Z1 "${apk}" | LC_ALL=C sort > "${entries}"
grep -Fx 'lib/arm64-v8a/libsc_content_ffi.so' "${entries}"
grep -Fx 'lib/arm64-v8a/libsc_content_jni.so' "${entries}"
if grep -Eq '^lib/(armeabi-v7a|x86|x86_64)/' "${entries}"; then
  printf 'APK contains an unsupported native ABI\n' >&2
  exit 1
fi
unzip -p "${apk}" 'classes*.dex' | strings | grep -F 'SC_ANDROID_AAR_DEVICE_RUNTIME_OK'
unzip -p "${apk}" 'classes*.dex' | strings | grep -F 'ConformanceInstrumentation'
"${build_tools}/aapt" dump xmltree "${apk}" AndroidManifest.xml | grep -F 'ConformanceInstrumentation'
"${build_tools}/apksigner" verify "${apk}"
readelf -d "${output}/gradle/intermediates/merged_native_libs/debug/mergeDebugNativeLibs/out/lib/arm64-v8a/libsc_content_jni.so" \
  | grep 'libsc_content_ffi.so'

printf 'SC_ANDROID_AAR_DEVICE_BUILD_OK %s\n' "${apk}"

if ! command -v adb >/dev/null; then
  printf 'SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN adb is unavailable\n'
  exit 0
fi
mapfile -t devices < <(adb devices | awk '$2 == "device" { print $1 }')
if [ "${#devices[@]}" -eq 0 ]; then
  printf 'SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN no connected Android device\n'
  exit 0
fi
if [ "${#devices[@]}" -ne 1 ]; then
  printf 'expected exactly one connected Android device, found %s\n' "${#devices[@]}" >&2
  exit 1
fi

serial="${devices[0]}"
device_abis="$(adb -s "${serial}" shell getprop ro.product.cpu.abilist | tr -d '\r')"
case ",${device_abis}," in
  *,arm64-v8a,*) ;;
  *)
    printf 'connected Android device is not ARM64; reported ABIs: %s\n' "${device_abis}" >&2
    exit 1
    ;;
esac

installed=0
cleanup() {
  if [ "${installed}" -eq 1 ]; then
    adb -s "${serial}" uninstall "${package}" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT INT TERM

# A host-supplied CM endpoint turns the run into a live network probe, so it is opt-in: the default
# stays the loopback route, which touches nothing outside the device. The value is a public address,
# never a credential, and a live run belongs to the operator.
instrument_args=()
if [ -n "${SC_ANDROID_CM_CANDIDATE:-}" ]; then
  instrument_args=(-e cmCandidate "${SC_ANDROID_CM_CANDIDATE}")
fi

adb -s "${serial}" install -r "${apk}" >/dev/null
installed=1
# The probes report one result line per stage through the result bundle and the log, and `am
# instrument -w` does not print every bundle key on every platform version. The log is drained
# separately so a stage reading is never lost to the launcher's output format.
adb -s "${serial}" logcat -c >/dev/null 2>&1 || true
output_text="$(adb -s "${serial}" shell am instrument -w ${instrument_args[@]+"${instrument_args[@]}"} "${runner}")"
printf '%s\n' "${output_text}"
adb -s "${serial}" logcat -d -s ScAarConformance:I 2>/dev/null | grep -F 'SC_ANDROID_' || true
if grep -Fq 'SC_ANDROID_AAR_DEVICE_RUNTIME_FAILED' <<<"${output_text}" ||
  grep -Fq 'INSTRUMENTATION_FAILED' <<<"${output_text}" ||
  grep -Fq 'INSTRUMENTATION_ABORTED' <<<"${output_text}"; then
  printf '%s\n' "device conformance reported a failure" >&2
  exit 1
fi
grep -F 'SC_ANDROID_AAR_DEVICE_RUNTIME_OK' <<<"${output_text}"
# The instrumentation only prints the success line after every assertion passed, and prints the
# FAILED line instead when one did not. `am instrument` on API 36 reports the result bundle in its
# raw status format and no longer emits the legacy `INSTRUMENTATION_CODE` trailer, so that trailer is
# accepted when present rather than required.
if grep -Fq 'INSTRUMENTATION_CODE' <<<"${output_text}"; then
  grep -F 'INSTRUMENTATION_CODE: -1' <<<"${output_text}"
fi
