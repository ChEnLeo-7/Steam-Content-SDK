# Steam Content SDK

[简体中文](README.md) · [English](README_EN.md)

An unofficial, embeddable Steam content framework for Windows, Linux, and Android. A Rust core with C ABI, C++, Kotlin/Android AAR, Node N-API, and .NET bindings.

> **Status: preview.** No package is published from this repository, and no platform is declared supported yet. Do not publish artifacts from the current state.

## What it provides

The SDK owns the content-side Steam surface: sessions and authorization, Workshop browsing, owned-library reads, Manifest and CDN access, resumable downloads, a shared cache, incremental updates, and manifest-chunk Range reads. Rust and .NET also expose a SteamKit-style low-level protocol interface.

WallHub Android is the first migrated consumer. UI, MPKG/texture conversion, rendering, lifecycle, and export behavior belong to consumers and stay outside the reusable core.

## Architecture

The workspace contains 15 crates. Dependencies point downward, and the lower layers carry no runtime:

| Crate | Responsibility |
| --- | --- |
| `sc-content` | Platform-neutral high-level API |
| `sc-content-ffi` | Preview C ABI for runtime lifecycle and task handles |
| `sc-workshop` | Workshop domain models and an injected service boundary |
| `sc-services` | Bounded typed service calls over an injected `ProtocolAdapter` |
| `sc-session` | Deterministic session and authentication contracts |
| `sc-download` | Synchronous, restartable download engine |
| `sc-stream` | Runtime-free byte-range streaming over manifest chunks |
| `sc-cdn` | Credential-safe CDN requests |
| `sc-depot` | Bounded depot data-plane primitives |
| `sc-protocol` | Steam CM wire primitives and typed content-protocol slices |
| `sc-proto` | Independently maintained bounded protobuf types |
| `sc-transport` | Runtime-free transport primitives |
| `sc-runtime` | Runtime primitives for the high-level API |
| `sc-storage` | Synchronous durable storage primitives |
| `sc-types` | Stable, platform-neutral shared data types |

`bindings/` holds the per-language adapters: `android`, `kotlin`, `cpp`, `node`, and `dotnet`. Adapters only translate types and lifetimes; they carry no business logic.

## Requirements

| Target | Requirement |
| --- | --- |
| Rust workspace | Rust 1.85 or newer (`rust-toolchain.toml` pins 1.98.0); Android targets also need `aarch64-linux-android` |
| Android AAR | Android NDK `27.0.12077973`, plus a working Gradle/JDK 17 |
| Node binding | Node LTS and an N-API toolchain |
| .NET binding | .NET 8 SDK |

## Build and checks

```bash
# Canonical local gate
./scripts/check.sh

# Full available sweep
./scripts/check-all.sh

# Android AAR only (output under target/build/android-aar/maven)
SC_ANDROID_AAR_VERSION=<version> ./scripts/check-android-aar.sh
```

Target-specific scripts live in `scripts/`, for example `check-protocol.sh`, `check-android-elf-16k.js`, and `check-supply-chain.sh`. CI runs `scripts/check-harness.sh`.

A build is not runtime support: loopback, live Steam services, physical devices, clean packages, and review are separate evidence gates.

## Out of scope

Friends/chat/voice, inventory/market/trading, game launching and DRM/anti-cheat, cloud saves and achievements, video decoding and rendering, and arbitrary-URL downloads.

This project is not affiliated with or endorsed by Valve. It must not bypass entitlement, DRM, access control, regional restrictions, or Steam authorization decisions.

## License and security

Self-authored code is licensed under the GNU Affero General Public License version 3.0 only (AGPL-3.0-only); see [`LICENSE`](LICENSE). This license does not extend to third-party materials under other licenses. Before publishing any package, complete the dependency, protocol, fixture, generated-output, and provenance review described in `LICENSE-INTENT.md`.

Never place passwords, Guard codes, QR URIs, refresh tokens, Depot Keys, CDN tokens, signed URLs, proxy authorization, or raw account captures in chat, source control, fixtures, logs, or reports. See `SECURITY.md` for vulnerability and secret handling.

## Contributing

See `CONTRIBUTING.md`. Before submitting, make sure `scripts/check.sh` passes and follow the secret-handling rules in `SECURITY.md`.
