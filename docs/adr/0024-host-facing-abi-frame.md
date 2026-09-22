# ADR 0024: Host-Facing ABI Frame

Status: accepted (frame v1; capability families land on it one at a time)

## Context

ADR 0023 decided that the host-facing ABI is framed once before capability families land, because ADR 0008
makes a reshaped symbol or a changed ownership rule a major release. Today the ABI exposes runtime lifecycle,
a placeholder task handle, a preview stream, and the three chunk primitives from ADR 0022; there is no session,
resolution, download, Range, or Workshop entry point, so no host can reach the core's real capabilities.

The frame has to answer, once, the questions every family would otherwise answer differently: how work is
issued and observed, how long-running work is cancelled, who owns buffers, how structs grow, how a host learns
what a library and an engine can do, what an error may contain, and where credentials live. WallHub for Android
(minified release build, JNI) and WallHub Webview (Node N-API) are the consumers, so the frame must be usable
from C, C++, Kotlin/JNI, and Node without per-platform behaviour.

## Decision

### 1. Handles, kinds, and lifetimes

Handles are opaque `uint64_t` registry tokens, never pointers. The kinds are `engine`, `session`, `task`, and
`stream`. A handle is valid only in the process that created it and only until it is released or its owner is
released: releasing an engine invalidates its sessions, tasks, and streams, and every later use reports
`SC_STATUS_INVALID_HANDLE` rather than touching freed memory. Cancel and close are idempotent for their own
handle; release is not - a second release reports `SC_STATUS_INVALID_HANDLE`. `sc_handle_release(handle, kind)`
stays the generic entry point and gains the new kinds.

### 2. Four command shapes, and no host callbacks

- **Bounded synchronous call** - request in, result out, both caller-owned, with a deadline parameter. Used by
  Workshop reads, resolution, and any operation that is a service round trip. Hosts call these off their UI
  thread (Android: `Dispatchers.IO`; Node: a worker), exactly as they do today for the equivalent calls.
- **Task handle** - issued work that outlives a call returns a `task` handle and reports progress and terminal
  state as events. Download tasks, logon polling, and publication use this shape.
- **Stream handle** - random access over content, `read_at` plus cancel, matching the existing preview stream.
- **Events** - the only way the core speaks first. The core never calls into host code: a callback would need
  thread-attach rules per platform, re-entrancy rules for JNI, and a Node thread hop. Hosts poll
  `sc_event_poll`, so back-pressure and shutdown stay in host control.

Result buffers use the already-proven pattern: the call writes at most the caller's capacity and reports the
required length, with `SC_STATUS_BUFFER_TOO_SMALL` and no partial output. Large or secret-bearing results are
never copied into message text.

### 3. Event envelope

`sc_event { uint32_t kind; uint64_t id; uint64_t value; }` keeps its layout. `id` is the subject handle
(engine, session, task, or stream) and `value` is a small scalar meaningful to that kind (progress units,
terminal status). Richer payloads are fetched through typed accessors on the subject handle - for example a
Guard challenge is read from the session handle - so the envelope never needs to grow a payload union and can
never smuggle secret bytes through the event queue.

Event kinds are appended, never renumbered. A host that does not recognise a kind must ignore it, which is what
makes an older host tolerate a newer library.

### 4. Struct versioning with `struct_size`

Every struct introduced from this frame on begins with `uint32_t struct_size`, which the caller sets to the
size of the struct it compiled against. The library:

- rejects `struct_size` below the minimum size it knows for that struct with the new
  `SC_STATUS_INVALID_STRUCT_SIZE`;
- accepts a larger `struct_size` and writes only the fields it knows, leaving the caller's trailing bytes
  untouched, so a newer host against an older library keeps working;
- never writes outside the declared size.

The three existing structs (`sc_version`, `sc_engine_options`, `sc_event`) keep their conformance-controlled
layouts and are extended only by adding new functions, never by appending fields to them.

### 5. Feature and capability negotiation

`sc_abi_features(uint64_t* out)` reports what the library's ABI provides (chunk primitives, struct-size
validation, capability query). `sc_engine_get_info(engine, sc_engine_info* out)` reports, in one versioned struct,
the ABI version, the engine lifecycle state, the library feature mask, and the engine's capability mask.

Capability bits are declared for every family up front - `TASK_HANDLES`, `PREVIEW_STREAM`, `SESSION`,
`RESOLUTION`, `DOWNLOAD_CONTROL`, `RANGE_STREAM`, `WORKSHOP` - so hosts can negotiate a family before writing
against it, but the library sets a bit only when that family is implemented. No bit is set on the strength of
a plan. A host that sees a clear bit must still handle typed `SC_STATUS_UNSUPPORTED` from a call whose
configuration the engine cannot serve (for example an unexpressible sort order).

### 6. Errors and redaction

`sc_status` remains the machine-readable outcome; `sc_last_error_message` remains diagnostic text. Error text
is assembled from static strings and typed error details only. It never contains caller bytes, credentials,
refresh or CDN tokens, signed URLs, account names, item titles, file names, or raw protocol material, and no
family may add an error path that does. Typed statuses are added per family rather than reusing
`SC_STATUS_INTERNAL` for conditions a host must distinguish.

### 7. Secrets and the storage boundary

Credentials are byte spans that exist only for the duration of a session entry point. The core never writes
them to disk, logs, fixtures, or the event queue. Session restore material is exported and imported only through
explicit calls, so the platform store stays a host responsibility: Android Keystore, Windows Credential
Manager, and Linux Secret Service remain platform adapters rather than SDK code. Refresh tokens returned for
restore are opaque blobs to the host and are never interpreted by it.

This supersedes the earlier reading of ADR 0020 Stage 2 that the SDK itself would own the platform stores: the
same evidence boundary is achieved with fewer platform implementations and no secret written by the core.

### 8. Threading

The handle registry is process-wide and synchronized; every call is safe from any thread, and a call on one
handle never blocks an unrelated handle. Because the core never calls host code, there are no re-entrancy or
thread-attach rules to document per binding. Cancellation is cooperative and observed at documented points;
`sc_task_cancel` and `sc_stream_cancel` are the only cancellation surfaces, and a cancelled task reports a
terminal cancelled event rather than an error string.

## Consequences

- The chunk primitives from ADR 0022 are unaffected; they are engine-independent content primitives and do not
  take part in the handle or event model until a family wraps them.
- `SC_STATUS_INVALID_STRUCT_SIZE` and `SC_STATUS_UNSUPPORTED` are added to the status set as additive values.
- Every family's ADR references this frame instead of restating ownership, redaction, or cancellation rules,
  and each family is an additive minor release.
- The bindings expose the frame directly: `sc_abi_features` and `sc_engine_get_info` are wrapped by C++, JNI/Kotlin,
  and Node, and the Android device harness asserts the negotiated masks.
- A family that cannot be expressed in this frame is a signal that the frame is wrong; it must be revised here
  rather than special-cased in one binding.

## Evidence Required

1. C layout and runtime conformance for the new struct and functions, including a `struct_size` smaller than
   the minimum, exactly the minimum, and larger than the library's struct.
2. A conformance test that inspects the diagnostic text of failing calls and asserts it carries none of the
   caller's bytes - the redaction rule is enforced, not just documented.
3. Concurrent calls from several threads into independent handles, to pin "safe from any thread".
4. The AAR device harness asserting `sc_abi_features` and the engine capability mask on the target device.
