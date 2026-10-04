# ADR 0041: Redacted download preparation timings

## Status

Accepted.

## Context

The download task API exposed coarse phases and byte counters, but a host could not distinguish session/content authorization, manifest work, restart scanning, network receipt, file synchronization, and checkpoint synchronization. Host-side polling timestamps include scheduling delay and cannot locate latency inside the SDK. Diagnostics must not expose CDN hosts, authorization material, Depot Keys, paths, or content bytes.

## Decision

The append-only task-event vocabulary adds preparation timing kinds 19 through 30. Each event carries only cumulative monotonic microseconds since the current provider run began. Distinct kinds identify resolution start, Manifest Request Code, server directory, Depot Key, aggregate CDN authorization, manifest fetch/decode, execution admission, resume scan, first received network payload, first synchronized staging write, and first durable checkpoint.

The existing event transport and structure are unchanged. The C ABI minor version advances from 30 to 31. Existing semantic events retain their values: `MANIFEST_RESOLVED` still identifies an authorized decoded manifest, `CHUNK_PROGRESS` still carries committed bytes, and `CHECKPOINT_COMMITTED` remains byte-valued.

Download-engine milestone observers are optional additions; existing calls are wrappers that pass no observer. Timing callbacks carry only fixed stage ordinals. Cache hits may omit the internal network stages; the elapsed gap from resolution start to manifest resolution remains attributable to the calling task without replaying another task's stale timings. A resumed provider run establishes a new timing origin, so repeated preparation events represent a new attempt.

## Consequences

Hosts can calculate exact intra-SDK stage deltas without poll-latency distortion and can distinguish first network completion from first synchronized write and durable checkpoint. Event consumers must tolerate omitted stages for cache hits, fully resumed runs, failures, pause, and cancellation. The event bus remains bounded; diagnostic collection should drain events continuously, as WallHub does.

The public C/C++, Kotlin, and Node constant surfaces append the same ordinals. No secret or user-controlled material crosses the ABI.
