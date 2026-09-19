# ADR 0013: Content Control-Plane Boundary

Status: accepted (schema-free orchestration seam only)

## Decision

The first control-plane vertical slice is a deep `sc-services` module behind
`ContentAccessProvider`. The provider owns CM connection/session state, approved Steam schemas,
authentication, PICS/license resolution, Depot Key retrieval, Manifest Request Code retrieval,
Content Directory discovery, CDN authorization, and host network/runtime integration.

`sc-services` validates the requested App/Depot/Manifest identity and the returned
`sc-cdn::DepotAccess` handoff, then exposes a secret-safe `ContentAccessGrant` to the existing CDN
and download data plane. It does not parse or invent Steam protobufs.

## Consequences

- The data plane can be exercised now with synthetic providers without pretending to implement
  live Steam control-plane behavior.
- A future approved SteamKit-informed implementation replaces one provider rather than changing
  download, storage, stream, or binding interfaces.
- Provider errors expose only a bounded stage and typed failure category; credentials, URLs, raw
  responses, and upstream diagnostics remain host-owned.
- The seam does not approve schema inclusion, live networking, account use, or publication.
