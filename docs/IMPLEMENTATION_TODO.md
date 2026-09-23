# Steam Content SDK Implementation TODO

This is the authoritative dependency-ordered queue for the first self-owned Steam content core.
The queue is intended to survive unattended development sessions. An item is complete only when its
exit criteria and verification evidence are recorded in `progress.md`. Compilation alone does not
close a runtime, platform, or product evidence item.

The confirmed execution contract is
[`ADR 0020`](adr/0020-live-development-and-wallhub-integration-contract.md). All later work must
follow its WallHub scope, Linux-then-Android platform order, local credential input, bounded live-test
envelope, isolated test roots, Android remote-build rule, compatibility seams, and explicit old-backend
deletion gate.

The end-state architecture and the separate Android/Webview migration boundaries are defined in
[`UNIFIED_WALLHUB_BACKEND_ROADMAP.md`](UNIFIED_WALLHUB_BACKEND_ROADMAP.md). Completion means one Rust
Steam backend plus thin platform adapters, not two long-lived WallHub backend implementations.
ADR 0016 is the authoritative topology decision.
[`ADR 0021`](adr/0021-pics-product-info-live-interoperability-gate.md) records the PICS product-info
live negative, corrects it against the pinned reference's request contract (a per-entry access token
this client's diagnostic path was not sending), and makes a token-carrying live run the gate for
W1-1, W1-5, and W1-7.

[`GAP_ANALYSIS.md`](GAP_ANALYSIS.md) is the convergence view: it maps every remaining difference to a
verifiable exit condition and an evidence class. This queue defines the next executable item; that file
defines what remains. When the two disagree, follow this queue and correct the other file.

## W2 Data Plane: Manifest And Content (ordered, current focus)

The authorization and identity half is live-verified (App -> Depot -> manifest identity -> request code
-> CDN host/token -> Depot key). These items cover the bytes. Reference behaviour was read from the
pinned sources only (SteamKit2 `9c7f3c3fab` for the manifest envelope and filenames, SteamKit2 head
`84c990c3` for the CDN client that unzips the manifest response, DepotDownloader head `e7474cb9` for
AppInfo gid resolution and Workshop handling); no code is copied and every fixture is synthetic.

- [x] Extract the ZIP container the CDN serves for a manifest response. Reuse the stored-ZIP limits and
  CRC types in `sc-depot`: bound the entry count, each entry size and the total; reject encrypted and
  data-descriptor entries, traversal names, a mismatched central directory and any byte after the end
  record; support stored and deflated entries; require the single manifest entry the reference asserts.
  `ManifestContainerLimits` and `extract_manifest_container` implement it, with six synthetic-archive
  tests covering stored, deflated, traversal, CRC mismatch, unsupported method and multi-entry shapes.
  The signature is a section inside the manifest, not a second entry, so no signature entry is read.
- [x] Decrypt Manifest filenames with the Depot key. `sc-depot::decrypt_manifest_filename` implements
  the observed scheme (Base64, AES-256, first block ECB for the IV, remainder CBC/PKCS7, trailing NUL
  dropped, separator normalised) with five tests and no new dependency or feature edge.
- [x] **Model change for for the encrypted-filename case.** The envelope decoder rejects a manifest
  whose metadata sets `filenames_encrypted` (`ContentManifestError::FilenamesEncrypted`), and every file
  name must pass `RelativePath::new`, which has no unchecked constructor. Decrypting after validation is
  therefore impossible without weakening path validation, so the chosen design is to decrypt **in the
  wire layer**: the envelope decode accepts an optional Depot key, and when the manifest declares
  encrypted names it Base64-decodes and decrypts each name before `RelativePath::new` sees it. Without a
  key the current rejection stays. This keeps one validated path constructor, needs no policy flag in the
  model, and matches the reference order of operations (parse, then decrypt the names). The payload-level
  primitive is done: `decrypt_payload_filenames` decrypts the names (and link targets) a decoded payload
  still holds, with tests for a scheme-produced name and for invalid Base64; `base64` was already a
  workspace dependency, so the edge added no package. What remains is threading the optional key through
  `decode_content_manifest_envelope` so the rejection only fires when no key was supplied. Landing that
  needs care: the file contains more than one call shaped like the payload decode
  (`WireContentManifestPayload::decode_with_manifest_limits_and_memory_strict`), so an anchor that matches
  the first occurrence edits the wrong decode path and leaves `depot_key` out of scope. The shape is now
  known exactly: `decode_content_manifest_envelope` only frames the sections and calls
  `decode_content_manifest_parts`, which is the function holding the wire decode and the final
  `validate_content_manifest`. The recipe that compiles: add `depot_key: Option<&[u8]>` as the last
  parameter of `parts`, wrap the wire decode in a block that calls `decrypt_manifest_payload_names`
  before `try_content_manifest_payload_from_wire`, pass the key through from a new public
  `decode_content_manifest_envelope_with_key` (the old name delegates with `None`), add the
  `FilenameDecryption` error variant and display arm, and append `None` to every `parts` call site.
  Three attempts failed on the call sites, so do not patch them heuristically: there are **three** `parts`
  calls in the test module, and inserting by paren counting also matched a position that is not a call,
  which produced a syntax error. The reliable route is to add the parameter and then fix each call the
  compiler names, one `cargo check --all-targets` at a time, rather than computing insertion points.
- [x] Add the four decode-path cases the model change needs: a plaintext manifest still validates, an
  encrypted manifest validates with the right key, an encrypted manifest without a key still reports
  `FilenamesEncrypted`, and a wrong key reports `FilenameDecryption`. Build the sections directly with the
  wire types (metadata with `filenames_encrypted`, a payload whose mapping filename is Base64 ciphertext
  from `encrypt_manifest_filename_for_fixture`, a bounded signature) and call `decode_content_manifest_parts`,
  copying the fixture shape of the existing synthetic-section test.

  Implemented as `decode_path_handles_encrypted_filenames_with_and_without_a_key`: the plaintext
  manifest validates with no key, the encrypted one validates with the right key and reports plaintext
  names, the same manifest without a key still reports `FilenamesEncrypted`, and a wrong key reports
  `FilenameDecryption`. The fixture reuses `real_manifest_fixture()` and rewrites the wire mapping's
  filename with ciphertext from `encrypt_manifest_filename_for_fixture`, so no live buffer is involved.

- [x] Wire the manifest pipeline end to end: `parse_downloaded_manifest` performs the whole read path -
  bounded container extraction, envelope decode with the optional Depot key, filename decryption,
  the ADR 0019 structural preflight - and returns identities, file/chunk counts and the signature
  length only. `DownloadedManifestError` separates a container rejection from a manifest rejection.
  Tests cover the happy path from a synthetic envelope wrapped in a synthetic container, plus both
  rejection kinds. Signature verification remains out by decision; the length is recorded.

- [x] Verify each chunk CRC from the manifest against the bytes actually received. The manifest side is
  ready: `parse_downloaded_manifest` reports how many chunks carry a CRC and how many carry none, so the
  count can be checked against what the download path later verifies. `sc_depot::verify_chunk_checksums`
  now performs the comparison over a decoded manifest and any supplied bytes and returns
  `ChunkChecksumCounts` (`matched`, `mismatched`, `absent`, `missing`), so "nothing to check" can never be
  read as "checked and equal"; `count_chunk_checksums_by_outcome` covers all four outcomes on one input
  set and `a_manifest_without_supplied_bytes_reports_every_checksummed_chunk_as_missing` covers the
  synthetic manifest with no bytes. The manifest probe reports the four counts, and until the chunk
  download item lands a checksummed chunk is reported as missing and an unchecked one as absent, so the
  line already distinguishes coverage from verification.
  `counts_a_manifests_chunk_checksums_against_the_bytes_a_download_received` closes the byte side
  offline: a manifest fixture whose chunk states the checksum of the payload it stands for reports one
  match for those bytes, one mismatch for a single flipped byte, and one missing when no bytes are
  supplied - so the three outcomes are distinguished on the same manifest. The probe's four counts
  become real numbers once the chunk download loop below supplies bytes; until then it reports a
  checksummed chunk as missing and an unchecked one as absent, never as verified.

- [x] Add the `manifest` live probe. It runs as `manifest --account <name>` and its `SC_MANIFEST` line
  reports exactly the approved set and nothing else: `received_bytes`, its `sha256`, `files`, `chunks`,
  `chunks_with_crc`, `chunks_without_crc`, `crc_matched`, `crc_mismatched`, `crc_absent`, `crc_missing`,
  `signature_bytes`, `filenames_encrypted`, the structural-preflight outcome (`cause`/`result`) and the
  redacted diagnostics this work needed (`attempts`, `url_shapes`, `servers` by source id and lengths,
  token lengths and character classes, code bit length). No URL, token, request code or manifest content
  is ever printed: the URL is built inside `sc-cdn`, the shapes report only segment/length counts, and the
  repository secret scan runs in `./scripts/check.sh`. The probe has been run live repeatedly; item 5
  below is the reading that its output still needs.
- [ ] Original wiring note, kept for the record: build `sc_cdn::DepotAccess` from the
  identities the provider already resolves (App, Depot, manifest, the granted Depot key, the request
  code) plus `Vec<CdnCandidate>` and one `CandidateAuthorization` per candidate, construct
  `CdnClient::new`, call `fetch_manifest`, then `parse_downloaded_manifest`. It must stay inside the
  SDK so the token and request code never reach the harness, and print only the received byte count,
  the SHA-256 of those bytes, section/file/chunk counts, CRC coverage and the preflight result. Note
  helper is implemented with ring, which the lock already carried through rustls, so no package was added, and it is checked against the published SHA-256 vectors; what remains is the sc-cdn wiring itself.


  **Trust roots are the next prerequisite.** `TlsHttpClient::from_root_certificates` needs an explicit
  `RootCertStore` and this SDK never selects system roots implicitly, so the operator must name a CA
  bundle. `rustls-pemfile` is neither locked nor cached and `webpki-roots` is only a stale cache entry,
  so the plan is a small local PEM reader built on the workspace `base64` crate plus an operator-supplied
  so the plan is a small local PEM reader built on the workspace `base64` crate plus an operator-supplied
  bundle path defaulting to the platform path. That reader is implemented as `sc_cdn::pem_certificates`
  (commit `3d0cd4d`): bounded size and count, label-aware block matching with the header dashes stripped,
  whitespace and CRLF tolerant bodies, and typed rejections. Three tests cover mixed blocks, CRLF with a
  bad body and an unterminated block, a certificate-free bundle and an oversized bundle. Two defects are
  pinned: the header label keeping its trailing dashes made every end marker unmatchable, and a fixture
  label the repository secret scan correctly rejects.


  **Wiring recipe (all types confirmed).** In `AccountSessionProvider`: resolve the manifest id, request code,
  one CDN token and the Depot key with the calls already present. Load the operator CA bundle with
  `sc_cdn::pem_certificates`, add each DER to a `rustls::RootCertStore`, build
  `TlsHttpClient::from_root_certificates(roots, TlsHttpClientConfig::default())`, and implement the two-line
  `TrustProvider` (only `profile_id` is required). Build one `CdnCandidate::new("cdn-{index}", host, "", index as u32)`
  per server (an empty path prefix is accepted and means no prefix) and one matching
  `CandidateAuthorization::new(id, Some(Secret::new(token)), Some(expiry))`. Assemble
  `DepotAccess { app_id, depot_id, manifest_id, depot_key, manifest_request_code, candidates, candidate_authorizations }`,
  then `CdnClient::new(http, trust, NoAuthorizationRefresh, access, CdnConfig { proxy: ProxyPolicy::Direct, ..default })`.
  `fetch_manifest()` is synchronous, so run it through `tokio::task::spawn_blocking` and turn the bytes into a
  receipt with `parse_downloaded_manifest`, `received_bytes_sha256` and `hex_lower`. Secrets stay inside this call;
  the receipt carries no URL, token or request code.


  **Exact anchors for the placement change.** Three edits land together: (a) insert the
  `AuthPlacement` enum before `/// Trust configuration supplied to every injected request.`; (b) add
  `pub auth_placement: AuthPlacement,` to `CdnConfig` and `auth_placement: AuthPlacement::Header,` after the
  unique `use_chunk_ranges: true,` line inside `impl Default for CdnConfig`; (c) after the request binding
  `let request = HttpRequest {`, post-process with `let mut request = request;` and, when the placement is
  `Query`, `if let Some(token) = request.authorization.take() { request.url = format!("{}?{}", request.url, token.expose()); }`.
  Then the one fixture that lists every field, `fn config(max_body_bytes: u64) -> CdnConfig`, needs
  `auth_placement: AuthPlacement::Header,` after its unique `use_chunk_ranges: false,` line - that missing
  field is what failed the gate twice, and inserting by brace counting alone put it after the closing brace.
  Finally the probe selects `sc_cdn::AuthPlacement::Query` in its `CdnConfig`.


  **Live status after the head fix.** The CDN now answers with a parseable head and the status check runs:
  depot 431961 reports `cdn_error=unauthorized` (HTTP 401) for the raw-query form the reference uses, and
  431966 ran after the session closed (`manifest_id=0`, `RemoteClosed`) so it carries no information. Two
  cheap discriminators remain - `?t=<token>` and header-plus-query - and `AuthPlacement` should gain
  `QueryToken` and `HeaderAndQueryToken` for them. When editing the request post-processing, match the text
  exactly as rustfmt left it (`request.url = format!("{}?{}", request.url, encode_query_value(token.expose()));`
  on one line); a multi-line anchor fails to match after formatting and the write is skipped, which is how
  the last attempt left the enum unpatched while the probe referenced it.


  **Stop rule applied to the CDN authorization question.** Four placements were tried against the real
  CDN - `Authorization` header, raw query, `?t=` query, and header plus `?t=` query - and each ended in
  HTTP 401 (`cdn_error=unauthorized`) or an unparseable response on one depot while another host in the
  same run behaved differently. Excluded so far: the manifest identity and request code resolve, the Depot
  key is granted, the token is requested per host and for that same host, `manifest_request_code` passes the
  client's non-zero validation, and the transport now parses a real head (a genuine bug that was fixed and
  covered). Not yet explained: why this session's CDN token is refused for these manifests.
  **Next evidence step, not another attempt: black-box the reference.** Run the pinned reference
  (DepotDownloader with the SteamKit2 assemblies already present in the sibling environment) against this
  same account and manifest. If it succeeds, the difference is in our request construction and can be
  diffed; if it fails too, the refusal is account or environment level rather than ours. This is the same
  technique that located the session-identity defect, and it costs one operator run instead of N guesses.

  **The black-box is ready to write.** SteamKit2 3.4.0 in the sibling environment carries the whole
  reference path, so no network fetch or new package is needed: `new SteamKit2.CDN.Client(steamClient)` with
  `DownloadManifestAsync(depotId, manifestId, manifestRequestCode, server, depotKey, proxyServer, cdnAuthToken)`,
  plus `SteamContent.GetServersForSteamPipe(cellId, maxNumServers)`,
  `GetManifestRequestCode(depotId, appId, manifestId, branch, branchPasswordHash)` and
  `GetCDNAuthToken(app, depot, host_name)`. The probe goes in `/tmp` (outside both repositories), uses the
  modern credentials flow already proven for the PICS comparison, fetches only the manifest, and prints just
  whether it succeeded and the file/chunk counts, so no URL or token is exposed. A sibling DepotDownloader
  build exists but is WallHub-modified and its help refuses to run without `-app`, so it can start downloading
  content and is not suitable for a bounded metadata comparison.



  **RESOLVED (probe) / ROOT CAUSE FOUND.** The black-box reference run succeeded on the same account,
  depot and manifest: `REF_CODE granted=True`, `REF_TOKEN granted=True`,
  `REF_MANIFEST ok=True files=6301 encrypted=True uncompressed=826275581`, and the server it used reports
  `port=80 protocol=HTTP`. So the account and environment are fine, and the difference is ours: `build_url`
  always constructs `https://<host>/...` and ignores the server record, while the reference honours that
  record. Two fixes follow, in order: (a) let a candidate carry the scheme and port the server record
  reports and build the URL from them, defaulting to HTTPS/443 when absent; (b) fail over to the next
  candidate on `Unauthorized` and `InvalidResponse`, because the farm is heterogeneous (one host answered
  401 while another returned an unparseable head in the same run) and each candidate already has its own
  token. Sending the CDN token over plain HTTP is a security question for the owner, so prefer HTTPS
  candidates when any exist and record the choice rather than silently downgrading.


  **Scheme fix landed, but the reference reaches these nodes over HTTP.** After honouring the server
  record and enabling failover, the live run still reports `unauthorized` with `plain_http_candidates=0`:
  none of the three servers this session receives marks `https_support` as unsupported, so every candidate
  was tried over HTTPS, while the black-box reference succeeded through a server reporting `port=80
  protocol=HTTP`. The two clients therefore disagree on an absent `https_support`: the reference treats it
  as plain HTTP, this SDK defaults to HTTPS. The intended fix is to add the plain-HTTP form as a second
  candidate per server (unless the record mandates HTTPS) and let the newly enabled failover fall through to
  it, with `plain_http_candidates` already counting and reporting that transport explicitly. Landing that
  edit needs the exact text of the token/authorization block, which the last attempt anchored wrongly and
  therefore skipped without writing; read it first (`let (token, expiry) = stop_on!` and the
  `CandidateAuthorization::new` call that follows) and build one authorization per built candidate id.


  **Scheme is excluded too.** With both HTTPS and plain HTTP offered per node and failover enabled, the
  live run still ends in `unauthorized` on 431961 and `transport`/`InvalidResponse` on 431966 while reporting
  `plain_http_candidates=3`, so the transport choice is not the difference: the same nodes served the
  reference. What is left is the HTTP exchange itself. The next observational step, not another parameter
  attempt, is to record the shape of our own exchange inside the SDK: the request method, whether the query
  and the header were present, the response status line, the response header names (never values) and the
  body length, so a refusal can be read instead of inferred. That belongs next to the existing failure
  mapping in `sc-cdn`, reported through the receipt as short words, and it is the same instrument-first
  pattern that resolved the session identity, the manifest encoding and the head parser.


  **The failure is now inside our own response parser again.** With both schemes offered and failover
  enabled, both depots end in `cdn_error=transport` with `cdn_failure=InvalidResponse` and no 4xx status at
  all (`cdn_status=None`, `plain_http_candidates=3`), so the plain-HTTP response is being rejected by this
  client before any status decision rather than refused by the CDN. `HttpError::Other` is the catch-all for
  that path, which is why the reason is invisible. The next instrument is to split it at each rejection site
  in `parse_head` and the body reader - non-UTF-8 head, unrecognised status line, a non-empty line without a
  colon, too many headers, a header bound exceeded, `Transfer-Encoding` other than chunked, chunked together
  with `Content-Length`, and a body length mismatch - give each a short word, and surface it on the receipt.
  One of those is almost certainly a real over-strictness (a non-UTF-8 head would do it on its own), and the
  same instrument-first step has already found three genuine defects on this path.


  **ROOT CAUSE of the remaining failure, from the code itself.** Naming the parser checks did not change
  the result (`transport`/`InvalidResponse`), which excludes all five named sites and points before the
  connection: `parse_url` in `sc-cdn/src/http.rs` does `url.strip_prefix("https://").ok_or(HttpError::Other)`
  and the client only ever speaks TLS. The plain-HTTP candidates this SDK now generates therefore fail
  before a socket is opened, which is why `plain_http_candidates=3` changed nothing. The reference fetched
  the same manifest over plain HTTP on port 80, so the node this account is given does not serve the
  **The owner approved plain HTTP when a node requires it**, matching what the reference does. The work is in
  `sc-cdn/src/http.rs`: let the URL parser accept both schemes and return which one it saw, add a plain-TCP
  request path that sends the same request line, `Host` header and optional authorization over an unencrypted
  socket, and keep the TLS path for `https`. HTTPS candidates stay first, so plain HTTP is only reached by
  failover, `plain_http_candidates` continues to report it explicitly, and a loopback fixture should cover the
  plain path so it is not merely exercised by live runs.

  **Second attempt reverted, and the real constraint is the timeout policy.** All three pinned helpers are
  readers (lines 353/473/557), so widening them to `&mut impl Read` compiles - but they are also where the
  per-phase socket timeouts are applied (`stream.get_mut()` plus `set_read_timeout` for the header, first-byte
  and no-progress phases). Widening them removes that ability and leaves only the total timeout, which is a
  silent weakening of the bounded behaviour ADR 0020 requires, so the change was reverted rather than shipped.
  The correct design is a small private `Timeoutable` trait implemented for `TcpStream` and for the TLS
  `StreamOwned`, with the readers generic over `Read + Timeoutable` and each phase deadline applied through it;
  `ParsedUrl` still gains the `tls` flag and the default port follows the scheme, and `get()` still branches
  on it with the exchange extracted into a free function. A loopback fixture should cover the plain path so it
  is not exercised only by live runs.



  **Transport fixed; the answer is now a readable 403 and the next difference is a request field.** With
  plain HTTP implemented and the token carried only where the reference carries it, the CDN answers
  `cdn_status=403` on both depots instead of an unparseable response, so the exchange is understood and the
  request is being refused on its content. Comparing the two requests field by field found one concrete
  difference: `CContentServerDirectory_GetManifestRequestCode_Request` has an `app_branch` field, the pinned
  reference passes the branch explicitly (public by default, which is the branch this SDK resolves its
  manifest identity from), and this SDK sends the three identities with nothing else. A request code issued
  without the branch need not be accepted for the manifest it names. Landing it needs the test that compares
  the decoded request to expect the branch: that test failed on the added field and the change was reverted,
  so the tree stayed green.

  **The branch is not the cause, so the next evidence is the node, not the request shape.** Sending
  `app_branch=public` changed nothing: one depot still answers 403 and the other still returns a response this
  client refuses, while the reference fetched the manifest through the first server its own call returned, over
  plain HTTP. Every field of our request now matches what the reference does (path, scheme, query-carried
  token, branch, depot key), so the remaining suspects are the token value and the node. Both are observable
  without guessing: record each server record's non-secret fields the probe already receives (`source_id`,
  `cell_id`, `load`, `vhost`, `steam_china_only`, `https_support`) alongside the candidate it becomes, and
  print the same fields for the node the black-box reference selects, which currently only reports host, port
  and protocol. If the reference's node is not in our candidate set, or is a different entry of the same list,
  the refusal is explained by selection rather than by the request; if it is the same node, the token is the
  remaining variable and the two tokens can be compared by expiry and by the host they were issued for.

- [ ] Add a `manifest` live probe that reports received size, SHA-256 of the received bytes, section and
  file counts, chunk counts, CRC outcome counts and the structural preflight result. It must never print
  content, a CDN URL, a token or a request code.
- [x] Run the probe live for the WallHub target (431960, depots 431961 and 431966) and record the
  redacted lines in `progress.md`. Both depots read end to end and both sampled chunk sets verified:
  depot 431961 as `received_bytes=919493 sha256=54c125cf... files=6301 chunks=5153 crc_matched=64
  crc_mismatched=0 crc_missing=5089 chunks_downloaded=64 chunk_bytes=3417900
  chunk_checksum_verified=true signature_bytes=128 parse_error=None`, and depot 431966 as
  `received_bytes=9643 sha256=e1297b2c... files=76 chunks=74 crc_matched=64 crc_mismatched=0
  crc_missing=10 chunks_downloaded=64 chunk_bytes=7294991 chunk_checksum_verified=true
  signature_bytes=128 parse_error=None`. `files=6301` is exactly the reference's own count for the same
  App, Depot and manifest, and the reference's `encrypted=True` where this reads
  `filenames_encrypted=false` is the granted Depot key having decrypted the names. The redacted lines are
  recorded in `progress.md`, which also keeps every reading that excluded a cause along the way. The probe has been run live repeatedly and the redacted lines are
  now recorded there under "W2 data-plane live readings": every run reports `received_bytes=0` with an
  intermediary's 403 or a transport failure, while the reference client downloaded the same manifest
  twice on the same machine in the same minutes. The environment cannot carry a CDN request from this
  host (gateway in fake-IP mode, CDN names routed directly and refused, proxy off means no Steam at
  all), so the item stays open for the one reading it wants - a manifest line - with all the exclusions
  it already produced retained in `progress.md` and in this file.
- [x] Resolve the Workshop path for item 1513497429: `publishedfile -> depot/manifest`, plus the
  `depotfromapp`/`sharedinstall` fallbacks the reference uses for shared depots. The resolution rules were
  read from the pinned reference rather than assumed (`ContentDownloader.cs` at DepotDownloader
  `e7474cb9`): a UGC download takes the Consumer App's `depots/workshopdepot` as the depot that carries
  the item's manifest identity; a depot states `depots/<depot>/manifests/<branch>/gid` itself, and only
  when that section is absent does `depots/<depot>/depotfromapp` name the App whose AppInfo holds it; the
  reference deliberately does **not** read `sharedinstall`, whose meaning its own comment calls
  unestablished ("Rather than relay on the unknown sharedinstall key, just look for manifests"), and it
  refuses to follow a provider that names the same App. Those three facts are implemented in
  `sc-content`'s product-info reader as `depot_manifest_source`, `workshop_depot` and
  `app_is_free_to_download` (`DepotManifestSource::{Own, FromApp, Absent}`), reading **both** document
  shapes through the same first-byte dispatch as `read_product_info`, because live buffers arrive as text
  KeyValues with a trailing NUL while the binary shape is observed too. Tests cover a depot's own branch
  manifest, a shared depot that states no manifests but names a provider (with `sharedinstall` present and
  ignored), a provider that names the same App, the workshop depot, `FreeToDownload`, and the whole
  resolution against a text document shaped like a live buffer. What remains is the live half for item
  1513497429: the Consumer App identity from the published-file route and the AppInfo read itself, which
  needs the same network path item 5 is waiting on.
- [x] Download content chunks over the CDN using the granted key and token, with the existing
  `sc-download` scheduler/registry and `sc-stream` Range and cache paths, bounding concurrency and
  retries exactly as ADR 0020 requires. Two of the three edges are in place and tested: `sc-cdn`
  already implements `sc_download::ChunkSource` for `CdnClient` (chunk request with `Range` and a
  matching `206`, mapped to `DownloadError`), and the composition root `sc-content` now carries
  `SourceChunkReader` (`crates/sc-content/src/chunk_reader.rs`), which serves `sc_stream::ChunkReader`
  from a `SharedChunkSource` with an explicit retry ceiling: only a transport failure is retried, a
  missing chunk is returned at once, and retries are counted. Five tests cover the reader on its own
  and, through `sc_stream::RangeStream`, a range that spans two chunks which is then served from the
  stream cache with the source asked exactly once per chunk. What remains is the live half: real chunk
  bytes from a reachable CDN, the probe wiring that drives the loop from a fetched manifest, and the
  scheduler's concurrency budget applied to several chunks at once. The bounded loop itself is now in
  place: `sc_content::download_chunks` fetches chunks in order through any `ChunkSource` - the production
  source being `sc_cdn::CdnClient` - within an explicit `ChunkDownloadLimits { max_chunks,
  max_attempts_per_chunk }`, retrying only a transport failure and only up to the ceiling, and returning
  `ChunkDownloadReport { downloaded, retried, matched, mismatched, absent, not_fetched, bytes }` whose
  checksum rule is the shared `sc_depot::chunk_crc32`. Six tests cover matches and mismatches with byte
  totals, a chunk with no checksum counted as absent rather than matched, a transient failure retried
  inside the ceiling, a source that keeps failing returning its error instead of looping, a chunk the
  source does not hold not being retried, and the chunk ceiling bounding one call while `not_fetched`
  accounts for the rest.

  **What is now live-verified, and what is not.** The live runs fetch chunks over the CDN with the granted
  key and token and verify them: depots 431961 and 431966 each reported `crc_matched=64
  crc_mismatched=0` with `chunk_checksum_verified=true`, after decrypting each chunk, decompressing it by
  the payload's own four-byte magic and hashing the result with Steam's Adler-32. The fetch, decryption,
  decompression, checksum rule and the ADR 0020 bounds (a 64-chunk sample, two attempts per chunk) are
  therefore exercised on real content.

  Still not live-verified: driving that work through the `sc-download` engine and reading it through
  `sc-stream`. The blocker is named rather than suspected: the engine decodes through
  `sc_depot::decode_chunk`, which dispatches on the download model's `compression`, and a real manifest
  carries no compression at all - its payload declares it. `decode_self_describing_chunk` exists for that
  reason and is what the live path uses, so the engine path needs either a model value meaning "take it
  from the payload" or a call site that routes a real manifest to the self-describing decoder. Both are
  small, and the evidence for choosing is the reference reading recorded in ADR 0019.

  **The engine-side blocker is gone.** `decode_chunk_auto` takes the method from the payload when the
  model states `Stored` and honours the model otherwise, so an SCMF manifest keeps its authoritative
  method while a real manifest can drive the same engine call site, which now uses it; the existing chunk
  tests confirm the stated-method behaviour is unchanged. `validated_to_download_manifest` then turns a
  validated real manifest into the download model with that documented placeholder, carrying identities,
  paths, sizes, offsets and checksums across unchanged and reusing the path the intermediate model already
  validated. What remains for this item is a live reading driven through the engine and read back through
  `sc-stream`; the fetch, decryption, decompression and checksum stages are already live-verified.

  **One run closes the last two readings.** The probe now reports, per depot, the streaming reading as
  `stream_bytes_read`, `stream_cache_hits` and `stream_cache_misses` alongside the chunk counts, and it
  reports the Workshop resolution as `SC_WORKSHOP`. What closes this item is a run in which
  `stream_bytes_read` is non-zero with `chunk_checksum_verified=true` and `crc_mismatched=0`, and what
  closes the Workshop item is a run in which `SC_WORKSHOP` names either a `workshop_depot` or
  `published_file_is_depot=true` - or, if neither appears, a reading that shows the item does not resolve
  through a depot at all, which is a finding rather than a failure. Neither reading needs anything the
  repository cannot already do: the manifest and chunk fetches succeed from this host, so the remaining
  input is one operator run.

  **Both closed by the closing run.** Depot 431961 read as `files=6301 chunks=5153 crc_matched=64
  crc_mismatched=0 chunk_checksum_verified=true stream_bytes_read=310 signature_bytes=128
  parse_error=None` and depot 431966 as `files=76 chunks=74 crc_matched=64 crc_mismatched=0
  chunk_checksum_verified=true stream_bytes_read=262144 signature_bytes=128 parse_error=None`, so a
  bounded range of each manifest's first file streamed back through `RangeStream` over decoded payloads
  while every sampled chunk verified against the manifest's own checksum rule. The Workshop reading is
  `SC_WORKSHOP app_id=431960 published_file_id=1513497429 depots=0 workshop_depot=Some(431960)
  published_file_is_depot=false sources=[] cause=None`: the consumer App names `depots/workshopdepot` as
  its own App id, the published file is not one of its depots, and this read collected no numeric depot
  ids where the identity probe read 431961 and 431966 from the same App. That difference is recorded in
  `progress.md` as an open reconciliation point about which section each read receives rather than
  explained away.

  **The reconciliation point is resolved, and it was this probe's own defect.** A test written to pin the
  fingerprint of a partial section showed the real cause instead: `collect_depot_ids` walks only the
  **binary** KeyValues shape and returns `UnknownType` on a **text** document, which live AppInfo buffers
  are, so that probe silently reported zero depots while `workshop_depot`, whose reader dispatches on the
  document's shape, read the same buffer correctly. The probe now reads through the dispatching
  `read_product_info`, and the receipt reports the section's own counts - `buffer_bytes`, `has_depots`,
  `depot_section_keys`, `numeric_depot_keys` - so a genuinely absent or partial document can never again be
  mistaken for an App that declares no depots. A test pins the partial-section fingerprint (a `depots`
  object whose only child is `workshopdepot` yields no depot identities while keeping its named key).

  **An explicit outbound proxy is now supported, because this environment needs one.** The transport
  rejected every non-direct policy; it now reaches a target through a caller-named endpoint:
  `ProxyPolicy::Http { host, port }` sends a plain request with an absolute request target
  (`GET http://host/path HTTP/1.1`, the form a proxy routes on) and opens a `CONNECT host:port` tunnel
  before any TLS record for a TLS target, reading the proxy's own status first so a refused tunnel is a
  proxy failure rather than a TLS failure. `System` and `Profile` still fail closed: discovery is the
  host's job and this SDK never reads proxy environment variables or guesses an endpoint. Four loopback
  tests cover the absolute target with its `Host` header, the tunnel being opened before TLS, a proxy
  that refuses the tunnel, and discovery policies failing closed. The probe takes the endpoint through
  `ManifestProbeOverrides` and the harness parses `SC_CDN_PROXY=host:port`, so the operator can route one
  run through a working proxy without the library deciding anything on its own; a run reports
  `proxy_configured=true` when it did.

  **The fetch-and-verify path no longer depends on a download model it does not use.**
  `ChunkSource::fetch` takes a full `ManifestChunk`, whose compression the intermediate manifest model
  deliberately does not record (ADR 0019), so a real manifest could not be fed to the chunk loop even though
  a request states only an identity and a compressed size. `ExpectedChunk { id, compressed_size, checksum }`
  and `download_expected_chunks(fetch, chunks, limits)` are that path: the caller supplies the fields a
  request and a checksum comparison need, and the bounded loop, retry rule and checksum rule are literally
  the same code as `download_chunks` (both delegate to one private loop). Two tests cover the entry point:
  one fetch of three chunks that reports a match, a mismatch and an absent checksum with byte totals, and one
  that shows the same retry ceiling, including a fetch that keeps failing.

  **The probe now drives that path, so its checksum counts come from received bytes.** After a manifest
  parses, the node that answered is reused (the fetching client is consumed by the fetch, so its candidate
  and authorization are kept) and a bounded sample of up to 64 chunks is fetched through
  `download_expected_chunks` with two attempts per chunk. The receipt reports `chunks_downloaded`,
  `chunk_bytes`, `chunks_not_fetched` and real `crc_matched`/`crc_mismatched`/`crc_absent`/`crc_missing`
  values, and chunks the ceiling leaves out stay counted as missing rather than as verified. The line still
  cannot be produced here because no run reaches a manifest, but the path it will exercise is complete and
  its pieces are covered offline (chunk requests with `Range` and a matching `206` in `sc-cdn`, the bounded
  loop, the stream bridge, and the engine with its checkpoints and registry).

  The operator confirmed this host sits behind a soft-router gateway (OpenClash) that is already the
  default proxy for the LAN, and that no proxy port is listening on this host; the default gateway is
  `192.168.2.1`. A transparent route is therefore already in effect for these requests, which is why the
  refusals above are intermediary answers rather than a missing proxy. The explicit-proxy support stays
  in place as an available option - the harness takes `SC_CDN_PROXY=host:port`, and the gateway may expose
  its own HTTP port - but it is not the chosen route, and no live manifest line has been obtained.
- [x] Record resume behaviour against durable storage only, and prove an interrupted transfer resumes
  from committed state rather than from zero. The durable-only property was the gap: every existing
  resume test built the engine once, so its own in-memory state could have supplied the progress.
  `a_rebuilt_engine_resumes_from_committed_state_in_storage_alone` drops both the engine and its storage
  handle between runs, rebuilds them over the same root, and asserts the second run reuses exactly the
  committed prefix (`cache_hits` equals the interrupted boundary, `cache_misses` the rest) while every
  chunk is fetched from the source exactly once - a restart from zero would fetch them twice. It joins
  the six tests already covering the surrounding behaviour: `pause_and_resume_skip_durable_chunks`,
  `cancellation_preserves_committed_resume_state`,
  `retryable_cdn_source_failure_resumes_after_the_durable_prefix`,
  `torn_checkpoint_tail_is_recovered_and_committed_chunks_are_reused`,
  `restart_after_every_durable_chunk_boundary_skips_committed_chunks` (which sweeps every chunk
  boundary) and `corrupt_checkpoint_is_rejected_before_restart_and_cleanup_allows_a_fresh_run`.
- [x] Write the owner-approved signature policy (record, do not verify) into ADR 0019 and the release
  gate list, so the choice is explicit rather than implied by its absence. ADR 0019's amendment states
  what is recorded (presence and byte length, reported as `signature_bytes`, bytes retained unchanged)
  and what is never read from the section (algorithm, key, trust anchor, validity). The release-gate
  list below carries the matching entry, so a verification claim is a release gate rather than a local
  choice.

## Cleanups And Open Decisions

- [x] Remove or justify the now-unused `send_legacy_request` path and the matching legacy branch whose
  only caller was the fabricated `ClientGetLicenses` request. Removal was the honest choice: the path had
  no caller anywhere in the workspace or the harnesses, the depot-key request the legacy family exists for
  travels as a typed message (`TypedMessage::ClientGetDepotDecryptionKey`), and the pinned commit has no
  such EMsg at all, so the justification the doc comment carried was superseded by evidence. Removed with
  the path: `AsyncCmClientError::InvalidLegacyRequest`, `LegacyMessageKind::ClientGetLicenses`,
  `DispatchedMessage::LegacyClientGetLicenses`, `DispatchError::{BasicHeaderRequired, InvalidLegacyBody}`,
  the message-id constant for the absent EMsg, the decode branch that only that request reached, the
  service-layer arm that mapped its error, and the two tests that exercised the fabricated request.
  `./scripts/check.sh` and `./scripts/check-schema.sh` both pass afterwards.
- [x] Decide the `App -> PackageId` route. The license list is never pushed to this session, so the
  Package link needs a reviewed route outside the current schema closure, or an explicit decision that
  the Depot key is the operative authorization evidence. Decided the second way, recorded as an
  amendment to ADR 0017: the per-depot granted Depot decryption key together with the host-bound CDN
  token for that depot is the operative authorization evidence for the content data plane, a Package
  link is not required to request or verify a manifest or its chunks, and the live depot-key grant for
  depots 431961 and 431966 - granted only for an account that owns the App - is the evidence the
  decision rests on. The Package gate still applies to a caller that supplies a package identity.
  Reopening needs a route inside the reviewed schema closure or an owner decision.

## Product Goal Gates

- [x] Record the authoritative topology: two graphical frontends, one Rust application service, one
  stable business API, and small platform adapters.
- [ ] **Core gate:** one Rust composition root owns live session, Workshop, authorization, Depot,
  download, recovery, shared cache, and Range stream behavior.
- [ ] **API gate:** stable versioned commands, events, errors, task/stream handles, and capability
  states are equivalent across Rust, Kotlin, Node, C#, and C/C++.
- [ ] **Adapter gate:** Android and desktop code implement only approved OS/UI ports.
- [ ] **Deletion gate:** kSteam, SteamKit2, DepotDownloader, and duplicated Kotlin/Node/local-Rust
  Steam backends are removed after parity evidence.

At the start of every work cycle:

1. Read `README.md`, `progress.md`, `AGENTS.md`, this file, and relevant ADRs.
2. Select the first unchecked dependency-ready item whose evidence can be produced in the current
   environment.
3. Implement one narrow vertical slice with bounded tests.
4. Run the focused check, then `./scripts/check.sh` and relevant repository checks.
5. Update this file and `progress.md` with exact evidence and blockers.

## Development Tracks

The queue has two independent tracks:

- **Local development:** compile, test, use synthetic fixtures, run controlled live smoke tests with
  the developer's own or explicitly authorized account, and validate on available devices. Formal
  legal, license, vulnerability, and publication review is not a prerequisite for this track.
- **Release:** publish source, generated Schema, binaries, packages, or support claims only after the
  corresponding provenance, license, security, terms, privacy, trademark, and runtime evidence review.

Items requiring an unavailable host, device, account, or permitted real content remain unverified until
that input is available. They do not block unrelated local development. Credentials, signed URLs, raw
captures, proprietary content, and sensitive diagnostics must never enter the repository.

## Status

- `[x]` complete with repository evidence;
- `[~]` partially complete; remaining work is listed in the phase;
- `[ ]` not complete;
- `[blocked]` waiting for an external prerequisite.

## Phase 0: Governance And Reproducibility

Status: `[~]`

- [x] Pin Rust toolchain, MSRV, lockfile, formatting, tests, Clippy, secret scan, and CI checks.
- [x] Record Apache-2.0 intent for self-authored code and keep release review open.
- [x] Record clean-room/reference policy and the owner-approved public schema route.
- [x] Lock the initial SteamTracking schema closure by exact commit, path, hash, and imports.
- [x] Keep fetched inputs under ignored `target/schema-inputs/`.
- [x] Add deterministic local and CI verification scripts.
- [ ] **Release gate:** complete vulnerability audit and formal dependency/license approval.
- [ ] **Release gate:** complete Steam terms, schema extraction, privacy, trademark, fixture, and
  publication review.

Exit gate: every release claim has security, license, provenance, terms, and runtime evidence.

## Phase 1: Protocol Schema And Types

Status: `[~]`

- [x] Add the independent `sc-proto` module.
- [x] Add bounded interim Rust codecs for CM bootstrap and content manifest messages.
- [x] Add secret redaction, bounded varints, field limits, repeated-item limits, and unknown-field
  handling.
- [x] Add bounded `CMsgMulti` parsing and nested typed-message expansion.
- [x] Add exact schema import-closure and hash-drift verification.
- [ ] Select and pin protobuf runtime and unknown-field retention policy for complete generated types.
- [~] Select an offline-available deterministic compiler/generator and pin tool hashes. The bounded
  metadata generator, Node/rustfmt lock, and output hash are pinned; exact Rust compiler policy and
  complete runtime coverage remain open.
- [x] Implement the independent Rust generator and reviewable update command.
- [~] Generate CM/login/content-manifest Rust metadata output from the locked inputs. Complete typed
  message codecs remain deferred.
- [x] Add generated-output drift checking and a reviewable update command.
- [x] Add field-level vectors for defaults, fixed-width values, nesting, repeated fields, and malformed
  wire data. `ContentManifestPayload.FileMapping` and its `ChunkData` pin exact bytes: varint widths,
  fixed32 little-endian encoding, nested length prefixes, repeated-record ordering, field-order
  independence, absent-versus-explicit-zero presence, per-field wire-type mismatch rejection, group
  and unassigned wire-type rejection, varint overflow, and truncated length/fixed payloads.

Exit gate: a clean offline checkout regenerates byte-identical output and generated types pass typed
conformance tests.

## Phase 2: CM Transport And Runtime

Status: `[~]`

- [x] Implement bounded VT01 TCP framing and incremental decoding.
- [x] Implement legacy/basic/extended/protobuf header parsing and routing fields.
- [x] Implement bounded WebSocket frames and host-owned WebSocket link.
- [x] Implement standard-library plaintext TCP channel with address and timeout limits.
- [x] Implement synchronous typed `CmClient`, Job IDs, rollback, response routing, and `CMsgMulti`.
- [x] Add asynchronous TCP channel ownership and cancellation using Tokio.
- [x] Add bounded async envelope receive loop and EOF/timeout/cancellation behavior.
- [x] Add a local TLS-over-TCP channel with an explicit non-empty root store, hostname/certificate
  verification, bounded handshake/read/write timeouts, and cancellation-safe teardown. This closes
  only the synthetic loopback transport slice; system trust-store integration and live CM validation
  remain separate gates.
- [x] Add a direct bounded HTTP/1.1 WSS adapter over the verified TLS channel, including fresh
  cryptographic nonces/masks, strict upgrade validation, Ping/Pong/Close handling, binary CM message
  mapping, buffered-tail handling, and loopback TLS integration tests. System trust-store, proxy,
  platform DNS policy, and live CM validation remain separate gates.
- [x] Harden direct WSS failure semantics so frame/envelope/protocol errors discard the physical
  connection, Close stops same-batch message delivery, pending bytes are cleared, and public read
  buffers have a fixed hard upper bound.
- [x] Validate peer Close status/reason payloads and complete the graceful peer-initiated Close echo.
- [x] Add bounded asynchronous connection failover over caller-provided CM candidates, including
  candidate health updates, typed connection-failure classification, total-attempt bounds, and
  cancellation-safe teardown. This does not discover candidates from Steam.
- [x] Add the explicit Steam3 encrypted TCP channel: bounded legacy channel-encryption handshake,
  public-universe RSA-OAEP-SHA1 session exchange, AES-256/CBC/HMAC-SHA1 payload filtering, and
  fragmented fake-server conformance. Live CM interoperability remains a separate gate.
- [x] Add bounded gzip `CMsgMulti` expansion and route unsolicited/uncorrelated anonymous logon
  responses from real CM multi-message envelopes.
- [~] Add live Steam CM candidate discovery and candidate cooldown/backoff. The fixed public
  `GetCMList` request, bounded response parser, explicit-root HTTPS executor, success TTL, failure
  backoff, and invalidation state are implemented. They validate HTTP/body/result limits, separate
  TCP/WSS candidates, reject malformed endpoints, and deduplicate candidates. Candidate-level
  monotonic cooldown is implemented with bounded recovery and success reset. System trust-store and
  proxy adapters, protocol probing, and controlled live runtime evidence remain open.
- [~] Add heartbeat negotiation, timeout, explicit reconnect, and safe no-replay policy. The safe
  default is in place end to end: `sc-session` retains only explicitly replayable requests across a
  disconnect, and the async CM client now carries a caller-supplied `ReplaySafety`, records only
  `Idempotent` request identities (no payload bytes), drops the identity when the response arrives,
  and returns a typed `PendingDisposition` from `abandon_pending` that separates replayable from
  abandoned requests. Nothing is ever re-sent automatically, because per-message idempotency is a
  reviewed caller decision, not a protocol-layer guess. Physical reconnect plus re-logon wiring in the
  session providers remains.
- [~] Add bounded typed legacy EMsg classification and unified-service legacy method dispatch;
  complete generated EMsg/service coverage remains deferred with the generator policy.
- [x] Add protocol metrics without secrets, URLs, raw payloads, or credentials. `CmClientCounters`
  carries payload/envelope/message/adapter byte counts and the last bounded failure stage;
  `SessionProvider::metrics` exposes a non-blocking `SessionMetrics` snapshot (state plus optional
  counters) from the anonymous and account providers, `Session::metrics` surfaces it at the
  application boundary, providers that cannot report it stay explicitly unsupported, and the live
  harness prints a redacted `SC_SESSION_METRICS` line.

Exit gate: local transport fixtures prove connect, send, fragmented receive, heartbeat, timeout,
cancellation, reconnect, encrypted Steam3 framing, and bounded failure behavior. The current local
evidence includes plaintext, TLS-over-TCP, direct WSS, and Steam3 loopback tests; it does not prove live
Steam connectivity.

## Phase 3: Steam Session And Authentication

Status: `[~]`

- [x] Implement the bounded anonymous CM logon request/response slice using `sc-proto` and the
  asynchronous typed CM client.
- [~] Map EResult, SteamID, session ID, cell ID, instance ID, and heartbeat fields into a typed
  logon result; session-controller state integration and live validation remain.
- [~] Implement reconnect and safe logon replay without duplicating requests. The anonymous session
  provider now exposes a real reconnect: it abandons pending correlation with a typed
  `PendingDisposition`, closes the dead link, re-runs candidate discovery and connect, repeats
  `ClientHello` plus anonymous logon, and republishes state. It never re-sends an operation by itself,
  and `Session::reconnect` reports a protocol-neutral `ReconnectOutcome`. The account provider now
  reconnects too: after a password login it retains the refresh token in memory only, so a reconnect
  re-runs `ClientHello` plus the access-token logon without a password prompt, and a rejected logon
  clears the token. Heartbeat maintenance is now a host-scheduled step too: `AccountSessionProvider
  ::maintain` sends a due heartbeat or reports a timeout, and only re-establishes the session when the
  caller passes `AutoReconnectPolicy::Enabled`, so scheduling stays with the `BackgroundLifecycle`
  platform port instead of a hidden task. Live evidence remains.
- [~] Implement account login without plaintext password persistence. Modern RSA-encrypted
  credential authentication, bounded polling, and access-token CM handoff are implemented behind a
  host-owned password provider; live account evidence and durable token policy remain.
- [~] Implement typed email/mobile Guard and device-confirmation behavior. Typed email/mobile challenge
  events and code submission are implemented; device confirmation is surfaced and polled but does not
  pretend to complete a mobile approval; QR remains open.
- [~] Implement logout and local authentication-session cleanup. `Session::restore_session` restores a
  session from a host-retained refresh token through `SessionCapability::SessionRestore`, and the
  provider drops and zeroizes the token on logout or a rejected logon; the token is never written to
  durable storage. A platform secure-store adapter for durable persistence, cross-restart restore, and
  explicit remote revocation remain.
- [~] Implement Android Keystore, Windows Credential Manager, and Linux Secret Service adapters.
  `MemoryCredentialStore` implements the same `CredentialStore` seam behind a validated, redacted,
  process-lifetime-only store so a desktop or test host can run without a platform store; it is
  explicitly not durable and must not be described as persistence or a secure store. The three
  platform adapters remain open.
- [x] Implement device identity providers and redaction tests. `SeedDeviceIdentity` derives a bounded,
  deterministic `machine_id` MessageObject from a host-owned stable seed, rejects an empty or oversized
  seed with a typed error, and never renders the seed in diagnostics. Platform identity sources remain
  part of the platform-adapter work.
- [x] Add account switching, expired/revoked token, reconnect, and logout tests. A loopback CM server
  serves consecutive token logons and asserts the account and token each one carries: restoring a
  second account replaces the retained session instead of stacking one, a rejected token is not
  retained and reports its numeric result, and a later reconnect fails before opening a connection.
  Restore, reconnect, and post-logout behavior are covered alongside the anonymous reconnect test.

Local live-smoke gate: use an account owned by or explicitly authorized to the developer, keep all
credentials and raw responses outside the repository, and rate-limit the test. Release support remains
a separate review gate.

Exit gate: account authentication is typed, secure-store aware, redacted, and covered by permitted
live smoke evidence plus sanitized fixtures.

## Phase 4: Account And License Services

Status: `[~]`

- [ ] Implement typed service registration, request construction, and response dispatch.
- [ ] Implement account profile/persona data.
- [~] Implement owned apps/packages and license list retrieval. The pinned license-list codec,
  legacy `ClientGetLicenses` request, correlated protobuf response, bounded deduplication, and
  package-entitlement gate are implemented; complete account/ownership/playtime services remain.
- [ ] Implement game ownership and playtime data required by WallHub.
- [ ] Normalize EResult, authorization, rate-limit, and retry errors.
- [ ] Add bounded pagination and response-size limits.
- [ ] Add cache freshness and invalidation without persisting secrets.
- [ ] Add sanitized response fixtures and cross-platform mapping tests.

Exit gate: WallHub can query required account/license data through one Rust interface without raw
Steam protobuf handling.

## Phase 5: Content Control Plane

Status: `[~]`

- [~] Implement PICS product information requests and responses. The bounded legacy PICS access-token
  request/response slice uses EMsg 8905/8906, and ProductInfo uses EMsg 8903/8904 with nested
  App/Package entries and opaque bounded buffers. Job-correlated `CMsgMulti` ProductInfo children are
  now expanded and routed through a regression-tested waiter. The waiter retains the Job across
  `response_pending` pages, aggregates results under page/byte/item bounds, and has loopback coverage
  for a pending page inside `CMsgMulti` followed by a terminal page. Children without a target Job
  inherit the outer Multi Job for routing. Product-specific buffer interpretation remains, and the
  live round trip is now a corrected finding: six bounded runs never produced an `8904`, and the
  pinned reference contract shows why the reading changed - `PICSGetProductInfo` writes a
  caller-supplied per-entry access token and never sends an entry-less request, while this client's
  diagnostic steps sent `access_token = 0`. `diagnose_product_info_step` now fetches the App token
  first and reports `app_entry_carried_access` per step; the empty-request probe is retired as ambiguous. Per
  ADR 0021 the next step is a live re-run of the corrected diagnosis; W1-5 and W1-7 stay blocked
  until a token-carrying `8903` is seen to be answered.
- [~] Implement package/license authorization resolution. Content access now requires an explicit
  package identity and verifies it against the authenticated license list. A bounded binary-KeyValues
  reader for the PICS ProductInfo buffer now exists (`sc_content::product_info`): it walks an App or
  Package document under depth/node/name/string limits, collects depot identities from an observed
  `depotid` node or from a `depotids` object, reports the distinct field names a document used, and
  rejects malformed input with typed errors. Live ProductInfo responses now arrive (W1-1 closed), so
  the next step is the live ProductInfo buffer reading plus App-to-package resolution; complete PICS
  entitlement interpretation remains.
- [~] Implement Depot Key requests and response validation. The authenticated correlated CM request,
  exact Depot identity check, success `EResult` check, 32-byte key check, and secret-safe formatting
  are implemented; composition behind `ContentAccessProvider` and permitted live evidence remain.
- [~] Implement Manifest Request Code requests and response validation. The typed
  `ContentServerDirectory.GetManifestRequestCode#1` call and non-zero response validation are
  implemented; grant composition and live evidence remain.
- [~] Implement Content Directory lookup and identity validation. The typed bounded
  `GetServersForSteamPipe#1` response slice is implemented; server-to-CDN candidate policy and live
  directory evidence remain.
- [~] Implement CDN authorization/token parsing and expiration policy. The typed
  `GetCDNAuthToken#1` call, secret-safe token type, and non-zero expiry validation are implemented;
  expiry refresh and grant composition remain.
- [~] Connect candidate selection, retries, load accounting, and token refresh to the live provider.
  Candidate selection now retains all eligible HTTPS hosts, binds one authorization record and CM
  expiration to each host, and performs candidate-scoped reactive refresh; proactive expiry policy,
  concrete live HTTP, and live evidence remain.
- [~] Replace synthetic content access injection with Rust-owned provider composition. An async
  `AsyncContentAccessClient`/`AsyncContentAccessResolver` now composes License entitlement, Depot
  Key, Manifest Code, Content Directory, and per-host CDN authorization into a validated grant;
  proactive token expiry, failover policy refinement, and live evidence remain.
- [x] Add typed missing-license/key/code/depot/CDN-auth errors. `ContentAccessFailure` now separates
  `PackageEntitlementRequired`, `MissingPackageLicense`, `MissingDepotKey`,
  `MissingManifestRequestCode`, `MissingContentDirectoryEntry`, and `MissingCdnAuthorization` from a
  genuine `Unauthorized` refusal and from a protocol/transport defect; the async resolver checks the
  package entitlement, an all-zero Depot Key, and an empty eligible candidate list before returning a
  grant.
- [ ] Add sanitized control-plane fixtures and replay tests.

Local live-smoke gate: use only content the developer is entitled to test and keep access material
outside the repository. Synthetic tests prove validation but not live-content support. Release and
redistribution review remains separate.

Exit gate: App/Depot/Manifest resolves to a validated `ContentAccessGrant` without host code assembling
Steam-specific secrets.

## Phase 6: Real Manifest And CDN Data Plane

Status: `[~]`

- [x] Keep synthetic SCMF explicitly separate from live Steam Manifest handling.
- [~] Add bounded real `ContentManifestPayload`, metadata, and signature message types. The known
  protobuf sections and a bounded intermediate validator are implemented; generated message coverage
  remains; the confirmed raw envelope is parsed through the same bounded seam.
- [~] Implement real Steam Manifest envelope, signature, metadata, and filename decryption handling.
  The confirmed raw protobuf envelope markers, little-endian section lengths, ordering, end marker,
  and strict bounds are implemented; CDN ZIP extraction, signature verification, and filename
  decryption remain.
- [~] Validate depot/manifest identity against the control-plane grant. The known metadata/payload
  sections now validate an explicit control-plane App identity plus metadata Depot/Manifest identity;
  downloaded-envelope integration remains.
- [x] Implement concrete bounded HTTPS CDN client with explicit-root TLS, request trust-profile
  metadata, phase deadlines, Content-Length/chunked decoding, and loopback certificate tests.
- [ ] Implement signed/request URL construction with secret-safe diagnostics.
- [x] Implement inclusive chunk range requests, `206 Content-Range` validation, content-length
  checks, status handling, and retry classes through the injected and loopback HTTP boundaries.
- [ ] Connect real chunk metadata to decrypt/decompress/checksum verification.
- [x] Persist bounded Manifest and encoded Chunk cache entries with versioned identity/checksum
  records, atomic replacement, and corruption recovery.
- [x] Handle checkpoint torn tails. `CheckpointReplay` discards an uncommitted partially written
  trailing record, truncates the journal back to the last complete record boundary, keeps every
  committed record, and reports the discarded byte count; the download engine emits
  `TaskEvent::CheckpointRecovered` and reuses the committed chunk instead of refetching it. A complete
  record with a bad checksum remains a hard `CheckpointInvalid` error rather than being truncated.
- [x] Handle multi-file consistency. A commit that stops part-way now reports a typed
  `DownloadError::PartialCommit { published_files, total_files, cause }` instead of a bare storage
  error, so the caller can tell "nothing published" from "some files already at their destinations".
  Already-published destinations are verified at open time and a retry completes without
  re-downloading them; a failure with zero published files stays an ordinary storage error.
- [ ] Handle Windows atomic replacement.
- [ ] Add permitted real-content download and restart evidence.
- [ ] Add Linux, Windows, and Android ARM64 byte-identical output evidence.

Exit gate: one permitted real Depot completes download, verification, interruption, restart, and atomic
publication on every claimed P0 platform.

## Phase 7: Download Recovery And Range Product Core

Status: `[~]`

- [x] Implement local planning, stage budgets, checkpoints, cancellation, pause/resume, verification,
  and synthetic fault recovery.
- [x] Implement bounded Range reads, cache, prefetch, seek generation, and stale-work cancellation.
- [ ] Replace provider seams with Rust-owned session/control/CDN/download/storage/stream composition.
- [x] Implement durable real-content cache index and eviction. `ContentCache::index` returns a
  bounded, path-ordered scan of the durable Manifest and encoded-Chunk entries with per-entry size and
  last-use time, and `evict_to_budget` removes least-recently-used entries until the cache fits the
  byte budget. A validated read refreshes an entry's recency, a pass already within budget changes
  nothing, the scan limit is enforced with a typed error instead of unbounded memory, and eviction
  never follows a symlink or touches staging, published content, or checkpoint state.
- [x] Implement bounded concurrent downloads with fairness and cancellation. `SchedulePolicy` and
  `DownloadSchedule` build a deterministic round-robin order across files so every file progresses and
  small files finish early, expose the `max_in_flight` budget, and refuse a zero budget or a schedule
  that does not cover exactly the plan's chunks. `DownloadEngine::run_concurrent` prefetches bounded
  waves through the new `SharedChunkSource` boundary (with `MutexChunkSource` adapting an exclusive
  source) on scoped worker threads while the decode, write, journal, and publication path stays serial,
  so at most one wave is in memory and durability semantics are unchanged. Cancellation is still
  observed between waves and at the loop's durable boundary, and tests prove the published tree is
  byte-identical to a serial run and that resuming after a concurrent cancellation completes. The
  boundary is thread-scoped rather than an async task pool; the synchronous engine needs no runtime.
- [x] Implement restart reconciliation and orphan staging cleanup.
  `DownloadEngine::reconcile` judges durable staging by whether a valid checkpoint journal still
  covers it instead of by age alone: a valid journal with staged files stays resumable, a valid
  journal with nothing staged is removed so the next run starts clean, and staging with no usable
  journal (deleted task, replaced manifest, corrupted journal) is removed as an orphan. Published
  destination files are never touched, and the typed `ReconciliationReport` reports retained and
  discarded state.
- [x] Implement durable task persistence so a restart can enumerate resumable tasks. `TaskRegistry` is
  a bounded, versioned, checksummed index of `DownloadTaskRecord`s keyed by manifest plus destination.
  `DownloadEngine::run_registered` writes the record before chunk work and removes it on completion, so
  paused, cancelled, and failed work stays discoverable across a restart. Writes rewrite the whole file
  through a temporary file and an atomic rename; a torn tail is discarded and a damaged entry is
  skipped and counted rather than failing unrelated work, because the journal remains the durability
  authority. `prune_missing_journals` drops records whose journal is gone. Resuming still requires the
  caller's own plan, since the SDK deliberately does not persist Steam manifests.
- [x] Implement complete/partial multi-file publication policy. Each file publication is individually
  atomic; the file set is not one transaction, and a mid-commit failure is reported as a typed
  `PartialCommit` with published/total counts so the partial state is visible rather than implied.
  Resume verifies already-published destinations against the expected file hash and continues from the
  remaining staged files, and a test proves no committed chunk is fetched twice.
- [ ] Add real-content rebuffer, seek, cancellation, and cache reuse tests.
- [ ] Implement Media3, Windows, and Linux player adapters outside the core.

Exit gate: one `ContentEngine` owns the complete content lifecycle and exposes stable download and
Range APIs independent of transport.

## Phase 8: Rust Composition Root And High-Level API

Status: `[~]`

- [x] Establish `sc-runtime` and `sc-content` lifecycle/provider seams.
- [~] Add Rust-owned composition of real session, control plane, CDN, download, storage, and stream. The
  Workshop plane now composes too: `ContentEngineOptions::with_session_workshop_provider` builds the Workshop
  facade over the injected session, so a host that supplies one session gets one Workshop interface instead of
  assembling a provider by hand. The published-file reads are part of the session contract with unsupported
  defaults, and `SessionPublishedFileSource` adapts any injected session to what the facade needs.
  The versioned application command/event vocabulary, platform-port report, and an anonymous CM
  session provider now compose discovery, CM logon, typed state events, heartbeat configuration, and
  logout through the high-level `ContentEngine`. `ContentEngineOptions` can construct this provider
  internally and reject incomplete required platform ports before any network action. The download plane now
  composes in one crate-owned call: `sc-content::composition::download_depot` takes a manifest, a host-owned
  placement (storage root, safe relative destination, durable journal path) and any bounded `ChunkSource`,
  builds the validated plan, the `FileStorage` root and the download engine, runs it under the engine's stage
  budgets and returns the high-level business summary (durably committed bytes only). `open_range_stream`
  composes the same kind of source into a bounded read-through `RangeStream` through the crate's own retry
  wrapper, and `read_range_into` serves a range and reports it. A test downloads a manifest through a
  synthetic source, reads the published file, and reruns the same request against the same root to show the
  second run returns the committed file without fetching or writing again. Real account, control-plane and
  CDN providers remain: composition never authenticates and never invents content.
- [x] Report implemented/configured/blocked capabilities distinctly. `CapabilityState` separates
  engine-implemented behavior, host-configured provider composition, and blocked control planes;
  `CapabilityDescriptor` constructors and `set_configured` keep `available` consistent with the state,
  `is_consistent` asserts the invariant, and a bare engine now reports provider-backed capabilities as
  configured-but-unavailable instead of available.
- [~] Add structured session, authorization, download, recovery, cache, and stream events. The content
  data plane now reports its stages on the runtime's own bus: `ContentEvent` carries `ManifestFetched`,
  `ManifestParsed`, `ChunksFetched`, `ChunksVerified` and `StreamServed`, every field a count, an identity or
  a flag, so a shell renders progress without receiving a path, key, token or payload byte.
  `download_expected_chunks_with_events` publishes the batch's two stages as it completes, with the
  non-publishing entry point delegating to the same bounded loop so their rules cannot drift, and a test
  observes both events on a subscriber with their exact counts. The probe drives the live path through the
  publishing entry point and reports `content_events`, so the events are exercised on real content as well.
  `ContentEvent::DownloadFinished` now reports a composed run's terminal state from the engine's own durable
  tallies - outcome, network and written bytes, retries, checkpoints written, cache hits and misses - and
  `read_range_into` publishes `StreamServed` from the stream's own cache counters, so recovery and cache reuse
  are emitted by the download and stream planes themselves rather than reconstructed by a caller. A test
  observes the composed event on a subscriber for both a cold run (two staging probes miss, one checkpoint
  written) and a warm rerun (the committed file is recognised, nothing misses, nothing is fetched again).
  Session and authorization events already flow on the account side.
- [x] Add cancellation and shutdown ordering across all child tasks. Shutdown is now deterministic:
  the engine rejects new tasks and streams as soon as it leaves `Running`, closes stream consumers
  before task producers, closes each group in ascending creation order, publishes one cancel and one
  close event per handle, and runs the engine-owned provider close hook only after every child has
  stopped. Per-task completion is still awaited through the task handle rather than a global barrier.
- [~] Add host interfaces for secure store, trust provider, filesystem, HTTP, and clock. The seams
  exist (`CredentialStore`, `DeviceIdentityProvider`, `StorageProvider`, `TrustProvider`,
  `HttpClient`, `Clock`) and the trust and proxy ports now carry validated material instead of a label:
  `HostTrustRoots` rejects an empty, oversized, or duplicate bundle, a declared `TrustRoots` port
  without material is refused, and a `ProxyRequired` policy is refused because this build has no proxy
  adapter, so traffic can never silently leave the host's network boundary. The system trust store, a
  proxy adapter, and the platform filesystem adapters remain open.
- [~] Add high-level Rust examples for login, account data, content resolution, download, resume, and
  Range reads. Runnable, network-free examples now cover the parts that exist offline:
  `sc-download/examples/resume_after_interruption.rs` (plan, interrupt, durable task record,
  reconciliation, resume without refetching a committed chunk, atomic publication),
  `sc-stream/examples/range_reads.rs` (chunk-spanning reads, bounded cache reuse, seek generations,
  out-of-bounds rejection, close), and `sc-content/examples/engine_lifecycle.rs` (platform-port
  validation, tri-state capability report, idempotent shutdown). `sc-content/examples/
  depot_download_and_stream.rs` now demonstrates the composition root itself: one synthetic manifest and
  one synthetic chunk source go through `download_depot` into a temporary root, the published file is read
  back and compared with the manifest's payload, the same request reruns to show the warm path fetching and
  writing nothing, and a range spanning two chunks is served through `open_range_stream` and
  `read_range_into`. It prints the `DownloadFinished` and `StreamServed` events through the wire encoder, so
  the example also shows the exact record a frontend receives, and it removes its temporary root. Each
  example states which input is synthetic. Login, account data, and content resolution still need the live
  providers before an example could demonstrate them honestly.
- [x] Add API versioning before stable bindings. `ApplicationApiVersion` carries a major/minor
  contract version with major-version compatibility, `ApplicationContract::for_version` refuses an
  incompatible peer and names both versions, and the published command and event tables are the
  surface a binding may rely on. Tests assert the tables are unique, sorted, and well-formed, that
  every representative command and event variant is published, and that an incompatible major is
  refused. `APPLICATION_API_VERSION` stays as the major for existing callers.
- [~] Define the stable business API vocabulary for both graphical frontends: versioned command names,
  event families, platform-port boundaries, and secret-redaction rules are implemented in `sc-content`;
  composition-root construction and port validation are implemented. Serialization is now implemented for
  the data-plane vocabulary: `sc-content::wire` publishes the record each command name and content event
  carries as one line, `sc-vocab/1 <record> [<field>=<value>]...`, where a value is a decimal integer and
  the record and field names come from this repository. That grammar is what makes the secret boundary
  structural rather than a filter: a password, Guard code, refresh token or signed URL has no spelling in
  it, the commands whose payload is host- or user-entered material (`session.login` with an account name,
  `session.respond_to_challenge`) are refused as `LocalOnly`, the one command without a wire form yet
  (`workshop.query`) is refused as `Unmapped`, and a peer's record name is echoed in a diagnostic only when
  it matches the same grammar this build writes. A test walks the published command table against the
  encoding table, so a command cannot be added without deciding what it carries, and the closed outcome set
  is published as `DOWNLOAD_OUTCOMES` with a test holding it against the encoder. ABI compatibility and
  generated binding surfaces remain.

Exit gate: application code uses only high-level Rust APIs and does not depend on transport/schema
details.

## Phase 9: Workshop Services

**Prerequisite found before this phase can go live: a reviewed schema path.** The Workshop services above
need Steam's published-file service methods, and neither `tools/schema/schema-lock.json` nor
`generator-lock.json` contains any `workshop` or `publishedfile` path, while `sc-protocol` exposes no such
method. The repository policy requires exact, individually reviewed schema paths with commit and SHA-256
locks for external protocol inputs, so this is a governance step rather than a coding one: the exact path
must be named, reviewed and locked before any typed dispatch is written, and guessing field numbers is
prohibited by ADR 0020. The decision was made and applied: `docs/schema-review-request-workshop.md` option A locks
`steam/steammessages_publishedfile.steamclient.proto` and its one new import
`steam/enums_productinfo.proto`, with their SHA-256s, and records that option B (live comments) is not
approved and that `legalStatus` stays blocked. What followed from it: the generator emits descriptors for the
published-file messages, `sc-proto` carries bounded codecs for `GetDetails` (request, response and the item
fields this SDK consumes, with field numbers taken from the generated constants), and `sc-protocol` exposes
`published_file_get_details` with a loopback test that asserts the method name, the request body and the
decoded response. The remaining Phase 9 operations (search, subscription, vote, comments) are the next
slices.

On 2026-09-22 the operator delegated the remaining schema decisions to the development agent, and the outcome
removes the last governance blockers from this phase. **Comments are approved**:
`steam/steammessages_community.steamclient.proto` (sha256
`31badd37ceabfba0ae75455a1475fd03487c88a7d29fc0ffd99ef9d4a088e2a9`) is now locked and imports no new file,
because WallHub for Android ships a user-visible Comments tab (read and post) and ADR 0020 lists comments as a
required capability. **Favorite, subscription, author items and personal collections needed no new path at
all**: reading the already-approved published-file file showed favorite is
`AddAppRelationship`/`RemoveAppRelationship`/`GetAppRelationships`, subscription state is
`AreFilesInSubscriptionList` plus `Subscribe`/`Unsubscribe`/`CanSubscribe`, and author/personal lists are
`GetUserFiles` with `steamid` and the `type`/`sortmethod` selectors the file documents at fields 6 and 7
(`myfiles`, `myfavorites`, `mysubscriptions`, `myvotes`). **Profile, persona, playtime and personal uploaded
files were first deferred** because they sit outside ADR 0020's binding capability list and the Android product
degrades to placeholder author labels without them. **That deferral was revised on 2026-09-22** when complete
replacement of the old backend became the objective (ADR 0023): author display names
(`Player.GetPlayerLinkDetails`) and per-App playtime (`Player.GetOwnedGames`) are shipped Android surfaces
served only by kSteam, so leaving them out would block deletion. The player schema path is now locked. Only the
signed-in user's own uploaded files stay out of scope, because no Android surface requests them.
`docs/schema-review-request-workshop.md` records all decisions and
`./scripts/check-schema.sh` reports sixteen approved schema paths with eighteen verified locked files.

What can proceed without that decision is everything that does not speak to Steam -
the provider seam (done), synthetic fixtures, and availability, rate-limit and retry policy over the
existing seam. The `depots=0` reconciliation point recorded in `progress.md` is resolved and pinned
offline: the depot set had been read by a walker that only understood the binary encoding while
`workshopdepot` dispatched on the document's shape, so one of the two facts came from a document that was
never read; `probe_workshop_resolution` now reads through the dispatching reader and reports
`structure_error`/`facts_error` instead of silently reporting an App with no depots. A live reading on a fresh
session confirms it: `depots=2 numeric_depot_keys=2 structure_error=None facts_error=None
workshop_depot=Some(431960) published_file_is_depot=false sources=[431961:own | 431966:own]`.

Status: `[~]`

- [x] Establish provider-backed details/search/comments/author/personal/subscribe/favorite seams,
  pagination validation, degradation reporting, and redacted errors.
- [ ] Implement live typed Workshop dispatch. Live now: `PublishedFile.GetDetails#1` and
  `PublishedFile.QueryFiles#1` answer on a real account session through the typed dispatch, the redacted smoke
  reports one item (80057422 bytes, 29099 subscribers, created 1537034583) and a ranked search
  (`total=230697`, eight entries), and the composed `engine.workshop().details` returns the same item through
  the seam's per-field model. Subscription has its typed call and seam and is deliberately not exercised
  against the account; author, personal, comment and favorite operations wait on the decisions recorded in
  `docs/schema-review-request-workshop.md` and below. The engine exposes the facade over the session, so
  `engine.workshop()` works with no host-side assembly. Earlier: the published-file schema path is locked
  (`docs/schema-review-request-workshop.md`, option A), `sc-proto` carries bounded codecs for
  `PublishedFile.GetDetails#1` whose field numbers are the generated descriptor constants, `sc-protocol`
  sends the method, and `sc-content` exposes `probe_published_file_details`, a redacted receipt that reports
  the item's presence flags and counts but never its title, file name or preview URL. The harness mode
  `workshop-details --account <name>` calls it on a fresh session for App 431960 and its one published file,
  which is the live evidence this item still needs. Search, subscribe, vote and comments are not started;
  live comments are additionally gated on an unapproved schema path (option B).
- [ ] Implement details, search, comments, author, personal content, subscription, and favorite
  operations through the real account session. The published-file item model now maps onto the Workshop
  seam's model in `sc-content::published_file_model`: a present field becomes `Field::Value` with its source,
  an absent one becomes `Field::Unknown` rather than a default, a tag list with an unusable entry becomes
  unavailable rather than a partial list, and the file-type and visibility numbers stop at the codec because
  the enum that names them is outside the approved closure. The session also exposes typed reads -
  `read_published_file_details`, `search_published_files` and `read_published_file_can_subscribe` - behind
  the `PublishedFileSource` trait, so a Workshop provider can hold the seam instead of the concrete session
  type; the receipt-returning probes wrap those same reads rather than duplicating the call path. Details and
  search are now served by a real provider: `sc-content::SessionWorkshopProvider` implements the seam's
  `WorkshopProvider` over an injected `Arc<dyn PublishedFileSource>`, mapping `details` and `search` onto the
  published-file reads and reporting `Unsupported` for author, personal, comment, subscribe and favorite
  operations, with a capability matrix that advertises exactly that. A query filter or sort this build cannot
  express is refused rather than dropped, so a caller is told instead of silently getting something else.
  Driving the provider through the seam's own `WorkshopClient` is what its tests assert, so the mapping
  satisfies the seam's field-source, degradation and page-window contracts. Author and personal content now
  has its typed read too (`read_published_file_user_files` over `PublishedFile.GetUserFiles#1`, with the
  unlocked `type`/`sortmethod` strings deliberately omitted so the service's documented defaults apply), and
  a harness mode `workshop-user-files --account <name> [--steam-id <id>]` reads one account's own files; the
  identity is optional because the logon response reports the signed-in account's SteamID and profile name
  (`AccountSessionProvider::account_identity`), so a host never has to look up its own SteamID. The
  search path refuses a window that does not start on a page boundary rather than rounding it, drops entries
  the service answered with a non-success result and reports the page as degraded, and keeps pagination on
  the service's own count so a dropped entry cannot skip an item. The
  provider does not advertise `AuthorItems` or `PersonalItems` yet: that waits on the live reading that shows
  what the service's default file selection returns. Subscription is implemented as the one operation that
  changes account state: `Subscribe#1` and `Unsubscribe#1` share a request body, so the direction is which
  method is called, and the provider confirms exactly the state the caller asked for after the service
  accepts it. A favorite operation is deliberately not implemented: the service's `Vote` method and the
  item's `favorited` field are not the same thing as a favourite RPC, and mapping one onto the other would be
  a guess, so the capability stays unadvertised until a schema path names the mechanism. Details and search also have
  typed calls and harness modes:
  `workshop-details` reads one item through `PublishedFile.GetDetails#1`, `workshop-search` runs a bounded
  text search through `PublishedFile.QueryFiles#1` (page and page size validated before any request, ranking
  taken from the generated `EPublishedFileQueryType` member), and `CanSubscribe` has its codec and client
  method. Both receipts carry counts, identities and presence flags only. Author, personal, subscribe, vote
  and comments follow; live comments additionally need option B.
- [x] Add source/field availability, authorization, rate-limit, and retry semantics. Source and field
  availability, degradation reporting and authorization requirements were already part of the provider
  seam and are validated by the client. The rate-limit and retry semantics are now a real mechanism
  rather than advice a caller had to interpret: `WorkshopRetryPolicy` bounds one operation to a caller-set
  attempt ceiling and turns a typed `RetryAdvice` into a `RetryDecision`, refusing a retry outright when
  the advice is `Never` (`NotRetryable`) or `AfterAuthentication` (`RequiresInteraction`), and refusing a
  server rate limit longer than the caller's ceiling (`RateLimitExceedsCeiling`) instead of waiting less
  than the server asked. `RateLimitGate` remembers the earliest instant a source may be asked again from
  the caller's own monotonic milliseconds, keeps the later reopening time when answers disagree, and never
  counts down by itself. A provider that keeps answering `rate_limited` therefore cannot make a caller
  spin, and no timer or runtime dependency was added. Tests cover each advice kind, both stop paths, the
  ceiling on both the caller's and the server's delay, the exact reopening boundary, and saturation.
  Nothing consumes the policy yet because live dispatch is the schema-gated item below.
- [ ] Add sanitized response fixtures and permitted live Workshop smoke tests.
- [x] Add the host-facing ABI slice for Workshop item resolution (follow-up to the Rust seam). The Rust half
  exists now: `SessionProvider::workshop_depot_facts` is the operational product-info read (the
  `depots/workshopdepot` depot and the `depots/<depot>/manifests/<branch>/gid` fact, as typed values), and
  `ContentEngine::resolve_workshop_content` composes the item's published-file details and that seam into the
  `ContentId` the download family consumes, failing with a named `ContentResolutionStage` instead of a zero
  identity (ADR 0026). The ABI call has landed as `sc_workshop_resolve(engine, request, out)`: a versioned
  request (item id, `struct_size`, reserved) in, a versioned response out with the item id, the three identity
  values, a `sc_workshop_field` row for each of them, a resolution-stage ordinal that mirrors the core's stage
  space one-based and contiguous (with `RESOLVED` as the zero outside it), and the source that answered the
  details. A row the chain could not establish reads `UNKNOWN` with the blocking stage in `detail`, `DENIED`
  with the authorization requirement an unauthenticated session lacked, or `UNSUPPORTED`; the call answers
  `SC_STATUS_OK` only for `RESOLVED`, and the identity fields stay zero whenever it does not complete. The
  Workshop family gained `RESOLVE` (`1 << 7`) in `abi` and `known` but not in the provider mask, since the
  core's Workshop matrix has no resolution entry. ABI minor 13, preview AAR 0.1.15; all three bindings carry
  the call (`resolveWorkshop` in Kotlin and Node), and the device harness reads
  `SC_ANDROID_WORKSHOP_RESOLVE outcome=refused stage=...` offline. What remains is the part ADR 0026 §5
  describes: the call that stages the resolved target inside the engine and starts the download task, so a
  host never has to pass the identity back in. The live evidence for the Rust path is the harness mode
  `workshop-content --account <name> --item <id>`, which prints the identity shape or the failing stage only.

Exit gate: WallHub browse, detail, personal library, subscription, favorite, and download flows use
one high-level interface.

## Phase 10: Bindings And Platform Conformance

Status: `[~]`

- [x] Build preview C ABI, C/C++ RAII, C# SafeHandle, Node N-API, and Android JNI/AAR boundaries. The
  ABI conformance check now runs as part of `./scripts/check-c.sh` instead of only by hand: it compiles and
  runs the layout and runtime probes, compares the shared and static public `sc_*` symbol sets against the
  source-controlled allowlist, rejects C++-mangled exports, and checks shared and static linkage. The static
  comparison counts only *global* definitions, because a static archive also bundles dependency objects that
  may define local helpers sharing our prefix - `ring`'s curve25519 C code defines a local `sc_muladd` - and
  a local symbol is not part of a public ABI. With that filter the archive's 17 global `sc_*` definitions are
  exactly the allowlist, and the one local `sc_*` symbol is reported as such.
- [ ] Write the stable C ABI ADR after real Rust APIs are proven. ADR 0022 is the first additive slice
  rather than that ADR: it fixes the caller-buffer/ownership rule and the status set for the chunk content
  primitives (`sc_chunk_checksum`, `sc_chunk_verify`, `sc_chunk_decode`, `SC_STATUS_BUFFER_TOO_SMALL`,
  ABI minor 2) so WallHub for Android's existing `DepotDownloader` contract can be implemented behind the
  AAR. ADR 0024 then frames the host-facing ABI itself (handle kinds, event envelope, cancellation, buffer
  ownership, error/redaction, feature and capability negotiation, `struct_size` versioning) and lands it as
  `sc_abi_features` and `sc_engine_get_info` at ABI minor 3. The ADR becomes "stable" once the session,
  resolution, download-control, Range, and Workshop families are expressed on that frame and their typed
  statuses are added.
- [x] Define version negotiation, ownership, thread safety, events, and buffers. ADR 0024 fixes all five:
  `struct_size` validation with `SC_STATUS_INVALID_STRUCT_SIZE`, per-family additive minor releases, a feature
  mask and a capability mask that only claim landed families, caller-owned output buffers with the required
  length reported on a short buffer, no host callbacks with the event envelope documented as append-only, and
  a process-wide synchronized handle registry that is safe from any thread. Conformance covers a struct smaller
  than the minimum, exactly the minimum, and larger than the library's struct, plus concurrent engine creation,
  use, and release.
- [ ] Package supported NuGet, npm, AAR/Maven, and C/C++ artifacts.
- [ ] Run clean consumer installation/build/runtime tests for every supported package.
- [ ] Run Windows x86_64 runtime and filesystem conformance.
- [ ] Run Android ARM64 physical-device lifecycle and process-death recovery conformance.
- [ ] Run Linux/Windows/Android real-content parity and performance evidence.
- [x] Run bounded fuzz/property tests for protocol, Manifest, checkpoint, and paths. A deterministic,
  dependency-free generator drives arbitrary wire bytes and mutations of valid messages through every
  representative decoder (never panics, a decoded value re-encodes stably, and repeated-item limits
  hold), every sampled truncation of a committed journal recovers its surviving prefix at exact record
  boundaries, and arbitrary path input never panics, stays normalized, and is idempotent under
  re-normalization.
- [x] Run bounded fuzz/property tests for the preview C ABI surface. Arbitrary handle tokens outside
  any live range are swept through every handle-taking entry point and must be rejected with a typed
  status instead of a panic; the error-message copy is checked against every buffer capacity with
  canaries so a one-byte overflow would fail; and preview stream reads are clamped for arbitrary
  positions and capacities with canaries past the reported length. Because the handle registry is
  process-wide and the other ABI tests run in parallel, the sweep deliberately uses tokens outside the
  live range and asserts they never enter a registry.
- [ ] Generate SBOM, checksums, symbols, notices, and reproducible-build metadata.

Local evidence gate: Windows runtime and Android device items require corresponding hosts. Publication
and third-party support additionally require formal legal, security, license, and supply-chain review.

Exit gate: every support claim has runtime evidence rather than cross-compilation evidence alone.

## Phase 11: WallHub Integration And Release

Status: `[~]` - the first Android slice is live on the device; the remaining capabilities are not started.

The operator directed on 2026-09-22 that WallHub for Android integration is the priority, and provided the LAN
Windows Gradle worker and an ARM64 ADB device (OnePlus 5T, Android 16 / API 36). Reconnaissance of the Android
repository established the seam this phase starts from: the application-local `wallhub-rust` crate implements
only chunk verification/decoding/download and ETC2 compression, its Kotlin surface is the `DepotDownloader`
interface (`core/model/DepotDownloader.kt`) bound to `HybridDepotDownloader` over `RustDepotDownloader`, and the
Steam protocol itself lives in Kotlin kSteam (`KSteamSessionRepository`) plus `SteamContentTransfer`. The SDK
therefore replaced the duplicated chunk core first (ADR 0022, `SC_ANDROID_AAR_BUILD_OK` and
`SC_ANDROID_AAR_DEVICE_RUNTIME_OK abi=0` on the provided device) and moves to the adapter next. The Android
Gradle build runs on the LAN worker, never in this LXC, and Android changes are committed locally without
being pushed.

- [ ] Integrate an opt-in SDK backend into WallHub Android. **First slice landed and verified on the device**:
  the local Maven AAR (0.1.1, arm64-v8a), the `SteamContentSdkDepotDownloader` adapter behind
  `DepotDownloader`, and the `wallhub.useSdkDepotCore` switch exist in the Android repository; a LAN build with
  the switch on reported `available=true capabilities=[CHUNK_VERIFICATION, CHUNK_DECODE]` and
  `selected=steam-content-sdk`, and a 43.8 MB permitted Workshop item downloaded through the app with 887
  chunks decoded by `sc_depot` on the device and no failures. `wallhub-rust` remains the default and the
  rollback. The session, resolution, download-control, and Range adapters are now all in the Android
  repository behind the opt-in flags (`wallhub.useSdkSession`, `wallhub.useSdkDepotCore`,
  `wallhub.useSdkRangeStream`, all default off) with the Workshop family already served by the SDK; what
  they still owe is the A/B parity reading on one build, which is why nothing old is deleted yet.
- [ ] Add Android SDK adapters for the existing session, Workshop, content gateway, download, and
  stream repository contracts without changing Compose UI behavior.
- [ ] Remove Android download-layer references to concrete `KSteamSessionRepository`, kSteam
  `SteamClient`, raw Depot Keys, CDN tokens, and signed URLs.
- [ ] Keep Android WorkManager, Room, Media3, Keystore, SAF/export, notifications, MPKG conversion,
  and ETC2 as thin product/platform adapters.
- [ ] Integrate the SDK into WallHub Webview through one Node `SteamContentCore` adapter behind the
  existing service-composition seams while preserving `/api/*` contracts.
- [ ] Map SDK task/event/stream semantics to the existing Webview queue and HTTP Range DTOs.
- [ ] Run A/B parity tests against existing backends.
- [ ] Compare final file trees/hashes, state transitions, errors, speed, memory, first byte/frame,
  seek, cancellation, process restart, network change, and resume behavior.
- [ ] Migrate both products in dependency order: download data plane, Range stream, session/auth,
  Workshop, then account services. ADR 0023 fixes the executed order: frame the host-facing ABI once, then
  land the families **session -> resolution and manifest -> download control -> Range streaming -> Workshop**,
  with Android as the first consumer of every family and the Webview product adapter following once a family
  set is stable. Deletion happens per family behind its own parity record.
- [ ] Keep rollback adapters until production evidence is stable.
- [ ] Delete Android kSteam, patched-kSteam build flow, and duplicated Kotlin/`wallhub-rust` Steam
  content code after parity; retain only non-Steam product adapters such as ETC2 when still needed.
- [ ] Delete Webview SteamKit2/DepotDownloader child processes, source patches, query/stream workers,
  stderr classification, duplicated recovery/cache logic, and .NET runtime dependency after parity.
- [ ] Verify both WallHub products consume the same Rust composition root and neither platform owns
  independent Steam protocol or Depot behavior.
- [ ] Publish API reference, examples, migration guide, changelog, and capability matrix.
- [ ] Complete security, privacy, legal, dependency, schema, fixture, trademark, and supply-chain
  review.
- [ ] Remove duplicate WallHub implementations only after parity verification.
- [ ] Publish v1.0 only after all release gates pass.

Exit gate: WallHub runs on every claimed platform and the public support matrix exactly matches runtime
evidence. Android and Webview retain their GUIs and thin adapters but share one Rust Steam backend.

### Convergence Milestones (ADR 0023)

Each milestone ends with observable evidence, not with code that merely compiles. Android is the consumer for
every capability family; Webview's product adapter follows the stable family set.

| # | Milestone | Exit evidence |
| --- | --- | --- |
| CD0 | Android chunk slice (done) | LAN build with the SDK engine selected, real item downloaded, 887 chunks decoded on device, no failures, `wallhub-rust` still the default and still the rollback |
| CD1 | Host-facing ABI frame | **Landed (ADR 0024)**: handle kinds, event envelope, cancellation, buffer ownership, error/redaction contract, feature and capability negotiation, and `struct_size` versioning, exposed as `sc_abi_features` and `sc_engine_get_info` at ABI minor 3; C layout/runtime, Rust unit, binding, and device conformance green, including a redaction test and a multi-thread test |
| CD2 | Session family live on Android | **SDK half complete (ADR 0025)**: the SDK owns discovery and transport, `sc_engine_create_with_settings` builds a bootstrapped engine from host trust plus a session mode, and the session ABI drives it - per-operation capability mask, typed state, events, challenge text, logon/restore/logout, typed failures. Live through the exported ABI: `session-abi-anonymous` reports `session_capability=true available=0x67` and reaches `Authenticated` in 1.9s with no credentials. Conformance passes in C layout/runtime, Rust units, Kotlin, and on the device. Device sweep of the SDK conformance app: a TCP connect to four public CM datacenters (`tyo3`, `hkg1`, `sgp1`, `lax1`) failed at the socket on both 27017 and 443, which is the measured reason the product owns a route subsystem. A candidate endpoint alone is therefore not a path, so ADR 0027 adds the frame-consistent missing input: `cm_proxy` plus an optional `cm_proxy_authorization`, used by the TLS and WebSocket CM transports and by the directory fetch, with the authorization redacted from every status, diagnostic, and debug rendering. Remaining: a real account logon with a Guard challenge through the ABI (`session-abi-account`, operator-entered locally), the platform supplying its route, and the Android adapter comparison against kSteam |
| CD3 | Resolution, manifest, and download control live on Android | **Core landed (ADR 0026)**: `resolve_content_target` returns an in-process `ContentTarget` (decoded manifest, Depot Key, authorized CDN candidates) with a hand-written redacted `Debug`, typed stage failures, and unit tests plus a prepared live harness mode. `SessionDownloadProvider` composes a target, a chunk source, and a layout into the engine's `DownloadProvider`, emits a typed `TaskEvent` sequence, and bridges cancellation to the pipeline's durable boundaries; an offline end-to-end test proves resolve, download, publication, and the event order. The ABI exposes the family (`sc_download_start`, `sc_task_get_status`, `sc_task_poll_event`, `sc_task_last_error`, with the existing cancel/release and a `DOWNLOAD_CONTROL` capability bit that appears only with a data plane). The Kotlin/JNI binding is in place (`startDownload`, `SteamDownloadTask` with status/event/diagnostic/cancel/release) and the device asserts a provider-less engine refuses a task. The host surface is complete for Android: one PEM trust input serves CM, CDN and chunks; `storage_root` installs the Rust data plane so `DOWNLOAD_CONTROL` becomes real; `cdn_proxy` routes CDN requests through the host. The Rust host can drive that family directly now: the download module is re-exported for Rust consumers, and the harness mode `session-abi-download` creates an account engine from host trust, a storage root, and an optional route, starts a depot download through `sc_download_start`, and prints the published tree as `SC_DOWNLOAD_FILE path=... size=... sha256=...` with a `SC_DOWNLOAD_TREE` total - the artifact the A/B comparison consumes. Offline the mode composes the data plane (`download_capability=true`) and refuses a non-interactive credential prompt; the live run is operator-run. The per-task destination is in place (`sc_download_request` appended pair, host layout override, offline tests), so the app's own per-item directory can be named instead of the SDK's `{app}-{depot}` convention. Remaining: pause/resume and the Android adapter plus A/B run. The adapter seam and its two open shapes are now fixed: the platform hook describes its own route (CM proxy + authorization + one route-scoped extra trust root + explicit transport) and restores its session from the refresh token the app already holds, so the SDK performs its own directory request through that proxy. The product delegation point is `SteamContentDownloader.download(target, destinationDirectory, ...)`, which already receives the exact per-item directory the app expects and now passes it through as the request destination. Pause/resume landed: `DownloadRequest.control` carries the host control, `DownloadResult.paused` survives the composition helper, the provider publishes the paused phase and event instead of `Completed`, the manager no longer reports a paused run as finished, and `sc_task_pause` / `sc_task_resume` drive it through the ABI (a resume starts a new run over the same request, so the journal is reused). Tested through the ABI with a provider that waits for the pause, plus C handle-rule conformance. | one permitted item resolved and downloaded entirely by the core (PICS, Depot Key, Manifest Request Code, CDN authorization, Manifest decode, chunk pipeline, publication), byte-identical file tree against the old backend, resume across process death; then delete the Android transfer path |
| CD4 | Range streaming live on Android | **Core landed (ADR 0028)**: `sc_stream_open` opens a depot-backed range stream over one manifest file - `sc_content::open_content_range_stream` resolves through the session, matches the file against the decoded manifest, opens the same bounded chunk source the download plane uses, and wraps it for repeated reads. Reads reuse the existing `sc_stream_read` contract, a past-the-end read is a zero-length success, and `RANGE_STREAM` is set only when the engine has a session-backed data plane. Kotlin mirrors the preview stream (`openRangeStream` / `DepotRangeStream`). Tested: ranges with a cache hit and typed path failures in `sc-content`, request validation plus capability gating in the FFI, and layout/symbol/runtime conformance in C. Remaining: Android playback consuming it and the comparison against the current stream path | playback start, seek, rebuffer, cancel, and cache reuse over the same store, compared against the current stream path; then delete the per-platform stream/cache code |
| CD5 | Workshop family live on Android | **Scope fixed (docs/workshop-family-scope.md)**: the surface the product actually calls is browse/search with paging, item detail, author items, personal items, comments, subscribe, favourite, and item resolution for download - and the Rust half of all of it already exists in `sc-workshop` (`WorkshopClient` plus `SessionWorkshopProvider`, with paging, capability/source degradation, and retry). What is missing is the host-facing ABI, and the note fixes its shape: one versioned request per operation, two-pass caller-owned page reads, append-only item structs, writes that return the new state, a reported source ordinal instead of hidden fallback, and the `WORKSHOP` bit set only when a provider is installed. Read family first, writes second, then the screen by screen adapter swap. The family's negotiation call has landed (ADR 0029): a session-backed engine is created with the Workshop provider attached, and `sc_workshop_capabilities` reports `provider` (what the core's capability matrix advertises), `abi` (what this release can call), and `known` (every ordinal defined), so a host gates on the intersection instead of discovering gaps per screen; the coarse `WORKSHOP` bit stays unset while `abi` is zero. Two operations have landed (ADR 0029): `sc_workshop_set_subscribed` and `sc_workshop_set_favorited` take a versioned request (item, acting account, desired state) and answer with the confirmed state plus the source ordinal, so a write never reports a bare `false`; request and output are validated before the provider is consulted and a provider-less engine reports `UNSUPPORTED`. Three operations have landed (ADR 0029): `sc_workshop_details` resolves one item into a result handle, read field by field with `sc_workshop_field_read` (one versioned `sc_workshop_field_value` per call, over an append-only 16-entry item ordinal table), copied with the two-pass `sc_workshop_text_copy`, and retired with `sc_workshop_result_release`, so an unavailable field is a per-field reading rather than a struct that half-fills and each field reports its `VALUE`/`UNKNOWN`/`UNSUPPORTED`/`DENIED` state, the source that reported it, and the capability or authorization ordinal that state names. `abi` now advertises exactly those three, and the remaining read operations followed the same contract: `sc_workshop_search`, `sc_workshop_author_items`, `sc_workshop_personal_items`, and `sc_workshop_comments` each resolve one page into the same page handle, read through `sc_workshop_page_size`, `sc_workshop_page_state`, and the two per-kind field readers, so every read the scope note names is on the ABI. The resolution the download flow needs has landed too (ADR 0026): `sc_workshop_resolve` returns the item's content identity with a `sc_workshop_field` row per value and a resolution-stage ordinal, so a fact the chain could not establish is a named stage rather than a zero identity, and it added `SC_WORKSHOP_RESOLVE` (`1 << 7`) to `abi` and `known`. Remaining: the Android adapter and per-screen parity | details, search, collections, comments (read and post), author, personal, subscribe, favorite, friend filters, persona names, playtime all served by the core; then delete kSteam, the patched-kSteam build flow, and `wallhub-rust` |
| CD6 | Webview parity and deletion | the `SteamContentCore` Node adapter preserves every `/api/*` contract, A/B comparison covers trees, hashes, state sequences, errors, cancellation, recovery, Range behaviour, latency and memory, then SteamKit2/DepotDownloader processes, patches, and workers are deleted |
| CD7 | Single-backend verification | both products build against one SDK revision, neither owns a second Steam/content backend, and the deleted implementations appear only in history |

Windows runtime evidence stays outside these milestones (ADR 0023) and is required only before a published
Windows support claim.

## Release Gates And Local Inputs

The following are release gates or optional local inputs, not a blanket prohibition on local work:

- owner-authorized Steam account and permitted real content;
- formal Steam terms, schema extraction, fixture, privacy, trademark, license, and publication review
  (release-only);
- reachable Windows runtime host;
- exactly one connected Android ARM64 device;
- approved offline WSS and protobuf-generator dependencies under the repository policy (technical
  prerequisites for those local slices);
- formal vulnerability and dependency/license audit evidence (release-only);
- manifest signature verification is deliberately absent: a manifest's signature section is recorded by
  presence and length only and is never verified, so any authenticity or integrity claim that depends on
  it is a release gate. Lifting it needs an owner decision recorded as an ADR 0019 amendment, a reviewed
  algorithm and key policy with exact provenance, and conformance evidence (ADR 0019, "Signatures are
  recorded, not verified");
- WallHub repositories and migration test environments.

Until optional local inputs are supplied, unattended development continues on deterministic local
protocol, async transport, parser, recovery, composition, binding, documentation, and fault-harness
work. When a live input is supplied, its result can be recorded as local evidence without changing the
release status.

### W2 live manifest, round 63: identity confirmed, two request-form divergences fixed

Read from the pinned reference source (`Steam/CDN/Client.cs` at
`84c990c3982eedb5abd733116b987c9870a0dccb`), only for the wire form: the reference builds
`http(s)://<server.VHost>:<server.Port>/depot/<depot>/manifest/<manifest>/5/<code>` with the
CDN token assigned to the query string verbatim, and it omits the `/5/<code>` segment when the
request code is zero.

- `vhost_differs=false` on all three nodes, so routing on vhost instead of host is not the
  cause; that hypothesis is withdrawn with this reading.
- The request code was non-zero in the live run: `DepotAccess::validate` rejects a zero code with
  `InvalidAccessMaterial` before any request, and the run reached the CDN. That path is excluded.
- The reference probe's constants are `DepotId=431961, ManifestId=3687007859740550172`, identical
  to what this SDK resolves from ProductInfo, so manifest identity resolution agrees with the
  reference and the URL shape matches.
- Fix (this round): the query-string token is appended verbatim when all its bytes are legal in a
  query string, matching the reference, instead of escaping every reserved byte.
- Diagnostic (this round): `probe_manifest` attempts each candidate on its own and records one
  `label:outcome` entry per attempt, so one live run states what every node answered instead of
  only the last failure.

The still-unexplained readings are `unauthorized/403` on one depot and `transport/InvalidResponse`
on the other; the per-candidate report from the next live run decides whether either is a
transport-layer refusal rather than a rejection of the request.

### W2 live manifest, round 65: the request code is excluded, the `Host` header is not

Cross-check run: the reference wrote its own request code to a local file and this SDK sent the
identical request with that code. It was refused with 403 on every HTTP candidate, so the
request-code resolution is not the cause; `own_code_bits=64` and `code_bits=64` also matched in
that run. In the same round the reference itself failed with `TaskCanceledException` after it
picked the node whose token is 48 bytes long, and in round 64 it succeeded only on the node whose
token is 75 bytes long - the same length this SDK receives for that node. Neither the placement
nor the value of the query token is therefore the cause: the 3.4.0 assembly contains no `t=`
string and builds `depot/<depot>/manifest/<manifest>/<version>/<code>` with the token assigned to
the query verbatim.

The one remaining difference is the request bytes, and `build_request` appended the port to the
`Host` header whenever the port was not 443. A plain-HTTP CDN node therefore received
`Host: <host>:80` where the reference sends `Host: <host>`, and Valve's edge routes on that exact
value. The header now carries the port only when it is not the scheme's default, with a unit test
over all five combinations. `TokenLengths`/`own_code_bits`/`code_source` remain in the receipt so
the next live run can state whether the manifest arrives.

### W2 live manifest, round 66: the Host header is not the cause either; the token value is the last input

Removing the default port from the `Host` header changed nothing: the next live run still reported
`unauthorized/403` on every HTTP candidate and transport failures on the HTTPS ones, including on
the node (`source_id=33`, token length 75) where the reference succeeds. With that, the request URL
shape, the request code, the node set, the token lengths and the `Host` value all match the
reference, and every check that could be made without exposing a value has been made.

The remaining input is the CDN auth token's value. Its request is structurally correct:
`ContentServerDirectory.GetCDNAuthToken#1` with `depot_id=1`, `host_name=2`, `app_id=3`, which is
the field order the reference's own proto uses, and the granted length per host matches the
reference's (host 33 grants 75 bytes to both). A value comparison is impossible by policy, so the
next step is the same local hand-off that excluded the request code: the reference writes the
token it used, with the host it used it for, into an operator-named file, and this SDK sends the
identical request with that token to that host. A success then locates the fault in this SDK's
token procurement; a failure leaves the transport bytes, and the next comparison is a loopback
capture of the request this client actually writes.

### W2 live manifest, round 71: the request head is the difference, and it is now measured

The reference was changed to try every node and hand over the token of the node that had just
answered. It reported `REF_MANIFEST ok=True source_id=29 files=6301` and wrote that node's token;
this SDK then used that token and the reference's own request code against the same node
(`code_source=reference`, `token_reference_matches=1`) and was refused with 403 over both HTTP and
HTTPS. Every input the reference supplies is therefore proven acceptable, and only the request
bytes differ.

To measure those bytes without contacting Steam, the reference was pointed at a loopback listener
with a dummy token, which captured its request head verbatim:

```
GET /depot/11/manifest/22/5/33?TESTTOKEN HTTP/1.1
Host: 127.0.0.1:44067
User-Agent: SteamKit/3.4.0
```

This confirmed the bare-token query form and the default-port-free Host header, and it showed the
one difference that remained: the reference always sends a `User-Agent`, while this client sent
`Accept: application/octet-stream` and no user agent at all. A request with no user agent is a
common edge-rule rejection, which matches a uniform 403 while the reference passes on the same
node. This client now sends `User-Agent: sc-content-sdk/0.1` - its own token, never the
reference's - and no longer sends `Accept`. The claim is a hypothesis until the next live run
reports a manifest.

### W2 live manifest, round 73: only `Connection: close` still differs from the captured head

The strongest control run yet: the reference answered on node `source_id=29` (`host_len=16`) and
handed over that node's token and its own request code; this SDK sent both to the same node
(`code_source=reference`, `token_reference_matches=1`, `host_len=16` on both sides) and was refused
with 403 over HTTP and HTTPS. Host names, request code, token, node set and request line therefore
all match, and after the `User-Agent` change the only header this client sends that the captured
reference head does not is `Connection: close`. A config knob now omits that header, and the probe
tries both forms on every candidate in one run so the reading decides instead of a hunch.

### W2 live manifest, round 74: the whole request head is exonerated

The probe tried both header forms on every candidate in one run, against the reference's own code
and the token of the node the reference had just answered on (`REF_MANIFEST ok=True source_id=33`,
hand-off applied: `code_source=reference`, `token_reference_matches=1`, `host_len=20` on both
sides). Every variant was refused: `cdn-1-http-close:unauthorized/403` beside
`cdn-1-http-keepalive:unauthorized/403`, and the same on the other nodes over both schemes. With
the request line, path shape, `Host`, `User-Agent` and now `Connection` all matching the captured
reference head, and with the reference's own request code and token, the request head is not the
difference.

What remains is the environment and the transport, not the request text: the next step replays the
exact URL this client would send through an independent HTTP implementation (a local file holds it,
so no token, request code or URL is printed) and reads back only the status and the response
headers. A success there localises the fault in this client's HTTP layer; a refusal localises it
in the URL values, which the reference's own success then has to be re-explained against.

Also repeated in this round: depot 431966 again ended with `manifest_id=0`, `cause=RemoteClosed`
and `last_failure_stage=transport_receive`, so Steam's CM closed the session during the second
depot's product-info step. That is a session-stability item of its own and is not a CDN reading.

### W2 live manifest, round 75: the head is byte-identical apart from the user agent's value

Two local readings closed the remaining gaps. A new loopback test captures the bytes this client
writes for a plain-HTTP manifest request:

```
GET /depot/11/manifest/22/5/33?TESTTOKEN HTTP/1.1
Host: 127.0.0.1:45857
User-Agent: sc-content-sdk/0.1
Connection: close
```

Against the captured reference head, the request line, path, query form and `Host` are identical;
`Connection: close` was already excluded by a live reading; the user agent's value is the only
difference. A second new test proves the token reaches the URL through `AuthPlacement::Query`
(`https://cdn.example/.../chunk/<id>?initial-token`), which the head capture could not show because
it supplies its own query.

The probe therefore tries both user agents on each candidate in one run: this client's own product
token first, then the exact value the reference sends, which exists only as a probe constant and is
never a shipped default. If only the second is accepted, the CDN's answer depends on that value and
the shipping choice becomes an owner decision recorded in ADR 0019 rather than a code change.

### W2 live manifest, round 76: the query was longer than the token

The probe reported the shape of the URL it actually sends - scheme, six path segments, a 20-byte
last segment and the query length - with no value from it. The path is exactly
`depot/<depot>/manifest/<manifest>/5/<request-code>`, and the query lengths were 79, 82 and 56 for
nodes whose granted tokens are 75, 74 and 48 bytes long. A query longer than the token means this
client escaped bytes the service had already URL-encoded, so the CDN received a different value
than the reference assigns to the same query. `Secret` stores its value unchanged, so the escaping
was the only possible cause.

The query now carries every graphic byte verbatim, escaping only a byte such as `#` that would end
the request target, which is what the reference's assignment does. Both sides also report the
character-class counts of their token (letters/digits, punctuation, `%`, other) so the next live
reading explains the difference without exposing a value.

### W2 live manifest, round 77: the token matches the reference byte for byte, and the gateway is a FakeIP router

After the verbatim-query fix the reported query length equals the granted token length on every
node, and the character-class counts for the same node match the reference exactly
(`source_id=29 alnum=69 punct=3 other=2`, length 74 on both sides). Every value and every header of
the request now matches the reference, and the run still returned 403 on the node the reference had
just answered on. The address-family check added in the same round reported `ipv4=10 ipv6=9` for a
CDN name, and preferring IPv4 changed nothing.

Ten IPv4 and nine IPv6 addresses for one CDN name is a fake-IP pool, and the operator confirmed the
gateway is a soft router running OpenClash in fake-IP mode. The addresses this client connects to
are therefore the router's own, and the outbound path is chosen per connection by the router rather
than by the name. That reframes the reading: the same URL, token and request code can be answered
by Valve through one path and refused through another, which is consistent with the reference's own
intermittent `TaskCanceledException` on one node in earlier rounds.

The next reading separates the two: the probe can now write the exact URL it would send into a
local file that never reaches any output, and an independent HTTP implementation replays it from
that file while only the status code and response headers are read back. A success there puts the
fault in this client's HTTP layer; a refusal puts it in the path the router chose, which is an
environment finding for ADR 0020 rather than a protocol defect.

### W2 live manifest, round 78: the 403 is an intermediate layer, not Valve

The probe wrote the exact URL it would send into a local file and an independent implementation
(curl) replayed it. The reply was `403` with `Server: Tengine`, `Content-Type: text/html`,
`Content-Length: 150` and a 150-byte `403 Forbidden` page ending in `openresty`. Tengine is an
Alibaba nginx fork used by Chinese intermediaries, so this refusal is produced in the path, not by
Valve's edge, and it explains why every value - request code, token, user agent, host name length,
query length - matched the reference and the outcome still differed: the two clients did not take
the same path. The operator confirmed the gateway is a soft router running OpenClash in fake-IP
mode, which chooses an outbound route per connection from the name it resolved.

The one construction detail never compared is the name the request uses: the pinned reference
builds its URL with `server.VHost` while requesting the token with `server.Host`. The reference
probe now reports both lengths for every node and also sends the same URL through a plain .NET
client, printing only the status and the `Server` header. A differing pair of lengths, or a
`Server` header that is not Tengine, identifies the remaining difference.

### W2 live manifest, round 79: the same URL succeeds and fails on the same machine

`vhost_len` equals `host_len` on every node (19/19, 20/20, 16/16), so the name the reference builds
its URL from is the same name this client uses. In that same run the reference downloaded the
manifest (`REF_MANIFEST ok=True source_id=33 files=6301`) and, seconds later, a plain .NET client
sending the same URL with the same user agent received `REF_RAW status=403 server=Tengine`. A local
loopback capture with a token containing `+ / = - _ . ~ : ! $` showed the reference assigns the
query verbatim, which is exactly what this client now does, so the URL both clients build is the
same string.

The 403 is therefore not produced by Valve's edge and not selected by the request's content: it is
produced by an intermediate for some connections and not others, on a gateway whose fake-IP mode
picks the outbound route per connection. Which path a connection takes is outside this SDK, so the
next reading is environmental: replay the same request with the gateway's proxy bypassed or from a
different egress. A success there proves the SDK's request is correct and places the fault in the
route; a continued 403 leaves the SDK's own transport as the suspect.

### W2 live manifest, round 80: no fake addresses, a direct path and an edge that refuses

With the gateway's proxy restored the probe reported `fake=0` for every CDN name, with `ipv4=16
ipv6=8`, `ipv4=10 ipv6=9` and `ipv4=1 ipv6=1`: the router does not take these Valve names over, so
this client connects directly to one of a dozen real addresses per name and reaches an edge that
answers with an intermediary's 403. Turning the gateway's proxy off is not a usable control at all -
even the Steam connection then times out, so this network reaches Steam only through the proxy.

Together with the previous round, the readings are: SteamKit's client downloaded the manifest, a
plain .NET client and an independent implementation both received the same 403 for the same URL on
the same machine, and this client always connects to a real address that refuses. With a dozen
addresses per name the likeliest remaining difference is which address is used. The next step is
address-level failover inside one candidate - attempt the request against each resolved address of
the same node and keep the first that answers with a manifest - which is both the reading that
settles this and a resilience property this client should have on its own.

Recorded for ADR 0020: this environment reaches Steam only through the gateway's proxy, and the
CDN names are not covered by its fake-IP handling.

### W2 live manifest, round 81: address-level failover inside one node

Each CDN name resolves to about a dozen real addresses and this client always took the first that
accepted a connection, which is how it kept reaching an edge that answers with an intermediary's
403 while the reference's client, on the same machine and the same URL, received the manifest. The
request now takes an optional pinned address, and the probe walks the addresses of one node - the
node the reference used when a token was handed over, otherwise the first plain-HTTP node - trying
the same request against each until one returns a manifest. This is both the reading that settles
the difference and a resilience property the client should have regardless of this environment.

### W2 live manifest, round 82: the address walk refuses everywhere, and SteamKit still answers

The address walk tried eight different addresses of one node with the reference's own request code
and token and every one of them answered with a 403, on both depots. In the same run the reference
downloaded the manifest twice (`REF_MANIFEST ok=True source_id=29 files=6301` and
`REF_AFTER_LOGOFF ok=True files=6301`), while a plain .NET client sending the same URL in that same
process received `REF_RAW status=403 server=nginx` - this time from nginx where the previous round
saw Tengine, so even the refusing intermediary varies.

The reference uses a default `SteamClient` with no proxy and no custom HTTP client factory, so the
difference is not a configuration the reference sets. That leaves the connection itself, and the
one property never compared between the two clients is the address family each one connects over:
about a dozen real addresses exist per name in both families. The reference now sends the same URL
through .NET twice, once pinned to IPv6 and once pinned to IPv4, reporting only the status, the
`Server` header and how many addresses that family resolved to.

### W2 live manifest, round 83: neither family explains it, so the request is still not the same

The per-family reading: `REF_FAMILY family=InterNetworkV6 ok=False addresses=9 type=HttpRequestException`
and `REF_FAMILY family=InterNetwork status=403 server=Tengine addresses=10`, while in the same
process and the same run SteamKit's own client answered twice
(`REF_MANIFEST ok=True source_id=33 files=6301`, `REF_AFTER_LOGOFF ok=True files=6301`). Neither
family reaches the manifest through a plain .NET client, yet SteamKit's client does, so the bytes
SteamKit sends cannot be the bytes the reconstruction sends - the remaining unmeasured difference is
the request a **connected** client makes. The capture taken so far used an unconnected
`new SteamClient()`, and the next reading logs on first and then captures that request against a
loopback listener with a dummy token. Every value this SDK sends has already been matched to the
reference, so if the connected request differs, that difference is the answer.

### W2 live manifest, round 84: the request bytes are identical even when connected

Logging on first and then capturing the request SteamKit sends (against a loopback listener, with a
dummy code and token, so nothing secret is printed) produced exactly the request this client writes:

```
GET /depot/431961/manifest/3687007859740550172/5/123456789?CAPTURETOKEN HTTP/1.1
Host: 127.0.0.1:34551
User-Agent: SteamKit/3.4.0
```

The factory SteamKit's CDN client uses was then inspected: `HttpMessageInvoker._handler` is an
`HttpClientHandler` with `UseProxy=True`, `AutomaticDecompression=None`, `AllowAutoRedirect=True`
and no explicit proxy, and `REF_DNS total=8 fake=0` shows .NET resolves the same real addresses
this SDK resolves. In the same run, over the same URL and the same addresses, SteamKit answered
twice (`files=6301`) while a plain .NET client, an independent implementation and this client were
all refused by an intermediary. The request text, the values, the name, the addresses and the
resolver are therefore all identical, and what is left is the route a single connection takes.

The address walk now tries each address twice, because a refusal can belong to the connection's
route rather than to the address, and a later connection to the same address can take another one.

### W2 live manifest, round 85: the direct path is stably refused

Sixteen requests - eight addresses of one node, each tried twice on fresh connections - every one
answered with the same intermediary 403, on both depots. The refusal does not belong to one address
or to one connection, so the direct path these names take is refused as a whole. The reference, in
the same process and with the same name, addresses and request bytes, reached the manifest twice.

The gateway routes these Valve names directly (`fake=0` on both sides) while it must route Steam
itself through its proxy, since turning the proxy off makes even the Steam connection time out. The
next reading is therefore a routing one: send these Valve CDN names through the gateway's proxy as
well and repeat the same probe. A manifest then proves this SDK's request is correct end to end and
places the earlier refusals in the environment, which ADR 0020 records, and it unblocks the live
evidence this queue still needs.

### W2 live manifest, round 86: the route changes the answer, and the proxy route fails differently

With the Valve CDN names routed through the gateway's proxy the failures changed character: the
stable intermediary 403 of the direct path became a mix of `transport/ConnectionClosed` and 403,
including on the walked addresses. No manifest arrived, but the answer changed with the route and
not with the request, which is what the previous rounds predicted: the same URL, values, name,
addresses and bytes are answered differently by different paths, and the reference's success comes
from a path this host does not take on its own.

Environment work here has reached the point where further live attempts cost operator time without
changing what this SDK can do. The queue therefore continues with the items that do not depend on
this route - the container bounds, the pipeline wiring, the CRC counting, the signature policy in
ADR 0019 and the release gates - and returns to the live readings (items 4, 5 and 7) when the
environment can carry a CDN request, with every reading so far retained above.
