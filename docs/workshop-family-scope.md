# Workshop family: the surface the old backend actually serves

This note fixes the scope of the Workshop capability family (CD5). The goal states the rule: the scope
is *everything the current backend serves today*, so that after the family lands the old code can be
deleted rather than kept alive for one forgotten screen. This is the inventory, taken from the product
source rather than from the SDK's existing API, and the ABI shape follows from it.

## What the product asks for

The Android product reaches Steam's Workshop through kSteam, and every call it makes is one of these:

| Product surface | What it needs | Where it is used |
| --- | --- | --- |
| Browse / home feed | a paged list of items for a query: text, tags, sort, trend window, app filter | home and discover feeds, collection resolution |
| Item detail | one item's fields: title, description, preview/media URLs, tags, statistics, author, time, visibility, subscription state | detail screen, download confirmation |
| Author items | a paged list of one author's published items | profile screen |
| Personal items | a paged list of the signed-in account's own items (published, subscribed, favourited) | library and "my items" views |
| Comments | a paged list of an item's comments | item detail |
| Subscribe | set or clear a subscription for an item | detail screen, library actions |
| Favourite | set or clear a favourite for an item | detail screen, library actions |
| Resolve for download | the app/depot a Workshop item downloads from | download start |
| Item search by text | the same query surface with a text term | search field |

Details, search, author items, personal items, and comments are **reads with paging**; subscribe and
favourite are **writes**; resolve is a **content** operation that already belongs to the resolution
family (ADR 0026).

## What the SDK already has

`sc-workshop`'s `WorkshopClient` already implements exactly this set:
`details`, `search`, `author_items`, `personal_items`, `comments`, `set_subscribed`, `set_favorited`,
with `PageRequest`/`WorkshopPage<T>` paging, `CapabilityReport`/`SourceReport` degradation reporting,
and retry. `sc-content` wires it to a live session through `SessionWorkshopProvider`, and the live
harness has exercised details, search, author items, and the smoke path.

So the family's Rust half exists; what is missing is the **host-facing ABI**, exactly as the session,
download, and range families each needed.

## The ABI shape this implies

The frame's existing rules decide almost everything:

- One **request struct per operation**, versioned by `struct_size`, carrying only what a host knows:
  query text, tags, sort ordinal, page cursor, page size, app filter, item id, account id.
- Pages come back as **caller-owned buffers with a two-pass sizing call**, because a page is a list and
  the frame has no host callbacks (`sc_workshop_page_size`, then `sc_workshop_page_read`).
- Item fields are read as **versioned structs** (`sc_workshop_item`, `sc_workshop_item_detail`) with
  append-only growth; a host that only needs summaries reads the summary struct.
- Writes return the **new state** (`sc_workshop_set_subscribed` returns subscribed/not) so a host never
  guesses, and they are typed failures rather than booleans.
- Degradation is **reported, not hidden**: the capability and source reports the core already produces
  become part of the engine's Workshop capability answer and of a per-call source ordinal, because the
  product shows the user when a result came from a fallback.
- Redaction: no Steam ID beyond the ones the host supplied, no URLs the host did not ask for, no
  comment text in any diagnostic, and no Workshop token in any status string.
- The family bit is `WORKSHOP` (1 << 6), set only when the engine actually has a Workshop provider,
  which today means a session-backed one.

## What "done" means for deletion

The Android transfer/HTTP path for Workshop can be deleted when:

1. every row in the table above is served through the ABI,
2. the product's own screens read from the SDK and not from kSteam for those operations, and
3. a device run shows the same items for the same queries and the same item fields for the same ids as
   the current backend.

Point 3 is the parity evidence the goal requires; points 1 and 2 are the implementation.

## Order of work

1. Read family first (details, search, author, personal, comments) because every screen depends on it
   and it is read-only, so a partial landing is safe.
2. Writes second (subscribe, favourite), each returning the new state.
3. Then the Android adapter swaps its repository calls over, one screen family at a time, and the
   comparison runs per screen family rather than in one large change.
