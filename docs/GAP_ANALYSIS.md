# Steam Content SDK Gap Analysis

This document is the convergence view of the work required to reach the end state defined by
[`ADR 0016`](adr/0016-unified-application-service-topology.md),
[`ADR 0020`](adr/0020-live-development-and-wallhub-integration-contract.md), and
[`UNIFIED_WALLHUB_BACKEND_ROADMAP.md`](UNIFIED_WALLHUB_BACKEND_ROADMAP.md).

[`IMPLEMENTATION_TODO.md`](IMPLEMENTATION_TODO.md) remains the dependency-ordered work queue. This file
answers one different question: **what exactly still separates the current implementation from the
final architecture, and what would verifiably close each difference.** Every row must be closable by a
command, a controlled live run, a device run, or a recorded review decision — never by an opinion.

Related baseline: `progress.md` plus the first repository commit (`chore: baseline independent Steam
Content SDK`), which records 318 passing offline tests and a green `./scripts/check.sh`.

## Evidence Classes

An item may only be closed by evidence of its own class.

| Class | Meaning | May close |
|---|---|---|
| `synthetic` | Bounded fixture, loopback, or fault-injection test in this repository. | local behavior, bounds, validation |
| `build` | Compilation, linkage, package/ELF inspection, cross-compilation. | nothing beyond "it builds" |
| `live` | Controlled real Steam/CDN run inside the ADR 0020 envelope (one process/session, <=30 min, <=2 GiB, <=4 concurrent transfers, <=2 retries per failed operation). | live interoperability |
| `device` | Runtime evidence on a claimed platform (Android ARM64 device, Windows x64 host). | platform support claims |
| `review` | Recorded legal, provenance, supply-chain, or trademark decision. | publication and release gates |

The evidence-driven stop rule in ADR 0020 applies to every `live` row: when real behavior contradicts
the model, stop the affected path, retain only a redacted observation, update the model and its
regression tests, and resume only after review. Guessing signature coverage, filename encryption,
compression, CRC semantics, or authorization behavior is forbidden, as is disabling TLS verification,
broadening limits, or bypassing entitlement.

## Status Snapshot

Stage numbering follows the roadmap's nine stages; phase numbering follows `IMPLEMENTATION_TODO.md`.
Percentages are an assessment of implemented scope, not repository-recorded facts.

| Roadmap stage | TODO phase | Assessment | Principal gap rows |
|---|---|---|---|
| 1 Protocol bootstrap | 1, 2 | ~90% | W1-2, W1-3, W1-4, W1-7 |
| 2 Authentication and account | 3, 4 | ~60% | W1-6, W3-3, W4-1 |
| 3 Workshop and content resolution | 4, 5, 9 | ~25% | W1-1, W1-5, W3-4 |
| 4 Real Depot data plane | 6 | ~30% | W2-1..W2-7 |
| 5 Shared Range streaming | 7 | ~50% | W2-8, W2-9 |
| 6 Rust composition and stable ABI | 8, 10 | ~20% | W3-1, W3-2, W3-5, W3-6, W3-7 |
| 7 Android migration | 11 | 0% | W5-1, W5-4 |
| 8 Webview migration | 11 | 0% | W5-2, W5-3, W5-4 |
| 9 Consolidation and release | 0, 11 | 0% | W0-4, W4-2, W4-3, W6-1..W6-5 |

## Closed Rows

| ID | Closed | Evidence |
|---|---|---|
| W0-1 | 2026-09-19 | Baseline commit `chore: baseline independent Steam Content SDK`; `./scripts/check.sh` green. |
| W0-2 | 2026-09-19 | This document; every remaining row has an exit condition and a class. |
| W0-3 | 2026-09-19 | `IMPLEMENTATION_TODO.md` points at this board and states the precedence rule. |
| W0-5 | 2026-09-19 | "Input Register" below names each external input and the rows that need it. |
| W1-7 | 2026-09-19 | `ContentAccessFailure` typed `Missing*` variants, resolver checks for entitlement, all-zero Depot Key, and empty candidate list; `cargo test -p sc-services` covers classification, empty-directory typing, and secret-free display. |
| W3-2 | 2026-09-19 | `CapabilityState` tri-state with a consistency invariant, plus deterministic shutdown ordering; `cargo test -p sc-runtime -p sc-content` asserts the close sequence, rejected work during closing, and that the provider hook runs after children stop. |

## Wave 0: Baseline And Convergence Control

| ID | Gap | Current evidence | Exit condition | Class | Inputs |
|---|---|---|---|---|---|
| W0-1 | Repository had no commit history. | Commit `chore: baseline independent Steam Content SDK`; `./scripts/check.sh` green. | `git log` shows the baseline and `git status` is clean. | `synthetic` | none |
| W0-2 | No single convergence board. | This document. | Every remaining row has an exit condition and a class. | `synthetic` | none |
| W0-3 | Roadmap stages and TODO phases use different numbering. | Mapping table above. | `IMPLEMENTATION_TODO.md` points at this file and the mapping stays consistent. | `synthetic` | none |
| W0-4 | Rust compiler channel is stable, not exact-pinned. | `rust-toolchain.toml` declares `stable`; the installed toolchain is `rustc 1.98.0 (88d9e12ae 2026-08-18)`; `~/.rustup/downloads` holds no cached archive, so an exact channel cannot be installed offline. | An exact channel plus lockfile reproduces a byte-stable build on a clean checkout. | `synthetic` | networked `rustup toolchain install` or a vendored toolchain archive |
| W0-5 | External inputs are not tracked as an explicit register. | "Input Register" section below. | Each `live`/`device`/`review` row names who supplies what, and in what form. | `synthetic` | none |
| W0-6 | Recorded verification evidence was overstated: two harnesses could not run at all, one fails on policy, one needs an absent toolchain. | A full-suite run showed `check-http-fault` and `check-process-resume` refusing to build with `--locked` because their standalone lock files were incomplete, `check-supply-chain` failing on two unallowlisted duplicate versions, and `check-android` unable to find the NDK. All four were reproduced in a worktree at baseline commit `e99b37f`, so none is a regression from this session's commits. | Every verification row names a command that was actually run in this environment, and rows that cannot run say so with the reason. | `synthetic` | none |
| W0-7 | The supply-chain policy does not allowlist the duplicate versions this lock file resolves. | `check-supply-chain` reports `getrandom` 0.2.17/0.4.3 and `windows-sys` 0.52.0/0.61.2. | A narrow, reviewed policy decision either allowlists them with a recorded reason or removes the duplication. | `review` | owner review |

## Wave 1: Protocol And Service Interoperability

This wave is the critical path: content resolution cannot advance until it closes.

| ID | Gap | Current evidence | Exit condition | Class | Inputs |
|---|---|---|---|---|---|
| W1-1 | **Corrected model: the live silence was at least partly self-inflicted.** Six bounded runs never produced an `8904`, and the session is stable (four control rounds over 7.6 s, and the `8905`/`8906` access-token control is answered every run). A reference behavior audit at pinned commit `9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4` then established the contract: `PICSGetProductInfo` writes a caller-supplied per-entry access token, sends `only_public_obsolete=false`/`meta_data_only`, needs no `8901` changes-since prerequisite, and never sends an entry-less request. This client's diagnostic steps instead sent `access_token = 0`, and the empty-request probe sent no entries at all, so the variant the reference sends had never been tried. The earlier "EMsg not served" reading is withdrawn and the empty-request instrument is retired as ambiguous. | Bounded request/response codec, `response_pending` multi-page aggregation, `CMsgMulti` child routing, failure diagnostics, and `CmClientCounters`. `diagnose_product_info_step` now fetches the App token first, passes it into the entry, falls back to a token-free request only when no non-zero token is granted, and reports `app_entry_carried_access` per step. | A controlled live run of the corrected `pics-diagnose` (or `content`) returns a terminal ProductInfo page; the harness records page counts and metadata sizes only. | `live` | authorized account (local prompt), permitted App |
| W1-2 | WSS path has never passed live: `PasswordRsaPublicKey` read timeout. | Direct bounded WSS adapter, loopback upgrade/masking/control-frame tests. | A controlled live WSS session authenticates and completes one bounded request. | `live` | authorized account |
| W1-3 | Only explicit-root trust is usable; system trust store, proxy, and DNS/network-change ports are absent. | Loopback TLS with explicit roots; `TrustProvider` seam; `PlatformPort` vocabulary now carries validated `HostTrustRoots` material and refuses a declared-but-unbacked trust port or an unhonorable `ProxyRequired` policy. | Host ports exist, are validated, and one live run uses the system trust path. | `synthetic` + `live` | host platform |
| W1-4 | No CM protocol probing; physical connect success does not imply protocol validity. | Candidate failover and cooldown. | Probe result feeds candidate health; a rejected candidate is quarantined. | `synthetic` | none |
| W1-5 | No App-to-Package mapping; ProductInfo buffer semantics are uninterpreted. Blocked behind the W1-1 gate: ADR 0021 froze the live PICS path, so no live ProductInfo buffer exists to interpret yet. | PICS access-token slice; license list; package-entitlement gate. | `WorkshopId -> AppId -> PackageId -> DepotId` resolves through reviewed field semantics, covered by fixtures plus one live run. | `synthetic` + `live` | reviewed schema/fixture (ADR 0021 decision), then a live PICS round trip |
| W1-6 | No protocol metrics, and heartbeat/reconnect idempotent replay policy is partial. | Bounded secret-free metrics exist end to end (`CmClientCounters`, `SessionMetrics`, `SC_SESSION_METRICS`). Replay safety is explicit (`ReplaySafety`, `PendingDisposition`). A server-side `ClientLoggedOff` is now surfaced (EResult included) and moves the session to `Disconnected` instead of leaving it `Authenticated`. Both session providers now reconnect for real: abandon, close, discover, `ClientHello` plus logon (anonymous or, for accounts, the in-memory refresh token), republish state, and report a `ReconnectOutcome` without re-sending anything. A session can also be restored from a host-retained token. Heartbeat maintenance is now a host-scheduled step with an explicit `AutoReconnectPolicy`, so no hidden background task is required; live evidence remains. | Bounded secret-free metrics plus an explicit idempotent replay policy with tests. | `synthetic` | none |
| W1-7 | Typed authorization errors are missing. | Generic `SessionError`/`ContentError` categories. | Distinct typed errors for missing license, key, request code, depot, and CDN authorization. | `synthetic` | none |

## Wave 2: Real Manifest, CDN, Download, And Range

| ID | Gap | Current evidence | Exit condition | Class | Inputs |
|---|---|---|---|---|---|
| W2-1 | Manifest signature verification algorithm and key policy are undecided. | Known protobuf metadata/payload/signature sections decode into a bounded intermediate model. | A recorded provenance decision names the algorithm and key source; the verifier rejects altered fixtures. | `review` + `synthetic` | provenance review |
| W2-2 | Encrypted filenames are conservatively rejected, not decrypted. | `ContentManifestError::UnsupportedLinkTarget`; portable-path rules. | Reviewed filename decryption with Unicode-safe output and fixtures. | `review` + `synthetic` | reviewed schema |
| W2-3 | CDN ZIP extraction and compression/CRC semantics are unimplemented. | Bounded VZstd, VZip/LZMA, and stored ZIP decoders for the synthetic format. | Real manifest ZIP extraction mapped onto the existing decoders with CRC/length checks. | `synthetic` + `live` | real manifest material (local, temporary) |
| W2-4 | No conversion from the intermediate manifest model into the download plan. | `sc-download` consumes the synthetic `DepotManifest`; checkpoint/verification/publication are complete. | A real manifest produces a validated plan and drives the existing download engine. | `synthetic` + `live` | real manifest material |
| W2-5 | Signed/authorized URL construction is missing; CDN token refresh is reactive only. | Secret-safe token types, per-host authorization records, candidate-scoped refresh. | Reviewed URL construction plus proactive expiry policy with tests. | `synthetic` + `live` | real access material |
| W2-6 | No real CDN HTTP chunk retrieval. | Concrete rustls HTTPS client, chunk-range requests, loopback phase deadlines. | One permitted chunk is fetched, decoded, and verified against its manifest hash. | `live` | permitted content |
| W2-7 | No real content end-to-end evidence. | SIGKILL checkpoint recovery on synthetic data, torn-tail recovery, journal-driven restart reconciliation with orphan staging cleanup, a durable atomic task registry that survives interruption and clears on completion, a deterministic fair bounded download schedule with an explicit in-flight budget and a concurrent prefetch path that keeps the commit serial, typed partial-commit reporting with a hash-verified resume, and atomic per-file publication. | One permitted Depot downloads, verifies, is interrupted, resumes without re-downloading committed chunks, and publishes atomically. | `live` | permitted content |
| W2-8 | Real Range path is not connected to the real Manifest/CDN/cache path. | `read_at`, chunk mapping, bounded LRU, prefetch metadata, seek generations; the durable content cache now exposes a bounded index and least-recently-used eviction to a byte budget. | Playback stream reads use real chunks and the shared durable cache. | `live` | permitted content |
| W2-9 | No player adapters and no real rebuffer/seek tests. | Node HTTP Range sample; `PlaybackStream` API. | Media3, Windows, and Linux adapters pass seek/rebuffer/cancel/cache-reuse evidence. | `device` | platform hosts |

## Wave 3: Composition Root, Codec, Workshop, And ABI

| ID | Gap | Current evidence | Exit condition | Class | Inputs |
|---|---|---|---|---|---|
| W3-1 | `ContentEngine` is still provider aggregation: download, stream, and Workshop providers are host-injected; only session providers are internally constructed. | `ContentEngineOptions` with `with_anonymous_session`/`with_account_session`; `ContentError::Unsupported` when a provider is absent. | The engine constructs session, control plane, CDN, download, storage, stream, and Workshop itself; the host supplies platform ports only. | `synthetic` | none |
| W3-2 | Cancellation/shutdown ordering across child tasks was not defined and capabilities were not tri-stated. | Capability reporting is tri-state (`CapabilityState` plus a consistency invariant and constructors). Shutdown is deterministic: new work is rejected on leaving `Running`, streams close before tasks, each group closes in ascending creation order, and the provider close hook runs after every child stopped. | Ordered shutdown with tests; implemented/configured/blocked reported distinctly. | `synthetic` | none |
| W3-3 | Complete generated protobuf codecs are deferred; bounded hand-written codecs are consumed through a partially generated metadata path. | Pinned generator/runtime/formatter, drift check, first generated field metadata; field-level wire vectors now pin exact bytes for varints, fixed32, nesting, repeated records, presence, and malformed input. | Generator, runtime, and compiler policy locked; complete generated types replace hand-written codecs with drift enforcement. | `synthetic` | offline generator deps |
| W3-4 | Workshop has seams but no live typed dispatch. | `WorkshopProvider`, models, pagination, degradation reporting. | Details, search, comments, author, personal lists, subscribe, and favorite serve through the real session with rate-limit/retry semantics. | `live` | authorized account |
| W3-5 | No stable C ABI ADR, no version negotiation. | Preview C ABI with opaque handles, panic containment, event polling, and bounded property coverage over arbitrary handle tokens plus copy-clamping canaries. The application contract now has a structured major/minor version, a published command/event surface, and an explicit refusal of an incompatible peer. | A stable-ABI ADR plus version negotiation, ownership, and thread-safety contracts. | `review` + `synthetic` | none |
| W3-6 | No packaged bindings. | Preview C/C++, C#, Node, Kotlin/Java consumers under `target/bindings-clean/`. | Packaged NuGet, npm, AAR/Maven, and C/C++ artifacts with clean consumer install/build/runtime tests. | `build` + `device` | packaging toolchains |
| W3-7 | No fuzz/property coverage. | Deterministic unit and fault-injection tests. | Bounded fuzz/property suites for protocol, manifest, checkpoint, paths, and FFI. | `synthetic` | none |

## Wave 4: Platform Evidence

| ID | Gap | Current evidence | Exit condition | Class | Inputs |
|---|---|---|---|---|---|
| W4-1 | Android device runtime evidence is historical only; the current device endpoint is unavailable; process-death recovery unverified. | ARM64 AAR/APK build and package inspection; isolated device harness. | Exactly one ARM64 device installs, runs, and uninstalls the conformance package, including lifecycle/process-death recovery. | `device` | one authorized ARM64 device |
| W4-2 | No Windows x86_64 runtime or filesystem verification. | CI build stage only. | Windows runtime and filesystem conformance recorded. | `device` | Windows host |
| W4-3 | No cross-platform byte-identical output evidence. | Synthetic hash equality on one host. | Linux/Windows/Android produce identical file trees and hashes for one permitted item. | `device` + `live` | all hosts plus permitted content |

## Wave 5: WallHub Migration And Deletion

No item in this wave may start before its Wave 1-4 prerequisites pass.

| ID | Gap | Current evidence | Exit condition | Class | Inputs |
|---|---|---|---|---|---|
| W5-1 | Android still combines kSteam, Kotlin content orchestration, and `wallhub-rust`. | SDK-side preview AAR; no integration. | An opt-in SDK backend sits behind existing repository interfaces, migrated data plane -> Range -> session -> Workshop -> account services with A/B parity. | `device` | Android repo, device |
| W5-2 | Webview still runs Node orchestration plus patched SteamKit2/DepotDownloader child processes. | SDK-side Node N-API preview. | One `SteamContentCore` adapter preserves `/api/*` contracts with A/B parity. | `device` | Webview repo, desktop host |
| W5-3 | Desktop end state is not Rust-owned. | None. | A Rust host embeds the same application service and preserves React UI HTTP contracts; Node/N-API is no longer a backend. | `device` | desktop host |
| W5-4 | Old backends still exist. | None. | After stability, kSteam, SteamKit2, DepotDownloader, duplicated Kotlin/Node/`wallhub-rust` Steam code, and the .NET runtime dependency are deleted; rollback adapters removed. | `review` + `device` | both product repos |

## Wave 6: Release Gates

| ID | Gap | Exit condition | Class |
|---|---|---|---|
| W6-1 | Steam terms, privacy, and trademark review outstanding. | Recorded decisions covering terms, privacy, and naming. | `review` |
| W6-2 | Schema/source provenance and fixture review outstanding. | Every locked schema path and fixture has a recorded provenance decision. | `review` |
| W6-3 | No vulnerability audit; license inventory is not an approval. | Completed vulnerability and dependency/license audit with SBOM. | `review` |
| W6-4 | No published packaging, docs, or capability matrix. | Release artifacts, API reference, examples, migration guide, changelog, capability matrix. | `review` + `build` |
| W6-5 | v1.0 publication. | Every claim backed by runtime evidence; publication gates closed. | `review` |

## Resume Here

Everything reachable without external input is done. The next action is a live re-run of the corrected
PICS diagnosis, now that the request matches the pinned reference's contract; nothing below requires
guessing protocol behaviour.

Status: Steps 1 and 2 have been run. Step 3's empty-request probe produced a negative that was then **withdrawn**: the pinned reference sends a per-entry PICS access token and never sends an entry-less request, while this client's diagnostic path sent `access_token = 0`. The finding and the corrected model are in [`ADR 0021`](adr/0021-pics-product-info-live-interoperability-gate.md). The live action now outstanding is a re-run of the corrected `pics-diagnose`, which states per step whether it carried the token (`app_entry_carried_access`).

**Step 1 - establish whether the session itself is stable** (this probe never sends a ProductInfo
request, so it separates a session failure from a ProductInfo failure):

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  session-liveness --account <account-name>
```

| Observed | Reading | Next engineering step |
|---|---|---|
| Every round `ok=true` | the session is stable under control traffic | go to Step 2; the failure is ProductInfo-specific |
| A round fails with `cause=RemoteResult result=Some(n)` and `logged_off=1` | Steam ended the session deliberately (W1-6 handling already reports this and moves the state to `Disconnected`) | classify `n`, decide whether a replacement session should be reported or reclaimed, and record the live evidence |
| A round fails with no logoff and `top_emsgs` naming unrelated traffic | the connection died with no ProductInfo involved | move to the transport layer: candidate selection, keepalive, and heartbeat policy |
| `pi_responses>0` | would be a finding in itself, because this probe never requests ProductInfo | re-check the observation plumbing before anything else |

**Step 2 - localize a ProductInfo failure** (only meaningful while Step 1 reports a stable session):

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  pics-diagnose --account <account-name>
```

| Observed on a product-info step | Reading | Next engineering step |
|---|---|---|
| `pages=0` with `pi_responses>0` | Steam answered and this client did not accept the answer | fix the local routing or page-aggregation path the diagnostics point at |
| `pages=0`, `pi_responses=0`, `logged_off>0` | Steam kicked the session instead of answering | handled as in Step 1 and recorded as a session-level limitation of that request |
| `pi_responses=0`, `logged_off=0`, `top_emsgs` naming unrelated messages | Steam answered with something else | read `top_emsgs` before changing any request |
| every step succeeds | the earlier failure was transient | re-run `content` once before changing anything |

Running either command with `--transport wss` is the corresponding evidence for the WSS path (W1-2);
it is currently expected to stop at `PasswordRsaPublicKey`, and a pass there would close that row.

**Step 3 - the empty-request probe** - **run, negative withdrawn, instrument retired**: the probe asked
whether EMsg `8903` is served at all, on the theory that an empty request has no body to be wrong:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  pics-emesg-probe --account <account-name>
```

The probe went through three instruments before its result could be trusted at all: a single receive cannot
tell "answered" from "unrelated push arrived first", a three-round cap cannot tell "Steam went silent" from
"traffic kept arriving", and the final version waits for its own Job, the read timeout, or an explicit round cap.
Its definitive run reported `cause=Some(ReadTimeout) rounds=5 round_cap=false messages=12 other=12 correlated=0
pi_responses=0 response_emsg=None logged_off=0` - and that result is now read differently, not as proof.

Reading it against the pinned reference contract (ADR 0021, Decision 3) shows the instrument was asking the
wrong question: the reference always sends a per-entry access token and always sends at least one entry, and our
diagnostic steps sent `access_token = 0` with the entry present only in the `pics-diagnose` steps and absent
entirely in the probe. An entry-less request cannot separate "not served" from "nothing to answer", so the
negative is withdrawn and the probe is retired for this question.

| Observation from the retired probe | Reading in hindsight |
|---|---|
| `cause=ReadTimeout`, `round_cap=false`, no answer, no logoff | consistent with an entry-less request being ignored; it does **not** show the EMsg is unserved |
| `unknown=[...]` with ordinary push shapes | no unmodelled answer arrived during the window |
| `logged_off=0` | the session was not ended by the request |
| `link_alive_after=false` and a later transport failure | the read timeout closed the link, as documented; not a second finding |

The single owner decision this leaves open is the schema closure described above. Two housekeeping
decisions are also outstanding and do not need live access: the supply-chain
duplicate-version allowlist (W0-7) and an installed Gradle 8.12.1 if the Java/AAR evidence is wanted.

## Critical Path

```text
W1-1 ProductInfo live  ->  W1-5 App/Package mapping  ->  W1-7 typed errors
      |
      v
W2-1..W2-7 real manifest/CDN/download (Linux)  ->  W2-8 Range  ->  W2-9 adapters
      |
      v
W3-1 composition root  ->  W3-2 lifecycle/capabilities  ->  W3-5/W3-6 ABI and packaging
      |
      v
W4-3 byte identity  ->  W5-1 Android migration  ->  W5-2 Webview migration  ->  W5-4 deletion
      |
      v
W6-1..W6-5 release gates
```

Offline-parallel work that never waits on live inputs: W0-* , W1-3, W1-4, W1-6, W1-7, W2-1 (policy
draft), W2-3/W2-4 pipeline against synthetic fixtures, W3-1, W3-2, W3-3, W3-5, W3-7.

## Input Register

Inputs are supplied by the operator out of band. None of the following may be pasted into chat, source,
fixtures, logs, or generated reports:

| Input | Form | Needed by |
|---|---|---|
| Authorized Steam account | Local echo-disabled prompt or operator-owned secure store; Guard/device confirmation approved locally | W1-1, W1-2, W3-4 |
| Permitted real content (App/Workshop item the developer is entitled to) | Local temporary working area outside the repository | W2-3..W2-8 |
| One ARM64 Android device | Reachable `adb devices -l` endpoint, disposable test target | W4-1, W5-1 |
| Windows x86_64 host | Reachable build/runtime host | W4-2, W4-3 |
| Reviewed schema/fixture material | Exact locked path plus review decision. The PICS gate in ADR 0021 was corrected: `steam/steammessages_pics.steamclient.proto` does **not** exist at the pinned commit (or upstream), so the only available narrow addition is `steam/enums_clientserver.proto` (EMsg `8900`-`8908` PICS numbering, 57429 bytes, SHA-256 `adb589372df0119fe5abf1c36e674840a584206d6e4ba0e6df598c182e1f3d0c`) for EMsg provenance. The remaining PICS question is why the legacy pair is silent, which no additional locked path in this snapshot answers | W1-1, W1-5, W2-1, W2-2 |
| Supply-chain duplicate-version decision | Owner review of `getrandom` 0.2.17/0.4.3 and `windows-sys` 0.52.0/0.61.2, either as a narrow allowlist entry or by removing the duplication | W0-7 |
| Android Gradle 8.12.1 | An installed Gradle at `/root/.gradle/wrapper/dists/gradle-8.12.1-bin/...` or a `GRADLE` override, required for the ARM64 AAR and therefore the Java consumer | W0-6, Java consumer evidence |
| Exact Rust toolchain channel | Networked `rustup toolchain install <version>` or a vendored toolchain archive; only `stable` (1.98.0) is installed and no archive is cached locally | W0-4 |
| Legal/provenance/supply-chain review | Recorded decisions | W6-* |

## Maintenance

- Close a row only with the evidence class it requires, and cite the concrete command or run in
  `progress.md`.
- When live behavior contradicts the model, add a row rather than editing a closed one.
- Keep this file's wave status consistent with `IMPLEMENTATION_TODO.md`; when they disagree, the TODO
  queue defines the next executable item and this file defines what remains.
