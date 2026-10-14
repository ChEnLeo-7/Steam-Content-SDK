#!/usr/bin/env bash

# Classify one check without allowing an incidental environment marker to hide a later real failure.
# Prints one of PASS, PARTIAL, SKIP, or FAIL.
classify_check_result() {
  local check="$1"
  local code="$2"
  local log="$3"
  local last_line

  if [ "${code}" -eq 0 ]; then
    if grep -qE 'SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN|SC_BINDINGS_ANDROID_AAR_UNAVAILABLE|SC_BINDINGS_JAVA_SKIPPED' "${log}"; then
      printf '%s\n' PARTIAL
    else
      printf '%s\n' PASS
    fi
    return
  fi

  last_line="$(awk 'NF { line=$0 } END { print line }' "${log}")"
  case "${check}:${last_line}" in
    check-msrv.sh:SC_MSRV_TOOLCHAIN_MISSING:*) printf '%s\n' SKIP ;;
    check-android-jni.sh:SC_ANDROID_TOOLCHAIN_MISSING:*) printf '%s\n' SKIP ;;
    check-android.sh:SC_ANDROID_TOOLCHAIN_MISSING:*) printf '%s\n' SKIP ;;
    check-android-aar.sh:SC_ANDROID_TOOLCHAIN_MISSING:*) printf '%s\n' SKIP ;;
    check-android-aar.sh:SC_ANDROID_GRADLE_MISSING:*) printf '%s\n' SKIP ;;
    check-android-aar.sh:SC_ANDROID_READELF_MISSING:*) printf '%s\n' SKIP ;;
    *) printf '%s\n' FAIL ;;
  esac
}
