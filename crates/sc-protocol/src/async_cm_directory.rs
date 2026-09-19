use super::{
    parse_cm_directory_response, AsyncTlsChannelError, AsyncTlsTcpChannel,
    AsyncTlsTcpChannelConfig, CmDirectoryError, CmDirectoryLimits, CmDirectoryRequest,
    CmDirectoryResponse, CmEndpoint, CmTransport,
};
use std::fmt;
use std::time::Duration;
use tokio::time::timeout;

const DIRECTORY_PORT: u16 = 443;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_HEADERS: usize = 64;
const MAX_DIRECTORY_READ_BUFFER_BYTES: u32 = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct AsyncCmDirectoryConfig {
    pub tls: AsyncTlsTcpChannelConfig,
    pub limits: CmDirectoryLimits,
    pub request_timeout: Duration,
    pub read_buffer_bytes: u32,
}

impl AsyncCmDirectoryConfig {
    pub fn new(
        tls: AsyncTlsTcpChannelConfig,
        limits: CmDirectoryLimits,
    ) -> Result<Self, AsyncCmDirectoryError> {
        let config = Self {
            tls,
            limits,
            request_timeout: Duration::from_secs(15),
            read_buffer_bytes: 16 * 1024,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), AsyncCmDirectoryError> {
        if self.request_timeout.is_zero()
            || self.read_buffer_bytes == 0
            || self.read_buffer_bytes > MAX_DIRECTORY_READ_BUFFER_BYTES
        {
            return Err(AsyncCmDirectoryError::InvalidConfiguration);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum AsyncCmDirectoryError {
    InvalidConfiguration,
    Timeout,
    Tls(AsyncTlsChannelError),
    Transport(super::AsyncTcpChannelError),
    InvalidHttpResponse,
    UnsupportedTransferEncoding,
    HeaderTooLarge,
    TooManyHeaders,
    MissingContentLength,
    DuplicateContentLength,
    BodyLengthMismatch { declared: u64, actual: u64 },
    Directory(CmDirectoryError),
    AllocationFailed,
}

impl fmt::Display for AsyncCmDirectoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => {
                formatter.write_str("CM directory HTTPS configuration is invalid")
            }
            Self::Timeout => formatter.write_str("CM directory HTTPS request timed out"),
            Self::Tls(error) => error.fmt(formatter),
            Self::Transport(error) => write!(formatter, "CM directory transport failed: {error}"),
            Self::InvalidHttpResponse => {
                formatter.write_str("CM directory HTTP response is invalid")
            }
            Self::UnsupportedTransferEncoding => {
                formatter.write_str("CM directory HTTP transfer encoding is unsupported")
            }
            Self::HeaderTooLarge => formatter.write_str("CM directory HTTP headers are too large"),
            Self::TooManyHeaders => formatter.write_str("CM directory HTTP has too many headers"),
            Self::MissingContentLength => {
                formatter.write_str("CM directory HTTP Content-Length is missing")
            }
            Self::DuplicateContentLength => {
                formatter.write_str("CM directory HTTP Content-Length is duplicated")
            }
            Self::BodyLengthMismatch { declared, actual } => write!(
                formatter,
                "CM directory HTTP body length is {actual}, declared as {declared}"
            ),
            Self::Directory(error) => error.fmt(formatter),
            Self::AllocationFailed => formatter.write_str("CM directory HTTPS allocation failed"),
        }
    }
}

impl std::error::Error for AsyncCmDirectoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::Tls(error) => Some(error),
            Self::Directory(error) => Some(error),
            _ => None,
        }
    }
}

/// Fetches the public Steam CM directory over certificate-verified HTTPS.
///
/// Trust roots are supplied through `config.tls`; this function never installs a permissive
/// verifier, follows redirects, or falls back to plaintext.
pub async fn fetch_cm_directory(
    cell_id: u32,
    config: AsyncCmDirectoryConfig,
) -> Result<CmDirectoryResponse, AsyncCmDirectoryError> {
    config.validate()?;
    timeout(config.request_timeout, fetch_inner(cell_id, config))
        .await
        .map_err(|_| AsyncCmDirectoryError::Timeout)?
}

async fn fetch_inner(
    cell_id: u32,
    config: AsyncCmDirectoryConfig,
) -> Result<CmDirectoryResponse, AsyncCmDirectoryError> {
    let request = CmDirectoryRequest::new(cell_id);
    fetch_from(
        request.host(),
        DIRECTORY_PORT,
        request.path_and_query(),
        config,
    )
    .await
}

async fn fetch_from(
    host: &str,
    port: u16,
    path_and_query: &str,
    config: AsyncCmDirectoryConfig,
) -> Result<CmDirectoryResponse, AsyncCmDirectoryError> {
    let endpoint = CmEndpoint::new(host, port, CmTransport::Tcp)
        .map_err(|_| AsyncCmDirectoryError::InvalidConfiguration)?;
    let mut channel = AsyncTlsTcpChannel::new(config.tls).map_err(AsyncCmDirectoryError::Tls)?;
    channel
        .connect(&endpoint)
        .await
        .map_err(AsyncCmDirectoryError::Transport)?;

    let request_bytes = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\nUser-Agent: steam-content-sdk/0.1\r\n\r\n",
        path_and_query,
        host,
    );
    channel
        .send(request_bytes.as_bytes())
        .await
        .map_err(AsyncCmDirectoryError::Transport)?;

    let mut collector = HttpResponseCollector::new(config.limits)?;
    let size = usize::try_from(config.read_buffer_bytes)
        .map_err(|_| AsyncCmDirectoryError::InvalidConfiguration)?;
    let mut read_buffer = Vec::new();
    read_buffer
        .try_reserve_exact(size)
        .map_err(|_| AsyncCmDirectoryError::AllocationFailed)?;
    read_buffer.resize(size, 0);
    loop {
        let count = channel
            .receive(&mut read_buffer)
            .await
            .map_err(AsyncCmDirectoryError::Transport)?;
        if count == 0 {
            break;
        }
        collector.push(&read_buffer[..count])?;
        if collector.is_complete() {
            break;
        }
    }
    channel.close();
    let body = collector.finish()?;
    parse_cm_directory_response(&body, config.limits).map_err(AsyncCmDirectoryError::Directory)
}

struct HttpResponseCollector {
    limits: CmDirectoryLimits,
    bytes: Vec<u8>,
    header_end: Option<usize>,
    content_length: Option<usize>,
}

impl HttpResponseCollector {
    fn new(limits: CmDirectoryLimits) -> Result<Self, AsyncCmDirectoryError> {
        if limits.max_body_bytes == 0 {
            return Err(AsyncCmDirectoryError::InvalidConfiguration);
        }
        Ok(Self {
            limits,
            bytes: Vec::new(),
            header_end: None,
            content_length: None,
        })
    }

    fn push(&mut self, input: &[u8]) -> Result<(), AsyncCmDirectoryError> {
        let max_total = MAX_HTTP_HEADER_BYTES
            .checked_add(usize::try_from(self.limits.max_body_bytes).unwrap_or(usize::MAX))
            .ok_or(AsyncCmDirectoryError::AllocationFailed)?;
        let requested = self.bytes.len().saturating_add(input.len());
        if requested > max_total {
            return Err(AsyncCmDirectoryError::HeaderTooLarge);
        }
        self.bytes
            .try_reserve(input.len())
            .map_err(|_| AsyncCmDirectoryError::AllocationFailed)?;
        self.bytes.extend_from_slice(input);

        if self.header_end.is_none() {
            if let Some(position) = self
                .bytes
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
            {
                let end = position + 4;
                if end > MAX_HTTP_HEADER_BYTES {
                    return Err(AsyncCmDirectoryError::HeaderTooLarge);
                }
                self.content_length = Some(parse_headers(&self.bytes[..end - 4], self.limits)?);
                self.header_end = Some(end);
            } else if self.bytes.len() > MAX_HTTP_HEADER_BYTES {
                return Err(AsyncCmDirectoryError::HeaderTooLarge);
            }
        }
        if let (Some(header_end), Some(content_length)) = (self.header_end, self.content_length) {
            let actual = self.bytes.len().saturating_sub(header_end);
            if actual > content_length {
                return Err(AsyncCmDirectoryError::BodyLengthMismatch {
                    declared: u64::try_from(content_length).unwrap_or(u64::MAX),
                    actual: u64::try_from(actual).unwrap_or(u64::MAX),
                });
            }
        }
        Ok(())
    }

    fn is_complete(&self) -> bool {
        match (self.header_end, self.content_length) {
            (Some(header_end), Some(content_length)) => {
                self.bytes.len().saturating_sub(header_end) == content_length
            }
            _ => false,
        }
    }

    fn finish(self) -> Result<Vec<u8>, AsyncCmDirectoryError> {
        let header_end = self
            .header_end
            .ok_or(AsyncCmDirectoryError::InvalidHttpResponse)?;
        let declared = self
            .content_length
            .ok_or(AsyncCmDirectoryError::MissingContentLength)?;
        let body = &self.bytes[header_end..];
        if body.len() != declared {
            return Err(AsyncCmDirectoryError::BodyLengthMismatch {
                declared: u64::try_from(declared).unwrap_or(u64::MAX),
                actual: u64::try_from(body.len()).unwrap_or(u64::MAX),
            });
        }
        Ok(body.to_vec())
    }
}

fn parse_headers(header: &[u8], limits: CmDirectoryLimits) -> Result<usize, AsyncCmDirectoryError> {
    let text =
        std::str::from_utf8(header).map_err(|_| AsyncCmDirectoryError::InvalidHttpResponse)?;
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .ok_or(AsyncCmDirectoryError::InvalidHttpResponse)?;
    if !status.split_whitespace().take(2).eq(["HTTP/1.1", "200"]) {
        return Err(AsyncCmDirectoryError::InvalidHttpResponse);
    }
    let mut count = 0_usize;
    let mut content_length = None;
    for line in lines {
        count = count
            .checked_add(1)
            .ok_or(AsyncCmDirectoryError::TooManyHeaders)?;
        if count > MAX_HTTP_HEADERS || line.is_empty() || line.starts_with([' ', '\t']) {
            return Err(AsyncCmDirectoryError::TooManyHeaders);
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(AsyncCmDirectoryError::InvalidHttpResponse)?;
        if name.is_empty()
            || name
                .bytes()
                .any(|byte| !byte.is_ascii_alphanumeric() && byte != b'-')
        {
            return Err(AsyncCmDirectoryError::InvalidHttpResponse);
        }
        let value = value.trim_matches([' ', '\t']);
        if value.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(AsyncCmDirectoryError::InvalidHttpResponse);
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(AsyncCmDirectoryError::UnsupportedTransferEncoding);
        }
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(AsyncCmDirectoryError::DuplicateContentLength);
            }
            let length = value
                .parse::<usize>()
                .map_err(|_| AsyncCmDirectoryError::InvalidHttpResponse)?;
            if length > usize::try_from(limits.max_body_bytes).unwrap_or(usize::MAX) {
                return Err(AsyncCmDirectoryError::Directory(
                    CmDirectoryError::BodyTooLarge {
                        actual: u64::try_from(length).unwrap_or(u64::MAX),
                        limit: u64::from(limits.max_body_bytes),
                    },
                ));
            }
            content_length = Some(length);
        }
    }
    content_length.ok_or(AsyncCmDirectoryError::MissingContentLength)
}

#[cfg(test)]
mod tests {
    use super::super::async_tls::tests::{server_config, test_channel_config};
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn limits() -> CmDirectoryLimits {
        CmDirectoryLimits {
            max_body_bytes: 1024,
            ..CmDirectoryLimits::default()
        }
    }

    #[test]
    fn collector_accepts_fragmented_bounded_response() {
        let body = br#"{"response":{"serverlist":["cm.example:27017"],"result":1}}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut collector = HttpResponseCollector::new(limits()).unwrap();
        collector.push(response.as_bytes()).unwrap();
        collector.push(&body[..10]).unwrap();
        assert!(!collector.is_complete());
        collector.push(&body[10..]).unwrap();
        assert!(collector.is_complete());
        assert_eq!(collector.finish().unwrap(), body);
    }

    #[test]
    fn collector_rejects_status_transfer_encoding_and_length_errors() {
        let mut collector = HttpResponseCollector::new(limits()).unwrap();
        assert!(matches!(
            collector.push(b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\n\r\n"),
            Err(AsyncCmDirectoryError::InvalidHttpResponse)
        ));

        let mut collector = HttpResponseCollector::new(limits()).unwrap();
        assert!(matches!(
            collector.push(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n"
            ),
            Err(AsyncCmDirectoryError::UnsupportedTransferEncoding)
        ));

        let mut collector = HttpResponseCollector::new(limits()).unwrap();
        collector
            .push(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nabc")
            .unwrap_err();
    }

    #[test]
    fn configuration_rejects_an_unbounded_read_buffer() {
        use super::super::async_tls::tests::test_channel_config;

        let config = AsyncCmDirectoryConfig {
            tls: test_channel_config(Duration::from_secs(1)),
            limits: limits(),
            request_timeout: Duration::from_secs(1),
            read_buffer_bytes: MAX_DIRECTORY_READ_BUFFER_BYTES + 1,
        };
        assert!(matches!(
            config.validate(),
            Err(AsyncCmDirectoryError::InvalidConfiguration)
        ));
    }

    #[tokio::test]
    async fn https_executor_uses_verified_tls_and_parses_fragmented_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config());
            let mut stream = acceptor.accept(stream).await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 512];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("GET /directory?cellid=7 HTTP/1.1\r\n"));
            assert!(request.contains("Host: localhost\r\n"));
            assert!(request.contains("Connection: close\r\n"));

            let body = br#"{"response":{"serverlist_websockets":["cm.example:27024"],"result":1}}"#;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&body[..12]).await.unwrap();
            tokio::task::yield_now().await;
            stream.write_all(&body[12..]).await.unwrap();
            stream.shutdown().await.unwrap();
        });

        let config = AsyncCmDirectoryConfig {
            tls: test_channel_config(Duration::from_secs(1)),
            limits: limits(),
            request_timeout: Duration::from_secs(2),
            read_buffer_bytes: 32,
        };
        let response = fetch_from("localhost", address.port(), "/directory?cellid=7", config)
            .await
            .unwrap();
        assert_eq!(response.candidates(CmTransport::WebSocket).len(), 1);
        server.await.unwrap();
    }
}
