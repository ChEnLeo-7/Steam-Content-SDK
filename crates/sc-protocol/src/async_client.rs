use super::{
    decode_message, decode_typed_message, encode_client_heartbeat,
    encode_protobuf_message_with_header, AsyncCmChannel, AsyncTcpChannel, AsyncTcpLink,
    AsyncTcpLinkConfig, AsyncTcpLinkError, BeginAuthSessionViaCredentialsRequest,
    BeginAuthSessionViaCredentialsResponse, ClientHeartbeat, CmClientConfig, CmDiscovery,
    CmEndpoint, DiscoveryCandidate, DiscoveryError, DiscoveryFailure, EMsg,
    GetPasswordRsaPublicKeyRequest, GetPasswordRsaPublicKeyResponse, LegacyHeaderKind,
    MessageRouter, PollAuthSessionStatusRequest, PollAuthSessionStatusResponse, ProtoClientHello,
    ProtoCommunityGetCommentThreadRequest, ProtoCommunityGetCommentThreadResponse,
    ProtoCommunityPostCommentToThreadRequest, ProtoCommunityPostCommentToThreadResponse,
    ProtoError, ProtoGetCdnAuthTokenRequest, ProtoGetCdnAuthTokenResponse,
    ProtoGetManifestRequestCodeRequest, ProtoGetManifestRequestCodeResponse,
    ProtoGetServersForSteamPipeRequest, ProtoGetServersForSteamPipeResponse, ProtoHeaderFields,
    ProtoLimits, ProtoMessage, ProtoPicsAccessTokenRequest, ProtoPicsAccessTokenResponse,
    ProtoPicsProductAppInfoRequest, ProtoPicsProductInfoRequest, ProtoPicsProductInfoResponse,
    ProtoPicsProductPackageInfoRequest, ProtoPlayerGetOwnedGamesRequest,
    ProtoPlayerGetOwnedGamesResponse, ProtoPlayerGetPlayerLinkDetailsRequest,
    ProtoPlayerGetPlayerLinkDetailsResponse, ProtoPublishedFileAppRelationshipsRequest,
    ProtoPublishedFileAppRelationshipsResponse, ProtoPublishedFileCanSubscribeRequest,
    ProtoPublishedFileCanSubscribeResponse, ProtoPublishedFileGetDetailsRequest,
    ProtoPublishedFileGetDetailsResponse, ProtoPublishedFileGetUserFilesRequest,
    ProtoPublishedFileGetUserFilesResponse, ProtoPublishedFileQueryFilesRequest,
    ProtoPublishedFileQueryFilesResponse, ProtoPublishedFileSubscribeRequest,
    ProtoPublishedFileSubscriptionListRequest, ProtoPublishedFileSubscriptionListResponse,
    ProtoSecretU64, RouteError, RouteOutcome, TcpEnvelopeError, TypedCmMessage, TypedMessage,
    TypedMessageError, UpdateAuthSessionWithSteamGuardCodeRequest,
    UpdateAuthSessionWithSteamGuardCodeResponse, WireJobId, MAX_DISCOVERY_CANDIDATES,
};
use sc_transport::RequestId;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// Idle deadline for the idempotent Workshop details read.
///
/// This is deliberately narrower than the generic Unified Service deadline: Workshop resolution can reconnect
/// and replay this read once, so waiting a full minute on a stale link would only starve session maintenance.
const PUBLISHED_FILE_GET_DETAILS_TIMEOUT: Duration = Duration::from_secs(5);
const PUBLISHED_FILE_QUERY_FILES_TIMEOUT: Duration = Duration::from_secs(8);
const PUBLISHED_FILE_GET_USER_FILES_TIMEOUT: Duration = Duration::from_secs(8);
const COMMUNITY_COMMENTS_TIMEOUT: Duration = Duration::from_secs(5);
const PLAYER_PLAYTIME_TIMEOUT: Duration = Duration::from_secs(5);

/// Returns the narrower of the host's generic service bound and an operation-specific interactive bound.
const fn interactive_service_timeout(configured: Duration, operation: Duration) -> Duration {
    if configured.as_millis() < operation.as_millis() {
        configured
    } else {
        operation
    }
}

const fn published_file_get_details_timeout(configured: Duration) -> Duration {
    interactive_service_timeout(configured, PUBLISHED_FILE_GET_DETAILS_TIMEOUT)
}

/// Whether a caller permits a request to be re-issued after a connection loss.
///
/// The protocol layer never decides this per message number: only the caller knows whether an
/// operation is safe to repeat. The default is [`ReplaySafety::Never`], so a request that does not
/// explicitly opt in can never be replayed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplaySafety {
    /// The request must not be re-issued after a connection loss.
    Never,
    /// The operation is idempotent and may be re-issued by the caller after re-logon.
    Idempotent,
}

impl ReplaySafety {
    /// Returns whether the request may be re-issued.
    pub const fn is_replayable(self) -> bool {
        matches!(self, Self::Idempotent)
    }
}

/// How pending requests were classified when a physical connection was abandoned.
///
/// Only request identities are reported. Payloads, endpoints, credentials, and tokens are never
/// included, and retaining a request here does not re-send it: the caller re-issues idempotent
/// operations after re-logon on purpose.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PendingDisposition {
    /// Pending requests the caller explicitly marked as idempotent, in ascending request order.
    pub replayable: Vec<RequestId>,
    /// Pending requests that were abandoned without a response and must not be retried blindly.
    pub other_pending: usize,
}

impl PendingDisposition {
    /// Returns whether anything was pending.
    pub fn is_empty(&self) -> bool {
        self.replayable.is_empty() && self.other_pending == 0
    }
}

/// Errors raised by the asynchronous typed CM client.
#[non_exhaustive]
#[derive(Debug)]
pub enum AsyncCmClientError {
    InvalidConfig,
    AllocationFailed,
    Envelope(TcpEnvelopeError),
    Link(AsyncTcpLinkError),
    Message(super::MessageError),
    Typed(TypedMessageError),
    Route(RouteError),
    JobIdExhausted,
    InvalidHeartbeatPolicy,
    HeartbeatTimedOut,
    ClientLoggedOff {
        result: Option<i32>,
    },
    UnexpectedResponse {
        expected: EMsg,
        actual: EMsg,
    },
    InvalidServiceMethodName,
    /// This client refused a user-files read because it named no account or no page size.
    ///
    /// A guard of its own rather than `InvalidServiceMethodName`: the two are different mistakes and one of them
    /// was being reported as the other, which is what made a personal read's refusal unreadable on a device.
    InvalidUserFilesRequest,
    ServiceMethodNameMismatch {
        expected: String,
        actual: String,
    },
    /// The service failed the job a unified-service request was issued on, so it has no answer.
    ServiceJobFailed {
        /// The wire Job ID the service reported as failed.
        job: u64,
    },
    /// One unified-service request waited past its deadline without a correlated answer.
    ServiceMethodTimeout {
        /// The wait this build allows one service request.
        waited_ms: u64,
        /// How many messages arrived while it waited.
        messages: u32,
        /// Bounded sample of the EMsg values that arrived, so a caller can see what the peer sent instead.
        emsg_samples: Vec<u32>,
    },
    ServiceMethodFailed {
        result: Option<i32>,
    },
    InvalidDepotKeyRequest,
    DepotKeyFailed {
        result: i32,
    },
    DepotKeyIdentityMismatch {
        expected: u32,
        actual: Option<u32>,
    },
    InvalidDepotKeyLength {
        actual: u64,
    },
    InvalidManifestRequest,
    InvalidManifestRequestCode,
    InvalidCdnAuthToken,
    InvalidContentServerRequest,
    ContentServerListTooLarge {
        actual: u64,
        limit: u32,
    },
    InvalidPicsRequest,
    PicsProductInfoCollectionFailed {
        diagnostics: Box<PicsProductInfoDiagnostics>,
        source: Box<AsyncCmClientError>,
    },
    PicsTokenDenied {
        id: u32,
        is_app: bool,
    },
    PicsTokenMissing {
        id: u32,
        is_app: bool,
    },
    LicenseListFailed {
        result: i32,
    },
    LicensePackageIdInvalid,
}

impl fmt::Display for AsyncCmClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig => formatter.write_str("async CM client configuration is invalid"),
            Self::AllocationFailed => formatter.write_str("async CM client allocation failed"),
            Self::Envelope(error) => error.fmt(formatter),
            Self::Link(error) => error.fmt(formatter),
            Self::Message(error) => error.fmt(formatter),
            Self::Typed(error) => error.fmt(formatter),
            Self::Route(error) => error.fmt(formatter),
            Self::JobIdExhausted => {
                formatter.write_str("async CM client wire Job ID space is exhausted")
            }
            Self::InvalidHeartbeatPolicy => {
                formatter.write_str("async CM heartbeat policy is invalid")
            }
            Self::HeartbeatTimedOut => formatter.write_str("async CM heartbeat timed out"),
            Self::ClientLoggedOff { result } => {
                write!(formatter, "CM logged off the client with result {result:?}")
            }
            Self::UnexpectedResponse { expected, actual } => {
                write!(
                    formatter,
                    "expected CM response {expected}, received {actual}"
                )
            }
            Self::InvalidServiceMethodName => {
                formatter.write_str("CM service method name is invalid")
            }
            Self::InvalidUserFilesRequest => {
                formatter.write_str("the user-files request named no account or page size")
            }
            Self::ServiceJobFailed { job } => {
                write!(formatter, "CM service request failed: the service failed job {job}")
            }
            Self::ServiceMethodTimeout {
                waited_ms,
                messages,
                emsg_samples,
            } => write!(
                formatter,
                "CM service request waited {waited_ms}ms without its answer; {messages} messages arrived, emsgs {emsg_samples:?}"
            ),
            Self::ServiceMethodNameMismatch { expected, actual } => {
                write!(
                    formatter,
                    "CM service response method {actual} does not match {expected}"
                )
            }
            Self::ServiceMethodFailed { result } => {
                write!(formatter, "CM service method failed with result {result:?}")
            }
            Self::InvalidDepotKeyRequest => {
                formatter.write_str("Depot Key request identities must be non-zero")
            }
            Self::DepotKeyFailed { result } => {
                write!(formatter, "Depot Key request failed with result {result}")
            }
            Self::DepotKeyIdentityMismatch { expected, actual } => write!(
                formatter,
                "Depot Key response identity {actual:?} does not match requested Depot {expected}"
            ),
            Self::InvalidDepotKeyLength { actual } => {
                write!(formatter, "Depot Key response has invalid length {actual}")
            }
            Self::InvalidManifestRequest => {
                formatter.write_str("Manifest Request Code identities are invalid")
            }
            Self::InvalidManifestRequestCode => {
                formatter.write_str("Manifest Request Code response is empty")
            }
            Self::InvalidCdnAuthToken => {
                formatter.write_str("CDN authorization response is invalid")
            }
            Self::InvalidContentServerRequest => {
                formatter.write_str("Content Server Directory request is invalid")
            }
            Self::ContentServerListTooLarge { actual, limit } => write!(
                formatter,
                "Content Server Directory returned {actual} servers, limit is {limit}"
            ),
            Self::InvalidPicsRequest => formatter.write_str("PICS request contains invalid IDs"),
            Self::PicsProductInfoCollectionFailed {
                diagnostics,
                source,
            } => write!(
                formatter,
                "PICS ProductInfo stream failed ({diagnostics:?}): {source}"
            ),
            Self::PicsTokenDenied { id, is_app } => {
                write!(
                    formatter,
                    "PICS {} {id} was denied",
                    if *is_app { "App" } else { "Package" }
                )
            }
            Self::PicsTokenMissing { id, is_app } => {
                write!(
                    formatter,
                    "PICS {} {id} returned no token",
                    if *is_app { "App" } else { "Package" }
                )
            }
            Self::LicenseListFailed { result } => {
                write!(
                    formatter,
                    "license list request failed with result {result}"
                )
            }
            Self::LicensePackageIdInvalid => {
                formatter.write_str("license list contains a zero package ID")
            }
        }
    }
}

impl std::error::Error for AsyncCmClientError {}

impl From<super::MessageError> for AsyncCmClientError {
    fn from(value: super::MessageError) -> Self {
        Self::Message(value)
    }
}

impl From<TypedMessageError> for AsyncCmClientError {
    fn from(value: TypedMessageError) -> Self {
        Self::Typed(value)
    }
}

impl From<ProtoError> for AsyncCmClientError {
    fn from(value: ProtoError) -> Self {
        Self::Typed(TypedMessageError::Proto(value))
    }
}

impl From<RouteError> for AsyncCmClientError {
    fn from(value: RouteError) -> Self {
        Self::Route(value)
    }
}

impl From<AsyncTcpLinkError> for AsyncCmClientError {
    fn from(value: AsyncTcpLinkError) -> Self {
        Self::Link(value)
    }
}

/// Bounds one asynchronous pass through a caller-provided CM candidate list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiscoveryConnectPolicy {
    /// Maximum number of candidates attempted during this pass.
    pub max_attempts: u32,
    /// Total time allowed for all candidate connection attempts.
    pub overall_timeout: Duration,
}

impl Default for DiscoveryConnectPolicy {
    fn default() -> Self {
        Self {
            max_attempts: u32::try_from(MAX_DISCOVERY_CANDIDATES).unwrap_or(u32::MAX),
            overall_timeout: Duration::from_secs(30),
        }
    }
}

/// Errors raised while connecting an asynchronous client through supplied CM candidates.
#[non_exhaustive]
#[derive(Debug)]
pub enum AsyncCmDiscoveryError {
    InvalidPolicy,
    Busy {
        connected: bool,
        pending: usize,
    },
    NoEligibleCandidate,
    DeadlineExceeded {
        attempts: u32,
        candidate: Option<CmEndpoint>,
    },
    Candidate {
        candidate: CmEndpoint,
        failure: DiscoveryFailure,
        source: Box<AsyncCmClientError>,
    },
    Discovery(DiscoveryError),
    Client(Box<AsyncCmClientError>),
}

impl DiscoveryConnectPolicy {
    fn validate(self) -> Result<(), AsyncCmDiscoveryError> {
        if self.max_attempts == 0
            || usize::try_from(self.max_attempts)
                .map(|attempts| attempts > MAX_DISCOVERY_CANDIDATES)
                .unwrap_or(true)
            || self.overall_timeout.is_zero()
        {
            return Err(AsyncCmDiscoveryError::InvalidPolicy);
        }
        Ok(())
    }
}

impl fmt::Display for AsyncCmDiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPolicy => formatter.write_str("CM discovery connect policy is invalid"),
            Self::Busy { connected, pending } => write!(
                formatter,
                "CM discovery connect requires a disconnected client (connected={connected}, pending={pending})"
            ),
            Self::NoEligibleCandidate => {
                formatter.write_str("CM discovery has no eligible candidate")
            }
            Self::DeadlineExceeded { attempts, candidate } => write!(
                formatter,
                "CM discovery connection deadline exceeded after {attempts} attempts{}",
                candidate
                    .as_ref()
                    .map(|candidate| format!(" at {}", candidate.address()))
                    .unwrap_or_default()
            ),
            Self::Candidate {
                candidate,
                failure,
                source,
            } => write!(
                formatter,
                "CM candidate {} failed with {failure}: {source}",
                candidate.address()
            ),
            Self::Discovery(error) => error.fmt(formatter),
            Self::Client(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for AsyncCmDiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Candidate { source, .. } | Self::Client(source) => Some(source.as_ref()),
            Self::Discovery(error) => Some(error),
            _ => None,
        }
    }
}

struct PendingRequestGuard<'a> {
    router: &'a mut MessageRouter,
    request_id: RequestId,
    armed: bool,
}

impl<'a> PendingRequestGuard<'a> {
    fn new(router: &'a mut MessageRouter, request_id: RequestId) -> Self {
        Self {
            router,
            request_id,
            armed: true,
        }
    }

    fn bind_job(&mut self, job: WireJobId) -> Result<(), RouteError> {
        self.router.bind_job(self.request_id, job)
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for PendingRequestGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.router.cancel(self.request_id);
        }
    }
}

struct ClientOperationGuard<'a, C: AsyncCmChannel> {
    link: &'a mut AsyncTcpLink<C>,
    router: &'a mut MessageRouter,
    replayable_ids: &'a mut BTreeSet<RequestId>,
    observations: &'a mut DeliveryObservations,
    armed: bool,
}

impl<'a, C: AsyncCmChannel> ClientOperationGuard<'a, C> {
    fn new(
        link: &'a mut AsyncTcpLink<C>,
        router: &'a mut MessageRouter,
        replayable_ids: &'a mut BTreeSet<RequestId>,
        observations: &'a mut DeliveryObservations,
    ) -> Self {
        Self {
            link,
            router,
            replayable_ids,
            observations,
            armed: true,
        }
    }

    /// Records what one decoded message contributed.
    fn observe(&mut self, message: &super::TypedCmMessage) {
        self.observations.note(message);
    }

    fn link(&mut self) -> &mut AsyncTcpLink<C> {
        self.link
    }

    fn router(&mut self) -> &mut MessageRouter {
        self.router
    }

    /// Drops the replay identity of a request that just completed, so it is never reported as
    /// replayable after its response arrived.
    fn forget_completed(&mut self, outcome: &RouteOutcome) {
        if let RouteOutcome::Completed { request_id, .. } = outcome {
            self.replayable_ids.remove(request_id);
        }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl<C: AsyncCmChannel> Drop for ClientOperationGuard<'_, C> {
    fn drop(&mut self) {
        if self.armed {
            self.link.close();
            self.router.clear_pending();
            self.replayable_ids.clear();
        }
    }
}

/// One typed message together with the router decision that consumed it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AsyncReceivedCmMessage {
    pub typed: TypedCmMessage,
    /// The routing decision. `UnsolicitedQueued` identifies unsolicited delivery through
    /// `typed`; the client's private router copy is not retained for later polling. A Multi
    /// child with an unknown target Job is also reported as `UnsolicitedQueued`.
    pub routed: RouteOutcome,
}

/// A bounded shape fingerprint of a decoded message whose EMsg this client does not model.
///
/// Only field numbers and wire-level sizes are recorded, never field values, so an unmodelled
/// response can be compared against a locked schema without guessing a message name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UnknownMessageShape {
    pub emsg: u32,
    /// How many messages with this EMsg were decoded.
    pub count: u32,
    /// Body length of the last one seen.
    pub body_len: u32,
    /// Distinct protobuf field numbers present, in the order encountered.
    pub field_numbers: [u32; 8],
    pub field_count: u8,
}

/// Sanitized observations of what one connection actually delivered.
///
/// These exist to tell "Steam refused the request" apart from "Steam answered and this client did
/// not accept the answer", which a timeout alone cannot distinguish.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CmResponseObservations {
    /// ProductInfo responses decoded anywhere in this connection's lifetime.
    pub product_info_responses_seen: u64,
    /// `ClientLoggedOff` messages decoded in this connection's lifetime.
    pub logged_off_seen: u64,
    /// The EResult of the last `ClientLoggedOff`, when Steam ended the session.
    pub logged_off_result: Option<i32>,
    /// Up to eight most frequent decoded EMsg values with their counts, highest first.
    pub top_emsgs: [(u32, u32); 8],
    /// How many entries of [`CmResponseObservations::top_emsgs`] are populated.
    pub top_emsg_count: u8,
    /// Decoded messages whose EMsg did not fit the bounded histogram.
    pub other_emsgs: u64,
    /// Shape fingerprints of unmodelled messages, one entry per distinct EMsg.
    pub unknown_shapes: [UnknownMessageShape; 4],
    pub unknown_shape_count: u8,
}

/// Sanitized operation-level counters for one ProductInfo request attempt.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PicsProductInfoDiagnostics {
    /// True only when the channel reports a complete request write.
    pub request_send_completed: bool,
    pub elapsed_ms: u64,
    /// CM request payload plus the 8-byte VT01 prefix; unknown on an incomplete write.
    pub request_bytes: Option<u64>,
    pub read_timeout_ms: Option<u64>,
    pub transport_read_stage: Option<&'static str>,
    /// Bytes consumed during a timed-out Steam3 prefix/payload read, if any.
    pub transport_read_partial_bytes: Option<u64>,
    /// Adapter-level bytes: raw Steam3 TCP bytes, plaintext TCP bytes, or TLS plaintext bytes.
    pub channel_bytes_received: Option<u64>,
    /// Bytes delivered to the CM VT01 envelope decoder.
    pub receive_bytes: u64,
    pub complete_envelopes: u64,
    pub emsgs_decoded: u64,
    pub messages_received: u64,
    pub last_emsg: Option<u32>,
    pub failure_stage: Option<&'static str>,
    pub pages_received: u32,
    pub response_pending: Option<bool>,
    /// ProductInfo responses decoded while this attempt was pending.
    pub product_info_responses_seen: u64,
    /// `ClientLoggedOff` messages decoded while this attempt was pending.
    pub logged_off_seen: u64,
    /// Most frequent EMsg values decoded while this attempt was pending.
    pub top_emsgs: [(u32, u32); 8],
    pub top_emsg_count: u8,
    pub other_emsgs: u64,
    /// Shape fingerprints of unmodelled messages decoded while this attempt was pending.
    pub unknown_shapes: [UnknownMessageShape; 4],
    pub unknown_shape_count: u8,
}

/// Progress of one in-flight unified-service request, readable while it waits.
///
/// A caller that wants to know whether a request was sent and whether the peer is answering anything can read
/// this without taking the client's own async lock - which is exactly the lock a stuck request holds. That is
/// why it lives behind a plain mutex: a progress read must never be able to block behind the call it observes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ServiceWaitProgress {
    /// The method the request was sent for.
    pub method: Option<String>,
    /// The stage the request has reached: which lock it is waiting for, or that it is awaiting an answer.
    pub stage: Option<String>,
    /// Whether the request left this process.
    pub sent: bool,
    /// How long the request had waited when this record was last updated.
    pub waited_ms: u64,
    /// How many messages arrived while it waited.
    pub messages: u32,
    /// A bounded sample of the EMsg values that arrived.
    pub emsg_samples: Vec<u32>,
    /// Whether the request gave up on its own deadline.
    pub timed_out: bool,
}

/// A bounded response from a legacy unified service method.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServiceMethodResponse {
    pub result: Option<i32>,
    pub body: Vec<u8>,
}

/// Bounded liveness policy for an established asynchronous CM connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AsyncHeartbeatPolicy {
    pub interval: Duration,
    pub timeout: Duration,
}

impl Default for AsyncHeartbeatPolicy {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            timeout: Duration::from_secs(90),
        }
    }
}

impl AsyncHeartbeatPolicy {
    fn validate(self) -> Result<(), AsyncCmClientError> {
        if self.interval.is_zero() || self.timeout.is_zero() || self.interval > self.timeout {
            return Err(AsyncCmClientError::InvalidHeartbeatPolicy);
        }
        Ok(())
    }
}

/// The next liveness action for an asynchronous CM connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AsyncHeartbeatDecision {
    Idle,
    Send,
    TimedOut,
}

/// The bounded metadata returned by an anonymous CM logon response.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnonymousLogonResult {
    /// The response EResult. Steam's protobuf default is 2 when the field is absent.
    pub eresult: i32,
    /// The SteamID carried by the common protobuf header, when supplied by the CM.
    pub steam_id: Option<u64>,
    /// The client session ID carried by the common protobuf header.
    pub client_session_id: Option<i32>,
    /// The routing AppID carried by the common protobuf header.
    pub routing_app_id: Option<u32>,
    pub cell_id: Option<u32>,
    pub client_supplied_steam_id: Option<u64>,
    pub client_instance_id: Option<u64>,
    pub heartbeat_seconds: Option<i32>,
    pub legacy_out_of_game_heartbeat_seconds: Option<i32>,
    /// The account's public profile name, when Steam reports one.
    pub vanity_url: Option<String>,
}

impl AnonymousLogonResult {
    /// Steam's protobuf default for an omitted `eresult` field.
    pub const DEFAULT_ERESULT: i32 = 2;

    /// Returns whether the CM reported the success EResult.
    pub const fn is_success(&self) -> bool {
        self.eresult == 1
    }
}

/// Async typed CM client over an owned asynchronous CM channel.
pub struct AsyncCmClient<C = AsyncTcpChannel> {
    link: AsyncTcpLink<C>,
    router: MessageRouter,
    config: CmClientConfig,
    next_wire_job: u64,
    heartbeat_policy: AsyncHeartbeatPolicy,
    last_sent: Instant,
    last_received: Instant,
    decoded_emsgs: u64,
    last_decoded_emsg: Option<u32>,
    last_failure_stage: Option<&'static str>,
    /// Pending requests the caller explicitly marked as safe to re-issue after a connection loss.
    replayable_ids: BTreeSet<RequestId>,
    /// Bounded, secret-free observations of what this connection delivered.
    observations: DeliveryObservations,
    /// SteamID stamped on outgoing messages, learned from the logon response header.
    ///
    /// The pinned reference assigns the session's SteamID and session id to every outgoing message
    /// (`CMClient.Send`). Requests such as PICS ProductInfo are entitlement-scoped, so a request
    /// without them is a request the reference never makes.
    session_steam_id: Option<u64>,
    /// Client session id stamped on outgoing messages, learned from the logon response header.
    session_client_id: Option<i32>,
    /// Progress of the last unified-service request, readable without this client's async lock.
    service_wait: Arc<Mutex<ServiceWaitProgress>>,
    /// License records Steam pushes during logon.
    ///
    /// The pinned reference has no license request at all: `ClientLicenseList` arrives as a callback and
    /// its handler is documented as firing during logon. There is no `ClientGetLicenses` EMsg in the
    /// locked schema either, so a request for it could only ever go unanswered.
    pushed_licenses: Option<Vec<super::ProtoClientLicense>>,
}

/// Bounded, secret-free counters describing what one connection delivered.
#[derive(Debug, Default)]
struct DeliveryObservations {
    product_info_responses_seen: u64,
    logged_off_seen: u64,
    logged_off_result: Option<i32>,
    emsg_histogram: BTreeMap<u32, u32>,
    other_emsgs: u64,
    unknown_shapes: [UnknownMessageShape; 4],
    unknown_shape_count: u8,
}

impl DeliveryObservations {
    /// Records what one decoded message contributed, including its bounded multi children.
    fn note(&mut self, message: &super::TypedCmMessage) {
        const MAX_DISTINCT_EMSGS: usize = 24;
        if matches!(&message.body, TypedMessage::PicsProductInfoResponse(_)) {
            self.product_info_responses_seen = self.product_info_responses_seen.saturating_add(1);
        }
        if let TypedMessage::ClientLoggedOff(logged_off) = &message.body {
            self.logged_off_seen = self.logged_off_seen.saturating_add(1);
            if self.logged_off_result.is_none() {
                self.logged_off_result = logged_off.eresult;
            }
        }
        let emsg = message.emsg.value();
        if let Some(count) = self.emsg_histogram.get_mut(&emsg) {
            *count = count.saturating_add(1);
        } else if self.emsg_histogram.len() < MAX_DISTINCT_EMSGS {
            self.emsg_histogram.insert(emsg, 1);
        } else {
            self.other_emsgs = self.other_emsgs.saturating_add(1);
        }
        if let TypedMessage::Unknown { emsg, body } = &message.body {
            self.note_unknown(*emsg, body);
        }
        for child in &message.multi_children {
            self.note(child);
        }
    }

    /// Records the bounded shape of an unmodelled message, keeping one entry per EMsg.
    fn note_unknown(&mut self, emsg: u32, body: &[u8]) {
        let room = usize::from(self.unknown_shape_count);
        for index in 0..room.min(self.unknown_shapes.len()) {
            if self.unknown_shapes[index].emsg == emsg {
                let shape = &mut self.unknown_shapes[index];
                shape.count = shape.count.saturating_add(1);
                shape.body_len = u32::try_from(body.len()).unwrap_or(u32::MAX);
                return;
            }
        }
        if room >= self.unknown_shapes.len() {
            return;
        }
        let (field_numbers, field_count) = scan_field_numbers(body);
        self.unknown_shapes[room] = UnknownMessageShape {
            emsg,
            count: 1,
            body_len: u32::try_from(body.len()).unwrap_or(u32::MAX),
            field_numbers,
            field_count,
        };
        self.unknown_shape_count = self.unknown_shape_count.saturating_add(1);
    }

    fn snapshot(&self) -> CmResponseObservations {
        let mut entries: Vec<(u32, u32)> =
            self.emsg_histogram.iter().map(|(k, v)| (*k, *v)).collect();
        entries.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        let mut top_emsgs = [(0_u32, 0_u32); 8];
        let mut top_emsg_count = 0_u8;
        for (index, entry) in entries.into_iter().take(8).enumerate() {
            top_emsgs[index] = entry;
            top_emsg_count = top_emsg_count.saturating_add(1);
        }
        CmResponseObservations {
            product_info_responses_seen: self.product_info_responses_seen,
            logged_off_seen: self.logged_off_seen,
            logged_off_result: self.logged_off_result,
            top_emsgs,
            top_emsg_count,
            other_emsgs: self.other_emsgs,
            unknown_shapes: self.unknown_shapes,
            unknown_shape_count: self.unknown_shape_count,
        }
    }
}

const MAX_PICS_PRODUCT_INFO_PAGES: u32 = 256;

impl<C: fmt::Debug> fmt::Debug for AsyncCmClient<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncCmClient")
            .field("link", &self.link)
            .field("pending_requests", &self.router.pending_len())
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Sanitized transport-boundary counters for one CM client.
///
/// These counters exist for bounded diagnostics and protocol metrics. They never carry endpoints,
/// payloads, credentials, or session secrets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CmClientCounters {
    /// CM payload bytes written by this client, excluding link framing.
    pub sent_payload_bytes: u64,
    /// Bytes read from the link.
    pub received_bytes: u64,
    /// Complete envelopes decoded by this client.
    pub completed_envelopes: u64,
    /// Typed or legacy messages decoded by this client.
    pub decoded_emsgs: u64,
    /// Adapter-specific channel bytes received when the adapter can report them.
    pub channel_bytes_received: Option<u64>,
    /// Last bounded failure stage recorded by this client.
    pub last_failure_stage: Option<&'static str>,
}

impl<C: AsyncCmChannel> AsyncCmClient<C> {
    /// Returns sanitized counters for bounded diagnostics and protocol metrics.
    pub fn counters(&self) -> CmClientCounters {
        CmClientCounters {
            sent_payload_bytes: self.link.sent_payload_bytes(),
            received_bytes: self.link.received_bytes(),
            completed_envelopes: self.link.completed_envelopes(),
            decoded_emsgs: self.decoded_emsgs,
            channel_bytes_received: self
                .link
                .channel_byte_counters()
                .map(|counters| counters.bytes_received),
            last_failure_stage: self.last_failure_stage,
        }
    }

    pub fn new(channel: C, config: CmClientConfig) -> Result<Self, AsyncCmClientError> {
        if config.receive_buffer_bytes == 0 || config.max_multi_depth == 0 {
            return Err(AsyncCmClientError::InvalidConfig);
        }
        let link = AsyncTcpLink::new(
            channel,
            AsyncTcpLinkConfig {
                envelope_limits: config.envelope_limits,
                receive_buffer_bytes: config.receive_buffer_bytes,
            },
        )?;
        let router = MessageRouter::new(config.router_limits)?;
        let heartbeat_policy = AsyncHeartbeatPolicy::default();
        heartbeat_policy.validate()?;
        let now = Instant::now();
        Ok(Self {
            link,
            router,
            config,
            next_wire_job: 1,
            heartbeat_policy,
            last_sent: now,
            last_received: now,
            decoded_emsgs: 0,
            last_decoded_emsg: None,
            last_failure_stage: None,
            service_wait: Arc::new(Mutex::new(ServiceWaitProgress::default())),
            replayable_ids: BTreeSet::new(),
            observations: DeliveryObservations::default(),
            session_steam_id: None,
            session_client_id: None,
            pushed_licenses: None,
        })
    }

    /// Returns what this connection has delivered, for live interoperability diagnosis.
    pub fn response_observations(&self) -> CmResponseObservations {
        self.observations.snapshot()
    }

    pub fn config(&self) -> CmClientConfig {
        self.config
    }

    pub fn is_connected(&self) -> bool {
        self.link.is_connected()
    }

    pub fn pending_len(&self) -> usize {
        self.router.pending_len()
    }

    pub fn heartbeat_policy(&self) -> AsyncHeartbeatPolicy {
        self.heartbeat_policy
    }

    pub fn set_heartbeat_policy(
        &mut self,
        policy: AsyncHeartbeatPolicy,
    ) -> Result<(), AsyncCmClientError> {
        policy.validate()?;
        self.heartbeat_policy = policy;
        Ok(())
    }

    pub fn heartbeat_decision(&self) -> AsyncHeartbeatDecision {
        let now = Instant::now();
        if now.duration_since(self.last_received) >= self.heartbeat_policy.timeout {
            AsyncHeartbeatDecision::TimedOut
        } else if now.duration_since(self.last_sent) >= self.heartbeat_policy.interval {
            AsyncHeartbeatDecision::Send
        } else {
            AsyncHeartbeatDecision::Idle
        }
    }

    pub fn link(&self) -> &AsyncTcpLink<C> {
        &self.link
    }

    pub fn link_mut(&mut self) -> &mut AsyncTcpLink<C> {
        &mut self.link
    }

    pub async fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), AsyncCmClientError> {
        self.router.clear_pending();
        self.replayable_ids.clear();
        self.reset_connection_session();
        self.link.connect(endpoint).await?;
        self.reset_heartbeat();
        Ok(())
    }

    /// Connects through caller-provided candidates without probing the CM protocol.
    ///
    /// Candidates are attempted in the current [`CmDiscovery`] order. A successful physical
    /// connection resets that candidate's health, while transient connection failures are recorded
    /// before the next candidate is tried. This method never changes transport kinds, performs an
    /// implicit plaintext fallback, or replays pending requests.
    pub async fn connect_with_discovery(
        &mut self,
        discovery: &mut CmDiscovery,
        policy: DiscoveryConnectPolicy,
    ) -> Result<DiscoveryCandidate, AsyncCmDiscoveryError> {
        self.connect_with_discovery_at(discovery, policy, Duration::ZERO)
            .await
    }

    /// Connects through candidates eligible at a caller-provided monotonic time.
    pub async fn connect_with_discovery_at(
        &mut self,
        discovery: &mut CmDiscovery,
        policy: DiscoveryConnectPolicy,
        now: Duration,
    ) -> Result<DiscoveryCandidate, AsyncCmDiscoveryError> {
        policy.validate()?;
        if self.is_connected() || self.pending_len() != 0 {
            return Err(AsyncCmDiscoveryError::Busy {
                connected: self.is_connected(),
                pending: self.pending_len(),
            });
        }

        let candidates = {
            let ordered = discovery.ordered_at(now);
            let mut candidates = Vec::new();
            candidates
                .try_reserve(
                    ordered
                        .len()
                        .min(usize::try_from(policy.max_attempts).unwrap_or(0)),
                )
                .map_err(|_| {
                    AsyncCmDiscoveryError::Client(Box::new(AsyncCmClientError::AllocationFailed))
                })?;
            for candidate in ordered {
                // `ordered_at` is the single eligibility authority. In particular, an excluded candidate whose
                // bounded cooldown has expired is intentionally present here and must be attempted again; checking
                // the sticky health bit a second time would turn that cooldown back into a process-lifetime ban.
                candidates.push(candidate.clone());
                if candidates.len() >= usize::try_from(policy.max_attempts).unwrap_or(0) {
                    break;
                }
            }
            candidates
        };

        if candidates.is_empty() {
            return Err(AsyncCmDiscoveryError::NoEligibleCandidate);
        }

        let started_at = tokio::time::Instant::now();
        let candidate_count = candidates.len();
        let mut attempts = 0_u32;
        let mut last_failure: Option<AsyncCmDiscoveryError> = None;
        for (candidate_index, candidate) in candidates.into_iter().enumerate() {
            let elapsed = started_at.elapsed();
            let Some(remaining) = policy.overall_timeout.checked_sub(elapsed) else {
                self.close();
                return Err(AsyncCmDiscoveryError::DeadlineExceeded {
                    attempts,
                    candidate: last_failure.as_ref().and_then(discovery_error_candidate),
                });
            };
            if remaining.is_zero() {
                self.close();
                return Err(AsyncCmDiscoveryError::DeadlineExceeded {
                    attempts,
                    candidate: last_failure.as_ref().and_then(discovery_error_candidate),
                });
            }
            let remaining_candidates = candidate_count.saturating_sub(candidate_index);
            let attempt_timeout =
                remaining / u32::try_from(remaining_candidates).unwrap_or(u32::MAX);
            if attempt_timeout.is_zero() {
                self.close();
                return Err(AsyncCmDiscoveryError::DeadlineExceeded {
                    attempts,
                    candidate: last_failure.as_ref().and_then(discovery_error_candidate),
                });
            }

            let endpoint = candidate.endpoint().clone();
            attempts = attempts.saturating_add(1);
            match tokio::time::timeout(attempt_timeout, self.connect(&endpoint)).await {
                Ok(Ok(())) => {
                    discovery
                        .record_success(&endpoint)
                        .map_err(AsyncCmDiscoveryError::Discovery)?;
                    return Ok(candidate);
                }
                Err(_) => {
                    self.close();
                    discovery
                        .record_failure_at(
                            &endpoint,
                            DiscoveryFailure::ConnectTimeout,
                            now.saturating_add(started_at.elapsed()),
                        )
                        .map_err(AsyncCmDiscoveryError::Discovery)?;
                    if remaining_candidates == 1 {
                        return Err(AsyncCmDiscoveryError::DeadlineExceeded {
                            attempts,
                            candidate: Some(endpoint),
                        });
                    }
                    last_failure = Some(AsyncCmDiscoveryError::Candidate {
                        candidate: endpoint,
                        failure: DiscoveryFailure::ConnectTimeout,
                        source: Box::new(AsyncCmClientError::Link(AsyncTcpLinkError::Channel(
                            super::AsyncTcpChannelError::ConnectTimeout,
                        ))),
                    });
                }
                Ok(Err(error)) => {
                    self.close();
                    let Some(failure) = classify_connect_failure(&error) else {
                        return Err(AsyncCmDiscoveryError::Client(Box::new(error)));
                    };
                    discovery
                        .record_failure_at(
                            &endpoint,
                            failure,
                            now.saturating_add(started_at.elapsed()),
                        )
                        .map_err(AsyncCmDiscoveryError::Discovery)?;
                    let candidate_error = AsyncCmDiscoveryError::Candidate {
                        candidate: endpoint,
                        failure,
                        source: Box::new(error),
                    };
                    if !failure.is_failoverable() {
                        return Err(candidate_error);
                    }
                    last_failure = Some(candidate_error);
                }
            }
        }

        Err(last_failure.unwrap_or(AsyncCmDiscoveryError::NoEligibleCandidate))
    }

    pub fn close(&mut self) {
        self.link.close();
        self.router.clear_pending();
        self.replayable_ids.clear();
        self.reset_connection_session();
    }

    pub async fn send_typed_request(
        &mut self,
        message: &TypedMessage,
    ) -> Result<(RequestId, WireJobId), AsyncCmClientError> {
        self.send_typed_request_with_header_and_replay(
            message,
            ProtoHeaderFields::default(),
            ReplaySafety::Never,
        )
        .await
    }

    /// Sends a typed request and records whether the caller permits re-issuing it later.
    ///
    /// Only an explicit [`ReplaySafety::Idempotent`] request is recorded, and only after the payload
    /// reached the link. Recording never changes the wire bytes and never re-sends anything by
    /// itself; [`AsyncCmClient::abandon_pending`] hands the identities back to the caller.
    pub async fn send_typed_request_with_replay(
        &mut self,
        message: &TypedMessage,
        safety: ReplaySafety,
    ) -> Result<(RequestId, WireJobId), AsyncCmClientError> {
        self.send_typed_request_with_header_and_replay(
            message,
            ProtoHeaderFields::default(),
            safety,
        )
        .await
    }

    /// Sends a typed request with caller-selected bounded common-header fields.
    pub async fn send_typed_request_with_header(
        &mut self,
        message: &TypedMessage,
        fields: ProtoHeaderFields,
    ) -> Result<(RequestId, WireJobId), AsyncCmClientError> {
        self.send_typed_request_with_header_and_replay(message, fields, ReplaySafety::Never)
            .await
    }

    /// Sends a typed request with caller-selected header fields and an explicit replay decision.
    /// Fills in the session identity the pinned reference stamps on every outgoing message.
    ///
    /// A caller that set a field explicitly keeps it; the stored logon identity only fills gaps. Until
    /// a logon response has been seen there is nothing to stamp, so pre-logon traffic is unchanged.
    fn stamp_session_identity(&self, fields: &mut ProtoHeaderFields) {
        if fields.steam_id.is_none() {
            fields.steam_id = self.session_steam_id;
        }
        if fields.client_session_id.is_none() {
            fields.client_session_id = self.session_client_id;
        }
    }

    /// Remembers the session identity a logon response delivered.
    fn remember_session_identity(&mut self, steam_id: Option<u64>, client_session_id: Option<i32>) {
        self.session_steam_id = steam_id.filter(|value| *value != 0);
        self.session_client_id = client_session_id;
    }

    pub async fn send_typed_request_with_header_and_replay(
        &mut self,
        message: &TypedMessage,
        mut fields: ProtoHeaderFields,
        safety: ReplaySafety,
    ) -> Result<(RequestId, WireJobId), AsyncCmClientError> {
        self.ensure_session_alive()?;
        let (emsg_value, body) = super::encode_proto_body(message, self.config.proto_limits)?;
        let emsg = EMsg::new(emsg_value);
        let job = self.allocate_wire_job()?;
        let request_id = self.router.register(emsg)?;
        fields.source_job = job;
        self.stamp_session_identity(&mut fields);
        let mut pending = PendingRequestGuard::new(&mut self.router, request_id);
        let payload =
            encode_protobuf_message_with_header(emsg, &fields, &body, self.config.message_limits)?;
        pending.bind_job(job)?;
        self.link.send_payload(&payload).await?;
        self.last_sent = Instant::now();
        pending.disarm();
        if safety.is_replayable() {
            // Recorded only after the payload reached the link, so a failed send never leaves a
            // replay identity behind.
            self.replayable_ids.insert(request_id);
        }
        Ok((request_id, job))
    }

    /// Returns the pending requests the caller marked as safe to re-issue, in ascending order.
    pub fn replayable_requests(&self) -> Vec<RequestId> {
        self.replayable_ids.iter().copied().collect()
    }

    /// Abandons every pending request and reports how they were classified.
    ///
    /// Correlation state is cleared, so a caller that wants to continue must re-issue idempotent
    /// operations itself after re-logon. This method never re-sends anything and never retains
    /// payload bytes, endpoints, or secrets.
    pub fn abandon_pending(&mut self) -> PendingDisposition {
        let replayable = self.replayable_ids.iter().copied().collect::<Vec<_>>();
        self.replayable_ids.clear();
        let dropped = self.router.clear_pending();
        PendingDisposition {
            other_pending: dropped.saturating_sub(replayable.len()),
            replayable,
        }
    }

    async fn send_protobuf_request_with_header(
        &mut self,
        emsg: EMsg,
        mut fields: ProtoHeaderFields,
        body: &[u8],
    ) -> Result<(RequestId, WireJobId), AsyncCmClientError> {
        let body_length =
            u64::try_from(body.len()).map_err(|_| AsyncCmClientError::AllocationFailed)?;
        if body_length > self.config.proto_limits.max_field_bytes {
            return Err(ProtoError::FieldTooLarge {
                length: body_length,
                limit: self.config.proto_limits.max_field_bytes,
            }
            .into());
        }
        let job = self.allocate_wire_job()?;
        let request_id = self.router.register(emsg)?;
        fields.source_job = job;
        self.stamp_session_identity(&mut fields);
        let mut pending = PendingRequestGuard::new(&mut self.router, request_id);
        let payload =
            encode_protobuf_message_with_header(emsg, &fields, body, self.config.message_limits)?;
        pending.bind_job(job)?;
        self.link.send_payload(&payload).await?;
        self.last_sent = Instant::now();
        pending.disarm();
        Ok((request_id, job))
    }

    /// Sends the connection heartbeat without creating a request correlation entry.
    pub async fn send_heartbeat(&mut self, send_reply: bool) -> Result<(), AsyncCmClientError> {
        let payload = encode_client_heartbeat(
            &ProtoHeaderFields::default(),
            ClientHeartbeat { send_reply },
            self.config.message_limits,
        )?;
        let mut operation = ClientOperationGuard::new(
            &mut self.link,
            &mut self.router,
            &mut self.replayable_ids,
            &mut self.observations,
        );
        operation.link().send_payload(&payload).await?;
        operation.disarm();
        self.last_sent = Instant::now();
        Ok(())
    }

    /// Waits for service traffic while keeping the connection heartbeat live.
    ///
    /// A service method owns the mutable client while it waits for its correlated answer, so an external
    /// maintenance call cannot acquire the client to send a due heartbeat. Slice that wait at the next heartbeat
    /// deadline and send from the owning operation instead. `None` means the caller's own request deadline won.
    async fn receive_service_traffic(
        &mut self,
        max_wait: Duration,
    ) -> Result<Option<Vec<AsyncReceivedCmMessage>>, AsyncCmClientError> {
        let started = Instant::now();
        loop {
            match self.heartbeat_decision() {
                AsyncHeartbeatDecision::TimedOut => {
                    self.close();
                    return Err(AsyncCmClientError::HeartbeatTimedOut);
                }
                AsyncHeartbeatDecision::Send => self.send_heartbeat(true).await?,
                AsyncHeartbeatDecision::Idle => {}
            }
            let remaining = max_wait.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Ok(None);
            }
            let until_heartbeat = self
                .heartbeat_policy
                .interval
                .saturating_sub(self.last_sent.elapsed());
            let wait = remaining.min(until_heartbeat);
            if wait.is_zero() {
                continue;
            }
            let received = self.receive_typed_for(wait).await?;
            if !received.is_empty() {
                return Ok(Some(received));
            }
        }
    }

    /// Sends a periodic heartbeat or closes the connection after a liveness timeout.
    pub async fn poll_heartbeat(&mut self) -> Result<AsyncHeartbeatDecision, AsyncCmClientError> {
        match self.heartbeat_decision() {
            AsyncHeartbeatDecision::Idle => Ok(AsyncHeartbeatDecision::Idle),
            AsyncHeartbeatDecision::TimedOut => {
                self.close();
                Err(AsyncCmClientError::HeartbeatTimedOut)
            }
            AsyncHeartbeatDecision::Send => {
                self.send_heartbeat(true).await?;
                Ok(AsyncHeartbeatDecision::Send)
            }
        }
    }

    /// Sends the first anonymous CM logon request.
    pub async fn send_anonymous_logon(
        &mut self,
        protocol_version: u32,
    ) -> Result<(), AsyncCmClientError> {
        self.reset_connection_session();
        // Steam's anonymous client logon carries the anonymous SteamID in the common protobuf
        // header. The channel-encryption protocol version is separate from this client version.
        let message =
            TypedMessage::ClientLogon(super::ProtoClientLogon::anonymous(protocol_version));
        let (_, body) = super::encode_proto_body(&message, self.config.proto_limits)?;
        let payload = encode_protobuf_message_with_header(
            EMsg::new(super::message_ids::CLIENT_LOGON).with_protobuf(true),
            &ProtoHeaderFields {
                steam_id: Some(0x01a0_0000_0000_0000),
                client_session_id: Some(0),
                ..ProtoHeaderFields::default()
            },
            &body,
            self.config.message_limits,
        )?;
        let mut operation = ClientOperationGuard::new(
            &mut self.link,
            &mut self.router,
            &mut self.replayable_ids,
            &mut self.observations,
        );
        operation.link().send_payload(&payload).await?;
        operation.disarm();
        self.last_sent = Instant::now();
        Ok(())
    }

    /// Sends the uncorrelated ClientHello required immediately after CM transport setup.
    pub async fn send_client_hello(
        &mut self,
        protocol_version: u32,
    ) -> Result<(), AsyncCmClientError> {
        let message = TypedMessage::ClientHello(ProtoClientHello::new(protocol_version));
        let (_, body) = super::encode_proto_body(&message, self.config.proto_limits)?;
        let emsg = EMsg::new(super::message_ids::CLIENT_HELLO).with_protobuf(true);
        let payload = encode_protobuf_message_with_header(
            emsg,
            &ProtoHeaderFields::default(),
            &body,
            self.config.message_limits,
        )?;
        let mut operation = ClientOperationGuard::new(
            &mut self.link,
            &mut self.router,
            &mut self.replayable_ids,
            &mut self.observations,
        );
        operation.link().send_payload(&payload).await?;
        operation.disarm();
        self.last_sent = Instant::now();
        Ok(())
    }

    /// Sends anonymous logon and waits for its correlated typed response.
    ///
    /// Connection heartbeats received while waiting are handled by [`Self::receive_typed`].
    /// A remote non-success EResult is returned as data so callers can apply their own session
    /// policy without losing the wire result.
    pub async fn anonymous_logon(
        &mut self,
        protocol_version: u32,
    ) -> Result<AnonymousLogonResult, AsyncCmClientError> {
        self.send_anonymous_logon(protocol_version).await?;
        loop {
            for received in self.receive_typed().await? {
                let AsyncReceivedCmMessage { typed, routed: _ } = received;
                let expected =
                    EMsg::new(super::message_ids::CLIENT_LOGON_RESPONSE).with_protobuf(true);
                let Some(response_message) = find_typed_message(&typed, expected) else {
                    continue;
                };
                let TypedMessage::ClientLogonResponse(response) = &response_message.body else {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: response_message.emsg,
                    });
                };
                let result = AnonymousLogonResult {
                    eresult: response
                        .eresult
                        .unwrap_or(AnonymousLogonResult::DEFAULT_ERESULT),
                    steam_id: response_message.header.steam_id,
                    client_session_id: response_message.header.client_session_id,
                    routing_app_id: response_message.header.routing_app_id,
                    cell_id: response.cell_id,
                    client_supplied_steam_id: response.client_supplied_steam_id,
                    client_instance_id: response.client_instance_id,
                    heartbeat_seconds: response.heartbeat_seconds,
                    legacy_out_of_game_heartbeat_seconds: response
                        .legacy_out_of_game_heartbeat_seconds,
                    vanity_url: response
                        .vanity_url
                        .clone()
                        .filter(|vanity| !vanity.is_empty()),
                };
                self.remember_session_identity(
                    anonymous_session_steam_id(result.steam_id, result.client_supplied_steam_id),
                    result.client_session_id,
                );
                return Ok(result);
            }
        }
    }

    /// Returns a handle to the last unified-service request's progress.
    ///
    /// The handle is a plain mutex around a bounded record, so reading it can never block behind the request
    /// being observed.
    pub fn service_wait_progress(&self) -> Arc<Mutex<ServiceWaitProgress>> {
        Arc::clone(&self.service_wait)
    }

    /// Sends one bounded legacy unified-service request and waits for its correlated response.
    ///
    /// The method body is opaque to the CM layer. Authentication and other service clients own
    /// the schema-specific request/response codecs while this function owns framing, Job IDs,
    /// response identity, heartbeat handling, and pending-request cleanup.
    pub async fn service_method(
        &mut self,
        method_name: &str,
        serialized_method: &[u8],
    ) -> Result<ServiceMethodResponse, AsyncCmClientError> {
        if method_name.is_empty()
            || method_name.len() > 256
            || method_name.chars().any(char::is_control)
        {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let serialized_length = u64::try_from(serialized_method.len())
            .map_err(|_| AsyncCmClientError::AllocationFailed)?;
        if serialized_length > self.config.proto_limits.max_field_bytes {
            return Err(ProtoError::FieldTooLarge {
                length: serialized_length,
                limit: self.config.proto_limits.max_field_bytes,
            }
            .into());
        }
        let request =
            TypedMessage::ClientServiceMethodLegacy(super::ProtoClientServiceMethodLegacy {
                method_name: Some(method_name.to_owned()),
                serialized_method: Some(serialized_method.to_vec()),
                is_notification: Some(false),
            });
        let (request_id, _) = self.send_typed_request(&request).await?;
        let started = Instant::now();
        let mut last_progress = started;
        let mut seen_messages = 0_u32;
        let mut emsg_samples: Vec<u32> = Vec::new();
        loop {
            if last_progress.elapsed() >= self.config.service_method_timeout {
                // The transport read deadline bounds one read, not the request: a CM that keeps sending
                // unrelated traffic never trips it, so a request whose answer never arrives would wait
                // forever. This is the bound that makes such a request fail with something to look at.
                return Err(AsyncCmClientError::ServiceMethodTimeout {
                    waited_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    messages: seen_messages,
                    emsg_samples,
                });
            }
            let remaining = self
                .config
                .service_method_timeout
                .saturating_sub(last_progress.elapsed());
            let Some(received_messages) = self.receive_service_traffic(remaining).await? else {
                return Err(AsyncCmClientError::ServiceMethodTimeout {
                    waited_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    messages: seen_messages,
                    emsg_samples,
                });
            };
            for received in received_messages {
                seen_messages = seen_messages.saturating_add(1);
                if emsg_samples.len() < 8 {
                    emsg_samples.push(received.typed.emsg.value());
                }
                // The service's job life cycle arrives on the same Job ID as the answer. A heartbeat means
                // the job is still alive, so this request's own deadline rests rather than being spent on a
                // call the service is actively keeping open; a destination-job failure means no answer is
                // coming at all, so the request fails now instead of waiting for its deadline.
                if let RouteOutcome::JobHeartbeat {
                    request_id: beating,
                    ..
                } = &received.routed
                {
                    if *beating == request_id {
                        last_progress = Instant::now();
                    }
                    continue;
                }
                if let RouteOutcome::JobFailed {
                    request_id: failed,
                    job,
                } = &received.routed
                {
                    if *failed == request_id {
                        return Err(AsyncCmClientError::ServiceJobFailed { job: job.get() });
                    }
                    continue;
                }
                let RouteOutcome::Completed {
                    request_id: completed,
                    response_emsg,
                    ..
                } = received.routed
                else {
                    continue;
                };
                if completed != request_id {
                    continue;
                }
                let expected = EMsg::new(super::message_ids::CLIENT_SERVICE_METHOD_LEGACY_RESPONSE)
                    .with_protobuf(true);
                if response_emsg != expected {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: response_emsg,
                    });
                }
                let result = received.typed.header.result;
                let TypedMessage::ClientServiceMethodLegacyResponse(response) = received.typed.body
                else {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: received.typed.emsg,
                    });
                };
                let actual = response.method_name.unwrap_or_default();
                if actual != method_name {
                    return Err(AsyncCmClientError::ServiceMethodNameMismatch {
                        expected: method_name.to_owned(),
                        actual,
                    });
                }
                if result != Some(1) {
                    return Err(AsyncCmClientError::ServiceMethodFailed { result });
                }
                return Ok(ServiceMethodResponse {
                    result: Some(result.unwrap_or(2)),
                    body: response.serialized_method_response.unwrap_or_default(),
                });
            }
        }
    }

    /// Sends an unauthenticated standard Unified Service request.
    ///
    /// Authentication service calls use EMsg 9804 with the method name in the common protobuf
    /// header and the method-specific protobuf directly as the body. Steam answers with EMsg 147
    /// and the same direct body shape. The legacy 5594/5595 wrapper remains available through
    /// [`Self::service_method`] for callers that explicitly need that older family.
    async fn service_method_non_authed(
        &mut self,
        method_name: &str,
        body: &[u8],
    ) -> Result<ServiceMethodResponse, AsyncCmClientError> {
        self.service_method_standard(
            method_name,
            body,
            EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT_NON_AUTHED)
                .with_protobuf(true),
        )
        .await
    }

    async fn service_method_standard(
        &mut self,
        method_name: &str,
        body: &[u8],
        request_emsg: EMsg,
    ) -> Result<ServiceMethodResponse, AsyncCmClientError> {
        self.service_method_standard_with_timeout(
            method_name,
            body,
            request_emsg,
            self.config.service_method_timeout,
            true,
        )
        .await
    }

    /// Sends one standard Unified Service request under an operation-specific deadline.
    ///
    /// Long-running jobs may let their own heartbeat extend the idle deadline. Interactive reads pass false so
    /// a service heartbeat cannot turn a short UI bound into a thirty-second head-of-line stall.
    async fn service_method_standard_with_timeout(
        &mut self,
        method_name: &str,
        body: &[u8],
        request_emsg: EMsg,
        service_method_timeout: Duration,
        heartbeat_extends_deadline: bool,
    ) -> Result<ServiceMethodResponse, AsyncCmClientError> {
        if method_name.is_empty()
            || method_name.len() > 256
            || method_name.chars().any(char::is_control)
        {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body_length =
            u64::try_from(body.len()).map_err(|_| AsyncCmClientError::AllocationFailed)?;
        if body_length > self.config.proto_limits.max_field_bytes {
            return Err(ProtoError::FieldTooLarge {
                length: body_length,
                limit: self.config.proto_limits.max_field_bytes,
            }
            .into());
        }
        // The record is published before the send and updated while waiting, so a caller watching it can tell
        // a request that was never sent from one that was sent and is waiting for an answer nobody sends. The
        // transport read deadline bounds one read rather than the request, and a CM that keeps sending
        // unrelated traffic never trips it, so the request needs a deadline of its own.
        let started = Instant::now();
        let mut last_progress = started;
        let mut seen_messages = 0_u32;
        let mut emsg_samples: Vec<u32> = Vec::new();
        let service_wait = Arc::clone(&self.service_wait);
        let publish = |sent: bool, seen: u32, samples: &[u32], timed_out: bool| {
            if let Ok(mut progress) = service_wait.lock() {
                *progress = ServiceWaitProgress {
                    method: Some(method_name.to_owned()),
                    stage: Some("awaiting_answer".to_owned()),
                    sent,
                    waited_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    messages: seen,
                    emsg_samples: samples.to_vec(),
                    timed_out,
                };
            }
        };
        publish(false, 0, &[], false);
        let (request_id, _) = self
            .send_protobuf_request_with_header(
                request_emsg,
                ProtoHeaderFields {
                    target_job_name: Some(method_name.to_owned()),
                    ..ProtoHeaderFields::default()
                },
                body,
            )
            .await?;
        publish(true, 0, &[], false);
        loop {
            let elapsed = if heartbeat_extends_deadline {
                last_progress.elapsed()
            } else {
                started.elapsed()
            };
            if elapsed >= service_method_timeout {
                publish(true, seen_messages, &emsg_samples, true);
                return Err(AsyncCmClientError::ServiceMethodTimeout {
                    waited_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    messages: seen_messages,
                    emsg_samples,
                });
            }
            let remaining = service_method_timeout.saturating_sub(elapsed);
            let Some(received) = self.receive_service_traffic(remaining).await? else {
                publish(true, seen_messages, &emsg_samples, true);
                return Err(AsyncCmClientError::ServiceMethodTimeout {
                    waited_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    messages: seen_messages,
                    emsg_samples,
                });
            };
            for received in received {
                seen_messages = seen_messages.saturating_add(1);
                if emsg_samples.len() < 8 {
                    emsg_samples.push(received.typed.emsg.value());
                }
                publish(true, seen_messages, &emsg_samples, false);
                // A long job may opt into heartbeat-extended idle time. Interactive reads use a strict total
                // bound instead; both still fail immediately when the service says no answer is coming.
                if let RouteOutcome::JobHeartbeat {
                    request_id: beating,
                    ..
                } = &received.routed
                {
                    if heartbeat_extends_deadline && *beating == request_id {
                        last_progress = Instant::now();
                    }
                    continue;
                }
                if let RouteOutcome::JobFailed {
                    request_id: failed,
                    job,
                } = &received.routed
                {
                    if *failed == request_id {
                        return Err(AsyncCmClientError::ServiceJobFailed { job: job.get() });
                    }
                    continue;
                }
                let RouteOutcome::Completed {
                    request_id: completed,
                    response_emsg,
                    ..
                } = received.routed
                else {
                    continue;
                };
                if completed != request_id {
                    continue;
                }
                let expected =
                    EMsg::new(super::message_ids::SERVICE_METHOD_RESPONSE).with_protobuf(true);
                if response_emsg != expected {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: response_emsg,
                    });
                }
                let actual_method = received
                    .typed
                    .header
                    .target_job_name
                    .clone()
                    .unwrap_or_default();
                if actual_method != method_name {
                    return Err(AsyncCmClientError::ServiceMethodNameMismatch {
                        expected: method_name.to_owned(),
                        actual: actual_method,
                    });
                }
                let result = received.typed.header.result.or(Some(2));
                if result != Some(1) {
                    return Err(AsyncCmClientError::ServiceMethodFailed { result });
                }
                let TypedCmMessage {
                    body: TypedMessage::Unknown { body, .. },
                    ..
                } = received.typed
                else {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: response_emsg,
                    });
                };
                return Ok(ServiceMethodResponse { result, body });
            }
        }
    }

    /// Calls `Authentication.GetPasswordRSAPublicKey#1`.
    pub async fn get_password_rsa_public_key(
        &mut self,
        account_name: &str,
    ) -> Result<GetPasswordRsaPublicKeyResponse, AsyncCmClientError> {
        let body = GetPasswordRsaPublicKeyRequest {
            account_name: Some(account_name.to_owned()),
        }
        .encode(self.config.proto_limits)?;
        let response = self
            .service_method_non_authed("Authentication.GetPasswordRSAPublicKey#1", &body)
            .await?;
        Ok(GetPasswordRsaPublicKeyResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Calls `Authentication.BeginAuthSessionViaCredentials#1`.
    pub async fn begin_auth_session_via_credentials(
        &mut self,
        request: &BeginAuthSessionViaCredentialsRequest,
    ) -> Result<BeginAuthSessionViaCredentialsResponse, AsyncCmClientError> {
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_non_authed("Authentication.BeginAuthSessionViaCredentials#1", &body)
            .await?;
        Ok(BeginAuthSessionViaCredentialsResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Calls `Authentication.UpdateAuthSessionWithSteamGuardCode#1`.
    pub async fn update_auth_session_with_steam_guard_code(
        &mut self,
        request: &UpdateAuthSessionWithSteamGuardCodeRequest,
    ) -> Result<UpdateAuthSessionWithSteamGuardCodeResponse, AsyncCmClientError> {
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_non_authed(
                "Authentication.UpdateAuthSessionWithSteamGuardCode#1",
                &body,
            )
            .await?;
        Ok(UpdateAuthSessionWithSteamGuardCodeResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Calls `Authentication.PollAuthSessionStatus#1`.
    pub async fn poll_auth_session_status(
        &mut self,
        request: &PollAuthSessionStatusRequest,
    ) -> Result<PollAuthSessionStatusResponse, AsyncCmClientError> {
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_non_authed("Authentication.PollAuthSessionStatus#1", &body)
            .await?;
        Ok(PollAuthSessionStatusResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Logs into the CM using an access token obtained from the Authentication service.
    ///
    /// The token is only ever obtained from a persistent auth session ([`SessionPersistence::Persistent`] on
    /// `BeginAuthSessionViaCredentials`), and Steam pairs the two: the reference client sends the same
    /// remember-password value it used for the auth session, and its sample states that a persistent session
    /// "must" be matched here for the token logon to work correctly. Sending `false` next to a persistent
    /// session is the one combination the reference never produces.
    ///
    /// The common header always names an account, even when only the account *name* and the token are known -
    /// see [`header_steam_id`].
    pub async fn access_token_logon(
        &mut self,
        account_name: &str,
        access_token: super::ProtoSecretString,
        steam_id: Option<u64>,
        cell_id: Option<u32>,
        machine_id: Option<Vec<u8>>,
        protocol_version: u32,
    ) -> Result<AnonymousLogonResult, AsyncCmClientError> {
        self.reset_connection_session();
        let request = TypedMessage::ClientLogon(super::ProtoClientLogon {
            account_name: Some(account_name.to_owned()),
            cell_id,
            access_token: Some(access_token),
            machine_id,
            should_remember_password: Some(true),
            client_language: Some("english".to_owned()),
            supports_rate_limit_response: Some(true),
            ..super::ProtoClientLogon::anonymous(protocol_version)
        });
        let (request_id, _) = self
            .send_typed_request_with_header(
                &request,
                ProtoHeaderFields {
                    steam_id: Some(header_steam_id(steam_id)),
                    client_session_id: Some(0),
                    ..ProtoHeaderFields::default()
                },
            )
            .await?;
        self.wait_for_logon_response(request_id).await
    }

    /// Requests and validates the authenticated account's 32-byte key for one Depot.
    pub async fn get_depot_decryption_key(
        &mut self,
        app_id: u32,
        depot_id: u32,
    ) -> Result<[u8; 32], AsyncCmClientError> {
        if app_id == 0 || depot_id == 0 {
            return Err(AsyncCmClientError::InvalidDepotKeyRequest);
        }
        let request =
            TypedMessage::ClientGetDepotDecryptionKey(super::ProtoClientGetDepotDecryptionKey {
                depot_id: Some(depot_id),
                app_id: Some(app_id),
            });
        let (request_id, _) = self.send_typed_request(&request).await?;
        loop {
            for received in self.receive_typed().await? {
                let RouteOutcome::Completed {
                    request_id: completed,
                    response_emsg,
                    ..
                } = received.routed
                else {
                    continue;
                };
                if completed != request_id {
                    continue;
                }
                let expected =
                    EMsg::new(super::message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE)
                        .with_protobuf(true);
                if response_emsg != expected {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: response_emsg,
                    });
                }
                let TypedMessage::ClientGetDepotDecryptionKeyResponse(response) =
                    received.typed.body
                else {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: received.typed.emsg,
                    });
                };
                return validate_depot_key_response(depot_id, response);
            }
        }
    }

    /// Returns the authenticated account's package license list.
    ///
    /// Steam pushes `ClientLicenseList` rather than answering a request: the pinned reference has no
    /// license request method, its callback is documented as firing during logon, and the locked schema
    /// contains no `ClientGetLicenses` EMsg. The list captured during logon is returned when present;
    /// otherwise this waits for the push under the channel's read timeout, sending nothing.
    pub async fn get_licenses(
        &mut self,
    ) -> Result<Vec<super::ProtoClientLicense>, AsyncCmClientError> {
        if let Some(licenses) = self.pushed_licenses.as_ref() {
            return Ok(licenses.clone());
        }
        let expected = EMsg::new(super::message_ids::CLIENT_LICENSE_LIST).with_protobuf(true);
        loop {
            for received in self.receive_typed().await? {
                let Some(license_message) = find_typed_message(&received.typed, expected) else {
                    continue;
                };
                let TypedMessage::ClientLicenseList(response) = &license_message.body else {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: received.typed.emsg,
                    });
                };
                let result = response.eresult.unwrap_or(2);
                if result != 1 {
                    return Err(AsyncCmClientError::LicenseListFailed { result });
                }
                let licenses = normalize_license_list(response.licenses.clone())?;
                self.pushed_licenses = Some(licenses.clone());
                return Ok(licenses);
            }
        }
    }

    /// Calls `ContentServerDirectory.GetManifestRequestCode#1` and validates its non-zero code.
    pub async fn get_manifest_request_code(
        &mut self,
        app_id: u32,
        depot_id: u32,
        manifest_id: u64,
    ) -> Result<u64, AsyncCmClientError> {
        validate_manifest_request(app_id, depot_id, manifest_id)?;
        let body = ProtoGetManifestRequestCodeRequest {
            app_id: Some(app_id),
            depot_id: Some(depot_id),
            manifest_id: Some(manifest_id),
            // The branch names which manifest the code is issued for. This path only ever requests the
            // public/default branch, and the service treats an absent branch as public. The pinned
            // reference nulls the branch when it equals "public", so the field is omitted from the
            // wire, and the Android reference backend likewise sends only the app, depot and manifest
            // ids. Sending "public" explicitly is therefore not what the reference does.
            app_branch: None,
            ..ProtoGetManifestRequestCodeRequest::default()
        }
        .encode(self.config.proto_limits)?;
        let response = self
            .service_method("ContentServerDirectory.GetManifestRequestCode#1", &body)
            .await?;
        let response =
            ProtoGetManifestRequestCodeResponse::decode(&response.body, self.config.proto_limits)?;
        response
            .manifest_request_code
            .filter(|code| *code != 0)
            .ok_or(AsyncCmClientError::InvalidManifestRequestCode)
    }

    /// Calls `ContentServerDirectory.GetCDNAuthToken#1` and validates its secret and expiry.
    pub async fn get_cdn_auth_token(
        &mut self,
        app_id: u32,
        depot_id: u32,
        host_name: &str,
    ) -> Result<(super::ProtoSecretString, u32), AsyncCmClientError> {
        validate_cdn_auth_request(app_id, depot_id, host_name)?;
        let body = ProtoGetCdnAuthTokenRequest {
            depot_id: Some(depot_id),
            host_name: Some(host_name.to_owned()),
            app_id: Some(app_id),
        }
        .encode(self.config.proto_limits)?;
        let response = self
            .service_method("ContentServerDirectory.GetCDNAuthToken#1", &body)
            .await?;
        let response =
            ProtoGetCdnAuthTokenResponse::decode(&response.body, self.config.proto_limits)?;
        let token = response
            .token
            .filter(|token| !token.expose_secret().is_empty());
        match (token, response.expiration_time.filter(|value| *value != 0)) {
            (Some(token), Some(expiration_time)) => Ok((token, expiration_time)),
            _ => Err(AsyncCmClientError::InvalidCdnAuthToken),
        }
    }

    /// Calls `ContentServerDirectory.GetServersForSteamPipe#1` with bounded candidate output.
    pub async fn get_content_servers(
        &mut self,
        cell_id: u32,
        max_servers: u32,
    ) -> Result<Vec<super::ProtoContentServerInfo>, AsyncCmClientError> {
        if max_servers == 0 || max_servers > 256 {
            return Err(AsyncCmClientError::InvalidContentServerRequest);
        }
        let body = ProtoGetServersForSteamPipeRequest {
            cell_id: Some(cell_id),
            max_servers: Some(max_servers),
        }
        .encode(self.config.proto_limits)?;
        let response = self
            .service_method("ContentServerDirectory.GetServersForSteamPipe#1", &body)
            .await?;
        let response =
            ProtoGetServersForSteamPipeResponse::decode(&response.body, self.config.proto_limits)?;
        let count = u32::try_from(response.servers.len()).unwrap_or(u32::MAX);
        if count > max_servers {
            return Err(AsyncCmClientError::ContentServerListTooLarge {
                actual: u64::from(count),
                limit: max_servers,
            });
        }
        Ok(response.servers)
    }

    /// Requests one App and/or Package PICS access token set using the legacy protobuf EMsg pair.
    pub async fn get_pics_access_tokens(
        &mut self,
        package_ids: &[u32],
        app_ids: &[u32],
    ) -> Result<ProtoPicsAccessTokenResponse, AsyncCmClientError> {
        validate_pics_ids(package_ids, app_ids)?;
        let response = self
            .get_pics_access_tokens_unvalidated(package_ids, app_ids)
            .await?;
        validate_pics_response(&response, package_ids, app_ids)?;
        Ok(response)
    }

    /// Requests PICS access tokens while preserving denied/missing entries for a bounded caller.
    pub async fn get_pics_access_tokens_unvalidated(
        &mut self,
        package_ids: &[u32],
        app_ids: &[u32],
    ) -> Result<ProtoPicsAccessTokenResponse, AsyncCmClientError> {
        validate_pics_ids(package_ids, app_ids)?;
        let request = TypedMessage::PicsAccessTokenRequest(ProtoPicsAccessTokenRequest {
            package_ids: package_ids.to_vec(),
            app_ids: app_ids.to_vec(),
        });
        let (request_id, _) = self.send_typed_request(&request).await?;
        loop {
            for received in self.receive_typed().await? {
                let RouteOutcome::Completed {
                    request_id: completed,
                    response_emsg,
                    ..
                } = received.routed
                else {
                    continue;
                };
                if completed != request_id {
                    continue;
                }
                let expected = EMsg::new(super::message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE)
                    .with_protobuf(true);
                if response_emsg != expected {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: response_emsg,
                    });
                }
                let TypedMessage::PicsAccessTokenResponse(response) = received.typed.body else {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: received.typed.emsg,
                    });
                };
                return Ok(response);
            }
        }
    }

    /// Requests bounded PICS product-info envelopes. Product-specific buffers remain opaque.
    pub async fn get_pics_product_info(
        &mut self,
        app_ids: &[u32],
        package_ids: &[u32],
        app_tokens: &[u64],
        package_tokens: &[u64],
    ) -> Result<ProtoPicsProductInfoResponse, AsyncCmClientError> {
        validate_product_info_ids(app_ids, package_ids, app_tokens, package_tokens)?;
        let apps = app_ids
            .iter()
            .zip(app_tokens)
            .map(|(app_id, token)| ProtoPicsProductAppInfoRequest {
                app_id: *app_id,
                access_token: ProtoSecretU64::new(*token),
                only_public_obsolete: Some(false),
            })
            .collect();
        let packages = package_ids
            .iter()
            .zip(package_tokens)
            .map(|(package_id, token)| ProtoPicsProductPackageInfoRequest {
                package_id: *package_id,
                access_token: ProtoSecretU64::new(*token),
            })
            .collect();
        let request = TypedMessage::PicsProductInfoRequest(ProtoPicsProductInfoRequest {
            packages,
            apps,
            meta_data_only: Some(false),
            num_prev_failed: None,
            supports_package_tokens_obsolete: None,
            sequence_number: None,
            single_response: None,
        });
        self.request_pics_product_info(&request).await
    }

    /// Reads Workshop item details through `PublishedFile.GetDetails#1`.
    ///
    /// The request and response are the bounded codecs in `sc-proto`; this function owns only the method
    /// name, the framing family and the correlation, so a schema change is reviewed in one place.
    pub async fn published_file_get_details(
        &mut self,
        request: &ProtoPublishedFileGetDetailsRequest,
    ) -> Result<ProtoPublishedFileGetDetailsResponse, AsyncCmClientError> {
        if request.published_file_ids.is_empty() {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard_with_timeout(
                "PublishedFile.GetDetails#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
                published_file_get_details_timeout(self.config.service_method_timeout),
                false,
            )
            .await?;
        Ok(ProtoPublishedFileGetDetailsResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Searches Workshop items through `PublishedFile.QueryFiles#1`.
    ///
    /// The request and response are the bounded codecs in `sc-proto`; the ranking constant comes from the
    /// generated `EPublishedFileQueryType` members rather than a number written here.
    pub async fn published_file_query_files(
        &mut self,
        request: &ProtoPublishedFileQueryFilesRequest,
    ) -> Result<ProtoPublishedFileQueryFilesResponse, AsyncCmClientError> {
        if request.num_per_page == 0 {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard_with_timeout(
                "PublishedFile.QueryFiles#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
                interactive_service_timeout(
                    self.config.service_method_timeout,
                    PUBLISHED_FILE_QUERY_FILES_TIMEOUT,
                ),
                false,
            )
            .await?;
        Ok(ProtoPublishedFileQueryFilesResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Subscribes to or unsubscribes from one item.
    ///
    /// The service has two methods that take the same body, so the direction is which method is called, not a
    /// field. The response carries no fields this SDK reads, so a success is the empty answer.
    pub async fn published_file_set_subscribed(
        &mut self,
        published_file_id: u64,
        subscribed: bool,
    ) -> Result<(), AsyncCmClientError> {
        if published_file_id == 0 {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let request = ProtoPublishedFileSubscribeRequest {
            published_file_id,
            // Name the account's ordinary subscription list explicitly. Omitting the field lets the service
            // accept the request without applying it to the list queried by GetUserFiles/AreFilesInSubscriptionList.
            list_type: Some(crate::SUBSCRIPTION_LIST_TYPE),
            notify_client: true,
        };
        let body = request.encode(self.config.proto_limits)?;
        let method = if subscribed {
            "PublishedFile.Subscribe#1"
        } else {
            "PublishedFile.Unsubscribe#1"
        };
        self.service_method_standard(
            method,
            &body,
            EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
        )
        .await?;
        Ok(())
    }

    /// Lists one account's Workshop files through `PublishedFile.GetUserFiles#1`.
    ///
    /// A zero `app_id` omits the App field, which is the service's own scope rather than a guessed App;
    /// this is how the author and personal reads are addressed when the host names no App.
    /// Asks whether the account's own list holds the named items.
    ///
    /// `PublishedFileDetails` carries counts of other accounts, never the caller's own state, so this is the
    /// call that answers "is this item in my subscriptions?". The list is named by the request's own
    /// `listtype`, and the answer is one record per requested item, so a caller reads exactly the items it
    /// asked about and never a default.
    pub async fn published_file_subscription_list(
        &mut self,
        request: &ProtoPublishedFileSubscriptionListRequest,
    ) -> Result<ProtoPublishedFileSubscriptionListResponse, AsyncCmClientError> {
        if request.published_file_ids.is_empty() {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard(
                "PublishedFile.AreFilesInSubscriptionList#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
            )
            .await?;
        Ok(ProtoPublishedFileSubscriptionListResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Reads the app relationships one item has, which is where this account's favourite travels.
    ///
    /// The request names only the item; each entry in the answer names the App and the relationship, so the
    /// caller decides which App's favourite it is reading rather than this call assuming one.
    pub async fn published_file_app_relationships(
        &mut self,
        request: &ProtoPublishedFileAppRelationshipsRequest,
    ) -> Result<ProtoPublishedFileAppRelationshipsResponse, AsyncCmClientError> {
        if request.published_file_id == 0 {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard(
                "PublishedFile.GetAppRelationships#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
            )
            .await?;
        Ok(ProtoPublishedFileAppRelationshipsResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    pub async fn published_file_get_user_files(
        &mut self,
        request: &ProtoPublishedFileGetUserFilesRequest,
    ) -> Result<ProtoPublishedFileGetUserFilesResponse, AsyncCmClientError> {
        if request.steam_id == 0 || request.num_per_page == 0 {
            return Err(AsyncCmClientError::InvalidUserFilesRequest);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard_with_timeout(
                "PublishedFile.GetUserFiles#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
                interactive_service_timeout(
                    self.config.service_method_timeout,
                    PUBLISHED_FILE_GET_USER_FILES_TIMEOUT,
                ),
                false,
            )
            .await?;
        Ok(ProtoPublishedFileGetUserFilesResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Adds or removes one item's app relationship - the favourite mutation.
    ///
    /// The favourite is a subscription-list entry of the *favourites* type, not an app relationship.
    ///
    /// `Subscribe`/`Unsubscribe` share a request body, so the direction is which method is called. The
    /// `list_type` the request names is the same vocabulary the state read uses, where `1` is the subscription
    /// list and `2` the favourites list, and the device settled it: the app-relationship calls this method
    /// used to make were refused with `EResult 15` for both relationship values, while this call is confirmed
    /// in both directions. The response carries no fields, so a success is the empty answer.
    pub async fn published_file_set_favorited(
        &mut self,
        published_file_id: u64,
        favorited: bool,
    ) -> Result<(), AsyncCmClientError> {
        if published_file_id == 0 {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let request = ProtoPublishedFileSubscribeRequest {
            published_file_id,
            // The favourites list, the value the state read answers with.
            list_type: Some(crate::FAVORITES_LIST_TYPE),
            notify_client: true,
        };
        let body = request.encode(self.config.proto_limits)?;
        let method = if favorited {
            "PublishedFile.Subscribe#1"
        } else {
            "PublishedFile.Unsubscribe#1"
        };
        self.service_method_standard(
            method,
            &body,
            EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
        )
        .await?;
        Ok(())
    }

    /// Asks whether the account could subscribe to one item, through `PublishedFile.CanSubscribe#1`.
    pub async fn published_file_can_subscribe(
        &mut self,
        published_file_id: u64,
    ) -> Result<ProtoPublishedFileCanSubscribeResponse, AsyncCmClientError> {
        if published_file_id == 0 {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let request = ProtoPublishedFileCanSubscribeRequest { published_file_id };
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard(
                "PublishedFile.CanSubscribe#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
            )
            .await?;
        Ok(ProtoPublishedFileCanSubscribeResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Reads one item's comment thread through the community service, `Community.GetCommentThread#1`.
    ///
    /// The thread a Workshop item's comment list lives on is a community-service resource, not a
    /// published-file one: the approved schema route records `steam/steammessages_community.steamclient.proto`
    /// for it. The request and response are the bounded codecs in `sc-proto`; this function owns only the
    /// method name, the framing family and the correlation, so a schema change is reviewed in one place.
    pub async fn published_file_comments(
        &mut self,
        request: &ProtoCommunityGetCommentThreadRequest,
    ) -> Result<ProtoCommunityGetCommentThreadResponse, AsyncCmClientError> {
        if request.feature_id == 0 || request.steam_id == 0 || request.count <= 0 {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard_with_timeout(
                "Community.GetCommentThread#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
                interactive_service_timeout(
                    self.config.service_method_timeout,
                    COMMUNITY_COMMENTS_TIMEOUT,
                ),
                false,
            )
            .await?;
        Ok(ProtoCommunityGetCommentThreadResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Writes one comment to an item's public thread, `Community.PostCommentToThread#1`.
    ///
    /// This is the write half of the same community thread family [`Self::published_file_comments`] reads:
    /// the same locked schema path owns it, and the request and response are the bounded codecs in
    /// `sc-proto`. The body is carried no further than the request body; it is never logged or retained.
    pub async fn published_file_post_comment(
        &mut self,
        request: &ProtoCommunityPostCommentToThreadRequest,
    ) -> Result<ProtoCommunityPostCommentToThreadResponse, AsyncCmClientError> {
        if request.feature_id == 0 || request.steam_id == 0 || request.text.is_empty() {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard(
                "Community.PostCommentToThread#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
            )
            .await?;
        Ok(ProtoCommunityPostCommentToThreadResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Reads one or more accounts' public profiles through `Player.GetPlayerLinkDetails#1`.
    ///
    /// This is the profile half of the player family (ADR 0032): the approved schema route records
    /// `steam/steammessages_player.steamclient.proto` for it. The request and response are the bounded
    /// codecs in `sc-proto`; this function owns only the method name, the framing family, and the
    /// correlation, so a schema change is reviewed in one place. The response carries a public and a
    /// private half per account, and the codec models only the public one - the SDK never reads or
    /// returns account-private data.
    pub async fn player_link_details(
        &mut self,
        request: &ProtoPlayerGetPlayerLinkDetailsRequest,
    ) -> Result<ProtoPlayerGetPlayerLinkDetailsResponse, AsyncCmClientError> {
        if request.steam_ids.is_empty() {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard(
                "Player.GetPlayerLinkDetails#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
            )
            .await?;
        Ok(ProtoPlayerGetPlayerLinkDetailsResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Reads one App's playtime for one account through `Player.GetOwnedGames#1`.
    ///
    /// This is the playtime half of the player family (ADR 0032). The request is filtered to the App the
    /// caller asks about, so the response is one row or none; the caller owns the account, the
    /// played-free-games flag, and the filter. The request and response are the bounded codecs in
    /// `sc-proto`, and the status counters this service returns are not part of the read.
    pub async fn player_owned_games(
        &mut self,
        request: &ProtoPlayerGetOwnedGamesRequest,
    ) -> Result<ProtoPlayerGetOwnedGamesResponse, AsyncCmClientError> {
        if request.steam_id == 0 || request.app_ids_filter.is_empty() {
            return Err(AsyncCmClientError::InvalidServiceMethodName);
        }
        let body = request.encode(self.config.proto_limits)?;
        let response = self
            .service_method_standard_with_timeout(
                "Player.GetOwnedGames#1",
                &body,
                EMsg::new(super::message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
                interactive_service_timeout(
                    self.config.service_method_timeout,
                    PLAYER_PLAYTIME_TIMEOUT,
                ),
                false,
            )
            .await?;
        Ok(ProtoPlayerGetOwnedGamesResponse::decode(
            &response.body,
            self.config.proto_limits,
        )?)
    }

    /// Requests one App's public PICS metadata without requiring a non-zero access token.
    pub async fn get_pics_public_product_info(
        &mut self,
        app_id: u32,
    ) -> Result<ProtoPicsProductInfoResponse, AsyncCmClientError> {
        if app_id == 0 {
            return Err(AsyncCmClientError::InvalidPicsRequest);
        }
        let request = TypedMessage::PicsProductInfoRequest(ProtoPicsProductInfoRequest {
            packages: Vec::new(),
            apps: vec![ProtoPicsProductAppInfoRequest {
                app_id,
                access_token: ProtoSecretU64::new(0),
                only_public_obsolete: Some(false),
            }],
            meta_data_only: Some(false),
            num_prev_failed: None,
            supports_package_tokens_obsolete: None,
            sequence_number: None,
            single_response: None,
        });
        self.request_pics_product_info(&request).await
    }

    async fn request_pics_product_info(
        &mut self,
        request: &TypedMessage,
    ) -> Result<ProtoPicsProductInfoResponse, AsyncCmClientError> {
        let started = Instant::now();
        self.last_failure_stage = None;
        let sent_before = self.link.sent_payload_bytes();
        let channel_before = self.link.channel_byte_counters();
        let receive_before = self.link.received_bytes();
        let envelopes_before = self.link.completed_envelopes();
        let decoded_before = self.decoded_emsgs;
        let observed_before = self.response_observations();
        let (request_id, _) = match self.send_typed_request(request).await {
            Ok(value) => value,
            Err(source) => {
                return Err(AsyncCmClientError::PicsProductInfoCollectionFailed {
                    diagnostics: PicsProductInfoDiagnostics {
                        elapsed_ms: u64::try_from(started.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                        read_timeout_ms: self
                            .link
                            .channel_read_timeout()
                            .and_then(|timeout| u64::try_from(timeout.as_millis()).ok()),
                        failure_stage: Some("request_send"),
                        ..PicsProductInfoDiagnostics::default()
                    }
                    .into(),
                    source: Box::new(source),
                });
            }
        };
        let mut diagnostics = PicsProductInfoDiagnostics {
            request_send_completed: true,
            request_bytes: Some(
                self.link
                    .sent_payload_bytes()
                    .saturating_sub(sent_before)
                    .saturating_add(8),
            ),
            read_timeout_ms: self
                .link
                .channel_read_timeout()
                .and_then(|timeout| u64::try_from(timeout.as_millis()).ok()),
            transport_read_stage: None,
            transport_read_partial_bytes: None,
            ..PicsProductInfoDiagnostics::default()
        };
        let result = self
            .wait_for_pics_product_info(request_id, &mut diagnostics)
            .await;
        result.map_err(|source| {
            let channel_after = self.link.channel_byte_counters();
            diagnostics.channel_bytes_received = channel_after
                .zip(channel_before)
                .map(|(after, before)| after.bytes_received.saturating_sub(before.bytes_received));
            diagnostics.receive_bytes = self.link.received_bytes().saturating_sub(receive_before);
            diagnostics.complete_envelopes = self
                .link
                .completed_envelopes()
                .saturating_sub(envelopes_before);
            diagnostics.emsgs_decoded = self.decoded_emsgs.saturating_sub(decoded_before);
            diagnostics.elapsed_ms =
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            diagnostics.failure_stage = self.last_failure_stage;
            let observed_after = self.response_observations();
            diagnostics.product_info_responses_seen = observed_after
                .product_info_responses_seen
                .saturating_sub(observed_before.product_info_responses_seen);
            diagnostics.logged_off_seen = observed_after
                .logged_off_seen
                .saturating_sub(observed_before.logged_off_seen);
            diagnostics.top_emsgs = observed_after.top_emsgs;
            diagnostics.top_emsg_count = observed_after.top_emsg_count;
            diagnostics.other_emsgs = observed_after.other_emsgs;
            diagnostics.unknown_shapes = observed_after.unknown_shapes;
            diagnostics.unknown_shape_count = observed_after.unknown_shape_count;
            let (diagnostic_read_stage, diagnostic_partial_bytes) = transport_read_timeout(&source);
            diagnostics.transport_read_stage = diagnostic_read_stage;
            diagnostics.transport_read_partial_bytes = diagnostic_partial_bytes;
            if self.decoded_emsgs > decoded_before {
                diagnostics.last_emsg = self.last_decoded_emsg;
            }
            if let AsyncCmClientError::PicsProductInfoCollectionFailed {
                diagnostics: nested,
                source,
            } = source
            {
                diagnostics.pages_received = nested.pages_received;
                diagnostics.response_pending = nested.response_pending;
                diagnostics.messages_received = nested.messages_received;
                diagnostics.last_emsg = diagnostics.last_emsg.or(nested.last_emsg);
                diagnostics.failure_stage = diagnostics.failure_stage.or(nested.failure_stage);
                return AsyncCmClientError::PicsProductInfoCollectionFailed {
                    diagnostics: Box::new(diagnostics),
                    source,
                };
            }
            AsyncCmClientError::PicsProductInfoCollectionFailed {
                diagnostics: Box::new(diagnostics),
                source: Box::new(source),
            }
        })
    }

    async fn wait_for_pics_product_info(
        &mut self,
        request_id: RequestId,
        diagnostics: &mut PicsProductInfoDiagnostics,
    ) -> Result<ProtoPicsProductInfoResponse, AsyncCmClientError> {
        let expected =
            EMsg::new(super::message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE).with_protobuf(true);
        let limits = self.config.proto_limits;
        let mut aggregate = ProtoPicsProductInfoResponse::default();
        let mut pages = 0_u32;
        let mut encoded_bytes = 0_u64;
        loop {
            let received_messages = self.receive_typed().await?;
            // A server-side logoff ends this request's chances; reporting it now gives a precise
            // reason instead of waiting for the peer to close and reporting a bare remote close.
            if self.observations.logged_off_seen != 0 {
                return Err(AsyncCmClientError::ClientLoggedOff {
                    result: self.observations.logged_off_result,
                });
            }
            for received in received_messages {
                diagnostics.messages_received = diagnostics.messages_received.saturating_add(1);
                diagnostics.last_emsg = Some(received.typed.emsg.value());
                let correlated = match received.routed {
                    RouteOutcome::Completed {
                        request_id: completed,
                        response_emsg,
                        ..
                    } if completed == request_id => {
                        if response_emsg.value() == super::message_ids::MULTI {
                            false
                        } else {
                            if response_emsg != expected {
                                return Err(AsyncCmClientError::UnexpectedResponse {
                                    expected,
                                    actual: response_emsg,
                                });
                            }
                            true
                        }
                    }
                    RouteOutcome::UnsolicitedQueued if received.typed.emsg == expected => true,
                    _ => false,
                };
                if !correlated {
                    continue;
                }
                let TypedMessage::PicsProductInfoResponse(response) = received.typed.body else {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: received.typed.emsg,
                    });
                };
                pages = pages
                    .checked_add(1)
                    .ok_or(AsyncCmClientError::AllocationFailed)?;
                diagnostics.pages_received = pages;
                if pages > MAX_PICS_PRODUCT_INFO_PAGES {
                    return Err(ProtoError::TooManyRepeatedItems {
                        count: u64::from(pages),
                        limit: u64::from(MAX_PICS_PRODUCT_INFO_PAGES),
                    }
                    .into());
                }
                let page_bytes = u64::try_from(response.encode(limits)?.len())
                    .map_err(|_| AsyncCmClientError::AllocationFailed)?;
                encoded_bytes = encoded_bytes
                    .checked_add(page_bytes)
                    .ok_or(ProtoError::ArithmeticOverflow)?;
                if encoded_bytes > limits.max_message_bytes {
                    return Err(ProtoError::FieldTooLarge {
                        length: encoded_bytes,
                        limit: limits.max_message_bytes,
                    }
                    .into());
                }
                merge_pics_product_info(&mut aggregate, response, limits)?;
                diagnostics.response_pending = aggregate.response_pending;
                if aggregate.response_pending != Some(true) {
                    let _ = self.router.cancel(request_id);
                    return Ok(aggregate);
                }
            }
        }
    }

    async fn wait_for_logon_response(
        &mut self,
        request_id: RequestId,
    ) -> Result<AnonymousLogonResult, AsyncCmClientError> {
        loop {
            for received in self.receive_typed().await? {
                let logged_off =
                    EMsg::new(super::message_ids::CLIENT_LOGGED_OFF).with_protobuf(true);
                if let Some(logged_off_message) = find_typed_message(&received.typed, logged_off) {
                    let TypedMessage::ClientLoggedOff(response) = &logged_off_message.body else {
                        return Err(AsyncCmClientError::UnexpectedResponse {
                            expected: logged_off,
                            actual: logged_off_message.emsg,
                        });
                    };
                    return Err(AsyncCmClientError::ClientLoggedOff {
                        result: Some(
                            response
                                .eresult
                                .unwrap_or(AnonymousLogonResult::DEFAULT_ERESULT),
                        ),
                    });
                }
                let license_list =
                    EMsg::new(super::message_ids::CLIENT_LICENSE_LIST).with_protobuf(true);
                if let Some(license_message) = find_typed_message(&received.typed, license_list) {
                    if let TypedMessage::ClientLicenseList(response) = &license_message.body {
                        if response.eresult.unwrap_or(1) == 1 {
                            self.pushed_licenses = Some(response.licenses.clone());
                        }
                    }
                }
                let expected =
                    EMsg::new(super::message_ids::CLIENT_LOGON_RESPONSE).with_protobuf(true);
                if let Some(logon_message) = find_typed_message(&received.typed, expected) {
                    // Steam may deliver ClientLogonResponse in CMsgMulti without a target Job
                    // matching the locally registered request. The typed response is sufficient
                    // for session bootstrap; discard the stale local correlation entry.
                    let _ = self.router.cancel(request_id);
                    let result = logon_result_from_message(logon_message)?;
                    self.remember_session_identity(result.steam_id, result.client_session_id);
                    return Ok(result);
                }
                let RouteOutcome::Completed {
                    request_id: completed,
                    response_emsg,
                    ..
                } = received.routed
                else {
                    continue;
                };
                if completed != request_id {
                    continue;
                }
                if response_emsg != expected {
                    return Err(AsyncCmClientError::UnexpectedResponse {
                        expected,
                        actual: response_emsg,
                    });
                }
                return logon_result_from_message(&received.typed);
            }
        }
    }

    /// Reads one bounded transport block and routes every complete typed message it contains.
    pub async fn receive_typed(
        &mut self,
    ) -> Result<Vec<AsyncReceivedCmMessage>, AsyncCmClientError> {
        self.receive_typed_with_wait(None).await
    }

    /// Reads for at most [max_wait], preserving a quiet connection when that host-owned pump window expires.
    ///
    /// This is only for passive maintenance drains. Service operations retain their own deadlines and regular
    /// receive semantics. Tokio's stream reads are cancellation-safe; no completed bytes are discarded, while
    /// the link decoder retains bytes returned by earlier reads.
    pub async fn receive_typed_for(
        &mut self,
        max_wait: Duration,
    ) -> Result<Vec<AsyncReceivedCmMessage>, AsyncCmClientError> {
        if max_wait.is_zero() {
            return Err(super::AsyncTcpLinkError::InvalidConfiguration.into());
        }
        self.receive_typed_with_wait(Some(max_wait)).await
    }

    async fn receive_typed_with_wait(
        &mut self,
        max_wait: Option<Duration>,
    ) -> Result<Vec<AsyncReceivedCmMessage>, AsyncCmClientError> {
        let mut operation = ClientOperationGuard::new(
            &mut self.link,
            &mut self.router,
            &mut self.replayable_ids,
            &mut self.observations,
        );
        let received = if let Some(max_wait) = max_wait {
            match operation.link().receive_payloads_for(max_wait).await {
                Ok(Some(payloads)) => Ok(payloads),
                Ok(None) => {
                    operation.disarm();
                    return Ok(Vec::new());
                }
                Err(error) => Err(error),
            }
        } else {
            operation.link().receive_payloads().await
        };
        let payloads = match received {
            Ok(payloads) => payloads,
            Err(error) => {
                self.last_failure_stage = Some(match error {
                    AsyncTcpLinkError::Channel(_) => "transport_receive",
                    AsyncTcpLinkError::Envelope(_) => "cm_envelope",
                    AsyncTcpLinkError::Eof => "transport_eof",
                    AsyncTcpLinkError::InvalidConfiguration => "cm_link",
                });
                // A read that timed out says the link was quiet, not that it is broken. The link keeps its
                // framing state, so the caller can read again; a guard that closed the connection here made
                // one idle read fatal, and a host could not keep a session alive while its data plane worked.
                if matches!(
                    error,
                    AsyncTcpLinkError::Channel(super::AsyncTcpChannelError::ReadTimeout)
                ) {
                    operation.disarm();
                }
                return Err(error.into());
            }
        };
        self.last_received = Instant::now();
        let mut output = Vec::new();
        for payload in payloads {
            let message = match decode_message(
                &payload,
                LegacyHeaderKind::Basic,
                self.config.message_limits,
            ) {
                Ok(message) => message,
                Err(error) => {
                    self.last_failure_stage = Some("cm_message");
                    return Err(error.into());
                }
            };
            self.last_decoded_emsg = Some(message.emsg.value());
            self.decoded_emsgs = self.decoded_emsgs.saturating_add(1);
            let typed = match decode_typed_message(
                &payload,
                LegacyHeaderKind::Basic,
                self.config.message_limits,
                self.config.proto_limits,
                self.config.max_multi_depth,
            ) {
                Ok(typed) => typed,
                Err(error) => {
                    self.last_failure_stage = Some("typed_message");
                    return Err(error.into());
                }
            };
            self.last_failure_stage = None;
            if let Some(emsg) = note_nested_emsgs(&typed, &mut self.decoded_emsgs)? {
                self.last_decoded_emsg = Some(emsg);
            }
            operation.observe(&typed);
            let response_pending = if contains_pics_product_info_response(&typed) {
                // Route ProductInfo children individually so a terminal child completes the Job.
                true
            } else {
                pics_response_pending_state(&typed).unwrap_or(false)
            };
            let routed = match operation
                .router()
                .route_with_pending_response(message, response_pending)
            {
                Ok(routed) => routed,
                Err(error) => {
                    self.last_failure_stage = Some("cm_route");
                    return Err(error.into());
                }
            };
            // This client owns the router and starts it empty; every successful unsolicited
            // route is drained immediately, so FIFO polling removes this message's copy.
            if matches!(routed, RouteOutcome::UnsolicitedQueued) {
                operation.router().poll_unsolicited();
            }
            operation.forget_completed(&routed);
            if let RouteOutcome::Heartbeat {
                source_job,
                body: ClientHeartbeat { send_reply: true },
                ..
            } = &routed
            {
                let fields = ProtoHeaderFields {
                    target_job: *source_job,
                    ..ProtoHeaderFields::default()
                };
                let response = match encode_client_heartbeat(
                    &fields,
                    ClientHeartbeat { send_reply: false },
                    self.config.message_limits,
                ) {
                    Ok(response) => response,
                    Err(error) => return Err(error.into()),
                };
                operation.link().send_payload(&response).await?;
                self.last_sent = Instant::now();
            }
            if let TypedMessage::Multi(multi) = &typed.body {
                // Steam may put a Multi response under the outer request Job. The outer route then
                // consumes that Job before its child response is inspected, so child routing must
                // not depend on the outer RouteOutcome being unsolicited.
                let children = multi.split_messages(self.config.proto_limits)?;
                let outer_target_job = typed.header.target_job;
                for (index, child_payload) in children.iter().enumerate() {
                    let Some(child_typed) = typed.multi_children.get(index).cloned() else {
                        return Err(AsyncCmClientError::AllocationFailed);
                    };
                    let child_message = decode_message(
                        child_payload,
                        super::legacy_header_for_multi_child(child_payload),
                        self.config.message_limits,
                    )
                    .map_err(|error| {
                        self.last_failure_stage = Some("multi_child_message");
                        AsyncCmClientError::Message(error)
                    })?;
                    let child_routed = match operation.router().route_with_pending_response_and_job(
                        child_message,
                        pics_response_pending_state(&child_typed).unwrap_or(false),
                        Some(outer_target_job),
                    ) {
                        Ok(routed) => {
                            // Only a successful unsolicited route inserted a private copy.
                            if matches!(routed, RouteOutcome::UnsolicitedQueued) {
                                operation.router().poll_unsolicited();
                            }
                            routed
                        }
                        // A CMsgMulti child can be an unsolicited session message, including
                        // ClientLogonResponse. Keep its typed form visible to the waiter even
                        // when Steam omits or changes the wire Job correlation.
                        Err(RouteError::UnknownJob { .. }) => RouteOutcome::UnsolicitedQueued,
                        Err(error) => {
                            self.last_failure_stage = Some("multi_child_route");
                            return Err(error.into());
                        }
                    };
                    operation.forget_completed(&child_routed);
                    if let RouteOutcome::Heartbeat {
                        source_job,
                        body: ClientHeartbeat { send_reply: true },
                        ..
                    } = &child_routed
                    {
                        let fields = ProtoHeaderFields {
                            target_job: *source_job,
                            ..ProtoHeaderFields::default()
                        };
                        let response = encode_client_heartbeat(
                            &fields,
                            ClientHeartbeat { send_reply: false },
                            self.config.message_limits,
                        )?;
                        operation.link().send_payload(&response).await?;
                        self.last_sent = Instant::now();
                    }
                    if output.try_reserve(1).is_err() {
                        return Err(AsyncCmClientError::AllocationFailed);
                    }
                    output.push(AsyncReceivedCmMessage {
                        typed: child_typed,
                        routed: child_routed,
                    });
                }
            }
            if output.try_reserve(1).is_err() {
                return Err(AsyncCmClientError::AllocationFailed);
            }
            output.push(AsyncReceivedCmMessage { typed, routed });
        }
        operation.disarm();
        Ok(output)
    }

    pub fn finish_receive(&mut self) -> Result<(), AsyncCmClientError> {
        match self.link.finish_receive() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.router.clear_pending();
                self.replayable_ids.clear();
                Err(error.into())
            }
        }
    }

    /// Gracefully shuts down the physical channel and drops all pending request correlation.
    pub async fn shutdown(&mut self) -> Result<(), AsyncCmClientError> {
        self.router.clear_pending();
        self.replayable_ids.clear();
        self.link.shutdown().await.map_err(Into::into)
    }

    /// Refuses to send into a session Steam has already ended.
    fn ensure_session_alive(&self) -> Result<(), AsyncCmClientError> {
        if self.observations.logged_off_seen != 0 {
            return Err(AsyncCmClientError::ClientLoggedOff {
                result: self.observations.logged_off_result,
            });
        }
        Ok(())
    }

    /// Clears every fact learned from one authenticated physical connection.
    fn reset_connection_session(&mut self) {
        self.session_steam_id = None;
        self.session_client_id = None;
        self.pushed_licenses = None;
        self.observations.logged_off_seen = 0;
        self.observations.logged_off_result = None;
    }

    fn allocate_wire_job(&mut self) -> Result<WireJobId, AsyncCmClientError> {
        if self.next_wire_job == u64::MAX {
            return Err(AsyncCmClientError::JobIdExhausted);
        }
        let job = WireJobId::new(self.next_wire_job);
        self.next_wire_job = self
            .next_wire_job
            .checked_add(1)
            .ok_or(AsyncCmClientError::JobIdExhausted)?;
        Ok(job)
    }

    fn reset_heartbeat(&mut self) {
        let now = Instant::now();
        self.last_sent = now;
        self.last_received = now;
    }
}

fn validate_depot_key_response(
    expected_depot_id: u32,
    response: super::ProtoClientGetDepotDecryptionKeyResponse,
) -> Result<[u8; 32], AsyncCmClientError> {
    let result = response.eresult.unwrap_or(2);
    if result != 1 {
        return Err(AsyncCmClientError::DepotKeyFailed { result });
    }
    if response.depot_id != Some(expected_depot_id) {
        return Err(AsyncCmClientError::DepotKeyIdentityMismatch {
            expected: expected_depot_id,
            actual: response.depot_id,
        });
    }
    let key = response.depot_encryption_key.unwrap_or_default();
    let actual = u64::try_from(key.len()).map_err(|_| AsyncCmClientError::AllocationFailed)?;
    key.try_into()
        .map_err(|_| AsyncCmClientError::InvalidDepotKeyLength { actual })
}

fn validate_manifest_request(
    app_id: u32,
    depot_id: u32,
    manifest_id: u64,
) -> Result<(), AsyncCmClientError> {
    if app_id == 0 || depot_id == 0 || manifest_id == 0 {
        return Err(AsyncCmClientError::InvalidManifestRequest);
    }
    Ok(())
}

fn validate_cdn_auth_request(
    app_id: u32,
    depot_id: u32,
    host_name: &str,
) -> Result<(), AsyncCmClientError> {
    if app_id == 0
        || depot_id == 0
        || host_name.is_empty()
        || host_name.len() > 253
        || host_name.chars().any(char::is_control)
    {
        return Err(AsyncCmClientError::InvalidCdnAuthToken);
    }
    Ok(())
}

fn validate_pics_ids(package_ids: &[u32], app_ids: &[u32]) -> Result<(), AsyncCmClientError> {
    let total = package_ids
        .len()
        .checked_add(app_ids.len())
        .ok_or(AsyncCmClientError::AllocationFailed)?;
    if total == 0 || total > 256 {
        return Err(AsyncCmClientError::InvalidPicsRequest);
    }
    if package_ids.contains(&0)
        || app_ids.contains(&0)
        || package_ids
            .iter()
            .enumerate()
            .any(|(index, id)| package_ids[..index].contains(id))
        || app_ids
            .iter()
            .enumerate()
            .any(|(index, id)| app_ids[..index].contains(id))
    {
        return Err(AsyncCmClientError::InvalidPicsRequest);
    }
    Ok(())
}

fn validate_pics_response(
    response: &ProtoPicsAccessTokenResponse,
    package_ids: &[u32],
    app_ids: &[u32],
) -> Result<(), AsyncCmClientError> {
    for id in package_ids {
        if response.package_denied_ids.contains(id) {
            return Err(AsyncCmClientError::PicsTokenDenied {
                id: *id,
                is_app: false,
            });
        }
        let token = response
            .package_access_tokens
            .iter()
            .find(|token| token.package_id == *id)
            .ok_or(AsyncCmClientError::PicsTokenMissing {
                id: *id,
                is_app: false,
            })?;
        if token.access_token.expose_secret() == 0 {
            return Err(AsyncCmClientError::PicsTokenMissing {
                id: *id,
                is_app: false,
            });
        }
    }
    for id in app_ids {
        if response.app_denied_ids.contains(id) {
            return Err(AsyncCmClientError::PicsTokenDenied {
                id: *id,
                is_app: true,
            });
        }
        let token = response
            .app_access_tokens
            .iter()
            .find(|token| token.app_id == *id)
            .ok_or(AsyncCmClientError::PicsTokenMissing {
                id: *id,
                is_app: true,
            })?;
        if token.access_token.expose_secret() == 0 {
            return Err(AsyncCmClientError::PicsTokenMissing {
                id: *id,
                is_app: true,
            });
        }
    }
    Ok(())
}

fn validate_product_info_ids(
    app_ids: &[u32],
    package_ids: &[u32],
    app_tokens: &[u64],
    package_tokens: &[u64],
) -> Result<(), AsyncCmClientError> {
    if app_ids.len() != app_tokens.len()
        || package_ids.len() != package_tokens.len()
        || app_ids.len().saturating_add(package_ids.len()) == 0
        || app_ids.len().saturating_add(package_ids.len()) > 256
        || app_ids.contains(&0)
        || package_ids.contains(&0)
        || app_tokens.contains(&0)
        || package_tokens.contains(&0)
    {
        return Err(AsyncCmClientError::InvalidPicsRequest);
    }
    Ok(())
}

fn normalize_license_list(
    licenses: Vec<super::ProtoClientLicense>,
) -> Result<Vec<super::ProtoClientLicense>, AsyncCmClientError> {
    let mut output = Vec::new();
    output
        .try_reserve(licenses.len())
        .map_err(|_| AsyncCmClientError::AllocationFailed)?;
    for license in licenses {
        let Some(package_id) = license.package_id else {
            return Err(AsyncCmClientError::LicensePackageIdInvalid);
        };
        if package_id == 0 {
            return Err(AsyncCmClientError::LicensePackageIdInvalid);
        }
        if output
            .iter()
            .any(|existing: &super::ProtoClientLicense| existing.package_id == Some(package_id))
        {
            continue;
        }
        output.push(license);
    }
    Ok(output)
}

fn discovery_error_candidate(error: &AsyncCmDiscoveryError) -> Option<CmEndpoint> {
    match error {
        AsyncCmDiscoveryError::Candidate { candidate, .. } => Some(candidate.clone()),
        _ => None,
    }
}

fn find_typed_message(
    message: &super::TypedCmMessage,
    expected: EMsg,
) -> Option<&super::TypedCmMessage> {
    // CMsgMulti children may use the legacy header, so match the normalized message number
    // without requiring the outer protobuf marker.
    if message.emsg.value() == expected.value() {
        return Some(message);
    }
    message
        .multi_children
        .iter()
        .find_map(|child| find_typed_message(child, expected))
}

fn pics_response_pending_state(message: &super::TypedCmMessage) -> Option<bool> {
    match &message.body {
        TypedMessage::PicsProductInfoResponse(response) => response.response_pending,
        _ => None,
    }
}

/// Scans at most the first 256 bytes and returns up to eight distinct protobuf field numbers.
///
/// Deliberately structural: wire types are used only to skip values, no value is retained, and the
/// scan stops at the first malformed byte instead of guessing.
fn scan_field_numbers(body: &[u8]) -> ([u32; 8], u8) {
    let mut numbers = [0_u32; 8];
    let mut count = 0_u8;
    let mut cursor = 0_usize;
    let scan_end = body.len().min(256);
    while cursor < scan_end && usize::from(count) < numbers.len() {
        let Some((key, next)) = read_varint_bounded(body, cursor, scan_end) else {
            break;
        };
        cursor = next;
        let number = u32::try_from(key >> 3).unwrap_or(0);
        let wire_type = (key & 0x07) as u8;
        if number == 0 {
            break;
        }
        if !numbers[..usize::from(count)].contains(&number) {
            numbers[usize::from(count)] = number;
            count = count.saturating_add(1);
        }
        let skip = match wire_type {
            0 => match read_varint_bounded(body, cursor, scan_end) {
                Some((_, next)) => next,
                None => break,
            },
            1 => cursor.saturating_add(8),
            2 => match read_varint_bounded(body, cursor, scan_end) {
                Some((length, next)) => {
                    next.saturating_add(usize::try_from(length).unwrap_or(usize::MAX))
                }
                None => break,
            },
            5 => cursor.saturating_add(4),
            _ => break,
        };
        if skip > body.len() {
            break;
        }
        cursor = skip;
    }
    (numbers, count)
}

/// Reads one varint inside `[cursor, end)`, returning the value and the next cursor.
fn read_varint_bounded(body: &[u8], mut cursor: usize, end: usize) -> Option<(u64, usize)> {
    let mut value = 0_u64;
    for index in 0..10_u32 {
        if cursor >= end {
            return None;
        }
        let byte = *body.get(cursor)?;
        cursor += 1;
        value |= u64::from(byte & 0x7f) << (index * 7);
        if byte & 0x80 == 0 {
            return Some((value, cursor));
        }
    }
    None
}

fn contains_pics_product_info_response(message: &super::TypedCmMessage) -> bool {
    matches!(message.body, TypedMessage::PicsProductInfoResponse(_))
        || message
            .multi_children
            .iter()
            .any(contains_pics_product_info_response)
}

fn note_nested_emsgs(
    message: &super::TypedCmMessage,
    count: &mut u64,
) -> Result<Option<u32>, AsyncCmClientError> {
    let mut last_emsg = None;
    for child in &message.multi_children {
        *count = count
            .checked_add(1)
            .ok_or(AsyncCmClientError::AllocationFailed)?;
        last_emsg = Some(note_nested_emsgs(child, count)?.unwrap_or_else(|| child.emsg.value()));
    }
    Ok(last_emsg)
}

fn transport_read_timeout(error: &AsyncCmClientError) -> (Option<&'static str>, Option<u64>) {
    match error {
        AsyncCmClientError::Link(AsyncTcpLinkError::Channel(
            super::AsyncTcpChannelError::Steam3(super::Steam3ChannelError::ReadTimeoutAt {
                stage,
                bytes_received,
            }),
        )) => (Some(*stage), Some(*bytes_received)),
        _ => (None, None),
    }
}

fn merge_pics_product_info(
    aggregate: &mut ProtoPicsProductInfoResponse,
    mut page: ProtoPicsProductInfoResponse,
    limits: ProtoLimits,
) -> Result<(), AsyncCmClientError> {
    let accumulated_count = aggregate
        .apps
        .len()
        .checked_add(aggregate.unknown_app_ids.len())
        .and_then(|count| count.checked_add(aggregate.packages.len()))
        .and_then(|count| count.checked_add(aggregate.unknown_package_ids.len()))
        .ok_or(ProtoError::ArithmeticOverflow)?;
    let page_count = page
        .apps
        .len()
        .checked_add(page.unknown_app_ids.len())
        .and_then(|count| count.checked_add(page.packages.len()))
        .and_then(|count| count.checked_add(page.unknown_package_ids.len()))
        .ok_or(ProtoError::ArithmeticOverflow)?;
    let total_count = accumulated_count
        .checked_add(page_count)
        .ok_or(ProtoError::ArithmeticOverflow)?;
    if u64::try_from(total_count).map_err(|_| ProtoError::ArithmeticOverflow)?
        > u64::from(limits.max_repeated_items)
    {
        return Err(ProtoError::TooManyRepeatedItems {
            count: u64::try_from(total_count).unwrap_or(u64::MAX),
            limit: u64::from(limits.max_repeated_items),
        }
        .into());
    }

    macro_rules! append_bounded {
        ($target:expr, $source:expr) => {{
            $target
                .try_reserve($source.len())
                .map_err(|_| AsyncCmClientError::AllocationFailed)?;
            $target.append(&mut $source);
        }};
    }

    append_bounded!(aggregate.apps, page.apps);
    append_bounded!(aggregate.unknown_app_ids, page.unknown_app_ids);
    append_bounded!(aggregate.packages, page.packages);
    append_bounded!(aggregate.unknown_package_ids, page.unknown_package_ids);
    aggregate.meta_data_only = page.meta_data_only.or(aggregate.meta_data_only);
    aggregate.http_min_size = page.http_min_size.or(aggregate.http_min_size);
    aggregate.http_host = page.http_host.take().or(aggregate.http_host.take());
    aggregate.response_pending = page.response_pending;
    Ok(())
}

/// The identity later unified-service calls use after anonymous logon.
///
/// Live anonymous responses may carry the assigned identity only in `client_supplied_steam_id`, while test and
/// account-style responses may also put it in the protobuf header. Prefer the header and retain the body value
/// as the documented fallback rather than sending later calls with the blank pre-logon identity.
fn anonymous_session_steam_id(header: Option<u64>, supplied: Option<u64>) -> Option<u64> {
    header
        .filter(|value| *value != 0)
        .or_else(|| supplied.filter(|value| *value != 0))
}

/// The common-header SteamID a logon carries when the account's own id is not known.
///
/// The reference never leaves this field out: SteamKit builds the header from the logon details as
/// `SteamID(AccountID, AccountInstance, Public, Individual)`, whose defaults are account id 0 and the desktop
/// instance, and that is the value a logon that only knows a name and a token sends. `ClientLogon` has no
/// account-id field for a token logon to fill, so a logon here would otherwise present a zero SteamID - and a
/// device reading shows what that costs: the token that authenticates while the header names an account is
/// answered with `InvalidPassword` when the header names nothing.
fn header_steam_id(steam_id: Option<u64>) -> u64 {
    steam_id
        .filter(|value| *value != 0)
        .unwrap_or(BLANK_ACCOUNT_STEAM_ID)
}

/// `SteamID(0, DesktopInstance, Public, Individual)` - the id the reference sends for an unknown account.
const BLANK_ACCOUNT_STEAM_ID: u64 = 76_561_197_960_265_728;

fn logon_result_from_message(
    message: &super::TypedCmMessage,
) -> Result<AnonymousLogonResult, AsyncCmClientError> {
    let TypedMessage::ClientLogonResponse(response) = &message.body else {
        return Err(AsyncCmClientError::UnexpectedResponse {
            expected: EMsg::new(super::message_ids::CLIENT_LOGON_RESPONSE).with_protobuf(true),
            actual: message.emsg,
        });
    };
    Ok(AnonymousLogonResult {
        eresult: response
            .eresult
            .unwrap_or(AnonymousLogonResult::DEFAULT_ERESULT),
        steam_id: message.header.steam_id,
        client_session_id: message.header.client_session_id,
        routing_app_id: message.header.routing_app_id,
        cell_id: response.cell_id,
        client_supplied_steam_id: response.client_supplied_steam_id,
        client_instance_id: response.client_instance_id,
        heartbeat_seconds: response.heartbeat_seconds,
        legacy_out_of_game_heartbeat_seconds: response.legacy_out_of_game_heartbeat_seconds,
        vanity_url: response
            .vanity_url
            .clone()
            .filter(|vanity| !vanity.is_empty()),
    })
}

fn classify_connect_failure(error: &AsyncCmClientError) -> Option<DiscoveryFailure> {
    let AsyncCmClientError::Link(AsyncTcpLinkError::Channel(channel_error)) = error else {
        return None;
    };
    match channel_error {
        super::AsyncTcpChannelError::ConnectTimeout => Some(DiscoveryFailure::ConnectTimeout),
        // A host-supplied proxy that will not carry the tunnel is an operator-actionable route problem, not a
        // protocol problem: the caller can fix the endpoint or drop it and let discovery run.
        super::AsyncTcpChannelError::Proxy(_) => Some(DiscoveryFailure::RequiresCallerAction),
        super::AsyncTcpChannelError::UnsupportedTransport(_) => {
            Some(DiscoveryFailure::RequiresCallerAction)
        }
        #[cfg(feature = "tls")]
        super::AsyncTcpChannelError::Tls(tls_error) => match tls_error {
            super::AsyncTlsChannelError::HandshakeTimeout => Some(DiscoveryFailure::ConnectTimeout),
            super::AsyncTlsChannelError::CertificateRejected
            | super::AsyncTlsChannelError::InvalidServerName => {
                Some(DiscoveryFailure::RequiresCallerAction)
            }
            super::AsyncTlsChannelError::HandshakeFailed => {
                Some(DiscoveryFailure::ProtocolRejected)
            }
            super::AsyncTlsChannelError::InvalidConfiguration => None,
            super::AsyncTlsChannelError::SecureRandomFailed => {
                Some(DiscoveryFailure::RequiresCallerAction)
            }
        },
        #[cfg(feature = "tls")]
        super::AsyncTcpChannelError::Wss(wss_error) => match wss_error {
            super::AsyncWssChannelError::Tls(tls_error) => match tls_error {
                super::AsyncTlsChannelError::HandshakeTimeout => {
                    Some(DiscoveryFailure::ConnectTimeout)
                }
                super::AsyncTlsChannelError::CertificateRejected
                | super::AsyncTlsChannelError::InvalidServerName
                | super::AsyncTlsChannelError::SecureRandomFailed => {
                    Some(DiscoveryFailure::RequiresCallerAction)
                }
                super::AsyncTlsChannelError::HandshakeFailed => {
                    Some(DiscoveryFailure::ProtocolRejected)
                }
                super::AsyncTlsChannelError::InvalidConfiguration => None,
            },
            super::AsyncWssChannelError::UpgradeTimeout => Some(DiscoveryFailure::ConnectTimeout),
            super::AsyncWssChannelError::Upgrade(error) => match error {
                super::HttpUpgradeError::InvalidHost
                | super::HttpUpgradeError::InvalidPath
                | super::HttpUpgradeError::InvalidLimits
                | super::HttpUpgradeError::InvalidNonceLength => {
                    Some(DiscoveryFailure::RequiresCallerAction)
                }
                _ => Some(DiscoveryFailure::ProtocolRejected),
            },
            super::AsyncWssChannelError::Frame(_)
            | super::AsyncWssChannelError::Envelope(_)
            | super::AsyncWssChannelError::MaskedServerFrame
            | super::AsyncWssChannelError::TextMessage
            | super::AsyncWssChannelError::MessageBufferTooLarge { .. }
            | super::AsyncWssChannelError::RandomnessFailed => {
                Some(DiscoveryFailure::ProtocolRejected)
            }
            super::AsyncWssChannelError::PeerClosed => Some(DiscoveryFailure::ConnectionReset),
        },
        super::AsyncTcpChannelError::Io(io_error) => match io_error.kind() {
            ErrorKind::TimedOut => Some(DiscoveryFailure::ConnectTimeout),
            ErrorKind::NotFound | ErrorKind::AddrNotAvailable => {
                Some(DiscoveryFailure::NameResolution)
            }
            ErrorKind::ConnectionRefused => Some(DiscoveryFailure::ConnectionRefused),
            ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown => Some(DiscoveryFailure::ConnectionReset),
            ErrorKind::InvalidInput | ErrorKind::PermissionDenied => {
                Some(DiscoveryFailure::RequiresCallerAction)
            }
            _ => None,
        },
        super::AsyncTcpChannelError::Steam3(error) => match error {
            super::Steam3ChannelError::ConnectTimeout
            | super::Steam3ChannelError::HandshakeTimeout
            | super::Steam3ChannelError::ReadTimeout
            | super::Steam3ChannelError::ReadTimeoutAt { .. }
            | super::Steam3ChannelError::WriteTimeout => Some(DiscoveryFailure::ConnectTimeout),
            super::Steam3ChannelError::Io(io_error) => match io_error.kind() {
                ErrorKind::TimedOut => Some(DiscoveryFailure::ConnectTimeout),
                ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
                | ErrorKind::HostUnreachable
                | ErrorKind::NetworkUnreachable
                | ErrorKind::NetworkDown => Some(DiscoveryFailure::ConnectionReset),
                _ => Some(DiscoveryFailure::ProtocolRejected),
            },
            super::Steam3ChannelError::InvalidConfiguration
            | super::Steam3ChannelError::UnsupportedTransport(_) => None,
            _ => Some(DiscoveryFailure::ProtocolRejected),
        },
        super::AsyncTcpChannelError::InvalidConfiguration
        | super::AsyncTcpChannelError::ReadTimeout
        | super::AsyncTcpChannelError::WriteTimeout
        | super::AsyncTcpChannelError::NotConnected
        | super::AsyncTcpChannelError::InvalidReadLength { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decode_message, decode_tcp_envelope, encode_extended_message,
        encode_protobuf_message_with_header, encode_tcp_envelope, message_ids, ExtendedHeader,
        MessageHeader, MessageLimits, ProtoClientGetDepotDecryptionKey,
        ProtoClientGetDepotDecryptionKeyResponse, ProtoClientLicense, ProtoClientLicenseList,
        ProtoClientLogonResponse, ProtoClientServiceMethodLegacy,
        ProtoClientServiceMethodLegacyResponse, ProtoContentServerInfo,
        ProtoGetCdnAuthTokenRequest, ProtoGetManifestRequestCodeRequest, ProtoLimits,
        ProtoPicsAccessTokenRequest, ProtoPicsAccessTokenResponse, ProtoPicsAppAccessToken,
        ProtoPicsPackageAccessToken, ProtoPicsProductInfoRequest, ProtoSecretU64, RouterLimits,
        TcpEnvelopeLimits, TypedCmMessage, TypedMessage, WireJobId,
    };
    use sc_proto::MultiMessage;
    use sc_proto::ProtoMessage;
    use std::collections::VecDeque;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Notify;
    use tokio::time::{sleep, Duration as TokioDuration};

    #[test]
    fn logon_response_lookup_accepts_legacy_multi_child_emsg() {
        let message = TypedCmMessage {
            emsg: EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
            header: ProtoHeaderFields::default(),
            body: TypedMessage::ClientLogonResponse(ProtoClientLogonResponse::default()),
            multi_children: Vec::new(),
        };
        let expected = EMsg::new(message_ids::CLIENT_LOGON_RESPONSE).with_protobuf(true);

        assert!(find_typed_message(&message, expected).is_some());
    }

    #[derive(Debug)]
    struct BlockingClientChannel {
        connected: bool,
        send_started: std::sync::Arc<Notify>,
        send_gate: std::sync::Arc<Notify>,
        receive_started: std::sync::Arc<Notify>,
        receive_gate: std::sync::Arc<Notify>,
        shutdown_started: std::sync::Arc<Notify>,
        shutdown_gate: std::sync::Arc<Notify>,
    }

    impl BlockingClientChannel {
        fn new() -> (
            Self,
            std::sync::Arc<Notify>,
            std::sync::Arc<Notify>,
            std::sync::Arc<Notify>,
        ) {
            let send_started = std::sync::Arc::new(Notify::new());
            let receive_started = std::sync::Arc::new(Notify::new());
            let shutdown_started = std::sync::Arc::new(Notify::new());
            (
                Self {
                    connected: false,
                    send_started: send_started.clone(),
                    send_gate: std::sync::Arc::new(Notify::new()),
                    receive_started: receive_started.clone(),
                    receive_gate: std::sync::Arc::new(Notify::new()),
                    shutdown_started: shutdown_started.clone(),
                    shutdown_gate: std::sync::Arc::new(Notify::new()),
                },
                send_started,
                receive_started,
                shutdown_started,
            )
        }
    }

    impl AsyncCmChannel for BlockingClientChannel {
        fn connect<'a>(
            &'a mut self,
            _endpoint: &'a CmEndpoint,
        ) -> super::super::AsyncCmChannelFuture<'a, ()> {
            self.connected = true;
            Box::pin(async { Ok(()) })
        }

        fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> super::super::AsyncCmChannelFuture<'a, ()> {
            let started = self.send_started.clone();
            let gate = self.send_gate.clone();
            Box::pin(async move {
                started.notify_one();
                gate.notified().await;
                Ok(())
            })
        }

        fn receive<'a>(
            &'a mut self,
            _buffer: &'a mut [u8],
        ) -> super::super::AsyncCmChannelFuture<'a, usize> {
            let started = self.receive_started.clone();
            let gate = self.receive_gate.clone();
            Box::pin(async move {
                started.notify_one();
                gate.notified().await;
                Ok(0)
            })
        }

        fn shutdown<'a>(&'a mut self) -> super::super::AsyncCmChannelFuture<'a, ()> {
            let started = self.shutdown_started.clone();
            let gate = self.shutdown_gate.clone();
            Box::pin(async move {
                started.notify_one();
                gate.notified().await;
                Ok(())
            })
        }

        fn close(&mut self) {
            self.connected = false;
        }

        fn is_connected(&self) -> bool {
            self.connected
        }
    }

    #[derive(Debug)]
    struct WaitingServiceChannel {
        connected: bool,
        sends: tokio::sync::mpsc::UnboundedSender<()>,
    }

    impl AsyncCmChannel for WaitingServiceChannel {
        fn connect<'a>(
            &'a mut self,
            _endpoint: &'a CmEndpoint,
        ) -> super::super::AsyncCmChannelFuture<'a, ()> {
            self.connected = true;
            Box::pin(async { Ok(()) })
        }

        fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> super::super::AsyncCmChannelFuture<'a, ()> {
            let _ = self.sends.send(());
            Box::pin(async { Ok(()) })
        }

        fn receive<'a>(
            &'a mut self,
            _buffer: &'a mut [u8],
        ) -> super::super::AsyncCmChannelFuture<'a, usize> {
            Box::pin(std::future::pending())
        }

        fn close(&mut self) {
            self.connected = false;
        }

        fn is_connected(&self) -> bool {
            self.connected
        }
    }

    #[derive(Debug)]
    struct ScriptedConnectChannel {
        connected: bool,
        outcomes: VecDeque<Result<(), super::super::AsyncTcpChannelError>>,
        attempted: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl ScriptedConnectChannel {
        fn new(
            outcomes: impl IntoIterator<Item = Result<(), super::super::AsyncTcpChannelError>>,
            attempted: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        ) -> Self {
            Self {
                connected: false,
                outcomes: outcomes.into_iter().collect(),
                attempted,
            }
        }
    }

    impl AsyncCmChannel for ScriptedConnectChannel {
        fn connect<'a>(
            &'a mut self,
            endpoint: &'a CmEndpoint,
        ) -> super::super::AsyncCmChannelFuture<'a, ()> {
            self.attempted
                .lock()
                .unwrap()
                .push(endpoint.host().to_owned());
            let outcome = self.outcomes.pop_front().unwrap_or_else(|| {
                Err(super::super::AsyncTcpChannelError::Io(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "scripted connection outcome exhausted",
                )))
            });
            self.connected = outcome.is_ok();
            Box::pin(async move { outcome })
        }

        fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> super::super::AsyncCmChannelFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn receive<'a>(
            &'a mut self,
            _buffer: &'a mut [u8],
        ) -> super::super::AsyncCmChannelFuture<'a, usize> {
            Box::pin(async { Ok(0) })
        }

        fn close(&mut self) {
            self.connected = false;
        }

        fn is_connected(&self) -> bool {
            self.connected
        }
    }

    #[derive(Debug)]
    struct BlockingConnectChannel {
        connected: bool,
        started: std::sync::Arc<Notify>,
        gate: std::sync::Arc<Notify>,
    }

    impl BlockingConnectChannel {
        fn new() -> (Self, std::sync::Arc<Notify>) {
            let started = std::sync::Arc::new(Notify::new());
            let gate = std::sync::Arc::new(Notify::new());
            (
                Self {
                    connected: false,
                    started: started.clone(),
                    gate,
                },
                started,
            )
        }
    }

    impl AsyncCmChannel for BlockingConnectChannel {
        fn connect<'a>(
            &'a mut self,
            _endpoint: &'a CmEndpoint,
        ) -> super::super::AsyncCmChannelFuture<'a, ()> {
            self.connected = true;
            let started = self.started.clone();
            let gate = self.gate.clone();
            Box::pin(async move {
                started.notify_one();
                gate.notified().await;
                Ok(())
            })
        }

        fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> super::super::AsyncCmChannelFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn receive<'a>(
            &'a mut self,
            _buffer: &'a mut [u8],
        ) -> super::super::AsyncCmChannelFuture<'a, usize> {
            Box::pin(async { Ok(0) })
        }

        fn close(&mut self) {
            self.connected = false;
        }

        fn is_connected(&self) -> bool {
            self.connected
        }
    }

    fn config() -> CmClientConfig {
        CmClientConfig {
            // The tests wait on a loopback server, so a short request deadline keeps a failure quick.
            service_method_timeout: Duration::from_secs(5),
            envelope_limits: TcpEnvelopeLimits {
                max_payload_bytes: 4096,
                max_buffered_bytes: 8192,
            },
            message_limits: MessageLimits {
                max_body_bytes: 1024,
                max_header_bytes: 256,
                max_message_bytes: 2048,
                max_proto_fields: 32,
                max_proto_field_bytes: 128,
            },
            router_limits: RouterLimits {
                max_pending: 4,
                max_unsolicited: 4,
                max_body_bytes: 1024,
            },
            proto_limits: ProtoLimits {
                max_message_bytes: 1024,
                max_field_bytes: 256,
                max_fields: 32,
                max_repeated_items: 8,
                max_multi_messages: 4,
            },
            max_multi_depth: 2,
            receive_buffer_bytes: 256,
        }
    }

    #[derive(Debug)]
    struct ScriptedReceiveChannel {
        connected: bool,
        frames: VecDeque<Vec<u8>>,
    }

    impl AsyncCmChannel for ScriptedReceiveChannel {
        fn connect<'a>(
            &'a mut self,
            _: &'a CmEndpoint,
        ) -> super::super::AsyncCmChannelFuture<'a, ()> {
            self.connected = true;
            Box::pin(async { Ok(()) })
        }

        fn send<'a>(&'a mut self, _: &'a [u8]) -> super::super::AsyncCmChannelFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn receive<'a>(
            &'a mut self,
            buffer: &'a mut [u8],
        ) -> super::super::AsyncCmChannelFuture<'a, usize> {
            let frame = self.frames.pop_front().expect("scripted frame");
            buffer[..frame.len()].copy_from_slice(&frame);
            Box::pin(async move { Ok(frame.len()) })
        }

        fn close(&mut self) {
            self.connected = false;
        }
        fn is_connected(&self) -> bool {
            self.connected
        }
    }

    #[tokio::test]
    async fn receive_typed_delivers_unsolicited_messages_past_router_capacity_in_order() {
        let mut cfg = config();
        cfg.router_limits.max_unsolicited = 1;
        let frames = [b"first".as_slice(), b"second", b"third"]
            .into_iter()
            .map(|body| {
                let payload = encode_protobuf_message_with_header(
                    EMsg::new(9999),
                    &ProtoHeaderFields::default(),
                    body,
                    cfg.message_limits,
                )
                .unwrap();
                encode_tcp_envelope(&payload, cfg.envelope_limits).unwrap()
            })
            .collect();
        let channel = ScriptedReceiveChannel {
            connected: false,
            frames,
        };
        let mut client = AsyncCmClient::new(channel, cfg).unwrap();
        let endpoint =
            CmEndpoint::new("mock.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.unwrap();
        for expected in [b"first".as_slice(), b"second", b"third"] {
            let messages = client.receive_typed().await.unwrap();
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].routed, RouteOutcome::UnsolicitedQueued);
            assert!(
                matches!(&messages[0].typed.body, TypedMessage::Unknown { body, .. } if body == expected)
            );
        }
    }

    #[tokio::test]
    async fn receive_typed_delivers_multi_children_without_saturating_private_queue() {
        let mut cfg = config();
        cfg.router_limits.max_unsolicited = 1;
        let child = |body: &[u8], target_job| {
            encode_protobuf_message_with_header(
                EMsg::new(9999),
                &ProtoHeaderFields {
                    target_job,
                    ..ProtoHeaderFields::default()
                },
                body,
                cfg.message_limits,
            )
            .unwrap()
        };
        let first = child(b"first", WireJobId::NONE);
        let second = child(b"second", WireJobId::new(42));
        let third = child(b"third", WireJobId::NONE);
        let multi = MultiMessage::from_messages(&[&first, &second, &third], cfg.proto_limits)
            .unwrap()
            .encode(cfg.proto_limits)
            .unwrap();
        let outer = encode_protobuf_message_with_header(
            EMsg::new(message_ids::MULTI),
            &ProtoHeaderFields::default(),
            &multi,
            cfg.message_limits,
        )
        .unwrap();
        let channel = ScriptedReceiveChannel {
            connected: false,
            frames: [encode_tcp_envelope(&outer, cfg.envelope_limits).unwrap()].into(),
        };
        let mut client = AsyncCmClient::new(channel, cfg).unwrap();
        let endpoint =
            CmEndpoint::new("mock.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.unwrap();
        let messages = client.receive_typed().await.unwrap();
        assert_eq!(messages.len(), 4);
        for (message, expected) in
            messages
                .iter()
                .take(3)
                .zip([b"first".as_slice(), b"second", b"third"])
        {
            assert_eq!(message.routed, RouteOutcome::UnsolicitedQueued);
            assert!(
                matches!(&message.typed.body, TypedMessage::Unknown { body, .. } if body == expected)
            );
        }
        assert!(matches!(messages[3].typed.body, TypedMessage::Multi(_)));
    }

    #[tokio::test]
    async fn receive_typed_still_enforces_router_body_limit() {
        let mut cfg = config();
        cfg.router_limits.max_body_bytes = 2;
        let payload = encode_protobuf_message_with_header(
            EMsg::new(9999),
            &ProtoHeaderFields::default(),
            b"abc",
            cfg.message_limits,
        )
        .unwrap();
        let channel = ScriptedReceiveChannel {
            connected: false,
            frames: [encode_tcp_envelope(&payload, cfg.envelope_limits).unwrap()].into(),
        };
        let mut client = AsyncCmClient::new(channel, cfg).unwrap();
        let endpoint =
            CmEndpoint::new("mock.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.unwrap();
        assert!(matches!(
            client.receive_typed().await,
            Err(AsyncCmClientError::Route(RouteError::BodyTooLarge {
                actual: 3,
                limit: 2
            }))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn unified_service_wait_sends_due_connection_heartbeat() {
        let (sends, mut sent) = tokio::sync::mpsc::unbounded_channel();
        let channel = WaitingServiceChannel {
            connected: false,
            sends,
        };
        let mut client_config = config();
        client_config.service_method_timeout = TokioDuration::from_secs(30);
        let mut client = AsyncCmClient::new(channel, client_config).expect("client");
        client
            .set_heartbeat_policy(AsyncHeartbeatPolicy {
                interval: TokioDuration::from_secs(1),
                timeout: TokioDuration::from_secs(10),
            })
            .expect("heartbeat policy");
        let endpoint =
            CmEndpoint::new("waiting.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.expect("connect");

        let waiting = tokio::spawn(async move {
            client
                .service_method_standard(
                    "PublishedFile.GetDetails#1",
                    &[],
                    EMsg::new(message_ids::SERVICE_METHOD_CALL_FROM_CLIENT).with_protobuf(true),
                )
                .await
        });
        sent.recv().await.expect("request send");

        tokio::time::advance(TokioDuration::from_millis(1_001)).await;
        tokio::time::timeout(TokioDuration::from_millis(100), sent.recv())
            .await
            .expect("heartbeat send deadline")
            .expect("heartbeat send");

        tokio::time::advance(TokioDuration::from_secs(10)).await;
        let error = waiting
            .await
            .expect("service task")
            .expect_err("silent peer");
        assert!(matches!(error, AsyncCmClientError::HeartbeatTimedOut));
    }

    #[tokio::test]
    async fn async_client_sends_and_routes_fragmented_typed_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };
            assert_eq!(request.emsg.value(), message_ids::CLIENT_LOGON);
            let body = ProtoClientLogonResponse {
                eresult: Some(1),
                legacy_out_of_game_heartbeat_seconds: Some(60),
                heartbeat_seconds: Some(30),
                cell_id: Some(7),
                client_supplied_steam_id: Some(76561198000000002),
                client_instance_id: Some(8),
                ..ProtoClientLogonResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                &ProtoHeaderFields {
                    steam_id: Some(76561198000000001),
                    client_session_id: Some(42),
                    routing_app_id: Some(753),
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&response, limits.envelope_limits).unwrap();
            stream.write_all(&envelope[..3]).await.unwrap();
            stream.write_all(&envelope[3..]).await.unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let result = client.anonymous_logon(1).await.unwrap();
        assert_eq!(result.eresult, 1);
        assert!(result.is_success());
        assert_eq!(result.steam_id, Some(76561198000000001));
        assert_eq!(result.client_session_id, Some(42));
        assert_eq!(result.routing_app_id, Some(753));
        assert_eq!(result.cell_id, Some(7));
        assert_eq!(result.client_supplied_steam_id, Some(76561198000000002));
        assert_eq!(result.client_instance_id, Some(8));
        assert_eq!(result.heartbeat_seconds, Some(30));
        assert_eq!(result.legacy_out_of_game_heartbeat_seconds, Some(60));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    fn product_info_request() -> TypedMessage {
        TypedMessage::PicsProductInfoRequest(ProtoPicsProductInfoRequest {
            apps: vec![ProtoPicsProductAppInfoRequest {
                app_id: 480,
                access_token: ProtoSecretU64::new(0),
                only_public_obsolete: Some(false),
            }],
            ..ProtoPicsProductInfoRequest::default()
        })
    }

    /// Reads one request envelope from `stream`, so a test server can answer it.
    async fn read_request_envelope(stream: &mut tokio::net::TcpStream) {
        let mut prefix = [0_u8; 8];
        stream.read_exact(&mut prefix).await.unwrap();
        let payload_len =
            usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
        let mut payload = vec![0_u8; payload_len];
        stream.read_exact(&mut payload).await.unwrap();
    }

    #[tokio::test]
    async fn a_delivered_product_info_answer_is_observable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request_envelope(&mut stream).await;
            let body = ProtoPicsProductInfoResponse::default()
                .encode(limits.proto_limits)
                .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(4_242),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&response, limits.envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        // The waiter accepts a bounded unsolicited ProductInfo answer; the observation records it.
        client
            .request_pics_product_info(&product_info_request())
            .await
            .unwrap();
        let observations = client.response_observations();
        assert_eq!(observations.product_info_responses_seen, 1);
        assert_eq!(observations.logged_off_seen, 0);
        assert!(observations.top_emsg_count >= 1);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_logged_off_answer_is_observable_when_the_request_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request_envelope(&mut stream).await;
            // A kick that arrives while the request is pending, then the link closes: the waiter
            // reports no pages, and only the observation can say Steam answered at all.
            let body = super::super::ProtoClientLoggedOff { eresult: Some(6) }
                .encode(limits.proto_limits)
                .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_LOGGED_OFF),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(4_243),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&response, limits.envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let error = match client
            .request_pics_product_info(&product_info_request())
            .await
        {
            Ok(_) => panic!("a logged-off answer must not complete a ProductInfo request"),
            Err(error) => error,
        };

        let observations = client.response_observations();
        assert_eq!(observations.product_info_responses_seen, 0);
        assert_eq!(observations.logged_off_seen, 1);
        let AsyncCmClientError::PicsProductInfoCollectionFailed { diagnostics, .. } = error else {
            panic!("expected a typed collection failure")
        };
        assert_eq!(diagnostics.pages_received, 0);
        assert_eq!(diagnostics.logged_off_seen, 1);
        assert_eq!(diagnostics.product_info_responses_seen, 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_pending_product_info_page_inside_a_multi_is_counted_before_the_link_closes() {
        // This characterizes the live signature: a Multi carrying a pending ProductInfo page plus
        // unrelated traffic, followed by a close with no terminal page. The counters must show that a
        // pending page WAS accepted, otherwise the diagnosis cannot tell "no page arrived" from
        // "the page arrived and was not counted".
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };

            // Child one: a ProductInfo page that says more pages are coming.
            let page = ProtoPicsProductInfoResponse {
                apps: vec![super::super::ProtoPicsProductAppInfo {
                    app_id: Some(480),
                    buffer: Some(vec![1, 2, 3]),
                    size: Some(3),
                    ..super::super::ProtoPicsProductAppInfo::default()
                }],
                response_pending: Some(true),
                ..ProtoPicsProductInfoResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let page_child = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE),
                &ProtoHeaderFields::default(),
                &page,
                limits.message_limits,
            )
            .unwrap();
            // Child two: unrelated but decodable session traffic.
            let unrelated = ProtoPicsAccessTokenResponse::default()
                .encode(limits.proto_limits)
                .unwrap();
            let unrelated_child = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE),
                &ProtoHeaderFields::default(),
                &unrelated,
                limits.message_limits,
            )
            .unwrap();
            let multi = MultiMessage::from_messages(
                &[page_child.as_slice(), unrelated_child.as_slice()],
                limits.proto_limits,
            )
            .unwrap()
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::MULTI),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    ..ProtoHeaderFields::default()
                },
                &multi,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
            // Close without a terminal page, exactly as the live run observed.
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let error = match client
            .request_pics_product_info(&product_info_request())
            .await
        {
            Ok(_) => panic!("an unterminated page stream must not report success"),
            Err(error) => error,
        };

        let AsyncCmClientError::PicsProductInfoCollectionFailed { diagnostics, .. } = error else {
            panic!("expected a typed collection failure")
        };
        assert!(
            diagnostics.pages_received >= 1,
            "the pending page must be counted: {diagnostics:?}"
        );
        assert_eq!(diagnostics.response_pending, Some(true));
        let observations = client.response_observations();
        assert!(observations.product_info_responses_seen >= 1);
        let emsgs: Vec<u32> = observations
            .top_emsgs
            .iter()
            .take(usize::from(observations.top_emsg_count))
            .map(|(emsg, _)| *emsg)
            .collect();
        assert!(
            emsgs.contains(&message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE)
                && emsgs.contains(&message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE),
            "the histogram must name both delivered children: {emsgs:?}"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_logoff_during_a_pending_request_fails_it_with_a_typed_reason() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request_envelope(&mut stream).await;
            let body = super::super::ProtoClientLoggedOff { eresult: Some(6) }
                .encode(limits.proto_limits)
                .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_LOGGED_OFF),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(4_244),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&response, limits.envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();
            // Deliberately keep the connection open: the client must fail on the logoff itself and
            // not merely report the peer's close.
            tokio::time::sleep(Duration::from_millis(60)).await;
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();

        let error = match client
            .request_pics_product_info(&product_info_request())
            .await
        {
            Ok(_) => panic!("a logged-off session must not answer a ProductInfo request"),
            Err(error) => error,
        };
        let AsyncCmClientError::PicsProductInfoCollectionFailed {
            source,
            diagnostics,
        } = error
        else {
            panic!("expected a typed collection failure, got {error:?}")
        };
        assert!(
            matches!(
                *source,
                AsyncCmClientError::ClientLoggedOff { result: Some(6) }
            ),
            "expected a typed logoff, got {source:?}"
        );
        // The diagnostics must name the logoff EMsg rather than leaving the caller to guess.
        assert_eq!(diagnostics.last_emsg, Some(message_ids::CLIENT_LOGGED_OFF));
        assert_eq!(diagnostics.logged_off_seen, 1);
        assert_eq!(diagnostics.pages_received, 0);

        // A session Steam has ended must not accept new work.
        assert!(matches!(
            client.send_typed_request(&product_info_request()).await,
            Err(AsyncCmClientError::ClientLoggedOff { result: Some(6) })
        ));

        // A fresh physical connection starts a new session and clears the guard.
        let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let second_address = second.local_addr().unwrap();
        let second_server = tokio::spawn(async move {
            let (mut stream, _) = second.accept().await.unwrap();
            read_request_envelope(&mut stream).await;
        });
        let second_endpoint = CmEndpoint::new(
            second_address.ip().to_string(),
            second_address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        client.connect(&second_endpoint).await.unwrap();
        assert!(client
            .send_typed_request(&product_info_request())
            .await
            .is_ok());

        server.await.unwrap();
        second_server.await.unwrap();
    }

    #[tokio::test]
    async fn an_unmodelled_response_is_fingerprinted_by_field_number() {
        // Steam answered the live ProductInfo request with six EMsg 766 messages and no 8904. EMsg
        // 766 is not in the locked schema, so the client must expose its shape instead of guessing a
        // name: here the body is fields 1 (bytes), 2 (varint), and 5 (varint), which is the shape a
        // PICS ProductInfo response would have if its EMsg were different.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request_envelope(&mut stream).await;
            let body = vec![0x0A, 0x02, 0xAA, 0xBB, 0x10, 0x01, 0x28, 0x01];
            let response = encode_protobuf_message_with_header(
                EMsg::new(766),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(4_245),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&response, limits.envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let error = match client
            .request_pics_product_info(&product_info_request())
            .await
        {
            Ok(_) => panic!("an unmodelled answer must not complete the request"),
            Err(error) => error,
        };

        let AsyncCmClientError::PicsProductInfoCollectionFailed { diagnostics, .. } = error else {
            panic!("expected a typed collection failure")
        };
        assert_eq!(diagnostics.product_info_responses_seen, 0);
        assert_eq!(diagnostics.unknown_shape_count, 1);
        let shape = diagnostics.unknown_shapes[0];
        assert_eq!(shape.emsg, 766);
        assert_eq!(shape.count, 1);
        assert_eq!(shape.body_len, 8);
        assert_eq!(shape.field_count, 3);
        assert_eq!(&shape.field_numbers[..3], &[1, 2, 5]);

        // The full observations expose the same shape for callers outside a ProductInfo wait.
        let observations = client.response_observations();
        assert_eq!(observations.unknown_shape_count, 1);
        assert_eq!(observations.unknown_shapes[0].emsg, 766);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_classifies_replayable_and_abandoned_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut first_job = None;
            for index in 0..2 {
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits)
                        .unwrap();
                let MessageHeader::Protobuf { fields, .. } = request.header else {
                    panic!("expected protobuf request")
                };
                if index == 0 {
                    first_job = Some(fields.source_job);
                }
            }

            // Answer only the first request; the second stays pending.
            let body = ProtoClientGetDepotDecryptionKeyResponse {
                eresult: Some(1),
                depot_id: Some(20),
                depot_encryption_key: Some(vec![7; 32]),
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: first_job.expect("first request job"),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&response, limits.envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();

        let request = || {
            TypedMessage::ClientGetDepotDecryptionKey(ProtoClientGetDepotDecryptionKey {
                depot_id: Some(20),
                app_id: Some(10),
            })
        };
        let (idempotent, _) = client
            .send_typed_request_with_replay(&request(), ReplaySafety::Idempotent)
            .await
            .unwrap();
        let (ordinary, _) = client
            .send_typed_request_with_replay(&request(), ReplaySafety::Never)
            .await
            .unwrap();
        assert_ne!(idempotent, ordinary);
        // Only the explicitly idempotent request is recorded; nothing is re-sent.
        assert_eq!(client.replayable_requests(), vec![idempotent]);
        assert_eq!(client.pending_len(), 2);

        // A completed request is no longer replayable, and the other one is not silently retried.
        let received = client.receive_typed().await.unwrap();
        assert_eq!(received.len(), 1);
        assert!(matches!(
            received[0].routed,
            RouteOutcome::Completed { request_id, .. } if request_id == idempotent
        ));

        let disposition = client.abandon_pending();
        assert_eq!(disposition.replayable, Vec::<RequestId>::new());
        assert_eq!(disposition.other_pending, 1);
        assert!(!disposition.is_empty());
        assert_eq!(client.pending_len(), 0);

        // Abandoning twice reports nothing further.
        let second = client.abandon_pending();
        assert!(second.is_empty());

        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_requests_and_validates_depot_key() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY
            );
            assert_eq!(
                ProtoClientGetDepotDecryptionKey::decode(request.body, limits.proto_limits)
                    .unwrap(),
                ProtoClientGetDepotDecryptionKey {
                    depot_id: Some(20),
                    app_id: Some(10),
                }
            );

            let body = ProtoClientGetDepotDecryptionKeyResponse {
                eresult: Some(1),
                depot_id: Some(20),
                depot_encryption_key: Some(vec![7; 32]),
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&response, limits.envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        assert_eq!(
            client.get_depot_decryption_key(10, 20).await.unwrap(),
            [7; 32]
        );
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_accepts_a_pushed_license_list() {
        // Steam pushes the license list instead of answering a request: the pinned reference has no
        // license request at all, and the locked schema has no ClientGetLicenses EMsg. The server here
        // therefore sends the list unprompted and never reads a request.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let body = ProtoClientLicenseList {
                eresult: Some(1),
                licenses: vec![
                    ProtoClientLicense {
                        package_id: Some(20),
                        flags: Some(1),
                        ..ProtoClientLicense::default()
                    },
                    ProtoClientLicense {
                        package_id: Some(20),
                        flags: Some(2),
                        ..ProtoClientLicense::default()
                    },
                    ProtoClientLicense {
                        package_id: Some(21),
                        ..ProtoClientLicense::default()
                    },
                ],
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_LICENSE_LIST),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let licenses = client.get_licenses().await.unwrap();
        assert_eq!(licenses.len(), 2);
        assert_eq!(licenses[0].package_id, Some(20));
        assert_eq!(licenses[1].package_id, Some(21));
        // A second call is served from the captured push without touching the link.
        assert_eq!(client.get_licenses().await.unwrap().len(), 2);
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_requests_and_validates_pics_access_tokens() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::CLIENT_PICS_ACCESS_TOKEN_REQUEST
            );
            assert_eq!(
                ProtoPicsAccessTokenRequest::decode(request.body, limits.proto_limits).unwrap(),
                ProtoPicsAccessTokenRequest {
                    package_ids: vec![20],
                    app_ids: vec![10],
                }
            );
            let body = ProtoPicsAccessTokenResponse {
                package_access_tokens: vec![ProtoPicsPackageAccessToken {
                    package_id: 20,
                    access_token: ProtoSecretU64::new(0x1122),
                }],
                package_denied_ids: Vec::new(),
                app_access_tokens: vec![ProtoPicsAppAccessToken {
                    app_id: 10,
                    access_token: ProtoSecretU64::new(0x3344),
                }],
                app_denied_ids: Vec::new(),
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client.get_pics_access_tokens(&[20], &[10]).await.unwrap();
        assert_eq!(
            response.package_access_tokens[0]
                .access_token
                .expose_secret(),
            0x1122
        );
        assert_eq!(
            response.app_access_tokens[0].access_token.expose_secret(),
            0x3344
        );
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_requests_pics_product_info_with_opaque_buffers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::CLIENT_PICS_PRODUCT_INFO_REQUEST
            );
            let request =
                ProtoPicsProductInfoRequest::decode(request.body, limits.proto_limits).unwrap();
            assert_eq!(request.apps[0].app_id, 10);
            assert_eq!(request.apps[0].only_public_obsolete, Some(false));
            assert_eq!(request.packages[0].package_id, 20);
            assert_eq!(request.meta_data_only, Some(false));
            assert_eq!(request.num_prev_failed, None);
            assert_eq!(request.single_response, None);
            let body = ProtoPicsProductInfoResponse {
                apps: vec![super::super::ProtoPicsProductAppInfo {
                    app_id: Some(10),
                    buffer: Some(vec![1, 2, 3]),
                    size: Some(3),
                    ..super::super::ProtoPicsProductAppInfo::default()
                }],
                packages: vec![super::super::ProtoPicsProductPackageInfo {
                    package_id: Some(20),
                    buffer: Some(vec![4, 5]),
                    size: Some(2),
                    ..super::super::ProtoPicsProductPackageInfo::default()
                }],
                ..ProtoPicsProductInfoResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client
            .get_pics_product_info(&[10], &[20], &[0x3344], &[0x1122])
            .await
            .unwrap();
        assert_eq!(response.apps[0].buffer.as_deref(), Some(&[1, 2, 3][..]));
        assert_eq!(response.packages[0].buffer.as_deref(), Some(&[4, 5][..]));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_requests_public_pics_product_info_with_public_metadata_shape() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::CLIENT_PICS_PRODUCT_INFO_REQUEST
            );
            let request =
                ProtoPicsProductInfoRequest::decode(request.body, limits.proto_limits).unwrap();
            assert!(request.packages.is_empty());
            assert_eq!(request.apps.len(), 1);
            assert_eq!(request.apps[0].app_id, 10);
            assert_eq!(request.apps[0].access_token.expose_secret(), 0);
            assert_eq!(request.apps[0].only_public_obsolete, Some(false));
            assert_eq!(request.meta_data_only, Some(false));
            assert_eq!(request.num_prev_failed, None);
            assert_eq!(request.supports_package_tokens_obsolete, None);
            assert_eq!(request.sequence_number, None);
            assert_eq!(request.single_response, None);

            let body = ProtoPicsProductInfoResponse {
                apps: vec![super::super::ProtoPicsProductAppInfo {
                    app_id: Some(10),
                    buffer: Some(vec![1, 2, 3]),
                    size: Some(3),
                    ..super::super::ProtoPicsProductAppInfo::default()
                }],
                ..ProtoPicsProductInfoResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client.get_pics_public_product_info(10).await.unwrap();
        assert_eq!(response.apps[0].buffer.as_deref(), Some(&[1, 2, 3][..]));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_reports_product_info_timeout_transport_diagnostics() {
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
            assert_eq!(
                u32::from_le_bytes(prefix[4..].try_into().unwrap()),
                crate::CM_TCP_MAGIC
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig {
            read_timeout: Duration::from_millis(25),
            ..super::super::AsyncTcpChannelConfig::default()
        })
        .unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let error = client.get_pics_public_product_info(10).await.unwrap_err();
        let AsyncCmClientError::PicsProductInfoCollectionFailed {
            diagnostics,
            source,
        } = error
        else {
            panic!("unexpected error: {error:?}");
        };
        assert!(matches!(
            *source,
            AsyncCmClientError::Link(AsyncTcpLinkError::Channel(
                super::super::AsyncTcpChannelError::ReadTimeout
            ))
        ));
        assert!(diagnostics.request_send_completed);
        assert!(diagnostics.request_bytes.unwrap() > 8);
        assert_eq!(diagnostics.read_timeout_ms, Some(25));
        assert_eq!(diagnostics.channel_bytes_received, Some(0));
        assert_eq!(diagnostics.receive_bytes, 0);
        assert_eq!(diagnostics.complete_envelopes, 0);
        assert_eq!(diagnostics.emsgs_decoded, 0);
        assert_eq!(diagnostics.messages_received, 0);
        assert_eq!(diagnostics.last_emsg, None);
        assert_eq!(diagnostics.failure_stage, Some("transport_receive"));
        assert_eq!(diagnostics.pages_received, 0);
        assert_eq!(diagnostics.response_pending, None);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_accepts_product_info_inside_job_correlated_multi() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::CLIENT_PICS_PRODUCT_INFO_REQUEST
            );

            let body = ProtoPicsProductInfoResponse {
                apps: vec![super::super::ProtoPicsProductAppInfo {
                    app_id: Some(10),
                    buffer: Some(vec![7, 8, 9]),
                    size: Some(3),
                    ..super::super::ProtoPicsProductAppInfo::default()
                }],
                ..ProtoPicsProductInfoResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let child = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE),
                &ProtoHeaderFields::default(),
                &body,
                limits.message_limits,
            )
            .unwrap();
            let multi = MultiMessage::from_messages(&[child.as_slice()], limits.proto_limits)
                .unwrap()
                .encode(limits.proto_limits)
                .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::MULTI),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    ..ProtoHeaderFields::default()
                },
                &multi,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client.get_pics_public_product_info(10).await.unwrap();
        assert_eq!(response.apps[0].buffer.as_deref(), Some(&[7, 8, 9][..]));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_collects_pics_product_info_pages_until_response_is_complete() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::CLIENT_PICS_PRODUCT_INFO_REQUEST
            );

            for (app_id, pending) in [(10, true), (11, false)] {
                let body = ProtoPicsProductInfoResponse {
                    apps: vec![super::super::ProtoPicsProductAppInfo {
                        app_id: Some(app_id),
                        buffer: Some(vec![u8::try_from(app_id).unwrap()]),
                        size: Some(1),
                        ..super::super::ProtoPicsProductAppInfo::default()
                    }],
                    response_pending: Some(pending),
                    ..ProtoPicsProductInfoResponse::default()
                }
                .encode(limits.proto_limits)
                .unwrap();
                let response = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE),
                    &ProtoHeaderFields {
                        source_job: WireJobId::new(99),
                        target_job: if pending {
                            WireJobId::NONE
                        } else {
                            fields.source_job
                        },
                        ..ProtoHeaderFields::default()
                    },
                    &body,
                    limits.message_limits,
                )
                .unwrap();
                let response = if pending {
                    let multi =
                        MultiMessage::from_messages(&[response.as_slice()], limits.proto_limits)
                            .unwrap()
                            .encode(limits.proto_limits)
                            .unwrap();
                    encode_protobuf_message_with_header(
                        EMsg::new(message_ids::MULTI),
                        &ProtoHeaderFields {
                            source_job: WireJobId::new(100),
                            target_job: fields.source_job,
                            ..ProtoHeaderFields::default()
                        },
                        &multi,
                        limits.message_limits,
                    )
                    .unwrap()
                } else {
                    response
                };
                stream
                    .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                    .await
                    .unwrap();
            }
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client
            .get_pics_product_info(&[10, 11], &[], &[0x3344, 0x5566], &[])
            .await
            .unwrap();
        assert_eq!(response.apps.len(), 2);
        assert_eq!(response.apps[0].app_id, Some(10));
        assert_eq!(response.apps[1].app_id, Some(11));
        assert_eq!(response.response_pending, Some(false));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_requests_manifest_code_and_cdn_token() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            for (expected_method, expected_body, response_body) in [
                (
                    "ContentServerDirectory.GetManifestRequestCode#1",
                    ProtoGetManifestRequestCodeRequest {
                        app_id: Some(10),
                        depot_id: Some(20),
                        manifest_id: Some(30),
                        // The public/default branch is omitted on the wire. The byte-for-byte
                        // assertion below fails if app_branch is ever sent again.
                        ..ProtoGetManifestRequestCodeRequest::default()
                    }
                    .encode(limits.proto_limits)
                    .unwrap(),
                    ProtoGetManifestRequestCodeResponse {
                        manifest_request_code: Some(40),
                    }
                    .encode(limits.proto_limits)
                    .unwrap(),
                ),
                (
                    "ContentServerDirectory.GetCDNAuthToken#1",
                    ProtoGetCdnAuthTokenRequest {
                        depot_id: Some(20),
                        host_name: Some("cdn.example".to_owned()),
                        app_id: Some(10),
                    }
                    .encode(limits.proto_limits)
                    .unwrap(),
                    super::super::ProtoGetCdnAuthTokenResponse {
                        token: Some(super::super::ProtoSecretString::new("cdn-secret")),
                        expiration_time: Some(1234),
                    }
                    .encode(limits.proto_limits)
                    .unwrap(),
                ),
                (
                    "ContentServerDirectory.GetServersForSteamPipe#1",
                    super::super::ProtoGetServersForSteamPipeRequest {
                        cell_id: Some(7),
                        max_servers: Some(2),
                    }
                    .encode(limits.proto_limits)
                    .unwrap(),
                    super::super::ProtoGetServersForSteamPipeResponse {
                        servers: vec![ProtoContentServerInfo {
                            server_type: Some("CDN".to_owned()),
                            source_id: Some(1),
                            cell_id: Some(7),
                            load: Some(2),
                            host: Some("cdn.example".to_owned()),
                            vhost: Some("cdn.example".to_owned()),
                            use_as_proxy: Some(false),
                            https_support: Some("443".to_owned()),
                            allowed_app_ids: Vec::new(),
                        }],
                        no_change: Some(false),
                    }
                    .encode(limits.proto_limits)
                    .unwrap(),
                ),
            ] {
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits)
                        .unwrap();
                let MessageHeader::Protobuf { fields, .. } = request.header else {
                    panic!("expected protobuf request")
                };
                assert_eq!(
                    request.emsg.value(),
                    message_ids::CLIENT_SERVICE_METHOD_LEGACY
                );
                let request_body =
                    ProtoClientServiceMethodLegacy::decode(request.body, limits.proto_limits)
                        .unwrap();
                assert_eq!(request_body.method_name.as_deref(), Some(expected_method));
                assert_eq!(request_body.serialized_method, Some(expected_body));
                if expected_method == "ContentServerDirectory.GetManifestRequestCode#1" {
                    let manifest_request = ProtoGetManifestRequestCodeRequest::decode(
                        request_body.serialized_method.as_deref().unwrap(),
                        limits.proto_limits,
                    )
                    .unwrap();
                    // The public/default branch must be absent from the wire; the service treats an
                    // absent branch as public. Re-adding `app_branch` fails this assertion.
                    assert_eq!(manifest_request.app_branch, None);
                }
                let body = ProtoClientServiceMethodLegacyResponse {
                    method_name: Some(expected_method.to_owned()),
                    serialized_method_response: Some(response_body),
                }
                .encode(limits.proto_limits)
                .unwrap();
                let response = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::CLIENT_SERVICE_METHOD_LEGACY_RESPONSE),
                    &ProtoHeaderFields {
                        result: Some(1),
                        source_job: WireJobId::new(99),
                        target_job: fields.source_job,
                        ..ProtoHeaderFields::default()
                    },
                    &body,
                    limits.message_limits,
                )
                .unwrap();
                stream
                    .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                    .await
                    .unwrap();
            }
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        assert_eq!(
            client.get_manifest_request_code(10, 20, 30).await.unwrap(),
            40
        );
        let (token, expiration) = client
            .get_cdn_auth_token(10, 20, "cdn.example")
            .await
            .unwrap();
        assert_eq!(token.expose_secret(), "cdn-secret");
        assert_eq!(expiration, 1234);
        let servers = client.get_content_servers(7, 2).await.unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].host.as_deref(), Some("cdn.example"));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_requests_password_rsa_key_through_standard_service() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected standard service protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::SERVICE_METHOD_CALL_FROM_CLIENT_NON_AUTHED
            );
            assert_eq!(
                fields.target_job_name.as_deref(),
                Some("Authentication.GetPasswordRSAPublicKey#1")
            );
            assert_eq!(
                super::super::GetPasswordRsaPublicKeyRequest::decode(
                    request.body,
                    limits.proto_limits
                )
                .unwrap()
                .account_name
                .as_deref(),
                Some("account")
            );

            let body = super::super::GetPasswordRsaPublicKeyResponse {
                publickey_mod: Some("modulus".to_owned()),
                publickey_exp: Some("exponent".to_owned()),
                timestamp: Some(1234),
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::SERVICE_METHOD_RESPONSE),
                &ProtoHeaderFields {
                    target_job: fields.source_job,
                    target_job_name: Some("Authentication.GetPasswordRSAPublicKey#1".to_owned()),
                    result: Some(1),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client.get_password_rsa_public_key("account").await.unwrap();
        assert_eq!(response.publickey_mod.as_deref(), Some("modulus"));
        assert_eq!(response.publickey_exp.as_deref(), Some("exponent"));
        assert_eq!(response.timestamp, Some(1234));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[test]
    fn interactive_reads_use_their_narrow_stale_link_deadlines() {
        assert_eq!(
            published_file_get_details_timeout(Duration::from_secs(60)),
            Duration::from_secs(5)
        );
        assert_eq!(
            interactive_service_timeout(
                Duration::from_secs(60),
                PUBLISHED_FILE_QUERY_FILES_TIMEOUT
            ),
            Duration::from_secs(8)
        );
        assert_eq!(
            interactive_service_timeout(
                Duration::from_secs(60),
                PUBLISHED_FILE_GET_USER_FILES_TIMEOUT
            ),
            Duration::from_secs(8)
        );
        assert_eq!(
            interactive_service_timeout(Duration::from_secs(60), COMMUNITY_COMMENTS_TIMEOUT),
            Duration::from_secs(5)
        );
        assert_eq!(
            interactive_service_timeout(Duration::from_secs(60), PLAYER_PLAYTIME_TIMEOUT),
            Duration::from_secs(5)
        );
        assert_eq!(
            interactive_service_timeout(Duration::from_secs(3), PLAYER_PLAYTIME_TIMEOUT),
            Duration::from_secs(3)
        );
    }

    #[tokio::test]
    async fn async_client_reads_workshop_details_through_the_published_file_service() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected standard service protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::SERVICE_METHOD_CALL_FROM_CLIENT
            );
            assert_eq!(
                fields.target_job_name.as_deref(),
                Some("PublishedFile.GetDetails#1")
            );
            let decoded = super::super::ProtoPublishedFileGetDetailsRequest::decode(
                request.body,
                limits.proto_limits,
            )
            .unwrap();
            assert_eq!(decoded.published_file_ids, vec![1_513_497_429]);
            assert_eq!(decoded.app_id, Some(431_960));

            let body = super::super::ProtoPublishedFileGetDetailsResponse {
                published_file_details: vec![super::super::ProtoPublishedFileDetails {
                    result: 1,
                    published_file_id: 1_513_497_429,
                    title: Some("A synthetic wallpaper".to_owned()),
                    file_size: 4_194_304,
                    ..super::super::ProtoPublishedFileDetails::default()
                }],
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::SERVICE_METHOD_RESPONSE),
                &ProtoHeaderFields {
                    target_job: fields.source_job,
                    target_job_name: Some("PublishedFile.GetDetails#1".to_owned()),
                    result: Some(1),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client
            .published_file_get_details(&super::super::ProtoPublishedFileGetDetailsRequest {
                published_file_ids: vec![1_513_497_429],
                include_tags: true,
                include_children: false,
                app_id: Some(431_960),
            })
            .await
            .unwrap();
        assert_eq!(response.published_file_details.len(), 1);
        assert_eq!(
            response.published_file_details[0].title.as_deref(),
            Some("A synthetic wallpaper")
        );
        assert_eq!(response.published_file_details[0].file_size, 4_194_304);
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_searches_workshop_items_through_the_published_file_service() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected standard service protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::SERVICE_METHOD_CALL_FROM_CLIENT
            );
            assert_eq!(
                fields.target_job_name.as_deref(),
                Some("PublishedFile.QueryFiles#1")
            );
            let decoded = super::super::ProtoPublishedFileQueryFilesRequest::decode(
                request.body,
                limits.proto_limits,
            )
            .unwrap();
            assert_eq!(
                decoded.query_type,
                super::super::QUERY_TYPE_RANKED_BY_TEXT_SEARCH
            );
            assert_eq!(decoded.app_id, 431_960);
            assert_eq!(decoded.num_per_page, 8);
            assert_eq!(decoded.search_text.as_deref(), Some("synthetic query"));

            let body = super::super::ProtoPublishedFileQueryFilesResponse {
                total: 1,
                published_file_details: vec![super::super::ProtoPublishedFileDetails {
                    result: 1,
                    published_file_id: 1_513_497_429,
                    title: Some("A synthetic wallpaper".to_owned()),
                    ..super::super::ProtoPublishedFileDetails::default()
                }],
                next_cursor: None,
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::SERVICE_METHOD_RESPONSE),
                &ProtoHeaderFields {
                    target_job: fields.source_job,
                    target_job_name: Some("PublishedFile.QueryFiles#1".to_owned()),
                    result: Some(1),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client
            .published_file_query_files(&super::super::ProtoPublishedFileQueryFilesRequest {
                query_type: super::super::QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
                page: 1,
                num_per_page: 8,
                creator_app_id: 431_960,
                app_id: 431_960,
                search_text: Some("synthetic query".to_owned()),
                required_tags: Vec::new(),
                excluded_tags: Vec::new(),
                days: None,
                language: None,
                created_range: None,
                tag_groups: Vec::new(),
                match_all_tags: false,
                return_details: true,
                result_fields: Default::default(),
            })
            .await
            .unwrap();
        assert_eq!(response.total, 1);
        assert_eq!(response.published_file_details.len(), 1);
        assert_eq!(
            response.published_file_details[0].published_file_id,
            1_513_497_429
        );
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_reads_a_comment_thread_through_the_community_service() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected standard service protobuf request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::SERVICE_METHOD_CALL_FROM_CLIENT
            );
            assert_eq!(
                fields.target_job_name.as_deref(),
                Some("Community.GetCommentThread#1")
            );
            let decoded = super::super::ProtoCommunityGetCommentThreadRequest::decode(
                request.body,
                limits.proto_limits,
            )
            .unwrap();
            assert_eq!(decoded.steam_id, 76_561_197_999_999_999);
            assert_eq!(decoded.feature_id, 1_513_497_429);
            assert_eq!(
                decoded.comment_thread_type,
                super::super::COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC
            );
            assert_eq!(
                decoded.feature_id2,
                super::super::COMMENT_THREAD_FEATURE2_PUBLISHED_FILE
            );
            assert_eq!(decoded.count, 50);
            assert!(decoded.oldest_first);

            let body = super::super::ProtoCommunityGetCommentThreadResponse {
                comments: vec![super::super::ProtoCommunityComment {
                    comment_id: 7,
                    author_id: Some(2),
                    created_at: Some(1_700_000_000),
                    body: Some("A synthetic comment".to_owned()),
                }],
                total_count: Some(1),
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::SERVICE_METHOD_RESPONSE),
                &ProtoHeaderFields {
                    target_job: fields.source_job,
                    target_job_name: Some("Community.GetCommentThread#1".to_owned()),
                    result: Some(1),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client
            .published_file_comments(&super::super::ProtoCommunityGetCommentThreadRequest {
                steam_id: 76_561_197_999_999_999,
                comment_thread_type: super::super::COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
                feature_id: 1_513_497_429,
                feature_id2: super::super::COMMENT_THREAD_FEATURE2_PUBLISHED_FILE,
                start: 0,
                count: 50,
                oldest_first: true,
            })
            .await
            .unwrap();
        assert_eq!(response.comments.len(), 1);
        assert_eq!(response.comments[0].comment_id, 7);
        assert_eq!(
            response.comments[0].body.as_deref(),
            Some("A synthetic comment")
        );
        assert_eq!(response.total_count, Some(1));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_writes_a_comment_through_the_community_service() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected standard service protobuf request")
            };
            assert_eq!(
                fields.target_job_name.as_deref(),
                Some("Community.PostCommentToThread#1")
            );
            let decoded = super::super::ProtoCommunityPostCommentToThreadRequest::decode(
                request.body,
                limits.proto_limits,
            )
            .unwrap();
            assert_eq!(decoded.steam_id, 76_561_197_999_999_999);
            assert_eq!(decoded.feature_id, 1_513_497_429);
            assert_eq!(decoded.text, "A synthetic comment");
            assert_eq!(decoded.parent_comment_id, None);

            let body = super::super::ProtoCommunityPostCommentToThreadResponse { comment_id: 7 }
                .encode(limits.proto_limits)
                .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::SERVICE_METHOD_RESPONSE),
                &ProtoHeaderFields {
                    target_job: fields.source_job,
                    target_job_name: Some("Community.PostCommentToThread#1".to_owned()),
                    result: Some(1),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let response = client
            .published_file_post_comment(&super::super::ProtoCommunityPostCommentToThreadRequest {
                steam_id: 76_561_197_999_999_999,
                comment_thread_type: super::super::COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
                feature_id: 1_513_497_429,
                feature_id2: super::super::COMMENT_THREAD_FEATURE2_PUBLISHED_FILE,
                text: "A synthetic comment".to_owned(),
                parent_comment_id: None,
            })
            .await
            .unwrap();
        assert_eq!(response.comment_id, 7);
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_unsubscribes_through_the_subscription_list_type() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected standard service protobuf request")
            };
            assert_eq!(
                fields.target_job_name.as_deref(),
                Some("PublishedFile.Unsubscribe#1")
            );
            let decoded = super::super::ProtoPublishedFileSubscribeRequest::decode(
                request.body,
                limits.proto_limits,
            )
            .unwrap();
            assert_eq!(decoded.published_file_id, 1_513_497_429);
            assert_eq!(
                decoded.list_type,
                Some(super::super::SUBSCRIPTION_LIST_TYPE)
            );

            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::SERVICE_METHOD_RESPONSE),
                &ProtoHeaderFields {
                    target_job: fields.source_job,
                    target_job_name: Some("PublishedFile.Unsubscribe#1".to_owned()),
                    result: Some(1),
                    ..ProtoHeaderFields::default()
                },
                &[],
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        client
            .published_file_set_subscribed(1_513_497_429, false)
            .await
            .unwrap();
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_mutates_a_favorite_through_the_favorites_list_type() {
        // The direction is which method is called, not a field, so both directions are driven here and the
        // body the service receives is decoded and checked against the locked field numbers: the favourites
        // list type travels, and no App is invented.
        for (favorited, method) in [
            (true, "PublishedFile.Subscribe#1"),
            (false, "PublishedFile.Unsubscribe#1"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let limits = config();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut prefix = [0_u8; 8];
                stream.read_exact(&mut prefix).await.unwrap();
                let payload_len =
                    usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
                let mut payload = vec![0_u8; payload_len];
                stream.read_exact(&mut payload).await.unwrap();
                let envelope = [prefix.as_slice(), payload.as_slice()].concat();
                let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
                let request =
                    decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits)
                        .unwrap();
                let MessageHeader::Protobuf { fields, .. } = request.header else {
                    panic!("expected standard service protobuf request")
                };
                assert_eq!(fields.target_job_name.as_deref(), Some(method));
                let decoded = super::super::ProtoPublishedFileSubscribeRequest::decode(
                    request.body,
                    limits.proto_limits,
                )
                .unwrap();
                assert_eq!(decoded.published_file_id, 1_513_497_429);
                assert_eq!(decoded.list_type, Some(2));

                // The relationship response carries no fields, so the empty body is the whole answer.
                let response = encode_protobuf_message_with_header(
                    EMsg::new(message_ids::SERVICE_METHOD_RESPONSE),
                    &ProtoHeaderFields {
                        target_job: fields.source_job,
                        target_job_name: Some(method.to_owned()),
                        result: Some(1),
                        ..ProtoHeaderFields::default()
                    },
                    &[],
                    limits.message_limits,
                )
                .unwrap();
                stream
                    .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                    .await
                    .unwrap();
            });

            let endpoint = CmEndpoint::new(
                address.ip().to_string(),
                address.port(),
                super::super::CmTransport::Tcp,
            )
            .unwrap();
            let channel =
                AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
            let mut client = AsyncCmClient::new(channel, config()).unwrap();
            client.connect(&endpoint).await.unwrap();
            client
                .published_file_set_favorited(1_513_497_429, favorited)
                .await
                .unwrap();
            assert_eq!(client.pending_len(), 0);
            server.await.unwrap();
        }
    }

    #[test]
    fn an_anonymous_session_retains_the_assigned_body_identity_when_the_header_has_none() {
        assert_eq!(
            anonymous_session_steam_id(None, Some(76_561_198_000_000_002)),
            Some(76_561_198_000_000_002)
        );
        assert_eq!(
            anonymous_session_steam_id(Some(76_561_198_000_000_001), Some(76_561_198_000_000_002)),
            Some(76_561_198_000_000_001)
        );
    }

    #[test]
    fn a_token_logon_header_always_names_an_account() {
        // The reference computes the header SteamID from logon details whose account id defaults to 0, so a
        // token logon - which has no account id to supply - still names the blank-account individual id
        // rather than presenting a zero SteamID.
        assert_eq!(header_steam_id(None), BLANK_ACCOUNT_STEAM_ID);
        assert_eq!(header_steam_id(Some(0)), BLANK_ACCOUNT_STEAM_ID);
        assert_eq!(
            header_steam_id(Some(76_561_198_000_000_001)),
            76_561_198_000_000_001
        );
    }

    #[tokio::test]
    async fn async_client_access_token_logon_uses_account_header_and_current_logon_fields() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf logon request")
            };
            assert_eq!(request.emsg.value(), message_ids::CLIENT_LOGON);
            assert_eq!(fields.steam_id, Some(76561198000000001));
            assert_eq!(fields.client_session_id, Some(0));
            let logon =
                super::super::ProtoClientLogon::decode(request.body, limits.proto_limits).unwrap();
            assert_eq!(logon.account_name.as_deref(), Some("account"));
            assert_eq!(logon.protocol_version, Some(65_581));
            assert_eq!(logon.cell_id, Some(7));
            assert_eq!(logon.client_package_version, Some(1771));
            assert_eq!(logon.client_os_type, Some((-184_i32) as u32));
            assert_eq!(logon.supports_rate_limit_response, Some(true));
            // The auth session that issued this token was persistent, and the reference keeps the two in step;
            // a mismatch is the one logon shape neither the sample nor the downloader ever sends.
            assert_eq!(logon.should_remember_password, Some(true));
            assert!(logon.access_token.is_some());
            assert!(logon.machine_id.is_some());

            let body = ProtoClientLogonResponse {
                eresult: Some(1),
                heartbeat_seconds: Some(30),
                cell_id: Some(7),
                client_supplied_steam_id: Some(76561198000000001),
                ..ProtoClientLogonResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: fields.source_job,
                    steam_id: Some(76561198000000001),
                    client_session_id: Some(0),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let result = client
            .access_token_logon(
                "account",
                super::super::ProtoSecretString::new("access-token"),
                Some(76561198000000001),
                Some(7),
                Some(super::super::synthetic_machine_id(b"test-machine")),
                65_581,
            )
            .await
            .unwrap();
        assert_eq!(result.eresult, 1);
        assert_eq!(result.heartbeat_seconds, Some(30));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_stamps_the_logon_session_identity_on_later_requests() {
        // The pinned reference assigns the session SteamID and session id to every outgoing message.
        // An entitlement-scoped request such as PICS ProductInfo sent without them is a request the
        // reference never makes, so after logon both values must be on the wire.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf {
                fields: logon_fields,
                ..
            } = request.header
            else {
                panic!("expected protobuf logon request")
            };

            let body = ProtoClientLogonResponse {
                eresult: Some(1),
                heartbeat_seconds: Some(30),
                ..ProtoClientLogonResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                &ProtoHeaderFields {
                    source_job: WireJobId::new(99),
                    target_job: logon_fields.source_job,
                    steam_id: Some(76561198000000001),
                    client_session_id: Some(42),
                    ..ProtoHeaderFields::default()
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();

            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let request =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = request.header else {
                panic!("expected protobuf PICS request")
            };
            assert_eq!(
                request.emsg.value(),
                message_ids::CLIENT_PICS_ACCESS_TOKEN_REQUEST
            );
            assert_eq!(fields.steam_id, Some(76561198000000001));
            assert_eq!(fields.client_session_id, Some(42));
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let result = client
            .access_token_logon(
                "account",
                super::super::ProtoSecretString::new("access-token"),
                Some(76561198000000001),
                Some(7),
                Some(super::super::synthetic_machine_id(b"test-machine")),
                65_581,
            )
            .await
            .unwrap();
        assert_eq!(result.eresult, 1);
        assert_eq!(result.client_session_id, Some(42));
        client
            .send_typed_request(&TypedMessage::PicsAccessTokenRequest(
                ProtoPicsAccessTokenRequest {
                    package_ids: Vec::new(),
                    app_ids: vec![480],
                },
            ))
            .await
            .unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_accepts_uncorrelated_extended_logon_response_in_multi() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();

            let body = ProtoClientLogonResponse {
                eresult: Some(1),
                heartbeat_seconds: Some(30),
                cell_id: Some(7),
                client_supplied_steam_id: Some(76561198000000001),
                ..ProtoClientLogonResponse::default()
            }
            .encode(limits.proto_limits)
            .unwrap();
            let child = encode_extended_message(
                EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
                ExtendedHeader {
                    target_job: WireJobId::new(0xdead),
                    source_job: WireJobId::new(99),
                    steam_id: 76561198000000001,
                    session_id: 0,
                },
                &body,
                limits.message_limits,
            )
            .unwrap();
            let multi =
                MultiMessage::from_messages(&[child.as_slice()], limits.proto_limits).unwrap();
            let response = encode_protobuf_message_with_header(
                EMsg::new(message_ids::MULTI),
                &ProtoHeaderFields::default(),
                &multi.encode(limits.proto_limits).unwrap(),
                limits.message_limits,
            )
            .unwrap();
            stream
                .write_all(&encode_tcp_envelope(&response, limits.envelope_limits).unwrap())
                .await
                .unwrap();
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let result = client
            .access_token_logon(
                "account",
                super::super::ProtoSecretString::new("access-token"),
                Some(76561198000000001),
                Some(7),
                Some(super::super::synthetic_machine_id(b"test-machine")),
                65_581,
            )
            .await
            .unwrap();

        assert_eq!(result.eresult, 1);
        assert_eq!(result.heartbeat_seconds, Some(30));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[test]
    fn content_service_calls_reject_invalid_inputs() {
        assert!(matches!(
            validate_manifest_request(0, 20, 30),
            Err(AsyncCmClientError::InvalidManifestRequest)
        ));
        assert!(matches!(
            validate_cdn_auth_request(10, 20, "bad\nhost"),
            Err(AsyncCmClientError::InvalidCdnAuthToken)
        ));
        assert!(matches!(
            validate_pics_ids(&[20, 20], &[10]),
            Err(AsyncCmClientError::InvalidPicsRequest)
        ));
        assert!(matches!(
            validate_pics_response(
                &ProtoPicsAccessTokenResponse {
                    package_access_tokens: Vec::new(),
                    package_denied_ids: vec![20],
                    app_access_tokens: Vec::new(),
                    app_denied_ids: Vec::new(),
                },
                &[20],
                &[]
            ),
            Err(AsyncCmClientError::PicsTokenDenied {
                id: 20,
                is_app: false
            })
        ));
    }

    #[test]
    fn depot_key_response_rejects_failure_identity_and_length() {
        assert!(matches!(
            validate_depot_key_response(
                20,
                ProtoClientGetDepotDecryptionKeyResponse {
                    eresult: Some(15),
                    depot_id: Some(20),
                    depot_encryption_key: Some(vec![7; 32]),
                }
            ),
            Err(AsyncCmClientError::DepotKeyFailed { result: 15 })
        ));
        assert!(matches!(
            validate_depot_key_response(
                20,
                ProtoClientGetDepotDecryptionKeyResponse {
                    eresult: Some(1),
                    depot_id: Some(21),
                    depot_encryption_key: Some(vec![7; 32]),
                }
            ),
            Err(AsyncCmClientError::DepotKeyIdentityMismatch {
                expected: 20,
                actual: Some(21)
            })
        ));
        assert!(matches!(
            validate_depot_key_response(
                20,
                ProtoClientGetDepotDecryptionKeyResponse {
                    eresult: Some(1),
                    depot_id: Some(20),
                    depot_encryption_key: Some(vec![7; 31]),
                }
            ),
            Err(AsyncCmClientError::InvalidDepotKeyLength { actual: 31 })
        ));
    }

    #[tokio::test]
    async fn async_client_answers_connection_heartbeat_without_pending_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let heartbeat = encode_client_heartbeat(
                &ProtoHeaderFields {
                    source_job: WireJobId::new(17),
                    ..ProtoHeaderFields::default()
                },
                super::super::ClientHeartbeat { send_reply: true },
                limits.message_limits,
            )
            .unwrap();
            let envelope = encode_tcp_envelope(&heartbeat, limits.envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();

            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let message =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            let MessageHeader::Protobuf { fields, .. } = message.header else {
                panic!("expected protobuf heartbeat response")
            };
            assert_eq!(message.emsg.value(), message_ids::CLIENT_HEARTBEAT);
            assert_eq!(fields.target_job, WireJobId::new(17));
            assert_eq!(message.body, &[]);
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client.connect(&endpoint).await.unwrap();
        let received = client.receive_typed().await.unwrap();
        assert_eq!(received.len(), 1);
        assert!(matches!(
            received[0].routed,
            RouteOutcome::Heartbeat {
                source_job,
                body: super::super::ClientHeartbeat { send_reply: true },
                ..
            } if source_job == WireJobId::new(17)
        ));
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_polls_due_heartbeat_without_creating_pending_state() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limits = config();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let payload_len =
                usize::try_from(u32::from_le_bytes(prefix[..4].try_into().unwrap())).unwrap();
            let mut payload = vec![0_u8; payload_len];
            stream.read_exact(&mut payload).await.unwrap();
            let envelope = [prefix.as_slice(), payload.as_slice()].concat();
            let payload = decode_tcp_envelope(&envelope, limits.envelope_limits).unwrap();
            let message =
                decode_message(payload, LegacyHeaderKind::Basic, limits.message_limits).unwrap();
            assert_eq!(message.emsg.value(), message_ids::CLIENT_HEARTBEAT);
            assert_eq!(message.body, &[0x08, 0x01]);
        });

        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client
            .set_heartbeat_policy(AsyncHeartbeatPolicy {
                interval: TokioDuration::from_millis(1),
                timeout: TokioDuration::from_secs(1),
            })
            .unwrap();
        client.connect(&endpoint).await.unwrap();
        sleep(TokioDuration::from_millis(2)).await;
        assert_eq!(
            client.poll_heartbeat().await.unwrap(),
            AsyncHeartbeatDecision::Send
        );
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_timeout_closes_and_drops_pending_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            sleep(TokioDuration::from_millis(50)).await;
        });
        let endpoint = CmEndpoint::new(
            address.ip().to_string(),
            address.port(),
            super::super::CmTransport::Tcp,
        )
        .unwrap();
        let channel = AsyncTcpChannel::new(super::super::AsyncTcpChannelConfig::default()).unwrap();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        client
            .set_heartbeat_policy(AsyncHeartbeatPolicy {
                interval: TokioDuration::from_millis(1),
                timeout: TokioDuration::from_millis(2),
            })
            .unwrap();
        client.connect(&endpoint).await.unwrap();
        client.send_anonymous_logon(1).await.unwrap();
        sleep(TokioDuration::from_millis(4)).await;
        assert!(matches!(
            client.poll_heartbeat().await,
            Err(AsyncCmClientError::HeartbeatTimedOut)
        ));
        assert!(!client.is_connected());
        assert_eq!(client.pending_len(), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_client_cancelling_typed_request_clears_pending_and_closes() {
        let (channel, send_started, _receive_started, _shutdown_started) =
            BlockingClientChannel::new();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint = CmEndpoint::new("test.invalid", 1, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.unwrap();

        let mut request = Box::pin(client.send_anonymous_logon(1));
        tokio::select! {
            result = &mut request => panic!("blocked request completed: {result:?}"),
            _ = send_started.notified() => {}
        }
        drop(request);

        assert!(!client.is_connected());
        assert!(!client.link().channel().is_connected());
        assert_eq!(client.pending_len(), 0);
    }

    #[tokio::test]
    async fn async_client_cancelling_receive_closes_and_clears_router() {
        let (channel, _send_started, receive_started, _shutdown_started) =
            BlockingClientChannel::new();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint = CmEndpoint::new("test.invalid", 1, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.unwrap();

        let mut receive = Box::pin(client.receive_typed());
        tokio::select! {
            result = &mut receive => panic!("blocked receive completed: {result:?}"),
            _ = receive_started.notified() => {}
        }
        drop(receive);

        assert!(!client.is_connected());
        assert!(!client.link().channel().is_connected());
        assert_eq!(client.pending_len(), 0);
    }

    #[tokio::test]
    async fn async_client_cancelling_heartbeat_closes_the_link() {
        let (channel, send_started, _receive_started, _shutdown_started) =
            BlockingClientChannel::new();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint = CmEndpoint::new("test.invalid", 1, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.unwrap();

        let mut heartbeat = Box::pin(client.send_heartbeat(true));
        tokio::select! {
            result = &mut heartbeat => panic!("blocked heartbeat completed: {result:?}"),
            _ = send_started.notified() => {}
        }
        drop(heartbeat);

        assert!(!client.is_connected());
        assert!(!client.link().channel().is_connected());
        assert_eq!(client.pending_len(), 0);
    }

    #[tokio::test]
    async fn async_client_cancelling_shutdown_closes_the_link() {
        let (channel, _send_started, _receive_started, shutdown_started) =
            BlockingClientChannel::new();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint = CmEndpoint::new("test.invalid", 1, super::super::CmTransport::Tcp).unwrap();
        client.connect(&endpoint).await.unwrap();

        let mut shutdown = Box::pin(client.shutdown());
        tokio::select! {
            result = &mut shutdown => panic!("blocked shutdown completed: {result:?}"),
            _ = shutdown_started.notified() => {}
        }
        drop(shutdown);

        assert!(!client.is_connected());
        assert!(!client.link().channel().is_connected());
        assert_eq!(client.pending_len(), 0);
    }

    #[tokio::test]
    async fn async_client_connects_with_discovery_after_a_transient_failure() {
        let attempted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let channel = ScriptedConnectChannel::new(
            [
                Err(super::super::AsyncTcpChannelError::Io(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "first candidate refused",
                ))),
                Ok(()),
            ],
            attempted.clone(),
        );
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let first =
            CmEndpoint::new("first.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let second =
            CmEndpoint::new("second.invalid", 27018, super::super::CmTransport::Tcp).unwrap();
        let mut discovery = CmDiscovery::new(
            vec![
                DiscoveryCandidate::new(first.clone(), 0),
                DiscoveryCandidate::new(second.clone(), 1),
            ],
            3,
        )
        .unwrap();

        let connected = client
            .connect_with_discovery(
                &mut discovery,
                DiscoveryConnectPolicy {
                    max_attempts: 2,
                    overall_timeout: TokioDuration::from_secs(1),
                },
            )
            .await
            .unwrap();

        assert_eq!(connected.endpoint(), &second);
        assert_eq!(
            *attempted.lock().unwrap(),
            vec!["first.invalid".to_owned(), "second.invalid".to_owned()]
        );
        assert_eq!(
            discovery.health(&first).unwrap(),
            super::super::DiscoveryHealth {
                failures: 1,
                excluded: false,
            }
        );
        assert_eq!(
            discovery.health(&second).unwrap(),
            super::super::DiscoveryHealth::default()
        );
        assert!(client.is_connected());
        assert!(client.link().channel().is_connected());
    }

    #[tokio::test]
    async fn async_client_discovery_returns_the_last_transient_failure() {
        let attempted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let channel = ScriptedConnectChannel::new(
            [
                Err(super::super::AsyncTcpChannelError::ConnectTimeout),
                Err(super::super::AsyncTcpChannelError::Io(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "second candidate reset",
                ))),
            ],
            attempted.clone(),
        );
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let first =
            CmEndpoint::new("first.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let second =
            CmEndpoint::new("second.invalid", 27018, super::super::CmTransport::Tcp).unwrap();
        let mut discovery = CmDiscovery::new(
            vec![
                DiscoveryCandidate::new(first.clone(), 0),
                DiscoveryCandidate::new(second.clone(), 1),
            ],
            3,
        )
        .unwrap();

        let error = client
            .connect_with_discovery(
                &mut discovery,
                DiscoveryConnectPolicy {
                    max_attempts: 2,
                    overall_timeout: TokioDuration::from_secs(1),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AsyncCmDiscoveryError::Candidate {
                candidate,
                failure: DiscoveryFailure::ConnectionReset,
                ..
            } if candidate == second
        ));
        assert_eq!(
            *attempted.lock().unwrap(),
            vec!["first.invalid".to_owned(), "second.invalid".to_owned()]
        );
        assert_eq!(discovery.health(&first).unwrap().failures, 1);
        assert_eq!(discovery.health(&second).unwrap().failures, 1);
        assert!(!client.is_connected());
        assert!(!client.link().channel().is_connected());
    }

    #[tokio::test]
    async fn async_client_discovery_stops_on_a_non_failoverable_error() {
        let attempted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let channel = ScriptedConnectChannel::new(
            [
                Err(super::super::AsyncTcpChannelError::UnsupportedTransport(
                    super::super::CmTransport::WebSocket,
                )),
                Ok(()),
            ],
            attempted.clone(),
        );
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let first =
            CmEndpoint::new("first.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let second =
            CmEndpoint::new("second.invalid", 27018, super::super::CmTransport::Tcp).unwrap();
        let mut discovery = CmDiscovery::new(
            vec![
                DiscoveryCandidate::new(first.clone(), 0),
                DiscoveryCandidate::new(second, 1),
            ],
            3,
        )
        .unwrap();

        let error = client
            .connect_with_discovery(
                &mut discovery,
                DiscoveryConnectPolicy {
                    max_attempts: 2,
                    overall_timeout: TokioDuration::from_secs(1),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AsyncCmDiscoveryError::Candidate {
                candidate,
                failure: DiscoveryFailure::RequiresCallerAction,
                ..
            } if candidate == first
        ));
        assert_eq!(*attempted.lock().unwrap(), vec!["first.invalid".to_owned()]);
        assert!(discovery.health(&first).unwrap().excluded);
        assert!(!client.is_connected());
    }

    #[tokio::test]
    async fn async_client_discovery_rejects_invalid_policy_and_busy_clients() {
        let channel = ScriptedConnectChannel::new(
            [Ok(())],
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        );
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint =
            CmEndpoint::new("candidate.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let mut discovery =
            CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint.clone(), 0)], 1).unwrap();
        assert!(matches!(
            client
                .connect_with_discovery(
                    &mut discovery,
                    DiscoveryConnectPolicy {
                        max_attempts: 0,
                        overall_timeout: TokioDuration::from_secs(1),
                    },
                )
                .await,
            Err(AsyncCmDiscoveryError::InvalidPolicy)
        ));

        client.connect(&endpoint).await.unwrap();
        assert!(matches!(
            client
                .connect_with_discovery(&mut discovery, DiscoveryConnectPolicy::default())
                .await,
            Err(AsyncCmDiscoveryError::Busy {
                connected: true,
                pending: 0,
            })
        ));
    }

    #[test]
    fn discovery_classifier_preserves_resolution_and_refusal_categories() {
        let resolution = AsyncCmClientError::Link(AsyncTcpLinkError::Channel(
            super::super::AsyncTcpChannelError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "candidate was not resolved",
            )),
        ));
        assert_eq!(
            classify_connect_failure(&resolution),
            Some(DiscoveryFailure::NameResolution)
        );

        let refused = AsyncCmClientError::Link(AsyncTcpLinkError::Channel(
            super::super::AsyncTcpChannelError::Io(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "candidate refused",
            )),
        ));
        assert_eq!(
            classify_connect_failure(&refused),
            Some(DiscoveryFailure::ConnectionRefused)
        );

        assert_eq!(
            classify_connect_failure(&AsyncCmClientError::InvalidConfig),
            None
        );
    }

    #[tokio::test]
    async fn async_client_discovery_deadline_closes_current_attempt() {
        let (channel, started) = BlockingConnectChannel::new();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint =
            CmEndpoint::new("candidate.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let mut discovery =
            CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint.clone(), 0)], 3).unwrap();

        let mut connection = Box::pin(client.connect_with_discovery(
            &mut discovery,
            DiscoveryConnectPolicy {
                max_attempts: 1,
                overall_timeout: TokioDuration::from_millis(10),
            },
        ));
        tokio::select! {
            result = &mut connection => panic!("blocked discovery connect completed: {result:?}"),
            _ = started.notified() => {}
        }
        let error = tokio::time::timeout(TokioDuration::from_secs(1), &mut connection)
            .await
            .unwrap()
            .unwrap_err();
        drop(connection);

        assert!(matches!(
            error,
            AsyncCmDiscoveryError::DeadlineExceeded {
                attempts: 1,
                candidate: Some(candidate),
            } if candidate == endpoint
        ));
        assert_eq!(discovery.health(&endpoint).unwrap().failures, 1);
        assert!(!client.is_connected());
        assert!(!client.link().channel().is_connected());
    }

    #[tokio::test]
    async fn async_client_discovery_skips_excluded_candidates() {
        let attempted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let channel = ScriptedConnectChannel::new([Ok(())], attempted.clone());
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint =
            CmEndpoint::new("excluded.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let mut discovery =
            CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint.clone(), 0)], 1).unwrap();
        discovery
            .record_failure(&endpoint, DiscoveryFailure::RequiresCallerAction)
            .unwrap();

        assert!(matches!(
            client
                .connect_with_discovery(&mut discovery, DiscoveryConnectPolicy::default())
                .await,
            Err(AsyncCmDiscoveryError::NoEligibleCandidate)
        ));
        assert!(attempted.lock().unwrap().is_empty());
        assert!(!client.is_connected());
    }

    #[tokio::test]
    async fn async_client_discovery_retries_an_excluded_candidate_after_its_cooldown() {
        let attempted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let channel = ScriptedConnectChannel::new([Ok(())], attempted.clone());
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint =
            CmEndpoint::new("recovered.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let mut discovery =
            CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint.clone(), 0)], 1).unwrap();
        discovery
            .record_failure_at(
                &endpoint,
                DiscoveryFailure::RequiresCallerAction,
                Duration::ZERO,
            )
            .unwrap();

        let connected = client
            .connect_with_discovery_at(
                &mut discovery,
                DiscoveryConnectPolicy::default(),
                Duration::from_secs(60),
            )
            .await
            .expect("candidate after maximum cooldown");

        assert_eq!(connected.endpoint(), &endpoint);
        assert_eq!(
            *attempted.lock().unwrap(),
            vec!["recovered.invalid".to_owned()]
        );
        assert_eq!(
            discovery.health(&endpoint).unwrap(),
            super::super::DiscoveryHealth::default()
        );
    }

    #[tokio::test]
    async fn cancelling_discovery_connect_closes_channel_without_penalizing_candidate() {
        let (channel, started) = BlockingConnectChannel::new();
        let mut client = AsyncCmClient::new(channel, config()).unwrap();
        let endpoint =
            CmEndpoint::new("candidate.invalid", 27017, super::super::CmTransport::Tcp).unwrap();
        let mut discovery =
            CmDiscovery::new(vec![DiscoveryCandidate::new(endpoint.clone(), 0)], 1).unwrap();
        let mut connection = Box::pin(
            client.connect_with_discovery(&mut discovery, DiscoveryConnectPolicy::default()),
        );
        tokio::select! {
            result = &mut connection => panic!("blocked discovery connect completed: {result:?}"),
            _ = started.notified() => {}
        }
        drop(connection);

        assert!(!client.is_connected());
        assert!(!client.link().channel().is_connected());
        assert_eq!(
            discovery.health(&endpoint).unwrap(),
            super::super::DiscoveryHealth::default()
        );
    }
}
