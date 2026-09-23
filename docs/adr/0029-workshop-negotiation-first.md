# 0029. Workshop family: negotiation before operations

- Status: Accepted
- Date: 2026-09-23
- Supersedes: nothing
- Related: ADR 0020 (live-development contract), ADR 0024 (host-facing ABI frame), ADR 0025 (session
  family), ADR 0026 (content resolution and download control), ADR 0027 (host-supplied CM proxy),
  ADR 0028 (range streaming), `docs/workshop-family-scope.md`

## Context

The Workshop scope note fixed what the product actually calls and showed that the Rust half already
exists: `sc-workshop`'s client implements details, search, author items, personal items, comments,
subscribe, and favourite with paging, capability and source degradation, and retry, and the
session-backed provider is wired.

The host-facing ABI has none of it. That leaves two ways to be dishonest, and both are worse than
being explicit: setting the coarse `WORKSHOP` capability bit before any call exists, or landing one
operation and letting a host discover the rest by failing. The frame's own precedent is the session
family, which reports a per-operation mask rather than a single yes.

## Decision

The Workshop family lands **negotiation first, then one operation at a time**, and the ABI says
exactly which state it is in.

- A session-backed engine is created with the Workshop provider attached
  (`with_session_workshop_provider`), so the family can exist without a host supplying anything extra.
- `sc_workshop_capabilities(engine, out)` returns a versioned `sc_workshop_capability_report` with
  three masks:
  - `provider` - what the installed provider advertises, taken from the core's own capability matrix
    (`CapabilityReport::supports` for each operation);
  - `abi` - what this ABI release can actually call;
  - `known` - every operation ordinal this release defines.
  Operation ordinals are append-only, one bit each: details, search, author items, personal items,
  comments, set subscribed, set favourited.
- A host gates on `provider & abi`. Whatever a later release implements starts working for a host that
  already reads the masks, and a host never has to guess which half of a screen is served.
- The coarse `WORKSHOP` capability bit stays **unset** while `abi` is zero: the negotiation call is
  reachable, but no family promise is made until an operation call exists.
- An engine without a Workshop provider reports `SC_STATUS_UNSUPPORTED` rather than an empty report,
  which is the same rule the session and download families follow.
- Kotlin binding: deferred to the first operation, because a negotiation call with nothing to negotiate
  is not usable from a product. This is recorded here so the deferral is a decision, not an omission.

## Consequences

- The provider is wired now, so the first operation slice is purely additive: implement the call, add
  its bit to `ABI_OPERATIONS`, and both the capability answer and the host's gate follow.
- The family cannot be "half promised": `known` grows only with the vocabulary, `abi` only with real
  calls, and `provider` is whatever the session actually reports (which on a degraded provider may be
  less than everything).
- The ABI minor becomes 7 and the preview AAR 0.1.10, because a symbol and the engine's provider
  wiring changed.
- The scope note's order of work still holds: reads first (details, search, author, personal, comments),
  writes second, Android adapter per screen after that.

## Evidence Required

1. FFI tests (done): an engine without a provider reports `SC_STATUS_UNSUPPORTED` and writes nothing, a
   short struct and a null output are caller errors, and the call is reachable without the family bit.
2. C ABI conformance (done): the report's layout offsets, the symbol allowlist entry, and the C-name
   rule (a typedef and a function cannot share one identifier, so the struct is
   `sc_workshop_capability_report`).
3. Per-operation evidence as each operation lands: a typed request/response pair, a source ordinal, and
   the matching bit moved from `known` into `abi`.
4. Live parity per screen family against the current backend, as the goal requires.
