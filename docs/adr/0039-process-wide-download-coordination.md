# ADR 0039: Process-wide Download Coordination

Status: accepted

## Context

The existing download engine bounds one task's chunk prefetch but cannot by itself make several simultaneous downloads fair or bound their aggregate payload memory. A caller may request several tasks, each with its own worker pool and CDN clients. A per-task concurrency number is therefore not a process resource policy.

The host-facing ABI already exposes stable task handles, states, progress counters, and pause/resume/cancel. Replacing that surface would break the current Android integration before the new execution host and durable command store are ready.

## Decision

Introduce one process-wide transfer coordinator inside `sc-download` and route every concurrent `DownloadEngine` run through it.

The coordinator:

- registers one opaque execution identity per running task;
- is the sole allocator of active fetch and estimated payload-byte permits;
- applies a global fetch ceiling and a smaller per-task ceiling;
- grants a new task its first eligible permit before allowing tasks that have ever started to expand when capacity is contested; startup eligibility is monotonic for the task permit lifetime and is not restored when its fetch window temporarily drains;
- charges checked encoded plus decoded bytes before dispatch and, when the final global fetch slot is contested, yields it to a live peer with fewer cumulatively charged bytes;
- uses linear `EncodedLease` → `DecodedLease` RAII ownership: leaving the network stage releases the active-fetch slot so the sliding window can refill, while the decoded lease retains the same byte charge through decode/verify/write; cancellation, errors, panic containment, and normal completion release each resource exactly once;
- never waits for a task's full requested concurrency while that task already owns partial capacity;
- retains the existing deterministic plan order and durable serial commit path.

The first slice keeps the existing provider, checkpoint, storage, C ABI, and Kotlin interfaces. The current `chunk_concurrency` value becomes a per-task request bounded by the coordinator, not a promise to allocate that many process resources.

High-rate progress remains coalesced; phase and terminal events remain lossless within the existing bounded event semantics. No public ABI layout changes are required by this slice.

## Resource policy

Initial defaults are conservative SDK safety ceilings rather than product tuning promises:

- up to eight provider-backed project pipelines may be admitted concurrently; an arriving ninth pipeline waits in the FIFO admission queue until one of those eight leaves;
- process-wide active fetches remain bounded at twelve across all admitted and registered tasks;
- per-task active fetches remain bounded at six, below the process ceiling;
- estimated encoded plus decoded payload bytes remain bounded process-wide at 64 MiB;
- a legal oversized chunk may run exclusively only when the coordinator has no other payload allocation, and remains subject to existing stage hard limits;
- queued plans and descriptors do not reserve payload buffers.

Later adaptive policy may change effective ceilings using host and transport telemetry, but it cannot exceed these hard bounds or bypass byte admission.

## Compatibility and migration

`DownloadEngine::run_concurrent*`, the provider-backed Rust task, `sc_download_start`, task status/events, JNI, and Kotlin task handles remain the compatibility seam. The new coordinator is implementation behind that seam.

A later slice may add durable command receipts and a single Android DownloadHost. Until then, the host remains responsible for durable user intent and process restart, while the SDK remains authoritative for chunk durability and task execution.

## Consequences

- Up to eight provider-backed downloads may execute their project pipelines concurrently while sharing bounded network and memory capacity; admission does not reserve fetch slots or payload bytes.
- Requested per-task concurrency may not be fully allocated under contention.
- Fairness may slightly reduce one task's peak throughput while peers are runnable.
- A central coordinator becomes critical code and requires deterministic concurrency, cancellation, and high-water tests.
- The existing checkpoint and publication invariants do not change: progress is reported only after durable commit.
