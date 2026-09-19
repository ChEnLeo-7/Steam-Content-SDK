use sha1::{Digest, Sha1};
use std::fmt;

const WEBSOCKET_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const NONCE_BYTES: usize = 16;
const MAX_HOST_BYTES: usize = 253;
const MAX_PATH_BYTES: usize = 2 * 1024;
pub(crate) const MAX_UPGRADE_HEADER_BYTES: u32 = 64 * 1024;

/// Bounds applied while parsing an HTTP/1.1 WebSocket upgrade response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HttpUpgradeLimits {
    pub max_header_bytes: u32,
    pub max_headers: u32,
}

impl Default for HttpUpgradeLimits {
    fn default() -> Self {
        Self {
            max_header_bytes: 16 * 1024,
            max_headers: 64,
        }
    }
}

/// Errors raised while constructing or validating the bounded HTTP upgrade.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HttpUpgradeError {
    InvalidLimits,
    InvalidHost,
    InvalidPath,
    InvalidNonceLength,
    HeaderTooLarge { limit: u64 },
    TooManyHeaders { limit: u64 },
    Incomplete,
    Truncated,
    InvalidStatus,
    InvalidHeader,
    DuplicateCriticalHeader,
    MissingCriticalHeader,
    InvalidAccept,
    AllocationFailed,
}

impl fmt::Display for HttpUpgradeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("HTTP upgrade limits are invalid"),
            Self::InvalidHost => formatter.write_str("HTTP upgrade host is invalid"),
            Self::InvalidPath => formatter.write_str("HTTP upgrade path is invalid"),
            Self::InvalidNonceLength => formatter.write_str("WebSocket nonce must be 16 bytes"),
            Self::HeaderTooLarge { limit } => {
                write!(formatter, "HTTP upgrade headers exceed {limit} bytes")
            }
            Self::TooManyHeaders { limit } => {
                write!(formatter, "HTTP upgrade has more than {limit} headers")
            }
            Self::Incomplete => formatter.write_str("HTTP upgrade response is incomplete"),
            Self::Truncated => formatter.write_str("HTTP upgrade response ended before headers"),
            Self::InvalidStatus => formatter.write_str("HTTP upgrade response status is invalid"),
            Self::InvalidHeader => formatter.write_str("HTTP upgrade response header is invalid"),
            Self::DuplicateCriticalHeader => {
                formatter.write_str("HTTP upgrade response repeats a critical header")
            }
            Self::MissingCriticalHeader => {
                formatter.write_str("HTTP upgrade response omits a critical header")
            }
            Self::InvalidAccept => formatter.write_str("HTTP upgrade accept value is invalid"),
            Self::AllocationFailed => formatter.write_str("HTTP upgrade allocation failed"),
        }
    }
}

impl std::error::Error for HttpUpgradeError {}

/// The bounded request and challenge value for one WebSocket upgrade.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpgradeRequest {
    bytes: Vec<u8>,
    key: String,
    accept: String,
}

impl UpgradeRequest {
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn accept(&self) -> &str {
        &self.accept
    }
}

fn valid_token(value: &[u8]) -> bool {
    !value.is_empty()
        && value.iter().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn encode_base64(input: &[u8]) -> Result<String, HttpUpgradeError> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let groups = input
        .len()
        .checked_add(2)
        .ok_or(HttpUpgradeError::AllocationFailed)?
        / 3;
    let capacity = groups
        .checked_mul(4)
        .ok_or(HttpUpgradeError::AllocationFailed)?;
    let mut output = String::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| HttpUpgradeError::AllocationFailed)?;
    for chunk in input.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        output.push(char::from(TABLE[usize::from(first >> 2)]));
        output.push(char::from(
            TABLE[usize::from((first & 0x03) << 4 | second.unwrap_or(0) >> 4)],
        ));
        output.push(match second {
            Some(value) => {
                char::from(TABLE[usize::from((value & 0x0f) << 2 | third.unwrap_or(0) >> 6)])
            }
            None => '=',
        });
        output.push(match third {
            Some(value) => char::from(TABLE[usize::from(value & 0x3f)]),
            None => '=',
        });
    }
    Ok(output)
}

fn host_header(host: &str, port: u16) -> Result<String, HttpUpgradeError> {
    if host.is_empty()
        || host.len() > MAX_HOST_BYTES
        || host
            .bytes()
            .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0 || byte.is_ascii_whitespace())
    {
        return Err(HttpUpgradeError::InvalidHost);
    }
    if port == 0 {
        return Err(HttpUpgradeError::InvalidHost);
    }
    let display = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Ok(display)
}

/// Computes the RFC 6455 `Sec-WebSocket-Accept` value for a request key.
pub fn compute_websocket_accept(key: &str) -> Result<String, HttpUpgradeError> {
    if key.is_empty() || key.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(HttpUpgradeError::InvalidAccept);
    }
    let mut digest_input = Vec::new();
    digest_input
        .try_reserve_exact(key.len() + WEBSOCKET_GUID.len())
        .map_err(|_| HttpUpgradeError::AllocationFailed)?;
    digest_input.extend_from_slice(key.as_bytes());
    digest_input.extend_from_slice(WEBSOCKET_GUID);
    encode_base64(&Sha1::digest(&digest_input))
}

/// Builds a bounded HTTP/1.1 WebSocket upgrade request for the fixed nonce.
pub fn build_upgrade_request(
    host: &str,
    port: u16,
    path: &str,
    nonce: &[u8],
) -> Result<UpgradeRequest, HttpUpgradeError> {
    if nonce.len() != NONCE_BYTES {
        return Err(HttpUpgradeError::InvalidNonceLength);
    }
    if path.len() > MAX_PATH_BYTES
        || !path.starts_with('/')
        || path
            .bytes()
            .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0 || byte.is_ascii_control())
    {
        return Err(HttpUpgradeError::InvalidPath);
    }
    let host = host_header(host, port)?;
    let key = encode_base64(nonce)?;
    let accept = compute_websocket_accept(&key)?;
    let request_text = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    let bytes = request_text.into_bytes();
    Ok(UpgradeRequest { bytes, key, accept })
}

fn contains_token(value: &str, expected: &str) -> bool {
    value
        .split(',')
        .any(|token| token.trim().eq_ignore_ascii_case(expected))
}

fn header_end(input: &[u8], limits: HttpUpgradeLimits) -> Result<usize, HttpUpgradeError> {
    if limits.max_header_bytes == 0
        || limits.max_header_bytes > MAX_UPGRADE_HEADER_BYTES
        || limits.max_headers == 0
    {
        return Err(HttpUpgradeError::InvalidLimits);
    }
    let limit = usize::try_from(limits.max_header_bytes).unwrap_or(usize::MAX);
    let end = input
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4);
    match end {
        Some(end) => {
            if end > limit {
                Err(HttpUpgradeError::HeaderTooLarge {
                    limit: u64::from(limits.max_header_bytes),
                })
            } else {
                Ok(end)
            }
        }
        None => {
            if input.len() > limit {
                Err(HttpUpgradeError::HeaderTooLarge {
                    limit: u64::from(limits.max_header_bytes),
                })
            } else {
                Err(HttpUpgradeError::Incomplete)
            }
        }
    }
}

/// Validates a server response and returns the number of bytes consumed by its headers.
pub fn parse_upgrade_response(
    input: &[u8],
    expected_accept: &str,
    limits: HttpUpgradeLimits,
) -> Result<usize, HttpUpgradeError> {
    let end = header_end(input, limits)?;
    let header_bytes = &input[..end - 4];
    let text = std::str::from_utf8(header_bytes).map_err(|_| HttpUpgradeError::InvalidHeader)?;
    let mut lines = text.split("\r\n");
    let status = lines.next().ok_or(HttpUpgradeError::InvalidStatus)?;
    let status_bytes = status.as_bytes();
    if status_bytes.len() < 12
        || &status_bytes[..9] != b"HTTP/1.1 "
        || status_bytes[9..12] != *b"101"
        || (status_bytes.len() > 12 && status_bytes[12] != b' ')
    {
        return Err(HttpUpgradeError::InvalidStatus);
    }

    let mut header_count = 0_u32;
    let mut has_upgrade = false;
    let mut has_connection = false;
    let mut accept = None;
    for line in lines {
        if line.is_empty() || line.starts_with([' ', '\t']) {
            return Err(HttpUpgradeError::InvalidHeader);
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(HttpUpgradeError::InvalidHeader)?;
        if !valid_token(name.as_bytes()) {
            return Err(HttpUpgradeError::InvalidHeader);
        }
        let value = value.trim_matches([' ', '\t']);
        if value
            .bytes()
            .any(|byte| byte.is_ascii_control() && byte != b'\t')
        {
            return Err(HttpUpgradeError::InvalidHeader);
        }
        header_count = header_count
            .checked_add(1)
            .ok_or(HttpUpgradeError::TooManyHeaders {
                limit: u64::from(limits.max_headers),
            })?;
        if header_count > limits.max_headers {
            return Err(HttpUpgradeError::TooManyHeaders {
                limit: u64::from(limits.max_headers),
            });
        }
        if name.eq_ignore_ascii_case("upgrade") {
            if has_upgrade || !value.eq_ignore_ascii_case("websocket") {
                return Err(if has_upgrade {
                    HttpUpgradeError::DuplicateCriticalHeader
                } else {
                    HttpUpgradeError::InvalidHeader
                });
            }
            has_upgrade = true;
        } else if name.eq_ignore_ascii_case("connection") {
            if has_connection || !contains_token(value, "upgrade") {
                return Err(if has_connection {
                    HttpUpgradeError::DuplicateCriticalHeader
                } else {
                    HttpUpgradeError::InvalidHeader
                });
            }
            has_connection = true;
        } else if name.eq_ignore_ascii_case("sec-websocket-accept") {
            if accept.is_some() {
                return Err(HttpUpgradeError::DuplicateCriticalHeader);
            }
            accept = Some(value);
        }
    }
    if !has_upgrade || !has_connection || accept.is_none() {
        return Err(HttpUpgradeError::MissingCriticalHeader);
    }
    if accept != Some(expected_accept) {
        return Err(HttpUpgradeError::InvalidAccept);
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: HttpUpgradeLimits = HttpUpgradeLimits {
        max_header_bytes: 1024,
        max_headers: 8,
    };

    fn request() -> UpgradeRequest {
        build_upgrade_request("cm.example", 443, "/cmsocket/", &[0; 16]).unwrap()
    }

    fn response(accept: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn builds_bounded_upgrade_request_and_rfc_accept() {
        let built =
            build_upgrade_request("cm.example", 443, "/cmsocket/", b"1234567890123456").unwrap();
        let text = std::str::from_utf8(built.as_bytes()).unwrap();
        assert!(text.starts_with("GET /cmsocket/ HTTP/1.1\r\nHost: cm.example:443\r\n"));
        assert!(text.contains("Upgrade: websocket\r\n"));
        assert!(text.ends_with("\r\n\r\n"));

        let rfc = build_upgrade_request("cm.example", 443, "/", b"the sample nonce").unwrap();
        assert_eq!(rfc.key(), "dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(rfc.accept(), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn accepts_case_insensitive_upgrade_tokens_and_preserves_tail() {
        let built = request();
        let mut bytes = response(built.accept()).to_vec();
        bytes.extend_from_slice(b"tail");
        assert_eq!(
            parse_upgrade_response(&bytes, built.accept(), LIMITS),
            Ok(bytes.len() - 4)
        );
    }

    #[test]
    fn rejects_invalid_status_headers_and_accept() {
        let built = request();
        for status in ["HTTP/1.0 101", "HTTP/1.1 200", "HTTP/2 101"] {
            let value = format!("{status}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", built.accept());
            assert_eq!(
                parse_upgrade_response(value.as_bytes(), built.accept(), LIMITS),
                Err(HttpUpgradeError::InvalidStatus)
            );
        }
        assert_eq!(
            parse_upgrade_response(&response("wrong"), built.accept(), LIMITS),
            Err(HttpUpgradeError::InvalidAccept)
        );
    }

    #[test]
    fn rejects_missing_duplicate_and_folded_critical_headers() {
        let built = request();
        let missing = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n";
        assert_eq!(
            parse_upgrade_response(missing, built.accept(), LIMITS),
            Err(HttpUpgradeError::MissingCriticalHeader)
        );
        let duplicate = format!(
            "HTTP/1.1 101\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            built.accept()
        );
        assert_eq!(
            parse_upgrade_response(duplicate.as_bytes(), built.accept(), LIMITS),
            Err(HttpUpgradeError::DuplicateCriticalHeader)
        );
        let folded = format!(
            "HTTP/1.1 101\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n Sec-WebSocket-Accept: {}\r\n\r\n",
            built.accept()
        );
        assert_eq!(
            parse_upgrade_response(folded.as_bytes(), built.accept(), LIMITS),
            Err(HttpUpgradeError::InvalidHeader)
        );
    }

    #[test]
    fn bounds_incremental_response_and_rejects_injection() {
        let built = request();
        let bytes = response(built.accept());
        for length in 0..bytes.len() {
            assert_eq!(
                parse_upgrade_response(&bytes[..length], built.accept(), LIMITS),
                Err(HttpUpgradeError::Incomplete)
            );
        }
        let small = HttpUpgradeLimits {
            max_header_bytes: 8,
            ..LIMITS
        };
        assert_eq!(
            parse_upgrade_response(&bytes, built.accept(), small),
            Err(HttpUpgradeError::HeaderTooLarge { limit: 8 })
        );
        assert_eq!(
            build_upgrade_request("cm\r\n.example", 443, "/", &[0; 16]),
            Err(HttpUpgradeError::InvalidHost)
        );
        assert_eq!(
            build_upgrade_request("cm.example", 443, "/bad\r\n", &[0; 16]),
            Err(HttpUpgradeError::InvalidPath)
        );
    }
}
