# Steam Content SDK Repository Guidelines

## Current state

Read [`docs/AGENT_HANDOVER.md`](docs/AGENT_HANDOVER.md) first when starting a new session: it is the snapshot
of both repositories, the latest campaign's device-verified changes, the exact build/install/read commands,
the traps, and the prioritized remaining work. `progress.md` stays the evidence log.

## Scope

This is an independent, unreleased Rust workspace for an unofficial embeddable Steam content
framework. The `sc-` prefix is temporary and does not make a package-name or trademark promise.

## Required checks

Run `./scripts/check.sh` from the repository root. It runs formatting, locked offline tests, and
Clippy with warnings denied. Run `./scripts/check-all.sh` for the full sweep of every specialized check in
the repository; it reports a check whose toolchain is absent as a skip rather than as a pass, and writes
each check's output under ignored `target/full-check/`. Run `./scripts/check-c.sh` for the linked C ABI smoke test; it also runs the ABI layout, public-symbol,
C-name, and shared/static-linkage conformance check. Android
cross-builds use `./scripts/check-android.sh` and are build checks only until a device conformance
harness exists.

Run `./scripts/check-android-device.sh` only when exactly one Android device is connected. It builds
the isolated source under `test-sources/android/`, writes build output under this SDK's `target/`,
and uses only `/data/local/tmp` on the device.

Run `./scripts/check-android-aar.sh` for the isolated ARM64 Kotlin/JNI AAR preview. It uses JDK 17
and cached local Gradle artifacts, writes all generated files under `target/build/android-aar/`, and
provides build/host conformance only; it is not Android device runtime evidence.

Run `./scripts/check-android-aar-device.sh` for the isolated AAR application/instrumentation harness.
It always builds and inspects the ARM64 APK offline under `target/build/android-aar-device/`; with
exactly one connected ARM64 device it also installs, runs, and uninstalls the conformance package.
With no connected device it reports `SC_ANDROID_AAR_DEVICE_RUNTIME_NOT_RUN` and exits successfully.

Run `./scripts/check-bindings.sh` for the unified binding verification. It runs the existing producer
and binding checks first, then clean C, C++, .NET, Node, and Java consumers against copied artifacts
under `target/bindings-clean/`. The consumer phase hides Rust and native compiler names from `PATH`
where feasible; C/C++ compiler paths are captured before the phase to compile the clean link samples.
This is local preview evidence only and does not establish published packages or supported bindings.

Run `./scripts/check-services.sh` for the schema-free content-access orchestration and validated CDN
handoff tests. It does not contact Steam or approve any schema.

Run `./scripts/check-http-fault.sh` for the loopback-only HTTP fault harness. It must not contact
Steam or write into either sibling WallHub repository.

Run `./scripts/check-schema.sh` for the offline schema-provenance policy and harness self-tests.
The owner-approved development route may use exact, individually reviewed SteamTracking schema paths,
but the release/legal status remains blocked until formal review. Network retrieval is a separate,
explicit `node tools/schema/fetch.js fetch` operation that writes only to ignored
`target/schema-inputs/`.

Run `./scripts/check-supply-chain.sh` for the locked offline dependency/license inventory and
CycloneDX-like SBOM foundation. Its policy is explicit in
`test-sources/harness/supply-chain/policy.json`, and its ignored output belongs under
`artifacts/supply-chain/`. This inventory is not a vulnerability audit or legal approval.

Run `./scripts/check-bindings.sh` for the unified binding verification. It runs the existing producer
and binding checks first, then clean C, C++, .NET, Node, and Java consumers against copied artifacts
under `target/bindings-clean/`. The consumer phase hides Rust and native compiler names from `PATH`
where feasible; C/C++ compiler paths are captured before the phase to compile the clean link samples.

Run `./scripts/check-supply-chain.sh` for the locked offline dependency/license inventory and
CycloneDX-like SBOM foundation. Its policy is explicit in
`test-sources/harness/supply-chain/policy.json`, and its ignored output belongs under
`artifacts/supply-chain/`. This inventory is not a vulnerability audit or legal approval.

Run `./scripts/check-schema.sh` for the offline schema-provenance policy and harness self-tests. The
candidate upstream lock records an owner-approved public-development route and a narrow exact schema
closure; formal release review remains blocked. Network retrieval is a separate, explicit
`node tools/schema/fetch.js fetch` operation that writes only to ignored `target/schema-inputs/`.
Passing either check is not schema publication or legal approval.

## Engineering rules

- Read `README.md`, `progress.md`, this file, and relevant ADRs before changing architecture. ADR 0020
  (`docs/adr/0020-live-development-and-wallhub-integration-contract.md`) is the binding record for
  the confirmed live-test, credential, platform, migration, and WallHub integration boundary.
- Prefer a narrow executable vertical slice over empty module shells.
- Keep protocol, content, storage, runtime, and bindings behind deep module boundaries.
- Never copy or mechanically translate implementation code from SteamKit2 or DepotDownloader. SteamKit
  may be used for behavior, generator-workflow, and black-box comparison; maintain Rust code and
  generated output independently, with exact schema provenance and sanitized fixtures.
- Never commit credentials, signed URLs, refresh tokens, raw account captures, or proprietary
  content. Synthetic fixtures are the default until provenance is approved.
- When a real account or environment is required, explicitly request the missing non-secret input from
  the operator. Never request or accept passwords, Guard codes, Refresh Tokens, CDN tokens, signed URLs,
  or raw captures in chat; use a local echo-disabled prompt or an operator-owned secure store.
- Keep standalone test source under `test-sources/`, classified by platform or language. Tests must
  never generate or modify files in the sibling Android or Webview source repositories.
- Use checked 64-bit arithmetic for sizes, offsets, counters, and IDs.
- Only durable storage state may be reported as committed or resumable.
- Do not claim platform support from compilation alone.
- Public ABI changes require an ADR and conformance tests.
- Dependency source or duplicate-version exceptions require a narrow, reviewed change to the
  supply-chain policy; do not weaken checks in the inventory implementation.
- External protocol inputs require exact commit and SHA-256 locks plus individually reviewed paths.
  Do not add wildcard/directory schema approvals or commit fetched files from `target/schema-inputs/`.

## Naming and license status

The current implementation declares Apache-2.0 intent for internal evaluation and owner-approved
public schema development. Publication remains blocked pending formal review of Steam terms, schemas,
dependencies, fixtures, references, generated output, and trademark wording. Do not publish packages
from this repository.
