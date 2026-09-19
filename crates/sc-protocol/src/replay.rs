//! Deterministic, schema-free replay of synthetic CM messages.
//!
//! This module is a bounded boundary around the replay log and message router. Callers supply the
//! routing metadata for an outbound request; no generated Steam schema is needed to drive the
//! replay.

use super::{
    decode_message, EMsg, LegacyHeaderKind, Message, MessageError, MessageHeader, MessageLimits,
    MessageRouter, ReplayDirection, ReplayLog, RouteError, RouteOutcome, RouterLimits,
    UnsolicitedMessage, WireJobId,
};
use sc_transport::RequestId;
use std::fmt;

/// Schema-free routing metadata for one outbound request.
///
/// The payload remains caller-owned and is checked byte-for-byte against the next outbound replay
/// record by [`ReplayDriver::send_outbound`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReplayRequest {
    /// The normalized message number registered with the router.
    pub emsg: EMsg,
    /// The wire Job ID bound to the locally registered request.
    pub job: WireJobId,
}

/// Errors raised while consuming a synthetic CM replay.
///
/// Error values contain record positions, lengths, routing identifiers, and source errors only.
/// They never retain or format replay payload bytes.
#[derive(Debug, Eq, PartialEq)]
pub enum ReplayError {
    /// The caller attempted to consume a record after the log was exhausted.
    Exhausted { index: u64 },
    /// The next record's direction did not match the requested operation.
    WrongDirection {
        index: u64,
        expected: ReplayDirection,
        actual: ReplayDirection,
    },
    /// The caller's outbound bytes were not exactly equal to the recorded bytes.
    PayloadMismatch {
        index: u64,
        expected_len: u64,
        actual_len: u64,
        first_difference: u64,
    },
    /// An inbound record could not be decoded using the configured header mode and limits.
    MalformedInbound { index: u64, source: MessageError },
    /// An inbound response targeted a Job ID that has never been bound.
    UnknownJob {
        index: u64,
        emsg: EMsg,
        job: WireJobId,
    },
    /// An inbound response repeated a Job ID that already completed.
    DuplicateResponse {
        index: u64,
        emsg: EMsg,
        job: WireJobId,
    },
    /// The outbound replay payload could not be decoded as a CM message.
    MalformedOutbound { index: u64, source: MessageError },
    /// The outbound request metadata did not match its encoded CM message.
    OutboundMetadataMismatch {
        index: u64,
        expected: EMsg,
        actual: EMsg,
    },
    /// The outbound request Job ID did not match the encoded source Job ID.
    OutboundJobMismatch {
        index: u64,
        expected: WireJobId,
        actual: WireJobId,
    },
    /// A new outbound request attempted to reuse a completed wire Job ID.
    DuplicateRequestJob { index: u64, job: WireJobId },
    /// The caller tried to finish while replay records remained.
    RemainingRecords { remaining: u64 },
    /// The caller tried to finish while requests were still pending.
    PendingRequests { count: u64 },
    /// The underlying bounded message router rejected an operation.
    Router(RouteError),
    /// A bounded collection could not reserve the requested capacity.
    AllocationFailed,
    /// A record position or counter could not be advanced safely.
    ArithmeticOverflow,
}

/// Collision-free name for re-exporting this driver error alongside the log codec's existing
/// [`super::ReplayError`].
pub type ReplayDriverError = ReplayError;

impl fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exhausted { index } => {
                write!(formatter, "replay has no record at position {index}")
            }
            Self::WrongDirection {
                index,
                expected,
                actual,
            } => write!(
                formatter,
                "replay record {index} has direction {actual:?}, expected {expected:?}"
            ),
            Self::PayloadMismatch {
                index,
                expected_len,
                actual_len,
                first_difference,
            } => write!(
                formatter,
                "outbound replay payload at record {index} differs at byte {first_difference} ({actual_len} actual bytes, {expected_len} expected bytes)"
            ),
            Self::MalformedInbound { index, source } => {
                write!(formatter, "inbound replay record {index} is malformed: {source}")
            }
            Self::UnknownJob { index, emsg, job } => write!(
                formatter,
                "inbound replay record {index} for message {emsg} targets unknown Job ID {job}"
            ),
            Self::DuplicateResponse { index, emsg, job } => write!(
                formatter,
                "inbound replay record {index} for message {emsg} repeats completed Job ID {job}"
            ),
            Self::MalformedOutbound { index, source } => {
                write!(formatter, "outbound replay record {index} is malformed: {source}")
            }
            Self::OutboundMetadataMismatch {
                index,
                expected,
                actual,
            } => write!(
                formatter,
                "outbound replay record {index} declares message {expected}, encoded message is {actual}"
            ),
            Self::OutboundJobMismatch {
                index,
                expected,
                actual,
            } => write!(
                formatter,
                "outbound replay record {index} declares Job ID {expected}, encoded source Job ID is {actual}"
            ),
            Self::DuplicateRequestJob { index, job } => write!(
                formatter,
                "outbound replay record {index} reuses completed Job ID {job}"
            ),
            Self::RemainingRecords { remaining } => {
                write!(formatter, "replay has {remaining} remaining record(s)")
            }
            Self::PendingRequests { count } => {
                write!(formatter, "replay has {count} pending request(s)")
            }
            Self::Router(source) => write!(formatter, "replay router rejected an operation: {source}"),
            Self::AllocationFailed => formatter.write_str("replay driver allocation failed"),
            Self::ArithmeticOverflow => formatter.write_str("replay driver arithmetic overflowed"),
        }
    }
}

impl std::error::Error for ReplayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::MalformedOutbound { source, .. } => Some(source),
            Self::MalformedInbound { source, .. } => Some(source),
            Self::Router(source) => Some(source),
            _ => None,
        }
    }
}

impl From<RouteError> for ReplayError {
    fn from(value: RouteError) -> Self {
        Self::Router(value)
    }
}

/// A deterministic driver over a borrowed [`ReplayLog`].
///
/// Outbound calls validate and consume one outbound record, register the supplied message number,
/// and bind its supplied wire Job ID. Inbound calls decode and route one inbound record. Failed
/// operations do not advance the record cursor.
pub struct ReplayDriver<'a> {
    log: &'a ReplayLog,
    cursor: usize,
    router: MessageRouter,
    legacy_header: LegacyHeaderKind,
    message_limits: MessageLimits,
    completed_jobs: Vec<WireJobId>,
}

impl fmt::Debug for ReplayDriver<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplayDriver")
            .field("position", &self.cursor)
            .field("record_count", &self.log.records().len())
            .field("pending_count", &self.router.pending_len())
            .field("unsolicited_count", &self.router.unsolicited_len())
            .field("completed_count", &self.completed_jobs.len())
            .field("legacy_header", &self.legacy_header)
            .field("message_limits", &self.message_limits)
            .finish()
    }
}

impl<'a> ReplayDriver<'a> {
    /// Creates a driver with bounded routing and caller-selected legacy message decoding.
    pub fn new(
        log: &'a ReplayLog,
        router_limits: RouterLimits,
        legacy_header: LegacyHeaderKind,
        message_limits: MessageLimits,
    ) -> Result<Self, ReplayError> {
        Ok(Self {
            log,
            cursor: 0,
            router: MessageRouter::new(router_limits)?,
            legacy_header,
            message_limits,
            completed_jobs: Vec::new(),
        })
    }

    /// Returns the zero-based position of the next record, or an arithmetic error if it cannot fit
    /// in the public counter type.
    pub fn position(&self) -> Result<u64, ReplayError> {
        u64::try_from(self.cursor).map_err(|_| ReplayError::ArithmeticOverflow)
    }

    /// Returns the number of records that have not yet been consumed.
    pub fn remaining_records(&self) -> Result<u64, ReplayError> {
        let remaining = self
            .log
            .records()
            .len()
            .checked_sub(self.cursor)
            .ok_or(ReplayError::ArithmeticOverflow)?;
        u64::try_from(remaining).map_err(|_| ReplayError::ArithmeticOverflow)
    }

    /// Returns the number of requests currently waiting for a routed response.
    pub fn pending_len(&self) -> usize {
        self.router.pending_len()
    }

    /// Returns the number of retained unsolicited messages.
    pub fn unsolicited_len(&self) -> usize {
        self.router.unsolicited_len()
    }

    /// Returns the oldest retained unsolicited message.
    pub fn poll_unsolicited(&mut self) -> Option<UnsolicitedMessage> {
        self.router.poll_unsolicited()
    }

    /// Verifies and consumes the next outbound record, then registers and binds its request.
    pub fn send_outbound(
        &mut self,
        request: ReplayRequest,
        payload: &[u8],
    ) -> Result<RequestId, ReplayError> {
        let (index, next_cursor, expected_payload) =
            next_record(self.log, self.cursor, ReplayDirection::Outbound)?;
        if expected_payload != payload {
            let common_len = expected_payload.len().min(payload.len());
            let first_difference = expected_payload[..common_len]
                .iter()
                .zip(&payload[..common_len])
                .position(|(expected_byte, actual_byte)| expected_byte != actual_byte)
                .unwrap_or(common_len);
            return Err(ReplayError::PayloadMismatch {
                index,
                expected_len: u64::try_from(expected_payload.len())
                    .map_err(|_| ReplayError::ArithmeticOverflow)?,
                actual_len: u64::try_from(payload.len())
                    .map_err(|_| ReplayError::ArithmeticOverflow)?,
                first_difference: u64::try_from(first_difference)
                    .map_err(|_| ReplayError::ArithmeticOverflow)?,
            });
        }

        let encoded = decode_message(expected_payload, self.legacy_header, self.message_limits)
            .map_err(|source| ReplayError::MalformedOutbound { index, source })?;
        if encoded.emsg != request.emsg {
            return Err(ReplayError::OutboundMetadataMismatch {
                index,
                expected: request.emsg,
                actual: encoded.emsg,
            });
        }
        let actual_job = message_source_job(&encoded);
        if actual_job != request.job {
            return Err(ReplayError::OutboundJobMismatch {
                index,
                expected: request.job,
                actual: actual_job,
            });
        }
        if self.completed_jobs.contains(&request.job) {
            return Err(ReplayError::DuplicateRequestJob {
                index,
                job: request.job,
            });
        }

        let request_id = self.router.register(request.emsg)?;
        if let Err(error) = self.router.bind_job(request_id, request.job) {
            // A failed bind leaves the newly registered request in the router. Roll it back so a
            // caller can inspect or retry the same record without hidden pending state.
            let _ = self.router.cancel(request_id);
            return Err(error.into());
        }
        self.cursor = next_cursor;
        Ok(request_id)
    }

    /// Decodes, routes, and consumes the next inbound record.
    pub fn receive_inbound(&mut self) -> Result<RouteOutcome, ReplayError> {
        let (index, next_cursor, payload) =
            next_record(self.log, self.cursor, ReplayDirection::Inbound)?;
        let message = decode_message(payload, self.legacy_header, self.message_limits)
            .map_err(|source| ReplayError::MalformedInbound { index, source })?;
        let target_job = message_target_job(&message);
        let is_response =
            !target_job.is_none() && message.emsg.value() != super::message_ids::CLIENT_HEARTBEAT;
        if is_response && self.completed_jobs.contains(&target_job) {
            return Err(ReplayError::DuplicateResponse {
                index,
                emsg: message.emsg,
                job: target_job,
            });
        }

        if is_response {
            self.completed_jobs
                .try_reserve(1)
                .map_err(|_| ReplayError::AllocationFailed)?;
        }

        let outcome = match self.router.route(message) {
            Ok(outcome) => outcome,
            Err(RouteError::Heartbeat(source)) => {
                return Err(ReplayError::MalformedInbound { index, source });
            }
            Err(RouteError::UnknownJob { emsg, job }) => {
                return Err(ReplayError::UnknownJob { index, emsg, job });
            }
            Err(error) => return Err(ReplayError::Router(error)),
        };

        if let RouteOutcome::Completed { target_job, .. } = &outcome {
            self.completed_jobs.push(*target_job);
        }
        self.cursor = next_cursor;
        Ok(outcome)
    }

    /// Verifies that all records and all registered requests have been completed.
    pub fn finish(&self) -> Result<(), ReplayError> {
        let remaining = self.remaining_records()?;
        if remaining != 0 {
            return Err(ReplayError::RemainingRecords { remaining });
        }
        let count = u64::try_from(self.router.pending_len())
            .map_err(|_| ReplayError::ArithmeticOverflow)?;
        if count != 0 {
            return Err(ReplayError::PendingRequests { count });
        }
        Ok(())
    }
}

fn next_record(
    log: &ReplayLog,
    cursor: usize,
    expected: ReplayDirection,
) -> Result<(u64, usize, &[u8]), ReplayError> {
    let index = u64::try_from(cursor).map_err(|_| ReplayError::ArithmeticOverflow)?;
    let record = log
        .records()
        .get(cursor)
        .ok_or(ReplayError::Exhausted { index })?;
    if record.direction != expected {
        return Err(ReplayError::WrongDirection {
            index,
            expected,
            actual: record.direction,
        });
    }
    let next_cursor = cursor
        .checked_add(1)
        .ok_or(ReplayError::ArithmeticOverflow)?;
    Ok((index, next_cursor, &record.payload))
}

fn message_target_job(message: &Message<'_>) -> WireJobId {
    match &message.header {
        MessageHeader::Basic(header) => header.target_job,
        MessageHeader::Extended(header) => header.target_job,
        MessageHeader::Protobuf { fields, .. } => fields.target_job,
    }
}

fn message_source_job(message: &Message<'_>) -> WireJobId {
    match &message.header {
        MessageHeader::Basic(header) => header.source_job,
        MessageHeader::Extended(header) => header.source_job,
        MessageHeader::Protobuf { fields, .. } => fields.source_job,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        encode_basic_message, encode_extended_message, BasicHeader, ExtendedHeader, MessageError,
        ReplayLimits, ReplayRecord,
    };

    fn message_limits() -> MessageLimits {
        MessageLimits {
            max_body_bytes: 64,
            max_header_bytes: 64,
            max_message_bytes: 256,
            max_proto_fields: 16,
            max_proto_field_bytes: 32,
        }
    }

    fn replay_limits() -> ReplayLimits {
        ReplayLimits {
            max_records: 8,
            max_record_bytes: 256,
            max_total_bytes: 2_048,
        }
    }

    fn router_limits() -> RouterLimits {
        RouterLimits {
            max_pending: 4,
            max_unsolicited: 4,
            max_body_bytes: 64,
        }
    }

    fn basic_message(
        emsg: EMsg,
        target_job: WireJobId,
        source_job: WireJobId,
        body: &[u8],
    ) -> Vec<u8> {
        encode_basic_message(
            emsg,
            BasicHeader {
                target_job,
                source_job,
            },
            body,
            message_limits(),
        )
        .unwrap()
    }

    fn log(records: impl IntoIterator<Item = ReplayRecord>) -> ReplayLog {
        let limits = replay_limits();
        let mut log = ReplayLog::new(limits).unwrap();
        for record in records {
            log.push(record, limits).unwrap();
        }
        log
    }

    fn driver(log: &ReplayLog) -> ReplayDriver<'_> {
        ReplayDriver::new(
            log,
            router_limits(),
            LegacyHeaderKind::Basic,
            message_limits(),
        )
        .unwrap()
    }

    #[test]
    fn happy_path_registers_binds_routes_and_finishes() {
        let job = WireJobId::new(41);
        let request = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON),
            WireJobId::NONE,
            job,
            b"synthetic-request",
        );
        let response = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            job,
            WireJobId::new(42),
            b"synthetic-response",
        );
        let log = log([
            ReplayRecord {
                direction: ReplayDirection::Outbound,
                payload: request.clone(),
            },
            ReplayRecord {
                direction: ReplayDirection::Inbound,
                payload: response,
            },
        ]);
        let mut driver = driver(&log);

        assert_eq!(
            driver
                .send_outbound(
                    ReplayRequest {
                        emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                        job,
                    },
                    &request,
                )
                .unwrap(),
            RequestId::new(1)
        );
        assert_eq!(driver.pending_len(), 1);
        assert_eq!(
            driver.receive_inbound().unwrap(),
            RouteOutcome::Completed {
                request_id: RequestId::new(1),
                request_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                response_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                source_job: WireJobId::new(42),
                target_job: job,
                body: b"synthetic-response".to_vec(),
            }
        );
        assert_eq!(driver.position().unwrap(), 2);
        assert_eq!(driver.remaining_records().unwrap(), 0);
        assert_eq!(driver.pending_len(), 0);
        driver.finish().unwrap();
    }

    #[test]
    fn caller_selected_extended_header_is_used_for_inbound_records() {
        let job = WireJobId::new(43);
        let outbound = encode_extended_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON),
            ExtendedHeader {
                source_job: job,
                ..ExtendedHeader::default()
            },
            b"synthetic-outbound",
            message_limits(),
        )
        .unwrap();
        let response = encode_extended_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            ExtendedHeader {
                target_job: job,
                source_job: WireJobId::new(44),
                steam_id: 45,
                session_id: 46,
            },
            b"extended-response",
            message_limits(),
        )
        .unwrap();
        let log = log([
            ReplayRecord {
                direction: ReplayDirection::Outbound,
                payload: outbound.clone(),
            },
            ReplayRecord {
                direction: ReplayDirection::Inbound,
                payload: response,
            },
        ]);
        let mut driver = ReplayDriver::new(
            &log,
            router_limits(),
            LegacyHeaderKind::Extended,
            message_limits(),
        )
        .unwrap();
        driver
            .send_outbound(
                ReplayRequest {
                    emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                    job,
                },
                &outbound,
            )
            .unwrap();
        assert_eq!(
            driver.receive_inbound().unwrap(),
            RouteOutcome::Completed {
                request_id: RequestId::new(1),
                request_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                response_emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                source_job: WireJobId::new(44),
                target_job: job,
                body: b"extended-response".to_vec(),
            }
        );
        driver.finish().unwrap();
    }

    #[test]
    fn outbound_payload_mismatch_is_exact_and_redacted() {
        let expected = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON),
            WireJobId::NONE,
            WireJobId::new(7),
            b"synthetic-redaction-bytes",
        );
        let mut actual = expected.clone();
        let last = actual.len().checked_sub(1).unwrap();
        actual[last] ^= 1;
        let log = log([ReplayRecord {
            direction: ReplayDirection::Outbound,
            payload: expected.clone(),
        }]);
        let mut driver = driver(&log);

        let error = driver
            .send_outbound(
                ReplayRequest {
                    emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                    job: WireJobId::new(7),
                },
                &actual,
            )
            .unwrap_err();
        assert_eq!(
            error,
            ReplayError::PayloadMismatch {
                index: 0,
                expected_len: u64::try_from(expected.len()).unwrap(),
                actual_len: u64::try_from(actual.len()).unwrap(),
                first_difference: u64::try_from(last).unwrap(),
            }
        );
        assert_eq!(driver.position().unwrap(), 0);
        assert!(!format!("{error:?}").contains("synthetic-redaction-bytes"));
        assert!(!error.to_string().contains("synthetic-redaction-bytes"));
    }

    #[test]
    fn outbound_job_must_match_encoded_source_job() {
        let payload = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON),
            WireJobId::NONE,
            WireJobId::new(7),
            b"request",
        );
        let log = log([ReplayRecord {
            direction: ReplayDirection::Outbound,
            payload: payload.clone(),
        }]);
        let mut driver = driver(&log);

        assert_eq!(
            driver
                .send_outbound(
                    ReplayRequest {
                        emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                        job: WireJobId::new(8),
                    },
                    &payload,
                )
                .unwrap_err(),
            ReplayError::OutboundJobMismatch {
                index: 0,
                expected: WireJobId::new(8),
                actual: WireJobId::new(7),
            }
        );
        assert_eq!(driver.position().unwrap(), 0);
        assert_eq!(driver.pending_len(), 0);
    }

    #[test]
    fn direction_must_match_the_operation() {
        let inbound = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            WireJobId::new(9),
            WireJobId::new(10),
            b"inbound",
        );
        let inbound_log = log([ReplayRecord {
            direction: ReplayDirection::Inbound,
            payload: inbound,
        }]);
        let mut outbound_driver = driver(&inbound_log);
        let error = outbound_driver
            .send_outbound(
                ReplayRequest {
                    emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                    job: WireJobId::new(9),
                },
                b"not-used",
            )
            .unwrap_err();
        assert_eq!(
            error,
            ReplayError::WrongDirection {
                index: 0,
                expected: ReplayDirection::Outbound,
                actual: ReplayDirection::Inbound,
            }
        );
        assert_eq!(outbound_driver.position().unwrap(), 0);

        let outbound_log = log([ReplayRecord {
            direction: ReplayDirection::Outbound,
            payload: b"synthetic-outbound".to_vec(),
        }]);
        let mut inbound_driver = driver(&outbound_log);
        assert_eq!(
            inbound_driver.receive_inbound(),
            Err(ReplayError::WrongDirection {
                index: 0,
                expected: ReplayDirection::Inbound,
                actual: ReplayDirection::Outbound,
            })
        );
        assert_eq!(inbound_driver.position().unwrap(), 0);
    }

    #[test]
    fn malformed_inbound_is_wrapped_without_payload() {
        let payload = EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE)
            .to_wire()
            .to_le_bytes()
            .to_vec();
        let log = log([ReplayRecord {
            direction: ReplayDirection::Inbound,
            payload,
        }]);
        let mut driver = driver(&log);
        let error = driver.receive_inbound().unwrap_err();
        assert_eq!(
            error,
            ReplayError::MalformedInbound {
                index: 0,
                source: MessageError::Truncated {
                    needed: 20,
                    available: 4,
                },
            }
        );
        assert_eq!(driver.position().unwrap(), 0);
    }

    #[test]
    fn unknown_job_is_typed_and_duplicate_response_is_distinguished() {
        let unknown_job = WireJobId::new(99);
        let unknown = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            unknown_job,
            WireJobId::new(100),
            b"unknown",
        );
        let unknown_log = log([ReplayRecord {
            direction: ReplayDirection::Inbound,
            payload: unknown,
        }]);
        let mut unknown_driver = driver(&unknown_log);
        assert_eq!(
            unknown_driver.receive_inbound(),
            Err(ReplayError::UnknownJob {
                index: 0,
                emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                job: unknown_job,
            })
        );

        let job = WireJobId::new(101);
        let request = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON),
            WireJobId::NONE,
            job,
            b"request",
        );
        let response = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            job,
            WireJobId::new(102),
            b"response",
        );
        let duplicate_log = log([
            ReplayRecord {
                direction: ReplayDirection::Outbound,
                payload: request.clone(),
            },
            ReplayRecord {
                direction: ReplayDirection::Inbound,
                payload: response.clone(),
            },
            ReplayRecord {
                direction: ReplayDirection::Inbound,
                payload: response,
            },
        ]);
        let mut duplicate_driver = driver(&duplicate_log);
        duplicate_driver
            .send_outbound(
                ReplayRequest {
                    emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                    job,
                },
                &request,
            )
            .unwrap();
        duplicate_driver.receive_inbound().unwrap();
        assert_eq!(
            duplicate_driver.receive_inbound(),
            Err(ReplayError::DuplicateResponse {
                index: 2,
                emsg: EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
                job,
            })
        );
        assert_eq!(duplicate_driver.position().unwrap(), 2);
    }

    #[test]
    fn exhausted_and_unfinished_replays_are_typed() {
        let job = WireJobId::new(111);
        let request = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON),
            WireJobId::NONE,
            job,
            b"request",
        );
        let response = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON_RESPONSE),
            job,
            WireJobId::new(112),
            b"response",
        );
        let log = log([
            ReplayRecord {
                direction: ReplayDirection::Outbound,
                payload: request.clone(),
            },
            ReplayRecord {
                direction: ReplayDirection::Inbound,
                payload: response,
            },
        ]);
        let mut driver = driver(&log);
        driver
            .send_outbound(
                ReplayRequest {
                    emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                    job,
                },
                &request,
            )
            .unwrap();
        assert_eq!(
            driver.finish(),
            Err(ReplayError::RemainingRecords { remaining: 1 })
        );
        driver.receive_inbound().unwrap();
        assert_eq!(
            driver.receive_inbound(),
            Err(ReplayError::Exhausted { index: 2 })
        );
        driver.finish().unwrap();
    }

    #[test]
    fn finishing_with_only_a_pending_request_is_not_success() {
        let job = WireJobId::new(121);
        let request = basic_message(
            EMsg::new(crate::message_ids::CLIENT_LOGON),
            WireJobId::NONE,
            job,
            b"request",
        );
        let log = log([ReplayRecord {
            direction: ReplayDirection::Outbound,
            payload: request.clone(),
        }]);
        let mut driver = driver(&log);
        driver
            .send_outbound(
                ReplayRequest {
                    emsg: EMsg::new(crate::message_ids::CLIENT_LOGON),
                    job,
                },
                &request,
            )
            .unwrap();
        assert_eq!(
            driver.finish(),
            Err(ReplayError::PendingRequests { count: 1 })
        );
    }
}
