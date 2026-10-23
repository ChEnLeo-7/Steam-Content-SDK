# Steam Content SDK Progress

> **Historical evidence log.** This file is append-only and is not the current status, architecture, or work queue.
> Start with [`README.md`](README.md) and the six authoritative specifications it links. The current
> dependency-ordered queue is [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md). References
> below to removed ADRs, roadmaps, handovers, context notes, or design notes name historical files that
> remain available through Git history; they are not active specifications.

Every row in the verification section below names a command that was actually run in this environment.
Rows that could not be run say so with the reason, and no check is reported as passing unless it was
observed to pass here.

Last updated: **2026-10-14 15:56 UTC** (**2026-10-14 23:56 UTC+8**)

## 2026-10-14 — Formal Agent Development Baseline

The owner approved small local commits, a local-only repository with verified offline bundles instead of a remote, a dedicated `LESSONS.md`, and closure of all P0/P1 readiness findings. `docs/IMPLEMENTATION_PLAN.md` owns the sole current execution pointer, while `LESSONS.md` records reusable corrected failure patterns.

The baseline was closed through these local checkpoints:

```text
5cbc428 docs: establish agent development knowledge base
fbe3168 fix(abi): publish rate-limit failure ordinal
13b6491 fix(checks): restore locked offline baseline
d9c535d fix(toolchains): honor Rust and dotnet minimums
6d74370 build: block premature crate publication
c8dffab ci: enforce agent development baseline
124a5ca fix(checks): never hide failures behind skips
4db814d test(docs): require one complete execution pointer
3e2c68e test(abi): enforce mechanical binding ledger
7ef7497 test(abi): make interface ledger exhaustive
8a74960 test(abi): require every symbol family assignment
```

Corrections include tracked six-spec context, one structurally validated active/next pointer, reusable lessons, a local bundle policy, C ordinal 9 conformance, a refreshed process-resume lock, a valid supply-chain policy reference, an exact Rust 1.98 developer/CI toolchain, an executable Rust 1.85 MSRV gate, a real `net8.0` conformance target, `publish = false` on all fifteen crates, documentation integrity checks, and Linux binding/Node-LTS/Android-AAR CI jobs. The hardened full sweep uses script-aware result classification so an incidental environment marker cannot hide a later failure. The mechanical interface ledger checks ABI version, 94 declarations/exports, 34 versioned structs, all 272 public constants, explicit acquire/release ownership for six handle types, and all 94 public symbols assigned exactly once across ten binding-family status/owner rows derived from binding source entry-point references.

Observed local evidence:

```text
./scripts/check.sh                                  PASS
./scripts/check-msrv.sh                             PASS (Rust 1.85.0)
./scripts/check-harness.sh                          PASS (skip/failure classifier regressions)
./scripts/check-c.sh                                PASS (mechanical interface ledger + ABI)
./scripts/check-dotnet.sh                           PASS (net8.0 runtime)
./scripts/check-process-resume.sh                   PASS
./scripts/check-supply-chain.sh                     PASS (0 findings)
./scripts/check-node-range.sh × 3                   PASS each run
./scripts/check-all.sh                              19 pass, 2 pass-with-device-runtime skip, 0 environment skip, 0 fail
SC_AAR_GRADLE_OFFLINE=0 ./scripts/check-android-aar.sh PASS build/host conformance; device runtime not run
```

The AAR environment skip in the first full sweep was closed by installing exact Gradle 8.12.1 and rerunning the full sweep successfully; CI installs that exact Gradle and runs the gate with dependency resolution enabled. No device/support claim follows from host conformance. Phase 0 is complete and the active pointer now names Phase 1.1.

## 2026-10-14 — Six-Specification Documentation Consolidation

The owner and agent reviewed current SDK/Android/Webview source plus every active design document, then replaced the stale, overlapping design stack with six English normative specifications:

- product requirements;
- SDK use cases;
- technical stack;
- public interface and binding guidelines;
- architecture and data flow;
- dependency-ordered implementation plan.

The review corrected obsolete claims including Android migration still being open, ABI 30/93-symbol snapshots, incomplete Workshop availability, and old protocol/data-plane blockers. Current source at the documentation baseline is SDK commit `75b2cdb99aa24b0d4dac2398262fba709bbd90bd`, preview ABI `0.43`, and a 94-symbol native baseline. Android's old backend deletion is source-confirmed; Webview parity and physical removal of its SteamKit2/DepotDownloader/.NET child-process backend is the current product hard gate on the path to public v1.0.

Owner-confirmed v1.0 decisions include the Linux x86_64 / Windows x86_64 / Android ARM64 support matrix, Rust/AAR/npm/NuGet/C/C++ publication set, complete Workshop family, five authentication classes, content-oriented owned-library view, trusted direct-content route, incremental updates, Rust/.NET low-level protocol interface, SteamKit-style minor-breaking source policy, latest-plus-previous-minor support, platform default adapters, clean-install/live E2E support evidence, and manual registry upload from CI-built artifacts.

Historical ADRs, roadmaps, gap/TODO boards, handover/context files, feature adapter specs, protocol comparisons, research notes, and translated specification copies were removed after their still-valid decisions were integrated. Git history remains the historical record. Only the six English specifications are authoritative and required Agent context. `progress.md` remains append-only evidence and is no longer a current-status source.

Observed verification for this documentation-only change:

```text
six authoritative English specifications           PASS
local Markdown link validation                     PASS (0 broken)
./scripts/check.sh                                  PASS
./scripts/check-all.sh                              14 pass, 1 pass-with-skip, 1 environment skip, 2 fail
```

The full sweep's two failures are pre-existing environment/lock inputs, not documentation failures: `check-supply-chain.sh` cannot fetch uncached `r-efi 6.0.0` under `--offline`, and the isolated process-resume `Cargo.lock` needs regeneration but the check uses `--locked`. `check-android-aar.sh` skipped because Gradle 8.12.1 is absent; the unified binding check passed with the corresponding Java/AAR skip. Exact logs are under ignored `target/full-check/`.

## 2026-10-13 — Controlled CDN Redirect Remediation

Current commit:

```text
3f715d2661cbd7b5aa0d970b34b02adad537e766
fix(cdn): follow authorized HTTPS redirects
```

Implemented in `sc-cdn`:

- controlled 301/302/303/307/308 following with a three-hop limit;
- HTTPS-only targets, loop detection, downgrade/malformed/unbound-host rejection;
- relative and root-level redirect resolution;
- target-candidate authorization rebinding instead of forwarding source credentials;
- target-candidate 401/403 refresh;
- one total request deadline across all redirect hops and cancellation checks between hops;
- redacted redirect diagnostics and deterministic loopback fault cases.

Observed checks:

```text
./scripts/check.sh                         PASS
./scripts/check-http-fault.sh              PASS
Windows SDK check                          PASS
Windows C ABI conformance                  PASS
SC_WIN_ABI_SYMBOLS                         OK count=93
Windows Android preview AAR build          PASS
```

WallHub consumes preview AAR `0.1.108` (SHA-256
`ca0f8213383d1c8b59cbdfbb22793864092c93f0f7f32d3b49b04f0d28055eba`). On device, Workshop
`3800728730` no longer terminates immediately on HTTP 302 and reaches `DOWNLOADING`; the long-running transfer
was manually paused, so completion is not claimed. WallHub also implements one bounded retry for the exact
`AUTHORIZATION + session_unavailable` task failure; this has Windows JVM evidence but no new natural live
occurrence after implementation.

Full conversation and continuation context: `docs/CURRENT_CONTEXT.md` (historical; available in Git history).

## Historical status snapshot (superseded)

At that point, ADR 0020 recorded the development contract: deliver one Rust WallHub Steam/content core, validate
the first permitted real vertical slice on Linux x64, then Android ARM64, preserve existing WallHub
contracts during migration, and request missing live-test inputs explicitly. The current contract is in the six specifications. Credentials and raw live materials stay local; no password or token belongs in chat, source, logs, or fixtures.

The directory is now an independent Git repository with a stable Rust toolchain declaration,
offline lockfile, workspace checks, ADRs, isolated test sources, synthetic fixture policy, and an
executable Rust core. Local implementation and controlled personal testing follow an independent
development track; legal, provenance, supply-chain, and publication review remain release gates and
do not block local work.

The temporary internal prefix is `sc-`; it is not a public package or trademark commitment.

The historical product target in ADR 0016 was two graphical frontends, one Rust application
service core, one stable business interface, and small platform adapters. That direction is now integrated and superseded by the six current specifications.

## Implemented And Verified

- `sc-types`: platform-neutral IDs, normalized paths, stable errors, task states/events, progress,
  Manifest/file/Chunk models, and 64-bit value semantics.
- `sc-depot`: bounded synthetic `SCMF` Manifest parser/encoder, safe paths, Steam-seeded Adler-32,
  AES-256 wrapped-IV/CBC/PKCS#7 decoding, bounded VZstd, VZip/LZMA, and stored ZIP decoding.
- `sc-storage`: filesystem and memory random access, symlink rejection, atomic publication, staged
  writes, versioned checksum-protected Manifest-bound checkpoint journal, and a bounded versioned
  Manifest/encoded-Chunk cache with atomic replacement and corruption recovery.
- `sc-download`: injected ChunkSource, multi-file plans, out-of-order scheduling, separate network/
  decode/write budgets, durable checkpoint ordering, SHA-1/file verification, pause/cancel/resume,
  cleanup, and deterministic fault-injection tests.
- `sc-stream`: checked `read_at`, Manifest chunk mapping, read-through bounded LRU cache, cache
  telemetry, foreground/background prefetch metadata, seek generations, stale-plan invalidation,
  and idempotent close/cancel.
- `sc-transport`: runtime-free bounded body validation, CM length-prefixed frame codec, request/job
  correlation, phase-specific timeout policy, retry classes, and deterministic CDN candidate policy.
 - `sc-protocol`: schema-free CM TCP `VT01` envelope, raw EMsg protobuf flag handling, basic and
   extended legacy headers, bounded common protobuf-header routing fields, host-owned TCP channel,
   wire Job ID semantics, CM candidate discovery policy, heartbeat body codec, wire correlation,
   bounded message router, synthetic replay log/driver with outbound metadata checks, bounded
   WebSocket frame codec, host-owned WebSocket link, and typed `sc-proto` body dispatch.
- `sc-protocol` now includes an explicit Tokio-owned Steam3 encrypted TCP adapter. It validates the
  legacy channel-encryption handshake, performs RSA-OAEP-SHA1 session-key exchange, keeps `VT01`
  framing outside the AES-256/CBC/HMAC-SHA1 payload filter, and bounds ciphertext, padding, HMAC,
  CRC, reconnect, timeout, and cancellation behavior. A synthetic fragmented fake-server test
  completes the handshake and encrypted payload round trip; real CM interoperability remains open.
- `sc-proto` now accepts bounded gzip-compressed `CMsgMulti` bodies, validates the declared
  uncompressed size, and preserves frame/count/memory limits during expansion.
 - `sc-proto`: independently maintained bounded protobuf codec for CM hello/logon/logon response/
  heartbeat/logged-off, redacted session secrets, bounded `CMsgMulti` expansion, and real Steam
  Content Manifest payload/metadata/signature types. The first independent generator now emits
  top-level and nested content-manifest field metadata; the exact authentication/content-manifest
  message manifest, formatter/runtime lock, committed field metadata, and regeneration drift check are
  implemented; complete generated message codecs still remain deferred.
- `sc-protocol` now includes a standard-library plaintext `StdTcpChannel` with bounded address
  candidate selection, connect/read/write timeouts, TCP_NODELAY, close semantics, and a receive API
  feeding the existing envelope decoder, plus synchronous and Tokio-backed asynchronous typed CM
  clients that send correlated protobuf requests, route typed responses, map anonymous logon metadata,
  and automatically answer connection heartbeats. It also includes an optional Tokio TLS-over-TCP
  adapter with explicit-root verification, hostname checks, bounded handshake/I/O, and
  cancellation-safe teardown. A direct bounded WSS adapter now performs strict HTTP/1.1 upgrade over
  that TLS channel, handles control frames, maps binary messages to the existing CM envelope, and
  discards ambiguous connections. It also supports bounded failover across caller-provided CM
  candidates with typed failure categories; live CM discovery and protocol probing remain separate
  work.
- `sc-protocol` includes the credential-free public `GetCMList` request description and a bounded
  response parser that validates status, separates TCP/WSS endpoints, rejects malformed addresses,
  deduplicates candidates, and constructs the existing discovery plan. Its explicit-root HTTPS
  executor validates a bounded HTTP/1.1 response over TLS; monotonic refresh state adds a success TTL,
  failure backoff, and explicit invalidation. Candidate-level monotonic cooldown now excludes
  transiently failed endpoints until a bounded deadline and resets health after success. System
  roots/proxy adapters, protocol probing, and live runtime evidence remain open.
- `sc-protocol` now includes the authenticated `CMsgClientGetDepotDecryptionKey` request/response
  slice over correlated CM Jobs. It rejects zero request identities, non-success `EResult`, response
  Depot mismatches, and keys that are not exactly 32 bytes; key bytes are omitted from `Debug` output.
  This is synthetic wire evidence only until an authorized live account/content smoke test passes.
- `sc-protocol` now includes the pinned `ContentServerDirectory` request/response slices for
  `GetManifestRequestCode`, `GetCDNAuthToken`, and `GetServersForSteamPipe`. Inputs and outputs are
  bounded, token fields use redacted secret types, request codes and expiration are non-zero checked,
  and server-list cardinality is capped. These are synthetic CM wire tests; live authorization and
  CDN HTTP remain open.
- `sc-proto` and `sc-protocol` now include the pinned PICS access-token request/response slice
  (`ClientPICSAccessTokenRequest`/`Response`, EMsg 8905/8906). App/package IDs, token lists, denied
  lists, nested token messages, repeated-field bounds, zero-token rejection, duplicate-input
  rejection, and secret-safe formatting are covered. PICS product-info parsing and live authorization
  remain open.
- `sc-proto` and `sc-protocol` now include the pinned `CMsgClientLicenseList` codec and the
  `ClientGetLicenses`/`ClientLicenseList` Job slice. The request uses the empty-body legacy EMsg 728;
  the response uses the protobuf EMsg 780, validates successful `EResult`, rejects zero package IDs,
  deduplicates package records, and redacts access tokens. `AsyncContentAccessClient` now requires an
  explicit package entitlement and checks it before requesting Depot Key material; App-to-package
  mapping, complete account services, and live Steam evidence remain open.
- `sc-services` now exposes an async Rust-owned content-access seam. `AsyncContentAccessClient`
  composes License entitlement, Depot Key, Manifest Request Code, ContentServerDirectory, and
  per-host CDN token retrieval into a validated `DepotAccess`; `AsyncContentAccessResolver` applies
  the same identity, non-zero key, and CDN material checks as the synchronous seam. `sc-cdn` now
  binds authorization records to candidate IDs, preserves expiration metadata, refreshes only the
  rejected candidate, and never reuses one host's token during failover. Proactive expiry policy,
  live Steam evidence, and real CDN HTTP remain open.
- `sc-depot` now validates the known real Manifest protobuf sections as a bounded, protocol-neutral
  intermediate model. Its composite decoder applies section, path, signature, mapping, and per-file
  chunk limits before handing data to the validator.
  `ContentManifestIdentity` is checked against metadata, signatures are required and bounded, paths,
  hashes, file/chunk layout, aggregate sizes, and unique chunk counts are validated, and encrypted
  filenames/link targets are rejected conservatively. The confirmed raw protobuf envelope is now
  bounded and decoded through the same seam. CDN ZIP extraction, signature verification algorithm/
  key policy, filename decryption, portable Unicode filename handling, compression mapping, CRC
  interpretation, and conversion into the synthetic-download `DepotManifest` remain open.
- The first real-content target is AppID `431960` / Workshop item `3757825891` (re-verified public
  classification: Scene, about 13.837 MB, not removed, not incompatible); PackageID and DepotID
  discovery is an SDK responsibility. The live-test envelope is one process/session, 30 minutes,
  2 GiB, four concurrent transfers, and two retries, with automatic pause before any expansion.
 - The opt-in `test-sources/harness/auth-live` now provides credential-free anonymous CM probing with
  public directory discovery, bounded TCP/WSS selection, ClientHello, anonymous logon, heartbeat,
   protocol-level candidate failover, and redacted output. The first live run reached the public
   directory successfully (`83` TCP and `11` WSS candidates), but all four attempted TCP candidates
   were rejected during protocol exchange. After Steam3 encryption, the client accepted the real
   compressed `CMsgMulti` response, corrected anonymous logon routing and fields, and completed two
   real TCP passes with `EResult=1`, `cell_id=211`, and heartbeat response observed on both passes.
    No account or content request was made. WSS remains unvalidated for the live session gate.
 - `sc-session` now exposes credential-safe account authentication failure stages and optional numeric
   EResults. `sc-content` maps ClientHello, RSA-key retrieval, password encryption, BeginAuth,
   Guard-code update, polling, and access-token CM-logon failures without retaining response text or
   secret material. Synthetic redaction/classification tests pass; the next local account probe is
   required to identify the previously generic failure. The unauthenticated Authentication service
   path now uses standard Unified Service framing (`9804` request, `target_job_name`, `147` response)
   with a loopback RSA-key test; the older `5594/5595` wrapper remains for explicit legacy callers.
 - The access-token CM logon request now includes the current client package/OS/rate-limit fields and
   authenticated SteamID/session header, with a loopback test covering request fields, Job correlation,
   and `ClientLogonResponse`. Authentication failures now retain only a safe cause category such as
   remote result, remote close, read timeout, transport I/O, protocol, unexpected response, or invalid
   input. `ClientLoggedOff` is recognized during logon instead of being misreported as a generic
   transport failure. The logon now also carries an independently authored bounded `machine_id`
   MessageObject, and Authentication BeginAuth receives the same machine identity in device details;
   the live harness uses a stable synthetic seed for this controlled probe. The live account session
   now explicitly propagates CellID `211`, matching the successful anonymous CM probe, into the final
   `CMsgClientLogon` body. Authentication polling now correctly passes the returned refresh token to
   CM `ClientLogon`; SteamKit2 documents the subordinate access token separately and uses the refresh
   token for `LogOnDetails.AccessToken`. A subordinate-only response is rejected as a protocol error.
   Steam3 causes are now classified separately for HMAC, padding, ciphertext, envelope, handshake,
   message, timeout, and remote-close outcomes instead of collapsing to generic protocol. CM decode
   causes are also separate for envelope, message, typed-message, and route failures; typed-message
   failures distinguish body decoding, protobuf decoding, non-protobuf responses, multi-depth, and
    multi-child failures; nested multi-child diagnostics now report the innermost typed failure
    instead of hiding it behind the wrapper. Bounded legacy Basic/Extended children are accepted
    inside `CMsgMulti`, Extended child headers are detected from their bounded signature, nested
    logon response lookup compares normalized EMsg values, and the account logon waiter accepts a
    typed `ClientLogonResponse` child when Steam omits local Job correlation.
    The controlled live account probe now completed the full password-to-CM-authenticated session
    and clean logout (`SC_AUTH_LIVE_OK logged_out=true`). A bounded authenticated PICS App probe for
     AppID `431960` is available in the live harness; it reports only token-grant state and product
     metadata sizes, never tokens or raw app buffers. Probe failures now retain a safe stage/cause
     taxonomy instead of collapsing to `protocol adapter failed`; Steam3 content-probe failures now
     distinguish unexpected message, invalid result, allocation, and remote-close/truncated-envelope
      outcomes, plus read-timeout and Steam3 I/O outcomes. The probe no longer requires the fragile
     license-list request; it preserves bounded PICS access-token/denial counts and only requests
     product-info when an App token is actually present. The output now distinguishes returned App
     entries, matching App IDs, and non-zero token entries without exposing token values.
     A later live run completed authentication again (`Authenticated`) and reached the public
     ProductInfo fallback, which ended in a bounded `ReadTimeout`; this remains a PICS ProductInfo
     availability limitation and is not an account-login failure.
      A separate public Workshop metadata probe is now available. It performs verified-TLS bounded
      HTML retrieval for a supplied AppID/item pair and reports title presence, type, decimal file
      size, removed/incompatible flags, and `depot_backed: unknown`; it never treats public HTML as
      authorization or download evidence.
      The public HTML label parser now handles the observed `Type:&nbsp;</span><a>Scene</a>` shape
      with a regression test. A follow-up live request was rate-limited with HTTP `429`; no further
      retries were made, and the previously captured `Scene` classification remains the usable public
      evidence.
      A second operator-approved target probe for AppID `431960` / Workshop item `3786163296`
      reported type `Video`, approximately 40.551 MB, `removed=true`, and `incompatible=true`.
      It is therefore metadata-only evidence and was not advanced to account, PICS, or CDN access.
      The public Workshop parser initially misclassified AppID `431960` / Workshop item
      `3803547930` because Steam includes hidden `bannedNotification` and
      `incompatibleNotification` template nodes with `style="display: none"`. The parser now checks
      notification visibility and has regression coverage for hidden and visible nodes. The item is
      approximately 25.141 MB and the operator screenshot confirms the visible page is a normal
      `Scene`; a follow-up request hit HTTP `429`, so no additional live request was made.
      A subsequent operator-run authenticated probe for the same AppID completed CM directory
      discovery (`83` TCP and `21` WSS candidates) and account authentication through
      `Authenticated`. The bounded content probe then stopped at `PicsProductInfo` with a sanitized
      `ReadTimeout` and no result. This is new confirmation that login works, not evidence of missing
      entitlement; ProductInfo remains blocked by the evidence-driven stop rule.
      The locked ProductInfo schema was independently rechecked against the pinned upstream file.
      The bounded Rust request codec now also models schema field 5,
      `OBSOLETE_supports_package_tokens`, without assigning it a guessed live value; round-trip
      coverage passes. The repository's Node-based schema fetch could not run in this shell because
      `node` is unavailable, so no fetched schema input was written.
      Public behavior comparison also showed that the ProductInfo request had been sending
      speculative `num_prev_failed=0` and `single_response=true` fields, while the reviewed reference
      request sends only the app/package entries, `only_public_obsolete=false`, and
      `meta_data_only`. The request shape is now aligned to that evidence and locked by loopback
      assertions; a new live probe is still required before claiming interoperability.
      ProductInfo waiters now also accept a bounded unsolicited typed ProductInfo response when Steam
      omits the local Job correlation, matching the existing logon fallback behavior. Loopback
      protocol tests pass; a new WSS live probe is required to determine whether this was the timeout
      cause.
      The public-reference ProductInfo request also leaves `meta_data_only` at its default false for
      public fallback; the Rust fallback now matches that shape. Loopback protocol checks pass again.
      A later WSS attempt did not reach content probing: it authenticated only through CM connect,
      then stopped at `PasswordRsaPublicKey` with a sanitized `ReadTimeout` and disconnected. This
      is a transport/candidate live failure and provides no new ProductInfo evidence.
      Latest live evidence: the authenticated PICS response returned one matching App entry for
      `431960` with zero token and no denial; the bounded public ProductInfo retry then resulted in
      `ReadTimeout` with no response. A later authenticated TCP run reproduced the same ProductInfo
      `ReadTimeout`; a WSS run failed earlier at `PasswordRsaPublicKey` and supplied no ProductInfo
      evidence. These are retained as live PICS access/interoperability limitations, not proof of
      missing entitlement. The public fallback request now has a focused loopback regression test
      asserting `meta_data_only=false`, no speculative fields, and no access token. Per the
      evidence-driven stop rule, no further ProductInfo wire guesses should be made without a
      reviewed response/schema or sanitized approved fixture.
      The latest authenticated TCP probe reached `PicsProductInfo` and the CM closed the connection
      (`RemoteClosed`, no result), rather than timing out. Reviewing the typed response model exposed
      that the ProductInfo waiter previously returned the first page without honoring the schema's
      `response_pending` field. The async CM router now retains the Job while that field is true, and
      the high-level waiter aggregates pages until the terminal response under strict page, encoded
      byte, and repeated-item bounds. Loopback coverage includes a pending page inside a
      Job-correlated `CMsgMulti`, followed by a terminal page on the same Job. A regression test first
      reproduced `UnknownJob` on the second page; after the fix, all protocol tests pass. The latest
      pre-fix live result remains `RemoteClosed`. The live harness now reports only safe ProductInfo
      page-count and last-pending-state diagnostics if the response stream is interrupted; it retains
      no page payload. The latest run after adding this diagnostic reached authentication, then
      `PicsProductInfo` failed with `ReadTimeout`, `pages_received=0`, and no pending-state value. This
       establishes that this attempt received no CM message before its read deadline; it does not
       validate or invalidate the multi-page path. ProductInfo children inside `CMsgMulti` inherit the
       outer request Job when a child omits its target Job; terminal pages complete and remove the
       local correlation entry. Focused loopback tests cover these cases. Workspace checks and the
       auth-live harness checks pass; another controlled live probe is needed for interoperability
       evidence. The latest implementation now emits a bounded ProductInfo diagnostic snapshot on
       failure: whether the request send completed, elapsed milliseconds, request bytes including
       VT01 framing when the send completed, configured read timeout, adapter-boundary byte count
       when available, CM decoder input bytes, complete envelopes, decoded EMsgs, last EMsg/failure
       stage, and ProductInfo page
       state. Steam3 prefix/payload read timeouts include their stage and partial byte count. No
       payload or credential data is included. Loopback tests verify a request-sent/no-inbound-byte
       timeout and a partial Steam3 envelope timeout. Adapter-byte semantics are explicit: Steam3
       counts its TCP bytes, plaintext TCP counts its byte stream, and TLS/WSS counts TLS plaintext
       (including WebSocket framing for WSS), not encrypted socket bytes. Therefore `channel_bytes_received`
       is adapter-specific and is not universally a raw TCP counter.
      Protocol review found one concrete routing defect independent of the unresolved live wire
      behavior: a `CMsgMulti` outer message with the ProductInfo request's `target_job` was routed
      as completed and its children were not inspected. The async client now always expands bounded
      Multi children, and a loopback test proves a Job-correlated Multi-wrapped ProductInfo response
      reaches the ProductInfo waiter. This is a local interoperability fix, not live Steam evidence.
- PICS interoperability diagnosis is now a bounded instrument instead of a wire guess. Static review
  against the pinned SteamKit2 commit `9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4` confirmed that the
  reference still sends legacy `CMsgClientPICSProductInfoRequest` (EMsg 8903) with a source Job ID,
  `only_public_obsolete=false`, and `meta_data_only=false`, so the local request shape, protobuf
  marker, and Job plumbing match the reference and no construction defect explains the live timeout.
  The live harness now exposes `pics-diagnose`, which runs four bounded steps on one authenticated
  session - access-token control, product info for public App `480`, product info for the target App
  `431960`, and the control again - and reports a per-step typed cause, page/pending state, and
  cumulative sanitized transport counters (`CmClientCounters`). It never retries beyond one attempt,
  never broadens limits, and never treats a ProductInfo failure as missing entitlement. Offline
  coverage asserts the label/classification mapping, secret-free diagnostics, and rejection of zero
  ids or an unauthenticated session before any network work. The controlled live run remains open.
- Heartbeat maintenance is host-scheduled rather than a hidden background task. `Session::maintain`
  sends a due heartbeat or reports a timeout, and re-establishes the session only when the caller opts
  in with `AutoReconnectPolicy::Enabled`; `AccountSessionConfig::heartbeat_policy` lets a host impose
  its own interval instead of accepting the one Steam suggests. Scheduling stays with the
  `BackgroundLifecycle` platform port, so the engine keeps its deterministic shutdown and no task is
  spawned behind the host's back. A loopback test drives the whole path: a due heartbeat is sent, a
  timeout is reported while the session is left intact, and opting in reconnects from the retained
  token.
- The stable business API is now versioned before any binding is declared stable. `ApplicationApiVersion`
  carries a major/minor contract version with major-version compatibility, `ApplicationContract
  ::for_version` refuses an incompatible peer and names both versions, and the published command and
  event tables are the surface a binding may rely on. Tests assert the tables are unique, sorted, and
  well-formed, that every representative command and event variant is published, and that a different
  major is refused; `APPLICATION_API_VERSION` remains the major for existing callers.
- Platform ports are now promises with material rather than labels. `HostTrustRoots` validates an
  explicit DER bundle (non-empty, per-root and total bounds, no duplicates) and reports only counts and
  sizes; a `TrustRoots` port declared without that material is refused at engine construction, and a
  `ProxyRequired` policy is refused because this build has no proxy adapter, so a host that requires a
  proxy can never be silently connected directly. A `Direct` policy and a validated bundle are
  inspectable through `ContentEngine::platform_ports`. The system trust store and a proxy adapter remain
  open.
- Chunk fetching can now overlap without weakening durability. A new `SharedChunkSource` boundary
  (with `MutexChunkSource` adapting an exclusive source) lets `DownloadEngine::run_concurrent` prefetch
  bounded waves on scoped worker threads while decode, write, journal append, verification, and
  publication stay serial, so at most one wave is in memory and the durable record is never ahead of
  what was written. A resumed chunk is now validated once per run instead of twice. Tests prove the
  published tree is byte-identical to a serial run, that more than one worker was used, that the
  in-flight budget was never exceeded, and that a concurrent cancellation still stops at a durable
  boundary and resumes to completion.
- Download scheduling is now fair and bounded instead of strictly file-by-file. `SchedulePolicy` and
  `DownloadSchedule` produce a deterministic round-robin order across a plan's files, so every file
  progresses and a small file finishes in the first round instead of waiting behind the largest one,
  and they expose the `max_in_flight` budget an executor must honor; a zero budget or a schedule that
  does not cover exactly the plan's chunks is refused. `DownloadEngine::run_with_schedule` executes the
  order with unchanged journal, cancellation, and pause semantics, and a test proves the fetch
  sequence follows the schedule while the published bytes stay byte-identical. The asynchronous
  executor that actually keeps several chunks in flight remains open against the exclusive chunk-source
  seam.
- Host adapters for credentials and device identity now exist behind the existing seams.
  `MemoryCredentialStore` implements `CredentialStore` with validated account names and redacted
  diagnostics, and is explicitly process-lifetime-only rather than durable; the three platform secure
  stores remain open. `SeedDeviceIdentity` derives a bounded, deterministic `machine_id` MessageObject
  from a host-owned seed, rejects an invalid seed with a typed error, and never renders the seed.
  Account switching and rejected-token behavior are covered end to end: restoring a second account
  replaces the session instead of stacking one, a rejected token is dropped and reports its numeric
  result, and a later reconnect fails before opening a connection.
- Account sessions can be restored and reconnected without a password prompt. A password login now
  retains the refresh token in memory only, `Session::restore_session` re-establishes a session from a
  host-retained token behind a `SessionRestore` capability, and `AccountSessionProvider::reconnect`
  abandons pending correlation and repeats `ClientHello` plus the access-token logon. The token is
  never written to durable storage, is redacted from provider diagnostics, and is dropped and zeroized
  on logout or a rejected logon, after which a reconnect reports a typed authentication failure
  instead of silently succeeding. Cross-restart persistence, remote revocation, and live evidence
  remain open.
- The preview C ABI now has bounded property coverage. Arbitrary handle tokens outside any live range
  are swept through every handle-taking entry point and must produce a typed status rather than a
  panic, the error-message copy is verified against every buffer capacity with canaries so a one-byte
  overflow would fail, and preview stream reads are clamped for arbitrary positions and capacities with
  canaries past the reported length. Because the handle registry is process-wide while the other ABI
  tests run in parallel, the sweep deliberately uses tokens outside the live range and asserts they
  never enter a registry.
- Runnable, network-free examples now cover the working Rust surface. `resume_after_interruption`
  walks a two-file plan through interruption, a durable task record, reconciliation, a resume that
  never refetches the committed chunk, and atomic publication; `range_reads` shows chunk-spanning
  reads, cache reuse under a one-chunk budget, seek generations, out-of-bounds rejection, and close;
  `engine_lifecycle` shows platform-port validation, the tri-state capability report, and idempotent
  shutdown. Each example states explicitly which input is synthetic, and the canonical check compiles
  and lints them. Login, account data, and content resolution still need the live providers before an
  example could demonstrate them honestly.
- Untrusted input now has bounded property coverage instead of example-only coverage. A deterministic,
  dependency-free generator drives arbitrary wire bytes and mutations of valid messages through every
  representative decoder in `sc-proto`, asserting that decoding never panics, that an accepted value
  re-encodes and re-decodes to the same value, and that repeated-item limits hold. `sc-types` asserts
  that arbitrary path input never panics, that an accepted path is already normalized without
  traversal, device, separator, or control characters, and that re-normalizing it changes nothing.
  `sc-storage` asserts that every sampled truncation of a committed checkpoint journal, including every
  exact record boundary, recovers its surviving prefix and never panics on arbitrary bytes. The whole
  property set stays dependency-free and runs in about one second.
- The durable content cache now has an index and a bounded eviction policy. `ContentCache::index`
  returns a path-ordered, entry-limited scan of cached Manifests and encoded Chunks with per-entry size
  and last-use time, and `evict_to_budget` removes least-recently-used entries until the cache fits its
  byte budget. A validated read refreshes recency, so an entry that is actually being used survives a
  pass, and a pass already within budget changes nothing. Eviction never follows a symlink and never
  touches staging, published content, or checkpoint state; the scan limit is enforced with a typed
  error rather than unbounded memory.
- Resumable work is now discoverable across a restart. `TaskRegistry` is a bounded, versioned,
  checksummed index of download task records keyed by manifest and destination, with no absolute host
  path and no credential in it. `DownloadEngine::run_registered` records the task before chunk work and
  clears it on completion, so paused, cancelled, and failed work survives; reconciliation then reports
  whether that work is still resumable. Writes go through a temporary file and an atomic rename, a torn
  tail is discarded, and a damaged entry is skipped and counted instead of failing unrelated tasks,
  because the checkpoint journal remains the durability authority. `prune_missing_journals` drops
  records whose journal is gone. Resuming still needs the caller's own plan, since the SDK deliberately
  does not persist Steam manifests.
- Restart reconciliation now judges durable staging by its journal instead of by age. `DownloadEngine
  ::reconcile` retains staging covered by a valid checkpoint journal, removes a stale journal that has
  nothing staged, and removes staging with no usable journal as an orphan, while never touching
  published destinations. The typed `ReconciliationReport` reports retained files, retained chunk
  records, discarded staging, and whether the journal was dropped, and a resumed run after
  reconciliation still avoids re-fetching committed chunks. Durable task persistence so a restart can
  enumerate resumable tasks remains open.
- The anonymous session provider can now reconnect for real. `reconnect` abandons pending correlation
  through the typed `PendingDisposition`, closes the dead link, re-runs candidate discovery and
  connect, repeats `ClientHello` plus anonymous logon, and republishes session state; `Session`
  exposes it behind a `Reconnect` capability and reports a protocol-neutral `ReconnectOutcome`. It
  never re-sends an operation by itself, and a provider that cannot reconnect stays explicitly
  unsupported. The account provider reports `Reconnect` as unavailable until refresh-token re-logon
  is wired; heartbeat-driven automatic reconnection and live evidence remain open.
- Replay safety is now an explicit caller decision instead of an implicit guess. The async CM client
  accepts a `ReplaySafety` per request; only an explicitly `Idempotent` request is recorded, only as a
  request identity (never a payload, endpoint, token, or credential), and the identity is dropped as
  soon as its response arrives. `PendingDisposition` from `abandon_pending` separates still-replayable
  requests from requests that were abandoned without a response, and nothing is ever re-sent
  automatically, because per-message idempotency is a reviewed decision rather than a protocol-layer
  assumption. Physical reconnect plus re-logon wiring in the session providers remains open.
- Partial multi-file publication is now explicit instead of implied. Each file publication is
  individually atomic, but the file set is not one transaction, so a commit that stops part-way now
  returns a typed `DownloadError::PartialCommit { published_files, total_files, cause }` rather than a
  bare storage error; a failure with nothing published stays an ordinary storage error. Resume already
  verifies an already-published destination against the expected file hash and continues from the
  remaining staged files, and a test proves the retry completes, reports the cache hit, and never
  fetches a committed chunk twice. Windows atomic replacement remains open.
- Shutdown ordering across child tasks is now deterministic instead of hash-map order. The engine
  rejects new tasks and streams as soon as it leaves `Running`, closes stream consumers before task
  producers, and closes each group in ascending creation order, publishing one cancel and one close
  event per handle. The `ContentEngine` provider close hook runs only after every child handle has
  stopped; a test observes the child's cancellation state from inside the hook. Per-task completion is
  still awaited through the task handle rather than a global barrier.
- Checkpoint recovery now handles a torn tail instead of failing the whole journal. A crash that
  leaves a partially written trailing record previously made the journal unreadable, so committed
  Chunks could not be resumed. `CheckpointReplay` now discards only the uncommitted trailing bytes,
  truncates the journal back to the last complete record boundary so the next append starts clean, and
  reports how many bytes were discarded; the download engine surfaces
  `TaskEvent::CheckpointRecovered` and reuses the committed Chunk instead of refetching it. A complete
  record whose checksum is wrong is still a hard `CheckpointInvalid` error, so real corruption is not
  hidden behind recovery. Windows atomic replacement and multi-file consistency remain open.
- Capability reporting is now tri-state instead of a bare boolean. `CapabilityState` separates
  engine-implemented behavior, host-configured provider composition, and blocked control planes;
  constructors and `set_configured` keep `available` consistent with the state and `is_consistent`
  asserts the invariant. A bare engine now reports provider-backed capabilities as
  configured-but-unavailable rather than available, so a caller can tell "not implemented" apart from
  "implemented but not wired on this host" without probing Steam. Cancellation and shutdown ordering
  across child tasks remains open.
- Protocol metrics are now available without secrets. `CmClientCounters` reports payload, envelope,
  message, and adapter byte counts plus the last bounded failure stage; `SessionProvider::metrics`
  exposes a non-blocking `SessionMetrics` snapshot from the anonymous and account providers, and
  `Session::metrics` surfaces it at the application boundary. A provider that cannot report metrics
  stays explicitly unsupported instead of fabricating a snapshot, and the live harness prints a
  redacted `SC_SESSION_METRICS` line. No endpoint, URL, payload, credential, token, or session secret
  is included.
- `sc-proto` now carries field-level wire vectors instead of relying only on round trips, which
  cannot catch a symmetric encode/decode defect. `ContentManifestPayload.FileMapping` and its nested
  `ChunkData` pin exact bytes for varint widths, fixed32 little-endian encoding, nested length
  prefixes, repeated-record ordering, and explicit-presence semantics, plus typed rejection of
  per-field wire-type mismatches, group and unassigned wire types, varint overflow, and truncated
  length or fixed payloads.
- `sc-services` content access now reports typed missing-material failures instead of one generic
  refusal. `ContentAccessFailure` separates a missing package entitlement, a missing package license,
  a missing Depot Key, a missing Manifest Request Code, a missing content-directory entry, and missing
  CDN authorization from a genuine `Unauthorized` result and from a protocol or transport defect. The
  async resolver rejects a zero package identity, an all-zero Depot Key, and an empty eligible
  candidate list at the stage that produced them. Unit coverage asserts the classification, the empty
  directory case, and secret-free display.
- `sc-cdn`: externally supplied access material, strict HTTPS URL construction, redacted secrets,
  bounded response collection, token-refresh hook, candidate failover/load telemetry, and an
  injected HTTP boundary. It now also exposes a concrete rustls HTTPS client with explicit roots,
  phase deadlines, Content-Length/chunked decoding, and inclusive chunk-range validation. Chunk
  ranges are enabled by default for CDN chunk requests. It does not discover access material or
  entitlement.
- `sc-session` and `sc-services`: protocol-neutral connection/reconnect/heartbeat state, executable
  host-owned `SessionController`, pending-job policy, authentication challenge models,
  credential/device-store contracts, bounded service requests, request correlation, explicit
  unsupported-schema behavior, and a schema-free content-access provider seam that validates the
  handoff into `sc-cdn`.
- `sc-workshop`: provider-backed details/search/comments/author/personal/subscribe/favorite boundary,
  pagination validation, source/field availability and degradation reporting, and redacted errors.
- Isolated test harnesses: loopback HTTP fault server/client, SIGKILL checkpoint recovery, native/C/C++/
  managed/Node clean consumers, schema provenance self-tests, supply-chain inventory, and Android
  native/AAR/APK device harnesses. No harness writes to either WallHub repository.
 - `sc-runtime` and `sc-content`: lifecycle, bounded typed events, cancellation handles, capability
  queries, provider-composition seams, explicit unsupported control-plane behavior, and async Rust
  high-level APIs. `sc-content` now also defines versioned application command/event vocabulary,
  platform-port reporting, and a Rust-owned anonymous CM session provider with loopback logon/logout
   composition. `ContentEngineOptions` can construct anonymous or preview account providers internally
   and rejects incomplete required platform ports before network work. Live Workshop, authorization,
    and real content providers remain open. The public Workshop page for item `3757825891` identifies
    it as a Wallpaper Engine Scene with an approximately 13.837 MB file, while also reporting removed
    and incompatible status; this is metadata classification only, not a download authorization.
- `sc-content-ffi`: preview fixed-width C ABI with ABI version query, opaque registry handles,
  lifecycle/task cancellation, event polling, panic containment, error retrieval, overflow status,
  and invalid/double-release tests.
- Binding boundaries: C/C++ RAII preview, C# SafeHandle preview, Linux x64 Node N-API preview,
  ARM64 Kotlin/Java JNI/AAR preview, and isolated clean consumer tests. No binding is supported or
  published.
- Governance: `AGENTS.md`, ADRs including the owner-approved public-schema route,
  `CONTRIBUTING.md`, `SECURITY.md`, CI for Linux/Windows/Android build stages, fixture provenance,
  and reproducible local scripts.

## Live Evidence: PICS ProductInfo Diagnosis (first successful run)

The operator ran `pics-diagnose --account <name>` and reported (redacted): directory discovery
returned 83 TCP and 38 WSS candidates; account authentication reached `Authenticated`; then:

| Step | Outcome | Transport counters |
|---|---|---|
| `access_token_control_before` (App 431960) | ok, 1 matching entry | 6506 bytes, 8 envelopes, 35 EMsgs |
| `product_info_known_public_app` (App 480) | **RemoteClosed**, pages 0, `transport_receive` | 8774 bytes, 21 envelopes, 76 EMsgs |
| `product_info_target_app` (App 431960) | TransportOther | unchanged (8774 / 21 / 76) |
| `access_token_control_after` | TransportOther | unchanged (8774 / 21 / 76) |

Reading: the access-token control (EMsg 8905) succeeded on a healthy authenticated session, so the
session and that request path are fine. The first ProductInfo request (EMsg 8903) ended in a remote
close, and the connection delivered 2268 more bytes, 13 more envelopes, and 41 more decoded EMsgs
before it closed - so Steam answered with messages and then closed rather than silently ignoring the
request. Steps three and four saw no new bytes at all, which means they ran on an already-dead link
and therefore carry no independent information about ProductInfo itself.

This localizes the defect to the ProductInfo request (not entitlement, not rate limiting, not the
session) and shows the earlier "no inbound bytes" reading was incomplete. Whether the delivered
messages contained a ProductInfo response is now directly observable: the client records
`product_info_responses_seen`, `logged_off_seen`, and a bounded top-EMsg histogram per attempt, and
the harness prints `pi_responses=`, `logged_off=`, and `top_emsgs=` on every diagnosis step. A new
loopback test reproduces both signatures offline (a delivered ProductInfo answer is observed and
accepted; a logged-off answer is observed while the waiter reports zero pages), so the next live run
will distinguish "Steam refused" from "this client did not accept the answer".

A pending request now also fails fast when Steam ends the session: the ProductInfo waiter returns
`ClientLoggedOff { result }` as soon as a logoff is decoded, instead of waiting for the peer to close
and reporting a bare remote close, and the send path refuses to start new work on a session Steam has
already ended (a fresh physical connection clears that state). The liveness rounds report the numeric
EResult, so a live failure will read `cause=RemoteResult result=Some(n)` rather than an opaque
transport error.

A characterization test then narrowed the live ProductInfo evidence further: a `CMsgMulti` carrying a
`response_pending` ProductInfo page plus unrelated traffic, followed by a close with no terminal page,
is counted correctly (`pages_received >= 1` with `response_pending == Some(true)`). Because the live
run reported `pages=0`, those 41 decoded EMsgs cannot have contained a ProductInfo page this client
would accept, which strengthens the session-level explanation over a local page-routing defect. The
same investigation exposed a real gap that is now fixed: Steam can end a session with
`ClientLoggedOff` while the provider kept reporting `Authenticated`. The client records the logoff's
EResult, and `maintain` now reports `SessionMaintenance::SessionEnded { result }` and moves the session
to `Disconnected` instead of pretending the session is alive.

A session-liveness probe was added because the first live run cannot separate two explanations:
Steam answering the ProductInfo request and then closing, or the connection dying on its own shortly
after logon (the 41 decoded EMsgs during the ProductInfo step are consistent with ordinary post-logon
session traffic). `probe_session_liveness` issues only PICS access-token control rounds - never a
ProductInfo request - and reports per round whether the link was still connected, what it had
delivered, and the typed cause of a failure, so the next live run can attribute the failure to the
session or to the ProductInfo path.

## Verification Evidence

Latest local evidence:

| Area | Evidence |
|---|---|
| Format | `./scripts/check.sh` passed `cargo fmt --all -- --check` |
| Rust tests | `./scripts/check.sh` passed 390 unit tests across the 15 root workspace crates; all root doc-tests passed |
| Clippy | `cargo clippy --workspace --all-targets --all-features --offline --locked -- -D warnings` passed |
| Android cross-build | `./scripts/check-android.sh` passes after pointing `CC_/CXX_/AR_<target>` at the NDK's API-suffixed tools; NDK r27 ships only `aarch64-linux-android31-clang`, while cc-rs looks for the bare name, so the earlier recorded pass was not reproducible until this was fixed |
| C/C++ | C/C++ syntax, RAII runtime, static/shared linkage and symbol checks passed |
| C ABI | `./scripts/check-c.sh` builds and links `test-sources/native/c/c_smoke.c` against `sc-content-ffi` |
| Java/Kotlin | **Not verified in this environment**: the ARM64 AAR needs Gradle 8.12.1, which is not installed, so the Java consumer and the Kotlin unit build could not be run; the earlier claim is not reproducible here |
| C# | clean offline restore, Release build and native runtime conformance passed |
| Bindings (clean consumers) | `./scripts/check-bindings.sh` passes for the clean C, C++, .NET, and Node consumers; the Java consumer is skipped with `SC_BINDINGS_JAVA_SKIPPED` because the ARM64 AAR cannot be built without Gradle |
| Node | N-API addon, Promise/iterator/AbortSignal/Buffer runtime and HTTP Range tests passed |
| Android device runtime | **Verified on a connected device**: with `192.168.2.234:33445` (OnePlus 5T, ONEPLUS_A5010, arm64-v8a) reachable, `check-android-device.sh` cross-compiled the isolated harness for `aarch64-linux-android`, pushed it to `/data/local/tmp`, ran it there, and it reported `SC_ANDROID_CONFORMANCE_OK checksum=ee9e0d78 manifest_bytes=127` with exit 0. The unblocking fix was pre-existing: the isolated source's `Cargo.lock` was incomplete and `--locked` refused to build until it was regenerated offline |
| Android AAR (Kotlin/JNI) | **Not verified in this environment**: `check-android-aar.sh` stops at its precondition with `SC_ANDROID_GRADLE_MISSING` (Gradle 8.12.1 is not installed) |
| HTTP fault | `./scripts/check-http-fault.sh` passes after regenerating an incomplete standalone lock file (see the full-suite note below); this check could not run at the baseline commit |
| Schema policy | `./scripts/check-schema.sh` passed; twelve exact CM/login/auth/content-manifest/content-system/appinfo/license schema paths and imports locked, including generated `ContentManifestSignature` metadata; release/legal status is separate from local development |
| Supply chain | `./scripts/check-supply-chain.sh` **passes**: `106 packages (15 workspace, 91 external), 0 findings`. The owner approved a narrow allowlist for `getrandom` 0.2.17/0.4.3 and `windows-sys` 0.52.0/0.61.2, recorded in `policy.json` with a per-entry traced reason (ring/rustls pin the older majors, crypto-bigint/rsa and mio/tokio the newer ones; the `windows-sys` pair is Windows-target-only). The same review records `rsa 0.10.0-rc.18` as a pre-release on the password path that is accepted for now with an upgrade tracked |
| Process recovery | `./scripts/check-process-resume.sh` passes after regenerating an incomplete standalone lock file (see the full-suite note below); this check could not run at the baseline commit |
| Protocol wire | `./scripts/check.sh` passed the canonical protocol checks; in this environment `sc-protocol` and `sc-proto` together pass 160 tests plus doc-tests and Clippy with warnings denied, including ProductInfo transport-boundary diagnostics, partial Steam3 timeout byte reporting, Steam3 handshake, compressed `CMsgMulti`, Basic/Extended legacy children inside `CMsgMulti`, Job-correlated and multi-page ProductInfo response handling, uncorrelated nested logon response handling, normalized nested logon response matching, encrypted framing conformance, standard Authentication service framing, access-token CM logon, and bounded machine identity encoding |
| Content control-plane seam | `./scripts/check-services.sh` passed with 17 tests, doc-tests, and Clippy; the async grant seam now requires an explicit package entitlement and produces per-host CDN authorization records, while live Steam/PICS/license resolution remains open. `sc-content` additionally passes 25 tests including Rust-owned anonymous-session composition, platform-port validation, credential-safe account-auth failure classification, refresh-token CM-logon selection, Steam3 cause mapping, CM typed-message classification, bounded authenticated PICS probing, and content-probe error taxonomy |
| Diff hygiene | `git diff --check` passed |
| Secret scan | `./scripts/check-secrets.sh` is part of `./scripts/check.sh` and passed |

### Live Evidence: Session Liveness And ProductInfo Interoperability

Two operator runs against AppID `431960` produced the decisive data for W1-1.

**Session liveness (four control rounds, two seconds apart).** Every round reported `ok=true`,
`connected=true`, no logoff, and no ProductInfo response; EMsg `8906` (the access-token control
response) accumulated once per round, and the only other traffic was ordinary post-logon push material
(EMsg `1` Multi, `147`, `5501`, `146`, `726`, `751`, `767`, `768`). The session was stable for roughly
7.6 seconds. This **refutes the earlier hypothesis that the connection dies on its own after logon**:
the connection is healthy and the access-token control path works repeatedly.

**ProductInfo diagnosis.** The access-token control succeeded on the same session (one matching entry),
then the request for the public App `480` ended in `ReadTimeout` with `last_stage=transport_receive`,
`pages=0`, and `pi_responses=0`. During that attempt the connection delivered 603 more bytes, three
more envelopes, and **eleven more decoded EMsgs, six of which were EMsg `766`** - an EMsg that appears
nowhere else in either run and is not in the locked schema. No `8904` was decoded at all. The two
steps after it reported byte-identical counters, so they ran on a link the client had already closed
after the read timeout and carry no independent information about ProductInfo.

A third run then showed **no `766` at all**: the unmodelled-message list was byte-identical before and
after the ProductInfo attempt (only one further `Multi` arrived, two further EMsgs), still with no
`8904` and the same read timeout on the same healthy session. So `766` is not a deterministic answer
to `8903`; the earlier burst was most likely unrelated session traffic that coincided with the window.

Across all runs the invariant is: the session is healthy, the access-token control is answered
every time, and a body-carrying ProductInfo request is **never** answered with `8904` - with either a
silent read timeout or a close. The empty-request probe exists to separate "the EMsg is not served to
this session" from "our request body is wrong", because an empty request has no body to be wrong.

**Empty-request probe, first instrument (not evidence either way).** A fourth run sent
`ProtoPicsProductInfoRequest::default()` and reported `sent=true`, `cause=None`, `messages=2`,
`request_completed=false`, `pi_responses=0`, `link_alive_after=true`, with the control before and
after both `ok=true`. A typed cause of `None` with two messages means the probe returned as soon as
*any* message arrived - and the session pushes unrelated traffic on its own (the third run's
ProductInfo step also gained exactly one `Multi` plus one child). So that line **cannot** distinguish
"Steam answered the empty request" from "a push arrived first", and it is not treated as evidence.

**Empty-request probe, second instrument (still not a complete negative).** The probe was then made to
wait for a completion of its own Job or a typed ProductInfo response, but capped at three rounds. A
fifth run reported `sent=true cause=None messages=11 other=11 correlated=0 response_emsg=None
request_completed=false pi_responses=0 link_alive_after=true`, control before and after `ok=true`,
and a clean `logged_out=true` at the end. Eleven unrelated messages and no answer is a stronger
observation than the first run, but `cause=None` shows the round cap ended the probe before Steam went
silent, so it still does not establish that the EMsg is unserved.

**Empty-request probe, third instrument (definitive negative).** The probe now stops only on its own
Job's answer, on the channel read timeout, or on a 16-round cap reported as `round_cap=true`, and
reports `rounds`, `logged_off`, and the shape fingerprints of unmodelled messages in the window. Its
run reported `sent=true cause=Some(ReadTimeout) result=None messages=12 other=12 correlated=0
response_emsg=None rounds=5 round_cap=false logged_off=0 request_completed=false pi_responses=0
link_alive_after=false`, with `control_before ok=true` and the unmodelled shapes being ordinary
session push material (`147:3/1035B/{1}`, `5501:3/78B/{1.2}`, `768:1/30B/{1.2.7.17}`,
`5456:1/30B/{1.2.3.4.5}`), none of them matching the locked ProductInfo response field set. The
probe waited through twelve unrelated messages across five rounds until the link genuinely went
silent, with no answer, no ProductInfo page, no logoff, and no error result. `link_alive_after=false`
and the `TransportOther` control after it are the known consequence of the read timeout closing the
link, not a second finding.

That is the decisive negative: an empty body and a populated body are both answered with silence, so
request-body semantics cannot be the sole cause. The finding, the hypotheses it excludes, and the
resulting gate are recorded in
`docs/adr/0021-pics-product-info-live-interoperability-gate.md` (historical; available in Git history); the PICS product-info
path is frozen pending the schema-closure decision described there.

**Snapshot audit that corrected the ADR (fetched, verified, not committed).** The owner approved
adding `steam/steammessages_pics.steamclient.proto` from the pinned commit. A direct fetch of the
corresponding raw URL returned HTTP `404`, so that assumption was wrong and was not written into any
lock. The pinned commit tree (526 blobs, `truncated=false`) contains 114 files under `steam/` and none
matching `pics` as a file name; the upstream default branch
`d35adb23d7d48ad9673261f9572b60d1bfe06c12` also has none. Extracting the whole pinned snapshot
(tarball 871430 bytes, written only under the ignored `target/schema-inputs/`) showed that every PICS
definition in it is the legacy client set: EMsg `k_EMsgPICSBase = 8900` through
`k_EMsgClientPICSPrivateBetaResponse = 8908` in `steam/enums_clientserver.proto`, with the message
bodies in the already-locked `steam/steammessages_clientserver_appinfo.proto`, and no client-facing
service returning App, Package, or Depot metadata. The extraction cross-checked the lock exactly: it
reproduced the locked `steam/steammessages_clientserver_appinfo.proto` as
`493713f7e293fcab7deffdd3d9a0a4bbea964b1d34f9901c9f4facd0ff0d9121`, so the same route yielded the
candidate `steam/enums_clientserver.proto` (57429 bytes) as
`adb589372df0119fe5abf1c36e674840a584206d6e4ba0e6df598c182e1f3d0c`.
`tools/schema/schema-lock.json` was not modified (`git status` was clean after the fetch).

**Black-box comparison resolved W1-1: the defect was local.** A throwaway .NET probe outside both
repositories used the reference implementation only through its public API (SteamKit2 3.4.0 from the
sibling environment), authenticated the same account through the same modern unified-auth flow this
client uses, and asked the same question for the public App `480`:

```text
REF_AUTH ok=True account_matches=True steamid_present=True token_present=True
REF_LOGON result=OK steamid_present=True
REF_PICS app_id=480 job_complete=True timed_out=False
REF_PICS_CALLBACK apps=1 packages=0 unknown_apps=0 unknown_packages=0 pending=False meta_only=False \
  first_change_number=38135326 first_missing_token=False
```

The reference gets a complete ProductInfo answer on this host, for this account, for this App, while
this client timed out on every attempt. Environment and account are therefore excluded. Two probe
corrections were needed first, and both are part of the record: the first version treated "not
connected yet" as terminal, and the second used the legacy CM password logon, which a modern account
rejects with `InvalidPassword` - the modern unified-auth flow is what this client already used. The
probe was verified credential-free (`REF_CONNECT_ONLY ok=True`) before the real run.

The fix applies the difference already visible in the reference source: `CMClient.Send` assigns the
session SteamID and session id to every outgoing message and `SteamClient` exposes
`SessionID`/`SessionToken`, while this client sent `ProtoHeaderFields::default()` and stored no
identity. `AsyncCmClient` now remembers the identity a logon response delivers and stamps it into
every typed request header unless the caller set the field explicitly, and
`async_client_stamps_the_logon_session_identity_on_later_requests` asserts that both values reach the
wire after a logon response carrying `steam_id` and `client_session_id = 42`. The canonical gate
passes; the live confirmation run is the remaining step.

**W1-1 closed: the live ProductInfo round trip now works.** The confirmation run on an authorized
session returned every step `ok=true` - the first time any ProductInfo step has succeeded here:

```text
SC_PICS_DIAG step=access_token_control_before   app_id=431960 ok=true cause=None app_entries=1
SC_PICS_DIAG step=product_info_known_public_app app_id=480    ok=true cause=None pending=Some(false) app_entries=1 pi_responses=1
SC_PICS_DIAG step=product_info_target_app       app_id=431960 ok=true cause=None pending=Some(false) app_entries=1 pi_responses=2
SC_PICS_DIAG step=access_token_control_after    app_id=431960 ok=true cause=None app_entries=1
SC_AUTH_LIVE_OK logged_out=true probe=pics_diagnosis
```

`8904:2` appears in the later `top_emsgs` lists, `pending=Some(false)` shows the terminal page arrived,
and the session stayed healthy through the closing control. So the session-identity stamping fix is
what closed W1-1, and every earlier reading of the silence ("EMsg not served", "body wrong", "no
access token") was withdrawn in turn as the reference contract was read. W1-5 (App-to-Package mapping
from the ProductInfo buffer) is the next open row.

**W1-5 App-to-Depot resolution confirmed live.** The text ProductInfo buffer now reads end to end:
both App entries parsed cleanly (`product_error=None`, 82 and 289 nodes, depth 6), the `depots`
section was found in both (`product_has_depots=true`, `missing_access=Some(false)`, so the section
exists and Steam did not withhold it), and the depot identities came from the section's numeric keys:

```text
app_id=480    buffer_bytes=3031  product_nodes=82  product_depots=2 depot_keys=6 depot_keys_numeric=2
              sample_depot_keys=[229006,481,workshopdepot,baselanguages,privatebranches,branches]
app_id=431960 buffer_bytes=12821 product_nodes=289 product_depots=2 depot_keys=7 depot_keys_numeric=2
              sample_depot_keys=[workshopdepot,baselanguages,hasdepotsindlc,431961,431966,branches]
```

So `480 -> {481, 229006}` and the WallHub target App `431960 -> {431961, 431966}`. The samples also
show why the numeric filter is required: the section mixes real identities with descriptive keys
(`workshopdepot`, `baselanguages`, `branches`, `hasdepotsindlc`). Getting there took the encoding
itself, not the rules: the buffer is text KeyValues terminated by one NUL byte, which the earlier
binary reader and the earlier text reader both rejected, and each rejection was resolved from observed
coordinates (byte offsets, the byte at the stop, token counts, partial field names) rather than by
trying another layout. What remains for W1-5 is the Package half: App-to-Package from the license
list, then Package-to-Depot from a PackageInfo entry's `depotids`, which the reader already handles.

**Entitlement verified live, and the first real content-plane artifact obtained.** The `depot-key`
probe asked for the two depots the App-side document declared for the WallHub target and both were
granted:

```text
SC_DEPOT_KEY app_id=431960 depot_id=431961 granted=true key_bytes=32 cause=None
SC_DEPOT_KEY app_id=431960 depot_id=431966 granted=true key_bytes=32 cause=None
SC_AUTH_LIVE_OK logged_out=true probe=depot_key
```

That is the first non-synthetic artifact the content path has produced: a real Depot key for a real
App the account owns, obtained through the typed request a working client makes. It also settles the
authorization question for W2, because the Depot key is exactly the input the real Manifest and
download paths require.

**The license-list route is closed by observation, not by assumption.** The `packages` probe first
sent a request for EMsg `728`, which does not exist: the locked schema enumerates `727` as
`ClientSystemIMAck` and has no `728`, and the pinned reference has no license request method at all -
its `LicenseListCallback` only observes a push. After the request was removed and the client instead
waited for that push, the observation window reported `emsgs=38`, `logged_off=0`, and
`top_emsgs=[1:10,766:6,147:3,146:2,5501:2,726:1,751:1,767:1]` with no `ClientLicenseList` anywhere.
So this session is never sent the license list, and `App -> PackageId` cannot be taken from it. The
depot identities were already available from the App-side document, and the Depot key now verifies
entitlement directly, so the Package link is recorded as an open route question rather than silently
redefined: reaching it would need a reviewed route that is not in the current schema closure.

**W2 inputs are complete and live.** With entitlement already proven by the Depot key, the last input
the manifest fetch needs is which manifest to ask for, and the AppInfo document supplied it:

```text
app_id=480    manifests=[481:3183503801510301321]
app_id=431960 manifests=[431961:3687007859740550172,431966:5369633619945201395]
```

So the WallHub target resolves to `431960 -> depot 431961 (manifest 3687007859740550172)` and
`431960 -> depot 431966 (manifest 5369633619945201395)`, both with granted 32-byte Depot keys, and the
public test App resolves to `480 -> depot 481 (manifest 3183503801510301321)`. Everything the real
Manifest request needs - App, Depot, Manifest identity, Depot key, and entitlement - is now obtained
from live Steam rather than from fixtures. `app_entry_carried_access=false` on both steps is expected:
the reference sends the entry's access value, and Steam granted a zero value here while reporting
`missing_access=false`, so the entry form is the reference's and nothing was withheld.

### W2 data-plane live readings (redacted, no manifest yet)

The data plane was then built and driven live for the WallHub target in repeated rounds. Every line
below is quoted as the probe printed it: counters, statuses, lengths and labels only, never a URL, a
token, a request code or manifest content. The result is a set of **refusals**, not a manifest, and
they are recorded as such.

The probe resolves identities, the request code, the CDN node set, one token per node and the Depot
key, then fetches through `sc-cdn`. A representative run for `431960`/`431961` reported:

```text
SC_MANIFEST app_id=431960 depot_id=431961 manifest_id=3687007859740550172 received_bytes=0 sha256=
  files=0 chunks=0 chunks_with_crc=0 chunks_without_crc=0 signature_bytes=0 plain_http_candidates=3
  cdn_error=Some("unauthorized") cdn_status=Some(403) token_lengths=[48, 74, 75] code_bits=64
  attempts=[cdn-0-https:transport | cdn-0-http:unauthorized/403 | cdn-1-https:unauthorized/403 | ...]
  servers=[cdn-0 host_len=20 ipv4=10 ipv6=9 fake=0 source_id=Some(33) ... | ...]
```

The second Depot of the same App ended differently in several rounds,
`cause=Some(RemoteClosed)` with `last_failure_stage=Some("transport_receive")`: Steam closed the
session during that step, which is a session-stability item of its own rather than a CDN reading.

**What the readings excluded, each by observation.** The request code (the reference's own code was
replayed and was still refused), the CDN token's value (the token of the node the reference had just
answered on was replayed, `token_reference_matches=1`, and was still refused), the token's spelling
(a query longer than the granted token revealed that this client escaped bytes the service had
already encoded; the query now carries the granted token verbatim and its length equals the token's),
the host name (`host_len` and `vhost_len` are equal on both sides per source id), the request head (a
loopback capture of the connected reference client, taken with a dummy code and token, is byte for
byte this client's request apart from the user agent, and both user-agent values were refused), the
address family and the address itself (each of eight addresses of one node was tried twice on fresh
connections), and .NET's own resolver (it sees the same real addresses, `fake=0`).

**The refusals come from an intermediary, not from Valve.** Replaying the exact URL this client would
send through an independent implementation returned `403` with `Server: Tengine` and a 150-byte
`403 Forbidden` page ending in `openresty`; in the same minutes and the same process the reference
downloaded the manifest twice (`files=6301`). The gateway here is a soft router running OpenClash in
fake-IP mode, and turning its proxy off makes even the Steam connection time out, so this network
reaches Steam only through that proxy while the Valve CDN names are routed directly and refused.
Routing those names through the proxy changed the failure mode (`transport/ConnectionClosed`) without
producing a manifest.

One further axis was tested and excluded last: **how many requests a run makes**. The reference sends one
CDN request per run while the probe sends twelve to twenty-eight, so a run could have differed by burst
size rather than by content. In single-request mode (`SC_MANIFEST_SINGLE=1`, which sends one request per
user-agent profile on the first candidate and skips the address walk and the chunk phase) the two requests
were still refused - `attempts=[cdn-0-https-ownua:transport | cdn-0-https-refua:transport]` for one depot,
`unauthorized/403` for the other - so burst size is not the difference either.

The last measurable axis was the address, and it is excluded too. Walking one node's addresses with the
reference's own request code and token, pinned one at a time, returned `403 (server=nginx)` for **all
sixteen** of its IPv4 addresses - all of them Chinese ISP edges - and a connection failure for all eight
IPv6 ones, in the same run in which the reference's own client reported
`REF_MANIFEST ok=True source_id=29 files=6301`. The addresses this probe walks are a subset of that
refused set, so no choice of address explains the difference, and the plain .NET client and curl were
already shown to fail on the very same URL.

**The defect was one character, and the capture found it.** A `tcpdump` of the reference's successful
request and of this client's request showed the whole difference:

```text
reference (200): GET .../5/17677837847235535380?auth_key=1789996029-6661351062125975434-0-b0a915bf...
this client:     GET .../5/17677837847235535380??expiration_time=1790006841&token=b2cb5061...
```

Steam grants the CDN token as a query fragment that already begins with `?` (`?auth_key=...`,
`?t=...&k=...`, `?expiration_time=...&token=...`). The reference assigns it through `UriBuilder.Query`,
which drops exactly one leading `?`; this client appended it verbatim and sent `??auth_key=...`, a
malformed query every node answered with 403. The fragment now loses one leading `?` and is otherwise
untouched, and the offline capture that had justified "verbatim" could not show this because its dummy
token had no leading `?`. With the fix, a live run fetches real manifests:
`received_bytes=919493 sha256=54c125cf...` for depot 431961 and `received_bytes=9643
sha256=e1297b2c...` for depot 431966, each through `attempts=[... :ok]`.

**Both depots read end to end and their chunks verify.** The final live run for the WallHub target
reported, for depots 431961 and 431966:

```text
SC_MANIFEST app_id=431960 depot_id=431961 manifest_id=3687007859740550172 received_bytes=919493
  sha256=54c125cf45952613063be84d3c6c552908ea9337b45d5326365003eb2444b0a6 files=6301 chunks=5153
  chunks_with_crc=5151 chunks_without_crc=2 crc_matched=64 crc_mismatched=0 crc_missing=5089
  chunks_downloaded=64 chunk_bytes=3417900 chunk_checksum_verified=true signature_bytes=128
  parse_error=None attempts=[... :ok]
SC_MANIFEST app_id=431960 depot_id=431966 manifest_id=5369633619945201395 received_bytes=9643
  sha256=e1297b2ceac06d15bf1706b47ebec39762e06de362e9fb1368e06fd8c3ba953b files=76 chunks=74
  chunks_with_crc=74 chunks_without_crc=0 crc_matched=64 crc_mismatched=0 crc_missing=10
  chunks_downloaded=64 chunk_bytes=7294991 chunk_checksum_verified=true signature_bytes=128
  parse_error=None attempts=[cdn-0-https-ownua:ok]
```

Both sampled chunk sets verified completely - 64 of 64 in each depot, decrypted, decompressed by the
payload's own magic and hashed with Steam's Adler-32 - so the checksum path, the container, the envelope,
the encrypted filenames and the structural preflight are all exercised on real content. The signature is
recorded by presence and length only, as the approved policy requires.

**An earlier run's line for depot 431961:**

```text
SC_MANIFEST app_id=431960 depot_id=431961 manifest_id=3687007859740550172 received_bytes=919493
  sha256=54c125cf45952613063be84d3c6c552908ea9337b45d5326365003eb2444b0a6 files=6301 chunks=5153
  chunks_with_crc=5151 chunks_without_crc=2 signature_bytes=128 parse_error=None
  attempts=[... cdn-1-https-ownua:ok]
```

`files=6301` is exactly what the pinned reference reports for the same App, Depot and manifest; the
reference adds `encrypted=True` where this run reports `filenames_encrypted=false`, because this SDK
decrypted the names with the granted Depot key before validating them - the difference is the work the
key did. The signature is recorded by presence and length only, as the approved policy requires, and no
URL, token, request code or manifest content appears in the line. An earlier run reported depot 431966 as
`files=76 chunks=74 signature_bytes=128 parse_error=None`.

**The same pipeline on depot 431966 in an earlier run:**

```text
SC_MANIFEST app_id=431960 depot_id=431966 manifest_id=5369633619945201395 received_bytes=9643
  sha256=e1297b2ceac06d15bf1706b47ebec39762e06de362e9fb1368e06fd8c3ba953b files=76 chunks=74
  chunks_with_crc=74 chunks_without_crc=0 chunks_downloaded=64 chunk_bytes=1540368
  chunks_not_fetched=10 signature_bytes=128 parse_error=None
```

That is the container unzipped, the envelope decoded, the encrypted filenames decrypted and the
structural preflight passed, with the signature recorded by presence and length only as the approved
policy requires. The corrections were: whitespace-tolerant base64 for the encrypted names (the live name
carried two whitespace bytes and a length that was not a multiple of four, which every strict decoder
refused), and a chunk-coverage check that no longer assumes the payload lists chunks in offset order -
depot 431961's first chunk sat at 2 MiB with its size completing the file exactly, which is contiguous
coverage in another order. The same reference reading that settled the layout also settled what a chunk
checksum is: the Adler-32 of the *decompressed* payload, after decryption, with the compression detected
from the payload's own magic. The probe therefore reports fetched chunks as missing rather than matched
until decompression is wired into that path, and says so in `chunk_checksum_verified`.

**What that run then showed is a parse rejection, not a fetch failure.** Both manifests arrived and both
were refused by the local chain with `cause=Some(Protocol)`, so the probe now reports which stage refused
them as a redaction-safe reason word in `parse_error`, and the next run names it.

So the data-plane code path, its bounds and its counters are in place and tested offline, and the
missing artifact is an environment that can carry one CDN request to the manifest. That is an
ADR 0020 evidence-driven stop for this item, not a protocol question, and every reading above is
retained so the remaining live evidence can be added without repeating the exclusions.

What remains for W2 is the data plane itself: the request code, CDN authorization, the HTTPS fetch,
Depot-key decryption, and the real envelope, ZIP and CRC verification. None of that exists yet beyond
the synthetic intermediate model of ADR 0019, and it is the largest remaining block in the project.

**The Manifest authorization chain is live end to end.** Every step a real fetch needs before the
bytes move is now verified against Steam:

```text
SC_MANIFEST_ACCESS app_id=431960 depot_id=431961 manifest_id=3687007859740550172 \
  request_code_granted=true servers=3 host_available=true cdn_token_granted=true token_expiry=1789925564
SC_DEPOT_KEY       app_id=431960 depot_id=431961 granted=true key_bytes=32
SC_MANIFEST_ACCESS app_id=431960 depot_id=431966 manifest_id=5369633619945201395 \
  request_code_granted=true servers=3 host_available=true cdn_token_granted=true token_expiry=1789932766
SC_DEPOT_KEY       app_id=431960 depot_id=431966 granted=true key_bytes=32
```

So one call now resolves the manifest identity from the App's own document, obtains a manifest request
code, lists content servers, authorizes a CDN token for a named host, and fetches the Depot key - and
the probe reports only whether each step was granted plus a server count and token expiry, so the
request code, the token, and any URL built from them never leave the client. A zero cell id was
sufficient for `GetServersForSteamPipe` here, which is worth knowing before the fetch path relies on a
cell.

What is left in W2 is the data plane alone: the HTTPS fetch, Depot-key decryption, the real envelope
and its signature section, ZIP and CRC validation, then download, resume and Range. None of that exists
beyond the synthetic intermediate model, and two of its policy questions - the signature algorithm and
key policy, and filename decryption - are still open in ADR 0019.

Because EMsg `766` turned out not to be a deterministic answer to `8903`, the client no longer draws
any conclusion from the shape of unmodelled traffic. It still records a bounded **shape fingerprint**
of every unmodelled message instead of guessing a name: EMsg, count, body length, and the distinct
protobuf field numbers present (never field values). Comparing those numbers against the locked
`CMsgClientPICSProductInfoResponse` metadata - `1` apps, `2` unknown_appids, `3` packages,
`4` unknown_packageids, `5` meta_data_only, `6` response_pending, `7` http_min_size, `8` http_host -
remains available if an unmodelled answer ever recurs. The harness prints the fingerprints as
`unknown=[emsg:count/len/{fields}]` on every step.

## Live Evidence: Target Item Public Classification (re-verified)

The credential-free `workshop` mode was run again in this environment for the ADR 0020 target,
AppID `431960` / Workshop item `3757825891`, and reported:

```text
SC_WORKSHOP_PUBLIC_METADATA app_id=431960 item_id=3757825891 title_present=true type=Some("Scene") \
  file_size_bytes=Some(13837000) removed=false incompatible=false depot_backed=None
```

This does **not** reproduce the earlier record that the item reports removed and incompatible status.
The item is publicly classified as a Scene of about 13.837 MB and is neither removed nor incompatible
today; whether the earlier record was a stale observation or a parser artefact cannot be settled from
the repository alone. `depot_backed=None` remains correct: public HTML never proves Depot backing or
download authorization, and this run grants none.

The harness was also exercised for argument handling and secret input: it lists every mode in its usage
line, rejects `session-liveness` without `--account`, and refuses a password when stdin is not a
terminal (`secret input requires an interactive terminal`), which confirms that credential entry must
happen at a local terminal as ADR 0020 requires.

## Verification Snapshot

Run in this environment against commit `c220522` plus the documentation changes that follow it.

| Command | Result |
|---|---|
| `./scripts/check.sh` | pass (format, 389 offline tests, Clippy with warnings denied, secret scan) |
| `check-secrets`, `check-abi`, `check-protocol`, `check-services` | pass |
| `check-c`, `check-cpp`, `check-dotnet`, `check-node`, `check-node-range` | pass |
| `check-schema`, `check-android` | pass |
| `check-http-fault`, `check-process-resume`, `check-bindings` | pass (see the note below) |
| `check-supply-chain` | **passes**: 106 packages, 0 findings, after the reviewed W0-7 allowlist |
| `check-android-aar`, `check-android-aar-device` | cannot run: `SC_ANDROID_GRADLE_MISSING` (Gradle 8.12.1 is not installed) |
| `check-android-device` | **passes** against the connected ARM64 device; reports `SC_ANDROID_CONFORMANCE_OK checksum=ee9e0d78 manifest_bytes=127` |

Fourteen of the nineteen checks pass; the other four are blocked by an owner decision or by a missing
local toolchain, never by an unknown failure. No check is recorded as passing without having been
observed to pass here.

### Full Suite Re-Verification (round 26)

Every specialized check script was run, not only `./scripts/check.sh`. Ten pass: `check-secrets`,
`check-abi`, `check-protocol`, `check-services`, `check-c`, `check-cpp`, `check-schema`,
`check-node`, `check-node-range`, `check-dotnet`, plus `check-http-fault` and `check-process-resume`
after the fix below. Four findings:

- `check-http-fault` and `check-process-resume` failed with "cannot update the lock file ... because
  --locked was passed": their standalone lock files were incomplete. No manifest or lock file in this
  repository was changed by any commit of this session (verified with `git diff --stat`), and both
  failures reproduce identically in a worktree checked out at the baseline commit `e99b37f`, so this
  was a pre-existing defect rather than a regression. Regenerating both lock files offline made both
  harnesses pass.
- `check-supply-chain` fails on the two duplicate-version findings above, at the baseline too.
- `check-android` failed for a different reason than the record claimed: the NDK is present, but NDK
  r27 ships only API-suffixed tool wrappers while cc-rs searches for `aarch64-linux-android-clang`.
  Exporting `CC_/CXX_/AR_<target>` at the real tools makes the ARM64 and ARMv7 cross-build pass.
- `check-bindings` could not reach its clean-consumer phase at all: it runs `check-android-aar.sh`
  first, and that script exited silently when Gradle was absent, so `set -e` stopped the run. The
  Java step is now reported as skipped with a distinct `SC_BINDINGS_JAVA_SKIPPED` line and the rest
  proceeds. With that change the clean C, C++, .NET, and Node consumers all pass; the Java consumer
  cannot be verified here because the AAR needs Gradle 8.12.1, which is not installed.
- The three Android harness scripts now fail with an explicit reason (missing NDK linker, Gradle, or
  build tools) instead of exiting 1 with no output, so a blocked check is never mistaken for a pass.

This means several verification rows recorded earlier in this table were **overstated**, and they are
corrected above. Nothing in the repository may be reported as verified here unless the listed command
was actually run in this environment and passed.

The workspace can prove Linux host behavior and Android ARM64 cross-compilation. Historical local
evidence records Android device runtime conformance, but no Windows host or live Steam test is
available in this environment; the supplied ADB endpoint currently refuses connections. These checks
do not yet prove process-death recovery or a platform support claim.

## TODO State

### Foundation

- [x] Independent Git repository initialized.
- [x] Temporary internal `sc-` prefix selected; public naming remains blocked by trademark review.
- [x] Apache-2.0 intent recorded; publication remains blocked pending formal review.
- [~] MSRV 1.85 workspace policy is recorded; the local stable compiler currently reports Rust
  1.98.0, but the compiler channel is not exact-pinned.
- [x] Runtime ADR records synchronous core plus optional Tokio orchestration.
- [x] Minimal workspace, lockfile, format/test/Clippy scripts, CI, and Android linker strategy.
- [x] Initial ADR queue, fixture policy, contribution and security boundaries.
- [x] Credential-shaped secret scan integrated into the canonical check.
- [x] Offline dependency/license inventory and CycloneDX-like SBOM foundation with explicit policy.
- [ ] Release gate: vulnerability audit and formal license approval remain required; they do not block
  local development.

### Depot And Recovery Data Plane

- [x] Synthetic, legal-by-authorship fixture policy documented.
- [x] Bounded Manifest model/parser and malformed-input tests.
- [x] Safe filename/path normalization and traversal/device-path rejection.
- [x] Steam checksum, AES, VZstd, VZip/LZMA, and stored ZIP tests.
- [x] Local download plans, staging, atomic publication, checkpoints, budgets, cancellation,
  pause/resume, partial reads, source faults, checkpoint corruption, and interruption tests.
- [x] Credential-safe external access-material and injected HTTP/CDN boundary with loopback fault tests.
- [x] Standalone HTTP fault server/client covers headers, first byte, stall, truncation, wrong length,
  status, and chunked responses.
- [x] Standalone SIGKILL process-restart harness proves committed Chunk reuse and final hash equality.
- [ ] Live CDN validation with externally supplied permitted access material.

### Range Stream

- [x] `read_at`, range-to-Chunk mapping, read-through cache, bounded LRU, prefetch metadata,
  foreground priority, seek generation, stale cancellation semantics, and deterministic tests.
- [x] Standalone Node HTTP Range adapter using the Node native preview.
- [ ] Player adapters for Media3, Windows, and Linux.
- [ ] Real-content rebuffer/seek tests.

### Control Plane

- [x] Transport-independent frame, correlation, timeout, retry, and candidate policy primitives.
- [x] Schema-free CM TCP `VT01` envelope, EMsg protobuf marker, basic/extended/protobuf headers,
  bounded common-header fields, host-owned TCP channel, bounded WebSocket frames, heartbeat codec,
  wire Job IDs, CM discovery policy, message routing, wire correlation, synthetic replay driver,
  and host-owned WebSocket link.
- [x] Executable host-owned session controller composes adapter connect/send/complete, pending
  rollback, disconnect retention, and stable replay of capability metadata.
- [x] Schema-free content-access orchestration validates App/Depot/Manifest identity, Depot Key,
  Manifest Request Code, CDN candidates, and secret-safe handoff to `sc-cdn`.
- [x] Pinned candidate provenance lock, owner-approved public-source policy, and retrieval/verification tooling.
- [x] Select and lock the minimum exact CM/login/content-manifest schema paths and import closure.
- [x] Implement the first independently maintained typed Rust body boundary and bounded `CMsgMulti` dispatch.
- [x] Implement the first standard-library plaintext TCP CM channel and bounded receive integration.
- [x] Implement the synchronous typed `CmClient` composition around TCP framing, Job IDs, router,
  protobuf body encoding, and typed response decoding.
 - [x] Implement Tokio-backed asynchronous plaintext TCP channel/link with bounded address resolution,
   connect/read/write timeouts, cancellation-safe close, fragmented envelope receive, and EOF handling.
- [x] Add an explicit Steam3-encrypted Tokio TCP channel with bounded legacy channel handshake,
  RSA-OAEP-SHA1 session exchange, AES-256/CBC/HMAC-SHA1 payload filtering, and loopback conformance.
- [x] Implement the asynchronous typed CM client, anonymous logon metadata mapping, and automatic
  connection-heartbeat response on the bounded plaintext link.
- [x] Add the optional Tokio TLS-over-TCP channel with explicit-root trust configuration, hostname
  validation, bounded handshake/read/write operations, loopback encrypted-I/O tests, and
  cancellation-safe teardown. System trust-store, proxy, and live CM behavior remain open.
- [x] Add the direct bounded HTTP/1.1 WSS adapter with strict upgrade validation, fresh secure
  nonces/masks, control-frame handling, CM-envelope mapping, and TLS loopback integration tests.
- [x] Add bounded asynchronous failover across caller-provided CM candidates with typed connection
  failure categories, total-attempt/deadline limits, health updates, and cancellation-safe teardown.
  Live Steam CM discovery, protocol probing, and live evidence remain open; candidate cooldown is
  implemented.
- [~] Add bounded live CM discovery. The fixed public Directory request and bounded TCP/WSS response
  parser, explicit-root HTTPS execution, success TTL, failure backoff, invalidation state, and
  candidate cooldown are implemented; system trust/proxy adapters, protocol probing, and controlled
  live runtime evidence remain open.
- [~] Add asynchronous heartbeat scheduling, timeout teardown, explicit reconnect cleanup, and a
  safe default that never replays pending requests across a physical connection; idempotent replay
  policy remains open.
- [~] Add bounded legacy EMsg classification and schema-derived
  `CMsgClientServiceMethodLegacy` request/response dispatch with opaque serialized method bodies and
  method-identity validation. Authentication service request/response calls and method-identity checks
  are now implemented; complete generated EMsg/service coverage remains deferred.
- [~] Start the Rust-owned application-service composition: stable command/event vocabulary,
  platform-port reporting, anonymous CM session composition, internal provider construction, and
  pre-network port validation are implemented. Account password authentication, RSA encryption,
  Guard challenge events, polling, and access-token CM handoff are implemented as a preview provider;
  secure-store restore/revoke, QR, Workshop, authorization, real CDN, download, and stream providers
  remain.
- [~] Pin the deterministic Rust generator/compiler/runtime and replace the interim hand-maintained
  codec with reproducible generated output. Generator/runtime/formatter and the first authentication
  field metadata are pinned and consumed by the codec; complete generated message codecs remain.
- [~] Live CM discovery, typed Steam Jobs, License, PICS, Depot Key, Manifest Request Code, Content
  Directory, and CDN Token service implementation. License list retrieval and package-entitlement
  gating, Depot Key validation, ContentServerDirectory Manifest Code/CDN Token, bounded server-list
  request/response, PICS access-token, opaque ProductInfo request/response, and an async multi-host
  Rust-owned grant composition are implemented; App-to-package mapping, proactive token expiry,
  live evidence, and real CDN access remain.
- [~] Real Manifest and CDN data plane. Known protobuf metadata, payload, and signature sections now
  decode through a bounded composite seam into an identity-checked intermediate model. The confirmed
  raw envelope markers, little-endian section lengths, ordering, end marker, and strict bounds are
  implemented; the caller supplies App identity while metadata echoes and validates Depot/Manifest
  identity. CDN ZIP extraction, signature verification, filename decryption, compression/checksum
  semantics, and real CDN/chunk integration remain.
- [~] Account password authentication, Guard challenge events, bounded polling, and access-token CM
  handoff are implemented with in-memory credentials; QR, Refresh Token restore/revoke, secure-store
  adapters, and live Steam evidence remain.
- [ ] Workshop details/search/comments/subscription/favorite/personal-content services.

### ABI And Bindings

- [x] Preview C ABI version, fixed-width status, handles, lifecycle/task events, error retrieval,
  panic containment, bounded event polling, overflow status, and ownership tests.
- [x] Preview caller-owned stream read ABI, ownership, bounds, cancellation, and C conformance.
- [x] JNI bridge, ARM64 AAR, Kotlin `suspend`/`Flow`, Java consumer build, and APK harness build.
- [x] Linux C# managed runtime conformance with SafeHandle; NuGet RID packaging remains open.
- [x] Linux x64 Node N-API preview, Promise/AsyncIterator/AbortSignal surface, and clean consumer.
- [x] C++ RAII task/event/stream preview, static/shared linkage and ABI symbol baseline.
- [~] Cross-platform packaged bindings and stable ABI support claim remain open; Android device runtime
  conformance has historical local evidence, but was not rerun in this pass.

### Platform And Product

- [ ] Windows x86_64 CI runtime and filesystem verification; workflow is present but hosted CI has not run here.
- [x] Isolated Android ARM64 native and AAR/APK conformance harnesses built without sibling writes.
- [~] Android physical-device runtime conformance has historical evidence on one authorized ARM64 device;
  the current device endpoint is unavailable.
- [ ] Android process-death recovery and lifecycle persistence evidence.
- [ ] Linux/Windows/Android live content parity and byte-identical result evidence.
- [ ] WallHub opt-in adapters, A/B parity/performance tests, rollback path, and production migration.
- [ ] Security, privacy, Steam terms, schema/fixture licensing, dependency/SBOM, trademark, and
  release-supply-chain reviews.
- [ ] v1.0 publication and support claims. Compilation alone must not close this item.

## Release Blockers And Local Inputs

- The generator/formatter/output policy for the locked schema closure is pinned; the Rust compiler
  channel is still stable rather than exact-pinned. Live protocol evidence and formal release review
  remain separate gates.
- Legal, terms, privacy, trademark, fixture, and publication review remain release gates and do not block
  local compilation or controlled personal testing.
- A Windows host and a reachable authorized Android device are required only for their corresponding
  runtime evidence. The isolated APK/device harness exists; the supplied ADB endpoint currently refuses
  connections.
- Kotlin/Java JNI, Node N-API, and packaged native artifacts are preview-only; no public package is
  supported or published.
- Full Steam control plane, Workshop, live CDN, player adapters, and WallHub production migration
  require additional protocol maintenance and runtime evidence; formal legal review is a release gate.
- Dependency/license audit tools are not installed locally; publication cannot proceed on the current
  evidence, but local development can continue.

## Historical next-milestone snapshot (superseded)

At that time, the next dependency-ready item was the real Manifest envelope/CDN integration in the now-removed `docs/IMPLEMENTATION_TODO.md`; the following paragraphs record the evidence produced by that historical campaign. They are not current instructions. The active queue is `docs/IMPLEMENTATION_PLAN.md`.

The now-removed `docs/UNIFIED_WALLHUB_BACKEND_ROADMAP.md` historically described both WallHub products retaining their graphical shells and platform lifecycle integrations while sharing one Rust-owned Steam session, Workshop, authorization, Depot, download, recovery, cache, and Range-stream engine. The six specifications now own that target.

### W2 data plane: the closing run

One run produced every reading the queue still needed:

```text
SC_MANIFEST app_id=431960 depot_id=431961 manifest_id=3687007859740550172 received_bytes=919493
  sha256=54c125cf45952613063be84d3c6c552908ea9337b45d5326365003eb2444b0a6 files=6301 chunks=5153
  chunks_with_crc=5151 chunks_without_crc=2 crc_matched=64 crc_mismatched=0 crc_missing=5089
  chunks_downloaded=64 chunk_bytes=3417900 chunk_checksum_verified=true stream_bytes_read=310
  stream_cache_hits=0 stream_cache_misses=1 signature_bytes=128 parse_error=None
SC_MANIFEST app_id=431960 depot_id=431966 manifest_id=5369633619945201395 received_bytes=9643
  sha256=e1297b2ceac06d15bf1706b47ebec39762e06de362e9fb1368e06fd8c3ba953b files=76 chunks=74
  chunks_with_crc=74 chunks_without_crc=0 crc_matched=64 crc_mismatched=0 crc_missing=10
  chunks_downloaded=64 chunk_bytes=7294991 chunk_checksum_verified=true stream_bytes_read=262144
  stream_cache_hits=0 stream_cache_misses=1 signature_bytes=128 parse_error=None
SC_WORKSHOP app_id=431960 published_file_id=1513497429 depots=0 workshop_depot=Some(431960)
  published_file_is_depot=false sources=[] cause=None
```

Both depots read end to end, every sampled chunk verified against the manifest's own checksum rule, and
a bounded range of each manifest's first file streamed back through the reader - so the container, the
envelope, the encrypted filenames, the structural preflight, the CDN fetch, the decryption, the
decompression, the checksum rule and the Range and cache paths all ran on real content in one session.

The Workshop line is a reading rather than a resolution: the consumer App names `depots/workshopdepot`
as **431960, its own App id**, the published file's identity is not one of its depots, and this read
collected no numeric depot ids at all - while the identity probe read `431961` and `431966` from the same
App. That difference was recorded as an open reconciliation point about which section each read receives,
not resolved by assumption. It is resolved below (see "The `depots=0` reconciliation"): the two readers
dispatched on the document's shape differently, and the `workshopdepot` value is a genuine declaration.

### Phase 8: the data plane composes through one crate-owned call

`sc-content::composition` is now the place the download and streaming planes are assembled, and nothing
outside it builds a plan, a storage root or an engine:

```text
DepotDownloadRequest { manifest, storage_root, destination, checkpoint_path, config }
  -> FileStorage::new(storage_root)        // rejects an unsafe root before any work
  -> DownloadPlan::new(manifest)           // validates the chunk layout
  -> DownloadRequest::new(plan, destination, checkpoint_path)
  -> DownloadEngine::new(storage, config).run(&request, source, control)
  -> DownloadResult { committed_bytes }    // the business summary: durable bytes only
  + ContentEvent::DownloadFinished { .. }  // counts, on the bus, when one is subscribed
```

`open_range_stream` composes the same kind of `ChunkSource` into a bounded read-through `RangeStream`
through the crate's own `SourceChunkReader`, and `read_range_into` serves a range and publishes
`StreamServed` from the stream's own cache counters. The engine's own vocabulary is re-exported from
`sc-content`, so an application composes through the high-level crate alone and still writes down no
transport, plan or staging detail.

Readings from the offline test that exercises it (synthetic manifest, synthetic source, a temp root):

```text
cold run: DownloadFinished { outcome: Completed, network_bytes: 16, written_bytes: 16, retry_count: 0,
                              checkpoint_count: 1, cache_hits: 0, cache_misses: 2 }
           published file reads back as the payload
warm run: DownloadFinished { outcome: Completed, network_bytes: 0, written_bytes: 0, retry_count: 0,
                              checkpoint_count: 0, cache_hits: 1, cache_misses: 0 }
           committed_bytes = 16, nothing fetched, nothing written
```

The two cache misses on the cold run are the two staging probes (one file, one chunk); the warm run
recognises the committed file before its chunks are reconsidered, so it misses nothing. That pair is
recovery and cache reporting emitted by the download plane itself, which is what the events item was
still missing; the stream side reports its own cache through `StreamServed`. `./scripts/check.sh` passes
with 90 `sc-content` tests.

### Phase 9: rate-limit and retry semantics without a schema

The unblocked half of the Phase 9 item is now a mechanism instead of advice a caller has to interpret:

```text
WorkshopRetryPolicy { max_attempts, max_delay_ms }
  decide(attempts, error) -> Retry { delay_ms, attempt } | Stop { reason }
    Never                  -> Stop { NotRetryable }
    AfterAuthentication    -> Stop { RequiresInteraction }
    Immediately            -> Retry { delay_ms: 0 }
    AfterDelay { d }       -> Retry { delay_ms: d }        // d above the ceiling -> Stop
    AfterRateLimit { r }   -> Retry { delay_ms: r }        // r above the ceiling -> Stop
    attempts >= max_attempts -> Stop { AttemptsExhausted }

RateLimitGate  // pure: the caller passes the monotonic millisecond it already has
  record_rate_limit(now_ms, retry_after_ms) -> open_at = max(open_at, now + retry_after)
  is_open(now_ms) / remaining_ms(now_ms) / clear()
```

Two decisions are deliberately refusals rather than silent adjustments. A server rate limit longer than
the caller's ceiling stops the operation (`RateLimitExceedsCeiling`) instead of being shortened, because
waiting less than the server asked ignores its instruction; the gate keeps the reopening time, so a later
call still honours it. And a policy of zero attempts is invalid rather than a policy that always fails,
with `WorkshopRetryPolicy::none()` as the supported single-attempt form. Neither type sleeps, spawns or
reads a clock - that keeps the crate free of a timer dependency and the policy testable directly.

Readings from the new tests (25 in `sc-workshop`, 90 in `sc-content`):

```text
decide(0, unavailable[AfterDelay 250ms])      -> Retry { delay_ms: 250, attempt: 1 }
decide(2, rate_limited[0ms])                  -> Retry { delay_ms: 0,   attempt: 3 }
decide(3, unavailable)                        -> Stop { AttemptsExhausted }
decide(0, access_denied[Never])               -> Stop { NotRetryable }
decide(0, authentication_required[AfterAuth]) -> Stop { RequiresInteraction }
decide(0, rate_limited[1000ms]) with ceiling 1000 -> Retry { delay_ms: 1000 }
decide(0, rate_limited[1001ms]) with ceiling 1000 -> Stop { RateLimitExceedsCeiling }
gate: record(1000, 5000) -> closed at 5999 (1ms left), open at 6000; a later shorter answer at 6000
      cannot reopen it before 6100; clear() opens it at once
```

Live typed dispatch, the real details/search operations and permitted live smoke tests remain blocked on
the reviewed schema path recorded above, and nothing here guesses a field number to move them.

### Phase 8: the vocabulary gets a wire form with no text in it

`sc-content::wire` publishes the record each command name and content event is written as:

```text
sc-vocab/1 <record> [<field>=<value>]...

sc-vocab/1 engine.start
sc-vocab/1 download.start app_id=431960 depot_id=431966 manifest_id=5369633619945201395
sc-vocab/1 event.stream_served bytes=262144 cache_hits=0 cache_misses=1
sc-vocab/1 event.download_finished outcome=2 network_bytes=3417900 written_bytes=0 retry_count=2
          checkpoint_count=7 cache_hits=0 cache_misses=0
```

A value is a decimal integer, never text. That is the secret boundary made structural: a password, Guard
code, refresh token or signed URL has no spelling in this grammar, so it cannot be written by accident and
does not depend on a filter that a later edit could forget. A closed set of meanings such as the terminal
outcome is published as its own table (`DOWNLOAD_OUTCOMES`) rather than as a word, and the reverse mapping
is held against it by a test.

The command direction is partial by decision and the decision is published, not implied:

```text
cache.evict cache.set_limit download.cancel download.pause download.resume download.start
engine.close engine.start session.login session.logout session.restore storage.reconcile
stream.close stream.open workshop.resolve       -> Supported, with their field names in order
session.respond_to_challenge                     -> LocalOnly  (the answer is user-entered)
workshop.query                                   -> Unmapped   (no wire form yet)
```

`session.login` writes only its anonymous form; the account form is refused as `LocalOnly`, because the
account name reaches the session through the host's own local channel and this one never carries it. A test
walks `ApplicationContract::COMMANDS` against `COMMAND_ENCODINGS`, so a command cannot be added to the
published surface without deciding what it carries, and the encoded form of every supported record
round-trips.

Refusals are typed and never echo the peer: `MissingVersion`, `UnknownRecord`, `Malformed { record }` and
`OutOfRange { record, field }` name only this build's own record and field spelling. A record name is echoed
only when it matches the grammar this build writes, so a peer cannot make a diagnostic print something
shaped like a credential - a test decodes `sc-vocab/1 auth_key=SECRETVALUE` and asserts the rejected text
appears nowhere in the error. The second test decodes a value wider than the model (`app_id` above
`u32::MAX`) and an outcome code no variant publishes, and both are refused. `./scripts/check.sh` passes with
102 `sc-content` tests.

### The composition root, demonstrated end to end

`crates/sc-content/examples/depot_download_and_stream.rs` runs the whole composed path offline and prints
what it observed:

```text
all inputs below are synthetic; no network or Steam access happens
cold download: committed_bytes=50 file_bytes=50 matches_manifest=true
  event sc-vocab/1 event.download_finished outcome=0 network_bytes=50 written_bytes=50 retry_count=0
        checkpoint_count=3 cache_hits=0 cache_misses=4
warm download: committed_bytes=50
  event sc-vocab/1 event.download_finished outcome=0 network_bytes=0 written_bytes=0 retry_count=0
        checkpoint_count=0 cache_hits=1 cache_misses=0
range read: bytes=20 text="first span the secon"
  event sc-vocab/1 event.stream_served bytes=20 cache_hits=0 cache_misses=2
stream cache: hits=0 misses=2 entries=2 bytes=31
temporary root removed; nothing was written outside it
```

The cold run writes the file and commits three checkpoints; the warm run recognises the committed file and
fetches nothing; the range read starts four bytes into the first chunk and returns twenty bytes spanning
into the second, which the printed text shows byte for byte. The two events are printed through the wire
encoder, so the example doubles as the frontend's view of the vocabulary.

### The ABI conformance check was red and nothing ran it

Running the binding checks by hand surfaced two things about `scripts/check-abi.sh`: it failed, and no other
script or the repository guidelines referenced it, so nothing had noticed. The failure was a false positive
in the static-archive comparison:

```text
--- expected-symbols.txt
+++ public-symbols-static.txt
+sc_muladd
static public sc_* symbol set differs from the source-controlled allowlist
```

`sc_muladd` is not ours. A static archive bundles every dependency's objects, and `ring`'s curve25519 C code
defines a **local** helper with that name; the check's `nm --defined-only` filter saw it because it kept
local and global definitions alike. A public ABI is made of global definitions, so the static comparison now
keeps only those, and the evidence is unambiguous:

```text
$ nm --defined-only --format=posix target/debug/libsc_content_ffi.a | awk '$1 ~ /^sc_/ { print $2 }' | sort | uniq -c
     17 T
      1 t
$ ... | awk '$1 ~ /^sc_/ && $2 ~ /^[a-z]$/ { print $1 }' | sort -u
sc_muladd
```

Seventeen global definitions, exactly the allowlist; one local symbol, reported as local. The dynamic
comparisons never needed the filter because a dynamic symbol table has no local entries, which is why they
had been passing while the static one did not.

The check is no longer orphaned: `./scripts/check-c.sh` runs it after the linked C smoke test, so the C ABI
gate now enforces the layout, the public symbol set, C-name hygiene, and shared/static linkage on every run
rather than only when a person remembered the script existed.

### Bindings and AAR evidence, measured rather than assumed

With the ABI check wired in, the unified binding verification was run end to end:

```text
== producer and existing binding checks ==
ABI conformance passed (layout, symbols, shared/static linkage, version, errors, C names)
dotnet runtime conformance passed: ABI load, lifecycle, event status, stream read, disposal, invalid status
SC_ANDROID_GRADLE_MISSING: no Gradle executable at
  /root/.gradle/wrapper/dists/gradle-8.12.1-bin/.../gradle-8.12.1/bin/gradle; set GRADLE to an installed Gradle 8.x
SC_BINDINGS_ANDROID_AAR_UNAVAILABLE: the ARM64 AAR could not be built, so the Java consumer cannot be verified
== clean consumer checks (producer toolchains hidden) ==
clean .NET consumer passed
clean Node consumer passed
SC_BINDINGS_CLEAN_CONSUMERS_OK
SC_BINDINGS_JAVA_SKIPPED: C/C++, .NET, and Node consumers passed; the Java consumer was NOT verified
SC_BINDINGS_PREVIEW_ONLY: C/C++, .NET, and Node consume current local preview artifacts
```

So four clean consumers are verified against local preview artifacts and the Java one is not. The reason is
an environment gap, not a code result: the isolated AAR project pins Android Gradle Plugin 8.7.3, the script
requires Gradle 8.x at a fixed path, and this machine caches only Gradle 9.3.1 (JDK 17 and the Android NDK
are present). AGP 8.7.3 does not accept Gradle 9, so the AAR step stays skipped and no Java claim is made -
`SC_BINDINGS_PREVIEW_ONLY` and `SC_BINDINGS_JAVA_SKIPPED` say exactly that instead of reporting a pass.

### Two harnesses had silently stopped building

Sweeping every specialized check found two reds that no gate had run, and both were caused by real changes
that landed without their harnesses being updated:

```text
check-http-fault.sh     EXIT=101  error[E0063]: missing fields `address_override`, `omit_connection_close`,
                                 `prefer_ipv4` and 1 other field in initializer of `HttpRequest`
check-process-resume.sh EXIT=101  cannot update the lock file ... because --locked was passed to prevent this
```

The fault client's `HttpRequest` literal predated three diagnostics fields and the optional
`Connection: close` header; `127e3bb` added them to `sc-cdn` and left the harness behind. The two lock files
went stale because `sc-content` gained its `sc-storage` dependency in `a884004` and the standalone
manifests resolve their own lock: `auth-live` and `android/rust-conformance` were stale for the same reason
and are regenerated here too, so a `--locked` live run still works. Every lock change is additive or a
Cargo disambiguation between the two already-present `getrandom` versions; no dependency version moved.

Both harnesses now pass, with their own readings:

```text
Rust HTTP fault client passed all loopback scenarios
process-resume: child SIGKILL recovery passed; first chunk fetches on resume: 0
```

`check-android.sh` also passes now: the earlier record that it "cannot run" because the NDK was absent is
out of date, since NDK 27.0.12077973 is installed and the `aarch64-linux-android` build completes. That is
still cross-compilation evidence, not device runtime evidence.

### A full-suite runner, so a check cannot rot unnoticed again

The root cause of both findings was process, not code: nothing ran the specialized checks, so nothing
noticed when their inputs changed. `./scripts/check-all.sh` now runs all sixteen of them and reports one
line each:

```text
check-secrets.sh         PASS             0s
check.sh                 PASS             9s
check-protocol.sh        PASS             1s
check-services.sh        PASS             1s
check-schema.sh          PASS             0s
check-supply-chain.sh    PASS             1s
check-c.sh               PASS             3s
check-cpp.sh             PASS             2s
check-dotnet.sh          PASS             3s
check-node.sh            PASS             1s
check-node-range.sh      PASS             1s
check-http-fault.sh      PASS             1s
check-process-resume.sh  PASS             1s
check-android.sh         PASS             0s
check-android-aar.sh     SKIP (env)       0s
check-bindings.sh        PASS (with skip) 12s
check-auth-live.sh       PASS             0s
full sweep: 15 pass, 1 pass with an environment skip inside, 1 skipped for the environment, 0 failed
```

A check whose toolchain is missing prints its own `SC_*` marker and is reported as SKIP; a check that
passes while a sub-step inside it was skipped is reported as `PASS (with skip)`. Neither reads as a plain
pass, so an absent toolchain or an unverified Java consumer cannot be mistaken for evidence. Device
conformance scripts stay out of the list because `AGENTS.md` requires them to run only with exactly one
device attached. `check-auth-live.sh` is new here for the same reason the sweep exists: the live harness
depends on the public Rust API, so a field or signature change can break it the way one broke the fault
client, and an operator should never discover that at the start of a live run. It builds the release binary
and runs the harness's six parsing tests, with no network action and no credential read.

This sweep also supersedes two lines of the round-26 note above: `check-supply-chain` passed here with
`106 packages, 0 findings` because the owner-reviewed duplicate-version allowlist landed in `936bf8b`, and
`check-android` passed because the NDK tool wrappers are now exported as that note's fix describes. Both
of those note lines describe what the suite said before those fixes, not the current state.

### The `depots=0` reconciliation

The open point was not that two probes received different sections. Both read the same AppInfo buffer, and
they disagreed because they dispatched on its shape differently:

```text
SC_WORKSHOP ... depots=0 buffer_bytes=<text AppInfo> has_depots=? depot_section_keys=? numeric_depot_keys=?
                 workshop_depot=Some(431960) ... cause=None
```

`workshop_depot()` chose its reader from the first byte and read the text document, so it returned the value
the App declares. The depot set came from `collect_depot_ids()`, which only walked the binary encoding: on a
text document it fails rather than parsing, and the probe turned that failure into `unwrap_or_default()`, so
the reading showed an App with no depots and `cause=None` - the two facts came from two readers, one of which
had never read the document at all. `01a2f57` moved the probe onto the dispatching `read_product_info`, and
this round pins the whole thing offline:

- `both_readers_agree_on_the_same_consumer_app_info_buffer` reads one live-shaped document through both entry
  points and records what each does. The binary walker's rejection on that document is
  `Err(ProductInfoError::NameTooLong)` - not a clean "unsupported encoding", which is exactly why it read as
  silence. The dispatching reader returns depots `[431961, 431966]` from a section holding three keys, two of
  them numeric, with `workshopdepot` = `431960`; the two depot manifests resolve as `Own(3687007859740550172)`
  and `FromApp(111710)`.
- The synthetic fixture used for that document now carries the value the live read actually produced,
  `depots/workshopdepot = 431960` (the App's own id), rather than the invented `431961` it had before. The two
  are different facts: this App *defines* 431961 and 431966 and *names* 431960 as the depot its Workshop
  content installs into.
- `WorkshopResolutionProbe` no longer reports zeros for a document it could not read. It carries
  `structure_error` and `facts_error`, one per reader, and `a_reading_that_could_not_be_parsed_reports_the_reader_error_instead_of_no_depots`
  holds both the rejected case (`UnexpectedToken`, no depots, no cause) and the accepted one (two identities,
  no error). The live line prints both fields, so the next reading says whether an App named no workshop
  depot or a reader failed.

`sc-content` is at 104 tests and `./scripts/check.sh` passes. The live re-run of the `manifest` mode is the
remaining confirmation of this reading, not a prerequisite for the explanation.

### The live re-run: depot 431961 read end to end, then the CM connection closed

One real run produced this:

```text
SC_MANIFEST depot_id=431961 manifest_id=3687007859740550172 received_bytes=919493
  sha256=54c125cf45952613063be84d3c6c552908ea9337b45d5326365003eb2444b0a6 files=6301 chunks=5153
  crc_matched=64 crc_mismatched=0 chunk_checksum_verified=true stream_bytes_read=310
  content_events=2 signature_bytes=128 parse_error=None filenames_encrypted=false
  attempts=[cdn-0-https-ownua:transport | cdn-0-https-refua:transport | cdn-0-http-ownua:transport |
            cdn-0-http-refua:transport | cdn-1-https-ownua:ok]
SC_MANIFEST depot_id=431966 manifest_id=0 received_bytes=0 ... cause=Some(RemoteClosed)
SC_WORKSHOP app_id=431960 published_file_id=1513497429 depots=0 buffer_bytes=0 has_depots=false
  depot_section_keys=0 numeric_depot_keys=0 structure_error=None facts_error=None
  workshop_depot=None published_file_is_depot=false sources=[] cause=Some(TransportOther)
SC_SESSION_METRICS ... last_failure_stage=Some("transport_receive") ... envelopes=38
```

The first depot is a complete reading, and `content_events=2` shows the data-plane events on real content.
The second depot and the Workshop resolution did **not** produce a reading: the session's own counters say
the failure stage was `transport_receive`, the first depot failed on every CDN form of node `cdn-0` and only
`cdn-1` accepted it, and the connection was closed by the peer during that phase. `buffer_bytes=0` with
`structure_error=None` is exactly right for that: no AppInfo document ever arrived, so no reader ran and this
run neither confirms nor refutes the `numeric_depot_keys=2` expectation.

The cause is visible in the harness configuration rather than inferred: `heartbeat_policy: None` and no
maintenance loop, while `probe_manifest` holds the session client lock across the whole CDN phase, so nothing
can send a heartbeat or reconnect while the chunks are fetched. A CM connection that sits idle through
several megabytes of CDN work is closed by the peer, and the next CM read reports `RemoteClosed`. That is a
product-relevant gap, not a harness quirk: `AccountSessionProvider::maintain(AutoReconnectPolicy::Enabled)`
exists and would reconnect, but a host has to run it, and the probe path gives it no opportunity. Fixing it
means either narrowing the probe's lock scope or letting a probe reconnect once and retry its own request;
both are recorded here as the next product slice rather than smuggled into this reading.

For the reading itself the harness gained a single-purpose mode, `workshop-resolution --account <name>`, which
logs in and reads the AppInfo for App 431960 and item 1513497429 as the first and only CM operation. It shares
the one receipt printer with the manifest mode, so both print the same `SC_WORKSHOP` line, and it needs no
data-plane phase to survive.

### The live reading that closes the `depots=0` point

The fresh-session mode answered it in one CM read:

```text
SC_WORKSHOP app_id=431960 published_file_id=1513497429 depots=2 buffer_bytes=12821 has_depots=true
  depot_section_keys=7 numeric_depot_keys=2 structure_error=None facts_error=None
  workshop_depot=Some(431960) published_file_is_depot=false
  sources=[431961:own | 431966:own] cause=None emsgs=30 envelopes=8
SC_SESSION_METRICS ... last_failure_stage=None ... envelopes=8
```

Every part of the explanation is now measured rather than argued:

- `depots=2 numeric_depot_keys=2 structure_error=None` - the shape-dispatching reader reads the identities the
  binary-only walker could not, on the same App, and the reader reports no failure. The AppInfo is a text
  document of 12821 bytes whose `depots` section holds seven keys, two of them identity-carrying.
- `workshop_depot=Some(431960)` - the App really does name its own id in `depots/workshopdepot`; that value was
  never a fallback, which is why the two facts could differ while both were correct.
- `published_file_is_depot=false` - item 1513497429 is still not itself a depot, so the published-file to depot
  step needs the App's own depots, which is why `depots=0` blocked the resolution at all.
- `sources=[431961:own | 431966:own]` - both depots declare their own manifest for the branch. The previous run
  for 431966 had ended in a transport failure, so this is also a resolution reading for that depot.
- `last_failure_stage=None` with 8 envelopes - the session stayed healthy for a single CM operation, which is
  consistent with the earlier failure being the idle connection and not the App, the account or the reader.

One synthetic fixture had to be corrected against this reading, which is exactly why readings outrank fixtures:
`live_shaped_consumer_app_info` had pasted a `sharedinstall`/`depotfromapp` block into 431966 and asserted the
`FromApp(111710)` fallback. The live document resolves 431966 as `own`, so the fixture now uses only values a
reading produced - App 431960, keys 431961 and 431966, `workshopdepot` 431960, and a public manifest on each
depot - and deliberately does not invent the five further named keys the probe counts but no reading has named.
The `depotfromapp` fallback keeps its own synthetic test, where it belongs.

### Two tracks in one round: the Workshop schema decision and the idle-session fix

**Track A - the published-file schema is locked, generated and dispatched.** The owner delegated the
decision, and option A was applied: `steam/steammessages_publishedfile.steamclient.proto`
(`2f7349b6...`) plus its one new import `steam/enums_productinfo.proto` (`cd2067a2...`), both already
present in the same pinned upstream commit and both verified against the lock. The generated descriptor
table now holds the published-file messages and `node tools/schema/generate.js check` regenerates it from
the locked inputs byte for byte, so the check no longer only compares a committed hash - it re-derives the
file. `sc-proto` gained bounded codecs for `GetDetails` whose field numbers are the generated constants
rather than literals, and a loopback test shows the client sending `PublishedFile.GetDetails#1` with EMsg
151, the request body decoding to `published_file_ids=[1513497429]` and `appid=431960`, and the synthetic
response decoding to the consumed item fields with an unknown field number skipped rather than rejected.
Options B (live comments) is deliberately not approved and `legalStatus` stays blocked.

Readings:

```text
node tools/schema/fetch.js check-lock   -> schema lock valid; 14 schema paths approved
node tools/schema/generate.js check     -> schema generator and committed output verified by regeneration
sc-proto tests                          -> 33 passed (4 of them over the published-file codec)
sc-protocol                             -> loopback PublishedFile.GetDetails#1 test passed
```

**Track B - the session client lock is released before the data plane.** The earlier live run lost its CM
connection while the probe fetched several megabytes of chunks, and the reason was structural:
`probe_manifest` held `self.client.lock().await` from its first CM call to its last counter read, so a
host-scheduled heartbeat had nowhere to run, and heartbeats are only ever sent when a host drives the
client (`poll_heartbeat`/`maintain`; there is no background task). The guard is now dropped once every
candidate holds its token and before the manifest fetch, chunk download and range read, and taken again only
to read counters. The harness now asks for a heartbeat policy (10s interval, 30s timeout) and runs a
maintenance loop for the duration of a probe with `AutoReconnectPolicy::Enabled`, reporting what it did:

```text
SC_SESSION_MAINTENANCE steps=<n> heartbeats=<n> reconnects=<n>
```

That line is the measurement for the next live run: a manifest run that reads both depots with
`last_failure_stage=None` and a non-zero `heartbeats` count shows the session stayed alive across the data
plane rather than being closed by the peer. Probe-level reconnect-and-retry on a transport failure remains
the next slice, since the maintenance loop now reconnects proactively but a request already in flight still
fails.

### The lock-scope fix worked; the connection still closed, and now we know why

Depot 431961 read end to end again, and the new maintenance line shows the fix doing its job:

```text
SC_MANIFEST depot_id=431961 ... crc_matched=64 crc_mismatched=0 chunk_checksum_verified=true
  content_events=2 ... attempts=[cdn-0 https/refua/http all transport | cdn-1 https both transport |
            cdn-1-http-ownua:ok] servers=[3 nodes, https_support=unavailable on all three]
SC_MANIFEST depot_id=431966 ... cause=Some(RemoteClosed)
SC_WORKSHOP ... depots=0 buffer_bytes=0 cause=Some(TransportOther)
SC_SESSION_MAINTENANCE steps=4 heartbeats=1 reconnects=0
```

`heartbeats=1` is the evidence that the session client lock is genuinely free during the data plane: before
the change no host step could reach the client at all, so no heartbeat could be sent. Two further readings
from the same run: the node that answered was reached over **plain HTTP** after both HTTPS forms failed,
while all three records said `https_support=unavailable`, which is why the probe tries both forms; and
depot 431966 was again lost to a transport failure, so idleness alone was not the whole story.

The rest of the story is in the heartbeat implementation rather than inferred: `send_heartbeat` only writes
(and `poll_heartbeat` only writes and returns), so a maintenance step during a synchronous data plane that
lasts tens of seconds sends a packet but **never reads the socket**. The peer closes a connection whose
client does not drain it, which is what the next read discovers as `RemoteClosed`. Sending more heartbeats
cannot fix a client that never reads.

So the harness now recovers the way the engine's contract says a host should:

```text
SC_PROBE_RECOVERY probe=manifest|workshop reconnected=true replayable=<n> abandoned=<n>
```

A probe whose cause is a transport failure (`RemoteClosed`, `ReadTimeout`, `TransportIo`, `TransportOther`)
is reconnected once and re-issued; an authorization, entitlement or parse answer is never retried, because
re-issuing it would only repeat the answer. `reconnect` never re-sends an operation, so the re-issue is
deliberately the host's own decision. The product-side follow-up - a maintenance step that also drains the
socket, so a long data plane does not need a recovery at all - is the next slice, and it needs a bounded
read path plus tests rather than a line change.

### Both depots and the Workshop resolution, in one live session

The run that follows the recovery change is the first complete one since the W2 closing session:

```text
SC_MANIFEST depot_id=431961 manifest_id=3687007859740550172 received_bytes=919493
  sha256=54c125cf... files=6301 chunks=5153 crc_matched=64 crc_mismatched=0
  chunk_checksum_verified=true stream_bytes_read=310 content_events=2 signature_bytes=128
  attempts=[cdn-0-https-ownua:ok]
SC_MANIFEST depot_id=431966 manifest_id=5369633619945201395 received_bytes=9643
  sha256=e1297b2c... files=76 chunks=74 chunks_downloaded=64 chunk_bytes=7294991
  crc_matched=64 crc_mismatched=0 chunk_checksum_verified=true stream_bytes_read=262144
  content_events=2 signature_bytes=128 cause=None
  attempts=[cdn-0 https both transport | cdn-0-http-ownua:unauthorized/403 | cdn-1 https both
            transport | cdn-1-http-ownua:ok]
SC_PROBE_RECOVERY probe=workshop reconnected=true replayable=0 abandoned=0
SC_WORKSHOP depots=2 buffer_bytes=12821 numeric_depot_keys=2 structure_error=None
  facts_error=None workshop_depot=Some(431960) sources=[431961:own | 431966:own] cause=None
SC_SESSION_MAINTENANCE steps=5 heartbeats=0 reconnects=0
```

Three things this establishes. Depot 431966's reading reproduces the closing session's numbers exactly
(`9643` bytes, SHA-256 `e1297b2c...`, 76 files, 74 chunks), so the pipeline is stable across sessions and not
a lucky run. The Workshop resolution was delivered by the recovery path - the probe that runs last found a
dead connection, `reconnected=true`, and the re-issue returned `depots=2` with `structure_error=None`,
which is the reading the `depots=0` investigation set out to obtain. And a `403` on one candidate
(`cdn-0-http-ownua:unauthorized/403`) was followed by failover to `cdn-1` rather than a failed run, which is
the CDN failover design doing its job on live content.

`heartbeats=0` in this run is itself informative: our own CM traffic kept refreshing `last_sent`, so
maintenance found nothing due at each tick. Together with the previous run's `heartbeats=1` and a connection
that still died, the evidence says a heartbeat is not what keeps this connection alive - a maintenance step
that also reads the socket is the product-side fix still owed, and the host-level recovery is what delivered
this reading in the meantime.

### The first typed call to the published-file service

Following the schema decision, the details operation now exists end to end up to the live edge:

```text
tools/schema/schema-lock.json        steam/steammessages_publishedfile.steamclient.proto + enums_productinfo.proto
tools/schema/generator-lock.json     PublishedFileDetails, GetDetails request/response, query/subscribe/vote messages
crates/sc-proto/src/published_file.rs bounded codecs; field numbers are the generated constants
crates/sc-protocol                   published_file_get_details -> "PublishedFile.GetDetails#1" on EMsg 151
crates/sc-content                    probe_published_file_details -> PublishedFileDetailsProbe
test-sources/harness/auth-live       workshop-details --account <name>
```

The receipt is redacted by construction: it carries the item identity, how many items came back, the service
result, and presence flags for the title, file name and preview URL, plus the counts and timestamps. The
title, the file name and the URL never enter it, so the line is safe to log and paste. An offline test holds
the guard that keeps an unauthenticated session from attempting the call at all, and the client-level loopback
test holds the method name, the encoded request and the decoded response.

The live reading this needs is one line:

```text
SC_WORKSHOP_DETAILS app_id=431960 published_file_id=1513497429 items=1 result=1 title_present=? ...
                    file_size=? consumer_app_id=431960 ... cause=None
```

`workshop-details` runs as the first and only CM operation on a fresh session, so a failure there says
something about this call rather than about a connection that sat idle through a data plane. Search,
subscription, vote and comments remain, and live comments stay gated on option B.

### Search, and enum members that are generated rather than copied

The published-file surface now covers the two read operations Phase 9's exit gate names:

```text
sc-proto     PublishedFileQueryFilesRequest/Response, PublishedFileCanSubscribeRequest/Response
             QUERY_TYPE_RANKED_BY_TEXT_SEARCH = generated EPublishedFileQueryType member
sc-protocol  published_file_query_files -> "PublishedFile.QueryFiles#1"
             published_file_can_subscribe -> "PublishedFile.CanSubscribe#1"
sc-content   probe_published_file_search -> PublishedFileSearchProbe
harness      workshop-search --account <name>
```

`QueryFiles` needs a ranking, and a ranking is protocol input like a field number is. The generator now
emits enum members as well as message descriptors, from the already-approved `steam/enums.proto`, so
`RankedByTextSearch = 12` arrives as `epublished_file_query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYTEXTSEARCH`
and is re-exported as one constant for callers. A unit may select `enums`, `messages` or both; a unit that
selects neither is refused.

The search receipt is bounded and redacted in the same way the details receipt is: the text that was searched
for never appears, only whether one was present; the page and page size are validated before any request is
sent (a zero page or an unbounded page is refused); and the receipt reports the total, the page size, the
first identity, and whether any item on the page carries a preview or is banned. Offline: 36 `sc-proto` tests
(three over the new codecs), two loopback dispatch tests in `sc-protocol`, and 106 `sc-content` tests
including the bounds and guard tests.

Live evidence still owed: `workshop-details` (one item through `PublishedFile.GetDetails#1`) and
`workshop-search` (a bounded text search through `PublishedFile.QueryFiles#1`). Both are single-purpose modes
that run as the first and only CM operation on a fresh session.

### The published-file item model becomes the Workshop seam's model

`sc-content::published_file_model` maps one published-file item to `WorkshopSummary` and `WorkshopDetail`,
so the seam's per-field availability states are produced from a real response rather than from a synthetic
provider alone. Two decisions are the whole point of the module:

```text
present field        -> Field::Value { value, source: UnifiedMessages }
absent field         -> Field::Unknown { source }        (never a default, never a zero)
unusable tag entry   -> the whole tag list is Unknown    (a list with a hole is not the item's tag list)
file_type/visibility -> Unknown                          (the enum naming those numbers is outside the closure)
favorited/subscribed -> Unknown                          (the service reports counts, not this account's state)
```

The codec gained the fields that mapping needs - `creator`, `file_description`, `time_updated`, `file_type`
and `tags` - each with its number taken from the generated descriptor constants. Four synthetic-fixture tests
hold the mapping: a present item maps every field and reports `UnifiedMessages` as the source with one
`FieldUnavailable` degradation; an empty item maps to Unknown rather than to zeroes; a tag list with one
unusable entry is unavailable rather than partial; and a detail maps its description, creation time and size
while leaving visibility and the interaction flags unknown. `sc-content` is at 110 tests and `check.sh`
passes.

The provider that consumes these mappings - a `WorkshopProvider` over the real session, with `details` and
`search` implemented and the rest reporting `Unsupported` - is the next slice, and it is what turns the typed
calls into the single high-level interface Phase 9's exit gate names.

### The session grows a typed published-file seam

The Workshop provider needs typed reads, not receipts, and it should not have to hold the concrete session
type. Both are now true:

```text
AccountSessionProvider::read_published_file_details(app_id, ids) -> Vec<ProtoPublishedFileDetails>
AccountSessionProvider::search_published_files(request)        -> ProtoPublishedFileQueryFilesResponse
AccountSessionProvider::read_published_file_can_subscribe(id)  -> bool

pub trait PublishedFileSource { published_file_details | published_file_search | published_file_can_subscribe }
impl PublishedFileSource for AccountSessionProvider<C, P>
```

Every read refuses before touching the wire when the session is not authenticated, when an identity list is
empty or longer than sixteen entries, or when a page is outside the accepted bounds, and each maps one client
failure into the same typed probe error. The two receipt-returning probes now wrap these reads instead of
repeating the request construction, so there is one call path for the details read and one for the search -
which is also why the details read now asks for tags, since the seam's model maps them.

`sc-content` is at 111 tests, including a guard test that drives all five refusals through the typed API.
`check.sh` passes. The provider that consumes this seam - `WorkshopProvider` over `Arc<dyn
PublishedFileSource>`, with `details` and `search` implemented and the rest reporting `Unsupported` - is the
next slice.

### A Workshop provider over the real session

Phase 9's exit gate asks for one high-level interface. `sc-content::SessionWorkshopProvider` is the first
implementation of that interface backed by the real session rather than by a synthetic fixture:

```text
SessionWorkshopProvider::new(Arc<dyn PublishedFileSource>)
  WorkshopProvider::details(item_id) -> GetDetails + detail_from_published_file
  WorkshopProvider::search(query)    -> QueryFiles + summary_from_published_file, page and next window
  author_items | personal_items | comments | set_subscribed | set_favorited -> Unsupported
  capabilities()                     -> Details and Search available, the rest not advertised
```

Three refusals are deliberate. A query with no App filter is `InvalidInput`; a content-type or visibility
filter is `Unsupported`, because expressing either needs the enum that names those numbers and that enum is
outside the approved closure; and a sort with no ranking member this build can justify - `MostFavorited` - is
`Unsupported` rather than approximated by a different ordering. The ranking members themselves are the
generated `EPublishedFileQueryType` constants, and the seam's `TagMatch` is carried into `match_all_tags` so
"any tag" is not read as "all tags". A failure maps by cause: transport becomes `TemporarilyUnavailable` with
an automatic retry, a refusal before the wire becomes `InvalidInput` with no retry, and a token or service
refusal becomes `AccessDenied`. The service's own per-item result is carried, not interpreted: only `1` is
success.

The tests drive the provider through the seam's own `WorkshopClient`, which applies the field-source,
degradation-uniqueness and page-window contracts, so the mapping is checked against the seam rather than only
against this file's expectations. `sc-content` is at 118 tests; `check.sh` and the full sweep pass. What
remains for Phase 9: author and personal content (`GetUserFiles`), subscribe and vote (which mutate account
state and will be implemented without running them against a real account), comments (option B is not
approved), and the live readings for details and search.

### Author and personal content: typed, and honestly not yet advertised

`PublishedFile.GetUserFiles#1` is now reachable end to end, with one deliberate omission:

```text
sc-proto     PublishedFileGetUserFilesRequest/Response (steamid, appid, page, numperpage)
             `type` and `sortmethod` are NOT written: their accepted values are strings the locked schema
             does not name, so the service's own documented defaults (`myfiles`, `lastupdated`) apply
sc-protocol  published_file_get_user_files -> "PublishedFile.GetUserFiles#1"
sc-content   read_published_file_user_files(steam_id, app_id, page, num_per_page)
harness      workshop-user-files --account <name> --steam-id <id>
```

The codec test asserts both the round trip and that neither string field appears in the encoded bytes, so a
later change that starts guessing those values has to fail a test first. The guard test covers the new read
alongside the others: an unauthenticated session, a zero identity, a zero App and an out-of-bounds page are
all refused before the wire.

`SessionWorkshopProvider` still reports `AuthorItems` and `PersonalItems` as unsupported, and that is
deliberate: the call sends no file-selection string, so what the service returns for another account - or for
this account's own files - is a live question. Advertising the capability before a reading shows what it
returns would be claiming behavior nothing observed. The harness mode answers that question, and the provider
gains the two operations once it does.

### Subscription is implemented; a favourite is deliberately not

`PublishedFile.Subscribe#1` and `PublishedFile.Unsubscribe#1` are now reachable and mapped onto the seam's
`set_subscribed`:

```text
sc-proto     PublishedFileSubscribeRequest: the two methods share this body, so nothing in it names a direction
sc-protocol  published_file_set_subscribed(id, subscribed) -> the method name carries the direction
sc-content   set_published_file_subscribed -> PublishedFileSource -> SessionWorkshopProvider::set_subscribed
harness      (no live mode: this is the one operation that changes account state)
```

The provider confirms exactly the state the caller asked for, from the same source as every read, and the seam
client checks that the confirmed state matches the request. The capability report now advertises `Subscribe`
as available under `SignedIn`, and the tests drive a subscription through the seam's own client.

`Favorite` stays unadvertised and `set_favorited` still reports `Unsupported`. The service has a `Vote` method
and the item model has a `favorited` field, but neither is a favourite RPC: a `Vote` sets a vote and
`favorited` is a count of accounts, so mapping either onto "favourite this item" would be guessing what the
operation means. Closing that needs a schema path that names the mechanism, which is a decision for the owner,
not a gap to paper over.

`sc-content` is at 119 tests; `check.sh` passes.

### The maintenance step now drains the socket, and an idle read no longer kills the session

Three guards closed a connection whenever an operation was dropped while still armed: `SendGuard` in the TCP
and TLS channels, `LinkOperationGuard` in the link, and `ClientOperationGuard` in the client. A read that
merely timed out therefore took the stream with it, which is why a session died while a data plane worked and
nothing else drove the socket - and why sending heartbeats could not save it.

Each layer now treats a read timeout as what it is, an idle link:

```text
AsyncTcpChannel::receive      keeps the stream on ReadTimeout (nothing was written, nothing was lost)
AsyncTlsChannel::receive      the same
AsyncTcpLink::receive_payloads keeps the connection and the framing decoder on ReadTimeout
AsyncCmClient::receive_typed   keeps the connection on ReadTimeout
```

The framing state lives on the link, so a later read resumes exactly where the timed-out one stopped; the new
test proves it by keeping a server quiet past the read deadline and then sending an envelope:

```text
a_read_timeout_leaves_the_link_connected_and_the_next_read_resumes
  first read  -> Err(Channel(ReadTimeout)), link.is_connected() == true
  next reads  -> Ok([b"late"])             (the envelope that arrived afterwards)
```

With that, maintenance has a read half. `SessionPump` reports `Idle` or `Read { messages }`;
`AccountSessionProvider::pump` implements it, `SessionProvider::pump` defaults to `Idle` so a provider with no
data plane needs no change, and `ContentEngine::pump` exposes it to a host. The harness maintenance loop now
calls `maintain` and then `pump` on each tick and reports both:

```text
SC_SESSION_MAINTENANCE steps=<n> heartbeats=<n> reconnects=<n> pump_reads=<n> messages_drained=<n>
```

The live expectation is now precise: a `manifest` run should read both depots with `cause=None` **without** an
`SC_PROBE_RECOVERY` line, and `pump_reads` should be non-zero because the loop drained the socket while the
chunks were fetched. The recovery helper stays as the field safety net for a peer that closes anyway.

### Fixtures that pin the awkward cases, and two silent wrongs they found

Writing the synthetic cases for the search path found two places where the provider would have been quietly
wrong rather than refusing:

```text
a window starting inside a page   -> was rounded down to the page start, returning different entries than
                                     the caller asked for; now InvalidInput
an entry the service refused      -> was mapped like any other item, presenting a refusal as content; now
                                     dropped, the page reports FieldUnavailable, and the next window still
                                     starts after the service's own count so nothing is skipped
```

The new cases all run against the synthetic source, and the tag one reads the request log rather than the
response, because the point is what the provider sent:

```text
a_search_carries_the_tag_match_mode_and_the_tags_through_to_the_request
  requests[0].required_tags == ["Synthetic"], match_all_tags == true   (TagMatch::All)
  requests[1].match_all_tags == false                                  (TagMatch::Any)
  page == 1, num_per_page == 4                                         (service counts from one)
a_page_window_that_starts_inside_a_page_is_refused                     -> InvalidInput
an_entry_the_service_refused_is_dropped_and_pagination_still_advances   -> 2 items, next offset 3, degraded
a_page_with_no_items_offers_no_next_window                              -> no next, total 0, not degraded
```

One more fixture pins the trait's default so a host that drains every session needs no special case:

```text
AnonymousSessionProvider::pump()  -> Ok(SessionPump::Idle)   (the trait's own default)
engine.session().pump()           -> Err                     (the engine gates maintenance by capability)
```

`sc-content` is at 123 tests; `check.sh` passes.

### The engine builds the Workshop facade over the session

Phase 9's exit gate asks for one high-level interface, and the facade existed but only when a host assembled a
Workshop provider itself. Now the composition root does it:

```text
ContentEngineOptions::default()
    .with_session_provider(session)
    .with_session_workshop_provider()   -> engine.workshop() reports capabilities and serves reads
```

Three pieces make that work. The published-file reads are part of the session contract, with defaults that
report them as unsupported, so a session that predates them keeps compiling and a facade built over it reports
the operation as missing rather than inventing an answer. `SessionPublishedFileSource` adapts any injected
session to what the facade needs, mapping a session-level failure back into the seam's typed error. And the
engine builds the provider in its constructor, after the session provider is known, so the two builder calls
do not have to be written in a particular order; a separately supplied Workshop provider still wins.

The test drives the whole path with the anonymous session provider: without the option the facade reports
unsupported, with it the facade advertises exactly Details, Search and Subscribe, a read reaches the session
and reports its refusal as a Workshop error rather than as an item, and an explicitly supplied provider still
takes precedence. `sc-content` is at 124 tests; `check.sh` passes.

### One command for the whole read-only Workshop smoke

The four separate live modes existed for diagnosis; an operator should not enter a password four times. The
harness gains `workshop-smoke --account <name> --steam-id <id>`, which logs in once and produces every
read-only Workshop reading in order:

```text
SC_WORKSHOP              the App's resolution reading (depot set, workshopdepot, sources)
SC_WORKSHOP_DETAILS      one item through PublishedFile.GetDetails#1
SC_WORKSHOP_SEARCH       a bounded text search through PublishedFile.QueryFiles#1
SC_WORKSHOP_USER_FILES   the account's own files through PublishedFile.GetUserFiles#1
SC_WORKSHOP_FACADE       the same details read through engine.workshop(), the composed path a host calls
```

The facade line is the composition proof: it goes through `ContentEngine` +
`with_session_workshop_provider()` + `engine.workshop().details(...)`, so the reading covers the path WallHub
would use rather than only the provider probe, and reports per-field presence plus the source and degradation
count instead of any title or URL text. Each step reuses the recovery helper, so a connection that dies
between steps is reconnected and the step re-issued once rather than reported as a content failure.

### The account identity comes from Steam, not from the operator

A host should not have to look up its own SteamID64, and it does not have to: the CM stamps the authenticated
account's identity on the logon response, and the client already carried it (`AnonymousLogonResult.steam_id`,
the header value) without anything exposing it. The session now reports what Steam said:

```text
AccountIdentity { steam_id, vanity_url }
AccountSessionProvider::account_identity() -> Option<AccountIdentity>
harness: account-identity --account <name>   -> SC_ACCOUNT_IDENTITY steam_id=Some(...) vanity_url=Some(...)
```

The header SteamID is preferred over `client_supplied_steamid`, because the header is what the CM stamped on
the response while the other field is only what this client sent; a zero is not an identity, and an empty
profile name is not one either. The `vanity_url` field (14) is now decoded too, so a host can show or link the
profile without another lookup, and `AnonymousLogonResult` carries it.

`workshop-smoke` and `workshop-user-files` therefore take `--steam-id` as **optional**: without it they use
the identity the logon reported, and if Steam reported none they print
`SC_WORKSHOP_USER_FILES_SKIPPED reason=identity_unknown` rather than asking the operator to guess. `sc-content`
is at 125 tests; `check.sh` passes.

### The smoke run is bounded and reports each step

The first live smoke run reported the account identity and the resolution reading, then appeared to stop. It
was waiting: the details call is the first thing in this project that speaks `PublishedFile.GetDetails#1`, and
a service call that gets no answer waits for the channel's read deadline before failing. Silence is a bad way
to report that, so every step of `workshop-smoke` now runs under a deadline and prints its own start:

```text
SC_WORKSHOP_STEP step=<resolution|details|search|user_files|facade> status=start
SC_WORKSHOP_STEP step=<name> status=timeout        (when the step exceeded 45 seconds)
```

The block itself is unchanged otherwise: each step still reconnects once and re-issues on a transport cause,
and the identity line the run reports first comes from the CM header:

```text
SC_ACCOUNT_IDENTITY steam_id=Some(76561199190110282) vanity_url=None
```

So the account's SteamID64 is learned from the logon response rather than from the operator, and a step that
never answers is now visible in the log instead of looking like a hang.

### A transient CM failure no longer ends the smoke run

The run after the bounded-step change failed before it began:

```text
SC_AUTH_LIVE_STATE state=Connecting
SC_AUTH_LIVE_STATE state=Disconnected
SC_AUTH_LIVE_FAILED category=protocol adapter failed
```

That is `SessionError::AdapterFailure`: a CM node that did not answer, not a refused credential - the same
account had signed in minutes earlier. Two harness weaknesses made it fatal: the discovery policy tried
exactly one candidate, and a failed logon ended the run. Both are fixed:

```text
DiscoveryConnectPolicy { max_attempts: 3 }         a bad node is routine in a directory of many
SC_AUTH_LIVE_FAILED attempt=<n> category=...       each transport failure is reported
SC_AUTH_LIVE_RETRY attempt=<n>                     then retried, up to three attempts
```

Only transport failures are retried. A refused password or Guard code is not, because repeating it would give
the same answer and risk the account's logon rate limit.

### The published-file service answers, and the drain was starving the probe

The bounded run produced the project's first live published-file readings:

```text
SC_ACCOUNT_IDENTITY steam_id=Some(76561199190110282) vanity_url=None
SC_WORKSHOP ... depots=2 numeric_depot_keys=2 structure_error=None sources=[431961:own | 431966:own] cause=None
SC_WORKSHOP_STEP step=details status=timeout
SC_WORKSHOP_STEP step=search  status=timeout
SC_WORKSHOP_USER_FILES steam_id=76561199190110282 app_id=431960 page=1 num_per_page=8
                       total=0 start_index=1 items=0 first_item_id=None first_result=0
SC_WORKSHOP_FACADE item_id=1513497429 title_present=true app_id_present=true content_type_present=false
                   tags_present=false subscriptions_present=true favorites_present=true
                   file_size_present=true visibility_present=false source=UnifiedMessages degraded=1
SC_SESSION_MAINTENANCE steps=7 heartbeats=2 reconnects=0 pump_reads=6 messages_drained=17
```

Three things are settled by it. `PublishedFile.GetUserFiles#1` answered over EMsg 151 with a decodable body
(`start_index=1` came off the wire), so the method family, the job-name correlation and the codecs are right.
The composed path works: `engine.workshop().details(...)` returned a real item with the title, App, counts and
size present, the file-type and visibility meanings unavailable by decision, and one degradation - which is the
live evidence details was missing. And identity detection works: the SteamID64 came from the logon response.

The two timeouts are explained by the measurement itself. `SC_SESSION_MAINTENANCE` reports `pump_reads=6`, and
a drain holds the session client for up to the read deadline while it waits for data; a probe step waiting for
that lock and then for its own response can exceed the 45-second step deadline although the service answered.
The facade step, taken right after a step that had already drained, completed immediately - the same
`GetDetails` call that had timed out earlier. So the harness now drains only while a data plane is in flight:

```text
data_plane_active=false during probe steps    the loop sends heartbeats but does not drain
data_plane_active=true  around the depot loop a long synchronous fetch is exactly what needs the drain
```

One reading is a limitation rather than a bug: `GetUserFiles` with the service's documented default
file-selection returned `total=0`, so author/personal content cannot be built on that default. Naming those
strings (`type`, `sortmethod`) needs a reviewed schema path, the same kind of decision as option B, and until
then `AuthorItems` and `PersonalItems` stay unadvertised.

### The drain was not the cause, and the next reading has to separate two shapes

The bounded run after the drain gate still timed out on details and search while `pump_reads=0`, so the drain
was not starving those steps; and the facade step, which calls the very same `GetDetails`, succeeded. The two
requests differ in exactly one field: the probe sends `app_id = Some(431960)` while the composed facade sends
`app_id = None`. The manifest run in the same session also showed a second problem: depot 431961 read
completely and then depot 431966 was refused with `stage=PicsProductInfo cause=Protocol`, which is the guard
reporting a session that is no longer authenticated - `pump` had turned a failed read into a state change.

Both are addressed, and the next run is built to answer the open question rather than to guess at it:

```text
pump() no longer changes session state      a passive read reports; an operation decides
AccountSessionProvider::counters()          so a step can report how many messages arrived while it waited
SC_WORKSHOP_DETAILS_VARIANT shape=with_app_id|without_app_id
                                            the same call both ways, with the counter delta for each
SC_WORKSHOP_SEARCH_VARIANT shape=without_app_id
                                            the search question without the App filter
manifest loop                                a refused probe is reconnected and re-issued once, not fatal
```

If `without_app_id` succeeds where `with_app_id` times out, the field is the difference and the probe stops
sending it; if both time out, the service is answering nothing and the counter delta says whether it answered
something we failed to correlate.

### The published-file service works; its first answer for an account is slow

The diagnostic run settled the question the previous two runs could not. Both request shapes succeeded, so the
App filter was never the problem:

```text
SC_WORKSHOP_DETAILS_VARIANT shape=with_app_id    outcome=ok items=1 first_result=1 emsgs_delta=4
SC_WORKSHOP_DETAILS_VARIANT shape=without_app_id outcome=ok items=1 first_result=1 emsgs_delta=4
SC_WORKSHOP_SEARCH_VARIANT  shape=without_app_id outcome=ok total=241556 items=8 emsgs_delta=4
```

and the two steps that had timed out did so on their **first** call, which spent the channel's thirty-second
read deadline before failing, after which a reconnect and a re-issue also ran out of the step's budget. The
calls that succeeded afterwards answered in well under a second. That is the shape of a service whose first
answer for an account is slow - a warm-up - not of a request the service refuses.

So the harness stops treating half a minute of silence as a failure and measures the latency instead:

```text
read timeout 30s -> 90s        a published-file call may legitimately take tens of seconds on first use
step deadline 45s -> 180s      above the read deadline, so a slow answer is waited for rather than cut
SC_WORKSHOP_DETAILS_LATENCY elapsed_ms=<n> emsgs_delta=<n>   the first call reports its own latency
```

The next run says whether that reading is right: a first-call latency in the tens of seconds with
`cause=None` and `items=1` confirms it, while a latency near the deadline says the service is answering
something this client is not correlating, which is the next thing to look at.

The same session's manifest run also improved: depot 431961 read completely, the probe for depot 431966 was
reconnected and re-issued once (`SC_PROBE_RECOVERY probe=manifest`), and both depots plus the Workshop
resolution then read with `cause=None` and `pump_reads=3 messages_drained=11`.

### A service request had no overall deadline, which is why two steps never returned

The run with a ninety-second read deadline and a three-minute step deadline still ended the details step on its
step deadline, and `SC_WORKSHOP_DETAILS_LATENCY` never printed: the call had not returned at all. That is the
real defect, and it is in the client rather than in the request:

```text
service_method_standard waits for its answer by looping over receive_typed()
the transport read deadline bounds ONE read, not the request
a CM that keeps sending unrelated traffic never trips it, so the loop can spin indefinitely
```

The same session's successful calls reported `emsgs_delta=5` and `emsgs_delta=17`, which is exactly that
unrelated traffic. So the client now bounds the request, not just the read:

```text
CmClientConfig::service_method_timeout (60s)   a service request that waits past this fails
AsyncCmClientError::ServiceMethodTimeout       reports waited_ms, message count and a bounded EMsg sample
AccountSessionProvider::last_service_wait()    the same record, for a receipt or a harness line
SC_SERVICE_WAIT waited_ms=... messages=... emsgs=[...]
```

`waited_ms`, the message count and the EMsg sample are what separate the two remaining possibilities: a peer
that answered something this client did not correlate (a non-empty sample) from a peer that answered nothing
(an empty one). The next live run says which, and the smoke run prints it beside each published-file step.

### The request deadline was in the wrong function, and the diagnosis was locked out by the call it observed

Two mistakes of mine explain why the last two runs looked the same. The deadline I added in `6c2f686` went
into the **legacy** `service_method` (EMsg 5594/5595), while published-file calls go through
`service_method_standard` - so the timeout never applied to the request that was hanging. And the diagnostic
read took the session client's async lock, which is exactly the lock a stuck request holds, so the record
could not be printed while it was needed.

Both are fixed properly rather than worked around:

```text
service_method_standard      now has the per-request deadline and the message sample
ServiceWaitProgress          on the client, behind a plain mutex, published before the send, after the send,
                             after every message and on the deadline
service_wait_progress()      a handle a caller can read without the client lock
SC_WORKSHOP_STEP ... status=waiting elapsed_ms=<n> method=... sent=<bool> waited_ms=<n> messages=<n>
                             emsgs=[...] timed_out=<bool>
```

The waiting line is the observation that was missing: `sent=false` means the request never left the process
and something else holds the client; `sent=true messages=0` means it was sent and the peer answered nothing;
`sent=true messages>0` with a sample means the peer answered something this client did not correlate. The next
live run reports one of those three every ten seconds instead of leaving a silent gap.

### The published-file probes deadlocked on their own lock

The holder record answered it in the first ten seconds:

```text
stage=Some("operation_lock") holder=probe_published_file_details held_ms=179999
```

The probe was waiting for a lock it already held. When the probes were refactored to wrap the typed reads, each
kept its own `operation` guard while the typed read it called acquired the same non-reentrant mutex: the
details and search probes deadlocked, and only the paths that called a typed read directly - the variant steps,
the own-files step, the composed engine facade - ever worked. That is why every reading in this session showed
the same shape: a probe step that never returned, and a direct call right after it that succeeded in
milliseconds.

Both probes no longer take the lock; the typed read they wrap owns it alone, and the rule is stated where the
probes are defined. The `operation_holder()` record that found this stays: a future recurrence is named in one
line rather than costing a session of inference.

### Phase 9's details and search are live

With the self-deadlock gone, the whole read-only smoke completed in one session and every step answered:

```text
SC_ACCOUNT_IDENTITY steam_id=Some(76561199190110282) vanity_url=None
SC_WORKSHOP app_id=431960 published_file_id=1513497429 depots=2 buffer_bytes=12821 has_depots=true
            numeric_depot_keys=2 structure_error=None facts_error=None workshop_depot=Some(431960)
            sources=[431961:own | 431966:own] cause=None
SC_WORKSHOP_DETAILS_LATENCY elapsed_ms=348 emsgs_delta=2
SC_WORKSHOP_DETAILS app_id=431960 published_file_id=1513497429 items=1 result=1 title_present=true
            file_name_present=true preview_present=true file_size=80057422 creator_app_id=Some(431960)
            consumer_app_id=Some(431960) visibility=0 banned=false subscriptions=29099 favorited=1611
            time_created=1537034583 cause=None
SC_WORKSHOP_SEARCH app_id=431960 query_present=true page=1 num_per_page=8 total=230697 items=8
            first_item_id=Some(3250755486) first_result=1 any_preview=false any_banned=false
            has_next_cursor=false cause=None
SC_WORKSHOP_USER_FILES steam_id=76561199190110282 app_id=431960 page=1 num_per_page=8 total=0
            start_index=1 items=0
SC_WORKSHOP_FACADE item_id=1513497429 title_present=true app_id_present=true content_type_present=false
            tags_present=false subscriptions_present=true favorites_present=true file_size_present=true
            visibility_present=false source=UnifiedMessages degraded=1
SC_SESSION_METRICS ... last_failure_stage=None
```

`PublishedFile.GetDetails#1` returned the real item - 80057422 bytes, 29099 subscribers, 1611 favourites,
created 1537034583, creator and consumer App 431960 - in 348 milliseconds with `holder=none`, and
`PublishedFile.QueryFiles#1` answered a ranked text search with `total=230697` and eight entries. The receipt
carries no title, file name or URL text, so the reading is safe to record. The composed path
(`engine.workshop().details`) reports the same item through the seam's per-field model, with the file-type and
visibility meanings unavailable by decision and one degradation saying so.

`GetUserFiles` answered too, and that answer is a limitation rather than a bug: with the service's own
documented default file selection it returns `total=0` for this account and App, so author and personal
content cannot be built on that default. Naming the `type` and `sortmethod` strings needs a reviewed schema
path, the same kind of decision as the community path for comments.

What is left in Phase 9 is therefore a decision list rather than a coding list: author and personal content
(needs the file-selection strings), comments (needs the community schema path), a favorite operation (needs a
mechanism that is not `Vote` and not the `favorited` count), and a permitted live smoke for subscription,
which the SDK implements and deliberately does not exercise against the account.

## 2026-09-22: Schema Decisions, The Android Build Path, And The First Chunk ABI Slice

The operator delegated the remaining schema decisions ("schema 决策你替我做"), provided the LAN Windows
Gradle worker and an ADB device, and directed that WallHub for Android integration is the priority. The
paragraph above is superseded where it disagrees with what follows: reading the approved file showed that the
file-selection strings and the favorite mechanism were already inside the locked closure.

### Schema decisions (recorded in `docs/schema-review-request-workshop.md`)

- **Comments approved.** `steam/steammessages_community.steamclient.proto`
  (`31badd37ceabfba0ae75455a1475fd03487c88a7d29fc0ffd99ef9d4a088e2a9`) is added to
  `tools/schema/schema-lock.json`; it imports no new file. WallHub for Android ships a user-visible Comments
  tab and `docs/adr/0020` lists comments as required, so this is a requirement rather than an option.
- **Favorite, subscription, author items, and personal lists need no new path.** They are inside the
  already-approved published-file file: favorite through `AddAppRelationship` / `RemoveAppRelationship` /
  `GetAppRelationships`, subscription state through `AreFilesInSubscriptionList` and
  `Subscribe` / `Unsubscribe` / `CanSubscribe`, and author/personal collections through `GetUserFiles`
  with `steamid` and the `type` / `sortmethod` selectors (`myfiles`, `myfavorites`, `mysubscriptions`,
  `myvotes`) that the file documents at fields 6 and 7.
- **Profile, persona, playtime, and owned-games deferred.** They are outside the approved closure and outside
  ADR 0020's binding capability list, and the Android product degrades to placeholder author labels without
  them. `steam/steammessages_player.steamclient.proto` exists at the pinned commit but is deliberately not
  locked.
- **Personal uploaded items deferred.** No Android client surface requests the signed-in user's own files.
- Evidence: `node tools/schema/fetch.js fetch` verified 17 locked files at the pinned commit, and
  `./scripts/check-schema.sh` reports "schema lock valid; 15 schema paths approved" with 15/15 harness
  self-tests passing.

### Android build path

- Gradle 8.12.1 is now unpacked under the path `scripts/check-android-aar.sh` expects, so the isolated AAR
  preview builds in this environment; the earlier env-skip was a missing distribution, not a code defect.
- `scripts/check-android-aar.sh` had to export `CC_/CXX_/AR_aarch64_linux_android`. `ring`'s build script
  compiles C through cc-rs, which reads those variables instead of the cargo linker variable, so the cross
  build failed with "failed to find tool aarch64-linux-android-clang" until they were set. With the fix the
  AAR builds and reports `SC_ANDROID_AAR_BUILD_OK`.
- The device harness runs on the provided target - OnePlus 5T, Android 16 / API 36, `arm64-v8a` - and prints
  `SC_ANDROID_AAR_DEVICE_RUNTIME_OK abi=0`. `am instrument` on API 36 reports the result bundle in its raw
  status format and no longer emits the legacy `INSTRUMENTATION_CODE` trailer, so the script now fails on the
  instrumentation's own failure line and requires its success line, treating the trailer as optional when a
  device still prints it.

### First C ABI slice for the Android data plane (ADR 0022)

- `docs/adr/0022-c-abi-chunk-content-primitives.md` records the additive minor release: `sc_chunk_checksum`,
  `sc_chunk_verify`, `sc_chunk_decode`, the new `SC_STATUS_BUFFER_TOO_SMALL = 8`, ABI minor 2.
- The functions are pure computation over caller buffers - no handle, no session, no network - which lets the
  Android host keep its HTTP transport and CDN authorization while the SDK owns the Steam rule. That maps
  directly onto WallHub for Android's existing `DepotDownloader` seam (`verifyChunk`, `decodeChunk`), whose
  only implementation today is the application-local `wallhub-rust` crate.
- Evidence: `cargo test -p sc-content-ffi` passes 13 tests (4 new), the C runtime conformance program
  exercises the three functions, the AAR builds with the new symbols, and the on-device conformance run
  decodes a chunk, rejects a mismatched checksum, and reports `SC_ANDROID_AAR_DEVICE_RUNTIME_OK`.

### Next

WallHub for Android gains the SDK as an opt-in backend behind existing repository contracts, beginning with
the `DepotDownloader` seam: publish the AAR into a local Maven repository the Android build can resolve, add
the adapter and the DI switch, and compare it against `wallhub-rust` for identical chunk inputs before
anything is deleted. The LAN worker builds and the device installs the result. Session, content resolution,
download control, Range streaming, and Workshop commands follow as later additive ABI slices.

### Android adapter wired (local commit `5ef9db4`, not pushed)

The Android repository now consumes the SDK AAR behind its existing `DepotDownloader` contract:

- `sc-sdk-maven/repository/io/steamcontent/sdk/sc-content-android-preview/0.1.0/` holds the AAR (608 KiB,
  arm64-v8a, both native libraries) and a hand-written POM; the directory is gitignored like `ksteam-maven/`,
  and `settings.gradle.kts` resolves it as a local Maven repository.
- `SteamContentSdkDepotDownloader` bridges `verifyChunk`/`decodeChunk` onto `SteamChunkCodec`. It declares
  only `CHUNK_VERIFICATION` and `CHUNK_DECODE`, because `SteamContentTransfer.downloadChunk` already downloads
  the encrypted chunk itself and calls `decodeChunk`, and it reports no capabilities when the native library
  cannot be loaded, so an ABI the preview AAR does not ship degrades instead of failing silently.
- `RepositoryModule` keeps the existing hybrid wrapper (failure accounting and re-probe) and selects the
  engine from `BuildConfig.USE_SDK_DEPOT_CORE`, which comes from `-Pwallhub.useSdkDepotCore=true`. The default
  stays on `wallhub-rust` until A/B parity evidence exists, per ADR 0020.
- Because the DI provider injects both engines, even a default (flag-off) build instantiates the SDK engine
  and therefore loads `libsc_content_jni.so` on the device, which is itself integration evidence.

The LAN baseline build and the adapter build are requested through
`/usr/local/bin/request-android-release-build --wait`, which syncs the repository to the Windows worker and
returns the APK under `/root/builds`. The worker's own status line (`Building the Rust depot core`) confirms it
runs `scripts/build-rust.sh` before `:app:assembleRelease`, so the application-local Rust core and the SDK AAR
travel together in one artifact.

### First integrated LAN build (job 20260922T151208Z-2801424397, revision `5ef9db4`)

- The worker agent on 192.168.2.109 had died, not the network: `worker-heartbeat.json` was 9.4 hours stale
  and the earlier job's request had been renamed `.request.json.processing` and never finished, while the host
  answered `ping` and kept SMB 445 open. The operator restarted the agent (heartbeat pid 5156), the stale
  request and its forever-`running` status were archived to `/root/build-queue-stale/`, and the re-requested
  build succeeded: `"message": "Release APK built successfully."`, Gradle `BUILD SUCCESSFUL in 11m 10s`
  (97 tasks).
- The build answers the delivery question: `sc-sdk-maven/` is gitignored, yet the worker resolved the AAR
  from it, so the SMB sync carries untracked directories. The APK contains
  `lib/arm64-v8a/libsc_content_jni.so` (12608 bytes) and `lib/arm64-v8a/libsc_content_ffi.so` (1582856 bytes)
  from the AAR, next to `libwallhub_rust.so` for all four ABIs from `scripts/build-rust.sh`.
- The release build runs with `isMinifyEnabled = true`, and R8 kept what JNI needs:
  `io/steamcontent/sdk/NativeBindings` and its native method names survive in `classes.dex` (`abiMajor`,
  `chunkDecode`, `loadLibrary`). The AAR's consumer rules are empty, so this currently relies on the default
  `-keepclasseswithmembernames` rule; adding an explicit keep rule for the binding class is the safer
  follow-up before the ABI grows.
- On the device (OnePlus 5T, Android 16 / API 36) the APK installed over the existing package
  (`versionCode=35 minSdk=26 targetSdk=35 versionName=0.8.9`), cold-started with a live pid and no
  FATAL/ANR, and `nativeloader` reported
  `Load .../base.apk!/lib/arm64-v8a/libsc_content_jni.so ... : ok`. The SDK's JNI library therefore loads
  inside the real application, which means DI constructed the SDK engine and `nativeAbiMajor()` used the
  packaged library rather than degrading to an unavailable engine.
- Still open for this slice: routing actual chunks through the SDK. The repository helper writes a fixed
  `app:assembleRelease` task, so `-Pwallhub.useSdkDepotCore=true` is appended to the queue request's `task`
  field by hand. The worker accepted that string and built the requested revision successfully
  (`20260922T153154Z-2374623822`, revision `6801bbd`; the dex differs from the previous artifact and carries
  the availability-log string), but whether the property reached Gradle is verified by the next build's
  selection log rather than assumed.
- Full sweep after these changes: `./scripts/check-all.sh` reports **15 pass, 2 pass with an environment skip
  inside, 0 skipped for the environment, 0 failed**. `check-android.sh` (aarch64 + armv7 cross builds at the
  lowered API 26 level), `check-c.sh` (ABI conformance with the three new symbols) and `check-schema.sh`
  (fifteen approved paths) are all pure passes.
- The AAR is now staged as `0.1.1` because a Gradle consumer caches a static Maven version; 0.1.1 adds
  consumer keep rules for `io.steamcontent.sdk.NativeBindings` and its native methods, which the release build
  needs since it minifies. The Android repository references `0.1.1`, so the next artifact proves both the keep
  rules and the opt-in switch at once.

### Real chunks decoded by the SDK inside the application (first Android integration milestone)

- The opt-in switch cannot ride in the queue request: appending `-Pwallhub.useSdkDepotCore=true` to the
  request's `task` field builds successfully but the property never reaches Gradle - that artifact reports
  `depot engine selected=wallhub-rust`. The property has to come from the project's own `gradle.properties`,
  which the worker does read. A temporary commit set it there, the run below used it, and the commit was
  reverted immediately afterwards (`f0b30b3`), so the product default stays on `wallhub-rust`.
- Device reading from the opt-in build (revision `427e4ea`, OnePlus 5T, Android 16 / API 36):
  `Steam Content SDK depot engine available=true capabilities=[CHUNK_VERIFICATION, CHUNK_DECODE]`,
  `depot engine selected=steam-content-sdk`, and `nativeloader ... libsc_content_jni.so ... : ok`. The engine
  is packaged, loadable, and selected inside the real application.
- One permitted Workshop item (43.8 MB, 29099 subscribers from the earlier details reading) was downloaded
  from the app's home feed with that build. The device log records 889 chunk requests and **887
  `formal_chunk_decode_completed` events**, each paired with a `formal_chunk_file_write_completed`, with no SDK
  or download failure anywhere in the run, and the download manager lists the item under 已完成. Every one of
  those chunks was decrypted, decompressed, and Adler-32 verified by `sc_depot` through `SteamChunkCodec`
  inside the WallHub process, on real Steam CDN content.
- **Scope of that artifact, stated precisely so it is not overstated:** the only SDK code the application
  drives is the chunk codec. It calls `SteamContentEngine.nativeAbiMajor()` for the ABI check and then
  `SteamChunkCodec.verify`/`decode`; it never calls `SteamContentEngine.create()` or any command, because the
  AAR exposes no session, resolution, download, Range, or Workshop entry point. Login/session, PICS, Depot Key,
  Manifest Request Code, CDN authorization, Manifest fetch and parse, chunk HTTP download, retry/checkpoint
  persistence, scheduling, and all Workshop services still run through the old backend (patched kSteam `r50`
  plus Kotlin `KSteamSessionRepository`/`SteamContentTransfer`), and `libwallhub_rust.so` is still packaged for
  all four ABIs and still owns ETC2 compression. The Rust session/protocol/CDN/Range code that exists in this
  repository is linked into `libsc_content_ffi.so` but has no C ABI entry point yet, so it is compiled and
  unreachable rather than in use.
- This closes the first Stage 7 increment: an opt-in SDK backend behind the existing `DepotDownloader`
  contract, with `wallhub-rust` still the default and still present as the rollback. What is not yet proven is
  the paired A/B comparison (same item through both engines with compared output trees) and every capability
  outside the depot seam - session, resolution, Range streaming, and Workshop still run through Kotlin kSteam.

## 2026-09-22: Final Objective Set - Full Replacement And Multi-Platform Unification

The operator set the completion objective: the Rust core must **completely replace** both WallHub products'
old Steam/content backends so Android and Webview share one backend behind thin adapters and the old
implementations are deleted. Windows runtime evidence is deferred. Sequencing and the remaining schema
decisions were delegated to this agent, and ADR 0023 records the strategy:

- **Frame the host-facing ABI once** - handle kinds, event envelope, cancellation, buffer ownership,
  error/redaction contract, capability reporting, minor-version negotiation - before any capability family
  lands, because ADR 0008 makes a reshaped symbol a major release.
- **Families in dependency order**: session -> resolution and manifest -> download control -> Range streaming
  -> Workshop, with diagnostics and redaction in the frame.
- **Android is the first consumer of every family** (real product, real device, existing interfaces to compare
  against); Webview's product adapter follows once a family set is stable, while its Node binding stays
  mechanically in lockstep with the ABI.
- **Workshop scope is everything the old backend serves today**, because deletion is the test: details, search,
  collections, comments, author, personal, subscribe, favorite, friend filters, persona names, and playtime.
- **Deletion happens per family** behind its own parity record, ending with no kSteam, no patched-kSteam build
  flow, no application-local `wallhub-rust`, and no Webview SteamKit2/DepotDownloader processes.

The objective reversed one earlier deferral, with evidence: two shipped Android surfaces are served only by
kSteam - author display names (`Player.GetPlayerLinkDetails`, `KSteamSessionRepository.kt:1186`) and per-App
playtime (`Player.GetOwnedGames`, `KSteamSessionRepository.kt:1886`) - so
`steam/steammessages_player.steamclient.proto` is now locked (`ec0674856820ffbd5929062dfc1f60c61e03714147262b5ee6d18cb23df2a96c`,
no new import). `docs/schema-review-request-workshop.md` keeps the revision as a dated record rather than
rewriting the earlier decision.

Measured starting point for planning, so progress is comparable later: the TODO board holds **49 done /
28 partial / 45 open**; the Android old backend is about **17.4 kLOC Kotlin across 52 files**
(`data/steam` 3.5k, `data/downloads` 10.2k, `data/workshop` 1.4k, `data/steamaccess` 2.3k) plus the
1080-line `wallhub-rust` crate; the core is about **69 kLOC Rust** including tests. Milestones CD0-CD7 are
recorded in `docs/IMPLEMENTATION_TODO.md` Phase 11, with CD0 (the Android chunk slice) already met.

Schema evidence for this step: `node tools/schema/fetch.js fetch` verified 18 locked files at the pinned
commit, and `./scripts/check-schema.sh` reports "schema lock valid; 16 schema paths approved" with 15/15
self-tests passing and the generator output verified by regeneration.

## CD1: The Host-Facing ABI Frame Landed

`docs/adr/0024-host-facing-abi-frame.md` fixes the frame every capability family will use, and the frame is
implemented, not just written:

- **Version negotiation** - every struct introduced from here on begins with `struct_size`; the library rejects
  a size below its known minimum with the new `SC_STATUS_INVALID_STRUCT_SIZE`, accepts a larger size, and leaves
  the caller's trailing bytes untouched. The three pre-existing structs keep their conformance-controlled
  layouts and are extended only by new functions.
- **Features and capabilities** - `sc_abi_features` reports what the ABI provides (chunk primitives,
  struct-size validation, capability query) and `sc_engine_get_info` reports the ABI version, lifecycle state,
  feature mask, and the engine's capability mask in one versioned struct. Family bits exist for session,
  resolution, download control, Range, and Workshop, and are documented as clear until the family lands; the
  conformance tests assert exactly that, so a plan cannot be mistaken for a capability. `SC_STATUS_UNSUPPORTED`
  is added for conditions a host must distinguish from an internal failure.
- **Ownership, events, threading, cancellation** - caller-owned buffers with the required length reported on a
  short buffer, no host callbacks (hosts poll, so no JNI re-entrancy or Node thread-hop rules), an append-only
  event envelope whose payloads are fetched through typed accessors, and a process-wide synchronized handle
  registry that is safe from any thread.
- **Redaction as a test, not a promise** - a focused test drives a failing decode with a distinctive key and
  payload, reads the diagnostic message, and asserts it contains neither, so the "diagnostics never carry
  caller bytes" rule is enforced where it could be broken.

Evidence in this environment: `cargo test -p sc-content-ffi` passes **16 tests** (three new: frame negotiation,
redaction, multi-thread); `./scripts/check.sh` passes; `./scripts/check-c.sh` reports "ABI conformance passed
(layout, symbols, shared/static linkage, version, errors, C names)" with the new struct asserts and the updated
symbol allowlist; the C runtime program checks the feature mask, the capability mask, a too-small struct, and a
larger struct with an untouched tail; and `./scripts/check-android-aar.sh` plus
`./scripts/check-android-aar-device.sh` pass, with the device program asserting the negotiated masks on the
OnePlus 5T.

The bindings expose the frame: the C header declares the struct, the statuses, and the two enums, the C++
wrapper gains `abi_features()` and `engine::info()`, and the Kotlin binding gains `SteamContentEngine.Info`,
`abiFeatures()`, `AbiFeature`, and `EngineCapability`. ABI minor is 3.

Next is CD2: the session family, which is the first consumer that exercises challenge exchange, interactive
input, and the secret-handling rules this frame fixes.

## CD2a: The SDK Owns Session Bootstrap (live-verified)

ADR 0025 records the session family. Its first half is landed: the SDK, not the host, now builds the session.

- `SessionBootstrap` carries only host-owned inputs - a PEM trust bundle, a transport preference, the client
  protocol version, the connect attempt count, and bounded connect/handshake/read/write timeouts.
  `prepare()` fetches the CM directory over HTTPS with those roots, builds the discovery plan for the chosen
  transport, and constructs the channel.
  `ContentEngineOptions::with_anonymous_session_from_bootstrap` and `with_account_session_from_bootstrap`
  install the provider, so a host no longer names a candidate, host name, port, or channel type.
- `sc-protocol` gained a forwarding `AsyncCmChannel` implementation for `Box<C>`, which is what lets the
  composition root choose its transport at runtime instead of staying generic.

**The live reading corrected a wrong assumption, which is why it exists.** The first run failed with
`Session(AdapterFailure)` because the TCP transport had been built as TLS-over-TCP. Steam's TCP transport is
plaintext framing whose payload the Steam3 exchange encrypts; TLS belongs to the directory fetch and to the
WebSocket transport. After the fix, the credential-free harness mode reports:

```text
SC_BOOTSTRAP_CAPABILITIES anonymous=true events=true account=false restore=false
SC_BOOTSTRAP_ANONYMOUS_OK state=Authenticated bytes_sent=53 bytes_received=218 elapsed_ms=2024
```

That is the SDK performing CM directory fetch, discovery, channel construction, provider wiring, and anonymous
logon from host inputs alone - in two seconds, with no credentials and nothing to redact.

Evidence: `cargo test -p sc-content session_bootstrap` passes both new tests (an empty trust bundle is rejected
as `EmptyTrustRoots` before any request, and an unusable bundle is rejected without echoing the host bytes);
`./scripts/check.sh` passes; `./scripts/check-supply-chain.sh` reports 107 packages and 0 findings with
`sc-content` now enabling `sc-protocol`'s `tls` feature; `./scripts/check-c.sh` still reports ABI conformance
passed.

Next in this family: the session ABI commands on ADR 0024's frame - a `session` handle with a per-operation
capability report, typed state, session events with the challenge payload read from the handle, logon entry
points, challenge response, restore, logout, and release - followed by a real account logon with a Guard
challenge (operator-entered locally) and then the Android adapter.

## CD2b: The Session ABI Landed

The session family now exists on ADR 0024's frame, with the secrecy rules ADR 0025 fixed:

- `sc_session_create` returns `SC_STATUS_UNSUPPORTED` for an engine without a session provider, so a host
  cannot obtain a handle that does nothing. `sc_session_release` is idempotent-by-report only (a second
  release is an invalid handle), and releasing an engine invalidates its sessions - the frame's child-handle
  rule, asserted by a test.
- `sc_session_get_capabilities` reports one bit per operation plus the mask of bits this library knows, so a
  host negotiates instead of assuming. `sc_session_get_state` reports the seven lifecycle states.
- `sc_session_poll_event` drains a dedicated session queue: command outcomes first, then provider events
  (`state_changed`, `heartbeat`, `authentication_challenge`, `pending_failed`, `logged_out`). A challenge event
  stores the pending challenge on the handle; `sc_session_get_challenge` reports its kind and lengths and
  `sc_session_challenge_text` copies the identifier, or the QR URI, which is documented as a secret.
- Commands are asynchronous and report failure through a `COMMAND_FAILED` event carrying a stable ordinal plus
  `sc_session_last_error`, which holds a redacted, bounded diagnostic. A failing logon with a distinctive
  password is asserted not to leak it.
- The password enters only through `sc_session_begin_account_logon` and is consumed by a one-shot
  `SlotPasswordProvider` installed on every FFI engine. A test proves the slot hands the secret over exactly
  once and never a second time.

The same C name-clash rule as ADR 0024 applied here and is worth recording: struct types and functions share
C's ordinary identifier namespace, so the accessors are `sc_session_get_capabilities`,
`sc_session_get_state`, and `sc_session_get_challenge` while the structs keep the noun names. The conformance
check is what caught it.

Evidence: `cargo test -p sc-content-ffi` passes **21 tests** (five new session tests: provider requirement and
child-handle lifetime, a full account logon/challenge/respond/logout run through the ABI, a typed failure with
password redaction, the one-shot password slot, and struct-size rejection); `./scripts/check-c.sh` reports ABI
conformance passed with the new struct layouts, the extended symbol allowlist, and a runtime program that
asserts `UNSUPPORTED` for a provider-less engine and `INVALID_STRUCT_SIZE` for a four-byte struct;
`./scripts/check.sh` passes; and the AAR plus device programmes assert that the framework constants match and
that a provider-less engine refuses to hand out a session.

Next: `sc_engine_create_with_settings` (host trust bundle, transport, session mode) so a session can exist on
Android, then a real account logon with a Guard challenge driven by the operator's local prompt.

## CD2c: The ABI Builds Its Own Session (live)

`sc_engine_create_with_settings` is the entry point an Android or Webview host needs: one versioned struct
carries the event capacity, the PEM trust bundle, the session mode, the transport, and the timeouts, and the
library turns that into a bootstrapped engine whose session provider it owns. `sc_engine_get_info` now reports
the `SESSION` capability bit only when a provider is actually installed on that engine, so the capability mask
stays honest per engine instead of per library.

The credential-free live reading, driven entirely through the exported C ABI functions:

```text
SC_SESSION_ABI_ENGINE session_capability=true engine_state=0 available=0x67 known=0x1ff
SC_SESSION_ABI_ANONYMOUS_OK state=authenticated elapsed_ms=1905
```

`available=0x67` is `STATE | EVENTS | ANONYMOUS_LOGIN | LOGOUT | RECONNECT` - exactly the anonymous provider's
operations - against `known=0x1ff` for all nine. The path covers settings validation, CM directory fetch,
Steam3 channel construction, provider installation, the session handle, the capability query, asynchronous
logon, the state event, and release.

The first attempt panicked with "Cannot start a runtime from within a runtime": the harness's `main` is a tokio
runtime and the bootstrap used `block_on`. `catch_abi` contained it as a typed `Panic` status, which is how the
defect surfaced instead of aborting the process. The bootstrap now runs on the library's own runtime while the
caller waits on a channel, so creation is safe from inside a host's async context as well; that is recorded in
ADR 0025 because a Rust or Node host would have hit it.

Also waiting for the operator: `session-abi-account --account <name>` drives a real account logon through the
same ABI, prompting for the password and any Guard answer with terminal echo disabled, and printing
`SC_SESSION_ABI_CHALLENGE kind=N` and `SC_SESSION_ABI_ACCOUNT_OK` with no secret text.

Evidence: `cargo test -p sc-content-ffi` passes **22 tests** (the new one validates the settings struct -
too-small size, session mode without trust roots, unknown mode and transport - before any network work and
asserts the session bit is absent without a provider); `./scripts/check.sh` passes; `./scripts/check-c.sh`
reports ABI conformance passed with the settings layout asserts and the extended symbol allowlist including a
runtime program that creates an engine from settings; and the AAR plus device programmes pass, with the device
asserting that a settings-created engine without a session mode refuses to hand out a session and that a session
mode without trust roots is rejected.

## CD2d: The Session Family Reaches Android, And The Device Network Does Not

The AAR now carries the whole session surface into the app process: `createWithSession` settings, the platform
trust bundle, a session handle, the capability query, asynchronous logon, typed events, and a redacted
diagnostic. The device conformance harness builds a PEM bundle from `/system/etc/security/cacerts`, creates an
anonymous-session engine from it, opens a session, starts the logon, and reports the outcome as its own
instrumentation result key.

Three readings, in the order they arrived, each one narrowing the problem:

1. `SC_ANDROID_SESSION_FAILED stage=create reason=IllegalArgumentException` - the bundle was rejected. The
   cause was the adapter, not the SDK: Android's trust files are already PEM, and the first version
   base64-encoded them into a second PEM layer, so every decoded entry was PEM text. Locally, that bundle
   yields 0 usable roots of 149; a rustls store rejects each with `BadEncoding`.
2. After concatenating the files instead: `PROBE parsed=149 usable=149 skipped=0` on this host, and the same
   bundle reached `SC_BOOTSTRAP_ANONYMOUS_OK state=Authenticated` in 1.7 seconds. The bundle is fine.
3. On the device, with the fixed bundle:
   `SC_ANDROID_SESSION_FAILED stage=create reason=IllegalStateException detail=network_timeout: CM discovery
   did not return a usable endpoint set`. The direct CM directory request from the device does not complete,
   while the same call from this host answers in under half a second and the device resolves the host and
   answers ICMP intermittently.

That is the device's network, not the binding: WallHub for Android carries `data/steamaccess` (DoH resolution,
a no-SNI dialer, a loopback TLS bridge, route probing) because a direct Steam request from this network does not
work. The finding is recorded in ADR 0025 with the decision it implies: the SDK must accept a **static route
input** from the host - a directory endpoint override or an explicit CM candidate list pointing at the host's
local bridge - because the frame forbids host callbacks and the download family will need the same input for CDN
access.

Two supporting changes landed with this round: `SessionBootstrap` now skips certificates the TLS stack cannot
parse instead of failing the whole bundle (a trust bundle is a set; skipping can only remove trust, so it stays
fail-closed and still fails when nothing is usable), and the engine-settings struct carries the trust bundle
through the AAR.

Evidence: `cargo test -p sc-content-ffi` passes 22 tests; `./scripts/check.sh` and `./scripts/check-all.sh`
pass (15 pass, 2 environment skips inside, 0 failed); the AAR and device programmes pass, with the device now
reporting a typed, redacted reason for the environment failure rather than silence.

## CD2e: A Host-Supplied CM Route

Android's device reading in the previous round was a network failure, so the host-route input moved from plan to
implementation in this round. `SessionBootstrap::candidates` takes explicit `(host, port)` endpoints and skips
discovery **entirely** when the list is non-empty; the engine settings carry a newline-separated `host:port` list
in two appended fields (`cm_candidates`, `cm_candidates_length`), and the AAR/JNI/Kotlin surfaces pass it as a
string.

The versioned-struct rule mattered here. The settings struct grew from 64 to 80 bytes, and the minimum accepted
size stayed at the first release: the appended fields are read only when the caller's `struct_size` covers them.
A host compiled against the earlier layout keeps working and simply gets discovery; a malformed candidate is an
argument error rather than a silent fall back to the blocked directory. `@JvmOverloads` on the Kotlin
`SessionOptions` constructor keeps Java callers with fewer arguments compiling.

Readings:

```text
# this host, route supplied, discovery skipped
SC_SESSION_ABI_ROUTE_OK state=authenticated candidates=1 elapsed_ms=551

# Android device, without a route
SC_ANDROID_SESSION_FAILED stage=create detail=network_timeout: CM discovery did not return a usable endpoint set

# Android device, with a loopback candidate nothing listens on
SC_ANDROID_ROUTE_EXERCISED stage=logon ordinal=3
```

With a route supplied, engine creation performs no directory request at all on the device, and the failure moves
from creation to the logon stage against the host's endpoint - which is exactly what WallHub's transport bridge
needs. The route path is also faster on this host (551 ms against 1.9 s) because the directory round trip is
gone.

Evidence: `cargo test -p sc-content-ffi` passes **23 tests** (the new one accepts the first-release size, rejects
malformed candidates, and parses bracketed IPv6 plus comments); `./scripts/check-c.sh` reports ABI conformance
passed with the appended-field offsets and a runtime program that exercises the route; `./scripts/check.sh`
passes; and the AAR plus device programmes pass with the device reporting both the no-route and with-route
outcomes. The staged AAR version is now `0.1.2` so the next publication to the Android repository cannot be
served from Gradle's cache.

## CD3a: The Operational Content Target

Resolution needed a second path. The diagnostics probes return *facts about* a run by design, and a download
needs the material itself, so `AccountSessionProvider::resolve_content_target(app_id, depot_id, ca_bundle_path)`
now performs the same sequence - product info, Manifest Request Code, content servers, Depot Key, per-server CDN
token, manifest fetch, manifest decode - and returns a `ContentTarget` instead of a receipt. The probes are
untouched; extracting the shared stages is a follow-up refactor rather than a prerequisite.

The secrecy rule is enforced by the type, not by discipline: `ContentTarget` keeps the manifest, the Depot Key,
the candidates, and their authorizations private, implements `Debug` by hand (identity, files, chunks, total
bytes, candidate count, key length in bits), and exposes the pieces a CDN client needs only through the
crate-internal `into_parts`. A host holding a target cannot peel the key out, and a log line or a test failure
can print one safely.

Failures are typed by stage - `not_authenticated`, `product_info`, `manifest_request_code`, `content_servers`,
`depot_key`, `manifest_fetch`, `manifest_decode` - and carry Steam's result code when it answered; `Display`
renders nothing else. A real manifest states no compression, so every chunk records `Stored` as the documented
placeholder and the decode path reads the container from the payload, exactly as the chunk primitives do.

Evidence: three `content_target` unit tests (shape, redacted `Debug`, stage naming) and one `account_session`
test proving an unauthenticated provider refuses at `not_authenticated` without sending anything and without
echoing its inputs; the harness gained `resolve-content --account <name> --app <id> --depot <id>`, which prints
either `SC_RESOLVE_CONTENT_OK app=.. depot=.. files=.. chunks=.. total_bytes=.. candidates=..` or
`SC_RESOLVE_CONTENT_FAILED stage=.. result=..` for the operator's live run.

Next in the family: a Rust-owned `DownloadProvider` that consumes a target - `DecodingCdnSource` over the
authorized candidates plus `download_depot` for plan, checkpoints, publication, and events - which is what turns
`engine.downloads().start()` into a real data plane, and then the ABI task handles and the Android A/B run.

## CD3b: The Rust-Owned Download Provider

`SessionDownloadProvider` is the data plane the engine needed: it resolves an identity into a `ContentTarget`,
opens a chunk source for it, and runs the composed pipeline with the engine's plan, journals, and publication.
Three seams keep it host-shaped and testable - `ContentResolver` (the account session implements it),
`ContentChunkSourceFactory` (the real factory builds the CDN client over an explicit trust bundle; a test
supplies an in-memory source), and `DownloadLayout` (`DepotDirectoryLayout` keeps one directory per depot).

The provider emits the typed `TaskEvent` sequence a host will render - created, resolving, manifest resolved,
downloading, checkpoint committed, completed - or `Failed` with a typed error, and it bridges the engine's
`CancellationToken` to the pipeline's cooperative `TaskControl`, so cancellation lands at the same durable chunk
boundary a pause does. Pause and resume are deliberately left to the ABI task-handle slice: they need a
host-visible paused state and the same durability guarantee, and improvising them here would weaken both.

Evidence: `cargo test -p sc-content` passes **133 tests**, including an end-to-end provider test that resolves a
two-chunk fixture, downloads it into a temporary root, asserts the published file's bytes, and asserts the emitted
event order, plus a layout test; `./scripts/check.sh` passes. The download is proven offline with a fixed source;
the CDN-backed factory is exercised by the live resolution run the operator can now repeat.

Next: the ABI task-handle family - `sc_download_start` returning a task handle, typed `sc_task_status`, pause and
resume, and task events on the engine queue - then the Android A/B run that compares file trees and hashes
against the current backend.

## CD3c: Download Control On The ABI

The download family is host-reachable: `sc_download_start` hands back a task handle, `sc_task_get_status` reads a
versioned snapshot (state, network/decoded/written/committed/cache/duplicate bytes, decoded total, stable failure
ordinal), `sc_task_poll_event` polls the task's typed events oldest-first, `sc_task_last_error` copies the redacted
diagnostic, and the existing `sc_task_cancel`/`sc_task_release` govern the same handle. `sc_engine_get_info`
reports `DOWNLOAD_CONTROL` only when a data plane is installed, the same honesty rule `SESSION` follows.

Two findings came out of building it, both caught by checks rather than review:

- The C name clash struck a third time: a struct `sc_task_status` and a function `sc_task_status` cannot coexist,
  so the accessor is `sc_task_get_status` and the struct keeps the noun name. The layout conformance check found
  it immediately.
- The first poll implementation drained the provider's events and returned only the newest, so a host could miss
  progress entirely. The fake-provider test failed on exactly that assertion; the state now queues mapped events.

Evidence: two FFI tests (a fake provider drives start, progress, completion, status, cancel, and release through
the ABI; and a provider-less engine reports `UNSUPPORTED` while bad struct sizes and empty identities are
rejected), `./scripts/check-c.sh` passing with the new struct layouts, symbol allowlist, and runtime program, and
`./scripts/check.sh` passing. Pause and resume remain outstanding on purpose: they need a host-visible paused
state and the durable-boundary guarantee, which is its own slice.

Next: the Kotlin/JNI binding for the family, then the Android adapter that switches the download path to the SDK
and the A/B run that compares file trees, hashes, and event sequences against the current backend.

## CD3d: The Download Family Reaches Kotlin/Android

The AAR now carries the download family: `SteamContentEngine.startDownload(appId, depotId, manifestId)` returns a
`SteamDownloadTask` whose `status()` reads one snapshot (state, byte counters, decoded total, failure ordinal),
whose `pollEvent` returns the oldest unpolled typed event, whose `lastError()` copies the redacted diagnostic, and
whose `close()` releases the handle. `TaskState`, `TaskEventKind`, and `TaskFailure` mirror the C constants, and a
JVM test pins them.

The device programme asserts the honest failure: a settings-created engine with no data plane throws
`IllegalStateException` from `startDownload` instead of handing out a task that can never run - the same rule the
session family follows for a provider-less engine.

Evidence: the AAR builds and the isolated device conformance run passes (`SC_ANDROID_AAR_BUILD_OK`,
`SC_ANDROID_AAR_DEVICE_RUNTIME_OK abi=0`) with the new assertion; the staged AAR version is now `0.1.3` so the
next publication to the Android repository cannot be served from Gradle's cache.

Still open before the Android adapter can switch the download path: the **CDN route**. The CM route is solved with
host-supplied candidates, but a device that cannot reach the CM directory generally cannot reach the CDN edges
either, and `sc_cdn::CdnConfig` already has a `ProxyPolicy` that no settings field exposes yet. That is the next
environment-related decision, and it belongs in the same host-input surface as the CM candidates.

## CD3e: One Trust Input, A CDN Route, And A Data Plane The Host Can Reach

Three gaps stood between the download family and an Android adapter, and all three are closed:

- **Trust is one input.** The CDN factory and the resolver now take **PEM bytes** rather than a bundle path, because
  a platform store is not always a file: Android keeps one PEM file per certificate and the application
  assembles the bundle itself. The same bytes serve the CM route, the CDN route, and the chunk fetches.
  `resolve_content_target_with_roots` is the byte-based core; the path form is a thin wrapper for a desktop or
  test host.
- **The CDN has a route.** `CdnContentSourceFactory::with_proxy(host, port)` sets `CdnConfig::proxy`, which was
  already in `sc_cdn` and had no host input. A network that blocks the CM directory generally blocks the CDN edges
  too, so the proxy belongs beside the CM candidate list.
- **The engine can actually own a data plane.** `ContentEngineOptions` now carries the operational
  `content_resolver` that the session bootstrap builds, and the FFI settings gained `storage_root` and
  `cdn_proxy` (two more appended fields, struct 80 -> 112, first-release size still accepted). With an account
  session and a storage root, `sc_engine_create_with_settings` composes `SessionDownloadProvider` over that very
  resolver, so `DOWNLOAD_CONTROL` becomes real and `sc_download_start` stops reporting `UNSUPPORTED`. A storage
  root without an authorizing session is refused with a typed error instead of being silently ignored.

Evidence: `cargo test -p sc-content` passes **133 tests** and `cargo test -p sc-content-ffi` passes **26** (the new
one rejects a malformed proxy, parses bracketed IPv6, and refuses a storage root with no session);
`./scripts/check-c.sh` reports ABI conformance passed with the new 112-byte settings layout and its prefix
compatibility; `./scripts/check.sh` passes; and the AAR builds with the isolated device programme passing,
including the new assertion that a storage root without a session is rejected. The staged AAR is `0.1.4`.

Next: the Android adapter itself - system trust bundle, the app's bridge endpoint as the CM candidate and CDN
proxy, a storage root under the app's files directory, and the A/B run comparing file trees, hashes, and event
sequences against the current backend.

## CD3f: The Data Plane Is Composed On The Device

The Android device now proves the wiring without any credentials. The probe creates an **account** engine with a
host CM candidate (`127.0.0.1:27017`, nothing listening), a storage root under the app's files directory, and the
system trust bundle assembled from `/system/etc/security/cacerts`:

```text
SC_ANDROID_DATA_PLANE_EXERCISED download_capability=true failure_ordinal=5
```

Creation performs no network work, `sc_engine_get_info` reports both `SESSION` and `DOWNLOAD_CONTROL` (so the
Rust-owned data plane is composed inside the application process), `startDownload` accepts the task, and the task
then fails with ordinal 5 - `AUTHORIZATION` - which is exactly right: no login happened and the only route points
at a dead loopback port. A real download needs the operator's account reading; everything else is in place.

The probe caught a real defect on its first run: the account session was being built with
`protocol_version: 0`, so the provider rejected it with `invalid_input: account session configuration is invalid`.
The FFI now passes the bootstrap's own protocol version. That is the third defect this round's device harness
found before a user could, after the C name clash and the collapsed task events.

Evidence: `./scripts/check-all.sh` reports 15 pass, 2 environment skips inside, 0 failed, and the AAR plus device
programmes pass with the new probe. The staged AAR is `0.1.5`.

## CD3g: The Android Platform Hook

The SDK takes only host-owned inputs, so Android needs exactly one class to supply them:
`SteamContentSdkEngine` in the application's `data/steam` package. It assembles the system trust store into one
PEM bundle (Android keeps one PEM file per certificate; re-encoding produces a bundle with no usable roots, which
the SDK rejects as an argument error), points the storage root at `filesDir/sc-sdk` so every SDK-owned file stays
in the application sandbox, threads an optional host route (CM candidates and CDN proxy) into the settings, and
creates an account engine, opens a session, and reports whether the SDK owns both the session and the data plane.

The credential rule is the SDK's, not the adapter's: the password and any Guard answer passed to `logon` /
`submitGuardAnswer` are forwarded to one SDK operation and never retained. The Android repository references AAR
`0.1.5` and the change is committed locally (ADR 0020 forbids pushing it).

This is a platform hook rather than a product switch: nothing consumes the engine yet, because the next slice is
the download adapter that replaces the current transfer path behind an opt-in flag. The construction itself is
already proven on this device by the SDK's own conformance probe, which builds the same account engine from the
same system bundle, a candidate route, and a storage root, and reports `SESSION` and `DOWNLOAD_CONTROL` as
available (`SC_ANDROID_DATA_PLANE_EXERCISED download_capability=true failure_ordinal=5`).

## CD4: The Device Parity Campaign (2026-09-24/25)

The first flag build that put the SDK behind the running application (session, depot core, and range stream all
selected) turned the migration's remaining work into a sequence of device readings, each ending at a named
stage. Nothing in this section is inferred: every step was read from `adb logcat` on the device, and each fix was
shipped as a new AAR and a rebuilt application before the next reading.

Startup selection, the first reading of the build:
`content credential selected=steam-content-sdk-store`, `depot engine selected=steam-content-sdk`,
`session backend selected=steam-content-sdk`. The three flags were also proven present in the installed dex.

The chain, in the order the device exposed it:

1. **Account restore refused the engine's own token** (`AccessTokenLogon cause=RemoteResult (result=Some(5))`,
   `EResult 5`). The engine asked Steam for an *ephemeral* auth session and then treated its refresh token as a
   durable credential; the persistent session the pinned schema defaults to is what ADR 0025 requires. Fixed in
   `e538e80` (SDK 0.1.21) - the token is now minted by a session Steam will honour later.
2. **A stale CM candidate list was replayed forever.** The route source served the cached directory for up to
   seven days and never invalidated it after a failed connect pass, so every retry used the same dead four
   candidates; `AdapterFailure` ("protocol adapter failed") was the symptom. Fixed app-side (`f1d63a9`): the cache
   answers only while fresh, a retry never re-offers the list that just failed, and a transport-class failure
   retries exactly once against live candidates. Clearing the application's data (forcing live discovery) was the
   reading that proved the cache was the cause.
3. **The retry was unreachable.** A transport failure was classified and published, but the attempt never ended:
   the event dispatch reported "not over" for that class, the session rested `Disconnected`, the idle branch
   agreed, and every SDK call in the loop is synchronous JNI, so the surrounding timeout could not cancel it.
   Fixed in `3dccbe0`, which also resets the failure marker per attempt and adds one redacted line -
   `attempt failure class=<ordinal> stage=restore|logon`. The next reading showed `class=3 stage=restore` followed
   by `source=live retry=true`: the retry finally ran.
4. **Content resolution stopped at `product_info`.** The item's own manifest was dropped when the download task
   resolved its target again, so the resolver asked the App's product info for a depot manifest it cannot state.
   Fixed in `07d2d38` (SDK 0.1.23); a later device reading showed `download served by=steam-content-sdk
   app=... depot=...` with depot equal to the App's own id, which is exactly the structurally empty case.
5. **`manifest_fetch (cdn=proxy)`.** The redacted token added in `60bd224` named the refusing party: the CDN client
   had been built with the default *system proxy* policy, so every candidate was refused before any connection.
   Fixed in `40a8666` (direct connection), together with candidate eligibility - proxy records and records whose
   allowed-App set excludes the App are skipped, and the advertised-port rule was added at the same time.
6. **`content_servers (cdn=no_eligible_candidate)`.** The new filter then excluded every record of a real
   directory. The port rule was the culprit - the working backend never applied it and the real field is commonly
   `mandatory` or absent - so `b9d1290` dropped it and made filtering a *preference*: an entirely excluded list
   falls back to the unfiltered records, and the fallback is named in the redacted kind.
7. **`manifest_fetch (cdn=transport)`.** A permanent-class transport failure aborted the whole fetch on the first
   candidate (a DNS or TLS failure at the first eligible record's HTTPS form); the diagnostic probe had hidden
   this because it wraps each candidate in its own client. Fixed in `17ff9ba` (SDK 0.1.27): every transport failure
   is a failover candidate, and the layer is named - `transport_dns`, `transport_connect`, or `transport_tls`.

Revision trail for this campaign: AAR `0.1.21` through `0.1.27`, each pinned by the application and each proven
installed by comparing `lib/arm64-v8a/libsc_content_ffi.so` against the `.so` inside that AAR. Application
commits: `f1d63a9`, `b002da3`, `bd96443`, `3dccbe0`, plus the AAR pins `1f65387`, `f46409b`, `5b3fa3e`, `34aad80`,
`caedef5`, `bbe8bdb`, `48149a3`, and the adapter work `0f20729`, `5380dd6`, `5d61449`, `2e58d0b`, `48b593b`.

**What remains, stated plainly.** The last reading of the campaign was `manifest_fetch (cdn=transport)` before
`17ff9ba` was installed; the next device attempt will name the layer, and each name has a known next step -
`transport_dns` points at the host/vhost choice (the working backend and `sc-services` prefer `vhost`, this path
uses `host`), `transport_connect` at the route (the operational resolution forces a direct connection and has no
proxy input, unlike the probe), `transport_tls` at the handshake or trust bundle. Beyond that: the kSteam
deletion rows still stand as the checklist records them, the texture encoder stays a product adapter per ADR
0020, and the Webview side remains untouched apart from the binding sync.

**Cleanup at the end of the campaign.** Every background capture was stopped, the Windows build worker spawned for
these runs was stopped by pid and the temporary SMB password file removed, and the diagnostic subagents were left
idle with no work in flight. The temporary `wallhub.useSdk*` flags remain in `gradle.properties` for the next
reading and are reverted when the campaign closes.

## CD4a: The Stored Session And The Logon Pairing (2026-09-25)

The next device reading after `17ff9ba` (SDK 0.1.28, application HEAD `c78ece9`) changed the subject: content
resolution reached `manifest_decode`, and the session question moved to the front. On startup the installed build
printed `content credential selected=steam-content-sdk-store` and then, twice in one launch,
`attempt failure class=2 stage=restore` (09:43:11 and 09:43:31). Class 2 is `AUTHENTICATION_FAILED`
(`crates/sc-content-ffi/src/session.rs:63`), the ordinal of `SessionError::AuthenticationFailure`
(`:269`), which that path produces for *any* non-OK CM logon EResult -
`access_token_logon` returns the result and `complete_token_logon` converts every non-success into
`cause=RemoteResult` (`crates/sc-content/src/account_session.rs:3860-3878`). Reading it only as a refused
credential is therefore not yet justified: `InvalidPassword` (5), `AccessDenied` (15), `Revoked` (26), `Expired`
(27), `TryAnotherCM` (48), `AlreadyLoggedInElsewhere` (50), and `RateLimitExceeded` (84) all land in the same class
(`SteamKit2/SteamKit2/Base/Generated/SteamLanguage.cs:1750-1829`), and the SDK has no `TryAnotherCM` path at all,
where the reference reconnects on it (`DepotDownloader/Steam3Session.cs:648-655`).

What the app can already say about the same launch, from the code rather than from a reading: the app only reaches
`restoreOnce` when the store held a *readable* credential (`SteamContentSdkSessionBackend.kt:230-261` - `Missing`
publishes `SIGNED_OUT` and `Unreadable` publishes `FAILED` with `credential_read_failure`, and neither writes a
`class=` line), so a stored token existed. Class 2 also maps to phase `FAILED`, not `EXPIRED`
(`SteamContentSdkSessionPlatform.kt:182-188`), so the app does *not* delete the token: it re-presents the same one
on every foreground (`onAppForegrounded` -> `restorePersistedSession`, `SteamContentSdkSessionBackend.kt:179-184`).
That is the operator's report - a fresh install can log in, and the next launch cannot reuse it - reproduced as two
failed restores in one capture.

**The one divergence the reference states outright.** `BeginAuthSessionViaCredentials` asks for
`SessionPersistence::Persistent` (`crates/sc-content/src/account_session.rs:4303`), so Steam mints a refresh token
worth keeping, but the logon that presents it sent `should_remember_password = false`
(`crates/sc-protocol/src/async_client.rs:1663`). The reference never produces that pair: SteamKit's authentication
sample passes the same value to both and states "If you set IsPersistentSession to true, this also must be set to
true for it to work correctly" (`Samples/000_Authentication/Program.cs:88`), and DepotDownloader hands one
`RememberPassword` to `IsPersistentSession` (`Steam3Session.cs:454`, `:479`) and to `ShouldRememberPassword`
(`ContentDownloader.cs:324`). The pairing is now corrected in `2acb280`; the CM logon response carries no refresh
token (`ClientLogonResponse`, `crates/sc-proto/src/lib.rs:1945-1955`), so enabling the flag cannot rotate or
invalidate the token the host stored.

**The readings the next build adds** (application HEAD `8d23de4`, AAR still `0.1.28`): the stored credential's
presence and coarse size bucket on load, the same bucket on the persist that follows a logon, the SDK's own
redacted failure line under its own `sdk_detail` attribute (`authentication failed during AccessTokenLogon
cause=RemoteResult (result=Some(N))`, the N is what decides between a refused token and a missing failover), and
`credential_roundtrip match=...` - the token is read back from the app's encrypted store and compared byte for byte
with the one the SDK retained, so a store that saves one token and loads another cannot hide behind the phase. All
four record a boolean, a bucket, or text the SDK already sanitised; no token, account name, or endpoint is written.

## CD4b: The Token Was Fine; The Header Was Empty (2026-09-25)

The 0.1.29 build (application HEAD `35a6127`; SDK `5b990fa9`, the 0.1.29 AAR) turned the session question from a
guess into a set of readings.

**What the app's own store holds, before any change.** The first launch of that build printed
`credential_load present=true non_empty=true length_class=long stage=restore` and then
`attempt failure class=3 stage=restore sdk=... cause=RemoteClosed (result=None)`: a stored token existed, and the
connection was closed during the token logon. Class 3 is the transport class `2acb280`/`9c85be4` introduced, and
the app took its one live-candidate retry (`restore_retry_live_candidates`, `cm candidates=4 source=live
retry=true`), whose attempt was closed the same way. So every candidate the app could reach dropped the logon,
which is why the SDK-side candidate failover could not have fixed this alone.

**The operator's logon on that build is the control.** At 10:25:28 the password logon succeeded
(`phase_signed_in`), and the two lines that matter are
`credential_roundtrip match=true unchanged=false` and `credential_persisted persisted=true stage=logon
length_class=long`: the app wrote the token the SDK retained and read it back **byte for byte**. The store codec
is `Base64` fields joined by `\u001F` (`SteamCredentialStore.kt:75-93,119`), which cannot lose or re-encode a
token, and the device now confirms it. Nineteen seconds later a fresh process restored that same token and was
answered `attempt failure class=2 stage=restore sdk=authentication failed during AccessTokenLogon
cause=RemoteResult (result=Some(5))` - `InvalidPassword`, an honest refusal, and correctly *not* retried.

**What Steam does with a token it refuses, read live.** The live harness gained
`session-abi-restore-token` (a token read from a local file, since the password prompt must stay operator-only),
which makes the restore half probeable on its own. A synthetic JWT of 41, 230, 723, and 1990 bytes, over both the
Steam3/TCP and WebSocket transports, was answered every time with
`authentication failed during AccessTokenLogon cause=RemoteResult (result=Some(5))` - Steam *answers* a token it
refuses; it does not close the connection for one. That is also what retired the transport as a suspect: the app
uses `SessionTransportKind.WEBSOCKET` (`SteamContentSdkRouteFactory.kt`), and the answer over WebSocket is the same.

**The one field that differs between the working and the failing logon.** Both paths end in
`access_token_logon` with the same body - same `should_remember_password`, same machine id, same language, no
`LoginID` in either. The password path reaches it right after `BeginAuthSessionViaCredentials`, whose response
supplies the account's SteamID (`account_session.rs:561`), so its common header names an account; the restore path
has no account id and sent `steam_id: None`, which omits the field and presents a zero SteamID. The reference never
omits it: SteamKit builds the header as `SteamID(AccountID, AccountInstance, Public, Individual)` with account id 0
and the desktop instance as its defaults (`SteamUser.cs:250,275`, `LogOnDetails` constructor), and DepotDownloader
reuses a stored token through exactly that logon (`ContentDownloader.cs:317-326`). `0546e2c` sends the same
blank-account individual id when no account id is known.

Not yet read on the device: whether that header alone is what Steam wanted. The next build carries it, and because
a store already holds a token minted on 0.1.29, the reading needs no operator action at all - a cold start and a
`credential_load` line are enough.

## CD4c: The First Complete Device Download (2026-09-25)

The session restore and the whole content path now run through this SDK on the device. The item used for every
reading is a real Workshop wallpaper (`3799142774`, "Rhine Lab", 43.8 MB, consumer app 431960), and the run that
succeeded is SDK `0.1.34` (AAR `2726946507a840c34b845eae16267a7096275e4721e715d6f7e996c1fc8d02cc`) with
application HEAD `bd8a2cb`. The application's download list shows the item under *completed*, and the task's own
worker returned `SUCCESS` - the download, its publication, and the app's post-download step all finished.

The chain, each step fixed only after the device named it:

1. **`attempt failure class=3 stage=restore ... cause=RemoteClosed (result=None)`** (SDK `0.1.29`). The store held
   a token (`credential_load present=true non_empty=true length_class=long`), the classification fix reported the
   dropped connection as the transport class, and the app's one live-candidate retry ran
   (`restore_retry_live_candidates`, `source=live retry=true`) - and was dropped the same way. `9c85be4` also
   retries another CM inside one attempt, which a two-candidate loopback test pins.
2. **A freshly minted token refused with `result=Some(5)` nineteen seconds later** - and still refused after
   twelve minutes of no live session, which retired the "the session has not been released yet" reading. The
   on-device `credential_roundtrip match=true` proved the app's store returns the token byte for byte, and the
   live harness (`session-abi-restore-token`, added here) showed Steam *answers* a token it refuses - a synthetic
   JWT of 41, 230, 723 or 1990 bytes got `result=Some(5)` over both Steam3/TCP and WebSocket, never a closed
   connection. The one field that differed between the logon that authenticates and the restore that did not was
   the common header's SteamID, which `0546e2c` now always sets (`0.1.30`, lib `f3c73736`). Two cold starts then
   restored without any password (`phase_signed_in`, `credential_roundtrip match=true unchanged=true`).
3. **`invalid download plan: chunk layout is not contiguous`** (`0.1.31`, `a9f88b6`). The decode preflight
   accepts a file whose chunks are listed in another order and says so in its own comment
   (`sc-depot/src/lib.rs:1008-1011`); the plan alone still required array order. Coverage is now checked the way
   the preflight checks it, and the listing order is only the fetch sequence.
4. **`content corrupted: encoded size is 46356, expected 46416`** (`0.1.32`, `6519021`). The engine decodes what a
   source hands it - `ChunkSource` is documented as "a source of encoded payloads" - but the composed factory
   handed it a `DecodingCdnSource`, which returns decoded bytes because `sc_stream::ChunkReader` is documented as
   "a source of decoded bytes". `EncodedCdnSource` is the download half of that split, and the adapter that let
   the two be crossed is gone.
5. **`content corrupted: decoded size is 46416, expected 46356`** (`0.1.33`, `7995c24`). `decode_chunk_auto`
   decrypts before it sniffs compression, so an undecrypted payload matches no magic and falls through to the
   stored path. The depot key is a field on `DownloadRequest` with a builder that nothing called: every composed
   download ran with `decode_key: None`.
6. **`download committed 108 of 886 files before publication stopped: storage path is unsafe`** (`0.1.34`,
   `fb3043d`). A real manifest states one entry per directory beside one per file (`EDepotFileFlag::Directory`,
   64); the run published every entry, so the directory's own entry met the directory its files had already
   created. The reference filters exactly these entries (`SteamContentDownloader.kt:393,412,432,501`), and so
   does this SDK's own file-list selection (`SteamContentSdkVideoFileSelection.kt:18`) - only the download engine
   did not. A unit test reproduces the device failure as
   `PartialCommit { published_files: 2, total_files: 3, file_index: 2, cause: UnsafePath }` when the filter is
   removed, and `PartialCommit` now names that index because "storage path is unsafe" without one cannot say
   which of 886 entries met the conflict.

Revision trail for this leg: AAR `0.1.29` through `0.1.34` (publish hashes `a5b54b1a`, `24f4fc01`, `18b7fa01`,
`a1977463`, `9813f971`, `27269465`), application pins `35a6127`, `143c82f`, `b80e71d`, `de659dc`, `52ed862`,
`bd8a2cb`, plus the diagnostics `8d23de4` and `61655ae` and the logon pairing `2acb280`.

**What this does not yet claim.** The three temporary `wallhub.useSdk*` flags are still in `gradle.properties`;
the Workshop *reads* still resolve to kSteam in the graph, so `SteamContentSdkWorkshopRepository` remains
unbound; the range-stream arm has not been read on the device; and the kSteam deletion rows stand as the
checklist records them.

## CD5: The Review Batch, The Voted Ordinal, And The Old Backend Deleted (2026-09-25)

Three pieces of work close the migration's own side of the goal. They are recorded together because they share
one build: the SDK's `0.1.35` AAR and application HEAD `6347a30`.

### The code review's findings, acted on (`7e1ed55`)

Eleven findings were checked against the code; ten were confirmed and are fixed, and one was partly wrong (the
typed error enums *were* instantiated as receivers, they were simply never returned). The two that were real
defects rather than hygiene:

* `resolve_content_target_with_manifest` held both the client lock and the operation guard across the CDN
  manifest fetch, so a host-scheduled heartbeat - which takes both - could not run while a slow node walk was in
  progress. Every CM call now finishes first, both guards are dropped before the data plane, and the session
  state is re-read afterwards so a logout during the fetch fails the resolution.
* `record_candidate_failure` excluded a failed HTTPS candidate only from the current `attempted` array, while
  `failures` persists per candidate for selection - so the next request preferred the plain-HTTP sibling of the
  authority whose TLS had just failed, which is the downgrade the same-host rule exists to prevent. The client
  now remembers those authorities for its lifetime and never selects their plaintext form.

The rest: a cancelled run reported `Completed` (the result now carries the run's own outcome and the manager
publishes exactly one terminal event); the provider and the manager both published `TaskCreated` and the terminal
event (the manager owns them now, with a test asserting one of each and the terminal event last); every
permanent CDN failure was retried under both reader ceilings (`CdnError::is_transient` now separates them, and
`DownloadError::SourcePermanent` carries the rest); `sc_stream_read` held the stream state mutex across the
network read while cancel needed the same lock (cancel and close now set lock-free flags that a read observes
before and after its work); the loopback refusal accepted `127.1`, `2130706433`, and `0x7f000001`, each of which
libc resolves to `127.0.0.1` (verified locally with `ToSocketAddrs`; every all-numeric spelling is refused and
directory-derived candidates apply a public-address policy while configured proxies and diagnostic pins stay
exempt); the `User-Agent` override was written into the request head verbatim (now validated where the policy
enters); the two entry points read the same directory record differently (`sc_cdn::ContentServerRecord` and
`eligible_content_server_indices` own the rules and both readers ask them); and `ManifestFilesError` (unused) is
deleted while `ContentStreamError` stops being exported. The response copy chain is documented with its bound
rather than rewritten, because a measurement should precede that change.

### The VOTED personal list, appended (`e65800d`, ABI minor 20)

The Android product's Library has a Voted collection that the old path served with
`GetUserFiles(type = "myvotes")`, and the SDK's vocabulary stopped at PUBLISHED/SUBSCRIBED/FAVORITED - so
repointing the product at the SDK would have answered that collection with an empty page. The owner-approved
schema route already names `myvotes` beside the other three selectors
(`docs/schema-review-request-workshop.md` §Path A and §"Decision recorded"), so this adds no schema path, lock
entry, or string the owner has not seen: `PublishedFileUserFilesType::Voted`, `PersonalList::Voted`,
`workshop_personal_list::VOTED = 4`, `WorkshopPersonalList.VOTED = 4`, `SC_WORKSHOP_PERSONAL_VOTED = 4`, and the
Node binding's constant, all appended so the three earlier ordinals keep their meaning (ADR 0024).

Running the full sweep for the first time in this campaign also exposed two checks that had been red before this
change and that `check.sh` does not cover, so they are fixed in the same commit: the http-fault Rust client did
not compile (the review batch's `must_be_public` field was missing from its `HttpRequest`, and it talks to a
loopback fault server, so it opts out of the public-address policy explicitly), and the Node binding's frozen
ordinal test still froze the pre-ADR-0033 spaces (`WORKSHOP_ITEM_FIELDS` 16 of 17 rows, `WORKSHOP_SORTS` 6 of 9,
`WORKSHOP_OPERATIONS` 8 of 9 bits). `./scripts/check-all.sh` now reports **15 pass, 1 pass with an environment
skip inside, 1 skipped for the environment, 0 failed**.

### The application owns its texture encoder and has deleted both old backends (`5c5641c`, `6347a30`)

ETC2 compression left the removed depot core for an app-owned native module (`app/src/main/cpp`, built by
`scripts/build-etc2.sh` through the NDK clang toolchain, which is what every Android artifact here already uses -
the build worker's SDK has no CMake package). The move is proven byte for byte before the old bridge was deleted:
10 sizes x 5 patterns from 4x4 to 2048x256, old bridge versus new module, 50/50 identical under ASan/UBSan, with
the first run catching a real bug in the new core (the output buffer was sized in blocks instead of bytes). Each
built library exports exactly one symbol, `Java_com_wallhub_prototype_mpkg_Etc2Compressor_nativeCompressRgba` -
the name `javac -h` derives for the shape-equivalent class - and depends only on libc/libm/libdl with libc++
linked statically.

Then the arms went: five kSteam Kotlin files, `wallhub-rust` with its build step, every adapter and router that
chose between them, and the three temporary `wallhub.useSdk*` flags. The diff is 390 insertions against 17262
deletions. Two things made it safe rather than hopeful: the declarations surviving code still needed were
re-homed first (`SteamContentTransfer.kt` and `SteamContentDownloader.kt` also held the app's download vocabulary
- `SteamDownloadModels.kt`, `DownloadDiskReservations.kt`, `WorkshopStaging.kt`, `WorkshopCommentInput.kt`), and
the keep set was computed as the transitive closure of what surviving main code references, not read off by
hand. Dead code the deletion exposed went with it (`HybridDepotDownloader`, `SteamProtocolClient`, the session
router, `CdnServer`/`parseDepotManifest`, `SteamStreamAdaptivePolicy`, `SteamDownloadCheckpoint`, and the
kSteam-only tests). A dangling-reference scan over every declaration the deleted files defined now reports only
two matches, and both are files that declare their own same-named constant.

**The arm-A baseline was recorded on the device before the deletion**, because the installed APK was still the
kSteam Workshop arm: profile counts subscriptions 1 / favorites 239 / votes 0 for account `adgjl1182`, the
subscriptions list (one item, "Lost Valley 2 | northway."), the first six favorites with their like/favorite
counts and sizes, item `3799142774`'s detail with 47 comments and the two newest comments, and - a finding worth
keeping - the **Voted list failing outright** on the old path with "无法读取个人资料库", retry included. The SDK arm
answering the real `myvotes` list can therefore only improve that collection.

**What is not yet claimed.** The application's Kotlin compile has never been run in this container (no Gradle
cache, and the Android repository forbids running Gradle on this host), so the first compiler this change meets
is the build worker. The device parity readings for the SDK-served Workshop reads are pending, and so is the
VOTED ordinal's own device reading; those are the next two steps, and the checklist records them as open rows
rather than as done.

### CD5a: The Arm-B Device Readings, And The Gaps They Found (2026-09-25)

The deleted-backend build was installed on the device (`214dace`, then `56ad037` with the fix below; worker APK
`20260925T065921Z-190919415` against AAR `0.1.35`), and the same surfaces arm A had been read on were read again.
The Kotlin compile ran for the first time in this campaign and found three separate defects, all fixed:

1. **Two re-homed helpers were missed** (`fc7dd9f`, `327db7b`): `String.videoFileExtension()` and
   `java.io.InputStream.readBytesBounded(...)`. The analysis that computed which declarations the deleted files
   had to hand over matched only `fun <name>(...)` with a non-greedy receiver, so a receiver-prefixed function
   was either invisible or recorded under the wrong name (`java.io.InputStream.readBytesBounded` was read as a
   function called `io`). With the receiver made greedy and extensions, extension properties and typealiases
   included, the deleted set yields exactly those two and nothing else.
2. **A shared constant and a dead Wire file** (`214dace`): `WALLPAPER_ENGINE_APP_ID` had been defined once per
   *package* by the deleted files, so same-package references resolved without an import; the scan only asked
   whether some surviving file defined the name, which it did - in another package. It now lives in
   `core/model/WorkshopModels.kt`. `data/steam/wire/DepotProtos.kt` produced ~170 of the 175 diagnostics: a
   hand-written Wire adapter set with no callers left, which had compiled only because `com.squareup.wire`
   arrived transitively through kSteam.
3. **The Workshop reads used the sessionless engine** (`56ad037`). The first device run answered 0
   subscriptions / 0 favourites / 0 votes and no playtime, where the old path had answered 1 / 239 / 0 and 1486
   hours. The adapter held the *application-wide* engine, whose `currentSession()` is null because the
   signed-in session lives on the session-domain engine, so every account read took the "unavailable" path and
   answered the empty page. Injecting `@SteamSessionSdkEngine` fixed it; the two engines are `@Singleton`
   instances of the same class, so only the qualifier distinguishes them.

**The readings after the fix** (arm A = the installed kSteam build, arm B = this build):

| Surface | Arm A | Arm B |
| --- | --- | --- |
| Cold-start session restore | `credential_roundtrip match=true` -> `phase_signed_in` | same lines, `credential_load present=true` |
| Profile counts (`AccountWorkshopRepository`) | 1 subscriptions / 239 favourites / 0 votes | **1 / 239 / 0** |
| Playtime (`SteamPlaytimeRepository`) | 1486 hours | **1486 hours** |
| Subscriptions list | one item, "Lost Valley 2 \| northway." 20.4 MB | same item, size shows "— MB" |
| Favourites list | first six items with sizes and type badges | first five identical, sizes "— MB", badges all generic |
| Voted list (`myvotes`) | **error**: "无法读取个人资料库" | empty state ("没有符合条件的投票项目") - the ordinal is served |
| Detail + comments, community source | 47 comments on item 3799142774 | 25 and 58 comments on two other items, counts shown |
| Detail, CM source | not read | resolved (title, description, author, id); the comments tab shows **no count** |
| Depot-backed playback (Range arm) | not read | **not read** |

**What the readings do not yet claim.** Four differences are open, and three of them are SDK-side:

* a personal-list row reports no file size and no content type, so a Library row shows "— MB" and a generic
  badge where the old path showed both (`workshop.rs` keeps `FILE_SIZE` and the content type details-only for
  page rows);
* the search request sets none of the `return_*` flags the old path set (`return_previews`,
  `return_short_description`, `return_vote_data`, `return_tags`, `return_metadata`), so a CM-source browse can
  come back with only item ids when the application has no cached enrichment - observed once on the Home grid;
* the comment count the community path puts in the tab label is not part of the CM detail read;
* the Range arm itself was not exercised: streaming is triggered from the Library's play affordance, and this
  session did not reach it.

One observation is recorded without a diagnosis: immediately after the Workshop data source was switched on a
running process, the account reads answered 0/0/0 once; a cold start with the new source restored them, and a
deliberate repeat (cold start, read before and after a CM browse) kept them at 1/239/0. The Library screen's
rating filter was also left with one value selected by this session's taps, which is what makes that list show
"没有符合条件的收藏" until it is cleared by hand (`恢复默认` then `应用筛选`) - it is a UI state, not a read
failure.

### CD5b: The Second Device Run, And Why One Badge Would Not Appear (2026-09-25)

AAR `0.1.36` (from `52dc3e4`) plus application `a1fc472` were installed and the same surfaces read again.

**Fixed and read back on the device.** The page-row metadata gap is closed: the favourites grid now shows
`621.3 MB`, `15.9 MB`, `26.4 MB`, `42.8 MB`, `1.3 MB` for the same six items arm A showed those exact numbers
for, and a page diagnostic (one line per non-empty page, added for this reading) names where they come from:
`workshop page rows=16 collection=FAVORITES first-id=2905017768 first-type=UNKNOWN first-size=651461388
first-tags=[]`. 651,461,388 bytes is 621.3 MB, so the size is the service's, not the application's own
enrichment. The SDK's search rows also type correctly in CM mode - the Home grid shows `场景`/`视频` badges -
which is the content-type/tag reading working where the request carries an App.

**Found: the ABI cannot scope a personal read to an App, and the service then omits the tags.** The same
diagnostic line shows `first-tags=[]` for a favourites page, so no row can be typed from its own tags - and the
Android Library gates its video play action on that type, which is the last thing standing between the Range
arm and a device reading. The cause is structural, not a mapping bug:

* `SessionWorkshopProvider::personal_items` passes `app_id_for(&query.filter)`, and the ABI's
  `ScWorkshopPersonalRequest` carries no app id at all, so the personal read goes out with `app_id = 0`.
* The search path is the opposite: the application sets the App on its browse query, the provider forwards it,
  and those rows do carry tags - which is exactly why the Home grid types and the Library grid does not.
* The old Android path sent `appid = 431960` on `GetUserFiles`, which is where its `Video`/`Scene` tags came
  from and what its type mapping read.

Closing it is an ABI addition (an app id on the personal-items request, ABI minor 22), then the application
passes the Wallpaper Engine App id and the tags arrive. It is worth doing for correctness as well as for
parity: an unscoped personal read is not asking for the App's items, it is asking for the account's.

### CD5c: One Root Cause Behind Both Remaining Failures (2026-09-25)

The CM-source detail read failed again on the same build that had served it once before
("Steam CM did not return this Workshop item", item `3792056955`, while item `3807553861` had resolved
earlier). Reading the two paths side by side with the old Android path settles both this and the tag-less
personal page:

| Read | This SDK sends | The removed Android path sent |
| --- | --- | --- |
| `GetDetails` (one item) | `published_file_details(None, ...)` - `workshop_session.rs:663` | `appid = 431960` |
| `GetUserFiles` (personal list) | `app_id_for(&query.filter)`, and the ABI's `ScWorkshopPersonalRequest` has no app-id field, so `0` | `appid = 431960` |

Neither read is scoped to an App, and the service's answers show it: a personal page arrives with
`first-tags=[]` (so no row can be typed, and the Library's video play action - gated on the type - never
appears), and a details read can come back without the item at all. The search path, which the application
*does* scope through its browse query, is the one that carries tags and types, which is exactly why the CM Home
grid types correctly while the Library grid and the CM detail do not.

So the last two device surfaces need one ABI change rather than two: an app id on the details request and on
the personal-items request (ABI minor 22, both additive), the application passing the Wallpaper Engine App id
at those two call sites, and then - with tags on a personal row - the Library's play action finally reaches the
Range arm for a reading.

What this round did settle on the device: the page-row size (621.3 MB / 20.4 MB read back exactly, from the
service rather than from the application's own cache), the CM Home grid's types, the session and profile
readings (1/239/0 and 1486 hours), and the Voted collection's empty-but-served state.

### CD5d: The App Scope, Landed (2026-09-25, ABI minor 22)

The one ABI change CD5b and CD5c named is implemented, and both halves are additive, so nothing a caller
already asks changes meaning:

* `sc_workshop_details_in_app(engine, item_id, app_id, out_result)` resolves one item with the App named. It
  shares its body with `sc_workshop_details` - `workshop_details_into` - so both answer the same handle, the
  same field ordinals, and the same refusals; the only difference is whether the request names an App. A zero
  App is a caller error rather than a silent fallback, because the unscoped question already has its own symbol.
* The personal request's spare word is now the App: `ScWorkshopPersonalRequest.app_id` at the same offset
  `reserved2` held, so the struct's size and every offset are unchanged and a caller that leaves it zero asks
  exactly what it asked before. `personal_query` maps a non-zero value to `WorkshopFilter.app_id`, which is the
  filter the seam already forwarded for search.
* The core grew the same seam: `WorkshopProvider::details_in_app` (defaulting to `details` for a provider with no
  App notion), `WorkshopClient::details_in_app` over a shared `details_with`, and the `sc-content` facade. The
  Kotlin binding names the App on both reads (`WorkshopDetailsRequest.appId`, `WorkshopPersonalRequest.appId`),
  the JNI shim maps them to the two C entry points, and the Android adapter passes
  `WALLPAPER_ENGINE_APP_ID` at all five call sites - four details reads and the personal page.

Offline evidence, and the readings it comes from:

* `sc-content::workshop_session::tests::a_scoped_details_read_names_the_app_and_the_unscoped_one_names_none`
  records the App each read asked the source for and pins `[None, Some(431_960)]`, so the unscoped call is
  shown to stay unscoped rather than merely claimed to.
* `sc-content-ffi::workshop::tests::details_in_app_carries_the_app_through_to_the_provider` reads the App back
  out of the result handle the scoped call produced, so the argument is shown to arrive rather than assumed;
  the same test's unscoped half still reports the provider's own App.
* `sc-content-ffi::workshop::tests::details_validates_its_arguments` now covers the scoped entry point's null
  output, zero item, zero App, and unknown handle; `a_personal_request_maps_its_app_field_to_the_filter` pins
  zero to `None` and `431_960` to `Some(AppId::new(431_960))`.
* C conformance covers the new symbol and the unchanged struct layout:
  `test-sources/native/abi/public-symbols.txt` gained `sc_workshop_details_in_app` (81 exports) and
  `abi_layout.c`'s size/offset asserts for the personal struct still hold under the rename - verified by
  `./scripts/check-abi.sh`, which also compares the shared and static symbol sets against that allowlist.

Not yet read on the device: whether the scoped personal page now carries tags (and the Library's video play
action), whether the CM detail read is now stable, and the Range arm itself. Those are the next device round.

### CD5e: The Tag Field Was Never Decoded (2026-09-25, AAR 0.1.38)

The App-scoped personal read reached the device (`AAR 0.1.37` + application `facccbb`) and the tags were
**still** empty: `workshop page rows=16 collection=FAVORITES first-id=2905017768 first-type=UNKNOWN
first-size=651461388 first-tags=[]`. So the App scope was necessary but not sufficient, and the tag-less page
has a second, independent cause - one that has been in the SDK since the published-file codec was written.

`PublishedFileDetails.tags` is **field 52, a repeated record**, not a repeated string. The locked schema
closure says so:

* `target/schema-inputs/SteamTracking-Protobufs/5f5b3a1.../steam/steammessages_publishedfile.steamclient.proto`:
  `repeated .PublishedFileDetails.Tag tags = 52;` with `message Tag { optional string tag = 1; optional bool
  adminonly = 2; optional string display_name = 3; }`;
* the removed Android path read it the same way - `UnifiedWorkshopBrowse.kt` (at `6347a30^`) mapped
  `tags.mapNotNull { tag -> tag.tag }`, i.e. a record with its own text field, against the live service.

The SDK's codec read field 52 with `read_string`, so each element was the record's own bytes - for
`Tag { tag: "Scene" }` that is `\n\u{5}Scene`. `read_string` is a wire-type and UTF-8 check, so nothing failed
there; the value travelled on and `WorkshopTag::new` refused it, because it rejects any control character. One
refused entry makes the whole tag field `Unknown` by decision, so every tag list arrived empty while the
service had sent it.

The reading that had already recorded this without naming it: the live harness prints
`SC_WORKSHOP_FACADE item_id=1513497429 ... tags_present=false` (progress.md, "The published-file service
answers"), for a `GetDetails` that asked `include_tags = true`. The fix is one record type:

* `sc-proto` gains `PublishedFileTag` (`PublishedFileDetails.Tag`, text at field 1) and `tags` becomes
  `Vec<PublishedFileTag>`, encoded and decoded as a nested message through the generated
  `published_file_details_tag` constants;
* `sc-content`'s `tags()` reads each record's own text; a record without one is refused exactly as an
  unusable text is, so the whole-list rule is unchanged;
* `sc-proto::tests::a_tag_travels_as_its_own_record_and_carries_its_text` pins the wire form itself - field 52
  key `0xa2 0x03`, length, then field 1 - rather than this codec's own output, and
  `field_numbers_come_from_the_generated_descriptor_table` now also pins `details::TAGS = 52` and
  `details_tag::{TAG, ADMINONLY, DISPLAY_NAME} = {1, 2, 3}`.

No ABI change: no signature, ordinal, or struct moved, so the ABI minor stays 22 and the preview AAR becomes
0.1.38. What this should restore on the device: a personal row's own tags (and with them the Library badge and
the video play action that gates the Range arm), and the same tags on a search row.

Still open, and now with a way to see it: the CM detail read answered "Steam CM did not return this Workshop
item" again on this build. That path is a record-level absence or refusal, not a tag decode, so the next
reading names the SDK's own typed failure - the adapter now logs the message it used to swallow.

### CD5f: The Tag Fix Landed, And The Range Arm Was Reached (2026-09-25, AAR 0.1.38)

`AAR 0.1.38` (from `5f2dc5e`, the tag-record fix) + application `32d3fa9` were installed and every surface read
again. The whole board changed, and two readings went the other way.

**Fixed and read back on the device.**

* The personal lists carry their own tags and types now. The page diagnostic reads
  `workshop page rows=16 collection=FAVORITES first-id=2905017768 first-type=WEB first-size=651461388
  first-tag-count=8 first-content-type=0 first-tags=[Web, Anime, Wallpaper, Audio responsive, Customizable,
  Dynamic resolution, Approved, Everyone]` and `collection=SUBSCRIPTIONS ... first-type=SCENE ... first-tags=[Scene,
  Landscape, Wallpaper, Audio responsive, Customizable, 3840 x 2160, Everyone, Approved]`. Every Library card
  shows a real badge (网站 / 场景 / 视频) where arm A showed types and arm B showed only 壁纸.
* The CM detail read resolves again: item `3723118336` opened with its title, preview, 简介 and author. The
  earlier "Steam CM did not return this Workshop item" was the tag decode: a details response whose item carried
  tags decoded them into control-character strings, so the read failed for exactly the items that had tags - which
  is why it looked intermittent.
* `first-content-type=0` on both rows: the service states no file type for this account's personal rows, so the
  Library type comes from the tags alone. The ordinal fallback the adapter carries is inert for these items.

**The Range arm is served by the SDK, and then fails inside the SDK.** The Library's video play action now
appears (it needs the type), and tapping it reaches the SDK's range path:

```text
I/SteamVideoStream: playback served by=steam-content-sdk app=431960 depot=431960
```

That line is logged after `resolveWorkshop` and `manifestFiles` both succeeded, so the item resolved to its App,
depot, and manifest and the manifest listed a streamable file. The stream open then failed, and the retry failed
at a different stage:

| Attempt | Reading |
| --- | --- |
| first | `depot_access_denied: content resolution failed at manifest_request_code` |
| retry | `content resolution failed at workshop_details` |

Two SDK-side causes are visible in the code, and the readings above name the stages that produce them:

1. **The resolution chain still reads details unscoped.** `resolve_workshop_content` calls
   `self.workshop().details(item)` (`crates/sc-content/src/lib.rs:2216`), so the chain that learns the item's App
   asks the same unscoped question CD5c named. Fixing the app's detail page (`sc_workshop_details_in_app`) did not
   touch it, and that is the stage the retry died at.
2. **Nothing on the resolution path is reusable.** `open_content_range_stream` resolves the App/depot identity
   with the same `ContentResolver` the caller just used (`crates/sc-content-ffi/src/lib.rs:1776`,
   `session_download.rs:59`), and that resolver holds no cache, so the range open asks for a manifest request code
   again. The first attempt's stage is exactly that call. Whether the service declined the second code because of
   its own pacing is **not** established here - the reading is the stage, the empty-code characterisation
   (`async_client.rs:1802` filters a zero code into `InvalidManifestRequestCode`), and the timing.

**A reading that was wrong before, and the line that shows it.** The adapter now logs the typed failure it used to
swallow, and the third personal read fails:

```text
W/WallHubSdkWorkshop: workshop read unavailable: invalid_input: the request was refused before it was sent
```

That is the Voted collection (its count stays 0). CD5a recorded the Voted list as "served but empty"; an empty
contract answer cannot distinguish a failed read from an empty list, and with the failure visible it was a failed
read all along. The selector and the ordinal are still the ones the owner-approved schema route names, so this is
a read to fix, not a mapping to change.

**Two observations about the environment.** The playback path needs the "SteamKit 在线分块播放" toggle, which
defaults to off and was turned on for this reading (its label still names SteamKit although the implementation is
the SDK's - a user-visible string to rename). And the first resolution took about two minutes
(`content session reused=true` at 16:58:51 to `playback served` at 17:00:53), which is slower than the same
item's download path was.

### CD5g: The Range Arm, Read On The Device (2026-09-25, AAR 0.1.41)

`AAR 0.1.41` (from `0d6644c`) + application `28e9279`, cold start, Library → a video row → the play affordance:

```text
I/WallHubSteamSession: content session reused=true
I/SteamVideoStream:   playback served by=steam-content-sdk app=431960 depot=431960
I/ExoPlayerImpl:      Init cbf3c84 [AndroidXMedia3/1.10.1]
I/DMCodecAdapterFactory: Creating an asynchronous MediaCodec adapter for track type video
I/MediaCodec:         [OMX.qcom.video.decoder.avc] setting surface generation to 19581953
```

and the player's own controls read `00:15 / 00:30` with the decoded frame on screen. A seek (the progress bar
to near the end, `00:` past 25 s) advanced the picture and kept playing, and leaving the screen produced no SDK
error line, so the stream is released rather than abandoned. Start, seek, and cancel are read; a rebuffer was
not forced, so that half of the row's parity reading is not claimed.

**Everything the four readings in between exposed.** The arm only reached that line after four SDK defects,
each found by the stage the previous build named - which is why the diagnostics were as much the work as the
fixes:

| Build | The reading | The defect |
| --- | --- | --- |
| 0.1.38 | `first-tags=[]` on every personal row, and `Steam CM did not return this Workshop item` for any item that had tags | `PublishedFileDetails.tags` (field 52) is a repeated record; the codec read it as a string, so every tag was a record's bytes and the tag validator dropped the whole list (§CD5e) |
| 0.1.39 | `content resolution failed at workshop_details` | the resolution chain read its details unscoped (`resolve_workshop_content`); the request's spare word is now `app_id` |
| 0.1.39 | `content resolution failed at manifest_request_code` on the first attempt | three resolutions of one identity per playback, each asking for its own Manifest Request Code; `CachedResolver` now reuses one answer per identity |
| 0.1.40 | `the range stream could not serve that read` | `RangeStream::with_config` required a file's chunks in *listing* order where a live manifest sends a rotation - the same shape `a9f88b6` fixed for the downloads plan |
| 0.1.41 | the same line, after the stream opened | the range plane was handed the factory that opens the **encoded** source the download engine wants, while a streaming reader validates each chunk against the manifest's checksum, which covers the decoded payload |

Two of those were only visible because a flattened message was given its inner text: the stream-open mapping
now keeps the factory's or the stream's own words, and the stream-read mapping keeps the reader's, so a
manifest shape, a decode, and a CDN refusal no longer read the same on the device.

**Still open, and not part of this row.** The Voted collection's read fails with
`invalid_input: the request was refused before it was sent` (§CD5f) - a locally refused call whose precondition
the taxonomy does not name, so a live probe of the `myvotes` selector is what would settle it. The stream's
cache is bounded to 4 identities and 300 seconds by decision; a host that plays many items in a long session
re-resolves after that window, which is the behaviour an un-cached resolver had all along.

### CD5h: The Session Wait Did Not Fix It, So The Guard Must Be Named (2026-09-26)

`AAR 0.1.45` + application `e618db9` were installed and the home screen read on a cold start:

```text
W/WallHubSdkWorkshop: workshop read unavailable: invalid_input: the request was refused before it was sent
W/WallHubHome: home load failed stage=browse error=Failed to establish a Steam CM WebSocket session
```

That refuses the session-race hypothesis the wait was built on: `SteamContentSdkWorkshopRepository` now waits up
to five seconds for the engine's session to report a signed-in account before it sends the read
(`05c52b3`), and the read is still refused *before it is sent*. So the refusal is a different local guard, and
the message `the request was refused before it was sent` - the seam's mapping of
`AccountContentProbeCause::Protocol` - cannot say which.

The two guards that produce it are known and few: the session not being `Authenticated`, a search window outside
the paging bounds, and a zero account or App identity. The next step is therefore a *diagnostic*, not another
guess: give each of those its own probe cause and its own message in `workshop_error`, so one device line names
the precondition. The Voted collection's refusal carries the same message, so that one change settles both.

What this reading also shows: the app-side diagnosis is working as intended (`WallHubHome` names its stage, and
the repository names the SDK's own text), so the next refusal will be readable rather than generic.

### CD5i: The Named Guards Shipped (`AAR 0.1.47`, 2026-09-26)

`6ead0eb` gives each local published-file precondition its own probe cause -
`LocalSessionNotReady`, `LocalBoundsRejected`, `LocalIdentityMissing`,
`LocalUserFilesRequestRefused`, and the `UnenumeratedClientRefusal` fallback - and maps
`InvalidUserFilesRequest` too, so the next device line names the guard instead of the generic
`the request was refused before it was sent` (`crates/sc-content/src/account_session.rs`,
`crates/sc-content/src/workshop_session.rs`).

The worker built and published it: `SC_WIN_SDK_AAR_PUBLISH=OK version=0.1.47
sha256=1d43401ad58846fe76720038346ba75a36f3bb7b333b69c4128caa23544219c8`, with
`SC_WIN_ABI_LAYOUT=OK`, `SC_WIN_ABI_SYMBOLS=OK count=81`, `SC_WIN_PARTIAL=none`, `SC_WIN_RESULT=OK`.

The app pinned it (`4054275`) and the release APK's own `lib/arm64-v8a/libsc_content_ffi.so` hashes to the
same `d8f5c657ac2f527fdf0efcc4241987a07af518e8f28b95b00db2eca16f68875b` as the AAR's copy, so the installed
build really carries this ABI. Cold start on the device reads `phase_signed_in` and
`workshop page rows=30 of 30 collection=public`, with the profile reads chunked at 16 and 12 accounts.
The Voted read still needs one navigation of 我的 -> 我的投票 to name its class.

### CD5j: The Voted Request Shape Is Correct, So The Refusal Is Not The List (2026-09-26)

Before reading the device line the named guards were built for, the Voted arm was pinned locally: the
multi-list provider test covered Published, Subscribed, and Favorited but **not** Voted - the one list the
device refused. `a_voted_read_asks_for_myvotes_with_the_products_own_window`
(`crates/sc-content/src/workshop_session.rs`) now drives `PersonalList::Voted` with the profile screen's own
window (offset 0, limit 1) and asserts what reaches the source: `selector=PublishedFileUserFilesType::Voted`,
`page=1`, `num_per_page=1`, and the signed-in account.

It passes, and the full sweep is green (15 pass, 1 pass with an environment skip inside, 1 skipped for the
environment, 0 failed). Three facts follow, all read rather than assumed:

- The FFI accepts every defined personal ordinal including VOTED (`workshop.rs`, the
  `personal_items_validates_its_request_and_output` loop), so the ordinal is not refused at the boundary.
- The engine's user-files path maps Voted to the `myvotes` selector unconditionally
  (`workshop_session.rs:917`) and its only list-independent guards are the session state, a zero account, the
  page-boundary rule, and the client's own zero-page check (`account_session.rs:2759`, `:2762`, `:2765`;
  `async_client.rs:2111`).
- The app's windows are page 1 / one row (profile counts, `ProfileScreen.kt:72-74`) and page 1 / the Library
  page size (`LibraryScreen.kt:762`), both `offset % limit == 0`, so the bounds rule admits them.

Nothing in the SDK or the adapter refuses Voted *because it is Voted*. The earlier reading - subscriptions and
favourites answered, Voted refused, three identical sequential reads - is therefore a state problem at that
moment, not a request-shape problem. That is exactly what the five named causes are for; the device line will
say which one, and a retry would be a guess until it does. The profile screen's own `runCatching{}.getOrDefault(0)`
(`ProfileScreen.kt:74`) stays untouched for the same reason.

### CD5k: The Named Causes Never Reached The Device - The Adapter Flattened Them (2026-09-26)

Opening 我的 on the installed `0.1.47` build produced **four** refusals in one 200 ms window, all still the
old sentence:

```text
09-26 22:56:52.065 W/WallhubSdkWorkshop: workshop read unavailable: invalid_input: the request was refused before it was sent
09-26 22:56:52.186 W/WallhubSdkWorkshop: workshop read unavailable: invalid_input: the request was refused before it was sent
09-26 22:56:52.214 W/WallhubSdkWorkshop: workshop read unavailable: invalid_input: the request was refused before it was sent
09-26 22:56:52.241 W/WallhubSdkWorkshop: workshop read unavailable: invalid_input: the request was refused before it was sent
```

Four is exactly what that screen reads: the three collection counts (`myvotes`, `mysubscriptions`,
`myfavorites`) and the app-playtime read, which is the same `GetUserFiles` arm with the `myfiles` selector.
The screen showed `0 / 0 / 0` and `--`.

**The cause was one adapter.** The engine's session-backed Workshop facade is built from
`SessionPublishedFileSource` over `Arc<dyn SessionProvider>` (`lib.rs:2065`), and that seam's vocabulary has no
word for the typed causes: `read_published_file_user_files` produces `LocalSessionNotReady` /
`LocalBoundsRejected` / `LocalIdentityMissing` (`account_session.rs:2759`, `:2762`, `:2765`), but the provider
trait returns `SessionError`, and `session_error_for` collapses everything that is not transport into
`UnsupportedSchema { capability: "published_file_read" }` (`account_session.rs:5110`). The adapter then turns
that back into `AccountContentProbeCause::Protocol` (`workshop_session.rs:234`), which is the one arm that
still prints "the request was refused before it was sent" (`workshop_session.rs:161`). So `6ead0eb` named
refusals nobody could ever read.

**The fix hands the typed seam across.** `with_account_session` has the concrete
`AccountSessionProvider` in hand, which implements `PublishedFileSource` *and* `SessionProvider`, so it now
records both views on the options (`ContentEngineOptions::published_file_source`, `lib.rs:454`), and the
engine's Workshop facade prefers the typed one, falling back to the adapting source only for a host-supplied
session (`lib.rs:2065`). No ABI change: the field is Rust-side only.

`a_session_backed_workshop_read_reports_the_named_local_refusal` pins both halves: with the typed source the
facade reports "the session was not authenticated when the request was sent", and over a session that offers
only the session seam it still reports the flat sentence - the exact behaviour the device showed.

**What this means for the Voted refusal.** It was never the list, the selector, or the window (CD5j proved
those). All four personal reads were refused together, 13 minutes after `phase_signed_in`, by a guard that
never touched the wire, while the public search arm answered normally at 22:43. The next AAR names the guard;
the two candidates the source still permits are a session that had dropped `Authenticated` by then
(`LocalSessionNotReady`) and an absent identity (`LocalIdentityMissing`). Nothing about Voted itself.

### CD5l: Steam Itself Refuses `myvotes`, And Now The Code Says Which (AAR 0.1.48, 2026-09-26)

`0.1.48` put CD5k's fix on the device, and the same screen finally answered:

```text
23:08:00.832 I/WallHubSdkWorkshop: workshop page rows=1 of 1 collection=SUBSCRIPTIONS first-id=3774904326 ...
23:08:01.433 I/WallHubSdkWorkshop: workshop page rows=1 of 1 collection=FAVORITES first-id=2905017768 ...
23:08:02.015 W/WallHubSdkWorkshop: workshop read unavailable: access_denied: the service refused the request
```

So the Voted refusal is **not local at all**. Subscriptions and favourites answer on the same session, moments
apart, and the third read is refused by the service: `access_denied` is the arm that maps
`PicsTokenDenied`, `PicsTokenMissing`, and `RemoteResult` (`workshop_session.rs:193`), and the first two cannot
be it because the two reads before it used the same authenticated unified-message path. Steam answered the
`GetUserFiles` call with a non-OK result. Nothing about the list ordinal, the `myvotes` selector, the page
window, or the session is wrong (CD5j and CD5k proved each), and the earlier `invalid_input: the request was
refused before it was sent` on this screen was the flattened shell of the same event, not its cause.

**What that sentence was missing.** `WorkshopError` carried `code`, a static `summary`, retry advice, and
sanitized context, so three different service refusals - a rate limit, a missing right, an unknown identity -
printed as one sentence and the service's own result number was dropped on the floor. `WorkshopError` now
carries `service_result: Option<i32>` (`crates/sc-workshop/src/error.rs`), the mapping fills it from the probe
error (`workshop_session.rs:199`), and `Display` appends it, so the device line reads
`access_denied: the service refused the request (service result N)` for a service answer and stays unchanged
for a local refusal. `a_service_refusal_keeps_the_result_the_service_sent` pins both, and the sc-workshop
`a_service_refusal_prints_the_code_the_service_sent` pins the sentence. It is a protocol code, not payload or
text, so it is safe to report.

The next build's Voted line names the result, which is what a repair has to be chosen against.

### CD5m: EResult 8 - The Service Has No `myvotes` Selector (AAR 0.1.49, 2026-09-26)

`0.1.49` printed the code, and the answer was not a privacy refusal or a rate limit:

```text
23:18:12.366 I/WallHubSdkWorkshop: workshop page rows=1 of 1 collection=SUBSCRIPTIONS ...
23:18:13.253 I/WallHubSdkWorkshop: workshop page rows=1 of 1 collection=FAVORITES ...
23:18:13.518 W/WallHubSdkWorkshop: workshop read unavailable: access_denied: the service refused the request (service result 8)
```

`EResult 8` is `InvalidParam`: Steam rejects the request's parameters. The three reads differ only in the
`type` string (`mysubscriptions` / `myfavorites` / `myvotes`), the two that answer are accepted, and everything
else - account, App, page, page size, result-field flags - is byte-identical between them. So the refused
parameter is the selector itself.

**This is not a regression of this campaign, and it was never working.** Three independent facts say so:

- The old path used the same string: the pre-deletion `SecureSteamSessionRepository.browseCollection` sent
  `type = normalized.collection.steamListType()` with `steamListType()` = `myvotes`
  (`46e0eb6^:app/src/main/kotlin/com/wallhub/android/data/steam/SecureSteamSessionRuntime.kt:285`), and the
  arm-A device baseline recorded before the deletion has the Voted list failing outright ("无法读取个人资料库")
  and the profile votes count at 0 while subscriptions and favourites answered 1 and 239.
- The vocabulary was never Steam's: the schema review records `myvotes` beside the other three as *the Android
  product's own existing strings* (`docs/schema-review-request-workshop.md` §§"Path A" and "Decision
  recorded"), not as a value read out of the service.
- Steam's own community profile page exposes only two personal tabs for an App's Workshop - `myfiles` and
  `myfavorites` (`https://steamcommunity.com/profiles/<id>/myworkshopfiles/?appid=431960` read anonymously on
  2026-09-26: the only `browseOption` classes are `myfiles` and `myfavorites`, and no section or filter named
  after votes appears anywhere in the page).

The locked published-file schema has no other way to ask the question either: `QueryFiles` carries no
voter/voted filter and `GetUserVoteSummary` answers about item ids the caller already has
(`steam/steammessages_publishedfile.steamclient.profile:669`, `:790`), so there is no RPC in the approved
closure that lists the files an account voted on.

**What this campaign fixed on the way is still real**: the local refusal that the device used to print for this
collection was a flattened message over a working request (CD5k), and the three named local causes plus the
service's own result code are now readable (CD5i, CD5l). The remaining failure is Steam refusing a selector
that does not exist, which no client-side change can repair - the product decision is whether to probe for a
different string or to state the list's unavailability honestly.

### CD5n: The Selector Strings Are Refuted Too, And The Probe Is Gone (2026-09-26)

The owner-approved probe (`0.1.50`, then `0.1.51`) removed the last two hypotheses, one build each:

- **The App scope is not the refused parameter.** An unscoped `GetUserFiles` read for the Voted list - no
  `appid` field at all - was refused with the same `EResult 8`, and the App-scoped read behind it failed the
  same way. `0.1.50`'s device line: `access_denied: the service refused the request (service result 8)`.
- **No spelling of the selector is accepted.** `0.1.51` walked `myvotes`, `voted`, `myvoted`, and
  `myvotedfiles` in order, each with everything else identical, and the service refused every one with
  `EResult 8`; the read then fell through to the product's own selector and reported the same code.

The probe is therefore removed and the tree is back to the plain read: `PublishedFileUserFilesType` has its four
reviewed variants again, `personal_items` sends the one selector, and the temporary source knob and test are
gone. What stays is everything that turned this from an unreadable failure into a verdict - the named local
causes (CD5i), the typed seam that lets them reach the host (CD5k), the service's own result code (CD5l), and
the byte-level proof that the three personal reads differ only in the selector
(`the_three_personal_selectors_differ_in_nothing_but_the_selector`, `crates/sc-proto/src/published_file.rs`).

**Verdict**: within the approved published-file closure there is no request that lists the files an account
voted on. `GetUserFiles` accepts `myfiles`, `myfavorites`, and `mysubscriptions`; every candidate for votes is
`InvalidParam`; `QueryFiles` has no voter filter; `GetUserVoteSummary` only answers about ids the caller already
holds; and Steam's own community page for an App's Workshop has no votes tab. The old backend failed the same
way on the same string, so this collection has never been served by either path.

What the product should show for it is a product decision, not an SDK one: today the profile count and the
Library tab read as 0 / empty because the caller swallows the failure
(`feature/profile/ProfileScreen.kt:74` in the Android repository).

### CD5o: The Favourite State Read Is Wrong On The Device (2026-09-27)

The Android build added a line per interaction read, and two items whose collection membership is known
independently answered:

```text
I/WallHubSdkWorkshop: workshop interaction id=3774904326 subscribed=SUBSCRIBED     favorited=NOT_FAVORITED subscribed-field=1 favorited-field=1
I/WallHubSdkWorkshop: workshop interaction id=2905017768 subscribed=NOT_SUBSCRIBED favorited=NOT_FAVORITED subscribed-field=1 favorited-field=1
```

`favorited-field=1` is the SDK's present-value state, so the SDK did not leave the row `Unknown`: it answered
"not favourited" for item `2905017768`, which the service itself put first on the account's
`type = myfavorites` page. The subscription half is correct in both directions
(`3774904326` is in `mysubscriptions` and reads `SUBSCRIBED`).

`GetAppRelationships` is matched against `FAVORITE_RELATIONSHIP = 1`
(`crates/sc-content/src/workshop_session.rs:793`), a constant inherited from the deleted product code
(`crates/sc-proto/src/published_file_relationship.rs:35`) exactly as `myvotes` was, and the locked schema names
the `relationship` field without enumerating its values
(`steam/steammessages_publishedfile.steamclient.proto:565`). So the detail screen has been reporting
"not favourited" for favourited items, and only the write path's own confirmation ever moved the star.

The next step is a diagnostic rather than a guess: the service's raw `(appid, relationship)` pairs for one
favourited item have to reach the device, since the app cannot see them.

### CD5p: The Favourite Read Is Empty, Not Mismatched (0.1.53, 2026-09-27)

The probe carried the service's own pairs into the item's description, and the favourited item
`2905017768` - the one `GetUserFiles type=myfavorites` puts first - answered:

```text
[rel-probe n=0 mask=0 rels=[] first-app=0]
```

**Zero app relationships.** So the wrong star is not a constant mismatch: `GetAppRelationships` with only a
`publishedfileid` (the request has no App field at all - `steammessages_publishedfile.steamclient.proto:565`)
answers an empty list for an item the service itself lists as favourited, and `details_request` reads that
empty list as "not favourited" (`workshop_session.rs:789`). The subscription half stays correct on the same
items, which is what an `AreFilesInSubscriptionList` answer looks like.

Two candidates remain, and both are cheap to probe: `AreFilesInSubscriptionList` with a *favourites* `listtype`
(the same call that already answers subscriptions correctly with `listtype = 1`; the schema names the field
without enumerating its values, and the deleted path only ever sent 1), or
`GetAppRelationshipsBatched` with `filter_relationship` (`:578`), which exists for exactly this question.

The probe is removed again - it wrote a marker into a user-visible description, which is acceptable for one
diagnostic build and not for a shipped one - and the interaction log on the app side stays, since "the read did
not answer" and "not favourited" must remain distinguishable in a device reading.

### CD5q: `listtype = 2` Is The Favourites List, Verified On Both Items (0.1.54, 2026-09-27)

One line (`list_type: 2` in the subscription-list request) and two known items settled it:

| Item | Its known membership | `listtype = 1` | `listtype = 2` |
| --- | --- | --- | --- |
| `3774904326` | in `mysubscriptions` | `SUBSCRIBED` | `NOT_SUBSCRIBED` |
| `2905017768` | in `myfavorites` | `NOT_SUBSCRIBED` | `SUBSCRIBED` |

So the two lists are named by `listtype` on the *same* call that already answers subscriptions correctly, and
the favourite half does not need `GetAppRelationships` at all - which answers an empty list for a favourited
item (CD5p) and is therefore the wrong question. The probe is restored to
`sc_protocol::SUBSCRIPTION_LIST_TYPE` for the subscription read.

The fix is therefore: restore `1` for the subscription half, read the favourite half with `2`, and carry the
list type through the seam's subscription-state method (an internal trait, two implementations) instead of
hard-coding it in the session. That also retires the unverified `FAVORITE_RELATIONSHIP = 1` constant from the
read path, the same way the Voted selector was retired from the collection.

### CD5r: The Favourite Read Is Fixed And The Favourite Write Is Refused (0.1.55, 2026-09-27)

The fix landed on the device: the item `2905017768`, which the service lists as favourited, now reads

```text
00:31:48 I/WallHubSdkWorkshop: workshop interaction id=2905017768 subscribed=NOT_SUBSCRIBED favorited=FAVORITED subscribed-value=0 favorited-value=1
```

where the same read said `NOT_FAVORITED` before. The detail screen's star is now the account's real state, and
the row stays `Unknown` when the list answers about no item - the two readings a screen cannot tell apart are
now distinguishable in the log.

**The write is a new defect.** Tapping the star asked to remove the favourite, and the service refused:

```text
00:32:02 W/WallHubSdkWorkshop: workshop read unavailable: access_denied: the service refused the request (service result 15)
00:32:02 I/WallHubSdkWorkshop: workshop favorite write id=2905017768 ask=false confirmed=null
```

`EResult 15` is `AccessDenied`. `RemoveAppRelationship` is sent with `publishedfileid` and `relationship`
only, because `async_client.rs` deliberately leaves `appid` unset, and `relationship` is the same inherited
`FAVORITE_RELATIONSHIP = 1` that the read path no longer trusts. The schema carries both fields
(`appid = 2`, `relationship = 3`), so the next probe is the same shape as the two that just answered: send the
App the details read named, and try the relationship values the service actually accepts. The refused write
changed nothing on the account, which is why the favourite list still holds the item.

### CD5s: Relationship 2 Is Refused Too, So The App Field Is What Is Left (0.1.56, 2026-09-27)

The favourite mutation names relationship 2 (the value the favourites *list* uses) in the probe build, and the
service refused the removal with the same answer:

```text
00:38:10 W/WallHubSdkWorkshop: workshop read unavailable: access_denied: the service refused the request (service result 15)
00:38:10 I/WallHubSdkWorkshop: workshop favorite write id=2905017768 ask=false confirmed=null
```

Relationship 1 was refused identically in CD5r, while the read for the same item answered `FAVORITED` moments
before. So the value is not what the service objects to; the remaining difference from a request the service
would accept is the `appid` field (`AddAppRelationship`/`RemoveAppRelationship` carry `appid = 2`,
`relationship = 3`), which this SDK deliberately leaves unset because the seam's interaction request carries no
App. Naming one therefore needs the App to travel to the mutation - a seam and ABI change rather than a
constant - and that is the next step. The probe is reverted to the reviewed relationship value.

### CD5t: The Subscription Write Confirms Both Ways, And The Favourite Write Has A Cheaper Candidate (2026-09-27)

No build was needed for this one: the installed `0.1.56` already carries the write diagnostics, and the bell on
an item the account is subscribed to answered both directions:

```text
00:39:38 I/WallHubSdkWorkshop: workshop subscribe write id=3774904326 ask=false confirmed=false
00:39:52 I/WallHubSdkWorkshop: workshop subscribe write id=3774904326 ask=true  confirmed=true
```

So the mutation half is not broken in general: the unsubscribe was confirmed, the resubscribe was confirmed, and
the account's own state was restored. The favourite write on the same session and the same item family was
refused with `EResult 15` (CD5r, CD5s), which isolates the defect to the favourite's own call.

**And that call now has a cheaper candidate than naming an App.** `Subscribe`/`Unsubscribe` carry
`publishedfileid = 1`, `list_type = 2`, `appid = 3`, `notify_client = 4`
(`steam/steammessages_publishedfile.steamclient.proto:51`), and the subscription write that just confirmed uses
exactly that call with `list_type = 1`. The favourite *read* was proved to be the same
`AreFilesInSubscriptionList` call with `listtype = 2` (CD5q), so the favourite is plausibly a subscription-list
entry of the other type rather than an app relationship at all - in which case the favourite write is
`Subscribe`/`Unsubscribe` with `list_type = 2`, a value the existing mutation path can send without any App
plumbing. That is the next probe, and it is one constant wide.

### CD5u: The Favourite Write Is The Favourites List Type Of The Subscription Mutation (0.1.57, 2026-09-27)

The probe answered with a confirmation, not a refusal:

```text
00:52:12 I/WallHubSdkWorkshop: workshop interaction id=2905017768 subscribed=NOT_SUBSCRIBED favorited=FAVORITED favorited-value=1
00:52:19 I/WallHubSdkWorkshop: workshop favorite write id=2905017768 ask=false confirmed=false
00:52:34 I/WallHubSdkWorkshop: workshop favorite write id=2905017768 ask=true  confirmed=true
```

Both directions confirmed and the account's own state was restored. So the favourite is
`Subscribe`/`Unsubscribe` with `list_type = 2` - the same call and the same vocabulary the *read* uses - and
`AddAppRelationship` / `RemoveAppRelationship` were simply the wrong calls for it, which is why every
relationship value was refused. The probe is promoted to the fix: `published_file_set_favorited` sends the
favourites list type, `PublishedFileSubscribeRequest` carries the field the schema names and the builder never
sent, and the mutation test pins the method names and the value. `FAVORITE_RELATIONSHIP` and the
app-relationship codec are no longer on either side of the favourite path.

That closes ③'s interaction pair on the device: subscription state, favourite state, and both writes are read
correctly, and each write was confirmed in both directions.

### CD5v: The Silent Death Is Not A Missing Heartbeat (2026-09-27)

The device kept failing every Workshop read with `temporarily_unavailable` while the session still reported
`phase_signed_in`, the app was in the foreground, and the WiFi link was validated (RSSI -12). Reading the
keepalive rules that out as the cause: the async client always starts with
`AsyncHeartbeatPolicy::default() = 30 s interval / 90 s timeout` (`async_client.rs:612`, applied at `:852`), and
only `set_heartbeat_policy` replaces it. The FFI's `heartbeat: None` (`lib.rs:484`) and
`heartbeat_policy: None` (`lib.rs:557`) select that default rather than disabling it, because
`with_account_session_from_bootstrap` only overwrites `config.heartbeat_policy` when the *bootstrap* carries one
(`session_bootstrap.rs:281`), which the FFI does not set.

So the client is sending heartbeats and the failure is above them: a read reports the transport failure while
the session state never moves, and neither the in-app retry nor another read re-establishes the connection. The
next thing to read is that path - whether a client close publishes a session-state change the app acts on, and
whether a `temporarily_unavailable` answer (whose own retry advice is `Immediately`) is supposed to rebuild the
session or the client.

### CD5w: CD5v's Premise Was Wrong - The Heartbeats Were Never Sent (2026-09-27, source only, device reading owed)

Reading that path settles it, and it **refutes CD5v**. The async client was not sending heartbeats at all.

Every heartbeat send in the tree is behind `maintain`: `send_heartbeat` is called from the maintenance step
(`crates/sc-content/src/account_session.rs:3830`) and from `AsyncCmClient::poll_heartbeat`
(`crates/sc-protocol/src/async_client.rs:1228-1240`), and the second has **no production caller** - only its own
two tests (`async_client.rs:5939`, `:5972`). `heartbeat_decision()` is likewise only read by those two
(`account_session.rs:3819`, `:3826`; `async_client.rs:1229`). `maintain` itself has no production caller either:
its callers are tests and the Rust live harness (`test-sources/harness/auth-live/src/main.rs:1499`), and the
harness states the design in its own comment - "Heartbeats are host-scheduled by design: nothing ticks inside
the provider, so a host that never calls `maintain` leaves an idle connection to be closed by the peer"
(`main.rs:1418-1423`). So the 30 s / 90 s default policy (`async_client.rs:606-619`) existed and was never
exercised on the device.

The reason the host could not call it is an ABI gap. The session capability mask advertises `RECONNECT` and
`MAINTENANCE` (`crates/sc-content-ffi/src/session.rs:30`, `:32`; mapped at `:225-244`), and the account provider
reports both `available: true` (`account_session.rs:4105-4115`) - but the session family exported no
`maintain`, `pump`, or `reconnect` at all, so a host that negotiated honestly was told the operations existed
and had nothing to call. That matches ADR 0025 section 4 keeping the schedule host-owned, except the host had no
way to own it.

Everything else in CD5v stands, and the device reading is consistent with this one: `phase_signed_in` at
`09:30:23.703`, the last successful read at `09:31:52.799`, the first refusal at `09:31:55.494`, 28 refusals
after it, and **no** session-state line anywhere between them (Android `docs/development-log.md`, entry
2026-09-27 (14)).

**The fix, source only.** Two halves, and neither is claimed as verified.

* *The core publishes the loss.* `pump` now transitions to `Disconnected` when a read failed **because the link
  is gone**, tested with `AsyncCmClient::is_connected` after the failed read, so a read that fails on a live link
  is still reported without a state change (`account_session.rs:3866`). `maintain` transitions on a heartbeat
  timeout and on a heartbeat that could not be written (`:3830`, `:3835-3838`). The test that pinned the old
  behaviour - `session.state()` still `Authenticated` after `TimedOut` (`crates/sc-content/src/lib.rs:3678-3682`)
  - now asserts `Disconnected`, and the liveness test asserts that draining a closed link publishes the loss.
* *The host can drive it.* The family gains `sc_session_maintain(session, auto_reconnect, out)`,
  `sc_session_pump(session, out)`, and `sc_session_reconnect(session, out)`, with three versioned output structs
  (`sc_session_maintenance_result` 32 bytes, `sc_session_pump_result` 16, `sc_session_reconnect_result` 24 - the
  `_result` suffix exists because a C typedef and a function share one namespace, which the ABI layout check
  caught by refusing to compile) and appended ordinals. ABI minor moves 27 -> 28; the conformance allowlist
  gains three symbols (84 exports) and `abi_layout.c` pins the three layouts. The header, the Kotlin binding, and
  the JNI bridge carry them, so the Android host can call them. The decision record is ADR 0035.

**What is not claimed.** No device has driven these calls yet. The offline evidence is: `./scripts/check.sh`
exit 0 with **754 tests passed, 0 failed** (formatting and Clippy clean); `./scripts/check-abi.sh` reporting
"ABI conformance passed (layout, symbols, shared/static linkage, version, errors, C names)" with the allowlist
now at **84 exports** and `nm` showing `sc_session_maintain`, `sc_session_pump`, and `sc_session_reconnect` in
the built library; and `./scripts/check-bindings.sh` passing the clean C/C++, .NET, and Node consumers (its Java
consumer is an environment skip here because no AAR can be built in this container). The tests that pin the new
behaviour are `session_maintenance_sends_a_due_heartbeat_and_recovers_from_a_timeout` and
`session_liveness_probe_reports_the_round_a_connection_dies_on` (both `crates/sc-content/src/lib.rs`, the second
now asserting that draining a closed link publishes the loss) plus
`host_scheduled_maintenance_pump_and_reconnect_run_through_the_abi` and
`session_structs_reject_a_size_below_the_minimum` (`crates/sc-content-ffi/src/session.rs`).

The next device build owes a reading that calls `sc_session_maintain` on a live CM and shows (a) that an idle
connection is kept alive past the old 92-second death, and (b) that a killed link publishes `Disconnected`
instead of leaving `phase_signed_in` over a dead socket. Until that reading exists, this is a fix point, not a
fix.

**Verified on the device (2026-09-27, application `5c793f2`).** The host half landed - the app now drives
`maintain`/`pump` from a 20 s loop and rebuilds once when a tick finds the session unauthenticated (Android
`docs/development-log.md`, entry (17)) - and the reading it owed was taken. Both claims hold:

* **An idle connection is kept alive past the old death.** `phase_signed_in` at `10:29:28.448`, then one
  `session_maintenance sdk=pump=read step=heartbeat_sent` every ~20.0 s with nothing else running, and the
  session still serving reads at `10:32:27` (`rows=20 of 20`, rails `EXACT`) - **0 read failures** until the
  connection finally went at `10:33:36.431`, which is **4 m 08 s** after sign-in against the ~89-92 s this
  build's predecessors died at. Keeping the socket drained is visibly part of it: `pump=read` on every tick
  means the CM's own heartbeats were being read, so the SDK's `last_received` clock stayed fresh.
* **A dead link is published, not swallowed.** `10:33:46.796 pump=failed step=failed` -> `10:33:46.797
  session_lost` -> `10:33:47.518 session_rebuild_failed` -> `10:33:47.522 phase_failed`. The session no longer
  reports `Authenticated` over a dead socket, and the app no longer reports `phase_signed_in` over one either.

So CD5v's defect is closed: the silence is gone and the connection lasts an order of magnitude longer.

**The follow-up that reading exposed, and its answer (2026-09-27, application `bfb699c`).** The app now records
the SDK's own text on a refused rebuild, and hands a refusal to its restore path rather than ending the session.
A 23-minute unattended run exercised every branch, and all of them recovered with no restart. The reason was
`sdk=protocol adapter failed` - the in-place `reconnect` could not re-establish the connection, which is exactly
what the hand-off covers. Recovery readings, in order: `11:53:54.129 session_lost` ->
`11:54:04.133 session_rebuild_failed sdk=protocol adapter failed` -> `phase_signing_in` -> `credential_load …
stage=restore` -> `11:54:04.970 phase_signed_in` (under a second); then `11:54:24.973 session_lost` ->
`11:54:31.652 session_rebuilt`; then `12:07:38.088 session_lost` -> `12:07:46.553 session_rebuilt`. 58 ticks,
three losses, three recoveries, healthy at the end. An outage cost a single ~11-second window of failed reads
(59 refusals, 58 of them in the minute the link died under a 发现 page load), which is the honest cost of a
20-second schedule: recovery is automatic but not instantaneous. Android `docs/development-log.md`, entries
(19)-(21).



**Built and installed, still not driven (2026-09-27).** The worker published **AAR 0.1.59**
(`sha256=9dec83d8fa4d0bf6d0f00a586bf4f1542c24bc8dc2d204e95f558ea4aa421253`) with its own conformance reporting
`SC_WIN_ABI_LAYOUT=OK`, `SC_WIN_ABI_SYMBOLS=OK count=84`, `SC_WIN_SDK_CHECK=OK`, `SC_WIN_PARTIAL=none`,
`SC_WIN_RESULT=OK`, so the additive ABI is confirmed by a second toolchain. The Android release build at
`e113516` carries it (`lib/arm64-v8a/libsc_content_ffi.so` = `883b0cb53d79de1ee5052399a0351726c2c02bc671448644b37f4a29e6391751`,
byte-identical to the AAR's), and the AAR really exposes the calls (`SteamSession.maintain/pump/reconnect`,
`NativeBindings.sessionMaintain/sessionPump/sessionReconnect`). **The defect is nevertheless unchanged on that
build**, exactly as predicted: only the six startup session lines appear, `phase_signed_in` at `10:10:49.355`
with nothing after it, and the first `temporarily_unavailable` at `10:12:18.211` - 89 seconds later, then 26
refusals. The application does not call the new entry points yet, so no heartbeat is sent and a closed link
still publishes nothing. The reading this section owes therefore needs one more application change - the host
side of ADR 0035 - before it can be taken. The same device run did verify the other fix in that build: the
content-type refusal went from 6 to 0 on the identical discover scenario (Android
`docs/development-log.md`, entry 2026-09-27 (16)).




**§CD5x - the CDN chunk path stopped serializing itself (2026-09-27).** A code audit of the download chain
found that `EncodedCdnSource` and `DecodingCdnSource` each held exactly one `CdnClient` behind a `Mutex` and
took that lock for the whole of `fetch_chunk` (`crates/sc-content/src/cdn_chunk_source.rs:17-44` before this
change). Every chunk fetch in a run therefore queued on one lock, so the engine's configured
`chunk_concurrency` (the application sets 24) decided only how many threads waited: one chunk moved at a time,
bandwidth was pinned near a single connection, and one stalled TLS read stopped the whole item. The per-client
state that must *not* be duplicated - the candidate order learned from failovers and the plaintext exclusions -
is why the lock was there, so the fix keeps that state and removes the serialization instead of dropping the
sharing.

What landed:

- `crates/sc-cdn/src/lib.rs`: `CdnClient::take_telemetry` (`:976`) drains a client's counters. A pool that
  reuses one client for many fetches has to read the interval since it last looked; reading cumulative counters
  once per fetch would count every earlier request again. `CdnTelemetry::merge` (`:818`, added in `fb84aae`)
  folds one drained interval into the pool's total.
- `crates/sc-content/src/cdn_chunk_source.rs`: `CdnClientPool` holds at most `MAX_LIVE_CLIENTS = 8` clients,
  hands an idle one back out before building another, and parks a fetch on a `Condvar` when the budget is spent
  rather than opening an unbounded number of sockets. `EncodedCdnSource`/`DecodingCdnSource` now take the built
  client plus a `CdnClientBuilder` closure; the eager client keeps a bad trust bundle an **open-time** failure,
  and the closure rebuilds a client from the same inputs only when the pool needs a ninth. The decoding source
  returns its client to the pool *before* decoding, so a decode now overlaps the next fetch instead of holding
  the only client.
- Construction sites: `crates/sc-content/src/session_download.rs:417-500` (the download engine's source) and
  `crates/sc-content/src/account_session.rs:2080-2135` (the bounded-range streaming probe).

Verification: `./scripts/check.sh` exit 0, **762 passed / 0 failed** (759 before; the three new tests are the
pool's reuse, the drained-telemetry total, and a checkout that must wait for a returned client instead of
building past the ceiling). No device reading yet: this is an SDK-side change with no ABI surface, and the
Android preview AAR that carries it has not been built. Remaining in the same audit: the wave spawn/join
barrier in `crates/sc-download/src/lib.rs:1254-1303` (S2), decoding after the join instead of inside the
worker (S3), per-wave thread churn (S4), and the application copy that promises "单项目分块并发" (A1).


**§CD5y - the composed download was never concurrent (2026-09-27).** Reading the path the application
actually takes found the reason the settings page could not keep its own promise: `download_depot` built a
schedule from the host's `chunk_concurrency` and then called `engine.run_with_schedule`, whose provider is
`DirectProvider` - one chunk at a time on the calling thread (`crates/sc-content/src/composition.rs:118-128`
before this change). `chunk_concurrency` therefore decided only the *order* of a strictly serial run. The
engine's concurrent provider (`run_concurrent`, `WaveProvider`) had **no caller anywhere in the workspace**:
`crates/sc-download/src/lib.rs` was the only file mentioning it, so the prefetch path existed for tests and
nothing else. The Android setting offers 12/16/24/32/48 chunks per download
(`DownloadSettingsContent.kt:112`, clamped to 12-48 by `safeChunkConcurrency`, `SteamDownloadModels.kt:62-68`)
and drove an engine that fetched one chunk at a time.

What landed:

- `crates/sc-content/src/composition.rs:123`: `download_depot<S: SharedChunkSource>` takes the source
  **shared**, and the non-zero-concurrency arm now calls `engine.run_concurrent` (`:149`). Zero keeps the
  engine's serial order through `SerialSharedSource` (`:109`), which forwards telemetry so the no-prefetch run
  still reports the source's retry traffic.
- `crates/sc-content/src/session_download.rs`: `ContentChunkSourceFactory::open` hands out
  `Box<dyn SharedChunkSource + Send + Sync>` instead of an exclusive `Box<dyn ChunkSource + Send>`. The
  CDN factory already owned a shareable source; what made the seam exclusive was the old engine entry point.
- `crates/sc-content/src/cdn_chunk_source.rs`: `EncodedCdnSource` now implements `SharedChunkSource`, so one
  opened source serves several workers through its client pool.
- `crates/sc-content/src/session_stream.rs:26`: `SharedOpenedSource` no longer wraps the source in a `Mutex`.
  It was there because the factory handed out an exclusive source; keeping it now would re-serialize exactly
  what the pool exists to overlap. The reader still sees one read at a time by construction.
- `crates/sc-content-ffi/src/lib.rs`: the cancellation wrapper (`CancellableSource`) moved to the shared trait
  and checks the flag in both fetch entry points.
- `crates/sc-download/src/lib.rs:621`: `run_concurrent` now scopes a **resident** worker set for the whole run
  (`:1231`, `:1386`, `:1416`, `:1438`). The old wave spawned `budget` threads, joined every one, and only then
  let the loop consume the first result, so the slowest chunk of a wave delayed every chunk behind it and the
  network went idle while the loop caught up. Now the window is still bounded by `max_in_flight` (a key per
  worker up to the budget, then the shared queue), the loop waits only for the chunk it asked for, fetching
  continues ahead in plan order while it decodes and commits, and the threads are never recreated.
- `crates/sc-content/src/cdn_chunk_source.rs:19`: the client-pool ceiling is 48, the top of the range the
  application offers, instead of 8. Clients are built lazily, so the pool still opens no more sockets than the
  host's window has chunks in flight; the smaller ceiling silently collapsed every setting above it onto 8.

Verification: `./scripts/check.sh` exit 0, **764 passed / 0 failed**. Two tests are new and would have failed
against the previous wiring: `composition::tests::a_composed_download_really_fetches_chunks_concurrently`
(`:316`, peak in-flight > 1 with `chunk_concurrency = 4`, which the exclusive provider cannot reach) and
`tests::a_chunk_behind_the_requested_one_does_not_gate_it` (`crates/sc-download/src/lib.rs:2363`, the chunk in
front must be served while the one behind it is still gated). **No device reading yet**: the whole change is
inside the SDK, so it reaches the application only through a new preview AAR, and no build was requested.


**§CD5z - a second Workshop item could never download (2026-09-27).** A device log from the installed 0.1.60
build (`09-27 17:37:33.711` and again at `17:37:37.989`, tag `WallHubDownload`) reports
`java.lang.IllegalStateException: Steam Content SDK download failed (storage): checkpoint identity mismatch`
on every attempt at Workshop item `3779168864`, whose own resolution line names the content identity:
`download served by=steam-content-sdk app=431960 depot=431960`. A Workshop item resolves to its consumer
app's depot, so **every** item of an application shares one app and one depot, and
`DepotDirectoryLayout::checkpoint_path` keyed the journal by exactly those two numbers
(`crates/sc-content/src/session_download.rs:127-133` before this change): `<root>/431960-431960.journal` for
all of them. The journal's own records are manifest-bound - `CheckpointJournal::replay` refuses a header whose
`(app, depot, manifest)` disagrees with the run (`crates/sc-storage/src/lib.rs:1194-1200`) - so the second
item of an app opened the first item's journal and failed, and every retry failed identically because nothing
on the mismatch path ever removed the file. One download per application was the real ceiling, independent of
the concurrency settings.

The fix keys the journal by the whole content identity, the manifest included
(`crates/sc-content/src/session_download.rs`): two items of one depot now get their own journals and can
download at the same time without sharing resume state, re-running the same item still finds its own journal,
and an item whose manifest was updated starts clean instead of meeting a stale journal. The destination stays
per depot, which is what the layout documents; the journal cannot, because a depot holds several manifests.
`a_journal_path_is_per_manifest_not_per_depot` is the regression test, and
`the_layout_keeps_every_depot_in_its_own_directory` now asserts the manifest-bearing name.

Verification: `./scripts/check.sh` exit 0, **765 passed / 0 failed**. No device reading of the fix yet: it
needs a preview AAR (0.1.62) and an application build, neither of which has been requested.


**§CD5aa - a foreign journal is a restart, not a failure (2026-09-27).** The manifest-keyed path removes the
cause of §CD5z, but not the class: the engine's run path opened the journal with `CheckpointJournal::open(...)?`
and returned the error with the file still in place, so *any* journal that is not this run's - a leftover from
a different manifest, a file from an older journal format, a hand-copied path - failed the download forever.
`reconcile` already discarded an unusable journal and reported it (`reconcile`, `crates/sc-download/src/lib.rs`
before this change), but the composed download never calls `reconcile`, so that tolerance was unreachable on
the path the application takes.

The run path now discards a journal that names another manifest and starts over on a fresh one. The guard is
deliberately **only** `StorageError::CheckpointIdentityMismatch`: the first attempt reused
`journal_is_unusable`, which also covers `InvalidCheckpoint` and `RecordTooLarge`, and that silently turned
damage into a re-download - `corrupt_checkpoint_is_rejected_before_restart_and_cleanup_allows_a_fresh_run`
caught it (a corrupted record must still stop the run with its typed error; a host that prefers to start over
calls `reconcile`, which reports what it discarded). The narrower arm keeps both contracts.

Observation worth keeping: `CheckpointJournal::open` does not compare the stored header against the run at
all - identity is checked per *record* during replay (`crates/sc-storage/src/lib.rs:1194-1200`) - which is why
a fixture for this case has to append a record, and why a header-only foreign journal replays as an empty
journal rather than as a mismatch.

Two regression tests, both of which reproduce the device's own error text
(`SdkError { code: CheckpointInvalid, summary: Utf8Text("checkpoint identity mismatch") }`) when either half is
reverted:
- `crates/sc-download/src/lib.rs`: `a_journal_for_another_manifest_is_discarded_instead_of_failing_the_run`;
- `crates/sc-content/src/session_download.rs`: `a_provider_serves_two_items_of_one_depot`, which seeds the
  depot's own journal path with another manifest's record and then runs two items of that depot through one
  provider, one after the other.

Verification: `./scripts/check.sh` exit 0, **767 passed / 0 failed**. Still no device reading: both halves need
preview AAR 0.1.62 and an application build.


**§CD5ab - one dropped connection no longer fails the run (2026-09-27).** The device download in §CD5z's
follow-up run ended with

```
18:43:55.266 E/WallHubDownload: java.lang.IllegalStateException: Steam Content SDK download failed (network):
                 chunk source refused the request: CDN candidate cdn-2-https transport failed: InvalidResponse
```

after roughly 43 seconds of progress callbacks. That is the *designed* outcome of a transient source failure:
`source_failure` classifies it as retryable, the engine returns it, and the host is expected to retry - and the
retry resumes from the durable prefix (`retryable_cdn_source_failure_resumes_after_the_durable_prefix`). What it
means in practice, though, is that a single DNS or TLS hiccup on one connection ends the download and asks the
person watching to press retry. The CDN client has already walked every candidate it has by the time the engine
sees the error, so one more pass is exactly what the transient class is worth.

The engine now retries a chunk whose source reports [`DownloadError::Source`] up to
`TRANSIENT_FETCH_ATTEMPTS = 3` attempts, counting each extra attempt in `telemetry.retry_count` and re-checking
cancel and pause between attempts. A permanent failure, a decode failure, or a cancellation is returned as it is.
`a_transient_source_failure_is_retried_within_the_run` pins the absorption, and
`a_permanent_source_failure_is_not_retried` pins the one attempt a permanent answer gets. The existing resume
test now uses a failure that outlives the bound (`CdnTransientFailureSource { remaining: TRANSIENT_FETCH_ATTEMPTS }`),
because its subject is the *host's* retry resuming from the durable prefix, and that contract only starts once the
in-run attempts are spent.

One observation that fell out of writing those tests: `Source` and `SourcePermanent` both map to
`ErrorCode::CdnUnavailable`, and `sdk_error()` builds the value from the code alone, so **the host sees the same
family and the same retry advice for both**. The split is therefore engine-internal - which is what makes the new
retry possible - but a host cannot tell a permanent CDN refusal from a transient one. Left as it is and recorded
rather than changed: giving the host that distinction is an ABI-visible decision that belongs in an ADR.


**§CD5ac - a run's connections are spread over the depot's hosts (2026-09-27).** Making the composed download
concurrent (§CD5y) also meant that every client in the pool started at the first candidate, because each one was
built from the same `DepotAccess` in discovery order: a 48-chunk window therefore aimed 48 simultaneous
connections at one host. `CdnClientBuilder` now receives the client's ordinal, and both construction sites rotate
the depot's candidate list - and its index-aligned authorizations, in lockstep - by that ordinal before building
the client (`rotate_paired`, `crates/sc-content/src/session_download.rs`). The first client keeps discovery order,
the second starts at the second candidate, and failover still walks the rest in order, so nothing about one
client's behavior changes except which host it tries first. `candidate_rotation_moves_both_lists_together` pins
the lockstep rule, including the two cases where rotation is refused (a single candidate, or lists that disagree
in length), and `each_built_client_is_told_its_own_ordinal` pins the ordinal the pool hands out.

Verification for both: `./scripts/check.sh` exit 0, **771 passed / 0 failed**. Neither has a device reading yet;
both need the next preview AAR.


**§CD5ad - a file name is content, not an unpublishable path (2026-09-27).** Three items were queued on the
device build from §CD5ab. The one that previously failed on the journal reached the network and failed for a
different reason; a second failed with

```
18:57:26.250 E/WallHubDownload: java.lang.IllegalStateException: Steam Content SDK download failed
                 (content corrupted): content resolution failed at manifest_decode
                 (manifest=manifest_non_portable_path)
```

`sc-depot`'s manifest validation refused any file whose name was not ASCII (`if !filename.is_ascii()`,
`crates/sc-depot/src/lib.rs:911`), so a Workshop item whose content ships a Chinese, Japanese, or accented file
name could not be downloaded at all - and it was reported as *corrupted content*, which is what the person
watching saw. The rule was stricter than anything under it: `RelativePath::new` (`crates/sc-types/src/lib.rs:228`)
accepts UTF-8 and enforces shape (non-empty, relative, no drive prefix, no traversal), and
`normalize_filename` (`crates/sc-depot/src/lib.rs:2207`) validates the bytes as UTF-8 before that. What protects
storage is the shape, not the alphabet.

The ASCII rejection is gone; an invalid UTF-8 or unsafe shape is still refused, as `manifest_invalid_path`. The
`NonPortablePath` variant stays in the error vocabulary with the reason string `manifest_non_portable_path`
mapped, because a host may match on it, and its doc now says plainly that validation no longer produces it. The
test that fixed the old policy (`crates/sc-depot/src/lib.rs:4519`) is now an acceptance test: a manifest naming
`media/Σ 中文.png` validates and the name survives unchanged. The application's own ASCII uses are for binary
formats (MPKG magic, tex headers, cache markers), not for manifest paths, so nothing downstream re-imposes the
rule; whether the ZIP export writes those entry names as UTF-8 is a separate question the conversion reading
will answer.

Verification: `./scripts/check.sh` exit 0, **771 passed / 0 failed**. Not built or read on a device yet.


**§CD5ae - a transport failure was the service's decision, and it never was (2026-09-27).** Three items were
retried on the AAR 0.1.63 build at the same time. All three reached `DOWNLOADING` - including the item §CD5ad
unblocked, so a non-ASCII file name is no longer a refusal - all three overlapped in time, and all three failed
with the same text:

```
Steam Content SDK download failed (network): chunk source refused the request:
CDN candidate cdn-2-https transport failed: InvalidResponse
```

What made it a finding rather than flakiness is the *duration*: `c38f96cf` failed 58.0 s after its `DOWNLOADING`
phase, `b93fa997` 57.7 s after, and `d6e85e00` 57.6 s after, for items of 5.3 MB, 19.3 MB, and 41.4 MB. The same
number for different sizes rules out a size-dependent end and points at a stall. It also rules out the retry
added in §CD5ab: three attempts would have taken roughly three times as long.

The chain: `map_http_error` reports a name-resolution, TLS, or unplaceable host failure as
`CdnError::Transport { failure: RetryFailure::InvalidResponse, stage }` (`crates/sc-cdn/src/lib.rs:1321-1337`),
and `is_transient` judged the *word* alone - `InvalidResponse` is not in its `clears` list - so
`source_failure` produced `SourcePermanent`, and the engine's bounded retry, which only repeats
`DownloadError::Source`, never fired. A connection that never came up was being reported to the layer above as
the service's own answer.

`is_transient` now judges a transport failure by where it stopped as well as by its word: `Dns`, `Tls`, and
`Other` happen before any answer exists and can clear on a later pass. A status the service actually produced is
still permanent, under the same word. `a_transport_failure_before_an_answer_is_transient` pins both halves.

Verification: `./scripts/check.sh` exit 0, **772 passed / 0 failed**. Not built yet; whether the stall itself is
caused by the connection burst is the open question, and the application can now be told to try one chunk at a
time (§CD5ad's floor change) to answer it.


**§CD5af - the stall is not the connection burst, and the retry fires (2026-09-27).** Verified on the AAR
0.1.64 build, which carries §CD5ae's classification fix and the application's chunk-concurrency range down to
one. Three items were retried twice, once at the application's default of 12 and once at 1.

- **At 1, the application's queue worked**: three workers started, one reached `DOWNLOADING`, and the other two
  stayed in `等待中` until it failed - which is also the reading that the range change reached the store, since
  the value now survives being written.
- **The stall is not the burst.** The single active download, with one chunk in flight, still failed 51.6 s after
  its `DOWNLOADING` phase, on the same candidate `cdn-2-https`. Whatever ends these connections at ~52 s is not
  the number of connections.
- **The classification fix is live and the retry fires.** The error text changed family: the same failure used to
  read `chunk source refused the request: ...` (`DownloadError::SourcePermanent`, `crates/sc-download/src/lib.rs`),
  and now reads `chunk source failed: ...` (`DownloadError::Source`, the transient family). Its duration changed
  with it: the second item ran 2 m 37.7 s before failing, which is three attempts of the same ~52 s stall - the
  bounded retry added in §CD5ab, now reachable because §CD5ae classified the failure as transient.

What that leaves: a CDN host that drops the transport layer ~52 s into a transfer on every attempt, independent
of concurrency. Nothing in the SDK's own deadlines explains it (they are per-request phase deadlines, and the
failure is a `Transport` variant rather than a timeout word), and the failure is decided before the service
answers, so the retry is the right shape and the open question is which layer it stops at. The display names the
candidate and the word but not the stage, while the SDK already carries `transport_stage_word()`; adding it to
the message is the next cheap reading. Worth noting for the meantime: each attempt resumes from the durable
prefix, so repeated host retries accumulate progress rather than starting over.


**§CD5ag - three deep reviews, one refuted hypothesis, and the instrument that ends the guessing (2026-09-27).**
Three read-only reviews ran in parallel over the SDK transport path, the candidate supply chain, and the
application's execution context. Their findings, plus two measurements taken here, narrow the ~52 s failure to a
single class and correct one of my own changes.

Established:

- **The device text is variant-conclusive.** `CDN candidate … transport failed: InvalidResponse` can only be
  `CdnError::Transport { failure: RetryFailure::InvalidResponse }`, produced solely by `map_http_error` for
  `HttpError::Other`, `DnsFailure`, or `TlsFailure` (`crates/sc-cdn/src/lib.rs:1319-1339`). A truncated body would
  read `response was invalid: …`, a status `returned HTTP status N`, a deadline its own word - so the failure is a
  *setup or connection-level* transport failure, not a timeout we configured and not a short read.
- **No byte was ever committed.** The application shows `正在测速` exactly while the status is `DOWNLOADING` and its
  measured rate is zero (`DownloadsScreen.kt:1021-1028`, `FormalWorkshopDownloadWorker.kt:785-796`), and the user's
  screenshots show it for the whole failing run: the transfer never delivered a usable chunk in those 52 seconds.
- **`getaddrinfo` has no deadline at all** (`crates/sc-cdn/src/http.rs:666-668`); the connect deadline bounds only
  `connect_timeout` (`:697-709`), contradicting the phase deadline it is documented to enforce.
- **A DNS hijack exists here, but not for the phone.** Plaintext DNS on this network answers
  `cdn.steamstatic.com` and `steamcontent.com` with `198.18.4.168/169` from every resolver including 1.1.1.1 and
  8.8.8.8 (RFC 2544 space, unroutable), while AliDNS's *encrypted* endpoint answers the truth
  (`shared.valve.map.fastly.net` → `146.75.115.52`). The phone itself resolves `cdn.steamstatic.com` to that same
  real Fastly address over its own private DNS, and `steamcdn-a.akamaihd.net` to real Akamai addresses. So the
  device is not resolving through the hijack, and a DNS-poisoning explanation is **refuted** for it.
- **The CDN was reachable today for manifest requests**: the item that failed with `manifest_non_portable_path`
  proves its manifest bytes arrived and were decoded. Whatever fails is specific to the chunk requests.
- **My `rotate_paired` change does not do what its comment says**: `select_candidate` orders by immutable
  `candidate.rank` (`crates/sc-cdn/src/lib.rs:1131-1134`), so every fresh client still prefers record 0 and the
  rotation only flips the https/http tie-break. The comments in `cdn_chunk_source.rs` and `session_download.rs`
  claiming otherwise are wrong and must not stand.
- **No application-side timer, lock, or scheduler setting fires near 50 s**, and the one mechanism that provably
  explains the earlier `invalid task handle` is an engine release under a live task (`sc_engine_release` drops the
  engine's tasks, `crates/sc-content-ffi/src/lib.rs:883-908`), reachable from the session domain's own
  `releaseSession` or a competing `SteamContentSdkEngine.open()` on the shared instance.

Instrument (committed with this entry): the download failure text now carries the network layer and the candidate
count - `… transport failed: InvalidResponse at transport_tls, candidates=6` - because `transport_stage_word()`
already existed and the download path was the one place that dropped it, and because a candidate named in the
message is only ever *the last one tried* (`last_failure`, `crates/sc-cdn/src/lib.rs:1080`), never proof of how
many the depot offered. That single line turns the next device reading from "InvalidResponse" into "which layer,
out of how many hosts".


**§CD5ah - the address policy was refusing the host's own proxy (2026-09-27).** `CdnConfig::address_policy`
defaults to `AddressPolicy::PublicOnly` (`crates/sc-cdn/src/lib.rs:559-566,882`), and `connect_connection` passes
`request.must_be_public` into `connect_tcp` for *every* connection - including a connection whose `connect_host`
is the operator's proxy, because `connect_host` is the proxy host whenever the request goes through one
(`crates/sc-cdn/src/http.rs:229-240`). A proxy is by nature an endpoint the host chose deliberately and is often
on the LAN or on loopback, so the policy refused the one address the host knows works: a gateway proxy at
`192.168.2.1` was filtered as a non-public answer, the request failed as `HttpError::DnsFailure`, and the device
reported it as `transport failed: InvalidResponse` after a long resolution budget with no byte transferred. The
code already exempts `address_override` for exactly this reason - "A pin is the host's own input, so the address
policy never applies to it" - and the proxy now gets the same treatment
(`request.must_be_public && !through_proxy`).

`AddressPolicy::Any` exists for "a host that deliberately routes through its own bridge or a loopback fixture"
(`crates/sc-cdn/src/lib.rs:564-565`) and **no production code selects it** - only a test config does (`:1895`),
while the default is asserted at `:2009-2014`. So the two ways a host can supply its own route - a proxy, or its
own bridge - were both defeated by a policy meant for directory names.

Verification: `./scripts/check.sh` exit 0, **773 passed / 0 failed**. Still missing: a regression test that drives
`connect_tcp` through a loopback proxy with `must_be_public` set, which is the test that would have caught this;
the http.rs test module has the loopback harness for it.


**§CD5ai - the policy refusal has its own name now (2026-09-27).** §CD5ah left one ambiguity: a name that
resolved but whose every answer the public-address policy refused was reported as `HttpError::DnsFailure`, so the
device text could not tell a resolution failure from a policy refusal. It can now:
`HttpError::AddressPolicyRefused` (`crates/sc-cdn/src/lib.rs`) is its own transport stage,
`TransportStage::AddressPolicy`, with the word `transport_address_policy`, and the download message already
appends the stage word (see §CD5ag). The new stage is deliberately **not** transient: for one name and one policy
the refusal is deterministic, so an in-run retry cannot change it, while the candidate-level failover still moves
on to the next host (`a_transport_failure_with_a_permanent_retry_word_still_fails_over` now covers it).

Verification: `./scripts/check.sh` exit 0, **775 passed / 0 failed**. The regression test
`a_host_supplied_proxy_on_a_non_public_address_is_still_connected` drives the loopback harness with the public
policy stated on the request while the proxy sits on loopback; reverting the §CD5ah exemption to
`request.must_be_public` makes it fail, and restoring it makes it pass, which is what pins the fix.


**§CD5aj - a silent proxy could hold the resolution phase for eighteen minutes (2026-09-27).** A device sat in
the app's `解析中` stage for a long time before any transfer. That label covers the SDK session, the app's own
workshop read, and the task's `Resolving` phase (the app maps `CONNECTING | AUTHENTICATING | RESOLVING` onto it),
so the wait could have been anywhere in that chain. The defect found in code is in the first network step of the
resolution: every CDN candidate is HTTPS-first, this device routes CDN traffic through a configured proxy, and
`open_proxy_tunnel` threw the request's header budget away (`let headers_deadline = total_deadline`) and read the
tunnel answer, and then ran the TLS handshake, under the *total* deadline.

For a manifest request there is no expected body length (`sc-cdn/src/lib.rs:439-446`), so the attempt budgets it
against `BodyLimits::max_body_bytes` (64 MiB) and `TimeoutPolicy::deadlines_for` yields
`30 s + ceil(64 MiB / 64 KiB) + 10 s = 1064 s`. A proxy that accepted the socket and then said nothing therefore
held `解析中` for up to about eighteen minutes **per candidate, serially**, with zero bytes transferred.

The establishment step (proxy tunnel answer plus handshake) now runs under the request's `connect + headers`
budget, which is 20 seconds in production, so a stalled handshake fails over as
`ConnectTimeout at transport_connect` - a failover class - instead of waiting out a body budget.
`a_silent_proxy_costs_the_header_budget_not_the_body_deadline` and
`a_proxy_that_answers_the_tunnel_and_stops_costs_the_establishment_budget` pin it against a loopback endpoint
that holds the socket; reverting the hunks makes both fail.

Verification: `./scripts/check.sh` exit 0, **778 passed / 0 failed**. Not built or read on a device yet, so the
observed wait is not yet attributed: the fix bounds a real unbounded wait inside the resolution window, and the
reading that would say which step consumed the seconds needs one line in the application, logging the task event
kind it currently polls and discards.


**§CD5ak - one audit of the download plane, five fixes, and eleven findings left standing (2026-09-28).** A full
audit of the download path (resolution, composition, the run, the FFI task family, plus the app's reading of it)
produced five defects that were fixed and committed, and a ranked backlog that was not. The five, with the
evidence that pins each:

1. **Candidate rotation was inert.** `select_candidate` orders by `(active, failures, rank, index)`
   (`crates/sc-cdn/src/lib.rs:1176-1179`), and the rotation helper moved each client's candidate vector **without
   re-ranking it**, so all 48 pooled clients still asked the directory's first host first - the whole point of
   §CD5x's pool was defeated at the first connection. `DepotAccess::rotate` (`crates/sc-cdn/src/lib.rs:375`) now
   rotates candidates and authorizations and re-ranks; both callers use it.
   `sc-cdn::tests::a_rotated_access_asks_a_different_host_first` (`:2371`) fails if the re-rank is reverted.
2. **A cancel after a pause-then-resume was lost.** The FFI captured the run's handle once at creation
   (`crates/sc-content-ffi/src/download.rs:362-372`); `sc_task_resume` started a new run on a new handle and
   updated only `state.task`, while `sc_task_cancel` cancelled the stale handle
   (`crates/sc-content-ffi/src/lib.rs:1421`), so a cancelled download kept fetching and could report
   `COMPLETED`. `sc_task_cancel` now also cancels the task's shared `TaskControl`
   (`crates/sc-content-ffi/src/lib.rs:1426-1431`, `DownloadState::cancel`).
   `sc-content-ffi::download::tests::a_resumed_run_stops_when_the_host_cancels` (`:913`) pins it.
3. **A no-op resume cleared the cancellation latch.** `TaskControl::resume` cleared `cancelled` as well as
   `paused` (`crates/sc-download/src/lib.rs:413-416`) and ran before the state check, so a resume that changed
   nothing could un-cancel a live run. `clear_pause` (`:422`) is now what a no-op resume calls; the full latch is
   cleared only when a new run actually starts from `PAUSED`. `a_paused_task_resumes_with_a_new_run`
   (`crates/sc-content-ffi/src/download.rs:830`) still covers the resume itself.
4. **A manifest's directory entries were opened as staging sinks.** Neither the sink loop nor the verify loop
   skipped `is_directory()` entries, so a run over a **kept** destination met an existing directory,
   `open_source` returned `UnsafePath` (`crates/sc-storage/src/lib.rs:819-821`), and that was fatal
   (`crates/sc-download/src/lib.rs:814`) - the whole run failed on a file it should have ignored. Every completed
   run also leaked a 0-byte `.sc-*.part` per directory entry. Both loops now skip them.
   `a_directory_entry_does_not_fail_a_run_over_an_existing_destination` (`:2136`) reproduces and pins it, and
   `a_manifest_directory_entry_is_not_published_as_a_file` (`:2095`) still holds the other half.
5. **Journal replay was O(records x chunks).** `for record in replay.records { if order.contains(&key) }` scanned
   the whole plan once per record; it is now one `BTreeSet` (`crates/sc-download/src/lib.rs:763`).

Verification: `./scripts/check.sh` exit 0, **783 passed / 0 failed** (fmt + offline locked workspace suite +
clippy `-D warnings`). Commits `7b6595f` (fixes 2-5) and `72fa580` (fix 1). Fix 1 changes failover order and is
flagged for device validation; if the device reading says the new order is worse, it is a one-commit revert.
The same commit also ran this suite on the Windows worker (`SC_WIN_SDK_CHECK=OK`, `SC_WIN_PARTIAL=none`,
`SC_WIN_RESULT=OK`) and was published as AAR 0.1.69
(`sha256=0731cd8cc2a0b8e400e8860e848362b188122a42b1e0028ef347f8dcde76a34f`), so the batch is green on both
toolchains and is in the device image built from `4244d79`.

**The backlog this audit leaves standing**, ranked by consequence, each verified in code and none of them fixed:
one SDK engine singleton serves both downloads and video playback while `open()` unconditionally closes the
existing engine (`SteamContentSdkEngine.kt:110-113`, `:284-289`), so opening a preview can kill a live download
and vice versa (this is the earlier `invalid task handle` failure); `sc_task_poll_event` sleeps while holding the
process-global task registry mutex (`crates/sc-content-ffi/src/download.rs:598-620`), so the app's 250 ms poll
serializes every other task ABI call - the shape of the fix is what `sc_session_poll_event` already does
(`crates/sc-content-ffi/src/session.rs:701-709`); cancelling a QUEUED task while offline leaves a row with no
available action and no CANCELLED acknowledgement; permanent failures (`SourcePermanent`) are published as
retryable network (`crates/sc-download/src/lib.rs:1962-1964` -> `TaskFailure.NETWORK`, `download.rs:240-243`), so
a removed or private item is reported as a network problem; there is no aggregate socket or memory bound
(3 x `MAX_LIVE_CLIENTS = 48`), requests use the global 64 MiB body budget instead of the expected chunk size, and
stage budgets are checked after the payload is resident (`crates/sc-download/src/lib.rs:914-918`, prefetch
workers bypass them at `:1495`) while the app's own `DownloadMemoryBudget` is dead code
(`DownloadConcurrencyGovernor.kt:123-131; 284-298`); the journal is never deleted by the app (one per content
identity, shared by two same-identity tasks) and a manifest change leaks the superseded manifest's staged chunks
because the worker deletes only the destination (`FormalWorkshopDownloadWorker.kt:306-311`); a row stuck in
`CONVERTING` has no recovery path; downloads reserve no disk space (`preflight_staging` is a no-op because
`FileStorage` reports `AvailableSpace::Unknown`, `crates/sc-storage/src/lib.rs:152-170`); the governor does not
wake queued waiters when the concurrency limit is raised (`DownloadConcurrencyGovernor.kt:88-101`); the FFI event
queue is unbounded and bus overflow is swallowed; and `parseTarget` never verifies the returned
`publishedfileid` (`SteamWorkshopContentApi.kt:97-143`).

What the audit checked and found clean, so it does not need re-reading: resume identity and the per-chunk Adler-32
over staged bytes with a whole-file re-verify before publication; every engine slot and permit released on every
return path (`WaveProvider::drop` stops and joins); the monotonic, non-reusing handle table (double release is
`InvalidHandle`); no retry multiplication; the `sc-cdn` error classification itself; and no re-entrant deadlock.

**§CD5al - the trust reading closed the loop, and it was the app's input, not the network (2026-09-28).** §CD5ah
added the word for *why* a handshake failed. The device then said `CDN candidate cdn-2-https transport failed:
InvalidResponse at transport_tls, candidates=6`: the handshake failed on every candidate offered, which is not a
timeout, not a DNS answer, and not an address-policy refusal. The device's own resolution was correct, and the
gateway terminates TLS with a user-installed CA. The application's trust bundle enumerated only
`/system/etc/security/cacerts`; Android exposes user-installed issuers through the `AndroidCAStore` keystore
entry set, which the app now reads (`SteamContentSdkEngine.kt:542-578`, `trustBundlePem` pinned by
`SteamContentSdkTrustBundleTest`). **The first device download then completed** (19.3 MB item, no `transport_tls`
line). The SDK data plane was never the defect in that failure; the instrumentation added here is what turned a
permanent input error into a one-line reading. Application-side record: `WallHub for Android/docs/development-log.md`
entries (26)-(30).


**§CD5am - a redirect ended a run after one pass, and the last candidate decided the wording (2026-09-29).** A device
run on AAR 0.1.69 queued three items and transferred **nothing**: the log holds four `download served` attempts, zero
`CHUNK_PROGRESS` events, zero `CHECKPOINT_COMMITTED` events, and no measured rate at any point - 204 progress
persists, all of them zero. Three attempts failed in the chunk source and one died with `invalid task handle`:

- 2 x `chunk source refused the request: CDN candidate cdn-0-https returned HTTP status 302, candidates=6`
- 1 x `chunk source failed: CDN candidate cdn-2-https transport failed: InvalidResponse at transport_tls, candidates=6`

**Attribution first: this is not an AAR regression.** The device ran 0.1.69 both at 12:48, when two concurrent
downloads completed with per-chunk progress (62.2 MB and 46.0 MB, §CD5ak's run), and at 19:06, when these four
attempts transferred nothing. The SDK is byte-identical between the two (`9388cb77...`), so neither the candidate
rotation nor anything else in this workspace caused the 19:06 failures; the same commit both worked and failed on
that network. The two code defects below are real and were fixed, but they are not why the first chunk failed.

**Defect 1: a 3xx was a permanent refusal.** `RetryFailure::from_status` has no 3xx arm, so a redirect became
`InvalidResponse`; `CdnError::is_transient` reads that class rather than the status, so a 302 produced
`DownloadError::SourcePermanent` - the run ended after **one** candidate pass instead of spending its three
(`TRANSIENT_FETCH_ATTEMPTS`). The first hypothesis, that a permanent `RetryClass` stopped failover, was wrong and
worth recording: `CdnClient::fetch` only distinguishes `Some(_)` from `None` from `retry_class()` and always tries
the next candidate, so `RetryFailure::class()` is **inert** in the chunk path - a 302 already failed over within a
pass. What it cost was the retry ceiling and the wording. `is_transient` now treats 300..=399 as clearable and
`retry_class` says `FailoverCandidate` for it.

**Defect 2: the last candidate decided the run's class.** `last_failure` was overwritten by every failed candidate,
so the reported error - and with it `Source` vs `SourcePermanent`, and the host's "failed" vs "refused" - was
whichever candidate happened to be last. One candidate answering 404 or 302 could therefore retire a failure that
can clear as one that cannot, which is how one run produced both wordings for one underlying condition. A transient
failure now outranks a later permanent one.

**What remains unexplained, and the instrument that would settle it.** The TLS attempt already spent three passes
over six candidates - eighteen fetch attempts - and still failed, so no amount of retrying on the client fixes that
one. With zero bytes committed in every attempt, the open question is whether this network path (a gateway that
terminates TLS with its own root, §CD5al) can serve a *chunk* request at all at that moment, or whether it can only
serve some hosts. The reading that would decide it is per-candidate failure classes for one exhausted pass, which
the SDK does not report today: `describe_source_failure` names one candidate and a count, and the app sees only
`Source`/`SourcePermanent` coarsened into one network family.

Verification: `./scripts/check.sh` exit 0, **785 passed / 0 failed**. Tests:
`only_a_transient_failure_is_worth_another_pass` (a 302 is retryable; 404/403 stay permanent),
`a_redirect_on_every_candidate_stays_retryable` (both candidates are still tried in one pass),
`the_reported_failure_is_the_transient_one_not_the_last_candidate`. Not a public-ABI change: no FFI or binding
references these types, so no ADR.

**§CD5an - the first next-generation download-engine slice (2026-09-29).** ADR 0038 adds coherent task snapshots and accepted-vs-settled controls; ABI minor 30 appends revision, live network rate, and first-content visibility while preserving the 72-byte status prefix. ADR 0039 initially added one process-wide governor with three concurrent cohort jobs, twelve fetches globally, six per job, a 64 MiB normal encoded+decoded estimate, and exclusive oversized admission under existing stage limits. Both concurrent and serial fetch paths pay global fetch/byte permits; the async provider initially admitted three blocking pipeline runs so queued jobs did not consume blocking-pool threads. §CD5aq records the later increase in pipeline admission without changing the data-plane budgets.

Preparation now uses a cancellation-safe, producer-bounded single-flight cache for Workshop identity and authorized content targets. Login, restore, anonymous-login, and logout invalidate session-scoped Workshop and target caches. Pause while waiting for admission remains resumable; resume without a pending pause is refused; a replacement run becomes visible only after startup succeeds; typed pause/resume events are authoritative after event overflow. Live throughput waits for a 250 ms sample while first-content visibility reacts immediately.

Verification: `./scripts/check.sh` exit 0; `./scripts/check-c.sh` passed ABI layout/symbol/shared+static/version/C-name checks; `./scripts/check-bindings.sh` passed C/C++, .NET, and Node clean consumers. Local Android AAR execution remained unavailable because Gradle 8.12.1 is absent; Windows worker/AAR evidence is the next step.

**§CD5ao - startup is one-shot and byte cost now breaks final-slot contention (2026-09-30).** The governor no longer uses an empty current fetch window as evidence that a task has never started: `TaskState.started` is monotonic for the permit lifetime, so an incumbent whose window drains cannot repeatedly enter the latency lane. The regression test makes the drained incumbent yield to a genuinely new ready task. The first byte-fair slice also tracks checked cumulative encoded+decoded charges per task and, when the final global fetch slot is contested, refuses an expansion from a more heavily charged task while a live lower-charged peer can use it. Existing startup priority, nonblocking partial-window expansion, hard fetch/byte bounds, and exclusive oversized admission remain in force. This is not yet a claim of full weighted DRR: explicit request mailboxes, weights, deficit debt, and actual-cost correction remain later slices.

Windows worker verification at `34afe261e93b54036585f58060ca3f54fe7d7acf`: `SC_WIN_SDK_CHECK=OK`; C ABI layout/runtime/export checks passed with 86 symbols; `SC_WIN_PARTIAL=none`; `SC_WIN_RESULT=OK`. The local source host performed no Rust or Android build for this slice.

**§CD5ap - payload capacity now has linear stage ownership (2026-09-30).** Both concurrent and registered serial tasks participate in one-shot startup fairness. Capacity is no longer carried by an untyped `FetchPermit`: `EncodedLease` owns a queued/fetching/fetched encoded payload, and moves exactly once into `DecodedLease` when the payload leaves the network stage. The decoded lease remains held across the caller's decode, checksum, positioned write, and durable commit, then releases before the next fetch. This fixes the serial path's earlier behavior of releasing the byte permit immediately after network fetch. No chunk bytes cross the API or JNI boundary.

The first Windows test run exposed a real destructor-order defect: `DirectProvider` dropped `TaskPermit` while its `DecodedLease` still accounted one fetch, tripping the governor invariant and failing seven high-level content tests. Field order now makes the decoded lease release first. Final Windows verification at `f5462b0bd5a905445201fae4a2646703c754720b`: `SC_WIN_SDK_CHECK=OK`; C ABI layout/runtime/export checks passed with 86 symbols; `SC_WIN_PARTIAL=none`; `SC_WIN_RESULT=OK`. All builds and tests for this slice ran on the Windows worker; the source host only edited and committed files.

**§CD5aq - eight provider pipeline admissions without widening data-plane budgets (2026-09-30).** The process execution cohort now admits up to eight provider-backed project pipelines. The admission contract is pinned directly at the governor seam: the eighth task is admitted, the ninth waits without consuming a fetch slot or payload-byte capacity, and it enters only after an admitted permit leaves. The existing cancellation test now derives its active and waiting population from `MAX_PROCESS_ACTIVE_TASKS` rather than embedding the former three-task policy. The independent safety ceilings remain twelve active fetches process-wide, six fetches per task, and 64 MiB of normal encoded-plus-decoded estimates; admitting a pipeline does not preallocate any of those resources. Per instruction, this source-only change was not built or tested in this environment.

**2026-10-18 — Account login verification selection on Android.** A physical OnePlus 5T reading showed that the host previously entered a generic code page immediately after the Authentication service listed an email confirmation. The account login path now treats an explicit `None` confirmation as no challenge, polls the attempt's actual status three bounded times before publishing any challenge, requests a remembered persistent login, and keeps email, authenticator-code, and device-confirmation outcomes distinct at the WallHub seam. Synthetic evidence: `cargo test -p sc-content --locked --offline` passed 278/278 after the first status-poll slice; `check-android-aar.sh` subsequently built and ran the AAR unit tests successfully for preview 0.1.114. Device evidence: the host remained in “signing in and checking verification method” during the bounded polls, then rendered the service's explicit email-code challenge; it did not fabricate a signed-in state or silently bypass the service decision. Pressing Back published signed-out and cancelled the pending attempt. No password, code, token, challenge identifier, or raw service capture was recorded.

**2026-10-19 — Typed bounded download recovery and Windows-built Android artifact.** Device evidence separated three formerly flattened outcomes: content-directory unavailability, manifest transport exhaustion, and authenticated session-generation loss. The core now preserves generation loss through concurrent continuation waiters, walks bounded later CDN windows, reserves one live Directory refresh inside the global eight-host/four-window ceiling, caches same-generation refresh results, and admits changed endpoints without retrying exact endpoint identities. ABI minor 44 appends the generation-loss resolution stage and the two preparation failure ordinals; C, Kotlin, Node, and native layout declarations were synchronized. TLS trust/alert and no-eligible-directory answers remain permanent and never weaken certificate/hostname verification or fall back to a same-authority cleartext sibling.

The source host only edited and staged inputs. The LAN Windows worker compiled the optimized ARM64 Rust/JNI AAR `0.1.129` from SDK commit `3c455845b49cbdf33cf10792e899b1726f18fe17`, then built WallHub commit `519f9fd3a67fad6b3b72d391579369f11fdbdf9e`. Final APK job `20261019T094938Z-109130633` succeeded; APK SHA-256 is `e25d182045a48bbb2be97d9ef171b6dfaccfba023e2c12e7fc5f06a6964d41d3`; the AAR SHA-256 is `ae42360467c87d6d0a41ebe5aecc93bd65aaa482d75c1b33ac3a4475db79d16f`. The APK's embedded `libsc_content_ffi.so` byte-matched the staged AAR.

OnePlus 5T replacement-install evidence preserved app data. Retrying Workshop item `3808922316` reused a durable `2,071,066`-byte checkpoint, reached content-servers-ready in `262 ms`, completed `41,956,366` bytes, and emitted SDK `COMPLETED`. A second item `3804689861` completed `174,194,098` bytes at roughly `10–18 MB/s`. Neither run produced `content_servers`, `manifest_fetch(cdn=transport_tls)`, or `session_unavailable` failure. Existing CM `CLOSE-WAIT` sockets remain a separately observed cleanup concern; they are not claimed closed by this recovery slice.

**2026-10-20 — Android enhanced-connectivity control/data-plane evidence and carrier boundary.** SDK commits `1afe364`, `a2c9eeb`, `a047e10`, `45b1b2a`, `22fefa5`, and final conservative-heartbeat commit `be223b2` preserved typed CM Generation loss, separated SteamPipe routing host from virtual TLS/HTTP authority, and carried only the validated non-secret vhost through the authenticated private proxy capability. Windows built AAR `0.1.138`; AAR SHA-256 `814a3fc86c79969a288014476fb7ca449b46a0903b9564051df9d7642ce702a0`. Android final APK job `20261020T141713Z-198103700` succeeded; APK SHA-256 `1defaf9510faaf8b3e0872c812a3a1c36a0419974470d3bbbb63cb69f3cc7813`.

Wi-Fi device `192.168.2.234:33445` completed full enhanced CM, Manifest, and chunk flows. China Mobile NR_SA clean-data device `192.168.2.127:33445` verified enhanced-first onboarding, account login/device confirmation on successful attempts, ContentServer Directory, Depot Key, Manifest Request Code, CDN token, strict TLS manifest decode, first chunk throughput, typed Generation loss, checkpoint-backed replacement, and bounded failure. Persistent device logs also showed the carrier terminating long-lived CM repeatedly in roughly 3–5 seconds even after four Steam CM candidates, strict no-SNI/original-SNI fallback, and an experimental 3-second heartbeat/1-second host pump. The experiment was reverted because it did not alter the outcome. Pure local routing is therefore not claimed to satisfy all mainland direct-network failures; this exact carrier path requires a network-external HTTP CONNECT relay/proxy or VPN/TUN upstream. No secret, token, Guard value, signed URL, or raw service capture was retained.

**2026-10-22 — China Mobile HTTP-only SteamPipe completion and account persistence.** A China Mobile NR_SA clean-data run on PJZ110 used the user-enabled enhanced route, live CM Directory, account WebSocket, and Steam's cell-0 ContentServer records, all of which declared `https_support=unavailable`. SDK releases 0.1.140–0.1.145 established capability-driven HTTP/80 selection, scheme-preserving redirects, bounded authorization-free HTTP delivery-host redirects, password retention across an internal bounded CM failover, and separation of active CDN transport generation from account-session replacement. Unknown/missing capability remains HTTPS-only; no transport failure selects cleartext, and HTTPS hostname/certificate verification was not weakened.

The source host only edited and staged inputs. The LAN Windows worker built final AAR `0.1.145` from SDK commit `003e794` and Android APK job `20261021T155406Z-2506214711` from commit `d6c255c`. AAR SHA-256 is `bfdb4b0cf3263c0f27192035e5fc30f30112f0357c9330889fdb7c0892c39ae1`; APK SHA-256 is `f533c8be105a1c70fc7e8b8a46f240745d4c316f3245afb343fa986c2fc8ccb0`.

Final device task `d98e519f-4d20-4526-903b-89f7dc2d1022` for Workshop `3804689861` completed its first uncached `174,194,098`-byte download. Public target resolution completed, Depot Key was ready at SDK 0.617 s, Manifest Request Code at 0.909 s, CDN tokens at 1.516 s, HTTP-only Manifest fetch at 3.139 s, decode at 3.143 s, all chunks reached `174194098/174194098`, verification ran, and SDK emitted `COMPLETED`. Chunk throughput reached roughly 5–18 MB/s. Credential round-trip logging showed the persisted token byte-for-byte unchanged without exposing it; later route outages preserve signed-in account identity while account operations still wait for an authenticated replacement. No password, Guard code, refresh/session token, Depot Key, CDN token, signed URL, proxy authorization, or raw redirect URL was retained.

A subsequent direct UI inspection corrected the stability claim: a new task could still fail before SDK acquisition when the Android authenticated-session registry silently cleared a dead published generation without notifying its sole recovery owner. Android commit `d73afd7` repaired that host seam without adding another owner. The same failed task then retried on Wi-Fi-off China Mobile, downloaded `56,520,921/56,520,921` bytes, emitted SDK `COMPLETED`, and appeared in the app's completed list as a `53.9 MB` Blue Archive item. Corrected final APK job `20261021T161516Z-220501405` has SHA-256 `4ee49f97ff0118a08912450380753455347804d40c3d12da24db9b8743542a9a`.

**2026-10-22 — Known-ID current user vote read, Windows scoped verification.** Added `workshop_user_vote` through the existing authenticated account CM owner and `PublishedFile.GetUserVoteSummary#1`; this is not enumeration. Independently authored bounded codec constants cite the exact existing locked published-file schema; no external implementation/generated output was copied. Matching no-vote answers are distinct from missing, mismatched, duplicate, contradictory, timeout or authorization failures. Append-only ABI minor 45 adds C/Kotlin/JNI current-vote read; remaining binding parity gaps are documented, not claimed complete.

Windows built ARM64 candidate AAR Maven `0.1.146`, SHA-256 `ac582c2183d9b57466d4be930c8f4382bca12874fda2e749c7b902a12e031e01`. Scoped synthetic tests passed: proto codec 2, core user vote 3, FFI ordinal 1, CM correlated loopback 1, Kotlin conformance 12. MSVC C layout/runtime and 95 dynamic exports passed; static-archive equivalence was explicitly skipped. A first loopback fixture omitted response `target_job_name` and failed strict method matching; the fixture alone was corrected and rerun successfully. Production strict checks were not relaxed. The source host performed no compilation. These are scoped synthetic/build results, not the canonical full gate or live Steam/device success; application and help-site authorization verification remain pending. Help-site HTML discovery belongs to WallHub, not the SDK.

**2026-10-23 — Default-off HTTP vote authentication probe, partial live success.** SDK source `3524e35` adds a bounded existing-owner `Authentication.GenerateAccessTokenForApp` exchange and fixed-origin HTTPS known-ID read behind the default-off `vote-http-probe` feature. No token getter, second login owner, automatic fallback, refresh rotation, or ABI change was introduced. Windows verified default affected-crate all-target compilation; auth codecs 4, exchange loopback 3, default vote 3, mock HTTP helper 6, actual underlying TLS loopback 6 and Kotlin 12 tests passed. Probe AAR `0.1.147-http-probe` SHA-256 `2774cd56f848f7bcabd54a2b55c20b0227706d472828a1c5164146e48c67fa8e` was explicitly labeled test-only.

On the authorized PJZ110 (Wi-Fi off, NR_SA), first device run reached the HTTP stage but timed out at 8 seconds. After the user woke/reconnected the device, one further run returned `UP=1` for the first known-upvoted item through HTTP, then timed out on the second known-downvoted item. Instrumentation overall failed; ADB exit zero is not a test pass. This is one real authenticated HTTP success without a Help-site cookie or a second login, not complete up/down, network-stability, token-lifecycle or enumeration evidence. No further repeated requests were made. The Android production dependency/lock were restored to normal `0.1.146`; device returned to the normal APK without clearing data, and the diagnostic instrumentation package alone was removed. Completing the downvote control requires a more reliable API network supplied by the user. Secrets and raw authenticated captures were not retained.

**2026-10-23 — LAN Wi-Fi HTTP vote comparison passed.** The user moved the same PJZ110 to the LAN endpoint `192.168.2.127:33445`; Wi-Fi reported enabled. The exact previously built diagnostic APK/AAR and explicit single instrumentation test were reused without rebuilding or modifying account votes. Both known-ID reads returned the expected SDK ordinals (`UP=1`, `DOWN=2`), and JUnit reported `OK (1 test)` in 11.875 seconds. The operation used the current app-owned CM identity only to acquire operation-local access credentials; both vote reads were HTTP, with no Help Cookie or second user login. This establishes one authorized up/down comparison in this account/network, not all-account compatibility, token lifecycle, no-vote behavior, stability, or full-history enumeration. Normal APK was reinstalled with data preserved, and only the diagnostic test package was removed.

**2026-10-23 — Default-off Community web-session enumeration probe remained inconclusive.** Independently authored source followed Valve's public `jwt/finalizelogin` plus server-directed transfer behavior using the existing account owner's retained PollAuthSessionStatus refresh credential; direct `steamLoginSecure` synthesis was explicitly rejected. The mutually exclusive `community-web-session-probe` feature added no ABI, second owner, host token/cookie seam, production fallback, or account mutation. It bounded HTTP framing and JSON/HTML parsing, required three matching account identities, accepted only exact first-party HTTPS transfer origins/paths, used only server-issued Community cookies, forced English pagination, and refused unknown totals rather than reporting zero or a first-page count. Windows community compilation, four synthetic tests, supply-chain review, and Android AAR/Kotlin/Java/ELF checks passed; final fixed-stage diagnostic artifact was `0.1.150-community-probe` AAR SHA-256 `9b730c8fa523e847609fb4150d5c04fb6d6559b85d63dc0ad47e0ba5621b2a78`.

On the authorized PJZ110, early runs exposed and corrected only host-side preconditions: missing JUnit runtime, a non-void Kotlin test method, SpongyCastle leaking JUnit 4.12 into app runtime, and WallHub rejecting official login/transfer origins or applying incompatible hidden-SNI acceleration. Exact login/store/help/Community web-session origins were then routed through direct CONNECT while SDK rustls retained original-host verification. The probe reached the official login origin, but the device's same CM owner repeatedly lost and retired authenticated generations (`CM transport failed` / `RemoteClosed`); one pre-existing refresh credential was separately rejected and cleared before the user reauthenticated. The final post-login run again waited through CM recovery and failed without a trustworthy finalize/transfer/page result. No raw authenticated body, Cookie, token, SteamID, item list, HAR or packet capture was retained. The normal `0.1.146` release APK was restored with data preserved and the instrumentation package removed. This evidence does not establish or disprove Community enumeration interoperability; production continues to use the visible Help authorization reader plus known-ID vote verification.

A final user-assisted control cleared WallHub data and completed a fresh Steam login. The diagnostic then loaded the new non-empty credential, reached the fixed `login.steampowered.com` direct tunnel, and initially completed the normal credential round trip. About 1.6 seconds later the CM generation retired; its immediate restore returned `AccessTokenLogon` result `15`, after which the sole owner correctly cleared the refused credential and signed out. The same sequence had occurred with the prior credential. No successful Community page or server Cookie receipt was observed before the generation fence discarded the operation. This makes passing the retained CM refresh credential to `jwt/finalizelogin` unsafe as a production design: the observed flow can coincide with that credential becoming unusable for the owner's next CM restore, and the SDK has no evidenced replacement/rotation contract to adopt. Do not retry, promote, or work around this by synthesizing cookies or guessing token interchangeability. A one-login automatic web session remains unproven and currently non-viable under the SDK's sole-owner/token-lifecycle invariants.
