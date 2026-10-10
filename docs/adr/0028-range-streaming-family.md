# 0028. Range streaming family

- Status: Accepted
- Date: 2026-09-23
- Supersedes: nothing
- Related: ADR 0016 (composition root), ADR 0022 (chunk ABI slice), ADR 0024 (host-facing ABI
  frame), ADR 0025 (session family and bootstrap), ADR 0026 (content resolution and download
  control), ADR 0027 (host-supplied CM proxy)

## Context

A player does not want a depot downloaded. It wants a byte range of one file, served quickly, from
the same authorized chunk pipeline the download plane already uses, and it wants to ask again for a
different range as playback moves. The SDK already had the two halves of that - `sc-stream`'s bounded
read-through `RangeStream` with its own cache, and the download plane's resolver plus bounded chunk
source - but the host-facing ABI only exposed a *preview* stream: a caller-owned in-memory buffer
capped at 16 MiB. The `RANGE_STREAM` capability bit was reserved and never set, because nothing behind
it existed.

## Decision

The engine can open a **depot-backed range stream over one manifest file**, and the capability bit
becomes real exactly when the engine can authorize content.

- `sc_stream_open(engine, request, out)` takes a versioned `sc_stream_request`: app, depot, manifest,
  the file path, an optional cache capacity, and an optional per-chunk retry ceiling. This is the
  first release of the struct, so the whole declared size is required - a caller either knows this
  family or does not call it.
- The engine must have a session-backed data plane (`stream_plane`), which is the same resolver and
  the same chunk-source factory the download provider holds. `ENGINE_CAPABILITIES` gains
  `RANGE_STREAM` only when that plane exists, so a host negotiates instead of discovering the gap at
  the first read.
- The file must be one the **decoded manifest** describes, matched exactly. There is no path
  traversal surface and no way to stream a file the depot does not contain.
- Reads reuse the existing `sc_stream_read(handle, position, buffer, capacity, written)` contract:
  caller-owned buffer, absolute position, bytes written. A read past the end of the file is a
  zero-length success, exactly like the preview body, so a player learns the file ended rather than
  receiving an error. A closed or cancelled stream reports `SC_STATUS_CLOSED`.
- `sc_content::open_content_range_stream` is the composition root: it resolves the content through the
  session, finds the file, opens the bounded source, and builds the stream. It never exposes a Depot
  Key, a CDN token, or a URL, and its failures are typed
  (`ContentStreamError::{Resolution, UnknownFile, UnsafePath, Source, InvalidConfiguration}`).
- Because a factory-opened source is an exclusive `ChunkSource` and a range stream is read
  repeatedly, one `SharedOpenedSource` wraps it behind a lock. Both stream bodies - preview and depot -
  live in the same registry entry, so one handle family and one read call serve both.

## Consequences

- A host reads video or any large file without downloading a depot, and the reads share the SDK's own
  cache instead of a second one the host maintains.
- Android is the first consumer through the Kotlin binding (`openRangeStream` / `DepotRangeStream`),
  which mirrors the preview stream's shape so the product adapter has one pattern for both.
- The preview family stays: it is the test and smoke path that needs no network at all.
- The ABI minor becomes 6 and the preview AAR 0.1.9, because a symbol was added.
- A host that wants to *write* the streamed bytes to disk still uses the download family; streaming and
  downloading share the source and the cache but not their publication contracts.

## Evidence Required

1. Unit tests in `sc-content` (done): ranges served from a two-file manifest with a cache hit on a
   repeated range, a range past the end refused as a typed error, and unknown or unsafe paths typed as
   failures that carry no host path.
2. FFI tests (done): the request is validated before the capability check (missing path, short struct,
   zero app/depot), an engine without a data plane reports `SC_STATUS_UNSUPPORTED` and hands out no
   handle, and the preview body still reads through the shared path.
3. C ABI conformance (done): the new struct's layout offsets, the symbol allowlist entry, and runtime
   checks for the validation order and a missing data plane.
4. Live device evidence: Android reading a real depot file through this family is the remaining input,
   and it follows the same pattern as the download A/B - one item, one file, compared against the
   product's current playback path.

## Clarification 2026-09-25: the stream open reuses the resolution it needs

The device reading that reached this family logged
`SteamVideoStream: playback served by=steam-content-sdk app=431960 depot=431960` and then failed at a
resolution stage, because opening a stream resolves the identity again - and the adapter had already resolved
it twice for the same playback (the item itself and the manifest listing). The stream open now shares one
resolution per identity with the download arm through `CachedResolver` (ADR 0026, "One identity resolves once
per operation"), so the Manifest Request Code is asked for once instead of three times. `sc_stream_open`
itself is unchanged: a host still hands in an App, depot, manifest, and in-manifest path, and still receives a
handle that carries no key, token, or URL.

## Device reading 2026-09-25: a real depot file, streamed

The remaining input this family's evidence asked for has been read. On AAR 0.1.41 + application `28e9279`, a
video Workshop item's play affordance opened a stream over its in-manifest file and ExoPlayer played it:
`SteamVideoStream: playback served by=steam-content-sdk app=431960 depot=431960`, the player reporting
`00:15 / 00:30`, a seek that advanced the picture, and a clean release on leaving the screen. Two shape rules
had to agree with the decoder before that line was reachable: the stream orders a file's chunks by offset
(a live manifest lists them as a rotation), and the plane opens the **decoding** source for this arm while the
download arm gets the encoded one. Both are recorded in `progress.md` §CD5g.

## Clarification 2026-10-09: bounded concurrent rolling preview

A player read and speculative playback demand must not serialize network and decode work behind the stream
registry mutex. Depot stream registry bodies therefore retain an `Arc` and release their state guard before
calling the range stream. The range stream owns one shared byte-bounded LRU, an in-flight map keyed by chunk,
and up to four speculative workers. Foreground reads join only a matching in-flight chunk; normal cursor
advancement preserves the current generation, while explicit demand cancellation/seek advances it and rejects
stale completion. Playback demand never enters the durable or complete-file publication path.

Hosts can read bounded cumulative `sc_stream_telemetry` through `sc_stream_get_telemetry`: fetch outcomes,
in-flight deduplication, foreground waits, stale completions, timing counters, and cache hit/miss/eviction
counts. The fields are counters and durations only and expose no account, host, URL, token, path, or chunk
identity. This append-only symbol raises the ABI minor to 38; layout, symbol, C-name, runtime, JNI, and Kotlin
binding conformance are required evidence.

## Clarification 2026-10-10: atomic typed reads and privacy-safe provider families

A host must not parse diagnostic prose to decide whether playback may replace a stream. ABI minor 40 therefore
adds `sc_stream_read_ex` alongside the unchanged legacy read. Its versioned result atomically binds written
bytes, one append-only failure ordinal, the stream generation, and a CDN provider-family ordinal to the same
read. Detailed text remains bounded human diagnostics; it is not a retry contract. Existing snapshot and
telemetry prefixes remain accepted, while their appended tails add contiguous cached bytes from the demand
cursor and separate foreground-fetch counts/timings.

The provider family is classified inside the validated CDN candidate boundary only after a successful fetch.
No hostname, authority, IP address, URL, path, query, token, header, certificate detail, or proxy address crosses
the public boundary. Provider-specific aliases are matched before generic Steam suffixes and the host receives
only a stable family ordinal suitable for localized UI such as `Huawei Cloud`, `Alibaba Cloud`, `Valve`, or
`Fastly`. The ordinal is diagnostic display data and must never be used as an authorization identity.

Speculative reads use a process-wide fixed executor with per-stream admission and fair queues instead of one OS
thread per chunk. The existing four-job stream ceiling, foreground bypass, decoded-byte reservation, generation
fence, and bounded close semantics remain mandatory.
