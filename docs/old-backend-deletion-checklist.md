# Old-backend deletion checklist

The goal ends with the old Steam/content backends deleted, and ADR 0020 makes parity evidence the condition.
This note turns that into a file-level checklist per product, derived from the repositories as they stand.

**Status: the Android rows are deleted** (application `6347a30`, ETC2 module `5c5641c`, alongside SDK
`e65800d` / AAR `0.1.35`). The arm-A readings that justified each deletion were recorded on the device *before*
the deletion, because the installed APK was still the kSteam arm: profile counts subscriptions 1 / favorites 239
/ votes 0 for account `adgjl1182`, the subscriptions list (one item, "Lost Valley 2 | northway."), the first six
favorites with their counts and sizes, item `3799142774`'s detail with 47 comments and its two newest comments,
and the Voted list **failing outright** on the old path ("无法读取个人资料库", retry included). The rows below that
still read *open* are the readings for the arm that replaced them, which is what the next device run produces.

## Android: kSteam and the local Rust depot core

| Row | What it was | Status and evidence |
| --- | --- | --- |
| `data/steam/KSteamSessionRepository.kt` | the session owner (logon, restore, content transport leases) | **deleted** in `6347a30`. Replaced by `SteamContentSdkSessionBackend`. Evidence already recorded: a session opened and restored through the SDK on the device, two cold starts without a password (`phase_signed_in`, `credential_roundtrip match=true unchanged=true`) |
| `data/steam/KsteamEncryptedPersistenceDriver.kt` | credential persistence in kSteam's shape | **deleted**. `SteamCredentialStore.kt` stays, because it holds `EncryptedSteamCredentialStore` - the store the SDK session backend writes and the download/range arms read |
| `data/downloads/KSteamContentAccess.kt`, `SteamContentTransfer.kt`, `SteamContentDownloader.kt` | content access and chunk transfer through kSteam | **deleted**. Replaced by `SteamContentSdkWorkshopTransfer`. Evidence already recorded: one item resolved and downloaded entirely by the SDK (app worker `SUCCESS`, 43.8 MB, item under *completed*) |
| `data/downloads/SteamWorkshopVideoStreamRepository.kt`, `SteamRemoteVideoStream.kt` | playback ranges served without the SDK | **repointed**: a depot-backed item streams through the SDK's Range arm, and a direct-file item (a URL Steam publishes, no depot to resolve) keeps the product's own HTTP range reader, exactly as the direct-file *download* path does. Device reading (AAR 0.1.41 + application `28e9279`): the play action appears once the row is typed, `SteamVideoStream: playback served by=steam-content-sdk app=431960 depot=431960` names the path, the player reads `00:15 / 00:30` with the decoded frame on screen, a seek advances and keeps playing, and leaving the screen releases the stream with no SDK error line. **Start, seek, and cancel are read**; a rebuffer was not forced, so that half stays open. The four SDK defects the earlier attempts exposed are in `progress.md` §CD5g |
| `data/downloads/RustDepotDownloader.kt`, `HybridDepotDownloader.kt` | the adapter over the local core and its Rust re-probe accounting | **deleted**; the `DepotDownloader` binding is `SteamContentSdkDepotDownloader` |
| `wallhub-rust/` (1104 Rust lines plus the vendored etcpak sources behind `WallHubRust.kt` and `scripts/build-rust.sh`) | the product-local depot core copied into `app/src/main/jniLibs` | **deleted**. Its one product-format primitive moved to the app's own native module in `5c5641c`: `app/src/main/cpp` + `scripts/build-etc2.sh`, proven byte-identical to the removed bridge (50/50 cases under ASan/UBSan) |
| the kSteam Maven artifacts, the patched-kSteam build scripts, and the `wallhub-rust` build step | build-time dependencies | **deleted**, with `.github/workflows/verify.yml` rewritten to guard the boundary: no kSteam source or dependency, no `wallhub-rust`, no `wallhub.useSdk*` selector |
| the three temporary `wallhub.useSdk*` flags | build-time backend selection | **deleted** (property, `BuildConfig` field, and readers); the SDK arm is the only arm |

## Android: SDK capability gaps that used to block those rows

Read against the SDK as it stands (ABI minor 22), every capability this table was written
around now has an SDK entry point, and the gaps that remain are field-level with no product reader. The two
reads the old path scoped to an App and this one did not (`GetDetails` and `GetUserFiles`) now name it too:
`sc_workshop_details_in_app` and the personal request's `app_id` word, both additive at ABI minor 22
(`progress.md` §CD5d).

| Product capability | Android caller | SDK state | What remains |
| --- | --- | --- | --- |
| Workshop comment list | `CommunityWorkshopRepository` through `SteamUnifiedWorkshopRepository.getAuthenticatedComments` | served: `sc_workshop_comments` is backed by `Community.GetCommentThread#1`, and the provider fills the request's thread owner from the item's own details (`../crates/sc-content/src/workshop_session.rs:648`; `../crates/sc-proto/src/community.rs:102`) | the comment author's persona and avatar come from the player family, and the date label is a product formatter, not an SDK ordinal |
| Comment ordering | the same call | parity: the SDK writes `oldest_first = false` for `CommentSort::NewestFirst`; kSteam's request carried no sort field, so the service's newest-first default answered it, which is the ordering the device showed on the old path | none |
| Posting a comment | `WorkshopDetailViewModel` | served: `sc_workshop_post_comment` behind the `POST_COMMENT` operation bit, backed by `Community.PostCommentToThread#1`; the product's own draft validation lives in `data/steam/WorkshopCommentInput.kt` | none |
| Author persona name and per-app playtime | `LibraryScreen`, `ProfileScreen` | served: the player family of ADR 0032 (`sc_player_profiles_open` / `_count` / `_field_read` / `_text_copy`, `sc_player_playtime_read`) | turning the reported avatar hash into a URL stays a product rule |
| Collection children | `SteamDiscoverCollectionResolver` | served: `sc_workshop_result_child_count` / `_child_read` read the ordered children of the details result the item already resolved | none |
| Personal lists, including Voted | `LibraryScreen`, `ProfileScreen` through `AccountWorkshopRepository` | served: `WorkshopPersonalList` now carries `VOTED = 4` (`../crates/sc-content-ffi/src/workshop.rs:658`, `AAR:1543`), sent as `type = "myvotes"` (`../crates/sc-proto/src/published_file.rs:639`) - the selector the old path used - appended per ADR 0024 with the owner-approved schema route already naming it; the subscribed and favourites pages carry their rows' own tags on the device (`first-tag-count=8`, `first-type=SCENE`/`WEB`) | the Voted collection's own read **fails**: with the swallowed typed failure now logged it reads `invalid_input: the request was refused before it was sent` and the count stays 0. CD5a recorded this list as "served but empty"; an empty contract answer cannot tell a failed read from an empty list, so that reading is corrected here |
| ETC2 RGBA compression | `TexMobileConverter` | deliberately not an SDK row: ADR 0020 keeps texture compression a product adapter, and it now lives in the app's own native module (`application/app/src/main/cpp`) rather than in the removed depot core | none |
| Session-backed provider capabilities | `sc_workshop_capabilities` | all eight are advertised available (`../crates/sc-content/src/workshop_session.rs:358`, `available: true` for Details, Search, AuthorItems, PersonalItems, Comments, PostComment, Subscribe, Favorite) | none |

Field-level items that no product code reads, recorded so the next reader does not chase them:
`WorkshopDetail.canPlay` has no SDK ordinal and is set to `false` with no reader anywhere in the app
(`APP:core/model/WorkshopModels.kt:141`, `APP:data/steam/SteamContentSdkWorkshopRepository.kt:434`); additional
previews have no model to land in (the app's summary and detail carry one `previewUrl`); and a page row's
`SUBSCRIBED` / `FAVOURITED` are absent - the page-row table answers every row up to `FILE_SIZE=13` since ABI
minor 21 - while the one screen that gates on interaction state reads
`WorkshopInteraction` (`APP:feature/detail/WorkshopDetailActions.kt:67`), which the SDK serves from the details
fields. Batch details still resolve one item at a time.

## Webview: the bundled .NET child process

| Row | What it is | Parity needed before deletion |
| --- | --- | --- |
| `SteamKit/DepotDownloader/` (`DepotDownloader.dll`, `SteamKit2.dll`, their native helpers) | the bundled .NET backend | the SDK Node binding serving session, Workshop, download, and range |
| `src/infrastructure/process/runProcess.js` and the `src/bootstrap/services/steamKit*.js` wiring | the spawn boundary and its stdio protocol | the adapter calling the binding in-process instead of spawning |
| `src/domains/steamkit/`, `src/domains/steam/` | session and product-info domains over that process | the session family through the binding, compared on the same account |
| `src/domains/workshop/` | browse, detail, downloads | the Workshop reads and mutations, compared on the same queries and ids |
| `src/domains/downloads/` (controller, queue, cache items) | download orchestration over the process | the download family, compared on the same item's tree and hashes |
| `src/domains/video/` | playback reads | the range stream, compared on the same ranges |

Sixty-four JavaScript files mention the child process today; the list above is by domain, and the per-file sweep
belongs to the domain's own switch rather than to a flag day. The Webview side is untouched by this campaign: the
Node binding and the ABI are kept in mechanical sync, and nothing there has been repointed yet.

## Order and evidence

1. Switch one domain, keep the other path in the tree, and compare on the same inputs.
2. Record the comparison (item tree and hashes for downloads, field-by-field for Workshop, range timings for
   playback) before removing the old path, because ADR 0020 stops the work rather than the evidence.
3. Delete build-time dependencies last: a file nobody imports is dead code, but a dependency that a build still
   resolves keeps the old backend alive.

Android followed that order in one pass because the arm-A readings above were taken from the installed APK before
the deletion commit, and the remaining readings are the comparison for the arm that replaced it.
