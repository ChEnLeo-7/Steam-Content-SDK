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

## Consequences

- Real protobuf payloads cannot be silently treated as synthetic SCMF data.
- A later CDN/data-plane implementation receives one bounded, identity-checked model instead of
  reimplementing envelope, path, and size validation.
- The existing `DepotManifest` and download pipeline are not changed until real compression, checksum,
  and filename semantics are known.
- The intermediate model is structural evidence only; its signature bytes are retained but not
  cryptographically verified, so it does not establish authenticity or real Steam content download
  support.
