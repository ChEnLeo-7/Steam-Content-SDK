use super::{
    decode_client_heartbeat, ClientHeartbeat, EMsg, Message, MessageError, MessageHeader,
    MessageLimits, WireCorrelation, WireCorrelationError, WireJobId,
};
use sc_transport::RequestId;
use std::collections::VecDeque;
use std::fmt;

/// Bounds for protocol routing state held between physical messages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RouterLimits {
    /// Maximum requests waiting for a wire response.
    pub max_pending: u64,
    /// Maximum unsolicited messages retained for the host.
    pub max_unsolicited: u64,
    /// Maximum body bytes copied into a routed result.
    pub max_body_bytes: u64,
}

impl Default for RouterLimits {
    fn default() -> Self {
        Self {
            max_pending: 256,
            max_unsolicited: 256,
            max_body_bytes: 8 * 1024 * 1024,
        }
    }
}

/// Metadata retained for one request until its wire Job ID is completed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingRoute {
    /// The request's normalized message number.
    pub emsg: EMsg,
}

/// A server message with no matching pending request.
#[derive(Clone, Eq, PartialEq)]
pub struct UnsolicitedMessage {
    pub emsg: EMsg,
    pub source_job: WireJobId,
    pub target_job: WireJobId,
    pub body: Vec<u8>,
}

impl fmt::Debug for UnsolicitedMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnsolicitedMessage")
            .field("emsg", &self.emsg)
            .field("source_job", &self.source_job)
            .field("target_job", &self.target_job)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// The result of routing one decoded CM message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouteOutcome {
    /// A response completed a locally registered request.
    Completed {
        request_id: RequestId,
        request_emsg: EMsg,
        response_emsg: EMsg,
        source_job: WireJobId,
        target_job: WireJobId,
        body: Vec<u8>,
    },
    /// A connection heartbeat was consumed by the protocol layer.
    Heartbeat {
        source_job: WireJobId,
        target_job: WireJobId,
        body: ClientHeartbeat,
    },
    /// A message was retained for a higher-level unsolicited-message consumer.
    UnsolicitedQueued,
    /// The service is still working on a request this client is waiting for.
    ///
    /// A job heartbeat is a keep-alive for the job, not its answer. It is reported separately so a caller can
    /// let its own deadline rest instead of completing the request with a heartbeat body.
    JobHeartbeat {
        request_id: RequestId,
        job: WireJobId,
    },
    /// The service failed the job a request was issued on, so no answer is coming.
    JobFailed {
        request_id: RequestId,
        job: WireJobId,
    },
    /// A control message that concerned no request this client is waiting for.
    Ignored { emsg: EMsg },
}

/// Errors raised while routing decoded messages.
#[derive(Debug, Eq, PartialEq)]
pub enum RouteError {
    InvalidLimits,
    TooManyPending { limit: u64 },
    TooManyUnsolicited { limit: u64 },
    BodyTooLarge { actual: u64, limit: u64 },
    AllocationFailed,
    UnknownJob { emsg: EMsg, job: WireJobId },
    Correlation(WireCorrelationError),
    Heartbeat(MessageError),
}

impl fmt::Display for RouteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("CM router limits are invalid"),
            Self::TooManyPending { limit } => {
                write!(formatter, "CM router pending limit is {limit}")
            }
            Self::TooManyUnsolicited { limit } => {
                write!(formatter, "CM router unsolicited limit is {limit}")
            }
            Self::BodyTooLarge { actual, limit } => {
                write!(
                    formatter,
                    "routed CM body is {actual} bytes, limit is {limit}"
                )
            }
            Self::AllocationFailed => formatter.write_str("CM router allocation failed"),
            Self::UnknownJob { emsg, job } => {
                write!(formatter, "CM message {emsg} targets unknown Job ID {job}")
            }
            Self::Correlation(error) => error.fmt(formatter),
            Self::Heartbeat(error) => write!(formatter, "invalid CM heartbeat: {error}"),
        }
    }
}

impl std::error::Error for RouteError {}

impl From<WireCorrelationError> for RouteError {
    fn from(value: WireCorrelationError) -> Self {
        Self::Correlation(value)
    }
}

/// Routes decoded CM messages to pending requests, heartbeat handling, or a bounded queue.
pub struct MessageRouter {
    correlation: WireCorrelation<PendingRoute>,
    unsolicited: VecDeque<UnsolicitedMessage>,
    limits: RouterLimits,
}

impl fmt::Debug for MessageRouter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MessageRouter")
            .field("pending_count", &self.correlation.len())
            .field("unsolicited_count", &self.unsolicited.len())
            .field("limits", &self.limits)
            .finish()
    }
}

impl MessageRouter {
    /// Creates a router with bounded pending and unsolicited state.
    pub fn new(limits: RouterLimits) -> Result<Self, RouteError> {
        if limits.max_pending == 0 || limits.max_unsolicited == 0 || limits.max_body_bytes == 0 {
            return Err(RouteError::InvalidLimits);
        }
        Ok(Self {
            correlation: WireCorrelation::new(limits.max_pending),
            unsolicited: VecDeque::new(),
            limits,
        })
    }

    /// Registers an outbound message before its remote Job ID is known.
    pub fn register(&mut self, emsg: EMsg) -> Result<RequestId, RouteError> {
        self.correlation
            .insert(PendingRoute { emsg })
            .map_err(|error| match error {
                WireCorrelationError::TooManyPending { limit } => {
                    RouteError::TooManyPending { limit }
                }
                other => RouteError::Correlation(other),
            })
    }

    /// Associates a wire Job ID with a locally registered request.
    pub fn bind_job(&mut self, request_id: RequestId, job: WireJobId) -> Result<(), RouteError> {
        self.correlation
            .bind_job(request_id, job)
            .map_err(Into::into)
    }

    /// Cancels a locally registered request.
    pub fn cancel(&mut self, request_id: RequestId) -> Result<PendingRoute, RouteError> {
        self.correlation.remove(request_id).map_err(Into::into)
    }

    /// Routes one decoded message without exposing its borrowed body to the caller.
    pub fn route(&mut self, message: Message<'_>) -> Result<RouteOutcome, RouteError> {
        self.route_with_pending_response_and_job(message, false, None)
    }

    /// Routes a response page while retaining its Job until the service marks the stream complete.
    pub(super) fn route_with_pending_response(
        &mut self,
        message: Message<'_>,
        response_pending: bool,
    ) -> Result<RouteOutcome, RouteError> {
        self.route_with_pending_response_and_job(message, response_pending, None)
    }

    pub(super) fn route_with_pending_response_and_job(
        &mut self,
        message: Message<'_>,
        response_pending: bool,
        target_job_override: Option<WireJobId>,
    ) -> Result<RouteOutcome, RouteError> {
        let (source_job, target_job) = message_jobs(&message.header);
        let target_job = if target_job.is_none() {
            target_job_override.unwrap_or(target_job)
        } else {
            target_job
        };
        if message.emsg.value() == super::message_ids::CLIENT_HEARTBEAT {
            let body = decode_client_heartbeat(
                message.body,
                MessageLimits {
                    max_body_bytes: self.limits.max_body_bytes,
                    ..MessageLimits::default()
                },
            )
            .map_err(RouteError::Heartbeat)?;
            return Ok(RouteOutcome::Heartbeat {
                source_job,
                target_job,
                body,
            });
        }

        if message.emsg.value() == super::message_ids::JOB_HEARTBEAT {
            // A job heartbeat says the service is still working on the request that owns this job ID. It is a
            // keep-alive, never that request's answer - and taking it as one, which is what the correlation
            // path below would do, completed the request with the heartbeat's body, dropped the correlation,
            // and made the real answer arrive as `UnknownJob`.
            return Ok(if target_job.is_none() {
                RouteOutcome::Ignored { emsg: message.emsg }
            } else {
                match self.correlation.get_by_job(target_job) {
                    Ok((request_id, _)) => RouteOutcome::JobHeartbeat {
                        request_id,
                        job: target_job,
                    },
                    // A heartbeat for a job nobody waits on - a request that already timed out - is not an
                    // error, and it must not be queued as an unsolicited message either.
                    Err(_) => RouteOutcome::Ignored { emsg: message.emsg },
                }
            });
        }
        if message.emsg.value() == super::message_ids::DEST_JOB_FAILED {
            // The service gave up on the job, so the request has no answer coming and must stop waiting.
            return Ok(if target_job.is_none() {
                RouteOutcome::Ignored { emsg: message.emsg }
            } else {
                match self.correlation.complete_by_job(target_job) {
                    Ok((request_id, _)) => RouteOutcome::JobFailed {
                        request_id,
                        job: target_job,
                    },
                    Err(_) => RouteOutcome::Ignored { emsg: message.emsg },
                }
            });
        }
        if target_job.is_none() {
            if u64::try_from(self.unsolicited.len()).unwrap_or(u64::MAX)
                >= self.limits.max_unsolicited
            {
                return Err(RouteError::TooManyUnsolicited {
                    limit: self.limits.max_unsolicited,
                });
            }
            let body = clone_body(message.body, self.limits.max_body_bytes)?;
            self.unsolicited
                .try_reserve(1)
                .map_err(|_| RouteError::AllocationFailed)?;
            self.unsolicited.push_back(UnsolicitedMessage {
                emsg: message.emsg,
                source_job,
                target_job,
                body,
            });
            return Ok(RouteOutcome::UnsolicitedQueued);
        }

        let body = clone_body(message.body, self.limits.max_body_bytes)?;
        let (request_id, pending) = if response_pending {
            let (request_id, pending) =
                self.correlation
                    .get_by_job(target_job)
                    .map_err(|error| match error {
                        WireCorrelationError::UnknownJob(_) => RouteError::UnknownJob {
                            emsg: message.emsg,
                            job: target_job,
                        },
                        other => RouteError::Correlation(other),
                    })?;
            (request_id, pending.clone())
        } else {
            self.correlation
                .complete_by_job(target_job)
                .map_err(|error| match error {
                    WireCorrelationError::UnknownJob(_) => RouteError::UnknownJob {
                        emsg: message.emsg,
                        job: target_job,
                    },
                    other => RouteError::Correlation(other),
                })?
        };
        Ok(RouteOutcome::Completed {
            request_id,
            request_emsg: pending.emsg,
            response_emsg: message.emsg,
            source_job,
            target_job,
            body,
        })
    }

    /// Returns the oldest retained unsolicited message.
    pub fn poll_unsolicited(&mut self) -> Option<UnsolicitedMessage> {
        self.unsolicited.pop_front()
    }

    /// Returns the number of requests awaiting a response.
    pub fn pending_len(&self) -> usize {
        self.correlation.len()
    }

    /// Returns the number of queued unsolicited messages.
    pub fn unsolicited_len(&self) -> usize {
        self.unsolicited.len()
    }

    /// Discards pending request correlation after a physical disconnect.
    pub fn clear_pending(&mut self) -> usize {
        self.correlation.clear()
    }
}

fn message_jobs(header: &MessageHeader<'_>) -> (WireJobId, WireJobId) {
    match header {
        MessageHeader::Basic(header) => (header.source_job, header.target_job),
        MessageHeader::Extended(header) => (header.source_job, header.target_job),
        MessageHeader::Protobuf { fields, .. } => (fields.source_job, fields.target_job),
    }
}

fn clone_body(body: &[u8], limit: u64) -> Result<Vec<u8>, RouteError> {
    let length = u64::try_from(body.len()).map_err(|_| RouteError::BodyTooLarge {
        actual: u64::MAX,
        limit,
    })?;
    if length > limit {
        return Err(RouteError::BodyTooLarge {
            actual: length,
            limit,
        });
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(body.len())
        .map_err(|_| RouteError::AllocationFailed)?;
    output.extend_from_slice(body);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decode_message, encode_basic_message, encode_client_heartbeat, BasicHeader, EMsg,
        LegacyHeaderKind, ProtoHeaderFields, WireJobId,
    };

    fn limits() -> crate::MessageLimits {
        crate::MessageLimits {
            max_body_bytes: 64,
            max_header_bytes: 64,
            max_message_bytes: 256,
            max_proto_fields: 16,
            max_proto_field_bytes: 32,
        }
    }

    #[test]
    fn routes_response_by_wire_job_and_rejects_duplicate_completion() {
        let mut router = MessageRouter::new(RouterLimits {
            max_pending: 2,
            max_unsolicited: 2,
            max_body_bytes: 64,
        })
        .unwrap();
        let request = router
            .register(EMsg::new(crate::message_ids::CLIENT_LOGON))
            .unwrap();
        let job = WireJobId::new(0x44);
        router.bind_job(request, job).unwrap();
        let response = encode_basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            BasicHeader {
                source_job: WireJobId::new(0x55),
                target_job: job,
            },
            b"ok",
            limits(),
        )
        .unwrap();
        let message = decode_message(&response, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message).unwrap(),
            RouteOutcome::Completed {
                request_id: request,
                request_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                response_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                source_job: WireJobId::new(0x55),
                target_job: job,
                body: b"ok".to_vec(),
            }
        );
        let message = decode_message(&response, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message),
            Err(RouteError::UnknownJob {
                emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                job,
            })
        );
    }

    #[test]
    fn routes_heartbeat_and_bounds_unsolicited_queue() {
        let mut router = MessageRouter::new(RouterLimits {
            max_pending: 2,
            max_unsolicited: 1,
            max_body_bytes: 64,
        })
        .unwrap();
        let heartbeat = encode_client_heartbeat(
            &ProtoHeaderFields::default(),
            ClientHeartbeat { send_reply: true },
            limits(),
        )
        .unwrap();
        let message = decode_message(&heartbeat, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message).unwrap(),
            RouteOutcome::Heartbeat {
                source_job: WireJobId::NONE,
                target_job: WireJobId::NONE,
                body: ClientHeartbeat { send_reply: true },
            }
        );

        let unsolicited = encode_basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGGED_OFF),
            BasicHeader::default(),
            b"notice",
            limits(),
        )
        .unwrap();
        let message = decode_message(&unsolicited, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message).unwrap(),
            RouteOutcome::UnsolicitedQueued
        );
        assert_eq!(router.unsolicited_len(), 1);
        assert_eq!(router.poll_unsolicited().unwrap().body, b"notice");
        let message = decode_message(&unsolicited, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message).unwrap(),
            RouteOutcome::UnsolicitedQueued
        );
        let message = decode_message(&unsolicited, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message),
            Err(RouteError::TooManyUnsolicited { limit: 1 })
        );
    }

    #[test]
    fn unknown_target_is_typed_and_payload_debug_is_redacted() {
        let mut router = MessageRouter::new(RouterLimits::default()).unwrap();
        let payload = b"routing-secret";
        let encoded = encode_basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            BasicHeader {
                source_job: WireJobId::new(2),
                target_job: WireJobId::new(3),
            },
            payload,
            limits(),
        )
        .unwrap();
        let message = decode_message(&encoded, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message),
            Err(RouteError::UnknownJob {
                emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                job: WireJobId::new(3),
            })
        );
        assert!(!format!("{router:?}").contains("routing-secret"));
    }

    /// Builds one basic control message aimed at [job].
    fn control_message(emsg: u32, job: WireJobId) -> Message<'static> {
        let encoded = encode_basic_message(
            EMsg::new(emsg),
            BasicHeader {
                source_job: WireJobId::NONE,
                target_job: job,
            },
            b"",
            limits(),
        )
        .unwrap();
        // The encoded buffer is leaked on purpose: the decoded message borrows it, and these tests keep the
        // borrow for one assertion only.
        let encoded: &'static [u8] = Box::leak(encoded.into_boxed_slice());
        decode_message(encoded, LegacyHeaderKind::Basic, limits()).unwrap()
    }

    #[test]
    fn a_job_heartbeat_never_completes_a_pending_request() {
        // A job heartbeat is the service saying the job is still running. Treating it as the answer - which
        // the single correlation path used to do - completed the request with the heartbeat body, dropped the
        // correlation, and made the real answer arrive as `UnknownJob`.
        let mut router = MessageRouter::new(RouterLimits {
            max_pending: 2,
            max_unsolicited: 2,
            max_body_bytes: 64,
        })
        .unwrap();
        let request = router
            .register(EMsg::new(crate::message_ids::CLIENT_LOGON))
            .unwrap();
        let job = WireJobId::new(0x77);
        router.bind_job(request, job).unwrap();

        assert_eq!(
            router
                .route(control_message(crate::message_ids::JOB_HEARTBEAT, job))
                .unwrap(),
            RouteOutcome::JobHeartbeat {
                request_id: request,
                job,
            }
        );
        assert_eq!(router.pending_len(), 1, "the request is still waiting");
        assert_eq!(router.unsolicited_len(), 0);

        let response = encode_basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            BasicHeader {
                source_job: WireJobId::new(0x55),
                target_job: job,
            },
            b"answer",
            limits(),
        )
        .unwrap();
        let message = decode_message(&response, LegacyHeaderKind::Basic, limits()).unwrap();
        assert_eq!(
            router.route(message).unwrap(),
            RouteOutcome::Completed {
                request_id: request,
                request_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                response_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                source_job: WireJobId::new(0x55),
                target_job: job,
                body: b"answer".to_vec(),
            }
        );
    }

    #[test]
    fn a_job_heartbeat_for_an_unknown_job_is_ignored() {
        let mut router = MessageRouter::new(RouterLimits {
            max_pending: 2,
            max_unsolicited: 2,
            max_body_bytes: 64,
        })
        .unwrap();

        // Nothing waits on this job: a heartbeat for it must not become a request completion, an error, or a
        // queued unsolicited message.
        let outcome = router
            .route(control_message(
                crate::message_ids::JOB_HEARTBEAT,
                WireJobId::new(0x99),
            ))
            .unwrap();

        assert_eq!(
            outcome,
            RouteOutcome::Ignored {
                emsg: EMsg::new(crate::message_ids::JOB_HEARTBEAT),
            }
        );
        assert_eq!(router.pending_len(), 0);
        assert_eq!(router.unsolicited_len(), 0);
    }

    #[test]
    fn a_destination_job_failure_fails_only_its_own_request() {
        let mut router = MessageRouter::new(RouterLimits {
            max_pending: 2,
            max_unsolicited: 2,
            max_body_bytes: 64,
        })
        .unwrap();
        let failed = router
            .register(EMsg::new(crate::message_ids::CLIENT_LOGON))
            .unwrap();
        let other = router
            .register(EMsg::new(crate::message_ids::CLIENT_LOGON))
            .unwrap();
        let failed_job = WireJobId::new(0x11);
        let other_job = WireJobId::new(0x22);
        router.bind_job(failed, failed_job).unwrap();
        router.bind_job(other, other_job).unwrap();

        assert_eq!(
            router
                .route(control_message(
                    crate::message_ids::DEST_JOB_FAILED,
                    failed_job
                ))
                .unwrap(),
            RouteOutcome::JobFailed {
                request_id: failed,
                job: failed_job,
            }
        );
        // Only the failed request is gone, and its late answer is no longer accepted as anything.
        assert_eq!(router.pending_len(), 1);
        assert_eq!(
            router.route(control_message(
                crate::message_ids::DEST_JOB_FAILED,
                failed_job
            )),
            Ok(RouteOutcome::Ignored {
                emsg: EMsg::new(crate::message_ids::DEST_JOB_FAILED),
            })
        );
        assert_eq!(
            router.route(control_message(
                crate::message_ids::JOB_HEARTBEAT,
                other_job
            )),
            Ok(RouteOutcome::JobHeartbeat {
                request_id: other,
                job: other_job,
            })
        );
    }
}
