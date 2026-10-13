# ADR 0044: Bounded download terminal results

## Status

Accepted.

## Context

The HTTP transport already enforces per-request connect, header, first-byte, no-progress, and total deadlines. Those bounds do not cover an admitted download provider that never reaches a request or never publishes any network/content/chunk progress. Pause and cancel are cooperative acceptance operations, so a provider that ignores them could also leave its task unsettled indefinitely. Finally, closing an engine removed its download task tokens, making session-generation loss appear to pollers as an invalid handle rather than as a typed terminal result.

## Decision

Download management owns a distinct outer terminal policy:

- `first_progress` bounds the interval from provider admission to the first positive network, chunk, or durable-checkpoint progress;
- after first progress, the existing concrete HTTP request deadlines remain authoritative and are not duplicated by another inactivity timer;
- `abort_grace` bounds settlement after an accepted pause or cancel; a provider that does not settle reports a typed abort-timeout failure;
- closing the owning engine/session generation terminalizes a live download with a typed session-generation-loss failure, cancels its provider, and keeps the task token queryable until the caller explicitly releases it;
- terminal task state is monotonic, so later cooperative cancellation cannot overwrite a generation-loss or timeout failure.

The append-only task failure vocabulary adds `NO_PROGRESS = 9`, `ABORT_TIMEOUT = 10`, and `SESSION_GENERATION_LOST = 11`. ABI minor 42 publishes those values. No function signature, structure layout, event kind, or symbol changes.

## Consequences

Every admitted download attempt reaches a typed terminal result under a bounded policy even when its provider never enters the HTTP path or ignores cooperative control. A caller remains the single owner that releases its task handle. Engine close no longer silently destroys provider-backed download handles, so hosts must continue their existing explicit `task_release`/`close` ownership discipline after reading the terminal result.
