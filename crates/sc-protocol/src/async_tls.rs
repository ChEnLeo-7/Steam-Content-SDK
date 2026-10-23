use super::async_tcp::{
    connect_tcp_stream, AsyncCmChannel, AsyncCmChannelFuture, AsyncTcpChannelConfig,
    AsyncTlsChannelError, SendGuard,
};
use super::{AsyncTcpChannelError, CmEndpoint, CmTransport};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

/// Configuration for the Tokio TLS-over-TCP CM channel.
///
/// The public constructor requires an explicit non-empty root store. This channel never installs a
/// permissive verifier or falls back to plaintext.
#[derive(Clone)]
pub struct AsyncTlsTcpChannelConfig {
    tcp: AsyncTcpChannelConfig,
    handshake_timeout: Duration,
    client_config: Arc<ClientConfig>,
    proxy: Option<super::ProxyEndpoint>,
}

impl fmt::Debug for AsyncTlsTcpChannelConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncTlsTcpChannelConfig")
            .field("tcp", &self.tcp)
            .field("handshake_timeout", &self.handshake_timeout)
            .field("client_config", &"[REDACTED]")
            .field("proxy", &self.proxy)
            .finish()
    }
}

impl AsyncTlsTcpChannelConfig {
    fn validate(&self) -> Result<(), AsyncTlsChannelError> {
        if self.tcp.connect_timeout.is_zero()
            || self.tcp.read_timeout.is_zero()
            || self.tcp.write_timeout.is_zero()
            || self.tcp.max_address_candidates == 0
            || self.handshake_timeout.is_zero()
        {
            return Err(AsyncTlsChannelError::InvalidConfiguration);
        }
        Ok(())
    }

    fn from_client_config(
        tcp: AsyncTcpChannelConfig,
        handshake_timeout: Duration,
        client_config: Arc<ClientConfig>,
    ) -> Result<Self, AsyncTlsChannelError> {
        let config = Self {
            tcp,
            handshake_timeout,
            client_config,
            proxy: None,
        };
        config.validate()?;
        Ok(config)
    }

    /// Builds a verification-enabled client configuration from an explicit root store.
    pub fn from_root_certificates(
        tcp: AsyncTcpChannelConfig,
        handshake_timeout: Duration,
        roots: RootCertStore,
    ) -> Result<Self, AsyncTlsChannelError> {
        if roots.is_empty() {
            return Err(AsyncTlsChannelError::InvalidConfiguration);
        }
        let client_config =
            ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
                .with_safe_default_protocol_versions()
                .map_err(|_| AsyncTlsChannelError::InvalidConfiguration)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Self::from_client_config(tcp, handshake_timeout, Arc::new(client_config))
    }

    /// Routes this channel through a host-supplied HTTP proxy.
    ///
    /// The proxy is connected to instead of the endpoint and receives one `CONNECT` for the endpoint's
    /// authority; TLS then runs end to end to the origin, so certificate verification is unchanged and the
    /// WebSocket upgrade inside it is untouched.
    pub fn with_proxy(mut self, proxy: super::ProxyEndpoint) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// Returns the configured proxy, so a caller can assert what was applied.
    pub fn proxy(&self) -> Option<&super::ProxyEndpoint> {
        self.proxy.as_ref()
    }
}

enum ProxyIo {
    Tcp(tokio::net::TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>),
}

impl AsyncRead for ProxyIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tcp(stream) => Pin::new(stream).poll_read(context, buffer),
            Self::Tls(stream) => Pin::new(&mut **stream).poll_read(context, buffer),
        }
    }
}

impl AsyncWrite for ProxyIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<Result<usize, std::io::Error>> {
        match &mut *self {
            Self::Tcp(stream) => Pin::new(stream).poll_write(context, buffer),
            Self::Tls(stream) => Pin::new(&mut **stream).poll_write(context, buffer),
        }
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Result<(), std::io::Error>> {
        match &mut *self {
            Self::Tcp(stream) => Pin::new(stream).poll_flush(context),
            Self::Tls(stream) => Pin::new(&mut **stream).poll_flush(context),
        }
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Result<(), std::io::Error>> {
        match &mut *self {
            Self::Tcp(stream) => Pin::new(stream).poll_shutdown(context),
            Self::Tls(stream) => Pin::new(&mut **stream).poll_shutdown(context),
        }
    }
}

/// Tokio-owned TLS-over-TCP CM channel.
pub struct AsyncTlsTcpChannel {
    config: AsyncTlsTcpChannelConfig,
    stream: Option<tokio_rustls::client::TlsStream<ProxyIo>>,
    bytes_sent: u64,
    bytes_received: u64,
}

impl fmt::Debug for AsyncTlsTcpChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncTlsTcpChannel")
            .field("config", &self.config)
            .field("connected", &self.stream.is_some())
            .field("bytes_sent", &self.bytes_sent)
            .field("bytes_received", &self.bytes_received)
            .finish()
    }
}

impl AsyncTlsTcpChannel {
    pub fn new(config: AsyncTlsTcpChannelConfig) -> Result<Self, AsyncTlsChannelError> {
        config.validate()?;
        Ok(Self {
            config,
            stream: None,
            bytes_sent: 0,
            bytes_received: 0,
        })
    }

    pub fn config(&self) -> &AsyncTlsTcpChannelConfig {
        &self.config
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    pub fn byte_counters(&self) -> super::AsyncCmChannelByteCounters {
        super::AsyncCmChannelByteCounters {
            bytes_sent: self.bytes_sent,
            bytes_received: self.bytes_received,
        }
    }

    pub fn read_timeout(&self) -> Duration {
        self.config.tcp.read_timeout
    }

    pub(crate) fn fill_random(&self, output: &mut [u8]) -> Result<(), AsyncTcpChannelError> {
        self.config
            .client_config
            .crypto_provider()
            .secure_random
            .fill(output)
            .map_err(|_| AsyncTcpChannelError::Tls(AsyncTlsChannelError::SecureRandomFailed))
    }

    pub async fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), AsyncTcpChannelError> {
        if endpoint.transport() != CmTransport::Tcp {
            return Err(AsyncTcpChannelError::UnsupportedTransport(
                endpoint.transport(),
            ));
        }
        self.close();
        let server_host = endpoint
            .host()
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(endpoint.host());
        let server_name = ServerName::try_from(server_host.to_owned())
            .map_err(|_| AsyncTcpChannelError::Tls(AsyncTlsChannelError::InvalidServerName))?;
        let route = match self.config.proxy.as_ref() {
            None => ProxyIo::Tcp(connect_tcp_stream(self.config.tcp, endpoint, None).await?),
            Some(proxy) => {
                let proxy_endpoint =
                    CmEndpoint::new(proxy.host().to_owned(), proxy.port(), CmTransport::Tcp)
                        .map_err(|_| AsyncTcpChannelError::InvalidConfiguration)?;
                let tcp = connect_tcp_stream(self.config.tcp, &proxy_endpoint, None).await?;
                let mut route = match proxy.scheme() {
                    super::ProxyScheme::Http | super::ProxyScheme::Socks5 => ProxyIo::Tcp(tcp),
                    super::ProxyScheme::Https => {
                        let proxy_name =
                            ServerName::try_from(proxy.host().to_owned()).map_err(|_| {
                                AsyncTcpChannelError::Proxy(super::ProxyTunnelError::TlsRejected)
                            })?;
                        let proxy_connector = TlsConnector::from(self.config.client_config.clone());
                        let proxy_tls = timeout(
                            self.config.handshake_timeout,
                            proxy_connector.connect(proxy_name, tcp),
                        )
                        .await
                        .map_err(|_| {
                            AsyncTcpChannelError::Proxy(super::ProxyTunnelError::ReadTimeout)
                        })?
                        .map_err(|_| {
                            AsyncTcpChannelError::Proxy(super::ProxyTunnelError::TlsRejected)
                        })?;
                        ProxyIo::Tls(Box::new(proxy_tls))
                    }
                };
                match proxy.scheme() {
                    super::ProxyScheme::Http | super::ProxyScheme::Https => {
                        crate::proxy::open_tunnel(
                            &mut route,
                            &endpoint.address(),
                            proxy,
                            self.config.tcp.write_timeout,
                            self.config.tcp.read_timeout,
                        )
                        .await
                    }
                    super::ProxyScheme::Socks5 => {
                        crate::proxy::open_socks5_tunnel(
                            &mut route,
                            endpoint.host(),
                            endpoint.port(),
                            self.config.tcp.write_timeout,
                            self.config.tcp.read_timeout,
                        )
                        .await
                    }
                }
                .map_err(AsyncTcpChannelError::Proxy)?;
                route
            }
        };
        let connector = TlsConnector::from(self.config.client_config.clone());
        let stream = match timeout(
            self.config.handshake_timeout,
            connector.connect(server_name, route),
        )
        .await
        {
            Err(_) => {
                return Err(AsyncTcpChannelError::Tls(
                    AsyncTlsChannelError::HandshakeTimeout,
                ));
            }
            Ok(Err(error)) => {
                if is_transport_error(&error) {
                    return Err(AsyncTcpChannelError::Io(error));
                }
                let category = if is_certificate_error(&error) {
                    AsyncTlsChannelError::CertificateRejected
                } else {
                    AsyncTlsChannelError::HandshakeFailed
                };
                return Err(AsyncTcpChannelError::Tls(category));
            }
            Ok(Ok(stream)) => stream,
        };
        self.stream = Some(stream);
        Ok(())
    }

    pub async fn send(&mut self, bytes: &[u8]) -> Result<(), AsyncTcpChannelError> {
        let write_timeout = self.config.tcp.write_timeout;
        if self.stream.is_none() {
            return Err(AsyncTcpChannelError::NotConnected);
        }
        let mut guard = SendGuard::new(&mut self.stream);
        let result = timeout(write_timeout, async {
            guard.value().write_all(bytes).await?;
            guard.value().flush().await
        })
        .await
        .map_err(|_| AsyncTcpChannelError::WriteTimeout)
        .and_then(|result| result.map_err(AsyncTcpChannelError::Io));
        result?;
        self.bytes_sent = self
            .bytes_sent
            .checked_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX))
            .ok_or(AsyncTcpChannelError::InvalidConfiguration)?;
        guard.disarm();
        Ok(())
    }

    pub async fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, AsyncTcpChannelError> {
        if buffer.is_empty() {
            return Err(AsyncTcpChannelError::InvalidConfiguration);
        }
        if self.stream.is_none() {
            return Err(AsyncTcpChannelError::NotConnected);
        }
        let mut guard = SendGuard::new(&mut self.stream);
        let result = timeout(self.config.tcp.read_timeout, guard.value().read(buffer))
            .await
            .map_err(|_| AsyncTcpChannelError::ReadTimeout)
            .and_then(|result| result.map_err(AsyncTcpChannelError::Io));
        match result {
            Ok(0) => {
                drop(guard);
                Ok(0)
            }
            Ok(count) => {
                self.bytes_received = self
                    .bytes_received
                    .checked_add(u64::try_from(count).unwrap_or(u64::MAX))
                    .ok_or(AsyncTcpChannelError::InvalidConfiguration)?;
                guard.disarm();
                Ok(count)
            }
            Err(error) => {
                // A read that timed out leaves the stream exactly as it was, so the connection stays usable:
                // an idle read is not a broken one. Closing it here made one quiet read fatal.
                if matches!(error, AsyncTcpChannelError::ReadTimeout) {
                    guard.disarm();
                } else {
                    drop(guard);
                }
                Err(error)
            }
        }
    }

    /// Sends TLS `close_notify` and then discards the underlying stream.
    pub async fn shutdown(&mut self) -> Result<(), AsyncTcpChannelError> {
        let write_timeout = self.config.tcp.write_timeout;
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

    pub fn close(&mut self) {
        self.stream.take();
    }
}

fn is_certificate_error(error: &std::io::Error) -> bool {
    error
        .get_ref()
        .and_then(|source| source.downcast_ref::<rustls::Error>())
        .is_some_and(|error| {
            matches!(
                error,
                rustls::Error::InvalidCertificate(_)
                    | rustls::Error::NoCertificatesPresented
                    | rustls::Error::UnsupportedNameType
            )
        })
}

fn is_transport_error(error: &std::io::Error) -> bool {
    error.get_ref().is_none()
}

impl AsyncCmChannel for AsyncTlsTcpChannel {
    fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { AsyncTlsTcpChannel::connect(self, endpoint).await })
    }

    fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { AsyncTlsTcpChannel::send(self, bytes).await })
    }

    fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        Box::pin(async move { AsyncTlsTcpChannel::receive(self, buffer).await })
    }

    fn byte_counters(&self) -> Option<super::AsyncCmChannelByteCounters> {
        Some(AsyncTlsTcpChannel::byte_counters(self))
    }

    fn read_timeout(&self) -> Option<Duration> {
        Some(AsyncTlsTcpChannel::read_timeout(self))
    }

    fn shutdown<'a>(&'a mut self) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { AsyncTlsTcpChannel::shutdown(self).await })
    }

    fn close(&mut self) {
        AsyncTlsTcpChannel::close(self);
    }

    fn is_connected(&self) -> bool {
        AsyncTlsTcpChannel::is_connected(self)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const TEST_CERTIFICATE_TIME: u64 = 1_789_515_000;

    #[derive(Debug)]
    struct FixedTime;

    impl rustls::time_provider::TimeProvider for FixedTime {
        fn current_time(&self) -> Option<rustls::pki_types::UnixTime> {
            Some(rustls::pki_types::UnixTime::since_unix_epoch(
                Duration::from_secs(TEST_CERTIFICATE_TIME),
            ))
        }
    }

    // Synthetic, local-only certificate material. It is not an account credential or live fixture.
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
    // The leaf is signed by TEST_CERTIFICATE and is limited to localhost server authentication.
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

    fn leaf_certificate() -> Vec<u8> {
        decode_hex(TEST_LEAF_CERTIFICATE_HEX)
    }

    fn leaf_private_key() -> Vec<u8> {
        decode_hex(TEST_LEAF_PRIVATE_KEY_HEX)
    }

    pub(crate) fn server_config() -> Arc<rustls::ServerConfig> {
        let config = rustls::ServerConfig::builder_with_details(
            rustls::crypto::ring::default_provider().into(),
            Arc::new(FixedTime),
        )
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(leaf_certificate())],
            PrivateKeyDer::try_from(leaf_private_key()).unwrap(),
        )
        .unwrap();
        Arc::new(config)
    }

    fn client_config(roots: RootCertStore) -> Arc<rustls::ClientConfig> {
        let config = rustls::ClientConfig::builder_with_details(
            rustls::crypto::ring::default_provider().into(),
            Arc::new(FixedTime),
        )
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        Arc::new(config)
    }

    pub(crate) fn test_channel_config(handshake_timeout: Duration) -> AsyncTlsTcpChannelConfig {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        AsyncTlsTcpChannelConfig::from_client_config(
            AsyncTcpChannelConfig {
                connect_timeout: Duration::from_secs(1),
                read_timeout: Duration::from_secs(1),
                write_timeout: Duration::from_secs(1),
                max_address_candidates: 4,
            },
            handshake_timeout,
            client_config(roots),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn tls_channel_uses_explicit_roots_and_protects_io() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let mut stream = acceptor.accept(stream).await.unwrap();
            let mut request = [0_u8; 5];
            stream.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"hello");
            stream.write_all(b"world").await.unwrap();
        });

        let endpoint = CmEndpoint::new("localhost", address.port(), CmTransport::Tcp).unwrap();
        let mut channel =
            AsyncTlsTcpChannel::new(test_channel_config(Duration::from_secs(1))).unwrap();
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
    async fn tls_channel_reuses_bounded_async_link_for_fragmented_envelopes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let envelope_limits = super::super::TcpEnvelopeLimits {
            max_payload_bytes: 128,
            max_buffered_bytes: 256,
        };
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let mut stream = acceptor.accept(stream).await.unwrap();
            let first = super::super::encode_tcp_envelope(b"one", envelope_limits).unwrap();
            let second = super::super::encode_tcp_envelope(b"two", envelope_limits).unwrap();
            stream.write_all(&first[..3]).await.unwrap();
            stream.write_all(&first[3..]).await.unwrap();
            stream.write_all(&second).await.unwrap();
            stream.shutdown().await.unwrap();
        });

        let endpoint = CmEndpoint::new("localhost", address.port(), CmTransport::Tcp).unwrap();
        let channel = AsyncTlsTcpChannel::new(test_channel_config(Duration::from_secs(1))).unwrap();
        let mut link = super::super::AsyncTcpLink::new(
            channel,
            super::super::AsyncTcpLinkConfig {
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
                Err(super::super::AsyncTcpLinkError::Eof) => break,
                Err(error) => panic!("unexpected link error: {error}"),
            }
        }
        assert_eq!(payloads, vec![b"one".to_vec(), b"two".to_vec()]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn tls_channel_rejects_untrusted_certificate_and_hostname() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let _ = acceptor.accept(stream).await;
        });

        let endpoint = CmEndpoint::new("localhost", address.port(), CmTransport::Tcp).unwrap();
        let client_config = client_config(RootCertStore::empty());
        let config = AsyncTlsTcpChannelConfig::from_client_config(
            AsyncTcpChannelConfig {
                connect_timeout: Duration::from_secs(1),
                read_timeout: Duration::from_secs(1),
                write_timeout: Duration::from_secs(1),
                max_address_candidates: 4,
            },
            Duration::from_secs(1),
            client_config,
        )
        .unwrap();
        let mut channel = AsyncTlsTcpChannel::new(config).unwrap();
        assert!(matches!(
            channel.connect(&endpoint).await,
            Err(AsyncTcpChannelError::Tls(
                AsyncTlsChannelError::CertificateRejected
            ))
        ));
        assert!(!channel.is_connected());
        server.await.unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let _ = acceptor.accept(stream).await;
        });
        let endpoint = CmEndpoint::new("127.0.0.1", address.port(), CmTransport::Tcp).unwrap();
        let mut channel =
            AsyncTlsTcpChannel::new(test_channel_config(Duration::from_secs(1))).unwrap();
        assert!(matches!(
            channel.connect(&endpoint).await,
            Err(AsyncTcpChannelError::Tls(
                AsyncTlsChannelError::CertificateRejected
            ))
        ));
        assert!(!channel.is_connected());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn tls_channel_bounds_handshake_and_configuration() {
        assert!(matches!(
            AsyncTlsTcpChannelConfig::from_root_certificates(
                AsyncTcpChannelConfig::default(),
                Duration::from_secs(1),
                RootCertStore::empty(),
            ),
            Err(AsyncTlsChannelError::InvalidConfiguration)
        ));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let endpoint = CmEndpoint::new("localhost", address.port(), CmTransport::Tcp).unwrap();
        let mut channel =
            AsyncTlsTcpChannel::new(test_channel_config(Duration::from_millis(10))).unwrap();
        assert!(matches!(
            channel.connect(&endpoint).await,
            Err(AsyncTcpChannelError::Tls(
                AsyncTlsChannelError::HandshakeTimeout
            ))
        ));
        assert!(!channel.is_connected());
        server.await.unwrap();
        assert!(format!("{:?}", channel.config()).contains("[REDACTED]"));
    }

    /// Proves a host-supplied proxy carries the CM TLS session end to end.
    ///
    /// The proxy is a loopback stand-in for the platform bridge: it must receive one `CONNECT` naming the CM
    /// authority with the supplied authorization, and the certificate the channel verifies must still be the
    /// origin's, because the tunnel is transparent to TLS.
    #[tokio::test]
    async fn a_host_supplied_proxy_carries_the_tls_session() {
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_address = origin.local_addr().unwrap();
        let origin_server = tokio::spawn(async move {
            let (stream, _) = origin.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let mut stream = acceptor.accept(stream).await.unwrap();
            let mut request = [0_u8; 5];
            stream.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"hello");
            stream.write_all(b"world").await.unwrap();
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = proxy_listener.local_addr().unwrap();
        let expected_authority = format!("localhost:{}", origin_address.port());
        let (request_sender, request_receiver) = tokio::sync::oneshot::channel();
        let proxy_server = tokio::spawn(async move {
            let (mut client, _) = proxy_listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                let read = client.read(&mut byte).await.unwrap();
                if read == 0 {
                    break;
                }
                request.push(byte[0]);
            }
            let text = String::from_utf8(request).unwrap();
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut upstream = tokio::net::TcpStream::connect(origin_address)
                .await
                .unwrap();
            // The tunnel request is reported before relaying, so the assertion does not have to wait for the
            // channel to close: the relay itself only ends when the client does.
            let _ = request_sender.send(text);
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        });

        let proxy = super::super::ProxyEndpoint::new("127.0.0.1", proxy_address.port())
            .unwrap()
            .with_authorization("Basic dXNlcjpwYXNz")
            .unwrap();
        let config = test_channel_config(Duration::from_secs(2)).with_proxy(proxy.clone());
        assert_eq!(
            config.proxy().map(|value| value.port()),
            Some(proxy_address.port())
        );
        let endpoint =
            CmEndpoint::new("localhost", origin_address.port(), CmTransport::Tcp).unwrap();
        let mut channel = AsyncTlsTcpChannel::new(config).unwrap();
        channel.connect(&endpoint).await.unwrap();
        channel.send(b"hello").await.unwrap();
        let mut response = [0_u8; 5];
        let received = channel.receive(&mut response).await.unwrap();
        assert_eq!(received, 5);
        assert_eq!(&response, b"world");

        let request = request_receiver.await.unwrap();
        assert!(request.starts_with(&format!("CONNECT {expected_authority} HTTP/1.1\r\n")));
        assert!(request.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
        origin_server.await.unwrap();
        channel.shutdown().await.unwrap();
        proxy_server.await.unwrap();
    }

    #[tokio::test]
    async fn a_socks5_proxy_resolves_the_cm_domain_and_preserves_origin_tls() {
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_address = origin.local_addr().unwrap();
        let origin_server = tokio::spawn(async move {
            let (stream, _) = origin.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let mut stream = acceptor.accept(stream).await.unwrap();
            let mut request = [0_u8; 5];
            stream.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"hello");
            stream.write_all(b"world").await.unwrap();
        });
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = proxy_listener.local_addr().unwrap();
        let proxy_server = tokio::spawn(async move {
            let (mut client, _) = proxy_listener.accept().await.unwrap();
            let mut greeting = [0_u8; 3];
            client.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting, [5, 1, 0]);
            client.write_all(&[5, 0]).await.unwrap();
            let mut prefix = [0_u8; 5];
            client.read_exact(&mut prefix).await.unwrap();
            assert_eq!(&prefix, &[5, 1, 0, 3, 9]);
            let mut target = vec![0_u8; 11];
            client.read_exact(&mut target).await.unwrap();
            assert_eq!(&target[..9], b"localhost");
            assert_eq!(&target[9..], &origin_address.port().to_be_bytes());
            client
                .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            let mut upstream = tokio::net::TcpStream::connect(origin_address)
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        });
        let proxy = super::super::ProxyEndpoint::with_scheme(
            super::super::ProxyScheme::Socks5,
            "127.0.0.1",
            proxy_address.port(),
        )
        .unwrap();
        let endpoint =
            CmEndpoint::new("localhost", origin_address.port(), CmTransport::Tcp).unwrap();
        let mut channel =
            AsyncTlsTcpChannel::new(test_channel_config(Duration::from_secs(2)).with_proxy(proxy))
                .unwrap();
        channel.connect(&endpoint).await.unwrap();
        channel.send(b"hello").await.unwrap();
        let mut response = [0_u8; 5];
        assert_eq!(channel.receive(&mut response).await.unwrap(), 5);
        assert_eq!(&response, b"world");
        channel.shutdown().await.unwrap();
        origin_server.await.unwrap();
        proxy_server.await.unwrap();
    }

    /// A proxy that refuses the tunnel is a proxy failure, never a certificate failure.
    #[tokio::test]
    async fn a_refusing_proxy_is_reported_before_tls() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = proxy_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut client, _) = proxy_listener.accept().await.unwrap();
            let mut buffer = vec![0_u8; 512];
            let _ = client.read(&mut buffer).await;
            let _ = client
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await;
        });
        let proxy = super::super::ProxyEndpoint::new("127.0.0.1", proxy_address.port()).unwrap();
        let config = test_channel_config(Duration::from_secs(2)).with_proxy(proxy);
        let endpoint = CmEndpoint::new("localhost", 27017, CmTransport::Tcp).unwrap();
        let mut channel = AsyncTlsTcpChannel::new(config).unwrap();
        assert!(matches!(
            channel.connect(&endpoint).await,
            Err(AsyncTcpChannelError::Proxy(
                super::super::ProxyTunnelError::Rejected
            ))
        ));
        assert!(!channel.is_connected());
    }
}
