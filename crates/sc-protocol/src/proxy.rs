//! A host-supplied HTTP proxy for the CM transport.
//!
//! Some networks do not pass Steam CM traffic directly, and the platform that owns the network already knows
//! the endpoint that works. The proxy endpoint therefore arrives from the host exactly like a CM candidate
//! does: the SDK never reads proxy environment variables and never guesses an endpoint, because a proxy
//! chosen without the operator's knowledge changes which network path a session takes and hides that from
//! the caller.
//!
//! Only the TLS and WebSocket CM transports use this, and only after the socket is connected: the proxy sees
//! a `CONNECT` for the CM authority, and every byte after that is the same TLS record the origin would have
//! seen. The optional authorization is a value the host obtained from its own secure store; it is written to
//! exactly one request header and never logged, echoed in a diagnostic, or retained in a durable artifact.

use std::fmt;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(test)]
use tokio::net::TcpStream;
use tokio::time::timeout;

pub use sc_transport::ProxyScheme;

/// Maximum bytes of a proxy response head this client will read.
pub const MAX_PROXY_RESPONSE_BYTES: usize = 8 * 1024;

/// A rejected proxy endpoint description.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxyEndpointError {
    /// The proxy host is empty.
    EmptyHost,
    /// The proxy host is longer than a DNS name can be.
    HostTooLong,
    /// The proxy host carries a control byte, whitespace, or a URL delimiter.
    InvalidHost,
    /// The proxy port is zero.
    InvalidPort,
    /// The authorization value is empty or could inject a header.
    InvalidAuthorization,
    /// The endpoint URI has an unsupported scheme, credentials, path/query/fragment, or malformed authority.
    InvalidEndpoint,
}

/// A transport-level proxy failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxyTunnelError {
    /// The tunnel request could not be written before the deadline.
    WriteTimeout,
    /// The proxy response could not be read before the deadline.
    ReadTimeout,
    /// The proxy answered a status outside the 2xx range.
    Rejected,
    /// The proxy answered a head this client could not accept.
    Malformed,
    /// TLS to an HTTPS proxy failed verification or handshake.
    TlsRejected,
}

/// A host-supplied HTTP proxy endpoint.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyEndpoint {
    scheme: ProxyScheme,
    host: String,
    port: u16,
    authorization: Option<String>,
}

impl ProxyEndpoint {
    /// Creates a legacy cleartext HTTP proxy endpoint from a host and port.
    pub fn new(host: impl Into<String>, port: u16) -> Result<Self, ProxyEndpointError> {
        Self::with_scheme(ProxyScheme::Http, host, port)
    }

    /// Creates an endpoint with an explicit proxy protocol.
    pub fn with_scheme(
        scheme: ProxyScheme,
        host: impl Into<String>,
        port: u16,
    ) -> Result<Self, ProxyEndpointError> {
        let host = host.into();
        if host.is_empty() {
            return Err(ProxyEndpointError::EmptyHost);
        }
        if host.len() > 253 {
            return Err(ProxyEndpointError::HostTooLong);
        }
        if host.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '/' | '\\' | '?' | '#' | '@')
        }) {
            return Err(ProxyEndpointError::InvalidHost);
        }
        if port == 0 {
            return Err(ProxyEndpointError::InvalidPort);
        }
        Ok(Self {
            scheme,
            host,
            port,
            authorization: None,
        })
    }

    /// Parses `http://`, `https://`, `socks://`, or `socks5://` without credentials.
    ///
    /// A legacy `host:port` value remains an HTTP proxy. A proxy URI must contain only an authority; userinfo,
    /// paths, queries, and fragments are rejected. `socks://` is explicitly an alias for SOCKS5.
    pub fn parse(value: &str) -> Result<Self, ProxyEndpointError> {
        let value = value.trim();
        let (scheme, authority) = match value.split_once("://") {
            Some(("http", authority)) => (ProxyScheme::Http, authority),
            Some(("https", authority)) => (ProxyScheme::Https, authority),
            Some(("socks", authority) | ("socks5", authority)) => (ProxyScheme::Socks5, authority),
            Some(_) => return Err(ProxyEndpointError::InvalidEndpoint),
            None => (ProxyScheme::Http, value),
        };
        if authority.is_empty()
            || authority.contains(['@', '/', '?', '#'])
            || authority.chars().any(char::is_whitespace)
        {
            return Err(ProxyEndpointError::InvalidEndpoint);
        }
        let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
            let (host, port) = rest
                .split_once("]:")
                .ok_or(ProxyEndpointError::InvalidEndpoint)?;
            (host, port)
        } else {
            authority
                .rsplit_once(':')
                .ok_or(ProxyEndpointError::InvalidEndpoint)?
        };
        let port = port
            .parse::<u16>()
            .map_err(|_| ProxyEndpointError::InvalidEndpoint)?;
        Self::with_scheme(scheme, host.to_owned(), port)
    }

    /// Attaches a `Proxy-Authorization` header value, for an HTTP proxy that requires one.
    ///
    /// The value is opaque to this crate: the caller decides whether it is `Basic …` or another scheme.
    pub fn with_authorization(
        mut self,
        value: impl Into<String>,
    ) -> Result<Self, ProxyEndpointError> {
        let value = value.into();
        if self.scheme == ProxyScheme::Socks5
            || value.is_empty()
            || value
                .bytes()
                .any(|byte| byte == 0 || byte == b'\r' || byte == b'\n')
        {
            return Err(ProxyEndpointError::InvalidAuthorization);
        }
        self.authorization = Some(value);
        Ok(self)
    }

    /// Returns the selected proxy protocol.
    pub const fn scheme(&self) -> ProxyScheme {
        self.scheme
    }

    /// Returns the proxy host without resolving it.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Returns the proxy port.
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Reports whether an authorization header will be sent, without exposing it.
    pub const fn has_authorization(&self) -> bool {
        self.authorization.is_some()
    }

    fn authorization(&self) -> Option<&str> {
        self.authorization.as_deref()
    }
}

impl fmt::Debug for ProxyEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProxyEndpoint")
            .field("scheme", &self.scheme)
            .field("host", &self.host)
            .field("port", &self.port)
            .field(
                "authorization",
                &if self.authorization.is_some() {
                    "[REDACTED]"
                } else {
                    "none"
                },
            )
            .finish()
    }
}

/// Builds the tunnel request one proxy receives for a CM authority.
fn tunnel_request(target_authority: &str, authorization: Option<&str>) -> String {
    let mut request =
        format!("CONNECT {target_authority} HTTP/1.1\r\nHost: {target_authority}\r\n");
    if let Some(value) = authorization {
        request.push_str("Proxy-Authorization: ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("Proxy-Connection: keep-alive\r\n\r\n");
    request
}

/// Parses a proxy response head and reports whether the tunnel was established.
fn tunnel_status(head: &[u8]) -> Result<(), ProxyTunnelError> {
    let text = std::str::from_utf8(head).map_err(|_| ProxyTunnelError::Malformed)?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or(ProxyTunnelError::Malformed)?;
    let mut parts = status_line.split(' ');
    let version = parts.next().ok_or(ProxyTunnelError::Malformed)?;
    if !version.starts_with("HTTP/") {
        return Err(ProxyTunnelError::Malformed);
    }
    let code = parts
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or(ProxyTunnelError::Malformed)?;
    if !(200..300).contains(&code) {
        return Err(ProxyTunnelError::Rejected);
    }
    Ok(())
}

/// Opens a `CONNECT` tunnel to `target_authority` over an already-connected proxy socket.
///
/// The response head is read before this returns, so a proxy that refuses the tunnel is reported as a proxy
/// failure rather than as a TLS failure later.
pub(crate) async fn open_tunnel<S>(
    stream: &mut S,
    target_authority: &str,
    proxy: &ProxyEndpoint,
    write_timeout: Duration,
    read_timeout: Duration,
) -> Result<(), ProxyTunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let request = tunnel_request(target_authority, proxy.authorization());
    match timeout(write_timeout, stream.write_all(request.as_bytes())).await {
        Err(_) => return Err(ProxyTunnelError::WriteTimeout),
        Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
        Ok(Ok(())) => {}
    }
    match timeout(write_timeout, stream.flush()).await {
        Err(_) => return Err(ProxyTunnelError::WriteTimeout),
        Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
        Ok(Ok(())) => {}
    }
    let mut head = Vec::with_capacity(256);
    let mut byte = [0_u8; 1];
    loop {
        if head.len() >= MAX_PROXY_RESPONSE_BYTES {
            return Err(ProxyTunnelError::Malformed);
        }
        match timeout(read_timeout, stream.read(&mut byte)).await {
            Err(_) => return Err(ProxyTunnelError::ReadTimeout),
            Ok(Err(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(ProxyTunnelError::Malformed);
            }
            Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
            Ok(Ok(0)) => return Err(ProxyTunnelError::Malformed),
            Ok(Ok(_)) => {
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
        }
    }
    tunnel_status(&head)
}

/// Opens a credentialless SOCKS5 CONNECT using a domain-name target.
///
/// Domain-name form (`ATYP=3`) deliberately leaves target DNS to the proxy. The proxy endpoint itself is
/// resolved locally so the SDK can connect to it. No username/password negotiation is offered.
pub(crate) async fn open_socks5_tunnel<S>(
    stream: &mut S,
    target_host: &str,
    target_port: u16,
    write_timeout: Duration,
    read_timeout: Duration,
) -> Result<(), ProxyTunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let host = target_host.as_bytes();
    if host.is_empty() || host.len() > u8::MAX as usize || target_port == 0 {
        return Err(ProxyTunnelError::Malformed);
    }
    match timeout(write_timeout, stream.write_all(&[5, 1, 0])).await {
        Err(_) => return Err(ProxyTunnelError::WriteTimeout),
        Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
        Ok(Ok(())) => {}
    }
    let mut method = [0_u8; 2];
    match timeout(read_timeout, stream.read_exact(&mut method)).await {
        Err(_) => return Err(ProxyTunnelError::ReadTimeout),
        Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
        Ok(Ok(_)) => {}
    }
    if method != [5, 0] {
        return Err(ProxyTunnelError::Rejected);
    }
    let mut request = Vec::with_capacity(7 + host.len());
    request.extend_from_slice(&[5, 1, 0, 3, host.len() as u8]);
    request.extend_from_slice(host);
    request.extend_from_slice(&target_port.to_be_bytes());
    match timeout(write_timeout, stream.write_all(&request)).await {
        Err(_) => return Err(ProxyTunnelError::WriteTimeout),
        Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
        Ok(Ok(())) => {}
    }
    let mut head = [0_u8; 4];
    match timeout(read_timeout, stream.read_exact(&mut head)).await {
        Err(_) => return Err(ProxyTunnelError::ReadTimeout),
        Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
        Ok(Ok(_)) => {}
    }
    if head[0] != 5 || head[2] != 0 {
        return Err(ProxyTunnelError::Malformed);
    }
    if head[1] != 0 {
        return Err(ProxyTunnelError::Rejected);
    }
    let tail = match head[3] {
        1 => 4 + 2,
        4 => 16 + 2,
        3 => {
            let mut length = [0_u8; 1];
            match timeout(read_timeout, stream.read_exact(&mut length)).await {
                Err(_) => return Err(ProxyTunnelError::ReadTimeout),
                Ok(Err(_)) => return Err(ProxyTunnelError::Malformed),
                Ok(Ok(_)) => {}
            }
            usize::from(length[0]) + 2
        }
        _ => return Err(ProxyTunnelError::Malformed),
    };
    let mut ignored = vec![0_u8; tail];
    match timeout(read_timeout, stream.read_exact(&mut ignored)).await {
        Err(_) => Err(ProxyTunnelError::ReadTimeout),
        Ok(Err(_)) => Err(ProxyTunnelError::Malformed),
        Ok(Ok(_)) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_proxy_endpoint_parsing_accepts_supported_schemes_and_legacy_http() {
        let cases = [
            (
                "proxy.example:8080",
                ProxyScheme::Http,
                "proxy.example",
                8080,
            ),
            (
                "http://proxy.example:8080",
                ProxyScheme::Http,
                "proxy.example",
                8080,
            ),
            (
                "https://proxy.example:8443",
                ProxyScheme::Https,
                "proxy.example",
                8443,
            ),
            (
                "socks://proxy.example:1080",
                ProxyScheme::Socks5,
                "proxy.example",
                1080,
            ),
            (
                "socks5://proxy.example:1081",
                ProxyScheme::Socks5,
                "proxy.example",
                1081,
            ),
        ];
        for (text, scheme, host, port) in cases {
            let endpoint = ProxyEndpoint::parse(text).expect("supported proxy endpoint");
            assert_eq!(endpoint.scheme(), scheme);
            assert_eq!(endpoint.host(), host);
            assert_eq!(endpoint.port(), port);
        }
    }

    #[test]
    fn public_proxy_endpoint_parsing_rejects_credentials_and_url_tail() {
        for text in [
            "http://user:pass@proxy.example:8080",
            "socks5://user@proxy.example:1080",
            "https://proxy.example:8443/path",
            "http://proxy.example:8080?x=1",
            "ftp://proxy.example:21",
        ] {
            assert_eq!(
                ProxyEndpoint::parse(text),
                Err(ProxyEndpointError::InvalidEndpoint),
                "{text}"
            );
        }
    }

    #[test]
    fn a_proxy_endpoint_rejects_a_description_that_could_not_be_a_host() {
        assert_eq!(
            ProxyEndpoint::new("", 8080),
            Err(ProxyEndpointError::EmptyHost)
        );
        assert_eq!(
            ProxyEndpoint::new("a b", 8080),
            Err(ProxyEndpointError::InvalidHost)
        );
        assert_eq!(
            ProxyEndpoint::new("proxy/1", 8080),
            Err(ProxyEndpointError::InvalidHost)
        );
        assert_eq!(
            ProxyEndpoint::new("proxy", 0),
            Err(ProxyEndpointError::InvalidPort)
        );
        assert!(ProxyEndpoint::new("127.0.0.1", 8080).is_ok());
    }

    #[test]
    fn an_authorization_value_cannot_inject_a_header() {
        let endpoint = ProxyEndpoint::new("127.0.0.1", 8080).expect("endpoint");
        assert_eq!(
            endpoint.clone().with_authorization(""),
            Err(ProxyEndpointError::InvalidAuthorization)
        );
        assert_eq!(
            endpoint.clone().with_authorization("Basic a\r\nX: y"),
            Err(ProxyEndpointError::InvalidAuthorization)
        );
        let authorized = endpoint
            .with_authorization("Basic dXNlcjpwYXNz")
            .expect("authorization");
        assert!(authorized.has_authorization());
        assert!(!format!("{authorized:?}").contains("dXNlcjpwYXNz"));
    }

    #[test]
    fn the_tunnel_request_carries_the_authority_and_only_a_supplied_authorization() {
        let plain = tunnel_request("cm.example:27017", None);
        assert!(plain.starts_with("CONNECT cm.example:27017 HTTP/1.1\r\n"));
        assert!(plain.contains("Host: cm.example:27017\r\n"));
        assert!(!plain.contains("Proxy-Authorization"));
        assert!(plain.ends_with("\r\n\r\n"));
        let authorized = tunnel_request("cm.example:443", Some("Basic dXNlcjpwYXNz"));
        assert!(authorized.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
    }

    #[test]
    fn only_a_two_hundred_class_answer_establishes_a_tunnel() {
        assert!(tunnel_status(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_ok());
        assert!(tunnel_status(b"HTTP/1.1 204 No Content\r\n\r\n").is_ok());
        assert_eq!(
            tunnel_status(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n"),
            Err(ProxyTunnelError::Rejected)
        );
        assert_eq!(
            tunnel_status(b"HTTP/1.1 502 Bad Gateway\r\n\r\n"),
            Err(ProxyTunnelError::Rejected)
        );
        assert_eq!(
            tunnel_status(b"not-http\r\n\r\n"),
            Err(ProxyTunnelError::Malformed)
        );
        assert_eq!(
            tunnel_status(b"HTTP/1.1 XX\r\n\r\n"),
            Err(ProxyTunnelError::Malformed)
        );
    }

    #[tokio::test]
    async fn a_tunnel_is_written_and_only_a_successful_answer_is_accepted() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let address = listener.local_addr().expect("address");
        let proxy = ProxyEndpoint::new("127.0.0.1", address.port())
            .expect("endpoint")
            .with_authorization("Basic dXNlcjpwYXNz")
            .expect("authorization");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                let read = socket.read(&mut byte).await.expect("read");
                if read == 0 {
                    break;
                }
                request.push(byte[0]);
            }
            socket
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .expect("write");
            request
        });
        let mut stream = TcpStream::connect(address).await.expect("connect");
        open_tunnel(
            &mut stream,
            "cm.example:27017",
            &proxy,
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await
        .expect("tunnel");
        let request = server.await.expect("server");
        let text = String::from_utf8(request).expect("utf-8");
        assert!(text.starts_with("CONNECT cm.example:27017 HTTP/1.1\r\n"));
        assert!(text.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
    }

    #[tokio::test]
    async fn a_refused_tunnel_is_a_proxy_failure() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let address = listener.local_addr().expect("address");
        let proxy = ProxyEndpoint::new("127.0.0.1", address.port()).expect("endpoint");
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buffer = vec![0_u8; 256];
            let _ = socket.read(&mut buffer).await;
            let _ = socket
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await;
        });
        let mut stream = TcpStream::connect(address).await.expect("connect");
        assert_eq!(
            open_tunnel(
                &mut stream,
                "cm.example:27017",
                &proxy,
                Duration::from_secs(5),
                Duration::from_secs(5),
            )
            .await,
            Err(ProxyTunnelError::Rejected)
        );
    }
}
