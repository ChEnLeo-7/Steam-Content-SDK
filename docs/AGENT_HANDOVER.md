# Agent Handover — WallHub × Steam Content SDK

> 本文件是**换 Agent 后的第一份必读状态文档**：当前项目状态、这一轮改了什么、开发进展停在哪里、下一步做什么。
> 它记录的是"事实与位置"，架构决策仍在 ADR 里；操作细节在
> [`build-and-device-notes.md`](build-and-device-notes.md)，证据流水在 `progress.md` 的 `CD4c` 一节。

Read order for a new session:

1. **this file** — where the project is right now;
2. [`../progress.md`](../progress.md) — evidence log; the latest campaign is `CD4c: The First Complete Device Download`;
3. [`adr/0020-live-development-and-wallhub-integration-contract.md`](adr/0020-live-development-and-wallhub-integration-contract.md) — the binding live-test / credential / Android / deletion contract;
4. [`AGENT_DEVELOPMENT_GUIDE.md`](AGENT_DEVELOPMENT_GUIDE.md) — the standing implementation guide;
5. [`build-and-device-notes.md`](build-and-device-notes.md) — how to build, install, and read.

Last updated: **2026-09-25 ~04:20 UTC** (device time 12:05, UTC+8).

---

## 1. Snapshot

| Item | Value |
| --- | --- |
| SDK repo | `/root/pi/Wallhub-Release-2.0/Steam Content SDK`, working tree clean; HEAD is the newest commit (`git log --oneline -1`) |
| Android repo | `/root/pi/Wallhub-Release-2.0/WallHub for Android`, working tree clean; HEAD is the newest commit |
| Webview repo | untouched this campaign |
| AAR pin | `io.steamcontent.sdk:sc-content-android-preview:0.1.34`, sha256 `2726946507a840c34b845eae16267a7096275e4721e715d6f7e996c1fc8d02cc` |
| Installed APK | `/root/builds/wallhub-release-20260925T034728Z-1409418431.apk` (device install 11:47 device time) |
| ABI | major/minor unchanged, `SC_WIN_ABI_SYMBOLS=OK count=80`, no new exports this campaign |
| Temporary flags | `gradle.properties` still has `wallhub.useSdkDepotCore/useSdkSession/useSdkRangeStream=true` (all three). The installed APK is a flag-on build. |
| Test device | `192.168.2.234:33445`, reachable with `adb` from this LXC; app is **not** debuggable |
| Build worker | Windows `MYCOLORFUL` `192.168.2.109` (SSH port 8022, key `~/.ssh/wallhub-worker`); queue daemon + SDK checker alive |
| Test account | the operator's, already signed in on the device; token lives in the app's encrypted store |
| Test item | Workshop `3799142774` "Rhine Lab" (app/depot `431960`, item size 43.8 MB, type: website/HTML) |

Nothing in either repository has been pushed anywhere. All commits are local, per ADR 0020.

## 2. The objective and its stop condition

Verbatim from the owner's goal:

> 在 WallHub for Android 上让自研 Rust 核心（Steam Content SDK）完全替代旧后端，并以"完全替代 kSteam"为完成条件：
> 会话、内容解析（含 Workshop→app/depot/manifest）、下载控制与 Range 流都必须由 SDK 能力族服务，产品侧只剩薄适配层；
> 旧路径在 parity 证据记录后删除，删掉 kSteam（5 个 Kotlin 文件：`KSteamSessionRepository`、`SteamCredentialStore`、
> `KsteamEncryptedPersistenceDriver`、`KSteamContentAccess`、`SteamContentTransfer`）与 `wallhub-rust`
> （1080 行 + 构建步骤 + jniLibs）即达成目标并停止。Webview 侧放缓，仅保持 Node 绑定与 ABI 机械同步。

Standing rules that still bind:

- Report to the operator and get confirmation before each LAN worker build push.
- Flag-on builds flip `gradle.properties` temporarily; revert before the campaign closes.
- Android changes are committed locally and never pushed.
- Never put a credential, token, or signed URL in chat, source, logs, or fixtures.
- Evidence discipline: every claim needs an observed reading and a `file:line`; no guessed root causes.

## 3. What is proven on the device today

All of the following were read from `adb logcat` or the app's own UI on the test device with SDK **0.1.34**:

- **Session survives a cold start without a password.** `credential_load present=true non_empty=true
  length_class=long stage=restore` → `credential_roundtrip match=true unchanged=true` →
  `credential_persisted persisted=true stage=restore` → `phase_signed_in`. Repeated on two consecutive cold
  starts and again on every later launch of this campaign.
- **The app's encrypted credential store is byte-lossless.** `credential_roundtrip match=true` compares the
  token read back from the store with the one the SDK retained.
- **One live session serves the content path.** `content session reused=true`.
- **Workshop → app/depot/manifest resolution runs in the SDK.** `download served by=steam-content-sdk
  app=431960 depot=431960`.
- **The complete download runs through the SDK.** The task reaches `DOWNLOADING`, every chunk is fetched,
  decrypted, decompressed and staged, publication completes, the app's own worker returns
  `Worker result SUCCESS`, and the item appears in the app's **已完成 (completed)** list at 43.8 MB.
- **The published content is usable.** The app's **本地 (local)** screen lists the item as
  `HTML · 32.1 MB`, i.e. the app walked the published tree and typed it from its content.

The long-standing owner question ("a freshly installed build cannot reuse the login") is answered: it was
never the store. Steam refused the restore's token logon because the common header's SteamID was left empty,
and an earlier defect made a dropped CM connection look like a rejected credential. Both are fixed and
device-verified.

## 4. What changed this campaign

Six device readings, six fixes, each one verified before the next reading. Full narrative in `progress.md` §CD4c.

| Reading on the device | Root cause found | Fix |
| --- | --- | --- |
| `class=3 stage=restore cause=RemoteClosed` (previously `class=2`) | A CM that closes during the token logon was reported as a rejected credential, so nothing retried; and one attempt never moved to another CM | `9c85be4` transport cause → `NETWORK` ordinal + bounded candidate failover in one attempt; `2acb280` token logon paired with the persistent auth session |
| restored token answered `result=Some(5)` (InvalidPassword) 19 s and 12 min after a fresh logon | The token logon's common header omitted the SteamID; the reference always sends `SteamID(0, DesktopInstance, Public, Individual)` | `0546e2c` `header_steam_id()` |
| `invalid download plan: chunk layout is not contiguous` | The decode preflight accepts a file whose chunks are listed out of offset order (its own comment says so); the download plan still required array order | `a9f88b6` plan checks coverage by sorted ranges, listing order is only the fetch sequence |
| `content corrupted: encoded size is 46356, expected 46416` | The composed download factory handed the engine a *decoding* source, while `ChunkSource` is documented as "a source of encoded payloads" and the engine decodes what it fetches | `6519021` new `EncodedCdnSource`; the adapter that let the two be crossed was removed |
| `content corrupted: decoded size is 46416, expected 46356` | `decode_chunk_auto` decrypts before sniffing compression, and the composed request never carried a depot key (`decode_key: None`) | `7995c24` `DepotDownloadRequest::with_decode_key`, wired from the resolved target |
| `download committed 108 of 886 files before publication stopped: storage path is unsafe` | Real manifests state one entry per **directory** (`EDepotFileFlag::Directory = 64`) beside one per file; the run published every entry, so a directory's own entry met the directory its files had created | `fb3043d` publication walks content entries only, and `PartialCommit` now names the manifest index |

Application-side commits in the same span: diagnostics `8d23de4` (SDK's own failure text + credential
read-back) and `61655ae` (every session stage mirrored to logcat), plus the AAR pins `35a6127`, `143c82f`,
`b80e71d`, `de659dc`, `52ed862`, `bd8a2cb`.

Tests worth knowing about (they encode the contract, not just the bug):

- `sc-content::account_restore_fails_over_when_a_cm_drops_the_logon` — two-candidate loopback harness where
  the preferred CM hangs up after reading the logon.
- `sc-download::a_file_whose_chunks_are_listed_out_of_offset_order_is_plannable`.
- `sc-download::a_manifest_directory_entry_is_not_published_as_a_file` — removes the filter and the test
  reproduces the device failure as
  `PartialCommit { published_files: 2, total_files: 3, file_index: 2, cause: UnsafePath }`.
- `sc-content::session_download::tests::*` — the provider fixtures now **encrypt** their chunk payloads under
  the key their target grants, so a download that never decrypts fails the test (the old fixtures hid that bug).
- `sc-protocol::a_token_logon_header_always_names_an_account`,
  `sc-content-ffi::an_interrupted_logon_is_the_network_class_and_a_refused_token_is_not`.

## 5. Where the pieces live

SDK (Rust):

- session & resolution: `crates/sc-content/src/account_session.rs` (`restore_session`,
  `connect_and_complete_token_logon`, `resolve_workshop_content` in `lib.rs`, `published_file_model.rs`,
  `product_info.rs::workshop_depot_facts`);
- download composition: `crates/sc-content/src/session_download.rs`, `composition.rs`,
  `cdn_chunk_source.rs` (`EncodedCdnSource` = download, `DecodingCdnSource` = range reader);
- engine: `crates/sc-download/src/lib.rs` (`DownloadPlan`, publish loop), `crates/sc-storage/src/lib.rs`
  (`FileStorage::publish`), `crates/sc-depot/src/lib.rs` (container/envelope/decrypt/decode + preflight);
- protocol: `crates/sc-protocol/src/async_client.rs` (`access_token_logon`, `header_steam_id`);
- ABI: `crates/sc-content-ffi/src/session.rs` (`failure_ordinal`), `download.rs`, `lib.rs`;
- Kotlin binding: `bindings/kotlin/src/main/kotlin/io/steamcontent/sdk/SteamContent.kt`, JNI C in
  `bindings/android/src/main/c/sc_content_jni.c`.

Android (`WallHub for Android`):

- adapter: `app/src/main/kotlin/com/wallhub/android/data/steam/` (`SteamContentSdkSessionBackend.kt`,
  `SteamContentSdkSessionPlatform.kt`, `SteamContentSdkEngine.kt`, `SteamContentSdkRouteFactory.kt`,
  `SteamContentSdkCredentialProvider.kt`, `SteamCredentialStore.kt`,
  `SteamContentSdkWorkshopRepository.kt` — **implemented but not bound into the graph yet**);
- download transport: `app/src/main/kotlin/com/wallhub/android/data/downloads/`
  (`SteamContentSdkWorkshopTransfer.kt`, `SteamContentSdkEngineSession.kt`, `SteamContentSdkVideoFileSelection.kt`);
- wiring: `app/src/main/kotlin/com/wallhub/android/di/RepositoryModule.kt`,
  `di/SteamSessionBackendModule.kt` (flags `BuildConfig.USE_SDK_*` are defined in `app/build.gradle.kts`).

## 6. How to run one verification loop

Everything below is what this campaign actually ran. Copy it, do not improvise.

### 6.1 Local Rust work (allowed on this LXC)

```bash
cd "/root/pi/Wallhub-Release-2.0/Steam Content SDK"
export PATH="$PATH:/root/.cargo/bin"
./scripts/check.sh          # fmt + locked offline tests + clippy (warnings denied)
./scripts/check-auth-live.sh # builds the live harness, no network
```

Do **not** compile the Android app on this LXC — the toolchain lives on the Windows worker.

### 6.2 Build the AAR on the worker (SDK + AAR + Windows test sweep)

The remote shell is `cmd`, so PowerShell is sent base64/UTF-16LE:

```bash
python3 - <<'PY' > /tmp/enc.txt
import base64
s = r'''$p = (Get-Content 'F:/AI-Studio/Wallhub-Release-2.0/build-worker/smb_pass.txt' -Raw).Trim()
net use \\192.168.2.155\root /user:root $p | Out-Null
$env:SC_ANDROID_AAR_VERSION = '0.1.35'
& 'F:\AI-Studio\Wallhub-Release-2.0\build-worker\Invoke-SdkCheckWorker.ps1' -SkipShareConnect
'''
print(base64.b64encode(s.encode('utf-16-le')).decode())
PY
timeout 3000 ssh -i ~/.ssh/wallhub-worker -o BatchMode=yes -p 8022 Test@192.168.2.109 \
  "powershell.exe -NoProfile -ExecutionPolicy Bypass -EncodedCommand $(cat /tmp/enc.txt)" | tail -40
```

Success lines to look for: `SC_WIN_SDK_CHECK=OK`, `SC_WIN_SDK_C_CONFORMANCE=OK`,
`SC_WIN_ABI_SYMBOLS=OK count=80`, `SC_WIN_SDK_AAR_PUBLISH=OK version=… sha256=…`, `SC_WIN_RESULT=OK`.
The AAR stays on the worker; copy it back and pin it:

```bash
B="Test@192.168.2.109:F:/AI-Studio/Wallhub-Release-2.0/build-worker/sdk-source/target/build/android-aar/maven/io/steamcontent/sdk/sc-content-android-preview/0.1.35"
mkdir -p /tmp/aar135 && scp -i ~/.ssh/wallhub-worker -P 8022 "$B/sc-content-android-preview-0.1.35.aar" "$B/sc-content-android-preview-0.1.35.pom" /tmp/aar135/
A="/root/pi/Wallhub-Release-2.0/WallHub for Android/sc-sdk-maven/repository/io/steamcontent/sdk/sc-content-android-preview/0.1.35"
mkdir -p "$A" && cp /tmp/aar135/* "$A"/
cd "/root/pi/Wallhub-Release-2.0/WallHub for Android"
sed -i 's|sc-content-android-preview:0.1.34|sc-content-android-preview:0.1.35|' app/build.gradle.kts
git add -A && git commit -m "build(sdk): pin the Android preview AAR at 0.1.35"
```

### 6.3 Build and install the app

```bash
cd "/root/pi/Wallhub-Release-2.0/WallHub for Android"
/usr/local/bin/request-android-release-build --wait      # refuses a dirty tree; artifact under /root/builds
adb install -r /root/builds/<artifact>.apk                # NEVER use `pm clear`
```

Confirm the APK carries the pinned AAR before trusting a reading:

```bash
unzip -p /root/builds/<artifact>.apk lib/arm64-v8a/libsc_content_ffi.so | sha256sum
unzip -p /tmp/aar135/sc-content-android-preview-0.1.35.aar jni/arm64-v8a/libsc_content_ffi.so | sha256sum
```

### 6.4 Read the device

```bash
adb logcat -c
adb shell am force-stop com.wallhub.android
adb shell monkey -p com.wallhub.android -c android.intent.category.LAUNCHER 1
sleep 20
adb logcat -d -v time | grep -aE "WallHubSteamSession|WallHubSdk|WallHubDownload|WallHubSdkTransfer"
```

Session readings to expect on a healthy build: `credential_load …` → `credential_roundtrip match=true` →
`phase_signed_in`, with **no** `attempt failure class=` line.

To exercise a download without the operator: capture a screenshot, then tap the first card's 下载 button
(1080×2160 screen in this campaign: `adb shell input tap 315 1015`). A completed run shows
`Worker result SUCCESS` in logcat and the item under 我的 → 下载管理 → 已完成.

### 6.5 Live probe without a password (added this campaign)

`session-abi-restore-token` restores from a token in a local file, so the restore half can be read on its own
(this is how "Steam answers a refused token instead of closing the connection" was established):

```bash
export SC_STEAM_ROOTS_PEM=/etc/ssl/certs/ca-certificates.crt
./test-sources/harness/auth-live/target/release/sc-auth-live-smoke \
  session-abi-restore-token --account <account> --token /tmp/bogus.token [--transport steam3|wss]
```

A synthetic JWT of any length answers `authentication failed during AccessTokenLogon cause=RemoteResult
(result=Some(5))`; a closed connection instead means the payload or the logon shape is wrong.

## 7. What remains (priority order)

1. **Bind the Workshop reads to the SDK.** `SteamContentSdkWorkshopRepository` already implements
   `SteamUnifiedWorkshopRepository`, `AccountWorkshopRepository`, and `SteamPlaytimeRepository`
   (`SteamContentSdkWorkshopRepository.kt:125-127`) but nothing binds it; `RepositoryModule.kt:131/139/143`
   still resolve to `KSteamSessionRepository`. Add a flag (e.g. `wallhub.useSdkWorkshop` → `BuildConfig`),
   route the bindings, prove browse/details/profile on the device, then delete kSteam.
2. **Read the Range-stream arm on the device** (`wallhub.useSdkRangeStream`), including a paused/seek read.
3. **Delete the old backend** (the completion condition), in this order: unbind kSteam → delete the five
   kSteam Kotlin files → move the ETC2 encoder to the app build (ADR 0020 keeps it product-side) → delete
   `wallhub-rust` (1080 lines + `scripts/build-rust.sh` + `jniLibs`) → revert the temporary flags.
   Checklist: [`old-backend-deletion-checklist.md`](old-backend-deletion-checklist.md).
4. **Deferred alignment / review debt**, none of it blocking the deletion but all recorded:
   CM `TryAnotherCM`/rate-limit failover at logon (the reference reconnects on it; we answer
   `AUTHENTICATION_FAILED`), a per-session `LoginID` (`obfuscated_private_ip`; the reference always sends
   one and documents that same-IP sessions need distinct ones), Valve `UseAsProxy` CDN records, HTTP
   candidates for records that do not mandate HTTPS, optional token refresh on 403, `ScStatus` granularity
   for the stream/manifest families, ADR 0028's vestigial `ContentStreamError::Resolution`,
   `ErrorCode::Closed` mapped to `Cancelled`, and the outstanding review findings (session lock held across
   CDN fetch; three divergent candidate-eligibility implementations; `valid_host` bypassable via
   `127.1`/`2130706433`/`0x7f000001`).
5. **Housekeeping**: `F:\AI-Studio\Wallhub-Release-2.0\build-worker\smb_pass.txt` still exists on the worker
   (rotate the Samba password and delete it when the campaign closes); the three `wallhub.useSdk*` flags are
   still on; `/tmp/device-logcat*.txt` captures are ephemeral evidence only.

## 8. Traps that already cost this campaign time

- **`adb shell pm clear com.wallhub.android` wipes the credential store.** It was run twice early on and is
  why the operator had to log in again. Only `adb install -r` (preserves data) or `adb uninstall`/install.
- **The app is not debuggable**: no `run-as`, app-internal files are unreadable from the shell, so any
  diagnostic that must be *read* has to reach logcat. `SteamContentSdkSessionBackend.record()` mirrors every
  stage line to `Log.i("WallHubSteamSession", …)` as of `61655ae`; builds before that show only the
  classification line.
- **The worker queue daemon hardcodes `app:assembleRelease`**, so a flag change goes through
  `gradle.properties` in the repo, not through the request JSON. The request helper refuses a dirty tree.
- **`app:assembleRelease` does not compile unit tests**, so a test-only mistake (e.g. a missing fake override)
  is invisible in a release build; review Kotlin test edits by hand or ask for a `check` run.
- **`scp` from the worker needs the `F:/…` path form** (`Test@host:F:/AI-Studio/...`), and the AAR is built in
  the worker's own `sdk-source`, not in the share.
- **One worker process only.** Two pollers produce concurrent cargo builds in one target dir
  (`LNK1104`, `failed to open object file`).
- **Do not leave `gradle.properties` flag-on forever**; the goal requires the revert before stopping.
- **Steam's own answers are the oracle**: a refused token gets `EResult 5`; a *closed* connection means the
  payload was never decrypted or the logon shape is wrong. Do not "fix" a classification before reading which
  one it is.

## 9. Environment facts a new session needs

- Reference implementations pinned and cloned for black-box comparison only: DepotDownloader
  `989f37b1fbc012798bf41bdf0e66a60adf785ae5` at `/tmp/depotdownloader`, SteamKit2 3.4.0
  `1c7bc9c41a529e8fbb1e6890f1e4dbcdc5200cb7` at `/tmp/steamkit2`. Never copy their code.
- Useful reference lines cited by this campaign: DepotDownloader `ContentDownloader.cs:317-326` (token logon
  with a stored token), `Steam3Session.cs:454,479,517` (`IsPersistentSession` / `RefreshToken`),
  `Steam3Session.cs:648-655` (`TryAnotherCM` reconnect), `ContentDownloader.cs:1242-1345` (chunk download and
  `fileStream.Seek(chunk.Offset)`), SteamKit2 `SteamUser.cs:250,275` (header SteamID and
  `should_remember_password`), `Samples/000_Authentication/Program.cs:88` ("If you set IsPersistentSession to
  true, this also must be set to true"), `VZstdUtil.cs` (VSZa footer: size at `[^11..]`, "zsv" at the end),
  `SteamLanguage.cs:2892-2904` (`EDepotFileFlag.Directory = 64`).
- Android side parity references: `SteamContentDownloader.kt:393,412,432,501` (directory entries filtered),
  `SteamContentSdkVideoFileSelection.kt:18` (SDK file list filtered the same way),
  `SteamWorkshopContentApi.kt:157` (`hcontent_file` is the item's content manifest id),
  `SteamCredentialStore.kt:75-93,119` (the store codec is Base64 fields joined by `\u001F`).
- The device's item details, readable without any credential:
  `curl -s -X POST https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/ -d itemcount=1 -d 'publishedfileids[0]=3799142774'`
  → `consumer_app_id=431960`, `hcontent_file=7896912151229391786`, `file_size=45942065`.
- Do not ask for or accept passwords, Guard codes, refresh tokens, CDN tokens, or signed URLs in chat. The
  operator's logon is the only password entry path, and it happens in the app.
