//! High-level, platform-neutral Rust API for the Steam Content SDK.
//!
//! Protocol-independent session, Workshop, download, and stream implementations are composed
//! through explicitly injected providers. Missing providers return [`ContentError::Unsupported`]
//! rather than pretending to authenticate or returning fabricated content.

mod account_session;
mod anonymous_session;
mod api_version;
mod candidate_authorization;
mod cdn_chunk_source;
mod chunk_download;
mod chunk_reader;
mod composition;
mod content_target;
mod device_identity;
mod events;
mod host_ports;
mod manifest_files;
mod operational_policy;
mod player;
mod product_info;
mod published_file_model;
mod resolution_cache;
mod session_bootstrap;
mod session_download;
mod session_stream;
mod single_flight;
mod wire;
mod workshop_session;

pub use sc_runtime::{
    CancellationToken, Capability, CapabilityDescriptor, CapabilityReport, CapabilityState,
    EngineOptions, EngineState, EventBus, EventBusError, EventReceiver, Maturity, RuntimeEvent,
    StreamHandle, StreamId, TaskHandle,
};
use sc_runtime::{CapabilityReport as RuntimeCapabilityReport, Engine};
pub use sc_session::{
    AuthenticationChallenge, AuthenticationFailureCause, AuthenticationFailureStage,
    ConnectionState, HeartbeatDecision, PendingFailure, ReconnectFailureCause, SecretText,
    ServiceCapability, SessionError, SessionEvent, SteamGuardChoice,
};
pub use sc_types::{
    AppId, DepotId, ErrorCode, ManifestId, SdkError, TaskEvent, TaskId, TaskProgress, TaskState,
    WorkshopId,
};
#[cfg(feature = "community-web-session-probe")]
mod community_web_session_probe;
mod user_vote;
#[cfg(feature = "vote-http-probe")]
mod user_vote_http;
#[cfg(all(feature = "vote-http-probe", feature = "community-web-session-probe"))]
compile_error!(
    "vote-http-probe and community-web-session-probe are mutually exclusive diagnostics"
);
pub use user_vote::WorkshopUserVote;

pub use sc_workshop::{
    AccountId, AuthorQuery, Authorization, AuthorizationRequirement,
    CapabilityDescriptor as WorkshopCapabilityDescriptor,
    CapabilityReport as WorkshopCapabilityReport, CommentId, CommentPost, CommentQuery,
    CommentSort, DataSource, Degradation, DegradationReason, Field, InteractionRequest,
    InteractionResult, PageRequest, PersonalList, PersonalQuery, RateLimitGate, RetryAdvice,
    RetryDecision as WorkshopRetryDecision, SourceCapabilities, SourceReport, Sourced,
    StopReason as WorkshopStopReason, VisibilityFilter, WorkshopCapability, WorkshopComment,
    WorkshopContentType, WorkshopDetail, WorkshopDetailsItem, WorkshopError, WorkshopErrorCode,
    WorkshopFilter, WorkshopInteraction, WorkshopPage, WorkshopProvider, WorkshopQuery,
    WorkshopResult, WorkshopRetryPolicy, WorkshopSort, WorkshopSummary, WorkshopTag,
    MAX_COMMENT_BYTES, MAX_DETAILS_ITEMS,
};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::task::JoinHandle;

pub use account_session::{
    AccountAppContentProbe, AccountContentProbeCause, AccountContentProbeError,
    AccountContentProbeStage, AccountPasswordProvider, AccountSessionConfig,
    AccountSessionProvider, AccountSessionProviderError, DepotKeyProbe,
    InMemoryAccountPasswordProvider, ManifestAccessProbe, ManifestProbeOverrides, ManifestReceipt,
    PackageDepotProbe, PicsEmptyRequestProbe, PlayerSource, ProductInfoDiagnosis,
    ProductInfoDiagnosisKind, ProductInfoDiagnosisStep, PublishedFileDetailsProbe,
    PublishedFileSearchProbe, PublishedFileSource, ServiceWaitRecord, SessionLivenessReport,
    SessionLivenessRound, WorkshopResolutionProbe,
};

pub use anonymous_session::{AnonymousSessionProvider, AnonymousSessionProviderError};
pub use api_version::{ApplicationApiVersion, ApplicationContract};
pub use cdn_chunk_source::{DecodingCdnSource, EncodedCdnSource};
pub use chunk_download::{
    download_chunks, download_expected_chunks, download_expected_chunks_with_events,
    ChunkDownloadLimits, ChunkDownloadReport, ExpectedChunk,
};
pub use chunk_reader::{SourceChunkReader, MAX_STREAM_RETRY_LIMIT};
pub use composition::{download_depot, open_range_stream, read_range_into, DepotDownloadRequest};
pub use device_identity::{DeviceIdentityError, SeedDeviceIdentity};
pub use events::ContentEvent;
pub use host_ports::{
    HostPortError, HostProxyPolicy, HostTrustRoots, MAX_TRUST_ROOTS, MAX_TRUST_ROOT_BYTES,
};
pub use product_info::{
    app_is_free_to_download, collect_depot_ids, depot_manifest_source, distinct_names, fingerprint,
    partial_text_names, workshop_depot, workshop_depot_facts, DepotManifestSource, KeyValuesWalker,
    NodeValue, ProductInfoError, ProductInfoFingerprint, ProductInfoStructure, WorkshopDepotFacts,
};
pub use published_file_model::{detail_from_published_file, summary_from_published_file};
pub use resolution_cache::{CachedResolver, MAX_CACHED_RESOLUTIONS, RESOLUTION_CACHE_WINDOW};
/// The download engine's own vocabulary, re-exported so an application composes through this crate alone.
pub use sc_download::{
    ChunkFetch, ChunkSource, DownloadConfig, DownloadError, DownloadOutcome, SharedChunkSource,
    TaskControl, MAX_CHUNK_CONCURRENCY,
};
pub use sc_protocol::CmClientCounters;
/// The CM route vocabulary a host supplies when it owns the path to Steam.
pub use sc_protocol::{ProxyEndpoint, ProxyEndpointError, ProxyTunnelError};
/// The streaming plane's own vocabulary, re-exported for the same reason.
pub use sc_stream::{
    ChunkReader, PlaybackBufferSnapshot, PlaybackDemand, RangeStream, RangeStreamConfig,
    RangeStreamError,
};
pub use session_bootstrap::{
    PreparedSession, SessionBootstrap, SessionBootstrapFailure, SessionTransport,
    DEFAULT_PROTOCOL_VERSION,
};

pub use content_target::{
    CdnFailure, ContentResolutionError, ContentResolutionStage, ContentTarget,
};

pub use manifest_files::{list_manifest_files, ManifestFileSummary};
pub use operational_policy::{
    ContentOperationalPolicy, ContentOperationalPolicyError, MAX_POLICY_CDN_AUTHORIZATIONS,
    MAX_POLICY_DURATION, MAX_POLICY_EAGER_CDN_HOSTS, MAX_POLICY_MANIFEST_CACHE_BYTES,
    MAX_POLICY_MANIFEST_SCAN_ENTRIES, MAX_POLICY_RESOLUTION_CACHE_ENTRIES,
    MAX_POLICY_STARTUP_CACHE_ENTRIES, MAX_WORKSHOP_BRANCH_BYTES,
};

/// The player family's core seam (ADR 0032).
pub use player::{
    PlayerPlaytime, PlayerProfile, PlayerProvider, SessionPlayerProvider, SessionPlayerSource,
    MAX_PLAYER_ACCOUNT_IDS,
};

pub use session_stream::{
    open_content_range_stream, ContentRangeStream, ContentStreamCancellation, SharedOpenedSource,
};

pub use sc_cdn::Secret as CdnSecret;
pub use session_download::{
    build_session_content_engine, build_session_content_engine_with_policy, preparation_stage,
    BuiltSessionContentEngine, CdnContentSourceFactory, ComposedSessionContentPlane,
    ContentChunkSourceFactory, ContentResolver, DepotDirectoryLayout, DownloadLayout,
    SessionContentEngineConfig, SessionContentPlane, SessionDataPlaneConfig,
    SessionDownloadProvider, SessionEngineMode,
};
pub use wire::{
    command_encoding, decode_command, decode_content_event, encode_command, encode_content_event,
    is_event_record, is_safe_record_name, CommandEncoding, WireError, COMMAND_ENCODINGS,
    CONTENT_EVENT_RECORDS, DOWNLOAD_OUTCOMES, WIRE_VERSION,
};
pub use workshop_session::{SessionPublishedFileSource, SessionWorkshopProvider};

/// A boxed asynchronous operation used by injected providers.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Major version of the platform-neutral WallHub application-service contract.
///
/// [`ApplicationApiVersion::CURRENT`] is the structured form, and
/// [`ApplicationContract::for_version`] refuses an incompatible peer.
pub const APPLICATION_API_VERSION: u32 = 1;

/// Operating-system capabilities supplied around, never implemented inside, the Steam core.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PlatformPort {
    SecureStore,
    DeviceIdentity,
    TrustRoots,
    ProxyPolicy,
    NetworkMonitor,
    StorageRoot,
    BackgroundLifecycle,
    Notifications,
    ExportDestination,
    PlaybackOutput,
    ProductConversion,
}

impl PlatformPort {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SecureStore => "secure_store",
            Self::DeviceIdentity => "device_identity",
            Self::TrustRoots => "trust_roots",
            Self::ProxyPolicy => "proxy_policy",
            Self::NetworkMonitor => "network_monitor",
            Self::StorageRoot => "storage_root",
            Self::BackgroundLifecycle => "background_lifecycle",
            Self::Notifications => "notifications",
            Self::ExportDestination => "export_destination",
            Self::PlaybackOutput => "playback_output",
            Self::ProductConversion => "product_conversion",
        }
    }

    /// Ports required by the shared Rust service rather than optional product integrations.
    pub const fn required_by_core(self) -> bool {
        matches!(
            self,
            Self::SecureStore
                | Self::DeviceIdentity
                | Self::TrustRoots
                | Self::NetworkMonitor
                | Self::StorageRoot
        )
    }
}

/// Configuration snapshot used to reject incomplete or unbacked platform wiring before network work
/// starts.
///
/// Declaring a port is a promise. A port that needs material must carry it: a `TrustRoots` port
/// without a validated root bundle, or a `ProxyRequired` policy that this build cannot honor, is
/// rejected rather than accepted as a label.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlatformPortReport {
    configured: Vec<PlatformPort>,
    trust_roots: Option<HostTrustRoots>,
    proxy_policy: Option<HostProxyPolicy>,
}

impl PlatformPortReport {
    pub fn new(mut configured: Vec<PlatformPort>) -> Self {
        configured.sort_by_key(|port| port.as_str());
        configured.dedup();
        Self {
            configured,
            trust_roots: None,
            proxy_policy: None,
        }
    }

    /// Attaches a validated trust-root bundle and marks the `TrustRoots` port configured.
    pub fn with_trust_roots(mut self, roots: HostTrustRoots) -> Self {
        if !self.configured.contains(&PlatformPort::TrustRoots) {
            self.configured.push(PlatformPort::TrustRoots);
            self.configured.sort_by_key(|port| port.as_str());
        }
        self.trust_roots = Some(roots);
        self
    }

    /// Records the host's proxy policy.
    pub fn with_proxy_policy(mut self, policy: HostProxyPolicy) -> Self {
        self.proxy_policy = Some(policy);
        self
    }

    /// Returns the validated trust roots, when the host supplied them.
    pub fn trust_roots(&self) -> Option<&HostTrustRoots> {
        self.trust_roots.as_ref()
    }

    /// Returns the host proxy policy, when the host declared one.
    pub const fn proxy_policy(&self) -> Option<HostProxyPolicy> {
        self.proxy_policy
    }

    /// Returns why this wiring cannot be honored, if it cannot.
    pub fn unsupported_reason(&self) -> Option<&'static str> {
        if self.is_configured(PlatformPort::TrustRoots) && self.trust_roots.is_none() {
            return Some("the trust_roots port is declared without a validated trust root bundle");
        }
        if let Some(policy) = self.proxy_policy {
            if policy.requires_proxy() {
                return Some(
                    "this build has no proxy adapter, so a required proxy cannot be honored",
                );
            }
        }
        None
    }

    pub fn is_configured(&self, port: PlatformPort) -> bool {
        self.configured.contains(&port)
    }

    pub fn configured(&self) -> &[PlatformPort] {
        &self.configured
    }

    pub fn missing_required(&self) -> Vec<PlatformPort> {
        const REQUIRED: [PlatformPort; 5] = [
            PlatformPort::SecureStore,
            PlatformPort::DeviceIdentity,
            PlatformPort::TrustRoots,
            PlatformPort::NetworkMonitor,
            PlatformPort::StorageRoot,
        ];
        REQUIRED
            .into_iter()
            .filter(|port| !self.is_configured(*port))
            .collect()
    }
}

/// Task-level liveness policy for a provider run.
///
/// `first_progress` is intentionally outside the HTTP stack: it covers admitted work that never reaches a
/// request, body byte, content event, or durable chunk. `abort_grace` bounds cooperative pause/cancel settlement
/// after acceptance. Concrete HTTP first-byte and no-progress deadlines continue to govern individual requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DownloadTerminalPolicy {
    first_progress: std::time::Duration,
    abort_grace: std::time::Duration,
}

impl DownloadTerminalPolicy {
    pub fn new(
        first_progress: std::time::Duration,
        abort_grace: std::time::Duration,
    ) -> Result<Self, SdkError> {
        if first_progress.is_zero() || abort_grace.is_zero() {
            return Err(SdkError::new(
                ErrorCode::InvalidInput,
                "download terminal deadlines must be non-zero",
            ));
        }
        Ok(Self {
            first_progress,
            abort_grace,
        })
    }

    pub const fn first_progress(self) -> std::time::Duration {
        self.first_progress
    }

    pub const fn abort_grace(self) -> std::time::Duration {
        self.abort_grace
    }
}

impl Default for DownloadTerminalPolicy {
    fn default() -> Self {
        Self {
            // Resolution and queueing are broader than one HTTP request, while still bounded for a host task.
            first_progress: std::time::Duration::from_secs(90),
            abort_grace: std::time::Duration::from_secs(10),
        }
    }
}

/// Low-level engine wiring for Rust tests and custom embedding adapters.
///
/// Product composition must use [`build_session_content_engine`], which installs one Session/Workshop/Player/
/// Download graph and one shared range plane. These provider slots remain public for existing Rust harnesses; they
/// are not a second production composition root and are never assembled by the C ABI.
#[derive(Clone, Default)]
pub struct ContentEngineOptions {
    /// Runtime options, including the bounded engine event queue capacity.
    pub runtime: EngineOptions,
    /// Optional data-plane download implementation supplied by the host application.
    pub download_provider: Option<Arc<dyn DownloadProvider>>,
    /// Outer task-liveness bound. This starts after admission and complements, rather than duplicates, each
    /// concrete HTTP request's first-byte/no-progress deadlines.
    pub download_terminal_policy: DownloadTerminalPolicy,
    /// Optional random-access stream implementation supplied by the host application.
    pub stream_provider: Option<Arc<dyn StreamProvider>>,
    /// Optional session implementation supplied by the host application.
    pub session_provider: Option<Arc<dyn SessionProvider>>,
    /// The operational content resolver, when the session built here can authorize content.
    ///
    /// The session bootstrap sets this so a data plane can be composed over the very provider the engine already
    /// holds, without a host keeping a second reference to it.
    pub content_resolver: Option<Arc<dyn crate::ContentResolver>>,
    /// The published-file reads of the session built here, in the taxonomy that names each local refusal.
    ///
    /// The session bootstrap holds the concrete account provider, which implements both the session seam and
    /// this typed read seam, so it hands the engine the typed view directly. Without it the Workshop facade
    /// adapts the session seam's own error vocabulary, which has no word for "the session was not
    /// authenticated yet", "the paging window is outside the bounds", or "the request named no identity" - so
    /// a host could only ever read one flattened refusal for all of them.
    pub published_file_source: Option<Arc<dyn PublishedFileSource>>,
    /// Optional host-owned source for an account password. Passwords are requested only when an
    /// account login starts and remain inside the provider's bounded authentication operation.
    pub account_password_provider: Option<Arc<dyn AccountPasswordProvider>>,
    /// Application-private root for durable, verified manifest response bytes.
    ///
    /// This is consumed while constructing the account provider; no authorization material is written there.
    pub manifest_cache_root: Option<std::path::PathBuf>,
    /// Parsed TLS and bounded idle transports shared by this session's operational content plane.
    /// Authorization and CDN clients remain operation-local.
    #[doc(hidden)]
    pub cdn_transport: Option<Arc<sc_cdn::HttpTransportContext>>,
    /// Optional Workshop implementation supplied by the host application.
    pub workshop_provider: Option<Arc<dyn WorkshopProvider>>,
    /// Whether the Workshop facade should be built over the injected session instead of over a separately
    /// supplied Workshop provider. Set by [`ContentEngineOptions::with_session_workshop_provider`].
    pub workshop_from_session: bool,
    /// Optional player implementation supplied by the host application (ADR 0032).
    pub player_provider: Option<Arc<dyn PlayerProvider>>,
    /// Whether the player facade should be built over the injected session instead of over a separately
    /// supplied player provider. Set by [`ContentEngineOptions::with_session_player_provider`].
    pub player_from_session: bool,
    /// Optional hook used to cancel or close provider-owned background activity.
    pub provider_close_hook: Option<Arc<dyn ProviderCloseHook>>,
    /// Platform ports configured by the host. This is descriptive until a live provider requires a
    /// particular port; it is exposed here so every binding reports the same wiring state.
    pub platform_ports: Option<PlatformPortReport>,
    /// The host's CDN proxy, when it declared one. It routes the manifest fetch inside operational
    /// resolution on the same path the chunk and stream fetches use, so one host input governs every CDN
    /// request instead of only the chunk source's own.
    pub cdn_proxy: Option<(String, u16, Option<sc_cdn::Secret>)>,
}

impl fmt::Debug for ContentEngineOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentEngineOptions")
            .field("runtime", &self.runtime)
            .field("download_provider", &self.download_provider.is_some())
            .field("download_terminal_policy", &self.download_terminal_policy)
            .field("stream_provider", &self.stream_provider.is_some())
            .field("session_provider", &self.session_provider.is_some())
            .field("content_resolver", &self.content_resolver.is_some())
            .field(
                "published_file_source",
                &self.published_file_source.is_some(),
            )
            .field(
                "account_password_provider",
                &self.account_password_provider.is_some(),
            )
            .field("manifest_cache_root", &self.manifest_cache_root.is_some())
            .field("cdn_transport", &self.cdn_transport.is_some())
            .field("workshop_provider", &self.workshop_provider.is_some())
            .field("player_provider", &self.player_provider.is_some())
            .field("provider_close_hook", &self.provider_close_hook.is_some())
            .field("platform_ports", &self.platform_ports)
            .field("cdn_proxy", &self.cdn_proxy.is_some())
            .finish()
    }
}

impl ContentEngineOptions {
    /// Installs an injected download provider.
    pub fn with_download_provider(mut self, provider: Arc<dyn DownloadProvider>) -> Self {
        self.download_provider = Some(provider);
        self
    }

    /// Installs an injected stream provider.
    pub fn with_stream_provider(mut self, provider: Arc<dyn StreamProvider>) -> Self {
        self.stream_provider = Some(provider);
        self
    }

    /// Installs an injected session provider.
    pub fn with_session_provider(mut self, provider: Arc<dyn SessionProvider>) -> Self {
        self.session_provider = Some(provider);
        self
    }

    /// Installs a host-owned account password source.
    pub fn with_account_password_provider(
        mut self,
        provider: Arc<dyn AccountPasswordProvider>,
    ) -> Self {
        self.account_password_provider = Some(provider);
        self
    }

    /// Installs an injected Workshop provider.
    pub fn with_workshop_provider(mut self, provider: Arc<dyn WorkshopProvider>) -> Self {
        self.workshop_provider = Some(provider);
        self.workshop_from_session = false;
        self
    }

    /// Builds the Workshop facade over the injected session, so a host that already supplies a session
    /// does not have to assemble a Workshop provider from it.
    ///
    /// This is the composition Phase 9's exit gate asks for: one session, one Workshop interface. The
    /// published-file reads the facade needs are part of the session contract; a session that implements
    /// none of them reports them as unsupported rather than inventing results. A separately supplied
    /// Workshop provider still wins, because a host that named one meant it.
    pub fn with_session_workshop_provider(mut self) -> Self {
        self.workshop_from_session = true;
        self
    }

    /// Installs an injected player provider (ADR 0032).
    pub fn with_player_provider(mut self, provider: Arc<dyn PlayerProvider>) -> Self {
        self.player_provider = Some(provider);
        self.player_from_session = false;
        self
    }

    /// Builds the player facade over the injected session, so a host that already supplies a session does
    /// not have to assemble a player provider from it.
    ///
    /// This is the player half of the same composition rule the session-backed Workshop facade follows: one
    /// session, one player interface. The profile and playtime reads are part of the session contract; a
    /// session that implements neither reports them as unsupported rather than inventing an answer. A
    /// separately supplied player provider still wins, because a host that named one meant it.
    pub fn with_session_player_provider(mut self) -> Self {
        self.player_from_session = true;
        self
    }

    /// Installs the engine-owned provider cancellation/close hook.
    pub fn with_provider_close_hook(mut self, hook: Arc<dyn ProviderCloseHook>) -> Self {
        self.provider_close_hook = Some(hook);
        self
    }

    pub fn with_platform_ports(mut self, ports: PlatformPortReport) -> Self {
        self.platform_ports = Some(ports);
        self
    }

    /// Records the host's CDN proxy, applied to the session-backed resolver's manifest fetch as well as to
    /// the chunk source composed over it.
    ///
    /// A host that declares none keeps the direct connection; the CDN client's own system-proxy default is
    /// never used for this route, because it refuses every candidate before connecting on the networks this
    /// SDK was measured against.
    pub fn with_cdn_proxy(mut self, host: impl Into<String>, port: u16) -> Self {
        self.cdn_proxy = Some((host.into(), port, None));
        self
    }

    /// Records the host's CDN proxy and its optional route credential.
    pub fn with_cdn_proxy_authorization(
        mut self,
        host: impl Into<String>,
        port: u16,
        authorization: Option<sc_cdn::Secret>,
    ) -> Self {
        self.cdn_proxy = Some((host.into(), port, authorization));
        self
    }

    /// Lets the Rust application service construct its own anonymous CM provider. The host supplies
    /// only the physical channel and candidate plan; it does not assemble protocol/session objects.
    pub fn with_anonymous_session<C: sc_protocol::AsyncCmChannel + 'static>(
        mut self,
        channel: C,
        client_config: sc_protocol::CmClientConfig,
        discovery: sc_protocol::CmDiscovery,
        connect_policy: sc_protocol::DiscoveryConnectPolicy,
        protocol_version: u32,
    ) -> Result<Self, ContentError> {
        let provider = AnonymousSessionProvider::new(
            channel,
            client_config,
            discovery,
            connect_policy,
            protocol_version,
            self.runtime.event_capacity,
        )
        .map_err(|error| {
            ContentError::Sdk(SdkError::new(ErrorCode::InvalidInput, error.to_string()))
        })?;
        self.session_provider = Some(Arc::new(provider));
        Ok(self)
    }

    /// Lets the Rust application service construct an account-authentication provider. The host
    /// supplies only the channel, candidate plan, and a password source; credentials never enter
    /// [`LoginRequest`] or the stable binding payload.
    pub fn with_account_session<C: sc_protocol::AsyncCmChannel + 'static>(
        self,
        channel: C,
        client_config: sc_protocol::CmClientConfig,
        discovery: sc_protocol::CmDiscovery,
        connect_policy: sc_protocol::DiscoveryConnectPolicy,
        session_config: AccountSessionConfig,
    ) -> Result<Self, ContentError> {
        self.with_account_session_with_policy(
            channel,
            client_config,
            discovery,
            connect_policy,
            session_config,
            ContentOperationalPolicy::default(),
            #[cfg(any(feature = "vote-http-probe", feature = "community-web-session-probe"))]
            None,
        )
    }

    /// Attaches the same account session with caller-selected operational bounds.
    pub(crate) fn with_account_session_with_policy<C: sc_protocol::AsyncCmChannel + 'static>(
        mut self,
        channel: C,
        client_config: sc_protocol::CmClientConfig,
        discovery: sc_protocol::CmDiscovery,
        connect_policy: sc_protocol::DiscoveryConnectPolicy,
        session_config: AccountSessionConfig,
        operational_policy: ContentOperationalPolicy,
        #[cfg(any(feature = "vote-http-probe", feature = "community-web-session-probe"))]
        vote_probe_tls: Option<sc_protocol::AsyncTlsTcpChannelConfig>,
    ) -> Result<Self, ContentError> {
        let password_provider = self.account_password_provider.clone().ok_or_else(|| {
            ContentError::Sdk(SdkError::new(
                ErrorCode::InvalidInput,
                "account password provider is required",
            ))
        })?;
        let provider = AccountSessionProvider::new(
            channel,
            client_config,
            discovery,
            connect_policy,
            AccountSessionConfig {
                event_capacity: self.runtime.event_capacity,
                ..session_config
            },
            password_provider,
        )
        .map_err(|error| {
            ContentError::Sdk(SdkError::new(ErrorCode::InvalidInput, error.to_string()))
        })?;
        // The resolver owns the operational manifest fetch, so the host's CDN proxy is recorded on the
        // provider itself rather than only on the chunk source composed from it later.
        operational_policy.validate().map_err(|error| {
            ContentError::Sdk(SdkError::new(ErrorCode::InvalidInput, error.to_string()))
        })?;
        let provider = provider.with_operational_policy(operational_policy.clone());
        #[cfg(any(feature = "vote-http-probe", feature = "community-web-session-probe"))]
        let provider = provider.with_vote_probe_tls(vote_probe_tls);
        let provider = match self.cdn_proxy.clone() {
            Some((host, port, authorization)) => {
                provider.with_cdn_proxy_authorization(host, port, authorization)
            }
            None => provider,
        };
        let provider = match self.cdn_transport.clone() {
            Some(transport) => provider.with_cdn_transport(transport),
            None => provider,
        };
        let provider = match self.manifest_cache_root.take() {
            Some(root) => provider.with_manifest_cache(
                sc_storage::ContentCache::new(root, operational_policy.manifest_cache_bytes)
                    .map_err(|error| {
                        ContentError::Sdk(SdkError::new(ErrorCode::InvalidInput, error.to_string()))
                    })?,
            ),
            None => provider,
        };
        let provider = Arc::new(provider);
        self.session_provider = Some(Arc::clone(&provider) as Arc<dyn SessionProvider>);
        // The same provider answers the typed published-file reads, whose refusals name their own
        // precondition. Handing both views across keeps that taxonomy readable at the host instead of
        // flattening every local refusal into the session seam's one unsupported-schema error.
        self.published_file_source = Some(Arc::clone(&provider) as Arc<dyn PublishedFileSource>);
        self.content_resolver = Some(provider as Arc<dyn crate::ContentResolver>);
        Ok(self)
    }
}

/// A narrow lifecycle hook for provider-owned work that is not represented by a task or stream.
///
/// The engine invokes this hook at most once, even when cloned engine owners race to close. The
/// implementation should synchronously request cancellation and must not wait for provider work to
/// finish.
pub trait ProviderCloseHook: Send + Sync {
    fn close(&self);
}

/// High-level SDK errors, including explicit unsupported operations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContentError {
    /// A runtime lifecycle or provider failure.
    Sdk(SdkError),
    /// A session provider returned a typed authentication or lifecycle failure.
    Session(SessionError),
    /// A Workshop provider returned a typed service failure.
    Workshop(WorkshopError),
    /// An operation intentionally unavailable in this release.
    Unsupported {
        operation: &'static str,
        capability: Capability,
        maturity: Maturity,
    },
    /// A bounded event receiver fell behind and lost events.
    EventQueueOverflow { dropped: u64 },
    /// A task or stream was cancelled by its owner.
    Cancelled,
    /// A task or stream was closed before the operation was used.
    Closed,
}

impl ContentError {
    fn unsupported(operation: &'static str, capability: Capability) -> Self {
        let maturity = match capability {
            Capability::SessionControlPlane | Capability::WorkshopControlPlane => {
                Maturity::Experimental
            }
            Capability::DownloadProviderComposition | Capability::StreamProviderComposition => {
                Maturity::Preview
            }
            _ => Maturity::Experimental,
        };
        Self::Unsupported {
            operation,
            capability,
            maturity,
        }
    }

    fn provider(operation: &'static str, error: SdkError) -> Self {
        Self::Sdk(error.with_context(operation))
    }
}

impl fmt::Display for ContentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sdk(error) => error.fmt(formatter),
            Self::Session(error) => error.fmt(formatter),
            Self::Workshop(error) => error.fmt(formatter),
            Self::Unsupported {
                operation,
                capability,
                maturity,
            } => write!(
                formatter,
                "operation {operation} is unavailable ({capability}, {maturity})"
            ),
            Self::EventQueueOverflow { dropped } => {
                write!(
                    formatter,
                    "event queue overflowed; dropped {dropped} events"
                )
            }
            Self::Cancelled => formatter.write_str("operation was cancelled"),
            Self::Closed => formatter.write_str("operation handle is closed"),
        }
    }
}

impl std::error::Error for ContentError {}

impl From<SdkError> for ContentError {
    fn from(error: SdkError) -> Self {
        Self::Sdk(error)
    }
}

impl From<SessionError> for ContentError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

impl From<WorkshopError> for ContentError {
    fn from(error: WorkshopError) -> Self {
        Self::Workshop(error)
    }
}

fn map_event_error(error: EventBusError) -> ContentError {
    match error {
        EventBusError::Overflow { dropped } => ContentError::EventQueueOverflow { dropped },
        EventBusError::Closed => ContentError::Closed,
        EventBusError::Empty => ContentError::Closed,
    }
}

/// A content identity accepted by an injected data-plane provider.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContentId {
    pub app_id: AppId,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
}

impl ContentId {
    /// Creates a fully specified depot content identity.
    pub const fn new(app_id: AppId, depot_id: DepotId, manifest_id: ManifestId) -> Self {
        Self {
            app_id,
            depot_id,
            manifest_id,
        }
    }
}

/// A caller-supplied Workshop identity that has already been read from published-file details.
///
/// Both values must be present together. The hint contains catalog identities only: it carries no key, token,
/// URL, credential, or other authorization material. A valid hint lets resolution skip a duplicate Workshop
/// details request; the authenticated session still has to derive the Workshop depot from product info.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct WorkshopContentIdentityHint {
    pub app_id: AppId,
    pub manifest_id: ManifestId,
}

impl WorkshopContentIdentityHint {
    /// Validates a complete hint. Zero identities and App ids outside Steam's `u32` App space are refused.
    pub fn new(app_id: AppId, manifest_id: ManifestId) -> Option<Self> {
        (app_id.get() != 0 && u32::try_from(app_id.get()).is_ok() && manifest_id.get() != 0)
            .then_some(Self {
                app_id,
                manifest_id,
            })
    }
}

/// The resolution stage a session failure becomes.
///
/// A session that is not connected and a session that has closed both need the same caller action, so they
/// share a stage; every other session failure is the product-info read itself failing.
fn resolution_stage_for_session(error: &SessionError) -> ContentResolutionStage {
    match error {
        SessionError::NotConnected { .. } | SessionError::Closed => {
            ContentResolutionStage::NotAuthenticated
        }
        SessionError::ReconnectFailure {
            cause: ReconnectFailureCause::Authentication,
            ..
        } => ContentResolutionStage::NotAuthenticated,
        SessionError::ReconnectFailure { .. } => ContentResolutionStage::ProductInfo,
        _ => ContentResolutionStage::ProductInfo,
    }
}

/// Steam's `EResult` when a session failure carries one, and nothing otherwise.
fn resolution_result_for_session(error: &SessionError) -> Option<i32> {
    match error {
        SessionError::AuthenticationFailure { result, .. } => *result,
        SessionError::ReconnectFailure { .. } => None,
        _ => None,
    }
}

/// A data-plane download request.  Credentials, keys, URLs, and filesystem paths remain provider
/// concerns and never enter this high-level model.
#[derive(Clone, Debug)]
pub struct DownloadRequest {
    pub content: ContentId,
    /// Host-chosen relative destination directory for this task.
    ///
    /// The provider layout names a directory when the host does not, and that naming is the SDK's own
    /// convention. A host whose consumers already read a fixed directory supplies its own here instead, so the
    /// published files land where they are expected. The value is a safe relative directory under the provider's
    /// storage root; an unsafe one is rejected before any network work starts.
    pub destination: Option<String>,
    /// Host-held control for this task, when the host wants to pause or resume it.
    ///
    /// The provider pauses at a durable chunk boundary; a paused run ends with its journal in place, so a
    /// resume is a new run over the same request rather than a continuation of the old one.
    pub control: Option<crate::TaskControl>,
    /// How many chunks this run may keep in flight, or zero for the engine's own order.
    pub chunk_concurrency: u32,
}

impl DownloadRequest {
    /// Creates a request that uses the provider layout's own destination directory.
    pub fn new(content: ContentId) -> Self {
        Self {
            content,
            destination: None,
            control: None,
            chunk_concurrency: 0,
        }
    }

    /// Uses a host-chosen relative destination directory for this task.
    pub fn with_destination(mut self, destination: impl Into<String>) -> Self {
        self.destination = Some(destination.into());
        self
    }

    /// Attaches the control a host drives to pause and resume this task.
    pub fn with_control(mut self, control: crate::TaskControl) -> Self {
        self.control = Some(control);
        self
    }

    /// Sets how many chunks this run may keep in flight, or zero for the engine's own order.
    pub fn with_chunk_concurrency(mut self, chunk_concurrency: u32) -> Self {
        self.chunk_concurrency = chunk_concurrency;
        self
    }
}

/// A summary returned after an injected provider finishes a download.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DownloadResult {
    /// Bytes that the provider reports as durably committed.
    pub committed_bytes: u64,
    /// How the run ended.
    ///
    /// The full outcome, not a paused flag: a run the host cancelled is neither completed nor paused, and a host
    /// that reads only `paused` cannot tell the two apart - which is how a cancelled download could be reported as
    /// a successful one.
    pub outcome: DownloadOutcome,
}

/// A default result reports a completed, zero-byte run, which is what a provider that had nothing to do answers.
impl Default for DownloadResult {
    fn default() -> Self {
        Self {
            committed_bytes: 0,
            outcome: DownloadOutcome::Completed,
        }
    }
}

impl DownloadResult {
    /// Returns whether the run stopped at a durable boundary because the host asked it to pause.
    pub const fn paused(&self) -> bool {
        matches!(self.outcome, DownloadOutcome::Paused)
    }
}

/// An injected download data-plane implementation.
pub trait DownloadProvider: Send + Sync {
    /// Starts a provider-owned download and emits typed task events through `events`.
    fn start<'a>(
        &'a self,
        request: DownloadRequest,
        cancellation: CancellationToken,
        events: EventBus<TaskEvent>,
    ) -> BoxFuture<'a, Result<DownloadResult, SdkError>>;
}

/// One coherent view of a download task.
///
/// `revision` is monotonic for this task and changes only when a snapshot-visible value changes. Progress events
/// may be coalesced, so consumers that render current state should prefer this snapshot over reconstructing it
/// from every event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DownloadTaskSnapshot {
    pub revision: u64,
    pub state: TaskState,
    pub progress: TaskProgress,
    pub network_bytes_per_second: u64,
    pub first_content_received: bool,
}

impl Default for DownloadTaskSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            state: TaskState::Queued,
            progress: TaskProgress::default(),
            network_bytes_per_second: 0,
            first_content_received: false,
        }
    }
}

impl DownloadTaskSnapshot {
    fn apply(&mut self, event: TaskEvent) {
        let before = *self;
        match event {
            TaskEvent::PhaseChanged { state } => self.state = state,
            TaskEvent::AuthenticationRequired => self.state = TaskState::Authenticating,
            TaskEvent::ChunkProgress { progress, .. } => {
                let live_network_bytes = self.progress.network_bytes;
                self.progress = bounded_task_progress(progress);
                self.progress.network_bytes = self.progress.network_bytes.max(live_network_bytes);
                self.first_content_received |= self.progress.network_bytes > 0;
            }
            TaskEvent::NetworkProgress { network_bytes } => {
                self.progress.network_bytes = self.progress.network_bytes.max(network_bytes);
                self.first_content_received |= network_bytes > 0;
            }
            TaskEvent::ThroughputUpdated {
                network_bytes_per_second,
            } => self.network_bytes_per_second = network_bytes_per_second,
            TaskEvent::CheckpointCommitted { committed_bytes } => {
                let total = self.progress.total_decoded_bytes;
                self.progress.committed_bytes = total
                    .filter(|total| *total != 0)
                    .map_or(committed_bytes, |total| committed_bytes.min(total));
            }
            TaskEvent::Completed => self.state = TaskState::Completed,
            TaskEvent::Failed { .. } => self.state = TaskState::Failed,
            TaskEvent::Cancelled => self.state = TaskState::Cancelled,
            TaskEvent::Paused => self.state = TaskState::Paused,
            TaskEvent::Resumed => self.state = TaskState::Downloading,
            TaskEvent::TaskCreated { .. }
            | TaskEvent::ManifestResolved { .. }
            | TaskEvent::RetryScheduled { .. }
            | TaskEvent::CheckpointRecovered { .. }
            | TaskEvent::PreparationTiming { .. } => {}
        }
        if *self != before {
            self.revision = before.revision.saturating_add(1);
        }
    }
}

fn bounded_task_progress(mut progress: TaskProgress) -> TaskProgress {
    if let Some(total) = progress.total_decoded_bytes.filter(|total| *total != 0) {
        progress.decoded_bytes = progress.decoded_bytes.min(total);
        progress.written_bytes = progress.written_bytes.min(total);
        progress.committed_bytes = progress.committed_bytes.min(total);
    }
    progress
}

/// A task returned by [`DownloadManager::start`].
pub struct DownloadTask {
    handle: TaskHandle,
    events: EventReceiver<TaskEvent>,
    snapshot_events: EventReceiver<TaskEvent>,
    snapshot: DownloadTaskSnapshot,
    completion: Option<JoinHandle<Result<DownloadResult, ContentError>>>,
}

impl DownloadTask {
    /// Returns the task identity.
    pub const fn id(&self) -> TaskId {
        self.handle.id()
    }

    /// Receives the next task event.  `Ok(None)` means the provider completed and closed its bus.
    pub async fn next_event(&mut self) -> Result<Option<TaskEvent>, ContentError> {
        match self.events.recv().await {
            Ok(event) => Ok(Some(event)),
            Err(EventBusError::Closed) => Ok(None),
            Err(error) => Err(map_event_error(error)),
        }
    }

    /// Reads one coherent current snapshot.
    ///
    /// This drains the task's private snapshot subscription without consuming events from [`Self::next_event`].
    /// Advisory event overflow is tolerated: the newest retained progress still becomes visible, while lifecycle
    /// events are sized to fit the manager's bounded publication contract.
    pub fn snapshot(&mut self) -> Result<DownloadTaskSnapshot, ContentError> {
        loop {
            match self.snapshot_events.try_recv() {
                Ok(event) => self.snapshot.apply(event),
                Err(EventBusError::Overflow { .. }) => continue,
                Err(EventBusError::Empty | EventBusError::Closed) => break,
            }
        }
        Ok(self.snapshot)
    }

    /// Returns the runtime handle that owns this task's cancellation and lifetime.
    pub fn task_handle(&self) -> TaskHandle {
        self.handle.clone()
    }

    /// Returns the task's typed event receiver.
    ///
    /// The receiver is the same bus the manager publishes on, so a host renders phases, progress, and the
    /// terminal event from one place instead of polling provider internals.
    pub const fn events(&mut self) -> &mut EventReceiver<TaskEvent> {
        &mut self.events
    }

    /// Returns a cloneable wake handle for a synchronous task-event poller.
    pub fn event_wait_handle(&self) -> sc_runtime::EventWaitHandle {
        self.events.wait_handle()
    }

    /// Waits for provider completion.  Events may still be available before this resolves.
    pub async fn wait(mut self) -> Result<DownloadResult, ContentError> {
        let completion = self.completion.take().ok_or_else(|| {
            ContentError::Sdk(SdkError::new(
                ErrorCode::InternalError,
                "download task completion handle is missing",
            ))
        })?;
        completion.await.map_err(|_| {
            ContentError::Sdk(SdkError::new(
                ErrorCode::InternalError,
                "download task panicked",
            ))
        })?
    }

    /// Requests cooperative cancellation.  The return value is true only for the first request.
    pub fn cancel(&self) -> bool {
        self.handle.cancel()
    }

    /// Closes the task handle and propagates cancellation.  Repeated calls are harmless.
    pub fn close(&self) -> bool {
        self.handle.close()
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.handle.is_cancelled()
    }

    /// Returns whether this task handle has been closed.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

impl fmt::Debug for DownloadTask {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DownloadTask")
            .field("id", &self.id())
            .field("cancelled", &self.is_cancelled())
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl Drop for DownloadTask {
    fn drop(&mut self) {
        self.handle.close();
        if let Some(completion) = &self.completion {
            completion.abort();
        }
    }
}

/// Composes an injected download provider with runtime task lifetime and events.
#[derive(Clone)]
pub struct DownloadManager {
    engine: Engine,
    provider: Option<Arc<dyn DownloadProvider>>,
    event_capacity: usize,
    terminal_policy: DownloadTerminalPolicy,
}

impl DownloadManager {
    /// Returns whether a data-plane provider is installed, so a binding can report the capability honestly.
    pub fn is_configured(&self) -> bool {
        self.provider.is_some()
    }

    /// Starts a provider-backed download task.
    pub async fn start(&self, request: DownloadRequest) -> Result<DownloadTask, ContentError> {
        let provider = self.provider.clone().ok_or_else(|| {
            ContentError::unsupported("download", Capability::DownloadProviderComposition)
        })?;
        let handle = self.engine.create_task().map_err(ContentError::Sdk)?;
        let events = EventBus::new(self.event_capacity).map_err(ContentError::Sdk)?;
        let receiver = events.subscribe();
        let snapshot_events = events.subscribe();
        let task_id = handle.id();
        let cancellation = handle.cancellation_token();
        let _ = events.publish(TaskEvent::TaskCreated { task_id });
        let completion_events = events.clone();
        let completion_handle = handle.clone();
        let terminal_policy = self.terminal_policy;
        let mut liveness_events = events.subscribe();
        let task_control = request.control.clone();
        let completion = tokio::spawn(async move {
            let run = provider.start(request, cancellation.clone(), events.clone());
            tokio::pin!(run);
            let first_progress = tokio::time::sleep(terminal_policy.first_progress());
            tokio::pin!(first_progress);
            let mut pause_deadline = None;
            let result = loop {
                tokio::select! {
                    result = &mut run => break result,
                    _ = &mut first_progress => {
                        // A terminal watchdog is also an active abort: signal both async provider work and the
                        // synchronous data plane before dropping its future and publishing failure.
                        completion_handle.cancel();
                        if let Some(control) = &task_control {
                            control.cancel();
                        }
                        break Err(SdkError::new(
                            ErrorCode::NoProgress,
                            "download reached no observable progress before its task deadline",
                        ));
                    }
                    event = liveness_events.recv() => match event {
                        Ok(TaskEvent::NetworkProgress { network_bytes: 1.. })
                        | Ok(TaskEvent::ChunkProgress { .. })
                        | Ok(TaskEvent::CheckpointCommitted { committed_bytes: 1.. }) => {
                            // Individual requests now remain governed by their existing HTTP first-byte,
                            // no-progress, and total deadlines. The outer deadline has done its distinct job.
                            break loop {
                                tokio::select! {
                                    result = &mut run => break result,
                                    _ = cancellation.cancelled() => {
                                        break match tokio::time::timeout(terminal_policy.abort_grace(), &mut run).await {
                                            Ok(result) => result,
                                            Err(_) => Err(SdkError::new(
                                                ErrorCode::AbortTimeout,
                                                "download provider did not settle after cancellation",
                                            )),
                                        };
                                    }
                                    _ = tokio::time::sleep(std::time::Duration::from_millis(25)) => {
                                        if task_control.as_ref().is_some_and(TaskControl::is_paused) {
                                            let deadline = pause_deadline.get_or_insert_with(|| {
                                                tokio::time::Instant::now() + terminal_policy.abort_grace()
                                            });
                                            if tokio::time::Instant::now() >= *deadline {
                                                break Err(SdkError::new(
                                                    ErrorCode::AbortTimeout,
                                                    "download provider did not settle after pause",
                                                ));
                                            }
                                        } else {
                                            // Pause is cooperative and reversible until the provider settles.
                                            // Resuming must return this run to ordinary monitoring rather than
                                            // leave the abort-grace deadline armed in an awaited timeout.
                                            pause_deadline = None;
                                        }
                                    }
                                }
                            };
                        }
                        Ok(_) | Err(EventBusError::Overflow { .. }) => {}
                        Err(EventBusError::Empty | EventBusError::Closed) => {}
                    },
                    _ = cancellation.cancelled() => {
                        break match tokio::time::timeout(terminal_policy.abort_grace(), &mut run).await {
                            Ok(result) => result,
                            Err(_) => Err(SdkError::new(
                                ErrorCode::AbortTimeout,
                                "download provider did not settle after cancellation",
                            )),
                        };
                    }
                    _ = tokio::time::sleep(std::time::Duration::from_millis(25)) => {
                        if task_control.as_ref().is_some_and(TaskControl::is_paused) {
                            let deadline = pause_deadline.get_or_insert_with(|| {
                                tokio::time::Instant::now() + terminal_policy.abort_grace()
                            });
                            if tokio::time::Instant::now() >= *deadline {
                                break Err(SdkError::new(
                                    ErrorCode::AbortTimeout,
                                    "download provider did not settle after pause",
                                ));
                            }
                        } else {
                            pause_deadline = None;
                        }
                    }
                }
            };
            let forced_failure = matches!(
                &result,
                Err(error)
                    if matches!(error.code, ErrorCode::NoProgress | ErrorCode::AbortTimeout)
            );
            if forced_failure {
                // Timeout drops the provider future only after both cancellation seams are latched. Concrete
                // session downloads propagate these to active HTTP transport and synchronous chunk control.
                completion_handle.cancel();
                if let Some(control) = &task_control {
                    control.cancel();
                }
            }
            if completion_handle.is_cancelled() && !forced_failure {
                let _ = completion_events.publish(TaskEvent::Cancelled);
                completion_events.close();
                completion_handle.finish();
                return Err(ContentError::Cancelled);
            }
            match result {
                Ok(result) if result.paused() => {
                    // A paused run is not a completed one. The provider already published the paused phase and
                    // event, and the durable journal is what a resume continues from, so the manager only closes
                    // the bus and releases the handle.
                    completion_events.close();
                    completion_handle.finish();
                    Ok(result)
                }
                Ok(result) => {
                    // The one terminal event for this run. A cancelled run is published as cancelled: the manager
                    // reads the run's own outcome, so a host can never be told a cancelled download completed.
                    let terminal = match result.outcome {
                        DownloadOutcome::Completed => TaskEvent::Completed,
                        DownloadOutcome::Cancelled => TaskEvent::Cancelled,
                        DownloadOutcome::Paused => TaskEvent::Paused,
                    };
                    let _ = completion_events.publish(terminal);
                    completion_events.close();
                    completion_handle.finish();
                    Ok(result)
                }
                Err(error) => {
                    if error.code == ErrorCode::Cancelled {
                        completion_handle.cancel();
                        let _ = completion_events.publish(TaskEvent::Cancelled);
                        completion_events.close();
                        completion_handle.finish();
                        return Err(ContentError::Cancelled);
                    }
                    let _ = completion_events.publish(TaskEvent::Failed {
                        error: error.clone(),
                    });
                    completion_events.close();
                    let result = Err(ContentError::provider("download provider", error));
                    completion_handle.finish();
                    result
                }
            }
        });
        Ok(DownloadTask {
            handle,
            events: receiver,
            snapshot_events,
            snapshot: DownloadTaskSnapshot::default(),
            completion: Some(completion),
        })
    }
}

/// A stream request with no platform-specific path or player type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StreamRequest {
    pub content: ContentId,
}

/// A caller-owned destination for a random-access read.
pub trait RangeReader: Send + Sync {
    /// Reads at most `destination.len()` bytes at a checked 64-bit offset.
    fn read_at<'a>(
        &'a self,
        offset: u64,
        destination: &'a mut [u8],
    ) -> BoxFuture<'a, Result<usize, SdkError>>;
}

/// A low-level injected stream implementation retained for Rust harnesses.
///
/// Canonical session engines expose depot range reads through [`SessionContentPlane`]; production adapters must not
/// install this parallel provider seam.
pub trait StreamProvider: Send + Sync {
    /// Opens a provider-owned random-access source.
    fn open<'a>(
        &'a self,
        request: StreamRequest,
        cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<Arc<dyn RangeReader>, SdkError>>;
}

/// A random-access stream composed over an injected provider.
pub struct PlaybackStream {
    handle: StreamHandle,
    reader: Arc<dyn RangeReader>,
}

impl PlaybackStream {
    /// Returns the stream identity.
    pub const fn id(&self) -> sc_runtime::StreamId {
        self.handle.id()
    }

    /// Reads a range into a caller-owned buffer.
    pub async fn read_at(
        &self,
        offset: u64,
        destination: &mut [u8],
    ) -> Result<usize, ContentError> {
        if self.handle.is_closed() {
            return Err(ContentError::Closed);
        }
        if self.handle.is_cancelled() {
            return Err(ContentError::Cancelled);
        }
        let destination_length = u64::try_from(destination.len()).map_err(|_| {
            ContentError::Sdk(SdkError::new(
                ErrorCode::InvalidInput,
                "read destination is too large",
            ))
        })?;
        offset.checked_add(destination_length).ok_or_else(|| {
            ContentError::Sdk(SdkError::new(
                ErrorCode::InvalidInput,
                "read range overflows the 64-bit offset",
            ))
        })?;
        let read = self
            .reader
            .read_at(offset, destination)
            .await
            .map_err(|error| ContentError::provider("stream provider", error))?;
        if read > destination.len() {
            return Err(ContentError::Sdk(SdkError::new(
                ErrorCode::InternalError,
                "stream provider returned more bytes than requested",
            )));
        }
        if self.handle.is_cancelled() {
            return Err(ContentError::Cancelled);
        }
        Ok(read)
    }

    /// Requests cooperative cancellation.  The return value is true only for the first request.
    pub fn cancel(&self) -> bool {
        self.handle.cancel()
    }

    /// Closes the stream and propagates cancellation.  Repeated calls are harmless.
    pub fn close(&self) -> bool {
        self.handle.close()
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.handle.is_cancelled()
    }

    /// Returns whether this stream handle has been closed.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

impl fmt::Debug for PlaybackStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaybackStream")
            .field("id", &self.id())
            .field("cancelled", &self.is_cancelled())
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl Drop for PlaybackStream {
    fn drop(&mut self) {
        self.handle.close();
    }
}

/// Composes an injected range provider with runtime stream lifetime.
#[derive(Clone)]
pub struct StreamManager {
    engine: Engine,
    provider: Option<Arc<dyn StreamProvider>>,
}

impl StreamManager {
    /// Opens an injected random-access stream.
    pub async fn open(&self, request: StreamRequest) -> Result<PlaybackStream, ContentError> {
        let provider = self.provider.clone().ok_or_else(|| {
            ContentError::unsupported("open stream", Capability::StreamProviderComposition)
        })?;
        let handle = self.engine.create_stream().map_err(ContentError::Sdk)?;
        let cancellation = handle.cancellation_token();
        match provider.open(request, cancellation).await {
            Ok(_reader) if handle.is_cancelled() => {
                handle.close();
                Err(ContentError::Cancelled)
            }
            Ok(reader) => Ok(PlaybackStream { handle, reader }),
            Err(error) => {
                handle.close();
                Err(ContentError::provider("stream provider", error))
            }
        }
    }
}

/// Session state from the injected protocol-independent session boundary.
pub type SessionState = ConnectionState;

/// Session operations independently advertised by an injected provider.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SessionCapability {
    State,
    Events,
    AnonymousLogin,
    AccountLogin,
    ChallengeResponse,
    Logout,
    Reconnect,
    /// Restore a session from a host-retained refresh token without a password prompt.
    SessionRestore,
    /// Perform host-scheduled heartbeat and reconnect maintenance.
    Maintenance,
}

/// One session operation and its current availability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionCapabilityDescriptor {
    pub capability: SessionCapability,
    pub available: bool,
}

/// Operation-level session capabilities reported without attempting authentication.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionCapabilityReport {
    pub capabilities: Vec<SessionCapabilityDescriptor>,
}

impl SessionCapabilityReport {
    /// Returns whether the provider advertises one session operation.
    pub fn supports(&self, capability: SessionCapability) -> bool {
        self.capabilities
            .iter()
            .any(|descriptor| descriptor.capability == capability && descriptor.available)
    }

    fn any_available(&self) -> bool {
        self.capabilities
            .iter()
            .any(|descriptor| descriptor.available)
    }
}

/// A request for a future control-plane login operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoginRequest {
    Anonymous,
    Account { account_name: String },
}

/// Stable business commands shared by graphical frontends and language bindings.
///
/// These commands contain user intent, never protocol packets, credentials, Depot Keys, tokens,
/// signed URLs, or raw protobuf bodies. Handle-producing operations return their handle through the
/// binding-specific asynchronous result rather than embedding it in this value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplicationCommand {
    StartEngine,
    CloseEngine,
    RestoreSession,
    Login(LoginRequest),
    RespondToChallenge(ChallengeResponse),
    Logout,
    QueryWorkshop(WorkshopQuery),
    ResolveWorkshop { workshop_id: WorkshopId },
    StartDownload { content: ContentId },
    PauseDownload { task_id: TaskId },
    ResumeDownload { task_id: TaskId },
    CancelDownload { task_id: TaskId },
    OpenStream { content: ContentId },
    CloseStream { stream_id: StreamId },
    SetCacheLimit { bytes: u64 },
    EvictCache { target_bytes: u64 },
    ReconcileStorage,
}

impl ApplicationCommand {
    /// Stable command name used by bindings without serializing Rust enum layout.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::StartEngine => "engine.start",
            Self::CloseEngine => "engine.close",
            Self::RestoreSession => "session.restore",
            Self::Login(_) => "session.login",
            Self::RespondToChallenge(_) => "session.respond_to_challenge",
            Self::Logout => "session.logout",
            Self::QueryWorkshop(_) => "workshop.query",
            Self::ResolveWorkshop { .. } => "workshop.resolve",
            Self::StartDownload { .. } => "download.start",
            Self::PauseDownload { .. } => "download.pause",
            Self::ResumeDownload { .. } => "download.resume",
            Self::CancelDownload { .. } => "download.cancel",
            Self::OpenStream { .. } => "stream.open",
            Self::CloseStream { .. } => "stream.close",
            Self::SetCacheLimit { .. } => "cache.set_limit",
            Self::EvictCache { .. } => "cache.evict",
            Self::ReconcileStorage => "storage.reconcile",
        }
    }
}

/// Stable event families consumed by both WallHub graphical frontends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplicationEvent {
    Runtime(RuntimeEvent),
    Session(SessionEvent),
    Download { task_id: TaskId, event: TaskEvent },
    StreamOpened { stream_id: StreamId },
    StreamClosed { stream_id: StreamId },
    CacheChanged { used_bytes: u64, limit_bytes: u64 },
    NetworkChanged,
}

impl ApplicationEvent {
    pub const fn family(&self) -> &'static str {
        match self {
            Self::Runtime(_) => "runtime",
            Self::Session(_) => "session",
            Self::Download { .. } => "download",
            Self::StreamOpened { .. } | Self::StreamClosed { .. } => "stream",
            Self::CacheChanged { .. } => "cache",
            Self::NetworkChanged => "network",
        }
    }
}

/// A typed answer to a provider-issued authentication challenge.
///
/// Secret formatting is always redacted. Providers should consume the answer immediately and must
/// not persist it outside host-owned secure storage.
#[derive(Clone, Eq, PartialEq)]
pub struct ChallengeResponse {
    pub challenge_id: String,
    answer: String,
}

impl ChallengeResponse {
    pub fn new(
        challenge_id: impl Into<String>,
        answer: impl Into<String>,
    ) -> Result<Self, ContentError> {
        let challenge_id = challenge_id.into();
        let answer = answer.into();
        if challenge_id.is_empty()
            || challenge_id.chars().any(char::is_control)
            || answer.is_empty()
            || answer.chars().any(char::is_control)
        {
            return Err(ContentError::Sdk(SdkError::new(
                ErrorCode::InvalidInput,
                "authentication challenge response is invalid",
            )));
        }
        Ok(Self {
            challenge_id,
            answer,
        })
    }

    /// Exposes the secret only to the session provider that must consume it.
    pub fn expose_answer(&self) -> &str {
        &self.answer
    }
}

impl fmt::Debug for ChallengeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChallengeResponse")
            .field("challenge_id", &self.challenge_id)
            .field("answer", &"[REDACTED]")
            .finish()
    }
}

impl Drop for ChallengeResponse {
    fn drop(&mut self) {
        self.answer.clear();
    }
}

/// The Workshop operations one session can truthfully serve through its published-file seam.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionWorkshopCapabilities {
    pub details: bool,
    pub search: bool,
    pub author_items: bool,
    pub personal_items: bool,
    pub comments: bool,
    pub post_comment: bool,
    pub subscribe: bool,
    pub favorite: bool,
}

impl SessionWorkshopCapabilities {
    pub const NONE: Self = Self {
        details: false,
        search: false,
        author_items: false,
        personal_items: false,
        comments: false,
        post_comment: false,
        subscribe: false,
        favorite: false,
    };

    pub const PUBLIC_READS: Self = Self {
        details: true,
        search: true,
        author_items: false,
        personal_items: false,
        comments: true,
        post_comment: false,
        subscribe: false,
        favorite: false,
    };

    pub const AUTHENTICATED: Self = Self {
        details: true,
        search: true,
        author_items: true,
        personal_items: true,
        comments: true,
        post_comment: true,
        subscribe: true,
        favorite: true,
    };
}

/// A protocol-independent session implementation owned by the host.
///
/// Providers own credentials, protocol adapters, and the session state machine. The high-level
/// API only passes a sanitized login intent and exposes typed state/events to callers.
pub trait SessionProvider: Send + Sync {
    fn capabilities(&self) -> SessionCapabilityReport;

    fn workshop_capabilities(&self) -> SessionWorkshopCapabilities {
        SessionWorkshopCapabilities::AUTHENTICATED
    }
    fn state(&self) -> SessionState;
    fn events(&self) -> EventReceiver<SessionEvent>;
    fn login<'a>(&'a self, request: LoginRequest) -> BoxFuture<'a, Result<(), SessionError>>;
    fn respond_to_challenge<'a>(
        &'a self,
        response: ChallengeResponse,
    ) -> BoxFuture<'a, Result<(), SessionError>>;
    fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>>;

    /// Every confirmation the provider's pending challenge may be answered with.
    ///
    /// The default reports none, so a provider with no pending challenge - or one that predates this
    /// question - answers an empty set rather than inventing one.
    fn guard_choices<'a>(&'a self) -> BoxFuture<'a, Vec<SteamGuardChoice>> {
        Box::pin(async { Vec::new() })
    }

    /// Selects another confirmation for the pending challenge.
    ///
    /// The default reports an unsupported operation. An implementation must only accept a choice it reported
    /// from [`SessionProvider::guard_choices`].
    fn choose_guard<'a>(
        &'a self,
        _choice: SteamGuardChoice,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async {
            Err(SessionError::UnsupportedSchema {
                capability: ServiceCapability("guard_choice".to_owned()),
            })
        })
    }

    /// Re-establishes the physical connection and session after a connection loss.
    ///
    /// The default reports an unsupported operation. An implementation must abandon pending request
    /// correlation explicitly and must never re-send an operation by itself.
    fn reconnect<'a>(&'a self) -> BoxFuture<'a, Result<ReconnectOutcome, SessionError>> {
        Box::pin(async {
            Err(SessionError::UnsupportedSchema {
                capability: ServiceCapability("reconnect".to_owned()),
            })
        })
    }

    /// Returns the refresh token this provider retained after a logon, when it has one.
    ///
    /// The value is a secret: a host uses it to persist the session in its own store and must never log,
    /// display, or copy it anywhere else. The default reports none, so a provider without a token model - an
    /// anonymous session, a test double - is unaffected.
    fn retained_refresh_token<'a>(&'a self) -> BoxFuture<'a, Option<SecretText>> {
        Box::pin(async { None })
    }

    /// Returns the signed-in account's SteamID64, when the provider reported one.
    ///
    /// The value is an identifier, not a credential: it names the account the session is authorized as, and
    /// it is the same number an account-scoped Workshop read or mutation takes. Nothing else about the
    /// account crosses this call - no token, no expiry, no persona, no name - and the provider reads it from
    /// the logon response rather than decoding one. The default reports none, so a provider without an
    /// account model - an anonymous session, a test double - is unaffected.
    fn account_id<'a>(&'a self) -> BoxFuture<'a, Option<u64>> {
        Box::pin(async { None })
    }

    /// Performs one host-scheduled maintenance step.
    ///
    /// The default reports an unsupported operation. Scheduling belongs to the host.
    fn maintain<'a>(
        &'a self,
        _policy: AutoReconnectPolicy,
    ) -> BoxFuture<'a, Result<SessionMaintenance, SessionError>> {
        Box::pin(async {
            Err(SessionError::UnsupportedSchema {
                capability: ServiceCapability("session_maintenance".to_owned()),
            })
        })
    }

    /// Reads Workshop item details through the published-file service.
    ///
    /// The default reports an unsupported operation, so a session that predates this read keeps compiling and
    /// a Workshop facade built over it reports the operation as missing instead of inventing an answer.
    fn published_file_details<'a>(
        &'a self,
        _app_id: Option<u32>,
        _published_file_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<sc_protocol::ProtoPublishedFileDetails>, SessionError>> {
        Box::pin(async { Err(unsupported_read("published_file_details")) })
    }

    /// Reads the current account's vote for one known identity. Anonymous/older providers are unsupported.
    fn published_file_user_vote<'a>(
        &'a self,
        _item_id: u64,
    ) -> BoxFuture<'a, WorkshopResult<WorkshopUserVote>> {
        Box::pin(async { Err(workshop_session::unsupported()) })
    }

    /// Asks whether this account's subscription list holds one item.
    ///
    /// The default reports an unsupported operation, so a session that predates this read keeps compiling and
    /// a Workshop facade built over it leaves the item's own state unknown rather than inventing one. This is
    /// deliberately *not* a silent `Ok(None)`: a face that cannot answer must say so, and the provider above
    /// turns that into an `Unknown` row.
    fn published_file_subscription_state<'a>(
        &'a self,
        _app_id: u32,
        _published_file_id: u64,
        _list_type: u32,
    ) -> BoxFuture<'a, Result<Option<bool>, SessionError>> {
        Box::pin(async { Err(unsupported_read("published_file_subscription_state")) })
    }

    /// Reads one item's app relationships, which is where this account's favourite travels.
    fn published_file_app_relationships<'a>(
        &'a self,
        _published_file_id: u64,
    ) -> BoxFuture<'a, Result<Vec<sc_protocol::ProtoPublishedFileAppRelationship>, SessionError>>
    {
        Box::pin(async { Err(unsupported_read("published_file_app_relationships")) })
    }

    /// Searches one App's Workshop through the published-file service.
    fn published_file_search<'a>(
        &'a self,
        _request: sc_protocol::ProtoPublishedFileQueryFilesRequest,
    ) -> BoxFuture<'a, Result<sc_protocol::ProtoPublishedFileQueryFilesResponse, SessionError>>
    {
        Box::pin(async { Err(unsupported_read("published_file_search")) })
    }

    /// Lists one account's Workshop files, selected by the caller's `type`.
    ///
    /// A zero `app_id` omits the App field, which is the service's own scope rather than a guessed App. The
    /// default reports an unsupported operation, so a session that predates this read keeps compiling and a
    /// Workshop facade built over it reports the operation as missing instead of inventing an answer.
    fn published_file_user_files<'a>(
        &'a self,
        _steam_id: u64,
        _app_id: u32,
        _page: u32,
        _num_per_page: u32,
        _user_files_type: sc_protocol::ProtoPublishedFileUserFilesType,
    ) -> BoxFuture<'a, Result<sc_protocol::ProtoPublishedFileGetUserFilesResponse, SessionError>>
    {
        Box::pin(async { Err(unsupported_read("published_file_user_files")) })
    }

    /// Subscribes to or unsubscribes from one item.
    fn published_file_set_subscribed<'a>(
        &'a self,
        _published_file_id: u64,
        _subscribed: bool,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async { Err(unsupported_read("published_file_set_subscribed")) })
    }

    /// Adds or removes one item's favourite through the published-file app-relationship calls.
    ///
    /// The default reports an unsupported operation, so a session that predates this call keeps compiling
    /// and a Workshop facade built over it reports the operation as missing instead of inventing a state.
    fn published_file_set_favorited<'a>(
        &'a self,
        _published_file_id: u64,
        _favorited: bool,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async { Err(unsupported_read("published_file_set_favorited")) })
    }

    /// Asks whether the account could subscribe to one item.
    fn published_file_can_subscribe<'a>(
        &'a self,
        _published_file_id: u64,
    ) -> BoxFuture<'a, Result<bool, SessionError>> {
        Box::pin(async { Err(unsupported_read("published_file_can_subscribe")) })
    }

    /// Reads one item's comment thread through the community service.
    ///
    /// The thread a Workshop item's comments live on is a community-service resource, so this is not a
    /// published-file method even though the seam groups it with the other Workshop reads. The default
    /// reports an unsupported operation, so a session that predates this read keeps compiling and the
    /// Workshop facade reports the operation as missing instead of inventing an answer.
    fn published_file_comments<'a>(
        &'a self,
        _request: sc_protocol::ProtoCommunityGetCommentThreadRequest,
    ) -> BoxFuture<'a, Result<sc_protocol::ProtoCommunityGetCommentThreadResponse, SessionError>>
    {
        Box::pin(async { Err(unsupported_read("published_file_comments")) })
    }

    /// Writes one comment to an item's public thread through the community service.
    ///
    /// The write half of the same community thread family the comments read uses. The default reports an
    /// unsupported operation, so a session that predates this call keeps compiling and a Workshop facade
    /// built over it reports the operation as missing instead of inventing an answer. The body is never
    /// logged, retained, or reported in an error.
    fn published_file_post_comment<'a>(
        &'a self,
        _request: sc_protocol::ProtoCommunityPostCommentToThreadRequest,
    ) -> BoxFuture<'a, Result<sc_protocol::ProtoCommunityPostCommentToThreadResponse, SessionError>>
    {
        Box::pin(async { Err(unsupported_read("published_file_post_comment")) })
    }

    /// Reads the product-info facts a Workshop depot resolution needs, as typed values.
    ///
    /// This is the operational product-info read: for a consumer App it returns the depot the App declares
    /// for its Workshop content and that depot's manifest for the requested branch, or a typed session error.
    /// It deliberately carries no receipt, no count, and no reason word - a fact the document did not state
    /// is `None`, so the caller names the stage that could not proceed instead of receiving a zero identity.
    /// Nothing here is secret: the facts are identities, never a key, a token, or a URL.
    ///
    /// The default reports an unsupported operation, so a session that predates this read keeps compiling and
    /// the engine reports the read as missing instead of inventing an answer.
    fn workshop_depot_facts<'a>(
        &'a self,
        _app_id: u32,
        _branch: &'a str,
    ) -> BoxFuture<'a, Result<WorkshopDepotFacts, SessionError>> {
        Box::pin(async { Err(unsupported_read("workshop_depot_facts")) })
    }

    /// Reads one or more accounts' public profiles through the player service (ADR 0032).
    ///
    /// The profile half of the player family, on the same authenticated unified-message path the
    /// published-file reads use. The default reports an unsupported operation, so a session that predates
    /// this read keeps compiling and the player facade reports the read as missing instead of inventing a
    /// persona.
    fn player_link_details<'a>(
        &'a self,
        _account_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<sc_protocol::ProtoPlayerLinkDetails>, SessionError>> {
        Box::pin(async { Err(unsupported_read("player_link_details")) })
    }

    /// Reads one App's playtime for the signed-in account through the player service (ADR 0032).
    ///
    /// The playtime half of the player family. The default reports an unsupported operation, so a session
    /// that predates this read keeps compiling and the player facade reports the read as missing instead of
    /// answering a zero playtime.
    fn owned_games<'a>(
        &'a self,
        _app_id: u32,
    ) -> BoxFuture<'a, Result<sc_protocol::ProtoPlayerGetOwnedGamesResponse, SessionError>> {
        Box::pin(async { Err(unsupported_read("owned_games")) })
    }

    /// Reads whatever the peer has already sent, without sending anything.
    ///
    /// A heartbeat is a write, and a peer closes a connection whose socket is never drained, so a host that
    /// keeps a session alive while a data plane works calls this between heartbeats. The default reports an
    /// idle link, which is what a provider with no data plane to keep alive has.
    fn pump<'a>(&'a self) -> BoxFuture<'a, Result<SessionPump, SessionError>> {
        Box::pin(async { Ok(SessionPump::Idle) })
    }

    /// Restores a provider session from a host-retained token.
    ///
    /// The default reports an unsupported operation. The token must stay in memory only; a durable
    /// secure store is a platform adapter, not part of the core.
    fn restore_session<'a>(
        &'a self,
        _account_name: &'a str,
        _token: SecretText,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async {
            Err(SessionError::UnsupportedSchema {
                capability: ServiceCapability("session_restore".to_owned()),
            })
        })
    }

    /// Returns a bounded, secret-free protocol snapshot when the provider can report one.
    ///
    /// The default is `None` so existing providers remain valid. Implementations must not block,
    /// retain payloads, or expose endpoints, credentials, tokens, or URLs.
    fn metrics(&self) -> Option<SessionMetrics> {
        None
    }
}

/// Whether a heartbeat timeout may re-establish a session automatically.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoReconnectPolicy {
    /// Report the timeout and let the host decide.
    Disabled,
    /// Re-establish the session from the retained token after a timeout.
    Enabled,
}

/// What one host-scheduled session maintenance step did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionMaintenance {
    /// Nothing was due.
    Idle,
    /// A due heartbeat was sent.
    HeartbeatSent,
    /// The connection timed out and automatic reconnection was not requested.
    TimedOut,
    /// The connection timed out and the session was re-established.
    Reconnected {
        replayable_requests: usize,
        abandoned_requests: usize,
    },
    /// Steam ended the session; the provider moved to `Disconnected`.
    ///
    /// A session that Steam has already ended must not keep reporting `Authenticated`.
    SessionEnded { result: Option<i32> },
}

/// The typed rejection a session that does not implement a published-file read produces.
fn unsupported_read(operation: &'static str) -> SessionError {
    SessionError::UnsupportedSchema {
        capability: ServiceCapability(operation.to_owned()),
    }
}

/// What one session pump observed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionPump {
    /// Nothing arrived before the read deadline: an idle link, not a broken one.
    Idle,
    /// Bytes arrived and produced this many complete messages.
    Read {
        /// How many complete messages the read produced.
        messages: u32,
    },
}

/// A protocol-neutral summary of what a reconnect abandoned.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReconnectOutcome {
    /// Pending requests the caller had marked safe to re-issue.
    pub replayable_requests: usize,
    /// Pending requests abandoned without a response.
    pub abandoned_requests: usize,
}

/// A bounded, secret-free snapshot of session and protocol health.
///
/// `counters` is `None` when another operation currently owns the protocol client. A metrics read
/// is best effort and never blocks, perturbs, or replays live work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionMetrics {
    pub state: SessionState,
    pub counters: Option<sc_protocol::CmClientCounters>,
}

impl SessionMetrics {
    /// Returns whether this snapshot carries protocol counters.
    pub const fn has_counters(&self) -> bool {
        self.counters.is_some()
    }
}

/// A session facade over the configured provider, or explicit unsupported behavior when absent.
#[derive(Clone)]
pub struct Session {
    provider: Option<Arc<dyn SessionProvider>>,
    capabilities: Option<SessionCapabilityReport>,
    lifecycle: Arc<ControlPlaneLifecycle>,
}

impl Session {
    /// Returns the refresh token the session retained after a logon, when there is one.
    ///
    /// A host persists this in its own encrypted store so a later start can restore without a password. The
    /// value is a secret: nothing in this crate logs, formats, or stores it, and the caller is responsible for
    /// the copy it receives. A session that never logged on, or whose provider has no token model, reports
    /// `None` rather than an empty secret.
    pub async fn retained_refresh_token(&self) -> Result<Option<SecretText>, ContentError> {
        self.lifecycle.ensure_open()?;
        match self.provider.as_ref() {
            Some(provider) => Ok(provider.retained_refresh_token().await),
            None => Ok(None),
        }
    }

    /// Returns the signed-in account's SteamID64, when the provider reported one.
    ///
    /// The value is an identifier, not a credential. A SteamID64 is never zero, so `None` means no account
    /// is signed in; a caller that needs a plain scalar reads zero instead. Nothing here exposes a token, an
    /// expiry, a persona, or a name.
    pub async fn account_id(&self) -> Result<Option<u64>, ContentError> {
        self.lifecycle.ensure_open()?;
        match self.provider.as_ref() {
            Some(provider) => Ok(provider.account_id().await),
            None => Ok(None),
        }
    }

    /// Returns operation-level capabilities from the configured session provider.
    pub fn capabilities(&self) -> Result<SessionCapabilityReport, ContentError> {
        self.lifecycle.ensure_open()?;
        self.provider
            .as_ref()
            .map(|provider| provider.capabilities())
            .ok_or_else(|| {
                ContentError::unsupported("session capabilities", Capability::SessionControlPlane)
            })
    }

    /// Returns the provider state, or `Disconnected` when no provider is configured.
    pub fn state(&self) -> Result<SessionState, ContentError> {
        self.require(SessionCapability::State, "session state")?;
        self.provider
            .as_ref()
            .map(|provider| provider.state())
            .ok_or_else(|| {
                ContentError::unsupported("session state", Capability::SessionControlPlane)
            })
    }

    /// Subscribes to typed provider-owned state, heartbeat, and authentication events.
    pub fn events(&self) -> Result<EventReceiver<SessionEvent>, ContentError> {
        self.require(SessionCapability::Events, "session events")?;
        self.provider
            .as_ref()
            .map(|provider| provider.events())
            .ok_or_else(|| {
                ContentError::unsupported("session events", Capability::SessionControlPlane)
            })
    }

    /// Returns a bounded, secret-free session metrics snapshot when the provider can report one.
    pub fn metrics(&self) -> Result<SessionMetrics, ContentError> {
        self.require(SessionCapability::State, "session metrics")?;
        self.provider
            .as_ref()
            .and_then(|provider| provider.metrics())
            .ok_or_else(|| {
                ContentError::unsupported("session metrics", Capability::SessionControlPlane)
            })
    }

    /// Starts provider-owned anonymous or account authentication.
    pub async fn login(&self, request: LoginRequest) -> Result<(), ContentError> {
        let capability = match request {
            LoginRequest::Anonymous => SessionCapability::AnonymousLogin,
            LoginRequest::Account { .. } => SessionCapability::AccountLogin,
        };
        self.require(capability, "session login")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session login", Capability::SessionControlPlane)
        })?;
        provider.login(request).await.map_err(ContentError::Session)
    }

    /// Answers a typed authentication challenge without exposing protocol messages.
    pub async fn respond_to_challenge(
        &self,
        response: ChallengeResponse,
    ) -> Result<(), ContentError> {
        self.require(SessionCapability::ChallengeResponse, "session challenge")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session challenge", Capability::SessionControlPlane)
        })?;
        provider
            .respond_to_challenge(response)
            .await
            .map_err(ContentError::Session)
    }

    /// Every confirmation the pending challenge may be answered with, empty when none is pending.
    ///
    /// A host offers these so the account holder can pick how to confirm: an approval in the Steam mobile app,
    /// a code from the mobile authenticator, or a code Steam emailed. The provider selects one of them itself
    /// when the challenge is published.
    pub async fn guard_choices(&self) -> Result<Vec<SteamGuardChoice>, ContentError> {
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session guard choices", Capability::SessionControlPlane)
        })?;
        Ok(provider.guard_choices().await)
    }

    /// Selects another confirmation for the pending challenge.
    ///
    /// Only a choice [`Session::guard_choices`] reported is accepted; the provider publishes the challenge
    /// again so a host re-renders from what it selected.
    pub async fn choose_guard(&self, choice: SteamGuardChoice) -> Result<(), ContentError> {
        self.require(SessionCapability::ChallengeResponse, "session guard choice")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session guard choice", Capability::SessionControlPlane)
        })?;
        provider
            .choose_guard(choice)
            .await
            .map_err(ContentError::Session)
    }

    /// Ends the provider-owned session and lets the provider revoke host-held credentials as needed.
    pub async fn logout(&self) -> Result<(), ContentError> {
        self.require(SessionCapability::Logout, "session logout")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session logout", Capability::SessionControlPlane)
        })?;
        provider.logout().await.map_err(ContentError::Session)
    }

    /// Performs one host-scheduled maintenance step on the provider session.
    pub async fn maintain(
        &self,
        policy: AutoReconnectPolicy,
    ) -> Result<SessionMaintenance, ContentError> {
        self.require(SessionCapability::Maintenance, "session maintenance")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session maintenance", Capability::SessionControlPlane)
        })?;
        provider
            .maintain(policy)
            .await
            .map_err(ContentError::Session)
    }

    /// Performs one host-scheduled read of whatever the peer has already sent.
    ///
    /// This is the drain half of session maintenance: a heartbeat writes, and this reads. A host that runs
    /// both on its own schedule keeps an established connection alive through a long data-plane phase.
    pub async fn pump(&self) -> Result<SessionPump, ContentError> {
        self.require(SessionCapability::Maintenance, "session pump")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session pump", Capability::SessionControlPlane)
        })?;
        provider.pump().await.map_err(ContentError::Session)
    }

    /// Restores a provider-owned session from a host-retained refresh token.
    pub async fn restore_session(
        &self,
        account_name: &str,
        token: SecretText,
    ) -> Result<(), ContentError> {
        self.require(SessionCapability::SessionRestore, "session restore")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session restore", Capability::SessionControlPlane)
        })?;
        provider
            .restore_session(account_name, token)
            .await
            .map_err(ContentError::Session)
    }

    /// Re-establishes the provider-owned connection and session after a connection loss.
    ///
    /// The reported outcome summarizes abandoned pending work. Reconnecting never re-sends an
    /// operation; the caller re-issues what it marked safe.
    pub async fn reconnect(&self) -> Result<ReconnectOutcome, ContentError> {
        self.require(SessionCapability::Reconnect, "session reconnect")?;
        let provider = self.provider.as_ref().ok_or_else(|| {
            ContentError::unsupported("session reconnect", Capability::SessionControlPlane)
        })?;
        provider.reconnect().await.map_err(ContentError::Session)
    }

    fn require(
        &self,
        capability: SessionCapability,
        operation: &'static str,
    ) -> Result<(), ContentError> {
        self.lifecycle.ensure_open()?;
        if self
            .capabilities
            .as_ref()
            .is_some_and(|report| report.supports(capability))
        {
            Ok(())
        } else {
            Err(ContentError::unsupported(
                operation,
                Capability::SessionControlPlane,
            ))
        }
    }
}

/// A high-level Workshop client over the validated, provider-independent Workshop client.
#[derive(Clone)]
pub struct WorkshopClient {
    client: Option<sc_workshop::WorkshopClient>,
    capabilities: Option<WorkshopCapabilityReport>,
    lifecycle: Arc<ControlPlaneLifecycle>,
}

impl WorkshopClient {
    /// Returns an explicit unsupported error.
    pub fn capabilities(&self) -> Result<WorkshopCapabilityReport, ContentError> {
        self.lifecycle.ensure_open()?;
        self.capabilities.clone().ok_or_else(|| {
            ContentError::unsupported("workshop capabilities", Capability::WorkshopControlPlane)
        })
    }

    pub async fn details(&self, item: WorkshopId) -> Result<Sourced<WorkshopDetail>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop details", Capability::WorkshopControlPlane)
            })?
            .details(item)
            .await
            .map_err(ContentError::Workshop)
    }

    /// Reads multiple item identities through one provider request, preserving every input position.
    pub async fn details_many(
        &self,
        items: &[WorkshopId],
    ) -> Result<Vec<sc_workshop::WorkshopDetailsItem>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop details", Capability::WorkshopControlPlane)
            })?
            .details_many(items)
            .await
            .map_err(ContentError::Workshop)
    }

    /// Reads multiple item identities through one App-scoped provider request.
    pub async fn details_many_in_app(
        &self,
        items: &[WorkshopId],
        app_id: sc_types::AppId,
    ) -> Result<Vec<sc_workshop::WorkshopDetailsItem>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop details", Capability::WorkshopControlPlane)
            })?
            .details_many_in_app(items, app_id)
            .await
            .map_err(ContentError::Workshop)
    }

    /// Reads one item's details scoped to the App it belongs to.
    pub async fn details_in_app(
        &self,
        item: WorkshopId,
        app_id: sc_types::AppId,
    ) -> Result<Sourced<WorkshopDetail>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop details", Capability::WorkshopControlPlane)
            })?
            .details_in_app(item, app_id)
            .await
            .map_err(ContentError::Workshop)
    }

    pub async fn search(
        &self,
        query: WorkshopQuery,
    ) -> Result<Sourced<WorkshopPage<WorkshopSummary>>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop search", Capability::WorkshopControlPlane)
            })?
            .search(query)
            .await
            .map_err(ContentError::Workshop)
    }

    pub async fn author_items(
        &self,
        query: AuthorQuery,
    ) -> Result<Sourced<WorkshopPage<WorkshopSummary>>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop author items", Capability::WorkshopControlPlane)
            })?
            .author_items(query)
            .await
            .map_err(ContentError::Workshop)
    }

    pub async fn personal_items(
        &self,
        authorization: Authorization,
        query: PersonalQuery,
    ) -> Result<Sourced<WorkshopPage<WorkshopSummary>>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported(
                    "workshop personal items",
                    Capability::WorkshopControlPlane,
                )
            })?
            .personal_items(authorization, query)
            .await
            .map_err(ContentError::Workshop)
    }

    pub async fn comments(
        &self,
        query: CommentQuery,
    ) -> Result<Sourced<WorkshopPage<WorkshopComment>>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop comments", Capability::WorkshopControlPlane)
            })?
            .comments(query)
            .await
            .map_err(ContentError::Workshop)
    }

    /// Writes one comment to an item's public thread, answering the identity the service created.
    ///
    /// The body is an `Utf8Text` that exists only for this call; it is never logged, retained, or reported in
    /// an error.
    pub async fn post_comment(
        &self,
        post: CommentPost,
    ) -> Result<Sourced<CommentId>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop post comment", Capability::WorkshopControlPlane)
            })?
            .post_comment(post)
            .await
            .map_err(ContentError::Workshop)
    }

    pub async fn set_subscribed(
        &self,
        request: InteractionRequest,
    ) -> Result<Sourced<InteractionResult>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop subscribe", Capability::WorkshopControlPlane)
            })?
            .set_subscribed(request)
            .await
            .map_err(ContentError::Workshop)
    }

    pub async fn set_favorited(
        &self,
        request: InteractionRequest,
    ) -> Result<Sourced<InteractionResult>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.client
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop favorite", Capability::WorkshopControlPlane)
            })?
            .set_favorited(request)
            .await
            .map_err(ContentError::Workshop)
    }
}

/// A high-level player client over the provider-independent player seam (ADR 0032).
///
/// The two reads are the whole family. [`is_available`](Self::is_available) is the negotiation answer the
/// ABI's player capability bit mirrors: an engine with no player plane reports the bit clear, and each call
/// answers [`ContentError::Workshop`] with `Unsupported`, so a host can tell "this engine cannot answer"
/// from "this account has no persona". Errors are the Workshop family's own taxonomy, reused rather than
/// duplicated, because both families ride the same authenticated unified-message path.
#[derive(Clone)]
pub struct PlayerClient {
    provider: Option<Arc<dyn PlayerProvider>>,
    lifecycle: Arc<ControlPlaneLifecycle>,
}

impl PlayerClient {
    /// Whether a player plane is installed on this engine.
    pub fn is_available(&self) -> bool {
        self.provider.is_some()
    }

    /// Reads the public profiles of the requested accounts, in request order.
    pub async fn profiles(&self, account_ids: &[u64]) -> Result<Vec<PlayerProfile>, ContentError> {
        self.lifecycle.ensure_open()?;
        self.provider
            .as_ref()
            .ok_or_else(|| ContentError::Workshop(workshop_session::unsupported()))?
            .profiles(account_ids)
            .await
            .map_err(ContentError::Workshop)
    }

    /// Reads one App's playtime for the signed-in account.
    pub async fn playtime(&self, app_id: u32) -> Result<PlayerPlaytime, ContentError> {
        self.lifecycle.ensure_open()?;
        self.provider
            .as_ref()
            .ok_or_else(|| ContentError::Workshop(workshop_session::unsupported()))?
            .playtime(app_id)
            .await
            .map_err(ContentError::Workshop)
    }
}

pub(crate) struct ControlPlaneLifecycle {
    closing: AtomicBool,
    provider_close_hook: Option<Arc<dyn ProviderCloseHook>>,
    stream_cancellations: std::sync::Mutex<Vec<ContentStreamCancellation>>,
}

impl ControlPlaneLifecycle {
    pub(crate) fn ensure_open(&self) -> Result<(), ContentError> {
        if self.closing.load(Ordering::Acquire) {
            Err(ContentError::Closed)
        } else {
            Ok(())
        }
    }

    fn begin_close(&self) -> bool {
        let first = !self.closing.swap(true, Ordering::AcqRel);
        if first {
            if let Ok(mut cancellations) = self.stream_cancellations.lock() {
                for cancellation in cancellations.drain(..) {
                    cancellation.cancel();
                }
            }
        }
        first
    }

    pub(crate) fn register_stream(
        &self,
        cancellation: ContentStreamCancellation,
    ) -> Result<(), ContentError> {
        self.ensure_open()?;
        let mut cancellations = self
            .stream_cancellations
            .lock()
            .map_err(|_| ContentError::Closed)?;
        self.ensure_open()?;
        cancellations.push(cancellation);
        Ok(())
    }

    fn close_provider(&self) {
        if let Some(hook) = &self.provider_close_hook {
            hook.close();
        }
    }
}

type WorkshopResolutionKey = (
    WorkshopId,
    Option<AppId>,
    Option<WorkshopContentIdentityHint>,
);
type WorkshopResolutionCache =
    single_flight::BoundedSingleFlight<WorkshopResolutionKey, ContentId, ContentResolutionError>;

/// The application-facing content engine.
#[derive(Clone)]
pub struct ContentEngine {
    runtime: Engine,
    download_provider: Option<Arc<dyn DownloadProvider>>,
    download_terminal_policy: DownloadTerminalPolicy,
    stream_provider: Option<Arc<dyn StreamProvider>>,
    session_provider: Option<Arc<dyn SessionProvider>>,
    workshop_provider: Option<Arc<dyn WorkshopProvider>>,
    workshop_resolutions: Arc<WorkshopResolutionCache>,
    workshop_branch: String,
    player_provider: Option<Arc<dyn PlayerProvider>>,
    session_capabilities: Option<SessionCapabilityReport>,
    workshop_capabilities: Option<WorkshopCapabilityReport>,
    lifecycle: Arc<ControlPlaneLifecycle>,
    owners: Arc<()>,
    event_capacity: usize,
    platform_ports: Option<PlatformPortReport>,
}

impl ContentEngine {
    pub(crate) fn shared_lifecycle(&self) -> Arc<ControlPlaneLifecycle> {
        Arc::clone(&self.lifecycle)
    }

    /// Creates an engine in the `Created` state without contacting Steam.
    pub fn new(options: ContentEngineOptions) -> Result<Self, ContentError> {
        if let Some(ports) = &options.platform_ports {
            if let Some(reason) = ports.unsupported_reason() {
                return Err(ContentError::Sdk(SdkError::new(
                    ErrorCode::InvalidInput,
                    format!("platform port configuration cannot be honored: {reason}"),
                )));
            }
            let missing = ports.missing_required();
            if !missing.is_empty() {
                return Err(ContentError::Sdk(SdkError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "required platform ports are missing: {}",
                        missing
                            .iter()
                            .map(|port| port.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                )));
            }
        }
        let runtime = Engine::new(options.runtime).map_err(ContentError::Sdk)?;
        let event_capacity = options.runtime.event_capacity;
        let session_capabilities = options
            .session_provider
            .as_ref()
            .map(|provider| provider.capabilities());
        // A host that asked for the session-backed Workshop facade gets one here, after the session provider
        // is known, so the two builder calls do not have to be written in a particular order.
        let workshop_provider = match (options.workshop_provider, options.workshop_from_session) {
            (Some(provider), _) => Some(provider),
            (None, true) => options.session_provider.as_ref().map(|session| {
                // A session this engine built hands over its typed published-file seam, whose refusals name
                // the precondition that refused the call; a host-supplied session only has the session seam,
                // so the adapting source stands in for it and reports one flat refusal as before.
                let source: Arc<dyn PublishedFileSource> =
                    match options.published_file_source.as_ref() {
                        Some(typed) => Arc::clone(typed),
                        None => Arc::new(SessionPublishedFileSource::new(Arc::clone(session))),
                    };
                Arc::new(SessionWorkshopProvider::new(source)) as Arc<dyn WorkshopProvider>
            }),
            (None, false) => None,
        };
        let workshop_capabilities = workshop_provider
            .as_ref()
            .map(|provider| provider.capabilities());
        // The player facade follows the same rule: a host that asked for the session-backed one gets it
        // here, after the session provider is known, and a separately supplied one wins.
        let player_provider = match (options.player_provider, options.player_from_session) {
            (Some(provider), _) => Some(provider),
            (None, true) => options.session_provider.as_ref().map(|session| {
                Arc::new(SessionPlayerProvider::new(Arc::new(
                    SessionPlayerSource::new(Arc::clone(session)),
                ))) as Arc<dyn PlayerProvider>
            }),
            (None, false) => None,
        };
        Ok(Self {
            runtime,
            download_provider: options.download_provider,
            download_terminal_policy: options.download_terminal_policy,
            stream_provider: options.stream_provider,
            session_provider: options.session_provider,
            workshop_provider,
            workshop_resolutions: Arc::new(single_flight::BoundedSingleFlight::new(
                RESOLUTION_CACHE_WINDOW,
                MAX_CACHED_RESOLUTIONS,
            )),
            workshop_branch: "public".to_owned(),
            player_provider,
            session_capabilities,
            workshop_capabilities,
            lifecycle: Arc::new(ControlPlaneLifecycle {
                closing: AtomicBool::new(false),
                provider_close_hook: options.provider_close_hook,
                stream_cancellations: std::sync::Mutex::new(Vec::new()),
            }),
            owners: Arc::new(()),
            event_capacity,
            platform_ports: options.platform_ports,
        })
    }

    /// Starts the engine.  Repeated starts are idempotent.
    pub fn start(&self) -> Result<(), ContentError> {
        self.runtime.start().map_err(ContentError::Sdk)
    }

    pub fn platform_ports(&self) -> Option<&PlatformPortReport> {
        self.platform_ports.as_ref()
    }

    /// Closes the engine and propagates cancellation to child tasks and streams.
    ///
    /// Ordering is explicit: the runtime first rejects new work and closes child handles in their
    /// deterministic order (stream consumers before task producers), and only then does the
    /// engine-owned provider close hook run. Provider work therefore observes cancellation after the
    /// children that may depend on it have already stopped.
    pub fn close(&self) -> Result<(), ContentError> {
        let first_close = self.lifecycle.begin_close();
        let result = self.runtime.close().map_err(ContentError::Sdk);
        if first_close {
            self.lifecycle.close_provider();
        }
        result
    }

    /// Alias for [`ContentEngine::close`].
    pub fn shutdown(&self) -> Result<(), ContentError> {
        self.close()
    }

    /// Returns the lifecycle state.
    pub fn state(&self) -> EngineState {
        self.runtime.state()
    }

    /// Returns runtime lifecycle and content-provider capability information.
    pub fn capabilities(&self) -> RuntimeCapabilityReport {
        let mut report = self.runtime.capabilities();
        let control_plane_open = !self.lifecycle.closing.load(Ordering::Acquire);
        if let Some(descriptor) = report
            .capabilities
            .iter_mut()
            .find(|descriptor| descriptor.capability == Capability::DownloadProviderComposition)
        {
            descriptor.set_configured(self.download_provider.is_some());
        }
        if let Some(descriptor) = report
            .capabilities
            .iter_mut()
            .find(|d| d.capability == Capability::SessionControlPlane)
        {
            if control_plane_open
                && self
                    .session_capabilities
                    .as_ref()
                    .is_some_and(SessionCapabilityReport::any_available)
            {
                descriptor.set_configured(true);
                descriptor.maturity = Maturity::Preview;
                descriptor.note = "available for operations advertised by the session provider";
            }
        }
        if let Some(descriptor) = report
            .capabilities
            .iter_mut()
            .find(|d| d.capability == Capability::WorkshopControlPlane)
        {
            if control_plane_open
                && self.workshop_capabilities.as_ref().is_some_and(|report| {
                    [
                        WorkshopCapability::Details,
                        WorkshopCapability::Search,
                        WorkshopCapability::AuthorItems,
                        WorkshopCapability::PersonalItems,
                        WorkshopCapability::Comments,
                        WorkshopCapability::Subscribe,
                        WorkshopCapability::Favorite,
                        WorkshopCapability::PostComment,
                    ]
                    .into_iter()
                    .any(|capability| report.supports(capability))
                })
            {
                descriptor.set_configured(true);
                descriptor.maturity = Maturity::Preview;
                descriptor.note = "available for operations advertised by the Workshop provider";
            }
        }
        if let Some(descriptor) = report
            .capabilities
            .iter_mut()
            .find(|descriptor| descriptor.capability == Capability::StreamProviderComposition)
        {
            descriptor.set_configured(self.stream_provider.is_some());
        }
        report
    }

    /// Returns the typed runtime event receiver.
    pub fn events(&self) -> EventReceiver<RuntimeEvent> {
        self.runtime.events()
    }

    /// Returns the session facade.
    pub fn session(&self) -> Session {
        Session {
            provider: self.session_provider.clone(),
            capabilities: self.session_capabilities.clone(),
            lifecycle: Arc::clone(&self.lifecycle),
        }
    }

    /// Clears session-scoped prepared identities after logout or account replacement.
    ///
    /// This retains no credential itself; it prevents a new session from reusing identities derived under the
    /// previous account generation.
    pub fn invalidate_session_preparation(&self) {
        self.workshop_resolutions.clear();
    }

    /// Returns the Workshop facade.
    pub fn workshop(&self) -> WorkshopClient {
        WorkshopClient {
            client: self
                .workshop_provider
                .clone()
                .map(sc_workshop::WorkshopClient::new),
            capabilities: self.workshop_capabilities.clone(),
            lifecycle: Arc::clone(&self.lifecycle),
        }
    }

    /// Reads the authenticated session's current vote for one caller-supplied Workshop identity.
    ///
    /// This does not enumerate voted items. A missing or contradictory service summary is an error,
    /// never `None`; no anonymous provider or replacement session is created for this operation.
    pub async fn workshop_user_vote(&self, item_id: u64) -> Result<WorkshopUserVote, ContentError> {
        self.lifecycle.ensure_open()?;
        if item_id == 0 {
            return Err(ContentError::Workshop(WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "a vote read needs a non-zero item identity",
                RetryAdvice::Never,
            )));
        }
        self.session_provider
            .as_ref()
            .ok_or_else(|| {
                ContentError::unsupported("workshop user vote", Capability::WorkshopControlPlane)
            })?
            .published_file_user_vote(item_id)
            .await
            .map_err(ContentError::Workshop)
    }

    /// Returns the player facade (ADR 0032).
    pub fn player(&self) -> PlayerClient {
        PlayerClient {
            provider: self.player_provider.clone(),
            lifecycle: Arc::clone(&self.lifecycle),
        }
    }

    /// Resolves a Workshop item to the content identity the download family consumes.
    ///
    /// The item's published-file details name the consumer App *and* the manifest identity the item's own
    /// content publishes; the session's operational product-info read names the App's Workshop depot and,
    /// when the item itself stated no manifest, that depot's manifest for the default branch. The pinned
    /// reference pairs exactly those facts for a published-file download - it asks product info for a branch
    /// manifest only when the item stated none - so the item's own identity is read first and the seam is the
    /// fallback. A read that cannot produce an App or a depot stops at a [`ContentResolutionStage`] that names
    /// it rather than returning a zero identity, and a chain where neither source states a manifest stops at
    /// [`ContentResolutionStage::ManifestIdentity`]. The result is a [`ContentId`], which is an identity and
    /// not material: no Depot Key, CDN token, or URL passes through this call.
    ///
    /// This is the Workshop arm ADR 0029 delegates to the resolution family. It is additive: the App/Depot
    /// operational path and the diagnostics probes are unchanged, and nothing here is on the C ABI.
    pub async fn resolve_workshop_content(
        &self,
        item: WorkshopId,
    ) -> Result<ContentId, ContentResolutionError> {
        self.resolve_workshop_content_in_app(item, None).await
    }

    /// Resolves a Workshop item with the App it belongs to already known.
    ///
    /// A Workshop item is addressed within an App, and the service answers a details read within one: a read
    /// that names none can come back without the item at all, which is a resolution that stops at
    /// [`ContentResolutionStage::WorkshopDetails`] for an item that plainly exists. A caller that knows the App
    /// names it here, and the chain then asks the scoped question; the App the item's own details state stays
    /// the authority, and `app_id` is the fallback for an answer that states none.
    pub async fn resolve_workshop_content_in_app(
        &self,
        item: WorkshopId,
        app_id: Option<sc_types::AppId>,
    ) -> Result<ContentId, ContentResolutionError> {
        self.resolve_workshop_content_with_hint(item, app_id, None)
            .await
    }

    /// Resolves a Workshop item while accepting a complete identity hint from an earlier details read.
    ///
    /// When [WorkshopContentIdentityHint] is present, the engine does not issue another Workshop details
    /// request. It uses the hinted App solely to perform the authenticated `workshop_depot_facts` read and the
    /// hinted manifest solely in the returned [ContentId]. A caller that cannot construct a valid, complete
    /// hint must pass `None`, which preserves the details-based resolution path.
    pub async fn resolve_workshop_content_with_hint(
        &self,
        item: WorkshopId,
        app_id: Option<sc_types::AppId>,
        hint: Option<WorkshopContentIdentityHint>,
    ) -> Result<ContentId, ContentResolutionError> {
        self.workshop_resolutions
            .get_or_try_init((item, app_id, hint), || async move {
                self.resolve_workshop_content_in_app_uncached(item, app_id, hint)
                    .await
                    .map(Arc::new)
            })
            .await
            .map(|content| *content)
    }

    async fn resolve_workshop_content_in_app_uncached(
        &self,
        item: WorkshopId,
        app_id: Option<sc_types::AppId>,
        hint: Option<WorkshopContentIdentityHint>,
    ) -> Result<ContentId, ContentResolutionError> {
        let failure = |stage| ContentResolutionError {
            stage,
            result: None,
            cdn: None,
            manifest: None,
        };
        self.lifecycle
            .ensure_open()
            .map_err(|_| failure(ContentResolutionStage::Closed))?;
        let (app_id, item_manifest) = if let Some(hint) = hint {
            (hint.app_id, Some(hint.manifest_id))
        } else {
            let detail = self
                .workshop_provider
                .as_ref()
                .ok_or_else(|| failure(ContentResolutionStage::WorkshopDetails))
                .and_then(|provider| {
                    self.workshop_capabilities
                        .as_ref()
                        .filter(|capabilities| capabilities.supports(WorkshopCapability::Details))
                        .map(|_| sc_workshop::WorkshopClient::new(Arc::clone(provider)))
                        .ok_or_else(|| failure(ContentResolutionStage::WorkshopDetails))
                })?
                .resolution_details(item, app_id)
                .await
                .map_err(|_| failure(ContentResolutionStage::WorkshopDetails))?;
            let resolved_app = match detail.value.summary.app_id {
                Field::Value { value, .. } => value,
                // The item stated no App, so the one the caller named is what the depot lookup has to work with.
                // Unknown, unsupported, and denied are otherwise the same answer here: this build has no App.
                _ => match app_id {
                    Some(app_id) => app_id,
                    None => return Err(failure(ContentResolutionStage::WorkshopDetails)),
                },
            };
            // The item's own content identity, when its details state one. A depot's product info carries a
            // branch manifest for the App's own content, not for one item, so this is the value a published-file
            // download actually fetches.
            let item_manifest = match detail.value.content_manifest {
                Field::Value { value, .. } => Some(value),
                _ => None,
            };
            (resolved_app, item_manifest)
        };
        let Ok(app_raw) = u32::try_from(app_id.get()) else {
            return Err(failure(ContentResolutionStage::WorkshopDetails));
        };
        let session = self
            .session_provider
            .as_ref()
            .ok_or_else(|| failure(ContentResolutionStage::SessionUnavailable))?;
        let facts = session
            .workshop_depot_facts(app_raw, &self.workshop_branch)
            .await
            .map_err(|error| ContentResolutionError {
                stage: resolution_stage_for_session(&error),
                result: resolution_result_for_session(&error),
                cdn: None,
                manifest: None,
            })?;
        // A missing fact is reported as the stage that needed it; it is never replaced by a zero identity.
        let depot_id = facts
            .depot_id
            .ok_or_else(|| failure(ContentResolutionStage::WorkshopDepot))?;
        // The item's own identity wins, and the App's product-info manifest is the fallback: a fact neither
        // source stated is reported as the stage that needed it and is never replaced by a zero identity.
        let manifest_id = item_manifest
            .or(facts.manifest_id)
            .ok_or_else(|| failure(ContentResolutionStage::ManifestIdentity))?;
        Ok(ContentId::new(app_id, depot_id, manifest_id))
    }

    /// Returns the provider-backed download manager.
    pub fn downloads(&self) -> DownloadManager {
        DownloadManager {
            engine: self.runtime.clone(),
            provider: self.download_provider.clone(),
            event_capacity: self.event_capacity,
            terminal_policy: self.download_terminal_policy,
        }
    }

    /// Returns the provider-backed stream manager.
    pub fn streams(&self) -> StreamManager {
        StreamManager {
            engine: self.runtime.clone(),
            provider: self.stream_provider.clone(),
        }
    }

    /// Allocates a task handle for the native ABI without exposing the runtime engine itself.
    ///
    /// This is intentionally a small lifecycle seam; native callers still cannot submit Rust
    /// futures or provider objects through the ABI.
    pub fn runtime_task_for_ffi(&self) -> Result<TaskHandle, SdkError> {
        self.runtime.create_task()
    }
}

impl fmt::Debug for ContentEngine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentEngine")
            .field("state", &self.state())
            .field("download_provider", &self.download_provider.is_some())
            .field("stream_provider", &self.stream_provider.is_some())
            .field("session_provider", &self.session_provider.is_some())
            .field("workshop_provider", &self.workshop_provider.is_some())
            .field("player_provider", &self.player_provider.is_some())
            .finish()
    }
}

impl Drop for ContentEngine {
    fn drop(&mut self) {
        if Arc::strong_count(&self.owners) == 1 {
            let _ = self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{TaskProgress, Utf8Text};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;

    struct SuccessfulDownloadProvider;

    impl DownloadProvider for SuccessfulDownloadProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                events
                    .publish(TaskEvent::PhaseChanged {
                        state: sc_types::TaskState::Downloading,
                    })
                    .map_err(|_| SdkError::new(ErrorCode::InternalError, "event bus closed"))?;
                if cancellation.is_cancelled() {
                    return Err(SdkError::new(ErrorCode::Cancelled, "provider cancelled"));
                }
                Ok(DownloadResult {
                    committed_bytes: 12,
                    outcome: DownloadOutcome::Completed,
                })
            })
        }
    }

    struct SnapshotDownloadProvider;

    impl DownloadProvider for SnapshotDownloadProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                events
                    .publish(TaskEvent::PhaseChanged {
                        state: sc_types::TaskState::Resolving,
                    })
                    .unwrap();
                events
                    .publish(TaskEvent::PhaseChanged {
                        state: sc_types::TaskState::Downloading,
                    })
                    .unwrap();
                events
                    .publish(TaskEvent::NetworkProgress { network_bytes: 96 })
                    .unwrap();
                events
                    .publish(TaskEvent::ChunkProgress {
                        chunk_id: sc_types::ChunkId::from_bytes([7; 20]),
                        progress: TaskProgress {
                            network_bytes: 80,
                            decoded_bytes: 120,
                            written_bytes: 110,
                            committed_bytes: 105,
                            total_decoded_bytes: Some(100),
                            ..TaskProgress::default()
                        },
                    })
                    .unwrap();
                events
                    .publish(TaskEvent::ThroughputUpdated {
                        network_bytes_per_second: 640,
                    })
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(40)).await;
                Ok(DownloadResult {
                    committed_bytes: 100,
                    outcome: DownloadOutcome::Completed,
                })
            })
        }
    }

    struct BlockingDownloadProvider {
        observed_cancel: Arc<AtomicBool>,
    }

    impl DownloadProvider for BlockingDownloadProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            cancellation: CancellationToken,
            _events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            let observed_cancel = Arc::clone(&self.observed_cancel);
            Box::pin(async move {
                cancellation.cancelled().await;
                observed_cancel.store(true, Ordering::Release);
                Err(SdkError::new(ErrorCode::Cancelled, "provider cancelled"))
            })
        }
    }

    struct MemoryReader {
        bytes: Vec<u8>,
    }

    impl RangeReader for MemoryReader {
        fn read_at<'a>(
            &'a self,
            offset: u64,
            destination: &'a mut [u8],
        ) -> BoxFuture<'a, Result<usize, SdkError>> {
            Box::pin(async move {
                let offset = usize::try_from(offset)
                    .map_err(|_| SdkError::new(ErrorCode::InvalidInput, "offset is too large"))?;
                if offset >= self.bytes.len() {
                    return Ok(0);
                }
                let count = destination.len().min(self.bytes.len() - offset);
                destination[..count].copy_from_slice(&self.bytes[offset..offset + count]);
                Ok(count)
            })
        }
    }

    struct MemoryStreamProvider;

    impl StreamProvider for MemoryStreamProvider {
        fn open<'a>(
            &'a self,
            _request: StreamRequest,
            _cancellation: CancellationToken,
        ) -> BoxFuture<'a, Result<Arc<dyn RangeReader>, SdkError>> {
            Box::pin(async {
                Ok(Arc::new(MemoryReader {
                    bytes: b"hello".to_vec(),
                }) as Arc<dyn RangeReader>)
            })
        }
    }

    struct SyntheticSessionProvider {
        state: Mutex<SessionState>,
        logins: Mutex<Vec<LoginRequest>>,
        challenge_answers: Mutex<Vec<String>>,
        events: EventBus<SessionEvent>,
    }

    impl SessionProvider for SyntheticSessionProvider {
        fn capabilities(&self) -> SessionCapabilityReport {
            session_capabilities(true)
        }

        fn state(&self) -> SessionState {
            *self.state.lock().unwrap()
        }

        fn events(&self) -> EventReceiver<SessionEvent> {
            self.events.subscribe()
        }

        fn login<'a>(&'a self, request: LoginRequest) -> BoxFuture<'a, Result<(), SessionError>> {
            Box::pin(async move {
                self.logins.lock().unwrap().push(request.clone());
                match request {
                    LoginRequest::Anonymous => {
                        *self.state.lock().unwrap() = SessionState::Authenticated;
                        self.events
                            .publish(SessionEvent::StateChanged(SessionState::Authenticated))
                            .map_err(|_| SessionError::Closed)?;
                    }
                    LoginRequest::Account { .. } => {
                        *self.state.lock().unwrap() = SessionState::Authenticating;
                        self.events
                            .publish(SessionEvent::AuthenticationChallenge(
                                AuthenticationChallenge::Email {
                                    challenge_id: "synthetic-challenge".into(),
                                },
                            ))
                            .map_err(|_| SessionError::Closed)?;
                    }
                }
                Ok(())
            })
        }

        fn respond_to_challenge<'a>(
            &'a self,
            response: ChallengeResponse,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            Box::pin(async move {
                self.challenge_answers
                    .lock()
                    .unwrap()
                    .push(response.expose_answer().into());
                *self.state.lock().unwrap() = SessionState::Authenticated;
                self.events
                    .publish(SessionEvent::StateChanged(SessionState::Authenticated))
                    .map_err(|_| SessionError::Closed)?;
                Ok(())
            })
        }

        fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
            Box::pin(async move {
                *self.state.lock().unwrap() = SessionState::Disconnected;
                self.events
                    .publish(SessionEvent::LoggedOut { revoked: true })
                    .map_err(|_| SessionError::Closed)?;
                Ok(())
            })
        }
    }

    struct SyntheticWorkshopProvider {
        /// The consumer App the item's details report, so a resolution test can choose an identity or an
        /// unavailable field.
        app_id: Field<AppId>,
        /// The manifest identity the item's own details report, when a test wants the item to state one.
        content_manifest: Field<ManifestId>,
        details_calls: AtomicUsize,
        resolution_calls: AtomicUsize,
    }

    impl SyntheticWorkshopProvider {
        /// A provider whose item states no content manifest of its own, which is the shape a resolution test
        /// with a product-info manifest needs.
        fn new(app_id: Field<AppId>) -> Self {
            Self {
                app_id,
                content_manifest: Field::Unknown {
                    source: DataSource::Synthetic,
                },
                details_calls: AtomicUsize::new(0),
                resolution_calls: AtomicUsize::new(0),
            }
        }

        /// The same provider with the item's own content identity stated, which is the shape a real published
        /// file has.
        fn with_content_manifest(
            app_id: Field<AppId>,
            content_manifest: Field<ManifestId>,
        ) -> Self {
            Self {
                app_id,
                content_manifest,
                details_calls: AtomicUsize::new(0),
                resolution_calls: AtomicUsize::new(0),
            }
        }
    }

    impl sc_workshop::WorkshopProvider for SyntheticWorkshopProvider {
        fn capabilities(&self) -> WorkshopCapabilityReport {
            WorkshopCapabilityReport {
                sources: vec![SourceCapabilities {
                    source: DataSource::Synthetic,
                    capabilities: vec![
                        workshop_descriptor(WorkshopCapability::Details),
                        workshop_descriptor(WorkshopCapability::Search),
                        workshop_descriptor(WorkshopCapability::Subscribe),
                        workshop_descriptor(WorkshopCapability::Favorite),
                    ],
                }],
            }
        }

        fn details<'a>(
            &'a self,
            item_id: WorkshopId,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
            self.details_calls.fetch_add(1, Ordering::SeqCst);
            let app_id = self.app_id.clone();
            Box::pin(async move {
                let mut summary = workshop_summary(item_id);
                summary.app_id = app_id;
                Ok(sourced(WorkshopDetail {
                    summary,
                    description: workshop_value(Utf8Text::new("details")),
                    created_at_unix_ms: workshop_value(1),
                    file_size: workshop_value(2),
                    content_manifest: self.content_manifest.clone(),
                    visibility: workshop_value(VisibilityFilter::Public),
                    interaction: WorkshopInteraction {
                        subscribed: workshop_value(false),
                        favorited: workshop_value(false),
                    },
                    children: workshop_value(Vec::new()),
                }))
            })
        }

        fn resolution_details<'a>(
            &'a self,
            item_id: WorkshopId,
            _app_id: Option<AppId>,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
            self.resolution_calls.fetch_add(1, Ordering::SeqCst);
            self.details(item_id)
        }

        fn search<'a>(
            &'a self,
            query: WorkshopQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>
        {
            Box::pin(async move {
                Ok(sourced(WorkshopPage {
                    items: vec![workshop_summary(WorkshopId::new(11))],
                    request: query.page,
                    next: None,
                    total: workshop_value(1),
                }))
            })
        }

        fn author_items<'a>(
            &'a self,
            _query: AuthorQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>
        {
            unsupported_workshop()
        }

        fn personal_items<'a>(
            &'a self,
            _authorization: Authorization,
            _query: PersonalQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>
        {
            unsupported_workshop()
        }

        fn comments<'a>(
            &'a self,
            _query: CommentQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopComment>>>>
        {
            unsupported_workshop()
        }

        fn post_comment<'a>(
            &'a self,
            _post: CommentPost,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<CommentId>>> {
            unsupported_workshop()
        }

        fn set_subscribed<'a>(
            &'a self,
            request: InteractionRequest,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
            Box::pin(async move { Ok(sourced(interaction_result(request))) })
        }

        fn set_favorited<'a>(
            &'a self,
            request: InteractionRequest,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
            Box::pin(async move { Ok(sourced(interaction_result(request))) })
        }
    }

    struct UnavailableSessionProvider;

    impl SessionProvider for UnavailableSessionProvider {
        fn capabilities(&self) -> SessionCapabilityReport {
            session_capabilities(false)
        }

        fn state(&self) -> SessionState {
            panic!("unavailable session provider must not be called")
        }

        fn events(&self) -> EventReceiver<SessionEvent> {
            panic!("unavailable session provider must not be called")
        }

        fn login<'a>(&'a self, _request: LoginRequest) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("unavailable session provider must not be called")
        }

        fn respond_to_challenge<'a>(
            &'a self,
            _response: ChallengeResponse,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("unavailable session provider must not be called")
        }

        fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("unavailable session provider must not be called")
        }
    }

    struct StateOnlySessionProvider;

    impl SessionProvider for StateOnlySessionProvider {
        fn capabilities(&self) -> SessionCapabilityReport {
            SessionCapabilityReport {
                capabilities: vec![SessionCapabilityDescriptor {
                    capability: SessionCapability::State,
                    available: true,
                }],
            }
        }

        fn state(&self) -> SessionState {
            SessionState::Disconnected
        }

        fn events(&self) -> EventReceiver<SessionEvent> {
            panic!("unavailable session operation must not be called")
        }

        fn login<'a>(&'a self, _request: LoginRequest) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("unavailable session operation must not be called")
        }

        fn respond_to_challenge<'a>(
            &'a self,
            _response: ChallengeResponse,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("unavailable session operation must not be called")
        }

        fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("unavailable session operation must not be called")
        }
    }

    struct WorkshopFactsSessionProvider {
        state: SessionState,
        facts: WorkshopDepotFacts,
        calls: AtomicUsize,
        gate: Option<Arc<(tokio::sync::Notify, tokio::sync::Notify)>>,
    }

    impl SessionProvider for WorkshopFactsSessionProvider {
        fn capabilities(&self) -> SessionCapabilityReport {
            session_capabilities(true)
        }

        fn state(&self) -> SessionState {
            self.state
        }

        fn events(&self) -> EventReceiver<SessionEvent> {
            panic!("the workshop facts seam is the only operation this provider serves")
        }

        fn login<'a>(&'a self, _request: LoginRequest) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("the workshop facts seam is the only operation this provider serves")
        }

        fn respond_to_challenge<'a>(
            &'a self,
            _response: ChallengeResponse,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("the workshop facts seam is the only operation this provider serves")
        }

        fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("the workshop facts seam is the only operation this provider serves")
        }

        fn workshop_depot_facts<'a>(
            &'a self,
            _app_id: u32,
            _branch: &'a str,
        ) -> BoxFuture<'a, Result<WorkshopDepotFacts, SessionError>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if let Some(gate) = &self.gate {
                    gate.0.notify_one();
                    gate.1.notified().await;
                }
                if self.state != SessionState::Authenticated {
                    return Err(SessionError::NotConnected { state: self.state });
                }
                Ok(self.facts)
            })
        }
    }

    struct UnavailableWorkshopProvider;

    impl WorkshopProvider for UnavailableWorkshopProvider {
        fn capabilities(&self) -> WorkshopCapabilityReport {
            WorkshopCapabilityReport::default()
        }

        fn details<'a>(
            &'a self,
            _item_id: WorkshopId,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
            unsupported_workshop()
        }

        fn search<'a>(
            &'a self,
            _query: WorkshopQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>
        {
            unsupported_workshop()
        }

        fn author_items<'a>(
            &'a self,
            _query: AuthorQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>
        {
            unsupported_workshop()
        }

        fn personal_items<'a>(
            &'a self,
            _authorization: Authorization,
            _query: PersonalQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>
        {
            unsupported_workshop()
        }

        fn comments<'a>(
            &'a self,
            _query: CommentQuery,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopComment>>>>
        {
            unsupported_workshop()
        }

        fn post_comment<'a>(
            &'a self,
            _post: CommentPost,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<CommentId>>> {
            unsupported_workshop()
        }

        fn set_subscribed<'a>(
            &'a self,
            _request: InteractionRequest,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
            unsupported_workshop()
        }

        fn set_favorited<'a>(
            &'a self,
            _request: InteractionRequest,
        ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
            unsupported_workshop()
        }
    }

    struct CountingCloseHook(AtomicUsize);

    impl ProviderCloseHook for CountingCloseHook {
        fn close(&self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn session_capabilities(available: bool) -> SessionCapabilityReport {
        SessionCapabilityReport {
            capabilities: vec![
                SessionCapability::State,
                SessionCapability::Events,
                SessionCapability::AnonymousLogin,
                SessionCapability::AccountLogin,
                SessionCapability::ChallengeResponse,
                SessionCapability::Logout,
            ]
            .into_iter()
            .map(|capability| SessionCapabilityDescriptor {
                capability,
                available,
            })
            .collect(),
        }
    }

    fn workshop_descriptor(capability: WorkshopCapability) -> WorkshopCapabilityDescriptor {
        WorkshopCapabilityDescriptor {
            capability,
            available: true,
            authorization: AuthorizationRequirement::None,
        }
    }

    fn workshop_value<T>(value: T) -> Field<T> {
        Field::Value {
            value,
            source: DataSource::Synthetic,
        }
    }

    fn sourced<T>(value: T) -> Sourced<T> {
        Sourced {
            value,
            report: SourceReport {
                source: DataSource::Synthetic,
                degraded: Vec::new(),
            },
        }
    }

    fn workshop_summary(id: WorkshopId) -> WorkshopSummary {
        WorkshopSummary {
            id,
            app_id: workshop_value(AppId::new(1)),
            content_type: workshop_value(WorkshopContentType::Item),
            title: workshop_value(Utf8Text::new("synthetic item")),
            author_id: workshop_value(AccountId::new(7)),
            preview_url: Field::Unknown {
                source: DataSource::Synthetic,
            },
            tags: workshop_value(Vec::new()),
            subscriptions: workshop_value(0),
            favorites: workshop_value(0),
            views: workshop_value(0),
            updated_at_unix_ms: workshop_value(1),
            file_size: sc_workshop::Field::Unknown {
                source: sc_workshop::DataSource::UnifiedMessages,
            },
        }
    }

    fn interaction_result(request: InteractionRequest) -> InteractionResult {
        InteractionResult {
            item_id: request.item_id,
            account_id: request.authorization.account_id,
            enabled: request.enabled,
        }
    }

    fn unsupported_workshop<'a, T>() -> sc_workshop::BoxFuture<'a, WorkshopResult<T>> {
        Box::pin(async {
            Err(WorkshopError::new(
                WorkshopErrorCode::Unsupported,
                "not enabled by synthetic provider",
                RetryAdvice::Never,
            ))
        })
    }

    fn request() -> DownloadRequest {
        DownloadRequest::new(ContentId::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
        ))
    }

    #[test]
    fn lifecycle_capabilities_and_unsupported_control_plane_are_explicit() {
        runtime().block_on(async {
            let engine = ContentEngine::new(ContentEngineOptions::default()).unwrap();
            assert_eq!(engine.state(), EngineState::Created);
            assert!(!engine
                .capabilities()
                .is_available(Capability::SessionControlPlane));
            assert!(!engine
                .capabilities()
                .is_available(Capability::DownloadProviderComposition));
            engine.start().unwrap();
            assert!(matches!(
                engine.session().state(),
                Err(ContentError::Unsupported {
                    capability: Capability::SessionControlPlane,
                    ..
                })
            ));
            let error = engine
                .session()
                .login(LoginRequest::Anonymous)
                .await
                .unwrap_err();
            assert!(matches!(
                error,
                ContentError::Unsupported {
                    capability: Capability::SessionControlPlane,
                    ..
                }
            ));
            let error = engine
                .workshop()
                .details(WorkshopId::new(9))
                .await
                .unwrap_err();
            assert!(matches!(
                error,
                ContentError::Unsupported {
                    capability: Capability::WorkshopControlPlane,
                    ..
                }
            ));
            engine.close().unwrap();
            engine.close().unwrap();
        });
    }

    #[test]
    fn injected_session_exposes_state_challenge_events_and_logout() {
        runtime().block_on(async {
            let events = EventBus::new(8).unwrap();
            let provider = Arc::new(SyntheticSessionProvider {
                state: Mutex::new(SessionState::Disconnected),
                logins: Mutex::new(Vec::new()),
                challenge_answers: Mutex::new(Vec::new()),
                events: events.clone(),
            });
            let engine = ContentEngine::new(
                ContentEngineOptions::default().with_session_provider(provider.clone()),
            )
            .unwrap();
            assert!(engine
                .capabilities()
                .is_available(Capability::SessionControlPlane));
            let session = engine.session();
            let mut receiver = session.events().unwrap();
            session.login(LoginRequest::Anonymous).await.unwrap();
            assert_eq!(
                receiver.recv().await.unwrap(),
                SessionEvent::StateChanged(SessionState::Authenticated)
            );
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);
            session
                .login(LoginRequest::Account {
                    account_name: "test".into(),
                })
                .await
                .unwrap();
            assert_eq!(
                receiver.recv().await.unwrap(),
                SessionEvent::AuthenticationChallenge(AuthenticationChallenge::Email {
                    challenge_id: "synthetic-challenge".into(),
                })
            );
            let response = ChallengeResponse::new("synthetic-challenge", "12345").unwrap();
            assert!(!format!("{response:?}").contains("12345"));
            session.respond_to_challenge(response).await.unwrap();
            assert_eq!(
                receiver.recv().await.unwrap(),
                SessionEvent::StateChanged(SessionState::Authenticated)
            );
            session.logout().await.unwrap();
            assert_eq!(
                receiver.recv().await.unwrap(),
                SessionEvent::LoggedOut { revoked: true }
            );
            assert_eq!(session.state().unwrap(), SessionState::Disconnected);
            assert_eq!(provider.logins.lock().unwrap().len(), 2);
            assert_eq!(
                provider.challenge_answers.lock().unwrap().as_slice(),
                ["12345"]
            );
            // A provider that does not report metrics keeps the operation explicitly unsupported
            // instead of fabricating a snapshot.
            assert!(matches!(
                session.metrics(),
                Err(ContentError::Unsupported { .. })
            ));
            // The same applies to reconnect: a provider that cannot re-establish a session must not
            // pretend that it did.
            assert!(matches!(
                session.reconnect().await,
                Err(ContentError::Unsupported { .. })
            ));
        });
    }

    #[test]
    fn account_session_restores_and_reconnects_with_a_retained_token() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncTcpChannel, AsyncTcpChannelConfig,
                CmClientConfig, CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate,
                DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader, ProtoClientLogon,
                ProtoClientLogonResponse, ProtoHeaderFields, ProtoMessage, WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            let config = CmClientConfig::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                // A restore and a reconnect each perform one ClientHello plus one token logon.
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut prefix = [0_u8; 8];
                    stream.read_exact(&mut prefix).await.unwrap();
                    let payload_len =
                        usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                            .unwrap();
                    let mut payload = vec![0_u8; payload_len];
                    stream.read_exact(&mut payload).await.unwrap();
                    let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                    let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                    let request =
                        decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                            .unwrap();
                    assert_eq!(request.emsg.value(), message_ids::CLIENT_HELLO);

                    let mut prefix = [0_u8; 8];
                    stream.read_exact(&mut prefix).await.unwrap();
                    let payload_len =
                        usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                            .unwrap();
                    let mut payload = vec![0_u8; payload_len];
                    stream.read_exact(&mut payload).await.unwrap();
                    let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                    let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                    let request =
                        decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                            .unwrap();
                    let MessageHeader::Protobuf { fields, .. } = request.header else {
                        panic!("expected protobuf logon request")
                    };
                    assert_eq!(request.emsg.value(), message_ids::CLIENT_LOGON);
                    let logon =
                        ProtoClientLogon::decode(request.body, config.proto_limits).unwrap();
                    assert_eq!(
                        logon
                            .access_token
                            .as_ref()
                            .map(|token| token.expose_secret()),
                        Some("refresh-token")
                    );

                    let body = ProtoClientLogonResponse {
                        eresult: Some(1),
                        heartbeat_seconds: Some(30),
                        cell_id: Some(211),
                        ..ProtoClientLogonResponse::default()
                    }
                    .encode(config.proto_limits)
                    .unwrap();
                    let response = encode_protobuf_message_with_header(
                        EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                        &ProtoHeaderFields {
                            target_job: fields.source_job,
                            source_job: WireJobId::new(99),
                            ..ProtoHeaderFields::default()
                        },
                        &body,
                        config.message_limits,
                    )
                    .unwrap();
                    let response = encode_tcp_envelope(&response, config.envelope_limits).unwrap();
                    stream.write_all(&response).await.unwrap();
                }
            });

            let endpoint =
                CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp)
                    .unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AccountSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    AccountSessionConfig {
                        protocol_version: 65_581,
                        event_capacity: 16,
                        machine_id: None,
                        cell_id: Some(211),
                        heartbeat_policy: None,
                    },
                    Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                        "unused-password".to_owned(),
                    ))),
                )
                .unwrap(),
            );
            let engine = ContentEngine::new(
                ContentEngineOptions::default().with_session_provider(provider.clone()),
            )
            .unwrap();
            engine.start().unwrap();
            let session = engine.session();

            // Restore uses the retained token, never the password provider.
            session
                .restore_session("account-name", SecretText::new("refresh-token".to_owned()))
                .await
                .unwrap();
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            // A reconnect repeats the token logon without a password prompt.
            let outcome = session.reconnect().await.unwrap();
            assert_eq!(outcome.replayable_requests, 0);
            assert_eq!(outcome.abandoned_requests, 0);
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            // Neither the provider nor its metrics ever render the token.
            let rendered = format!("{provider:?}");
            assert!(!rendered.contains("refresh-token"));
            assert!(!rendered.contains("unused-password"));

            // Logout clears the retained token, so a later reconnect cannot silently succeed.
            session.logout().await.unwrap();
            assert!(matches!(
                session.reconnect().await,
                Err(ContentError::Session(SessionError::ReconnectFailure {
                    cause: ReconnectFailureCause::Authentication,
                    ..
                }))
            ));
            assert_eq!(session.state().unwrap(), SessionState::Disconnected);

            server.await.unwrap();
        });
    }

    #[test]
    fn account_restore_fails_over_when_a_cm_drops_the_logon() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncTcpChannel, AsyncTcpChannelConfig,
                CmClientConfig, CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate,
                DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader, ProtoClientLogon,
                ProtoClientLogonResponse, ProtoHeaderFields, ProtoMessage, WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            /// Serves one ClientHello plus one token logon, then either answers it with success or hangs up.
            ///
            /// Hanging up after the logon is the failure the device reported as `cause=RemoteClosed`: the
            /// candidate accepted the connection and dropped it while the logon was outstanding.
            async fn serve_token_logon(
                listener: TcpListener,
                config: CmClientConfig,
                answer: bool,
            ) {
                let (mut stream, _) = listener.accept().await.unwrap();
                for _ in 0..2 {
                    let mut prefix = [0_u8; 8];
                    if stream.read_exact(&mut prefix).await.is_err() {
                        return;
                    }
                    let payload_len =
                        usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                            .unwrap();
                    let mut payload = vec![0_u8; payload_len];
                    stream.read_exact(&mut payload).await.unwrap();
                    let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                    let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                    let request =
                        decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                            .unwrap();
                    let MessageHeader::Protobuf { fields, .. } = request.header else {
                        panic!("expected protobuf logon request")
                    };
                    if request.emsg.value() == message_ids::CLIENT_HELLO {
                        continue;
                    }
                    assert_eq!(request.emsg.value(), message_ids::CLIENT_LOGON);
                    let logon =
                        ProtoClientLogon::decode(request.body, config.proto_limits).unwrap();
                    assert_eq!(
                        logon
                            .access_token
                            .as_ref()
                            .map(|token| token.expose_secret()),
                        Some("refresh-token")
                    );
                    if !answer {
                        return;
                    }
                    let body = ProtoClientLogonResponse {
                        eresult: Some(1),
                        heartbeat_seconds: Some(30),
                        cell_id: Some(211),
                        ..ProtoClientLogonResponse::default()
                    }
                    .encode(config.proto_limits)
                    .unwrap();
                    let response = encode_protobuf_message_with_header(
                        EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                        &ProtoHeaderFields {
                            target_job: fields.source_job,
                            source_job: WireJobId::new(99),
                            ..ProtoHeaderFields::default()
                        },
                        &body,
                        config.message_limits,
                    )
                    .unwrap();
                    let response = encode_tcp_envelope(&response, config.envelope_limits).unwrap();
                    stream.write_all(&response).await.unwrap();
                }
            }

            let config = CmClientConfig::default();
            let dropping = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let dropping_address = dropping.local_addr().unwrap();
            let dropped = tokio::spawn(serve_token_logon(dropping, config, false));
            let answering = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let answering_address = answering.local_addr().unwrap();
            let answered = tokio::spawn(serve_token_logon(answering, config, true));

            let preferred = CmEndpoint::new(
                dropping_address.ip().to_string(),
                dropping_address.port(),
                CmTransport::Tcp,
            )
            .unwrap();
            let fallback = CmEndpoint::new(
                answering_address.ip().to_string(),
                answering_address.port(),
                CmTransport::Tcp,
            )
            .unwrap();
            let discovery = CmDiscovery::new(
                vec![
                    DiscoveryCandidate::new(preferred, 0),
                    DiscoveryCandidate::new(fallback, 1),
                ],
                3,
            )
            .unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AccountSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    AccountSessionConfig {
                        protocol_version: 65_581,
                        event_capacity: 16,
                        machine_id: None,
                        cell_id: Some(211),
                        heartbeat_policy: None,
                    },
                    Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                        "unused-password".to_owned(),
                    ))),
                )
                .unwrap(),
            );
            let engine = ContentEngine::new(
                ContentEngineOptions::default().with_session_provider(provider.clone()),
            )
            .unwrap();
            engine.start().unwrap();
            let session = engine.session();

            // The preferred candidate drops the logon; the restore is answered by the next one instead of
            // being reported as a rejected credential, and the dropped candidate is put on cooldown so the
            // retry cannot simply pick it again.
            session
                .restore_session("account-name", SecretText::new("refresh-token".to_owned()))
                .await
                .unwrap();
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            answered.await.unwrap();
            dropped.await.unwrap();
        });
    }

    #[test]
    fn account_restore_switches_accounts_and_clears_a_rejected_token() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncTcpChannel, AsyncTcpChannelConfig,
                CmClientConfig, CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate,
                DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader, ProtoClientLogon,
                ProtoClientLogonResponse, ProtoHeaderFields, ProtoMessage, WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            // Each restored session is expected to log on with the account and token that the host
            // supplied. The third attempt is rejected the way an expired token would be.
            let expectations = [
                ("alice", "token-a", 1_i32),
                ("bob", "token-b", 1),
                ("alice", "expired-token", 5),
            ];

            let config = CmClientConfig::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                for (account, token, eresult) in expectations {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    for expected_emsg in [message_ids::CLIENT_HELLO, message_ids::CLIENT_LOGON] {
                        let mut prefix = [0_u8; 8];
                        stream.read_exact(&mut prefix).await.unwrap();
                        let payload_len =
                            usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                                .unwrap();
                        let mut payload = vec![0_u8; payload_len];
                        stream.read_exact(&mut payload).await.unwrap();
                        let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                        let payload =
                            decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                        let request =
                            decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                                .unwrap();
                        assert_eq!(request.emsg.value(), expected_emsg);
                        if expected_emsg == message_ids::CLIENT_HELLO {
                            continue;
                        }
                        let MessageHeader::Protobuf { fields, .. } = request.header else {
                            panic!("expected protobuf logon request")
                        };
                        let logon =
                            ProtoClientLogon::decode(request.body, config.proto_limits).unwrap();
                        assert_eq!(logon.account_name.as_deref(), Some(account));
                        assert_eq!(
                            logon
                                .access_token
                                .as_ref()
                                .map(|value| value.expose_secret()),
                            Some(token)
                        );
                        let body = ProtoClientLogonResponse {
                            eresult: Some(eresult),
                            heartbeat_seconds: Some(30),
                            cell_id: Some(211),
                            ..ProtoClientLogonResponse::default()
                        }
                        .encode(config.proto_limits)
                        .unwrap();
                        let response = encode_protobuf_message_with_header(
                            EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                            &ProtoHeaderFields {
                                target_job: fields.source_job,
                                source_job: WireJobId::new(99),
                                ..ProtoHeaderFields::default()
                            },
                            &body,
                            config.message_limits,
                        )
                        .unwrap();
                        let response =
                            encode_tcp_envelope(&response, config.envelope_limits).unwrap();
                        stream.write_all(&response).await.unwrap();
                    }
                }
            });

            let endpoint =
                CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp)
                    .unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AccountSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    AccountSessionConfig {
                        protocol_version: 65_581,
                        event_capacity: 16,
                        machine_id: None,
                        cell_id: Some(211),
                        heartbeat_policy: None,
                    },
                    Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                        "unused-password".to_owned(),
                    ))),
                )
                .unwrap(),
            );
            let engine =
                ContentEngine::new(ContentEngineOptions::default().with_session_provider(provider))
                    .unwrap();
            engine.start().unwrap();
            let session = engine.session();

            // Account switching replaces the retained token rather than stacking sessions.
            session
                .restore_session("alice", SecretText::new("token-a".to_owned()))
                .await
                .unwrap();
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);
            session
                .restore_session("bob", SecretText::new("token-b".to_owned()))
                .await
                .unwrap();
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            // A rejected token must not be retained, and it must be reported with its result.
            let error = session
                .restore_session("alice", SecretText::new("expired-token".to_owned()))
                .await
                .expect_err("a rejected token must not be accepted");
            assert!(matches!(
                error,
                ContentError::Session(SessionError::AuthenticationFailure {
                    stage: AuthenticationFailureStage::AccessTokenLogon,
                    cause: AuthenticationFailureCause::RemoteResult,
                    result: Some(5),
                })
            ));
            assert_eq!(session.state().unwrap(), SessionState::Disconnected);
            // Nothing was retained, so a later reconnect fails without opening another connection.
            assert!(matches!(
                session.reconnect().await,
                Err(ContentError::Session(SessionError::ReconnectFailure {
                    cause: ReconnectFailureCause::Authentication,
                    ..
                }))
            ));

            server.await.unwrap();
        });
    }

    #[test]
    fn session_maintenance_sends_a_due_heartbeat_and_recovers_from_a_timeout() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncHeartbeatPolicy, AsyncTcpChannel,
                AsyncTcpChannelConfig, CmClientConfig, CmDiscovery, CmEndpoint, CmTransport,
                DiscoveryCandidate, DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader,
                ProtoClientLogon, ProtoClientLogonResponse, ProtoHeaderFields, ProtoMessage,
                WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            let config = CmClientConfig::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                // The restore and the timeout-driven reconnect each perform one logon exchange.
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    for expected_emsg in [message_ids::CLIENT_HELLO, message_ids::CLIENT_LOGON] {
                        let mut prefix = [0_u8; 8];
                        stream.read_exact(&mut prefix).await.unwrap();
                        let payload_len =
                            usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                                .unwrap();
                        let mut payload = vec![0_u8; payload_len];
                        stream.read_exact(&mut payload).await.unwrap();
                        let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                        let payload =
                            decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                        let request = decode_message(
                            payload,
                            LegacyHeaderKind::Basic,
                            config.message_limits,
                        )
                        .unwrap();
                        assert_eq!(request.emsg.value(), expected_emsg);
                        if expected_emsg == message_ids::CLIENT_HELLO {
                            continue;
                        }
                        let MessageHeader::Protobuf { fields, .. } = request.header else {
                            panic!("expected protobuf logon request")
                        };
                        assert!(ProtoClientLogon::decode(request.body, config.proto_limits).is_ok());
                        let body = ProtoClientLogonResponse {
                            eresult: Some(1),
                            heartbeat_seconds: Some(30),
                            cell_id: Some(211),
                            ..ProtoClientLogonResponse::default()
                        }
                        .encode(config.proto_limits)
                        .unwrap();
                        let response = encode_protobuf_message_with_header(
                            EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                            &ProtoHeaderFields {
                                target_job: fields.source_job,
                                source_job: WireJobId::new(99),
                                ..ProtoHeaderFields::default()
                            },
                            &body,
                            config.message_limits,
                        )
                        .unwrap();
                        let response =
                            encode_tcp_envelope(&response, config.envelope_limits).unwrap();
                        stream.write_all(&response).await.unwrap();
                    }
                    // Drain anything else (the heartbeat) until the client closes this connection.
                    let mut buffer = [0_u8; 1024];
                    while let Ok(read) = stream.read(&mut buffer).await {
                        if read == 0 {
                            break;
                        }
                    }
                }
            });

            let endpoint =
                CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp)
                    .unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AccountSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    AccountSessionConfig {
                        protocol_version: 65_581,
                        event_capacity: 16,
                        machine_id: None,
                        cell_id: Some(211),
                        // A host-chosen policy overrides the interval Steam suggests, and keeps this
                        // test bounded in time without sleeping for Steam's own heartbeat interval.
                        heartbeat_policy: Some(AsyncHeartbeatPolicy {
                            interval: Duration::from_millis(5),
                            timeout: Duration::from_millis(100),
                        }),
                    },
                    Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                        "unused-password".to_owned(),
                    ))),
                )
                .unwrap(),
            );
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(Arc::clone(&provider) as Arc<dyn SessionProvider>),
            )
            .unwrap();
            engine.start().unwrap();
            let session = engine.session();
            assert!(session
                .capabilities()
                .unwrap()
                .supports(SessionCapability::Maintenance));

            session
                .restore_session("account-name", SecretText::new("refresh-token".to_owned()))
                .await
                .unwrap();
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            // Past the interval a heartbeat is due; sending it satisfies the policy.
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert_eq!(
                session.maintain(AutoReconnectPolicy::Disabled).await.unwrap(),
                SessionMaintenance::HeartbeatSent
            );

            // Past the timeout the decision is reported, and a host that did not opt in keeps control
            // of the session instead of being silently reconnected - but it is told the connection is gone
            // rather than left reading `Authenticated` from a link that will refuse every later read.
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(
                session.maintain(AutoReconnectPolicy::Disabled).await.unwrap(),
                SessionMaintenance::TimedOut
            );
            assert_eq!(session.state().unwrap(), SessionState::Disconnected);

            // Opting in re-establishes the session from the retained token.
            let recovered = session.maintain(AutoReconnectPolicy::Enabled).await.unwrap();
            assert!(
                matches!(recovered, SessionMaintenance::Reconnected { .. }),
                "expected a reconnect, got {recovered:?}"
            );
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);
            // The heartbeat policy survived the reconnect.
            assert_eq!(provider.metrics().unwrap().state, SessionState::Authenticated);

            session.logout().await.unwrap();
            server.await.unwrap();
        });
    }

    #[test]
    fn session_liveness_probe_reports_the_round_a_connection_dies_on() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncTcpChannel, AsyncTcpChannelConfig,
                CmClientConfig, CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate,
                DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader, ProtoClientLogon,
                ProtoClientLogonResponse, ProtoHeaderFields, ProtoMessage,
                ProtoPicsAccessTokenResponse, WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            let config = CmClientConfig::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                // ClientHello
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                assert_eq!(
                    decode_message(
                        decode_tcp_envelope(
                            &[prefix.as_slice(), payload.as_slice()].concat(),
                            config.envelope_limits
                        )
                        .unwrap(),
                        LegacyHeaderKind::Basic,
                        config.message_limits
                    )
                    .unwrap()
                    .emsg
                    .value(),
                    message_ids::CLIENT_HELLO
                );
                // ClientLogon (token restore)
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                        .unwrap();
                let MessageHeader::Protobuf { fields, .. } = request.header else {
                    panic!("expected protobuf logon request")
                };
                assert!(ProtoClientLogon::decode(request.body, config.proto_limits).is_ok());
                let body = ProtoClientLogonResponse {
                    eresult: Some(1),
                    heartbeat_seconds: Some(30),
                    ..ProtoClientLogonResponse::default()
                }
                .encode(config.proto_limits)
                .unwrap();
                let response = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                    &ProtoHeaderFields {
                        target_job: fields.source_job,
                        source_job: WireJobId::new(99),
                        ..ProtoHeaderFields::default()
                    },
                    &body,
                    config.message_limits,
                )
                .unwrap();
                stream
                    .write_all(&encode_tcp_envelope(&response, config.envelope_limits).unwrap())
                    .await
                    .unwrap();

                // Answer exactly one access-token control round, then drop the connection.
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                        .unwrap();
                assert_eq!(
                    request.emsg.value(),
                    message_ids::CLIENT_PICS_ACCESS_TOKEN_REQUEST
                );
                let MessageHeader::Protobuf { fields, .. } = request.header else {
                    panic!("expected protobuf token request")
                };
                let body = ProtoPicsAccessTokenResponse::default()
                    .encode(config.proto_limits)
                    .unwrap();
                let response = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE),
                    &ProtoHeaderFields {
                        target_job: fields.source_job,
                        source_job: WireJobId::new(98),
                        ..ProtoHeaderFields::default()
                    },
                    &body,
                    config.message_limits,
                )
                .unwrap();
                stream
                    .write_all(&encode_tcp_envelope(&response, config.envelope_limits).unwrap())
                    .await
                    .unwrap();
                // The server closes here, with no ProductInfo request ever sent.
            });

            let endpoint =
                CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp)
                    .unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AccountSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    AccountSessionConfig {
                        protocol_version: 65_581,
                        event_capacity: 16,
                        machine_id: None,
                        cell_id: Some(211),
                        heartbeat_policy: None,
                    },
                    Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                        "unused-password".to_owned(),
                    ))),
                )
                .unwrap(),
            );
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(Arc::clone(&provider) as Arc<dyn SessionProvider>),
            )
            .unwrap();
            engine.start().unwrap();
            let session = engine.session();
            session
                .restore_session("account-name", SecretText::new("refresh-token".to_owned()))
                .await
                .unwrap();

            let report = provider
                .probe_session_liveness(431_960, 4, Duration::from_millis(40))
                .await
                .unwrap();
            assert_eq!(report.app_id, 431_960);
            assert!(report.stopped_early, "the dead link must stop the probe");
            assert_eq!(report.rounds.len(), 2);
            assert!(report.rounds[0].succeeded);
            assert!(report.rounds[0].connected);
            assert!(!report.rounds[1].succeeded);
            assert!(
                report.rounds[1].cause.is_some(),
                "a failed round must report a typed cause"
            );
            // The probe never sent ProductInfo, so no ProductInfo response can be observed.
            for round in &report.rounds {
                assert_eq!(round.product_info_responses_seen, 0);
            }

            // The probe is diagnostics only, so the session still claims the connection it can no longer use.
            // Draining it is the host-side observation, and that is where the dead link has to become the state
            // change a host acts on: a session that kept claiming `Authenticated` over a closed connection is
            // what made the device answer every later read with `temporarily_unavailable` until it restarted.
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);
            let drained = session.pump().await;
            assert!(drained.is_err(), "a closed link is not an idle read");
            assert_eq!(session.state().unwrap(), SessionState::Disconnected);
            server.await.unwrap();
        });
    }

    #[test]
    fn a_server_logoff_is_surfaced_and_moves_the_session_to_disconnected() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncTcpChannel, AsyncTcpChannelConfig,
                CmClientConfig, CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate,
                DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader,
                ProtoClientLoggedOff, ProtoClientLogon, ProtoClientLogonResponse,
                ProtoHeaderFields, ProtoMessage, ProtoPicsAccessTokenResponse, WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            let config = CmClientConfig::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                // ClientHello, then the token logon.
                for _ in 0..2 {
                    let mut prefix = [0_u8; 8];
                    stream.read_exact(&mut prefix).await.unwrap();
                    let payload_len =
                        usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                            .unwrap();
                    let mut payload = vec![0_u8; payload_len];
                    stream.read_exact(&mut payload).await.unwrap();
                    let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                    let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                    let request =
                        decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                            .unwrap();
                    if request.emsg.value() == message_ids::CLIENT_HELLO {
                        continue;
                    }
                    assert!(ProtoClientLogon::decode(request.body, config.proto_limits).is_ok());
                    let MessageHeader::Protobuf { fields, .. } = request.header else {
                        panic!("expected protobuf logon request")
                    };
                    let body = ProtoClientLogonResponse {
                        eresult: Some(1),
                        heartbeat_seconds: Some(30),
                        ..ProtoClientLogonResponse::default()
                    }
                    .encode(config.proto_limits)
                    .unwrap();
                    let response = encode_protobuf_message_with_header(
                        EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                        &ProtoHeaderFields {
                            target_job: fields.source_job,
                            source_job: WireJobId::new(99),
                            ..ProtoHeaderFields::default()
                        },
                        &body,
                        config.message_limits,
                    )
                    .unwrap();
                    stream
                        .write_all(&encode_tcp_envelope(&response, config.envelope_limits).unwrap())
                        .await
                        .unwrap();
                }

                // Answer the next control request and, in the same segment, end the session the way
                // Steam does when it logs an account off elsewhere.
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                        .unwrap();
                let MessageHeader::Protobuf { fields, .. } = request.header else {
                    panic!("expected protobuf control request")
                };
                let control = ProtoPicsAccessTokenResponse::default()
                    .encode(config.proto_limits)
                    .unwrap();
                let control = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE),
                    &ProtoHeaderFields {
                        target_job: fields.source_job,
                        source_job: WireJobId::new(98),
                        ..ProtoHeaderFields::default()
                    },
                    &control,
                    config.message_limits,
                )
                .unwrap();
                let logged_off_body = ProtoClientLoggedOff { eresult: Some(6) }
                    .encode(config.proto_limits)
                    .unwrap();
                let logged_off = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::CLIENT_LOGGED_OFF),
                    &ProtoHeaderFields {
                        source_job: WireJobId::new(97),
                        ..ProtoHeaderFields::default()
                    },
                    &logged_off_body,
                    config.message_limits,
                )
                .unwrap();
                let mut batch = encode_tcp_envelope(&control, config.envelope_limits).unwrap();
                batch.extend_from_slice(
                    &encode_tcp_envelope(&logged_off, config.envelope_limits).unwrap(),
                );
                stream.write_all(&batch).await.unwrap();
            });

            let endpoint =
                CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp)
                    .unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AccountSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    AccountSessionConfig {
                        protocol_version: 65_581,
                        event_capacity: 16,
                        machine_id: None,
                        cell_id: Some(211),
                        heartbeat_policy: None,
                    },
                    Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                        "unused-password".to_owned(),
                    ))),
                )
                .unwrap(),
            );
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(Arc::clone(&provider) as Arc<dyn SessionProvider>),
            )
            .unwrap();
            engine.start().unwrap();
            let session = engine.session();
            session
                .restore_session("account-name", SecretText::new("refresh-token".to_owned()))
                .await
                .unwrap();
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            // A control round decodes the batch, so the logoff is observed.
            let liveness = provider
                .probe_session_liveness(431_960, 1, Duration::ZERO)
                .await
                .unwrap();
            assert_eq!(liveness.rounds.len(), 1);
            assert_eq!(liveness.rounds[0].logged_off_seen, 1);
            assert_eq!(liveness.rounds[0].logged_off_result, Some(6));

            // The session must stop claiming to be authenticated.
            let maintenance = session
                .maintain(AutoReconnectPolicy::Disabled)
                .await
                .unwrap();
            assert_eq!(
                maintenance,
                SessionMaintenance::SessionEnded { result: Some(6) }
            );
            assert_eq!(session.state().unwrap(), SessionState::Disconnected);
            server.await.unwrap();
        });
    }

    #[test]
    fn anonymous_session_reconnects_and_reports_abandoned_work() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncTcpChannel, AsyncTcpChannelConfig,
                CmClientConfig, CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate,
                DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader,
                ProtoClientLogonResponse, ProtoHeaderFields, ProtoMessage, WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            let config = CmClientConfig::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    // ClientHello
                    let mut prefix = [0_u8; 8];
                    stream.read_exact(&mut prefix).await.unwrap();
                    let payload_len =
                        usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                            .unwrap();
                    let mut payload = vec![0_u8; payload_len];
                    stream.read_exact(&mut payload).await.unwrap();
                    let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                    let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                    let request =
                        decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                            .unwrap();
                    assert_eq!(request.emsg.value(), message_ids::CLIENT_HELLO);

                    // ClientLogon
                    let mut prefix = [0_u8; 8];
                    stream.read_exact(&mut prefix).await.unwrap();
                    let payload_len =
                        usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap()))
                            .unwrap();
                    let mut payload = vec![0_u8; payload_len];
                    stream.read_exact(&mut payload).await.unwrap();
                    let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                    let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                    let request =
                        decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                            .unwrap();
                    let MessageHeader::Protobuf { fields, .. } = request.header else {
                        panic!("expected protobuf logon request")
                    };
                    assert_eq!(request.emsg.value(), message_ids::CLIENT_LOGON);

                    let body = ProtoClientLogonResponse {
                        eresult: Some(1),
                        heartbeat_seconds: Some(30),
                        cell_id: Some(7),
                        ..ProtoClientLogonResponse::default()
                    }
                    .encode(config.proto_limits)
                    .unwrap();
                    let response = encode_protobuf_message_with_header(
                        EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                        &ProtoHeaderFields {
                            target_job: fields.source_job,
                            source_job: WireJobId::new(99),
                            ..ProtoHeaderFields::default()
                        },
                        &body,
                        config.message_limits,
                    )
                    .unwrap();
                    let response = encode_tcp_envelope(&response, config.envelope_limits).unwrap();
                    stream.write_all(&response).await.unwrap();
                }
            });

            let endpoint =
                CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp)
                    .unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AnonymousSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    1,
                    16,
                )
                .unwrap(),
            );
            let engine =
                ContentEngine::new(ContentEngineOptions::default().with_session_provider(provider))
                    .unwrap();
            engine.start().unwrap();
            let session = engine.session();

            session.login(LoginRequest::Anonymous).await.unwrap();
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            let outcome = session.reconnect().await.unwrap();
            assert_eq!(outcome.replayable_requests, 0);
            assert_eq!(outcome.abandoned_requests, 0);
            assert_eq!(session.state().unwrap(), SessionState::Authenticated);

            server.await.unwrap();
        });
    }

    #[test]
    fn the_engine_builds_the_workshop_facade_over_an_injected_session() {
        runtime().block_on(async {
            use sc_protocol::{
                AsyncTcpChannel, AsyncTcpChannelConfig, CmClientConfig, CmDiscovery, CmEndpoint,
                CmTransport, DiscoveryCandidate, DiscoveryConnectPolicy,
            };

            let endpoint = CmEndpoint::new("127.0.0.1", 1, CmTransport::Tcp).unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider: Arc<dyn SessionProvider> = Arc::new(
                AnonymousSessionProvider::new(
                    channel,
                    CmClientConfig::default(),
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    1,
                    16,
                )
                .unwrap(),
            );

            // Without the session-backed option the facade has no provider, which is what a host that
            // supplied only a session used to get.
            let without = ContentEngine::new(
                ContentEngineOptions::default().with_session_provider(Arc::clone(&provider)),
            )
            .unwrap();
            assert!(without.workshop().capabilities().is_err());

            // With it, the facade is built over that session and advertises exactly what the session-backed
            // provider implements.
            let explicit_session = Arc::clone(&provider);
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(provider)
                    .with_session_workshop_provider(),
            )
            .unwrap();
            let capabilities = engine
                .workshop()
                .capabilities()
                .expect("a session-backed facade reports capabilities");
            assert!(capabilities.supports(WorkshopCapability::Details));
            assert!(capabilities.supports(WorkshopCapability::Search));
            assert!(capabilities.supports(WorkshopCapability::Comments));
            assert!(!capabilities.supports(WorkshopCapability::AuthorItems));
            assert!(!capabilities.supports(WorkshopCapability::PersonalItems));
            assert!(!capabilities.supports(WorkshopCapability::PostComment));
            assert!(!capabilities.supports(WorkshopCapability::Subscribe));
            assert!(!capabilities.supports(WorkshopCapability::Favorite));

            // The public read reaches the anonymous session. This synthetic provider has not logged on, so it
            // reports temporary unavailability rather than pretending that the item does not exist.
            let unavailable = engine
                .workshop()
                .details(WorkshopId::new(1))
                .await
                .expect_err("a disconnected anonymous session cannot serve the read");
            match unavailable {
                ContentError::Workshop(error) => {
                    assert_eq!(
                        error.code,
                        sc_workshop::WorkshopErrorCode::TemporarilyUnavailable
                    );
                }
                other => panic!("expected a Workshop error, got {other:?}"),
            }

            // A separately supplied provider still wins over the session-backed one.
            let explicit = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_workshop_provider()
                    .with_workshop_provider(Arc::new(SessionWorkshopProvider::new(Arc::new(
                        SessionPublishedFileSource::new(explicit_session),
                    )))),
            )
            .unwrap();
            assert!(explicit.workshop().capabilities().is_ok());
        });
    }

    #[test]
    fn rust_owned_anonymous_provider_reports_secret_free_session_metrics() {
        runtime().block_on(async {
            use sc_protocol::{
                AsyncTcpChannel, AsyncTcpChannelConfig, CmClientConfig, CmDiscovery, CmEndpoint,
                CmTransport, DiscoveryCandidate, DiscoveryConnectPolicy,
            };

            let endpoint = CmEndpoint::new("127.0.0.1", 1, CmTransport::Tcp).unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AnonymousSessionProvider::new(
                    channel,
                    CmClientConfig::default(),
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    1,
                    16,
                )
                .unwrap(),
            );
            // The provider is kept so the test can call the trait's own pump after the engine takes a handle.
            let engine_provider: Arc<dyn SessionProvider> = provider.clone();
            let engine = ContentEngine::new(
                ContentEngineOptions::default().with_session_provider(engine_provider),
            )
            .unwrap();
            engine.start().unwrap();
            let session = engine.session();

            let metrics = session.metrics().unwrap();
            assert_eq!(metrics.state, SessionState::Disconnected);
            let counters = metrics.counters.expect("idle client reports counters");
            assert_eq!(counters.sent_payload_bytes, 0);
            assert_eq!(counters.received_bytes, 0);
            assert_eq!(counters.completed_envelopes, 0);
            assert_eq!(counters.decoded_emsgs, 0);
            // The built-in TCP adapter reports adapter-level byte counters, so an idle channel
            // reports `Some(0)` rather than `None`.
            assert_eq!(counters.channel_bytes_received, Some(0));
            assert_eq!(counters.last_failure_stage, None);
            // A provider with no data plane to keep alive uses the trait's own pump, which reports an idle
            // link rather than an unsupported operation: a host that drains every session needs no special
            // case for this one. The engine still gates maintenance by the capability the provider
            // advertises, so through the engine an anonymous session reports it as unsupported.
            assert!(matches!(provider.pump().await, Ok(SessionPump::Idle)));
            assert!(session.pump().await.is_err());
            assert!(metrics.has_counters());

            let rendered = format!("{metrics:?}");
            for forbidden in ["password", "token", "secret", "refresh", "http"] {
                assert!(
                    !rendered.to_lowercase().contains(forbidden),
                    "metrics must not leak {forbidden}: {rendered}"
                );
            }
        });
    }

    #[test]
    fn injected_workshop_exposes_details_search_and_interactions() {
        runtime().block_on(async {
            let engine = ContentEngine::new(
                ContentEngineOptions::default().with_workshop_provider(Arc::new(
                    SyntheticWorkshopProvider::new(workshop_value(AppId::new(1))),
                )),
            )
            .unwrap();
            let descriptor = engine
                .capabilities()
                .get(Capability::WorkshopControlPlane)
                .unwrap()
                .clone();
            assert!(descriptor.available);
            assert_eq!(descriptor.maturity, Maturity::Preview);

            let workshop = engine.workshop();
            assert!(workshop
                .capabilities()
                .unwrap()
                .supports(WorkshopCapability::Search));
            let details = workshop.details(WorkshopId::new(10)).await.unwrap();
            assert_eq!(details.value.summary.id, WorkshopId::new(10));
            let search = workshop.search(WorkshopQuery::default()).await.unwrap();
            assert_eq!(search.value.items[0].id, WorkshopId::new(11));

            let request = InteractionRequest {
                item_id: WorkshopId::new(10),
                authorization: Authorization {
                    account_id: AccountId::new(7),
                },
                enabled: true,
            };
            assert!(
                workshop
                    .set_subscribed(request)
                    .await
                    .unwrap()
                    .value
                    .enabled
            );
            assert!(workshop.set_favorited(request).await.unwrap().value.enabled);
        });
    }

    /// Builds an engine whose Workshop details report `app_id` and whose only session read is the Workshop
    /// facts seam.
    fn engine_for_workshop_resolution(
        app_id: Field<AppId>,
        session: Arc<dyn SessionProvider>,
    ) -> ContentEngine {
        ContentEngine::new(
            ContentEngineOptions::default()
                .with_session_provider(session)
                .with_workshop_provider(Arc::new(SyntheticWorkshopProvider::new(app_id))),
        )
        .unwrap()
    }

    fn authenticated_workshop_facts(
        facts: WorkshopDepotFacts,
    ) -> Arc<WorkshopFactsSessionProvider> {
        Arc::new(WorkshopFactsSessionProvider {
            state: SessionState::Authenticated,
            facts,
            calls: AtomicUsize::new(0),
            gate: None,
        })
    }

    #[test]
    fn a_workshop_item_resolves_to_the_identity_the_download_family_consumes() {
        runtime().block_on(async {
            let engine = engine_for_workshop_resolution(
                workshop_value(AppId::new(431_960)),
                authenticated_workshop_facts(WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(3_687_007_859_740_550_172)),
                }),
            );
            let identity = engine
                .resolve_workshop_content(WorkshopId::new(1_513_497_429))
                .await
                .unwrap();
            // The identity is the App from details and the depot/manifest from the seam, and it is exactly
            // what the download family's request already accepts.
            assert_eq!(
                identity,
                ContentId::new(
                    AppId::new(431_960),
                    DepotId::new(431_961),
                    ManifestId::new(3_687_007_859_740_550_172),
                )
            );
        });
    }

    #[test]
    fn a_valid_workshop_identity_hint_skips_details_and_uses_authenticated_depot_facts() {
        runtime().block_on(async {
            let workshop = Arc::new(SyntheticWorkshopProvider::new(workshop_value(AppId::new(
                7,
            ))));
            let session = authenticated_workshop_facts(WorkshopDepotFacts {
                depot_id: Some(DepotId::new(431_961)),
                // A branch manifest must not displace the item manifest in the validated hint.
                manifest_id: Some(ManifestId::new(9)),
            });
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(session.clone())
                    .with_workshop_provider(workshop.clone()),
            )
            .unwrap();
            let hint = WorkshopContentIdentityHint::new(
                AppId::new(431_960),
                ManifestId::new(18_000_000_000_000_000_001),
            )
            .unwrap();

            let identity = engine
                .resolve_workshop_content_with_hint(WorkshopId::new(9_242), None, Some(hint))
                .await
                .unwrap();

            assert_eq!(
                identity,
                ContentId::new(
                    AppId::new(431_960),
                    DepotId::new(431_961),
                    ManifestId::new(18_000_000_000_000_000_001),
                )
            );
            assert_eq!(workshop.resolution_calls.load(Ordering::SeqCst), 0);
            assert_eq!(workshop.details_calls.load(Ordering::SeqCst), 0);
            assert_eq!(session.calls.load(Ordering::SeqCst), 1);
        });
    }

    #[test]
    fn invalid_workshop_identity_hints_cannot_be_constructed() {
        assert_eq!(
            WorkshopContentIdentityHint::new(AppId::new(0), ManifestId::new(9)),
            None
        );
        assert_eq!(
            WorkshopContentIdentityHint::new(AppId::new(7), ManifestId::new(0)),
            None
        );
        assert_eq!(
            WorkshopContentIdentityHint::new(
                AppId::new(u64::from(u32::MAX) + 1),
                ManifestId::new(9),
            ),
            None
        );
    }

    #[test]
    fn content_resolution_uses_the_provider_resolution_details_seam_once() {
        runtime().block_on(async {
            let workshop = Arc::new(SyntheticWorkshopProvider::new(workshop_value(AppId::new(
                431_960,
            ))));
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(authenticated_workshop_facts(WorkshopDepotFacts {
                        depot_id: Some(DepotId::new(431_961)),
                        manifest_id: Some(ManifestId::new(7)),
                    }))
                    .with_workshop_provider(workshop.clone()),
            )
            .unwrap();

            engine
                .resolve_workshop_content(WorkshopId::new(1_513_497_429))
                .await
                .unwrap();

            assert_eq!(workshop.resolution_calls.load(Ordering::SeqCst), 1);
            assert_eq!(workshop.details_calls.load(Ordering::SeqCst), 1);
        });
    }

    #[test]
    fn concurrent_workshop_resolutions_share_one_product_info_read() {
        runtime().block_on(async {
            let gate = Arc::new((tokio::sync::Notify::new(), tokio::sync::Notify::new()));
            let session = Arc::new(WorkshopFactsSessionProvider {
                state: SessionState::Authenticated,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(7)),
                },
                calls: AtomicUsize::new(0),
                gate: Some(Arc::clone(&gate)),
            });
            let engine = Arc::new(engine_for_workshop_resolution(
                workshop_value(AppId::new(431_960)),
                Arc::clone(&session) as Arc<dyn SessionProvider>,
            ));
            let first = {
                let engine = Arc::clone(&engine);
                tokio::spawn(
                    async move { engine.resolve_workshop_content(WorkshopId::new(10)).await },
                )
            };
            gate.0.notified().await;
            let second = {
                let engine = Arc::clone(&engine);
                tokio::spawn(
                    async move { engine.resolve_workshop_content(WorkshopId::new(10)).await },
                )
            };
            tokio::task::yield_now().await;
            assert_eq!(session.calls.load(Ordering::SeqCst), 1);
            gate.1.notify_one();
            assert_eq!(
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap()
            );
            assert_eq!(session.calls.load(Ordering::SeqCst), 1);

            // The same successful identity remains available for the immediate download preparation call.
            engine
                .resolve_workshop_content(WorkshopId::new(10))
                .await
                .unwrap();
            assert_eq!(session.calls.load(Ordering::SeqCst), 1);
        });
    }

    #[test]
    fn a_resolution_reads_the_manifest_the_item_itself_publishes() {
        runtime().block_on(async {
            // A real published file states its own content identity while its consumer App's product info
            // states only the depot its Workshop content installs into: the depot has no branch manifest for
            // one item, so a resolution that required one from product info could never complete.
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(authenticated_workshop_facts(WorkshopDepotFacts {
                        depot_id: Some(DepotId::new(4_243)),
                        manifest_id: None,
                    }))
                    .with_workshop_provider(Arc::new(
                        SyntheticWorkshopProvider::with_content_manifest(
                            workshop_value(AppId::new(4_242)),
                            workshop_value(ManifestId::new(18_000_000_000_000_000_001)),
                        ),
                    )),
            )
            .unwrap();
            let identity = engine
                .resolve_workshop_content(WorkshopId::new(9_242))
                .await
                .unwrap();
            assert_eq!(
                identity,
                ContentId::new(
                    AppId::new(4_242),
                    DepotId::new(4_243),
                    ManifestId::new(18_000_000_000_000_000_001),
                )
            );

            // A product-info manifest the depot also states does not displace the item's own identity: the
            // pinned reference asks its product-info read for a branch manifest only when the item stated
            // none, so a real item's own content is what a download fetches.
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(authenticated_workshop_facts(WorkshopDepotFacts {
                        depot_id: Some(DepotId::new(4_243)),
                        manifest_id: Some(ManifestId::new(7)),
                    }))
                    .with_workshop_provider(Arc::new(
                        SyntheticWorkshopProvider::with_content_manifest(
                            workshop_value(AppId::new(4_242)),
                            workshop_value(ManifestId::new(18_000_000_000_000_000_001)),
                        ),
                    )),
            )
            .unwrap();
            assert_eq!(
                engine
                    .resolve_workshop_content(WorkshopId::new(9_242))
                    .await
                    .unwrap()
                    .manifest_id,
                ManifestId::new(18_000_000_000_000_000_001)
            );
        });
    }

    #[test]
    fn a_workshop_resolution_names_the_stage_that_could_not_proceed() {
        runtime().block_on(async {
            let item = WorkshopId::new(1_513_497_429);

            // A missing fact: the App names no Workshop depot.
            let engine = engine_for_workshop_resolution(
                workshop_value(AppId::new(431_960)),
                authenticated_workshop_facts(WorkshopDepotFacts::default()),
            );
            assert_eq!(
                engine.resolve_workshop_content(item).await,
                Err(ContentResolutionError {
                    stage: ContentResolutionStage::WorkshopDepot,
                    result: None,
                    cdn: None,
                    manifest: None,
                })
            );

            // A missing fact: the depot declares no manifest for the branch. Neither failure is a zero
            // identity, which is the whole point of the stages.
            let engine = engine_for_workshop_resolution(
                workshop_value(AppId::new(431_960)),
                authenticated_workshop_facts(WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_960)),
                    manifest_id: None,
                }),
            );
            assert_eq!(
                engine
                    .resolve_workshop_content(item)
                    .await
                    .unwrap_err()
                    .stage,
                ContentResolutionStage::ManifestIdentity
            );

            // An unauthenticated session: the seam reports the state it is in.
            let engine = engine_for_workshop_resolution(
                workshop_value(AppId::new(431_960)),
                Arc::new(WorkshopFactsSessionProvider {
                    state: SessionState::Disconnected,
                    facts: WorkshopDepotFacts {
                        depot_id: Some(DepotId::new(431_960)),
                        manifest_id: Some(ManifestId::new(7)),
                    },
                    calls: AtomicUsize::new(0),
                    gate: None,
                }),
            );
            assert_eq!(
                engine
                    .resolve_workshop_content(item)
                    .await
                    .unwrap_err()
                    .stage,
                ContentResolutionStage::NotAuthenticated
            );

            // A provider that cannot read product info: the trait default reports the read as unsupported.
            let engine = engine_for_workshop_resolution(
                workshop_value(AppId::new(431_960)),
                Arc::new(StateOnlySessionProvider),
            );
            assert_eq!(
                engine
                    .resolve_workshop_content(item)
                    .await
                    .unwrap_err()
                    .stage,
                ContentResolutionStage::ProductInfo
            );

            // No session provider at all: the engine names that composition stage.
            let engine = ContentEngine::new(
                ContentEngineOptions::default().with_workshop_provider(Arc::new(
                    SyntheticWorkshopProvider::new(workshop_value(AppId::new(431_960))),
                )),
            )
            .unwrap();
            assert_eq!(
                engine
                    .resolve_workshop_content(item)
                    .await
                    .unwrap_err()
                    .stage,
                ContentResolutionStage::SessionUnavailable
            );

            // Details that name no App stop at the first stage.
            let engine = engine_for_workshop_resolution(
                Field::Unknown {
                    source: DataSource::Synthetic,
                },
                authenticated_workshop_facts(WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_960)),
                    manifest_id: Some(ManifestId::new(7)),
                }),
            );
            assert_eq!(
                engine
                    .resolve_workshop_content(item)
                    .await
                    .unwrap_err()
                    .stage,
                ContentResolutionStage::WorkshopDetails
            );

            // A closed engine refuses before it reads anything.
            let engine = engine_for_workshop_resolution(
                workshop_value(AppId::new(431_960)),
                authenticated_workshop_facts(WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_960)),
                    manifest_id: Some(ManifestId::new(7)),
                }),
            );
            engine.close().unwrap();
            assert_eq!(
                engine
                    .resolve_workshop_content(item)
                    .await
                    .unwrap_err()
                    .stage,
                ContentResolutionStage::Closed
            );
        });
    }

    #[test]
    fn retained_control_plane_facades_reject_operations_after_engine_close() {
        runtime().block_on(async {
            let session_events = EventBus::new(8).unwrap();
            let session_provider = Arc::new(SyntheticSessionProvider {
                state: Mutex::new(SessionState::Disconnected),
                logins: Mutex::new(Vec::new()),
                challenge_answers: Mutex::new(Vec::new()),
                events: session_events,
            });
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(session_provider.clone())
                    .with_workshop_provider(Arc::new(SyntheticWorkshopProvider::new(
                        workshop_value(AppId::new(1)),
                    ))),
            )
            .unwrap();
            let session = engine.session();
            let workshop = engine.workshop();

            engine.close().unwrap();

            assert!(!engine
                .capabilities()
                .is_available(Capability::SessionControlPlane));
            assert!(!engine
                .capabilities()
                .is_available(Capability::WorkshopControlPlane));
            assert_eq!(session.state(), Err(ContentError::Closed));
            assert!(matches!(session.events(), Err(ContentError::Closed)));
            assert_eq!(
                session.login(LoginRequest::Anonymous).await,
                Err(ContentError::Closed)
            );
            assert_eq!(
                session
                    .respond_to_challenge(ChallengeResponse::new("challenge", "answer").unwrap())
                    .await,
                Err(ContentError::Closed)
            );
            assert_eq!(session.logout().await, Err(ContentError::Closed));
            assert!(session_provider.logins.lock().unwrap().is_empty());
            assert_eq!(workshop.capabilities(), Err(ContentError::Closed));
            assert_eq!(
                workshop.details(WorkshopId::new(1)).await,
                Err(ContentError::Closed)
            );
            assert_eq!(
                workshop.search(WorkshopQuery::default()).await,
                Err(ContentError::Closed)
            );
            let interaction = InteractionRequest {
                item_id: WorkshopId::new(1),
                authorization: Authorization {
                    account_id: AccountId::new(1),
                },
                enabled: true,
            };
            assert_eq!(
                workshop.set_subscribed(interaction).await,
                Err(ContentError::Closed)
            );
            assert_eq!(
                workshop.set_favorited(interaction).await,
                Err(ContentError::Closed)
            );
        });
    }

    #[test]
    fn provider_close_hook_runs_once_across_cloned_engine_owners() {
        let hook = Arc::new(CountingCloseHook(AtomicUsize::new(0)));
        let engine = ContentEngine::new(
            ContentEngineOptions::default().with_provider_close_hook(hook.clone()),
        )
        .unwrap();
        let clone = engine.clone();

        let first = std::thread::spawn(move || engine.close().unwrap());
        let second = std::thread::spawn(move || clone.close().unwrap());
        first.join().unwrap();
        second.join().unwrap();

        assert_eq!(hook.0.load(Ordering::Acquire), 1);
    }

    #[test]
    fn engine_cancels_child_work_before_running_provider_close_hooks() {
        struct ObservingHook {
            task: Arc<Mutex<Option<DownloadTask>>>,
            cancelled_at_hook: Arc<Mutex<Option<bool>>>,
        }

        impl ProviderCloseHook for ObservingHook {
            fn close(&self) {
                let guard = self.task.lock().unwrap();
                let cancelled = guard.as_ref().map(DownloadTask::is_cancelled);
                *self.cancelled_at_hook.lock().unwrap() = cancelled;
            }
        }

        runtime().block_on(async {
            let slot = Arc::new(Mutex::new(None));
            let observed = Arc::new(Mutex::new(None));
            let options = ContentEngineOptions::default()
                .with_download_provider(Arc::new(BlockingDownloadProvider {
                    observed_cancel: Arc::new(AtomicBool::new(false)),
                }))
                .with_provider_close_hook(Arc::new(ObservingHook {
                    task: Arc::clone(&slot),
                    cancelled_at_hook: Arc::clone(&observed),
                }));
            let engine = ContentEngine::new(options).unwrap();
            engine.start().unwrap();
            let task = engine.downloads().start(request()).await.unwrap();
            *slot.lock().unwrap() = Some(task);

            engine.close().unwrap();

            assert_eq!(
                *observed.lock().unwrap(),
                Some(true),
                "the child task must already be cancelled when the provider close hook runs"
            );
        });
    }

    #[test]
    fn retained_facade_closes_when_last_engine_owner_is_dropped() {
        let events = EventBus::new(8).unwrap();
        let provider = Arc::new(SyntheticSessionProvider {
            state: Mutex::new(SessionState::Disconnected),
            logins: Mutex::new(Vec::new()),
            challenge_answers: Mutex::new(Vec::new()),
            events,
        });
        let engine =
            ContentEngine::new(ContentEngineOptions::default().with_session_provider(provider))
                .unwrap();
        let session = engine.session();

        drop(engine);

        assert_eq!(session.state(), Err(ContentError::Closed));
    }

    #[test]
    fn unavailable_provider_descriptors_do_not_enable_control_planes() {
        runtime().block_on(async {
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(Arc::new(UnavailableSessionProvider))
                    .with_workshop_provider(Arc::new(UnavailableWorkshopProvider)),
            )
            .unwrap();

            let capabilities = engine.capabilities();
            assert!(!capabilities.is_available(Capability::SessionControlPlane));
            assert!(!capabilities.is_available(Capability::WorkshopControlPlane));
            assert!(matches!(
                engine.session().login(LoginRequest::Anonymous).await,
                Err(ContentError::Unsupported {
                    capability: Capability::SessionControlPlane,
                    ..
                })
            ));
            assert!(matches!(
                engine.workshop().details(WorkshopId::new(1)).await,
                Err(ContentError::Workshop(WorkshopError {
                    code: WorkshopErrorCode::Unsupported,
                    ..
                }))
            ));
        });
    }

    #[test]
    fn user_vote_requires_an_open_engine_nonzero_id_and_a_supporting_session() {
        runtime().block_on(async {
            let engine = ContentEngine::new(ContentEngineOptions::default()).unwrap();
            assert!(matches!(
                engine.workshop_user_vote(1).await,
                Err(ContentError::Unsupported { .. })
            ));
            assert!(matches!(
                engine.workshop_user_vote(0).await,
                Err(ContentError::Workshop(WorkshopError {
                    code: WorkshopErrorCode::InvalidInput,
                    ..
                }))
            ));
            let legacy = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(Arc::new(StateOnlySessionProvider)),
            )
            .unwrap();
            assert!(matches!(
                legacy.workshop_user_vote(1).await,
                Err(ContentError::Workshop(WorkshopError {
                    code: WorkshopErrorCode::Unsupported,
                    ..
                }))
            ));
            engine.close().unwrap();
            assert!(engine.workshop_user_vote(1).await.is_err());
        });
    }

    #[test]
    fn a_session_backed_workshop_read_reports_the_named_local_refusal() {
        // The device reads one flat sentence for every local refusal unless the engine holds the session's
        // typed published-file seam: the session seam's own vocabulary has no word for "not authenticated
        // yet", "outside the paging bounds", or "no identity", so the adapter over it can only report one
        // unclassified refusal. A session this engine built hands over both views, and the typed one wins.
        runtime().block_on(async {
            let mut typed = ContentEngineOptions::default()
                .with_session_provider(Arc::new(StateOnlySessionProvider))
                .with_session_workshop_provider();
            typed.published_file_source = Some(Arc::new(TypedRefusingSource));
            let engine = ContentEngine::new(typed).unwrap();
            match engine.workshop().details(WorkshopId::new(1)).await {
                Err(ContentError::Workshop(error)) => {
                    assert_eq!(error.code, WorkshopErrorCode::InvalidInput);
                    assert_eq!(
                        error.summary,
                        "the session was not authenticated when the request was sent",
                        "the typed source names its own precondition"
                    );
                }
                other => panic!("expected the named refusal, got {other:?}"),
            }

            // The same read over a session that offers only the session seam still has to flatten, because
            // that vocabulary carries no cause: this is the behaviour a host-supplied session keeps.
            let adapting = ContentEngineOptions::default()
                .with_session_provider(Arc::new(StateOnlySessionProvider))
                .with_session_workshop_provider();
            let engine = ContentEngine::new(adapting).unwrap();
            match engine.workshop().details(WorkshopId::new(1)).await {
                Err(ContentError::Workshop(error)) => {
                    assert_eq!(error.summary, "the request was refused before it was sent");
                }
                other => panic!("expected the flattened refusal, got {other:?}"),
            }
        });
    }

    /// A typed published-file source whose details read is refused by one named local guard.
    ///
    /// Only the details read is exercised; the other nine methods exist because the seam is one trait, and a
    /// read this test does not make must fail loudly rather than answer.
    struct TypedRefusingSource;

    impl PublishedFileSource for TypedRefusingSource {
        fn published_file_details<'a>(
            &'a self,
            _app_id: Option<u32>,
            _published_file_ids: &'a [u64],
        ) -> BoxFuture<
            'a,
            Result<Vec<sc_protocol::ProtoPublishedFileDetails>, AccountContentProbeError>,
        > {
            Box::pin(async {
                Err(AccountContentProbeError {
                    stage: AccountContentProbeStage::PublishedFileDetails,
                    cause: AccountContentProbeCause::LocalSessionNotReady,
                    result: None,
                    product_info_pages_received: None,
                    product_info_response_pending: None,
                    product_info_diagnostics: None,
                })
            })
        }

        fn published_file_subscription_state<'a>(
            &'a self,
            _app_id: u32,
            _published_file_id: u64,
            _list_type: u32,
        ) -> BoxFuture<'a, Result<Option<bool>, AccountContentProbeError>> {
            unimplemented!("this test only reads details")
        }

        fn published_file_app_relationships<'a>(
            &'a self,
            _published_file_id: u64,
        ) -> BoxFuture<
            'a,
            Result<Vec<sc_protocol::ProtoPublishedFileAppRelationship>, AccountContentProbeError>,
        > {
            unimplemented!("this test only reads details")
        }

        fn published_file_search<'a>(
            &'a self,
            _request: sc_protocol::ProtoPublishedFileQueryFilesRequest,
        ) -> BoxFuture<
            'a,
            Result<sc_protocol::ProtoPublishedFileQueryFilesResponse, AccountContentProbeError>,
        > {
            unimplemented!("this test only reads details")
        }

        fn published_file_set_subscribed<'a>(
            &'a self,
            _published_file_id: u64,
            _subscribed: bool,
        ) -> BoxFuture<'a, Result<(), AccountContentProbeError>> {
            unimplemented!("this test only reads details")
        }

        fn published_file_set_favorited<'a>(
            &'a self,
            _published_file_id: u64,
            _favorited: bool,
        ) -> BoxFuture<'a, Result<(), AccountContentProbeError>> {
            unimplemented!("this test only reads details")
        }

        fn published_file_user_files<'a>(
            &'a self,
            _steam_id: u64,
            _app_id: u32,
            _page: u32,
            _num_per_page: u32,
            _user_files_type: sc_protocol::ProtoPublishedFileUserFilesType,
        ) -> BoxFuture<
            'a,
            Result<sc_protocol::ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>,
        > {
            unimplemented!("this test only reads details")
        }

        fn published_file_comments<'a>(
            &'a self,
            _request: sc_protocol::ProtoCommunityGetCommentThreadRequest,
        ) -> BoxFuture<
            'a,
            Result<sc_protocol::ProtoCommunityGetCommentThreadResponse, AccountContentProbeError>,
        > {
            unimplemented!("this test only reads details")
        }

        fn published_file_post_comment<'a>(
            &'a self,
            _request: sc_protocol::ProtoCommunityPostCommentToThreadRequest,
        ) -> BoxFuture<
            'a,
            Result<
                sc_protocol::ProtoCommunityPostCommentToThreadResponse,
                AccountContentProbeError,
            >,
        > {
            unimplemented!("this test only reads details")
        }

        fn published_file_can_subscribe<'a>(
            &'a self,
            _published_file_id: u64,
        ) -> BoxFuture<'a, Result<bool, AccountContentProbeError>> {
            unimplemented!("this test only reads details")
        }
    }

    #[test]
    fn engine_capabilities_distinguish_implemented_configured_and_blocked() {
        runtime().block_on(async {
            // A bare engine implements its own lifecycle and reports provider-backed control planes
            // as configured-but-unavailable rather than silently available.
            let bare = ContentEngine::new(ContentEngineOptions::default()).unwrap();
            let capabilities = bare.capabilities();
            let download = capabilities
                .get(Capability::DownloadProviderComposition)
                .expect("download composition descriptor");
            assert_eq!(download.state, CapabilityState::Configured);
            assert!(!download.available);
            let session = capabilities
                .get(Capability::SessionControlPlane)
                .expect("session descriptor");
            assert_eq!(session.state, CapabilityState::Blocked);

            // Injecting a provider turns the same capability into a configured-and-available one.
            let configured = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(Arc::new(StateOnlySessionProvider)),
            )
            .unwrap();
            let capabilities = configured.capabilities();
            let session = capabilities
                .get(Capability::SessionControlPlane)
                .expect("session descriptor");
            assert_eq!(session.state, CapabilityState::Configured);
            assert!(session.available);
            assert!(session.state.requires_host_configuration());
            assert_eq!(session.maturity, Maturity::Preview);

            for descriptor in &capabilities.capabilities {
                assert!(
                    descriptor.is_consistent(),
                    "inconsistent descriptor: {descriptor:?}"
                );
            }
        });
    }

    #[test]
    fn session_capabilities_gate_each_operation() {
        runtime().block_on(async {
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_session_provider(Arc::new(StateOnlySessionProvider)),
            )
            .unwrap();
            let session = engine.session();

            assert!(engine
                .capabilities()
                .is_available(Capability::SessionControlPlane));
            assert!(session
                .capabilities()
                .unwrap()
                .supports(SessionCapability::State));
            assert_eq!(session.state().unwrap(), SessionState::Disconnected);
            assert!(matches!(
                session.login(LoginRequest::Anonymous).await,
                Err(ContentError::Unsupported {
                    capability: Capability::SessionControlPlane,
                    ..
                })
            ));
        });
    }

    #[test]
    fn download_task_snapshot_is_coherent_monotonic_and_bounded() {
        runtime().block_on(async {
            let engine = ContentEngine::new(
                ContentEngineOptions::default()
                    .with_download_provider(Arc::new(SnapshotDownloadProvider)),
            )
            .unwrap();
            engine.start().unwrap();
            let mut task = engine.downloads().start(request()).await.unwrap();

            let initial = task.snapshot().unwrap();
            assert_eq!(initial.revision, 0);
            assert_eq!(initial.state, sc_types::TaskState::Queued);
            assert!(!initial.first_content_received);

            tokio::time::sleep(Duration::from_millis(20)).await;
            let visible = task.snapshot().unwrap();
            assert!(visible.revision > initial.revision);
            assert_eq!(visible.state, sc_types::TaskState::Downloading);
            assert_eq!(visible.progress.network_bytes, 96);
            assert_eq!(visible.progress.decoded_bytes, 100);
            assert_eq!(visible.progress.written_bytes, 100);
            assert_eq!(visible.progress.committed_bytes, 100);
            assert_eq!(visible.network_bytes_per_second, 640);
            assert!(visible.first_content_received);
            assert_eq!(task.snapshot().unwrap().revision, visible.revision);

            while task.next_event().await.unwrap().is_some() {}
            let completed = task.snapshot().unwrap();
            assert_eq!(completed.state, sc_types::TaskState::Completed);
            assert!(completed.revision > visible.revision);
            assert!(completed.first_content_received);
        });
    }

    #[test]
    fn download_manager_composes_provider_events_and_result() {
        runtime().block_on(async {
            let options = ContentEngineOptions::default()
                .with_download_provider(Arc::new(SuccessfulDownloadProvider));
            let engine = ContentEngine::new(options).unwrap();
            engine.start().unwrap();
            assert!(engine
                .capabilities()
                .is_available(Capability::DownloadProviderComposition));
            let mut task = engine.downloads().start(request()).await.unwrap();
            let mut events = Vec::new();
            while let Some(event) = task.next_event().await.unwrap() {
                events.push(event);
            }
            // A lifecycle the host can drive from events alone: one creation, one terminal event, and it is the
            // last thing the run publishes. Duplicates here are what made a host run its completion step twice.
            let terminals = [
                TaskEvent::Completed,
                TaskEvent::Failed {
                    error: SdkError::new(ErrorCode::InternalError, "unused"),
                },
                TaskEvent::Cancelled,
                TaskEvent::Paused,
            ];
            let created = events
                .iter()
                .filter(|event| matches!(event, TaskEvent::TaskCreated { .. }))
                .count();
            let terminal = events
                .iter()
                .filter(|event| terminals.iter().any(|candidate| candidate == *event))
                .count();
            assert_eq!(created, 1, "events: {events:?}");
            assert_eq!(terminal, 1, "events: {events:?}");
            assert!(matches!(
                events.first(),
                Some(TaskEvent::TaskCreated { .. })
            ));
            assert_eq!(events.last(), Some(&TaskEvent::Completed));
            assert_eq!(task.wait().await.unwrap().committed_bytes, 12);
        });
    }

    /// Reports the one outcome a provider can answer that a paused flag used to erase: a cancelled run.
    struct CancelledDownloadProvider;

    impl DownloadProvider for CancelledDownloadProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                events
                    .publish(TaskEvent::PhaseChanged {
                        state: sc_types::TaskState::Cancelled,
                    })
                    .map_err(|_| SdkError::new(ErrorCode::InternalError, "event bus closed"))?;
                Ok(DownloadResult {
                    committed_bytes: 7,
                    outcome: DownloadOutcome::Cancelled,
                })
            })
        }
    }

    #[test]
    fn a_provider_that_reports_a_cancelled_run_publishes_a_cancelled_terminal() {
        runtime().block_on(async {
            let options = ContentEngineOptions::default()
                .with_download_provider(Arc::new(CancelledDownloadProvider));
            let engine = ContentEngine::new(options).unwrap();
            engine.start().unwrap();
            let mut task = engine.downloads().start(request()).await.unwrap();
            let mut events = Vec::new();
            while let Some(event) = task.next_event().await.unwrap() {
                events.push(event);
            }
            // A cancelled download must never be reported as a completed one: the run's own outcome decides the
            // terminal event, and the durable bytes it stopped at are still reported.
            assert!(
                !events.contains(&TaskEvent::Completed),
                "events: {events:?}"
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(event, TaskEvent::Cancelled))
                    .count(),
                1,
                "events: {events:?}"
            );
            let result = task.wait().await.unwrap();
            assert_eq!(result.committed_bytes, 7);
            assert_eq!(result.outcome, DownloadOutcome::Cancelled);
            assert!(!result.paused());
        });
    }

    #[test]
    fn stream_manager_composes_read_at_and_close() {
        runtime().block_on(async {
            let options = ContentEngineOptions::default()
                .with_stream_provider(Arc::new(MemoryStreamProvider));
            let engine = ContentEngine::new(options).unwrap();
            engine.start().unwrap();
            let stream = engine
                .streams()
                .open(StreamRequest {
                    content: request().content,
                })
                .await
                .unwrap();
            let mut destination = [0_u8; 3];
            assert_eq!(stream.read_at(1, &mut destination).await.unwrap(), 3);
            assert_eq!(&destination, b"ell");
            assert!(stream.close());
            assert!(!stream.close());
            assert_eq!(
                stream.read_at(0, &mut destination).await,
                Err(ContentError::Closed)
            );
        });
    }

    struct SlowPauseObservingProvider;

    impl DownloadProvider for SlowPauseObservingProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                let _ = events.publish(TaskEvent::NetworkProgress { network_bytes: 1 });
                tokio::time::sleep(Duration::from_millis(120)).await;
                Ok(DownloadResult {
                    committed_bytes: 1,
                    outcome: DownloadOutcome::Completed,
                })
            })
        }
    }

    #[test]
    fn resume_before_pause_settlement_disarms_the_abort_grace_watchdog() {
        runtime().block_on(async {
            let control = TaskControl::default();
            let mut options = ContentEngineOptions::default()
                .with_download_provider(Arc::new(SlowPauseObservingProvider));
            options.download_terminal_policy =
                DownloadTerminalPolicy::new(Duration::from_secs(1), Duration::from_millis(40))
                    .unwrap();
            let engine = ContentEngine::new(options).unwrap();
            engine.start().unwrap();
            let task = engine
                .downloads()
                .start(request().with_control(control.clone()))
                .await
                .unwrap();

            tokio::time::sleep(Duration::from_millis(10)).await;
            control.pause();
            // The manager samples cooperative pause every 25 ms. Keep it asserted long enough to be observed,
            // then resume before the provider reaches a durable pause boundary or the grace period expires.
            tokio::time::sleep(Duration::from_millis(30)).await;
            control.clear_pause();

            let result = task.wait().await.unwrap();
            assert_eq!(result.outcome, DownloadOutcome::Completed);
        });
    }

    #[test]
    fn download_handle_cancellation_reaches_provider() {
        runtime().block_on(async {
            let observed_cancel = Arc::new(AtomicBool::new(false));
            let options = ContentEngineOptions::default().with_download_provider(Arc::new(
                BlockingDownloadProvider {
                    observed_cancel: Arc::clone(&observed_cancel),
                },
            ));
            let engine = ContentEngine::new(options).unwrap();
            engine.start().unwrap();
            let task = engine.downloads().start(request()).await.unwrap();
            assert!(task.cancel());
            assert!(!task.cancel());
            let result = task.wait().await;
            assert_eq!(result, Err(ContentError::Cancelled));
            assert!(observed_cancel.load(Ordering::Acquire));
        });
    }

    #[test]
    fn engine_close_cancels_child_task() {
        runtime().block_on(async {
            let observed_cancel = Arc::new(AtomicBool::new(false));
            let options = ContentEngineOptions::default().with_download_provider(Arc::new(
                BlockingDownloadProvider {
                    observed_cancel: Arc::clone(&observed_cancel),
                },
            ));
            let engine = ContentEngine::new(options).unwrap();
            engine.start().unwrap();
            let task = engine.downloads().start(request()).await.unwrap();
            engine.close().unwrap();
            assert!(task.is_cancelled());
            tokio::time::timeout(Duration::from_secs(1), task.wait())
                .await
                .unwrap()
                .unwrap_err();
            assert!(observed_cancel.load(Ordering::Acquire));
        });
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn progress_type_remains_available_at_high_level_boundary() {
        let progress = TaskProgress::new(Some(10));
        assert_eq!(progress.decoded_fraction(), Some((0, 10)));
    }

    #[test]
    fn application_contract_has_stable_names_and_redacts_challenge_answers() {
        let command = ApplicationCommand::RespondToChallenge(
            ChallengeResponse::new("challenge-1", "secret-answer").unwrap(),
        );
        assert_eq!(APPLICATION_API_VERSION, 1);
        assert_eq!(command.name(), "session.respond_to_challenge");
        let debug = format!("{command:?}");
        assert!(!debug.contains("secret-answer"));
        assert!(debug.contains("[REDACTED]"));

        let event = ApplicationEvent::CacheChanged {
            used_bytes: 10,
            limit_bytes: 20,
        };
        assert_eq!(event.family(), "cache");
    }

    #[test]
    fn platform_port_report_distinguishes_core_ports_from_product_adapters() {
        let report = PlatformPortReport::new(vec![
            PlatformPort::StorageRoot,
            PlatformPort::TrustRoots,
            PlatformPort::StorageRoot,
            PlatformPort::PlaybackOutput,
        ]);
        assert_eq!(report.configured().len(), 3);
        assert!(report.is_configured(PlatformPort::PlaybackOutput));
        assert!(!PlatformPort::PlaybackOutput.required_by_core());
        assert_eq!(
            report.missing_required(),
            vec![
                PlatformPort::SecureStore,
                PlatformPort::DeviceIdentity,
                PlatformPort::NetworkMonitor,
            ]
        );
    }

    #[test]
    fn engine_rejects_incomplete_required_platform_ports_before_start() {
        let result = ContentEngine::new(
            ContentEngineOptions::default()
                .with_platform_ports(PlatformPortReport::new(vec![PlatformPort::StorageRoot])),
        );
        assert!(
            matches!(result, Err(ContentError::Sdk(error)) if error.code == ErrorCode::InvalidInput)
        );
    }

    fn fully_configured_ports() -> PlatformPortReport {
        PlatformPortReport::new(vec![
            PlatformPort::SecureStore,
            PlatformPort::DeviceIdentity,
            PlatformPort::NetworkMonitor,
            PlatformPort::StorageRoot,
        ])
    }

    #[test]
    fn a_declared_port_without_its_material_is_rejected() {
        // The trust_roots port is a promise; declaring it without the bundle is a wiring lie.
        let declared_only = fully_configured_ports().with_proxy_policy(HostProxyPolicy::Direct);
        let mut ports = declared_only.clone();
        let mut configured = ports.configured().to_vec();
        configured.push(PlatformPort::TrustRoots);
        ports = PlatformPortReport::new(configured);

        let result = ContentEngine::new(ContentEngineOptions::default().with_platform_ports(ports));
        let error = match result {
            Ok(_) => panic!("a declared but unbacked trust port must be rejected"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("trust_roots"),
            "the rejection must name the port: {error}"
        );

        // Supplying validated material makes the same wiring acceptable and inspectable.
        let roots = HostTrustRoots::from_der([vec![7_u8; 48]]).unwrap();
        let ports = fully_configured_ports()
            .with_trust_roots(roots)
            .with_proxy_policy(HostProxyPolicy::Direct);
        let engine =
            ContentEngine::new(ContentEngineOptions::default().with_platform_ports(ports.clone()))
                .unwrap();
        let reported = engine.platform_ports().expect("ports are reported");
        assert_eq!(reported.trust_roots().map(HostTrustRoots::len), Some(1));
        assert!(reported.is_configured(PlatformPort::TrustRoots));
        assert_eq!(reported.proxy_policy(), Some(HostProxyPolicy::Direct));
        assert!(reported.unsupported_reason().is_none());
    }

    #[test]
    fn a_required_proxy_is_refused_instead_of_connecting_directly() {
        // Silently ignoring the policy would send traffic outside the host's network boundary.
        let ports = fully_configured_ports()
            .with_trust_roots(HostTrustRoots::from_der([vec![3_u8; 32]]).unwrap())
            .with_proxy_policy(HostProxyPolicy::ProxyRequired);
        let error =
            match ContentEngine::new(ContentEngineOptions::default().with_platform_ports(ports)) {
                Ok(_) => panic!("a required proxy must not be silently ignored"),
                Err(error) => error,
            };
        assert!(
            error.to_string().contains("proxy"),
            "the rejection must name the proxy requirement: {error}"
        );
        assert!(matches!(
            error,
            ContentError::Sdk(ref sdk) if sdk.code == ErrorCode::InvalidInput
        ));
    }

    #[test]
    fn rust_owned_anonymous_session_composes_through_the_high_level_engine() {
        runtime().block_on(async {
            use sc_protocol::{
                decode_message, decode_tcp_envelope, encode_protobuf_message_with_header,
                encode_tcp_envelope, message_ids, AsyncTcpChannel, AsyncTcpChannelConfig,
                CmClientConfig, CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate,
                DiscoveryConnectPolicy, EMsg, LegacyHeaderKind, MessageHeader,
                ProtoClientLogonResponse, ProtoHeaderFields, ProtoMessage, WireJobId,
            };
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            let config = CmClientConfig::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                        .unwrap();
                let MessageHeader::Protobuf { .. } = request.header else {
                    panic!("expected protobuf hello request")
                };
                assert_eq!(request.emsg.value(), message_ids::CLIENT_HELLO);

                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, config.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, config.message_limits)
                        .unwrap();
                let MessageHeader::Protobuf { fields, .. } = request.header else {
                    panic!("expected protobuf logon request")
                };
                assert_eq!(request.emsg.value(), message_ids::CLIENT_LOGON);

                let body = ProtoClientLogonResponse {
                    eresult: Some(1),
                    heartbeat_seconds: Some(30),
                    cell_id: Some(7),
                    ..ProtoClientLogonResponse::default()
                }
                .encode(config.proto_limits)
                .unwrap();
                let response = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                    &ProtoHeaderFields {
                        target_job: fields.source_job,
                        source_job: WireJobId::new(99),
                        ..ProtoHeaderFields::default()
                    },
                    &body,
                    config.message_limits,
                )
                .unwrap();
                let response = encode_tcp_envelope(&response, config.envelope_limits).unwrap();
                stream.write_all(&response).await.unwrap();
                let mut remainder = [0_u8; 8];
                let _ = stream.read(&mut remainder).await;
            });

            let endpoint =
                CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp)
                    .unwrap();
            let discovery =
                CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint, 0)], 3).unwrap();
            let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
            let provider = Arc::new(
                AnonymousSessionProvider::new(
                    channel,
                    config,
                    discovery,
                    DiscoveryConnectPolicy::default(),
                    1,
                    16,
                )
                .unwrap(),
            );
            let engine = ContentEngine::new(
                ContentEngineOptions::default().with_session_provider(provider.clone()),
            )
            .unwrap();
            engine.start().unwrap();
            let session = engine.session();
            let mut events = session.events().unwrap();
            session.login(LoginRequest::Anonymous).await.unwrap();
            assert_eq!(session.state().unwrap(), ConnectionState::Authenticated);

            let mut states = Vec::new();
            while states.last() != Some(&ConnectionState::Authenticated) {
                if let SessionEvent::StateChanged(state) = events.recv().await.unwrap() {
                    states.push(state);
                }
            }
            assert_eq!(
                states,
                vec![
                    ConnectionState::Connecting,
                    ConnectionState::Connected,
                    ConnectionState::Authenticating,
                    ConnectionState::Authenticated,
                ]
            );

            session.logout().await.unwrap();
            assert_eq!(session.state().unwrap(), ConnectionState::Disconnected);
            server.await.unwrap();
        });
    }
}
