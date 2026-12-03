use super::{HttpClient, HttpError, HttpRequest, HttpResponse, TlsFailureKind};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use sc_transport::{CancellationRegistration, Header, InMemoryByteSource, Response};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, RwLock, RwLockReadGuard,
};
use std::time::{Duration, Instant};

const MAX_WIRE_HEADER_BYTES: usize = 64 * 1024;
const DEFAULT_READ_BUFFER_BYTES: usize = 16 * 1024;
/// Grows the socket buffers so the advertised receive window can cover the path's BDP.
#[cfg(unix)]
fn tune_socket(stream: &TcpStream) {
    #[cfg(unix)]
    {
        let socket = socket2::SockRef::from(stream);
        let _ = socket.set_recv_buffer_size(4 * 1024 * 1024);
        let _ = socket.set_send_buffer_size(1 * 1024 * 1024);
    }
    #[cfg(not(unix))]
    let _ = stream;
}

fn phase_log(message: &str) {
    use std::io::Write as _;
    use std::sync::{Mutex, OnceLock};
    static LOG: OnceLock<Mutex<std::fs::File>> = OnceLock::new();
    let file = LOG.get_or_init(|| {
        let path = std::env::temp_dir().join("sc_phase.log");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .or_else(|_| std::fs::OpenOptions::new().write(true).open("/dev/null"))
            .expect("a phase log sink");
        Mutex::new(file)
    });
    if let Ok(mut sink) = file.lock() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_micros())
            .unwrap_or(0);
        let _ = writeln!(sink, "{now} {message}");
    }
}

const DEFAULT_MAX_IDLE_PER_KEY: usize = 8;
const DEFAULT_MAX_IDLE_GLOBAL: usize = 32;
const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(30);

/// Fixed safety ceiling for idle connections retained for one exact transport key.
pub const MAX_HTTP_IDLE_PER_KEY: usize = 32;
/// Fixed safety ceiling for all idle connections retained by one transport pool.
pub const MAX_HTTP_IDLE_GLOBAL: usize = 256;
/// Fixed safety ceiling for how long an unused connection may remain reusable.
pub const MAX_HTTP_IDLE_TTL: Duration = Duration::from_secs(5 * 60);

/// Redacted connection-reuse counters. No authority, address, URL, or credential is retained.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TransportPoolTelemetry {
    pub created: u64,
    pub reused: u64,
    pub stale_discarded: u64,
    pub idle_evicted: u64,
    pub current_idle: u64,
}

/// Parsed, verification-enabled TLS state shared by one session content plane.
///
/// Building this value parses PEM roots and constructs rustls exactly once. Its unforgeable process-local
/// identity is used only in transport keys and is never rendered in diagnostics.
#[derive(Clone)]
pub struct SharedTlsConfig {
    client_config: Arc<ClientConfig>,
    trust_generation: u64,
}

impl fmt::Debug for SharedTlsConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SharedTlsConfig")
            .field("client_config", &"[REDACTED]")
            .field("trust_generation", &"[REDACTED]")
            .finish()
    }
}

impl SharedTlsConfig {
    pub fn from_pem_bundle(bundle: &[u8]) -> Result<Self, HttpClientConfigError> {
        let certificates = super::pem::pem_certificates(bundle)
            .map_err(|_| HttpClientConfigError::EmptyRootStore)?;
        let mut roots = RootCertStore::empty();
        for certificate in certificates {
            roots
                .add(rustls::pki_types::CertificateDer::from(certificate))
                .map_err(|_| HttpClientConfigError::InvalidTlsConfiguration)?;
        }
        Self::from_root_certificates(roots)
    }

    pub fn from_root_certificates(roots: RootCertStore) -> Result<Self, HttpClientConfigError> {
        if roots.is_empty() {
            return Err(HttpClientConfigError::EmptyRootStore);
        }
        let client_config =
            ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
                .with_safe_default_protocol_versions()
                .map_err(|_| HttpClientConfigError::InvalidTlsConfiguration)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        static NEXT_TRUST_IDENTITY: AtomicU64 = AtomicU64::new(1);
        Ok(Self {
            client_config: Arc::new(client_config),
            trust_generation: NEXT_TRUST_IDENTITY.fetch_add(1, Ordering::Relaxed),
        })
    }
}

/// Validated bounds for idle HTTP transport reuse.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HttpTransportPoolConfig {
    /// Maximum idle connections retained for one exact transport key.
    pub max_idle_per_key: usize,
    /// Maximum idle connections retained across the pool.
    pub max_idle_global: usize,
    /// Maximum time an unused connection remains reusable.
    pub idle_ttl: Duration,
}

impl Default for HttpTransportPoolConfig {
    fn default() -> Self {
        Self {
            max_idle_per_key: DEFAULT_MAX_IDLE_PER_KEY,
            max_idle_global: DEFAULT_MAX_IDLE_GLOBAL,
            idle_ttl: DEFAULT_IDLE_TTL,
        }
    }
}

impl HttpTransportPoolConfig {
    pub fn validate(self) -> Result<(), HttpClientConfigError> {
        if self.max_idle_per_key == 0
            || self.max_idle_per_key > MAX_HTTP_IDLE_PER_KEY
            || self.max_idle_global == 0
            || self.max_idle_global > MAX_HTTP_IDLE_GLOBAL
            || self.max_idle_per_key > self.max_idle_global
            || self.idle_ttl.is_zero()
            || self.idle_ttl > MAX_HTTP_IDLE_TTL
        {
            return Err(HttpClientConfigError::InvalidConfiguration);
        }
        Ok(())
    }
}

/// Session-plane transport authority. Clones share only idle TCP/TLS connections and redacted counters.
#[derive(Clone)]
pub struct HttpTransportPool {
    inner: Arc<Mutex<PoolState>>,
    config: HttpTransportPoolConfig,
}

struct PoolState {
    idle: VecDeque<IdleConnection>,
    telemetry: TransportPoolTelemetry,
}

struct IdleConnection {
    connection: Connection,
    idle_since: Instant,
}

impl Default for HttpTransportPool {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpTransportPool {
    /// Creates a pool with the shipped defaults.
    pub fn new() -> Self {
        Self::with_config(HttpTransportPoolConfig::default())
            .expect("the default HTTP transport pool configuration is valid")
    }

    /// Creates a pool after validating caller-selected bounds against fixed safety ceilings.
    pub fn with_config(config: HttpTransportPoolConfig) -> Result<Self, HttpClientConfigError> {
        config.validate()?;
        Ok(Self {
            inner: Arc::new(Mutex::new(PoolState {
                idle: VecDeque::new(),
                telemetry: TransportPoolTelemetry::default(),
            })),
            config,
        })
    }

    /// Returns the validated pool configuration.
    pub const fn config(&self) -> HttpTransportPoolConfig {
        self.config
    }

    pub fn telemetry(&self) -> TransportPoolTelemetry {
        self.inner
            .lock()
            .map(|state| state.telemetry)
            .unwrap_or_default()
    }

    /// Drops every idle socket while retaining the redacted lifetime counters.
    pub fn clear(&self) {
        if let Ok(mut state) = self.inner.lock() {
            let evicted = state.idle.len();
            state.idle.clear();
            state.telemetry.idle_evicted = state
                .telemetry
                .idle_evicted
                .saturating_add(u64::try_from(evicted).unwrap_or(u64::MAX));
            state.telemetry.current_idle = 0;
        }
    }

    fn checkout(&self, key: &ConnectionKey, now: Instant) -> Option<Connection> {
        let mut state = self.inner.lock().ok()?;
        evict_expired(&mut state, now, self.config.idle_ttl);
        let index = state
            .idle
            .iter()
            .rposition(|idle| &idle.connection.key == key)?;
        let idle = state.idle.remove(index)?;
        state.telemetry.reused = state.telemetry.reused.saturating_add(1);
        state.telemetry.current_idle = u64::try_from(state.idle.len()).unwrap_or(u64::MAX);
        Some(idle.connection)
    }

    fn created(&self) {
        if let Ok(mut state) = self.inner.lock() {
            state.telemetry.created = state.telemetry.created.saturating_add(1);
        }
    }

    fn stale(&self) {
        if let Ok(mut state) = self.inner.lock() {
            state.telemetry.stale_discarded = state.telemetry.stale_discarded.saturating_add(1);
        }
    }

    fn checkin(&self, connection: Connection, now: Instant) {
        let Ok(mut state) = self.inner.lock() else {
            return;
        };
        evict_expired(&mut state, now, self.config.idle_ttl);
        while state
            .idle
            .iter()
            .filter(|idle| idle.connection.key == connection.key)
            .count()
            >= self.config.max_idle_per_key
        {
            if let Some(index) = state
                .idle
                .iter()
                .position(|idle| idle.connection.key == connection.key)
            {
                state.idle.remove(index);
                state.telemetry.idle_evicted = state.telemetry.idle_evicted.saturating_add(1);
            }
        }
        while state.idle.len() >= self.config.max_idle_global {
            state.idle.pop_front();
            state.telemetry.idle_evicted = state.telemetry.idle_evicted.saturating_add(1);
        }
        state.idle.push_back(IdleConnection {
            connection,
            idle_since: now,
        });
        state.telemetry.current_idle = u64::try_from(state.idle.len()).unwrap_or(u64::MAX);
    }
}

fn evict_expired(state: &mut PoolState, now: Instant, idle_ttl: Duration) {
    let before = state.idle.len();
    state
        .idle
        .retain(|idle| now.saturating_duration_since(idle.idle_since) < idle_ttl);
    let evicted = before.saturating_sub(state.idle.len());
    state.telemetry.idle_evicted = state
        .telemetry
        .idle_evicted
        .saturating_add(u64::try_from(evicted).unwrap_or(u64::MAX));
    state.telemetry.current_idle = u64::try_from(state.idle.len()).unwrap_or(u64::MAX);
}

/// Shared TLS and bounded sockets for one operational session content plane.
///
/// The context owns no CDN authorization or request state. Each operation constructs its own
/// [`TlsHttpClient`] and `CdnClient`; only verified TLS configuration and idle exact-key transports cross
/// those task boundaries. Bumping the generation atomically fences checked-out sockets and immediately drops
/// idle ones, so an authenticated-account transition cannot reuse the prior generation's connection.
#[derive(Clone)]
pub struct HttpTransportContext {
    tls: SharedTlsConfig,
    pool: HttpTransportPool,
    scope: Arc<SessionScope>,
}

struct SessionScope {
    generation: AtomicU64,
    request_barrier: RwLock<()>,
}

impl fmt::Debug for HttpTransportContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HttpTransportContext")
            .field("tls", &"[REDACTED]")
            .field("pool", &"[REDACTED]")
            .field("scope", &"[REDACTED]")
            .finish()
    }
}

impl HttpTransportContext {
    /// Creates a context with the shipped idle-pool defaults.
    pub fn from_pem_bundle(bundle: &[u8]) -> Result<Self, HttpClientConfigError> {
        Self::from_pem_bundle_with_pool_config(bundle, HttpTransportPoolConfig::default())
    }

    /// Creates a context with validated caller-selected idle-pool bounds.
    pub fn from_pem_bundle_with_pool_config(
        bundle: &[u8],
        pool_config: HttpTransportPoolConfig,
    ) -> Result<Self, HttpClientConfigError> {
        pool_config.validate()?;
        static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);
        let scope = NEXT_SCOPE.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            tls: SharedTlsConfig::from_pem_bundle(bundle)?,
            pool: HttpTransportPool::with_config(pool_config)?,
            scope: Arc::new(SessionScope {
                generation: AtomicU64::new(scope),
                request_barrier: RwLock::new(()),
            }),
        })
    }

    pub fn client(
        &self,
        config: TlsHttpClientConfig,
    ) -> Result<TlsHttpClient, HttpClientConfigError> {
        self.client_for_generation(self.scope.generation.load(Ordering::Acquire), config)
    }

    pub fn client_for_generation(
        &self,
        generation: u64,
        config: TlsHttpClientConfig,
    ) -> Result<TlsHttpClient, HttpClientConfigError> {
        let mut client =
            TlsHttpClient::from_shared(self.tls.clone(), self.pool.clone(), generation, config)?;
        client.scope_guard = Some(Arc::clone(&self.scope));
        Ok(client)
    }

    /// Fences an otherwise isolated client to this session generation without attaching it to this pool.
    /// Diagnostic probes use this so their routes and headers cannot contaminate operational idle transports.
    pub fn fence_isolated_client(
        &self,
        mut client: TlsHttpClient,
        generation: u64,
    ) -> TlsHttpClient {
        client.session_scope = generation;
        client.scope_guard = Some(Arc::clone(&self.scope));
        client
    }

    pub fn telemetry(&self) -> TransportPoolTelemetry {
        self.pool.telemetry()
    }

    pub fn generation(&self) -> u64 {
        self.scope.generation.load(Ordering::Acquire)
    }

    pub fn bump_generation(&self) {
        let _transition = self
            .scope
            .request_barrier
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.scope.generation.fetch_add(1, Ordering::AcqRel);
        self.pool.clear();
    }

    /// Drops reusable idle sockets without invalidating already-authorized in-flight requests.
    pub fn clear_idle_connections(&self) {
        self.pool.clear();
    }

    #[cfg(test)]
    fn scope(&self) -> u64 {
        self.scope.generation.load(Ordering::Acquire)
    }
}

/// Configuration for the concrete, verification-enabled HTTPS client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TlsHttpClientConfig {
    /// Maximum number of resolved socket addresses attempted for one host.
    pub max_address_candidates: u32,
    /// Maximum bytes retained while parsing response headers.
    pub max_wire_header_bytes: u64,
    /// Maximum bytes read from the TLS stream in one operation.
    pub read_buffer_bytes: u32,
}

impl Default for TlsHttpClientConfig {
    fn default() -> Self {
        Self {
            max_address_candidates: 8,
            max_wire_header_bytes: MAX_WIRE_HEADER_BYTES as u64,
            read_buffer_bytes: DEFAULT_READ_BUFFER_BYTES as u32,
        }
    }
}

impl TlsHttpClientConfig {
    fn validate(self) -> Result<(), HttpClientConfigError> {
        if self.max_address_candidates == 0
            || self.max_wire_header_bytes < 4
            || self.read_buffer_bytes == 0
        {
            return Err(HttpClientConfigError::InvalidConfiguration);
        }
        Ok(())
    }
}

/// Configuration failures raised before a concrete HTTPS client is used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HttpClientConfigError {
    InvalidConfiguration,
    EmptyRootStore,
    InvalidTlsConfiguration,
}

impl fmt::Display for HttpClientConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => {
                formatter.write_str("HTTPS client configuration is invalid")
            }
            Self::EmptyRootStore => formatter.write_str("HTTPS client root store is empty"),
            Self::InvalidTlsConfiguration => {
                formatter.write_str("HTTPS TLS configuration is invalid")
            }
        }
    }
}

impl std::error::Error for HttpClientConfigError {}

/// A concrete HTTPS GET client over a session-plane bounded transport authority.
pub struct TlsHttpClient {
    config: TlsHttpClientConfig,
    tls: SharedTlsConfig,
    pool: HttpTransportPool,
    session_scope: u64,
    scope_guard: Option<Arc<SessionScope>>,
}

impl fmt::Debug for TlsHttpClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TlsHttpClient")
            .field("config", &self.config)
            .field("client_config", &"[REDACTED]")
            .field("transport_pool", &"[REDACTED]")
            .field("session_scope", &"[REDACTED]")
            .finish()
    }
}

impl TlsHttpClient {
    /// Builds a client from an operator-supplied PEM bundle of trust roots.
    ///
    /// The bundle is parsed locally and added to an explicit root store, so no system store is consulted
    /// implicitly and a caller never needs to depend on the TLS crate itself. A bundle that yields no
    /// usable certificate is refused rather than silently producing a client that trusts nothing.
    pub fn from_pem_bundle(
        bundle: &[u8],
        config: TlsHttpClientConfig,
    ) -> Result<Self, HttpClientConfigError> {
        let tls = SharedTlsConfig::from_pem_bundle(bundle)?;
        Self::from_shared(tls, HttpTransportPool::new(), 0, config)
    }

    /// Builds a client from an explicit root store. System roots are never selected implicitly.
    pub fn from_root_certificates(
        roots: RootCertStore,
        config: TlsHttpClientConfig,
    ) -> Result<Self, HttpClientConfigError> {
        let tls = SharedTlsConfig::from_root_certificates(roots)?;
        Self::from_shared(tls, HttpTransportPool::new(), 0, config)
    }

    /// Builds a task-local HTTP client over session-plane TLS and transport state.
    pub fn from_shared(
        tls: SharedTlsConfig,
        pool: HttpTransportPool,
        session_scope: u64,
        config: TlsHttpClientConfig,
    ) -> Result<Self, HttpClientConfigError> {
        config.validate()?;
        Ok(Self {
            config,
            tls,
            pool,
            session_scope,
            scope_guard: None,
        })
    }

    /// Returns only redacted pool counters.
    pub fn transport_telemetry(&self) -> TransportPoolTelemetry {
        self.pool.telemetry()
    }

    /// Returns the bounded client configuration.
    pub const fn config(&self) -> TlsHttpClientConfig {
        self.config
    }

    fn scope_is_current(&self) -> bool {
        self.scope_guard
            .as_ref()
            .is_none_or(|scope| scope.generation.load(Ordering::Acquire) == self.session_scope)
    }

    fn require_current_scope(&self) -> Result<(), HttpError> {
        self.scope_is_current()
            .then_some(())
            .ok_or(HttpError::StaleSession)
    }

    fn lock_current_scope(&self) -> Result<Option<RwLockReadGuard<'_, ()>>, HttpError> {
        let Some(scope) = &self.scope_guard else {
            return Ok(None);
        };
        let guard = scope
            .request_barrier
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if scope.generation.load(Ordering::Acquire) != self.session_scope {
            return Err(HttpError::StaleSession);
        }
        Ok(Some(guard))
    }
}

impl HttpClient for TlsHttpClient {
    type Body = InMemoryByteSource;

    fn get(&mut self, request: &HttpRequest) -> Result<HttpResponse<Self::Body>, HttpError> {
        check_cancelled(request)?;
        self.require_current_scope()?;
        let target = ParsedUrl::parse(&request.url)?;
        let request_authority = ParsedUrl::parse(&format!(
            "{}://{}/",
            if target.tls { "https" } else { "http" },
            request.request_authority
        ))?;
        // A request authority is a host only. Its scheme and port are inherited from the transport URL, so it
        // cannot smuggle a different port or protocol into DNS/TCP, CONNECT, or TLS.
        if request.request_authority.contains(':') {
            return Err(HttpError::Other);
        }
        // Only an explicitly configured endpoint is used. Discovery is the host's job: an opaque profile is
        // resolved before a request reaches this client, and this client never reads the environment.
        let proxy = match &request.proxy {
            super::ProxyPolicy::Direct => None,
            super::ProxyPolicy::Http {
                host,
                port,
                authorization,
            } => {
                if request.must_be_public {
                    return Err(HttpError::AddressPolicyRefused);
                }
                if host.is_empty() || *port == 0 {
                    return Err(HttpError::ProxyFailure);
                }
                Some((
                    super::ProxyScheme::Http,
                    host.clone(),
                    *port,
                    authorization.clone(),
                ))
            }
            super::ProxyPolicy::Endpoint {
                scheme,
                host,
                port,
                authorization,
            } => {
                // The proxy, not this client, resolves and connects to the target. Claiming PublicOnly here
                // would silently waive the target-address check, so the caller must explicitly select Any.
                if request.must_be_public {
                    return Err(HttpError::AddressPolicyRefused);
                }
                if host.is_empty() || *port == 0 {
                    return Err(HttpError::ProxyFailure);
                }
                if *scheme == super::ProxyScheme::Socks5 && authorization.is_some() {
                    return Err(HttpError::ProxyFailure);
                }
                Some((*scheme, host.clone(), *port, authorization.clone()))
            }
            super::ProxyPolicy::System | super::ProxyPolicy::Profile(_) => {
                return Err(HttpError::ProxyFailure)
            }
        };
        let started = Instant::now();
        let total_deadline = deadline(started, request.deadlines.total)?;
        let connect_deadline = deadline(started, request.deadlines.connect)?.min(total_deadline);
        let (connect_host, connect_port) = match &proxy {
            Some((_, host, port, _)) => (host.as_str(), *port),
            None => (target.host.as_str(), target.port),
        };
        // An address override names the target, never the proxy.
        let address_override = proxy
            .is_none()
            .then_some(request.address_override)
            .flatten();
        let proxy_scheme = proxy.as_ref().map(|(scheme, _, _, _)| *scheme);
        let key = ConnectionKey::new_with_authority(
            connect_host,
            connect_port,
            &request_authority.host,
            &target,
            proxy_scheme,
            address_override,
            self.tls.trust_generation,
            self.session_scope,
            request.must_be_public,
        );
        // Every explicit proxy route establishes a tunnel first. Keeping the origin-form request inside that
        // tunnel prevents proxy-only headers from ever sharing an origin request and preserves one route model
        // for HTTP and HTTPS targets.
        let target_form = TargetForm::Origin;
        let proxy_authorization = proxy
            .as_ref()
            .and_then(|(_, _, _, authorization)| authorization.as_ref());
        let wire_request = build_request(&target, request, target_form, proxy_authorization)?;
        let headers_deadline = deadline(started, request.deadlines.headers)?.min(total_deadline);
        let max_wire_header_bytes = self.config.max_wire_header_bytes;
        let read_buffer_bytes = self.config.read_buffer_bytes;
        // A connection may be kept alive only when this request did not ask for `Connection: close`; a
        // default request still sends it, so reuse is exactly the diagnostic shape that omits it.
        let reusable = request.omit_connection_close;

        if let Some(mut connection) = self.pool.checkout(&key, Instant::now()) {
            let cancellation_registration = request
                .cancellation
                .as_ref()
                .map(|cancellation| {
                    let socket = connection
                        .socket
                        .try_clone()
                        .map_err(|_| HttpError::Other)?;
                    Ok::<_, HttpError>(cancellation.register_cancel_hook(move || {
                        let _ = socket.shutdown(Shutdown::Both);
                    }))
                })
                .transpose()?;
            let scope_request = self.lock_current_scope()?;
            let exchange = exchange_connection(
                &mut connection,
                &wire_request,
                scope_request,
                request,
                started,
                total_deadline,
                headers_deadline,
                max_wire_header_bytes,
                read_buffer_bytes,
            );
            drop(cancellation_registration);
            match exchange {
                Ok((response, keep_alive)) => {
                    if !self.scope_is_current() {
                        return Err(HttpError::StaleSession);
                    }
                    if keep_alive
                        && reusable
                        && !request
                            .cancellation
                            .as_ref()
                            .is_some_and(super::HttpCancellation::is_cancelled)
                    {
                        self.pool.checkin(connection, Instant::now());
                    }
                    return Ok(response);
                }
                Err(HttpError::Cancelled) => return Err(HttpError::Cancelled),
                // An idle peer can close without a local read. Discard that ambiguous socket and retry this
                // idempotent GET once, under the original absolute deadline.
                Err(_) => self.pool.stale(),
            }
        }

        // A stale pooled exchange may have overlapped an account-generation transition. Recheck before the
        // fresh fallback so the previous generation cannot transmit its authorization on a newly opened socket.
        self.require_current_scope()?;
        let (mut connection, cancellation_registration) = connect_connection(
            &self.tls.client_config,
            key,
            connect_host,
            connect_port,
            connect_deadline,
            headers_deadline,
            total_deadline,
            self.config.max_address_candidates,
            request,
            &target.host,
            &target,
            proxy_scheme,
            proxy_authorization,
            address_override,
        )?;
        self.pool.created();
        let scope_request = self.lock_current_scope()?;
        let exchange = exchange_connection(
            &mut connection,
            &wire_request,
            scope_request,
            request,
            started,
            total_deadline,
            headers_deadline,
            max_wire_header_bytes,
            read_buffer_bytes,
        );
        drop(cancellation_registration);
        match exchange {
            Ok((response, keep_alive)) => {
                if !self.scope_is_current() {
                    return Err(HttpError::StaleSession);
                }
                if keep_alive
                    && reusable
                    && !request
                        .cancellation
                        .as_ref()
                        .is_some_and(super::HttpCancellation::is_cancelled)
                {
                    self.pool.checkin(connection, Instant::now());
                }
                Ok(response)
            }
            // Any failure after bytes may have crossed the wire leaves framing ambiguous; dropping `connection`
            // is the only safe per-request cancellation/error behavior.
            Err(error) => Err(error),
        }
    }
}

/// The authority one reusable connection was opened to.
///
/// The proxy endpoint and the target are both part of the key: a connection to a proxy is reusable only
/// for the same target through that same proxy, and a direct connection is reusable only for the host and
/// port it was opened to. A diagnostic address override is part of the key too, so a socket opened to one
/// pinned address is never reused for a request pinned to another.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ConnectionKey {
    connect_host: String,
    connect_port: u16,
    transport_host: String,
    request_authority: String,
    target_port: u16,
    proxy_scheme: Option<super::ProxyScheme>,
    tls: bool,
    address_override: Option<IpAddr>,
    trust_generation: u64,
    session_scope: u64,
    must_be_public: bool,
}

impl ConnectionKey {
    #[cfg(test)]
    fn new(
        connect_host: &str,
        connect_port: u16,
        target: &ParsedUrl,
        address_override: Option<IpAddr>,
        trust_generation: u64,
        session_scope: u64,
        must_be_public: bool,
    ) -> Self {
        Self::new_with_authority(
            connect_host,
            connect_port,
            &target.host,
            target,
            None,
            address_override,
            trust_generation,
            session_scope,
            must_be_public,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_authority(
        connect_host: &str,
        connect_port: u16,
        request_authority: &str,
        target: &ParsedUrl,
        proxy_scheme: Option<super::ProxyScheme>,
        address_override: Option<IpAddr>,
        trust_generation: u64,
        session_scope: u64,
        must_be_public: bool,
    ) -> Self {
        Self {
            connect_host: connect_host.to_ascii_lowercase(),
            connect_port,
            transport_host: target.host.to_ascii_lowercase(),
            request_authority: request_authority.to_ascii_lowercase(),
            target_port: target.port,
            proxy_scheme,
            tls: target.tls,
            address_override,
            trust_generation,
            session_scope,
            must_be_public,
        }
    }
}

/// One open socket and the transport layered on it.
struct Connection {
    key: ConnectionKey,
    /// A second handle to the same socket, used to apply per-phase read and write timeouts. `SO_RCVTIMEO`
    /// is a property of the socket, so setting it through this handle governs the transport stream too.
    socket: TcpStream,
    transport: Transport,
}

enum RouteStream {
    Tcp(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for RouteStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buffer),
            Self::Tls(stream) => stream.read(buffer),
        }
    }
}

impl Write for RouteStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buffer),
            Self::Tls(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

enum Transport {
    Plain(RouteStream),
    Tls(Box<StreamOwned<ClientConnection, RouteStream>>),
}

const CONNECT_CANCELLATION_POLL: Duration = Duration::from_millis(10);

fn connect_is_in_progress(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(unix)]
    {
        return error.raw_os_error() == Some(libc::EINPROGRESS);
    }
    #[cfg(windows)]
    {
        // WSAEWOULDBLOCK, WSAEINPROGRESS, and WSAEALREADY.
        return matches!(error.raw_os_error(), Some(10035..=10037));
    }
    #[allow(unreachable_code)]
    false
}

fn connect_socket_cancellable(
    address: SocketAddr,
    deadline: Instant,
    request: &HttpRequest,
) -> Result<TcpStream, HttpError> {
    check_cancelled(request)?;
    let socket = Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    )
    .map_err(|_| HttpError::ConnectFailure)?;
    socket
        .set_nonblocking(true)
        .map_err(|_| HttpError::ConnectFailure)?;
    match socket.connect(&SockAddr::from(address)) {
        Ok(()) => {}
        Err(error) if connect_is_in_progress(&error) => {
            wait_for_connect_completion(request, deadline, || {
                if let Some(error) = socket.take_error()? {
                    return Err(error);
                }
                Ok(socket.peer_addr().is_ok())
            })?;
        }
        Err(_) => return Err(HttpError::ConnectFailure),
    }
    check_cancelled(request)?;
    socket
        .set_nonblocking(false)
        .map_err(|_| HttpError::ConnectFailure)?;
    Ok(socket.into())
}

fn wait_for_connect_completion(
    request: &HttpRequest,
    deadline: Instant,
    mut connected: impl FnMut() -> io::Result<bool>,
) -> Result<(), HttpError> {
    loop {
        check_cancelled(request)?;
        if connected().map_err(|_| HttpError::ConnectFailure)? {
            return Ok(());
        }
        let Some(remaining_budget) = remaining(deadline) else {
            return Err(HttpError::ConnectTimeout);
        };
        std::thread::sleep(remaining_budget.min(CONNECT_CANCELLATION_POLL));
    }
}

/// Opens one fresh connection to the request's transport host, optionally through a proxy tunnel, and drives
/// the TLS handshake against the separately validated request authority when the target scheme calls for it.
///
/// Everything up to a usable transport - the proxy's tunnel answer and the TLS handshake - runs under
/// `establish_deadline`, the request's own connect-and-headers budget. It is deliberately not the body-derived
/// total: that total is the response-size ceiling divided by a throughput floor, which for a manifest request
/// is minutes, and it is exactly the budget a proxy that accepts the socket and then says nothing would spend
/// inside the resolution phase. Every read after the transport is up re-applies its own phase deadline.
#[allow(clippy::too_many_arguments)]
fn connect_connection(
    client_config: &Arc<ClientConfig>,
    key: ConnectionKey,
    connect_host: &str,
    connect_port: u16,
    connect_deadline: Instant,
    establish_deadline: Instant,
    total_deadline: Instant,
    max_address_candidates: u32,
    request: &HttpRequest,
    transport_host: &str,
    target: &ParsedUrl,
    proxy_scheme: Option<super::ProxyScheme>,
    proxy_authorization: Option<&super::Secret>,
    address_override: Option<IpAddr>,
) -> Result<(Connection, Option<CancellationRegistration>), HttpError> {
    check_cancelled(request)?;
    let addresses = resolved_addresses(
        connect_host,
        connect_port,
        max_address_candidates,
        request.prefer_ipv4,
        address_override,
        request.must_be_public && proxy_scheme.is_none(),
    )?;
    let establishment_deadline = connect_deadline.max(establish_deadline).min(total_deadline);
    let mut last_error = HttpError::ConnectFailure;
    for (index, address) in addresses.iter().copied().enumerate() {
        check_cancelled(request)?;
        let Some(remaining_budget) = remaining(establishment_deadline) else {
            return Err(HttpError::ConnectTimeout);
        };
        // Give every remaining address a share of the one absolute establishment budget. A timed-out
        // address therefore cannot consume the whole request and hide a working address behind it.
        let remaining_candidates = addresses.len().saturating_sub(index).max(1);
        let candidate_budget = remaining_budget
            .checked_div(u32::try_from(remaining_candidates).unwrap_or(u32::MAX))
            .unwrap_or(remaining_budget);
        let candidate_deadline = Instant::now()
            .checked_add(candidate_budget)
            .unwrap_or(establishment_deadline)
            .min(establishment_deadline);
        let stream = match connect_socket_cancellable(address, candidate_deadline, request) {
            Ok(stream) => stream,
            Err(HttpError::ConnectTimeout) => {
                last_error = HttpError::ConnectTimeout;
                continue;
            }
            Err(HttpError::Cancelled) => return Err(HttpError::Cancelled),
            Err(_) => {
                last_error = HttpError::ConnectFailure;
                continue;
            }
        };
        if stream.set_nodelay(true).is_err() {
            last_error = HttpError::Other;
            continue;
        }
        let socket = match stream.try_clone() {
            Ok(socket) => socket,
            Err(_) => {
                last_error = HttpError::Other;
                continue;
            }
        };
        let cancellation_socket = match socket.try_clone() {
            Ok(socket) => socket,
            Err(_) => {
                last_error = HttpError::Other;
                continue;
            }
        };
        let cancellation_registration = request.cancellation.as_ref().map(|cancellation| {
            cancellation.register_cancel_hook(move || {
                let _ = cancellation_socket.shutdown(Shutdown::Both);
            })
        });
        check_cancelled(request)?;
        if let Err(error) = set_write_timeout(&socket, candidate_deadline) {
            last_error = error;
            continue;
        }
        if let Err(error) = set_read_timeout(
            &socket,
            candidate_deadline,
            establishment_deadline,
            HttpError::ConnectTimeout,
        ) {
            last_error = error;
            continue;
        }
        let mut route = match proxy_scheme {
            Some(super::ProxyScheme::Https) => {
                let proxy_name = ServerName::try_from(connect_host.to_owned())
                    .map_err(|_| HttpError::ProxyFailure)?;
                let proxy_connection = ClientConnection::new(Arc::clone(client_config), proxy_name)
                    .map_err(|_| HttpError::ProxyFailure)?;
                let mut proxy_tls = StreamOwned::new(proxy_connection, stream);
                let handshake = (|| {
                    while proxy_tls.conn.is_handshaking() {
                        proxy_tls
                            .conn
                            .complete_io(&mut proxy_tls.sock)
                            .map_err(|_| HttpError::ProxyFailure)?;
                    }
                    Ok::<(), HttpError>(())
                })();
                if let Err(error) = handshake {
                    check_cancelled(request)?;
                    last_error = error;
                    continue;
                }
                RouteStream::Tls(Box::new(proxy_tls))
            }
            _ => RouteStream::Tcp(stream),
        };
        let tunnel_result = match proxy_scheme {
            Some(super::ProxyScheme::Http | super::ProxyScheme::Https) => open_proxy_tunnel(
                &mut route,
                &socket,
                transport_host,
                target,
                request,
                proxy_authorization,
                candidate_deadline,
                total_deadline,
            ),
            Some(super::ProxyScheme::Socks5) => {
                open_socks5_tunnel(&mut route, transport_host, target.port, request)
            }
            None => Ok(()),
        };
        if let Err(error) = tunnel_result {
            if error == HttpError::Cancelled {
                return Err(error);
            }
            last_error = error;
            continue;
        }
        let transport = if target.tls {
            // SteamPipe may publish a routing host beside a virtual TLS/HTTP authority. CONNECT remains bound
            // to the routing host, while SNI and strict certificate verification use the approved vhost.
            let server_name = ServerName::try_from(request.request_authority.clone())
                .map_err(|_| HttpError::TlsFailure(TlsFailureKind::Other))?;
            let mut connection = ClientConnection::new(Arc::clone(client_config), server_name)
                .map_err(|error| HttpError::TlsFailure(classify_tls_error(&error)))?;
            let handshake: Result<(), HttpError> = (|| {
                while connection.is_handshaking() {
                    check_cancelled(request)?;
                    if remaining(candidate_deadline).is_none() {
                        return Err(HttpError::ConnectTimeout);
                    }
                    connection
                        .complete_io(&mut route)
                        .map_err(|error| HttpError::TlsFailure(classify_tls_io_error(&error)))?;
                }
                Ok(())
            })();
            if let Err(error) = handshake {
                check_cancelled(request)?;
                if error == HttpError::Cancelled {
                    return Err(error);
                }
                last_error = error;
                continue;
            }
            Transport::Tls(Box::new(StreamOwned::new(connection, route)))
        } else {
            Transport::Plain(route)
        };
        return Ok((
            Connection {
                key,
                socket,
                transport,
            },
            cancellation_registration,
        ));
    }
    // Preserve the layer that consumed the establishment budget. Collapsing a proxy-head or TLS
    // timeout into ConnectTimeout hides the failing stage and makes retry diagnostics misleading.
    Err(last_error)
}

/// Classifies a rustls handshake error into the reason a redacted reading needs.
///
/// A trust refusal and an alert from the peer are the two facts an operator can act on - the first is
/// often a gateway intercepting TLS with a chain this bundle's roots do not cover - and every handshake
/// failure otherwise collapses into one word that names neither. The classification reads error values
/// only; no subject, issuer, or host ever leaves this function.
fn classify_tls_error(error: &rustls::Error) -> TlsFailureKind {
    match error {
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer) => {
            TlsFailureKind::Trust
        }
        rustls::Error::AlertReceived(_) => TlsFailureKind::Alert,
        _ => TlsFailureKind::Other,
    }
}

/// Recovers the rustls error `complete_io` wrapped in an `io::Error` and classifies it.
///
/// `complete_io` places handshake errors in the I/O error's source, and a handshake that fails for a
/// trust reason is otherwise indistinguishable from a connection reset mid-handshake. An I/O failure
/// with no rustls error under it is a socket failure and stays unclassified.
fn classify_tls_io_error(error: &io::Error) -> TlsFailureKind {
    error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<rustls::Error>())
        .map_or(TlsFailureKind::Other, classify_tls_error)
}

/// Runs one prepared request over an established connection and reports whether the connection can serve
/// another request afterwards.
#[allow(clippy::too_many_arguments)]
fn exchange_connection(
    connection: &mut Connection,
    wire_request: &str,
    scope_request: Option<RwLockReadGuard<'_, ()>>,
    request: &HttpRequest,
    started: Instant,
    total_deadline: Instant,
    headers_deadline: Instant,
    max_wire_header_bytes: u64,
    read_buffer_bytes: u32,
) -> Result<(HttpResponse<InMemoryByteSource>, bool), HttpError> {
    let Connection {
        socket, transport, ..
    } = connection;
    match transport {
        Transport::Plain(stream) => exchange(
            stream,
            socket,
            wire_request,
            scope_request,
            request,
            started,
            total_deadline,
            headers_deadline,
            max_wire_header_bytes,
            read_buffer_bytes,
        ),
        Transport::Tls(stream) => exchange(
            &mut **stream,
            socket,
            wire_request,
            scope_request,
            request,
            started,
            total_deadline,
            headers_deadline,
            max_wire_header_bytes,
            read_buffer_bytes,
        ),
    }
}

/// Sends one prepared request and reads the bounded response over an established stream.
#[allow(clippy::too_many_arguments)]
fn exchange<S: Read + Write>(
    stream: &mut S,
    socket: &TcpStream,
    wire_request: &str,
    scope_request: Option<RwLockReadGuard<'_, ()>>,
    request: &HttpRequest,
    started: Instant,
    total_deadline: Instant,
    headers_deadline: Instant,
    max_wire_header_bytes: u64,
    read_buffer_bytes: u32,
) -> Result<(HttpResponse<InMemoryByteSource>, bool), HttpError> {
    // The write timeout is re-applied per request, so a reused connection is bounded by the deadline of
    // the request being sent rather than the one that originally opened the socket.
    check_cancelled(request)?;
    set_write_timeout(socket, total_deadline)?;
    stream
        .write_all(wire_request.as_bytes())
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    check_cancelled(request)?;
    stream
        .flush()
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    // The authorization has crossed the wire. A generation transition may proceed while the response is read;
    // the caller rechecks before exposing that response or returning the socket to the shared pool.
    drop(scope_request);
    let (head, initial_body) = read_headers(
        &mut *stream,
        socket,
        headers_deadline,
        total_deadline,
        max_wire_header_bytes,
        request,
    )?;
    let parsed = parse_head(&head, request.body_limits.max_headers)?;
    let body = read_body(
        &mut *stream,
        socket,
        initial_body,
        parsed.declared_length,
        parsed.chunked,
        started,
        total_deadline,
        request,
        read_buffer_bytes,
    )?;
    // A body that only the connection ending delimits leaves nothing to reuse, whatever the Connection
    // header said. Everything was read into memory above, so a content-length or chunked body is consumed.
    let delimited_by_close = !parsed.chunked && parsed.declared_length.is_none();
    let keep_alive = !parsed.connection_close && !delimited_by_close;
    let response = Response::new(
        parsed.status,
        parsed.headers,
        InMemoryByteSource::new(body),
        parsed.declared_length,
        request.body_limits,
    )
    .map_err(|_| HttpError::Other)?;
    Ok((response, keep_alive))
}

#[derive(Debug)]
struct ParsedUrl {
    host: String,
    port: u16,
    path: String,
    /// True for `https`, false for a plain HTTP URL. Some CDN nodes only answer over plain HTTP.
    tls: bool,
}

impl ParsedUrl {
    fn parse(url: &str) -> Result<Self, HttpError> {
        // Both schemes are accepted: the server record decides which one a node offers, and some nodes
        // answer the manifest only over plain HTTP.
        let (remainder, tls, default_port) = if let Some(rest) = url.strip_prefix("https://") {
            (rest, true, 443_u16)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (rest, false, 80_u16)
        } else {
            return Err(HttpError::Other);
        };
        let slash = remainder.find('/').ok_or(HttpError::Other)?;
        let authority = &remainder[..slash];
        let (host, port) = if authority.contains(':') {
            let (host, port) = authority.rsplit_once(':').ok_or(HttpError::Other)?;
            (host, port.parse::<u16>().map_err(|_| HttpError::Other)?)
        } else {
            (authority, default_port)
        };
        if host.is_empty()
            || host.contains(['/', '?', '#', '@', '[', ']'])
            || host.chars().any(|character| character.is_control())
            || host.starts_with('.')
            || host.ends_with('.')
            || host.contains("..")
            || host.split('.').any(|label| {
                label.is_empty()
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
            || port == 0
        {
            return Err(HttpError::Other);
        }
        let path = &remainder[slash..];
        if path.contains(['\r', '\n', '#']) || !path.is_ascii() {
            return Err(HttpError::Other);
        }
        Ok(Self {
            host: host.to_owned(),
            port,
            tls,
            path: path.to_owned(),
        })
    }
}

/// This client's own product token. It never impersonates another implementation's user agent.
const USER_AGENT: &str = concat!("sc-content-sdk/", env!("CARGO_PKG_VERSION"));

/// The `Host` header value for a target: the port appears only when it is not the scheme's default.
///
/// The pinned reference sends `Host: <host>` for a plain-HTTP CDN node and Valve's edge routes on that
/// exact value. Sending the `:80` suffix is a different value, and a live run was refused with 403 by
/// every node while the reference reached the same node with the same request code and a token of the
/// same length.
fn host_header_for(host: &str, port: u16, tls: bool) -> String {
    let default_port = if tls { 443 } else { 80 };
    if port == default_port {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    }
}

/// Which request-target form one request uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TargetForm {
    /// `path?query`, the form a request sent to the origin itself uses.
    Origin,
    /// `http://host[:port]/path?query`, the form an HTTP proxy routes on.
    Absolute,
}

/// Opens a tunnel through the connected proxy for a TLS target and reads its answer.
///
/// The proxy is answered its own request and its status is read before any TLS record is written, so a
/// proxy that refuses the tunnel is reported as a proxy failure rather than as a TLS failure.
///
/// The tunnel's answer is a response head, so the request's `headers` deadline is the budget it belongs to.
/// Reading it under the body-derived total made the proxy handshake the one step of a request with no phase
/// bound at all: a proxy that accepts the socket and then stays silent held a manifest request for minutes,
/// which a host renders as the same resolving stage it shows before the first content byte exists.
#[allow(clippy::too_many_arguments)]
fn open_proxy_tunnel<S: Read + Write>(
    stream: &mut S,
    socket: &TcpStream,
    transport_host: &str,
    target: &ParsedUrl,
    request: &HttpRequest,
    proxy_authorization: Option<&super::Secret>,
    headers_deadline: Instant,
    total_deadline: Instant,
) -> Result<(), HttpError> {
    // A tunnel authority always carries the port, including 443: the proxy routes the tunnel on it.
    let authority = format!("{transport_host}:{}", target.port);
    let mut connect_request = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: keep-alive\r\n"
    );
    if let Some(authorization) = proxy_authorization {
        connect_request.push_str("Proxy-Authorization: ");
        connect_request.push_str(authorization.expose());
        connect_request.push_str("\r\n");
    }
    // An authenticated application proxy may hide public SNI while preserving strict verification. CONNECT keeps
    // routing on `host`; this non-secret validated value tells that proxy which Steam virtual TLS identity the SDK
    // will verify inside the tunnel. Ordinary proxies may ignore the extension.
    connect_request.push_str("X-Steam-Content-TLS-Server-Name: ");
    connect_request.push_str(&request.request_authority);
    connect_request.push_str("\r\n");
    connect_request.push_str("\r\n");
    stream
        .write_all(connect_request.as_bytes())
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    stream
        .flush()
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    check_cancelled(request)?;
    let (head, _) = read_headers(
        stream,
        socket,
        headers_deadline,
        total_deadline,
        u64::from(request.body_limits.max_header_value_bytes),
        request,
    )?;
    let parsed = parse_head(&head, request.body_limits.max_headers)?;
    if !(200..300).contains(&parsed.status) {
        return Err(HttpError::ProxyFailure);
    }
    Ok(())
}

fn open_socks5_tunnel<S: Read + Write>(
    stream: &mut S,
    target_host: &str,
    target_port: u16,
    request: &HttpRequest,
) -> Result<(), HttpError> {
    check_cancelled(request)?;
    let host = target_host.as_bytes();
    if host.is_empty() || host.len() > u8::MAX as usize || target_port == 0 {
        return Err(HttpError::ProxyFailure);
    }
    stream
        .write_all(&[5, 1, 0])
        .map_err(|_| HttpError::ProxyFailure)?;
    stream.flush().map_err(|_| HttpError::ProxyFailure)?;
    let mut method = [0_u8; 2];
    stream
        .read_exact(&mut method)
        .map_err(|_| HttpError::ProxyFailure)?;
    if method != [5, 0] {
        return Err(HttpError::ProxyFailure);
    }
    let mut connect = Vec::with_capacity(host.len() + 7);
    connect.extend_from_slice(&[5, 1, 0, 3, host.len() as u8]);
    connect.extend_from_slice(host);
    connect.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&connect)
        .map_err(|_| HttpError::ProxyFailure)?;
    stream.flush().map_err(|_| HttpError::ProxyFailure)?;
    let mut head = [0_u8; 4];
    stream
        .read_exact(&mut head)
        .map_err(|_| HttpError::ProxyFailure)?;
    if head[0] != 5 || head[1] != 0 || head[2] != 0 {
        return Err(HttpError::ProxyFailure);
    }
    let tail = match head[3] {
        1 => 6,
        4 => 18,
        3 => {
            let mut length = [0_u8; 1];
            stream
                .read_exact(&mut length)
                .map_err(|_| HttpError::ProxyFailure)?;
            usize::from(length[0]) + 2
        }
        _ => return Err(HttpError::ProxyFailure),
    };
    let mut ignored = vec![0_u8; tail];
    stream
        .read_exact(&mut ignored)
        .map_err(|_| HttpError::ProxyFailure)?;
    Ok(())
}

fn build_request(
    target: &ParsedUrl,
    request: &HttpRequest,
    target_form: TargetForm,
    proxy_authorization: Option<&super::Secret>,
) -> Result<String, HttpError> {
    let host_header = host_header_for(&request.request_authority, target.port, target.tls);
    // The pinned reference sends a User-Agent and nothing else beyond Host, and an offline capture of
    // its bytes confirmed that: `Host` and `User-Agent` only. Edge rules that refuse a request with no
    // User-Agent answer 403, which is what every node returned to this client while the reference used
    // the same node, request code and token. This client sends its own product token, never the
    // reference's.
    let request_target = match target_form {
        TargetForm::Origin => target.path.clone(),
        TargetForm::Absolute => {
            let scheme = if target.tls { "https" } else { "http" };
            let default_port = if target.tls { 443 } else { 80 };
            if target.port == default_port {
                format!("{scheme}://{}{}", request.request_authority, target.path)
            } else {
                format!(
                    "{scheme}://{}:{}{}",
                    request.request_authority, target.port, target.path
                )
            }
        }
    };
    let mut output = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\n",
        request_target,
        host_header,
        request.user_agent_override.as_deref().unwrap_or(USER_AGENT)
    );
    if !request.omit_connection_close {
        output.push_str("Connection: close\r\n");
    }
    if target_form == TargetForm::Absolute {
        if let Some(authorization) = proxy_authorization {
            output.push_str("Proxy-Authorization: ");
            output.push_str(authorization.expose());
            output.push_str("\r\n");
        }
    }
    if let Some(authorization) = &request.authorization {
        output.push_str("Authorization: ");
        output.push_str(authorization.expose());
        output.push_str("\r\n");
    }
    if let Some(range) = request.range {
        output.push_str(&format!("Range: bytes={}-{}\r\n", range.start, range.end));
    }
    output.push_str("\r\n");
    Ok(output)
}

fn resolved_addresses(
    host: &str,
    port: u16,
    max_candidates: u32,
    prefer_ipv4: bool,
    address_override: Option<IpAddr>,
    must_be_public: bool,
) -> Result<Vec<SocketAddr>, HttpError> {
    // A diagnostic pin is the host's own input, so the public-address policy never applies to it.
    let mut addresses = match address_override {
        Some(address) => vec![SocketAddr::new(address, port)],
        None => {
            let resolved: Vec<SocketAddr> = (host, port)
                .to_socket_addrs()
                .map_err(|_| HttpError::DnsFailure)?
                .collect();
            if must_be_public {
                let allowed: Vec<SocketAddr> = resolved
                    .into_iter()
                    .filter(|address| is_public_address(address.ip()))
                    .collect();
                if allowed.is_empty() {
                    return Err(HttpError::AddressPolicyRefused);
                }
                allowed
            } else {
                resolved
            }
        }
    };
    if prefer_ipv4 {
        addresses.sort_by_key(|address| !address.is_ipv4());
    }
    addresses.truncate(usize::try_from(max_candidates).map_err(|_| HttpError::Other)?);
    if addresses.is_empty() {
        return Err(HttpError::ConnectFailure);
    }
    Ok(addresses)
}

#[cfg(test)]
fn connect_tcp(
    host: &str,
    port: u16,
    deadline: Instant,
    max_candidates: u32,
    prefer_ipv4: bool,
    address_override: Option<IpAddr>,
    must_be_public: bool,
) -> Result<TcpStream, HttpError> {
    let addresses = resolved_addresses(
        host,
        port,
        max_candidates,
        prefer_ipv4,
        address_override,
        must_be_public,
    )?;
    let mut last_error = HttpError::ConnectFailure;
    let rotate_start = {
        static ROTATE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        ROTATE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    };
    let address_count = addresses.len().max(1);
    for offset in 0..address_count {
        let index = (rotate_start + offset) % address_count;
        let address = &addresses[index];
        let Some(budget) = remaining(deadline) else {
            return Err(HttpError::ConnectTimeout);
        };
        let candidates_left = addresses.len().saturating_sub(index).max(1);
        let timeout = budget
            .checked_div(u32::try_from(candidates_left).unwrap_or(u32::MAX))
            .unwrap_or(budget);
        match TcpStream::connect_timeout(address, timeout) {
            Ok(stream) => {
                stream.set_nodelay(true).map_err(|_| HttpError::Other)?;
                #[cfg(unix)]
                tune_socket(&stream);
                return Ok(stream);
            }
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                last_error = HttpError::ConnectTimeout;
            }
            Err(_) => last_error = HttpError::ConnectFailure,
        }
    }
    Err(last_error)
}

/// Returns whether an address is globally routable unicast space a public CDN may use.
///
/// IPv4-mapped IPv6 is normalized first so `::ffff:127.0.0.1` and every other mapped special-use address
/// receive exactly the IPv4 decision. The exclusions follow the IANA special-purpose registries rather than a
/// denylist of only the most familiar local ranges.
fn is_public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_global_ipv4(address),
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or_else(|| is_global_ipv6(address), is_global_ipv4),
    }
}

fn is_global_ipv4(address: Ipv4Addr) -> bool {
    let [a, b, c, d] = address.octets();
    !(
        // "This network", private-use, shared CGNAT, loopback and link-local.
        a == 0
            || a == 10
            || (a == 100 && (64..=127).contains(&b))
            || a == 127
            || (a == 169 && b == 254)
            || (a == 172 && (16..=31).contains(&b))
            || (a == 192 && b == 168)
            // IETF protocol assignments. The two anycast service addresses are globally reachable.
            || (a == 192 && b == 0 && c == 0 && !matches!(d, 9 | 10))
            // Documentation and benchmarking networks.
            || (a == 192 && b == 0 && c == 2)
            || (a == 198 && (b == 18 || b == 19))
            || (a == 198 && b == 51 && c == 100)
            || (a == 203 && b == 0 && c == 113)
            // Multicast, reserved future-use and limited broadcast.
            || a >= 224
    )
}

fn is_global_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    !(address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        // IPv4-compatible (deprecated) and other special ::/96 values.
        || (segments[0] == 0
            && segments[1] == 0
            && segments[2] == 0
            && segments[3] == 0
            && segments[4] == 0
            && segments[5] == 0)
        // Discard-only, benchmarking and documentation prefixes.
        || (segments[0] == 0x0100 && segments[1] == 0)
        || (segments[0] == 0x2001 && segments[1] == 0x0002)
        || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        // Unique-local and link-local.
        || (segments[0] & 0xfe00) == 0xfc00
        || (segments[0] & 0xffc0) == 0xfe80)
}

fn check_cancelled(request: &HttpRequest) -> Result<(), HttpError> {
    if request
        .cancellation
        .as_ref()
        .is_some_and(super::HttpCancellation::is_cancelled)
    {
        Err(HttpError::Cancelled)
    } else {
        Ok(())
    }
}

fn deadline(start: Instant, duration: Duration) -> Result<Instant, HttpError> {
    start
        .checked_add(duration)
        .ok_or(HttpError::TotalDeadlineExceeded)
}

fn remaining(deadline: Instant) -> Option<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
}

fn set_write_timeout(stream: &TcpStream, deadline: Instant) -> Result<(), HttpError> {
    let timeout = remaining(deadline).ok_or(HttpError::TotalDeadlineExceeded)?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|_| HttpError::Other)
}

fn set_read_timeout(
    stream: &TcpStream,
    phase_deadline: Instant,
    total_deadline: Instant,
    phase_error: HttpError,
) -> Result<(), HttpError> {
    let deadline = phase_deadline.min(total_deadline);
    let timeout = remaining(deadline).ok_or_else(|| {
        if total_deadline <= phase_deadline {
            HttpError::TotalDeadlineExceeded
        } else {
            phase_error
        }
    })?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|_| HttpError::Other)
}

fn map_io_error(error: io::Error, timeout_error: HttpError) -> HttpError {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => timeout_error,
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => {
            HttpError::ConnectionReset
        }
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe => HttpError::ConnectionClosed,
        _ => HttpError::Other,
    }
}

fn read_headers(
    stream: &mut impl Read,
    socket: &TcpStream,
    headers_deadline: Instant,
    total_deadline: Instant,
    limit: u64,
    request: &HttpRequest,
) -> Result<(Vec<u8>, Vec<u8>), HttpError> {
    let mut received = Vec::new();
    let mut buffer = vec![0_u8; 1024];
    loop {
        check_cancelled(request)?;
        set_read_timeout(
            socket,
            headers_deadline,
            total_deadline,
            HttpError::HeadersTimeout,
        )?;
        let count = match stream.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                check_cancelled(request)?;
                return Err(map_io_error(
                    error,
                    if total_deadline <= headers_deadline {
                        HttpError::TotalDeadlineExceeded
                    } else {
                        HttpError::HeadersTimeout
                    },
                ));
            }
        };
        check_cancelled(request)?;
        if count == 0 {
            return Err(HttpError::ConnectionClosed);
        }
        received.extend_from_slice(&buffer[..count]);
        if let Some(index) = find_bytes(&received, b"\r\n\r\n") {
            let header_len = u64::try_from(index.checked_add(4).ok_or(HttpError::Other)?)
                .map_err(|_| HttpError::Other)?;
            if header_len > limit {
                return Err(HttpError::Other);
            }
            let body_start = index.checked_add(4).ok_or(HttpError::Other)?;
            return Ok((received[..index].to_vec(), received[body_start..].to_vec()));
        }
        let received_len = u64::try_from(received.len()).map_err(|_| HttpError::Other)?;
        if received_len > limit {
            return Err(HttpError::Other);
        }
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[derive(Debug)]
struct ParsedHead {
    status: u16,
    headers: Vec<Header>,
    declared_length: Option<u64>,
    chunked: bool,
    /// Whether the peer's response says this connection must not be reused.
    connection_close: bool,
}

fn parse_head(bytes: &[u8], max_headers: u32) -> Result<ParsedHead, HttpError> {
    let text = std::str::from_utf8(bytes).map_err(|_| HttpError::MalformedResponse("head_utf8"))?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or(HttpError::Other)?;
    let mut status_parts = status_line.split_whitespace();
    // Both HTTP/1.0 and HTTP/1.1 are accepted: the CDN is free to answer either, and rejecting one of
    // them makes a correct response look like a transport failure. The version still decides the default
    // reuse rule: HTTP/1.1 keeps a connection open unless told otherwise, HTTP/1.0 does the opposite.
    let http_1_0 = match status_parts.next() {
        Some("HTTP/1.1") => false,
        Some("HTTP/1.0") => true,
        _ => return Err(HttpError::Other),
    };
    let status = status_parts
        .next()
        .ok_or(HttpError::Other)?
        .parse::<u16>()
        .map_err(|_| HttpError::MalformedResponse("status_code"))?;
    if !(100..=599).contains(&status) {
        return Err(HttpError::MalformedResponse("status_range"));
    }
    let mut headers = Vec::new();
    let mut declared_length = None;
    let mut chunked = false;
    let mut connection_close = false;
    let mut connection_keep_alive = false;
    for line in lines {
        // The head arrives with its terminating blank line, so the empty segment ends the headers rather
        // than being a malformed one. Treating it as a header rejected every real response.
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(HttpError::MalformedResponse("header_separator"))?;
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("content-length") {
            if declared_length.is_some() {
                return Err(HttpError::Other);
            }
            declared_length = Some(value.parse::<u64>().map_err(|_| HttpError::Other)?);
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.eq_ignore_ascii_case("chunked") {
                return Err(HttpError::MalformedResponse("transfer_encoding"));
            }
            chunked = true;
        }
        if name.eq_ignore_ascii_case("connection") {
            // A Connection header is a comma-separated token list; only the two tokens that decide reuse
            // matter here.
            for token in value.split(',') {
                let token = token.trim();
                if token.eq_ignore_ascii_case("close") {
                    connection_close = true;
                }
                if token.eq_ignore_ascii_case("keep-alive") {
                    connection_keep_alive = true;
                }
            }
        }
        headers.push(Header::new(name, value).map_err(|_| HttpError::Other)?);
        if u32::try_from(headers.len()).map_err(|_| HttpError::Other)? > max_headers {
            return Err(HttpError::Other);
        }
    }
    if chunked && declared_length.is_some() {
        return Err(HttpError::Other);
    }
    Ok(ParsedHead {
        status,
        headers,
        declared_length,
        chunked,
        connection_close: connection_close || (http_1_0 && !connection_keep_alive),
    })
}

#[allow(clippy::too_many_arguments)]
fn read_body(
    stream: &mut impl Read,
    socket: &TcpStream,
    initial: Vec<u8>,
    declared_length: Option<u64>,
    chunked: bool,
    started: Instant,
    total_deadline: Instant,
    request: &HttpRequest,
    read_buffer_bytes: u32,
) -> Result<Vec<Vec<u8>>, HttpError> {
    if chunked {
        return read_chunked_body(
            stream,
            socket,
            initial,
            started,
            total_deadline,
            request,
            read_buffer_bytes,
        );
    }
    let first_byte_deadline = deadline(started, request.deadlines.first_byte)?.min(total_deadline);
    let mut body = initial;
    if !body.is_empty() {
        if let Some(progress) = request.cancellation.as_ref() {
            progress.record_received_bytes(body.len());
        }
    }
    let mut buffer = vec![0_u8; usize::try_from(read_buffer_bytes).map_err(|_| HttpError::Other)?];
    let mut first_byte_at: Option<Instant> = None;
    let limit = request.body_limits.max_body_bytes;
    if let Some(declared) = declared_length {
        if declared > limit {
            return Err(HttpError::Other);
        }
        if u64::try_from(body.len()).map_err(|_| HttpError::Other)? > declared {
            return Err(HttpError::Other);
        }
    }
    if u64::try_from(body.len()).map_err(|_| HttpError::Other)? > limit {
        return Err(HttpError::Other);
    }
    while declared_length
        .is_none_or(|length| u64::try_from(body.len()).unwrap_or(u64::MAX) < length)
    {
        check_cancelled(request)?;
        let phase_deadline = if body.is_empty() {
            first_byte_deadline
        } else {
            deadline(Instant::now(), request.deadlines.no_progress)?.min(total_deadline)
        };
        set_read_timeout(
            socket,
            phase_deadline,
            total_deadline,
            if body.is_empty() {
                HttpError::FirstByteTimeout
            } else {
                HttpError::NoProgressTimeout
            },
        )?;
        let count = stream.read(&mut buffer).map_err(|error| {
            map_io_error(
                error,
                if total_deadline <= phase_deadline {
                    HttpError::TotalDeadlineExceeded
                } else if body.is_empty() {
                    HttpError::FirstByteTimeout
                } else {
                    HttpError::NoProgressTimeout
                },
            )
        })?;
        // Cancellation may race with a blocked socket read. Re-check before accepting or accounting for bytes
        // that arrived after the caller requested cancellation; that response cannot be reused safely.
        check_cancelled(request)?;
        if count == 0 {
            if declared_length.is_some() {
                return Err(HttpError::ConnectionClosed);
            }
            break;
        }
        if first_byte_at.is_none() {
            first_byte_at = Some(Instant::now());
        }
        body.extend_from_slice(&buffer[..count]);
        if let Some(progress) = request.cancellation.as_ref() {
            progress.record_received_bytes(count);
        }
        if u64::try_from(body.len()).map_err(|_| HttpError::Other)? > limit {
            return Err(HttpError::Other);
        }
    }
    if let Some(expected) = declared_length {
        if u64::try_from(body.len()).map_err(|_| HttpError::Other)? != expected {
            return Err(HttpError::ConnectionClosed);
        }
    }
    {
        let total_us = started.elapsed().as_micros() as u64;
        let first_us = first_byte_at
            .map(|at| at.saturating_duration_since(started).as_micros() as u64)
            .unwrap_or(total_us);
        phase_log(&format!(
            "req host={} total_us={} first_byte_us={} body_us={} bytes={}",
            request.request_authority,
            total_us,
            first_us,
            total_us.saturating_sub(first_us),
            body.len()
        ));
    }
    split_body(body, request.body_limits.max_chunk_bytes)
}

fn read_chunked_body(
    stream: &mut impl Read,
    socket: &TcpStream,
    initial: Vec<u8>,
    started: Instant,
    total_deadline: Instant,
    request: &HttpRequest,
    read_buffer_bytes: u32,
) -> Result<Vec<Vec<u8>>, HttpError> {
    let mut buffer = vec![0_u8; usize::try_from(read_buffer_bytes).map_err(|_| HttpError::Other)?];
    let wire_limit = request
        .body_limits
        .max_body_bytes
        .checked_mul(2)
        .and_then(|value| value.checked_add(1024))
        .ok_or(HttpError::Other)?;
    let max_body_bytes = request.body_limits.max_body_bytes;
    let mut decoder = ChunkedDecoder::new();
    let mut received = 0_u64;
    // The head reader may already have delivered body bytes past the blank line.
    if !initial.is_empty() {
        received = u64::try_from(initial.len()).map_err(|_| HttpError::Other)?;
        if received > wire_limit {
            return Err(HttpError::Other);
        }
        let before = decoder.output.len();
        let complete = decoder.feed(&initial, max_body_bytes)?;
        if let Some(progress) = request.cancellation.as_ref() {
            progress.record_received_bytes(decoder.output.len().saturating_sub(before));
        }
        if complete {
            return split_body(decoder.into_output(), request.body_limits.max_chunk_bytes);
        }
    }
    loop {
        check_cancelled(request)?;
        let phase_deadline = if received == 0 {
            deadline(started, request.deadlines.first_byte)?.min(total_deadline)
        } else {
            deadline(Instant::now(), request.deadlines.no_progress)?.min(total_deadline)
        };
        set_read_timeout(
            socket,
            phase_deadline,
            total_deadline,
            if received == 0 {
                HttpError::FirstByteTimeout
            } else {
                HttpError::NoProgressTimeout
            },
        )?;
        let count = match stream.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                check_cancelled(request)?;
                return Err(map_io_error(
                    error,
                    if total_deadline <= phase_deadline {
                        HttpError::TotalDeadlineExceeded
                    } else if received == 0 {
                        HttpError::FirstByteTimeout
                    } else {
                        HttpError::NoProgressTimeout
                    },
                ));
            }
        };
        check_cancelled(request)?;
        if count == 0 {
            return Err(HttpError::ConnectionClosed);
        }
        received = received
            .checked_add(u64::try_from(count).map_err(|_| HttpError::Other)?)
            .ok_or(HttpError::Other)?;
        if received > wire_limit {
            return Err(HttpError::Other);
        }
        let before = decoder.output.len();
        let complete = decoder.feed(&buffer[..count], max_body_bytes)?;
        if let Some(progress) = request.cancellation.as_ref() {
            progress.record_received_bytes(decoder.output.len().saturating_sub(before));
        }
        if complete {
            return split_body(decoder.into_output(), request.body_limits.max_chunk_bytes);
        }
    }
}

/// The largest amount of undecoded chunk framing retained while waiting for more bytes.
///
/// A chunk-size line, a chunk's trailing CRLF, and a trailer block are all small; this only prevents a peer
/// that never sends a line ending from growing the pending buffer up to the larger wire limit.
const MAX_PENDING_CHUNK_FRAMING_BYTES: usize = 8 * 1024;

/// An incremental HTTP/1.1 chunked-transfer decoder.
///
/// Each read is appended to a small pending buffer and decoded forward from the previous cursor, so the
/// body is walked once instead of re-decoding the whole accumulated wire buffer on every read. The decoded
/// body is appended into one growing output, and the pending buffer holds only the current chunk's partial
/// tail. Both are bounded: the output by the response body limit and the pending framing by
/// [`MAX_PENDING_CHUNK_FRAMING_BYTES`] (chunk data itself is bounded by the caller's wire limit).
#[derive(Debug, Default)]
struct ChunkedDecoder {
    /// Received bytes not yet consumed by the framing state machine.
    buffer: Vec<u8>,
    /// Data bytes still expected for the chunk whose size line was consumed.
    remaining: usize,
    /// The decoded body accumulated so far.
    output: Vec<u8>,
    /// Whether the zero-length chunk's size line has been consumed and only its trailer remains.
    ///
    /// This has to outlive one `advance` call: once the terminating chunk's size line is read, the next
    /// bytes are a trailer, never another chunk-size line, even when they arrive in a later read.
    in_trailer: bool,
    /// Whether the terminating zero-length chunk and its trailer have been consumed.
    complete: bool,
}

impl ChunkedDecoder {
    fn new() -> Self {
        Self::default()
    }

    /// Appends wire bytes and decodes everything the framing now allows.
    ///
    /// Returns whether the terminating zero-length chunk, including its trailer, has been consumed.
    fn feed(&mut self, incoming: &[u8], max_body_bytes: u64) -> Result<bool, HttpError> {
        if !self.complete {
            self.buffer.extend_from_slice(incoming);
        }
        self.advance(max_body_bytes)?;
        Ok(self.complete)
    }

    fn into_output(self) -> Vec<u8> {
        self.output
    }

    fn advance(&mut self, max_body_bytes: u64) -> Result<(), HttpError> {
        loop {
            if self.complete {
                return Ok(());
            }
            if self.remaining > 0 {
                // The chunk's data followed by its CRLF.
                let needed = self.remaining.checked_add(2).ok_or(HttpError::Other)?;
                if self.buffer.len() < needed {
                    return Ok(());
                }
                if self.buffer.get(self.remaining..needed) != Some(b"\r\n") {
                    return Err(HttpError::Other);
                }
                let next = u64::try_from(self.output.len())
                    .map_err(|_| HttpError::Other)?
                    .checked_add(u64::try_from(self.remaining).map_err(|_| HttpError::Other)?)
                    .ok_or(HttpError::Other)?;
                if next > max_body_bytes {
                    return Err(HttpError::Other);
                }
                self.output
                    .extend_from_slice(&self.buffer[..self.remaining]);
                self.buffer.drain(..needed);
                self.remaining = 0;
                continue;
            }
            if self.in_trailer {
                return self.advance_trailer();
            }
            let Some(line_end) = find_bytes(&self.buffer, b"\r\n") else {
                if self.buffer.len() > MAX_PENDING_CHUNK_FRAMING_BYTES {
                    return Err(HttpError::Other);
                }
                return Ok(());
            };
            if line_end > MAX_PENDING_CHUNK_FRAMING_BYTES {
                return Err(HttpError::Other);
            }
            let size_text = std::str::from_utf8(&self.buffer[..line_end])
                .map_err(|_| HttpError::Other)?
                .split(';')
                .next()
                .ok_or(HttpError::Other)?;
            let size = usize::from_str_radix(size_text.trim(), 16).map_err(|_| HttpError::Other)?;
            self.buffer
                .drain(..line_end.checked_add(2).ok_or(HttpError::Other)?);
            if size == 0 {
                // The terminating chunk is followed by an optional trailer block and a blank line. The
                // state is kept on the decoder rather than handled here, because the trailer can arrive
                // in a later read and its bytes must not be parsed as another chunk-size line.
                self.in_trailer = true;
                continue;
            }
            self.remaining = size;
        }
    }

    /// Consumes the trailer after the terminating zero-length chunk: an optional block of header lines
    /// followed by the blank line, or the blank line alone.
    fn advance_trailer(&mut self) -> Result<(), HttpError> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        if self.buffer.starts_with(b"\r\n") {
            // No request is pipelined, so any bytes at or after the terminator are unsolicited; clearing
            // them keeps a reused connection's next response from starting on stale bytes.
            self.buffer.clear();
            self.complete = true;
            return Ok(());
        }
        if find_bytes(&self.buffer, b"\r\n\r\n").is_none() {
            if self.buffer.len() > MAX_PENDING_CHUNK_FRAMING_BYTES {
                return Err(HttpError::Other);
            }
            return Ok(());
        }
        self.buffer.clear();
        self.complete = true;
        Ok(())
    }
}

/// Splits one collected body into the bounded chunks a [`ByteSource`] hands out.
///
/// This is one of the two copies a response costs: the body is collected into a `Vec`, split here into owned
/// chunks, and a caller that needs one buffer copies those into it - roughly twice the body at peak, plus one
/// chunk in flight. The bounds make it deliberate rather than unbounded: a body is capped by
/// [`BodyLimits::max_body_bytes`](sc_transport::BodyLimits::max_body_bytes) (64 MiB by default) and each chunk
/// here is at most 16 KiB, which is well under a chunk fetch's own maximum. A host that raises `max_body_bytes`
/// for a large manifest should know the peak scales with it.
fn split_body(body: Vec<u8>, max_chunk_bytes: u64) -> Result<Vec<Vec<u8>>, HttpError> {
    let chunk_size =
        usize::try_from(max_chunk_bytes.min(16 * 1024)).map_err(|_| HttpError::Other)?;
    if chunk_size == 0 {
        return Err(HttpError::Other);
    }
    Ok(body
        .chunks(chunk_size)
        .map(ToOwned::to_owned)
        .collect::<VecDeque<_>>()
        .into_iter()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ByteRange, ProxyPolicy, Secret};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use sc_transport::{BodyLimits, RequestDeadlines};
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Mutex};
    use std::thread;

    const TEST_CERTIFICATE: &[u8] = &[
        0x30, 0x82, 0x01, 0x95, 0x30, 0x82, 0x01, 0x3b, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x14,
        0x0f, 0xfa, 0x38, 0x45, 0x5f, 0x32, 0x19, 0x23, 0xd6, 0xb3, 0xf2, 0xf6, 0xaf, 0xad, 0x4c,
        0xc4, 0xa7, 0x82, 0xfb, 0x07, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04,
        0x03, 0x02, 0x30, 0x14, 0x31, 0x12, 0x30, 0x10, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x09,
        0x6c, 0x6f, 0x63, 0x61, 0x6c, 0x68, 0x6f, 0x73, 0x74, 0x30, 0x20, 0x17, 0x0d, 0x32, 0x36,
        0x30, 0x39, 0x31, 0x35, 0x32, 0x33, 0x30, 0x36, 0x33, 0x33, 0x5a, 0x18, 0x0f, 0x32, 0x31,
        0x32, 0x36, 0x30, 0x38, 0x32, 0x32, 0x32, 0x33, 0x30, 0x36, 0x33, 0x33, 0x5a, 0x30, 0x14,
        0x31, 0x12, 0x30, 0x10, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x09, 0x6c, 0x6f, 0x63, 0x61,
        0x6c, 0x68, 0x6f, 0x73, 0x74, 0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce,
        0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42,
        0x00, 0x04, 0x93, 0x37, 0xf7, 0xf5, 0x94, 0x1e, 0x87, 0x72, 0x83, 0x49, 0xf0, 0x28, 0x6d,
        0xbe, 0x43, 0xc3, 0x1b, 0x5b, 0xb1, 0xfb, 0xa6, 0x84, 0x03, 0xa1, 0xbe, 0x64, 0xba, 0xd6,
        0x54, 0xb7, 0x39, 0xfb, 0x70, 0x6f, 0x6a, 0x30, 0xc2, 0xd7, 0xef, 0xd3, 0x57, 0xb0, 0xf8,
        0x7a, 0xca, 0x91, 0x1f, 0x14, 0x48, 0x33, 0x47, 0x73, 0xe5, 0x4d, 0x27, 0x87, 0xf9, 0x32,
        0x10, 0xeb, 0x6a, 0xb6, 0x30, 0xb5, 0xa3, 0x69, 0x30, 0x67, 0x30, 0x1d, 0x06, 0x03, 0x55,
        0x1d, 0x0e, 0x04, 0x16, 0x04, 0x14, 0x42, 0x97, 0xc3, 0xd6, 0x60, 0xd4, 0xf1, 0x9a, 0x20,
        0xf5, 0x9a, 0x16, 0xed, 0x1b, 0x52, 0x14, 0xce, 0xdc, 0x37, 0xe8, 0x30, 0x1f, 0x06, 0x03,
        0x55, 0x1d, 0x23, 0x04, 0x18, 0x30, 0x16, 0x80, 0x14, 0x42, 0x97, 0xc3, 0xd6, 0x60, 0xd4,
        0xf1, 0x9a, 0x20, 0xf5, 0x9a, 0x16, 0xed, 0x1b, 0x52, 0x14, 0xce, 0xdc, 0x37, 0xe8, 0x30,
        0x0f, 0x06, 0x03, 0x55, 0x1d, 0x13, 0x01, 0x01, 0xff, 0x04, 0x05, 0x30, 0x03, 0x01, 0x01,
        0xff, 0x30, 0x14, 0x06, 0x03, 0x55, 0x1d, 0x11, 0x04, 0x0d, 0x30, 0x0b, 0x82, 0x09, 0x6c,
        0x6f, 0x63, 0x61, 0x6c, 0x68, 0x6f, 0x73, 0x74, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48,
        0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x48, 0x00, 0x30, 0x45, 0x02, 0x21, 0x00, 0xb4, 0x65,
        0x37, 0xbe, 0x86, 0x46, 0x78, 0x75, 0x44, 0x28, 0xd6, 0x66, 0x78, 0x19, 0xb2, 0xdd, 0x85,
        0xf3, 0x05, 0xca, 0xb1, 0xc1, 0x1b, 0x46, 0xe4, 0x09, 0x93, 0x70, 0x28, 0x5f, 0xdf, 0xb4,
        0x02, 0x20, 0x14, 0xfe, 0xb2, 0x25, 0x87, 0x6c, 0xc3, 0xad, 0xf1, 0x2a, 0x15, 0x46, 0x53,
        0xba, 0xe0, 0xff, 0x3c, 0x98, 0xbf, 0xf8, 0x6b, 0x3b, 0x46, 0x41, 0x22, 0x7f, 0x87, 0xa2,
        0xe5, 0x6b, 0x43, 0xc2,
    ];
    const TEST_LEAF_CERTIFICATE_HEX: &str = "308201a63082014ca003020102020102300a06082a8648ce3d04030230143112301006035504030c096c6f63616c686f73743020170d3236303931353233323331375a180f32313236303832323233323331375a30143112301006035504030c096c6f63616c686f73743059301306072a8648ce3d020106082a8648ce3d03010703420004d0334960f832c3a3ef0c2a25f851c23f98816b8eeb2bd58e0294a255eebc9891a49b0bdd1f2edc2307761b6c8eecf5bd3157d800b9522b2d6503bca49b43e76ea3818c308189300c0603551d130101ff04023000300e0603551d0f0101ff04040302078030130603551d25040c300a06082b0601050507030130140603551d11040d300b82096c6f63616c686f7374301d0603551d0e041604145a31de96ccfe9eddd9b1f70a0d28b6a10b48f274301f0603551d230418301680144297c3d660d4f19a20f59a16ed1b5214cedc37e8300a06082a8648ce3d040302034800304502204fd9cc87737a605d24034328d16e91de6af9c3da617ef2f78867c3eed59626a4022100b90f7cde779cb34a23e48a333396e53c0097121218d5bc91f8339bb99d2e5e89";
    const TEST_LEAF_PRIVATE_KEY_HEX: &str = "307702010104206d10ca52fb6a92508bd898941cc1f87643465d1ca32290ebe46be55a55c8c94ca00a06082a8648ce3d030107a14403420004d0334960f832c3a3ef0c2a25f851c23f98816b8eeb2bd58e0294a255eebc9891a49b0bdd1f2edc2307761b6c8eecf5bd3157d800b9522b2d6503bca49b43e76e";

    fn decode_hex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let high = (pair[0] as char).to_digit(16).unwrap();
                let low = (pair[1] as char).to_digit(16).unwrap();
                u8::try_from((high << 4) | low).unwrap()
            })
            .collect()
    }

    fn server_config() -> Arc<rustls::ServerConfig> {
        Arc::new(
            rustls::ServerConfig::builder_with_provider(
                rustls::crypto::ring::default_provider().into(),
            )
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(decode_hex(TEST_LEAF_CERTIFICATE_HEX))],
                PrivateKeyDer::try_from(decode_hex(TEST_LEAF_PRIVATE_KEY_HEX)).unwrap(),
            )
            .unwrap(),
        )
    }

    fn request(path: String, range: Option<ByteRange>) -> HttpRequest {
        request_to("localhost", path, range)
    }

    /// The same request against an explicit host, for a test that needs one.
    fn request_to(host: &str, path: String, range: Option<ByteRange>) -> HttpRequest {
        HttpRequest {
            url: format!("https://{host}{path}"),
            request_authority: host.to_owned(),
            omit_connection_close: false,
            user_agent_override: None,
            prefer_ipv4: false,
            address_override: None,
            // A loopback fixture is the host's own endpoint, so this helper states the policy as `Any`; the
            // public-address policy has its own test with `must_be_public` set.
            must_be_public: false,
            authorization: Some(Secret::new("Bearer local-test-token").unwrap()),
            proxy: ProxyPolicy::Direct,
            trust_profile: "loopback-test".to_owned(),
            deadlines: RequestDeadlines {
                connect: Duration::from_secs(1),
                headers: Duration::from_secs(1),
                first_byte: Duration::from_secs(1),
                no_progress: Duration::from_secs(1),
                total: Duration::from_secs(3),
            },
            body_limits: BodyLimits {
                max_headers: 16,
                max_header_name_bytes: 128,
                max_header_value_bytes: 1024,
                max_body_bytes: 1024,
                max_chunk_bytes: 128,
            },
            range,
            cancellation: None,
        }
    }

    #[test]
    fn cancellation_interrupts_an_in_progress_connect_wait() {
        let cancellation = sc_transport::OperationCancellation::new();
        let mut request = request("/connect".to_owned(), None);
        request.cancellation = Some(cancellation.clone());
        let cancelling = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            cancellation.cancel();
        });
        let started = Instant::now();

        let result =
            wait_for_connect_completion(&request, Instant::now() + Duration::from_secs(2), || {
                Ok(false)
            });

        cancelling.join().unwrap();
        assert!(matches!(result, Err(HttpError::Cancelled)));
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "connect cancellation must not spend the full deadline"
        );
    }

    #[test]
    fn tls_http_client_verifies_roots_and_sends_range_authorization() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded_requests = Arc::clone(&requests);
        let server = thread::spawn(move || {
            ready_sender.send(()).unwrap();
            let (stream, _) = listener.accept().unwrap();
            let mut stream = StreamOwned::new(
                rustls::ServerConnection::new(server_config()).unwrap(),
                stream,
            );
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            recorded_requests.lock().unwrap().push(request.clone());
            let response = if request
                .windows(16)
                .any(|window| window == b"Range: bytes=0-2")
            {
                b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 0-2/3\r\nConnection: close\r\n\r\nraw".to_vec()
            } else {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n0\r\n\r\n".to_vec()
            };
            stream.write_all(&response).unwrap();
            stream.flush().unwrap();
            // Drain until the peer closes. Returning here would drop the socket immediately after the
            // write, and Windows aborts a close that leaves unread data in the receive queue with a
            // reset - the client then fails mid-body instead of reading the response it was sent.
            let mut sink = [0_u8; 64];
            loop {
                match stream.read(&mut sink) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
        ready_receiver.recv().unwrap();

        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let range = ByteRange::new(0, 2).unwrap();
        // The certificate names `localhost`, and on a dual-stack host that name resolves to `::1` first
        // while this test's listener is IPv4, so the name keeps its verification and the address is pinned
        // separately. A URL that said `127.0.0.1` would fail the certificate's name check instead.
        let mut http_request = request(format!(":{port}/chunk"), Some(range));
        http_request.address_override = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        let response = client.get(&http_request).unwrap();
        assert_eq!(response.status(), 206);
        let mut body = response.into_body();
        assert_eq!(body.read_chunk().unwrap(), Some(b"raw".to_vec()));
        assert_eq!(body.read_chunk().unwrap(), None);
        server.join().unwrap();
        let request = requests.lock().unwrap().pop().unwrap();
        assert!(request
            .windows(b"Authorization: Bearer local-test-token".len())
            .any(|window| window == b"Authorization: Bearer local-test-token"));
        assert!(request
            .windows(b"Range: bytes=0-2".len())
            .any(|window| window == b"Range: bytes=0-2"));
    }

    #[test]
    fn tls_and_http_use_request_authority_while_tcp_uses_transport_host() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (head_sender, head_receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut stream = StreamOwned::new(
                rustls::ServerConnection::new(server_config()).unwrap(),
                stream,
            );
            let mut head = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).unwrap();
                head.extend_from_slice(&buffer[..count]);
            }
            head_sender
                .send(String::from_utf8_lossy(&head).into_owned())
                .unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
            stream.flush().unwrap();
        });

        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let mut prepared = request_to("transport.example", format!(":{port}/chunk"), None);
        prepared.request_authority = "localhost".to_owned();
        prepared.address_override = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));

        assert_eq!(client.get(&prepared).unwrap().status(), 200);
        let head = head_receiver.recv().unwrap();
        server.join().unwrap();
        assert!(head.starts_with("GET /chunk HTTP/1.1\r\n"), "{head}");
        assert!(
            head.contains(&format!("Host: localhost:{port}\r\n")),
            "{head}"
        );
        // Success proves TCP used the address override for the distinct transport host while rustls verified
        // the fixture certificate against the `localhost` virtual authority also written as the HTTP Host.
    }

    #[test]
    fn cancellation_after_partial_body_discards_the_ambiguous_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (partial_sender, partial_receiver) = mpsc::channel();
        let (release_sender, release_receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut stream = StreamOwned::new(
                rustls::ServerConnection::new(server_config()).unwrap(),
                stream,
            );
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nab")
                .unwrap();
            stream.flush().unwrap();
            partial_sender.send(()).unwrap();
            release_receiver.recv().unwrap();
            let _ = stream.write_all(b"cdef");
            let _ = stream.flush();
        });

        let cancellation = super::super::HttpCancellation::new();
        let observed = cancellation.clone();
        let client = thread::spawn(move || {
            let mut roots = RootCertStore::empty();
            roots
                .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
                .unwrap();
            let mut client =
                TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
            let mut http_request = request(format!(":{port}/chunk"), None);
            http_request.address_override = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
            http_request.cancellation = Some(cancellation);
            client.get(&http_request)
        });

        partial_receiver.recv().unwrap();
        let observed_deadline = Instant::now() + Duration::from_secs(1);
        while observed.received_bytes() < 2 && Instant::now() < observed_deadline {
            thread::yield_now();
        }
        assert_eq!(observed.received_bytes(), 2);
        let cancelled_at = Instant::now();
        observed.cancel();
        assert!(matches!(client.join().unwrap(), Err(HttpError::Cancelled)));
        assert!(
            cancelled_at.elapsed() < Duration::from_millis(500),
            "socket cancellation must interrupt the blocked body read"
        );
        release_sender.send(()).unwrap();
        assert_eq!(observed.received_bytes(), 2);
        server.join().unwrap();
    }

    #[test]
    fn tls_http_client_rejects_empty_roots_and_unsupported_schemes() {
        assert_eq!(
            TlsHttpClient::from_root_certificates(RootCertStore::empty(), Default::default())
                .unwrap_err(),
            HttpClientConfigError::EmptyRootStore
        );
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let mut request = request("/chunk".to_owned(), None);
        // Plain HTTP is accepted now that a node may require it; an unsupported scheme is still refused.
        request.url = "ftp://localhost/chunk".to_owned();
        assert!(matches!(client.get(&request), Err(HttpError::Other)));
    }

    #[test]
    fn a_tls_handshake_failure_keeps_the_reason_the_peer_gave() {
        // Every handshake failure collapsed into one word, so a gateway presenting a chain these roots
        // do not cover read exactly like a connection reset mid-handshake. The classifier reads the
        // rustls error - including the one `complete_io` wraps in an I/O error - and leaves a plain
        // socket failure unclassified. Synthetic values only.
        assert_eq!(
            classify_tls_error(&rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer
            )),
            crate::TlsFailureKind::Trust
        );
        assert_eq!(
            classify_tls_error(&rustls::Error::AlertReceived(
                rustls::AlertDescription::HandshakeFailure
            )),
            crate::TlsFailureKind::Alert
        );
        // A certificate problem that is not a trust problem keeps the unclassified word, so the trust
        // word stays specific rather than covering every rejected certificate.
        assert_eq!(
            classify_tls_error(&rustls::Error::InvalidCertificate(
                rustls::CertificateError::Expired
            )),
            crate::TlsFailureKind::Other
        );
        // `complete_io` places the rustls error in the I/O error's source, and the classifier has to
        // reach it rather than report the wrapper as an unplaceable failure.
        let wrapped = io::Error::new(
            io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
        );
        assert_eq!(
            classify_tls_io_error(&wrapped),
            crate::TlsFailureKind::Trust
        );
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        assert_eq!(classify_tls_io_error(&reset), crate::TlsFailureKind::Other);
    }

    /// Feeds the given read boundaries through one decoder and returns its completeness and decoded body.
    fn feed_pieces(pieces: &[&[u8]], max_body_bytes: u64) -> Result<(bool, Vec<u8>), HttpError> {
        let mut decoder = ChunkedDecoder::new();
        let mut complete = false;
        for piece in pieces {
            complete = decoder.feed(piece, max_body_bytes)?;
        }
        Ok((complete, decoder.into_output()))
    }

    #[test]
    fn chunked_decoder_requires_complete_terminator_and_preserves_body() {
        // The same shapes as before, now through the incremental decoder: a complete terminator yields the
        // body, a truncated one yields the bytes so far but is not complete, and a bad chunk suffix is
        // refused rather than silently accepted.
        assert_eq!(
            feed_pieces(&[b"3\r\nabc\r\n0\r\n\r\n"], 16).unwrap(),
            (true, b"abc".to_vec())
        );
        assert_eq!(
            feed_pieces(&[b"3\r\nabc\r\n0\r\n"], 16).unwrap(),
            (false, b"abc".to_vec())
        );
        assert!(matches!(
            feed_pieces(&[b"3\r\nabcX\r\n0\r\n\r\n"], 16),
            Err(HttpError::Other)
        ));
    }

    #[test]
    fn the_chunked_decoder_joins_a_body_split_across_reads() {
        // A body arriving one byte at a time must decode identically to a single read, and must not be
        // reported complete before the terminating chunk's final blank line arrives.
        let wire = b"3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n";
        let mut decoder = ChunkedDecoder::new();
        for (index, byte) in wire.iter().enumerate() {
            let complete = decoder.feed(&[*byte], 16).unwrap();
            assert_eq!(
                complete,
                index + 1 == wire.len(),
                "completeness was decided at byte {index}"
            );
        }
        assert_eq!(decoder.into_output(), b"abcdef".to_vec());
    }

    #[test]
    fn the_chunked_decoder_joins_a_chunk_header_split_across_reads() {
        // A size line, its CRLF, and the following data can each land in a different read. A partial header
        // is retained and extended, not dropped or re-parsed from the start of the whole wire buffer.
        let pieces: [&[u8]; 4] = [b"a", b"\r", b"\n0123456789\r\n0\r", b"\n\r\n"];
        assert_eq!(
            feed_pieces(&pieces, 16).unwrap(),
            (true, b"0123456789".to_vec())
        );
    }

    #[test]
    fn the_chunked_decoder_consumes_a_trailer_after_the_last_chunk() {
        // The terminating chunk may carry a trailer block before the final blank line. It must be consumed
        // rather than appended to the body or left in the buffer to corrupt the next request on a reused
        // connection. Synthetic header only.
        let pieces: [&[u8]; 3] = [b"3\r\nabc\r\n0\r\nX-Test: synthetic\r\n", b"\r", b"\n"];
        assert_eq!(feed_pieces(&pieces, 16).unwrap(), (true, b"abc".to_vec()));
    }

    #[test]
    fn the_chunked_decoder_keeps_the_terminator_state_across_reads() {
        // Once the zero-length chunk's size line has been read, the decoder is in the trailer, and that
        // state has to survive a later read. Re-entering the chunk-size parser on the blank line's `\r\n`
        // read it as an empty size line and refused a well-formed body; a trailer line read the same way
        // failed as a non-hex size. Synthetic framing only.
        let pieces: [&[u8]; 3] = [b"0\r\n", b"\r", b"\n"];
        assert_eq!(feed_pieces(&pieces, 16).unwrap(), (true, Vec::new()));
        let pieces: [&[u8]; 3] = [b"0\r\nX-Test: synthetic\r\n", b"\r", b"\n"];
        assert_eq!(feed_pieces(&pieces, 16).unwrap(), (true, Vec::new()));
    }

    #[test]
    fn the_chunked_decoder_refuses_a_body_over_its_limit() {
        // The decoded body stays bounded by the response limit even when the wire framing is well formed.
        assert!(matches!(
            feed_pieces(&[b"4\r\nabcd\r\n0\r\n\r\n"], 3),
            Err(HttpError::Other)
        ));
    }

    #[test]
    fn plain_http_request_head_is_captured_exactly() {
        // Reads back the bytes this client actually writes for a plain-HTTP manifest request, so the head
        // can be compared with a captured reference head instead of being inferred from the source.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let (head_sender, head_receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            ready_sender.send(()).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            head_sender
                .send(String::from_utf8_lossy(&request).into_owned())
                .unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });
        ready_receiver.recv().unwrap();

        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let path = "/depot/11/manifest/22/5/33";
        let mut prepared = request(path.to_owned(), None);
        // The query placement takes the authorization out of the request and into the URL, so the captured
        // head is the one a live plain-HTTP manifest fetch writes.
        prepared.authorization = None;
        prepared.url = format!("http://127.0.0.1:{port}{path}?TESTTOKEN");
        prepared.request_authority = "127.0.0.1".to_owned();
        let _ = client.get(&prepared);
        let head = head_receiver.recv().unwrap();
        server.join().unwrap();
        println!("CAPTURED_HEAD_BEGIN{head}CAPTURED_HEAD_END");
        assert!(head.starts_with("GET /depot/11/manifest/22/5/33?TESTTOKEN HTTP/1.1\r\n"));
        assert!(head.contains(&format!(
            "User-Agent: sc-content-sdk/{}\r\n",
            env!("CARGO_PKG_VERSION")
        )));
    }

    /// Runs one request through a loopback proxy and returns the proxy's capture and the client's result.
    ///
    /// `must_be_public` states the address policy on the request while the proxy stays on loopback, which is
    /// the shape a host-supplied proxy has: the proxy is the host's own endpoint, not a directory answer.
    ///
    /// The accept is bounded and the capture is received with a timeout, so a client that never opens the
    /// proxy connection produces an empty capture that fails the caller's assertion instead of a hanging
    /// join - the same reason `serve_plain_requests` sets a read timeout.
    fn through_proxy(
        url: &str,
        request_authority: Option<&str>,
        proxy_reply: &[u8],
        must_be_public: bool,
        proxy_authorization: Option<Secret>,
    ) -> (String, Result<HttpResponse<InMemoryByteSource>, HttpError>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let (capture_sender, capture_receiver) = mpsc::channel();
        let reply = proxy_reply.to_vec();
        let server = thread::spawn(move || {
            ready_sender.send(()).unwrap();
            let accept_deadline = Instant::now() + Duration::from_secs(2);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(accepted) => break accepted,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        if Instant::now() >= accept_deadline {
                            let _ = capture_sender.send(String::new());
                            return;
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => {
                        let _ = capture_sender.send(String::new());
                        return;
                    }
                }
            };
            // Accepting from a nonblocking listener can leave the accepted socket nonblocking too, so the
            // head that follows is read on a blocking stream.
            stream.set_nonblocking(false).unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = capture_sender.send(String::from_utf8_lossy(&request).into_owned());
            let _ = stream.write_all(&reply);
            let _ = stream.flush();
        });
        ready_receiver.recv().unwrap();

        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let mut prepared = request(String::new(), None);
        prepared.authorization = None;
        prepared.must_be_public = must_be_public;
        prepared.url = url.to_owned();
        prepared.request_authority = request_authority
            .unwrap_or_else(|| {
                url.split_once("://")
                    .and_then(|(_, remainder)| remainder.split('/').next())
                    .and_then(|authority| authority.split(':').next())
                    .unwrap_or_default()
            })
            .to_owned();
        prepared.proxy = ProxyPolicy::Http {
            host: "127.0.0.1".to_owned(),
            port,
            authorization: proxy_authorization,
        };
        let result = client.get(&prepared);
        let captured = capture_receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_default();
        let _ = server.join();
        (captured, result)
    }

    #[test]
    fn a_plain_http_request_through_a_proxy_uses_connect() {
        let path = "/depot/11/chunk/ab";
        let (captured, result) = through_proxy(
            &format!("http://cdn.example{path}"),
            None,
            b"HTTP/1.1 200 Connection Established\r\n\r\n",
            false,
            None,
        );
        assert!(
            captured.starts_with("CONNECT cdn.example:80 HTTP/1.1\r\n"),
            "{captured}"
        );
        assert!(captured.contains("Host: cdn.example:80\r\n"), "{captured}");
        assert!(!captured.contains("Proxy-Authorization:"), "{captured}");
        assert!(result.is_err(), "the synthetic proxy closes after CONNECT");
    }

    #[test]
    fn a_socks5_proxy_receives_domain_connect_and_never_origin_authorization() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (capture_sender, capture_receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut greeting = [0_u8; 3];
            stream.read_exact(&mut greeting).unwrap();
            assert_eq!(greeting, [5, 1, 0]);
            stream.write_all(&[5, 0]).unwrap();
            let mut prefix = [0_u8; 5];
            stream.read_exact(&mut prefix).unwrap();
            assert_eq!(&prefix[..4], &[5, 1, 0, 3]);
            let mut tail = vec![0_u8; usize::from(prefix[4]) + 2];
            stream.read_exact(&mut tail).unwrap();
            capture_sender.send((prefix, tail)).unwrap();
            stream
                .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            assert!(!String::from_utf8_lossy(&request).contains("Proxy-Authorization"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
        });
        let mut client = loopback_client();
        let mut prepared = request(String::new(), None);
        prepared.url = "http://cdn.example/depot/11/chunk/ab".to_owned();
        prepared.request_authority = "cdn.example".to_owned();
        prepared.authorization = Some(Secret::new("origin-token").unwrap());
        prepared.proxy = ProxyPolicy::Endpoint {
            scheme: crate::ProxyScheme::Socks5,
            host: "127.0.0.1".to_owned(),
            port,
            authorization: None,
        };
        assert_eq!(client.get(&prepared).unwrap().status(), 200);
        let (prefix, tail) = capture_receiver.recv().unwrap();
        assert_eq!(&prefix, &[5, 1, 0, 3, 11]);
        assert_eq!(&tail[..11], b"cdn.example");
        assert_eq!(&tail[11..], &80_u16.to_be_bytes());
        server.join().unwrap();
    }

    #[test]
    fn an_explicit_proxy_cannot_silently_bypass_the_public_address_policy() {
        // An HTTP proxy resolves or connects to the target on this client's behalf, so this client cannot prove
        // that a PublicOnly target is globally routable. Refuse the incompatible policy before opening a socket;
        // callers that deliberately trust their proxy path must explicitly select AddressPolicy::Any.
        let mut client = loopback_client();
        let mut prepared = request(String::new(), None);
        prepared.url = "http://cdn.example/depot/11/chunk/ab".to_owned();
        prepared.request_authority = "cdn.example".to_owned();
        prepared.must_be_public = true;
        prepared.proxy = ProxyPolicy::Http {
            host: "127.0.0.1".to_owned(),
            port: 9,
            authorization: None,
        };

        assert_eq!(
            client.get(&prepared).unwrap_err(),
            HttpError::AddressPolicyRefused
        );
    }

    #[test]
    fn proxy_authorization_is_emitted_only_to_the_proxy() {
        let secret = Secret::new("Basic dXNlcjpwYXNz").unwrap();
        let (connect, _) = through_proxy(
            "https://cdn.example/depot/11/chunk/ab",
            None,
            b"HTTP/1.1 200 Connection Established\r\n\r\n",
            false,
            Some(secret.clone()),
        );
        assert!(connect.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
        assert!(!format!("{secret:?}").contains("dXNlcjpwYXNz"));

        let (plain_connect, result) = through_proxy(
            "http://cdn.example/depot/11/chunk/ab",
            None,
            b"HTTP/1.1 200 Connection Established\r\n\r\n",
            false,
            Some(secret),
        );
        assert!(plain_connect.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
        assert!(result.is_err(), "the synthetic proxy closes after CONNECT");
    }

    #[test]
    fn an_https_request_opens_a_tunnel_before_tls() {
        // The proxy answers the tunnel and then closes, so the handshake that follows must fail for its own
        // reason: reaching that point is what proves the CONNECT happened first.
        let (captured, result) = through_proxy(
            "https://cdn.example/depot/11/chunk/ab",
            None,
            b"HTTP/1.1 200 Connection Established\r\n\r\n",
            false,
            None,
        );
        assert!(
            captured.starts_with("CONNECT cdn.example:443 HTTP/1.1\r\n"),
            "{captured}"
        );
        assert!(captured.contains("Host: cdn.example:443\r\n"), "{captured}");
        assert!(
            !matches!(result, Err(HttpError::ProxyFailure)),
            "a completed tunnel must not be reported as a proxy failure"
        );
        assert!(result.is_err());
    }

    #[test]
    fn proxy_connect_targets_transport_host_not_request_authority() {
        let (captured, result) = through_proxy(
            "https://transport.example/depot/11/chunk/ab",
            Some("request.example"),
            b"HTTP/1.1 200 Connection Established\r\n\r\n",
            false,
            None,
        );
        assert!(
            captured.starts_with("CONNECT transport.example:443 HTTP/1.1\r\n"),
            "{captured}"
        );
        assert!(
            captured.contains("Host: transport.example:443\r\n"),
            "{captured}"
        );
        assert!(
            captured.contains("X-Steam-Content-TLS-Server-Name: request.example\r\n"),
            "{captured}"
        );
        assert!(result.is_err(), "the synthetic proxy closes before TLS");
    }

    #[test]
    fn a_proxy_that_refuses_the_tunnel_is_a_proxy_failure() {
        let (captured, result) = through_proxy(
            "https://cdn.example/depot/11/chunk/ab",
            None,
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            false,
            None,
        );
        assert!(captured.starts_with("CONNECT cdn.example:443 HTTP/1.1\r\n"));
        assert!(matches!(result, Err(HttpError::ProxyFailure)));
    }

    /// A loopback endpoint that accepts one connection and then stays silent until the caller releases it.
    ///
    /// `reply` is written only once the request head has arrived, which is how a proxy that answers the tunnel
    /// and then stops speaking is shaped; without one the endpoint never answers at all. Holding the socket
    /// until the caller has the request's result keeps a client that waits on the wrong deadline from turning
    /// a regression into a hanging join - it fails the caller's elapsed assertion instead.
    fn a_silent_endpoint(
        reply: Option<&'static [u8]>,
    ) -> (u16, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let released = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&released);
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            if let Some(reply) = reply {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                while find_bytes(&request, b"\r\n\r\n").is_none() {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => request.extend_from_slice(&buffer[..count]),
                    }
                }
                let _ = stream.write_all(reply);
                let _ = stream.flush();
            }
            while !flag.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(10));
            }
        });
        (port, released, server)
    }

    /// The request an HTTPS manifest fetch writes through the host's proxy.
    fn proxied_manifest_request(port: u16, deadlines: RequestDeadlines) -> HttpRequest {
        let mut prepared = request(String::new(), None);
        prepared.url = "https://cdn.example/depot/11/manifest/22".to_owned();
        prepared.request_authority = "cdn.example".to_owned();
        prepared.authorization = None;
        prepared.proxy = ProxyPolicy::Http {
            host: "127.0.0.1".to_owned(),
            port,
            authorization: None,
        };
        prepared.deadlines = deadlines;
        prepared
    }

    /// Phase budgets far below the total, so a test can tell which one a request actually left on.
    ///
    /// A real manifest request carries a total of minutes, because that total is the response-size ceiling
    /// divided by a throughput floor rather than anything to do with the manifest; the gap between phases is
    /// what this keeps visible.
    fn short_deadlines() -> RequestDeadlines {
        RequestDeadlines {
            connect: Duration::from_millis(200),
            headers: Duration::from_millis(300),
            first_byte: Duration::from_millis(300),
            no_progress: Duration::from_millis(300),
            total: Duration::from_secs(5),
        }
    }

    #[test]
    fn a_silent_proxy_costs_the_header_budget_not_the_body_deadline() {
        // The proxy's answer to CONNECT is a response head. Reading it under the body-derived total gave the
        // one step before any content byte no phase bound at all, and for a manifest request that total is
        // minutes: a gateway proxy that accepts the socket and never answers held the resolution phase for as
        // long as it liked. The header budget is where that wait belongs.
        let (port, released, server) = a_silent_endpoint(None);
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let prepared = proxied_manifest_request(port, short_deadlines());
        let started = Instant::now();
        let result = client.get(&prepared);
        let elapsed = started.elapsed();
        released.store(true, Ordering::Release);
        server.join().unwrap();
        assert_eq!(result.unwrap_err(), HttpError::HeadersTimeout);
        assert!(
            elapsed < Duration::from_secs(2),
            "a tunnel answer belongs to the header budget, not the total deadline: {elapsed:?}"
        );
    }

    #[test]
    fn a_proxy_that_answers_the_tunnel_and_stops_costs_the_establishment_budget() {
        // A proxy can complete the tunnel and then never speak TLS. The handshake is the last part of
        // establishment, so it is bounded by the same connect-and-headers budget rather than by the total: a
        // manifest request otherwise spends minutes here as well, with the host still showing the resolving
        // stage and no byte of content moved.
        let (port, released, server) =
            a_silent_endpoint(Some(b"HTTP/1.1 200 Connection Established\r\n\r\n"));
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let prepared = proxied_manifest_request(port, short_deadlines());
        let started = Instant::now();
        let result = client.get(&prepared);
        let elapsed = started.elapsed();
        released.store(true, Ordering::Release);
        server.join().unwrap();
        assert!(
            matches!(result, Err(HttpError::TlsFailure(_))),
            "the handshake is the step that stopped: {result:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "the handshake belongs to the establishment budget, not the total deadline: {elapsed:?}"
        );
    }

    #[test]
    fn discovery_policies_are_never_resolved_by_this_client() {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        for policy in [
            ProxyPolicy::System,
            ProxyPolicy::Profile("corp".to_owned()),
            ProxyPolicy::Http {
                host: String::new(),
                port: 0,
                authorization: None,
            },
        ] {
            let mut prepared = request(String::new(), None);
            prepared.url = "http://cdn.example/depot/11/chunk/ab".to_owned();
            prepared.request_authority = "cdn.example".to_owned();
            prepared.proxy = policy;
            assert!(matches!(
                client.get(&prepared),
                Err(HttpError::ProxyFailure)
            ));
        }
    }

    /// A loopback server that answers `request_count` request heads with `reply`.
    ///
    /// With `keep_alive` it serves every request on one accepted connection; otherwise it closes after
    /// each response and accepts again. It reports how many connections it accepted, which is what proves
    /// whether the client reused one.
    fn serve_plain_requests(
        request_count: usize,
        reply: &'static [u8],
        keep_alive: bool,
    ) -> (u16, Arc<Mutex<usize>>, thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(Mutex::new(0_usize));
        let counter = Arc::clone(&accepted);
        let server = thread::spawn(move || {
            let mut served = 0_usize;
            while served < request_count {
                let (mut stream, _) = listener.accept().unwrap();
                // A bounded read timeout turns a client that should have reused this connection but opened
                // another one into a failing test instead of a hanging join.
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                *counter.lock().unwrap() += 1;
                loop {
                    let mut pending = Vec::new();
                    let mut buffer = [0_u8; 1024];
                    while find_bytes(&pending, b"\r\n\r\n").is_none() {
                        let count = match stream.read(&mut buffer) {
                            Ok(count) => count,
                            Err(_) => return,
                        };
                        if count == 0 {
                            return;
                        }
                        pending.extend_from_slice(&buffer[..count]);
                    }
                    served += 1;
                    stream.write_all(reply).unwrap();
                    stream.flush().unwrap();
                    if !keep_alive || served >= request_count {
                        break;
                    }
                }
            }
        });
        (port, accepted, server)
    }

    fn plain_request_to(host: &str, port: u16) -> HttpRequest {
        let mut prepared = request(String::new(), None);
        prepared.url = format!("http://{host}:{port}/depot/11/chunk/ab");
        prepared.request_authority = host.to_owned();
        prepared.address_override = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        prepared.omit_connection_close = true;
        prepared
    }

    fn loopback_client() -> TlsHttpClient {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap()
    }

    #[test]
    fn a_public_address_policy_refuses_a_local_answer_without_connecting() {
        // The host-name check rejects a numeric spelling, but a *name* can still resolve into the local network
        // (a public name whose A record is 127.0.0.1 is the classic case). A request that states the public
        // policy therefore refuses the answer itself. The listener is never accepted on, and the refusal is its
        // own failure rather than a resolution failure, because the name did resolve to this address.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let mut client = loopback_client();
        let mut request = request_to(
            &format!("127.0.0.1:{port}"),
            "/depot/11/chunk/ab".to_owned(),
            None,
        );
        request.request_authority = "localhost".to_owned();
        request.must_be_public = true;

        assert_eq!(
            client.get(&request).unwrap_err(),
            HttpError::AddressPolicyRefused
        );
        assert!(
            listener.accept().is_err(),
            "a refused answer must not open a connection"
        );
    }

    #[test]
    fn an_address_policy_refusal_is_not_a_resolution_failure() {
        // The same name resolves to the same address either way, which is what separates the two failures:
        // without the policy the connection is opened, with it the answer is refused by name. Reporting the
        // refusal as `DnsFailure` said the name did not resolve, and a device reading could not tell the
        // policy's own decision from a resolution that failed.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let connect_deadline = Instant::now() + Duration::from_secs(1);

        assert_eq!(
            connect_tcp("127.0.0.1", port, connect_deadline, 8, false, None, true).unwrap_err(),
            HttpError::AddressPolicyRefused
        );
        connect_tcp("127.0.0.1", port, connect_deadline, 8, false, None, false)
            .expect("the same name must still connect when the policy is not applied");

        listener.set_nonblocking(true).unwrap();
        listener
            .accept()
            .expect("the unpoliced connection must have reached the listener");
    }

    #[test]
    fn the_public_address_policy_requires_global_unicast() {
        for address in [
            // IPv4 unspecified/current network, private, shared, loopback, link-local, documentation,
            // benchmarking, reserved, multicast and broadcast space.
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.254",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            // IPv6 unspecified, loopback, mapped non-global IPv4, documentation, unique-local,
            // link-local and multicast space.
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:100.64.0.1",
            "::ffff:198.18.0.1",
            "2001:db8::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
        ] {
            let address: IpAddr = address.parse().unwrap();
            assert!(
                !is_public_address(address),
                "{address} is not a global-unicast answer"
            );
        }
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "23.2.2.2",
            "::ffff:8.8.8.8",
            "2001:4860:4860::8888",
            "2606:4700:4700::1111",
        ] {
            let address: IpAddr = address.parse().unwrap();
            assert!(
                is_public_address(address),
                "{address} is a global-unicast answer"
            );
        }
    }

    #[test]
    fn a_keep_alive_response_leaves_the_connection_reusable() {
        // The caller reuses one client for a whole run. A response whose framing and connection header
        // allow another request must leave the socket open, so the second request is served without a new
        // TCP connection or TLS handshake.
        let (port, accepted, server) = serve_plain_requests(
            2,
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok",
            true,
        );
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let tls = SharedTlsConfig::from_root_certificates(roots).unwrap();
        let pool = HttpTransportPool::new();
        for _ in 0..2 {
            // A fresh task-local client still checks out the prior client's exact-key connection.
            let mut client =
                TlsHttpClient::from_shared(tls.clone(), pool.clone(), 11, Default::default())
                    .unwrap();
            let response = client.get(&plain_request_to("cdn.example", port)).unwrap();
            assert_eq!(response.status(), 200);
            let mut body = response.into_body();
            assert_eq!(body.read_chunk().unwrap(), Some(b"ok".to_vec()));
            assert_eq!(body.read_chunk().unwrap(), None);
        }
        server.join().unwrap();
        assert_eq!(
            *accepted.lock().unwrap(),
            1,
            "the second request must reuse the first connection"
        );
        assert_eq!(
            pool.telemetry(),
            TransportPoolTelemetry {
                created: 1,
                reused: 1,
                current_idle: 1,
                ..TransportPoolTelemetry::default()
            }
        );
    }

    #[test]
    fn a_close_response_forces_a_new_connection() {
        // A peer that closes the connection, or a request that asks for `Connection: close`, leaves nothing
        // to reuse, so the next request opens a fresh connection instead of writing into a dead socket.
        let (port, accepted, server) = serve_plain_requests(
            2,
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            false,
        );
        let mut client = loopback_client();
        for _ in 0..2 {
            let response = client.get(&plain_request_to("cdn.example", port)).unwrap();
            assert_eq!(response.status(), 200);
            let mut body = response.into_body();
            assert_eq!(body.read_chunk().unwrap(), Some(b"ok".to_vec()));
            assert_eq!(body.read_chunk().unwrap(), None);
        }
        server.join().unwrap();
        assert_eq!(
            *accepted.lock().unwrap(),
            2,
            "a connection the peer closed must not be reused"
        );
    }

    fn pooled_plain_connection(key: ConnectionKey) -> (Connection, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let socket = client.try_clone().unwrap();
        (
            Connection {
                key,
                socket,
                transport: Transport::Plain(RouteStream::Tcp(client)),
            },
            peer,
        )
    }

    #[test]
    fn transport_contexts_have_unique_generation_scopes_and_bumps_clear_idle() {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let first = HttpTransportContext {
            tls: SharedTlsConfig::from_root_certificates(roots.clone()).unwrap(),
            pool: HttpTransportPool::new(),
            scope: Arc::new(SessionScope {
                generation: AtomicU64::new(1),
                request_barrier: RwLock::new(()),
            }),
        };
        let second = HttpTransportContext {
            tls: SharedTlsConfig::from_root_certificates(roots).unwrap(),
            pool: HttpTransportPool::new(),
            scope: Arc::new(SessionScope {
                generation: AtomicU64::new(2),
                request_barrier: RwLock::new(()),
            }),
        };
        assert_ne!(first.scope(), second.scope());
        assert_ne!(
            first.tls.trust_generation, second.tls.trust_generation,
            "independently parsed trust stores must never alias in a shared pool"
        );

        let in_flight = first.client(Default::default()).unwrap();
        assert!(in_flight.scope_is_current());
        let target = ParsedUrl::parse("http://one.example/depot/11/chunk/ab").unwrap();
        let key = ConnectionKey::new(
            "one.example",
            80,
            &target,
            None,
            first.tls.trust_generation,
            first.scope(),
            false,
        );
        let (connection, _peer) = pooled_plain_connection(key);
        first.pool.checkin(connection, Instant::now());
        assert_eq!(first.telemetry().current_idle, 1);
        first.bump_generation();
        assert_eq!(first.scope(), 2);
        assert!(!in_flight.scope_is_current());
        assert_eq!(
            in_flight.require_current_scope(),
            Err(HttpError::StaleSession)
        );
        assert_eq!(first.telemetry().current_idle, 0);
    }

    #[test]
    fn a_client_from_an_old_session_generation_opens_no_connection() {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let context = HttpTransportContext {
            tls: SharedTlsConfig::from_root_certificates(roots).unwrap(),
            pool: HttpTransportPool::new(),
            scope: Arc::new(SessionScope {
                generation: AtomicU64::new(1),
                request_barrier: RwLock::new(()),
            }),
        };
        let mut client = context.client(Default::default()).unwrap();
        context.bump_generation();
        let request = request(":9/chunk".to_owned(), None);

        assert!(matches!(client.get(&request), Err(HttpError::StaleSession)));
        assert_eq!(context.telemetry().created, 0);
    }

    #[test]
    fn the_transport_pool_enforces_custom_per_key_global_and_ttl_bounds() {
        let config = HttpTransportPoolConfig {
            max_idle_per_key: 1,
            max_idle_global: 3,
            idle_ttl: Duration::from_millis(20),
        };
        let pool = HttpTransportPool::with_config(config).unwrap();
        assert_eq!(pool.config(), config);
        let first_target = ParsedUrl::parse("http://one.example/depot/11/chunk/ab").unwrap();
        let now = Instant::now();
        let mut peers = Vec::new();
        for index in 0..2_u64 {
            let key = ConnectionKey::new("one.example", 80, &first_target, None, 7, 11, false);
            let (connection, peer) = pooled_plain_connection(key);
            peers.push(peer);
            pool.checkin(connection, now + Duration::from_millis(index));
        }
        assert_eq!(pool.telemetry().current_idle, 1);
        assert_eq!(pool.telemetry().idle_evicted, 1);

        for index in 0..3_u16 {
            let host = format!("host{index}.example");
            let target = ParsedUrl::parse(&format!("http://{host}/depot/11/chunk/ab")).unwrap();
            let key = ConnectionKey::new(&host, 80, &target, None, 7, 11, false);
            let (connection, peer) = pooled_plain_connection(key);
            peers.push(peer);
            pool.checkin(
                connection,
                now + Duration::from_millis(u64::from(index) + 2),
            );
        }
        assert_eq!(pool.telemetry().current_idle, 3);
        assert!(pool.telemetry().idle_evicted >= 2);

        let missing_target = ParsedUrl::parse("http://missing.example/depot/11/chunk/ab").unwrap();
        let missing =
            ConnectionKey::new("missing.example", 80, &missing_target, None, 7, 11, false);
        assert!(pool
            .checkout(&missing, now + config.idle_ttl + Duration::from_millis(10))
            .is_none());
        assert_eq!(pool.telemetry().current_idle, 0);
        let _ = peers;
    }

    #[test]
    fn the_transport_context_accepts_custom_pool_bounds_and_rejects_invalid_ones() {
        let custom = HttpTransportPoolConfig {
            max_idle_per_key: 1,
            max_idle_global: 2,
            idle_ttl: Duration::from_millis(50),
        };
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let tls = SharedTlsConfig::from_root_certificates(roots).unwrap();
        let context = HttpTransportContext {
            tls,
            pool: HttpTransportPool::with_config(custom).unwrap(),
            scope: Arc::new(SessionScope {
                generation: AtomicU64::new(1),
                request_barrier: RwLock::new(()),
            }),
        };
        assert_eq!(context.pool.config(), custom);

        assert!(matches!(
            HttpTransportContext::from_pem_bundle_with_pool_config(
                b"not parsed because the pool config is invalid",
                HttpTransportPoolConfig {
                    max_idle_global: 0,
                    ..Default::default()
                },
            ),
            Err(HttpClientConfigError::InvalidConfiguration)
        ));
    }

    #[test]
    fn transport_pool_configuration_is_validated_at_the_public_seam() {
        assert_eq!(
            HttpTransportPoolConfig::default(),
            HttpTransportPoolConfig {
                max_idle_per_key: DEFAULT_MAX_IDLE_PER_KEY,
                max_idle_global: DEFAULT_MAX_IDLE_GLOBAL,
                idle_ttl: DEFAULT_IDLE_TTL,
            }
        );
        for config in [
            HttpTransportPoolConfig {
                max_idle_per_key: 0,
                ..Default::default()
            },
            HttpTransportPoolConfig {
                max_idle_global: 0,
                ..Default::default()
            },
            HttpTransportPoolConfig {
                idle_ttl: Duration::ZERO,
                ..Default::default()
            },
            HttpTransportPoolConfig {
                max_idle_per_key: 3,
                max_idle_global: 2,
                ..Default::default()
            },
            HttpTransportPoolConfig {
                max_idle_per_key: MAX_HTTP_IDLE_PER_KEY + 1,
                ..Default::default()
            },
            HttpTransportPoolConfig {
                max_idle_global: MAX_HTTP_IDLE_GLOBAL + 1,
                ..Default::default()
            },
            HttpTransportPoolConfig {
                idle_ttl: MAX_HTTP_IDLE_TTL + Duration::from_nanos(1),
                ..Default::default()
            },
        ] {
            assert!(matches!(
                HttpTransportPool::with_config(config),
                Err(HttpClientConfigError::InvalidConfiguration)
            ));
        }
    }

    #[test]
    fn a_connection_key_separates_every_authority_component() {
        // A cached connection is reusable only for the exact transport and HTTP identities it was opened for:
        // a different transport host, request host, port, scheme, proxy endpoint, or pinned address produces a
        // different key and forces a reconnect. Host comparison is case-insensitive.
        let target = ParsedUrl::parse("http://one.example/depot/11/chunk/ab").unwrap();
        let base = ConnectionKey::new("one.example", 80, &target, None, 7, 11, false);
        let other_host = ParsedUrl::parse("http://two.example/depot/11/chunk/ab").unwrap();
        let other_port = ParsedUrl::parse("http://one.example:8080/depot/11/chunk/ab").unwrap();
        let other_scheme = ParsedUrl::parse("https://one.example/depot/11/chunk/ab").unwrap();
        let pin = Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)));
        assert_eq!(
            base,
            ConnectionKey::new("ONE.example", 80, &target, None, 7, 11, false)
        );
        assert_ne!(
            base,
            ConnectionKey::new("one.example", 80, &other_host, None, 7, 11, false)
        );
        assert_ne!(
            base,
            ConnectionKey::new_with_authority(
                "one.example",
                80,
                "request.example",
                &target,
                None,
                None,
                7,
                11,
                false,
            )
        );
        assert_ne!(
            base,
            ConnectionKey::new("one.example", 80, &other_port, None, 7, 11, false)
        );
        assert_ne!(
            base,
            ConnectionKey::new("one.example", 80, &other_scheme, None, 7, 11, false)
        );
        assert_ne!(
            base,
            ConnectionKey::new("proxy.example", 80, &target, None, 7, 11, false)
        );
        let http_proxy = ConnectionKey::new_with_authority(
            "proxy.example",
            443,
            "one.example",
            &target,
            Some(crate::ProxyScheme::Http),
            None,
            7,
            11,
            false,
        );
        let https_proxy = ConnectionKey::new_with_authority(
            "proxy.example",
            443,
            "one.example",
            &target,
            Some(crate::ProxyScheme::Https),
            None,
            7,
            11,
            false,
        );
        assert_ne!(http_proxy, https_proxy);
        assert_ne!(
            base,
            ConnectionKey::new("one.example", 80, &target, pin, 7, 11, false)
        );
        assert_ne!(
            base,
            ConnectionKey::new("one.example", 80, &target, None, 8, 11, false)
        );
        assert_ne!(
            base,
            ConnectionKey::new("one.example", 80, &target, None, 7, 12, false)
        );
        assert_ne!(
            base,
            ConnectionKey::new("one.example", 80, &target, None, 7, 11, true)
        );
    }

    #[test]
    fn a_client_built_from_the_default_configuration_does_not_fail_as_a_proxy() {
        // `CdnConfig::default()` used to select `ProxyPolicy::System`, which this client refuses before it
        // connects, and that refusal is a failover class: a default-built client exhausted every candidate
        // as a proxy failure without opening a socket. The default now names the policy this client can
        // execute, and a non-direct policy stays an explicit caller choice.
        let (port, accepted, server) = serve_plain_requests(
            1,
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            false,
        );
        let mut client = loopback_client();
        let mut prepared = request(String::new(), None);
        prepared.url = format!("http://cdn.example:{port}/depot/11/chunk/ab");
        prepared.request_authority = "cdn.example".to_owned();
        prepared.address_override = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        prepared.proxy = crate::CdnConfig::default().proxy;
        let result = client.get(&prepared);
        if result.is_err() {
            // Unblock a server that never saw a connection, so a regression fails the assertion below
            // instead of hanging the join.
            let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        }
        server.join().unwrap();
        let response = result.expect("the default proxy policy must be executable, not refused");
        assert_eq!(response.status(), 200);
        assert_eq!(*accepted.lock().unwrap(), 1);
    }
}

#[cfg(test)]
mod head_tests {
    use super::*;

    #[test]
    fn parses_a_realistic_head_ending_in_a_blank_line() {
        let head =
            b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: 12\r\n\r\n";
        assert_eq!(parse_head(head, 32).unwrap().status, 200);
    }

    #[test]
    fn accepts_an_http_1_0_status_line() {
        let head = b"HTTP/1.0 206 Partial Content\r\nContent-Length: 3\r\n\r\n";
        assert_eq!(parse_head(head, 32).unwrap().status, 206);
    }

    #[test]
    fn host_header_omits_only_the_scheme_default_port() {
        assert_eq!(host_header_for("cdn.example", 80, false), "cdn.example");
        assert_eq!(host_header_for("cdn.example", 443, true), "cdn.example");
        assert_eq!(
            host_header_for("cdn.example", 8080, false),
            "cdn.example:8080"
        );
        assert_eq!(
            host_header_for("cdn.example", 443, false),
            "cdn.example:443"
        );
        assert_eq!(host_header_for("cdn.example", 80, true), "cdn.example:80");
    }
}
