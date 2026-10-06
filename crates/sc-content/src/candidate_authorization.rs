//! Fixed bounds for generation-fenced CDN authorization continuation.
//!
//! Policy knobs already exposed by [`crate::ContentOperationalPolicy`] keep their public struct-literal shape.
//! These generic safety bounds are intentionally private implementation policy.

/// The ordinary ContentServerDirectory response bound.
pub(crate) const CDN_DIRECTORY_MAX_RECORDS: u32 = 20;
/// Maximum authorization windows for one target, including its eager window.
pub(crate) const CDN_AUTHORIZATION_MAX_WINDOWS: usize = 4;
/// Maximum distinct token hosts authorized for one target.
pub(crate) const CDN_AUTHORIZATION_MAX_DISTINCT_HOSTS: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_continuation_bounds_match_the_operational_defaults() {
        assert_eq!(CDN_DIRECTORY_MAX_RECORDS, 20);
        assert_eq!(CDN_AUTHORIZATION_MAX_WINDOWS, 4);
        assert_eq!(CDN_AUTHORIZATION_MAX_DISTINCT_HOSTS, 8);
    }
}
