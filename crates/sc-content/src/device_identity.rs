//! A bounded fallback device identity for hosts without a platform identity source.
//!
//! Android, Windows, and Linux have their own device-identity sources, and those adapters live
//! outside this repository. A host that has none can still supply a stable seed it owns; the identity
//! derived here is deterministic, bounded, and never rendered in diagnostics. The seed is the host's
//! responsibility to store, and the derived value is not a credential.

use sc_session::DeviceIdentityProvider;
use std::fmt;

/// The shortest accepted seed.
const MIN_SEED_BYTES: usize = 1;
/// The longest accepted seed. The derived identity is bounded well above this.
const MAX_SEED_BYTES: usize = 256;

/// A deterministic device identity derived from a host-owned stable seed.
pub struct SeedDeviceIdentity {
    seed: Vec<u8>,
}

impl SeedDeviceIdentity {
    /// Creates an identity from a non-empty bounded seed.
    pub fn new(seed: impl Into<Vec<u8>>) -> Result<Self, DeviceIdentityError> {
        let seed = seed.into();
        if seed.len() < MIN_SEED_BYTES || seed.len() > MAX_SEED_BYTES {
            return Err(DeviceIdentityError::InvalidSeed);
        }
        Ok(Self { seed })
    }

    /// Returns the derived `machine_id` MessageObject for this seed.
    ///
    /// The value is stable for a given seed and differs between seeds, which is what Steam expects of
    /// a machine identity. It carries no account, credential, or host path.
    pub fn machine_id(&self) -> Vec<u8> {
        sc_protocol::synthetic_machine_id(&self.seed)
    }
}

impl DeviceIdentityProvider for SeedDeviceIdentity {
    type Error = DeviceIdentityError;

    fn device_identity(&mut self) -> Result<Vec<u8>, Self::Error> {
        Ok(self.machine_id())
    }
}

impl fmt::Debug for SeedDeviceIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The seed never appears in diagnostics: only its length.
        formatter
            .debug_struct("SeedDeviceIdentity")
            .field("seed_len", &self.seed.len())
            .finish_non_exhaustive()
    }
}

/// Errors raised while building a seeded device identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceIdentityError {
    /// The seed was empty or larger than the accepted bound.
    InvalidSeed,
}

impl fmt::Display for DeviceIdentityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSeed => formatter.write_str("device identity seed is empty or too large"),
        }
    }
}

impl std::error::Error for DeviceIdentityError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_identity_is_deterministic_bounded_and_seed_specific() {
        let mut first = SeedDeviceIdentity::new(b"host-seed".to_vec()).unwrap();
        let mut same = SeedDeviceIdentity::new(b"host-seed".to_vec()).unwrap();
        let mut other = SeedDeviceIdentity::new(b"other-seed".to_vec()).unwrap();

        let identity = first.device_identity().unwrap();
        assert_eq!(identity, same.device_identity().unwrap());
        assert_ne!(identity, other.device_identity().unwrap());
        // The value is a bounded MessageObject, not an unbounded blob.
        assert!(!identity.is_empty() && identity.len() <= 512);
        assert_eq!(&identity[..1], &[0]);
        assert!(identity
            .windows(b"MessageObject".len())
            .any(|window| window == b"MessageObject"));
    }

    #[test]
    fn seeded_identity_rejects_an_invalid_seed_and_hides_it() {
        assert_eq!(
            SeedDeviceIdentity::new(Vec::new()).err(),
            Some(DeviceIdentityError::InvalidSeed)
        );
        assert_eq!(
            SeedDeviceIdentity::new(vec![7_u8; MAX_SEED_BYTES + 1]).err(),
            Some(DeviceIdentityError::InvalidSeed)
        );
        let identity = SeedDeviceIdentity::new(b"host-seed".to_vec()).unwrap();
        let rendered = format!("{identity:?}");
        assert!(rendered.contains("seed_len: 9"));
        assert!(!rendered.contains("host-seed"));
        assert!(!rendered.contains("115"));
    }
}
