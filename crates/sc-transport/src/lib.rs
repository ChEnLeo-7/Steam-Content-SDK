//! Runtime-free transport primitives for bounded content and Steam CM work.
//!
//! This crate owns wire-safe validation and deterministic policy, not sockets, TLS, DNS, an async
//! runtime, or a live Steam connection.  Hosts inject [`ByteSource`] implementations at the edge.
//! The HTTP-like response model is intentionally small enough to adapt to any host networking
//! stack, while the CM frame codec and request correlation types remain usable in synchronous
//! tests and platform adapters.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

/// Process-wide active-fetch limits shared by complete downloads and range playback.
pub const MAX_PROCESS_ACTIVE_FETCHES: usize = 48;
pub const MAX_PROCESS_IN_FLIGHT_FETCH_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
struct ActiveFetchState {
    active_fetches: usize,
    in_flight_bytes: u64,
}

/// A cancellable process-wide admission lease for one CDN fetch.
pub struct ActiveFetchLease {
    bytes: u64,
}

impl Drop for ActiveFetchLease {
    fn drop(&mut self) {
        let governor = active_fetch_governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.active_fetches = state.active_fetches.saturating_sub(1);
        state.in_flight_bytes = state.in_flight_bytes.saturating_sub(self.bytes);
        governor.changed.notify_all();
    }
}

struct ActiveFetchGovernor {
    state: Mutex<ActiveFetchState>,
    changed: Condvar,
}

fn active_fetch_governor() -> &'static ActiveFetchGovernor {
    static GOVERNOR: OnceLock<ActiveFetchGovernor> = OnceLock::new();
    GOVERNOR.get_or_init(|| ActiveFetchGovernor {
        state: Mutex::new(ActiveFetchState {
            active_fetches: 0,
            in_flight_bytes: 0,
        }),
        changed: Condvar::new(),
    })
}

/// Acquires shared process-wide active-fetch capacity, waiting cooperatively for cancellation.
pub fn acquire_active_fetch(
    estimated_bytes: u64,
    cancellation: &OperationCancellation,
) -> Option<ActiveFetchLease> {
    let bytes = estimated_bytes.min(MAX_PROCESS_IN_FLIGHT_FETCH_BYTES);
    let governor = active_fetch_governor();
    let mut state = governor
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        if cancellation.is_cancelled() {
            return None;
        }
        let available = state.active_fetches < MAX_PROCESS_ACTIVE_FETCHES
            && state
                .in_flight_bytes
                .checked_add(bytes)
                .is_some_and(|total| total <= MAX_PROCESS_IN_FLIGHT_FETCH_BYTES);
        if available {
            state.active_fetches += 1;
            state.in_flight_bytes += bytes;
            return Some(ActiveFetchLease { bytes });
        }
        let (next, _) = governor
            .changed
            .wait_timeout(state, Duration::from_millis(20))
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state = next;
    }
}

/// Cloneable cooperative cancellation and byte accounting for one bounded transport operation.
///
/// Clones identify the same operation. Cancellation is normal control flow: users of this signal must stop
/// bounded I/O promptly and must not reinterpret the signal as a retryable transport failure.
#[derive(Default)]
struct OperationCancellationInner {
    cancelled: AtomicBool,
    received_bytes: AtomicU64,
    children: Mutex<BTreeMap<u64, Weak<OperationCancellationInner>>>,
    next_child: AtomicU64,
    next_hook: AtomicU64,
    hooks: Mutex<BTreeMap<u64, Box<dyn Fn() + Send + Sync + 'static>>>,
}

/// Removes one child registration when the last child token owner goes away.
struct ChildRegistration {
    parent: Weak<OperationCancellationInner>,
    id: u64,
}

impl Drop for ChildRegistration {
    fn drop(&mut self) {
        if let Some(parent) = self.parent.upgrade() {
            parent
                .children
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&self.id);
        }
    }
}

/// Cloneable cooperative cancellation and byte accounting for one bounded transport operation.
#[derive(Clone)]
pub struct OperationCancellation {
    inner: Arc<OperationCancellationInner>,
    // Every clone shares these registrations. They are removed only after the last child clone drops.
    _parent_registrations: Arc<Vec<ChildRegistration>>,
}

impl Default for OperationCancellation {
    fn default() -> Self {
        Self {
            inner: Arc::new(OperationCancellationInner::default()),
            _parent_registrations: Arc::new(Vec::new()),
        }
    }
}

impl fmt::Debug for OperationCancellation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OperationCancellation")
            .field("cancelled", &self.is_cancelled())
            .field("received_bytes", &self.received_bytes())
            .finish()
    }
}

/// Removes one live transport wake-up hook when the request no longer owns its socket.
pub struct CancellationRegistration {
    inner: Weak<OperationCancellationInner>,
    id: Option<u64>,
}

impl Drop for CancellationRegistration {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        if let Some(inner) = self.inner.upgrade() {
            inner
                .hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&id);
        }
    }
}

impl OperationCancellation {
    /// Creates an active operation signal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a child with request-local byte accounting that follows one parent cancellation.
    pub fn child(parent: &Self) -> Self {
        Self::from_parents([parent])
    }

    /// Creates a child cancelled when either parent is cancelled.
    pub fn linked(first: &Self, second: &Self) -> Self {
        Self::from_parents([first, second])
    }

    fn from_parents<'a>(parents: impl IntoIterator<Item = &'a Self>) -> Self {
        let child = Self::new();
        let registrations = parents
            .into_iter()
            .filter_map(|parent| parent.link_child(&child))
            .collect();
        Self {
            inner: child.inner,
            _parent_registrations: Arc::new(registrations),
        }
    }

    fn link_child(&self, child: &Self) -> Option<ChildRegistration> {
        if self.is_cancelled() {
            child.cancel();
            return None;
        }
        let id = self.inner.next_child.fetch_add(1, Ordering::Relaxed);
        let mut children = self
            .inner
            .children
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.is_cancelled() {
            drop(children);
            child.cancel();
            return None;
        }
        children.insert(id, Arc::downgrade(&child.inner));
        Some(ChildRegistration {
            parent: Arc::downgrade(&self.inner),
            id,
        })
    }

    /// Registers a bounded transport wake-up action such as socket shutdown.
    ///
    /// A hook registered after cancellation runs immediately. Hooks are owned by this operation token and are
    /// discarded with it; implementations must make hooks idempotent.
    pub fn register_cancel_hook(
        &self,
        hook: impl Fn() + Send + Sync + 'static,
    ) -> CancellationRegistration {
        if self.is_cancelled() {
            hook();
            return CancellationRegistration {
                inner: Weak::new(),
                id: None,
            };
        }
        let id = self.inner.next_hook.fetch_add(1, Ordering::Relaxed);
        let mut hooks = self
            .inner
            .hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.is_cancelled() {
            drop(hooks);
            hook();
            CancellationRegistration {
                inner: Weak::new(),
                id: None,
            }
        } else {
            hooks.insert(id, Box::new(hook));
            CancellationRegistration {
                inner: Arc::downgrade(&self.inner),
                id: Some(id),
            }
        }
    }

    /// Requests cancellation. Repeated calls are harmless.
    pub fn cancel(&self) {
        if self.inner.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let hooks = {
            let mut hooks = self
                .inner
                .hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *hooks)
        };
        for (_, hook) in hooks {
            hook();
        }
        let children = {
            let mut children = self
                .inner
                .children
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *children)
        };
        for child in children.into_values().filter_map(|child| child.upgrade()) {
            Self {
                inner: child,
                _parent_registrations: Arc::new(Vec::new()),
            }
            .cancel();
        }
    }

    /// Whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Response bytes observed before cancellation or completion.
    pub fn received_bytes(&self) -> u64 {
        self.inner.received_bytes.load(Ordering::Acquire)
    }

    /// Records one non-empty body read with saturating accounting.
    pub fn record_received_bytes(&self, bytes: usize) {
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        let _ = self.inner.received_bytes.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |current| Some(current.saturating_add(bytes)),
        );
    }
}

impl PartialEq for OperationCancellation {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for OperationCancellation {}

/// Explicit proxy protocol selected by a host-owned route.
///
/// `Socks5` uses SOCKS5 CONNECT with domain-name addressing, so the proxy resolves DNS. The `socks://`
/// spelling is an alias for SOCKS5; SOCKS4 is not supported.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ProxyScheme {
    /// Cleartext connection to the proxy followed by HTTP CONNECT.
    #[default]
    Http,
    /// TLS verified against the proxy host, followed by HTTP CONNECT.
    Https,
    /// Credentialless SOCKS5 CONNECT with proxy-side DNS resolution.
    Socks5,
}

/// A source of received bytes supplied by an external transport implementation.
pub trait ByteSource {
    /// The source-specific error returned when reading fails.
    type Error: fmt::Display;

    /// Reads the next non-empty byte chunk, or `None` after a clean end of stream.
    ///
    /// Implementations must not return an empty `Some` chunk.  Returning one is treated as a
    /// protocol error by [`BoundedBody`], because it makes progress accounting ambiguous.
    fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, Self::Error>;
}

/// A response header represented without coupling to a particular HTTP library.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Header {
    name: String,
    value: String,
}

impl Header {
    /// Creates a validated response header.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Result<Self, ResponseError> {
        let name = name.into();
        let value = value.into();
        if !is_valid_header_name(&name) {
            return Err(ResponseError::InvalidHeaderName);
        }
        if value
            .bytes()
            .any(|byte| byte == b'\r' || byte == b'\n' || byte == 0)
        {
            return Err(ResponseError::InvalidHeaderValue);
        }
        Ok(Self { name, value })
    }

    /// Returns the header name exactly as supplied.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the header value exactly as supplied.
    pub fn value(&self) -> &str {
        &self.value
    }
}

fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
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

/// Bounds for response headers and body bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BodyLimits {
    /// Maximum number of headers in one response.
    pub max_headers: u32,
    /// Maximum UTF-8 bytes in an individual header name.
    pub max_header_name_bytes: u32,
    /// Maximum UTF-8 bytes in an individual header value.
    pub max_header_value_bytes: u32,
    /// Maximum response body bytes retained or delivered by this abstraction.
    pub max_body_bytes: u64,
    /// Maximum bytes returned by one [`BoundedBody::read_chunk`] call.
    pub max_chunk_bytes: u64,
}

impl Default for BodyLimits {
    fn default() -> Self {
        Self {
            max_headers: 128,
            max_header_name_bytes: 256,
            max_header_value_bytes: 8 * 1024,
            max_body_bytes: 64 * 1024 * 1024,
            max_chunk_bytes: 1024 * 1024,
        }
    }
}

/// Errors raised while validating a response or consuming its bounded body.
#[derive(Debug, Eq, PartialEq)]
pub enum ResponseError {
    /// The response status is outside the HTTP status range.
    InvalidStatus(u16),
    /// A header name contains a forbidden byte or is empty.
    InvalidHeaderName,
    /// A header value contains a line break or NUL.
    InvalidHeaderValue,
    /// The response has more headers than allowed.
    TooManyHeaders { count: u64, limit: u64 },
    /// A header name is too large.
    HeaderNameTooLarge { actual: u64, limit: u64 },
    /// A header value is too large.
    HeaderValueTooLarge { actual: u64, limit: u64 },
    /// The declared body is larger than the configured bound.
    BodyTooLarge { declared: u64, limit: u64 },
    /// A source returned an invalid empty chunk.
    EmptyChunk,
    /// A source returned more bytes than the configured per-read bound.
    ChunkTooLarge { actual: u64, limit: u64 },
    /// The source ended before a declared body length was delivered.
    BodyTruncated { received: u64, expected: u64 },
    /// The source delivered more bytes than a declared body length.
    BodyOverflow { received: u64, expected: u64 },
    /// The source returned an error. The source's diagnostic is intentionally not retained here,
    /// because an injected error message is not assumed to be bounded or sanitized.
    SourceFailure,
    /// A byte counter overflowed while consuming the body.
    ArithmeticOverflow,
}

impl fmt::Display for ResponseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidStatus(status) => write!(formatter, "invalid response status {status}"),
            Self::InvalidHeaderName => formatter.write_str("invalid response header name"),
            Self::InvalidHeaderValue => formatter.write_str("invalid response header value"),
            Self::TooManyHeaders { count, limit } => {
                write!(formatter, "response has {count} headers, limit is {limit}")
            }
            Self::HeaderNameTooLarge { actual, limit } => {
                write!(formatter, "header name is {actual} bytes, limit is {limit}")
            }
            Self::HeaderValueTooLarge { actual, limit } => {
                write!(
                    formatter,
                    "header value is {actual} bytes, limit is {limit}"
                )
            }
            Self::BodyTooLarge { declared, limit } => {
                write!(formatter, "body is {declared} bytes, limit is {limit}")
            }
            Self::EmptyChunk => formatter.write_str("byte source returned an empty chunk"),
            Self::ChunkTooLarge { actual, limit } => {
                write!(
                    formatter,
                    "source chunk is {actual} bytes, limit is {limit}"
                )
            }
            Self::BodyTruncated { received, expected } => {
                write!(
                    formatter,
                    "body ended at {received} bytes, expected {expected}"
                )
            }
            Self::BodyOverflow { received, expected } => {
                write!(
                    formatter,
                    "body reached {received} bytes, expected {expected}"
                )
            }
            Self::SourceFailure => formatter.write_str("byte source failed"),
            Self::ArithmeticOverflow => formatter.write_str("body byte count overflowed"),
        }
    }
}

impl std::error::Error for ResponseError {}

/// A bounded HTTP-like response independent of any networking implementation.
#[derive(Debug)]
pub struct Response<S> {
    status: u16,
    headers: Vec<Header>,
    body: BoundedBody<S>,
}

impl<S> Response<S> {
    /// Builds a response and validates all metadata before exposing its body.
    pub fn new(
        status: u16,
        headers: Vec<Header>,
        source: S,
        declared_length: Option<u64>,
        limits: BodyLimits,
    ) -> Result<Self, ResponseError> {
        if !(100..=599).contains(&status) {
            return Err(ResponseError::InvalidStatus(status));
        }
        let header_count =
            u64::try_from(headers.len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
        if header_count > u64::from(limits.max_headers) {
            return Err(ResponseError::TooManyHeaders {
                count: header_count,
                limit: u64::from(limits.max_headers),
            });
        }
        for header in &headers {
            let name_len =
                u64::try_from(header.name.len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
            if name_len > u64::from(limits.max_header_name_bytes) {
                return Err(ResponseError::HeaderNameTooLarge {
                    actual: name_len,
                    limit: u64::from(limits.max_header_name_bytes),
                });
            }
            let value_len =
                u64::try_from(header.value.len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
            if value_len > u64::from(limits.max_header_value_bytes) {
                return Err(ResponseError::HeaderValueTooLarge {
                    actual: value_len,
                    limit: u64::from(limits.max_header_value_bytes),
                });
            }
        }
        let body = BoundedBody::new(source, declared_length, limits)?;
        Ok(Self {
            status,
            headers,
            body,
        })
    }

    /// Returns the three-digit response status.
    pub const fn status(&self) -> u16 {
        self.status
    }

    /// Returns response headers in their original order.
    pub fn headers(&self) -> &[Header] {
        &self.headers
    }

    /// Returns the body reader.
    pub fn body(&mut self) -> &mut BoundedBody<S> {
        &mut self.body
    }

    /// Consumes the response and returns its body reader.
    pub fn into_body(self) -> BoundedBody<S> {
        self.body
    }
}

/// A body reader that enforces declared and configured byte limits.
#[derive(Debug)]
pub struct BoundedBody<S> {
    source: S,
    declared_length: Option<u64>,
    received: u64,
    limits: BodyLimits,
    finished: bool,
}

impl<S> BoundedBody<S> {
    fn new(
        source: S,
        declared_length: Option<u64>,
        limits: BodyLimits,
    ) -> Result<Self, ResponseError> {
        if limits.max_chunk_bytes == 0 {
            return Err(ResponseError::ChunkTooLarge {
                actual: 0,
                limit: 0,
            });
        }
        if let Some(declared) = declared_length {
            if declared > limits.max_body_bytes {
                return Err(ResponseError::BodyTooLarge {
                    declared,
                    limit: limits.max_body_bytes,
                });
            }
        }
        Ok(Self {
            source,
            declared_length,
            received: 0,
            limits,
            finished: false,
        })
    }

    /// Reads one bounded body chunk. `None` means the body is complete.
    pub fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, ResponseError>
    where
        S: ByteSource,
    {
        if self.finished {
            return Ok(None);
        }
        let chunk = self
            .source
            .read_chunk()
            .map_err(|_| ResponseError::SourceFailure)?;
        let Some(chunk) = chunk else {
            self.finished = true;
            if let Some(expected) = self.declared_length {
                if self.received != expected {
                    return Err(ResponseError::BodyTruncated {
                        received: self.received,
                        expected,
                    });
                }
            }
            return Ok(None);
        };
        if chunk.is_empty() {
            return Err(ResponseError::EmptyChunk);
        }
        let chunk_len =
            u64::try_from(chunk.len()).map_err(|_| ResponseError::ArithmeticOverflow)?;
        if chunk_len > self.limits.max_chunk_bytes {
            return Err(ResponseError::ChunkTooLarge {
                actual: chunk_len,
                limit: self.limits.max_chunk_bytes,
            });
        }
        let next = self
            .received
            .checked_add(chunk_len)
            .ok_or(ResponseError::ArithmeticOverflow)?;
        if next > self.limits.max_body_bytes {
            return Err(ResponseError::BodyTooLarge {
                declared: next,
                limit: self.limits.max_body_bytes,
            });
        }
        if let Some(expected) = self.declared_length {
            if next > expected {
                return Err(ResponseError::BodyOverflow {
                    received: next,
                    expected,
                });
            }
        }
        self.received = next;
        Ok(Some(chunk))
    }

    /// Returns bytes delivered so far.
    pub const fn received_bytes(&self) -> u64 {
        self.received
    }

    /// Returns the declared body length, if the response supplied one.
    pub const fn declared_length(&self) -> Option<u64> {
        self.declared_length
    }

    /// Returns whether the source has reached a validated end of body.
    pub const fn is_finished(&self) -> bool {
        self.finished
    }
}

/// The fixed CM frame header width: a little-endian u32 payload length.
pub const CM_FRAME_PREFIX_LEN: usize = 4;

/// Bounds used by CM frame encoding and decoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameLimits {
    /// Maximum payload bytes in one frame.
    pub max_payload_bytes: u64,
    /// Maximum buffered bytes retained while incrementally decoding.
    pub max_buffered_bytes: u64,
}

impl Default for FrameLimits {
    fn default() -> Self {
        Self {
            max_payload_bytes: 8 * 1024 * 1024,
            max_buffered_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Frame codec failures, including malformed and oversized input.
#[derive(Debug, Eq, PartialEq)]
pub enum FrameError {
    /// The configured limits cannot represent a valid frame prefix.
    InvalidLimits,
    /// The payload is larger than the configured or wire limit.
    PayloadTooLarge { length: u64, limit: u64 },
    /// The input contains fewer bytes than the prefix or payload requires.
    Truncated { needed: u64, available: u64 },
    /// A frame buffer would exceed the configured buffered-byte limit.
    BufferTooLarge { requested: u64, limit: u64 },
    /// The input contains more than one frame.
    TrailingBytes { count: u64 },
    /// A bounded allocation was rejected by the allocator.
    AllocationFailed,
    /// A vector reservation or byte count overflowed.
    ArithmeticOverflow,
}

impl fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("frame limits are invalid"),
            Self::PayloadTooLarge { length, limit } => {
                write!(
                    formatter,
                    "frame payload is {length} bytes, limit is {limit}"
                )
            }
            Self::Truncated { needed, available } => {
                write!(
                    formatter,
                    "frame needs {needed} bytes, only {available} available"
                )
            }
            Self::BufferTooLarge { requested, limit } => {
                write!(
                    formatter,
                    "frame buffer needs {requested} bytes, limit is {limit}"
                )
            }
            Self::TrailingBytes { count } => {
                write!(formatter, "frame has {count} trailing bytes")
            }
            Self::AllocationFailed => formatter.write_str("frame buffer allocation failed"),
            Self::ArithmeticOverflow => formatter.write_str("frame size arithmetic overflowed"),
        }
    }
}

impl std::error::Error for FrameError {}

fn validate_frame_limits(limits: FrameLimits) -> Result<(), FrameError> {
    if limits.max_payload_bytes > u64::from(u32::MAX)
        || limits.max_buffered_bytes < u64::from(CM_FRAME_PREFIX_LEN as u32)
        || limits
            .max_payload_bytes
            .checked_add(u64::from(CM_FRAME_PREFIX_LEN as u32))
            .is_none_or(|frame_bytes| frame_bytes > limits.max_buffered_bytes)
    {
        return Err(FrameError::InvalidLimits);
    }
    Ok(())
}

/// Encodes one CM payload as a little-endian length-prefixed frame.
pub fn encode_frame(payload: &[u8], limits: FrameLimits) -> Result<Vec<u8>, FrameError> {
    validate_frame_limits(limits)?;
    let payload_len = u64::try_from(payload.len()).map_err(|_| FrameError::ArithmeticOverflow)?;
    if payload_len > limits.max_payload_bytes || payload_len > u64::from(u32::MAX) {
        return Err(FrameError::PayloadTooLarge {
            length: payload_len,
            limit: limits.max_payload_bytes.min(u64::from(u32::MAX)),
        });
    }
    let total_len = payload_len
        .checked_add(u64::from(CM_FRAME_PREFIX_LEN as u32))
        .ok_or(FrameError::ArithmeticOverflow)?;
    if total_len > limits.max_buffered_bytes {
        return Err(FrameError::BufferTooLarge {
            requested: total_len,
            limit: limits.max_buffered_bytes,
        });
    }
    let output_len = usize::try_from(total_len).map_err(|_| FrameError::ArithmeticOverflow)?;
    let mut encoded = Vec::new();
    encoded
        .try_reserve_exact(output_len)
        .map_err(|_| FrameError::AllocationFailed)?;
    let payload_len = u32::try_from(payload_len).map_err(|_| FrameError::ArithmeticOverflow)?;
    encoded.extend_from_slice(&payload_len.to_le_bytes());
    encoded.extend_from_slice(payload);
    Ok(encoded)
}

/// Decodes exactly one complete CM frame from `input`.
pub fn decode_frame(input: &[u8], limits: FrameLimits) -> Result<&[u8], FrameError> {
    validate_frame_limits(limits)?;
    if input.len() < CM_FRAME_PREFIX_LEN {
        return Err(FrameError::Truncated {
            needed: u64::from(CM_FRAME_PREFIX_LEN as u32),
            available: u64::try_from(input.len()).map_err(|_| FrameError::ArithmeticOverflow)?,
        });
    }
    let payload_len = u64::from(u32::from_le_bytes([input[0], input[1], input[2], input[3]]));
    if payload_len > limits.max_payload_bytes {
        return Err(FrameError::PayloadTooLarge {
            length: payload_len,
            limit: limits.max_payload_bytes,
        });
    }
    let frame_len = payload_len
        .checked_add(u64::from(CM_FRAME_PREFIX_LEN as u32))
        .ok_or(FrameError::ArithmeticOverflow)?;
    if frame_len > limits.max_buffered_bytes {
        return Err(FrameError::BufferTooLarge {
            requested: frame_len,
            limit: limits.max_buffered_bytes,
        });
    }
    let available = u64::try_from(input.len()).map_err(|_| FrameError::ArithmeticOverflow)?;
    if available > limits.max_buffered_bytes {
        return Err(FrameError::BufferTooLarge {
            requested: available,
            limit: limits.max_buffered_bytes,
        });
    }
    if available < frame_len {
        return Err(FrameError::Truncated {
            needed: frame_len,
            available,
        });
    }
    let frame_len = usize::try_from(frame_len).map_err(|_| FrameError::ArithmeticOverflow)?;
    if input.len() != frame_len {
        return Err(FrameError::TrailingBytes {
            count: available
                .checked_sub(u64::try_from(frame_len).map_err(|_| FrameError::ArithmeticOverflow)?)
                .ok_or(FrameError::ArithmeticOverflow)?,
        });
    }
    Ok(&input[CM_FRAME_PREFIX_LEN..frame_len])
}

/// Incremental CM frame decoder for a source that can split prefixes and payloads arbitrarily.
#[derive(Debug)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
    limits: FrameLimits,
}

impl FrameDecoder {
    /// Creates an empty decoder with checked limits.
    pub fn new(limits: FrameLimits) -> Result<Self, FrameError> {
        validate_frame_limits(limits)?;
        Ok(Self {
            buffer: Vec::new(),
            limits,
        })
    }

    /// Adds bytes and returns all complete frames in input order.
    pub fn push(&mut self, input: &[u8]) -> Result<Vec<Vec<u8>>, FrameError> {
        let requested = u64::try_from(self.buffer.len())
            .map_err(|_| FrameError::ArithmeticOverflow)?
            .checked_add(u64::try_from(input.len()).map_err(|_| FrameError::ArithmeticOverflow)?)
            .ok_or(FrameError::ArithmeticOverflow)?;
        if requested > self.limits.max_buffered_bytes {
            return Err(FrameError::BufferTooLarge {
                requested,
                limit: self.limits.max_buffered_bytes,
            });
        }
        self.buffer
            .try_reserve(input.len())
            .map_err(|_| FrameError::AllocationFailed)?;
        self.buffer.extend_from_slice(input);
        let mut frames = Vec::new();
        loop {
            if self.buffer.len() < CM_FRAME_PREFIX_LEN {
                break;
            }
            let payload_len = u64::from(u32::from_le_bytes([
                self.buffer[0],
                self.buffer[1],
                self.buffer[2],
                self.buffer[3],
            ]));
            if payload_len > self.limits.max_payload_bytes {
                return Err(FrameError::PayloadTooLarge {
                    length: payload_len,
                    limit: self.limits.max_payload_bytes,
                });
            }
            let frame_len = payload_len
                .checked_add(u64::from(CM_FRAME_PREFIX_LEN as u32))
                .ok_or(FrameError::ArithmeticOverflow)?;
            if frame_len > self.limits.max_buffered_bytes {
                return Err(FrameError::BufferTooLarge {
                    requested: frame_len,
                    limit: self.limits.max_buffered_bytes,
                });
            }
            let frame_len_usize =
                usize::try_from(frame_len).map_err(|_| FrameError::ArithmeticOverflow)?;
            if self.buffer.len() < frame_len_usize {
                break;
            }
            let payload_len_usize =
                usize::try_from(payload_len).map_err(|_| FrameError::ArithmeticOverflow)?;
            let mut payload = Vec::new();
            payload
                .try_reserve_exact(payload_len_usize)
                .map_err(|_| FrameError::AllocationFailed)?;
            payload.extend_from_slice(&self.buffer[CM_FRAME_PREFIX_LEN..frame_len_usize]);
            self.buffer.drain(..frame_len_usize);
            frames
                .try_reserve(1)
                .map_err(|_| FrameError::AllocationFailed)?;
            frames.push(payload);
        }
        Ok(frames)
    }

    /// Returns the number of bytes currently buffered for an incomplete frame.
    pub fn buffered_bytes(&self) -> usize {
        self.buffer.len()
    }

    /// Reports a truncated end of stream if a partial frame remains.
    pub fn finish(&self) -> Result<(), FrameError> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let needed = if self.buffer.len() < CM_FRAME_PREFIX_LEN {
            u64::from(CM_FRAME_PREFIX_LEN as u32)
        } else {
            u64::from(u32::from_le_bytes([
                self.buffer[0],
                self.buffer[1],
                self.buffer[2],
                self.buffer[3],
            ]))
            .checked_add(u64::from(CM_FRAME_PREFIX_LEN as u32))
            .ok_or(FrameError::ArithmeticOverflow)?
        };
        Err(FrameError::Truncated {
            needed,
            available: u64::try_from(self.buffer.len())
                .map_err(|_| FrameError::ArithmeticOverflow)?,
        })
    }
}

/// A Steam Job ID used to correlate a request with a response.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct JobId(u64);

impl JobId {
    /// The reserved value representing no job.
    pub const NONE: Self = Self(0);

    /// Creates a job ID from its wire value.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the wire value.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Returns whether this is the reserved no-job value.
    pub const fn is_none(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// A request ID allocated locally for correlation before a job ID is known.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RequestId(u64);

impl RequestId {
    /// Creates a request ID from its local value.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the local value.
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Correlation key used by a response router.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CorrelationKey {
    request_id: RequestId,
    job_id: JobId,
}

impl CorrelationKey {
    /// Creates a key from the local request and optional remote job ID.
    pub const fn new(request_id: RequestId, job_id: JobId) -> Self {
        Self { request_id, job_id }
    }

    /// Returns the local request ID.
    pub const fn request_id(self) -> RequestId {
        self.request_id
    }

    /// Returns the remote job ID.
    pub const fn job_id(self) -> JobId {
        self.job_id
    }
}

/// Allocation and routing errors for request correlation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CorrelationError {
    /// The request ID counter wrapped.
    RequestIdExhausted,
    /// A request ID was already registered.
    DuplicateRequest(RequestId),
    /// A job ID was already bound to another request.
    DuplicateJob(JobId),
    /// No matching request was registered for a job response.
    UnknownJob(JobId),
    /// A request ID was not registered.
    UnknownRequest(RequestId),
}

impl fmt::Display for CorrelationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RequestIdExhausted => formatter.write_str("request ID space is exhausted"),
            Self::DuplicateRequest(id) => write!(formatter, "request {id} is already registered"),
            Self::DuplicateJob(id) => write!(formatter, "job {id} is already bound"),
            Self::UnknownJob(id) => write!(formatter, "job {id} is unknown"),
            Self::UnknownRequest(id) => write!(formatter, "request {id} is unknown"),
        }
    }
}

impl std::error::Error for CorrelationError {}

/// A bounded local request-to-job correlation table.
#[derive(Debug)]
pub struct CorrelationTable<T> {
    next_request_id: u64,
    requests: BTreeMap<RequestId, PendingRequest<T>>,
    jobs: BTreeMap<JobId, RequestId>,
    max_pending: u64,
}

#[derive(Debug)]
struct PendingRequest<T> {
    job_id: JobId,
    value: T,
}

impl<T> CorrelationTable<T> {
    /// Creates a table with a bounded number of outstanding requests.
    pub fn new(max_pending: u64) -> Self {
        Self {
            next_request_id: 0,
            requests: BTreeMap::new(),
            jobs: BTreeMap::new(),
            max_pending,
        }
    }

    /// Registers a request and returns its locally allocated ID.
    pub fn insert(&mut self, value: T) -> Result<RequestId, CorrelationError> {
        let pending =
            u64::try_from(self.requests.len()).map_err(|_| CorrelationError::RequestIdExhausted)?;
        if pending >= self.max_pending {
            return Err(CorrelationError::RequestIdExhausted);
        }
        let request_id = self
            .next_request_id
            .checked_add(1)
            .ok_or(CorrelationError::RequestIdExhausted)?;
        self.next_request_id = request_id;
        let request_id = RequestId::new(request_id);
        self.requests.insert(
            request_id,
            PendingRequest {
                job_id: JobId::NONE,
                value,
            },
        );
        Ok(request_id)
    }

    /// Binds a server job ID to a registered request.
    pub fn bind_job(
        &mut self,
        request_id: RequestId,
        job_id: JobId,
    ) -> Result<(), CorrelationError> {
        if !self.requests.contains_key(&request_id) {
            return Err(CorrelationError::UnknownRequest(request_id));
        }
        if job_id.is_none() {
            let old_job = self
                .requests
                .get(&request_id)
                .ok_or(CorrelationError::UnknownRequest(request_id))?
                .job_id;
            if !old_job.is_none() {
                self.jobs.remove(&old_job);
            }
            self.requests
                .get_mut(&request_id)
                .ok_or(CorrelationError::UnknownRequest(request_id))?
                .job_id = JobId::NONE;
            return Ok(());
        }
        if self.jobs.contains_key(&job_id) {
            return Err(CorrelationError::DuplicateJob(job_id));
        }
        let request = self
            .requests
            .get_mut(&request_id)
            .ok_or(CorrelationError::UnknownRequest(request_id))?;
        if !request.job_id.is_none() {
            self.jobs.remove(&request.job_id);
        }
        request.job_id = job_id;
        self.jobs.insert(job_id, request_id);
        Ok(())
    }

    /// Returns the local/remote correlation key for a registered request.
    pub fn key(&self, request_id: RequestId) -> Result<CorrelationKey, CorrelationError> {
        let request = self
            .requests
            .get(&request_id)
            .ok_or(CorrelationError::UnknownRequest(request_id))?;
        Ok(CorrelationKey::new(request_id, request.job_id))
    }

    /// Completes and removes a request using its server job ID.
    pub fn complete_by_job(&mut self, job_id: JobId) -> Result<(RequestId, T), CorrelationError> {
        let request_id = self
            .jobs
            .remove(&job_id)
            .ok_or(CorrelationError::UnknownJob(job_id))?;
        let request = self
            .requests
            .remove(&request_id)
            .ok_or(CorrelationError::UnknownRequest(request_id))?;
        Ok((request_id, request.value))
    }

    /// Cancels and removes a request using its local ID.
    pub fn remove(&mut self, request_id: RequestId) -> Result<T, CorrelationError> {
        let request = self
            .requests
            .remove(&request_id)
            .ok_or(CorrelationError::UnknownRequest(request_id))?;
        if !request.job_id.is_none() {
            self.jobs.remove(&request.job_id);
        }
        Ok(request.value)
    }

    /// Returns the number of outstanding requests.
    pub fn len(&self) -> usize {
        self.requests.len()
    }

    /// Returns whether there are no outstanding requests.
    pub fn is_empty(&self) -> bool {
        self.requests.is_empty()
    }
}

/// A single request's timeout budget, kept separate by phase.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeoutPolicy {
    /// Time allowed for DNS and socket connection establishment.
    pub connect: Duration,
    /// Time allowed to receive response headers after connection.
    pub headers: Duration,
    /// Time allowed from headers until the first body byte.
    pub first_byte: Duration,
    /// Maximum gap between body progress events.
    pub no_progress: Duration,
    /// Base budget before dynamic total-deadline calculation.
    pub total_base: Duration,
    /// Minimum observed throughput used by total-deadline calculation, in bytes/sec.
    pub minimum_throughput_bytes_per_second: u64,
    /// Extra fixed slack added to a dynamic total deadline.
    pub total_slack: Duration,
}

impl Default for TimeoutPolicy {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            headers: Duration::from_secs(10),
            first_byte: Duration::from_secs(15),
            no_progress: Duration::from_secs(30),
            total_base: Duration::from_secs(30),
            minimum_throughput_bytes_per_second: 64 * 1024,
            total_slack: Duration::from_secs(10),
        }
    }
}

/// The per-phase deadlines computed for a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestDeadlines {
    /// Connect deadline relative to request start.
    pub connect: Duration,
    /// Headers deadline relative to request start.
    pub headers: Duration,
    /// First-byte deadline relative to request start.
    pub first_byte: Duration,
    /// No-progress interval after the last body progress.
    pub no_progress: Duration,
    /// Total deadline relative to request start.
    pub total: Duration,
}

impl TimeoutPolicy {
    /// Calculates deadlines for a body of `body_bytes` at the measured throughput.
    ///
    /// The effective rate is clamped upward to the configured minimum.  This prevents an
    /// unmeasured or zero rate from producing an unbounded deadline, while the checked arithmetic
    /// keeps large content sizes deterministic on every target architecture.
    pub fn deadlines_for(
        &self,
        body_bytes: u64,
        observed_throughput_bytes_per_second: u64,
    ) -> Option<RequestDeadlines> {
        let rate = observed_throughput_bytes_per_second
            .max(self.minimum_throughput_bytes_per_second)
            .max(1);
        let transfer_seconds = body_bytes
            .checked_add(rate.checked_sub(1)?)?
            .checked_div(rate)?;
        let transfer = Duration::from_secs(transfer_seconds);
        let total = self
            .total_base
            .checked_add(transfer)?
            .checked_add(self.total_slack)?;
        let first_byte = self
            .connect
            .checked_add(self.headers)?
            .checked_add(self.first_byte)?;
        Some(RequestDeadlines {
            connect: self.connect,
            headers: self.connect.checked_add(self.headers)?,
            first_byte,
            no_progress: self.no_progress,
            total: total.max(first_byte),
        })
    }
}

/// Classification of a failed transport operation for retry policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryClass {
    /// The operation can be retried on the same endpoint.
    RetrySameCandidate,
    /// The current endpoint should be penalized and another candidate tried.
    FailoverCandidate,
    /// A caller action or refreshed authorization is required.
    RequiresCallerAction,
    /// The response or input is invalid and must not be retried automatically.
    Permanent,
}

/// Typed failures that can be classified without parsing diagnostic strings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryFailure {
    ConnectTimeout,
    HeadersTimeout,
    FirstByteTimeout,
    NoProgressTimeout,
    TotalDeadlineExceeded,
    ConnectionClosed,
    ConnectionReset,
    TemporaryServer { status: u16 },
    RateLimited,
    Unauthorized,
    Forbidden,
    NotFound,
    InvalidResponse,
    ContentLengthMismatch,
    Cancelled,
}

impl RetryFailure {
    /// Maps an HTTP-like status to a typed transport failure when one applies.
    pub const fn from_status(status: u16) -> Option<Self> {
        match status {
            401 => Some(Self::Unauthorized),
            403 => Some(Self::Forbidden),
            404 => Some(Self::NotFound),
            429 => Some(Self::RateLimited),
            408 | 500..=599 => Some(Self::TemporaryServer { status }),
            400..=499 => Some(Self::InvalidResponse),
            _ => None,
        }
    }

    /// Returns the retry class for this failure.
    pub const fn class(self) -> RetryClass {
        match self {
            Self::ConnectTimeout
            | Self::HeadersTimeout
            | Self::FirstByteTimeout
            | Self::NoProgressTimeout
            | Self::TotalDeadlineExceeded
            | Self::ConnectionClosed
            | Self::ConnectionReset
            | Self::TemporaryServer { .. } => RetryClass::FailoverCandidate,
            Self::RateLimited => RetryClass::RetrySameCandidate,
            Self::Unauthorized | Self::Forbidden => RetryClass::RequiresCallerAction,
            Self::NotFound
            | Self::InvalidResponse
            | Self::ContentLengthMismatch
            | Self::Cancelled => RetryClass::Permanent,
        }
    }

    /// Returns whether another attempt may be made automatically.
    pub const fn is_retryable(self) -> bool {
        !matches!(
            self.class(),
            RetryClass::RequiresCallerAction | RetryClass::Permanent
        )
    }
}

/// A candidate endpoint identified by a stable caller-supplied key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkCandidate {
    key: String,
    rank: u32,
}

impl ChunkCandidate {
    /// Creates a candidate. Lower rank is preferred before health scoring.
    pub fn new(key: impl Into<String>, rank: u32) -> Self {
        Self {
            key: key.into(),
            rank,
        }
    }

    /// Returns the caller-supplied candidate key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Returns the stable discovery rank.
    pub const fn rank(&self) -> u32 {
        self.rank
    }
}

/// Candidate health state used for deterministic failover ordering.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CandidateHealth {
    /// Number of failures recorded for the candidate.
    pub failures: u32,
    /// Whether the candidate is temporarily excluded from selection.
    pub excluded: bool,
}

/// Errors from candidate ordering and failure accounting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CandidateError {
    /// The exclusion threshold must allow at least one recorded failure.
    InvalidExclusionThreshold,
    /// A candidate key appeared more than once.
    Duplicate(String),
    /// A candidate key was not registered.
    Unknown(String),
    /// The failure counter would overflow.
    FailureCountOverflow(String),
}

impl fmt::Display for CandidateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidExclusionThreshold => {
                formatter.write_str("candidate exclusion threshold must be positive")
            }
            Self::Duplicate(key) => write!(formatter, "candidate {key} is duplicated"),
            Self::Unknown(key) => write!(formatter, "candidate {key} is unknown"),
            Self::FailureCountOverflow(key) => {
                write!(formatter, "candidate {key} failure count overflowed")
            }
        }
    }
}

impl std::error::Error for CandidateError {}

/// A deterministic candidate selector with bounded failure scoring.
#[derive(Clone, Debug)]
pub struct CandidateSelector {
    candidates: Vec<ChunkCandidate>,
    health: BTreeMap<String, CandidateHealth>,
    exclusion_threshold: u32,
}

impl CandidateSelector {
    /// Creates a selector. Discovery order is retained as the final tie-breaker.
    pub fn new(
        candidates: Vec<ChunkCandidate>,
        exclusion_threshold: u32,
    ) -> Result<Self, CandidateError> {
        if exclusion_threshold == 0 {
            return Err(CandidateError::InvalidExclusionThreshold);
        }
        let mut seen = BTreeSet::new();
        let mut health = BTreeMap::new();
        for candidate in &candidates {
            if !seen.insert(candidate.key.clone()) {
                return Err(CandidateError::Duplicate(candidate.key.clone()));
            }
            health.insert(candidate.key.clone(), CandidateHealth::default());
        }
        Ok(Self {
            candidates,
            health,
            exclusion_threshold,
        })
    }

    /// Returns candidates in deterministic current preference order.
    pub fn ordered(&self) -> Vec<&ChunkCandidate> {
        let mut indices: Vec<usize> = (0..self.candidates.len()).collect();
        indices.sort_by_key(|&index| {
            let candidate = &self.candidates[index];
            let health = self.health.get(&candidate.key).copied().unwrap_or_default();
            (health.excluded, health.failures, candidate.rank, index)
        });
        indices
            .into_iter()
            .map(|index| &self.candidates[index])
            .collect()
    }

    /// Returns the best currently eligible candidate.
    pub fn next(&self) -> Option<&ChunkCandidate> {
        self.ordered().into_iter().find(|candidate| {
            !self
                .health
                .get(candidate.key())
                .copied()
                .unwrap_or_default()
                .excluded
        })
    }

    /// Records a failure and excludes a candidate after the configured threshold.
    pub fn record_failure(
        &mut self,
        key: &str,
        failure: RetryFailure,
    ) -> Result<(), CandidateError> {
        let health = self
            .health
            .get_mut(key)
            .ok_or_else(|| CandidateError::Unknown(key.to_owned()))?;
        match failure.class() {
            RetryClass::RequiresCallerAction | RetryClass::Permanent => {
                health.excluded = true;
                return Ok(());
            }
            RetryClass::RetrySameCandidate => return Ok(()),
            RetryClass::FailoverCandidate => {}
        }
        health.failures = health
            .failures
            .checked_add(1)
            .ok_or_else(|| CandidateError::FailureCountOverflow(key.to_owned()))?;
        if health.failures >= self.exclusion_threshold {
            health.excluded = true;
        }
        Ok(())
    }

    /// Marks a candidate healthy again after a successful attempt.
    pub fn record_success(&mut self, key: &str) -> Result<(), CandidateError> {
        let health = self
            .health
            .get_mut(key)
            .ok_or_else(|| CandidateError::Unknown(key.to_owned()))?;
        *health = CandidateHealth::default();
        Ok(())
    }

    /// Returns a candidate's current health.
    pub fn health(&self, key: &str) -> Result<CandidateHealth, CandidateError> {
        self.health
            .get(key)
            .copied()
            .ok_or_else(|| CandidateError::Unknown(key.to_owned()))
    }
}

/// An externally provided operation that attempts one candidate.
pub trait CandidateByteSource {
    /// The source-specific error returned by the host transport.
    type Error: fmt::Display;

    /// Attempts to open/read the candidate for the requested payload.
    fn open(
        &mut self,
        candidate: &ChunkCandidate,
        request: &[u8],
    ) -> Result<Box<dyn ByteSource<Error = Self::Error>>, Self::Error>;
}

/// An opened byte source returned by an injected candidate opener.
pub type CandidateStream<E> = Box<dyn ByteSource<Error = E>>;

/// A selected candidate and its injected byte source.
pub type OpenCandidate<E> = (ChunkCandidate, CandidateStream<E>);

/// Errors returned after trying injected candidates.
#[derive(Debug)]
pub enum FailoverError<E> {
    /// No candidate remained eligible for an attempt.
    NoEligibleCandidate,
    /// Failure accounting could not be updated.
    Selector(CandidateError),
    /// A candidate attempt failed.
    Candidate {
        /// The candidate that failed.
        candidate: String,
        /// The source-specific error from that candidate.
        source: E,
        /// The typed classification of the failure.
        failure: RetryFailure,
    },
}

impl<E: fmt::Display> fmt::Display for FailoverError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEligibleCandidate => formatter.write_str("no eligible candidate was available"),
            Self::Selector(error) => write!(formatter, "candidate selector failed: {error}"),
            Self::Candidate {
                candidate,
                source,
                failure,
            } => write!(
                formatter,
                "candidate {candidate} failed ({failure:?}): {source}"
            ),
        }
    }
}

impl<E: fmt::Display + fmt::Debug> std::error::Error for FailoverError<E> {}

impl<E> FailoverError<E> {
    /// Returns the candidate key for a candidate failure.
    pub fn candidate(&self) -> Option<&str> {
        match self {
            Self::NoEligibleCandidate => None,
            Self::Selector(_) => None,
            Self::Candidate { candidate, .. } => Some(candidate),
        }
    }

    /// Returns the typed failure for a candidate failure.
    pub const fn failure(&self) -> Option<RetryFailure> {
        match self {
            Self::NoEligibleCandidate => None,
            Self::Selector(_) => None,
            Self::Candidate { failure, .. } => Some(*failure),
        }
    }

    /// Returns the source error for a candidate failure.
    pub fn source(&self) -> Option<&E> {
        match self {
            Self::NoEligibleCandidate => None,
            Self::Selector(_) => None,
            Self::Candidate { source, .. } => Some(source),
        }
    }
}

/// Opens candidates in selector order, penalizing only retryable transport failures.
pub fn open_with_failover<O>(
    selector: &mut CandidateSelector,
    opener: &mut O,
    request: &[u8],
    classify: impl Fn(&O::Error) -> RetryFailure,
) -> Result<OpenCandidate<O::Error>, FailoverError<O::Error>>
where
    O: CandidateByteSource,
{
    let ordered: Vec<ChunkCandidate> = selector.ordered().into_iter().cloned().collect();
    let mut last_error = None;
    for candidate in ordered {
        if selector
            .health(candidate.key())
            .map(|health| health.excluded)
            .unwrap_or(true)
        {
            continue;
        }
        match opener.open(&candidate, request) {
            Ok(source) => {
                selector
                    .record_success(candidate.key())
                    .map_err(FailoverError::Selector)?;
                return Ok((candidate, source));
            }
            Err(source) => {
                let failure = classify(&source);
                selector
                    .record_failure(candidate.key(), failure)
                    .map_err(FailoverError::Selector)?;
                let error = FailoverError::Candidate {
                    candidate: candidate.key.clone(),
                    source,
                    failure,
                };
                if !failure.is_retryable() || failure.class() == RetryClass::RetrySameCandidate {
                    return Err(error);
                }
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or(FailoverError::NoEligibleCandidate))
}

/// An in-memory byte source useful for deterministic adapters and tests.
#[derive(Clone, Debug)]
pub struct InMemoryByteSource {
    chunks: Vec<Vec<u8>>,
    next: usize,
}

impl InMemoryByteSource {
    /// Creates a source from already split chunks.
    pub fn new(chunks: Vec<Vec<u8>>) -> Self {
        Self { chunks, next: 0 }
    }
}

impl ByteSource for InMemoryByteSource {
    type Error = io::Error;

    fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, Self::Error> {
        let chunk = self.chunks.get(self.next).cloned();
        if chunk.is_some() {
            self.next = self
                .next
                .checked_add(1)
                .ok_or_else(|| io::Error::other("byte source index overflow"))?;
        }
        Ok(chunk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_body<S: ByteSource>(mut body: BoundedBody<S>) -> Result<Vec<u8>, ResponseError> {
        let mut bytes = Vec::new();
        while let Some(chunk) = body.read_chunk()? {
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    #[test]
    fn completed_children_unregister_from_their_parent() {
        let parent = OperationCancellation::new();
        for _ in 0..10_000 {
            let child = OperationCancellation::child(&parent);
            assert_eq!(
                parent
                    .inner
                    .children
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .len(),
                1
            );
            drop(child);
        }
        assert!(
            parent
                .inner
                .children
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_empty(),
            "completed requests must not make a later generation cancel scan history"
        );
    }

    #[test]
    fn response_body_is_bounded_and_validates_declared_length() {
        let limits = BodyLimits {
            max_body_bytes: 5,
            max_chunk_bytes: 3,
            ..BodyLimits::default()
        };
        let body = BoundedBody::new(
            InMemoryByteSource::new(vec![b"ab".to_vec(), b"cde".to_vec()]),
            Some(5),
            limits,
        )
        .unwrap();
        assert_eq!(collect_body(body).unwrap(), b"abcde");

        let body = BoundedBody::new(
            InMemoryByteSource::new(vec![b"abc".to_vec()]),
            Some(5),
            limits,
        )
        .unwrap();
        assert_eq!(
            collect_body(body),
            Err(ResponseError::BodyTruncated {
                received: 3,
                expected: 5
            })
        );
    }

    #[test]
    fn response_rejects_invalid_metadata_and_body_overflow() {
        assert_eq!(
            Header::new("bad name", "value"),
            Err(ResponseError::InvalidHeaderName)
        );
        assert_eq!(
            Header::new("x-test", "line\nvalue"),
            Err(ResponseError::InvalidHeaderValue)
        );
        let limits = BodyLimits {
            max_body_bytes: 10,
            max_chunk_bytes: 10,
            ..BodyLimits::default()
        };
        let body = BoundedBody::new(
            InMemoryByteSource::new(vec![b"abcdef".to_vec()]),
            Some(5),
            limits,
        )
        .unwrap();
        assert_eq!(
            collect_body(body),
            Err(ResponseError::BodyOverflow {
                received: 6,
                expected: 5
            })
        );

        let header = Header::new("content-type", "application/octet-stream").unwrap();
        let mut response = Response::new(
            200,
            vec![header.clone()],
            InMemoryByteSource::new(vec![b"ok".to_vec()]),
            Some(2),
            limits,
        )
        .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers(), &[header]);
        assert_eq!(response.body().read_chunk().unwrap(), Some(b"ok".to_vec()));
        assert_eq!(response.body().read_chunk().unwrap(), None);
        assert_eq!(
            Response::new(
                600,
                Vec::new(),
                InMemoryByteSource::new(Vec::new()),
                None,
                limits
            )
            .map(|_| ()),
            Err(ResponseError::InvalidStatus(600))
        );
    }

    #[test]
    fn frame_round_trip_and_incremental_decode() {
        let limits = FrameLimits {
            max_payload_bytes: 8,
            max_buffered_bytes: 32,
        };
        let first = encode_frame(b"one", limits).unwrap();
        let second = encode_frame(b"two", limits).unwrap();
        let mut decoder = FrameDecoder::new(limits).unwrap();
        assert!(decoder.push(&first[..2]).unwrap().is_empty());
        let mut input = first[2..].to_vec();
        input.extend_from_slice(&second);
        assert_eq!(
            decoder.push(&input).unwrap(),
            vec![b"one".to_vec(), b"two".to_vec()]
        );
        decoder.finish().unwrap();
        assert_eq!(decode_frame(&first, limits).unwrap(), b"one");
    }

    #[test]
    fn malformed_frames_and_overflow_limits_are_rejected() {
        let limits = FrameLimits {
            max_payload_bytes: 4,
            max_buffered_bytes: 8,
        };
        assert_eq!(
            decode_frame(&[1, 0, 0], limits),
            Err(FrameError::Truncated {
                needed: 4,
                available: 3
            })
        );
        assert_eq!(
            decode_frame(&[5, 0, 0, 0, 1, 2, 3, 4, 5], limits),
            Err(FrameError::PayloadTooLarge {
                length: 5,
                limit: 4
            })
        );
        assert_eq!(
            encode_frame(&[0; 5], limits),
            Err(FrameError::PayloadTooLarge {
                length: 5,
                limit: 4
            })
        );
        let mut decoder = FrameDecoder::new(limits).unwrap();
        assert_eq!(
            decoder.push(&[u8::MAX; 4]),
            Err(FrameError::PayloadTooLarge {
                length: u64::from(u32::MAX),
                limit: 4
            })
        );
        assert!(matches!(
            FrameDecoder::new(FrameLimits {
                max_payload_bytes: u64::MAX,
                max_buffered_bytes: 8
            }),
            Err(FrameError::InvalidLimits)
        ));
        assert_eq!(
            decode_frame(&[1, 0, 0, 0, 1, 9], limits),
            Err(FrameError::TrailingBytes { count: 1 })
        );
        let mut partial = FrameDecoder::new(limits).unwrap();
        partial.push(&[2, 0, 0, 0, 1]).unwrap();
        assert_eq!(
            partial.finish(),
            Err(FrameError::Truncated {
                needed: 6,
                available: 5
            })
        );
    }

    #[test]
    fn correlation_binds_and_completes_by_job() {
        let mut table = CorrelationTable::new(2);
        let request = table.insert("payload").unwrap();
        assert_eq!(
            table.key(request).unwrap(),
            CorrelationKey::new(request, JobId::NONE)
        );
        table.bind_job(request, JobId::new(42)).unwrap();
        assert_eq!(
            table.key(request).unwrap(),
            CorrelationKey::new(request, JobId::new(42))
        );
        assert_eq!(
            table.complete_by_job(JobId::new(42)).unwrap(),
            (request, "payload")
        );
        assert!(table.is_empty());
        assert_eq!(
            table.complete_by_job(JobId::new(42)),
            Err(CorrelationError::UnknownJob(JobId::new(42)))
        );
    }

    #[test]
    fn correlation_rejects_duplicate_jobs_and_bounds_pending_requests() {
        let mut table = CorrelationTable::new(1);
        let first = table.insert(()).unwrap();
        assert_eq!(table.insert(()), Err(CorrelationError::RequestIdExhausted));
        table.bind_job(first, JobId::new(7)).unwrap();
        let mut other = CorrelationTable::new(2);
        let a = other.insert(()).unwrap();
        let b = other.insert(()).unwrap();
        other.bind_job(a, JobId::new(7)).unwrap();
        assert_eq!(
            other.bind_job(b, JobId::new(7)),
            Err(CorrelationError::DuplicateJob(JobId::new(7)))
        );
    }

    #[test]
    fn deadline_calculation_keeps_phases_separate_and_is_checked() {
        let policy = TimeoutPolicy {
            connect: Duration::from_secs(2),
            headers: Duration::from_secs(3),
            first_byte: Duration::from_secs(4),
            no_progress: Duration::from_secs(5),
            total_base: Duration::from_secs(6),
            minimum_throughput_bytes_per_second: 10,
            total_slack: Duration::from_secs(1),
        };
        assert_eq!(
            policy.deadlines_for(25, 5).unwrap(),
            RequestDeadlines {
                connect: Duration::from_secs(2),
                headers: Duration::from_secs(5),
                first_byte: Duration::from_secs(9),
                no_progress: Duration::from_secs(5),
                total: Duration::from_secs(10),
            }
        );
        assert_eq!(policy.deadlines_for(u64::MAX, 1), None);
        assert!(policy.deadlines_for(0, 0).is_some());
    }

    #[test]
    fn retry_classification_separates_failover_from_permanent_failures() {
        assert_eq!(
            RetryFailure::FirstByteTimeout.class(),
            RetryClass::FailoverCandidate
        );
        assert!(RetryFailure::ConnectionReset.is_retryable());
        assert_eq!(
            RetryFailure::Unauthorized.class(),
            RetryClass::RequiresCallerAction
        );
        assert!(!RetryFailure::ContentLengthMismatch.is_retryable());
        assert_eq!(
            RetryFailure::from_status(429),
            Some(RetryFailure::RateLimited)
        );
        assert_eq!(
            RetryFailure::from_status(503),
            Some(RetryFailure::TemporaryServer { status: 503 })
        );
        assert_eq!(RetryFailure::from_status(204), None);
        assert_eq!(
            RetryFailure::RateLimited.class(),
            RetryClass::RetrySameCandidate
        );
    }

    struct TestOpener {
        attempts: Vec<String>,
    }

    impl CandidateByteSource for TestOpener {
        type Error = io::Error;

        fn open(
            &mut self,
            candidate: &ChunkCandidate,
            _request: &[u8],
        ) -> Result<Box<dyn ByteSource<Error = Self::Error>>, Self::Error> {
            self.attempts.push(candidate.key().to_owned());
            if candidate.key() == "a" {
                Err(io::Error::new(io::ErrorKind::TimedOut, "synthetic timeout"))
            } else {
                Ok(Box::new(InMemoryByteSource::new(vec![b"ok".to_vec()])))
            }
        }
    }

    #[test]
    fn candidate_order_and_failover_are_deterministic() {
        let candidates = vec![
            ChunkCandidate::new("b", 1),
            ChunkCandidate::new("a", 0),
            ChunkCandidate::new("c", 2),
        ];
        let mut selector = CandidateSelector::new(candidates, 2).unwrap();
        assert_eq!(
            selector
                .ordered()
                .into_iter()
                .map(ChunkCandidate::key)
                .collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        let mut opener = TestOpener {
            attempts: Vec::new(),
        };
        let (candidate, mut source) =
            open_with_failover(&mut selector, &mut opener, b"request", |_| {
                RetryFailure::ConnectionReset
            })
            .unwrap();
        assert_eq!(candidate.key(), "b");
        assert_eq!(source.read_chunk().unwrap(), Some(b"ok".to_vec()));
        assert_eq!(opener.attempts, vec!["a", "b"]);
        assert_eq!(selector.health("a").unwrap().failures, 1);
        selector
            .record_failure("a", RetryFailure::ConnectionReset)
            .unwrap();
        assert!(selector.health("a").unwrap().excluded);
        assert_eq!(selector.next().unwrap().key(), "b");
    }
}
