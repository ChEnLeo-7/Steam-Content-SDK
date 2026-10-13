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
- by default, closing the owning engine retains the legacy ABI ownership rule and retires its task tokens;
- a binding that needs to observe generation loss after engine close explicitly calls the append-only `sc_engine_set_task_retention` with `SC_ENGINE_TASK_RETENTION_AFTER_CLOSE`; opted-in live downloads are fenced as a typed session-generation-loss failure **before** runtime cancellation begins and remain queryable until explicitly released;
- a pause observed by the watchdog arms `abort_grace`, but resume before provider settlement disarms that deadline and returns the same run to normal monitoring;
- terminal task state is monotonic, so later cooperative cancellation cannot overwrite a generation-loss or timeout failure.

The append-only task failure vocabulary added `NO_PROGRESS = 9`, `ABORT_TIMEOUT = 10`, and `SESSION_GENERATION_LOST = 11` in ABI minor 42. ABI minor 43 adds the task-retention flag and `sc_engine_set_task_retention` symbol without changing an existing signature or structure layout.

## Consequences

Every admitted download attempt reaches a typed terminal result under a bounded policy even when its provider never enters the HTTP path or ignores cooperative control. A caller remains the single owner that releases its task handle. Engine close no longer silently destroys provider-backed download handles, so hosts must continue their existing explicit `task_release`/`close` ownership discipline after reading the terminal result.
