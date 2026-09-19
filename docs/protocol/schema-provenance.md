# Protocol Schema Provenance

The repository follows an owner-approved pragmatic open-source development route similar in workflow
to SteamKit: use the public `SteamTracking/Protobufs` candidate as an exact pinned input, generate
 Rust types independently, and publish provenance. This is not formal legal advice, Valve authorization,
 or a claim of official Steam support. The source-controlled lock at `tools/schema/schema-lock.json`
records both the owner policy and the candidate source. It currently approves twelve exact CM/login,
authentication, content-system, appinfo, license, and content-manifest paths, and records each import
and hash individually.

## Candidate Record

- Canonical repository: `https://github.com/SteamTracking/Protobufs`
- Historical redirect observed: `https://github.com/SteamDatabase/Protobufs`
- Commit: `5f5b3a1ad4c12ab2be5a3e3d182a37b8a2bf6565`
- Retrieval date: `2026-09-14`
- Upstream license declaration: Unlicense text in the pinned `LICENSE`
- Owner policy status: approved for public development and compatibility source generation
- Legal status: blocked for released package/publication review
- Extraction lineage: the pinned README says files are automatically dumped using SteamKit's
  protobuf dumper, with a separate JavaScript dumper for web UI inputs. This is an upstream claim,
  not independently verified provenance or permission from Valve.

The lock's license hash is the SHA-256 of the exact pinned `LICENSE` bytes. A matching declaration
and hash establish only what the candidate repository says and what bytes were observed. They do not
decide ownership, extraction authorization, license effectiveness, Steam terms compliance, or
compatibility with this project's license intent.

## Checks

Run the deterministic offline policy and self-tests:

```sh
./scripts/check-schema.sh
```

To explicitly retrieve the locked provenance documents and schema inputs over HTTPS and verify their hashes:

```sh
node tools/schema/fetch.js fetch
```

The fetch writes only to `target/schema-inputs/SteamTracking-Protobufs/<commit>/`. It stages files,
verifies all expected files, hashes, imports, and license metadata, then replaces that commit's prior
output. It does not fetch an archive, clone the repository, follow a branch, or retrieve files outside
the individually locked closure.

`tools/schema/generator-lock.json` pins the independent generator bytes, Node version, Rust formatter,
bounded runtime contract, exact generation units, committed output path, and output SHA-256. The
generation units cover the locked CM/login, authentication, content-system, appinfo, license, and
content-manifest messages. Generate the reviewed field metadata after fetching inputs with:

```sh
node tools/schema/generate.js generate
```

`./scripts/check-schema.sh` verifies the lock and committed hashes without network access. When the
ignored fetched inputs are present, it also verifies provenance and regenerates the output in memory,
requiring a byte-for-byte match. The committed metadata supplies schema-owned field numbers to the
interim bounded `sc-proto` codec; it is not yet complete generated message/codec coverage.

## Extending The Schema Closure

Each proposed schema must receive a separate source/provenance review that:

1. Adds one normalized repository-relative `.proto` path to `allowedSchemaPaths`; wildcards and
   directories are rejected.
2. Adds the same path and its exact pinned SHA-256 to `files` with role `schema`.
3. Documents why that schema is needed, its extraction lineage, complete imports, license analysis,
   and permitted source/generation/publication constraints.
4. Adds the required messages to the exact generation-unit manifest and updates the pinned generator
   and output hashes through the deterministic generation command.
5. Updates ADR 0005 after source/provenance review and adds conformance tests before generated code is
   treated as an implementation input. Formal legal/release review remains a separate gate.

Changing the commit requires re-reviewing every retained path and hash. Passing tooling checks alone
never changes `legalStatus` from `blocked`.
