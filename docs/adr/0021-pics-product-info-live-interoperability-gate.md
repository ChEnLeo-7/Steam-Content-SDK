# ADR 0021: PICS ProductInfo Live Interoperability Gate

Status: closed (root cause fixed; live confirmation passed on an authorized session)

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

1. The live ProductInfo runs are re-read under the reference request contract below. "The EMsg is
   not served" is **withdrawn** as a conclusion: the one request variant the reference actually sends
   had never been sent by this client.
2. The leading explanation is now a defect in this client's diagnostic path, not remote silence: the
   diagnostic product-info steps sent `access_token = 0`.
3. A reference behavior audit, permitted by ADR 0002 and the engineering rules, established the
   contract. It read only source, at pinned commit
   `9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4`, and copied nothing into this repository:
   - `SteamApps.PICSGetProductInfo` takes `PICSRequest` values whose `AccessToken` it writes into
     `appinfo.access_token` / `packageinfo.access_token`. The token is an input the caller must have
     obtained first; `PICSGetAccessTokens` is a separate call (EMsg `8905`/`8906`).
   - It sets `only_public_obsolete = false` and `meta_data_only = metaDataOnly`, matching this client.
   - It is a standalone call: `PICSGetChangesSince` (`8901`/`8902`) is **not** a prerequisite.
   - It never sends an entry-less request: there is always at least one App or Package.
4. Local defect: `diagnose_product_info_step` called `get_pics_public_product_info(app_id)`, which
   sends a request with no token, so every live `8903` sent by `pics-diagnose` and every future run of
   the empty-request probe carried `access_token = 0`. The `content` mode does fetch the token and
   pass it when non-zero, but no live `content` run was ever recorded.
5. `pics-emesg-probe` is retired for this question. An entry-less request cannot separate "not served"
   from "nothing to answer", which is exactly the ambiguity its negative was read as resolving.
6. Fix applied: `diagnose_product_info_step` now obtains the App's PICS access token first and passes
   it into the entry, falling back to a token-free request only when Steam grants no non-zero token.
   Each diagnosis step reports `app_entry_carried_access`, so a live line states which variant it sent.
7. The remaining action is a live run of the corrected `pics-diagnose` (and `content`) to see whether a
   token-carrying `8903` is answered with `8904`. W1-5, W1-7, and downstream rows stay blocked until
   that evidence exists; W1-2 (WSS) is unaffected.
8. One narrow provenance addition stays available and approved:
   `steam/enums_clientserver.proto` (57429 bytes, SHA-256
   `adb589372df0119fe5abf1c36e674840a584206d6e4ba0e6df598c182e1f3d0c`) carries the authoritative
   `k_EMsgPICSBase = 8900` through `k_EMsgClientPICSPrivateBetaResponse = 8908` numbering, so PICS EMsg
   values can come from reviewed provenance instead of hardcoded constants.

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
and the specific closure extension this ADR originally requested is impossible. A later step in the
same session then read the pinned reference's request contract (Decision 3) and found the real
explanation: this client's diagnostic steps sent no access token, so the live silence was at least
partly self-inflicted and the conclusion drawn from it has been withdrawn. The only available narrow
schema addition remains `steam/enums_clientserver.proto` for EMsg provenance. The hash above was
obtained by the same fetch route as the locked files, and it cross-checks: the same extraction
reproduced the already-locked `steam/steammessages_clientserver_appinfo.proto` as
`493713f7e293fcab7deffdd3d9a0a4bbea964b1d34f9901c9f4facd0ff0d9121`, matching the lock exactly.
Nothing was written to `tools/schema/schema-lock.json`, and no fetched byte was committed.

### Resolved: the defect was local, and it is fixed

The black-box comparison settled the open question. A throwaway probe (outside both repositories, using
the reference only through its public API, printing counts and EResult values only) authenticated the
same account the same way this client does - the modern unified-auth flow - and asked the same question
for the public App `480`:

```text
REF_AUTH ok=True account_matches=True steamid_present=True token_present=True
REF_LOGON result=OK steamid_present=True
REF_PICS app_id=480 job_complete=True timed_out=False
REF_PICS_CALLBACK apps=1 packages=0 unknown_apps=0 unknown_packages=0 pending=False meta_only=False \
  first_change_number=38135326 first_missing_token=False
```

The reference receives a complete ProductInfo answer on this host, for this account, for this App,
while this client timed out. Environment and account are therefore excluded, and the defect is local.
Two probe corrections were needed before that result meant anything, and both are worth keeping in the
record: the first version treated "not connected yet" as terminal, and the second used the legacy CM
password logon, which a modern account rejects - the flow this client already uses is the modern one.

The fix applies the difference that was already visible in the reference source: `CMClient.Send`
assigns the session SteamID and session id to every outgoing message, and `SteamClient` exposes
`SessionID`/`SessionToken`, while this client left both unset. `AsyncCmClient` now remembers the
identity a logon response delivers and stamps it into the protobuf header of every typed request,
unless the caller set the field explicitly. A regression test drives a real logon response carrying
`steam_id` and `client_session_id = 42` and asserts that the next request carries both on the wire.

Status: **closed**. The confirmation run returned all four steps `ok=true` with `app_entries=1` for both the public App
`480` and the target App `431960`, `pending=Some(false)`, two decoded `8904` responses, and a healthy control afterwards.
The live ProductInfo round trip now works, so W1-5 (App-to-Package mapping) is the next open row.

## Consequences

- The client keeps its diagnostic value: the access-token control path, the bounded counters, the
  shape fingerprints, and the corrected token-carrying diagnosis step all remain available and are
  covered offline.
- The convergence board records the redacted live negative together with the corrected reading, so
  later work cannot mistake a self-inflicted request defect for an unserved remote path.
- The lesson is recorded rather than merely fixed: an instrument that does not reproduce the
  reference's request contract cannot produce evidence about that contract, and an ADR conclusion
  drawn from such an instrument must be withdrawn when the contract is read.
- The next live action is a re-run of the corrected diagnosis, not a sequence of speculative EMsg or
  field experiments.

## Non-goals

- No EMsg number, service name, or field is changed by trial and error.
- No wildcard or directory-level schema approval is requested or implied.
- No TLS verification, limit, entitlement gate, or retry bound is relaxed.
- No raw capture, credential, token, or signed URL is retained; the reference audit read source only.
- No claim is made that this account or App lacks entitlement: the observations show silence, not
  refusal.
- No additional SteamTracking commit is pinned: the closure keeps the single commit it already
  records.
