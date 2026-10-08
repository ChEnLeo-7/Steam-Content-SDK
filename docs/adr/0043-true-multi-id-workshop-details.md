# 0043. True multi-ID Workshop details

- Status: Accepted
- Date: 2026-09-25
- Related: ADR 0008 (C ABI versioning), ADR 0024 (host-facing ABI frame), ADR 0029 (Workshop family)

## Context

The Workshop family exposed only one-item details calls even though Steam's published-file details Unified
Message accepts repeated identities. A caller needing a row set therefore caused one provider/session call per
identity, could not preserve a partial service answer as data, and had to correlate responses itself.

## Decision

Add a bounded multi-ID details operation at the existing Workshop seam.

- The request accepts 1 through 16 non-zero Workshop identities. Sixteen is the existing authenticated
  published-file request bound; empty, zero, or larger input is rejected before provider work.
- `SessionWorkshopProvider::details_many` makes exactly one `published_file_details` call containing the complete
  input slice. It indexes the service response by identity and emits exactly one result per input position in
  stable input order. Duplicate inputs retain duplicate output positions.
- A transport/request failure fails the operation. Missing and item-level refused responses are per-item errors,
  so successful siblings remain usable. Details-many does not perform the two per-item interaction enrichment
  calls; it represents the facts returned by that one details UM response.
- ABI minor 34 appends `sc_workshop_details_many` and `sc_workshop_details_result`. Each successful slot contains
  an ordinary existing Workshop result handle; failed slots contain a stable status, optional service result,
  and zero handle. Existing result field/text/child/tag/release calls are reused; no handle kind or registry is
  added. ABI minor 35 appends `sc_workshop_details_many_in_app`, which supplies one non-zero App identity to the
  same bounded operation; the original unscoped symbol remains unchanged.
- JNI flattens each slot into five longs. Kotlin exposes `openWorkshopItems(LongArray, appId = 0)` and a
  per-position `WorkshopDetailsEntry`, preserving partial results and normal `WorkshopResult` ownership. A
  positive App selects the scoped symbol; zero preserves the original unscoped path.

## Consequences

One host call and one provider/session UM call serve a bounded identity set. Input order, duplicates, and partial
item failures are explicit contracts. Existing single-item calls and layouts are unchanged, while the public
symbol baseline, C layout/runtime conformance, Kotlin bindings, and AAR validation advance through ABI minor 35.
