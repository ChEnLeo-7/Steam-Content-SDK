# ADR 0021: PICS ProductInfo Live Interoperability Gate

Status: accepted (live finding and frozen path)

## Context

Wave 1 needs a live `PicsProductInfo` round trip before App-to-Package mapping (W1-5) and the typed
content errors (W1-7) can be built on it. Six bounded live runs were made against one authorized
account under the ADR 0020 envelope. Only redacted observations were retained: EMsg numbers, message
counts, typed causes, byte counts, and shape fingerprints. No credential, token, capture, or content
is recorded here.

What the runs established, in order:

1. Request shape and Job plumbing match the pinned reference (`SteamKit2` `9c7f3c3`), so a framing or
   correlation defect in this client is not the explanation.
2. The session does not die on its own: four control rounds, two seconds apart, all succeeded over
   about 7.6 seconds, and the PICS access-token control pair `8905`/`8906` is answered on every run.
3. EMsg `766` appeared in one ProductInfo window and nowhere else; a later run had no `766` at all, so
   it is not a deterministic answer and no conclusion is drawn from it.
4. A body-carrying `8903` is never answered with `8904`: the wait ends in a read timeout on a healthy
   session, with no logoff and no typed ProductInfo response.
5. An empty-body `8903` is not answered either. The definitive run sent one empty request and waited
   through twelve unrelated session messages across five receive rounds before the channel went
   silent: no Job completion, no typed ProductInfo response, no ProductInfo page, and no logoff. The
   unmodelled messages observed in that window carried ordinary push shapes, none of them matching the
   locked response field set (`1` apps, `2` unknown_appids, `3` packages, `4` unknown_packageids,
   `5` meta_data_only, `6` response_pending, `7` http_min_size, `8` http_host).
6. The failed step after the timeout ran on a link this client had already closed, so it carries no
   independent information; this is expected behaviour, not a second finding.

The empty-request probe itself was corrected twice before its result could be trusted: a single
receive cannot tell "answered" from "unrelated push arrived first", and a three-round cap cannot tell
"Steam went silent" from "traffic kept arriving". Only the version that waits for its own Job, the
read timeout, or an explicitly reported round cap produced usable evidence.

## Decision

1. The PICS ProductInfo path stays frozen. No further live ProductInfo probing happens until the
   review below concludes.
2. "Our request body is wrong" is no longer the leading hypothesis and must not justify further edits
   to the request. An empty body and a populated body both draw silence, so body semantics cannot be
   the sole cause.
3. The remaining open question is the EMsg and service routing of PICS product info on a modern client
   connection. Resolving it requires a reviewed definition to compare against: the reviewed schema
   closure must be extended with the modern PICS service schema
   (`steam/steammessages_pics.steamclient.proto`) from the same pinned SteamTracking commit that the
   closure already uses, or the question must be resolved by an explicit owner decision that the
   legacy pair is the intended route.
4. Adding that path is an owner review decision under the ADR 0014 public-schema route. This ADR does
   not add it, does not widen the closure, and does not approve anything for release.
5. W1-5 (App-to-Package mapping), W1-7, and everything downstream of a live PICS round trip remain
   blocked behind that review. W1-2 (WSS) is unaffected and keeps its own gate.

## Consequences

- The client keeps its diagnostic value: the access-token control path, the bounded counters, the
  shape fingerprints, and the empty-request probe all remain available and are covered offline.
- The convergence board records a redacted live negative for W1-1 rather than a fabricated success, so
  later work cannot mistake an unserved path for an unimplemented one.
- The next live action on PICS is a re-run of the corrected probe only if the review changes the
  request, not a sequence of speculative EMsg or field experiments.
- The schema-closure decision is now on the critical path for two separate rows, which raises its
  priority relative to the other outstanding owner decisions.

## Non-goals

- No EMsg number, service name, or field is changed by trial and error.
- No wildcard or directory-level schema approval is requested or implied.
- No TLS verification, limit, entitlement gate, or retry bound is relaxed.
- No raw capture, credential, token, or signed URL is retained.
- No claim is made that this account or App lacks entitlement: the observations show silence, not
  refusal.
