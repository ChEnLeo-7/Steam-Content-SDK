//! Reuse of one identity's authorized material for a bounded, short window.
//!
//! Resolving a content identity is not a read a host performs once: the Android adapter resolves a Workshop
//! item, lists that identity's manifest files, and then opens a range stream over one of those files, which is
//! three resolutions of the *same* identity in a row. Each one asks the service for a Manifest Request Code,
//! and the service issues those sparingly - a device reading stopped a playback at exactly that stage on the
//! third ask. The code is per depot and manifest and is meant to be reused, so the material a resolution
//! produced is what a later call naming the same identity should get.
//!
//! Nothing here is durable and nothing leaves the process: entries are bounded, are dropped once the window
//! passes, and live exactly as long as the resolver the engine holds.

use crate::{ContentId, ContentResolutionError, ContentResolver, ContentTarget};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many identities one resolver keeps the material for.
///
/// A host resolves one identity per playback or download, so a handful covers the calls that make up one
/// operation without holding a library of keys.
pub const MAX_CACHED_RESOLUTIONS: usize = 4;

/// How long one identity's material may be reused.
///
/// The material carries the CDN authorization the service issued, which is valid for far longer than this; the
/// window only has to cover the calls that make up one operation, so it is deliberately short.
pub const RESOLUTION_CACHE_WINDOW: Duration = Duration::from_secs(300);

struct Entry {
    content: ContentId,
    resolved_at: Instant,
    target: Arc<ContentTarget>,
}

/// A resolver that answers a repeat of one identity from the material it already resolved.
///
/// The first call for an identity goes to the inner resolver; later calls within
/// [`RESOLUTION_CACHE_WINDOW`] get that same target, so one operation asks the service once. The oldest entry
/// is dropped when [`MAX_CACHED_RESOLUTIONS`] is reached, and an entry past the window is never served.
pub struct CachedResolver {
    inner: Arc<dyn ContentResolver>,
    window: Duration,
    capacity: usize,
    entries: Mutex<Vec<Entry>>,
}

impl CachedResolver {
    /// Wraps `inner` with the library's window and capacity.
    pub fn new(inner: Arc<dyn ContentResolver>) -> Self {
        Self::with_limits(inner, RESOLUTION_CACHE_WINDOW, MAX_CACHED_RESOLUTIONS)
    }

    /// Wraps `inner` with an explicit window and capacity.
    ///
    /// A zero window disables reuse, which is what a caller that wants every call to reach the service asks
    /// for.
    pub fn with_limits(inner: Arc<dyn ContentResolver>, window: Duration, capacity: usize) -> Self {
        Self {
            inner,
            window,
            capacity,
            entries: Mutex::new(Vec::new()),
        }
    }

    /// How many identities the resolver is currently holding.
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .map(|entries| entries.len())
            .unwrap_or(0)
    }

    /// Whether the resolver is holding nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn reuse(&self, content: ContentId) -> Option<Arc<ContentTarget>> {
        let now = Instant::now();
        let mut entries = self.entries.lock().ok()?;
        // A stale entry is dropped here rather than served, and dropping it also bounds the table when a host
        // resolves many identities over a long run.
        entries.retain(|entry| now.duration_since(entry.resolved_at) < self.window);
        entries
            .iter()
            .find(|entry| entry.content == content)
            .map(|entry| Arc::clone(&entry.target))
    }

    fn remember(&self, content: ContentId, target: &Arc<ContentTarget>) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.retain(|entry| entry.content != content);
        if self.capacity == 0 {
            return;
        }
        while entries.len() >= self.capacity {
            // The oldest entry goes: the table is a window over the last few operations, not a store.
            entries.remove(0);
        }
        entries.push(Entry {
            content,
            resolved_at: Instant::now(),
            target: Arc::clone(target),
        });
    }
}

impl ContentResolver for CachedResolver {
    fn resolve<'a>(
        &'a self,
        content: ContentId,
        trust_roots_pem: &'a [u8],
    ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
        if let Some(target) = self.reuse(content) {
            return Box::pin(async move { Ok(target) });
        }
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let target = inner.resolve(content, trust_roots_pem).await?;
            self.remember(content, &target);
            Ok(target)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContentResolutionStage;
    use sc_types::{AppId, DepotId, DepotManifest, ManifestId};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn identity(depot: u32) -> ContentId {
        ContentId::new(
            AppId::new(431_960),
            DepotId::new(u64::from(depot)),
            ManifestId::new(7),
        )
    }

    fn target(depot: u32) -> ContentTarget {
        let content = identity(depot);
        ContentTarget::new(
            content,
            DepotManifest::new(
                content.app_id,
                content.depot_id,
                content.manifest_id,
                Vec::new(),
            ),
            [0_u8; 32],
            40,
            Vec::new(),
            Vec::new(),
        )
    }

    /// A resolver that counts how often it was asked and answers a target for any identity.
    struct CountingResolver {
        calls: AtomicUsize,
        fail: bool,
    }

    impl CountingResolver {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                fail: false,
            }
        }

        fn failing() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                fail: true,
            }
        }
    }

    impl ContentResolver for CountingResolver {
        fn resolve<'a>(
            &'a self,
            content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let fail = self.fail;
            Box::pin(async move {
                if fail {
                    return Err(ContentResolutionError {
                        stage: ContentResolutionStage::DepotKey,
                        result: None,
                        cdn: None,
                        manifest: None,
                    });
                }
                Ok(Arc::new(target(
                    u32::try_from(u64::from(content.depot_id)).unwrap_or(0),
                )))
            })
        }
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    #[test]
    fn a_repeat_of_one_identity_is_answered_without_asking_again() {
        let inner = Arc::new(CountingResolver::new());
        let resolver = CachedResolver::new(Arc::clone(&inner) as Arc<dyn ContentResolver>);
        for _ in 0..3 {
            let resolved =
                block_on(resolver.resolve(identity(431_961), b"roots")).expect("resolves");
            assert_eq!(u64::from(resolved.identity().depot_id), 431_961);
        }
        assert_eq!(inner.calls.load(Ordering::SeqCst), 1);
        assert_eq!(resolver.len(), 1);
    }

    #[test]
    fn another_identity_is_resolved_on_its_own_and_the_table_stays_bounded() {
        let inner = Arc::new(CountingResolver::new());
        let resolver = CachedResolver::with_limits(
            Arc::clone(&inner) as Arc<dyn ContentResolver>,
            RESOLUTION_CACHE_WINDOW,
            2,
        );
        for depot in [1_u32, 2, 3] {
            block_on(resolver.resolve(identity(depot), b"roots")).expect("resolves");
        }
        assert_eq!(inner.calls.load(Ordering::SeqCst), 3);
        assert_eq!(resolver.len(), 2, "the table keeps only its capacity");
        // The identity that was evicted is resolved again; the one still held is not.
        block_on(resolver.resolve(identity(3), b"roots")).expect("resolves");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 3);
        block_on(resolver.resolve(identity(1), b"roots")).expect("resolves");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn a_window_that_has_passed_is_not_served() {
        let inner = Arc::new(CountingResolver::new());
        let resolver = CachedResolver::with_limits(
            Arc::clone(&inner) as Arc<dyn ContentResolver>,
            Duration::ZERO,
            4,
        );
        block_on(resolver.resolve(identity(431_961), b"roots")).expect("resolves");
        block_on(resolver.resolve(identity(431_961), b"roots")).expect("resolves");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_refused_resolution_is_not_remembered() {
        let inner = Arc::new(CountingResolver::failing());
        let resolver = CachedResolver::new(Arc::clone(&inner) as Arc<dyn ContentResolver>);
        assert!(block_on(resolver.resolve(identity(431_961), b"roots")).is_err());
        assert!(block_on(resolver.resolve(identity(431_961), b"roots")).is_err());
        assert_eq!(inner.calls.load(Ordering::SeqCst), 2);
        assert!(resolver.is_empty(), "a refusal is not material to reuse");
    }
}
