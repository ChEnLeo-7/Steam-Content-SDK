//! Session bootstrap: the SDK builds CM discovery and the transport, the host supplies only its own inputs.
//!
//! A host that had to assemble a discovery plan, a TLS configuration, and a channel before it could ask for a
//! session would own Steam protocol wiring, which ADR 0020 forbids. This module is the composition root for
//! the session family: the host passes a trust bundle, a transport preference, and bounded timeouts, and gets
//! back an engine whose session provider is ready. Nothing here touches credentials, and no failure message
//! carries a host name, URL, or certificate byte.

use std::time::Duration;

use rustls::pki_types::CertificateDer;
use rustls::RootCertStore;
use sc_protocol::{
    fetch_cm_directory, AsyncCmChannel, AsyncCmDirectoryConfig, AsyncHeartbeatPolicy,
    AsyncSteam3TcpChannel, AsyncTcpChannelConfig, AsyncTlsTcpChannelConfig, AsyncWssChannel,
    AsyncWssChannelConfig, CmClientConfig, CmDirectoryLimits, CmDiscovery, CmEndpoint, CmTransport,
    DiscoveryCandidate, DiscoveryConnectPolicy, ProxyEndpoint, Steam3ChannelConfig,
    TcpEnvelopeLimits,
};
use sc_types::{ErrorCode, SdkError};

use crate::{AccountSessionConfig, ContentEngineOptions, ContentError};

/// Steam client protocol version used when the host does not state one.
pub const DEFAULT_PROTOCOL_VERSION: u32 = 65_581;

/// Transport a host prefers for its CM connection.
///
/// Steam's TCP transport is plaintext framing whose payload is encrypted by the Steam3 protocol exchange,
/// not TLS; the trust bundle therefore secures the directory fetch and the WebSocket transport rather than
/// the TCP connection itself. That distinction is what the first live reading of this module found.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SessionTransport {
    /// Steam3 protocol encryption over TCP, the transport a Steam client uses by default.
    #[default]
    Steam3,
    /// TLS inside a WebSocket upgrade, for networks that only pass HTTP.
    WebSocket,
}

impl SessionTransport {
    const fn discovery_transport(self) -> CmTransport {
        match self {
            Self::Steam3 => CmTransport::Tcp,
            Self::WebSocket => CmTransport::WebSocket,
        }
    }
}

/// Why a host-supplied bootstrap could not produce a channel.
///
/// The variants are stable and carry no host data, so a binding can map them to its own error type without
/// parsing text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionBootstrapFailure {
    /// No trust root was supplied.
    EmptyTrustRoots,
    /// The trust bundle is not a usable PEM certificate bundle.
    InvalidTrustRoots,
    /// CM discovery did not return an endpoint set that can be used.
    DiscoveryFailed,
    /// A host-supplied CM candidate is not a usable endpoint.
    InvalidCandidate,
    /// A host-supplied proxy is not a usable endpoint.
    InvalidProxy,
    /// The transport could not be configured for the chosen transport.
    ChannelFailed,
}

impl SessionBootstrapFailure {
    /// A redacted, stable reason string safe to surface in diagnostics.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::EmptyTrustRoots => "session bootstrap requires at least one trust root",
            Self::InvalidTrustRoots => "session bootstrap trust roots are not a usable PEM bundle",
            Self::DiscoveryFailed => "CM discovery did not return a usable endpoint set",
            Self::InvalidCandidate => "a session bootstrap candidate is not a usable endpoint",
            Self::InvalidProxy => "the session bootstrap proxy is not a usable endpoint",
            Self::ChannelFailed => "the CM channel could not be configured",
        }
    }

    /// The error code a binding should report for this failure.
    pub const fn error_code(self) -> ErrorCode {
        match self {
            Self::EmptyTrustRoots
            | Self::InvalidTrustRoots
            | Self::InvalidCandidate
            | Self::InvalidProxy => ErrorCode::InvalidInput,
            Self::DiscoveryFailed | Self::ChannelFailed => ErrorCode::NetworkTimeout,
        }
    }
}

/// Host-owned inputs for a session the SDK builds itself.
#[derive(Clone, Debug)]
pub struct SessionBootstrap {
    /// Preferred CM transport.
    pub transport: SessionTransport,
    /// PEM certificate bundle the host trusts. Required; there is no permissive fallback.
    pub trust_roots_pem: Vec<u8>,
    /// Steam client protocol version reported in the client hello and logon.
    pub protocol_version: u32,
    /// How many discovered candidates one connect pass may try.
    pub connect_attempts: u32,
    /// Overall deadline for one connect pass.
    pub connect_timeout: Duration,
    /// TLS handshake deadline.
    pub handshake_timeout: Duration,
    /// Per-read deadline for an established channel.
    pub read_timeout: Duration,
    /// Per-write deadline for an established channel.
    pub write_timeout: Duration,
    /// Host-chosen heartbeat policy, when the host does not accept the value Steam suggests.
    pub heartbeat: Option<AsyncHeartbeatPolicy>,
    /// Explicit CM endpoints as `(host, port)`.
    ///
    /// When non-empty, discovery is skipped entirely and these endpoints are the whole candidate set. A host
    /// that already knows the route - an Android transport bridge, a fixed gateway, a test rig - can therefore
    /// run without any directory request, which is the only way to work on a network where the directory host
    /// is blocked.
    pub candidates: Vec<(String, u16)>,
    /// Host-supplied HTTP proxy for the CM transport, when the network only passes one.
    ///
    /// The SDK never reads proxy environment variables and never guesses an endpoint. Only the TLS and
    /// WebSocket transports use it: a `CONNECT` names the CM authority, and TLS still runs end to end to the
    /// origin, so certificate verification and the WebSocket upgrade inside it are unchanged.
    pub cm_proxy: Option<ProxyEndpoint>,
}

impl Default for SessionBootstrap {
    fn default() -> Self {
        Self {
            transport: SessionTransport::Steam3,
            trust_roots_pem: Vec::new(),
            protocol_version: DEFAULT_PROTOCOL_VERSION,
            connect_attempts: 3,
            connect_timeout: Duration::from_secs(10),
            handshake_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(90),
            write_timeout: Duration::from_secs(30),
            heartbeat: None,
            candidates: Vec::new(),
            cm_proxy: None,
        }
    }
}

/// A channel and discovery plan the engine can be constructed with.
pub struct PreparedSession {
    channel: Box<dyn AsyncCmChannel>,
    discovery: CmDiscovery,
    client_config: CmClientConfig,
    connect_policy: DiscoveryConnectPolicy,
    protocol_version: u32,
    heartbeat: Option<AsyncHeartbeatPolicy>,
    /// Test-only vote probe uses the exact directory trust, proxy, and timeout policy.
    #[cfg(any(feature = "vote-http-probe", feature = "community-web-session-probe"))]
    vote_probe_tls: Option<AsyncTlsTcpChannelConfig>,
}

impl SessionBootstrap {
    /// Fetches the CM directory, builds the chosen transport, and returns what the engine needs.
    ///
    /// This performs a bounded HTTPS request and is meant to be called off a host UI thread. It never
    /// installs a permissive verifier, follows a redirect, or falls back to plaintext.
    pub async fn prepare(self) -> Result<PreparedSession, SessionBootstrapFailure> {
        if self.trust_roots_pem.is_empty() {
            return Err(SessionBootstrapFailure::EmptyTrustRoots);
        }
        let tcp = AsyncTcpChannelConfig {
            connect_timeout: self.connect_timeout,
            read_timeout: self.read_timeout,
            write_timeout: self.write_timeout,
            max_address_candidates: 16,
        };
        let mut roots = RootCertStore::empty();
        for certificate in sc_cdn::pem_certificates(&self.trust_roots_pem)
            .map_err(|_| SessionBootstrapFailure::InvalidTrustRoots)?
        {
            // A trust bundle is a set. A platform store can carry entries the TLS stack cannot parse -
            // Android's system store does - and a platform loads such a store by skipping them. Skipping can
            // only remove trust, never add it, so this stays fail-closed: the bootstrap still fails when
            // nothing in the bundle is usable.
            let _ = roots.add(CertificateDer::from(certificate));
        }
        if roots.is_empty() {
            return Err(SessionBootstrapFailure::InvalidTrustRoots);
        }
        let tls =
            AsyncTlsTcpChannelConfig::from_root_certificates(tcp, self.handshake_timeout, roots)
                .map_err(|_| SessionBootstrapFailure::InvalidTrustRoots)?;
        // The proxy applies to the directory fetch as well: a host route that exists because the origin is
        // unreachable directly is the route discovery has to use too.
        let tls = match self.cm_proxy.clone() {
            Some(proxy) => tls.with_proxy(proxy),
            None => tls,
        };
        let discovery = if self.candidates.is_empty() {
            let directory_config =
                AsyncCmDirectoryConfig::new(tls.clone(), CmDirectoryLimits::default())
                    .map_err(|_| SessionBootstrapFailure::ChannelFailed)?;
            let directory = fetch_cm_directory(0, directory_config)
                .await
                .map_err(|_| SessionBootstrapFailure::DiscoveryFailed)?;
            directory
                .into_discovery(self.transport.discovery_transport(), self.connect_attempts)
                .map_err(|_| SessionBootstrapFailure::DiscoveryFailed)?
        } else {
            // A host-supplied route replaces discovery completely; a bad entry is a caller error rather than a
            // silent fall back to the blocked directory.
            let transport = self.transport.discovery_transport();
            let mut entries = Vec::with_capacity(self.candidates.len());
            for (rank, (host, port)) in self.candidates.iter().enumerate() {
                let endpoint = CmEndpoint::new(host.clone(), *port, transport)
                    .map_err(|_| SessionBootstrapFailure::InvalidCandidate)?;
                entries.push(DiscoveryCandidate::new(
                    endpoint,
                    u32::try_from(rank).unwrap_or(u32::MAX),
                ));
            }
            CmDiscovery::new(entries, self.connect_attempts)
                .map_err(|_| SessionBootstrapFailure::InvalidCandidate)?
        };
        #[cfg(any(feature = "vote-http-probe", feature = "community-web-session-probe"))]
        let vote_probe_tls = Some(tls.clone());
        let channel: Box<dyn AsyncCmChannel> = match self.transport {
            SessionTransport::Steam3 => Box::new(
                AsyncSteam3TcpChannel::new(Steam3ChannelConfig::public(tcp))
                    .map_err(|_| SessionBootstrapFailure::ChannelFailed)?,
            ),
            SessionTransport::WebSocket => Box::new(
                AsyncWssChannel::new(
                    AsyncWssChannelConfig::new(tls, TcpEnvelopeLimits::default())
                        .map_err(|_| SessionBootstrapFailure::ChannelFailed)?,
                )
                .map_err(|_| SessionBootstrapFailure::ChannelFailed)?,
            ),
        };
        Ok(PreparedSession {
            channel,
            discovery,
            client_config: CmClientConfig {
                envelope_limits: TcpEnvelopeLimits::default(),
                ..CmClientConfig::default()
            },
            connect_policy: DiscoveryConnectPolicy {
                max_attempts: self.connect_attempts,
                overall_timeout: self.connect_timeout,
            },
            protocol_version: self.protocol_version,
            heartbeat: self.heartbeat,
            #[cfg(any(feature = "vote-http-probe", feature = "community-web-session-probe"))]
            vote_probe_tls,
        })
    }
}

impl ContentEngineOptions {
    /// Attaches an anonymous CM session built from host-owned bootstrap inputs.
    ///
    /// The SDK owns discovery, the transport, and the session provider; the host owns trust, timeouts, and
    /// scheduling. The returned options are passed to [`crate::ContentEngine::new`].
    pub async fn with_anonymous_session_from_bootstrap(
        self,
        bootstrap: SessionBootstrap,
    ) -> Result<Self, ContentError> {
        let prepared = bootstrap.prepare().await.map_err(bootstrap_error)?;
        self.with_anonymous_session(
            prepared.channel,
            prepared.client_config,
            prepared.discovery,
            prepared.connect_policy,
            prepared.protocol_version,
        )
    }

    /// Attaches an account session built from host-owned bootstrap inputs.
    ///
    /// `config` carries the construction-time account settings; its heartbeat policy is left untouched when the
    /// host set one there, and otherwise the bootstrap's policy is used.
    pub async fn with_account_session_from_bootstrap(
        self,
        bootstrap: SessionBootstrap,
        config: AccountSessionConfig,
    ) -> Result<Self, ContentError> {
        self.with_account_session_from_bootstrap_with_policy(
            bootstrap,
            config,
            crate::ContentOperationalPolicy::default(),
        )
        .await
    }

    pub(crate) async fn with_account_session_from_bootstrap_with_policy(
        self,
        bootstrap: SessionBootstrap,
        mut config: AccountSessionConfig,
        operational_policy: crate::ContentOperationalPolicy,
    ) -> Result<Self, ContentError> {
        let prepared = bootstrap.prepare().await.map_err(bootstrap_error)?;
        if config.heartbeat_policy.is_none() {
            config.heartbeat_policy = prepared.heartbeat;
        }
        self.with_account_session_with_policy(
            prepared.channel,
            prepared.client_config,
            prepared.discovery,
            prepared.connect_policy,
            config,
            operational_policy,
            #[cfg(any(feature = "vote-http-probe", feature = "community-web-session-probe"))]
            prepared.vote_probe_tls,
        )
    }
}

fn bootstrap_error(failure: SessionBootstrapFailure) -> ContentError {
    ContentError::Sdk(SdkError::new(failure.error_code(), failure.reason()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_trust_roots_fail_before_any_request() {
        let failure = SessionBootstrap::default()
            .prepare()
            .await
            .err()
            .expect("an empty trust bundle must not produce a session");
        assert_eq!(failure, SessionBootstrapFailure::EmptyTrustRoots);
        assert_eq!(failure.error_code(), ErrorCode::InvalidInput);
        assert!(
            !failure.reason().is_empty(),
            "a failure must carry a stable reason for diagnostics"
        );
    }

    #[tokio::test]
    async fn an_unusable_bundle_is_rejected_and_never_echoed() {
        let marker = b"WALLHUB-TRUST-BUNDLE-MARKER";
        let bootstrap = SessionBootstrap {
            trust_roots_pem: marker.to_vec(),
            ..SessionBootstrap::default()
        };
        let failure = bootstrap
            .prepare()
            .await
            .err()
            .expect("a non-PEM bundle must not produce a session");
        assert_eq!(failure, SessionBootstrapFailure::InvalidTrustRoots);
        assert!(
            !failure.reason().contains("WALLHUB-TRUST-BUNDLE-MARKER"),
            "a bootstrap reason must never carry host trust bytes"
        );
    }

    #[test]
    fn a_proxy_is_optional_and_its_authorization_is_never_echoed() {
        assert!(SessionBootstrap::default().cm_proxy.is_none());
        let proxy = ProxyEndpoint::new("127.0.0.1", 8080)
            .unwrap()
            .with_authorization("Basic dXNlcjpwYXNz")
            .unwrap();
        let bootstrap = SessionBootstrap {
            cm_proxy: Some(proxy),
            ..SessionBootstrap::default()
        };
        assert!(bootstrap.cm_proxy.as_ref().unwrap().has_authorization());
        let rendered = format!("{bootstrap:?}");
        assert!(
            !rendered.contains("dXNlcjpwYXNz"),
            "a bootstrap debug rendering must never carry a proxy authorization"
        );
        assert_eq!(
            SessionBootstrapFailure::InvalidProxy.error_code(),
            ErrorCode::InvalidInput
        );
        assert!(!SessionBootstrapFailure::InvalidProxy.reason().is_empty());
    }
}
