# ADR 0017: Package License Entitlement Gate

Status: accepted (local-development control-plane slice)

## Decision

Content access requests carry an explicit `PackageId` entitlement identity. The async Rust-owned
control-plane provider requests the authenticated account's license list before requesting Depot Key,
Manifest Request Code, Content Directory, or CDN authorization material. A grant is allowed to
continue only when the returned, successful `CMsgClientLicenseList` contains the requested package.

`ClientGetLicenses` remains an empty-body legacy EMsg request (`728`). `ClientLicenseList` is decoded
as its protobuf response (`780`). Package records are bounded, zero-package records are rejected, and
duplicate package IDs are normalized deterministically. Access tokens remain redacted at formatting
boundaries.

The license list is not treated as an App-to-Package mapping. App ownership, package metadata, PICS
entitlement interpretation, and complete account services require additional typed evidence before
they can authorize a content request.

## Consequences

- The content provider cannot request sensitive content material without an explicit entitlement
  identity and matching account license.
- Callers that do not yet know the granting package receive a typed `License`-stage validation
  failure instead of an ambiguous Depot/CDN failure.
- The existing synthetic provider seam remains usable when tests supply a package identity; live Steam
  authorization and App-to-Package resolution remain separate evidence gates.
- `PackageId` and the entitlement-bearing request shape are public Rust API decisions and must remain
  covered by bounded unit and loopback wire tests.
