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

`bindings/node` currently binds the runtime lifecycle, task cancel/release, and the preview stream. The
goal requires it to stay mechanically in sync, which now means adding, in step with each family:

1. the engine settings the C ABI already has (trust roots, session mode, candidates, proxy, CM proxy
   and its authorization, storage root) - `napi` already knows how to marshal byte arrays;
2. the session family calls, so the Node side can log on and restore;
3. the download family (start, status, poll, pause, resume, destination) and the range stream;
4. the Workshop negotiation, mutations, and then the reads.

Each addition is mechanical because the C ABI is already versioned by `struct_size` and the Kotlin
binding is the worked example for how a host-facing family is surfaced.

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
