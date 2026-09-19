# ADR 0005: Protocol Schema Provenance

Status: accepted (owner-approved development route; formal release review remains open)

## Decision

The owner-approved development route permits local and public Rust generation and compatibility work
from the public `SteamTracking/Protobufs` candidate, while formal release/legal review remains open. No Steam
protobuf is used as an implementation input until its source, exact commit and content hash, license
evidence, retrieval date, extraction mechanism, narrow path approval, import closure, and deterministic
generation command are recorded.

The current data-plane fixture format is synthetic and is not a claim to parse all live Steam Manifest
protobufs. The policy does not authorize credentials, captures, signed URLs, proprietary content, or
Valve/Steam endorsement.

The provenance process in `docs/protocol/schema-provenance.md` is accepted. Its initial lock records
`SteamTracking/Protobufs` as a candidate source at an immutable commit and records the owner-approved
public-source development policy. The current allowlist is limited to the first exact CM/login/content
paths and complete import closure. The fetch tool must reject mutable refs, unsafe paths, undeclared
files, and hash or license drift before any input can be consumed.

The first independent generator policy is pinned in `tools/schema/generator-lock.json`. It produces
committed authentication field metadata from reviewed inputs and verifies byte-for-byte regeneration
when those ignored inputs are locally available. The bounded wire codec remains interim until generated
message/codec coverage replaces it. Owner approval permits the development route; it does not by itself
establish formal legal compatibility, Steam terms compliance, publication rights, or product support.

## Consequences

- Candidate inputs are fetched only into ignored `target/schema-inputs/`; no upstream material is
  silently copied into source control.
- Adding one schema requires a reviewed, exact path, SHA-256 lock update, import-closure entry, and
  generation-use record. Directory or wildcard approval is not permitted.
- Generated Rust code requires pinned input, generator, formatter, runtime, output hashes, and
  conformance evidence. Expanding from field metadata to complete message codecs requires review rather
  than silently widening the generation closure.
