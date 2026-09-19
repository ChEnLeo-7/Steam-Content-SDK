# ADR 0004: Transport Stack

Status: accepted for the local evaluation slice; live/release transport remains open

## Decision

The core keeps transport ownership behind injectable channel boundaries. The repository now includes
a Tokio TLS-over-TCP adapter for local evaluation. Its public configuration path requires a non-empty
caller-provided root store, uses rustls safe protocol versions and the ring provider, validates the
endpoint server name, bounds handshake/read/write operations, and discards the physical channel when
an operation is cancelled or fails. It never installs a permissive verifier or falls back to
plaintext.

The complete rustls client-config constructor remains internal because arbitrary caller-owned
verifiers cannot be inspected for secure behavior. The repository also includes a direct HTTP/1.1
WSS adapter over that TLS channel. It generates a fresh cryptographic WebSocket nonce and mask for
each operation, validates the `101`, `Upgrade`, `Connection`, and `Sec-WebSocket-Accept` response
fields, bounds the response headers and frame/message buffers, handles Ping/Pong/Close, and maps each
binary WebSocket message to the existing bounded CM envelope boundary. Cancellation or protocol
failure discards the physical connection; TLS failures never cause plaintext fallback.

System trust-store integration, proxy policy, platform-specific DNS, and live Steam endpoint
validation remain deferred. The adapter's loopback tests prove only synthetic encrypted transport,
HTTP upgrade, masking, control-frame, and CM-envelope behavior; they do not establish Steam CM or
release support.
