# Steam Content SDK Lessons

This file is the durable self-correction layer for coding agents. It is not a product specification, architecture source, work queue, or evidence log. Add an entry only after a concrete correction or repeated failure establishes a reusable prevention rule.

Each entry must contain:

- **Trigger:** the observable situation;
- **Root cause:** why the mistake happened;
- **Prevention rule:** the rule future agents must apply;
- **Regression check:** the command, test, or review that catches recurrence;
- **Promoted rule:** the authoritative specification or `AGENTS.md` rule updated when applicable.

## L-001 — Historical status is not current truth

- **Trigger:** Handover, roadmap, TODO, or evidence prose disagrees with current source, ABI declarations, or executable tests.
- **Root cause:** volatile status values were copied into several narrative documents and later read as current facts.
- **Prevention rule:** read `docs/IMPLEMENTATION_PLAN.md` for current/next work, the six specifications for contracts, and source/generated ledgers for machine values. Use `progress.md` only as dated evidence. Do not create another status document.
- **Regression check:** local Markdown link/status audit plus source comparison of ABI version and public-symbol baseline.
- **Promoted rule:** `AGENTS.md` Start here and Documentation rule.

## L-002 — Build evidence is not runtime or support evidence

- **Trigger:** a cross-build, clean compile, host inspection, or loopback test is about to be described as platform support or live Steam interoperability.
- **Root cause:** distinct evidence classes were collapsed into one pass/fail label.
- **Prevention rule:** label evidence as `source`, `synthetic`, `build`, `live`, `device`, `parity`, or `review`. Close a claim only with its required class.
- **Regression check:** `docs/IMPLEMENTATION_PLAN.md` exit gate review and the support matrix in `docs/PRODUCT_REQUIREMENTS.md`.
- **Promoted rule:** `AGENTS.md` Engineering rules.

## L-003 — ABI changes must be mechanically synchronized

- **Trigger:** Rust FFI adds a symbol, struct field, feature bit, status, failure ordinal, or event kind.
- **Root cause:** implementation, C header, allowlists, and language bindings can be edited independently; ordinary tests may not compare every constant.
- **Prevention rule:** update implementation, C header, public-symbol/ordinal/layout ledgers, C conformance, and every affected binding in one slice. Unknown future values must remain representable.
- **Regression check:** `./scripts/check-c.sh`, `./scripts/check-bindings.sh`, and the ABI/binding ledger required by Implementation Plan item 0.3.
- **Promoted rule:** `AGENTS.md` and `docs/PUBLIC_API_AND_BINDING_GUIDELINES.md`.

## L-004 — A locked offline check needs a complete lock and cache

- **Trigger:** a canonical check uses `--locked --offline` but asks Cargo to update a lockfile or download an uncached package.
- **Root cause:** isolated harness locks and the dependency cache drifted from the workspace and CI assumptions.
- **Prevention rule:** commit every isolated lockfile required by a locked check, verify it after dependency changes, and make CI populate the exact locked dependency set before entering the offline phase. Never weaken `--locked` or silently enable network as the fix.
- **Regression check:** `./scripts/check-process-resume.sh`, `./scripts/check-supply-chain.sh`, and `./scripts/check-all.sh` from the declared clean environment.
- **Promoted rule:** `docs/TECH_STACK.md` and the Phase 0 baseline gate.

## L-005 — One active pointer prevents duplicated work

- **Trigger:** a new Agent cannot name the current phase, active item, next item, blockers, and required verification without interpreting historical prose.
- **Root cause:** a detailed plan existed without a persistent execution cursor.
- **Prevention rule:** maintain the `Current execution state` section at the top of `docs/IMPLEMENTATION_PLAN.md`. Update it whenever an item completes, blocks, or is replaced.
- **Regression check:** a new-session read must answer those five questions from that section alone.
- **Promoted rule:** `AGENTS.md` Start here.

## L-006 — Local-only development still needs recoverable Git backups

- **Trigger:** the repository has no remote and accumulated work exists only in a dirty working tree.
- **Root cause:** “do not push unpublished work” was interpreted as “do not create durable checkpoints or backups.”
- **Prevention rule:** create small local commits after green gates. Keep no remote by default, but create a dated Git bundle or owner-controlled filesystem mirror after each accepted campaign. Never include ignored secrets or build artifacts.
- **Regression check:** clean `git status`, readable local commit history, and successful `git bundle verify` for the latest backup when one is created.
- **Promoted rule:** `docs/TECH_STACK.md` repository policy and the operational runbook.

## L-007 — Session-generation loss is not a CDN refusal

- **Trigger:** a download has fetched its manifest or committed chunks, the account CM connection changes generation, and the task reports `CDN_REFUSED` or another generic network family.
- **Root cause:** the generation fence was flattened through an authentication-stage error and then a permanent source error; the dedicated task ordinal existed but the core `DownloadError` mapping never emitted it.
- **Prevention rule:** preserve generation loss as a typed value from content resolution through the download engine and every binding. Retire only the failed account-session epoch, coalesce replacement opening, preserve durable checkpoints, and allow at most one host-level replacement attempt. Never parse diagnostics or broaden all CDN refusals into retries.
- **Regression check:** the `sc-content` continuation classification test, the `sc-content-ffi` task-failure ordinal test, broker overlapping-lease retirement tests, and an Android device run that resumes from a committed checkpoint after CM loss.
- **Promoted rule:** `docs/ARCHITECTURE_AND_DATA_FLOW.md` recovery ownership and `docs/PUBLIC_API_AND_BINDING_GUIDELINES.md` typed-error contract.

## L-008 — CDN transport identity is not HTTP authority

- **Trigger:** a ContentServerDirectory record supplies different validated `host` and `vhost` names, and HTTPS fails because one name is reused for DNS/TCP, proxy tunneling, certificate verification, and the HTTP `Host` header.
- **Root cause:** discovery collapsed both names into `ContentServerRecord::authority()` and `CdnCandidate` retained only that value, leaving the HTTP executor no way to preserve Steam's distinct transport and virtual-host semantics.
- **Prevention rule:** retain the record's `host` as the token-binding, DNS/TCP, and proxy `CONNECT` identity; retain a usable `vhost` separately as the strict TLS `ServerName`/certificate identity and HTTP request authority. Never fix a mismatch by weakening TLS or downgrading to HTTP.
- **Regression check:** the `sc-content` different-host/vhost discovery test and the `sc-cdn` TLS/Host and proxy-CONNECT tests.
- **Promoted rule:** `docs/ARCHITECTURE_AND_DATA_FLOW.md` Manifest and CDN flow.

## L-009 — Directory capability, not transport failure, chooses HTTP

- **Trigger:** regional Steam content nodes are reachable on both ports but Directory declares `https_support=unavailable`; HTTPS presents a mismatched/self-signed certificate while HTTP/80 is the advertised delivery path.
- **Root cause:** a universal HTTPS-only host policy overrode Steam's Directory capability and redirect parsing hard-coded `https://`, so authorized regional nodes could never fetch a Manifest or chunk.
- **Prevention rule:** map explicit `unavailable` to HTTP-only, `mandatory` to HTTPS-only, and absent/unknown values to HTTPS-only. Never switch schemes after failure. Preserve scheme through relative/absolute redirects; an HTTP-only node may redirect to a validated same-scheme delivery host only under bounded redirect policy and without forwarding source Authorization.
- **Regression check:** `sc-cdn` HTTP-only manifest, relative redirect, cross-host delivery redirect, no-authorization-forwarding, and HTTPS-sibling fencing tests; Android pure-mobile Manifest/chunk device run.
- **Promoted rule:** `docs/ARCHITECTURE_AND_DATA_FLOW.md` Manifest and CDN flow.

## L-010 — Account-session loss must not revoke admitted data-plane work

- **Trigger:** a mobile carrier repeatedly closes account CM while an already-authorized Manifest/chunk transfer is active, and the task fails with `CDN session generation changed` despite valid tokens and continuing HTTP reachability.
- **Root cause:** session replacement cleared resolution caches by bumping the shared HTTP transport generation, conflating unresolved control-plane authority with an operation-local data plane already admitted under scoped authorization.
- **Prevention rule:** generation-fence unresolved account operations and clear cached resolution material, but preserve active authorized Manifest/chunk requests; clear idle sockets rather than bumping the transport generation. Hosts must keep persisted account identity distinct from temporary active-session availability.
- **Regression check:** session cache invalidation tests, transport-generation tests, Android recovery projection tests, and a pure-mobile first-download run that reaches SDK `COMPLETED` while CM recovery continues independently.
- **Promoted rule:** `docs/ARCHITECTURE_AND_DATA_FLOW.md` composition-root recovery contract.
