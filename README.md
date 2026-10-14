# Steam Content SDK

> Unofficial, embeddable Steam content framework for Windows, Linux, and Android. The project is unreleased; no package or platform is supported or published yet.
>
> 非官方、可嵌入的 Steam 内容框架，面向 Windows、Linux 与 Android。项目尚未发布，目前没有任何包或平台被声明为正式支持。

## Documentation

The six English specifications below are the project's source of truth. Coding agents MUST read the relevant specifications before planning or modifying the project.

| Concern | Authoritative specification |
|---|---|
| Product scope and v1.0 acceptance | [`docs/PRODUCT_REQUIREMENTS.md`](docs/PRODUCT_REQUIREMENTS.md) |
| Actor flows, failures, cancellation, recovery | [`docs/SDK_USE_CASES.md`](docs/SDK_USE_CASES.md) |
| Toolchains, dependencies, platforms, checks, packaging | [`docs/TECH_STACK.md`](docs/TECH_STACK.md) |
| Public Rust/C/binding interface rules | [`docs/PUBLIC_API_AND_BINDING_GUIDELINES.md`](docs/PUBLIC_API_AND_BINDING_GUIDELINES.md) |
| Modules, seams, data, secrets, persistence | [`docs/ARCHITECTURE_AND_DATA_FLOW.md`](docs/ARCHITECTURE_AND_DATA_FLOW.md) |
| Dependency-ordered work and evidence gates | [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md) |

Additional maintained documents have deliberately narrow roles:

- [`AGENTS.md`](AGENTS.md): mandatory repository instructions and canonical checks for coding agents;
- [`CONTRIBUTING.md`](CONTRIBUTING.md): contribution workflow;
- [`SECURITY.md`](SECURITY.md): secret handling and vulnerability reporting policy;
- [`LICENSE-INTENT.md`](LICENSE-INTENT.md): pre-release Apache-2.0 licensing direction; this is not yet a publication grant;
- [`docs/build-and-device-notes.md`](docs/build-and-device-notes.md): operational build/device runbook, not product or architecture authority;
- [`LESSONS.md`](LESSONS.md): recurring failure patterns, root causes, prevention rules, and regression checks;
- [`progress.md`](progress.md): append-only historical evidence, not current status or the work queue;
- directory `README.md` files: local navigation and test/run instructions only.

Source code, lock files, generated baselines, and executable tests are authoritative for the exact implementation at a commit. When an implementation fact changes, update the affected specification instead of adding another design note.

## Product direction / 产品方向

The v1.0 objective is a public, open-source SDK with prebuilt packages for:

- Rust on Linux x86_64, Windows x86_64, and Android ARM64;
- C/C++ on Linux x86_64, Windows x86_64, and Android ARM64;
- Kotlin/Java AAR on Android ARM64 (API 26+);
- Node N-API on supported Linux x86_64 and Windows x86_64 Node LTS releases;
- .NET 8+ NuGet on Linux x86_64 and Windows x86_64.

WallHub Android is the first migrated consumer. WallHub Webview must reach parity on the same Rust core and remove its SteamKit2/DepotDownloader/.NET child-process backend before v1.0. Independent third-party applications are equal first-class consumers; WallHub-specific UI, MPKG/texture conversion, rendering, lifecycle, and export behavior stay outside the reusable core.

The high-level product owns session, Workshop, owned-library content views, authorization, Manifest/CDN access, durable download/recovery, shared cache, incremental update, and random-access Range bytes. Rust and .NET also expose a SteamKit-style low-level protocol interface. Friends/chat/voice, inventory/market/trading, game launching/DRM/anti-cheat, cloud saves/achievements, video decoding/rendering, and arbitrary-URL downloading are non-goals.

This project is not affiliated with or endorsed by Valve. It must not bypass entitlement, DRM, access control, regional restrictions, or Steam authorization decisions.

## Development / 开发

Run the canonical local gate:

```bash
./scripts/check.sh
```

Run the full available sweep:

```bash
./scripts/check-all.sh
```

Exact specialized commands, evidence meanings, toolchain requirements, live-test limits, and platform rules are defined in [`AGENTS.md`](AGENTS.md) and [`docs/TECH_STACK.md`](docs/TECH_STACK.md). A build is not runtime support; loopback, live Steam, physical-device, clean-package, and review evidence are separate gates.

Never place passwords, Guard codes, QR URIs, refresh tokens, Depot Keys, CDN tokens, signed URLs, proxy authorization, raw account captures, or proprietary content in chat, source control, fixtures, logs, or reports. Use local echo-disabled input or host-owned secure storage.

## Release status / 发布状态

The workspace uses the temporary `sc-*` / `sc_*` prefix. The public project name and package names remain undecided pending trademark and registry review. Apache-2.0 is the intended license for self-authored code, subject to the pre-release provenance, dependency, privacy, security, Steam-terms, schema/fixture, generated-output, and trademark review described in the specifications.

Do not publish packages from the current repository state.
