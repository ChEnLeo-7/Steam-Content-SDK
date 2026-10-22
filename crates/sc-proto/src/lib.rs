//! Independently maintained, bounded protobuf types for the first Steam content slice.
//!
//! The upstream `.proto` files are pinned by `tools/schema/schema-lock.json`. This crate keeps the
//! Rust wire model independent from SteamKit's generated C# and intentionally exposes only the
//! messages needed by CM/session bootstrap and content manifests. Approved authentication schema
//! field metadata is generated reproducibly; the bounded wire codec remains independently maintained
//! while full generated message coverage is developed.

#![forbid(unsafe_code)]

use sha1::{Digest, Sha1};
use std::fmt;
use std::io::Read;

mod community;

mod player;

mod published_file;
mod published_file_state;
mod published_file_vote;

pub use published_file_vote::{
    PublishedFileGetUserVoteSummaryRequest, PublishedFileGetUserVoteSummaryResponse,
    PublishedFileVoteSummary,
};

mod published_file_relationship;

pub mod generated {
    pub mod authentication;
}

mod authentication;
pub use authentication::*;
mod authentication_access_token;
pub use authentication_access_token::{
    GenerateAccessTokenForAppRequest, GenerateAccessTokenForAppResponse,
    MAX_AUTH_ACCESS_TOKEN_BYTES,
};

pub use community::{
    CommunityComment, CommunityGetCommentThreadRequest, CommunityGetCommentThreadResponse,
    CommunityPostCommentToThreadRequest, CommunityPostCommentToThreadResponse,
    COMMENT_THREAD_FEATURE2_PUBLISHED_FILE, COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
};

/// The player family's bounded codecs (ADR 0032). Hand-written constants trace to the locked
/// `steam/steammessages_player.steamclient.proto`, exactly as the community read's do.
pub use player::{
    PlayerAccountPublicData, PlayerGetOwnedGamesRequest, PlayerGetOwnedGamesResponse,
    PlayerGetPlayerLinkDetailsRequest, PlayerGetPlayerLinkDetailsResponse, PlayerLinkDetails,
    PlayerOwnedGame,
};

/// Builds the bounded Steam `MessageObject` machine identity used by `CMsgClientLogon.machine_id`.
///
/// The seed is host-owned and should be stable for one installation. The codec is independently
/// authored: it emits the three current machine leaves and does not inspect host hardware.
pub use published_file::{
    PublishedFileCanSubscribeRequest, PublishedFileCanSubscribeResponse, PublishedFileChild,
    PublishedFileDateRange, PublishedFileDetails, PublishedFileGetDetailsRequest,
    PublishedFileGetDetailsResponse, PublishedFileGetUserFilesRequest,
    PublishedFileGetUserFilesResponse, PublishedFileQueryFilesRequest,
    PublishedFileQueryFilesResponse, PublishedFileResultFields, PublishedFileSubscribeRequest,
    PublishedFileTag, PublishedFileTagGroup, PublishedFileUserFilesType,
    QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE,
    QUERY_TYPE_FAVORITED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE,
    QUERY_TYPE_RANKED_BY_LAST_UPDATED_DATE, QUERY_TYPE_RANKED_BY_PUBLICATION_DATE,
    QUERY_TYPE_RANKED_BY_TEXT_SEARCH, QUERY_TYPE_RANKED_BY_TOTAL_UNIQUE_SUBSCRIPTIONS,
    QUERY_TYPE_RANKED_BY_TREND, QUERY_TYPE_RANKED_BY_VOTE, QUERY_TYPE_RANKED_BY_VOTES_UP,
};

/// The published-file service's app-relationship codecs: the calls behind the favourite mutation. Their
/// field numbers are hand-written because `tools/schema/generator-lock.json` selects neither message, so
/// each constant traces to the locked `steam/steammessages_publishedfile.steamclient.proto` by hand.
pub use published_file_relationship::{PublishedFileAppRelationshipRequest, FAVORITE_RELATIONSHIP};
pub use published_file_state::{
    PublishedFileAppRelationship, PublishedFileAppRelationshipsRequest,
    PublishedFileAppRelationshipsResponse, PublishedFileSubscriptionList,
    PublishedFileSubscriptionListRequest, PublishedFileSubscriptionListResponse,
    FAVORITES_LIST_TYPE, SUBSCRIPTION_LIST_TYPE,
};

pub fn synthetic_machine_id(seed: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(160);
    output.push(0);
    output.extend_from_slice(b"MessageObject\0");
    for key in ["BB3", "FF2", "3B3"] {
        output.push(1);
        output.extend_from_slice(key.as_bytes());
        output.push(0);
        let mut hasher = Sha1::new();
        hasher.update(seed);
        hasher.update([0]);
        hasher.update(key.as_bytes());
        let digest = hasher.finalize();
        for byte in digest {
            output.extend_from_slice(format!("{byte:02x}").as_bytes());
        }
        output.push(0);
    }
    output.extend_from_slice(&[8, 8]);
    output
}

/// Message numbers used by the initial CM/session slice.
pub mod message_ids {
    pub const MULTI: u32 = 1;
    pub const CLIENT_HELLO: u32 = 9_805;
    pub const CLIENT_LOGON: u32 = 5_514;
    pub const CLIENT_LOGON_RESPONSE: u32 = 751;
    pub const CLIENT_HEARTBEAT: u32 = 703;
    pub const CLIENT_LOGGED_OFF: u32 = 757;
    pub const CLIENT_GET_DEPOT_DECRYPTION_KEY: u32 = 5_438;
    pub const CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE: u32 = 5_439;
    pub const CLIENT_PICS_ACCESS_TOKEN_REQUEST: u32 = 8_905;
    pub const CLIENT_PICS_ACCESS_TOKEN_RESPONSE: u32 = 8_906;
    pub const CLIENT_PICS_PRODUCT_INFO_REQUEST: u32 = 8_903;
    pub const CLIENT_PICS_PRODUCT_INFO_RESPONSE: u32 = 8_904;
    pub const CLIENT_LICENSE_LIST: u32 = 780;
    /// `CMsgClientServiceMethodLegacy`; the generic `ServiceMethod` EMsg is a different family.
    pub const CLIENT_SERVICE_METHOD_LEGACY: u32 = 5_594;
    /// `CMsgClientServiceMethodLegacyResponse`; the generic response EMsg is a different family.
    pub const CLIENT_SERVICE_METHOD_LEGACY_RESPONSE: u32 = 5_595;
}

/// Bounds applied to every typed message and nested message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtoLimits {
    pub max_message_bytes: u64,
    pub max_field_bytes: u64,
    pub max_fields: u32,
    pub max_repeated_items: u32,
    pub max_multi_messages: u32,
}

impl Default for ProtoLimits {
    fn default() -> Self {
        Self {
            max_message_bytes: 8 * 1024 * 1024,
            max_field_bytes: 2 * 1024 * 1024,
            max_fields: 1_000_000,
            max_repeated_items: 16_384,
            max_multi_messages: 1_024,
        }
    }
}

fn validate_limits(limits: ProtoLimits) -> Result<(), ProtoError> {
    if limits.max_message_bytes == 0
        || limits.max_field_bytes == 0
        || limits.max_fields == 0
        || limits.max_repeated_items == 0
        || limits.max_multi_messages == 0
    {
        return Err(ProtoError::InvalidLimits);
    }
    Ok(())
}

/// Failures from the bounded protobuf codec.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProtoError {
    InvalidLimits,
    Truncated {
        needed: u64,
        available: u64,
    },
    VarintOverflow,
    InvalidFieldKey,
    UnsupportedWireType {
        field: u32,
        wire_type: u8,
    },
    WrongWireType {
        field: u32,
        expected: u8,
        actual: u8,
    },
    TooManyFields {
        count: u64,
        limit: u64,
    },
    FieldTooLarge {
        length: u64,
        limit: u64,
    },
    TooManyRepeatedItems {
        count: u64,
        limit: u64,
    },
    InvalidUtf8,
    InvalidValue {
        field: u32,
    },
    AllocationFailed,
    DecodedMemoryEstimateExceeded {
        requested: u64,
        limit: u64,
    },
    ArithmeticOverflow,
    MultiCompressed {
        declared_uncompressed_bytes: u32,
    },
    MultiDecompressionFailed,
    MultiFrameTooLarge {
        length: u64,
        limit: u64,
    },
    MultiTooManyMessages {
        count: u64,
        limit: u64,
    },
    MultiTrailingBytes {
        count: u64,
    },
}

impl fmt::Display for ProtoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("protobuf limits are invalid"),
            Self::Truncated { needed, available } => {
                write!(formatter, "protobuf needs {needed} bytes, only {available} available")
            }
            Self::VarintOverflow => formatter.write_str("protobuf varint overflowed"),
            Self::InvalidFieldKey => formatter.write_str("protobuf field key is invalid"),
            Self::UnsupportedWireType { field, wire_type } => {
                write!(formatter, "protobuf field {field} has unsupported wire type {wire_type}")
            }
            Self::WrongWireType {
                field,
                expected,
                actual,
            } => write!(
                formatter,
                "protobuf field {field} expects wire type {expected}, got {actual}"
            ),
            Self::TooManyFields { count, limit } => {
                write!(formatter, "protobuf has {count} fields, limit is {limit}")
            }
            Self::FieldTooLarge { length, limit } => {
                write!(formatter, "protobuf field is {length} bytes, limit is {limit}")
            }
            Self::TooManyRepeatedItems { count, limit } => {
                write!(formatter, "protobuf has {count} repeated items, limit is {limit}")
            }
            Self::InvalidUtf8 => formatter.write_str("protobuf string is not UTF-8"),
            Self::InvalidValue { field } => write!(formatter, "protobuf field {field} has an invalid value"),
            Self::AllocationFailed => formatter.write_str("protobuf allocation failed"),
            Self::DecodedMemoryEstimateExceeded { requested, limit } => write!(
                formatter,
                "decoded protobuf data is estimated at {requested} bytes, limit is {limit}"
            ),
            Self::ArithmeticOverflow => formatter.write_str("protobuf size arithmetic overflowed"),
            Self::MultiCompressed {
                declared_uncompressed_bytes,
            } => write!(
                formatter,
                "CMsgMulti compression is not enabled for {declared_uncompressed_bytes} uncompressed bytes"
            ),
            Self::MultiDecompressionFailed => {
                formatter.write_str("CMsgMulti gzip decompression failed")
            }
            Self::MultiFrameTooLarge { length, limit } => {
                write!(formatter, "CMsgMulti frame is {length} bytes, limit is {limit}")
            }
            Self::MultiTooManyMessages { count, limit } => {
                write!(formatter, "CMsgMulti has {count} messages, limit is {limit}")
            }
            Self::MultiTrailingBytes { count } => {
                write!(formatter, "CMsgMulti has {count} trailing bytes")
            }
        }
    }
}

impl std::error::Error for ProtoError {}

/// A protobuf message with deterministic, bounded encode/decode operations.
pub trait ProtoMessage: Sized {
    const FULL_NAME: &'static str;

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError>;
    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError>;
}

/// The first typed Steam message boundary used by the CM router.
#[derive(Clone, Eq, PartialEq)]
pub enum TypedMessage {
    ClientHello(ClientHello),
    ClientLogon(ClientLogon),
    ClientLogonResponse(ClientLogonResponse),
    ClientHeartbeat(ClientHeartbeat),
    ClientLoggedOff(ClientLoggedOff),
    ClientGetDepotDecryptionKey(ClientGetDepotDecryptionKey),
    ClientGetDepotDecryptionKeyResponse(ClientGetDepotDecryptionKeyResponse),
    PicsAccessTokenRequest(PicsAccessTokenRequest),
    PicsAccessTokenResponse(PicsAccessTokenResponse),
    PicsProductInfoRequest(PicsProductInfoRequest),
    PicsProductInfoResponse(PicsProductInfoResponse),
    ClientLicenseList(ClientLicenseList),
    ClientServiceMethodLegacy(ClientServiceMethodLegacy),
    ClientServiceMethodLegacyResponse(ClientServiceMethodLegacyResponse),
    Multi(MultiMessage),
    Unknown { emsg: u32, body: Vec<u8> },
}

impl fmt::Debug for TypedMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClientHello(message) => {
                formatter.debug_tuple("ClientHello").field(message).finish()
            }
            Self::ClientLogon(message) => {
                formatter.debug_tuple("ClientLogon").field(message).finish()
            }
            Self::ClientLogonResponse(message) => formatter
                .debug_tuple("ClientLogonResponse")
                .field(message)
                .finish(),
            Self::ClientHeartbeat(message) => formatter
                .debug_tuple("ClientHeartbeat")
                .field(message)
                .finish(),
            Self::ClientLoggedOff(message) => formatter
                .debug_tuple("ClientLoggedOff")
                .field(message)
                .finish(),
            Self::ClientGetDepotDecryptionKey(message) => formatter
                .debug_tuple("ClientGetDepotDecryptionKey")
                .field(message)
                .finish(),
            Self::ClientGetDepotDecryptionKeyResponse(message) => formatter
                .debug_tuple("ClientGetDepotDecryptionKeyResponse")
                .field(message)
                .finish(),
            Self::PicsAccessTokenRequest(message) => formatter
                .debug_tuple("PicsAccessTokenRequest")
                .field(message)
                .finish(),
            Self::PicsAccessTokenResponse(message) => formatter
                .debug_tuple("PicsAccessTokenResponse")
                .field(message)
                .finish(),
            Self::PicsProductInfoRequest(message) => formatter
                .debug_tuple("PicsProductInfoRequest")
                .field(message)
                .finish(),
            Self::PicsProductInfoResponse(message) => formatter
                .debug_tuple("PicsProductInfoResponse")
                .field(message)
                .finish(),
            Self::ClientLicenseList(message) => formatter
                .debug_tuple("ClientLicenseList")
                .field(message)
                .finish(),
            Self::ClientServiceMethodLegacy(message) => formatter
                .debug_tuple("ClientServiceMethodLegacy")
                .field(message)
                .finish(),
            Self::ClientServiceMethodLegacyResponse(message) => formatter
                .debug_tuple("ClientServiceMethodLegacyResponse")
                .field(message)
                .finish(),
            Self::Multi(message) => formatter.debug_tuple("Multi").field(message).finish(),
            Self::Unknown { emsg, body } => formatter
                .debug_struct("Unknown")
                .field("emsg", emsg)
                .field("body_len", &body.len())
                .finish(),
        }
    }
}

impl TypedMessage {
    pub fn emsg(&self) -> u32 {
        match self {
            Self::ClientHello(_) => message_ids::CLIENT_HELLO,
            Self::ClientLogon(_) => message_ids::CLIENT_LOGON,
            Self::ClientLogonResponse(_) => message_ids::CLIENT_LOGON_RESPONSE,
            Self::ClientHeartbeat(_) => message_ids::CLIENT_HEARTBEAT,
            Self::ClientLoggedOff(_) => message_ids::CLIENT_LOGGED_OFF,
            Self::ClientGetDepotDecryptionKey(_) => message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY,
            Self::ClientGetDepotDecryptionKeyResponse(_) => {
                message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE
            }
            Self::PicsAccessTokenRequest(_) => message_ids::CLIENT_PICS_ACCESS_TOKEN_REQUEST,
            Self::PicsAccessTokenResponse(_) => message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE,
            Self::PicsProductInfoRequest(_) => message_ids::CLIENT_PICS_PRODUCT_INFO_REQUEST,
            Self::PicsProductInfoResponse(_) => message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE,
            Self::ClientLicenseList(_) => message_ids::CLIENT_LICENSE_LIST,
            Self::ClientServiceMethodLegacy(_) => message_ids::CLIENT_SERVICE_METHOD_LEGACY,
            Self::ClientServiceMethodLegacyResponse(_) => {
                message_ids::CLIENT_SERVICE_METHOD_LEGACY_RESPONSE
            }
            Self::Multi(_) => message_ids::MULTI,
            Self::Unknown { emsg, .. } => *emsg,
        }
    }
}

/// Decodes a CM message body according to its normalized EMsg value.
pub fn decode_typed_message(
    emsg: u32,
    body: &[u8],
    limits: ProtoLimits,
) -> Result<TypedMessage, ProtoError> {
    match emsg {
        message_ids::CLIENT_HELLO => Ok(TypedMessage::ClientHello(ClientHello::decode(
            body, limits,
        )?)),
        message_ids::CLIENT_LOGON => Ok(TypedMessage::ClientLogon(ClientLogon::decode(
            body, limits,
        )?)),
        message_ids::CLIENT_LOGON_RESPONSE => Ok(TypedMessage::ClientLogonResponse(
            ClientLogonResponse::decode(body, limits)?,
        )),
        message_ids::CLIENT_HEARTBEAT => Ok(TypedMessage::ClientHeartbeat(
            ClientHeartbeat::decode(body, limits)?,
        )),
        message_ids::CLIENT_LOGGED_OFF => Ok(TypedMessage::ClientLoggedOff(
            ClientLoggedOff::decode(body, limits)?,
        )),
        message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY => {
            Ok(TypedMessage::ClientGetDepotDecryptionKey(
                ClientGetDepotDecryptionKey::decode(body, limits)?,
            ))
        }
        message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE => {
            Ok(TypedMessage::ClientGetDepotDecryptionKeyResponse(
                ClientGetDepotDecryptionKeyResponse::decode(body, limits)?,
            ))
        }
        message_ids::CLIENT_PICS_ACCESS_TOKEN_REQUEST => Ok(TypedMessage::PicsAccessTokenRequest(
            PicsAccessTokenRequest::decode(body, limits)?,
        )),
        message_ids::CLIENT_PICS_ACCESS_TOKEN_RESPONSE => Ok(
            TypedMessage::PicsAccessTokenResponse(PicsAccessTokenResponse::decode(body, limits)?),
        ),
        message_ids::CLIENT_PICS_PRODUCT_INFO_REQUEST => Ok(TypedMessage::PicsProductInfoRequest(
            PicsProductInfoRequest::decode(body, limits)?,
        )),
        message_ids::CLIENT_PICS_PRODUCT_INFO_RESPONSE => Ok(
            TypedMessage::PicsProductInfoResponse(PicsProductInfoResponse::decode(body, limits)?),
        ),
        message_ids::CLIENT_LICENSE_LIST => Ok(TypedMessage::ClientLicenseList(
            ClientLicenseList::decode(body, limits)?,
        )),
        message_ids::CLIENT_SERVICE_METHOD_LEGACY => Ok(TypedMessage::ClientServiceMethodLegacy(
            ClientServiceMethodLegacy::decode(body, limits)?,
        )),
        message_ids::CLIENT_SERVICE_METHOD_LEGACY_RESPONSE => {
            Ok(TypedMessage::ClientServiceMethodLegacyResponse(
                ClientServiceMethodLegacyResponse::decode(body, limits)?,
            ))
        }
        message_ids::MULTI => Ok(TypedMessage::Multi(MultiMessage::decode(body, limits)?)),
        _ => {
            validate_limits(limits)?;
            let length = u64::try_from(body.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
            if length > limits.max_message_bytes {
                return Err(ProtoError::FieldTooLarge {
                    length,
                    limit: limits.max_message_bytes,
                });
            }
            let mut owned = Vec::new();
            owned
                .try_reserve_exact(body.len())
                .map_err(|_| ProtoError::AllocationFailed)?;
            owned.extend_from_slice(body);
            Ok(TypedMessage::Unknown { emsg, body: owned })
        }
    }
}

/// Encodes a typed message body and returns its normalized EMsg value.
pub fn encode_typed_message(
    message: &TypedMessage,
    limits: ProtoLimits,
) -> Result<(u32, Vec<u8>), ProtoError> {
    let body = match message {
        TypedMessage::ClientHello(message) => message.encode(limits)?,
        TypedMessage::ClientLogon(message) => message.encode(limits)?,
        TypedMessage::ClientLogonResponse(message) => message.encode(limits)?,
        TypedMessage::ClientHeartbeat(message) => message.encode(limits)?,
        TypedMessage::ClientLoggedOff(message) => message.encode(limits)?,
        TypedMessage::ClientGetDepotDecryptionKey(message) => message.encode(limits)?,
        TypedMessage::ClientGetDepotDecryptionKeyResponse(message) => message.encode(limits)?,
        TypedMessage::PicsAccessTokenRequest(message) => message.encode(limits)?,
        TypedMessage::PicsAccessTokenResponse(message) => message.encode(limits)?,
        TypedMessage::PicsProductInfoRequest(message) => message.encode(limits)?,
        TypedMessage::PicsProductInfoResponse(message) => message.encode(limits)?,
        TypedMessage::ClientLicenseList(message) => message.encode(limits)?,
        TypedMessage::ClientServiceMethodLegacy(message) => message.encode(limits)?,
        TypedMessage::ClientServiceMethodLegacyResponse(message) => message.encode(limits)?,
        TypedMessage::Multi(message) => message.encode(limits)?,
        TypedMessage::Unknown { body, .. } => {
            validate_limits(limits)?;
            let length = u64::try_from(body.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
            if length > limits.max_message_bytes {
                return Err(ProtoError::FieldTooLarge {
                    length,
                    limit: limits.max_message_bytes,
                });
            }
            body.clone()
        }
    };
    Ok((message.emsg(), body))
}

#[derive(Clone, Copy)]
struct Field<'a> {
    number: u32,
    wire_type: u8,
    value: &'a [u8],
}

struct Reader<'a> {
    input: &'a [u8],
    cursor: usize,
    fields: u32,
    limits: ProtoLimits,
}

impl<'a> Reader<'a> {
    fn new(input: &'a [u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        validate_limits(limits)?;
        let length = u64::try_from(input.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
        if length > limits.max_message_bytes {
            return Err(ProtoError::FieldTooLarge {
                length,
                limit: limits.max_message_bytes,
            });
        }
        Ok(Self {
            input,
            cursor: 0,
            fields: 0,
            limits,
        })
    }

    fn next(&mut self) -> Result<Option<Field<'a>>, ProtoError> {
        if self.cursor == self.input.len() {
            return Ok(None);
        }
        self.fields = self
            .fields
            .checked_add(1)
            .ok_or(ProtoError::ArithmeticOverflow)?;
        if self.fields > self.limits.max_fields {
            return Err(ProtoError::TooManyFields {
                count: u64::from(self.fields),
                limit: u64::from(self.limits.max_fields),
            });
        }
        let key = read_varint(self.input, &mut self.cursor)?;
        let number = u32::try_from(key >> 3).map_err(|_| ProtoError::InvalidFieldKey)?;
        let wire_type = u8::try_from(key & 0x07).map_err(|_| ProtoError::InvalidFieldKey)?;
        if number == 0 || number > 0x1fff_ffff {
            return Err(ProtoError::InvalidFieldKey);
        }
        let value = match wire_type {
            0 => {
                let start = self.cursor;
                read_varint(self.input, &mut self.cursor)?;
                &self.input[start..self.cursor]
            }
            1 => self.take(8)?,
            2 => {
                let length = read_varint(self.input, &mut self.cursor)?;
                self.take_length(length)?
            }
            5 => self.take(4)?,
            3 | 4 => {
                return Err(ProtoError::UnsupportedWireType {
                    field: number,
                    wire_type,
                });
            }
            _ => {
                return Err(ProtoError::UnsupportedWireType {
                    field: number,
                    wire_type,
                })
            }
        };
        Ok(Some(Field {
            number,
            wire_type,
            value,
        }))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], ProtoError> {
        let end = self
            .cursor
            .checked_add(length)
            .ok_or(ProtoError::ArithmeticOverflow)?;
        if end > self.input.len() {
            return Err(ProtoError::Truncated {
                needed: u64::try_from(end).map_err(|_| ProtoError::ArithmeticOverflow)?,
                available: u64::try_from(self.input.len())
                    .map_err(|_| ProtoError::ArithmeticOverflow)?,
            });
        }
        let value = &self.input[self.cursor..end];
        self.cursor = end;
        Ok(value)
    }

    fn take_length(&mut self, length: u64) -> Result<&'a [u8], ProtoError> {
        if length > self.limits.max_field_bytes {
            return Err(ProtoError::FieldTooLarge {
                length,
                limit: self.limits.max_field_bytes,
            });
        }
        self.take(usize::try_from(length).map_err(|_| ProtoError::ArithmeticOverflow)?)
    }
}

fn read_varint(input: &[u8], cursor: &mut usize) -> Result<u64, ProtoError> {
    let mut value = 0_u64;
    for index in 0..10_u32 {
        let byte = *input.get(*cursor).ok_or_else(|| ProtoError::Truncated {
            needed: u64::try_from(cursor.saturating_add(1)).unwrap_or(u64::MAX),
            available: u64::try_from(input.len()).unwrap_or(u64::MAX),
        })?;
        *cursor = cursor
            .checked_add(1)
            .ok_or(ProtoError::ArithmeticOverflow)?;
        if index == 9 && byte > 1 {
            return Err(ProtoError::VarintOverflow);
        }
        value |= u64::from(byte & 0x7f) << (index * 7);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(ProtoError::VarintOverflow)
}

fn read_u32(field: Field<'_>) -> Result<u32, ProtoError> {
    if field.wire_type != 0 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 0,
            actual: field.wire_type,
        });
    }
    let mut cursor = 0;
    let value = read_varint(field.value, &mut cursor)?;
    u32::try_from(value).map_err(|_| ProtoError::InvalidValue {
        field: field.number,
    })
}

fn read_i32(field: Field<'_>) -> Result<i32, ProtoError> {
    if field.wire_type != 0 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 0,
            actual: field.wire_type,
        });
    }
    let mut cursor = 0;
    let value = read_varint(field.value, &mut cursor)?;
    Ok(value as i32)
}

fn read_bool(field: Field<'_>) -> Result<bool, ProtoError> {
    Ok(read_u32(field)? != 0)
}

fn read_fixed64(field: Field<'_>) -> Result<u64, ProtoError> {
    if field.wire_type != 1 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 1,
            actual: field.wire_type,
        });
    }
    Ok(u64::from_le_bytes(
        field
            .value
            .try_into()
            .map_err(|_| ProtoError::ArithmeticOverflow)?,
    ))
}

fn read_bytes(field: Field<'_>, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
    read_bytes_limited(field, limits.max_field_bytes)
}

fn read_bytes_limited(field: Field<'_>, limit: u64) -> Result<Vec<u8>, ProtoError> {
    if field.wire_type != 2 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 2,
            actual: field.wire_type,
        });
    }
    if u64::try_from(field.value.len()).map_err(|_| ProtoError::ArithmeticOverflow)? > limit {
        return Err(ProtoError::FieldTooLarge {
            length: u64::try_from(field.value.len()).map_err(|_| ProtoError::ArithmeticOverflow)?,
            limit,
        });
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(field.value.len())
        .map_err(|_| ProtoError::AllocationFailed)?;
    output.extend_from_slice(field.value);
    Ok(output)
}

fn read_string(field: Field<'_>) -> Result<String, ProtoError> {
    read_string_limited(field, u64::MAX)
}

fn read_string_limited(field: Field<'_>, limit: u64) -> Result<String, ProtoError> {
    if field.wire_type != 2 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 2,
            actual: field.wire_type,
        });
    }
    let length = u64::try_from(field.value.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
    if length > limit {
        return Err(ProtoError::FieldTooLarge { length, limit });
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(field.value.len())
        .map_err(|_| ProtoError::AllocationFailed)?;
    output.extend_from_slice(field.value);
    String::from_utf8(output).map_err(|_| ProtoError::InvalidUtf8)
}

/// Reads one length-delimited nested message through its own decoder.
///
/// Every hand-written message family reads a nested message the same way, so the rule - the field must be
/// length-delimited, and the bytes decode under the same limits as the enclosing message - lives here once.
pub(crate) fn read_nested<T: ProtoMessage>(
    field: Field<'_>,
    limits: ProtoLimits,
) -> Result<T, ProtoError> {
    let bytes = read_bytes(field, limits)?;
    T::decode(&bytes, limits)
}

fn push_bytes(output: &mut Vec<u8>, bytes: &[u8], limits: ProtoLimits) -> Result<(), ProtoError> {
    let length = u64::try_from(bytes.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
    if length > limits.max_field_bytes {
        return Err(ProtoError::FieldTooLarge {
            length,
            limit: limits.max_field_bytes,
        });
    }
    reserve(output, length, limits.max_message_bytes)?;
    output.extend_from_slice(bytes);
    Ok(())
}

fn reserve(output: &mut Vec<u8>, additional: u64, limit: u64) -> Result<(), ProtoError> {
    let current = u64::try_from(output.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
    let total = current
        .checked_add(additional)
        .ok_or(ProtoError::ArithmeticOverflow)?;
    if total > limit {
        return Err(ProtoError::FieldTooLarge {
            length: total,
            limit,
        });
    }
    output
        .try_reserve_exact(usize::try_from(additional).map_err(|_| ProtoError::ArithmeticOverflow)?)
        .map_err(|_| ProtoError::AllocationFailed)
}

fn validate_manifest_chunk_required_fields(
    input: &[u8],
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    let mut reader = Reader::new(input, limits)?;
    let mut seen = [false; 5];
    while let Some(field) = reader.next()? {
        let index = match field.number {
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::SHA => 0,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::CRC => 1,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::OFFSET => 2,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_ORIGINAL => 3,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_COMPRESSED => 4,
            _ => continue,
        };
        seen[index] = true;
    }
    if let Some(index) = seen.iter().position(|present| !present) {
        let field = [
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::SHA,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::CRC,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::OFFSET,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_ORIGINAL,
            generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_COMPRESSED,
        ][index];
        return Err(ProtoError::InvalidValue { field });
    }
    Ok(())
}

fn push_varint(
    output: &mut Vec<u8>,
    mut value: u64,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    let mut bytes = [0_u8; 10];
    let mut length = 0_usize;
    while value >= 0x80 {
        bytes[length] = (value as u8) | 0x80;
        value >>= 7;
        length += 1;
    }
    bytes[length] = value as u8;
    length += 1;
    reserve(
        output,
        u64::try_from(length).map_err(|_| ProtoError::ArithmeticOverflow)?,
        limits.max_message_bytes,
    )?;
    output.extend_from_slice(&bytes[..length]);
    Ok(())
}

fn push_key(
    output: &mut Vec<u8>,
    field: u32,
    wire_type: u8,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    if field == 0 || field > 0x1fff_ffff || wire_type > 5 || wire_type == 3 || wire_type == 4 {
        return Err(ProtoError::InvalidFieldKey);
    }
    let key = u64::from(field)
        .checked_shl(3)
        .and_then(|value| value.checked_add(u64::from(wire_type)))
        .ok_or(ProtoError::ArithmeticOverflow)?;
    push_varint(output, key, limits)
}

fn push_u32(
    output: &mut Vec<u8>,
    field: u32,
    value: u32,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_key(output, field, 0, limits)?;
    push_varint(output, u64::from(value), limits)
}

fn push_i32(
    output: &mut Vec<u8>,
    field: u32,
    value: i32,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_key(output, field, 0, limits)?;
    push_varint(output, i64::from(value) as u64, limits)
}

fn push_bool(
    output: &mut Vec<u8>,
    field: u32,
    value: bool,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_u32(output, field, u32::from(value), limits)
}

fn push_fixed64(
    output: &mut Vec<u8>,
    field: u32,
    value: u64,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_key(output, field, 1, limits)?;
    reserve(output, 8, limits.max_message_bytes)?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

fn push_bytes_field(
    output: &mut Vec<u8>,
    field: u32,
    value: &[u8],
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_key(output, field, 2, limits)?;
    push_varint(
        output,
        u64::try_from(value.len()).map_err(|_| ProtoError::ArithmeticOverflow)?,
        limits,
    )?;
    push_bytes(output, value, limits)
}

fn push_string(
    output: &mut Vec<u8>,
    field: u32,
    value: &str,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_bytes_field(output, field, value.as_bytes(), limits)
}

fn push_message<T: ProtoMessage>(
    output: &mut Vec<u8>,
    field: u32,
    value: &T,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    let nested_limits = ProtoLimits {
        max_message_bytes: limits.max_message_bytes.min(limits.max_field_bytes),
        ..limits
    };
    let encoded = value.encode(nested_limits)?;
    push_bytes_field(output, field, &encoded, limits)
}

fn repeated_count(count: usize, limits: ProtoLimits) -> Result<(), ProtoError> {
    let count = u64::try_from(count).map_err(|_| ProtoError::ArithmeticOverflow)?;
    if count > u64::from(limits.max_repeated_items) {
        return Err(ProtoError::TooManyRepeatedItems {
            count,
            limit: u64::from(limits.max_repeated_items),
        });
    }
    Ok(())
}

fn reserve_repeated<T>(values: &mut Vec<T>, limits: ProtoLimits) -> Result<(), ProtoError> {
    let count = values
        .len()
        .checked_add(1)
        .ok_or(ProtoError::ArithmeticOverflow)?;
    repeated_count(count, limits)?;
    values
        .try_reserve(1)
        .map_err(|_| ProtoError::AllocationFailed)
}

fn read_repeated_u32(
    field: Field<'_>,
    values: &mut Vec<u32>,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    reserve_repeated(values, limits)?;
    values.push(read_u32(field)?);
    Ok(())
}

/// A redacted string used for password, OTP, and access-token fields.
#[derive(Clone, Eq, PartialEq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretString([REDACTED])")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
    }
}

/// A redacted 64-bit token used by PICS and license services.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct SecretU64(u64);

impl SecretU64 {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn expose_secret(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for SecretU64 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretU64([REDACTED])")
    }
}

/// `CMsgClientPICSAccessTokenRequest`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PicsAccessTokenRequest {
    pub package_ids: Vec<u32>,
    pub app_ids: Vec<u32>,
}

impl ProtoMessage for PicsAccessTokenRequest {
    const FULL_NAME: &'static str = "CMsgClientPICSAccessTokenRequest";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.package_ids.len(), limits)?;
        repeated_count(self.app_ids.len(), limits)?;
        let mut output = Vec::new();
        for value in &self.package_ids {
            push_u32(&mut output, 1, *value, limits)?;
        }
        for value in &self.app_ids {
            push_u32(&mut output, 2, *value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => read_repeated_u32(field, &mut output.package_ids, limits)?,
                2 => read_repeated_u32(field, &mut output.app_ids, limits)?,
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PicsPackageAccessToken {
    pub package_id: u32,
    pub access_token: SecretU64,
}

impl fmt::Debug for PicsPackageAccessToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PicsPackageAccessToken")
            .field("package_id", &self.package_id)
            .field("access_token", &self.access_token)
            .finish()
    }
}

impl ProtoMessage for PicsPackageAccessToken {
    const FULL_NAME: &'static str = "CMsgClientPICSAccessTokenResponse.PackageToken";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u32(&mut output, 1, self.package_id, limits)?;
        push_u64(&mut output, 2, self.access_token.expose_secret(), limits)?;
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut package_id = None;
        let mut access_token = None;
        while let Some(field) = reader.next()? {
            match field.number {
                1 => package_id = Some(read_u32(field)?),
                2 => access_token = Some(SecretU64::new(read_u64(field)?)),
                _ => {}
            }
        }
        Ok(Self {
            package_id: package_id.unwrap_or(0),
            access_token: access_token.unwrap_or(SecretU64::new(0)),
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PicsAppAccessToken {
    pub app_id: u32,
    pub access_token: SecretU64,
}

impl fmt::Debug for PicsAppAccessToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PicsAppAccessToken")
            .field("app_id", &self.app_id)
            .field("access_token", &self.access_token)
            .finish()
    }
}

impl ProtoMessage for PicsAppAccessToken {
    const FULL_NAME: &'static str = "CMsgClientPICSAccessTokenResponse.AppToken";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u32(&mut output, 1, self.app_id, limits)?;
        push_u64(&mut output, 2, self.access_token.expose_secret(), limits)?;
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut app_id = None;
        let mut access_token = None;
        while let Some(field) = reader.next()? {
            match field.number {
                1 => app_id = Some(read_u32(field)?),
                2 => access_token = Some(SecretU64::new(read_u64(field)?)),
                _ => {}
            }
        }
        Ok(Self {
            app_id: app_id.unwrap_or(0),
            access_token: access_token.unwrap_or(SecretU64::new(0)),
        })
    }
}

/// `CMsgClientPICSAccessTokenResponse`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PicsAccessTokenResponse {
    pub package_access_tokens: Vec<PicsPackageAccessToken>,
    pub package_denied_ids: Vec<u32>,
    pub app_access_tokens: Vec<PicsAppAccessToken>,
    pub app_denied_ids: Vec<u32>,
}

impl ProtoMessage for PicsAccessTokenResponse {
    const FULL_NAME: &'static str = "CMsgClientPICSAccessTokenResponse";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.package_access_tokens.len(), limits)?;
        repeated_count(self.package_denied_ids.len(), limits)?;
        repeated_count(self.app_access_tokens.len(), limits)?;
        repeated_count(self.app_denied_ids.len(), limits)?;
        let mut output = Vec::new();
        for value in &self.package_access_tokens {
            push_message(&mut output, 1, value, limits)?;
        }
        for value in &self.package_denied_ids {
            push_u32(&mut output, 2, *value, limits)?;
        }
        for value in &self.app_access_tokens {
            push_message(&mut output, 3, value, limits)?;
        }
        for value in &self.app_denied_ids {
            push_u32(&mut output, 4, *value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => {
                    reserve_repeated(&mut output.package_access_tokens, limits)?;
                    output
                        .package_access_tokens
                        .push(PicsPackageAccessToken::decode(field.value, limits)?);
                }
                2 => read_repeated_u32(field, &mut output.package_denied_ids, limits)?,
                3 => {
                    reserve_repeated(&mut output.app_access_tokens, limits)?;
                    output
                        .app_access_tokens
                        .push(PicsAppAccessToken::decode(field.value, limits)?);
                }
                4 => read_repeated_u32(field, &mut output.app_denied_ids, limits)?,
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PicsProductPackageInfoRequest {
    pub package_id: u32,
    pub access_token: SecretU64,
}

impl fmt::Debug for PicsProductPackageInfoRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PicsProductPackageInfoRequest")
            .field("package_id", &self.package_id)
            .field("access_token", &self.access_token)
            .finish()
    }
}

impl ProtoMessage for PicsProductPackageInfoRequest {
    const FULL_NAME: &'static str = "CMsgClientPICSProductInfoRequest.PackageInfo";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u32(&mut output, 1, self.package_id, limits)?;
        push_u64(&mut output, 2, self.access_token.expose_secret(), limits)?;
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut package_id = None;
        let mut access_token = None;
        while let Some(field) = reader.next()? {
            match field.number {
                1 => package_id = Some(read_u32(field)?),
                2 => access_token = Some(SecretU64::new(read_u64(field)?)),
                _ => {}
            }
        }
        Ok(Self {
            package_id: package_id.unwrap_or(0),
            access_token: access_token.unwrap_or(SecretU64::new(0)),
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PicsProductAppInfoRequest {
    pub app_id: u32,
    pub access_token: SecretU64,
    pub only_public_obsolete: Option<bool>,
}

impl fmt::Debug for PicsProductAppInfoRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PicsProductAppInfoRequest")
            .field("app_id", &self.app_id)
            .field("access_token", &self.access_token)
            .field("only_public_obsolete", &self.only_public_obsolete)
            .finish()
    }
}

impl ProtoMessage for PicsProductAppInfoRequest {
    const FULL_NAME: &'static str = "CMsgClientPICSProductInfoRequest.AppInfo";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u32(&mut output, 1, self.app_id, limits)?;
        push_u64(&mut output, 2, self.access_token.expose_secret(), limits)?;
        if let Some(value) = self.only_public_obsolete {
            push_bool(&mut output, 3, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut app_id = None;
        let mut access_token = None;
        let mut only_public_obsolete = None;
        while let Some(field) = reader.next()? {
            match field.number {
                1 => app_id = Some(read_u32(field)?),
                2 => access_token = Some(SecretU64::new(read_u64(field)?)),
                3 => only_public_obsolete = Some(read_bool(field)?),
                _ => {}
            }
        }
        Ok(Self {
            app_id: app_id.unwrap_or(0),
            access_token: access_token.unwrap_or(SecretU64::new(0)),
            only_public_obsolete,
        })
    }
}

/// A bounded PICS product-info request. Product metadata remains opaque bytes until its
/// product-specific key/value format is separately approved and implemented.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PicsProductInfoRequest {
    pub packages: Vec<PicsProductPackageInfoRequest>,
    pub apps: Vec<PicsProductAppInfoRequest>,
    pub meta_data_only: Option<bool>,
    pub num_prev_failed: Option<u32>,
    pub supports_package_tokens_obsolete: Option<u32>,
    pub sequence_number: Option<u32>,
    pub single_response: Option<bool>,
}

impl ProtoMessage for PicsProductInfoRequest {
    const FULL_NAME: &'static str = "CMsgClientPICSProductInfoRequest";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.packages.len(), limits)?;
        repeated_count(self.apps.len(), limits)?;
        let mut output = Vec::new();
        for value in &self.packages {
            push_message(&mut output, 1, value, limits)?;
        }
        for value in &self.apps {
            push_message(&mut output, 2, value, limits)?;
        }
        if let Some(value) = self.meta_data_only {
            push_bool(&mut output, 3, value, limits)?;
        }
        if let Some(value) = self.num_prev_failed {
            push_u32(&mut output, 4, value, limits)?;
        }
        if let Some(value) = self.supports_package_tokens_obsolete {
            push_u32(&mut output, 5, value, limits)?;
        }
        if let Some(value) = self.sequence_number {
            push_u32(&mut output, 6, value, limits)?;
        }
        if let Some(value) = self.single_response {
            push_bool(&mut output, 7, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => {
                    reserve_repeated(&mut output.packages, limits)?;
                    output
                        .packages
                        .push(PicsProductPackageInfoRequest::decode(field.value, limits)?);
                }
                2 => {
                    reserve_repeated(&mut output.apps, limits)?;
                    output
                        .apps
                        .push(PicsProductAppInfoRequest::decode(field.value, limits)?);
                }
                3 => output.meta_data_only = Some(read_bool(field)?),
                4 => output.num_prev_failed = Some(read_u32(field)?),
                5 => output.supports_package_tokens_obsolete = Some(read_u32(field)?),
                6 => output.sequence_number = Some(read_u32(field)?),
                7 => output.single_response = Some(read_bool(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PicsProductAppInfo {
    pub app_id: Option<u32>,
    pub change_number: Option<u32>,
    pub missing_token: Option<bool>,
    pub sha: Option<Vec<u8>>,
    pub buffer: Option<Vec<u8>>,
    pub only_public: Option<bool>,
    pub size: Option<u32>,
}

impl ProtoMessage for PicsProductAppInfo {
    const FULL_NAME: &'static str = "CMsgClientPICSProductInfoResponse.AppInfo";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.app_id {
            push_u32(&mut output, 1, value, limits)?;
        }
        if let Some(value) = self.change_number {
            push_u32(&mut output, 2, value, limits)?;
        }
        if let Some(value) = self.missing_token {
            push_bool(&mut output, 3, value, limits)?;
        }
        if let Some(value) = &self.sha {
            push_bytes_field(&mut output, 4, value, limits)?;
        }
        if let Some(value) = &self.buffer {
            push_bytes_field(&mut output, 5, value, limits)?;
        }
        if let Some(value) = self.only_public {
            push_bool(&mut output, 6, value, limits)?;
        }
        if let Some(value) = self.size {
            push_u32(&mut output, 7, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.app_id = Some(read_u32(field)?),
                2 => output.change_number = Some(read_u32(field)?),
                3 => output.missing_token = Some(read_bool(field)?),
                4 => output.sha = Some(read_bytes(field, limits)?),
                5 => output.buffer = Some(read_bytes(field, limits)?),
                6 => output.only_public = Some(read_bool(field)?),
                7 => output.size = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PicsProductPackageInfo {
    pub package_id: Option<u32>,
    pub change_number: Option<u32>,
    pub missing_token: Option<bool>,
    pub sha: Option<Vec<u8>>,
    pub buffer: Option<Vec<u8>>,
    pub size: Option<u32>,
}

impl ProtoMessage for PicsProductPackageInfo {
    const FULL_NAME: &'static str = "CMsgClientPICSProductInfoResponse.PackageInfo";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.package_id {
            push_u32(&mut output, 1, value, limits)?;
        }
        if let Some(value) = self.change_number {
            push_u32(&mut output, 2, value, limits)?;
        }
        if let Some(value) = self.missing_token {
            push_bool(&mut output, 3, value, limits)?;
        }
        if let Some(value) = &self.sha {
            push_bytes_field(&mut output, 4, value, limits)?;
        }
        if let Some(value) = &self.buffer {
            push_bytes_field(&mut output, 5, value, limits)?;
        }
        if let Some(value) = self.size {
            push_u32(&mut output, 6, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.package_id = Some(read_u32(field)?),
                2 => output.change_number = Some(read_u32(field)?),
                3 => output.missing_token = Some(read_bool(field)?),
                4 => output.sha = Some(read_bytes(field, limits)?),
                5 => output.buffer = Some(read_bytes(field, limits)?),
                6 => output.size = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PicsProductInfoResponse {
    pub apps: Vec<PicsProductAppInfo>,
    pub unknown_app_ids: Vec<u32>,
    pub packages: Vec<PicsProductPackageInfo>,
    pub unknown_package_ids: Vec<u32>,
    pub meta_data_only: Option<bool>,
    pub response_pending: Option<bool>,
    pub http_min_size: Option<u32>,
    pub http_host: Option<String>,
}

impl ProtoMessage for PicsProductInfoResponse {
    const FULL_NAME: &'static str = "CMsgClientPICSProductInfoResponse";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.apps.len(), limits)?;
        repeated_count(self.unknown_app_ids.len(), limits)?;
        repeated_count(self.packages.len(), limits)?;
        repeated_count(self.unknown_package_ids.len(), limits)?;
        let mut output = Vec::new();
        for value in &self.apps {
            push_message(&mut output, 1, value, limits)?;
        }
        for value in &self.unknown_app_ids {
            push_u32(&mut output, 2, *value, limits)?;
        }
        for value in &self.packages {
            push_message(&mut output, 3, value, limits)?;
        }
        for value in &self.unknown_package_ids {
            push_u32(&mut output, 4, *value, limits)?;
        }
        if let Some(value) = self.meta_data_only {
            push_bool(&mut output, 5, value, limits)?;
        }
        if let Some(value) = self.response_pending {
            push_bool(&mut output, 6, value, limits)?;
        }
        if let Some(value) = self.http_min_size {
            push_u32(&mut output, 7, value, limits)?;
        }
        if let Some(value) = &self.http_host {
            push_string(&mut output, 8, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => {
                    reserve_repeated(&mut output.apps, limits)?;
                    output
                        .apps
                        .push(PicsProductAppInfo::decode(field.value, limits)?);
                }
                2 => read_repeated_u32(field, &mut output.unknown_app_ids, limits)?,
                3 => {
                    reserve_repeated(&mut output.packages, limits)?;
                    output
                        .packages
                        .push(PicsProductPackageInfo::decode(field.value, limits)?);
                }
                4 => read_repeated_u32(field, &mut output.unknown_package_ids, limits)?,
                5 => output.meta_data_only = Some(read_bool(field)?),
                6 => output.response_pending = Some(read_bool(field)?),
                7 => output.http_min_size = Some(read_u32(field)?),
                8 => output.http_host = Some(read_string(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// One account license record returned by `CMsgClientLicenseList`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientLicense {
    pub package_id: Option<u32>,
    pub time_created: Option<u32>,
    pub time_next_process: Option<u32>,
    pub minute_limit: Option<i32>,
    pub minutes_used: Option<i32>,
    pub payment_method: Option<u32>,
    pub flags: Option<u32>,
    pub purchase_country_code: Option<String>,
    pub license_type: Option<u32>,
    pub territory_code: Option<i32>,
    pub change_number: Option<i32>,
    pub owner_id: Option<u32>,
    pub initial_period: Option<u32>,
    pub initial_time_unit: Option<u32>,
    pub renewal_period: Option<u32>,
    pub renewal_time_unit: Option<u32>,
    pub access_token: Option<SecretU64>,
    pub master_package_id: Option<u32>,
}

impl ProtoMessage for ClientLicense {
    const FULL_NAME: &'static str = "CMsgClientLicenseList.License";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.package_id {
            push_u32(&mut output, 1, value, limits)?;
        }
        if let Some(value) = self.time_created {
            push_fixed32(&mut output, 2, value, limits)?;
        }
        if let Some(value) = self.time_next_process {
            push_fixed32(&mut output, 3, value, limits)?;
        }
        if let Some(value) = self.minute_limit {
            push_i32(&mut output, 4, value, limits)?;
        }
        if let Some(value) = self.minutes_used {
            push_i32(&mut output, 5, value, limits)?;
        }
        if let Some(value) = self.payment_method {
            push_u32(&mut output, 6, value, limits)?;
        }
        if let Some(value) = self.flags {
            push_u32(&mut output, 7, value, limits)?;
        }
        if let Some(value) = &self.purchase_country_code {
            push_string(&mut output, 8, value, limits)?;
        }
        if let Some(value) = self.license_type {
            push_u32(&mut output, 9, value, limits)?;
        }
        if let Some(value) = self.territory_code {
            push_i32(&mut output, 10, value, limits)?;
        }
        if let Some(value) = self.change_number {
            push_i32(&mut output, 11, value, limits)?;
        }
        if let Some(value) = self.owner_id {
            push_u32(&mut output, 12, value, limits)?;
        }
        if let Some(value) = self.initial_period {
            push_u32(&mut output, 13, value, limits)?;
        }
        if let Some(value) = self.initial_time_unit {
            push_u32(&mut output, 14, value, limits)?;
        }
        if let Some(value) = self.renewal_period {
            push_u32(&mut output, 15, value, limits)?;
        }
        if let Some(value) = self.renewal_time_unit {
            push_u32(&mut output, 16, value, limits)?;
        }
        if let Some(value) = self.access_token {
            push_u64(&mut output, 17, value.expose_secret(), limits)?;
        }
        if let Some(value) = self.master_package_id {
            push_u32(&mut output, 18, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.package_id = Some(read_u32(field)?),
                2 => output.time_created = Some(read_fixed32(field)?),
                3 => output.time_next_process = Some(read_fixed32(field)?),
                4 => output.minute_limit = Some(read_i32(field)?),
                5 => output.minutes_used = Some(read_i32(field)?),
                6 => output.payment_method = Some(read_u32(field)?),
                7 => output.flags = Some(read_u32(field)?),
                8 => output.purchase_country_code = Some(read_string(field)?),
                9 => output.license_type = Some(read_u32(field)?),
                10 => output.territory_code = Some(read_i32(field)?),
                11 => output.change_number = Some(read_i32(field)?),
                12 => output.owner_id = Some(read_u32(field)?),
                13 => output.initial_period = Some(read_u32(field)?),
                14 => output.initial_time_unit = Some(read_u32(field)?),
                15 => output.renewal_period = Some(read_u32(field)?),
                16 => output.renewal_time_unit = Some(read_u32(field)?),
                17 => output.access_token = Some(SecretU64::new(read_u64(field)?)),
                18 => output.master_package_id = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CMsgClientLicenseList`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientLicenseList {
    pub eresult: Option<i32>,
    pub licenses: Vec<ClientLicense>,
}

impl ProtoMessage for ClientLicenseList {
    const FULL_NAME: &'static str = "CMsgClientLicenseList";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.licenses.len(), limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.eresult {
            push_i32(&mut output, 1, value, limits)?;
        }
        for license in &self.licenses {
            push_message(&mut output, 2, license, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.eresult = Some(read_i32(field)?),
                2 => {
                    reserve_repeated(&mut output.licenses, limits)?;
                    output
                        .licenses
                        .push(ClientLicense::decode(field.value, limits)?);
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CMsgClientHello`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientHello {
    pub protocol_version: Option<u32>,
}

impl ClientHello {
    pub fn new(protocol_version: u32) -> Self {
        Self {
            protocol_version: Some(protocol_version),
        }
    }
}

impl ProtoMessage for ClientHello {
    const FULL_NAME: &'static str = "CMsgClientHello";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.protocol_version {
            push_u32(
                &mut output,
                generated::authentication::c_msg_client_hello::PROTOCOL_VERSION,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == generated::authentication::c_msg_client_hello::PROTOCOL_VERSION {
                output.protocol_version = Some(read_u32(field)?);
            }
        }
        Ok(output)
    }
}

/// `CMsgClientLogon`, limited to fields needed for the first session implementation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientLogon {
    pub protocol_version: Option<u32>,
    pub cell_id: Option<u32>,
    pub client_package_version: Option<u32>,
    pub client_language: Option<String>,
    pub client_os_type: Option<u32>,
    pub should_remember_password: Option<bool>,
    pub account_name: Option<String>,
    pub password: Option<SecretString>,
    pub client_instance_id: Option<u64>,
    pub two_factor_code: Option<SecretString>,
    pub access_token: Option<SecretString>,
    pub supports_rate_limit_response: Option<bool>,
    pub machine_id: Option<Vec<u8>>,
}

impl ClientLogon {
    pub fn anonymous(protocol_version: u32) -> Self {
        Self {
            protocol_version: Some(protocol_version),
            client_package_version: Some(1771),
            client_language: Some("english".to_owned()),
            client_os_type: Some((-184_i32) as u32),
            ..Self::default()
        }
    }
}

impl ProtoMessage for ClientLogon {
    const FULL_NAME: &'static str = "CMsgClientLogon";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.protocol_version {
            push_u32(
                &mut output,
                generated::authentication::c_msg_client_logon::PROTOCOL_VERSION,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.cell_id {
            push_u32(
                &mut output,
                generated::authentication::c_msg_client_logon::CELL_ID,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.client_package_version {
            push_u32(
                &mut output,
                generated::authentication::c_msg_client_logon::CLIENT_PACKAGE_VERSION,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.client_language.as_deref() {
            push_string(
                &mut output,
                generated::authentication::c_msg_client_logon::CLIENT_LANGUAGE,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.client_os_type {
            push_u32(
                &mut output,
                generated::authentication::c_msg_client_logon::CLIENT_OS_TYPE,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.should_remember_password {
            push_bool(
                &mut output,
                generated::authentication::c_msg_client_logon::SHOULD_REMEMBER_PASSWORD,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.account_name.as_deref() {
            push_string(
                &mut output,
                generated::authentication::c_msg_client_logon::ACCOUNT_NAME,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.password.as_ref() {
            push_string(
                &mut output,
                generated::authentication::c_msg_client_logon::PASSWORD,
                value.expose_secret(),
                limits,
            )?;
        }
        if let Some(value) = self.client_instance_id {
            push_u64(
                &mut output,
                generated::authentication::c_msg_client_logon::CLIENT_INSTANCE_ID,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.two_factor_code.as_ref() {
            push_string(
                &mut output,
                generated::authentication::c_msg_client_logon::TWO_FACTOR_CODE,
                value.expose_secret(),
                limits,
            )?;
        }
        if let Some(value) = self.access_token.as_ref() {
            push_string(
                &mut output,
                generated::authentication::c_msg_client_logon::ACCESS_TOKEN,
                value.expose_secret(),
                limits,
            )?;
        }
        if let Some(value) = self.supports_rate_limit_response {
            push_bool(
                &mut output,
                generated::authentication::c_msg_client_logon::SUPPORTS_RATE_LIMIT_RESPONSE,
                value,
                limits,
            )?;
        }
        if let Some(value) = &self.machine_id {
            push_bytes_field(
                &mut output,
                generated::authentication::c_msg_client_logon::MACHINE_ID,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                generated::authentication::c_msg_client_logon::PROTOCOL_VERSION => {
                    output.protocol_version = Some(read_u32(field)?)
                }
                generated::authentication::c_msg_client_logon::CELL_ID => {
                    output.cell_id = Some(read_u32(field)?)
                }
                generated::authentication::c_msg_client_logon::CLIENT_PACKAGE_VERSION => {
                    output.client_package_version = Some(read_u32(field)?)
                }
                generated::authentication::c_msg_client_logon::CLIENT_LANGUAGE => {
                    output.client_language = Some(read_string(field)?)
                }
                generated::authentication::c_msg_client_logon::CLIENT_OS_TYPE => {
                    output.client_os_type = Some(read_u32(field)?)
                }
                generated::authentication::c_msg_client_logon::SHOULD_REMEMBER_PASSWORD => {
                    output.should_remember_password = Some(read_bool(field)?)
                }
                generated::authentication::c_msg_client_logon::ACCOUNT_NAME => {
                    output.account_name = Some(read_string(field)?)
                }
                generated::authentication::c_msg_client_logon::PASSWORD => {
                    output.password = Some(SecretString::new(read_string(field)?))
                }
                generated::authentication::c_msg_client_logon::CLIENT_INSTANCE_ID => {
                    output.client_instance_id = Some(read_u64(field)?)
                }
                generated::authentication::c_msg_client_logon::TWO_FACTOR_CODE => {
                    output.two_factor_code = Some(SecretString::new(read_string(field)?))
                }
                generated::authentication::c_msg_client_logon::ACCESS_TOKEN => {
                    output.access_token = Some(SecretString::new(read_string(field)?))
                }
                generated::authentication::c_msg_client_logon::SUPPORTS_RATE_LIMIT_RESPONSE => {
                    output.supports_rate_limit_response = Some(read_bool(field)?)
                }
                generated::authentication::c_msg_client_logon::MACHINE_ID => {
                    output.machine_id = Some(read_bytes(field, limits)?)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CMsgClientLogonResponse` fields used by session bootstrap.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientLogonResponse {
    pub eresult: Option<i32>,
    pub legacy_out_of_game_heartbeat_seconds: Option<i32>,
    pub heartbeat_seconds: Option<i32>,
    pub account_flags: Option<u32>,
    pub cell_id: Option<u32>,
    pub client_supplied_steam_id: Option<u64>,
    pub client_instance_id: Option<u64>,
    /// The account's public profile name, when Steam reports one.
    pub vanity_url: Option<String>,
}

impl ProtoMessage for ClientLogonResponse {
    const FULL_NAME: &'static str = "CMsgClientLogonResponse";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.eresult {
            push_i32(
                &mut output,
                generated::authentication::c_msg_client_logon_response::ERESULT,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.legacy_out_of_game_heartbeat_seconds {
            push_i32(
                &mut output,
                generated::authentication::c_msg_client_logon_response::LEGACY_OUT_OF_GAME_HEARTBEAT_SECONDS,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.heartbeat_seconds {
            push_i32(
                &mut output,
                generated::authentication::c_msg_client_logon_response::HEARTBEAT_SECONDS,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.account_flags {
            push_u32(
                &mut output,
                generated::authentication::c_msg_client_logon_response::ACCOUNT_FLAGS,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.cell_id {
            push_u32(
                &mut output,
                generated::authentication::c_msg_client_logon_response::CELL_ID,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.client_supplied_steam_id {
            push_fixed64(
                &mut output,
                generated::authentication::c_msg_client_logon_response::CLIENT_SUPPLIED_STEAMID,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.client_instance_id {
            push_u64(
                &mut output,
                generated::authentication::c_msg_client_logon_response::CLIENT_INSTANCE_ID,
                value,
                limits,
            )?;
        }
        if let Some(value) = &self.vanity_url {
            push_string(
                &mut output,
                generated::authentication::c_msg_client_logon_response::VANITY_URL,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                generated::authentication::c_msg_client_logon_response::VANITY_URL => output.vanity_url = Some(read_string(field)?),
                generated::authentication::c_msg_client_logon_response::ERESULT => output.eresult = Some(read_i32(field)?),
                generated::authentication::c_msg_client_logon_response::LEGACY_OUT_OF_GAME_HEARTBEAT_SECONDS => output.legacy_out_of_game_heartbeat_seconds = Some(read_i32(field)?),
                generated::authentication::c_msg_client_logon_response::HEARTBEAT_SECONDS => output.heartbeat_seconds = Some(read_i32(field)?),
                generated::authentication::c_msg_client_logon_response::ACCOUNT_FLAGS => output.account_flags = Some(read_u32(field)?),
                generated::authentication::c_msg_client_logon_response::CELL_ID => output.cell_id = Some(read_u32(field)?),
                generated::authentication::c_msg_client_logon_response::CLIENT_SUPPLIED_STEAMID => output.client_supplied_steam_id = Some(read_fixed64(field)?),
                generated::authentication::c_msg_client_logon_response::CLIENT_INSTANCE_ID => output.client_instance_id = Some(read_u64(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CMsgClientHeartBeat`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientHeartbeat {
    pub send_reply: Option<bool>,
}

impl ProtoMessage for ClientHeartbeat {
    const FULL_NAME: &'static str = "CMsgClientHeartBeat";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.send_reply {
            push_bool(
                &mut output,
                generated::authentication::c_msg_client_heart_beat::SEND_REPLY,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == generated::authentication::c_msg_client_heart_beat::SEND_REPLY {
                output.send_reply = Some(read_bool(field)?);
            }
        }
        Ok(output)
    }
}

/// `CMsgClientLoggedOff`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientLoggedOff {
    pub eresult: Option<i32>,
}

impl ProtoMessage for ClientLoggedOff {
    const FULL_NAME: &'static str = "CMsgClientLoggedOff";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.eresult {
            push_i32(
                &mut output,
                generated::authentication::c_msg_client_logged_off::ERESULT,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == generated::authentication::c_msg_client_logged_off::ERESULT {
                output.eresult = Some(read_i32(field)?);
            }
        }
        Ok(output)
    }
}

/// `CMsgClientGetDepotDecryptionKey`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientGetDepotDecryptionKey {
    pub depot_id: Option<u32>,
    pub app_id: Option<u32>,
}

impl ProtoMessage for ClientGetDepotDecryptionKey {
    const FULL_NAME: &'static str = "CMsgClientGetDepotDecryptionKey";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use generated::authentication::c_msg_client_get_depot_decryption_key as fields;
        if let Some(value) = self.depot_id {
            push_u32(&mut output, fields::DEPOT_ID, value, limits)?;
        }
        if let Some(value) = self.app_id {
            push_u32(&mut output, fields::APP_ID, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::c_msg_client_get_depot_decryption_key as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::DEPOT_ID => output.depot_id = Some(read_u32(field)?),
                fields::APP_ID => output.app_id = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CMsgClientGetDepotDecryptionKeyResponse` with secret-safe formatting.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ClientGetDepotDecryptionKeyResponse {
    pub eresult: Option<i32>,
    pub depot_id: Option<u32>,
    pub depot_encryption_key: Option<Vec<u8>>,
}

/// A bounded ContentServerDirectory server entry used to select HTTPS CDN candidates.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentServerInfo {
    pub server_type: Option<String>,
    pub source_id: Option<i32>,
    pub cell_id: Option<i32>,
    pub load: Option<i32>,
    pub host: Option<String>,
    pub vhost: Option<String>,
    pub use_as_proxy: Option<bool>,
    pub https_support: Option<String>,
    pub allowed_app_ids: Vec<u32>,
}

impl ProtoMessage for ContentServerInfo {
    const FULL_NAME: &'static str = "CContentServerDirectory_ServerInfo";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.allowed_app_ids.len(), limits)?;
        let mut output = Vec::new();
        use generated::authentication::ccontent_server_directory_server_info as fields;
        if let Some(value) = &self.server_type {
            push_string(&mut output, fields::TYPE, value, limits)?;
        }
        if let Some(value) = self.source_id {
            push_i32(&mut output, fields::SOURCE_ID, value, limits)?;
        }
        if let Some(value) = self.cell_id {
            push_i32(&mut output, fields::CELL_ID, value, limits)?;
        }
        if let Some(value) = self.load {
            push_i32(&mut output, fields::LOAD, value, limits)?;
        }
        if let Some(value) = &self.host {
            push_string(&mut output, fields::HOST, value, limits)?;
        }
        if let Some(value) = &self.vhost {
            push_string(&mut output, fields::VHOST, value, limits)?;
        }
        if let Some(value) = self.use_as_proxy {
            push_bool(&mut output, fields::USE_AS_PROXY, value, limits)?;
        }
        if let Some(value) = &self.https_support {
            push_string(&mut output, fields::HTTPS_SUPPORT, value, limits)?;
        }
        for value in &self.allowed_app_ids {
            push_u32(&mut output, fields::ALLOWED_APP_IDS, *value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::ccontent_server_directory_server_info as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::TYPE => output.server_type = Some(read_string(field)?),
                fields::SOURCE_ID => output.source_id = Some(read_i32(field)?),
                fields::CELL_ID => output.cell_id = Some(read_i32(field)?),
                fields::LOAD => output.load = Some(read_i32(field)?),
                fields::HOST => output.host = Some(read_string(field)?),
                fields::VHOST => output.vhost = Some(read_string(field)?),
                fields::USE_AS_PROXY => output.use_as_proxy = Some(read_bool(field)?),
                fields::HTTPS_SUPPORT => output.https_support = Some(read_string(field)?),
                fields::ALLOWED_APP_IDS => {
                    read_repeated_u32(field, &mut output.allowed_app_ids, limits)?
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CContentServerDirectory_GetServersForSteamPipe_Request`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetServersForSteamPipeRequest {
    pub cell_id: Option<u32>,
    pub max_servers: Option<u32>,
}

impl ProtoMessage for GetServersForSteamPipeRequest {
    const FULL_NAME: &'static str = "CContentServerDirectory_GetServersForSteamPipe_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use generated::authentication::ccontent_server_directory_get_servers_for_steam_pipe_request as fields;
        if let Some(value) = self.cell_id {
            push_u32(&mut output, fields::CELL_ID, value, limits)?;
        }
        if let Some(value) = self.max_servers {
            push_u32(&mut output, fields::MAX_SERVERS, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::ccontent_server_directory_get_servers_for_steam_pipe_request as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::CELL_ID => output.cell_id = Some(read_u32(field)?),
                fields::MAX_SERVERS => output.max_servers = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CContentServerDirectory_GetServersForSteamPipe_Response`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetServersForSteamPipeResponse {
    pub servers: Vec<ContentServerInfo>,
    pub no_change: Option<bool>,
}

impl ProtoMessage for GetServersForSteamPipeResponse {
    const FULL_NAME: &'static str = "CContentServerDirectory_GetServersForSteamPipe_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.servers.len(), limits)?;
        let mut output = Vec::new();
        use generated::authentication::ccontent_server_directory_get_servers_for_steam_pipe_response as fields;
        for server in &self.servers {
            push_message(&mut output, fields::SERVERS, server, limits)?;
        }
        if let Some(value) = self.no_change {
            push_bool(&mut output, fields::NO_CHANGE, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::ccontent_server_directory_get_servers_for_steam_pipe_response as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::SERVERS => {
                    let count = output
                        .servers
                        .len()
                        .checked_add(1)
                        .ok_or(ProtoError::ArithmeticOverflow)?;
                    repeated_count(count, limits)?;
                    output
                        .servers
                        .try_reserve(1)
                        .map_err(|_| ProtoError::AllocationFailed)?;
                    output
                        .servers
                        .push(ContentServerInfo::decode(field.value, limits)?);
                }
                fields::NO_CHANGE => output.no_change = Some(read_bool(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

impl fmt::Debug for ClientGetDepotDecryptionKeyResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientGetDepotDecryptionKeyResponse")
            .field("eresult", &self.eresult)
            .field("depot_id", &self.depot_id)
            .field(
                "depot_encryption_key_len",
                &self.depot_encryption_key.as_ref().map(Vec::len),
            )
            .finish()
    }
}

impl ProtoMessage for ClientGetDepotDecryptionKeyResponse {
    const FULL_NAME: &'static str = "CMsgClientGetDepotDecryptionKeyResponse";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use generated::authentication::c_msg_client_get_depot_decryption_key_response as fields;
        if let Some(value) = self.eresult {
            push_i32(&mut output, fields::ERESULT, value, limits)?;
        }
        if let Some(value) = self.depot_id {
            push_u32(&mut output, fields::DEPOT_ID, value, limits)?;
        }
        if let Some(value) = self.depot_encryption_key.as_deref() {
            push_bytes_field(&mut output, fields::DEPOT_ENCRYPTION_KEY, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::c_msg_client_get_depot_decryption_key_response as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::ERESULT => output.eresult = Some(read_i32(field)?),
                fields::DEPOT_ID => output.depot_id = Some(read_u32(field)?),
                fields::DEPOT_ENCRYPTION_KEY => {
                    output.depot_encryption_key = Some(read_bytes(field, limits)?)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CContentServerDirectory_GetManifestRequestCode_Request`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetManifestRequestCodeRequest {
    pub app_id: Option<u32>,
    pub depot_id: Option<u32>,
    pub manifest_id: Option<u64>,
    pub app_branch: Option<String>,
    pub branch_password_hash: Option<SecretString>,
}

impl ProtoMessage for GetManifestRequestCodeRequest {
    const FULL_NAME: &'static str = "CContentServerDirectory_GetManifestRequestCode_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use generated::authentication::ccontent_server_directory_get_manifest_request_code_request as fields;
        if let Some(value) = self.app_id {
            push_u32(&mut output, fields::APP_ID, value, limits)?;
        }
        if let Some(value) = self.depot_id {
            push_u32(&mut output, fields::DEPOT_ID, value, limits)?;
        }
        if let Some(value) = self.manifest_id {
            push_u64(&mut output, fields::MANIFEST_ID, value, limits)?;
        }
        if let Some(value) = &self.app_branch {
            push_string(&mut output, fields::APP_BRANCH, value, limits)?;
        }
        if let Some(value) = &self.branch_password_hash {
            push_string(
                &mut output,
                fields::BRANCH_PASSWORD_HASH,
                value.expose_secret(),
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::ccontent_server_directory_get_manifest_request_code_request as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::APP_ID => output.app_id = Some(read_u32(field)?),
                fields::DEPOT_ID => output.depot_id = Some(read_u32(field)?),
                fields::MANIFEST_ID => output.manifest_id = Some(read_u64(field)?),
                fields::APP_BRANCH => output.app_branch = Some(read_string(field)?),
                fields::BRANCH_PASSWORD_HASH => {
                    output.branch_password_hash = Some(SecretString::new(read_string(field)?))
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CContentServerDirectory_GetManifestRequestCode_Response`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetManifestRequestCodeResponse {
    pub manifest_request_code: Option<u64>,
}

impl ProtoMessage for GetManifestRequestCodeResponse {
    const FULL_NAME: &'static str = "CContentServerDirectory_GetManifestRequestCode_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.manifest_request_code {
            push_u64(
                &mut output,
                generated::authentication::ccontent_server_directory_get_manifest_request_code_response::MANIFEST_REQUEST_CODE,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number
                == generated::authentication::ccontent_server_directory_get_manifest_request_code_response::MANIFEST_REQUEST_CODE
            {
                output.manifest_request_code = Some(read_u64(field)?);
            }
        }
        Ok(output)
    }
}

/// `CContentServerDirectory_GetCDNAuthToken_Request`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetCdnAuthTokenRequest {
    pub depot_id: Option<u32>,
    pub host_name: Option<String>,
    pub app_id: Option<u32>,
}

impl ProtoMessage for GetCdnAuthTokenRequest {
    const FULL_NAME: &'static str = "CContentServerDirectory_GetCDNAuthToken_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use generated::authentication::ccontent_server_directory_get_cdnauth_token_request as fields;
        if let Some(value) = self.depot_id {
            push_u32(&mut output, fields::DEPOT_ID, value, limits)?;
        }
        if let Some(value) = &self.host_name {
            push_string(&mut output, fields::HOST_NAME, value, limits)?;
        }
        if let Some(value) = self.app_id {
            push_u32(&mut output, fields::APP_ID, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::ccontent_server_directory_get_cdnauth_token_request as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::DEPOT_ID => output.depot_id = Some(read_u32(field)?),
                fields::HOST_NAME => output.host_name = Some(read_string(field)?),
                fields::APP_ID => output.app_id = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CContentServerDirectory_GetCDNAuthToken_Response`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetCdnAuthTokenResponse {
    pub token: Option<SecretString>,
    pub expiration_time: Option<u32>,
}

impl ProtoMessage for GetCdnAuthTokenResponse {
    const FULL_NAME: &'static str = "CContentServerDirectory_GetCDNAuthToken_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use generated::authentication::ccontent_server_directory_get_cdnauth_token_response as fields;
        if let Some(value) = &self.token {
            push_string(&mut output, fields::TOKEN, value.expose_secret(), limits)?;
        }
        if let Some(value) = self.expiration_time {
            push_u32(&mut output, fields::EXPIRATION_TIME, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use generated::authentication::ccontent_server_directory_get_cdnauth_token_response as fields;
        while let Some(field) = reader.next()? {
            match field.number {
                fields::TOKEN => output.token = Some(SecretString::new(read_string(field)?)),
                fields::EXPIRATION_TIME => output.expiration_time = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CMsgClientServiceMethodLegacy`, with the serialized method body kept opaque.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientServiceMethodLegacy {
    pub method_name: Option<String>,
    pub serialized_method: Option<Vec<u8>>,
    pub is_notification: Option<bool>,
}

impl ProtoMessage for ClientServiceMethodLegacy {
    const FULL_NAME: &'static str = "CMsgClientServiceMethodLegacy";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.method_name.as_deref() {
            push_string(&mut output, 1, value, limits)?;
        }
        if let Some(value) = self.serialized_method.as_deref() {
            push_bytes_field(&mut output, 2, value, limits)?;
        }
        if let Some(value) = self.is_notification {
            push_bool(&mut output, 3, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.method_name = Some(read_string(field)?),
                2 => output.serialized_method = Some(read_bytes(field, limits)?),
                3 => output.is_notification = Some(read_bool(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// `CMsgClientServiceMethodLegacyResponse`, with the response body kept opaque.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientServiceMethodLegacyResponse {
    pub method_name: Option<String>,
    pub serialized_method_response: Option<Vec<u8>>,
}

impl ProtoMessage for ClientServiceMethodLegacyResponse {
    const FULL_NAME: &'static str = "CMsgClientServiceMethodLegacyResponse";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.method_name.as_deref() {
            push_string(&mut output, 1, value, limits)?;
        }
        if let Some(value) = self.serialized_method_response.as_deref() {
            push_bytes_field(&mut output, 2, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.method_name = Some(read_string(field)?),
                2 => output.serialized_method_response = Some(read_bytes(field, limits)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

/// A bounded representation of `CMsgMulti`.
#[derive(Clone, Eq, PartialEq)]
pub struct MultiMessage {
    pub size_unzipped: Option<u32>,
    pub message_body: Vec<u8>,
}

impl fmt::Debug for MultiMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MultiMessage")
            .field("size_unzipped", &self.size_unzipped)
            .field("message_body_len", &self.message_body.len())
            .finish()
    }
}

impl MultiMessage {
    pub fn from_messages(messages: &[&[u8]], limits: ProtoLimits) -> Result<Self, ProtoError> {
        validate_limits(limits)?;
        repeated_count(messages.len(), limits)?;
        if u64::try_from(messages.len()).map_err(|_| ProtoError::ArithmeticOverflow)?
            > u64::from(limits.max_multi_messages)
        {
            return Err(ProtoError::MultiTooManyMessages {
                count: u64::try_from(messages.len()).map_err(|_| ProtoError::ArithmeticOverflow)?,
                limit: u64::from(limits.max_multi_messages),
            });
        }
        let mut body = Vec::new();
        for message in messages {
            let length =
                u64::try_from(message.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
            if length > u64::from(u32::MAX) || length > limits.max_message_bytes {
                return Err(ProtoError::MultiFrameTooLarge {
                    length,
                    limit: limits.max_message_bytes.min(u64::from(u32::MAX)),
                });
            }
            reserve(&mut body, 4, limits.max_field_bytes)?;
            body.extend_from_slice(
                &u32::try_from(length)
                    .map_err(|_| ProtoError::ArithmeticOverflow)?
                    .to_le_bytes(),
            );
            reserve(&mut body, length, limits.max_field_bytes)?;
            body.extend_from_slice(message);
        }
        Ok(Self {
            size_unzipped: Some(0),
            message_body: body,
        })
    }

    pub fn split_messages(&self, limits: ProtoLimits) -> Result<Vec<Vec<u8>>, ProtoError> {
        validate_limits(limits)?;
        let message_body = if let Some(size) = self.size_unzipped.filter(|size| *size != 0) {
            let declared = u64::from(size);
            if declared > limits.max_field_bytes {
                return Err(ProtoError::MultiFrameTooLarge {
                    length: declared,
                    limit: limits.max_field_bytes,
                });
            }
            let capacity = usize::try_from(declared).map_err(|_| ProtoError::AllocationFailed)?;
            let mut decoder = flate2::read::GzDecoder::new(self.message_body.as_slice());
            let mut output = Vec::new();
            output
                .try_reserve_exact(capacity)
                .map_err(|_| ProtoError::AllocationFailed)?;
            let read_limit = usize::try_from(limits.max_field_bytes)
                .map_err(|_| ProtoError::AllocationFailed)?
                .checked_add(1)
                .ok_or(ProtoError::ArithmeticOverflow)?;
            let mut bounded = (&mut decoder).take(u64::try_from(read_limit).unwrap_or(u64::MAX));
            std::io::Read::read_to_end(&mut bounded, &mut output)
                .map_err(|_| ProtoError::MultiDecompressionFailed)?;
            if output.len() > capacity || output.len() as u64 != declared {
                return Err(ProtoError::MultiDecompressionFailed);
            }
            output
        } else {
            self.message_body.clone()
        };
        let mut output = Vec::new();
        let mut cursor = 0_usize;
        while cursor < message_body.len() {
            let header_end = cursor
                .checked_add(4)
                .ok_or(ProtoError::ArithmeticOverflow)?;
            if header_end > message_body.len() {
                return Err(ProtoError::MultiTrailingBytes {
                    count: u64::try_from(message_body.len() - cursor)
                        .map_err(|_| ProtoError::ArithmeticOverflow)?,
                });
            }
            let length = u64::from(u32::from_le_bytes(
                message_body[cursor..header_end]
                    .try_into()
                    .map_err(|_| ProtoError::ArithmeticOverflow)?,
            ));
            if length > limits.max_message_bytes {
                return Err(ProtoError::MultiFrameTooLarge {
                    length,
                    limit: limits.max_message_bytes,
                });
            }
            let end = header_end
                .checked_add(usize::try_from(length).map_err(|_| ProtoError::ArithmeticOverflow)?)
                .ok_or(ProtoError::ArithmeticOverflow)?;
            if end > message_body.len() {
                return Err(ProtoError::Truncated {
                    needed: u64::try_from(end).map_err(|_| ProtoError::ArithmeticOverflow)?,
                    available: u64::try_from(message_body.len())
                        .map_err(|_| ProtoError::ArithmeticOverflow)?,
                });
            }
            let count = u64::try_from(output.len())
                .map_err(|_| ProtoError::ArithmeticOverflow)?
                .checked_add(1)
                .ok_or(ProtoError::ArithmeticOverflow)?;
            if count > u64::from(limits.max_multi_messages) {
                return Err(ProtoError::MultiTooManyMessages {
                    count,
                    limit: u64::from(limits.max_multi_messages),
                });
            }
            let mut message = Vec::new();
            message
                .try_reserve_exact(
                    usize::try_from(length).map_err(|_| ProtoError::ArithmeticOverflow)?,
                )
                .map_err(|_| ProtoError::AllocationFailed)?;
            message.extend_from_slice(&message_body[header_end..end]);
            output
                .try_reserve(1)
                .map_err(|_| ProtoError::AllocationFailed)?;
            output.push(message);
            cursor = end;
        }
        Ok(output)
    }
}

impl ProtoMessage for MultiMessage {
    const FULL_NAME: &'static str = "CMsgMulti";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        if u64::try_from(self.message_body.len()).map_err(|_| ProtoError::ArithmeticOverflow)?
            > limits.max_field_bytes
        {
            return Err(ProtoError::FieldTooLarge {
                length: u64::try_from(self.message_body.len())
                    .map_err(|_| ProtoError::ArithmeticOverflow)?,
                limit: limits.max_field_bytes,
            });
        }
        let mut output = Vec::new();
        if let Some(value) = self.size_unzipped {
            push_u32(&mut output, 1, value, limits)?;
        }
        if !self.message_body.is_empty() {
            push_bytes_field(&mut output, 2, &self.message_body, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self {
            size_unzipped: None,
            message_body: Vec::new(),
        };
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.size_unzipped = Some(read_u32(field)?),
                2 => output.message_body = read_bytes(field, limits)?,
                _ => {}
            }
        }
        Ok(output)
    }
}

/// One manifest chunk from `ContentManifestPayload.FileMapping.ChunkData`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ManifestChunk {
    pub sha: Option<Vec<u8>>,
    pub crc: Option<u32>,
    pub offset: Option<u64>,
    pub size_original: Option<u32>,
    pub size_compressed: Option<u32>,
}

impl ProtoMessage for ManifestChunk {
    const FULL_NAME: &'static str = "ContentManifestPayload.FileMapping.ChunkData";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.sha.as_deref() {
            push_bytes_field(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::SHA,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.crc {
            push_fixed32(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::CRC,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.offset {
            push_u64(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::OFFSET,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.size_original {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_ORIGINAL,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.size_compressed {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_COMPRESSED,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::SHA => {
                    output.sha = Some(read_bytes(field, limits)?)
                }
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::CRC => {
                    output.crc = Some(read_fixed32(field)?)
                }
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::OFFSET => {
                    output.offset = Some(read_u64(field)?)
                }
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_ORIGINAL => {
                    output.size_original = Some(read_u32(field)?)
                }
                generated::authentication::content_manifest_payload_file_mapping_chunk_data::CB_COMPRESSED => {
                    output.size_compressed = Some(read_u32(field)?)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// One file mapping from `ContentManifestPayload`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ManifestFile {
    pub filename: Option<String>,
    pub size: Option<u64>,
    pub flags: Option<u32>,
    pub sha_filename: Option<Vec<u8>>,
    pub sha_content: Option<Vec<u8>>,
    pub chunks: Vec<ManifestChunk>,
    pub linktarget: Option<String>,
}

impl ProtoMessage for ManifestFile {
    const FULL_NAME: &'static str = "ContentManifestPayload.FileMapping";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.chunks.len(), limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.filename.as_deref() {
            push_string(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping::FILENAME,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.size {
            push_u64(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping::SIZE,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.flags {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping::FLAGS,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.sha_filename.as_deref() {
            push_bytes_field(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping::SHA_FILENAME,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.sha_content.as_deref() {
            push_bytes_field(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping::SHA_CONTENT,
                value,
                limits,
            )?;
        }
        for chunk in &self.chunks {
            push_message(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping::CHUNKS,
                chunk,
                limits,
            )?;
        }
        if let Some(value) = self.linktarget.as_deref() {
            push_string(
                &mut output,
                generated::authentication::content_manifest_payload_file_mapping::LINKTARGET,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut total_chunks = 0_u64;
        Self::decode_with_chunk_limit(
            input,
            limits,
            limits.max_repeated_items,
            limits.max_field_bytes,
            u64::from(limits.max_repeated_items),
            &mut total_chunks,
            false,
        )
    }
}

impl ManifestFile {
    #[allow(clippy::too_many_arguments)]
    fn decode_with_chunk_limit(
        input: &[u8],
        mut limits: ProtoLimits,
        max_chunks: u32,
        max_path_bytes: u64,
        max_total_chunks: u64,
        total_chunks: &mut u64,
        require_chunk_fields: bool,
    ) -> Result<Self, ProtoError> {
        validate_limits(limits)?;
        if max_chunks == 0 {
            return Err(ProtoError::InvalidLimits);
        }
        if max_total_chunks == 0 {
            return Err(ProtoError::InvalidLimits);
        }
        limits.max_repeated_items = limits.max_repeated_items.min(max_chunks);
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                generated::authentication::content_manifest_payload_file_mapping::FILENAME => {
                    let value = read_string_limited(field, max_path_bytes)?;
                    output.filename = Some(value)
                }
                generated::authentication::content_manifest_payload_file_mapping::SIZE => {
                    output.size = Some(read_u64(field)?)
                }
                generated::authentication::content_manifest_payload_file_mapping::FLAGS => {
                    output.flags = Some(read_u32(field)?)
                }
                generated::authentication::content_manifest_payload_file_mapping::SHA_FILENAME => {
                    let value = read_bytes(field, limits)?;
                    output.sha_filename = Some(value)
                }
                generated::authentication::content_manifest_payload_file_mapping::SHA_CONTENT => {
                    let value = read_bytes(field, limits)?;
                    output.sha_content = Some(value)
                }
                generated::authentication::content_manifest_payload_file_mapping::CHUNKS => {
                    let count = output
                        .chunks
                        .len()
                        .checked_add(1)
                        .ok_or(ProtoError::ArithmeticOverflow)?;
                    repeated_count(count, limits)?;
                    let total_count = total_chunks
                        .checked_add(1)
                        .ok_or(ProtoError::ArithmeticOverflow)?;
                    if total_count > max_total_chunks {
                        return Err(ProtoError::TooManyRepeatedItems {
                            count: total_count,
                            limit: max_total_chunks,
                        });
                    }
                    if require_chunk_fields {
                        validate_manifest_chunk_required_fields(field.value, limits)?;
                    }
                    output
                        .chunks
                        .try_reserve_exact(1)
                        .map_err(|_| ProtoError::AllocationFailed)?;
                    *total_chunks = total_count;
                    output
                        .chunks
                        .push(ManifestChunk::decode(field.value, limits)?);
                }
                generated::authentication::content_manifest_payload_file_mapping::LINKTARGET => {
                    let value = read_string_limited(field, max_path_bytes)?;
                    output.linktarget = Some(value)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

const MANIFEST_FILE_MEMORY_ESTIMATE: u64 = 4 * 1024;
const MANIFEST_CHUNK_MEMORY_ESTIMATE: u64 = 2 * 1024;
const MANIFEST_VARIABLE_MEMORY_MULTIPLIER: u64 = 8;

/// Estimates the owned memory needed to decode a bounded Manifest payload and retain its
/// protocol-neutral validation model. The scan does not allocate and is intentionally conservative
/// for strings, hashes, collection capacity, and the validation indexes. Generic protobuf bytes
/// remain wire-valid at any bounded length; the strict wrapper applies the real Manifest SHA-1 rule.
pub fn estimate_manifest_decoded_bytes(
    input: &[u8],
    limits: ProtoLimits,
    max_mappings: u32,
    max_chunks_per_mapping: u32,
    max_path_bytes: u64,
    max_total_chunks: u64,
) -> Result<u64, ProtoError> {
    estimate_manifest_decoded_bytes_internal(
        input,
        limits,
        max_mappings,
        max_chunks_per_mapping,
        max_path_bytes,
        max_total_chunks,
        false,
    )
}

/// Estimates a real Manifest payload while applying its exact 20-byte SHA field policy.
pub fn estimate_manifest_decoded_bytes_strict(
    input: &[u8],
    limits: ProtoLimits,
    max_mappings: u32,
    max_chunks_per_mapping: u32,
    max_path_bytes: u64,
    max_total_chunks: u64,
) -> Result<u64, ProtoError> {
    estimate_manifest_decoded_bytes_internal(
        input,
        limits,
        max_mappings,
        max_chunks_per_mapping,
        max_path_bytes,
        max_total_chunks,
        true,
    )
}

fn estimate_manifest_decoded_bytes_internal(
    input: &[u8],
    limits: ProtoLimits,
    max_mappings: u32,
    max_chunks_per_mapping: u32,
    max_path_bytes: u64,
    max_total_chunks: u64,
    require_sha1: bool,
) -> Result<u64, ProtoError> {
    validate_limits(limits)?;
    if max_mappings == 0 || max_chunks_per_mapping == 0 || max_total_chunks == 0 {
        return Err(ProtoError::InvalidLimits);
    }
    let mut mapping_limits = limits;
    mapping_limits.max_repeated_items = limits.max_repeated_items.min(max_mappings);
    let mut reader = Reader::new(input, mapping_limits)?;
    let mut estimate = 0_u64;
    let mut mapping_count = 0_u64;
    let mut total_chunks = 0_u64;
    while let Some(field) = reader.next()? {
        if field.number != generated::authentication::content_manifest_payload::MAPPINGS {
            continue;
        }
        mapping_count = mapping_count
            .checked_add(1)
            .ok_or(ProtoError::ArithmeticOverflow)?;
        if mapping_count > u64::from(max_mappings) {
            return Err(ProtoError::TooManyRepeatedItems {
                count: mapping_count,
                limit: u64::from(max_mappings),
            });
        }
        add_manifest_memory_estimate(&mut estimate, MANIFEST_FILE_MEMORY_ESTIMATE)?;
        let mut file_reader = Reader::new(field.value, limits)?;
        let mut chunk_count = 0_u64;
        while let Some(file_field) = file_reader.next()? {
            match file_field.number {
                generated::authentication::content_manifest_payload_file_mapping::FILENAME
                | generated::authentication::content_manifest_payload_file_mapping::LINKTARGET => {
                    let length = manifest_length_delimited(file_field, max_path_bytes)?;
                    add_manifest_memory_estimate(
                        &mut estimate,
                        length
                            .checked_mul(MANIFEST_VARIABLE_MEMORY_MULTIPLIER)
                            .ok_or(ProtoError::ArithmeticOverflow)?,
                    )?;
                }
                generated::authentication::content_manifest_payload_file_mapping::SHA_FILENAME
                | generated::authentication::content_manifest_payload_file_mapping::SHA_CONTENT => {
                    let length = manifest_length_delimited(file_field, limits.max_field_bytes)?;
                    if require_sha1 && length != 20 {
                        return Err(ProtoError::InvalidValue {
                            field: file_field.number,
                        });
                    }
                    add_manifest_memory_estimate(
                        &mut estimate,
                        length
                            .checked_mul(MANIFEST_VARIABLE_MEMORY_MULTIPLIER)
                            .ok_or(ProtoError::ArithmeticOverflow)?,
                    )?;
                }
                generated::authentication::content_manifest_payload_file_mapping::CHUNKS => {
                    chunk_count = chunk_count
                        .checked_add(1)
                        .ok_or(ProtoError::ArithmeticOverflow)?;
                    if chunk_count > u64::from(max_chunks_per_mapping) {
                        return Err(ProtoError::TooManyRepeatedItems {
                            count: chunk_count,
                            limit: u64::from(max_chunks_per_mapping),
                        });
                    }
                    total_chunks = total_chunks
                        .checked_add(1)
                        .ok_or(ProtoError::ArithmeticOverflow)?;
                    if total_chunks > max_total_chunks {
                        return Err(ProtoError::TooManyRepeatedItems {
                            count: total_chunks,
                            limit: max_total_chunks,
                        });
                    }
                    add_manifest_memory_estimate(&mut estimate, MANIFEST_CHUNK_MEMORY_ESTIMATE)?;
                    let mut chunk_reader = Reader::new(file_field.value, limits)?;
                    while let Some(chunk_field) = chunk_reader.next()? {
                        if chunk_field.number
                            == generated::authentication::content_manifest_payload_file_mapping_chunk_data::SHA
                        {
                            let length =
                                manifest_length_delimited(chunk_field, limits.max_field_bytes)?;
                            if require_sha1 && length != 20 {
                                return Err(ProtoError::InvalidValue {
                                    field: chunk_field.number,
                                });
                            }
                            add_manifest_memory_estimate(
                                &mut estimate,
                                length
                                    .checked_mul(MANIFEST_VARIABLE_MEMORY_MULTIPLIER)
                                    .ok_or(ProtoError::ArithmeticOverflow)?,
                            )?;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(estimate)
}

fn add_manifest_memory_estimate(estimate: &mut u64, additional: u64) -> Result<(), ProtoError> {
    *estimate = estimate
        .checked_add(additional)
        .ok_or(ProtoError::ArithmeticOverflow)?;
    Ok(())
}

fn manifest_length_delimited(field: Field<'_>, limit: u64) -> Result<u64, ProtoError> {
    if field.wire_type != 2 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 2,
            actual: field.wire_type,
        });
    }
    let length = u64::try_from(field.value.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
    if length > limit {
        return Err(ProtoError::FieldTooLarge { length, limit });
    }
    Ok(length)
}

/// Real Steam manifest payload structure, independent from the repository's synthetic SCMF format.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentManifestPayload {
    pub mappings: Vec<ManifestFile>,
}

impl ProtoMessage for ContentManifestPayload {
    const FULL_NAME: &'static str = "ContentManifestPayload";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.mappings.len(), limits)?;
        let mut output = Vec::new();
        for mapping in &self.mappings {
            push_message(&mut output, 1, mapping, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        Self::decode_with_manifest_limits(
            input,
            limits,
            limits.max_repeated_items,
            limits.max_repeated_items,
            limits.max_field_bytes,
            u64::from(limits.max_repeated_items),
        )
    }
}

impl ContentManifestPayload {
    /// Decodes the payload with separate bounds for file mappings and chunks per mapping.
    ///
    /// The general protobuf limit has one repeated-item budget, while a content Manifest needs
    /// independent budgets for these two nested collections. Keeping this distinction in the wire
    /// codec prevents a caller's smaller Manifest limits from being bypassed during decoding.
    pub fn decode_with_manifest_limits(
        input: &[u8],
        limits: ProtoLimits,
        max_mappings: u32,
        max_chunks_per_mapping: u32,
        max_path_bytes: u64,
        max_total_chunks: u64,
    ) -> Result<Self, ProtoError> {
        Self::decode_with_manifest_limits_and_memory_internal(
            input,
            limits,
            max_mappings,
            max_chunks_per_mapping,
            max_path_bytes,
            max_total_chunks,
            u64::MAX,
            false,
        )
    }

    /// Decodes the payload with collection bounds and a conservative decoded-memory estimate.
    pub fn decode_with_manifest_limits_and_memory(
        input: &[u8],
        limits: ProtoLimits,
        max_mappings: u32,
        max_chunks_per_mapping: u32,
        max_path_bytes: u64,
        max_total_chunks: u64,
        max_decoded_memory_estimate: u64,
    ) -> Result<Self, ProtoError> {
        Self::decode_with_manifest_limits_and_memory_internal(
            input,
            limits,
            max_mappings,
            max_chunks_per_mapping,
            max_path_bytes,
            max_total_chunks,
            max_decoded_memory_estimate,
            false,
        )
    }

    /// Decodes a real Manifest payload while requiring every chunk field needed by the structural
    /// validator. This rejects incomplete chunk records before retaining them in the output model.
    pub fn decode_with_manifest_limits_and_memory_strict(
        input: &[u8],
        limits: ProtoLimits,
        max_mappings: u32,
        max_chunks_per_mapping: u32,
        max_path_bytes: u64,
        max_total_chunks: u64,
        max_decoded_memory_estimate: u64,
    ) -> Result<Self, ProtoError> {
        Self::decode_with_manifest_limits_and_memory_internal(
            input,
            limits,
            max_mappings,
            max_chunks_per_mapping,
            max_path_bytes,
            max_total_chunks,
            max_decoded_memory_estimate,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_with_manifest_limits_and_memory_internal(
        input: &[u8],
        limits: ProtoLimits,
        max_mappings: u32,
        max_chunks_per_mapping: u32,
        max_path_bytes: u64,
        max_total_chunks: u64,
        max_decoded_memory_estimate: u64,
        require_chunk_fields: bool,
    ) -> Result<Self, ProtoError> {
        validate_limits(limits)?;
        if max_mappings == 0 || max_chunks_per_mapping == 0 {
            return Err(ProtoError::InvalidLimits);
        }
        if max_total_chunks == 0 || max_decoded_memory_estimate == 0 {
            return Err(ProtoError::InvalidLimits);
        }
        let estimated = if require_chunk_fields {
            estimate_manifest_decoded_bytes_strict(
                input,
                limits,
                max_mappings,
                max_chunks_per_mapping,
                max_path_bytes,
                max_total_chunks,
            )?
        } else {
            estimate_manifest_decoded_bytes(
                input,
                limits,
                max_mappings,
                max_chunks_per_mapping,
                max_path_bytes,
                max_total_chunks,
            )?
        };
        if estimated > max_decoded_memory_estimate {
            return Err(ProtoError::DecodedMemoryEstimateExceeded {
                requested: estimated,
                limit: max_decoded_memory_estimate,
            });
        }
        let mut mapping_limits = limits;
        mapping_limits.max_repeated_items = limits.max_repeated_items.min(max_mappings);
        let mut reader = Reader::new(input, mapping_limits)?;
        let mut output = Self::default();
        let mut total_chunks = 0_u64;
        while let Some(field) = reader.next()? {
            if field.number == generated::authentication::content_manifest_payload::MAPPINGS {
                let count = output
                    .mappings
                    .len()
                    .checked_add(1)
                    .ok_or(ProtoError::ArithmeticOverflow)?;
                repeated_count(count, mapping_limits)?;
                output
                    .mappings
                    .try_reserve_exact(1)
                    .map_err(|_| ProtoError::AllocationFailed)?;
                output.mappings.push(ManifestFile::decode_with_chunk_limit(
                    field.value,
                    limits,
                    max_chunks_per_mapping,
                    max_path_bytes,
                    max_total_chunks,
                    &mut total_chunks,
                    require_chunk_fields,
                )?);
            }
        }
        Ok(output)
    }
}

/// Real Steam manifest metadata.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentManifestMetadata {
    pub depot_id: Option<u32>,
    pub gid_manifest: Option<u64>,
    pub creation_time: Option<u32>,
    pub filenames_encrypted: Option<bool>,
    pub disk_size_original: Option<u64>,
    pub disk_size_compressed: Option<u64>,
    pub unique_chunks: Option<u32>,
    pub crc_encrypted: Option<u32>,
    pub crc_clear: Option<u32>,
}

impl ProtoMessage for ContentManifestMetadata {
    const FULL_NAME: &'static str = "ContentManifestMetadata";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.depot_id {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_metadata::DEPOT_ID,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.gid_manifest {
            push_u64(
                &mut output,
                generated::authentication::content_manifest_metadata::GID_MANIFEST,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.creation_time {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_metadata::CREATION_TIME,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.filenames_encrypted {
            push_bool(
                &mut output,
                generated::authentication::content_manifest_metadata::FILENAMES_ENCRYPTED,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.disk_size_original {
            push_u64(
                &mut output,
                generated::authentication::content_manifest_metadata::CB_DISK_ORIGINAL,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.disk_size_compressed {
            push_u64(
                &mut output,
                generated::authentication::content_manifest_metadata::CB_DISK_COMPRESSED,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.unique_chunks {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_metadata::UNIQUE_CHUNKS,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.crc_encrypted {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_metadata::CRC_ENCRYPTED,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.crc_clear {
            push_u32(
                &mut output,
                generated::authentication::content_manifest_metadata::CRC_CLEAR,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                generated::authentication::content_manifest_metadata::DEPOT_ID => {
                    output.depot_id = Some(read_u32(field)?)
                }
                generated::authentication::content_manifest_metadata::GID_MANIFEST => {
                    output.gid_manifest = Some(read_u64(field)?)
                }
                generated::authentication::content_manifest_metadata::CREATION_TIME => {
                    output.creation_time = Some(read_u32(field)?)
                }
                generated::authentication::content_manifest_metadata::FILENAMES_ENCRYPTED => {
                    output.filenames_encrypted = Some(read_bool(field)?)
                }
                generated::authentication::content_manifest_metadata::CB_DISK_ORIGINAL => {
                    output.disk_size_original = Some(read_u64(field)?)
                }
                generated::authentication::content_manifest_metadata::CB_DISK_COMPRESSED => {
                    output.disk_size_compressed = Some(read_u64(field)?)
                }
                generated::authentication::content_manifest_metadata::UNIQUE_CHUNKS => {
                    output.unique_chunks = Some(read_u32(field)?)
                }
                generated::authentication::content_manifest_metadata::CRC_ENCRYPTED => {
                    output.crc_encrypted = Some(read_u32(field)?)
                }
                generated::authentication::content_manifest_metadata::CRC_CLEAR => {
                    output.crc_clear = Some(read_u32(field)?)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// Real Steam Manifest signature bytes. The signature algorithm and verification key policy are
/// intentionally outside this codec until the downloaded Manifest envelope is established.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ContentManifestSignature {
    pub signature: Option<Vec<u8>>,
}

impl fmt::Debug for ContentManifestSignature {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentManifestSignature")
            .field("signature_len", &self.signature.as_ref().map(Vec::len))
            .finish()
    }
}

impl ProtoMessage for ContentManifestSignature {
    const FULL_NAME: &'static str = "ContentManifestSignature";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = self.signature.as_deref() {
            push_bytes_field(
                &mut output,
                generated::authentication::content_manifest_signature::SIGNATURE,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        Self::decode_with_signature_limit(input, limits, limits.max_field_bytes)
    }
}

impl ContentManifestSignature {
    /// Decodes signature bytes with a caller-provided bound smaller than the generic field limit.
    pub fn decode_with_signature_limit(
        input: &[u8],
        limits: ProtoLimits,
        max_signature_bytes: u64,
    ) -> Result<Self, ProtoError> {
        validate_limits(limits)?;
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == generated::authentication::content_manifest_signature::SIGNATURE {
                output.signature = Some(read_bytes_limited(field, max_signature_bytes)?);
            }
        }
        Ok(output)
    }

    /// Decodes signature bytes while checking the caller's conservative decoded-memory estimate.
    pub fn decode_with_signature_limit_and_memory(
        input: &[u8],
        limits: ProtoLimits,
        max_signature_bytes: u64,
        max_decoded_memory_estimate: u64,
    ) -> Result<Self, ProtoError> {
        validate_limits(limits)?;
        if max_decoded_memory_estimate == 0 {
            return Err(ProtoError::InvalidLimits);
        }
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == generated::authentication::content_manifest_signature::SIGNATURE {
                let length =
                    u64::try_from(field.value.len()).map_err(|_| ProtoError::ArithmeticOverflow)?;
                if length > max_signature_bytes {
                    return Err(ProtoError::FieldTooLarge {
                        length,
                        limit: max_signature_bytes,
                    });
                }
                let required = length
                    .checked_mul(4)
                    .ok_or(ProtoError::ArithmeticOverflow)?;
                if required > max_decoded_memory_estimate {
                    return Err(ProtoError::DecodedMemoryEstimateExceeded {
                        requested: required,
                        limit: max_decoded_memory_estimate,
                    });
                }
                output.signature = Some(read_bytes_limited(field, max_signature_bytes)?);
            }
        }
        Ok(output)
    }
}

fn read_u64(field: Field<'_>) -> Result<u64, ProtoError> {
    if field.wire_type != 0 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 0,
            actual: field.wire_type,
        });
    }
    let mut cursor = 0;
    read_varint(field.value, &mut cursor)
}

fn read_fixed32(field: Field<'_>) -> Result<u32, ProtoError> {
    if field.wire_type != 5 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 5,
            actual: field.wire_type,
        });
    }
    Ok(u32::from_le_bytes(
        field
            .value
            .try_into()
            .map_err(|_| ProtoError::ArithmeticOverflow)?,
    ))
}

fn push_u64(
    output: &mut Vec<u8>,
    field: u32,
    value: u64,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_key(output, field, 0, limits)?;
    push_varint(output, value, limits)
}

fn push_fixed32(
    output: &mut Vec<u8>,
    field: u32,
    value: u32,
    limits: ProtoLimits,
) -> Result<(), ProtoError> {
    push_key(output, field, 5, limits)?;
    reserve(output, 4, limits.max_message_bytes)?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ProtoLimits {
        ProtoLimits {
            max_message_bytes: 4096,
            max_field_bytes: 1024,
            max_fields: 32,
            max_repeated_items: 8,
            max_multi_messages: 4,
        }
    }

    #[test]
    fn client_logon_round_trips_and_redacts_secrets() {
        let message = ClientLogon {
            protocol_version: Some(1),
            client_language: Some("english".to_owned()),
            account_name: Some("account".to_owned()),
            password: Some(SecretString::new("password")),
            two_factor_code: Some(SecretString::new("123456")),
            machine_id: Some(synthetic_machine_id(b"test-machine")),
            ..ClientLogon::anonymous(1)
        };
        let encoded = message.encode(limits()).unwrap();
        let decoded = ClientLogon::decode(&encoded, limits()).unwrap();
        assert_eq!(decoded, message);
        let debug = format!("{decoded:?}");
        assert!(!debug.contains("123456"));
        assert!(debug.matches("SecretString([REDACTED])").count() >= 2);
    }

    #[test]
    fn synthetic_machine_id_is_bounded_stable_and_seed_specific() {
        let first = synthetic_machine_id(b"machine-a");
        let repeat = synthetic_machine_id(b"machine-a");
        let other = synthetic_machine_id(b"machine-b");

        assert_eq!(first.len(), 155);
        assert_eq!(first, repeat);
        assert_ne!(first, other);
        assert!(first.starts_with(b"\0MessageObject\0\x01BB3\0"));
        assert_eq!(&first[first.len() - 2..], &[8, 8]);
    }

    #[test]
    fn client_instance_ids_use_uint64_varints() {
        let logon = ClientLogon {
            client_instance_id: Some(128),
            ..ClientLogon::default()
        };
        assert_eq!(logon.encode(limits()).unwrap(), [0xa0, 0x06, 0x80, 0x01]);
        assert_eq!(
            ClientLogon::decode(&[0xa0, 0x06, 0x80, 0x01], limits()).unwrap(),
            logon
        );
        assert!(matches!(
            ClientLogon::decode(&[0xa1, 0x06, 0, 0, 0, 0, 0, 0, 0, 0], limits()),
            Err(ProtoError::WrongWireType {
                field: 100,
                expected: 0,
                actual: 1,
            })
        ));

        let response = ClientLogonResponse {
            client_instance_id: Some(128),
            ..ClientLogonResponse::default()
        };
        assert_eq!(response.encode(limits()).unwrap(), [0xd8, 0x01, 0x80, 0x01]);
        assert_eq!(
            ClientLogonResponse::decode(&[0xd8, 0x01, 0x80, 0x01], limits()).unwrap(),
            response
        );
        assert!(matches!(
            ClientLogonResponse::decode(&[0xd9, 0x01, 0, 0, 0, 0, 0, 0, 0, 0], limits()),
            Err(ProtoError::WrongWireType {
                field: 27,
                expected: 0,
                actual: 1,
            })
        ));
    }

    #[test]
    fn depot_key_messages_round_trip_and_redact_key_bytes() {
        let request = ClientGetDepotDecryptionKey {
            depot_id: Some(20),
            app_id: Some(10),
        };
        let encoded = request.encode(limits()).unwrap();
        assert_eq!(
            ClientGetDepotDecryptionKey::decode(&encoded, limits()).unwrap(),
            request
        );

        let response = ClientGetDepotDecryptionKeyResponse {
            eresult: Some(1),
            depot_id: Some(20),
            depot_encryption_key: Some(vec![0x5a; 32]),
        };
        let encoded = response.encode(limits()).unwrap();
        let decoded = ClientGetDepotDecryptionKeyResponse::decode(&encoded, limits()).unwrap();
        assert_eq!(decoded, response);
        let debug = format!("{decoded:?}");
        assert!(debug.contains("depot_encryption_key_len: Some(32)"));
        assert!(!debug.contains("90"));

        let typed = TypedMessage::ClientGetDepotDecryptionKeyResponse(response);
        let (emsg, body) = encode_typed_message(&typed, limits()).unwrap();
        assert_eq!(emsg, message_ids::CLIENT_GET_DEPOT_DECRYPTION_KEY_RESPONSE);
        assert_eq!(decode_typed_message(emsg, &body, limits()).unwrap(), typed);
    }

    #[test]
    fn content_server_directory_messages_round_trip_and_redact_auth_token() {
        let manifest = GetManifestRequestCodeRequest {
            app_id: Some(10),
            depot_id: Some(20),
            manifest_id: Some(30),
            app_branch: Some("public".to_owned()),
            branch_password_hash: Some(SecretString::new("branch-secret")),
        };
        let encoded = manifest.encode(limits()).unwrap();
        assert_eq!(
            GetManifestRequestCodeRequest::decode(&encoded, limits()).unwrap(),
            manifest
        );
        let manifest_response = GetManifestRequestCodeResponse {
            manifest_request_code: Some(40),
        };
        assert_eq!(
            GetManifestRequestCodeResponse::decode(
                &manifest_response.encode(limits()).unwrap(),
                limits()
            )
            .unwrap(),
            manifest_response
        );

        let token_request = GetCdnAuthTokenRequest {
            depot_id: Some(20),
            host_name: Some("cdn.example".to_owned()),
            app_id: Some(10),
        };
        assert_eq!(
            GetCdnAuthTokenRequest::decode(&token_request.encode(limits()).unwrap(), limits())
                .unwrap(),
            token_request
        );
        let token_response = GetCdnAuthTokenResponse {
            token: Some(SecretString::new("cdn-secret")),
            expiration_time: Some(1234),
        };
        let decoded =
            GetCdnAuthTokenResponse::decode(&token_response.encode(limits()).unwrap(), limits())
                .unwrap();
        assert_eq!(decoded, token_response);
        let debug = format!("{decoded:?}");
        assert!(!debug.contains("cdn-secret"));
        assert!(!debug.contains("branch-secret"));
    }

    #[test]
    fn content_server_directory_server_list_is_bounded_and_round_trips() {
        let response = GetServersForSteamPipeResponse {
            servers: vec![ContentServerInfo {
                server_type: Some("CDN".to_owned()),
                source_id: Some(1),
                cell_id: Some(2),
                load: Some(3),
                host: Some("cdn.example".to_owned()),
                vhost: Some("cdn.example".to_owned()),
                use_as_proxy: Some(false),
                https_support: Some("443".to_owned()),
                allowed_app_ids: vec![7],
            }],
            no_change: Some(false),
        };
        let encoded = response.encode(limits()).unwrap();
        assert_eq!(
            GetServersForSteamPipeResponse::decode(&encoded, limits()).unwrap(),
            response
        );
        let small_limits = ProtoLimits {
            max_repeated_items: 0,
            ..limits()
        };
        assert!(matches!(
            response.encode(small_limits),
            Err(ProtoError::InvalidLimits)
        ));
    }

    #[test]
    fn pics_access_tokens_round_trip_and_redact_secret_values() {
        let request = PicsAccessTokenRequest {
            package_ids: vec![20, 21],
            app_ids: vec![10],
        };
        assert_eq!(
            PicsAccessTokenRequest::decode(&request.encode(limits()).unwrap(), limits()).unwrap(),
            request
        );
        let response = PicsAccessTokenResponse {
            package_access_tokens: vec![PicsPackageAccessToken {
                package_id: 20,
                access_token: SecretU64::new(0x1122),
            }],
            package_denied_ids: vec![21],
            app_access_tokens: vec![PicsAppAccessToken {
                app_id: 10,
                access_token: SecretU64::new(0x3344),
            }],
            app_denied_ids: Vec::new(),
        };
        let decoded =
            PicsAccessTokenResponse::decode(&response.encode(limits()).unwrap(), limits()).unwrap();
        assert_eq!(decoded, response);
        let debug = format!("{decoded:?}");
        assert!(!debug.contains("1122"));
        assert!(!debug.contains("3344"));
    }

    #[test]
    fn pics_product_info_round_trip_keeps_product_buffers_bounded() {
        let request = PicsProductInfoRequest {
            packages: vec![PicsProductPackageInfoRequest {
                package_id: 20,
                access_token: SecretU64::new(0x1122),
            }],
            apps: vec![PicsProductAppInfoRequest {
                app_id: 10,
                access_token: SecretU64::new(0x3344),
                only_public_obsolete: Some(false),
            }],
            meta_data_only: Some(false),
            num_prev_failed: Some(0),
            supports_package_tokens_obsolete: Some(1),
            sequence_number: Some(4),
            single_response: Some(true),
        };
        assert_eq!(
            PicsProductInfoRequest::decode(&request.encode(limits()).unwrap(), limits()).unwrap(),
            request
        );
        let response = PicsProductInfoResponse {
            apps: vec![PicsProductAppInfo {
                app_id: Some(10),
                change_number: Some(4),
                buffer: Some(vec![1, 2, 3]),
                size: Some(3),
                ..PicsProductAppInfo::default()
            }],
            unknown_app_ids: vec![11],
            packages: vec![PicsProductPackageInfo {
                package_id: Some(20),
                buffer: Some(vec![4, 5]),
                size: Some(2),
                ..PicsProductPackageInfo::default()
            }],
            unknown_package_ids: vec![],
            meta_data_only: Some(false),
            response_pending: Some(false),
            http_min_size: Some(128),
            http_host: Some("cdn.example".to_owned()),
        };
        assert_eq!(
            PicsProductInfoResponse::decode(&response.encode(limits()).unwrap(), limits()).unwrap(),
            response
        );
    }

    #[test]
    fn manifest_signature_round_trips_without_exposing_signature_bytes() {
        let signature = ContentManifestSignature {
            signature: Some(vec![0x5a; 128]),
        };
        let encoded = signature.encode(limits()).unwrap();
        let decoded = ContentManifestSignature::decode(&encoded, limits()).unwrap();
        assert_eq!(decoded, signature);
        let debug = format!("{decoded:?}");
        assert!(debug.contains("signature_len: Some(128)"));
        assert!(!debug.contains("90"));
    }

    #[test]
    fn license_list_round_trips_all_fields_and_redacts_access_token() {
        let license = ClientLicense {
            package_id: Some(20),
            time_created: Some(1_700_000_000),
            time_next_process: Some(1_700_000_100),
            minute_limit: Some(-1),
            minutes_used: Some(42),
            payment_method: Some(3),
            flags: Some(5),
            purchase_country_code: Some("US".to_owned()),
            license_type: Some(6),
            territory_code: Some(7),
            change_number: Some(8),
            owner_id: Some(9),
            initial_period: Some(10),
            initial_time_unit: Some(11),
            renewal_period: Some(12),
            renewal_time_unit: Some(13),
            access_token: Some(SecretU64::new(0x1122_3344_5566_7788)),
            master_package_id: Some(14),
        };
        let response = ClientLicenseList {
            eresult: Some(1),
            licenses: vec![license],
        };
        let decoded =
            ClientLicenseList::decode(&response.encode(limits()).unwrap(), limits()).unwrap();
        assert_eq!(decoded, response);
        let debug = format!("{decoded:?}");
        assert!(!debug.contains("1122"));
        assert!(debug.contains("SecretU64([REDACTED])"));
    }

    #[test]
    fn unknown_fields_are_skipped_and_malformed_wire_is_rejected() {
        let mut encoded = ClientHello::new(1).encode(limits()).unwrap();
        encoded.extend_from_slice(&[0x18, 0x07]);
        assert_eq!(
            ClientHello::decode(&encoded, limits())
                .unwrap()
                .protocol_version,
            Some(1)
        );
        assert!(matches!(
            ClientHello::decode(&[0x0b], limits()),
            Err(ProtoError::UnsupportedWireType { .. })
        ));
        assert!(matches!(
            ClientHello::decode(&[0x80, 0x80, 0x80, 0x80, 0x10, 0x00], limits()),
            Err(ProtoError::InvalidFieldKey)
        ));
    }

    #[test]
    fn multi_messages_are_bounded_and_round_trip() {
        let hello = ClientHello::new(1).encode(limits()).unwrap();
        let heartbeat = ClientHeartbeat {
            send_reply: Some(true),
        }
        .encode(limits())
        .unwrap();
        let multi =
            MultiMessage::from_messages(&[hello.as_slice(), heartbeat.as_slice()], limits())
                .unwrap();
        let encoded = multi.encode(limits()).unwrap();
        let decoded = MultiMessage::decode(&encoded, limits()).unwrap();
        assert_eq!(
            decoded.split_messages(limits()).unwrap(),
            vec![hello, heartbeat]
        );
    }

    #[test]
    fn compressed_multi_messages_are_bounded_and_round_trip() {
        let hello = ClientHello::new(65581).encode(limits()).unwrap();
        let heartbeat = ClientHeartbeat {
            send_reply: Some(true),
        }
        .encode(limits())
        .unwrap();
        let plain =
            MultiMessage::from_messages(&[hello.as_slice(), heartbeat.as_slice()], limits())
                .unwrap()
                .message_body;
        let mut compressed = Vec::new();
        {
            let mut encoder =
                flate2::write::GzEncoder::new(&mut compressed, flate2::Compression::default());
            std::io::Write::write_all(&mut encoder, &plain).unwrap();
            encoder.finish().unwrap();
        }
        let decoded = MultiMessage {
            size_unzipped: Some(u32::try_from(plain.len()).unwrap()),
            message_body: compressed,
        };
        assert_eq!(
            decoded.split_messages(limits()).unwrap(),
            vec![hello, heartbeat]
        );
    }

    #[test]
    fn real_manifest_payload_round_trips() {
        let payload = ContentManifestPayload {
            mappings: vec![ManifestFile {
                filename: Some("wallpaper.bin".to_owned()),
                size: Some(4),
                chunks: vec![ManifestChunk {
                    sha: Some(vec![1; 20]),
                    offset: Some(0),
                    size_original: Some(4),
                    size_compressed: Some(4),
                    ..ManifestChunk::default()
                }],
                ..ManifestFile::default()
            }],
        };
        let encoded = payload.encode(limits()).unwrap();
        assert_eq!(
            ContentManifestPayload::decode(&encoded, limits()).unwrap(),
            payload
        );
    }

    #[test]
    fn generic_manifest_hash_bytes_are_not_structurally_restricted() {
        let chunk = ManifestChunk {
            sha: Some(vec![1]),
            ..ManifestChunk::default()
        };
        assert_eq!(
            ManifestChunk::decode(&chunk.encode(limits()).unwrap(), limits(),).unwrap(),
            chunk
        );
        let file = ManifestFile {
            sha_filename: Some(vec![2, 3]),
            sha_content: Some(Vec::new()),
            ..ManifestFile::default()
        };
        assert_eq!(
            ManifestFile::decode(&file.encode(limits()).unwrap(), limits()).unwrap(),
            file
        );
    }

    #[test]
    fn real_manifest_decode_limits_bound_nested_mappings_and_chunks() {
        let one_chunk = ManifestChunk {
            sha: Some(vec![1; 20]),
            offset: Some(0),
            size_original: Some(1),
            size_compressed: Some(1),
            ..ManifestChunk::default()
        };
        let two_mappings = ContentManifestPayload {
            mappings: vec![
                ManifestFile {
                    filename: Some("one".to_owned()),
                    size: Some(1),
                    chunks: vec![one_chunk.clone()],
                    ..ManifestFile::default()
                },
                ManifestFile {
                    filename: Some("two".to_owned()),
                    size: Some(1),
                    chunks: vec![one_chunk.clone()],
                    ..ManifestFile::default()
                },
            ],
        };
        let encoded = two_mappings.encode(limits()).unwrap();
        assert!(matches!(
            ContentManifestPayload::decode_with_manifest_limits(&encoded, limits(), 1, 8, 1024, 8,),
            Err(ProtoError::TooManyRepeatedItems { count: 2, limit: 1 })
        ));

        let two_chunks = ContentManifestPayload {
            mappings: vec![ManifestFile {
                filename: Some("one".to_owned()),
                size: Some(2),
                chunks: vec![one_chunk.clone(), one_chunk],
                ..ManifestFile::default()
            }],
        };
        let encoded = two_chunks.encode(limits()).unwrap();
        assert!(matches!(
            ContentManifestPayload::decode_with_manifest_limits(&encoded, limits(), 8, 1, 1024, 8,),
            Err(ProtoError::TooManyRepeatedItems { count: 2, limit: 1 })
        ));

        assert!(matches!(
            ContentManifestPayload::decode_with_manifest_limits(&encoded, limits(), 8, 8, 1024, 1,),
            Err(ProtoError::TooManyRepeatedItems { count: 2, limit: 1 })
        ));
    }

    #[test]
    fn real_manifest_decode_memory_estimate_rejects_many_empty_chunks() {
        let payload = ContentManifestPayload {
            mappings: vec![ManifestFile {
                chunks: vec![ManifestChunk::default(); 3],
                ..ManifestFile::default()
            }],
        };
        let encoded = payload.encode(limits()).unwrap();
        assert!(matches!(
            ContentManifestPayload::decode_with_manifest_limits_and_memory(
                &encoded,
                limits(),
                8,
                8,
                1024,
                8,
                512,
            ),
            Err(ProtoError::DecodedMemoryEstimateExceeded { .. })
        ));
    }

    #[test]
    fn limits_reject_large_fields_and_too_many_items() {
        let small_limits = ProtoLimits {
            max_field_bytes: 2,
            ..limits()
        };
        let message = ClientLogon {
            client_language: Some("long".to_owned()),
            ..ClientLogon::default()
        };
        assert!(matches!(
            message.encode(small_limits),
            Err(ProtoError::FieldTooLarge { .. })
        ));
        let too_many = vec![ClientHello::new(1).encode(limits()).unwrap(); 9];
        let refs = too_many.iter().map(Vec::as_slice).collect::<Vec<_>>();
        assert!(matches!(
            MultiMessage::from_messages(&refs, limits()),
            Err(ProtoError::TooManyRepeatedItems { .. })
        ));
    }

    // Field-level wire vectors. Round-trip tests cannot catch a symmetric encode/decode defect, so
    // these pin the exact bytes of `ContentManifestPayload.FileMapping.ChunkData` and
    // `ContentManifestPayload.FileMapping`: field keys, varint widths, fixed32 little-endian
    // encoding, nested length prefixes, repeated-record ordering, and explicit-presence semantics.

    /// `ChunkData`: sha=1 bytes, crc=2 fixed32, offset=3 varint, cb_original=4 varint,
    /// cb_compressed=5 varint. `300` is a two-byte varint (`0xAC 0x02`).
    fn complete_chunk_vector() -> (ManifestChunk, Vec<u8>) {
        (
            ManifestChunk {
                sha: Some(vec![0xAA, 0xBB]),
                crc: Some(0x0102_0304),
                offset: Some(300),
                size_original: Some(1),
                size_compressed: Some(0),
            },
            vec![
                0x0A, 0x02, 0xAA, 0xBB, // field 1, length-delimited
                0x15, 0x04, 0x03, 0x02, 0x01, // field 2, fixed32 little-endian
                0x18, 0xAC, 0x02, // field 3, varint 300
                0x20, 0x01, // field 4, varint 1
                0x28, 0x00, // field 5, explicit varint 0
            ],
        )
    }

    #[test]
    fn manifest_chunk_field_level_wire_vector_is_exact() {
        let (chunk, expected) = complete_chunk_vector();
        let encoded = chunk.encode(limits()).unwrap();
        assert_eq!(encoded, expected);
        assert_eq!(ManifestChunk::decode(&expected, limits()).unwrap(), chunk);
    }

    #[test]
    fn manifest_chunk_wire_vector_is_field_order_independent() {
        let (chunk, expected) = complete_chunk_vector();
        let mut reordered = Vec::new();
        // Emit each field as an independent record in a different order. Each payload excludes the
        // key byte, which the loop writes separately.
        for (key, payload) in [
            (0x18_u8, &expected[10..12]),
            (0x0A, &expected[1..4]),
            (0x28, &expected[15..16]),
            (0x15, &expected[5..9]),
            (0x20, &expected[13..14]),
        ] {
            reordered.push(key);
            reordered.extend_from_slice(payload);
        }
        assert_eq!(reordered.len(), expected.len());
        assert_ne!(reordered, expected);
        assert_eq!(ManifestChunk::decode(&reordered, limits()).unwrap(), chunk);
    }

    #[test]
    fn manifest_fields_treat_absent_and_explicit_zero_differently() {
        // An absent optional field writes nothing.
        assert!(ManifestChunk::default()
            .encode(limits())
            .unwrap()
            .is_empty());
        assert_eq!(
            ManifestChunk::decode(&[], limits()).unwrap(),
            ManifestChunk::default()
        );

        // An explicitly present zero still writes its tag and value.
        let explicit_zero = ManifestChunk {
            crc: Some(0),
            ..ManifestChunk::default()
        };
        assert_eq!(
            explicit_zero.encode(limits()).unwrap(),
            vec![0x15, 0x00, 0x00, 0x00, 0x00]
        );
        assert_eq!(
            ManifestChunk::decode(&[0x15, 0x00, 0x00, 0x00, 0x00], limits()).unwrap(),
            explicit_zero
        );

        // The same numeric value costs different byte counts in a varint and a fixed32 field.
        let fixed = ManifestChunk {
            crc: Some(300),
            ..ManifestChunk::default()
        };
        assert_eq!(
            fixed.encode(limits()).unwrap(),
            vec![0x15, 0x2C, 0x01, 0x00, 0x00]
        );
        let varint = ManifestChunk {
            size_original: Some(300),
            ..ManifestChunk::default()
        };
        assert_eq!(varint.encode(limits()).unwrap(), vec![0x20, 0xAC, 0x02]);
    }

    #[test]
    fn manifest_nested_and_repeated_fields_are_length_delimited_in_order() {
        let (first, _) = complete_chunk_vector();
        let second = ManifestChunk {
            sha: Some(vec![0xCC]),
            crc: Some(9),
            offset: Some(1),
            size_original: Some(2),
            size_compressed: Some(3),
        };
        let file = ManifestFile {
            filename: Some("a".to_owned()),
            size: Some(7),
            chunks: vec![first.clone(), second],
            ..ManifestFile::default()
        };
        let encoded = file.encode(limits()).unwrap();

        let mut reader = Reader::new(&encoded, limits()).unwrap();
        let filename = reader.next().unwrap().unwrap();
        assert_eq!((filename.number, filename.wire_type), (1, 2));
        assert_eq!(filename.value, b"a");

        let size = reader.next().unwrap().unwrap();
        assert_eq!((size.number, size.wire_type), (2, 0));
        assert_eq!(size.value, &[0x07]);

        // Repeated nested messages are separate length-delimited records, in insertion order.
        for expected_sha in [0xAA_u8, 0xCC] {
            let record = reader.next().unwrap().unwrap();
            assert_eq!((record.number, record.wire_type), (6, 2));
            assert_eq!(record.value[0], 0x0A);
            assert_eq!(record.value[2], expected_sha);
            assert_eq!(
                ManifestChunk::decode(record.value, limits()).unwrap(),
                if expected_sha == 0xAA {
                    first.clone()
                } else {
                    ManifestChunk {
                        sha: Some(vec![0xCC]),
                        crc: Some(9),
                        offset: Some(1),
                        size_original: Some(2),
                        size_compressed: Some(3),
                    }
                }
            );
        }
        assert!(reader.next().unwrap().is_none());
        assert_eq!(ManifestFile::decode(&encoded, limits()).unwrap(), file);
    }

    #[test]
    fn wire_type_mismatches_are_rejected_per_field() {
        // Field 2 is fixed32 on the wire; sending it as a varint is rejected.
        assert_eq!(
            ManifestChunk::decode(&[0x10, 0x2C], limits()),
            Err(ProtoError::WrongWireType {
                field: 2,
                expected: 5,
                actual: 0,
            })
        );
        // Field 3 is a varint; sending it as length-delimited is rejected.
        assert_eq!(
            ManifestChunk::decode(&[0x1A, 0x01, 0x00], limits()),
            Err(ProtoError::WrongWireType {
                field: 3,
                expected: 0,
                actual: 2,
            })
        );
        // Field 1 is length-delimited; sending it as a fixed64 is rejected.
        assert_eq!(
            ManifestChunk::decode(&[0x09, 0, 0, 0, 0, 0, 0, 0, 0], limits()),
            Err(ProtoError::WrongWireType {
                field: 1,
                expected: 2,
                actual: 1,
            })
        );
    }

    #[test]
    fn malformed_wire_input_is_rejected_with_a_typed_reason() {
        // A zero field key is not a valid tag.
        assert_eq!(
            ManifestChunk::decode(&[0x00], limits()),
            Err(ProtoError::InvalidFieldKey)
        );
        // Group wire types 3 and 4, and the unassigned types 6 and 7, are unsupported.
        for (byte, wire_type) in [(0x0B_u8, 3_u8), (0x0C, 4), (0x0E, 6), (0x0F, 7)] {
            assert_eq!(
                ManifestChunk::decode(&[byte], limits()),
                Err(ProtoError::UnsupportedWireType {
                    field: 1,
                    wire_type,
                })
            );
        }
        // A varint that never terminates inside ten bytes overflows.
        assert_eq!(
            ManifestChunk::decode(
                &[0x18, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x02],
                limits()
            ),
            Err(ProtoError::VarintOverflow)
        );
        // A length prefix that claims more bytes than remain is truncated.
        assert_eq!(
            ManifestChunk::decode(&[0x0A, 0x05, 0xAA], limits()),
            Err(ProtoError::Truncated {
                needed: 7,
                available: 3,
            })
        );
        // A truncated fixed32 payload is also rejected.
        assert!(matches!(
            ManifestChunk::decode(&[0x15, 0x01, 0x02], limits()),
            Err(ProtoError::Truncated { .. })
        ));
    }

    // Bounded, dependency-free property tests. The generator is a deterministic xorshift so a failure
    // is reproducible from the fixed seed, and the iteration counts stay small enough for the
    // canonical check. The contract under test is "never panic, never exceed a limit, and never lose
    // information that decoding accepted".

    struct FuzzRng(u64);

    impl FuzzRng {
        fn new(seed: u64) -> Self {
            Self(seed | 1)
        }

        fn next_u64(&mut self) -> u64 {
            let mut value = self.0;
            value ^= value << 13;
            value ^= value >> 7;
            value ^= value << 17;
            self.0 = value;
            value
        }

        fn below(&mut self, bound: u64) -> u64 {
            if bound == 0 {
                0
            } else {
                self.next_u64() % bound
            }
        }

        fn next_byte(&mut self) -> u8 {
            u8::try_from(self.next_u64() >> 24).unwrap_or(0)
        }
    }

    /// Decodes `bytes` with every representative decoder and asserts the shared invariants.
    fn decode_all(bytes: &[u8]) {
        let limits = limits();
        macro_rules! check {
            ($type:ty) => {
                if let Ok(value) = <$type>::decode(bytes, limits) {
                    let encoded = value
                        .encode(limits)
                        .expect("an accepted message must re-encode");
                    let redecoded = <$type>::decode(&encoded, limits)
                        .expect("a re-encoded message must decode");
                    assert_eq!(redecoded, value, "encode/decode must be stable");
                }
            };
        }
        check!(ClientLogon);
        check!(ClientLogonResponse);
        check!(ClientLicenseList);
        check!(PicsProductInfoRequest);
        check!(PicsProductInfoResponse);
        check!(ClientServiceMethodLegacy);
        check!(GetServersForSteamPipeResponse);
        check!(MultiMessage);
        check!(ManifestChunk);
        check!(ManifestFile);
        check!(ContentManifestPayload);
        check!(ContentManifestMetadata);
        check!(ContentManifestSignature);
    }

    #[test]
    fn arbitrary_wire_bytes_never_panic_and_round_trip_stably() {
        let mut rng = FuzzRng::new(0x5eed_1234_9abc_def0);
        let limits = limits();
        for _ in 0..3_000 {
            let length = usize::try_from(rng.below(72)).unwrap_or(0);
            let mut bytes = Vec::with_capacity(length);
            for _ in 0..length {
                bytes.push(rng.next_byte());
            }
            decode_all(&bytes);

            // A payload that decodes must respect the repeated-item limit.
            if let Ok(list) = ClientLicenseList::decode(&bytes, limits) {
                assert!(
                    u64::try_from(list.licenses.len()).unwrap_or(u64::MAX)
                        <= u64::from(limits.max_repeated_items)
                );
            }
        }
    }

    #[test]
    fn mutated_valid_messages_never_panic_and_round_trip_stably() {
        let limits = limits();
        let seeds = [
            ClientHello::new(1).encode(limits).unwrap(),
            ClientLogon {
                protocol_version: Some(65_581),
                client_package_version: Some(1),
                client_language: Some("english".to_owned()),
                ..ClientLogon::default()
            }
            .encode(limits)
            .unwrap(),
            ManifestChunk {
                sha: Some(vec![0xAB; 20]),
                crc: Some(0x0102_0304),
                offset: Some(4096),
                size_original: Some(1024),
                size_compressed: Some(512),
            }
            .encode(limits)
            .unwrap(),
            ContentManifestSignature {
                signature: Some(vec![0x5A; 128]),
            }
            .encode(limits)
            .unwrap(),
        ];

        let mut rng = FuzzRng::new(0xd15e_a5e5_0bad_f00d);
        for seed in seeds {
            for _ in 0..600 {
                let mut bytes = seed.clone();
                match rng.below(3) {
                    // Flip a bit in place.
                    0 => {
                        let index =
                            usize::try_from(rng.below(u64::try_from(bytes.len()).unwrap_or(1)))
                                .unwrap_or(0);
                        let bit = u8::try_from(rng.below(8)).unwrap_or(0);
                        if let Some(byte) = bytes.get_mut(index) {
                            *byte ^= 1 << bit;
                        }
                    }
                    // Truncate.
                    1 => {
                        let keep =
                            usize::try_from(rng.below(u64::try_from(bytes.len()).unwrap_or(1)))
                                .unwrap_or(0);
                        bytes.truncate(keep);
                    }
                    // Append arbitrary trailing bytes.
                    _ => {
                        let extra = usize::try_from(rng.below(9)).unwrap_or(0);
                        for _ in 0..extra {
                            bytes.push(rng.next_byte());
                        }
                    }
                }
                decode_all(&bytes);
            }
        }
    }

    #[test]
    fn oversized_inputs_are_rejected_before_decoding_work() {
        let limits = ProtoLimits {
            max_message_bytes: 16,
            ..limits()
        };
        let bytes = vec![0x0A_u8; 64];
        assert!(matches!(
            ManifestFile::decode(&bytes, limits),
            Err(ProtoError::FieldTooLarge { .. })
        ));
    }
}
