use super::{
    BasicHeader, EMsg, LegacyHeaderKind, MessageError, MessageLimits, MessageRouter, ProtoError,
    ProtoHeaderFields, ProtoLimits, RouteError, RouteOutcome, TypedCmMessage,
};
use sc_proto::{ClientServiceMethodLegacy, ClientServiceMethodLegacyResponse, ProtoMessage};
use std::fmt;

/// The small set of legacy EMsg families whose wire semantics are owned here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyMessageKind {
    ClientHello,
    ClientLogon,
    ClientLogonResponse,
    ClientHeartbeat,
    ClientLoggedOff,
    ClientGetDepotDecryptionKey,
    ClientGetDepotDecryptionKeyResponse,
    ClientGetLicenses,
    ServiceMethod,
    ServiceMethodResponse,
    Unknown,
}

impl LegacyMessageKind {
    pub const fn classify(emsg: EMsg) -> Self {
        match emsg.value() {
            super::message_ids::CLIENT_HELLO => Self::ClientHello,
            super::message_ids::CLIENT_LOGON => Self::ClientLogon,
            super::message_ids::CLIENT_LOGON_RESPONSE => Self::ClientLogonResponse,
            super::message_ids::CLIENT_HEARTBEAT => Self::ClientHeartbeat,
            super::message_ids::CLIENT_LOGGED_OFF => Self::ClientLoggedOff,
            super::message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY => {
                Self::ClientGetDepotDecryptionKey
            }
            super::message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE => {
                Self::ClientGetDepotDecryptionKeyResponse
            }
            super::message_ids::CLIENT_GET_LICENSES => Self::ClientGetLicenses,
            super::message_ids::CLIENT_SERVICE_METHOD_LEGACY => Self::ServiceMethod,
            super::message_ids::CLIENT_SERVICE_METHOD_LEGACY_RESPONSE => {
                Self::ServiceMethodResponse
            }
            _ => Self::Unknown,
        }
    }
}

/// A bounded legacy service-method invocation. The method payload stays schema-neutral.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacyServiceMethod {
    pub method_name: String,
    pub serialized_method: Vec<u8>,
    pub is_notification: bool,
}

/// A bounded legacy service-method response.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacyServiceMethodResponse {
    pub method_name: String,
    pub serialized_method_response: Vec<u8>,
}

/// A decoded dispatch result that separates protocol family from typed body handling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DispatchedMessage {
    Typed(TypedCmMessage),
    LegacyClientGetLicenses {
        header: BasicHeader,
    },
    LegacyServiceMethod {
        message: LegacyServiceMethod,
        header: ProtoHeaderFields,
    },
    LegacyServiceMethodResponse {
        message: LegacyServiceMethodResponse,
        header: ProtoHeaderFields,
    },
}

#[derive(Debug)]
pub enum DispatchError {
    Message(MessageError),
    Proto(ProtoError),
    Typed(super::TypedMessageError),
    MissingMethodName,
    InvalidMethodResponse { expected: String, actual: String },
    BasicHeaderRequired { emsg: EMsg },
    InvalidLegacyBody { emsg: EMsg, actual: u64 },
    Route(RouteError),
}

impl fmt::Display for DispatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(error) => error.fmt(formatter),
            Self::Proto(error) => error.fmt(formatter),
            Self::Typed(error) => error.fmt(formatter),
            Self::MissingMethodName => formatter.write_str("legacy service method name is missing"),
            Self::InvalidMethodResponse { expected, actual } => {
                write!(
                    formatter,
                    "service method response {actual} does not match {expected}"
                )
            }
            Self::BasicHeaderRequired { emsg } => {
                write!(formatter, "legacy message {emsg} requires a basic header")
            }
            Self::InvalidLegacyBody { emsg, actual } => {
                write!(formatter, "legacy message {emsg} has body length {actual}")
            }
            Self::Route(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for DispatchError {}

impl From<MessageError> for DispatchError {
    fn from(value: MessageError) -> Self {
        Self::Message(value)
    }
}

impl From<ProtoError> for DispatchError {
    fn from(value: ProtoError) -> Self {
        Self::Proto(value)
    }
}

impl From<super::TypedMessageError> for DispatchError {
    fn from(value: super::TypedMessageError) -> Self {
        Self::Typed(value)
    }
}

impl From<RouteError> for DispatchError {
    fn from(value: RouteError) -> Self {
        Self::Route(value)
    }
}

/// Decodes the known legacy service-method envelopes or the existing typed protobuf family.
pub fn dispatch_message(
    input: &[u8],
    legacy_header: LegacyHeaderKind,
    message_limits: MessageLimits,
    proto_limits: ProtoLimits,
    max_multi_depth: u32,
) -> Result<DispatchedMessage, DispatchError> {
    let message = super::decode_message(input, legacy_header, message_limits)?;
    match LegacyMessageKind::classify(message.emsg) {
        LegacyMessageKind::ServiceMethod => {
            let header = proto_header(&message.header)?;
            let body = ClientServiceMethodLegacy::decode(message.body, proto_limits)?;
            let method_name = body.method_name.ok_or(DispatchError::MissingMethodName)?;
            Ok(DispatchedMessage::LegacyServiceMethod {
                message: LegacyServiceMethod {
                    method_name,
                    serialized_method: body.serialized_method.unwrap_or_default(),
                    is_notification: body.is_notification.unwrap_or(false),
                },
                header,
            })
        }
        LegacyMessageKind::ServiceMethodResponse => {
            let header = proto_header(&message.header)?;
            let body = ClientServiceMethodLegacyResponse::decode(message.body, proto_limits)?;
            let method_name = body.method_name.ok_or(DispatchError::MissingMethodName)?;
            Ok(DispatchedMessage::LegacyServiceMethodResponse {
                message: LegacyServiceMethodResponse {
                    method_name,
                    serialized_method_response: body.serialized_method_response.unwrap_or_default(),
                },
                header,
            })
        }
        LegacyMessageKind::ClientGetLicenses => {
            let super::MessageHeader::Basic(header) = message.header else {
                return Err(DispatchError::BasicHeaderRequired { emsg: message.emsg });
            };
            if !message.body.is_empty() {
                return Err(DispatchError::InvalidLegacyBody {
                    emsg: message.emsg,
                    actual: u64::try_from(message.body.len())
                        .map_err(|_| DispatchError::Proto(ProtoError::ArithmeticOverflow))?,
                });
            }
            Ok(DispatchedMessage::LegacyClientGetLicenses { header })
        }
        _ => Ok(DispatchedMessage::Typed(super::decode_typed_message(
            input,
            legacy_header,
            message_limits,
            proto_limits,
            max_multi_depth,
        )?)),
    }
}

fn proto_header(header: &super::MessageHeader<'_>) -> Result<ProtoHeaderFields, DispatchError> {
    match header {
        super::MessageHeader::Protobuf { fields, .. } => Ok(fields.clone()),
        _ => Err(DispatchError::Message(MessageError::ProtobufHeaderRequired)),
    }
}

/// Routes a dispatched message through the regular bounded Job/heartbeat router.
pub fn route_dispatched(
    input: &[u8],
    legacy_header: LegacyHeaderKind,
    message_limits: MessageLimits,
    router: &mut MessageRouter,
) -> Result<RouteOutcome, DispatchError> {
    let message = super::decode_message(input, legacy_header, message_limits)?;
    router.route(message).map_err(Into::into)
}

/// Validates that a service response method matches a request method.
pub fn validate_service_method_response(
    request: &LegacyServiceMethod,
    response: &LegacyServiceMethodResponse,
) -> Result<(), DispatchError> {
    if request.method_name != response.method_name {
        return Err(DispatchError::InvalidMethodResponse {
            expected: request.method_name.clone(),
            actual: response.method_name.clone(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{encode_basic_message, encode_protobuf_message_with_header, WireJobId};

    fn limits() -> (MessageLimits, ProtoLimits) {
        (
            MessageLimits {
                max_body_bytes: 1024,
                max_header_bytes: 256,
                max_message_bytes: 2048,
                max_proto_fields: 32,
                max_proto_field_bytes: 128,
            },
            ProtoLimits {
                max_message_bytes: 1024,
                max_field_bytes: 256,
                max_fields: 32,
                max_repeated_items: 8,
                max_multi_messages: 4,
            },
        )
    }

    #[test]
    fn dispatches_opaque_legacy_service_method_and_checks_response_identity() {
        let (message_limits, proto_limits) = limits();
        assert_eq!(
            super::super::message_ids::CLIENT_SERVICE_METHOD_LEGACY,
            5_594
        );
        assert_eq!(
            super::super::message_ids::CLIENT_SERVICE_METHOD_LEGACY_RESPONSE,
            5_595
        );
        assert_eq!(
            EMsg::new(super::super::message_ids::CLIENT_SERVICE_METHOD_LEGACY)
                .with_protobuf(true)
                .to_wire(),
            super::super::EMSG_PROTOBUF_FLAG | 5_594
        );
        assert_eq!(
            EMsg::new(super::super::message_ids::CLIENT_SERVICE_METHOD_LEGACY_RESPONSE)
                .with_protobuf(true)
                .to_wire(),
            super::super::EMSG_PROTOBUF_FLAG | 5_595
        );
        let request_body = ClientServiceMethodLegacy {
            method_name: Some("Content.Test".into()),
            serialized_method: Some(vec![1, 2, 3]),
            is_notification: Some(false),
        }
        .encode(proto_limits)
        .unwrap();
        let request = encode_protobuf_message_with_header(
            EMsg::new(super::super::message_ids::CLIENT_SERVICE_METHOD_LEGACY),
            &ProtoHeaderFields {
                source_job: WireJobId::new(9),
                ..ProtoHeaderFields::default()
            },
            &request_body,
            message_limits,
        )
        .unwrap();
        let DispatchedMessage::LegacyServiceMethod { message, .. } = dispatch_message(
            &request,
            LegacyHeaderKind::Basic,
            message_limits,
            proto_limits,
            2,
        )
        .unwrap() else {
            panic!("expected legacy service method")
        };
        assert_eq!(message.method_name, "Content.Test");
        assert_eq!(message.serialized_method, vec![1, 2, 3]);
        assert!(!message.is_notification);
        let response = LegacyServiceMethodResponse {
            method_name: "Content.Test".into(),
            serialized_method_response: vec![4],
        };
        validate_service_method_response(&message, &response).unwrap();
    }

    #[test]
    fn rejects_mismatched_service_method_identity() {
        let request = LegacyServiceMethod {
            method_name: "Content.Test".into(),
            serialized_method: Vec::new(),
            is_notification: false,
        };
        let response = LegacyServiceMethodResponse {
            method_name: "Content.Other".into(),
            serialized_method_response: Vec::new(),
        };
        assert!(matches!(
            validate_service_method_response(&request, &response),
            Err(DispatchError::InvalidMethodResponse { .. })
        ));
    }

    #[test]
    fn dispatches_empty_legacy_license_request_and_rejects_body() {
        let (message_limits, proto_limits) = limits();
        let request = encode_basic_message(
            EMsg::new(crate::message_ids::CLIENT_GET_LICENSES),
            crate::BasicHeader {
                source_job: WireJobId::new(9),
                ..crate::BasicHeader::default()
            },
            &[],
            message_limits,
        )
        .unwrap();
        let DispatchedMessage::LegacyClientGetLicenses { header } = dispatch_message(
            &request,
            LegacyHeaderKind::Basic,
            message_limits,
            proto_limits,
            2,
        )
        .unwrap() else {
            panic!("expected legacy license request")
        };
        assert_eq!(header.source_job, WireJobId::new(9));

        let with_body = encode_basic_message(
            EMsg::new(crate::message_ids::CLIENT_GET_LICENSES),
            crate::BasicHeader::default(),
            &[1],
            message_limits,
        )
        .unwrap();
        assert!(matches!(
            dispatch_message(
                &with_body,
                LegacyHeaderKind::Basic,
                message_limits,
                proto_limits,
                2,
            ),
            Err(DispatchError::InvalidLegacyBody { .. })
        ));
    }
}
