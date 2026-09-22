# ADR 0025: Session Family And SDK-Owned Bootstrap

Status: accepted (bootstrap landed and live-verified; the ABI commands land next)

## Context

ADR 0024 frames the host-facing ABI and reserves a `SESSION` capability bit for the session family. ADR 0023
makes session the first family because every authenticated capability depends on it.

Two things had to be true before a session command could be exposed. First, the host must not assemble Steam
protocol wiring: Stage 6's exit gate says Android and Webview "configure platform hooks but do not construct
protocol, service, CDN, download, or stream internals", yet `ContentEngineOptions::with_account_session` takes a
channel, a client configuration, a discovery plan, and a connect policy - all of which the CLI harness was
building by hand. Second, the session surface must be reachable without generics, because a C ABI cannot carry
`C: AsyncCmChannel`.

The Android product's own session surface, which this family must eventually replace, is
`SteamSessionRepository` (`session: StateFlow<SteamSessionState>`, `restorePersistedSession`, `login`,
`submitSteamGuardCode`, `useManualSteamGuardFallback`, `logout`) plus the credential and challenge handling
around it; kSteam itself is patched for the auth flow.

## Decision

### 1. The SDK owns bootstrap; the host owns trust, timeouts, and scheduling

`SessionBootstrap` carries only host-owned inputs: a PEM trust bundle, a transport preference, the Steam client
protocol version, the connect attempt count, and bounded connect/handshake/read/write timeouts. `prepare()`
fetches the CM directory over HTTPS with the supplied roots, turns it into a discovery plan for the chosen
transport, and builds the channel. `ContentEngineOptions::{with_anonymous_session_from_bootstrap,
with_account_session_from_bootstrap}` consume that and install the provider. The host never names a candidate,
a host name, a port, or a channel type.

The first live reading of this module produced a real correction, recorded here because the mistake is
instructive: the TCP transport was initially built as TLS-over-TCP, and the live logon failed with a channel
adapter failure. Steam's TCP transport is plaintext framing whose payload the Steam3 exchange encrypts; TLS is
used by the directory fetch and by the WebSocket transport. The transport enum is now `Steam3 | WebSocket`, and
the integration test is what caught it - a documentation-only design would have shipped the wrong assumption.

`Box<dyn AsyncCmChannel>` is what makes a non-generic composition root possible; `sc-protocol` forwards the
channel boundary through a boxed adapter for that reason.

The ABI reaches that bootstrap through `sc_engine_create_with_settings`: a versioned settings struct carries the
event capacity, the trust bundle, the session mode, the transport, and the timeouts, and the library fills every
zero field with its own default. A non-zero session mode therefore performs bounded network work during
creation, which the settings documentation states so a host keeps it off a UI thread. The bootstrap runs on the
library's own runtime and the caller waits on a channel rather than blocking that runtime, so creation is also
safe when a host calls it from inside its own async context - a first attempt using `block_on` panicked exactly
there, which the live run caught.

### 2. Session commands, capability-gated

The family lands as additive ABI on the frame: a `session` handle owned by an engine, plus

- `sc_session_create(engine, *mut session)` - `SC_STATUS_UNSUPPORTED` when the engine has no session provider,
  so a host negotiates with the `SESSION` capability bit rather than guessing;
- a typed capability report per operation (state, events, anonymous login, account login, challenge response,
  restore, logout, maintenance, reconnect), because "a session exists" does not mean "every operation is
  available";
- typed state (`Disconnected | Connecting | Connected | Authenticating | Authenticated | Reconnecting |
  Closed`);
- session events (`state_changed`, `heartbeat`, `authentication_challenge`, `pending_failed`, `logged_out`)
  through a dedicated poll, with the challenge payload read from the session handle as the frame requires;
- logon entry points (`begin_account_logon`, `begin_anonymous_logon`), `respond_to_challenge`, `restore`,
  `logout`, and `release`.

`SESSION` is set only when a provider is installed, and the per-operation report still gates each call, so a
host cannot infer an ability from a bit alone.

### 3. Credentials exist only inside one operation

The host supplies the account password as a byte span to the logon entry point. The SDK copies it once into the
bounded operation that needs it and drops it there. It is never returned, logged, persisted, placed in an event,
or embedded in a diagnostic, and the same rule covers a Guard answer. Restore material is a host-retained
opaque blob: the host exports it after a successful logon and passes it back to `restore`, so Android Keystore,
Windows Credential Manager, and Linux Secret Service stay host implementations, as ADR 0024 decided. A
diagnostic test drives a failing logon with a distinctive password and asserts the message carries none of it.

### 4. What is deliberately not in this family

`maintain` and `reconnect` exist in the provider contract and are exposed as operations, but scheduling them
stays host-owned (a host has the lifecycle and the timer). The SDK does not run its own background loop.

## Consequences

- The harness gains a credential-free `bootstrap-anonymous` mode that exercises the SDK-owned path, so the
  composition root is covered by a live reading on every run rather than by a unit test only.
- The Android adapter work for session becomes: supply the system trust bundle, call the logon entry point from
  the app's credential UI, forward the challenge to its Guard prompt, and store the restore blob in its
  Keystore - no protocol, channel, or discovery code.
- `sc-content` now enables `sc-protocol`'s `tls` feature; the supply-chain inventory and the ABI conformance
  checks are the gates that confirm the dependency change is declared.
- Both halves of this ADR are now landed: the bootstrap is live-verified, and the ABI commands exist with
  conformance at the C layout, C runtime, Rust unit, Kotlin binding, and device levels. What remains before the
  family is *live on Android* is a real account logon with a Guard challenge through the ABI, which needs the
  engine-settings entry point that supplies host trust and a session mode, and then the Android adapter.

## Evidence Required

1. `bootstrap-anonymous` reaches `Authenticated` with only host trust, transport, and timeouts supplied
   (credential-free, safe to record).
2. Account logon through the ABI with a Guard challenge, the operator entering both locally; then
   `restore` on a fresh process without a password; then `logout`.
3. The Android device program asserts the `SESSION` capability bit and a session handle's lifecycle once a
   provider is installed on that platform.
