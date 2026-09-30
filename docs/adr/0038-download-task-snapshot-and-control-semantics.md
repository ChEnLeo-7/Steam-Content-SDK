# ADR 0038: Download Task Snapshot and Control Semantics

Status: accepted

## Context

Download events are bounded and advisory progress events may be coalesced, but hosts also need a coherent current view that does not depend on retaining every event. The original `sc_task_status` exposed counters and state but no change identity, current throughput, or explicit indication that response content had arrived. Pause, resume, and cancel calls also return before cooperative work necessarily reaches a durable boundary, so treating a successful call as a settled state is incorrect.

## Decision

A download task exposes a coherent snapshot with a monotonically increasing `revision`. Revision zero is the initial queued snapshot. The revision increases whenever applying a task event changes snapshot-visible state, progress, throughput, first-content visibility, or failure. Re-reading an unchanged task preserves the revision.

The snapshot reports `network_bytes_per_second` from the latest throughput sample and `first_content_received` once positive network-byte progress has been observed. The visibility flag is monotonic for the task lifetime. Progress counters that describe decoded output (`decoded`, `written`, and `committed`) are capped by a known non-zero decoded total in snapshots; raw network, cache, and duplicate accounting remain explicit counters rather than percentages.

`Queued` means the provider run exists but has not reported work. `Resolving` begins only when the provider reports resolution. `Downloading` begins only immediately before transfer execution. Terminal and paused states are settled only when their corresponding provider/manager events have been applied.

Pause, resume, and cancel are request/acceptance operations. Success means the request was accepted, not that work has settled. A caller observes settlement through a later snapshot revision/state or the corresponding typed event. Invalid or terminal controls are refused rather than reported as acted upon. Repeated cancellation remains idempotently accepted for compatibility.

## C ABI compatibility

ABI minor 30 appends these fields to `sc_task_status`, in order:

- `uint64_t revision`
- `uint64_t network_bytes_per_second`
- `uint32_t first_content_received`
- `uint32_t reserved`

The original 72-byte prefix and every existing offset retain their meaning. `sc_task_get_status` accepts the original prefix size and copies at most the caller-declared size; callers negotiating minor 30 and providing the extended size receive the appended fields. No symbol, signature, ordinal, or ownership rule changes.

Kotlin/JNI exposes the three values as additions to `SteamDownloadTask.Status`. The Android application is not part of this decision.
