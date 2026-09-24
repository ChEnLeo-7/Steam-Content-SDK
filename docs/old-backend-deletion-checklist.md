# Old-backend deletion checklist

The goal ends with the old Steam/content backends deleted, and ADR 0020 makes parity evidence the
condition. This note turns that into a file-level checklist per product, derived from the repositories
as they stand, so the deletion is a checklist rather than a hunt. Nothing here is deleted yet: every
row still needs its parity reading.

## Android: kSteam and the local Rust depot core

| Row | What it is | Parity needed before deletion |
| --- | --- | --- |
| `app/src/main/kotlin/.../data/steam/KSteamSessionRepository.kt` | the session owner (logon, restore, content transport leases) | a session opened and restored through the SDK on the device |
| `.../data/steam/SteamCredentialStore.kt`, `.../data/steam/KsteamEncryptedPersistenceDriver.kt` | credential persistence in kSteam's shape | the SDK's `restore` path reading the same stored refresh token |
| `.../data/downloads/KSteamContentAccess.kt`, `.../data/downloads/SteamContentTransfer.kt` | content access and chunk transfer through kSteam | one item resolved and downloaded entirely by the SDK, tree and hashes equal |
| `.../data/downloads/SteamWorkshopVideoStreamRepository.kt` (direct-link fast path and depot chunks), `.../data/downloads/SteamRemoteVideoStream.kt` | playback ranges served without the SDK | playback parity on one item - a start, a seek, a rebuffer, and a cancel through `selectWorkshopVideoStreamPath(useSdkRangeStream = true)` against the same ranges on the old path (SDK arm already wired, flag `wallhub.useSdkRangeStream` default off) |
| `wallhub-rust/` (1080 lines of Rust behind `WallHubRust.kt` and `scripts/build-rust.sh`) | the product-local depot core copied into `app/src/main/jniLibs` | the SDK's chunk decode/verify plus the download plane covering the same items |
| `.../data/downloads/RustDepotDownloader.kt` (80 lines) | the adapter over that local core | the same contract served by `SteamContentSdkDepotDownloader` (79 lines, already present) |
| the kSteam Maven artifacts and the `wallhub-rust` build step in `scripts/build-rust.sh` | build-time dependencies | nothing left importing either |

Five Kotlin files import kSteam today, all named above.

## Android: SDK capability gaps that block those rows

The rows above are not only an adapter problem. Read against the SDK as it stands (ABI minor 16, AAR
preview 0.1.20), five product-visible capabilities have no SDK entry point, so their Android callers
cannot move off kSteam or `wallhub-rust` yet.

| Product capability | Android caller | SDK state | Smallest addition |
| --- | --- | --- | --- |
| Workshop comment list | `KSteamSessionRepository.getAuthenticatedComments`, used at `CommunityWorkshopRepository.kt:184` | the AAR's `workshopComments` and the FFI's `sc_workshop_comments` exist, but the real provider returns `unsupported()` (`../crates/sc-content/src/workshop_session.rs:479`) | `Community.GetCommentThread#1` behind the existing `PublishedFileSource` seam, so the exported FFI starts working - no ABI change. It is not `PublishedFile.GetComments`: that method does not exist in the locked schema, and the old backend calls the community thread, which is also what carries the total count |
| Posting a comment | `WorkshopDetailViewModel.kt:356` | no comment write in the FFI's 67 exports | `Community.PostCommentToThread#1` plus one FFI function - ABI minor |
| Author persona name and per-app playtime | `LibraryScreen.kt:585`, `ProfileScreen.kt:59` (`getAppPlaytime`) | no `Player.*` method exists: the runtime calls six `PublishedFile.*` methods and nothing else | `Player.GetPlayerSummaries#1` and `Player.GetOwnedGames#1` as a new player family |
| Collection children | `SteamDiscoverCollectionResolver.kt:54` | the details response carries no children list (`../crates/sc-proto/src/published_file.rs`) | extend the details request/response, or add `PublishedFile.GetCollectionDetails#1` |
| ETC2 RGBA compression | `TexMobileConverter.kt:602` through `WallHubRust.compressEtc2Rgba`, on the production scene-conversion path (`FormalWorkshopConversionWorker` -> `WorkshopConverter.convertScene` -> `convertToEtc2File`) | no texture or ETC2 capability in the SDK, and ADR 0020 says there should not be one | none in the SDK: the encoder leaves `wallhub-rust` for the product's own adapter, and only the depot and crypto parts of that crate are answered by the SDK |

The ETC2 row is deliberately not an SDK row. ADR 0020 keeps "Android-specific MPKG/ETC2 conversion" as a
platform/product adapter, while forbidding either platform from owning a second Steam, authorization,
Manifest, CDN, download-recovery, or Range-cache backend. So `wallhub-rust` splits: its chunk
verify/decode/download, crypto, and compression are already served by `SteamContentSdkDepotDownloader` and
the SDK's chunk primitives, and its one product-format primitive (the vendored etcpak encoder under
`wallhub-rust/native/`, BSD-style per `ETCPAK-LICENSE.txt`) is a product adapter that has to live in the
app rather than gain a new SDK family. Nothing in this section adds C++ compilation to this workspace.

The operator confirmed that reading directly on 2026-09-24: the SDK carries Steam protocol and download
work only, and texture compression and the rest of the product-format surface stay on the App side. So the
encoder's destination is the app's own build, and no part of this workspace gains a texture family.

For the other rows, the Steam side stays with the SDK, but the persona and playtime row is worth stating
carefully: ADR 0020's capability list names Workshop search, details, comments, subscriptions, favorites,
and personal lists, and does not name player summaries or owned-games playtime. Those readings are still
Steam protocol, so the same ADR's "neither platform may own a second Steam protocol" keeps them out of the
app; the choice is between an additive player family and dropping the reading from the product, and it is
an operator-visible capability decision rather than an implementation detail.

The four Steam-side rows are additive per ADR 0024 and need no change to an existing exported signature, so
they can land before the device cycle and keep the session, content, and range evidence already gathered
valid.

## Webview: the bundled .NET child process

| Row | What it is | Parity needed before deletion |
| --- | --- | --- |
| `SteamKit/DepotDownloader/` (`DepotDownloader.dll`, `SteamKit2.dll`, their native helpers) | the bundled .NET backend | the SDK Node binding serving session, Workshop, download, and range |
| `src/infrastructure/process/runProcess.js` and the `src/bootstrap/services/steamKit*.js` wiring | the spawn boundary and its stdio protocol | the adapter calling the binding in-process instead of spawning |
| `src/domains/steamkit/`, `src/domains/steam/` | session and product-info domains over that process | the session family through the binding, compared on the same account |
| `src/domains/workshop/` | browse, detail, downloads | the Workshop reads and mutations, compared on the same queries and ids |
| `src/domains/downloads/` (controller, queue, cache items) | download orchestration over the process | the download family, compared on the same item's tree and hashes |
| `src/domains/video/` | playback reads | the range stream, compared on the same ranges |

Sixty-four JavaScript files mention the child process today; the list above is by domain, and the
per-file sweep belongs to the domain's own switch rather than to a flag day.

## Order and evidence

1. Switch one domain, keep the other path in the tree, and compare on the same inputs.
2. Record the comparison (item tree and hashes for downloads, field-by-field for Workshop, range
   timings for playback) before removing the old path, because ADR 0020 stops the work rather than the
   evidence.
3. Delete build-time dependencies last: a file nobody imports is dead code, but a dependency that a
   build still resolves keeps the old backend alive.
