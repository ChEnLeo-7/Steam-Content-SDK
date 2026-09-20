# ADR 0020: Live Development And WallHub Integration Contract

Status: accepted for local implementation

Date: 2026-09-17

## Context

The SDK is moving from bounded synthetic and loopback evidence toward a controlled real-Steam
vertical slice and eventual WallHub convergence. The project has two separate WallHub products,
multiple existing Steam backends, and external inputs that cannot be fabricated by tests. This ADR
records the confirmed development boundary so later work does not silently widen the scope, weaken
security rules, or claim completion from compilation alone.

This is a local-development contract. It does not authorize publication, redistribution of Steam
schemas or content, or a claim of Valve authorization or official support.

## Decision

### Product target and completion boundary

The target is one Rust Steam/content core consumed by both WallHub products through thin platform
adapters. The target is not a complete Steam desktop client or an unrestricted replacement for every
SteamKit2 service.

The first meaningful core-complete milestone is a permitted real vertical slice:

```text
authorized account or permitted anonymous path
-> CM connection and session
-> App/Workshop content discovery
-> Package/Depot discovery through authenticated PICS when required
-> Manifest acquisition and validation
-> bounded CDN access and Chunk verification
-> download, durable recovery, cache, and Range reads
-> stable Rust commands/events/errors
```

The first target is AppID `431960` and Workshop item `3757825891`. The implementation must first
classify the Workshop item from its public details. If it is not Depot-backed, it remains a metadata
test and the Rust core may select the smallest permitted Depot in the same App authorization scope.
PackageID and DepotID are discovered by the implementation from authenticated Steam data; the
operator is not required to find them manually.

The initial real-content acceptance order is Linux x64, then Android ARM64. Windows x64 is a later
runtime-evidence input, not a blocker for the first Linux/Android core slice, but Windows evidence is
required before a final Windows support claim.

### Required WallHub capabilities

The Rust core owns Steam and content behavior needed by WallHub:

- login, logout, session state, Guard/QR/device-confirmation challenges, and reconnect;
- Workshop search, details, comments, subscriptions, favorites, and personal lists;
- App/Package/Depot/Manifest discovery and authorization;
- Depot Key, Manifest Request Code, Content Directory, and CDN authorization;
- real Manifest, CDN, Chunk, download, verification, cache, checkpoint, recovery, and Range logic;
- stable commands, events, task/stream handles, errors, capability states, and redaction rules.

Android-specific MPKG/ETC2 conversion, SAF, Room, WorkManager, Media3, notifications, lifecycle,
and UI rendering remain platform/product adapters. Webview keeps React, Node HTTP routing, desktop
lifecycle, browser response adaptation, and existing `/api/*` contracts. Neither platform may own a
second Steam protocol, authorization, Manifest, CDN, download-recovery, or Range-cache backend after
migration.

### Migration and compatibility

Work proceeds in this order:

1. SDK Rust core and real Linux evidence.
2. Android thin AAR/JNI adapter and Android real-content/A-B evidence.
3. Webview thin Node/N-API adapter preserving existing `/api/*` contracts.
4. Deletion of old backends only after both products pass parity evidence.

Existing Android repository interfaces and Webview HTTP contracts remain compatibility seams. Old
kSteam, SteamKit2, DepotDownloader, Kotlin, Node, and application-local Rust implementations remain
explicit rollback references until comparison covers file trees/hashes, login state, events/errors,
cancellation, recovery, Range behavior, memory, latency, and platform behavior. Per-request silent
fallback between old and new backends is forbidden.

The first integration uses independent versioned SDK cache/checkpoint roots. Existing user data is
preserved and may be read through an explicit compatibility path; new writes do not silently reuse
the old format until migration evidence exists. Real tests always use isolated test roots and must not
touch WallHub production content directories.

### Live testing and external inputs

The operator has authorized low-frequency, bounded access to Steam CM, Steam Community/Web API, PICS,
and CDN for permitted content. The default real-test envelope is:

- one test process and one account/session at a time;
- at most 30 minutes per run;
- at most 2 GiB downloaded per run;
- at most four concurrent transfers;
- at most two retries per failed operation;
- bounded candidate count, request count, body size, and total deadlines;
- automatic pause and operator confirmation on limits, authorization gaps, or unknown protocol
  semantics.

The first probe must be credential-free anonymous CM where possible. Account tests use only the
explicitly authorized test account and permitted content. The account is expected to accept
password-only login, but the implementation must retain the typed challenge model for mobile
confirmation, email/mobile codes, and QR flows.

Credentials are never accepted from chat, source code, command-line arguments, environment snapshots,
logs, fixtures, Git, or generated reports. A live CLI may prompt locally with terminal echo disabled;
the operator enters the password into that local prompt. Guard codes and device confirmations are also
entered or approved locally. The project must never ask the operator to paste a password or token into
this conversation.

Raw account responses, protocol captures, passwords, Refresh Tokens, Guard codes, CDN tokens, signed
URLs, raw Manifest/Chunk material, proprietary content, and device serial/address details remain local
and temporary. Only redacted status, EResult, timing, failure category, file tree, sizes, hashes,
state/event sequences, and other reviewed summaries may be retained as development evidence.

### Android build and device rules

Android SDK source changes are allowed only as thin adapter, DI, JNI/AAR, repository-contract, and
test changes; UI visuals and product semantics remain unchanged. Android Gradle builds must not run in
the SDK LXC. The authorized build path is the existing LAN Windows worker and its artifact return
flow. Android changes are committed locally for reproducibility but are not automatically pushed by
the SDK development agent. Device selection is dynamic through `adb devices -l`; no wireless serial
or port is hard-coded in source or documentation.

The Android test device is treated as a disposable test target for this local effort. Installation may
use `adb install -r`; if a signature conflict requires removal, uninstalling is allowed only within
the explicitly authorized test-device workflow. Test caches/checkpoints/downloads remain isolated
from existing WallHub data and are cleaned after evidence is collected.

### Evidence-driven stop rule

When real behavior differs from the current model, the implementation stops the affected path,
retains only a redacted observation, updates the protocol model and regression tests, and resumes only
after review. It must not guess signature coverage, filename encryption, compression, CRC semantics,
or authorization behavior; it must not disable TLS verification, broaden limits, bypass entitlement,
or silently switch to an unrelated backend.

The first anonymous probe run fetched the public CM directory but all four bounded TCP candidates
rejected the protocol exchange. This is retained as an open live interoperability/environment gate;
the run did not use account credentials or request content.

Follow-up: the PICS ProductInfo live runs ended in a redacted negative that froze that path pending a
reviewed schema-closure decision. ADR 0021 records the observation, the hypotheses it excludes, and
the gate it creates.

## Consequences

- AppID is sufficient to begin content discovery; PackageID and DepotID remain implementation outputs.
- Anonymous CM can progress without account credentials, while account and real-content stages have
  explicit local-input gates.
- Linux and Android can close the first real core slice before Windows is available.
- A passing synthetic or loopback test remains useful evidence but cannot close a live Steam gate.
- The implementation queue must keep protocol core, content data plane, product adapters, and release
  review as separate completion states.

## Non-goals

- No credential or token is stored in this repository.
- No raw real Steam capture or proprietary content is committed.
- No public package, official-support statement, or release/legal approval is implied.
- No WallHub old backend is deleted before explicit parity evidence.
