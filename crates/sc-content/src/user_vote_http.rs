//! Private, opt-in known-ID vote probe; not a general Web API client.
//!
//! Public first-party transport evidence (local inspection of Steam's `aooXw6UC.js`,
//! `N.Send`, `N.CreateWebAPIURL`, `N.SendMsgAndAwaitResponse`): const methods use GET,
//! `access_token` and base64 `input_protobuf_encoded` query parameters. No `format`
//! parameter is added. The binary branch reads `arrayBuffer()` as the response message
//! body, not a CM frame; the JSON branch passes `json()` directly to `SetBodyJSON`,
//! without unwrapping `response`. `DryYyKP3.js::ReadBodyFromBuffer` confirms direct
//! protobuf-body decoding. Use that binary contract rather than guess a JSON envelope.
//! No browser `origin`, impersonated Steam ID, cookies, or guessed auth headers are sent.
//!
//! Trust and the explicit proxy route come from the existing account CM-directory TLS
//! configuration. Its constructor enforces certificate and hostname verification; the
//! caller must supply its existing platform/system trust configuration, never a probe
//! trust override. There is no environment-proxy lookup, redirect, HTTP fallback, retry,
//! arbitrary destination, or account-supplied Steam ID. This narrow collector supports
//! Content-Length framing only, failing closed on transfer/content encoding.

use base64::Engine;
use sc_protocol::{
    AsyncCmChannel, AsyncTlsTcpChannel, AsyncTlsTcpChannelConfig, CmEndpoint, CmTransport,
    ProtoLimits, ProtoMessage, ProtoPublishedFileGetUserVoteSummaryRequest,
    ProtoPublishedFileGetUserVoteSummaryResponse,
};
use sc_session::SecretText;
use std::{fmt, num::NonZeroU64, time::Duration};

use crate::user_vote::{vote_from_summaries, WorkshopUserVote};

const HOST: &str = "api.steampowered.com";
const PATH: &str = "/IPublishedFileService/GetUserVoteSummary/v1/";
const TOTAL_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_HEADERS: usize = 32 * 1024;
const MAX_BODY: usize = 128 * 1024;
const MAX_TOKEN: usize = 16 * 1024;

/// Only bounded stage/status values may leave this secret-bearing module. No source
/// errors, URLs, server reason phrases, response bodies, or header values are retained.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UserVoteHttpError {
    InvalidToken,
    Configuration,
    Timeout,
    Connect,
    Send,
    Receive,
    HeaderTooLarge,
    BodyTooLarge,
    InvalidHttp,
    UnsupportedFraming,
    Redirect(u16),
    RateLimited,
    Status(u16),
    RemoteResult(i32),
    Decode,
    InvalidSummary,
}

impl UserVoteHttpError {
    pub(crate) fn stage(&self) -> &'static str {
        match self {
            Self::InvalidToken => "http-vote-probe: stage=invalid-token",
            Self::Configuration => "http-vote-probe: stage=configuration",
            Self::Timeout => "http-vote-probe: stage=timeout",
            Self::Connect => "http-vote-probe: stage=connect",
            Self::Send => "http-vote-probe: stage=send",
            Self::Receive => "http-vote-probe: stage=receive",
            Self::HeaderTooLarge => "http-vote-probe: stage=header-limit",
            Self::BodyTooLarge => "http-vote-probe: stage=body-limit",
            Self::InvalidHttp => "http-vote-probe: stage=invalid-http",
            Self::UnsupportedFraming => "http-vote-probe: stage=unsupported-framing",
            Self::Redirect(_) => "http-vote-probe: stage=redirect-refused",
            Self::RateLimited => "http-vote-probe: stage=rate-limited",
            Self::Status(_) => "http-vote-probe: stage=http-status",
            Self::RemoteResult(_) => "http-vote-probe: stage=remote-result",
            Self::Decode => "http-vote-probe: stage=decode",
            Self::InvalidSummary => "http-vote-probe: stage=invalid-summary",
        }
    }

    pub(crate) fn status(&self) -> Option<u16> {
        match self {
            Self::Redirect(status) | Self::Status(status) => Some(*status),
            Self::RateLimited => Some(429),
            _ => None,
        }
    }
}

impl fmt::Display for UserVoteHttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "vote HTTPS probe failed: {self:?}")
    }
}

impl std::error::Error for UserVoteHttpError {}

/// Borrow the current account's private access token and existing approved TLS route.
/// The caller owns account-session generation fencing and token acquisition. This
/// function neither refreshes tokens nor retries and never exposes the secret URL.
pub(crate) async fn get_user_vote_summary(
    token: &SecretText,
    item_id: NonZeroU64,
    transport: &AsyncTlsTcpChannelConfig,
) -> Result<WorkshopUserVote, UserVoteHttpError> {
    let mut channel =
        AsyncTlsTcpChannel::new(transport.clone()).map_err(|_| UserVoteHttpError::Configuration)?;
    let result = tokio::time::timeout(TOTAL_TIMEOUT, exchange(&mut channel, token, item_id))
        .await
        .map_err(|_| UserVoteHttpError::Timeout);
    // Also close on timeout, protocol errors and HTTP refusals. No reusable connection
    // or credential-bearing request is handed to any follow-up operation.
    channel.close();
    result?
}

fn limits() -> ProtoLimits {
    ProtoLimits {
        max_message_bytes: MAX_BODY as u64,
        max_repeated_items: 1,
        ..ProtoLimits::default()
    }
}

// The secret query is wrapped for redacted formatting and overwrite-on-drop, including
// cancellation while sending. No request/URL type escapes this module.
fn request(token: &SecretText, item_id: NonZeroU64) -> Result<SecretText, UserVoteHttpError> {
    let token = token.expose_secret();
    if token.is_empty() || token.len() > MAX_TOKEN {
        return Err(UserVoteHttpError::InvalidToken);
    }
    let body = ProtoPublishedFileGetUserVoteSummaryRequest {
        published_file_ids: vec![item_id.get()],
    }
    .encode(limits())
    .map_err(|_| UserVoteHttpError::Decode)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(body);
    let encoded_token = SecretText::new(query_component(token.as_bytes()));
    Ok(SecretText::new(format!(
        "GET {PATH}?access_token={}&input_protobuf_encoded={} HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n",
        encoded_token.expose_secret(),
        query_component(encoded.as_bytes()),
    )))
}

fn query_component(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut result = String::new();
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            result.push(char::from(byte));
        } else {
            result.push('%');
            result.push(char::from(HEX[usize::from(byte >> 4)]));
            result.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    result
}

async fn exchange<C: AsyncCmChannel>(
    channel: &mut C,
    token: &SecretText,
    item_id: NonZeroU64,
) -> Result<WorkshopUserVote, UserVoteHttpError> {
    // Build before connecting, so invalid local input has no network effect.
    let wire = request(token, item_id)?;
    let endpoint = CmEndpoint::new(HOST, 443, CmTransport::Tcp)
        .map_err(|_| UserVoteHttpError::Configuration)?;
    channel
        .connect(&endpoint)
        .await
        .map_err(|_| UserVoteHttpError::Connect)?;
    channel
        .send(wire.expose_secret().as_bytes())
        .await
        .map_err(|_| UserVoteHttpError::Send)?;
    drop(wire);
    let mut collector = Collector::default();
    let mut buffer = [0; 4096];
    loop {
        let count = channel
            .receive(&mut buffer)
            .await
            .map_err(|_| UserVoteHttpError::Receive)?;
        if count == 0 {
            break;
        }
        collector.push(&buffer[..count])?;
        if collector.complete() {
            break;
        }
    }
    let body = collector.finish()?;
    let response = ProtoPublishedFileGetUserVoteSummaryResponse::decode(&body, limits())
        .map_err(|_| UserVoteHttpError::Decode)?;
    vote_from_summaries(item_id.get(), &response.summaries)
        .map_err(|_| UserVoteHttpError::InvalidSummary)
}

#[derive(Default)]
struct Collector {
    bytes: Vec<u8>,
    header_end: Option<usize>,
    body_len: usize,
}

impl Collector {
    fn push(&mut self, input: &[u8]) -> Result<(), UserVoteHttpError> {
        let size = self
            .bytes
            .len()
            .checked_add(input.len())
            .ok_or(UserVoteHttpError::BodyTooLarge)?;
        if size > MAX_HEADERS + MAX_BODY {
            return Err(UserVoteHttpError::BodyTooLarge);
        }
        self.bytes.extend_from_slice(input);
        if self.header_end.is_none() {
            if let Some(position) = self.bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                let end = position + 4;
                if end > MAX_HEADERS {
                    return Err(UserVoteHttpError::HeaderTooLarge);
                }
                self.body_len = headers(&self.bytes[..position])?;
                self.header_end = Some(end);
            } else if self.bytes.len() > MAX_HEADERS {
                return Err(UserVoteHttpError::HeaderTooLarge);
            }
        }
        if let Some(end) = self.header_end {
            if self.bytes.len() - end > self.body_len {
                return Err(UserVoteHttpError::InvalidHttp);
            }
        }
        Ok(())
    }

    fn complete(&self) -> bool {
        self.header_end
            .is_some_and(|end| self.bytes.len() - end == self.body_len)
    }

    fn finish(self) -> Result<Vec<u8>, UserVoteHttpError> {
        if !self.complete() {
            return Err(UserVoteHttpError::InvalidHttp);
        }
        Ok(self.bytes[self.header_end.ok_or(UserVoteHttpError::InvalidHttp)?..].to_vec())
    }
}

fn headers(bytes: &[u8]) -> Result<usize, UserVoteHttpError> {
    let text = std::str::from_utf8(bytes).map_err(|_| UserVoteHttpError::InvalidHttp)?;
    let mut lines = text.split("\r\n");
    let mut status_line = lines
        .next()
        .ok_or(UserVoteHttpError::InvalidHttp)?
        .splitn(3, ' ');
    if !matches!(status_line.next(), Some("HTTP/1.1" | "HTTP/1.0")) {
        return Err(UserVoteHttpError::InvalidHttp);
    }
    let raw_status = status_line.next().ok_or(UserVoteHttpError::InvalidHttp)?;
    if raw_status.len() != 3 || !raw_status.bytes().all(|b| b.is_ascii_digit()) {
        return Err(UserVoteHttpError::InvalidHttp);
    }
    let status: u16 = raw_status
        .parse()
        .map_err(|_| UserVoteHttpError::InvalidHttp)?;
    match status {
        200 => {}
        300..=399 => return Err(UserVoteHttpError::Redirect(status)),
        429 => return Err(UserVoteHttpError::RateLimited),
        _ => return Err(UserVoteHttpError::Status(status)),
    }
    let mut length = None;
    let mut result_seen = false;
    for (index, line) in lines.enumerate() {
        if index >= 128 {
            return Err(UserVoteHttpError::InvalidHttp);
        }
        let (name, value) = line.split_once(':').ok_or(UserVoteHttpError::InvalidHttp)?;
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
        {
            return Err(UserVoteHttpError::InvalidHttp);
        }
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(UserVoteHttpError::InvalidHttp);
            }
            let parsed = value
                .parse::<usize>()
                .map_err(|_| UserVoteHttpError::BodyTooLarge)?;
            if parsed > MAX_BODY {
                return Err(UserVoteHttpError::BodyTooLarge);
            }
            length = Some(parsed);
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("content-encoding")
        {
            return Err(UserVoteHttpError::UnsupportedFraming);
        } else if name.eq_ignore_ascii_case("x-eresult") {
            if result_seen {
                return Err(UserVoteHttpError::InvalidHttp);
            }
            result_seen = true;
            let result = value
                .parse::<i32>()
                .map_err(|_| UserVoteHttpError::InvalidHttp)?;
            if result != 1 {
                return Err(UserVoteHttpError::RemoteResult(result));
            }
        }
    }
    length.ok_or(UserVoteHttpError::UnsupportedFraming)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_protocol::{
        AsyncCmChannelFuture, AsyncTcpChannelError, AsyncTlsChannelError,
        ProtoPublishedFileVoteSummary,
    };
    use std::collections::VecDeque;

    #[derive(Default)]
    struct FakeTls {
        input: VecDeque<u8>,
        sent: Vec<Vec<u8>>,
        connects: usize,
        reject_certificate: bool,
    }

    impl AsyncCmChannel for FakeTls {
        fn connect<'a>(&'a mut self, endpoint: &'a CmEndpoint) -> AsyncCmChannelFuture<'a, ()> {
            Box::pin(async move {
                assert_eq!(endpoint.host(), HOST);
                assert_eq!(endpoint.port(), 443);
                self.connects += 1;
                if self.reject_certificate {
                    Err(AsyncTcpChannelError::Tls(
                        AsyncTlsChannelError::CertificateRejected,
                    ))
                } else {
                    Ok(())
                }
            })
        }
        fn send<'a>(&'a mut self, bytes: &'a [u8]) -> AsyncCmChannelFuture<'a, ()> {
            Box::pin(async move {
                self.sent.push(bytes.to_vec());
                Ok(())
            })
        }
        fn receive<'a>(&'a mut self, buffer: &'a mut [u8]) -> AsyncCmChannelFuture<'a, usize> {
            Box::pin(async move {
                // Fragment headers and bodies across arbitrary reads.
                let count = buffer.len().min(self.input.len()).min(7);
                for byte in &mut buffer[..count] {
                    *byte = self.input.pop_front().unwrap();
                }
                Ok(count)
            })
        }
        fn close(&mut self) {}
        fn is_connected(&self) -> bool {
            true
        }
    }

    fn id() -> NonZeroU64 {
        NonZeroU64::new(u64::MAX).unwrap()
    }
    fn token() -> SecretText {
        SecretText::new("synthetic-only&token\r\n".to_owned())
    }
    fn response(body: &[u8]) -> FakeTls {
        let mut bytes = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nx-eresult: 1\r\n\r\n",
            body.len()
        )
        .into_bytes();
        bytes.extend_from_slice(body);
        FakeTls {
            input: bytes.into(),
            ..Default::default()
        }
    }
    fn summary(item: u64, up: bool, down: bool) -> Vec<u8> {
        ProtoPublishedFileGetUserVoteSummaryResponse {
            summaries: vec![ProtoPublishedFileVoteSummary {
                published_file_id: Some(item),
                vote_for: Some(up),
                vote_against: Some(down),
                reported: None,
            }],
        }
        .encode(ProtoLimits::default())
        .unwrap()
    }

    #[tokio::test]
    async fn fixed_origin_query_and_exact_matching_binary_response() {
        for (up, down, expected) in [
            (false, false, WorkshopUserVote::None),
            (true, false, WorkshopUserVote::Up),
            (false, true, WorkshopUserVote::Down),
        ] {
            let mut fake = response(&summary(id().get(), up, down));
            assert_eq!(exchange(&mut fake, &token(), id()).await.unwrap(), expected);
            assert_eq!(fake.connects, 1);
            let wire = std::str::from_utf8(&fake.sent[0]).unwrap();
            assert!(wire.starts_with(&format!(
                "GET {PATH}?access_token=synthetic-only%26token%0D%0A&input_protobuf_encoded="
            )));
            assert!(wire
                .ends_with(" HTTP/1.1\r\nHost: api.steampowered.com\r\nConnection: close\r\n\r\n"));
            let encoded = wire
                .split("input_protobuf_encoded=")
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap();
            // u64::MAX encodes without padding or URL-special base64 bytes here.
            assert_eq!(encoded, "Cf%2F%2F%2F%2F%2F%2F%2F%2F%2F%2F");
            assert!(!wire.contains("steamid"));
        }
    }

    #[tokio::test]
    async fn certificate_refusal_prevents_any_credential_write() {
        // The seam injects the existing verified TLS channel's typed certificate rejection;
        // actual certificate verification is tested by sc-protocol::async_tls tests.
        let mut fake = FakeTls {
            reject_certificate: true,
            ..Default::default()
        };
        assert_eq!(
            exchange(&mut fake, &token(), id()).await,
            Err(UserVoteHttpError::Connect)
        );
        assert!(fake.sent.is_empty());
        assert_eq!(fake.connects, 1);
    }

    #[tokio::test]
    async fn redirect_and_rate_limit_never_follow_or_retry() {
        for (status, expected) in [
            (302, UserVoteHttpError::Redirect(302)),
            (429, UserVoteHttpError::RateLimited),
            (401, UserVoteHttpError::Status(401)),
        ] {
            let mut fake = FakeTls { input: format!("HTTP/1.1 {status} refused\r\nLocation: https://other.invalid/?secret=synthetic-only\r\nContent-Length: 0\r\n\r\n").into_bytes().into(), ..Default::default() };
            let error = exchange(&mut fake, &token(), id()).await.unwrap_err();
            assert_eq!(error, expected);
            assert_eq!(fake.connects, 1);
            assert_eq!(fake.sent.len(), 1);
            let diagnostic = format!("{error} {error:?}");
            assert!(!diagnostic.contains("synthetic-only"));
            assert!(!diagnostic.contains("https://"));
        }
    }

    #[tokio::test]
    async fn malformed_missing_wrong_duplicate_and_conflicting_rows_fail_closed() {
        let mut duplicate = summary(id().get(), false, false);
        duplicate.extend_from_slice(&summary(id().get(), false, false));
        for bytes in [
            vec![],
            vec![0xff],
            b"{\"response\":{}}".to_vec(),
            summary(1, false, false),
            summary(id().get(), true, true),
            duplicate,
        ] {
            let mut fake = response(&bytes);
            assert!(exchange(&mut fake, &token(), id()).await.is_err());
        }
    }

    #[tokio::test]
    async fn invalid_token_has_no_network_effect_and_request_debug_is_redacted() {
        for token in [
            SecretText::new(""),
            SecretText::new("x".repeat(MAX_TOKEN + 1)),
        ] {
            let mut fake = FakeTls::default();
            assert_eq!(
                exchange(&mut fake, &token, id()).await,
                Err(UserVoteHttpError::InvalidToken)
            );
            assert_eq!(fake.connects, 0);
            assert!(fake.sent.is_empty());
        }
        let wire = request(&token(), id()).unwrap();
        assert!(!format!("{wire:?}").contains("synthetic-only"));
        let error = UserVoteHttpError::RateLimited;
        assert_eq!(error.status(), Some(429));
        assert_eq!(error.stage(), "http-vote-probe: stage=rate-limited");
        assert_eq!(UserVoteHttpError::Decode.status(), None);
    }

    #[test]
    fn bounded_framing_and_remote_result_are_sanitized() {
        assert_eq!(
            headers(b"HTTP/1.1 200 OK\r\nContent-Length: 131073"),
            Err(UserVoteHttpError::BodyTooLarge)
        );
        assert_eq!(
            headers(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 0"),
            Err(UserVoteHttpError::InvalidHttp)
        );
        assert_eq!(
            headers(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked"),
            Err(UserVoteHttpError::UnsupportedFraming)
        );
        assert_eq!(headers(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-eresult: 15\r\nx-error_message: synthetic-only"), Err(UserVoteHttpError::RemoteResult(15)));
        let mut collector = Collector::default();
        assert_eq!(
            collector.push(&vec![b'x'; MAX_HEADERS + 1]),
            Err(UserVoteHttpError::HeaderTooLarge)
        );
        let mut collector = Collector::default();
        assert_eq!(
            collector.push(&vec![0; MAX_HEADERS + MAX_BODY + 1]),
            Err(UserVoteHttpError::BodyTooLarge)
        );
        let mut collector = Collector::default();
        collector
            .push(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx")
            .unwrap();
        assert_eq!(collector.finish(), Err(UserVoteHttpError::InvalidHttp));
        let mut collector = Collector::default();
        assert_eq!(
            collector.push(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nxx"),
            Err(UserVoteHttpError::InvalidHttp)
        );
    }
}
