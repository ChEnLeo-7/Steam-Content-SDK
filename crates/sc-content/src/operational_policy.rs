//! Validated operational bounds for the session-backed content plane.

use std::fmt;
use std::time::Duration;

/// Absolute ceiling for an in-memory resolution cache.
pub const MAX_POLICY_RESOLUTION_CACHE_ENTRIES: usize = 256;
/// Absolute ceiling for any policy TTL or network timeout.
pub const MAX_POLICY_DURATION: Duration = Duration::from_secs(24 * 60 * 60);
/// Maximum throughput assumption accepted by deadline arithmetic.
pub const MAX_POLICY_MINIMUM_THROUGHPUT_BYTES_PER_SECOND: u64 = 1024 * 1024 * 1024;
/// Absolute ceiling for each startup-material map.
pub const MAX_POLICY_STARTUP_CACHE_ENTRIES: usize = 4_096;
/// Absolute ceiling for durable manifest-cache bytes.
pub const MAX_POLICY_MANIFEST_CACHE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Absolute ceiling for entries inspected during manifest-cache eviction.
pub const MAX_POLICY_MANIFEST_SCAN_ENTRIES: u32 = 4_000_000;
/// Absolute ceiling for any one configured download-stage buffer.
pub const MAX_POLICY_STAGE_BUFFER_BYTES: u64 = 1024 * 1024 * 1024;
/// Absolute ceiling for eagerly authorized distinct CDN hosts.
pub const MAX_POLICY_EAGER_CDN_HOSTS: usize = 16;
/// Absolute ceiling for candidate authorizations retained in one target.
pub const MAX_POLICY_CDN_AUTHORIZATIONS: usize = 256;
/// Maximum accepted Workshop branch token length.
pub const MAX_WORKSHOP_BRANCH_BYTES: usize = 64;

/// A validated, host-selectable policy for bounded content operations.
///
/// Fields are public so Rust hosts can construct a policy with ordinary struct update syntax. The canonical
/// session builder calls [`Self::validate`] before creating providers, so an invalid value never reaches network
/// or cache code. [`Default`] preserves the SDK's established behavior.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentOperationalPolicy {
    pub workshop_branch: String,
    pub resolution_cache_capacity: usize,
    pub resolution_cache_ttl: Duration,
    pub workshop_facts_ttl: Duration,
    pub directory_fresh_ttl: Duration,
    pub directory_stale_ttl: Duration,
    pub startup_cache_entries: usize,
    pub manifest_cache_bytes: u64,
    pub manifest_cache_scan_entries: u32,
    pub manifest_network_timeouts: sc_cdn::TimeoutPolicy,
    pub manifest_proxy_network_timeouts: sc_cdn::TimeoutPolicy,
    pub chunk_network_timeouts: sc_cdn::TimeoutPolicy,
    pub stream_network_timeouts: sc_cdn::TimeoutPolicy,
    pub transport_pool: sc_cdn::HttpTransportPoolConfig,
    pub download_retry: sc_download::TransientRetryPolicy,
    pub download_budgets: sc_download::StageBudgets,
    pub cdn_eager_host_count: usize,
    pub cdn_total_authorizations: usize,
}

impl Default for ContentOperationalPolicy {
    fn default() -> Self {
        let manifest_network_timeouts = sc_cdn::TimeoutPolicy {
            connect: Duration::from_secs(10),
            headers: Duration::from_secs(5),
            first_byte: Duration::from_secs(20),
            no_progress: Duration::from_secs(30),
            total_base: Duration::from_secs(30),
            minimum_throughput_bytes_per_second: 1024 * 1024,
            total_slack: Duration::from_secs(10),
        };
        let manifest_proxy_network_timeouts = sc_cdn::TimeoutPolicy {
            connect: Duration::from_secs(5),
            headers: Duration::from_secs(5),
            first_byte: Duration::from_secs(25),
            no_progress: Duration::from_secs(30),
            total_base: Duration::from_secs(30),
            minimum_throughput_bytes_per_second: 1024 * 1024,
            total_slack: Duration::from_secs(10),
        };
        let chunk_network_timeouts = sc_cdn::TimeoutPolicy {
            no_progress: Duration::from_secs(8),
            ..sc_cdn::TimeoutPolicy::default()
        };
        Self {
            workshop_branch: "public".to_owned(),
            resolution_cache_capacity: 4,
            resolution_cache_ttl: Duration::from_secs(5 * 60),
            workshop_facts_ttl: Duration::from_secs(15 * 60),
            directory_fresh_ttl: Duration::from_secs(5 * 60),
            directory_stale_ttl: Duration::from_secs(30 * 60),
            startup_cache_entries: 32,
            manifest_cache_bytes: 64 * 1024 * 1024,
            manifest_cache_scan_entries: 1_000_000,
            manifest_network_timeouts,
            manifest_proxy_network_timeouts,
            chunk_network_timeouts,
            stream_network_timeouts: sc_cdn::TimeoutPolicy {
                no_progress: Duration::from_secs(2),
                total_base: Duration::from_secs(3),
                minimum_throughput_bytes_per_second: 1024 * 1024,
                total_slack: Duration::from_secs(2),
                ..sc_cdn::TimeoutPolicy::default()
            },
            transport_pool: sc_cdn::HttpTransportPoolConfig::default(),
            download_retry: sc_download::TransientRetryPolicy::default(),
            download_budgets: sc_download::StageBudgets::default(),
            cdn_eager_host_count: 2,
            cdn_total_authorizations: 64,
        }
    }
}

/// Why an operational policy was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentOperationalPolicyError {
    field: &'static str,
}

impl ContentOperationalPolicyError {
    pub const fn field(&self) -> &'static str {
        self.field
    }
}

impl fmt::Display for ContentOperationalPolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "content operational policy field {} is invalid",
            self.field
        )
    }
}

impl std::error::Error for ContentOperationalPolicyError {}

impl ContentOperationalPolicy {
    /// Validates all caller-controlled values against fixed absolute ceilings.
    pub fn validate(&self) -> Result<(), ContentOperationalPolicyError> {
        let invalid = |field| ContentOperationalPolicyError { field };
        if self.workshop_branch.is_empty()
            || self.workshop_branch.len() > MAX_WORKSHOP_BRANCH_BYTES
            || !self
                .workshop_branch
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(invalid("workshop_branch"));
        }
        if self.resolution_cache_capacity == 0
            || self.resolution_cache_capacity > MAX_POLICY_RESOLUTION_CACHE_ENTRIES
        {
            return Err(invalid("resolution_cache_capacity"));
        }
        for (field, value) in [
            ("resolution_cache_ttl", self.resolution_cache_ttl),
            ("workshop_facts_ttl", self.workshop_facts_ttl),
            ("directory_fresh_ttl", self.directory_fresh_ttl),
            ("directory_stale_ttl", self.directory_stale_ttl),
        ] {
            if value.is_zero() || value > MAX_POLICY_DURATION {
                return Err(invalid(field));
            }
        }
        if self.directory_stale_ttl < self.directory_fresh_ttl {
            return Err(invalid("directory_stale_ttl"));
        }
        if self.startup_cache_entries == 0
            || self.startup_cache_entries > MAX_POLICY_STARTUP_CACHE_ENTRIES
        {
            return Err(invalid("startup_cache_entries"));
        }
        if self.manifest_cache_bytes == 0
            || self.manifest_cache_bytes > MAX_POLICY_MANIFEST_CACHE_BYTES
        {
            return Err(invalid("manifest_cache_bytes"));
        }
        if self.manifest_cache_scan_entries == 0
            || self.manifest_cache_scan_entries > MAX_POLICY_MANIFEST_SCAN_ENTRIES
        {
            return Err(invalid("manifest_cache_scan_entries"));
        }
        if self.transport_pool.validate().is_err() {
            return Err(invalid("transport_pool"));
        }
        validate_timeouts("manifest_network_timeouts", &self.manifest_network_timeouts)?;
        validate_timeouts(
            "manifest_proxy_network_timeouts",
            &self.manifest_proxy_network_timeouts,
        )?;
        validate_timeouts("chunk_network_timeouts", &self.chunk_network_timeouts)?;
        validate_timeouts("stream_network_timeouts", &self.stream_network_timeouts)?;
        for (field, value) in [
            (
                "download_network_budget",
                self.download_budgets.max_network_buffer_bytes,
            ),
            (
                "download_decode_budget",
                self.download_budgets.max_decode_buffer_bytes,
            ),
            (
                "download_write_budget",
                self.download_budgets.max_write_buffer_bytes,
            ),
        ] {
            if value == 0 || value > MAX_POLICY_STAGE_BUFFER_BYTES {
                return Err(invalid(field));
            }
        }
        if self.cdn_eager_host_count == 0 || self.cdn_eager_host_count > MAX_POLICY_EAGER_CDN_HOSTS
        {
            return Err(invalid("cdn_eager_host_count"));
        }
        if self.cdn_total_authorizations == 0
            || self.cdn_total_authorizations > MAX_POLICY_CDN_AUTHORIZATIONS
            || self.cdn_total_authorizations < self.cdn_eager_host_count
        {
            return Err(invalid("cdn_total_authorizations"));
        }
        Ok(())
    }
}

fn validate_timeouts(
    field: &'static str,
    timeouts: &sc_cdn::TimeoutPolicy,
) -> Result<(), ContentOperationalPolicyError> {
    let durations = [
        timeouts.connect,
        timeouts.headers,
        timeouts.first_byte,
        timeouts.no_progress,
        timeouts.total_base,
        timeouts.total_slack,
    ];
    if durations
        .into_iter()
        .any(|value| value.is_zero() || value > MAX_POLICY_DURATION)
        || timeouts.minimum_throughput_bytes_per_second == 0
        || timeouts.minimum_throughput_bytes_per_second
            > MAX_POLICY_MINIMUM_THROUGHPUT_BYTES_PER_SECOND
    {
        return Err(ContentOperationalPolicyError { field });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_preserve_the_public_operational_contract() {
        let policy = ContentOperationalPolicy::default();
        assert_eq!(policy.workshop_branch, "public");
        assert_eq!(policy.resolution_cache_capacity, 4);
        assert_eq!(policy.resolution_cache_ttl, Duration::from_secs(300));
        assert_eq!(policy.workshop_facts_ttl, Duration::from_secs(900));
        assert_eq!(policy.directory_fresh_ttl, Duration::from_secs(300));
        assert_eq!(policy.directory_stale_ttl, Duration::from_secs(1_800));
        assert_eq!(policy.startup_cache_entries, 32);
        assert_eq!(policy.manifest_cache_bytes, 64 * 1024 * 1024);
        assert_eq!(policy.manifest_cache_scan_entries, 1_000_000);
        assert_eq!(
            policy.stream_network_timeouts.no_progress,
            Duration::from_secs(2)
        );
        assert_eq!(
            policy.stream_network_timeouts.total_base,
            Duration::from_secs(3)
        );
        assert_eq!(
            policy
                .stream_network_timeouts
                .minimum_throughput_bytes_per_second,
            1024 * 1024
        );
        assert_eq!(
            policy.stream_network_timeouts.total_slack,
            Duration::from_secs(2)
        );
        assert_eq!(
            policy.manifest_proxy_network_timeouts.connect,
            Duration::from_secs(5)
        );
        assert_eq!(
            policy.manifest_proxy_network_timeouts.first_byte,
            Duration::from_secs(25)
        );
        assert_eq!(policy.cdn_eager_host_count, 2);
        assert_eq!(policy.cdn_total_authorizations, 64);
        assert_eq!(policy.validate(), Ok(()));
    }

    #[test]
    fn unsafe_workshop_branch_and_unbounded_values_are_rejected() {
        let unsafe_branch = ContentOperationalPolicy {
            workshop_branch: "public/../beta".to_owned(),
            ..ContentOperationalPolicy::default()
        };
        assert_eq!(
            unsafe_branch.validate().unwrap_err().field(),
            "workshop_branch"
        );

        let oversized = ContentOperationalPolicy {
            manifest_cache_bytes: MAX_POLICY_MANIFEST_CACHE_BYTES + 1,
            ..ContentOperationalPolicy::default()
        };
        assert_eq!(
            oversized.validate().unwrap_err().field(),
            "manifest_cache_bytes"
        );

        let oversized_host_window = ContentOperationalPolicy {
            cdn_eager_host_count: MAX_POLICY_EAGER_CDN_HOSTS + 1,
            ..ContentOperationalPolicy::default()
        };
        assert_eq!(
            oversized_host_window.validate().unwrap_err().field(),
            "cdn_eager_host_count"
        );

        let mut impossible_rate = ContentOperationalPolicy::default();
        impossible_rate
            .chunk_network_timeouts
            .minimum_throughput_bytes_per_second = u64::MAX;
        assert_eq!(
            impossible_rate.validate().unwrap_err().field(),
            "chunk_network_timeouts"
        );
    }
}
