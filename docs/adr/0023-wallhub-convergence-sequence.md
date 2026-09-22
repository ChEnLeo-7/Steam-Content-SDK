# ADR 0023: WallHub Convergence Sequence And The Host-Facing ABI Frame

Status: accepted

## Context

The operator set the final objective on 2026-09-22: the Rust core must **completely replace** both WallHub
products' existing Steam/content backends so that Android and Webview share one backend with only thin
platform adapters, after which the old implementations are deleted rather than kept as permanent dual paths.
Windows runtime evidence is explicitly not urgent. The operator delegated the remaining sequencing and schema
decisions to this agent and asked for the strategy that reaches that objective fastest.

The starting position, measured rather than assumed:

- The Rust core already performs the whole protocol chain, proven live on Linux x64: account logon with a Guard
  challenge, PICS product info, Depot Key, Manifest Request Code, CDN authorization, Manifest fetch and decode,
  64-chunk decode with a matched checksum count of 64, Range streaming with cache, process resume, and Workshop
  details/search. Workshop comments, author, personal, favorite, persona and playtime are decided but not yet
  implemented.
- The host-facing C ABI exposes only runtime lifecycle, a placeholder task handle, a preview stream, and (since
  ADR 0022) three chunk primitives. There is no session, resolution, download, Range, or Workshop entry point,
  so no host can use the core's real capabilities.
- The old backend that must be replaced is large: about 17.4 kLOC of Kotlin across 52 files in the Android
  repository (`data/steam` 3.5k, `data/downloads` 10.2k, `data/workshop` 1.4k, `data/steamaccess` 2.3k), the
  1080-line `wallhub-rust` crate, the patched kSteam build flow, and Webview's SteamKit2/DepotDownloader child
  processes with their patches and stderr parsing.
- Two shipped Android surfaces have no other source than kSteam: author display names
  (`Player.GetPlayerLinkDetails`, `KSteamSessionRepository.kt:1186`) and per-App playtime
  (`Player.GetOwnedGames`, `KSteamSessionRepository.kt:1886`). Both are user-visible (author labels on cards,
  playtime on the profile), so leaving them out would block deletion.

## Decision

### 1. One ABI frame first, then capability families

The host-facing ABI is framed once - handle kinds and lifetimes, the event envelope, cancellation, buffer
ownership, error and redaction contract, capability reporting, and minor-version negotiation - before the
capability families are landed. ADR 0008 makes a removed or reshaped symbol a major release, so designing the
frame per capability would either stall the core or force breaking changes.

Capability families land in dependency order, each as its own additive minor release with its own conformance
tests and ADR when it changes an ownership or secrecy rule:

1. **session** - logon by password intent, Guard/device-confirmation/QR challenge exchange, refresh restore,
   logout, reconnect, and typed session state. This is the prerequisite for every authenticated capability and
   the most delicate, because interactive challenges and credential handling must never cross the log,
   argument, or fixture boundary.
2. **resolution and manifest** - `WorkshopId -> ContentAccessGrant` (PICS, Depot Key, Manifest Request Code,
   Content Directory, CDN authorization with expiry) and Manifest fetch, decode, and verification, so hosts
   never assemble access material themselves.
3. **download control** - task start/pause/resume/cancel, progress and typed errors, checkpoint and recovery,
   and multi-file publication over the durable store. This is the family that lets the 10.2 kLOC Android
   transfer layer and Webview's DepotDownloader path be deleted.
4. **Range streaming** - open/read_at/seek/cancel over the shared chunk cache with prefetch and eviction, so
   Media3 and Node HTTP Range adapters stay thin.
5. **Workshop** - details, search, collections, comments, author, personal, subscribe, favorite, and the friend
   filters, plus persona names and playtime in the same family.

Diagnostics, capability states, and redaction are cross-cutting and belong to the frame, not to a family.

### 2. Android is the first consumer of every family

Each family is consumed by Android first: it has a real product, a real device, and an existing interface to
compare against (`DepotDownloader`, `SteamSessionRepository`, `SteamWorkshopVideoStreamRepository`,
`WorkshopRepository`, `AccountWorkshopRepository`). A family is not considered landed until it runs on the
device with A/B evidence against the old backend for the same input.

Webview's **product adapter** (the `SteamContentCore` Node layer behind `/api/*`, the queue and Range DTO
mapping) is written after a family set has stabilized on Android. Webview's Node binding surface stays
mechanically in lockstep with the C ABI, because a passthrough binding is cheap; duplicating churn into a second
product adapter before the ABI settles is not.

### 3. Workshop scope is defined by what the old backend serves today

Deletion is the test: anything the Android UI can reach through kSteam must be served by the core, or kSteam
cannot be removed. That includes the Comments tab, author and personal collections, subscription and favorite
toggles, the friend filters, author display names, and playtime. This supersedes the earlier deferral of the
player surface, and is why `steam/steammessages_player.steamclient.proto` is now locked
(`ec0674856820ffbd5929062dfc1f60c61e03714147262b5ee6d18cb23df2a96c`, importing nothing new). The signed-in
user's own uploaded files remain out of scope because no Android surface requests them; adding them later is the
same `GetUserFiles` selector.

### 4. Deletion happens per family, behind parity evidence

Each family keeps the old implementation as the rollback until A/B comparison covers output trees and hashes,
state/event sequences, errors, cancellation, recovery, Range behaviour, latency, and memory for that family.
Then the old path is deleted rather than maintained. The final state - no kSteam, no patched-kSteam build flow,
no `wallhub-rust`, no Webview SteamKit2/DepotDownloader processes - is the objective's completion criterion.

### 5. Windows is deferred, not dropped

No Windows runtime evidence gates the unification objective. The Windows claim stays open per ADR 0011 and must
be closed before any published Windows support statement, but it is not on the convergence critical path.

## Consequences

- ADR 0022's chunk primitives remain the first landed slice and the proof that the AAR path works end to end
  (887 real chunks decoded by `sc_depot` inside the WallHub application). They are a content primitive, not a
  protocol family, and they do not need to move when the frame lands.
- `docs/IMPLEMENTATION_TODO.md` Phase 4's profile/playtime items are in scope again for deletion reasons, while
  the surface stays deprioritized behind the download families.
- The ABI frame is the single highest-leverage design artifact of this objective; it is written before the
  session family so that capabilities 2-5 do not reshape it.
- Two platforms sharing one backend means one cache/checkpoint format and one recovery model, so host-specific
  storage adapters must be hooks (SAF/Room/WorkManager stay product-side) rather than parallel implementations.

## Evidence Required

1. Each family: C ABI conformance (`check-abi.sh`), binding conformance, and device conformance through the
   Android harness.
2. Each family on Android: a real-content or real-account reading against the old backend, then the default
   switch, then the old path's removal.
3. Final: both WallHub products build against one SDK revision, neither owns a second Steam/content backend, and
   the deleted implementations appear only in history.
