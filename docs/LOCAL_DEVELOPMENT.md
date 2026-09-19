# Local Development Track

The confirmed execution boundary is recorded in
[`ADR 0020`](adr/0020-live-development-and-wallhub-integration-contract.md). It is binding for live
testing, credentials, platform order, Android builds, WallHub migration, cleanup, and completion
claims.

This repository currently has two separate tracks:

- **Local development:** personal implementation work, synthetic fixtures, loopback tests, controlled
  device tests, and carefully bounded live smoke tests.
- **Release:** public source or binary distribution, generated Schema distribution, third-party
  support, and production integration.

The release track is not a prerequisite for the local track. A single developer may continue local
implementation and validation without first completing legal review, a vulnerability audit, formal
license approval, or a public package review.

## Local Rules

Local testing still has practical safety boundaries:

- Use an account owned by or explicitly authorized to the developer and content the developer is
  entitled to test.
- Keep passwords, Refresh Tokens, Guard codes, CDN tokens, signed URLs, raw account responses,
  protocol captures, and device identifiers outside Git and generated reports.
- Use bounded requests, conservative retry rates, and explicit timeouts for live smoke tests.
- Keep candidate lists, per-pass attempt counts, and total connection deadlines bounded; record only
  redacted failure categories.
- Keep certificate and hostname verification enabled. Never add a skip-verification path or silently
  fall back from TLS to plaintext.
- Do not test cheating, account sharing, access-control bypasses, bulk automation, or unauthorized
  content redistribution.
- Treat live results as private local evidence. They are not evidence of Valve authorization, official
  Steam support, compatibility with every account, or permission to redistribute Steam content.

The current local target is AppID `431960` and Workshop item `3757825891`. The SDK discovers any
required PackageID and DepotID from authenticated Steam data. The first real-content acceptance order
is Linux x64, then Android ARM64; Windows is requested later as an explicit runtime input.

The default bounded live-test envelope is one process/session, 30 minutes, 2 GiB, four concurrent
transfers, and two retries per failed operation. Tests pause and ask before exceeding a limit or
acting on unknown protocol semantics.

Passwords and other secrets must be entered locally through an echo-disabled prompt or an operator-owned
secure store. They must never be pasted into chat or passed through source, command-line arguments,
environment snapshots, logs, fixtures, or reports. Raw responses and real content are temporary local
materials; evidence retains only reviewed redacted summaries.

## Local Evidence

The following are valid local-development evidence when run against the current source:

```sh
./scripts/check.sh
./scripts/check-c.sh
./scripts/check-protocol.sh
./scripts/check-services.sh
./scripts/check-schema.sh
./scripts/check-supply-chain.sh
./scripts/check-android-device.sh
./scripts/check-android-aar-device.sh
```

The Android device checks require exactly one authorized ARM64 device. The first native harness uses
only `/data/local/tmp`; the AAR harness installs and removes its private conformance package.

For live protocol smoke tests, keep endpoint selection and credentials outside source control. Start
with the smallest useful operation, such as a bounded connection and anonymous logon, and record only
redacted status, EResult, timing, and failure category.

The opt-in anonymous probe is located at
`test-sources/harness/auth-live/README.md`. Its first run successfully fetched the public CM directory
but all four bounded TCP candidates rejected the protocol exchange; this is recorded as an open live
interoperability/environment gate. No account or content request was performed.

Android source changes use the existing LAN Windows build worker; Gradle must not run in the SDK LXC.
Android changes are committed locally but are not automatically pushed by the development agent. Use
dynamic `adb devices -l` selection and isolated test roots. WallHub Android and Webview migrations keep
their existing contracts and old backends until explicit A/B parity evidence passes.

The asynchronous client can fail over across a caller-provided `CmDiscovery` candidate list. This is
candidate selection, not Steam CM discovery: it does not fetch or trust a server list, does not probe
the CM protocol, and never changes a TLS channel into plaintext.

## Release Gate

The following remain future release gates rather than local-development blockers:

- Schema extraction and redistribution review.
- Third-party license compatibility and vulnerability review.
- Steam terms, privacy, trademark, and publication review.
- Generated-output provenance and reproducibility review.
- Cross-platform runtime evidence and stable API/ABI support claims.

Until those gates are deliberately opened, package metadata and documentation must continue to say
that this is an unofficial, unreleased, local-evaluation project.
