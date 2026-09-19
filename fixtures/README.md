# Fixture Provenance

The current fixtures are synthetic and authored in this repository. They contain no Steam account
data, signed URL, token, proprietary content, or protocol capture. `sc-depot` tests construct the
same fixtures from deterministic bytes so the decoded hash and checksum are reproducible on every
architecture.

The `SCMF` container documented in `crates/sc-depot/src/lib.rs` is a test format, not a claim about
Steam's live Manifest wire format. It exists to verify bounded parsing, path normalization, chunk
identity, encryption envelopes, compression limits, and cross-language data-plane semantics before
an approved Steam schema or fixture source is selected.

External Steam Manifest schemas and live CDN material may be developed only through the exact
owner-approved provenance route. Public protocol fixtures must be sanitized and individually
reviewed; credentials, tokens, signed URLs, raw captures, and proprietary content remain forbidden.
Formal package release remains blocked pending provenance, licensing, sanitization, Steam terms, and
legal review.
