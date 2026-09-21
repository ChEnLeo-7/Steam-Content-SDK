//! Rate-limit and retry semantics over the Workshop provider seam.
//!
//! A provider reports typed [`RetryAdvice`] on every failure. This module is where a caller turns that
//! advice into a decision, in two pieces that are both pure:
//!
//! * [`WorkshopRetryPolicy`] bounds the attempts one operation may cost and turns one error into one
//!   [`RetryDecision`], so a provider that keeps answering `rate_limited` can never make a caller spin.
//! * [`RateLimitGate`] remembers the earliest time a source may be asked again, so a caller that does
//!   sleep waits at least as long as the server asked instead of guessing.
//!
//! Neither type sleeps, spawns, or reads a clock: the caller supplies the monotonic millisecond it
//! already has. That keeps the policy testable without a timer and keeps this crate free of a runtime
//! dependency. When the server's own reopening time is further away than the caller is willing to hold
//! the operation open, the decision is to stop rather than to wait less than instructed - the gate keeps
//! the earlier reopening time, and a later call can consult it.

use crate::{RetryAdvice, WorkshopError};

/// The bounds one caller places on retrying a failed Workshop operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkshopRetryPolicy {
    /// Greatest number of attempts one operation may cost, including the first.
    ///
    /// Zero is invalid rather than meaning "no attempts": a policy that cannot make one attempt would
    /// silently turn every call into a failure. [`Self::is_valid`] reports it and [`Self::none`] is the
    /// supported way to ask for a single attempt.
    pub max_attempts: u32,
    /// Ceiling on the delay this policy will hold an operation open for.
    ///
    /// It applies to the caller's own advice and to the server's: a delay above it is refused with
    /// [`StopReason::RateLimitExceedsCeiling`] instead of being silently shortened.
    pub max_delay_ms: u64,
}

impl Default for WorkshopRetryPolicy {
    fn default() -> Self {
        // Three attempts and a one-minute ceiling: enough to ride out a transient fault, never enough to
        // sit on a rate limit that outlasts the operation.
        Self {
            max_attempts: 3,
            max_delay_ms: 60_000,
        }
    }
}

impl WorkshopRetryPolicy {
    /// A policy that makes exactly one attempt and never retries.
    pub const fn none() -> Self {
        Self {
            max_attempts: 1,
            max_delay_ms: 0,
        }
    }

    /// Returns whether the policy can make at least one attempt.
    pub const fn is_valid(&self) -> bool {
        self.max_attempts > 0
    }

    /// Decides what to do after `attempts` attempts have failed with `error`.
    ///
    /// `attempts` counts failures already observed, so the ceiling is reached when it is no smaller than
    /// [`Self::max_attempts`]. The error's advice decides retryability: `Never` stops as
    /// [`StopReason::NotRetryable`], and `AfterAuthentication` stops as
    /// [`StopReason::RequiresInteraction`] because no unattended retry can satisfy it.
    pub fn decide(&self, attempts: u32, error: &WorkshopError) -> RetryDecision {
        if attempts >= self.max_attempts {
            return RetryDecision::stop(StopReason::AttemptsExhausted);
        }
        let attempt = attempts.saturating_add(1);
        match error.retry {
            RetryAdvice::Never => RetryDecision::stop(StopReason::NotRetryable),
            RetryAdvice::AfterAuthentication => {
                RetryDecision::stop(StopReason::RequiresInteraction)
            }
            RetryAdvice::Immediately => RetryDecision::Retry {
                delay_ms: 0,
                attempt,
            },
            RetryAdvice::AfterDelay { delay_ms } => explicit_delay(delay_ms, attempt, self),
            RetryAdvice::AfterRateLimit { retry_after_ms } => {
                explicit_delay(retry_after_ms, attempt, self)
            }
        }
    }
}

/// Applies the caller's ceiling to a delay that came from the error.
///
/// A delay the caller is not willing to wait is refused rather than shortened: waiting less than the
/// server asked would ignore its instruction, and the gate keeps the reopening time for a later call.
fn explicit_delay(delay_ms: u64, attempt: u32, policy: &WorkshopRetryPolicy) -> RetryDecision {
    if delay_ms > policy.max_delay_ms {
        return RetryDecision::stop(StopReason::RateLimitExceedsCeiling);
    }
    RetryDecision::Retry { delay_ms, attempt }
}

/// What a caller should do with a failed Workshop operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryDecision {
    /// Ask the provider again after `delay_ms` milliseconds, as attempt `attempt`.
    Retry {
        /// Milliseconds to wait first. Zero means the advice allowed an immediate retry.
        delay_ms: u64,
        /// Which attempt the retry would be, counting the first attempt as one.
        attempt: u32,
    },
    /// Do not ask again, for the reported reason.
    Stop {
        /// Why a retry was refused.
        reason: StopReason,
    },
}

impl RetryDecision {
    /// Returns whether the decision is to retry.
    pub const fn is_retry(self) -> bool {
        matches!(self, Self::Retry { .. })
    }

    /// Returns the delay the decision asks for, or zero when it stops.
    pub const fn delay_ms(self) -> u64 {
        match self {
            Self::Retry { delay_ms, .. } => delay_ms,
            Self::Stop { .. } => 0,
        }
    }

    /// Creates a stop decision.
    pub const fn stop(reason: StopReason) -> Self {
        Self::Stop { reason }
    }
}

/// Why a retry was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopReason {
    /// The caller's own attempt ceiling is reached.
    AttemptsExhausted,
    /// The error's advice says another attempt cannot help.
    NotRetryable,
    /// The error needs the user's own interaction before an attempt could succeed.
    RequiresInteraction,
    /// The error asked for a longer wait than this policy will hold the operation open.
    RateLimitExceedsCeiling,
}

/// Remembers the earliest time a rate-limited source may be asked again.
///
/// The gate never counts down by itself; a caller passes the same monotonic millisecond it uses
/// elsewhere. Recording a second rate-limit answer keeps the later reopening time, so a source that
/// answers twice cannot talk a caller into asking earlier than its longest instruction allowed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RateLimitGate {
    open_at_ms: Option<u64>,
}

impl RateLimitGate {
    /// Creates an open gate.
    pub const fn new() -> Self {
        Self { open_at_ms: None }
    }

    /// Records a rate-limit answer observed at `now_ms` asking for `retry_after_ms`.
    pub fn record_rate_limit(&mut self, now_ms: u64, retry_after_ms: u64) {
        let open_at = now_ms.saturating_add(retry_after_ms);
        self.open_at_ms = Some(match self.open_at_ms {
            Some(current) => current.max(open_at),
            None => open_at,
        });
    }

    /// Returns whether the source may be asked at `now_ms`.
    pub fn is_open(&self, now_ms: u64) -> bool {
        match self.open_at_ms {
            Some(open_at) => now_ms >= open_at,
            None => true,
        }
    }

    /// Returns milliseconds until the gate opens, or zero when it is already open.
    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        match self.open_at_ms {
            Some(open_at) => open_at.saturating_sub(now_ms),
            None => 0,
        }
    }

    /// Opens the gate, as after a call that succeeded.
    pub fn clear(&mut self) {
        self.open_at_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DataSource, WorkshopErrorCode};

    fn rate_limited(retry_after_ms: u64) -> WorkshopError {
        WorkshopError::rate_limited(retry_after_ms, DataSource::WebApi)
    }

    fn unavailable() -> WorkshopError {
        WorkshopError::new(
            WorkshopErrorCode::TemporarilyUnavailable,
            "provider is temporarily unavailable",
            RetryAdvice::AfterDelay { delay_ms: 250 },
        )
    }

    #[test]
    fn transient_advice_is_retried_with_its_own_delay() {
        let policy = WorkshopRetryPolicy::default();
        assert_eq!(
            policy.decide(0, &unavailable()),
            RetryDecision::Retry {
                delay_ms: 250,
                attempt: 1
            }
        );
        assert_eq!(
            policy.decide(0, &rate_limited(1_500)),
            RetryDecision::Retry {
                delay_ms: 1_500,
                attempt: 1
            }
        );
        assert_eq!(
            policy.decide(2, &rate_limited(0)),
            RetryDecision::Retry {
                delay_ms: 0,
                attempt: 3
            }
        );
    }

    #[test]
    fn a_retry_is_refused_once_the_attempt_ceiling_is_reached() {
        let policy = WorkshopRetryPolicy::default();
        assert_eq!(
            policy.decide(3, &unavailable()),
            RetryDecision::stop(StopReason::AttemptsExhausted)
        );
        assert_eq!(
            WorkshopRetryPolicy::none().decide(1, &unavailable()),
            RetryDecision::stop(StopReason::AttemptsExhausted)
        );
    }

    #[test]
    fn advice_that_needs_a_person_or_cannot_help_stops_immediately() {
        let policy = WorkshopRetryPolicy::default();
        let permanent = WorkshopError::new(
            WorkshopErrorCode::AccessDenied,
            "the account may not read this item",
            RetryAdvice::Never,
        );
        let challenge = WorkshopError::new(
            WorkshopErrorCode::AuthenticationRequired,
            "the provider requires a fresh authentication",
            RetryAdvice::AfterAuthentication,
        );
        assert_eq!(
            policy.decide(0, &permanent),
            RetryDecision::stop(StopReason::NotRetryable)
        );
        assert_eq!(
            policy.decide(0, &challenge),
            RetryDecision::stop(StopReason::RequiresInteraction)
        );
    }

    #[test]
    fn a_rate_limit_longer_than_the_ceiling_is_never_shortened() {
        let policy = WorkshopRetryPolicy {
            max_attempts: 4,
            max_delay_ms: 1_000,
        };
        assert_eq!(
            policy.decide(0, &rate_limited(1_000)),
            RetryDecision::Retry {
                delay_ms: 1_000,
                attempt: 1
            }
        );
        assert_eq!(
            policy.decide(0, &rate_limited(1_001)),
            RetryDecision::stop(StopReason::RateLimitExceedsCeiling)
        );
        assert_eq!(
            policy.decide(0, &unavailable()),
            RetryDecision::Retry {
                delay_ms: 250,
                attempt: 1
            }
        );
    }

    #[test]
    fn an_invalid_policy_is_reported_rather_than_hiding_a_failure() {
        assert!(WorkshopRetryPolicy::default().is_valid());
        assert!(!WorkshopRetryPolicy {
            max_attempts: 0,
            max_delay_ms: 0
        }
        .is_valid());
    }

    #[test]
    fn the_gate_opens_exactly_when_the_server_allowed_the_next_call() {
        let mut gate = RateLimitGate::new();
        assert!(gate.is_open(0));
        assert_eq!(gate.remaining_ms(0), 0);

        gate.record_rate_limit(1_000, 5_000);
        assert!(!gate.is_open(5_999));
        assert_eq!(gate.remaining_ms(5_999), 1);
        assert!(gate.is_open(6_000));
        assert_eq!(gate.remaining_ms(6_000), 0);

        // A shorter later answer cannot make the gate open earlier than the first one allowed.
        gate.record_rate_limit(6_000, 100);
        assert!(!gate.is_open(6_050));
        assert!(gate.is_open(6_100));

        gate.clear();
        assert!(gate.is_open(6_050));
    }

    #[test]
    fn the_gate_saturates_instead_of_wrapping() {
        let mut gate = RateLimitGate::new();
        // The reopening time is the saturated sum, not a wrapped one: a wrap would leave the gate open at
        // once, and this reading shows it closed for every instant below the greatest representable one.
        gate.record_rate_limit(1, u64::MAX);
        assert_eq!(gate.remaining_ms(0), u64::MAX);
        assert!(!gate.is_open(u64::MAX - 1));
        assert!(gate.is_open(u64::MAX));
        assert_eq!(gate.remaining_ms(u64::MAX), 0);
    }
}
