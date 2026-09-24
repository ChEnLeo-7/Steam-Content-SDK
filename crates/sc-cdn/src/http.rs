use super::{HttpClient, HttpError, HttpRequest, HttpResponse};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use sc_transport::{Header, InMemoryByteSource, Response};
use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_WIRE_HEADER_BYTES: usize = 64 * 1024;
const DEFAULT_READ_BUFFER_BYTES: usize = 16 * 1024;

/// Configuration for the concrete, verification-enabled HTTPS client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TlsHttpClientConfig {
    /// Maximum number of resolved socket addresses attempted for one host.
    pub max_address_candidates: u32,
    /// Maximum bytes retained while parsing response headers.
    pub max_wire_header_bytes: u64,
    /// Maximum bytes read from the TLS stream in one operation.
    pub read_buffer_bytes: u32,
}

impl Default for TlsHttpClientConfig {
    fn default() -> Self {
        Self {
            max_address_candidates: 8,
            max_wire_header_bytes: MAX_WIRE_HEADER_BYTES as u64,
            read_buffer_bytes: DEFAULT_READ_BUFFER_BYTES as u32,
        }
    }
}

impl TlsHttpClientConfig {
    fn validate(self) -> Result<(), HttpClientConfigError> {
        if self.max_address_candidates == 0
            || self.max_wire_header_bytes < 4
            || self.read_buffer_bytes == 0
        {
            return Err(HttpClientConfigError::InvalidConfiguration);
        }
        Ok(())
    }
}

/// Configuration failures raised before a concrete HTTPS client is used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HttpClientConfigError {
    InvalidConfiguration,
    EmptyRootStore,
    InvalidTlsConfiguration,
}

impl fmt::Display for HttpClientConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration => {
                formatter.write_str("HTTPS client configuration is invalid")
            }
            Self::EmptyRootStore => formatter.write_str("HTTPS client root store is empty"),
            Self::InvalidTlsConfiguration => {
                formatter.write_str("HTTPS TLS configuration is invalid")
            }
        }
    }
}

impl std::error::Error for HttpClientConfigError {}

/// A concrete HTTPS GET client with explicit certificate roots and bounded reads.
pub struct TlsHttpClient {
    config: TlsHttpClientConfig,
    client_config: Arc<ClientConfig>,
}

impl fmt::Debug for TlsHttpClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TlsHttpClient")
            .field("config", &self.config)
            .field("client_config", &"[REDACTED]")
            .finish()
    }
}

impl TlsHttpClient {
    /// Builds a client from an operator-supplied PEM bundle of trust roots.
    ///
    /// The bundle is parsed locally and added to an explicit root store, so no system store is consulted
    /// implicitly and a caller never needs to depend on the TLS crate itself. A bundle that yields no
    /// usable certificate is refused rather than silently producing a client that trusts nothing.
    pub fn from_pem_bundle(
        bundle: &[u8],
        config: TlsHttpClientConfig,
    ) -> Result<Self, HttpClientConfigError> {
        let certificates = super::pem::pem_certificates(bundle)
            .map_err(|_| HttpClientConfigError::EmptyRootStore)?;
        let mut roots = RootCertStore::empty();
        for certificate in certificates {
            roots
                .add(rustls::pki_types::CertificateDer::from(certificate))
                .map_err(|_| HttpClientConfigError::InvalidTlsConfiguration)?;
        }
        if roots.is_empty() {
            return Err(HttpClientConfigError::EmptyRootStore);
        }
        Self::from_root_certificates(roots, config)
    }

    /// Builds a client from an explicit root store. System roots are never selected implicitly.
    pub fn from_root_certificates(
        roots: RootCertStore,
        config: TlsHttpClientConfig,
    ) -> Result<Self, HttpClientConfigError> {
        config.validate()?;
        if roots.is_empty() {
            return Err(HttpClientConfigError::EmptyRootStore);
        }
        let client_config =
            ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
                .with_safe_default_protocol_versions()
                .map_err(|_| HttpClientConfigError::InvalidTlsConfiguration)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Ok(Self {
            config,
            client_config: Arc::new(client_config),
        })
    }

    /// Returns the bounded client configuration.
    pub const fn config(&self) -> TlsHttpClientConfig {
        self.config
    }
}

impl HttpClient for TlsHttpClient {
    type Body = InMemoryByteSource;

    fn get(&mut self, request: &HttpRequest) -> Result<HttpResponse<Self::Body>, HttpError> {
        let target = ParsedUrl::parse(&request.url)?;
        // Only an explicitly configured endpoint is used. Discovery is the host's job: an opaque profile is
        // resolved before a request reaches this client, and this client never reads the environment.
        let proxy = match &request.proxy {
            super::ProxyPolicy::Direct => None,
            super::ProxyPolicy::Http { host, port } => {
                if host.is_empty() || *port == 0 {
                    return Err(HttpError::ProxyFailure);
                }
                Some((host.clone(), *port))
            }
            super::ProxyPolicy::System | super::ProxyPolicy::Profile(_) => {
                return Err(HttpError::ProxyFailure)
            }
        };
        let started = Instant::now();
        let total_deadline = deadline(started, request.deadlines.total)?;
        let connect_deadline = deadline(started, request.deadlines.connect)?.min(total_deadline);
        let (connect_host, connect_port) = match &proxy {
            Some((host, port)) => (host.as_str(), *port),
            None => (target.host.as_str(), target.port),
        };
        let mut stream = connect_tcp(
            connect_host,
            connect_port,
            connect_deadline,
            self.config.max_address_candidates,
            request.prefer_ipv4,
            // An address override names the target, never the proxy.
            proxy
                .is_none()
                .then_some(request.address_override)
                .flatten(),
        )?;
        // A TLS target behind a proxy needs a tunnel before any TLS record is written; a plain target is
        // sent with an absolute request target instead, which is the form a proxy routes on.
        if let Some((_, _)) = &proxy {
            if target.tls {
                open_proxy_tunnel(&stream, &target, request, total_deadline)?;
            }
        }
        // A second handle to the same socket, so the readers keep applying their per-phase timeouts without
        // the exchange having to give up the stream itself.
        let socket = stream.try_clone().map_err(|_| HttpError::Other)?;
        set_write_timeout(&socket, total_deadline)?;
        set_read_timeout(
            &socket,
            total_deadline,
            total_deadline,
            HttpError::TotalDeadlineExceeded,
        )?;
        let target_form = if proxy.is_some() && !target.tls {
            TargetForm::Absolute
        } else {
            TargetForm::Origin
        };
        let wire_request = build_request(&target, request, target_form)?;
        let headers_deadline = deadline(started, request.deadlines.headers)?.min(total_deadline);
        if target.tls {
            let server_name =
                ServerName::try_from(target.host.clone()).map_err(|_| HttpError::TlsFailure)?;
            let mut connection = ClientConnection::new(self.client_config.clone(), server_name)
                .map_err(|_| HttpError::TlsFailure)?;
            // Drive the handshake on the plain socket first, so a certificate, name, or protocol
            // failure is placed at the TLS layer instead of surfacing later as a generic I/O error
            // that a redacted reading cannot tell apart from a socket failure.
            while connection.is_handshaking() {
                connection
                    .complete_io(&mut stream)
                    .map_err(|_| HttpError::TlsFailure)?;
            }
            let mut stream = StreamOwned::new(connection, stream);
            exchange(
                &mut stream,
                &socket,
                &wire_request,
                request,
                started,
                total_deadline,
                headers_deadline,
                self.config.max_wire_header_bytes,
                self.config.read_buffer_bytes,
            )
        } else {
            // A node that advertises plain HTTP only is reached without TLS. The candidate scheme and the
            // receipt's plain_http_candidates both make that explicit rather than implicit.
            exchange(
                &mut stream,
                &socket,
                &wire_request,
                request,
                started,
                total_deadline,
                headers_deadline,
                self.config.max_wire_header_bytes,
                self.config.read_buffer_bytes,
            )
        }
    }
}

/// Sends one prepared request and reads the bounded response over an established stream.
#[allow(clippy::too_many_arguments)]
fn exchange<S: Read + Write>(
    stream: &mut S,
    socket: &TcpStream,
    wire_request: &str,
    request: &HttpRequest,
    started: Instant,
    total_deadline: Instant,
    headers_deadline: Instant,
    max_wire_header_bytes: u64,
    read_buffer_bytes: u32,
) -> Result<HttpResponse<InMemoryByteSource>, HttpError> {
    stream
        .write_all(wire_request.as_bytes())
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    stream
        .flush()
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    let (head, initial_body) = read_headers(
        &mut *stream,
        socket,
        headers_deadline,
        total_deadline,
        max_wire_header_bytes,
    )?;
    let parsed = parse_head(&head, request.body_limits.max_headers)?;
    let body = read_body(
        &mut *stream,
        socket,
        initial_body,
        parsed.declared_length,
        parsed.chunked,
        started,
        total_deadline,
        request,
        read_buffer_bytes,
    )?;
    Response::new(
        parsed.status,
        parsed.headers,
        InMemoryByteSource::new(body),
        parsed.declared_length,
        request.body_limits,
    )
    .map_err(|_| HttpError::Other)
}

#[derive(Debug)]
struct ParsedUrl {
    host: String,
    port: u16,
    path: String,
    /// True for `https`, false for a plain HTTP URL. Some CDN nodes only answer over plain HTTP.
    tls: bool,
}

impl ParsedUrl {
    fn parse(url: &str) -> Result<Self, HttpError> {
        // Both schemes are accepted: the server record decides which one a node offers, and some nodes
        // answer the manifest only over plain HTTP.
        let (remainder, tls, default_port) = if let Some(rest) = url.strip_prefix("https://") {
            (rest, true, 443_u16)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (rest, false, 80_u16)
        } else {
            return Err(HttpError::Other);
        };
        let slash = remainder.find('/').ok_or(HttpError::Other)?;
        let authority = &remainder[..slash];
        let (host, port) = if authority.contains(':') {
            let (host, port) = authority.rsplit_once(':').ok_or(HttpError::Other)?;
            (host, port.parse::<u16>().map_err(|_| HttpError::Other)?)
        } else {
            (authority, default_port)
        };
        if host.is_empty()
            || host.contains(['/', '?', '#', '@', '[', ']'])
            || host.chars().any(|character| character.is_control())
            || host.starts_with('.')
            || host.ends_with('.')
            || host.contains("..")
            || host.split('.').any(|label| {
                label.is_empty()
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
            || port == 0
        {
            return Err(HttpError::Other);
        }
        let path = &remainder[slash..];
        if path.contains(['\r', '\n', '#']) || !path.is_ascii() {
            return Err(HttpError::Other);
        }
        Ok(Self {
            host: host.to_owned(),
            port,
            tls,
            path: path.to_owned(),
        })
    }
}

/// This client's own product token. It never impersonates another implementation's user agent.
const USER_AGENT: &str = "sc-content-sdk/0.1";

/// The `Host` header value for a target: the port appears only when it is not the scheme's default.
///
/// The pinned reference sends `Host: <host>` for a plain-HTTP CDN node and Valve's edge routes on that
/// exact value. Sending the `:80` suffix is a different value, and a live run was refused with 403 by
/// every node while the reference reached the same node with the same request code and a token of the
/// same length.
fn host_header_for(host: &str, port: u16, tls: bool) -> String {
    let default_port = if tls { 443 } else { 80 };
    if port == default_port {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    }
}

/// Which request-target form one request uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TargetForm {
    /// `path?query`, the form a request sent to the origin itself uses.
    Origin,
    /// `http://host[:port]/path?query`, the form an HTTP proxy routes on.
    Absolute,
}

/// Opens a tunnel through the connected proxy for a TLS target.
///
/// The proxy is answered its own request and its status is read before any TLS record is written, so a
/// proxy that refuses the tunnel is reported as a proxy failure rather than as a TLS failure.
fn open_proxy_tunnel(
    stream: &TcpStream,
    target: &ParsedUrl,
    request: &HttpRequest,
    total_deadline: Instant,
) -> Result<(), HttpError> {
    // A tunnel authority always carries the port, including 443: the proxy routes the tunnel on it.
    let authority = format!("{}:{}", target.host, target.port);
    let connect_request = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: keep-alive\r\n\r\n"
    );
    // `Write` is implemented for `&TcpStream`, so a shared handle is enough to write through it.
    let mut writer = stream;
    writer
        .write_all(connect_request.as_bytes())
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    writer
        .flush()
        .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;
    let headers_deadline = total_deadline;
    let mut reader = stream;
    let (head, _) = read_headers(
        &mut reader,
        stream,
        headers_deadline,
        total_deadline,
        u64::from(request.body_limits.max_header_value_bytes),
    )?;
    let parsed = parse_head(&head, request.body_limits.max_headers)?;
    if !(200..300).contains(&parsed.status) {
        return Err(HttpError::ProxyFailure);
    }
    Ok(())
}

fn build_request(
    target: &ParsedUrl,
    request: &HttpRequest,
    target_form: TargetForm,
) -> Result<String, HttpError> {
    let host_header = host_header_for(&target.host, target.port, target.tls);
    // The pinned reference sends a User-Agent and nothing else beyond Host, and an offline capture of
    // its bytes confirmed that: `Host` and `User-Agent` only. Edge rules that refuse a request with no
    // User-Agent answer 403, which is what every node returned to this client while the reference used
    // the same node, request code and token. This client sends its own product token, never the
    // reference's.
    let request_target = match target_form {
        TargetForm::Origin => target.path.clone(),
        TargetForm::Absolute => {
            let scheme = if target.tls { "https" } else { "http" };
            let default_port = if target.tls { 443 } else { 80 };
            if target.port == default_port {
                format!("{scheme}://{}{}", target.host, target.path)
            } else {
                format!("{scheme}://{}:{}{}", target.host, target.port, target.path)
            }
        }
    };
    let mut output = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\n",
        request_target,
        host_header,
        request.user_agent_override.as_deref().unwrap_or(USER_AGENT)
    );
    if !request.omit_connection_close {
        output.push_str("Connection: close\r\n");
    }
    if let Some(authorization) = &request.authorization {
        output.push_str("Authorization: ");
        output.push_str(authorization.expose());
        output.push_str("\r\n");
    }
    if let Some(range) = request.range {
        output.push_str(&format!("Range: bytes={}-{}\r\n", range.start, range.end));
    }
    output.push_str("\r\n");
    Ok(output)
}

fn connect_tcp(
    host: &str,
    port: u16,
    deadline: Instant,
    max_candidates: u32,
    prefer_ipv4: bool,
    address_override: Option<IpAddr>,
) -> Result<TcpStream, HttpError> {
    // A diagnostic can pin one address, which is how the caller walks a name's addresses one at a time.
    let mut addresses: Vec<_> = match address_override {
        Some(address) => vec![SocketAddr::new(address, port)],
        None => (host, port)
            .to_socket_addrs()
            .map_err(|_| HttpError::DnsFailure)?
            .collect(),
    };
    if prefer_ipv4 {
        // A name can resolve to both families, and an edge that refuses the request would otherwise decide
        // its fate before the other family is ever tried.
        addresses.sort_by_key(|address| !address.is_ipv4());
    }
    for (index, address) in addresses.into_iter().enumerate() {
        if u32::try_from(index).map_err(|_| HttpError::Other)? >= max_candidates {
            break;
        }
        let Some(timeout) = remaining(deadline) else {
            return Err(HttpError::ConnectTimeout);
        };
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(stream) => {
                stream.set_nodelay(true).map_err(|_| HttpError::Other)?;
                return Ok(stream);
            }
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                return Err(HttpError::ConnectTimeout)
            }
            Err(_) => continue,
        }
    }
    Err(HttpError::ConnectFailure)
}

fn deadline(start: Instant, duration: Duration) -> Result<Instant, HttpError> {
    start
        .checked_add(duration)
        .ok_or(HttpError::TotalDeadlineExceeded)
}

fn remaining(deadline: Instant) -> Option<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
}

fn set_write_timeout(stream: &TcpStream, deadline: Instant) -> Result<(), HttpError> {
    let timeout = remaining(deadline).ok_or(HttpError::TotalDeadlineExceeded)?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|_| HttpError::Other)
}

fn set_read_timeout(
    stream: &TcpStream,
    phase_deadline: Instant,
    total_deadline: Instant,
    phase_error: HttpError,
) -> Result<(), HttpError> {
    let deadline = phase_deadline.min(total_deadline);
    let timeout = remaining(deadline).ok_or_else(|| {
        if total_deadline <= phase_deadline {
            HttpError::TotalDeadlineExceeded
        } else {
            phase_error
        }
    })?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|_| HttpError::Other)
}

fn map_io_error(error: io::Error, timeout_error: HttpError) -> HttpError {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => timeout_error,
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => {
            HttpError::ConnectionReset
        }
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe => HttpError::ConnectionClosed,
        _ => HttpError::Other,
    }
}

fn read_headers(
    stream: &mut impl Read,
    socket: &TcpStream,
    headers_deadline: Instant,
    total_deadline: Instant,
    limit: u64,
) -> Result<(Vec<u8>, Vec<u8>), HttpError> {
    let mut received = Vec::new();
    let mut buffer = vec![0_u8; 1024];
    loop {
        set_read_timeout(
            socket,
            headers_deadline,
            total_deadline,
            HttpError::HeadersTimeout,
        )?;
        let count = stream.read(&mut buffer).map_err(|error| {
            map_io_error(
                error,
                if total_deadline <= headers_deadline {
                    HttpError::TotalDeadlineExceeded
                } else {
                    HttpError::HeadersTimeout
                },
            )
        })?;
        if count == 0 {
            return Err(HttpError::ConnectionClosed);
        }
        received.extend_from_slice(&buffer[..count]);
        if let Some(index) = find_bytes(&received, b"\r\n\r\n") {
            let header_len = u64::try_from(index.checked_add(4).ok_or(HttpError::Other)?)
                .map_err(|_| HttpError::Other)?;
            if header_len > limit {
                return Err(HttpError::Other);
            }
            let body_start = index.checked_add(4).ok_or(HttpError::Other)?;
            return Ok((received[..index].to_vec(), received[body_start..].to_vec()));
        }
        let received_len = u64::try_from(received.len()).map_err(|_| HttpError::Other)?;
        if received_len > limit {
            return Err(HttpError::Other);
        }
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[derive(Debug)]
struct ParsedHead {
    status: u16,
    headers: Vec<Header>,
    declared_length: Option<u64>,
    chunked: bool,
}

fn parse_head(bytes: &[u8], max_headers: u32) -> Result<ParsedHead, HttpError> {
    let text = std::str::from_utf8(bytes).map_err(|_| HttpError::MalformedResponse("head_utf8"))?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or(HttpError::Other)?;
    let mut status_parts = status_line.split_whitespace();
    // Both HTTP/1.0 and HTTP/1.1 are accepted: the CDN is free to answer either, and rejecting one of
    // them makes a correct response look like a transport failure.
    match status_parts.next() {
        Some("HTTP/1.1") | Some("HTTP/1.0") => {}
        _ => return Err(HttpError::Other),
    }
    let status = status_parts
        .next()
        .ok_or(HttpError::Other)?
        .parse::<u16>()
        .map_err(|_| HttpError::MalformedResponse("status_code"))?;
    if !(100..=599).contains(&status) {
        return Err(HttpError::MalformedResponse("status_range"));
    }
    let mut headers = Vec::new();
    let mut declared_length = None;
    let mut chunked = false;
    for line in lines {
        // The head arrives with its terminating blank line, so the empty segment ends the headers rather
        // than being a malformed one. Treating it as a header rejected every real response.
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(HttpError::MalformedResponse("header_separator"))?;
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("content-length") {
            if declared_length.is_some() {
                return Err(HttpError::Other);
            }
            declared_length = Some(value.parse::<u64>().map_err(|_| HttpError::Other)?);
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.eq_ignore_ascii_case("chunked") {
                return Err(HttpError::MalformedResponse("transfer_encoding"));
            }
            chunked = true;
        }
        headers.push(Header::new(name, value).map_err(|_| HttpError::Other)?);
        if u32::try_from(headers.len()).map_err(|_| HttpError::Other)? > max_headers {
            return Err(HttpError::Other);
        }
    }
    if chunked && declared_length.is_some() {
        return Err(HttpError::Other);
    }
    Ok(ParsedHead {
        status,
        headers,
        declared_length,
        chunked,
    })
}

#[allow(clippy::too_many_arguments)]
fn read_body(
    stream: &mut impl Read,
    socket: &TcpStream,
    initial: Vec<u8>,
    declared_length: Option<u64>,
    chunked: bool,
    started: Instant,
    total_deadline: Instant,
    request: &HttpRequest,
    read_buffer_bytes: u32,
) -> Result<Vec<Vec<u8>>, HttpError> {
    if chunked {
        return read_chunked_body(
            stream,
            socket,
            initial,
            started,
            total_deadline,
            request,
            read_buffer_bytes,
        );
    }
    let first_byte_deadline = deadline(started, request.deadlines.first_byte)?.min(total_deadline);
    let mut body = initial;
    let mut buffer = vec![0_u8; usize::try_from(read_buffer_bytes).map_err(|_| HttpError::Other)?];
    let limit = request.body_limits.max_body_bytes;
    if let Some(declared) = declared_length {
        if declared > limit {
            return Err(HttpError::Other);
        }
        if u64::try_from(body.len()).map_err(|_| HttpError::Other)? > declared {
            return Err(HttpError::Other);
        }
    }
    if u64::try_from(body.len()).map_err(|_| HttpError::Other)? > limit {
        return Err(HttpError::Other);
    }
    while declared_length
        .is_none_or(|length| u64::try_from(body.len()).unwrap_or(u64::MAX) < length)
    {
        let phase_deadline = if body.is_empty() {
            first_byte_deadline
        } else {
            deadline(Instant::now(), request.deadlines.no_progress)?.min(total_deadline)
        };
        set_read_timeout(
            socket,
            phase_deadline,
            total_deadline,
            if body.is_empty() {
                HttpError::FirstByteTimeout
            } else {
                HttpError::NoProgressTimeout
            },
        )?;
        let count = stream.read(&mut buffer).map_err(|error| {
            map_io_error(
                error,
                if total_deadline <= phase_deadline {
                    HttpError::TotalDeadlineExceeded
                } else if body.is_empty() {
                    HttpError::FirstByteTimeout
                } else {
                    HttpError::NoProgressTimeout
                },
            )
        })?;
        if count == 0 {
            if declared_length.is_some() {
                return Err(HttpError::ConnectionClosed);
            }
            break;
        }
        body.extend_from_slice(&buffer[..count]);
        if u64::try_from(body.len()).map_err(|_| HttpError::Other)? > limit {
            return Err(HttpError::Other);
        }
    }
    if let Some(expected) = declared_length {
        if u64::try_from(body.len()).map_err(|_| HttpError::Other)? != expected {
            return Err(HttpError::ConnectionClosed);
        }
    }
    split_body(body, request.body_limits.max_chunk_bytes)
}

fn read_chunked_body(
    stream: &mut impl Read,
    socket: &TcpStream,
    mut wire: Vec<u8>,
    started: Instant,
    total_deadline: Instant,
    request: &HttpRequest,
    read_buffer_bytes: u32,
) -> Result<Vec<Vec<u8>>, HttpError> {
    let mut buffer = vec![0_u8; usize::try_from(read_buffer_bytes).map_err(|_| HttpError::Other)?];
    let wire_limit = request
        .body_limits
        .max_body_bytes
        .checked_mul(2)
        .and_then(|value| value.checked_add(1024))
        .ok_or(HttpError::Other)?;
    loop {
        if let Some(decoded) = try_decode_chunked(&wire, request.body_limits)? {
            return split_body(decoded, request.body_limits.max_chunk_bytes);
        }
        let phase_deadline = if wire.is_empty() {
            deadline(started, request.deadlines.first_byte)?.min(total_deadline)
        } else {
            deadline(Instant::now(), request.deadlines.no_progress)?.min(total_deadline)
        };
        set_read_timeout(
            socket,
            phase_deadline,
            total_deadline,
            if wire.is_empty() {
                HttpError::FirstByteTimeout
            } else {
                HttpError::NoProgressTimeout
            },
        )?;
        let count = stream.read(&mut buffer).map_err(|error| {
            map_io_error(
                error,
                if total_deadline <= phase_deadline {
                    HttpError::TotalDeadlineExceeded
                } else if wire.is_empty() {
                    HttpError::FirstByteTimeout
                } else {
                    HttpError::NoProgressTimeout
                },
            )
        })?;
        if count == 0 {
            return Err(HttpError::ConnectionClosed);
        }
        wire.extend_from_slice(&buffer[..count]);
        if u64::try_from(wire.len()).map_err(|_| HttpError::Other)? > wire_limit {
            return Err(HttpError::Other);
        }
    }
}

fn try_decode_chunked(
    wire: &[u8],
    limits: sc_transport::BodyLimits,
) -> Result<Option<Vec<u8>>, HttpError> {
    let mut cursor = 0_usize;
    let mut output = Vec::new();
    loop {
        let Some(line_end) = find_bytes(wire.get(cursor..).ok_or(HttpError::Other)?, b"\r\n")
        else {
            return Ok(None);
        };
        let line_end = cursor.checked_add(line_end).ok_or(HttpError::Other)?;
        let size_text = std::str::from_utf8(wire.get(cursor..line_end).ok_or(HttpError::Other)?)
            .map_err(|_| HttpError::Other)?
            .split(';')
            .next()
            .ok_or(HttpError::Other)?;
        let size = usize::from_str_radix(size_text.trim(), 16).map_err(|_| HttpError::Other)?;
        cursor = line_end.checked_add(2).ok_or(HttpError::Other)?;
        if size == 0 {
            let remaining = wire.get(cursor..).ok_or(HttpError::Other)?;
            if remaining.starts_with(b"\r\n") {
                return Ok(Some(output));
            }
            let Some(trailers_end) = find_bytes(remaining, b"\r\n\r\n") else {
                return Ok(None);
            };
            let _ = trailers_end;
            return Ok(Some(output));
        }
        let data_end = cursor.checked_add(size).ok_or(HttpError::Other)?;
        let suffix_end = data_end.checked_add(2).ok_or(HttpError::Other)?;
        if wire.len() < suffix_end {
            return Ok(None);
        }
        if wire.get(data_end..suffix_end) != Some(b"\r\n") {
            return Err(HttpError::Other);
        }
        output.extend_from_slice(wire.get(cursor..data_end).ok_or(HttpError::Other)?);
        if u64::try_from(output.len()).map_err(|_| HttpError::Other)? > limits.max_body_bytes {
            return Err(HttpError::Other);
        }
        cursor = suffix_end;
    }
}

fn split_body(body: Vec<u8>, max_chunk_bytes: u64) -> Result<Vec<Vec<u8>>, HttpError> {
    let chunk_size =
        usize::try_from(max_chunk_bytes.min(16 * 1024)).map_err(|_| HttpError::Other)?;
    if chunk_size == 0 {
        return Err(HttpError::Other);
    }
    Ok(body
        .chunks(chunk_size)
        .map(ToOwned::to_owned)
        .collect::<VecDeque<_>>()
        .into_iter()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ByteRange, ProxyPolicy, Secret};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use sc_transport::{BodyLimits, RequestDeadlines};
    use std::net::Ipv4Addr;
    use std::sync::{mpsc, Mutex};
    use std::thread;

    const TEST_CERTIFICATE: &[u8] = &[
        0x30, 0x82, 0x01, 0x95, 0x30, 0x82, 0x01, 0x3b, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x14,
        0x0f, 0xfa, 0x38, 0x45, 0x5f, 0x32, 0x19, 0x23, 0xd6, 0xb3, 0xf2, 0xf6, 0xaf, 0xad, 0x4c,
        0xc4, 0xa7, 0x82, 0xfb, 0x07, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04,
        0x03, 0x02, 0x30, 0x14, 0x31, 0x12, 0x30, 0x10, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x09,
        0x6c, 0x6f, 0x63, 0x61, 0x6c, 0x68, 0x6f, 0x73, 0x74, 0x30, 0x20, 0x17, 0x0d, 0x32, 0x36,
        0x30, 0x39, 0x31, 0x35, 0x32, 0x33, 0x30, 0x36, 0x33, 0x33, 0x5a, 0x18, 0x0f, 0x32, 0x31,
        0x32, 0x36, 0x30, 0x38, 0x32, 0x32, 0x32, 0x33, 0x30, 0x36, 0x33, 0x33, 0x5a, 0x30, 0x14,
        0x31, 0x12, 0x30, 0x10, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x09, 0x6c, 0x6f, 0x63, 0x61,
        0x6c, 0x68, 0x6f, 0x73, 0x74, 0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce,
        0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42,
        0x00, 0x04, 0x93, 0x37, 0xf7, 0xf5, 0x94, 0x1e, 0x87, 0x72, 0x83, 0x49, 0xf0, 0x28, 0x6d,
        0xbe, 0x43, 0xc3, 0x1b, 0x5b, 0xb1, 0xfb, 0xa6, 0x84, 0x03, 0xa1, 0xbe, 0x64, 0xba, 0xd6,
        0x54, 0xb7, 0x39, 0xfb, 0x70, 0x6f, 0x6a, 0x30, 0xc2, 0xd7, 0xef, 0xd3, 0x57, 0xb0, 0xf8,
        0x7a, 0xca, 0x91, 0x1f, 0x14, 0x48, 0x33, 0x47, 0x73, 0xe5, 0x4d, 0x27, 0x87, 0xf9, 0x32,
        0x10, 0xeb, 0x6a, 0xb6, 0x30, 0xb5, 0xa3, 0x69, 0x30, 0x67, 0x30, 0x1d, 0x06, 0x03, 0x55,
        0x1d, 0x0e, 0x04, 0x16, 0x04, 0x14, 0x42, 0x97, 0xc3, 0xd6, 0x60, 0xd4, 0xf1, 0x9a, 0x20,
        0xf5, 0x9a, 0x16, 0xed, 0x1b, 0x52, 0x14, 0xce, 0xdc, 0x37, 0xe8, 0x30, 0x1f, 0x06, 0x03,
        0x55, 0x1d, 0x23, 0x04, 0x18, 0x30, 0x16, 0x80, 0x14, 0x42, 0x97, 0xc3, 0xd6, 0x60, 0xd4,
        0xf1, 0x9a, 0x20, 0xf5, 0x9a, 0x16, 0xed, 0x1b, 0x52, 0x14, 0xce, 0xdc, 0x37, 0xe8, 0x30,
        0x0f, 0x06, 0x03, 0x55, 0x1d, 0x13, 0x01, 0x01, 0xff, 0x04, 0x05, 0x30, 0x03, 0x01, 0x01,
        0xff, 0x30, 0x14, 0x06, 0x03, 0x55, 0x1d, 0x11, 0x04, 0x0d, 0x30, 0x0b, 0x82, 0x09, 0x6c,
        0x6f, 0x63, 0x61, 0x6c, 0x68, 0x6f, 0x73, 0x74, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48,
        0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x48, 0x00, 0x30, 0x45, 0x02, 0x21, 0x00, 0xb4, 0x65,
        0x37, 0xbe, 0x86, 0x46, 0x78, 0x75, 0x44, 0x28, 0xd6, 0x66, 0x78, 0x19, 0xb2, 0xdd, 0x85,
        0xf3, 0x05, 0xca, 0xb1, 0xc1, 0x1b, 0x46, 0xe4, 0x09, 0x93, 0x70, 0x28, 0x5f, 0xdf, 0xb4,
        0x02, 0x20, 0x14, 0xfe, 0xb2, 0x25, 0x87, 0x6c, 0xc3, 0xad, 0xf1, 0x2a, 0x15, 0x46, 0x53,
        0xba, 0xe0, 0xff, 0x3c, 0x98, 0xbf, 0xf8, 0x6b, 0x3b, 0x46, 0x41, 0x22, 0x7f, 0x87, 0xa2,
        0xe5, 0x6b, 0x43, 0xc2,
    ];
    const TEST_LEAF_CERTIFICATE_HEX: &str = "308201a63082014ca003020102020102300a06082a8648ce3d04030230143112301006035504030c096c6f63616c686f73743020170d3236303931353233323331375a180f32313236303832323233323331375a30143112301006035504030c096c6f63616c686f73743059301306072a8648ce3d020106082a8648ce3d03010703420004d0334960f832c3a3ef0c2a25f851c23f98816b8eeb2bd58e0294a255eebc9891a49b0bdd1f2edc2307761b6c8eecf5bd3157d800b9522b2d6503bca49b43e76ea3818c308189300c0603551d130101ff04023000300e0603551d0f0101ff04040302078030130603551d25040c300a06082b0601050507030130140603551d11040d300b82096c6f63616c686f7374301d0603551d0e041604145a31de96ccfe9eddd9b1f70a0d28b6a10b48f274301f0603551d230418301680144297c3d660d4f19a20f59a16ed1b5214cedc37e8300a06082a8648ce3d040302034800304502204fd9cc87737a605d24034328d16e91de6af9c3da617ef2f78867c3eed59626a4022100b90f7cde779cb34a23e48a333396e53c0097121218d5bc91f8339bb99d2e5e89";
    const TEST_LEAF_PRIVATE_KEY_HEX: &str = "307702010104206d10ca52fb6a92508bd898941cc1f87643465d1ca32290ebe46be55a55c8c94ca00a06082a8648ce3d030107a14403420004d0334960f832c3a3ef0c2a25f851c23f98816b8eeb2bd58e0294a255eebc9891a49b0bdd1f2edc2307761b6c8eecf5bd3157d800b9522b2d6503bca49b43e76e";

    fn decode_hex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let high = (pair[0] as char).to_digit(16).unwrap();
                let low = (pair[1] as char).to_digit(16).unwrap();
                u8::try_from((high << 4) | low).unwrap()
            })
            .collect()
    }

    fn server_config() -> Arc<rustls::ServerConfig> {
        Arc::new(
            rustls::ServerConfig::builder_with_provider(
                rustls::crypto::ring::default_provider().into(),
            )
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(decode_hex(TEST_LEAF_CERTIFICATE_HEX))],
                PrivateKeyDer::try_from(decode_hex(TEST_LEAF_PRIVATE_KEY_HEX)).unwrap(),
            )
            .unwrap(),
        )
    }

    fn request(path: String, range: Option<ByteRange>) -> HttpRequest {
        request_to("localhost", path, range)
    }

    /// The same request against an explicit host, for a test that needs one.
    fn request_to(host: &str, path: String, range: Option<ByteRange>) -> HttpRequest {
        HttpRequest {
            url: format!("https://{host}{path}"),
            omit_connection_close: false,
            user_agent_override: None,
            prefer_ipv4: false,
            address_override: None,
            authorization: Some(Secret::new("Bearer local-test-token").unwrap()),
            proxy: ProxyPolicy::Direct,
            trust_profile: "loopback-test".to_owned(),
            deadlines: RequestDeadlines {
                connect: Duration::from_secs(1),
                headers: Duration::from_secs(1),
                first_byte: Duration::from_secs(1),
                no_progress: Duration::from_secs(1),
                total: Duration::from_secs(3),
            },
            body_limits: BodyLimits {
                max_headers: 16,
                max_header_name_bytes: 128,
                max_header_value_bytes: 1024,
                max_body_bytes: 1024,
                max_chunk_bytes: 128,
            },
            range,
        }
    }

    #[test]
    fn tls_http_client_verifies_roots_and_sends_range_authorization() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded_requests = Arc::clone(&requests);
        let server = thread::spawn(move || {
            ready_sender.send(()).unwrap();
            let (stream, _) = listener.accept().unwrap();
            let mut stream = StreamOwned::new(
                rustls::ServerConnection::new(server_config()).unwrap(),
                stream,
            );
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            recorded_requests.lock().unwrap().push(request.clone());
            let response = if request
                .windows(16)
                .any(|window| window == b"Range: bytes=0-2")
            {
                b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 0-2/3\r\nConnection: close\r\n\r\nraw".to_vec()
            } else {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n0\r\n\r\n".to_vec()
            };
            stream.write_all(&response).unwrap();
            stream.flush().unwrap();
            // Drain until the peer closes. Returning here would drop the socket immediately after the
            // write, and Windows aborts a close that leaves unread data in the receive queue with a
            // reset - the client then fails mid-body instead of reading the response it was sent.
            let mut sink = [0_u8; 64];
            loop {
                match stream.read(&mut sink) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
        ready_receiver.recv().unwrap();

        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let range = ByteRange::new(0, 2).unwrap();
        // The certificate names `localhost`, and on a dual-stack host that name resolves to `::1` first
        // while this test's listener is IPv4, so the name keeps its verification and the address is pinned
        // separately. A URL that said `127.0.0.1` would fail the certificate's name check instead.
        let mut http_request = request(format!(":{port}/chunk"), Some(range));
        http_request.address_override = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        let response = client.get(&http_request).unwrap();
        assert_eq!(response.status(), 206);
        let mut body = response.into_body();
        assert_eq!(body.read_chunk().unwrap(), Some(b"raw".to_vec()));
        assert_eq!(body.read_chunk().unwrap(), None);
        server.join().unwrap();
        let request = requests.lock().unwrap().pop().unwrap();
        assert!(request
            .windows(b"Authorization: Bearer local-test-token".len())
            .any(|window| window == b"Authorization: Bearer local-test-token"));
        assert!(request
            .windows(b"Range: bytes=0-2".len())
            .any(|window| window == b"Range: bytes=0-2"));
    }

    #[test]
    fn tls_http_client_rejects_empty_roots_and_unsupported_schemes() {
        assert_eq!(
            TlsHttpClient::from_root_certificates(RootCertStore::empty(), Default::default())
                .unwrap_err(),
            HttpClientConfigError::EmptyRootStore
        );
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let mut request = request("/chunk".to_owned(), None);
        // Plain HTTP is accepted now that a node may require it; an unsupported scheme is still refused.
        request.url = "ftp://localhost/chunk".to_owned();
        assert!(matches!(client.get(&request), Err(HttpError::Other)));
    }

    #[test]
    fn chunked_decoder_requires_complete_terminator_and_preserves_body() {
        let limits = sc_transport::BodyLimits {
            max_body_bytes: 16,
            max_chunk_bytes: 16,
            ..sc_transport::BodyLimits::default()
        };
        assert_eq!(
            try_decode_chunked(b"3\r\nabc\r\n0\r\n\r\n", limits).unwrap(),
            Some(b"abc".to_vec())
        );
        assert_eq!(
            try_decode_chunked(b"3\r\nabc\r\n0\r\n", limits).unwrap(),
            None
        );
        assert!(matches!(
            try_decode_chunked(b"3\r\nabcX\r\n0\r\n\r\n", limits),
            Err(HttpError::Other)
        ));
    }
    #[test]
    fn plain_http_request_head_is_captured_exactly() {
        // Reads back the bytes this client actually writes for a plain-HTTP manifest request, so the head
        // can be compared with a captured reference head instead of being inferred from the source.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let (head_sender, head_receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            ready_sender.send(()).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            head_sender
                .send(String::from_utf8_lossy(&request).into_owned())
                .unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });
        ready_receiver.recv().unwrap();

        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let path = "/depot/11/manifest/22/5/33";
        let mut prepared = request(path.to_owned(), None);
        // The query placement takes the authorization out of the request and into the URL, so the captured
        // head is the one a live plain-HTTP manifest fetch writes.
        prepared.authorization = None;
        prepared.url = format!("http://127.0.0.1:{port}{path}?TESTTOKEN");
        let _ = client.get(&prepared);
        let head = head_receiver.recv().unwrap();
        server.join().unwrap();
        println!("CAPTURED_HEAD_BEGIN{head}CAPTURED_HEAD_END");
        assert!(head.starts_with("GET /depot/11/manifest/22/5/33?TESTTOKEN HTTP/1.1\r\n"));
        assert!(head.contains(&format!("User-Agent: {USER_AGENT}\r\n")));
    }

    /// Runs one request through a loopback proxy and returns the proxy's capture and the client's result.
    fn through_proxy(
        url: &str,
        proxy_reply: &[u8],
    ) -> (String, Result<HttpResponse<InMemoryByteSource>, HttpError>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let (capture_sender, capture_receiver) = mpsc::channel();
        let reply = proxy_reply.to_vec();
        let server = thread::spawn(move || {
            ready_sender.send(()).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            capture_sender
                .send(String::from_utf8_lossy(&request).into_owned())
                .unwrap();
            let _ = stream.write_all(&reply);
            let _ = stream.flush();
        });
        ready_receiver.recv().unwrap();

        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        let mut prepared = request(String::new(), None);
        prepared.authorization = None;
        prepared.url = url.to_owned();
        prepared.proxy = ProxyPolicy::Http {
            host: "127.0.0.1".to_owned(),
            port,
        };
        let result = client.get(&prepared);
        let captured = capture_receiver.recv().unwrap();
        let _ = server.join();
        (captured, result)
    }

    #[test]
    fn a_plain_http_request_through_a_proxy_uses_an_absolute_target() {
        let path = "/depot/11/chunk/ab";
        let (captured, result) = through_proxy(
            &format!("http://cdn.example{path}"),
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        );
        assert!(
            captured.starts_with(&format!("GET http://cdn.example{path} HTTP/1.1\r\n")),
            "{captured}"
        );
        assert!(captured.contains("Host: cdn.example\r\n"), "{captured}");
        let response = result.unwrap();
        assert_eq!(response.status(), 200);
    }

    #[test]
    fn an_https_request_opens_a_tunnel_before_tls() {
        // The proxy answers the tunnel and then closes, so the handshake that follows must fail for its own
        // reason: reaching that point is what proves the CONNECT happened first.
        let (captured, result) = through_proxy(
            "https://cdn.example/depot/11/chunk/ab",
            b"HTTP/1.1 200 Connection Established\r\n\r\n",
        );
        assert!(
            captured.starts_with("CONNECT cdn.example:443 HTTP/1.1\r\n"),
            "{captured}"
        );
        assert!(captured.contains("Host: cdn.example:443\r\n"), "{captured}");
        assert!(
            !matches!(result, Err(HttpError::ProxyFailure)),
            "a completed tunnel must not be reported as a proxy failure"
        );
        assert!(result.is_err());
    }

    #[test]
    fn a_proxy_that_refuses_the_tunnel_is_a_proxy_failure() {
        let (captured, result) = through_proxy(
            "https://cdn.example/depot/11/chunk/ab",
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(captured.starts_with("CONNECT cdn.example:443 HTTP/1.1\r\n"));
        assert!(matches!(result, Err(HttpError::ProxyFailure)));
    }

    #[test]
    fn discovery_policies_are_never_resolved_by_this_client() {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(TEST_CERTIFICATE.to_vec()))
            .unwrap();
        let mut client = TlsHttpClient::from_root_certificates(roots, Default::default()).unwrap();
        for policy in [
            ProxyPolicy::System,
            ProxyPolicy::Profile("corp".to_owned()),
            ProxyPolicy::Http {
                host: String::new(),
                port: 0,
            },
        ] {
            let mut prepared = request(String::new(), None);
            prepared.url = "http://cdn.example/depot/11/chunk/ab".to_owned();
            prepared.proxy = policy;
            assert!(matches!(
                client.get(&prepared),
                Err(HttpError::ProxyFailure)
            ));
        }
    }
}

#[cfg(test)]
mod head_tests {
    use super::*;

    #[test]
    fn parses_a_realistic_head_ending_in_a_blank_line() {
        let head =
            b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: 12\r\n\r\n";
        assert_eq!(parse_head(head, 32).unwrap().status, 200);
    }

    #[test]
    fn accepts_an_http_1_0_status_line() {
        let head = b"HTTP/1.0 206 Partial Content\r\nContent-Length: 3\r\n\r\n";
        assert_eq!(parse_head(head, 32).unwrap().status, 206);
    }

    #[test]
    fn host_header_omits_only_the_scheme_default_port() {
        assert_eq!(host_header_for("cdn.example", 80, false), "cdn.example");
        assert_eq!(host_header_for("cdn.example", 443, true), "cdn.example");
        assert_eq!(
            host_header_for("cdn.example", 8080, false),
            "cdn.example:8080"
        );
        assert_eq!(
            host_header_for("cdn.example", 443, false),
            "cdn.example:443"
        );
        assert_eq!(host_header_for("cdn.example", 80, true), "cdn.example:80");
    }
}
