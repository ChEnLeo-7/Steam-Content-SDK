# ADR 0014: Pragmatic Public Schema Route

Status: accepted (development policy; release review remains open)

## Decision

The project will follow a narrow, SteamKit-like open-source workflow without copying SteamKit:

```text
exact SteamTracking/Protobufs commit
-> individually locked schema paths/import closure
-> independently maintained Rust generator
-> generated Rust message types
-> reviewable update PR
-> protocol conformance tests
```

The owner approves using the upstream repository's public Unlicense declaration as the basis for
public development and compatibility source generation. This approval is a project policy decision,
not legal advice, Valve authorization, Steam endorsement, or formal release approval.

SteamKit remains a behavior, generator-workflow, and black-box reference. No SteamKit implementation
code, generated C# output, fixtures, credentials, captures, or proprietary content may be copied or
mechanically translated into this repository. The Rust implementation and generated output are
maintained independently.

Only the minimum schemas required for the WallHub content core are in scope:

- CM/common and login/session messages;
- PICS/license and account data required by WallHub;
- Depot Key, Manifest Request Code, Content Directory, CDN authorization;
- selected Workshop messages after the content path is stable.

Friends, chat, inventory, trading, game coordinators, cloud, and full Steam desktop-client behavior
remain out of scope.

## Consequences

- Schema development no longer waits for a formal package-release review, but the lock retains a
  release-blocked legal status and every schema path remains individually auditable.
- Generated Rust files may be publicly developed only after their exact input paths, hashes, imports,
  generator version, and update command are recorded.
- The first `sc-proto` slice may use a bounded, independently maintained Rust codec while the
  generator policy is being pinned. That interim codec is not a substitute for generated coverage of
  the full locked schema closure.
- Formal release still requires review of schema provenance, Steam terms, third-party licenses,
  fixtures, privacy, trademarks, and supply chain.
