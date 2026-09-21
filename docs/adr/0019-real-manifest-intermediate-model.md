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

## Amendment: compression is what separates this model from the download model

The intermediate model records identity, checksum, offsets and sizes, and deliberately no compression: its
own chunk type says compression semantics stay explicit until the live data-plane format is established. The
download model (`sc_types::ManifestChunk`) requires a compression value, so a real manifest cannot be fed to
the download engine or the stream path from this model alone - not because the field is hard to carry, but
because nothing observed so far says what its values mean.

That separation is now handled rather than papered over. The fetch-and-verify path takes
`ExpectedChunk { id, compressed_size, checksum }` - the fields a CDN request and a checksum comparison
actually use - so it never depends on metadata it does not consume, and the probe drives it directly from a
parsed manifest. The engine path, whose decoding does need compression, stays on the download model, which
SCMF manifests populate today.

Unifying them needs one piece of evidence: a live manifest observed with its compression field set, together
with what the reference does with each value. Until then, mapping a real manifest into the download model
would be an assumption, and this ADR records that it is not made.

## Amendment: chunks self-describe their compression, and the checksum is over decompressed bytes

Three facts a live manifest and the pinned reference settled, which together close the question this ADR
left open about compression.

A depot chunk arrives **encrypted**, with the same scheme as an encrypted filename: the first sixteen bytes
are an ECB-encrypted IV and the remainder is CBC/PKCS7 (`DepotChunk.Process` at SteamKit2
`9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4`).

**Compression is not in the manifest at all.** After decryption the reference reads the payload's first four
bytes - `VSZa` for Zstandard, `VZa` for LZMA, `PK\x03\x04` for PKZIP - and refuses anything else. So the
intermediate model needs no compression field: a chunk states its own compression, which is why the earlier
amendment's "wait for compression semantics" is answered by the payload rather than by the manifest.

The metadata's disk-size sums are **advisory, not invariants.** A live manifest that the reference
downloads end to end disagrees with the per-chunk totals this model computes, and the reference itself only
records those fields and never validates them, so a differing sum no longer rejects a manifest; the values
remain in the metadata the validated model exposes.

The manifest's chunk `crc` field is **not a CRC-32**: the reference hashes the *decompressed* payload with
Steam's Adler-32 variant and compares that. Verifying a chunk therefore means decrypt, decompress, hash -
three steps, and a comparison over the bytes as fetched is simply the wrong question. Until this SDK wires
decompression into that path, the probe reports fetched chunks as missing rather than as matched or
mismatched, and its `chunk_checksum_verified` field says so.

## Consequences

- Real protobuf payloads cannot be silently treated as synthetic SCMF data.
- A later CDN/data-plane implementation receives one bounded, identity-checked model instead of
  reimplementing envelope, path, and size validation.
- The existing `DepotManifest` and download pipeline are not changed until real compression, checksum,
  and filename semantics are known.
- The intermediate model is structural evidence only; its signature bytes are retained but not
  cryptographically verified, so it does not establish authenticity or real Steam content download
  support.
