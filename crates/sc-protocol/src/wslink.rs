//! Synchronous, host-owned WebSocket framing for CM connections.
//!
//! This module deliberately stops at WebSocket frames. The injected channel owns DNS, sockets,
//! TLS, the HTTP upgrade, and any runtime integration needed by the host application.

use std::fmt;

use crate::{
    encode_client_frame, encode_client_frame_with_fin, encode_server_frame,
    encode_server_frame_with_fin, CmEndpoint, CmTransport, WsFrame, WsFrameDecoder, WsFrameError,
    WsFrameLimits, WsOpcode,
};

/// A host-provided WebSocket byte channel.
///
/// The channel owns connection establishment and transport details. `connect` is called only
/// after the link has validated that the endpoint uses the WebSocket transport; it does not imply
/// that the host has performed an HTTP upgrade.
pub trait CmWebSocketChannel {
    /// The host-specific channel error.
    type Error: fmt::Display;

    /// Connects the channel to a validated WebSocket CM endpoint.
    fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), Self::Error>;
    /// Sends one complete WebSocket frame produced by the link.
    fn send_frame(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
    /// Closes the host-owned channel.
    fn close(&mut self);
}

/// Errors returned by the socket-free WebSocket link.
#[derive(Debug, Eq, PartialEq)]
pub enum WsLinkError<E> {
    /// The frame encoder or incremental decoder rejected the WebSocket bytes.
    Frame(WsFrameError),
    /// The host-owned channel rejected an operation.
    Channel(E),
    /// An operation requiring an established channel was attempted while disconnected.
    NotConnected,
    /// The endpoint did not select the WebSocket transport.
    UnsupportedTransport(CmTransport),
}

impl<E: fmt::Display> fmt::Display for WsLinkError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame(error) => error.fmt(formatter),
            Self::Channel(error) => write!(formatter, "CM WebSocket channel failed: {error}"),
            Self::NotConnected => formatter.write_str("CM WebSocket link is not connected"),
            Self::UnsupportedTransport(transport) => {
                write!(
                    formatter,
                    "CM WebSocket link does not support {transport:?}"
                )
            }
        }
    }
}

impl<E: fmt::Display + fmt::Debug> std::error::Error for WsLinkError<E> {}

/// An incremental, host-transport-independent CM WebSocket link.
pub struct CmWebSocketLink<C> {
    channel: C,
    decoder: WsFrameDecoder,
    frame_limits: WsFrameLimits,
    client_mask_key: Option<[u8; 4]>,
    connected: bool,
}

impl<C> fmt::Debug for CmWebSocketLink<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CmWebSocketLink")
            .field("buffered_bytes", &self.decoder.buffered_bytes())
            .field("connected", &self.connected)
            .field("frame_limits", &self.frame_limits)
            .field("client_masked", &self.client_mask_key.is_some())
            .finish_non_exhaustive()
    }
}

impl<C> CmWebSocketLink<C> {
    /// Creates a disconnected link with bounded frame decoding.
    pub fn new(
        channel: C,
        frame_limits: WsFrameLimits,
        client_mask_key: Option<[u8; 4]>,
    ) -> Result<Self, WsFrameError> {
        Ok(Self {
            channel,
            decoder: WsFrameDecoder::new(frame_limits)?,
            frame_limits,
            client_mask_key,
            connected: false,
        })
    }

    /// Returns the host channel for platform integration or test inspection.
    pub fn channel_mut(&mut self) -> &mut C {
        &mut self.channel
    }

    /// Returns whether the channel is logically connected.
    pub const fn is_connected(&self) -> bool {
        self.connected
    }
}

impl<C: CmWebSocketChannel> CmWebSocketLink<C> {
    /// Connects through the injected channel. No socket, DNS, TLS, or handshake operation occurs
    /// here.
    pub fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), WsLinkError<C::Error>> {
        if endpoint.transport() != CmTransport::WebSocket {
            return Err(WsLinkError::UnsupportedTransport(endpoint.transport()));
        }
        if self.connected {
            self.channel.close();
            self.connected = false;
        }
        self.decoder.reset();
        self.channel
            .connect(endpoint)
            .map_err(WsLinkError::Channel)?;
        self.connected = true;
        Ok(())
    }

    /// Encodes and sends one final WebSocket data or control frame.
    ///
    /// A configured mask key produces a masked client frame. Without a key, the link produces an
    /// unmasked server frame. The link does not generate mask keys because key generation belongs
    /// to the host transport policy.
    pub fn send_payload(
        &mut self,
        payload: &[u8],
        opcode: WsOpcode,
    ) -> Result<(), WsLinkError<C::Error>> {
        if !self.connected {
            return Err(WsLinkError::NotConnected);
        }
        let encoded = match self.client_mask_key {
            Some(mask_key) => encode_client_frame(payload, opcode, mask_key),
            None => encode_server_frame(payload, opcode),
        }
        .map_err(WsLinkError::Frame)?;
        self.channel
            .send_frame(&encoded)
            .map_err(WsLinkError::Channel)
    }

    /// Encodes and sends one WebSocket frame with an explicit FIN bit.
    ///
    /// This is useful for a caller that deliberately fragments a data message. The decoder still
    /// emits each physical frame separately and validates the continuation sequence.
    pub fn send_payload_with_fin(
        &mut self,
        payload: &[u8],
        opcode: WsOpcode,
        fin: bool,
    ) -> Result<(), WsLinkError<C::Error>> {
        if fin {
            return self.send_payload(payload, opcode);
        }
        if !self.connected {
            return Err(WsLinkError::NotConnected);
        }
        let encoded = match self.client_mask_key {
            Some(mask_key) => encode_client_frame_with_fin(payload, opcode, false, mask_key),
            None => encode_server_frame_with_fin(payload, opcode, false),
        }
        .map_err(WsLinkError::Frame)?;
        self.channel
            .send_frame(&encoded)
            .map_err(WsLinkError::Channel)
    }

    /// Feeds raw bytes received from the host channel and returns complete physical frames.
    pub fn receive_bytes(&mut self, bytes: &[u8]) -> Result<Vec<WsFrame>, WsLinkError<C::Error>> {
        if !self.connected {
            return Err(WsLinkError::NotConnected);
        }
        self.decoder.push(bytes).map_err(WsLinkError::Frame)
    }

    /// Reports whether the connected channel ended with a partial frame or open fragmented
    /// message.
    pub fn finish_receive(&self) -> Result<(), WsLinkError<C::Error>> {
        self.decoder.finish().map_err(WsLinkError::Frame)
    }

    /// Closes the host channel and discards the logical connection and decoder state.
    pub fn close(&mut self) {
        self.channel.close();
        self.decoder.reset();
        self.connected = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MemoryChannel {
        connected: bool,
        sent: Vec<Vec<u8>>,
        connect_calls: u32,
        close_calls: u32,
        connect_error: Option<&'static str>,
        send_error: Option<&'static str>,
    }

    impl CmWebSocketChannel for MemoryChannel {
        type Error = &'static str;

        fn connect(&mut self, _endpoint: &CmEndpoint) -> Result<(), Self::Error> {
            self.connect_calls = self.connect_calls.checked_add(1).unwrap();
            if let Some(error) = self.connect_error {
                self.connected = false;
                return Err(error);
            }
            self.connected = true;
            Ok(())
        }

        fn send_frame(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
            if let Some(error) = self.send_error {
                return Err(error);
            }
            if !self.connected {
                return Err("channel is not connected");
            }
            self.sent.push(bytes.to_vec());
            Ok(())
        }

        fn close(&mut self) {
            self.close_calls = self.close_calls.checked_add(1).unwrap();
            self.connected = false;
        }
    }

    fn limits() -> WsFrameLimits {
        WsFrameLimits::new(256, 512)
    }

    fn endpoint(transport: CmTransport) -> CmEndpoint {
        CmEndpoint::new("cm.invalid", 443, transport).unwrap()
    }

    fn link(mask_key: Option<[u8; 4]>) -> CmWebSocketLink<MemoryChannel> {
        CmWebSocketLink::new(MemoryChannel::default(), limits(), mask_key).unwrap()
    }

    fn expected_frame(fin: bool, opcode: WsOpcode, payload: &[u8], masked: bool) -> WsFrame {
        WsFrame {
            fin,
            opcode,
            payload: payload.to_vec(),
            masked,
        }
    }

    #[test]
    fn connect_send_and_decode_masked_client_frame() {
        let mut link = link(Some([1, 2, 3, 4]));
        assert_eq!(
            link.send_payload(b"before-connect", WsOpcode::Binary),
            Err(WsLinkError::NotConnected)
        );

        link.connect(&endpoint(CmTransport::WebSocket)).unwrap();
        link.send_payload(b"hello", WsOpcode::Binary).unwrap();
        let wire = link.channel_mut().sent[0].clone();
        assert_eq!(wire[0], 0x82);
        assert_ne!(wire[1] & 0x80, 0);
        assert_eq!(&wire[2..6], &[1, 2, 3, 4]);

        assert_eq!(
            link.receive_bytes(&wire).unwrap(),
            vec![expected_frame(true, WsOpcode::Binary, b"hello", true)]
        );
        link.finish_receive().unwrap();
    }

    #[test]
    fn unmasked_server_frame_is_available_without_a_client_key() {
        let mut link = link(None);
        link.connect(&endpoint(CmTransport::WebSocket)).unwrap();
        link.send_payload(b"hello", WsOpcode::Text).unwrap();
        let wire = link.channel_mut().sent[0].clone();
        assert_eq!(wire[0], 0x81);
        assert_eq!(wire[1] & 0x80, 0);
        assert_eq!(
            link.receive_bytes(&wire).unwrap(),
            vec![expected_frame(true, WsOpcode::Text, b"hello", false)]
        );
    }

    #[test]
    fn receive_is_incremental_and_emits_fragmented_frames() {
        let mut link = link(None);
        link.connect(&endpoint(CmTransport::WebSocket)).unwrap();

        let first = encode_server_frame_with_fin(b"hel", WsOpcode::Text, false).unwrap();
        let ping = encode_server_frame(b"?", WsOpcode::Ping).unwrap();
        let last = encode_server_frame_with_fin(b"lo", WsOpcode::Continuation, true).unwrap();
        let mut wire = Vec::new();
        wire.extend_from_slice(&first);
        wire.extend_from_slice(&ping);
        wire.extend_from_slice(&last);

        let mut frames = Vec::new();
        for chunk in wire.chunks(2) {
            frames.extend(link.receive_bytes(chunk).unwrap());
        }
        assert_eq!(
            frames,
            vec![
                expected_frame(false, WsOpcode::Text, b"hel", false),
                expected_frame(true, WsOpcode::Ping, b"?", false),
                expected_frame(true, WsOpcode::Continuation, b"lo", false),
            ]
        );
        link.finish_receive().unwrap();
    }

    #[test]
    fn wrong_transport_is_rejected_before_channel_connect() {
        let mut link = link(None);
        assert_eq!(
            link.connect(&endpoint(CmTransport::Tcp)),
            Err(WsLinkError::UnsupportedTransport(CmTransport::Tcp))
        );
        assert_eq!(link.channel_mut().connect_calls, 0);
        assert!(!link.is_connected());
    }

    #[test]
    fn reconnect_resets_decoder_state_and_closes_previous_channel() {
        let mut link = link(None);
        let websocket = endpoint(CmTransport::WebSocket);
        link.connect(&websocket).unwrap();

        let stale = encode_server_frame(b"stale", WsOpcode::Binary).unwrap();
        assert!(link.receive_bytes(&stale[..1]).unwrap().is_empty());
        link.connect(&websocket).unwrap();
        assert_eq!(link.channel_mut().close_calls, 1);

        let fresh = encode_server_frame(b"fresh", WsOpcode::Binary).unwrap();
        assert_eq!(
            link.receive_bytes(&fresh).unwrap(),
            vec![expected_frame(true, WsOpcode::Binary, b"fresh", false)]
        );
        link.finish_receive().unwrap();
    }

    #[test]
    fn channel_and_frame_errors_propagate_without_payload_data() {
        let websocket = endpoint(CmTransport::WebSocket);
        let mut connect_failure = CmWebSocketLink::new(
            MemoryChannel {
                connect_error: Some("connect failed"),
                ..MemoryChannel::default()
            },
            limits(),
            None,
        )
        .unwrap();
        assert_eq!(
            connect_failure.connect(&websocket),
            Err(WsLinkError::Channel("connect failed"))
        );
        assert!(!connect_failure.is_connected());

        let mut send_failure = link(Some([9, 8, 7, 6]));
        send_failure.connect(&websocket).unwrap();
        send_failure.channel_mut().send_error = Some("send failed");
        let error = send_failure
            .send_payload(b"secret payload", WsOpcode::Binary)
            .unwrap_err();
        assert_eq!(error, WsLinkError::Channel("send failed"));
        assert!(!error.to_string().contains("secret payload"));

        assert_eq!(
            send_failure.receive_bytes(&[0x83, 0]),
            Err(WsLinkError::Frame(WsFrameError::InvalidOpcode {
                opcode: 3
            }))
        );
    }

    #[test]
    fn finish_reports_partial_input_and_close_resets_everything() {
        let websocket = endpoint(CmTransport::WebSocket);
        let mut link = link(None);
        link.connect(&websocket).unwrap();
        link.receive_bytes(&[0x82]).unwrap();
        assert_eq!(
            link.finish_receive(),
            Err(WsLinkError::Frame(WsFrameError::Truncated {
                needed: 2,
                available: 1,
            }))
        );

        link.close();
        assert!(!link.is_connected());
        assert_eq!(link.channel_mut().close_calls, 1);
        assert_eq!(link.finish_receive(), Ok(()));
        assert_eq!(link.receive_bytes(&[]), Err(WsLinkError::NotConnected));
        assert_eq!(
            link.send_payload(b"after-close", WsOpcode::Binary),
            Err(WsLinkError::NotConnected)
        );
    }
}
