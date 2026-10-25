use super::{CmEndpoint, CmTransport, TcpEnvelopeDecoder, TcpEnvelopeError, TcpEnvelopeLimits};
#[cfg(feature = "tls")]
use super::{HttpUpgradeError, WsFrameError};
use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{lookup_host, TcpStream};
use tokio::time::timeout;

/// Configuration for the Tokio-owned plaintext CM TCP channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AsyncTcpChannelConfig {
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub write_timeout: Duration,
    pub max_address_candidates: u32,
}

/// Configuration for the async CM envelope link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AsyncTcpLinkConfig {
    pub envelope_limits: TcpEnvelopeLimits,
    pub receive_buffer_bytes: u32,
}

impl Default for AsyncTcpLinkConfig {
    fn default() -> Self {
        Self {
            envelope_limits: TcpEnvelopeLimits::default(),
            receive_buffer_bytes: 16 * 1024,
        }
    }
}

impl Default for AsyncTcpChannelConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(30),
            write_timeout: Duration::from_secs(30),
            max_address_candidates: 16,
        }
    }
}

/// Async TCP channel failures. Payload contents are never retained.
#[non_exhaustive]
#[derive(Debug)]
pub enum AsyncTcpChannelError {
    InvalidConfiguration,
    UnsupportedTransport(CmTransport),
    Steam3(super::Steam3ChannelError),
    #[cfg(feature = "tls")]
    Tls(AsyncTlsChannelError),
    #[cfg(feature = "tls")]
    Wss(AsyncWssChannelError),
    Io(io::Error),
    /// A host-supplied proxy refused or could not carry the tunnel.
    Proxy(super::ProxyTunnelError),
    ConnectTimeout,
    ReadTimeout,
    WriteTimeout,
    NotConnected,
    InvalidReadLength {
        actual: u64,
        limit: u64,
    },
}

/// Bounded TLS failures exposed by an asynchronous CM channel.
#[cfg(feature = "tls")]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AsyncTlsChannelError {
    InvalidConfiguration,
    InvalidServerName,
    HandshakeTimeout,
    CertificateRejected,
    HandshakeFailed,
    SecureRandomFailed,
}

#[cfg(feature = "tls")]
impl fmt::Display for AsyncTlsChannelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => {
                formatter.write_str("async TLS channel configuration is invalid")
            }
            Self::InvalidServerName => {
                formatter.write_str("CM endpoint has an invalid TLS server name")
            }
            Self::HandshakeTimeout => formatter.write_str("async TLS handshake timed out"),
            Self::CertificateRejected => formatter.write_str("TLS peer certificate was rejected"),
            Self::HandshakeFailed => formatter.write_str("async TLS handshake failed"),
            Self::SecureRandomFailed => {
                formatter.write_str("async TLS secure random generation failed")
            }
        }
    }
}

#[cfg(feature = "tls")]
impl std::error::Error for AsyncTlsChannelError {}

/// Bounded HTTP/WebSocket protocol failures raised by the direct WSS adapter.
#[cfg(feature = "tls")]
#[non_exhaustive]
#[derive(Debug)]
pub enum AsyncWssChannelError {
    Tls(AsyncTlsChannelError),
    Upgrade(HttpUpgradeError),
    UpgradeTimeout,
    Frame(WsFrameError),
    Envelope(TcpEnvelopeError),
    MaskedServerFrame,
    TextMessage,
    PeerClosed,
    MessageBufferTooLarge { requested: u64, limit: u64 },
    RandomnessFailed,
}

#[cfg(feature = "tls")]
impl fmt::Display for AsyncWssChannelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tls(error) => error.fmt(formatter),
            Self::Upgrade(error) => error.fmt(formatter),
            Self::UpgradeTimeout => formatter.write_str("WSS HTTP upgrade timed out"),
            Self::Frame(error) => error.fmt(formatter),
            Self::Envelope(error) => error.fmt(formatter),
            Self::MaskedServerFrame => {
                formatter.write_str("WSS server frame was unexpectedly masked")
            }
            Self::TextMessage => formatter.write_str("WSS CM channel received a text message"),
            Self::PeerClosed => formatter.write_str("WSS peer closed the connection"),
            Self::MessageBufferTooLarge { requested, limit } => write!(
                formatter,
                "WSS pending CM bytes are {requested}, limit is {limit}"
            ),
            Self::RandomnessFailed => formatter.write_str("WSS secure random generation failed"),
        }
    }
}

#[cfg(feature = "tls")]
impl std::error::Error for AsyncWssChannelError {}

/// A boxed asynchronous operation used by the channel abstraction.
pub type AsyncCmChannelFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, AsyncTcpChannelError>> + Send + 'a>>;

/// Bytes observed at the channel adapter boundary; TLS excludes encrypted socket framing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AsyncCmChannelByteCounters {
    pub bytes_sent: u64,
    pub bytes_received: u64,
}

/// The byte-stream boundary shared by plaintext and TLS CM channels.
pub trait AsyncCmChannel: Send {
    /// Implementations normalize adapter-specific failures into the bounded TCP channel error.
    /// Dropping an in-flight operation must not leave a partially written or otherwise ambiguous
    /// physical connection reusable.
    fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()>;
    fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()>;
    fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize>;
    /// Returns cumulative transport-boundary counters when this adapter can provide them.
    fn byte_counters(&self) -> Option<AsyncCmChannelByteCounters> {
        None
    }
    /// Returns the configured read timeout when the adapter has a single bounded read deadline.
    fn read_timeout(&self) -> Option<std::time::Duration> {
        None
    }
    /// Gracefully closes the channel when the adapter supports a protocol shutdown.
    ///
    /// The default is an abortive close so custom adapters remain compatible with the normalized
    /// channel boundary. Built-in TCP and TLS adapters override it with an async shutdown.
    fn shutdown<'a>(&'a mut self) -> AsyncCmChannelFuture<'a, ()> {
        self.close();
        Box::pin(async { Ok(()) })
    }
    fn close(&mut self);
    fn is_connected(&self) -> bool;
}

/// Forwards the channel boundary through a boxed adapter.
///
/// A composition root that chooses the concrete transport at runtime (TLS over TCP today, WebSocket or a
/// future variant tomorrow) cannot stay generic over the channel type, so it keeps a boxed adapter instead.
/// Forwarding here keeps that choice non-generic without weakening the boundary.
impl<C: AsyncCmChannel + ?Sized> AsyncCmChannel for Box<C> {
    fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        (**self).connect(endpoint)
    }

    fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        (**self).send(bytes)
    }

    fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        (**self).receive(buffer)
    }

    fn byte_counters(&self) -> Option<AsyncCmChannelByteCounters> {
        (**self).byte_counters()
    }

    fn read_timeout(&self) -> Option<std::time::Duration> {
        (**self).read_timeout()
    }

    fn shutdown<'a>(&'a mut self) -> AsyncCmChannelFuture<'a, ()> {
        (**self).shutdown()
    }

    fn close(&mut self) {
        (**self).close();
    }

    fn is_connected(&self) -> bool {
        (**self).is_connected()
    }
}

impl fmt::Display for AsyncTcpChannelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => {
                formatter.write_str("async TCP channel configuration is invalid")
            }
            Self::UnsupportedTransport(transport) => {
                write!(
                    formatter,
                    "async TCP channel does not support {transport:?}"
                )
            }
            Self::Steam3(error) => error.fmt(formatter),
            #[cfg(feature = "tls")]
            Self::Tls(error) => error.fmt(formatter),
            #[cfg(feature = "tls")]
            Self::Wss(error) => error.fmt(formatter),
            Self::Io(error) => write!(formatter, "async TCP I/O failed: {error}"),
            Self::Proxy(error) => {
                match error {
                    // The endpoint and any authorization stay out of a diagnostic by construction.
                    super::ProxyTunnelError::WriteTimeout => formatter
                        .write_str("the configured proxy did not accept the tunnel request"),
                    super::ProxyTunnelError::ReadTimeout => formatter
                        .write_str("the configured proxy did not answer the tunnel request"),
                    super::ProxyTunnelError::Rejected => {
                        formatter.write_str("the configured proxy refused the tunnel")
                    }
                    super::ProxyTunnelError::Malformed => {
                        formatter.write_str("the configured proxy answered an unusable response")
                    }
                    super::ProxyTunnelError::TlsRejected => {
                        formatter.write_str("TLS verification of the configured HTTPS proxy failed")
                    }
                }
            }
            Self::ConnectTimeout => formatter.write_str("async TCP connect timed out"),
            Self::ReadTimeout => formatter.write_str("async TCP read timed out"),
            Self::WriteTimeout => formatter.write_str("async TCP write timed out"),
            Self::NotConnected => formatter.write_str("async TCP channel is not connected"),
            Self::InvalidReadLength { actual, limit } => {
                write!(
                    formatter,
                    "async CM channel returned {actual} bytes for a {limit}-byte buffer"
                )
            }
        }
    }
}

impl std::error::Error for AsyncTcpChannelError {}

pub(crate) struct SendGuard<'a, T> {
    slot: &'a mut Option<T>,
    armed: bool,
}

impl<'a, T> SendGuard<'a, T> {
    pub(crate) fn new(slot: &'a mut Option<T>) -> Self {
        Self { slot, armed: true }
    }

    pub(crate) fn value(&mut self) -> &mut T {
        self.slot
            .as_mut()
            .expect("send guard slot must contain a stream")
    }

    pub(crate) fn disarm(mut self) {
        self.armed = false;
    }
}

impl<T> Drop for SendGuard<'_, T> {
    fn drop(&mut self) {
        if self.armed {
            self.slot.take();
        }
    }
}

struct LinkOperationGuard<'a, C: AsyncCmChannel> {
    channel: &'a mut C,
    connected: &'a mut bool,
    armed: bool,
}

impl<'a, C: AsyncCmChannel> LinkOperationGuard<'a, C> {
    fn new(channel: &'a mut C, connected: &'a mut bool) -> Self {
        Self {
            channel,
            connected,
            armed: true,
        }
    }

    fn channel(&mut self) -> &mut C {
        self.channel
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl<C: AsyncCmChannel> Drop for LinkOperationGuard<'_, C> {
    fn drop(&mut self) {
        if self.armed {
            self.channel.close();
            *self.connected = false;
        }
    }
}

/// Errors raised while applying CM envelope framing to the async channel.
#[non_exhaustive]
#[derive(Debug)]
pub enum AsyncTcpLinkError {
    InvalidConfiguration,
    Channel(AsyncTcpChannelError),
    Envelope(TcpEnvelopeError),
    Eof,
}

impl fmt::Display for AsyncTcpLinkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => {
                formatter.write_str("async TCP link configuration is invalid")
            }
            Self::Channel(error) => error.fmt(formatter),
            Self::Envelope(error) => error.fmt(formatter),
            Self::Eof => formatter.write_str("async TCP channel reached EOF"),
        }
    }
}

impl std::error::Error for AsyncTcpLinkError {}

impl From<AsyncTcpChannelError> for AsyncTcpLinkError {
    fn from(value: AsyncTcpChannelError) -> Self {
        Self::Channel(value)
    }
}

pub(crate) async fn connect_tcp_stream(
    config: AsyncTcpChannelConfig,
    endpoint: &CmEndpoint,
    proxy: Option<&super::ProxyEndpoint>,
) -> Result<TcpStream, AsyncTcpChannelError> {
    // A proxy is connected to instead of the endpoint; the endpoint is then named in the tunnel request, so a
    // host-supplied proxy never changes which origin the connection is bound to, only which path reaches it.
    let (dial_host, dial_port) = match proxy {
        Some(proxy) => (proxy.host().to_owned(), proxy.port()),
        None => (endpoint.host().to_owned(), endpoint.port()),
    };
    let mut stream = None;
    let addresses = timeout(
        config.connect_timeout,
        lookup_host(format!("{dial_host}:{dial_port}")),
    )
    .await
    .map_err(|_| AsyncTcpChannelError::ConnectTimeout)?
    .map_err(AsyncTcpChannelError::Io)?
    .take(usize::try_from(config.max_address_candidates).unwrap_or(usize::MAX));
    let mut attempted = false;
    let mut last_error = None;
    for address in addresses {
        attempted = true;
        match timeout(config.connect_timeout, TcpStream::connect(address)).await {
            Ok(Ok(connected)) => {
                connected
                    .set_nodelay(true)
                    .map_err(AsyncTcpChannelError::Io)?;
                stream = Some(connected);
                break;
            }
            Ok(Err(error)) => last_error = Some(AsyncTcpChannelError::Io(error)),
            Err(_) => last_error = Some(AsyncTcpChannelError::ConnectTimeout),
        }
    }
    let Some(mut stream) = stream else {
        if let Some(error) = last_error {
            return Err(error);
        }
        return Err(AsyncTcpChannelError::Io(io::Error::new(
            if attempted {
                io::ErrorKind::ConnectionRefused
            } else {
                io::ErrorKind::AddrNotAvailable
            },
            "CM endpoint did not resolve to a usable address",
        )));
    };
    if let Some(proxy) = proxy {
        crate::proxy::open_tunnel(
            &mut stream,
            &endpoint.address(),
            proxy,
            config.write_timeout,
            config.read_timeout,
        )
        .await
        .map_err(AsyncTcpChannelError::Proxy)?;
    }
    Ok(stream)
}

impl From<TcpEnvelopeError> for AsyncTcpLinkError {
    fn from(value: TcpEnvelopeError) -> Self {
        Self::Envelope(value)
    }
}

/// Tokio TCP channel. TLS and WSS remain separate adapters.
pub struct AsyncTcpChannel {
    config: AsyncTcpChannelConfig,
    stream: Option<TcpStream>,
    byte_counters: AsyncCmChannelByteCounters,
}

impl fmt::Debug for AsyncTcpChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncTcpChannel")
            .field("config", &self.config)
            .field("connected", &self.stream.is_some())
            .finish()
    }
}

impl AsyncTcpChannel {
    pub fn new(config: AsyncTcpChannelConfig) -> Result<Self, AsyncTcpChannelError> {
        if config.connect_timeout.is_zero()
            || config.read_timeout.is_zero()
            || config.write_timeout.is_zero()
            || config.max_address_candidates == 0
        {
            return Err(AsyncTcpChannelError::InvalidConfiguration);
        }
        Ok(Self {
            config,
            stream: None,
            byte_counters: AsyncCmChannelByteCounters::default(),
        })
    }

    pub fn config(&self) -> AsyncTcpChannelConfig {
        self.config
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    pub async fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), AsyncTcpChannelError> {
        if endpoint.transport() != CmTransport::Tcp {
            return Err(AsyncTcpChannelError::UnsupportedTransport(
                endpoint.transport(),
            ));
        }
        self.close();
        self.stream = Some(connect_tcp_stream(self.config, endpoint, None).await?);
        Ok(())
    }

    pub async fn send(&mut self, bytes: &[u8]) -> Result<(), AsyncTcpChannelError> {
        let write_timeout = self.config.write_timeout;
        if self.stream.is_none() {
            return Err(AsyncTcpChannelError::NotConnected);
        }
        let mut guard = SendGuard::new(&mut self.stream);
        let result = timeout(write_timeout, guard.value().write_all(bytes))
            .await
            .map_err(|_| AsyncTcpChannelError::WriteTimeout)
            .and_then(|result| result.map_err(AsyncTcpChannelError::Io));
        result?;
        self.byte_counters.bytes_sent = self
            .byte_counters
            .bytes_sent
            .checked_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX))
            .ok_or(AsyncTcpChannelError::InvalidConfiguration)?;
        guard.disarm();
        Ok(())
    }

    /// Sends TLS-independent TCP shutdown and then discards the stream.
    pub async fn shutdown(&mut self) -> Result<(), AsyncTcpChannelError> {
        let write_timeout = self.config.write_timeout;
        if self.stream.is_none() {
            return Ok(());
        }
        let mut guard = SendGuard::new(&mut self.stream);
        let result = timeout(write_timeout, guard.value().shutdown())
            .await
            .map_err(|_| AsyncTcpChannelError::WriteTimeout)
            .and_then(|result| result.map_err(AsyncTcpChannelError::Io));
        drop(guard);
        result
    }

    pub async fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, AsyncTcpChannelError> {
        if buffer.is_empty() {
            return Err(AsyncTcpChannelError::InvalidConfiguration);
        }
        if self.stream.is_none() {
            return Err(AsyncTcpChannelError::NotConnected);
        }
        let mut guard = SendGuard::new(&mut self.stream);
        let result = timeout(self.config.read_timeout, guard.value().read(buffer))
            .await
            .map_err(|_| AsyncTcpChannelError::ReadTimeout)
            .and_then(|result| result.map_err(AsyncTcpChannelError::Io));
        match result {
            Ok(0) => {
                drop(guard);
                Ok(0)
            }
            Ok(count) => {
                self.byte_counters.bytes_received = self
                    .byte_counters
                    .bytes_received
                    .checked_add(u64::try_from(count).unwrap_or(u64::MAX))
                    .ok_or(AsyncTcpChannelError::InvalidConfiguration)?;
                guard.disarm();
                Ok(count)
            }
            Err(error) => {
                // A read that timed out leaves the stream exactly as it was: it wrote nothing, and the bytes
                // that did arrive have already been handed to the caller. Closing the socket here made one
                // quiet read fatal, which is not what an idle connection is.
                if matches!(error, AsyncTcpChannelError::ReadTimeout) {
                    guard.disarm();
                } else {
                    drop(guard);
                }
                Err(error)
            }
        }
    }

    pub fn close(&mut self) {
        self.stream.take();
    }
}

impl AsyncCmChannel for AsyncTcpChannel {
    fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { AsyncTcpChannel::connect(self, endpoint).await })
    }

    fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { AsyncTcpChannel::send(self, bytes).await })
    }

    fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        Box::pin(async move { AsyncTcpChannel::receive(self, buffer).await })
    }

    fn byte_counters(&self) -> Option<AsyncCmChannelByteCounters> {
        Some(self.byte_counters)
    }

    fn read_timeout(&self) -> Option<std::time::Duration> {
        Some(self.config.read_timeout)
    }

    fn shutdown<'a>(&'a mut self) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { AsyncTcpChannel::shutdown(self).await })
    }

    fn close(&mut self) {
        AsyncTcpChannel::close(self);
    }

    fn is_connected(&self) -> bool {
        AsyncTcpChannel::is_connected(self)
    }
}

/// Async CM link that owns envelope decoding and the receive buffer.
pub struct AsyncTcpLink<C = AsyncTcpChannel> {
    channel: C,
    decoder: TcpEnvelopeDecoder,
    config: AsyncTcpLinkConfig,
    connected: bool,
    received_bytes: u64,
    sent_payload_bytes: u64,
}

impl<C: fmt::Debug> fmt::Debug for AsyncTcpLink<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncTcpLink")
            .field("channel", &self.channel)
            .field("connected", &self.connected)
            .field("buffered_bytes", &self.decoder.buffered_bytes())
            .field("received_bytes", &self.received_bytes)
            .field("sent_payload_bytes", &self.sent_payload_bytes)
            .field("config", &self.config)
            .finish()
    }
}

impl<C> AsyncTcpLink<C> {
    pub fn new(channel: C, config: AsyncTcpLinkConfig) -> Result<Self, AsyncTcpLinkError> {
        if config.receive_buffer_bytes == 0 {
            return Err(AsyncTcpLinkError::InvalidConfiguration);
        }
        let decoder = TcpEnvelopeDecoder::new(config.envelope_limits)?;
        Ok(Self {
            channel,
            decoder,
            config,
            connected: false,
            received_bytes: 0,
            sent_payload_bytes: 0,
        })
    }

    pub fn channel(&self) -> &C {
        &self.channel
    }

    pub fn channel_mut(&mut self) -> &mut C {
        &mut self.channel
    }

    pub fn config(&self) -> AsyncTcpLinkConfig {
        self.config
    }

    pub fn is_connected(&self) -> bool {
        self.connected
    }

    pub fn channel_byte_counters(&self) -> Option<AsyncCmChannelByteCounters>
    where
        C: AsyncCmChannel,
    {
        self.channel.byte_counters()
    }

    /// Returns bytes delivered by the channel before CM-envelope parsing.
    pub fn received_bytes(&self) -> u64 {
        self.received_bytes
    }

    /// Returns the lifetime number of complete VT01 envelopes decoded by this link.
    pub fn completed_envelopes(&self) -> u64 {
        self.decoder.completed_envelopes()
    }

    /// Returns the cumulative CM payload bytes successfully sent, excluding VT01 framing.
    pub fn sent_payload_bytes(&self) -> u64 {
        self.sent_payload_bytes
    }

    pub fn channel_read_timeout(&self) -> Option<std::time::Duration>
    where
        C: AsyncCmChannel,
    {
        self.channel.read_timeout()
    }
}

impl<C: AsyncCmChannel> AsyncTcpLink<C> {
    pub async fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), AsyncTcpLinkError> {
        self.close();
        let mut operation = LinkOperationGuard::new(&mut self.channel, &mut self.connected);
        operation.channel().connect(endpoint).await?;
        operation.disarm();
        self.decoder.reset();
        self.connected = true;
        Ok(())
    }

    pub async fn send_payload(&mut self, payload: &[u8]) -> Result<(), AsyncTcpLinkError> {
        if !self.connected {
            return Err(AsyncTcpLinkError::Channel(
                AsyncTcpChannelError::NotConnected,
            ));
        }
        let envelope = super::encode_tcp_envelope(payload, self.config.envelope_limits)?;
        let mut operation = LinkOperationGuard::new(&mut self.channel, &mut self.connected);
        operation.channel().send(&envelope).await?;
        self.sent_payload_bytes = self
            .sent_payload_bytes
            .checked_add(u64::try_from(payload.len()).unwrap_or(u64::MAX))
            .ok_or(AsyncTcpLinkError::InvalidConfiguration)?;
        operation.disarm();
        Ok(())
    }

    /// Reads one bounded block and returns every complete CM payload now available.
    pub async fn receive_payloads(&mut self) -> Result<Vec<Vec<u8>>, AsyncTcpLinkError> {
        self.receive_payloads_with_wait(None)
            .await
            .map(|payloads| payloads.unwrap_or_default())
    }

    /// Reads one bounded block without closing the link when the caller's shorter wait expires.
    pub async fn receive_payloads_for(
        &mut self,
        max_wait: std::time::Duration,
    ) -> Result<Option<Vec<Vec<u8>>>, AsyncTcpLinkError> {
        if max_wait.is_zero() {
            return Err(AsyncTcpLinkError::InvalidConfiguration);
        }
        self.receive_payloads_with_wait(Some(max_wait)).await
    }

    async fn receive_payloads_with_wait(
        &mut self,
        max_wait: Option<std::time::Duration>,
    ) -> Result<Option<Vec<Vec<u8>>>, AsyncTcpLinkError> {
        if !self.connected {
            return Err(AsyncTcpLinkError::Channel(
                AsyncTcpChannelError::NotConnected,
            ));
        }
        let mut buffer = Vec::new();
        let size = match usize::try_from(self.config.receive_buffer_bytes) {
            Ok(size) => size,
            Err(_) => {
                self.close();
                return Err(AsyncTcpLinkError::InvalidConfiguration);
            }
        };
        buffer.try_reserve_exact(size).map_err(|_| {
            self.close();
            AsyncTcpLinkError::InvalidConfiguration
        })?;
        buffer.resize(size, 0);
        let mut operation = LinkOperationGuard::new(&mut self.channel, &mut self.connected);
        let receive = operation.channel().receive(&mut buffer);
        let received = match max_wait {
            Some(max_wait) => match tokio::time::timeout(max_wait, receive).await {
                Ok(result) => result,
                Err(_) => {
                    operation.disarm();
                    return Ok(None);
                }
            },
            None => receive.await,
        };
        let count = match received {
            Ok(count) => count,
            // A read timeout is an idle link rather than a protocol failure: the framing decoder keeps whatever
            // partial frame it holds, so the next read resumes exactly where this one stopped. Closing the
            // connection here meant a quiet link could never be read again, which is what made a session die
            // while a caller's data plane worked and nothing drove the socket.
            Err(AsyncTcpChannelError::ReadTimeout) => {
                operation.disarm();
                return Err(AsyncTcpLinkError::Channel(
                    AsyncTcpChannelError::ReadTimeout,
                ));
            }
            Err(error) => return Err(error.into()),
        };
        if count == 0 {
            let result = self.decoder.finish();
            drop(operation);
            return match result {
                Ok(()) => Err(AsyncTcpLinkError::Eof),
                Err(error) => Err(error.into()),
            };
        }
        if count > buffer.len() {
            return Err(AsyncTcpLinkError::Channel(
                AsyncTcpChannelError::InvalidReadLength {
                    actual: u64::try_from(count).unwrap_or(u64::MAX),
                    limit: u64::try_from(buffer.len()).unwrap_or(u64::MAX),
                },
            ));
        }
        let received_bytes = self
            .received_bytes
            .checked_add(u64::try_from(count).unwrap_or(u64::MAX))
            .ok_or(AsyncTcpLinkError::InvalidConfiguration)?;
        self.received_bytes = received_bytes;
        match self.decoder.push(&buffer[..count]) {
            Ok(payloads) => {
                operation.disarm();
                Ok(Some(payloads))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn finish_receive(&mut self) -> Result<(), AsyncTcpLinkError> {
        match self.decoder.finish() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.close();
                Err(error.into())
            }
        }
    }

    /// Gracefully shuts down the channel and discards decoder state.
    pub async fn shutdown(&mut self) -> Result<(), AsyncTcpLinkError> {
        let mut operation = LinkOperationGuard::new(&mut self.channel, &mut self.connected);
        let result = operation.channel().shutdown().await.map_err(Into::into);
        if result.is_ok() {
            operation.disarm();
        } else {
            drop(operation);
        }
        self.decoder.reset();
        self.connected = false;
        result
    }

    pub fn close(&mut self) {
        self.channel.close();
        self.decoder.reset();
        self.connected = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;
    use tokio::sync::Notify;

    #[derive(Debug)]
    struct BlockingChannel {
        connected: bool,
        started: std::sync::Arc<Notify>,
        gate: std::sync::Arc<Notify>,
    }

    impl BlockingChannel {
        fn new() -> (Self, std::sync::Arc<Notify>, std::sync::Arc<Notify>) {
            let started = std::sync::Arc::new(Notify::new());
            let gate = std::sync::Arc::new(Notify::new());
            (
                Self {
                    connected: false,
                    started: started.clone(),
                    gate: gate.clone(),
                },
                started,
                gate,
            )
        }
    }

    impl AsyncCmChannel for BlockingChannel {
        fn connect<'a>(&'a mut self, _endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
            self.connected = true;
            Box::pin(async { Ok(()) })
        }

        fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
            let started = self.started.clone();
            let gate = self.gate.clone();
            Box::pin(async move {
                started.notify_one();
                gate.notified().await;
                Ok(())
            })
        }

        fn receive<'a>(&'a mut self, _buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
            let started = self.started.clone();
            let gate = self.gate.clone();
            Box::pin(async move {
                started.notify_one();
                gate.notified().await;
                Ok(0)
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
    struct PartialWriteChannel {
        connected: bool,
        started: std::sync::Arc<Notify>,
        gate: std::sync::Arc<Notify>,
        written: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl PartialWriteChannel {
        fn new() -> (
            Self,
            std::sync::Arc<Notify>,
            std::sync::Arc<Notify>,
            std::sync::Arc<std::sync::atomic::AtomicUsize>,
        ) {
            let started = std::sync::Arc::new(Notify::new());
            let gate = std::sync::Arc::new(Notify::new());
            let written = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            (
                Self {
                    connected: false,
                    started: started.clone(),
                    gate: gate.clone(),
                    written: written.clone(),
                },
                started,
                gate,
                written,
            )
        }
    }

    impl AsyncCmChannel for PartialWriteChannel {
        fn connect<'a>(&'a mut self, _endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
            self.connected = true;
            Box::pin(async { Ok(()) })
        }

        fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
            let started = self.started.clone();
            let gate = self.gate.clone();
            let written = self.written.clone();
            let partial = bytes.len().saturating_sub(1);
            Box::pin(async move {
                written.store(partial, std::sync::atomic::Ordering::SeqCst);
                started.notify_one();
                gate.notified().await;
                Ok(())
            })
        }

        fn receive<'a>(&'a mut self, _buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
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
    struct InvalidReadLengthChannel {
        connected: bool,
    }

    impl AsyncCmChannel for InvalidReadLengthChannel {
        fn connect<'a>(&'a mut self, _endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
            self.connected = true;
            Box::pin(async { Ok(()) })
        }

        fn send<'a>(&'a mut self, _bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
            let count = buffer.len().saturating_add(1);
            Box::pin(async move { Ok(count) })
        }

        fn close(&mut self) {
            self.connected = false;
        }

        fn is_connected(&self) -> bool {
            self.connected
        }
    }

    #[tokio::test]
    async fn async_channel_connects_sends_receives_and_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 5];
            stream.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"hello");
            stream.write_all(b"world").await.unwrap();
        });
        let endpoint =
            CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp).unwrap();
        let mut channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
        channel.connect(&endpoint).await.unwrap();
        channel.send(b"hello").await.unwrap();
        let mut response = [0_u8; 5];
        assert_eq!(channel.receive(&mut response).await.unwrap(), 5);
        assert_eq!(&response, b"world");
        channel.close();
        assert!(!channel.is_connected());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_channel_rejects_invalid_configuration_and_transport() {
        assert!(matches!(
            AsyncTcpChannel::new(AsyncTcpChannelConfig {
                read_timeout: Duration::ZERO,
                ..AsyncTcpChannelConfig::default()
            }),
            Err(AsyncTcpChannelError::InvalidConfiguration)
        ));
        let endpoint = CmEndpoint::new("cm.invalid", 443, CmTransport::WebSocket).unwrap();
        let mut channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
        assert!(matches!(
            channel.connect(&endpoint).await,
            Err(AsyncTcpChannelError::UnsupportedTransport(
                CmTransport::WebSocket
            ))
        ));
        assert!(matches!(
            channel.send(b"payload").await,
            Err(AsyncTcpChannelError::NotConnected)
        ));
    }

    #[tokio::test]
    async fn async_link_frames_payloads_and_reports_eof() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let envelope_limits = TcpEnvelopeLimits {
            max_payload_bytes: 128,
            max_buffered_bytes: 256,
        };
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let first = super::super::encode_tcp_envelope(b"one", envelope_limits).unwrap();
            let second = super::super::encode_tcp_envelope(b"two", envelope_limits).unwrap();
            stream.write_all(&first[..3]).await.unwrap();
            stream.write_all(&first[3..]).await.unwrap();
            stream.write_all(&second).await.unwrap();
        });
        let endpoint =
            CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp).unwrap();
        let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
        let mut link = AsyncTcpLink::new(
            channel,
            AsyncTcpLinkConfig {
                envelope_limits,
                receive_buffer_bytes: 64,
            },
        )
        .unwrap();
        link.connect(&endpoint).await.unwrap();
        let mut payloads = Vec::new();
        for _ in 0..3 {
            match link.receive_payloads().await {
                Ok(mut values) => payloads.append(&mut values),
                Err(AsyncTcpLinkError::Eof) => break,
                Err(error) => panic!("unexpected link error: {error}"),
            }
        }
        assert_eq!(payloads, vec![b"one".to_vec(), b"two".to_vec()]);
        assert!(link.received_bytes() >= 2 * 11);
        assert_eq!(link.completed_envelopes(), 2);
        assert!(link.finish_receive().is_ok());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_link_reports_truncated_envelope_at_eof_and_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let envelope_limits = TcpEnvelopeLimits {
            max_payload_bytes: 128,
            max_buffered_bytes: 256,
        };
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let envelope = super::super::encode_tcp_envelope(b"partial", envelope_limits).unwrap();
            stream.write_all(&envelope[..9]).await.unwrap();
        });

        let endpoint =
            CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp).unwrap();
        let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig::default()).unwrap();
        let mut link = AsyncTcpLink::new(
            channel,
            AsyncTcpLinkConfig {
                envelope_limits,
                receive_buffer_bytes: 64,
            },
        )
        .unwrap();
        link.connect(&endpoint).await.unwrap();
        let mut eof_error = None;
        for _ in 0..16 {
            match link.receive_payloads().await {
                Ok(payloads) => assert!(payloads.is_empty()),
                Err(error) => {
                    eof_error = Some(error);
                    break;
                }
            }
        }
        assert!(matches!(
            eof_error,
            Some(AsyncTcpLinkError::Envelope(
                TcpEnvelopeError::Truncated { .. }
            ))
        ));
        assert!(!link.is_connected());
        assert!(!link.channel().is_connected());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn async_link_cancellation_closes_a_blocked_send() {
        let (channel, started, _gate) = BlockingChannel::new();
        let mut link = AsyncTcpLink::new(channel, AsyncTcpLinkConfig::default()).unwrap();
        let endpoint = CmEndpoint::new("test.invalid", 1, CmTransport::Tcp).unwrap();
        link.connect(&endpoint).await.unwrap();

        tokio::select! {
            result = link.send_payload(b"payload") => panic!("blocked send completed: {result:?}"),
            _ = started.notified() => {}
        }

        assert!(!link.is_connected());
        assert!(!link.channel().is_connected());
    }

    #[tokio::test]
    async fn async_link_cancellation_after_partial_send_never_reuses_channel() {
        let (channel, started, _gate, written) = PartialWriteChannel::new();
        let mut link = AsyncTcpLink::new(channel, AsyncTcpLinkConfig::default()).unwrap();
        let endpoint = CmEndpoint::new("test.invalid", 1, CmTransport::Tcp).unwrap();
        link.connect(&endpoint).await.unwrap();
        let envelope =
            super::super::encode_tcp_envelope(b"payload", TcpEnvelopeLimits::default()).unwrap();

        tokio::select! {
            result = link.send_payload(b"payload") => panic!("partial send completed: {result:?}"),
            _ = started.notified() => {}
        }

        assert!(written.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert!(written.load(std::sync::atomic::Ordering::SeqCst) < envelope.len());
        assert!(!link.is_connected());
        assert!(!link.channel().is_connected());
    }

    #[tokio::test]
    async fn async_link_rejects_invalid_read_lengths_and_closes() {
        let channel = InvalidReadLengthChannel { connected: false };
        let mut link = AsyncTcpLink::new(channel, AsyncTcpLinkConfig::default()).unwrap();
        let endpoint = CmEndpoint::new("test.invalid", 1, CmTransport::Tcp).unwrap();
        link.connect(&endpoint).await.unwrap();
        let limit = u64::from(link.config().receive_buffer_bytes);
        assert!(matches!(
            link.receive_payloads().await,
            Err(AsyncTcpLinkError::Channel(
                AsyncTcpChannelError::InvalidReadLength { actual, limit: actual_limit }
            )) if actual == limit + 1 && actual_limit == limit
        ));
        assert!(!link.is_connected());
        assert!(!link.channel().is_connected());
    }

    #[tokio::test]
    async fn a_read_timeout_leaves_the_link_connected_and_the_next_read_resumes() {
        // A quiet link is not a broken one: the framing decoder keeps its partial state, so a read that timed
        // out must leave the connection usable. Before this, one idle read closed the link, which is what made
        // a session die while a caller's data plane worked and nothing drove the socket.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let envelope_limits = TcpEnvelopeLimits {
            max_payload_bytes: 128,
            max_buffered_bytes: 256,
        };
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // Stay quiet past the client's read timeout, then send one well-formed envelope.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let envelope = super::super::encode_tcp_envelope(b"late", envelope_limits).unwrap();
            stream.write_all(&envelope).await.unwrap();
            stream.flush().await.unwrap();
            // Hold the connection open so the client's next read does not see EOF instead.
            tokio::time::sleep(Duration::from_millis(400)).await;
        });

        let endpoint =
            CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp).unwrap();
        let channel = AsyncTcpChannel::new(AsyncTcpChannelConfig {
            read_timeout: Duration::from_millis(50),
            ..AsyncTcpChannelConfig::default()
        })
        .unwrap();
        let mut link = AsyncTcpLink::new(
            channel,
            AsyncTcpLinkConfig {
                envelope_limits,
                receive_buffer_bytes: 64,
            },
        )
        .unwrap();
        link.connect(&endpoint).await.unwrap();

        let idle = link.receive_payloads().await;
        assert!(
            matches!(
                idle,
                Err(AsyncTcpLinkError::Channel(
                    AsyncTcpChannelError::ReadTimeout
                ))
            ),
            "the first read times out: {idle:?}"
        );
        assert!(link.is_connected(), "an idle read must not close the link");

        let mut payloads = Vec::new();
        for _ in 0..8 {
            match link.receive_payloads().await {
                Ok(mut values) => {
                    payloads.append(&mut values);
                    if !payloads.is_empty() {
                        break;
                    }
                }
                // Another timeout is still not a failure; the server may not have written yet.
                Err(AsyncTcpLinkError::Channel(AsyncTcpChannelError::ReadTimeout)) => continue,
                Err(error) => panic!("unexpected link error: {error}"),
            }
        }
        assert_eq!(payloads, vec![b"late".to_vec()]);
        assert!(link.is_connected());
        server.await.unwrap();
    }
}
