# ADR 0015: CM Candidate Failover

Status: accepted for local development

## Decision

The asynchronous typed CM client may connect through a caller-provided `CmDiscovery` candidate list.
This slice owns bounded selection and physical connection failover. A later local slice added the
fixed public Steam `GetCMList` request description and a bounded, schema-independent JSON response
parser that validates result status, separates TCP/WSS candidates, rejects malformed endpoints, and
deduplicates entries before constructing `CmDiscovery`. A direct HTTP/1.1 executor now runs over the
existing explicit-root TLS channel, requires status 200 and a bounded `Content-Length`, rejects
redirects/chunked responses, and never falls back to plaintext. Monotonic refresh state provides a
success TTL, bounded exponential failure backoff, and explicit invalidation. The host still supplies
trust roots and proxy/platform network policy. CM protocol probing and request replay remain
unimplemented.

Each pass is bounded by `DiscoveryConnectPolicy`:

- `max_attempts` is positive and cannot exceed the repository candidate bound;
- `overall_timeout` is non-zero and covers all candidates in the pass;
- candidates are cloned before any `await`, so the discovery plan is not borrowed across an operation.

The client rejects the operation while already connected or while requests are pending. The caller
must explicitly close the client before starting a new discovery pass. This prevents implicit loss of
physical-connection state and avoids replaying requests across connections.

Transient connection failures such as timeout, name-resolution failure, refusal, and reset are recorded
against the candidate and may try the next candidate. Unsupported transport, invalid TLS server name,
certificate rejection, and other caller-action/configuration failures stop the pass. Cancellation does
not record a candidate failure; the async link closes the physical channel through its operation guard.

TLS failures never cause an implicit plaintext fallback. A successful physical connection resets the
candidate health but does not prove CM protocol compatibility or authentication.

## Consequences

- Local tests can exercise deterministic candidate failover without DNS, Steam endpoints, or live
  credentials.
- Candidate health is a selection signal, not persistent backoff or a trusted discovery source.
- System trust-store/proxy integration, candidate-level cooldown, protocol probing, controlled live
  evidence, and login retry policy remain later session/protocol work.
- The local-development track can use this API without waiting for release legal, license, or
  vulnerability review. Release and support claims remain separate gates.
