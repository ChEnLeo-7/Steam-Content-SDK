use super::{
    decode_message, decode_typed_message, encode_protobuf_message_with_header, CmEndpoint,
    CmTcpChannel, CmTcpLink, CmTcpLinkError, CmTcpReceiveChannel, EMsg, LegacyHeaderKind,
    MessageLimits, MessageRouter, ProtoError, ProtoHeaderFields, ProtoLimits, RouteError,
    RouteOutcome, RouterLimits, TcpEnvelopeError, TypedCmMessage, TypedMessage, TypedMessageError,
    WireJobId,
};
use sc_transport::RequestId;
use std::fmt;
use std::time::Duration;

/// Configuration for the synchronous, typed CM client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CmClientConfig {
    pub envelope_limits: super::TcpEnvelopeLimits,
    pub message_limits: MessageLimits,
    pub router_limits: RouterLimits,
    pub proto_limits: ProtoLimits,
    pub max_multi_depth: u32,
    pub receive_buffer_bytes: u32,
    /// How long one unified-service request may wait for its answer.
    ///
    /// The transport read deadline bounds a single read, not a request: a CM that keeps sending unrelated
    /// traffic never trips it, so a request whose answer never arrives would wait forever without this. A
    /// service call that other callers measured in tens of seconds is the reason this is not shorter.
    pub service_method_timeout: Duration,
}

impl Default for CmClientConfig {
    fn default() -> Self {
        Self {
            envelope_limits: super::TcpEnvelopeLimits::default(),
            message_limits: MessageLimits::default(),
            router_limits: RouterLimits::default(),
            proto_limits: ProtoLimits::default(),
            max_multi_depth: 4,
            receive_buffer_bytes: 16 * 1024,
            service_method_timeout: Duration::from_secs(60),
        }
    }
}

/// Errors raised by the typed synchronous CM client.
#[derive(Debug)]
pub enum CmClientError<E> {
    InvalidConfig,
    AllocationFailed,
    Envelope(TcpEnvelopeError),
    Link(CmTcpLinkError<E>),
    Message(super::MessageError),
    Typed(TypedMessageError),
    Route(RouteError),
    JobIdExhausted,
}

impl<E: fmt::Display> fmt::Display for CmClientError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig => formatter.write_str("CM client configuration is invalid"),
            Self::AllocationFailed => formatter.write_str("CM client allocation failed"),
            Self::Envelope(error) => error.fmt(formatter),
            Self::Link(error) => error.fmt(formatter),
            Self::Message(error) => error.fmt(formatter),
            Self::Typed(error) => error.fmt(formatter),
            Self::Route(error) => error.fmt(formatter),
            Self::JobIdExhausted => formatter.write_str("CM client wire Job ID space is exhausted"),
        }
    }
}

impl<E: fmt::Display + fmt::Debug> std::error::Error for CmClientError<E> {}

impl<E> From<super::MessageError> for CmClientError<E> {
    fn from(value: super::MessageError) -> Self {
        Self::Message(value)
    }
}

impl<E> From<TypedMessageError> for CmClientError<E> {
    fn from(value: TypedMessageError) -> Self {
        Self::Typed(value)
    }
}

impl<E> From<ProtoError> for CmClientError<E> {
    fn from(value: ProtoError) -> Self {
        Self::Typed(TypedMessageError::Proto(value))
    }
}

impl<E> From<RouteError> for CmClientError<E> {
    fn from(value: RouteError) -> Self {
        Self::Route(value)
    }
}

/// One typed message together with the raw router decision that consumed it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceivedCmMessage {
    pub typed: TypedCmMessage,
    pub routed: RouteOutcome,
}

/// Synchronous CM client composition around the existing bounded TCP link and router.
pub struct CmClient<C> {
    link: CmTcpLink<C>,
    router: MessageRouter,
    config: CmClientConfig,
    next_wire_job: u64,
}

impl<C> fmt::Debug for CmClient<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CmClient")
            .field("link", &self.link)
            .field("pending_requests", &self.router.pending_len())
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<C> CmClient<C> {
    pub fn new(channel: C, config: CmClientConfig) -> Result<Self, CmClientError<C::Error>>
    where
        C: CmTcpChannel,
    {
        if config.receive_buffer_bytes == 0 || config.max_multi_depth == 0 {
            return Err(CmClientError::InvalidConfig);
        }
        let link =
            CmTcpLink::new(channel, config.envelope_limits).map_err(CmClientError::Envelope)?;
        let router = MessageRouter::new(config.router_limits).map_err(CmClientError::Route)?;
        Ok(Self {
            link,
            router,
            config,
            next_wire_job: 1,
        })
    }

    pub fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), CmClientError<C::Error>>
    where
        C: CmTcpChannel,
    {
        self.link.connect(endpoint).map_err(CmClientError::Link)
    }

    pub fn close(&mut self)
    where
        C: CmTcpChannel,
    {
        self.link.close();
    }

    pub fn is_connected(&self) -> bool {
        self.link.is_connected()
    }

    pub fn pending_len(&self) -> usize {
        self.router.pending_len()
    }

    pub fn config(&self) -> CmClientConfig {
        self.config
    }

    pub fn link_mut(&mut self) -> &mut CmTcpLink<C> {
        &mut self.link
    }

    pub fn send_typed_request(
        &mut self,
        message: &TypedMessage,
    ) -> Result<(RequestId, WireJobId), CmClientError<C::Error>>
    where
        C: CmTcpChannel,
    {
        let (emsg_value, body) = super::encode_proto_body(message, self.config.proto_limits)?;
        let emsg = EMsg::new(emsg_value);
        let request_id = self.router.register(emsg).map_err(CmClientError::Route)?;
        let job = match self.allocate_wire_job() {
            Ok(job) => job,
            Err(error) => {
                let _ = self.router.cancel(request_id);
                return Err(error);
            }
        };
        let fields = ProtoHeaderFields {
            source_job: job,
            ..ProtoHeaderFields::default()
        };
        let payload = match encode_protobuf_message_with_header(
            emsg,
            &fields,
            &body,
            self.config.message_limits,
        ) {
            Ok(payload) => payload,
            Err(error) => {
                let _ = self.router.cancel(request_id);
                return Err(CmClientError::Message(error));
            }
        };
        if let Err(error) = self
            .router
            .bind_job(request_id, job)
            .map_err(CmClientError::Route)
        {
            let _ = self.router.cancel(request_id);
            return Err(error);
        }
        if let Err(error) = self
            .link
            .send_payload(&payload)
            .map_err(CmClientError::Link)
        {
            let _ = self.router.cancel(request_id);
            return Err(error);
        }
        Ok((request_id, job))
    }

    fn allocate_wire_job<E>(&mut self) -> Result<WireJobId, CmClientError<E>> {
        if self.next_wire_job == u64::MAX {
            return Err(CmClientError::JobIdExhausted);
        }
        let job = WireJobId::new(self.next_wire_job);
        self.next_wire_job = self
            .next_wire_job
            .checked_add(1)
            .ok_or(CmClientError::JobIdExhausted)?;
        Ok(job)
    }
}

impl<C> CmClient<C>
where
    C: CmTcpReceiveChannel,
{
    /// Reads one transport block and routes every complete typed CM message it contains.
    pub fn receive_typed(&mut self) -> Result<Vec<ReceivedCmMessage>, CmClientError<C::Error>> {
        let mut buffer = Vec::new();
        let size = usize::try_from(self.config.receive_buffer_bytes)
            .map_err(|_| CmClientError::AllocationFailed)?;
        buffer
            .try_reserve_exact(size)
            .map_err(|_| CmClientError::AllocationFailed)?;
        buffer.resize(size, 0);
        let (_read, payloads) = self
            .link
            .receive_from_channel(&mut buffer)
            .map_err(CmClientError::Link)?;
        let mut output = Vec::new();
        for payload in payloads {
            let typed = decode_typed_message(
                &payload,
                LegacyHeaderKind::Basic,
                self.config.message_limits,
                self.config.proto_limits,
                self.config.max_multi_depth,
            )?;
            let message = decode_message(
                &payload,
                LegacyHeaderKind::Basic,
                self.config.message_limits,
            )?;
            let routed = self.router.route(message).map_err(CmClientError::Route)?;
            output
                .try_reserve(1)
                .map_err(|_| CmClientError::AllocationFailed)?;
            output.push(ReceivedCmMessage { typed, routed });
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decode_tcp_envelope, encode_tcp_envelope, message_ids, MessageHeader, ProtoClientLogon,
        ProtoClientLogonResponse,
    };
    use sc_proto::ProtoMessage;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct MemoryChannel {
        connected: bool,
        inbound: VecDeque<u8>,
        sent: Vec<Vec<u8>>,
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
        }
    }

    impl CmTcpReceiveChannel for MemoryChannel {
        fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, Self::Error> {
            if !self.connected {
                return Err("not connected");
            }
            let count = buffer.len().min(self.inbound.len());
            for slot in &mut buffer[..count] {
                *slot = self.inbound.pop_front().ok_or("inbound underflow")?;
            }
            Ok(count)
        }
    }

    fn config() -> CmClientConfig {
        CmClientConfig {
            // The tests wait on a loopback server, so a short request deadline keeps a failure quick.
            service_method_timeout: Duration::from_secs(5),
            envelope_limits: crate::TcpEnvelopeLimits {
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

    #[test]
    fn typed_client_sends_correlated_logon_and_routes_response() {
        let endpoint = CmEndpoint::new("cm.invalid", 27017, crate::CmTransport::Tcp).unwrap();
        let mut client = CmClient::new(MemoryChannel::default(), config()).unwrap();
        client.connect(&endpoint).unwrap();
        let request = TypedMessage::ClientLogon(ProtoClientLogon::anonymous(1));
        let (request_id, job) = client.send_typed_request(&request).unwrap();
        assert_eq!(request_id.get(), 1);
        assert_eq!(job.get(), 1);

        let sent = client.link_mut().channel_mut().sent[0].clone();
        let payload = decode_tcp_envelope(&sent, config().envelope_limits).unwrap();
        let parsed =
            decode_message(payload, LegacyHeaderKind::Basic, config().message_limits).unwrap();
        let MessageHeader::Protobuf { fields, .. } = parsed.header else {
            panic!("expected protobuf request")
        };
        let response_body = ProtoClientLogonResponse {
            eresult: Some(1),
            heartbeat_seconds: Some(30),
            ..ProtoClientLogonResponse::default()
        }
        .encode(config().proto_limits)
        .unwrap();
        let response = encode_protobuf_message_with_header(
            EMsg::new(message_ids::CLIENT_LOGON_RESPONSE),
            &ProtoHeaderFields {
                source_job: WireJobId::new(99),
                target_job: fields.source_job,
                ..ProtoHeaderFields::default()
            },
            &response_body,
            config().message_limits,
        )
        .unwrap();
        let envelope = encode_tcp_envelope(&response, config().envelope_limits).unwrap();
        client.link_mut().channel_mut().inbound.extend(envelope);

        let received = client.receive_typed().unwrap();
        assert_eq!(received.len(), 1);
        assert!(matches!(
            received[0].routed,
            RouteOutcome::Completed {
                request_id: completed,
                ..
            } if completed == request_id
        ));
        assert!(matches!(
            received[0].typed.body,
            TypedMessage::ClientLogonResponse(ProtoClientLogonResponse {
                eresult: Some(1),
                heartbeat_seconds: Some(30),
                ..
            })
        ));
        assert_eq!(client.pending_len(), 0);
    }
}
