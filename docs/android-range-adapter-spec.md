# Android range-stream adapter: the exact remaining step

This note records everything the last Android adapter step needs, so it is a transcription rather than
a design. It exists because the working session that prepared it ran out of budget before writing the
code; nothing here is speculation.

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

Only `title`, `fileName`, `contentLength`, and `readAt` need implementations: every other member has a
default, so the app's buffer/cache state machine and Media3 gating keep working around an SDK-backed
source.

The SDK's `DepotRangeStream.readAt(position, destination, offset, length): Int` matches the read
signature parameter for parameter.

## The seam

`SteamWorkshopVideoStreamRepository.open(workshopId)` builds a session from a `WorkshopContentTarget`
and is a decorator, so the SDK arm is one more `WorkshopVideoStreamSession` implementation:

* new `SteamContentSdkVideoStreamSession(stream, title, fileName, contentLength)` forwarding `readAt`
  and `close()`;
* a decision point in the repository, behind a new opt-in flag (suggested
  `wallhub.useSdkRangeStream`, default false, surfaced as `BuildConfig.USE_SDK_RANGE_STREAM` the way the
  other two flags are);
* the SDK arm's inputs already exist on the target: `rawFileName` is the in-manifest `filePath`,
  `contentManifestId` is the `manifestId`, `appId` is the app, and the depot comes from
  `resolveWorkshop(publishedFileId)`.

## Reuse the download path's opener instead of adding DI

`data/downloads/SteamContentSdkEngineSession.kt` already provides what this step needs:

* `SteamContentSdkEngineSessionOpener` (an `@Inject` class) with `open(credential): SteamContentSdkSession`
  and its own `awaitAuthenticated`, so the engine, its route, and the session lifecycle are already solved;
* the session adapter that exposes `resolveWorkshop(itemId): SteamContentSdkResolvedItem`, `startDownload`,
  and the task controls.

So the smallest correct change is a single forwarded call on that adapter - something like
`openRangeStream(appId, depotId, filePath, manifestId): DepotRangeStream` delegating to
`SteamContentSdkEngine.openRangeStream` - and then the video-session delegate and the flag in the
repository. No new engine instance, no new `@Qualifier`, no new provider: the earlier DI note below is
superseded by this reuse and is kept only for the pattern it documents.

## The DI shape to copy (if a separate instance is ever needed)

`di/SteamSessionBackendModule.kt` is the worked example: a `@Qualifier`-annotated `@Provides` for a
**separate** `SteamContentSdkEngine` instance (so enabling two flags cannot have one consumer close the
other's session), the SDK-side object injected as `Lazy` so a flag that is off never constructs it or
loads the native library, and one router chosen from the `BuildConfig` flag. The video repository is
`@Binds`-bound in `RepositoryModule`, so its constructor gains the lazy SDK opener and nothing else
changes.

## Why the old path stays

Per ADR 0020 and `old-backend-deletion-checklist.md`, the direct-`fileUrl` fast path, the HTTP/range
transfer, and kSteam all stay in the tree until a parity reading is recorded for playback - a start, a
seek, a rebuffer, and a cancel - compared against the same ranges served by the SDK.

## Order of work

1. The delegate class and its unit tests (a fake `DepotRangeStream`: forwarding, close propagation).
2. The flag, the decision point, and the DI provider.
3. The batched LAN build, device install, and the playback parity reading.
4. Only then remove the old transfer and the kSteam imports it needs.
