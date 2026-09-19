# ADR 0012: WallHub Migration Boundary

Status: accepted

## Decision

WallHub consumes only high-level content, download, stream, and cache interfaces. UI, players,
background lifecycle, file pickers/export, notifications, secure stores, and product-specific
conversion remain adapters. Existing implementations remain rollback references until parity and
performance evidence exists.

Both WallHub products use the same Rust composition root and stable command/event ABI. Android keeps
thin Kotlin adapters for Compose-facing repositories, WorkManager, Room, Media3, Keystore, SAF, and
notifications. Webview keeps thin Node adapters for existing HTTP contracts, desktop lifecycle, and
browser Range responses. Neither platform may retain an independent Steam session, authorization,
Manifest, CDN, download recovery, or Range-cache backend after migration.

Migration is capability-by-capability behind explicit opt-in adapters. The old backend remains an
observable rollback option until byte, state, error, recovery, performance, and platform evidence
passes. Per-request silent fallback is forbidden because it obscures correctness and can duplicate
authenticated or mutating operations.

The dependency-ordered migration and deletion gates are maintained in
`docs/UNIFIED_WALLHUB_BACKEND_ROADMAP.md` and `docs/IMPLEMENTATION_TODO.md`.
