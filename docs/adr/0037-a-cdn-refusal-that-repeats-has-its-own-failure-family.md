# ADR 0037: A CDN refusal that repeats has its own failure family

- Status: Accepted
- Date: 2026-09-29
- Supersedes: nothing (it narrows a mapping inside ADR 0022's failure vocabulary)
- Related: ADR 0022 (chunk content primitives in the C ABI), ADR 0024 (host-facing ABI frame), ADR 0025
  (session family)

## Context

`DownloadError` has carried two source failures since the retry policy was split: `Source(String)` for a fetch
that can clear, and `SourcePermanent(String)` for one the service already answered. Both were published to the
host as `ErrorCode::CdnUnavailable`, whose default advice is `AfterDelay { delay_ms: 1_000 }` and whose task
ordinal is `NETWORK`.

The split therefore existed in the engine and disappeared at the boundary. A device reading showed what that
costs: a download whose every candidate refused the request ended with
`chunk source refused the request: CDN candidate cdn-0-https returned HTTP status 302` and was reported to the
host as `(network)`, which is both the wrong family (nothing about the connection failed) and the wrong advice
(the host is told to retry in a second what the source has already refused). A test pinned the old behaviour
on purpose, asserting `CdnUnavailable` for a permanent failure.

## Decision

`ErrorCode` gains `CdnRefused`, appended after `InternalError` so no existing value moves, with
`as_str() == "cdn_refused"` and `default_retry_advice() == RetryAdvice::Never`.

- `DownloadError::SourcePermanent` maps to `CdnRefused`.
- `DownloadError::Source` and `DownloadError::MissingChunk` keep `CdnUnavailable`: a chunk a node does not
  have, and a fetch that failed, are both worth another candidate or another pass.
- The task family gains `task_failure::CDN_REFUSED = 8`, appended after the seven published values, and the
  Kotlin binding gains the matching constant; the ordinal-pinning test in `sc-content-ffi` covers all eight.

## Consequences

- A host can now tell "the connection failed" from "the service refused", which is the difference between
  retrying and telling the user. The application renders the new ordinal and stops showing a permanent refusal
  as a network problem.
- The public failure vocabulary grows by one value; the seven existing task ordinals and every existing
  `ErrorCode` keep their published names, and the append-only rule (ADR 0022/0024) is respected.
- A host built against an older ABI reads ordinal 8 as unknown rather than as a wrong family, which is the
  behaviour the append-only rule is for.

## Alternatives considered

- **Map `SourcePermanent` to `DepotAccessDenied`.** No ABI growth, but it answers an entitlement question the
  host never asked: a 404 or a redirect from a CDN node is not "this account may not have this depot".
- **Map it to `InternalError`.** Honest about being unclassified and useless to a host deciding what to show.
- **Leave the collapse and document it.** That is the status quo this ADR exists to end: the engine already
  made the distinction, and discarding it at the boundary is what made two device failures read alike.
