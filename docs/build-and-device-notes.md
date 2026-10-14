# Build and Device Runbook

This file contains operational commands only. Product requirements, architecture, interface policy, and completion gates live in the six specifications linked from `README.md`. Historical campaign readings and retired backend diagnostics remain in Git history and `progress.md`.

## 1. Local SDK checks

From the SDK repository root:

```bash
./scripts/check.sh
./scripts/check-all.sh
```

Run focused gates as required by `TECH_STACK.md`. `check-all.sh` may report an environment skip; a skip is never a pass. Logs are written below ignored `target/full-check/`.

Do not run WallHub Android Gradle builds in this LXC. SDK-only Android harness scripts are isolated and may run here when their documented tools/devices exist.

## 2. Android SDK harnesses

```bash
./scripts/check-android.sh             # cross-build only
./scripts/check-android-jni.sh         # JNI compile/hygiene
./scripts/check-android-aar.sh         # AAR build/host conformance
./scripts/check-android-device.sh      # native runtime; exactly one device
./scripts/check-android-aar-device.sh  # APK build/inspect; runtime with exactly one device
```

Before device checks:

```bash
adb devices -l
```

Proceed only when exactly one authorized compatible device is selected. The native harness uses `/data/local/tmp`; the AAR device harness installs and removes its private conformance package. Neither harness may write into a sibling WallHub repository.

## 3. WallHub Android release build

Use the authorized Windows LAN worker through the existing request helper:

```bash
/usr/local/bin/request-android-release-build --wait
```

The helper refuses a dirty Android tree. Only one worker may build a shared source/target directory at a time; concurrent workers can corrupt object/link outputs. If the worker has stale Java/Gradle processes, stop them and the Gradle daemon on the worker before retrying once. Do not put worker credentials in this repository, chat, logs, or command history.

A release artifact is not trusted until its embedded `libsc_content_ffi.so` matches the intended AAR/native artifact and source provenance. Record artifact coordinates, source commit, SHA-256, ABI version, and build result in `progress.md`.

## 4. Install without clearing application data

Use replacement install for an existing authorized test installation:

```bash
adb -s <serial> install -r <artifact.apk>
adb -s <serial> logcat -c
adb -s <serial> shell am force-stop com.wallhub.android
adb -s <serial> shell monkey -p com.wallhub.android -c android.intent.category.LAUNCHER 1
adb -s <serial> shell pidof com.wallhub.android
```

Never run `pm clear` as part of a normal verification loop: it destroys the host credential store and invalidates restore evidence. Uninstall/reinstall only when the operator explicitly chooses a destructive clean-install test.

The production app may be non-debuggable. Do not assume `run-as` or private-file access exists. Required runtime evidence must be surfaced through already-reviewed, redacted UI/log/diagnostic channels.

## 5. Device evidence rules

Before trusting a reading, record:

- SDK source commit and native ABI version;
- package/AAR/APK version and SHA-256;
- Android product source commit;
- device model/architecture and OS version, without retaining a private network address;
- exact operation, input classification, and expected state/error sequence;
- whether the evidence is build, host inspection, device runtime, live Steam, or parity.

Never retain passwords, Guard codes, QR URIs, refresh/session tokens, Depot Keys, CDN tokens, signed URLs, proxy authorization, raw account/protocol responses, proprietary content, or unredacted device identifiers.

For product parity, compare the same authorized input and record only reviewed outcomes: state/event/error sequence, file tree, lengths/hashes, durable resume behavior, Range bytes/seek/cancel/cache behavior, bounded resource metrics, and product-visible result.

## 6. Controlled live harness

`./scripts/check-auth-live.sh` builds/checks the harness; it does not by itself prove a real Steam run. A live run follows `TECH_STACK.md`, `SDK_USE_CASES.md`, and `SECURITY.md`:

- one process and account/session at a time;
- bounded duration, bytes, candidates, concurrency, retries, and deadlines;
- credentials entered locally through an echo-disabled prompt or host secure store;
- only owned or explicitly authorized content;
- stop on unknown protocol/authorization semantics;
- retain only redacted evidence.

## 7. Local Git backup

This unreleased repository intentionally has no remote. Accepted work must still be recoverable:

1. keep changes in small local commits after their required gates pass;
2. after an accepted campaign, create an owner-controlled dated bundle outside the repository, for example `git bundle create <backup-path>/steam-content-sdk-<date>.bundle --all`;
3. verify it with `git bundle verify <bundle>`;
4. never include ignored credentials, captures, build output, or proprietary content in a backup.

Adding a remote, pushing, or publishing still requires a separate explicit owner decision.

## 8. Recording results

Append exact observed commands, environment, artifacts, outcomes, skips, and failures to `progress.md`. Do not update a second handover/status/TODO document. Update the relevant authoritative English specification only when the durable requirement, interface, architecture, stack, or plan changed.
