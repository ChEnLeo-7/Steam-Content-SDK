# ADR 0016: Unified Application-Service Topology

Status: accepted for implementation

## Context

WallHub currently has two graphical products but more than two Steam backends. Android combines
kSteam, Kotlin content orchestration, and an application-local Rust data plane. Webview combines
Node orchestration with patched SteamKit2 and DepotDownloader child processes. Protocol changes,
download defects, recovery rules, cache behavior, and Range-stream policy therefore require fixes in
different languages and repositories.

Sharing low-level Rust codecs is insufficient. If Kotlin and Node still assemble session, services,
CDN, download, and stream providers independently, the most expensive backend behavior remains
duplicated.

## Decision

The product topology is fixed as:

```text
Android Compose UI                 React/Web UI
        |                               |
thin Kotlin adapter             thin HTTP/desktop adapter
        |                               |
        +---- versioned business API ---+
                        |
             Rust application service
                        |
 session / Workshop / authorization / Manifest / CDN
 download / recovery / shared cache / random-access stream
```

There is exactly one Rust composition root. It owns construction, cancellation, shutdown ordering,
capability reporting, and communication between protocol, session, services, CDN, storage, download,
cache, and stream modules. Language bindings expose the composition root's high-level commands,
queries, handles, and events; they do not expose internal provider assembly.

The stable business surface is organized around:

- `SteamContentEngine` for lifecycle, configuration, capability reporting, and events;
- `Session` for restore, login, challenge response, logout, and session state;
- `WorkshopCatalog` for public and account-scoped Workshop operations;
- `DownloadManager` and `DownloadTask` for durable content work;
- `PlaybackStream` for bounded random access and playback feedback;
- `ContentCache` for inspection, limits, eviction, and reconciliation.

Platforms may implement only explicit ports:

- secure credential storage and device identity;
- trust roots, proxy selection, DNS/network-change notification;
- filesystem roots, destination/export handles, and platform atomic-file behavior;
- background lifecycle, notifications, and player response adaptation;
- product-specific conversion that is not Steam content behavior.

Steam protocol packets, EMsg values, Job IDs, protobuf bodies, Depot Keys, Manifest Request Codes,
CDN tokens, signed URLs, and refresh tokens are internal and must not cross into WallHub UI or
business code.

Android retains Compose, ViewModels, repository adapters, WorkManager, Room UI projections, Media3,
Keystore, SAF, notifications, MPKG conversion, and ETC2 where required. Webview retains React and
its user-facing HTTP contracts during migration. Its final desktop host should be Rust-owned; a thin
Node/N-API adapter is an allowed migration step, not a second permanent backend.

## Migration Rules

- Existing Android repository interfaces and Webview `/api/*` contracts remain compatibility seams.
- Backend selection is explicit and process/session scoped. Per-request silent fallback is forbidden.
- Old implementations remain rollback references only until byte, state, error, recovery, memory,
  latency, and platform evidence passes.
- Durable task/checkpoint/cache state belongs to Rust. Room and JavaScript stores are projections.
- Once parity is accepted, duplicate Steam backends are deleted rather than maintained indefinitely.
- Publication and platform support remain separate evidence decisions.

## Consequences

- Steam behavior is fixed once in Rust and consumed by both graphical products.
- Platform work is limited to UI and operating-system integration.
- The C ABI and language wrappers must represent stable business semantics, not crate internals.
- `sc-content` must evolve from provider aggregation into the sole application composition root.
- kSteam, SteamKit2, DepotDownloader, and duplicate Kotlin/Node/application-local Rust Steam behavior
  cannot be removed until the corresponding parity gates pass.

The dependency order and deletion gates are maintained in
`docs/UNIFIED_WALLHUB_BACKEND_ROADMAP.md` and `docs/IMPLEMENTATION_TODO.md`.
