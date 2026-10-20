use sc_cdn::{
    AddressPolicy, AuthPlacement, CandidateAuthorization, CdnCandidate, CdnClient, CdnConfig,
    CdnError, DepotAccess, HttpClient, HttpError, HttpRequest, HttpResponse,
    NoAuthorizationRefresh, ProxyPolicy, Secret, TimeoutPolicy, TrustProvider,
};
use sc_transport::{
    BodyLimits, ByteSource, CandidateSelector, ChunkCandidate, Header, RequestDeadlines, Response,
    ResponseError, RetryClass, RetryFailure,
};
use sc_types::{AppId, ChunkId, DepotId, ManifestId};
use std::collections::VecDeque;
use std::env;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::{Duration, Instant};

const MAX_WIRE_HEADER_BYTES: usize = 64 * 1024;
const READ_BUFFER_BYTES: usize = 1024;
const ALLOWED_REQUEST_HOSTS: &[&str] = &[
    "success.test",
    "chunked.test",
    "truncation.test",
    "wrong-length.test",
    "temporary.test",
    "missing.test",
    "rate-limited.test",
    "delayed-headers.test",
    "first-byte.test",
    "body-stall.test",
    "range.test",
    "redirect.test",
    "unbound.test",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LoopbackOrigin {
    address: SocketAddrV4,
}

impl LoopbackOrigin {
    fn parse(value: &str) -> Result<Self, String> {
        let authority = value
            .strip_prefix("http://")
            .ok_or_else(|| "origin must use http://".to_owned())?;
        if authority.contains(['/', '?', '#', '@']) {
            return Err("origin must contain only a loopback address and port".to_owned());
        }
        let (host, port) = authority
            .split_once(':')
            .ok_or_else(|| "origin must include a port".to_owned())?;
        if host != "127.0.0.1" {
            return Err("origin host must be 127.0.0.1".to_owned());
        }
        let port = port
            .parse::<u16>()
            .map_err(|_| "origin port must be an integer from 1 through 65535".to_owned())?;
        if port == 0 {
            return Err("origin port must be non-zero".to_owned());
        }
        Ok(Self {
            address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
        })
    }
}

#[derive(Debug)]
struct BodyReadError;

impl fmt::Display for BodyReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("preloaded HTTP body failed")
    }
}

#[derive(Debug)]
struct TcpBody {
    chunks: VecDeque<Vec<u8>>,
}

impl ByteSource for TcpBody {
    type Error = BodyReadError;

    fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, Self::Error> {
        Ok(self.chunks.pop_front())
    }
}

#[derive(Debug)]
struct TcpHttpClient {
    origin: LoopbackOrigin,
}

impl TcpHttpClient {
    fn new(origin: LoopbackOrigin) -> Self {
        Self { origin }
    }
}

struct FaultRouteClient {
    inner: TcpHttpClient,
    initial_path: &'static str,
    requests: usize,
}

impl FaultRouteClient {
    fn new(origin: LoopbackOrigin, initial_path: &'static str) -> Self {
        Self {
            inner: TcpHttpClient::new(origin),
            initial_path,
            requests: 0,
        }
    }
}

impl HttpClient for FaultRouteClient {
    type Body = TcpBody;

    fn get(&mut self, request: &HttpRequest) -> Result<HttpResponse<Self::Body>, HttpError> {
        self.requests += 1;
        let mut routed = request.clone();
        if request.url.contains("/depot/") {
            routed.url = format!("https://redirect.test{}", self.initial_path);
        }
        // The loopback fault transport proves redirect sequencing; candidate-token rebinding is asserted in
        // sc-cdn's unit seam and secrets are never forwarded to this plain local fixture.
        routed.authorization = None;
        self.inner.get(&routed)
    }
}

impl HttpClient for TcpHttpClient {
    type Body = TcpBody;

    fn get(&mut self, request: &HttpRequest) -> Result<HttpResponse<Self::Body>, HttpError> {
        let path = parse_request_url(&request.url)?;
        if request.proxy != ProxyPolicy::Direct || request.authorization.is_some() {
            return Err(HttpError::Other);
        }

        let started = Instant::now();
        let total_deadline = deadline(started, request.deadlines.total)?;
        let connect_deadline = deadline(started, request.deadlines.connect)?.min(total_deadline);
        let connect_timeout = remaining(connect_deadline).ok_or(HttpError::ConnectTimeout)?;
        let mut stream = TcpStream::connect_timeout(&self.origin.address.into(), connect_timeout)
            .map_err(|error| map_io_error(error, HttpError::ConnectTimeout))?;
        stream.set_nodelay(true).map_err(|_| HttpError::Other)?;

        let range_header = request
            .range
            .map(|range| format!("Range: bytes={}-{}\r\n", range.start, range.end))
            .unwrap_or_default();
        let wire_request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nAccept: */*\r\n{range_header}\r\n",
            self.origin.address.port()
        );
        set_write_timeout(&stream, total_deadline)?;
        stream
            .write_all(wire_request.as_bytes())
            .map_err(|error| map_io_error(error, HttpError::TotalDeadlineExceeded))?;

        let headers_deadline = deadline(started, request.deadlines.headers)?.min(total_deadline);
        let (head, initial_body) = read_headers(&mut stream, headers_deadline, total_deadline)?;
        let ParsedHead {
            status,
            headers,
            declared_length,
            chunked,
        } = parse_head(&head)?;
        let body = read_body(
            &mut stream,
            initial_body,
            declared_length,
            chunked,
            started,
            total_deadline,
            request.deadlines,
            request.body_limits,
        )?;
        Response::new(
            status,
            headers,
            TcpBody {
                chunks: body.into(),
            },
            declared_length,
            request.body_limits,
        )
        .map_err(|_| HttpError::Other)
    }
}

fn parse_request_url(url: &str) -> Result<&str, HttpError> {
    let rest = url.strip_prefix("https://").ok_or(HttpError::Other)?;
    let slash = rest.find('/').ok_or(HttpError::Other)?;
    let host = &rest[..slash];
    if !ALLOWED_REQUEST_HOSTS.contains(&host) {
        return Err(HttpError::Other);
    }
    let path = &rest[slash..];
    if path.contains(['\r', '\n', '#']) || !path.is_ascii() {
        return Err(HttpError::Other);
    }
    Ok(path)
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

fn map_read_error(
    error: io::Error,
    phase_deadline: Instant,
    total_deadline: Instant,
    phase_error: HttpError,
) -> HttpError {
    let timeout_error = if total_deadline <= phase_deadline {
        HttpError::TotalDeadlineExceeded
    } else {
        phase_error
    };
    map_io_error(error, timeout_error)
}

fn read_headers(
    stream: &mut TcpStream,
    headers_deadline: Instant,
    total_deadline: Instant,
) -> Result<(Vec<u8>, Vec<u8>), HttpError> {
    let mut received = Vec::new();
    let mut buffer = [0_u8; READ_BUFFER_BYTES];
    loop {
        set_read_timeout(
            stream,
            headers_deadline,
            total_deadline,
            HttpError::HeadersTimeout,
        )?;
        let count = stream.read(&mut buffer).map_err(|error| {
            map_read_error(
                error,
                headers_deadline,
                total_deadline,
                HttpError::HeadersTimeout,
            )
        })?;
        if count == 0 {
            return Err(HttpError::ConnectionClosed);
        }
        received.extend_from_slice(&buffer[..count]);
        if received.len() > MAX_WIRE_HEADER_BYTES {
            return Err(HttpError::Other);
        }
        if let Some(index) = find_bytes(&received, b"\r\n\r\n") {
            let body_start = index.checked_add(4).ok_or(HttpError::Other)?;
            return Ok((received[..index].to_vec(), received[body_start..].to_vec()));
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

fn parse_head(bytes: &[u8]) -> Result<ParsedHead, HttpError> {
    let text = std::str::from_utf8(bytes).map_err(|_| HttpError::Other)?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or(HttpError::Other)?;
    let mut status_parts = status_line.split_whitespace();
    if status_parts.next() != Some("HTTP/1.1") {
        return Err(HttpError::Other);
    }
    let status = status_parts
        .next()
        .ok_or(HttpError::Other)?
        .parse::<u16>()
        .map_err(|_| HttpError::Other)?;
    let mut headers = Vec::new();
    let mut declared_length = None;
    let mut chunked = false;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(HttpError::Other)?;
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("content-length") {
            if declared_length.is_some() {
                return Err(HttpError::Other);
            }
            declared_length = Some(value.parse::<u64>().map_err(|_| HttpError::Other)?);
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.eq_ignore_ascii_case("chunked") {
                return Err(HttpError::Other);
            }
            chunked = true;
        }
        headers.push(Header::new(name, value).map_err(|_| HttpError::Other)?);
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
    stream: &mut TcpStream,
    initial: Vec<u8>,
    declared_length: Option<u64>,
    chunked: bool,
    started: Instant,
    total_deadline: Instant,
    deadlines: RequestDeadlines,
    limits: BodyLimits,
) -> Result<Vec<Vec<u8>>, HttpError> {
    let first_byte_deadline = deadline(started, deadlines.first_byte)?;
    let mut wire_chunks = Vec::new();
    let mut wire_bytes = u64::try_from(initial.len()).map_err(|_| HttpError::Other)?;
    if !initial.is_empty() {
        wire_chunks.push(initial);
    }
    if declared_length == Some(0) {
        return Ok(Vec::new());
    }

    let wire_limit = limits
        .max_body_bytes
        .checked_mul(2)
        .and_then(|value| value.checked_add(1024))
        .ok_or(HttpError::Other)?;
    let mut buffer = [0_u8; READ_BUFFER_BYTES];
    loop {
        let (phase_deadline, phase_error) = if wire_chunks.is_empty() {
            (first_byte_deadline, HttpError::FirstByteTimeout)
        } else {
            (
                deadline(Instant::now(), deadlines.no_progress)?,
                HttpError::NoProgressTimeout,
            )
        };
        set_read_timeout(stream, phase_deadline, total_deadline, phase_error)?;
        let count = stream
            .read(&mut buffer)
            .map_err(|error| map_read_error(error, phase_deadline, total_deadline, phase_error))?;
        if count == 0 {
            break;
        }
        wire_bytes = wire_bytes
            .checked_add(u64::try_from(count).map_err(|_| HttpError::Other)?)
            .ok_or(HttpError::Other)?;
        if wire_bytes > wire_limit {
            return Err(HttpError::Other);
        }
        wire_chunks.push(buffer[..count].to_vec());
    }

    if chunked {
        decode_chunked(wire_chunks, limits)
    } else {
        Ok(wire_chunks)
    }
}

fn decode_chunked(
    wire_chunks: Vec<Vec<u8>>,
    limits: BodyLimits,
) -> Result<Vec<Vec<u8>>, HttpError> {
    let wire: Vec<u8> = wire_chunks.into_iter().flatten().collect();
    let mut cursor = 0_usize;
    let mut decoded = Vec::new();
    let mut total = 0_u64;
    loop {
        let relative_end =
            find_bytes(&wire[cursor..], b"\r\n").ok_or(HttpError::ConnectionClosed)?;
        let line_end = cursor.checked_add(relative_end).ok_or(HttpError::Other)?;
        let size_text =
            std::str::from_utf8(&wire[cursor..line_end]).map_err(|_| HttpError::Other)?;
        if size_text.is_empty() || size_text.contains(';') {
            return Err(HttpError::Other);
        }
        let size = u64::from_str_radix(size_text, 16).map_err(|_| HttpError::Other)?;
        cursor = line_end.checked_add(2).ok_or(HttpError::Other)?;
        if size == 0 {
            if wire.get(cursor..cursor.checked_add(2).ok_or(HttpError::Other)?) != Some(b"\r\n")
                || cursor.checked_add(2).ok_or(HttpError::Other)? != wire.len()
            {
                return Err(HttpError::Other);
            }
            return Ok(decoded);
        }
        if size > limits.max_chunk_bytes {
            return Err(HttpError::Other);
        }
        total = total.checked_add(size).ok_or(HttpError::Other)?;
        if total > limits.max_body_bytes {
            return Err(HttpError::Other);
        }
        let size = usize::try_from(size).map_err(|_| HttpError::Other)?;
        let data_end = cursor.checked_add(size).ok_or(HttpError::Other)?;
        let suffix_end = data_end.checked_add(2).ok_or(HttpError::Other)?;
        if wire.get(data_end..suffix_end) != Some(b"\r\n") {
            return Err(HttpError::ConnectionClosed);
        }
        decoded.push(wire[cursor..data_end].to_vec());
        cursor = suffix_end;
    }
}

fn request(url: &str, deadlines: RequestDeadlines) -> HttpRequest {
    request_with_range(url, deadlines, None)
}

fn request_with_range(
    url: &str,
    deadlines: RequestDeadlines,
    range: Option<sc_cdn::ByteRange>,
) -> HttpRequest {
    HttpRequest {
        url: url.to_owned(),
        request_authority: url
            .split_once("://")
            .and_then(|(_, remainder)| remainder.split('/').next())
            .and_then(|authority| authority.split(':').next())
            .unwrap_or_default()
            .to_owned(),
        authorization: None,
        // This harness is the ordinary client: no diagnostic override, the address is the loopback name it
        // was given, and the one-shot request closes its connection.
        omit_connection_close: false,
        user_agent_override: None,
        prefer_ipv4: false,
        address_override: None,
        proxy: ProxyPolicy::Direct,
        // The fault server is deliberately on the loopback interface, so this request opts out of the
        // public-address policy a directory-derived candidate is held to.
        must_be_public: false,
        trust_profile: "http-fault-loopback".to_owned(),
        deadlines,
        body_limits: BodyLimits {
            max_headers: 32,
            max_header_name_bytes: 128,
            max_header_value_bytes: 1024,
            max_body_bytes: 4096,
            max_chunk_bytes: 1024,
        },
        range,
        cancellation: None,
    }
}

fn generous_deadlines() -> RequestDeadlines {
    RequestDeadlines {
        connect: Duration::from_millis(300),
        headers: Duration::from_millis(500),
        first_byte: Duration::from_millis(700),
        no_progress: Duration::from_millis(300),
        total: Duration::from_secs(2),
    }
}

fn collect(mut response: HttpResponse<TcpBody>) -> Result<Vec<u8>, ResponseError> {
    let mut output = Vec::new();
    while let Some(chunk) = response.body().read_chunk()? {
        output.extend_from_slice(&chunk);
    }
    Ok(output)
}

fn expect(condition: bool, message: &str) -> Result<(), String> {
    condition.then_some(()).ok_or_else(|| message.to_owned())
}

#[derive(Debug)]
struct FaultTrust;

impl TrustProvider for FaultTrust {
    fn profile_id(&self) -> &str {
        "http-fault-loopback"
    }
}

fn redirect_access() -> DepotAccess {
    let candidate = CdnCandidate::new("redirect", "redirect.test", "", 0).unwrap();
    DepotAccess {
        app_id: AppId::new(10),
        depot_id: DepotId::new(20),
        manifest_id: ManifestId::new(30),
        depot_key: [7; 32],
        manifest_request_code: 40,
        candidates: vec![candidate],
        candidate_authorizations: vec![CandidateAuthorization::new(
            "redirect",
            Some(Secret::new("synthetic-loopback-token").unwrap()),
            Some(1_000),
        )
        .unwrap()],
    }
}

fn redirect_config() -> CdnConfig {
    CdnConfig {
        address_policy: AddressPolicy::Any,
        body_limits: BodyLimits {
            max_body_bytes: 4096,
            max_chunk_bytes: 4096,
            ..BodyLimits::default()
        },
        timeouts: TimeoutPolicy {
            connect: Duration::from_millis(300),
            headers: Duration::from_millis(500),
            first_byte: Duration::from_millis(700),
            no_progress: Duration::from_millis(300),
            total_base: Duration::from_secs(1),
            minimum_throughput_bytes_per_second: 1,
            total_slack: Duration::from_secs(1),
        },
        proxy: ProxyPolicy::Direct,
        observed_throughput_bytes_per_second: 1,
        use_chunk_ranges: false,
        auth_placement: AuthPlacement::Header,
        omit_connection_close: false,
        user_agent_override: None,
        prefer_ipv4: false,
        address_override: None,
        cancellation: None,
    }
}

fn redirect_client(
    origin: LoopbackOrigin,
    path: &'static str,
) -> CdnClient<FaultRouteClient, FaultTrust, NoAuthorizationRefresh> {
    CdnClient::new(
        FaultRouteClient::new(origin, path),
        FaultTrust,
        NoAuthorizationRefresh,
        redirect_access(),
        redirect_config(),
    )
    .unwrap()
}

fn run(origin: LoopbackOrigin) -> Result<(), String> {
    let redirect_body = b"fault-harness-success\n";
    for path in ["/redirect-to-success", "/relative-redirect"] {
        let body = redirect_client(origin, path)
            .fetch_chunk(
                ChunkId::from_bytes([1; 20]),
                u64::try_from(redirect_body.len()).unwrap(),
            )
            .map_err(|error| format!("redirect {path} failed: {error}"))?;
        expect(body == redirect_body, "redirect body differed")?;
    }
    for path in [
        "/redirect-loop-a",
        "/redirect-http-downgrade",
        "/redirect-unbound-host",
    ] {
        let error = redirect_client(origin, path)
            .fetch_chunk(
                ChunkId::from_bytes([1; 20]),
                u64::try_from(redirect_body.len()).unwrap(),
            )
            .expect_err("unsafe redirect unexpectedly succeeded");
        expect(
            matches!(error, CdnError::RedirectRefused { .. }),
            "unsafe redirect was not classified as refused",
        )?;
        expect(
            !error.to_string().contains("synthetic-loopback-token"),
            "redirect diagnostic exposed authorization",
        )?;
    }

    let mut client = TcpHttpClient::new(origin);
    let success = client
        .get(&request(
            "https://success.test/success",
            generous_deadlines(),
        ))
        .map_err(|error| format!("success request failed: {error:?}"))?;
    expect(success.status() == 200, "success status was not 200")?;
    expect(
        collect(success).map_err(|error| error.to_string())? == b"fault-harness-success\n",
        "success body differed",
    )?;

    let chunked = client
        .get(&request(
            "https://chunked.test/chunked",
            generous_deadlines(),
        ))
        .map_err(|error| format!("chunked request failed: {error:?}"))?;
    expect(
        collect(chunked).map_err(|error| error.to_string())? == b"chunk-00|chunk-01|chunk-02\n",
        "chunked body was not assembled",
    )?;

    let truncation = client.get(&request(
        "https://truncation.test/truncation",
        generous_deadlines(),
    ));
    let truncation_rejected = match truncation {
        Err(HttpError::ConnectionClosed | HttpError::ConnectionReset) => true,
        Ok(response) => matches!(collect(response), Err(ResponseError::BodyTruncated { .. })),
        Err(_) => false,
    };
    expect(
        truncation_rejected,
        "truncation was not rejected by transport or sc-transport framing",
    )?;

    let wrong_length = client
        .get(&request(
            "https://wrong-length.test/wrong-content-length",
            generous_deadlines(),
        ))
        .map_err(|error| format!("wrong-length transport failed unexpectedly: {error:?}"))?;
    expect(
        matches!(
            collect(wrong_length),
            Err(ResponseError::BodyTruncated { .. })
        ),
        "wrong content length was not rejected by sc-transport",
    )?;

    let mut selector = CandidateSelector::new(
        vec![
            ChunkCandidate::new("https://temporary.test/status?code=503", 0),
            ChunkCandidate::new("https://success.test/success", 1),
        ],
        1,
    )
    .map_err(|error| error.to_string())?;
    let first = selector
        .next()
        .ok_or("no first candidate")?
        .key()
        .to_owned();
    let temporary = client
        .get(&request(&first, generous_deadlines()))
        .map_err(|error| format!("temporary status request failed: {error:?}"))?;
    let failure = RetryFailure::from_status(temporary.status()).ok_or("503 was not classified")?;
    expect(
        failure.class() == RetryClass::FailoverCandidate,
        "503 did not request candidate failover",
    )?;
    selector
        .record_failure(&first, failure)
        .map_err(|error| error.to_string())?;
    let second = selector
        .next()
        .ok_or("no failover candidate")?
        .key()
        .to_owned();
    expect(
        second.contains("success.test"),
        "selector did not fail over",
    )?;
    let failover = client
        .get(&request(&second, generous_deadlines()))
        .map_err(|error| format!("failover request failed: {error:?}"))?;
    expect(failover.status() == 200, "failover did not succeed")?;

    let rate_limited = client
        .get(&request(
            "https://rate-limited.test/status?code=429",
            generous_deadlines(),
        ))
        .map_err(|error| format!("429 status request failed: {error:?}"))?;
    expect(
        RetryFailure::from_status(rate_limited.status()).map(RetryFailure::class)
            == Some(RetryClass::RetrySameCandidate),
        "429 retry classification changed",
    )?;

    let missing = client
        .get(&request(
            "https://missing.test/status?code=404",
            generous_deadlines(),
        ))
        .map_err(|error| format!("404 status request failed: {error:?}"))?;
    expect(
        RetryFailure::from_status(missing.status()).map(RetryFailure::class)
            == Some(RetryClass::Permanent),
        "404 retry classification changed",
    )?;

    let ranged = client
        .get(&request_with_range(
            "https://range.test/range",
            generous_deadlines(),
            Some(sc_cdn::ByteRange::new(0, 2).map_err(|error| error.to_string())?),
        ))
        .map_err(|error| format!("range request failed: {error:?}"))?;
    expect(ranged.status() == 206, "range status was not 206")?;
    expect(
        collect(ranged).map_err(|error| error.to_string())? == b"raw",
        "range body differed",
    )?;

    let mut headers_timeout = generous_deadlines();
    headers_timeout.headers = Duration::from_millis(35);
    expect(
        matches!(
            client.get(&request(
                "https://delayed-headers.test/delayed-headers",
                headers_timeout,
            )),
            Err(HttpError::HeadersTimeout)
        ),
        "delayed headers did not produce HeadersTimeout",
    )?;

    let mut first_byte_timeout = generous_deadlines();
    first_byte_timeout.first_byte = Duration::from_millis(35);
    expect(
        matches!(
            client.get(&request(
                "https://first-byte.test/delayed-first-byte",
                first_byte_timeout,
            )),
            Err(HttpError::FirstByteTimeout)
        ),
        "delayed first byte did not produce FirstByteTimeout",
    )?;

    let mut no_progress_timeout = generous_deadlines();
    no_progress_timeout.no_progress = Duration::from_millis(35);
    expect(
        matches!(
            client.get(&request(
                "https://body-stall.test/body-stall",
                no_progress_timeout,
            )),
            Err(HttpError::NoProgressTimeout)
        ),
        "body stall did not produce NoProgressTimeout",
    )?;

    println!("Rust HTTP fault client passed all loopback scenarios");
    Ok(())
}

fn main() {
    let result = (|| {
        let argument = env::args().nth(1);
        let value = match argument {
            Some(value) => value,
            None => env::var("SC_HTTP_FAULT_ORIGIN").map_err(|_| {
                "pass the loopback origin as argv[1] or SC_HTTP_FAULT_ORIGIN".to_owned()
            })?,
        };
        let origin = LoopbackOrigin::parse(&value)?;
        run(origin)
    })();
    if let Err(error) = result {
        eprintln!("HTTP fault client failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_accepts_only_numeric_ipv4_loopback_http() {
        assert!(LoopbackOrigin::parse("http://127.0.0.1:43127").is_ok());
        for value in [
            "https://127.0.0.1:43127",
            "http://localhost:43127",
            "http://127.0.0.2:43127",
            "http://127.0.0.1:0",
            "http://127.0.0.1:43127/path",
            "http://user@127.0.0.1:43127",
            "http://example.com:80",
        ] {
            assert!(LoopbackOrigin::parse(value).is_err(), "accepted {value}");
        }
    }

    #[test]
    fn request_urls_accept_only_fixed_synthetic_https_hosts() {
        assert_eq!(
            parse_request_url("https://success.test/success"),
            Ok("/success")
        );
        for value in [
            "http://success.test/success",
            "https://store.steampowered.com/",
            "https://example.com/",
            "https://success.test:443/success",
            "https://success.test/success\r\nInjected: true",
        ] {
            assert_eq!(parse_request_url(value), Err(HttpError::Other));
        }
    }
}
