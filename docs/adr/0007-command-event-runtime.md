# ADR 0007: Command and Event Runtime

Status: accepted

## Decision

Tasks expose typed state/progress events. The runtime stores events in a bounded queue and reports
overflow explicitly; it never requires callers to parse log text. Cancellation is idempotent and
closing an owner propagates cancellation to child tasks.
