# Security Policy

## Release status

The SDK is unreleased. No current package or platform is supported. Security, privacy, dependency, schema/fixture, generated-output, Steam-terms, trademark, and publication review are v1.0 gates described in the six specifications linked from `README.md`.

## Reporting

Do not file a public issue containing a vulnerability exploit, credential, token, signed URL, raw account response, proprietary content, or sensitive device/network detail. Until a private project security channel is published, contact the repository owner privately and provide only the minimum sanitized reproduction. The project defines a private-report, confirmation, remediation, advisory, and artifact-yank process but does not promise an SLA.

## Mandatory boundaries

- Never log or persist plaintext passwords, Guard codes, QR URIs, raw account captures, Depot Keys, CDN tokens, signed URLs, or proxy authorization.
- High-level interfaces never export raw authorization material. The formal Rust/.NET low-level protocol interface may explicitly extract/inject raw secrets; values must default to redacted formatting, avoid automatic serialization, and make caller responsibility explicit.
- Validate all external lengths, counts, paths, offsets, integer conversions, buffers, redirects, trust material, and host-bound authorization.
- Keep certificate and hostname verification enabled. Do not add skip-verification or silent plaintext downgrade.
- Only durable state may be reported committed/resumable.
- Do not bypass entitlement, DRM, access controls, regional restrictions, or Steam authorization decisions.
- Contain panic/unwinding and validate ownership at every language boundary.
- The SDK performs no remote telemetry by default; hosts explicitly receive bounded, structured, redacted diagnostics.

`./scripts/check-supply-chain.sh` is a locked source/dependency/license inventory and SBOM foundation. It is not a vulnerability audit or legal approval. `./scripts/check-schema.sh` proves exact provenance-lock and generation-policy conformance; it does not establish permission to redistribute upstream schemas or generated outputs.

Current threat, secret, authorization, privacy, ABI, platform, and release requirements are normative in `docs/PRODUCT_REQUIREMENTS.md`, `docs/PUBLIC_API_AND_BINDING_GUIDELINES.md`, `docs/ARCHITECTURE_AND_DATA_FLOW.md`, and `docs/IMPLEMENTATION_PLAN.md`.
