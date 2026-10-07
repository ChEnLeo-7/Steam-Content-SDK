//! Deterministic session and authentication contracts for the SDK.
//!
//! This crate deliberately contains no Steam schemas, sockets, TLS, runtime, or live login. A
//! host supplies a [`ProtocolAdapter`] and a [`Clock`]. An adapter that needs an unapproved Steam
//! protobuf must return [`SessionError::UnsupportedSchema`]. Tests use synthetic adapters only.
//! Secrets are host-owned; this crate never persists credentials or tokens.

#![forbid(unsafe_code)]

mod controller;

use sc_transport::{CorrelationTable, JobId, RequestId};

mod credential_store;

pub use credential_store::{MemoryCredentialStore, MemoryCredentialStoreError};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

pub use controller::SessionController;

/// Session lifecycle, including transient authentication and reconnect phases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Authenticating,
    Authenticated,
    Reconnecting,
    Closed,
}

/// A monotonic time source injected by the host or a deterministic test.
pub trait Clock {
    fn now(&self) -> Duration;
}

/// A protocol implementation boundary. Implementations may be synthetic, but must not silently
/// invent behavior for a missing or unapproved schema.
pub trait ProtocolAdapter {
    fn connect(&mut self) -> Result<(), SessionError>;
    fn send(&mut self, request: OutboundRequest) -> Result<(), SessionError>;
    fn close(&mut self);
}

/// A typed service capability carried across the protocol adapter boundary.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ServiceCapability(pub String);

/// A bounded request passed to an injected protocol adapter.
#[derive(Clone, Eq, PartialEq)]
pub struct OutboundRequest {
    pub request_id: RequestId,
    pub capability: Option<ServiceCapability>,
    pub payload: Vec<u8>,
    pub replayable: bool,
}

impl fmt::Debug for OutboundRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutboundRequest")
            .field("request_id", &self.request_id)
            .field("capability", &self.capability)
            .field("payload_len", &self.payload.len())
            .field("replayable", &self.replayable)
            .finish()
    }
}

/// Why a pending request was terminated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PendingFailure {
    Disconnected,
    Closed,
    ReconnectNotReplayable,
}

/// The bounded stage at which account authentication failed.
///
/// This deliberately contains no account data, response text, or secret material. The optional
/// result is the numeric EResult reported by Steam when one was available.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthenticationFailureStage {
    ClientHello,
    PasswordRsaPublicKey,
    PasswordEncryption,
    BeginAuthSession,
    GuardCode,
    PollAuthSession,
    AccessTokenLogon,
}

/// A credential-safe category for the failure observed at an authentication stage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthenticationFailureCause {
    RemoteResult,
    RemoteClosed,
    ReadTimeout,
    TransportIo,
    TransportOther,
    Protocol,
    Steam3Envelope,
    Steam3Message,
    Steam3Ciphertext,
    Steam3Padding,
    Steam3Hmac,
    Steam3Handshake,
    CmEnvelope,
    CmMessage,
    CmTypedMessage,
    CmTypedMessageBody,
    CmTypedMessageProto,
    CmTypedMessageNonProtobuf,
    CmTypedMessageMultiDepth,
    CmTypedMessageMultiChild,
    CmRoute,
    UnexpectedResponse,
    Timeout,
    InvalidInput,
}

impl AuthenticationFailureCause {
    /// Returns whether this cause is an interrupted connection rather than a refused credential.
    ///
    /// The two are the same enum for the host otherwise, and they need opposite answers: a token Steam
    /// rejected is final until the host obtains a new one, while a connection the CM closed, dropped, or left
    /// silent is worth another attempt - against another candidate, when the plan has one. The protocol-level
    /// causes stay out: a failed handshake or an unexpected message is a defect to report, not a route to
    /// retry.
    ///
    /// [Self::CmRoute] is the one that was missing, and the device showed what it costs: a route failure -
    /// the carrier never reached a CM, so nothing about the credential was judged - arrived as
    /// `cause=CmRoute (result=None)`, was reported to the host as an authentication failure, and a host that
    /// clears a credential the service refused deleted a perfectly good stored account over a route hiccup.
    pub const fn is_transport(self) -> bool {
        matches!(
            self,
            Self::RemoteClosed
                | Self::ReadTimeout
                | Self::TransportIo
                | Self::TransportOther
                | Self::Timeout
                | Self::CmRoute
        )
    }
}

/// Stable, non-recursive cause carried when reconnect has already abandoned pending requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReconnectFailureCause {
    Authentication,
    SessionExpired,
    Transport,
    ProtocolAdapter,
    Internal,
}

/// Authentication and capability failures. No live protocol failure is represented as success.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionError {
    InvalidTransition {
        from: ConnectionState,
        to: ConnectionState,
    },
    NotConnected {
        state: ConnectionState,
    },
    Closed,
    PayloadTooLarge {
        actual: u64,
        limit: u64,
    },
    TooManyPending {
        limit: u64,
    },
    /// The CM transport or its discovered route failed; retrying another candidate may recover it.
    TransportFailure,
    /// The protocol adapter violated its own state/decoding contract and must not be reused blindly.
    AdapterFailure,
    /// A reconnect failed after pending requests were abandoned; preserves their disposition for the host.
    ReconnectFailure {
        cause: ReconnectFailureCause,
        replayable_requests: usize,
        abandoned_requests: usize,
    },
    AuthenticationFailure {
        stage: AuthenticationFailureStage,
        cause: AuthenticationFailureCause,
        result: Option<i32>,
    },
    UnsupportedSchema {
        capability: ServiceCapability,
    },
    CredentialStoreFailure,
    LogoutCredentialRevocationFailed {
        local_session_closed: bool,
    },
    DeviceIdentityFailure,
    Pending(PendingFailure),
}

impl SessionError {
    /** Reduces one concrete reconnect error to its bounded, non-recursive host decision. */
    pub fn reconnect_failure_cause(&self) -> ReconnectFailureCause {
        match self {
            Self::AuthenticationFailure { cause, .. } if cause.is_transport() => {
                ReconnectFailureCause::Transport
            }
            Self::AuthenticationFailure { .. } => ReconnectFailureCause::Authentication,
            Self::Closed => ReconnectFailureCause::SessionExpired,
            Self::TransportFailure | Self::NotConnected { .. } => ReconnectFailureCause::Transport,
            Self::AdapterFailure => ReconnectFailureCause::ProtocolAdapter,
            _ => ReconnectFailureCause::Internal,
        }
    }
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTransition { from, to } => {
                write!(f, "invalid transition {from:?} -> {to:?}")
            }
            Self::Closed => f.write_str("session is closed"),
            Self::NotConnected { state } => {
                write!(f, "cannot register a request while session is {state:?}")
            }
            Self::PayloadTooLarge { actual, limit } => {
                write!(f, "payload is {actual} bytes, limit is {limit}")
            }
            Self::TooManyPending { limit } => write!(f, "pending request limit is {limit}"),
            Self::TransportFailure => f.write_str("CM transport failed"),
            Self::AdapterFailure => f.write_str("protocol adapter failed"),
            Self::ReconnectFailure { cause, .. } => {
                write!(f, "session reconnect failed: {cause:?}")
            }
            Self::AuthenticationFailure {
                stage,
                cause,
                result,
            } => {
                write!(
                    f,
                    "authentication failed during {stage:?} cause={cause:?} (result={result:?})"
                )
            }
            Self::UnsupportedSchema { capability } => {
                write!(f, "unsupported schema capability: {}", capability.0)
            }
            Self::CredentialStoreFailure => f.write_str("credential store failed"),
            Self::LogoutCredentialRevocationFailed {
                local_session_closed,
            } => write!(
                f,
                "credential revocation failed; local session closed: {local_session_closed}"
            ),
            Self::DeviceIdentityFailure => f.write_str("device identity provider failed"),
            Self::Pending(reason) => write!(f, "pending request failed: {reason:?}"),
        }
    }
}

impl std::error::Error for SessionError {}

/// A bounded reconnect schedule. `jitter` is an injected value in [0, 1] and is never random here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReconnectPolicy {
    pub initial: Duration,
    pub maximum: Duration,
    pub max_attempts: u32,
    pub jitter_fraction: u32,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(1),
            maximum: Duration::from_secs(60),
            max_attempts: 8,
            jitter_fraction: 10,
        }
    }
}

impl ReconnectPolicy {
    pub fn delay(&self, attempt: u32, jitter_basis: u32) -> Option<Duration> {
        if attempt == 0 || attempt > self.max_attempts || self.initial > self.maximum {
            return None;
        }
        let exponent = attempt.saturating_sub(1).min(31);
        let base = self
            .initial
            .checked_mul(1u32 << exponent)
            .unwrap_or(self.maximum)
            .min(self.maximum);
        let jitter =
            (base.as_millis() * u128::from(self.jitter_fraction) * u128::from(jitter_basis % 100))
                / 10_000;
        let millis = base
            .as_millis()
            .saturating_add(jitter)
            .min(self.maximum.as_millis());
        Some(Duration::from_millis(
            u64::try_from(millis).unwrap_or(u64::MAX),
        ))
    }
}

/// Heartbeat decision based only on injected monotonic time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeartbeatDecision {
    Idle,
    Send,
    TimedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeartbeatPolicy {
    pub interval: Duration,
    pub timeout: Duration,
}

impl HeartbeatPolicy {
    pub fn decide(
        &self,
        now: Duration,
        last_sent: Duration,
        last_received: Duration,
    ) -> HeartbeatDecision {
        if now.saturating_sub(last_received) >= self.timeout {
            HeartbeatDecision::TimedOut
        } else if now.saturating_sub(last_sent) >= self.interval {
            HeartbeatDecision::Send
        } else {
            HeartbeatDecision::Idle
        }
    }
}

/// A refresh token held as secret bytes. Formatting is always redacted and drop overwrites storage.
#[derive(Clone, Eq, PartialEq)]
pub struct RefreshToken(Vec<u8>);

impl RefreshToken {
    pub fn new(value: impl Into<Vec<u8>>) -> Self {
        Self(value.into())
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for RefreshToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RefreshToken([REDACTED])")
    }
}
impl fmt::Display for RefreshToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}
impl Drop for RefreshToken {
    fn drop(&mut self) {
        overwrite_bytes(&mut self.0);
        self.0.clear();
    }
}

/// Credentials are loaded and revoked by the host's secure storage implementation.
pub trait CredentialStore {
    type Error: fmt::Display;
    fn load_refresh_token(&mut self, account: &str) -> Result<Option<RefreshToken>, Self::Error>;
    fn save_refresh_token(&mut self, account: &str, token: RefreshToken)
        -> Result<(), Self::Error>;
    fn revoke(&mut self, account: &str) -> Result<(), Self::Error>;
}

pub trait DeviceIdentityProvider {
    type Error: fmt::Display;
    fn device_identity(&mut self) -> Result<Vec<u8>, Self::Error>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnonymousLogin;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountLogin {
    pub account: String,
    pub password: SecretText,
}

#[derive(Clone, Eq, PartialEq)]
pub struct SecretText(String);
impl SecretText {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for SecretText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}
impl Drop for SecretText {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        overwrite_bytes(&mut bytes);
    }
}

/// One way Steam will let this logon be confirmed.
///
/// The three are genuinely different flows rather than three spellings of one: an emailed code, a code read
/// out of the account's Steam Guard mobile authenticator, and an approval tapped in the Steam mobile app.
/// Which of them an account may use is the service's answer, not the client's choice, and an account can allow
/// several at once - so a host is told the whole set and which one was selected, and may select another.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SteamGuardChoice {
    /// A code Steam emailed to the account's address.
    EmailCode,
    /// A code from the account's Steam Guard mobile authenticator.
    DeviceCode,
    /// An approval tapped in the Steam mobile app.
    DeviceConfirmation,
}

impl SteamGuardChoice {
    /// Every choice, in the order a host should offer them: the one that needs nothing read out first.
    pub const ALL: [Self; 3] = [Self::DeviceConfirmation, Self::DeviceCode, Self::EmailCode];

    /// Whether this choice is confirmed by the account holder entering a code.
    pub fn is_code(self) -> bool {
        matches!(self, Self::EmailCode | Self::DeviceCode)
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum AuthenticationChallenge {
    Email {
        challenge_id: String,
    },
    Mobile {
        challenge_id: String,
    },
    DeviceConfirmation {
        challenge_id: String,
    },
    Qr {
        challenge_id: String,
        uri: SecretText,
    },
}

impl fmt::Debug for AuthenticationChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Email { challenge_id } => f
                .debug_struct("Email")
                .field("challenge_id", challenge_id)
                .finish(),
            Self::Mobile { challenge_id } => f
                .debug_struct("Mobile")
                .field("challenge_id", challenge_id)
                .finish(),
            Self::DeviceConfirmation { challenge_id } => f
                .debug_struct("DeviceConfirmation")
                .field("challenge_id", challenge_id)
                .finish(),
            Self::Qr { challenge_id, uri } => f
                .debug_struct("Qr")
                .field("challenge_id", challenge_id)
                .field("uri", uri)
                .finish(),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum SessionEvent {
    StateChanged(ConnectionState),
    Heartbeat(HeartbeatDecision),
    AuthenticationChallenge(AuthenticationChallenge),
    PendingFailed {
        request_id: RequestId,
        reason: PendingFailure,
    },
    LoggedOut {
        revoked: bool,
    },
}

impl fmt::Debug for SessionEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StateChanged(state) => f.debug_tuple("StateChanged").field(state).finish(),
            Self::Heartbeat(decision) => f.debug_tuple("Heartbeat").field(decision).finish(),
            Self::AuthenticationChallenge(challenge) => f
                .debug_tuple("AuthenticationChallenge")
                .field(challenge)
                .finish(),
            Self::PendingFailed { request_id, reason } => f
                .debug_struct("PendingFailed")
                .field("request_id", request_id)
                .field("reason", reason)
                .finish(),
            Self::LoggedOut { revoked } => f
                .debug_struct("LoggedOut")
                .field("revoked", revoked)
                .finish(),
        }
    }
}

pub struct Session<C> {
    state: ConnectionState,
    clock: C,
    heartbeat: HeartbeatPolicy,
    last_sent: Duration,
    last_received: Duration,
    pending: CorrelationTable<Pending>,
    pending_ids: BTreeSet<RequestId>,
    replayable_ids: BTreeSet<RequestId>,
    payloads: BTreeMap<RequestId, Vec<u8>>,
    capabilities: BTreeMap<RequestId, Option<ServiceCapability>>,
    max_payload: u64,
    max_pending: u64,
    policy: ReconnectPolicy,
}

impl<C> fmt::Debug for Session<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let payload_bytes = self.payloads.values().fold(0_u64, |total, payload| {
            total.saturating_add(u64::try_from(payload.len()).unwrap_or(u64::MAX))
        });
        f.debug_struct("Session")
            .field("state", &self.state)
            .field("pending_count", &self.pending.len())
            .field("pending_payload_bytes", &payload_bytes)
            .field("max_payload", &self.max_payload)
            .field("max_pending", &self.max_pending)
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

struct Pending {
    payload_len: usize,
}

impl fmt::Debug for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pending")
            .field("payload_len", &self.payload_len)
            .finish()
    }
}

fn overwrite_bytes(bytes: &mut [u8]) {
    bytes.fill(0);
}

impl<C> Drop for Session<C> {
    fn drop(&mut self) {
        for payload in self.payloads.values_mut() {
            overwrite_bytes(payload);
        }
    }
}

impl<C: Clock> Session<C> {
    pub fn new(
        clock: C,
        heartbeat: HeartbeatPolicy,
        policy: ReconnectPolicy,
        max_payload: u64,
        max_pending: u64,
    ) -> Self {
        let now = clock.now();
        Self {
            state: ConnectionState::Disconnected,
            clock,
            heartbeat,
            last_sent: now,
            last_received: now,
            pending: CorrelationTable::new(max_pending),
            pending_ids: BTreeSet::new(),
            replayable_ids: BTreeSet::new(),
            payloads: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            max_payload,
            max_pending,
            policy,
        }
    }
    pub fn state(&self) -> ConnectionState {
        self.state
    }
    pub fn reconnect_policy(&self) -> ReconnectPolicy {
        self.policy
    }
    pub fn transition(&mut self, next: ConnectionState) -> Result<SessionEvent, SessionError> {
        let valid = matches!(
            (self.state, next),
            (
                ConnectionState::Disconnected,
                ConnectionState::Connecting | ConnectionState::Closed
            ) | (
                ConnectionState::Connecting,
                ConnectionState::Connected
                    | ConnectionState::Disconnected
                    | ConnectionState::Closed
            ) | (
                ConnectionState::Connected,
                ConnectionState::Authenticating
                    | ConnectionState::Reconnecting
                    | ConnectionState::Disconnected
                    | ConnectionState::Closed
            ) | (
                ConnectionState::Authenticating,
                ConnectionState::Authenticated
                    | ConnectionState::Connected
                    | ConnectionState::Reconnecting
                    | ConnectionState::Closed
            ) | (
                ConnectionState::Authenticated,
                ConnectionState::Reconnecting
                    | ConnectionState::Disconnected
                    | ConnectionState::Closed
            ) | (
                ConnectionState::Reconnecting,
                ConnectionState::Connecting
                    | ConnectionState::Disconnected
                    | ConnectionState::Closed
            )
        );
        if !valid {
            return Err(SessionError::InvalidTransition {
                from: self.state,
                to: next,
            });
        }
        if next == ConnectionState::Closed {
            self.close();
            return Ok(SessionEvent::StateChanged(next));
        }
        self.state = next;
        Ok(SessionEvent::StateChanged(next))
    }
    pub fn heartbeat(&self) -> HeartbeatDecision {
        self.heartbeat
            .decide(self.clock.now(), self.last_sent, self.last_received)
    }
    pub fn note_sent(&mut self) {
        self.last_sent = self.clock.now();
    }
    pub fn note_received(&mut self) {
        self.last_received = self.clock.now();
    }
    pub fn register(
        &mut self,
        payload: Vec<u8>,
        replayable: bool,
    ) -> Result<RequestId, SessionError> {
        self.register_request(payload, None, replayable)
    }

    /// Registers a request while retaining its service capability for reconnect replay.
    pub fn register_request(
        &mut self,
        payload: Vec<u8>,
        capability: Option<ServiceCapability>,
        replayable: bool,
    ) -> Result<RequestId, SessionError> {
        if self.state == ConnectionState::Closed {
            return Err(SessionError::Closed);
        }
        if !matches!(
            self.state,
            ConnectionState::Connected
                | ConnectionState::Authenticating
                | ConnectionState::Authenticated
        ) {
            return Err(SessionError::NotConnected { state: self.state });
        }
        let size = u64::try_from(payload.len()).map_err(|_| SessionError::PayloadTooLarge {
            actual: u64::MAX,
            limit: self.max_payload,
        })?;
        if size > self.max_payload {
            return Err(SessionError::PayloadTooLarge {
                actual: size,
                limit: self.max_payload,
            });
        }
        if u64::try_from(self.pending.len()).unwrap_or(u64::MAX) >= self.max_pending {
            return Err(SessionError::TooManyPending {
                limit: self.max_pending,
            });
        }
        let request_id = self
            .pending
            .insert(Pending {
                payload_len: payload.len(),
            })
            .map_err(|_| SessionError::TooManyPending {
                limit: self.max_pending,
            })?;
        self.pending_ids.insert(request_id);
        self.payloads.insert(request_id, payload);
        self.capabilities.insert(request_id, capability);
        if replayable {
            self.replayable_ids.insert(request_id);
        }
        Ok(request_id)
    }
    pub fn bind_job(&mut self, request_id: RequestId, job_id: JobId) -> Result<(), SessionError> {
        self.pending
            .bind_job(request_id, job_id)
            .map_err(|_| SessionError::Pending(PendingFailure::Disconnected))
    }

    /// Returns a bounded copy of a pending request for an adapter send or replay.
    pub fn pending_request(&self, request_id: RequestId) -> Result<OutboundRequest, SessionError> {
        self.pending
            .key(request_id)
            .map_err(|_| SessionError::Pending(PendingFailure::Disconnected))?;
        let payload = self
            .payloads
            .get(&request_id)
            .cloned()
            .ok_or(SessionError::Pending(PendingFailure::Disconnected))?;
        Ok(OutboundRequest {
            request_id,
            capability: self.capabilities.get(&request_id).cloned().flatten(),
            payload,
            replayable: self.replayable_ids.contains(&request_id),
        })
    }

    pub fn complete(&mut self, job_id: JobId) -> Result<(RequestId, Vec<u8>), SessionError> {
        self.pending
            .complete_by_job(job_id)
            .and_then(|(id, _)| {
                self.pending_ids.remove(&id);
                self.replayable_ids.remove(&id);
                self.capabilities.remove(&id);
                self.payloads
                    .remove(&id)
                    .map(|payload| (id, payload))
                    .ok_or(sc_transport::CorrelationError::UnknownRequest(id))
            })
            .map_err(|_| SessionError::Pending(PendingFailure::Disconnected))
    }

    /// Cancels a request by its local ID and securely discards its retained payload.
    pub fn cancel(&mut self, request_id: RequestId) -> Result<(), SessionError> {
        self.pending
            .remove(request_id)
            .map_err(|_| SessionError::Pending(PendingFailure::Disconnected))?;
        self.pending_ids.remove(&request_id);
        self.replayable_ids.remove(&request_id);
        self.capabilities.remove(&request_id);
        if let Some(mut payload) = self.payloads.remove(&request_id) {
            overwrite_bytes(&mut payload);
        }
        Ok(())
    }
    pub fn disconnect(&mut self) -> Vec<(RequestId, PendingFailure)> {
        let mut failed = Vec::new();
        let ids: Vec<_> = self.pending_ids.iter().copied().collect();
        for id in ids {
            if self.replayable_ids.contains(&id) {
                let _ = self.pending.bind_job(id, JobId::NONE);
            } else if self.pending.remove(id).is_ok() {
                self.pending_ids.remove(&id);
                self.replayable_ids.remove(&id);
                self.capabilities.remove(&id);
                if let Some(mut payload) = self.payloads.remove(&id) {
                    overwrite_bytes(&mut payload);
                }
                failed.push((id, PendingFailure::ReconnectNotReplayable));
            }
        }
        if self.state != ConnectionState::Closed {
            self.state = if matches!(
                self.state,
                ConnectionState::Connected
                    | ConnectionState::Authenticating
                    | ConnectionState::Authenticated
            ) {
                ConnectionState::Reconnecting
            } else {
                ConnectionState::Disconnected
            };
        }
        failed
    }

    /// Returns replayable requests retained after a disconnect, in stable request order.
    pub fn replayable_requests(&self) -> Vec<OutboundRequest> {
        self.replayable_ids
            .iter()
            .filter_map(|request_id| {
                self.pending.key(*request_id).ok().and_then(|_| {
                    self.payloads
                        .get(request_id)
                        .cloned()
                        .map(|payload| OutboundRequest {
                            request_id: *request_id,
                            capability: self.capabilities.get(request_id).cloned().flatten(),
                            payload,
                            replayable: true,
                        })
                })
            })
            .collect()
    }

    pub fn close(&mut self) -> Vec<(RequestId, PendingFailure)> {
        let ids: Vec<_> = self.pending_ids.iter().copied().collect();
        let mut out = Vec::new();
        for id in ids {
            if self.pending.remove(id).is_ok() {
                self.pending_ids.remove(&id);
                self.replayable_ids.remove(&id);
                self.capabilities.remove(&id);
                if let Some(mut payload) = self.payloads.remove(&id) {
                    overwrite_bytes(&mut payload);
                }
                out.push((id, PendingFailure::Closed));
            }
        }
        self.pending_ids.clear();
        self.replayable_ids.clear();
        self.payloads.clear();
        self.capabilities.clear();
        self.state = ConnectionState::Closed;
        out
    }

    /// Revokes host-held credentials when requested and closes this session. The core does not
    /// retain the account or token; switching accounts therefore requires a fresh session.
    pub fn logout<S: CredentialStore>(
        &mut self,
        store: &mut S,
        account: &str,
        revoke: bool,
    ) -> Result<SessionEvent, SessionError> {
        let revocation_failed = revoke && store.revoke(account).is_err();
        self.close();
        if revocation_failed {
            return Err(SessionError::LogoutCredentialRevocationFailed {
                local_session_closed: true,
            });
        }
        Ok(SessionEvent::LoggedOut { revoked: revoke })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Clone)]
    struct TestClock(std::rc::Rc<std::cell::Cell<Duration>>);
    impl Clock for TestClock {
        fn now(&self) -> Duration {
            self.0.get()
        }
    }
    #[test]
    fn transitions_and_heartbeat_are_deterministic() {
        let clock = TestClock(std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO)));
        let mut s = Session::new(
            clock.clone(),
            HeartbeatPolicy {
                interval: Duration::from_secs(5),
                timeout: Duration::from_secs(10),
            },
            ReconnectPolicy::default(),
            10,
            2,
        );
        assert_eq!(
            s.transition(ConnectionState::Connecting).unwrap(),
            SessionEvent::StateChanged(ConnectionState::Connecting)
        );
        assert_eq!(s.heartbeat(), HeartbeatDecision::Idle);
        clock.0.set(Duration::from_secs(5));
        assert_eq!(s.heartbeat(), HeartbeatDecision::Send);
        clock.0.set(Duration::from_secs(10));
        assert_eq!(s.heartbeat(), HeartbeatDecision::TimedOut);
    }
    #[test]
    fn policy_is_bounded_and_jittered() {
        let p = ReconnectPolicy {
            initial: Duration::from_millis(10),
            maximum: Duration::from_millis(25),
            max_attempts: 3,
            jitter_fraction: 10,
        };
        assert_eq!(p.delay(1, 0), Some(Duration::from_millis(10)));
        assert_eq!(p.delay(2, 50), Some(Duration::from_millis(21)));
        assert_eq!(p.delay(4, 0), None);
    }
    #[test]
    fn secret_debug_is_redacted() {
        let token = RefreshToken::new(b"secret".to_vec());
        assert!(!format!("{token:?}").contains("secret"));
        assert_eq!(format!("{token}"), "[REDACTED]");

        let challenge = AuthenticationChallenge::Qr {
            challenge_id: "challenge-1".into(),
            uri: SecretText::new("https://auth.invalid/secret"),
        };
        let event = SessionEvent::AuthenticationChallenge(challenge.clone());
        assert!(!format!("{challenge:?}").contains("auth.invalid"));
        assert!(!format!("{event:?}").contains("auth.invalid"));
    }
    #[test]
    fn secret_backing_bytes_are_overwritten() {
        let mut bytes = b"secret".to_vec();
        overwrite_bytes(&mut bytes);
        assert_eq!(bytes, vec![0; 6]);
    }
    #[test]
    fn bounded_pending_and_disconnect_policy() {
        let clock = TestClock(std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO)));
        let mut s = Session::new(
            clock,
            HeartbeatPolicy {
                interval: Duration::from_secs(1),
                timeout: Duration::from_secs(2),
            },
            ReconnectPolicy::default(),
            2,
            1,
        );
        s.transition(ConnectionState::Connecting).unwrap();
        s.transition(ConnectionState::Connected).unwrap();
        let id = s.register(vec![1], false).unwrap();
        assert_eq!(
            s.register(vec![1], true),
            Err(SessionError::TooManyPending { limit: 1 })
        );
        assert_eq!(
            s.disconnect(),
            vec![(id, PendingFailure::ReconnectNotReplayable)]
        );
        assert!(s.payloads.is_empty());
        assert!(s.pending_ids.is_empty());
        assert_eq!(s.state(), ConnectionState::Reconnecting);
        assert_eq!(
            s.register(vec![1], false),
            Err(SessionError::NotConnected {
                state: ConnectionState::Reconnecting
            })
        );
    }

    #[test]
    fn transition_to_closed_drains_pending_and_is_terminal() {
        let mut s = test_session();
        s.transition(ConnectionState::Connecting).unwrap();
        s.transition(ConnectionState::Connected).unwrap();
        s.register(vec![115, 101, 99, 114, 101, 116], true).unwrap();

        s.transition(ConnectionState::Closed).unwrap();

        assert_eq!(s.state(), ConnectionState::Closed);
        assert!(s.pending.is_empty());
        assert!(s.pending_ids.is_empty());
        assert!(s.replayable_ids.is_empty());
        assert!(s.payloads.is_empty());
        assert_eq!(s.register(vec![1], false), Err(SessionError::Closed));
        assert!(matches!(
            s.transition(ConnectionState::Connecting),
            Err(SessionError::InvalidTransition {
                from: ConnectionState::Closed,
                to: ConnectionState::Connecting
            })
        ));
    }

    #[test]
    fn register_requires_an_active_connection_state() {
        let mut s = test_session();
        assert_eq!(
            s.register(vec![1], false),
            Err(SessionError::NotConnected {
                state: ConnectionState::Disconnected
            })
        );
        s.transition(ConnectionState::Connecting).unwrap();
        assert_eq!(
            s.register(vec![1], false),
            Err(SessionError::NotConnected {
                state: ConnectionState::Connecting
            })
        );
    }

    #[test]
    fn debug_reports_payload_metadata_without_payload_content() {
        let mut s = test_session();
        s.transition(ConnectionState::Connecting).unwrap();
        s.transition(ConnectionState::Connected).unwrap();
        let request = OutboundRequest {
            request_id: RequestId::new(7),
            capability: Some(ServiceCapability("synthetic.secret".into())),
            payload: b"raw-secret-payload".to_vec(),
            replayable: false,
        };
        s.register(request.payload.clone(), false).unwrap();

        assert!(!format!("{request:?}").contains("raw-secret-payload"));
        let session_debug = format!("{s:?}");
        assert!(!session_debug.contains("raw-secret-payload"));
        assert!(session_debug.contains("pending_payload_bytes: 18"));
    }

    #[test]
    fn reconnect_replay_retains_capability_and_completion_cleans_metadata() {
        let mut session = test_session();
        session.transition(ConnectionState::Connecting).unwrap();
        session.transition(ConnectionState::Connected).unwrap();
        let capability = ServiceCapability("synthetic.content.lookup".into());
        let request_id = session
            .register_request(b"request-body".to_vec(), Some(capability.clone()), true)
            .unwrap();
        session.bind_job(request_id, JobId::new(77)).unwrap();
        assert_eq!(
            session.disconnect(),
            Vec::<(RequestId, PendingFailure)>::new()
        );
        assert_eq!(session.state(), ConnectionState::Reconnecting);
        assert_eq!(
            session.replayable_requests(),
            vec![OutboundRequest {
                request_id,
                capability: Some(capability),
                payload: b"request-body".to_vec(),
                replayable: true,
            }]
        );

        session.transition(ConnectionState::Connecting).unwrap();
        session.transition(ConnectionState::Connected).unwrap();
        session.bind_job(request_id, JobId::new(78)).unwrap();
        assert_eq!(
            session.complete(JobId::new(78)).unwrap(),
            (request_id, b"request-body".to_vec())
        );
        assert!(session.replayable_requests().is_empty());
        assert!(session.capabilities.is_empty());
    }

    struct FailingStore;

    impl CredentialStore for FailingStore {
        type Error = &'static str;

        fn load_refresh_token(
            &mut self,
            _account: &str,
        ) -> Result<Option<RefreshToken>, Self::Error> {
            Ok(None)
        }

        fn save_refresh_token(
            &mut self,
            _account: &str,
            _token: RefreshToken,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn revoke(&mut self, _account: &str) -> Result<(), Self::Error> {
            Err("synthetic failure")
        }
    }

    #[test]
    fn logout_closes_locally_when_credential_revocation_fails() {
        let mut s = test_session();
        s.transition(ConnectionState::Connecting).unwrap();
        s.transition(ConnectionState::Connected).unwrap();
        s.register(vec![1], true).unwrap();

        assert_eq!(
            s.logout(&mut FailingStore, "account", true),
            Err(SessionError::LogoutCredentialRevocationFailed {
                local_session_closed: true
            })
        );
        assert_eq!(s.state(), ConnectionState::Closed);
        assert!(s.pending.is_empty());
        assert!(s.payloads.is_empty());
    }

    fn test_session() -> Session<TestClock> {
        Session::new(
            TestClock(std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO))),
            HeartbeatPolicy {
                interval: Duration::from_secs(1),
                timeout: Duration::from_secs(2),
            },
            ReconnectPolicy::default(),
            64,
            4,
        )
    }
}

#[cfg(test)]
mod cause_tests {
    use super::AuthenticationFailureCause;

    #[test]
    fn a_route_failure_is_a_transport_cause_and_a_remote_result_is_not() {
        // A route failure means the carrier never reached a CM, so nothing was judged about the credential and
        // the host must be told it may try again; a remote result is the service's own answer about it.
        assert!(AuthenticationFailureCause::CmRoute.is_transport());
        assert!(AuthenticationFailureCause::RemoteClosed.is_transport());
        assert!(!AuthenticationFailureCause::RemoteResult.is_transport());
        assert!(!AuthenticationFailureCause::Protocol.is_transport());
    }
}
