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

## Amendment: the entitlement evidence for the content data plane

Two facts observed while building the W2 data plane supersede the paragraph above.

`ClientGetLicenses` is not a request this session can make: the EMsg does not exist at the pinned
schema commit, and no `CMsgClientLicenseList` was ever pushed to this session in the live rounds, so
the App-to-Package link cannot be derived from a reviewed route today. The fabricated request path and
the absent message id were removed from the workspace instead of being left as an implied capability.

The decision for the content data plane is explicit: the **per-depot granted Depot decryption key,
together with the host-bound CDN authorization token for that depot**, is the operative authorization
evidence. A Package link is not required to request or verify a depot's manifest or its chunks, and the
live depot-key probe was granted for depots 431961 and 431966 only for an account that owns the App,
which is what this decision rests on. The Package gate above still applies to a caller that supplies a
package identity; it is simply not on the path the data plane takes.

Reopening the App-to-Package question needs a route inside the reviewed schema closure or an owner
decision, and a license list remains evidence only when it is actually supplied by the account.

## Consequences

- The content provider cannot request sensitive content material without an explicit entitlement
  identity and matching account license.
- Callers that do not yet know the granting package receive a typed `License`-stage validation
  failure instead of an ambiguous Depot/CDN failure.
- The existing synthetic provider seam remains usable when tests supply a package identity; live Steam
  authorization and App-to-Package resolution remain separate evidence gates.
- `PackageId` and the entitlement-bearing request shape are public Rust API decisions and must remain
  covered by bounded unit and loopback wire tests.
