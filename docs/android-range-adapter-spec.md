# Android range-stream adapter

This note records the Step 5 of the Android migration: playback served by the SDK's depot range stream
(ADR 0028) instead of the direct-link fast path and the kSteam + `wallhub-rust` depot chunks. It started
as a transcription of the exact remaining step and is now the record of what was wired and what is
still owed.

## What the product's playback contract requires

`core/model/RepositoryContracts.kt`:

```kotlin
interface WorkshopVideoStreamSession : Closeable {
    val title: String
    val fileName: String
    val contentLength: Long
    val currentCdnHost: String?                       // default null
    val playbackBufferState: StateFlow<...>           // default EmptyWorkshopVideoBufferState
    val fullCacheState: StateFlow<...>                // default EmptyWorkshopVideoFullCacheState
    fun updatePlaybackDemand(speed, positionMs, bufferedMs, durationMs) = Unit
    suspend fun readAt(position: Long, destination: ByteArray,
                       destinationOffset: Int, length: Int): Int
    fun startFullCache() = Unit
    fun cancelFullCache() = Unit
}
```

Only `title`, `fileName`, `contentLength`, and `readAt` are implemented by the SDK arm: every other
member keeps its default, so the app's buffer and full-cache state machine is bypassed rather than fed
by a second source of truth while the SDK serves the ranges.

## The shape that was implemented

| Piece | Where |
| --- | --- |
| `SteamContentSdkRangeStream` - the app-side read contract (`readAt`, `Closeable`) | `data/downloads/SteamContentSdkWorkshopTransfer.kt` |
| `SteamContentSdkSession.openRangeStream(appId, depotId, filePath, manifestId)` | same file, implemented in `SteamContentSdkEngineSession.kt` |
| `openRangeStream(...)` on the engine wrapper, returning the SDK's `DepotRangeStream` | `data/steam/SteamContentSdkEngine.kt` |
| `SteamContentSdkVideoStreamSession` - `WorkshopVideoStreamSession` over the SDK stream, owning the stream **and** the session that authorized it | `data/downloads/SteamContentSdkVideoStreamSession.kt` |
| the decision point `selectWorkshopVideoStreamPath(BuildConfig.USE_SDK_RANGE_STREAM)` and the SDK arm in `open()` | `data/downloads/SteamWorkshopVideoStreamRepository.kt` |
| `wallhub.useSdkRangeStream` -> `BuildConfig.USE_SDK_RANGE_STREAM`, default false | `app/build.gradle.kts` |

The SDK arm sits **before** the direct-link fast path, and it never falls through: with the flag on, a
failure is a failure rather than a silent return to the old backend. Inputs are `resolveWorkshop`'s own
app, depot, and manifest, plus the item's in-manifest file name (`rawFileName`) and the product's own
`expectedSize` as the read ceiling. No Depot Key, CDN token, or URL crosses the adapter.

`readAt` clamps to `contentLength` and answers zero at or past the end, which is the same end-of-file
answer the contract's other implementations give.

## The gap the first device reading found

The first on-device open with the flag on reached the SDK arm and stopped on the adapter's own check:
`The Steam Content SDK range path needs the item's in-manifest file name; none was read`. The item was a
Wallpaper Engine video (public item id 3790379688) whose public details carry the tags and a real
`hcontent_file` manifest id but an **empty `filename`** and **no `file_url`**. So there is no host-side
source for the in-manifest path on this class of item at all: the old path never needed one, because it
downloaded the manifest through kSteam and picked the video file from the decoded list
(`SteamContentDownloader.openVideoStream`: the largest file whose extension is a video extension).

That makes the missing capability a **content-resolution** capability, not an adapter detail: naming a
file inside a decoded manifest is exactly what the SDK owns, and the depot key never leaves it (worth
noting because a manifest with encrypted file names cannot be resolved by the host at all). The chosen
shape, to be built as its own slice:

* `sc-content`: list the decoded manifest's files - `path` (relative, as the manifest states it), `size`,
  and `flags` - behind the same resolver and trust input the stream family already uses.
* `sc-content-ffi`: a list handle with the family's usual read contract - open, count, per-file field
  read, two-pass text copy for the path, release - plus the ABI layout, public-symbol, and capability
  tests every other family has.
* Kotlin and Node bindings in the same mechanical sync as the rest of the frame, and an AAR bump.
* The **product rule stays in the app**: the thin adapter asks for the list and picks the video file
  (largest video extension, the rule the old path had). The SDK names what is in the manifest; it does
  not decide what a video is.

Until that slice lands, the SDK range arm can only serve items whose details name the file, so the
playback parity reading and the deletion of the old path wait on it.

### The ABI surface to write (decided, not yet written)

Additive, so it is a minor bump (`SC_ABI_MINOR` 14 -> 15) and needs its ADR, like every family before it.

```c
typedef struct sc_manifest_files_request {   /* 32 bytes, same shape as sc_stream_request's identity part */
  uint32_t struct_size; uint32_t reserved;
  uint64_t app_id; uint64_t depot_id; uint64_t manifest_id;
} sc_manifest_files_request;

typedef struct sc_manifest_file_row {        /* one file, read by index */
  uint32_t struct_size; uint32_t reserved;
  uint32_t state;       /* 0 present, 1 absent - the same reading sc_workshop_field_value uses */
  uint32_t flags;       /* the manifest's own file flags (the Directory bit included) */
  uint64_t size;
  uint32_t chunk_count; uint32_t reserved2;
} sc_manifest_file_row;

SC_API sc_status sc_manifest_files_open(sc_engine_handle, const sc_manifest_files_request*, uint64_t* out);
SC_API sc_status sc_manifest_files_count(uint64_t list, uint32_t* out_count);
SC_API sc_status sc_manifest_file_read(uint64_t list, uint32_t index, sc_manifest_file_row* out);
SC_API sc_status sc_manifest_file_path_copy(uint64_t list, uint32_t index, uint8_t* buffer, size_t capacity, size_t* out_length);
SC_API sc_status sc_manifest_files_release(uint64_t list);
```

* Capability: gated on the same `stream_plane` the range family uses, and documented as part of
  `SC_CAPABILITY_RANGE_STREAM` rather than given a bit of its own, because it is available exactly when
  that plane is.
* Reads follow the frame: a caller-owned buffer, two-pass sizing with `BUFFER_TOO_SMALL` carrying the
  required length, no host callbacks, and the list handle owned by whichever handle opened it.
* `sc-content` does the work with the resolver's own manifest (`ContentTarget::manifest().files`), so the
  depot key and any encrypted file names are decoded inside the SDK and never reach the host.

## Known limits, deliberately not solved here

- **One engine, one session.** The range arm reuses `SteamContentSdkEngineSessionOpener`, so an SDK
  download and SDK playback share one engine and `open` replaces the session. The product already
  serializes those: the legacy download path waits on `PlaybackDownloadCoordinator`, and SDK downloads
  serialize on their own mutex. Enabling `useSdkDepotCore` **and** `useSdkRangeStream` together with a
  concurrent download and playback is the case a separate qualified engine instance exists for; see the
  DI note in `di/SteamSessionBackendModule.kt` for the pattern.
- **Cancel semantics.** The Kotlin `DepotRangeStream` guards `readAt` and `cancel` with one lock, so a
  `cancel()` cannot interrupt a read that is already parked in the native fetch; Media3 closes the data
  source on its own loader thread, so the cancel reading is "the stream is released after the in-flight
  read returns" rather than "the in-flight fetch is aborted".
- **Buffer state.** `playbackBufferState` and `fullCacheState` keep their empty defaults, so the app's
  secondary-progress and full-cache UI show nothing on the SDK path. Feeding them from the SDK's cache
  is a later, separate step.

## Order of work

1. ~~The delegate class and its unit tests (a fake `SteamContentSdkRangeStream`: forwarding, clamping, close propagation).~~ Done.
2. ~~The flag, the decision point, and the adapter forwarding.~~ Done.
3. ~~The batched LAN build, device install, and the first open with the flag on.~~ Done: the default and
   the flag build both compile, install, and cold-start, and the flag build reaches the SDK arm on the
   device (`depot engine selected=steam-content-sdk`).
4. The manifest file-list slice in the gap section above: `sc-content` listing, the FFI handle family,
   the bindings, the AAR bump, and the app's own video-file pick over that list.
5. The playback parity reading (a start, a seek, a rebuffer, and a cancel, compared against the same
   ranges served by the old path) on a build carrying step 4.
6. Only then remove the old transfer and the kSteam imports it needs.

## Taking the playback reading

The two sides are two APKs of the same item on the same device: the default build (every flag off) is
side A, and a build with `wallhub.useSdkDepotCore=true` and `wallhub.useSdkRangeStream=true` in
`gradle.properties` is side B - the flag values are read at build time, so the switch is the APK, not a
setting. Each side is installed with `adb install -r`, and the reading is taken on the same item.

```sh
export ANDROID_SERIAL=<device>:<port>
adb install -r <side>.apk
adb shell am force-stop com.wallhub.android
adb logcat -c
adb shell am start -n com.wallhub.android/.MainActivity
# play the item: start, seek, let it rebuffer, and leave the player
adb logcat -d | grep -E "SteamVideoStream|WallHubSdkTransfer|WallHubSdkDepot"
```

* Side B names itself: `SteamVideoStream: playback served by=steam-content-sdk app=... depot=...`, and a
  download served by the SDK adds `WallHubSdkTransfer: download served by=steam-content-sdk ...`.
* Side A names the engine choice at startup (`WallHubSdkDepot: depot engine selected=wallhub-rust`) and,
  for a download, the old path's own progress lines.
* What must match across the two sides is the user-visible result: the same item plays, a seek to the
  same position resumes, a rebuffer recovers, and leaving the player releases the stream. What must not
  appear on side B is a `FATAL`, an `ANR`, or a Media3 `Steam video chunk read failed`.

