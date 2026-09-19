# ADR 0003: Runtime and Async Boundary

Status: accepted

## Decision

The core data models and deterministic depot/download algorithms are synchronous and runtime-free.
The runtime layer may provide Tokio-backed task orchestration, but no Rust Future or Stream crosses
the native ABI. FFI uses commands, opaque handles, and an event queue.

## Consequences

Fixture and fault tests remain deterministic and cheap. Platform integrations can choose their own
threading model while the shared runtime owns cancellation and task lifetime.
