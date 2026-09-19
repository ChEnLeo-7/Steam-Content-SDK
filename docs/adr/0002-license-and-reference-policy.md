# ADR 0002: License Intent and Reference Policy

Status: accepted

## Decision

The unreleased implementation uses Apache-2.0 intent. The owner approves a pragmatic open-source
development route based on the public `SteamTracking/Protobufs` Unlicense declaration, with every
schema input pinned to an exact commit/path/hash and only the minimum WallHub content subset added.
This owner policy is not formal legal advice or Valve authorization.

The project is clean-room with respect to SteamKit2 and DepotDownloader: they may be consulted for
documented behavior, generation workflow, or black-box comparison, but their implementation code,
LGPL/GPL generated material, and fixtures are not copied or mechanically translated into this tree.
SteamKit's submodule/update/generation pattern may be adapted independently for Rust.

Synthetic fixtures remain the default. Every external schema or fixture needs source URL,
version/hash, retrieval date, license, extraction lineage, and sanitization notes.

## Consequences

Public development and compatibility work may proceed under the owner-approved schema policy.
Personal local compilation, testing, controlled device validation, and live smoke testing do not wait
for the release review described below. The developer remains responsible for account security and
must keep credentials, raw captures, signed URLs, and proprietary content outside the repository.
Publication of released packages remains blocked until professional review confirms dependency,
schema, fixture, Steam terms, privacy, trademark, and generated-output compliance.
