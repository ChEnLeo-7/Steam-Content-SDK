# Steam Content SDK Repository Guidelines

## Start here

Read, in order:

1. [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md) — dependency-ordered current work and exit gates;
2. [`docs/ARCHITECTURE_AND_DATA_FLOW.md`](docs/ARCHITECTURE_AND_DATA_FLOW.md) — module responsibilities and invariants;
3. the other four English specifications linked from [`README.md`](README.md) as required by the task;
4. [`LESSONS.md`](LESSONS.md) for relevant known failure patterns and prevention rules;
5. [`progress.md`](progress.md) only when historical evidence is needed.

The six English specifications are normative and are the required pre-change context for coding agents. `progress.md` is an append-only historical evidence log, not current status or the work queue. Source, lock files, generated baselines, and executable tests remain authoritative for exact implementation facts.

## Scope

This is an independent, unreleased Rust workspace for an unofficial embeddable Steam content framework. The `sc-`/`sc_` prefix and product name are temporary and make no publication or trademark promise. Do not publish packages from the current repository state.

## Canonical checks

- `./scripts/check.sh`: secret scan, Agent knowledge-base/link integrity, formatting, locked offline tests, and Clippy with warnings denied.
- `./scripts/check-all.sh`: all available non-device specialized checks; a missing toolchain is a skip, never a pass. Logs go under ignored `target/full-check/`.
- `./scripts/check-msrv.sh`: workspace compile check on the declared Rust 1.85.0 MSRV; a missing toolchain is an environment skip only in the full sweep.
- `./scripts/check-c.sh`: C ABI, layout, symbols, C names, shared/static linkage, and C smoke test.
- `./scripts/check-bindings.sh`: clean C, C++, .NET, Node, and conditional Java consumers. This proves only the tested preview surface.
- `./scripts/check-protocol.sh`, `check-services.sh`, `check-http-fault.sh`, `check-process-resume.sh`, `check-schema.sh`, and `check-supply-chain.sh`: focused protocol, data-plane, recovery, provenance, and inventory gates.
- `./scripts/check-android.sh`: Android cross-build only.
- `./scripts/check-android-device.sh`: native runtime only when exactly one authorized device is connected; uses `/data/local/tmp`.
- `./scripts/check-android-aar.sh`: isolated ARM64 AAR build/host conformance, not device runtime.
- `./scripts/check-android-aar-device.sh`: always builds/inspects; runs only with exactly one compatible device and otherwise reports a runtime skip.

See [`docs/TECH_STACK.md`](docs/TECH_STACK.md) for evidence meanings and the complete command matrix. Android product Gradle builds use the authorized Windows worker, never this SDK LXC.

## Engineering rules

- Select the first dependency-ready item in `docs/IMPLEMENTATION_PLAN.md`; define its narrow objective and verification before editing.
- Prefer a narrow executable vertical slice over shells or speculative interfaces.
- Keep protocol, content, storage, runtime, and bindings behind deep module interfaces. `sc-content` is the sole product composition root.
- Bindings are adapters, not business implementations.
- Never copy or mechanically translate SteamKit2 or DepotDownloader implementation code or generated output. Public behavior, independently authored tests, and black-box comparisons are allowed with exact provenance.
- External schema inputs require exact commit, path, SHA-256, and import closure. Never approve directories/wildcards or commit fetched `target/schema-inputs/` files.
- Never commit or paste passwords, Guard codes, QR URIs, refresh/session tokens, Depot Keys, CDN tokens, signed URLs, proxy authorization, raw account captures, or proprietary content. Use local echo-disabled input or host-owned secure storage.
- Use only owned or explicitly authorized accounts/content. Do not bypass entitlement, DRM, access controls, regional restrictions, or Steam authorization decisions.
- Keep standalone test source under `test-sources/`; tests must not modify either sibling WallHub repository.
- Use checked 64-bit arithmetic for sizes, offsets, counters, and IDs.
- Only durable storage state may be reported as committed or resumable.
- Build, synthetic, live, device, parity, and review evidence are distinct. Never claim support from compilation alone.
- C ABI changes require synchronized implementation/header/symbol/layout/binding conformance and updates to `docs/PUBLIC_API_AND_BINDING_GUIDELINES.md`.
- Dependency exceptions require a narrow reviewed supply-chain policy entry; do not weaken checks globally.
- When real behavior contradicts the model, stop the affected path, retain only a redacted observation, update the model/tests, and resume only after review. Never guess wire fields or weaken TLS, limits, authorization, or durability.

## Documentation rule

Do not create new design notes, ADRs, roadmaps, gap boards, handover snapshots, or translated mirrors of the six specifications. Integrate durable decisions directly into the appropriate English specification. Record observed command/device/live evidence in `progress.md`. Record a corrected recurring failure pattern in `LESSONS.md` with its trigger, root cause, prevention rule, and regression check. Keep runbooks operational and free of product/architecture authority.
