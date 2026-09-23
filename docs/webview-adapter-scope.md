# The Webview product's backend and what the adapter replaces

The goal names two products. The Android one is being migrated family by family; this note fixes the
second one's starting point, taken from its own repository rather than from the SDK's API, so the
Webview adapter can be scoped the same way the Workshop family was.

## What it runs today

- **A bundled .NET backend.** `SteamKit/DepotDownloader/` contains `DepotDownloader.dll`, `SteamKit2.dll`,
  and their native helpers. The Node server spawns it as a child process and talks to it over stdio
  (`src/infrastructure/process/runProcess.js` and `src/bootstrap/services/steamKit*.js`).
- **Node domains on top of that process**: `src/domains/steamkit` (logon/session), `src/domains/steam`,
  `src/domains/workshop` (browse, detail, downloads), `src/domains/downloads`, `src/domains/video`
  (playback), `src/domains/mpkg`, plus `src/domains/steamAccess`/`steamProxy` for routing and
  `src/domains/runtime`, `serverStatus`, `settings`, `updates` for the app itself.

So the old content backend is exactly the pair the goal names: **SteamKit2** (session, Workshop,
product info, depot keys, CDN authorization) and **DepotDownloader** (manifest, chunks, publication),
behind a process boundary that the Node layer already treats as an interface.

## What the adapter replaces

The process boundary is the seam, and it is a favourable one: replacing a child process behind an
existing interface changes no product semantics, which is what ADR 0020 asks of adapter work.

| Old backend surface | SDK family that replaces it |
| --- | --- |
| logon, session lifetime, guard challenges | session family (ADR 0025), including restore from the stored refresh token |
| Workshop browse, detail, author, personal, comments | Workshop family (ADR 0029 and its operations) |
| subscribe and favourite | the two Workshop mutations |
| app/depot resolution, depot keys, CDN authorization | content resolution (ADR 0026) |
| manifest download, chunk pipeline, publication | download control (ADR 0026), including pause/resume and the host destination |
| playback reads of one file | range streaming (ADR 0028) |
| route selection for a blocked network | the host-supplied CM proxy (ADR 0027); the Node side supplies its own route the way it already does for the process it spawns |

## What the Node binding needs

`bindings/node` began with the runtime lifecycle, task cancel/release, and the preview stream. The goal
requires it to stay mechanically in sync, which now means adding, in step with each family:

1. the engine settings the C ABI already has (trust roots, session mode, candidates, proxy, CM proxy
   and its authorization, storage root) - `napi` already knows how to marshal byte arrays;
2. the session family calls, so the Node side can log on and restore;
3. the download family (start, status, poll, pause, resume, destination) and the range stream;
4. the Workshop negotiation, mutations, and then the reads.

Each addition is mechanical because the C ABI is already versioned by `struct_size` and the Kotlin
binding is the worked example for how a host-facing family is surfaced.

## Status

Steps 1 and 2 landed together, because a session needs the settings that create its engine.
`SteamContentEngine.createWithSettings` marshals the settings object; `SteamContentEngine.openSession`
opens a session handle; and the `Session` class exposes the session family one call at a time. The
binding copies every byte span for the duration of its native call and drops it afterwards, so the CM
proxy authorization and a logon password are never retained, logged, or echoed.

Step 3 landed next. `SteamContentEngine.startDownload` marshals the download request, including the
appended optional destination, and `DownloadTask` exposes status, events, last error, cancel, pause,
resume, and release. `SteamContentEngine.openRangeStream` marshals the range-stream request and
`RangeStream` reads through the same native call the preview stream already used, because the C ABI
keeps both stream bodies behind one handle family. Both families are gated by the engine's capability
mask and report `UNSUPPORTED` when an engine has no data plane, so a Node host meets the same negotiation
boundary a Kotlin host does. The destination and the file path are host inputs that reach the ABI as
bytes and are validated there - a safe relative destination, a manifest file name - so the binding does
not re-implement either path rule, and a task's diagnostics are redacted like every other diagnostic on
the frame.

Step 4 landed last and closes the gap step 3 named. `SteamContentEngine.info()` surfaces
`sc_engine_get_info`, so a host reads the ABI version, lifecycle state, feature mask, and capability
mask and gates on `CAPABILITIES.WORKSHOP`, `SESSION`, `DOWNLOAD_CONTROL`, or `RANGE_STREAM` before its
first call instead of inferring an absent provider from `UNSUPPORTED`. `workshopCapabilities()` surfaces
the ADR 0029 negotiation frame with a `supports` helper that intersects the provider's mask with the
ABI's, `setSubscribed` and `setFavorited` answer with the confirmed state and its source, and the read
surface is the item result (`field`, `text`, `close`) and the page (`size`, `state`, `field`, `text`,
`close`). A comment page and a summary page answer different field vocabularies, so the page routes each
read to the call that resolved it. An account id in a mutation or a personal-items request is an
identifier the host already knows, never a credential, and the binding only forwards it.

Two deliberate differences from the Kotlin binding are worth naming. The native session entry point
reports `SC_STATUS_UNSUPPORTED` rather than substituting a null handle, so a host sees the same status
the C ABI produces, and the Workshop negotiation call follows that rule rather than Kotlin's null; and
the native settings entry point requires a resolved positive event capacity instead of re-deriving the
library's default, which the JS surface supplies before the call.

## What parity means here

Same item list for the same query, same item fields for the same ids, the same file tree with the same
SHA-256 for the same depot, and playback that starts and seeks on the same ranges - compared against
the current process-backed backend on the same machine. The comparison is per domain, not one large
cutover: `workshop`, then `downloads`, then `video`.

## Order of work

After the Android consumption of each family, because the goal makes Android the first consumer and the
Webview adapter the follower. The first Webview step is therefore the session family plus the engine
settings, since every other domain depends on a session and the process boundary makes it a contained
change.
