# Offline Supply-Chain Inventory

This dependency-free Node.js harness generates a deterministic Rust dependency and license
inventory without requiring `cargo-audit`, `cargo-deny`, network access, or an npm install.

## Run

From the repository root:

```sh
./scripts/check-supply-chain.sh
```

The command first runs the harness self-tests and then executes exactly:
`cargo metadata --offline --locked --format-version 1`. It writes:

- `artifacts/supply-chain/sbom.cdx.json`: CycloneDX-like JSON with one component per resolved Cargo
  package;
- `artifacts/supply-chain/licenses.md`: a human-readable package, source, license, and manifest
  report.

The ignored artifacts have no generation timestamp or machine-specific Cargo registry path, so
identical metadata and policy produce identical bytes. Workspace manifest paths are repository
relative. Registry manifest paths use a stable `<cargo-registry>/` prefix.

## Policy

`policy.json` is the source-controlled policy. It explicitly defines:

- allowed registry source identifiers in resolved Cargo metadata;
- allowed source identifiers in `Cargo.lock`;
- exact allowed version sets for package names that intentionally resolve more than once;
- the license intent used only when a local workspace member omits a package license;
- the mandatory `publish = false` policy for every unreleased workspace crate.

The check fails when an external package has no declared license, a git dependency is present, a
path package is outside the workspace, a non-member path package is resolved, a source is not
allowlisted, a workspace crate remains publishable before release approval, or a package has multiple versions without an exact policy exception. Adding an
exception requires editing `policy.json`, making the decision reviewable.

The lockfile scan examines every `source = "..."` declaration independently of Cargo metadata so a
disallowed source cannot be hidden merely because it is inactive for the current host.

## Limits

This foundation inventories declared package licenses and dependency sources. It does not inspect
license text, decide legal compatibility, detect vulnerabilities, replace `cargo-audit` or
`cargo-deny`, or approve publication. Those reviews remain separate release gates.
