# ADR 0040: Recoverable Resolution And Continuous Transfer

Status: accepted

## Context

A device run exposed two related experience failures. An idempotent
`PublishedFile.GetDetails` read held the account session's operation/client locks until the generic
Unified Service deadline, after which host maintenance reconnected and a manual retry succeeded.
During a later download, the UI reported that it was waiting even though its input was only
whole-chunk durable progress. The fetch provider also refilled work in discrete bounded cohorts, so
one slow ordered chunk could leave otherwise usable fetch capacity idle.

The correction must keep the existing host ABI, durable serial commit, process governor, memory
bounds, cancellation, and checkpoint format. It must replace the faulty behavior rather than add a
second scheduler or a general actor framework beside it.

## Decision

The existing modules own the recovery and progress semantics behind their current interfaces:

- `PublishedFile.GetDetails` uses a 12-second stale-link deadline, bounded by any smaller host
  service-method deadline. A service deadline is a typed read timeout, not invalid input.
- Workshop content resolution may reconnect and replay that idempotent details read exactly once
  when its typed error is temporarily unavailable with automatic retry advice. No mutation or
  untyped failure is replayed.
- The private concurrent provider is a continuously refilled `SlidingWindowProvider`. It preserves
  plan-order consumption and serial durable commit, but dispatches the next pending key as soon as a
  governed slot is released instead of waiting for a cohort to drain.
- The run-scoped HTTP cancellation signal also owns one saturating received-body byte counter. The
  concrete HTTP adapter increments it for payload bytes, including duplicate attempt traffic.
  `NetworkProgress` updates task snapshots without advancing decoded, written, or committed bytes
  and without adding a C event ordinal.
- Chunk progress and network progress are monotonic when merged. Durable progress remains the only
  resumable progress.
- Android no longer infers `WAITING` from two seconds without a durable chunk. It keeps the task in
  downloading/receiving activity while aging only the displayed speed.

## Rejected alternatives

- A new general CM actor framework in this slice: the bounded typed recovery removes the observed
  user failure without duplicating the existing session family. A single-reader router remains a
  later replacement only if measurements show concurrent CM operations require it.
- Raising chunk concurrency: it does not correct cohort refill or progress semantics and weakens the
  accepted governor bounds.
- Out-of-order durable commit: it changes checkpoint and publication invariants and is unnecessary
  for keeping the network window full.
- A new public C event: existing snapshots already carry network bytes and throughput; changing the
  ABI is unnecessary.

## Consequences

A stale Workshop details link is detected and recovered inside one user operation instead of
requiring a manual retry after roughly a minute. Fetch capacity remains occupied across ordered
commit stalls, while UI speed can observe partial response-body progress. The design adds no new
host-facing lifecycle interface, scheduler family, checkpoint format, or C ABI symbol.

The account client still serializes one CM request with maintenance while that request is active,
but the affected idempotent read now has a narrow deadline and owns its one recovery attempt. If
future evidence shows that other concurrent CM operations need independent reads, the replacement
is a single-reader Job router, not another layer around these locks.
