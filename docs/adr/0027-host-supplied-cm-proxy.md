# 0027. Host-supplied CM proxy for a network that passes no Steam traffic

- Status: Accepted
- Date: 2026-09-23
- Supersedes: nothing
- Related: ADR 0016 (composition root), ADR 0020 (live-development and WallHub integration contract),
  ADR 0024 (host-facing ABI frame), ADR 0025 (session family and SDK-owned bootstrap),
  ADR 0026 (content resolution and download control)

## Context

The Android product exists because its network does not pass Steam traffic directly. That is not an
assumption any more: with the SDK's own conformance instrumentation on the device, a TCP connect to
four public Steam CM datacenters - `tyo3`, `hkg1`, `sgp1`, `lax1` from the public CM list - failed at
the socket on both the Steam3 CM ports (27017) and 443. The platform's working route is its own
loopback HTTP `CONNECT` bridge, which terminates TLS with a WallHub-owned root and re-originates the
connection through its DoH/no-SNI dialer.

The SDK could already be handed a candidate endpoint, and that correctly skips directory discovery.
A candidate is not a path, however, so on this network the SDK could reach the point of a logon
attempt and never complete a session. Everything after the CM connection - PICS, Depot Keys,
`GetManifestRequestCode`, `GetCDNAuthToken`, `GetServersForSteamPipe` - rides that same CM
connection, so no amount of CDN proxy support substitutes for a working CM route.

## Decision

The host may supply **one optional HTTP proxy for the CM transport**, with an optional
`Proxy-Authorization` value taken from the host's own secure store.

- `sc_protocol::ProxyEndpoint` is the whole description: host, port, and an optional authorization.
  It is validated on construction (control bytes, whitespace, and URL delimiters are rejected), and
  its `Debug` renders the authorization as `[REDACTED]`.
- The TLS and WebSocket CM transports connect to the proxy instead of the origin and send exactly one
  `CONNECT` naming the CM authority. TLS then runs end to end to the origin, so certificate
  verification, SNI, the WebSocket upgrade, and the pinned root store are all unchanged. A plaintext
  Steam3 transport is untouched by this decision; a proxy for it would be its own additive slice.
- A proxy that refuses the tunnel or answers an unusable head is reported as a proxy failure **before
  any TLS record is written**, and during discovery it maps to `RequiresCallerAction` rather than to a
  protocol error: the operator can fix the endpoint or drop it.
- `SessionBootstrap.cm_proxy` carries the endpoint into both the CM channel and the directory fetch,
  because a route that exists only because the origin is unreachable is the route discovery has to use
  too.
- The engine settings struct gains an appended group - `cm_proxy`, `cm_proxy_length`,
  `cm_proxy_authorization`, `cm_proxy_authorization_length` - read only when the caller's declared
  `struct_size` covers it. A caller compiled against the earlier layout keeps every field it knew
  about. The ABI minor becomes 4.

Secret boundary, unchanged from ADR 0020: the authorization is written to exactly one request header.
It is never logged, never echoed in a status, error, or diagnostic, never accepted as a command-line
argument in the harness (the harness reads it with terminal echo disabled), and never written into a
durable artifact. A caller that supplies an authorization without an endpoint is rejected as an
argument error rather than silently ignored.

## Consequences

- A host that owns the only working path to Steam can now hand the SDK that path without the SDK
  learning, guessing, or logging the endpoint or its credential. The endpoint stays the host's
  business; the SDK only ever sees "connect here and name this authority".
- The Android adapter's route work becomes a supply-side problem: the platform already knows a working
  CM endpoint and already owns a loopback bridge, so it passes both and appends its own root to the
  trust bundle it already assembles.
- The SDK still never reads proxy environment variables and never guesses an endpoint.
- `ProxyEndpoint` is re-exported from `sc-content`, so a Rust host uses the same vocabulary as the C
  and Kotlin bindings.
- A CDN proxy and a CM proxy can be the same endpoint or different ones; they remain two independent
  inputs because a host may accelerate one and not the other.

## Evidence Required

1. Unit tests in `sc-protocol` (done): endpoint validation, header-injection rejection, request bytes,
   status classification, a refused tunnel, and a full TLS session through a loopback `CONNECT` proxy
   that asserts the authority and the authorization it received.
2. A `sc-content` test (done): the bootstrap's proxy is optional, the failure is typed, and neither its
   `Debug` rendering nor any failure reason carries the authorization.
3. C ABI conformance (done): layout offsets for the appended group and a runtime check that an
   authorization without an endpoint is `SC_STATUS_INVALID_ARGUMENT`.
4. Live device evidence: a real CM route supplied by the Android platform is the remaining input. The
   device instrumentation already takes `-e cmCandidate host:port`, and the platform supplies the
   equivalent from its own accelerated route once the Android adapter lands.
