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
3. The batched LAN build, device install, and the playback parity reading (a start, a seek, a rebuffer,
   and a cancel, compared against the same ranges served by the old path).
4. Only then remove the old transfer and the kSteam imports it needs.
