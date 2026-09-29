# Comparison verdict: our Steam protocol core against SteamKit2 and DepotDownloader

Two sections carry the detail: [`protocol-core-comparison-steamkit2.md`](protocol-core-comparison-steamkit2.md) and
[`protocol-core-comparison-depotdownloader.md`](protocol-core-comparison-depotdownloader.md). This file is the
summary, the verification status of what they claim, and the decision I would take from it.

## Method and licence boundary

SteamKit2 is **LGPL-2.1** (`/tmp/SteamKit/LICENSE:1`) and DepotDownloader is **GPL-2.0**
(`/tmp/DepotDownloader/LICENSE:1`), against this workspace's Apache-2.0 intent, and the workspace rule is already
explicit: SteamKit may be used for behaviour, generator workflow and black-box comparison, and implementation code
must stay independent. So both sections compare **behaviour, structure, algorithms, defaults, invariants and test
strategy only**. No code was copied, translated, or proposed for porting; every recommendation is prose for our own
implementation. Nothing from either clone was added to this repository - only these two documents, written from
reading them.

Clones used: `github.com/SteamRE/SteamKit` and `github.com/SteamRE/DepotDownloader`, shallow, under `/tmp`.

## What I verified myself, because the summary depends on it

| Claim | Verdict | Evidence |
|---|---|---|
| `JOB_HEARTBEAT` is declared and never handled, and a message addressed to a pending job is taken as that request's completion | **confirmed, real defect** | ours: `crates/sc-protocol/src/lib.rs:387` declares `123`, `crates/sc-protocol/src/router.rs:208-223` special-cases only `CLIENT_HEARTBEAT`, `:251-274` completes any matching target job; theirs treats both job-life-cycle messages before correlation and *refreshes* rather than completes (`/tmp/SteamKit/SteamKit2/SteamKit2/Steam/SteamClient/SteamClient.cs:316-321`, `:382-388`) |
| The manifest cache exists but no production path calls it | **confirmed** | `store_manifest`/`load_manifest` have no non-test caller (`crates/sc-storage/src/lib.rs:396`, `:408`); the live resolution fetches instead (`crates/sc-content/src/account_session.rs:1750`, `:1844`) |
| We have no cross-manifest delta reuse | **confirmed** | no delta/patch path anywhere in `sc-depot`/`sc-download`/`sc-content`; theirs reuses by chunk id with an Adler-32 check (`/tmp/DepotDownloader/DepotDownloader/ContentDownloader.cs:1090-1111`) |
| We hand-roll RSA OAEP-SHA1 while depending on the `rsa` crate | **confirmed** | `crates/sc-protocol/src/steam3.rs:764-786` plus a local MGF1; `rsa` 0.10 is a workspace dependency (`Cargo.toml:36`) |
| Our per-candidate failure memory does not survive the process | **confirmed** | `failures` lives in `DepotAccess` (`crates/sc-cdn/src/lib.rs:1159`) and is reset when a client is rebuilt (`:1079`); the CM side keeps only a cached *list* on the app side (`WallHub for Android .../SteamCmListCache.kt`) |

**One correction to the sections and to what I said earlier.** I described DepotDownloader as persisting
per-server penalties. It persists the *table* in the account settings store
(`/tmp/DepotDownloader/DepotDownloader/AccountSettingsStore.cs:20`), but nothing ever writes it - their pool has a
`TODO` where the write belongs (`DepotDownloader/CDNClientPool.cs:88`). So "persist what we learn about bad CDN
hosts" is our own extension, not something to borrow from them; it stays on the list on its own merits, because
this device fails per host (302 on `cdn-0`, TLS on `cdn-2`) and we currently relearn that from scratch every run.

## The shortlist I would actually act on

### A. Worth doing before the next device build

1. **Handle the job life cycle in the router** (S, low risk). A `JobHeartbeat` aimed at a live request currently
   completes it with the heartbeat body and deletes the correlation, so the real answer arrives as `UnknownJob`;
   a destination-job failure is not recognised at all. Fix is a router branch that refreshes or fails the pending
   request instead of completing it, plus tests. This is the only finding that can silently corrupt a result.
2. **Stop collapsing `Source` and `SourcePermanent` into `CdnUnavailable`** (S, low risk, no ABI addition). The
   split is computed and then discarded at the FFI edge (`crates/sc-download/src/lib.rs:1980-1990`), so a 403 or
   404 is advertised as retry-after-1s and the app shows `(network)` for a permanent refusal. It is also the reason
   the two device wordings looked interchangeable. Mapped through the existing `ErrorCode` families and the
   existing `SdkError::retry` field, this makes the next failure reading decisive.
3. **Let the `rsa` crate own OAEP** (S). Replacing a hand-written padding encoder with the library's `Oaep::new::<Sha1>()`
   removes the highest-risk hand-written crypto in the workspace; the existing OAEP decode test is the oracle.

### B. High-value test work (no behaviour change)

4. **A hash-locked inbound packet corpus** replayed through decode and route (M), including the job-life-cycle
   families - which is what would have caught finding 1. Ours cannot be their captures (licence and provenance), so
   the corpus is generated from our own encoders and hash-locked.
5. **A golden encoded-chunk corpus per envelope** with independently produced hashes (S/M). Our chunk fixtures come
   from our own encoder, so a shared misreading of the format round-trips cleanly and passes.

### C. Optimisations, in the order they pay off

6. **Wire the manifest cache into resolution** (M, medium risk) and prefetch it when an item's detail is opened.
   This is the single largest term in "tap to real download": the resolve is 2 s warm and 16.9 s cold, and every
   retry re-fetches it. The section specifies the pre-trust checks (raw encrypted container, re-run identity and
   envelope validation with live limits, evict on decode failure) - a cached manifest is a *candidate*, never truth.
7. **Cross-manifest delta reuse by chunk id + Adler-32** (L, medium risk). A one-chunk update currently re-stages
   the whole file; theirs reuses what is already on disk. It has to re-verify destination bytes, which is the same
   discipline our publish path already applies.
8. **Persist a bad-host penalty across runs** (M). Ordering only, no protocol change: the hosts that failed last
   time start last next time.

### D. Smaller items, each self-contained

9. Overwrite channel key material on close/drop, matching what tokens and payloads already do (S).
10. Honour a server-requested retry delay and add jittered backoff for `RateLimited`/5xx instead of immediate
    re-attempts (S/M).
11. Bound the protocol-class candidate exclusion in time, or expose a reset (S).
12. A per-request progress deadline so a server reporting progress is not failed by one flat wall-clock bound (S/M).
13. Consider the directory's reported load in candidate ordering: ours discards `WeightedLoad`
    (`crates/sc-cdn/src/lib.rs:541-574`) - the section's one "they are ahead" on ordering (M).
14. An aggregate in-flight byte budget so host concurrency cannot multiply the per-chunk body limit (M).
15. The QR auth flow, which the SDK schema already covers: `AuthenticationChallenge::Qr` exists but nothing
    produces it and `new_challenge_url` is parsed and unused (M; verify the generator lock first).

## Deliberate differences to keep

Both sections list these; condensed, the ones that matter: their caller-driven reconnect with no host schedule
(ours is host-owned by ADR 0025), hardcoded fallback CM hostnames, wall-clock cache freshness, an unbounded
envelope allocation, key material dropped unzeroed, the generated .NET codec as the wire authority, no address
policy at all, DEBUG-only behavioural tests, host-computed machine identity, an unverified destination file trusted
on a manifest hash match, uncapped delay-free retry loops, and a single CDN client pinned to one host.

## What neither section could settle

Whether a real CM sends a job heartbeat for the service calls we make (the defect is defensive until a reading
shows one); whether chunk captures with provenance can be approved at all, which decides finding 4/5's shape;
whether the device's 302 is a legitimate edge redirect or a gateway interception, which decides whether redirect
following is ever worth its credential-leak risk; and whether real Steam manifests are permitted as fixtures.
