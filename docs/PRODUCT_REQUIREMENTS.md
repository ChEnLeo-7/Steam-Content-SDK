# Steam Content SDK Product Requirements

- **Status:** Authoritative product requirements for the unreleased SDK; Current facts are verified against the baseline below, while Target requirements define the owner-confirmed v1.0 contract.
- **Authority:** This document is the normative English source for product scope, user-visible capability, maturity, compatibility, and acceptance requirements. Source code and executable evidence remain authoritative for whether a Target requirement is currently implemented. If another narrative document conflicts with this specification, update that document or this specification explicitly; do not silently choose either statement.
- **Current baseline commit:** `75b2cdb99aa24b0d4dac2398262fba709bbd90bd`
- **Product:** Steam Content SDK (`sc-*` is a temporary internal prefix, not a publication or trademark commitment)
- **Release state:** Unreleased; publication remains blocked by the recorded legal, provenance, security, privacy, trademark, dependency, fixture, and supply-chain reviews.

## 1. Purpose

Steam Content SDK is an unofficial, embeddable Steam content framework. Its purpose is to put Steam session, Workshop, content resolution, Depot/Manifest/CDN access, durable download, shared cache, and random-access Range reading behind one deep Rust module with stable host-facing semantics.

Applications should express product intent—authenticate, browse content, download an item, resume work, or read a byte range—without assembling Steam CM messages, Job IDs, protobuf bodies, Depot Keys, Manifest Request Codes, CDN tokens, chunk codecs, retry order, or checkpoint records.

The v1.0 product serves two classes of consumer:

1. **WallHub**, through thin Android/Kotlin and desktop/Web adapters over one Rust composition root.
2. **Independent SDK consumers**, through idiomatic Rust, C/C++, Kotlin/Java, .NET, and Node interfaces appropriate to their platform.

## 2. Normative language and evidence

`MUST`, `MUST NOT`, `SHOULD`, and `MAY` are normative.

A capability is not Current merely because a type or symbol exists. Claims use these evidence classes:

| Evidence | Establishes | Does not establish |
|---|---|---|
| `synthetic` | Deterministic behavior, validation, bounds, recovery invariants | Steam interoperability or platform support |
| `build` | Compilation, linkage, package shape | Runtime correctness or support |
| `live` | Bounded interoperability with real Steam/CDN and permitted content | Another platform's runtime support |
| `device` | Runtime behavior on the named platform/device | Every supported platform or environment |
| `review` | A recorded policy, legal, provenance, or release decision | Runtime behavior |

Every Stable claim MUST identify the applicable executable evidence. Compilation alone MUST NOT be described as platform support.

## 3. Current and Target summary

| Area | Current at baseline | v1.0 Target |
|---|---|---|
| Core | Fifteen Rust workspace crates implement protocol, session, services, Workshop models, CDN, Depot decoding, storage, download, stream, runtime, high-level composition, and a C ABI. | One Rust composition root owns all Steam/content behavior and exposes a small versioned business interface. |
| ABI | Preview C ABI version 0.43 in source, with opaque handles, caller-owned buffers, feature/capability negotiation, append-only frame rules, and conformance tests. | A stable 1.x ABI with documented version negotiation, ownership, threading, cancellation, error, redaction, and support policy. |
| Bindings | C/C++, Kotlin/Java AAR, Node N-API, and .NET source previews exist. .NET currently exposes only engine lifecycle and preview-stream primitives; no binding is published or supported. | Published idiomatic packages with equivalent business semantics and clean-install/runtime evidence on supported targets. |
| Steam session | Anonymous logon, password-intent account logon, refresh-token restore/reconnect, typed Guard/challenge vocabulary, logout, maintenance, and account identity exist; several paths have live/device evidence. QR is modeled but not a complete operational flow. | All five authentication classes in Section 8, including complete QR rotation/cancellation and typed interactive challenge handling. |
| Workshop/player | Details, multi-ID details, search, author and personal lists, comments, comment posting, subscription, favorite, collection children, tags/views/rankings, persona and playtime interfaces exist; some product/device paths are proven and some source-specific failures remain. | Complete WallHub-equivalent Workshop and owned-library application view across supported bindings, with explicit degradation and no hidden fallback. |
| Content/data plane | Content resolution, real Manifest/CDN/chunk handling, download control, durable recovery, cache, manifest listing, and Range APIs exist, with Linux live and Android device evidence recorded for major paths. | Stable end-to-end capability on every supported P0 platform, including incremental update and frozen WallHub parity requirements. |
| WallHub Android | The recorded integration has deleted kSteam and the application-local Steam data plane after device evidence; thin product/platform adapters remain. | No independent Steam/content backend may return. Product-specific conversion, UI, lifecycle, secure storage, and player rendering remain host responsibilities. |
| WallHub Webview | Node binding is mechanically maintained, but the product adapter and old SteamKit2/DepotDownloader child-process removal are not complete. | Webview uses the same Rust engine; SteamKit2, DepotDownloader, process protocol, duplicated queue/recovery/cache, and .NET runtime dependency are deleted after parity. |
| Publication | Blocked; packages are local previews. | Reviewed, packaged, documented v1.0 with SBOM, checksums, support matrix, migration notes, and security contact. |

## 4. Product principles

1. **One authoritative core.** Session, Workshop, authorization, Manifest, CDN, download durability, cache, and Range behavior MUST have one Rust implementation.
2. **Deep interfaces.** Hosts provide platform ports and product intent; they MUST NOT assemble internal Steam access material.
3. **Durability is explicit.** Only state that crossed the documented durable boundary may be called committed or resumable.
4. **Unknown is not empty.** Unknown, absent, unsupported, denied, degraded, and empty-success states MUST remain distinguishable.
5. **Security before convenience.** The SDK MUST fail closed on untrusted paths, authorization, trust, proxy, overflow, and unsupported protocol semantics.
6. **Evidence before claims.** Build, live, device, and review gates are independent.
7. **Thin adapters, not parallel implementations.** Platform code maps lifecycle, storage, rendering, and language conventions; it MUST NOT duplicate Steam/content behavior.

## 5. Product scope

### 5.1 In scope for v1.0

- CM discovery, bounded TCP/WSS transport, encrypted Steam3 session, routing, Jobs, heartbeat, reconnect, and redacted metrics.
- Anonymous and account authentication, typed challenges, refresh restore, account switching, and logout.
- Workshop public and account-scoped reads and mutations defined in Section 9.
- Player/profile facts required by WallHub: bounded persona/avatar-hash reads and per-App playtime.
- Content entry resolution from Workshop identities and lower-level App/Depot/Manifest identities.
- Entitlement-sensitive Depot Key, Manifest Request Code, content-directory, and host-bound CDN authorization.
- Manifest acquisition, bounded decoding, filename decryption, safe paths, file listing, chunk mapping, and explicit signature policy.
- Chunk fetch, decrypt, decompress, checksum/hash verification, candidate failover, authorization refresh, and controlled redirects.
- Multi-file download, pause/resume/cancel, checkpoints, process-restart recovery, publication, existing-content reuse, and incremental update.
- Random-access Range reading, shared cache, read-through, seek generation, stale-prefetch cancellation, foreground priority, and bounded eviction.
- Stable commands, events, errors, handles, capability negotiation, and platform ports.
- Idiomatic Rust, C/C++, Kotlin/Java, .NET, and Node packages.
- WallHub Android and Webview migration to this one core, followed by old-backend deletion.

### 5.2 Non-goals

The SDK MUST NOT become:

- a complete Steam desktop client;
- a friends/chat/voice client;
- an inventory, market, or trading client;
- a game launcher;
- an achievements or cloud-save client;
- a DRM bypass, access-control bypass, or unauthorized redistribution tool;
- a cross-platform video decoder or renderer;
- a GUI framework or WallHub screen-state library;
- a product-specific MPKG/ETC2 converter;
- a generic downloader for arbitrary untrusted URLs;
- a store for plaintext passwords or a replacement for platform secure stores;
- a promise of Valve authorization or official Steam support.

## 6. Content entry points and branch/filter semantics

### 6.1 Target entry points

The public product interface MUST support these entry classes without exposing internal authorization material:

1. **Workshop item entry:** `WorkshopId`, optionally scoped by the owning `AppId`, resolves to its trusted content identity and then to download, file listing, or stream operations.
2. **Owned-library application entry:** an authenticated account obtains an application-oriented view described in Section 10 and may select content exposed by that view.
3. **Advanced Depot entry:** Rust and other advanced consumers may supply or select `AppId + DepotId + ManifestId` through a typed advanced interface; authorization is still resolved inside the core unless an explicitly low-level, caller-authorized seam is used.
4. **Manifest-file entry:** a resolved content target plus a normalized manifest-relative file path opens a bounded Range stream or selects download content.
5. **Trusted Steam/Workshop direct URL entry:** when the SDK's own validated Steam/Workshop reader receives a direct content URL and no Depot identity exists, the core mints an opaque provenance-bound handle that bindings cannot construct from an arbitrary URL. Download/Range accepts only that handle. It MUST NOT reinterpret the URL as a Depot. Origin, scheme, redirects, expiry, authorization, and credential rules MUST be explicit.
6. **Public low-level Rust and .NET entry:** protocol/content consumers may intentionally use formally published low-level interfaces. These interfaces may expose raw protocol responses and secret material when the caller explicitly requests it; secret-bearing values MUST be typed, default to redacted rendering and diagnostics, and require explicit access rather than accidental formatting.

### 6.2 Depot branch and content selection

The v1 high-level content interface in every supported binding MUST expose:

- App/Depot/Manifest identities and App/Depot/current-branch selection;
- `public` and named beta branches;
- branch-password input through a secret-bearing operation parameter;
- OS, architecture, language, and safe file-selection filters.

A branch token MUST be explicit, bounded, normalized, and free of path/query delimiters. Branch passwords and derived authorization MUST NOT appear in logs, events, fixtures, returned URLs, or durable task metadata. The SDK MUST distinguish an item-supplied manifest identity from an App/Depot branch-manifest fallback and MUST NOT silently replace one with the other.

### 6.3 Workshop query matrix

The v1 Workshop query contract is finite and consists of:

- optional text;
- optional App scope;
- zero or more required tags and excluded tags;
- tag match `Any` or `All`;
- zero or more tag groups, with at least one tag required from each group;
- content types `Item`, `Collection`, `Artwork`, `Video`, `Screenshot`, `Guide`, `IntegratedGuide`, `ControllerBinding`, and `GameManagedItem`;
- visibility `Any`, `Public`, `FriendsOnly`, `Private`, or `Unlisted`;
- optional trend window in days, language, and inclusive created-after/created-before timestamps;
- ordering `Relevance`, `MostRecent`, `LastUpdated`, `MostSubscribed`, `MostFavorited`, `MostPopular`, `TotalVotes`, `FriendsFavorited`, or `FriendsCreated`;
- bounded paging.

The operation matrix is: single and true multi-ID details; search/browse; author items; personal `Published`, `Subscribed`, `Favorited`, and `Voted` lists; comments read; comment post; subscribe/unsubscribe; favorite/unfavorite; collection children; fields/tags/statistics; and item-to-content resolution. A provider MUST execute the requested semantic or return typed `Unsupported`/degradation information; it MUST NOT silently substitute another filter, sort, source, or operation. Client-side product filtering MAY refine a returned page but MUST NOT be represented as server-side filtering or used to fabricate totals.

## 7. Platform and package matrix

### 7.1 Maturity definitions

- **Preview:** Interface, behavior, package shape, and compatibility may change under the preview version policy. Preview requires reproducible build/conformance evidence but is not a support commitment.
- **Stable:** The documented interface and compatibility policy are in force; installation, runtime, error, lifecycle, and representative live-content tests pass on every platform claimed by that package; security and release reviews are closed.
- **Experimental:** Deliberately incomplete or research-facing; capability negotiation MUST expose its limits and it carries no compatibility promise beyond the exact build.
- **Deprecated:** Still supported for the stated window but scheduled for removal according to the compatibility policy.

### 7.2 Current package matrix

| Surface | Current maturity | Current evidence/boundary |
|---|---|---|
| Rust workspace crates | Preview/internal | Offline tests, Clippy, fixtures, loopback and selected live runs; not published. |
| C ABI / C headers | Preview | ABI layout, symbols, linkage, invalid-handle, buffer and runtime conformance. Source ABI minor is 43. |
| C++ wrapper | Preview | Local RAII wrapper and clean consumer; no published CMake/vcpkg package. |
| Kotlin/Java AAR | Preview | ARM64 AAR/JNI and device harness evidence; no Maven Central publication. |
| .NET | Preview, incomplete | Linux-host source preview with `SafeHandle`; currently only engine and preview-stream surface, no NuGet/native RID matrix. |
| Node | Preview | Linux x64 local N-API addon/package; no published prebuild matrix. |
| CLI/live harnesses | Development tooling | Operator-controlled, bounded, not a supported end-user product. |

### 7.3 v1.0 supported matrix

| Package | Required v1.0 targets | Required interface |
|---|---|---|
| Rust crate | Linux glibc x86_64, Windows x86_64, Android ARM64 | Idiomatic async high-level application interface plus formally public advanced/low-level modules. |
| C ABI/C++ SDK | Linux glibc x86_64, Windows x86_64, Android ARM64 native payload | Stable ABI, C headers, C++ RAII, prebuilt libraries, checksums and symbols. |
| Kotlin/Java | Android ARM64 | AAR with Kotlin `suspend`/Flow-style behavior and Java futures/listeners where applicable; no exposed JNI details. |
| .NET | Linux x86_64 and Windows x86_64 | NuGet with RID-native assets, `SafeHandle`, `Task`, `IAsyncEnumerable`, cancellation, all high-level business families, and a separately versioned SteamKit-style low-level native protocol bridge over the same Rust core. |
| Node/TypeScript | Linux x86_64 and Windows x86_64 for WallHub desktop | N-API prebuilds, Promise/AsyncIterator/AbortSignal, bounded Buffer behavior, and full stable business families. |

Android ARMv7/x86_64 emulator, Linux ARM64/musl, Windows ARM64, and macOS remain post-v1 targets unless promoted by an updated, device-backed support decision.

## 8. Authentication requirements: five classes

The product recognizes five authentication classes:

1. **Anonymous session.** No account secret; supports only capabilities Steam permits anonymously. Current implementation exists with live evidence.
2. **Password-intent account logon.** The host provides an account identifier and obtains the password locally through an echo-disabled or secure host path. The SDK MUST NOT persist plaintext passwords. Current implementation exists with live evidence.
3. **Steam Guard interactive completion.** One typed class covers email code, mobile/device code, and mobile device confirmation. The SDK reports the exact offered choices and challenge identity; the host collects a code or confirms an approval. Current models and response paths exist; each variant requires its own live/device evidence before a Stable claim.
4. **QR account logon.** The SDK begins a QR session, exposes a secret challenge URI only for rendering, republishes rotated URIs, polls with bounded deadlines, and supports cancellation. QR types exist Current; the complete operational flow is a Target requirement.
5. **Refresh-token restore/reconnect.** The host secure store retains opaque restore material; the core imports it, re-authenticates, and drops rejected/revoked material. Current restore and reconnect paths exist with device evidence in the recorded Android integration.

Account switching MUST replace, not stack, authenticated identity. Logout MUST end the live session, clear in-memory secrets, and give the host a typed instruction/result for deleting persisted restore material. Anonymous and account capabilities MUST be negotiated rather than inferred.

## 9. Workshop product scope

The v1.0 Workshop family MUST implement the complete operation and query matrix in Sections 6.3 and 9 across every supported high-level binding:

- single and true multi-ID details, App-scoped where required;
- browse/search with every paging, filter, and ranking value enumerated in Section 6.3;
- collection details and ordered child IDs;
- author items;
- personal lists: published where product-required, subscribed, favorited, and voted;
- comment paging and ordering;
- comment posting;
- subscribe/unsubscribe;
- favorite/unfavorite;
- item fields required by WallHub: identity, App/content identity when known, content type, title, description, preview URL, tags, author, visibility, timestamps, size, subscriptions, favorites, views, interaction state, and source/availability;
- persona display facts and per-App playtime needed by library/profile surfaces;
- resolution of an item for download or streaming;
- explicit source, missing-field, degradation, rate-limit, and retry reporting.

The SDK MUST NOT invent an unavailable field, collapse a failed personal-list read into an empty list, or hide fallback source selection. Product localization, avatar URL construction, date formatting, and presentation grouping stay in the host.

## 10. Owned-library content application view

The v1.0 application interface MUST expose an authenticated, content-oriented view of the account's owned library without turning the SDK into a general Steam library client.

For each relevant App, the view MUST be able to report:

- `AppId`;
- App display name;
- typed icon and cover-image references, preserving unknown/absent state rather than fabricating URLs;
- total playtime and recent playtime when supplied by the selected source;
- installed state as reported by the host/platform projection;
- downloadable state, distinct from ownership and revalidated when content is opened;
- ownership/entitlement state as known, denied, unknown, or unavailable;
- Workshop-backed personal content sets and interaction state;
- content-capability facts: whether Workshop browse, details, download, file listing, direct-content access, and Range opening are available;
- source availability plus the source and freshness/degradation of each fact.

The view MUST NOT expose package access tokens, Depot Keys, refresh tokens, raw licenses, raw AppInfo, or CDN authorization. It MUST NOT claim that every owned game is downloadable through this SDK. A content operation still performs its own authorization check at use time.

**Current:** player playtime and Workshop personal-list primitives exist, but there is no single stable, packaged “owned library content application view” across all bindings. This is a Target aggregation interface, not a claim about the baseline.

## 11. Download and incremental-update requirements

### 11.1 Frozen WallHub-equivalent capability floor

The following behaviors are a v1.0 floor and MUST NOT regress while the old WallHub backends remain deleted:

- resolve supported Workshop content without exposing access material;
- select a safe relative destination under a host storage root;
- download every manifest content file with bounded concurrency and retry;
- expose queued, resolving, downloading, paused, verifying, committing, completed, failed, and cancelled semantics;
- expose coherent snapshots plus typed events, including network, decoded, written, committed, cache, duplicate, throughput, and first-content facts;
- accept pause, resume, and cancel as requests, with settlement observed later;
- preserve durable progress across cancellation, failure, process death, and engine reconstruction;
- reuse committed chunks and verify existing published files before reuse;
- detect corrupt/torn checkpoint state according to the documented recovery policy;
- verify sizes, chunk checksums, and final file hashes before publication;
- publish files atomically where the platform permits and report partial multi-file commit explicitly;
- never report transient in-memory progress as resumable;
- support bounded cache inspection, reconciliation, quota, and eviction.

### 11.2 Incremental update

v1.0 MUST support a manifest-to-manifest update plan that:

- reuses byte-identical verified chunks/files already present locally or in the shared cache;
- downloads only missing or invalid content;
- stages changed files before publication;
- removes obsolete files only after the new content set is verified and under a documented safe deletion policy;
- never deletes unrelated host files or follows untrusted links;
- records enough versioned durable state to resume the update after interruption;
- reports reuse, downloaded, duplicate, removed, and committed byte/file counts separately.

**Current:** chunk/checkpoint reuse, durable restart, cache reuse, file verification, and atomic per-file publication exist. A complete public manifest-to-manifest update transaction and obsolete-file policy remain Target requirements unless directly proven by source and conformance at a later baseline.

## 12. Range-stream requirements

The v1.0 Range module MUST:

- open a normalized manifest file from a resolved authorized target;
- provide checked 64-bit `read_at` semantics;
- map ranges to chunks and share verified encoded/decoded cache work with downloads;
- return verified bytes as soon as available rather than waiting for a whole file download;
- prioritize foreground reads over prefetch;
- deduplicate identical/overlapping work;
- cancel stale prefetch after seek using generations;
- support start, sequential playback, seek, cancellation, cache reuse, and bounded rebuffer behavior;
- impose explicit memory, disk, request, retry, and deadline limits;
- expose redacted cache, first-byte, throughput, seek, rebuffer, and cancelled-waste telemetry;
- leave Media3, HTTP Range response mapping, and video rendering to thin host adapters.

For WallHub parity, both Depot-backed content and trusted Steam/Workshop direct URLs MUST use SDK-owned bounded Range behavior at v1.0. The direct route remains explicitly distinct from a Depot route and MUST reject arbitrary caller URLs.

## 13. Secret and authorization layering

### 13.1 Secret classes

| Layer | Examples | Owner and permitted lifetime |
|---|---|---|
| User-entry secret | Password, email/mobile Guard code | Host collects locally; SDK receives only for the bounded operation; never persisted by core. |
| Session restore secret | Refresh token/opaque restore blob | High-level host secure store persists it; SDK holds it only while needed and zeroizes/drops it on logout or rejection. An intentional Rust/.NET low-level caller may explicitly extract/inject it under the low-level contract. |
| Interactive secret | QR URI, challenge identifiers where sensitive | Render/respond only; never log, persist, or emit in generic events. |
| Content authorization secret | Depot Key, Manifest Request Code, CDN token, signed/authorized URL, branch password/hash | Internal operation/session lifetime or bounded cache for high-level calls. An intentional Rust/.NET low-level caller may explicitly extract/inject it; it never crosses the application business interface. |
| Host route secret | Proxy authorization | Host supplies through the platform port; transport uses it; all generic diagnostics redact it. |

### 13.2 Authorization invariants

- A public Workshop identity or URL is not proof of entitlement.
- Content operations MUST check the operative authorization appropriate to the selected Depot/host.
- CDN authorization is candidate/host-bound and MUST NOT be forwarded to a different host.
- Redirects MUST be bounded and may target only an already authorized candidate under the recorded HTTPS policy.
- Authorization failure MUST remain distinct from missing content, unsupported content, transport failure, and expired session.
- The host MUST receive business results and typed failures, not raw keys, tokens, request codes, or signed URLs.

## 14. Privacy, diagnostics, and telemetry

The SDK MUST be usable with telemetry disabled. It MUST NOT include analytics, account profiling, advertising identifiers, or remote crash upload by default.

Permitted local telemetry is bounded and purpose-specific:

- state transitions and typed error/failure families;
- timing and counts;
- bytes by network/decoded/written/committed/cache/duplicate class;
- retry, candidate, queue, cache-hit, seek, rebuffer, and cancellation-waste counts;
- sanitized platform/capability/version facts.

Diagnostics MUST NOT contain passwords, Guard codes, QR URIs, refresh tokens, Depot Keys, request codes, CDN tokens, signed URLs, proxy authorization, raw protocol bodies, raw account responses, account names, private file names, comment text, or proprietary content. Stable identifiers SHOULD be omitted or reduced to caller-approved identifiers needed to correlate a local operation.

Any diagnostic bundle or opt-in remote telemetry introduced later requires a privacy review, explicit consent, data inventory, retention period, deletion path, and tests proving redaction.

## 15. Compatibility and support window

### 15.1 Package version policy

The v1.0 language packages use a **SteamKit-style minor-breaking policy** because Steam's protocol and service surface is not a stable public protocol:

- Patch releases (`1.x.z`) MUST be backward compatible and contain fixes or non-breaking metadata changes.
- Minor releases (`1.y.0`) MAY contain source-breaking high-level interface changes when required by Steam interoperability, correctness, security, or a deliberately revised product contract. Such changes MUST be documented in release notes and a migration guide; silent semantic breaks are forbidden.
- A minor release MAY remove or replace a high-level interface without a guaranteed deprecation period. Every such removal MUST be explicit in release notes and migration guidance.
- Major versions remain reserved for a deliberate product-generation change; consumers MUST NOT infer strict SemVer compatibility from the package major alone.

The Current C ABI is preview version 0.43. The Target stable C ABI begins at 1.x; within a stable ABI major, minor releases are additive and binary compatible. Removed/renamed symbols, changed signatures/layout/meaning, or changed ownership/error contracts require a new ABI major.

Persistent checkpoint/cache/event formats carry their own versions and MUST migrate atomically or fail safely.

### 15.2 Support window

At v1.0, the project supports:

- the latest released minor for fixes and current Steam interoperability;
- the immediately preceding minor for critical security and data-loss fixes, without a guaranteed time duration; a protocol or security emergency may make safe continued operation impossible;
- each patch line only at its latest patch;
- no LTS line unless explicitly announced.

Preview packages have no support window. A platform/package leaves support only through a documented release decision, migration path, and capability/support-matrix update.

## 16. WallHub migration and deletion gates

### 16.1 Topology

The required topology is:

```text
WallHub Android UI             WallHub React/Web UI
        |                              |
thin Kotlin adapter            thin desktop/HTTP adapter
        +--------- versioned business interface --------+
                                  |
                         one Rust application core
```

Android may own Compose, WorkManager, Room projections, Media3 rendering, Keystore, SAF/MediaStore, notifications, MPKG/ETC2 conversion, and other product-specific behavior. Webview may own React, desktop lifecycle, HTTP route adaptation, browser response mapping, and product conversion. Neither may own another Steam protocol, authorization, Manifest/CDN, download recovery, shared cache, or depot Range implementation.

### 16.2 Hard deletion gates

An old backend may be deleted only after parity for the same inputs covers:

- files, tree shape, byte hashes, and publication outcome;
- session/challenge/restore/logout/account-switch state sequences;
- Workshop fields, paging, filters, ordering, personal-list failure versus empty semantics, and mutations;
- download progress, pause/resume/cancel, process restart, incremental reuse, and errors;
- Range start, sequential read, seek, cancellation, cache reuse, rebuffer behavior, first-byte latency, and memory;
- platform lifecycle and secure-store integration;
- capability negotiation and unsupported/degraded paths.

Android's old kSteam/application-local Rust paths are recorded as deleted at the baseline history. That deletion is a frozen constraint: reintroducing an independent backend is a product-contract change requiring owner approval and coordinated updates to these six specifications.

Webview completion additionally requires deletion of:

- bundled SteamKit2/DepotDownloader and native helpers;
- child-process spawn/stdin/stdout/stderr protocol and parsing;
- duplicated Steam/session/Workshop/download/video domains that implement backend behavior;
- duplicated queue, retry, checkpoint, recovery, and cache authority;
- the .NET runtime dependency used solely by the old backend.

Merely adding a Node binding or feature flag does not satisfy this gate. Both WallHub products MUST build against one SDK revision, and old implementations MUST appear only in version-control history.

## 17. Default platform Adapter contract

Every supported v1.0 package/platform row MUST ship maintained defaults for required operating-system seams while still allowing explicit host replacement:

| Platform | Required first-party defaults |
|---|---|
| Android ARM64 API 26+ | Keystore-backed credential envelope; stable device seed; system trust roots; explicit proxy/network-change integration; app-private durable root; lifecycle/background scheduling hooks; export and Media3 response adapters. |
| Windows x86_64 | Credential Manager-backed credential envelope; stable device identity; Windows trust roots; explicit proxy/network-change integration; filesystem durability/replacement; lifecycle hooks; export/player-response examples. |
| Linux x86_64 | Secret Service-backed credential envelope with a documented unavailable-store failure; stable device identity; system trust roots; explicit proxy/network-change integration; filesystem durability/replacement; lifecycle hooks; export/player-response examples. |

A default Adapter MUST fail closed before network or secret work when its required operating-system facility is unavailable. Hosts MAY replace an Adapter through the documented seam, but a supported Quick Start MUST work with the first-party defaults and only application-specific configuration. Notification presentation and UI rendering remain host responsibilities.

## 18. Verifiable v1.0 requirements

v1.0 MUST NOT be declared until all of the following are recorded:

1. `./scripts/check.sh`, C ABI, bindings, protocol, services, HTTP-fault, schema, supply-chain, process-resume, and applicable Android checks pass from a clean checkout.
2. Clean consumers install and run every published artifact. Rust crate consumers use the documented MSRV toolchain; C/C++, Kotlin/Java, .NET, and Node consumers MUST NOT require Rust, the Android NDK, or an unadvertised native compiler.
3. Linux x86_64, Windows x86_64, and Android ARM64 runtime evidence exists for every claimed package/platform combination.
4. The same permitted content produces byte-identical published output on supported platforms.
5. Preview evidence reports unavailable authentication classes explicitly. The v1.0 Stable gate requires successful evidence for all five authentication classes.
6. Workshop evidence covers every operation in Section 9, including failure-versus-empty behavior.
7. Download interruption at durable boundaries resumes without refetching committed chunks, and incremental update evidence proves reuse and safe obsolete-file handling.
8. Range evidence covers start, sequential read, seek, cancellation, rebuffer, and cache reuse.
9. Capability negotiation, redaction, invalid handles, buffer bounds, struct-size compatibility, and concurrent independent handles pass conformance.
10. WallHub Android remains on the sole SDK backend and Webview passes the deletion gate in Section 16.
11. Security, vulnerability, privacy, Steam terms, schema/fixture provenance, dependency/license, trademark, SBOM, reproducible-build, and publication reviews are recorded as complete.
12. Quick Starts, interface reference, support matrix, migration guide, changelog, checksums, symbols, and security-reporting instructions are published.

## 19. Update triggers

This document MUST be reviewed and updated when any of the following occurs:

- product scope, v1.0 acceptance, non-goals, or WallHub deletion criteria change;
- a capability moves between Experimental, Preview, Stable, Deprecated, or Unsupported;
- a package or platform is added, promoted, deprecated, or removed;
- an authentication class, Workshop operation, content entry point, or owned-library field changes;
- public versioning, support-window, secret, authorization, privacy, or telemetry policy changes;
- ABI major/minor policy or persistent-format compatibility changes;
- a Current statement no longer matches source/evidence at the named baseline;
- an owner-approved product or architecture decision supersedes a requirement here.

Every update MUST state the new baseline commit and identify the executable evidence or accepted decision supporting the change.
