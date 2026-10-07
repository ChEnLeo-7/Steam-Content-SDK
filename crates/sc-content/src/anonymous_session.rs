use crate::{
    BoxFuture, ChallengeResponse, LoginRequest, ReconnectOutcome, SessionCapability,
    SessionCapabilityDescriptor, SessionCapabilityReport, SessionProvider,
};
use sc_protocol::{
    AsyncCmChannel, AsyncCmClient, AsyncCmClientError, AsyncCmDiscoveryError, CmClientConfig,
    CmDiscovery, DiscoveryConnectPolicy,
};
use sc_runtime::{EventBus, EventBusError, EventReceiver};
use sc_session::{ConnectionState, ServiceCapability, SessionError, SessionEvent};
use std::fmt;
use std::sync::RwLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Debug)]
pub enum AnonymousSessionProviderError {
    Client(AsyncCmClientError),
    EventBus,
}

impl fmt::Display for AnonymousSessionProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Client(error) => error.fmt(formatter),
            Self::EventBus => {
                formatter.write_str("anonymous session event bus configuration failed")
            }
        }
    }
}

impl std::error::Error for AnonymousSessionProviderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Client(error) => Some(error),
            Self::EventBus => None,
        }
    }
}

/// Rust-owned anonymous CM session composition.
///
/// This is the first application-service provider that owns the typed CM client and candidate
/// policy rather than asking Kotlin or Node to assemble protocol internals. Account authentication
/// remains explicitly unavailable until its reviewed schemas and credential flow are implemented.
pub struct AnonymousSessionProvider<C: AsyncCmChannel> {
    client: AsyncMutex<AsyncCmClient<C>>,
    discovery: AsyncMutex<CmDiscovery>,
    connect_policy: DiscoveryConnectPolicy,
    protocol_version: u32,
    started_at: Instant,
    state: RwLock<ConnectionState>,
    events: EventBus<SessionEvent>,
    operation: AsyncMutex<()>,
}

impl<C: AsyncCmChannel> AnonymousSessionProvider<C> {
    pub fn new(
        channel: C,
        client_config: CmClientConfig,
        discovery: CmDiscovery,
        connect_policy: DiscoveryConnectPolicy,
        protocol_version: u32,
        event_capacity: usize,
    ) -> Result<Self, AnonymousSessionProviderError> {
        if protocol_version == 0 {
            return Err(AnonymousSessionProviderError::Client(
                AsyncCmClientError::InvalidConfig,
            ));
        }
        let client = AsyncCmClient::new(channel, client_config)
            .map_err(AnonymousSessionProviderError::Client)?;
        let events =
            EventBus::new(event_capacity).map_err(|_| AnonymousSessionProviderError::EventBus)?;
        Ok(Self {
            client: AsyncMutex::new(client),
            discovery: AsyncMutex::new(discovery),
            connect_policy,
            protocol_version,
            started_at: Instant::now(),
            state: RwLock::new(ConnectionState::Disconnected),
            events,
            operation: AsyncMutex::new(()),
        })
    }

    fn transition(&self, state: ConnectionState) {
        *self
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
        let _ = self.events.publish(SessionEvent::StateChanged(state));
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

    fn map_client_error(error: AsyncCmClientError) -> SessionError {
        match error {
            AsyncCmClientError::Link(_)
            | AsyncCmClientError::HeartbeatTimedOut
            | AsyncCmClientError::ClientLoggedOff { .. }
            | AsyncCmClientError::ServiceMethodTimeout { .. } => SessionError::TransportFailure,
            _ => SessionError::AdapterFailure,
        }
    }

    /// Re-establishes the physical CM connection and repeats the anonymous logon.
    ///
    /// The method abandons every pending request first and reports how they were classified. It never
    /// re-sends a request: per-message idempotency is a caller decision, so the caller re-issues the
    /// operations it marked safe.
    pub async fn reconnect(&self) -> Result<ReconnectOutcome, SessionError> {
        let _operation = self.operation.lock().await;
        let mut client = self.client.lock().await;
        let disposition = client.abandon_pending();
        client.close();
        self.transition(ConnectionState::Disconnected);
        self.transition(ConnectionState::Connecting);

        self.discovery.lock().await.reset_health();
        let replayable_requests = disposition.replayable.len();
        let abandoned_requests = disposition.other_pending;
        let reconnect = async {
            let mut discovery = self.discovery.lock().await;
            if let Err(error) = client
                .connect_with_discovery_at(
                    &mut discovery,
                    self.connect_policy,
                    self.started_at.elapsed(),
                )
                .await
            {
                drop(discovery);
                self.transition(ConnectionState::Disconnected);
                return Err(Self::map_connect_error(error));
            }
            drop(discovery);
            self.complete_anonymous_logon(&mut client).await
        }
        .await;
        if let Err(cause) = reconnect {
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

    /// Sends `ClientHello` and completes the anonymous logon on a connected client.
    async fn complete_anonymous_logon(
        &self,
        client: &mut AsyncCmClient<C>,
    ) -> Result<(), SessionError> {
        self.transition(ConnectionState::Connected);
        self.transition(ConnectionState::Authenticating);
        if let Err(error) = client.send_client_hello(self.protocol_version).await {
            client.close();
            self.transition(ConnectionState::Disconnected);
            return Err(Self::map_client_error(error));
        }
        match client.anonymous_logon(self.protocol_version).await {
            Ok(result) if result.is_success() => {
                if let Some(seconds) = result.heartbeat_seconds.filter(|value| *value > 0) {
                    let interval = Duration::from_secs(u64::try_from(seconds).unwrap_or(30));
                    let timeout = interval.checked_mul(3).unwrap_or(Duration::MAX);
                    client
                        .set_heartbeat_policy(sc_protocol::AsyncHeartbeatPolicy {
                            interval,
                            timeout,
                        })
                        .map_err(Self::map_client_error)?;
                }
                self.transition(ConnectionState::Authenticated);
                Ok(())
            }
            Ok(_) => {
                client.close();
                self.transition(ConnectionState::Disconnected);
                Err(SessionError::AdapterFailure)
            }
            Err(error) => {
                client.close();
                self.transition(ConnectionState::Disconnected);
                Err(Self::map_client_error(error))
            }
        }
    }
}

impl<C: AsyncCmChannel + 'static> SessionProvider for AnonymousSessionProvider<C> {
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
                    available: true,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::AccountLogin,
                    available: false,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::ChallengeResponse,
                    available: false,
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
                    available: false,
                },
                SessionCapabilityDescriptor {
                    capability: SessionCapability::Maintenance,
                    available: false,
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

    /// Reports state and protocol counters without blocking the live session.
    ///
    /// A non-blocking read keeps a metrics call from perturbing or serializing protocol work. If the
    /// client is busy, the state is still reported with `counters: None`.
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
            if !matches!(request, LoginRequest::Anonymous) {
                return Err(SessionError::UnsupportedSchema {
                    capability: ServiceCapability("account_login".to_owned()),
                });
            }
            let _operation = self.operation.lock().await;
            if matches!(self.state(), ConnectionState::Authenticated) {
                return Ok(());
            }

            self.transition(ConnectionState::Connecting);
            let mut client = self.client.lock().await;
            let mut discovery = self.discovery.lock().await;
            if let Err(error) = client
                .connect_with_discovery_at(
                    &mut discovery,
                    self.connect_policy,
                    self.started_at.elapsed(),
                )
                .await
            {
                self.transition(ConnectionState::Disconnected);
                return Err(Self::map_connect_error(error));
            }
            drop(discovery);
            self.complete_anonymous_logon(&mut client).await
        })
    }

    fn reconnect<'a>(&'a self) -> BoxFuture<'a, Result<ReconnectOutcome, SessionError>> {
        Box::pin(async move { AnonymousSessionProvider::reconnect(self).await })
    }

    fn respond_to_challenge<'a>(
        &'a self,
        _response: ChallengeResponse,
    ) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async {
            Err(SessionError::UnsupportedSchema {
                capability: ServiceCapability("authentication_challenge".to_owned()),
            })
        })
    }

    fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
        Box::pin(async move {
            let _operation = self.operation.lock().await;
            let mut client = self.client.lock().await;
            let result = client.shutdown().await;
            client.close();
            self.transition(ConnectionState::Disconnected);
            let _ = self
                .events
                .publish(SessionEvent::LoggedOut { revoked: false });
            result.map_err(Self::map_client_error)
        })
    }
}

impl<C: AsyncCmChannel> fmt::Debug for AnonymousSessionProvider<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = *self
            .state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        formatter
            .debug_struct("AnonymousSessionProvider")
            .field("state", &state)
            .field("protocol_version", &self.protocol_version)
            .finish_non_exhaustive()
    }
}

impl From<EventBusError> for AnonymousSessionProviderError {
    fn from(_value: EventBusError) -> Self {
        Self::EventBus
    }
}
