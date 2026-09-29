//! Bounded Steam3 TCP channel encryption.
//!
//! The channel-encryption handshake is a legacy binary protocol. It is kept in a separate adapter
//! so the existing plaintext TCP, TLS, and WebSocket channels retain their explicit transport
//! semantics. Only the payload inside the `VT01` envelope is encrypted after the handshake.

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
use rsa::traits::PublicKeyParts;
use rsa::{BoxedUint, RsaPublicKey};
use sha1::{Digest, Sha1};
use std::fmt;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{timeout, timeout_at, Instant as TokioInstant};

use super::async_tcp::{
    connect_tcp_stream, AsyncCmChannel, AsyncCmChannelByteCounters, AsyncCmChannelFuture,
    AsyncTcpChannelConfig, AsyncTcpChannelError,
};
use super::{CmEndpoint, CmTransport, CM_TCP_MAGIC};

const CHANNEL_ENCRYPT_REQUEST: u32 = 1303;
const CHANNEL_ENCRYPT_RESPONSE: u32 = 1304;
const CHANNEL_ENCRYPT_RESULT: u32 = 1305;
const CHANNEL_ENCRYPT_PROTOCOL_VERSION: u32 = 1;
const CHANNEL_ENCRYPT_KEY_SIZE: usize = 128;
const CHANNEL_ENCRYPT_MIN_CHALLENGE: usize = 16;
const CHANNEL_ENCRYPT_MAX_CHALLENGE: usize = 256;
const SESSION_KEY_LEN: usize = 32;
const AES_BLOCK_LEN: usize = 16;
const HMAC_KEY_LEN: usize = 16;
const HMAC_IV_RANDOM_LEN: usize = 3;
const HMAC_IV_HASH_LEN: usize = AES_BLOCK_LEN - HMAC_IV_RANDOM_LEN;
const HMAC_SHA1_LEN: usize = 20;
const BASIC_HEADER_LEN: usize = 20;
const HANDSHAKE_BODY_MAX: usize = 8 + CHANNEL_ENCRYPT_MAX_CHALLENGE;
const ENCRYPT_RESPONSE_LEN: usize = BASIC_HEADER_LEN + 16 + CHANNEL_ENCRYPT_KEY_SIZE;
const ENCRYPTED_PAYLOAD_OVERHEAD: u64 = 32;

/// Steam deployment universe used by the channel-encryption key selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum Steam3Universe {
    Public = 1,
    Beta = 2,
    Internal = 3,
    Dev = 4,
}

impl Steam3Universe {
    fn from_wire(value: i32) -> Option<Self> {
        match value {
            1 => Some(Self::Public),
            2 => Some(Self::Beta),
            3 => Some(Self::Internal),
            4 => Some(Self::Dev),
            _ => None,
        }
    }
}

/// Configuration for an explicit Steam3-encrypted TCP channel.
#[derive(Clone, Debug)]
pub struct Steam3ChannelConfig {
    pub tcp: AsyncTcpChannelConfig,
    pub handshake_timeout: Duration,
    pub max_payload_bytes: u32,
    pub universe: Steam3Universe,
    pub public_key_der: Vec<u8>,
}

impl Steam3ChannelConfig {
    /// Builds a public-universe configuration from the pinned public Steam key.
    pub fn public(tcp: AsyncTcpChannelConfig) -> Self {
        Self {
            tcp,
            handshake_timeout: Duration::from_secs(10),
            max_payload_bytes: 8 * 1024 * 1024,
            universe: Steam3Universe::Public,
            public_key_der: public_universe_key_der().to_vec(),
        }
    }

    fn validate(&self) -> Result<(), Steam3ChannelError> {
        if self.tcp.connect_timeout.is_zero()
            || self.tcp.read_timeout.is_zero()
            || self.tcp.write_timeout.is_zero()
            || self.tcp.max_address_candidates == 0
            || self.handshake_timeout.is_zero()
            || self.max_payload_bytes == 0
            || self.public_key_der.is_empty()
        {
            return Err(Steam3ChannelError::InvalidConfiguration);
        }
        if u64::from(self.max_payload_bytes) < u64::from(ENCRYPT_RESPONSE_LEN as u32)
            || u64::from(self.max_payload_bytes)
                .checked_add(ENCRYPTED_PAYLOAD_OVERHEAD)
                .is_none_or(|value| value > u64::from(u32::MAX))
        {
            return Err(Steam3ChannelError::InvalidConfiguration);
        }
        Ok(())
    }
}

/// Errors raised by the bounded Steam3 channel.
#[non_exhaustive]
#[derive(Debug)]
pub enum Steam3ChannelError {
    InvalidConfiguration,
    UnsupportedTransport(CmTransport),
    Io(io::Error),
    ConnectTimeout,
    HandshakeTimeout,
    ReadTimeout,
    ReadTimeoutAt {
        stage: &'static str,
        bytes_received: u64,
    },
    WriteTimeout,
    NotConnected,
    EndOfStream,
    InvalidEnvelope,
    EnvelopeTooLarge {
        length: u64,
        limit: u64,
    },
    TruncatedEnvelope {
        stage: &'static str,
    },
    InvalidMagic {
        actual: u32,
    },
    UnexpectedMessage {
        expected: u32,
        actual: u32,
    },
    InvalidProtocolVersion {
        actual: u32,
    },
    InvalidUniverse {
        actual: i32,
    },
    InvalidChallengeLength {
        actual: u64,
    },
    InvalidHandshake,
    InvalidResult {
        actual: i32,
    },
    InvalidKey,
    RsaEncryptionFailed,
    RandomnessFailed,
    InvalidCrc,
    InvalidCiphertext,
    InvalidPadding,
    HmacMismatch,
    AllocationFailed,
}

impl fmt::Display for Steam3ChannelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => {
                formatter.write_str("Steam3 channel configuration is invalid")
            }
            Self::UnsupportedTransport(transport) => {
                write!(formatter, "Steam3 channel does not support {transport:?}")
            }
            Self::Io(error) => write!(formatter, "Steam3 channel I/O failed: {error}"),
            Self::ConnectTimeout => formatter.write_str("Steam3 channel connect timed out"),
            Self::HandshakeTimeout => formatter.write_str("Steam3 encryption handshake timed out"),
            Self::ReadTimeout => formatter.write_str("Steam3 channel read timed out"),
            Self::ReadTimeoutAt {
                stage,
                bytes_received,
            } => write!(
                formatter,
                "Steam3 channel read timed out during {stage} after {bytes_received} bytes"
            ),
            Self::WriteTimeout => formatter.write_str("Steam3 channel write timed out"),
            Self::NotConnected => formatter.write_str("Steam3 channel is not connected"),
            Self::EndOfStream => formatter.write_str("Steam3 channel reached EOF"),
            Self::InvalidEnvelope => {
                formatter.write_str("Steam3 channel received an invalid VT01 envelope")
            }
            Self::EnvelopeTooLarge { length, limit } => {
                write!(
                    formatter,
                    "Steam3 envelope is {length} bytes, limit is {limit}"
                )
            }
            Self::TruncatedEnvelope { stage } => {
                write!(
                    formatter,
                    "Steam3 VT01 envelope was truncated while reading {stage}"
                )
            }
            Self::InvalidMagic { actual } => {
                write!(formatter, "Steam3 VT01 magic was 0x{actual:08x}")
            }
            Self::UnexpectedMessage { expected, actual } => {
                write!(
                    formatter,
                    "Steam3 expected EMsg {expected}, received {actual}"
                )
            }
            Self::InvalidProtocolVersion { actual } => {
                write!(formatter, "Steam3 protocol version {actual} is unsupported")
            }
            Self::InvalidUniverse { actual } => {
                write!(formatter, "Steam3 universe {actual} is invalid")
            }
            Self::InvalidChallengeLength { actual } => {
                write!(formatter, "Steam3 encryption challenge has {actual} bytes")
            }
            Self::InvalidHandshake => {
                formatter.write_str("Steam3 encryption handshake is malformed")
            }
            Self::InvalidResult { actual } => {
                write!(formatter, "Steam3 encryption result was {actual}")
            }
            Self::InvalidKey => formatter.write_str("Steam3 public key is invalid"),
            Self::RsaEncryptionFailed => {
                formatter.write_str("Steam3 RSA handshake encryption failed")
            }
            Self::RandomnessFailed => formatter.write_str("Steam3 secure random generation failed"),
            Self::InvalidCrc => formatter.write_str("Steam3 encryption handshake CRC is invalid"),
            Self::InvalidCiphertext => formatter.write_str("Steam3 encrypted payload is malformed"),
            Self::InvalidPadding => {
                formatter.write_str("Steam3 encrypted payload padding is invalid")
            }
            Self::HmacMismatch => formatter.write_str("Steam3 encrypted payload HMAC is invalid"),
            Self::AllocationFailed => formatter.write_str("Steam3 channel allocation failed"),
        }
    }
}

impl std::error::Error for Steam3ChannelError {}

/// Tokio-owned Steam3-encrypted TCP channel.
pub struct AsyncSteam3TcpChannel {
    config: Steam3ChannelConfig,
    stream: Option<TcpStream>,
    cipher: Option<SessionCipher>,
    encrypted: bool,
    pending: Vec<u8>,
    bytes_received: u64,
    bytes_sent: u64,
}

impl fmt::Debug for AsyncSteam3TcpChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncSteam3TcpChannel")
            .field("config", &self.config)
            .field("connected", &self.stream.is_some())
            .field("encrypted", &self.encrypted)
            .field("bytes_received", &self.bytes_received)
            .finish()
    }
}

impl AsyncSteam3TcpChannel {
    pub fn new(config: Steam3ChannelConfig) -> Result<Self, Steam3ChannelError> {
        config.validate()?;
        Ok(Self {
            config,
            stream: None,
            cipher: None,
            encrypted: false,
            pending: Vec::new(),
            bytes_received: 0,
            bytes_sent: 0,
        })
    }

    pub fn config(&self) -> &Steam3ChannelConfig {
        &self.config
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some() && self.encrypted
    }

    pub async fn connect(&mut self, endpoint: &CmEndpoint) -> Result<(), Steam3ChannelError> {
        if endpoint.transport() != CmTransport::Tcp {
            return Err(Steam3ChannelError::UnsupportedTransport(
                endpoint.transport(),
            ));
        }
        self.close();
        let stream = connect_tcp_stream(self.config.tcp, endpoint, None)
            .await
            .map_err(map_tcp_error)?;
        self.stream = Some(stream);
        let result = timeout(self.config.handshake_timeout, self.negotiate()).await;
        let result = match result {
            Ok(result) => result,
            Err(_) => Err(Steam3ChannelError::HandshakeTimeout),
        };
        if let Err(error) = result {
            self.close();
            return Err(error);
        }
        self.encrypted = true;
        Ok(())
    }

    pub async fn send(&mut self, bytes: &[u8]) -> Result<(), Steam3ChannelError> {
        let envelope = if self.encrypted {
            let payload = decode_outer_envelope(bytes, self.config.max_payload_bytes)?;
            self.cipher
                .as_mut()
                .ok_or(Steam3ChannelError::NotConnected)?
                .encrypt(payload)?
        } else {
            bytes.to_vec()
        };
        let output = if self.encrypted {
            encode_outer_envelope(
                &envelope,
                wire_payload_limit(self.config.max_payload_bytes)?,
            )?
        } else {
            envelope
        };
        self.write_raw(&output).await
    }

    pub async fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, Steam3ChannelError> {
        if buffer.is_empty() {
            return Err(Steam3ChannelError::InvalidConfiguration);
        }
        if self.pending.is_empty() {
            let payload = self.read_envelope().await?;
            let plaintext = if self.encrypted {
                self.cipher
                    .as_mut()
                    .ok_or(Steam3ChannelError::NotConnected)?
                    .decrypt(&payload)?
            } else {
                payload
            };
            self.pending =
                encode_outer_envelope(&plaintext, u64::from(self.config.max_payload_bytes))?;
        }
        let count = self.pending.len().min(buffer.len());
        buffer[..count].copy_from_slice(&self.pending[..count]);
        self.pending.drain(..count);
        Ok(count)
    }

    pub async fn shutdown(&mut self) -> Result<(), Steam3ChannelError> {
        let Some(mut stream) = self.stream.take() else {
            self.cipher = None;
            self.encrypted = false;
            self.pending.clear();
            return Ok(());
        };
        self.cipher = None;
        self.encrypted = false;
        self.pending.clear();
        timeout(self.config.tcp.write_timeout, stream.shutdown())
            .await
            .map_err(|_| Steam3ChannelError::WriteTimeout)?
            .map_err(Steam3ChannelError::Io)
    }

    pub fn close(&mut self) {
        self.stream.take();
        self.cipher = None;
        self.encrypted = false;
        self.pending.clear();
    }

    async fn negotiate(&mut self) -> Result<(), Steam3ChannelError> {
        let request = self.read_envelope().await?;
        let (challenge, universe) = decode_encrypt_request(&request)?;
        if universe != self.config.universe {
            return Err(Steam3ChannelError::InvalidUniverse {
                actual: universe as i32,
            });
        }
        let mut session_key = [0_u8; SESSION_KEY_LEN];
        fill_random(&mut session_key)?;
        let encrypted = encrypt_handshake(&self.config.public_key_der, &session_key, &challenge)?;
        let response = encode_encrypt_response(&encrypted)?;
        let response = encode_outer_envelope(&response, u64::from(self.config.max_payload_bytes))?;
        self.write_raw(&response).await?;
        let result = self.read_envelope().await?;
        let result = decode_encrypt_result(&result)?;
        if result != 1 {
            return Err(Steam3ChannelError::InvalidResult { actual: result });
        }
        self.cipher = Some(SessionCipher::new(session_key));
        // The stack copy is overwritten as soon as the key has been handed to the cipher, so a core dump or a
        // swapped page does not carry a second copy of it.
        session_key.fill(0);
        Ok(())
    }

    async fn write_raw(&mut self, envelope: &[u8]) -> Result<(), Steam3ChannelError> {
        let stream = self
            .stream
            .as_mut()
            .ok_or(Steam3ChannelError::NotConnected)?;
        timeout(self.config.tcp.write_timeout, stream.write_all(envelope))
            .await
            .map_err(|_| Steam3ChannelError::WriteTimeout)?
            .map_err(Steam3ChannelError::Io)?;
        self.bytes_sent = self
            .bytes_sent
            .checked_add(u64::try_from(envelope.len()).unwrap_or(u64::MAX))
            .ok_or(Steam3ChannelError::AllocationFailed)?;
        Ok(())
    }

    async fn read_envelope(&mut self) -> Result<Vec<u8>, Steam3ChannelError> {
        let mut prefix = [0_u8; 8];
        self.read_exact(&mut prefix, "prefix").await?;
        let length = u64::from(u32::from_le_bytes(prefix[..4].try_into().unwrap_or([0; 4])));
        let magic = u32::from_le_bytes(prefix[4..].try_into().unwrap_or([0; 4]));
        if magic != CM_TCP_MAGIC {
            return Err(Steam3ChannelError::InvalidMagic { actual: magic });
        }
        let max_payload = if self.encrypted {
            wire_payload_limit(self.config.max_payload_bytes)?
        } else {
            u64::from(self.config.max_payload_bytes)
        };
        if length > max_payload {
            return Err(Steam3ChannelError::EnvelopeTooLarge {
                length,
                limit: max_payload,
            });
        }
        let length = usize::try_from(length).map_err(|_| Steam3ChannelError::AllocationFailed)?;
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(length)
            .map_err(|_| Steam3ChannelError::AllocationFailed)?;
        payload.resize(length, 0);
        self.read_exact(&mut payload, "payload").await?;
        Ok(payload)
    }

    async fn read_exact(
        &mut self,
        buffer: &mut [u8],
        stage: &'static str,
    ) -> Result<(), Steam3ChannelError> {
        let deadline = TokioInstant::now() + self.config.tcp.read_timeout;
        let mut offset = 0_usize;
        while offset < buffer.len() {
            let stream = self
                .stream
                .as_mut()
                .ok_or(Steam3ChannelError::NotConnected)?;
            match timeout_at(deadline, stream.read(&mut buffer[offset..])).await {
                Err(_) => {
                    return Err(Steam3ChannelError::ReadTimeoutAt {
                        stage,
                        bytes_received: u64::try_from(offset).unwrap_or(u64::MAX),
                    })
                }
                Ok(Err(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(Steam3ChannelError::TruncatedEnvelope { stage })
                }
                Ok(Err(error)) => return Err(Steam3ChannelError::Io(error)),
                Ok(Ok(0)) => return Err(Steam3ChannelError::TruncatedEnvelope { stage }),
                Ok(Ok(count)) => {
                    offset = offset
                        .checked_add(count)
                        .ok_or(Steam3ChannelError::AllocationFailed)?;
                    self.bytes_received = self
                        .bytes_received
                        .checked_add(u64::try_from(count).unwrap_or(u64::MAX))
                        .ok_or(Steam3ChannelError::AllocationFailed)?;
                }
            }
        }
        Ok(())
    }
}

impl AsyncCmChannel for AsyncSteam3TcpChannel {
    fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move {
            self.connect(endpoint)
                .await
                .map_err(AsyncTcpChannelError::Steam3)
        })
    }

    fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { self.send(bytes).await.map_err(AsyncTcpChannelError::Steam3) })
    }

    fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
        Box::pin(async move {
            self.receive(buffer)
                .await
                .map_err(AsyncTcpChannelError::Steam3)
        })
    }

    fn byte_counters(&self) -> Option<AsyncCmChannelByteCounters> {
        Some(AsyncCmChannelByteCounters {
            bytes_sent: self.bytes_sent,
            bytes_received: self.bytes_received,
        })
    }

    fn read_timeout(&self) -> Option<Duration> {
        Some(self.config.tcp.read_timeout)
    }

    fn shutdown<'a>(&'a mut self) -> AsyncCmChannelFuture<'a, ()> {
        Box::pin(async move { self.shutdown().await.map_err(AsyncTcpChannelError::Steam3) })
    }

    fn close(&mut self) {
        self.close();
    }

    fn is_connected(&self) -> bool {
        self.is_connected()
    }
}

struct SessionCipher {
    aes: Aes256,
    hmac_key: [u8; HMAC_KEY_LEN],
}

impl Drop for SessionCipher {
    fn drop(&mut self) {
        // The HMAC key is this crate's own material, so it is overwritten when the cipher goes away. The AES
        // key schedule lives inside the `aes` implementation and is not addressable from here.
        self.hmac_key.fill(0);
    }
}

impl SessionCipher {
    fn new(session_key: [u8; SESSION_KEY_LEN]) -> Self {
        let mut hmac_key = [0_u8; HMAC_KEY_LEN];
        hmac_key.copy_from_slice(&session_key[..HMAC_KEY_LEN]);
        Self {
            aes: Aes256::new_from_slice(&session_key).expect("32-byte AES key"),
            hmac_key,
        }
    }

    fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, Steam3ChannelError> {
        let mut random = [0_u8; HMAC_IV_RANDOM_LEN];
        fill_random(&mut random)?;
        let digest = hmac_sha1(&self.hmac_key, &random, plaintext);
        let mut iv = [0_u8; AES_BLOCK_LEN];
        iv[..HMAC_IV_HASH_LEN].copy_from_slice(&digest[..HMAC_IV_HASH_LEN]);
        iv[HMAC_IV_HASH_LEN..].copy_from_slice(&random);
        let padded_len = plaintext
            .len()
            .checked_add(AES_BLOCK_LEN - plaintext.len() % AES_BLOCK_LEN)
            .ok_or(Steam3ChannelError::AllocationFailed)?;
        let total_len = AES_BLOCK_LEN
            .checked_add(padded_len)
            .ok_or(Steam3ChannelError::AllocationFailed)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(total_len)
            .map_err(|_| Steam3ChannelError::AllocationFailed)?;
        let mut encrypted_iv = iv;
        self.aes.encrypt_block((&mut encrypted_iv).into());
        output.extend_from_slice(&encrypted_iv);
        let padding = u8::try_from(padded_len - plaintext.len())
            .map_err(|_| Steam3ChannelError::AllocationFailed)?;
        let mut previous = iv;
        for chunk in plaintext.chunks(AES_BLOCK_LEN) {
            let mut block = [padding; AES_BLOCK_LEN];
            block[..chunk.len()].copy_from_slice(chunk);
            for (value, prior) in block.iter_mut().zip(previous) {
                *value ^= prior;
            }
            self.aes.encrypt_block((&mut block).into());
            output.extend_from_slice(&block);
            previous = block;
        }
        if plaintext.len() % AES_BLOCK_LEN == 0 {
            let mut block = [padding; AES_BLOCK_LEN];
            for (value, prior) in block.iter_mut().zip(previous) {
                *value ^= prior;
            }
            self.aes.encrypt_block((&mut block).into());
            output.extend_from_slice(&block);
        }
        Ok(output)
    }

    fn decrypt(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, Steam3ChannelError> {
        if ciphertext.len() < AES_BLOCK_LEN * 2
            || (ciphertext.len() - AES_BLOCK_LEN) % AES_BLOCK_LEN != 0
        {
            return Err(Steam3ChannelError::InvalidCiphertext);
        }
        let mut iv = [0_u8; AES_BLOCK_LEN];
        iv.copy_from_slice(&ciphertext[..AES_BLOCK_LEN]);
        self.aes.decrypt_block((&mut iv).into());
        let mut plaintext = Vec::new();
        plaintext
            .try_reserve_exact(ciphertext.len() - AES_BLOCK_LEN)
            .map_err(|_| Steam3ChannelError::AllocationFailed)?;
        let mut previous = iv;
        for chunk in ciphertext[AES_BLOCK_LEN..].chunks_exact(AES_BLOCK_LEN) {
            let mut block = [0_u8; AES_BLOCK_LEN];
            block.copy_from_slice(chunk);
            let encrypted = block;
            self.aes.decrypt_block((&mut block).into());
            for (value, prior) in block.iter_mut().zip(previous) {
                *value ^= prior;
            }
            plaintext.extend_from_slice(&block);
            previous = encrypted;
        }
        let padding = usize::from(*plaintext.last().ok_or(Steam3ChannelError::InvalidPadding)?);
        if !(1..=AES_BLOCK_LEN).contains(&padding)
            || plaintext.len() < padding
            || !plaintext[plaintext.len() - padding..]
                .iter()
                .all(|value| usize::from(*value) == padding)
        {
            return Err(Steam3ChannelError::InvalidPadding);
        }
        let plaintext_len = plaintext.len() - padding;
        let digest = hmac_sha1(
            &self.hmac_key,
            &iv[HMAC_IV_HASH_LEN..],
            &plaintext[..plaintext_len],
        );
        if !constant_time_eq(&digest[..HMAC_IV_HASH_LEN], &iv[..HMAC_IV_HASH_LEN]) {
            return Err(Steam3ChannelError::HmacMismatch);
        }
        plaintext.truncate(plaintext_len);
        Ok(plaintext)
    }
}

fn decode_encrypt_request(input: &[u8]) -> Result<(Vec<u8>, Steam3Universe), Steam3ChannelError> {
    if input.len() < BASIC_HEADER_LEN + 8 + CHANNEL_ENCRYPT_MIN_CHALLENGE
        || input.len() > BASIC_HEADER_LEN + HANDSHAKE_BODY_MAX
    {
        return Err(Steam3ChannelError::InvalidHandshake);
    }
    let emsg = u32::from_le_bytes(
        input[..4]
            .try_into()
            .map_err(|_| Steam3ChannelError::InvalidHandshake)?,
    );
    if emsg != CHANNEL_ENCRYPT_REQUEST {
        return Err(Steam3ChannelError::UnexpectedMessage {
            expected: CHANNEL_ENCRYPT_REQUEST,
            actual: emsg,
        });
    }
    let protocol_offset = BASIC_HEADER_LEN;
    let protocol = u32::from_le_bytes(
        input[protocol_offset..protocol_offset + 4]
            .try_into()
            .map_err(|_| Steam3ChannelError::InvalidHandshake)?,
    );
    if protocol != CHANNEL_ENCRYPT_PROTOCOL_VERSION {
        return Err(Steam3ChannelError::InvalidProtocolVersion { actual: protocol });
    }
    let universe_value = i32::from_le_bytes(
        input[protocol_offset + 4..protocol_offset + 8]
            .try_into()
            .map_err(|_| Steam3ChannelError::InvalidHandshake)?,
    );
    let universe =
        Steam3Universe::from_wire(universe_value).ok_or(Steam3ChannelError::InvalidUniverse {
            actual: universe_value,
        })?;
    let challenge = &input[protocol_offset + 8..];
    let challenge_len =
        u64::try_from(challenge.len()).map_err(|_| Steam3ChannelError::AllocationFailed)?;
    if challenge.len() < CHANNEL_ENCRYPT_MIN_CHALLENGE
        || challenge.len() > CHANNEL_ENCRYPT_MAX_CHALLENGE
    {
        return Err(Steam3ChannelError::InvalidChallengeLength {
            actual: challenge_len,
        });
    }
    Ok((challenge.to_vec(), universe))
}

fn encode_encrypt_response(encrypted: &[u8]) -> Result<Vec<u8>, Steam3ChannelError> {
    if encrypted.len() != CHANNEL_ENCRYPT_KEY_SIZE {
        return Err(Steam3ChannelError::InvalidKey);
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(BASIC_HEADER_LEN + 12 + encrypted.len())
        .map_err(|_| Steam3ChannelError::AllocationFailed)?;
    output.extend_from_slice(&CHANNEL_ENCRYPT_RESPONSE.to_le_bytes());
    output.extend_from_slice(&u64::MAX.to_le_bytes());
    output.extend_from_slice(&u64::MAX.to_le_bytes());
    output.extend_from_slice(&CHANNEL_ENCRYPT_PROTOCOL_VERSION.to_le_bytes());
    output.extend_from_slice(&(CHANNEL_ENCRYPT_KEY_SIZE as u32).to_le_bytes());
    output.extend_from_slice(encrypted);
    output.extend_from_slice(&crc32(encrypted).to_le_bytes());
    output.extend_from_slice(&0_u32.to_le_bytes());
    Ok(output)
}

fn decode_encrypt_result(input: &[u8]) -> Result<i32, Steam3ChannelError> {
    if input.len() != BASIC_HEADER_LEN + 4 {
        return Err(Steam3ChannelError::InvalidHandshake);
    }
    let emsg = u32::from_le_bytes(
        input[..4]
            .try_into()
            .map_err(|_| Steam3ChannelError::InvalidHandshake)?,
    );
    if emsg != CHANNEL_ENCRYPT_RESULT {
        return Err(Steam3ChannelError::UnexpectedMessage {
            expected: CHANNEL_ENCRYPT_RESULT,
            actual: emsg,
        });
    }
    Ok(i32::from_le_bytes(
        input[BASIC_HEADER_LEN..]
            .try_into()
            .map_err(|_| Steam3ChannelError::InvalidHandshake)?,
    ))
}

fn encrypt_handshake(
    public_key_der: &[u8],
    session_key: &[u8; SESSION_KEY_LEN],
    challenge: &[u8],
) -> Result<Vec<u8>, Steam3ChannelError> {
    use rsa::pkcs8::DecodePublicKey;
    let public_key = RsaPublicKey::from_public_key_der(public_key_der)
        .map_err(|_| Steam3ChannelError::InvalidKey)?;
    if public_key.size() != CHANNEL_ENCRYPT_KEY_SIZE {
        return Err(Steam3ChannelError::InvalidKey);
    }
    let plaintext_len = SESSION_KEY_LEN
        .checked_add(challenge.len())
        .ok_or(Steam3ChannelError::AllocationFailed)?;
    let mut plaintext = Vec::new();
    plaintext
        .try_reserve_exact(plaintext_len)
        .map_err(|_| Steam3ChannelError::AllocationFailed)?;
    plaintext.extend_from_slice(session_key);
    plaintext.extend_from_slice(challenge);
    let encoded = oaep_sha1_encode(&plaintext, public_key.size())?;
    let message = BoxedUint::from_be_slice(
        &encoded,
        u32::try_from(public_key.size() * 8).unwrap_or(u32::MAX),
    )
    .map_err(|_| Steam3ChannelError::RsaEncryptionFailed)?;
    let encrypted = rsa::hazmat::rsa_encrypt(&public_key, &message)
        .map_err(|_| Steam3ChannelError::RsaEncryptionFailed)?;
    let bytes = encrypted.to_be_bytes();
    if bytes.len() != CHANNEL_ENCRYPT_KEY_SIZE {
        return Err(Steam3ChannelError::RsaEncryptionFailed);
    }
    Ok(bytes.into_vec())
}

fn oaep_sha1_encode(message: &[u8], modulus_size: usize) -> Result<Vec<u8>, Steam3ChannelError> {
    let required = message
        .len()
        .checked_add(2 * HMAC_SHA1_LEN + 2)
        .ok_or(Steam3ChannelError::RsaEncryptionFailed)?;
    if required > modulus_size {
        return Err(Steam3ChannelError::RsaEncryptionFailed);
    }
    let mut seed = [0_u8; HMAC_SHA1_LEN];
    fill_random(&mut seed)?;
    let empty_hash = Sha1::digest([]);
    let db_len = modulus_size - HMAC_SHA1_LEN - 1;
    let mut db = vec![0_u8; db_len];
    db[..HMAC_SHA1_LEN].copy_from_slice(&empty_hash);
    db[db_len - message.len() - 1] = 1;
    db[db_len - message.len()..].copy_from_slice(message);
    mgf1_xor(&mut db, &seed);
    mgf1_xor(&mut seed, &db);
    let mut encoded = vec![0_u8; modulus_size];
    encoded[HMAC_SHA1_LEN + 1..].copy_from_slice(&db);
    encoded[1..HMAC_SHA1_LEN + 1].copy_from_slice(&seed);
    Ok(encoded)
}

#[cfg(test)]
fn oaep_sha1_decode(encoded: &[u8]) -> Result<Vec<u8>, Steam3ChannelError> {
    if encoded.len() < 2 * HMAC_SHA1_LEN + 2 || encoded[0] != 0 {
        return Err(Steam3ChannelError::RsaEncryptionFailed);
    }
    let mut seed = encoded[1..HMAC_SHA1_LEN + 1].to_vec();
    let mut db = encoded[HMAC_SHA1_LEN + 1..].to_vec();
    mgf1_xor(&mut seed, &db);
    mgf1_xor(&mut db, &seed);
    let empty_hash = Sha1::digest([]);
    if !constant_time_eq(&db[..HMAC_SHA1_LEN], &empty_hash) {
        return Err(Steam3ChannelError::RsaEncryptionFailed);
    }
    let separator = db[HMAC_SHA1_LEN..]
        .iter()
        .position(|value| *value != 0)
        .ok_or(Steam3ChannelError::RsaEncryptionFailed)?
        + HMAC_SHA1_LEN;
    if db[separator] != 1 {
        return Err(Steam3ChannelError::RsaEncryptionFailed);
    }
    Ok(db[separator + 1..].to_vec())
}

fn mgf1_xor(output: &mut [u8], seed: &[u8]) {
    let mut counter = 0_u32;
    for chunk in output.chunks_mut(HMAC_SHA1_LEN) {
        let mut hasher = Sha1::new();
        hasher.update(seed);
        hasher.update(counter.to_be_bytes());
        let digest = hasher.finalize();
        for (value, mask) in chunk.iter_mut().zip(digest) {
            *value ^= mask;
        }
        counter = counter.wrapping_add(1);
    }
}

fn hmac_sha1(key: &[u8], random: &[u8], plaintext: &[u8]) -> [u8; HMAC_SHA1_LEN] {
    let mut key_block = [0_u8; 64];
    if key.len() > key_block.len() {
        key_block[..HMAC_SHA1_LEN].copy_from_slice(&Sha1::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = [0_u8; 64];
    let mut outer = [0_u8; 64];
    for index in 0..64 {
        inner[index] = key_block[index] ^ 0x36;
        outer[index] = key_block[index] ^ 0x5c;
    }
    let mut inner_hash = Sha1::new();
    inner_hash.update(inner);
    inner_hash.update(random);
    inner_hash.update(plaintext);
    let inner_digest = inner_hash.finalize();
    let mut outer_hash = Sha1::new();
    outer_hash.update(outer);
    outer_hash.update(inner_digest);
    outer_hash.finalize().into()
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |difference, (left, right)| {
                difference | (left ^ right)
            })
            == 0
}

fn fill_random(output: &mut [u8]) -> Result<(), Steam3ChannelError> {
    getrandom::fill(output).map_err(|_| Steam3ChannelError::RandomnessFailed)
}

fn crc32(input: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in input {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 0 {
                crc >> 1
            } else {
                (crc >> 1) ^ 0xedb8_8320
            };
        }
    }
    !crc
}

fn map_tcp_error(error: super::AsyncTcpChannelError) -> Steam3ChannelError {
    match error {
        super::AsyncTcpChannelError::Io(error) => Steam3ChannelError::Io(error),
        super::AsyncTcpChannelError::ConnectTimeout => Steam3ChannelError::ConnectTimeout,
        super::AsyncTcpChannelError::ReadTimeout => Steam3ChannelError::ReadTimeout,
        super::AsyncTcpChannelError::WriteTimeout => Steam3ChannelError::WriteTimeout,
        super::AsyncTcpChannelError::InvalidConfiguration => {
            Steam3ChannelError::InvalidConfiguration
        }
        _ => Steam3ChannelError::InvalidConfiguration,
    }
}

fn wire_payload_limit(max_payload_bytes: u32) -> Result<u64, Steam3ChannelError> {
    u64::from(max_payload_bytes)
        .checked_add(ENCRYPTED_PAYLOAD_OVERHEAD)
        .ok_or(Steam3ChannelError::InvalidConfiguration)
}

fn decode_outer_envelope(
    input: &[u8],
    max_payload_bytes: u32,
) -> Result<&[u8], Steam3ChannelError> {
    super::decode_tcp_envelope(
        input,
        super::TcpEnvelopeLimits {
            max_payload_bytes: u64::from(max_payload_bytes),
            max_buffered_bytes: u64::from(max_payload_bytes)
                .checked_add(8)
                .ok_or(Steam3ChannelError::InvalidConfiguration)?,
        },
    )
    .map_err(|_| Steam3ChannelError::InvalidEnvelope)
}

fn encode_outer_envelope(
    payload: &[u8],
    max_payload_bytes: u64,
) -> Result<Vec<u8>, Steam3ChannelError> {
    super::encode_tcp_envelope(
        payload,
        super::TcpEnvelopeLimits {
            max_payload_bytes,
            max_buffered_bytes: max_payload_bytes
                .checked_add(8)
                .ok_or(Steam3ChannelError::InvalidConfiguration)?,
        },
    )
    .map_err(|_| Steam3ChannelError::InvalidEnvelope)
}

// Public-universe Steam3 key observed at the pinned SteamKit2 reference commit used for protocol
// behavior comparison. This is public key material, not an account credential or session secret.
const fn public_universe_key_der() -> &'static [u8] {
    &[
        0x30, 0x81, 0x9d, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01,
        0x01, 0x05, 0x00, 0x03, 0x81, 0x8b, 0x00, 0x30, 0x81, 0x87, 0x02, 0x81, 0x81, 0x00, 0xdf,
        0xec, 0x1a, 0xd6, 0x2c, 0x10, 0x66, 0x2c, 0x17, 0x35, 0x3a, 0x14, 0xb0, 0x7c, 0x59, 0x11,
        0x7f, 0x9d, 0xd3, 0xd8, 0x2b, 0x7a, 0xe3, 0xe0, 0x15, 0xcd, 0x19, 0x1e, 0x46, 0xe8, 0x7b,
        0x87, 0x74, 0xa2, 0x18, 0x46, 0x31, 0xa9, 0x03, 0x14, 0x79, 0x82, 0x8e, 0xe9, 0x45, 0xa2,
        0x49, 0x12, 0xa9, 0x23, 0x68, 0x73, 0x89, 0xcf, 0x69, 0xa1, 0xb1, 0x61, 0x46, 0xbd, 0xc1,
        0xbe, 0xbf, 0xd6, 0x01, 0x1b, 0xd8, 0x81, 0xd4, 0xdc, 0x90, 0xfb, 0xfe, 0x4f, 0x52, 0x73,
        0x66, 0xcb, 0x95, 0x70, 0xd7, 0xc5, 0x8e, 0xba, 0x1c, 0x7a, 0x33, 0x75, 0xa1, 0x62, 0x34,
        0x46, 0xbb, 0x60, 0xb7, 0x80, 0x68, 0xfa, 0x13, 0xa7, 0x7a, 0x8a, 0x37, 0x4b, 0x9e, 0xc6,
        0xf4, 0x5d, 0x5f, 0x3a, 0x99, 0xf9, 0x9e, 0xc4, 0x3a, 0xe9, 0x63, 0xa2, 0xbb, 0x88, 0x19,
        0x28, 0xe0, 0xe7, 0x14, 0xc0, 0x42, 0x89, 0x02, 0x01, 0x11,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::RsaPrivateKey;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn envelope(payload: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        output.extend_from_slice(&(u32::try_from(payload.len()).unwrap()).to_le_bytes());
        output.extend_from_slice(&CM_TCP_MAGIC.to_le_bytes());
        output.extend_from_slice(payload);
        output
    }

    fn request(challenge: &[u8]) -> Vec<u8> {
        let mut output = vec![0_u8; BASIC_HEADER_LEN];
        output[..4].copy_from_slice(&CHANNEL_ENCRYPT_REQUEST.to_le_bytes());
        output.extend_from_slice(&CHANNEL_ENCRYPT_PROTOCOL_VERSION.to_le_bytes());
        output.extend_from_slice(&(Steam3Universe::Public as i32).to_le_bytes());
        output.extend_from_slice(challenge);
        output
    }

    fn result(value: i32) -> Vec<u8> {
        let mut output = vec![0_u8; BASIC_HEADER_LEN];
        output[..4].copy_from_slice(&CHANNEL_ENCRYPT_RESULT.to_le_bytes());
        output.extend_from_slice(&value.to_le_bytes());
        output
    }

    #[test]
    fn crc_and_oaep_mask_are_bounded_and_deterministic_for_empty_mask() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let mut output = [0_u8; 20];
        mgf1_xor(&mut output, b"seed");
        assert_ne!(output, [0_u8; 20]);
    }

    #[test]
    fn session_cipher_round_trips_and_rejects_corruption() {
        let mut cipher = SessionCipher::new([7_u8; SESSION_KEY_LEN]);
        let encrypted = cipher.encrypt(b"synthetic cm payload").unwrap();
        assert_ne!(encrypted, b"synthetic cm payload");
        assert_eq!(cipher.decrypt(&encrypted).unwrap(), b"synthetic cm payload");
        let mut corrupted = encrypted;
        let last = corrupted.len() - 1;
        corrupted[last] ^= 1;
        assert!(matches!(
            cipher.decrypt(&corrupted),
            Err(Steam3ChannelError::InvalidPadding | Steam3ChannelError::HmacMismatch)
        ));
    }

    #[test]
    fn handshake_response_uses_rsa_key_size_and_crc() {
        let mut rng = rand::rng();
        let private = RsaPrivateKey::new(&mut rng, 1024).unwrap();
        let public = rsa::RsaPublicKey::from(&private);
        let session = [4_u8; SESSION_KEY_LEN];
        let challenge = [5_u8; CHANNEL_ENCRYPT_MIN_CHALLENGE];
        let mut plaintext = Vec::new();
        plaintext.extend_from_slice(&session);
        plaintext.extend_from_slice(&challenge);
        let encoded = oaep_sha1_encode(&plaintext, public.size()).unwrap();
        let encoded_uint = BoxedUint::from_be_slice(&encoded, 1024).unwrap();
        let encrypted = rsa::hazmat::rsa_encrypt(&public, &encoded_uint).unwrap();
        let encrypted = encrypted.to_be_bytes();
        let response = encode_encrypt_response(&encrypted).unwrap();
        assert_eq!(
            response.len(),
            BASIC_HEADER_LEN + 16 + CHANNEL_ENCRYPT_KEY_SIZE
        );
        assert_eq!(
            u32::from_le_bytes(response[156..160].try_into().unwrap()),
            crc32(&encrypted)
        );
    }

    #[tokio::test]
    async fn encrypted_channel_completes_fragmented_handshake_and_payload_round_trip() {
        let mut rng = rand::rng();
        let private = RsaPrivateKey::new(&mut rng, 1024).unwrap();
        let public = rsa::RsaPublicKey::from(&private);
        use rsa::pkcs8::EncodePublicKey;
        let public_der = public.to_public_key_der().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let challenge = [9_u8; CHANNEL_ENCRYPT_MIN_CHALLENGE];
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = envelope(&request(&challenge));
            stream.write_all(&request[..5]).await.unwrap();
            stream.write_all(&request[5..]).await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            assert_eq!(
                u32::from_le_bytes(prefix[4..].try_into().unwrap()),
                CM_TCP_MAGIC
            );
            let length = u32::from_le_bytes(prefix[..4].try_into().unwrap()) as usize;
            let mut response = vec![0_u8; length];
            stream.read_exact(&mut response).await.unwrap();
            assert_eq!(
                u32::from_le_bytes(response[..4].try_into().unwrap()),
                CHANNEL_ENCRYPT_RESPONSE
            );
            let encrypted = &response[28..156];
            assert_eq!(
                u32::from_le_bytes(response[156..160].try_into().unwrap()),
                crc32(encrypted)
            );
            assert_eq!(
                u32::from_le_bytes(response[160..164].try_into().unwrap()),
                0
            );
            let encrypted_uint = BoxedUint::from_be_slice(encrypted, 1024).unwrap();
            let encoded = {
                let mut decrypt_rng = rand::rng();
                rsa::hazmat::rsa_decrypt(Some(&mut decrypt_rng), &private, &encrypted_uint)
                    .unwrap()
                    .to_be_bytes()
            };
            let handshake = oaep_sha1_decode(&encoded).unwrap();
            assert_eq!(&handshake[SESSION_KEY_LEN..], challenge.as_slice());
            let mut session_key = [0_u8; SESSION_KEY_LEN];
            session_key.copy_from_slice(&handshake[..SESSION_KEY_LEN]);
            let result = envelope(&result(1));
            stream.write_all(&result[..3]).await.unwrap();
            stream.write_all(&result[3..]).await.unwrap();
            let mut prefix = [0_u8; 8];
            stream.read_exact(&mut prefix).await.unwrap();
            let length = u32::from_le_bytes(prefix[..4].try_into().unwrap()) as usize;
            let mut encrypted_payload = vec![0_u8; length];
            stream.read_exact(&mut encrypted_payload).await.unwrap();
            assert_eq!(length, 32);
            let mut cipher = SessionCipher::new(session_key);
            assert_eq!(
                cipher.decrypt(&encrypted_payload).unwrap(),
                b"client payload"
            );
            let reply = cipher.encrypt(b"server payload").unwrap();
            let reply = envelope(&reply);
            stream.write_all(&reply).await.unwrap();
        });
        let endpoint =
            CmEndpoint::new(address.ip().to_string(), address.port(), CmTransport::Tcp).unwrap();
        let mut channel = AsyncSteam3TcpChannel::new(Steam3ChannelConfig {
            tcp: AsyncTcpChannelConfig::default(),
            handshake_timeout: Duration::from_secs(2),
            max_payload_bytes: 1024,
            universe: Steam3Universe::Public,
            public_key_der: public_der.as_bytes().to_vec(),
        })
        .unwrap();
        channel.connect(&endpoint).await.unwrap();
        assert!(channel.is_connected());
        let outbound = envelope(b"client payload");
        channel.send(&outbound).await.unwrap();
        let mut inbound = vec![0_u8; 128];
        let count = channel.receive(&mut inbound).await.unwrap();
        assert_eq!(
            super::super::decode_tcp_envelope(
                &inbound[..count],
                super::super::TcpEnvelopeLimits::default()
            )
            .unwrap(),
            b"server payload"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn channel_read_timeout_reports_partial_envelope_bytes_and_stage() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(&[1, 2, 3]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let stream = TcpStream::connect(address).await.unwrap();
        let mut channel = AsyncSteam3TcpChannel::new(Steam3ChannelConfig {
            tcp: AsyncTcpChannelConfig {
                read_timeout: Duration::from_millis(25),
                ..AsyncTcpChannelConfig::default()
            },
            handshake_timeout: Duration::from_secs(1),
            max_payload_bytes: 1024,
            universe: Steam3Universe::Public,
            public_key_der: public_universe_key_der().to_vec(),
        })
        .unwrap();
        channel.stream = Some(stream);

        assert!(matches!(
            channel.read_envelope().await,
            Err(Steam3ChannelError::ReadTimeoutAt {
                stage: "prefix",
                bytes_received: 3,
            })
        ));
        assert_eq!(channel.byte_counters().unwrap().bytes_received, 3);
        server.await.unwrap();
    }
}
