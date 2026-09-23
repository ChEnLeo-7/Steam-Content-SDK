# 0029. Workshop family: negotiation before operations

- Status: Accepted
- Date: 2026-09-23
- Supersedes: nothing
- Related: ADR 0020 (live-development contract), ADR 0024 (host-facing ABI frame), ADR 0025 (session
  family), ADR 0026 (content resolution and download control), ADR 0027 (host-supplied CM proxy),
  ADR 0028 (range streaming), `docs/workshop-family-scope.md`

## Context

The Workshop scope note fixed what the product actually calls and showed that the Rust half already
exists: `sc-workshop`'s client implements details, search, author items, personal items, comments,
subscribe, and favourite with paging, capability and source degradation, and retry, and the
session-backed provider is wired.

The host-facing ABI has none of it. That leaves two ways to be dishonest, and both are worse than
being explicit: setting the coarse `WORKSHOP` capability bit before any call exists, or landing one
operation and letting a host discover the rest by failing. The frame's own precedent is the session
family, which reports a per-operation mask rather than a single yes.

## Decision

The Workshop family lands **negotiation first, then one operation at a time**, and the ABI says
exactly which state it is in.

- A session-backed engine is created with the Workshop provider attached
  (`with_session_workshop_provider`), so the family can exist without a host supplying anything extra.
- `sc_workshop_capabilities(engine, out)` returns a versioned `sc_workshop_capability_report` with
  three masks:
  - `provider` - what the installed provider advertises, taken from the core's own capability matrix
    (`CapabilityReport::supports` for each operation);
  - `abi` - what this ABI release can actually call;
  - `known` - every operation ordinal this release defines.
  Operation ordinals are append-only, one bit each: details, search, author items, personal items,
  comments, set subscribed, set favourited.
- A host gates on `provider & abi`. Whatever a later release implements starts working for a host that
  already reads the masks, and a host never has to guess which half of a screen is served.
- The coarse `WORKSHOP` capability bit stays **unset** while `abi` is zero: the negotiation call is
  reachable, but no family promise is made until an operation call exists.
- An engine without a Workshop provider reports `SC_STATUS_UNSUPPORTED` rather than an empty report,
  which is the same rule the session and download families follow.
- Kotlin binding: the negotiation call and both mutations are bound now that there is something to call
  (`workshopCapabilities`, `setSubscribed`, `setFavorited`), and the isolated device harness reads the
  report on hardware.

## The read operations' contract

The first operation to land is `details`, and it fixes the shape every later read follows, because the
core's own model is richer than a bare struct and the ABI must not flatten it:

- **Presence is a field, not a missing value.** `sc-workshop` reports every field as
  `Field<T> = Value | Unknown | Unsupported | Denied`, and each state carries the source that reported
  it (plus the capability or authorization requirement for the last two). The ABI maps each field to
  one `sc_workshop_field` triple: `state` ordinal, `source` ordinal, and `detail` - the capability
  ordinal when the state is `Unsupported`, the authorization ordinal when it is `Denied`, zero
  otherwise. A host therefore renders "this is unknown" differently from "this provider cannot answer
  it" and from "you are not signed in", which is exactly what the product's screens already do.
- **Text is two-pass, caller-owned.** `sc_workshop_details` fills the item struct, including each text
  field's length; the host then copies one field at a time with
  `sc_workshop_text_copy(engine, field_ordinal, buffer, capacity, out_length)`, which follows the
  frame's existing two-pass rule and never allocates on the host's behalf. Field ordinals are
  append-only, so a struct that grows keeps its old meanings.
- **Reads are one request struct per operation** carrying only what a host knows (item id, query text,
  tags, sort ordinal, page cursor, page size), versioned by `struct_size`, and they return a source
  ordinal for the response as a whole so a host can show that a page came from a fallback.
- **Pages are sized, then read.** `sc_workshop_page_size` reports the item count and the byte size a
  page needs; `sc_workshop_page_read` writes at most that many summaries into caller memory. A host
  that only needs a count never allocates a page.
- **Writes return the new state**, so `sc_workshop_set_subscribed` answers with the resulting
  subscribed state rather than a boolean success, and a failure is a typed status rather than a silent
  `false`.
- **`details`' field table**, so the first implementation is mechanical. Every row becomes one
  `sc_workshop_field` plus its value, in this order, and the order is append-only:

  | Field | Value type | Core source |
  | --- | --- | --- |
  | `app_id` | `uint64` | `WorkshopSummary::app_id` |
  | `content_type` | `uint32` (content-type ordinal) | `WorkshopSummary::content_type` |
  | `title` | text (copy ordinal `TITLE`) | `WorkshopSummary::title` |
  | `author_id` | `uint64` | `WorkshopSummary::author_id` |
  | `preview_url` | text (copy ordinal `PREVIEW_URL`) | `WorkshopSummary::preview_url` |
  | `tags` | `uint32` count | `WorkshopSummary::tags` |
  | `subscriptions` | `uint64` | `WorkshopSummary::subscriptions` |
  | `favorites` | `uint64` | `WorkshopSummary::favorites` |
  | `updated_at_unix_ms` | `uint64` | `WorkshopSummary::updated_at_unix_ms` |
  | `description` | text (copy ordinal `DESCRIPTION`) | `WorkshopDetail::description` |
  | `created_at_unix_ms` | `uint64` | `WorkshopDetail::created_at_unix_ms` |
  | `file_size` | `uint64` | `WorkshopDetail::file_size` |
  | `visibility` | `uint32` (visibility ordinal) | `WorkshopDetail::visibility` |
  | `subscribed` | `uint32` (0/1) | `WorkshopDetail::interaction::subscribed` |
  | `favorited` | `uint32` (0/1) | `WorkshopDetail::interaction::favorited` |

  The field ordinals are part of the append-only space and are fixed here before the first read uses
  them, so the module is data rather than a later decision: `1` item, `2` app, `3` content type,
  `4` title, `5` author, `6` preview URL, `7` tag count, `8` subscriptions, `9` favourites,
  `10` updated at, `11` description, `12` created at, `13` file size, `14` visibility,
  `15` subscribed, `16` favourited. `TITLE`, `DESCRIPTION`, and `PREVIEW_URL` are the ordinals that also
  support text copy, in the same numbering.
  The fields are read through an **accessor**, not through one wide struct:
  `sc_workshop_details(engine, item_id, out_result)` resolves the item once and returns a result handle;
  `sc_workshop_field_read(result, field_ordinal, out)` fills one versioned
  `sc_workshop_field_value { state, source, detail, value, length }`; `sc_workshop_text_copy(result,
  field_ordinal, buffer, capacity, out_length)` copies one text field, two-pass; and
  `sc_workshop_result_release(result)` retires the handle. That keeps the struct small, lets a later
  field be added as one ordinal plus one match arm instead of growing every caller's struct, and gives
  the pages that follow one place to read a summary from. It also means an unavailable field is a
  reading a host can make for one field at a time rather than a struct that half-fills.
- Tag text is deliberately a count at first: a host renders the count immediately and the strings follow
  the same two-pass copy once a screen asks for them, rather than the family carrying a nested page
  before anything consumes it.
- **Order of landing**, amended: the two mutations landed first, because they are the smallest honest
  operation on this surface - one request struct, one confirmed state back, no paging, no `Field<T>`
  vocabulary, no text buffer - and they let the negotiation call advertise a non-empty `abi` while the
  read mapping is written against the contract above. `details` follows (one item, no paging), then
  `search` (paging plus the query vocabulary), then `author_items` and `personal_items` (the same page
  shape with different requests), then `comments`. Each one adds its ordinal to `known`, moves it into
  `abi`, and adds its row to this ADR's evidence list.
- **Mutations answer with the confirmed state**, and `account_id` in the request is the acting account -
  an identifier the host already knows, never a credential - which keeps the write surface inside the
  secret boundary.

## Consequences

- The provider is wired now, so the first operation slice is purely additive: implement the call, add
  its bit to `ABI_OPERATIONS`, and both the capability answer and the host's gate follow.
- The family cannot be "half promised": `known` grows only with the vocabulary, `abi` only with real
  calls, and `provider` is whatever the session actually reports (which on a degraded provider may be
  less than everything).
- The ABI minor becomes 7 and the preview AAR 0.1.10, because a symbol and the engine's provider
  wiring changed.
- The scope note's order of work still holds: reads first (details, search, author, personal, comments),
  writes second, Android adapter per screen after that.

## Evidence Required

1. FFI tests (done): an engine without a provider reports `SC_STATUS_UNSUPPORTED` and writes nothing, a
   short struct and a null output are caller errors, and the call is reachable without the family bit.
2. C ABI conformance (done): the report's layout offsets, the symbol allowlist entry, and the C-name
   rule (a typedef and a function cannot share one identifier, so the struct is
   `sc_workshop_capability_report`).
3. The mutations are landed (done): request and output are validated before the provider is consulted, a
   provider-less engine reports `SC_STATUS_UNSUPPORTED`, a refused mutation is a typed failure rather than
   a `false`, and the negotiation call now advertises exactly those two operations in `abi`. C
   conformance covers both structs' layouts and both new symbols. ABI minor 8, preview AAR 0.1.12.
4. Device evidence for the negotiation call (done): the isolated AAR harness, rebuilt from current
   sources, reports `SC_ANDROID_WORKSHOP_CAPABILITIES provider=0x23 abi=0x60 known=0x7f` on the test
   device - every ordinal defined, exactly the two mutations implemented, and a session-backed provider
   that advertises details, search, and subscribe, so the three masks are demonstrably independent
   readings rather than constants.
5. `details` is landed (done): `sc_workshop_details` resolves one item into a result handle, and
   `sc_workshop_field_read` / `sc_workshop_text_copy` / `sc_workshop_result_release` read it field by
   field. `abi` now advertises `DETAILS | SET_SUBSCRIBED | SET_FAVORITED`, so a host gating on
   `provider & abi` sees the reads begin to arrive. Three interpretations the ADR left open are now
   decided and must not drift: ordinal 1 is the identity the resolution already matched (not a
   `Field<T>` in the core); text copy follows the frame's measure-pass convention, so a zero-capacity
   call answers `INVALID_ARGUMENT` with the length and a short buffer is never a silent truncation; and
   `VisibilityFilter::Any` is a filter, not a reported visibility, so a present `Any` is `UNKNOWN`
   rather than an invented ordinal. A result handle dies with its engine as well as on release.
   Offline coverage is 41 FFI tests (all 16 ordinals, the four states, text copy, argument validation);
   the provider-backed success path is covered where a provider is constructible, in `sc-content`.
6. Per-operation evidence as each operation lands: a typed request/response pair, a source ordinal, and
   the matching bit moved from `known` into `abi`. The first is `details`, whose evidence must include
   the four presence states as distinct readings and a text field read through the two-pass copy.
4. Live parity per screen family against the current backend, as the goal requires.
