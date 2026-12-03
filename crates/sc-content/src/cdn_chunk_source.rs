//! Chunk sources that fetch through the CDN: one for readers that need decoded payloads, one for the
//! download engine that decodes what it fetches.

use sc_cdn::{AuthorizationRefresher, CdnClient, CdnTelemetry, HttpClient, TrustProvider};
use sc_download::{ChunkFetch, ChunkSource, DownloadError, SharedChunkSource};
use sc_types::{ManifestChunk, RetryDisposition};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Builds one CDN client. The pool calls it when it has budget for a client that does not exist yet, and hands
/// it the client's ordinal so a builder can vary what that client starts with - the candidate order, above all,
/// which would otherwise point every client in a run at the same host.
pub type CdnClientBuilder<H, T, A> =
    Box<dyn Fn(usize) -> Result<CdnClient<H, T, A>, DownloadError> + Send + Sync>;

/// Reads the telemetry a pooled client accumulated. The pool takes those counters as an argument to
/// [`CdnClientPool::checkin`] rather than reading them off the client itself, which keeps the pool generic over
/// whatever holds the client and keeps the counters from being dropped with the request that produced them.
struct PoolState<C> {
    idle: Vec<C>,
    live: usize,
}

/// One replacement access window for a continuing source.
pub struct ContinuedClientSet<C> {
    /// First client made from the replacement access window.
    pub first: C,
    /// Builds the remaining clients in the replacement window.
    pub builder: Box<dyn Fn(usize) -> Result<C, DownloadError> + Send + Sync>,
}

/// Obtains the next bounded access window after all clients in the current one are exhausted.
pub type CdnClientContinuation<C> =
    Arc<dyn Fn() -> Result<Option<ContinuedClientSet<C>>, DownloadError> + Send + Sync>;

#[derive(Clone)]
enum ContinuationFailure {
    Cancelled,
    Retryable(String),
    Permanent(String),
    Authorization,
    SessionGenerationLost,
    ContentDirectoryUnavailable,
    ManifestTransportUnavailable,
}

impl ContinuationFailure {
    fn capture(error: &DownloadError) -> Self {
        match error {
            DownloadError::Cancelled => Self::Cancelled,
            DownloadError::Source(reason) | DownloadError::CandidateSetExhausted(reason) => {
                Self::Retryable(reason.clone())
            }
            DownloadError::AuthorizationExhausted => Self::Authorization,
            DownloadError::SessionGenerationLost => Self::SessionGenerationLost,
            DownloadError::ContentDirectoryUnavailable => Self::ContentDirectoryUnavailable,
            DownloadError::ManifestTransportUnavailable => Self::ManifestTransportUnavailable,
            DownloadError::SourcePermanent(reason)
            | DownloadError::CandidateWindowRefused(reason) => Self::Permanent(reason.clone()),
            other => Self::Permanent(other.to_string()),
        }
    }

    fn into_error(self) -> DownloadError {
        match self {
            Self::Cancelled => DownloadError::Cancelled,
            Self::Retryable(reason) => DownloadError::Source(reason),
            Self::Permanent(reason) => DownloadError::SourcePermanent(reason),
            Self::Authorization => DownloadError::AuthorizationExhausted,
            Self::SessionGenerationLost => DownloadError::SessionGenerationLost,
            Self::ContentDirectoryUnavailable => DownloadError::ContentDirectoryUnavailable,
            Self::ManifestTransportUnavailable => DownloadError::ManifestTransportUnavailable,
        }
    }
}

struct ContinuingState<C> {
    pool: Arc<CdnClientPool<C>>,
    generation: u64,
    refreshing: bool,
    exhausted: bool,
    failure: Option<ContinuationFailure>,
}

/// A single-flight sequence of bounded client pools. Exhausting one access window asks for exactly one next
/// window, atomically replaces the pool, and retries the same chunk against it.
pub struct ContinuingChunkSource<C> {
    state: Mutex<ContinuingState<C>>,
    ready: Condvar,
    continuation: Option<CdnClientContinuation<C>>,
    budget: usize,
}

impl<C> ContinuingChunkSource<C> {
    pub fn new(
        first: C,
        builder: Box<dyn Fn(usize) -> Result<C, DownloadError> + Send + Sync>,
        budget: usize,
        continuation: Option<CdnClientContinuation<C>>,
    ) -> Self {
        let budget = budget.max(1);
        Self {
            state: Mutex::new(ContinuingState {
                pool: Arc::new(CdnClientPool::with_budget(first, builder, budget)),
                generation: 0,
                refreshing: false,
                exhausted: false,
                failure: None,
            }),
            ready: Condvar::new(),
            continuation,
            budget,
        }
    }

    fn current(&self) -> Result<(Arc<CdnClientPool<C>>, u64), DownloadError> {
        let state = self
            .state
            .lock()
            .map_err(|_| pool_error("continuing chunk source lock is poisoned"))?;
        Ok((Arc::clone(&state.pool), state.generation))
    }

    fn advance(&self, observed_generation: u64) -> Result<bool, DownloadError> {
        let Some(continuation) = &self.continuation else {
            return Ok(false);
        };
        let mut state = self
            .state
            .lock()
            .map_err(|_| pool_error("continuing chunk source lock is poisoned"))?;
        loop {
            if state.generation != observed_generation {
                return Ok(true);
            }
            if state.exhausted {
                return match state.failure.clone() {
                    Some(failure) => Err(failure.into_error()),
                    None => Ok(false),
                };
            }
            if !state.refreshing {
                state.refreshing = true;
                break;
            }
            state = self
                .ready
                .wait(state)
                .map_err(|_| pool_error("continuing chunk source lock is poisoned"))?;
        }
        drop(state);

        let next = continuation();
        let mut state = self
            .state
            .lock()
            .map_err(|_| pool_error("continuing chunk source lock is poisoned"))?;
        state.refreshing = false;
        let result = match next {
            Ok(Some(next)) => {
                state.pool = Arc::new(CdnClientPool::with_budget(
                    next.first,
                    next.builder,
                    self.budget,
                ));
                state.generation = state.generation.saturating_add(1);
                Ok(true)
            }
            Ok(None) => {
                state.exhausted = true;
                Ok(false)
            }
            Err(error) => {
                state.exhausted = true;
                state.failure = Some(ContinuationFailure::capture(&error));
                Err(error)
            }
        };
        self.ready.notify_all();
        result
    }
}

/// A bounded pool of CDN clients that a shared chunk source checks out one fetch at a time.
///
/// One client behind one mutex made the engine's `chunk_concurrency` a no-op: every worker thread queued on the
/// same lock, so an item moved one chunk at a time however many threads the host had started, and a single
/// stalled TLS read stopped all of them. A pool keeps the per-client state that must not be duplicated - the
/// candidate order learned from failovers, the plaintext exclusions - while letting up to its injected budget
/// fetches overlap, and an idle client is reused instead of rebuilt.
///
/// Each client's telemetry is folded into the pool's total as the client comes back, so the counters still
/// describe the whole run rather than one slice of it.
pub struct CdnClientPool<C> {
    builder: Box<dyn Fn(usize) -> Result<C, DownloadError> + Send + Sync>,
    state: Mutex<PoolState<C>>,
    ready: Condvar,
    telemetry: Mutex<CdnTelemetry>,
    authorization_exhausted: AtomicBool,
    budget: usize,
}

impl<C> CdnClientPool<C> {
    /// Starts a pool around an already-built client, which is also the first client it hands out.
    ///
    /// Taking a built client rather than only a builder is what keeps a bad trust bundle or an unusable client
    /// configuration a failure at open time, where the caller can still report it, instead of a surprise on the
    /// first chunk.
    /// Starts a pool with an explicit ceiling. A ceiling of zero is raised to one, because a pool that can never
    /// hand out a client would deadlock every fetch instead of failing one.
    pub fn with_budget(
        first: C,
        builder: Box<dyn Fn(usize) -> Result<C, DownloadError> + Send + Sync>,
        budget: usize,
    ) -> Self {
        Self {
            builder,
            state: Mutex::new(PoolState {
                idle: vec![first],
                live: 1,
            }),
            ready: Condvar::new(),
            telemetry: Mutex::new(CdnTelemetry::default()),
            authorization_exhausted: AtomicBool::new(false),
            budget: budget.max(1),
        }
    }

    /// Returns the telemetry of every client that has come back so far, plus the ones still checked out.
    pub fn telemetry(&self) -> CdnTelemetry {
        match self.telemetry.lock() {
            Ok(total) => total.clone(),
            // A poisoned lock means a fetcher panicked while returning a client. The counters are diagnostics,
            // so an empty total is a better answer than a panic on a reporting path.
            Err(_) => CdnTelemetry::default(),
        }
    }

    /// Waits for a client, building one first if the budget still has room.
    ///
    /// A cancelled Range generation must not consume an executor worker while another client is slow. The timed
    /// wait keeps this generic pool independent from a specific cancellation runtime while bounding cancellation
    /// settlement to a short scheduling interval.
    fn checkout(
        &self,
        cancellation: Option<&sc_transport::OperationCancellation>,
    ) -> Result<C, DownloadError> {
        if cancellation.is_some_and(sc_transport::OperationCancellation::is_cancelled) {
            return Err(DownloadError::Cancelled);
        }
        if self.authorization_exhausted.load(Ordering::Acquire) {
            return Err(DownloadError::AuthorizationExhausted);
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| pool_error("chunk source pool lock is poisoned"))?;
        loop {
            if cancellation.is_some_and(sc_transport::OperationCancellation::is_cancelled) {
                return Err(DownloadError::Cancelled);
            }
            if self.authorization_exhausted.load(Ordering::Acquire) {
                return Err(DownloadError::AuthorizationExhausted);
            }
            if let Some(client) = state.idle.pop() {
                if cancellation.is_some_and(sc_transport::OperationCancellation::is_cancelled) {
                    state.idle.push(client);
                    self.ready.notify_one();
                    return Err(DownloadError::Cancelled);
                }
                return Ok(client);
            }
            if state.live < self.budget {
                state.live += 1;
                // The seeded client is ordinal zero, so the first client the builder makes is ordinal one.
                let ordinal = state.live - 1;
                drop(state);
                return match (self.builder)(ordinal) {
                    Ok(client)
                        if cancellation
                            .is_some_and(sc_transport::OperationCancellation::is_cancelled) =>
                    {
                        self.checkin(client, CdnTelemetry::default());
                        Err(DownloadError::Cancelled)
                    }
                    Ok(client) => Ok(client),
                    Err(error) => {
                        // The budget slot was taken for a client that now does not exist. Giving it back before
                        // returning is what keeps one build failure from permanently shrinking the pool.
                        if let Ok(mut state) = self.state.lock() {
                            state.live = state.live.saturating_sub(1);
                        }
                        self.ready.notify_one();
                        Err(error)
                    }
                };
            }
            state = self
                .ready
                .wait_timeout(state, Duration::from_millis(10))
                .map_err(|_| pool_error("chunk source pool lock is poisoned"))?
                .0;
        }
    }

    /// Folds a returned client's counters into the pool's total and makes it available again.
    fn checkin(&self, client: C, telemetry: CdnTelemetry) {
        if let Ok(mut total) = self.telemetry.lock() {
            total.merge(&telemetry);
        }
        match self.state.lock() {
            Ok(mut state) => state.idle.push(client),
            Err(_) => return,
        }
        self.ready.notify_one();
    }
}

impl<H, T, A> CdnClientPool<CdnClient<H, T, A>>
where
    H: HttpClient,
    T: TrustProvider,
    A: AuthorizationRefresher,
{
    /// Fetches one chunk and converts the CDN client's per-operation attempt/failover counters into the
    /// download engine's retry and duplicate-byte vocabulary.
    pub fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        self.fetch_with_optional_cancellation(chunk, None)
    }

    pub fn fetch_with_telemetry_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_transport::OperationCancellation,
    ) -> Result<ChunkFetch, DownloadError> {
        self.fetch_with_optional_cancellation(chunk, Some(cancellation))
    }

    fn fetch_with_optional_cancellation(
        &self,
        chunk: &ManifestChunk,
        cancellation: Option<&sc_transport::OperationCancellation>,
    ) -> Result<ChunkFetch, DownloadError> {
        let started = std::time::Instant::now();
        let admission_cancellation = cancellation.cloned().unwrap_or_default();
        let _active_fetch = sc_transport::acquire_active_fetch(
            chunk
                .compressed_size
                .saturating_add(chunk.uncompressed_size),
            &admission_cancellation,
        )
        .ok_or(DownloadError::Cancelled)?;
        let mut client = self.checkout(cancellation)?;
        let pool_wait_micros = started.elapsed().as_micros();
        let network_started = std::time::Instant::now();
        let probe = crate::playback_diag::FetchProbe::start(chunk);
        let candidates = client.access().candidates.len();
        let outcome = match cancellation {
            Some(cancellation) => {
                client.fetch_chunk_cancellable(chunk.id, chunk.compressed_size, cancellation)
            }
            None => client.fetch_chunk(chunk.id, chunk.compressed_size),
        }
        .map_err(|error| source_failure(error, candidates));
        // Draining the client's counters as it returns is what stops a reused client's cumulative totals from
        // being counted again on every later fetch.
        let telemetry = client.take_telemetry();
        let retry_count = telemetry
            .attempts
            .saturating_sub(1)
            .max(telemetry.failovers);
        let received_bytes = telemetry.received_bytes;
        let cdn_provider = telemetry.last_successful_provider as u32;
        let cdn_host = telemetry.last_successful_host.clone();
        if matches!(&outcome, Err(DownloadError::AuthorizationExhausted)) {
            self.authorization_exhausted.store(true, Ordering::Release);
            self.ready.notify_all();
        }
        let payload_bytes = outcome.as_ref().ok().map_or(0, |payload| payload.len());
        crate::playback_diag::emit("source_end", format_args!(
            "chunk={} offset={} compressed_bytes={} payload_bytes={} host={} pool_wait_us={} source_us={} network_us={} attempts={} ok={} cancelled={}",
            chunk.id, chunk.offset, chunk.compressed_size, payload_bytes,
            crate::playback_diag::host(cdn_host.as_deref()), pool_wait_micros,
            started.elapsed().as_micros(), network_started.elapsed().as_micros(), telemetry.attempts,
            outcome.is_ok(), matches!(&outcome, Err(DownloadError::Cancelled))));
        drop(probe);
        self.checkin(client, telemetry);
        crate::playback_diag::emit(
            "source_return",
            format_args!(
                "chunk={} offset={} ok={}",
                chunk.id,
                chunk.offset,
                outcome.is_ok()
            ),
        );
        outcome.map(|payload| {
            let payload_bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
            ChunkFetch {
                payload,
                pre_decoded: false,
                retry_count,
                duplicate_bytes: received_bytes.saturating_sub(payload_bytes),
                source_micros: started.elapsed().as_micros().try_into().unwrap_or(u64::MAX),
                decode_micros: 0,
                cdn_provider,
                cdn_host,
            }
        })
    }
}

fn pool_error(message: &str) -> DownloadError {
    DownloadError::SourcePermanent(message.to_owned())
}

/// The one internal payload seam shared by encoded download sources and decoded stream sources.
/// Transport, pooling, and telemetry stay identical; only this post-fetch transformation varies.
impl<H, T, A> ContinuingChunkSource<CdnClient<H, T, A>>
where
    H: HttpClient,
    T: TrustProvider,
    A: AuthorizationRefresher,
{
    fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        self.fetch_with_optional_cancellation(chunk, None)
    }

    fn fetch_with_telemetry_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_transport::OperationCancellation,
    ) -> Result<ChunkFetch, DownloadError> {
        self.fetch_with_optional_cancellation(chunk, Some(cancellation))
    }

    fn fetch_with_optional_cancellation(
        &self,
        chunk: &ManifestChunk,
        cancellation: Option<&sc_transport::OperationCancellation>,
    ) -> Result<ChunkFetch, DownloadError> {
        loop {
            if cancellation.is_some_and(sc_transport::OperationCancellation::is_cancelled) {
                return Err(DownloadError::Cancelled);
            }
            let (pool, generation) = self.current()?;
            let result = match cancellation {
                Some(cancellation) => pool.fetch_with_telemetry_cancellable(chunk, cancellation),
                None => pool.fetch_with_telemetry(chunk),
            };
            match result {
                Ok(fetch) => return Ok(fetch),
                Err(DownloadError::Cancelled) => return Err(DownloadError::Cancelled),
                Err(error) if should_advance_window(&error) => {
                    if !self.advance(generation)? {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn fetch_transformed<H, T, A>(
    source: &ContinuingChunkSource<CdnClient<H, T, A>>,
    chunk: &ManifestChunk,
    transform: impl FnOnce(Vec<u8>) -> Result<Vec<u8>, DownloadError>,
) -> Result<ChunkFetch, DownloadError>
where
    H: HttpClient,
    T: TrustProvider,
    A: AuthorizationRefresher,
{
    let fetched = source.fetch_with_telemetry(chunk)?;
    let transform_started = std::time::Instant::now();
    crate::playback_diag::emit(
        "decode_start",
        format_args!("chunk={} offset={}", chunk.id, chunk.offset),
    );
    let transformed = transform(fetched.payload);
    crate::playback_diag::emit(
        "decode",
        format_args!(
            "chunk={} offset={} decode_us={} ok={}",
            chunk.id,
            chunk.offset,
            transform_started.elapsed().as_micros(),
            transformed.is_ok()
        ),
    );
    let payload = transformed?;
    Ok(ChunkFetch {
        payload,
        pre_decoded: true,
        decode_micros: transform_started
            .elapsed()
            .as_micros()
            .try_into()
            .unwrap_or(u64::MAX),
        ..fetched
    })
}

fn fetch_transformed_cancellable<H, T, A>(
    source: &ContinuingChunkSource<CdnClient<H, T, A>>,
    chunk: &ManifestChunk,
    cancellation: &sc_transport::OperationCancellation,
    transform: impl FnOnce(Vec<u8>) -> Result<Vec<u8>, DownloadError>,
) -> Result<ChunkFetch, DownloadError>
where
    H: HttpClient,
    T: TrustProvider,
    A: AuthorizationRefresher,
{
    let fetched = source.fetch_with_telemetry_cancellable(chunk, cancellation)?;
    if cancellation.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let transform_started = std::time::Instant::now();
    crate::playback_diag::emit(
        "decode_start",
        format_args!("chunk={} offset={}", chunk.id, chunk.offset),
    );
    let transformed = transform(fetched.payload);
    crate::playback_diag::emit(
        "decode",
        format_args!(
            "chunk={} offset={} decode_us={} ok={}",
            chunk.id,
            chunk.offset,
            transform_started.elapsed().as_micros(),
            transformed.is_ok()
        ),
    );
    let payload = transformed?;
    if cancellation.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    Ok(ChunkFetch {
        payload,
        pre_decoded: true,
        decode_micros: transform_started
            .elapsed()
            .as_micros()
            .try_into()
            .unwrap_or(u64::MAX),
        ..fetched
    })
}

/// Fetches chunks through CDN clients and hands the **encoded** payloads a download engine decodes.
///
/// The download engine owns decoding - its `ChunkSource` contract is "a source of encoded payloads", and it
/// applies the manifest's compressed size, the payload's own compression magic, and the decompressed checksum
/// together in one step. Handing it a source that had already decoded, which is what a range reader needs
/// because it validates the decompressed checksum, made every chunk fail the engine's compressed-size check
/// before a byte was written; a device reading reported it as `content corrupted: encoded size is 46356,
/// expected 46416` - the decoded length beside the encoded one.
pub struct EncodedCdnSource<H, T, A> {
    source: ContinuingChunkSource<CdnClient<H, T, A>>,
}

impl<H, T, A> EncodedCdnSource<H, T, A> {
    /// Wraps a built client and the builder that replaces it when the pool needs another.
    ///
    /// The default follows the download governor's process-wide fetch window rather than maintaining an
    /// unrelated transport constant. Session factories use [`Self::with_budget`] to inject the narrower
    /// per-task window.
    pub fn new(first: CdnClient<H, T, A>, builder: CdnClientBuilder<H, T, A>) -> Self {
        Self::with_budget(first, builder, sc_download::MAX_PROCESS_CHUNK_CONCURRENCY)
    }

    /// Wraps a built client with an explicit ceiling on live clients.
    pub fn with_budget(
        first: CdnClient<H, T, A>,
        builder: CdnClientBuilder<H, T, A>,
        budget: usize,
    ) -> Self {
        Self::with_continuation(first, builder, budget, None)
    }

    /// Wraps a built client and continues through later authorized candidate windows.
    pub fn with_continuation(
        first: CdnClient<H, T, A>,
        builder: CdnClientBuilder<H, T, A>,
        budget: usize,
        continuation: Option<CdnClientContinuation<CdnClient<H, T, A>>>,
    ) -> Self {
        Self {
            source: ContinuingChunkSource::new(first, builder, budget, continuation),
        }
    }

    /// The telemetry of the current access window.
    pub fn telemetry(&self) -> CdnTelemetry {
        self.source
            .current()
            .map(|(pool, _)| pool.telemetry())
            .unwrap_or_default()
    }
}

impl<H, T, A> ChunkSource for EncodedCdnSource<H, T, A>
where
    H: HttpClient + Send,
    T: TrustProvider + Send,
    A: AuthorizationRefresher + Send,
{
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.source
            .fetch_with_telemetry(chunk)
            .map(|fetch| fetch.payload)
    }
}

/// The same source through the shared reader trait, which is what lets one opened source serve several
/// download workers at once: its fetches already go through the client pool, so sharing it costs no extra lock.
impl<H, T, A> SharedChunkSource for EncodedCdnSource<H, T, A>
where
    H: HttpClient + Send,
    T: TrustProvider + Send,
    A: AuthorizationRefresher + Send,
{
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.fetch_with_telemetry(chunk).map(|fetch| fetch.payload)
    }

    fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        fetch_transformed(&self.source, chunk, Ok)
    }

    fn fetch_with_telemetry_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_transport::OperationCancellation,
    ) -> Result<ChunkFetch, DownloadError> {
        fetch_transformed_cancellable(&self.source, chunk, cancellation, Ok)
    }
}

/// Maps one CDN failure onto the family a retry decision reads.
///
/// The CDN client has already walked every candidate by the time it returns, so what remains is whether this
/// failure could differ on a fresh pass: a dropped socket or a timeout may, while a status, a malformed answer,
/// an invalid range, or a refused authorization is the service's own answer. Keeping the two apart is what stops
/// a permanent failure being repeated once per outer attempt - and, for a range reader, what stops a playback
/// failure costing four full passes over the candidate set.
fn should_advance_window(error: &DownloadError) -> bool {
    matches!(
        error,
        DownloadError::AuthorizationExhausted | DownloadError::CandidateWindowRefused(_)
    ) || matches!(
        error,
        DownloadError::CandidateSetExhausted(_)
            | DownloadError::TransportConnect
            | DownloadError::TransportTls
            | DownloadError::TransportBody
    ) && error.retry_disposition() == RetryDisposition::Retry
}

fn candidate_scoped_failure(error: &sc_cdn::CdnError) -> bool {
    matches!(
        error,
        sc_cdn::CdnError::Malformed { .. }
            | sc_cdn::CdnError::RedirectRefused { .. }
            | sc_cdn::CdnError::HttpStatus { .. }
            | sc_cdn::CdnError::Transport { .. }
            | sc_cdn::CdnError::Proxy { .. }
            | sc_cdn::CdnError::InvalidResponse { .. }
            | sc_cdn::CdnError::InvalidRangeResponse { .. }
    )
}

fn source_failure(error: sc_cdn::CdnError, candidates: usize) -> DownloadError {
    let summary = describe_source_failure(&error, candidates);
    let disposition = error.retry_disposition();
    let candidate_scoped = candidate_scoped_failure(&error);
    match error {
        sc_cdn::CdnError::Unauthorized { .. } => DownloadError::AuthorizationExhausted,
        sc_cdn::CdnError::StaleSession => DownloadError::SessionGenerationLost,
        sc_cdn::CdnError::Transport { stage, .. } => match (stage, disposition) {
            (_, RetryDisposition::Permanent) => DownloadError::CandidateWindowRefused(summary),
            (_, RetryDisposition::Cancelled) => DownloadError::Cancelled,
            (
                sc_cdn::TransportStage::Connect
                | sc_cdn::TransportStage::Dns
                | sc_cdn::TransportStage::AddressPolicy,
                RetryDisposition::Retry,
            ) => DownloadError::TransportConnect,
            (
                sc_cdn::TransportStage::Tls
                | sc_cdn::TransportStage::TlsTrust
                | sc_cdn::TransportStage::TlsAlert,
                RetryDisposition::Retry,
            ) => DownloadError::TransportTls,
            (_, RetryDisposition::Retry) => DownloadError::TransportBody,
        },
        sc_cdn::CdnError::InvalidResponse { .. } => match disposition {
            RetryDisposition::Retry => DownloadError::TransportBody,
            RetryDisposition::Permanent => DownloadError::CandidateWindowRefused(summary),
            RetryDisposition::Cancelled => DownloadError::Cancelled,
        },
        _ => match disposition {
            RetryDisposition::Retry => DownloadError::CandidateSetExhausted(summary),
            RetryDisposition::Permanent if candidate_scoped => {
                DownloadError::CandidateWindowRefused(summary)
            }
            RetryDisposition::Permanent => DownloadError::SourcePermanent(summary),
            RetryDisposition::Cancelled => DownloadError::Cancelled,
        },
    }
}

/// Adds what the CDN client knows and its message leaves out: the network layer it stopped at, and how many
/// candidates the depot offered.
///
/// Both are what a device reading needs and neither is a host, a token, or a URL: the stage word is one of
/// `transport_dns`, `transport_address_policy`, `transport_connect`, `transport_tls_trust`,
/// `transport_tls_alert`, `transport_tls`, and the count is a number. A transport failure that names only
/// the candidate and the word cannot tell a refused handshake from a connection the peer cut mid-body, and a
/// candidate that is the *last one tried* looks the same as a depot that offered exactly one.
fn describe_source_failure(error: &sc_cdn::CdnError, candidates: usize) -> String {
    match error.transport_stage_word() {
        Some(stage) => format!("{error} at {stage}, candidates={candidates}"),
        None => format!("{error}, candidates={candidates}"),
    }
}

/// Fetches chunks through CDN clients and hands back decoded payloads.
///
/// A streaming reader validates a chunk against the checksum the manifest states, and that checksum covers
/// the **decompressed** payload, so the source has to decode before returning: fetch, decrypt, decompress
/// by the payload's own magic, and verify against the manifest's checksum. The fetch itself runs on a pooled
/// client, and the client goes back to the pool before the decode, so decoding one chunk overlaps the fetch of
/// the next instead of holding the only client while it runs.
pub struct DecodingCdnSource<H, T, A> {
    source: ContinuingChunkSource<CdnClient<H, T, A>>,
    depot_key: [u8; 32],
}

impl<H, T, A> DecodingCdnSource<H, T, A> {
    /// Wraps a built client, the granted Depot key, and the builder that replaces the client.
    pub fn new(
        first: CdnClient<H, T, A>,
        depot_key: [u8; 32],
        builder: CdnClientBuilder<H, T, A>,
    ) -> Self {
        Self::with_budget(
            first,
            depot_key,
            builder,
            sc_download::MAX_PROCESS_CHUNK_CONCURRENCY,
        )
    }

    /// Wraps a built client with an explicit ceiling on live clients.
    pub fn with_budget(
        first: CdnClient<H, T, A>,
        depot_key: [u8; 32],
        builder: CdnClientBuilder<H, T, A>,
        budget: usize,
    ) -> Self {
        Self::with_continuation(first, depot_key, builder, budget, None)
    }

    /// Wraps a decoding source and continues through later authorized candidate windows.
    pub fn with_continuation(
        first: CdnClient<H, T, A>,
        depot_key: [u8; 32],
        builder: CdnClientBuilder<H, T, A>,
        budget: usize,
        continuation: Option<CdnClientContinuation<CdnClient<H, T, A>>>,
    ) -> Self {
        Self {
            source: ContinuingChunkSource::new(first, builder, budget, continuation),
            depot_key,
        }
    }

    /// The telemetry of the current access window.
    pub fn telemetry(&self) -> CdnTelemetry {
        self.source
            .current()
            .map(|(pool, _)| pool.telemetry())
            .unwrap_or_default()
    }
}

/// The same source through the owned reader trait, so a factory whose caller holds a `Box<dyn ChunkSource>`
/// (the range-stream plane) can hand out decoded payloads too.
impl<H, T, A> ChunkSource for DecodingCdnSource<H, T, A>
where
    H: HttpClient + Send,
    T: TrustProvider + Send,
    A: AuthorizationRefresher + Send,
{
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        SharedChunkSource::fetch(self, chunk)
    }
}

impl<H, T, A> SharedChunkSource for DecodingCdnSource<H, T, A>
where
    H: HttpClient + Send,
    T: TrustProvider + Send,
    A: AuthorizationRefresher + Send,
{
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.fetch_with_telemetry(chunk).map(|fetch| fetch.payload)
    }

    fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        fetch_transformed(&self.source, chunk, |payload| {
            decode_payload(&payload, chunk, &self.depot_key)
        })
    }

    fn fetch_with_telemetry_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_transport::OperationCancellation,
    ) -> Result<ChunkFetch, DownloadError> {
        fetch_transformed_cancellable(&self.source, chunk, cancellation, |payload| {
            decode_payload_cancellable(&payload, chunk, &self.depot_key, cancellation)
        })
    }
}

/// Decodes one fetched payload against the manifest's own checksum and size.
///
/// A decode failure is the manifest and the payload disagreeing about the content, so it keeps the typed
/// [`DownloadError::Decode`] family (`ContentCorrupted`) instead of collapsing into a generic source string,
/// which the FFI publishes as a network family. The distinction is what a host uses to decide whether
/// retrying the fetch can help.
fn decode_payload(
    payload: &[u8],
    chunk: &ManifestChunk,
    depot_key: &[u8; 32],
) -> Result<Vec<u8>, DownloadError> {
    sc_depot::decode_self_describing_chunk(
        payload,
        chunk.uncompressed_size,
        chunk.checksum,
        depot_key,
        sc_depot::DecodeLimits::default(),
    )
    .map_err(DownloadError::Decode)
}

fn decode_payload_cancellable(
    payload: &[u8],
    chunk: &ManifestChunk,
    depot_key: &[u8; 32],
    cancellation: &sc_transport::OperationCancellation,
) -> Result<Vec<u8>, DownloadError> {
    sc_depot::decode_self_describing_chunk_cancellable(
        payload,
        chunk.uncompressed_size,
        chunk.checksum,
        depot_key,
        sc_depot::DecodeLimits::default(),
        &|| cancellation.is_cancelled(),
    )
    .map_err(|error| match error {
        sc_depot::DepotError::Cancelled => DownloadError::Cancelled,
        other => DownloadError::Decode(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{ChunkCompression, ChunkId};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn chunk_of(checksum: u32) -> ManifestChunk {
        ManifestChunk {
            id: ChunkId::from_bytes([3; 20]),
            offset: 0,
            compressed_size: 16,
            uncompressed_size: 16,
            checksum,
            compression: ChunkCompression::Stored,
        }
    }

    /// The failure text carries the layer and the candidate count, because those are the two things a device
    /// reading cannot otherwise know: the word `InvalidResponse` covers DNS, TLS, and an unplaceable transport
    /// failure alike, and a candidate named in the text may be the last one tried rather than the only one.
    ///
    /// The TLS trust word is the one a device gateway produces: it is the reason a chain this build's roots
    /// do not cover has to read differently from a handshake the peer cut.
    #[test]
    fn a_transport_failure_names_its_layer_and_the_candidate_count() {
        let error = sc_cdn::CdnError::Transport {
            candidate: "cdn-2-https".to_owned(),
            failure: sc_cdn::RetryFailure::InvalidResponse,
            stage: sc_cdn::TransportStage::TlsTrust,
        };
        let text = describe_source_failure(&error, 6);
        assert!(text.contains("cdn-2-https"), "{text}");
        assert!(text.contains("transport_tls_trust"), "{text}");
        assert!(text.contains("candidates=6"), "{text}");

        // An alert from the peer is its own TLS reason, so the text names it rather than leaving both
        // handshake failures under the same word.
        let alerted = sc_cdn::CdnError::Transport {
            candidate: "cdn-2-https".to_owned(),
            failure: sc_cdn::RetryFailure::InvalidResponse,
            stage: sc_cdn::TransportStage::TlsAlert,
        };
        let text = describe_source_failure(&alerted, 6);
        assert!(text.contains("transport_tls_alert"), "{text}");
        assert!(text.contains("candidates=6"), "{text}");

        // A handshake failure the classifier could not place keeps the unclassified TLS word.
        let unclassified = sc_cdn::CdnError::Transport {
            candidate: "cdn-2-https".to_owned(),
            failure: sc_cdn::RetryFailure::InvalidResponse,
            stage: sc_cdn::TransportStage::Tls,
        };
        let text = describe_source_failure(&unclassified, 6);
        assert!(text.contains("transport_tls"), "{text}");
        assert!(!text.contains("transport_tls_trust"), "{text}");

        // A refused answer is its own layer, so the text names the policy instead of reading as a name
        // that did not resolve.
        let refused = sc_cdn::CdnError::Transport {
            candidate: "cdn-2-https".to_owned(),
            failure: sc_cdn::RetryFailure::InvalidResponse,
            stage: sc_cdn::TransportStage::AddressPolicy,
        };
        let text = describe_source_failure(&refused, 6);
        assert!(text.contains("transport_address_policy"), "{text}");
        assert!(text.contains("candidates=6"), "{text}");

        // A failure the host client could not place says so by carrying no stage word at all.
        let unplaced = sc_cdn::CdnError::Transport {
            candidate: "cdn-2-https".to_owned(),
            failure: sc_cdn::RetryFailure::InvalidResponse,
            stage: sc_cdn::TransportStage::Other,
        };
        let text = describe_source_failure(&unplaced, 1);
        assert!(text.contains("candidates=1"), "{text}");
        assert!(!text.contains("transport_dns"), "{text}");
    }

    #[test]
    fn a_final_transient_cdn_failure_marks_the_candidate_set_exhausted() {
        let error = source_failure(
            sc_cdn::CdnError::Transport {
                candidate: "cdn-2-https".to_owned(),
                failure: sc_cdn::RetryFailure::ConnectionReset,
                stage: sc_cdn::TransportStage::Connect,
            },
            3,
        );

        assert!(matches!(error, DownloadError::TransportConnect));
        assert_eq!(error.retry_disposition(), RetryDisposition::Retry);
        assert_eq!(error.code(), sc_types::ErrorCode::CdnUnavailable);
        assert!(error.sdk_error().is_retryable());
    }

    #[test]
    fn permanent_transport_and_response_failures_keep_their_retry_disposition() {
        let cases = [
            sc_cdn::CdnError::Transport {
                candidate: "cdn-0".to_owned(),
                failure: sc_cdn::RetryFailure::InvalidResponse,
                stage: sc_cdn::TransportStage::AddressPolicy,
            },
            sc_cdn::CdnError::Transport {
                candidate: "cdn-0".to_owned(),
                failure: sc_cdn::RetryFailure::InvalidResponse,
                stage: sc_cdn::TransportStage::TlsTrust,
            },
            sc_cdn::CdnError::Transport {
                candidate: "cdn-0".to_owned(),
                failure: sc_cdn::RetryFailure::InvalidResponse,
                stage: sc_cdn::TransportStage::TlsAlert,
            },
        ];
        for error in cases {
            let mapped = source_failure(error, 1);
            assert!(
                matches!(mapped, DownloadError::CandidateWindowRefused(_)),
                "{mapped:?}"
            );
            assert_eq!(mapped.retry_disposition(), RetryDisposition::Permanent);
            assert!(should_advance_window(&mapped));
        }
    }

    #[test]
    fn typed_exhaustion_advances_but_preserves_the_final_cause() {
        for error in [
            DownloadError::TransportConnect,
            DownloadError::TransportTls,
            DownloadError::TransportBody,
            DownloadError::AuthorizationExhausted,
        ] {
            assert!(should_advance_window(&error), "{error:?}");
        }
        assert!(!should_advance_window(
            &DownloadError::SessionGenerationLost
        ));
        assert!(!should_advance_window(&DownloadError::SourcePermanent(
            "refused".to_owned()
        )));
    }

    #[test]
    fn continuation_waiters_keep_typed_generation_and_control_plane_failures() {
        for error in [
            DownloadError::SessionGenerationLost,
            DownloadError::ContentDirectoryUnavailable,
            DownloadError::ManifestTransportUnavailable,
        ] {
            let expected = error.code();
            let replayed = ContinuationFailure::capture(&error).into_error();
            assert_eq!(replayed.code(), expected);
        }
    }

    #[test]
    fn a_stale_session_rebuilds_from_the_current_continuation_generation() {
        let error = source_failure(sc_cdn::CdnError::StaleSession, 1);
        assert!(matches!(error, DownloadError::SessionGenerationLost));
        assert_eq!(error.code(), sc_types::ErrorCode::SessionGenerationLost);
    }

    #[test]
    fn a_cancelled_cdn_fetch_keeps_the_cancelled_family() {
        let error = source_failure(
            sc_cdn::CdnError::Cancelled {
                candidate: "cdn-0-https".to_owned(),
            },
            1,
        );
        assert!(matches!(error, DownloadError::Cancelled));
        assert_eq!(error.retry_disposition(), RetryDisposition::Cancelled);
    }

    /// A payload that does not decode is a content failure, not a transport one: the family the FFI carries is
    /// `ContentCorrupted` and its retry advice is "never", so a host does not re-fetch a corrupt chunk forever.
    #[test]
    fn a_payload_that_fails_to_decode_keeps_the_content_corrupted_family() {
        let error = decode_payload(&[0_u8; 16], &chunk_of(0), &[0_u8; 32])
            .expect_err("a payload that does not decode must fail");
        assert_eq!(error.code(), sc_types::ErrorCode::ContentCorrupted);
        assert!(!error.sdk_error().is_retryable());
    }

    /// The pool's own client stand-in: an identity and the counters a real client would have gathered.
    struct FakeClient {
        id: usize,
        telemetry: CdnTelemetry,
        ordinal: usize,
    }

    /// What the real pool does with a client as it comes back: drain its counters, then hand them to checkin.
    fn release(pool: &CdnClientPool<FakeClient>, mut client: FakeClient) {
        let telemetry = std::mem::take(&mut client.telemetry);
        pool.checkin(client, telemetry);
    }

    fn counting_pool(budget: usize) -> (Arc<CdnClientPool<FakeClient>>, Arc<AtomicUsize>) {
        let built = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&built);
        let pool = CdnClientPool::with_budget(
            FakeClient {
                id: 0,
                telemetry: CdnTelemetry::default(),
                ordinal: 0,
            },
            Box::new(move |ordinal: usize| {
                let id = counter.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(FakeClient {
                    id,
                    telemetry: CdnTelemetry::default(),
                    ordinal,
                })
            }),
            budget,
        );
        (Arc::new(pool), built)
    }

    #[test]
    fn concurrent_exhaustion_advances_exactly_one_window() {
        let calls = Arc::new(AtomicUsize::new(0));
        let continuation_calls = Arc::clone(&calls);
        let source = Arc::new(ContinuingChunkSource::new(
            FakeClient {
                id: 0,
                telemetry: CdnTelemetry::default(),
                ordinal: 0,
            },
            Box::new(|_| Err(pool_error("unused builder"))),
            1,
            Some(Arc::new(move || {
                continuation_calls.fetch_add(1, Ordering::SeqCst);
                Ok(Some(ContinuedClientSet {
                    first: FakeClient {
                        id: 3,
                        telemetry: CdnTelemetry::default(),
                        ordinal: 0,
                    },
                    builder: Box::new(|_| Err(pool_error("unused builder"))),
                }))
            })),
        ));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let source = Arc::clone(&source);
                std::thread::spawn(move || source.advance(0))
            })
            .collect();
        for thread in threads {
            assert!(thread.join().expect("join").expect("advance"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(source.current().expect("current").1, 1);
    }

    #[test]
    fn exhausted_continuation_is_not_requested_again() {
        let calls = Arc::new(AtomicUsize::new(0));
        let continuation_calls = Arc::clone(&calls);
        let source = ContinuingChunkSource::new(
            FakeClient {
                id: 0,
                telemetry: CdnTelemetry::default(),
                ordinal: 0,
            },
            Box::new(|_| Err(pool_error("unused builder"))),
            1,
            Some(Arc::new(move || {
                continuation_calls.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            })),
        );
        assert!(!source.advance(0).expect("first exhaustion"));
        assert!(!source.advance(0).expect("remember exhaustion"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// Returning a client makes it the next one handed out, so a run does not rebuild a client per chunk and
    /// does not lose the per-client state that must not be duplicated.
    #[test]
    fn a_returned_client_is_the_next_one_handed_out() {
        let (pool, built) = counting_pool(1);
        let first = pool.checkout(None).expect("the seeded client is available");
        assert_eq!(first.id, 0, "the built client is the first one handed out");
        release(&pool, first);
        let second = pool
            .checkout(None)
            .expect("the returned client is available");
        assert_eq!(second.id, 0, "the same client comes back");
        assert_eq!(
            built.load(Ordering::SeqCst),
            0,
            "reuse must not build another client"
        );
    }

    /// Counters gathered on a client are folded into the pool when it comes back, so the pool's total describes
    /// every fetch rather than the last one.
    #[test]
    fn a_returned_clients_telemetry_is_folded_into_the_pool_total() {
        let (pool, _built) = counting_pool(1);
        for attempts in 1..=3_u64 {
            let mut client = pool.checkout(None).expect("the seeded client is available");
            client.telemetry.attempts = attempts;
            release(&pool, client);
        }
        assert_eq!(
            pool.telemetry().attempts,
            6,
            "1 + 2 + 3 attempts must all be counted"
        );
    }

    /// Every client after the seeded one is told its own ordinal, which is what lets a builder vary the
    /// candidate order per client instead of pointing a whole run at one host.
    #[test]
    fn each_built_client_is_told_its_own_ordinal() {
        let (pool, _built) = counting_pool(4);
        // All four are held at once: returning one would hand the same client back, and no other would exist.
        let held: Vec<FakeClient> = (0..4)
            .map(|_| pool.checkout(None).expect("the pool has budget for four"))
            .collect();
        let mut ordinals: Vec<usize> = held.iter().map(|client| client.ordinal).collect();
        ordinals.sort_unstable();
        assert_eq!(ordinals, vec![0, 1, 2, 3]);
        for client in held {
            pool.checkin(client, CdnTelemetry::default());
        }
    }

    /// A fetch that arrives with the budget spent waits for a client instead of opening one, and the wait ends
    /// when the checked-out client comes back.
    #[test]
    fn a_fetch_beyond_the_budget_waits_for_a_client_to_return() {
        let (pool, _built) = counting_pool(1);
        let held = pool.checkout(None).expect("the seeded client is available");
        let waiter = Arc::clone(&pool);
        let (sender, receiver) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let client = waiter.checkout(None);
            let _ = sender.send(client.is_ok());
        });
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_millis(200))
                .is_err(),
            "a checkout without budget must wait rather than build past the ceiling"
        );
        release(&pool, held);
        assert_eq!(
            receiver.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(true),
            "returning a client must release the waiting checkout"
        );
        handle.join().expect("the waiting thread must finish");
    }

    #[test]
    fn a_cancelled_checkout_returns_before_a_held_client_is_released() {
        let (pool, _built) = counting_pool(1);
        let held = pool.checkout(None).expect("the seeded client is available");
        let cancellation = sc_transport::OperationCancellation::new();
        let waiter = Arc::clone(&pool);
        let waiting_cancellation = cancellation.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let result = waiter.checkout(Some(&waiting_cancellation));
            let _ = sender.send(matches!(result, Err(DownloadError::Cancelled)));
        });

        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "the waiter must actually reach the exhausted pool"
        );
        cancellation.cancel();
        assert_eq!(
            receiver.recv_timeout(std::time::Duration::from_secs(1)),
            Ok(true),
            "cancellation must settle before the held client is returned"
        );
        release(&pool, held);
        handle.join().expect("the cancelled waiter must finish");
    }
}
