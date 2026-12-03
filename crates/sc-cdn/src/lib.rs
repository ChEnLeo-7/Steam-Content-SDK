//! Credential-safe CDN requests over injected and concrete HTTPS clients.
//!
//! This crate owns strict URL construction, bounded response collection, deterministic endpoint
//! failover, one-shot authorization refresh, and a concrete verification-enabled HTTPS boundary.
//! It does not discover access material or decide entitlement.

#![forbid(unsafe_code)]

mod http;

pub use http::{
    HttpClientConfigError, HttpTransportContext, HttpTransportPool, HttpTransportPoolConfig,
    SharedTlsConfig, TlsHttpClient, TlsHttpClientConfig, TransportPoolTelemetry,
    MAX_HTTP_IDLE_GLOBAL, MAX_HTTP_IDLE_PER_KEY, MAX_HTTP_IDLE_TTL,
};

pub mod pem;
pub use pem::{pem_certificates, PemError};

use sc_download::{ChunkSource, DownloadError};
use sc_transport::{BodyLimits, ByteSource, RequestDeadlines, Response, ResponseError, RetryClass};
pub use sc_transport::{ProxyScheme, RetryFailure, TimeoutPolicy};
use sc_types::{AppId, ChunkId, DepotId, ManifestChunk, ManifestId, RetryDisposition};
use std::fmt;
use std::net::IpAddr;
use std::time::Instant;

/// Per-host fetch health shared by every client in a download.
#[derive(Debug, Default)]
pub struct CandidateHealth {
    inner: std::sync::Mutex<std::collections::BTreeMap<String, HealthEntry>>,
}

#[derive(Debug, Clone, Copy)]
struct HealthEntry {
    ema_us: u64,
    degraded_until: Option<Instant>,
    active: usize,
}

impl CandidateHealth {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one completed fetch. A fetch slower than two seconds demotes the host for two minutes.
    pub fn record(&self, host: &str, micros: u64) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        let entry = map.entry(host.to_owned()).or_insert(HealthEntry {
            ema_us: micros,
            degraded_until: None,
            active: 0,
        });
        entry.ema_us = entry.ema_us.saturating_mul(3).saturating_add(micros) / 4;
        if micros > 2_000_000 {
            entry.ema_us = micros;
            entry.degraded_until = Some(Instant::now() + std::time::Duration::from_secs(120));
        }
    }

    /// Penalizes a host after a failed fetch so later selections avoid it.
    pub fn record_failure(&self, host: &str) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        let entry = map.entry(host.to_owned()).or_insert(HealthEntry {
            ema_us: 0,
            degraded_until: None,
            active: 0,
        });
        entry.degraded_until = Some(Instant::now() + std::time::Duration::from_secs(60));
    }

    pub fn active(&self, host: &str) -> usize {
        let Ok(map) = self.inner.lock() else {
            return 0;
        };
        map.get(host).map(|entry| entry.active).unwrap_or(0)
    }

    pub fn start(&self, host: &str) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        let entry = map.entry(host.to_owned()).or_insert(HealthEntry {
            ema_us: 0,
            degraded_until: None,
            active: 0,
        });
        entry.active = entry.active.saturating_add(1);
    }

    pub fn finish(&self, host: &str) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        if let Some(entry) = map.get_mut(host) {
            entry.active = entry.active.saturating_sub(1);
        }
    }

    /// The host's measured latency (microseconds); zero means it has no sample yet.
    pub fn score(&self, host: &str) -> u64 {
        let Ok(map) = self.inner.lock() else {
            return 0;
        };
        map.get(host).map(|entry| entry.ema_us).unwrap_or(0)
    }

    pub fn is_degraded(&self, host: &str) -> bool {
        let Ok(map) = self.inner.lock() else {
            return false;
        };
        map.get(host)
            .and_then(|entry| entry.degraded_until)
            .is_some_and(|until| until > Instant::now())
    }
}

/// Maximum bytes accepted for one host-supplied proxy authorization value.
pub const MAX_PROXY_AUTHORIZATION_BYTES: usize = 16 * 1024;
/// Maximum redirect responses one manifest or chunk request may follow.
pub const MAX_CDN_REDIRECTS: usize = 3;

/// An owned secret whose formatting implementations never expose its value.
#[derive(Clone, Eq, PartialEq)]
pub struct Secret(String);

impl Secret {
    /// Wraps an externally supplied non-empty secret after rejecting header injection bytes.
    pub fn new(value: impl Into<String>) -> Result<Self, CdnError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > MAX_PROXY_AUTHORIZATION_BYTES
            || value
                .bytes()
                .any(|byte| byte == 0 || byte == b'\r' || byte == b'\n')
        {
            return Err(CdnError::InvalidAccessMaterial(
                "invalid authorization token",
            ));
        }
        Ok(Self(value))
    }

    /// Exposes the value only to the trusted transport or refresh adapter that must use it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret([REDACTED])")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

/// A validated HTTPS CDN endpoint supplied by an external discovery provider.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CdnCandidate {
    scheme: CandidateScheme,
    id: String,
    /// DNS/TCP and proxy CONNECT identity supplied by the directory record's `host`.
    host: String,
    /// TLS SNI/certificate and HTTP authority supplied by a usable `vhost`, otherwise `host`.
    request_authority: String,
    path_prefix: String,
    rank: u32,
}

impl CdnCandidate {
    /// Validates a sanitized candidate identifier, DNS host, and optional path prefix.
    pub fn new(
        id: impl Into<String>,
        host: impl Into<String>,
        path_prefix: impl Into<String>,
        rank: u32,
    ) -> Result<Self, CdnError> {
        let id = id.into();
        let host = host.into();
        let path_prefix = path_prefix.into();
        if !valid_label(&id, 64) {
            return Err(CdnError::InvalidCandidate("invalid candidate identifier"));
        }
        if !valid_host(&host) {
            return Err(CdnError::InvalidCandidate("invalid CDN host"));
        }
        if !valid_path_prefix(&path_prefix) {
            return Err(CdnError::InvalidCandidate("invalid CDN path prefix"));
        }
        let host = host.to_ascii_lowercase();
        Ok(Self {
            scheme: CandidateScheme::Https,
            id,
            request_authority: host.clone(),
            host,
            path_prefix: path_prefix.trim_matches('/').to_owned(),
            rank,
        })
    }

    /// Sets the scheme the candidate is reached over, as reported by its server record.
    pub fn with_scheme(mut self, scheme: CandidateScheme) -> Self {
        self.scheme = scheme;
        self
    }

    /// Sets a distinct HTTP request authority while retaining `host` for transport and TLS.
    pub fn with_request_authority(
        mut self,
        request_authority: impl Into<String>,
    ) -> Result<Self, CdnError> {
        let request_authority = request_authority.into();
        if !valid_host(&request_authority) {
            return Err(CdnError::InvalidCandidate("invalid CDN request authority"));
        }
        self.request_authority = request_authority.to_ascii_lowercase();
        Ok(self)
    }

    /// Returns the sanitized identifier used in telemetry and errors.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the validated DNS/TCP and TLS host without credentials, scheme, port, or path.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Returns the validated HTTP request authority without credentials, scheme, port, or path.
    pub fn request_authority(&self) -> &str {
        &self.request_authority
    }

    /// Returns the validated relative path prefix.
    pub fn path_prefix(&self) -> &str {
        &self.path_prefix
    }
}

fn valid_label(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Returns whether every label is a number in one of the spellings `inet_aton` accepts.
///
/// `127.1`, `2130706433`, and `0x7f000001` are not `IpAddr` literals, but the libc resolver reads each as
/// `127.0.0.1`, so a name check that only rejects canonical literals lets them through to a loopback service.
/// A directory record is a public DNS name, so any all-numeric spelling is refused.
fn is_legacy_numeric_address(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.is_empty() || labels.len() > 4 {
        return false;
    }
    labels.iter().all(|label| {
        let lower = label.to_ascii_lowercase();
        match lower.strip_prefix("0x") {
            Some(hex) => !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
            // A leading zero is octal to `inet_aton`, but it is still a number.
            None => !lower.is_empty() && lower.bytes().all(|byte| byte.is_ascii_digit()),
        }
    })
}

fn valid_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    !host.is_empty()
        && host.len() <= 253
        && host.parse::<IpAddr>().is_err()
        && !is_legacy_numeric_address(host)
        && lower != "localhost"
        && !lower.ends_with(".localhost")
        && !lower.ends_with(".local")
        && !lower.ends_with(".internal")
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Returns whether a value may be written as an HTTP header value.
///
/// A header value is a run of visible ASCII plus space and horizontal tab; CR, LF, NUL, and every other control
/// character would end it or split the request, and non-ASCII bytes have no defined meaning in a header.
fn valid_header_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || matches!(byte, b' ' | b'\t'))
}

fn valid_path_prefix(prefix: &str) -> bool {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        return true;
    }
    !prefix.contains("//")
        && prefix.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
                })
        })
}

/// Complete externally supplied material required for depot CDN access.
#[derive(Clone, Eq, PartialEq)]
pub struct CandidateAuthorization {
    candidate_id: String,
    authorization: Option<Secret>,
    expiration_time: Option<u32>,
}

impl CandidateAuthorization {
    /// Creates authorization bound to one sanitized CDN candidate identifier.
    pub fn new(
        candidate_id: impl Into<String>,
        authorization: Option<Secret>,
        expiration_time: Option<u32>,
    ) -> Result<Self, CdnError> {
        let candidate_id = candidate_id.into();
        if !valid_label(&candidate_id, 64) {
            return Err(CdnError::InvalidAccessMaterial(
                "invalid candidate authorization identifier",
            ));
        }
        match (&authorization, expiration_time) {
            (Some(_), Some(0)) | (Some(_), None) | (None, Some(_)) => {
                return Err(CdnError::InvalidAccessMaterial(
                    "candidate authorization and expiration must agree",
                ));
            }
            _ => {}
        }
        Ok(Self {
            candidate_id,
            authorization,
            expiration_time,
        })
    }

    /// Returns the sanitized candidate identifier.
    pub fn candidate_id(&self) -> &str {
        &self.candidate_id
    }

    /// Returns the authorization secret for trusted transport code.
    pub fn authorization(&self) -> Option<&Secret> {
        self.authorization.as_ref()
    }

    /// Returns the CM-provided expiration time, if this record is authenticated.
    pub const fn expiration_time(&self) -> Option<u32> {
        self.expiration_time
    }
}

impl fmt::Debug for CandidateAuthorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CandidateAuthorization")
            .field("candidate_id", &self.candidate_id)
            .field("authorization", &self.authorization)
            .field("expiration_time", &self.expiration_time)
            .finish()
    }
}

/// Complete externally supplied material required for depot CDN access.
#[derive(Clone, Eq, PartialEq)]
pub struct DepotAccess {
    /// Application owning the depot.
    pub app_id: AppId,
    /// Depot to access.
    pub depot_id: DepotId,
    /// Manifest to request.
    pub manifest_id: ManifestId,
    /// Ephemeral depot decryption key.
    pub depot_key: [u8; 32],
    /// Caller-obtained manifest request code.
    pub manifest_request_code: u64,
    /// Sanitized CDN candidates in discovery order.
    pub candidates: Vec<CdnCandidate>,
    /// Authorization records bound one-to-one to the CDN candidates.
    pub candidate_authorizations: Vec<CandidateAuthorization>,
}

impl fmt::Debug for DepotAccess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DepotAccess")
            .field("app_id", &self.app_id)
            .field("depot_id", &self.depot_id)
            .field("manifest_id", &self.manifest_id)
            .field("depot_key", &"[REDACTED]")
            .field("manifest_request_code", &"[REDACTED]")
            .field("candidates", &self.candidates)
            .field("candidate_authorizations", &self.candidate_authorizations)
            .finish()
    }
}

impl DepotAccess {
    /// Validates non-zero identities and requires at least one unique endpoint.
    pub fn validate(&self) -> Result<(), CdnError> {
        if self.app_id.is_zero() || self.depot_id.is_zero() || self.manifest_id.is_zero() {
            return Err(CdnError::InvalidAccessMaterial(
                "depot access identities must be non-zero",
            ));
        }
        // A verified manifest cache hit creates a chunk-only target without asking Steam for a new Manifest
        // Request Code. The code is required lazily by `fetch_manifest`; chunk URLs never contain it.
        if self.candidates.is_empty() {
            return Err(CdnError::InvalidAccessMaterial(
                "at least one CDN candidate is required",
            ));
        }
        for (index, candidate) in self.candidates.iter().enumerate() {
            if self.candidates[..index]
                .iter()
                .any(|existing| existing.id == candidate.id)
            {
                return Err(CdnError::InvalidAccessMaterial(
                    "CDN candidate identifiers must be unique",
                ));
            }
        }
        let authorization_count = u64::try_from(self.candidate_authorizations.len())
            .map_err(|_| CdnError::ArithmeticOverflow)?;
        let candidate_count =
            u64::try_from(self.candidates.len()).map_err(|_| CdnError::ArithmeticOverflow)?;
        if authorization_count != candidate_count {
            return Err(CdnError::InvalidAccessMaterial(
                "every CDN candidate requires exactly one authorization record",
            ));
        }
        for (index, authorization) in self.candidate_authorizations.iter().enumerate() {
            if self.candidate_authorizations[..index]
                .iter()
                .any(|existing| existing.candidate_id == authorization.candidate_id)
            {
                return Err(CdnError::InvalidAccessMaterial(
                    "candidate authorization identifiers must be unique",
                ));
            }
            if !self
                .candidates
                .iter()
                .any(|candidate| candidate.id == authorization.candidate_id)
            {
                return Err(CdnError::InvalidAccessMaterial(
                    "candidate authorization references an unknown candidate",
                ));
            }
        }
        for candidate in &self.candidates {
            if !self
                .candidate_authorizations
                .iter()
                .any(|authorization| authorization.candidate_id == candidate.id)
            {
                return Err(CdnError::InvalidAccessMaterial(
                    "candidate authorization is missing",
                ));
            }
        }
        Ok(())
    }

    /// Permutes candidates and their authorizations together, and re-ranks them to the new order.
    ///
    /// Candidate selection orders by rank before list position, so moving the list without its ranks left the
    /// directory's own order in force and every client in a run still started at the same record; the rotation
    /// spread no connection at all. Re-ranking to the new positions is what makes the move visible to
    /// selection. The two lists move together and only when they agree in length, because an authorization is
    /// bound to the host it was granted for.
    pub fn rotate(&mut self, rotation: usize) {
        if self.candidates.len() <= 1
            || self.candidates.len() != self.candidate_authorizations.len()
        {
            return;
        }
        let offset = rotation % self.candidates.len();
        self.candidates.rotate_left(offset);
        self.candidate_authorizations.rotate_left(offset);
        for (index, candidate) in self.candidates.iter_mut().enumerate() {
            candidate.rank = u32::try_from(index).unwrap_or(u32::MAX);
        }
    }

    fn authorization_for(&self, candidate_id: &str) -> Option<&CandidateAuthorization> {
        self.candidate_authorizations
            .iter()
            .find(|authorization| authorization.candidate_id == candidate_id)
    }

    fn replace_authorization(
        &mut self,
        candidate_id: &str,
        authorization: CandidateAuthorization,
    ) -> Result<(), CdnError> {
        if authorization.candidate_id != candidate_id {
            return Err(CdnError::InvalidAccessMaterial(
                "refreshed authorization crossed candidate boundary",
            ));
        }
        let record = self
            .candidate_authorizations
            .iter_mut()
            .find(|record| record.candidate_id == candidate_id)
            .ok_or(CdnError::InvalidAccessMaterial(
                "refreshed authorization references an unknown candidate",
            ))?;
        *record = authorization;
        Ok(())
    }
}

/// A manifest or chunk fetch operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CdnRequest {
    /// Fetch the access material's manifest.
    Manifest,
    /// Fetch one encoded depot chunk with an expected wire length.
    Chunk { id: ChunkId, expected_length: u64 },
}

/// An inclusive byte range for an HTTP `Range` request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    /// Creates a non-empty inclusive range.
    pub const fn new(start: u64, end: u64) -> Result<Self, CdnError> {
        if start > end {
            return Err(CdnError::InvalidRange);
        }
        Ok(Self { start, end })
    }

    /// Returns the checked number of bytes represented by this range.
    pub fn len(self) -> Result<u64, CdnError> {
        let length = self
            .end
            .checked_sub(self.start)
            .ok_or(CdnError::ArithmeticOverflow)?;
        length.checked_add(1).ok_or(CdnError::ArithmeticOverflow)
    }

    /// Returns whether this range contains no bytes.
    pub const fn is_empty(self) -> bool {
        self.start > self.end
    }
}

impl CdnRequest {
    fn expected_length(self) -> Option<u64> {
        match self {
            Self::Manifest => None,
            Self::Chunk {
                expected_length, ..
            } => Some(expected_length),
        }
    }
}

/// The candidate-relevant fields of one Steam ContentServerDirectory record.
///
/// Two callers read the same directory - the operational content path in `sc-content` and the schema-free
/// handoff in `sc-services` - and they interpreted it differently: one applied the record's allowed-App list and
/// read `https_support = "mandatory"` as "HTTPS only, otherwise both schemes", the other ignored the App list and
/// required the field to name port 443. The same record therefore produced different candidates depending on the
/// entry point. The rules live here, once, and every caller asks them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContentServerRecord<'a> {
    /// The record's own host name, which is also the name a CDN token is requested for.
    pub host: &'a str,
    /// The request authority the record may state instead of its host.
    pub vhost: Option<&'a str>,
    /// True when the record describes a proxy endpoint rather than a CDN node.
    pub use_as_proxy: bool,
    /// The record's own statement about HTTPS, verbatim.
    pub https_support: Option<&'a str>,
    /// The Apps this record may serve. Empty means the record names none.
    pub allowed_app_ids: &'a [u32],
    /// Relative load the directory reported.
    pub load: Option<i32>,
}

/// Directory-declared scheme sets. Unknown capability remains HTTPS-only; only an explicit Steam
/// `https_support = "unavailable"` selects the provider's HTTP content endpoint.
const SCHEMES_HTTPS_ONLY: [CandidateScheme; 1] = [CandidateScheme::Https];
const SCHEMES_HTTP_ONLY: [CandidateScheme; 1] = [CandidateScheme::Http];

impl<'a> ContentServerRecord<'a> {
    /// Returns whether the record may serve `app_id`.
    ///
    /// A record that names no Apps serves every App; one that names Apps serves only those. This is the rule a
    /// caller applies before it asks the record for a token at all.
    pub fn serves_app(&self, app_id: u32) -> bool {
        self.allowed_app_ids.is_empty() || self.allowed_app_ids.contains(&app_id)
    }

    /// Returns whether the record states that HTTPS is mandatory.
    pub fn mandates_https(&self) -> bool {
        self.https_support
            .is_some_and(|value| value.eq_ignore_ascii_case("mandatory"))
    }

    /// Returns the HTTP request authority: a usable `vhost`, otherwise the record's host.
    ///
    /// The directory record's `host` remains the DNS/TCP and proxy CONNECT identity. A usable `vhost` is the
    /// virtual TLS SNI/certificate identity and the HTTP authority used in the request target and `Host` header.
    pub fn authority(&self) -> &'a str {
        self.vhost
            .filter(|value| !value.is_empty())
            .filter(|value| CdnCandidate::new("vhost", *value, "", 0).is_ok())
            .unwrap_or(self.host)
    }

    /// Returns the provider scheme Steam explicitly advertised.
    ///
    /// `unavailable` is the directory's statement that this content node has no HTTPS service. Unknown,
    /// absent, and every other value remain HTTPS-only rather than guessing that plaintext is available.
    pub fn schemes(&self) -> &'static [CandidateScheme] {
        if self
            .https_support
            .is_some_and(|value| value.eq_ignore_ascii_case("unavailable"))
        {
            &SCHEMES_HTTP_ONLY
        } else {
            &SCHEMES_HTTPS_ONLY
        }
    }
}

/// Selects the records of one directory that may serve `app_id`.
///
/// Proxy endpoints are not origin nodes, and an App allow-list is an eligibility boundary rather than a preference.
/// If every record is excluded, no candidate is returned; the diagnostic word names the refusing rule without
/// exposing any record, host, or token.
pub fn eligible_content_server_indices(
    records: &[ContentServerRecord<'_>],
    app_id: u32,
) -> (Vec<usize>, Option<&'static str>) {
    let mut eligible = Vec::new();
    // Counted rather than remembered per record, so the diagnostic names one rule only when it accounts for every
    // exclusion; a mixed directory keeps a neutral refusal word.
    let mut excluded_as_proxy = 0_usize;
    let mut excluded_for_app = 0_usize;
    for (index, record) in records.iter().enumerate() {
        if record.use_as_proxy {
            excluded_as_proxy = excluded_as_proxy.saturating_add(1);
            continue;
        }
        if !record.serves_app(app_id) {
            excluded_for_app = excluded_for_app.saturating_add(1);
            continue;
        }
        eligible.push(index);
    }
    if !eligible.is_empty() || records.is_empty() {
        return (eligible, None);
    }
    let refusal = if excluded_for_app == 0 {
        "no_eligible_candidate_proxy"
    } else if excluded_as_proxy == 0 {
        "no_eligible_candidate_allowed_app"
    } else {
        "no_eligible_candidate"
    };
    (Vec::new(), Some(refusal))
}

/// Which resolved addresses a request is allowed to connect to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AddressPolicy {
    /// Only addresses a public CDN record can legitimately have. This is the default, and it is what keeps a
    /// directory record whose name resolves into loopback or a private range from reaching the local network.
    #[default]
    PublicOnly,
    /// Any address, for a host that deliberately routes through its own bridge or a loopback fixture.
    Any,
}

/// Host-selected proxy behavior. The CDN layer never reads process environment variables itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProxyPolicy {
    /// Connect without a proxy.
    Direct,
    /// Let the injected client use platform proxy discovery.
    System,
    /// Use a caller-defined opaque proxy profile, resolved by the injected client.
    Profile(String),
    /// Reach the target through a legacy cleartext HTTP proxy.
    Http {
        host: String,
        port: u16,
        authorization: Option<Secret>,
    },
    /// Reach the target through an explicit host-supplied proxy endpoint.
    ///
    /// `Http` establishes a cleartext CONNECT tunnel. `Https` verifies the proxy host with TLS before CONNECT.
    /// `Socks5` uses credentialless SOCKS5 CONNECT and proxy-side DNS. Origin requests stay inside the tunnel.
    Endpoint {
        scheme: ProxyScheme,
        host: String,
        port: u16,
        /// Optional route credential sent only to an HTTP(S) proxy, never to the CDN origin.
        authorization: Option<Secret>,
    },
}

/// Percent-encodes one query value, leaving RFC 3986 unreserved characters alone.
///
/// A CDN token is opaque: appending it raw lets a `+`, `&` or `=` inside it change the request's
/// meaning, which is how a query-placed token can still be rejected as unauthorized.
fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Removes one leading `?` from a granted token and leaves the rest untouched.
///
/// A granted CDN token arrives as a query fragment such as `?auth_key=...`, `?t=...&k=...` or
/// `?expiration_time=...&token=...`. The reference hands it to `UriBuilder.Query`, which drops one leading
/// `?`; this client appends it itself, so it has to drop the same one. Nothing else about the fragment is
/// rewritten unless it holds a byte a query cannot carry.
fn query_fragment(token: &str) -> &str {
    token.strip_prefix('?').unwrap_or(token)
}

/// Whether a byte may appear unescaped in the query this client builds.
///
/// The reference assigns the granted token to the query verbatim, and a live run showed this client's
/// escaped form made the query longer than the token, so the CDN received a different value. Only the
/// bytes that would end the request target or break its parsing are escaped; a token the service already
/// URL-encoded keeps its own escapes.
fn is_literal_query_byte(byte: u8) -> bool {
    byte.is_ascii_graphic() && byte != b'#'
}

/// The transport a CDN candidate must be reached over, as its server record reports it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CandidateScheme {
    /// Plain HTTP, which is the only scheme some nodes advertise.
    Http,
    /// HTTPS, the default and the preferred scheme.
    #[default]
    Https,
}

/// Where a CDN authorization token is carried.
///
/// The pinned reference puts the token in the request's query string rather than an `Authorization`
/// header, which is why a live fetch answered `Unauthorized` while the header form was used.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AuthPlacement {
    /// Send the token as an `Authorization` header.
    #[default]
    Header,
    /// Append the token to the URL as its query string, as the reference does.
    Query,
    /// Append `t=` and the token, the query form some CDN endpoints require.
    QueryToken,
    /// Send the token both as a header and as the `t=` query parameter.
    HeaderAndQueryToken,
}

/// Trust configuration supplied to every injected request.
pub trait TrustProvider {
    /// Returns a sanitized stable profile identifier understood by the injected client.
    fn profile_id(&self) -> &str;
}

/// Cooperative HTTP cancellation backed by the transport operation signal.
///
/// Cancellation never weakens TLS verification or reuses a partly established connection. The concrete
/// client observes the signal between bounded socket operations during establishment and response I/O.
pub use sc_transport::OperationCancellation as HttpCancellation;

/// A complete request passed to the host HTTP implementation.
#[derive(Clone, Eq, PartialEq)]
pub struct HttpRequest {
    /// Strictly constructed URL whose authority is the validated transport and TLS host.
    pub url: String,
    /// Validated HTTP request authority. This may differ from the URL host when discovery supplied a `vhost`.
    pub request_authority: String,
    /// Authorization header, if required.
    pub authorization: Option<Secret>,
    /// Sends `Connection: close` with the request. The pinned reference does not send it, and a live
    /// comparison tests both forms on the same candidate in one run.
    pub omit_connection_close: bool,
    /// Replaces this client's own product token for a diagnostic run. Never set in a shipped default.
    pub user_agent_override: Option<String>,
    /// Tries IPv4 addresses of a resolved name before IPv6 ones.
    pub prefer_ipv4: bool,
    /// Sends the request to this address instead of resolving the name. Diagnostics only.
    pub address_override: Option<IpAddr>,
    /// Refuses a name that resolves only into addresses a public CDN record must never reach.
    ///
    /// A candidate built from Steam's directory is always a public name, so a loopback, private, link-local,
    /// unspecified, or multicast answer is refused rather than connected to. The two host-supplied address
    /// inputs are exempt: a proxy endpoint is the host's own choice of hop, and a diagnostic pin names an
    /// address rather than resolving one, so neither is filtered.
    pub must_be_public: bool,
    /// Host proxy policy.
    pub proxy: ProxyPolicy,
    /// Sanitized trust profile identifier.
    pub trust_profile: String,
    /// Phase-specific deadlines calculated by `sc-transport`.
    pub deadlines: RequestDeadlines,
    /// Exact response limits the injected client must use when constructing its response.
    pub body_limits: BodyLimits,
    /// Optional inclusive byte range for a chunk request.
    pub range: Option<ByteRange>,
    /// Optional cooperative cancellation signal checked throughout transport establishment and I/O.
    pub cancellation: Option<HttpCancellation>,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HttpRequest")
            .field("url", &"[REDACTED HTTPS URL]")
            .field("authorization", &self.authorization)
            .field("proxy", &self.proxy)
            .field("trust_profile", &self.trust_profile)
            .field("deadlines", &self.deadlines)
            .field("body_limits", &self.body_limits)
            .field("range", &self.range)
            .field(
                "cancelled",
                &self
                    .cancellation
                    .as_ref()
                    .is_some_and(HttpCancellation::is_cancelled),
            )
            .finish()
    }
}

/// Why a TLS handshake failed, when the host HTTP client can place it.
///
/// A peer whose chain does not lead to a trusted root and a peer that ends the handshake with an alert
/// are different operational facts - the first is often a gateway intercepting TLS with a certificate
/// the platform accepts as a user certificate but this bundle does not - and both otherwise read as one
/// `transport_tls` word. The kind is a fixed category and never carries a subject, issuer, or host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TlsFailureKind {
    /// The peer's chain did not lead to a trusted root: an unknown issuer.
    Trust,
    /// The peer sent a TLS alert that ended the handshake.
    Alert,
    /// Any other handshake failure, or one the host client cannot place.
    Other,
}

/// Typed failures from an injected HTTP implementation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HttpError {
    /// DNS or socket connection exceeded its phase budget.
    ConnectTimeout,
    /// Response headers exceeded their phase budget.
    HeadersTimeout,
    /// First body byte exceeded its phase budget.
    FirstByteTimeout,
    /// Body transfer stopped making progress.
    NoProgressTimeout,
    /// The computed total deadline elapsed.
    TotalDeadlineExceeded,
    /// Connection ended unexpectedly.
    ConnectionClosed,
    /// Connection was reset.
    ConnectionReset,
    /// Name resolution produced no usable address.
    DnsFailure,
    /// Resolution succeeded but every answer was refused by the address policy.
    ///
    /// This is not a resolution failure: the name resolved, and the policy declined what it resolved
    /// to. Keeping it apart from [`HttpError::DnsFailure`] is what lets a reading tell a name that
    /// could not be resolved from a public name whose answer was a local address.
    AddressPolicyRefused,
    /// No resolved address accepted a connection.
    ConnectFailure,
    /// The TLS handshake failed before any HTTP exchange, with the reason when it can be placed.
    TlsFailure(TlsFailureKind),
    /// Proxy setup or forwarding failed.
    ProxyFailure,
    /// The session generation that created this client is no longer current.
    StaleSession,
    /// Request was cancelled.
    Cancelled,
    /// Other sanitized transport failure.
    Other,
    /// A response this client refused to read, with a short word naming the check.
    MalformedResponse(&'static str),
}

/// The network layer a CDN request stopped at, when the host HTTP client can place it.
///
/// The layer is a fixed category and never a name, address, or URL: it exists so a redacted reading
/// can tell a name that did not resolve from a connection nothing accepted and from a TLS handshake
/// that failed, which a coarse transport word cannot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportStage {
    /// Name resolution produced no usable address.
    Dns,
    /// Resolution succeeded but the address policy refused every answer.
    AddressPolicy,
    /// No resolved address accepted a TCP connection.
    Connect,
    /// The TLS handshake failed before any HTTP exchange.
    Tls,
    /// The TLS handshake failed because the peer's chain did not lead to a trusted root.
    TlsTrust,
    /// The TLS handshake failed on a TLS alert the peer sent.
    TlsAlert,
    /// Any other transport failure, or one the host client cannot place.
    Other,
}

/// HTTP response body type returned by an injected client.
pub type HttpResponse<B> = Response<B>;

/// Runtime-agnostic HTTP execution boundary.
pub trait HttpClient {
    /// Stream type used for response bodies.
    type Body: ByteSource;

    /// Performs one HTTPS GET using the supplied policy and phase deadlines.
    fn get(&mut self, request: &HttpRequest) -> Result<HttpResponse<Self::Body>, HttpError>;
}

/// Caller callback used to replace expired authorization material.
pub trait AuthorizationRefresher {
    /// Returns a replacement token. Errors must already be sanitized.
    fn refresh(
        &mut self,
        access: &DepotAccess,
        candidate_id: &str,
    ) -> Result<Option<CandidateAuthorization>, CdnError>;
}

/// A no-op refresher for public depots or callers that cannot refresh authorization.
#[derive(Debug, Default)]
pub struct NoAuthorizationRefresh;

impl AuthorizationRefresher for NoAuthorizationRefresh {
    fn refresh(
        &mut self,
        _access: &DepotAccess,
        _candidate_id: &str,
    ) -> Result<Option<CandidateAuthorization>, CdnError> {
        Ok(None)
    }
}

/// Sanitized provider family derived from a validated successful candidate hostname.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CdnProvider {
    #[default]
    Unknown = 0,
    Valve = 1,
    SteamChina = 2,
    HuaweiCloud = 3,
    BaishanCloud = 4,
    TencentCloud = 5,
    AlibabaCloud = 6,
    NeteaseCloud = 7,
    ChinaNetCenter = 8,
    Fastly = 9,
    Edgecast = 10,
    Other = 11,
    SinaCloud = 12,
}

fn is_domain_or_subdomain(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn has_exact_label(host: &str, label: &str) -> bool {
    host.split('.').any(|candidate| candidate == label)
}

fn provider_from_hostname(host: &str) -> CdnProvider {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    // Provider-specific aliases must precede generic Steam/Steam China suffixes. Every match is either an
    // exact DNS label or a domain boundary: substring/suffix impostors must remain Other.
    if is_domain_or_subdomain(&host, "steamcontent.tukjkmec.com") {
        CdnProvider::HuaweiCloud
    } else if is_domain_or_subdomain(&host, "eccdnx.com")
        || is_domain_or_subdomain(&host, "bscstorage.net")
        || is_domain_or_subdomain(&host, "pinyuncloud.com")
    {
        CdnProvider::BaishanCloud
    } else if is_domain_or_subdomain(&host, "steam.clngaa.com") {
        CdnProvider::SinaCloud
    } else if is_domain_or_subdomain(&host, "cdn-qc.content.steamchina.com") {
        CdnProvider::TencentCloud
    } else if is_domain_or_subdomain(&host, "cdn-ali.content.steamchina.com")
        || is_domain_or_subdomain(&host, "pphimalayanrt.com")
        || is_domain_or_subdomain(&host, "quenlujq.cn")
        || is_domain_or_subdomain(&host, "alibaba.cdn.steampipe.steamcontent.com")
        || has_exact_label(&host, "alibabacloud")
        || has_exact_label(&host, "aliyuncs")
    {
        CdnProvider::AlibabaCloud
    } else if is_domain_or_subdomain(&host, "cdn-ws.content.steamchina.com")
        || has_exact_label(&host, "chinacache")
        || has_exact_label(&host, "chinanetcenter")
        || has_exact_label(&host, "mileweb")
    {
        CdnProvider::ChinaNetCenter
    } else if has_exact_label(&host, "huaweicloud") || has_exact_label(&host, "hwcdn") {
        CdnProvider::HuaweiCloud
    } else if has_exact_label(&host, "baishan") || is_domain_or_subdomain(&host, "bscstorage.net") {
        CdnProvider::BaishanCloud
    } else if has_exact_label(&host, "tencent") || has_exact_label(&host, "myqcloud") {
        CdnProvider::TencentCloud
    } else if has_exact_label(&host, "netease") || is_domain_or_subdomain(&host, "163.com") {
        CdnProvider::NeteaseCloud
    } else if has_exact_label(&host, "fastly") || is_domain_or_subdomain(&host, "fastly.net") {
        CdnProvider::Fastly
    } else if has_exact_label(&host, "edgecast")
        || is_domain_or_subdomain(&host, "systemcdn.net")
        || is_domain_or_subdomain(&host, "comcast.net")
    {
        CdnProvider::Edgecast
    } else if is_domain_or_subdomain(&host, "steamchina.com")
        || is_domain_or_subdomain(&host, "steamcontent.com.cn")
    {
        CdnProvider::SteamChina
    } else if is_domain_or_subdomain(&host, "steamcontent.com")
        || is_domain_or_subdomain(&host, "valve.net")
        || is_domain_or_subdomain(&host, "steamserver.net")
    {
        CdnProvider::Valve
    } else {
        CdnProvider::Other
    }
}

/// Sanitized telemetry for completed and failed requests.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CdnTelemetry {
    /// Number of HTTP attempts.
    pub attempts: u64,
    /// Number of successful operations.
    pub successes: u64,
    /// Number of candidate failovers.
    pub failovers: u64,
    /// Number of authorization refresh callbacks.
    pub authorization_refreshes: u64,
    /// Validated body bytes returned to callers.
    pub received_bytes: u64,
    /// Current requests across all candidates.
    pub active_requests: u64,
    /// Highest concurrent active request count observed.
    pub peak_active_requests: u64,
    /// Sanitized candidate identifier used internally by current diagnostic consumers.
    pub last_successful_candidate: Option<String>,
    /// Validated bare transport hostname from the candidate that most recently completed a request.
    /// It never contains a scheme, port, path, token, credentials, or the distinct request authority.
    pub last_successful_host: Option<String>,
    /// Sanitized provider ordinal retained for public consumers that need a stable provider family.
    pub last_successful_provider: CdnProvider,
}

impl CdnTelemetry {
    /// Folds another client's counters into this one.
    ///
    /// One download now runs its chunks across several clients so the fetches are actually concurrent, while
    /// the host reads one set of numbers for the whole run. Counters add, the peak concurrency keeps the
    /// largest observed value rather than the sum (each client's peak is its own), and the latest successful
    /// candidate is whichever client reported one most recently.
    pub fn merge(&mut self, other: &Self) {
        self.attempts = self.attempts.saturating_add(other.attempts);
        self.successes = self.successes.saturating_add(other.successes);
        self.failovers = self.failovers.saturating_add(other.failovers);
        self.authorization_refreshes = self
            .authorization_refreshes
            .saturating_add(other.authorization_refreshes);
        self.received_bytes = self.received_bytes.saturating_add(other.received_bytes);
        self.active_requests = self.active_requests.saturating_add(other.active_requests);
        self.peak_active_requests = self.peak_active_requests.max(other.peak_active_requests);
        if other.last_successful_candidate.is_some() {
            self.last_successful_candidate = other.last_successful_candidate.clone();
            self.last_successful_host = other.last_successful_host.clone();
            self.last_successful_provider = other.last_successful_provider;
        }
    }
}

#[derive(Clone, Debug)]
struct CandidateState {
    candidate: CdnCandidate,
    failures: u32,
    active: u64,
}

/// Configuration for bounded CDN operations.
#[derive(Clone, Debug)]
pub struct CdnConfig {
    /// Response metadata and retained-body bounds.
    pub body_limits: BodyLimits,
    /// Phase timeout policy.
    pub timeouts: TimeoutPolicy,
    /// Which resolved addresses a candidate request may connect to.
    pub address_policy: AddressPolicy,
    /// Host proxy policy. Defaults to [`ProxyPolicy::Direct`], the only policy the shipped
    /// `TlsHttpClient` executes; it never resolves platform or opaque proxy discovery itself.
    pub proxy: ProxyPolicy,
    /// Observed throughput used to derive total request deadlines.
    pub observed_throughput_bytes_per_second: u64,
    /// Requests chunks with `Range: bytes=0-(length-1)` and requires a matching `206` response.
    pub use_chunk_ranges: bool,
    /// Where the authorization token is carried.
    pub auth_placement: AuthPlacement,
    /// Omits `Connection: close` from requests, as the pinned reference does.
    pub omit_connection_close: bool,
    /// Diagnostic only: overrides the request's user agent. Shipped defaults leave this unset.
    pub user_agent_override: Option<String>,
    /// Tries a name's IPv4 addresses before its IPv6 ones.
    pub prefer_ipv4: bool,
    /// Diagnostic only: pins the request to one address. Shipped defaults leave this unset.
    pub address_override: Option<IpAddr>,
    /// Optional run-scoped cooperative cancellation shared by operational requests.
    pub cancellation: Option<HttpCancellation>,
}

impl Default for CdnConfig {
    /// Builds defaults the shipped client can actually execute.
    ///
    /// `proxy` is `Direct` because the concrete `TlsHttpClient` refuses `System` and `Profile` before it
    /// connects - it never performs platform or opaque proxy discovery, which is the host's job - and that
    /// refusal is a failover class. A `System` default therefore made a client built from these defaults
    /// exhaust every candidate as a proxy failure without opening a socket. A non-direct policy stays
    /// expressible as an explicit choice for a platform adapter that resolves it before a request reaches
    /// this client; choosing one is deliberately an explicit act.
    fn default() -> Self {
        Self {
            body_limits: BodyLimits::default(),
            timeouts: TimeoutPolicy::default(),
            address_policy: AddressPolicy::PublicOnly,
            proxy: ProxyPolicy::Direct,
            observed_throughput_bytes_per_second: 0,
            use_chunk_ranges: true,
            auth_placement: AuthPlacement::Header,
            omit_connection_close: false,
            user_agent_override: None,
            prefer_ipv4: false,
            address_override: None,
            cancellation: None,
        }
    }
}

/// Credential-safe CDN client over host-provided HTTP, trust, and token refresh implementations.
pub struct CdnClient<H, T, A> {
    http: H,
    trust: T,
    refresher: A,
    access: DepotAccess,
    candidates: Vec<CandidateState>,
    /// Authorities whose HTTPS candidate failed at some layer during this client's lifetime.
    ///
    /// A plaintext sibling of such an authority is never selected again, in this operation or any later one.
    /// The failure may have been the handshake, and a plaintext request to the same authority would carry the
    /// CDN authorization token and the manifest request code in its query and would accept an unverified
    /// manifest. The per-operation `attempted` array alone only held that line for the operation that saw the
    /// failure: every fetch rebuilds it, and the sibling's own failure count is still zero, so the next
    /// selection could prefer the plaintext form of the authority whose TLS just failed.
    plaintext_excluded: std::collections::BTreeSet<String>,
    config: CdnConfig,
    telemetry: CdnTelemetry,
    health: Option<std::sync::Arc<CandidateHealth>>,
}

impl<H, T, A> CdnClient<H, T, A> {
    /// Creates a client after validating all externally supplied material and policy identifiers.
    pub fn new(
        http: H,
        trust: T,
        refresher: A,
        access: DepotAccess,
        config: CdnConfig,
    ) -> Result<Self, CdnError>
    where
        T: TrustProvider,
    {
        access.validate()?;
        if matches!(
            config.proxy,
            ProxyPolicy::Http { .. } | ProxyPolicy::Endpoint { .. }
        ) && config.address_policy == AddressPolicy::PublicOnly
        {
            return Err(CdnError::InvalidPolicy(
                "an explicit proxy requires the Any address policy",
            ));
        }
        if !valid_label(trust.profile_id(), 64) {
            return Err(CdnError::InvalidPolicy("invalid trust profile identifier"));
        }
        if let ProxyPolicy::Profile(profile) = &config.proxy {
            if !valid_label(profile, 64) {
                return Err(CdnError::InvalidPolicy("invalid proxy profile identifier"));
            }
        }
        // A header value ends at CRLF: an override carrying CR, LF, or NUL could add headers or split the request
        // in two. It is a host input rather than a directory value, but a public policy field is still validated
        // where it enters, exactly as a candidate host and a proxy profile are.
        if let Some(user_agent) = &config.user_agent_override {
            if !valid_header_value(user_agent) {
                return Err(CdnError::InvalidPolicy("invalid user agent override"));
            }
        }
        let candidates = access
            .candidates
            .iter()
            .cloned()
            .map(|candidate| CandidateState {
                candidate,
                failures: 0,
                active: 0,
            })
            .collect();
        Ok(Self {
            http,
            trust,
            refresher,
            access,
            candidates,
            plaintext_excluded: std::collections::BTreeSet::new(),
            config,
            telemetry: CdnTelemetry::default(),
            health: None,
        })
    }

    /// Returns the externally supplied depot material. Secret fields remain redacted when formatted.
    pub fn access(&self) -> &DepotAccess {
        &self.access
    }

    /// Returns current sanitized telemetry.
    pub fn telemetry(&self) -> &CdnTelemetry {
        &self.telemetry
    }

    /// Drains the accumulated telemetry, leaving zeroed counters behind.
    ///
    /// A pool that reuses one client for many fetches needs the counters *since the last time it looked*: reading
    /// them repeatedly with [`CdnClient::telemetry`] would count the same earlier requests once per fetch, and a
    /// drained client starts the next interval from zero.
    pub fn take_telemetry(&mut self) -> CdnTelemetry {
        std::mem::take(&mut self.telemetry)
    }

    /// Returns active load for a sanitized candidate identifier.
    pub fn candidate_active_requests(&self, id: &str) -> Option<u64> {
        self.candidates
            .iter()
            .find(|state| state.candidate.id == id)
            .map(|state| state.active)
    }

    /// Fetches and validates the configured manifest.
    pub fn fetch_manifest(&mut self) -> Result<Vec<u8>, CdnError>
    where
        H: HttpClient,
        T: TrustProvider,
        A: AuthorizationRefresher,
    {
        if self.access.manifest_request_code == 0 {
            return Err(CdnError::InvalidAccessMaterial(
                "manifest fetch requires a non-zero request code",
            ));
        }
        self.fetch(CdnRequest::Manifest, None)
    }

    /// Fetches one encoded chunk and validates its expected compressed length.
    pub fn fetch_chunk(&mut self, id: ChunkId, expected_length: u64) -> Result<Vec<u8>, CdnError>
    where
        H: HttpClient,
        T: TrustProvider,
        A: AuthorizationRefresher,
    {
        self.fetch(
            CdnRequest::Chunk {
                id,
                expected_length,
            },
            None,
        )
    }

    /// Fetches one chunk under a caller-owned generation cancellation signal.
    pub fn fetch_chunk_cancellable(
        &mut self,
        id: ChunkId,
        expected_length: u64,
        cancellation: &HttpCancellation,
    ) -> Result<Vec<u8>, CdnError>
    where
        H: HttpClient,
        T: TrustProvider,
        A: AuthorizationRefresher,
    {
        self.fetch(
            CdnRequest::Chunk {
                id,
                expected_length,
            },
            Some(cancellation),
        )
    }

    fn fetch(
        &mut self,
        resource: CdnRequest,
        cancellation: Option<&HttpCancellation>,
    ) -> Result<Vec<u8>, CdnError>
    where
        H: HttpClient,
        T: TrustProvider,
        A: AuthorizationRefresher,
    {
        // Authorization is candidate-bound, so each candidate owns one refresh allowance.
        let mut refreshed = vec![false; self.candidates.len()];
        let mut attempted = vec![false; self.candidates.len()];
        let operation_total = resource
            .expected_length()
            .unwrap_or(self.config.body_limits.max_body_bytes);
        let operation_budget = self
            .config
            .timeouts
            .deadlines_for(
                operation_total,
                self.config.observed_throughput_bytes_per_second,
            )
            .ok_or(CdnError::ArithmeticOverflow)?
            .total;
        let operation_budget = if matches!(resource, CdnRequest::Chunk { .. }) {
            operation_budget.min(std::time::Duration::from_secs(10))
        } else {
            operation_budget
        };
        let operation_deadline = Instant::now()
            .checked_add(operation_budget)
            .ok_or(CdnError::ArithmeticOverflow)?;
        let mut last_failure = None;
        loop {
            let Some(index) = self.select_candidate(&attempted, resource) else {
                return Err(last_failure.unwrap_or(CdnError::NoCandidateAvailable));
            };
            attempted[index] = true;
            let attempt_started = Instant::now();
            let attempt_outcome = self.attempt(index, resource, cancellation, operation_deadline);
            if attempt_outcome.is_err() {
                if let Some(health) = &self.health {
                    health.record_failure(self.candidates[index].candidate.host());
                }
            }
            match attempt_outcome {
                Ok(bytes) => {
                    if let Some(health) = &self.health {
                        health.record(
                            self.candidates[index].candidate.host(),
                            attempt_started.elapsed().as_micros() as u64,
                        );
                    }
                    self.candidates[index].failures = 0;
                    self.telemetry.successes = checked_add(self.telemetry.successes, 1)?;
                    self.telemetry.received_bytes = checked_add(
                        self.telemetry.received_bytes,
                        u64::try_from(bytes.len()).map_err(|_| CdnError::ArithmeticOverflow)?,
                    )?;
                    self.telemetry.last_successful_candidate =
                        Some(self.candidates[index].candidate.id.clone());
                    self.telemetry.last_successful_host =
                        Some(self.candidates[index].candidate.host().to_owned());
                    self.telemetry.last_successful_provider =
                        provider_from_hostname(self.candidates[index].candidate.host());
                    return Ok(bytes);
                }
                Err(CdnError::Unauthorized { status, candidate }) => {
                    let refresh_index = self
                        .candidates
                        .iter()
                        .position(|state| state.candidate.id == candidate)
                        .unwrap_or(index);
                    if refreshed[refresh_index] {
                        self.record_candidate_failure(refresh_index, &mut attempted)?;
                        last_failure = Some(CdnError::Unauthorized { status, candidate });
                        continue;
                    }
                    refreshed[refresh_index] = true;
                    self.telemetry.authorization_refreshes =
                        checked_add(self.telemetry.authorization_refreshes, 1)?;
                    let candidate_id = self.candidates[refresh_index].candidate.id.clone();
                    match self.refresher.refresh(&self.access, &candidate_id)? {
                        Some(authorization) => {
                            self.access
                                .replace_authorization(&candidate_id, authorization)?;
                            attempted[refresh_index] = false;
                        }
                        // A rejection with no replacement authorization is still a candidate failure -
                        // `Unauthorized` declares itself a failover class - so the remaining candidates are
                        // tried with the authorizations they were granted rather than the whole fetch ending
                        // on the first node that refuses. A client built with `NoAuthorizationRefresh`, which
                        // is what the operational resolution uses, is exactly this case.
                        None => {
                            self.record_candidate_failure(refresh_index, &mut attempted)?;
                            last_failure = Some(CdnError::Unauthorized {
                                status,
                                candidate: candidate_id,
                            });
                        }
                    }
                }
                Err(error) => match error.retry_class() {
                    // A local failure is not one candidate's answer, so another candidate cannot change
                    // it: cancellation, invalid caller material or policy, arithmetic overflow, and a
                    // failed refresh callback all end the operation immediately.
                    None => return Err(error),
                    // Every remaining class belongs to the candidate that produced it. The repository's
                    // candidate model (`CandidateSelector::record_failure`) treats `Permanent` and
                    // `RetrySameCandidate` as "exclude this candidate and let the caller continue", not as
                    // an operation-wide stop, so a first node answering 404, a non-206 range response, or
                    // 429 must still let a later candidate be tried. `attempted` bounds the loop, so a
                    // retriable class cannot spin.
                    Some(_) => {
                        self.record_candidate_failure(index, &mut attempted)?;
                        // The failure kept is the one the run reports and the class it ends with, so a
                        // transient failure outranks a later permanent one. One candidate's permanent answer
                        // - a redirect, a 404 - says nothing about why the others failed, while a dropped
                        // connection does, and letting the last candidate decide produced two different
                        // wordings for one underlying condition on the device.
                        let replaces = match last_failure.as_ref() {
                            None => true,
                            Some(previous) => !previous.is_transient() && error.is_transient(),
                        };
                        if replaces {
                            last_failure = Some(error);
                        }
                    }
                },
            }
        }
    }

    /// Records one candidate's failed attempt and excludes every remaining candidate that shares the
    /// failed attempt's authority.
    ///
    /// The caller builds an HTTPS candidate and a same-host plain-HTTP sibling at the same rank, so after
    /// `cdn-N-https` fails at any layer the next selection would otherwise be `cdn-N-http` to the host that
    /// just failed. A TLS handshake failure in particular must never fall through to the same authority's
    /// plaintext sibling: that would send the CDN authorization token and the manifest request code in
    /// cleartext and let an unverified manifest be substituted. Candidates on other authorities stay
    /// eligible, so failover still continues.
    fn record_candidate_failure(
        &mut self,
        index: usize,
        attempted: &mut [bool],
    ) -> Result<(), CdnError> {
        self.candidates[index].failures = self.candidates[index]
            .failures
            .checked_add(1)
            .ok_or(CdnError::ArithmeticOverflow)?;
        self.telemetry.failovers = checked_add(self.telemetry.failovers, 1)?;
        let failed_host = self.candidates[index].candidate.host.clone();
        if self.candidates[index].candidate.scheme == CandidateScheme::Https {
            // Recorded for the client's whole lifetime, not only for this fetch: `attempted` is rebuilt per
            // operation and the sibling's failure count is still zero, so without this the next selection would
            // *prefer* the plaintext form of the authority whose HTTPS just failed.
            self.plaintext_excluded.insert(failed_host.clone());
        }
        for (other, state) in self.candidates.iter().enumerate() {
            if !attempted[other]
                && state.candidate.scheme == CandidateScheme::Http
                && state.candidate.host == failed_host
            {
                attempted[other] = true;
            }
        }
        Ok(())
    }

    pub fn with_health(mut self, health: std::sync::Arc<CandidateHealth>) -> Self {
        self.health = Some(health);
        self
    }

    fn select_candidate(&self, attempted: &[bool], resource: CdnRequest) -> Option<usize> {
        (0..self.candidates.len())
            .filter(|index| !attempted[*index])
            .filter(|index| {
                let Some(health) = &self.health else {
                    return true;
                };
                let host = self.candidates[*index].candidate.host();
                if !health.is_degraded(host) {
                    return true;
                }
                !(0..self.candidates.len()).any(|other| {
                    other != *index
                        && !attempted[other]
                        && !health.is_degraded(self.candidates[other].candidate.host())
                })
            })
            .filter(|index| {
                let state = &self.candidates[*index];
                if state.candidate.scheme != CandidateScheme::Http {
                    return true;
                }
                // HTTP is eligible only when the caller constructed an HTTP candidate from Steam's explicit
                // `https_support = unavailable` declaration. A failed HTTPS sibling still fences the authority,
                // so transport failure can never create an implicit downgrade.
                let _ = resource;
                !self.plaintext_excluded.contains(&state.candidate.host)
            })
            .min_by_key(|index| {
                let state = &self.candidates[*index];
                (state.active, state.failures, state.candidate.rank, *index)
            })
    }

    /// Builds the URL this client would send for a manifest on one candidate, with the token placed
    /// exactly as a request places it, and returns it without sending anything.
    ///
    /// Diagnostics only: the returned string embeds the token and the request code, so a caller has to
    /// keep it out of logs and reports.
    pub fn preview_manifest_url(&self, index: usize) -> Result<String, CdnError> {
        let state = self
            .candidates
            .get(index)
            .ok_or(CdnError::InvalidCandidate(
                "candidate index is out of range",
            ))?;
        let mut url = build_url(&state.candidate, &self.access, CdnRequest::Manifest)?;
        if self.config.auth_placement == AuthPlacement::Query {
            if let Some(authorization) = self
                .access
                .authorization_for(&state.candidate.id)
                .and_then(|authorization| authorization.authorization())
            {
                let value = query_fragment(authorization.expose());
                let value = if value.bytes().all(is_literal_query_byte) {
                    value.to_owned()
                } else {
                    encode_query_value(value)
                };
                url = format!("{url}?{value}");
            }
        }
        Ok(url)
    }

    fn attempt(
        &mut self,
        index: usize,
        resource: CdnRequest,
        cancellation: Option<&HttpCancellation>,
        operation_deadline: Instant,
    ) -> Result<Vec<u8>, CdnError>
    where
        H: HttpClient,
        T: TrustProvider,
    {
        let url = build_url(&self.candidates[index].candidate, &self.access, resource)?;
        let expected = resource.expected_length();
        let deadline_size = expected.unwrap_or(self.config.body_limits.max_body_bytes);
        let mut deadlines = self
            .config
            .timeouts
            .deadlines_for(
                deadline_size,
                self.config.observed_throughput_bytes_per_second,
            )
            .ok_or(CdnError::ArithmeticOverflow)?;
        let remaining = operation_deadline
            .checked_duration_since(Instant::now())
            .ok_or(CdnError::Transport {
                candidate: self.candidates[index].candidate.id.clone(),
                failure: RetryFailure::TotalDeadlineExceeded,
                stage: TransportStage::Other,
            })?;
        deadlines.connect = deadlines.connect.min(remaining);
        deadlines.headers = deadlines.headers.min(remaining);
        deadlines.first_byte = deadlines.first_byte.min(remaining);
        deadlines.no_progress = deadlines.no_progress.min(remaining);
        deadlines.total = deadlines.total.min(remaining);
        // A chunk is one megabyte: any fetch that needs longer than this is a stalled tail, not a
        // slow link. Failing it early hands the chunk to the retry policy, which selects another
        // candidate, instead of blocking ordered consumption for the whole window.
        if matches!(resource, CdnRequest::Chunk { .. }) {
            deadlines.no_progress = deadlines.no_progress.min(std::time::Duration::from_secs(2));
            deadlines.total = deadlines.total.min(std::time::Duration::from_secs(5));
        }
        let request = HttpRequest {
            url,
            request_authority: self.candidates[index]
                .candidate
                .request_authority()
                .to_owned(),
            authorization: self
                .access
                .authorization_for(&self.candidates[index].candidate.id)
                .and_then(|authorization| authorization.authorization().cloned()),
            proxy: self.config.proxy.clone(),
            trust_profile: self.trust.profile_id().to_owned(),
            deadlines,
            body_limits: self.config.body_limits,
            omit_connection_close: self.config.omit_connection_close,
            user_agent_override: self.config.user_agent_override.clone(),
            prefer_ipv4: self.config.prefer_ipv4,
            address_override: self.config.address_override,
            must_be_public: matches!(self.config.address_policy, AddressPolicy::PublicOnly),
            range: match resource {
                CdnRequest::Chunk {
                    expected_length, ..
                } if self.config.use_chunk_ranges => Some(ByteRange::new(
                    0,
                    expected_length
                        .checked_sub(1)
                        .ok_or(CdnError::InvalidRange)?,
                )?),
                _ => None,
            },
            cancellation: cancellation
                .cloned()
                .or_else(|| self.config.cancellation.clone()),
        };
        let mut request = request;
        match self.config.auth_placement {
            AuthPlacement::Header => {}
            AuthPlacement::Query => {
                if let Some(token) = request.authorization.take() {
                    // The granted token is a query fragment that already begins with `?`, and the reference
                    // assigns it through `UriBuilder.Query`, which drops exactly one leading `?`. Appending it
                    // verbatim produced `??auth_key=...` instead of `?auth_key=...` and every node answered
                    // 403 - the defect a packet capture of the reference's successful request exposed. The
                    // bytes after that leading marker are still the token's own.
                    request.url = format!("{}?{}", request.url, query_fragment(token.expose()));
                }
            }
            AuthPlacement::QueryToken | AuthPlacement::HeaderAndQueryToken => {
                if let Some(token) = request.authorization.as_ref().map(|secret| secret.expose()) {
                    request.url = format!(
                        "{}?t={}",
                        request.url,
                        encode_query_value(query_fragment(token))
                    );
                }
                if matches!(self.config.auth_placement, AuthPlacement::QueryToken) {
                    request.authorization = None;
                }
            }
        }
        self.begin_request(index)?;
        let result = self.attempt_active(index, &request, expected);
        let end_result = self.end_request(index);
        self.telemetry.attempts = checked_add(self.telemetry.attempts, 1)?;
        end_result?;
        result
    }

    fn attempt_active(
        &mut self,
        index: usize,
        request: &HttpRequest,
        expected: Option<u64>,
    ) -> Result<Vec<u8>, CdnError>
    where
        H: HttpClient,
    {
        let mut current_index = index;
        let mut current_request = request.clone();
        let operation_started = Instant::now();
        let operation_total = request.deadlines.total;
        let mut visited = std::collections::BTreeSet::new();
        visited.insert(current_request.url.clone());
        let mut redirects = 0_usize;
        loop {
            if redirects > 0 {
                let Some(remaining) = operation_total.checked_sub(operation_started.elapsed())
                else {
                    return Err(
                        self.map_http_error(current_index, HttpError::TotalDeadlineExceeded)
                    );
                };
                if remaining.is_zero() {
                    return Err(
                        self.map_http_error(current_index, HttpError::TotalDeadlineExceeded)
                    );
                }
                current_request.deadlines.connect =
                    current_request.deadlines.connect.min(remaining);
                current_request.deadlines.headers =
                    current_request.deadlines.headers.min(remaining);
                current_request.deadlines.first_byte =
                    current_request.deadlines.first_byte.min(remaining);
                current_request.deadlines.first_byte =
                    current_request.deadlines.first_byte.min(remaining);
                current_request.deadlines.no_progress =
                    current_request.deadlines.no_progress.min(remaining);
                current_request.deadlines.total = remaining;
            }
            if current_request
                .cancellation
                .as_ref()
                .is_some_and(HttpCancellation::is_cancelled)
            {
                return Err(self.map_http_error(current_index, HttpError::Cancelled));
            }
            let result = self.http.get(&current_request);
            let response = result.map_err(|error| self.map_http_error(current_index, error))?;
            let status = response.status();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if redirects >= MAX_CDN_REDIRECTS {
                    return Err(self.redirect_refused(current_index, RedirectFailure::Limit));
                }
                let location = redirect_location(response.headers()).ok_or_else(|| {
                    self.redirect_refused(current_index, RedirectFailure::InvalidLocation)
                })?;
                let current = ParsedRedirectUrl::parse(&current_request.url).ok_or_else(|| {
                    self.redirect_refused(current_index, RedirectFailure::InvalidLocation)
                })?;
                let target = current.resolve(location).ok_or_else(|| {
                    self.redirect_refused(current_index, RedirectFailure::InvalidLocation)
                })?;
                let unbound_http_delivery = current.scheme == CandidateScheme::Http
                    && target.scheme == CandidateScheme::Http;
                let target_index = self
                    .redirect_candidate(current_index, &current, &target)
                    .or_else(|| unbound_http_delivery.then_some(current_index))
                    .ok_or_else(|| {
                        self.redirect_refused(current_index, RedirectFailure::UnboundCandidate)
                    })?;
                let target_url = target.render();
                if !visited.insert(target_url.clone()) {
                    return Err(self.redirect_refused(current_index, RedirectFailure::Loop));
                }
                current_request = if unbound_http_delivery
                    && self
                        .redirect_candidate(current_index, &current, &target)
                        .is_none()
                {
                    self.unbound_http_redirect_request(&current_request, target_url, &target)
                } else {
                    self.redirect_request(&current_request, target_index, target_url)
                };
                current_index = target_index;
                redirects += 1;
                continue;
            }
            if status == 401 || status == 403 {
                return Err(CdnError::Unauthorized {
                    status,
                    candidate: self.candidates[current_index].candidate.id.clone(),
                });
            }
            if !(200..=299).contains(&status) {
                let failure =
                    RetryFailure::from_status(status).unwrap_or(RetryFailure::InvalidResponse);
                return Err(CdnError::HttpStatus {
                    candidate: self.candidates[current_index].candidate.id.clone(),
                    status,
                    failure,
                });
            }
            if let Some(range) = current_request.range {
                // Some CDN nodes ignore a whole-object range and return the complete chunk as 200. It is safe
                // only because collection below still requires the exact expected chunk size. A 206 remains
                // strict: its Content-Range must describe precisely the requested interval.
                if status != 200
                    && (status != 206 || !valid_content_range(response.headers(), range))
                {
                    return Err(CdnError::InvalidRangeResponse {
                        candidate: self.candidates[current_index].candidate.id.clone(),
                    });
                }
            }
            return collect_response(response, expected, self.config.body_limits).map_err(
                |error| CdnError::InvalidResponse {
                    candidate: self.candidates[current_index].candidate.id.clone(),
                    error,
                },
            );
        }
    }

    fn redirect_candidate(
        &self,
        current_index: usize,
        current: &ParsedRedirectUrl,
        target: &ParsedRedirectUrl,
    ) -> Option<usize> {
        let current_candidate = &self.candidates[current_index].candidate;
        if current.host == target.host || current_candidate.request_authority == target.host {
            return Some(current_index);
        }
        // A cross-authority Location is usable only when discovery already approved that exact HTTPS request
        // authority and bound an authorization record to its candidate. Its separately retained transport host
        // is installed below; neither name is learned from the redirect itself.
        self.candidates.iter().position(|state| {
            state.candidate.scheme == target.scheme
                && state.candidate.request_authority == target.host
                && self.access.authorization_for(&state.candidate.id).is_some()
        })
    }

    fn redirect_request(
        &self,
        previous: &HttpRequest,
        target_index: usize,
        target_url: String,
    ) -> HttpRequest {
        let mut next = previous.clone();
        let candidate = &self.candidates[target_index].candidate;
        if let Some(target) = ParsedRedirectUrl::parse(&target_url) {
            next.url = format!(
                "{}://{}{}",
                scheme_name(candidate.scheme),
                candidate.host,
                target.path_and_query
            );
        } else {
            next.url = target_url;
        }
        next.request_authority = candidate.request_authority.clone();
        next.authorization = self
            .access
            .authorization_for(&self.candidates[target_index].candidate.id)
            .and_then(|authorization| authorization.authorization().cloned());
        match self.config.auth_placement {
            AuthPlacement::Header => {}
            AuthPlacement::Query => {
                if let Some(token) = next.authorization.take() {
                    append_query_fragment(&mut next.url, query_fragment(token.expose()));
                }
            }
            AuthPlacement::QueryToken | AuthPlacement::HeaderAndQueryToken => {
                if let Some(token) = next.authorization.as_ref().map(|secret| secret.expose()) {
                    append_query_pair(
                        &mut next.url,
                        "t",
                        &encode_query_value(query_fragment(token)),
                    );
                }
                if matches!(self.config.auth_placement, AuthPlacement::QueryToken) {
                    next.authorization = None;
                }
            }
        }
        next
    }

    fn unbound_http_redirect_request(
        &self,
        previous: &HttpRequest,
        target_url: String,
        target: &ParsedRedirectUrl,
    ) -> HttpRequest {
        let mut next = previous.clone();
        next.url = target_url;
        next.request_authority = target.host.clone();
        // The original node's token binds that node, not the delivery host learned from Location.
        next.authorization = None;
        next
    }

    fn redirect_refused(&self, index: usize, failure: RedirectFailure) -> CdnError {
        CdnError::RedirectRefused {
            candidate: self.candidates[index].candidate.id.clone(),
            failure,
        }
    }

    fn begin_request(&mut self, index: usize) -> Result<(), CdnError> {
        let candidate_active = checked_add(self.candidates[index].active, 1)?;
        let total_active = checked_add(self.telemetry.active_requests, 1)?;
        self.candidates[index].active = candidate_active;
        self.telemetry.active_requests = total_active;
        self.telemetry.peak_active_requests = self
            .telemetry
            .peak_active_requests
            .max(self.telemetry.active_requests);
        Ok(())
    }

    fn end_request(&mut self, index: usize) -> Result<(), CdnError> {
        let candidate_active = self.candidates[index]
            .active
            .checked_sub(1)
            .ok_or(CdnError::ArithmeticOverflow)?;
        let total_active = self
            .telemetry
            .active_requests
            .checked_sub(1)
            .ok_or(CdnError::ArithmeticOverflow)?;
        self.candidates[index].active = candidate_active;
        self.telemetry.active_requests = total_active;
        Ok(())
    }

    fn map_http_error(&self, index: usize, error: HttpError) -> CdnError {
        let candidate = self.candidates[index].candidate.id.clone();
        match error {
            HttpError::ProxyFailure => CdnError::Proxy { candidate },
            HttpError::StaleSession => CdnError::StaleSession,
            HttpError::Cancelled => CdnError::Cancelled { candidate },
            HttpError::Other => CdnError::Transport {
                candidate,
                failure: RetryFailure::InvalidResponse,
                stage: TransportStage::Other,
            },
            HttpError::MalformedResponse(reason) => CdnError::Malformed { candidate, reason },
            HttpError::DnsFailure => CdnError::Transport {
                candidate,
                failure: RetryFailure::InvalidResponse,
                stage: TransportStage::Dns,
            },
            HttpError::AddressPolicyRefused => CdnError::Transport {
                candidate,
                failure: RetryFailure::InvalidResponse,
                stage: TransportStage::AddressPolicy,
            },
            HttpError::ConnectFailure => CdnError::Transport {
                candidate,
                failure: RetryFailure::ConnectionClosed,
                stage: TransportStage::Connect,
            },
            HttpError::TlsFailure(kind) => CdnError::Transport {
                candidate,
                failure: RetryFailure::InvalidResponse,
                stage: match kind {
                    TlsFailureKind::Trust => TransportStage::TlsTrust,
                    TlsFailureKind::Alert => TransportStage::TlsAlert,
                    TlsFailureKind::Other => TransportStage::Tls,
                },
            },
            HttpError::ConnectTimeout => CdnError::Transport {
                candidate,
                failure: RetryFailure::ConnectTimeout,
                stage: TransportStage::Connect,
            },
            HttpError::HeadersTimeout => CdnError::Transport {
                candidate,
                failure: RetryFailure::HeadersTimeout,
                stage: TransportStage::Other,
            },
            HttpError::FirstByteTimeout => CdnError::Transport {
                candidate,
                failure: RetryFailure::FirstByteTimeout,
                stage: TransportStage::Other,
            },
            HttpError::NoProgressTimeout => CdnError::Transport {
                candidate,
                failure: RetryFailure::NoProgressTimeout,
                stage: TransportStage::Other,
            },
            HttpError::TotalDeadlineExceeded => CdnError::Transport {
                candidate,
                failure: RetryFailure::TotalDeadlineExceeded,
                stage: TransportStage::Other,
            },
            HttpError::ConnectionClosed => CdnError::Transport {
                candidate,
                failure: RetryFailure::ConnectionClosed,
                stage: TransportStage::Other,
            },
            HttpError::ConnectionReset => CdnError::Transport {
                candidate,
                failure: RetryFailure::ConnectionReset,
                stage: TransportStage::Other,
            },
        }
    }
}

fn checked_add(left: u64, right: u64) -> Result<u64, CdnError> {
    left.checked_add(right).ok_or(CdnError::ArithmeticOverflow)
}

fn append_query_fragment(url: &mut String, fragment: &str) {
    url.push(if url.contains('?') { '&' } else { '?' });
    url.push_str(fragment);
}

fn append_query_pair(url: &mut String, name: &str, value: &str) {
    url.push(if url.contains('?') { '&' } else { '?' });
    url.push_str(name);
    url.push('=');
    url.push_str(value);
}

fn redirect_location(headers: &[sc_transport::Header]) -> Option<&str> {
    let mut locations = headers
        .iter()
        .filter(|header| header.name().eq_ignore_ascii_case("location"));
    let location = locations.next()?.value();
    if locations.next().is_some() || location.is_empty() {
        return None;
    }
    Some(location)
}

#[derive(Debug, Eq, PartialEq)]
struct ParsedRedirectUrl {
    scheme: CandidateScheme,
    host: String,
    path_and_query: String,
}

impl ParsedRedirectUrl {
    fn parse(url: &str) -> Option<Self> {
        let (scheme, remainder) = if let Some(remainder) = url.strip_prefix("https://") {
            (CandidateScheme::Https, remainder)
        } else {
            let remainder = url.strip_prefix("http://")?;
            (CandidateScheme::Http, remainder)
        };
        let slash = remainder.find('/')?;
        let authority = &remainder[..slash];
        // Redirects deliberately accept no explicit port, userinfo, IP literal, private pseudo-domain, or
        // alternative spelling. Operational candidates are validated DNS hosts without ports, and keeping the
        // exact same authority model prevents a Location from creating a new transport identity beside them.
        if !valid_host(authority) {
            return None;
        }
        let path_and_query = &remainder[slash..];
        if !valid_redirect_path(path_and_query) {
            return None;
        }
        Some(Self {
            scheme,
            host: authority.to_ascii_lowercase(),
            path_and_query: path_and_query.to_owned(),
        })
    }

    fn resolve(&self, location: &str) -> Option<Self> {
        if location.starts_with("https://") || location.starts_with("http://") {
            return Self::parse(location).filter(|target| target.scheme == self.scheme);
        }
        // Any other URI scheme and a scheme-relative authority are refused. A relative Location can change
        // only the path/query on the already authorized candidate and therefore preserves its scheme.
        if location.contains("://") || location.starts_with("//") {
            return None;
        }
        if !valid_redirect_path(location) {
            return None;
        }
        let path_and_query = if location.starts_with('/') {
            normalize_redirect_path(location)?
        } else if location.starts_with('?') {
            let path = self.path_and_query.split('?').next()?;
            format!("{path}{location}")
        } else {
            let current_path = self.path_and_query.split('?').next()?;
            let directory = current_path.rsplit_once('/').map_or("/", |(directory, _)| {
                if directory.is_empty() {
                    "/"
                } else {
                    directory
                }
            });
            let joined = if directory == "/" {
                format!("/{location}")
            } else {
                format!("{directory}/{location}")
            };
            normalize_redirect_path(&joined)?
        };
        Some(Self {
            scheme: self.scheme,
            host: self.host.clone(),
            path_and_query,
        })
    }

    fn render(&self) -> String {
        format!(
            "{}://{}{}",
            scheme_name(self.scheme),
            self.host,
            self.path_and_query
        )
    }
}

const fn scheme_name(scheme: CandidateScheme) -> &'static str {
    match scheme {
        CandidateScheme::Http => "http",
        CandidateScheme::Https => "https",
    }
}

fn valid_redirect_path(value: &str) -> bool {
    !value.is_empty()
        && value.is_ascii()
        && !value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ' || matches!(byte, b'#' | b'\\'))
}

fn normalize_redirect_path(value: &str) -> Option<String> {
    let (path, query) = value
        .split_once('?')
        .map_or((value, None), |(path, query)| (path, Some(query)));
    if !path.starts_with('/') || path.starts_with("//") {
        return None;
    }
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            _ => segments.push(segment),
        }
    }
    let mut normalized = format!("/{}", segments.join("/"));
    if path.ends_with('/') && normalized != "/" {
        normalized.push('/');
    }
    if let Some(query) = query {
        normalized.push('?');
        normalized.push_str(query);
    }
    Some(normalized)
}

fn build_url(
    candidate: &CdnCandidate,
    access: &DepotAccess,
    request: CdnRequest,
) -> Result<String, CdnError> {
    let leaf = match request {
        CdnRequest::Manifest => format!(
            "depot/{}/manifest/{}/5/{}",
            access.depot_id, access.manifest_id, access.manifest_request_code
        ),
        CdnRequest::Chunk { id, .. } => format!("depot/{}/chunk/{id}", access.depot_id),
    };
    let path = if candidate.path_prefix.is_empty() {
        leaf
    } else {
        format!("{}/{leaf}", candidate.path_prefix)
    };
    if !valid_path_prefix(&path) {
        return Err(CdnError::InvalidCandidate(
            "constructed CDN path is invalid",
        ));
    }
    let scheme = match candidate.scheme {
        CandidateScheme::Http => "http",
        CandidateScheme::Https => "https",
    };
    Ok(format!("{scheme}://{}/{path}", candidate.host))
}

fn collect_response<B: ByteSource>(
    response: HttpResponse<B>,
    expected_length: Option<u64>,
    limits: BodyLimits,
) -> Result<Vec<u8>, ResponseError> {
    let header_count =
        u64::try_from(response.headers().len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
    if header_count > u64::from(limits.max_headers) {
        return Err(ResponseError::TooManyHeaders {
            count: header_count,
            limit: u64::from(limits.max_headers),
        });
    }
    for header in response.headers() {
        let name_length =
            u64::try_from(header.name().len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
        if name_length > u64::from(limits.max_header_name_bytes) {
            return Err(ResponseError::HeaderNameTooLarge {
                actual: name_length,
                limit: u64::from(limits.max_header_name_bytes),
            });
        }
        let value_length =
            u64::try_from(header.value().len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
        if value_length > u64::from(limits.max_header_value_bytes) {
            return Err(ResponseError::HeaderValueTooLarge {
                actual: value_length,
                limit: u64::from(limits.max_header_value_bytes),
            });
        }
    }
    let mut body = response.into_body();
    if let Some(expected) = expected_length {
        if expected > limits.max_body_bytes {
            return Err(ResponseError::BodyTooLarge {
                declared: expected,
                limit: limits.max_body_bytes,
            });
        }
    }
    if let (Some(expected), Some(declared)) = (expected_length, body.declared_length()) {
        if expected != declared {
            return Err(ResponseError::BodyTruncated {
                received: declared,
                expected,
            });
        }
    }
    let allocation_limit = expected_length
        .or(body.declared_length())
        .unwrap_or(0)
        .min(limits.max_body_bytes);
    let capacity =
        usize::try_from(allocation_limit).map_err(|_| ResponseError::ArithmeticOverflow)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| ResponseError::BodyTooLarge {
            declared: allocation_limit,
            limit: limits.max_body_bytes,
        })?;
    while let Some(chunk) = body.read_chunk()? {
        let chunk_len =
            u64::try_from(chunk.len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
        if chunk_len > limits.max_chunk_bytes {
            return Err(ResponseError::ChunkTooLarge {
                actual: chunk_len,
                limit: limits.max_chunk_bytes,
            });
        }
        let next = u64::try_from(output.len())
            .map_err(|_| ResponseError::ArithmeticOverflow)?
            .checked_add(chunk_len)
            .ok_or(ResponseError::ArithmeticOverflow)?;
        if next > limits.max_body_bytes {
            return Err(ResponseError::BodyTooLarge {
                declared: next,
                limit: limits.max_body_bytes,
            });
        }
        output
            .try_reserve(chunk.len())
            .map_err(|_| ResponseError::BodyTooLarge {
                declared: next,
                limit: limits.max_body_bytes,
            })?;
        output.extend_from_slice(&chunk);
    }
    if let Some(expected) = expected_length {
        let actual = u64::try_from(output.len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
        if actual != expected {
            return Err(ResponseError::BodyTruncated {
                received: actual,
                expected,
            });
        }
    }
    Ok(output)
}

fn valid_content_range(headers: &[sc_transport::Header], expected: ByteRange) -> bool {
    let mut matching = headers
        .iter()
        .filter(|header| header.name().eq_ignore_ascii_case("content-range"));
    let Some(header) = matching.next() else {
        return false;
    };
    if matching.next().is_some() {
        return false;
    }
    let Some(value) = header.value().strip_prefix("bytes ") else {
        return false;
    };
    let Some((range, total)) = value.split_once('/') else {
        return false;
    };
    let Some((start, end)) = range.split_once('-') else {
        return false;
    };
    let Ok(start) = start.parse::<u64>() else {
        return false;
    };
    let Ok(end) = end.parse::<u64>() else {
        return false;
    };
    let Ok(total) = total.parse::<u64>() else {
        return false;
    };
    start == expected.start && end == expected.end && total > end
}

/// Fixed, redacted reason a redirect was not followed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RedirectFailure {
    /// The Location was missing, ambiguous, malformed, non-HTTPS, or named an invalid host.
    InvalidLocation,
    /// The Location named a different host not present in the approved candidate set.
    UnboundCandidate,
    /// The Location repeated a URL already visited by this fetch.
    Loop,
    /// The operation reached its fixed redirect ceiling.
    Limit,
}

/// Sanitized CDN failures. Variants contain only typed values and candidate identifiers.
#[derive(Debug, Eq, PartialEq)]
pub enum CdnError {
    /// Caller-supplied depot material is invalid.
    InvalidAccessMaterial(&'static str),
    /// Caller-supplied candidate metadata is unsafe.
    InvalidCandidate(&'static str),
    /// Caller-supplied proxy or trust policy is invalid.
    InvalidPolicy(&'static str),
    /// A requested range is empty or otherwise invalid.
    InvalidRange,
    /// No candidate remains for the operation.
    NoCandidateAvailable,
    /// Authorization was rejected after at most one refresh.
    Unauthorized { candidate: String, status: u16 },
    /// A response this client refused to read, with a short word naming the check.
    Malformed {
        candidate: String,
        reason: &'static str,
    },
    /// A redirect violated the bounded, HTTPS, host-bound policy.
    RedirectRefused {
        candidate: String,
        failure: RedirectFailure,
    },
    /// A non-success status was returned.
    HttpStatus {
        candidate: String,
        status: u16,
        failure: RetryFailure,
    },
    /// The host transport failed.
    Transport {
        candidate: String,
        failure: RetryFailure,
        /// The network layer the host client placed the failure at, when it could place it.
        stage: TransportStage,
    },
    /// Proxy processing failed.
    Proxy { candidate: String },
    /// Request was cancelled.
    Cancelled { candidate: String },
    /// Response metadata or body violated bounds or expected length.
    InvalidResponse {
        candidate: String,
        error: ResponseError,
    },
    /// A ranged response did not contain the requested byte interval.
    InvalidRangeResponse { candidate: String },
    /// Checked arithmetic failed.
    ArithmeticOverflow,
    /// The authenticated session generation that owned this request is no longer current.
    StaleSession,
    /// The injected refresh callback returned a sanitized failure.
    AuthorizationRefreshFailed,
}

impl CdnError {
    /// Returns the typed retry contract for callers above candidate failover.
    pub const fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::Cancelled { .. } => RetryDisposition::Cancelled,
            // Every candidate was momentarily unusable: a bounded retry can succeed once a host recovers.
            Self::NoCandidateAvailable => RetryDisposition::Retry,
            error if error.is_transient() => RetryDisposition::Retry,
            _ => RetryDisposition::Permanent,
        }
    }

    fn retry_class(&self) -> Option<RetryClass> {
        match self {
            // A transport failure belongs to one candidate, so it always fails over to the next one.
            // `RetryFailure::InvalidResponse` is a permanent class on its own, and taking it here made
            // the first node whose socket or handshake failed end the whole fetch before any other
            // candidate - or the same record's other scheme - was tried.
            Self::Transport { .. } => Some(RetryClass::FailoverCandidate),
            Self::RedirectRefused { .. } => Some(RetryClass::FailoverCandidate),
            Self::HttpStatus { failure, .. } => Some(failure.class()),
            Self::Proxy { .. } => Some(RetryClass::FailoverCandidate),
            Self::Malformed { .. } => Some(RetryClass::FailoverCandidate),
            Self::Unauthorized { .. } => Some(RetryClass::FailoverCandidate),
            Self::InvalidResponse { .. } => Some(RetryClass::FailoverCandidate),
            Self::InvalidRangeResponse { .. } => Some(RetryClass::Permanent),
            Self::InvalidAccessMaterial(_)
            | Self::InvalidCandidate(_)
            | Self::InvalidPolicy(_)
            | Self::InvalidRange
            | Self::NoCandidateAvailable
            | Self::Cancelled { .. }
            | Self::ArithmeticOverflow
            | Self::StaleSession
            | Self::AuthorizationRefreshFailed => None,
        }
    }

    /// Returns whether this failed operation is worth one more pass from a caller that can only repeat it.
    ///
    /// [`CdnClient::fetch`] already walked every candidate, so what a caller above can act on is the failure's
    /// own nature rather than its candidate: a dropped socket, a timeout, or a node explicitly asking for a
    /// later retry can clear, while a status, a malformed answer, an invalid range, or a refused authorization
    /// is the service's answer and repeats identically. The reader ceilings that consume this exist for the
    /// first group; repeating the second once per outer attempt multiplied requests and delayed playback.
    ///
    /// A *transport* failure is judged by where it stopped, not only by its word. Name resolution, a TLS
    /// handshake, and a failure the host client cannot place all happen before the service answers, and they
    /// share the `InvalidResponse` word with an unusable answer; treating that word as permanent made a
    /// device's every download end after one pass - the same 58 seconds into each of three items of different
    /// sizes, with no second attempt - because a stalled or refused connection was reported as the service's
    /// own decision. A status the service actually produced is still its decision.
    pub const fn is_transient(&self) -> bool {
        /// The failures that can clear on their own: a dropped or timed-out connection, or a node stating that
        /// the same request may be made again later.
        const fn clears(failure: RetryFailure) -> bool {
            matches!(
                failure,
                RetryFailure::ConnectTimeout
                    | RetryFailure::HeadersTimeout
                    | RetryFailure::FirstByteTimeout
                    | RetryFailure::NoProgressTimeout
                    | RetryFailure::TotalDeadlineExceeded
                    | RetryFailure::ConnectionClosed
                    | RetryFailure::ConnectionReset
                    | RetryFailure::TemporaryServer { .. }
                    | RetryFailure::RateLimited
            )
        }
        match self {
            Self::Transport { failure, stage, .. } => {
                // `AddressPolicy` is deliberately absent from the stage set below: for one name and one
                // policy the refusal is deterministic, so an in-run retry repeats the same answer.
                clears(*failure)
                    || matches!(
                        stage,
                        TransportStage::Dns | TransportStage::Tls | TransportStage::Other
                    )
            }
            // A redirect is not the service's answer about the content: the node is telling this client to
            // ask elsewhere, which is the condition another pass can clear. Reading it as a refusal is what
            // let one redirecting candidate end a whole download on the first pass.
            Self::HttpStatus {
                status, failure, ..
            } =>
            // Plain comparisons because this is a `const fn`: `RangeInclusive::contains` is not callable
            // in one yet.
            {
                (*status >= 300 && *status <= 399) || clears(*failure)
            }
            // A proxy failure is the local transport, not the service's answer.
            Self::Proxy { .. } => true,
            _ => false,
        }
    }

    /// A fixed word naming the network layer a transport failure stopped at, when the host client
    /// placed it. `None` keeps the caller's coarse `transport` word for a failure this client cannot
    /// place. The word is a constant and never carries a name, address, or URL.
    pub fn transport_stage_word(&self) -> Option<&'static str> {
        match self {
            Self::Transport {
                stage: TransportStage::Dns,
                ..
            } => Some("transport_dns"),
            Self::Transport {
                stage: TransportStage::AddressPolicy,
                ..
            } => Some("transport_address_policy"),
            Self::Transport {
                stage: TransportStage::Connect,
                ..
            } => Some("transport_connect"),
            Self::Transport {
                stage: TransportStage::Tls,
                ..
            } => Some("transport_tls"),
            Self::Transport {
                stage: TransportStage::TlsTrust,
                ..
            } => Some("transport_tls_trust"),
            Self::Transport {
                stage: TransportStage::TlsAlert,
                ..
            } => Some("transport_tls_alert"),
            _ => None,
        }
    }
}

impl fmt::Display for CdnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { candidate, reason } => {
                write!(
                    formatter,
                    "CDN candidate {candidate} returned a response this client refused: {reason}"
                )
            }
            Self::InvalidAccessMaterial(reason) => {
                write!(formatter, "invalid depot access: {reason}")
            }
            Self::InvalidCandidate(reason) => write!(formatter, "invalid CDN candidate: {reason}"),
            Self::InvalidPolicy(reason) => write!(formatter, "invalid CDN policy: {reason}"),
            Self::InvalidRange => formatter.write_str("CDN byte range is invalid"),
            Self::NoCandidateAvailable => formatter.write_str("no CDN candidate is available"),
            Self::Unauthorized {
                candidate,
                status: _,
            } => {
                write!(
                    formatter,
                    "CDN candidate {candidate} rejected authorization"
                )
            }
            Self::RedirectRefused { candidate, failure } => write!(
                formatter,
                "CDN candidate {candidate} redirect was refused: {failure:?}"
            ),
            Self::HttpStatus {
                candidate, status, ..
            } => write!(
                formatter,
                "CDN candidate {candidate} returned HTTP status {status}"
            ),
            Self::Transport {
                candidate, failure, ..
            } => {
                write!(
                    formatter,
                    "CDN candidate {candidate} transport failed: {failure:?}"
                )
            }
            Self::Proxy { candidate } => {
                write!(formatter, "CDN candidate {candidate} proxy failed")
            }
            Self::Cancelled { candidate } => {
                write!(formatter, "CDN candidate {candidate} request was cancelled")
            }
            Self::InvalidResponse { candidate, error } => {
                write!(
                    formatter,
                    "CDN candidate {candidate} response was invalid: {error}"
                )
            }
            Self::InvalidRangeResponse { candidate } => write!(
                formatter,
                "CDN candidate {candidate} returned an invalid ranged response"
            ),
            Self::ArithmeticOverflow => formatter.write_str("CDN arithmetic overflowed"),
            Self::StaleSession => formatter.write_str("CDN session generation changed"),
            Self::AuthorizationRefreshFailed => {
                formatter.write_str("CDN authorization refresh failed")
            }
        }
    }
}

impl std::error::Error for CdnError {}

impl<H, T, A> ChunkSource for CdnClient<H, T, A>
where
    H: HttpClient,
    T: TrustProvider,
    A: AuthorizationRefresher,
{
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.fetch_chunk(chunk.id, chunk.compressed_size)
            .map_err(download_error_from_cdn)
    }
}

fn download_error_from_cdn(error: CdnError) -> DownloadError {
    let summary = error.to_string();
    match error.retry_disposition() {
        RetryDisposition::Retry => DownloadError::Source(summary),
        RetryDisposition::Permanent => DownloadError::SourcePermanent(summary),
        RetryDisposition::Cancelled => DownloadError::Cancelled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_transport::{Header, InMemoryByteSource};
    use sc_types::ChunkCompression;
    use std::collections::VecDeque;
    use std::time::Duration;

    type FakeOutcome = Result<(u16, Option<u64>, Vec<Vec<u8>>), HttpError>;

    #[derive(Debug)]
    struct Trust;

    impl TrustProvider for Trust {
        fn profile_id(&self) -> &str {
            "system-trust"
        }
    }

    #[derive(Debug)]
    struct FakeClient {
        outcomes: VecDeque<FakeOutcome>,
        requests: Vec<HttpRequest>,
        include_range_header: bool,
    }

    impl FakeClient {
        fn new(outcomes: impl IntoIterator<Item = FakeOutcome>) -> Self {
            Self {
                outcomes: outcomes.into_iter().collect(),
                requests: Vec::new(),
                include_range_header: false,
            }
        }

        fn with_range_header(mut self) -> Self {
            self.include_range_header = true;
            self
        }
    }

    impl HttpClient for FakeClient {
        type Body = InMemoryByteSource;

        fn get(&mut self, request: &HttpRequest) -> Result<HttpResponse<Self::Body>, HttpError> {
            self.requests.push(request.clone());
            let (status, length, chunks) =
                self.outcomes.pop_front().expect("fake outcome").clone()?;
            let headers = if self.include_range_header {
                request
                    .range
                    .map(|range| {
                        vec![Header::new(
                            "Content-Range",
                            format!("bytes {}-{}/{}", range.start, range.end, range.end + 1),
                        )
                        .unwrap()]
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Response::new(
                status,
                headers,
                InMemoryByteSource::new(chunks),
                length,
                request.body_limits,
            )
            .map_err(|_| HttpError::Other)
        }
    }

    #[derive(Debug)]
    struct RedirectClient {
        responses: VecDeque<(u16, Vec<Header>, Vec<u8>)>,
        requests: Vec<HttpRequest>,
    }

    impl RedirectClient {
        fn new(responses: impl IntoIterator<Item = (u16, Vec<Header>, Vec<u8>)>) -> Self {
            Self {
                responses: responses.into_iter().collect(),
                requests: Vec::new(),
            }
        }
    }

    impl HttpClient for RedirectClient {
        type Body = InMemoryByteSource;

        fn get(&mut self, request: &HttpRequest) -> Result<HttpResponse<Self::Body>, HttpError> {
            self.requests.push(request.clone());
            let (status, headers, body) = self.responses.pop_front().expect("redirect response");
            let length = u64::try_from(body.len()).unwrap();
            Response::new(
                status,
                headers,
                InMemoryByteSource::new(vec![body]),
                Some(length),
                request.body_limits,
            )
            .map_err(|_| HttpError::Other)
        }
    }

    fn location(value: &str) -> Header {
        Header::new("Location", value).unwrap()
    }

    #[derive(Debug, Default)]
    struct Refresher {
        calls: u64,
        token: Option<Secret>,
    }

    impl AuthorizationRefresher for Refresher {
        fn refresh(
            &mut self,
            _access: &DepotAccess,
            candidate_id: &str,
        ) -> Result<Option<CandidateAuthorization>, CdnError> {
            self.calls = self
                .calls
                .checked_add(1)
                .ok_or(CdnError::ArithmeticOverflow)?;
            self.token
                .clone()
                .map(|token| CandidateAuthorization::new(candidate_id, Some(token), Some(2000)))
                .transpose()
        }
    }

    fn access(candidates: Vec<CdnCandidate>) -> DepotAccess {
        let candidate_authorizations = candidates
            .iter()
            .map(|candidate| {
                CandidateAuthorization::new(
                    candidate.id(),
                    Some(Secret::new("initial-token").unwrap()),
                    Some(1000),
                )
                .unwrap()
            })
            .collect();
        DepotAccess {
            app_id: AppId::new(10),
            depot_id: DepotId::new(20),
            manifest_id: ManifestId::new(30),
            depot_key: [7; 32],
            manifest_request_code: 40,
            candidates,
            candidate_authorizations,
        }
    }

    fn candidate(id: &str, host: &str, rank: u32) -> CdnCandidate {
        CdnCandidate::new(id, host, "cache/root", rank).unwrap()
    }

    #[test]
    fn chunk_only_access_accepts_an_absent_manifest_request_code() {
        let mut material = access(vec![candidate("one", "one.example", 0)]);
        material.manifest_request_code = 0;
        assert!(material.validate().is_ok());
        assert!(build_url(
            &material.candidates[0],
            &material,
            CdnRequest::Chunk {
                id: ChunkId::from_bytes([1; 20]),
                expected_length: 8,
            },
        )
        .unwrap()
        .ends_with(&format!("/chunk/{}", ChunkId::from_bytes([1; 20]))));
    }

    #[test]
    fn chunk_timeout_fails_over_and_degrades_the_slow_host() {
        let http = FakeClient::new([
            Err(HttpError::NoProgressTimeout),
            Ok((200, Some(2), vec![b"ok".to_vec()])),
        ]);
        let health = std::sync::Arc::new(CandidateHealth::new());
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("slow", "slow.example", 0),
                candidate("fast", "fast.example", 1),
            ]),
            config(8),
        )
        .unwrap()
        .with_health(health.clone());

        assert_eq!(
            client
                .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
                .unwrap(),
            b"ok",
        );
        assert_eq!(client.http.requests.len(), 2);
        assert!(client.http.requests[0]
            .url
            .starts_with("https://slow.example/"));
        assert!(client.http.requests[1]
            .url
            .starts_with("https://fast.example/"));
        assert!(client.http.requests[0].deadlines.no_progress <= Duration::from_secs(2));
        assert!(client.http.requests[0].deadlines.total <= Duration::from_secs(5));
        assert!(health.is_degraded("slow.example"));
        assert_eq!(client.telemetry.failovers, 1);
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode_query_value("abc-._~123"), "abc-._~123");
        assert_eq!(encode_query_value("a+b/c="), "a%2Bb%2Fc%3D");
        assert_eq!(encode_query_value(""), "");
    }

    fn config(max_body_bytes: u64) -> CdnConfig {
        CdnConfig {
            address_policy: AddressPolicy::Any,
            body_limits: BodyLimits {
                max_body_bytes,
                max_chunk_bytes: max_body_bytes,
                ..BodyLimits::default()
            },
            timeouts: TimeoutPolicy {
                connect: Duration::from_secs(1),
                headers: Duration::from_secs(2),
                first_byte: Duration::from_secs(3),
                no_progress: Duration::from_secs(4),
                total_base: Duration::from_secs(5),
                minimum_throughput_bytes_per_second: 2,
                total_slack: Duration::from_secs(6),
            },
            proxy: ProxyPolicy::Profile("corp-proxy".to_owned()),
            observed_throughput_bytes_per_second: 2,
            use_chunk_ranges: false,
            auth_placement: AuthPlacement::Header,
            omit_connection_close: false,
            user_agent_override: None,
            prefer_ipv4: false,
            address_override: None,
            cancellation: None,
        }
    }

    #[test]
    fn the_record_rules_are_one_table_for_every_directory_reader() {
        const APPS: [u32; 2] = [7, 9];
        let record = |vhost: Option<&'static str>,
                      proxy: bool,
                      https: Option<&'static str>,
                      app_ids: &'static [u32]| {
            ContentServerRecord {
                host: "cdn.example",
                vhost,
                use_as_proxy: proxy,
                https_support: https,
                allowed_app_ids: app_ids,
                load: Some(1),
            }
        };

        // `serves_app`: a record that names no Apps serves every App; one that names Apps serves only those.
        assert!(record(None, false, None, &[]).serves_app(7));
        assert!(record(None, false, None, &APPS).serves_app(9));
        assert!(!record(None, false, None, &APPS).serves_app(8));

        // `mandates_https`: only the record's own statement counts, and it is case-insensitive.
        assert!(record(None, false, Some("MANDATORY"), &[]).mandates_https());
        assert!(!record(None, false, Some("80,443"), &[]).mandates_https());
        assert!(!record(None, false, None, &[]).mandates_https());

        // `authority`: a usable `vhost` first, otherwise the record's own host.
        assert_eq!(
            record(Some("edge.example"), false, None, &[]).authority(),
            "edge.example"
        );
        assert_eq!(
            record(Some("edge..example"), false, None, &[]).authority(),
            "cdn.example"
        );
        assert_eq!(record(None, false, None, &[]).authority(), "cdn.example");

        // `schemes`: only Steam's explicit `unavailable` declaration selects HTTP; unknown stays HTTPS.
        assert_eq!(
            record(None, false, Some("mandatory"), &[]).schemes(),
            [CandidateScheme::Https]
        );
        assert_eq!(
            record(None, false, Some("UNAVAILABLE"), &[]).schemes(),
            [CandidateScheme::Http]
        );
        assert_eq!(
            record(None, false, Some("80,443"), &[]).schemes(),
            [CandidateScheme::Https]
        );

        // `eligible_content_server_indices`: eligibility is a gate and the word names its refusing rule.
        let mixed = [
            record(None, true, None, &[]),
            record(None, false, None, &APPS),
            record(None, false, None, &[]),
        ];
        assert_eq!(eligible_content_server_indices(&mixed, 8), (vec![2], None));
        assert_eq!(
            eligible_content_server_indices(&mixed, 9),
            (vec![1, 2], None)
        );

        let proxies = [record(None, true, None, &[]), record(None, true, None, &[])];
        assert_eq!(
            eligible_content_server_indices(&proxies, 8),
            (Vec::new(), Some("no_eligible_candidate_proxy"))
        );
        let wrong_app = [
            record(None, false, None, &APPS),
            record(None, false, None, &APPS),
        ];
        assert_eq!(
            eligible_content_server_indices(&wrong_app, 8),
            (Vec::new(), Some("no_eligible_candidate_allowed_app"))
        );
        let both = [
            record(None, true, None, &[]),
            record(None, false, None, &APPS),
        ];
        assert_eq!(
            eligible_content_server_indices(&both, 8),
            (Vec::new(), Some("no_eligible_candidate"))
        );
        assert_eq!(eligible_content_server_indices(&[], 8), (Vec::new(), None));
    }

    #[test]
    fn the_address_policy_is_public_only_by_default() {
        // A directory record is a public name, so the default refuses an answer inside the local ranges; a host
        // that deliberately routes through its own bridge states `Any` for that request.
        assert_eq!(
            CdnConfig::default().address_policy,
            AddressPolicy::PublicOnly
        );
    }

    #[test]
    fn validates_candidates_and_constructs_https_lowercase_chunk_urls() {
        for host in [
            "http://cdn.example",
            "cdn.example:443",
            "user@cdn.example",
            "cdn.example/path",
            "cdn..example",
            "-cdn.example",
            "127.0.0.1",
            "169.254.169.254",
            "localhost",
            "service.localhost",
            "service.local",
            "service.internal",
            // The libc resolver reads each of these as 127.0.0.1 while `IpAddr` cannot parse any of them, so a
            // check that only rejected canonical literals let them through to a loopback service.
            "127.1",
            "2130706433",
            "0x7f000001",
            "0x7f.1",
            "0177.0.0.1",
            "127.0.1",
        ] {
            assert!(matches!(
                CdnCandidate::new("edge", host, "", 0),
                Err(CdnError::InvalidCandidate(_))
            ));
        }
        for prefix in ["../escape", "safe//bad", "safe?token=value"] {
            assert!(matches!(
                CdnCandidate::new("edge", "cdn.example", prefix, 0),
                Err(CdnError::InvalidCandidate(_))
            ));
        }

        let http = FakeClient::new([Ok((200, Some(2), vec![b"ok".to_vec()]))]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "CDN.Example", 0)]),
            config(8),
        )
        .unwrap();
        let id = ChunkId::from_bytes([0xAB; 20]);
        assert_eq!(client.fetch_chunk(id, 2).unwrap(), b"ok");
        assert_eq!(
            client.http.requests[0].url,
            format!("https://cdn.example/cache/root/depot/20/chunk/{id}")
        );
        assert!(!client.http.requests[0].url.contains("AB"));
    }

    #[test]
    fn an_https_redirect_to_the_same_candidate_fetches_the_chunk() {
        let http = RedirectClient::new([
            (
                302,
                vec![location("https://cdn.example/redirected/chunk")],
                Vec::new(),
            ),
            (200, Vec::new(), b"ok".to_vec()),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();

        assert_eq!(
            client
                .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
                .unwrap(),
            b"ok"
        );
        assert_eq!(client.http.requests.len(), 2);
        assert_eq!(
            client.http.requests[1].url,
            "https://cdn.example/redirected/chunk"
        );
        assert_eq!(
            client.http.requests[1]
                .authorization
                .as_ref()
                .unwrap()
                .expose(),
            "initial-token"
        );
    }

    #[test]
    fn redirect_preserves_distinct_transport_host_and_request_authority() {
        let http = RedirectClient::new([
            (
                302,
                vec![location("https://request.example/redirected/chunk")],
                Vec::new(),
            ),
            (200, Vec::new(), b"ok".to_vec()),
        ]);
        let candidate = candidate("edge", "transport.example", 0)
            .with_request_authority("request.example")
            .unwrap();
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate]),
            config(8),
        )
        .unwrap();

        assert_eq!(
            client
                .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
                .unwrap(),
            b"ok"
        );
        assert_eq!(client.http.requests.len(), 2);
        assert!(client.http.requests.iter().all(|request| {
            request.request_authority == "request.example"
                && request.url.starts_with("https://transport.example/")
        }));
    }

    #[test]
    fn redirect_to_a_shared_authority_keeps_the_originating_transport() {
        let http = RedirectClient::new([
            (
                302,
                vec![location("https://shared.example/redirected/chunk")],
                Vec::new(),
            ),
            (200, Vec::new(), b"ok".to_vec()),
        ]);
        let first = candidate("first", "first-transport.example", 1)
            .with_request_authority("shared.example")
            .unwrap();
        let originating = candidate("originating", "originating-transport.example", 0)
            .with_request_authority("shared.example")
            .unwrap();
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![first, originating]),
            config(8),
        )
        .unwrap();

        assert_eq!(
            client
                .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
                .unwrap(),
            b"ok"
        );
        assert!(client.http.requests.iter().all(|request| {
            request.request_authority == "shared.example"
                && request
                    .url
                    .starts_with("https://originating-transport.example/")
        }));
    }

    #[test]
    fn a_relative_redirect_stays_on_the_authorized_candidate() {
        let http = RedirectClient::new([
            (302, vec![location("../redirected/chunk")], Vec::new()),
            (200, Vec::new(), b"ok".to_vec()),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();

        assert_eq!(
            client
                .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
                .unwrap(),
            b"ok"
        );
        assert_eq!(
            client.http.requests[1].url,
            "https://cdn.example/cache/root/depot/20/redirected/chunk"
        );
    }

    #[test]
    fn redirect_loops_are_bounded_and_redacted() {
        let secret = "redirect-secret-must-not-leak";
        let first = format!("https://cdn.example/loop-a?{secret}");
        let second = format!("https://cdn.example/loop-b?{secret}");
        let http = RedirectClient::new([
            (302, vec![location(&first)], Vec::new()),
            (302, vec![location(&second)], Vec::new()),
            (302, vec![location(&first)], Vec::new()),
        ]);
        let mut material = access(vec![candidate("edge", "cdn.example", 0)]);
        material.candidate_authorizations[0] =
            CandidateAuthorization::new("edge", Some(Secret::new(secret).unwrap()), Some(1_000))
                .unwrap();
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();

        let error = client
            .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
            .unwrap_err();
        assert!(matches!(error, CdnError::RedirectRefused { .. }));
        assert_eq!(client.http.requests.len(), 3);
        assert!(!error.to_string().contains(secret));
        assert!(!format!("{error:?}").contains(secret));
    }

    #[test]
    fn an_http_downgrade_redirect_is_refused_without_a_second_request() {
        let http = RedirectClient::new([(
            302,
            vec![location("http://cdn.example/redirected/chunk")],
            Vec::new(),
        )]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();

        assert!(matches!(
            client.fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2),
            Err(CdnError::RedirectRefused { .. })
        ));
        assert_eq!(client.http.requests.len(), 1);
    }

    #[test]
    fn a_cross_host_redirect_requires_an_authorized_candidate_and_uses_its_auth() {
        let http = RedirectClient::new([(
            302,
            vec![location("https://unbound.example/redirected/chunk")],
            Vec::new(),
        )]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();
        assert!(matches!(
            client.fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2),
            Err(CdnError::RedirectRefused { .. })
        ));
        assert_eq!(client.http.requests.len(), 1);

        let first = candidate("edge", "cdn.example", 0);
        let second = candidate("bound", "bound-transport.example", 1)
            .with_request_authority("bound.example")
            .unwrap();
        let mut material = access(vec![first, second]);
        material.candidate_authorizations[1] = CandidateAuthorization::new(
            "bound",
            Some(Secret::new("bound-token").unwrap()),
            Some(1_000),
        )
        .unwrap();
        let http = RedirectClient::new([
            (
                302,
                vec![location("https://bound.example/redirected/chunk")],
                Vec::new(),
            ),
            (200, Vec::new(), b"ok".to_vec()),
        ]);
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();
        assert_eq!(
            client
                .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
                .unwrap(),
            b"ok"
        );
        assert_eq!(
            client.http.requests[1]
                .authorization
                .as_ref()
                .unwrap()
                .expose(),
            "bound-token"
        );
        assert_eq!(client.http.requests[1].request_authority, "bound.example");
        assert_eq!(
            client.http.requests[1].url,
            "https://bound-transport.example/redirected/chunk"
        );
    }

    #[test]
    fn query_placement_carries_the_token_into_the_request_url() {
        // The live manifest fetch depends on the token reaching the URL, and that path is not covered by
        // the loopback head capture, which supplies its own query.
        let http = FakeClient::new([Ok((200, Some(2), vec![b"ok".to_vec()]))]);
        let mut placement = config(8);
        placement.auth_placement = AuthPlacement::Query;
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            placement,
        )
        .unwrap();
        let id = ChunkId::from_bytes([0xAB; 20]);
        let _ = client.fetch_chunk(id, 2);
        let url = &client.http.requests[0].url;
        println!("PLACEMENT_URL={url}");
        assert!(url.contains('?'), "the token never reached the url: {url}");
        assert_eq!(url.matches('?').count(), 1);
    }

    #[test]
    fn a_token_that_arrives_as_a_query_fragment_is_not_doubled() {
        // A granted token arrives as a query fragment - `?auth_key=...`, `?t=...&k=...`,
        // `?expiration_time=...&token=...`. The reference hands it to `UriBuilder.Query`, which drops one
        // leading `?`; appending it verbatim produced `??auth_key=...` and every node answered 403, which a
        // packet capture of the reference's successful request exposed.
        let candidate = candidate("edge", "cdn.example", 0);
        let material = DepotAccess {
            candidates: vec![candidate.clone()],
            candidate_authorizations: vec![CandidateAuthorization::new(
                candidate.id(),
                Some(Secret::new("?auth_key=1789996029-6661351062125975434-0-abc123").unwrap()),
                Some(1_000),
            )
            .unwrap()],
            ..access(Vec::new())
        };
        let http = FakeClient::new([Ok((200, Some(2), vec![b"ok".to_vec()]))]);
        let mut placement = config(8);
        placement.auth_placement = AuthPlacement::Query;
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, placement).unwrap();
        let id = ChunkId::from_bytes([0xAB; 20]);
        let _ = client.fetch_chunk(id, 2);
        let url = &client.http.requests[0].url;
        println!("FRAGMENT_URL={url}");
        assert_eq!(url.matches('?').count(), 1, "{url}");
        assert!(!url.contains("??"), "{url}");
        assert!(
            url.ends_with("?auth_key=1789996029-6661351062125975434-0-abc123"),
            "{url}"
        );
    }

    #[test]
    fn secrets_are_redacted_from_formatting_requests_and_errors() {
        let secret = Secret::new("never-print-this").unwrap();
        assert_eq!(format!("{secret}"), "[REDACTED]");
        assert_eq!(format!("{secret:?}"), "Secret([REDACTED])");
        assert!(
            !format!("{:?}", access(vec![candidate("edge", "cdn.example", 0)]))
                .contains("initial-token")
        );
        let access_debug = format!("{:?}", access(vec![candidate("edge", "cdn.example", 0)]));
        assert!(!access_debug.contains("7, 7"));
        assert!(!access_debug.contains("40"));

        let http = FakeClient::new([Ok((500, Some(0), Vec::new()))]);
        let mut material = access(vec![candidate("edge", "cdn.example", 0)]);
        material.candidate_authorizations[0] =
            CandidateAuthorization::new("edge", Some(secret), Some(1000)).unwrap();
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();
        let error = client.fetch_manifest().unwrap_err();
        assert!(!error.to_string().contains("never-print-this"));
        assert!(!format!("{error:?}").contains("never-print-this"));
        assert!(!client.http.requests[0].url.contains("never-print-this"));
        assert!(!format!("{:?}", client.http.requests[0]).contains("/manifest/"));
    }

    #[test]
    fn unauthorized_refreshes_once_and_retries_with_replacement_token() {
        let http = FakeClient::new([
            Ok((401, Some(0), Vec::new())),
            Ok((200, Some(3), vec![b"new".to_vec()])),
        ]);
        let refresher = Refresher {
            calls: 0,
            token: Some(Secret::new("replacement-token").unwrap()),
        };
        let mut client = CdnClient::new(
            http,
            Trust,
            refresher,
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"new");
        assert_eq!(client.refresher.calls, 1);
        assert_eq!(client.telemetry.authorization_refreshes, 1);
        assert_eq!(client.http.requests.len(), 2);
        assert_eq!(
            client.http.requests[1]
                .authorization
                .as_ref()
                .map(Secret::expose),
            Some("replacement-token")
        );

        let http = FakeClient::new([
            Ok((401, Some(0), Vec::new())),
            Ok((401, Some(0), Vec::new())),
        ]);
        let refresher = Refresher {
            calls: 0,
            token: Some(Secret::new("still-invalid").unwrap()),
        };
        let mut client = CdnClient::new(
            http,
            Trust,
            refresher,
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();
        assert!(matches!(
            client.fetch_manifest(),
            Err(CdnError::Unauthorized { .. })
        ));
        assert_eq!(client.refresher.calls, 1);
        assert_eq!(client.http.requests.len(), 2);
    }

    #[test]
    fn a_rejected_candidate_without_a_replacement_token_fails_over() {
        // A 403 on the first node is one candidate's answer, not the whole fetch's: `Unauthorized` declares
        // itself a failover class, and a client whose refresher supplies no replacement - the operational
        // resolution's `NoAuthorizationRefresh` - still has every other candidate's own authorization to try.
        // Live content produced exactly this shape: one node answered 403 while another answered the same
        // request, and a fetch that stopped at the first answer could report no manifest at all.
        let http = FakeClient::new([
            Ok((403, Some(0), Vec::new())),
            Ok((200, Some(3), vec![b"new".to_vec()])),
        ]);
        let candidates = vec![
            candidate("first", "one.example", 0),
            candidate("second", "two.example", 1),
        ];
        let mut material = access(candidates);
        material.candidate_authorizations = vec![
            CandidateAuthorization::new(
                "first",
                Some(Secret::new("token-one").unwrap()),
                Some(100),
            )
            .unwrap(),
            CandidateAuthorization::new(
                "second",
                Some(Secret::new("token-two").unwrap()),
                Some(200),
            )
            .unwrap(),
        ];
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"new");
        assert!(client.http.requests[0].url.contains("one.example"));
        assert!(client.http.requests[1].url.contains("two.example"));
        // Each attempt still carries the authorization bound to its own candidate.
        assert_eq!(
            client.http.requests[1]
                .authorization
                .as_ref()
                .map(Secret::expose),
            Some("token-two")
        );
        assert_eq!(client.refresher.calls, 1);
        assert_eq!(client.telemetry.failovers, 1);
        assert_eq!(
            client.telemetry.last_successful_candidate.as_deref(),
            Some("second")
        );
    }

    #[test]
    fn retryable_failure_fails_over_and_health_changes_next_selection() {
        let http = FakeClient::new([
            Err(HttpError::ConnectionReset),
            Ok((200, Some(2), vec![b"ok".to_vec()])),
            Ok((200, Some(2), vec![b"hi".to_vec()])),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("first", "one.example", 0),
                candidate("second", "two.example", 1),
            ]),
            config(8),
        )
        .unwrap();
        let id = ChunkId::from_bytes([1; 20]);
        assert_eq!(client.fetch_chunk(id, 2).unwrap(), b"ok");
        assert!(client.http.requests[0].url.contains("one.example"));
        assert!(client.http.requests[1].url.contains("two.example"));
        assert_eq!(client.fetch_chunk(id, 2).unwrap(), b"hi");
        assert!(client.http.requests[2].url.contains("two.example"));
        assert_eq!(client.telemetry.failovers, 1);
        assert_eq!(
            client.telemetry.last_successful_candidate.as_deref(),
            Some("second")
        );
    }

    /// A rotated access has to move selection with it, not only the list.
    ///
    /// Selection orders by rank before list position, so a rotation that left the ranks alone still asked the
    /// directory's first record first and a whole run's clients landed on one host. Each pooled client rotates
    /// the access by its own ordinal, so this is the one effect the rotation exists for.
    #[test]
    fn a_rotated_access_asks_a_different_host_first() {
        let http = FakeClient::new([
            Ok((200, Some(3), vec![b"two".to_vec()])),
            Ok((200, Some(3), vec![b"one".to_vec()])),
        ]);
        let mut material = access(vec![
            candidate("first", "one.example", 0),
            candidate("second", "two.example", 1),
        ]);
        material.rotate(1);
        // The rotated head is the second host, and it now carries the lowest rank, so it is what selection
        // asks first.
        assert_eq!(material.candidates[0].id(), "second");
        assert_eq!(
            material.candidate_authorizations[0].candidate_id(),
            "second"
        );
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"two");
        assert!(
            client.http.requests[0].url.contains("two.example"),
            "the rotated head must be asked first: {}",
            client.http.requests[0].url
        );
    }

    /// A transport failure stopped before the service answered, so a later pass can clear it.
    ///
    /// Three device downloads of different sizes each ended 58 seconds in with no second attempt, because the
    /// transport layers share the `InvalidResponse` word with an unusable answer and that word is a permanent
    /// class on its own. Where the failure stopped is what separates them.
    #[test]
    fn a_transport_failure_before_an_answer_is_transient() {
        for stage in [
            TransportStage::Dns,
            TransportStage::Tls,
            TransportStage::Other,
        ] {
            let error = CdnError::Transport {
                candidate: "cdn-1-https".to_owned(),
                failure: RetryFailure::InvalidResponse,
                stage,
            };
            assert!(error.is_transient(), "{stage:?} must be worth another pass");
        }
        // An answer the policy refuses is deterministic for one name and one policy, so an in-run retry
        // cannot change it and it stays out of the transient set.
        let refused = CdnError::Transport {
            candidate: "cdn-1-https".to_owned(),
            failure: RetryFailure::InvalidResponse,
            stage: TransportStage::AddressPolicy,
        };
        assert!(!refused.is_transient());
        // An answer the service actually produced stays its decision, under the same word.
        let answered = CdnError::HttpStatus {
            candidate: "cdn-1-https".to_owned(),
            status: 500,
            failure: RetryFailure::InvalidResponse,
        };
        assert!(!answered.is_transient());
    }

    #[test]
    fn a_transport_failure_with_a_permanent_retry_word_still_fails_over() {
        // Name resolution and the TLS handshake surfaced as `HttpError::Other`, whose
        // `RetryFailure::InvalidResponse` retry word is a permanent class; taking that class ended the
        // whole fetch on the first node whose socket or handshake failed instead of trying the next
        // candidate. A transport failure belongs to one candidate whatever its retry word. Synthetic
        // values only.
        for http_error in [
            HttpError::Other,
            HttpError::DnsFailure,
            HttpError::AddressPolicyRefused,
            HttpError::TlsFailure(TlsFailureKind::Trust),
        ] {
            let http = FakeClient::new([Err(http_error), Ok((200, Some(2), vec![b"ok".to_vec()]))]);
            let mut client = CdnClient::new(
                http,
                Trust,
                Refresher::default(),
                access(vec![
                    candidate("first", "one.example", 0),
                    candidate("second", "two.example", 1),
                ]),
                config(8),
            )
            .unwrap();
            assert_eq!(client.fetch_manifest().unwrap(), b"ok");
            assert!(client.http.requests[0].url.contains("one.example"));
            assert!(client.http.requests[1].url.contains("two.example"));
            assert_eq!(client.telemetry.failovers, 1);
            assert_eq!(
                client.telemetry.last_successful_candidate.as_deref(),
                Some("second")
            );
        }
    }

    #[test]
    fn an_explicit_http_only_candidate_can_fetch_an_authorized_manifest() {
        let http = FakeClient::new([Ok((200, Some(2), vec![b"ok".to_vec()]))]);
        let candidate = candidate("cdn-http", "one.example", 0).with_scheme(CandidateScheme::Http);
        let mut material = access(vec![candidate]);
        material.candidate_authorizations = vec![CandidateAuthorization::new(
            "cdn-http",
            Some(Secret::new("token-one").unwrap()),
            Some(100),
        )
        .unwrap()];
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();

        assert_eq!(client.fetch_manifest().unwrap(), b"ok");
        assert!(client.http.requests[0]
            .url
            .starts_with("http://one.example/"));
    }

    #[test]
    fn an_http_only_manifest_keeps_its_authorized_scheme_across_relative_redirects() {
        let http = RedirectClient::new([
            (302, vec![location("../redirected/manifest")], Vec::new()),
            (200, Vec::new(), b"ok".to_vec()),
        ]);
        let candidate = candidate("cdn-http", "one.example", 0).with_scheme(CandidateScheme::Http);
        let mut material = access(vec![candidate]);
        material.candidate_authorizations = vec![CandidateAuthorization::new(
            "cdn-http",
            Some(Secret::new("token-one").unwrap()),
            Some(100),
        )
        .unwrap()];
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();

        assert_eq!(client.fetch_manifest().unwrap(), b"ok");
        assert!(client.http.requests[1]
            .url
            .starts_with("http://one.example/"));
    }

    #[test]
    fn an_http_only_candidate_follows_a_bounded_delivery_redirect_without_forwarding_auth() {
        let http = RedirectClient::new([
            (
                302,
                vec![location("http://delivery.example/redirected/chunk")],
                Vec::new(),
            ),
            (200, Vec::new(), b"ok".to_vec()),
        ]);
        let candidate = candidate("cdn-http", "one.example", 0).with_scheme(CandidateScheme::Http);
        let mut material = access(vec![candidate]);
        material.candidate_authorizations = vec![CandidateAuthorization::new(
            "cdn-http",
            Some(Secret::new("token-one").unwrap()),
            Some(100),
        )
        .unwrap()];
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();

        assert_eq!(
            client
                .fetch_chunk(ChunkId::from_bytes([0xAB; 20]), 2)
                .unwrap(),
            b"ok"
        );
        assert_eq!(client.http.requests.len(), 2);
        assert!(client.http.requests[1]
            .url
            .starts_with("http://delivery.example/"));
        assert_eq!(
            client.http.requests[1].request_authority,
            "delivery.example"
        );
        assert!(client.http.requests[1].authorization.is_none());
    }

    #[test]
    fn a_tls_failure_on_an_https_candidate_never_selects_the_same_host_http_sibling() {
        // Injected candidate sets may still contain both schemes. A TLS failure on the HTTPS one is a failure
        // of that authority: falling through to a plaintext sibling would be an implicit downgrade rather than
        // Steam's explicit HTTP-only directory declaration. Another authority must still be tried.
        // Synthetic hosts and values only.
        let http = FakeClient::new([
            Err(HttpError::TlsFailure(TlsFailureKind::Trust)),
            Ok((200, Some(3), vec![b"new".to_vec()])),
        ]);
        let candidates = vec![
            candidate("cdn-0-https", "one.example", 0).with_scheme(CandidateScheme::Https),
            candidate("cdn-0-http", "one.example", 0).with_scheme(CandidateScheme::Http),
            candidate("cdn-1-https", "two.example", 1).with_scheme(CandidateScheme::Https),
        ];
        let mut material = access(candidates);
        material.candidate_authorizations = vec![
            CandidateAuthorization::new(
                "cdn-0-https",
                Some(Secret::new("token-one").unwrap()),
                Some(100),
            )
            .unwrap(),
            CandidateAuthorization::new(
                "cdn-0-http",
                Some(Secret::new("token-one").unwrap()),
                Some(100),
            )
            .unwrap(),
            CandidateAuthorization::new(
                "cdn-1-https",
                Some(Secret::new("token-two").unwrap()),
                Some(200),
            )
            .unwrap(),
        ];
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"new");
        assert_eq!(
            client.http.requests.len(),
            2,
            "the same-host plaintext sibling must never be sent"
        );
        assert!(client.http.requests[0]
            .url
            .starts_with("https://one.example/"));
        assert!(
            !client
                .http
                .requests
                .iter()
                .any(|request| request.url.starts_with("http://one.example/")),
            "no request may downgrade to plaintext on the failed authority"
        );
        assert!(client.http.requests[1]
            .url
            .starts_with("https://two.example/"));
        assert_eq!(client.telemetry.failovers, 1);
        assert_eq!(
            client.telemetry.last_successful_candidate.as_deref(),
            Some("cdn-1-https")
        );
    }

    #[test]
    fn only_a_transient_failure_is_worth_another_pass() {
        // A retry ceiling above this client exists for failures that can clear. A status, a malformed answer,
        // an invalid range, or a refused authorization is the service's own answer and repeats identically, so
        // the reader must not spend its ceiling - and four full candidate walks - on it.
        let transient = [
            CdnError::Transport {
                candidate: "cdn-0".to_owned(),
                failure: RetryFailure::ConnectTimeout,
                stage: TransportStage::Connect,
            },
            CdnError::Transport {
                candidate: "cdn-0".to_owned(),
                failure: RetryFailure::ConnectionReset,
                stage: TransportStage::Tls,
            },
            CdnError::HttpStatus {
                candidate: "cdn-0".to_owned(),
                status: 429,
                failure: RetryFailure::RateLimited,
            },
            // A redirect points elsewhere rather than answering about the content, so another pass is worth
            // its cost. Reading it as a refusal is what let one redirecting candidate end a whole download.
            CdnError::HttpStatus {
                candidate: "cdn-0".to_owned(),
                status: 302,
                failure: RetryFailure::InvalidResponse,
            },
            CdnError::Proxy {
                candidate: "cdn-0".to_owned(),
            },
        ];
        for error in transient {
            assert!(error.is_transient(), "{error:?}");
        }

        let permanent = [
            CdnError::HttpStatus {
                candidate: "cdn-0".to_owned(),
                status: 404,
                failure: RetryFailure::NotFound,
            },
            CdnError::HttpStatus {
                candidate: "cdn-0".to_owned(),
                status: 403,
                failure: RetryFailure::Forbidden,
            },
            CdnError::Unauthorized {
                candidate: "cdn-0".to_owned(),
                status: 401,
            },
            CdnError::Malformed {
                candidate: "cdn-0".to_owned(),
                reason: "header",
            },
            CdnError::InvalidRangeResponse {
                candidate: "cdn-0".to_owned(),
            },
            CdnError::InvalidRange,
            CdnError::NoCandidateAvailable,
            CdnError::Cancelled {
                candidate: "cdn-0".to_owned(),
            },
        ];
        for error in permanent {
            assert!(!error.is_transient(), "{error:?}");
        }
    }

    #[test]
    fn a_failed_https_authority_is_never_offered_in_plaintext_by_a_later_request() {
        // The same-host rule has to outlive the operation that saw the failure. `attempted` is rebuilt for
        // every fetch and the plaintext sibling's own failure count is still zero, so without a lifetime
        // record the second request would prefer `http://one.example/` over the HTTPS candidate that just
        // failed - the downgrade the rule exists to prevent. Synthetic hosts and values only.
        let http = FakeClient::new([
            Err(HttpError::TlsFailure(TlsFailureKind::Trust)),
            Ok((200, Some(3), vec![b"new".to_vec()])),
            Ok((200, Some(3), vec![b"con".to_vec()])),
        ]);
        let candidates = vec![
            candidate("cdn-0-https", "one.example", 0).with_scheme(CandidateScheme::Https),
            candidate("cdn-0-http", "one.example", 0).with_scheme(CandidateScheme::Http),
            candidate("cdn-1-https", "two.example", 1).with_scheme(CandidateScheme::Https),
        ];
        let mut material = access(candidates);
        material.candidate_authorizations = vec![
            CandidateAuthorization::new(
                "cdn-0-https",
                Some(Secret::new("token-one").unwrap()),
                Some(100),
            )
            .unwrap(),
            CandidateAuthorization::new(
                "cdn-0-http",
                Some(Secret::new("token-one").unwrap()),
                Some(100),
            )
            .unwrap(),
            CandidateAuthorization::new(
                "cdn-1-https",
                Some(Secret::new("token-two").unwrap()),
                Some(200),
            )
            .unwrap(),
        ];
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();

        assert_eq!(client.fetch_manifest().unwrap(), b"new");
        assert_eq!(client.fetch_manifest().unwrap(), b"con");

        assert_eq!(
            client.http.requests.len(),
            3,
            "the second fetch must not add a request to the excluded authority"
        );
        assert!(
            !client
                .http
                .requests
                .iter()
                .any(|request| request.url.starts_with("http://one.example/")),
            "no request may ever downgrade to plaintext on an authority whose HTTPS failed"
        );
        assert!(client.http.requests[2]
            .url
            .starts_with("https://two.example/"));
    }

    #[test]
    fn a_redirect_without_a_usable_location_fails_over_but_is_not_retried() {
        // Every candidate is tried inside one pass, but a malformed redirect is deterministic and must not
        // spend an outer retry ceiling repeating the same refused Location.
        let http = FakeClient::new([
            Ok((302, Some(0), Vec::new())),
            Ok((302, Some(0), Vec::new())),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("first", "one.example", 0),
                candidate("second", "two.example", 1),
            ]),
            config(8),
        )
        .unwrap();

        let error = client.fetch_manifest().unwrap_err();

        assert!(!error.is_transient(), "{error:?}");
        assert!(matches!(error, CdnError::RedirectRefused { .. }));
        assert_eq!(client.http.requests.len(), 2);
    }

    #[test]
    fn the_reported_failure_is_the_transient_one_not_the_last_candidate() {
        // The first candidate's connection dropped and the second answered 404. Reporting the 404 - only
        // because it happened to be last - retires a failure that can clear as one that cannot, which is
        // exactly how one device run produced both "failed" and "refused" for the same condition.
        let http = FakeClient::new([
            Err(HttpError::ConnectionReset),
            Ok((404, Some(0), Vec::new())),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("first", "one.example", 0),
                candidate("second", "two.example", 1),
            ]),
            config(8),
        )
        .unwrap();

        let error = client.fetch_manifest().unwrap_err();

        assert!(error.is_transient(), "{error:?}");
        // The failure kept is the first candidate's, not the 404 the second one answered with.
        assert!(format!("{error:?}").contains("\"first\""), "{error:?}");
    }

    #[test]
    fn a_permanent_status_on_one_candidate_does_not_stop_failover() {
        // A 404 maps to `RetryFailure::NotFound`, whose class is `Permanent`. The repository's candidate
        // model records that against the candidate that answered and lets the caller continue, so one node
        // answering 404 must not prevent a later candidate from being tried. Synthetic hosts only.
        let http = FakeClient::new([
            Ok((404, Some(0), Vec::new())),
            Ok((200, Some(3), vec![b"new".to_vec()])),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("first", "one.example", 0),
                candidate("second", "two.example", 1),
            ]),
            config(8),
        )
        .unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"new");
        assert_eq!(client.http.requests.len(), 2);
        assert!(client.http.requests[1].url.contains("two.example"));
        assert_eq!(client.telemetry.failovers, 1);
        assert_eq!(
            client.telemetry.last_successful_candidate.as_deref(),
            Some("second")
        );
    }

    /// A candidate that accepts the transport and then never answers the head is abandoned, and the manifest
    /// fetch continues on the next one.
    ///
    /// This is the shape a device showed as a long resolving stage with no content byte transferred: the walk
    /// spends one response-head allowance per node that stops speaking, so the head budget is the number that
    /// decides how long a host waits before the next node is tried. The failure stays a failover class, and the
    /// manifest that was fetched is the later candidate's. Synthetic hosts only.
    #[test]
    fn a_head_timeout_moves_the_manifest_fetch_on_to_the_next_candidate() {
        let http = FakeClient::new([
            Err(HttpError::HeadersTimeout),
            Ok((200, Some(2), vec![b"ok".to_vec()])),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("cdn-0-https", "one.example", 0),
                candidate("cdn-1-https", "two.example", 1),
            ]),
            config(8),
        )
        .unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"ok");
        assert_eq!(client.http.requests.len(), 2);
        assert!(client.http.requests[0]
            .url
            .starts_with("https://one.example/"));
        assert!(client.http.requests[1]
            .url
            .starts_with("https://two.example/"));
        assert_eq!(client.telemetry.failovers, 1);
        assert_eq!(
            client.telemetry.last_successful_candidate.as_deref(),
            Some("cdn-1-https")
        );
    }

    #[test]
    fn an_exact_whole_chunk_answer_satisfies_a_range_request() {
        // A CDN may ignore a whole-object range and answer 200. Exact length validation makes that answer
        // equivalent to the requested chunk, so no candidate failover is needed. Synthetic values.
        let http = FakeClient::new([
            Ok((200, Some(3), vec![b"new".to_vec()])),
            Ok((206, Some(3), vec![b"raw".to_vec()])),
        ])
        .with_range_header();
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("first", "one.example", 0),
                candidate("second", "two.example", 1),
            ]),
            CdnConfig {
                use_chunk_ranges: true,
                ..config(8)
            },
        )
        .unwrap();
        assert_eq!(
            client.fetch_chunk(ChunkId::from_bytes([9; 20]), 3).unwrap(),
            b"new"
        );
        assert_eq!(client.http.requests.len(), 1);
        assert!(client.http.requests[0].url.contains("one.example"));
        assert_eq!(client.telemetry.failovers, 0);
    }

    #[test]
    fn a_rate_limited_candidate_does_not_stop_failover() {
        // 429 maps to `RateLimited`, whose class is `RetrySameCandidate`. The repository's candidate model
        // treats that as "exclude this candidate, caller continues", so the answer must be recorded against
        // the candidate and the next one tried rather than ending the fetch.
        let http = FakeClient::new([
            Ok((429, Some(0), Vec::new())),
            Ok((200, Some(3), vec![b"new".to_vec()])),
        ]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("first", "one.example", 0),
                candidate("second", "two.example", 1),
            ]),
            config(8),
        )
        .unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"new");
        assert_eq!(client.http.requests.len(), 2);
        assert!(client.http.requests[1].url.contains("two.example"));
        assert_eq!(client.telemetry.failovers, 1);
    }

    #[test]
    fn a_cancelled_operation_returns_immediately_without_failover() {
        // `Cancelled` carries no retry class: cancellation is local to the operation, so another candidate
        // cannot answer it and the fetch must stop on the first attempt instead of walking the rest.
        let http = FakeClient::new([Err(HttpError::Cancelled)]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![
                candidate("first", "one.example", 0),
                candidate("second", "two.example", 1),
            ]),
            config(8),
        )
        .unwrap();
        assert!(matches!(
            client.fetch_manifest(),
            Err(CdnError::Cancelled { .. })
        ));
        assert_eq!(client.http.requests.len(), 1);
    }

    #[test]
    fn the_default_configuration_chooses_an_executable_proxy_policy() {
        // The concrete client refuses `System` and `Profile` before it connects, and that refusal is a
        // failover class, so the old `System` default made a client built from `CdnConfig::default()` exhaust
        // every candidate as `proxy` without opening a socket. `Direct` is the policy it can execute, and a
        // non-direct policy remains an explicit caller choice.
        assert_eq!(CdnConfig::default().proxy, ProxyPolicy::Direct);
        let http = FakeClient::new([Ok((200, Some(2), vec![b"ok".to_vec()]))]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            CdnConfig::default(),
        )
        .unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"ok");
        assert_eq!(client.http.requests[0].proxy, ProxyPolicy::Direct);
    }

    #[test]
    fn an_explicit_proxy_requires_the_any_address_policy() {
        let public_proxy = CdnConfig {
            proxy: ProxyPolicy::Endpoint {
                scheme: ProxyScheme::Http,
                host: "proxy.example".to_owned(),
                port: 8080,
                authorization: None,
            },
            ..CdnConfig::default()
        };
        assert!(matches!(
            CdnClient::new(
                FakeClient::new([]),
                Trust,
                Refresher::default(),
                access(vec![candidate("edge", "cdn.example", 0)]),
                public_proxy,
            ),
            Err(CdnError::InvalidPolicy(
                "an explicit proxy requires the Any address policy"
            ))
        ));

        let trusted_proxy = CdnConfig {
            address_policy: AddressPolicy::Any,
            proxy: ProxyPolicy::Endpoint {
                scheme: ProxyScheme::Http,
                host: "proxy.example".to_owned(),
                port: 8080,
                authorization: None,
            },
            ..CdnConfig::default()
        };
        let mut client = CdnClient::new(
            FakeClient::new([Ok((200, Some(2), vec![b"ok".to_vec()]))]),
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            trusted_proxy,
        )
        .unwrap();
        assert_eq!(client.fetch_manifest().unwrap(), b"ok");
        assert!(!client.http.requests[0].must_be_public);
    }

    #[test]
    fn failover_uses_the_authorization_bound_to_each_candidate() {
        let http = FakeClient::new([
            Err(HttpError::ConnectionReset),
            Ok((200, Some(2), vec![b"ok".to_vec()])),
        ]);
        let candidates = vec![
            candidate("first", "one.example", 0),
            candidate("second", "two.example", 1),
        ];
        let mut material = access(candidates);
        material.candidate_authorizations = vec![
            CandidateAuthorization::new(
                "first",
                Some(Secret::new("token-one").unwrap()),
                Some(100),
            )
            .unwrap(),
            CandidateAuthorization::new(
                "second",
                Some(Secret::new("token-two").unwrap()),
                Some(200),
            )
            .unwrap(),
        ];
        let mut client =
            CdnClient::new(http, Trust, Refresher::default(), material, config(8)).unwrap();
        assert_eq!(
            client.fetch_chunk(ChunkId::from_bytes([5; 20]), 2).unwrap(),
            b"ok"
        );
        assert_eq!(
            client.http.requests[0]
                .authorization
                .as_ref()
                .map(Secret::expose),
            Some("token-one")
        );
        assert_eq!(
            client.http.requests[1]
                .authorization
                .as_ref()
                .map(Secret::expose),
            Some("token-two")
        );
    }

    #[test]
    fn rejects_invalid_candidate_authorization_mappings() {
        let candidates = vec![candidate("edge", "cdn.example", 0)];
        let mut material = access(candidates);
        material.candidate_authorizations = vec![CandidateAuthorization::new(
            "other",
            Some(Secret::new("token").unwrap()),
            Some(100),
        )
        .unwrap()];
        assert!(matches!(
            CdnClient::new(
                FakeClient::new([]),
                Trust,
                Refresher::default(),
                material,
                config(8),
            ),
            Err(CdnError::InvalidAccessMaterial(_))
        ));
    }

    #[test]
    fn rejects_declared_actual_and_configured_length_violations() {
        let id = ChunkId::from_bytes([2; 20]);
        let http = FakeClient::new([Ok((200, Some(3), vec![b"abc".to_vec()]))]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();
        assert!(matches!(
            client.fetch_chunk(id, 4),
            Err(CdnError::InvalidResponse { .. })
        ));

        let http = FakeClient::new([Ok((200, None, vec![b"abc".to_vec(), b"def".to_vec()]))]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(5),
        )
        .unwrap();
        assert!(matches!(
            client.fetch_manifest(),
            Err(CdnError::InvalidResponse {
                error: ResponseError::BodyTooLarge { .. },
                ..
            })
        ));
    }

    #[test]
    fn balances_load_counters_and_propagates_transport_policy() {
        let http = FakeClient::new([Err(HttpError::ConnectionClosed)]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();
        let error = client
            .fetch_chunk(ChunkId::from_bytes([3; 20]), 4)
            .unwrap_err();
        assert!(matches!(error, CdnError::Transport { .. }));
        assert_eq!(client.telemetry.active_requests, 0);
        assert_eq!(client.telemetry.peak_active_requests, 1);
        assert_eq!(client.candidate_active_requests("edge"), Some(0));
        let request = &client.http.requests[0];
        assert_eq!(request.proxy, ProxyPolicy::Profile("corp-proxy".to_owned()));
        assert_eq!(request.trust_profile, "system-trust");
        assert_eq!(
            request.deadlines,
            RequestDeadlines {
                connect: Duration::from_secs(1),
                headers: Duration::from_secs(3),
                first_byte: Duration::from_secs(6),
                no_progress: Duration::from_secs(4),
                total: Duration::from_secs(13),
            }
        );
    }

    #[test]
    fn a_transport_failure_names_the_network_layer_it_stopped_at() {
        // The host client's typed failure is the only place the layer survives, and the redacted word
        // has to say which one: a name that did not resolve, a connection nothing accepted and a
        // failed TLS handshake all read as the same `transport` otherwise. Synthetic values only.
        for (http_error, expected_stage, expected_word, expected_failure) in [
            (
                HttpError::DnsFailure,
                TransportStage::Dns,
                "transport_dns",
                RetryFailure::InvalidResponse,
            ),
            (
                HttpError::AddressPolicyRefused,
                TransportStage::AddressPolicy,
                "transport_address_policy",
                RetryFailure::InvalidResponse,
            ),
            (
                HttpError::ConnectFailure,
                TransportStage::Connect,
                "transport_connect",
                RetryFailure::ConnectionClosed,
            ),
            (
                HttpError::ConnectTimeout,
                TransportStage::Connect,
                "transport_connect",
                RetryFailure::ConnectTimeout,
            ),
            (
                HttpError::TlsFailure(TlsFailureKind::Trust),
                TransportStage::TlsTrust,
                "transport_tls_trust",
                RetryFailure::InvalidResponse,
            ),
            (
                HttpError::TlsFailure(TlsFailureKind::Alert),
                TransportStage::TlsAlert,
                "transport_tls_alert",
                RetryFailure::InvalidResponse,
            ),
            (
                HttpError::TlsFailure(TlsFailureKind::Other),
                TransportStage::Tls,
                "transport_tls",
                RetryFailure::InvalidResponse,
            ),
            (
                HttpError::ConnectionClosed,
                TransportStage::Other,
                "transport",
                RetryFailure::ConnectionClosed,
            ),
        ] {
            let http = FakeClient::new([Err(http_error)]);
            let mut client = CdnClient::new(
                http,
                Trust,
                Refresher::default(),
                access(vec![candidate("edge", "cdn.example", 0)]),
                config(8),
            )
            .unwrap();
            let error = client.fetch_manifest().unwrap_err();
            assert_eq!(
                error.transport_stage_word().unwrap_or("transport"),
                expected_word
            );
            assert_eq!(
                error,
                CdnError::Transport {
                    candidate: "edge".to_owned(),
                    failure: expected_failure,
                    stage: expected_stage,
                }
            );
        }
    }

    #[test]
    fn chunk_source_adapter_returns_encoded_payload_and_sanitized_failure() {
        let http = FakeClient::new([Ok((200, Some(3), vec![b"raw".to_vec()]))]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();
        let chunk = ManifestChunk {
            id: ChunkId::from_bytes([4; 20]),
            offset: 0,
            compressed_size: 3,
            uncompressed_size: 3,
            checksum: 0,
            compression: ChunkCompression::Stored,
        };
        assert_eq!(ChunkSource::fetch(&mut client, &chunk).unwrap(), b"raw");

        let http = FakeClient::new([Ok((404, Some(0), Vec::new()))]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            config(8),
        )
        .unwrap();
        let error = ChunkSource::fetch(&mut client, &chunk).unwrap_err();
        assert!(matches!(error, DownloadError::SourcePermanent(_)));
        assert_eq!(error.retry_disposition(), RetryDisposition::Permanent);
        assert!(!error.to_string().contains("initial-token"));
    }

    #[test]
    fn ranged_chunks_require_a_matching_partial_response() {
        let http = FakeClient::new([Ok((206, Some(3), vec![b"raw".to_vec()]))]);
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            CdnConfig {
                use_chunk_ranges: true,
                ..config(8)
            },
        )
        .unwrap();
        client.http.outcomes[0] = Ok((206, Some(3), vec![b"raw".to_vec()]));
        assert!(matches!(
            client.fetch_chunk(ChunkId::from_bytes([6; 20]), 3),
            Err(CdnError::InvalidRangeResponse { .. })
        ));

        let http = FakeClient::new([Ok((206, Some(3), vec![b"raw".to_vec()]))]).with_range_header();
        let mut client = CdnClient::new(
            http,
            Trust,
            Refresher::default(),
            access(vec![candidate("edge", "cdn.example", 0)]),
            CdnConfig {
                use_chunk_ranges: true,
                ..config(8)
            },
        )
        .unwrap();
        assert_eq!(
            client.fetch_chunk(ChunkId::from_bytes([6; 20]), 3).unwrap(),
            b"raw"
        );
        assert_eq!(client.http.requests[0].range, ByteRange::new(0, 2).ok());
    }

    #[test]
    fn provider_classification_rejects_substring_and_suffix_impostors() {
        let hosts = [
            "steamcontent.tukjkmec.com.evil.example",
            "notsteamcontent.tukjkmec.com",
            "fakeeccdnx.com",
            "eccdnx.com.evil.example",
            "cdn-qc.content.steamchina.com.evil.example",
            "cdn-qc.content.steamchina.com.attacker",
            "notalibabacloud.example",
            "steamcontent.com.evil.example",
            "notsteamcontent.com",
            "fake163.com",
            "notfastly.example",
        ];
        for host in hosts {
            assert_eq!(provider_from_hostname(host), CdnProvider::Other, "{host}");
        }
    }

    #[test]
    fn provider_classification_prefers_specific_routes_over_generic_steam_suffixes() {
        let cases = [
            (
                "steampipe.steamcontent.tukjkmec.com",
                CdnProvider::HuaweiCloud,
            ),
            ("st.dl.eccdnx.com", CdnProvider::BaishanCloud),
            ("st.dl.bscstorage.net", CdnProvider::BaishanCloud),
            ("st.dl.pinyuncloud.com", CdnProvider::BaishanCloud),
            ("dl.steam.clngaa.com", CdnProvider::SinaCloud),
            ("cdn-ws.content.steamchina.com", CdnProvider::ChinaNetCenter),
            ("cdn-qc.content.steamchina.com", CdnProvider::TencentCloud),
            ("cdn-ali.content.steamchina.com", CdnProvider::AlibabaCloud),
            ("xz.pphimalayanrt.com", CdnProvider::AlibabaCloud),
            ("lv.quenlujq.cn", CdnProvider::AlibabaCloud),
            (
                "alibaba.cdn.steampipe.steamcontent.com",
                CdnProvider::AlibabaCloud,
            ),
            ("fastly.cdn.steampipe.steamcontent.com", CdnProvider::Fastly),
            ("edge.steam-dns.top.comcast.net", CdnProvider::Edgecast),
            ("cache17-hkg1.steamcontent.com", CdnProvider::Valve),
        ];
        for (host, expected) in cases {
            assert_eq!(provider_from_hostname(host), expected, "{host}");
        }
    }
}
