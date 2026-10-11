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
- **Pages are sized, then read.** `sc_workshop_page_size` reports the item count a resolved page holds; each
  item is then read one field at a time with `sc_workshop_page_field_read` and `sc_workshop_page_text_copy`,
  through the same `ScWorkshopFieldValue` shape and the same two-pass copy the item accessor uses. That keeps
  a page from being a second, wider flattening of the core's per-field presence states, and it means a host
  that only needs a count never allocates a page at all.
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
  `15` subscribed, `16` favourited. Later additive rows keep all of those meanings: `17` views (ADR 0033)
  and `18` content manifest, the item's own `WorkshopDetail::content_manifest` identity. The latter is
  detail-only, SDK-produced from the resolved details response, and never caller-supplied. A missing manifest
  keeps the field's unavailable state rather than becoming zero. `TITLE`, `DESCRIPTION`, and `PREVIEW_URL`
  are the ordinals that also support text copy, in the same numbering.
  A page item is a `WorkshopSummary`, so the rows `1` through `10` are also the **page summary field**
  space: `sc_workshop_page_field_read` and `sc_workshop_page_text_copy` reuse those numbers rather than
  opening a parallel numbering. The detail-only rows (`11`, `12`, `14` through `16`, and appended `18`) have
  no meaning for a page item and are refused as a caller error. The page copy ordinals are `TITLE` and
  `PREVIEW_URL`; `DESCRIPTION` is
  one of the detail-only rows.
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
- **A request carries vocabulary, so the vocabulary is an ordinal space too.** `search` is the first
  operation whose request is more than an identity, and the numbers a host sends are as much a contract as
  the numbers it reads. Three request spaces are published here, one-based and contiguous except where a
  zero is itself a meaning, and append-only from this release:
  - **Sort** (`SC_WORKSHOP_SORT_*`, `workshop_sort`): `RELEVANCE` `1`, `MOST_RECENT` `2`, `LAST_UPDATED` `3`,
    `MOST_SUBSCRIBED` `4`, `MOST_FAVORITED` `5`, `MOST_POPULAR` `6`. There is no zero, because a request
    must name an ordering; a zero sort is a caller error.
  - **Trend window** (`SC_WORKSHOP_TREND_*`, `workshop_trend_window`): `DEFAULT` `0`, then `DAY` `1`,
    `WEEK` `2`, `MONTH` `3`, `YEAR` `4`, `ALL_TIME` `5`. Zero is a real meaning - the provider's own default
    for the requested ranking - which is why this is the one request space whose first number is zero. The
    product's browse surface carries a window, but the core's `WorkshopQuery` has no window field, so this
    release accepts only `DEFAULT` and refuses a window it cannot still be holding with
    `SC_STATUS_UNSUPPORTED` rather than answering a different query.
  - **Content-type filter**: the request array carries the same content-type ordinals a field read reports
    (`workshop_content_type`, `1` through `9`), because a host filtering by content type and a host reading
    one back must not have to translate between two numberings. An empty array means "no restriction".
  Operation ordinals stay where the negotiation call put them, and the page field ordinals are the item
  table's own numbers; no new field numbering is opened for a page.
- **`author_items` and `personal_items` are the same page with a different request**, and they add one more
  request space. `author_items` carries the author's account id, a page cursor and size, and the same
  content-type filter array `search` publishes; `personal_items` carries the acting account (which is both the
  list's owner and the account the read is authorized as, so the ABI cannot answer for an account the host did
  not authorize), a page cursor and size, and a **personal list** ordinal:
  `SC_WORKSHOP_PERSONAL_PUBLISHED` `1`, `SUBSCRIBED` `2`, `FAVORITED` `3` (`workshop_personal_list`). This
  space is one-based, contiguous, and append-only, and it is request vocabulary like the sort and
  content-type spaces, so a later collection takes the next number. Neither request carries an ordering: the
  product's profile and library screens show the provider's own default order, and the core's default
  (`Relevance`) is what the SDK asks for rather than a ranking the host never sent. A page resolved by either
  read is read through the same calls `search` established - `sc_workshop_page_size`,
  `sc_workshop_page_field_read`, `sc_workshop_page_text_copy`, `sc_workshop_page_state`,
  `sc_workshop_page_release` - so there is no second page shape and no second set of field ordinals.
- **`comments` is one item's comment list as a page, and it opens two more ordinal spaces.** The request
  carries the item whose detail screen is open, the page cursor and size, and a **comment sort** ordinal:
  `SC_WORKSHOP_COMMENT_SORT_OLDEST_FIRST` `1`, `NEWEST_FIRST` `2` (`workshop_comment_sort`). That space is
  one-based, contiguous, and append-only, and it is separate from `workshop_sort` because a comment list is
  ordered by time and the core's `CommentSort` carries exactly these two states; an ordinal this release cannot
  carry is a caller error rather than a substituted ordering, because a page returned in an order the host did
  not send answers a different question. A comment is not a `WorkshopSummary`, so it does not reuse
  `workshop_item_field`: `workshop_comment_field` is a second read space, one-based, contiguous, and
  append-only, fixed here as `1` id, `2` item, `3` author, `4` body, `5` created at, `6` updated at - the order
  `WorkshopComment` declares and the "paged list of an item's comments" the scope note names. The body is the
  only text field, and it is copied with a `workshop_comment_field` ordinal in that same numbering rather than
  through a second copy space, because one text field does not need one. A comment page is registered in the
  same page table as every other page, so `sc_workshop_page_size`, `sc_workshop_page_state`, and
  `sc_workshop_page_release` read and retire it unchanged; `sc_workshop_page_comment_field_read` and
  `sc_workshop_page_comment_text_copy` read its items, and each page kind's field readers refuse the other's
  page as a caller error rather than answering a space whose numbers mean something else. Comments take no
  authorization of their own - the core's `comments` call takes only the item - so the request carries no
  account and the SDK does not invent one.
- **Order of landing**, amended: the two mutations landed first, because they are the smallest honest
  operation on this surface - one request struct, one confirmed state back, no paging, no `Field<T>`
  vocabulary, no text buffer - and they let the negotiation call advertise a non-empty `abi` while the
  read mapping is written against the contract above. `details` follows (one item, no paging), then
  `search` (paging plus the query vocabulary), then `author_items` and `personal_items` (the same page
  shape with different requests), then `comments`. Each one adds its ordinal to `known`, moves it into
  `abi`, and adds its row to this ADR's evidence list; with `comments` every read the scope note names has
  landed, so `abi` and `known` are now equal. Any later operation extends both again.
- **Mutations answer with the confirmed state**, and `account_id` in the request is the acting account -
  an identifier the host already knows, never a credential - which keeps the write surface inside the
  secret boundary.

## Consequences

- The provider is wired now, so the first operation slice is purely additive: implement the call, add
  its bit to `ABI_OPERATIONS`, and both the capability answer and the host's gate follow.
- The family cannot be "half promised": `known` grows only with the vocabulary, `abi` only with real
  calls, and `provider` is whatever the session actually reports (which on a degraded provider may be
  less than everything).
- The ABI minor became 7 and the preview AAR 0.1.10 when the first slice landed, because a symbol and the
  engine's provider wiring changed; each operation has bumped it once since. `search` takes it to 10, the
  two paged reads after it take it to 11, and `comments` takes it to 12.
- The scope note's order of work still holds: reads first (details, search, author, personal, comments),
  writes second, Android adapter per screen after that. The read half is complete as of `comments`, so the
  remaining work is the adapter and the per-screen live parity evidence, not another read.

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
   Offline coverage was 41 FFI tests at that point (all 16 ordinals, the four states, text copy, argument
   validation); the provider-backed success path is covered where a provider is constructible, in
   `sc-content`.
6. Per-operation evidence as each operation lands: a typed request/response pair, a source ordinal, and
   the matching bit moved from `known` into `abi`. The first is `details`, whose evidence must include
   the four presence states as distinct readings and a text field read through the two-pass copy.
7. `search` is landed (done): `sc_workshop_search` resolves one page into a page handle, and
   `sc_workshop_page_size` / `sc_workshop_page_field_read` / `sc_workshop_page_text_copy` /
   `sc_workshop_page_release` read it item by item and field by field, through the same four-state mapping
   the details operation uses; `sc_workshop_page_state` reads the page's own source, next cursor, and total,
   which is what the response-source ordinal and the sized-paging rule need and what the field accessor
   deliberately does not carry. `abi` now advertises
   `DETAILS | SEARCH | SET_SUBSCRIBED | SET_FAVORITED`. Four things are decided here and must not drift:
   the three request vocabularies are append-only with the numbers above and a trend window other than
   `DEFAULT` is refused rather than ignored; an item index outside the page's count and a detail-only field
   ordinal are both caller errors; page handles die with their engine exactly as result handles do; and a
   page's own source is the fallback for a field whose core value named no source of its own, while a cursor
   or total a provider reports beyond `u32` is clamped rather than wrapped. C conformance covers the three
   new structs' layouts and the six new symbols. ABI minor 10. Offline coverage is 50 FFI
   tests: the request vocabulary and every validation refusal, and a synthetic page of two summaries read
   field by field, including a text copy and the page's own state.
8. `author_items` and `personal_items` are landed (done): `sc_workshop_author_items` and
   `sc_workshop_personal_items` each resolve one page into a page handle through the same resolver `search`
   uses, and the four shared page reads are unchanged, so a page from either new request is read item by item
   and field by field exactly as a search page is. `abi` now advertises
   `DETAILS | SEARCH | AUTHOR_ITEMS | PERSONAL_ITEMS | SET_SUBSCRIBED | SET_FAVORITED`. Four things are
   decided here and must not drift: the personal-list ordinal space is the three numbers above and an
   undefined one is a caller error rather than a fallback to published items; `personal_items` fills the
   account on both the authorization and the query from the request's single `account_id`, so it cannot answer
   for an account the host did not authorize; neither request carries an ordering and both ask the core for
   its default; and the author request's content-type filter is the same ordinal space a field read reports.
   C conformance covers the two new structs' layouts and the two new symbols. ABI minor 11. Offline coverage
   is 54 FFI tests: the request validation and refusals for both operations, and a synthetic page read
   through the shared page readers.
9. `comments` is landed (done): `sc_workshop_comments` resolves one item's comment page into the same page
   handle every other paged read uses, and `sc_workshop_page_comment_field_read` /
   `sc_workshop_page_comment_text_copy` read it comment by comment and field by field through the shared
   four-state mapping, while `sc_workshop_page_size` / `sc_workshop_page_state` /
   `sc_workshop_page_release` are unchanged and a comment page dies with its engine exactly as a summary page
   does. `abi` now advertises `DETAILS | SEARCH | AUTHOR_ITEMS | PERSONAL_ITEMS | COMMENTS | SET_SUBSCRIBED |
   SET_FAVORITED`, which is every ordinal `known` defines, so `abi == known` and the read surface the scope
   note names is complete. Four things are decided here and must not drift: the comment-sort and
   comment-field spaces are the numbers above and an undefined ordinal in either is a caller error, with a
   sort this release cannot carry refused rather than substituted; a comment's `id` and `item_id` are
   identities the core does not wrap in a `Field`, so they report the response's own source as the summary
   identity does, while `author`, `body`, `created_at`, and `updated_at` keep the core's four presence
   states; the body is the only text ordinal, a defined scalar ordinal reads as an absent field rather than
   an error, and an ordinal outside the space is a caller error; and a comment page and a summary page each
   refuse the other's field readers, because their ordinal spaces mean different things. C conformance covers
   the new struct's layout offsets, the new symbols, and the two new ordinal spaces. ABI minor 12. Offline
   coverage is 58 FFI tests: the request validation and refusals, and a synthetic page of two comments read
   field by field including a body text copy.
10. Live parity per screen family against the current backend, as the goal requires.
11. The App scope is landed (done in the ABI; the device reading is still outstanding): a Workshop item is
    addressed within an App, and the device run showed what a read that names none answers - a personal page
    whose rows carry no tags and no file type, so the product cannot type a row or offer its play action, and a
    details read that came back without the item at all. Two additive changes close it.
    `sc_workshop_details_in_app` resolves one item with the App named, sharing its body with the unscoped
    `sc_workshop_details` so both answer the same handle, field ordinals, and refusals; and the personal
    request's spare word now carries the App the read is scoped to, so the filter the seam asks with is
    `Some(app)` rather than none. Three things are decided here and must not drift: the scoped entry point
    refuses a zero App instead of falling back to the unscoped question, because that question already has its
    own symbol; naming an App does not make this a new operation, so no capability bit moved and `abi` is
    unchanged; and zero in the personal request's App word is exactly the question a caller asked before the
    field existed, because the spare word it reuses was always zero. C conformance covers the new symbol and the
    unchanged personal-struct layout (the field is a rename of the spare word, so every offset holds), and the
    two Rust tests record the App each read asks for. ABI minor 22.
