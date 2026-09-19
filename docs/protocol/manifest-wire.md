# Steam Manifest Wire Boundary

This document records the independently implemented boundary for the current raw protobuf Steam
Manifest stream. It is based on the public SteamKit behavior reference at the exact snapshot below;
no implementation source, generated type, capture, credential, signed URL, or proprietary fixture is
copied into this repository.

## Reference

- Repository: `https://github.com/SteamRE/SteamKit`
- Commit: `84c990c3982eedb5abd733116b987c9870a0dccb`
- Relevant file: `SteamKit2/SteamKit2/Types/DepotManifest.cs`
- Schema input: the individually locked `steam/content_manifest.proto` at the commit in
  `tools/schema/schema-lock.json`

Independent public implementations were consulted as behavioral corroboration only. They are not
implementation inputs or sources for generated output.

## Raw Stream

The raw current protobuf stream is little-endian and has three marker-identified sections followed by
an end marker. Public readers dispatch by marker; callers must not rely on section order:

```text
u32le  payload marker       0x71F617D0
u32le  payload byte length
bytes  ContentManifestPayload protobuf

u32le  metadata marker      0x1F4812BE
u32le  metadata byte length
bytes  ContentManifestMetadata protobuf

u32le  signature marker     0x1B81B817
u32le  signature byte length
bytes  ContentManifestSignature protobuf

u32le  end marker           0x32C415AB
```

The section lengths are fixed-width little-endian `u32` values, not protobuf varints. The reader
dispatches by marker, rejects duplicate or unknown sections, checks every length before slicing,
requires all three sections and the end marker, and rejects trailing bytes.

The public Rust entry point is:

```rust
decode_content_manifest_envelope(
    identity,
    input,
    decode_limits,
    manifest_limits,
)
```

It bounds the complete raw stream and each section, performs a conservative no-allocation estimate
of the owned decoded payload/model/signature memory, decodes the locked protobuf messages, and feeds
them into the existing identity/path/hash/layout validator. Signature bytes remain opaque and are
not cryptographically verified. The current validator also rejects an absent or empty signature as
a local safety policy; accepting an empty signature section requires a separately reviewed trust
policy and must not be confused with signature verification. For portability, the current structural
validator conservatively rejects non-ASCII clear-text filenames until cross-platform Unicode
normalization and case-folding behavior is specified. The estimate is a rejection budget for hostile
inputs, not a hard guarantee about allocator peak usage across all future model changes.

## Explicitly Deferred

- CDN HTTP response handling and ZIP extraction around the raw stream;
- legacy Steam3/v4 manifest parsing;
- signature algorithm, key policy, covered bytes, and cryptographic verification;
- encrypted filename and link-target decryption;
- mapping real compression and CRC fields into download verification semantics;
- conversion into the synthetic `SCMF` manifest or existing synthetic download pipeline.

The raw parser therefore establishes structural and bounded decoding evidence only. It does not
establish authenticity, CDN support, or real-content download support.
