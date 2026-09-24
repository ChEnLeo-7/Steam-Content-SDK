# SDK Workshop Adapter Spec

Mapping for replacing the kSteam-backed `SteamUnifiedWorkshopRepository`, `AccountWorkshopRepository`
and `SteamPlaytimeRepository` with Steam Content SDK (AAR) implementations, then deleting
`KSteamSessionRepository.kt`. This document is a mapping record only: no source is changed here.

## Evidence roots

Every citation in this file is relative to one of these roots.

| Alias | Absolute root | Content |
|---|---|---|
| `APP:` | `WallHub for Android/app/src/main/kotlin/com/wallhub/android/` | app contracts, kSteam impl, mappers |
| `AAR:` | `Steam Content SDK/bindings/kotlin/src/main/kotlin/io/steamcontent/sdk/SteamContent.kt` | the single-file public AAR surface |
| `FFI:` | `Steam Content SDK/crates/sc-content-ffi/src/workshop.rs` | what each ordinal actually reads |
| `CORE:` | `Steam Content SDK/crates/sc-workshop/src/model.rs` | core item/comment structs |

The AAR surface documented here is built from `AAR` and published as version `0.1.20`
(`Steam Content SDK/scripts/check-android-aar.sh:139`). The app still pins the older `0.1.18`
(`app/build.gradle.kts:218`) and must be repointed to the published version before this mapping is
exercised. Current kSteam binding site to be repointed:
`APP:di/RepositoryModule.kt:131` (playtime), `:139` (account), `:143` (unified).

Capability gate for every read: `SteamContentEngine.workshopCapabilities()` (`AAR:236`) and
`WorkshopOperation` bits (`AAR:1137`) — a call is only attempted when
`providerSupports(bit) && abiSupports(bit)` (`AAR:216,218`).

## 1. Contract method → SDK call → required SDK ordinals

| Contract method (APP:core/model/RepositoryContracts.kt) | SDK AAR call (capability gate) | SDK field ordinals / enum values | Source citations |
|---|---|---|---|
| `SteamUnifiedWorkshopRepository.browsePublic(query): WorkshopPage?` (`:241`) | `workshopSearch(WorkshopSearchRequest)` (`AAR:455`, gate `SEARCH`) when `creatorId == null`; `workshopAuthorItems(WorkshopAuthorRequest)` (`AAR:478`, gate `AUTHOR_ITEMS`) otherwise | page: `WorkshopPage.size()` (`AAR:840`), `WorkshopPageState.nextOffset/.total` (`AAR:844`). item: `WorkshopItemField.ITEM=1`, `AUTHOR=5`, `CONTENT_TYPE=3`, `TITLE=4`, `SUBSCRIPTIONS=8`, `FAVOURITES=9`; `WorkshopTextField.TITLE=1`, `PREVIEW_URL=3` (`AAR:1212,1232`); presence `WorkshopField.VALUE=1` (`AAR:1187`) | `APP:data/steam/UnifiedWorkshopBrowse.kt:30,76,154`; `AAR:455,478,840,844,863,888`; `FFI:1399` |
| `SteamUnifiedWorkshopRepository.getPublicDetail(workshopId): WorkshopDetail?` (`:243`) | `openWorkshopItem(itemId)` → `WorkshopResult` (`AAR:415`, gate `DETAILS`) | scalar `WorkshopItemField.AUTHOR=5`, `SUBSCRIPTIONS=8`, `UPDATED_AT=10`, `CREATED_AT=12`, `FILE_SIZE=13`, `SUBSCRIBED=15`, `FAVOURITED=16`; text `WorkshopTextField.TITLE=1`, `DESCRIPTION=2`, `PREVIEW_URL=3` (`AAR:1212,1232`); `WorkshopField.VALUE=1` | `APP:core/model/RepositoryContracts.kt:243`; `APP:data/steam/UnifiedWorkshopDetails.kt:34`; `AAR:415,791,810`; `FFI:1471` |
| `SteamUnifiedWorkshopRepository.getPublicDetails(workshopIds): List<WorkshopDetail>` (`:245`, default impl) | `openWorkshopItem` once per id; **no batch entry point** in the AAR (only `NativeBindings.workshopDetails(engine, itemId)` single item, `AAR:1485`) | same as the single-detail row, repeated per id | `APP:core/model/RepositoryContracts.kt:245`; `AAR:415,1485`; kSteam batch precedent `APP:data/steam/UnifiedWorkshopDetails.kt:18` |
| `SteamUnifiedWorkshopRepository.getPublicCollectionChildren(collectionId): List<Long>?` (`:249`) | **GAP** | **GAP** | `APP:core/model/RepositoryContracts.kt:249`; no children ordinal in `AAR:1212`, none in `CORE:411` |
| `SteamUnifiedWorkshopRepository.getAuthenticatedComments(workshopId, start, count, ownerId): WorkshopCommentPage?` (`:252`) | `workshopComments(WorkshopCommentsRequest)` (`AAR:520`, gate `COMMENTS`) | `WorkshopCommentField.ID=1`, `ITEM=2`, `AUTHOR=3` (scalar account id), `BODY=4` (only text), `CREATED_AT=5`, `UPDATED_AT=6` (`AAR:1239`); page `size()`, `state().nextOffset/.total` (`AAR:840,844`); `WorkshopField.VALUE=1` | `APP:core/model/RepositoryContracts.kt:252`; `AAR:520,888,1239`; `FFI:1528` |
| `AccountWorkshopRepository.browseCollection(query): WorkshopPage` (`:285`) | `workshopPersonalItems(WorkshopPersonalRequest)` (`AAR:496`, gate `PERSONAL_ITEMS`) | same summary item ordinals as row 1; request list `WorkshopPersonalList.SUBSCRIBED=2` / `FAVORITED=3` (`AAR:1274`); page `size()`, `state().nextOffset/.total` | `APP:core/model/RepositoryContracts.kt:285`; `AAR:496,1274`; `FFI:1399` |
| `AccountWorkshopRepository.resolveAuthorDisplayName(workshopId): String?` (`:288`) | **GAP** — `AUTHOR` is the author account id scalar, not a name | `WorkshopItemField.AUTHOR=5` returns `summary.author_id` only (`FFI:1423`); no name text field in `AAR:1232` | `APP:core/model/RepositoryContracts.kt:288`; `FFI:1423`; kSteam precedent `APP:data/steam/KSteamSessionRepository.kt:1752,1194` |
| `AccountWorkshopRepository.getInteraction(workshopId): WorkshopInteraction` (`:290`) | `openWorkshopItem` then two `WorkshopResult.field` reads (gate `DETAILS`) | `WorkshopItemField.SUBSCRIBED=15`, `FAVOURITED=16` → `value != 0` (`FFI:1503,1510`); non-`VALUE` state → `UNKNOWN` (`WorkshopField` `AAR:1187`) | `APP:core/model/RepositoryContracts.kt:290`; `APP:core/model/WorkshopModels.kt:105`; `AAR:791,1204,1212`; `FFI:1503` |
| `AccountWorkshopRepository.setSubscribed(workshopId, subscribed): WorkshopInteraction` (`:292`) | `setSubscribed(itemId, accountId, enabled)` (`AAR:253`, gate `SET_SUBSCRIBED`) | answer `WorkshopInteractionState.enabled` (`AAR:222,256`) → `SubscriptionState.SUBSCRIBED`/`NOT_SUBSCRIBED`; `source` = `WorkshopSource` (`AAR:1195`). Favourite half is absent from the answer | `APP:core/model/RepositoryContracts.kt:292`; `AAR:222,253`; `FFI:1015` |
| `AccountWorkshopRepository.setFavorited(workshopId, favorited): WorkshopInteraction` (`:297`) | `setFavorited(itemId, accountId, enabled)` (`AAR:261`, gate `SET_FAVORITED`) | answer `WorkshopInteractionState.enabled` (`AAR:222,264`) → `FavoriteState.FAVORITED`/`NOT_FAVORITED`. Subscription half is absent from the answer | `APP:core/model/RepositoryContracts.kt:297`; `AAR:222,261`; `FFI:1028` |
| `AccountWorkshopRepository.postComment(workshopId, ownerId, text)` (`:302`) | **GAP** | **GAP** | `APP:core/model/RepositoryContracts.kt:302`; no comment-write call in `AAR`; no comment-write bit in `WorkshopOperation` (`AAR:1137`) |
| `SteamPlaytimeRepository.getAppPlaytime(appId): SteamAppPlaytime?` (`:149`) | **GAP** | **GAP** | `APP:core/model/RepositoryContracts.kt:149`; no player/owned-games call anywhere in `AAR`; kSteam precedent `APP:data/steam/KSteamSessionRepository.kt:1879` |

Method count covered: **12**.

## 2. kSteam semantics that must survive (call → response fields → app model)

| Method | kSteam call | Response fields consumed | App fields populated |
|---|---|---|---|
| `browsePublic` | `publishedFile.QueryFiles` (`APP:data/steam/UnifiedWorkshopBrowse.kt:30`); `GetUserFiles` when `creatorId != null` (`:76`) | `PublishedFileDetails`: `publishedfileid`, `title`, `creator`, `preview_url`, `tags[].tag`, `subscriptions`/`lifetime_subscriptions`, `favorited`/`lifetime_favorited`, `views`, `file_size`; `total` (`:97`) | `WorkshopSummary.id/title/creatorId/previewUrl/type/tags/subscriptions/favorites/views/fileSizeBytes` (`APP:data/steam/UnifiedWorkshopBrowse.kt:154`); author/avatar via `resolveSteamProfiles` (`:201`, `APP:data/steam/KSteamSessionRepository.kt:1174`) |
| `getPublicDetail` / `getPublicDetails` | `publishedFile.GetDetails` (`APP:data/steam/KSteamSessionRepository.kt:1533,1560`) | details above plus `file_description`/`short_description`, `previews[].url`/`preview_url`, `time_created`, `time_updated`, `children[].publishedfileid/.sortorder` | `WorkshopDetail.description/fileSizeBytes/previewMediaUrl/createdAt/updatedAt/subscriptions/creatorId` (`APP:data/steam/UnifiedWorkshopDetails.kt:57`) |
| `getPublicCollectionChildren` | `publishedFile.GetDetails(includechildren=true)` (`APP:data/steam/KSteamSessionRepository.kt:1575`; `APP:data/steam/UnifiedWorkshopDetails.kt:71`) | `children[].publishedfileid`, sorted by `children[].sortorder` | ordered `List<Long>` |
| `getAuthenticatedComments` | `community.GetCommentThread` (`APP:data/steam/KSteamSessionRepository.kt:1612`) | `comments[].steamid/.text/.timestamp/.deleted/.hidden`, `start`, `count`, `total_count`, `steamid` | `WorkshopComment.authorId/text/isCreator/timestamp`; `WorkshopCommentPage.start/count/nextStart/total/hasMore/ownerId` (`APP:data/steam/UnifiedWorkshopDetails.kt:113`) |
| `browseCollection` | `publishedFile.GetUserFiles(steamid, type = mysubscriptions/myfavorites/myvotes)` (`APP:data/steam/KSteamSessionRepository.kt:1658`; `APP:data/steam/AccountCollectionPaging.kt:36`) | `publishedfiledetails`, `total` | `WorkshopPage` + `subscriptionState`/`favoriteState` forced by collection (`APP:data/steam/UnifiedWorkshopBrowse.kt:184`) |
| `resolveAuthorDisplayName` | `GetDetails` → `creator` → `player.GetPlayerLinkDetails` (`APP:data/steam/KSteamSessionRepository.kt:1760,1186`) | `public_data.persona_name`, `public_data.sha_digest_avatar` | `author`, `authorAvatarUrl` (`APP:data/steam/KSteamSessionRepository.kt:1194`) |
| `getInteraction` | `publishedFile.AreFilesInSubscriptionList` + `GetAppRelationships` (`APP:data/steam/KSteamSessionRepository.kt:1921,1939`) | `files[].inlist`; `app_relationships[].appid/.relationship` | `WorkshopInteraction.subscriptionState/favoriteState` (`APP:data/steam/KSteamSessionRepository.kt:1913`) |
| `setSubscribed` / `setFavorited` | `Subscribe`/`Unsubscribe`; `AddAppRelationship`/`RemoveAppRelationship` (`APP:data/steam/KSteamSessionRepository.kt:1797,1809,1836,1846`) | confirmed state re-read (`readInteractionOrExpected`, `APP:data/steam/KSteamSessionRepository.kt:1953`) | `WorkshopInteraction` |
| `postComment` | `community.PostCommentToThread` (`APP:data/steam/KSteamSessionRepository.kt:1871`) | none | none |
| `getAppPlaytime` | `player.GetOwnedGames` (`APP:data/steam/KSteamSessionRepository.kt:1886`) | `games[].appid/.playtime_forever/.playtime_2weeks/.rtime_last_played` | `SteamAppPlaytime` (`APP:data/steam/KSteamSessionRepository.kt:1898`) |

## 3. GAP methods (AAR cannot serve)

- `SteamUnifiedWorkshopRepository.getPublicCollectionChildren` — no collection-children read exists: the AAR details table ends at `WorkshopItemField.FAVOURITED=16` (`AAR:1212`), and the core summary/detail structs carry no children (`CORE:411,426`). kSteam reads `children[]` at `APP:data/steam/UnifiedWorkshopDetails.kt:71`.
- `AccountWorkshopRepository.resolveAuthorDisplayName` — `WorkshopItemField.AUTHOR=5` reads only `summary.author_id` (`FFI:1423`), the only name-bearing copy ordinals are `WorkshopTextField.TITLE/DESCRIPTION/PREVIEW_URL` (`AAR:1232`), and the core model has no persona field (`CORE:444`).
- `AccountWorkshopRepository.postComment` — every AAR Workshop operation is a read or an interaction toggle (`WorkshopOperation` `AAR:1137`; `WorkshopCommentsRequest` is read-only, `AAR:398`); there is no comment-write entry point.
- `SteamPlaytimeRepository.getAppPlaytime` — `AAR` exposes no player/owned-games call at all (session, workshop, download, manifest, chunk families only: `AAR:1000,415,611,582,1418`).

### Smallest plausible SDK-side addition (one sentence each; not a design)

- Children: surface the published-file details family's `children` array as a new details field/child-copy ordinal — that family already states it (kSteam reads it via `GetDetails`, `APP:data/steam/UnifiedWorkshopDetails.kt:71`).
- Author name: add a persona read on the player/profile interface family, because the Workshop family's `author_id` is an account identifier and carries no name (`FFI:1423`).
- Post comment: add a community write operation alongside the existing comments read, in the community/pubfile comment-thread family (`AAR:520` is the read half).
- Playtime: add an owned-games/player read, in the player interface family (`APP:data/steam/KSteamSessionRepository.kt:1886` names the equivalent call).

## 4. Field-level gaps inside otherwise-served methods

These do not block a method, but set an app-model value to absent/placeholder.

| App field | Gap | Evidence |
|---|---|---|
| `WorkshopSummary.author`, `authorAvatarUrl` | no persona/avatar value; `AUTHOR=5` is an account id | `APP:core/model/WorkshopModels.kt:120,122`; `FFI:1423`; `AAR:1232` |
| `WorkshopSummary.tags` | only `TAG_COUNT=7` exists; no tag text-copy ordinal | `APP:core/model/WorkshopModels.kt:125`; `AAR:1212,1232`; `FFI:1433` |
| `WorkshopSummary.views` | no views field in the ordinal table | `APP:core/model/WorkshopModels.kt:128`; `AAR:1212`; `CORE:411` |
| `WorkshopSummary.subscriptionState` / `.favoriteState` on a **page** row | `SUBSCRIBED=15`/`FAVOURITED=16` are details-only; page `summary_field` rejects any ordinal past `UPDATED_AT=10` | `AAR:1212`; `FFI:1459,1503` |
| `WorkshopSummary.fileSizeBytes` on a **page** row | `FILE_SIZE=13` is details-only | `APP:core/model/WorkshopModels.kt:129`; `FFI:1489,1459` |
| `WorkshopDetail.canPlay` | no ordinal | `APP:core/model/WorkshopModels.kt:141`; `AAR:1212` |
| `WorkshopDetail.previewMediaUrl` additional previews | only the single `PREVIEW_URL=3` text exists; kSteam prefers `previews[]` | `APP:data/steam/UnifiedWorkshopDetails.kt:51`; `AAR:1232` |
| `WorkshopComment.author`, `.avatarUrl`, `.dateLabel` | `AUTHOR=3` is an account id; only `BODY=4` carries bytes; no formatter | `APP:core/model/WorkshopModels.kt:149,151,155`; `FFI:1538`; `AAR:1239` |
| `WorkshopComment.isCreator` | derivable app-side by comparing `authorId` with the caller's `ownerId` | `FFI:1538`; `APP:data/steam/UnifiedWorkshopDetails.kt:131` |
| `getPublicDetails` batch | no batch AAR call; N single-item calls replace one `GetDetails(publishedfileids=…)` | `AAR:1485`; `APP:data/steam/UnifiedWorkshopDetails.kt:18` |

Timestamp units: the SDK reports `created_at_unix_ms` / `updated_at_unix_ms` (`CORE:429,421`; `FFI:1454,1484`), while the app model is epoch **seconds** (`APP:data/steam/UnifiedWorkshopDetails.kt:62,132`); convert ms → s in the adapter.

Null vs throw: contract `…?` methods return null on unavailability (`APP:core/model/RepositoryContracts.kt:240,243,249,251`), while `openWorkshopItem`/`resolveWorkshop` throw `IllegalStateException` when no provider is installed (`AAR:411,430`) and never return a partial result; the adapter must translate those failures into the contract's null/empty answer.

## 5. Query translation

### `WorkshopBrowseQuery` → `WorkshopSearchRequest` (`AAR:355`) / `WorkshopAuthorRequest` (`AAR:369`)

Read fields: `APP:core/model/WorkshopModels.kt:52-75`. `page`/`pageSize` become `pageOffset = (page - 1) * pageSize`; the AAR has no `page` (`AAR:457,481`).

| Query field | SDK parameter | Note |
|---|---|---|
| `page` | `pageOffset` | arithmetic above; both requests require `pageOffset >= 0` (`AAR:457,481`) |
| `pageSize` | `pageSize` | both require `> 0` (`AAR:456,480`) |
| `searchText` | `queryText` | app pre-processing blanks it for id/author/tag searches (`APP:core/model/WorkshopQuerySemantics.kt:46`) |
| `creatorId` | selects `workshopAuthorItems`; `authorId` | must parse to a positive `Long` (`AAR:479`; `APP:data/steam/UnifiedWorkshopBrowse.kt:80`) |
| `type` / `types` | `contentTypes` | only `VIDEO` maps (`WorkshopContentType.VIDEO=4`, `AAR:1291`); `SCENE`/`WEB` have no SDK content-type ordinal (`AAR:1287`); kSteam encodes them as tags (`APP:core/model/WorkshopQuerySemantics.kt:75,171`) |
| `tags` | `tags` | empty list == no filter (`AAR:353`); kSteam always forces `"Wallpaper"` and merges official tags (`APP:core/model/WorkshopQuerySemantics.kt:60,108`) |
| `excludedTags` | **GAP** | no exclusion parameter; core filter carries `tags` + `tag_match: Any/All` only (`CORE:301,308`) and the AAR does not expose either |
| `requiredTagGroups` | **GAP** | no tag-group parameter |
| `genres` | **GAP** as its own filter | kSteam converts to required/excluded tags (`APP:core/model/WorkshopQuerySemantics.kt:90`) |
| `officialTags` / `excludedOfficialTags` | **GAP** as their own filter | converted to tags (`APP:core/model/WorkshopQuerySemantics.kt:64,65`) |
| `resolutions` | **GAP** as its own filter | converted to resolution tags (`APP:core/model/WorkshopQuerySemantics.kt:93`) |
| `ratings` | **GAP** | converted to `Everyone`/`Questionable`/`Mature` tags plus blocked tags (`APP:core/model/WorkshopQuerySemantics.kt:82,100,196`) |
| `days` | `trendWindow` | only `WorkshopTrendWindow.DEFAULT=0` is accepted; `DAY..ALL_TIME` (`AAR:1264`) are refused (`FFI:616`); kSteam sends `days` only for `TRENDING` (`APP:data/steam/UnifiedWorkshopBrowse.kt:47`) |
| `exactPhrase` | **GAP** | no parameter; kSteam quotes the text (`APP:core/model/WorkshopQuerySemantics.kt:56`) |
| `sort` | `sort` | see mapping below |
| `allowNsfw` | **GAP** | no rating/visibility parameter on the request (`AAR:355`) |
| `mobileCompatibleOnly` | **GAP** | kSteam expresses it as `required_kv_tags` (`APP:data/steam/UnifiedWorkshopBrowse.kt:51`) |
| `createdAfterEpochSeconds` / `createdBeforeEpochSeconds` | **GAP** | kSteam sends `date_range_created` (`APP:data/steam/UnifiedWorkshopBrowse.kt:66`) |
| `language` | **GAP** | kSteam sends `language` (`APP:data/steam/UnifiedWorkshopBrowse.kt:48`) |
| — (`appId`) | `appId` | app browse is scoped to `WALLPAPER_ENGINE_APP_ID = 431960` (`APP:data/steam/UnifiedWorkshopBrowse.kt:260`); AAR `appId=0` means every App (`AAR:350`); `WorkshopAuthorRequest` has **no** appId (`AAR:369`) |

Sort mapping (`WorkshopSort`, `APP:core/model/WorkshopModels.kt:42-50`):

| App `WorkshopSort` | kSteam `query_type` (`APP:core/model/WorkshopQuerySemantics.kt:179`) | SDK `WorkshopSort` (`AAR:1249`) |
|---|---|---|
| `TRENDING` | 3 | `MOST_POPULAR=6` (core's trend ranking, `FFI:614`) |
| `MOST_RECENT` | 1 | `MOST_RECENT=2` |
| `TOP_RATED` | 0 | `RELEVANCE=1` |
| `MOST_VOTES` | 11 | **GAP** (no votes ranking) |
| `MOST_SUBSCRIBERS` | 9 | `MOST_SUBSCRIBED=4` |
| `FRIENDS_FAVORITES` | 4 | **GAP** |
| `FRIENDS_CREATED` | 5 | **GAP** |

`LAST_UPDATED=3` and `MOST_FAVORITED=5` (`AAR:1252,1254`) have no app `WorkshopSort` value.

### `AccountWorkshopQuery` → `WorkshopPersonalRequest` (`AAR:384`)

Read fields: `APP:core/model/WorkshopModels.kt:80-95`. The AAR request carries only `accountId`, `list`, `pageSize`, `pageOffset` (`AAR:384`).

| Query field | SDK parameter | Note |
|---|---|---|
| `collection` | `list` via `WorkshopPersonalList` (`AAR:1274`) | `SUBSCRIPTIONS→SUBSCRIBED=2`; `FAVORITES→FAVORITED=3`; `VOTED→` **GAP** (no ordinal; kSteam uses `type="myvotes"`, `APP:data/steam/AccountCollectionPaging.kt:40`) |
| `page` / `pageSize` | `pageOffset` / `pageSize` | `accountId > 0`, `list > 0`, `pageSize > 0`, `pageOffset >= 0` required (`AAR:497,498,499,500`) |
| `resolveTotalCount` | `WorkshopPageState.total` | non-zero total when reported, zero otherwise (`AAR:293,851`); `total==0 → totalCount=null` |
| `searchText` / `exactPhrase` / `type` / `types` / `tags` / `ratings` / `genres` / `officialTags` / `excludedOfficialTags` / `resolutions` | **GAP** | none of these are AAR request parameters; kSteam filters client-side (`APP:data/steam/AccountCollectionPaging.kt:17,68`) |

### Comments: `getAuthenticatedComments(start, count, ownerId)` → `WorkshopCommentsRequest` (`AAR:398`)

| App argument | SDK parameter | Note |
|---|---|---|
| `start` | `pageOffset` | `pageOffset >= 0` required (`AAR:524`) |
| `count` | `pageSize` | `pageSize > 0` required (`AAR:523`); kSteam clamps to 50 (`APP:data/steam/UnifiedWorkshopDetails.kt:183`) |
| `ownerId` | **GAP** | the SDK request carries no owner/account: "Comments take no authorization of their own" (`AAR:393`); kSteam sends the owner as `steamid` (`APP:data/steam/UnifiedWorkshopDetails.kt:95`) |
| (ordering) | `sort` (`WorkshopCommentSort`) | `OLDEST_FIRST=1` / `NEWEST_FIRST=2` (`AAR:1281`); AAR default is `NEWEST_FIRST` (`AAR:403`). kSteam passes no explicit order (`APP:data/steam/UnifiedWorkshopDetails.kt:94`) — equivalence `UNVERIFIED` |

Page cursor: `WorkshopPageState.nextOffset` is the next `pageOffset` and is `0` when no further page exists (`AAR:288`), so `WorkshopCommentPage.hasNextPage`/`hasMore` map to `nextOffset != 0`; `start`/`count` are echoed from the request because the AAR page state does not restate them (`AAR:293`).

## 6. Related adapter surface already present (for the later binding change)

`SteamContentSdkEngine.open()` owns the SDK engine + session (`APP:data/steam/SteamContentSdkEngine.kt:94`), `SteamContentSdkEngine.startDownload/resolveWorkshop` already use the content-identity path (`:150,165`), and `SteamContentSdkCredentialProvider` already serves `SteamContentCredentialProvider` (`APP:data/steam/SteamContentSdkCredentialProvider.kt:24`). `resolveWorkshop(itemId)` (`AAR:436`) serves the download path and maps to **none** of the three contracts in scope. `SteamProtocolClient` aggregates the in-scope interfaces (`APP:core/model/SteamProtocolClient.kt:11`), so deleting `KSteamSessionRepository.kt` also requires re-pointing that aggregate.
