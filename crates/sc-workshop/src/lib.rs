//! Platform-neutral Workshop domain models and an injected service boundary.
//!
//! This crate contains no Steam protocol, schema, HTTP, credential storage, or platform code.
//! Providers translate an approved source into these models and explicitly report unavailable
//! fields, authorization requirements, source fallback, and rate-limit advice.

#![forbid(unsafe_code)]

mod client;
mod error;
mod model;
mod pager;
mod retry;

pub use client::{BoxFuture, WorkshopClient, WorkshopProvider};
pub use error::{
    ErrorContext, RetryAdvice, SecretString, WorkshopError, WorkshopErrorCode, WorkshopResult,
};
pub use model::*;
pub use pager::{
    collect_pages, collect_pages_by, WorkshopCollection, WorkshopItem, WorkshopPaginationCollector,
    WorkshopPaginationLimits,
};
pub use retry::{RateLimitGate, RetryDecision, StopReason, WorkshopRetryPolicy};

#[cfg(test)]
mod tests;
