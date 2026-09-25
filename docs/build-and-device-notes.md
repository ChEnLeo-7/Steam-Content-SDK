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

Two reads must name the App they are about (ABI minor 22): `sc_workshop_details_in_app` for one item's
details, and the personal request's `app_id`. An unscoped read still answers, so a missing App does not look
like a failure - the service simply omits each row's own tags and file type, which surfaces as an untyped
Library row and a missing video play action (`progress.md` §CD5b-§CD5d).

## Installing without opening the app

`adb -s <serial> install -r <apk>` then, to cold-start and check the native load:

    adb -s <serial> logcat -c
    adb -s <serial> shell monkey -p com.wallhub.android -c android.intent.category.LAUNCHER 1
    adb -s <serial> shell pidof com.wallhub.android
    adb -s <serial> logcat -d | grep -iE 'WallHubSdkDepot|sc_content_jni|FATAL EXCEPTION|ANR in'

## App-level readings (2026-09-23)

Three signed release APKs were built on the LAN worker and installed in turn; all three cold-start with
`libsc_content_jni.so` loaded and no FATAL or ANR. The revision is the Android HEAD the worker built.

| Revision | Flags | What it proved |
| --- | --- | --- |
| `d08007b` | all off | `depot engine selected=wallhub-rust`, `WallHubSteamSession: session backend selected=ksteam` - the new Range code compiles and the default path is unchanged |
| `4ce6ed1` | `useSdkDepotCore`, `useSdkRangeStream` | `depot engine selected=steam-content-sdk`: the `gradle.properties` switch reaches Gradle, which a property in the worker's task string did not |
| `46b585a` | same, plus the serving-path log lines | the same startup line, and the SDK arms are reachable from the product UI |

The first product-level attempt with the flags on reached both SDK arms and stopped inside them, which is
where the two findings below come from. Neither is an adapter bug: both are inputs the SDK needs and the
platform does not hand it yet.

**1. The engine has no CM candidate, so session creation times out on this network.** A video download
through the product with the flags on failed with

    WallHubDownload: ... IllegalStateException: network_timeout: CM discovery did not return a usable endpoint set
      at io.steamcontent.sdk.NativeBindings.engineCreateWithSettings(Native Method)

This is the same device condition the isolated AAR harness records as `SC_ANDROID_CM_TCP_SKIPPED
reason=no-candidate` and `SC_ANDROID_SESSION_FAILED stage=create`. `SteamContentSdkRouteFactory` hands the
SDK a `cmProxy` (the app's loopback bridge) and no `cmCandidates`, and the SDK still has to discover a CM
endpoint to name in the proxy's CONNECT. The platform does know CM endpoints - its own kSteam transport
picks accelerated routes - so the fix is to pass that candidate set into
`SteamContentSdkEngine.Route.cmCandidates`, not to widen any timeout.

Addressed in the Android repository: `SteamCmEndpointSource` reads the CM directory cache-first (the
directory the kSteam transport already caches), fetches it over the same bridged client when the cache is
cold, keeps only hosts and ports `SteamDomainPolicy` can accelerate, and puts WebSocket-port endpoints
first; `throughPlatformBridge` now suspends and passes them as `cmCandidates`. Nothing about the timeout
was loosened, and a directory that yields nothing leaves the engine to its own discovery.

**2. The range arm has no in-manifest file path for manifest-only video items.** Playing one with the
flags on stopped on the adapter's own check (`... needs the item's in-manifest file name`). That item's
public details carry a manifest id but an empty `filename` and no `file_url`, so no host-side source for
the path exists; the old path decoded the manifest through kSteam and picked the video file from the file
list. `docs/android-range-adapter-spec.md` records the capability this needs.

Addressed by ABI 15 and AAR 0.1.17: `sc_manifest_files_open` and its four companions list the decoded
manifest, and the app's own `selectStreamableVideoFile` applies the old backend's rule (largest file that
is neither a directory nor a symlink with a video extension). The release that carries it (`4a8f6e6`)
builds, installs, and cold-starts on the device with the default flags.

**3. The bridge has no warm accelerated route for the CM endpoint the platform hands over.** With flags on
(`10d257d`) the engine is created and the new endpoint source works exactly as designed -

    WallHubSdkRoute: cm candidates=4 source=cache

- and then the engine's CM connection through the platform bridge fails:

    WallHubSteamAccess: Loopback TLS bridge failed
    java.io.IOException: No accelerated route for cmp2-hkg1.steamserver.net
    (then) The Steam Content SDK could not restore the stored account: protocol adapter failed

This is not app-specific: the isolated AAR device harness with the same candidate reports
`SC_ANDROID_SESSION_FAILED stage=logon ordinal=3 diagnostic=protocol adapter failed` and
`SC_ANDROID_CM_TCP_RESULT index=0 port=443 ok=false reason=SecurityException`.

`SteamAccessManager.acceleratedRoute` throws when a route is cold and only *starts* the refresh, so a
client that does not retry sees a failure; kSteam retries and therefore works. Warming it from the platform
turned out not to be a small change either: `requestRouteRefresh` refuses any host
`SteamDomainPolicy.accelerates` does not cover (`cm candidates=4 warmed=0`), so a CM route is never
discovered at all and the bridge has nothing to tunnel.

Resolved the other way: the SDK route now reaches the channel **directly**, with the endpoint set the
platform read from Steam's directory through the bridged client - which is how the platform's own
signed-in transport reaches it (`shouldAccelerate` covers the Web API and community hosts only, so
kSteam's CM connection is direct). `SteamContentSdkRouteFactory.throughPlatformBridge` became
`platformRoute`, and the bridge and private CA are no longer route inputs. On the device the transport
then works and the failure moves one layer up:

    The Steam Content SDK could not restore the stored account:
    authentication failed during AccessTokenLogon cause=RemoteClosed (result=None)

**4. The SDK's account logon sends no device identity, and the host-facing ABI cannot supply one.** The
token restore reaches Steam and is refused by the protocol:

    authentication failed during AccessTokenLogon cause=RemoteClosed (result=None)

Three pieces of this repository say what a working logon carries on the same device. ADR 0010 makes the
host the owner of device identity and says "the core receives explicit providers". The core has the
provider: `SeedDeviceIdentity::machine_id()` derives the bounded `machine_id` MessageObject Steam expects.
The FFI never lets a host set it - `engine_options_with_session` hard-codes `machine_id: None` - so the
password path's `device_details` and every token logon go out without one. The platform's own working
client does the opposite: `KSteamSessionRepository.sendAnonymousLogon` fills
`configuration.machineId` with 64 random bytes when it is empty and sends it, and kSteam's account logon
uses the same configuration.

The SDK's logon body also omits `machine_name` and `qos_level`, both of which the working client sends. The
shape of the fix is therefore an additive ABI change (minor 16): an appended device seed in the engine
settings, derived through `SeedDeviceIdentity` into `AccountSessionConfig.machine_id`, with the platform
persisting one stable seed per install - a machine id that changed per logon would look like a new device
to Steam Guard.

That change landed (ADR 0031, AAR 0.1.18) and the device was read again. **The identity is not enough**: the
same restore still answers `AccessTokenLogon cause=RemoteClosed`, so a missing `machine_id` is not what the
peer objects to, or not the only thing. What remains un-excluded is the rest of the logon body
(`machine_name`, `qos_level`, `client_instance_id`, the `steam_id` header, `should_remember_password`) and
the token itself - kSteam reads its *live* account's refresh token, so the value is current for its own
client, and a token the platform's client may have already rotated or bound to its own client identity would
be refused exactly this way, with no `EResult`. The next reading that can separate those is a harness account
logon (operator-entered credentials, `session-abi-account --account <name>`), which fails or succeeds
independently of the app.

**5. The SDK arms borrow a refresh token the kSteam session is already using.** With `wallhub.useSdkSession`
off (the state of the parity build), `SteamContentCredentialProvider` is `KSteamSessionRepository`, so the
download and range arms restore with kSteam's stored refresh token while kSteam itself holds a live session
on the same token. Steam rotates a refresh token when it is used, so the second consumer is refused; the
SDK's own retained token (`SteamContentSdkSessionBackend.persistRetainedToken`) is only written when the SDK
*is* the session backend. This is the session family's own completion condition showing up as a concrete
failure: either the SDK becomes the session owner and the content credential comes from its store, or the
platform re-issues a token for the SDK path from the live session. Until one of those lands, the SDK arms
can reach Steam but cannot authenticate, and the parity readings still wait on it.

## Running the live harness on the Windows worker (2026-09-24)

The LXC has no sshd and the harness reads its secrets from an echo-disabled TTY prompt, so an
operator-entered account logon runs on the Windows box, where `steam` is running and
`cm0.steampowered.com:27017`, `cm0.steampowered.com:443`, and `api.steampowered.com:443` are all
reachable. Three things had to be fixed before it would start, all of them the same class - a
standalone harness crate that no check compiles:

- `abi_settings` built `ScEngineSettings` as a full literal and never set the two fields ABI 16
  appended (`device_seed`, `device_seed_length`): the crate no longer compiled. It now passes a fixed
  seed, which is what ADR 0031 asks a host to persist.
- The harness printed only a bare `InvalidArgument` when engine creation failed. It now reads and
  prints the library's own redacted last-error message, which is what turned the failure into a
  diagnosis (and that reader had to accept the sizing pass's `InvalidArgument`, not `BufferTooSmall`).
- Its trust bundle could not be the Windows root store: `sc-cdn::pem` bounds a bundle at
  `MAX_CERTIFICATES = 512` and `MAX_BUNDLE_BYTES = 4 MiB`, and this machine's store holds **522**
  roots. The harness prints `session bootstrap trust roots are not a usable PEM bundle` for that,
  which does not say "too many" - the PEM error has a `TooManyCertificates` variant that
  `session_bootstrap` folds into `InvalidTrustRoots`, so the diagnostic could be sharper.
  A 121-certificate Mozilla bundle is accepted and is what the logon run uses.

With a bundle that fits, engine creation succeeds and the account engine advertises what it should:

    SC_SESSION_ABI_ENGINE session_capability=true engine_state=0 available=0x1fb known=0x1ff

`available=0x1fb` has bit 3 set, which is the account-login capability the harness checks before it
prompts. The Android platform store is far below the certificate bound, so the bound is a harness
input problem here, not a product one.

### The account logon reading (2026-09-24)

With a trust bundle that fits and the harness's Windows gaps fixed, the operator entered the password at
the echo-disabled prompt and the SDK answered for itself:

    SC_SESSION_ABI_ENGINE session_capability=true engine_state=0 available=0x1fb known=0x1ff
    Steam password:
    SC_SESSION_ABI_ACCOUNT_OK state=authenticated account_present=true

What that settles, and what it moves:

- The SDK's own account logon works end to end: engine creation, CM discovery, session bootstrap, the
  password auth session, and the access-token logon that follows it. This is the first account logon
  reading in this repository; before it, only the anonymous path had been measured.
- It needed no Guard challenge for this account on this machine, so the interactive challenge path is
  still unexercised - that stays the manual-Guard question rather than a proven need.
- It also rules out an SDK-side logon-field gap as the cause of the Android app's
  `AccessTokenLogon cause=RemoteClosed`: the same engine and the same protocol authenticate fine with a
  password. What differs in the app is the **credential**: the download and range arms restore with
  kSteam's live refresh token, and that token is what the peer refuses. The fix follows from the
  evidence rather than from a guess - let the SDK own the session (its logon retains its own token, which
  `SteamContentSdkSessionBackend.persistRetainedToken` already persists) and read the content credential
  from that store instead of from kSteam.

### What the Windows worker verifies today, and the one gap (2026-09-24)

The split is now explicit, so a check that cannot run is a recorded gap rather than a pass:

| Check | Windows worker |
| --- | --- |
| `cargo test --workspace --all-features --offline --locked --no-fail-fast` | **green** (exit 0, no failures) after the journal-truncation fix |
| `cargo fmt` / clippy via `scripts/check.sh` | green |
| AAR rebuild + publication into the Android repository | green (`0.1.18`, sha256 identical on both sides) |
| Live harness modes (`session-abi-account`, `session-abi-restore`) | green once a trust bundle that fits is supplied |
| C ABI conformance | **green** through `test-sources/native/abi/check-abi-msvc.ps1` (layout asserts, runtime walk, export table vs allowlist, no mangling); `scripts/check-c.sh` itself still needs `cc`, `nm`, `readelf` |

`check-c.sh` is 21 lines and delegates to `scripts/check-abi.sh`, which is 70 lines and needs `cc`, `nm`, and
`readelf`. Rather than install a second toolchain, the worker runs the same checks through the toolchain it
already has: `test-sources/native/abi/check-abi-msvc.ps1` enters the Visual Studio environment with
`vcvars64.bat`, compiles and runs `abi_layout.c` and `abi_runtime.c` with `cl /std:c11 /W4 /WX`, runs the
runtime walk against `sc_content_ffi.dll`, and compares `dumpbin /exports` against the same
`public-symbols.txt` allowlist - 68 symbols on the current ABI. It also rejects mangled exports.

One arm stays POSIX-only and says so instead of pretending: the static-archive comparison reads global
`sc_*` definitions through `nm`, and a COFF archive next to Rust's Windows system libraries has no
equivalent in that form (`SC_WIN_ABI_STATIC=SKIPPED`). The dynamic export table, which is what a C host
actually links against, is checked in full.

## The SDK-only AAR loop and the device reading channel (2026-09-25)

The Android campaign settled into a loop that does not touch the app's Kotlin unless the app must change:
rebuild the AAR on the worker, copy it back, bump the pin, rebuild the APK, install with `adb install -r`,
and read logcat. The exact commands, and the log lines each step must produce, are in
[`AGENT_HANDOVER.md`](AGENT_HANDOVER.md) §6; what follows is what this loop taught about the *reading* side.

- **The app's own files are unreadable from this LXC.** The application is not debuggable, so `run-as` is
  unavailable and the internal storage that holds the SDK's staging, journal, and published tree cannot be
  listed. Anything that has to be *read* must reach logcat, which is why
  `SteamContentSdkSessionBackend.record()` mirrors every session stage to `Log.i` and why the SDK's
  `lastError()` text is carried into the classification line (`8d23de4`, `61655ae`). A build from before
  those commits shows only `attempt failure class=<n> stage=restore`.
- **`adb shell pm clear` is destructive here.** It wipes the encrypted credential store, so the operator must
  sign in again; it was run twice early in this campaign and caused most of the confusion about login reuse.
  Use `adb install -r`, which preserves data.
- **A device reading can be driven without the operator** once a session is stored: force-stop, relaunch with
  `monkey`, and tap the first card's download button. On this device (1080×2160) the button sits at
  `adb shell input tap 315 1015`; the SDK's own download diagnostics are in the `WallHubDownload` tag.
- **Confirm the pin reached the device** by hashing `lib/arm64-v8a/libsc_content_ffi.so` out of the APK and
  out of the AAR before trusting any reading.
- **A stall is not a failure.** The download worker logs `Worker result SUCCESS` to WorkManager's tag, so the
  end of a run is read there (`WM-WorkerWrapper`) or in the app's own *completed* list, not from the absence
  of new `WallHubDownload` lines.
- **The live harness gained `session-abi-restore-token`** so the restore half can be probed from this LXC with
  a token file (`--account`, `--token`, optional `--transport steam3|wss`) and no password prompt. A synthetic
  JWT of any length answers `cause=RemoteResult (result=Some(5))`; a closed connection instead points at the
  payload or the logon shape rather than at the credential.
