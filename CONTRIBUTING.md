# Contributing

This repository is unreleased development software. Do not publish packages or submit
Steam credentials, signed URLs, refresh tokens, raw account captures, proprietary content, or
unreviewed protocol fixtures.

Before changing architecture, read `README.md`, `progress.md`, `AGENTS.md`, the development guide,
and relevant ADRs. Prefer a narrow executable vertical slice with deterministic tests over empty
module shells. Run `./scripts/check.sh` before handing work off. Android builds from
`./scripts/check-android.sh` are build checks only until a device conformance harness exists.

Do not copy or mechanically translate implementation code from SteamKit2 or DepotDownloader. SteamKit
may inform behavior, generator workflow, and black-box comparisons. Record exact provenance for every
external schema, fixture, dependency, generated output, or reference behavior before it enters the
repository. The owner-approved public-schema route does not remove the formal release review gate.
