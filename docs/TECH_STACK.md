# Steam Content SDK Technical Stack

| Metadata | Value |
| --- | --- |
| Status | **Authoritative for the current development stack and release tooling** |
| Language | English (normative source) |
| Last updated | 2026-10-14 UTC |
| Verified against | Git commit `75b2cdb99aa24b0d4dac2398262fba709bbd90bd` plus the working-tree source read on the date above |
| Applies to | This repository only; WallHub repositories are consumers, not part of this stack |
| Supersedes | Stack/version claims duplicated in planning or handover documents when they conflict with this file |

## 1. Authority and interpretation

This document is the normative inventory of the technologies, supported development baselines, build gates, packaging targets, and release mechanics for Steam Content SDK. Source code and lock files remain authoritative for exact machine-consumed values. `ARCHITECTURE_AND_DATA_FLOW.md` is authoritative for architectural decisions. If this document differs from either, stop, reconcile the difference, and update the affected specification in the same change.

The words **target**, **build-verified**, **runtime-verified**, and **supported** are not synonyms:

- **Target** means the project intends to serve that environment.
- **Build-verified** means a named build or linkage check passed.
- **Runtime-verified** means behavior ran on the named platform.
- **Supported** requires the documented runtime, conformance, packaging, security, and release gates. Compilation alone never establishes support.

This repository is unreleased. Apache-2.0 is an intent for self-authored code, not a publication grant. Public package upload remains blocked until the reviews in `LICENSE-INTENT.md`, `SECURITY.md`, and the release-gate documents close.

## 2. Workspace baseline

### 2.1 Rust language and toolchains

| Concern | Normative value | Meaning |
| --- | --- | --- |
| Rust edition | 2021 | All workspace crates inherit this from the root workspace. |
| MSRV | **Rust 1.85** | Public Rust source must compile with this minimum unless an explicit reviewed change raises it. `package.rust-version` is the machine-readable declaration. |
| CI toolchain | **Rust 1.98.0**, exact | Linux, Windows x64, and Android ARM64 CI use `dtolnay/rust-toolchain@1.98.0`. This is the reproducible CI compiler, formatter, and Clippy baseline. |
| Developer default | **Rust 1.98.0**, exact | `rust-toolchain.toml` matches CI and installs `rustfmt`, `clippy`, `aarch64-linux-android`, and `armv7-linux-androideabi`. The separate MSRV gate verifies Rust 1.85.0. |
| Cargo resolution | resolver 2, locked/offline for canonical checks | `Cargo.lock` is required. Canonical checks use `--locked --offline`. |

The three version concepts must remain distinct. A change may pass current stable and Rust 1.98.0 while accidentally breaking MSRV 1.85. Raising MSRV is a public compatibility decision and requires migration notes and an update to the root manifest, this document, CI/MSRV evidence, and release notes.

### 2.2 Actual 15-crate workspace

The root `Cargo.toml` contains exactly these fifteen members:

| Crate | Responsibility |
| --- | --- |
| `sc-types` | Stable IDs, safe relative paths, public error/task/event vocabulary, manifest/download value types. |
| `sc-proto` | Bounded Steam protobuf codecs and independently generated, provenance-locked metadata. |
| `sc-transport` | Runtime-neutral HTTP/body limits, retry/timeout and candidate policy primitives. |
| `sc-protocol` | CM discovery, TCP/WSS/Steam3 transport, framing, routing, jobs, heartbeat, typed protocol clients. |
| `sc-session` | Protocol-neutral session state, authentication challenges, reconnect/maintenance, credential/device ports. |
| `sc-services` | Content-access orchestration: entitlement evidence, depot keys, manifest request codes, directory and CDN authorization. |
| `sc-workshop` | Provider-neutral Workshop models, queries, capability/degradation, pagination and retry policy. |
| `sc-depot` | Manifest/container parsing, safe names, chunk crypto/decompression/checksums and validation. |
| `sc-cdn` | Authorized CDN candidates, HTTP/TLS/proxy execution, failover, manifest and encoded-chunk fetching. |
| `sc-storage` | Random-access storage, staging, atomic publication, checkpoints, registry and bounded content cache. |
| `sc-download` | Plans, scheduling, process-wide coordination, durable resume, verification and publication. |
| `sc-stream` | Checked random access, chunk mapping, cache, foreground/prefetch policy, seek and telemetry. |
| `sc-runtime` | Engine lifecycle, synchronized handles, cancellation, capabilities and bounded event queues. |
| `sc-content` | High-level application service, canonical session/content composition, product commands/events and host ports. |
| `sc-content-ffi` | Versioned C ABI, opaque registry handles, panic containment and native host surface. |

Dependencies must flow toward deeper protocol/data modules and never toward a UI, WallHub model, JNI type, Node object, or .NET object. `sc-content` is the product composition boundary; `sc-content-ffi` adapts it and must not invent product behavior.

## 3. Primary dependencies

The root workspace manifest declares the shared dependency policy. Exact resolution is pinned by `Cargo.lock`.

| Area | Declared baseline |
| --- | --- |
| Async runtime | Tokio `1.53.1`, features `rt-multi-thread`, `sync`, `time` |
| TLS | rustls `0.23.43`, tokio-rustls `0.26.5`, ring provider |
| Cryptography | aes `0.8.4`, ring `0.17.14`, rsa `0.10.0-rc.18`, sha1 `0.10.7`, getrandom `0.4.3`, rand `0.10.2` |
| Compression | flate2 `1.1.5` with Rust backend, lzma-rs `0.3.0`, ruzstd `0.7.3` |
| Encoding/platform | base64 `0.22.1`, libc `0.2.189` |

Rules:

1. Add dependencies at the workspace root and consume them with `workspace = true` unless a reviewed reason requires otherwise.
2. Do not introduce network-fetched Git dependencies, external path dependencies, wildcard versions, or an unlocked build path.
3. A cryptography, TLS, async-runtime, protobuf-runtime, or persistence dependency change is architecture/security work, not routine cleanup.
4. `rsa 0.10.0-rc.18` is an explicitly reviewed pre-release dependency on the password-encryption path. Its upgrade remains tracked; do not silently replace or normalize it.
5. Duplicate dependency versions require a narrow entry and reason in `test-sources/harness/supply-chain/policy.json`; do not weaken the inventory check globally.

## 4. Schema and generated inputs

Steam protocol schema input is external and untrusted. The development route is defined by `tools/schema/schema-lock.json`, `tools/schema/generator-lock.json`, and `tools/schema/fetch.js`:

- candidate source: `SteamTracking/Protobufs`;
- immutable commit: `5f5b3a1ad4c12ab2be5a3e3d182a37b8a2bf6565`;
- exact individually approved paths, imports, and SHA-256 values only;
- upstream declaration recorded as Unlicense, while formal release/legal status remains blocked;
- fetched material is written only below ignored `target/schema-inputs/`;
- the independent generator, Node version, rustfmt version, runtime contract, generation units, output path, and output hash are locked in `tools/schema/generator-lock.json`;
- current complete-codec coverage remains partial; bounded handwritten codecs may coexist with generated metadata only behind the documented conformance boundary.

No wildcard or directory schema approval is allowed. Adding or changing a schema path requires exact provenance review, lock and import-closure updates, generator/output hash updates, focused conformance tests, and `./scripts/check-schema.sh`. Never copy SteamKit2/DepotDownloader implementation code, generated C#, captures, or fixtures into this tree.

## 5. Host-language and platform baselines

### 5.1 Node.js

- Supported release policy: every Node version in the official **Active LTS** or **Maintenance LTS** phases, subject to N-API and clean-consumer conformance.
- Exact CI/generator baseline today: **Node 24.18.0**.
- Binding technology: C++ N-API addon plus CommonJS/TypeScript wrapper.
- Current evidence boundary: local **Linux x64 preview** only; import requires an explicitly supplied prebuilt `.node` path and never compiles or downloads native code.
- Do not bind support to a Node module ABI or one patch release. Use N-API, publish per-platform prebuilds, and test the oldest and newest in-policy LTS lines before a support claim.

### 5.2 .NET

- Minimum target: **.NET 8 (`net8.0`)**; later supported .NET versions are allowed (`.NET 8+`) when runtime conformance passes.
- Binding technology: the high-level managed interface uses P/Invoke over the secret-free C business ABI; the SteamKit-style low-level managed interface uses a separately versioned native protocol bridge over the same Rust core. Both use `SafeHandle`, `IDisposable`/`IAsyncDisposable`, `Task`, `IAsyncEnumerable`, and `CancellationToken` where idiomatic.
- Current evidence boundary: the checked-in managed wrapper is a narrow Linux-host preview, not the complete product or low-level interface and not a NuGet package.

### 5.3 Android/JVM

| Item | Value |
| --- | --- |
| Minimum Android API | **26** |
| Current architecture | **ARM64 / `arm64-v8a`** |
| Compile SDK | 35 |
| NDK | `27.0.12077973` |
| Native target | `aarch64-linux-android` with API-26 clang wrappers |
| Java bytecode target | 17 |
| Build JDK | 17 through 21 |
| Android Gradle Plugin | 8.7.3 |
| Gradle | 8.12.1 in the canonical AAR script |
| Kotlin plugin | 2.1.0 |
| Kotlin stdlib/reflect seed | 1.9.24 |
| Coroutines | 1.9.0 |

The AAR is an isolated preview artifact. Android cross-compilation is build evidence only. Device support requires the designated device checks and product-level evidence. Android Gradle builds for the WallHub integration must use the authorized Windows worker; repository harness scripts remain isolated and must not modify sibling repositories.

### 5.4 C and C++

- C ABI: C11-compatible header and fixed-width types.
- C++ wrapper/conformance: C++20; the Node addon currently compiles as C++17.
- Public native exports must be unmangled deliberate `sc_*` names only.
- Both shared and static linkage are conformance-controlled.

## 6. P0 platform matrix

| Platform | Architecture | Required artifact families | Current interpretation |
| --- | --- | --- | --- |
| Linux glibc | x86_64 | Rust libraries, shared/static C ABI, C/C++, .NET native assets, Node N-API prebuild, CLI/examples | Primary local and CI host; several preview runtime checks exist. Not a published support claim. |
| Windows | x86_64 | Rust libraries, DLL/import library, C/C++, .NET native assets, required Node N-API prebuild, CLI/examples | CI compile/test/Clippy and separate worker evidence exist. Full released-package/runtime matrix remains a gate. |
| Android | ARM64 (`arm64-v8a`), API 26+ | stripped Rust `.so`, JNI `.so`, Kotlin/Java AAR/Maven artifact | Cross-build, AAR and authorized-device evidence exist for defined slices. This does not generalize to all Android devices or production support. |

Other targets, including ARMv7, emulator x86_64, Windows ARM64, Linux ARM64/musl, and macOS, are future targets and must not be advertised as supported without their own matrix rows and evidence.

## 7. Verification commands

### 7.1 Canonical gate

```sh
./scripts/check.sh
```

This runs secret scanning, formatting, locked offline workspace tests (with `sc-download` serialized), and Clippy with warnings denied.

### 7.2 Full host sweep

```sh
./scripts/check-all.sh
```

It runs every non-device specialized check and writes logs under `target/full-check/`. A missing toolchain is a **skip**, never a pass.

### 7.3 Specialized gates

| Area | Command | Evidence |
| --- | --- | --- |
| Agent knowledge base | `./scripts/check-docs.sh` | six tracked specifications, Agent rules, lessons, active execution pointer, and local Markdown links |
| Rust MSRV | `./scripts/check-msrv.sh` | locked offline compile of all workspace targets/features on Rust 1.85.0 |
| C ABI, layout, symbols and linkage | `./scripts/check-c.sh` | Rust FFI build, exact public-symbol allowlist, layout/runtime, shared/static linkage, C smoke test |
| C++ | `./scripts/check-cpp.sh` | C++20 syntax/runtime and shared linkage |
| Bindings | `./scripts/check-bindings.sh` | producer checks plus clean C, C++, .NET, Node and conditional Java consumers |
| .NET | `./scripts/check-dotnet.sh` | restore/build/native runtime conformance |
| Node | `./scripts/check-node.sh` | Linux x64 N-API build and tests |
| Node HTTP Range | `./scripts/check-node-range.sh` | Node binding plus HTTP Range behavior |
| Protocol | `./scripts/check-protocol.sh` | protocol-specific tests |
| Services | `./scripts/check-services.sh` | content-access orchestration tests |
| HTTP faults | `./scripts/check-http-fault.sh` | loopback-only deterministic fault harness |
| Process recovery | `./scripts/check-process-resume.sh` | durable restart/resume evidence |
| Schema | `./scripts/check-schema.sh` | schema/generator lock, self-tests and drift checks |
| Supply chain | `./scripts/check-supply-chain.sh` | locked dependency/source/license inventory and SBOM foundation |
| Android cross-build | `./scripts/check-android.sh` | build only |
| Android JNI | `./scripts/check-android-jni.sh` | JNI compile/secret hygiene |
| Android AAR | `./scripts/check-android-aar.sh` | ARM64 AAR, Java compile surface, ELF/package inspection |
| Native Android device | `./scripts/check-android-device.sh` | run only with exactly one authorized device |
| AAR Android device | `./scripts/check-android-aar-device.sh` | build/inspect always; runtime only with exactly one compatible device |
| Controlled live auth | `./scripts/check-auth-live.sh` | builds/checks the harness; real network use follows this specification's bounded live-test and operator-owned secret-entry rules |

A release candidate must record command, environment, commit, result, skips, artifact hashes, and evidence class. Never convert a skipped or build-only row into a runtime claim.

## 8. Supply-chain policy

`./scripts/check-supply-chain.sh` is mandatory for release candidates and dependency changes. It enforces:

- approved Cargo registry sources only;
- declared dependency licenses and workspace license intent;
- no unexplained external path or Git sources;
- reviewed duplicate-version exceptions;
- `publish = false` for every unreleased workspace crate;
- deterministic inventory/SBOM-like output under `artifacts/supply-chain/`.

It is **not** a vulnerability audit or legal approval. A public release also needs vulnerability review, dependency/license approval, schema/fixture provenance approval, Steam terms/privacy/trademark review, generated-output review, checksums, source binding, and platform runtime evidence.

## 9. Version and package policy

### 9.1 Core version

All fifteen Rust crates inherit one workspace **core version**. The native library, CLI, generated API documentation, and first-party binding builds must record the exact core version and source commit they embed. A release must not combine Rust crates from different core versions.

### 9.2 Package versions

Each distribution package has its own `major.minor.patch` release lifecycle (not strict SemVer) but remains traceable to one core version:

- the package major/minor line follows the embedded core major/minor line;
- an initial package release should use the core version;
- a wrapper-, metadata-, or packaging-only correction may increment that package's patch independently while keeping the embedded core version unchanged;
- package metadata and release notes must state both `Package-Version` and `Core-Version` plus the source commit and C ABI version;
- a package must never imply that an independent packaging patch contains a newer core;
- changing the embedded core requires rebuilding and revalidating every affected package, even when its public wrapper source did not change.

Example: a Node package `0.8.2` may embed core `0.8.1` only when `0.8.2` is explicitly documented as a Node packaging/wrapper patch over core `0.8.1`. Major/minor divergence is forbidden.

## 10. Planned publication channels and manual upload

| Artifact | Planned channel |
| --- | --- |
| Rust public crates | crates.io |
| Android/Kotlin | Maven Central |
| .NET | NuGet.org |
| Node/TypeScript | npm |
| C/C++ SDK, checksums and symbols | GitHub Releases |

No package is currently published or supported. Publication is a **manual, human-authorized upload** from previously verified immutable artifacts. CI may build, test, sign in an approved release environment, and stage artifacts, but it must not hold standing registry credentials or automatically publish on push/tag.

Before a manual upload, the release operator must:

1. confirm a clean source commit and closed release/legal gates;
2. run the applicable full platform and clean-consumer matrix;
3. verify package/core/ABI versions and migration notes;
4. generate and verify SHA-256 values, SBOM, licenses/notices, source commit binding and symbols;
5. inspect package contents for secrets, raw captures, fetched schema inputs and unintended debug/private artifacts;
6. upload the exact staged files without rebuilding them;
7. verify installation from the public channel in clean projects;
8. record channel URLs, immutable hashes and verification results.

## 11. Repository durability policy

The repository remains local-only and has no configured remote unless the owner explicitly changes that decision. Formal development still requires small green local commits and an owner-controlled dated `git bundle --all` or equivalent filesystem mirror after each accepted campaign. Verify bundles with `git bundle verify`. Backups must exclude ignored secrets, captures, build outputs, and proprietary content. Configuring a remote, pushing, or publishing requires separate explicit approval.

## 12. Update triggers

Update this document in the same change whenever any of the following changes:

- workspace member count, crate name, or responsibility;
- Rust edition, MSRV, exact CI toolchain, developer toolchain, Cargo policy, or lock strategy;
- a primary dependency, duplicate-version exception, source policy, or vulnerability/release gate;
- schema source, commit, allowed path, generator/runtime/formatter lock, or generated-output policy;
- Node LTS policy or exact Node baseline; .NET minimum; Android API, SDK, NDK, Gradle, AGP, Kotlin, JDK or ABI matrix;
- supported/target platform or architecture;
- canonical or specialized verification script;
- package/core version mapping, artifact format, publication channel, signing, or upload process;
- the project moves from preview/unreleased to a supported/public status.

Every update must replace `Verified against` with the reviewed commit, cite the evidence used, and remove stale duplicated claims from other normative documents rather than leaving two sources of truth.