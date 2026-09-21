# Owner review request: Workshop schema paths

Status: **decided - option A applied.** The project owner delegated this decision in session and the
development route now locks the two files of option A. Option B (the community service, needed only for live
comments) is **not** approved. `legalStatus` remains `blocked`: this is a development-route decision, not a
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

The item model carries `favorited` and `lifetime_favorited` fields; the service defines no separate favorite
RPC, so "favorite" as a WallHub operation is either a `Vote` form or a product-local list. That question is
answered by reading the file after it is approved, not by assuming now.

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
option B  not approved
```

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
