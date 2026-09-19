//! Host-facing credential-store adapters.
//!
//! Platform implementations (Android Keystore, Windows Credential Manager, Linux Secret Service)
//! live outside this repository. The adapter here exists so a desktop or test host can run without a
//! platform store while still using the same [`CredentialStore`] seam.

use crate::{CredentialStore, RefreshToken};
use std::collections::BTreeMap;
use std::fmt;

/// The longest accepted account name.
const MAX_ACCOUNT_BYTES: usize = 256;

/// An in-memory credential store for hosts that have no platform secure store yet.
///
/// This type is deliberately **not** durable. It keeps refresh tokens only for the lifetime of the
/// process, so it must never be described as persistence, session restore across a restart, or a
/// secure store. Android Keystore, Windows Credential Manager, and Linux Secret Service adapters
/// remain separate work.
#[derive(Clone, Default)]
pub struct MemoryCredentialStore {
    tokens: BTreeMap<String, RefreshToken>,
}

impl MemoryCredentialStore {
    /// Creates an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of accounts with a retained token.
    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// Returns whether no token is retained.
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Drops every retained token, overwriting its bytes.
    pub fn clear(&mut self) {
        self.tokens.clear();
    }

    /// Returns whether a token is retained for an account.
    pub fn contains(&self, account: &str) -> bool {
        self.tokens.contains_key(account)
    }
}

impl fmt::Debug for MemoryCredentialStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Accounts and tokens are never rendered: only how many exist.
        formatter
            .debug_struct("MemoryCredentialStore")
            .field("accounts", &self.tokens.len())
            .finish_non_exhaustive()
    }
}

/// Errors raised by the in-memory store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryCredentialStoreError {
    /// The account name was empty, too long, or contained control characters.
    InvalidAccount,
}

impl fmt::Display for MemoryCredentialStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAccount => formatter.write_str("credential-store account name is invalid"),
        }
    }
}

impl std::error::Error for MemoryCredentialStoreError {}

fn validate_account(account: &str) -> Result<(), MemoryCredentialStoreError> {
    if account.is_empty()
        || account.len() > MAX_ACCOUNT_BYTES
        || account.chars().any(char::is_control)
    {
        return Err(MemoryCredentialStoreError::InvalidAccount);
    }
    Ok(())
}

impl CredentialStore for MemoryCredentialStore {
    type Error = MemoryCredentialStoreError;

    fn load_refresh_token(&mut self, account: &str) -> Result<Option<RefreshToken>, Self::Error> {
        validate_account(account)?;
        Ok(self.tokens.get(account).cloned())
    }

    fn save_refresh_token(
        &mut self,
        account: &str,
        token: RefreshToken,
    ) -> Result<(), Self::Error> {
        validate_account(account)?;
        self.tokens.insert(account.to_owned(), token);
        Ok(())
    }

    fn revoke(&mut self, account: &str) -> Result<(), Self::Error> {
        validate_account(account)?;
        self.tokens.remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_store_round_trips_and_revokes_per_account() {
        let mut store = MemoryCredentialStore::new();
        assert!(store.is_empty());
        assert_eq!(store.load_refresh_token("alice").unwrap(), None);

        store
            .save_refresh_token("alice", RefreshToken::new("alice-token"))
            .unwrap();
        store
            .save_refresh_token("bob", RefreshToken::new("bob-token"))
            .unwrap();
        assert_eq!(store.len(), 2);
        assert!(store.contains("alice"));
        let loaded = store.load_refresh_token("alice").unwrap().unwrap();
        assert_eq!(loaded.as_bytes(), b"alice-token");

        // Revoking one account leaves the other untouched, and a revoked token cannot be loaded.
        store.revoke("alice").unwrap();
        assert_eq!(store.load_refresh_token("alice").unwrap(), None);
        assert!(!store.contains("alice"));
        assert!(store.contains("bob"));
        // Revoking an unknown account is harmless and idempotent.
        store.revoke("alice").unwrap();

        store.clear();
        assert!(store.is_empty());
        assert_eq!(store.load_refresh_token("bob").unwrap(), None);
    }

    #[test]
    fn in_memory_store_rejects_invalid_accounts_and_never_renders_tokens() {
        let mut store = MemoryCredentialStore::new();
        store
            .save_refresh_token("alice", RefreshToken::new("alice-token"))
            .unwrap();
        for account in ["", "with\ncontrol", &"x".repeat(MAX_ACCOUNT_BYTES + 1)] {
            assert_eq!(
                store.save_refresh_token(account, RefreshToken::new("token")),
                Err(MemoryCredentialStoreError::InvalidAccount)
            );
            assert_eq!(
                store.load_refresh_token(account),
                Err(MemoryCredentialStoreError::InvalidAccount)
            );
            assert_eq!(
                store.revoke(account),
                Err(MemoryCredentialStoreError::InvalidAccount)
            );
        }
        // The failed saves never added an account.
        assert_eq!(store.len(), 1);

        let rendered = format!("{store:?}");
        assert!(rendered.contains("accounts: 1"));
        for forbidden in ["alice", "token"] {
            assert!(
                !rendered.to_lowercase().contains(forbidden),
                "store diagnostics must not render {forbidden}: {rendered}"
            );
        }
    }
}
