//! Host platform ports with real, validated material.
//!
//! A platform port is a promise the host makes to the core. A bare label is not enough: if a host
//! declares trust roots, the core must receive the roots, and if a host requires a proxy, the core
//! must never silently connect directly. These types carry and validate that material so the
//! composition root can enforce the promise before any network work starts.

use std::collections::BTreeSet;
use std::fmt;

/// The largest number of explicit trust roots a host may supply in one bundle.
pub const MAX_TRUST_ROOTS: usize = 64;
/// The largest single DER-encoded trust root.
pub const MAX_TRUST_ROOT_BYTES: usize = 16 * 1024;

/// Explicit trust roots supplied by the host.
///
/// The bytes are public certificate material, not credentials. Diagnostics still report only counts
/// and sizes so a host cannot accidentally dump a large bundle into a log line.
#[derive(Clone, Eq, PartialEq)]
pub struct HostTrustRoots {
    roots: Vec<Vec<u8>>,
}

impl HostTrustRoots {
    /// Validates an explicit root bundle.
    ///
    /// An empty bundle, an oversized root, a root that is too large in total, or a duplicate root is
    /// rejected: each of those would either disable verification or hide a wiring mistake.
    pub fn from_der(
        roots: impl IntoIterator<Item = impl Into<Vec<u8>>>,
    ) -> Result<Self, HostPortError> {
        let mut seen: BTreeSet<Vec<u8>> = BTreeSet::new();
        let mut validated = Vec::new();
        for root in roots {
            let root = root.into();
            if root.is_empty() || root.len() > MAX_TRUST_ROOT_BYTES {
                return Err(HostPortError::InvalidTrustRoot);
            }
            if !seen.insert(root.clone()) {
                return Err(HostPortError::DuplicateTrustRoot);
            }
            if validated.len() >= MAX_TRUST_ROOTS {
                return Err(HostPortError::TooManyTrustRoots);
            }
            validated.push(root);
        }
        if validated.is_empty() {
            return Err(HostPortError::EmptyTrustRoots);
        }
        Ok(Self { roots: validated })
    }

    /// Returns the number of roots.
    pub fn len(&self) -> usize {
        self.roots.len()
    }

    /// Returns whether the bundle holds no root. A constructed bundle is never empty.
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    /// Returns the DER-encoded roots.
    pub fn roots(&self) -> &[Vec<u8>] {
        &self.roots
    }

    /// Returns the total DER bytes carried by the bundle.
    pub fn total_bytes(&self) -> usize {
        self.roots.iter().map(Vec::len).sum()
    }
}

impl fmt::Debug for HostTrustRoots {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HostTrustRoots")
            .field("roots", &self.roots.len())
            .field("total_bytes", &self.total_bytes())
            .finish_non_exhaustive()
    }
}

/// How the host expects outbound connections to be routed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostProxyPolicy {
    /// The host accepts direct connections.
    Direct,
    /// The host requires a proxy; a direct connection would violate its network policy.
    ProxyRequired,
}

impl HostProxyPolicy {
    /// Returns whether the policy forbids a direct connection.
    pub const fn requires_proxy(self) -> bool {
        matches!(self, Self::ProxyRequired)
    }
}

/// Errors raised while validating host port material.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostPortError {
    /// No trust root was supplied.
    EmptyTrustRoots,
    /// A trust root was empty or larger than the accepted bound.
    InvalidTrustRoot,
    /// The same trust root appeared more than once.
    DuplicateTrustRoot,
    /// More roots were supplied than the accepted bound.
    TooManyTrustRoots,
}

impl HostPortError {
    /// Returns a stable, log-safe explanation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EmptyTrustRoots => "trust root bundle is empty",
            Self::InvalidTrustRoot => "trust root is empty or too large",
            Self::DuplicateTrustRoot => "trust root bundle repeats a root",
            Self::TooManyTrustRoots => "trust root bundle has too many roots",
        }
    }
}

impl fmt::Display for HostPortError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::error::Error for HostPortError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_roots_are_validated_and_never_rendered() {
        let root_a = vec![0xAA_u8; 32];
        let root_b = vec![0xBB_u8; 64];
        let bundle = HostTrustRoots::from_der([root_a.clone(), root_b.clone()]).unwrap();
        assert_eq!(bundle.len(), 2);
        assert_eq!(bundle.total_bytes(), 96);
        assert_eq!(bundle.roots()[0], root_a);

        assert_eq!(
            HostTrustRoots::from_der(Vec::<Vec<u8>>::new()),
            Err(HostPortError::EmptyTrustRoots)
        );
        assert_eq!(
            HostTrustRoots::from_der([Vec::new()]),
            Err(HostPortError::InvalidTrustRoot)
        );
        assert_eq!(
            HostTrustRoots::from_der([vec![0_u8; MAX_TRUST_ROOT_BYTES + 1]]),
            Err(HostPortError::InvalidTrustRoot)
        );
        assert_eq!(
            HostTrustRoots::from_der([root_a.clone(), root_a.clone()]),
            Err(HostPortError::DuplicateTrustRoot)
        );
        assert_eq!(
            HostTrustRoots::from_der((0..=MAX_TRUST_ROOTS).map(|index| vec![index as u8, 1, 2])),
            Err(HostPortError::TooManyTrustRoots)
        );

        let rendered = format!("{bundle:?}");
        assert!(rendered.contains("roots: 2"));
        assert!(rendered.contains("total_bytes: 96"));
        assert!(!rendered.contains("AA"));
        assert!(!rendered.contains("170"));
    }

    #[test]
    fn proxy_policy_reports_its_requirement() {
        assert!(!HostProxyPolicy::Direct.requires_proxy());
        assert!(HostProxyPolicy::ProxyRequired.requires_proxy());
    }
}
