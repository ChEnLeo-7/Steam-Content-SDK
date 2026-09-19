# Steam Content SDK Agent Development Guide

## 1. Purpose

This document is the implementation guide for an Agent starting a new conversation in the `Steam Content SDK` workspace.

The Agent's job is to build a reusable, cross-platform Steam content framework from an initially empty project. The framework will eventually combine:

- Steam protocol capabilities comparable in scope to the content-related parts of SteamKit2;
- Depot download, verification, update, and recovery capabilities comparable in scope to DepotDownloader;
- first-class random-access and Range streaming capabilities for media applications;
- idiomatic SDKs for Rust, Kotlin/Java, C#, TypeScript/Node, and C/C++.

Read the root `README.md` before making architecture or implementation decisions. It is the current product and architecture charter. Read the root `progress.md` before starting work in a new conversation. It records completed work, accepted decisions, and the next unfinished tasks.

The confirmed live-testing and WallHub integration contract is binding in
[`ADR 0020`](adr/0020-live-development-and-wallhub-integration-contract.md). Read it before any
real-Steam operation, credential-flow work, Android build/deployment, or WallHub migration. It defines
the Linux-then-Android order, bounded live-test limits, local-only secret entry, isolated test roots,
compatibility seams, remote Android build rule, and old-backend deletion gate.

This project is not a request to copy SteamKit2 or DepotDownloader. It is an independent Rust Steam
content core with its own interfaces, persistence formats, tests, and platform model. The owner has
approved a pragmatic public schema route similar to SteamKit's submodule/generation workflow: use
exactly pinned SteamTracking inputs, maintain an independent Rust generator and generated output, and
update through reviewable PRs. SteamKit remains a behavior and black-box reference only.

## 2. Mission

Build one authoritative Steam content core that applications can embed on Windows, Linux, and Android without reimplementing Steam protocol, Depot downloading, recovery, caching, and Range streaming for every platform.

The target product topology is:

```text
Applications and GUIs
        |
Idiomatic language SDKs
        |
Stable native interface
        |
Rust Steam Content Core
        |
Small platform adapters
```

For WallHub, the intended result is:

```text
WallHub shared product/UI
        |
Steam Content SDK
        |
Android / Windows / Linux adapters
```

WallHub should eventually maintain its graphical interface, player integration, background-task entry points, file pickers, export integration, notifications, and secure-storage adapters. Steam session, Workshop, Depot, download, checkpoint, and Range-cache behavior should live in this SDK.

The dependency-ordered end-state plan is maintained in
[`UNIFIED_WALLHUB_BACKEND_ROADMAP.md`](UNIFIED_WALLHUB_BACKEND_ROADMAP.md). Android Compose and the
React/Webview product may remain separate graphical shells, but they must not retain separate Steam
backends. Both consume one Rust composition root through thin Kotlin and Node adapters.

## 3. Success Criteria

The project is not complete merely because it can download one Chunk. A production-ready SDK must demonstrate all of the following:

- one core implementation runs on Windows x86_64, Linux x86_64, and Android ARM64;
- the same Manifest and Chunk fixtures produce byte-identical results on every architecture;
- a real Workshop item can be resolved and downloaded on all three platforms;
- pause, cancellation, process termination, and restart do not redownload committed Chunks;
- Range reading supports startup, sequential playback, seek, stale-prefetch cancellation, and bounded caching;
- network, decode, write, and cache memory are explicitly bounded and observable;
- Kotlin, C#, and TypeScript users do not interact with the C ABI or raw native handles;
- API, ABI, event schema, checkpoint, and cache formats are versioned;
- protocol fixtures, fault-injection tests, cross-language conformance tests, and real-device tests pass;
- security, licensing, dependency provenance, and release supply-chain reviews are complete;
- WallHub can remove its duplicate platform-specific Steam content implementations without losing behavior or reliability.

## 4. Non-Goals

Do not expand the project into a complete Steam desktop client. Unless the root charter changes, the following are out of scope:

- friends and chat;
- voice communication;
- inventory, market, and trading;
- game launching;
- cloud saves and achievements;
- DRM circumvention;
- unauthorized content distribution;
- cross-platform video decoding and rendering;
- bypassing Android, Windows, Linux, Steam, or store security policies.

The first stable scope is Steam content access, Workshop, Depot download, reliable recovery, and byte-range streaming.

## 5. Authoritative Sources

Use sources in this order:

1. Public Valve and Steamworks documentation.
2. Legally obtained protocol observations and sanitized fixtures.
3. Public protocol schemas with documented provenance and the owner-approved open-source development route.
4. Independently written conformance tests.
5. Reference behavior from mature implementations, used for black-box comparison where appropriate.

SteamKit2 and DepotDownloader are useful references, but their source licenses must not be ignored:

- SteamKit2 is LGPL-licensed;
- DepotDownloader is GPL-licensed;
- this project must not copy GPL implementation code into a permissively licensed core;
- copied implementation code, generated C# output, constants, and fixtures are forbidden; independently
  generated Rust types require exact schema provenance, hash locks, and generated-output notices;
- formal release requires professional licensing and Steam terms review.

When uncertain whether material can be incorporated, stop and record the question in an ADR or issue. Do not silently paste implementation code.

## 6. Required Engineering Behavior

An Agent working in this project must follow these rules.

### 6.1 Start with repository state

At the beginning of every new conversation:

1. Read `README.md`.
2. Read `progress.md`.
3. Read any `AGENTS.md` files in scope.
4. Inspect the current workspace and Git status.
5. Inspect recent commits if the directory is a Git repository.
6. Select the first unfinished, unblocked task from the current milestone.
7. State the narrow objective and verification command before implementing it.

Do not infer completion from documentation. Verify code and tests directly.

### 6.2 Use vertical slices

Prefer the smallest end-to-end capability that proves an architectural seam. Good examples:

- parse one sanitized Manifest fixture through the public Rust interface;
- decode and verify one legal Chunk fixture on all supported architectures;
- download one Chunk from a local fault-injection server, checkpoint it, terminate, and resume;
- expose one asynchronous download event stream through the C ABI and Kotlin wrapper;
- serve one bounded byte range from the stream engine into a Media3 test adapter.

Avoid creating every crate, interface, and binding as an empty shell before any behavior works.

### 6.3 Build a feedback loop first

Every implementation task needs a concrete pass/fail signal. Before changing core behavior, identify one command that:

- exercises the affected interface;
- catches the exact failure or missing capability;
- is deterministic;
- runs without manual interaction when possible;
- can be used in CI.

Examples:

```bash
cargo test -p steam-depot manifest_fixture
cargo test -p steam-download resume_after_process_stop
cargo test -p steam-content-ffi abi_conformance
./conformance/run-bindings.sh kotlin download-events.json
```

Exact commands will evolve with the repository. Update this document and `progress.md` when canonical commands are established.

### 6.4 Preserve deep module seams

Each public module should hide substantial complexity behind a small interface. Do not expose Steam transport details to application callers merely because they exist internally.

Examples of details hidden by the high-level interface:

- CM endpoints;
- Steam Job IDs;
- protobuf messages;
- Depot Keys;
- Manifest Request Codes;
- CDN Tokens;
- Chunk IDs;
- compression formats;
- checkpoint files;
- retry ordering;
- native handle management.

Use internal seams for testing low-level behavior. Do not enlarge the public interface solely to test implementation details.

### 6.5 Keep platform types out of the core

Public core models must not contain:

- Android `Context`, `Uri`, `Parcel`, or WorkManager types;
- Media3 or ExoPlayer types;
- Node request, response, stream, or Buffer types;
- C# `Task` or .NET runtime objects in the C ABI;
- Windows HANDLE or Linux file descriptor assumptions in high-level models;
- GUI toolkit types.

Platform bindings translate these types at the edge.

### 6.6 Do not overclaim support

Use explicit maturity labels:

- `experimental`;
- `preview`;
- `supported`;
- `deprecated`.

A platform is not supported because it compiles. A feature is not supported because a happy-path test passes once. Update the capability matrix only after the documented test gate succeeds.

### 6.7 Update the handoff continuously

After completing a meaningful milestone:

- update `progress.md` with evidence;
- mark completed TODOs;
- add newly discovered risks or decisions;
- list exact commands run and their results;
- identify the next narrow task.

Do not leave the next Agent to reconstruct state from chat history.

## 7. Target Architecture

```text
┌──────────────────────────────────────────────────────────────┐
│ Applications                                                 │
│ WallHub / GUI / CLI / Servers / Third-party tools            │
└──────────────────────────────┬───────────────────────────────┘
                               │
┌──────────────────────────────▼───────────────────────────────┐
│ Idiomatic SDKs                                               │
│ Rust │ Kotlin/Java │ C# │ TypeScript/Node │ C/C++           │
└──────────────────────────────┬───────────────────────────────┘
                               │ Versioned native interface
┌──────────────────────────────▼───────────────────────────────┐
│ High-level Steam Content Engine                              │
│ Session │ Workshop │ Downloads │ Streams │ Cache             │
└───────────────┬────────────────┬────────────────┬────────────┘
                │                │                │
┌───────────────▼──────┐ ┌───────▼────────┐ ┌─────▼────────────┐
│ Steam Services      │ │ Depot Engine    │ │ Range Stream     │
│ Auth/UM/PICS        │ │ Manifest/Chunk  │ │ readAt/Prefetch  │
│ Workshop/Directory │ │ Download/Resume │ │ Seek/Cache       │
└───────────────┬──────┘ └───────┬────────┘ └─────┬────────────┘
                └────────────────┼────────────────┘
                                 │
┌────────────────────────────────▼─────────────────────────────┐
│ Steam Protocol Core                                          │
│ CM Discovery │ TCP/WSS │ Framing │ Jobs │ Heartbeat │ Proto  │
└────────────────────────────────┬─────────────────────────────┘
                                 │
┌────────────────────────────────▼─────────────────────────────┐
│ Transport and Runtime                                        │
│ HTTP/TLS │ DNS │ Proxy │ Scheduler │ Memory │ Telemetry       │
└────────────────────────────────┬─────────────────────────────┘
                                 │ Platform interfaces
          ┌──────────────────────┼──────────────────────┐
          │                      │                      │
┌─────────▼─────────┐  ┌─────────▼─────────┐  ┌────────▼──────────┐
│ Android Adapter   │  │ Windows Adapter   │  │ Linux Adapter     │
│ Lifecycle/Storage│  │ Storage/Credentials│ │ Storage/Secrets   │
└───────────────────┘  └───────────────────┘  └───────────────────┘
```

## 8. Proposed Workspace

Do not create all directories without an active vertical slice. This is the intended destination:

```text
Steam Content SDK/
├── Cargo.toml
├── crates/
│   ├── steam-types/
│   ├── steam-proto/
│   ├── steam-transport/
│   ├── steam-session/
│   ├── steam-services/
│   ├── steam-depot/
│   ├── steam-download/
│   ├── steam-stream/
│   ├── steam-storage/
│   ├── steam-runtime/
│   ├── steam-content/
│   └── steam-content-ffi/
├── bindings/
│   ├── kotlin/
│   ├── java/
│   ├── dotnet/
│   ├── node/
│   └── cpp/
├── adapters/
│   ├── android/
│   ├── windows/
│   └── linux/
├── examples/
├── fixtures/
├── conformance/
├── docs/
└── tools/
```

### Module responsibilities

`steam-types`

- stable IDs and value objects;
- public errors, events, states, and capability descriptors;
- no networking, filesystem, async runtime, GUI, or platform dependencies.

`steam-proto`

- generated Steam message types;
- reproducible schema provenance and generation scripts;
- no hand-edited generated files without an accompanying generator fix.

`steam-transport`

- CM TCP and WebSocket transports;
- HTTP, TLS, DNS, and proxy abstractions;
- cancellation and network-change handling;
- no account, Workshop, or download policy.

`steam-session`

- connection state;
- authentication and Steam Guard challenges;
- token restore;
- heartbeat, reconnect, Job correlation, and callback routing.

`steam-services`

- Unified Messages;
- PICS and licenses;
- Workshop services;
- Content Directory, Depot Key, Manifest Request Code, and CDN Token.

`steam-depot`

- Manifest model and parser;
- safe filename processing;
- Chunk metadata;
- AES, LZMA, Zstd, ZIP, checksum, and file-hash behavior;
- no task queue or GUI progress.

`steam-download`

- file plans;
- Chunk reuse and incremental update;
- staged random-access writes;
- checkpoint and crash recovery;
- network/decode/write pipeline and scheduling;
- structured progress and retry events.

`steam-stream`

- byte-range to Chunk mapping;
- random-access reads;
- foreground/prefetch priority;
- overlap deduplication;
- seek cancellation;
- read-through and bounded cache;
- adaptive buffering inputs and decisions.

`steam-storage`

- random-access source and sink interfaces;
- atomic file and checkpoint stores;
- default desktop filesystem implementation;
- platform storage implementations remain in adapters when necessary.

`steam-runtime`

- engine lifecycle;
- task and stream handles;
- command and event routing;
- capability queries;
- runtime-wide scheduling and memory governance.

`steam-content`

- high-level Rust developer interface;
- composes session, Workshop, downloads, streams, and cache;
- should be the interface used by the Rust examples and most Rust applications.

`steam-content-ffi`

- versioned C ABI;
- panic containment;
- handle validation;
- buffer ownership;
- no product behavior that is absent from the Rust API.

## 9. Public Interface Strategy

### 9.1 High-level interface

The default developer path should look conceptually like:

```text
create engine
-> authenticate or restore session
-> query Workshop
-> start download or open stream
-> consume typed events
-> close handles
```

Primary concepts:

```text
SteamContentEngine
SteamAccount
WorkshopClient
DownloadManager
DownloadTask
PlaybackStream
ContentCache
```

### 9.2 Advanced content interface

Expose advanced controls only in a separate layer:

```text
DepotSession
DepotManifest
DownloadPlan
ChunkSource
RangeStream
CheckpointStore
StorageProvider
RetryPolicy
SchedulingPolicy
```

This layer is appropriate for download managers, caching proxies, media servers, and testing tools.

### 9.3 Protocol interface

The low-level protocol interface may expose:

```text
SteamConnection
SteamSession
SteamJob
UnifiedMessageClient
ContentDirectoryClient
```

Mark this interface as lower stability than the content interface. Internal Steam protocol changes should not require ordinary application developers to rewrite their integrations.

## 10. C ABI Rules

The C ABI is the compatibility foundation for non-Rust bindings, not the recommended end-user interface.

Use:

- opaque numeric or pointer handles with runtime validation;
- fixed-width integer types;
- explicit UTF-8 lengths;
- explicit allocation and release functions;
- caller-owned buffers where practical;
- structured status and error queries;
- ABI version negotiation;
- command submission and event polling;
- no unwinding across the ABI.

Never expose directly:

- Rust struct layout;
- Rust `Future`, `Stream`, trait object, `String`, or `Vec` layout;
- C++ classes;
- Java or C# objects;
- uncaught Rust panics;
- memory whose ownership is ambiguous between runtimes.

Initial conceptual interface:

```c
sc_status sc_abi_version(sc_version* out);
sc_status sc_engine_create(const sc_engine_options*, sc_engine_handle* out);
sc_status sc_command_submit(sc_engine_handle, const sc_command*, sc_task_handle* out);
sc_status sc_event_poll(sc_engine_handle, sc_event_buffer* out, uint32_t timeout_ms);
sc_status sc_stream_read(sc_stream_handle, uint64_t position, uint8_t* data, size_t capacity, size_t* written);
void sc_task_cancel(sc_task_handle);
void sc_handle_release(sc_handle);
```

Do not freeze these names before an ABI ADR and a small conformance implementation exist.

## 11. Language Binding Requirements

### Kotlin and Java

- publish an AAR containing supported Android native libraries;
- hide JNI and `System.loadLibrary`;
- expose `suspend`, `Flow`, and typed sealed events in Kotlin;
- expose `CompletableFuture` and listener or publisher interfaces for Java;
- use direct or reusable buffers for large reads;
- map explicit close to `Closeable`/`AutoCloseable`;
- document dispatcher and callback threading;
- support Android process-death reconstruction from persisted SDK state.

### C#

- publish a NuGet package with RID-specific native assets;
- expose `Task`, `IAsyncEnumerable`, `CancellationToken`, and `IAsyncDisposable`;
- use `SafeHandle` for native handles;
- do not leak P/Invoke details into application code;
- support Windows and Linux before claiming general .NET support.

### TypeScript and Node

- use N-API rather than a Node-version-specific ABI;
- publish prebuilt binaries for supported Node platforms;
- expose `Promise` and `AsyncIterator`;
- integrate cancellation with `AbortSignal`;
- stream events and bytes without unbounded Buffer accumulation;
- do not require ordinary users to install Rust or a C++ toolchain.

### C++

- provide a CMake package and versioned headers;
- use RAII wrappers over C handles;
- provide explicit error and cancellation types;
- avoid exceptions crossing the C ABI;
- support caller-provided executors or event polling where practical.

### Rust

- expose normal async Rust types;
- provide feature flags for optional protocol, Workshop, download, and stream capabilities;
- avoid forcing FFI compromises into the native Rust interface;
- publish documentation and runnable examples.

## 12. Unified Domain Models

Define these before full protocol work:

```text
WorkshopId
AppId
DepotId
ManifestId
ChunkId

WorkshopSummary
WorkshopDetail
WorkshopQuery
WorkshopPage
WorkshopInteraction

SessionState
AuthenticationChallenge
CapabilitySet

DownloadRequest
DownloadTaskState
DownloadEvent
DownloadProgress

StreamRequest
PlaybackDemand
StreamState
CacheState

SdkError
ErrorCode
RetryAdvice
```

Use 64-bit types for file sizes, offsets, byte counters, and Steam IDs where required. Do not use floating-point values as the authoritative source for progress or identity.

Unknown, absent, unsupported, and denied values must remain distinguishable.

## 13. Download State and Progress Semantics

Recommended states:

```text
Queued
Resolving
Authenticating
Downloading
Paused
Verifying
Committing
Completed
Failed
Cancelled
```

Recommended events:

```text
TaskCreated
PhaseChanged
AuthenticationRequired
ManifestResolved
ChunkProgress
ThroughputUpdated
RetryScheduled
CheckpointCommitted
Paused
Resumed
Completed
Failed
Cancelled
```

Progress must distinguish:

- compressed network bytes received;
- decoded content bytes;
- bytes written but not durably committed;
- committed and resumable bytes;
- cache bytes;
- duplicate bytes caused by retry, cancellation, or overlapping ranges.

Never overload one `downloadedBytes` field with all of these meanings.

## 14. Error Model

Applications must never parse log messages to control behavior.

Initial stable error families:

```text
AuthenticationRequired
GuardCodeRequired
DeviceConfirmationRequired
SessionExpired
LicenseMissing
WorkshopNotFound
WorkshopAccessDenied
DepotNotFound
DepotAccessDenied
ManifestUnavailable
CdnUnavailable
NetworkTimeout
NetworkChanged
ProxyFailure
StorageFull
StorageUnavailable
CheckpointInvalid
ContentCorrupted
UnsupportedCompression
Cancelled
InternalError
```

Each error should include:

- stable code;
- developer-facing summary;
- retryability;
- recommended action;
- optional causal diagnostics;
- sanitized context.

Do not expose credentials, Guard codes, Refresh Tokens, CDN Tokens, or signed URLs in errors.

## 15. Storage and Recovery Rules

The core storage model must support:

- random access;
- explicit synchronization;
- atomic replacement where available;
- durable checkpoint publication;
- file identity and length checks;
- corruption detection;
- cleanup of abandoned temporary files;
- restart without trusting in-memory state.

The checkpoint format must bind committed work to:

- format version;
- App, Depot, and Manifest identity;
- file identity;
- Chunk identity, offset, compressed length, uncompressed length, and checksum;
- durability boundary.

Only mark a Chunk committed after the corresponding output bytes have crossed the documented durability boundary. A progress event must not imply resumability unless that commit has occurred.

Android Storage Access Framework destinations should not be assumed to support high-throughput random writes. The expected Android flow is:

```text
app-private random-access staging
-> verify and atomically complete SDK task
-> host exports through SAF or MediaStore
```

## 16. Pipeline and Performance Rules

The download engine must own separate bounded stages:

```text
Network stage
  active bodies + compressed buffers

Decode stage
  encrypted input + decrypt/decompress workspace

Write stage
  verified decoded buffers awaiting storage
```

Do not hold a maximum whole-Chunk reservation from request start until disk completion. That pattern allows a slow writer to collapse network concurrency.

Track at minimum:

- configured request limit;
- actual active response bodies and peak;
- per-host active requests;
- network-budget wait;
- decode queue, active count, and duration;
- write backlog and duration;
- checkpoint duration;
- compressed network throughput;
- decoded throughput;
- committed throughput;
- retry count and duplicate bytes;
- cache hit, miss, and eviction;
- stream seek and cancelled waste.

Timeouts must distinguish:

- DNS/connect;
- TLS and response headers;
- first byte;
- no progress;
- dynamic total deadline based on Chunk size and observed throughput.

Do not use one short fixed call timeout for every Chunk size and network condition.

## 17. Stream Engine Rules

The stream engine returns bytes; it does not render video.

Required semantics:

- `readAt(position, destination)`;
- range-to-Chunk mapping;
- foreground demand over background prefetch;
- in-flight Chunk and overlapping-range deduplication;
- stale prefetch cancellation after seek;
- bounded memory and disk cache;
- initial head, tail, and contiguous-data planning;
- adaptive target buffer from throughput and playback demand;
- complete-file cache mode;
- cache format versioning;
- read-through after each verified Chunk, without waiting for a large extent to complete;
- deterministic close and cancellation.

Platform examples translate the stream to:

- Android Media3 `DataSource`;
- Node HTTP Range responses;
- Windows/Linux player-specific random access.

## 18. Security Baseline

Before accepting external input:

- validate all Manifest and message lengths;
- cap file, Chunk, and object counts;
- check integer overflow in every size and offset calculation;
- reject path traversal, absolute paths, device paths, and unsafe symlink behavior;
- use unpredictable temporary names;
- avoid following untrusted links during extraction or commit;
- verify content length and checksum before publication;
- contain panics and exceptions at every language boundary;
- redact credentials and signed tokens from logs;
- make trust stores and proxy policy explicit;
- use platform secure stores through injected interfaces;
- define a vulnerability disclosure process before public release.

## 19. Protocol and Schema Maintenance

Steam is not a stable public protocol SDK. Protocol maintenance is a permanent project responsibility.

Create a reproducible pipeline:

```text
pinned schema inputs
-> provenance verification
-> deterministic code generation
-> generated Rust message types
-> service descriptors
-> sanitized fixtures
-> protocol conformance tests
```

Rules:

- pin every schema input to a version or content hash;
- record source URL, license, and retrieval date;
- never edit generated output without updating the generator;
- review generated diffs;
- keep high-level interfaces independent of message layout;
- run offline fixture tests for every schema update;
- run minimal real-service smoke tests through a credential-safe process;
- never commit account secrets or raw credential-bearing captures.

## 20. Initial Platform Matrix

Target order:

| Platform | Architecture | Initial artifact | Priority |
|---|---|---|---|
| Windows | x86_64 | DLL, CLI, bindings | P0 |
| Linux glibc | x86_64 | SO, CLI, bindings | P0 |
| Android | ARM64 | SO and AAR | P0 |
| Linux glibc | ARM64 | SO and CLI | P1 |
| Windows | ARM64 | DLL and bindings | P1 |
| Android | ARMv7 | SO and AAR | P1 |
| Android emulator | x86_64 | SO and AAR | P1 |
| Linux musl | x86_64/ARM64 | SO and CLI | P2 |
| macOS | ARM64/x86_64 | dylib and bindings | P2 |

Do not claim P1 or P2 targets until P0 architecture and conformance tests are stable.

## 21. Development Roadmap

### Milestone 0: Repository and governance foundation

Objective: establish reproducible development without prematurely designing every interface.

TODO:

- [ ] Initialize Git if the directory is still outside a repository and the owner approves.
- [ ] Add `AGENTS.md` with repository-specific commands and safety rules.
- [ ] Add the root Cargo workspace with only the crates needed by the first vertical slice.
- [ ] Choose and document license intent; do not publish until legal review is complete.
- [ ] Add `CONTRIBUTING.md`, `SECURITY.md`, and `CODE_OF_CONDUCT.md` when public collaboration begins.
- [ ] Add formatting, lint, test, dependency audit, and secret scanning CI.
- [ ] Establish supported Rust toolchain and MSRV policy.
- [ ] Add ADR template and create ADRs for unresolved foundational decisions.
- [ ] Define fixture provenance and secret-removal policy.
- [ ] Define naming and trademark policy before publishing packages.

Exit gate:

- a clean clone can run one documented check command;
- CI runs the same command;
- no unlicensed protocol fixture or copied implementation is present.

### Milestone 1: Depot fixture vertical slice

Objective: prove a small shared core before implementing live Steam sessions.

TODO:

- [ ] Create `steam-types` only if the vertical slice needs shared public types.
- [ ] Create `steam-depot` with safe Manifest and Chunk models.
- [ ] Establish one sanitized Manifest fixture with provenance.
- [ ] Establish legal Chunk fixtures for every supported compression form available.
- [ ] Parse Manifest structure with strict count, length, and overflow limits.
- [ ] Implement safe filename/path normalization independent of host filesystem paths.
- [ ] Implement Chunk checksum verification.
- [ ] Implement AES decryption required by the fixture.
- [ ] Implement LZMA, Zstd, and ZIP paths incrementally, each with its own fixture.
- [ ] Verify byte-identical output against an independently obtained expected hash.
- [ ] Add fuzz/property tests for malformed Manifest and Chunk inputs.
- [ ] Run the same fixture tests on Windows x86_64, Linux x86_64, and Android ARM64.

Exit gate:

- all P0 targets produce identical parsed models and decoded bytes;
- malformed input cannot trigger unbounded allocation, path traversal, panic across FFI, or unchecked overflow;
- fixture provenance is documented.

### Milestone 2: Reliable local download engine

Objective: implement DepotDownloader-like file planning and recovery against a controlled local server.

TODO:

- [ ] Define `DownloadRequest`, `DownloadTaskState`, `DownloadEvent`, and `SdkError`.
- [ ] Implement file planning from a parsed Manifest.
- [ ] Implement random-access staging writes.
- [ ] Implement versioned, Manifest-bound Chunk checkpoint format.
- [ ] Mark progress and durability separately.
- [ ] Implement network, decode, and write stages with separate budgets.
- [ ] Add task cancellation and deterministic resource release.
- [ ] Add pause and resume without restarting committed Chunks.
- [ ] Add full-file verification and atomic completion.
- [ ] Add disk-space preflight and abandoned-temp cleanup.
- [ ] Build a local HTTP fault server supporting delays, stalls, truncation, wrong lengths, and failures.
- [ ] Test restart after process termination at every durability boundary.
- [ ] Test multiple files, out-of-order Chunk completion, and slow writes.
- [ ] Add throughput and queue telemetry.

Exit gate:

- a deterministic local fixture download survives cancellation and process restart;
- committed Chunks are not fetched again;
- memory remains within configured stage budgets;
- fault-injection tests cover all defined retry classes.

### Milestone 3: Rust Steam schema and protocol foundation

Objective: adapt SteamKit's public submodule/generator/update workflow to an independently written
Rust protocol implementation.

TODO:

- [x] Record the owner-approved public-schema development route and release review boundary.
- [x] Add the minimum exact schema paths and complete import closure to the schema lock.
- [x] Fetch pinned SteamTracking inputs into ignored `target/schema-inputs/` and verify hashes.
- [~] Choose and pin the Rust protobuf runtime, generator, compiler, and tool hashes. The bounded
  metadata generator, Node/rustfmt lock, and output hash are pinned; exact Rust compiler policy and
  complete runtime coverage remain open.
- [~] Create `sc-proto` with generated schema metadata isolated from high-level interfaces; complete
  generated message codecs remain deferred.
- [ ] Generate and compare heartbeat/ClientHello against current independent wire codecs.
- [x] Add deterministic generation and generated-output drift checks.
- [ ] Add a scheduled/update PR workflow modeled on SteamKit's protobuf update flow.
- [x] Add bounded `EMsgMulti` expansion and typed message dispatch.
- [x] Keep SteamKit implementation code, generated C#, captures, and fixtures outside this tree.

Exit gate:

- exact schema inputs and generator are reproducible offline;
- generated Rust is independently maintained and conformance-tested;
- no SteamKit implementation code or generated C# is copied;
- formal release/legal review remains explicitly separate from development approval.

### Milestone 4: Live Depot access with Rust control plane

Objective: replace externally supplied Depot access material with the Rust Steam content control plane.

The caller may temporarily supply:

- App ID;
- Depot ID;
- Manifest ID;
- Depot Key;
- Manifest Request Code;
- CDN directory and token information.

TODO:

- [ ] Implement Steam CDN URL and request model.
- [ ] Implement content-length validation.
- [ ] Implement CDN candidate selection and active-load accounting.
- [ ] Implement authorization token refresh hook.
- [ ] Implement connect, first-byte, no-progress, and dynamic deadline policy.
- [ ] Add proxy and trust-provider interfaces.
- [ ] Implement async HTTP/TLS/DNS/WSS transport and CM receive loop.
- [ ] Implement anonymous/session login and reconnect.
- [ ] Implement PICS/license, Depot Key, Manifest Code, Content Directory, and CDN Token services.
- [ ] Parse a permitted real Steam Manifest.
- [ ] Download a permitted test Depot on Windows, Linux, and Android ARM64.
- [ ] Compare output hashes with a trusted reference result.
- [ ] Capture only sanitized metrics and fixtures.

Exit gate:

- the same real content downloads correctly through the shared core on all P0 targets;
- no platform uses a separate download implementation;
- retry and timeout behavior is measurable and bounded.

### Milestone 5: Range stream engine

Objective: make random-access streaming a first-class core capability.

TODO:

- [ ] Define `StreamRequest`, `PlaybackDemand`, `StreamState`, and cache models.
- [ ] Implement `readAt` over cached and missing Chunks.
- [ ] Deduplicate identical and overlapping work.
- [ ] Add foreground and prefetch priorities.
- [ ] Add seek generation and stale-work cancellation.
- [ ] Add initial head, tail, and contiguous prefetch plan.
- [ ] Add read-through after each verified Chunk.
- [ ] Add adaptive buffering from observed throughput and playback feedback.
- [ ] Add bounded cache, atomic entries, validation, LRU, and complete-file mode.
- [ ] Add Node HTTP Range example.
- [ ] Add Android Media3 example.
- [ ] Add deterministic seek, cancellation, and rebuffer simulations.

Exit gate:

- sequential playback and seek work against fixtures and a permitted real video item;
- foreground reads preempt stale background work;
- cache and memory stay within configured budgets;
- Android and Node adapters use the same Rust stream core.

### Milestone 6: Steam protocol foundation

Objective: remove the need for externally supplied Depot access material.

TODO:

- [ ] Establish protobuf/schema generation pipeline and provenance.
- [x] Implement bounded, schema-free CM discovery policy.
- [x] Implement bounded TCP and WebSocket framing.
- [x] Implement connection state, heartbeat, reconnect, and host-owned session orchestration.
- [x] Implement Job ID and request/response correlation.
- [x] Add schema-free content-access orchestration and validated CDN handoff.
- [ ] Implement anonymous login first.
- [ ] Implement typed service invocation.
- [ ] Implement PICS/license operations needed for content access.
- [ ] Implement Depot Key request.
- [ ] Implement Manifest Request Code.
- [ ] Implement Content Directory and CDN Token operations.
- [x] Add protocol recording/replay harness using synthetic, schema-free fixtures.
- [ ] Add differential behavior tests against a trusted implementation where legally appropriate.

Exit gate:

- anonymous or otherwise permitted content access can be resolved entirely by this SDK;
- disconnect and reconnect do not corrupt outstanding job state;
- all secrets remain outside fixtures and logs.

### Milestone 7: Account authentication

Objective: support real account-owned content safely.

TODO:

- [ ] Define structured authentication challenges.
- [~] Implement account login without storing plaintext passwords. The Rust provider now obtains a
  password from a host-owned port, encrypts it with the reviewed RSA scheme, polls Authentication, and
  hands the access token to CM; secure-store and live evidence remain.
- [~] Implement email and mobile Guard flows. Typed challenge events and code submission are present;
  mobile confirmation approval and QR remain separate.
- [~] Implement device confirmation and QR login if protocol support is ready. Device confirmation is
  surfaced and polled without claiming automatic approval; QR is not implemented.
- [ ] Implement Refresh Token restoration.
- [x] Define `CredentialStore` and `DeviceIdentityProvider` contracts.
- [ ] Provide Android Keystore, Windows Credential Manager, and Linux Secret Service examples.
- [ ] Add explicit logout and token revocation behavior.
- [ ] Test account switching, expired sessions, reconnect, and revoked tokens.
- [ ] Conduct focused credential and log-redaction security review.

Exit gate:

- authentication works without console-text parsing;
- host applications receive typed challenges;
- no credential is persisted without host policy and secure-store participation.

### Milestone 8: Workshop services

Objective: provide the content-oriented Workshop interface required by WallHub and third-party applications.

TODO:

- [ ] Define Workshop query and result models independent of one Steam data source.
- [ ] Implement details by ID.
- [ ] Implement search, sort, filters, and pagination.
- [ ] Implement author and personal-content queries.
- [ ] Implement comments.
- [ ] Implement subscription and favorite state operations.
- [ ] Report source, field availability, degradation, and authorization requirements.
- [ ] Add stable error mapping and rate-limit behavior.
- [ ] Add recorded response fixtures and mapping tests.

Exit gate:

- WallHub's required browse, details, personal library, subscription, and favorite flows can use one SDK interface on every P0 platform.

### Milestone 9: Stable C ABI

Objective: expose proven core behavior, not speculative empty interfaces.

TODO:

- [ ] Write ABI ADR after Rust high-level interfaces have exercised real use cases.
- [ ] Define version negotiation.
- [ ] Define handle ownership and thread safety.
- [ ] Define command and event representation.
- [ ] Define caller-owned and SDK-owned buffer rules.
- [ ] Contain all panics and map errors.
- [ ] Add invalid-handle and double-release tests.
- [ ] Add symbol and binary compatibility checks.
- [ ] Add C example that downloads and resumes a local fixture.

Exit gate:

- C integration works without undefined ownership;
- ABI conformance tests run on all P0 targets;
- public symbols and structs are versioned and documented.

### Milestone 10: Idiomatic language SDKs

Objective: make Rust implementation details invisible to ordinary developers.

TODO:

- [ ] Kotlin/Java AAR with Android ARM64 support.
- [ ] Kotlin `suspend` and `Flow` wrappers.
- [ ] Java `CompletableFuture` and event wrappers.
- [ ] C# NuGet with `SafeHandle`, `Task`, `IAsyncEnumerable`, and cancellation.
- [ ] Node N-API package with prebuilds, `Promise`, `AsyncIterator`, and `AbortSignal`.
- [ ] C++ RAII package.
- [ ] Rust crate documentation and feature flags.
- [ ] Cross-language conformance fixtures.
- [ ] Package installation smoke tests from empty sample projects.
- [ ] Ten-minute Quick Start for every supported language.

Exit gate:

- sample developers do not touch JNI, P/Invoke, N-API internals, or raw C handles;
- every binding produces equivalent task state and error behavior;
- users do not need a Rust toolchain for prebuilt packages.

### Milestone 11: Public v1.0 and WallHub migration

Objective: prove the SDK as a product dependency.

TODO:

- [ ] Integrate an opt-in SDK backend into WallHub Android.
- [ ] Integrate the SDK into WallHub Windows/Linux or a replacement shared desktop UI.
- [ ] Run A/B tests against existing Android and DepotDownloader backends.
- [ ] Verify download speed, memory, first-byte, first-frame support, resume, and correctness.
- [ ] Migrate WallHub Workshop, download, and stream flows incrementally.
- [ ] Keep rollback adapters until production evidence is stable.
- [ ] Publish full API reference, examples, migration guide, and changelog.
- [ ] Publish SBOM, checksums, symbols, source binding, and license notices.
- [ ] Complete security, privacy, legal, and supply-chain review.
- [ ] Remove duplicate WallHub core implementations only after parity verification.

Exit gate:

- WallHub uses the SDK in production on Windows, Linux, and Android;
- third-party samples use public packages only;
- v1.0 compatibility and support promises are documented and tested.

## 22. Immediate TODO List

This is the recommended starting queue for a new implementation conversation. Complete in order unless an ADR establishes a reason to reorder.

### Foundation

- [ ] Confirm whether this directory should become an independent Git repository or part of a parent monorepo.
- [ ] Choose a temporary internal crate prefix that does not create a trademark or package-name commitment.
- [ ] Decide initial license intent and document that publication is blocked pending legal review.
- [ ] Pin the Rust toolchain.
- [ ] Create the minimal Cargo workspace.
- [ ] Add CI for Linux formatting, Clippy, tests, dependency audit, and secret scanning.
- [ ] Add Windows CI.
- [ ] Add Android ARM64 cross-build CI before claiming Android support.

### First vertical slice

- [ ] Define fixture provenance policy.
- [ ] Select one legal, sanitized Depot Manifest fixture.
- [ ] Select one legal, sanitized encrypted Chunk fixture and expected decoded hash.
- [ ] Write a failing parser/decoder conformance test.
- [ ] Implement only the models and parser required by that test.
- [ ] Add allocation and count limits.
- [ ] Add malformed-input tests.
- [ ] Run the same fixture on Windows, Linux, and Android ARM64.

### Architecture decisions

- [ ] ADR: Rust async runtime and ownership.
- [ ] ADR: HTTP/TLS/WebSocket stack.
- [ ] ADR: schema provenance and generation.
- [ ] ADR: high-level Rust interface shape.
- [ ] ADR: checkpoint durability and format.
- [ ] ADR: C ABI command/event transport.
- [ ] ADR: binding generation versus handwritten wrappers.
- [ ] ADR: credential and device identity contracts.
- [ ] ADR: clean-room and reference implementation policy.

### Do not start yet

- [ ] Do not implement a full GUI in this repository.
- [ ] Do not build all language bindings before the Rust interface works end to end.
- [ ] Do not implement account login before protocol fixtures and secret policy exist.
- [ ] Do not promise all ABIs before P0 targets pass.
- [ ] Do not copy DepotDownloader source to accelerate the first release.
- [ ] Do not migrate WallHub until a local fault-tested download vertical slice is stable.

## 23. Required ADRs

Use one file per decision under `docs/adr/`, with status `proposed`, `accepted`, `superseded`, or `rejected`.

Initial ADR queue:

```text
0001-project-and-package-naming.md
0002-license-and-reference-policy.md
0003-rust-runtime-and-async-model.md
0004-http-tls-websocket-stack.md
0005-protobuf-schema-provenance.md
0006-storage-and-checkpoint-format.md
0007-command-event-runtime.md
0008-c-abi-versioning.md
0009-language-binding-strategy.md
0010-credential-and-device-identity.md
0011-platform-support-policy.md
0012-wallhub-migration-boundary.md
```

Do not create an ADR merely to restate an obvious implementation detail. Use ADRs for decisions that constrain multiple modules or are expensive to reverse.

## 24. Verification Matrix

Every milestone should report evidence in this form:

| Area | Command or environment | Required result |
|---|---|---|
| Format | `cargo fmt --check` | clean |
| Lint | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| Unit | `cargo test --workspace --all-features` | pass |
| Dependency policy | selected audit/license command | no unexplained finding |
| Linux x86_64 | CI | pass |
| Windows x86_64 | CI | pass |
| Android ARM64 | cross-build plus device/conformance run | pass for supported milestone |
| Fuzz | target-specific bounded run | no crash or invariant violation |
| Bindings | clean sample install/build/run | pass when binding exists |
| Real Steam | credential-safe smoke suite | pass when milestone requires it |

These commands are provisional until the repository is scaffolded. Once scripts exist, prefer stable repository scripts such as `scripts/check.sh` over duplicating command lists in multiple documents.

## 25. Release Requirements

Ordinary SDK users must not need Rust, CMake, the Android NDK, or a platform C compiler.

Planned channels:

```text
crates.io       Rust crate
Maven Central   Android/Kotlin SDK
NuGet           C# SDK
npm             Node SDK
GitHub Releases C/C++ SDK and CLI
```

Every release should include:

- platform-specific prebuilt artifacts;
- exact source commit binding;
- SHA-256 values;
- SBOM;
- third-party license inventory;
- API and ABI compatibility notes;
- migration notes;
- examples and Quick Start;
- separate symbols where appropriate;
- reproducible-build metadata;
- capability and support matrix.

## 26. WallHub Integration Seam

WallHub must consume the high-level SDK, not internal transport crates.

The intended seam is conceptually:

```text
WorkshopCatalog
ContentEngine
DownloadManager
PlaybackStream
ContentCache
```

WallHub remains responsible for:

- graphical UI and product interaction;
- Media3 or desktop player rendering;
- Android foreground/background integration;
- Windows/Linux task service integration;
- file pickers, SAF, MediaStore, and export destinations;
- notifications and tray behavior;
- secure-store adapter configuration;
- WallHub-specific import and conversion behavior not promoted into the general SDK.

Do not add WallHub-specific screen state, resource IDs, database entities, or UI copy to the SDK.

## 27. New-Conversation Start Template

An Agent starting implementation should use this sequence:

```text
1. Read README.md, progress.md, AGENTS.md, and relevant ADRs.
2. Inspect repository and Git state.
3. Identify the current milestone and first unchecked unblocked TODO.
4. Define one narrow vertical-slice objective.
5. Define or run a red-capable verification command.
6. Implement the smallest correct change.
7. Run formatting, lint, focused tests, and required platform checks.
8. Review diff for accidental platform coupling, secrets, copied code, and unsupported claims.
9. Update progress.md with evidence, decisions, and next TODO.
10. Commit only when explicitly requested and repository policy permits it.
```

Suggested first prompt for an implementation conversation:

```text
Read README.md, docs/AGENT_DEVELOPMENT_GUIDE.md, and progress.md. Inspect the current workspace. Continue the first unfinished task in the active milestone. Keep the first implementation as a narrow, testable vertical slice; do not implement Steam authentication or language bindings unless the current milestone requires them. Update progress.md with exact verification evidence before finishing.
```

## 28. Stop Conditions

Stop and request a decision instead of guessing when:

- project license or reference-source policy blocks implementation;
- a required fixture has unclear provenance;
- an upstream schema license is unclear;
- a Steam operation would require committing credentials or sensitive captures;
- a public ABI decision would be expensive to reverse and lacks an ADR;
- Android support requires a major runtime or packaging assumption not yet validated;
- a change would silently reduce checkpoint durability or content verification;
- a feature conflicts with the stated non-goals or platform policy;
- current evidence disproves the architecture charter.

When blocked, record the concrete blocker and available options in `progress.md`.

## 29. Definition of Good Agent Work

Good work in this repository has these properties:

- it proves behavior with executable evidence;
- it reduces uncertainty before expanding scope;
- it keeps protocol, content, binding, and platform responsibilities separate;
- it concentrates complexity behind small interfaces;
- it treats Android lifecycle and memory as first-class constraints;
- it does not trade correctness or recovery for unmeasured speed;
- it does not claim support that was only compiled and never run;
- it leaves a precise handoff for the next conversation;
- it moves toward one authoritative core rather than adding another parallel implementation.

The SDK succeeds when application developers can focus on their product and interface while this core reliably owns Steam content protocol, downloading, recovery, and streaming across supported platforms.

## 30. Current Implementation Checkpoint

The first executable implementation now exists under the temporary `sc-*` crate prefix. The
verified vertical slice is:

```text
sc-types
  -> sc-depot
  -> sc-storage + sc-download
  -> sc-stream
  -> sc-runtime + sc-content
  -> sc-content-ffi
```

`sc-transport` provides bounded, runtime-free body/frame/candidate policy primitives, while
`sc-protocol` provides the schema-free CM TCP/WebSocket wire, an optional local TLS-over-TCP adapter,
caller-provided candidate failover, and synthetic replay boundaries. These crates do not claim live
Steam CM, DNS, authentication, or Workshop behavior. The synthetic `SCMF` fixture is explicitly a
test container, not a Steam Manifest schema. Release/legal review is tracked separately and does not
block this local development path.

Canonical local checks are now:

```bash
./scripts/check.sh
./scripts/check-c.sh
./scripts/check-android.sh
./scripts/check-android-device.sh
./scripts/check-android-aar-device.sh
```

The first command runs formatting, locked offline workspace tests, and Clippy with warnings denied.
The second links and executes the C ABI smoke test. The third is an Android ARM64 cross-build only;
the device commands require exactly one authorized ARM64 device and provide local runtime evidence.
`progress.md` records exact evidence and separates local inputs from release gates; the complete
unattended queue is `docs/IMPLEMENTATION_TODO.md`, and agents must update both after each verified
slice.
