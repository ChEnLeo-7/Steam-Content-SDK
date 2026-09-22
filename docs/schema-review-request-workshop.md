# Owner review request: Workshop schema paths

Status: **decided - options A and B applied.** The project owner first delegated option A, and on
2026-09-22 the operator delegated the remaining schema decisions to the development agent as part of the
WallHub-for-Android integration directive, so option B (the community service, needed for live Workshop
comments) is now approved as well, together with the favorite/subscription/author/personal methods that were
already inside option A's file. `legalStatus` remains `blocked`: this is a development-route decision, not a
legal or publication review. Removing either path is the same one-line change it took to add it.

## Why this decision exists

`docs/IMPLEMENTATION_TODO.md` Phase 9 asks for the Workshop services on a real account session: details,
search, comments, author, personal content, subscription, and favorite operations. Speaking to Steam's
published-file service needs the exact method names and field numbers of its protocol messages.

This repository does not guess field numbers. `docs/adr/0020` binds the project to evidence-driven
development, and `tools/schema/schema-lock.json` records which upstream schema files the development route
may depend on, one exact path at a time, with a pinned commit and a SHA-256 per file. There is no wildcard or
directory approval. Today no `workshop` or `publishedfile` path is locked, and `sc-protocol` exposes no such
method, so live typed dispatch cannot be written without this decision.

## Upstream source (already pinned by the lock)

```text
canonical repository  https://github.com/SteamTracking/Protobufs
commit                5f5b3a1ad4c12ab2be5a3e3d182a37b8a2bf6565
declared license      Unlicense (LICENSE pinned by SHA-256 in the same lock)
policyStatus          owner-approved-development-public-source
legalStatus           blocked
```

A candidate checkout of that commit is already present locally under ignored
`target/schema-inputs/candidate-tree/`, so reviewing or locking these paths requires no new network retrieval.

## Path A - the published-file service

```text
steam/steammessages_publishedfile.steamclient.proto
  bytes   28287
  sha256  2f7349b672a9bce94fd6015e9ab12fffa774e551379187212405bb2f283b9f85
  imports steammessages_base.proto                      (already locked)
          steammessages_unified_base.steamclient.proto  (already locked)
          enums_productinfo.proto                       (NEW)
```

Import closure adds exactly one file, and that file imports nothing further:

```text
steam/enums_productinfo.proto
  sha256  cd2067a2fc7842e589f264b13de27244f0d7396be7cb775ca711ed0c8903d9d6
```

Methods this repository's seam would need from the file's `PublishedFile` service:

```text
details        GetDetails
search         QueryFiles
author         GetUserFiles
personal       GetUserFiles (the account's own files; authorization is the session's)
subscription   Subscribe / Unsubscribe / CanSubscribe
vote           Vote / GetUserVoteSummary
```

The item model carries `favorited` and `lifetime_favorited` fields. The favorite question is now answered by
reading the approved file rather than assuming: the service exposes no RPC literally named "favorite", but it
does expose the exact operations WallHub for Android already uses for it - `AddAppRelationship` /
`RemoveAppRelationship` (with `relationship` selecting the favorite relation) and `GetAppRelationships` to read
the relation back, plus `AreFilesInSubscriptionList` (with `listtype`) for subscription state, and
`GetUserFiles` with `type` = `myfavorites` / `mysubscriptions` / `myvotes` for the account collection lists.
All of these are inside the already-approved file, so no additional schema path is needed for
favorite/subscription/author/personal.

## Path B - only if comments must go live

```text
steam/steammessages_community.steamclient.proto
  sha256  31badd37ceabfba0ae75455a1475fd03487c88a7d29fc0ffd99ef9d4a088e2a9
  imports steammessages_base.proto                      (already locked)
          steammessages_unified_base.steamclient.proto  (already locked)
          enums.proto                                   (already locked)
  methods GetCommentThread / GetComment / PostCommentToThread
```

It adds no new import, so it costs one locked path and nothing else.

## What approving changes, mechanically

1. `tools/schema/schema-lock.json` gains the path in `allowedSchemaPaths` and an entry in `files` with
   `role: "schema"` and the SHA-256 above. The checker refuses any `.proto` file in the input tree that is not
   declared, and refuses any import that does not resolve inside `allowedSchemaPaths`.
2. `tools/schema/generator-lock.json` gains the message list for each path, so generated Rust types stay
   deterministic and reviewable.
3. `./scripts/check-schema.sh` then enforces all of it offline.

Approval is a **development-route** decision. It does not change `legalStatus: blocked`, does not approve
publication, and does not decide fixture or content provenance. Live readings stay redacted, and synthetic
fixtures remain the default.

## Decision recorded

```text
option A  steam/steammessages_publishedfile.steamclient.proto  2f7349b672a9bce94fd6015e9ab12fffa774e551379187212405bb2f283b9f85
          steam/enums_productinfo.proto                        cd2067a2fc7842e589f264b13de27244f0d7396be7cb775ca711ed0c8903d9d6
option B  steam/steammessages_community.steamclient.proto      31badd37ceabfba0ae75455a1475fd03487c88a7d29fc0ffd99ef9d4a088e2a9
          (approved 2026-09-22; adds no new import)
```

### Decisions delegated to the development agent on 2026-09-22

The operator delegated the remaining schema decisions with the WallHub-for-Android integration directive
("schema 决策你替我做"). The agent decided:

1. **Comments - approved (option B).** WallHub for Android ships a user-visible Comments tab that reads and
   posts through `Community.GetCommentThread` / `PostCommentToThread`, and `docs/adr/0020` lists comments as a
   required WallHub capability, so the community path is locked as recorded above. Its import closure adds no
   new file.
2. **Favorite, subscription, author items, personal lists - no new path needed.** Every operation the Android
   product performs is already inside the approved `publishedfile` file: favorite via
   `AddAppRelationship` / `RemoveAppRelationship` / `GetAppRelationships`, subscription state via
   `AreFilesInSubscriptionList` and `Subscribe` / `Unsubscribe` / `CanSubscribe`, and author/personal
   collections via `GetUserFiles` (`steamid`, plus the `type` = `myfiles` / `myfavorites` / `mysubscriptions` /
   `myvotes` and `sortmethod` string selectors).
3. **Profile, persona, playtime, owned-games - deferred (no path added).** `Player.GetPlayerLinkDetails` and
   the owned-games/playtime service are outside the approved closure and outside the capability list
   `docs/adr/0020` makes binding. The Android product degrades to placeholder author labels when they are
   absent, so this is recorded as a known degradation rather than a blocker. Adding
   `steam/steammessages_player.steamclient.proto` later is one reviewed lock entry plus one explicit fetch;
   the file exists at the pinned commit (verified HTTP 200 on 2026-09-22) but is deliberately not locked now.
4. **Personal uploaded/published items (the signed-in user's own files) - deferred.** No Android client
   demand exists for an owner-upload surface; the same `GetUserFiles` selector already covers it if one is
   added later.

`tools/schema/schema-lock.json` now lists fourteen approved paths, `node tools/schema/fetch.js check-lock`
accepts the lock, and `node tools/schema/generate.js check` regenerates the committed descriptor table from
the locked files byte for byte. The generator also emits **enum members** now, from the already-approved
`steam/enums.proto`: a unit may select `enums` as well as `messages`, so a ranking or filter value such as
`EPublishedFileQueryType`'s `RankedByTextSearch` is a generated constant rather than a number copied by
hand. The generator unit covers `CPublishedFile_GetDetails_Request`,
`CPublishedFile_GetDetails_Response`, `PublishedFileDetails` and the query/subscribe/can-subscribe/vote
request and response messages; the two messages that declare no fields
(`CPublishedFile_Subscribe_Response`, `CPublishedFile_Vote_Response`) are deliberately absent, because a
descriptor table cannot record a field number that does not exist.

## Options

| Option | Consequence |
| --- | --- |
| `A` | details, search, author, personal and subscription can be implemented and live-smoked. Comments stay behind the provider seam with synthetic fixtures. |
| `A + B` | the above plus live comments. |
| `decline for now` | Phase 9 live dispatch stays blocked; the seam, rate-limit/retry policy and synthetic fixtures already delivered remain as they are, and effort goes to the schema-free items instead. |

A decision is recorded by the commit that edits the two lock files. Removing a path later is the same
one-line change, so the decision is reversible.

## Revision 2026-09-22: the player path is approved (supersedes "deferred")

Decision 3 above deferred profile, persona, playtime, and owned-games because they were outside ADR 0020's
capability list and the Android product degrades to placeholder author labels without them. The operator then
set the final objective to **complete replacement of the old backend** (ADR 0023), and under that objective the
deferral does not hold: two shipped, user-visible Android surfaces are served only by kSteam and would block its
deletion.

```text
steam/steammessages_player.steamclient.proto
  bytes   35145
  sha256  ec0674856820ffbd5929062dfc1f60c61e03714147262b5ee6d18cb23df2a96c
  imports steammessages_base.proto                      (already locked)
          steammessages_unified_base.steamclient.proto  (already locked)
          enums.proto                                   (already locked)
  used by Player.GetPlayerLinkDetails#1   author display names and avatars
          Player.GetOwnedGames#1          per-App playtime on the profile
```

Evidence for the demand, in the Android repository:

- `KSteamSessionRepository.kt:1186` calls `Player.GetPlayerLinkDetails` inside `resolveSteamProfiles`, whose
  `persona_name` result labels author taps on the home, library, and discover cards.
- `KSteamSessionRepository.kt:1886` calls `Player.GetOwnedGames` for `playtime_forever`, `playtime_2weeks`, and
  `rtime_last_played`; the profile screen renders the recorded playtime.

The revision adds exactly one locked path with no new import, so the import closure and the "no wildcard"
policy are unchanged. `legalStatus` stays `blocked`, and the same one-line reversal applies. The surface stays
deprioritized behind the download families; only its schema availability changed.
