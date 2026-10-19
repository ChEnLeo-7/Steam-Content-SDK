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

use crate::single_flight::BoundedSingleFlight;
use crate::{ContentId, ContentResolutionError, ContentResolver, ContentTarget};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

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

/// A resolver that answers a repeat of one identity from the material it already resolved.
///
/// The first call for an identity goes to the inner resolver; later calls within
/// [`RESOLUTION_CACHE_WINDOW`] get that same target, so one operation asks the service once. The oldest entry
/// is dropped when [`MAX_CACHED_RESOLUTIONS`] is reached, and an entry past the window is never served.
pub struct CachedResolver {
    inner: Arc<dyn ContentResolver>,
    entries: BoundedSingleFlight<(u64, ContentId), ContentTarget, ContentResolutionError>,
    key_epochs: Mutex<Vec<(ContentId, Weak<AtomicU64>)>>,
    clear_epoch: AtomicU64,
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
            entries: BoundedSingleFlight::new(window, capacity),
            key_epochs: Mutex::new(Vec::new()),
            clear_epoch: AtomicU64::new(0),
        }
    }

    /// How many identities the resolver is currently holding.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the resolver is holding nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn key_epoch(&self, content: ContentId) -> Arc<AtomicU64> {
        let mut epochs = self
            .key_epochs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        epochs.retain(|(_, epoch)| epoch.strong_count() > 0);
        if let Some((_, epoch)) = epochs.iter().find(|(key, _)| *key == content) {
            if let Some(epoch) = epoch.upgrade() {
                return epoch;
            }
        }
        let epoch = Arc::new(AtomicU64::new(0));
        epochs.push((content, Arc::downgrade(&epoch)));
        epoch
    }

    /// Drops one identity's prepared target so its next request reauthorizes it.
    pub fn invalidate(&self, content: ContentId) {
        self.key_epoch(content).fetch_add(1, Ordering::AcqRel);
        self.entries
            .invalidate((self.inner.authorization_generation(), content));
    }

    /// Drops every prepared target and fences in-flight producers from an earlier account generation.
    pub fn clear(&self) {
        self.clear_epoch.fetch_add(1, Ordering::AcqRel);
        self.key_epochs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.entries.clear();
    }
}

impl ContentResolver for CachedResolver {
    fn authorization_generation(&self) -> u64 {
        self.inner.authorization_generation()
    }

    fn resolve_observed<'a>(
        &'a self,
        content: ContentId,
        trust_roots_pem: &'a [u8],
        observer: crate::session_download::PreparationObserver,
    ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
        let inner = Arc::clone(&self.inner);
        let key_epoch = self.key_epoch(content);
        let key_generation = key_epoch.load(Ordering::Acquire);
        let clear_generation = self.clear_epoch.load(Ordering::Acquire);
        let authorization_generation = self.inner.authorization_generation();
        Box::pin(async move {
            let target = self
                .entries
                .get_or_try_init((authorization_generation, content), || async move {
                    inner
                        .resolve_observed(content, trust_roots_pem, observer)
                        .await
                })
                .await?;
            if self.clear_epoch.load(Ordering::Acquire) != clear_generation
                || key_epoch.load(Ordering::Acquire) != key_generation
                || self.inner.authorization_generation() != authorization_generation
            {
                return Err(ContentResolutionError {
                    stage: crate::ContentResolutionStage::SessionGenerationLost,
                    result: None,
                    cdn: None,
                    manifest: None,
                });
            }
            Ok(target)
        })
    }

    fn advance_access<'a>(
        &'a self,
        exhausted: &'a ContentTarget,
        observer: crate::session_download::PreparationObserver,
    ) -> crate::BoxFuture<'a, Result<Option<Arc<ContentTarget>>, ContentResolutionError>> {
        let authorization_generation = self.inner.authorization_generation();
        Box::pin(async move {
            let next = self.inner.advance_access(exhausted, observer).await?;
            if self.inner.authorization_generation() != authorization_generation {
                return Err(ContentResolutionError {
                    stage: crate::ContentResolutionStage::SessionGenerationLost,
                    result: None,
                    cdn: None,
                    manifest: None,
                });
            }
            Ok(next)
        })
    }

    fn invalidate(&self, content: ContentId) {
        CachedResolver::invalidate(self, content);
    }

    fn invalidate_startup_content(&self) {
        self.inner.invalidate_startup_content();
    }

    fn resolve<'a>(
        &'a self,
        content: ContentId,
        trust_roots_pem: &'a [u8],
    ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
        let inner = Arc::clone(&self.inner);
        let key_epoch = self.key_epoch(content);
        let key_generation = key_epoch.load(Ordering::Acquire);
        let clear_generation = self.clear_epoch.load(Ordering::Acquire);
        let authorization_generation = self.inner.authorization_generation();
        Box::pin(async move {
            let target = self
                .entries
                .get_or_try_init((authorization_generation, content), || async move {
                    inner.resolve(content, trust_roots_pem).await
                })
                .await?;
            if self.clear_epoch.load(Ordering::Acquire) != clear_generation
                || key_epoch.load(Ordering::Acquire) != key_generation
                || self.inner.authorization_generation() != authorization_generation
            {
                return Err(ContentResolutionError {
                    stage: crate::ContentResolutionStage::SessionGenerationLost,
                    result: None,
                    cdn: None,
                    manifest: None,
                });
            }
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

    struct AdvancingResolver {
        advances: AtomicUsize,
    }

    impl ContentResolver for AdvancingResolver {
        fn resolve<'a>(
            &'a self,
            content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
            Box::pin(async move {
                Ok(Arc::new(target(
                    u32::try_from(u64::from(content.depot_id)).unwrap_or(0),
                )))
            })
        }

        fn advance_access<'a>(
            &'a self,
            exhausted: &'a ContentTarget,
            _observer: crate::session_download::PreparationObserver,
        ) -> crate::BoxFuture<'a, Result<Option<Arc<ContentTarget>>, ContentResolutionError>>
        {
            self.advances.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { Ok(Some(Arc::new(exhausted.clone()))) })
        }
    }

    #[test]
    fn continuation_is_delegated_through_the_resolution_cache() {
        let inner = Arc::new(AdvancingResolver {
            advances: AtomicUsize::new(0),
        });
        let resolver = CachedResolver::new(Arc::clone(&inner) as Arc<dyn ContentResolver>);
        let exhausted = target(7);
        let next = block_on(resolver.advance_access(&exhausted, Arc::new(|_| {})))
            .expect("advance")
            .expect("replacement target");
        assert_eq!(next.identity(), exhausted.identity());
        assert_eq!(inner.advances.load(Ordering::SeqCst), 1);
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
    fn concurrent_requests_for_one_identity_share_one_producer() {
        struct SlowResolver {
            calls: AtomicUsize,
            started: tokio::sync::Notify,
            release: tokio::sync::Notify,
        }

        impl ContentResolver for SlowResolver {
            fn resolve<'a>(
                &'a self,
                content: ContentId,
                _trust_roots_pem: &'a [u8],
            ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>>
            {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    self.started.notify_one();
                    self.release.notified().await;
                    Ok(Arc::new(target(
                        u32::try_from(u64::from(content.depot_id)).unwrap_or(0),
                    )))
                })
            }
        }

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let inner = Arc::new(SlowResolver {
                calls: AtomicUsize::new(0),
                started: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
            });
            let resolver = Arc::new(CachedResolver::new(
                Arc::clone(&inner) as Arc<dyn ContentResolver>
            ));
            let first = {
                let resolver = Arc::clone(&resolver);
                tokio::spawn(async move { resolver.resolve(identity(431_961), b"roots").await })
            };
            inner.started.notified().await;
            let second = {
                let resolver = Arc::clone(&resolver);
                tokio::spawn(async move { resolver.resolve(identity(431_961), b"roots").await })
            };
            tokio::task::yield_now().await;
            assert_eq!(inner.calls.load(Ordering::SeqCst), 1);
            inner.release.notify_one();
            let first = first.await.expect("first task").expect("first resolves");
            let second = second.await.expect("second task").expect("second resolves");
            assert!(Arc::ptr_eq(&first, &second));
            assert_eq!(inner.calls.load(Ordering::SeqCst), 1);
        });
    }

    #[test]
    fn an_aborted_producer_does_not_leave_waiters_stuck() {
        struct AbortableResolver {
            calls: AtomicUsize,
            started: tokio::sync::Notify,
        }

        impl ContentResolver for AbortableResolver {
            fn resolve<'a>(
                &'a self,
                content: ContentId,
                _trust_roots_pem: &'a [u8],
            ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>>
            {
                let call = self.calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    if call == 0 {
                        self.started.notify_one();
                        std::future::pending::<()>().await;
                    }
                    Ok(Arc::new(target(
                        u32::try_from(u64::from(content.depot_id)).unwrap_or(0),
                    )))
                })
            }
        }

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let inner = Arc::new(AbortableResolver {
                calls: AtomicUsize::new(0),
                started: tokio::sync::Notify::new(),
            });
            let resolver = Arc::new(CachedResolver::new(
                Arc::clone(&inner) as Arc<dyn ContentResolver>
            ));
            let first = {
                let resolver = Arc::clone(&resolver);
                tokio::spawn(async move { resolver.resolve(identity(431_961), b"roots").await })
            };
            inner.started.notified().await;
            let waiter = {
                let resolver = Arc::clone(&resolver);
                tokio::spawn(async move { resolver.resolve(identity(431_961), b"roots").await })
            };
            first.abort();
            let resolved = tokio::time::timeout(Duration::from_secs(1), waiter)
                .await
                .expect("waiter is re-elected instead of hanging")
                .expect("waiter task")
                .expect("retry resolves");
            assert_eq!(u64::from(resolved.identity().depot_id), 431_961);
            assert_eq!(inner.calls.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn invalidation_forces_the_next_request_to_produce_again() {
        let inner = Arc::new(CountingResolver::new());
        let resolver = CachedResolver::new(Arc::clone(&inner) as Arc<dyn ContentResolver>);
        block_on(resolver.resolve(identity(431_961), b"roots")).expect("resolves");
        resolver.invalidate(identity(431_961));
        block_on(resolver.resolve(identity(431_961), b"roots")).expect("resolves again");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn invalidating_one_identity_does_not_evict_or_fence_another() {
        let inner = Arc::new(CountingResolver::new());
        let resolver = CachedResolver::new(Arc::clone(&inner) as Arc<dyn ContentResolver>);
        block_on(resolver.resolve(identity(1), b"roots")).expect("first resolves");
        block_on(resolver.resolve(identity(2), b"roots")).expect("second resolves");

        resolver.invalidate(identity(1));

        block_on(resolver.resolve(identity(2), b"roots")).expect("unrelated identity stays valid");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 2);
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
    fn an_account_generation_change_never_serves_the_previous_target() {
        struct GenerationalResolver {
            generation: AtomicU64,
            calls: AtomicUsize,
        }

        impl ContentResolver for GenerationalResolver {
            fn authorization_generation(&self) -> u64 {
                self.generation.load(Ordering::Acquire)
            }

            fn resolve<'a>(
                &'a self,
                content: ContentId,
                _trust_roots_pem: &'a [u8],
            ) -> crate::BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>>
            {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Ok(Arc::new(target(
                        u32::try_from(u64::from(content.depot_id)).unwrap_or(0),
                    )))
                })
            }
        }

        let inner = Arc::new(GenerationalResolver {
            generation: AtomicU64::new(1),
            calls: AtomicUsize::new(0),
        });
        let resolver = CachedResolver::new(Arc::clone(&inner) as Arc<dyn ContentResolver>);
        block_on(resolver.resolve(identity(431_961), b"roots")).expect("first generation");
        block_on(resolver.resolve(identity(431_961), b"roots")).expect("cached generation");
        assert_eq!(inner.calls.load(Ordering::SeqCst), 1);

        inner.generation.store(2, Ordering::Release);
        block_on(resolver.resolve(identity(431_961), b"roots")).expect("new generation");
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
