//! Bounded WebSocket frame encoding and incremental decoding.
//!
//! The decoder is deliberately frame-level: it emits every physical frame and does not join
//! continuation payloads. It does validate continuation sequencing and enforces the configured
//! aggregate message limit, so a caller can assemble data messages while allowing control frames
//! to be interleaved. Masked payloads are returned after unmasking, and the `masked` flag records
//! whether the wire frame carried a mask.

use std::fmt;
use std::mem;

/// The largest payload length representable by the WebSocket 63-bit length form.
pub const WS_MAX_WIRE_PAYLOAD_BYTES: u64 = 0x7fff_ffff_ffff_ffff;
/// The largest payload permitted for a WebSocket control frame.
pub const WS_MAX_CONTROL_PAYLOAD_BYTES: u64 = 125;

const INITIAL_HEADER_BYTES: usize = 2;
const MASK_KEY_BYTES: usize = 4;
const MAX_HEADER_BYTES: usize = INITIAL_HEADER_BYTES + 8 + MASK_KEY_BYTES;

/// WebSocket opcodes supported by this codec.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum WsOpcode {
    /// Continuation of a fragmented text or binary message.
    Continuation,
    /// A complete or first text message fragment.
    Text,
    /// A complete or first binary message fragment.
    Binary,
    /// Connection close control frame.
    Close,
    /// Ping control frame.
    Ping,
    /// Pong control frame.
    Pong,
}

impl WsOpcode {
    /// Returns the four-bit value written in the frame header.
    pub const fn wire_value(self) -> u8 {
        match self {
            Self::Continuation => 0x0,
            Self::Text => 0x1,
            Self::Binary => 0x2,
            Self::Close => 0x8,
            Self::Ping => 0x9,
            Self::Pong => 0xa,
        }
    }

    /// Returns whether this opcode is a control opcode.
    pub const fn is_control(self) -> bool {
        matches!(self, Self::Close | Self::Ping | Self::Pong)
    }

    /// Returns whether this opcode carries data-message fragments.
    pub const fn is_data(self) -> bool {
        matches!(self, Self::Continuation | Self::Text | Self::Binary)
    }

    fn from_wire(value: u8) -> Option<Self> {
        Some(match value {
            0x0 => Self::Continuation,
            0x1 => Self::Text,
            0x2 => Self::Binary,
            0x8 => Self::Close,
            0x9 => Self::Ping,
            0xa => Self::Pong,
            _ => return None,
        })
    }
}

impl TryFrom<u8> for WsOpcode {
    type Error = WsFrameError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_wire(value).ok_or(WsFrameError::InvalidOpcode { opcode: value })
    }
}

/// One decoded physical WebSocket frame.
///
/// The payload is always unmasked. `masked` is the value of the wire MASK bit and is retained so
/// a later connection-role layer can enforce whether a peer was required to mask its frames.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WsFrame {
    /// Whether this is the final frame in its message.
    pub fin: bool,
    /// The frame opcode.
    pub opcode: WsOpcode,
    /// The unmasked frame payload.
    pub payload: Vec<u8>,
    /// Whether the incoming wire frame was masked.
    pub masked: bool,
}

impl WsFrame {
    /// Creates an unmasked frame value for callers that need to assemble or inspect frames.
    pub fn new(fin: bool, opcode: WsOpcode, payload: Vec<u8>) -> Self {
        Self {
            fin,
            opcode,
            payload,
            masked: false,
        }
    }

    /// Returns whether this frame is a control frame.
    pub const fn is_control(&self) -> bool {
        self.opcode.is_control()
    }
}

/// Resource bounds for [`WsFrameDecoder`].
///
/// Both values refer to payload bytes, not header bytes. `max_frame_bytes` bounds the payload
/// retained for one physical frame. `max_message_bytes` bounds the total payload of one text or
/// binary message, including all continuation frames. Control frames do not contribute to the
/// message total.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WsFrameLimits {
    /// Maximum payload bytes in one physical frame.
    pub max_frame_bytes: u64,
    /// Maximum aggregate payload bytes in one fragmented or unfragmented data message.
    pub max_message_bytes: u64,
    /// Maximum number of decoded frames returned by one [`WsFrameDecoder::push`] call.
    pub max_frames_per_push: u64,
}

impl Default for WsFrameLimits {
    fn default() -> Self {
        Self {
            max_frame_bytes: 8 * 1024 * 1024,
            max_message_bytes: 16 * 1024 * 1024,
            max_frames_per_push: 1024,
        }
    }
}

impl WsFrameLimits {
    /// Creates limits without allocating or performing I/O.
    pub const fn new(max_frame_bytes: u64, max_message_bytes: u64) -> Self {
        Self {
            max_frame_bytes,
            max_message_bytes,
            max_frames_per_push: 1024,
        }
    }

    /// Returns these limits with an explicit decoded-frame output bound.
    pub const fn with_max_frames_per_push(self, max_frames_per_push: u64) -> Self {
        Self {
            max_frames_per_push,
            ..self
        }
    }
}

/// Errors raised by WebSocket encoding, decoding, or message-sequencing validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WsFrameError {
    /// The configured frame limit exceeds the WebSocket wire length space.
    InvalidLimits,
    /// One or more RSV bits were set without an extension being negotiated.
    ReservedBits { bits: u8 },
    /// The opcode is not one of the supported data or control opcodes.
    InvalidOpcode { opcode: u8 },
    /// The extended length form was non-canonical or used its forbidden high bit.
    InvalidLengthEncoding { indicator: u8, length: u64 },
    /// A physical frame payload exceeds the configured frame bound.
    FrameTooLarge { length: u64, limit: u64 },
    /// A complete data message exceeds the configured aggregate message bound.
    MessageTooLarge { length: u64, limit: u64 },
    /// A control frame used FIN=0.
    ControlFrameFragmented,
    /// A control frame payload exceeds the fixed 125-byte WebSocket limit.
    ControlFrameTooLarge { length: u64 },
    /// A Close payload contained exactly one byte and therefore no complete status code.
    InvalidClosePayloadLength,
    /// A Close status code is reserved or unavailable on the wire.
    InvalidCloseCode { code: u16 },
    /// A Close reason is not valid UTF-8.
    InvalidCloseReason,
    /// A continuation frame arrived without an open fragmented message.
    UnexpectedContinuation,
    /// A new text or binary frame arrived while a fragmented message was open.
    UnexpectedDataFrame,
    /// The byte stream ended before the current physical frame was complete.
    Truncated { needed: u64, available: u64 },
    /// The byte stream ended with a fragmented message still open.
    IncompleteMessage { bytes: u64 },
    /// A client encoder was given a mask key other than four bytes long.
    InvalidMaskKeyLength { actual: u64 },
    /// A bounded vector reservation failed.
    AllocationFailed,
    /// One input push would return more decoded frames than configured.
    TooManyFrames { count: u64, limit: u64 },
    /// A checked size, offset, or counter calculation overflowed.
    ArithmeticOverflow,
}

impl fmt::Display for WsFrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("WebSocket frame limits are invalid"),
            Self::ReservedBits { bits } => {
                write!(formatter, "WebSocket RSV bits are set: 0x{bits:02x}")
            }
            Self::InvalidOpcode { opcode } => {
                write!(formatter, "invalid WebSocket opcode 0x{opcode:x}")
            }
            Self::InvalidLengthEncoding { indicator, length } => write!(
                formatter,
                "WebSocket length indicator {indicator} cannot encode payload length {length}"
            ),
            Self::FrameTooLarge { length, limit } => write!(
                formatter,
                "WebSocket frame payload is {length} bytes, limit is {limit}"
            ),
            Self::MessageTooLarge { length, limit } => write!(
                formatter,
                "WebSocket message payload is {length} bytes, limit is {limit}"
            ),
            Self::ControlFrameFragmented => {
                formatter.write_str("WebSocket control frames must set FIN")
            }
            Self::ControlFrameTooLarge { length } => write!(
                formatter,
                "WebSocket control frame payload is {length} bytes, limit is 125"
            ),
            Self::InvalidClosePayloadLength => {
                formatter.write_str("WebSocket Close payload cannot contain exactly one byte")
            }
            Self::InvalidCloseCode { code } => {
                write!(formatter, "WebSocket Close status code {code} is invalid")
            }
            Self::InvalidCloseReason => {
                formatter.write_str("WebSocket Close reason is not valid UTF-8")
            }
            Self::UnexpectedContinuation => {
                formatter.write_str("WebSocket continuation has no open fragmented message")
            }
            Self::UnexpectedDataFrame => {
                formatter.write_str("WebSocket data frame interrupted a fragmented message")
            }
            Self::Truncated { needed, available } => write!(
                formatter,
                "WebSocket frame needs {needed} bytes, only {available} available"
            ),
            Self::IncompleteMessage { bytes } => write!(
                formatter,
                "WebSocket fragmented message ended after {bytes} payload bytes"
            ),
            Self::InvalidMaskKeyLength { actual } => {
                write!(
                    formatter,
                    "WebSocket mask key is {actual} bytes, expected 4"
                )
            }
            Self::AllocationFailed => formatter.write_str("WebSocket buffer allocation failed"),
            Self::TooManyFrames { count, limit } => write!(
                formatter,
                "WebSocket push would return {count} frames, limit is {limit}"
            ),
            Self::ArithmeticOverflow => formatter.write_str("WebSocket size arithmetic overflowed"),
        }
    }
}

impl std::error::Error for WsFrameError {}

fn validate_limits(limits: WsFrameLimits) -> Result<(), WsFrameError> {
    if limits.max_frame_bytes > WS_MAX_WIRE_PAYLOAD_BYTES || limits.max_frames_per_push == 0 {
        return Err(WsFrameError::InvalidLimits);
    }
    Ok(())
}

fn payload_length(payload: &[u8]) -> Result<u64, WsFrameError> {
    u64::try_from(payload.len()).map_err(|_| WsFrameError::ArithmeticOverflow)
}

fn validate_encoded_frame(
    payload_len: u64,
    opcode: WsOpcode,
    fin: bool,
) -> Result<(), WsFrameError> {
    if payload_len > WS_MAX_WIRE_PAYLOAD_BYTES {
        return Err(WsFrameError::FrameTooLarge {
            length: payload_len,
            limit: WS_MAX_WIRE_PAYLOAD_BYTES,
        });
    }
    if opcode.is_control() {
        if !fin {
            return Err(WsFrameError::ControlFrameFragmented);
        }
        if payload_len > WS_MAX_CONTROL_PAYLOAD_BYTES {
            return Err(WsFrameError::ControlFrameTooLarge {
                length: payload_len,
            });
        }
    }
    Ok(())
}

fn header_length(payload_len: u64, masked: bool) -> Result<u64, WsFrameError> {
    let base = if payload_len <= 125 {
        2u64
    } else if payload_len <= u64::from(u16::MAX) {
        4u64
    } else {
        10u64
    };
    base.checked_add(if masked { 4 } else { 0 })
        .ok_or(WsFrameError::ArithmeticOverflow)
}

fn encode_frame(
    payload: &[u8],
    opcode: WsOpcode,
    fin: bool,
    mask_key: Option<[u8; MASK_KEY_BYTES]>,
) -> Result<Vec<u8>, WsFrameError> {
    let payload_len = payload_length(payload)?;
    validate_encoded_frame(payload_len, opcode, fin)?;
    let masked = mask_key.is_some();
    let header_len = header_length(payload_len, masked)?;
    let total_len = header_len
        .checked_add(payload_len)
        .ok_or(WsFrameError::ArithmeticOverflow)?;
    let total_len = usize::try_from(total_len).map_err(|_| WsFrameError::ArithmeticOverflow)?;

    let mut encoded = Vec::new();
    encoded
        .try_reserve_exact(total_len)
        .map_err(|_| WsFrameError::AllocationFailed)?;

    let first = if fin { 0x80 } else { 0 } | opcode.wire_value();
    let mut second = if masked { 0x80 } else { 0 };
    if payload_len <= 125 {
        second |= u8::try_from(payload_len).map_err(|_| WsFrameError::ArithmeticOverflow)?;
        encoded.push(first);
        encoded.push(second);
    } else if payload_len <= u64::from(u16::MAX) {
        second |= 126;
        encoded.push(first);
        encoded.push(second);
        encoded.extend_from_slice(
            &u16::try_from(payload_len)
                .map_err(|_| WsFrameError::ArithmeticOverflow)?
                .to_be_bytes(),
        );
    } else {
        second |= 127;
        encoded.push(first);
        encoded.push(second);
        encoded.extend_from_slice(&payload_len.to_be_bytes());
    }

    if let Some(mask_key) = mask_key {
        encoded.extend_from_slice(&mask_key);
        for (index, byte) in payload.iter().copied().enumerate() {
            let mask_index = index % MASK_KEY_BYTES;
            encoded.push(byte ^ mask_key[mask_index]);
        }
    } else {
        encoded.extend_from_slice(payload);
    }
    Ok(encoded)
}

/// Encodes one final, unmasked server-to-peer frame.
pub fn encode_server_frame(payload: &[u8], opcode: WsOpcode) -> Result<Vec<u8>, WsFrameError> {
    encode_server_frame_with_fin(payload, opcode, true)
}

/// Encodes one unmasked server-to-peer frame with an explicit FIN bit.
pub fn encode_server_frame_with_fin(
    payload: &[u8],
    opcode: WsOpcode,
    fin: bool,
) -> Result<Vec<u8>, WsFrameError> {
    encode_frame(payload, opcode, fin, None)
}

fn normalize_mask_key<K: AsRef<[u8]>>(mask_key: K) -> Result<[u8; MASK_KEY_BYTES], WsFrameError> {
    let mask_key = mask_key.as_ref();
    let actual = u64::try_from(mask_key.len()).map_err(|_| WsFrameError::ArithmeticOverflow)?;
    if mask_key.len() != MASK_KEY_BYTES {
        return Err(WsFrameError::InvalidMaskKeyLength { actual });
    }
    let mut normalized = [0u8; MASK_KEY_BYTES];
    normalized.copy_from_slice(mask_key);
    Ok(normalized)
}

/// Encodes one final, masked client-to-peer frame.
///
/// `mask_key` can be a `[u8; 4]`, a reference to one, or any `AsRef<[u8]>` value containing
/// exactly four bytes.
pub fn encode_client_frame<K: AsRef<[u8]>>(
    payload: &[u8],
    opcode: WsOpcode,
    mask_key: K,
) -> Result<Vec<u8>, WsFrameError> {
    encode_client_frame_with_fin(payload, opcode, true, mask_key)
}

/// Encodes one masked client-to-peer frame with an explicit FIN bit.
pub fn encode_client_frame_with_fin<K: AsRef<[u8]>>(
    payload: &[u8],
    opcode: WsOpcode,
    fin: bool,
    mask_key: K,
) -> Result<Vec<u8>, WsFrameError> {
    encode_frame(payload, opcode, fin, Some(normalize_mask_key(mask_key)?))
}

/// Incrementally decodes WebSocket frames from arbitrarily split input bytes.
///
/// This is a frame-level decoder, not a message assembler. It emits continuation frames
/// separately, while checking that text and binary fragments start and end in the correct order.
/// It accepts either masked or unmasked wire frames, unmasking masked payloads as they arrive. A
/// connection-role layer can use [`WsFrame::masked`] to enforce its directional masking policy.
/// Call [`WsFrameDecoder::reset`] after an error before reusing the decoder for a new connection.
#[derive(Debug)]
pub struct WsFrameDecoder {
    limits: WsFrameLimits,
    header: [u8; MAX_HEADER_BYTES],
    header_len: usize,
    header_target: usize,
    current_fin: bool,
    current_opcode: WsOpcode,
    current_masked: bool,
    current_length_indicator: u8,
    current_payload_len: u64,
    current_payload_read: u64,
    current_mask_key: [u8; MASK_KEY_BYTES],
    payload: Vec<u8>,
    message_in_progress: bool,
    message_bytes: u64,
    next_message_in_progress: bool,
    next_message_bytes: u64,
}

impl WsFrameDecoder {
    /// Creates an empty decoder with checked resource bounds.
    pub fn new(limits: WsFrameLimits) -> Result<Self, WsFrameError> {
        validate_limits(limits)?;
        Ok(Self {
            limits,
            header: [0; MAX_HEADER_BYTES],
            header_len: 0,
            header_target: INITIAL_HEADER_BYTES,
            current_fin: false,
            current_opcode: WsOpcode::Continuation,
            current_masked: false,
            current_length_indicator: 0,
            current_payload_len: 0,
            current_payload_read: 0,
            current_mask_key: [0; MASK_KEY_BYTES],
            payload: Vec::new(),
            message_in_progress: false,
            message_bytes: 0,
            next_message_in_progress: false,
            next_message_bytes: 0,
        })
    }

    /// Returns the bounds used by this decoder.
    pub const fn limits(&self) -> WsFrameLimits {
        self.limits
    }

    /// Appends input bytes and returns all complete frames found in input order.
    pub fn push(&mut self, input: &[u8]) -> Result<Vec<WsFrame>, WsFrameError> {
        let mut frames = Vec::new();
        let mut cursor = 0usize;

        while cursor < input.len() {
            if self.header_len < self.header_target {
                let next_header_len = self
                    .header_len
                    .checked_add(1)
                    .ok_or(WsFrameError::ArithmeticOverflow)?;
                self.header[self.header_len] = input[cursor];
                self.header_len = next_header_len;
                cursor = cursor
                    .checked_add(1)
                    .ok_or(WsFrameError::ArithmeticOverflow)?;

                if self.header_len == INITIAL_HEADER_BYTES {
                    self.begin_header()?;
                }
                if self.header_len == self.header_target {
                    self.prepare_frame()?;
                    if self.current_payload_len == 0 {
                        self.complete_frame(&mut frames)?;
                    }
                }
                continue;
            }

            let remaining = self
                .current_payload_len
                .checked_sub(self.current_payload_read)
                .ok_or(WsFrameError::ArithmeticOverflow)?;
            if remaining == 0 {
                self.complete_frame(&mut frames)?;
                continue;
            }

            let available = input
                .len()
                .checked_sub(cursor)
                .ok_or(WsFrameError::ArithmeticOverflow)?;
            if available == 0 {
                break;
            }
            let available_u64 =
                u64::try_from(available).map_err(|_| WsFrameError::ArithmeticOverflow)?;
            let take_u64 = remaining.min(available_u64);
            let take = usize::try_from(take_u64).map_err(|_| WsFrameError::ArithmeticOverflow)?;
            if take == 0 {
                return Err(WsFrameError::ArithmeticOverflow);
            }
            let end = cursor
                .checked_add(take)
                .ok_or(WsFrameError::ArithmeticOverflow)?;
            self.append_payload(&input[cursor..end], take_u64)?;
            cursor = end;

            if self.current_payload_read == self.current_payload_len {
                self.complete_frame(&mut frames)?;
            }
        }

        Ok(frames)
    }

    /// Returns the bytes retained for the current incomplete physical frame.
    pub fn buffered_bytes(&self) -> usize {
        self.header_len.saturating_add(self.payload.len())
    }

    /// Reports a truncated physical frame or an unfinished fragmented message at end of input.
    pub fn finish(&self) -> Result<(), WsFrameError> {
        if self.header_len != 0 || !self.payload.is_empty() {
            let header_available =
                u64::try_from(self.header_len).map_err(|_| WsFrameError::ArithmeticOverflow)?;
            let payload_available = self.current_payload_read;
            let available = header_available
                .checked_add(payload_available)
                .ok_or(WsFrameError::ArithmeticOverflow)?;
            let needed = if self.header_len < self.header_target {
                u64::try_from(self.header_target).map_err(|_| WsFrameError::ArithmeticOverflow)?
            } else {
                u64::try_from(self.header_target)
                    .map_err(|_| WsFrameError::ArithmeticOverflow)?
                    .checked_add(self.current_payload_len)
                    .ok_or(WsFrameError::ArithmeticOverflow)?
            };
            return Err(WsFrameError::Truncated { needed, available });
        }
        if self.message_in_progress {
            return Err(WsFrameError::IncompleteMessage {
                bytes: self.message_bytes,
            });
        }
        Ok(())
    }

    /// Discards the current physical frame and message sequencing state.
    pub fn reset(&mut self) {
        self.header_len = 0;
        self.header_target = INITIAL_HEADER_BYTES;
        self.current_fin = false;
        self.current_opcode = WsOpcode::Continuation;
        self.current_masked = false;
        self.current_length_indicator = 0;
        self.current_payload_len = 0;
        self.current_payload_read = 0;
        self.current_mask_key = [0; MASK_KEY_BYTES];
        self.payload.clear();
        self.message_in_progress = false;
        self.message_bytes = 0;
        self.next_message_in_progress = false;
        self.next_message_bytes = 0;
    }

    fn begin_header(&mut self) -> Result<(), WsFrameError> {
        let first = self.header[0];
        let reserved = first & 0x70;
        if reserved != 0 {
            return Err(WsFrameError::ReservedBits { bits: reserved });
        }

        let opcode_value = first & 0x0f;
        let opcode = WsOpcode::from_wire(opcode_value).ok_or(WsFrameError::InvalidOpcode {
            opcode: opcode_value,
        })?;
        let second = self.header[1];
        let length_indicator = second & 0x7f;
        let extension_bytes = match length_indicator {
            0..=125 => 0usize,
            126 => 2usize,
            127 => 8usize,
            _ => return Err(WsFrameError::ArithmeticOverflow),
        };
        let masked = second & 0x80 != 0;
        let mut target = INITIAL_HEADER_BYTES
            .checked_add(extension_bytes)
            .ok_or(WsFrameError::ArithmeticOverflow)?;
        if masked {
            target = target
                .checked_add(MASK_KEY_BYTES)
                .ok_or(WsFrameError::ArithmeticOverflow)?;
        }
        if opcode.is_control() && first & 0x80 == 0 {
            return Err(WsFrameError::ControlFrameFragmented);
        }

        self.header_target = target;
        self.current_fin = first & 0x80 != 0;
        self.current_opcode = opcode;
        self.current_masked = masked;
        self.current_length_indicator = length_indicator;
        Ok(())
    }

    fn prepare_frame(&mut self) -> Result<(), WsFrameError> {
        let indicator = self.current_length_indicator;
        let (length, extension_bytes) = match indicator {
            0..=125 => (u64::from(indicator), 0usize),
            126 => {
                let length = u64::from(u16::from_be_bytes([self.header[2], self.header[3]]));
                (length, 2usize)
            }
            127 => {
                let length = u64::from_be_bytes([
                    self.header[2],
                    self.header[3],
                    self.header[4],
                    self.header[5],
                    self.header[6],
                    self.header[7],
                    self.header[8],
                    self.header[9],
                ]);
                if length & (1u64 << 63) != 0 {
                    return Err(WsFrameError::InvalidLengthEncoding { indicator, length });
                }
                (length, 8usize)
            }
            _ => return Err(WsFrameError::ArithmeticOverflow),
        };

        if (indicator == 126 && length < 126) || (indicator == 127 && length < 65_536) {
            return Err(WsFrameError::InvalidLengthEncoding { indicator, length });
        }
        if length > WS_MAX_WIRE_PAYLOAD_BYTES {
            return Err(WsFrameError::InvalidLengthEncoding { indicator, length });
        }
        if self.current_opcode.is_control() && length > WS_MAX_CONTROL_PAYLOAD_BYTES {
            return Err(WsFrameError::ControlFrameTooLarge { length });
        }
        if length > self.limits.max_frame_bytes {
            return Err(WsFrameError::FrameTooLarge {
                length,
                limit: self.limits.max_frame_bytes,
            });
        }

        let mask_offset = INITIAL_HEADER_BYTES
            .checked_add(extension_bytes)
            .ok_or(WsFrameError::ArithmeticOverflow)?;
        if self.current_masked {
            let mask_end = mask_offset
                .checked_add(MASK_KEY_BYTES)
                .ok_or(WsFrameError::ArithmeticOverflow)?;
            self.current_mask_key
                .copy_from_slice(&self.header[mask_offset..mask_end]);
        }

        self.stage_message_state(length)?;
        let length_usize = usize::try_from(length).map_err(|_| WsFrameError::ArithmeticOverflow)?;
        self.payload.clear();
        self.payload
            .try_reserve_exact(length_usize)
            .map_err(|_| WsFrameError::AllocationFailed)?;
        self.current_payload_len = length;
        self.current_payload_read = 0;
        Ok(())
    }

    fn stage_message_state(&mut self, length: u64) -> Result<(), WsFrameError> {
        if !self.current_opcode.is_data() {
            self.next_message_in_progress = self.message_in_progress;
            self.next_message_bytes = self.message_bytes;
            return Ok(());
        }

        match self.current_opcode {
            WsOpcode::Text | WsOpcode::Binary => {
                if self.message_in_progress {
                    return Err(WsFrameError::UnexpectedDataFrame);
                }
                if length > self.limits.max_message_bytes {
                    return Err(WsFrameError::MessageTooLarge {
                        length,
                        limit: self.limits.max_message_bytes,
                    });
                }
                if self.current_fin {
                    self.next_message_in_progress = false;
                    self.next_message_bytes = 0;
                } else {
                    self.next_message_in_progress = true;
                    self.next_message_bytes = length;
                }
            }
            WsOpcode::Continuation => {
                if !self.message_in_progress {
                    return Err(WsFrameError::UnexpectedContinuation);
                }
                let total = self
                    .message_bytes
                    .checked_add(length)
                    .ok_or(WsFrameError::ArithmeticOverflow)?;
                if total > self.limits.max_message_bytes {
                    return Err(WsFrameError::MessageTooLarge {
                        length: total,
                        limit: self.limits.max_message_bytes,
                    });
                }
                if self.current_fin {
                    self.next_message_in_progress = false;
                    self.next_message_bytes = 0;
                } else {
                    self.next_message_in_progress = true;
                    self.next_message_bytes = total;
                }
            }
            WsOpcode::Close | WsOpcode::Ping | WsOpcode::Pong => {
                return Err(WsFrameError::ArithmeticOverflow);
            }
        }
        Ok(())
    }

    fn append_payload(&mut self, bytes: &[u8], byte_count: u64) -> Result<(), WsFrameError> {
        self.payload
            .try_reserve(bytes.len())
            .map_err(|_| WsFrameError::AllocationFailed)?;
        let payload_offset = self.current_payload_read;
        for (index, byte) in bytes.iter().copied().enumerate() {
            let index = u64::try_from(index).map_err(|_| WsFrameError::ArithmeticOverflow)?;
            let frame_offset = payload_offset
                .checked_add(index)
                .ok_or(WsFrameError::ArithmeticOverflow)?;
            let mask_index =
                usize::try_from(frame_offset % 4).map_err(|_| WsFrameError::ArithmeticOverflow)?;
            let byte = if self.current_masked {
                byte ^ self.current_mask_key[mask_index]
            } else {
                byte
            };
            self.payload.push(byte);
        }
        self.current_payload_read = self
            .current_payload_read
            .checked_add(byte_count)
            .ok_or(WsFrameError::ArithmeticOverflow)?;
        Ok(())
    }

    fn complete_frame(&mut self, frames: &mut Vec<WsFrame>) -> Result<(), WsFrameError> {
        let count = u64::try_from(frames.len())
            .map_err(|_| WsFrameError::ArithmeticOverflow)?
            .checked_add(1)
            .ok_or(WsFrameError::ArithmeticOverflow)?;
        if count > self.limits.max_frames_per_push {
            return Err(WsFrameError::TooManyFrames {
                count,
                limit: self.limits.max_frames_per_push,
            });
        }
        frames
            .try_reserve(1)
            .map_err(|_| WsFrameError::AllocationFailed)?;
        let frame = WsFrame {
            fin: self.current_fin,
            opcode: self.current_opcode,
            payload: mem::take(&mut self.payload),
            masked: self.current_masked,
        };
        frames.push(frame);

        self.message_in_progress = self.next_message_in_progress;
        self.message_bytes = self.next_message_bytes;
        self.header_len = 0;
        self.header_target = INITIAL_HEADER_BYTES;
        self.current_fin = false;
        self.current_opcode = WsOpcode::Continuation;
        self.current_masked = false;
        self.current_length_indicator = 0;
        self.current_payload_len = 0;
        self.current_payload_read = 0;
        self.current_mask_key = [0; MASK_KEY_BYTES];
        self.next_message_in_progress = false;
        self.next_message_bytes = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> WsFrameLimits {
        WsFrameLimits::new(256, 512)
    }

    fn decode_one(bytes: &[u8]) -> WsFrame {
        let mut decoder = WsFrameDecoder::new(limits()).unwrap();
        let frames = decoder.push(bytes).unwrap();
        decoder.finish().unwrap();
        assert_eq!(frames.len(), 1);
        frames.into_iter().next().unwrap()
    }

    #[test]
    fn server_frame_is_unmasked_and_round_trips() {
        let encoded = encode_server_frame(b"hello", WsOpcode::Text).unwrap();
        assert_eq!(encoded[0], 0x81);
        assert_eq!(encoded[1] & 0x80, 0);
        let frame = decode_one(&encoded);
        assert!(frame.fin);
        assert_eq!(frame.opcode, WsOpcode::Text);
        assert_eq!(frame.payload, b"hello");
        assert!(!frame.masked);
    }

    #[test]
    fn client_frame_masks_and_decoder_unmasks() {
        let key = [0x37, 0xfa, 0x21, 0x3d];
        let encoded = encode_client_frame(b"hello", WsOpcode::Binary, key).unwrap();
        assert_eq!(encoded[0], 0x82);
        assert_ne!(encoded[1] & 0x80, 0);
        assert_eq!(&encoded[2..6], &key);
        assert_ne!(&encoded[6..], b"hello");
        let frame = decode_one(&encoded);
        assert_eq!(frame.opcode, WsOpcode::Binary);
        assert_eq!(frame.payload, b"hello");
        assert!(frame.masked);
    }

    #[test]
    fn input_can_split_at_every_wire_byte() {
        let encoded = encode_client_frame(&[0x20; 126], WsOpcode::Binary, [1, 2, 3, 4]).unwrap();
        let mut decoder = WsFrameDecoder::new(limits()).unwrap();
        let mut frames = Vec::new();
        for byte in encoded.iter() {
            frames.extend(decoder.push(std::slice::from_ref(byte)).unwrap());
        }
        decoder.finish().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].payload, vec![0x20; 126]);
        assert!(frames[0].masked);
    }

    #[test]
    fn fragmented_message_sequences_are_emitted_and_controls_interleave() {
        let first = encode_server_frame_with_fin(b"hel", WsOpcode::Text, false).unwrap();
        let ping = encode_server_frame(b"?", WsOpcode::Ping).unwrap();
        let middle = encode_server_frame_with_fin(b"l", WsOpcode::Continuation, false).unwrap();
        let last = encode_server_frame_with_fin(b"o", WsOpcode::Continuation, true).unwrap();
        let mut wire = Vec::new();
        wire.extend_from_slice(&first);
        wire.extend_from_slice(&ping);
        wire.extend_from_slice(&middle);
        wire.extend_from_slice(&last);

        let mut decoder = WsFrameDecoder::new(limits()).unwrap();
        let frames = decoder.push(&wire).unwrap();
        decoder.finish().unwrap();
        assert_eq!(
            frames,
            vec![
                WsFrame::new(false, WsOpcode::Text, b"hel".to_vec()),
                WsFrame::new(true, WsOpcode::Ping, b"?".to_vec()),
                WsFrame::new(false, WsOpcode::Continuation, b"l".to_vec()),
                WsFrame::new(true, WsOpcode::Continuation, b"o".to_vec()),
            ]
        );
    }

    #[test]
    fn all_control_opcodes_are_final_and_bounded() {
        for opcode in [WsOpcode::Close, WsOpcode::Ping, WsOpcode::Pong] {
            let encoded = encode_server_frame(&[0x44; 125], opcode).unwrap();
            let frame = decode_one(&encoded);
            assert_eq!(frame.opcode, opcode);
            assert_eq!(frame.payload.len(), 125);
            assert!(frame.fin);
        }
        assert_eq!(
            encode_server_frame_with_fin(b"x", WsOpcode::Ping, false),
            Err(WsFrameError::ControlFrameFragmented)
        );
        assert_eq!(
            encode_server_frame(&[0; 126], WsOpcode::Pong),
            Err(WsFrameError::ControlFrameTooLarge { length: 126 })
        );
    }

    #[test]
    fn decoder_rejects_control_constraints() {
        assert_eq!(
            WsFrameDecoder::new(limits()).unwrap().push(&[0x09, 0]),
            Err(WsFrameError::ControlFrameFragmented)
        );
        assert_eq!(
            WsFrameDecoder::new(limits())
                .unwrap()
                .push(&[0x89, 126, 0, 126]),
            Err(WsFrameError::ControlFrameTooLarge { length: 126 })
        );
    }

    #[test]
    fn decoder_rejects_reserved_bits_and_invalid_opcodes() {
        assert_eq!(
            WsFrameDecoder::new(limits()).unwrap().push(&[0xc1, 0]),
            Err(WsFrameError::ReservedBits { bits: 0x40 })
        );
        assert_eq!(
            WsFrameDecoder::new(limits()).unwrap().push(&[0x83, 0]),
            Err(WsFrameError::InvalidOpcode { opcode: 3 })
        );
        assert_eq!(
            WsFrameDecoder::new(limits()).unwrap().push(&[0x8b, 0]),
            Err(WsFrameError::InvalidOpcode { opcode: 11 })
        );
    }

    #[test]
    fn decoder_rejects_noncanonical_and_forbidden_lengths() {
        let limits = WsFrameLimits::new(70_000, 70_000);
        assert_eq!(
            WsFrameDecoder::new(limits)
                .unwrap()
                .push(&[0x82, 126, 0, 125]),
            Err(WsFrameError::InvalidLengthEncoding {
                indicator: 126,
                length: 125,
            })
        );
        assert_eq!(
            WsFrameDecoder::new(limits)
                .unwrap()
                .push(&[0x82, 127, 0, 0, 0, 0, 0, 0, 0, 1]),
            Err(WsFrameError::InvalidLengthEncoding {
                indicator: 127,
                length: 1,
            })
        );
        assert_eq!(
            WsFrameDecoder::new(limits)
                .unwrap()
                .push(&[0x82, 127, 0x80, 0, 0, 0, 0, 0, 0, 0]),
            Err(WsFrameError::InvalidLengthEncoding {
                indicator: 127,
                length: 0x8000_0000_0000_0000,
            })
        );
    }

    #[test]
    fn decoder_enforces_frame_and_message_limits_before_allocation() {
        assert_eq!(
            WsFrameDecoder::new(WsFrameLimits::new(3, 10))
                .unwrap()
                .push(&[0x82, 4, 1, 2, 3, 4]),
            Err(WsFrameError::FrameTooLarge {
                length: 4,
                limit: 3
            })
        );

        let limits = WsFrameLimits::new(3, 4);
        let first = encode_server_frame_with_fin(b"ab", WsOpcode::Text, false).unwrap();
        let second = encode_server_frame_with_fin(b"cde", WsOpcode::Continuation, false).unwrap();
        let mut decoder = WsFrameDecoder::new(limits).unwrap();
        assert_eq!(decoder.push(&first).unwrap().len(), 1);
        assert_eq!(
            decoder.push(&second),
            Err(WsFrameError::MessageTooLarge {
                length: 5,
                limit: 4
            })
        );
        let third = encode_server_frame_with_fin(b"e", WsOpcode::Continuation, false).unwrap();
        let mut decoder = WsFrameDecoder::new(WsFrameLimits::new(3, 4)).unwrap();
        decoder.push(&first).unwrap();
        assert_eq!(decoder.push(&third).unwrap().len(), 1);
    }

    #[test]
    fn decoder_bounds_frames_returned_by_one_push() {
        let limits = limits().with_max_frames_per_push(2);
        let first = encode_server_frame(&[], WsOpcode::Ping).unwrap();
        let second = encode_server_frame(&[], WsOpcode::Pong).unwrap();
        let third = encode_server_frame(&[], WsOpcode::Close).unwrap();
        let mut wire = Vec::new();
        wire.extend_from_slice(&first);
        wire.extend_from_slice(&second);
        wire.extend_from_slice(&third);

        assert_eq!(
            WsFrameDecoder::new(limits).unwrap().push(&wire),
            Err(WsFrameError::TooManyFrames { count: 3, limit: 2 })
        );
    }

    #[test]
    fn decoder_rejects_bad_continuation_sequences() {
        let continuation = encode_server_frame(b"x", WsOpcode::Continuation).unwrap();
        assert_eq!(
            WsFrameDecoder::new(limits()).unwrap().push(&continuation),
            Err(WsFrameError::UnexpectedContinuation)
        );

        let first = encode_server_frame_with_fin(b"x", WsOpcode::Text, false).unwrap();
        let second = encode_server_frame(b"y", WsOpcode::Binary).unwrap();
        let mut decoder = WsFrameDecoder::new(limits()).unwrap();
        decoder.push(&first).unwrap();
        assert_eq!(
            decoder.push(&second),
            Err(WsFrameError::UnexpectedDataFrame)
        );
    }

    #[test]
    fn finish_reports_truncated_header_and_payload() {
        let encoded = encode_server_frame(b"payload", WsOpcode::Binary).unwrap();
        let mut decoder = WsFrameDecoder::new(limits()).unwrap();
        decoder.push(&encoded[..1]).unwrap();
        assert_eq!(
            decoder.finish(),
            Err(WsFrameError::Truncated {
                needed: 2,
                available: 1
            })
        );

        decoder.reset();
        decoder.push(&encoded[..4]).unwrap();
        assert_eq!(
            decoder.finish(),
            Err(WsFrameError::Truncated {
                needed: 9,
                available: 4
            })
        );
        assert_eq!(decoder.buffered_bytes(), 4);

        decoder.reset();
        assert_eq!(decoder.push(&encoded).unwrap().len(), 1);
        decoder.finish().unwrap();
    }

    #[test]
    fn finish_reports_an_open_fragmented_message_and_reset_reuses_decoder() {
        let first = encode_server_frame_with_fin(b"part", WsOpcode::Text, false).unwrap();
        let complete = encode_server_frame(b"ok", WsOpcode::Binary).unwrap();
        let mut decoder = WsFrameDecoder::new(limits()).unwrap();
        assert_eq!(decoder.push(&first).unwrap().len(), 1);
        assert_eq!(
            decoder.finish(),
            Err(WsFrameError::IncompleteMessage { bytes: 4 })
        );
        decoder.reset();
        assert_eq!(
            decoder.push(&complete).unwrap(),
            vec![decode_one(&complete)]
        );
        decoder.finish().unwrap();
    }

    #[test]
    fn mask_key_length_is_checked() {
        assert_eq!(
            encode_client_frame(b"x", WsOpcode::Text, &[1u8, 2u8, 3u8][..]),
            Err(WsFrameError::InvalidMaskKeyLength { actual: 3 })
        );
    }

    #[test]
    fn opcode_wire_values_are_stable() {
        assert_eq!(WsOpcode::Continuation.wire_value(), 0);
        assert_eq!(WsOpcode::Text.wire_value(), 1);
        assert_eq!(WsOpcode::Binary.wire_value(), 2);
        assert_eq!(WsOpcode::Close.wire_value(), 8);
        assert_eq!(WsOpcode::Ping.wire_value(), 9);
        assert_eq!(WsOpcode::Pong.wire_value(), 10);
        assert_eq!(WsOpcode::try_from(0xa), Ok(WsOpcode::Pong));
        assert_eq!(
            WsOpcode::try_from(0xb),
            Err(WsFrameError::InvalidOpcode { opcode: 0xb })
        );
    }
}
