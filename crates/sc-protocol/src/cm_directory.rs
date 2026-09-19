use super::{
    CmDiscovery, CmEndpoint, CmTransport, DiscoveryCandidate, DiscoveryError,
    MAX_DISCOVERY_CANDIDATES,
};
use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

pub const CM_DIRECTORY_HOST: &str = "api.steampowered.com";
pub const CM_DIRECTORY_PATH: &str = "/ISteamDirectory/GetCMList/v1/";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CmDirectoryLimits {
    pub max_body_bytes: u32,
    pub max_string_bytes: u32,
    pub max_json_depth: u32,
    pub max_candidates: u32,
}

impl Default for CmDirectoryLimits {
    fn default() -> Self {
        Self {
            max_body_bytes: 256 * 1024,
            max_string_bytes: 512,
            max_json_depth: 16,
            max_candidates: MAX_DISCOVERY_CANDIDATES as u32,
        }
    }
}

impl CmDirectoryLimits {
    fn validate(self) -> Result<Self, CmDirectoryError> {
        if self.max_body_bytes == 0
            || self.max_string_bytes == 0
            || self.max_json_depth == 0
            || self.max_candidates == 0
            || usize::try_from(self.max_candidates).unwrap_or(usize::MAX) > MAX_DISCOVERY_CANDIDATES
        {
            return Err(CmDirectoryError::InvalidLimits);
        }
        Ok(self)
    }
}

/// A credential-free request description for the public CM directory endpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CmDirectoryRequest {
    cell_id: u32,
    path_and_query: String,
}

impl CmDirectoryRequest {
    pub fn new(cell_id: u32) -> Self {
        Self {
            cell_id,
            path_and_query: format!("{CM_DIRECTORY_PATH}?cellid={cell_id}"),
        }
    }

    pub const fn host(&self) -> &'static str {
        CM_DIRECTORY_HOST
    }

    pub const fn cell_id(&self) -> u32 {
        self.cell_id
    }

    pub fn path_and_query(&self) -> &str {
        &self.path_and_query
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CmDirectoryResponse {
    tcp: Vec<DiscoveryCandidate>,
    websocket: Vec<DiscoveryCandidate>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CmDirectoryRefreshPolicy {
    pub success_ttl: Duration,
    pub initial_retry_delay: Duration,
    pub max_retry_delay: Duration,
}

impl Default for CmDirectoryRefreshPolicy {
    fn default() -> Self {
        Self {
            success_ttl: Duration::from_secs(300),
            initial_retry_delay: Duration::from_secs(1),
            max_retry_delay: Duration::from_secs(60),
        }
    }
}

impl CmDirectoryRefreshPolicy {
    fn validate(self) -> Result<Self, CmDirectoryError> {
        if self.success_ttl.is_zero()
            || self.initial_retry_delay.is_zero()
            || self.max_retry_delay < self.initial_retry_delay
        {
            return Err(CmDirectoryError::InvalidRefreshPolicy);
        }
        Ok(self)
    }
}

/// Monotonic refresh state. Callers provide elapsed time, never wall-clock timestamps.
#[derive(Clone, Debug)]
pub struct CmDirectoryCache {
    policy: CmDirectoryRefreshPolicy,
    response: Option<CmDirectoryResponse>,
    refresh_after: Option<Duration>,
    retry_after: Option<Duration>,
    consecutive_failures: u32,
}

impl CmDirectoryCache {
    pub fn new(policy: CmDirectoryRefreshPolicy) -> Result<Self, CmDirectoryError> {
        Ok(Self {
            policy: policy.validate()?,
            response: None,
            refresh_after: None,
            retry_after: None,
            consecutive_failures: 0,
        })
    }

    pub fn cached(&self, now: Duration) -> Option<&CmDirectoryResponse> {
        self.response
            .as_ref()
            .filter(|_| self.refresh_after.is_some_and(|deadline| now < deadline))
    }

    pub fn may_refresh(&self, now: Duration) -> bool {
        let cache_expired = self.refresh_after.is_none_or(|deadline| now >= deadline);
        cache_expired && self.retry_after.is_none_or(|deadline| now >= deadline)
    }

    pub const fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    pub fn record_success(
        &mut self,
        response: CmDirectoryResponse,
        now: Duration,
    ) -> Result<(), CmDirectoryError> {
        self.refresh_after = Some(
            now.checked_add(self.policy.success_ttl)
                .ok_or(CmDirectoryError::TimeOverflow)?,
        );
        self.retry_after = None;
        self.consecutive_failures = 0;
        self.response = Some(response);
        Ok(())
    }

    pub fn record_failure(&mut self, now: Duration) -> Result<Duration, CmDirectoryError> {
        self.consecutive_failures = self
            .consecutive_failures
            .checked_add(1)
            .ok_or(CmDirectoryError::FailureCountOverflow)?;
        let shift = self.consecutive_failures.saturating_sub(1).min(31);
        let multiplier = 1_u32 << shift;
        let delay = self
            .policy
            .initial_retry_delay
            .checked_mul(multiplier)
            .unwrap_or(self.policy.max_retry_delay)
            .min(self.policy.max_retry_delay);
        self.retry_after = Some(
            now.checked_add(delay)
                .ok_or(CmDirectoryError::TimeOverflow)?,
        );
        Ok(delay)
    }

    pub fn invalidate(&mut self) {
        self.response = None;
        self.refresh_after = None;
        self.retry_after = None;
        self.consecutive_failures = 0;
    }
}

impl CmDirectoryResponse {
    pub fn candidates(&self, transport: CmTransport) -> &[DiscoveryCandidate] {
        match transport {
            CmTransport::Tcp => &self.tcp,
            CmTransport::WebSocket => &self.websocket,
        }
    }

    pub fn into_discovery(
        self,
        transport: CmTransport,
        exclusion_threshold: u32,
    ) -> Result<CmDiscovery, DiscoveryError> {
        let candidates = match transport {
            CmTransport::Tcp => self.tcp,
            CmTransport::WebSocket => self.websocket,
        };
        CmDiscovery::new(candidates, exclusion_threshold)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CmDirectoryError {
    InvalidLimits,
    InvalidRefreshPolicy,
    BodyTooLarge { actual: u64, limit: u64 },
    InvalidJson,
    JsonDepthExceeded { limit: u64 },
    StringTooLarge { limit: u64 },
    MissingResponse,
    MissingResult,
    ResultRejected { result: i64 },
    MissingCandidateLists,
    TooManyCandidates { limit: u64 },
    InvalidEndpoint,
    FailureCountOverflow,
    TimeOverflow,
}

impl fmt::Display for CmDirectoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("CM directory limits are invalid"),
            Self::InvalidRefreshPolicy => {
                formatter.write_str("CM directory refresh policy is invalid")
            }
            Self::BodyTooLarge { actual, limit } => {
                write!(
                    formatter,
                    "CM directory body is {actual} bytes, limit is {limit}"
                )
            }
            Self::InvalidJson => formatter.write_str("CM directory response JSON is invalid"),
            Self::JsonDepthExceeded { limit } => {
                write!(formatter, "CM directory JSON depth exceeds limit {limit}")
            }
            Self::StringTooLarge { limit } => {
                write!(formatter, "CM directory string exceeds limit {limit}")
            }
            Self::MissingResponse => formatter.write_str("CM directory response object is missing"),
            Self::MissingResult => formatter.write_str("CM directory result is missing"),
            Self::ResultRejected { result } => {
                write!(
                    formatter,
                    "CM directory rejected the request with result {result}"
                )
            }
            Self::MissingCandidateLists => {
                formatter.write_str("CM directory candidate lists are missing")
            }
            Self::TooManyCandidates { limit } => {
                write!(
                    formatter,
                    "CM directory candidate count exceeds limit {limit}"
                )
            }
            Self::InvalidEndpoint => formatter.write_str("CM directory endpoint is invalid"),
            Self::FailureCountOverflow => {
                formatter.write_str("CM directory failure count overflowed")
            }
            Self::TimeOverflow => formatter.write_str("CM directory refresh deadline overflowed"),
        }
    }
}

impl std::error::Error for CmDirectoryError {}

/// Parses one bounded `GetCMList` JSON body without retaining the original response.
pub fn parse_cm_directory_response(
    body: &[u8],
    limits: CmDirectoryLimits,
) -> Result<CmDirectoryResponse, CmDirectoryError> {
    let limits = limits.validate()?;
    let body_len = u64::try_from(body.len()).unwrap_or(u64::MAX);
    if body_len > u64::from(limits.max_body_bytes) {
        return Err(CmDirectoryError::BodyTooLarge {
            actual: body_len,
            limit: u64::from(limits.max_body_bytes),
        });
    }
    let mut parser = JsonParser::new(body, limits);
    let response = parser.parse_root()?;
    parser.whitespace();
    if parser.position != body.len() {
        return Err(CmDirectoryError::InvalidJson);
    }
    response.ok_or(CmDirectoryError::MissingResponse)
}

struct JsonParser<'a> {
    input: &'a [u8],
    position: usize,
    limits: CmDirectoryLimits,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a [u8], limits: CmDirectoryLimits) -> Self {
        Self {
            input,
            position: 0,
            limits,
        }
    }

    fn parse_root(&mut self) -> Result<Option<CmDirectoryResponse>, CmDirectoryError> {
        self.expect(b'{')?;
        let mut response = None;
        self.whitespace();
        if self.consume(b'}') {
            return Ok(None);
        }
        loop {
            let key = self.string()?;
            self.expect(b':')?;
            if key == "response" {
                if response.is_some() {
                    return Err(CmDirectoryError::InvalidJson);
                }
                response = Some(self.parse_response()?);
            } else {
                self.skip_value(1)?;
            }
            if self.consume(b'}') {
                return Ok(response);
            }
            self.expect(b',')?;
        }
    }

    fn parse_response(&mut self) -> Result<CmDirectoryResponse, CmDirectoryError> {
        self.expect(b'{')?;
        let mut result = None;
        let mut saw_tcp = false;
        let mut saw_websocket = false;
        let mut tcp = Vec::new();
        let mut websocket = Vec::new();
        self.whitespace();
        if self.consume(b'}') {
            return Err(CmDirectoryError::MissingResult);
        }
        loop {
            let key = self.string()?;
            self.expect(b':')?;
            match key.as_str() {
                "result" => {
                    if result.is_some() {
                        return Err(CmDirectoryError::InvalidJson);
                    }
                    result = Some(self.integer()?);
                }
                "serverlist" => {
                    if saw_tcp {
                        return Err(CmDirectoryError::InvalidJson);
                    }
                    saw_tcp = true;
                    tcp = self.endpoint_array(CmTransport::Tcp)?;
                }
                "serverlist_websockets" => {
                    if saw_websocket {
                        return Err(CmDirectoryError::InvalidJson);
                    }
                    saw_websocket = true;
                    websocket = self.endpoint_array(CmTransport::WebSocket)?;
                }
                _ => self.skip_value(2)?,
            }
            if self.consume(b'}') {
                break;
            }
            self.expect(b',')?;
        }
        let result = result.ok_or(CmDirectoryError::MissingResult)?;
        if result != 1 {
            return Err(CmDirectoryError::ResultRejected { result });
        }
        if !saw_tcp && !saw_websocket {
            return Err(CmDirectoryError::MissingCandidateLists);
        }
        Ok(CmDirectoryResponse { tcp, websocket })
    }

    fn endpoint_array(
        &mut self,
        transport: CmTransport,
    ) -> Result<Vec<DiscoveryCandidate>, CmDirectoryError> {
        self.expect(b'[')?;
        let mut candidates = Vec::new();
        let mut seen = BTreeSet::new();
        self.whitespace();
        if self.consume(b']') {
            return Ok(candidates);
        }
        loop {
            let address = self.string()?;
            let endpoint = parse_endpoint(&address, transport)?;
            if seen.insert(endpoint.key()) {
                if candidates.len()
                    >= usize::try_from(self.limits.max_candidates).unwrap_or(usize::MAX)
                {
                    return Err(CmDirectoryError::TooManyCandidates {
                        limit: u64::from(self.limits.max_candidates),
                    });
                }
                let rank = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
                candidates.push(DiscoveryCandidate::new(endpoint, rank));
            }
            if self.consume(b']') {
                return Ok(candidates);
            }
            self.expect(b',')?;
        }
    }

    fn string(&mut self) -> Result<String, CmDirectoryError> {
        self.whitespace();
        if !self.consume_raw(b'"') {
            return Err(CmDirectoryError::InvalidJson);
        }
        let mut output = String::new();
        loop {
            let byte = self.next().ok_or(CmDirectoryError::InvalidJson)?;
            match byte {
                b'"' => return Ok(output),
                b'\\' => {
                    let escaped = self.next().ok_or(CmDirectoryError::InvalidJson)?;
                    let character = match escaped {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{0008}',
                        b'f' => '\u{000c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.unicode_escape()?,
                        _ => return Err(CmDirectoryError::InvalidJson),
                    };
                    self.push_character(&mut output, character)?;
                }
                0x00..=0x1f => return Err(CmDirectoryError::InvalidJson),
                0x80..=0xff => {
                    let start = self.position - 1;
                    let remaining = std::str::from_utf8(&self.input[start..])
                        .map_err(|_| CmDirectoryError::InvalidJson)?;
                    let character = remaining
                        .chars()
                        .next()
                        .ok_or(CmDirectoryError::InvalidJson)?;
                    self.position = start
                        .checked_add(character.len_utf8())
                        .ok_or(CmDirectoryError::InvalidJson)?;
                    self.push_character(&mut output, character)?;
                }
                _ => self.push_character(&mut output, char::from(byte))?,
            }
        }
    }

    fn push_character(&self, output: &mut String, character: char) -> Result<(), CmDirectoryError> {
        let requested = output.len().saturating_add(character.len_utf8());
        if requested > usize::try_from(self.limits.max_string_bytes).unwrap_or(usize::MAX) {
            return Err(CmDirectoryError::StringTooLarge {
                limit: u64::from(self.limits.max_string_bytes),
            });
        }
        output.push(character);
        Ok(())
    }

    fn unicode_escape(&mut self) -> Result<char, CmDirectoryError> {
        let first = self.hex_quad()?;
        let value = if (0xd800..=0xdbff).contains(&first) {
            if self.next() != Some(b'\\') || self.next() != Some(b'u') {
                return Err(CmDirectoryError::InvalidJson);
            }
            let second = self.hex_quad()?;
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err(CmDirectoryError::InvalidJson);
            }
            0x1_0000 + ((first - 0xd800) << 10) + (second - 0xdc00)
        } else if (0xdc00..=0xdfff).contains(&first) {
            return Err(CmDirectoryError::InvalidJson);
        } else {
            first
        };
        char::from_u32(value).ok_or(CmDirectoryError::InvalidJson)
    }

    fn hex_quad(&mut self) -> Result<u32, CmDirectoryError> {
        let mut value = 0_u32;
        for _ in 0..4 {
            let digit = self.next().ok_or(CmDirectoryError::InvalidJson)?;
            value = value
                .checked_mul(16)
                .and_then(|value| value.checked_add(hex_digit(digit)?))
                .ok_or(CmDirectoryError::InvalidJson)?;
        }
        Ok(value)
    }

    fn integer(&mut self) -> Result<i64, CmDirectoryError> {
        self.whitespace();
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        let digits = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.position += 1;
        }
        if self.position == digits {
            return Err(CmDirectoryError::InvalidJson);
        }
        std::str::from_utf8(&self.input[start..self.position])
            .ok()
            .and_then(|value| value.parse().ok())
            .ok_or(CmDirectoryError::InvalidJson)
    }

    fn skip_value(&mut self, depth: u32) -> Result<(), CmDirectoryError> {
        if depth > self.limits.max_json_depth {
            return Err(CmDirectoryError::JsonDepthExceeded {
                limit: u64::from(self.limits.max_json_depth),
            });
        }
        self.whitespace();
        match self.peek().ok_or(CmDirectoryError::InvalidJson)? {
            b'"' => self.string().map(|_| ()),
            b'{' => self.skip_container(b'{', b'}', depth),
            b'[' => self.skip_container(b'[', b']', depth),
            b't' => self.literal(b"true"),
            b'f' => self.literal(b"false"),
            b'n' => self.literal(b"null"),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(CmDirectoryError::InvalidJson),
        }
    }

    fn skip_container(&mut self, open: u8, close: u8, depth: u32) -> Result<(), CmDirectoryError> {
        self.expect(open)?;
        self.whitespace();
        if self.consume(close) {
            return Ok(());
        }
        loop {
            if open == b'{' {
                self.string()?;
                self.expect(b':')?;
            }
            self.skip_value(depth + 1)?;
            if self.consume(close) {
                return Ok(());
            }
            self.expect(b',')?;
        }
    }

    fn number(&mut self) -> Result<(), CmDirectoryError> {
        self.whitespace();
        if self.consume_raw(b'-') && self.peek().is_none() {
            return Err(CmDirectoryError::InvalidJson);
        }
        match self.peek() {
            Some(b'0') => {
                self.position += 1;
                if self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    return Err(CmDirectoryError::InvalidJson);
                }
            }
            Some(b'1'..=b'9') => {
                while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    self.position += 1;
                }
            }
            _ => return Err(CmDirectoryError::InvalidJson),
        }
        if self.consume_raw(b'.') {
            let start = self.position;
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.position += 1;
            }
            if self.position == start {
                return Err(CmDirectoryError::InvalidJson);
            }
        }
        if self.peek().is_some_and(|byte| matches!(byte, b'e' | b'E')) {
            self.position += 1;
            if self.peek().is_some_and(|byte| matches!(byte, b'+' | b'-')) {
                self.position += 1;
            }
            let start = self.position;
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.position += 1;
            }
            if self.position == start {
                return Err(CmDirectoryError::InvalidJson);
            }
        }
        Ok(())
    }

    fn literal(&mut self, expected: &[u8]) -> Result<(), CmDirectoryError> {
        if self
            .input
            .get(self.position..self.position + expected.len())
            == Some(expected)
        {
            self.position += expected.len();
            Ok(())
        } else {
            Err(CmDirectoryError::InvalidJson)
        }
    }

    fn expect(&mut self, expected: u8) -> Result<(), CmDirectoryError> {
        self.whitespace();
        if self.consume_raw(expected) {
            Ok(())
        } else {
            Err(CmDirectoryError::InvalidJson)
        }
    }

    fn consume(&mut self, expected: u8) -> bool {
        self.whitespace();
        self.consume_raw(expected)
    }

    fn consume_raw(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn whitespace(&mut self) {
        while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.position).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.position += 1;
        Some(byte)
    }
}

fn hex_digit(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some(u32::from(byte - b'0')),
        b'a'..=b'f' => Some(u32::from(byte - b'a' + 10)),
        b'A'..=b'F' => Some(u32::from(byte - b'A' + 10)),
        _ => None,
    }
}

fn parse_endpoint(address: &str, transport: CmTransport) -> Result<CmEndpoint, CmDirectoryError> {
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, port) = rest
            .split_once("]:")
            .ok_or(CmDirectoryError::InvalidEndpoint)?;
        (host, port)
    } else {
        address
            .rsplit_once(':')
            .ok_or(CmDirectoryError::InvalidEndpoint)?
    };
    if host.is_empty() || port.is_empty() || (!address.starts_with('[') && host.contains(':')) {
        return Err(CmDirectoryError::InvalidEndpoint);
    }
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(CmDirectoryError::InvalidEndpoint)?;
    CmEndpoint::new(host, port, transport).map_err(|_| CmDirectoryError::InvalidEndpoint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_is_fixed_https_directory_shape() {
        let request = CmDirectoryRequest::new(42);
        assert_eq!(request.host(), "api.steampowered.com");
        assert_eq!(
            request.path_and_query(),
            "/ISteamDirectory/GetCMList/v1/?cellid=42"
        );
        assert_eq!(request.cell_id(), 42);
    }

    #[test]
    fn parses_deduplicates_and_separates_directory_candidates() {
        let body = br#"{"response":{"serverlist":["127.0.0.1:27017","127.0.0.1:27017"],"serverlist_websockets":["cm.example:27024","cm2.example:27025"],"result":1,"message":""},"ignored":{"nested":[true,null,1.25]}}"#;
        let response = parse_cm_directory_response(body, CmDirectoryLimits::default()).unwrap();
        assert_eq!(response.candidates(CmTransport::Tcp).len(), 1);
        assert_eq!(response.candidates(CmTransport::WebSocket).len(), 2);
        assert_eq!(
            response.candidates(CmTransport::Tcp)[0]
                .endpoint()
                .address(),
            "127.0.0.1:27017"
        );
        assert_eq!(response.candidates(CmTransport::WebSocket)[1].rank(), 1);
        assert!(response
            .into_discovery(CmTransport::WebSocket, 2)
            .unwrap()
            .next()
            .is_some());
    }

    #[test]
    fn accepts_bracketed_ipv6_and_rejects_ambiguous_addresses() {
        let body = br#"{"response":{"serverlist":["[::1]:27017"],"result":1}}"#;
        let response = parse_cm_directory_response(body, CmDirectoryLimits::default()).unwrap();
        assert_eq!(
            response.candidates(CmTransport::Tcp)[0]
                .endpoint()
                .address(),
            "[::1]:27017"
        );
        let invalid = br#"{"response":{"serverlist":["::1:27017"],"result":1}}"#;
        assert_eq!(
            parse_cm_directory_response(invalid, CmDirectoryLimits::default()),
            Err(CmDirectoryError::InvalidEndpoint)
        );
    }

    #[test]
    fn rejects_failure_missing_fields_limits_and_trailing_json() {
        let limits = CmDirectoryLimits {
            max_body_bytes: 64,
            max_string_bytes: 8,
            max_json_depth: 2,
            max_candidates: 1,
        };
        assert!(matches!(
            parse_cm_directory_response(&[b'x'; 65], limits),
            Err(CmDirectoryError::BodyTooLarge { .. })
        ));
        assert_eq!(
            parse_cm_directory_response(br#"{"response":{"result":2}}"#, limits),
            Err(CmDirectoryError::ResultRejected { result: 2 })
        );
        assert_eq!(
            parse_cm_directory_response(br#"{"response":{"result":1}}"#, limits),
            Err(CmDirectoryError::MissingCandidateLists)
        );
        assert_eq!(
            parse_cm_directory_response(
                br#"{"response":{"serverlist":[],"result":1}}{}"#,
                CmDirectoryLimits::default(),
            ),
            Err(CmDirectoryError::InvalidJson)
        );
    }

    #[test]
    fn candidate_bound_counts_unique_entries() {
        let limits = CmDirectoryLimits {
            max_candidates: 1,
            ..CmDirectoryLimits::default()
        };
        let body = br#"{"response":{"serverlist_websockets":["a.example:1","a.example:1","b.example:2"],"result":1}}"#;
        assert_eq!(
            parse_cm_directory_response(body, limits),
            Err(CmDirectoryError::TooManyCandidates { limit: 1 })
        );
    }

    #[test]
    fn string_limit_is_checked_before_the_closing_quote() {
        let limits = CmDirectoryLimits {
            max_string_bytes: 7,
            ..CmDirectoryLimits::default()
        };
        assert_eq!(
            parse_cm_directory_response(br#"{"response":{"result":1}}"#, limits),
            Err(CmDirectoryError::StringTooLarge { limit: 7 })
        );
    }

    #[test]
    fn refresh_cache_uses_ttl_and_bounded_exponential_retry() {
        let policy = CmDirectoryRefreshPolicy {
            success_ttl: Duration::from_secs(10),
            initial_retry_delay: Duration::from_secs(2),
            max_retry_delay: Duration::from_secs(5),
        };
        let mut cache = CmDirectoryCache::new(policy).unwrap();
        let response = parse_cm_directory_response(
            br#"{"response":{"serverlist":["cm.example:27017"],"result":1}}"#,
            CmDirectoryLimits::default(),
        )
        .unwrap();
        cache
            .record_success(response, Duration::from_secs(100))
            .unwrap();
        assert!(cache.cached(Duration::from_secs(109)).is_some());
        assert!(!cache.may_refresh(Duration::from_secs(109)));
        assert!(cache.cached(Duration::from_secs(110)).is_none());
        assert!(cache.may_refresh(Duration::from_secs(110)));

        assert_eq!(
            cache.record_failure(Duration::from_secs(110)).unwrap(),
            Duration::from_secs(2)
        );
        assert!(!cache.may_refresh(Duration::from_secs(111)));
        assert!(cache.may_refresh(Duration::from_secs(112)));
        assert_eq!(
            cache.record_failure(Duration::from_secs(112)).unwrap(),
            Duration::from_secs(4)
        );
        assert_eq!(
            cache.record_failure(Duration::from_secs(116)).unwrap(),
            Duration::from_secs(5)
        );
        assert_eq!(cache.consecutive_failures(), 3);
        cache.invalidate();
        assert_eq!(cache.consecutive_failures(), 0);
        assert!(cache.may_refresh(Duration::ZERO));
    }

    #[test]
    fn refresh_policy_rejects_zero_and_inverted_delays() {
        assert!(matches!(
            CmDirectoryCache::new(CmDirectoryRefreshPolicy {
                success_ttl: Duration::ZERO,
                ..CmDirectoryRefreshPolicy::default()
            }),
            Err(CmDirectoryError::InvalidRefreshPolicy)
        ));
        assert!(matches!(
            CmDirectoryCache::new(CmDirectoryRefreshPolicy {
                success_ttl: Duration::from_secs(1),
                initial_retry_delay: Duration::from_secs(2),
                max_retry_delay: Duration::from_secs(1),
            }),
            Err(CmDirectoryError::InvalidRefreshPolicy)
        ));
    }

    #[test]
    fn duplicate_result_is_rejected_independent_of_order() {
        for body in [
            br#"{"response":{"serverlist":[],"result":2,"result":1}}"#.as_slice(),
            br#"{"response":{"serverlist":[],"result":1,"result":2}}"#.as_slice(),
        ] {
            assert_eq!(
                parse_cm_directory_response(body, CmDirectoryLimits::default()),
                Err(CmDirectoryError::InvalidJson)
            );
        }
    }
}
