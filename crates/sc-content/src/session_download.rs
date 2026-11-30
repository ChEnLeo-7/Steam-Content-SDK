//! A Rust-owned download provider: the SDK resolves a target and downloads it, the host gets a task.
//!
//! ADR 0016 makes `sc-content` the composition root, and ADR 0026 keeps resolved material inside the process.
//! This module is where those two meet: the provider resolves an identity into a [`ContentTarget`], opens a
//! chunk source for it, and runs the composed pipeline (`download_depot`) with the engine's durable plan,
//! checkpoints, and publication. A host sees a task identity, typed `TaskEvent`s, and committed bytes - never a
//! Depot Key, a CDN token, or a signed URL.
//!
//! Three seams keep it testable and host-shaped:
//! - [`ContentResolver`] supplies the target (the real implementation is the account session);
//! - [`ContentChunkSourceFactory`] supplies the bytes (the real implementation is the CDN);
//! - [`DownloadLayout`] decides where a depot's files and journal live (the host owns its directories).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sc_download::{
    DownloadConfig, DownloadError, DownloadMilestone, DownloadOutcome, SharedChunkSource,
};
use sc_runtime::{CancellationToken, EngineOptions, EventBus};
use sc_types::{ChunkId, ErrorCode, SdkError, TaskEvent, TaskProgress, TaskState};

use crate::composition::{download_depot_observed_with_retry, DepotDownloadRequest};
use crate::{
    AccountPasswordProvider, AccountSessionConfig, BoxFuture, CachedResolver, ContentEngine,
    ContentEngineOptions, ContentError, ContentId, ContentRangeStream, ContentResolutionError,
    ContentStreamCancellation, ContentTarget, DownloadProvider, DownloadRequest, DownloadResult,
    ManifestFileSummary, RangeStreamConfig, SessionBootstrap,
};

/// Operational resolution as an object-safe seam.
///
/// The account session implements this; a test or another host can implement it differently without the
/// download provider knowing which one it holds.
/// Redacted preparation stages exported as append-only task timing events.
pub mod preparation_stage {
    pub const RESOLUTION_STARTED: u32 = 1;
    pub const MANIFEST_REQUEST_CODE_READY: u32 = 2;
    pub const CONTENT_SERVERS_READY: u32 = 3;
    pub const DEPOT_KEY_READY: u32 = 4;
    pub const CDN_TOKENS_READY: u32 = 5;
    pub const MANIFEST_FETCHED: u32 = 6;
    pub const MANIFEST_DECODED: u32 = 7;
    pub const EXECUTION_ADMITTED: u32 = 8;
    pub const RESUME_SCAN_COMPLETED: u32 = 9;
    pub const FIRST_NETWORK_RECEIVED: u32 = 10;
    pub const FIRST_WRITE_COMPLETED: u32 = 11;
    pub const FIRST_CHECKPOINT_COMPLETED: u32 = 12;
}

pub type PreparationObserver = Arc<dyn Fn(u32) + Send + Sync>;

pub trait ContentResolver: Send + Sync {
    /// Monotonic authorization generation. A caching wrapper fences prepared targets when it changes.
    fn authorization_generation(&self) -> u64 {
        0
    }

    /// Resolves one depot identity into an authorized target.
    ///
    /// The answer is shared rather than owned so a resolver that already holds this identity's material can
    /// hand out the same target again instead of asking the service for a second Manifest Request Code; see
    /// [`crate::CachedResolver`].
    fn resolve<'a>(
        &'a self,
        content: ContentId,
        trust_roots_pem: &'a [u8],
    ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>>;

    /// Resolves while optionally reporting redacted one-shot preparation stages.
    fn resolve_observed<'a>(
        &'a self,
        content: ContentId,
        trust_roots_pem: &'a [u8],
        _observer: PreparationObserver,
    ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
        self.resolve(content, trust_roots_pem)
    }

    /// Advances the same authorized identity to its next bounded CDN-host window.
    fn advance_access<'a>(
        &'a self,
        _exhausted: &'a ContentTarget,
        _observer: PreparationObserver,
    ) -> BoxFuture<'a, Result<Option<Arc<ContentTarget>>, ContentResolutionError>> {
        Box::pin(async { Ok(None) })
    }

    /// Forgets prepared authorization for one identity after the data plane proves it unusable.
    ///
    /// Resolvers without a cache need no action. A caching adapter overrides this so the host's bounded
    /// task retry reaches the asynchronous session instead of replaying an exhausted target.
    fn invalidate(&self, _content: ContentId) {}

    /// Forgets reusable server-directory and CDN authorization material after data-plane exhaustion.
    fn invalidate_startup_content(&self) {}
}

/// The App, depot, and manifest identity a content request asks the session to authorize.
///
/// The manifest travels with the identity because a caller that already resolved a Workshop item holds it: the
/// item's own content file, which is what the download fetches. A zero identity means the caller stated none,
/// and the session's own product-info read supplies the App's branch manifest for the depot instead.
fn resolution_request_identity(content: ContentId) -> (u32, u32, Option<u64>) {
    let manifest_id = u64::from(content.manifest_id);
    (
        u32::try_from(u64::from(content.app_id)).unwrap_or(0),
        u32::try_from(u64::from(content.depot_id)).unwrap_or(0),
        (manifest_id != 0).then_some(manifest_id),
    )
}

/// The account session is the real resolver: it owns the authorized material.
impl<C, P> ContentResolver for crate::AccountSessionProvider<C, P>
where
    C: sc_protocol::AsyncCmChannel + 'static,
    P: crate::AccountPasswordProvider + ?Sized + Send + Sync + 'static,
{
    fn authorization_generation(&self) -> u64 {
        crate::AccountSessionProvider::content_generation(self)
    }

    fn resolve<'a>(
        &'a self,
        content: ContentId,
        trust_roots_pem: &'a [u8],
    ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
        self.resolve_observed(content, trust_roots_pem, Arc::new(|_| {}))
    }

    fn invalidate_startup_content(&self) {
        crate::AccountSessionProvider::invalidate_startup_content(self);
    }

    fn advance_access<'a>(
        &'a self,
        exhausted: &'a ContentTarget,
        observer: PreparationObserver,
    ) -> BoxFuture<'a, Result<Option<Arc<ContentTarget>>, ContentResolutionError>> {
        Box::pin(async move {
            self.advance_content_access(exhausted, observer)
                .await
                .map(|target| target.map(Arc::new))
        })
    }

    fn resolve_observed<'a>(
        &'a self,
        content: ContentId,
        trust_roots_pem: &'a [u8],
        observer: PreparationObserver,
    ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
        Box::pin(async move {
            let (app_id, depot_id, manifest_id) = resolution_request_identity(content);
            self.resolve_content_target_with_manifest_observed(
                app_id,
                depot_id,
                manifest_id,
                trust_roots_pem,
                observer,
            )
            .await
            .map(Arc::new)
        })
    }
}

/// Supplies the encoded payloads for a resolved target.
pub trait ContentChunkSourceFactory: Send + Sync {
    /// Opens a source for one target. The caller owns the returned source for the run.
    ///
    /// The source is shared rather than exclusive because the download engine prefetches chunks on several
    /// workers: a factory that could only hand out an exclusive source would make the host's chunk concurrency
    /// a promise the engine cannot keep.
    fn open(
        &self,
        target: &ContentTarget,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError>;

    /// Opens a source bounded by the execution window that will consume it.
    ///
    /// Existing factories remain source-compatible through the default; pooled transports override this so
    /// their live-client budget cannot exceed either the per-task window or the process-wide fetch governor.
    fn open_with_budget(
        &self,
        target: &ContentTarget,
        _fetch_window: usize,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        self.open(target)
    }

    /// Opens a source whose active transport observes the run's cancellation signal.
    fn open_with_transport(
        &self,
        target: &ContentTarget,
        fetch_window: usize,
        _cancellation: sc_cdn::HttpCancellation,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        self.open_with_budget(target, fetch_window)
    }
}

/// Decides where one depot's files and journal live.
pub trait DownloadLayout: Send + Sync {
    /// Root that holds staging, the journal, and the published files.
    fn storage_root(&self, content: ContentId) -> PathBuf;
    /// Safe relative destination directory inside the storage root.
    fn destination(&self, content: ContentId) -> String;
    /// Durable journal path for the resume state.
    fn checkpoint_path(&self, content: ContentId) -> PathBuf;
}

/// One directory per depot under a single root, which is what a desktop or test host wants.
#[derive(Clone, Debug)]
pub struct DepotDirectoryLayout {
    /// Root of every depot download.
    pub root: PathBuf,
}

impl DepotDirectoryLayout {
    /// Creates the layout for one root.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl DownloadLayout for DepotDirectoryLayout {
    fn storage_root(&self, _content: ContentId) -> PathBuf {
        self.root.clone()
    }

    fn destination(&self, content: ContentId) -> String {
        format!(
            "{}-{}-{}",
            u64::from(content.app_id),
            u64::from(content.depot_id),
            u64::from(content.manifest_id)
        )
    }

    /// The journal is keyed by the whole content identity, the manifest included.
    ///
    /// Its own records are manifest-bound: the header carries the app, the depot, and the manifest, and a
    /// record that disagrees is refused rather than replayed. Keying the path by app and depot alone made
    /// every item of one application share a journal - a Workshop item resolves to its consumer app's depot,
    /// so every Wallpaper Engine item is `app 431960 depot 431960` - and the second item of an app opened the
    /// first item's journal and failed every attempt with `checkpoint identity mismatch`. A manifest-bound
    /// path also lets two items of the same depot download at the same time without sharing resume state.
    fn checkpoint_path(&self, content: ContentId) -> PathBuf {
        self.root.join(format!(
            "{}-{}-{}.journal",
            u64::from(content.app_id),
            u64::from(content.depot_id),
            u64::from(content.manifest_id)
        ))
    }
}

/// One fully composed session content plane shared by downloads and range streams.
///
/// The FFI and product bindings retain this opaque value but do not assemble its resolver, CDN source
/// factories, cache, layout, or download provider. That keeps `sc-content` as the sole composition root.
pub struct SessionContentPlane {
    resolver_cache: Arc<CachedResolver>,
    resolver: Arc<dyn ContentResolver>,
    stream_sources: Arc<dyn ContentChunkSourceFactory>,
    transport: Option<Arc<sc_cdn::HttpTransportContext>>,
    lifecycle: std::sync::RwLock<Option<Arc<crate::ControlPlaneLifecycle>>>,
    trust_roots_pem: Vec<u8>,
}

impl SessionContentPlane {
    fn attach_lifecycle(&self, lifecycle: Arc<crate::ControlPlaneLifecycle>) {
        *self
            .lifecycle
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(lifecycle);
    }

    fn ensure_open(&self) -> Result<(), ContentError> {
        self.lifecycle
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map_or(Ok(()), |lifecycle| lifecycle.ensure_open())
    }

    /// Invalidates resolution material after the owning authenticated session changes generation.
    pub fn clear_resolution_cache(&self) {
        self.resolver_cache.clear();
        if let Some(transport) = &self.transport {
            // New resolution material is fenced by the cleared authenticated cache. Already-authorized
            // Manifest/chunk requests remain valid across a transient CM replacement; only idle sockets go.
            transport.clear_idle_connections();
        }
    }

    /// Resolves and lists one manifest through this plane's shared authenticated cache.
    pub async fn list_manifest_files(
        &self,
        content: ContentId,
    ) -> Result<Vec<ManifestFileSummary>, ContentError> {
        self.ensure_open()?;
        let files = crate::list_manifest_files(
            self.resolver.as_ref(),
            content,
            self.trust_roots_pem.as_slice(),
        )
        .await?;
        self.ensure_open()?;
        Ok(files)
    }

    /// Opens one cancellable range stream without exposing resolver, source, or trust composition.
    pub async fn open_range_stream(
        &self,
        content: ContentId,
        file_path: &str,
        config: RangeStreamConfig,
        retry_limit: u32,
        cancellation: ContentStreamCancellation,
    ) -> Result<ContentRangeStream, ContentError> {
        self.ensure_open()?;
        if let Some(lifecycle) = self
            .lifecycle
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            lifecycle.register_stream(cancellation.clone())?;
        }
        let stream = crate::session_stream::open_cancellable_content_range_stream(
            self.resolver.as_ref(),
            self.stream_sources.as_ref(),
            content,
            file_path,
            self.trust_roots_pem.as_slice(),
            config,
            crate::session_stream::ContentStreamControl {
                retry_limit,
                cancellation,
            },
        )
        .await?;
        self.ensure_open()?;
        Ok(stream)
    }
}

/// Products of composing one authenticated session's complete content data plane.
pub struct ComposedSessionContentPlane {
    download_provider: Arc<dyn DownloadProvider>,
    plane: Arc<SessionContentPlane>,
}

impl ComposedSessionContentPlane {
    /// Installs the durable download arm and returns the opaque shared range/resolution plane.
    pub fn install_into(
        self,
        options: ContentEngineOptions,
    ) -> (ContentEngineOptions, Arc<SessionContentPlane>) {
        (
            options.with_download_provider(self.download_provider),
            self.plane,
        )
    }
}

/// Which session family one composed engine installs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionEngineMode {
    /// Session can browse public content but holds no account credential.
    Anonymous,
    /// Session can restore/login an account and authorize protected content.
    Account,
}

/// Host-owned filesystem/network inputs for the Rust content plane.
#[derive(Clone, Debug)]
pub struct SessionDataPlaneConfig {
    /// Root for durable content, staging, and journals. Empty disables the plane.
    pub storage_root: String,
    /// Trust roots used by manifest and CDN requests.
    pub trust_roots_pem: Vec<u8>,
    /// Optional host-selected CDN proxy.
    pub cdn_proxy: Option<(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
}

/// Complete construction request for one session-backed content engine.
pub struct SessionContentEngineConfig {
    /// Capacity of the engine and session event queues.
    pub event_capacity: usize,
    /// Optional session bootstrap; absent creates a provider-free engine.
    pub session: Option<(SessionEngineMode, SessionBootstrap)>,
    /// One-shot host credential port used by account login.
    pub account_password_provider: Arc<dyn AccountPasswordProvider>,
    /// Stable host device identity used by account sessions.
    pub machine_id: Option<Vec<u8>>,
    /// Optional durable content plane.
    pub data_plane: Option<SessionDataPlaneConfig>,
}

/// Constructed engine and the opaque operational plane retained by bindings.
pub struct BuiltSessionContentEngine {
    /// Fully constructed high-level engine.
    pub engine: ContentEngine,
    /// Opaque range/manifest plane when durable content was configured.
    pub plane: Option<Arc<SessionContentPlane>>,
    /// Whether the built session can resolve authorized content.
    pub has_resolution_plane: bool,
}

/// Builds the complete session/provider/data-plane graph with the shipped operational defaults.
pub async fn build_session_content_engine(
    config: SessionContentEngineConfig,
) -> Result<BuiltSessionContentEngine, ContentError> {
    build_session_content_engine_with_policy(config, crate::ContentOperationalPolicy::default())
        .await
}

/// Builds the same graph with caller-selected, validated Rust-only operational policy.
pub async fn build_session_content_engine_with_policy(
    config: SessionContentEngineConfig,
    operational_policy: crate::ContentOperationalPolicy,
) -> Result<BuiltSessionContentEngine, ContentError> {
    operational_policy.validate().map_err(|error| {
        ContentError::Sdk(SdkError::new(ErrorCode::InvalidInput, error.to_string()))
    })?;
    if config.session.is_none()
        && config
            .data_plane
            .as_ref()
            .is_some_and(|plane| !plane.storage_root.is_empty())
    {
        return Err(ContentError::Sdk(SdkError::new(
            ErrorCode::AuthenticationRequired,
            "a download storage root needs an account session",
        )));
    }
    let cdn_transport = config
        .data_plane
        .as_ref()
        .filter(|plane| !plane.storage_root.is_empty())
        .map(|plane| {
            sc_cdn::HttpTransportContext::from_pem_bundle_with_pool_config(
                &plane.trust_roots_pem,
                operational_policy.transport_pool,
            )
            .map(Arc::new)
            .map_err(|_| {
                ContentError::Sdk(SdkError::new(
                    ErrorCode::InvalidInput,
                    "the trust bundle is not usable",
                ))
            })
        })
        .transpose()?;
    let mut options = ContentEngineOptions {
        runtime: EngineOptions {
            event_capacity: config.event_capacity,
        },
        account_password_provider: Some(config.account_password_provider),
        cdn_transport,
        ..ContentEngineOptions::default()
    };
    if let Some((scheme, host, port, authorization)) = config
        .data_plane
        .as_ref()
        .and_then(|plane| plane.cdn_proxy.clone())
    {
        options = options.with_cdn_proxy_endpoint(scheme, host, port, authorization);
    }
    options.manifest_cache_root = config
        .data_plane
        .as_ref()
        .filter(|plane| !plane.storage_root.is_empty())
        .map(|plane| PathBuf::from(&plane.storage_root).join(".sc-content-cache"));
    let Some((mode, bootstrap)) = config.session else {
        if config
            .data_plane
            .as_ref()
            .is_some_and(|plane| !plane.storage_root.is_empty())
        {
            return Err(ContentError::Sdk(SdkError::new(
                ErrorCode::AuthenticationRequired,
                "a download storage root needs an account session",
            )));
        }
        return Ok(BuiltSessionContentEngine {
            engine: ContentEngine::new(options)?,
            plane: None,
            has_resolution_plane: false,
        });
    };
    let protocol_version = bootstrap.protocol_version;
    options = match mode {
        SessionEngineMode::Account => {
            options
                .with_account_session_from_bootstrap_with_policy(
                    bootstrap,
                    AccountSessionConfig {
                        protocol_version,
                        event_capacity: config.event_capacity,
                        machine_id: config.machine_id,
                        cell_id: None,
                        heartbeat_policy: None,
                    },
                    operational_policy.clone(),
                )
                .await?
        }
        SessionEngineMode::Anonymous => {
            options
                .with_anonymous_session_from_bootstrap(bootstrap)
                .await?
        }
    }
    .with_session_workshop_provider()
    .with_session_player_provider();

    let has_resolution_plane = options.content_resolver.is_some();
    let plane = match config.data_plane {
        Some(data_plane) if !data_plane.storage_root.is_empty() => {
            let resolver = options.content_resolver.clone().ok_or_else(|| {
                ContentError::Sdk(SdkError::new(
                    ErrorCode::AuthenticationRequired,
                    "this session cannot authorize content",
                ))
            })?;
            let transport = options.cdn_transport.clone().ok_or_else(|| {
                ContentError::Sdk(SdkError::new(
                    ErrorCode::InvalidInput,
                    "the session content transport is unavailable",
                ))
            })?;
            let composed = compose_session_content_plane_with_transport(
                resolver,
                data_plane.storage_root,
                data_plane.trust_roots_pem,
                data_plane.cdn_proxy,
                transport,
                &operational_policy,
            );
            let installed = composed.install_into(options);
            options = installed.0;
            Some(installed.1)
        }
        Some(_) | None => None,
    };
    let mut engine = ContentEngine::new(options)?;
    engine.workshop_branch = operational_policy.workshop_branch.clone();
    if let Some(plane) = &plane {
        plane.attach_lifecycle(engine.shared_lifecycle());
    }
    Ok(BuiltSessionContentEngine {
        engine,
        plane,
        has_resolution_plane,
    })
}

/// Composes the download and range arms over one cached authenticated resolver.
#[cfg(test)]
pub(crate) fn compose_session_content_plane(
    resolver: Arc<dyn ContentResolver>,
    storage_root: impl Into<PathBuf>,
    trust_roots_pem: Vec<u8>,
    proxy: Option<(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
) -> ComposedSessionContentPlane {
    let (download_sources, stream_sources) =
        CdnContentSourceFactory::session_plane_pair(trust_roots_pem.clone());
    compose_session_content_plane_with_sources(
        resolver,
        storage_root,
        trust_roots_pem,
        proxy,
        download_sources,
        stream_sources,
    )
}

fn compose_session_content_plane_with_transport(
    resolver: Arc<dyn ContentResolver>,
    storage_root: impl Into<PathBuf>,
    trust_roots_pem: Vec<u8>,
    proxy: Option<(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
    transport: Arc<sc_cdn::HttpTransportContext>,
    policy: &crate::ContentOperationalPolicy,
) -> ComposedSessionContentPlane {
    let (download_sources, stream_sources) =
        CdnContentSourceFactory::session_plane_pair_with_transport(transport);
    compose_session_content_plane_with_sources_and_policy(
        resolver,
        storage_root,
        trust_roots_pem,
        proxy,
        download_sources,
        stream_sources,
        policy,
    )
}

#[cfg(test)]
fn compose_session_content_plane_with_sources(
    resolver: Arc<dyn ContentResolver>,
    storage_root: impl Into<PathBuf>,
    trust_roots_pem: Vec<u8>,
    proxy: Option<(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
    download_sources: CdnContentSourceFactory,
    stream_sources: CdnContentSourceFactory,
) -> ComposedSessionContentPlane {
    compose_session_content_plane_with_sources_and_policy(
        resolver,
        storage_root,
        trust_roots_pem,
        proxy,
        download_sources,
        stream_sources,
        &crate::ContentOperationalPolicy::default(),
    )
}

fn compose_session_content_plane_with_sources_and_policy(
    resolver: Arc<dyn ContentResolver>,
    storage_root: impl Into<PathBuf>,
    trust_roots_pem: Vec<u8>,
    proxy: Option<(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
    mut download_sources: CdnContentSourceFactory,
    mut stream_sources: CdnContentSourceFactory,
    policy: &crate::ContentOperationalPolicy,
) -> ComposedSessionContentPlane {
    let resolver_cache = Arc::new(CachedResolver::with_limits(
        resolver,
        policy.resolution_cache_ttl,
        policy.resolution_cache_capacity,
    ));
    download_sources.chunk_timeouts = Some(policy.chunk_network_timeouts);
    stream_sources.chunk_timeouts = Some(policy.stream_network_timeouts);
    let resolver: Arc<dyn ContentResolver> = resolver_cache.clone();
    download_sources = download_sources.with_resolver(Arc::clone(&resolver));
    stream_sources = stream_sources.with_resolver(Arc::clone(&resolver));
    if let Some((scheme, host, port, authorization)) = proxy {
        download_sources =
            download_sources.with_proxy_endpoint(scheme, host.clone(), port, authorization.clone());
        stream_sources = stream_sources.with_proxy_endpoint(scheme, host, port, authorization);
    }
    let transport = download_sources.transport_context();
    let provider = SessionDownloadProvider::new(
        Arc::clone(&resolver),
        Arc::new(download_sources),
        Arc::new(DepotDirectoryLayout::new(storage_root)),
        trust_roots_pem.clone(),
    )
    .with_config(sc_download::DownloadConfig {
        budgets: policy.download_budgets,
        ..sc_download::DownloadConfig::default()
    })
    .with_retry_policy(policy.download_retry);
    ComposedSessionContentPlane {
        download_provider: Arc::new(provider),
        plane: Arc::new(SessionContentPlane {
            resolver_cache,
            resolver,
            stream_sources: Arc::new(stream_sources),
            transport,
            lifecycle: std::sync::RwLock::new(None),
            trust_roots_pem,
        }),
    }
}

/// A download provider that resolves and downloads inside this process.
pub struct SessionDownloadProvider {
    resolver: Arc<dyn ContentResolver>,
    sources: Arc<dyn ContentChunkSourceFactory>,
    layout: Arc<dyn DownloadLayout>,
    trust_roots_pem: Arc<Vec<u8>>,
    config: DownloadConfig,
    retry_policy: sc_download::TransientRetryPolicy,
    active: Arc<Mutex<ActiveDownloads>>,
}

#[derive(Debug, Default)]
struct ActiveDownloads {
    checkpoints: HashSet<PathBuf>,
    destinations: HashSet<String>,
}

/// The one process-wide async admission queue. It keeps queued tasks out of Tokio's blocking pool; the deeper
/// download governor remains responsible for fetch and memory leases once an admitted writer starts.
fn process_execution_slots() -> &'static Arc<tokio::sync::Semaphore> {
    static SLOTS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            sc_download::MAX_PROCESS_ACTIVE_TASKS,
        ))
    })
}

/// Durable paths one provider run owns exclusively.
///
/// A second task for the same content and destination would otherwise open the same journal and staging files
/// concurrently. The lease is process-local because handles are process-local; storage implementations that are
/// shared across processes still need their own file-locking policy.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct DownloadLeaseKey {
    checkpoint_path: PathBuf,
    destination: String,
}

#[derive(Debug)]
struct DownloadLease {
    active: Arc<Mutex<ActiveDownloads>>,
    key: DownloadLeaseKey,
}

impl Drop for DownloadLease {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.checkpoints.remove(&self.key.checkpoint_path);
            active.destinations.remove(&self.key.destination);
        }
    }
}

impl SessionDownloadProvider {
    /// Creates a provider over a resolver, a source factory, and a layout.
    pub fn new(
        resolver: Arc<dyn ContentResolver>,
        sources: Arc<dyn ContentChunkSourceFactory>,
        layout: Arc<dyn DownloadLayout>,
        trust_roots_pem: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            resolver,
            sources,
            layout,
            trust_roots_pem: Arc::new(trust_roots_pem.into()),
            config: DownloadConfig::default(),
            retry_policy: sc_download::TransientRetryPolicy::default(),
            active: Arc::new(Mutex::new(ActiveDownloads::default())),
        }
    }

    /// Replaces the engine's stage budgets and decode limits.
    pub fn with_config(mut self, config: DownloadConfig) -> Self {
        self.config = config;
        self
    }

    pub fn with_retry_policy(mut self, retry_policy: sc_download::TransientRetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }

    fn acquire(
        &self,
        destination: String,
        checkpoint_path: PathBuf,
    ) -> Result<DownloadLease, SdkError> {
        let key = DownloadLeaseKey {
            checkpoint_path,
            destination,
        };
        let mut active = self.active.lock().map_err(|_| {
            SdkError::new(
                ErrorCode::InternalError,
                "the active download table is unavailable",
            )
        })?;
        if active.checkpoints.contains(&key.checkpoint_path)
            || active.destinations.contains(&key.destination)
        {
            return Err(SdkError::new(
                ErrorCode::LimitExceeded,
                "this durable download target is already active",
            ));
        }
        active.checkpoints.insert(key.checkpoint_path.clone());
        active.destinations.insert(key.destination.clone());
        Ok(DownloadLease {
            active: Arc::clone(&self.active),
            key,
        })
    }
}

fn publish(events: &EventBus<TaskEvent>, event: TaskEvent) {
    let _ = events.publish(event);
}

/// Derives useful live network throughput from consecutive cumulative progress snapshots.
///
/// Positive deltas accumulate for at least 250 ms, bounding publication to four samples per second and avoiding
/// an absurd startup rate from a nanosecond-scale first callback. First-content visibility is reported separately.
struct ThroughputSampler {
    sampled_at: std::time::Instant,
    sampled_network_bytes: u64,
}

impl ThroughputSampler {
    const INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

    fn new() -> Self {
        Self {
            sampled_at: std::time::Instant::now(),
            sampled_network_bytes: 0,
        }
    }

    fn sample(&mut self, progress: TaskProgress) -> Option<u64> {
        let now = std::time::Instant::now();
        let elapsed = now.saturating_duration_since(self.sampled_at);
        let delta = progress
            .network_bytes
            .saturating_sub(self.sampled_network_bytes);
        if delta == 0 || elapsed < Self::INTERVAL {
            return None;
        }
        let rate = u128::from(delta)
            .checked_mul(1_000_000_000)?
            .checked_div(elapsed.as_nanos().max(1))?;
        self.sampled_at = now;
        self.sampled_network_bytes = progress.network_bytes;
        Some(u64::try_from(rate).unwrap_or(u64::MAX).max(1))
    }
}

impl DownloadProvider for SessionDownloadProvider {
    fn start<'a>(
        &'a self,
        request: DownloadRequest,
        cancellation: CancellationToken,
        events: EventBus<TaskEvent>,
    ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
        Box::pin(async move {
            let timing_origin = std::time::Instant::now();
            let timing_events = events.clone();
            let timing_observer: PreparationObserver = Arc::new(move |stage| {
                publish(
                    &timing_events,
                    TaskEvent::PreparationTiming {
                        stage,
                        elapsed_micros: u64::try_from(timing_origin.elapsed().as_micros())
                            .unwrap_or(u64::MAX),
                    },
                );
            });
            timing_observer(preparation_stage::RESOLUTION_STARTED);
            // `TaskCreated` and the one terminal event belong to the manager that wrapped this provider; this
            // provider publishes phases, progress, manifest, checkpoint, retry, challenge, and the paused
            // outcome. Publishing a terminal event here as well is what gave a host two of them.
            publish(
                &events,
                TaskEvent::PhaseChanged {
                    state: TaskState::Resolving,
                },
            );
            if cancellation.is_cancelled() {
                publish(
                    &events,
                    TaskEvent::PhaseChanged {
                        state: TaskState::Cancelled,
                    },
                );
                return Ok(DownloadResult {
                    committed_bytes: 0,
                    outcome: DownloadOutcome::Cancelled,
                });
            }

            let content = request.content;
            let destination = match request.destination.as_deref() {
                Some(value) => {
                    if sc_types::RelativePath::new(value).is_err() {
                        return Err(SdkError::new(
                            ErrorCode::InvalidInput,
                            "the download destination is not a safe relative path",
                        ));
                    }
                    value.to_owned()
                }
                None => self.layout.destination(content),
            };
            let checkpoint_path = self.layout.checkpoint_path(content);
            let lease = Arc::new(self.acquire(destination.clone(), checkpoint_path.clone())?);
            let target = match self
                .resolver
                .resolve_observed(
                    request.content,
                    self.trust_roots_pem.as_slice(),
                    timing_observer.clone(),
                )
                .await
            {
                Ok(target) => target,
                Err(error) => {
                    // The failing stage's own family, not one constant: a DNS/TLS failure must not tell the
                    // host to re-authenticate, and the free-form message still names the stage.
                    let failure = SdkError::new(error.error_code(), error.to_string());
                    // The typed failure is returned as it is: the manager that wrapped this provider publishes
                    // the one terminal event for it.
                    return Err(failure);
                }
            };
            let manifest_id = target.identity().manifest_id;
            publish(&events, TaskEvent::ManifestResolved { manifest_id });

            let manifest = target.manifest().clone();
            let total_decoded_bytes = manifest
                .files
                .iter()
                .filter(|file| !file.is_directory())
                .try_fold(0_u64, |total, file| total.checked_add(file.size));
            let expected_file_sha1 = target.expected_file_sha1().clone();
            // The engine decrypts each fetched chunk, so the granted depot key travels with the request; the
            // source is handed the encoded payload and nothing else.
            let depot_key = target.parts_ref().2;
            let requested_window = usize::try_from(request.chunk_concurrency).unwrap_or(usize::MAX);
            let effective_fetch_window = if requested_window == 0 {
                1
            } else {
                requested_window.min(sc_download::MAX_PROCESS_CHUNK_CONCURRENCY)
            };
            // A host-held control lets the same task be paused and resumed; the transport signal also stops
            // in-flight socket/TLS/body work instead of waiting for all network deadlines.
            let control = request.control.clone().unwrap_or_default();
            let transport_cancellation = sc_cdn::HttpCancellation::new();
            let source = self.sources.open_with_transport(
                &target,
                effective_fetch_window,
                transport_cancellation.clone(),
            )?;
            let depot_request = DepotDownloadRequest::new(
                manifest,
                self.layout.storage_root(content),
                destination.clone(),
                checkpoint_path.clone(),
            )
            .with_config(self.config)
            .with_decode_key(depot_key)
            .with_expected_file_sha1(expected_file_sha1)
            .with_chunk_concurrency(request.chunk_concurrency);
            drop(target);

            let source = crate::session_stream::SharedOpenedSource::new(source);
            let watcher_control = control.clone();
            let watcher_cancellation = cancellation.clone();
            let watcher_transport = transport_cancellation.clone();
            let watcher_events = events.clone();
            let watcher = tokio::spawn(async move {
                let mut throughput = ThroughputSampler::new();
                let mut last_received = 0_u64;
                loop {
                    tokio::select! {
                        _ = watcher_cancellation.cancelled() => {
                            watcher_transport.cancel();
                            watcher_control.cancel();
                            break;
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_millis(25)) => {
                            if watcher_control.is_cancelled() || watcher_control.is_paused() {
                                watcher_transport.cancel();
                                break;
                            }
                            let received = watcher_transport.received_bytes();
                            if received <= last_received {
                                continue;
                            }
                            let first_content = last_received == 0;
                            last_received = received;
                            let mut progress = TaskProgress::new(total_decoded_bytes);
                            progress.network_bytes = received;
                            let rate = throughput.sample(progress);
                            if first_content || rate.is_some() {
                                publish(
                                    &watcher_events,
                                    TaskEvent::NetworkProgress { network_bytes: received },
                                );
                            }
                            if let Some(network_bytes_per_second) = rate {
                                publish(
                                    &watcher_events,
                                    TaskEvent::ThroughputUpdated {
                                        network_bytes_per_second,
                                    },
                                );
                            }
                        }
                    }
                }
            });

            // Admission happens on the async side so queued downloads do not consume Tokio blocking threads.
            // One retained semaphore future preserves FIFO position; the timer only observes the synchronous
            // pause latch and never re-enters the permit race.
            let execution_slot = {
                let permit = Arc::clone(process_execution_slots()).acquire_owned();
                tokio::pin!(permit);
                loop {
                    tokio::select! {
                        result = &mut permit => {
                            match result {
                                Ok(slot) => break slot,
                                Err(_) => {
                                    watcher.abort();
                                    return Err(SdkError::new(
                                        ErrorCode::InternalError,
                                        "the download execution queue is closed",
                                    ));
                                }
                            }
                        }
                        _ = cancellation.cancelled() => {
                            watcher.abort();
                            return Ok(DownloadResult {
                                committed_bytes: 0,
                                outcome: DownloadOutcome::Cancelled,
                            });
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {
                            if control.is_cancelled() {
                                watcher.abort();
                                return Ok(DownloadResult {
                                    committed_bytes: 0,
                                    outcome: DownloadOutcome::Cancelled,
                                });
                            }
                            if control.is_paused() {
                                watcher.abort();
                                publish(
                                    &events,
                                    TaskEvent::PhaseChanged {
                                        state: TaskState::Paused,
                                    },
                                );
                                publish(&events, TaskEvent::Paused);
                                return Ok(DownloadResult {
                                    committed_bytes: 0,
                                    outcome: DownloadOutcome::Paused,
                                });
                            }
                        }
                    }
                }
            };
            timing_observer(preparation_stage::EXECUTION_ADMITTED);
            publish(
                &events,
                TaskEvent::PhaseChanged {
                    state: TaskState::Downloading,
                },
            );
            // The run reports each durably committed chunk here so the host's determinate bar advances during
            // the transfer, not only when the terminal checkpoint lands. The event is published on the
            // provider's own bus, and every progress event is published from this thread while the run is
            // inside `spawn_blocking`, so none of them can ever follow the terminal events published below.
            let progress_events = events.clone();
            let milestone_events = events.clone();
            let committed_transport = transport_cancellation.clone();
            let run_control = control.clone();
            let run_timing = timing_observer.clone();
            let run_lease = Arc::clone(&lease);
            let retry_policy = self.retry_policy;
            let run = tokio::task::spawn_blocking(move || {
                // The lease lives with the synchronous writer, not with the async join future. Dropping or
                // aborting a `DownloadTask` detaches `spawn_blocking` work rather than stopping its thread; if
                // the future owned this guard, another run could open the same journal and staging files while
                // that detached writer was still mutating them.
                let _lease = run_lease;
                let _execution_slot = execution_slot;
                let mut progress = |chunk_id: ChunkId, mut progress: TaskProgress| {
                    progress.network_bytes = progress
                        .network_bytes
                        .max(committed_transport.received_bytes());
                    publish(
                        &progress_events,
                        TaskEvent::ChunkProgress { chunk_id, progress },
                    );
                };
                let milestone_timing = run_timing;
                let mut milestones = move |milestone| {
                    let stage = match milestone {
                        DownloadMilestone::ResumeScanCompleted(progress) => {
                            // The scan has validated these staged bytes before the provider can fetch. Surface
                            // that durable baseline through status/events without pretending an old chunk was
                            // newly committed (which would fire the host's first-chunk behavior).
                            if progress.committed_bytes != 0 {
                                publish(
                                    &milestone_events,
                                    TaskEvent::CheckpointCommitted {
                                        committed_bytes: progress.committed_bytes,
                                    },
                                );
                            }
                            preparation_stage::RESUME_SCAN_COMPLETED
                        }
                        DownloadMilestone::FirstNetworkReceived => {
                            preparation_stage::FIRST_NETWORK_RECEIVED
                        }
                        DownloadMilestone::FirstWriteCompleted => {
                            preparation_stage::FIRST_WRITE_COMPLETED
                        }
                        DownloadMilestone::FirstCheckpointCompleted => {
                            preparation_stage::FIRST_CHECKPOINT_COMPLETED
                        }
                    };
                    milestone_timing(stage);
                };
                download_depot_observed_with_retry(
                    depot_request,
                    &source,
                    &run_control,
                    None,
                    Some(&mut progress),
                    Some(&mut milestones),
                    retry_policy,
                )
            })
            .await;
            let final_network_bytes = transport_cancellation.received_bytes();
            if final_network_bytes > 0 {
                publish(
                    &events,
                    TaskEvent::NetworkProgress {
                        network_bytes: final_network_bytes,
                    },
                );
            }
            watcher.abort();

            match run {
                Ok(Ok(result)) if result.paused() => {
                    // The run stopped for the host, not because it finished: the phase is published before the
                    // event so a polling host reads the paused state from its own status snapshot too.
                    publish(
                        &events,
                        TaskEvent::CheckpointCommitted {
                            committed_bytes: result.committed_bytes,
                        },
                    );
                    publish(
                        &events,
                        TaskEvent::PhaseChanged {
                            state: TaskState::Paused,
                        },
                    );
                    publish(&events, TaskEvent::Paused);
                    Ok(result)
                }
                Ok(Ok(result)) => {
                    // A cancelled run also stopped at a durable boundary, so it reports the same checkpoint; the
                    // phase is the run's own outcome and the terminal event belongs to the manager.
                    publish(
                        &events,
                        TaskEvent::CheckpointCommitted {
                            committed_bytes: result.committed_bytes,
                        },
                    );
                    let state = match result.outcome {
                        DownloadOutcome::Completed => TaskState::Completed,
                        DownloadOutcome::Cancelled => TaskState::Cancelled,
                        DownloadOutcome::Paused => TaskState::Paused,
                    };
                    publish(&events, TaskEvent::PhaseChanged { state });
                    Ok(result)
                }
                Ok(Err(error)) => {
                    // The pipeline already classified the failure - a storage, source, or decode family -
                    // so its own `sdk_error` is what travels to the manager, which publishes the terminal event.
                    Err(error.sdk_error())
                }
                Err(_) => Err(SdkError::new(
                    ErrorCode::InternalError,
                    "the download worker did not finish",
                )),
            }
        })
    }
}

/// The CDN-backed source factory: authorized candidates plus the granted Depot Key.
///
/// Trust arrives as PEM bytes rather than a path, because a platform store is not always a file: Android keeps
/// one PEM file per certificate and an application assembles the bundle itself.
pub struct CdnContentSourceFactory {
    transport: Result<Arc<sc_cdn::HttpTransportContext>, sc_cdn::HttpClientConfigError>,
    proxy: Option<(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
    resolver: Option<Arc<dyn ContentResolver>>,
    /// Whether the sources it opens hand out decoded payloads.
    ///
    /// The download engine decodes what it fetches, so it takes the encoded source; a streaming reader
    /// validates a chunk against the manifest's own checksum, which covers the decompressed payload, so it
    /// needs the decoding one. Handing a stream the encoded source made its first read fail the length check -
    /// the device reading `the range stream could not serve that read`.
    decoding: bool,
    chunk_timeouts: Option<sc_cdn::TimeoutPolicy>,
}

impl CdnContentSourceFactory {
    /// Creates a factory that trusts exactly the supplied bundle and hands out encoded payloads.
    pub fn from_pem(trust_roots_pem: impl Into<Vec<u8>>) -> Self {
        let trust_roots_pem = trust_roots_pem.into();
        let transport =
            sc_cdn::HttpTransportContext::from_pem_bundle(&trust_roots_pem).map(Arc::new);
        Self::from_transport(transport, false)
    }

    fn from_transport(
        transport: Result<Arc<sc_cdn::HttpTransportContext>, sc_cdn::HttpClientConfigError>,
        decoding: bool,
    ) -> Self {
        Self {
            transport,
            proxy: None,
            resolver: None,
            decoding,
            chunk_timeouts: None,
        }
    }

    /// Creates the same factory for a reader that needs decoded payloads.
    ///
    /// The trust input, the proxy, and the client construction are the same; only the payload the source
    /// hands back differs, which is the one thing a streaming reader and the download engine disagree about.
    pub fn decoding_from_pem(trust_roots_pem: impl Into<Vec<u8>>) -> Self {
        Self {
            decoding: true,
            ..Self::from_pem(trust_roots_pem)
        }
    }

    /// Creates encoded and decoded factories sharing one session-plane TLS parse and transport pool.
    pub fn session_plane_pair(trust_roots_pem: impl Into<Vec<u8>>) -> (Self, Self) {
        let trust_roots_pem = Arc::new(trust_roots_pem.into());
        let transport =
            sc_cdn::HttpTransportContext::from_pem_bundle(trust_roots_pem.as_slice()).map(Arc::new);
        (
            Self::from_transport(transport.clone(), true),
            Self::from_transport(transport, true),
        )
    }

    pub(crate) fn session_plane_pair_with_transport(
        transport: Arc<sc_cdn::HttpTransportContext>,
    ) -> (Self, Self) {
        let transport = Ok(transport);
        (
            Self::from_transport(transport.clone(), true),
            Self::from_transport(transport, true),
        )
    }

    fn transport_context(&self) -> Option<Arc<sc_cdn::HttpTransportContext>> {
        self.transport.as_ref().ok().cloned()
    }

    /// Reads the bundle from a file, which is what a desktop or test host usually has.
    pub fn from_pem_file(path: impl AsRef<Path>) -> Result<Self, SdkError> {
        let bundle = std::fs::read(path).map_err(|_| {
            SdkError::new(
                ErrorCode::InvalidInput,
                "the trust bundle could not be read",
            )
        })?;
        Ok(Self::from_pem(bundle))
    }

    fn with_resolver(mut self, resolver: Arc<dyn ContentResolver>) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// Routes CDN requests through an HTTP proxy.
    ///
    /// A network that blocks the CDN edges directly - the same network that blocks the CM directory - reaches
    /// them through a host-run bridge, so this input belongs beside the CM candidate list.
    pub fn with_proxy(mut self, host: impl Into<String>, port: u16) -> Self {
        self.proxy = Some((sc_cdn::ProxyScheme::Http, host.into(), port, None));
        self
    }

    pub fn with_proxy_authorization(
        self,
        host: impl Into<String>,
        port: u16,
        authorization: Option<sc_cdn::Secret>,
    ) -> Self {
        self.with_proxy_endpoint(sc_cdn::ProxyScheme::Http, host, port, authorization)
    }

    pub fn with_proxy_endpoint(
        mut self,
        scheme: sc_cdn::ProxyScheme,
        host: impl Into<String>,
        port: u16,
        authorization: Option<sc_cdn::Secret>,
    ) -> Self {
        self.proxy = Some((scheme, host.into(), port, authorization));
        self
    }

    /// Returns the configured proxy, so a caller can assert what was applied.
    pub fn proxy(&self) -> Option<(sc_cdn::ProxyScheme, &str, u16)> {
        self.proxy
            .as_ref()
            .map(|(scheme, host, port, _)| (*scheme, host.as_str(), *port))
    }

    /// Whether the sources this factory opens hand out decoded payloads.
    ///
    /// A host wires two of these over one trust bundle - one per arm - so this is what says which arm it got,
    /// exactly as [`Self::proxy`] says which route.
    pub const fn decodes_payloads(&self) -> bool {
        self.decoding
    }

    fn client_config(&self, cancellation: sc_cdn::HttpCancellation) -> sc_cdn::CdnConfig {
        let mut timeouts = self.chunk_timeouts.unwrap_or_default();
        if self.chunk_timeouts.is_none() && !self.decoding {
            timeouts.no_progress = std::time::Duration::from_secs(8);
        }
        sc_cdn::CdnConfig {
            timeouts,
            address_policy: if self.proxy.is_some() {
                sc_cdn::AddressPolicy::Any
            } else {
                sc_cdn::AddressPolicy::PublicOnly
            },
            proxy: match &self.proxy {
                Some((scheme, host, port, authorization)) => sc_cdn::ProxyPolicy::Endpoint {
                    scheme: *scheme,
                    host: host.clone(),
                    port: *port,
                    authorization: authorization.clone(),
                },
                None => sc_cdn::ProxyPolicy::Direct,
            },
            auth_placement: sc_cdn::AuthPlacement::Query,
            omit_connection_close: true,
            prefer_ipv4: false,
            cancellation: Some(cancellation),
            ..sc_cdn::CdnConfig::default()
        }
    }
}

type OperationalCdnClient = sc_cdn::CdnClient<
    sc_cdn::TlsHttpClient,
    crate::account_session::OperatorTrustProfile,
    sc_cdn::NoAuthorizationRefresh,
>;

fn build_cdn_client_set(
    target: &ContentTarget,
    transport: Arc<sc_cdn::HttpTransportContext>,
    config: sc_cdn::CdnConfig,
) -> Result<
    (
        OperationalCdnClient,
        crate::cdn_chunk_source::CdnClientBuilder<
            sc_cdn::TlsHttpClient,
            crate::account_session::OperatorTrustProfile,
            sc_cdn::NoAuthorizationRefresh,
        >,
    ),
    DownloadError,
> {
    let (identity, _, depot_key, manifest_request_code, candidates, authorizations, generation) =
        target.parts_ref();
    let access = sc_cdn::DepotAccess {
        app_id: identity.app_id,
        depot_id: identity.depot_id,
        manifest_id: identity.manifest_id,
        depot_key,
        manifest_request_code,
        candidates,
        candidate_authorizations: authorizations,
    };
    let make_http = move |transport: &sc_cdn::HttpTransportContext| {
        if generation == 0 {
            transport.client(sc_cdn::TlsHttpClientConfig::default())
        } else {
            transport.client_for_generation(generation, sc_cdn::TlsHttpClientConfig::default())
        }
        .map_err(|_| {
            DownloadError::SourcePermanent(
                "the HTTPS client configuration is not usable".to_owned(),
            )
        })
    };
    let health = std::sync::Arc::new(sc_cdn::CandidateHealth::new());
    let first = sc_cdn::CdnClient::new(
        make_http(&transport)?,
        crate::account_session::OperatorTrustProfile,
        sc_cdn::NoAuthorizationRefresh,
        access.clone(),
        config.clone(),
    )
    .map_err(|_| DownloadError::SourcePermanent("the CDN client could not be built".to_owned()))?
    .with_health(health.clone());
    let builder = Box::new(move |rotation: usize| {
        let health = health.clone();
        let mut access = access.clone();
        access.rotate(rotation);
        sc_cdn::CdnClient::new(
            make_http(&transport)?,
            crate::account_session::OperatorTrustProfile,
            sc_cdn::NoAuthorizationRefresh,
            access,
            config.clone(),
        )
        .map_err(|_| DownloadError::SourcePermanent("the CDN client could not be built".to_owned()))
        .map(|client| client.with_health(health))
    });
    Ok((first, builder))
}

fn map_continuation_failure(error: ContentResolutionError) -> DownloadError {
    if error.stage == crate::ContentResolutionStage::SessionGenerationLost {
        return DownloadError::SessionGenerationLost;
    }
    match error.error_code() {
        ErrorCode::ContentDirectoryUnavailable => DownloadError::ContentDirectoryUnavailable,
        ErrorCode::ManifestTransportUnavailable => DownloadError::ManifestTransportUnavailable,
        ErrorCode::CdnUnavailable
        | ErrorCode::NetworkTimeout
        | ErrorCode::NetworkChanged
        | ErrorCode::ProxyFailure => DownloadError::Source(error.to_string()),
        _ => DownloadError::SourcePermanent(error.to_string()),
    }
}

impl ContentChunkSourceFactory for CdnContentSourceFactory {
    fn open(
        &self,
        target: &ContentTarget,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        self.open_with_budget(target, sc_download::MAX_PROCESS_CHUNK_CONCURRENCY)
    }

    fn open_with_budget(
        &self,
        target: &ContentTarget,
        fetch_window: usize,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        self.open_with_transport(target, fetch_window, sc_cdn::HttpCancellation::new())
    }

    fn open_with_transport(
        &self,
        target: &ContentTarget,
        fetch_window: usize,
        cancellation: sc_cdn::HttpCancellation,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        let pool_budget = fetch_window.clamp(1, sc_download::MAX_PROCESS_CHUNK_CONCURRENCY);
        let depot_key = target.parts_ref().2;
        let transport = self
            .transport
            .as_ref()
            .map_err(|_| SdkError::new(ErrorCode::InvalidInput, "the trust bundle is not usable"))?
            .clone();
        let continuation_cancellation = cancellation.clone();
        let config = self.client_config(cancellation);
        let (client, builder) = build_cdn_client_set(target, transport.clone(), config.clone())
            .map_err(|error| error.sdk_error())?;
        let continuation = self.resolver.as_ref().map(|resolver| {
            let resolver = Arc::clone(resolver);
            let current = Arc::new(Mutex::new(Arc::new(target.clone())));
            let handle = tokio::runtime::Handle::current();
            Arc::new(move || {
                let exhausted = current
                    .lock()
                    .map_err(|_| {
                        DownloadError::SourcePermanent(
                            "content continuation lock is poisoned".to_owned(),
                        )
                    })?
                    .clone();
                if continuation_cancellation.is_cancelled() {
                    return Err(DownloadError::Cancelled);
                }
                if tokio::runtime::Handle::try_current()
                    .is_ok_and(|current| current.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread)
                {
                    return Err(DownloadError::SourcePermanent(
                        "a synchronous range read cannot authorize another CDN window on a current-thread runtime"
                            .to_owned(),
                    ));
                }
                let resolver = Arc::clone(&resolver);
                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                let continuation_task = handle.spawn(async move {
                    let result = resolver.advance_access(&exhausted, Arc::new(|_| {})).await;
                    let _ = sender.send(result);
                });
                let wait = || loop {
                    if continuation_cancellation.is_cancelled() {
                        return Err(DownloadError::Cancelled);
                    }
                    match receiver.recv_timeout(std::time::Duration::from_millis(25)) {
                        Ok(result) => return Ok(result),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            return Err(DownloadError::SourcePermanent(
                                "content continuation worker stopped".to_owned(),
                            ));
                        }
                    }
                };
                let next = if tokio::runtime::Handle::try_current().is_ok() {
                    tokio::task::block_in_place(wait)
                } else {
                    wait()
                };
                if next.is_err() {
                    continuation_task.abort();
                }
                let next = next?.map_err(map_continuation_failure)?;
                let Some(next) = next else {
                    return Ok(None);
                };
                let (first, builder) =
                    build_cdn_client_set(&next, transport.clone(), config.clone())?;
                *current.lock().map_err(|_| {
                    DownloadError::SourcePermanent(
                        "content continuation lock is poisoned".to_owned(),
                    )
                })? = next;
                Ok(Some(crate::cdn_chunk_source::ContinuedClientSet {
                    first,
                    builder,
                }))
            }) as crate::cdn_chunk_source::CdnClientContinuation<OperationalCdnClient>
        });
        // Which payload the source hands back is the only difference between the two arms: the download engine
        // decodes what it fetches, and a streaming reader needs the decoded bytes because the manifest's
        // checksum covers them.
        if self.decoding {
            return Ok(Box::new(
                crate::cdn_chunk_source::DecodingCdnSource::with_continuation(
                    client,
                    depot_key,
                    builder,
                    pool_budget,
                    continuation,
                ),
            ));
        }
        let source = crate::cdn_chunk_source::EncodedCdnSource::with_continuation(
            client,
            builder,
            pool_budget,
            continuation,
        );
        Ok(Box::new(source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_throughput_waits_for_a_bounded_interval_then_reports_before_completion() {
        let mut sampler = ThroughputSampler::new();
        assert_eq!(
            sampler.sample(TaskProgress {
                network_bytes: 1_024,
                ..TaskProgress::default()
            }),
            None,
            "the first callback must not divide by a startup-scale duration"
        );
        sampler.sampled_at -= ThroughputSampler::INTERVAL;
        let rate = sampler
            .sample(TaskProgress {
                network_bytes: 4_096,
                ..TaskProgress::default()
            })
            .expect("a second in-flight progress sample after the interval has a rate");
        assert!(rate > 0);
    }

    /// Two Workshop items of one application are the same app and depot with different manifests, so a journal
    /// keyed by app and depot alone is one journal for two different downloads. The path has to carry the
    /// manifest: that mismatch is what a device reported as `Steam Content SDK download failed (storage):
    /// checkpoint identity mismatch` on the second item of `app 431960 depot 431960`.
    #[test]
    fn a_journal_path_is_per_manifest_not_per_depot() {
        let layout = DepotDirectoryLayout::new("/tmp/sc-layout");
        let first = ContentId::new(
            AppId::new(431_960),
            DepotId::new(431_960),
            ManifestId::new(1),
        );
        let second = ContentId::new(
            AppId::new(431_960),
            DepotId::new(431_960),
            ManifestId::new(2),
        );
        assert_ne!(
            layout.checkpoint_path(first),
            layout.checkpoint_path(second),
            "two items of one depot must not share a journal"
        );
        assert_ne!(
            layout.destination(first),
            layout.destination(second),
            "two items of one depot must not publish into one mixed tree"
        );
        assert_eq!(
            layout.checkpoint_path(first),
            layout.checkpoint_path(first),
            "the same content must keep its own journal so a resume can find it"
        );
    }
    #[test]
    fn an_active_download_lease_rejects_the_same_durable_target_until_release() {
        let pieces = vec![payload(1, b"one")];
        let root = root();
        let provider = SessionDownloadProvider::new(
            Arc::new(FixedResolver {
                target: target(&pieces),
            }),
            Arc::new(FixedFactory {
                payloads: HashMap::new(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            Vec::new(),
        );
        let checkpoint = root.join("checkpoints/7-8-9.journal");
        let first = provider
            .acquire("7-8-9".to_owned(), checkpoint.clone())
            .expect("first run owns the durable target");
        let second = provider
            .acquire("another-tree".to_owned(), checkpoint.clone())
            .expect_err("one journal must not be shared even when destinations differ");
        assert_eq!(second.code, ErrorCode::LimitExceeded);
        let third = provider
            .acquire("7-8-9".to_owned(), root.join("other.journal"))
            .expect_err("one destination must not mix two active manifests");
        assert_eq!(third.code, ErrorCode::LimitExceeded);
        drop(first);
        provider
            .acquire("7-8-9".to_owned(), checkpoint)
            .expect("the lease is released when the run ends");
        let _ = std::fs::remove_dir_all(root);
    }

    /// One trust bundle, two arms: the download factory hands out encoded payloads and the streaming one
    /// decoded, which is the single difference between them.
    #[test]
    fn the_two_arms_differ_only_in_the_payload_they_hand_back() {
        let (download, stream) = CdnContentSourceFactory::session_plane_pair(vec![1_u8, 2]);
        assert_eq!(download.transport.is_ok(), stream.transport.is_ok());
        assert!(!download.decodes_payloads());
        assert!(stream.decodes_payloads());
        assert_eq!(download.proxy(), None);
        assert_eq!(stream.proxy(), None);
        assert_eq!(
            download.with_proxy("127.0.0.1", 8_080).proxy(),
            stream.with_proxy("127.0.0.1", 8_080).proxy()
        );
    }

    #[test]
    fn operational_chunk_downloads_override_only_the_no_progress_timeout() {
        let download = CdnContentSourceFactory::from_pem(vec![1_u8, 2]);
        let stream = CdnContentSourceFactory::decoding_from_pem(vec![1_u8, 2]);
        let default_timeouts = sc_cdn::TimeoutPolicy::default();
        let expected_download_timeouts = sc_cdn::TimeoutPolicy {
            no_progress: std::time::Duration::from_secs(8),
            ..default_timeouts
        };

        assert_eq!(
            download
                .client_config(sc_cdn::HttpCancellation::new())
                .timeouts,
            expected_download_timeouts
        );
        assert_eq!(
            stream
                .client_config(sc_cdn::HttpCancellation::new())
                .timeouts,
            default_timeouts
        );
    }

    use sc_types::{
        AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
        ManifestId, RelativePath,
    };
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ROOT: AtomicUsize = AtomicUsize::new(0);

    fn root() -> PathBuf {
        let suffix = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "sc-session-download-{}-{suffix}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    /// The depot key every fixture target grants, so a fixture chunk is encrypted the way a real one is.
    const FIXTURE_KEY: [u8; 32] = [0x11; 32];

    /// Builds one manifest chunk beside the payload a CDN would serve for it.
    ///
    /// A real payload is encrypted - the download engine decrypts and decompresses what it fetches - so the
    /// fixture encrypts the plaintext under the same key its target grants. `compressed_size` is therefore the
    /// encrypted length while `uncompressed_size` stays the content length, which is exactly the pair the
    /// engine checks.
    fn payload(id: u8, text: &[u8]) -> (ManifestChunk, Vec<u8>) {
        let encrypted =
            sc_depot::encrypt_chunk_for_fixture(text, &FIXTURE_KEY, &[id; 16]).expect("encrypt");
        (
            ManifestChunk {
                id: ChunkId::from_bytes([id; 20]),
                offset: 0,
                compressed_size: u64::try_from(encrypted.len()).unwrap(),
                uncompressed_size: u64::try_from(text.len()).unwrap(),
                checksum: sc_depot::chunk_checksum(text),
                compression: ChunkCompression::Stored,
            },
            encrypted,
        )
    }

    fn target(payloads: &[(ManifestChunk, Vec<u8>)]) -> ContentTarget {
        target_with_manifest(payloads, 9)
    }

    /// The same fixture with a chosen manifest, because two Workshop items of one application are one app and
    /// one depot with two manifests.
    fn target_with_manifest(
        payloads: &[(ManifestChunk, Vec<u8>)],
        manifest_id: u64,
    ) -> ContentTarget {
        // A real plan requires contiguous offsets, so the fixture lays its chunks out the way a manifest does.
        let mut offset = 0_u64;
        let chunks: Vec<ManifestChunk> = payloads
            .iter()
            .map(|(chunk, _payload)| {
                let mut chunk = chunk.clone();
                // Offsets are in the file, so they advance by the content length, not by the encoded one.
                chunk.offset = offset;
                offset = offset.saturating_add(chunk.uncompressed_size);
                chunk
            })
            .collect();
        let manifest = DepotManifest::new(
            AppId::new(7),
            DepotId::new(8),
            ManifestId::new(manifest_id),
            vec![ManifestFile {
                path: RelativePath::new("one.txt").expect("path"),
                size: payloads
                    .iter()
                    .map(|(chunk, _)| chunk.uncompressed_size)
                    .sum(),
                flags: 0,
                chunks,
            }],
        );
        ContentTarget::new(
            ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(manifest_id)),
            manifest,
            FIXTURE_KEY,
            12,
            Vec::new(),
            Vec::new(),
        )
    }

    struct FixedResolver {
        target: ContentTarget,
    }

    impl ContentResolver for FixedResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
            let manifest = self.target.manifest().clone();
            let identity = self.target.identity();
            Box::pin(async move {
                Ok(Arc::new(ContentTarget::new(
                    identity,
                    manifest,
                    [0x11; 32],
                    12,
                    Vec::new(),
                    Vec::new(),
                )))
            })
        }
    }

    /// Resolves each content identity to its own manifest, so one provider can serve two items of one depot.
    struct CountingResolver {
        target: Arc<ContentTarget>,
        calls: Arc<AtomicUsize>,
    }

    impl ContentResolver for CountingResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let target = Arc::clone(&self.target);
            Box::pin(async move { Ok(target) })
        }
    }

    struct InvalidatingResolver {
        target: Arc<ContentTarget>,
        invalidations: Arc<AtomicUsize>,
    }

    impl ContentResolver for InvalidatingResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
            let target = Arc::clone(&self.target);
            Box::pin(async move { Ok(target) })
        }

        fn invalidate(&self, _content: ContentId) {
            self.invalidations.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct PerContentResolver {
        targets: HashMap<ContentId, Arc<ContentTarget>>,
    }

    impl ContentResolver for PerContentResolver {
        fn resolve<'a>(
            &'a self,
            content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
            let target = self.targets.get(&content).cloned();
            Box::pin(async move {
                target.ok_or(ContentResolutionError {
                    stage: crate::ContentResolutionStage::ManifestFetch,
                    result: None,
                    cdn: None,
                    manifest: None,
                })
            })
        }
    }

    struct RefusingResolver {
        error: ContentResolutionError,
    }

    impl ContentResolver for RefusingResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> BoxFuture<'a, Result<Arc<ContentTarget>, ContentResolutionError>> {
            let error = self.error;
            Box::pin(async move { Err(error) })
        }
    }

    struct FailingSource {
        error: Failing,
    }

    /// The two pipeline families a shipped chunk source can produce that the FFI publishes as their own
    /// ordinals rather than one internal failure.
    #[derive(Clone, Copy)]
    enum Failing {
        Corrupted,
        Source,
        Authorization,
        CandidateSet,
    }

    impl Failing {
        fn error(self) -> DownloadError {
            match self {
                Self::Corrupted => DownloadError::Decode(sc_depot::DepotError::ChecksumMismatch {
                    expected: 1,
                    actual: 2,
                }),
                Self::Source => DownloadError::MissingChunk(ChunkId::from_bytes([9; 20])),
                Self::Authorization => DownloadError::AuthorizationExhausted,
                Self::CandidateSet => DownloadError::CandidateSetExhausted(
                    "synthetic candidate exhaustion".to_owned(),
                ),
            }
        }
    }

    impl SharedChunkSource for FailingSource {
        fn fetch(&self, _chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            Err(self.error.error())
        }
    }

    struct FailingFactory {
        error: Failing,
    }

    impl ContentChunkSourceFactory for FailingFactory {
        fn open(
            &self,
            _target: &ContentTarget,
        ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
            Ok(Box::new(FailingSource { error: self.error }))
        }
    }

    struct RecoveringFactory {
        opens: Arc<AtomicUsize>,
        failures: usize,
        error: Failing,
        payloads: HashMap<ChunkId, Vec<u8>>,
    }

    impl ContentChunkSourceFactory for RecoveringFactory {
        fn open(
            &self,
            _target: &ContentTarget,
        ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
            let open = self.opens.fetch_add(1, Ordering::Relaxed);
            if open < self.failures {
                Ok(Box::new(FailingSource { error: self.error }))
            } else {
                Ok(Box::new(FixedSource {
                    payloads: self.payloads.clone(),
                }))
            }
        }
    }

    struct FixedSource {
        payloads: HashMap<ChunkId, Vec<u8>>,
    }

    impl SharedChunkSource for FixedSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    struct FixedFactory {
        payloads: HashMap<ChunkId, Vec<u8>>,
    }

    struct BlockingSource {
        payloads: HashMap<ChunkId, Vec<u8>>,
        entered: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl SharedChunkSource for BlockingSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let (entered, entered_wake) = &*self.entered;
            *entered.lock().expect("entered lock") = true;
            entered_wake.notify_all();
            let (release, release_wake) = &*self.release;
            let mut released = release.lock().expect("release lock");
            while !*released {
                released = release_wake.wait(released).expect("release wait");
            }
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    struct BlockingFactory {
        payloads: HashMap<ChunkId, Vec<u8>>,
        entered: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl ContentChunkSourceFactory for BlockingFactory {
        fn open(
            &self,
            _target: &ContentTarget,
        ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
            Ok(Box::new(BlockingSource {
                payloads: self.payloads.clone(),
                entered: Arc::clone(&self.entered),
                release: Arc::clone(&self.release),
            }))
        }
    }

    struct PartialBodyFactory {
        payloads: HashMap<ChunkId, Vec<u8>>,
        entered: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl ContentChunkSourceFactory for PartialBodyFactory {
        fn open(
            &self,
            _target: &ContentTarget,
        ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
            unreachable!("the provider opens this fixture with its run transport")
        }

        fn open_with_transport(
            &self,
            _target: &ContentTarget,
            _fetch_window: usize,
            transport: sc_cdn::HttpCancellation,
        ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
            transport.record_received_bytes(2);
            Ok(Box::new(BlockingSource {
                payloads: self.payloads.clone(),
                entered: Arc::clone(&self.entered),
                release: Arc::clone(&self.release),
            }))
        }
    }

    impl ContentChunkSourceFactory for FixedFactory {
        fn open(
            &self,
            _target: &ContentTarget,
        ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
            Ok(Box::new(FixedSource {
                payloads: self.payloads.clone(),
            }))
        }
    }

    #[tokio::test]
    async fn dropping_a_download_task_keeps_its_durable_target_leased_until_the_writer_stops() {
        let pieces = vec![payload(1, b"blocked writer")];
        let payloads = pieces
            .iter()
            .map(|(chunk, data)| (chunk.id, data.clone()))
            .collect();
        let entered = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let root = root();
        let provider = Arc::new(SessionDownloadProvider::new(
            Arc::new(FixedResolver {
                target: target(&pieces),
            }),
            Arc::new(BlockingFactory {
                payloads,
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            Vec::new(),
        ));
        let engine = crate::ContentEngine::new(crate::ContentEngineOptions {
            download_provider: Some(provider.clone()),
            ..crate::ContentEngineOptions::default()
        })
        .expect("engine");
        engine.start().expect("start");
        let task = engine
            .downloads()
            .start(DownloadRequest::new(ContentId::new(
                AppId::new(7),
                DepotId::new(8),
                ManifestId::new(9),
            )))
            .await
            .expect("task");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !*entered.0.lock().expect("entered lock") && std::time::Instant::now() < deadline {
            tokio::task::yield_now().await;
        }
        assert!(
            *entered.0.lock().expect("entered lock"),
            "writer did not start"
        );
        drop(task);

        let duplicate = provider.acquire("7-8-9".to_owned(), root.join("7-8-9.journal"));
        assert_eq!(
            duplicate
                .expect_err("the detached blocking writer must retain the lease")
                .code,
            ErrorCode::LimitExceeded
        );

        let (release_lock, release_wake) = &*release;
        *release_lock.lock().expect("release lock") = true;
        release_wake.notify_all();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match provider.acquire("7-8-9".to_owned(), root.join("7-8-9.journal")) {
                Ok(lease) => {
                    drop(lease);
                    break;
                }
                Err(_) if std::time::Instant::now() < deadline => {
                    tokio::task::yield_now().await;
                }
                Err(error) => panic!("writer did not release lease: {error}"),
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn partial_transport_body_progress_is_visible_before_fetch_completion() {
        let pieces = vec![payload(1, b"abcdef")];
        let payloads = pieces
            .iter()
            .map(|(chunk, data)| (chunk.id, data.clone()))
            .collect();
        let entered = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let root = root();
        let provider = Arc::new(SessionDownloadProvider::new(
            Arc::new(FixedResolver {
                target: target(&pieces),
            }),
            Arc::new(PartialBodyFactory {
                payloads,
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            Vec::new(),
        ));
        let bus = EventBus::new(32).expect("bus");
        let mut receiver = bus.subscribe();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let cancellation = engine
            .create_task()
            .expect("task handle")
            .cancellation_token();
        let run = tokio::spawn({
            let bus = bus.clone();
            async move {
                provider
                    .start(
                        DownloadRequest::new(ContentId::new(
                            AppId::new(7),
                            DepotId::new(8),
                            ManifestId::new(9),
                        )),
                        cancellation,
                        bus,
                    )
                    .await
            }
        });

        let visible = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                if let TaskEvent::NetworkProgress { network_bytes } = receiver.recv().await.unwrap()
                {
                    break network_bytes;
                }
            }
        })
        .await
        .expect("partial network progress");
        assert_eq!(visible, 2);
        assert!(!run.is_finished(), "the source fetch is still blocked");

        let (released, wake) = &*release;
        *released.lock().expect("release lock") = true;
        wake.notify_all();
        run.await.expect("provider task").expect("download");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn a_provider_downloads_a_resolved_target_and_reports_its_events() {
        let first = b"first chunk";
        let second = b"second chunk";
        let pieces = vec![payload(1, first), payload(2, second)];
        // The published file holds the decoded content, not the encoded payloads that crossed the wire.
        let expected: Vec<u8> = [first.as_slice(), second.as_slice()].concat();
        let root = root();
        let provider = SessionDownloadProvider::new(
            Arc::new(FixedResolver {
                target: target(&pieces),
            }),
            Arc::new(FixedFactory {
                payloads: pieces
                    .iter()
                    .map(|(chunk, data)| (chunk.id, data.clone()))
                    .collect(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );
        let bus = EventBus::new(32).expect("bus");
        let mut receiver = bus.subscribe();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let cancellation = engine
            .create_task()
            .expect("task handle")
            .cancellation_token();
        let result = provider
            .start(
                DownloadRequest::new(ContentId::new(
                    AppId::new(7),
                    DepotId::new(8),
                    ManifestId::new(9),
                )),
                cancellation,
                bus.clone(),
            )
            .await
            .expect("download");
        assert_eq!(
            result.committed_bytes,
            u64::try_from(expected.len()).unwrap()
        );

        let total = u64::try_from(expected.len()).unwrap();
        let mut kinds: Vec<&'static str> = Vec::new();
        let mut progress: Vec<(ChunkId, u64)> = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            match event {
                TaskEvent::TaskCreated { .. } => kinds.push("created"),
                TaskEvent::PhaseChanged { state } => kinds.push(match state {
                    TaskState::Resolving => "resolving",
                    TaskState::Downloading => "downloading",
                    TaskState::Completed => "completed",
                    _ => "phase",
                }),
                TaskEvent::ManifestResolved { .. } => kinds.push("manifest_resolved"),
                TaskEvent::CheckpointCommitted { .. } => kinds.push("checkpoint"),
                TaskEvent::ChunkProgress {
                    chunk_id,
                    progress: snapshot,
                } => {
                    // A mid-run report carries the run's own total, which is what lets a host render a
                    // fraction during the transfer instead of a bare counter.
                    assert_eq!(snapshot.total_decoded_bytes, Some(total));
                    progress.push((chunk_id, snapshot.committed_bytes));
                    kinds.push("progress");
                }
                TaskEvent::Completed => kinds.push("done"),
                _ => kinds.push("other"),
            }
        }
        assert!(kinds.contains(&"resolving"), "events: {kinds:?}");
        assert!(kinds.contains(&"manifest_resolved"), "events: {kinds:?}");
        assert!(kinds.contains(&"downloading"), "events: {kinds:?}");
        assert!(kinds.contains(&"checkpoint"), "events: {kinds:?}");
        // The run's own outcome is published as a phase, and the provider publishes no terminal event and no
        // `TaskCreated`: the manager that wrapped it owns those, which is what stops a host seeing two.
        assert!(kinds.contains(&"completed"), "events: {kinds:?}");
        assert!(!kinds.contains(&"created"), "events: {kinds:?}");
        assert!(!kinds.contains(&"done"), "events: {kinds:?}");

        // Every committed chunk reaches the host's bus while the run is in flight, in commit order, with a
        // committed count that only grows and whose last report is the item's own total. That is exactly the
        // sequence a determinate progress bar needs, and the first report is short of the total, so the bar
        // moves before the run ends rather than jumping from 0 to 100 when it does.
        assert_eq!(progress.len(), pieces.len(), "progress: {progress:?}");
        assert!(
            progress.windows(2).all(|pair| pair[0].1 <= pair[1].1),
            "committed bytes must not go backwards: {progress:?}"
        );
        assert_eq!(
            progress.last().map(|(_, committed)| *committed),
            Some(total)
        );
        assert!(progress[0].1 < total, "progress: {progress:?}");
        assert_eq!(
            progress
                .iter()
                .map(|(chunk_id, _)| *chunk_id)
                .collect::<Vec<_>>(),
            pieces.iter().map(|(chunk, _)| chunk.id).collect::<Vec<_>>(),
            "each report names the chunk that just committed"
        );

        let published = root.join("7-8-9").join("one.txt");
        let written = std::fs::read(&published).expect("published file");
        assert_eq!(written, expected);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A per-chunk stream is a burst, and the bus is a fixed ring: an app polling every 250 ms falls behind
    /// while thousands of chunks commit. The ring drops the *oldest* events for a lagging cursor, so the
    /// intermediate progress reports can be missed - a bar that skips forward is still a bar - but the terminal
    /// events are published after the run returns and can never be interleaved with progress, so they cannot be
    /// the ones dropped. This pins that down: a run whose progress far outnumbers the bus capacity still ends
    /// with the total and the completed phase waiting on the host's cursor.
    #[tokio::test]
    async fn a_progress_burst_cannot_displace_the_terminal_events() {
        let pieces: Vec<(ManifestChunk, Vec<u8>)> =
            (1..=200_u8).map(|id| payload(id, &[id])).collect();
        let total: u64 = pieces
            .iter()
            .map(|(chunk, _)| chunk.uncompressed_size)
            .sum();
        let root = root();
        let provider = SessionDownloadProvider::new(
            Arc::new(FixedResolver {
                target: target(&pieces),
            }),
            Arc::new(FixedFactory {
                payloads: pieces
                    .iter()
                    .map(|(chunk, data)| (chunk.id, data.clone()))
                    .collect(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );
        // Deliberately far smaller than the burst: the receiver starts at the oldest event and is not read
        // until the run is over, which is the worst case an app polling on a slow cadence can produce.
        let bus = EventBus::new(4).expect("bus");
        let mut receiver = bus.subscribe();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let cancellation = engine
            .create_task()
            .expect("task handle")
            .cancellation_token();
        let result = provider
            .start(
                DownloadRequest::new(ContentId::new(
                    AppId::new(7),
                    DepotId::new(8),
                    ManifestId::new(9),
                )),
                cancellation,
                bus.clone(),
            )
            .await
            .expect("download");
        assert_eq!(result.committed_bytes, total);

        let mut dropped = 0_u64;
        let mut terminal_committed = None;
        let mut saw_completed_phase = false;
        loop {
            match receiver.try_recv() {
                Ok(TaskEvent::CheckpointCommitted { committed_bytes }) => {
                    terminal_committed = Some(committed_bytes);
                }
                Ok(TaskEvent::PhaseChanged {
                    state: TaskState::Completed,
                }) => saw_completed_phase = true,
                Ok(_) => {}
                Err(sc_runtime::EventBusError::Overflow { dropped: count }) => dropped += count,
                // `Empty` means the cursor is drained; nothing here ever closes this bus.
                Err(_) => break,
            }
        }
        assert!(
            dropped > 0,
            "the burst must actually overflow the ring, or the test proves nothing"
        );
        assert_eq!(
            terminal_committed,
            Some(total),
            "the terminal checkpoint must survive the burst with the run's total"
        );
        assert!(
            saw_completed_phase,
            "the terminal phase must survive the burst"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A host-chosen destination replaces the layout's own naming, and an unsafe one is refused before any
    /// chunk is fetched, so a caller error can never leave a half-written tree outside the intended directory.
    #[tokio::test]
    async fn a_host_destination_replaces_the_provider_layout() {
        let only = b"only chunk";
        let pieces = vec![payload(1, only)];
        let expected: Vec<u8> = only.to_vec();
        let root = root();
        let provider = SessionDownloadProvider::new(
            Arc::new(FixedResolver {
                target: target(&pieces),
            }),
            Arc::new(FixedFactory {
                payloads: pieces
                    .iter()
                    .map(|(chunk, data)| (chunk.id, data.clone()))
                    .collect(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );
        let identity = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");

        let bus = EventBus::new(32).expect("bus");
        provider
            .start(
                DownloadRequest::new(identity).with_destination("wallpapers/12345"),
                engine
                    .create_task()
                    .expect("task handle")
                    .cancellation_token(),
                bus,
            )
            .await
            .expect("download");
        let published = root.join("wallpapers/12345").join("one.txt");
        let written = std::fs::read(&published).expect("published file");
        assert_eq!(written, expected);
        assert!(
            !root.join("7-8-9").exists(),
            "the layout directory must not be used when the host names one"
        );

        let bus = EventBus::new(32).expect("bus");
        let failure = provider
            .start(
                DownloadRequest::new(identity).with_destination("../escape"),
                engine
                    .create_task()
                    .expect("task handle")
                    .cancellation_token(),
                bus,
            )
            .await
            .expect_err("an unsafe destination must fail the task");
        assert_eq!(failure.code, ErrorCode::InvalidInput);
        assert!(
            !root.join("../escape").exists(),
            "an unsafe destination must not be created"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Two items of one application are one app and one depot with two manifests.
    ///
    /// A device reported the second item of `app 431960 depot 431960` failing with `checkpoint identity
    /// mismatch` on every attempt, because both items used one journal path while every record in it is
    /// manifest-bound. One provider has to serve both, one after the other, on one storage root.
    #[tokio::test]
    async fn a_provider_serves_two_items_of_one_depot() {
        let first = b"first item";
        let second = b"second item";
        let first_pieces = vec![payload(1, first)];
        let second_pieces = vec![payload(2, second)];
        let root = root();
        let first_target = Arc::new(target_with_manifest(&first_pieces, 9));
        let second_target = Arc::new(target_with_manifest(&second_pieces, 10));
        let mut payloads = HashMap::new();
        for pieces in [&first_pieces, &second_pieces] {
            for (chunk, data) in pieces {
                payloads.insert(chunk.id, data.clone());
            }
        }
        let mut targets = HashMap::new();
        targets.insert(first_target.identity(), Arc::clone(&first_target));
        targets.insert(second_target.identity(), Arc::clone(&second_target));
        let provider = SessionDownloadProvider::new(
            Arc::new(PerContentResolver { targets }),
            Arc::new(FixedFactory { payloads }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );
        // What an earlier, unfinished download of another item leaves behind: the depot's own journal path
        // with records naming a different manifest. The device's second item met exactly this file, and a
        // finished run removes its own journal, so an interrupted one is what strands it.
        let (mut stale, _) = sc_storage::CheckpointJournal::open(
            root.join("7-8.journal"),
            AppId::new(7),
            DepotId::new(8),
            ManifestId::new(11),
        )
        .expect("stale journal");
        stale
            .append(sc_storage::CheckpointRecord {
                identity: sc_storage::CheckpointIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(11),
                    file_index: 0,
                    chunk_index: 0,
                    chunk_id: ChunkId::from_bytes([9; 20]),
                    offset: 0,
                    compressed_size: 4,
                    uncompressed_size: 4,
                    checksum: 0,
                },
                committed_bytes: 4,
            })
            .expect("append the stale record");
        drop(stale);

        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let bus = EventBus::new(32).expect("bus");

        for (content, destination, expected) in [
            (first_target.identity(), "item-one", first.as_slice()),
            (second_target.identity(), "item-two", second.as_slice()),
        ] {
            let cancellation = engine
                .create_task()
                .expect("task handle")
                .cancellation_token();
            let result = provider
                .start(
                    DownloadRequest::new(content).with_destination(destination),
                    cancellation,
                    bus.clone(),
                )
                .await
                .expect("both items of one depot must download");
            assert_eq!(
                result.committed_bytes,
                u64::try_from(expected.len()).unwrap()
            );
            assert_eq!(
                std::fs::read(root.join(destination).join("one.txt")).unwrap(),
                expected
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_lost_session_during_cdn_continuation_keeps_the_generation_failure_family() {
        let error = map_continuation_failure(ContentResolutionError {
            stage: crate::ContentResolutionStage::SessionGenerationLost,
            result: None,
            cdn: None,
            manifest: None,
        });
        assert!(matches!(error, DownloadError::SessionGenerationLost));
        assert_eq!(error.code(), ErrorCode::SessionGenerationLost);
    }

    /// A failed resolution carries the failing stage's own family, so a network failure does not tell the host
    /// to re-authenticate; the message still names the stage.
    #[tokio::test]
    async fn a_failed_resolution_keeps_the_stage_that_failed() {
        let root = root();
        let provider = SessionDownloadProvider::new(
            Arc::new(RefusingResolver {
                error: ContentResolutionError {
                    stage: crate::ContentResolutionStage::ManifestFetch,
                    result: None,
                    cdn: Some(crate::CdnFailure {
                        kind: "transport_dns",
                        http_status: None,
                    }),
                    manifest: None,
                },
            }),
            Arc::new(FixedFactory {
                payloads: HashMap::new(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let failure = provider
            .start(
                DownloadRequest::new(ContentId::new(
                    AppId::new(7),
                    DepotId::new(8),
                    ManifestId::new(9),
                )),
                engine
                    .create_task()
                    .expect("task handle")
                    .cancellation_token(),
                EventBus::new(32).expect("bus"),
            )
            .await
            .expect_err("a refused resolution must fail the task");

        assert_eq!(failure.code, ErrorCode::ManifestTransportUnavailable);
        assert!(failure.retry.is_automatic());
        assert!(
            failure.summary.contains("manifest_fetch"),
            "the failure must name the stage: {failure}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A pipeline failure keeps its own classification: a corrupted chunk and a source failure are distinct
    /// families, not one flattened internal error.
    #[tokio::test]
    async fn a_pipeline_failure_keeps_its_own_family() {
        let root = root();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let identity = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));

        for (failing, expected) in [
            (Failing::Corrupted, ErrorCode::ContentCorrupted),
            (Failing::Source, ErrorCode::CdnUnavailable),
        ] {
            let provider = SessionDownloadProvider::new(
                Arc::new(FixedResolver {
                    target: target(&[payload(1, b"one chunk")]),
                }),
                Arc::new(FailingFactory { error: failing }),
                Arc::new(DepotDirectoryLayout::new(&root)),
                b"not-a-bundle".to_vec(),
            );
            let failure = provider
                .start(
                    DownloadRequest::new(identity),
                    engine
                        .create_task()
                        .expect("task handle")
                        .cancellation_token(),
                    EventBus::new(32).expect("bus"),
                )
                .await
                .expect_err("a failing chunk source must fail the task");
            assert_eq!(
                failure.code, expected,
                "the pipeline classification must survive the provider: {failure}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn candidate_exhaustion_does_not_broadly_invalidate_and_reopen_the_task() {
        let root = root();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let identity = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));
        let pieces = vec![payload(1, b"one chunk")];
        let invalidations = Arc::new(AtomicUsize::new(0));
        let opens = Arc::new(AtomicUsize::new(0));
        let provider = SessionDownloadProvider::new(
            Arc::new(InvalidatingResolver {
                target: Arc::new(target(&pieces)),
                invalidations: Arc::clone(&invalidations),
            }),
            Arc::new(RecoveringFactory {
                opens: Arc::clone(&opens),
                failures: 1,
                error: Failing::CandidateSet,
                payloads: pieces
                    .iter()
                    .map(|(chunk, data)| (chunk.id, data.clone()))
                    .collect(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );

        let failure = provider
            .start(
                DownloadRequest::new(identity),
                engine
                    .create_task()
                    .expect("task handle")
                    .cancellation_token(),
                EventBus::new(64).expect("bus"),
            )
            .await
            .expect_err("a non-continuing fixture must expose exhaustion");

        assert_eq!(failure.code, ErrorCode::CdnUnavailable);
        assert_eq!(invalidations.load(Ordering::Relaxed), 0);
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn a_second_candidate_exhaustion_fails_without_a_third_open() {
        let root = root();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let identity = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));
        let pieces = vec![payload(1, b"one chunk")];
        let invalidations = Arc::new(AtomicUsize::new(0));
        let opens = Arc::new(AtomicUsize::new(0));
        let provider = SessionDownloadProvider::new(
            Arc::new(InvalidatingResolver {
                target: Arc::new(target(&pieces)),
                invalidations: Arc::clone(&invalidations),
            }),
            Arc::new(RecoveringFactory {
                opens: Arc::clone(&opens),
                failures: 2,
                error: Failing::CandidateSet,
                payloads: HashMap::new(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );

        let failure = provider
            .start(
                DownloadRequest::new(identity),
                engine
                    .create_task()
                    .expect("task handle")
                    .cancellation_token(),
                EventBus::new(64).expect("bus"),
            )
            .await
            .expect_err("the retry budget is exactly one refreshed target");

        assert_eq!(failure.code, ErrorCode::CdnUnavailable);
        assert_eq!(invalidations.load(Ordering::Relaxed), 0);
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn exhausted_authorization_refreshes_once_then_reports_refusal() {
        let root = root();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let identity = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));
        let invalidations = Arc::new(AtomicUsize::new(0));
        let provider = SessionDownloadProvider::new(
            Arc::new(InvalidatingResolver {
                target: Arc::new(target(&[payload(1, b"one chunk")])),
                invalidations: Arc::clone(&invalidations),
            }),
            Arc::new(FailingFactory {
                error: Failing::Authorization,
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            b"not-a-bundle".to_vec(),
        );

        let failure = provider
            .start(
                DownloadRequest::new(identity),
                engine
                    .create_task()
                    .expect("task handle")
                    .cancellation_token(),
                EventBus::new(32).expect("bus"),
            )
            .await
            .expect_err("a second authorization exhaustion must stop inside the SDK");

        assert_eq!(failure.code, ErrorCode::CdnRefused);
        assert!(!failure.retry.is_automatic());
        assert_eq!(invalidations.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn engine_builder_rejects_an_invalid_operational_policy_before_work() {
        let password: Arc<dyn AccountPasswordProvider> =
            Arc::new(crate::InMemoryAccountPasswordProvider::new(
                sc_session::SecretText::new("unused".to_owned()),
            ));
        let result = build_session_content_engine_with_policy(
            SessionContentEngineConfig {
                event_capacity: 8,
                session: None,
                account_password_provider: password,
                machine_id: None,
                data_plane: None,
            },
            crate::ContentOperationalPolicy {
                workshop_branch: "../unsafe".to_owned(),
                ..crate::ContentOperationalPolicy::default()
            },
        )
        .await;
        assert!(matches!(
            result,
            Err(ContentError::Sdk(SdkError {
                code: ErrorCode::InvalidInput,
                ..
            }))
        ));
    }

    #[tokio::test]
    async fn engine_builder_rejects_a_data_plane_without_a_session() {
        let password: Arc<dyn AccountPasswordProvider> =
            Arc::new(crate::InMemoryAccountPasswordProvider::new(
                sc_session::SecretText::new("unused".to_owned()),
            ));
        let built = build_session_content_engine(SessionContentEngineConfig {
            event_capacity: 8,
            session: None,
            account_password_provider: Arc::clone(&password),
            machine_id: None,
            data_plane: None,
        })
        .await
        .expect("a provider-free engine is valid");
        assert!(!built.has_resolution_plane);
        assert!(built.plane.is_none());

        let error = build_session_content_engine(SessionContentEngineConfig {
            event_capacity: 8,
            session: None,
            account_password_provider: password,
            machine_id: None,
            data_plane: Some(SessionDataPlaneConfig {
                storage_root: root().to_string_lossy().into_owned(),
                trust_roots_pem: Vec::new(),
                cdn_proxy: None,
            }),
        })
        .await
        .err()
        .expect("a data plane needs a session");
        let ContentError::Sdk(error) = error else {
            panic!("the refusal must be typed");
        };
        assert_eq!(error.code, ErrorCode::AuthenticationRequired);
    }

    #[tokio::test]
    async fn composed_plane_shares_one_resolution_cache_across_content_consumers() {
        let payloads = vec![payload(1, b"one")];
        let target = Arc::new(target(&payloads));
        let identity = target.identity();
        let calls = Arc::new(AtomicUsize::new(0));
        let resolver: Arc<dyn ContentResolver> = Arc::new(CountingResolver {
            target,
            calls: Arc::clone(&calls),
        });
        let root = root();
        let composed = compose_session_content_plane(resolver, root.clone(), vec![1, 2, 3], None);

        let (_options, plane) = composed.install_into(ContentEngineOptions::default());
        plane
            .list_manifest_files(identity)
            .await
            .expect("first resolution");
        plane
            .list_manifest_files(identity)
            .await
            .expect("cached resolution");

        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_layout_keeps_every_depot_in_its_own_directory() {
        let layout = DepotDirectoryLayout::new("/tmp/wallhub");
        let content = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));
        assert_eq!(layout.storage_root(content), PathBuf::from("/tmp/wallhub"));
        assert_eq!(layout.destination(content), "7-8-9");
        // Both durable artifacts carry the manifest: every Workshop item of an application can share one depot,
        // so omitting it makes distinct items overwrite and leave files in one mixed output tree.
        assert_eq!(
            layout.checkpoint_path(content),
            PathBuf::from("/tmp/wallhub/7-8-9.journal")
        );
    }

    #[test]
    fn a_content_request_carries_its_own_manifest_to_the_session() {
        // A Workshop download resolves the item's own content identity before it starts the task, and that
        // identity is the manifest the request fetches. The resolver must hand it to the session rather than
        // asking product info for a branch manifest of the depot, which a Workshop depot does not carry.
        let resolved = ContentId::new(AppId::new(4_242), DepotId::new(4_243), ManifestId::new(18));
        assert_eq!(
            resolution_request_identity(resolved),
            (4_242, 4_243, Some(18))
        );

        // A caller that states no manifest leaves it to the session's own product-info read.
        let unnamed = ContentId::new(AppId::new(4_242), DepotId::new(4_243), ManifestId::new(0));
        assert_eq!(resolution_request_identity(unnamed), (4_242, 4_243, None));
    }
}
