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
unsupported behavior, expiry, cancellation, and internal failure, but it collapsed `AdapterFailure` and
`NotConnected` into `NETWORK`. The product needs the distinction: a disconnected route may reconnect in place,
while a protocol-adapter failure selects a full engine/session rebuild. A reconnect does not need a new manager or
retry policy; it needs to preserve the classification at its direct return seam and append the one missing family.

## Decision

Append `failure_ordinal` to `sc_session_reconnect_result`. Zero (`SC_SESSION_FAILURE_NONE`) means reconnect
succeeded. Append `SC_SESSION_FAILURE_PROTOCOL_ADAPTER = 8` without renumbering the existing ordinals;
`SessionError::AdapterFailure` maps to it, while `SessionError::NotConnected` remains `NETWORK`. A provider
reconnect failure is a completed, typed reconnect result, so the function returns `SC_STATUS_OK`, writes zero
request counts, records the same ordinal and bounded diagnostic on that session, and queues the existing
`COMMAND_FAILED` event. ABI misuse or runtime failure still returns an `sc_status` error.

The original 24-byte result prefix remains the minimum accepted `struct_size`; only callers declaring the new
32-byte size receive the appended field. No existing field offset, symbol, status, or failure ordinal changes. ABI
minor 32 becomes 33.

JNI returns the ordinal as the third element of its private reconnect array. Kotlin exposes it as
`SteamSession.Reconnect.failureOrdinal` plus `succeeded`; both use the existing `SessionFailure` object.

## Consequences

- Android can choose restore/sign-in/network recovery from a typed value without parsing `lastError()`.
- Existing native callers compiled with the 24-byte result keep working and are protected by a canary conformance
  test.
- A failed direct reconnect remains observable both in its immediate result and through the established per-session
  event/diagnostic surface.
- The SDK adds no scheduler, retry loop, manager, or policy.
