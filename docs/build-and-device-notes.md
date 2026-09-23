# Build worker and device notes

Operational notes for the Android verification loop, kept here so a later session does not rediscover
them. Nothing here is product behaviour or an architectural decision.

## The LAN worker

The worker (`192.168.2.109`) syncs the Android source from this LXC over SMB and runs
`:app:assembleRelease`, returning the APK and log to `/root/builds`. The request helper is
`/usr/local/bin/request-android-release-build [--wait]`, which refuses a dirty Android tree.

Failure signatures seen in this project, all environmental rather than code defects:

- `rm: cannot remove '.../android-source/app/build/intermediates/.../R.jar': Device or resource busy`
  during `scripts/build-rust.sh`. A **Gradle daemon left over from the previous successful build** holds
  files under `app/build`, and the script's cleanup uses `set -e`, so the build aborts before compiling
  anything.
- `文件".../rust-<job>.log"正由另一进程使用` - the same leftover processes holding the worker's own log.
- `e: Daemon compilation failed` at `:app:kaptGenerateStubsReleaseKotlin` - the Kotlin daemon dying; the
  same sources compiled successfully in an earlier run, so treat it as flakiness and retry once.

Required before each build (Windows, PowerShell):

    Get-Process -Name java,gradle,bash,cargo,rustc -ErrorAction SilentlyContinue | Stop-Process -Force
    cd 'F:\AI-Studio\Wallhub-Release-2.0\build-worker\android-source'
    .\gradlew --stop
    Remove-Item -Recurse -Force app\build, wallhub-rust\target -ErrorAction SilentlyContinue

Then start exactly **one** worker process. Two workers polling the same queue produce concurrent cargo
builds in one target directory (`failed to open object file: os error 2`, `LNK1104`).

A durable fix belongs in `Invoke-AndroidBuildWorker.ps1` (tolerate a busy `app/build`, or run
`gradlew --stop` first). That file lives on the worker and is not edited from this repository.

## Device readings

One signed release APK has been verified on the test device so far:

| Revision | AAR | What it proved |
| --- | --- | --- |
| `60cbd4f` | 0.1.7 (ABI 4) | install, cold start, `libsc_content_jni.so` loaded by the app's class loader, `WallHubSdkDepot: available=true capabilities=[CHUNK_VERIFICATION, CHUNK_DECODE]`, default engine still `wallhub-rust`, no FATAL or ANR |

Revisions 0.1.8 through 0.1.12 (ABI 5-8: pause/resume, depot range streams, Workshop negotiation and
its two mutations) are committed and their artifacts are published into the sibling Android
repository. Their signed release APKs are still waiting on a worker run; what *is* verified for them is
the isolated AAR device harness, which builds from the current sources and installs its own APK:

    SC_ANDROID_AAR_DEVICE_RUNTIME_OK abi=0 candidate=false
    SC_ANDROID_CM_TCP_SKIPPED reason=no-candidate
    SC_ANDROID_SESSION_FAILED stage=create ... network_timeout: CM discovery ...
    SC_ANDROID_ROUTE_EXERCISED stage=logon ordinal=3
    SC_ANDROID_DATA_PLANE_EXERCISED download_capability=true failure_ordinal=5

That proves the current native library loads and drives the engine, the session, and the data plane on
real hardware; it is not a substitute for the app-level run, which is the remaining gap.

## Installing without opening the app

`adb -s <serial> install -r <apk>` then, to cold-start and check the native load:

    adb -s <serial> logcat -c
    adb -s <serial> shell monkey -p com.wallhub.android -c android.intent.category.LAUNCHER 1
    adb -s <serial> shell pidof com.wallhub.android
    adb -s <serial> logcat -d | grep -iE 'WallHubSdkDepot|sc_content_jni|FATAL EXCEPTION|ANR in'
