# Steam Content SDK Architecture and Data Flow

Status: authoritative architecture source for the current repository and the v1 direction  
Baseline: `8a74960`
Scope: Steam Content SDK only; WallHub is described only at the integration seam  
Language: English is normative  

## 1. Purpose and authority

This document defines the architectural shape that implementation work must preserve. It describes the code that exists at the baseline commit separately from the v1 target. It does not turn a compiled preview into a supported product claim. Historical design records remain available in Git history, but this integrated specification is the normative architecture source.

When sources disagree, use this order:

1. this document for architecture and interface policy;
2. `docs/IMPLEMENTATION_PLAN.md` for dependency order and exit gates;
3. current source and executable conformance tests for implemented behavior;
4. the generated interface/version ledgers for public surface facts;
5. evidence logs and handover notes for observations at a point in time.

`progress.md` is not an architecture specification. Values that change frequently, such as HEAD, preview artifact versions, device readings, and ABI minor versions, must be read from their canonical source or current evidence rather than copied forward from an old historical note.

## 2. Architectural thesis

The SDK is one deep Rust module for Steam content behavior. Its external seam is deliberately smaller than its implementation:

```text
WallHub / other hosts
        |
idiomatic binding or native Rust interface
        |
versioned business operations, handles, events, errors, capabilities
        |
sc-content                         <- the only product composition root
        |
+-------+-----------+-------------+-------------+
| session/control   | content     | durable     | range/runtime
| plane             | data plane  | storage     | execution
+-------+-----------+-------------+-------------+
        |
Steam CM / Unified Messages / Content Directory / CDN
```

A caller asks for session, Workshop, player/library projections, content resolution, download, or a range stream. It must not assemble CM jobs, PICS reads, Depot keys, request codes, CDN tokens, manifest decoders, chunk sources, checkpoint journals, or retry ordering.

An anonymous CM session may serve only public Workshop reads: search, details (including ordered collection children), and comment-thread reads. Account lists, interaction state, mutations, comment writes, player data, and library projections remain account-session capabilities. Capability reports must reflect that split rather than advertising account operations on an anonymous provider.

The deletion test is binding: if `sc-content` were removed, that complexity would otherwise reappear in every host. Therefore it belongs behind the `sc-content` interface and not in Kotlin, Node, C#, C++, UI code, or product repositories.

## 3. Current system and v1 target

### 3.1 Current at the baseline

The workspace contains fifteen `sc-*` crates. It has a Rust-owned session/content composition path, a versioned preview C ABI, Kotlin/JNI and Node surfaces covering the principal WallHub families, and narrower C++, C#, and Java previews. Offline, loopback, live, build, and device evidence are distinct; no package is public or supported merely because its source exists.

Important current facts:

- `sc-content` is the canonical product composition root.
- `build_session_content_engine` and its policy variant are the production-oriented composition entry points. Low-level provider injection remains for tests and custom Rust embedding; it is not permission for hosts to build a second production graph.
- The C ABI is append-only within its current major and advertises capabilities only when an implementation is installed. At this baseline, `SC_ABI_MINOR` is 43 in both `sc-content-ffi` and the C header; consumers must negotiate rather than hard-code this prose value.
- Session, resolution, manifest listing, download control, range streaming, Workshop, and player projections have host-facing ABI families. Presence of an entry point is not proof that every provider operation, platform, or live scenario is complete.
- Android has already removed its old Steam/content backend according to the repository's deletion record. The Webview product still uses its SteamKit2/DepotDownloader/.NET child-process backend; the Node binding exists, but product parity and cutover remain work.
- The core exposes QR as a challenge shape and protects the QR URI as a secret, but the complete QR initiation/polling/user journey must not be inferred from that model alone.
- Workshop personal lists and player playtime/persona projections exist. A general-purpose Steam library/catalog module is not yet a declared complete high-level family.
- Durable checkpoint reuse and cache reuse exist. A complete v1 incremental-update contract across manifest versions is not established merely by resuming one manifest-bound task.

### 3.2 v1 target

The v1 target is:

- one Rust composition root owns all Steam/content behavior;
- the SDK has two deliberate public layers: a stable high-level product interface and a formal SteamKit-style low-level interface for Rust and .NET;
- hosts using the high-level interface provide only explicit operating-system and product adapters;
- Webview no longer spawns SteamKit2, DepotDownloader, or a .NET content process;
- session, Workshop, library/account projections, content resolution, download, recovery, shared cache, and range reads use one Rust implementation;
- public packages have clean-consumer installation, platform runtime evidence, version/support policy, API reference, migration guidance, checksums, SBOM, and reviewed provenance;
- internal Steam-protocol maintenance follows a pinned, reproducible, independently implemented workflow;
- publication is a manual, reviewed action, never an automatic consequence of a green build.

## 4. Module map: the fifteen crates

The table describes each module's interface, hidden implementation, and seam discipline.

| Crate | Role and deep interface | What stays hidden | Current/v1 note |
|---|---|---|---|
| `sc-types` | Stable IDs, safe relative paths, task states/events/progress, errors, manifest/download value types | validation details and checked conversions | Foundational vocabulary; must remain platform- and runtime-neutral. |
| `sc-proto` | Bounded Steam protobuf/message models and codecs, secret wrappers, published-file/player/community message shapes | wire tags, length accounting, unknown fields, generator details | Current codecs are a mix of independently maintained bounded code and generated metadata. v1 needs a complete reviewed maintenance policy, not a claim that all Steam schemas are generated. |
| `sc-transport` | Runtime-independent HTTP/body/timeout/retry/candidate policy primitives | byte accounting and validation mechanics | Must not acquire account, Workshop, or product policy. |
| `sc-protocol` | CM discovery/connectivity, Steam3/WSS channels, framing, encryption, jobs, routing, typed dispatch, heartbeat, proxy transport and metrics | EMsg framing, job correlation, reconnect mechanics, multi-message expansion | Low-level protocol interface; never a host business interface. |
| `sc-session` | Protocol-neutral session states, challenges, reconnect/maintenance decisions, credential/device seams | token lifecycle rules, pending-job state, redaction | Defines QR as one challenge form, but model presence is not feature-completion evidence. |
| `sc-services` | Lower-level content-access orchestration and authorization handoff | license/key/request-code/directory/token sequencing | An advanced/internal control-plane module. It is not a second product composition root and is not the surface WallHub should assemble. |
| `sc-workshop` | Source-neutral Workshop models, paging, fields, authorization requirements, degradation, retry and provider interface | data-source-specific requests | The stable domain module; live session adaptation belongs in `sc-content`. |
| `sc-depot` | Manifest/container parsing, filename decryption, bounded chunk decode/decompress/checksum, conversion to validated depot models | crypto/compression/container formats and limits | Deep data-format module; no task queue or platform UI behavior. |
| `sc-cdn` | Authorized candidate selection, HTTP(S)/proxy execution, manifest/chunk fetch, failover, redirect and token-refresh behavior | URLs, authorization placement, credentials, host health, response parsing | Consumes scoped authorization; must never export tokens or signed URLs to product code. |
| `sc-storage` | Random-access storage seams, filesystem/memory adapters, content cache, checkpoint journal, task registry, reconciliation and eviction | file layout, checksums, atomic replacement and corruption handling | Authority for durable state; process memory is never resumability evidence. |
| `sc-download` | Bounded download planning/execution, scheduling, pause/cancel/resume, verification, checkpoint ordering and publication | chunk concurrency, stage budgets, retry accounting, durable ordering | Manifest-bound recovery is current. Cross-version incremental update/reuse requires an explicit v1 contract and evidence. |
| `sc-stream` | Checked `read_at`, chunk mapping, cache, seek generations, prefetch metadata, cancellation and playback demand | range-to-chunk planning and cache policy | Data consumer over verified chunks; rendering stays outside the SDK. |
| `sc-runtime` | Engine lifecycle, capability reporting, task/stream handles, event queues, cancellation and shutdown ordering | registries, queue management and resource ordering | Shared execution vocabulary; it does not own Steam policy. |
| `sc-content` | High-level application interface and sole product composition root for session, Workshop, player/library projections, resolution, download and range | construction of protocol/control/CDN/storage/download/stream graph; secret-bearing intermediates | The external Rust seam. Provider injection is retained for tests/custom embedding, not host-side product orchestration. |
| `sc-content-ffi` | Versioned C ABI, opaque handles, struct-size negotiation, capability masks, error/status mapping, caller-buffer copies and panic containment | Rust layouts, futures, traits, ownership internals and secret-bearing types | Compatibility foundation for non-Rust bindings; public changes require conformance and coordinated updates to the interface specification and implementation plan. |

### 4.1 Dependency shape

The current crate dependencies form layers rather than a second composition root:

```text
sc-types        sc-proto        sc-transport
   |               |                 |
   +--> sc-storage |          sc-protocol <-- sc-session
   +--> sc-workshop|                 |
   +--> sc-stream  +--> sc-depot     +--> sc-services --> sc-cdn
   |                       |                    |
   +----------------> sc-download <-------------+
                            |
                sc-content + sc-runtime
                            |
                     sc-content-ffi
```

This is schematic, not a Cargo-edge-complete diagram. In particular, `sc-content` directly composes the concrete modules it needs; `sc-services` remains a lower-level authorization orchestration module and does not become a peer product root.

## 5. Bindings and host-facing seams

### 5.1 Binding organization

| Binding | Current role | Required discipline |
|---|---|---|
| `bindings/cpp/include/sc/steam_content.h` | Canonical C declarations plus C++-consumable header surface; ABI minor 43 at the baseline | Mirror `sc-content-ffi`; opaque handles, fixed-width values, explicit close/release, no business behavior. |
| `bindings/android/src/main/c/sc_content_jni.c` | JNI adapter over the C ABI | Copy/validate language inputs, translate status, retain no secrets, add no Steam policy. |
| `bindings/kotlin/.../SteamContent.kt` | Android/Kotlin preview with session, Workshop, player, download, manifest and range families | Idiomatic lifetime/async adaptation while preserving ABI semantics and capability negotiation. |
| `bindings/node/native/addon.cc`, `index.js`, `index.d.ts` | Linux x64 N-API preview covering engine settings and the principal host-facing families | In-process replacement seam for Webview; no child-process protocol and no duplicated content logic. |
| `bindings/dotnet` | Narrow managed preview: lifecycle, event polling and preview stream | v1 target: high-level P/Invoke over the secret-free C business ABI plus a separately versioned Rust native protocol bridge for SteamKit-style Jobs/messages/generated models/raw-secret operations. Both use the same core/session implementation; current preview is not complete. |
| Java surface from the Android AAR | Compile-surface preview over Kotlin/JNI artifacts | Build evidence is not Java runtime or supported-package evidence. |

Bindings are adapters at one seam. They may translate lifecycle (`Closeable`, `SafeHandle`), asynchronous delivery, buffers, and language errors. They must not choose Steam branches, construct CDN URLs, interpret manifests, classify retry behavior, or persist tokens.

### 5.2 Capability negotiation

Hosts must query ABI version, feature bits, engine capability bits, and family-specific masks. A known symbol with an unavailable provider returns a typed unsupported result; it must not fabricate empty data. Minor revisions are append-only and `struct_size` gates appended fields. A shape-changing or semantic-breaking public change follows `PUBLIC_API_AND_BINDING_GUIDELINES.md` and requires the appropriate ABI major change.

## 6. The sole composition root

`sc-content` owns product construction. Its canonical graph is conceptually:

```text
host configuration and adapters
        |
        v
SessionBootstrap / account or anonymous session
        |
        +--> session-backed Workshop and player projections
        +--> content resolver
                |
                +--> product info / Workshop facts
                +--> request code / directory / depot key / CDN authorization
                +--> downloaded and validated manifest
                        |
                        +--> encoded CDN chunk source
                        +--> DownloadEngine + durable storage
                        +--> decoding source + RangeStream + shared cache
```

The composition root owns:

- one session identity and generation;
- construction and shutdown ordering;
- capability publication;
- the transition from high-level identity to scoped authorization;
- operation-local CDN clients and authorization;
- the relationship between downloaded manifests, chunk sources, storage roots, download tasks, and range streams;
- redacted event/error translation;
- generation-fenced control-plane recovery: a generation change invalidates unresolved account-session work and cached resolution material, but does not revoke a Manifest/chunk data plane whose scoped Directory authorization was already admitted; idle transport sockets are cleared while active authorized requests and durable download checkpoints continue;
- bounded CDN recovery: each candidate window is exhausted internally, later authorized windows are tried, and at most one live content-directory refresh admits changed endpoint identities without weakening TLS.

Hosts must not retain a second concrete account provider, assemble another CDN client, or route one product operation through a different Steam backend. Low-level Rust provider setters are seams for deterministic tests and specialized embedding; they do not redefine the product topology.

## 7. Control plane and data plane

### 7.1 Control plane

The control plane answers **who, what, and where**:

```text
CM discovery/connect
-> anonymous or account session
-> typed challenge / restore / reconnect / maintenance
-> Workshop and player/account reads
-> WorkshopId or App/Depot request
-> product information and entitlement evidence
-> Depot/Manifest identity
-> manifest request code
-> content-server candidates
-> host-bound CDN authorization
-> Depot key
```

Modules: `sc-protocol`, `sc-session`, selected `sc-services` behavior, `sc-workshop`, and the session/resolution implementation inside `sc-content`.

The control plane may produce a secret-bearing internal grant. It must expose only high-level results, capability/degradation information, or a redacted resolution receipt to hosts.

### 7.2 Data plane

The data plane answers **which bytes become durable or readable content**:

```text
authorized CDN candidate
-> manifest container bytes
-> bounded extraction and manifest decode
-> filename decryption and safe path validation
-> encoded chunk HTTP body
-> decrypt / decompress / checksum
-> staged random-access write or verified stream cache
-> durable checkpoint
-> file verification
-> atomic per-file publication
-> download result or read_at response
```

Modules: `sc-cdn`, `sc-depot`, `sc-download`, `sc-storage`, `sc-stream`, orchestrated by `sc-content`.

Control-plane secrets authorize the data plane but do not become data-plane persistence. Data-plane caches store only content material whose format and validation policy permit it; they do not store account credentials.

## 8. Domain flows

### 8.1 Session flow

```text
host opens engine/session
-> core discovers or receives bounded CM candidates
-> encrypted Steam3 or verified WSS transport
-> anonymous logon, account logon, or token restore
-> typed session states/events
-> optional email/mobile/device/QR challenge shape
-> authenticated session
-> host-scheduled pump/maintenance/reconnect
-> explicit logout/close
```

Passwords and challenge answers are borrowed for the operation and must not be logged or persisted by a binding. Refresh tokens may leave the core only through the explicit credential-store/host contract and must be held by a platform secure-store adapter. Reconnect does not replay arbitrary pending operations automatically.

Current versus v1: password logon, restore, typed Guard choices, device confirmation modeling, maintenance and reconnect have implementation/evidence slices. v1 requires a verified complete QR journey and platform secure-store adapters for every supported host; the existing QR enum/URI copy operation is not sufficient evidence.

### 8.2 Workshop flow

```text
host query/details/personal/author/comments request
-> sc-content session-backed Workshop adapter
-> sc-workshop domain request and capability policy
-> typed Steam method
-> source-neutral page/detail model
-> field presence + source + degradation
-> binding projection
```

Unsupported filters or sorts must be refused, not silently dropped. Current source explicitly refuses content-type or visibility filters the active provider cannot express and restricts trend-window behavior. Branch policy for content resolution is currently an operational policy value, defaulting to `public`; it is not yet a general public branch-management product.

### 8.3 Library and account projections

The current high-level product needs are split across:

- Workshop personal lists (published/subscribed/favorited/voted shapes);
- player persona/profile reads;
- per-App owned-game playtime;
- lower-level license/package/product-information reads used by authorization and diagnostics.

This is enough for specific WallHub screens but is not a declaration of a complete general Steam library interface. v1 must name the intended library contract, its authorization model, paging/field availability, and whether license/package details remain internal.

### 8.4 Content resolution

```text
WorkshopId plus optional trusted item manifest hint
-> published-file details
-> consumer App identity
-> Workshop depot facts for the selected branch
-> item manifest or validated branch fallback
-> request code + content directory + per-host authorization + Depot key
-> fetch and validate manifest
-> internal ContentTarget
```

Resolution reports typed stages and does not return a Depot key, request code, CDN token, signed URL, or raw manifest to product code. The manifest file-listing family returns safe decoded metadata, not authorization material.

### 8.5 Manifest and CDN flow

The manifest path is:

```text
candidate selected under bounded policy
-> URL built internally from candidate and identity
-> scoped authorization attached internally
-> Directory-declared scheme (`mandatory` HTTPS, explicit `unavailable` HTTP, otherwise HTTPS)
-> bounded HTTP(S)/proxy exchange with no failure-driven scheme switch
-> same-scheme redirect bound to an authorized candidate; an explicit HTTP-only node may hand off to a bounded HTTP delivery host without forwarding its authorization
-> container extraction
-> manifest sections decoded with limits
-> names decrypted with Depot key when required
-> paths normalized before model admission
-> structural validation and signature policy applied
-> durable manifest cache / validated model
```

Authorization is one-to-one with candidates: every usable candidate has exactly one record carrying its candidate identity plus optional authorization and optional expiry. A public/no-token candidate has neither secret nor expiry; an authenticated record has both a non-empty secret and a non-zero expiry. A token is never reused for another candidate. One logical fetch may perform at most one reactive authorization refresh for the rejected candidate, and the replacement record must still name that same candidate before retry. Redirect rebinding selects the target candidate's own record rather than forwarding source authorization. The sole cross-candidate exception is a same-scheme absolute redirect from a Directory-declared HTTP-only node to a validated HTTP delivery host: the redirected request carries no source Authorization, cannot change scheme, port, userinfo, or use an IP literal, and remains under the normal redirect count/loop bounds.

A ContentServerDirectory record's validated `host` is the candidate's routing identity: DNS resolution, TCP connection, and proxy `CONNECT` bind to it. When the record supplies a distinct validated `vhost`, that value is the virtual TLS identity used for rustls `ServerName` and strict certificate verification, and the HTTP authority used by an absolute-form proxy target and the `Host` header. This split must never disable hostname verification or invent cleartext fallback. Cleartext is admitted only when Steam Directory explicitly declares `https_support=unavailable`; `mandatory` is HTTPS-only, and absent or unknown values remain HTTPS-only. HTTP and HTTPS candidates are never switched because transport failed.

The current local-development policy records the signature section rather than claiming cryptographic verification. v1 publication must not upgrade that claim without a reviewed trust algorithm/key policy and evidence.

### 8.6 Download flow

```text
host supplies high-level content identity/destination
-> composition root resolves ContentTarget
-> validated manifest becomes DownloadPlan
-> process-wide bounded admission and scheduling
-> encoded chunks fetched
-> decode/checksum
-> staged random-access writes
-> checkpoint appended only after the documented durability point
-> file hash/length verification
-> atomic per-file publication
-> terminal task result and events
```

A task may pause, cancel, fail, and resume from durable checkpoint state. Progress distinguishes network, decoded, written, committed, cache, duplicate, and total bytes. Multi-file publication is not falsely described as one filesystem transaction; partial commit is a typed outcome.

Current versus v1: durable resume and same-content reuse are implemented. v1 incremental update requires an explicit old-manifest/new-manifest plan, safe obsolete-file cleanup, cross-version chunk reuse rules, rollback/failure semantics, and platform evidence.

### 8.7 Range flow

```text
host opens one manifest file
-> composition root resolves/opens the shared content source
-> read_at(position, destination)
-> checked file range mapped to manifest chunks
-> verified cache hit or authorized fetch/decode
-> requested bytes copied to caller buffer
-> seek generation invalidates stale prefetch
-> close/cancel releases work
```

The SDK returns bytes. Media3, browser HTTP responses, decoders, rendering, playback controls, and product UI remain host responsibilities. Download and range paths must share the Rust content/cache implementation rather than build parallel fetchers.

### 8.8 Trusted direct-content flow

A direct URL is admitted only when it is carried by a validated Steam/Workshop response and no Depot-backed identity applies:

```text
validated Steam/Workshop response
-> provenance-bound direct-content handle
-> host/scheme/origin/redirect/expiry validation
-> bounded HTTP download or Range request
-> length/range verification
-> SDK staging/cache/telemetry semantics
-> bytes or published result
```

The route is not a Depot and must not be converted into one. Arbitrary caller URLs, unbound redirects, and copied credentials are rejected. v1 moves this data plane into the SDK so Android and Webview do not retain independent direct-content fetchers; presentation and player response mapping remain host responsibilities.

## 9. Authorization layers and secret flow

### 9.1 High-level authorization interface

Ordinary hosts operate with:

- account/session intent;
- Workshop/App/content identities;
- a secure credential-store adapter;
- platform trust/proxy/network/storage inputs;
- high-level commands and typed results.

They never need to understand or receive a Depot key, manifest request code, CDN token, signed URL, CM session secret, protobuf body, or Steam Job ID.

### 9.2 Advanced and low-level interfaces

Rust and .NET formally expose a SteamKit-style low-level protocol interface: CM connections, Jobs, handlers, generated message types, service primitives, and explicit secret-bearing authorization values. Minor releases may break that low-level source interface when migration notes describe the change. Kotlin/Java, Node, C/C++, and every high-level interface remain on business operations and never receive these low-level models merely to simplify a binding.

The layering rule is:

```text
high-level business authorization intent
    > internal content-access grant
        > scoped protocol/CDN authorization material
            > explicit Rust/.NET low-level extraction or injection
```

The first layer is the normal host interface. The middle layers remain internal for high-level calls. The final layer is available only to intentional Rust/.NET protocol consumers; secret values default to redacted formatting, require explicit access, and make the caller responsible for storage, logging, and compliance.

### 9.3 Secret lifecycle

| Material | Entry | Permitted lifetime/location | Forbidden |
|---|---|---|---|
| Password | Local echo-disabled UI/prompt or borrowed binding buffer | Authentication operation only | Git, chat, CLI argument, environment snapshot, logs, persistence |
| Guard code/answer | Local host interaction | Challenge response operation only | logs, fixtures, reports |
| QR URI | Core challenge to rendering host | In-memory rendering only; treated as a secret | logging, persistence, telemetry, screenshots in evidence |
| Refresh token | High-level secure-store seam, or explicit Rust/.NET low-level value | Memory plus platform secure storage under host policy; low-level callers may explicitly extract/inject | ordinary diagnostics, fixtures, accidental formatting |
| Device seed | Host adapter | Stable per-install secure/configured storage; not a credential but privacy-sensitive | logs and public evidence |
| Depot key | Internal control plane, or explicit Rust/.NET low-level value | Operation/session memory by default; low-level caller assumes any extended custody | high-level ABI/business models, logs, accidental serialization |
| Manifest request code | Internal resolution, or explicit Rust/.NET low-level value | Operation memory by default | high-level result DTOs, logs, public URL |
| CDN token/proxy authorization/signed URL | Secure host input, internal control plane, or explicit Rust/.NET low-level value | Candidate/operation scope by default | logs, redirect forwarding to an unbound host, accidental persistence |
| Raw account/protocol response | Protocol implementation | Bounded transient decoding; sanitized fixture only after review | repository or evidence by default |

Errors and `Debug` implementations must be redacted by construction. Hashes, counts, typed stages, bounded timings, and reviewed field-presence summaries are preferred evidence.

## 10. Persistent state and cache authority

Only durable storage may be reported as resumable or committed.

### 10.1 Durable classes

- manifest response cache and validated identity binding;
- encoded/verified content cache where the format contract allows it;
- staging files;
- manifest-bound checkpoint journals;
- durable task registry used to discover interrupted work;
- published content trees;
- versioned cache indexes and reconciliation metadata.

### 10.2 Non-durable classes

- opaque handles;
- sessions and transport connections;
- pending jobs;
- in-flight buffers and decode workspaces;
- candidate health held only in memory;
- event queues;
- operation-local keys, tokens, URLs, and authorization records.

A restart rebuilds handles and session state from host-owned durable inputs. It does not serialize a Rust future, native handle, connection, or secret-bearing content grant.

### 10.3 Storage invariants

- the checkpoint journal is an explicitly versioned, length-prefixed, checksum-protected append format whose torn uncommitted tail can be identified without accepting a corrupt complete record;
- checkpoint identity binds App, Depot, Manifest, file identity, and every committed chunk's identity, offset, encoded/decoded length, checksum, and durability boundary; state from another identity is never reused by path coincidence;
- paths are validated as safe relative paths before filesystem use;
- sizes, offsets, counters, and IDs use checked 64-bit arithmetic where appropriate;
- checkpoint publication follows durable writes, never precedes them;
- cache corruption produces typed recovery or rejection, not silent trust;
- symlinks and traversal do not escape configured roots;
- publication and replacement behavior are platform-tested before support is claimed;
- eviction never treats credentials or product UI databases as SDK cache entries.

## 11. Runtime and lifecycle

`sc-runtime` provides handles, events, cancellation, capability reporting, and deterministic close ordering. `sc-content` binds these mechanics to Steam/content semantics.

Required ordering:

1. reject new work when closing begins;
2. stop range consumers before the producers they depend on;
3. cancel/settle tasks at documented durability points;
4. close provider-owned activity after child handles settle;
5. release registries and engine resources idempotently.

Host-scheduled maintenance is intentional. The SDK does not hide an unbounded immortal task from the host's lifecycle. `maintain` is the sole heartbeat/timer driver; `pump` only drains already-arrived messages and an idle pump never changes link state. A confirmed dead link, server logoff, or heartbeat timeout moves the session to `Disconnected`. Optional automatic reconnect re-establishes transport/session state but never replays pending operations. Platform adapters decide when background execution is legal; the core decides what one bounded maintenance step means.

## 12. Host adapters and platform responsibility

A host adapter may implement only seams whose behavior genuinely varies by platform:

- secure credential storage;
- device identity seed storage;
- trust roots and explicit proxy route;
- network-change notification and background scheduling;
- filesystem/storage roots and export destinations;
- notification presentation;
- playback response adaptation and rendering;
- product-specific conversion such as MPKG/ETC2;
- localization and UI DTO mapping.

A host adapter must not implement:

- CM messages, jobs, logon protocol, heartbeat, or reconnect policy;
- Workshop service calls or field semantics;
- App/Depot/Manifest resolution;
- Depot-key/request-code/CDN-token acquisition;
- manifest parsing, filename decryption, chunk decode, checksum, retry, recovery, cache, or range mapping;
- a fallback Steam backend selected silently per request.

The v1 packages ship first-party defaults for every required seam: Android Keystore/device-seed/system-trust/network/lifecycle/private-root/export/Media3 adapters; Windows Credential Manager/device-identity/trust/network/filesystem/lifecycle/export/player adapters; and Linux Secret Service/device-identity/system-trust/network/filesystem/lifecycle/export/player adapters. A host may replace any of them explicitly. A missing required operating-system facility fails closed before network or secret work. These adapters are Target requirements and current source gaps; their absence must not be hidden by a generic `PlatformPort` enum.

## 13. WallHub seam

WallHub is a consumer, not a second implementation location.

### 13.1 Android

Android retains Compose, ViewModels, repository adapters, WorkManager/foreground execution, Room projections, Media3, Keystore, SAF/MediaStore, notifications, MPKG conversion, ETC2, and localization. The repository records that kSteam and the product-local Steam/depot Rust backend have been deleted. Future SDK changes must not recreate those behaviors in Kotlin.

### 13.2 Webview

Webview retains React, HTTP routes and response DTOs, browser playback response adaptation, desktop lifecycle/tray integration, product settings, notifications, and conversion behavior. At the baseline it still spawns the SteamKit2/DepotDownloader/.NET backend. The replacement seam is the Node binding in-process behind the existing product-domain interfaces.

Parity must be established by domain before deletion:

- session state/challenges/restore/reconnect;
- Workshop lists, fields, comments and mutations;
- download state/events, final trees and hashes, pause/resume/restart behavior;
- range bytes, status semantics, seek/cancel/cache behavior;
- errors, capability absence, redaction, memory and latency envelopes.

After accepted parity, delete the process runner, SteamKit2/DepotDownloader binaries, .NET runtime dependency, stderr protocol/parser, and duplicated Node orchestration. A permanent dual backend or silent per-request fallback violates the architecture.

## 14. Current limitations that must remain explicit

The following are not inferred complete at this baseline:

- complete QR authentication initiation and end-to-end runtime evidence;
- a general high-level Steam library/catalog family beyond current personal-list/player/license slices;
- all branch, content-type, visibility, trend-window, friend, and product-specific Workshop filters;
- cross-manifest incremental update and obsolete-file cleanup as a stable contract;
- production adapters and runtime evidence for every advertised desktop platform;
- package publication or clean installation from public registries;
- full family parity in the .NET binding;
- complete generated protobuf replacement/maintenance policy;
- cryptographic Steam manifest-signature verification suitable for a release claim;
- formal Steam terms, privacy, trademark, schema, fixture, dependency-license, and vulnerability approval.

An implementation plan may close these gaps, split them, or reject them after review. It must not mark them complete from compilation or from an enum/type already existing.

## 15. Architectural invariants for review

Every change must preserve these invariants:

1. `sc-content` remains the only product composition root.
2. A binding is an adapter, not a business implementation.
3. Control-plane secrets do not cross the high-level host seam.
4. Data-plane bytes pass through bounded validation before durable or readable state.
5. Only durable state is committed/resumable.
6. Unsupported and unknown remain distinct from empty, false, denied, and failed.
7. Compilation, synthetic tests, live Steam evidence, device evidence, and release review are not interchangeable.
8. Platform types and UI behavior do not enter core domain modules.
9. Low-level protocol evolution does not force ordinary hosts to understand Steam internals.
10. Accepted parity is followed by deletion of the superseded backend, not indefinite duplication.
11. Public ABI changes remain versioned, append-only within the major, and covered across maintained bindings.
12. Secrets, raw captures, proprietary content, and signed access material never enter source control or retained diagnostics.
