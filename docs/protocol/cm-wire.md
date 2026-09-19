# CM Wire Boundary

This document records the first schema-free Steam CM protocol slice. It is an independently written
Rust implementation of byte boundaries and validation rules, not copied SteamKit2 code or generated
protobuf output.

## Reference Boundary

Behavior was checked against the pinned SteamKit2 source snapshot:

- Repository: `https://github.com/SteamRE/SteamKit`
- Commit: `9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4`
- Relevant behavioral references:
  - `SteamKit2/SteamKit2/Networking/Steam3/TcpConnection.cs`
  - `SteamKit2/SteamKit2/Base/Generated/SteamLanguageInternal.cs`
  - `SteamKit2/SteamKit2/Base/PacketBase.cs`
  - `SteamKit2/SteamKit2/Steam/CMClient.cs`
  - `Resources/SteamLanguage/header.steamd`

The reference is used for wire shape and message-routing behavior only. No source file, generated
type, capture, credential, token, or proprietary fixture from that repository is included here.

## Implemented Boundary

- TCP envelope: little-endian `u32` payload length, little-endian `VT01` magic, then payload.
- Raw EMsg normalization with the high-bit protobuf marker separated from the message number.
- Basic legacy header: EMsg plus target/source 64-bit Job IDs.
- Extended legacy client header: fixed 36-byte layout with version, canary, Steam ID, and session ID.
- Protobuf message envelope: flagged EMsg, signed header length, opaque common-header bytes, body.
- Bounded common-header protobuf scanning for routing fields, session ID, Steam ID, result, and job IDs.
- Wire Job ID sentinel `u64::MAX`, kept separate from local request ID semantics.
- Host-owned TCP channel seam that delegates socket/DNS/TLS/runtime work while retaining bounded
  envelope framing in the core.
- Optional Tokio TLS-over-TCP adapter with caller-supplied rustls trust configuration. The public
  convenience constructor requires a non-empty explicit root store, validates the endpoint server
  name, bounds the handshake and I/O operations, and discards the channel on cancellation or
  failure. This is a local adapter slice, not a live Steam CM claim.
- Bounded WebSocket frame encoding/decoding with masking, fragmentation, continuation sequencing,
  control-frame validation, explicit frame/message limits, and a per-input-push decoded-frame
  bound.
- Direct Tokio WSS adapter over the verified TLS channel with a fresh cryptographic upgrade nonce,
  strict bounded HTTP/1.1 `101` validation, fresh client masks, Ping/Pong/Close handling, buffered
  post-upgrade frame handling, and binary-message mapping to the existing CM envelope boundary.
- Deterministic CM candidate validation/health ordering, wire Job correlation, and connection
  heartbeat body encoding/decoding.
- Fixed credential-free `GetCMList` request metadata and bounded JSON response parsing that validates
  result status, separates TCP and WSS candidates, rejects malformed endpoint strings, deduplicates
  entries, and feeds the existing discovery plan.
- Direct bounded Directory HTTP/1.1 execution over the explicit-root TLS channel. It accepts only a
  status-200 response with one bounded `Content-Length`, rejects redirect/chunked/truncated/oversized
  responses, and has a monotonic success TTL, failure backoff, and invalidation state.
- Bounded asynchronous connection failover over caller-provided candidates. Connection refusal,
  resolution, timeout, reset, and caller-action failures are classified without retaining raw
  endpoint diagnostics. Physical connection success does not imply CM protocol validation.
- Synthetic `SCRP` replay log, message router, and replay driver with bounded records and no
  endpoint, timestamp, or secret fields.
- Host-owned WebSocket CM link for injected transports, alongside the direct WSS adapter for callers
  that select the built-in Tokio/rustls path.
- Fragmentation, malformed length, bad magic, unknown protobuf field, and header corruption tests.
- Loopback TLS tests for explicit-root success, encrypted I/O, fragmented envelope reuse, rejected
  certificates/hostnames, handshake timeout, and redacted configuration diagnostics.
- Loopback WSS tests for HTTP upgrade verification, an upgrade response followed immediately by
  frames, Ping/Pong, client masking, binary CM messages, and graceful shutdown.
- Direct-channel error tests prove malformed or masked server input discards the physical connection,
  peer Close clears pending data and stops same-batch delivery, and oversized read buffers are
  rejected before allocation.
- Async cancellation and teardown tests for pending request cleanup, receive/heartbeat/shutdown
  cancellation, partial-envelope EOF, and invalid channel read lengths.

The protobuf body is deliberately opaque. Generated Steam message schemas remain blocked by the
schema provenance policy in ADR 0005. Proxy/system trust-store integration, candidate-level cooldown,
CM protocol probing, and controlled live evidence remain outside this boundary; no live connection is
claimed by this crate.
