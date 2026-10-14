# Steam Content SDK Implementation Plan

Status: authoritative dependency-ordered plan  
Baseline: `75b2cdb99aa24b0d4dac2398262fba709bbd90bd`  
Scope: current repository plus the explicitly named WallHub integration/deletion gates  
Language: English is normative  

## Current execution state

- **Current phase:** Phase 0 — documentation and development-baseline closure.
- **Active item:** `0.R` — commit the six-specification baseline, establish durable lessons/backup policy, restore a green full-check baseline, and add the missing CI/publish guardrails.
- **Completed prerequisites:** six authoritative specifications, consolidated documentation map, source-aligned architecture and product contracts, and historical evidence separation.
- **Next item after `0.R`:** Phase 1.1 — Node family completeness audit.
- **Current blockers:** uncommitted specification baseline; ABI ordinal drift; non-green supply-chain/process-resume checks; incomplete MSRV/binding CI.
- **Required closure evidence:** local commits for the baseline; `./scripts/check.sh`; `./scripts/check-all.sh` with no non-environment failures; documentation/link checks; CI configuration review.

This section is the sole active/next-work pointer. Update it in the same change that completes, blocks, or replaces the active item.

## 1. Purpose

This plan replaces narrative TODO accumulation with a dependency-ordered execution ledger. It says what must be true next, what evidence can close each item, and what must not be inferred from compilation or from historical prose.

The architecture source is `docs/ARCHITECTURE_AND_DATA_FLOW.md`. The six specifications are the integrated decision record. `progress.md` remains the append-only evidence log; it is not the work queue. Old TODO and handover documents may explain history, but they do not define completion after this plan is adopted.

The baseline is a comparison point, not a clean-working-tree assertion. Existing user changes outside the two documents introduced with this plan must not be overwritten.

## 2. Completion and evidence rules

### 2.1 Evidence classes

| Class | Meaning | Can close |
|---|---|---|
| `source` | Direct inspection of current source, generated declarations, dependency graph, or removal of superseded files | inventory, ownership, absence/presence, architectural placement |
| `synthetic` | Unit, property, conformance, loopback, fault-injection, or isolated fixture test | deterministic semantics, bounds, state transitions, format behavior |
| `build` | Compilation, linkage, package layout, symbol/ABI inspection, clean-consumer installation | only that the artifact builds/links/installs with the tested matrix |
| `live` | Bounded authorized Steam/CDN operation under the live-test rules in `TECH_STACK.md` | real-service interoperability for the exact flow tested |
| `device` | Runtime evidence on the claimed OS/architecture/product host | platform and product integration behavior for that environment |
| `parity` | Old and new backends run against equivalent authorized inputs and compared by an explicit oracle | product replacement for the compared domain |
| `review` | Recorded maintainer, security, legal, provenance, compatibility, or release decision | decisions and publication gates that tests cannot establish |

An item may require more than one class. `build` never substitutes for `live`, `device`, `parity`, or `review`. A type, enum, method, or capability bit is not completion evidence for the behavior it names.

### 2.2 Work-item contract

Every implementation item must state:

- scope and seams affected;
- current-source observation;
- dependencies;
- implementation slices small enough to test independently;
- exit gate;
- evidence class and exact commands/runs;
- secrets or external inputs required;
- documents and compatibility ledgers to update.

Newly discovered work is inserted into the earliest phase whose exit gate depends on it. Debugging narratives belong in `progress.md`, not in this queue.

### 2.3 Stop conditions

Stop and record a decision or blocker instead of guessing when work would:

- expose a secret-bearing low-level type through the host interface;
- create another product composition root;
- change public ABI semantics without compatibility review;
- copy or mechanically translate SteamKit2/DepotDownloader implementation code;
- broaden schema inputs without exact provenance review;
- weaken TLS, authorization, bounds, durable ordering, or path validation;
- claim platform support or parity without its evidence class;
- publish any Preview or Stable artifact without the explicit human approval required by its release phase.

## 3. Known baseline facts

These facts constrain the sequence:

- the workspace has fifteen `sc-*` crates and `sc-content` is the sole product composition root;
- the C ABI is at minor 43 at the baseline, but consumers must query it rather than depend on this prose;
- Kotlin/JNI and Node expose the principal session, Workshop, download, manifest/range and player families; C++ is the native header surface; .NET remains a much narrower preview;
- Android's old kSteam/content backend and product-local Steam/depot Rust backend have been deleted; do not reopen an Android migration phase whose deletion gate is already source-confirmed;
- Webview still uses SteamKit2, DepotDownloader, and a .NET child process, and is the current product hard gate;
- QR is modeled as a challenge and has a secret URI field, but a complete QR authentication flow is not established;
- Workshop filters/sorts include explicit unsupported cases; branch selection exists as content operational policy rather than a complete public branch product;
- personal Workshop lists, player profiles/playtime, and lower-level license/package reads exist, but a general high-level library family is not complete by inference;
- manifest-bound resume and cache reuse exist, but cross-version incremental update is not a closed contract;
- no binding package is supported or publicly published.

## 4. Phase 0 — Documentation and interface-ledger correction

Objective: establish one reliable map of current interfaces, versions, ownership, support claims, and next work before changing behavior.

### 0.1 Canonical document map

Keep `README.md` as the documentation map: the six English specifications own product, use-case, stack, interface, architecture, and plan facts; `progress.md` owns historical evidence; governance files own contribution/security/license rules; generated declarations own machine values. Replace copied volatile facts with links to canonical sources.

Exit gate:

- a new maintainer can identify the authoritative source for architecture, current ABI, next work, current evidence, and release status;
- no active document declares a stale HEAD or ABI value as current without an explicit historical label;
- no handover, context, roadmap, gap board, ADR, or feature-design note competes with the six specifications.

Evidence: `source` + `review`.

### 0.2 Fifteen-crate responsibility ledger

Audit all workspace manifests and public module exports against `ARCHITECTURE_AND_DATA_FLOW.md`. Record every public seam that is high-level, advanced/internal, protocol-maintainer-only, or test-only. Identify any host-visible provider assembly that could create a second production composition root.

Exit gate:

- all fifteen crates have one stated role and prohibited responsibilities;
- every production host path reaches Steam/content behavior through `sc-content`;
- exceptions are either test/custom-embedding seams documented as protocol-level and minor-breaking or are removed/deepened.

Evidence: `source` + `synthetic` for any changed seam.

### 0.3 ABI and binding ledger

Generate or maintain a mechanical ledger from `sc-content-ffi` and `bindings/cpp/include/sc/steam_content.h` covering ABI version, symbols, structs and `struct_size`, constants/ordinals, handle ownership, capability families, and the surface implemented by each binding.

Exit gate:

- Rust ABI implementation and C header agree mechanically;
- Kotlin/JNI, Node, C++, C#, and Java rows say `complete`, `partial`, or `not exposed` per family without support overclaim;
- ordinal and symbol drift is checked by repository conformance tests;
- any intentional binding asymmetry has a named owner and later phase item.

Evidence: `source` + `synthetic` + `build`.

Required checks after changes: `./scripts/check.sh`, `./scripts/check-c.sh`, `./scripts/check-abi.sh`, and relevant binding checks.

### 0.4 Current capability and evidence matrix

For session, Workshop, player/library projections, resolution, manifest, CDN, download, storage/recovery, and range, record separately:

- implemented in source;
- deterministic test evidence;
- live evidence;
- platform/device evidence;
- product parity evidence;
- supported/publication status.

Exit gate: no row can be read as complete from a lower evidence class than its claim requires.

Evidence: `source` + `review`.

## 5. Phase 1 — Binding gaps and conformance before product cutover

Objective: ensure the in-process binding used for Webview is mechanically capable of preserving the existing product seam, while closing or explicitly deferring other binding asymmetries.

### 1.1 Node family completeness audit

Compare `bindings/node` against the current C ABI family by family:

- engine settings, info, features and capabilities;
- session create/state/events/challenges/restore/token/maintenance/pump/reconnect/logout;
- Workshop details (including true multi-ID/App-scoped forms), search, author, personal, comments, post-comment, subscribe, favorite and resolve;
- player profiles and playtime used by WallHub;
- manifest file listing;
- download start/status/events/errors/pause/resume/cancel/release/destination and retention/terminal semantics;
- range open/read/feedback/close/release;
- redacted diagnostics and typed failures.

Implement only missing Node adapters; business behavior stays in Rust.

Exit gate:

- every Webview-required operation has a Node entry point or a recorded product decision that it is unused;
- Node constants, structs and failure ordinals match ABI minor 43 or later current source;
- invalid handles, buffer bounds, large `u64` values, abort/close races, capability absence, and secret non-retention have conformance coverage;
- clean Node consumer installs and runs against copied artifacts without compiling Rust during consumer use.

Evidence: `source` + `synthetic` + `build`.

Checks: `./scripts/check-node.sh`, `./scripts/check-node-range.sh`, `./scripts/check-bindings.sh`, `./scripts/check-c.sh`.

### 1.2 Kotlin/JNI mechanical parity guard

Android migration is not reopened. Instead, ensure later ABI additions did not leave Kotlin/JNI stale and that Android remains a thin adapter.

Exit gate:

- current ABI additions are represented or explicitly unavailable in Kotlin/JNI;
- no Steam protocol/content logic has moved back into Kotlin;
- AAR host/build conformance passes; device claims require the corresponding device run.

Evidence: `source` + `build`, and `device` only for runtime claims.

Checks: `./scripts/check-android-jni.sh`, `./scripts/check-android-aar.sh`, and when an authorized device is available `./scripts/check-android-aar-device.sh`.

### 1.3 Establish the C++ and .NET binding foundations

The C/C++ header is the high-level ABI contract. The .NET wrapper currently exposes only lifecycle/events/preview range. Before product cutover, establish the mechanical foundations; final family completeness follows Phase 2 capability implementation.

The .NET low-level protocol surface MUST NOT force raw secret-bearing grants through the public C business ABI. Implement a separately versioned native protocol bridge (or an equivalently reviewed memory-safe native seam) consumed only by the managed low-level assembly. It may expose Jobs/messages/generated models and explicit secret extraction/injection, while the C/Kotlin/Node/C++ high-level ABI remains secret-free. Both native surfaces bind the same Rust core/source version and share transport/session implementations rather than creating a second backend.

Exit gate:

- C++ ownership and all current public C declarations pass conformance;
- the .NET high-level `SafeHandle`/async/error patterns and RID native loading are established for current families;
- the .NET low-level protocol bridge has explicit version negotiation, ownership, buffer, secret, threading, and minor-breaking rules without weakening the C business ABI;
- Linux and Windows foundation consumers build and run against RID-specific native assets.

Final C++/.NET family parity and clean-install/live support remain Phase 4 gates after Phase 2 capabilities exist.

Evidence: `source` + `review` + `build`.

## 6. Phase 2 — General capability completion verified against source gaps

Objective: turn currently partial, product-specific, or modeled-only capabilities into the confirmed v1 SDK contracts. Every item in this phase is a v1 requirement. It may be rejected or deferred only after an explicit owner decision updates `PRODUCT_REQUIREMENTS.md` and every affected authoritative specification; none may be marked complete by inference.

### 2.1 Complete and evidence the five-class authentication matrix

Audit every supported binding and host class against anonymous, password-intent, Steam Guard, QR, and refresh-token restore/reconnect. Steam Guard is not one checkbox: email code, mobile/device code, and mobile device confirmation each require explicit choice, challenge, cancellation, timeout, and terminal semantics. QR types/secret-URI transport exist, but initiation, URI rotation, polling/confirmation, cancellation, timeout, and session transition remain Target work.

Exit gate:

- high-level flows exist for anonymous, password-intent, all three Guard variants, QR, and restore/reconnect without exposing low-level auth messages;
- password, Guard code, QR URI, and restore material follow their documented lifetime and redaction rules on success, replacement, cancellation, expiry, rejection, logout, and account switch;
- deterministic tests cover every transition, timeout, replacement challenge, disconnect, and capability-unavailable path;
- every supported binding maps the same state/challenge/error vocabulary;
- authorized live runs cover every authentication class/Guard variant on each applicable Linux, Windows, and Android host class; unsupported platform combinations are not marked Stable.

Evidence: `source` + `synthetic` + `build` + `live` + relevant `device`.

### 2.2 Define a high-level library/account family

Inventory existing personal Workshop lists, player profiles/playtime, license/package probes and product-info readers. Implement the confirmed content-oriented owned-library contract: bounded owned-App pages with App ID, name, icon/cover references, total/recent playtime, host-projected installed state, downloadable/ownership state, Workshop personal content/interaction, and source/freshness/degradation. Raw license/package details stay internal to high-level calls but remain available through the formal Rust/.NET low-level protocol interface.

Exit gate:

- the implemented interface matches `PRODUCT_REQUIREMENTS.md` and `PUBLIC_API_AND_BINDING_GUIDELINES.md`;
- no package token, license access token or raw product-info document crosses the high-level seam;
- synthetic mapping and live authorized reads cover every promised field;
- bindings expose equivalent semantics where v1 promises them.

Evidence: `review` + `synthetic` + `live` + `build`.

### 2.3 Complete Depot selection and the exact Workshop matrix

Implement the finite contracts in `PRODUCT_REQUIREMENTS.md` Sections 6.2, 6.3, and 9. Depot content selection covers public/named-beta branches, branch-password secret input, and OS/architecture/language/file filters. Workshop covers the enumerated text/App/tag/excluded-tag/tag-group/content-type/visibility/trend/language/date/ranking/page vocabulary plus details, search, author items, the four personal lists, comments read/post, subscribe, favorite, collection children, fields/statistics, and content resolution. Extend beyond that matrix only after an owner-approved requirements update and reviewed schema/service evidence.

Exit gate:

- every option and operation inside the v1 matrix is implemented and tested successfully across supported high-level bindings;
- typed `Unsupported` is reserved for requests outside the v1 matrix or explicitly Preview capabilities;
- no provider drops or substitutes a requested semantic silently;
- non-public branch inputs are validated, bounded and never log branch passwords or access material;
- live tests compare request intent and returned page semantics for every newly supported shape.

Evidence: `source` + `review` + `synthetic` + `live`.


### 2.4 Trusted direct-content route

Move only direct file URLs produced by validated Steam/Workshop responses into an SDK-owned typed download/Range route. The route must reject arbitrary caller URLs, bind origin/scheme/redirect/authorization policy, enforce size/range/deadline limits, share storage/telemetry semantics where applicable, and remain explicitly distinct from Depot content.

Exit gate:

- provenance is carried from the trusted response into the direct-content handle;
- arbitrary URLs and unbound redirects are rejected before content work;
- download, sequential Range, seek, cancellation, expiry, length/range mismatch, and redaction pass synthetic and live tests;
- Android and Webview remove their independent direct-content fetchers after parity.

Evidence: `source` + `synthetic` + `live` + `device` + `parity`.

### 2.5 Incremental update across manifest versions

Define the distinction between resume of one manifest-bound task and update from an old manifest to a new manifest.

Required design topics:

- matching/reusing verified chunks and files across versions;
- changed-file staging and verification;
- safe obsolete-file cleanup;
- interruption and rollback semantics;
- disk-space accounting;
- partial publication and recovery;
- cache/checkpoint version binding and migration;
- exact progress/duplicate-byte semantics.

Exit gate:

- an accepted design names durability and cleanup invariants;
- deterministic tests sweep interruption at every durable boundary;
- unchanged content is demonstrably not fetched again;
- changed and removed files produce the exact expected final tree;
- Linux, Windows and Android filesystem behavior is separately evidenced before support claims.

Evidence: `review` + `synthetic` + platform `device`; `live` for permitted real update interoperability.

### 2.6 Production platform adapters

Audit the generic `PlatformPort` vocabulary against the concrete first-party defaults required by `PRODUCT_REQUIREMENTS.md` Section 17 and implement all of them:

- Android Keystore credential envelope, stable device seed, system trust, explicit proxy/network-change integration, app-private durable root, lifecycle/background hooks, export and Media3 response adapters;
- Windows Credential Manager credential envelope, stable device identity, Windows trust, explicit proxy/network-change integration, filesystem durability/replacement, lifecycle hooks, and export/player examples;
- Linux Secret Service credential envelope with a fail-closed unavailable-store result, stable device identity, system trust, explicit proxy/network-change integration, filesystem durability/replacement, lifecycle hooks, and export/player examples;
- durable root quotas, reconciliation and cleanup on every platform;
- explicit host replacement seams without duplicating core business behavior.

Exit gate:

- each supported platform has concrete adapters for every required port;
- a declared port without backing material fails before network work;
- credential and network-change scenarios pass platform runtime tests;
- platform support matrix distinguishes build-only from runtime/live support.

Evidence: `source` + `synthetic` + `device` + `live` where Steam interoperability is claimed.

### 2.7 Remaining protocol/data-plane release gaps

Verify rather than assume the need and order for:

- complete deterministic protobuf generation and unknown-field policy;
- WSS live parity if it remains a promised transport;
- manifest signature verification/trust policy;
- CDN/proxy/system-network variants;
- stream in-flight deduplication/adaptive prefetch metrics;
- cache format migration and long-run pressure behavior;
- vulnerability and dependency remediation.

Each accepted item gets its own narrow testable slice and updates the affected specification. No broad “protocol complete” checkbox is permitted.

Exit gate: every v1 support claim has its specific source, deterministic, live/device and review evidence row.

Evidence: mixed; declared per item.


## 7. Phase 3 — Webview in-process parity and old-backend deletion

Objective: replace the Webview product's SteamKit2/DepotDownloader/.NET child process with the Node adapter over the same Rust composition root Android already consumes. This is the current product hard gate.

General rule: migrate one domain, compare old and new on equivalent authorized inputs, record parity, switch the product composition explicitly, then delete that old domain path. Per-request silent fallback is forbidden. Credentials and raw captures stay outside both repositories.

### 3.1 Product seam and test harness

Inventory the Webview process boundary, domain interfaces, HTTP contracts, settings, persistence, download queue, playback range behavior, and every file/build dependency that references the child process. Build an A/B harness that can select one backend for a complete test run, never silently within one request.

Exit gate:

- every child-process use is assigned to session, Workshop/player, download/resolution, range, diagnostics, or build/deployment;
- parity fixtures/oracles and redaction rules are defined before cutover;
- existing `/api/*` contracts and product-visible state transitions have a recorded compatibility matrix.

Evidence: `source` + `synthetic` + `review`.

### 3.2 Session parity

Replace process-backed logon/session orchestration with the Node session family and host-owned secure persistence. Cover account logon, typed challenges used by the product, refresh-token restore, account identity, logout, pump/maintenance, reconnect, generation loss, and redacted failures.

Exit gate:

- old and new paths reach equivalent signed-in/signed-out states for the same authorized account workflow;
- cold restore uses the product's secure store without password reuse or token logging;
- disconnect/reconnect and server-ended-session behavior are typed and bounded;
- product HTTP/UI contracts do not parse native diagnostic strings for control flow;
- the Webview session domain no longer spawns or communicates with SteamKit2.

Evidence: `synthetic` + `live` + `parity` + desktop `device`.

### 3.3 Workshop, personal library, and player parity

Move browse/search, details, collections, author items, personal lists, comments/posting, subscribe/favorite, persona names, and playtime used by Webview to Node binding operations. Preserve unknown/unsupported/denied distinctions.

Exit gate:

- equivalent queries return the same item identities and compared fields, with documented source/degradation differences;
- personal-list and mutation state is compared on the same authorized account;
- comments preserve ordering, paging and product contract;
- player/persona/playtime fields used by product UI are equivalent;
- unsupported filters are surfaced rather than silently ignored;
- the Webview Workshop/player/library domains no longer invoke the child process.

Evidence: `synthetic` + `live` + `parity` + desktop `device`.

### 3.4 Resolution and download parity

Move Workshop-to-content resolution, manifest file selection, task creation/control, durable recovery, destination mapping and terminal state to the Node binding. Product queue/notification projections may remain in Node; chunk and checkpoint authority may not.

Exit gate:

- the same permitted item resolves to the expected content identity on both paths;
- final published file trees, lengths and SHA-256 hashes match;
- task state/event/error mapping is recorded;
- pause, resume, cancel, process interruption and restart use Rust durable state and do not redownload the committed prefix;
- destination/path rejection and disk failures preserve safe behavior;
- no Webview domain constructs Depot keys, CDN tokens/URLs, manifests, chunk retries or checkpoint files;
- DepotDownloader is no longer invoked for migrated downloads.

Evidence: `synthetic` + `live` + `parity` + desktop `device`.

### 3.5 Range/playback parity

Replace process-backed playback reads with the Node range family while preserving Webview HTTP range and browser-facing contracts.

Exit gate:

- equivalent ranges return byte-identical content and correct EOF/error semantics;
- startup, sequential reads, seek, cancellation and cache reuse pass;
- at least one forced slow/fault case records bounded behavior and no stale seek work reaching the caller;
- browser rendering remains outside the SDK and no second Node chunk cache/fetcher is introduced;
- the video domain no longer invokes the old child process.

Evidence: `synthetic` + `live` + `parity` + desktop `device`.

### 3.6 Delete SteamKit2, DepotDownloader and the .NET process path

Deletion follows accepted parity, not just successful adapter compilation.

Delete:

- bundled SteamKit2/DepotDownloader assemblies and native helpers;
- process runner and stdio protocol/parsers;
- bootstrap wiring for the child process;
- duplicated session, resolution, manifest, chunk, retry, recovery, cache and range orchestration;
- .NET runtime/build/deployment dependency used solely by that backend;
- backend selectors and fallback code that are no longer needed.

Exit gate:

- repository search and build manifests contain no runtime dependency on SteamKit2, DepotDownloader, their stdio protocol, or the .NET child process;
- clean Webview install/build/runtime succeeds with the SDK binding only;
- session, Workshop, download and range E2E tests pass after physical deletion;
- rollback is Git history/artifacts, not a live dual backend;
- deletion and evidence are reviewed explicitly by the owner.

Evidence: `source` + `build` + `device` + `review`, backed by prior `parity` rows.


## 8. Phase 4 — Packaging and matrix end-to-end evidence

Objective: prove that ordinary consumers can install supported artifacts and exercise the same business contract without a Rust toolchain.

### 4.1 Implement and verify the confirmed v1 support matrix

The matrix is fixed in `PRODUCT_REQUIREMENTS.md` and `TECH_STACK.md`: Rust/C/C++ on Linux x86_64, Windows x86_64 and Android ARM64; Kotlin/Java on Android ARM64 API 26+; Node on Linux/Windows x86_64 across Active/Maintenance LTS; .NET 8+ on Linux/Windows x86_64. Current aspiration is not support.

Exit gate:

- the confirmed matrix names every supported artifact and required evidence;
- C ABI, minor-breaking source interface, and per-format migration/fail-safe policies are published; no deprecation period is promised;
- unsupported rows are explicitly absent or labeled preview.

Evidence: `review`.

### 4.2 Produce installable packages

Candidate artifacts, only where included by the matrix:

- Rust crate;
- Android AAR/Maven artifact;
- Node package with platform prebuilds;
- NuGet with Linux/Windows x86_64 RID-specific native assets;
- C/C++ headers, libraries and CMake package;
- symbols, checksums, source binding and license notices.

Exit gate:

- clean sample projects install from staged packages, not workspace path references;
- Rust crate consumers build with the documented MSRV toolchain; C/C++, Kotlin/Java, .NET, and Node consumers do not invoke Cargo, a native compiler, CMake, or the Android NDK;
- package contents and native loading are inspected per platform;
- no package contains credentials, raw fixtures, unapproved schemas or proprietary content.

Evidence: `build` + `review`.

### 4.3 Cross-binding contract tests

Run the same contract scenarios through native Rust and every supported binding: engine/session lifecycle, capability absence, Workshop fields, download events/results, range reads, cancellation, error mapping, large values and redaction.

Exit gate:

- equivalent inputs produce semantically equivalent states/events/errors;
- ownership, thread/callback and cancellation rules are documented and tested;
- ABI symbols/layouts remain compatible across produced native artifacts.

Evidence: `synthetic` + `build` + `device`.

### 4.4 Matrix E2E

For every supported platform/architecture, execute an authorized bounded E2E:

```text
install package
-> configure platform adapters
-> restore/login
-> Workshop/library read
-> resolve permitted content
-> download, interrupt and resume
-> verify final tree/hash
-> open range, read and seek
-> logout/close
```

Exit gate:

- every support-matrix row has a dated artifact hash, source commit, environment and observed result;
- output identity and state/error contract are compared across platforms;
- process death, network change, storage pressure and cancellation cases required by that platform pass;
- failures remain open rather than being converted into documentation claims.

Evidence: `live` + `device` + cross-platform comparison.

### 4.5 Manually approve, publish, and observe at least one Preview

After presenting the Preview manifest, known limitations, channels, and rollback/yank procedure to the owner, obtain explicit human approval and publish versioned Preview artifacts through the same package shapes and support matrix without labeling them Stable. CI may build candidates but MUST NOT upload them automatically. Preview release notes identify incomplete evidence, minor-breaking policy, migration expectations, known limitations, and feedback/security channels.

Exit gate:

- every intended Stable artifact has completed at least one installable Preview release;
- external clean consumers and both WallHub products consume the Preview artifacts rather than workspace paths;
- defects and interface changes discovered during Preview are resolved or explicitly reflected in updated requirements, migration notes, and a later Preview;
- all Stable promotion evidence remains reproducible for the final candidate.

Evidence: `build` + `live` + `device` + `review`.

## 9. Phase 5 — SteamKit-style maintainer release review

Objective: establish a sustainable protocol/schema maintenance process inspired by mature projects' discipline, without copying their implementation or generated code.

### 5.1 Pinned input and generator audit

Review every external schema/input by exact repository, commit, path, SHA-256, import closure, license/provenance status and generated-output notice. Review the independent generator/runtime/compiler pins and reproducibility.

Exit gate:

- a clean offline run regenerates byte-identical approved output;
- wildcard schema approvals and unreviewed imports are absent;
- generated diffs are human-reviewable and tied to conformance tests;
- release/legal status is recorded separately from local-development approval.

Evidence: `synthetic` + `review`.

### 5.2 Protocol compatibility review

For each maintained message/service family, review:

- source provenance and field coverage;
- exact wire vectors and bounds;
- request/response routing and multi-message behavior;
- authentication/authorization assumptions;
- secret redaction;
- retry/replay safety;
- behavior comparison against public references or black-box observations without code copying;
- affected high-level capability and live smoke test.

Exit gate:

- no high-level behavior relies on an unrecorded wire guess;
- schema updates cannot silently alter stable business semantics;
- a bounded update workflow opens a reviewed change rather than updating production inputs automatically.

Evidence: `synthetic` + bounded `live` + `review`.

### 5.3 Security, dependency, provenance and publication review

Perform the reviews that existing inventory checks explicitly do not claim:

- vulnerability audit;
- dependency/license approval;
- Steam terms, privacy and trademark review;
- schema extraction/redistribution and generated-output review;
- fixture and reference-use review;
- credential, diagnostic and update-channel threat review;
- SBOM and reproducible-build review.

Exit gate: maintainers review every listed risk in the release change, publish the resulting limitations/notices, and the owner approves or stops the release. No external audit or separate sign-off ledger is required; a passing inventory alone is still not evidence that the review occurred.

Evidence: `review`, with supporting `build`/`synthetic` artifacts.

### 5.4 Maintainer release candidate audit

Audit architecture invariants, public surface, support matrix, migration/deprecation notes, examples, diagnostics, provenance, artifact hashes and known limitations.

Exit gate:

- the owner explicitly approves the candidate source commit and artifact manifest through the release change;
- all P0/P1 findings are resolved or the release is stopped;
- remaining limitations are public and do not contradict package behavior.

Evidence: `review`.

## 10. Phase 6 — Manual release

Objective: publish deliberately after all gates close. No CI job may publish solely because a branch or tag exists.

### 6.1 Release rehearsal

Stage artifacts in a non-public location. Run clean installs, signatures/checksums, documentation links, examples, upgrade/rollback procedure and revocation response.

Exit gate: the exact staged artifact set passes the final matrix and its manifest binds every artifact to the reviewed source commit.

Evidence: `build` + `device` + `review`.

### 6.2 Human approval

Present the release manifest, support matrix, known limitations, security/legal approvals, SBOM, hashes and E2E evidence to the owner/release maintainers.

Exit gate: explicit manual approval naming the version and artifact manifest. Silence, a green CI run, or an existing tag is not approval.

Evidence: `review`.

### 6.3 Publish and verify

Publish only the approved artifacts to the approved channels. Verify registry metadata, downloads, signatures/checksums, install samples and documentation from outside the build workspace.

Exit gate:

- all channels contain exactly the approved artifacts;
- external clean consumers install and run the documented smoke test;
- rollback/yank procedure and security contact are active;
- release evidence is retained without secrets.

Evidence: `build` + post-publication `device`/runtime smoke + `review`.

## 11. Required repository checks

Use the narrow focused test while implementing, then the relevant stable scripts. The canonical full local sweep is:

```sh
./scripts/check.sh
./scripts/check-all.sh
```

Specialized gates include:

```sh
./scripts/check-c.sh
./scripts/check-abi.sh
./scripts/check-bindings.sh
./scripts/check-node.sh
./scripts/check-node-range.sh
./scripts/check-protocol.sh
./scripts/check-services.sh
./scripts/check-http-fault.sh
./scripts/check-process-resume.sh
./scripts/check-schema.sh
./scripts/check-supply-chain.sh
./scripts/check-android.sh
./scripts/check-android-aar.sh
./scripts/check-android-device.sh
./scripts/check-android-aar-device.sh
```

Run device checks only under their documented device preconditions. Android product Gradle builds use the authorized Windows worker, not the SDK LXC. A skipped toolchain/device check remains skipped, not passed.

## 12. Updating this plan

- Mark an item complete only after its exit gate is met and evidence is recorded in `progress.md` with the exact command/run and result.
- Keep this file concise: current work, dependency order and gates. Move investigation transcripts to `progress.md`.
- Do not copy volatile versions, device addresses, credentials, tokens, URLs or artifact locations into this plan.
- If source reality contradicts a baseline statement, correct the statement and add evidence; do not preserve stale narrative for continuity.
- If a new requirement changes architecture or public compatibility, update the affected authoritative specification first, then update this plan.
