use super::async_tcp::{AsyncCmChannel, AsyncCmChannelFuture, AsyncTcpChannelError};
use super::async_tls::AsyncTlsTcpChannel;
use super::http_upgrade::{
    build_upgrade_request, parse_upgrade_response, HttpUpgradeError, HttpUpgradeLimits,
};
use super::{
    decode_tcp_envelope, encode_tcp_envelope, AsyncWssChannelError, CmEndpoint, CmTransport,
    TcpEnvelopeDecoder, TcpEnvelopeLimits, WsFrame, WsFrameDecoder, WsFrameError, WsFrameLimits,
    WsOpcode,
};
use std::fmt;
use std::time::Duration;
use tokio::time::timeout;

/// The direct HTTP/1.1 WSS path used by the CM WebSocket endpoint.
pub const DEFAULT_WSS_PATH: &str = "/cmsocket/";
const MAX_WSS_READ_BUFFER_BYTES: u32 = 1024 * 1024;

/// Configuration for a bounded direct WSS CM channel.
#[derive(Clone, Debug)]
pub struct AsyncWssChannelConfig {
    pub tls: super::AsyncTlsTcpChannelConfig,
    pub envelope_limits: TcpEnvelopeLimits,
    pub ws_limits: WsFrameLimits,
    pub upgrade_limits: HttpUpgradeLimits,
    pub upgrade_timeout: Duration,
    pub read_buffer_bytes: u32,
    pub path: String,
}

impl AsyncWssChannelConfig {
    /// Creates a direct WSS configuration with the fixed CM path and bounded defaults.
    pub fn new(
        tls: super::AsyncTlsTcpChannelConfig,
        envelope_limits: TcpEnvelopeLimits,
    ) -> Result<Self, AsyncWssChannelError> {
        Self::with_options(
            tls,
            envelope_limits,
            WsFrameLimits::default(),
            HttpUpgradeLimits::default(),
            Duration::from_secs(10),
            16 * 1024,
            DEFAULT_WSS_PATH,
        )
    }

    /// Creates a configuration with explicit WebSocket, HTTP, timeout, buffer, and path bounds.
    pub fn with_options(
        tls: super::AsyncTlsTcpChannelConfig,
        envelope_limits: TcpEnvelopeLimits,
        ws_limits: WsFrameLimits,
        upgrade_limits: HttpUpgradeLimits,
        upgrade_timeout: Duration,
        read_buffer_bytes: u32,
        path: impl Into<String>,
    ) -> Result<Self, AsyncWssChannelError> {
        let path = path.into();
        if upgrade_timeout.is_zero()
            || read_buffer_bytes == 0
            || read_buffer_bytes > MAX_WSS_READ_BUFFER_BYTES
        {
            return Err(AsyncWssChannelError::Upgrade(
                HttpUpgradeError::InvalidLimits,
            ));
        }
        WsFrameDecoder::new(ws_limits).map_err(AsyncWssChannelError::Frame)?;
        TcpEnvelopeDecoder::new(envelope_limits).map_err(AsyncWssChannelError::Envelope)?;
        build_upgrade_request("wss-config", 443, &path, &[0; 16])
            .map_err(AsyncWssChannelError::Upgrade)?;
        if upgrade_limits.max_header_bytes == 0
            || upgrade_limits.max_headers == 0
            || upgrade_limits.max_header_bytes > super::http_upgrade::MAX_UPGRADE_HEADER_BYTES
        {
            return Err(AsyncWssChannelError::Upgrade(
                HttpUpgradeError::InvalidLimits,
            ));
        }
        Ok(Self {
            tls,
            envelope_limits,
            ws_limits,
            upgrade_limits,
            upgrade_timeout,
            read_buffer_bytes,
            path,
        })
    }
}

/// Tokio-owned direct WSS CM channel.
///
/// The WebSocket message carries one raw CM payload. The existing [`super::AsyncTcpLink`] remains
/// responsible for the `VT01` envelope, so this channel unwraps outgoing envelopes and wraps
/// incoming binary messages without exposing WebSocket details to the typed client.
pub struct AsyncWssChannel {
    config: AsyncWssChannelConfig,
    tls: AsyncTlsTcpChannel,
    ws_decoder: WsFrameDecoder,
    pending_bytes: Vec<u8>,
    pending_offset: usize,
    fragmented_binary: Option<Vec<u8>>,
    upgrade_buffer: Vec<u8>,
    upgraded: bool,
    peer_closed: bool,
}

impl fmt::Debug for AsyncWssChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncWssChannel")
            .field("config", &self.config)
            .field("tls", &self.tls)
            .field("upgraded", &self.upgraded)
            .field("pending_bytes", &self.pending_len())
            .field("buffered_upgrade_bytes", &self.upgrade_buffer.len())
            .finish()
    }
}

impl AsyncWssChannel {
    pub fn new(config: AsyncWssChannelConfig) -> Result<Self, AsyncWssChannelError> {
        let ws_decoder =
            WsFrameDecoder::new(config.ws_limits).map_err(AsyncWssChannelError::Frame)?;
        let tls = AsyncTlsTcpChannel::new(config.tls.clone()).map_err(AsyncWssChannelError::Tls)?;
        Ok(Self {
            config,
            tls,
            ws_decoder,
            pending_bytes: Vec::new(),
            pending_offset: 0,
            fragmented_binary: None,
            upgrade_buffer: Vec::new(),
            upgraded: false,
            peer_closed: false,
        })
    }

    pub fn config(&self) -> &AsyncWssChannelConfig {
        &self.config
    }

    pub fn is_connected(&self) -> bool {
        self.upgraded && self.tls.is_connected()
    }

    fn byte_counters(&self) -> super::AsyncCmChannelByteCounters {
        self.tls.byte_counters()
    }

    fn read_timeout(&self) -> Duration {
        self.tls.read_timeout()
    }

    fn pending_len(&self) -> usize {
        self.pending_bytes.len().saturating_sub(self.pending_offset)
    }

    fn reset_buffers(&mut self) {
        self.ws_decoder.reset();
        self.pending_bytes.clear();
        self.pending_offset = 0;
        self.fragmented_binary = None;
        self.upgrade_buffer.clear();
        self.upgraded = false;
        self.peer_closed = false;
    }

    fn tcp_endpoint(endpoint: &CmEndpoint) -> Result<CmEndpoint, AsyncWssChannelError> {
        CmEndpoint::new(
            endpoint.host().to_owned(),
            endpoint.port(),
            CmTransport::Tcp,
        )
        .map_err(|_| AsyncWssChannelError::Upgrade(HttpUpgradeError::InvalidHost))
    }

    async fn perform_upgrade(
        &mut self,
        request: &super::UpgradeRequest,
    ) -> Result<(), AsyncTcpChannelError> {
        self.tls.send(request.as_bytes()).await?;
        loop {
            match parse_upgrade_response(
                &self.upgrade_buffer,
                request.accept(),
                self.config.upgrade_limits,
            ) {
                Ok(header_end) => {
                    let tail = self.upgrade_buffer.split_off(header_end);
                    self.upgrade_buffer.clear();
                    if !tail.is_empty() {
                        self.process_ws_bytes(&tail).await?;
                    }
                    return Ok(());
                }
                Err(HttpUpgradeError::Incomplete) => {}
                Err(error) => {
                    return Err(AsyncTcpChannelError::Wss(AsyncWssChannelError::Upgrade(
                        error,
                    )));
                }
            }

            let mut buffer = Self::allocate_buffer(self.config.read_buffer_bytes)?;
            let count = self.tls.receive(&mut buffer).await?;
            if count == 0 {
                return Err(AsyncTcpChannelError::Wss(AsyncWssChannelError::Upgrade(
                    HttpUpgradeError::Truncated,
                )));
            }
            self.upgrade_buffer.try_reserve(count).map_err(|_| {
                AsyncTcpChannelError::Wss(AsyncWssChannelError::Upgrade(
                    HttpUpgradeError::AllocationFailed,
                ))
            })?;
            self.upgrade_buffer.extend_from_slice(&buffer[..count]);
        }
    }

    fn allocate_buffer(size: u32) -> Result<Vec<u8>, AsyncTcpChannelError> {
        let size = usize::try_from(size).map_err(|_| AsyncTcpChannelError::InvalidConfiguration)?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(size)
            .map_err(|_| AsyncTcpChannelError::InvalidConfiguration)?;
        buffer.resize(size, 0);
        Ok(buffer)
    }

    async fn send_ws_frame(
        &mut self,
        payload: &[u8],
        opcode: WsOpcode,
    ) -> Result<(), AsyncTcpChannelError> {
        let mut mask_key = [0_u8; 4];
        self.tls.fill_random(&mut mask_key)?;
        let frame = super::encode_client_frame(payload, opcode, mask_key)
            .map_err(|error| AsyncTcpChannelError::Wss(AsyncWssChannelError::Frame(error)))?;
        self.tls.send(&frame).await
    }

    async fn process_ws_bytes(&mut self, bytes: &[u8]) -> Result<(), AsyncTcpChannelError> {
        let frames = match self.ws_decoder.push(bytes) {
            Ok(frames) => frames,
            Err(error) => {
                self.close();
                return Err(AsyncTcpChannelError::Wss(AsyncWssChannelError::Frame(
                    error,
                )));
            }
        };
        for frame in frames {
            if let Err(error) = self.process_frame(frame).await {
                self.close();
                return Err(error);
            }
            if self.peer_closed {
                break;
            }
        }
        Ok(())
    }

    async fn process_frame(&mut self, frame: WsFrame) -> Result<(), AsyncTcpChannelError> {
        if frame.masked {
            return Err(AsyncTcpChannelError::Wss(
                AsyncWssChannelError::MaskedServerFrame,
            ));
        }
        match frame.opcode {
            WsOpcode::Ping => self.send_ws_frame(&frame.payload, WsOpcode::Pong).await?,
            WsOpcode::Pong => {}
            WsOpcode::Close => {
                validate_close_payload(&frame.payload).map_err(|error| {
                    AsyncTcpChannelError::Wss(AsyncWssChannelError::Frame(error))
                })?;
                if self.tls.is_connected() {
                    self.send_ws_frame(&frame.payload, WsOpcode::Close).await?;
                }
                self.tls.close();
                self.ws_decoder.reset();
                self.pending_bytes.clear();
                self.pending_offset = 0;
                self.fragmented_binary = None;
                self.upgrade_buffer.clear();
                self.upgraded = false;
                self.peer_closed = true;
                return Ok(());
            }
            WsOpcode::Text => {
                return Err(AsyncTcpChannelError::Wss(AsyncWssChannelError::TextMessage));
            }
            WsOpcode::Binary => {
                if frame.fin {
                    self.queue_cm_payload(frame.payload)?;
                } else {
                    self.fragmented_binary = Some(frame.payload);
                }
            }
            WsOpcode::Continuation => {
                let Some(mut message) = self.fragmented_binary.take() else {
                    return Err(AsyncTcpChannelError::Wss(AsyncWssChannelError::Frame(
                        WsFrameError::UnexpectedContinuation,
                    )));
                };
                let requested = u64::try_from(message.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(u64::try_from(frame.payload.len()).unwrap_or(u64::MAX));
                if requested > self.config.ws_limits.max_message_bytes {
                    return Err(AsyncTcpChannelError::Wss(
                        AsyncWssChannelError::MessageBufferTooLarge {
                            requested,
                            limit: self.config.ws_limits.max_message_bytes,
                        },
                    ));
                }
                message.try_reserve(frame.payload.len()).map_err(|_| {
                    AsyncTcpChannelError::Wss(AsyncWssChannelError::Frame(
                        WsFrameError::AllocationFailed,
                    ))
                })?;
                message.extend_from_slice(&frame.payload);
                if frame.fin {
                    self.queue_cm_payload(message)?;
                } else {
                    self.fragmented_binary = Some(message);
                }
            }
        }
        Ok(())
    }

    fn queue_cm_payload(&mut self, payload: Vec<u8>) -> Result<(), AsyncTcpChannelError> {
        let envelope = encode_tcp_envelope(&payload, self.config.envelope_limits)
            .map_err(|error| AsyncTcpChannelError::Wss(AsyncWssChannelError::Envelope(error)))?;
        let requested = u64::try_from(self.pending_len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::try_from(envelope.len()).unwrap_or(u64::MAX));
        if requested > self.config.envelope_limits.max_buffered_bytes {
            return Err(AsyncTcpChannelError::Wss(
                AsyncWssChannelError::MessageBufferTooLarge {
                    requested,
                    limit: self.config.envelope_limits.max_buffered_bytes,
                },
            ));
        }
        if self.pending_offset != 0 {
            self.pending_bytes.drain(..self.pending_offset);
            self.pending_offset = 0;
        }
        self.pending_bytes
            .try_reserve(envelope.len())
            .map_err(|_| {
                AsyncTcpChannelError::Wss(AsyncWssChannelError::Frame(
                    WsFrameError::AllocationFailed,
                ))
            })?;
        self.pending_bytes.extend_from_slice(&envelope);
        Ok(())
    }

    fn copy_pending(&mut self, output: &mut [u8]) -> usize {
        let count = output.len().min(self.pending_len());
        if count == 0 {
            return 0;
        }
        let end = self.pending_offset + count;
        output[..count].copy_from_slice(&self.pending_bytes[self.pending_offset..end]);
        self.pending_offset = end;
        if self.pending_offset == self.pending_bytes.len() {
            self.pending_bytes.clear();
            self.pending_offset = 0;
        }
        count
    }
}

fn validate_close_payload(payload: &[u8]) -> Result<(), WsFrameError> {
    if payload.len() == 1 {
        return Err(WsFrameError::InvalidClosePayloadLength);
    }
    if payload.len() < 2 {
        return Ok(());
    }
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    let valid_code = matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999);
    if !valid_code {
        return Err(WsFrameError::InvalidCloseCode { code });
    }
    std::str::from_utf8(&payload[2..])
        .map(|_| ())
        .map_err(|_| WsFrameError::InvalidCloseReason)
}

impl AsyncCmChannel for AsyncWssChannel {
    fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move {
            if endpoint.transport() != CmTransport::WebSocket {
                return Err(AsyncTcpChannelError::UnsupportedTransport(
                    endpoint.transport(),
                ));
            }
            self.close();
            let tcp_endpoint = Self::tcp_endpoint(endpoint).map_err(AsyncTcpChannelError::Wss)?;
            let mut nonce = [0_u8; 16];
            self.tls.fill_random(&mut nonce)?;
            let request =
                build_upgrade_request(endpoint.host(), endpoint.port(), &self.config.path, &nonce)
                    .map_err(|error| {
                        AsyncTcpChannelError::Wss(AsyncWssChannelError::Upgrade(error))
                    })?;
            self.tls.connect(&tcp_endpoint).await?;
            let upgrade =
                timeout(self.config.upgrade_timeout, self.perform_upgrade(&request)).await;
            let upgrade = match upgrade {
                Ok(result) => result,
                Err(_) => {
                    self.close();
                    return Err(AsyncTcpChannelError::Wss(
                        AsyncWssChannelError::UpgradeTimeout,
                    ));
                }
            };
            if let Err(error) = upgrade {
                self.close();
                return Err(error);
            }
            self.upgraded = !self.peer_closed && self.tls.is_connected();
            if !self.upgraded {
                return Err(AsyncTcpChannelError::Wss(AsyncWssChannelError::PeerClosed));
            }
            Ok(())
        })
    }

    fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move {
            if !self.is_connected() {
                return Err(AsyncTcpChannelError::NotConnected);
            }
            let payload =
                decode_tcp_envelope(bytes, self.config.envelope_limits).map_err(|error| {
                    AsyncTcpChannelError::Wss(AsyncWssChannelError::Envelope(error))
                })?;
            let result = self.send_ws_frame(payload, WsOpcode::Binary).await;
            if result.is_err() {
                self.close();
            }
            result
        })
    }

    fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        Box::pin(async move {
            if buffer.is_empty() {
                return Err(AsyncTcpChannelError::InvalidConfiguration);
            }
            if !self.is_connected() && !self.peer_closed {
                return Err(AsyncTcpChannelError::NotConnected);
            }
            if self.pending_len() != 0 {
                return Ok(self.copy_pending(buffer));
            }
            if self.peer_closed {
                return Ok(0);
            }

            let mut input = Self::allocate_buffer(self.config.read_buffer_bytes)?;
            loop {
                let count = self.tls.receive(&mut input).await?;
                if count == 0 {
                    let finish = self.ws_decoder.finish().map_err(|error| {
                        AsyncTcpChannelError::Wss(AsyncWssChannelError::Frame(error))
                    });
                    self.close();
                    return finish.map(|_| 0);
                }
                self.process_ws_bytes(&input[..count]).await?;
                if self.pending_len() != 0 {
                    return Ok(self.copy_pending(buffer));
                }
                if self.peer_closed {
                    return Ok(0);
                }
            }
        })
    }

    fn byte_counters(&self) -> Option<super::AsyncCmChannelByteCounters> {
        Some(AsyncWssChannel::byte_counters(self))
    }

    fn read_timeout(&self) -> Option<Duration> {
        Some(AsyncWssChannel::read_timeout(self))
    }

    fn shutdown<'a>(&'a mut self) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move {
            let close_result = if self.is_connected() {
                self.send_ws_frame(&[], WsOpcode::Close).await
            } else {
                Ok(())
            };
            let tls_result = self.tls.shutdown().await;
            self.reset_buffers();
            close_result.and(tls_result)
        })
    }

    fn close(&mut self) {
        self.tls.close();
        self.reset_buffers();
    }

    fn is_connected(&self) -> bool {
        AsyncWssChannel::is_connected(self)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{encode_client_frame, encode_server_frame};
    use super::*;

    fn envelope_limits() -> TcpEnvelopeLimits {
        TcpEnvelopeLimits {
            max_payload_bytes: 128,
            max_buffered_bytes: 256,
        }
    }

    #[test]
    fn client_frames_are_freshly_masked_and_envelopes_are_bounded() {
        let payload = encode_tcp_envelope(b"hello", envelope_limits()).unwrap();
        let frame = encode_client_frame(b"hello", WsOpcode::Binary, [1, 2, 3, 4]).unwrap();
        assert_eq!(
            decode_tcp_envelope(&payload, envelope_limits()).unwrap(),
            b"hello"
        );
        assert_eq!(&frame[2..6], &[1, 2, 3, 4]);
        assert_ne!(&frame[6..], b"hello");
    }

    #[test]
    fn configuration_rejects_an_unbounded_read_buffer() {
        use super::super::async_tls::tests::test_channel_config;

        assert!(matches!(
            AsyncWssChannelConfig::with_options(
                test_channel_config(Duration::from_secs(1)),
                envelope_limits(),
                WsFrameLimits::default(),
                HttpUpgradeLimits::default(),
                Duration::from_secs(1),
                MAX_WSS_READ_BUFFER_BYTES + 1,
                DEFAULT_WSS_PATH,
            ),
            Err(AsyncWssChannelError::Upgrade(
                HttpUpgradeError::InvalidLimits
            ))
        ));
    }

    #[test]
    fn close_payload_validation_rejects_reserved_codes_and_invalid_utf8() {
        assert_eq!(
            validate_close_payload(&[0]),
            Err(WsFrameError::InvalidClosePayloadLength)
        );
        assert_eq!(
            validate_close_payload(&1005_u16.to_be_bytes()),
            Err(WsFrameError::InvalidCloseCode { code: 1005 })
        );
        let mut invalid_reason = 1000_u16.to_be_bytes().to_vec();
        invalid_reason.push(0xff);
        assert_eq!(
            validate_close_payload(&invalid_reason),
            Err(WsFrameError::InvalidCloseReason)
        );
        assert!(validate_close_payload(&[]).is_ok());
        let mut normal = 1000_u16.to_be_bytes().to_vec();
        normal.extend_from_slice(b"done");
        assert!(validate_close_payload(&normal).is_ok());
    }

    #[tokio::test]
    async fn protocol_error_and_close_discard_the_connection_and_pending_data() {
        use super::super::async_tls::tests::test_channel_config;

        let config = AsyncWssChannelConfig::new(
            test_channel_config(Duration::from_secs(1)),
            envelope_limits(),
        )
        .unwrap();
        let mut channel = AsyncWssChannel::new(config).unwrap();
        channel.upgraded = true;
        channel.pending_bytes = encode_tcp_envelope(b"old", envelope_limits()).unwrap();

        let masked = encode_client_frame(b"bad", WsOpcode::Binary, [1, 2, 3, 4]).unwrap();
        assert!(matches!(
            channel.process_ws_bytes(&masked).await,
            Err(AsyncTcpChannelError::Wss(
                AsyncWssChannelError::MaskedServerFrame
            ))
        ));
        assert!(!channel.is_connected());
        assert_eq!(channel.pending_len(), 0);

        channel.upgraded = true;
        channel.pending_bytes = encode_tcp_envelope(b"old", envelope_limits()).unwrap();
        let mut frames = encode_server_frame(&[], WsOpcode::Close).unwrap();
        frames.extend_from_slice(&encode_server_frame(b"late", WsOpcode::Binary).unwrap());
        channel.process_ws_bytes(&frames).await.unwrap();
        assert!(channel.peer_closed);
        assert_eq!(channel.pending_len(), 0);
    }

    #[tokio::test]
    async fn wss_upgrade_wraps_cm_payloads_and_handles_ping() {
        use super::super::async_tcp::AsyncCmChannel;
        use super::super::async_tls::tests::{server_config, test_channel_config};
        use super::super::{compute_websocket_accept, decode_tcp_envelope, encode_server_frame};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn read_http_request(
            stream: &mut tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
        ) -> Vec<u8> {
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 512];
            loop {
                let count = stream.read(&mut chunk).await.unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&chunk[..count]);
                if bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    return bytes;
                }
                assert!(bytes.len() <= 16 * 1024);
            }
        }

        async fn read_frames(
            stream: &mut tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
            decoder: &mut WsFrameDecoder,
            required: usize,
        ) -> Vec<WsFrame> {
            let mut output = Vec::new();
            let mut chunk = [0_u8; 512];
            while output.len() < required {
                let count = stream.read(&mut chunk).await.unwrap();
                assert!(count > 0);
                output.extend(decoder.push(&chunk[..count]).unwrap());
            }
            output
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let mut stream = acceptor.accept(stream).await.unwrap();
            let request = read_http_request(&mut stream).await;
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("GET /cmsocket/ HTTP/1.1\r\n"));
            assert!(request.contains("Upgrade: websocket\r\n"));
            assert!(request.contains("Connection: Upgrade\r\n"));
            assert!(request.contains("Sec-WebSocket-Version: 13\r\n"));
            let key = request
                .lines()
                .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                .unwrap();
            let accept = compute_websocket_accept(key).unwrap();
            let response = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            let ping = encode_server_frame(b"ping", WsOpcode::Ping).unwrap();
            let binary = encode_server_frame(b"server", WsOpcode::Binary).unwrap();
            stream.write_all(response.as_bytes()).await.unwrap();
            stream.write_all(&ping).await.unwrap();
            stream.write_all(&binary).await.unwrap();

            let mut decoder = WsFrameDecoder::new(WsFrameLimits::default()).unwrap();
            let frames = read_frames(&mut stream, &mut decoder, 2).await;
            let pong = &frames[0];
            assert_eq!(pong.opcode, WsOpcode::Pong);
            assert!(pong.masked);
            assert_eq!(pong.payload, b"ping");

            let request = &frames[1];
            assert_eq!(request.opcode, WsOpcode::Binary);
            assert!(request.masked);
            assert_eq!(request.payload, b"client");
        });

        let endpoint =
            CmEndpoint::new("localhost", address.port(), CmTransport::WebSocket).unwrap();
        let config = AsyncWssChannelConfig::new(
            test_channel_config(Duration::from_secs(1)),
            envelope_limits(),
        )
        .unwrap();
        let mut channel = AsyncWssChannel::new(config).unwrap();
        channel.connect(&endpoint).await.unwrap();
        assert!(channel.is_connected());

        let mut received = [0_u8; 64];
        let count = channel.receive(&mut received).await.unwrap();
        assert_eq!(
            decode_tcp_envelope(&received[..count], envelope_limits()).unwrap(),
            b"server"
        );
        let outbound = encode_tcp_envelope(b"client", envelope_limits()).unwrap();
        channel.send(&outbound).await.unwrap();
        channel.shutdown().await.unwrap();
        assert!(!channel.is_connected());
        server.await.unwrap();
    }
}
