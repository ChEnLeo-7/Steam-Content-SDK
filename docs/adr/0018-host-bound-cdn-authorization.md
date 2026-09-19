# ADR 0018: Host-Bound CDN Authorization

Status: accepted (local-development control-plane slice)

## Decision

CDN authorization is represented as a bounded list of records keyed by the sanitized CDN candidate
identifier. Each record contains an optional authorization secret and optional CM-provided expiration
time. A secret is valid only for the candidate whose identifier is recorded beside it; the CDN client
never reuses one candidate's token for another candidate during failover.

The `DepotAccess` interface replaces the single global authorization field with
`candidate_authorizations`. Every candidate must have exactly one record. Public/no-token candidates
use a record with no secret and no expiration. Authenticated records require both a non-empty secret
and a non-zero expiration time.

Reactive authorization refresh remains one-shot per fetch operation. The refresh adapter receives the
failed candidate identifier and must return a record for that same identifier. Proactive expiration
refresh and injected clock policy remain a separate slice.

## Consequences

- Multi-candidate CDN failover is safe against cross-host token reuse.
- CDN request construction remains a small `fetch_manifest`/`fetch_chunk` interface; candidate-token
  indexing and refresh validation stay inside `sc-cdn`.
- `sc-services` requests CDN authorization separately for every eligible host and retains each
  expiration time returned by CM.
- Existing synthetic and public-depot tests must explicitly provide one authorization record per
  candidate.
- This is local-development evidence only; it does not establish live Steam CDN support.
