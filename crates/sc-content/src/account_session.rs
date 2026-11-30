use crate::chunk_download::{ChunkDownloadLimits, ExpectedChunk};
use crate::product_info::{read_product_info, ProductInfoError};
use crate::{
    AutoReconnectPolicy, BoxFuture, LoginRequest, ReconnectOutcome, SessionCapability,
    SessionCapabilityDescriptor, SessionCapabilityReport, SessionMaintenance, SessionProvider,
    SessionPump, SteamGuardChoice,
};
use sc_protocol::{
    encrypt_password, AsyncCmChannel, AsyncCmClient, AsyncCmClientError, AsyncCmDiscoveryError,
    AsyncHeartbeatDecision, AsyncTcpChannelError, AsyncTcpLinkError, AuthSessionGuardType,
    AuthTokenPlatformType, AuthenticationDeviceDetails, BeginAuthSessionViaCredentialsRequest,
    CmClientConfig, CmClientCounters, CmDiscovery, DiscoveryConnectPolicy, DiscoveryFailure,
    PicsProductInfoDiagnostics, PollAuthSessionStatusRequest,
    ProtoCommunityGetCommentThreadRequest, ProtoCommunityGetCommentThreadResponse,
    ProtoCommunityPostCommentToThreadRequest, ProtoCommunityPostCommentToThreadResponse,
    ProtoPlayerGetOwnedGamesRequest, ProtoPlayerGetOwnedGamesResponse, ProtoPlayerLinkDetails,
    ProtoPublishedFileAppRelationship, ProtoPublishedFileAppRelationshipsRequest,
    ProtoPublishedFileDetails,
    ProtoPublishedFileGetDetailsRequest as PublishedFileGetDetailsRequest,
    ProtoPublishedFileGetUserFilesRequest as PublishedFileGetUserFilesRequest,
    ProtoPublishedFileGetUserFilesResponse,
    ProtoPublishedFileQueryFilesRequest as PublishedFileQueryFilesRequest,
    ProtoPublishedFileQueryFilesResponse, ProtoPublishedFileSubscriptionListRequest,
    ProtoPublishedFileUserFilesType as PublishedFileUserFilesType, ProtoSecretString,
    PublishedFileResultFields, SessionPersistence, QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
};
use sc_runtime::{EventBus, EventBusError, EventReceiver};
use sc_session::{
    AuthenticationChallenge, AuthenticationFailureCause, AuthenticationFailureStage,
    ConnectionState, ReconnectFailureCause, SecretText, ServiceCapability, SessionError,
    SessionEvent,
};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex as AsyncMutex;

/// Host-owned password source. The account name is a login intent, while the password is obtained
/// only inside the provider operation and is never included in a stable application command.
pub trait AccountPasswordProvider: Send + Sync {
    fn password<'a>(
        &'a self,
        account_name: &'a str,
    ) -> BoxFuture<'a, Result<SecretText, SessionError>>;
}

/// A host-owned in-memory password source for controlled local runs and tests.
///
/// It is deliberately not a persistence mechanism. Production hosts should implement
/// [`AccountPasswordProvider`] by reading from their secure credential UI/store at login time.
#[derive(Clone)]
pub struct InMemoryAccountPasswordProvider {
    password: SecretText,
}

/// Construction-time account session settings that are safe to keep alongside the provider.
#[derive(Clone, Debug)]
pub struct AccountSessionConfig {
    pub protocol_version: u32,
    pub event_capacity: usize,
    pub machine_id: Option<Vec<u8>>,
    pub cell_id: Option<u32>,
    /// Host-chosen heartbeat policy. When set it overrides the interval Steam suggests in the logon
    /// response, so a host with its own liveness policy is not forced to accept the remote value.
    pub heartbeat_policy: Option<sc_protocol::AsyncHeartbeatPolicy>,
}

/// Receive rounds the empty-request probe may consume before reporting a capped, weaker negative.
const PICS_EMPTY_REQUEST_MAX_ROUNDS: u32 = 16;

/// Access-token logon attempts one restore or reconnect may spend on separate CM candidates.
///
/// A candidate that accepts the connection and then drops it is worth another endpoint, which is what the
/// reference does by reconnecting; a longer walk than this would turn one restore into a scan of the whole
/// directory for what is usually a single unhealthy candidate.
// Match the platform's bounded candidate window: a fourth distinct CM must not be silently excluded when
// earlier candidates close token logon or answer TryAnotherCM.
const MAX_TOKEN_LOGON_ATTEMPTS: u32 = 4;

/// The result of sending a PICS ProductInfo request with an empty body.
///
/// This is a diagnostics-only probe. An empty request carries no app or package identity, so a reply
/// cannot be content; it exists purely to test whether the EMsg is served to this session at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PicsEmptyRequestProbe {
    /// True when the request payload reached the link.
    pub send_completed: bool,
    /// Typed cause when the single bounded receive failed.
    pub cause: Option<AccountContentProbeCause>,
    pub result: Option<i32>,
    /// Messages returned by the bounded receives.
    pub messages: u32,
    /// Messages that neither completed this request nor carried a ProductInfo response.
    pub other_messages: u32,
    /// How many messages completed this request's own Job.
    pub correlated_completions: u32,
    /// The response EMsg when this request's Job was answered.
    pub response_emsg: Option<u32>,
    /// Receive rounds consumed before the probe reached a terminal outcome.
    pub rounds: u32,
    /// True when the probe stopped because the round cap was reached instead of a timeout or an
    /// answer. A capped run is a weaker negative than a timed-out one, and must be read as such.
    pub round_cap_reached: bool,
    /// `ClientLoggedOff` messages the connection delivered during the probe.
    pub logged_off_seen: u64,
    /// Shape fingerprints of unmodelled messages delivered during the probe, so an answer under an
    /// unexpected EMsg is visible rather than counted only as "other". Cumulative for the connection.
    pub unknown_shapes: [sc_protocol::UnknownMessageShape; 4],
    pub unknown_shape_count: u8,
    /// Whether this client's own request completed with any typed body.
    pub request_completed: bool,
    /// ProductInfo responses delivered during the probe.
    pub product_info_responses_seen: u64,
    pub counters: CmClientCounters,
    /// True when the link still reported itself connected afterwards.
    pub link_alive_after: bool,
}

/// One round of a session-liveness probe: a control request on an established session.
///
/// The probe deliberately never sends a ProductInfo request, so it can tell whether a connection
/// dies on its own after logon instead of being killed by the request under investigation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionLivenessRound {
    /// Milliseconds since the probe started.
    pub elapsed_ms: u64,
    /// Whether the link still reported itself connected before the round.
    pub connected: bool,
    pub succeeded: bool,
    pub cause: Option<AccountContentProbeCause>,
    /// The numeric EResult when the failure carried one, such as a server-side logoff.
    pub result: Option<i32>,
    pub counters: CmClientCounters,
    /// ProductInfo responses delivered so far, which must stay zero for this probe.
    pub product_info_responses_seen: u64,
    /// `ClientLoggedOff` messages delivered so far.
    pub logged_off_seen: u64,
    /// The EResult of the first `ClientLoggedOff`, when Steam ended the session.
    pub logged_off_result: Option<i32>,
    pub top_emsgs: [(u32, u32); 8],
    pub top_emsg_count: u8,
    /// Shape fingerprints of unmodelled messages delivered so far.
    pub unknown_shapes: [sc_protocol::UnknownMessageShape; 4],
    pub unknown_shape_count: u8,
}

/// The result of a bounded session-liveness probe.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLivenessReport {
    pub app_id: u32,
    pub rounds: Vec<SessionLivenessRound>,
    /// Session state after the probe.
    pub final_state: ConnectionState,
    /// Whether the probe stopped early because a round failed.
    pub stopped_early: bool,
}

/// Redacted PICS metadata returned by one authenticated App probe.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountAppContentProbe {
    pub app_id: u32,
    pub app_token_granted: bool,
    pub app_denied: bool,
    pub app_access_token_count: u32,
    pub app_matching_entry_count: u32,
    pub app_nonzero_token_count: u32,
    pub app_denied_count: u32,
    pub product_app_count: u32,
    pub unknown_app_count: u32,
    pub response_pending: bool,
    pub app_change_number: Option<u32>,
    pub app_missing_access: Option<bool>,
    pub app_buffer_bytes: u64,
    pub app_size: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountContentProbeStage {
    /// The account's license list, which names the packages a depot identity is resolved through.
    Licenses,
    PicsAccessToken,
    PicsProductInfo,
    /// The published-file service, which is where Workshop item details and searches live.
    PublishedFileDetails,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountContentProbeCause {
    /// Provider does not implement the requested optional semantic.
    Unsupported,
    RemoteResult,
    PicsTokenDenied,
    PicsTokenMissing,
    RemoteClosed,
    ReadTimeout,
    TransportIo,
    TransportOther,
    Steam3Envelope,
    Steam3Message,
    Steam3Ciphertext,
    Steam3Padding,
    Steam3Hmac,
    Steam3Handshake,
    Steam3UnexpectedMessage,
    Steam3InvalidResult,
    Steam3Allocation,
    CmEnvelope,
    CmMessage,
    CmTypedMessage,
    CmRoute,
    UnexpectedResponse,
    Protocol,
    InvalidInput,
    /// This process refused the call because its session is not authenticated yet.
    LocalSessionNotReady,
    /// This process refused the call because the paging window it named is outside the accepted bounds.
    LocalBoundsRejected,
    /// This process refused the call because the identity it named (an account, or an App) is absent.
    LocalIdentityMissing,
    /// This process refused a user-files read because it named no account or no page size.
    LocalUserFilesRequestRefused,
    /// A client error this mapping does not name: the refusal is local, but which one it was is not.
    ///
    /// Distinct from [`Self::Protocol`] so a reading can tell "a guard this release knows" from "an error this
    /// release forgets to classify", which is the difference between a settled diagnosis and an open one.
    UnenumeratedClientRefusal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountContentProbeError {
    pub stage: AccountContentProbeStage,
    pub cause: AccountContentProbeCause,
    pub result: Option<i32>,
    pub product_info_pages_received: Option<u32>,
    pub product_info_response_pending: Option<bool>,
    pub product_info_diagnostics: Option<Box<PicsProductInfoDiagnostics>>,
}

impl fmt::Display for AccountContentProbeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "content probe failed during {:?} cause={:?} (result={:?}, product_info_pages_received={:?}, product_info_response_pending={:?}, product_info_diagnostics={:?})",
            self.stage,
            self.cause,
            self.result,
            self.product_info_pages_received,
            self.product_info_response_pending,
            self.product_info_diagnostics,
        )
    }
}

impl std::error::Error for AccountContentProbeError {}

impl InMemoryAccountPasswordProvider {
    pub fn new(password: SecretText) -> Self {
        Self { password }
    }
}

impl fmt::Debug for InMemoryAccountPasswordProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InMemoryAccountPasswordProvider")
            .field("password", &"[REDACTED]")
            .finish()
    }
}

impl AccountPasswordProvider for InMemoryAccountPasswordProvider {
    fn password<'a>(
        &'a self,
        _account_name: &'a str,
    ) -> BoxFuture<'a, Result<SecretText, SessionError>> {
        Box::pin(async move { Ok(self.password.clone()) })
    }
}

#[derive(Debug)]
pub enum AccountSessionProviderError {
    Client(AsyncCmClientError),
    EventBus,
    InvalidConfig,
}

impl fmt::Display for AccountSessionProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Client(error) => error.fmt(formatter),
            Self::EventBus => formatter.write_str("account session event bus configuration failed"),
            Self::InvalidConfig => formatter.write_str("account session configuration is invalid"),
        }
    }
}

impl std::error::Error for AccountSessionProviderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Client(error) => Some(error),
            Self::EventBus | Self::InvalidConfig => None,
        }
    }
}

#[derive(Clone, Debug)]
struct PendingAuthentication {
    account_name: String,
    client_id: u64,
    request_id: Vec<u8>,
    steamid: u64,
    challenge_id: String,
    /// The confirmation currently selected, which is what a submitted code is validated as.
    code_type: AuthSessionGuardType,
    /// Every confirmation the service said this account may use, so a host can select another one.
    allowed: Vec<SteamGuardChoice>,
    interval: Duration,
}

/// Rust-owned account authentication through Steam's modern Authentication service.
///
/// Passwords and issued tokens stay in bounded in-memory operations. Refresh-token persistence is
/// intentionally not claimed here; a future host secure-store adapter must be injected before
/// restore/revoke is enabled.
pub struct AccountSessionProvider<C: AsyncCmChannel, P: ?Sized> {
    client: AsyncMutex<AsyncCmClient<C>>,
    discovery: AsyncMutex<CmDiscovery>,
    connect_policy: DiscoveryConnectPolicy,
    protocol_version: u32,
    started_at: Instant,
    machine_id: Option<Vec<u8>>,
    cell_id: Option<u32>,
    state: RwLock<ConnectionState>,
    events: EventBus<SessionEvent>,
    operation: AsyncMutex<()>,
    pending: AsyncMutex<Option<PendingAuthentication>>,
    password_provider: Arc<P>,
    /// An in-memory restorable session. It is never written to durable storage; a host secure store
    /// is a separate adapter, and `SecretText` zeroizes its bytes when the value is dropped.
    session_token: AsyncMutex<Option<RestorableSession>>,
    /// Host-chosen heartbeat policy, applied after every successful logon.
    heartbeat_policy: Option<sc_protocol::AsyncHeartbeatPolicy>,
    /// What Steam reported about the signed-in account, cleared when the session ends.
    identity: AsyncMutex<Option<AccountIdentity>>,
    /// The client's own progress record for the last unified-service request, shared rather than copied.
    service_wait: Arc<std::sync::Mutex<ServiceWaitRecord>>,
    /// Which operation currently holds the session's operation lock, if any.
    operation_holder: Arc<std::sync::Mutex<Option<(&'static str, Instant)>>>,
    /// The redacted word naming why the last content resolution used the unfiltered content-server list.
    ///
    /// The candidate filter is a preference, not a gate, so a directory it excludes entirely is still
    /// resolved; this records which rule emptied the eligible set so a reading taken after the resolution can
    /// tell that fallback from one where the filter kept records. It is a plain mutex for the same reason the
    /// service-progress record is: a host reads it without taking the client's own lock.
    content_filter_fallback: std::sync::Mutex<Option<&'static str>>,
    /// The host's CDN proxy, when it declared one. The operational resolution's manifest fetch uses the same
    /// route as the chunk and stream fetches, so a network that blocks the CDN edges directly reaches the
    /// manifest through the host's own bridge instead of failing on a direct connection.
    cdn_proxy: Option<(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
    /// Operational manifest/chunk/range TLS and idle transport authority for this session plane.
    cdn_transport: Option<Arc<sc_cdn::HttpTransportContext>>,
    /// Small memory-only startup material cache, fenced whenever the authenticated generation changes.
    startup_cache: std::sync::Mutex<StartupCache>,
    /// Durable manifest bytes rooted in application-private storage by the composition root.
    ///
    /// The cache stores only CDN response bytes. Depot keys, request codes, tokens, and candidate material remain
    /// in memory and never cross this seam.
    manifest_cache: Option<sc_storage::ContentCache>,
    operational_policy: crate::ContentOperationalPolicy,
}

/// A content-server directory is shared download infrastructure, not one item's authorization.
/// Keep a recently successful reading on the click-to-first-byte fast path; candidate exhaustion still
/// clears it synchronously through `invalidate_startup_content` before the task's one recovery attempt.
#[cfg(test)]
const CONTENT_DIRECTORY_FRESH_TTL: Duration = Duration::from_secs(5 * 60);
/// An older directory is only a network-error fallback. A successful live refresh always replaces it,
/// while a directory older than this is never used.
#[cfg(test)]
const CONTENT_DIRECTORY_STALE_TTL: Duration = Duration::from_secs(30 * 60);
const CDN_TOKEN_EXPIRY_MARGIN_SECS: u64 = 30;
/// Resolve enough authorization eagerly for the preferred CDN and its immediate failover only.
///
/// One entry is one distinct token host, not one directory record: every eligible record sharing either host
/// remains in the candidate set without causing another authorization RPC.
#[cfg(test)]
const EAGER_CDN_AUTHORIZATION_HOST_LIMIT: usize = 2;
#[cfg(test)]
const STARTUP_CACHE_MAX_ENTRIES: usize = 32;
fn enforce_manifest_cache_budget(
    cache: &sc_storage::ContentCache,
    policy: &crate::ContentOperationalPolicy,
) -> bool {
    cache
        .evict_to_budget(
            policy.manifest_cache_bytes,
            sc_storage::ContentCacheLimits {
                max_entries: policy.manifest_cache_scan_entries,
            },
        )
        .is_ok()
}

#[derive(Default)]
struct StartupCache {
    authenticated: bool,
    content_generation: u64,
    workshop_facts: HashMap<(u32, String), TimedValue<crate::WorkshopDepotFacts>>,
    content_servers: Option<TimedValue<Vec<sc_protocol::ProtoContentServerInfo>>>,
    depot_keys: HashMap<(u32, u32), [u8; 32]>,
    cdn_tokens: HashMap<(u32, u32, String), ExpiringToken>,
}

struct TimedValue<T> {
    value: T,
    stored_at: Instant,
}

struct ExpiringToken {
    token: ProtoSecretString,
    expires_at_epoch_seconds: u64,
}

impl ExpiringToken {
    fn is_usable_at(&self, now_epoch_seconds: u64) -> bool {
        now_epoch_seconds.saturating_add(CDN_TOKEN_EXPIRY_MARGIN_SECS)
            < self.expires_at_epoch_seconds
    }
}

impl StartupCache {
    fn session_transition(&mut self, state: ConnectionState) {
        let authenticated = state == ConnectionState::Authenticated;
        if self.authenticated != authenticated {
            self.content_generation = self.content_generation.wrapping_add(1);
            self.clear();
            self.authenticated = authenticated;
        }
    }

    fn belongs_to_content_generation(&self, generation: u64) -> bool {
        self.authenticated && self.content_generation == generation
    }

    fn clear(&mut self) {
        self.workshop_facts.clear();
        self.content_servers = None;
        self.depot_keys.clear();
        self.cdn_tokens.clear();
    }

    fn prune_to_bound<K: Eq + std::hash::Hash, V>(map: &mut HashMap<K, V>, max_entries: usize) {
        if map.len() >= max_entries {
            map.clear();
        }
    }
}

/// Returns whether a CM operation lost the transport/session epoch that authorized it.
fn is_cm_session_loss(error: &AsyncCmClientError) -> bool {
    match error {
        AsyncCmClientError::Link(_)
        | AsyncCmClientError::HeartbeatTimedOut
        | AsyncCmClientError::ClientLoggedOff { .. }
        | AsyncCmClientError::ServiceMethodTimeout { .. } => true,
        AsyncCmClientError::PicsProductInfoCollectionFailed { source, .. } => {
            is_cm_session_loss(source)
        }
        _ => false,
    }
}

/// Returns a fresh directory for direct reuse, or a stale one reserved for a failed live refresh.
fn is_transient_content_directory_failure(cause: AccountContentProbeCause) -> bool {
    matches!(
        cause,
        AccountContentProbeCause::RemoteClosed
            | AccountContentProbeCause::ReadTimeout
            | AccountContentProbeCause::TransportIo
    )
}

#[cfg(test)]
fn content_directory_reading(
    cache: &StartupCache,
    content_generation: u64,
) -> (
    Option<Vec<sc_protocol::ProtoContentServerInfo>>,
    Option<Vec<sc_protocol::ProtoContentServerInfo>>,
) {
    content_directory_reading_with_ttls(
        cache,
        content_generation,
        CONTENT_DIRECTORY_FRESH_TTL,
        CONTENT_DIRECTORY_STALE_TTL,
    )
}

fn content_directory_reading_with_ttls(
    cache: &StartupCache,
    content_generation: u64,
    fresh_ttl: Duration,
    stale_ttl: Duration,
) -> (
    Option<Vec<sc_protocol::ProtoContentServerInfo>>,
    Option<Vec<sc_protocol::ProtoContentServerInfo>>,
) {
    let Some(entry) = (cache.content_generation == content_generation)
        .then_some(cache.content_servers.as_ref())
        .flatten()
    else {
        return (None, None);
    };
    let age = entry.stored_at.elapsed();
    if age < fresh_ttl {
        (Some(entry.value.clone()), None)
    } else if age < stale_ttl {
        (None, Some(entry.value.clone()))
    } else {
        (None, None)
    }
}

/// Which call holds the session's operation lock, and since when.
///
/// The lock serializes every control-plane operation, so a probe that waits for it needs to know who holds it -
/// a name and an age are what turn "the operation lock is held" into an answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OperationHolder {
    /// The operation that acquired the lock.
    pub operation: &'static str,
    /// How long it has held the lock, in milliseconds, at the moment this was read.
    pub held_ms: u64,
}

/// Holds the session's operation lock and clears the holder record when it is released.
struct OperationGuard<'a> {
    _guard: tokio::sync::MutexGuard<'a, ()>,
    holder: Arc<std::sync::Mutex<Option<(&'static str, Instant)>>>,
}

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut holder) = self.holder.lock() {
            *holder = None;
        }
    }
}

/// What one unified-service request observed while it waited.
///
/// The record lives behind a plain mutex on the client, so reading it never blocks behind the request it
/// describes - which matters because a stuck request holds the session client for as long as it waits.
pub use sc_protocol::ServiceWaitProgress as ServiceWaitRecord;

/// What Steam reported about the account that is signed in.
///
/// Neither value is a credential: a SteamID64 and a profile name are public identities, and both come from the
/// logon response rather than from anything the host had to supply.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccountIdentity {
    /// The account's SteamID64, when Steam reported one.
    pub steam_id: Option<u64>,
    /// The account's public profile name, when Steam reported one.
    pub vanity_url: Option<String>,
}

/// A refresh token retained in memory so a connection loss or an app restart can re-logon without
/// asking for the password again.
struct RestorableSession {
    account_name: String,
    token: SecretText,
}

/// The CDN configuration the operational resolution's manifest fetch runs with.
///
/// The manifest fetch is a CDN request like a chunk fetch, so it takes the host's proxy policy; a host that
/// declared none keeps the direct connection the device readings proved reachable, rather than the CDN
/// client's system-proxy default that refuses every candidate before connecting. Its phase budget is its own,
/// because a manifest is not a chunk: see `resolution_manifest_timeouts`.
fn fence_isolated_http_client(
    transport: Option<&Arc<sc_cdn::HttpTransportContext>>,
    generation: u64,
    client: sc_cdn::TlsHttpClient,
) -> sc_cdn::TlsHttpClient {
    match transport {
        Some(transport) => transport.fence_isolated_client(client, generation),
        None => client,
    }
}

#[cfg(test)]
fn resolution_cdn_config(
    proxy: Option<&(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
) -> sc_cdn::CdnConfig {
    resolution_cdn_config_with_timeouts(proxy, resolution_manifest_timeouts(proxy.is_some()))
}

fn resolution_cdn_config_with_timeouts(
    proxy: Option<&(sc_cdn::ProxyScheme, String, u16, Option<sc_cdn::Secret>)>,
    timeouts: sc_cdn::TimeoutPolicy,
) -> sc_cdn::CdnConfig {
    sc_cdn::CdnConfig {
        auth_placement: sc_cdn::AuthPlacement::Query,
        omit_connection_close: true,
        prefer_ipv4: true,
        address_policy: if proxy.is_some() {
            sc_cdn::AddressPolicy::Any
        } else {
            sc_cdn::AddressPolicy::PublicOnly
        },
        proxy: match proxy {
            Some((scheme, host, port, authorization)) => sc_cdn::ProxyPolicy::Endpoint {
                scheme: *scheme,
                host: host.clone(),
                port: *port,
                authorization: authorization.clone(),
            },
            None => sc_cdn::ProxyPolicy::Direct,
        },
        timeouts,
        ..sc_cdn::CdnConfig::default()
    }
}

/// The phase budget one manifest attempt runs under.
///
/// The general policy sizes every phase for a multi-megabyte chunk, and the resolution pays for that sizing
/// whenever a candidate never answers. A device reading put about 25 seconds between the download command and
/// the manifest with no content byte transferred, and the only phase budgets short enough to fit that window
/// are the connection and response-head ones: first-byte, no-progress and the body-derived total are each
/// longer than the whole window on their own, so the wait was one candidate's establishment or head allowance
/// spent in full. A manifest is a small document fetched once from a node that either answers or does not, so
/// this policy gives a candidate ten seconds of establishment instead of twenty and lets the walk move on.
///
/// The absolute deadlines are what a request actually spends, and they are chosen so every allowance that
/// governs a *working* transfer is unchanged: the first body byte is still allowed 35 seconds from the
/// request's start and a body still gets 30 seconds between progress events. Behind a host-supplied proxy the
/// connect is one LAN hop to that proxy, so it keeps five seconds; on a direct route it keeps the general ten,
/// because a cold mobile socket to an edge can legitimately take seconds to come up.
///
/// A manifest states no length, so its total is derived from the body ceiling rather than from anything the
/// request says, and the general 64 KiB/s floor turns the 64 MiB ceiling into eighteen minutes. No manifest is
/// that large and a body that trickles at that rate is not serving, so the floor is raised and the total
/// becomes 30 + 64 + 10 seconds.
#[cfg(test)]
fn resolution_manifest_timeouts(through_proxy: bool) -> sc_cdn::TimeoutPolicy {
    let (connect, first_byte) = if through_proxy {
        // 5 + 5 + 25 keeps the general policy's 35-second first-byte offset.
        (Duration::from_secs(5), Duration::from_secs(25))
    } else {
        // 10 + 5 + 20 keeps it too, with the general connect allowance.
        (Duration::from_secs(10), Duration::from_secs(20))
    };
    sc_cdn::TimeoutPolicy {
        connect,
        headers: Duration::from_secs(5),
        first_byte,
        no_progress: Duration::from_secs(30),
        total_base: Duration::from_secs(30),
        minimum_throughput_bytes_per_second: 1024 * 1024,
        total_slack: Duration::from_secs(10),
    }
}

impl<C: AsyncCmChannel, P: AccountPasswordProvider + ?Sized> AccountSessionProvider<C, P> {
    pub fn new(
        channel: C,
        client_config: CmClientConfig,
        discovery: CmDiscovery,
        connect_policy: DiscoveryConnectPolicy,
        session_config: AccountSessionConfig,
        password_provider: Arc<P>,
    ) -> Result<Self, AccountSessionProviderError> {
        if session_config.protocol_version == 0 || session_config.event_capacity == 0 {
            return Err(AccountSessionProviderError::InvalidConfig);
        }
        let client = AsyncCmClient::new(channel, client_config)
            .map_err(AccountSessionProviderError::Client)?;
        let events = EventBus::new(session_config.event_capacity)
            .map_err(|_| AccountSessionProviderError::EventBus)?;
        // The progress record is shared with the client rather than copied out of it, so a caller can read it
        // while a request still holds the client.
        let service_wait = client.service_wait_progress();
        Ok(Self {
            client: AsyncMutex::new(client),
            discovery: AsyncMutex::new(discovery),
            connect_policy,
            protocol_version: session_config.protocol_version,
            started_at: Instant::now(),
            machine_id: session_config.machine_id,
            cell_id: session_config.cell_id,
            state: RwLock::new(ConnectionState::Disconnected),
            events,
            operation: AsyncMutex::new(()),
            pending: AsyncMutex::new(None),
            password_provider,
            session_token: AsyncMutex::new(None),
            heartbeat_policy: session_config.heartbeat_policy,
            identity: AsyncMutex::new(None),
            service_wait,
            operation_holder: Arc::new(std::sync::Mutex::new(None)),
            content_filter_fallback: std::sync::Mutex::new(None),
            cdn_proxy: None,
            cdn_transport: None,
            startup_cache: std::sync::Mutex::new(StartupCache::default()),
            manifest_cache: None,
            operational_policy: crate::ContentOperationalPolicy::default(),
        })
    }

    /// Applies validated operational bounds supplied by the canonical content builder.
    pub(crate) fn with_operational_policy(
        mut self,
        policy: crate::ContentOperationalPolicy,
    ) -> Self {
        self.operational_policy = policy;
        self
    }

    /// Routes this session's operational CDN work - the manifest fetch inside resolution as well as the
    /// chunk and stream fetches composed over it - through an explicit HTTP proxy.
    ///
    /// The proxy is a host input for the same reason the CM proxy is: on a network that blocks the CDN edges
    /// directly, the host reaches them through a bridge it runs. Declaring none keeps the direct connection
    /// the device readings proved reachable.
    pub fn with_cdn_proxy(self, host: impl Into<String>, port: u16) -> Self {
        self.with_cdn_proxy_endpoint(sc_cdn::ProxyScheme::Http, host, port, None)
    }

    pub fn with_cdn_proxy_authorization(
        self,
        host: impl Into<String>,
        port: u16,
        authorization: Option<sc_cdn::Secret>,
    ) -> Self {
        self.with_cdn_proxy_endpoint(sc_cdn::ProxyScheme::Http, host, port, authorization)
    }

    pub fn with_cdn_proxy_endpoint(
        mut self,
        scheme: sc_cdn::ProxyScheme,
        host: impl Into<String>,
        port: u16,
        authorization: Option<sc_cdn::Secret>,
    ) -> Self {
        self.cdn_proxy = Some((scheme, host.into(), port, authorization));
        self
    }

    /// Installs the session-plane transport used by operational Manifest fetches and subsequent chunks.
    pub(crate) fn with_cdn_transport(
        mut self,
        transport: Arc<sc_cdn::HttpTransportContext>,
    ) -> Self {
        self.cdn_transport = Some(transport);
        self
    }

    /// Installs the durable manifest cache constructed by the Rust composition root.
    pub(crate) fn with_manifest_cache(mut self, cache: sc_storage::ContentCache) -> Self {
        // Refuse to attach a cache whose existing contents cannot be scanned and reduced to the product budget.
        // Downloads remain correct without this optimization and, importantly, will not add more entries.
        if enforce_manifest_cache_budget(&cache, &self.operational_policy) {
            self.manifest_cache = Some(cache);
        }
        self
    }

    /// Returns the configured CDN proxy, so a caller can assert what the resolution will apply.
    pub fn cdn_proxy(&self) -> Option<(sc_cdn::ProxyScheme, &str, u16)> {
        self.cdn_proxy
            .as_ref()
            .map(|(scheme, host, port, _)| (*scheme, host.as_str(), *port))
    }

    fn transition(&self, state: ConnectionState) {
        let mut current = self
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let generation_changed = (*current == ConnectionState::Authenticated)
            != (state == ConnectionState::Authenticated);
        // Fence content material while the state write lock still hides the transition. A resolver that overlaps
        // this boundary either captured the old generation and fails its final check, or observes both the new
        // state and the new generation; it can never combine a new Authenticated state with old account material.
        self.startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .session_transition(state);
        if generation_changed {
            if let Some(transport) = &self.cdn_transport {
                // The control-plane generation fences new resolution and continuation material. Already-authorized
                // CDN requests remain usable across a transient CM reconnect, matching Steam's split control/data
                // planes; only reusable idle sockets are discarded at the boundary.
                transport.clear_idle_connections();
            }
        }
        *current = state;
        drop(current);
        let _ = self.events.publish(SessionEvent::StateChanged(state));
    }

    fn map_client_error(error: AsyncCmClientError) -> SessionError {
        if is_cm_session_loss(&error) {
            SessionError::TransportFailure
        } else {
            SessionError::AdapterFailure
        }
    }

    fn map_connect_error(error: AsyncCmDiscoveryError) -> SessionError {
        match error {
            AsyncCmDiscoveryError::NoEligibleCandidate
            | AsyncCmDiscoveryError::DeadlineExceeded { .. } => SessionError::TransportFailure,
            AsyncCmDiscoveryError::Candidate { source, .. }
            | AsyncCmDiscoveryError::Client(source) => Self::map_client_error(*source),
            AsyncCmDiscoveryError::InvalidPolicy
            | AsyncCmDiscoveryError::Busy { .. }
            | AsyncCmDiscoveryError::Discovery(_) => SessionError::AdapterFailure,
            _ => SessionError::AdapterFailure,
        }
    }

    async fn authenticate(
        &self,
        account_name: String,
        password: &SecretText,
    ) -> Result<(), SessionError> {
        let account_name_for_session = account_name.clone();
        let mut client = self.client.lock().await;
        self.transition(ConnectionState::Authenticating);

        client
            .send_client_hello(self.protocol_version)
            .await
            .map_err(|error| {
                map_auth_client_error(AuthenticationFailureStage::ClientHello, error)
            })?;
        let key = client
            .get_password_rsa_public_key(&account_name)
            .await
            .map_err(|error| {
                map_auth_client_error(AuthenticationFailureStage::PasswordRsaPublicKey, error)
            })?;
        let encrypted_password = encrypt_password_from_key(&key, password.expose_secret())
            .map_err(|_| SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::PasswordEncryption,
                cause: AuthenticationFailureCause::InvalidInput,
                result: None,
            })?;

        let begin = {
            // The request is scoped so the encrypted password is dropped as soon as the call returns.
            let request = begin_auth_session_request(
                account_name,
                encrypted_password,
                key.timestamp,
                self.machine_id.as_deref(),
            );
            client
                .begin_auth_session_via_credentials(&request)
                .await
                .map_err(|error| {
                    map_auth_client_error(AuthenticationFailureStage::BeginAuthSession, error)
                })?
        };

        let client_id = begin.client_id.ok_or(SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::BeginAuthSession,
            cause: AuthenticationFailureCause::Protocol,
            result: None,
        })?;
        let request_id = begin
            .request_id
            .ok_or(SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::BeginAuthSession,
                cause: AuthenticationFailureCause::Protocol,
                result: None,
            })?;
        let steamid = begin.steamid.unwrap_or(0);
        let interval = bounded_poll_interval(begin.interval);
        let allowed = allowed_choices(&begin.allowed_confirmations);
        let challenge = preferred_confirmation(&begin.allowed_confirmations);
        let (challenge_id, code_type) = challenge
            .map(|(_, code_type)| (format!("steam-auth:{client_id}"), code_type))
            .unwrap_or_else(|| (String::new(), AuthSessionGuardType::None));
        let mut pending = PendingAuthentication {
            account_name: account_name_for_session,
            client_id,
            request_id,
            steamid,
            challenge_id,
            code_type,
            allowed,
            interval,
        };

        // `allowed_confirmations` describes methods the account can use; it is not itself proof that this
        // attempt still needs one. Perform one immediate status read before involving the user. If Steam already
        // issued the token, login completes directly; otherwise an explicit challenge is shown without adding
        // artificial polling delays. A no-challenge attempt keeps polling below until success or timeout.
        for _ in 0..challenge_preflight_poll_count(challenge) {
            if self
                .poll_authentication_once(&mut client, &mut pending)
                .await?
            {
                return Ok(());
            }
        }

        if let Some((challenge, _)) = challenge {
            let event_challenge = match challenge {
                ChallengeKind::Email => AuthenticationChallenge::Email {
                    challenge_id: pending.challenge_id.clone(),
                },
                ChallengeKind::Mobile => AuthenticationChallenge::Mobile {
                    challenge_id: pending.challenge_id.clone(),
                },
                ChallengeKind::DeviceConfirmation => AuthenticationChallenge::DeviceConfirmation {
                    challenge_id: pending.challenge_id.clone(),
                },
            };
            *self.pending.lock().await = Some(pending.clone());
            self.events
                .publish(SessionEvent::AuthenticationChallenge(event_challenge))
                .map_err(|_| SessionError::Closed)?;
            if matches!(challenge, ChallengeKind::DeviceConfirmation) {
                return self.poll_until_authenticated(&mut client, pending).await;
            }
            return Ok(());
        }

        self.poll_until_authenticated(&mut client, pending).await
    }

    async fn poll_authentication_once(
        &self,
        client: &mut AsyncCmClient<C>,
        pending: &mut PendingAuthentication,
    ) -> Result<bool, SessionError> {
        let response = client
            .poll_auth_session_status(&PollAuthSessionStatusRequest {
                client_id: Some(pending.client_id),
                request_id: Some(pending.request_id.clone()),
                token_to_revoke: None,
            })
            .await
            .map_err(|error| {
                map_auth_client_error(AuthenticationFailureStage::PollAuthSession, error)
            })?;
        if let Some(new_client_id) = response.new_client_id {
            pending.client_id = new_client_id;
        }
        if let Some(refresh_token) = cm_logon_token(&response) {
            let retained = SecretText::new(refresh_token.expose_secret().to_owned());
            let result = client
                .access_token_logon(
                    &pending.account_name,
                    refresh_token,
                    (pending.steamid != 0).then_some(pending.steamid),
                    self.cell_id,
                    self.machine_id.clone(),
                    self.protocol_version,
                )
                .await
                .map_err(|error| {
                    map_auth_client_error(AuthenticationFailureStage::AccessTokenLogon, error)
                })?;
            if !result.is_success() {
                return Err(SessionError::AuthenticationFailure {
                    stage: AuthenticationFailureStage::AccessTokenLogon,
                    cause: AuthenticationFailureCause::RemoteResult,
                    result: Some(result.eresult),
                });
            }
            let identity = identity_from_logon(&result);
            self.configure_heartbeat(client, result)?;
            *self.identity.lock().await = Some(identity);
            *self.session_token.lock().await = Some(RestorableSession {
                account_name: pending.account_name.clone(),
                token: retained,
            });
            *self.pending.lock().await = None;
            self.transition(ConnectionState::Authenticated);
            return Ok(true);
        }
        if response.access_token.is_some() {
            return Err(SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::PollAuthSession,
                cause: AuthenticationFailureCause::Protocol,
                result: None,
            });
        }
        Ok(false)
    }

    async fn poll_until_authenticated(
        &self,
        client: &mut AsyncCmClient<C>,
        mut pending: PendingAuthentication,
    ) -> Result<(), SessionError> {
        // A poll that began on a device confirmation is waiting for an approval the host may replace with a
        // code, so it yields as soon as the selection changes. A poll that began after a code was submitted is
        // waiting for that code's own result and must run to its end.
        let awaiting_confirmation = pending.code_type == AuthSessionGuardType::DeviceConfirmation;
        for attempt in 0..120_u32 {
            if awaiting_confirmation
                && self.pending.lock().await.as_ref().is_some_and(|current| {
                    current.code_type != AuthSessionGuardType::DeviceConfirmation
                })
            {
                return Ok(());
            }
            if attempt != 0 {
                tokio::time::sleep(pending.interval).await;
            }
            if self.poll_authentication_once(client, &mut pending).await? {
                return Ok(());
            }
        }
        Err(SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::PollAuthSession,
            cause: AuthenticationFailureCause::Timeout,
            result: None,
        })
    }

    fn configure_heartbeat(
        &self,
        client: &mut AsyncCmClient<C>,
        result: sc_protocol::AnonymousLogonResult,
    ) -> Result<(), SessionError> {
        if let Some(policy) = self.heartbeat_policy {
            client
                .set_heartbeat_policy(policy)
                .map_err(Self::map_client_error)?;
            return Ok(());
        }
        if let Some(seconds) = result.heartbeat_seconds.filter(|value| *value > 0) {
            let negotiated = Duration::from_secs(u64::try_from(seconds).unwrap_or(30));
            let interval = negotiated.min(Duration::from_secs(10));
            let timeout = negotiated.checked_mul(3).unwrap_or(Duration::MAX);
            client
                .set_heartbeat_policy(sc_protocol::AsyncHeartbeatPolicy { interval, timeout })
                .map_err(Self::map_client_error)?;
        }
        Ok(())
    }
}

/// Packages the license probe reads in one run, so the request stays bounded.
const MAX_PROBE_PACKAGES: usize = 8;

/// Redacted result of the authorization chain a real Manifest fetch needs.
///
/// It reports only whether each step was granted and how many candidates were seen. The request code,
/// the CDN token, and the resulting URL are secret material and never leave the client.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ManifestAccessProbe {
    pub app_id: u32,
    pub depot_id: u32,
    /// The manifest identity resolved from the App's own product-info document.
    pub manifest_id: u64,
    /// Content servers Steam offered for the pipe.
    pub servers_seen: u32,
    /// True when at least one server named a host to authorize against.
    pub host_available: bool,
    /// True when Steam returned a non-zero manifest request code.
    pub request_code_granted: bool,
    /// True when Steam returned a CDN token for that host.
    pub cdn_token_granted: bool,
    /// The token's expiry, when Steam set one.
    pub cdn_token_expiry: u32,
    pub cause: Option<AccountContentProbeCause>,
    pub result: Option<i32>,
    pub counters: CmClientCounters,
}

/// Redacted result of one Depot decryption key request.
///
/// The key itself never leaves this struct: only whether Steam granted one, its byte length, and the
/// typed outcome are reported.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DepotKeyProbe {
    pub app_id: u32,
    pub depot_id: u32,
    /// True when Steam returned a key of the expected length.
    pub granted: bool,
    /// Bytes in the returned key, or zero when none was returned.
    pub key_bytes: u32,
    pub cause: Option<AccountContentProbeCause>,
    pub result: Option<i32>,
    pub counters: CmClientCounters,
}

/// Redacted result of resolving the account's license packages to depot identities.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PackageDepotProbe {
    /// License records the account returned.
    pub license_count: u32,
    /// Distinct non-zero package identities those licenses named.
    pub package_count: u32,
    /// Packages actually requested in this bounded run.
    pub requested_packages: u32,
    /// Packages Steam answered with.
    pub returned_packages: u32,
    /// Packages whose entry carried a non-empty product-info buffer.
    pub buffers_read: u32,
    /// Total buffer bytes read.
    pub buffer_bytes: u64,
    /// How many of those buffers exposed a `depotids` section.
    pub depotids_sections: u32,
    /// Packages Steam flagged as missing an access value.
    pub missing_access_packages: u32,
    /// The package each depot identity came from, in the same order as `depot_ids`.
    pub depot_package_ids: Vec<u32>,
    /// Distinct depot identities those packages declared.
    pub depot_ids: Vec<u32>,
    /// Typed cause when the run stopped early, so a failure still reports what the session delivered.
    pub cause: Option<AccountContentProbeCause>,
    pub result: Option<i32>,
    /// Most frequent decoded EMsg values seen during the run, highest first.
    pub top_emsgs: [(u32, u32); 8],
    pub top_emsg_count: u8,
    /// Shape fingerprints of unmodelled messages delivered during the run.
    pub unknown_shapes: [sc_protocol::UnknownMessageShape; 4],
    pub unknown_shape_count: u8,
    /// `ClientLoggedOff` messages the connection delivered during the run.
    pub logged_off_seen: u64,
    pub counters: CmClientCounters,
}

/// One step of a bounded, redacted PICS interoperability diagnosis.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductInfoDiagnosisKind {
    /// Control request that this live session has already answered successfully.
    AccessTokenControlBefore,
    /// PICS product info for a known public App.
    ProductInfoKnownPublicApp,
    /// PICS product info for the target App.
    ProductInfoTargetApp,
    /// Repeated control request, to prove the connection survived the product-info attempts.
    AccessTokenControlAfter,
}

impl ProductInfoDiagnosisKind {
    /// Returns a stable, log-safe label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AccessTokenControlBefore => "access_token_control_before",
            Self::ProductInfoKnownPublicApp => "product_info_known_public_app",
            Self::ProductInfoTargetApp => "product_info_target_app",
            Self::AccessTokenControlAfter => "access_token_control_after",
        }
    }

    /// Returns whether this step requests PICS product info rather than access tokens.
    pub const fn is_product_info(self) -> bool {
        matches!(
            self,
            Self::ProductInfoKnownPublicApp | Self::ProductInfoTargetApp
        )
    }
}

/// Redacted outcome of one diagnosis step.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductInfoDiagnosisStep {
    pub kind: ProductInfoDiagnosisKind,
    pub app_id: u32,
    pub succeeded: bool,
    pub cause: Option<AccountContentProbeCause>,
    pub result: Option<i32>,
    pub pages_received: Option<u32>,
    pub response_pending: Option<bool>,
    pub app_entries: u32,
    /// True when the request's App entry carried the non-zero PICS access value obtained from the
    /// access-token step. The pinned reference always passes that value, so a step with `false` sent a
    /// request variant the reference never sends and its silence proves nothing about the EMsg. The flag
    /// is a boolean only; no access value is ever rendered.
    pub app_entry_carried_access: bool,
    /// Bytes of the App entry's product-info buffer, whether or not it parsed.
    pub app_buffer_bytes: u64,
    /// Nodes visited while reading that buffer, or zero when it was absent or rejected.
    pub app_product_nodes: u32,
    /// Maximum depth reached while reading that buffer.
    pub app_product_depth: u32,
    /// Depot identities the buffer defined.
    pub app_product_depots: u32,
    /// Distinct field names the buffer used, bounded. Field names are schema-level facts, not content.
    pub app_product_names: Vec<String>,
    /// Typed rejection code when the buffer could not be read, as a short stable word.
    pub app_product_error: Option<&'static str>,
    /// Structural fingerprint of a buffer that did not parse, with no names or values.
    pub app_product_fingerprint: Option<crate::ProductInfoFingerprint>,
    /// True when the buffer exposed a `depots` section, whether or not it yielded depot identities.
    pub app_product_has_depots: bool,
    /// Direct child keys the `depots` section held.
    pub app_product_depot_section_keys: u32,
    /// How many of those keys were numeric identities.
    pub app_product_depot_section_numeric_keys: u32,
    /// A bounded sample of those keys.
    pub app_product_sample_depot_keys: Vec<String>,
    /// The default-branch manifest identity each depot declared, as `depot:manifest` text.
    pub app_product_manifests: Vec<String>,
    /// The App entry's `missing_token` flag, when Steam set one. The flag is a boolean only; the field
    /// is named for what it reports rather than for the wire name, and no access value is rendered.
    pub app_missing_access: Option<bool>,
    pub counters: CmClientCounters,
    /// ProductInfo responses the connection delivered during this step. A value above zero while
    /// `pages_received` is zero means Steam answered and this client did not accept the answer.
    pub product_info_responses_seen: u64,
    /// `ClientLoggedOff` messages the connection delivered during this step.
    pub logged_off_seen: u64,
    /// Most frequent decoded EMsg values during this step, highest first.
    pub top_emsgs: [(u32, u32); 8],
    pub top_emsg_count: u8,
    /// Shape fingerprints of unmodelled messages seen during this step.
    pub unknown_shapes: [sc_protocol::UnknownMessageShape; 4],
    pub unknown_shape_count: u8,
}

/// Redacted result of one bounded PICS diagnosis run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductInfoDiagnosis {
    pub target_app_id: u32,
    pub known_public_app_id: u32,
    pub steps: Vec<ProductInfoDiagnosisStep>,
}

impl<C: AsyncCmChannel + 'static, P: AccountPasswordProvider + ?Sized + 'static>
    AccountSessionProvider<C, P>
{
    /// Sends one empty PICS ProductInfo request and waits for that request's own answer.
    ///
    /// The live runs never saw a ProductInfo response to a body-carrying request, so this probe
    /// separates "the EMsg is not served to this session" from "our request body is wrong": an empty
    /// request has no body to be wrong. The session also pushes unrelated traffic on its own, so a
    /// single receive cannot tell "answered" from "a push arrived first": the probe instead waits for
    /// a completion of this request's own Job or for a ProductInfo response, counting everything else
    /// as `other_messages`. Each receive is bounded by the channel's read timeout, so a silent Steam
    /// still shows up as that timeout rather than an unbounded wait.
    pub async fn probe_pics_empty_request(
        &self,
    ) -> Result<PicsEmptyRequestProbe, AccountContentProbeError> {
        let _operation = self.begin_operation("connect").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsProductInfo,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        let request = sc_protocol::TypedMessage::PicsProductInfoRequest(
            sc_protocol::ProtoPicsProductInfoRequest::default(),
        );
        let (request_id, _) = match client.send_typed_request(&request).await {
            Ok(value) => value,
            Err(error) => {
                let mapped =
                    map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error);
                return Ok(PicsEmptyRequestProbe {
                    send_completed: false,
                    cause: Some(mapped.cause),
                    result: mapped.result,
                    messages: 0,
                    other_messages: 0,
                    correlated_completions: 0,
                    response_emsg: None,
                    rounds: 0,
                    round_cap_reached: false,
                    logged_off_seen: 0,
                    unknown_shapes: [sc_protocol::UnknownMessageShape::default(); 4],
                    unknown_shape_count: 0,
                    request_completed: false,
                    product_info_responses_seen: 0,
                    counters: client.counters(),
                    link_alive_after: client.is_connected(),
                });
            }
        };
        let before = client.response_observations();
        let mut probe = PicsEmptyRequestProbe {
            send_completed: true,
            cause: None,
            result: None,
            messages: 0,
            other_messages: 0,
            correlated_completions: 0,
            response_emsg: None,
            rounds: 0,
            round_cap_reached: false,
            logged_off_seen: 0,
            unknown_shapes: [sc_protocol::UnknownMessageShape::default(); 4],
            unknown_shape_count: 0,
            request_completed: false,
            product_info_responses_seen: 0,
            counters: client.counters(),
            link_alive_after: client.is_connected(),
        };
        // The session pushes unrelated traffic on its own, so a single receive cannot tell "answered"
        // from "a push arrived first". Wait for this request's own Job, or for a ProductInfo response,
        // and count everything else. Each round is bounded by the channel's read timeout, so the probe
        // ends either on this request's own answer, on that timeout (a Steam that went silent), or -
        // only while unrelated traffic keeps arriving - on the round cap, which is reported as a
        // weaker negative through `round_cap_reached`.
        for _ in 0..PICS_EMPTY_REQUEST_MAX_ROUNDS {
            probe.rounds = probe.rounds.saturating_add(1);
            match client.receive_typed().await {
                Ok(batch) => {
                    for received in batch {
                        probe.messages = probe.messages.saturating_add(1);
                        let mut terminal = false;
                        match received.routed {
                            sc_protocol::RouteOutcome::Completed {
                                request_id: completed,
                                response_emsg,
                                ..
                            } if completed == request_id => {
                                probe.correlated_completions =
                                    probe.correlated_completions.saturating_add(1);
                                probe.response_emsg = Some(response_emsg.value());
                                terminal = true;
                            }
                            _ => {}
                        }
                        if matches!(
                            received.typed.body,
                            sc_protocol::TypedMessage::PicsProductInfoResponse(_)
                        ) {
                            probe.correlated_completions =
                                probe.correlated_completions.saturating_add(1);
                            terminal = true;
                        }
                        if !terminal {
                            probe.other_messages = probe.other_messages.saturating_add(1);
                        }
                        if terminal {
                            break;
                        }
                    }
                }
                Err(error) => {
                    let mapped =
                        map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error);
                    probe.cause = Some(mapped.cause);
                    probe.result = mapped.result;
                    break;
                }
            }
            if probe.correlated_completions != 0 {
                break;
            }
        }
        probe.request_completed = probe.correlated_completions != 0;
        // A run that stops at the round cap never reached silence, so it is a weaker negative than one
        // that stopped on the read timeout; the caller has to be able to tell the two apart.
        probe.round_cap_reached = probe.correlated_completions == 0 && probe.cause.is_none();
        let after = client.response_observations();
        probe.product_info_responses_seen = after
            .product_info_responses_seen
            .saturating_sub(before.product_info_responses_seen);
        probe.logged_off_seen = after.logged_off_seen.saturating_sub(before.logged_off_seen);
        probe.unknown_shapes = after.unknown_shapes;
        probe.unknown_shape_count = after.unknown_shape_count;
        probe.counters = client.counters();
        probe.link_alive_after = client.is_connected();
        Ok(probe)
    }

    /// Runs a bounded liveness probe on an established session without sending any ProductInfo
    /// request.
    ///
    /// Each round issues one PICS access-token control request and reports whether it succeeded, what
    /// the connection had delivered by then, and whether the link still reported itself connected. A
    /// connection that dies here, with no ProductInfo request in flight, is failing for a reason that
    /// has nothing to do with the ProductInfo path.
    pub async fn probe_session_liveness(
        &self,
        app_id: u32,
        rounds: u32,
        interval: Duration,
    ) -> Result<SessionLivenessReport, AccountContentProbeError> {
        if app_id == 0 || rounds == 0 {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::InvalidInput,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let _operation = self.begin_operation("probe_session_liveness").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        let started = Instant::now();
        let mut reported = Vec::new();
        let mut stopped_early = false;
        for round in 0..rounds {
            if round != 0 && !interval.is_zero() {
                tokio::time::sleep(interval).await;
            }
            let connected = client.is_connected();
            let outcome = client
                .get_pics_access_tokens_unvalidated(&[], &[app_id])
                .await;
            let observations = client.response_observations();
            let (succeeded, cause, result) = match outcome {
                Ok(_) => (true, None, None),
                Err(error) => {
                    let mapped =
                        map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error);
                    (false, Some(mapped.cause), mapped.result)
                }
            };
            reported.push(SessionLivenessRound {
                elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                connected,
                succeeded,
                cause,
                result,
                counters: client.counters(),
                product_info_responses_seen: observations.product_info_responses_seen,
                logged_off_seen: observations.logged_off_seen,
                logged_off_result: observations.logged_off_result,
                top_emsgs: observations.top_emsgs,
                top_emsg_count: observations.top_emsg_count,
                unknown_shapes: observations.unknown_shapes,
                unknown_shape_count: observations.unknown_shape_count,
            });
            if !succeeded {
                stopped_early = true;
                break;
            }
        }
        Ok(SessionLivenessReport {
            app_id,
            rounds: reported,
            final_state: self.state(),
            stopped_early,
        })
    }

    /// Performs one bounded authenticated PICS App probe without exposing token or buffer bytes.
    pub async fn probe_app_content(
        &self,
        app_id: u32,
    ) -> Result<AccountAppContentProbe, AccountContentProbeError> {
        if app_id == 0 {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::InvalidInput,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let _operation = self.begin_operation("probe_app_content").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        let tokens = client
            .get_pics_access_tokens_unvalidated(&[], &[app_id])
            .await
            .map_err(|error| {
                map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error)
            })?;
        let app_denied = tokens.app_denied_ids.contains(&app_id);
        let app_matching_entry_count = tokens
            .app_access_tokens
            .iter()
            .filter(|token| token.app_id == app_id)
            .count();
        let app_nonzero_token_count = tokens
            .app_access_tokens
            .iter()
            .filter(|token| token.app_id == app_id && token.access_token.expose_secret() != 0)
            .count();
        let app_token = tokens
            .app_access_tokens
            .iter()
            .find(|token| token.app_id == app_id)
            .map(|token| token.access_token.expose_secret())
            .filter(|token| *token != 0);
        let app_token_granted = app_token.is_some();
        let product = if let Some(app_token) = app_token {
            client
                .get_pics_product_info(&[app_id], &[], &[app_token], &[])
                .await
        } else {
            client.get_pics_public_product_info(app_id).await
        }
        .map_err(|error| {
            map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error)
        })?;
        let app = product.apps.iter().find(|app| app.app_id == Some(app_id));
        let app_buffer_bytes = app
            .and_then(|value| u64::try_from(value.buffer.as_ref()?.len()).ok())
            .unwrap_or(0);
        Ok(AccountAppContentProbe {
            app_id,
            app_token_granted,
            app_denied,
            app_access_token_count: u32::try_from(tokens.app_access_tokens.len())
                .unwrap_or(u32::MAX),
            app_matching_entry_count: u32::try_from(app_matching_entry_count).unwrap_or(u32::MAX),
            app_nonzero_token_count: u32::try_from(app_nonzero_token_count).unwrap_or(u32::MAX),
            app_denied_count: u32::try_from(tokens.app_denied_ids.len()).unwrap_or(u32::MAX),
            product_app_count: u32::try_from(product.apps.len()).unwrap_or(u32::MAX),
            unknown_app_count: u32::try_from(product.unknown_app_ids.len()).unwrap_or(u32::MAX),
            response_pending: product.response_pending.unwrap_or(false),
            app_change_number: app.and_then(|value| value.change_number),
            app_missing_access: app.and_then(|value| value.missing_token),
            app_buffer_bytes,
            app_size: app.and_then(|value| value.size),
        })
    }

    /// Runs the authorization chain for one Depot's real Manifest and reports only its outcome.
    ///
    /// The manifest identity is resolved from the App's own product-info document rather than being
    /// supplied, so a stale identifier cannot be used, and every secret in the chain - the request code,
    /// the CDN token, and the URL built from them - stays inside this call.
    pub async fn probe_manifest_access(
        &self,
        app_id: u32,
        depot_id: u32,
    ) -> Result<ManifestAccessProbe, AccountContentProbeError> {
        let _operation = self.begin_operation("probe_manifest_access").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::Licenses,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        let mut probe = ManifestAccessProbe {
            app_id,
            depot_id,
            ..ManifestAccessProbe::default()
        };
        let fail = |probe: &mut ManifestAccessProbe,
                    stage: AccountContentProbeStage,
                    error: AsyncCmClientError| {
            let mapped = map_content_probe_error(stage, error);
            probe.cause = Some(mapped.cause);
            probe.result = mapped.result;
        };

        // Resolve the manifest identity from the App document.
        let manifest_id = match Self::resolve_depot_manifest(&mut client, app_id, depot_id).await {
            Ok(Some(id)) => id,
            Ok(None) => {
                probe.cause = Some(AccountContentProbeCause::Protocol);
                probe.counters = client.counters();
                return Ok(probe);
            }
            Err(error) => {
                fail(&mut probe, AccountContentProbeStage::PicsProductInfo, error);
                probe.counters = client.counters();
                return Ok(probe);
            }
        };
        probe.manifest_id = manifest_id;

        match client
            .get_manifest_request_code(app_id, depot_id, manifest_id)
            .await
        {
            Ok(code) => probe.request_code_granted = code != 0,
            Err(error) => {
                fail(&mut probe, AccountContentProbeStage::PicsProductInfo, error);
                probe.counters = client.counters();
                return Ok(probe);
            }
        }

        let servers = match client
            .get_content_servers(0, crate::candidate_authorization::CDN_DIRECTORY_MAX_RECORDS)
            .await
        {
            Ok(servers) => servers,
            Err(error) => {
                fail(&mut probe, AccountContentProbeStage::PicsAccessToken, error);
                probe.counters = client.counters();
                return Ok(probe);
            }
        };
        probe.servers_seen = u32::try_from(servers.len()).unwrap_or(u32::MAX);
        let host = servers
            .iter()
            .find_map(|server| server.host.clone().filter(|host| !host.is_empty()));
        let Some(host) = host else {
            probe.counters = client.counters();
            return Ok(probe);
        };
        probe.host_available = true;

        match client.get_cdn_auth_token(app_id, depot_id, &host).await {
            Ok((_token, expiry)) => {
                probe.cdn_token_granted = true;
                probe.cdn_token_expiry = expiry;
            }
            Err(error) => fail(&mut probe, AccountContentProbeStage::PicsAccessToken, error),
        }
        probe.counters = client.counters();
        Ok(probe)
    }

    /// Reads one Depot's default-branch manifest identity from the App's product-info document.
    async fn resolve_depot_manifest(
        client: &mut AsyncCmClient<C>,
        app_id: u32,
        depot_id: u32,
    ) -> Result<Option<u64>, AsyncCmClientError> {
        let tokens = client
            .get_pics_access_tokens_unvalidated(&[], &[app_id])
            .await?;
        let app_token = tokens
            .app_access_tokens
            .iter()
            .find(|token| token.app_id == app_id)
            .map(|token| token.access_token.expose_secret())
            .filter(|value| *value != 0);
        let product = match app_token {
            Some(token) => {
                client
                    .get_pics_product_info(&[app_id], &[], &[token], &[])
                    .await?
            }
            None => client.get_pics_public_product_info(app_id).await?,
        };
        let buffer = product
            .apps
            .iter()
            .find(|entry| entry.app_id == Some(app_id))
            .and_then(|entry| entry.buffer.as_deref())
            .unwrap_or_default();
        if buffer.is_empty() {
            return Ok(None);
        }
        let (structure, _names) =
            read_product_info(buffer, 8).map_err(|_| AsyncCmClientError::InvalidPicsRequest)?;
        Ok(structure
            .depot_manifests
            .iter()
            .find(|entry| entry.depot_id == depot_id)
            .map(|entry| entry.manifest_id))
    }

    /// Fetches one Depot's real Manifest over the CDN and reads it, reporting only redacted facts.
    ///
    /// The whole exchange happens inside this call: the request code, the CDN token and the URL built from
    /// them are used here and never returned. The trust roots come from the operator-supplied bundle at
    /// `ca_bundle_path`, because this SDK never selects system roots implicitly.
    pub async fn probe_manifest(
        &self,
        app_id: u32,
        depot_id: u32,
        ca_bundle_path: &str,
        overrides: ManifestProbeOverrides<'_>,
    ) -> Result<ManifestReceipt, AccountContentProbeError> {
        let operation = self.begin_operation("probe_manifest").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsProductInfo,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let probe_transport_generation = self
            .cdn_transport
            .as_ref()
            .map_or(0, |transport| transport.generation());
        let mut client = self.client.lock().await;
        let mut receipt = ManifestReceipt {
            app_id,
            depot_id,
            ..ManifestReceipt::default()
        };
        macro_rules! stop_on {
            ($result:expr, $stage:expr) => {
                match $result {
                    Ok(value) => value,
                    Err(error) => {
                        let mapped = map_content_probe_error($stage, error);
                        receipt.cause = Some(mapped.cause);
                        receipt.result = mapped.result;
                        receipt.counters = client.counters();
                        return Ok(receipt);
                    }
                }
            };
        }

        let manifest_id = match Self::resolve_depot_manifest(&mut client, app_id, depot_id).await {
            Ok(Some(id)) => id,
            Ok(None) => {
                receipt.cause = Some(AccountContentProbeCause::Protocol);
                receipt.counters = client.counters();
                return Ok(receipt);
            }
            Err(error) => {
                let mapped =
                    map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error);
                receipt.cause = Some(mapped.cause);
                receipt.result = mapped.result;
                receipt.counters = client.counters();
                return Ok(receipt);
            }
        };
        receipt.manifest_id = manifest_id;

        let request_code = stop_on!(
            client
                .get_manifest_request_code(app_id, depot_id, manifest_id)
                .await,
            AccountContentProbeStage::PicsProductInfo
        );
        // A cross-check runs the same request with a request code the pinned reference obtained, so a
        // success separates this SDK's request construction from its request-code resolution. Both codes
        // stay in the process; the receipt records only their bit lengths and which one was used.
        receipt.own_code_bits = u64::BITS - request_code.leading_zeros();
        let (request_code, code_source) = match overrides.reference_request_code {
            Some(value) => (value, "reference"),
            None => (request_code, "steam"),
        };
        receipt.code_source = code_source;
        receipt.token_override_loaded = overrides.reference_token.is_some();
        receipt.proxy_configured = overrides.proxy.is_some();
        let servers = stop_on!(
            client
                .get_content_servers(0, crate::candidate_authorization::CDN_DIRECTORY_MAX_RECORDS)
                .await,
            AccountContentProbeStage::PicsAccessToken
        );
        let depot_key = stop_on!(
            client.get_depot_decryption_key(app_id, depot_id).await,
            AccountContentProbeStage::PicsAccessToken
        );

        let mut candidates = Vec::new();
        // Address-level failover needs one node's parts after the candidate loop consumes the lists, so the
        // node most likely to answer is kept here: the one the reference used when a token was handed over,
        // otherwise the first plain-HTTP node.
        let mut failover_parts: Option<(sc_cdn::CdnCandidate, sc_cdn::CandidateAuthorization)> =
            None;
        let mut authorizations = Vec::new();
        let mut plain_http = 0_u32;
        // Only the length of each granted token is reported. The value never leaves the process.
        let mut token_lengths: Vec<usize> = Vec::new();
        // Character-class counts per granted token: enough to explain a placement question without the value.
        let mut token_classes: Vec<String> = Vec::new();
        // Counted, not overwritten per candidate: a node that does not match must not hide the nodes that do.
        let mut reference_token_matches = 0_u32;
        for (index, server) in servers.iter().enumerate() {
            let Some(host) = server.host.clone().filter(|value| !value.is_empty()) else {
                continue;
            };
            let id = format!("cdn-{index}");
            // A name that resolves to both families can be decided by the family the client picks, which no
            // other reading in this receipt shows.
            let (mut ipv4, mut ipv6, mut fake_addresses) = (0_u32, 0_u32, 0_u32);
            {
                use std::net::ToSocketAddrs;
                if let Ok(addresses) = (host.as_str(), 80_u16).to_socket_addrs() {
                    for address in addresses {
                        if address.is_ipv4() {
                            ipv4 = ipv4.saturating_add(1);
                        } else {
                            ipv6 = ipv6.saturating_add(1);
                        }
                        // A fake-IP router answers with addresses from the benchmark range; a connection to
                        // one of those is taken over by the router, while any other address goes out directly.
                        let fake = match address.ip() {
                            std::net::IpAddr::V4(value) => {
                                value.octets()[0] == 198 && matches!(value.octets()[1], 18 | 19)
                            }
                            std::net::IpAddr::V6(value) => (value.segments()[0] & 0xfe00) == 0xfc00,
                        };
                        if fake {
                            fake_addresses = fake_addresses.saturating_add(1);
                        }
                    }
                }
            }
            receipt.server_records.push(format!(
                "{id} host_len={} ipv4={} ipv6={} fake={} source_id={:?} cell_id={:?} load={:?} vhost_present={} vhost_differs={} china_only={:?} https_support={:?}",
                host.len(),
                ipv4,
                ipv6,
                fake_addresses,
                server.source_id,
                server.cell_id,
                server.load,
                server.vhost.as_deref().is_some_and(|value| !value.is_empty()),
                // Valve's records carry both a host and a vhost; the request's Host header has to be the one
                // the CDN routes on. The two values are compared here but neither is printed.
                server
                    .vhost
                    .as_deref()
                    .is_some_and(|value| Some(value) != server.host.as_deref()),
                server.use_as_proxy,
                server.https_support,
            ));
            // Steam's explicit HTTPS capability selects the content scheme; unknown values remain HTTPS-only.
            let schemes = content_server_record(server).schemes().to_vec();
            // The record's host binds token, transport, and TLS; a usable vhost is retained separately for HTTP.
            let target = CdnRequestTarget::for_record(&host, server.vhost.as_deref());
            let (token, expiry) = stop_on!(
                client
                    .get_cdn_auth_token(app_id, depot_id, &target.transport_host)
                    .await,
                AccountContentProbeStage::PicsAccessToken
            );
            // A cross-check may substitute a token the pinned reference obtained for this exact node, so a
            // success separates this SDK's token procurement from its request construction. The token is
            // never printed: only which one was used.
            let token_text = match overrides.reference_token {
                Some((reference_source, reference_text))
                    if server.source_id == Some(reference_source) =>
                {
                    reference_token_matches = reference_token_matches.saturating_add(1);
                    reference_text.to_owned()
                }
                _ => token.expose_secret().to_owned(),
            };
            token_lengths.push(token_text.len());
            token_classes.push(classify_secret(&token_text));
            let secret = sc_cdn::Secret::new(token_text).map_err(|_| AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            })?;
            for scheme in schemes {
                let label = match scheme {
                    sc_cdn::CandidateScheme::Https => format!("{id}-https"),
                    sc_cdn::CandidateScheme::Http => {
                        plain_http = plain_http.saturating_add(1);
                        format!("{id}-http")
                    }
                };
                let Some((candidate, authorization)) = target.candidate(
                    &label,
                    u32::try_from(index).unwrap_or(u32::MAX),
                    scheme,
                    secret.clone(),
                    expiry,
                ) else {
                    continue;
                };
                let matches_reference = matches!(
                    (scheme, overrides.reference_token),
                    (sc_cdn::CandidateScheme::Http, Some((source, _)))
                        if server.source_id == Some(source)
                );
                if matches_reference
                    || (failover_parts.is_none() && matches!(scheme, sc_cdn::CandidateScheme::Http))
                {
                    failover_parts = Some((candidate.clone(), authorization.clone()));
                }
                candidates.push(candidate);
                authorizations.push(authorization);
            }
        }
        receipt.plain_http_candidates = plain_http;
        receipt.token_lengths = token_lengths;
        receipt.token_classes = token_classes;
        receipt.token_reference_matches = reference_token_matches;
        // The request code's bit length, not its value, so the shape can be compared with the reference.
        receipt.code_bits = u64::BITS - request_code.leading_zeros();
        // Every candidate is attempted on its own so the receipt can report what each node answered.
        // Every CM call this probe needs has now happened: each candidate holds the token and request code it
        // was authorized with. Both session locks are released here, before local trust validation and the CDN
        // data plane, so a host-scheduled heartbeat or reconnect can drive the session while a slow node is
        // fetched, downloaded, and streamed. Early returns use this same boundary and cannot re-lock the client
        // mutex while their existing guard is still alive.
        let (prepared_receipt, bundle) = match Self::leave_manifest_probe_control_plane(
            receipt,
            client,
            operation,
            !candidates.is_empty(),
            ca_bundle_path,
        ) {
            Ok(value) => value,
            Err(receipt) => return Ok(receipt),
        };
        receipt = prepared_receipt;
        // A single call over all candidates reported only the final failure and hid which candidate
        // produced it, which is the reading this probe is run for. The loop stops at the first
        // candidate that answers with a manifest.
        let note = |word: &str, status: Option<u16>| match status {
            Some(code) => format!("{word}/{code}"),
            None => word.to_owned(),
        };
        let mut attempts: Vec<String> = Vec::new();
        // The client that fetched the manifest is consumed by the fetch, so the node and authorization that
        // answered are kept here and a client over them drives the bounded chunk download below.
        let mut successful: Option<(sc_cdn::CdnCandidate, sc_cdn::CandidateAuthorization)> = None;
        // The shape of the URL each attempt actually sends, without any value from it: the number of path
        // segments, the length of the last segment and the query's length. A missing token or request code
        // shows up here.
        let mut url_shapes: Vec<String> = Vec::new();
        let mut fetched: Option<Vec<u8>> = None;
        let mut last: Option<(&'static str, Option<u16>, Option<String>)> = None;
        let mut authorizations = authorizations.into_iter();
        for candidate in candidates.into_iter() {
            let Some(authorization) = authorizations.next() else {
                break;
            };
            if overrides.single_attempt && !attempts.is_empty() {
                break;
            }
            let label = candidate.id().to_owned();
            // A user-agent override is diagnostic input only. A normal probe sends the CDN client's own
            // identity and never impersonates another implementation.
            for user_agent in std::iter::once(None) {
                let profile = if user_agent.is_some() {
                    "overrideua"
                } else {
                    "ownua"
                };
                let attempt_label = format!("{label}-{profile}");
                let Ok(http) = sc_cdn::TlsHttpClient::from_pem_bundle(
                    &bundle,
                    sc_cdn::TlsHttpClientConfig::default(),
                ) else {
                    attempts.push(format!("{attempt_label}:trust_bundle"));
                    break;
                };
                let http = fence_isolated_http_client(
                    self.cdn_transport.as_ref(),
                    probe_transport_generation,
                    http,
                );
                let single = sc_cdn::DepotAccess {
                    app_id: sc_types::AppId::new(u64::from(app_id)),
                    depot_id: sc_types::DepotId::new(u64::from(depot_id)),
                    manifest_id: sc_types::ManifestId::new(manifest_id),
                    depot_key,
                    manifest_request_code: request_code,
                    candidates: vec![candidate.clone()],
                    candidate_authorizations: vec![authorization.clone()],
                };
                let config = sc_cdn::CdnConfig {
                    proxy: match overrides.proxy {
                        Some((host, port)) => sc_cdn::ProxyPolicy::Http {
                            host: host.to_owned(),
                            port,
                            authorization: None,
                        },

                        None => sc_cdn::ProxyPolicy::Direct,
                    },
                    // The pinned reference carries the token in the query string and nowhere else.
                    auth_placement: sc_cdn::AuthPlacement::Query,
                    omit_connection_close: true,
                    user_agent_override: user_agent,
                    // A refused IPv6 edge must not decide the request before the IPv4 one is tried.
                    prefer_ipv4: true,
                    ..sc_cdn::CdnConfig::default()
                };
                let mut cdn = match sc_cdn::CdnClient::new(
                    http,
                    OperatorTrustProfile,
                    sc_cdn::NoAuthorizationRefresh,
                    single,
                    config,
                ) {
                    Ok(client) => client,
                    Err(error) => {
                        let (word, status, _) = describe_cdn_error(&error);
                        attempts.push(format!("{attempt_label}:{}", note(word, status)));
                        last = Some((word, status, None));
                        continue;
                    }
                };
                if let Ok(url) = cdn.preview_manifest_url(0) {
                    // A diagnostic may hand this exact URL to an independent HTTP implementation, so the
                    // shape report and the replay describe the same request. The file holds the token and
                    // the request code, so nothing reads it back into any output.
                    if let Some(path) = overrides.url_out {
                        let _ = std::fs::write(path, url.as_bytes());
                    }
                    let (scheme, rest) = url.split_once("://").unwrap_or(("", ""));
                    let authority_end = rest.find('/').unwrap_or(rest.len());
                    let target = &rest[authority_end..];
                    let (path, query) = target.split_once('?').unwrap_or((target, ""));
                    url_shapes.push(format!(
                        "{attempt_label} scheme={scheme} segments={} last_len={} query_len={}",
                        path.split('/').filter(|part| !part.is_empty()).count(),
                        path.rsplit('/').next().map_or(0, str::len),
                        query.len()
                    ));
                }
                match tokio::task::spawn_blocking(move || cdn.fetch_manifest()).await {
                    Ok(Ok(value)) => {
                        attempts.push(format!("{attempt_label}:ok"));
                        successful = Some((candidate.clone(), authorization.clone()));
                        fetched = Some(value);
                        break;
                    }
                    Ok(Err(error)) => {
                        let (word, status, failure) = describe_cdn_error(&error);
                        attempts.push(format!("{attempt_label}:{}", note(word, status)));
                        last = Some((word, status, failure));
                    }
                    Err(_) => {
                        attempts.push(format!("{attempt_label}:join_failed"));
                        last = Some(("blocking_task_failed", None, None));
                    }
                }
            }
            if fetched.is_some() {
                break;
            }
        }
        receipt.url_shapes = url_shapes;
        if fetched.is_none() && !overrides.single_attempt {
            // One node answers for a dozen addresses and an edge among them can refuse, so the same request
            // is tried against each address of one node until one of them returns a manifest.
            if let Some((failover_candidate, failover_authorization)) = failover_parts {
                let mut addresses: Vec<std::net::IpAddr> = Vec::new();
                {
                    use std::net::ToSocketAddrs;
                    if let Ok(resolved) = (failover_candidate.host(), 80_u16).to_socket_addrs() {
                        for address in resolved {
                            addresses.push(address.ip());
                        }
                    }
                }
                addresses.sort();
                addresses.dedup();
                addresses.sort_by_key(|address| !address.is_ipv4());
                addresses.truncate(8);
                // Which addresses this walk tried, so the set can be compared with the one the reference used.
                // Edge addresses are not secrets; the URL, token and request code still never appear.
                receipt.addresses_tried = addresses.iter().map(ToString::to_string).collect();
                // A refusal can come from the route a single connection took, not from the address, so each
                // address is tried twice before the walk gives up on it.
                for round in 0..2_u32 {
                    for (position, address) in addresses.iter().copied().enumerate() {
                        let label = format!("{}-addr{position}r{round}", failover_candidate.id());
                        let Ok(http) = sc_cdn::TlsHttpClient::from_pem_bundle(
                            &bundle,
                            sc_cdn::TlsHttpClientConfig::default(),
                        ) else {
                            attempts.push(format!("{label}:trust_bundle"));
                            break;
                        };
                        let http = fence_isolated_http_client(
                            self.cdn_transport.as_ref(),
                            probe_transport_generation,
                            http,
                        );
                        let single = sc_cdn::DepotAccess {
                            app_id: sc_types::AppId::new(u64::from(app_id)),
                            depot_id: sc_types::DepotId::new(u64::from(depot_id)),
                            manifest_id: sc_types::ManifestId::new(manifest_id),
                            depot_key,
                            manifest_request_code: request_code,
                            candidates: vec![failover_candidate.clone()],
                            candidate_authorizations: vec![failover_authorization.clone()],
                        };
                        let config = sc_cdn::CdnConfig {
                            proxy: match overrides.proxy {
                                Some((host, port)) => sc_cdn::ProxyPolicy::Http {
                                    host: host.to_owned(),
                                    port,
                                    authorization: None,
                                },

                                None => sc_cdn::ProxyPolicy::Direct,
                            },
                            auth_placement: sc_cdn::AuthPlacement::Query,
                            omit_connection_close: true,
                            address_override: Some(address),
                            prefer_ipv4: true,
                            ..sc_cdn::CdnConfig::default()
                        };
                        let mut cdn = match sc_cdn::CdnClient::new(
                            http,
                            OperatorTrustProfile,
                            sc_cdn::NoAuthorizationRefresh,
                            single,
                            config,
                        ) {
                            Ok(client) => client,
                            Err(error) => {
                                let (word, status, _) = describe_cdn_error(&error);
                                attempts.push(format!("{label}:{}", note(word, status)));
                                continue;
                            }
                        };
                        match tokio::task::spawn_blocking(move || cdn.fetch_manifest()).await {
                            Ok(Ok(value)) => {
                                attempts.push(format!("{label}:ok"));
                                fetched = Some(value);
                                break;
                            }
                            Ok(Err(error)) => {
                                let (word, status, failure) = describe_cdn_error(&error);
                                attempts.push(format!("{label}:{}", note(word, status)));
                                last = Some((word, status, failure));
                            }
                            Err(_) => attempts.push(format!("{label}:join_failed")),
                        }
                    }
                    if fetched.is_some() {
                        break;
                    }
                }
            }
        }
        receipt.attempts = attempts;
        let Some(bytes) = fetched else {
            if let Some((word, status, failure)) = last {
                receipt.cdn_error = Some(word);
                receipt.cdn_status = status;
                receipt.cdn_failure = failure;
            }
            receipt.cause = Some(AccountContentProbeCause::TransportIo);
            return Ok(receipt);
        };
        receipt.received_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        receipt.sha256_hex = sc_depot::hex_lower(&sc_depot::received_bytes_sha256(&bytes));

        let identity = sc_depot::ContentManifestIdentity {
            app_id: sc_types::AppId::new(u64::from(app_id)),
            depot_id: sc_types::DepotId::new(u64::from(depot_id)),
            manifest_id: sc_types::ManifestId::new(manifest_id),
        };
        match sc_depot::parse_downloaded_manifest(
            identity,
            &bytes,
            sc_depot::ManifestContainerLimits::default(),
            sc_depot::ContentManifestDecodeLimits::default(),
            sc_depot::ContentManifestLimits::default(),
            Some(&depot_key),
        ) {
            Ok(summary) => {
                receipt.files = summary.files;
                receipt.chunks = summary.chunks;
                receipt.chunks_with_crc = summary.chunks_with_crc;
                receipt.chunks_without_crc = summary.chunks_without_crc;
                // A bounded sample of the manifest's chunks is fetched through the node that answered, so the
                // checksum counts below come from received bytes rather than from coverage alone. Chunks the
                // ceiling leaves out stay counted as missing, never as verified.
                receipt.crc_absent = summary.chunks_without_crc;
                receipt.crc_missing = summary.chunks_with_crc;
                if let Some((chunk_candidate, chunk_authorization)) =
                    successful.as_ref().filter(|_| !overrides.single_attempt)
                {
                    if let Ok(container) = sc_depot::extract_manifest_container(
                        &bytes,
                        sc_depot::ManifestContainerLimits::default(),
                    ) {
                        if let Ok(validated) = sc_depot::decode_content_manifest_envelope_with_key(
                            identity,
                            &container,
                            sc_depot::ContentManifestDecodeLimits::default(),
                            sc_depot::ContentManifestLimits::default(),
                            Some(&depot_key),
                        ) {
                            let expected: Vec<ExpectedChunk> = validated
                                .files()
                                .iter()
                                .flat_map(|file| file.chunks().iter())
                                .map(|chunk| ExpectedChunk {
                                    id: chunk.id(),
                                    compressed_size: chunk.size_compressed(),
                                    checksum: chunk.crc(),
                                    uncompressed_size: chunk.size_original(),
                                })
                                .collect();
                            let limits = ChunkDownloadLimits {
                                max_chunks: PROBE_CHUNK_SAMPLE,
                                max_attempts_per_chunk: 2,
                            };
                            if let Ok(http) = sc_cdn::TlsHttpClient::from_pem_bundle(
                                &bundle,
                                sc_cdn::TlsHttpClientConfig::default(),
                            ) {
                                let http = fence_isolated_http_client(
                                    self.cdn_transport.as_ref(),
                                    probe_transport_generation,
                                    http,
                                );
                                let single = sc_cdn::DepotAccess {
                                    app_id: sc_types::AppId::new(u64::from(app_id)),
                                    depot_id: sc_types::DepotId::new(u64::from(depot_id)),
                                    manifest_id: sc_types::ManifestId::new(manifest_id),
                                    depot_key,
                                    manifest_request_code: request_code,
                                    candidates: vec![chunk_candidate.clone()],
                                    candidate_authorizations: vec![chunk_authorization.clone()],
                                };
                                let config = sc_cdn::CdnConfig {
                                    proxy: match overrides.proxy {
                                        Some((host, port)) => sc_cdn::ProxyPolicy::Http {
                                            host: host.to_owned(),
                                            port,
                                            authorization: None,
                                        },
                                        None => sc_cdn::ProxyPolicy::Direct,
                                    },
                                    auth_placement: sc_cdn::AuthPlacement::Query,
                                    omit_connection_close: true,
                                    prefer_ipv4: true,
                                    ..sc_cdn::CdnConfig::default()
                                };
                                if let Ok(mut client) = sc_cdn::CdnClient::new(
                                    http,
                                    OperatorTrustProfile,
                                    sc_cdn::NoAuthorizationRefresh,
                                    single,
                                    config,
                                ) {
                                    let chunks = expected.clone();
                                    // The batch reports its stages on a bus, and this run counts what a
                                    // subscriber would have seen, so the live path exercises the events a
                                    // frontend will render from.
                                    let content_bus = sc_runtime::EventBus::new(16).ok();
                                    let mut content_events =
                                        content_bus.as_ref().map(|bus| bus.subscribe());
                                    let bus_for_task = content_bus.clone();
                                    let download =
                                        tokio::task::spawn_blocking(move || match bus_for_task {
                                            Some(bus) => {
                                                crate::download_expected_chunks_with_events(
                                                    &mut |chunk: &ExpectedChunk| {
                                                        let payload = client
                                                            .fetch_chunk(
                                                                chunk.id,
                                                                chunk.compressed_size,
                                                            )
                                                            .map_err(|error| {
                                                                sc_download::DownloadError::Source(
                                                                    error.to_string(),
                                                                )
                                                            })?;
                                                        // The manifest states no compression and its checksum covers the
                                                        // decompressed payload, so this decrypts, decompresses by the
                                                        // payload's own magic and verifies that checksum, in the order
                                                        // the reference uses.
                                                        sc_depot::decode_self_describing_chunk(
                                                            &payload,
                                                            chunk.uncompressed_size,
                                                            chunk.checksum,
                                                            &depot_key,
                                                            sc_depot::DecodeLimits::default(),
                                                        )
                                                        .map_err(|error| {
                                                            sc_download::DownloadError::Source(
                                                                error.to_string(),
                                                            )
                                                        })
                                                    },
                                                    &chunks,
                                                    limits,
                                                    &bus,
                                                )
                                            }
                                            None => crate::download_expected_chunks(
                                                &mut |chunk: &ExpectedChunk| {
                                                    let payload = client
                                                        .fetch_chunk(
                                                            chunk.id,
                                                            chunk.compressed_size,
                                                        )
                                                        .map_err(|error| {
                                                            sc_download::DownloadError::Source(
                                                                error.to_string(),
                                                            )
                                                        })?;
                                                    sc_depot::decode_self_describing_chunk(
                                                        &payload,
                                                        chunk.uncompressed_size,
                                                        chunk.checksum,
                                                        &depot_key,
                                                        sc_depot::DecodeLimits::default(),
                                                    )
                                                    .map_err(|error| {
                                                        sc_download::DownloadError::Source(
                                                            error.to_string(),
                                                        )
                                                    })
                                                },
                                                &chunks,
                                                limits,
                                            ),
                                        })
                                        .await;
                                    if let Some(receiver) = content_events.as_mut() {
                                        while receiver.try_recv().is_ok() {
                                            receipt.content_events =
                                                receipt.content_events.saturating_add(1);
                                        }
                                    }
                                    match download {
                                        Ok(Ok(report)) => {
                                            // The manifest's chunk checksum is the Adler-32 of the decompressed
                                            // payload, after decryption, so comparing the bytes as fetched would be
                                            // the wrong question: until decompression is wired in, every fetched
                                            // chunk is reported as missing and the flag says why.
                                            // The payload was decrypted and decompressed before the comparison,
                                            // so these counts use the manifest's own rule - the Adler-32 of the
                                            // decompressed bytes - and chunks the ceiling left out stay missing.
                                            receipt.crc_matched = report.matched;
                                            receipt.crc_mismatched = report.mismatched;
                                            receipt.crc_absent = report.absent;
                                            receipt.crc_missing =
                                                report.not_fetched.saturating_add(
                                                    report.downloaded.saturating_sub(
                                                        report
                                                            .matched
                                                            .saturating_add(report.mismatched)
                                                            .saturating_add(report.absent),
                                                    ),
                                                );
                                            receipt.chunk_checksum_verified = true;
                                            receipt.chunks_downloaded = report.downloaded;
                                            receipt.chunk_bytes = report.bytes;
                                            receipt.chunks_not_fetched = report.not_fetched;
                                        }
                                        Ok(Err(error)) => {
                                            receipt.chunk_phase_error =
                                                Some(describe_download_error(&error));
                                        }
                                        Err(_) => {
                                            receipt.chunk_phase_error =
                                                Some("blocking_task_failed");
                                        }
                                    }
                                    // The same node and key then drive the streaming reader over a bounded
                                    // range of the manifest's first file, so the Range and cache paths run
                                    // on real payloads. The stream's cache is in memory: nothing is written.
                                    let model =
                                        sc_depot::validated_to_download_manifest(&validated);
                                    if let Some(file) = model
                                        .files
                                        .into_iter()
                                        .find(|file| !file.chunks.is_empty() && file.size > 0)
                                    {
                                        if let Ok(http) = sc_cdn::TlsHttpClient::from_pem_bundle(
                                            &bundle,
                                            sc_cdn::TlsHttpClientConfig::default(),
                                        ) {
                                            let http = fence_isolated_http_client(
                                                self.cdn_transport.as_ref(),
                                                probe_transport_generation,
                                                http,
                                            );
                                            let stream_access = sc_cdn::DepotAccess {
                                                app_id: sc_types::AppId::new(u64::from(app_id)),
                                                depot_id: sc_types::DepotId::new(u64::from(
                                                    depot_id,
                                                )),
                                                manifest_id: sc_types::ManifestId::new(manifest_id),
                                                depot_key,
                                                manifest_request_code: request_code,
                                                candidates: vec![chunk_candidate.clone()],
                                                candidate_authorizations: vec![
                                                    chunk_authorization.clone()
                                                ],
                                            };
                                            let stream_config = sc_cdn::CdnConfig {
                                                proxy: match overrides.proxy {
                                                    Some((host, port)) => {
                                                        sc_cdn::ProxyPolicy::Http {
                                                            host: host.to_owned(),
                                                            port,
                                                            authorization: None,
                                                        }
                                                    }
                                                    None => sc_cdn::ProxyPolicy::Direct,
                                                },
                                                auth_placement: sc_cdn::AuthPlacement::Query,
                                                omit_connection_close: true,
                                                prefer_ipv4: true,
                                                ..sc_cdn::CdnConfig::default()
                                            };
                                            if let Ok(client) = sc_cdn::CdnClient::new(
                                                http,
                                                OperatorTrustProfile,
                                                sc_cdn::NoAuthorizationRefresh,
                                                stream_access.clone(),
                                                stream_config.clone(),
                                            ) {
                                                // The same inputs rebuild a client if the pool ever needs a
                                                // second one; this probe reads one bounded range, so it in
                                                // practice stays on the client built here.
                                                let stream_roots = bundle.clone();
                                                let stream_transport = self.cdn_transport.clone();
                                                let stream_transport_generation =
                                                    probe_transport_generation;
                                                let stream_base_access = stream_access.clone();
                                                let builder: crate::cdn_chunk_source::CdnClientBuilder<
                                                    sc_cdn::TlsHttpClient,
                                                    OperatorTrustProfile,
                                                    sc_cdn::NoAuthorizationRefresh,
                                                > = Box::new(move |rotation: usize| {
                                                    let mut stream_access = stream_base_access.clone();
                                                    stream_access.rotate(rotation);
                                                    let http = sc_cdn::TlsHttpClient::from_pem_bundle(
                                                        stream_roots.as_slice(),
                                                        sc_cdn::TlsHttpClientConfig::default(),
                                                    )
                                                    .map(|http| {
                                                        fence_isolated_http_client(
                                                            stream_transport.as_ref(),
                                                            stream_transport_generation,
                                                            http,
                                                        )
                                                    })
                                                    .map_err(|_| {
                                                        sc_download::DownloadError::SourcePermanent(
                                                            "the trust bundle is not usable".to_owned(),
                                                        )
                                                    })?;
                                                    sc_cdn::CdnClient::new(
                                                        http,
                                                        OperatorTrustProfile,
                                                        sc_cdn::NoAuthorizationRefresh,
                                                        stream_access.clone(),
                                                        stream_config.clone(),
                                                    )
                                                    .map_err(|_| {
                                                        sc_download::DownloadError::SourcePermanent(
                                                            "the CDN client could not be built"
                                                                .to_owned(),
                                                        )
                                                    })
                                                });
                                                let source = crate::DecodingCdnSource::new(
                                                    client, depot_key, builder,
                                                );
                                                let wanted = file.size.min(PROBE_STREAM_BYTES);
                                                if let Ok(stream) = sc_stream::RangeStream::new(
                                                    file,
                                                    crate::SourceChunkReader::new(source, 1),
                                                    PROBE_STREAM_CACHE_BYTES,
                                                ) {
                                                    let mut buffer = vec![
                                                        0_u8;
                                                        usize::try_from(wanted)
                                                            .unwrap_or(0)
                                                    ];
                                                    receipt.stream_bytes_read = stream
                                                        .read_at(0, &mut buffer)
                                                        .map(|count| {
                                                            u64::try_from(count).unwrap_or(0)
                                                        })
                                                        .unwrap_or(0);
                                                    let stats = stream.cache_stats();
                                                    receipt.stream_cache_hits = stats.hits;
                                                    receipt.stream_cache_misses = stats.misses;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                receipt.signature_bytes = summary.signature_bytes;
                receipt.filenames_encrypted = summary.filenames_encrypted;
            }
            Err(error) => {
                receipt.cause = Some(AccountContentProbeCause::Protocol);
                // Which stage refused the bytes, as a reason word with nothing from the document in it.
                receipt.parse_error = Some(sc_depot::downloaded_manifest_rejection(&error));
                // A name the decoder refused is described by its shape, never by its bytes.
                if let sc_depot::DownloadedManifestError::Manifest(
                    sc_depot::ContentManifestError::InvalidChunkLayout {
                        reason,
                        file_size,
                        offset,
                        size_original,
                        size_compressed,
                        ..
                    },
                ) = &error
                {
                    receipt.parse_error_shape = Some(format!(
                        "{reason} file_size={file_size} offset={offset} size_original={size_original} size_compressed={size_compressed}"
                    ));
                }
                if let sc_depot::DownloadedManifestError::Manifest(
                    sc_depot::ContentManifestError::FilenameDecryption(
                        sc_depot::FilenameDecryptError::InvalidBase64(shape),
                    ),
                ) = &error
                {
                    receipt.parse_error_shape = Some(format!(
                        "len={} alnum={} plus_slash={} minus_underscore={} padding={} whitespace={} nul={} other={} trailing_nul={} mod4={}",
                        shape.length,
                        shape.alnum,
                        shape.plus_or_slash,
                        shape.minus_or_underscore,
                        shape.padding,
                        shape.whitespace,
                        shape.nul,
                        shape.other,
                        shape.trailing_nul,
                        shape.length_mod_four
                    ));
                }
            }
        }
        Ok(receipt)
    }

    /// Crosses from the probe's CM control plane into its CDN data plane.
    ///
    /// Reading counters through the guard already in hand avoids the self-deadlock caused by re-locking
    /// `self.client` on an early return. Both guards are then released before even the local CA read, which also
    /// guarantees that slow filesystem or CDN work cannot block a host-scheduled heartbeat.
    #[allow(clippy::result_large_err)]
    fn leave_manifest_probe_control_plane(
        mut receipt: ManifestReceipt,
        client: tokio::sync::MutexGuard<'_, AsyncCmClient<C>>,
        operation: OperationGuard<'_>,
        has_candidates: bool,
        ca_bundle_path: &str,
    ) -> Result<(ManifestReceipt, Vec<u8>), ManifestReceipt> {
        let counters = client.counters();
        drop(client);
        drop(operation);
        if !has_candidates {
            receipt.cause = Some(AccountContentProbeCause::Protocol);
            receipt.counters = counters;
            return Err(receipt);
        }
        let Ok(ca_bundle) = std::fs::read(ca_bundle_path) else {
            receipt.cause = Some(AccountContentProbeCause::Protocol);
            receipt.counters = counters;
            return Err(receipt);
        };
        receipt.counters = counters;
        Ok((receipt, ca_bundle))
    }

    /// Requests one Depot decryption key and reports whether it was granted.
    ///
    /// This is the entitlement test the data plane needs: a granted key proves the account may read
    /// that Depot, and the key is the input the real Manifest and download paths require. The request
    /// is the same typed call a working client makes, so a refusal here is an entitlement answer rather
    /// than a framing question.
    /// Resolves one App/Depot pair into a usable, authorized target.
    ///
    /// This is the operational counterpart of the diagnostics probes: instead of reporting facts about a run,
    /// it returns the material a download needs - the decoded manifest, the Depot key, and the authorized CDN
    /// candidates - and keeps it inside this process. Every failure names the stage it stopped at and carries
    /// Steam's result code, never material.
    pub async fn resolve_content_target(
        &self,
        app_id: u32,
        depot_id: u32,
        ca_bundle_path: &str,
    ) -> Result<crate::ContentTarget, crate::ContentResolutionError> {
        // The cheap guard comes first: a host with no session should not need a readable bundle to learn that.
        if self.state() != ConnectionState::Authenticated {
            return Err(crate::ContentResolutionError {
                stage: crate::ContentResolutionStage::NotAuthenticated,
                result: None,
                cdn: None,
                manifest: None,
            });
        }
        let Ok(bundle) = std::fs::read(ca_bundle_path) else {
            // The bundle is the one ManifestFetch input that is local: a failure here is a caller input, not a
            // CDN answer, so the reason word says which of the two the stage means.
            return Err(crate::ContentResolutionError {
                stage: crate::ContentResolutionStage::ManifestFetch,
                result: None,
                cdn: Some(crate::CdnFailure {
                    kind: "trust_bundle_unreadable",
                    http_status: None,
                }),
                manifest: None,
            });
        };
        self.resolve_content_target_with_roots(app_id, depot_id, &bundle)
            .await
    }

    /// Resolves one App/Depot pair with trust roots supplied as PEM bytes.
    ///
    /// A platform whose trust store is not a file - Android keeps one PEM file per certificate - passes the
    /// bundle it assembled, so the same bytes serve the CM route, the CDN route, and the chunk fetches.
    /// The manifest identity comes from the App's own product info, which is the shape a caller that knows
    /// only an App and a depot has; a caller that already holds an identity passes it through
    /// [`Self::resolve_content_target_with_manifest`].
    pub async fn resolve_content_target_with_roots(
        &self,
        app_id: u32,
        depot_id: u32,
        trust_roots_pem: &[u8],
    ) -> Result<crate::ContentTarget, crate::ContentResolutionError> {
        self.resolve_content_target_with_manifest(app_id, depot_id, None, trust_roots_pem)
            .await
    }

    /// Resolves one App/Depot pair, taking a manifest identity the caller already holds when it has one.
    ///
    /// A published-file host resolves a Workshop item to the item's own content identity before it starts a
    /// download - the item's own content file, paired with the consumer App and the depot that App names for
    /// its Workshop content - and that identity is what the download fetches. It is also the one identity the
    /// App's product info cannot state: a consumer App's `depots/workshopdepot` names the App itself, and its
    /// numeric depots each declare their own public branch manifest, so a read of
    /// `depots/<workshopdepot>/manifests/<branch>/gid` can only ever be absent. A supplied non-zero
    /// `manifest_id` is therefore used as it stands, and the product-info read happens only when the caller
    /// stated none, where its own result is the answer. Nothing else about the read changes: the Depot Key,
    /// the Manifest Request Code, the CDN candidates, and the decode all key off the same identity.
    pub(crate) fn content_generation(&self) -> u64 {
        self.startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .content_generation
    }

    pub(crate) fn invalidate_startup_content(&self) {
        let mut cache = self
            .startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.content_generation = cache.content_generation.wrapping_add(1);
        cache.content_servers = None;
        cache.cdn_tokens.clear();
    }

    pub(crate) async fn advance_content_access(
        &self,
        exhausted: &crate::ContentTarget,
        observer: crate::session_download::PreparationObserver,
    ) -> Result<Option<crate::ContentTarget>, crate::ContentResolutionError> {
        use crate::content_target::{
            ContentResolutionError as Failure, ContentResolutionStage as Stage,
        };
        let Some(mut continuation) = exhausted.continuation().cloned() else {
            return Ok(None);
        };
        let transport_generation = self
            .cdn_transport
            .as_ref()
            .map_or(0, |value| value.generation());
        if self.content_generation() != continuation.session_generation
            || transport_generation != continuation.transport_generation
        {
            return Err(Failure {
                stage: Stage::SessionGenerationLost,
                result: None,
                cdn: None,
                manifest: None,
            });
        }
        // Exhausting the old directory's bounded host budget still earns exactly one live directory refresh.
        // The refreshed window has its own hosts-per-window budget below; without this transition the old cap
        // made the refresh branch unreachable on a full directory.
        if continuation.attempted_hosts >= continuation.max_hosts
            && !continuation.directory_refreshed
        {
            continuation.next_host = continuation.remaining.len();
        }
        let identity = exhausted.identity();
        let app_id = u32::try_from(u64::from(identity.app_id)).unwrap_or(0);
        let depot_id = u32::try_from(u64::from(identity.depot_id)).unwrap_or(0);
        let operation = self.begin_operation("advance_content_access").await;
        let mut client = self.client.lock().await;
        if continuation.next_host >= continuation.remaining.len()
            && !continuation.directory_refreshed
        {
            continuation.directory_refreshed = true;
            let servers = client
                .get_content_servers(0, crate::candidate_authorization::CDN_DIRECTORY_MAX_RECORDS)
                .await
                .map_err(|error| {
                    control_plane_resolution_failure(
                        Stage::ContentServers,
                        AccountContentProbeStage::PicsAccessToken,
                        error,
                    )
                })?;
            if self.content_generation() != continuation.session_generation
                || self
                    .cdn_transport
                    .as_ref()
                    .map_or(0, |value| value.generation())
                    != continuation.transport_generation
            {
                return Err(Failure {
                    stage: Stage::SessionGenerationLost,
                    result: None,
                    cdn: None,
                    manifest: None,
                });
            }
            {
                let mut cache = self
                    .startup_cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if cache.content_generation == continuation.session_generation {
                    cache.content_servers = Some(TimedValue {
                        value: servers.clone(),
                        stored_at: Instant::now(),
                    });
                }
            }
            let (indices, _) = eligible_content_server_indices(&servers, app_id);
            let known = continuation
                .remaining
                .iter()
                .flat_map(|host| {
                    host.candidates.iter().map(
                        move |(_, transport_host, request_authority, scheme, _)| {
                            (
                                host.token_host.clone(),
                                transport_host.clone(),
                                request_authority.clone(),
                                *scheme,
                            )
                        },
                    )
                })
                .collect::<Vec<_>>();
            continuation.remaining.extend(
                content_server_authorization_plan(&servers, indices)
                    .into_iter()
                    .filter_map(|(token_host, records)| {
                        let candidates = records
                            .into_iter()
                            .flat_map(|(index, target, schemes)| {
                                let token_host = token_host.clone();
                                let known = known.clone();
                                schemes.into_iter().filter_map(move |scheme| {
                                    let identity = (
                                        token_host.clone(),
                                        target.transport_host.clone(),
                                        target.request_authority.clone(),
                                        scheme,
                                    );
                                    if known.contains(&identity) {
                                        return None;
                                    }
                                    let label = match scheme {
                                        sc_cdn::CandidateScheme::Https => {
                                            format!("cdn-refresh-{index}-https")
                                        }
                                        sc_cdn::CandidateScheme::Http => {
                                            format!("cdn-refresh-{index}-http")
                                        }
                                    };
                                    Some((
                                        label,
                                        target.transport_host.clone(),
                                        target.request_authority.clone(),
                                        scheme,
                                        u32::try_from(index).unwrap_or(u32::MAX),
                                    ))
                                })
                            })
                            .collect::<Vec<_>>();
                        (!candidates.is_empty()).then_some(crate::content_target::PendingCdnHost {
                            token_host,
                            candidates,
                        })
                    }),
            );
            continuation.max_hosts = continuation
                .attempted_hosts
                .saturating_add(continuation.hosts_per_window)
                .min(crate::candidate_authorization::CDN_AUTHORIZATION_MAX_DISTINCT_HOSTS);
        }
        if continuation.next_host >= continuation.remaining.len() {
            return Ok(None);
        }
        let mut candidates = Vec::new();
        let mut authorizations = Vec::new();
        let mut added = 0_usize;
        let mut attempted_in_window = 0_usize;
        while continuation.next_host < continuation.remaining.len()
            && continuation.attempted_hosts < continuation.max_hosts
        {
            if attempted_in_window >= continuation.hosts_per_window {
                if added != 0 {
                    break;
                }
                attempted_in_window = 0;
            }
            let host = continuation.remaining[continuation.next_host].clone();
            continuation.next_host = continuation.next_host.saturating_add(1);
            continuation.attempted_hosts = continuation.attempted_hosts.saturating_add(1);
            attempted_in_window = attempted_in_window.saturating_add(1);
            let token_cache_key = (app_id, depot_id, host.token_host.clone());
            let now_epoch_seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(u64::MAX);
            let cached_token = {
                let cache = self
                    .startup_cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (cache.content_generation == continuation.session_generation)
                    .then(|| cache.cdn_tokens.get(&token_cache_key))
                    .flatten()
                    .filter(|entry| entry.is_usable_at(now_epoch_seconds))
                    .map(|entry| (entry.token.clone(), entry.expires_at_epoch_seconds as u32))
            };
            let (token, expiry) = match cached_token {
                Some(value) => value,
                None => match client
                    .get_cdn_auth_token(app_id, depot_id, &host.token_host)
                    .await
                {
                    Ok(value) => {
                        let mut cache = self
                            .startup_cache
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if cache.content_generation == continuation.session_generation {
                            StartupCache::prune_to_bound(
                                &mut cache.cdn_tokens,
                                self.operational_policy.startup_cache_entries,
                            );
                            cache.cdn_tokens.insert(
                                token_cache_key,
                                ExpiringToken {
                                    token: value.0.clone(),
                                    expires_at_epoch_seconds: u64::from(value.1),
                                },
                            );
                        }
                        value
                    }
                    Err(error) if is_candidate_cdn_auth_failure(&error) => continue,
                    Err(error) => {
                        return Err(control_plane_resolution_failure(
                            Stage::ContentServers,
                            AccountContentProbeStage::PicsAccessToken,
                            error,
                        ));
                    }
                },
            };
            let Ok(secret) = sc_cdn::Secret::new(token.expose_secret().to_owned()) else {
                continue;
            };
            let mut host_added = false;
            for (label, transport_host, request_authority, scheme, rank) in host.candidates {
                let Ok(candidate) = sc_cdn::CdnCandidate::new(&label, transport_host, "", rank)
                    .and_then(|candidate| candidate.with_request_authority(request_authority))
                else {
                    continue;
                };
                let Ok(authorization) =
                    sc_cdn::CandidateAuthorization::new(&label, Some(secret.clone()), Some(expiry))
                else {
                    continue;
                };
                candidates.push(candidate.with_scheme(scheme));
                authorizations.push(authorization);
                host_added = true;
            }
            if host_added {
                added = added.saturating_add(1);
                continuation.authorized_hosts = continuation.authorized_hosts.saturating_add(1);
            }
        }
        observer(crate::session_download::preparation_stage::CDN_TOKENS_READY);
        drop(client);
        drop(operation);
        if self.content_generation() != continuation.session_generation
            || self
                .cdn_transport
                .as_ref()
                .map_or(0, |value| value.generation())
                != continuation.transport_generation
        {
            return Err(Failure {
                stage: Stage::SessionGenerationLost,
                result: None,
                cdn: None,
                manifest: None,
            });
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        Ok(Some(exhausted.replacement_access(
            candidates,
            authorizations,
            continuation,
        )))
    }

    pub async fn resolve_content_target_with_manifest(
        &self,
        app_id: u32,
        depot_id: u32,
        manifest_id: Option<u64>,
        trust_roots_pem: &[u8],
    ) -> Result<crate::ContentTarget, crate::ContentResolutionError> {
        self.resolve_content_target_with_manifest_observed(
            app_id,
            depot_id,
            manifest_id,
            trust_roots_pem,
            std::sync::Arc::new(|_| {}),
        )
        .await
    }

    pub(crate) async fn resolve_content_target_with_manifest_observed(
        &self,
        app_id: u32,
        depot_id: u32,
        manifest_id: Option<u64>,
        trust_roots_pem: &[u8],
        observer: crate::session_download::PreparationObserver,
    ) -> Result<crate::ContentTarget, crate::ContentResolutionError> {
        use crate::content_target::{
            CdnFailure, ContentResolutionError as Failure, ContentResolutionStage as Stage,
        };
        let operation = self.begin_operation("resolve_content_target").await;
        // Clear the previous run's fallback word before this resolution records its own (or fails before the
        // content-server stage), so a reading never attributes an old filter decision to a later attempt.
        self.record_content_filter_fallback(None);
        if self.state() != ConnectionState::Authenticated {
            return Err(Failure {
                stage: Stage::NotAuthenticated,
                result: None,
                cdn: None,
                manifest: None,
            });
        }
        let content_generation = self
            .startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .content_generation;
        let transport_generation = self
            .cdn_transport
            .as_ref()
            .map_or(0, |transport| transport.generation());
        let mut client = self.client.lock().await;
        // The product-info read is the fallback, not the source: a caller that already holds the identity is
        // asked for nothing, and an item's own manifest is never displaced by the App's branch manifest.
        let from_product_info = if manifest_id.filter(|value| *value != 0).is_some() {
            None
        } else {
            match Self::resolve_depot_manifest(&mut client, app_id, depot_id).await {
                Ok(value) => value,
                Err(error) => {
                    return Err(control_plane_resolution_failure(
                        Stage::ProductInfo,
                        AccountContentProbeStage::PicsProductInfo,
                        error,
                    ))
                }
            }
        };
        let Some(manifest_id) = resolution_manifest_identity(manifest_id, from_product_info) else {
            return Err(Failure {
                stage: Stage::ProductInfo,
                result: None,
                cdn: None,
                manifest: None,
            });
        };
        let (fresh_servers, stale_servers) = content_directory_reading_with_ttls(
            &self
                .startup_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            content_generation,
            self.operational_policy.directory_fresh_ttl,
            self.operational_policy.directory_stale_ttl,
        );
        let servers = match fresh_servers {
            Some(value) => value,
            None => match client
                .get_content_servers(0, crate::candidate_authorization::CDN_DIRECTORY_MAX_RECORDS)
                .await
            {
                Ok(value) => {
                    let mut cache = self
                        .startup_cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if cache.content_generation == content_generation {
                        cache.content_servers = Some(TimedValue {
                            value: value.clone(),
                            stored_at: Instant::now(),
                        });
                    }
                    value
                }
                Err(error) => {
                    let session_generation_lost = is_cm_session_loss(&error);
                    let mapped =
                        map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error);
                    let transient = is_transient_content_directory_failure(mapped.cause);
                    match stale_servers.filter(|_| transient && !session_generation_lost) {
                        Some(value) => value,
                        None => {
                            return Err(Failure {
                                stage: if session_generation_lost {
                                    Stage::SessionGenerationLost
                                } else {
                                    Stage::ContentServers
                                },
                                result: mapped.result,
                                cdn: None,
                                manifest: None,
                            })
                        }
                    }
                }
            },
        };
        observer(crate::session_download::preparation_stage::CONTENT_SERVERS_READY);
        let key_cache_key = (app_id, depot_id);
        let cached_key = self
            .startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .depot_keys
            .get(&key_cache_key)
            .copied();
        let depot_key = match cached_key {
            Some(value) => value,
            None => match client.get_depot_decryption_key(app_id, depot_id).await {
                Ok(value) => {
                    let mut cache = self
                        .startup_cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if cache.content_generation == content_generation {
                        StartupCache::prune_to_bound(
                            &mut cache.depot_keys,
                            self.operational_policy.startup_cache_entries,
                        );
                        cache.depot_keys.insert(key_cache_key, value);
                    }
                    value
                }
                Err(error) => {
                    return Err(control_plane_resolution_failure(
                        Stage::DepotKey,
                        AccountContentProbeStage::PicsAccessToken,
                        error,
                    ))
                }
            },
        };
        observer(crate::session_download::preparation_stage::DEPOT_KEY_READY);
        let manifest_cache_key = sc_storage::ManifestCacheKey {
            app_id: sc_types::AppId::new(u64::from(app_id)),
            depot_id: sc_types::DepotId::new(u64::from(depot_id)),
            manifest_id: sc_types::ManifestId::new(manifest_id),
        };
        let cached_manifest = self.manifest_cache.as_ref().and_then(|cache| {
            load_cached_manifest(
                cache,
                manifest_cache_key,
                app_id,
                depot_id,
                manifest_id,
                depot_key,
            )
        });
        let request_code = if cached_manifest.is_some() {
            // Chunk URLs do not contain a manifest request code. Zero explicitly records that this target came
            // from a fully verified cache hit and prevents request-only material from becoming durable state.
            0
        } else {
            let value = match client
                .get_manifest_request_code(app_id, depot_id, manifest_id)
                .await
            {
                Ok(value) => value,
                Err(error) => return Err(manifest_request_code_resolution_failure(error)),
            };
            observer(crate::session_download::preparation_stage::MANIFEST_REQUEST_CODE_READY);
            value
        };
        let mut candidates = Vec::new();
        let mut authorizations = Vec::new();
        // The selection's redacted fallback word is recorded before anything else can fail, so a reading
        // taken after this resolution - including after one that succeeded on the unfiltered list - can tell
        // that the filter excluded every record and the whole directory was used instead.
        let (indices, filter_fallback) = eligible_content_server_indices(&servers, app_id);
        self.record_content_filter_fallback(filter_fallback);
        // Every CM call this resolution needs happens here, and only its bounded result is kept: one target,
        // token, expiry, and scheme rule per eligible record. The client lock is released before the CDN data
        // plane runs, so a host-scheduled heartbeat, pump, or reconnect can drive the session while the manifest
        // is fetched and decoded. Holding it across that phase is what left the connection idle until the peer
        // closed it, as the diagnostics probe below records for the same reason.
        let authorization_plan = content_server_authorization_plan(&servers, indices);
        let pending_hosts = authorization_plan
            .iter()
            .map(
                |(token_host, records)| crate::content_target::PendingCdnHost {
                    token_host: token_host.clone(),
                    candidates: records
                        .iter()
                        .flat_map(|(index, target, schemes)| {
                            schemes.iter().map(move |scheme| {
                                let label = match scheme {
                                    sc_cdn::CandidateScheme::Https => format!("cdn-{index}-https"),
                                    sc_cdn::CandidateScheme::Http => format!("cdn-{index}-http"),
                                };
                                (
                                    label,
                                    target.transport_host.clone(),
                                    target.request_authority.clone(),
                                    *scheme,
                                    u32::try_from(*index).unwrap_or(u32::MAX),
                                )
                            })
                        })
                        .collect(),
                },
            )
            .collect::<Vec<_>>();
        let mut authorized = Vec::new();
        let mut authorized_hosts = 0_usize;
        let mut attempted_hosts = 0_usize;
        // Reserve the final bounded window for one live directory refresh. The original directory may use the
        // preceding windows only, and the total never exceeds the global distinct-host ceiling.
        let max_hosts = self
            .operational_policy
            .cdn_eager_host_count
            .saturating_mul(
                crate::candidate_authorization::CDN_AUTHORIZATION_MAX_WINDOWS.saturating_sub(1),
            )
            .min(crate::candidate_authorization::CDN_AUTHORIZATION_MAX_DISTINCT_HOSTS);
        let mut next_host = 0_usize;
        let mut first_candidate_auth_failure = None;
        for (host_index, (token_host, records)) in authorization_plan.into_iter().enumerate() {
            if attempted_hosts >= max_hosts
                || (attempted_hosts != 0
                    && attempted_hosts % self.operational_policy.cdn_eager_host_count == 0
                    && authorized_hosts != 0)
                || authorized.len() >= self.operational_policy.cdn_total_authorizations
            {
                break;
            }
            next_host = host_index.saturating_add(1);
            attempted_hosts = attempted_hosts.saturating_add(1);
            let token_cache_key = (app_id, depot_id, token_host.clone());
            let now_epoch_seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(u64::MAX);
            let cached_token = {
                let cache = self
                    .startup_cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (cache.content_generation == content_generation)
                    .then(|| cache.cdn_tokens.get(&token_cache_key))
                    .flatten()
                    .filter(|entry| entry.is_usable_at(now_epoch_seconds))
                    .map(|entry| (entry.token.clone(), entry.expires_at_epoch_seconds as u32))
            };
            let (token, expiry) = match cached_token {
                Some(value) => value,
                None => match client
                    .get_cdn_auth_token(app_id, depot_id, &token_host)
                    .await
                {
                    Ok(value) => {
                        let mut cache = self
                            .startup_cache
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if cache.content_generation == content_generation {
                            StartupCache::prune_to_bound(
                                &mut cache.cdn_tokens,
                                self.operational_policy.startup_cache_entries,
                            );
                            cache.cdn_tokens.insert(
                                token_cache_key,
                                ExpiringToken {
                                    token: value.0.clone(),
                                    expires_at_epoch_seconds: u64::from(value.1),
                                },
                            );
                        }
                        value
                    }
                    Err(error) => {
                        let candidate_specific = is_candidate_cdn_auth_failure(&error);
                        if candidate_specific {
                            let mapped = map_content_probe_error(
                                AccountContentProbeStage::PicsAccessToken,
                                error,
                            );
                            first_candidate_auth_failure.get_or_insert(mapped.result);
                            continue;
                        }
                        return Err(control_plane_resolution_failure(
                            Stage::ContentServers,
                            AccountContentProbeStage::PicsAccessToken,
                            error,
                        ));
                    }
                },
            };
            let Ok(secret) = sc_cdn::Secret::new(token.expose_secret().to_owned()) else {
                continue;
            };
            let mut host_authorized = Vec::new();
            for (index, target, schemes) in records {
                for scheme in schemes {
                    let label = match scheme {
                        sc_cdn::CandidateScheme::Https => format!("cdn-{index}-https"),
                        sc_cdn::CandidateScheme::Http => format!("cdn-{index}-http"),
                    };
                    let Some((candidate, authorization)) = target.candidate(
                        &label,
                        u32::try_from(index).unwrap_or(u32::MAX),
                        scheme,
                        secret.clone(),
                        expiry,
                    ) else {
                        continue;
                    };
                    if authorized.len().saturating_add(host_authorized.len())
                        >= self.operational_policy.cdn_total_authorizations
                    {
                        break;
                    }
                    host_authorized.push((index, candidate, authorization));
                }
            }
            if host_authorized.is_empty() {
                continue;
            }
            authorized.extend(host_authorized);
            authorized_hosts += 1;
            if eager_authorization_complete(
                authorized_hosts,
                self.operational_policy.cdn_eager_host_count,
            ) {
                break;
            }
        }
        observer(crate::session_download::preparation_stage::CDN_TOKENS_READY);
        // Both guards go before the data plane, not just the client lock: a host-scheduled heartbeat takes the
        // operation guard as well (`maintain_heartbeat`), so releasing one alone would still leave the session
        // unable to heartbeat while a slow CDN node is being walked. Nothing below reads session state.
        drop(client);
        drop(operation);
        // Authorization is grouped by token host, but candidates retain the eligible directory order. Without
        // this restoration, interleaved records for one shared host would leapfrog the immediate backup host.
        authorized.sort_by_key(|(index, _, _)| *index);
        for (_, candidate, authorization) in authorized {
            candidates.push(candidate);
            authorizations.push(authorization);
        }
        if candidates.is_empty() {
            // A directory that yielded no record at all is the genuine failure the resolution always reported,
            // and it keeps its own word. The filter's fallback word is used only when the filter itself emptied
            // the eligible set, so a reading separates "filtered to nothing but continued" from a directory
            // that yielded nothing. A directory the filter accepted but that still built no candidate keeps the
            // stage with no CDN word, exactly as it did before the filter existed.
            let kind =
                filter_fallback.or_else(|| servers.is_empty().then_some("no_eligible_candidate"));
            return Err(Failure {
                stage: Stage::ContentServers,
                result: first_candidate_auth_failure.flatten(),
                cdn: kind.map(|kind| CdnFailure {
                    kind,
                    http_status: None,
                }),
                manifest: None,
            });
        }
        if let Some((manifest, expected_file_sha1)) = cached_manifest {
            observer(crate::session_download::preparation_stage::MANIFEST_DECODED);
            let same_generation = self
                .startup_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .belongs_to_content_generation(content_generation);
            if !same_generation {
                return Err(Failure {
                    stage: Stage::SessionGenerationLost,
                    result: None,
                    cdn: None,
                    manifest: None,
                });
            }
            let continuation = crate::content_target::CdnContinuation {
                session_generation: content_generation,
                transport_generation,
                remaining: pending_hosts,
                next_host,
                authorized_hosts,
                attempted_hosts,
                max_hosts,
                hosts_per_window: self.operational_policy.cdn_eager_host_count,
                directory_refreshed: false,
            };
            return Ok(crate::ContentTarget::new_with_file_sha1(
                crate::content_target::content_identity(app_id, depot_id, manifest_id),
                manifest,
                expected_file_sha1,
                depot_key,
                request_code,
                candidates,
                authorizations,
                transport_generation,
            )
            .with_continuation(continuation));
        }

        let continuation = crate::content_target::CdnContinuation {
            session_generation: content_generation,
            transport_generation,
            remaining: pending_hosts,
            next_host,
            authorized_hosts,
            attempted_hosts,
            max_hosts,
            hosts_per_window: self.operational_policy.cdn_eager_host_count,
            directory_refreshed: false,
        };
        let empty_manifest = sc_types::DepotManifest {
            app_id: sc_types::AppId::new(u64::from(app_id)),
            depot_id: sc_types::DepotId::new(u64::from(depot_id)),
            manifest_id: sc_types::ManifestId::new(manifest_id),
            files: Vec::new(),
        };
        let mut manifest_target = crate::ContentTarget::new_with_file_sha1(
            crate::content_target::content_identity(app_id, depot_id, manifest_id),
            empty_manifest,
            std::collections::BTreeMap::new(),
            depot_key,
            request_code,
            candidates,
            authorizations,
            transport_generation,
        )
        .with_continuation(continuation);
        let config = resolution_cdn_config_with_timeouts(
            self.cdn_proxy.as_ref(),
            if self.cdn_proxy.is_some() {
                self.operational_policy.manifest_proxy_network_timeouts
            } else {
                self.operational_policy.manifest_network_timeouts
            },
        );
        let bytes = loop {
            let http = match &self.cdn_transport {
                Some(transport) => transport.client_for_generation(
                    transport_generation,
                    sc_cdn::TlsHttpClientConfig::default(),
                ),
                None => sc_cdn::TlsHttpClient::from_pem_bundle(
                    trust_roots_pem,
                    sc_cdn::TlsHttpClientConfig::default(),
                ),
            };
            let Ok(http) = http else {
                return Err(Failure {
                    stage: Stage::ManifestFetch,
                    result: None,
                    cdn: Some(CdnFailure {
                        kind: "trust_bundle",
                        http_status: None,
                    }),
                    manifest: None,
                });
            };
            let (_, _, _, _, active_candidates, active_authorizations, _) =
                manifest_target.parts_ref();
            let access = sc_cdn::DepotAccess {
                app_id: sc_types::AppId::new(u64::from(app_id)),
                depot_id: sc_types::DepotId::new(u64::from(depot_id)),
                manifest_id: sc_types::ManifestId::new(manifest_id),
                depot_key,
                manifest_request_code: request_code,
                candidates: active_candidates,
                candidate_authorizations: active_authorizations,
            };
            let Ok(mut cdn) = sc_cdn::CdnClient::new(
                http,
                OperatorTrustProfile,
                sc_cdn::NoAuthorizationRefresh,
                access,
                config.clone(),
            ) else {
                return Err(Failure {
                    stage: Stage::ManifestFetch,
                    result: None,
                    cdn: Some(CdnFailure {
                        kind: "cdn_client",
                        http_status: None,
                    }),
                    manifest: None,
                });
            };
            match tokio::task::spawn_blocking(move || cdn.fetch_manifest()).await {
                Ok(Ok(value)) => break value,
                Ok(Err(error)) => {
                    let (kind, http_status, _) = describe_cdn_error(&error);
                    match self
                        .advance_content_access(&manifest_target, observer.clone())
                        .await?
                    {
                        Some(next) => manifest_target = next,
                        None => {
                            return Err(Failure {
                                stage: Stage::ManifestFetch,
                                result: None,
                                cdn: Some(CdnFailure { kind, http_status }),
                                manifest: None,
                            })
                        }
                    }
                }
                Err(_) => {
                    return Err(Failure {
                        stage: Stage::ManifestFetch,
                        result: None,
                        cdn: Some(CdnFailure {
                            kind: "blocking_task_failed",
                            http_status: None,
                        }),
                        manifest: None,
                    })
                }
            }
        };
        observer(crate::session_download::preparation_stage::MANIFEST_FETCHED);

        // Network bytes become durable only after the complete bounded extraction, key-dependent filename
        // decode, structural validation, and identity check succeeds.
        let (manifest, expected_file_sha1) =
            decode_manifest_bytes(app_id, depot_id, manifest_id, depot_key, &bytes)
                .map_err(manifest_decode_failure)?;
        observer(crate::session_download::preparation_stage::MANIFEST_DECODED);
        // The data plane ran without the session locks, so a different account generation may have authenticated
        // while this Manifest was in flight. Authentication alone is insufficient: only the exact generation
        // that supplied this Depot Key and CDN authorization may cache or return the target.
        let same_generation = self
            .startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .belongs_to_content_generation(content_generation);
        if !same_generation {
            return Err(Failure {
                stage: Stage::SessionGenerationLost,
                result: None,
                cdn: None,
                manifest: None,
            });
        }
        if let Some(cache) = &self.manifest_cache {
            if cache.store_manifest(manifest_cache_key, &bytes).is_ok() {
                let _ = enforce_manifest_cache_budget(cache, &self.operational_policy);
            }
        }
        let (_, _, _, _, active_candidates, active_authorizations, _) = manifest_target.parts_ref();
        let continuation = manifest_target
            .continuation()
            .cloned()
            .expect("manifest continuation is attached before fetching");
        Ok(crate::ContentTarget::new_with_file_sha1(
            crate::content_target::content_identity(app_id, depot_id, manifest_id),
            manifest,
            expected_file_sha1,
            depot_key,
            request_code,
            active_candidates,
            active_authorizations,
            transport_generation,
        )
        .with_continuation(continuation))
    }

    pub async fn probe_depot_key(
        &self,
        app_id: u32,
        depot_id: u32,
    ) -> Result<DepotKeyProbe, AccountContentProbeError> {
        let _operation = self.begin_operation("probe_depot_key").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::Licenses,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        let mut probe = DepotKeyProbe {
            app_id,
            depot_id,
            ..DepotKeyProbe::default()
        };
        match client.get_depot_decryption_key(app_id, depot_id).await {
            Ok(key) => {
                probe.granted = key.iter().any(|byte| *byte != 0);
                probe.key_bytes = u32::try_from(key.len()).unwrap_or(u32::MAX);
            }
            Err(error) => {
                let mapped =
                    map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error);
                probe.cause = Some(mapped.cause);
                probe.result = mapped.result;
            }
        }
        probe.counters = client.counters();
        Ok(probe)
    }

    /// Reads one App's AppInfo and reports how a Workshop item resolves to a Depot.
    ///
    /// The published file's own identity, the `workshopdepot` the App names for its UGC, and each depot's
    /// manifest source are reported as identities and reason words. No document text, key, token or content
    /// reaches the receipt.
    /// Asks whether this account's subscription list holds one item.
    ///
    /// One item per call: the answer is read by identity, so a service that answers about another item is
    /// reported as "no answer for this one" rather than being taken as this item's state.
    pub async fn read_published_file_subscription_state(
        &self,
        app_id: u32,
        published_file_id: u64,
        list_type: u32,
    ) -> Result<Option<bool>, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self
            .begin_operation("read_published_file_subscription_state")
            .await;
        if self.state() != ConnectionState::Authenticated || published_file_id == 0 {
            return Err(published_file_guard_error());
        }
        let request = ProtoPublishedFileSubscriptionListRequest {
            app_id,
            published_file_ids: vec![published_file_id],
            list_type,
        };
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.published_file_subscription_list(&request).await {
            Ok(response) => Ok(response
                .files
                .into_iter()
                .find(|answer| answer.published_file_id == published_file_id)
                .map(|answer| answer.in_list)),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Reads one item's app relationships, which is where this account's favourite travels.
    pub async fn read_published_file_app_relationships(
        &self,
        published_file_id: u64,
    ) -> Result<Vec<ProtoPublishedFileAppRelationship>, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self
            .begin_operation("read_published_file_app_relationships")
            .await;
        if self.state() != ConnectionState::Authenticated || published_file_id == 0 {
            return Err(published_file_guard_error());
        }
        let request = ProtoPublishedFileAppRelationshipsRequest { published_file_id };
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.published_file_app_relationships(&request).await {
            Ok(response) => Ok(response.relationships),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Reads one or more Workshop items and returns the service's own item model.
    ///
    /// This is the typed read the Workshop seam is built on. The receipt-returning probe below wraps it, so
    /// there is one call path rather than two.
    pub async fn read_published_file_details(
        &self,
        app_id: Option<u32>,
        published_file_ids: &[u64],
    ) -> Result<Vec<ProtoPublishedFileDetails>, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self.begin_operation("read_published_file_details").await;
        if self.state() != ConnectionState::Authenticated
            || published_file_ids.is_empty()
            || published_file_ids.len() > MAX_PUBLISHED_FILE_IDS
        {
            return Err(published_file_guard_error());
        }
        let request = PublishedFileGetDetailsRequest {
            published_file_ids: published_file_ids.to_vec(),
            // Tags and collection children are the optional parts the seam's model uses. The
            // children list is asked for unconditionally because one details response serves both the item
            // and, when it is a collection, its ordered children.
            include_tags: true,
            include_children: true,
            app_id,
        };
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.published_file_get_details(&request).await {
            Ok(response) => Ok(response.published_file_details),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Searches one App's Workshop and returns the service's own page model.
    pub async fn search_published_files(
        &self,
        request: PublishedFileQueryFilesRequest,
    ) -> Result<ProtoPublishedFileQueryFilesResponse, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self.begin_operation("search_published_files").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(published_file_session_error());
        }
        if !search_bounds_are_valid(request.page, request.num_per_page) {
            return Err(published_file_bounds_error());
        }
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.published_file_query_files(&request).await {
            Ok(response) => Ok(response),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Subscribes to or unsubscribes from one Workshop item.
    ///
    /// This is one of the two operations in this file that change account state, so nothing calls it without
    /// a caller that asked for the change.
    pub async fn set_published_file_subscribed(
        &self,
        published_file_id: u64,
        subscribed: bool,
    ) -> Result<(), AccountContentProbeError> {
        let _operation = self.begin_operation("set_published_file_subscribed").await;
        if self.state() != ConnectionState::Authenticated || published_file_id == 0 {
            return Err(published_file_guard_error());
        }
        let mut client = self.client.lock().await;
        match client
            .published_file_set_subscribed(published_file_id, subscribed)
            .await
        {
            Ok(()) => Ok(()),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Adds or removes one item's favourite through the published-file service.
    ///
    /// The favourite is an app relationship, not a vote or the item's `favorited` count, so it goes through
    /// `PublishedFile.AddAppRelationship#1` / `PublishedFile.RemoveAppRelationship#1`. Like subscribe, it is
    /// a state change and is called only by a caller that asked for it.
    pub async fn set_published_file_favorited(
        &self,
        published_file_id: u64,
        favorited: bool,
    ) -> Result<(), AccountContentProbeError> {
        let _operation = self.begin_operation("set_published_file_favorited").await;
        if self.state() != ConnectionState::Authenticated || published_file_id == 0 {
            return Err(published_file_guard_error());
        }
        let mut client = self.client.lock().await;
        match client
            .published_file_set_favorited(published_file_id, favorited)
            .await
        {
            Ok(()) => Ok(()),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Lists one account's Workshop files.
    ///
    /// `type` is sent as the caller's selection (the account's own files, its favourites, or its
    /// subscriptions), so the service answers the list that was asked for rather than its own default.
    /// The legacy form leaves `sortmethod` absent. A zero `app_id`
    /// omits the App field, which is the service's own scope rather than a guessed App; the author and
    /// personal reads are addressed that way when the host names no App.
    pub async fn read_published_file_user_files(
        &self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
    ) -> Result<ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError> {
        self.read_published_file_user_files_sorted(
            steam_id,
            app_id,
            page,
            num_per_page,
            user_files_type,
            None,
        )
        .await
    }

    /// Reads the same account list with optional explicit server ordering.
    pub async fn read_published_file_user_files_sorted(
        &self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
        sort: Option<sc_protocol::ProtoPublishedFileUserFilesSort>,
    ) -> Result<ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError> {
        let _operation = self.begin_operation("read_published_file_user_files").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(published_file_session_error());
        }
        if steam_id == 0 {
            return Err(published_file_identity_error());
        }
        if !search_bounds_are_valid(page, num_per_page) {
            return Err(published_file_bounds_error());
        }
        let request = PublishedFileGetUserFilesRequest {
            steam_id,
            app_id,
            page,
            num_per_page,
            user_files_type: Some(user_files_type.as_str().to_owned()),
            sort_method: sort.map(|sort| sort.as_str().to_owned()),
            // The personal list's rows are built from the same payloads as a search page: without them the
            // service answers with identities, and a Library row loses its preview, tags, size and counts.
            result_fields: PublishedFileResultFields::PAGE_ROWS,
        };
        let mut client = self.client.lock().await;
        match client.published_file_get_user_files(&request).await {
            Ok(response) => Ok(response),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Reads one item's comment thread through the community service.
    ///
    /// The thread a Workshop item's comments live on is addressed by the item's owner and the item's own
    /// identity, so the caller supplies both. Only the fields the seam's comment model carries are read,
    /// and the response's deleted and hidden flags have no home in that model.
    pub async fn read_published_file_comments(
        &self,
        request: ProtoCommunityGetCommentThreadRequest,
    ) -> Result<ProtoCommunityGetCommentThreadResponse, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self.begin_operation("read_published_file_comments").await;
        if self.state() != ConnectionState::Authenticated
            || request.steam_id == 0
            || request.feature_id == 0
            || request.start < 0
            || request.count <= 0
            || request.count > 100
        {
            return Err(published_file_guard_error());
        }
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.published_file_comments(&request).await {
            Ok(response) => Ok(response),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Writes one comment to an item's public thread through the community service.
    ///
    /// This is the same thread the comments read addresses, addressed by the item's owner and its own
    /// identity, and it is the only call in this file that writes account-visible text on an item. The body
    /// exists only for the call: it is never logged, retained, or turned into a fixture.
    pub async fn post_published_file_comment(
        &self,
        request: ProtoCommunityPostCommentToThreadRequest,
    ) -> Result<ProtoCommunityPostCommentToThreadResponse, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self.begin_operation("post_published_file_comment").await;
        if self.state() != ConnectionState::Authenticated
            || request.steam_id == 0
            || request.feature_id == 0
            || request.text.is_empty()
        {
            return Err(published_file_guard_error());
        }
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.published_file_post_comment(&request).await {
            Ok(response) => Ok(response),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Asks whether the account could subscribe to one item.
    pub async fn read_published_file_can_subscribe(
        &self,
        published_file_id: u64,
    ) -> Result<bool, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self
            .begin_operation("read_published_file_can_subscribe")
            .await;
        if self.state() != ConnectionState::Authenticated || published_file_id == 0 {
            return Err(published_file_guard_error());
        }
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.published_file_can_subscribe(published_file_id).await {
            Ok(response) => Ok(response.can_subscribe),
            Err(error) => Err(published_file_call_error(error)),
        }
    }

    /// Reads one or more accounts' public profiles through `Player.GetPlayerLinkDetails#1` (ADR 0032).
    ///
    /// The player family's profile half, on the same authenticated unified-message path every published-file
    /// read uses. The request is bounded to the identities the caller already has, so no name, hash, or URL
    /// enters it; the response is returned as the service's own model and only the public half is decoded.
    pub async fn read_player_link_details(
        &self,
        account_ids: &[u64],
    ) -> Result<Vec<ProtoPlayerLinkDetails>, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self.begin_operation("read_player_link_details").await;
        if self.state() != ConnectionState::Authenticated
            || account_ids.is_empty()
            || account_ids.len() > MAX_PLAYER_ACCOUNT_IDS
            || account_ids.contains(&0)
        {
            return Err(player_guard_error());
        }
        let request = sc_protocol::ProtoPlayerGetPlayerLinkDetailsRequest {
            steam_ids: account_ids.to_vec(),
        };
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.player_link_details(&request).await {
            Ok(response) => Ok(response.accounts),
            Err(error) => Err(player_call_error(error)),
        }
    }

    /// Reads one App's playtime for the signed-in account through `Player.GetOwnedGames#1` (ADR 0032).
    ///
    /// The player family's playtime half: the account is read from the session's own logon identity, never
    /// supplied by a caller, the filter names the one App asked about, and the response is the service's own
    /// row model. Only the playtime fields are decoded, so no name, icon, or capsule string reaches this read.
    pub async fn read_owned_games(
        &self,
        app_id: u32,
    ) -> Result<ProtoPlayerGetOwnedGamesResponse, AccountContentProbeError> {
        self.note_service_stage("operation_lock");
        let _operation = self.begin_operation("read_owned_games").await;
        let account_id = self
            .account_identity()
            .await
            .and_then(|identity| identity.steam_id);
        if self.state() != ConnectionState::Authenticated || app_id == 0 || account_id.is_none() {
            return Err(player_guard_error());
        }
        let request = ProtoPlayerGetOwnedGamesRequest {
            // The signed-in account is the only account this family asks about; a caller never names one.
            steam_id: account_id.unwrap_or(0),
            // The product's own read includes a free App the account played, matching the old path.
            include_played_free_games: true,
            app_ids_filter: vec![app_id],
        };
        self.note_service_stage("client_lock");
        let mut client = self.client.lock().await;
        match client.player_owned_games(&request).await {
            Ok(response) => Ok(response),
            Err(error) => Err(player_call_error(error)),
        }
    }

    /// Searches one App's Workshop through `PublishedFile.QueryFiles#1` and reports a redacted receipt.
    ///
    /// The ranking comes from the generated `EPublishedFileQueryType` members and the page bounds are checked
    /// here, so no caller can ask for an unbounded page.
    pub async fn probe_published_file_search(
        &self,
        app_id: u32,
        search_text: &str,
        page: u32,
        num_per_page: u32,
    ) -> Result<PublishedFileSearchProbe, AccountContentProbeError> {
        // The same rule as the details probe: the typed search it wraps owns the operation lock alone.
        if self.state() != ConnectionState::Authenticated
            || !search_bounds_are_valid(page, num_per_page)
        {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PublishedFileDetails,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let search_text = search_text.trim();
        let request = PublishedFileQueryFilesRequest {
            query_type: QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
            page,
            num_per_page,
            creator_app_id: app_id,
            app_id,
            search_text: (!search_text.is_empty()).then(|| search_text.to_owned()),
            // The probe searches by text alone, so no tag filter and the service's own default matching. It
            // asks for the same payloads the product's own read does, so a probe that answers is evidence
            // about that read rather than about a narrower one.
            required_tags: Vec::new(),
            excluded_tags: Vec::new(),
            days: None,
            language: None,
            created_range: None,
            tag_groups: Vec::new(),
            match_all_tags: false,
            return_details: true,
            result_fields: PublishedFileResultFields::PAGE_ROWS,
        };
        let mut probe = PublishedFileSearchProbe {
            app_id,
            query_present: request.search_text.is_some(),
            page,
            num_per_page,
            ..PublishedFileSearchProbe::default()
        };
        match self.search_published_files(request).await {
            Ok(response) => {
                probe.total = response.total;
                probe.items =
                    u32::try_from(response.published_file_details.len()).unwrap_or(u32::MAX);
                probe.has_next_cursor = response.next_cursor.is_some();
                if let Some(item) = response.published_file_details.first() {
                    probe.first_item_id = Some(item.published_file_id);
                    probe.first_result = item.result;
                }
                probe.any_preview = response
                    .published_file_details
                    .iter()
                    .any(|item| item.preview_url.is_some());
                probe.any_banned = response
                    .published_file_details
                    .iter()
                    .any(|item| item.banned);
            }
            Err(error) => probe.cause = Some(error.cause),
        }
        probe.counters = self.client.lock().await.counters();
        Ok(probe)
    }

    /// Reads one Workshop item through `PublishedFile.GetDetails#1` and reports a redacted receipt.
    ///
    /// This is the first operation in this SDK that speaks the published-file service rather than PICS. The
    /// schema path behind the method name and its fields was reviewed and locked for exactly this call, and
    /// the request and response codecs are the bounded ones in `sc-proto`, whose field numbers are generated
    /// from that locked file.
    pub async fn probe_published_file_details(
        &self,
        app_id: u32,
        published_file_id: u64,
    ) -> Result<PublishedFileDetailsProbe, AccountContentProbeError> {
        // This probe wraps the typed read below, and that read takes the session's operation lock. Taking it
        // here as well deadlocks a non-reentrant mutex, which is what a live run showed: the holder record
        // named this probe while the probe waited for a lock it already held. The typed read below therefore
        // owns the lock alone.
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PublishedFileDetails,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut probe = PublishedFileDetailsProbe {
            app_id,
            published_file_id,
            ..PublishedFileDetailsProbe::default()
        };
        match self
            .read_published_file_details(Some(app_id), &[published_file_id])
            .await
        {
            Ok(items) => {
                probe.items = u32::try_from(items.len()).unwrap_or(u32::MAX);
                if let Some(item) = items.first() {
                    probe.result = item.result;
                    probe.title_present = item.title.is_some();
                    probe.file_name_present = item.file_name.is_some();
                    probe.preview_present = item.preview_url.is_some();
                    probe.file_size = item.file_size;
                    probe.creator_app_id = item.creator_app_id;
                    probe.consumer_app_id = item.consumer_app_id;
                    probe.visibility = item.visibility;
                    probe.banned = item.banned;
                    probe.subscriptions = item.subscriptions;
                    probe.favorited = item.favorited;
                    probe.time_created = item.time_created;
                }
            }
            Err(error) => probe.cause = Some(error.cause),
        }
        probe.counters = self.client.lock().await.counters();
        Ok(probe)
    }

    pub async fn probe_workshop_resolution(
        &self,
        app_id: u32,
        published_file_id: u64,
    ) -> Result<WorkshopResolutionProbe, AccountContentProbeError> {
        let _operation = self.begin_operation("probe_workshop_resolution").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::Licenses,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        let mut probe = WorkshopResolutionProbe {
            app_id,
            published_file_id,
            ..WorkshopResolutionProbe::default()
        };
        let tokens = match client
            .get_pics_access_tokens_unvalidated(&[], &[app_id])
            .await
        {
            Ok(tokens) => tokens,
            Err(error) => {
                let mapped =
                    map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error);
                probe.cause = Some(mapped.cause);
                probe.counters = client.counters();
                return Ok(probe);
            }
        };
        let app_token = tokens
            .app_access_tokens
            .iter()
            .find(|token| token.app_id == app_id)
            .map(|token| token.access_token.expose_secret())
            .filter(|value| *value != 0);
        let product = match app_token {
            Some(token) => {
                client
                    .get_pics_product_info(&[app_id], &[], &[token], &[])
                    .await
            }
            None => client.get_pics_public_product_info(app_id).await,
        };
        let product = match product {
            Ok(product) => product,
            Err(error) => {
                let mapped =
                    map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error);
                probe.cause = Some(mapped.cause);
                probe.counters = client.counters();
                return Ok(probe);
            }
        };
        let buffer = product
            .apps
            .iter()
            .find(|entry| entry.app_id == Some(app_id))
            .and_then(|entry| entry.buffer.as_deref())
            .unwrap_or_default();
        // The structural facts of the document this call actually received, so a partial or delta
        // response cannot be mistaken for an App that declares no depots.
        probe.buffer_bytes = u64::try_from(buffer.len()).unwrap_or(u64::MAX);
        // The reader that dispatches on the document's shape, not the binary-only walker: live AppInfo
        // buffers are text KeyValues, and the binary walker rejects them outright, which silently left this
        // probe reporting no depots while `workshop_depot`, which does dispatch, read the same buffer fine.
        let depot_ids = apply_app_info_structure(&mut probe, buffer);
        probe.depots = u32::try_from(depot_ids.len()).unwrap_or(u32::MAX);
        match crate::workshop_depot(buffer) {
            Ok(depot) => probe.workshop_depot = depot,
            Err(error) => probe.facts_error = Some(error),
        }
        probe.published_file_is_depot = u32::try_from(published_file_id)
            .ok()
            .is_some_and(|id| depot_ids.contains(&id));
        for depot in depot_ids.iter().take(16) {
            let source = match crate::depot_manifest_source(buffer, *depot, "public", app_id) {
                Ok(crate::DepotManifestSource::Own(_)) => "own",
                Ok(crate::DepotManifestSource::FromApp(_)) => "fromapp",
                _ => "absent",
            };
            probe.depot_sources.push(format!("{depot}:{source}"));
        }
        probe.counters = client.counters();
        Ok(probe)
    }

    /// Reads the two product-info facts a Workshop depot resolution needs, as typed values.
    ///
    /// This is the operational counterpart of [`Self::probe_workshop_resolution`]: the same live PICS path
    /// (the App's access token, then its product info, then the dispatching KeyValues reader), but shaped for
    /// a caller rather than as evidence. It returns the `workshopdepot` value and the
    /// `depots/<depot>/manifests/<branch>/gid` fact, or a typed [`SessionError`]; it holds no receipt field,
    /// no count, and no reason word, and it never reads a depot key, a CDN token, or a URL. A fact the
    /// document did not state is `None`, because only the caller knows which fact its stage requires.
    ///
    /// The diagnostics probe stays exactly as it is: its receipts are what make a live reading interpretable,
    /// and bending them to also serve callers would mix evidence with material (ADR 0026).
    pub async fn read_workshop_depot_facts(
        &self,
        app_id: u32,
        branch: &str,
    ) -> Result<crate::WorkshopDepotFacts, SessionError> {
        // The cheap guard comes first: an unauthenticated session must not reach the client lock.
        if self.state() != ConnectionState::Authenticated {
            return Err(SessionError::NotConnected {
                state: self.state(),
            });
        }
        let cache_key = (app_id, branch.to_owned());
        if let Some(facts) = self
            .startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .workshop_facts
            .get(&cache_key)
            .filter(|entry| entry.stored_at.elapsed() < self.operational_policy.workshop_facts_ttl)
            .map(|entry| entry.value)
        {
            return Ok(facts);
        }
        let _operation = self.begin_operation("read_workshop_depot_facts").await;
        let mut client = self.client.lock().await;
        let tokens = client
            .get_pics_access_tokens_unvalidated(&[], &[app_id])
            .await
            .map_err(|error| {
                session_error_for(
                    map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error).cause,
                )
            })?;
        let app_token = tokens
            .app_access_tokens
            .iter()
            .find(|token| token.app_id == app_id)
            .map(|token| token.access_token.expose_secret())
            .filter(|value| *value != 0);
        let product = match app_token {
            Some(token) => {
                client
                    .get_pics_product_info(&[app_id], &[], &[token], &[])
                    .await
            }
            None => client.get_pics_public_product_info(app_id).await,
        }
        .map_err(|error| {
            session_error_for(
                map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error).cause,
            )
        })?;
        let buffer = product
            .apps
            .iter()
            .find(|entry| entry.app_id == Some(app_id))
            .and_then(|entry| entry.buffer.as_deref())
            .unwrap_or_default();
        // A document this reader rejects cannot answer the read at all, which is the same typed failure as a
        // provider that carries no product-info read: the capability, not the caller's input, is missing.
        let facts = crate::workshop_depot_facts(buffer, branch).map_err(|_| {
            SessionError::UnsupportedSchema {
                capability: ServiceCapability("workshop_depot_facts".to_owned()),
            }
        })?;
        let mut cache = self
            .startup_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        StartupCache::prune_to_bound(
            &mut cache.workshop_facts,
            self.operational_policy.startup_cache_entries,
        );
        cache.workshop_facts.insert(
            cache_key,
            TimedValue {
                value: facts,
                stored_at: Instant::now(),
            },
        );
        Ok(facts)
    }

    /// Resolves the account's license packages to the depot identities those packages declare.
    ///
    /// This is the Package half of the App-to-Package-to-Depot chain: the license list names packages,
    /// each package's product-info buffer names its depots. The run is bounded to a fixed slice of
    /// packages, uses the reference's per-entry access-value shape, and reports identities and counts
    /// only.
    pub async fn probe_license_package_depots(
        &self,
    ) -> Result<PackageDepotProbe, AccountContentProbeError> {
        let _operation = self.begin_operation("probe_license_package_depots").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        // A failure here still reports the window: which EMsgs arrived, which shapes were unmodelled,
        // and whether Steam ended the session, so the next step comes from observation rather than a
        // guess about which message the server is willing to send.
        let licenses = match client.get_licenses().await {
            Ok(licenses) => licenses,
            Err(error) => {
                let mapped = map_content_probe_error(AccountContentProbeStage::Licenses, error);
                let observations = client.response_observations();
                return Ok(PackageDepotProbe {
                    cause: Some(mapped.cause),
                    result: mapped.result,
                    top_emsgs: observations.top_emsgs,
                    top_emsg_count: observations.top_emsg_count,
                    unknown_shapes: observations.unknown_shapes,
                    unknown_shape_count: observations.unknown_shape_count,
                    logged_off_seen: observations.logged_off_seen,
                    counters: client.counters(),
                    ..PackageDepotProbe::default()
                });
            }
        };
        let mut packages: Vec<u32> = licenses
            .iter()
            .filter_map(|license| license.package_id)
            .filter(|id| *id != 0)
            .collect();
        packages.sort_unstable();
        packages.dedup();
        let package_count = u32::try_from(packages.len()).unwrap_or(u32::MAX);
        packages.truncate(MAX_PROBE_PACKAGES);
        let requested_packages = u32::try_from(packages.len()).unwrap_or(u32::MAX);
        let tokens = client
            .get_pics_access_tokens_unvalidated(&packages, &[])
            .await
            .map_err(|error| {
                map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error)
            })?;
        let package_tokens: Vec<u64> = packages
            .iter()
            .map(|id| {
                tokens
                    .package_access_tokens
                    .iter()
                    .find(|token| token.package_id == *id)
                    .map(|token| token.access_token.expose_secret())
                    .filter(|value| *value != 0)
                    .unwrap_or(0)
            })
            .collect();
        let product = client
            .get_pics_product_info(&[], &packages, &[], &package_tokens)
            .await
            .map_err(|error| {
                map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error)
            })?;
        let mut probe = PackageDepotProbe {
            license_count: u32::try_from(licenses.len()).unwrap_or(u32::MAX),
            package_count,
            requested_packages,
            returned_packages: u32::try_from(product.packages.len()).unwrap_or(u32::MAX),
            ..PackageDepotProbe::default()
        };
        for entry in &product.packages {
            if entry.missing_token == Some(true) {
                probe.missing_access_packages = probe.missing_access_packages.saturating_add(1);
            }
            let Some(buffer) = entry.buffer.as_deref() else {
                continue;
            };
            if buffer.is_empty() {
                continue;
            }
            probe.buffers_read = probe.buffers_read.saturating_add(1);
            probe.buffer_bytes = probe
                .buffer_bytes
                .saturating_add(u64::try_from(buffer.len()).unwrap_or(u64::MAX));
            let Ok((structure, _names)) = read_product_info(buffer, 8) else {
                continue;
            };
            if structure.has_depotids {
                probe.depotids_sections = probe.depotids_sections.saturating_add(1);
            }
            for id in structure.depot_ids {
                if !probe.depot_ids.contains(&id) {
                    probe.depot_ids.push(id);
                    probe
                        .depot_package_ids
                        .push(entry.package_id.unwrap_or_default());
                }
            }
        }
        probe.counters = client.counters();
        Ok(probe)
    }

    /// Runs one bounded, redacted PICS interoperability diagnosis on the current authenticated
    /// session.
    ///
    /// The sequence issues a control request that this session has already answered, then PICS
    /// product info for a known public App, then for the target App, then the control request
    /// again. It never changes wire semantics and never guesses protocol behavior: it only records
    /// which requests this session actually receives an answer for, so the failure can be
    /// localized to the App, to the message, or to the session.
    pub async fn diagnose_pics_product_info(
        &self,
        target_app_id: u32,
        known_public_app_id: u32,
    ) -> Result<ProductInfoDiagnosis, AccountContentProbeError> {
        if target_app_id == 0 || known_public_app_id == 0 {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::InvalidInput,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let _operation = self.begin_operation("diagnose_pics_product_info").await;
        if self.state() != ConnectionState::Authenticated {
            return Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::Protocol,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            });
        }
        let mut client = self.client.lock().await;
        let mut steps = Vec::with_capacity(4);
        for (kind, app_id) in [
            (
                ProductInfoDiagnosisKind::AccessTokenControlBefore,
                target_app_id,
            ),
            (
                ProductInfoDiagnosisKind::ProductInfoKnownPublicApp,
                known_public_app_id,
            ),
            (
                ProductInfoDiagnosisKind::ProductInfoTargetApp,
                target_app_id,
            ),
            (
                ProductInfoDiagnosisKind::AccessTokenControlAfter,
                target_app_id,
            ),
        ] {
            let step = if kind.is_product_info() {
                diagnose_product_info_step(&mut client, kind, app_id).await
            } else {
                diagnose_access_token_step(&mut client, kind, app_id).await
            };
            steps.push(step);
        }
        Ok(ProductInfoDiagnosis {
            target_app_id,
            known_public_app_id,
            steps,
        })
    }
}

async fn diagnose_access_token_step<C: AsyncCmChannel>(
    client: &mut AsyncCmClient<C>,
    kind: ProductInfoDiagnosisKind,
    app_id: u32,
) -> ProductInfoDiagnosisStep {
    match client
        .get_pics_access_tokens_unvalidated(&[], &[app_id])
        .await
    {
        Ok(tokens) => {
            let observations = client.response_observations();
            ProductInfoDiagnosisStep {
                kind,
                app_id,
                succeeded: true,
                cause: None,
                result: None,
                pages_received: None,
                response_pending: None,
                app_entries: u32::try_from(tokens.app_access_tokens.len()).unwrap_or(u32::MAX),
                app_entry_carried_access: false,
                app_buffer_bytes: 0,
                app_product_nodes: 0,
                app_product_depth: 0,
                app_product_depots: 0,
                app_product_names: Vec::new(),
                app_product_error: None,
                app_product_fingerprint: None,
                app_product_has_depots: false,
                app_product_depot_section_keys: 0,
                app_product_depot_section_numeric_keys: 0,
                app_product_sample_depot_keys: Vec::new(),
                app_product_manifests: Vec::new(),
                app_missing_access: None,
                counters: client.counters(),
                product_info_responses_seen: observations.product_info_responses_seen,
                logged_off_seen: observations.logged_off_seen,
                top_emsgs: observations.top_emsgs,
                top_emsg_count: observations.top_emsg_count,
                unknown_shapes: observations.unknown_shapes,
                unknown_shape_count: observations.unknown_shape_count,
            }
        }
        Err(error) => {
            let mapped = map_content_probe_error(AccountContentProbeStage::PicsAccessToken, error);
            let observations = client.response_observations();
            ProductInfoDiagnosisStep {
                kind,
                app_id,
                succeeded: false,
                cause: Some(mapped.cause),
                result: mapped.result,
                pages_received: mapped.product_info_pages_received,
                response_pending: mapped.product_info_response_pending,
                app_entries: 0,
                app_entry_carried_access: false,
                app_buffer_bytes: 0,
                app_product_nodes: 0,
                app_product_depth: 0,
                app_product_depots: 0,
                app_product_names: Vec::new(),
                app_product_error: None,
                app_product_fingerprint: None,
                app_product_has_depots: false,
                app_product_depot_section_keys: 0,
                app_product_depot_section_numeric_keys: 0,
                app_product_sample_depot_keys: Vec::new(),
                app_product_manifests: Vec::new(),
                app_missing_access: None,
                counters: client.counters(),
                product_info_responses_seen: observations.product_info_responses_seen,
                logged_off_seen: observations.logged_off_seen,
                top_emsgs: observations.top_emsgs,
                top_emsg_count: observations.top_emsg_count,
                unknown_shapes: observations.unknown_shapes,
                unknown_shape_count: observations.unknown_shape_count,
            }
        }
    }
}

/// Describes a CDN failure as a short word, an optional status and its typed retry failure.
fn describe_cdn_error(error: &sc_cdn::CdnError) -> (&'static str, Option<u16>, Option<String>) {
    use sc_cdn::CdnError;
    match error {
        CdnError::HttpStatus {
            status, failure, ..
        } => ("http_status", Some(*status), Some(format!("{failure:?}"))),
        CdnError::RedirectRefused { failure, .. } => {
            ("redirect_refused", None, Some(format!("{failure:?}")))
        }
        CdnError::Transport { failure, .. } => match error.transport_stage_word() {
            // The host client placed the failure at a named network layer - name resolution, the
            // connection, or the TLS handshake - so the redacted word says which one instead of the
            // coarse `transport` a reading cannot act on.
            Some(word) => (word, None, None),
            None => ("transport", None, Some(format!("{failure:?}"))),
        },
        CdnError::Unauthorized { status, .. } => ("unauthorized", Some(*status), None),
        CdnError::Malformed { reason, .. } => {
            ("malformed_response", None, Some((*reason).to_owned()))
        }
        CdnError::Proxy { .. } => ("proxy", None, None),
        CdnError::InvalidResponse { error, .. } => {
            ("invalid_response", None, Some(format!("{error:?}")))
        }
        CdnError::InvalidRangeResponse { .. } => ("invalid_range_response", None, None),
        CdnError::NoCandidateAvailable => ("no_candidate", None, None),
        CdnError::Cancelled { .. } => ("cancelled", None, None),
        CdnError::ArithmeticOverflow => ("arithmetic_overflow", None, None),
        CdnError::StaleSession => ("stale_session", None, None),
        CdnError::AuthorizationRefreshFailed => ("authorization_refresh_failed", None, None),
        CdnError::InvalidAccessMaterial(_) => ("invalid_access_material", None, None),
        CdnError::InvalidCandidate(_) => ("invalid_candidate", None, None),
        CdnError::InvalidPolicy(_) => ("invalid_policy", None, None),
        CdnError::InvalidRange => ("invalid_range", None, None),
    }
}

/// Names the operator-supplied trust bundle as the profile the CDN client reports.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct OperatorTrustProfile;

impl sc_cdn::TrustProvider for OperatorTrustProfile {
    fn profile_id(&self) -> &str {
        "operator-bundle"
    }
}

/// A short stable word for a product-info rejection, safe to report.
fn product_info_error_word(error: ProductInfoError) -> &'static str {
    match error {
        ProductInfoError::Truncated => "truncated",
        ProductInfoError::Unterminated => "unterminated",
        ProductInfoError::TooDeep => "too_deep",
        ProductInfoError::TooManyNodes => "too_many_nodes",
        ProductInfoError::NameTooLong => "name_too_long",
        ProductInfoError::StringTooLong => "string_too_long",
        ProductInfoError::UnknownType(_) => "unknown_type",
        ProductInfoError::TooManyDepots => "too_many_depots",
        ProductInfoError::UnexpectedToken => "unexpected_token",
    }
}

async fn diagnose_product_info_step<C: AsyncCmChannel>(
    client: &mut AsyncCmClient<C>,
    kind: ProductInfoDiagnosisKind,
    app_id: u32,
) -> ProductInfoDiagnosisStep {
    // The pinned reference passes the App's PICS access token into every product-info entry, so this
    // step does the same and only falls back to a token-free request when no non-zero token is granted.
    let app_token = client
        .get_pics_access_tokens_unvalidated(&[], &[app_id])
        .await
        .ok()
        .and_then(|tokens| {
            tokens
                .app_access_tokens
                .iter()
                .find(|token| token.app_id == app_id)
                .map(|token| token.access_token.expose_secret())
                .filter(|token| *token != 0)
        });
    let app_entry_carried_access = app_token.is_some();
    let outcome = match app_token {
        Some(token) => {
            client
                .get_pics_product_info(&[app_id], &[], &[token], &[])
                .await
        }
        None => client.get_pics_public_product_info(app_id).await,
    };
    match outcome {
        Ok(product) => {
            let observations = client.response_observations();
            let app_entry = product
                .apps
                .iter()
                .find(|entry| entry.app_id == Some(app_id));
            let app_missing_access = app_entry.and_then(|entry| entry.missing_token);
            let app_buffer = app_entry
                .and_then(|entry| entry.buffer.as_deref().map(<[u8]>::to_vec))
                .unwrap_or_default();
            let mut app_names = Vec::new();
            let mut app_error = None;
            let mut app_fingerprint = None;
            let app_structure = if app_buffer.is_empty() {
                None
            } else {
                match read_product_info(&app_buffer, 64) {
                    Ok((structure, names)) => {
                        app_names = names
                            .into_iter()
                            .map(|name| String::from_utf8_lossy(name.as_slice()).into_owned())
                            .collect();
                        Some(structure)
                    }
                    Err(error) => {
                        app_error = Some(product_info_error_word(error));
                        app_fingerprint = Some(crate::product_info::fingerprint(&app_buffer, 12));
                        app_names = crate::product_info::partial_text_names(&app_buffer, 64)
                            .into_iter()
                            .map(|name| String::from_utf8_lossy(name.as_slice()).into_owned())
                            .collect();
                        None
                    }
                }
            };
            ProductInfoDiagnosisStep {
                kind,
                app_id,
                succeeded: true,
                cause: None,
                result: None,
                pages_received: None,
                response_pending: product.response_pending,
                app_entries: u32::try_from(product.apps.len()).unwrap_or(u32::MAX),
                app_entry_carried_access,
                app_buffer_bytes: app_buffer.len() as u64,
                app_product_nodes: app_structure.as_ref().map_or(0, |value| value.nodes as u32),
                app_product_depth: app_structure.as_ref().map_or(0, |value| value.depth as u32),
                app_product_depots: app_structure
                    .as_ref()
                    .map_or(0, |value| value.depot_ids.len() as u32),
                app_product_names: app_names,
                app_product_error: app_error,
                app_product_fingerprint: app_fingerprint,
                app_product_has_depots: app_structure
                    .as_ref()
                    .is_some_and(|value| value.has_depots),
                app_product_depot_section_keys: app_structure
                    .as_ref()
                    .map_or(0, |value| value.depot_section_keys),
                app_product_depot_section_numeric_keys: app_structure
                    .as_ref()
                    .map_or(0, |value| value.depot_section_numeric_keys),
                app_product_sample_depot_keys: app_structure
                    .as_ref()
                    .map(|value| {
                        value
                            .sample_depot_keys
                            .iter()
                            .map(|key| String::from_utf8_lossy(key.as_slice()).into_owned())
                            .collect()
                    })
                    .unwrap_or_default(),
                app_product_manifests: app_structure
                    .as_ref()
                    .map(|value| {
                        value
                            .depot_manifests
                            .iter()
                            .map(|entry| format!("{}:{}", entry.depot_id, entry.manifest_id))
                            .collect()
                    })
                    .unwrap_or_default(),
                app_missing_access,
                counters: client.counters(),
                product_info_responses_seen: observations.product_info_responses_seen,
                logged_off_seen: observations.logged_off_seen,
                top_emsgs: observations.top_emsgs,
                top_emsg_count: observations.top_emsg_count,
                unknown_shapes: observations.unknown_shapes,
                unknown_shape_count: observations.unknown_shape_count,
            }
        }
        Err(error) => {
            let mapped = map_content_probe_error(AccountContentProbeStage::PicsProductInfo, error);
            let observations = client.response_observations();
            ProductInfoDiagnosisStep {
                kind,
                app_id,
                succeeded: false,
                cause: Some(mapped.cause),
                result: mapped.result,
                pages_received: mapped.product_info_pages_received,
                response_pending: mapped.product_info_response_pending,
                app_entries: 0,
                app_entry_carried_access,
                app_buffer_bytes: 0,
                app_product_nodes: 0,
                app_product_depth: 0,
                app_product_depots: 0,
                app_product_names: Vec::new(),
                app_product_error: None,
                app_product_fingerprint: None,
                app_product_has_depots: false,
                app_product_depot_section_keys: 0,
                app_product_depot_section_numeric_keys: 0,
                app_product_sample_depot_keys: Vec::new(),
                app_product_manifests: Vec::new(),
                app_missing_access: None,
                counters: client.counters(),
                product_info_responses_seen: observations.product_info_responses_seen,
                logged_off_seen: observations.logged_off_seen,
                top_emsgs: observations.top_emsgs,
                top_emsg_count: observations.top_emsg_count,
                unknown_shapes: observations.unknown_shapes,
                unknown_shape_count: observations.unknown_shape_count,
            }
        }
    }
}

impl<C: AsyncCmChannel + 'static, P: AccountPasswordProvider + ?Sized + 'static>
    AccountSessionProvider<C, P>
{
    /// Restores a session from a refresh token retained by the host, without a password prompt.
    ///
    /// The token stays in memory: this call never writes it to durable storage, and the provider
    /// drops and zeroizes it on logout or on a rejected logon.
    pub async fn restore_session(
        &self,
        account_name: &str,
        token: SecretText,
    ) -> Result<(), SessionError> {
        if account_name.is_empty() || token.expose_secret().is_empty() {
            return Err(authentication_failure(
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::InvalidInput,
                None,
            ));
        }
        let _operation = self.begin_operation("restore_session").await;
        let mut client = self.client.lock().await;
        // Restoring is an explicit host action that replaces any current session, so the previous
        // physical connection and its pending correlation are torn down first. Nothing is replayed.
        let _ = client.abandon_pending();
        client.close();
        *self.session_token.lock().await = None;
        *self.identity.lock().await = None;
        self.transition(ConnectionState::Disconnected);
        self.transition(ConnectionState::Connecting);
        self.connect_and_complete_token_logon(&mut client, account_name, token)
            .await
    }

    /// Connects and completes one access-token logon, trying another candidate when the CM drops the attempt.
    ///
    /// A candidate that accepts the connection and then closes it - or goes silent - during the logon is the
    /// one failure the reference answers by reconnecting rather than by reporting a rejected credential
    /// (DepotDownloader reconnects on a dropped link and on `TryAnotherCM`). The candidate is recorded as a
    /// connection reset before the next attempt, which puts it on cooldown so the retry is against a different
    /// endpoint rather than the same one. Every other failure is returned as it is, and the attempts are
    /// bounded by the connect policy's own candidate count.
    async fn connect_and_complete_token_logon(
        &self,
        client: &mut AsyncCmClient<C>,
        account_name: &str,
        token: SecretText,
    ) -> Result<(), SessionError> {
        let max_attempts = self
            .connect_policy
            .max_attempts
            .clamp(1, MAX_TOKEN_LOGON_ATTEMPTS);
        let mut attempt = 0_u32;
        loop {
            attempt = attempt.saturating_add(1);
            self.transition(ConnectionState::Connecting);
            let candidate = {
                let mut discovery = self.discovery.lock().await;
                match client
                    .connect_with_discovery_at(
                        &mut discovery,
                        self.connect_policy,
                        self.started_at.elapsed(),
                    )
                    .await
                {
                    Ok(candidate) => candidate,
                    Err(error) => {
                        self.transition(ConnectionState::Disconnected);
                        return Err(Self::map_connect_error(error));
                    }
                }
            };
            match self
                .complete_token_logon(client, account_name, token.clone())
                .await
            {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if attempt >= max_attempts || !is_retryable_token_logon_failure(&error) {
                        return Err(error);
                    }
                    // The bookkeeping failure is not the attempt's outcome: the retry is still the right
                    // answer, and the next pass simply sees the candidate as healthy.
                    let mut discovery = self.discovery.lock().await;
                    let _ = discovery.record_failure_at(
                        candidate.endpoint(),
                        DiscoveryFailure::ConnectionReset,
                        self.started_at.elapsed(),
                    );
                }
            }
        }
    }

    /// Performs one host-scheduled maintenance step.
    ///
    /// Scheduling belongs to the host through the `BackgroundLifecycle` platform port; the core only
    /// decides what is due. A due heartbeat is sent, and a heartbeat timeout is reported as
    /// [`SessionMaintenance::TimedOut`] unless the caller opts in to automatic reconnection, because
    /// silently reconnecting can hide a network or policy problem. Reconnection reuses the retained
    /// refresh token and never re-sends an operation. Either way a connection the peer has stopped
    /// answering is published as `Disconnected`, so a host that did not opt in still learns the session is
    /// gone instead of reading `Authenticated` from a link that will refuse every later read.
    pub async fn maintain(
        &self,
        policy: AutoReconnectPolicy,
    ) -> Result<SessionMaintenance, SessionError> {
        // A server-side logoff outranks the heartbeat decision: Steam already ended this session, and
        // reporting `Authenticated` afterwards would be wrong.
        {
            let client = self.client.lock().await;
            if let Some(result) = client.response_observations().logged_off_result {
                drop(client);
                if policy == AutoReconnectPolicy::Enabled {
                    let outcome = self.reconnect().await?;
                    return Ok(SessionMaintenance::Reconnected {
                        replayable_requests: outcome.replayable_requests,
                        abandoned_requests: outcome.abandoned_requests,
                    });
                }
                self.transition(ConnectionState::Disconnected);
                return Ok(SessionMaintenance::SessionEnded {
                    result: Some(result),
                });
            }
        }
        let decision = self.client.lock().await.heartbeat_decision();
        match decision {
            AsyncHeartbeatDecision::Idle => Ok(SessionMaintenance::Idle),
            AsyncHeartbeatDecision::Send => {
                let _operation = self.begin_operation("maintain_heartbeat").await;
                let mut client = self.client.lock().await;
                // Re-check under the operation lock so a concurrent logon or logout wins the race.
                if client.heartbeat_decision() != AsyncHeartbeatDecision::Send {
                    return Ok(SessionMaintenance::Idle);
                }
                if let Err(error) = client.send_heartbeat(true).await {
                    // A heartbeat that could not be written means the link is gone rather than that the send
                    // was unlucky: publishing the loss is what lets a host rebuild the session instead of
                    // leaving every later read to answer `temporarily_unavailable`.
                    drop(client);
                    self.transition(ConnectionState::Disconnected);
                    return Err(Self::map_client_error(error));
                }
                Ok(SessionMaintenance::HeartbeatSent)
            }
            AsyncHeartbeatDecision::TimedOut => {
                if policy == AutoReconnectPolicy::Disabled {
                    // A peer that stopped answering is not an established session any more, so the loss is
                    // published even when the host did not opt in to reconnection. A state that kept claiming
                    // `Authenticated` here is what made the device answer every later read with
                    // `temporarily_unavailable` and recover only on a process restart.
                    self.transition(ConnectionState::Disconnected);
                    return Ok(SessionMaintenance::TimedOut);
                }
                let outcome = self.reconnect().await?;
                Ok(SessionMaintenance::Reconnected {
                    replayable_requests: outcome.replayable_requests,
                    abandoned_requests: outcome.abandoned_requests,
                })
            }
        }
    }

    /// Reads whatever the peer has already sent, without sending anything.
    ///
    /// A heartbeat is a write, and a connection whose socket is never drained is closed by the peer, which is
    /// what ended a live manifest run after its data plane. A read that times out is an idle link: it reports
    /// [`SessionPump::Idle`] and leaves the connection and its framing state untouched. A read that fails
    /// because the link itself is gone publishes `Disconnected`, which is how a host that drains the session
    /// learns the connection died instead of continuing to read a session that claims `Authenticated`.
    pub async fn pump(&self) -> Result<SessionPump, SessionError> {
        let mut client = self.client.lock().await;
        match client
            .receive_typed_for(Duration::from_millis(MAINTENANCE_PUMP_WAIT_MS))
            .await
        {
            Ok(messages) => Ok(SessionPump::Read {
                messages: u32::try_from(messages.len()).unwrap_or(u32::MAX),
            }),
            Err(AsyncCmClientError::Link(AsyncTcpLinkError::Channel(
                AsyncTcpChannelError::ReadTimeout,
            ))) => Ok(SessionPump::Idle),
            // A read that failed while the link is still up is reported without a state change: the session's
            // state changes when an operation fails, and a passive drain that flipped it on every error made
            // the next probe refuse before it sent anything. A read that failed because the link itself is
            // gone is the connection loss, and leaving the session claiming `Authenticated` here is what made
            // every later read answer `temporarily_unavailable` until the process restarted.
            Err(error) => {
                let dead = !client.is_connected();
                drop(client);
                if dead {
                    self.transition(ConnectionState::Disconnected);
                }
                Err(Self::map_client_error(error))
            }
        }
    }

    /// Acquires the session's operation lock and records which operation holds it.
    async fn begin_operation(&self, operation: &'static str) -> OperationGuard<'_> {
        let guard = self.operation.lock().await;
        if let Ok(mut holder) = self.operation_holder.lock() {
            *holder = Some((operation, Instant::now()));
        }
        OperationGuard {
            _guard: guard,
            holder: Arc::clone(&self.operation_holder),
        }
    }

    /// Which operation currently holds the session's operation lock, and for how long.
    pub fn operation_holder(&self) -> Option<OperationHolder> {
        let holder = self.operation_holder.lock().ok()?;
        let (operation, since) = (*holder)?;
        Some(OperationHolder {
            operation,
            held_ms: u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    /// Marks which lock a published-file read is waiting for, so a stuck call says where it stopped.
    fn note_service_stage(&self, stage: &str) {
        if let Ok(mut progress) = self.service_wait.lock() {
            progress.stage = Some(stage.to_owned());
        }
    }

    /// The progress record of the last unified-service request.
    ///
    /// The record is behind a plain mutex on the session client, so a caller can read it while a request is
    /// still waiting - including a request that is holding the client itself.
    pub fn service_wait_progress(&self) -> Arc<std::sync::Mutex<ServiceWaitRecord>> {
        Arc::clone(&self.service_wait)
    }

    /// The redacted word naming why the last content resolution used the unfiltered content-server list.
    ///
    /// The filter is a preference, not a gate: a directory whose every record it excludes is still resolved
    /// against the whole directory, and the word recorded here says which rule emptied the eligible set. It is
    /// `None` when the filter kept at least one record, when the directory itself was empty (a genuine
    /// failure, not a fallback), or when no resolution has run since the session was built. Only the word is
    /// reported - never a record, host, or count.
    pub fn content_server_filter_fallback(&self) -> Option<&'static str> {
        self.content_filter_fallback
            .lock()
            .ok()
            .and_then(|slot| *slot)
    }

    /// Records the redacted fallback word of the current content resolution.
    fn record_content_filter_fallback(&self, fallback: Option<&'static str>) {
        if let Ok(mut slot) = self.content_filter_fallback.lock() {
            *slot = fallback;
        }
    }

    /// The CM counters this session has observed.
    pub async fn counters(&self) -> CmClientCounters {
        self.client.lock().await.counters()
    }

    /// What Steam reported about the signed-in account, when a session is established.
    pub async fn account_identity(&self) -> Option<AccountIdentity> {
        self.identity.lock().await.clone()
    }

    /// Re-establishes the session after a connection loss using the retained refresh token.
    ///
    /// Pending request correlation is abandoned with a typed disposition and reported to the caller.
    /// Nothing is re-sent automatically. Without a retained token this reports an authentication
    /// failure, because only the caller can obtain a new one.
    pub async fn reconnect(&self) -> Result<ReconnectOutcome, SessionError> {
        let expected_generation = self.content_generation();
        self.reconnect_expected_generation(expected_generation)
            .await
    }

    /// Reconnects only when the generation observed by the caller still owns the session.
    ///
    /// The check runs after acquiring the operation lock. Concurrent recovery requests can therefore observe
    /// the same failed generation, but only the first may replace it; later requests see the new generation and
    /// treat that already-completed recovery as success instead of tearing down the fresh connection again.
    async fn reconnect_expected_generation(
        &self,
        expected_generation: u64,
    ) -> Result<ReconnectOutcome, SessionError> {
        let _operation = self.begin_operation("reconnect").await;
        if self.content_generation() != expected_generation {
            return if self.state() == ConnectionState::Authenticated {
                Ok(ReconnectOutcome::default())
            } else {
                Err(SessionError::ReconnectFailure {
                    cause: ReconnectFailureCause::Transport,
                    replayable_requests: 0,
                    abandoned_requests: 0,
                })
            };
        }
        let mut client = self.client.lock().await;
        let disposition = client.abandon_pending();
        client.close();
        self.transition(ConnectionState::Disconnected);

        let stored = self
            .session_token
            .lock()
            .await
            .as_ref()
            .map(|session| (session.account_name.clone(), session.token.clone()));
        let replayable_requests = disposition.replayable.len();
        let abandoned_requests = disposition.other_pending;
        let Some((account_name, token)) = stored else {
            return Err(SessionError::ReconnectFailure {
                cause: ReconnectFailureCause::Authentication,
                replayable_requests,
                abandoned_requests,
            });
        };

        // Ordinary reconnect preserves candidate health: a dropped CM session does not prove that the host's
        // network changed, and clearing cooldowns here would immediately select the same bad endpoint again.
        self.transition(ConnectionState::Connecting);
        if let Err(cause) = self
            .connect_and_complete_token_logon(&mut client, &account_name, token)
            .await
        {
            self.discard_rejected_session_credential(&cause).await;
            return Err(SessionError::ReconnectFailure {
                cause: cause.reconnect_failure_cause(),
                replayable_requests,
                abandoned_requests,
            });
        }
        Ok(ReconnectOutcome {
            replayable_requests,
            abandoned_requests,
        })
    }

    /// Only a definitive token rejection invalidates the retained account. CM routing, service load,
    /// throttling, and protocol/transport failures do not establish that the credential is unusable.
    async fn discard_rejected_session_credential(&self, error: &SessionError) {
        if matches!(
            error,
            SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::AccessTokenLogon,
                cause: AuthenticationFailureCause::RemoteResult,
                // Steam EResult: InvalidPassword, Revoked, Expired.
                result: Some(5 | 26 | 27),
            }
        ) {
            *self.session_token.lock().await = None;
            *self.identity.lock().await = None;
        }
    }

    /// Sends `ClientHello` and completes an access-token logon on a connected client.
    async fn complete_token_logon(
        &self,
        client: &mut AsyncCmClient<C>,
        account_name: &str,
        token: SecretText,
    ) -> Result<(), SessionError> {
        self.transition(ConnectionState::Connected);
        self.transition(ConnectionState::Authenticating);
        if let Err(error) = client.send_client_hello(self.protocol_version).await {
            client.close();
            self.transition(ConnectionState::Disconnected);
            return Err(Self::map_client_error(error));
        }
        let result = client
            .access_token_logon(
                account_name,
                ProtoSecretString::new(token.expose_secret()),
                None,
                self.cell_id,
                self.machine_id.clone(),
                self.protocol_version,
            )
            .await;
        match result {
            Ok(value) if value.is_success() => {
                let identity = identity_from_logon(&value);
                self.configure_heartbeat(client, value)?;
                *self.identity.lock().await = Some(identity);
                *self.session_token.lock().await = Some(RestorableSession {
                    account_name: account_name.to_owned(),
                    token,
                });
                self.transition(ConnectionState::Authenticated);
                Ok(())
            }
            Ok(value) => {
                client.close();
                self.transition(ConnectionState::Disconnected);
                Err(authentication_failure(
                    AuthenticationFailureStage::AccessTokenLogon,
                    AuthenticationFailureCause::RemoteResult,
                    Some(value.eresult),
                ))
            }
            Err(error) => {
                client.close();
                self.transition(ConnectionState::Disconnected);
                Err(map_auth_client_error(
                    AuthenticationFailureStage::AccessTokenLogon,
                    error,
                ))
            }
        }
    }
}

/// Builds a credential-safe authentication failure.
fn authentication_failure(
    stage: AuthenticationFailureStage,
    cause: AuthenticationFailureCause,
    result: Option<i32>,
) -> SessionError {
    SessionError::AuthenticationFailure {
        stage,
        cause,
        result,
    }
}

/// Returns whether a token logon should move to another CM candidate.
///
/// Transport interruption and Steam's explicit `TryAnotherCM` result are candidate failures. Other remote
/// results are credential answers and remain terminal so a refused token is never retried as if it were a bad
/// route.
fn is_retryable_token_logon_failure(error: &SessionError) -> bool {
    matches!(
        error,
        SessionError::AuthenticationFailure { cause, .. } if cause.is_transport()
    ) || matches!(
        error,
        SessionError::AuthenticationFailure {
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(48),
            ..
        }
    ) || matches!(
        error,
        SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::CmTypedMessageNonProtobuf,
            ..
        }
    )
}

/// A CDN authorization answer tied to one requested host must not discard later directory candidates.
fn is_candidate_cdn_auth_failure(error: &AsyncCmClientError) -> bool {
    matches!(
        error,
        AsyncCmClientError::ServiceMethodFailed { .. } | AsyncCmClientError::InvalidCdnAuthToken
    )
}

impl<C: AsyncCmChannel + 'static, P: AccountPasswordProvider + ?Sized + 'static> SessionProvider
    for AccountSessionProvider<C, P>
{
    fn workshop_capabilities(&self) -> crate::SessionWorkshopCapabilities {
        crate::SessionWorkshopCapabilities::AUTHENTICATED
    }

    fn retained_refresh_token<'a>(&'a self) -> crate::BoxFuture<'a, Option<SecretText>> {
        // The token is read here only to hand the caller its own copy; this provider never logs, formats, or
        // keeps a second copy of it.
        Box::pin(async move {
            self.session_token
                .lock()
                .await
                .as_ref()
                .map(|session| session.token.clone())
        })
    }

    fn account_id<'a>(&'a self) -> crate::BoxFuture<'a, Option<u64>> {
        // Only the id is read out of the logon identity; the profile name stays where it is, and no token is
        // touched.
        Box::pin(async move {
            self.identity
                .lock()
                .await
                .as_ref()
                .and_then(|identity| identity.steam_id)
        })
    }

    fn capabilities(&self) -> SessionCapabilityReport {
        SessionCapabilityReport {
            capabilities: vec![
                SessionCapabilityDescriptor {
                    capability: SessionCapability::State,
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::Events,
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::AnonymousLogin,
                    available: false,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::AccountLogin,
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::ChallengeResponse,
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::Logout,
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::Reconnect,
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::SessionRestore,
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::Maintenance,
                    available: true,
                },
            ],
        }
    }

    fn state(&self) -> ConnectionState {
        *self
            .state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn reconnect<'a>(&'a self) -> BoxFuture<'a, Result<ReconnectOutcome, SessionError>> {
        Box::pin(async move { AccountSessionProvider::reconnect(self).await })
    }

    fn maintain<'a>(
        &'a self,
        policy: AutoReconnectPolicy,
    ) -> BoxFuture<'a, Result<SessionMaintenance, SessionError>> {
        Box::pin(async move { AccountSessionProvider::maintain(self, policy).await })
    }

    fn pump<'a>(&'a self) -> BoxFuture<'a, Result<SessionPump, SessionError>> {
        Box::pin(async move { AccountSessionProvider::pump(self).await })
    }

    fn published_file_details<'a>(
        &'a self,
        app_id: Option<u32>,
        published_file_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<ProtoPublishedFileDetails>, SessionError>> {
        Box::pin(async move {
            match self
                .read_published_file_details(app_id, published_file_ids)
                .await
            {
                Ok(details) => Ok(details),
                Err(error) if is_recoverable_published_file_read(error.cause) => {
                    // GetDetails is idempotent. The session that observed the dead generation owns the one
                    // reconnect and replay, so unrelated Workshop/session providers can never be crossed.
                    self.reconnect().await?;
                    self.read_published_file_details(app_id, published_file_ids)
                        .await
                        .map_err(|error| session_error_for(error.cause))
                }
                Err(error) => Err(session_error_for(error.cause)),
            }
        })
    }

    fn published_file_subscription_state<'a>(
        &'a self,
        app_id: u32,
        published_file_id: u64,
        list_type: u32,
    ) -> BoxFuture<'a, Result<Option<bool>, SessionError>> {
        Box::pin(async move {
            self.read_published_file_subscription_state(app_id, published_file_id, list_type)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_app_relationships<'a>(
        &'a self,
        published_file_id: u64,
    ) -> BoxFuture<'a, Result<Vec<ProtoPublishedFileAppRelationship>, SessionError>> {
        Box::pin(async move {
            self.read_published_file_app_relationships(published_file_id)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_search<'a>(
        &'a self,
        request: PublishedFileQueryFilesRequest,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileQueryFilesResponse, SessionError>> {
        Box::pin(async move {
            self.search_published_files(request)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_user_files<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileGetUserFilesResponse, SessionError>> {
        Box::pin(async move {
            self.read_published_file_user_files(
                steam_id,
                app_id,
                page,
                num_per_page,
                user_files_type,
            )
            .await
            .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_user_files_sorted<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
        sort: Option<sc_protocol::ProtoPublishedFileUserFilesSort>,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileGetUserFilesResponse, SessionError>> {
        Box::pin(async move {
            self.read_published_file_user_files_sorted(
                steam_id,
                app_id,
                page,
                num_per_page,
                user_files_type,
                sort,
            )
            .await
            .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_comments<'a>(
        &'a self,
        request: ProtoCommunityGetCommentThreadRequest,
    ) -> BoxFuture<'a, Result<ProtoCommunityGetCommentThreadResponse, SessionError>> {
        Box::pin(async move {
            self.read_published_file_comments(request)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_post_comment<'a>(
        &'a self,
        request: ProtoCommunityPostCommentToThreadRequest,
    ) -> BoxFuture<'a, Result<ProtoCommunityPostCommentToThreadResponse, SessionError>> {
        Box::pin(async move {
            self.post_published_file_comment(request)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_set_subscribed<'a>(
        &'a self,
        published_file_id: u64,
        subscribed: bool,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async move {
            self.set_published_file_subscribed(published_file_id, subscribed)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_set_favorited<'a>(
        &'a self,
        published_file_id: u64,
        favorited: bool,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async move {
            self.set_published_file_favorited(published_file_id, favorited)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn published_file_can_subscribe<'a>(
        &'a self,
        published_file_id: u64,
    ) -> BoxFuture<'a, Result<bool, SessionError>> {
        Box::pin(async move {
            self.read_published_file_can_subscribe(published_file_id)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn workshop_depot_facts<'a>(
        &'a self,
        app_id: u32,
        branch: &'a str,
    ) -> BoxFuture<'a, Result<crate::WorkshopDepotFacts, SessionError>> {
        Box::pin(async move { self.read_workshop_depot_facts(app_id, branch).await })
    }

    fn player_link_details<'a>(
        &'a self,
        account_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<ProtoPlayerLinkDetails>, SessionError>> {
        Box::pin(async move {
            self.read_player_link_details(account_ids)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn owned_games<'a>(
        &'a self,
        app_id: u32,
    ) -> BoxFuture<'a, Result<ProtoPlayerGetOwnedGamesResponse, SessionError>> {
        Box::pin(async move {
            self.read_owned_games(app_id)
                .await
                .map_err(|error| session_error_for(error.cause))
        })
    }

    fn restore_session<'a>(
        &'a self,
        account_name: &'a str,
        token: SecretText,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(
            async move { AccountSessionProvider::restore_session(self, account_name, token).await },
        )
    }

    /// Reports state and protocol counters without blocking the live session.
    ///
    /// A non-blocking read keeps a metrics call from perturbing or serializing protocol work. If the
    /// client is busy, the state is still reported with `counters: None`. No credential, token, or
    /// payload byte is ever included.
    fn metrics(&self) -> Option<crate::SessionMetrics> {
        Some(crate::SessionMetrics {
            state: self.state(),
            counters: self.client.try_lock().ok().map(|client| client.counters()),
        })
    }

    fn events(&self) -> EventReceiver<SessionEvent> {
        self.events.subscribe()
    }

    fn login<'a>(&'a self, request: LoginRequest) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async move {
            let LoginRequest::Account { account_name } = request else {
                return Err(SessionError::UnsupportedSchema {
                    capability: ServiceCapability("anonymous_login".to_owned()),
                });
            };
            if account_name.is_empty() || account_name.chars().any(char::is_control) {
                return Err(SessionError::AdapterFailure);
            }
            let _operation = self.begin_operation("login").await;
            if self.state() == ConnectionState::Authenticated {
                let same_account = self
                    .session_token
                    .lock()
                    .await
                    .as_ref()
                    .is_some_and(|stored| stored.account_name.eq_ignore_ascii_case(&account_name));
                return if same_account {
                    Ok(())
                } else {
                    // Switching accounts requires explicit teardown; never report the old account's
                    // authenticated state as a successful login of the newly requested account.
                    Err(authentication_failure(
                        AuthenticationFailureStage::AccessTokenLogon,
                        AuthenticationFailureCause::InvalidInput,
                        None,
                    ))
                };
            }
            // One host login command owns one password lease. Candidate failover must not ask the
            // one-shot FFI password slot again after the first CM consumed it.
            let password = self.password_provider.password(&account_name).await?;
            let max_attempts = self
                .connect_policy
                .max_attempts
                .clamp(1, MAX_TOKEN_LOGON_ATTEMPTS);
            let mut attempt = 0_u32;
            loop {
                attempt = attempt.saturating_add(1);
                self.transition(ConnectionState::Connecting);
                let candidate = {
                    let mut client = self.client.lock().await;
                    let mut discovery = self.discovery.lock().await;
                    match client
                        .connect_with_discovery_at(
                            &mut discovery,
                            self.connect_policy,
                            self.started_at.elapsed(),
                        )
                        .await
                    {
                        Ok(candidate) => candidate,
                        Err(error) => {
                            self.transition(ConnectionState::Disconnected);
                            return Err(Self::map_connect_error(error));
                        }
                    }
                };
                self.transition(ConnectionState::Connected);
                match self.authenticate(account_name.clone(), &password).await {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        let mut client = self.client.lock().await;
                        client.close();
                        self.transition(ConnectionState::Disconnected);
                        if attempt >= max_attempts || !is_retryable_token_logon_failure(&error) {
                            return Err(error);
                        }
                        let mut discovery = self.discovery.lock().await;
                        let _ = discovery.record_failure_at(
                            candidate.endpoint(),
                            DiscoveryFailure::ConnectionReset,
                            self.started_at.elapsed(),
                        );
                    }
                }
            }
        })
    }

    fn respond_to_challenge<'a>(
        &'a self,
        response: crate::ChallengeResponse,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async move {
            let _operation = self.begin_operation("respond_to_challenge").await;
            let pending = self
                .pending
                .lock()
                .await
                .clone()
                .ok_or(SessionError::AdapterFailure)?;
            if pending.challenge_id != response.challenge_id {
                return Err(SessionError::AdapterFailure);
            }
            if pending.code_type == AuthSessionGuardType::DeviceConfirmation {
                return Err(SessionError::UnsupportedSchema {
                    capability: ServiceCapability("device_confirmation_response".to_owned()),
                });
            }
            let mut client = self.client.lock().await;
            client
                .update_auth_session_with_steam_guard_code(
                    &sc_protocol::UpdateAuthSessionWithSteamGuardCodeRequest {
                        client_id: Some(pending.client_id),
                        steamid: Some(pending.steamid),
                        code: Some(response.expose_answer().to_owned()),
                        code_type: Some(pending.code_type as i32),
                    },
                )
                .await
                .map_err(|error| {
                    map_auth_client_error(AuthenticationFailureStage::GuardCode, error)
                })?;
            self.poll_until_authenticated(&mut client, pending).await
        })
    }

    fn guard_choices<'a>(&'a self) -> BoxFuture<'a, Vec<SteamGuardChoice>> {
        Box::pin(async move {
            self.pending
                .lock()
                .await
                .as_ref()
                .map(|pending| pending.allowed.clone())
                .unwrap_or_default()
        })
    }

    /// Selects another confirmation the service said this account may use.
    ///
    /// Selecting a code is what lets an account whose owner prefers to type a Steam Guard code do so instead of
    /// approving in the mobile app; selecting the confirmation back is the reverse. Only a choice the service
    /// offered is accepted, and the selection is published again as a challenge so a host re-renders from it.
    fn choose_guard<'a>(
        &'a self,
        choice: SteamGuardChoice,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async move {
            let (challenge_id, changed) = {
                let mut pending = self.pending.lock().await;
                let pending = pending.as_mut().ok_or(SessionError::AdapterFailure)?;
                if !pending.allowed.contains(&choice) {
                    return Err(SessionError::UnsupportedSchema {
                        capability: ServiceCapability("guard_choice_not_allowed".to_owned()),
                    });
                }
                let code_type = guard_type_for_choice(choice);
                let changed = pending.code_type != code_type;
                pending.code_type = code_type;
                (pending.challenge_id.clone(), changed)
            };
            if !changed {
                return Ok(());
            }
            let challenge = match choice {
                SteamGuardChoice::EmailCode => AuthenticationChallenge::Email { challenge_id },
                SteamGuardChoice::DeviceCode => AuthenticationChallenge::Mobile { challenge_id },
                SteamGuardChoice::DeviceConfirmation => {
                    AuthenticationChallenge::DeviceConfirmation { challenge_id }
                }
            };
            self.events
                .publish(SessionEvent::AuthenticationChallenge(challenge))
                .map(|_| ())
                .map_err(|_| SessionError::Closed)
        })
    }

    fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async move {
            let _operation = self.begin_operation("logout").await;
            // A logout must not leave a restorable token behind.
            *self.session_token.lock().await = None;
            *self.identity.lock().await = None;
            let mut client = self.client.lock().await;
            let result = client.shutdown().await;
            client.close();
            *self.pending.lock().await = None;
            self.transition(ConnectionState::Disconnected);
            let _ = self
                .events
                .publish(SessionEvent::LoggedOut { revoked: false });
            result.map_err(Self::map_client_error)
        })
    }
}

impl<C: AsyncCmChannel + 'static, P: AccountPasswordProvider + ?Sized + 'static> fmt::Debug
    for AccountSessionProvider<C, P>
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccountSessionProvider")
            .field("state", &self.state())
            .field("protocol_version", &self.protocol_version)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChallengeKind {
    Email,
    Mobile,
    DeviceConfirmation,
}

fn challenge_for_confirmation(
    confirmation: &sc_protocol::AuthenticationAllowedConfirmation,
) -> Option<(ChallengeKind, AuthSessionGuardType)> {
    match confirmation.confirmation_type {
        Some(value) if value == AuthSessionGuardType::EmailCode as i32 => {
            Some((ChallengeKind::Email, AuthSessionGuardType::EmailCode))
        }
        Some(value) if value == AuthSessionGuardType::DeviceCode as i32 => {
            Some((ChallengeKind::Mobile, AuthSessionGuardType::DeviceCode))
        }
        Some(value) if value == AuthSessionGuardType::DeviceConfirmation as i32 => Some((
            ChallengeKind::DeviceConfirmation,
            AuthSessionGuardType::DeviceConfirmation,
        )),
        _ => None,
    }
}

/// The service's own type for a choice. Total, because a choice is always one of the three.
fn guard_type_for_choice(choice: SteamGuardChoice) -> AuthSessionGuardType {
    match choice {
        SteamGuardChoice::EmailCode => AuthSessionGuardType::EmailCode,
        SteamGuardChoice::DeviceCode => AuthSessionGuardType::DeviceCode,
        SteamGuardChoice::DeviceConfirmation => AuthSessionGuardType::DeviceConfirmation,
    }
}

/// Every confirmation the service said this account may use.
fn allowed_choices(
    confirmations: &[sc_protocol::AuthenticationAllowedConfirmation],
) -> Vec<SteamGuardChoice> {
    if confirmations.iter().any(|confirmation| {
        confirmation.confirmation_type == Some(AuthSessionGuardType::None as i32)
    }) {
        return Vec::new();
    }
    SteamGuardChoice::ALL
        .into_iter()
        .filter(|choice| {
            let wanted = guard_type_for_choice(*choice) as i32;
            confirmations
                .iter()
                .any(|confirmation| confirmation.confirmation_type == Some(wanted))
        })
        .collect()
}

/// The confirmation to select when the host has not selected one.
///
/// An approval tapped in the Steam mobile app wins whenever the account allows it. Steam's own list order is
/// not a contract - the schema carries `allowed_confirmations` as a plain `repeated` field with no ordering
/// note - so taking the first entry, which this used to do, announced an emailed or authenticator code for an
/// account whose owner had configured the phone approval. Every other case keeps the service's order.
fn preferred_confirmation(
    confirmations: &[sc_protocol::AuthenticationAllowedConfirmation],
) -> Option<(ChallengeKind, AuthSessionGuardType)> {
    if confirmations.iter().any(|confirmation| {
        confirmation.confirmation_type == Some(AuthSessionGuardType::None as i32)
    }) {
        return None;
    }
    let mapped: Vec<(ChallengeKind, AuthSessionGuardType)> = confirmations
        .iter()
        .filter_map(challenge_for_confirmation)
        .collect();
    mapped
        .iter()
        .find(|(kind, _)| matches!(kind, ChallengeKind::DeviceConfirmation))
        .or_else(|| mapped.first())
        .copied()
}

fn challenge_preflight_poll_count(challenge: Option<(ChallengeKind, AuthSessionGuardType)>) -> u32 {
    u32::from(challenge.is_some())
}

fn bounded_poll_interval(interval: Option<f32>) -> Duration {
    let seconds = interval
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0);
    Duration::from_secs_f32(seconds.clamp(0.25, 60.0))
}

#[cfg(test)]
mod guard_choice_tests {
    use super::*;

    fn allowed(value: AuthSessionGuardType) -> sc_protocol::AuthenticationAllowedConfirmation {
        sc_protocol::AuthenticationAllowedConfirmation {
            confirmation_type: Some(value as i32),
            associated_message: None,
        }
    }

    #[test]
    fn a_mobile_approval_is_selected_even_when_a_code_is_listed_first() {
        // Steam's list order is not a contract, and the account whose owner approves in the mobile app used to
        // be told to type a code whenever an emailed or authenticator code happened to be listed first.
        let confirmations = vec![
            allowed(AuthSessionGuardType::EmailCode),
            allowed(AuthSessionGuardType::DeviceConfirmation),
        ];
        assert_eq!(
            preferred_confirmation(&confirmations),
            Some((
                ChallengeKind::DeviceConfirmation,
                AuthSessionGuardType::DeviceConfirmation
            ))
        );
        // The host is told the whole set, in the order it should offer them.
        assert_eq!(
            allowed_choices(&confirmations),
            vec![
                SteamGuardChoice::DeviceConfirmation,
                SteamGuardChoice::EmailCode
            ]
        );
    }

    #[test]
    fn a_no_guard_confirmation_never_becomes_a_code_challenge() {
        // Steam may describe the account's supported alternatives beside `None`. `None` means this login can
        // complete by polling without user confirmation, so merely seeing another available method must not
        // force the host into a Guard prompt.
        let confirmations = vec![
            allowed(AuthSessionGuardType::None),
            allowed(AuthSessionGuardType::DeviceCode),
        ];
        assert_eq!(preferred_confirmation(&confirmations), None);
        assert!(allowed_choices(&confirmations).is_empty());
    }

    #[test]
    fn an_authenticator_code_is_selected_when_it_is_all_that_is_offered() {
        let confirmations = vec![allowed(AuthSessionGuardType::DeviceCode)];
        assert_eq!(
            preferred_confirmation(&confirmations),
            Some((ChallengeKind::Mobile, AuthSessionGuardType::DeviceCode))
        );
        assert_eq!(
            allowed_choices(&confirmations),
            vec![SteamGuardChoice::DeviceCode]
        );
    }

    #[test]
    fn an_email_code_is_selected_when_it_is_all_that_is_offered() {
        let confirmations = vec![allowed(AuthSessionGuardType::EmailCode)];
        assert_eq!(
            preferred_confirmation(&confirmations),
            Some((ChallengeKind::Email, AuthSessionGuardType::EmailCode))
        );
        assert_eq!(
            allowed_choices(&confirmations),
            vec![SteamGuardChoice::EmailCode]
        );
    }

    #[test]
    fn a_confirmation_type_this_build_does_not_offer_is_not_a_choice() {
        // EmailConfirmation and MachineToken are real service types this build cannot answer, so an account
        // that allows only one of them keeps the poll fallback instead of being offered a choice.
        let confirmations = vec![
            allowed(AuthSessionGuardType::EmailConfirmation),
            allowed(AuthSessionGuardType::MachineToken),
        ];
        assert_eq!(preferred_confirmation(&confirmations), None);
        assert!(allowed_choices(&confirmations).is_empty());
    }

    #[test]
    fn explicit_challenges_get_one_immediate_status_check_without_delay() {
        assert_eq!(challenge_preflight_poll_count(None), 0);
        assert_eq!(
            challenge_preflight_poll_count(Some((
                ChallengeKind::Email,
                AuthSessionGuardType::EmailCode,
            ))),
            1
        );
        assert_eq!(
            challenge_preflight_poll_count(Some((
                ChallengeKind::Mobile,
                AuthSessionGuardType::DeviceCode,
            ))),
            1
        );
        assert_eq!(
            challenge_preflight_poll_count(Some((
                ChallengeKind::DeviceConfirmation,
                AuthSessionGuardType::DeviceConfirmation,
            ))),
            1
        );
    }

    #[test]
    fn only_the_two_code_choices_are_codes() {
        assert!(SteamGuardChoice::EmailCode.is_code());
        assert!(SteamGuardChoice::DeviceCode.is_code());
        assert!(!SteamGuardChoice::DeviceConfirmation.is_code());
        assert_eq!(
            guard_type_for_choice(SteamGuardChoice::DeviceConfirmation),
            AuthSessionGuardType::DeviceConfirmation
        );
    }
}

/// Builds the credential-authentication request for one account logon.
///
/// The session is requested as **persistent**, which is the pinned schema's own default. That is not a
/// preference: the CM access-token logon inside this flow consumes the refresh token, and the same token is
/// what the host is handed to persist and to replay through `restore_session` on a later start (ADR 0025
/// requires "restore on a fresh process without a password"). A credential session requested as ephemeral
/// issues a token that is only good for the flow that obtained it, so that later standalone logon is refused
/// with `InvalidPassword` (EResult 5) at `AccessTokenLogon`. An account identity the host supplied still
/// rides the request as the `device_details.machine_id` the platform owns (ADR 0010).
fn begin_auth_session_request(
    account_name: String,
    encrypted_password: ProtoSecretString,
    encryption_timestamp: Option<u64>,
    machine_id: Option<&[u8]>,
) -> BeginAuthSessionViaCredentialsRequest {
    BeginAuthSessionViaCredentialsRequest {
        device_friendly_name: Some("Steam Content SDK".to_owned()),
        account_name: Some(account_name),
        encrypted_password: Some(encrypted_password),
        encryption_timestamp,
        remember_login: Some(true),
        platform_type: Some(AuthTokenPlatformType::SteamClient as i32),
        persistence: Some(SessionPersistence::Persistent as i32),
        website_id: Some("Client".to_owned()),
        device_details: machine_id.map(|machine_id| AuthenticationDeviceDetails {
            device_friendly_name: Some("Steam Content SDK".to_owned()),
            platform_type: Some(AuthTokenPlatformType::SteamClient as i32),
            os_type: Some(-184),
            machine_id: Some(machine_id.to_vec()),
            ..AuthenticationDeviceDetails::default()
        }),
        guard_data: None,
        language: Some(0),
        qos_level: Some(2),
    }
}

// Steam's authentication poll returns a subordinate access token and a refresh token. The CM
// ClientLogon `access_token` field expects the refresh token used by the Steam client session.
fn cm_logon_token(
    response: &sc_protocol::PollAuthSessionStatusResponse,
) -> Option<sc_protocol::ProtoSecretString> {
    response.refresh_token.clone()
}

fn encrypt_password_from_key(
    key: &sc_protocol::GetPasswordRsaPublicKeyResponse,
    password: &str,
) -> Result<sc_protocol::ProtoSecretString, sc_protocol::PasswordEncryptionError> {
    encrypt_password(
        key.publickey_mod.as_deref().unwrap_or_default(),
        key.publickey_exp.as_deref().unwrap_or_default(),
        password,
    )
}

fn map_auth_client_error(
    stage: AuthenticationFailureStage,
    error: AsyncCmClientError,
) -> SessionError {
    let (cause, result) = match error {
        AsyncCmClientError::ServiceMethodFailed { result } => {
            (AuthenticationFailureCause::RemoteResult, result)
        }
        AsyncCmClientError::ClientLoggedOff { result } => {
            (AuthenticationFailureCause::RemoteResult, result)
        }
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Eof) => {
            (AuthenticationFailureCause::RemoteClosed, None)
        }
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::ReadTimeout,
        )) => (AuthenticationFailureCause::ReadTimeout, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Io(_),
        )) => (AuthenticationFailureCause::TransportIo, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::EndOfStream
                | sc_protocol::Steam3ChannelError::TruncatedEnvelope { .. },
            ),
        )) => (AuthenticationFailureCause::RemoteClosed, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::ReadTimeout
                | sc_protocol::Steam3ChannelError::ReadTimeoutAt { .. },
            ),
        )) => (AuthenticationFailureCause::ReadTimeout, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(sc_protocol::Steam3ChannelError::Io(error)),
        )) if matches!(
            error.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::UnexpectedEof
        ) =>
        {
            (AuthenticationFailureCause::RemoteClosed, None)
        }
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidEnvelope
                | sc_protocol::Steam3ChannelError::EnvelopeTooLarge { .. }
                | sc_protocol::Steam3ChannelError::InvalidMagic { .. },
            ),
        )) => (AuthenticationFailureCause::Steam3Envelope, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidCiphertext,
            ),
        )) => (AuthenticationFailureCause::Steam3Ciphertext, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidPadding,
            ),
        )) => (AuthenticationFailureCause::Steam3Padding, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::HmacMismatch,
            ),
        )) => (AuthenticationFailureCause::Steam3Hmac, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::UnexpectedMessage { .. }
                | sc_protocol::Steam3ChannelError::InvalidProtocolVersion { .. }
                | sc_protocol::Steam3ChannelError::InvalidUniverse { .. }
                | sc_protocol::Steam3ChannelError::InvalidChallengeLength { .. }
                | sc_protocol::Steam3ChannelError::InvalidHandshake
                | sc_protocol::Steam3ChannelError::InvalidResult { .. }
                | sc_protocol::Steam3ChannelError::InvalidKey
                | sc_protocol::Steam3ChannelError::RsaEncryptionFailed
                | sc_protocol::Steam3ChannelError::RandomnessFailed
                | sc_protocol::Steam3ChannelError::InvalidCrc,
            ),
        )) => (AuthenticationFailureCause::Steam3Handshake, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(sc_protocol::Steam3ChannelError::Io(_)),
        )) => (AuthenticationFailureCause::TransportIo, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(_),
        )) => (AuthenticationFailureCause::Steam3Message, None),
        AsyncCmClientError::Link(_) => (AuthenticationFailureCause::TransportOther, None),
        AsyncCmClientError::HeartbeatTimedOut => (AuthenticationFailureCause::Timeout, None),
        AsyncCmClientError::UnexpectedResponse { .. }
        | AsyncCmClientError::ServiceMethodNameMismatch { .. } => {
            (AuthenticationFailureCause::UnexpectedResponse, None)
        }
        AsyncCmClientError::Envelope(_) => (AuthenticationFailureCause::CmEnvelope, None),
        AsyncCmClientError::Message(_) => (AuthenticationFailureCause::CmMessage, None),
        AsyncCmClientError::Typed(error) => (map_typed_message_cause(&error), None),
        AsyncCmClientError::Route(_) => (AuthenticationFailureCause::CmRoute, None),
        _ => (AuthenticationFailureCause::InvalidInput, None),
    };
    SessionError::AuthenticationFailure {
        stage,
        cause,
        result,
    }
}

/// Classifies a content control-plane failure without flattening a lost CM generation into a refusal.
///
/// A service answer remains at the operation's own stage. Link loss, CM logoff, and timeouts mean the request's
/// session can no longer be trusted, so callers must retire that authorization epoch rather than interpret the
/// failure as a product-info, directory, Depot Key, Manifest Request Code, or CDN-token refusal.
fn control_plane_resolution_failure(
    stage: crate::content_target::ContentResolutionStage,
    probe_stage: AccountContentProbeStage,
    error: AsyncCmClientError,
) -> crate::content_target::ContentResolutionError {
    use crate::content_target::{ContentResolutionError, ContentResolutionStage};

    let session_generation_lost = is_cm_session_loss(&error);
    let mapped = map_content_probe_error(probe_stage, error);
    ContentResolutionError {
        stage: if session_generation_lost {
            ContentResolutionStage::SessionGenerationLost
        } else {
            stage
        },
        result: mapped.result,
        cdn: None,
        manifest: None,
    }
}

fn manifest_request_code_resolution_failure(
    error: AsyncCmClientError,
) -> crate::content_target::ContentResolutionError {
    control_plane_resolution_failure(
        crate::content_target::ContentResolutionStage::ManifestRequestCode,
        AccountContentProbeStage::PicsProductInfo,
        error,
    )
}

/// Builds the resolution failure for a fetched manifest the local decode chain refused.
///
/// The stage alone said only that decoding failed; which of the container, envelope, name, or structural
/// rules refused the document was invisible. The reason word is the same redaction-safe descriptor the
/// diagnostics probes report (`sc_depot::downloaded_manifest_rejection`), so a receipt line and a host line
/// read alike and there is one mapping rather than two. It is a static word: nothing from the document -
/// no byte, path, size, identity, key, or URL - travels with it.
fn manifest_decode_failure(
    error: sc_depot::DownloadedManifestError,
) -> crate::content_target::ContentResolutionError {
    use crate::content_target::{ContentResolutionError, ContentResolutionStage};
    ContentResolutionError {
        stage: ContentResolutionStage::ManifestDecode,
        result: None,
        cdn: None,
        manifest: Some(sc_depot::downloaded_manifest_rejection(&error)),
    }
}

/// Loads one durable entry and removes it when full content validation rejects it.
fn load_cached_manifest(
    cache: &sc_storage::ContentCache,
    key: sc_storage::ManifestCacheKey,
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
    depot_key: [u8; 32],
) -> Option<(
    sc_types::DepotManifest,
    std::collections::BTreeMap<sc_types::RelativePath, [u8; 20]>,
)> {
    let bytes = cache.load_manifest(key).ok().flatten()?;
    match decode_manifest_bytes(app_id, depot_id, manifest_id, depot_key, &bytes) {
        Ok(decoded) => Some(decoded),
        Err(_) => {
            let _ = cache.remove_manifest(key);
            None
        }
    }
}

/// Fully extracts and validates cached or freshly fetched manifest bytes under the current depot key.
fn decode_manifest_bytes(
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
    depot_key: [u8; 32],
    bytes: &[u8],
) -> Result<
    (
        sc_types::DepotManifest,
        std::collections::BTreeMap<sc_types::RelativePath, [u8; 20]>,
    ),
    sc_depot::DownloadedManifestError,
> {
    let container =
        sc_depot::extract_manifest_container(bytes, sc_depot::ManifestContainerLimits::default())?;
    let validated = sc_depot::decode_content_manifest_envelope_with_key(
        sc_depot::ContentManifestIdentity {
            app_id: sc_types::AppId::new(u64::from(app_id)),
            depot_id: sc_types::DepotId::new(u64::from(depot_id)),
            manifest_id: sc_types::ManifestId::new(manifest_id),
        },
        &container,
        sc_depot::ContentManifestDecodeLimits::default(),
        sc_depot::ContentManifestLimits::default(),
        Some(&depot_key),
    )?;
    let expected_file_sha1 = validated
        .files()
        .iter()
        .filter_map(|file| {
            file.sha_content()
                .copied()
                .map(|hash| (file.filename().clone(), hash))
        })
        .collect();
    Ok((manifest_from_validated(&validated), expected_file_sha1))
}

/// Converts a validated real manifest into the model the download plan consumes.
///
/// A real manifest states no compression method - the payload declares it - so every chunk records `Stored` as
/// the documented placeholder and the decode path reads the container from the payload itself.
fn manifest_from_validated(
    validated: &sc_depot::StructurallyValidatedContentManifest,
) -> sc_types::DepotManifest {
    sc_types::DepotManifest {
        app_id: sc_types::AppId::new(validated.app_id().get()),
        depot_id: sc_types::DepotId::new(validated.depot_id().get()),
        manifest_id: sc_types::ManifestId::new(validated.manifest_id().get()),
        files: validated
            .files()
            .iter()
            .map(|file| sc_types::ManifestFile {
                path: file.filename().clone(),
                size: file.size(),
                flags: file.flags(),
                chunks: file
                    .chunks()
                    .iter()
                    .map(|chunk| sc_types::ManifestChunk {
                        id: chunk.id(),
                        offset: chunk.offset(),
                        compressed_size: chunk.size_compressed(),
                        uncompressed_size: chunk.size_original(),
                        checksum: chunk.crc(),
                        compression: sc_types::ChunkCompression::Stored,
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn map_content_probe_error(
    stage: AccountContentProbeStage,
    error: AsyncCmClientError,
) -> AccountContentProbeError {
    if let AsyncCmClientError::PicsProductInfoCollectionFailed {
        diagnostics,
        source,
    } = error
    {
        let mut mapped = map_content_probe_error(stage, *source);
        let diagnostics = *diagnostics;
        mapped.product_info_pages_received = Some(diagnostics.pages_received);
        mapped.product_info_response_pending = diagnostics.response_pending;
        mapped.product_info_diagnostics = Some(Box::new(diagnostics));
        return mapped;
    }
    let (cause, result) = match error {
        AsyncCmClientError::PicsTokenDenied { .. } => {
            (AccountContentProbeCause::PicsTokenDenied, None)
        }
        AsyncCmClientError::PicsTokenMissing { .. } => {
            (AccountContentProbeCause::PicsTokenMissing, None)
        }
        AsyncCmClientError::ServiceMethodFailed { result }
        | AsyncCmClientError::ClientLoggedOff { result } => {
            (AccountContentProbeCause::RemoteResult, result)
        }
        AsyncCmClientError::ServiceMethodTimeout { .. } | AsyncCmClientError::HeartbeatTimedOut => {
            (AccountContentProbeCause::ReadTimeout, None)
        }
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Eof) => {
            (AccountContentProbeCause::RemoteClosed, None)
        }
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::ReadTimeout,
        )) => (AccountContentProbeCause::ReadTimeout, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::ReadTimeout
                | sc_protocol::Steam3ChannelError::ReadTimeoutAt { .. },
            ),
        )) => (AccountContentProbeCause::ReadTimeout, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Io(_),
        )) => (AccountContentProbeCause::TransportIo, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::EndOfStream
                | sc_protocol::Steam3ChannelError::TruncatedEnvelope { .. },
            ),
        )) => (AccountContentProbeCause::RemoteClosed, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(sc_protocol::Steam3ChannelError::Io(error)),
        )) if matches!(
            error.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::UnexpectedEof
        ) =>
        {
            (AccountContentProbeCause::RemoteClosed, None)
        }
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(sc_protocol::Steam3ChannelError::Io(_)),
        )) => (AccountContentProbeCause::TransportIo, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidEnvelope
                | sc_protocol::Steam3ChannelError::EnvelopeTooLarge { .. }
                | sc_protocol::Steam3ChannelError::InvalidMagic { .. },
            ),
        )) => (AccountContentProbeCause::Steam3Envelope, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidCiphertext,
            ),
        )) => (AccountContentProbeCause::Steam3Ciphertext, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidPadding,
            ),
        )) => (AccountContentProbeCause::Steam3Padding, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::HmacMismatch,
            ),
        )) => (AccountContentProbeCause::Steam3Hmac, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::UnexpectedMessage { .. },
            ),
        )) => (AccountContentProbeCause::Steam3UnexpectedMessage, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidResult { .. },
            ),
        )) => (AccountContentProbeCause::Steam3InvalidResult, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::AllocationFailed,
            ),
        )) => (AccountContentProbeCause::Steam3Allocation, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(
                sc_protocol::Steam3ChannelError::InvalidProtocolVersion { .. }
                | sc_protocol::Steam3ChannelError::InvalidUniverse { .. }
                | sc_protocol::Steam3ChannelError::InvalidChallengeLength { .. }
                | sc_protocol::Steam3ChannelError::InvalidHandshake
                | sc_protocol::Steam3ChannelError::InvalidKey
                | sc_protocol::Steam3ChannelError::RsaEncryptionFailed
                | sc_protocol::Steam3ChannelError::RandomnessFailed
                | sc_protocol::Steam3ChannelError::InvalidCrc,
            ),
        )) => (AccountContentProbeCause::Steam3Handshake, None),
        AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
            sc_protocol::AsyncTcpChannelError::Steam3(_),
        )) => (AccountContentProbeCause::Steam3Message, None),
        AsyncCmClientError::Link(_) => (AccountContentProbeCause::TransportOther, None),
        AsyncCmClientError::Envelope(_) => (AccountContentProbeCause::CmEnvelope, None),
        AsyncCmClientError::Message(_) => (AccountContentProbeCause::CmMessage, None),
        AsyncCmClientError::Typed(_) => (AccountContentProbeCause::CmTypedMessage, None),
        AsyncCmClientError::Route(_) => (AccountContentProbeCause::CmRoute, None),
        AsyncCmClientError::UnexpectedResponse { .. }
        | AsyncCmClientError::ServiceMethodNameMismatch { .. } => {
            (AccountContentProbeCause::UnexpectedResponse, None)
        }
        AsyncCmClientError::InvalidUserFilesRequest => {
            (AccountContentProbeCause::LocalUserFilesRequestRefused, None)
        }
        _ => (AccountContentProbeCause::UnenumeratedClientRefusal, None),
    };
    AccountContentProbeError {
        stage,
        cause,
        result,
        product_info_pages_received: None,
        product_info_response_pending: None,
        product_info_diagnostics: None,
    }
}

fn map_typed_message_cause(error: &sc_protocol::TypedMessageError) -> AuthenticationFailureCause {
    match error {
        sc_protocol::TypedMessageError::Message(_) => {
            AuthenticationFailureCause::CmTypedMessageBody
        }
        sc_protocol::TypedMessageError::Proto(_) => AuthenticationFailureCause::CmTypedMessageProto,
        sc_protocol::TypedMessageError::NonProtobuf { .. } => {
            AuthenticationFailureCause::CmTypedMessageNonProtobuf
        }
        sc_protocol::TypedMessageError::MultiDepthExceeded { .. } => {
            AuthenticationFailureCause::CmTypedMessageMultiDepth
        }
        sc_protocol::TypedMessageError::MultiChild { source, .. } => {
            map_typed_message_cause(source)
        }
    }
}

impl From<EventBusError> for AccountSessionProviderError {
    fn from(_value: EventBusError) -> Self {
        Self::EventBus
    }
}

/// Redacted receipt of one real Manifest fetch and read.
///
/// It carries counts, identities, lengths and one digest. The bytes, the CDN URL, the CDN token and the
/// manifest request code never leave this call.
/// Applies one AppInfo buffer's structural read to a probe and returns the depot identities it declared.
///
/// A document the reader rejects leaves its own error in the probe and contributes no identity, so a reading
/// can never show "no depots" for a document that was not read. This is a free function so the rule is
/// testable without a session.
fn apply_app_info_structure(probe: &mut WorkshopResolutionProbe, buffer: &[u8]) -> Vec<u32> {
    match read_product_info(buffer, 64) {
        Ok((structure, _names)) => {
            probe.has_depots = structure.has_depots;
            probe.depot_section_keys = structure.depot_section_keys;
            probe.numeric_depot_keys = structure.depot_section_numeric_keys;
            structure.depot_ids
        }
        Err(error) => {
            probe.structure_error = Some(error);
            Vec::new()
        }
    }
}

/// What one published-file details read reports: identities, counts and presence flags only.
///
/// The item's title, file name and preview URL are never carried here; a caller that needs them reads the
/// typed response, and a receipt that a log can hold says only whether each was present.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileDetailsProbe {
    /// The App whose Workshop was asked.
    pub app_id: u32,
    /// The published file that was asked about.
    pub published_file_id: u64,
    /// How many items the response held.
    pub items: u32,
    /// The service's result for the first item; `1` is success.
    pub result: u32,
    /// Whether the service reported a title.
    pub title_present: bool,
    /// Whether the service reported a file name.
    pub file_name_present: bool,
    /// Whether the service reported a preview URL.
    pub preview_present: bool,
    /// The item's content size in bytes.
    pub file_size: u64,
    /// The App that created the item, when the service reported it.
    pub creator_app_id: Option<u32>,
    /// The App the item is consumed by, when the service reported it.
    pub consumer_app_id: Option<u32>,
    /// The item's visibility.
    pub visibility: u32,
    /// Whether the item is banned.
    pub banned: bool,
    /// How many accounts subscribe to the item.
    pub subscriptions: u32,
    /// How many accounts have favourited the item.
    pub favorited: u32,
    /// When the item was created, in Unix seconds.
    pub time_created: u32,
    /// What stopped the read, when something did.
    pub cause: Option<AccountContentProbeCause>,
    /// Counters observed while reading.
    pub counters: CmClientCounters,
}

/// What one published-file search reports: counts, identities and flags only.
///
/// The search text itself is never carried: a receipt says whether a query was present, not what it was.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileSearchProbe {
    /// The App whose Workshop was searched.
    pub app_id: u32,
    /// Whether the request carried a search text.
    pub query_present: bool,
    /// The page that was requested.
    pub page: u32,
    /// How many items one page could hold.
    pub num_per_page: u32,
    /// How many items the query matched in total.
    pub total: u32,
    /// How many items this page held.
    pub items: u32,
    /// The first item's identity, when the page was not empty.
    pub first_item_id: Option<u64>,
    /// The first item's own service result.
    pub first_result: u32,
    /// Whether any item on the page reported a preview URL.
    pub any_preview: bool,
    /// Whether any item on the page is banned.
    pub any_banned: bool,
    /// Whether the service offered a cursor for the next page.
    pub has_next_cursor: bool,
    /// What stopped the search, when something did.
    pub cause: Option<AccountContentProbeCause>,
    /// Counters observed while searching.
    pub counters: CmClientCounters,
}

/// Greatest number of item identities one details read may ask for.
const MAX_PUBLISHED_FILE_IDS: usize = 16;
/// A passive host maintenance drain must yield promptly to foreground service reads.
const MAINTENANCE_PUMP_WAIT_MS: u64 = 250;

/// The typed rejection a published-file call makes before it touches the wire.
fn published_file_guard_error() -> AccountContentProbeError {
    published_file_guard_cause(AccountContentProbeCause::Protocol)
}

/// The refusal a session that is not authenticated yet produces.
///
/// Named separately from the generic guard so a host reads *which* precondition refused the call: the three are
/// one message otherwise, and a device reading cannot tell a session that is still coming up from a window it
/// sent wrong.
fn published_file_session_error() -> AccountContentProbeError {
    published_file_guard_cause(AccountContentProbeCause::LocalSessionNotReady)
}

/// The refusal a paging window outside the accepted bounds produces.
fn published_file_bounds_error() -> AccountContentProbeError {
    published_file_guard_cause(AccountContentProbeCause::LocalBoundsRejected)
}

/// The refusal an absent account or App identity produces.
fn published_file_identity_error() -> AccountContentProbeError {
    published_file_guard_cause(AccountContentProbeCause::LocalIdentityMissing)
}

fn published_file_guard_cause(cause: AccountContentProbeCause) -> AccountContentProbeError {
    AccountContentProbeError {
        stage: AccountContentProbeStage::PublishedFileDetails,
        cause,
        result: None,
        product_info_pages_received: None,
        product_info_response_pending: None,
        product_info_diagnostics: None,
    }
}

/// What a successful logon response says about the account.
///
/// The header's SteamID is preferred: the CM stamps the authenticated account onto the response, while
/// `client_supplied_steamid` is only what this client sent and is absent in a logon that identified itself by
/// account name and token.
fn identity_from_logon(result: &sc_protocol::AnonymousLogonResult) -> AccountIdentity {
    AccountIdentity {
        steam_id: result
            .steam_id
            .or(result.client_supplied_steam_id)
            .filter(|steam_id| *steam_id != 0),
        vanity_url: result
            .vanity_url
            .clone()
            .filter(|vanity| !vanity.is_empty()),
    }
}

/// The manifest identity a resolution uses: one the caller already stated wins, and the App's own
/// product-info branch manifest is only the fallback.
///
/// A published-file host resolves an item to the item's own content identity before it starts a download, and
/// that identity is the one value the App's product info cannot state: a consumer App names itself in
/// `depots/workshopdepot` and declares branch manifests only for its numeric depots. A zero identity is the
/// service stating nothing, exactly as an absent one is, so it does not displace a stated fallback.
fn resolution_manifest_identity(
    supplied: Option<u64>,
    from_product_info: Option<u64>,
) -> Option<u64> {
    supplied
        .filter(|value| *value != 0)
        .or_else(|| from_product_info.filter(|value| *value != 0))
}

/// The positions of the ContentServerDirectory records that may serve this App, in the order they arrived.
///
/// Exactly two rules are applied here: a record that advertises itself as a proxy is skipped, because it
/// answers for other nodes rather than for this App, and a record whose non-empty allowed-App set excludes
/// this App is skipped, because the set is the service stating which Apps the node serves. Those two are also
/// eligibility rules the Android backend that works for this product applies, but they are not the whole of
/// that backend's check, and this comment does not claim they are. The backend additionally filters on the
/// record's server type and on whether the advertised host resolves; neither is applied here, deliberately.
/// The server-type rule is a backend-specific word match this file has not pinned against a live directory,
/// and host resolvability is a network answer, while this function is a pure filter over the service's own
/// structural fields - the CDN client's bounded per-record failover is what discovers an unreachable host,
/// and it already does. The advertised-port rule the `sc-services` content-access path applies in its own
/// context is deliberately *not* applied here either: the working Android backend does not require an
/// advertised port, this file's own manifest probe does not either, and a record whose `https_support` says
/// `mandatory` (or says nothing) does not contain a port number, so requiring one excludes records that are
/// reachable. A record this filter drops is left to the CDN client's own refusal classification and to the
/// bounded per-record failover instead.
///
/// Filtering is an eligibility gate. A proxy endpoint or a record that excludes the requested App is never
/// retried as an origin. When every record is excluded, the result is empty and a redacted word names the rule;
/// the word and surviving count are the only host-visible diagnostics.
///
/// The word is `None` when at least one record survived, or when the directory itself is empty. When every
/// excluded record was rejected by the same rule, the word names it; mixed refusals use
/// `no_eligible_candidate`.
/// Borrows one protocol record as the shared directory-record view.
///
/// Every rule a content-server record answers - whether it serves an App, whether HTTPS is mandatory, which
/// authority a request uses, and which schemes it is asked over - is decided by [`sc_cdn::ContentServerRecord`],
/// so this reader and the schema-free handoff in `sc-services` cannot interpret the same directory differently.
fn content_server_record(
    server: &sc_protocol::ProtoContentServerInfo,
) -> sc_cdn::ContentServerRecord<'_> {
    sc_cdn::ContentServerRecord {
        host: server.host.as_deref().unwrap_or_default(),
        vhost: server.vhost.as_deref(),
        use_as_proxy: server.use_as_proxy == Some(true),
        https_support: server.https_support.as_deref(),
        allowed_app_ids: server.allowed_app_ids.as_slice(),
        load: server.load,
    }
}

fn eligible_content_server_indices(
    servers: &[sc_protocol::ProtoContentServerInfo],
    app_id: u32,
) -> (Vec<usize>, Option<&'static str>) {
    // The rule lives in `sc-services`' own vocabulary now: `sc_cdn::ContentServerRecord` is the one view of a
    // directory record, and this function is the adapter from the protocol type to it. The schema-free handoff in
    // `sc-services` asks the same function, so the two readers cannot interpret one directory differently.
    let records: Vec<sc_cdn::ContentServerRecord<'_>> =
        servers.iter().map(content_server_record).collect();
    sc_cdn::eligible_content_server_indices(&records, app_id)
}

type ContentServerAuthorizationRecord = (usize, CdnRequestTarget, Vec<sc_cdn::CandidateScheme>);
type ContentServerAuthorizationPlan = Vec<(String, Vec<ContentServerAuthorizationRecord>)>;

/// Groups eligible records by the host Steam authorizes, preserving first-host and record order.
///
/// The group is scoped to one resolution. It deliberately retains one target per record because records with
/// the same token host may still name different request authorities or scheme rules.
fn content_server_authorization_plan(
    servers: &[sc_protocol::ProtoContentServerInfo],
    indices: Vec<usize>,
) -> ContentServerAuthorizationPlan {
    let mut groups = ContentServerAuthorizationPlan::new();
    for index in indices {
        let server = &servers[index];
        let Some(host) = server.host.as_deref().filter(|value| !value.is_empty()) else {
            continue;
        };
        let target = CdnRequestTarget::for_record(host, server.vhost.as_deref());
        let schemes = content_server_record(server).schemes().to_vec();
        if let Some((_, records)) = groups
            .iter_mut()
            .find(|(token_host, _)| token_host == &target.transport_host)
        {
            records.push((index, target, schemes));
        } else {
            groups.push((
                target.transport_host.clone(),
                vec![(index, target, schemes)],
            ));
        }
    }
    groups
}

/// Whether enough distinct hosts have produced usable authorization for the initial target.
///
/// Refused or malformed token material does not consume this allowance: resolution continues through later
/// directory groups until it has both a preferred host and an immediate authorized backup, or the directory
/// is exhausted.
fn eager_authorization_complete(authorized_hosts: usize, eager_host_limit: usize) -> bool {
    authorized_hosts >= eager_host_limit
}

/// The two names one ContentServerDirectory record contributes to a CDN request.
///
/// Valve's records carry a `host` and sometimes a `vhost`. The record's own `host` remains the token-binding,
/// DNS/TCP and proxy CONNECT identity. A non-empty usable `vhost` is retained separately as the strict TLS
/// SNI/certificate and HTTP request authority; otherwise both fall back to `host`. This distinction matters when
/// the routing host's certificate names only the virtual authority. The `sc-services` handoff preserves the pair.
#[derive(Clone)]
struct CdnRequestTarget {
    /// The record's own host: token binding, DNS/TCP, and proxy CONNECT identity.
    transport_host: String,
    /// The TLS SNI/certificate and HTTP authority: a usable `vhost`, otherwise the record's `host`.
    request_authority: String,
}

impl CdnRequestTarget {
    /// Resolves one record's request target, preferring a non-empty, usable `vhost`.
    ///
    /// Usability is exactly the host validation a candidate is built with, so the authority chosen here and
    /// the candidate built from it cannot disagree about what a usable name is. Both names are owned so the
    /// target survives the loop that read it; a resolution keeps at most one per eligible directory record.
    fn for_record(host: &str, vhost: Option<&str>) -> Self {
        Self {
            transport_host: host.to_owned(),
            request_authority: vhost
                .filter(|value| !value.is_empty())
                .filter(|value| sc_cdn::CdnCandidate::new("vhost", *value, "", 0).is_ok())
                .unwrap_or(host)
                .to_owned(),
        }
    }

    /// Builds a candidate that retains both validated names and its authorization.
    ///
    /// Returns `None` when either name or the label is unusable; an invalid vhost has already fallen back to the
    /// transport host in [`Self::for_record`].
    fn candidate(
        &self,
        label: &str,
        rank: u32,
        scheme: sc_cdn::CandidateScheme,
        secret: sc_cdn::Secret,
        expiry: u32,
    ) -> Option<(sc_cdn::CdnCandidate, sc_cdn::CandidateAuthorization)> {
        let candidate = sc_cdn::CdnCandidate::new(label, &self.transport_host, "", rank)
            .ok()?
            .with_request_authority(&self.request_authority)
            .ok()?
            .with_scheme(scheme);
        let authorization =
            sc_cdn::CandidateAuthorization::new(label, Some(secret), Some(expiry)).ok()?;
        Some((candidate, authorization))
    }
}

fn is_recoverable_published_file_read(cause: AccountContentProbeCause) -> bool {
    matches!(
        cause,
        AccountContentProbeCause::RemoteClosed
            | AccountContentProbeCause::ReadTimeout
            | AccountContentProbeCause::TransportIo
            | AccountContentProbeCause::TransportOther
    )
}

/// The session-level error that stands for one probe cause.
///
/// A transport cause stays transport-shaped so a Workshop caller still sees a retryable failure; everything
/// else is reported as an unsupported or refused read rather than a connection problem.
fn session_error_for(cause: AccountContentProbeCause) -> SessionError {
    match cause {
        AccountContentProbeCause::RemoteClosed
        | AccountContentProbeCause::ReadTimeout
        | AccountContentProbeCause::TransportIo
        | AccountContentProbeCause::TransportOther => SessionError::TransportFailure,
        _ => SessionError::UnsupportedSchema {
            capability: ServiceCapability("published_file_read".to_owned()),
        },
    }
}

/// Maps one typed client failure into the probe error the seam reads.
fn published_file_call_error(error: AsyncCmClientError) -> AccountContentProbeError {
    map_content_probe_error(AccountContentProbeStage::PublishedFileDetails, error)
}

/// Greatest number of account identities one profile read may ask for.
///
/// The ceiling lives on the player seam so the session and the provider refuse the same request at the same
/// bound; this constant only names it where the session's guard is written.
const MAX_PLAYER_ACCOUNT_IDS: usize = crate::player::MAX_PLAYER_ACCOUNT_IDS;

/// The typed rejection a player call makes before it touches the wire.
///
/// This reuses the published-file stage because the player family rides the same authenticated
/// unified-message path: a refusal before the wire is the same kind of caller error, and the seam maps it
/// through the same taxonomy rather than inventing a parallel one.
fn player_guard_error() -> AccountContentProbeError {
    AccountContentProbeError {
        stage: AccountContentProbeStage::PublishedFileDetails,
        cause: AccountContentProbeCause::Protocol,
        result: None,
        product_info_pages_received: None,
        product_info_response_pending: None,
        product_info_diagnostics: None,
    }
}

/// Maps one typed client failure from a player call into the probe error the seam reads.
fn player_call_error(error: AsyncCmClientError) -> AccountContentProbeError {
    map_content_probe_error(AccountContentProbeStage::PublishedFileDetails, error)
}

/// The published-file reads a Workshop provider needs from a session.
///
/// A seam implementation holds this rather than the concrete session type, so a test can drive it with a
/// synthetic source and the composition root can inject the real one.
pub trait PublishedFileSource: Send + Sync {
    /// Reports the exact Workshop operations this source can serve.
    fn workshop_capabilities(&self) -> crate::SessionWorkshopCapabilities {
        crate::SessionWorkshopCapabilities::AUTHENTICATED
    }

    /// Reads item details.
    fn published_file_details<'a>(
        &'a self,
        app_id: Option<u32>,
        published_file_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<ProtoPublishedFileDetails>, AccountContentProbeError>>;

    /// Asks whether this account's subscription list holds one item.
    ///
    /// The answer is `Some(true)` when the list holds it, `Some(false)` when the service answered that it does
    /// not, and `None` when the service answered about a different item - never a guess. A details response
    /// carries counts of other accounts, so this is the only read that answers the caller's own state.
    fn published_file_subscription_state<'a>(
        &'a self,
        app_id: u32,
        published_file_id: u64,
        list_type: u32,
    ) -> BoxFuture<'a, Result<Option<bool>, AccountContentProbeError>>;

    /// Reads one item's app relationships, which is where this account's favourite travels.
    fn published_file_app_relationships<'a>(
        &'a self,
        published_file_id: u64,
    ) -> BoxFuture<'a, Result<Vec<ProtoPublishedFileAppRelationship>, AccountContentProbeError>>;

    /// Searches one App's Workshop.
    fn published_file_search<'a>(
        &'a self,
        request: PublishedFileQueryFilesRequest,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileQueryFilesResponse, AccountContentProbeError>>;

    /// Subscribes to or unsubscribes from one item.
    fn published_file_set_subscribed<'a>(
        &'a self,
        published_file_id: u64,
        subscribed: bool,
    ) -> BoxFuture<'a, Result<(), AccountContentProbeError>>;

    /// Adds or removes one item's favourite through the app-relationship calls.
    fn published_file_set_favorited<'a>(
        &'a self,
        published_file_id: u64,
        favorited: bool,
    ) -> BoxFuture<'a, Result<(), AccountContentProbeError>>;

    /// Lists one account's Workshop files, selected by the caller's `type`.
    fn published_file_user_files<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>>;

    /// Sorted extension; an older source must reject explicit ordering.
    fn published_file_user_files_sorted<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
        sort: Option<sc_protocol::ProtoPublishedFileUserFilesSort>,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>>
    {
        if sort.is_none() {
            self.published_file_user_files(steam_id, app_id, page, num_per_page, user_files_type)
        } else {
            Box::pin(async {
                Err(AccountContentProbeError {
                    cause: AccountContentProbeCause::Unsupported,
                    ..published_file_guard_error()
                })
            })
        }
    }

    /// Reads one item's comment thread through the community service.
    fn published_file_comments<'a>(
        &'a self,
        request: ProtoCommunityGetCommentThreadRequest,
    ) -> BoxFuture<'a, Result<ProtoCommunityGetCommentThreadResponse, AccountContentProbeError>>;

    /// Writes one comment to an item's public thread through the community service.
    fn published_file_post_comment<'a>(
        &'a self,
        request: ProtoCommunityPostCommentToThreadRequest,
    ) -> BoxFuture<'a, Result<ProtoCommunityPostCommentToThreadResponse, AccountContentProbeError>>;

    /// Asks whether the account could subscribe to one item.
    fn published_file_can_subscribe<'a>(
        &'a self,
        published_file_id: u64,
    ) -> BoxFuture<'a, Result<bool, AccountContentProbeError>>;
}

impl<C: AsyncCmChannel + 'static, P: AccountPasswordProvider + ?Sized + 'static> PublishedFileSource
    for AccountSessionProvider<C, P>
{
    fn published_file_details<'a>(
        &'a self,
        app_id: Option<u32>,
        published_file_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<ProtoPublishedFileDetails>, AccountContentProbeError>> {
        Box::pin(async move {
            self.read_published_file_details(app_id, published_file_ids)
                .await
        })
    }

    fn published_file_subscription_state<'a>(
        &'a self,
        app_id: u32,
        published_file_id: u64,
        list_type: u32,
    ) -> BoxFuture<'a, Result<Option<bool>, AccountContentProbeError>> {
        Box::pin(async move {
            self.read_published_file_subscription_state(app_id, published_file_id, list_type)
                .await
        })
    }

    fn published_file_app_relationships<'a>(
        &'a self,
        published_file_id: u64,
    ) -> BoxFuture<'a, Result<Vec<ProtoPublishedFileAppRelationship>, AccountContentProbeError>>
    {
        Box::pin(async move {
            self.read_published_file_app_relationships(published_file_id)
                .await
        })
    }

    fn published_file_search<'a>(
        &'a self,
        request: PublishedFileQueryFilesRequest,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileQueryFilesResponse, AccountContentProbeError>> {
        Box::pin(async move { self.search_published_files(request).await })
    }

    fn published_file_set_subscribed<'a>(
        &'a self,
        published_file_id: u64,
        subscribed: bool,
    ) -> BoxFuture<'a, Result<(), AccountContentProbeError>> {
        Box::pin(async move {
            self.set_published_file_subscribed(published_file_id, subscribed)
                .await
        })
    }

    fn published_file_set_favorited<'a>(
        &'a self,
        published_file_id: u64,
        favorited: bool,
    ) -> BoxFuture<'a, Result<(), AccountContentProbeError>> {
        Box::pin(async move {
            self.set_published_file_favorited(published_file_id, favorited)
                .await
        })
    }

    fn published_file_user_files<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>>
    {
        Box::pin(async move {
            self.read_published_file_user_files(
                steam_id,
                app_id,
                page,
                num_per_page,
                user_files_type,
            )
            .await
        })
    }

    fn published_file_user_files_sorted<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
        sort: Option<sc_protocol::ProtoPublishedFileUserFilesSort>,
    ) -> BoxFuture<'a, Result<ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>>
    {
        Box::pin(async move {
            self.read_published_file_user_files_sorted(
                steam_id,
                app_id,
                page,
                num_per_page,
                user_files_type,
                sort,
            )
            .await
        })
    }

    fn published_file_comments<'a>(
        &'a self,
        request: ProtoCommunityGetCommentThreadRequest,
    ) -> BoxFuture<'a, Result<ProtoCommunityGetCommentThreadResponse, AccountContentProbeError>>
    {
        Box::pin(async move { self.read_published_file_comments(request).await })
    }

    fn published_file_post_comment<'a>(
        &'a self,
        request: ProtoCommunityPostCommentToThreadRequest,
    ) -> BoxFuture<'a, Result<ProtoCommunityPostCommentToThreadResponse, AccountContentProbeError>>
    {
        Box::pin(async move { self.post_published_file_comment(request).await })
    }

    fn published_file_can_subscribe<'a>(
        &'a self,
        published_file_id: u64,
    ) -> BoxFuture<'a, Result<bool, AccountContentProbeError>> {
        Box::pin(async move {
            self.read_published_file_can_subscribe(published_file_id)
                .await
        })
    }
}

/// The player reads a player provider needs from a session (ADR 0032).
///
/// A seam implementation holds this rather than the concrete session type, so a test can drive it with a
/// synthetic source and the composition root can inject the real one. Both methods ride the same
/// authenticated unified-message path the published-file reads do, and both answer with the service's own
/// bounded model so the seam owns the mapping.
pub trait PlayerSource: Send + Sync {
    /// Reads one or more accounts' public profiles.
    fn player_link_details<'a>(
        &'a self,
        account_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<ProtoPlayerLinkDetails>, AccountContentProbeError>>;

    /// Reads one App's playtime for the signed-in account.
    fn owned_games<'a>(
        &'a self,
        app_id: u32,
    ) -> BoxFuture<'a, Result<ProtoPlayerGetOwnedGamesResponse, AccountContentProbeError>>;
}

impl<C: AsyncCmChannel + 'static, P: AccountPasswordProvider + ?Sized + 'static> PlayerSource
    for AccountSessionProvider<C, P>
{
    fn player_link_details<'a>(
        &'a self,
        account_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<ProtoPlayerLinkDetails>, AccountContentProbeError>> {
        Box::pin(async move { self.read_player_link_details(account_ids).await })
    }

    fn owned_games<'a>(
        &'a self,
        app_id: u32,
    ) -> BoxFuture<'a, Result<ProtoPlayerGetOwnedGamesResponse, AccountContentProbeError>> {
        Box::pin(async move { self.read_owned_games(app_id).await })
    }
}

/// Whether a search request's page and page size are inside the bounds this SDK accepts.
///
/// A zero-sized page cannot make progress and an unbounded one would let a caller ask for everything at
/// once, so both are refused before any request is sent.
const fn search_bounds_are_valid(page: u32, num_per_page: u32) -> bool {
    page >= 1 && page <= 1_000 && num_per_page >= 1 && num_per_page <= 100
}

/// What a Workshop resolution reading reports: identities, counts and reason words only.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WorkshopResolutionProbe {
    /// The App whose AppInfo was read.
    pub app_id: u32,
    /// The published file being resolved.
    pub published_file_id: u64,
    /// The depot the App names for its UGC, when it names one.
    pub workshop_depot: Option<u32>,
    /// Whether the published file's own identity appears as a depot of this App.
    pub published_file_is_depot: bool,
    /// One `depot:own|fromapp|absent` word per depot, capped at sixteen.
    pub depot_sources: Vec<String>,
    /// How many depots the document declared.
    pub depots: u32,
    /// How many bytes the document this call received held.
    pub buffer_bytes: u64,
    /// Whether that document declared a `depots` section at all.
    pub has_depots: bool,
    /// Direct child keys that section held.
    pub depot_section_keys: u32,
    /// How many of those keys were numeric, the shape that carries a depot identity.
    pub numeric_depot_keys: u32,
    /// What the structural reader rejected, when it rejected the document.
    ///
    /// Reporting zeros for a document that was never read is what made an earlier live reading ambiguous, so
    /// a reader failure is recorded as itself instead of looking like an App that declares no depots.
    pub structure_error: Option<ProductInfoError>,
    /// What the fact reader rejected, when it rejected the document.
    ///
    /// The two readers walk a document differently and can disagree, so each failure is reported separately;
    /// `workshop_depot` staying `None` therefore says whether the App named no depot or the read failed.
    pub facts_error: Option<ProductInfoError>,
    /// What stopped the reading, when something did.
    pub cause: Option<AccountContentProbeCause>,
    /// Counters observed while reading.
    pub counters: CmClientCounters,
}

/// Operator-supplied diagnostic overrides for the manifest probe.
///
/// Every field is optional and a normal run leaves all of them unset. They exist so an operator can replay
/// material the pinned reference obtained, hand the exact request URL to an independent client, or route the
/// request through an explicit proxy - none of which the SDK decides on its own.
#[derive(Clone, Copy, Debug, Default)]
pub struct ManifestProbeOverrides<'a> {
    /// A request code the pinned reference obtained for this App, Depot and manifest.
    pub reference_request_code: Option<u64>,
    /// A `(source id, token)` pair the pinned reference obtained for one node.
    pub reference_token: Option<(i32, &'a str)>,
    /// A local file to receive the exact URL this probe would send. It holds a token, so nothing reads it back.
    pub url_out: Option<&'a str>,
    /// An explicit outbound HTTP proxy endpoint. Never taken from the environment by the SDK itself.
    pub proxy: Option<(&'a str, u16)>,
    /// Sends exactly one CDN request and skips the address walk and the chunk phase.
    ///
    /// The reference makes one request per run; this mode is the same shape, so a run says whether this
    /// client's result depends on how many requests it makes rather than on what they contain.
    pub single_attempt: bool,
}

/// A short word for why a chunk fetch failed, with nothing from the transport in it.
fn describe_download_error(error: &sc_download::DownloadError) -> &'static str {
    use sc_download::DownloadError;
    match error {
        DownloadError::Source(_) => "source",
        DownloadError::MissingChunk(_) => "missing_chunk",
        DownloadError::Storage(_) => "storage",
        DownloadError::Decode(_) => "decode",
        DownloadError::PlanInvalid(_) => "plan_invalid",
        DownloadError::ArithmeticOverflow => "overflow",
        DownloadError::LengthMismatch { .. } => "length_mismatch",
        _ => "other",
    }
}

/// How many bytes of the first file one probe run streams. A bounded range keeps the reading short.
const PROBE_STREAM_BYTES: u64 = 256 * 1024;

/// How much decoded payload the streaming reader may cache in memory for that reading.
const PROBE_STREAM_CACHE_BYTES: u64 = 8 * 1024 * 1024;

/// How many chunks one probe run downloads. A bounded sample keeps a diagnostic run short while the
/// checksum counts still come from real bytes.
const PROBE_CHUNK_SAMPLE: u32 = 64;

/// Counts the character classes of a token so a placement question can be answered without its value.
fn classify_secret(value: &str) -> String {
    let mut alnum = 0_u32;
    let mut punctuation = 0_u32;
    let mut percent = 0_u32;
    let mut other = 0_u32;
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => alnum += 1,
            b'-' | b'_' | b'.' | b'+' | b'/' | b'=' => punctuation += 1,
            b'%' => percent += 1,
            _ => other += 1,
        }
    }
    format!("alnum={alnum} punct={punctuation} percent={percent} other={other}")
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ManifestReceipt {
    pub app_id: u32,
    pub depot_id: u32,
    pub manifest_id: u64,
    /// Bytes the container held.
    pub received_bytes: u64,
    /// SHA-256 of exactly those bytes, lowercase hexadecimal.
    pub sha256_hex: String,
    pub files: u32,
    pub chunks: u32,
    pub chunks_with_crc: u32,
    pub chunks_without_crc: u32,
    /// Chunks whose supplied bytes matched the manifest's checksum.
    pub crc_matched: u32,
    /// Chunks whose supplied bytes did not match it.
    pub crc_mismatched: u32,
    /// Chunks whose checksum is absent or zero, so no comparison is possible.
    pub crc_absent: u32,
    /// Chunks that state a checksum whose bytes have not been supplied.
    pub crc_missing: u32,
    /// Length of the signature section. Recorded, never verified.
    pub signature_bytes: u64,
    /// Candidates whose server record only advertises plain HTTP, so the request had to use it.
    pub plain_http_candidates: u32,
    /// One record per attempted candidate, in order, as `label:outcome`.
    pub attempts: Vec<String>,
    /// One redacted URL shape per attempt: path segments, last segment length and query length.
    pub url_shapes: Vec<String>,
    /// Length in bytes of each granted CDN token, in discovery order.
    pub token_lengths: Vec<usize>,
    /// Character-class counts for each granted token, in discovery order.
    pub token_classes: Vec<String>,
    /// Bit length of the resolved manifest request code.
    pub code_bits: u32,
    /// Bit length of the request code this SDK resolved itself.
    pub own_code_bits: u32,
    /// Which request code the request used: `steam` or `reference`.
    pub code_source: &'static str,
    /// How many candidates sent a token the pinned reference obtained.
    pub token_reference_matches: u32,
    /// Whether a reference-obtained token was available for this run.
    pub token_override_loaded: bool,
    /// Whether the operator configured an explicit outbound proxy for this run.
    pub proxy_configured: bool,
    /// Chunks whose bytes were fetched and compared in this run.
    pub chunks_downloaded: u32,
    /// Total bytes those fetched chunks held.
    pub chunk_bytes: u64,
    /// Chunks this run's ceiling left unfetched.
    pub chunks_not_fetched: u32,
    /// The CDN node addresses this run tried, in the order it tried them.
    pub addresses_tried: Vec<String>,
    /// Why the fetched bytes were refused, as a redaction-safe reason word.
    pub parse_error: Option<&'static str>,
    /// The shape of a name the decoder refused, as character-class counts with no name in it.
    pub parse_error_shape: Option<String>,
    /// Whether the chunk checksums were compared against the payload the manifest hashes.
    pub chunk_checksum_verified: bool,
    /// How many content events a subscriber would have received for this run.
    pub content_events: u32,
    /// Bytes the streaming reader returned for a bounded range of the first file.
    pub stream_bytes_read: u64,
    /// Cache hits that read observed.
    pub stream_cache_hits: u64,
    /// Cache misses that read observed.
    pub stream_cache_misses: u64,
    /// Why the chunk phase stopped, when it did, as a short word with no transport detail.
    pub chunk_phase_error: Option<&'static str>,
    /// One redacted line per server record the probe received, so node selection can be compared field by field
    /// with the reference. Hosts, tokens and paths never appear here.
    pub server_records: Vec<String>,
    /// Whether the validated model still holds encrypted names.
    pub filenames_encrypted: bool,
    /// Short stable word for the CDN failure, so a live line separates auth from TLS from network.
    pub cdn_error: Option<&'static str>,
    /// HTTP status when the CDN answered with a non-success one.
    pub cdn_status: Option<u16>,
    /// Debug form of the typed retry failure, which carries no identifiers of its own.
    pub cdn_failure: Option<String>,
    /// Typed cause when the fetch or the read stopped early.
    pub cause: Option<AccountContentProbeCause>,
    pub result: Option<i32>,
    pub counters: CmClientCounters,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account provider that is not authenticated and, for these reads, never reaches the network.
    type OfflineAccountProvider =
        AccountSessionProvider<sc_protocol::AsyncTcpChannel, InMemoryAccountPasswordProvider>;

    fn offline_provider() -> OfflineAccountProvider {
        let endpoint = sc_protocol::CmEndpoint::new("127.0.0.1", 1, sc_protocol::CmTransport::Tcp)
            .expect("loopback endpoint");
        let discovery =
            CmDiscovery::new(vec![sc_protocol::DiscoveryCandidate::new(endpoint, 0)], 3)
                .expect("discovery plan");
        let channel =
            sc_protocol::AsyncTcpChannel::new(sc_protocol::AsyncTcpChannelConfig::default())
                .expect("channel");
        AccountSessionProvider::new(
            channel,
            CmClientConfig::default(),
            discovery,
            DiscoveryConnectPolicy::default(),
            AccountSessionConfig {
                protocol_version: 1,
                event_capacity: 16,
                machine_id: None,
                cell_id: None,
                heartbeat_policy: None,
            },
            Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                "synthetic-not-a-secret".to_owned(),
            ))),
        )
        .expect("provider")
    }

    async fn seed_authenticated_account(provider: &OfflineAccountProvider) {
        *provider.session_token.lock().await = Some(RestorableSession {
            account_name: "synthetic-account".to_owned(),
            token: SecretText::new("synthetic-token"),
        });
        *provider.identity.lock().await = Some(AccountIdentity {
            steam_id: Some(76_561_197_999_999_998),
            vanity_url: None,
        });
        provider.transition(ConnectionState::Authenticated);
    }

    #[tokio::test]
    async fn authenticated_login_is_idempotent_only_for_the_retained_account() {
        let provider = offline_provider();
        seed_authenticated_account(&provider).await;
        provider
            .login(LoginRequest::Account {
                account_name: "SYNTHETIC-ACCOUNT".to_owned(),
            })
            .await
            .expect("same account is idempotent");
        let error = provider
            .login(LoginRequest::Account {
                account_name: "different-account".to_owned(),
            })
            .await
            .expect_err("another account must not inherit the existing login");
        assert!(matches!(
            error,
            SessionError::AuthenticationFailure {
                cause: AuthenticationFailureCause::InvalidInput,
                ..
            }
        ));
        assert_eq!(provider.state(), ConnectionState::Authenticated);
        assert_eq!(provider.account_id().await, Some(76_561_197_999_999_998));
        assert_eq!(
            provider
                .session_token
                .lock()
                .await
                .as_ref()
                .unwrap()
                .account_name,
            "synthetic-account"
        );
    }

    #[tokio::test]
    async fn logout_clears_public_identity_and_retained_credential() {
        let provider = offline_provider();
        seed_authenticated_account(&provider).await;
        assert!(provider.account_id().await.is_some());
        // No live connection is needed: even a failed transport shutdown must clear local identity.
        let _ = provider.logout().await;
        assert_eq!(provider.account_id().await, None);
        assert_eq!(provider.account_identity().await, None);
        assert!(provider.retained_refresh_token().await.is_none());
        assert_eq!(provider.state(), ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn reconnect_discards_only_definitively_rejected_token_credentials() {
        for result in [5, 26, 27] {
            let provider = offline_provider();
            seed_authenticated_account(&provider).await;
            provider
                .discard_rejected_session_credential(&authentication_failure(
                    AuthenticationFailureStage::AccessTokenLogon,
                    AuthenticationFailureCause::RemoteResult,
                    Some(result),
                ))
                .await;
            assert!(
                provider.retained_refresh_token().await.is_none(),
                "result={result}"
            );
            assert_eq!(provider.account_id().await, None, "result={result}");
        }
        for (stage, cause, result) in [
            (
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::RemoteResult,
                Some(2),
            ),
            (
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::RemoteResult,
                Some(10),
            ),
            (
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::RemoteResult,
                Some(20),
            ),
            (
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::RemoteResult,
                Some(48),
            ),
            (
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::RemoteResult,
                Some(84),
            ),
            (
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::RemoteClosed,
                None,
            ),
            (
                AuthenticationFailureStage::AccessTokenLogon,
                AuthenticationFailureCause::CmRoute,
                None,
            ),
            (
                AuthenticationFailureStage::ClientHello,
                AuthenticationFailureCause::RemoteResult,
                Some(5),
            ),
        ] {
            let provider = offline_provider();
            seed_authenticated_account(&provider).await;
            provider
                .discard_rejected_session_credential(&authentication_failure(stage, cause, result))
                .await;
            assert!(
                provider.retained_refresh_token().await.is_some(),
                "stage={stage:?} cause={cause:?} result={result:?}"
            );
            assert!(provider.account_id().await.is_some());
        }
    }

    #[tokio::test]
    async fn stale_reconnect_admission_does_not_report_a_failed_recovery_as_success() {
        let provider = offline_provider();
        provider.transition(ConnectionState::Authenticated);
        let stale = provider.content_generation();
        provider.transition(ConnectionState::Disconnected);

        let error = provider
            .reconnect_expected_generation(stale)
            .await
            .expect_err("a newer disconnected generation is not a successful recovery");

        assert!(matches!(
            error,
            SessionError::ReconnectFailure {
                cause: ReconnectFailureCause::Transport,
                ..
            }
        ));
        assert_eq!(provider.state(), ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn ordinary_reconnect_preserves_failed_candidate_health() {
        let provider = offline_provider();
        let endpoint = provider
            .discovery
            .lock()
            .await
            .ordered()
            .first()
            .expect("candidate")
            .endpoint()
            .clone();
        {
            let mut discovery = provider.discovery.lock().await;
            for _ in 0..2 {
                discovery
                    .record_failure(&endpoint, DiscoveryFailure::ConnectionReset)
                    .expect("known candidate");
            }
        }
        *provider.session_token.lock().await = Some(RestorableSession {
            account_name: "synthetic-account".to_owned(),
            token: SecretText::new("synthetic-token".to_owned()),
        });
        *provider.identity.lock().await = Some(AccountIdentity {
            steam_id: Some(76_561_197_999_999_998),
            vanity_url: None,
        });

        let _ = provider.reconnect().await;

        assert_eq!(
            provider
                .retained_refresh_token()
                .await
                .unwrap()
                .expose_secret(),
            "synthetic-token"
        );
        assert_eq!(provider.account_id().await, Some(76_561_197_999_999_998));
        assert_eq!(
            provider
                .discovery
                .lock()
                .await
                .health(&endpoint)
                .expect("known candidate")
                .failures,
            2,
            "an ordinary reconnect on the same network must keep the bad-node cooldown"
        );
    }

    #[test]
    fn startup_material_is_reused_only_within_one_authenticated_generation() {
        let mut cache = StartupCache::default();
        cache.session_transition(ConnectionState::Authenticated);
        cache.workshop_facts.insert(
            (10, "public".to_owned()),
            TimedValue {
                value: crate::WorkshopDepotFacts::default(),
                stored_at: Instant::now(),
            },
        );
        cache.content_servers = Some(TimedValue {
            value: Vec::new(),
            stored_at: Instant::now(),
        });
        cache.depot_keys.insert((10, 20), [7; 32]);
        cache.cdn_tokens.insert(
            (10, 20, "cdn.test".to_owned()),
            ExpiringToken {
                token: ProtoSecretString::new("memory-only-token"),
                expires_at_epoch_seconds: u64::MAX,
            },
        );

        cache.session_transition(ConnectionState::Authenticated);
        assert_eq!(cache.workshop_facts.len(), 1);
        assert!(cache.content_servers.is_some());
        assert_eq!(cache.depot_keys.len(), 1);
        assert_eq!(cache.cdn_tokens.len(), 1);

        cache.session_transition(ConnectionState::Disconnected);
        assert!(cache.workshop_facts.is_empty());
        assert!(cache.content_servers.is_none());
        assert!(cache.depot_keys.is_empty());
        assert!(cache.cdn_tokens.is_empty());
    }

    #[test]
    fn authenticated_content_material_is_fenced_by_session_generation() {
        let mut cache = StartupCache::default();
        cache.session_transition(ConnectionState::Authenticated);
        let first = cache.content_generation;
        assert!(cache.belongs_to_content_generation(first));

        cache.session_transition(ConnectionState::Disconnected);
        assert!(!cache.belongs_to_content_generation(first));
        cache.session_transition(ConnectionState::Authenticated);
        assert!(!cache.belongs_to_content_generation(first));
        assert!(cache.belongs_to_content_generation(cache.content_generation));
    }

    #[test]
    fn content_directory_fresh_stale_and_expired_windows_are_distinct() {
        let mut cache = StartupCache {
            content_generation: 7,
            content_servers: Some(TimedValue {
                value: vec![sc_protocol::ProtoContentServerInfo::default()],
                stored_at: Instant::now(),
            }),
            ..StartupCache::default()
        };
        let (fresh, stale) = content_directory_reading(&cache, 7);
        assert_eq!(fresh.map(|value| value.len()), Some(1));
        assert!(stale.is_none());

        cache.content_servers.as_mut().unwrap().stored_at =
            Instant::now() - CONTENT_DIRECTORY_FRESH_TTL - Duration::from_secs(1);
        let (fresh, stale) = content_directory_reading(&cache, 7);
        assert!(fresh.is_none());
        assert_eq!(stale.map(|value| value.len()), Some(1));

        cache.content_servers.as_mut().unwrap().stored_at =
            Instant::now() - CONTENT_DIRECTORY_STALE_TTL - Duration::from_secs(1);
        assert_eq!(content_directory_reading(&cache, 7), (None, None));
        assert_eq!(content_directory_reading(&cache, 8), (None, None));
    }

    #[test]
    fn stale_content_directory_only_masks_transient_transport_failures() {
        for cause in [
            AccountContentProbeCause::RemoteClosed,
            AccountContentProbeCause::ReadTimeout,
            AccountContentProbeCause::TransportIo,
        ] {
            assert!(is_transient_content_directory_failure(cause));
        }
        for cause in [
            AccountContentProbeCause::RemoteResult,
            AccountContentProbeCause::Protocol,
            AccountContentProbeCause::Steam3Envelope,
            AccountContentProbeCause::TransportOther,
            AccountContentProbeCause::LocalSessionNotReady,
        ] {
            assert!(!is_transient_content_directory_failure(cause));
        }
    }

    #[test]
    fn a_content_invalid_cached_manifest_is_removed_for_network_fallback() {
        let root = std::env::temp_dir().join(format!(
            "sc-content-manifest-cache-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cache = sc_storage::ContentCache::new(&root, 1024).unwrap();
        let key = sc_storage::ManifestCacheKey {
            app_id: sc_types::AppId::new(1),
            depot_id: sc_types::DepotId::new(2),
            manifest_id: sc_types::ManifestId::new(3),
        };
        cache
            .store_manifest(key, b"not a manifest container")
            .unwrap();

        assert!(load_cached_manifest(&cache, key, 1, 2, 3, [7; 32]).is_none());
        assert_eq!(cache.load_manifest(key).unwrap(), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn startup_cache_is_bounded() {
        let mut entries = HashMap::new();
        for value in 0..STARTUP_CACHE_MAX_ENTRIES {
            entries.insert(value, value);
        }
        StartupCache::prune_to_bound(&mut entries, STARTUP_CACHE_MAX_ENTRIES);
        assert!(entries.is_empty());
    }

    #[test]
    fn cdn_tokens_expire_with_a_safety_margin() {
        let token = ExpiringToken {
            token: ProtoSecretString::new("memory-only-token"),
            expires_at_epoch_seconds: 100,
        };
        assert!(token.is_usable_at(69));
        assert!(!token.is_usable_at(70));
        assert!(!token.is_usable_at(100));
    }

    /// The operational resolution's manifest fetch runs with the host's proxy policy, and a host that declared
    /// none keeps the direct connection rather than the CDN client's system-proxy default.
    #[test]
    fn the_resolution_manifest_fetch_honors_the_host_proxy() {
        let configured = resolution_cdn_config(Some(&(
            sc_cdn::ProxyScheme::Https,
            "proxy.test".to_owned(),
            8_080,
            None,
        )));
        assert_eq!(
            configured.proxy,
            sc_cdn::ProxyPolicy::Endpoint {
                scheme: sc_cdn::ProxyScheme::Https,
                host: "proxy.test".to_owned(),
                port: 8_080,
                authorization: None,
            }
        );

        let direct = resolution_cdn_config(None);
        assert_eq!(direct.proxy, sc_cdn::ProxyPolicy::Direct);

        // The session carries the host input and scheme the resolver reads when it builds that configuration.
        let provider = offline_provider().with_cdn_proxy_endpoint(
            sc_cdn::ProxyScheme::Socks5,
            "proxy.test",
            1_080,
            None,
        );
        assert_eq!(
            provider.cdn_proxy(),
            Some((sc_cdn::ProxyScheme::Socks5, "proxy.test", 1_080))
        );
    }

    /// The resolution's manifest attempt is budgeted as a small document, and the absolute offsets it produces
    /// are what a silent candidate actually costs the host.
    ///
    /// The reading this pins is the one a device produced: about 25 seconds between the download command and
    /// the manifest, no content byte transferred. Every offset below is asserted in absolute terms, because
    /// those are the deadlines a request spends rather than the per-phase durations that build them.
    #[test]
    fn the_resolution_manifest_fetch_abandons_a_silent_candidate_early() {
        let general = sc_cdn::TimeoutPolicy::default()
            .deadlines_for(sc_cdn::CdnConfig::default().body_limits.max_body_bytes, 0)
            .expect("the general body ceiling is within checked range");
        assert_eq!(general.headers, Duration::from_secs(20));
        assert_eq!(general.first_byte, Duration::from_secs(35));
        assert_eq!(general.total, Duration::from_secs(1064));

        let proxied = resolution_cdn_config(Some(&(
            sc_cdn::ProxyScheme::Http,
            "proxy.test".to_owned(),
            8_080,
            None,
        )));
        let deadlines = proxied
            .timeouts
            .deadlines_for(
                proxied.body_limits.max_body_bytes,
                proxied.observed_throughput_bytes_per_second,
            )
            .expect("the general body ceiling is within checked range");
        assert_eq!(deadlines.connect, Duration::from_secs(5));
        // Establishment, which is the proxy's tunnel answer, the handshake and then the response head, is over
        // at ten seconds where the general policy allowed twenty. That one budget is the whole saving: the walk
        // spends it per candidate that never answers.
        assert_eq!(deadlines.headers, Duration::from_secs(10));
        assert!(deadlines.headers < general.headers);
        // Everything that governs a working transfer keeps the general policy's allowance.
        assert_eq!(deadlines.first_byte, general.first_byte);
        assert_eq!(deadlines.no_progress, general.no_progress);
        // A manifest states no length, so without a floor its total would be the general eighteen minutes.
        assert_eq!(deadlines.total, Duration::from_secs(104));
        assert!(deadlines.total < general.total);

        let direct = resolution_cdn_config(None);
        let deadlines = direct
            .timeouts
            .deadlines_for(
                direct.body_limits.max_body_bytes,
                direct.observed_throughput_bytes_per_second,
            )
            .expect("the general body ceiling is within checked range");
        // A direct route keeps the general connect allowance, because a cold mobile socket to an edge is not a
        // LAN hop to a proxy; the head allowance is still the short one.
        assert_eq!(deadlines.connect, Duration::from_secs(10));
        assert_eq!(deadlines.headers, Duration::from_secs(15));
        assert!(deadlines.headers < general.headers);
        assert_eq!(deadlines.first_byte, general.first_byte);
        assert_eq!(deadlines.no_progress, general.no_progress);
        assert_eq!(deadlines.total, Duration::from_secs(104));
    }

    #[tokio::test]
    async fn manifest_probe_empty_candidates_return_and_release_the_session_locks() {
        let provider = offline_provider();
        let operation = provider.begin_operation("probe_manifest").await;
        let client = provider.client.lock().await;

        let receipt = OfflineAccountProvider::leave_manifest_probe_control_plane(
            ManifestReceipt::default(),
            client,
            operation,
            false,
            "/path-is-not-read-without-a-candidate",
        )
        .expect_err("an empty candidate set returns a redacted probe receipt");

        assert_eq!(receipt.cause, Some(AccountContentProbeCause::Protocol));
        assert_eq!(provider.operation_holder(), None);
        assert!(provider.client.try_lock().is_ok());
    }

    #[tokio::test]
    async fn manifest_probe_missing_ca_returns_and_releases_the_session_locks() {
        let provider = offline_provider();
        let operation = provider.begin_operation("probe_manifest").await;
        let client = provider.client.lock().await;

        let receipt = OfflineAccountProvider::leave_manifest_probe_control_plane(
            ManifestReceipt::default(),
            client,
            operation,
            true,
            "/synthetic-missing-ca-bundle.pem",
        )
        .expect_err("a missing CA bundle returns a redacted probe receipt");

        assert_eq!(receipt.cause, Some(AccountContentProbeCause::Protocol));
        assert_eq!(provider.operation_holder(), None);
        assert!(provider.client.try_lock().is_ok());
    }

    #[tokio::test]
    async fn manifest_probe_releases_the_operation_lock_before_the_cdn_data_plane() {
        let provider = offline_provider();
        let ca_bundle = std::env::temp_dir().join(format!(
            "sc-content-probe-ca-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&ca_bundle, b"synthetic trust input").unwrap();
        let operation = provider.begin_operation("probe_manifest").await;
        let client = provider.client.lock().await;

        let (_, loaded_bundle) = OfflineAccountProvider::leave_manifest_probe_control_plane(
            ManifestReceipt::default(),
            client,
            operation,
            true,
            ca_bundle.to_str().unwrap(),
        )
        .expect("a usable control-plane result enters the CDN data plane");

        // Keep the prepared data-plane input alive to model a slow fetch. Heartbeat maintenance takes this same
        // operation lock, so reacquiring it here proves the probe no longer blocks heartbeat for that duration.
        assert_eq!(loaded_bundle, b"synthetic trust input");
        assert_eq!(provider.operation_holder(), None);
        let heartbeat = tokio::time::timeout(
            Duration::from_millis(50),
            provider.begin_operation("maintain_heartbeat"),
        )
        .await
        .expect("the operation lock must be available before slow CDN work");
        assert_eq!(
            provider.operation_holder().map(|holder| holder.operation),
            Some("maintain_heartbeat")
        );
        drop(heartbeat);
        assert_eq!(provider.operation_holder(), None);
        assert!(provider.client.try_lock().is_ok());
        let _ = std::fs::remove_file(ca_bundle);
    }

    #[tokio::test]
    async fn reading_workshop_depot_facts_requires_an_authenticated_session() {
        // The operational product-info read must refuse before it sends anything, through both the inherent
        // method and the session seam, and its typed failure must echo neither the App nor the branch.
        let provider = offline_provider();
        let failure = provider
            .read_workshop_depot_facts(431_960, "public")
            .await
            .expect_err("an unauthenticated session must refuse the operational product-info read");
        assert!(matches!(failure, SessionError::NotConnected { .. }));
        let text = failure.to_string();
        assert!(
            !text.contains("431") && !text.contains("public"),
            "a seam failure must not echo its inputs: {text}"
        );

        let failure = provider
            .workshop_depot_facts(431_960, "public")
            .await
            .expect_err("the session seam must keep the same guard");
        assert!(matches!(failure, SessionError::NotConnected { .. }));
    }

    #[test]
    fn a_stated_manifest_identity_is_not_displaced_by_the_apps_product_info() {
        // A published file's own content identity is what its download fetches, and it is the one value the
        // consumer App's product info cannot state: the App names itself in `depots/workshopdepot` and declares
        // branch manifests only for its numeric depots. A supplied identity therefore wins, and the App's own
        // branch manifest remains the fallback for a caller that stated none. A zero identity is the service
        // stating nothing, exactly as an absent one is, so it too falls back.
        assert_eq!(resolution_manifest_identity(Some(11), Some(22)), Some(11));
        assert_eq!(resolution_manifest_identity(Some(11), None), Some(11));
        assert_eq!(resolution_manifest_identity(None, Some(22)), Some(22));
        assert_eq!(resolution_manifest_identity(Some(0), Some(22)), Some(22));
        assert_eq!(resolution_manifest_identity(None, None), None);
    }

    #[tokio::test]
    async fn resolving_content_requires_an_authenticated_session() {
        // The operational path must refuse before it sends anything, and its failure must name only the stage.
        let endpoint = sc_protocol::CmEndpoint::new("127.0.0.1", 1, sc_protocol::CmTransport::Tcp)
            .expect("loopback endpoint");
        let discovery =
            CmDiscovery::new(vec![sc_protocol::DiscoveryCandidate::new(endpoint, 0)], 3)
                .expect("discovery plan");
        let channel =
            sc_protocol::AsyncTcpChannel::new(sc_protocol::AsyncTcpChannelConfig::default())
                .expect("channel");
        let provider = AccountSessionProvider::new(
            channel,
            CmClientConfig::default(),
            discovery,
            DiscoveryConnectPolicy::default(),
            AccountSessionConfig {
                protocol_version: 1,
                event_capacity: 16,
                machine_id: None,
                cell_id: None,
                heartbeat_policy: None,
            },
            Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                "synthetic-not-a-secret".to_owned(),
            ))),
        )
        .expect("provider");
        let failure = provider
            .resolve_content_target(431_960, 431_961, "/nonexistent/ca-bundle.pem")
            .await
            .expect_err("an unauthenticated session must refuse to resolve content");
        assert_eq!(
            failure.stage,
            crate::ContentResolutionStage::NotAuthenticated
        );
        assert_eq!(failure.result, None);
        let text = failure.to_string();
        assert!(
            !text.contains("431") && !text.contains("ca-bundle"),
            "a resolution failure must not echo its inputs: {text}"
        );
    }

    #[test]
    fn a_transport_failure_reports_the_network_layer_it_stopped_at() {
        // The coarse `transport` word covered a name that did not resolve, a connection nothing
        // accepted and a failed TLS handshake, so a device reading could not say which layer to act
        // on. The finer word is a fixed constant and carries no name, address, or URL. Synthetic
        // values only.
        for (stage, expected) in [
            (sc_cdn::TransportStage::Dns, "transport_dns"),
            (
                sc_cdn::TransportStage::AddressPolicy,
                "transport_address_policy",
            ),
            (sc_cdn::TransportStage::Connect, "transport_connect"),
            (sc_cdn::TransportStage::Tls, "transport_tls"),
            (sc_cdn::TransportStage::TlsTrust, "transport_tls_trust"),
            (sc_cdn::TransportStage::TlsAlert, "transport_tls_alert"),
            (sc_cdn::TransportStage::Other, "transport"),
        ] {
            let error = sc_cdn::CdnError::Transport {
                candidate: "cdn-0-https".to_owned(),
                failure: sc_cdn::RetryFailure::ConnectionClosed,
                stage,
            };
            let (word, status, _) = describe_cdn_error(&error);
            assert_eq!(word, expected);
            assert_eq!(status, None);
            // The token the host actually reads is the redacted failure, not the error's own text.
            let printed = crate::content_target::CdnFailure {
                kind: word,
                http_status: None,
            };
            assert_eq!(printed.to_string(), expected);
        }
    }

    #[test]
    fn only_a_directory_record_that_serves_the_app_becomes_a_candidate() {
        // Three synthetic records: one is a proxy for other nodes, one is allowed only for a different App,
        // and one serves every App. Only the last may be offered, and the selection reports its position
        // rather than any record content. The eligible record advertises no HTTPS port on purpose - the
        // working backend does not require one, so a record that states none is still a candidate.
        const REQUESTED_APP: u32 = 7;
        const OTHER_APP: u32 = 8;
        let servers = vec![
            sc_protocol::ProtoContentServerInfo {
                use_as_proxy: Some(true),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                allowed_app_ids: vec![OTHER_APP],
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo::default(),
        ];
        let (indices, fallback) = eligible_content_server_indices(&servers, REQUESTED_APP);
        assert_eq!(indices, vec![2]);
        assert_eq!(fallback, None);
    }

    #[test]
    fn a_directory_the_filter_excludes_entirely_returns_no_candidate() {
        // Proxy and App allow-list rules are trust boundaries; excluded records never return as origins.
        const REQUESTED_APP: u32 = 7;
        const OTHER_APP: u32 = 8;
        let servers = vec![
            sc_protocol::ProtoContentServerInfo {
                use_as_proxy: Some(true),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                allowed_app_ids: vec![OTHER_APP],
                ..sc_protocol::ProtoContentServerInfo::default()
            },
        ];
        let (indices, fallback) = eligible_content_server_indices(&servers, REQUESTED_APP);
        assert!(indices.is_empty());
        assert_eq!(fallback, Some("no_eligible_candidate"));
    }

    #[test]
    fn a_directory_of_proxies_names_the_proxy_refusal() {
        // When one rule accounts for every exclusion the diagnostic names it.
        const REQUESTED_APP: u32 = 7;
        let servers = vec![
            sc_protocol::ProtoContentServerInfo {
                use_as_proxy: Some(true),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                use_as_proxy: Some(true),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
        ];
        let (indices, fallback) = eligible_content_server_indices(&servers, REQUESTED_APP);
        assert!(indices.is_empty());
        assert_eq!(fallback, Some("no_eligible_candidate_proxy"));
    }

    #[test]
    fn a_directory_allowed_only_for_other_apps_names_the_allowed_app_rule() {
        const REQUESTED_APP: u32 = 7;
        const OTHER_APP: u32 = 8;
        let servers = vec![sc_protocol::ProtoContentServerInfo {
            allowed_app_ids: vec![OTHER_APP],
            ..sc_protocol::ProtoContentServerInfo::default()
        }];
        let (indices, fallback) = eligible_content_server_indices(&servers, REQUESTED_APP);
        assert!(indices.is_empty());
        assert_eq!(fallback, Some("no_eligible_candidate_allowed_app"));
    }

    #[test]
    fn directory_https_capability_selects_the_only_allowed_content_scheme() {
        const REQUESTED_APP: u32 = 7;
        let servers = vec![
            sc_protocol::ProtoContentServerInfo {
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                https_support: Some("unavailable".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                https_support: Some("unexpected".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
        ];
        let (indices, fallback) = eligible_content_server_indices(&servers, REQUESTED_APP);
        assert_eq!(indices, vec![0, 1, 2]);
        assert_eq!(fallback, None);
        assert_eq!(
            content_server_record(&servers[0]).schemes(),
            &[sc_cdn::CandidateScheme::Https]
        );
        assert_eq!(
            content_server_record(&servers[1]).schemes(),
            &[sc_cdn::CandidateScheme::Http]
        );
        assert_eq!(
            content_server_record(&servers[2]).schemes(),
            &[sc_cdn::CandidateScheme::Https]
        );
    }

    #[test]
    fn an_empty_directory_is_not_a_filter_fallback() {
        // An empty directory is a genuine failure, not a preference: it names no rule, so the resolution
        // keeps the `ContentServers` failure it reported before rather than reporting a fallback that never
        // happened.
        let (indices, fallback) = eligible_content_server_indices(&[], 7);
        assert!(indices.is_empty());
        assert_eq!(fallback, None);
    }

    #[test]
    fn rejected_token_hosts_do_not_consume_the_usable_host_budget() {
        assert!(!eager_authorization_complete(0, 2));
        assert!(!eager_authorization_complete(1, 2));
        assert!(eager_authorization_complete(2, 2));
    }

    #[test]
    fn eager_authorization_prepares_only_the_first_two_distinct_token_hosts() {
        let servers = ["first.example", "backup.example", "unused.example"]
            .into_iter()
            .map(|host| sc_protocol::ProtoContentServerInfo {
                host: Some(host.to_owned()),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            })
            .collect::<Vec<_>>();

        let plan = content_server_authorization_plan(&servers, vec![0, 1, 2])
            .into_iter()
            .take(EAGER_CDN_AUTHORIZATION_HOST_LIMIT)
            .collect::<ContentServerAuthorizationPlan>();

        assert_eq!(
            plan.len(),
            2,
            "the plan drives exactly two authorization RPCs"
        );
        assert_eq!(plan[0].0, "first.example");
        assert_eq!(plan[1].0, "backup.example");
        assert_eq!(
            plan.iter()
                .flat_map(|(_, records)| records.iter().map(|(index, _, _)| *index))
                .collect::<Vec<_>>(),
            vec![0, 1],
            "only the first candidate and immediate backup are prepared"
        );
    }

    #[test]
    fn a_twenty_record_directory_retains_the_tail_after_the_eager_window() {
        let servers = (0..20)
            .map(|index| sc_protocol::ProtoContentServerInfo {
                host: Some(format!("cdn-{index}.example")),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            })
            .collect::<Vec<_>>();
        let plan = content_server_authorization_plan(&servers, (0..20).collect());
        assert_eq!(plan.len(), 20);
        let pending = plan
            .iter()
            .skip(EAGER_CDN_AUTHORIZATION_HOST_LIMIT)
            .map(|(host, _)| host.as_str())
            .collect::<Vec<_>>();
        assert_eq!(pending.len(), 18);
        assert_eq!(pending.first().copied(), Some("cdn-2.example"));
        assert_eq!(pending.last().copied(), Some("cdn-19.example"));
    }

    #[test]
    fn records_sharing_a_token_host_share_one_authorization_without_losing_candidates() {
        let servers = vec![
            sc_protocol::ProtoContentServerInfo {
                host: Some("shared.example".to_owned()),
                vhost: Some("first.example".to_owned()),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                host: Some("shared.example".to_owned()),
                vhost: Some("second.example".to_owned()),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
        ];

        let plan = content_server_authorization_plan(&servers, vec![0, 1]);

        assert_eq!(
            plan.len(),
            1,
            "one authorization RPC per distinct token host"
        );
        assert_eq!(plan[0].0, "shared.example");
        assert_eq!(
            plan[0].1.len(),
            2,
            "both directory records remain available"
        );
        assert_eq!(plan[0].1[0].0, 0);
        assert_eq!(plan[0].1[0].1.request_authority, "first.example");
        assert_eq!(plan[0].1[1].0, 1);
        assert_eq!(plan[0].1[1].1.request_authority, "second.example");
    }

    #[test]
    fn eager_authorization_preserves_the_first_candidate_and_immediate_backup_order() {
        let servers = vec![
            sc_protocol::ProtoContentServerInfo {
                host: Some("shared.example".to_owned()),
                vhost: Some("first.example".to_owned()),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                host: Some("backup.example".to_owned()),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                host: Some("shared.example".to_owned()),
                vhost: Some("later-shared.example".to_owned()),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
            sc_protocol::ProtoContentServerInfo {
                host: Some("unused.example".to_owned()),
                https_support: Some("mandatory".to_owned()),
                ..sc_protocol::ProtoContentServerInfo::default()
            },
        ];

        let plan = content_server_authorization_plan(&servers, vec![0, 1, 2, 3])
            .into_iter()
            .take(EAGER_CDN_AUTHORIZATION_HOST_LIMIT)
            .collect::<ContentServerAuthorizationPlan>();
        let mut prepared = plan
            .into_iter()
            .flat_map(|(_, records)| records)
            .collect::<Vec<_>>();
        prepared.sort_by_key(|(index, _, _)| *index);

        assert_eq!(
            prepared
                .iter()
                .map(|(index, target, _)| (*index, target.request_authority.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (0, "first.example"),
                (1, "backup.example"),
                (2, "later-shared.example"),
            ],
            "grouping must not move a later shared-host record ahead of the immediate backup"
        );
    }

    #[test]
    fn a_record_with_a_vhost_preserves_transport_and_request_names() {
        // The directory host remains the token-binding, DNS/TCP, and CONNECT identity. Its usable vhost survives
        // separately for strict TLS certificate verification and HTTP authority. Synthetic names only.
        let target = CdnRequestTarget::for_record("transport.example", Some("request.example"));
        assert_eq!(target.transport_host, "transport.example");
        assert_eq!(target.request_authority, "request.example");
        let (candidate, authorization) = target
            .candidate(
                "cdn-0-https",
                0,
                sc_cdn::CandidateScheme::Https,
                sc_cdn::Secret::new("synthetic-token").expect("secret"),
                99,
            )
            .expect("candidate");
        assert_eq!(candidate.host(), "transport.example");
        assert_eq!(candidate.request_authority(), "request.example");
        assert_eq!(authorization.candidate_id(), "cdn-0-https");
    }

    #[test]
    fn a_record_without_a_usable_vhost_falls_back_to_its_host() {
        // No vhost, an empty one, and one the candidate's own host validation refuses all keep the record's
        // host as the request authority, and the token is requested for that same host.
        for vhost in [None, Some(""), Some("not a host"), Some("localhost")] {
            let target = CdnRequestTarget::for_record("host.example", vhost);
            assert_eq!(target.transport_host, "host.example");
            assert_eq!(target.request_authority, "host.example", "vhost {vhost:?}");
            let (candidate, _) = target
                .candidate(
                    "cdn-0-https",
                    0,
                    sc_cdn::CandidateScheme::Https,
                    sc_cdn::Secret::new("synthetic-token").expect("secret"),
                    99,
                )
                .expect("candidate");
            assert_eq!(candidate.host(), "host.example");
            assert_eq!(candidate.request_authority(), "host.example");
        }
    }

    #[test]
    fn an_empty_product_info_request_reports_a_silent_server() {
        // The probe is a diagnostics-only path; this test covers its guard. The live run it mirrors
        // sends the EMsg and then waits for that request's own Job while counting unrelated session
        // push traffic, so a silent Steam surfaces as the channel read timeout rather than an
        // unbounded wait.
        let endpoint = sc_protocol::CmEndpoint::new("127.0.0.1", 1, sc_protocol::CmTransport::Tcp)
            .expect("loopback endpoint");
        let discovery =
            CmDiscovery::new(vec![sc_protocol::DiscoveryCandidate::new(endpoint, 0)], 3)
                .expect("discovery plan");
        let channel =
            sc_protocol::AsyncTcpChannel::new(sc_protocol::AsyncTcpChannelConfig::default())
                .expect("channel");
        let provider = AccountSessionProvider::new(
            channel,
            CmClientConfig::default(),
            discovery,
            DiscoveryConnectPolicy::default(),
            AccountSessionConfig {
                protocol_version: 1,
                event_capacity: 16,
                machine_id: None,
                cell_id: None,
                heartbeat_policy: None,
            },
            Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                "synthetic-not-a-secret".to_owned(),
            ))),
        )
        .expect("provider");
        // An unauthenticated provider must refuse the probe rather than send anything.
        assert!(matches!(
            futures_block_on(provider.probe_pics_empty_request()),
            Err(AccountContentProbeError {
                cause: AccountContentProbeCause::Protocol,
                ..
            })
        ));
    }

    #[test]
    fn the_typed_published_file_reads_refuse_an_unauthenticated_session() {
        // The reads the Workshop seam depends on refuse before touching the wire: no session, an empty
        // identity list and an oversized one all fail with the same typed rejection.
        let endpoint = sc_protocol::CmEndpoint::new("127.0.0.1", 1, sc_protocol::CmTransport::Tcp)
            .expect("loopback endpoint");
        let discovery =
            CmDiscovery::new(vec![sc_protocol::DiscoveryCandidate::new(endpoint, 0)], 3)
                .expect("discovery plan");
        let channel =
            sc_protocol::AsyncTcpChannel::new(sc_protocol::AsyncTcpChannelConfig::default())
                .expect("channel");
        let provider = AccountSessionProvider::new(
            channel,
            CmClientConfig::default(),
            discovery,
            DiscoveryConnectPolicy::default(),
            AccountSessionConfig {
                protocol_version: 1,
                event_capacity: 16,
                machine_id: None,
                cell_id: None,
                heartbeat_policy: None,
            },
            Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                "synthetic-not-a-secret".to_owned(),
            ))),
        )
        .expect("provider");
        /// Whether the call was refused locally, before it left this process.
        ///
        /// The three named local causes say *which* precondition refused it; the generic `Protocol` is the
        /// fallback the older guards still use. What the test is about is that no request was sent, so all four
        /// answer the same question.
        fn refusal<T>(result: Result<T, AccountContentProbeError>) -> bool {
            matches!(
                result,
                Err(AccountContentProbeError {
                    stage: AccountContentProbeStage::PublishedFileDetails,
                    cause: AccountContentProbeCause::Protocol
                        | AccountContentProbeCause::LocalSessionNotReady
                        | AccountContentProbeCause::LocalBoundsRejected
                        | AccountContentProbeCause::LocalIdentityMissing,
                    ..
                })
            )
        }
        assert!(refusal(futures_block_on(
            provider.read_published_file_details(Some(431_960), &[1_513_497_429])
        )));
        assert!(refusal(futures_block_on(
            provider.read_published_file_details(Some(431_960), &[])
        )));
        assert!(refusal(futures_block_on(
            provider
                .read_published_file_details(Some(431_960), &[0_u64; MAX_PUBLISHED_FILE_IDS + 1])
        )));
        assert!(refusal(futures_block_on(provider.search_published_files(
            PublishedFileQueryFilesRequest {
                query_type: QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
                page: 1,
                num_per_page: 8,
                creator_app_id: 431_960,
                app_id: 431_960,
                search_text: Some("synthetic".to_owned()),
                required_tags: Vec::new(),
                excluded_tags: Vec::new(),
                days: None,
                language: None,
                created_range: None,
                tag_groups: Vec::new(),
                match_all_tags: false,
                return_details: true,
                result_fields: PublishedFileResultFields::PAGE_ROWS,
            }
        ))));
        assert!(refusal(futures_block_on(
            provider.read_published_file_can_subscribe(1_513_497_429)
        )));
        assert!(refusal(futures_block_on(
            provider.read_published_file_user_files(
                76_561_197_999_999_999,
                431_960,
                1,
                8,
                PublishedFileUserFilesType::Published,
            )
        )));
        assert!(refusal(futures_block_on(
            provider.read_published_file_user_files(
                0,
                431_960,
                1,
                8,
                PublishedFileUserFilesType::Favorited,
            )
        )));
        assert!(refusal(futures_block_on(
            provider.set_published_file_subscribed(1_513_497_429, true)
        )));
        assert!(refusal(futures_block_on(
            provider.set_published_file_subscribed(0, true)
        )));
        assert!(refusal(futures_block_on(
            provider.set_published_file_favorited(1_513_497_429, true)
        )));
        assert!(refusal(futures_block_on(
            provider.set_published_file_favorited(0, false)
        )));
    }

    #[test]
    fn the_account_identity_prefers_the_header_steam_id_and_keeps_the_profile_name() {
        fn logon(
            steam_id: Option<u64>,
            supplied: Option<u64>,
            vanity: Option<&str>,
        ) -> sc_protocol::AnonymousLogonResult {
            sc_protocol::AnonymousLogonResult {
                eresult: 1,
                steam_id,
                client_session_id: None,
                routing_app_id: None,
                cell_id: None,
                client_supplied_steam_id: supplied,
                client_instance_id: None,
                heartbeat_seconds: None,
                legacy_out_of_game_heartbeat_seconds: None,
                vanity_url: vanity.map(str::to_owned),
            }
        }

        // The header SteamID wins: it is what the CM stamped on the response, while the supplied value is
        // only what this client sent.
        assert_eq!(
            identity_from_logon(&logon(
                Some(76_561_197_999_999_999),
                Some(1),
                Some("synthetic-profile")
            )),
            AccountIdentity {
                steam_id: Some(76_561_197_999_999_999),
                vanity_url: Some("synthetic-profile".to_owned()),
            }
        );
        // Without a header SteamID the supplied one is used, and a zero is not an identity.
        assert_eq!(
            identity_from_logon(&logon(None, Some(76_561_197_999_999_998), None)).steam_id,
            Some(76_561_197_999_999_998)
        );
        assert_eq!(
            identity_from_logon(&logon(Some(0), Some(0), Some(""))),
            AccountIdentity::default()
        );
    }

    #[test]
    fn a_search_page_outside_the_accepted_bounds_is_refused_before_a_request() {
        // The bounds are checked before the session is even consulted, so a zero-sized page (which cannot
        // make progress) and an unbounded one (which would ask for everything at once) never reach the wire.
        assert!(search_bounds_are_valid(1, 1));
        assert!(search_bounds_are_valid(1_000, 100));
        for (page, num_per_page) in [(0, 10), (1, 0), (1, 101), (1_001, 10)] {
            assert!(
                !search_bounds_are_valid(page, num_per_page),
                "page {page} size {num_per_page} must be refused"
            );
        }
    }

    #[test]
    fn an_unauthenticated_provider_refuses_the_published_file_details_probe() {
        // The guard that keeps a details read from being attempted on a session that is not authenticated: the
        // published-file call is the first thing in this SDK that speaks that service, and it must refuse
        // before sending anything rather than reporting an empty item list.
        let endpoint = sc_protocol::CmEndpoint::new("127.0.0.1", 1, sc_protocol::CmTransport::Tcp)
            .expect("loopback endpoint");
        let discovery =
            CmDiscovery::new(vec![sc_protocol::DiscoveryCandidate::new(endpoint, 0)], 3)
                .expect("discovery plan");
        let channel =
            sc_protocol::AsyncTcpChannel::new(sc_protocol::AsyncTcpChannelConfig::default())
                .expect("channel");
        let provider = AccountSessionProvider::new(
            channel,
            CmClientConfig::default(),
            discovery,
            DiscoveryConnectPolicy::default(),
            AccountSessionConfig {
                protocol_version: 1,
                event_capacity: 16,
                machine_id: None,
                cell_id: None,
                heartbeat_policy: None,
            },
            Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                "synthetic-not-a-secret".to_owned(),
            ))),
        )
        .expect("provider");
        assert!(matches!(
            futures_block_on(provider.probe_published_file_details(431_960, 1_513_497_429)),
            Err(AccountContentProbeError {
                stage: AccountContentProbeStage::PublishedFileDetails,
                cause: AccountContentProbeCause::Protocol,
                ..
            })
        ));
    }

    /// Drives a future to completion on a scratch runtime for the guard above.
    fn futures_block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    #[test]
    fn product_info_diagnosis_labels_and_classification_are_stable() {
        assert_eq!(
            ProductInfoDiagnosisKind::AccessTokenControlBefore.as_str(),
            "access_token_control_before"
        );
        assert_eq!(
            ProductInfoDiagnosisKind::ProductInfoKnownPublicApp.as_str(),
            "product_info_known_public_app"
        );
        assert_eq!(
            ProductInfoDiagnosisKind::ProductInfoTargetApp.as_str(),
            "product_info_target_app"
        );
        assert_eq!(
            ProductInfoDiagnosisKind::AccessTokenControlAfter.as_str(),
            "access_token_control_after"
        );
        assert!(ProductInfoDiagnosisKind::ProductInfoKnownPublicApp.is_product_info());
        assert!(ProductInfoDiagnosisKind::ProductInfoTargetApp.is_product_info());
        assert!(!ProductInfoDiagnosisKind::AccessTokenControlBefore.is_product_info());
        assert!(!ProductInfoDiagnosisKind::AccessTokenControlAfter.is_product_info());
    }

    #[test]
    fn product_info_diagnosis_step_debug_has_no_secret_material() {
        let step = ProductInfoDiagnosisStep {
            kind: ProductInfoDiagnosisKind::ProductInfoTargetApp,
            app_id: 431_960,
            succeeded: false,
            cause: Some(AccountContentProbeCause::ReadTimeout),
            result: None,
            pages_received: Some(0),
            response_pending: None,
            app_entries: 0,
            app_entry_carried_access: true,
            app_buffer_bytes: 4096,
            app_product_nodes: 12,
            app_product_depth: 3,
            app_product_depots: 2,
            app_product_names: vec!["appinfo".to_owned(), "depots".to_owned()],
            app_product_error: None,
            app_product_fingerprint: None,
            app_product_has_depots: false,
            app_product_depot_section_keys: 0,
            app_product_depot_section_numeric_keys: 0,
            app_product_sample_depot_keys: Vec::new(),
            app_product_manifests: Vec::new(),
            app_missing_access: Some(false),
            counters: CmClientCounters {
                sent_payload_bytes: 42,
                received_bytes: 7,
                completed_envelopes: 1,
                decoded_emsgs: 1,
                channel_bytes_received: Some(7),
                last_failure_stage: Some("pics_product_info"),
            },
            product_info_responses_seen: 1,
            logged_off_seen: 0,
            top_emsgs: [
                (8904, 1),
                (0, 0),
                (0, 0),
                (0, 0),
                (0, 0),
                (0, 0),
                (0, 0),
                (0, 0),
            ],
            top_emsg_count: 1,
            unknown_shapes: [sc_protocol::UnknownMessageShape::default(); 4],
            unknown_shape_count: 0,
        };
        let rendered = format!("{step:?}");
        for forbidden in ["password", "token", "secret", "refresh"] {
            assert!(
                !rendered.to_lowercase().contains(forbidden),
                "diagnosis Debug output must not contain {forbidden}: {rendered}"
            );
        }
        assert!(rendered.contains("431960"));
    }

    #[tokio::test]
    async fn product_info_diagnosis_rejects_zero_ids_and_unauthenticated_sessions() {
        let endpoint = sc_protocol::CmEndpoint::new("127.0.0.1", 1, sc_protocol::CmTransport::Tcp)
            .expect("loopback endpoint");
        let discovery =
            CmDiscovery::new(vec![sc_protocol::DiscoveryCandidate::new(endpoint, 0)], 3)
                .expect("discovery plan");
        let channel =
            sc_protocol::AsyncTcpChannel::new(sc_protocol::AsyncTcpChannelConfig::default())
                .expect("channel");
        let provider = AccountSessionProvider::new(
            channel,
            CmClientConfig::default(),
            discovery,
            DiscoveryConnectPolicy::default(),
            AccountSessionConfig {
                protocol_version: 1,
                event_capacity: 16,
                machine_id: None,
                cell_id: None,
                heartbeat_policy: None,
            },
            Arc::new(InMemoryAccountPasswordProvider::new(SecretText::new(
                "synthetic-not-a-secret".to_owned(),
            ))),
        )
        .expect("provider");

        for (target, public) in [(0_u32, 480_u32), (431_960, 0), (0, 0)] {
            let error = provider
                .diagnose_pics_product_info(target, public)
                .await
                .expect_err("zero ids must be rejected before any network work");
            assert_eq!(error.cause, AccountContentProbeCause::InvalidInput);
        }

        let error = provider
            .diagnose_pics_product_info(431_960, 480)
            .await
            .expect_err("an unauthenticated session must not start the sequence");
        assert_eq!(error.cause, AccountContentProbeCause::Protocol);
    }

    #[test]
    fn authentication_service_failure_preserves_only_stage_and_result() {
        let error = map_auth_client_error(
            AuthenticationFailureStage::BeginAuthSession,
            AsyncCmClientError::ServiceMethodFailed { result: Some(5) },
        );

        assert_eq!(
            error,
            SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::BeginAuthSession,
                cause: AuthenticationFailureCause::RemoteResult,
                result: Some(5),
            }
        );
        assert_eq!(
            error.to_string(),
            "authentication failed during BeginAuthSession cause=RemoteResult (result=Some(5))"
        );
    }

    #[test]
    fn authentication_transport_failure_does_not_expose_protocol_details() {
        let error = map_auth_client_error(
            AuthenticationFailureStage::PasswordRsaPublicKey,
            AsyncCmClientError::InvalidConfig,
        );

        assert_eq!(
            error,
            SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::PasswordRsaPublicKey,
                cause: AuthenticationFailureCause::InvalidInput,
                result: None,
            }
        );
        assert!(!error.to_string().contains("password"));
        assert!(!format!("{error:?}").contains("token"));
    }

    #[test]
    fn authentication_remote_close_is_distinguished_from_other_transport_failures() {
        let error = map_auth_client_error(
            AuthenticationFailureStage::AccessTokenLogon,
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Eof),
        );

        assert_eq!(
            error,
            SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::AccessTokenLogon,
                cause: AuthenticationFailureCause::RemoteClosed,
                result: None,
            }
        );
        assert_eq!(
            error.to_string(),
            "authentication failed during AccessTokenLogon cause=RemoteClosed (result=None)"
        );
    }

    #[test]
    fn cm_logon_uses_refresh_token_not_subordinate_access_token() {
        let response = sc_protocol::PollAuthSessionStatusResponse {
            refresh_token: Some(sc_protocol::ProtoSecretString::new("refresh")),
            access_token: Some(sc_protocol::ProtoSecretString::new("access")),
            ..sc_protocol::PollAuthSessionStatusResponse::default()
        };

        let token = cm_logon_token(&response).expect("refresh token should be selected");
        assert_eq!(token.expose_secret(), "refresh");
    }

    /// The credential logon must ask Steam for a persistent session. The refresh token this logon yields is
    /// what the host persists and replays through `restore` on a later start, and a token issued for an
    /// ephemeral session is refused by that later standalone logon. The rest of the request keeps its shape,
    /// the host's device identity still rides it, and the encrypted password stays a redacted secret.
    #[test]
    fn a_password_logon_asks_for_a_persistent_auth_session() {
        let machine_id = [7_u8; 32];
        let request = begin_auth_session_request(
            "account".to_owned(),
            ProtoSecretString::new("synthetic-encrypted-password"),
            Some(1_700_000_000),
            Some(&machine_id),
        );

        assert_eq!(
            request.persistence,
            Some(SessionPersistence::Persistent as i32)
        );
        assert_eq!(request.remember_login, Some(true));
        assert_eq!(request.account_name.as_deref(), Some("account"));
        assert_eq!(
            request.platform_type,
            Some(AuthTokenPlatformType::SteamClient as i32)
        );
        assert_eq!(
            request
                .device_details
                .as_ref()
                .and_then(|details| details.machine_id.as_deref()),
            Some(machine_id.as_slice())
        );
        assert!(!format!("{request:?}").contains("synthetic-encrypted-password"));

        // An engine the host gave no device seed sends no device block at all, and the session is still
        // requested as persistent.
        let without_identity = begin_auth_session_request(
            "account".to_owned(),
            ProtoSecretString::new("synthetic-encrypted-password"),
            None,
            None,
        );
        assert!(without_identity.device_details.is_none());
        assert_eq!(
            without_identity.persistence,
            Some(SessionPersistence::Persistent as i32)
        );
    }

    #[test]
    fn only_candidate_scoped_cdn_authorization_failures_skip_to_the_next_server() {
        assert!(is_candidate_cdn_auth_failure(
            &AsyncCmClientError::InvalidCdnAuthToken,
        ));
        assert!(is_candidate_cdn_auth_failure(
            &AsyncCmClientError::ServiceMethodFailed { result: Some(5) },
        ));
        assert!(!is_candidate_cdn_auth_failure(
            &AsyncCmClientError::ClientLoggedOff { result: Some(6) },
        ));
    }

    #[test]
    fn try_another_cm_is_retryable_but_a_refused_token_is_terminal() {
        let retryable = SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(48),
        };
        let refused = SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(5),
        };

        let malformed_candidate_response = SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::CmTypedMessageNonProtobuf,
            result: None,
        };

        assert!(is_retryable_token_logon_failure(&retryable));
        assert!(is_retryable_token_logon_failure(
            &malformed_candidate_response
        ));
        assert!(!is_retryable_token_logon_failure(&refused));
    }

    #[test]
    fn authentication_hmac_failure_is_not_reported_as_generic_protocol_failure() {
        let error = map_auth_client_error(
            AuthenticationFailureStage::AccessTokenLogon,
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
                sc_protocol::AsyncTcpChannelError::Steam3(
                    sc_protocol::Steam3ChannelError::HmacMismatch,
                ),
            )),
        );

        assert_eq!(
            error,
            SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::AccessTokenLogon,
                cause: AuthenticationFailureCause::Steam3Hmac,
                result: None,
            }
        );
    }

    #[test]
    fn authentication_cm_decode_layers_are_classified_separately() {
        let cases = [
            (
                AsyncCmClientError::Envelope(sc_protocol::TcpEnvelopeError::InvalidMagic {
                    actual: 0,
                }),
                AuthenticationFailureCause::CmEnvelope,
            ),
            (
                AsyncCmClientError::Message(sc_protocol::MessageError::InvalidEmsg),
                AuthenticationFailureCause::CmMessage,
            ),
            (
                AsyncCmClientError::Typed(sc_protocol::TypedMessageError::NonProtobuf {
                    emsg: sc_protocol::EMsg::new(1),
                }),
                AuthenticationFailureCause::CmTypedMessageNonProtobuf,
            ),
            (
                AsyncCmClientError::Route(sc_protocol::RouteError::AllocationFailed),
                AuthenticationFailureCause::CmRoute,
            ),
        ];

        for (client_error, expected_cause) in cases {
            let error =
                map_auth_client_error(AuthenticationFailureStage::AccessTokenLogon, client_error);
            assert!(matches!(
                error,
                SessionError::AuthenticationFailure { cause, result: None, .. }
                    if cause == expected_cause
            ));
        }
    }

    #[test]
    fn authentication_typed_message_layers_are_classified_separately() {
        let cases = [
            (
                sc_protocol::TypedMessageError::Message(sc_protocol::MessageError::InvalidEmsg),
                AuthenticationFailureCause::CmTypedMessageBody,
            ),
            (
                sc_protocol::TypedMessageError::Proto(sc_protocol::ProtoError::InvalidFieldKey),
                AuthenticationFailureCause::CmTypedMessageProto,
            ),
            (
                sc_protocol::TypedMessageError::NonProtobuf {
                    emsg: sc_protocol::EMsg::new(1),
                },
                AuthenticationFailureCause::CmTypedMessageNonProtobuf,
            ),
            (
                sc_protocol::TypedMessageError::MultiDepthExceeded { depth: 1, limit: 1 },
                AuthenticationFailureCause::CmTypedMessageMultiDepth,
            ),
            (
                sc_protocol::TypedMessageError::MultiChild {
                    index: 0,
                    source: Box::new(sc_protocol::TypedMessageError::Proto(
                        sc_protocol::ProtoError::InvalidFieldKey,
                    )),
                },
                AuthenticationFailureCause::CmTypedMessageProto,
            ),
        ];

        for (typed_error, expected_cause) in cases {
            let error = map_auth_client_error(
                AuthenticationFailureStage::AccessTokenLogon,
                AsyncCmClientError::Typed(typed_error),
            );
            assert!(matches!(
                error,
                SessionError::AuthenticationFailure { cause, result: None, .. }
                    if cause == expected_cause
            ));
        }
    }

    #[test]
    fn manifest_request_code_session_loss_keeps_the_generation_failure() {
        let failures = [
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Eof),
            AsyncCmClientError::HeartbeatTimedOut,
            AsyncCmClientError::ClientLoggedOff { result: Some(6) },
            AsyncCmClientError::ServiceMethodTimeout {
                waited_ms: 30_000,
                messages: 0,
                emsg_samples: Vec::new(),
            },
        ];

        for failure in failures {
            let error = manifest_request_code_resolution_failure(failure);
            assert_eq!(
                error.stage,
                crate::ContentResolutionStage::SessionGenerationLost
            );
            assert_eq!(
                error.error_code(),
                sc_types::ErrorCode::SessionGenerationLost
            );
        }
    }

    #[test]
    fn manifest_request_code_remote_refusal_remains_depot_access_denied() {
        let refused =
            manifest_request_code_resolution_failure(AsyncCmClientError::ServiceMethodFailed {
                result: Some(15),
            });
        assert_eq!(
            refused.stage,
            crate::ContentResolutionStage::ManifestRequestCode
        );
        assert_eq!(refused.result, Some(15));
        assert_eq!(refused.error_code(), sc_types::ErrorCode::DepotAccessDenied);

        let missing = manifest_request_code_resolution_failure(
            AsyncCmClientError::InvalidManifestRequestCode,
        );
        assert_eq!(
            missing.stage,
            crate::ContentResolutionStage::ManifestRequestCode
        );
        assert_eq!(missing.result, None);
        assert_eq!(missing.error_code(), sc_types::ErrorCode::DepotAccessDenied);
    }

    #[test]
    fn content_servers_session_loss_is_not_a_directory_refusal() {
        let lost = control_plane_resolution_failure(
            crate::ContentResolutionStage::ContentServers,
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Eof),
        );
        assert_eq!(
            lost.stage,
            crate::ContentResolutionStage::SessionGenerationLost
        );
        assert_eq!(lost.result, None);
        assert_eq!(
            lost.error_code(),
            sc_types::ErrorCode::SessionGenerationLost
        );

        let refused = control_plane_resolution_failure(
            crate::ContentResolutionStage::ContentServers,
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::ServiceMethodFailed { result: Some(15) },
        );
        assert_eq!(refused.stage, crate::ContentResolutionStage::ContentServers);
        assert_eq!(refused.result, Some(15));
        assert_eq!(
            refused.error_code(),
            sc_types::ErrorCode::ContentDirectoryUnavailable
        );
    }

    #[test]
    fn depot_key_and_cdn_token_preserve_session_loss_and_remote_refusals() {
        for stage in [
            crate::ContentResolutionStage::DepotKey,
            crate::ContentResolutionStage::ContentServers,
        ] {
            let lost = control_plane_resolution_failure(
                stage,
                AccountContentProbeStage::PicsAccessToken,
                AsyncCmClientError::ServiceMethodTimeout {
                    waited_ms: 30_000,
                    messages: 0,
                    emsg_samples: Vec::new(),
                },
            );
            assert_eq!(
                lost.stage,
                crate::ContentResolutionStage::SessionGenerationLost
            );
            assert_eq!(
                lost.error_code(),
                sc_types::ErrorCode::SessionGenerationLost
            );
        }

        let depot_refused = control_plane_resolution_failure(
            crate::ContentResolutionStage::DepotKey,
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::ServiceMethodFailed { result: Some(15) },
        );
        assert_eq!(depot_refused.stage, crate::ContentResolutionStage::DepotKey);
        assert_eq!(depot_refused.result, Some(15));
        assert_eq!(
            depot_refused.error_code(),
            sc_types::ErrorCode::DepotAccessDenied
        );

        let token_refused = control_plane_resolution_failure(
            crate::ContentResolutionStage::ContentServers,
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::InvalidCdnAuthToken,
        );
        assert_eq!(
            token_refused.stage,
            crate::ContentResolutionStage::ContentServers
        );
        assert_eq!(token_refused.result, None);
        assert_eq!(
            token_refused.error_code(),
            sc_types::ErrorCode::ContentDirectoryUnavailable
        );
    }

    #[test]
    fn product_info_collection_session_loss_keeps_the_generation_failure() {
        let lost = control_plane_resolution_failure(
            crate::ContentResolutionStage::ProductInfo,
            AccountContentProbeStage::PicsProductInfo,
            AsyncCmClientError::PicsProductInfoCollectionFailed {
                diagnostics: Box::new(PicsProductInfoDiagnostics::default()),
                source: Box::new(AsyncCmClientError::ClientLoggedOff { result: Some(6) }),
            },
        );
        assert_eq!(
            lost.stage,
            crate::ContentResolutionStage::SessionGenerationLost
        );
        assert_eq!(lost.result, Some(6));
        assert_eq!(
            lost.error_code(),
            sc_types::ErrorCode::SessionGenerationLost
        );
    }

    #[test]
    fn content_probe_errors_preserve_stage_and_safe_cause() {
        let denied = map_content_probe_error(
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::PicsTokenDenied {
                id: 431_960,
                is_app: true,
            },
        );
        assert_eq!(
            denied,
            AccountContentProbeError {
                stage: AccountContentProbeStage::PicsAccessToken,
                cause: AccountContentProbeCause::PicsTokenDenied,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            }
        );

        let timeout = map_content_probe_error(
            AccountContentProbeStage::PicsProductInfo,
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
                sc_protocol::AsyncTcpChannelError::ReadTimeout,
            )),
        );
        assert_eq!(
            timeout,
            AccountContentProbeError {
                stage: AccountContentProbeStage::PicsProductInfo,
                cause: AccountContentProbeCause::ReadTimeout,
                result: None,
                product_info_pages_received: None,
                product_info_response_pending: None,
                product_info_diagnostics: None,
            }
        );

        let interrupted = map_content_probe_error(
            AccountContentProbeStage::PicsProductInfo,
            AsyncCmClientError::PicsProductInfoCollectionFailed {
                diagnostics: Box::new(PicsProductInfoDiagnostics {
                    pages_received: 1,
                    response_pending: Some(true),
                    messages_received: 1,
                    last_emsg: Some(sc_protocol::message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE),
                    ..PicsProductInfoDiagnostics::default()
                }),
                source: Box::new(AsyncCmClientError::Link(
                    sc_protocol::AsyncTcpLinkError::Channel(
                        sc_protocol::AsyncTcpChannelError::Steam3(
                            sc_protocol::Steam3ChannelError::EndOfStream,
                        ),
                    ),
                )),
            },
        );
        assert_eq!(interrupted.cause, AccountContentProbeCause::RemoteClosed);
        assert_eq!(interrupted.product_info_pages_received, Some(1));
        assert_eq!(interrupted.product_info_response_pending, Some(true));
        assert_eq!(
            interrupted
                .product_info_diagnostics
                .unwrap()
                .messages_received,
            1
        );

        let unexpected = map_content_probe_error(
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
                sc_protocol::AsyncTcpChannelError::Steam3(
                    sc_protocol::Steam3ChannelError::UnexpectedMessage {
                        expected: 1,
                        actual: 2,
                    },
                ),
            )),
        );
        assert_eq!(
            unexpected.cause,
            AccountContentProbeCause::Steam3UnexpectedMessage
        );

        let closed = map_content_probe_error(
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
                sc_protocol::AsyncTcpChannelError::Steam3(
                    sc_protocol::Steam3ChannelError::TruncatedEnvelope { stage: "payload" },
                ),
            )),
        );
        assert_eq!(closed.cause, AccountContentProbeCause::RemoteClosed);

        let timeout = map_content_probe_error(
            AccountContentProbeStage::PicsAccessToken,
            AsyncCmClientError::Link(sc_protocol::AsyncTcpLinkError::Channel(
                sc_protocol::AsyncTcpChannelError::Steam3(
                    sc_protocol::Steam3ChannelError::ReadTimeout,
                ),
            )),
        );
        assert_eq!(timeout.cause, AccountContentProbeCause::ReadTimeout);

        // A unified-service deadline is a session/network timeout too. It must remain retryable at the
        // Workshop seam rather than falling through to an unenumerated local refusal.
        let service_timeout = map_content_probe_error(
            AccountContentProbeStage::PublishedFileDetails,
            AsyncCmClientError::ServiceMethodTimeout {
                waited_ms: 30_000,
                messages: 1,
                emsg_samples: vec![1_234],
            },
        );
        assert_eq!(service_timeout.cause, AccountContentProbeCause::ReadTimeout);
        assert!(is_recoverable_published_file_read(service_timeout.cause));
        let workshop = crate::workshop_session::workshop_error(service_timeout);
        assert_eq!(
            workshop.code,
            sc_workshop::WorkshopErrorCode::TemporarilyUnavailable
        );
        assert!(workshop.retry.is_automatic());
        assert!(!is_recoverable_published_file_read(
            AccountContentProbeCause::Protocol
        ));
        assert!(!workshop.summary.contains("30_000"));
        assert!(!workshop.summary.contains("1234"));
    }

    #[test]
    fn a_reading_that_could_not_be_parsed_reports_the_reader_error_instead_of_no_depots() {
        // The failure mode that hid a live `depots=0`: a document no encoding accepts used to leave the probe
        // reporting zeros with no cause, which reads exactly like an App that declares no depots.
        let mut rejected = WorkshopResolutionProbe::default();
        let ids = apply_app_info_structure(&mut rejected, b"appinfo");
        assert!(ids.is_empty());
        assert_eq!(
            rejected.structure_error,
            Some(ProductInfoError::UnexpectedToken)
        );
        assert!(!rejected.has_depots);
        assert_eq!(rejected.depot_section_keys, 0);
        assert_eq!(rejected.numeric_depot_keys, 0);

        // The same rule on the document shape a live read produced: two identities, no error.
        let mut document = br#"
"appinfo"
{
	"depots"
	{
		"workshopdepot"		"431960"
		"431961"
		{
			"manifests"
			{
				"public"
				{
					"gid"		"3687007859740550172"
				}
			}
		}
		"431966"
		{
			"depotfromapp"		"111710"
		}
	}
}
"#
        .to_vec();
        document.push(0);
        let mut read = WorkshopResolutionProbe::default();
        let ids = apply_app_info_structure(&mut read, &document);
        assert_eq!(ids, vec![431_961, 431_966]);
        assert_eq!(read.structure_error, None);
        assert!(read.has_depots);
        assert_eq!(read.depot_section_keys, 3);
        assert_eq!(read.numeric_depot_keys, 2);
    }

    #[test]
    fn a_decode_failure_names_the_step_that_refused_the_manifest() {
        // The device read `content resolution failed at manifest_decode` and nothing else, so the next step
        // could not be chosen from the reading. Each case here is one synthetic refusal - one per kind the
        // decode chain can raise - and each asserts that the exact reason word reaches the line a host prints.
        // The values are synthetic and carry no identity, path, size, key, or URL of their own.
        use sc_depot::DownloadedManifestError as Rejected;
        let cases: [(Rejected, &str); 15] = [
            (
                Rejected::Container(sc_depot::ManifestContainerError::InvalidZip(
                    "missing local-file signature",
                )),
                "missing local-file signature",
            ),
            (
                Rejected::Container(sc_depot::ManifestContainerError::UnexpectedEntryCount {
                    count: 2,
                    limit: 1,
                }),
                "container_entry_count",
            ),
            (
                Rejected::Container(sc_depot::ManifestContainerError::UnsupportedMethod(12)),
                "container_method",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::DecodeFailed),
                "manifest_decode",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::DuplicateEnvelopeSection {
                    section: "payload",
                }),
                "manifest_envelope_duplicate",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::MissingEnvelopeSection {
                    section: "metadata",
                }),
                "manifest_envelope_missing",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::TruncatedEnvelope {
                    field: "end marker",
                }),
                "manifest_envelope_truncated",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::FilenameDecryption(
                    sc_depot::FilenameDecryptError::InvalidPadding,
                )),
                "manifest_filename_padding",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::MissingSignature),
                "manifest_signature_missing",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::IdentityMismatch("depot id")),
                "depot id",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::NonPortablePath { file: 3 }),
                "manifest_non_portable_path",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::PathCollision { file: 1 }),
                "manifest_path_collision",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::InvalidChunkLayout {
                    file: 0,
                    chunk: 0,
                    reason: "beyond_file_size",
                    file_size: 4,
                    offset: 0,
                    size_original: 8,
                    size_compressed: 8,
                }),
                "beyond_file_size",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::UniqueChunkCountMismatch {
                    expected: 1,
                    actual: 2,
                }),
                "manifest_unique_chunk_count",
            ),
            (
                Rejected::Manifest(sc_depot::ContentManifestError::ArithmeticOverflow),
                "manifest_overflow",
            ),
        ];
        for (error, expected) in cases {
            let failure = manifest_decode_failure(error);
            assert_eq!(failure.stage, crate::ContentResolutionStage::ManifestDecode);
            assert_eq!(failure.manifest, Some(expected), "kind {expected}");
            // The whole line a host reads, asserted rather than only the field, so a Display that stopped
            // printing the token fails here.
            assert_eq!(
                failure.to_string(),
                format!("content resolution failed at manifest_decode (manifest={expected})")
            );
        }
    }
}
