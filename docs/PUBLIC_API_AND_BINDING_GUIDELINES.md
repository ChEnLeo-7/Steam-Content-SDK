# Steam Content SDK Public Interface and Binding Guidelines

| Metadata | Value |
|---|---|
| Status | Authoritative public-interface and binding specification |
| Language | English (normative source) |
| Baseline | `8a74960` |
| Scope | Rust interfaces, native C ABI, C++, Kotlin/Java, Node/TypeScript, and .NET |

## 1. Authority

This document defines what callers must know to use a module correctly: types, invariants, ordering, errors, ownership, threading, resource limits, maturity, and compatibility. Source and generated declarations remain authoritative for exact machine values at a commit. If source and this specification disagree, stop, establish whether source or specification is wrong, and update both deliberately.

The project uses two public layers:

1. **Application interface:** high-level session, Workshop, owned-library, content, download, cache, and Range operations. This is the preferred interface in every language.
2. **Protocol interface:** SteamKit-style CM, jobs, messages, generated protocol types, handlers, and content primitives, formally exposed only in Rust and .NET. It is public and documented, but minor releases may contain breaking changes with migration notes.

Bindings are adapters at a seam. They translate language conventions; they never implement Steam, authorization, retry, Manifest, download, cache, or Range policy.

## 2. Maturity and compatibility

- **Stable** means supported, documented, clean-install tested, runtime/live verified for every claimed package/platform row, and covered by the current support window. It does **not** mean minor-version source compatibility.
- **Preview** means no support or compatibility promise. A preview capability may be reshaped or removed.
- **Experimental** means research-facing and incomplete; capability reporting must expose its limits.
- **Deprecated** is informative only. The project does not guarantee a deprecation period before a minor breaking release.

Versions use `major.minor.patch`, but the project does not claim strict SemVer. Patch releases must be compatible fixes. Minor releases may break source interfaces or versioned durable formats; release notes and a migration guide are mandatory. Stable support covers the latest stable minor and the immediately preceding stable minor, without a guaranteed time duration.

The native C ABI has its own contract: within one ABI major, changes are append-only and binary compatible. A signature, layout, ownership, error, or semantic break requires a new ABI major. Current baseline is ABI `0.43`, not a v1 promise.

## 3. Current interface ledger

At the baseline:

- the authoritative implementation is `crates/sc-content-ffi`;
- the public C declaration is `bindings/cpp/include/sc/steam_content.h`;
- the public-symbol baseline contains 94 `sc_*` exports;
- C is the broadest non-Rust surface;
- Kotlin/JNI is the most complete language adapter but does not yet expose every ABI 43 addition as an idiomatic Kotlin operation;
- Node lacks parts of later multi-ID, task snapshot/retention, extended stream, and failure surfaces;
- .NET is an early lifecycle/event/preview-stream subset;
- Java is currently a compile consumer of the AAR rather than an independently runtime-verified interface;
- the Rust, C, and Kotlin session failure ordinals include `SC_SESSION_FAILURE_RATE_LIMITED = 9`; native C conformance statically verifies the value.

Remaining gaps are tracked defects, not permitted permanent asymmetries. No binding is supported or published at this baseline.

## 4. High-level application interface

Every supported language must provide equivalent business semantics for:

- engine creation, capability inspection, close, and platform configuration;
- explicit anonymous or account sessions, authentication challenges, restore, reconnect, maintenance, logout, and account identity;
- complete Workshop reads and mutations, including 2–16-ID detail batches that preserve input order and duplicates, make one provider call, and retain successful siblings beside per-item failures;
- content-oriented owned-library views;
- Workshop/App/Depot/Manifest/branch content resolution;
- trusted Steam-published direct-file content;
- manifest file listing;
- download start, snapshots, events, pause, resume, cancel, failure, terminal result, and release;
- cache inspection/reconciliation where part of the high-level contract;
- Range open, checked reads, playback demand, telemetry, close, and release.

The high-level interface must not expose CM endpoints, Job IDs, protobuf messages, raw licenses, package tokens, Depot Keys, request codes, CDN tokens, proxy authorization, signed URLs, or refresh-token contents.

## 5. Rust public interface

Rust provides:

- idiomatic async high-level interfaces from `sc-content`;
- typed domain models and errors;
- advanced content modules where documented;
- the formally public low-level protocol interface.

High-level callers should not assemble providers or a second production composition root. Provider injection remains available for tests and specialized embedding, but production application behavior must compose through `sc-content`.

Low-level Rust protocol consumers may read and inject raw secret material when the operation requires it. Secret types must redact `Debug`/display by default, must not implement accidental serialization, and require an explicit extraction operation. The caller assumes storage, logging, and compliance responsibility. Steam service responses remain the authorization authority; the interface does not manufacture authorization or provide bypass tools.

## 6. .NET public interface

The v1.0 NuGet package is a required supported artifact on Linux x86_64 and Windows x86_64 with .NET 8 as the minimum.

The high-level managed interface uses the secret-free C business ABI. The SteamKit-style low-level managed interface uses a separately versioned native protocol bridge (or equivalently reviewed memory-safe native seam) that is not exposed to C/C++, Kotlin/Java, or Node. Both bind the same Rust core/source version and share one transport/session implementation; this is an additional interface, not a second backend.

It must provide:

- `SafeHandle` for every native handle;
- `Task`, `IAsyncEnumerable`, `CancellationToken`, and `IAsyncDisposable` conventions;
- RID-specific native assets selected without a Rust or C/C++ toolchain;
- all stable high-level business families;
- a SteamKit-style low-level protocol interface, including jobs, messages/handlers, generated protocol models, and explicit secret extraction/injection;
- total typed error mapping with preserved unknown values;
- deterministic callback/threading and disposal rules.

The current .NET preview is not this target and must never be described as complete.

## 7. C ABI

### 7.1 Shape

Use:

- opaque integer handles;
- fixed-width integers;
- UTF-8 pointer/length spans;
- versioned structs beginning with `struct_size`;
- caller-owned buffers and two-pass length queries;
- explicit release functions;
- status return plus typed last-error/detail queries;
- command/task handles and bounded event polling;
- feature and capability negotiation;
- panic containment on every entry point.

Never expose Rust layout, `Future`, trait objects, unwinding, borrowed memory with ambiguous lifetime, platform objects, or raw secret-bearing internal grants.

### 7.2 Append-only rules

Within an ABI major:

- every call validates the caller-declared size before reading or writing;
- accept a larger future struct, read/write only the known prefix, preserve caller-owned trailing bytes, and never access beyond the declared size;
- accept an older smaller struct when all required fields fit, leaving unavailable appended fields at documented defaults;
- append fields only after the prior known size;
- append enum/ordinal values without renumbering;
- add symbols without changing existing signatures;
- preserve documented ownership, threading, error, and cancellation meaning;
- unknown future values must be representable and safely rejected or preserved;
- every ABI addition must update implementation, C header, symbol baseline, layouts, conformance, and affected bindings in one change.

The former `SC_SESSION_FAILURE_RATE_LIMITED = 9` mismatch is closed: Rust, C, Kotlin, and native C conformance now agree. `test-sources/native/abi/interface-ledger.json` and `check-interface-ledger.py` mechanically guard the broader ABI/binding ledger.

### 7.3 Handles and ownership

- A successful create/open returns one owned handle.
- Release is explicit and idempotence is documented per handle family.
- Parent close rejects new work and follows the documented child shutdown order.
- Engine-close task retention is opt-in; default behavior still retires tasks. A retained task may expose typed session-generation loss until explicitly released.
- Session `maintain` is the sole heartbeat/timer driver; `pump` only drains arrived messages. Link death/heartbeat timeout produces `Disconnected`, and reconnect never replays pending operations.
- Handles do not survive process death. Durable records reconstruct new handles.
- Arbitrary and stale handle values must produce a typed status, never undefined behavior.

### 7.4 Threading and callbacks

The C ABI is polling/command based. It never calls arbitrary host code from an undocumented Rust worker. Thread-safe operations must say so; thread-affine operations must identify the owning thread. Language adapters may implement dispatchers or async iterators but must preserve ordering, backpressure, overflow, and close semantics.

## 8. Events, snapshots, controls, and errors

Events are bounded observations, not the sole state authority. Hosts recover coherent current state from snapshots/revisions and use events for incremental notification.

- Pause/resume/cancel success means accepted, not settled.
- Terminal outcomes are observable and retained according to the documented retention policy.
- Event overflow is explicit; it never silently drops correctness-critical state.
- Progress keeps network, decoded, written, committed, cache, duplicate, and total bytes distinct.
- First-progress/abort-grace deadlines bound admission and control settlement; after first progress, concrete HTTP phase deadlines remain authoritative rather than an invented outer inactivity timer.
- Errors use stable families and typed retry advice. Applications never parse diagnostic strings for control flow.
- A content operation whose authenticated session or transport generation changes in flight reports the append-only `session_generation_lost` resolution stage and the `SESSION_GENERATION_LOST` task failure family. It is not a CDN refusal. Hosts may retire that exact session epoch and perform one bounded replacement attempt while preserving durable checkpoints.
- Candidate failover stays inside the SDK. A candidate-scoped permanent answer advances to the next bounded authorization window, but a TLS trust failure never disables certificate or hostname verification and never falls back to a same-authority cleartext sibling.
- ABI minor 44 appends Workshop resolution stage `SESSION_GENERATION_LOST = 13` and task failure ordinals `CONTENT_DIRECTORY_UNAVAILABLE = 12` and `MANIFEST_TRANSPORT_UNAVAILABLE = 13`. Existing values are unchanged. These machine-readable families let hosts apply separate bounded Session and CDN recovery budgets without parsing diagnostic text.
- Unknown future status/event/error values map to an `Unknown` representation rather than a wrong known value.

### 8.1 Current-account Workshop vote read (ABI minor 45)

The additive Preview operation is `ContentEngine::workshop_user_vote(item_id)` in Rust,
`sc_workshop_user_vote(engine, item_id, out_vote)` in C, and
`SteamContentEngine.workshopUserVote(itemId): Int` through JNI
`workshopUserVote(engine, itemId)` in Kotlin. The SDK ordinals are `NONE = 0`, `UP = 1`, and
`DOWN = 2` (`SC_WORKSHOP_USER_VOTE_*` / `WorkshopUserVote`); these are not Steam wire values.
Existing symbols, layouts, and ordinals are unchanged.

The authenticated account is implicit in the engine's current session. No account identity or token is
accepted from the caller. Zero item IDs are invalid; Kotlin/JNI additionally require positive signed
`Long` IDs, as their peer Workshop operations do. The read blocks at the C/JNI seam while the async core
operation runs on the SDK runtime. Engine admission/close ordering is the same as peer operations.
The C output is written only on success. Missing summaries, service refusals, unauthenticated use, and
transport failures never become a fabricated `NONE`; Kotlin throws instead of returning an error value.
Absent session support and typed unsupported provider operations return `SC_STATUS_UNSUPPORTED`;
closed engines return `SC_STATUS_CLOSED`, and remaining core failures use the existing
`SC_STATUS_INTERNAL` and redacted diagnostic path. Negotiate ABI minor 45 and handle unsupported;
this session-backed read adds no bit to the separate Workshop-provider capability report.

Parity tracking: C declarations and Kotlin/JNI expose this addition. Node adaptation is deferred to
Implementation Plan item `1.1`; dedicated C++ RAII and .NET adapters remain tracked under `1.3`.
Java receives the Kotlin method through the AAR, not an independently verified runtime surface.
These are explicit Preview gaps, not completion or support claims. Native input/handle/no-session/close
conformance, Rust ordinal checks, the symbol/interface ledger, and Kotlin ordinal/signature checks cover
the adapter contract; build, synthetic, live, and device evidence remain separate gates.

### 8.2 Explicit HTTP vote authentication experiment

The default-off Cargo feature `vote-http-probe` is a controlled diagnostic build, not a second runtime source or automatic fallback. Only in that labeled build does the existing explicit known-ID vote operation exchange the current provider's private refresh credential for an operation-local access token and call the fixed first-party HTTPS vote-summary endpoint. The production/default operation remains CM. The feature adds no token getter, account owner, native ABI, list enumeration, or general Web API client. Probe artifacts must use distinct test-only Maven coordinates and must not replace normal artifacts silently.

The operation refuses unexpected refresh-token output instead of adopting rotation, keeps the current account operation/generation fence, and drops access material after the read. TLS uses existing platform trust and explicit bootstrap route; redirects, alternate origins, insecure TLS, credential fallbacks and request replay are forbidden. Probe errors expose only fixed stage names and actual remote result codes; HTTP status is never mislabeled as Steam EResult. Synthetic framing and codec tests do not establish successful service authorization. A real authorization denial stops the experiment rather than triggering another credential strategy.

### 8.3 Explicit Community web-session experiment

The mutually exclusive, default-off `community-web-session-probe` feature tests Valve's public `jwt/finalizelogin` and server-directed transfer flow using the current account owner's retained PollAuthSessionStatus refresh credential. It adds no credential getter, account owner, native ABI, cookie API, automatic fallback, or supported production data source. It accepts only fixed first-party HTTPS origins, exact transfer paths, matching account identity, operation-local server-issued Community cookies, and the fixed English first page of the Wallpaper Engine `myvotes` list. Missing identity, cards, or an exact total is failure rather than an empty list or zero count. All credential-bearing request, response, JSON, cookie, and receive buffers are overwritten on drop.

Only a distinctly versioned diagnostic artifact may enable this feature. Synthetic compilation/parser evidence is not live interoperability evidence. The authorized Android run reached the official login origin but did not complete while the same device's CM owner repeatedly lost and restored its authenticated generation; therefore the experiment remains inconclusive and must not replace the visible Help authorization reader or the production CM paths.

## 9. Secrets and authorization

### 9.1 High-level bindings

Kotlin/Java, Node, C/C++, and high-level Rust/.NET never return raw authorization material. They accept product intent and return business results, capabilities, and typed failures. Entitlement is enforced and cannot be disabled.

### 9.2 Low-level Rust and .NET

The low-level protocol interface may expose raw refresh/session tokens, PICS access tokens, Depot Keys, request codes, CDN tokens, branch-password material, and other protocol secrets when SteamKit-style advanced use requires it.

Requirements:

- default formatting is redacted;
- extraction and injection are explicit;
- generic events and diagnostics never contain raw values;
- no automatic persistence or serialization;
- examples use synthetic placeholders;
- service refusal is returned faithfully;
- no interface manufactures keys/tokens or bypasses DRM, entitlement, regional, or access-control decisions.

## 10. Binding-specific rules

### 10.1 C++

C++ is a zero-policy RAII wrapper over the complete C declarations. It must expose ownership safely, preserve status/error details, and avoid exceptions crossing the ABI. CMake package metadata and shared/static linkage are required for v1.0.

### 10.2 Kotlin/Java

The AAR supports Android ARM64, API 26+.

- Kotlin uses suspending operations and Flow/StateFlow-style streams where appropriate.
- Java uses `CompletableFuture`, listeners/publishers, and `AutoCloseable`.
- JNI copies or pins inputs only for the documented native-call lifetime.
- large byte reads use bounded caller/direct buffers rather than unbounded copies.
- callback dispatcher/thread behavior is documented.
- Keystore, lifecycle, network, trust, storage/export, and Media3 integration are platform adapters, not JNI business logic.

### 10.3 Node/TypeScript

- Use N-API, not a Node-major-specific ABI.
- Support every Node major in Active or Maintenance LTS at release time.
- Publish Linux x86_64 and Windows x86_64 prebuilds.
- Use Promise, AsyncIterator, AbortSignal, explicit close, and bounded Buffer reads.
- Native `u64` identities must not lose precision; use `bigint` or validated decimal strings.
- Import must never compile native code in an ordinary consumer.
- The Webview adapter preserves product HTTP contracts but does not duplicate SDK behavior.

## 11. Capability negotiation

Every optional family has two questions:

1. Does this library/ABI version know how to represent the operation?
2. Is it configured and available in this engine/session/provider?

Callers must inspect both. Missing providers return typed unsupported, not empty success. Capability reports distinguish implemented, configured, blocked, unavailable, and unknown states where the domain requires it. Preview capabilities must never masquerade as Stable.

## 12. Package and version binding

All packages record:

- package version;
- embedded core version;
- C ABI major/minor;
- exact source commit;
- supported platform/runtime rows;
- maturity of each public family.

A wrapper/packaging-only patch may advance one package patch while embedding the prior core patch, but major/minor divergence is forbidden and metadata must state the relationship. A core change rebuilds and revalidates every affected native package.

## 13. Verification and promotion

A binding or capability becomes Stable only after:

1. its normative interface and failure semantics are documented;
2. implementation and generated/native declarations agree;
3. clean consumers install staged/public packages without a Rust toolchain;
4. ownership, threading, invalid input, unknown ordinals, overflow, cancellation, close, redaction, and large values pass conformance;
5. all claimed platform rows run the relevant real-content E2E;
6. every supported binding produces semantically equivalent state, events, errors, and results;
7. it has shipped through at least one Preview release;
8. migration/release notes and support matrix are published.

Canonical verification starts with `./scripts/check.sh`, `./scripts/check-c.sh`, and `./scripts/check-bindings.sh`, plus every platform/package-specific gate in `TECH_STACK.md`.

## 14. Change checklist

Every public-interface change must answer:

- Which layer and maturity changes?
- Is this a minor breaking change, additive C ABI change, or new ABI major?
- Which package/core versions carry it?
- Which structs, ordinals, symbols, generated declarations, wrappers, and docs change?
- What happens to unknown older/newer peers?
- Are secrets, ownership, threading, cancellation, and performance characteristics still explicit?
- Which clean-consumer and live/platform evidence closes it?
- What migration note is required?

Update this document whenever any public family, compatibility rule, binding matrix, or current interface-ledger fact changes.
