# 0042. Typed synchronous reconnect failure

- Status: Accepted
- Date: 2026-09-28
- Related: ADR 0008 (C ABI versioning), ADR 0025 (session family), ADR 0035 (host-scheduled maintenance)

## Context

`sc_session_reconnect` is synchronous. Its success result reports abandoned request counts, but a provider failure
was returned only as `SC_STATUS_UNSUPPORTED` plus diagnostic text. That discarded the existing per-session
`SessionFailure` classification used by `SC_SESSION_EVENT_COMMAND_FAILED`, and forced Android either to treat every
failure alike or parse redacted English text.

The session failure vocabulary already distinguishes invalid input, authentication refusal, network interruption,
unsupported behavior, expiry, cancellation, and internal failure, but providers collapsed discovery, socket, and
protocol-state errors into `AdapterFailure`. The host needs to distinguish a retryable CM transport failure from a
true adapter invariant failure without rebuilding an engine that may own active downloads and range streams. A
reconnect does not need a new manager or retry policy; it needs to preserve the classification at its direct return
seam and append the one missing family.

## Decision

Append `failure_ordinal` to `sc_session_reconnect_result`. Zero (`SC_SESSION_FAILURE_NONE`) means reconnect
succeeded. Append `SC_SESSION_FAILURE_PROTOCOL_ADAPTER = 8` without renumbering the existing ordinals;
`SessionError::AdapterFailure` maps to it, while `TransportFailure` and `NotConnected` remain `NETWORK`. A
provider reconnect failure is a completed, typed reconnect result, so the function returns `SC_STATUS_OK`, preserves
the abandoned-request disposition, records the same ordinal and bounded diagnostic on that session, and queues the
existing `COMMAND_FAILED` event. ABI misuse or runtime failure still returns an `sc_status` error.

The original 24-byte result prefix remains the minimum accepted `struct_size`; only callers declaring the new
32-byte size receive the appended field. On reconnect failure a 24-byte caller retains the previous non-OK status,
so it cannot mistake zero counts for success. No existing field offset, symbol, or failure ordinal changes. ABI minor
32 becomes 33.

JNI returns the ordinal as the third element of its private reconnect array. Kotlin exposes it as
`SteamSession.Reconnect.failureOrdinal` plus `succeeded`; both use the existing `SessionFailure` object.

## Recovery refinement

A host-requested reconnect is also a new network generation. Before the provider reconnects, it clears only the
runtime health/cooldown of its existing CM candidate plan; configured candidates and their preference order remain
unchanged. This prevents a candidate excluded on the previous Android network from remaining unusable until process
restart, while avoiding a replacement of the process-wide engine that may own active downloads and range streams.

Discovery/socket/heartbeat/logoff/response-timeout failures map to `NETWORK`. Configuration, envelope, typed-message,
and invalid-state failures remain `PROTOCOL_ADAPTER`/`INTERNAL`. Both synchronous maintenance and reconnect calls
hold the owning engine's operation lease until the provider answers, so engine release cannot race a reconnect.

## Consequences

- Android can choose restore/sign-in/network recovery from a typed value without parsing `lastError()`.
- Existing native callers compiled with the 24-byte result keep working and are protected by a canary conformance
  test.
- A failed direct reconnect remains observable both in its immediate result and through the established per-session
  event/diagnostic surface.
- The SDK adds no scheduler, retry loop, manager, or policy.
