# 0035. Host-scheduled session maintenance and drain over the ABI

- Status: Accepted
- Date: 2026-09-27
- Supersedes: nothing
- Related: ADR 0020 (live-development contract), ADR 0024 (host-facing ABI frame), ADR 0025 (session
  family and bootstrap)

## Context

ADR 0025 section 4 deliberately keeps session scheduling host-owned: "`maintain` and `reconnect` exist in
the provider contract and are exposed as operations, but scheduling them stays host-owned (a host has the
lifecycle and the timer). The SDK does not run its own background loop."

The provider contract really does carry them - `Session::maintain`, `Session::pump`, and `Session::reconnect`
(`crates/sc-content/src/lib.rs:1716`, `:1733`, `:1760`) over `AccountSessionProvider::maintain`, `::pump`,
and `::reconnect` (`crates/sc-content/src/account_session.rs:3796`, `:3853`, `:3942`) - and the session
capability mask even advertises them: `session_capability::RECONNECT` and `session_capability::MAINTENANCE`
(`crates/sc-content-ffi/src/session.rs:30`, `:32`) are mapped from the provider's own report
(`:225-244`), and the account provider reports both `available: true`
(`crates/sc-content/src/account_session.rs:4105-4115`).

What the C ABI never gained was a call. Its whole session surface is `sc_session_create`,
`sc_session_get_capabilities`, `sc_session_get_state`, `sc_session_account_id`, `sc_session_poll_event`,
`sc_session_get_challenge`, `sc_session_challenge_text`, `sc_session_begin_anonymous_logon`,
`sc_session_begin_account_logon`, `sc_session_respond_to_challenge`, `sc_session_restore`,
`sc_session_refresh_token`, `sc_session_logout`, `sc_session_last_error`, and `sc_session_release`. A host
that negotiates honestly - read the mask, act only on what it says - is therefore told maintenance and
reconnect are available and has nothing to call.

The device paid for that gap. Every heartbeat send lives behind `maintain`
(`account_session.rs:3830`); `AsyncCmClient::poll_heartbeat` closes a timed-out link and returns
`HeartbeatTimedOut` (`crates/sc-protocol/src/async_client.rs:1228-1240`) but has no production caller at all,
so the 30 s / 90 s default policy (`async_client.rs:606-619`) was never exercised. A connection the peer
closed was only visible to a host-driven read, and neither the read path nor `pump` moved the session state -
`pump`'s error branch said so explicitly ("a passive drain that flipped it to `Disconnected` made the next
probe refuse before it sent anything"), and `maintain`'s timeout branch returned
`SessionMaintenance::TimedOut` while `state()` still read `Authenticated`
(`account_session.rs:3835-3838`, pinned by the test at `crates/sc-content/src/lib.rs:3678-3682`).

The recorded reading: `phase_signed_in` at `09:30:23.703`, the last successful Workshop read at
`09:31:52.799`, the first `temporarily_unavailable` at `09:31:55.494`, 28 refusals after it, and **no**
session-state line anywhere in between. Every later read failed until the process was restarted - 92 seconds
of working connection, then a session that lied about being connected (progress.md section CD5v and the
Android repository's `docs/development-log.md`, entry 2026-09-27 (14)).

## Decision

Make the advertisement true, and make a dead link say so.

- The family gains three calls, all additive:
  - `sc_session_maintain(session, auto_reconnect, out)` performs one host-scheduled maintenance step. A
    non-zero `auto_reconnect` opts in to rebuilding the session from the retained token after a timeout; zero
    reports the timeout instead. It is the heartbeat's only driver and the recovery's entry point.
  - `sc_session_pump(session, out)` drains whatever the peer already sent, without sending anything. An idle
    link reports `SC_SESSION_PUMP_IDLE` and is left untouched.
  - `sc_session_reconnect(session, out)` re-establishes the session from the retained token and reports what
    the reconnect abandoned. Nothing is re-sent automatically.
- Each call writes a new versioned output struct: `sc_session_maintenance_result` (32 bytes),
  `sc_session_pump_result` (16), `sc_session_reconnect_result` (24). The `_result` suffix is not decoration:
  a C `typedef` and a function share one identifier namespace, so the natural struct names would collide
  with `sc_session_pump` and `sc_session_reconnect` themselves - the compiler caught exactly that. The
  ordinals are appended, never renumbered:
  `SC_SESSION_MAINTENANCE_{IDLE,HEARTBEAT_SENT,TIMED_OUT,RECONNECTED,SESSION_ENDED}` and
  `SC_SESSION_PUMP_{IDLE,READ}`.
- The core publishes the loss rather than hiding it:
  - `pump` transitions to `Disconnected` when the read failed **because the link is gone**, tested with
    `AsyncCmClient::is_connected` after the failed read. A read that fails on a live link (a decode or
    framing error) is still reported without a state change, which preserves the behaviour the old comment
    was protecting.
  - `maintain` transitions to `Disconnected` on a heartbeat timeout and on a heartbeat that could not be
    written. A host that did not opt in to reconnection still learns the connection is gone; a host that did
    still gets the reconnect.
- ABI minor 27 -> 28. Three new symbols and three new structs; no earlier signature, struct offset, or
  ordinal changed, so an existing caller is unaffected.
- The Kotlin binding and the JNI bridge expose the same three calls, because the product that needs them is
  the Android host (`bindings/kotlin/.../SteamContent.kt`, `bindings/android/src/main/c/sc_content_jni.c`).

## Consequences

- A host can now act on the capability mask it was already reading: keep an established connection alive
  through a long data-plane phase, notice a connection the peer closed, and rebuild one without restarting
  the process.
- A Workshop read that answers `temporarily_unavailable` no longer leaves a session claiming `Authenticated`
  forever. A host that pumps or maintains receives `STATE_CHANGED(Disconnected)` and can decide between
  reconnecting and re-authenticating.
- Nothing about ADR 0025 section 4 changes: the SDK still runs no background loop, the schedule is still the
  host's, and a host that never calls `maintain` still leaves an idle connection to be closed by the peer.
  The difference is that the host now *can* call it.
- Verification status: **verified on the device** (2026-09-27, AAR `0.1.59` with application `5c793f2` and then
  `bfb699c`). With the host driving `maintain`/`pump` on a 20 s schedule an idle connection stayed alive
  **4 m 08 s** against the ~89-92 s it died at before and kept serving reads throughout; in a later 23-minute
  run it survived three separate deaths, each published rather than hidden behind `Authenticated` and each
  recovered automatically - twice by `reconnect` and once by the host's restore path after a rebuild the service
  refused with `protocol adapter failed`. No recovery needed a process restart. An outage still costs a short
  window of failed reads until the next tick, which is the honest cost of a host-owned schedule. See progress.md
  section CD5w for the readings.
