# Schema Provenance Harness

This dependency-free Node.js harness tests the candidate schema lock policy without network access.
It uses synthetic temporary files and covers exact commit pins, path traversal, undeclared files,
content hash drift, and license mismatch.

Run `./scripts/check-schema.sh` from the repository root. The check validates the real lock and runs
self-tests, but deliberately does not fetch upstream content or generate code.
