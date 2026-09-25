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
(`Steam Content SDK/scripts/check-android-aar.sh:139`), which is the version the app pins
(`app/build.gradle.kts:218`). Current kSteam binding site to be repointed:
`APP:di/RepositoryModule.kt:131` (playtime), `:139` (account), `:143` (unified).

Capability gate for every read: `SteamContentEngine.workshopCapabilities()` (`AAR:236`) and
`WorkshopOperation` bits (`AAR:1137`) — a call is only attempted when
`providerSupports(bit) && abiSupports(bit)` (`AAR:216,218`).

## 1. Contract method → SDK call → required SDK ordinals

| Contract method (APP:core/model/RepositoryContracts.kt) | SDK AAR call (capability gate) | SDK field ordinals / enum values | Source citations |
|---|---|---|---|
| `SteamUnifiedWorkshopRepository.browsePublic(query): WorkshopPage?` (`:241`) | `workshopSearch(WorkshopSearchRequest)` (`AAR:455`, gate `SEARCH`) when `creatorId == null`; `workshopAuthorItems(WorkshopAuthorRequest)` (`AAR:478`, gate `AUTHOR_ITEMS`) otherwise | page: `WorkshopPage.size()` (`AAR:840`), `WorkshopPageState.nextOffset/.total` (`AAR:844`). item: `WorkshopItemField.ITEM=1`, `AUTHOR=5`, `CONTENT_TYPE=3`, `TITLE=4`, `SUBSCRIPTIONS=8`, `FAVOURITES=9`; `WorkshopTextField.TITLE=1`, `PREVIEW_URL=3` (`AAR:1212,1232`); presence `WorkshopField.VALUE=1` (`AAR:1187`) | `APP:data/steam/UnifiedWorkshopBrowse.kt:30,76,154`; `AAR:455,478,840,844,863,888`; `FFI:1399` |
| `SteamUnifiedWorkshopRepository.getPublicDetail(workshopId): WorkshopDetail?` (`:243`) | `openWorkshopItem(itemId, appId)` → `WorkshopResult` (`AAR:415`, gate `DETAILS`); `appId` is the App the item belongs to (`sc_workshop_details_in_app`), because the service answers a details read within an App and an unscoped read can come back without the item | scalar `WorkshopItemField.AUTHOR=5`, `SUBSCRIPTIONS=8`, `UPDATED_AT=10`, `CREATED_AT=12`, `FILE_SIZE=13`, `SUBSCRIBED=15`, `FAVOURITED=16`; text `WorkshopTextField.TITLE=1`, `DESCRIPTION=2`, `PREVIEW_URL=3` (`AAR:1212,1232`); `WorkshopField.VALUE=1` | `APP:core/model/RepositoryContracts.kt:243`; `APP:data/steam/UnifiedWorkshopDetails.kt:34`; `AAR:415,791,810`; `FFI:1471` |
| `SteamUnifiedWorkshopRepository.getPublicDetails(workshopIds): List<WorkshopDetail>` (`:245`, default impl) | `openWorkshopItem(..., appId)` once per id; **no batch entry point** in the AAR (only `NativeBindings.workshopDetailsInApp(engine, itemId, appId)` / `workshopDetails(engine, itemId)` single item, `AAR:1485`) | same as the single-detail row, repeated per id | `APP:core/model/RepositoryContracts.kt:245`; `AAR:415,1485`; kSteam batch precedent `APP:data/steam/UnifiedWorkshopDetails.kt:18` |
| `SteamUnifiedWorkshopRepository.getPublicCollectionChildren(collectionId): List<Long>?` (`:249`) | `openWorkshopItem(itemId)` then `WorkshopResult.childCount()` / `child(index)` (gate `DETAILS`) | the details result carries the ordered child ids, ordered by the response's own `sortorder` ascending (`AAR:920,929`); no second handle is opened | `APP:core/model/RepositoryContracts.kt:249`; `AAR:920,929`; `FFI:1764,1807` |
| `SteamUnifiedWorkshopRepository.getAuthenticatedComments(workshopId, start, count, ownerId): WorkshopCommentPage?` (`:252`) | `workshopComments(WorkshopCommentsRequest)` (`AAR:520`, gate `COMMENTS`) | `WorkshopCommentField.ID=1`, `ITEM=2`, `AUTHOR=3` (scalar account id), `BODY=4` (only text), `CREATED_AT=5`, `UPDATED_AT=6` (`AAR:1239`); page `size()`, `state().nextOffset/.total` (`AAR:840,844`); `WorkshopField.VALUE=1` | `APP:core/model/RepositoryContracts.kt:252`; `AAR:520,888,1239`; `FFI:1528` |
| `AccountWorkshopRepository.browseCollection(query): WorkshopPage` (`:285`) | `workshopPersonalItems(WorkshopPersonalRequest)` (`AAR:496`, gate `PERSONAL_ITEMS`) | same summary item ordinals as row 1; request list `WorkshopPersonalList.SUBSCRIBED=2` / `FAVORITED=3` (`AAR:1274`) and `appId` = the App whose Workshop the list is scoped to (`431960`), because the service answers a personal read within an App and an unscoped read omits each row's own tags and file type; page `size()`, `state().nextOffset/.total` | `APP:core/model/RepositoryContracts.kt:285`; `AAR:496,1274`; `FFI:1399` |
| `AccountWorkshopRepository.resolveAuthorDisplayName(workshopId): String?` (`:288`) | `openWorkshopItem(itemId)` to read `WorkshopItemField.AUTHOR=5` (`FFI:1546`), then `openPlayerProfiles(longArrayOf(authorId))` (gate `PLAYER`) | `PlayerProfileField.PERSONA_NAME` and `.AVATAR_HASH` are the name and hash; the hash is not a URL (`AAR:495,968,982,1002,1429`) | `APP:core/model/RepositoryContracts.kt:288`; `FFI:1546`; `AAR:495,968,1429`; kSteam precedent `APP:data/steam/KSteamSessionRepository.kt:1752,1194` |
| `AccountWorkshopRepository.getInteraction(workshopId): WorkshopInteraction` (`:290`) | `openWorkshopItem` then two `WorkshopResult.field` reads (gate `DETAILS`) | `WorkshopItemField.SUBSCRIBED=15`, `FAVOURITED=16` → `value != 0` (`FFI:1503,1510`); non-`VALUE` state → `UNKNOWN` (`WorkshopField` `AAR:1187`) | `APP:core/model/RepositoryContracts.kt:290`; `APP:core/model/WorkshopModels.kt:105`; `AAR:791,1204,1212`; `FFI:1503` |
| `AccountWorkshopRepository.setSubscribed(workshopId, subscribed): WorkshopInteraction` (`:292`) | `setSubscribed(itemId, accountId, enabled)` (`AAR:253`, gate `SET_SUBSCRIBED`) | answer `WorkshopInteractionState.enabled` (`AAR:222,256`) → `SubscriptionState.SUBSCRIBED`/`NOT_SUBSCRIBED`; `source` = `WorkshopSource` (`AAR:1195`). Favourite half is absent from the answer | `APP:core/model/RepositoryContracts.kt:292`; `AAR:222,253`; `FFI:1015` |
| `AccountWorkshopRepository.setFavorited(workshopId, favorited): WorkshopInteraction` (`:297`) | `setFavorited(itemId, accountId, enabled)` (`AAR:261`, gate `SET_FAVORITED`) | answer `WorkshopInteractionState.enabled` (`AAR:222,264`) → `FavoriteState.FAVORITED`/`NOT_FAVORITED`. Subscription half is absent from the answer | `APP:core/model/RepositoryContracts.kt:297`; `AAR:222,261`; `FFI:1028` |
| `AccountWorkshopRepository.postComment(workshopId, ownerId, text)` (`:302`) | `postComment(itemId, ownerId, text)` (`AAR:283`, gate `POST_COMMENT`) | the write is `WorkshopOperation.POST_COMMENT = 1 shl 8` (`AAR:1381`) and answers the created comment's id; `ownerId` is the thread's owner | `APP:core/model/RepositoryContracts.kt:302`; `AAR:283,1381`; `FFI:1174` |
| `SteamPlaytimeRepository.getAppPlaytime(appId): SteamAppPlaytime?` (`:149`) | `playerPlaytime(appId)` (`AAR:510`, gate `PLAYER`) | `PlayerPlaytime.present` is separate from `playtimeForeverMinutes` / `playtime2WeeksMinutes` / `lastPlayedUnixSeconds` (`AAR:337,510`); `capability::PLAYER` (`AAR:1347`) | `APP:core/model/RepositoryContracts.kt:149`; `AAR:337,510,1347`; kSteam precedent `APP:data/steam/KSteamSessionRepository.kt:1879` |

Method count covered: **12**.

## 2. kSteam semantics that must survive (call → response fields → app model)

| Method | kSteam call | Response fields consumed | App fields populated |
|---|---|---|---|
| `browsePublic` | `publishedFile.QueryFiles` (`APP:data/steam/UnifiedWorkshopBrowse.kt:30`); `GetUserFiles` when `creatorId != null` (`:76`) | `PublishedFileDetails`: `publishedfileid`, `title`, `creator`, `preview_url`, `tags[].tag`, `subscriptions`/`lifetime_subscriptions`, `favorited`/`lifetime_favorited`, `views`, `file_size`; `total` (`:97`) | `WorkshopSummary.id/title/creatorId/previewUrl/type/tags/subscriptions/favorites/views/fileSizeBytes` (`APP:data/steam/UnifiedWorkshopBrowse.kt:154`); author/avatar via `resolveSteamProfiles` (`:201`, `APP:data/steam/KSteamSessionRepository.kt:1174`) |
| `getPublicDetail` / `getPublicDetails` | `publishedFile.GetDetails` (`APP:data/steam/KSteamSessionRepository.kt:1533,1560`) | details above plus `file_description`/`short_description`, `previews[].url`/`preview_url`, `time_created`, `time_updated`, `children[].publishedfileid/.sortorder` | `WorkshopDetail.description/fileSizeBytes/previewMediaUrl/createdAt/updatedAt/subscriptions/creatorId` (`APP:data/steam/UnifiedWorkshopDetails.kt:57`) |
| `getPublicCollectionChildren` | `publishedFile.GetDetails(includechildren=true)` (`APP:data/steam/KSteamSessionRepository.kt:1575`; `APP:data/steam/UnifiedWorkshopDetails.kt:71`) | `children[].publishedfileid`, sorted by `children[].sortorder` | ordered `List<Long>` |
| `getAuthenticatedComments` | `community.GetCommentThread` (`APP:data/steam/KSteamSessionRepository.kt:1612`) | `comments[].steamid/.text/.timestamp/.deleted/.hidden`, `start`, `count`, `total_count`, `steamid` | `WorkshopComment.authorId/text/isCreator/timestamp`; `WorkshopCommentPage.start/count/nextStart/total/hasMore/ownerId` (`APP:data/steam/UnifiedWorkshopDetails.kt:113`) |
| `browseCollection` | `publishedFile.GetUserFiles(steamid, appid = 431960, type = mysubscriptions/myfavorites/myvotes)` (`APP:data/steam/KSteamSessionRepository.kt:1658`; `APP:data/steam/AccountCollectionPaging.kt:36`) | `publishedfiledetails` (each row's own `tags` and `file_type`, which the App scope is what makes the service return), `total` | `WorkshopPage` + `subscriptionState`/`favoriteState` forced by collection (`APP:data/steam/UnifiedWorkshopBrowse.kt:184`) |
| `resolveAuthorDisplayName` | `GetDetails` → `creator` → `player.GetPlayerLinkDetails` (`APP:data/steam/KSteamSessionRepository.kt:1760,1186`) | `public_data.persona_name`, `public_data.sha_digest_avatar` | `author`, `authorAvatarUrl` (`APP:data/steam/KSteamSessionRepository.kt:1194`) |
| `getInteraction` | `publishedFile.AreFilesInSubscriptionList` + `GetAppRelationships` (`APP:data/steam/KSteamSessionRepository.kt:1921,1939`) | `files[].inlist`; `app_relationships[].appid/.relationship` | `WorkshopInteraction.subscriptionState/favoriteState` (`APP:data/steam/KSteamSessionRepository.kt:1913`) |
| `setSubscribed` / `setFavorited` | `Subscribe`/`Unsubscribe`; `AddAppRelationship`/`RemoveAppRelationship` (`APP:data/steam/KSteamSessionRepository.kt:1797,1809,1836,1846`) | confirmed state re-read (`readInteractionOrExpected`, `APP:data/steam/KSteamSessionRepository.kt:1953`) | `WorkshopInteraction` |
| `postComment` | `community.PostCommentToThread` (`APP:data/steam/KSteamSessionRepository.kt:1871`) | none | none |
| `getAppPlaytime` | `player.GetOwnedGames` (`APP:data/steam/KSteamSessionRepository.kt:1886`) | `games[].appid/.playtime_forever/.playtime_2weeks/.rtime_last_played` | `SteamAppPlaytime` (`APP:data/steam/KSteamSessionRepository.kt:1898`) |

## 3. Former GAP methods now served

The four methods this section used to list have AAR entry points in the published `0.1.20`, so none of them
is a GAP method any more:

- `SteamUnifiedWorkshopRepository.getPublicCollectionChildren` — `openWorkshopItem` resolves the details result and `WorkshopResult.childCount()` / `child(index)` return the ordered child ids (`AAR:920,929`); the core detail now carries `children` (`CORE:461`). kSteam reads `children[]` at `APP:data/steam/UnifiedWorkshopDetails.kt:71`.
- `AccountWorkshopRepository.resolveAuthorDisplayName` — `WorkshopItemField.AUTHOR=5` still reads only `summary.author_id` (`FFI:1546`), but the player family turns that account id into a persona name and avatar hash through `openPlayerProfiles` and `PlayerProfiles.text` (`AAR:495,968,1002`), with `PlayerProfileField.PERSONA_NAME` / `.AVATAR_HASH` (`AAR:1429`).
- `AccountWorkshopRepository.postComment` — `WorkshopOperation.POST_COMMENT = 1 shl 8` (`AAR:1381`) gates `postComment(itemId, ownerId, text)` (`AAR:283`), the write half of the `Community.GetCommentThread#1` family (`FFI:1174`).
- `SteamPlaytimeRepository.getAppPlaytime` — `playerPlaytime(appId)` (`AAR:510`) answers a `PlayerPlaytime` whose `present` flag is separate from its counters (`AAR:337`), behind `capability::PLAYER` (`AAR:1347`).

### What is genuinely still unavailable

- `WorkshopDetail.canPlay` — no ordinal; the details field table ends at `VIEWS=17` (`AAR:1467,1486`).
- Additional previews — only the single `PREVIEW_URL=3` text exists (`AAR:1490`), never a `previews[]` list.
- Comment date labels — a comment reports `CREATED_AT=5` / `UPDATED_AT=6` (`AAR:1497`); turning a timestamp into a label stays a product formatter.
- Batch details — there is no batch entry point; `getPublicDetails` is N single-item `openWorkshopItem` calls (`AAR:477,1754`).
- A page row's `SUBSCRIBED` (`=15`) and `FAVOURITED` (`=16`) stay details-only, while `VIEWS=17` and
  `FILE_SIZE=13` are the rows past `UPDATED_AT=10` a page row can read (`FILE_SIZE` since ABI minor 21;
  `AAR:1467,1486`). No product code reads a page row's interaction state: list screens use the collection they were opened with, and the one screen that gates on `subscriptionState`/`favoriteState` reads them from `WorkshopInteraction`, which the SDK serves from the details fields.

Served now, formerly listed here: the VOTED personal list. `WorkshopPersonalList` gained `VOTED=4` as an append-only ordinal (ADR 0024), backed by the `myvotes` selector the approved schema route already records
(`docs/schema-review-request-workshop.md` §Path A and §Decision recorded), so the app's Voted collection no longer
has to answer an empty page.

## 4. Field-level gaps inside otherwise-served methods

These do not block a method, but set an app-model value to absent/placeholder.

| App field | Gap | Evidence |
|---|---|---|
| `WorkshopSummary.author`, `authorAvatarUrl` | served through the player family: `AUTHOR=5` gives the account id (`FFI:1546`), then `openPlayerProfiles` + `PlayerProfiles.text(PERSONA_NAME/AVATAR_HASH)` gives the name and hash | `APP:core/model/WorkshopModels.kt:120,122`; `FFI:1546`; `AAR:495,968,1429` |
| `WorkshopSummary.tags` | served: `TAG_COUNT=7` still counts, and `WorkshopResult.tagText` / `WorkshopPage.tagText` copy each tag's own text (`AAR:943,1100`); no joined string is provided | `APP:core/model/WorkshopModels.kt:125`; `AAR:943,1100`; `FFI:1850,2966` |
| `WorkshopSummary.tags` / `.type` on a **personal** row | served only when the read names an App: `WorkshopPersonalRequest.appId` (`AAR:1274`) scopes the personal read, and the service omits each row's own tags and file type from an unscoped one - the device reading that left every Library row untyped (ABI minor 22) | `APP:data/steam/SteamContentSdkWorkshopRepository.kt:263`; `FFI:2062` |
| `WorkshopSummary.views` | served: `WorkshopItemField.VIEWS=17` reads the counter on a page row and on a details result (`AAR:1486`) | `APP:core/model/WorkshopModels.kt:128`; `AAR:1486`; `CORE:447` |
| `WorkshopSummary.subscriptionState` / `.favoriteState` on a **page** row | still details-only: `SUBSCRIBED=15`/`FAVOURITED=16` have no page-row meaning; a page row reads `ITEM`..`UPDATED_AT` plus `VIEWS=17` and `FILE_SIZE=13` | `AAR:1467`; `FFI:1522` |
| `WorkshopSummary.fileSizeBytes` on a **page** row | served since ABI minor 21: the summary carries the item's size, and every read this SDK issues asks the service for the metadata it travels in | `APP:core/model/WorkshopModels.kt:129`; `FFI:1522` |
| `WorkshopDetail.canPlay` | still no ordinal in the details field table | `APP:core/model/WorkshopModels.kt:141`; `AAR:1467` |
| `WorkshopDetail.previewMediaUrl` additional previews | still only the single `PREVIEW_URL=3` text exists; kSteam prefers `previews[]` | `APP:data/steam/UnifiedWorkshopDetails.kt:51`; `AAR:1490` |
| `WorkshopComment.author`, `.avatarUrl`, `.dateLabel` | `AUTHOR=3` is an account id, resolved to persona/avatar by the player family; `.dateLabel` still has no formatter | `APP:core/model/WorkshopModels.kt:149,151,155`; `FFI:1669`; `AAR:1429,1497` |
| `WorkshopComment.isCreator` | derivable app-side by comparing `authorId` with the signed-in id from `SteamSession.accountId()` (ADR 0034) | `FFI:1669`; `AAR:1232`; `APP:data/steam/UnifiedWorkshopDetails.kt:131` |
| `getPublicDetails` batch | no batch AAR call; N single-item calls replace one `GetDetails(publishedfileids=…)` | `AAR:477,1754`; `APP:data/steam/UnifiedWorkshopDetails.kt:18` |

Timestamp units: the SDK reports `created_at_unix_ms` / `updated_at_unix_ms` (`CORE:456,448`; `FFI:1613,1575`), while the app model is epoch **seconds** (`APP:data/steam/UnifiedWorkshopDetails.kt:62,132`); convert ms → s in the adapter.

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

| App `WorkshopSort` | kSteam `query_type` (`APP:core/model/WorkshopQuerySemantics.kt:179`) | SDK `WorkshopSort` (`AAR:1507`) |
|---|---|---|
| `TRENDING` | 3 | `MOST_POPULAR=6` (core's trend ranking, `FFI:622`) |
| `MOST_RECENT` | 1 | `MOST_RECENT=2` |
| `TOP_RATED` | 0 | `RELEVANCE=1` |
| `MOST_VOTES` | 11 | `TOTAL_VOTES=7` (`AAR:1516`) |
| `MOST_SUBSCRIBERS` | 9 | `MOST_SUBSCRIBED=4` |
| `FRIENDS_FAVORITES` | 4 | `FRIENDS_FAVORITED=8` (`AAR:1517`) |
| `FRIENDS_CREATED` | 5 | `FRIENDS_CREATED=9` (`AAR:1518`) |

`LAST_UPDATED=3` and `MOST_FAVORITED=5` (`AAR:1510,1512`) have no app `WorkshopSort` value.

### `AccountWorkshopQuery` → `WorkshopPersonalRequest` (`AAR:384`)

Read fields: `APP:core/model/WorkshopModels.kt:80-95`. The AAR request carries only `accountId`, `list`, `pageSize`, `pageOffset` (`AAR:384`).

| Query field | SDK parameter | Note |
|---|---|---|
| `collection` | `list` via `WorkshopPersonalList` (`AAR:1537`) | `SUBSCRIPTIONS→SUBSCRIBED=2`; `FAVORITES→FAVORITED=3`; `VOTED→VOTED=4`, appended per ADR 0024 and sent as `type="myvotes"` (`APP:data/steam/AccountCollectionPaging.kt:40`) |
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
