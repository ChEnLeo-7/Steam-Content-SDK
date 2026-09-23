# ADR 0026: Content Resolution Family

Status: accepted (operational target landed; download control follows)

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
