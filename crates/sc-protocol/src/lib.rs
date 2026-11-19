//! Steam CM wire primitives and the first typed content-protocol slice.
//!
//! This crate owns the byte-level envelope and header boundaries needed by a future Steam
//! provider. It contains bounded wire handling and an independently maintained `sc-proto` body
//! boundary, plus Tokio plaintext and optional TLS-over-TCP channels. It contains no credentials
//! or live login implementation. Message numbers and header field numbers are narrow wire facts,
//! not an embedded copy of SteamKit2 or an approval of an upstream implementation.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::time::Duration;

use sc_transport::RequestId;

pub use sc_proto::synthetic_machine_id;
pub use sc_proto::{
    decode_typed_message as decode_proto_body, encode_typed_message as encode_proto_body,
    encrypt_password, AuthSessionGuardType, AuthTokenPlatformType,
    AuthenticationAllowedConfirmation, AuthenticationDeviceDetails,
    BeginAuthSessionViaCredentialsRequest, BeginAuthSessionViaCredentialsResponse,
    ClientGetDepotDecryptionKey as ProtoClientGetDepotDecryptionKey,
    ClientGetDepotDecryptionKeyResponse as ProtoClientGetDepotDecryptionKeyResponse,
    ClientHello as ProtoClientHello, ClientLicense as ProtoClientLicense,
    ClientLicenseList as ProtoClientLicenseList, ClientLoggedOff as ProtoClientLoggedOff,
    ClientLogon as ProtoClientLogon, ClientLogonResponse as ProtoClientLogonResponse,
    ClientServiceMethodLegacy as ProtoClientServiceMethodLegacy,
    ClientServiceMethodLegacyResponse as ProtoClientServiceMethodLegacyResponse,
    CommunityComment as ProtoCommunityComment,
    CommunityGetCommentThreadRequest as ProtoCommunityGetCommentThreadRequest,
    CommunityGetCommentThreadResponse as ProtoCommunityGetCommentThreadResponse,
    CommunityPostCommentToThreadRequest as ProtoCommunityPostCommentToThreadRequest,
    CommunityPostCommentToThreadResponse as ProtoCommunityPostCommentToThreadResponse,
    ContentManifestMetadata, ContentManifestPayload, ContentManifestSignature,
    ContentServerInfo as ProtoContentServerInfo,
    GetCdnAuthTokenRequest as ProtoGetCdnAuthTokenRequest,
    GetCdnAuthTokenResponse as ProtoGetCdnAuthTokenResponse,
    GetManifestRequestCodeRequest as ProtoGetManifestRequestCodeRequest,
    GetManifestRequestCodeResponse as ProtoGetManifestRequestCodeResponse,
    GetPasswordRsaPublicKeyRequest, GetPasswordRsaPublicKeyResponse,
    GetServersForSteamPipeRequest as ProtoGetServersForSteamPipeRequest,
    GetServersForSteamPipeResponse as ProtoGetServersForSteamPipeResponse, ManifestChunk,
    ManifestFile, MultiMessage, PasswordEncryptionError,
    PicsAccessTokenRequest as ProtoPicsAccessTokenRequest,
    PicsAccessTokenResponse as ProtoPicsAccessTokenResponse,
    PicsAppAccessToken as ProtoPicsAppAccessToken,
    PicsPackageAccessToken as ProtoPicsPackageAccessToken,
    PicsProductAppInfo as ProtoPicsProductAppInfo,
    PicsProductAppInfoRequest as ProtoPicsProductAppInfoRequest,
    PicsProductInfoRequest as ProtoPicsProductInfoRequest,
    PicsProductInfoResponse as ProtoPicsProductInfoResponse,
    PicsProductPackageInfo as ProtoPicsProductPackageInfo,
    PicsProductPackageInfoRequest as ProtoPicsProductPackageInfoRequest,
    PlayerAccountPublicData as ProtoPlayerAccountPublicData,
    PlayerGetOwnedGamesRequest as ProtoPlayerGetOwnedGamesRequest,
    PlayerGetOwnedGamesResponse as ProtoPlayerGetOwnedGamesResponse,
    PlayerGetPlayerLinkDetailsRequest as ProtoPlayerGetPlayerLinkDetailsRequest,
    PlayerGetPlayerLinkDetailsResponse as ProtoPlayerGetPlayerLinkDetailsResponse,
    PlayerLinkDetails as ProtoPlayerLinkDetails, PlayerOwnedGame as ProtoPlayerOwnedGame,
    PollAuthSessionStatusRequest, PollAuthSessionStatusResponse, ProtoError, ProtoLimits,
    ProtoMessage, PublishedFileAppRelationship as ProtoPublishedFileAppRelationship,
    PublishedFileAppRelationshipRequest as ProtoPublishedFileAppRelationshipRequest,
    PublishedFileAppRelationshipsRequest as ProtoPublishedFileAppRelationshipsRequest,
    PublishedFileAppRelationshipsResponse as ProtoPublishedFileAppRelationshipsResponse,
    PublishedFileCanSubscribeRequest as ProtoPublishedFileCanSubscribeRequest,
    PublishedFileCanSubscribeResponse as ProtoPublishedFileCanSubscribeResponse,
    PublishedFileChild as ProtoPublishedFileChild,
    PublishedFileDateRange as ProtoPublishedFileDateRange,
    PublishedFileDetails as ProtoPublishedFileDetails,
    PublishedFileGetDetailsRequest as ProtoPublishedFileGetDetailsRequest,
    PublishedFileGetDetailsResponse as ProtoPublishedFileGetDetailsResponse,
    PublishedFileGetUserFilesRequest as ProtoPublishedFileGetUserFilesRequest,
    PublishedFileGetUserFilesResponse as ProtoPublishedFileGetUserFilesResponse,
    PublishedFileQueryFilesRequest as ProtoPublishedFileQueryFilesRequest,
    PublishedFileQueryFilesResponse as ProtoPublishedFileQueryFilesResponse,
    PublishedFileResultFields, PublishedFileSubscribeRequest as ProtoPublishedFileSubscribeRequest,
    PublishedFileSubscriptionList as ProtoPublishedFileSubscriptionList,
    PublishedFileSubscriptionListRequest as ProtoPublishedFileSubscriptionListRequest,
    PublishedFileSubscriptionListResponse as ProtoPublishedFileSubscriptionListResponse,
    PublishedFileTag as ProtoPublishedFileTag, PublishedFileTagGroup as ProtoPublishedFileTagGroup,
    PublishedFileUserFilesSort as ProtoPublishedFileUserFilesSort,
    PublishedFileUserFilesType as ProtoPublishedFileUserFilesType,
    SecretString as ProtoSecretString, SecretU64 as ProtoSecretU64, SessionPersistence,
    TypedMessage, UpdateAuthSessionWithSteamGuardCodeRequest,
    UpdateAuthSessionWithSteamGuardCodeResponse, COMMENT_THREAD_FEATURE2_PUBLISHED_FILE,
    COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC, FAVORITES_LIST_TYPE, FAVORITE_RELATIONSHIP,
    QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE,
    QUERY_TYPE_FAVORITED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE,
    QUERY_TYPE_RANKED_BY_LAST_UPDATED_DATE, QUERY_TYPE_RANKED_BY_PUBLICATION_DATE,
    QUERY_TYPE_RANKED_BY_TEXT_SEARCH, QUERY_TYPE_RANKED_BY_TOTAL_UNIQUE_SUBSCRIPTIONS,
    QUERY_TYPE_RANKED_BY_TREND, QUERY_TYPE_RANKED_BY_VOTE, QUERY_TYPE_RANKED_BY_VOTES_UP,
    SUBSCRIPTION_LIST_TYPE,
};

/// A CM message after its protobuf body has been decoded into the narrow typed protocol model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypedCmMessage {
    pub emsg: EMsg,
    pub header: ProtoHeaderFields,
    pub body: TypedMessage,
    pub multi_children: Vec<Self>,
}

/// Errors raised while decoding a typed CM message or its bounded `CMsgMulti` children.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TypedMessageError {
    Message(MessageError),
    Proto(ProtoError),
    NonProtobuf {
        emsg: EMsg,
    },
    MultiDepthExceeded {
        depth: u32,
        limit: u32,
    },
    MultiChild {
        index: u64,
        source: Box<TypedMessageError>,
    },
}

impl fmt::Display for TypedMessageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(error) => write!(formatter, "CM message decode failed: {error}"),
            Self::Proto(error) => write!(formatter, "typed protobuf decode failed: {error}"),
            Self::NonProtobuf { emsg } => {
                write!(formatter, "CM message {emsg} is not protobuf encoded")
            }
            Self::MultiDepthExceeded { depth, limit } => {
                write!(
                    formatter,
                    "CMsgMulti nesting depth {depth} exceeds limit {limit}"
                )
            }
            Self::MultiChild { index, source } => {
                write!(formatter, "CMsgMulti child {index} failed: {source}")
            }
        }
    }
}

impl std::error::Error for TypedMessageError {}

impl From<MessageError> for TypedMessageError {
    fn from(value: MessageError) -> Self {
        Self::Message(value)
    }
}

impl From<ProtoError> for TypedMessageError {
    fn from(value: ProtoError) -> Self {
        Self::Proto(value)
    }
}

/// Decodes one protobuf-framed CM message and recursively expands bounded `CMsgMulti` children.
pub fn decode_typed_message(
    input: &[u8],
    legacy_header: LegacyHeaderKind,
    message_limits: MessageLimits,
    proto_limits: ProtoLimits,
    max_multi_depth: u32,
) -> Result<TypedCmMessage, TypedMessageError> {
    decode_typed_message_at_depth(
        input,
        legacy_header,
        message_limits,
        proto_limits,
        0,
        max_multi_depth,
        false,
    )
}

fn decode_typed_message_at_depth(
    input: &[u8],
    legacy_header: LegacyHeaderKind,
    message_limits: MessageLimits,
    proto_limits: ProtoLimits,
    depth: u32,
    max_multi_depth: u32,
    allow_legacy: bool,
) -> Result<TypedCmMessage, TypedMessageError> {
    let message = decode_message(input, legacy_header, message_limits)?;
    if !allow_legacy && !message.emsg.is_protobuf() {
        return Err(TypedMessageError::NonProtobuf { emsg: message.emsg });
    }
    let header = match message.header {
        MessageHeader::Protobuf { fields, .. } => fields,
        MessageHeader::Basic(fields) if allow_legacy => ProtoHeaderFields {
            source_job: fields.source_job,
            target_job: fields.target_job,
            ..ProtoHeaderFields::default()
        },
        MessageHeader::Extended(fields) if allow_legacy => ProtoHeaderFields {
            steam_id: Some(fields.steam_id),
            client_session_id: Some(fields.session_id),
            source_job: fields.source_job,
            target_job: fields.target_job,
            ..ProtoHeaderFields::default()
        },
        MessageHeader::Basic(_) | MessageHeader::Extended(_) => {
            return Err(TypedMessageError::NonProtobuf { emsg: message.emsg });
        }
    };
    decode_typed_body(
        message.emsg,
        message.body,
        header,
        message_limits,
        proto_limits,
        depth,
        max_multi_depth,
    )
}

fn decode_typed_body(
    emsg: EMsg,
    body: &[u8],
    header: ProtoHeaderFields,
    message_limits: MessageLimits,
    proto_limits: ProtoLimits,
    depth: u32,
    max_multi_depth: u32,
) -> Result<TypedCmMessage, TypedMessageError> {
    let typed = decode_proto_body(emsg.value(), body, proto_limits)?;
    let mut multi_children = Vec::new();
    if let TypedMessage::Multi(multi) = &typed {
        if depth >= max_multi_depth {
            return Err(TypedMessageError::MultiDepthExceeded {
                depth,
                limit: max_multi_depth,
            });
        }
        let children = multi.split_messages(proto_limits)?;
        for (index, child) in children.iter().enumerate() {
            let next_depth = depth
                .checked_add(1)
                .ok_or(TypedMessageError::MultiDepthExceeded {
                    depth,
                    limit: max_multi_depth,
                })?;
            let child_message = decode_typed_message_at_depth(
                child,
                legacy_header_for_multi_child(child),
                message_limits,
                proto_limits,
                next_depth,
                max_multi_depth,
                true,
            )
            .map_err(|source| TypedMessageError::MultiChild {
                index: u64::try_from(index).unwrap_or(u64::MAX),
                source: Box::new(source),
            })?;
            multi_children
                .try_reserve(1)
                .map_err(|_| TypedMessageError::Message(MessageError::AllocationFailed))?;
            multi_children.push(child_message);
        }
    }
    Ok(TypedCmMessage {
        emsg,
        header,
        body: typed,
        multi_children,
    })
}

fn legacy_header_for_multi_child(input: &[u8]) -> LegacyHeaderKind {
    if input.len() >= EXTENDED_HEADER_LEN
        && input[4] == EXTENDED_HEADER_LEN as u8
        && u16::from_le_bytes([input[5], input[6]]) == 2
        && input[23] == 0xef
    {
        LegacyHeaderKind::Extended
    } else {
        LegacyHeaderKind::Basic
    }
}

mod async_client;
#[cfg(feature = "tls")]
mod async_cm_directory;
mod async_tcp;
#[cfg(feature = "tls")]
mod async_tls;
#[cfg(feature = "tls")]
mod async_wss;
mod client;
mod cm_directory;
mod dispatch;
#[cfg(feature = "tls")]
mod http_upgrade;
mod proxy;
mod replay;
mod router;
mod steam3;
mod websocket;
mod wslink;

pub use async_client::{
    AnonymousLogonResult, AsyncCmClient, AsyncCmClientError, AsyncCmDiscoveryError,
    AsyncHeartbeatDecision, AsyncHeartbeatPolicy, AsyncReceivedCmMessage, CmClientCounters,
    CmResponseObservations, DiscoveryConnectPolicy, PendingDisposition, PicsProductInfoDiagnostics,
    ReplaySafety, ServiceMethodResponse, ServiceWaitProgress, UnknownMessageShape,
};
#[cfg(feature = "tls")]
pub use async_cm_directory::{fetch_cm_directory, AsyncCmDirectoryConfig, AsyncCmDirectoryError};
pub use async_tcp::{
    AsyncCmChannel, AsyncCmChannelByteCounters, AsyncCmChannelFuture, AsyncTcpChannel,
    AsyncTcpChannelConfig, AsyncTcpChannelError, AsyncTcpLink, AsyncTcpLinkConfig,
    AsyncTcpLinkError,
};
#[cfg(feature = "tls")]
pub use async_tcp::{AsyncTlsChannelError, AsyncWssChannelError};
#[cfg(feature = "tls")]
pub use async_tls::{AsyncTlsTcpChannel, AsyncTlsTcpChannelConfig};
#[cfg(feature = "tls")]
pub use async_wss::{AsyncWssChannel, AsyncWssChannelConfig};
pub use client::{CmClient, CmClientConfig, CmClientError, ReceivedCmMessage};
pub use cm_directory::{
    parse_cm_directory_response, CmDirectoryCache, CmDirectoryError, CmDirectoryLimits,
    CmDirectoryRefreshPolicy, CmDirectoryRequest, CmDirectoryResponse, CM_DIRECTORY_HOST,
    CM_DIRECTORY_PATH,
};
pub use dispatch::{
    dispatch_message, route_dispatched, validate_service_method_response, DispatchError,
    DispatchedMessage, LegacyMessageKind, LegacyServiceMethod, LegacyServiceMethodResponse,
};
#[cfg(feature = "tls")]
pub use http_upgrade::{
    build_upgrade_request, compute_websocket_accept, parse_upgrade_response, HttpUpgradeError,
    HttpUpgradeLimits, UpgradeRequest,
};
pub use proxy::{ProxyEndpoint, ProxyEndpointError, ProxyScheme, ProxyTunnelError};
pub use replay::{ReplayDriver, ReplayDriverError, ReplayRequest};
pub use router::{
    MessageRouter, PendingRoute, RouteError, RouteOutcome, RouterLimits, UnsolicitedMessage,
};
pub use steam3::{AsyncSteam3TcpChannel, Steam3ChannelConfig, Steam3ChannelError, Steam3Universe};
pub use websocket::{
    encode_client_frame, encode_client_frame_with_fin, encode_server_frame,
    encode_server_frame_with_fin, WsFrame, WsFrameDecoder, WsFrameError, WsFrameLimits, WsOpcode,
};
pub use wslink::{CmWebSocketChannel, CmWebSocketLink, WsLinkError};

/// The TCP CM envelope magic for the ASCII bytes `VT01` in little-endian order.
pub const CM_TCP_MAGIC: u32 = 0x3130_5456;
/// The TCP envelope prefix contains a payload length and the magic value.
pub const CM_TCP_PREFIX_LEN: usize = 8;
/// The protobuf marker occupies the high bit of a raw EMsg value.
pub const EMSG_PROTOBUF_FLAG: u32 = 0x8000_0000;
/// Steam's wire sentinel for an unbound or absent Job ID.
pub const WIRE_INVALID_JOB_ID: u64 = u64::MAX;
/// Basic legacy header width: EMsg plus target and source Job IDs.
pub const BASIC_HEADER_LEN: usize = 20;
/// Extended legacy client header width.
pub const EXTENDED_HEADER_LEN: usize = 36;
/// Maximum CM candidates retained by one discovery plan.
pub const MAX_DISCOVERY_CANDIDATES: usize = 256;

/// Message numbers used by the first content-oriented protocol slice.
///
/// These values are kept as constants rather than a generated exhaustive enum so that unknown
/// future messages remain representable without pretending that this crate has complete schema
/// coverage.
pub mod message_ids {
    /// The synthetic/legacy invalid message value.
    pub const INVALID: u32 = 0;
    /// The multi-message wrapper.
    pub const MULTI: u32 = 1;
    /// The protobuf-wrapped message marker value, distinct from the high-bit wire flag.
    pub const PROTOBUF_WRAPPED: u32 = 2;
    /// Initial CM hello.
    pub const CLIENT_HELLO: u32 = 9_805;
    /// Legacy client logon.
    pub const CLIENT_LOGON: u32 = 5_514;
    /// Legacy client logon response.
    pub const CLIENT_LOGON_RESPONSE: u32 = 751;
    /// Client connection heartbeat.
    pub const CLIENT_HEARTBEAT: u32 = 703;
    /// Job progress heartbeat, not the connection heartbeat.
    pub const JOB_HEARTBEAT: u32 = 123;
    /// The service failed the job a request was issued on; the body carries no usable answer.
    pub const DEST_JOB_FAILED: u32 = 113;
    /// Client logged-off notification.
    pub const CLIENT_LOGGED_OFF: u32 = 757;
    /// Requests the authenticated account's decryption key for one App/Depot pair.
    pub const CLIENT_GET_DEPOT_DECRYPTION_KEY: u32 = 5_438;
    /// Returns the requested Depot decryption key.
    pub const CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE: u32 = 5_439;
    /// Requests the authenticated account's legacy package license list.
    /// Returns the authenticated account's package license list.
    pub const CLIENT_LICENSE_LIST: u32 = 780;
    /// PICS access-token request.
    pub const CLIENT_PICS_ACCESS_TOKEN_REQUEST: u32 = 8_905;
    /// PICS access-token response.
    pub const CLIENT_PICS_ACCESS_TOKEN_RESPONSE: u32 = 8_906;
    /// PICS product-info request.
    pub const CLIENT_PICS_PRODUCT_INFO_REQUEST: u32 = 8_903;
    /// PICS product-info response.
    pub const CLIENT_PICS_PRODUCT_INFO_RESPONSE: u32 = 8_904;
    /// Legacy client unified-service method request (`CMsgClientServiceMethodLegacy`, EMsg 5594).
    pub const CLIENT_SERVICE_METHOD_LEGACY: u32 = 5_594;
    /// Legacy client unified-service method response (`CMsgClientServiceMethodLegacyResponse`, EMsg 5595).
    pub const CLIENT_SERVICE_METHOD_LEGACY_RESPONSE: u32 = 5_595;
    /// Standard unified-service request (`ServiceMethod`, EMsg 146).
    pub const SERVICE_METHOD: u32 = 146;
    /// Standard unified-service response (`ServiceMethodResponse`, EMsg 147).
    pub const SERVICE_METHOD_RESPONSE: u32 = 147;
    /// Authenticated standard unified-service request (`ServiceMethodCallFromClient`, EMsg 151).
    pub const SERVICE_METHOD_CALL_FROM_CLIENT: u32 = 151;
    /// Unauthenticated standard unified-service request (`ServiceMethodCallFromClientNonAuthed`, EMsg 9804).
    pub const SERVICE_METHOD_CALL_FROM_CLIENT_NON_AUTHED: u32 = 9_804;
}

/// A normalized EMsg with its protobuf flag represented separately.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EMsg {
    value: u32,
    protobuf: bool,
}

impl EMsg {
    /// Creates a normalized message number without the protobuf flag.
    pub const fn new(value: u32) -> Self {
        Self {
            value: value & !EMSG_PROTOBUF_FLAG,
            protobuf: false,
        }
    }

    /// Parses a raw little-endian wire EMsg value.
    pub const fn from_wire(raw: u32) -> Self {
        Self {
            value: raw & !EMSG_PROTOBUF_FLAG,
            protobuf: raw & EMSG_PROTOBUF_FLAG != 0,
        }
    }

    /// Returns the normalized message number.
    pub const fn value(self) -> u32 {
        self.value
    }

    /// Returns whether the wire value carries the protobuf marker.
    pub const fn is_protobuf(self) -> bool {
        self.protobuf
    }

    /// Returns this message with or without the protobuf marker.
    pub const fn with_protobuf(self, protobuf: bool) -> Self {
        Self { protobuf, ..self }
    }

    /// Returns the raw value written to the wire.
    pub const fn to_wire(self) -> u32 {
        self.value | if self.protobuf { EMSG_PROTOBUF_FLAG } else { 0 }
    }
}

impl fmt::Display for EMsg {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}{}",
            self.value,
            if self.protobuf { " (protobuf)" } else { "" }
        )
    }
}

/// The wire Job ID, kept separate from the SDK's local request correlation ID.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WireJobId(u64);

impl WireJobId {
    /// The Steam wire sentinel meaning that no Job ID is bound.
    pub const NONE: Self = Self(WIRE_INVALID_JOB_ID);

    /// Creates a Job ID from its wire value.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the wire value.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Returns whether this ID is the wire sentinel.
    pub const fn is_none(self) -> bool {
        self.0 == WIRE_INVALID_JOB_ID
    }
}

impl Default for WireJobId {
    fn default() -> Self {
        Self::NONE
    }
}

impl fmt::Display for WireJobId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// A CM transport supported by the protocol layer. Socket and TLS implementations remain host
/// responsibilities; this enum only records the negotiated transport kind.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CmTransport {
    Tcp,
    WebSocket,
}

impl CmTransport {
    fn label(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::WebSocket => "websocket",
        }
    }
}

/// A validated CM endpoint without performing DNS resolution or opening a socket.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CmEndpoint {
    host: String,
    port: u16,
    transport: CmTransport,
}

/// Endpoint validation failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndpointError {
    EmptyHost,
    HostTooLong { actual: u64, limit: u64 },
    InvalidHost,
    InvalidPort,
}

impl fmt::Display for EndpointError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyHost => formatter.write_str("CM endpoint host is empty"),
            Self::HostTooLong { actual, limit } => {
                write!(
                    formatter,
                    "CM endpoint host is {actual} bytes, limit is {limit}"
                )
            }
            Self::InvalidHost => {
                formatter.write_str("CM endpoint host contains an invalid character")
            }
            Self::InvalidPort => formatter.write_str("CM endpoint port is zero"),
        }
    }
}

impl std::error::Error for EndpointError {}

impl CmEndpoint {
    /// Creates an endpoint from a DNS name or IP literal.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        transport: CmTransport,
    ) -> Result<Self, EndpointError> {
        let host = host.into();
        if host.is_empty() {
            return Err(EndpointError::EmptyHost);
        }
        let host_bytes = u64::try_from(host.len()).map_err(|_| EndpointError::HostTooLong {
            actual: u64::MAX,
            limit: 253,
        })?;
        if host_bytes > 253 {
            return Err(EndpointError::HostTooLong {
                actual: host_bytes,
                limit: 253,
            });
        }
        if host.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '/' | '\\' | '?' | '#')
        }) {
            return Err(EndpointError::InvalidHost);
        }
        if port == 0 {
            return Err(EndpointError::InvalidPort);
        }
        Ok(Self {
            host,
            port,
            transport,
        })
    }

    /// Returns the host without resolving it.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Returns the explicit endpoint port.
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Returns the transport kind.
    pub const fn transport(&self) -> CmTransport {
        self.transport
    }

    /// Returns a stable, non-secret candidate key.
    pub fn key(&self) -> String {
        format!("{}://{}", self.transport.label(), self.address())
    }

    /// Returns a display address, bracketing an unbracketed IPv6 literal.
    pub fn address(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// A discovered CM endpoint with a deterministic preference rank.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscoveryCandidate {
    endpoint: CmEndpoint,
    rank: u32,
}

impl DiscoveryCandidate {
    /// Creates a candidate. Lower rank is preferred before health scoring.
    pub fn new(endpoint: CmEndpoint, rank: u32) -> Self {
        Self { endpoint, rank }
    }

    /// Returns the endpoint.
    pub const fn endpoint(&self) -> &CmEndpoint {
        &self.endpoint
    }

    /// Returns the discovery rank.
    pub const fn rank(&self) -> u32 {
        self.rank
    }
}

/// Failure categories used by deterministic CM candidate selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscoveryFailure {
    ConnectTimeout,
    NameResolution,
    ConnectionRefused,
    ConnectionReset,
    InvalidEnvelope,
    ProtocolRejected,
    RequiresCallerAction,
}

impl DiscoveryFailure {
    /// Returns whether another candidate may be tried automatically.
    pub const fn is_failoverable(self) -> bool {
        matches!(
            self,
            Self::ConnectTimeout
                | Self::NameResolution
                | Self::ConnectionRefused
                | Self::ConnectionReset
        )
    }
}

impl fmt::Display for DiscoveryFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::ConnectTimeout => "connect timeout",
            Self::NameResolution => "name resolution failure",
            Self::ConnectionRefused => "connection refused",
            Self::ConnectionReset => "connection reset",
            Self::InvalidEnvelope => "invalid envelope",
            Self::ProtocolRejected => "protocol rejected",
            Self::RequiresCallerAction => "caller action required",
        };
        formatter.write_str(label)
    }
}

/// Current health of one CM candidate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DiscoveryHealth {
    pub failures: u32,
    pub excluded: bool,
}

/// Bounded monotonic cooldown policy for transient candidate failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiscoveryCooldownPolicy {
    pub initial: Duration,
    pub maximum: Duration,
}

impl Default for DiscoveryCooldownPolicy {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(1),
            maximum: Duration::from_secs(60),
        }
    }
}

/// Candidate selection failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiscoveryError {
    InvalidExclusionThreshold,
    TooManyCandidates { count: u64, limit: u64 },
    Duplicate(String),
    Unknown(String),
    FailureCountOverflow(String),
    InvalidCooldownPolicy,
    CooldownDeadlineOverflow(String),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidExclusionThreshold => {
                formatter.write_str("CM exclusion threshold must be positive")
            }
            Self::TooManyCandidates { count, limit } => {
                write!(
                    formatter,
                    "CM discovery has {count} candidates, limit is {limit}"
                )
            }
            Self::Duplicate(key) => write!(formatter, "CM candidate {key} is duplicated"),
            Self::Unknown(key) => write!(formatter, "CM candidate {key} is unknown"),
            Self::FailureCountOverflow(key) => {
                write!(formatter, "CM candidate {key} failure count overflowed")
            }
            Self::InvalidCooldownPolicy => {
                formatter.write_str("CM candidate cooldown policy is invalid")
            }
            Self::CooldownDeadlineOverflow(key) => {
                write!(formatter, "CM candidate {key} cooldown deadline overflowed")
            }
        }
    }
}

impl std::error::Error for DiscoveryError {}

/// A deterministic, socket-free CM discovery plan.
#[derive(Clone, Debug)]
pub struct CmDiscovery {
    candidates: Vec<DiscoveryCandidate>,
    health: BTreeMap<String, DiscoveryHealth>,
    cooldown_until: BTreeMap<String, Duration>,
    exclusion_threshold: u32,
    cooldown_policy: DiscoveryCooldownPolicy,
}

impl CmDiscovery {
    /// Creates a plan from externally discovered candidates.
    pub fn new(
        candidates: Vec<DiscoveryCandidate>,
        exclusion_threshold: u32,
    ) -> Result<Self, DiscoveryError> {
        Self::with_cooldown(
            candidates,
            exclusion_threshold,
            DiscoveryCooldownPolicy::default(),
        )
    }

    pub fn with_cooldown(
        candidates: Vec<DiscoveryCandidate>,
        exclusion_threshold: u32,
        cooldown_policy: DiscoveryCooldownPolicy,
    ) -> Result<Self, DiscoveryError> {
        if exclusion_threshold == 0 {
            return Err(DiscoveryError::InvalidExclusionThreshold);
        }
        if cooldown_policy.initial.is_zero() || cooldown_policy.maximum < cooldown_policy.initial {
            return Err(DiscoveryError::InvalidCooldownPolicy);
        }
        let candidate_count = u64::try_from(candidates.len()).unwrap_or(u64::MAX);
        if candidates.len() > MAX_DISCOVERY_CANDIDATES {
            return Err(DiscoveryError::TooManyCandidates {
                count: candidate_count,
                limit: MAX_DISCOVERY_CANDIDATES as u64,
            });
        }
        let mut health = BTreeMap::new();
        for candidate in &candidates {
            let key = candidate.endpoint.key();
            if health
                .insert(key.clone(), DiscoveryHealth::default())
                .is_some()
            {
                return Err(DiscoveryError::Duplicate(key));
            }
        }
        Ok(Self {
            candidates,
            health,
            cooldown_until: BTreeMap::new(),
            exclusion_threshold,
            cooldown_policy,
        })
    }

    /// Returns all candidates in current preference order.
    pub fn ordered(&self) -> Vec<&DiscoveryCandidate> {
        let mut indices: Vec<usize> = (0..self.candidates.len()).collect();
        indices.sort_by_key(|&index| {
            let candidate = &self.candidates[index];
            let health = self
                .health
                .get(&candidate.endpoint.key())
                .copied()
                .unwrap_or_default();
            (health.excluded, health.failures, candidate.rank, index)
        });
        indices
            .into_iter()
            .map(|index| &self.candidates[index])
            .collect()
    }

    /// Returns the best currently eligible candidate.
    pub fn next(&self) -> Option<&DiscoveryCandidate> {
        self.ordered().into_iter().find(|candidate| {
            !self
                .health
                .get(&candidate.endpoint.key())
                .copied()
                .unwrap_or_default()
                .excluded
        })
    }

    /// Returns candidates eligible at a caller-provided monotonic time.
    pub fn ordered_at(&self, now: Duration) -> Vec<&DiscoveryCandidate> {
        self.ordered()
            .into_iter()
            .filter(|candidate| self.is_eligible_at(candidate.endpoint(), now))
            .collect()
    }

    pub fn next_at(&self, now: Duration) -> Option<&DiscoveryCandidate> {
        self.ordered_at(now).into_iter().next()
    }

    pub fn is_eligible_at(&self, endpoint: &CmEndpoint, now: Duration) -> bool {
        let key = endpoint.key();
        let health = self.health.get(&key).copied().unwrap_or_default();
        let deadline = self.cooldown_until.get(&key);
        match (health.excluded, deadline) {
            // An exclusion that carries a deadline is a long cooldown, not a verdict: one bad handshake must not
            // retire a host for the life of the process.
            (true, Some(deadline)) => now >= *deadline,
            // Retained for compatibility with constructed/imported health state; current failure recording always
            // gives an exclusion a bounded deadline so no route is retired for the process lifetime.
            (true, None) => false,
            (false, Some(deadline)) => now >= *deadline,
            (false, None) => true,
        }
    }

    /// Records a candidate failure and updates its health.
    pub fn record_failure(
        &mut self,
        endpoint: &CmEndpoint,
        failure: DiscoveryFailure,
    ) -> Result<(), DiscoveryError> {
        self.record_failure_at(endpoint, failure, Duration::ZERO)
    }

    pub fn record_failure_at(
        &mut self,
        endpoint: &CmEndpoint,
        failure: DiscoveryFailure,
        now: Duration,
    ) -> Result<(), DiscoveryError> {
        let key = endpoint.key();
        let health = self
            .health
            .get_mut(&key)
            .ok_or_else(|| DiscoveryError::Unknown(key.clone()))?;
        match failure {
            DiscoveryFailure::RequiresCallerAction
            | DiscoveryFailure::InvalidEnvelope
            | DiscoveryFailure::ProtocolRejected => {
                health.excluded = true;
                // The deadline is what bounds it, so the candidate is offered again after the longest cooldown
                // this plan configured instead of being excluded until the process ends.
                let deadline = now
                    .checked_add(self.cooldown_policy.maximum)
                    .ok_or_else(|| DiscoveryError::CooldownDeadlineOverflow(key.clone()))?;
                self.cooldown_until.insert(key.clone(), deadline);
            }
            DiscoveryFailure::ConnectTimeout
            | DiscoveryFailure::NameResolution
            | DiscoveryFailure::ConnectionRefused
            | DiscoveryFailure::ConnectionReset => {
                health.failures = health
                    .failures
                    .checked_add(1)
                    .ok_or_else(|| DiscoveryError::FailureCountOverflow(key.clone()))?;
                if health.failures >= self.exclusion_threshold {
                    health.excluded = true;
                    let deadline = now
                        .checked_add(self.cooldown_policy.maximum)
                        .ok_or_else(|| DiscoveryError::CooldownDeadlineOverflow(key.clone()))?;
                    self.cooldown_until.insert(key.clone(), deadline);
                } else {
                    let exponent = health.failures.saturating_sub(1).min(31);
                    let delay = self
                        .cooldown_policy
                        .initial
                        .checked_mul(1_u32 << exponent)
                        .unwrap_or(self.cooldown_policy.maximum)
                        .min(self.cooldown_policy.maximum);
                    let deadline = now
                        .checked_add(delay)
                        .ok_or_else(|| DiscoveryError::CooldownDeadlineOverflow(key.clone()))?;
                    self.cooldown_until.insert(key.clone(), deadline);
                }
            }
        }
        Ok(())
    }

    /**
     * Clears runtime candidate health before an explicit host reconnect.
     *
     * A candidate excluded without a cooldown represents a route that could not be reached from the previous
     * network. Keeping that verdict forever is wrong after Android resumes on another network and made every
     * reconnect answer immediately until process restart. The configured candidate order is retained.
     */
    pub fn reset_health(&mut self) {
        self.health
            .values_mut()
            .for_each(|health| *health = DiscoveryHealth::default());
        self.cooldown_until.clear();
    }

    /// Resets a candidate after a successful transport connection or protocol exchange.
    pub fn record_success(&mut self, endpoint: &CmEndpoint) -> Result<(), DiscoveryError> {
        let key = endpoint.key();
        let health = self
            .health
            .get_mut(&key)
            .ok_or_else(|| DiscoveryError::Unknown(key.clone()))?;
        *health = DiscoveryHealth::default();
        self.cooldown_until.remove(&key);
        Ok(())
    }

    /// Returns the current health for an endpoint.
    pub fn health(&self, endpoint: &CmEndpoint) -> Result<DiscoveryHealth, DiscoveryError> {
        let key = endpoint.key();
        self.health
            .get(&key)
            .copied()
            .ok_or(DiscoveryError::Unknown(key))
    }

    pub fn cooldown_until(
        &self,
        endpoint: &CmEndpoint,
    ) -> Result<Option<Duration>, DiscoveryError> {
        let key = endpoint.key();
        if !self.health.contains_key(&key) {
            return Err(DiscoveryError::Unknown(key));
        }
        Ok(self.cooldown_until.get(&key).copied())
    }
}

/// A bounded wire Job ID correlation table.
#[derive(Debug)]
pub struct WireCorrelation<T> {
    next_request_id: u64,
    requests: BTreeMap<RequestId, WirePending<T>>,
    jobs: BTreeMap<WireJobId, RequestId>,
    max_pending: u64,
}

#[derive(Debug)]
struct WirePending<T> {
    job_id: WireJobId,
    value: T,
}

/// Wire Job ID correlation failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireCorrelationError {
    RequestIdExhausted,
    TooManyPending { limit: u64 },
    UnknownRequest(RequestId),
    UnknownJob(WireJobId),
    DuplicateJob(WireJobId),
}

impl fmt::Display for WireCorrelationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RequestIdExhausted => {
                formatter.write_str("wire correlation request ID exhausted")
            }
            Self::TooManyPending { limit } => {
                write!(formatter, "wire correlation pending limit is {limit}")
            }
            Self::UnknownRequest(id) => {
                write!(formatter, "wire correlation request {id} is unknown")
            }
            Self::UnknownJob(id) => write!(formatter, "wire correlation Job ID {id} is unknown"),
            Self::DuplicateJob(id) => {
                write!(formatter, "wire correlation Job ID {id} is duplicated")
            }
        }
    }
}

impl std::error::Error for WireCorrelationError {}

impl<T> WireCorrelation<T> {
    /// Creates a bounded table.
    pub fn new(max_pending: u64) -> Self {
        Self {
            next_request_id: 0,
            requests: BTreeMap::new(),
            jobs: BTreeMap::new(),
            max_pending,
        }
    }

    /// Registers a request before its remote Job ID is known.
    pub fn insert(&mut self, value: T) -> Result<RequestId, WireCorrelationError> {
        let pending = u64::try_from(self.requests.len())
            .map_err(|_| WireCorrelationError::RequestIdExhausted)?;
        if pending >= self.max_pending {
            return Err(WireCorrelationError::TooManyPending {
                limit: self.max_pending,
            });
        }
        let next_request_id = self
            .next_request_id
            .checked_add(1)
            .ok_or(WireCorrelationError::RequestIdExhausted)?;
        self.next_request_id = next_request_id;
        let request_id = RequestId::new(next_request_id);
        self.requests.insert(
            request_id,
            WirePending {
                job_id: WireJobId::NONE,
                value,
            },
        );
        Ok(request_id)
    }

    /// Binds or clears the remote Job ID for a pending request.
    pub fn bind_job(
        &mut self,
        request_id: RequestId,
        job_id: WireJobId,
    ) -> Result<(), WireCorrelationError> {
        let request = self
            .requests
            .get_mut(&request_id)
            .ok_or(WireCorrelationError::UnknownRequest(request_id))?;
        if job_id.is_none() {
            if !request.job_id.is_none() {
                self.jobs.remove(&request.job_id);
            }
            request.job_id = WireJobId::NONE;
            return Ok(());
        }
        if let Some(existing) = self.jobs.get(&job_id).copied() {
            if existing != request_id {
                return Err(WireCorrelationError::DuplicateJob(job_id));
            }
            return Ok(());
        }
        if !request.job_id.is_none() {
            self.jobs.remove(&request.job_id);
        }
        request.job_id = job_id;
        self.jobs.insert(job_id, request_id);
        Ok(())
    }

    /// Completes and removes a request by its remote Job ID.
    pub fn complete_by_job(
        &mut self,
        job_id: WireJobId,
    ) -> Result<(RequestId, T), WireCorrelationError> {
        let request_id = self
            .jobs
            .remove(&job_id)
            .ok_or(WireCorrelationError::UnknownJob(job_id))?;
        let pending = self
            .requests
            .remove(&request_id)
            .ok_or(WireCorrelationError::UnknownRequest(request_id))?;
        Ok((request_id, pending.value))
    }

    /// Returns a pending request without completing it, for multi-response Jobs.
    pub(crate) fn get_by_job(
        &self,
        job_id: WireJobId,
    ) -> Result<(RequestId, &T), WireCorrelationError> {
        let request_id = self
            .jobs
            .get(&job_id)
            .copied()
            .ok_or(WireCorrelationError::UnknownJob(job_id))?;
        let pending = self
            .requests
            .get(&request_id)
            .ok_or(WireCorrelationError::UnknownRequest(request_id))?;
        Ok((request_id, &pending.value))
    }

    /// Removes a request by its local ID.
    pub fn remove(&mut self, request_id: RequestId) -> Result<T, WireCorrelationError> {
        let pending = self
            .requests
            .remove(&request_id)
            .ok_or(WireCorrelationError::UnknownRequest(request_id))?;
        if !pending.job_id.is_none() {
            self.jobs.remove(&pending.job_id);
        }
        Ok(pending.value)
    }

    /// Returns the number of pending requests.
    pub fn len(&self) -> usize {
        self.requests.len()
    }

    /// Returns whether there are no pending requests.
    pub fn is_empty(&self) -> bool {
        self.requests.is_empty()
    }

    /// Discards all pending requests after a physical connection is lost.
    pub fn clear(&mut self) -> usize {
        let count = self.requests.len();
        self.requests.clear();
        self.jobs.clear();
        count
    }
}

/// Bounds for the TCP envelope decoder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TcpEnvelopeLimits {
    /// Maximum payload bytes in one envelope.
    pub max_payload_bytes: u64,
    /// Maximum bytes retained while decoding split envelopes.
    pub max_buffered_bytes: u64,
}

impl Default for TcpEnvelopeLimits {
    fn default() -> Self {
        Self {
            max_payload_bytes: 8 * 1024 * 1024,
            max_buffered_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Errors raised by the CM TCP envelope.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TcpEnvelopeError {
    InvalidLimits,
    PayloadTooLarge { length: u64, limit: u64 },
    BufferTooLarge { requested: u64, limit: u64 },
    Truncated { needed: u64, available: u64 },
    InvalidMagic { actual: u32 },
    TrailingBytes { count: u64 },
    AllocationFailed,
    ArithmeticOverflow,
}

impl fmt::Display for TcpEnvelopeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("CM TCP envelope limits are invalid"),
            Self::PayloadTooLarge { length, limit } => {
                write!(
                    formatter,
                    "CM TCP payload is {length} bytes, limit is {limit}"
                )
            }
            Self::BufferTooLarge { requested, limit } => {
                write!(
                    formatter,
                    "CM TCP buffer needs {requested} bytes, limit is {limit}"
                )
            }
            Self::Truncated { needed, available } => {
                write!(
                    formatter,
                    "CM TCP envelope needs {needed} bytes, only {available} available"
                )
            }
            Self::InvalidMagic { actual } => {
                write!(formatter, "invalid CM TCP magic 0x{actual:08x}")
            }
            Self::TrailingBytes { count } => {
                write!(formatter, "CM TCP envelope has {count} trailing bytes")
            }
            Self::AllocationFailed => formatter.write_str("CM TCP envelope allocation failed"),
            Self::ArithmeticOverflow => formatter.write_str("CM TCP envelope size overflowed"),
        }
    }
}

impl std::error::Error for TcpEnvelopeError {}

fn validate_tcp_limits(limits: TcpEnvelopeLimits) -> Result<(), TcpEnvelopeError> {
    if limits.max_payload_bytes > u64::from(u32::MAX)
        || limits.max_buffered_bytes < u64::from(CM_TCP_PREFIX_LEN as u32)
        || limits
            .max_payload_bytes
            .checked_add(u64::from(CM_TCP_PREFIX_LEN as u32))
            .is_none_or(|value| value > limits.max_buffered_bytes)
    {
        return Err(TcpEnvelopeError::InvalidLimits);
    }
    Ok(())
}

fn reserve_vec<T>(capacity: usize) -> Result<Vec<T>, TcpEnvelopeError> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| TcpEnvelopeError::AllocationFailed)?;
    Ok(output)
}

/// Encodes one `[length][VT01][payload]` TCP envelope.
pub fn encode_tcp_envelope(
    payload: &[u8],
    limits: TcpEnvelopeLimits,
) -> Result<Vec<u8>, TcpEnvelopeError> {
    validate_tcp_limits(limits)?;
    let payload_len =
        u64::try_from(payload.len()).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?;
    if payload_len > limits.max_payload_bytes || payload_len > u64::from(u32::MAX) {
        return Err(TcpEnvelopeError::PayloadTooLarge {
            length: payload_len,
            limit: limits.max_payload_bytes.min(u64::from(u32::MAX)),
        });
    }
    let total_len = payload_len
        .checked_add(u64::from(CM_TCP_PREFIX_LEN as u32))
        .ok_or(TcpEnvelopeError::ArithmeticOverflow)?;
    if total_len > limits.max_buffered_bytes {
        return Err(TcpEnvelopeError::BufferTooLarge {
            requested: total_len,
            limit: limits.max_buffered_bytes,
        });
    }
    let total_len = usize::try_from(total_len).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?;
    let mut output = reserve_vec(total_len)?;
    output.extend_from_slice(
        &u32::try_from(payload_len)
            .map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?
            .to_le_bytes(),
    );
    output.extend_from_slice(&CM_TCP_MAGIC.to_le_bytes());
    output.extend_from_slice(payload);
    Ok(output)
}

/// Decodes exactly one complete TCP envelope and returns its payload.
pub fn decode_tcp_envelope(
    input: &[u8],
    limits: TcpEnvelopeLimits,
) -> Result<&[u8], TcpEnvelopeError> {
    validate_tcp_limits(limits)?;
    if input.len() < CM_TCP_PREFIX_LEN {
        return Err(TcpEnvelopeError::Truncated {
            needed: u64::from(CM_TCP_PREFIX_LEN as u32),
            available: u64::try_from(input.len())
                .map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?,
        });
    }
    let payload_len = u64::from(u32::from_le_bytes([input[0], input[1], input[2], input[3]]));
    if payload_len > limits.max_payload_bytes {
        return Err(TcpEnvelopeError::PayloadTooLarge {
            length: payload_len,
            limit: limits.max_payload_bytes,
        });
    }
    let magic = u32::from_le_bytes([input[4], input[5], input[6], input[7]]);
    if magic != CM_TCP_MAGIC {
        return Err(TcpEnvelopeError::InvalidMagic { actual: magic });
    }
    let total_len = payload_len
        .checked_add(u64::from(CM_TCP_PREFIX_LEN as u32))
        .ok_or(TcpEnvelopeError::ArithmeticOverflow)?;
    if total_len > limits.max_buffered_bytes {
        return Err(TcpEnvelopeError::BufferTooLarge {
            requested: total_len,
            limit: limits.max_buffered_bytes,
        });
    }
    let available = u64::try_from(input.len()).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?;
    if available < total_len {
        return Err(TcpEnvelopeError::Truncated {
            needed: total_len,
            available,
        });
    }
    let total_len = usize::try_from(total_len).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?;
    if input.len() != total_len {
        return Err(TcpEnvelopeError::TrailingBytes {
            count: available
                .checked_sub(
                    u64::try_from(total_len).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?,
                )
                .ok_or(TcpEnvelopeError::ArithmeticOverflow)?,
        });
    }
    Ok(&input[CM_TCP_PREFIX_LEN..])
}

/// Incremental decoder for envelopes split at arbitrary byte boundaries.
#[derive(Debug)]
pub struct TcpEnvelopeDecoder {
    buffer: Vec<u8>,
    limits: TcpEnvelopeLimits,
    completed_envelopes: u64,
}

impl TcpEnvelopeDecoder {
    /// Creates an empty decoder with validated limits.
    pub fn new(limits: TcpEnvelopeLimits) -> Result<Self, TcpEnvelopeError> {
        validate_tcp_limits(limits)?;
        Ok(Self {
            buffer: Vec::new(),
            limits,
            completed_envelopes: 0,
        })
    }

    /// Appends bytes and returns all complete payloads in input order.
    pub fn push(&mut self, input: &[u8]) -> Result<Vec<Vec<u8>>, TcpEnvelopeError> {
        let requested = u64::try_from(self.buffer.len())
            .map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?
            .checked_add(
                u64::try_from(input.len()).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?,
            )
            .ok_or(TcpEnvelopeError::ArithmeticOverflow)?;
        if requested > self.limits.max_buffered_bytes {
            return Err(TcpEnvelopeError::BufferTooLarge {
                requested,
                limit: self.limits.max_buffered_bytes,
            });
        }
        self.buffer
            .try_reserve(input.len())
            .map_err(|_| TcpEnvelopeError::AllocationFailed)?;
        self.buffer.extend_from_slice(input);
        let mut payloads = Vec::new();
        loop {
            if self.buffer.len() < CM_TCP_PREFIX_LEN {
                break;
            }
            let payload_len = u64::from(u32::from_le_bytes([
                self.buffer[0],
                self.buffer[1],
                self.buffer[2],
                self.buffer[3],
            ]));
            if payload_len > self.limits.max_payload_bytes {
                return Err(TcpEnvelopeError::PayloadTooLarge {
                    length: payload_len,
                    limit: self.limits.max_payload_bytes,
                });
            }
            let magic = u32::from_le_bytes([
                self.buffer[4],
                self.buffer[5],
                self.buffer[6],
                self.buffer[7],
            ]);
            if magic != CM_TCP_MAGIC {
                return Err(TcpEnvelopeError::InvalidMagic { actual: magic });
            }
            let total_len = payload_len
                .checked_add(u64::from(CM_TCP_PREFIX_LEN as u32))
                .ok_or(TcpEnvelopeError::ArithmeticOverflow)?;
            if total_len > self.limits.max_buffered_bytes {
                return Err(TcpEnvelopeError::BufferTooLarge {
                    requested: total_len,
                    limit: self.limits.max_buffered_bytes,
                });
            }
            let total_len =
                usize::try_from(total_len).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?;
            if self.buffer.len() < total_len {
                break;
            }
            let payload_len =
                usize::try_from(payload_len).map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?;
            let mut payload = reserve_vec(payload_len)?;
            payload.extend_from_slice(&self.buffer[CM_TCP_PREFIX_LEN..total_len]);
            payloads
                .try_reserve(1)
                .map_err(|_| TcpEnvelopeError::AllocationFailed)?;
            let completed_envelopes = self
                .completed_envelopes
                .checked_add(1)
                .ok_or(TcpEnvelopeError::ArithmeticOverflow)?;
            self.buffer.drain(..total_len);
            payloads.push(payload);
            self.completed_envelopes = completed_envelopes;
        }
        Ok(payloads)
    }

    /// Returns the currently buffered byte count.
    pub fn buffered_bytes(&self) -> usize {
        self.buffer.len()
    }

    /// Returns the lifetime count of complete envelopes decoded, including before the last reset.
    pub fn completed_envelopes(&self) -> u64 {
        self.completed_envelopes
    }

    /// Discards bytes belonging to a previous physical connection.
    pub fn reset(&mut self) {
        self.buffer.clear();
    }

    /// Reports a truncated stream if an incomplete envelope remains.
    pub fn finish(&self) -> Result<(), TcpEnvelopeError> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let needed = if self.buffer.len() < CM_TCP_PREFIX_LEN {
            u64::from(CM_TCP_PREFIX_LEN as u32)
        } else {
            u64::from(u32::from_le_bytes([
                self.buffer[0],
                self.buffer[1],
                self.buffer[2],
                self.buffer[3],
            ]))
            .checked_add(u64::from(CM_TCP_PREFIX_LEN as u32))
            .ok_or(TcpEnvelopeError::ArithmeticOverflow)?
        };
        Err(TcpEnvelopeError::Truncated {
            needed,
            available: u64::try_from(self.buffer.len())
                .map_err(|_| TcpEnvelopeError::ArithmeticOverflow)?,
        })
    }
}

/// A host-provided TCP byte channel. It owns sockets, DNS, TLS/encryption, and runtime concerns.
pub trait CmTcpChannel {
    type Error: fmt::Display;

    /// Connects the channel to a validated TCP CM endpoint.
    fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), Self::Error>;
    /// Sends one complete CM TCP envelope.
    fn send(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
    /// Closes the host-owned channel.
    fn close(&mut self);
}

/// A TCP channel that can provide bytes to the incremental CM envelope decoder.
pub trait CmTcpReceiveChannel: CmTcpChannel {
    /// Reads one bounded block from the connected channel. A zero-length result means EOF.
    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, Self::Error>;
}

/// Configuration for the standard-library TCP CM channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StdTcpChannelConfig {
    pub connect_timeout: Duration,
    pub read_timeout: Option<Duration>,
    pub write_timeout: Option<Duration>,
    pub max_address_candidates: u32,
}

impl Default for StdTcpChannelConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            read_timeout: Some(Duration::from_secs(30)),
            write_timeout: Some(Duration::from_secs(30)),
            max_address_candidates: 16,
        }
    }
}

/// Standard-library TCP channel for plaintext CM TCP endpoints.
///
/// This implementation intentionally does not perform TLS or WebSocket negotiation. Those
/// transports remain separate adapters so the security policy and runtime ownership are explicit.
pub struct StdTcpChannel {
    config: StdTcpChannelConfig,
    stream: Option<TcpStream>,
}

impl fmt::Debug for StdTcpChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StdTcpChannel")
            .field("config", &self.config)
            .field("connected", &self.stream.is_some())
            .finish()
    }
}

impl StdTcpChannel {
    pub fn new(config: StdTcpChannelConfig) -> io::Result<Self> {
        if config.connect_timeout.is_zero() || config.max_address_candidates == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "TCP channel timeout and address candidate limits must be non-zero",
            ));
        }
        Ok(Self {
            config,
            stream: None,
        })
    }

    pub fn config(&self) -> StdTcpChannelConfig {
        self.config
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }
}

impl CmTcpChannel for StdTcpChannel {
    type Error = io::Error;

    fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), Self::Error> {
        if endpoint.transport() != CmTransport::Tcp {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "standard TCP channel requires a TCP endpoint",
            ));
        }
        self.close();
        let addresses = endpoint
            .address()
            .to_socket_addrs()?
            .take(usize::try_from(self.config.max_address_candidates).unwrap_or(usize::MAX));
        let mut attempted = false;
        let mut last_error = None;
        for address in addresses {
            attempted = true;
            match TcpStream::connect_timeout(&address, self.config.connect_timeout) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    stream.set_read_timeout(self.config.read_timeout)?;
                    stream.set_write_timeout(self.config.write_timeout)?;
                    self.stream = Some(stream);
                    return Ok(());
                }
                Err(error) => last_error = Some(error),
            }
        }
        if let Some(error) = last_error {
            return Err(error);
        }
        Err(io::Error::new(
            if attempted {
                io::ErrorKind::ConnectionRefused
            } else {
                io::ErrorKind::AddrNotAvailable
            },
            "CM endpoint did not resolve to a usable address",
        ))
    }

    fn send(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.stream
            .as_mut()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "TCP channel is disconnected")
            })?
            .write_all(bytes)
    }

    fn close(&mut self) {
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl CmTcpReceiveChannel for StdTcpChannel {
    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, Self::Error> {
        if buffer.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "TCP receive buffer must not be empty",
            ));
        }
        self.stream
            .as_mut()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotConnected, "TCP channel is disconnected")
            })?
            .read(buffer)
    }
}

/// Errors returned by the socket-free TCP wire link.
#[derive(Debug, Eq, PartialEq)]
pub enum CmTcpLinkError<E> {
    Envelope(TcpEnvelopeError),
    Channel(E),
    NotConnected,
    UnsupportedTransport(CmTransport),
}

/// Result returned when a receive call feeds one bounded block into the envelope decoder.
pub type CmTcpReceiveResult<E> = Result<(usize, Vec<Vec<u8>>), CmTcpLinkError<E>>;

impl<E: fmt::Display> fmt::Display for CmTcpLinkError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Envelope(error) => error.fmt(formatter),
            Self::Channel(error) => write!(formatter, "CM TCP channel failed: {error}"),
            Self::NotConnected => formatter.write_str("CM TCP link is not connected"),
            Self::UnsupportedTransport(transport) => {
                write!(formatter, "CM TCP link does not support {transport:?}")
            }
        }
    }
}

impl<E: fmt::Display + fmt::Debug> std::error::Error for CmTcpLinkError<E> {}

/// An incremental, host-transport-independent CM TCP link.
pub struct CmTcpLink<C> {
    channel: C,
    decoder: TcpEnvelopeDecoder,
    envelope_limits: TcpEnvelopeLimits,
    connected: bool,
}

impl<C> fmt::Debug for CmTcpLink<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CmTcpLink")
            .field("buffered_bytes", &self.decoder.buffered_bytes())
            .field("connected", &self.connected)
            .field("envelope_limits", &self.envelope_limits)
            .finish_non_exhaustive()
    }
}

impl<C> CmTcpLink<C> {
    /// Creates a disconnected link with bounded envelope decoding.
    pub fn new(channel: C, envelope_limits: TcpEnvelopeLimits) -> Result<Self, TcpEnvelopeError> {
        Ok(Self {
            channel,
            decoder: TcpEnvelopeDecoder::new(envelope_limits)?,
            envelope_limits,
            connected: false,
        })
    }

    /// Returns the host channel for test inspection or platform integration.
    pub fn channel_mut(&mut self) -> &mut C {
        &mut self.channel
    }

    /// Returns whether the host channel is logically connected.
    pub const fn is_connected(&self) -> bool {
        self.connected
    }
}

impl<C: CmTcpChannel> CmTcpLink<C> {
    /// Connects through the injected channel. No socket or DNS operation occurs here.
    pub fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), CmTcpLinkError<C::Error>> {
        if endpoint.transport() != CmTransport::Tcp {
            return Err(CmTcpLinkError::UnsupportedTransport(endpoint.transport()));
        }
        if self.connected {
            self.channel.close();
            self.connected = false;
        }
        self.decoder.reset();
        self.channel
            .connect(endpoint)
            .map_err(CmTcpLinkError::Channel)?;
        self.connected = true;
        Ok(())
    }

    /// Wraps and sends a complete CM message payload.
    pub fn send_payload(&mut self, payload: &[u8]) -> Result<(), CmTcpLinkError<C::Error>> {
        if !self.connected {
            return Err(CmTcpLinkError::NotConnected);
        }
        let envelope =
            encode_tcp_envelope(payload, self.envelope_limits).map_err(CmTcpLinkError::Envelope)?;
        self.channel
            .send(&envelope)
            .map_err(CmTcpLinkError::Channel)
    }

    /// Feeds bytes received from the host channel and returns complete message payloads.
    pub fn receive_bytes(
        &mut self,
        bytes: &[u8],
    ) -> Result<Vec<Vec<u8>>, CmTcpLinkError<C::Error>> {
        if !self.connected {
            return Err(CmTcpLinkError::NotConnected);
        }
        self.decoder.push(bytes).map_err(CmTcpLinkError::Envelope)
    }

    /// Reports whether a connected channel ended with a partial envelope.
    pub fn finish_receive(&self) -> Result<(), CmTcpLinkError<C::Error>> {
        self.decoder.finish().map_err(CmTcpLinkError::Envelope)
    }

    /// Closes the host channel and discards the logical connection state.
    pub fn close(&mut self) {
        self.channel.close();
        self.decoder.reset();
        self.connected = false;
    }
}

impl<C: CmTcpReceiveChannel> CmTcpLink<C> {
    /// Reads one host-channel block and feeds it to the bounded envelope decoder.
    pub fn receive_from_channel(&mut self, buffer: &mut [u8]) -> CmTcpReceiveResult<C::Error> {
        if !self.connected {
            return Err(CmTcpLinkError::NotConnected);
        }
        let count = self
            .channel
            .receive(buffer)
            .map_err(CmTcpLinkError::Channel)?;
        let payloads = self
            .decoder
            .push(&buffer[..count])
            .map_err(CmTcpLinkError::Envelope)?;
        Ok((count, payloads))
    }
}

/// Bounds for one CM message and its header fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MessageLimits {
    /// Maximum body bytes.
    pub max_body_bytes: u64,
    /// Maximum protobuf header bytes.
    pub max_header_bytes: u64,
    /// Maximum complete message bytes.
    pub max_message_bytes: u64,
    /// Maximum number of protobuf fields scanned in the common header.
    pub max_proto_fields: u32,
    /// Maximum length-delimited field bytes scanned in the common header.
    pub max_proto_field_bytes: u64,
}

impl Default for MessageLimits {
    fn default() -> Self {
        Self {
            max_body_bytes: 8 * 1024 * 1024,
            max_header_bytes: 64 * 1024,
            max_message_bytes: 8 * 1024 * 1024 + 64 * 1024,
            max_proto_fields: 256,
            max_proto_field_bytes: 64 * 1024,
        }
    }
}

/// Message/header parsing failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MessageError {
    InvalidLimits,
    MessageTooLarge {
        actual: u64,
        limit: u64,
    },
    BodyTooLarge {
        actual: u64,
        limit: u64,
    },
    HeaderTooLarge {
        actual: u64,
        limit: u64,
    },
    Truncated {
        needed: u64,
        available: u64,
    },
    InvalidEmsg,
    ProtobufHeaderRequired,
    InvalidHeaderSize {
        actual: u8,
    },
    InvalidHeaderVersion {
        actual: u16,
    },
    InvalidHeaderCanary {
        actual: u8,
    },
    NegativeHeaderLength {
        actual: i32,
    },
    InvalidProtoFieldKey,
    InvalidProtoWireType {
        field: u32,
        wire_type: u8,
    },
    WrongProtoWireType {
        field: u32,
        expected: u8,
        actual: u8,
    },
    TooManyProtoFields {
        count: u64,
        limit: u64,
    },
    ProtoFieldTooLarge {
        length: u64,
        limit: u64,
    },
    InvalidUtf8,
    AllocationFailed,
    ArithmeticOverflow,
}

impl fmt::Display for MessageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("CM message limits are invalid"),
            Self::MessageTooLarge { actual, limit } => {
                write!(formatter, "CM message is {actual} bytes, limit is {limit}")
            }
            Self::BodyTooLarge { actual, limit } => {
                write!(
                    formatter,
                    "CM message body is {actual} bytes, limit is {limit}"
                )
            }
            Self::HeaderTooLarge { actual, limit } => {
                write!(
                    formatter,
                    "CM message header is {actual} bytes, limit is {limit}"
                )
            }
            Self::Truncated { needed, available } => {
                write!(
                    formatter,
                    "CM message needs {needed} bytes, only {available} available"
                )
            }
            Self::InvalidEmsg => formatter.write_str("invalid CM EMsg value"),
            Self::ProtobufHeaderRequired => formatter.write_str("protobuf header is required"),
            Self::InvalidHeaderSize { actual } => {
                write!(formatter, "invalid extended header size {actual}")
            }
            Self::InvalidHeaderVersion { actual } => {
                write!(formatter, "invalid extended header version {actual}")
            }
            Self::InvalidHeaderCanary { actual } => {
                write!(formatter, "invalid extended header canary 0x{actual:02x}")
            }
            Self::NegativeHeaderLength { actual } => {
                write!(formatter, "negative protobuf header length {actual}")
            }
            Self::InvalidProtoFieldKey => formatter.write_str("invalid protobuf field key"),
            Self::InvalidProtoWireType { field, wire_type } => {
                write!(
                    formatter,
                    "protobuf field {field} has unsupported wire type {wire_type}"
                )
            }
            Self::WrongProtoWireType {
                field,
                expected,
                actual,
            } => write!(
                formatter,
                "protobuf field {field} expects wire type {expected}, got {actual}"
            ),
            Self::TooManyProtoFields { count, limit } => {
                write!(
                    formatter,
                    "protobuf header has {count} fields, limit is {limit}"
                )
            }
            Self::ProtoFieldTooLarge { length, limit } => {
                write!(
                    formatter,
                    "protobuf field is {length} bytes, limit is {limit}"
                )
            }
            Self::InvalidUtf8 => formatter.write_str("protobuf header string is not UTF-8"),
            Self::AllocationFailed => formatter.write_str("CM message allocation failed"),
            Self::ArithmeticOverflow => {
                formatter.write_str("CM message size arithmetic overflowed")
            }
        }
    }
}

impl std::error::Error for MessageError {}

fn validate_message_limits(limits: MessageLimits) -> Result<(), MessageError> {
    let header = 4_u64
        .checked_add(limits.max_header_bytes)
        .ok_or(MessageError::ArithmeticOverflow)?;
    if limits.max_message_bytes < header
        || limits.max_proto_fields == 0
        || limits.max_proto_field_bytes == 0
    {
        return Err(MessageError::InvalidLimits);
    }
    Ok(())
}

/// A basic legacy header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BasicHeader {
    pub target_job: WireJobId,
    pub source_job: WireJobId,
}

impl Default for BasicHeader {
    fn default() -> Self {
        Self {
            target_job: WireJobId::NONE,
            source_job: WireJobId::NONE,
        }
    }
}

/// An extended legacy client header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExtendedHeader {
    pub target_job: WireJobId,
    pub source_job: WireJobId,
    pub steam_id: u64,
    pub session_id: i32,
}

impl Default for ExtendedHeader {
    fn default() -> Self {
        Self {
            target_job: WireJobId::NONE,
            source_job: WireJobId::NONE,
            steam_id: 0,
            session_id: 0,
        }
    }
}

/// Selected fields from the protobuf common header. Unknown fields are accepted and ignored.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProtoHeaderFields {
    pub steam_id: Option<u64>,
    pub client_session_id: Option<i32>,
    pub routing_app_id: Option<u32>,
    pub source_job: WireJobId,
    pub target_job: WireJobId,
    pub target_job_name: Option<String>,
    pub result: Option<i32>,
    pub error_message: Option<String>,
}

/// A parsed message header.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MessageHeader<'a> {
    Basic(BasicHeader),
    Extended(ExtendedHeader),
    Protobuf {
        fields: ProtoHeaderFields,
        raw: &'a [u8],
    },
}

/// A parsed CM message borrowing its body and, for protobuf messages, raw common-header bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Message<'a> {
    pub emsg: EMsg,
    pub header: MessageHeader<'a>,
    pub body: &'a [u8],
}

/// The minimal body supported for the connection heartbeat message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientHeartbeat {
    /// Requests a heartbeat response when set.
    pub send_reply: bool,
}

fn reserve_header_bytes(
    output: &mut Vec<u8>,
    additional: usize,
    limit: u64,
) -> Result<(), MessageError> {
    let current = u64::try_from(output.len()).map_err(|_| MessageError::ArithmeticOverflow)?;
    let additional = u64::try_from(additional).map_err(|_| MessageError::ArithmeticOverflow)?;
    let total = current
        .checked_add(additional)
        .ok_or(MessageError::ArithmeticOverflow)?;
    if total > limit {
        return Err(MessageError::HeaderTooLarge {
            actual: total,
            limit,
        });
    }
    output
        .try_reserve_exact(
            usize::try_from(additional).map_err(|_| MessageError::ArithmeticOverflow)?,
        )
        .map_err(|_| MessageError::AllocationFailed)
}

fn varint_len(mut value: u64) -> usize {
    let mut length = 1;
    while value >= 0x80 {
        value >>= 7;
        length += 1;
    }
    length
}

fn push_varint(output: &mut Vec<u8>, mut value: u64, limit: u64) -> Result<(), MessageError> {
    reserve_header_bytes(output, varint_len(value), limit)?;
    while value >= 0x80 {
        output.push((value as u8) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
    Ok(())
}

fn push_key(
    output: &mut Vec<u8>,
    field: u32,
    wire_type: u8,
    limit: u64,
) -> Result<(), MessageError> {
    let key = u64::from(field)
        .checked_shl(3)
        .and_then(|value| value.checked_add(u64::from(wire_type)))
        .ok_or(MessageError::ArithmeticOverflow)?;
    push_varint(output, key, limit)
}

fn push_fixed64_field(
    output: &mut Vec<u8>,
    field: u32,
    value: u64,
    limit: u64,
) -> Result<(), MessageError> {
    push_key(output, field, 1, limit)?;
    reserve_header_bytes(output, 8, limit)?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

fn push_i32_field(
    output: &mut Vec<u8>,
    field: u32,
    value: i32,
    limit: u64,
) -> Result<(), MessageError> {
    push_key(output, field, 0, limit)?;
    push_varint(output, i64::from(value) as u64, limit)
}

fn push_u32_field(
    output: &mut Vec<u8>,
    field: u32,
    value: u32,
    limit: u64,
) -> Result<(), MessageError> {
    push_key(output, field, 0, limit)?;
    push_varint(output, u64::from(value), limit)
}

fn push_string_field(
    output: &mut Vec<u8>,
    field: u32,
    value: &str,
    limits: MessageLimits,
) -> Result<(), MessageError> {
    let length = u64::try_from(value.len()).map_err(|_| MessageError::ArithmeticOverflow)?;
    if length > limits.max_proto_field_bytes {
        return Err(MessageError::ProtoFieldTooLarge {
            length,
            limit: limits.max_proto_field_bytes,
        });
    }
    push_key(output, field, 2, limits.max_header_bytes)?;
    push_varint(output, length, limits.max_header_bytes)?;
    reserve_header_bytes(output, value.len(), limits.max_header_bytes)?;
    output.extend_from_slice(value.as_bytes());
    Ok(())
}

/// Encodes the bounded, commonly routed fields of `CMsgProtoBufHeader`.
///
/// Unknown and less frequently used routing fields remain intentionally unavailable until an
/// approved schema and generated types exist. Omitting the wire Job ID fields preserves their
/// protocol default of `u64::MAX`.
pub fn encode_proto_header(
    fields: &ProtoHeaderFields,
    limits: MessageLimits,
) -> Result<Vec<u8>, MessageError> {
    validate_message_limits(limits)?;
    let mut output = Vec::new();
    let initial_capacity = usize::try_from(limits.max_header_bytes.min(64))
        .map_err(|_| MessageError::ArithmeticOverflow)?;
    output
        .try_reserve_exact(initial_capacity)
        .map_err(|_| MessageError::AllocationFailed)?;
    if let Some(value) = fields.steam_id {
        push_fixed64_field(&mut output, 1, value, limits.max_header_bytes)?;
    }
    if let Some(value) = fields.client_session_id {
        push_i32_field(&mut output, 2, value, limits.max_header_bytes)?;
    }
    if let Some(value) = fields.routing_app_id {
        push_u32_field(&mut output, 3, value, limits.max_header_bytes)?;
    }
    if !fields.source_job.is_none() {
        push_fixed64_field(
            &mut output,
            10,
            fields.source_job.get(),
            limits.max_header_bytes,
        )?;
    }
    if !fields.target_job.is_none() {
        push_fixed64_field(
            &mut output,
            11,
            fields.target_job.get(),
            limits.max_header_bytes,
        )?;
    }
    if let Some(value) = fields.target_job_name.as_deref() {
        push_string_field(&mut output, 12, value, limits)?;
    }
    if let Some(value) = fields.result {
        push_i32_field(&mut output, 13, value, limits.max_header_bytes)?;
    }
    if let Some(value) = fields.error_message.as_deref() {
        push_string_field(&mut output, 14, value, limits)?;
    }
    let length = u64::try_from(output.len()).map_err(|_| MessageError::ArithmeticOverflow)?;
    if length > limits.max_header_bytes {
        return Err(MessageError::HeaderTooLarge {
            actual: length,
            limit: limits.max_header_bytes,
        });
    }
    Ok(output)
}

/// Encodes a protobuf message after encoding the bounded common header fields.
pub fn encode_protobuf_message_with_header(
    emsg: EMsg,
    fields: &ProtoHeaderFields,
    body: &[u8],
    limits: MessageLimits,
) -> Result<Vec<u8>, MessageError> {
    let header = encode_proto_header(fields, limits)?;
    encode_protobuf_message(emsg, &header, body, limits)
}

/// Encodes the known connection heartbeat body and common header.
pub fn encode_client_heartbeat(
    fields: &ProtoHeaderFields,
    heartbeat: ClientHeartbeat,
    limits: MessageLimits,
) -> Result<Vec<u8>, MessageError> {
    let body = if heartbeat.send_reply {
        [0x08, 0x01].as_slice()
    } else {
        &[]
    };
    encode_protobuf_message_with_header(
        EMsg::new(message_ids::CLIENT_HEARTBEAT),
        fields,
        body,
        limits,
    )
}

/// Decodes the bounded heartbeat body without interpreting unrelated fields.
pub fn decode_client_heartbeat(
    body: &[u8],
    limits: MessageLimits,
) -> Result<ClientHeartbeat, MessageError> {
    validate_body(body, limits)?;
    let mut cursor = 0_usize;
    let mut fields = 0_u64;
    let mut send_reply = false;
    while cursor < body.len() {
        fields = fields
            .checked_add(1)
            .ok_or(MessageError::ArithmeticOverflow)?;
        if fields > u64::from(limits.max_proto_fields) {
            return Err(MessageError::TooManyProtoFields {
                count: fields,
                limit: u64::from(limits.max_proto_fields),
            });
        }
        let key = read_varint(body, &mut cursor)?;
        let field = u32::try_from(key >> 3).map_err(|_| MessageError::InvalidProtoFieldKey)?;
        let wire_type = u8::try_from(key & 0x07).map_err(|_| MessageError::InvalidProtoFieldKey)?;
        if field == 0 {
            return Err(MessageError::InvalidProtoFieldKey);
        }
        if field == 1 {
            if wire_type != 0 {
                return Err(MessageError::WrongProtoWireType {
                    field,
                    expected: 0,
                    actual: wire_type,
                });
            }
            send_reply = read_varint(body, &mut cursor)? != 0;
        } else {
            skip_proto_value(body, &mut cursor, wire_type, limits)?;
        }
    }
    Ok(ClientHeartbeat { send_reply })
}

/// Direction of a synthetic replay record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayDirection {
    Outbound,
    Inbound,
}

impl ReplayDirection {
    fn to_byte(self) -> u8 {
        match self {
            Self::Outbound => 0,
            Self::Inbound => 1,
        }
    }

    fn from_byte(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Outbound),
            1 => Some(Self::Inbound),
            _ => None,
        }
    }
}

/// Bounds for the synthetic protocol replay format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReplayLimits {
    pub max_records: u32,
    pub max_record_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for ReplayLimits {
    fn default() -> Self {
        Self {
            max_records: 256,
            max_record_bytes: 8 * 1024 * 1024,
            max_total_bytes: 16 * 1024 * 1024,
        }
    }
}

/// A replay record containing only synthetic CM payload bytes.
#[derive(Clone, Eq, PartialEq)]
pub struct ReplayRecord {
    pub direction: ReplayDirection,
    pub payload: Vec<u8>,
}

impl fmt::Debug for ReplayRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplayRecord")
            .field("direction", &self.direction)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

/// A bounded, deterministic, synthetic CM record/replay log.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ReplayLog {
    records: Vec<ReplayRecord>,
}

impl fmt::Debug for ReplayLog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplayLog")
            .field("record_count", &self.records.len())
            .finish()
    }
}

/// Replay format failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReplayError {
    InvalidLimits,
    InvalidMagic,
    UnsupportedVersion { actual: u16 },
    InvalidDirection { actual: u8 },
    TooManyRecords { count: u64, limit: u64 },
    RecordTooLarge { length: u64, limit: u64 },
    TotalTooLarge { length: u64, limit: u64 },
    TrailingBytes { count: u64 },
    Truncated { needed: u64, available: u64 },
    AllocationFailed,
    ArithmeticOverflow,
}

impl fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("replay limits are invalid"),
            Self::InvalidMagic => formatter.write_str("invalid replay magic"),
            Self::UnsupportedVersion { actual } => {
                write!(formatter, "unsupported replay version {actual}")
            }
            Self::InvalidDirection { actual } => {
                write!(formatter, "invalid replay direction {actual}")
            }
            Self::TooManyRecords { count, limit } => {
                write!(formatter, "replay has {count} records, limit is {limit}")
            }
            Self::RecordTooLarge { length, limit } => {
                write!(
                    formatter,
                    "replay record is {length} bytes, limit is {limit}"
                )
            }
            Self::TotalTooLarge { length, limit } => {
                write!(formatter, "replay is {length} bytes, limit is {limit}")
            }
            Self::TrailingBytes { count } => {
                write!(formatter, "replay has {count} trailing bytes")
            }
            Self::Truncated { needed, available } => {
                write!(
                    formatter,
                    "replay needs {needed} bytes, only {available} available"
                )
            }
            Self::AllocationFailed => formatter.write_str("replay allocation failed"),
            Self::ArithmeticOverflow => formatter.write_str("replay size arithmetic overflowed"),
        }
    }
}

impl std::error::Error for ReplayError {}

const REPLAY_MAGIC: [u8; 4] = *b"SCRP";
const REPLAY_VERSION: u16 = 1;
const REPLAY_RECORD_HEADER_LEN: usize = 8;

fn validate_replay_limits(limits: ReplayLimits) -> Result<(), ReplayError> {
    if limits.max_records == 0 || limits.max_record_bytes > u64::from(u32::MAX) {
        return Err(ReplayError::InvalidLimits);
    }
    Ok(())
}

impl ReplayLog {
    /// Creates an empty log.
    pub fn new(limits: ReplayLimits) -> Result<Self, ReplayError> {
        validate_replay_limits(limits)?;
        Ok(Self::default())
    }

    /// Appends a record after applying count, record, and total limits.
    pub fn push(&mut self, record: ReplayRecord, limits: ReplayLimits) -> Result<(), ReplayError> {
        validate_replay_limits(limits)?;
        let count = u64::try_from(self.records.len())
            .map_err(|_| ReplayError::ArithmeticOverflow)?
            .checked_add(1)
            .ok_or(ReplayError::ArithmeticOverflow)?;
        if count > u64::from(limits.max_records) {
            return Err(ReplayError::TooManyRecords {
                count,
                limit: u64::from(limits.max_records),
            });
        }
        let record_len =
            u64::try_from(record.payload.len()).map_err(|_| ReplayError::ArithmeticOverflow)?;
        if record_len > limits.max_record_bytes {
            return Err(ReplayError::RecordTooLarge {
                length: record_len,
                limit: limits.max_record_bytes,
            });
        }
        let total = self
            .encoded_len()?
            .checked_add(
                u64::try_from(REPLAY_RECORD_HEADER_LEN)
                    .map_err(|_| ReplayError::ArithmeticOverflow)?
                    .checked_add(record_len)
                    .ok_or(ReplayError::ArithmeticOverflow)?,
            )
            .ok_or(ReplayError::ArithmeticOverflow)?;
        if total > limits.max_total_bytes {
            return Err(ReplayError::TotalTooLarge {
                length: total,
                limit: limits.max_total_bytes,
            });
        }
        self.records
            .try_reserve(1)
            .map_err(|_| ReplayError::AllocationFailed)?;
        self.records.push(record);
        Ok(())
    }

    /// Returns records in capture order.
    pub fn records(&self) -> &[ReplayRecord] {
        &self.records
    }

    fn encoded_len(&self) -> Result<u64, ReplayError> {
        let mut total = 10_u64;
        for record in &self.records {
            total = total
                .checked_add(
                    u64::try_from(REPLAY_RECORD_HEADER_LEN)
                        .map_err(|_| ReplayError::ArithmeticOverflow)?,
                )
                .ok_or(ReplayError::ArithmeticOverflow)?
                .checked_add(
                    u64::try_from(record.payload.len())
                        .map_err(|_| ReplayError::ArithmeticOverflow)?,
                )
                .ok_or(ReplayError::ArithmeticOverflow)?;
        }
        Ok(total)
    }

    /// Encodes the complete replay log as `SCRP`, version, count, then records.
    pub fn encode(&self, limits: ReplayLimits) -> Result<Vec<u8>, ReplayError> {
        validate_replay_limits(limits)?;
        let count =
            u64::try_from(self.records.len()).map_err(|_| ReplayError::ArithmeticOverflow)?;
        if count > u64::from(limits.max_records) {
            return Err(ReplayError::TooManyRecords {
                count,
                limit: u64::from(limits.max_records),
            });
        }
        let total = self.encoded_len()?;
        if total > limits.max_total_bytes {
            return Err(ReplayError::TotalTooLarge {
                length: total,
                limit: limits.max_total_bytes,
            });
        }
        let capacity = usize::try_from(total).map_err(|_| ReplayError::ArithmeticOverflow)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(capacity)
            .map_err(|_| ReplayError::AllocationFailed)?;
        output.extend_from_slice(&REPLAY_MAGIC);
        output.extend_from_slice(&REPLAY_VERSION.to_le_bytes());
        output.extend_from_slice(
            &u32::try_from(count)
                .map_err(|_| ReplayError::ArithmeticOverflow)?
                .to_le_bytes(),
        );
        for record in &self.records {
            let length =
                u64::try_from(record.payload.len()).map_err(|_| ReplayError::ArithmeticOverflow)?;
            if length > limits.max_record_bytes {
                return Err(ReplayError::RecordTooLarge {
                    length,
                    limit: limits.max_record_bytes,
                });
            }
            output.push(record.direction.to_byte());
            output.push(0);
            output.extend_from_slice(&0_u16.to_le_bytes());
            output.extend_from_slice(
                &u32::try_from(length)
                    .map_err(|_| ReplayError::ArithmeticOverflow)?
                    .to_le_bytes(),
            );
            output.extend_from_slice(&record.payload);
        }
        Ok(output)
    }

    /// Decodes a complete synthetic replay log with strict bounds.
    pub fn decode(input: &[u8], limits: ReplayLimits) -> Result<Self, ReplayError> {
        validate_replay_limits(limits)?;
        let actual = u64::try_from(input.len()).map_err(|_| ReplayError::ArithmeticOverflow)?;
        if actual > limits.max_total_bytes {
            return Err(ReplayError::TotalTooLarge {
                length: actual,
                limit: limits.max_total_bytes,
            });
        }
        if input.len() < 6 {
            return Err(ReplayError::Truncated {
                needed: 6,
                available: actual,
            });
        }
        if input[..4] != REPLAY_MAGIC {
            return Err(ReplayError::InvalidMagic);
        }
        let version = u16::from_le_bytes([input[4], input[5]]);
        if version != REPLAY_VERSION {
            return Err(ReplayError::UnsupportedVersion { actual: version });
        }
        if input.len() < 10 {
            return Err(ReplayError::Truncated {
                needed: 10,
                available: actual,
            });
        }
        let count = u64::from(u32::from_le_bytes([input[6], input[7], input[8], input[9]]));
        if count > u64::from(limits.max_records) {
            return Err(ReplayError::TooManyRecords {
                count,
                limit: u64::from(limits.max_records),
            });
        }
        let mut log = Self::default();
        let mut cursor = 10_usize;
        for _ in 0..count {
            let header_end = cursor
                .checked_add(REPLAY_RECORD_HEADER_LEN)
                .ok_or(ReplayError::ArithmeticOverflow)?;
            if input.len() < header_end {
                return Err(ReplayError::Truncated {
                    needed: u64::try_from(header_end).unwrap_or(u64::MAX),
                    available: actual,
                });
            }
            let direction =
                ReplayDirection::from_byte(input[cursor]).ok_or(ReplayError::InvalidDirection {
                    actual: input[cursor],
                })?;
            let length = u64::from(u32::from_le_bytes([
                input[cursor + 4],
                input[cursor + 5],
                input[cursor + 6],
                input[cursor + 7],
            ]));
            if length > limits.max_record_bytes {
                return Err(ReplayError::RecordTooLarge {
                    length,
                    limit: limits.max_record_bytes,
                });
            }
            let length = usize::try_from(length).map_err(|_| ReplayError::ArithmeticOverflow)?;
            let end = header_end
                .checked_add(length)
                .ok_or(ReplayError::ArithmeticOverflow)?;
            if input.len() < end {
                return Err(ReplayError::Truncated {
                    needed: u64::try_from(end).unwrap_or(u64::MAX),
                    available: actual,
                });
            }
            log.records
                .try_reserve(1)
                .map_err(|_| ReplayError::AllocationFailed)?;
            let mut payload = Vec::new();
            payload
                .try_reserve_exact(length)
                .map_err(|_| ReplayError::AllocationFailed)?;
            payload.extend_from_slice(&input[header_end..end]);
            log.records.push(ReplayRecord { direction, payload });
            cursor = end;
        }
        if cursor != input.len() {
            let count = input
                .len()
                .checked_sub(cursor)
                .ok_or(ReplayError::ArithmeticOverflow)?;
            return Err(ReplayError::TrailingBytes {
                count: u64::try_from(count).map_err(|_| ReplayError::ArithmeticOverflow)?,
            });
        }
        Ok(log)
    }
}

/// Encodes a basic legacy message body without the TCP envelope.
pub fn encode_basic_message(
    emsg: EMsg,
    header: BasicHeader,
    body: &[u8],
    limits: MessageLimits,
) -> Result<Vec<u8>, MessageError> {
    if emsg.is_protobuf() {
        return Err(MessageError::InvalidEmsg);
    }
    encode_message_parts(
        emsg.to_wire(),
        BASIC_HEADER_LEN - 4,
        body,
        limits,
        |output| {
            output.extend_from_slice(&header.target_job.get().to_le_bytes());
            output.extend_from_slice(&header.source_job.get().to_le_bytes());
            Ok(())
        },
    )
}

/// Encodes an extended legacy client message body without the TCP envelope.
pub fn encode_extended_message(
    emsg: EMsg,
    header: ExtendedHeader,
    body: &[u8],
    limits: MessageLimits,
) -> Result<Vec<u8>, MessageError> {
    if emsg.is_protobuf() {
        return Err(MessageError::InvalidEmsg);
    }
    encode_message_parts(
        emsg.to_wire(),
        EXTENDED_HEADER_LEN - 4,
        body,
        limits,
        |output| {
            output.push(EXTENDED_HEADER_LEN as u8);
            output.extend_from_slice(&2_u16.to_le_bytes());
            output.extend_from_slice(&header.target_job.get().to_le_bytes());
            output.extend_from_slice(&header.source_job.get().to_le_bytes());
            output.push(0xef);
            output.extend_from_slice(&header.steam_id.to_le_bytes());
            output.extend_from_slice(&header.session_id.to_le_bytes());
            Ok(())
        },
    )
}

/// Encodes a protobuf-framed message with caller-owned protobuf body bytes.
///
/// The common header remains opaque at this layer; [`parse_proto_header`] can inspect its bounded
/// routing fields without requiring generated protobuf code.
pub fn encode_protobuf_message(
    emsg: EMsg,
    proto_header: &[u8],
    body: &[u8],
    limits: MessageLimits,
) -> Result<Vec<u8>, MessageError> {
    let header_len =
        u64::try_from(proto_header.len()).map_err(|_| MessageError::ArithmeticOverflow)?;
    if header_len > limits.max_header_bytes || header_len > u64::from(i32::MAX as u32) {
        return Err(MessageError::HeaderTooLarge {
            actual: header_len,
            limit: limits.max_header_bytes.min(u64::from(i32::MAX as u32)),
        });
    }
    encode_message_parts(
        emsg.with_protobuf(true).to_wire(),
        4_usize
            .checked_add(proto_header.len())
            .ok_or(MessageError::ArithmeticOverflow)?,
        body,
        limits,
        |output| {
            output.extend_from_slice(
                &i32::try_from(proto_header.len())
                    .map_err(|_| MessageError::ArithmeticOverflow)?
                    .to_le_bytes(),
            );
            output.extend_from_slice(proto_header);
            Ok(())
        },
    )
}

fn encode_message_parts(
    raw_emsg: u32,
    header_tail_len: usize,
    body: &[u8],
    limits: MessageLimits,
    write_header: impl FnOnce(&mut Vec<u8>) -> Result<(), MessageError>,
) -> Result<Vec<u8>, MessageError> {
    validate_message_limits(limits)?;
    let body_len = u64::try_from(body.len()).map_err(|_| MessageError::ArithmeticOverflow)?;
    if body_len > limits.max_body_bytes {
        return Err(MessageError::BodyTooLarge {
            actual: body_len,
            limit: limits.max_body_bytes,
        });
    }
    let total_len = 4_u64
        .checked_add(u64::try_from(header_tail_len).map_err(|_| MessageError::ArithmeticOverflow)?)
        .and_then(|value| value.checked_add(body_len))
        .ok_or(MessageError::ArithmeticOverflow)?;
    if total_len > limits.max_message_bytes {
        return Err(MessageError::MessageTooLarge {
            actual: total_len,
            limit: limits.max_message_bytes,
        });
    }
    let total_len = usize::try_from(total_len).map_err(|_| MessageError::ArithmeticOverflow)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(total_len)
        .map_err(|_| MessageError::AllocationFailed)?;
    output.extend_from_slice(&raw_emsg.to_le_bytes());
    write_header(&mut output)?;
    output.extend_from_slice(body);
    Ok(output)
}

/// Parses a message using the caller-selected legacy header mode, or protobuf when flagged.
pub fn decode_message<'a>(
    input: &'a [u8],
    legacy_header: LegacyHeaderKind,
    limits: MessageLimits,
) -> Result<Message<'a>, MessageError> {
    validate_message_limits(limits)?;
    if input.len() < 4 {
        return Err(MessageError::Truncated {
            needed: 4,
            available: u64::try_from(input.len()).map_err(|_| MessageError::ArithmeticOverflow)?,
        });
    }
    let emsg = EMsg::from_wire(u32::from_le_bytes([input[0], input[1], input[2], input[3]]));
    if emsg.value() == message_ids::INVALID && input.len() == 4 {
        return Err(MessageError::InvalidEmsg);
    }
    if emsg.is_protobuf() {
        return decode_protobuf_message(input, emsg, limits);
    }
    match legacy_header {
        LegacyHeaderKind::Basic => decode_basic_message(input, emsg, limits),
        LegacyHeaderKind::Extended => decode_extended_message(input, emsg, limits),
    }
}

/// Selects the legacy header layout for a non-protobuf message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyHeaderKind {
    Basic,
    Extended,
}

fn validate_message_size(input: &[u8], limits: MessageLimits) -> Result<(), MessageError> {
    let actual = u64::try_from(input.len()).map_err(|_| MessageError::ArithmeticOverflow)?;
    if actual > limits.max_message_bytes {
        return Err(MessageError::MessageTooLarge {
            actual,
            limit: limits.max_message_bytes,
        });
    }
    Ok(())
}

fn decode_basic_message<'a>(
    input: &'a [u8],
    emsg: EMsg,
    limits: MessageLimits,
) -> Result<Message<'a>, MessageError> {
    validate_message_size(input, limits)?;
    if input.len() < BASIC_HEADER_LEN {
        return Err(MessageError::Truncated {
            needed: BASIC_HEADER_LEN as u64,
            available: u64::try_from(input.len()).map_err(|_| MessageError::ArithmeticOverflow)?,
        });
    }
    let body = &input[BASIC_HEADER_LEN..];
    validate_body(body, limits)?;
    Ok(Message {
        emsg,
        header: MessageHeader::Basic(BasicHeader {
            target_job: WireJobId::new(u64::from_le_bytes(
                input[4..12]
                    .try_into()
                    .map_err(|_| MessageError::ArithmeticOverflow)?,
            )),
            source_job: WireJobId::new(u64::from_le_bytes(
                input[12..20]
                    .try_into()
                    .map_err(|_| MessageError::ArithmeticOverflow)?,
            )),
        }),
        body,
    })
}

fn decode_extended_message<'a>(
    input: &'a [u8],
    emsg: EMsg,
    limits: MessageLimits,
) -> Result<Message<'a>, MessageError> {
    validate_message_size(input, limits)?;
    if input.len() < EXTENDED_HEADER_LEN {
        return Err(MessageError::Truncated {
            needed: EXTENDED_HEADER_LEN as u64,
            available: u64::try_from(input.len()).map_err(|_| MessageError::ArithmeticOverflow)?,
        });
    }
    if input[4] != EXTENDED_HEADER_LEN as u8 {
        return Err(MessageError::InvalidHeaderSize { actual: input[4] });
    }
    let version = u16::from_le_bytes([input[5], input[6]]);
    if version != 2 {
        return Err(MessageError::InvalidHeaderVersion { actual: version });
    }
    if input[23] != 0xef {
        return Err(MessageError::InvalidHeaderCanary { actual: input[23] });
    }
    let body = &input[EXTENDED_HEADER_LEN..];
    validate_body(body, limits)?;
    Ok(Message {
        emsg,
        header: MessageHeader::Extended(ExtendedHeader {
            target_job: WireJobId::new(u64::from_le_bytes(
                input[7..15]
                    .try_into()
                    .map_err(|_| MessageError::ArithmeticOverflow)?,
            )),
            source_job: WireJobId::new(u64::from_le_bytes(
                input[15..23]
                    .try_into()
                    .map_err(|_| MessageError::ArithmeticOverflow)?,
            )),
            steam_id: u64::from_le_bytes(
                input[24..32]
                    .try_into()
                    .map_err(|_| MessageError::ArithmeticOverflow)?,
            ),
            session_id: i32::from_le_bytes(
                input[32..36]
                    .try_into()
                    .map_err(|_| MessageError::ArithmeticOverflow)?,
            ),
        }),
        body,
    })
}

fn decode_protobuf_message<'a>(
    input: &'a [u8],
    emsg: EMsg,
    limits: MessageLimits,
) -> Result<Message<'a>, MessageError> {
    validate_message_size(input, limits)?;
    if input.len() < 8 {
        return Err(MessageError::Truncated {
            needed: 8,
            available: u64::try_from(input.len()).map_err(|_| MessageError::ArithmeticOverflow)?,
        });
    }
    let header_length = i32::from_le_bytes(
        input[4..8]
            .try_into()
            .map_err(|_| MessageError::ArithmeticOverflow)?,
    );
    if header_length < 0 {
        return Err(MessageError::NegativeHeaderLength {
            actual: header_length,
        });
    }
    let header_length =
        u64::try_from(header_length).map_err(|_| MessageError::ArithmeticOverflow)?;
    if header_length > limits.max_header_bytes {
        return Err(MessageError::HeaderTooLarge {
            actual: header_length,
            limit: limits.max_header_bytes,
        });
    }
    let body_offset = 8_u64
        .checked_add(header_length)
        .ok_or(MessageError::ArithmeticOverflow)?;
    let body_offset_usize =
        usize::try_from(body_offset).map_err(|_| MessageError::ArithmeticOverflow)?;
    if input.len() < body_offset_usize {
        return Err(MessageError::Truncated {
            needed: body_offset,
            available: u64::try_from(input.len()).map_err(|_| MessageError::ArithmeticOverflow)?,
        });
    }
    let raw_header = &input[8..body_offset_usize];
    let fields = parse_proto_header(raw_header, limits)?;
    let body = &input[body_offset_usize..];
    validate_body(body, limits)?;
    Ok(Message {
        emsg,
        header: MessageHeader::Protobuf {
            fields,
            raw: raw_header,
        },
        body,
    })
}

fn validate_body(body: &[u8], limits: MessageLimits) -> Result<(), MessageError> {
    let actual = u64::try_from(body.len()).map_err(|_| MessageError::ArithmeticOverflow)?;
    if actual > limits.max_body_bytes {
        return Err(MessageError::BodyTooLarge {
            actual,
            limit: limits.max_body_bytes,
        });
    }
    Ok(())
}

fn read_varint(bytes: &[u8], cursor: &mut usize) -> Result<u64, MessageError> {
    let mut value = 0_u64;
    for shift in (0..70).step_by(7) {
        let byte = *bytes.get(*cursor).ok_or_else(|| MessageError::Truncated {
            needed: u64::try_from(cursor.saturating_add(1)).unwrap_or(u64::MAX),
            available: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        })?;
        *cursor = cursor
            .checked_add(1)
            .ok_or(MessageError::ArithmeticOverflow)?;
        if shift == 63 && byte > 1 {
            return Err(MessageError::InvalidProtoFieldKey);
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(MessageError::InvalidProtoFieldKey)
}

fn read_fixed64(bytes: &[u8], cursor: &mut usize) -> Result<u64, MessageError> {
    let end = cursor
        .checked_add(8)
        .ok_or(MessageError::ArithmeticOverflow)?;
    let value = bytes
        .get(*cursor..end)
        .ok_or_else(|| MessageError::Truncated {
            needed: u64::try_from(end).unwrap_or(u64::MAX),
            available: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        })?;
    *cursor = end;
    Ok(u64::from_le_bytes(
        value
            .try_into()
            .map_err(|_| MessageError::ArithmeticOverflow)?,
    ))
}

fn read_length_delimited<'a>(
    bytes: &'a [u8],
    cursor: &mut usize,
    limits: MessageLimits,
) -> Result<&'a [u8], MessageError> {
    let length = read_varint(bytes, cursor)?;
    if length > limits.max_proto_field_bytes {
        return Err(MessageError::ProtoFieldTooLarge {
            length,
            limit: limits.max_proto_field_bytes,
        });
    }
    let length = usize::try_from(length).map_err(|_| MessageError::ArithmeticOverflow)?;
    let end = cursor
        .checked_add(length)
        .ok_or(MessageError::ArithmeticOverflow)?;
    let value = bytes
        .get(*cursor..end)
        .ok_or_else(|| MessageError::Truncated {
            needed: u64::try_from(end).unwrap_or(u64::MAX),
            available: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        })?;
    *cursor = end;
    Ok(value)
}

fn skip_proto_value(
    bytes: &[u8],
    cursor: &mut usize,
    wire_type: u8,
    limits: MessageLimits,
) -> Result<(), MessageError> {
    match wire_type {
        0 => {
            let _ = read_varint(bytes, cursor)?;
            Ok(())
        }
        1 => {
            let _ = read_fixed64(bytes, cursor)?;
            Ok(())
        }
        2 => {
            let _ = read_length_delimited(bytes, cursor, limits)?;
            Ok(())
        }
        5 => {
            let end = cursor
                .checked_add(4)
                .ok_or(MessageError::ArithmeticOverflow)?;
            if bytes.get(*cursor..end).is_none() {
                return Err(MessageError::Truncated {
                    needed: u64::try_from(end).unwrap_or(u64::MAX),
                    available: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                });
            }
            *cursor = end;
            Ok(())
        }
        3 | 4 => Err(MessageError::InvalidProtoWireType {
            field: 0,
            wire_type,
        }),
        _ => Err(MessageError::InvalidProtoWireType {
            field: 0,
            wire_type,
        }),
    }
}

/// Parses the bounded common protobuf header without requiring generated protobuf code.
pub fn parse_proto_header(
    bytes: &[u8],
    limits: MessageLimits,
) -> Result<ProtoHeaderFields, MessageError> {
    validate_message_limits(limits)?;
    if u64::try_from(bytes.len()).map_err(|_| MessageError::ArithmeticOverflow)?
        > limits.max_header_bytes
    {
        return Err(MessageError::HeaderTooLarge {
            actual: u64::try_from(bytes.len()).map_err(|_| MessageError::ArithmeticOverflow)?,
            limit: limits.max_header_bytes,
        });
    }
    let mut fields = ProtoHeaderFields {
        source_job: WireJobId::NONE,
        target_job: WireJobId::NONE,
        ..ProtoHeaderFields::default()
    };
    let mut cursor = 0_usize;
    let mut field_count = 0_u64;
    while cursor < bytes.len() {
        field_count = field_count
            .checked_add(1)
            .ok_or(MessageError::ArithmeticOverflow)?;
        if field_count > u64::from(limits.max_proto_fields) {
            return Err(MessageError::TooManyProtoFields {
                count: field_count,
                limit: u64::from(limits.max_proto_fields),
            });
        }
        let key = read_varint(bytes, &mut cursor)?;
        let field = u32::try_from(key >> 3).map_err(|_| MessageError::InvalidProtoFieldKey)?;
        let wire_type = u8::try_from(key & 0x07).map_err(|_| MessageError::InvalidProtoFieldKey)?;
        if field == 0 {
            return Err(MessageError::InvalidProtoFieldKey);
        }
        match field {
            1 => fields.steam_id = Some(read_known_fixed64(bytes, &mut cursor, field, wire_type)?),
            2 => {
                fields.client_session_id =
                    Some(read_known_i32(bytes, &mut cursor, field, wire_type)?)
            }
            3 => {
                fields.routing_app_id = Some(read_known_u32(bytes, &mut cursor, field, wire_type)?)
            }
            10 => {
                fields.source_job =
                    WireJobId::new(read_known_fixed64(bytes, &mut cursor, field, wire_type)?)
            }
            11 => {
                fields.target_job =
                    WireJobId::new(read_known_fixed64(bytes, &mut cursor, field, wire_type)?)
            }
            12 => {
                fields.target_job_name = Some(read_known_string(
                    bytes,
                    &mut cursor,
                    field,
                    wire_type,
                    limits,
                )?);
            }
            13 => fields.result = Some(read_known_i32(bytes, &mut cursor, field, wire_type)?),
            14 => {
                fields.error_message = Some(read_known_string(
                    bytes,
                    &mut cursor,
                    field,
                    wire_type,
                    limits,
                )?)
            }
            _ => skip_proto_value(bytes, &mut cursor, wire_type, limits)?,
        }
    }
    Ok(fields)
}

fn read_known_fixed64(
    bytes: &[u8],
    cursor: &mut usize,
    field: u32,
    actual: u8,
) -> Result<u64, MessageError> {
    if actual != 1 {
        return Err(MessageError::WrongProtoWireType {
            field,
            expected: 1,
            actual,
        });
    }
    read_fixed64(bytes, cursor)
}

fn read_known_u32(
    bytes: &[u8],
    cursor: &mut usize,
    field: u32,
    actual: u8,
) -> Result<u32, MessageError> {
    if actual != 0 {
        return Err(MessageError::WrongProtoWireType {
            field,
            expected: 0,
            actual,
        });
    }
    u32::try_from(read_varint(bytes, cursor)?).map_err(|_| MessageError::InvalidProtoFieldKey)
}

fn read_known_i32(
    bytes: &[u8],
    cursor: &mut usize,
    field: u32,
    actual: u8,
) -> Result<i32, MessageError> {
    if actual != 0 {
        return Err(MessageError::WrongProtoWireType {
            field,
            expected: 0,
            actual,
        });
    }
    Ok(read_varint(bytes, cursor)? as i32)
}

fn read_known_string(
    bytes: &[u8],
    cursor: &mut usize,
    field: u32,
    actual: u8,
    limits: MessageLimits,
) -> Result<String, MessageError> {
    if actual != 2 {
        return Err(MessageError::WrongProtoWireType {
            field,
            expected: 2,
            actual,
        });
    }
    let value = read_length_delimited(bytes, cursor, limits)?;
    let mut owned = Vec::new();
    owned
        .try_reserve_exact(value.len())
        .map_err(|_| MessageError::AllocationFailed)?;
    owned.extend_from_slice(value);
    String::from_utf8(owned).map_err(|_| MessageError::InvalidUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message_limits() -> MessageLimits {
        MessageLimits {
            max_body_bytes: 64,
            max_header_bytes: 64,
            max_message_bytes: 256,
            max_proto_fields: 16,
            max_proto_field_bytes: 32,
        }
    }

    #[test]
    fn tcp_envelope_round_trips_across_fragmentation() {
        let limits = TcpEnvelopeLimits {
            max_payload_bytes: 16,
            max_buffered_bytes: 64,
        };
        let first = encode_tcp_envelope(b"one", limits).unwrap();
        let second = encode_tcp_envelope(b"two", limits).unwrap();
        let mut input = first.clone();
        input.extend_from_slice(&second);
        let mut decoder = TcpEnvelopeDecoder::new(limits).unwrap();
        assert!(decoder.push(&input[..3]).unwrap().is_empty());
        assert_eq!(decoder.push(&input[3..11]).unwrap(), vec![b"one".to_vec()]);
        assert_eq!(decoder.completed_envelopes(), 1);
        assert_eq!(decoder.push(&input[11..]).unwrap(), vec![b"two".to_vec()]);
        assert_eq!(decoder.completed_envelopes(), 2);
        decoder.finish().unwrap();
        assert_eq!(decode_tcp_envelope(&first, limits).unwrap(), b"one");
    }

    #[test]
    fn tcp_envelope_rejects_bad_magic_and_lengths() {
        let limits = TcpEnvelopeLimits {
            max_payload_bytes: 4,
            max_buffered_bytes: 16,
        };
        assert_eq!(
            decode_tcp_envelope(&[1, 0, 0, 0, 0, 0, 0, 0], limits),
            Err(TcpEnvelopeError::InvalidMagic { actual: 0 })
        );
        assert_eq!(
            decode_tcp_envelope(&[5, 0, 0, 0, 0x56, 0x54, 0x30, 0x31, 1], limits),
            Err(TcpEnvelopeError::PayloadTooLarge {
                length: 5,
                limit: 4
            })
        );
    }

    #[test]
    fn basic_and_extended_headers_round_trip() {
        let limits = message_limits();
        let basic = encode_basic_message(
            EMsg::new(message_ids::CLIENT_HELLO),
            BasicHeader {
                target_job: WireJobId::new(7),
                source_job: WireJobId::new(8),
            },
            b"body",
            limits,
        )
        .unwrap();
        let parsed = decode_message(&basic, LegacyHeaderKind::Basic, limits).unwrap();
        assert_eq!(parsed.emsg.value(), message_ids::CLIENT_HELLO);
        assert_eq!(parsed.body, b"body");
        assert_eq!(
            parsed.header,
            MessageHeader::Basic(BasicHeader {
                target_job: WireJobId::new(7),
                source_job: WireJobId::new(8)
            })
        );

        let extended = encode_extended_message(
            EMsg::new(message_ids::CLIENT_LOGON),
            ExtendedHeader {
                target_job: WireJobId::new(9),
                source_job: WireJobId::new(10),
                steam_id: 11,
                session_id: 12,
            },
            b"legacy",
            limits,
        )
        .unwrap();
        let parsed = decode_message(&extended, LegacyHeaderKind::Extended, limits).unwrap();
        assert_eq!(parsed.body, b"legacy");
        assert_eq!(
            parsed.header,
            MessageHeader::Extended(ExtendedHeader {
                target_job: WireJobId::new(9),
                source_job: WireJobId::new(10),
                steam_id: 11,
                session_id: 12
            })
        );
    }

    #[test]
    fn protobuf_header_extracts_common_routing_fields() {
        let limits = message_limits();
        let proto_header = [
            0x09, 0x0b, 0, 0, 0, 0, 0, 0, 0, 0x10, 0x0c, 0x51, 0x15, 0, 0, 0, 0, 0, 0, 0, 0x59,
            0x16, 0, 0, 0, 0, 0, 0, 0, 0x62, 0x03, b'j', b'o', b'b', 0x68, 0x02, 0x72, 0x05, b'e',
            b'r', b'r', b'o', b'r',
        ];
        let encoded = encode_protobuf_message(
            EMsg::new(message_ids::CLIENT_HEARTBEAT),
            &proto_header,
            b"pb",
            limits,
        )
        .unwrap();
        let parsed = decode_message(&encoded, LegacyHeaderKind::Basic, limits).unwrap();
        assert!(parsed.emsg.is_protobuf());
        assert_eq!(parsed.body, b"pb");
        let MessageHeader::Protobuf { fields, raw } = parsed.header else {
            panic!("expected protobuf header")
        };
        assert_eq!(raw, proto_header);
        assert_eq!(fields.steam_id, Some(11));
        assert_eq!(fields.client_session_id, Some(12));
        assert_eq!(fields.source_job, WireJobId::new(21));
        assert_eq!(fields.target_job, WireJobId::new(22));
        assert_eq!(fields.target_job_name.as_deref(), Some("job"));
        assert_eq!(fields.result, Some(2));
        assert_eq!(fields.error_message.as_deref(), Some("error"));
    }

    #[test]
    fn protobuf_unknown_fields_are_skipped_and_malformed_fields_fail() {
        let limits = message_limits();
        let fields = parse_proto_header(&[0x98, 0x06, 0x01], limits).unwrap();
        assert_eq!(fields.source_job, WireJobId::NONE);
        assert_eq!(
            parse_proto_header(&[0x0a, 0x01, 0xff], limits),
            Err(MessageError::WrongProtoWireType {
                field: 1,
                expected: 1,
                actual: 2
            })
        );
        assert_eq!(
            parse_proto_header(&[0x10], limits),
            Err(MessageError::Truncated {
                needed: 2,
                available: 1
            })
        );
    }

    #[test]
    fn wire_job_id_sentinel_is_not_the_local_zero_sentinel() {
        assert!(WireJobId::NONE.is_none());
        assert_eq!(WireJobId::NONE.get(), u64::MAX);
        assert!(!WireJobId::new(0).is_none());
    }

    #[test]
    fn header_validation_rejects_extended_corruption_and_negative_proto_length() {
        let limits = message_limits();
        let mut extended = encode_extended_message(
            EMsg::new(message_ids::CLIENT_LOGON),
            ExtendedHeader::default(),
            b"",
            limits,
        )
        .unwrap();
        extended[4] = 35;
        assert_eq!(
            decode_message(&extended, LegacyHeaderKind::Extended, limits),
            Err(MessageError::InvalidHeaderSize { actual: 35 })
        );
        let mut proto = EMsg::new(message_ids::CLIENT_HEARTBEAT)
            .with_protobuf(true)
            .to_wire()
            .to_le_bytes()
            .to_vec();
        proto.extend_from_slice(&(-1_i32).to_le_bytes());
        assert_eq!(
            decode_message(&proto, LegacyHeaderKind::Basic, limits),
            Err(MessageError::NegativeHeaderLength { actual: -1 })
        );
    }

    #[test]
    fn heartbeat_body_and_common_header_round_trip() {
        let limits = message_limits();
        let fields = ProtoHeaderFields {
            source_job: WireJobId::new(31),
            target_job: WireJobId::new(32),
            client_session_id: Some(33),
            ..ProtoHeaderFields::default()
        };
        let encoded =
            encode_client_heartbeat(&fields, ClientHeartbeat { send_reply: true }, limits).unwrap();
        let parsed = decode_message(&encoded, LegacyHeaderKind::Basic, limits).unwrap();
        assert_eq!(
            decode_client_heartbeat(parsed.body, limits).unwrap(),
            ClientHeartbeat { send_reply: true }
        );
        let MessageHeader::Protobuf {
            fields: parsed_fields,
            ..
        } = parsed.header
        else {
            panic!("expected protobuf header")
        };
        assert_eq!(parsed_fields.source_job, WireJobId::new(31));
        assert_eq!(parsed_fields.target_job, WireJobId::new(32));
        assert_eq!(parsed_fields.client_session_id, Some(33));
        assert_eq!(
            decode_client_heartbeat(&[0x0a, 0x01, 0xff], limits),
            Err(MessageError::WrongProtoWireType {
                field: 1,
                expected: 0,
                actual: 2
            })
        );
    }

    #[test]
    fn typed_decoder_reads_login_and_manifest_bodies() {
        let limits = message_limits();
        let proto_limits = ProtoLimits {
            max_message_bytes: 256,
            max_field_bytes: 128,
            max_fields: 32,
            max_repeated_items: 8,
            max_multi_messages: 4,
        };
        let logon = ProtoClientLogon {
            protocol_version: Some(1),
            account_name: Some("account".to_owned()),
            password: Some(ProtoSecretString::new("secret")),
            ..ProtoClientLogon::anonymous(1)
        };
        let body = logon.encode(proto_limits).unwrap();
        let wire = encode_protobuf_message_with_header(
            EMsg::new(message_ids::CLIENT_LOGON),
            &ProtoHeaderFields::default(),
            &body,
            limits,
        )
        .unwrap();
        let decoded =
            decode_typed_message(&wire, LegacyHeaderKind::Basic, limits, proto_limits, 2).unwrap();
        assert_eq!(
            decoded.emsg,
            EMsg::new(message_ids::CLIENT_LOGON).with_protobuf(true)
        );
        assert_eq!(decoded.multi_children, Vec::new());
        assert!(matches!(decoded.body, TypedMessage::ClientLogon(_)));
        assert!(!format!("{decoded:?}").contains("secret"));
    }

    #[test]
    fn typed_decoder_expands_bounded_multi_messages() {
        let limits = message_limits();
        let proto_limits = ProtoLimits {
            max_message_bytes: 512,
            max_field_bytes: 256,
            max_fields: 32,
            max_repeated_items: 8,
            max_multi_messages: 4,
        };
        let child = encode_protobuf_message_with_header(
            EMsg::new(message_ids::CLIENT_HEARTBEAT),
            &ProtoHeaderFields::default(),
            &ProtoClientHello::new(1).encode(proto_limits).unwrap(),
            limits,
        )
        .unwrap();
        let multi = MultiMessage::from_messages(&[child.as_slice()], proto_limits).unwrap();
        let wire = encode_protobuf_message_with_header(
            EMsg::new(message_ids::MULTI),
            &ProtoHeaderFields::default(),
            &multi.encode(proto_limits).unwrap(),
            limits,
        )
        .unwrap();
        let decoded = decode_typed_message(&wire, LegacyHeaderKind::Basic, limits, proto_limits, 2);
        assert!(decoded.is_ok());
        assert_eq!(decoded.unwrap().multi_children.len(), 1);
    }

    #[test]
    fn typed_decoder_accepts_legacy_children_inside_multi_messages() {
        let limits = message_limits();
        let proto_limits = ProtoLimits {
            max_message_bytes: 512,
            max_field_bytes: 256,
            max_fields: 32,
            max_repeated_items: 8,
            max_multi_messages: 4,
        };
        let heartbeat = [0x08, 0x01];
        let child = encode_basic_message(
            EMsg::new(message_ids::CLIENT_HEARTBEAT),
            BasicHeader {
                target_job: WireJobId::new(7),
                source_job: WireJobId::new(8),
            },
            &heartbeat,
            limits,
        )
        .unwrap();
        let multi = MultiMessage::from_messages(&[child.as_slice()], proto_limits).unwrap();
        let wire = encode_protobuf_message_with_header(
            EMsg::new(message_ids::MULTI),
            &ProtoHeaderFields::default(),
            &multi.encode(proto_limits).unwrap(),
            limits,
        )
        .unwrap();

        let decoded =
            decode_typed_message(&wire, LegacyHeaderKind::Basic, limits, proto_limits, 2).unwrap();
        assert_eq!(decoded.multi_children.len(), 1);
        let child = &decoded.multi_children[0];
        assert_eq!(child.emsg, EMsg::new(message_ids::CLIENT_HEARTBEAT));
        assert_eq!(child.header.target_job, WireJobId::new(7));
        assert_eq!(child.header.source_job, WireJobId::new(8));
        assert!(matches!(child.body, TypedMessage::ClientHeartbeat(_)));
    }

    #[test]
    fn typed_decoder_accepts_extended_children_inside_multi_messages() {
        let limits = message_limits();
        let proto_limits = ProtoLimits {
            max_message_bytes: 512,
            max_field_bytes: 256,
            max_fields: 32,
            max_repeated_items: 8,
            max_multi_messages: 4,
        };
        let child = encode_extended_message(
            EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
            ExtendedHeader {
                target_job: WireJobId::new(7),
                source_job: WireJobId::new(8),
                steam_id: 76561198000000000,
                session_id: 9,
            },
            &[],
            limits,
        )
        .unwrap();
        let multi = MultiMessage::from_messages(&[child.as_slice()], proto_limits).unwrap();
        let wire = encode_protobuf_message_with_header(
            EMsg::new(message_ids::MULTI),
            &ProtoHeaderFields::default(),
            &multi.encode(proto_limits).unwrap(),
            limits,
        )
        .unwrap();

        let decoded =
            decode_typed_message(&wire, LegacyHeaderKind::Basic, limits, proto_limits, 2).unwrap();
        let child = &decoded.multi_children[0];
        assert_eq!(child.header.target_job, WireJobId::new(7));
        assert_eq!(child.header.source_job, WireJobId::new(8));
        assert_eq!(child.header.steam_id, Some(76561198000000000));
        assert_eq!(child.header.client_session_id, Some(9));
        assert!(matches!(child.body, TypedMessage::ClientLogonResponse(_)));
    }

    #[test]
    fn discovery_is_deterministic_and_excludes_failed_candidates() {
        let first = CmEndpoint::new("cm-one.invalid", 27017, CmTransport::Tcp).unwrap();
        let second = CmEndpoint::new("cm-two.invalid", 27018, CmTransport::WebSocket).unwrap();
        assert_eq!(first.address(), "cm-one.invalid:27017");
        assert_eq!(first.key(), "tcp://cm-one.invalid:27017");
        let mut discovery = CmDiscovery::new(
            vec![
                DiscoveryCandidate::new(first.clone(), 10),
                DiscoveryCandidate::new(second.clone(), 20),
            ],
            2,
        )
        .unwrap();
        assert_eq!(discovery.next().unwrap().endpoint(), &first);
        discovery
            .record_failure(&first, DiscoveryFailure::ConnectTimeout)
            .unwrap();
        assert_eq!(discovery.next().unwrap().endpoint(), &second);
        discovery
            .record_failure(&first, DiscoveryFailure::ConnectTimeout)
            .unwrap();
        assert!(discovery.health(&first).unwrap().excluded);
        discovery.record_success(&second).unwrap();
        assert_eq!(
            discovery.health(&second).unwrap(),
            DiscoveryHealth::default()
        );
        discovery.reset_health();
        assert_eq!(discovery.next().unwrap().endpoint(), &first);
        assert_eq!(
            discovery.health(&first).unwrap(),
            DiscoveryHealth::default()
        );
    }

    #[test]
    fn threshold_exclusions_become_eligible_after_the_maximum_cooldown() {
        let first = CmEndpoint::new("cm-one.invalid", 27017, CmTransport::Tcp).unwrap();
        let second = CmEndpoint::new("cm-two.invalid", 27018, CmTransport::Tcp).unwrap();
        let policy = DiscoveryCooldownPolicy {
            initial: Duration::from_secs(1),
            maximum: Duration::from_secs(8),
        };
        let mut discovery = CmDiscovery::with_cooldown(
            vec![
                DiscoveryCandidate::new(first.clone(), 0),
                DiscoveryCandidate::new(second.clone(), 1),
            ],
            2,
            policy,
        )
        .unwrap();
        for endpoint in [&first, &second] {
            discovery
                .record_failure_at(endpoint, DiscoveryFailure::ConnectionReset, Duration::ZERO)
                .unwrap();
            discovery
                .record_failure_at(endpoint, DiscoveryFailure::ConnectionReset, Duration::ZERO)
                .unwrap();
        }

        assert!(discovery.ordered_at(Duration::from_secs(7)).is_empty());
        assert_eq!(discovery.ordered_at(Duration::from_secs(8)).len(), 2);
    }

    /// One rejected handshake must not retire a candidate for the life of the process.
    #[test]
    fn a_protocol_exclusion_lasts_one_cooldown_rather_than_the_process() {
        let first = CmEndpoint::new("cm-one.invalid", 27017, CmTransport::Tcp).unwrap();
        let second = CmEndpoint::new("cm-two.invalid", 27018, CmTransport::Tcp).unwrap();
        let mut discovery = CmDiscovery::with_cooldown(
            vec![
                DiscoveryCandidate::new(first.clone(), 10),
                DiscoveryCandidate::new(second.clone(), 20),
            ],
            2,
            DiscoveryCooldownPolicy {
                initial: Duration::from_secs(1),
                maximum: Duration::from_secs(60),
            },
        )
        .unwrap();

        discovery
            .record_failure_at(&first, DiscoveryFailure::ProtocolRejected, Duration::ZERO)
            .unwrap();

        assert!(discovery.health(&first).unwrap().excluded);
        assert!(!discovery.is_eligible_at(&first, Duration::from_secs(59)));
        // The longest cooldown this plan configured is what bounds the exclusion, and after it the candidate is
        // offered again in rank order.
        assert!(discovery.is_eligible_at(&first, Duration::from_secs(60)));
        // Eligible again, but the candidate that has not failed is still asked first: recovery is a return to
        // the pool, not a way back to the front of it.
        assert_eq!(
            discovery
                .next_at(Duration::from_secs(60))
                .unwrap()
                .endpoint(),
            &second
        );
    }

    #[test]
    fn discovery_cooldown_is_monotonic_bounded_and_resets_on_success() {
        let first = CmEndpoint::new("cm-one.invalid", 27017, CmTransport::Tcp).unwrap();
        let second = CmEndpoint::new("cm-two.invalid", 27018, CmTransport::Tcp).unwrap();
        let mut discovery = CmDiscovery::with_cooldown(
            vec![
                DiscoveryCandidate::new(first.clone(), 10),
                DiscoveryCandidate::new(second.clone(), 20),
            ],
            4,
            DiscoveryCooldownPolicy {
                initial: Duration::from_secs(2),
                maximum: Duration::from_secs(3),
            },
        )
        .unwrap();

        discovery
            .record_failure_at(
                &first,
                DiscoveryFailure::ConnectionRefused,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(
            discovery.cooldown_until(&first).unwrap(),
            Some(Duration::from_secs(12))
        );
        assert_eq!(
            discovery
                .next_at(Duration::from_secs(11))
                .unwrap()
                .endpoint(),
            &second
        );
        assert!(discovery.is_eligible_at(&first, Duration::from_secs(12)));
        assert_eq!(
            discovery
                .next_at(Duration::from_secs(12))
                .unwrap()
                .endpoint(),
            &second
        );

        discovery
            .record_failure_at(
                &first,
                DiscoveryFailure::ConnectionReset,
                Duration::from_secs(12),
            )
            .unwrap();
        assert_eq!(
            discovery.cooldown_until(&first).unwrap(),
            Some(Duration::from_secs(15))
        );
        discovery.record_success(&first).unwrap();
        assert_eq!(discovery.cooldown_until(&first).unwrap(), None);
        assert_eq!(
            discovery.health(&first).unwrap(),
            DiscoveryHealth::default()
        );
        assert_eq!(
            discovery
                .next_at(Duration::from_secs(15))
                .unwrap()
                .endpoint(),
            &first
        );
    }

    #[test]
    fn wire_correlation_binds_and_completes_remote_jobs() {
        let mut correlation = WireCorrelation::new(2);
        let first = correlation.insert("first").unwrap();
        let second = correlation.insert("second").unwrap();
        let job = WireJobId::new(100);
        correlation.bind_job(first, job).unwrap();
        assert_eq!(
            correlation.bind_job(second, job),
            Err(WireCorrelationError::DuplicateJob(job))
        );
        assert_eq!(correlation.complete_by_job(job).unwrap(), (first, "first"));
        assert_eq!(correlation.len(), 1);
        assert_eq!(
            correlation.complete_by_job(job),
            Err(WireCorrelationError::UnknownJob(job))
        );
        assert_eq!(correlation.remove(second).unwrap(), "second");
        assert!(correlation.is_empty());
    }

    #[test]
    fn replay_log_round_trips_and_rejects_unbounded_records() {
        let limits = ReplayLimits {
            max_records: 2,
            max_record_bytes: 8,
            max_total_bytes: 64,
        };
        let mut log = ReplayLog::new(limits).unwrap();
        log.push(
            ReplayRecord {
                direction: ReplayDirection::Outbound,
                payload: b"hello".to_vec(),
            },
            limits,
        )
        .unwrap();
        log.push(
            ReplayRecord {
                direction: ReplayDirection::Inbound,
                payload: b"world".to_vec(),
            },
            limits,
        )
        .unwrap();
        assert_eq!(
            ReplayLog::decode(&log.encode(limits).unwrap(), limits).unwrap(),
            log
        );
        assert_eq!(
            log.push(
                ReplayRecord {
                    direction: ReplayDirection::Inbound,
                    payload: vec![0; 1],
                },
                limits,
            ),
            Err(ReplayError::TooManyRecords { count: 3, limit: 2 })
        );
        let mut corrupt = log.encode(limits).unwrap();
        corrupt[0] = b'X';
        assert_eq!(
            ReplayLog::decode(&corrupt, limits),
            Err(ReplayError::InvalidMagic)
        );
        let mut trailing = log.encode(limits).unwrap();
        trailing.push(0xff);
        assert_eq!(
            ReplayLog::decode(&trailing, limits),
            Err(ReplayError::TrailingBytes { count: 1 })
        );
    }

    #[derive(Default)]
    struct MemoryChannel {
        connected: bool,
        sent: Vec<Vec<u8>>,
        closed: bool,
    }

    impl CmTcpChannel for MemoryChannel {
        type Error = &'static str;

        fn connect(&mut self, _endpoint: &CmEndpoint) -> Result<(), Self::Error> {
            self.connected = true;
            Ok(())
        }

        fn send(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
            if !self.connected {
                return Err("not connected");
            }
            self.sent.push(bytes.to_vec());
            Ok(())
        }

        fn close(&mut self) {
            self.connected = false;
            self.closed = true;
        }
    }

    #[test]
    fn tcp_link_owns_only_framing_and_delegates_channel_lifecycle() {
        let limits = TcpEnvelopeLimits {
            max_payload_bytes: 32,
            max_buffered_bytes: 64,
        };
        let mut link = CmTcpLink::new(MemoryChannel::default(), limits).unwrap();
        assert_eq!(
            link.send_payload(b"before-connect"),
            Err(CmTcpLinkError::NotConnected)
        );
        let websocket = CmEndpoint::new("cm.invalid", 443, CmTransport::WebSocket).unwrap();
        assert_eq!(
            link.connect(&websocket),
            Err(CmTcpLinkError::UnsupportedTransport(CmTransport::WebSocket))
        );
        let endpoint = CmEndpoint::new("cm.invalid", 27017, CmTransport::Tcp).unwrap();
        link.connect(&endpoint).unwrap();
        link.send_payload(b"hello").unwrap();
        let sent = link.channel_mut().sent[0].clone();
        assert_eq!(decode_tcp_envelope(&sent, limits).unwrap(), b"hello");

        let split = sent.len() / 2;
        assert!(link.receive_bytes(&sent[..split]).unwrap().is_empty());
        assert_eq!(
            link.receive_bytes(&sent[split..]).unwrap(),
            vec![b"hello".to_vec()]
        );
        link.finish_receive().unwrap();
        link.close();
        assert!(!link.is_connected());
        assert!(link.channel_mut().closed);
    }

    #[test]
    fn standard_tcp_channel_rejects_invalid_configuration_and_requires_connection() {
        assert!(StdTcpChannel::new(StdTcpChannelConfig {
            connect_timeout: Duration::ZERO,
            ..StdTcpChannelConfig::default()
        })
        .is_err());
        let mut channel = StdTcpChannel::new(StdTcpChannelConfig::default()).unwrap();
        let mut buffer = [0_u8; 8];
        assert_eq!(
            channel.receive(&mut buffer).unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        assert_eq!(
            channel.send(b"payload").unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
    }
}
