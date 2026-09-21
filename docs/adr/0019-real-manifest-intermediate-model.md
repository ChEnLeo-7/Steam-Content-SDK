# ADR 0019: Real Manifest Intermediate Model

Status: accepted (local-development data-plane slice)

## Decision

The known protobuf sections of a Steam Manifest are decoded under a conservative owned-memory
preflight and validated into a separate
`StructurallyValidatedContentManifest` model before they can become the existing `DepotManifest`. The
validator requires the control-plane App/Depot/Manifest identity, a non-empty bounded signature
section, safe relative filenames, portable path-collision rejection, 20-byte chunk SHA identities,
complete chunk fields, contiguous file layout, bounded aggregate sizes, and matching optional metadata
totals/unique-chunk counts.

The model retains the real chunk `crc` and compressed/original sizes without assigning them to the
existing synthetic SCMF `ChunkCompression` or Adler-32 fields. The current raw envelope markers and
little-endian section lengths are now parsed with strict bounds before entering this model. Encrypted
filenames and link targets are rejected until their handling is independently established. Clear-text
non-ASCII filenames are also conservatively rejected until portable Unicode normalization and
case-folding behavior is specified. CDN ZIP extraction, signature algorithm/key policy and verification,
filename decryption, compression semantics, and CRC interpretation remain outside this slice.

## Amendment: encrypted filenames and signature policy

Two questions this ADR left open were decided while wiring the manifest data plane.

**Encrypted filenames have an established handling.** The scheme was read from the pinned reference
(`DepotManifest.DecryptFilenames` at SteamKit2 `9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4`) and
independently implemented: Base64-decoded ciphertext, AES-256 with the 32-byte Depot key, the first
block decrypted in ECB with no padding to recover the IV, the remainder in CBC with PKCS#7 under that
IV, one trailing NUL dropped, and the alternate separator normalised. `sc_depot::decrypt_manifest_filename`
implements it with synthetic fixtures. The decoder will therefore accept an optional Depot key and
decrypt names **before** `RelativePath::new` validates them, so exactly one validated path constructor
remains in the model; without a key the previous rejection is unchanged.

**Signatures are recorded, not verified.** The owner decided that a real Manifest's signature section is
parsed and its length recorded, but never treated as a trust decision. This matches the reference, which
parses the section and contains no verification path at all. Verification is not silently skipped: it is
recorded here and in the release-gate list as a known limitation, so the choice is explicit.

Exactly what the model records is the section's presence and its byte length, reported as
`signature_bytes` on a parsed manifest, and its bytes are retained unchanged; no algorithm identifier,
key, trust anchor or validity decision is read from it. Nothing in the workspace may present a manifest
as authentic on that basis. Changing this decision requires an owner decision recorded as an amendment
to this ADR, a reviewed algorithm and key policy with exact provenance, and conformance evidence; it is
therefore a release gate and not a local implementation choice.

## Consequences

- Real protobuf payloads cannot be silently treated as synthetic SCMF data.
- A later CDN/data-plane implementation receives one bounded, identity-checked model instead of
  reimplementing envelope, path, and size validation.
- The existing `DepotManifest` and download pipeline are not changed until real compression, checksum,
  and filename semantics are known.
- The intermediate model is structural evidence only; its signature bytes are retained but not
  cryptographically verified, so it does not establish authenticity or real Steam content download
  support.
