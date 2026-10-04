# ADR 0026: Content Resolution Family

Status: accepted (the operational target, download control, the Workshop identity seam, and the Workshop
resolution call on the ABI have landed; staging the target inside the engine and starting the download from one
call remains the follow-up)

## Context

ADR 0023 orders the families session, resolution and manifest, download control, Range, Workshop. The session
family is host-usable, and the download family cannot start without an authorized target: an App/Depot pair is
not enough, because a real download needs the decoded manifest, the Depot Key, and authorized CDN candidates,
and ADR 0020 forbids a platform from assembling that material itself.

The repository already had one path that obtains all of it: the diagnostics probes in `account_session`. Those
probes are deliberately shaped as evidence - they return counts, redacted labels, URL shapes, candidate
outcomes, and never the material - so a download cannot use them, and rewriting them to return material would
destroy the evidence they exist to produce.

## Decision

### 1. Two paths over one RPC sequence

The diagnostics probes stay exactly as they are. The operational path is a separate entry,
`AccountSessionProvider::resolve_content_target(app_id, depot_id, ca_bundle_path)`, which performs the same
sequence - product info for the default-branch manifest identity, Manifest Request Code, content servers,
Depot Key, per-server CDN token, manifest fetch, manifest decode - but returns a target instead of a receipt.
Sharing the sequence rather than the code is deliberate for now: the probe's value is its diagnostics, and
bending it to also serve downloads would put receipts and material in one function. Extracting the shared stages
is a follow-up refactor, not a prerequisite.

### 2. Material stays in the process and never formats

`ContentTarget` owns the manifest, the Depot Key, the candidates, and their authorizations as private fields.
It implements `Debug` by hand and prints the identity, file and chunk counts, total bytes, candidate count, and
the key's length in bits - never a key byte, a host name, or a token. The only way to obtain the pieces a CDN
client needs is `ContentTarget::into_parts`, which is crate-internal, so a host holding a target cannot peel the
key out of it.

This is the same rule the frame applies to diagnostics, applied to the object a download will consume: a value
that carries secrets must be safe to log, and its secrets must be unreachable except by the code that needs
them.

### 3. Failures name a stage and carry Steam's result, nothing else

`ContentResolutionError { stage, result }` uses `ContentResolutionStage`:
`not_authenticated`, `product_info`, `manifest_request_code`, `content_servers`, `depot_key`, `manifest_fetch`,
`manifest_decode`. `Display` renders the stage and, when Steam answered, its `EResult`; it never renders an
input. A caller can therefore retry or re-authenticate on a stage without parsing text, and a log line from a
failed resolution is safe to record.

### 4. A real manifest states no compression

`manifest_from_validated` converts the validated manifest model into the model the download plan consumes. A
real manifest carries no compression method - the payload declares it - so every chunk records `Stored` as the
documented placeholder, and the decode path reads the container from the payload's own first bytes. This is the
same rule the chunk primitives already follow.

### 5. What the ABI will expose

The host-facing ABI will not return a target and will not return material. Resolution will be reachable as a
*call* whose result is a download task handle, and the target will live inside the engine between resolution and
download: `sc_download_start(engine, request, *out_task)` with a redacted `sc_task_status`. Hosts therefore never
receive a Depot Key, a CDN token, or a signed URL, which is what makes deleting the platform implementations
possible without moving secrets into them.

## The Workshop Identity Seam

ADR 0029 delegates "resolve for download" to this family. A Workshop item is not an App/Depot pair: the item's
published-file details name a consumer App, the App's product info names the depot its Workshop content installs
into, and that depot's product info names the manifest for a branch. The repository already read both facts, but
only by hand inside `probe_workshop_resolution`, whose contract is a receipt, and only after a caller supplied the
App id it was supposed to discover.

Two additive entries fix that, and the diagnostics probes are untouched:

- `SessionProvider::workshop_depot_facts(app_id, branch)` is the operational product-info read. It returns
  `WorkshopDepotFacts { depot_id: Option<DepotId>, manifest_id: Option<ManifestId> }` - the `depots/workshopdepot`
  value and the `depots/<depot>/manifests/<branch>/gid` fact - or a typed `SessionError`. There is no receipt
  field, no count, and no reason word: a fact the document did not state is `None`, because only the caller knows
  which fact its own stage requires. `AccountSessionProvider` implements it over the same live PICS sequence the
  probe uses (the App's access token, then its product info, then the dispatching KeyValues reader), and every
  other provider keeps the trait default, which reports the read as unsupported rather than inventing facts.
- `ContentEngine::resolve_workshop_content(workshop_id) -> Result<ContentId, ContentResolutionError>` is the
  engine-level resolution. It reads the App from `workshop().details`, the two facts from the seam, and returns
  the `ContentId` the download family already consumes. `ContentResolutionStage` gained `WorkshopDetails`,
  `SessionUnavailable`, `WorkshopDepot`, `ManifestIdentity`, and `Closed`, so a missing fact is reported by the
  stage that needed it and is never replaced by a zero identity. The value returned, the facts it is built from,
  and every error are identities and stages only: no Depot Key, CDN token, URL, or credential passes through
  this path.

Two limits are recorded rather than hidden:

- The seam reads the Consumer App's own `depots/<workshopdepot>/manifests/<branch>/gid`. The `depotfromapp`
  fallback names a second App whose own product info holds the manifest, so following it is a second read, not a
  fact of this document; this slice reports `ManifestIdentity` instead of guessing across documents.
  `depot_manifest_source` still implements the fallback for the App/Depot path, and a later slice can extend the
  seam with the provider App if a live reading requires it.
- The seam takes the raw `u32` App identity the rest of the session-provider reads take, while the facts it
  returns and the identity the engine builds are typed (`DepotId`, `ManifestId`, `ContentId`).

The host-facing ABI is deliberately not changed by this slice: there is no new `sc_*` symbol and no minor bump.
The call a host will make - resolve an item and start a download task, with the identity staged inside the
engine - is the follow-up ABI slice noted in `docs/IMPLEMENTATION_TODO.md`.

## The Workshop Resolution Call On The ABI

The seam is reachable from a host now. `sc_workshop_resolve(engine, request, out)` takes one versioned request -
the Workshop item id, its `struct_size`, and reserved space - and writes one versioned response: the item id
that was asked about, the three identity values, a row reading for each of them, the stage the chain stopped
at, and the source that answered the item's details. It resolves, it does not download: the response carries an
identity, which is exactly what `sc_download_start` already accepts, and the target still does not exist until
a download resolves it. That is why this slice adds the Workshop family's `RESOLVE` bit rather than a new
`capability::RESOLUTION` promise, and why the App/Depot staging path §5 describes is still the follow-up.

Three decisions here are measurement, not preference:

- **A value the chain could not establish is a reading, not a zero.** Each identity value has its own
  `sc_workshop_field` row in the order `workshop_identity_field` fixes (app, depot, manifest). A row is
  `VALUE` only when the call built the value; a fact the document did not state is `UNKNOWN` with the resolve
  stage that blocked it in `detail`; an unauthenticated session is `DENIED` with `SC_WORKSHOP_AUTH_SIGNED_IN`;
  and a product-info read the session cannot perform at all is `UNSUPPORTED`. The identity fields themselves
  are zero whenever the call does not complete, including the values that did resolve, because the core's typed
  failure carries the stage and not a partial identity and this ABI will not present a value the library did
  not hand it. A host reads which part resolved from the rows, and a download cannot act on a partial identity
  by accident.
- **The stage space mirrors the core's, one-based and contiguous, with the success zero outside the run.**
  `SC_WORKSHOP_RESOLVE_STAGE_RESOLVED` is `0` and the twelve `ContentResolutionStage` values are `1` through
  `12` in declaration order, so a response a caller never wrote holds a zero rather than a claim. Every core
  stage is published, including the five the Workshop arm cannot currently reach: they belong to the App/Depot
  operational path, and a host should not learn a second numbering when that path reports through this call.
- **A call answers `SC_STATUS_OK` only when the stage is `RESOLVED`.** Every other stage is reported with
  `SC_STATUS_UNSUPPORTED`, a closed engine with `SC_STATUS_CLOSED`, and a caller error with its own status
  before any provider is consulted. The status is the coarse half and the stage ordinal the precise half; the
  diagnostic copied by `sc_last_error_message` is the core's own, which names the stage and Steam's result and
  never an input.

The operation bit is `workshop_capability::RESOLVE` (`1 << 7`), added to both `known` and `abi` and
deliberately absent from the provider mask: the core's Workshop capability matrix has no entry for a
resolution, so a host that gates on `provider & abi` cannot read the bit as something the provider advertised.
The ABI minor became 13 and the preview AAR 0.1.15 with this slice.

## The Download Provider Landed

`SessionDownloadProvider` is the Rust-owned data plane ADR 0023 asks for. It composes a resolved target, a chunk
source, and a layout into one `DownloadProvider` the engine already knows how to hold:

- [`ContentResolver`] supplies the target; the account session implements it by delegating to
  `resolve_content_target`, so the same code path serves a host and a test.
- [`ContentChunkSourceFactory`] supplies the bytes. The real factory builds the CDN client from the target's
  candidates, authorizations, and Depot Key over an explicit trust bundle; a test supplies an in-memory source.
- [`DownloadLayout`] decides where files and the journal live, because directories are a host concern.
  `DepotDirectoryLayout` keeps one directory per depot under one root.

The provider emits a typed `TaskEvent` sequence - `TaskCreated`, `PhaseChanged(Resolving)`,
`ManifestResolved`, `PhaseChanged(Downloading)`, `CheckpointCommitted`, `PhaseChanged(Completed)`, `Completed`,
or `Failed` with a typed error - and it bridges the engine's `CancellationToken` to the pipeline's cooperative
`TaskControl`, so cancellation is observed at the same durable boundaries a pause is.

Pause and resume are deliberately not in this slice: the engine's task surface exposes cancellation today, and a
pause control needs the same durable-boundary guarantee plus a host-visible paused state. It belongs with the ABI
task-handle slice rather than being improvised here.

## Download Control On The ABI

The family is reachable from a host now: `sc_download_start` returns a task handle, `sc_task_get_status` reads one
versioned snapshot (state, network/decoded/written/committed/cache/duplicate bytes, the decoded total, and a
stable failure ordinal), `sc_task_poll_event` polls the task's typed events, `sc_task_last_error` copies the
redacted diagnostic, and the existing `sc_task_cancel` and `sc_task_release` govern the same handle. The engine
capability mask reports `DOWNLOAD_CONTROL` only when a data plane is actually installed, exactly as `SESSION` works.

Two things the implementation settled by measurement:

- The struct/function name clash appeared a third time: a C struct `sc_task_status` and a function
  `sc_task_status` cannot coexist, so the accessor is `sc_task_get_status` while the struct keeps the noun name.
  The layout conformance check caught it, as it did for the engine and session families.
- The first version of the poll drained the task's events and returned only the newest, so a host could miss
  progress entirely; the test written against the fake provider failed on exactly that. The state now queues
  mapped events and returns them oldest first.

The destination is a host input, not a frame constant. `sc_download_request` gained an appended
`destination` pair, so a host whose consumers already read a fixed directory names it per task instead
of accepting the provider layout's own `{app}-{depot}` convention; a caller from the earlier layout
keeps that convention. The value is a safe relative directory under the engine's storage root, checked
before any network work starts, so a caller error can never leave a half-written tree outside the
intended directory.

Pause and resume are on the host surface now. `sc_task_pause` asks the run to stop at its next durable
chunk boundary; the run then publishes the paused phase and event and ends with its journal in place, and
`sc_task_resume` clears the pause and, when the run had already stopped, starts a new run over the same
request so no committed byte is fetched twice. Because a paused run is not a finished one, the manager no
longer publishes `Completed` for it - the lower layer already returned `Paused`, and the composition
helper had been dropping that outcome.

The engine's task surface still exposes cancellation unchanged, and a resume is a new run rather than a
continuation: the durable journal is the contract between the two, which is also what makes a resume after
process death work.

## Consequences

- The operational path duplicates the probe's RPC sequence for now; the follow-up is to extract the shared
  stages so both callers use one implementation.
- `ContentTarget` needs no ABI surface of its own; the download family consumes it inside the engine.
- The `authorizations` field and `into_parts` are unused until the download provider lands, and carry a
  documented temporary `dead_code` allowance that the provider slice removes.

## Evidence Required

1. Unit tests: target shape, redacted `Debug`, stage naming, and the unauthenticated guard (done).
2. A live run through the harness mode `resolve-content --account <name> --app <id> --depot <id>`, which prints
   only the target's shape or the typed stage that failed (prepared; operator-run).
3. A live download through the exported ABI: `session-abi-download --account <name> --app <id> --depot <id>
   --out <dir> [--candidate host:port] [--cdn-proxy host:port]`. It logs in with local echo-disabled prompts,
   starts the task, polls to a terminal event, and prints `SC_DOWNLOAD_FILE path=... size=... sha256=...` per
   published file plus a `SC_DOWNLOAD_TREE` total. Offline it is verified to compose the data plane
   (`download_capability=true`) and to refuse a non-interactive credential prompt.
4. The download family's A/B evidence will compare that file tree with the old backend's output for the same
   item: equal relative paths, equal sizes, equal SHA-256.
5. The Workshop identity seam (done): unit tests read both facts from synthetic AppInfo buffers through
   `workshop_depot_facts`, and engine tests resolve an item to a `ContentId` and assert that a missing depot,
   a missing manifest, an unauthenticated session, a provider whose default product-info read is unsupported,
   an engine with no session provider, details that name no App, and a closed engine each produce their own
   stage. The live half is the harness mode `workshop-content --account <name> --item <id>`, which prints
   `SC_WORKSHOP_CONTENT_OK app=... depot=... manifest=...` or `SC_WORKSHOP_CONTENT_FAILED stage=...` and
   nothing else (prepared; operator-run).
6. The Workshop resolution call on the ABI (done): FFI tests cover an engine without a Workshop provider, the
   argument refusals (a short request, a short output, a null pointer, a zero item, an unknown engine), a
   resolved identity whose three rows are all `VALUE` with the Web API source, and each offline failure the core
   can produce - details that name no App, an unauthenticated session, a provider without the product-info read,
   a document that omits the depot, a document that omits the manifest, and a closed engine - as its own stage
   and row state with no zero standing in for an identity. C conformance covers both structs' layouts, the
   stage ordinal space pinned one number at a time, and the new symbol in the allowlist. Node tests cover the
   ordinal spaces, the marshalled answer and its refusals, and the handle mapping; the Kotlin/JNI half is
   compile evidence from the AAR build. The device harness reads
   `SC_ANDROID_WORKSHOP_RESOLVE outcome=refused stage=...` from the same offline data-plane engine the other
   Workshop probes use, which needs no network and no credential.

## Clarification 2026-09-24: which plane the RESOLUTION bit reports

`sc_engine_info` reports RESOLUTION when the engine holds the session-backed content resolver, not when a
download provider is configured. The two are independent: an ACCOUNT engine without a storage root can
report RESOLUTION while `sc_download_start` and `sc_manifest_files_open` still need DOWNLOAD_CONTROL and
RANGE_STREAM, so a host gates the resolution reads on RESOLUTION and the data-plane calls on their own
bits. The section above keeps its meaning as the description of the host entry; this only fixes which
condition the coarse bit reports, and it is what the engine now does.

## Clarification 2026-09-25: the App a resolution names, and reusing what it resolved

Two additions came out of the first device reading of the Range arm, and both are recorded here because this
family owns the chain they touch.

**The request can name the App.** `ContentResolutionStage::WorkshopDetails` reads the item's own details, and
a Workshop item is addressed within an App: the service answers a details read within one, and a read that
names none can come back without the item at all - which is a resolution that stops on its first stage for an
item that plainly exists. `sc_workshop_resolve_request`'s spare word is now `app_id`, so a host that knows the
App names it and the chain asks the scoped question; zero keeps the unscoped one exactly as before, and the
App the item's own details state stays the authority, with the named App as the fallback for an answer that
states none. That is a minor bump on the existing family - no signature or ordinal moved - so the ABI minor
becomes 23.

**One identity resolves once per operation.** Resolving is not a once-per-run read: the Android adapter
resolves a Workshop item, lists that identity's manifest files, and then opens a range stream over one of
those files, which is three resolutions of the same identity in a row, each asking the service for its own
Manifest Request Code - a code Steam issues per depot and manifest and expects to be reused, and the stage the
first device reading died at. `CachedResolver` wraps the resolver the ABI installs on the data plane, so the
download arm and the stream arm share one answer per identity: entries are bounded
(`MAX_CACHED_RESOLUTIONS`), are dropped once `RESOLUTION_CACHE_WINDOW` passes, are never persisted, and are
never logged (the target's own `Debug` is redacted). A refused resolution is not remembered, so a failure is
never replayed as an answer, and a caller that wants every call to reach the service asks for a zero window.

## Clarification 2026-09-25: preparation is single-flight

The same bounded in-memory window now also coalesces concurrent preparation. `CachedResolver` elects one
producer per `ContentId`, so simultaneous manifest-list, stream, and download preparation share one authorized
`ContentTarget`; `ContentEngine` applies the same rule to `(WorkshopId, optional AppId)`, so an immediate or
concurrent resolve does not repeat the Workshop details and ProductInfo chain. Only successful answers enter
the short cache. Current waiters observe the same failure, but a later call retries; cancelling the elected
producer wakes a waiter to retry instead of leaving a stuck flight. Explicit invalidation is available on
`CachedResolver`, expiry and capacity remain the limits above, and no result is persisted or added to the ABI.

## Clarification: validated Workshop identity hint fast path

A host that already performed the public published-file details read may pass the complete App/manifest pair back
to resolution. `WorkshopContentIdentityHint` accepts the pair only when the App is non-zero and representable as
a Steam `u32` App id and the manifest is non-zero. A complete hint skips the second Workshop details request;
the authenticated `workshop_depot_facts(app, "public")` read remains mandatory and is the only source of the
depot. The returned `ContentId` combines that authenticated depot with the hinted App and item manifest. No key,
token, URL, credential, cache policy, directory TTL, or CDN-token lifetime crosses or changes at this seam.

The C request grows append-only from its accepted 16-byte prefix to 24 bytes with
`content_manifest_id`. A zero tail keeps the original details path, including old callers whose `struct_size` is
16. A non-zero manifest without a non-zero App is rejected as an incomplete hint; language adapters pass no hint
when either source value is unusable. The ABI minor becomes 32. Conformance pins the original field offsets, the
new tail offset, old-prefix acceptance, invalid-pair rejection, and the no-details fast path.
