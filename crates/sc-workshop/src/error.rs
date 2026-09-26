use crate::{DataSource, WorkshopCapability};
use sc_types::WorkshopId;
use std::fmt;

/// Stable Workshop-specific error families.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WorkshopErrorCode {
    InvalidInput,
    LimitExceeded,
    AuthenticationRequired,
    AccessDenied,
    NotFound,
    Unsupported,
    RateLimited,
    TemporarilyUnavailable,
    Cancelled,
    ProviderContractViolation,
    Internal,
}

impl WorkshopErrorCode {
    /// Returns the stable identifier used by diagnostics and future bindings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid_input",
            Self::LimitExceeded => "limit_exceeded",
            Self::AuthenticationRequired => "authentication_required",
            Self::AccessDenied => "access_denied",
            Self::NotFound => "not_found",
            Self::Unsupported => "unsupported",
            Self::RateLimited => "rate_limited",
            Self::TemporarilyUnavailable => "temporarily_unavailable",
            Self::Cancelled => "cancelled",
            Self::ProviderContractViolation => "provider_contract_violation",
            Self::Internal => "internal",
        }
    }
}

impl fmt::Display for WorkshopErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Typed retry guidance, including server rate-limit advice.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RetryAdvice {
    Never,
    Immediately,
    AfterDelay { delay_ms: u64 },
    AfterRateLimit { retry_after_ms: u64 },
    AfterAuthentication,
}

impl RetryAdvice {
    /// Returns whether the retry can be performed without user interaction.
    pub const fn is_automatic(self) -> bool {
        matches!(
            self,
            Self::Immediately | Self::AfterDelay { .. } | Self::AfterRateLimit { .. }
        )
    }
}

/// Sanitized, structured context that cannot carry credentials or URLs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ErrorContext {
    pub operation: Option<WorkshopCapability>,
    pub item_id: Option<WorkshopId>,
    pub source: Option<DataSource>,
}

/// A stable error that callers can handle without parsing its display text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopError {
    pub code: WorkshopErrorCode,
    pub summary: &'static str,
    pub retry: RetryAdvice,
    pub context: ErrorContext,
    /// The service's own result code, when the failure came from an answer rather than from this process.
    ///
    /// The number is a protocol code, never a message or a payload. It is carried because the summary alone
    /// cannot say *why* a service refused: a rate limit, a missing right, and an unknown identity all read
    /// the same, and a host diagnosing one of them from a device log needs the number the service sent.
    pub service_result: Option<i32>,
}

impl WorkshopError {
    /// Creates an error with sanitized structured context only.
    pub const fn new(code: WorkshopErrorCode, summary: &'static str, retry: RetryAdvice) -> Self {
        Self {
            code,
            summary,
            retry,
            context: ErrorContext {
                operation: None,
                item_id: None,
                source: None,
            },
            service_result: None,
        }
    }

    /// Adds the service's own result code for a failure that came from an answer.
    pub const fn with_service_result(mut self, result: Option<i32>) -> Self {
        self.service_result = result;
        self
    }

    /// Adds the operation that failed.
    pub const fn with_operation(mut self, operation: WorkshopCapability) -> Self {
        self.context.operation = Some(operation);
        self
    }

    /// Adds a non-secret Workshop identity.
    pub const fn with_item(mut self, item_id: WorkshopId) -> Self {
        self.context.item_id = Some(item_id);
        self
    }

    /// Adds the source that reported the failure.
    pub const fn with_source(mut self, source: DataSource) -> Self {
        self.context.source = Some(source);
        self
    }

    /// Constructs a stable rate-limit error with explicit retry timing.
    pub const fn rate_limited(retry_after_ms: u64, source: DataSource) -> Self {
        Self::new(
            WorkshopErrorCode::RateLimited,
            "Workshop provider rate limit reached",
            RetryAdvice::AfterRateLimit { retry_after_ms },
        )
        .with_source(source)
    }
}

impl fmt::Display for WorkshopError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.summary)?;
        // A service refusal carries the code the service sent, because the summary it maps to is necessarily
        // one sentence for several different refusals. This is the one field a device log needs to tell them
        // apart, and it is a protocol number rather than any part of the answer.
        match self.service_result {
            Some(result) => write!(formatter, " (service result {result})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for WorkshopError {}

/// Result alias for Workshop operations.
pub type WorkshopResult<T> = Result<T, WorkshopError>;

/// An externally supplied secret whose formatting never exposes its value.
#[derive(Eq, PartialEq)]
pub struct SecretString(Vec<u8>);

impl SecretString {
    /// Wraps a non-empty secret after rejecting control characters.
    pub fn new(value: impl Into<String>) -> WorkshopResult<Self> {
        let value = value.into();
        if value.is_empty() || value.chars().any(char::is_control) {
            return Err(WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "authorization secret is invalid",
                RetryAdvice::Never,
            ));
        }
        Ok(Self(value.into_bytes()))
    }

    /// Exposes the value only to an authorization adapter that must consume it.
    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.0).expect("SecretString is constructed from UTF-8")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretString([REDACTED])")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_refusal_prints_the_code_the_service_sent() {
        // One sentence covers several different refusals, so the number the service sent is the only thing
        // that tells a rate limit from a missing right in a device log. A failure this process raised has no
        // number, and must not print one.
        let refused = WorkshopError::new(
            WorkshopErrorCode::AccessDenied,
            "the service refused the request",
            RetryAdvice::Never,
        )
        .with_service_result(Some(15));
        assert_eq!(
            refused.to_string(),
            "access_denied: the service refused the request (service result 15)"
        );
        assert!(refused.service_result.is_some());

        let local = WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the request was refused before it was sent",
            RetryAdvice::Never,
        );
        assert_eq!(
            local.to_string(),
            "invalid_input: the request was refused before it was sent"
        );
        assert!(local.service_result.is_none());
    }
}
