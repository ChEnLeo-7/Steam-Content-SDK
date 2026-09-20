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
3. The remaining open question is why a modern client connection is not answered on the only PICS
   route this snapshot defines. It must be resolved from reviewed facts or reference behaviour, not by
   probing or field experiments.
4. One narrow provenance addition is justified and available: `steam/enums_clientserver.proto`
   (57429 bytes, SHA-256 `adb589372df0119fe5abf1c36e674840a584206d6e4ba0e6df598c182e1f3d0c`) carries
   the authoritative `k_EMsgPICSBase = 8900` through `k_EMsgClientPICSPrivateBetaResponse = 8908`
   numbering, so the PICS EMsg values can come from reviewed provenance instead of hardcoded
   constants. Adding it is an owner review decision under the ADR 0014 route; this ADR does not add
   it and does not widen the closure.
5. W1-5 (App-to-Package mapping), W1-7, and everything downstream of a live PICS round trip remain
   blocked. W1-2 (WSS) is unaffected and keeps its own gate.

### Correction: the proposed PICS service schema does not exist

The first revision of this ADR followed the owner's approval to add
`steam/steammessages_pics.steamclient.proto` from the pinned commit. That path was an assumption, and
it is wrong. Verification against the pinned commit
`5f5b3a1ad4c12ab2be5a3e3d182a37b8a2bf6565` showed:

- A direct fetch of that path returns HTTP `404`.
- The commit contains 526 blobs, of which 114 are under `steam/`; **none** matches `pics` as a file
  name, and the upstream default branch (`d35adb23d7d48ad9673261f9572b60d1bfe06c12`) also contains no
  PICS schema file.
- Every PICS definition in the snapshot is the legacy client set: EMsg numbering `8900`-`8908` in
  `steam/enums_clientserver.proto` and the message bodies in
  `steam/steammessages_clientserver_appinfo.proto`, which the closure already locks.
- No client-facing service in the snapshot returns App, Package, or Depot metadata:
  `steammessages_contentsystem.steamclient.proto` covers CDN and depot-patch lookups only, and the
  remaining matches are partner, builder, or store methods.

So "the EMsg is wrong and a modern service route exists" is **not supported by the pinned schema**,
and the specific closure extension this ADR originally requested is impossible. The corrected
decision is item 3 above: the open question is why the legacy pair is silent, and the only available
narrow schema addition is `steam/enums_clientserver.proto` for EMsg provenance. The hash above was
obtained by the same fetch route as the locked files, and it cross-checks: the same extraction
reproduced the already-locked `steam/steammessages_clientserver_appinfo.proto` as
`493713f7e293fcab7deffdd3d9a0a4bbea964b1d34f9901c9f4facd0ff0d9121`, matching the lock exactly.
Nothing was written to `tools/schema/schema-lock.json`, and no fetched byte was committed.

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
- No additional SteamTracking commit is pinned: the closure keeps the single commit it already
  records.
