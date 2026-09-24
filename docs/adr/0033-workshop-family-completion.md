# 0033. Workshop family completion: children, tag text, views, and the comment write

- Status: Accepted
- Date: 2026-09-24
- Supersedes: nothing
- Related: ADR 0020 (live-development contract), ADR 0024 (host-facing ABI frame), ADR 0029 (Workshop
  family), ADR 0032 (player family), `docs/android-workshop-adapter-spec.md`

## Context

`docs/android-workshop-adapter-spec.md` mapped the Android contract method by method and found four
readings with no AAR entry point and four more that are served only partially. The player half became
ADR 0032. The rest are Workshop facts, and the family stops short of them in four specific places:

- The core summary already carries the item's tag list (`WorkshopSummary.tags`,
  `crates/sc-workshop/src/model.rs`), and a page row already reports its size through
  `workshop_item_field::TAG_COUNT = 7`, but there is no copy ordinal for the tag text itself. The product
  reads those tags for client-side filtering (`WorkshopQuerySemantics.kt:144`) and for the collection tag
  index, so a page whose rows report a tag count but no tags silently stops filtering.
- A collection's children are part of the same details response the family already decodes - the old path
  asks for them with `includechildren` and orders them by their `sortorder`
  (`KSteamSessionRepository.kt:1575`) - but neither the request codec nor `WorkshopDetail` carries them.
- The item's view count is displayed in the detail header (`WorkshopDetailOverview.kt:230`) and is not in
  the codec at all, so no ordinal can report it.
- The comment seam is read-only. Posting is a product action (`WorkshopDetailViewModel.kt:356`) and the
  old path writes through the community thread (`KSteamSessionRepository.kt:1871`).

None of these is a product rule. Ordering children by the number the service already attached, copying a
tag string, and reporting a counter are mechanical; the rules that stay in the product are which tags
matter, how a date reads, and what an avatar URL looks like.

## Decision

The Workshop family is completed with four additive changes and no new capability bit for the three
reads.

- **Children.** The details request gains `include_children` and the response carries the child list; the
  core result exposes the children as ordered ids, ordered by the response's own `sortorder` ascending, so
  the adapter is a pass-through. The host-facing surface is
  `sc_workshop_result_child_count` and `sc_workshop_result_child_read`, both reading the details result
  handle that already exists, so no handle kind is added.
- **Tag text.** Two copy functions complete the ordinal that already exists:
  `sc_workshop_page_tag_text_copy(page, item_index, tag_index, ...)` and
  `sc_workshop_result_tag_text_copy(result, tag_index, ...)`. The count stays where it is
  (`TAG_COUNT`), the text is caller-owned and two-pass sized, and no tag is joined into a delimiter string:
  a host that needs one string joins it itself.
- **Views.** `workshop_item_field::VIEWS = 17` is appended, backed by a real decoded field, and readable on
  a page row as well as on a details result. Appending it is what the ordinal rule already promises, and
  widening the summary half's allow-list is deliberate: a page row that cannot report views would make the
  detail header depend on which call produced the item.
- **Comment write.** `Community.PostCommentToThread#1` - the write half of the thread family the comments
  read already uses - behind `sc_workshop_post_comment(engine, item_id, owner_id, text_ptr, text_len)`. It
  is a new operation, so it takes the next free operation bit, `workshop_capability::POST_COMMENT = 1 << 8`,
  and joins `KNOWN` and `ABI_OPERATIONS` in the release that lands the call. The core's capability matrix gains the matching `PostComment` entry in the same change, because a host gates a write on `provider & abi` and an operation the provider never advertises is unreachable. A non-numeric owner id is
  `SC_STATUS_INVALID_ARGUMENT`, not a guessed account.
- The three reads need no operation bit of their own: the field reading already answers whether a value is
  present, unknown, or absent, and a host that sees `absent` for a tag string is being told the truth about
  that item rather than about the family.
- **The ranking vocabulary is completed too, because three of the app's seven sorts have no member.** The
  product's sorts map onto `EPublishedFileQueryType` as trend `3`, publication date `1`, vote `0`, votes-up
  `11`, unique subscriptions `9`, friends-favourited `4`, friends-created `5`. The family's `WorkshopSort`
  can express the first, second, third, fifth, and trend, and refuses favourites; votes-up and the two
  friends rankings do not exist as members at all, so a host asking for them today is answered with
  relevance instead of the ordering it asked for. `workshop_sort` gains `TOTAL_VOTES`, `FRIENDS_FAVORITED`,
  and `FRIENDS_CREATED` as appended members, the provider maps each to its generated `EPublishedFileQueryType`
  member, and the AAR publishes the same three constants. `MOST_FAVORITED` stays a published member that the
  provider refuses: no member names a favourites ranking, and answering with a different ordering would be
  worse than saying so.
- Personal lists and the two interactions need the **acting account**, which no app model carries and the
  AAR deliberately does not take from a credential. That reading is decided in ADR 0034: the session
  reports the signed-in account id, and the adapter stops deriving it from a stored token.
- The ABI minor moves 17 -> 18 for this change, after the session account identity of ADR 0034 took 16 -> 17,
  and the player family of ADR 0032 follows at 18 -> 19.
  The Kotlin and Node bindings move in the same change, as ADR 0024 requires.

The field numbers this rests on, read from the locked schema at the pinned commit
(`steam/steammessages_publishedfile.steamclient.proto`): the request's `includechildren` is `4` and
`includeadditionalpreviews` is `3`; the details message's `views` is `42` and `children` is `53`; and the
child record is `publishedfileid = 1`, `sortorder = 2`, `file_type = 3`. `Community.PostCommentToThread#1`
takes `steamid = 1`, `comment_thread_type = 2`, `gidfeature = 3`, `gidfeature2 = 4`, `text = 6` - note the
gap at `5`, which a hand-written codec can silently get wrong - and answers `gidcomment = 1`.

## Consequences

- The app adapter loses three of its four GAP placeholders and can fill item tags, the detail view count,
  and a collection's children from the SDK.
- Posting a comment is the family's first write that changes account-visible state on someone else's item.
  It carries the same redaction rule as every other live reading: the text and the request id are never
  logged or turned into a fixture, and the conformance tests assert on a synthetic item.
- The details response grows two fields and the codec one, all inside `PublishedFileDetails` and the
  `GetDetails` request the approved generator unit already covers
  (`docs/schema-review-request-workshop.md`), and the comment write rides the community path that the same
  review locked for the comments read, so no schema-lock change is needed for any of the four.
- Child reads are a details result operation rather than a list handle; a host that wants a whole
  collection walks the details call it already makes, exactly as the old path did.
- The summary half of the field table now has a row past `UPDATED_AT` that a page row can read. That is the
  only widening of its allow-list in this change, and it is recorded here because a host that gated on the
  old boundary should know it moved.
