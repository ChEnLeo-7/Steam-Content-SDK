# Steam Content SDK Use Cases

- **Status:** Authoritative behavioral use-case specification for the unreleased SDK. Each use case separates the verified Current baseline from the owner-confirmed v1.0 Target.
- **Authority:** This document is the normative English source for actor intent, preconditions, normal flow, failure semantics, cancellation, recovery, and observable acceptance behavior. `PRODUCT_REQUIREMENTS.md` governs scope and maturity; `ARCHITECTURE_AND_DATA_FLOW.md` governs architectural decisions; source and executable evidence govern whether a Target flow is Current. A Target flow MUST NOT be reported as Current without the evidence named here.
- **Current baseline commit:** `8a74960`
- **Security premise:** No use case permits passwords, Guard codes, QR URIs, refresh tokens, Depot Keys, CDN tokens, signed URLs, proxy authorization, or raw captures in chat, logs, fixtures, generic events, or reports.

## 1. Actors and common concepts

### 1.1 Actors

- **Application host:** Embeds the SDK, configures platform ports, presents UI/CLI, and owns product policy.
- **Platform adapter:** Supplies trust, proxy route, secure storage, lifecycle scheduling, destination/export integration, notifications, and player response mapping.
- **End user/operator:** Owns or is authorized to use the account and content; enters secrets locally and approves challenges.
- **Steam Content Engine:** The one Rust composition root that owns Steam/content behavior.
- **Steam services/CDN:** External systems; their responses are untrusted protocol inputs.
- **Low-level Rust/.NET consumer:** Intentionally uses the formally public SteamKit-style protocol interface; minor releases may break it with migration notes.

### 1.2 Common states

Session states and task states are typed. For downloads, at minimum:

```text
Queued -> Resolving -> Downloading -> Verifying -> Committing -> Completed
                         |                |
                         +-> Paused       +-> Failed
                         +-> Cancelled
```

Controls are requests. A successful pause/resume/cancel call means **accepted**, not settled. Settlement is observed in a later revision/event.

### 1.3 Common invariants

1. Capability negotiation precedes optional family use.
2. Unknown, absent, empty, denied, unsupported, degraded, cancelled, and failed are distinct.
3. Caller identities are not authorization material.
4. Content authorization remains inside the core.
5. Only durable state is resumable.
6. Every size, offset, counter, ID conversion, and allocation is bounded and checked.
7. Generic diagnostics remain redacted.
8. A host may cancel at any time; the core settles at a documented cooperative boundary.

## 2. UC-01 — Create and inspect an engine

**Actors:** Application host, platform adapter.

**Intent:** Construct the SDK with explicit platform material and discover what this engine can actually do.

**Preconditions:** The host has selected a session mode and supplied required trust, device identity, network monitoring, storage root, and any required proxy route.

**Normal flow:**

1. Host queries library ABI/features.
2. Host creates an engine using versioned settings.
3. Core validates `struct_size`, trust roots, proxy route, storage root, limits, and session mode before network work.
4. Host reads engine information and per-family capability masks.
5. Host calls only operations supported by both the library interface and configured provider.

**Failures:** Invalid struct size, unsafe path, missing roots, unsupported proxy policy, invalid limits, incompatible ABI major, or unavailable family is typed and occurs before unsafe work.

**Cancellation/shutdown:** Engine close rejects new work, settles/invalidates children in documented order, and is idempotent at the engine interface. Later child use returns invalid handle.

**Current:** Preview engine lifecycle, capability query, versioned structs, opaque handles, synchronized registry, redaction, and deterministic shutdown exist. ABI source minor is 43.

**v1.0 Target:** The same semantic flow is available through every Stable binding.

**Verification:** ABI layout/runtime tests; too-small/exact/larger struct tests; invalid-handle sweep; concurrent independent handles; clean binding consumers.

## 3. UC-02 — Start an anonymous session

**Actor:** Host needing public capabilities.

**Normal flow:**

1. Create an engine/session in anonymous mode.
2. Core discovers bounded CM candidates, establishes an accepted encrypted transport, sends hello/logon, and publishes typed state.
3. Host reads negotiated anonymous capabilities.
4. Host performs only operations Steam permits anonymously.
5. Host logs out or closes the session.

**Failures:** Directory, route, TLS, protocol, remote-close, timeout, rate-limit, or unsupported-service failures remain distinct. The SDK does not upgrade silently to account authentication.

**Cancellation:** Cancelling logon closes/discards ambiguous physical transport and produces a terminal typed state.

**Current:** Implemented with live evidence for anonymous logon; environment-specific route failures are represented explicitly.

**Target:** Stable on supported hosts with TCP/WSS route evidence and no credential requirement.

## 4. UC-03 — Password-intent account logon

**Actors:** User, host, engine.

**Preconditions:** Account identifier is known; password is available only through a local echo-disabled prompt or host secure input.

**Normal flow:**

1. Host begins account logon without placing a password in arguments, logs, or environment snapshots.
2. Core requests password bytes through the host-owned secret seam for the bounded operation.
3. Core obtains the reviewed RSA key, encrypts the password intent, starts authentication, and polls under explicit limits.
4. The service may list alternate Guard methods beside an explicit `None` confirmation. `None` means this attempt requires no user confirmation: core keeps polling and must not emit a code/device challenge merely because an alternative is listed.
5. If no challenge is required, core completes CM access-token logon and publishes authenticated identity.
6. Core returns opaque restore material only through the explicit restore-material interface; host persists it in platform secure storage if policy allows.

**Failures:** Invalid credentials, password-key failure, encryption failure, service refusal, challenge required, timeout, transport loss, and protocol mismatch are typed. A remote close is not reclassified as invalid credentials.

**Cancellation:** Stops polling/logon, drops transient password material, and does not persist a partial credential.

**Current:** Password-intent logon and CM handoff are implemented and have live evidence; not every challenge variant has live evidence.

**Target:** Stable across supported bindings with identical typed failure families.

## 5. UC-04 — Complete Steam Guard interaction

**Actors:** User, host, engine.

**Variants:** Email code, mobile/device code, mobile device confirmation.

**Normal flow:**

1. Engine performs one immediate status read, then emits a challenge kind and identifier plus the exact offered completion choices only if Steam has not already issued a login token. It does not add delayed preflight polls once Steam explicitly names a challenge.
2. Host renders only the appropriate UI; device confirmation is shown immediately while bounded status polling continues in parallel.
3. For a code choice, host collects the code locally and submits it with the challenge identity.
4. For device confirmation, host instructs the user to approve in the Steam mobile app and selects confirmation without fabricating a code.
5. Core resumes bounded polling; repeated/duplicate completion is handled according to the typed protocol result.
6. Authentication completes or returns a typed refusal.

**Failures:** Wrong/expired code, challenge rotation, unsupported choice, no pending challenge, timeout, cancellation, and remote refusal are distinct.

**Current:** Challenge vocabulary, available-choice negotiation, code response, device-confirmation choice, and ABI accessors exist. Complete live/device proof for each variant is not established at this baseline.

**Target:** Every variant has synthetic plus authorized live/device evidence before Stable.

## 6. UC-05 — QR authentication

**Actors:** User with Steam mobile app, host, engine.

**Normal Target flow:**

1. Host starts QR authentication explicitly.
2. Core publishes a secret QR URI for rendering through the typed challenge accessor—not a generic event/log.
3. Host renders but never persists, logs, copies to telemetry, or transmits the URI elsewhere.
4. Core polls under bounded deadlines and republishes a rotated URI if Steam rotates it.
5. User approves on the mobile device.
6. Core completes authenticated CM logon and provides opaque restore material according to host policy.

**Failures/cancellation:** Expired/rotated QR, refusal, timeout, lost transport, and cancellation are typed; cancellation invalidates displayed challenge material.

**Current:** QR challenge types and URI redaction/access rules exist. A complete operational QR-begin/rotation flow is not Current.

**Target verification:** Synthetic rotation/cancel tests plus authorized device approval and restore evidence.

## 7. UC-06 — Restore, reconnect, logout, and switch accounts

**Normal flow:**

1. Host loads opaque restore material from a platform secure store.
2. Core imports it and performs token logon with the required account identity header.
3. On success, one session serves Workshop/content operations.
4. Host schedules `maintain`, the sole heartbeat/timer driver. `pump` only drains arrived messages; an idle pump does not change link state. Confirmed link death or heartbeat timeout publishes `Disconnected`. Reconnect abandons pending correlations safely and never replays operations automatically.
5. Logout closes the session and requires local restore material to be removed.
6. To switch accounts, host logs out/replaces the current identity; sessions do not stack.

**Failures:** Missing token, malformed token, revoked/refused token, storage read/write failure, server-ended session, network interruption, and protocol adapter failure remain distinct. A rejected token is dropped; a transport failure does not prove rejection.

**Cancellation/recovery:** Interruption before authentication leaves no fabricated signed-in state. The host may retry using still-valid stored material according to typed failure advice.

**Current:** Restore/reconnect/logout/account replacement exist; Android device history records cold-start restore. Host secure-store implementations remain platform-owned.

**Target:** Equivalent behavior and secure-store examples on every supported package/platform.

## 8. UC-07 — Browse, search, filter, and rank Workshop content

**Actors:** Public or authenticated host.

**Normal flow:**

1. Host constructs a bounded query: App scope, text, tags, content type, visibility, trend window, supported ranking, cursor/offset, and page size.
2. Core validates every requested semantic.
3. Session-backed Workshop provider performs the request and returns typed rows, page state, source, and degradation.
4. Host reads scalar/text/tag fields through the idiomatic binding and renders missing/unknown fields honestly.
5. Host requests the next page using returned page state.

**Failure rules:** Unsupported ranking/filter is refused, not replaced by relevance. Rate limits carry retry advice. A provider/source failure is not an empty page. Client-side filtering cannot fabricate server totals.

**Cancellation:** A synchronous bounded call respects its deadline; async binding cancellation stops waiting and discards ambiguous results.

**Current:** Search, paging, tags, content types, several rankings, source/degradation models, and App-scoped variants exist. Evidence is not equivalent across all bindings/platforms.

**Target:** Complete filter/ranking vocabulary required by WallHub, including friend rankings, has stable cross-binding behavior.

## 9. UC-08 — Read Workshop details, collections, comments, author and personal lists

**Normal flow:**

1. Request one or 2–16 true item IDs; include owning App when the service requires it. A multi-ID request preserves input order and duplicate positions and reaches the provider once.
2. Read detail fields and availability/source metadata. Each requested position has its own success/failure result, so one failure never erases successful siblings.
3. For a collection, read ordered child IDs from the same detail result.
4. Read tags individually and views/statistics without delimiter encoding.
5. Request author items or an authenticated personal list (`published` where required, subscribed, favorited, voted).
6. Request comments with explicit ordering and paging.
7. Optionally resolve persona/avatar-hash facts for displayed authors.

**Failures:** One bad ID in a multi-ID request is represented per-item where the interface permits. A failed personal-list request MUST NOT become a successful empty list. Missing persona, comment, or preview data remains missing/unknown.

**Current:** These families and ABI surfaces largely exist. The recorded voted-list product path has shown a typed invalid-input failure; that is a failure, not evidence of an empty list.

**Target:** Every operation has conformance plus live/device evidence and identical failure-versus-empty semantics.

## 10. UC-09 — Mutate Workshop state

**Variants:** Subscribe/unsubscribe, favorite/unfavorite, post comment.

**Normal flow:**

1. Host verifies authenticated capability and obtains acting account identity from the session—not by parsing a stored token.
2. Host sends desired state or bounded comment text.
3. Core performs the mutation and returns confirmed new state or comment identity through a typed result.
4. Host updates its projection only after confirmation.

**Failures:** Authentication required, authorization denied, rate limited, invalid input, item unavailable, and transport failure are distinct. A bare `false` is never both “not subscribed” and “operation failed.” Comment text never appears in diagnostics.

**Cancellation:** If outcome is ambiguous after transport loss, the core reports ambiguity/failure; host may refresh state rather than assume success.

**Current:** Mutation interfaces exist; evidence differs by operation/platform.

**Target:** Full WallHub parity and supported-binding equivalence.

## 11. UC-10 — Read the owned-library content application view

**Actors:** Authenticated user, host.

**Normal Target flow:**

1. Host requests a bounded page/list of content-relevant owned applications.
2. Core returns App identity, name, icon/cover references, total/recent playtime, host-projected installed state, downloadable/ownership availability, Workshop/personal-content capability, and source/freshness/degradation. Every playtime field carries `present`: no returned App record is distinct from a present record with zero minutes.
3. Host selects an App and uses Workshop/content interfaces to browse or operate on content.
4. Every download/stream operation rechecks operative authorization.

**Failures:** License data unavailable, partial App metadata, rate limit, unsupported App, or session expiry are explicit. The core never claims every owned App has SDK-downloadable content.

**Current:** Per-App playtime, product-info/license primitives, and personal Workshop lists exist, but no single Stable aggregated owned-library application view exists across bindings.

**Target:** The aggregate interface described by `PRODUCT_REQUIREMENTS.md` Section 10.

## 12. UC-11 — Resolve Workshop content

**Normal flow:**

1. Host supplies `WorkshopId`, owning `AppId` when known, and a validated branch (default `public`).
2. Core reads trusted published-file content identity.
3. Core resolves Workshop depot/AppInfo fallback only when the item did not supply a manifest.
4. Core obtains the Depot Key, Manifest Request Code, content servers, and exactly one authorization record per candidate internally. A public candidate has no token or expiry; an authenticated record has both a non-empty secret and a non-zero expiry.
5. Core fetches/decodes/caches the Manifest. A candidate's token is never reused for another candidate; one logical fetch permits at most one reactive refresh and only when the replacement remains bound to that same candidate. Redirects rebind to the target candidate's own authorization.
6. Core returns a redacted content target/handle.
7. Host may list files, start download, or open a stream without seeing secrets.

**Failures:** Item not found, missing App scope, no content identity, branch absent, no entitlement, missing key/code/server/auth, session loss, CDN refusal, malformed Manifest, unsafe path, and unsupported content are typed by stage.

**Cancellation:** Cancels bounded service/CDN work and leaks no access material.

**Current:** Operational resolution and content-target composition exist with live/device evidence for selected items.

**Target:** Stable across supported packages and content entry variants.

## 13. UC-12 — Enter content by App/Depot/Manifest or non-default branch

**Actors:** Advanced consumer.

**Normal flow:**

1. Consumer supplies typed non-zero App/Depot/Manifest identities or selects a Depot and validated branch.
2. Core verifies/obtains authorization for the account/session.
3. If using a branch, core reads that exact Depot branch manifest; it does not borrow another Depot's manifest.
4. The resulting target enters the same Manifest/CDN/download/Range pipeline as Workshop resolution.

**Failures:** Identity mismatch, absent branch, unsafe branch token, missing entitlement, or unavailable authorization is typed.

**Current:** Lower-level identities, branch policy, and advanced composition primitives exist; no promise is made that every binding exposes a polished Stable form.

**Target:** Every supported high-level binding exposes typed App/Depot/Manifest and App/Depot/branch routes with equivalent authorization, filter, failure, and secret-handling semantics. Rust/.NET low-level consumers additionally have protocol-level primitives.

## 14. UC-13 — Handle a direct published-file URL

**Actors:** WallHub/product host.

**Normal flow:**

1. The SDK's own validated Workshop/details reader identifies a direct published file URL and no Depot-backed target.
2. The core validates the response source, URL origin/scheme, expiry and redirect policy, then mints an opaque direct-content handle; bindings cannot construct or mutate this handle from an arbitrary URL.
3. Download and Range operations accept only that handle and enforce origin, redirects, limits, cancellation, storage, and Range rules without reinterpreting the route as a Depot.
4. Host maps SDK progress/playback into product UI.

**Failures:** Expired/refused URL, redirect refusal, TLS, length/range mismatch, or cancellation belongs to the direct route and is not reclassified as Depot failure.

**Current:** Recorded WallHub behavior keeps direct-file download/playback product-owned while depot-backed content uses SDK download/Range.

**Target:** Promote only trusted Steam/Workshop-produced direct URLs into an SDK-owned typed download/Range route. Arbitrary caller URLs remain out of scope.

## 15. UC-14 — List manifest files and select content

**Normal flow:**

1. Host opens a file-list handle from a resolved target.
2. Core exposes normalized relative path, checked 64-bit size, flags, and chunk count.
3. Host filters directories and selects a content file using product policy.
4. Selected file enters download or Range use cases.

**Failures:** Directory-as-file, unsafe path, absent file, overflow, encrypted-name failure, or stale target is typed.

**Current:** Manifest file listing exists through the shared data plane.

**Target:** Every Stable binding can enumerate safely without receiving keys/tokens/URLs.

## 16. UC-15 — Start and complete a download

**Normal flow:**

1. Host negotiates download capability and supplies content identity plus safe relative destination.
2. Core creates a task in `Queued`, then reports `Resolving` only when resolution begins.
3. Core fetches encoded chunks with bounded process-wide/per-task concurrency, candidate failover, retries, and authorization refresh.
4. Core decrypts, decompresses, verifies, writes staging, crosses durable checkpoints, and updates coherent task snapshots/events.
5. Core verifies files and publishes them.
6. Task settles `Completed`; host reads final outcome/tree through non-secret interfaces.

**Failures:** Resolution, authorization, network, corruption, storage, checkpoint, unsafe path, partial commit, session generation loss, or cancellation has a stable typed family. Progress counters retain their distinct meanings.

**Cancellation:** Accepted immediately, settled later. Durable committed work remains reusable.

**Current:** Download control, task snapshots/events, bounded concurrency, durable checkpointing, verification, and publication exist; real/device evidence is recorded for selected WallHub paths.

**Target:** Stable on all supported platforms with byte-identical results.

## 17. UC-16 — Pause, resume, restart, and switch accounts during download

**Normal flow:**

1. Host requests pause; task settles only after a durable boundary and publishes `Paused`.
2. Host may destroy the process/engine.
3. New engine enumerates/reconciles durable task/checkpoint/staging state.
4. Resume rebuilds the content target under a valid session and reuses verified committed chunks.
5. If the active account changed, core reauthorizes the content before fetching; it MUST NOT reuse account-bound live authorization from the prior account.
6. Completion clears task registry/checkpoint state according to policy.

**Failures:** Corrupt journal, missing staging, changed Manifest, lost entitlement, rejected restore token, storage failure, or session-generation loss is explicit. An orphan staging file is not resumable.

**Current:** Durable-only rebuild/resume, torn-tail recovery, task registry, reconciliation, and account session replacement exist. Complete Stable account-switch-during-download behavior requires integration evidence.

**Target:** No committed chunk is refetched unless validation fails or the new manifest requires it.

## 18. UC-17 — Incrementally update installed content

**Normal Target flow:**

1. Resolve the new Manifest and inspect the current published tree/cache/checkpoint state.
2. Construct a deterministic old-to-new update plan.
3. Verify and reuse identical files/chunks.
4. Download only missing/invalid chunks into staging.
5. Verify the complete new content set.
6. Publish changed files and remove obsolete files only under safe, scoped deletion rules.
7. Report reused/downloaded/removed/committed counts separately.
8. Resume the same plan after interruption using versioned durable state.

**Failures:** Manifest change during operation, unsafe obsolete path, local modification, insufficient space, partial commit, corruption, or lost entitlement is typed. Unrelated host files are never deleted.

**Current:** Chunk/file verification, checkpoint/cache reuse, restart, and per-file publication primitives exist. A complete public manifest-to-manifest update transaction and obsolete-file policy are not Current.

**Target verification:** Synthetic mutation matrix, process kill at each durable boundary, and live cross-version permitted content evidence.

## 19. UC-18 — Open and use a Depot-backed Range stream

**Normal flow:**

1. Host resolves content and selects a manifest file.
2. Core opens a stream sharing the authorized chunk source and cache with downloads.
3. Host performs checked 64-bit `read_at` calls.
4. Core maps ranges to chunks, prioritizes foreground demand, deduplicates overlap, verifies bytes, and returns available content.
5. Host reports playback demand/seek; core advances generation and cancels stale prefetch.
6. Close/cancel releases stream resources deterministically.

**Failures:** Out-of-bounds read, missing chunk, authorization/session loss, network timeout, corruption, cache/storage failure, unsupported file, and cancellation are typed.

**Recovery:** A later stream may reuse verified durable cache. No old handle survives process death.

**Current:** Range mapping, cache, seek generations, source bridge, host-facing Range family, and Android start/seek/cancel device evidence exist. A deliberately forced rebuffer reading remains incomplete in recorded evidence.

**Target:** Start, sequential playback, seek, cancellation, rebuffer, cache reuse, memory and first-byte requirements pass on all supported adapters.

## 20. UC-19 — Run low-level Rust/.NET protocol and content operations

**Actor:** Protocol researcher or advanced Rust/.NET integrator.

**Intent:** Use the formally public SteamKit-style protocol interface without forcing high-level consumers to understand Steam internals.

**Normal flow:**

1. Consumer selects CM, Job, handler, generated-message, service, CDN, Depot, download, or stream primitives.
2. Consumer supplies explicit bounded configuration and adapters.
3. When required, consumer explicitly extracts or injects a secret-bearing value; default formatting remains redacted and no automatic persistence occurs.
4. Steam responses remain the authorization authority; the interface does not manufacture access material or bypass controls.
5. Tests use synthetic/loopback fixtures or the bounded authorized live envelope.

**Failures:** Low-level typed errors may expose protocol detail but generic diagnostics remain secret-safe. Minor releases may contain documented source-breaking changes.

**Current:** Rust modules exist and are the most complete integration surface; the current .NET wrapper does not yet expose them.

**Target:** Rust and .NET publish the documented low-level interface alongside, but separate from, the preferred high-level product interface.

## 21. UC-20 — Consume the SDK from .NET

**Actor:** C#/.NET application.

**Current flow:**

1. Reference the local managed source preview.
2. Load the matching local native library.
3. Create an engine through `SafeHandle`-style ownership.
4. Use the preview in-memory stream primitives.

**Current limitation:** Session, Workshop, download, content resolution, manifest listing, and real Range families are not exposed by the current .NET wrapper. There is no NuGet package or Windows/Linux RID asset matrix. This MUST NOT be described as a full .NET SDK.

**v1.0 Target flow:**

1. Install a NuGet package without a Rust/C compiler toolchain.
2. Native asset selects by supported RID.
3. Use `Task`, `IAsyncEnumerable`, `CancellationToken`, and `IAsyncDisposable` over the same stable business families as Rust/Kotlin/Node.
4. Typed errors and capability negotiation preserve ABI semantics.
5. `SafeHandle` owns every native handle and deterministic async disposal settles cancellation/close.

**Verification:** Clean Linux and Windows consumers, package install, ABI mismatch refusal, cancellation, events, download resume, Range reads, and no native leak.

## 22. UC-21 — Consume the SDK from Kotlin/Java and Node/Web

### Kotlin/Java

**Current:** Local AAR/JNI preview, Kotlin wrapper, Java compile surface, and ARM64 device harness exist. Publication/support is not claimed.

**Target:** Android app supplies Keystore-backed restore material, lifecycle scheduling, storage/export, proxy/trust, and Media3 adaptation. Kotlin exposes idiomatic suspension/event flows; Java exposes futures/listeners. JNI details and raw handles remain hidden.

### Node/Webview

**Current:** Local Linux x64 N-API preview exists; Webview product migration and old child-process deletion are incomplete.

**Target:** Node exposes Promise/AsyncIterator/AbortSignal and bounded Buffers. A thin `SteamContentCore` adapter preserves existing `/api/*` product contracts while all Steam/content behavior executes in the Rust engine. Then the SteamKit2/DepotDownloader process stack and duplicated Node orchestration are deleted.

## 23. UC-22 — Observe diagnostics and telemetry safely

**Normal flow:**

1. Host opts into local metrics/log sinks.
2. Core reports state, bounded counters, timing, retry/candidate/cache/seek/rebuffer facts, and typed failure stage.
3. Host correlates using task/session handles or approved non-secret identifiers.
4. Exported diagnostics pass redaction checks.

**Failures:** Sink failure MUST NOT break content correctness. Metrics disabled means no collection, not zero-valued fabricated evidence.

**Current:** Redacted counters, diagnostics, secret-safe `Debug`, and secret scans exist across major paths.

**Target:** Published privacy inventory and optional diagnostic-bundle policy; no remote analytics by default.

## 24. UC-23 — Handle unsupported, degraded, and changing Steam behavior

**Normal flow:**

1. Host reads capability/source/degradation data.
2. It attempts only semantically supported operations.
3. If Steam behavior contradicts the model, core stops the affected path, records only a redacted observation, and returns a typed failure.
4. Maintainers update the model, tests, affected specification, and compatibility/migration notes before resuming.

**Forbidden behavior:** Guessing protocol fields, disabling TLS, broadening limits, bypassing entitlement, silently changing sort/filter, silently falling back to another backend, or claiming success from build evidence.

**Current:** This evidence-driven stop rule is established and repeatedly used in repository history.

## 25. WallHub end-to-end acceptance scenarios

### 25.1 Android frozen parity

A release MUST preserve:

- cold-start restore without password;
- browse/detail/personal lists/comments/mutations/persona/playtime according to capability;
- Workshop resolution and full download through the SDK;
- pause/resume/cancel and durable process recovery;
- local published content recognition;
- Depot-backed playback start, seek, cancellation, and Target rebuffer evidence;
- after the v1 target migration, trusted direct-file URL routing is served by opaque SDK handles and the Android product's independent direct fetcher is deleted; arbitrary URLs remain rejected;
- no kSteam or application-local Steam data plane reintroduced.

### 25.2 Webview deletion gate

Before deleting the old Webview backend, the new path MUST demonstrate on identical inputs:

- session/challenge/restore parity;
- Workshop field/page/filter/mutation parity;
- download tree/hash/progress/recovery parity;
- Range bytes/seek/cancel/cache/latency parity;
- process/lifecycle/error mapping parity;
- preserved `/api/*` contracts or a separately approved migration.

After evidence, bundled SteamKit2/DepotDownloader, child-process protocol, duplicated Node backend domains, queue/recovery/cache authority, and old .NET runtime dependency are deleted. Keeping them as silent fallback fails acceptance.

## 26. Global verifiable requirements

For every use case promoted to Stable:

1. A deterministic negative test catches its principal failure mode.
2. Bounds, overflow, invalid input, cancellation, and redaction are tested.
3. The public interface and every claimed binding produce equivalent state/error semantics.
4. Live Steam behavior has bounded authorized evidence when the use case depends on Steam.
5. Each claimed platform has runtime/device—not only build—evidence.
6. Persistent behavior is tested across process reconstruction.
7. Capability negotiation refuses unavailable variants before product code depends on them.
8. Documentation identifies Current versus Target and names any incomplete evidence.

## 27. Update triggers

This document MUST be reviewed when:

- an actor, entry point, authentication class, state, error family, or capability changes;
- a Current implementation/evidence statement changes at a new baseline;
- WallHub adds/removes a user-visible flow or changes its deletion/parity criteria;
- direct URL ownership changes;
- branch/filter/ranking, owned-library, incremental-update, or Range semantics change;
- a binding gains or loses a business family;
- cancellation, durability, account switching, secret handling, diagnostics, or support policy changes;
- an owner-approved product or architecture decision supersedes a flow.

Every change MUST update the baseline commit and add or reference executable evidence. Target behavior MUST remain explicitly labeled until that evidence exists.
