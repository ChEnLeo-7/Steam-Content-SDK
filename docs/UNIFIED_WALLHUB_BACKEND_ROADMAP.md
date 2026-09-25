# Unified WallHub Backend Roadmap

## Where this stands today

The plan below is the original staged intent; this section is the state, so the two are not confused.
The host-facing frame is framed and published (ADR 0024), and the capability families have landed in
the dependency order the goal fixed:

| Family | State | Frame |
| --- | --- | --- |
| Session | live through the ABI; anonymous logon measured at 1.9 s and an **account logon with a locally entered password measured on 2026-09-24** (`SC_SESSION_ABI_ACCOUNT_OK state=authenticated account_present=true`, no Guard challenge on that run); the signed-in account id is readable through `sc_session_account_id` (ADR 0034) | ADR 0025, ADR 0034 |
| Resolution, manifest, download control | complete, including a host-chosen destination, pause/resume, and a resume that reuses the durable journal | ADR 0026 |
| Range streaming | complete: one manifest file of one authorized depot, read through the same chunk source and cache as downloads | ADR 0028 |
| Manifest file listing | complete: one resolved content identity lists its decoded manifest's files (path, size, flags, chunk count) through the same data plane the range family gates on | ADR 0030 |
| Workshop | scope fixed; the negotiation call, `details`, the paged `search`, the comments read (`Community.GetCommentThread#1`), the comment write, and subscribe landed, and ADR 0033 completed the family with collection children, item tag text, the `VIEWS` counter at ordinal 17, and the three appended rankings. The session-backed provider still reports author items, personal items, and the favourite mutation as unavailable, so those ABI operations stay unreachable | ADR 0029, ADR 0033, `docs/workshop-family-scope.md` |
| Player | complete (ADR 0032): `Player.GetPlayerLinkDetails#1` reads a bounded set of account ids' persona names and avatar hashes, and `Player.GetOwnedGames#1` reads the signed-in account's playtime for one App; the plane sets `capability::PLAYER` and registers the profiles handle as kind 5 | ADR 0032 |
| Host route | a host-supplied CM proxy with an optional authorization, used by the directory fetch and the CM channel | ADR 0027 |
| Device identity | the host supplies a stable seed and the engine derives the `machine_id` Steam's logons carry | ADR 0010, ADR 0031 |

ABI minor is 22 (`sc_workshop_resolve` and `sc_session_refresh_token` took it to 14, the manifest file list to
15, and the host-supplied device seed to 16; the session account identity of ADR 0034 took it to 17, the
Workshop family completion of ADR 0033 to 18, and the player family of ADR 0032 to 19; the VOTED personal list
took it to 20, a page row's `FILE_SIZE` to 21, and the App-scoped details entry point with the personal
request's App word to 22). Verified by earlier runs: the repository's own checks (15 pass, 2 with an
environment skip, 0 fail), 54 FFI tests, C layout/symbol/runtime conformance, and the isolated AAR device
harness on real hardware - which reported, for example,
`SC_ANDROID_WORKSHOP_CAPABILITIES provider=0x23 abi=0x60 known=0x7f`, the three masks being independent
readings rather than constants.

Not yet verified: an app-level signed release install and the download A/B. The LAN build worker is green
again - the full Rust suite passes with `--no-fail-fast`, the C ABI conformance check reports
`SC_WIN_ABI_SYMBOLS=OK` and `SC_WIN_ABI_CONFORMANCE=OK`, and the 0.1.20 AAR builds and publishes - so the
remaining step is an operator-confirmed device cycle rather than a worker repair.

Next, in order: the Android adapter work the deletion rows still wait on, which
`docs/android-workshop-adapter-spec.md` enumerates per method - the comments read, comment write, collection
children, item tags and views, and the Player family all have an SDK entry point now, so what remains there is
the adapter plus the field-level gaps that document still lists (batch details, additional previews, comment
date labels, the VOTED personal list, and page-row file size and interaction state); then the three operations
the installed session-backed provider still refuses - author items, personal items, and the favourite mutation
(`crates/sc-content/src/workshop_session.rs`); then the app-level device verification and the download A/B
once the worker is reset; then the
Webview adapter, whose starting point is recorded in `docs/webview-adapter-scope.md` and whose first
step is the session family plus the engine settings in the Node binding.

The confirmed live-development and integration boundary is binding in
[`ADR 0020`](adr/0020-live-development-and-wallhub-integration-contract.md). This roadmap must not
override its credential, test-limit, platform-order, compatibility, or old-backend deletion rules.

## Goal

Replace the content-related SteamKit2, kSteam, DepotDownloader, Kotlin, Node, and application-local
Rust implementations with one independently maintained Rust core:

```text
WallHub Android Compose UI        WallHub React/Web UI
          |                                |
thin Kotlin adapter              thin Node/HTTP adapter
          |                                |
          +-------- stable command/event ABI --------+
                                                   |
                                  Rust Steam Content Engine
                                                   |
                 session / Workshop / authorization / Depot / CDN
                 download / recovery / cache / random-access stream
```

The result is not one cross-platform GUI. Android may keep Compose, WorkManager, Room, Media3,
Keystore, SAF, notifications, and conversion integration. Webview may keep React, its HTTP API,
Node lifecycle, desktop tray integration, browser playback, and conversion integration. Those layers
must not implement Steam protocol, content authorization, Manifest, Chunk, download recovery, or
Range-cache behavior.

ADR 0016 makes this topology authoritative. A thin Node/N-API layer is transitional; the preferred
desktop end state is a Rust host that embeds the same application service and preserves the React
UI's HTTP contracts. Neither option permits Node-owned Steam behavior.

## Product Completion Definition

The project reaches the requested product state only when all four statements are true:

1. **Two graphical frontends:** Android Compose and React/Web remain independently evolvable UI
   shells.
2. **One Rust application service:** one composition root owns every Steam and content lifecycle.
3. **One stable business API:** every binding maps the same commands, events, handles, errors, and
   capability states.
4. **Small platform adapters:** platform code implements operating-system ports and UI mapping only.

Compilation, preview bindings, or shared codecs alone do not satisfy this definition.

This roadmap is a local-development implementation plan. Publication and support remain blocked by
the legal, provenance, security, supply-chain, and platform evidence gates recorded elsewhere.

## Current Duplicate Backends

Android currently combines:

- kSteam for CM, authentication, Workshop, PICS, Depot Key, Manifest Request Code, Content
  Directory, and CDN authorization;
- Kotlin for Manifest/CDN orchestration, download recovery, and Range streaming;
- `wallhub-rust` for Chunk HTTP, decryption, decompression, verification, and ETC2 conversion.

Webview currently combines:

- Node services and HTTP routes;
- patched SteamKit2/DepotDownloader child processes for authentication, Workshop, download, and
  streaming;
- Node-owned queue, retry, recovery, worker, cache, and Range orchestration.

The SDK already has reusable protocol, Depot, storage, download, stream, runtime, and binding
foundations, but does not yet own the complete live composition.

## Ownership Boundary

The Rust core owns:

- CM Directory discovery, TCP/WSS, TLS policy inputs, jobs, heartbeat, reconnect, and metrics;
- anonymous and account authentication, Guard/QR challenges, refresh-token sessions, and logout;
- account/license/PICS and Workshop service dispatch;
- Workshop ID to App/Depot/Manifest resolution;
- Depot Key, Manifest Request Code, Content Directory, and CDN authorization;
- real Manifest download, validation, filename decryption, and cache;
- CDN selection, token refresh, Chunk fetch/decode/verify, and retry classification;
- download planning, durable checkpointing, recovery, verification, and atomic publication;
- random-access reads, shared cache, prefetch, seek generations, and bounded telemetry;
- stable capability, command, event, error, task, and stream semantics.

Platform adapters own only:

- secure credential storage implementation and device identity source;
- platform trust/proxy/network-change configuration;
- lifecycle scheduling, background execution, and notifications;
- destination/file-picker/export integration;
- Media3 or HTTP Range response adaptation and rendering;
- UI DTO mapping, localization, and product-specific conversion such as MPKG and ETC2.

Keys, refresh tokens, signed URLs, CDN tokens, raw protobuf bodies, and Steam-specific transport
objects must not cross into WallHub UI or business code.

## Dependency-Ordered Stages

### Stage 1: Protocol Bootstrap

- Complete bounded CM Directory HTTPS execution with explicit trust input.
- Add refresh caching, endpoint cooldown/backoff, network-change invalidation, and protocol probing.
- Connect discovery, TCP/WSS failover, anonymous logon, heartbeat, reconnect, and deterministic
  shutdown into one Rust session adapter.
- The current local slice now includes endpoint cooldown/backoff and an anonymous CM session provider
  composed through `ContentEngine`; system trust/proxy ports, protocol probing, and live evidence are
  still required for the stage exit gate.
- Finish deterministic protobuf generation before broadening authenticated/service schemas.

Exit gate: a credential-free controlled smoke test discovers a CM, establishes a verified encrypted
connection, logs on anonymously, survives heartbeat, and shuts down without leaked work.

### Stage 2: Authentication And Account

- Implement password-intent authentication without password persistence.
- Implement email/mobile Guard, device confirmation, QR, cancellation, timeout, and retry.
- Implement refresh-token restore, revocation, logout, account switching, and reconnect.
- Add Android Keystore, Windows Credential Manager, and Linux Secret Service adapters.
- Implement license/package, ownership, profile, and playtime services required by WallHub.

Exit gate: Android and desktop adapters expose the same typed session states and challenges, with
credential-safe restore and permitted live smoke evidence.

### Stage 3: Workshop And Content Resolution

- Implement Workshop search, details, collections, comments, personal lists, subscribe, favorite,
  and comment operations.
- Implement PICS, package/license authorization, Depot Key, Manifest Request Code, Content
  Directory, CDN token, expiration, and refresh.
- Add the high-level `WorkshopId -> ContentAccessGrant` operation so platforms never assemble Steam
  access material.

Exit gate: one Rust API serves both WallHub GUIs and resolves an authorized Workshop item into a
validated App/Depot/Manifest grant.

### Stage 4: Real Depot Data Plane

- Implement real Steam Manifest envelope/signature/metadata and filename decryption.
- Implement bounded asynchronous HTTPS CDN access using host trust/proxy policy.
- Connect CDN access to Chunk decode, checksum, durable cache, download, recovery, and publication.
- Implement asynchronous bounded concurrency and fairness without changing durable checkpoint
  semantics.

Exit gate: one permitted real item downloads, verifies, is interrupted, resumes without redownloading
committed Chunks, and produces byte-identical output on Linux, Windows, and Android ARM64.

### Stage 5: Shared Range Streaming

- Connect the real Manifest/CDN/cache path to `read_at`.
- Share durable Chunk cache between downloads and streams.
- Complete in-flight deduplication, foreground priority, adaptive prefetch, seek cancellation, and
  bounded cache eviction.
- Provide thin Media3 and Node HTTP Range adapters.

Exit gate: startup, sequential playback, seek, cancellation, rebuffer, and cache reuse pass on both
WallHub products against permitted real content.

### Stage 6: Rust Composition And Stable ABI

- Replace externally assembled providers with a Rust-owned composition root.
- Expose high-level session, Workshop, download, recovery, cache, and stream commands.
- Version all ABI structs, commands, events, errors, checkpoints, and cache formats.
- Extend Kotlin/Java and Node bindings with idiomatic async APIs; keep C/C++ and .NET equivalent.

Exit gate: Android and Webview configure platform hooks but do not construct protocol, service, CDN,
download, or stream internals.

### Stage 7: Android Migration

- Add an opt-in SDK implementation behind existing repository interfaces.
- Remove download-layer dependencies on `KSteamSessionRepository`, kSteam `SteamClient`, and raw
  access material.
- Migrate data plane, streams, session, and Workshop in that order with A/B evidence.
- Keep WorkManager, Room, Media3, Keystore, Compose, export, notifications, MPKG conversion, and ETC2
  as platform/product adapters.
- Delete kSteam and duplicated `wallhub-rust` Steam content code only after parity.

Exit gate: the Android application uses the SDK for all Steam content behavior and retains only thin
platform adapters and GUI code.

### Stage 8: Webview Migration

- Add one `SteamContentCore` Node adapter behind existing service composition points.
- Preserve current `/api/*` contracts while mapping them to SDK commands/events.
- Migrate download, Range streaming, session, and Workshop in that order with A/B evidence.
- Keep React, Node HTTP routing, desktop lifecycle, browser rendering, and conversion logic.
- Delete patched DepotDownloader, SteamKit2 query/stream child processes, stderr parsing, duplicated
  queue/recovery/cache logic, and the .NET runtime dependency only after parity.

Exit gate: Webview uses the same Rust engine as Android and its Node backend is a thin HTTP/product
adapter rather than an independent Steam backend.

### Stage 9: Consolidation And Release

- Run cross-platform parity, performance, process-death, network-change, and long-running tests.
- Remove rollback backends after an explicit stabilization period.
- Complete security, legal, privacy, provenance, dependency, SBOM, packaging, and support review.
- Publish only capabilities backed by runtime evidence.

Exit gate: Steam behavior has one implementation, platform code is limited to explicit adapters, and
neither WallHub repository carries an independent Steam protocol/download backend.

## Migration Rules

- Preserve existing Android repository interfaces and Webview HTTP contracts during migration.
- Introduce explicit opt-in backends; never silently fall back across implementations per request.
- Compare final bytes, state/event sequences, errors, resume behavior, memory, first byte/frame, and
  throughput before switching defaults.
- Keep rollback implementations until parity evidence is stable, then delete rather than maintain
  permanent dual backends.
- Do not move GUI state, Android resources, Room entities, HTTP DTOs, or product copy into the SDK.
- Do not expose low-level Steam secrets or protocol types merely to make a platform migration easier.

## External Evidence Gates

Some stages require inputs that cannot be synthesized:

- an owner-authorized Steam account and permitted content;
- interactive Guard/QR confirmation;
- Windows and Android runtime hosts;
- platform credential stores and network/proxy environments;
- formal release/legal/security review.

Code and deterministic fixtures may proceed without these inputs, but affected runtime and support
items remain open until the corresponding evidence exists.

The current implementation can continue through transport hardening and schema/generator work without
credentials. Completing authentication and content authorization requires extending the exact locked
schema closure through individual review. Completing live gates additionally requires an authorized
account, interactive Guard or QR confirmation where requested, and content the developer is entitled
to access. These are evidence inputs, not reasons to fabricate success or weaken TLS/authorization.

## Decided Sequence (2026-09-22, ADR 0023)

The operator set complete replacement of the old backends as the final objective and delegated sequencing.
The stages above stay the dependency order; what changed is how they are cut:

- The host-facing ABI is **framed once** - handle kinds, event envelope, cancellation, buffer ownership, error
  and redaction contract, capability reporting, minor-version negotiation - before any capability family lands.
  ADR 0008 turns a reshaped symbol into a major release, so the frame precedes Stage 6's family work.
- Capability families land in order: **session -> resolution and manifest -> download control -> Range
  streaming -> Workshop**, with diagnostics and redaction in the frame. This is Stage 6 executed in slices
  rather than in one release.
- **Android is the first consumer of every family**; Webview's product adapter (Stage 8) follows once a family
  set is stable, while its Node binding stays mechanically in lockstep with the ABI.
- **Workshop scope is everything the old backend serves today**, because deletion is the test: details, search,
  collections, comments, author, personal, subscribe, favorite, friend filters, persona names, and playtime.
  The player schema path is locked for that reason; the signed-in user's own uploads stay out because no
  Android surface requests them.
- **Windows runtime evidence is deferred** and does not gate this objective (ADR 0011's Windows claim stays
  open until that evidence exists).
- Old implementations are deleted family by family, each behind its own A/B parity record, ending with no
  kSteam, no patched-kSteam build flow, no application-local `wallhub-rust`, and no Webview
  SteamKit2/DepotDownloader processes.
