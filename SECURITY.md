# Security Policy

The SDK is not a public release. Do not report a security issue by committing credentials or
sensitive captures. Keep reports sanitized and include the affected component, reproducible test,
and whether the issue crosses a platform or language boundary.

The core must never log passwords, Guard codes, Refresh Tokens, CDN tokens, signed URLs, or raw
authentication captures. External filenames, Manifest lengths, Chunk sizes, offsets, counters, and
FFI buffers require bounds and checked arithmetic. Only durable storage state may be reported as
committed or resumable.

Publication remains blocked pending formal security, dependency, schema, generated-output, fixture,
privacy, Steam terms, and trademark review. Those are release gates, not prerequisites for personal local
development or controlled device/live smoke testing. Local testing still requires exact, owner-approved
schema inputs, credential hygiene, bounded requests, and no unauthorized content or automation abuse.

`./scripts/check-supply-chain.sh` provides a locked offline dependency/source/license inventory and
CycloneDX-like SBOM artifact. It detects policy violations such as missing declared licenses,
unapproved Cargo sources, external path dependencies, and unexpected duplicate versions. It does
not query a vulnerability database, does not claim to replace `cargo-audit` or `cargo-deny`, and is
not evidence that dependencies are vulnerability-free or legally approved.

`./scripts/check-schema.sh` validates the pinned candidate-schema provenance policy without network
access. The separate fetch command accepts only exact commit URLs and declared safe paths, verifies
every downloaded SHA-256, and writes under ignored `target/schema-inputs/`. Its owner-approved
development route is recorded separately from its release-blocked legal status; the current allowlist
is limited to a narrow, exact schema closure. Provenance verification does not establish that upstream
extraction was authorized, that schemas are safe to redistribute, or that their use complies with
Steam terms.
