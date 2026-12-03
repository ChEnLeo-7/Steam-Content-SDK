//! A synchronous, restartable local download engine.
//!
//! The engine accepts already-addressed encoded chunks from an injected [`ChunkSource`].  Network
//! protocol, authentication, and CDN policy remain outside this crate.  Each decoded chunk is
//! written at its manifest offset, synchronized, and then recorded in a Manifest-bound journal.

mod governor;
mod registry;
mod scheduler;

pub use registry::{
    DownloadTaskRecord, TaskRegistry, TaskRegistryError, TaskRegistryLimits, TaskRegistryLoad,
};
pub use scheduler::{DownloadSchedule, SchedulePolicy, MAX_CHUNK_CONCURRENCY};

use governor::{DecodedLease, EncodedLease, TaskPermit};
use sc_depot::{decode_chunk_auto, DecodeLimits, DepotError};
use sc_storage::{
    CheckpointIdentity, CheckpointJournal, CheckpointRecord, RandomAccessSink, RandomAccessSource,
    StagingCleanupPolicy, StagingCleanupReport, StagingPreflight, StorageError, StorageProvider,
};
use sc_types::{
    ChunkId, DepotManifest, ErrorCode, ManifestChunk, ManifestFile, RelativePath, RetryDisposition,
    SdkError, TaskEvent, TaskId, TaskProgress, TaskState,
};
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::{Duration, Instant};

static OUTSTANDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn start_sampler() {
    use std::sync::OnceLock;
    static SAMPLER: OnceLock<()> = OnceLock::new();
    SAMPLER.get_or_init(|| {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_millis(100));
            stat_log(&format!(
                "sample outstanding={} live={}",
                OUTSTANDING.load(std::sync::atomic::Ordering::Relaxed),
                LIVE.load(std::sync::atomic::Ordering::Relaxed)
            ));
        });
    });
}

fn stat_log(message: &str) {
    use std::io::Write as _;
    use std::sync::{Mutex, OnceLock};
    static LOG: OnceLock<Mutex<std::fs::File>> = OnceLock::new();
    let file = LOG.get_or_init(|| {
        let path = std::env::temp_dir().join("sc_stats.log");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .or_else(|_| std::fs::OpenOptions::new().write(true).open("/dev/null"))
            .expect("a stat log sink");
        Mutex::new(file)
    });
    if let Ok(mut sink) = file.lock() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_micros())
            .unwrap_or(0);
        let _ = writeln!(sink, "{now} {message}");
    }
}

fn commit_log(message: &str) {
    use std::io::Write as _;
    use std::sync::{Mutex, OnceLock};
    static LOG: OnceLock<Mutex<std::fs::File>> = OnceLock::new();
    let file = LOG.get_or_init(|| {
        let path = std::env::temp_dir().join("sc_commit.log");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .or_else(|_| std::fs::OpenOptions::new().write(true).open("/dev/null"))
            .expect("a commit log sink");
        Mutex::new(file)
    });
    if let Ok(mut sink) = file.lock() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_micros())
            .unwrap_or(0);
        let _ = writeln!(sink, "{now} {message}");
    }
}

fn fetch_log(message: &str) {
    use std::io::Write as _;
    use std::sync::{Mutex, OnceLock};
    static LOG: OnceLock<Mutex<std::fs::File>> = OnceLock::new();
    let file = LOG.get_or_init(|| {
        let path = std::env::temp_dir().join("sc_stall.log");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .or_else(|_| std::fs::OpenOptions::new().write(true).open("/dev/null"))
            .expect("a stall log sink");
        Mutex::new(file)
    });
    if let Ok(mut sink) = file.lock() {
        let _ = writeln!(sink, "{message}");
    }
}

pub use sc_types::{DownloadEvent, DownloadProgress, DownloadTaskState};

/// Process-wide ceiling for chunk fetches across all concurrently running tasks.
pub const MAX_PROCESS_CHUNK_CONCURRENCY: usize = governor::MAX_ACTIVE_FETCHES;

/// Process-wide ceiling for concurrently admitted download tasks.
pub const MAX_PROCESS_ACTIVE_TASKS: usize = governor::MAX_ACTIVE_TASKS;

/// Process-wide ceiling for the sum of encoded and decoded chunk estimates held in flight.
pub const MAX_PROCESS_IN_FLIGHT_ESTIMATED_BYTES: u64 = governor::MAX_IN_FLIGHT_ESTIMATED_BYTES;

static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1);

/// Absolute ceiling for attempts of one chunk whose source reports a transient failure.
pub const MAX_TRANSIENT_FETCH_ATTEMPTS: u32 = 8;
/// Absolute ceiling for a configured transient retry delay.
pub const MAX_TRANSIENT_BACKOFF: Duration = Duration::from_secs(60);
const TRANSIENT_BACKOFF_POLL_MS: u64 = 25;

/// A validated retry and exponential-backoff policy for transient chunk-source failures.
///
/// Attempts include the initial fetch. The default preserves the original three attempts and
/// 100–1,000 ms backoff range. Construction enforces process safety maxima before a policy can enter
/// [`DownloadConfig`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransientRetryPolicy {
    attempts: u32,
    base_delay_ms: u64,
    max_delay_ms: u64,
}

impl TransientRetryPolicy {
    /// Validates a transient retry policy against the crate's fixed absolute maxima.
    pub fn new(
        attempts: u32,
        base_delay: Duration,
        max_delay: Duration,
    ) -> Result<Self, RuntimePolicyError> {
        if attempts == 0 {
            return Err(RuntimePolicyError::InvalidRetryPolicy(
                "attempt count must be non-zero",
            ));
        }
        if attempts > MAX_TRANSIENT_FETCH_ATTEMPTS {
            return Err(RuntimePolicyError::LimitExceeded {
                resource: "transient fetch attempts",
                requested: u64::from(attempts),
                limit: u64::from(MAX_TRANSIENT_FETCH_ATTEMPTS),
            });
        }
        let base_delay_ms = u64::try_from(base_delay.as_millis()).map_err(|_| {
            RuntimePolicyError::LimitExceeded {
                resource: "transient backoff",
                requested: u64::MAX,
                limit: MAX_TRANSIENT_BACKOFF.as_millis() as u64,
            }
        })?;
        let max_delay_ms = u64::try_from(max_delay.as_millis()).map_err(|_| {
            RuntimePolicyError::LimitExceeded {
                resource: "transient backoff",
                requested: u64::MAX,
                limit: MAX_TRANSIENT_BACKOFF.as_millis() as u64,
            }
        })?;
        if base_delay_ms == 0 || max_delay_ms == 0 || base_delay_ms > max_delay_ms {
            return Err(RuntimePolicyError::InvalidRetryPolicy(
                "backoff delays must be non-zero and base must not exceed maximum",
            ));
        }
        let absolute_max_ms = MAX_TRANSIENT_BACKOFF.as_millis() as u64;
        if max_delay_ms > absolute_max_ms {
            return Err(RuntimePolicyError::LimitExceeded {
                resource: "transient backoff",
                requested: max_delay_ms,
                limit: absolute_max_ms,
            });
        }
        Ok(Self {
            attempts,
            base_delay_ms,
            max_delay_ms,
        })
    }

    /// Returns the total attempts, including the initial fetch.
    pub const fn attempts(self) -> u32 {
        self.attempts
    }

    /// Returns the first retry's base delay.
    pub const fn base_delay(self) -> Duration {
        Duration::from_millis(self.base_delay_ms)
    }

    /// Returns the maximum retry delay.
    pub const fn max_delay(self) -> Duration {
        Duration::from_millis(self.max_delay_ms)
    }
}

impl Default for TransientRetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 3,
            base_delay_ms: 100,
            max_delay_ms: 1_000,
        }
    }
}

/// Validation or lifecycle failure from a runtime resource policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimePolicyError {
    InvalidRetryPolicy(&'static str),
    LimitExceeded {
        resource: &'static str,
        requested: u64,
        limit: u64,
    },
}

impl fmt::Display for RuntimePolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRetryPolicy(reason) => write!(formatter, "invalid retry policy: {reason}"),
            Self::LimitExceeded {
                resource,
                requested,
                limit,
            } => write!(
                formatter,
                "{resource} value {requested} exceeds the absolute maximum {limit}"
            ),
        }
    }
}

impl std::error::Error for RuntimePolicyError {}

fn transient_backoff_ms(policy: TransientRetryPolicy, chunk: &ManifestChunk, attempt: u32) -> u64 {
    let exponent = attempt.saturating_sub(2).min(63);
    let base = policy
        .base_delay_ms
        .saturating_mul(1_u64 << exponent)
        .min(policy.max_delay_ms);
    // Stable per-chunk jitter avoids synchronizing concurrent workers without requiring shared RNG state.
    let jitter_ceiling = (base / 4).max(1);
    let seed = chunk
        .id
        .as_bytes()
        .iter()
        .fold(u64::from(attempt), |value, byte| {
            value.rotate_left(5) ^ u64::from(*byte)
        });
    base.saturating_add(seed % jitter_ceiling)
        .min(policy.max_delay_ms)
}

fn wait_for_retry(control: &TaskControl, delay_ms: u64) -> Result<(), DownloadError> {
    let deadline = Instant::now() + Duration::from_millis(delay_ms);
    loop {
        if control.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        if control.is_paused() {
            return Err(DownloadError::Paused);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        std::thread::sleep(
            deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(TRANSIENT_BACKOFF_POLL_MS)),
        );
    }
}

/// A location within a manifest file.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChunkKey {
    pub file_index: u32,
    pub chunk_index: u32,
}

/// A validated manifest execution plan.
#[derive(Clone, Debug)]
pub struct DownloadPlan {
    manifest: DepotManifest,
    order: Vec<ChunkKey>,
    total_bytes: u64,
}

impl DownloadPlan {
    /// Validates manifest layouts and creates the manifest-order plan.
    ///
    /// The order a file's chunks are listed in is not part of the format: the decode preflight accepts any
    /// listing that covers the file exactly once and records why (a live manifest states a file's chunks as a
    /// rotation of the offset order). Coverage is therefore checked the same way here - sort the ranges, then
    /// walk them - and the document's own listing order is kept only as the fetch sequence. Requiring array
    /// order here made a manifest the decode path had already accepted unplannable, which is what a device
    /// reading reported as `invalid download plan: chunk layout is not contiguous`.
    pub fn new(manifest: DepotManifest) -> Result<Self, DownloadError> {
        let mut order = Vec::new();
        let mut total_bytes = 0_u64;
        for (file_index, file) in manifest.files.iter().enumerate() {
            let file_index = u32::try_from(file_index)
                .map_err(|_| DownloadError::PlanInvalid("manifest has too many files"))?;
            let mut ranges = Vec::with_capacity(file.chunks.len());
            for (chunk_index, chunk) in file.chunks.iter().enumerate() {
                let chunk_index = u32::try_from(chunk_index)
                    .map_err(|_| DownloadError::PlanInvalid("file has too many chunks"))?;
                if chunk.compressed_size == 0 || chunk.uncompressed_size == 0 {
                    return Err(DownloadError::PlanInvalid("chunk size is zero"));
                }
                let end = chunk
                    .offset
                    .checked_add(chunk.uncompressed_size)
                    .ok_or(DownloadError::ArithmeticOverflow)?;
                if end > file.size {
                    return Err(DownloadError::PlanInvalid("chunk extends past the file"));
                }
                ranges.push((chunk.offset, end, chunk_index));
                order.push(ChunkKey {
                    file_index,
                    chunk_index,
                });
            }
            ranges.sort_unstable_by_key(|(start, _, _)| *start);
            let mut covered = 0_u64;
            for (start, end, _) in &ranges {
                if *start != covered {
                    return Err(DownloadError::PlanInvalid(
                        "file chunk ranges do not cover the file",
                    ));
                }
                covered = *end;
            }
            if covered != file.size {
                return Err(DownloadError::PlanInvalid(
                    "file layout does not cover file",
                ));
            }
            total_bytes = total_bytes
                .checked_add(file.size)
                .ok_or(DownloadError::ArithmeticOverflow)?;
        }
        Ok(Self {
            manifest,
            order,
            total_bytes,
        })
    }

    /// Returns the manifest used by this plan.
    pub fn manifest(&self) -> &DepotManifest {
        &self.manifest
    }

    /// Returns the checked total decoded length.
    pub const fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Returns a conservative preflight reservation for complete staging output.
    ///
    /// The reservation intentionally does not discount final files or resumable staging because
    /// neither has been validated when preflight runs.
    pub const fn required_staging_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Returns the order in which chunks will be requested.
    pub fn order(&self) -> &[ChunkKey] {
        &self.order
    }

    /// Replaces manifest order with a validated permutation, useful for priority schedulers.
    pub fn with_chunk_order(mut self, order: Vec<ChunkKey>) -> Result<Self, DownloadError> {
        if order.len() != self.order.len() {
            return Err(DownloadError::PlanInvalid(
                "chunk order has the wrong length",
            ));
        }
        let expected: BTreeSet<_> = self.order.iter().copied().collect();
        let actual: BTreeSet<_> = order.iter().copied().collect();
        if expected != actual {
            return Err(DownloadError::PlanInvalid(
                "chunk order is not a permutation",
            ));
        }
        self.order = order;
        Ok(self)
    }
}

/// A download destination and its durable recovery journal.
#[derive(Clone, Debug)]
pub struct DownloadRequest {
    pub plan: DownloadPlan,
    pub destination: RelativePath,
    pub checkpoint_path: PathBuf,
    decode_key: Option<[u8; 32]>,
    expected_file_hashes: BTreeMap<RelativePath, [u8; 20]>,
}

impl DownloadRequest {
    /// Creates a request rooted at a safe relative destination directory.
    pub fn new(
        plan: DownloadPlan,
        destination: impl AsRef<str>,
        checkpoint_path: impl Into<PathBuf>,
    ) -> Result<Self, DownloadError> {
        let destination = RelativePath::new(destination.as_ref())
            .map_err(|_| DownloadError::PlanInvalid("destination path is unsafe"))?;
        Ok(Self {
            plan,
            destination,
            checkpoint_path: checkpoint_path.into(),
            decode_key: None,
            expected_file_hashes: BTreeMap::new(),
        })
    }

    /// Supplies an ephemeral AES-256 key for encrypted chunk payloads.
    ///
    /// The key is used only during this process and is never written to the checkpoint journal.
    pub fn with_decode_key(mut self, key: [u8; 32]) -> Self {
        self.decode_key = Some(key);
        self
    }

    /// Adds an expected SHA-1 for a manifest-relative file.
    pub fn with_file_sha1(
        mut self,
        path: impl AsRef<str>,
        expected: [u8; 20],
    ) -> Result<Self, DownloadError> {
        let path = RelativePath::new(path.as_ref())
            .map_err(|_| DownloadError::PlanInvalid("expected hash path is unsafe"))?;
        if !self
            .plan
            .manifest
            .files
            .iter()
            .any(|file| file.path == path)
        {
            return Err(DownloadError::PlanInvalid(
                "expected hash path is not in manifest",
            ));
        }
        self.expected_file_hashes.insert(path, expected);
        Ok(self)
    }

    fn destination_for(&self, file: &ManifestFile) -> Result<RelativePath, DownloadError> {
        let path = format!("{}/{}", self.destination.as_str(), file.path.as_str());
        RelativePath::new(path)
            .map_err(|_| DownloadError::PlanInvalid("destination path is unsafe"))
    }

    fn staging_for(&self, file_index: u32) -> Result<RelativePath, DownloadError> {
        let path = format!(
            "{}/.sc-{}-{}.part",
            self.destination.as_str(),
            self.plan.manifest.manifest_id,
            file_index
        );
        RelativePath::new(path).map_err(|_| DownloadError::PlanInvalid("staging path is unsafe"))
    }
}

/// A source of encoded payloads.  It is deliberately independent of transport and protocol.
pub trait ChunkSource {
    /// Fetches one encoded payload for the supplied manifest metadata.
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError>;

    /// Fetches a payload with transport accounting when the source can provide it.
    fn fetch_with_telemetry(&mut self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        let started = std::time::Instant::now();
        let payload = self.fetch(chunk)?;
        Ok(ChunkFetch {
            pre_decoded: false,
            payload,
            retry_count: 0,
            duplicate_bytes: 0,
            source_micros: elapsed_micros(started),
            decode_micros: 0,
            cdn_provider: 0,
            cdn_host: None,
        })
    }
}

/// One fetched payload, source-observed retry traffic, and measured phase durations.
///
/// `source_micros` is time spent obtaining bytes from the source (including transport and any
/// source-owned waiting). `decode_micros` is nonzero only when the source exposes a distinct
/// transform such as decrypt/decompress/checksum validation. Sources using the default seam report
/// their complete operation as source time rather than inventing an unsupported split.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkFetch {
    pub payload: Vec<u8>,
    pub retry_count: u64,
    pub duplicate_bytes: u64,
    pub source_micros: u64,
    pub decode_micros: u64,
    /// Sanitized provider ordinal; zero means unknown.
    pub cdn_provider: u32,
    /// Validated bare transport hostname for this successful CDN fetch, when known.
    /// It contains no scheme, port, path, token, credentials, or request authority.
    pub cdn_host: Option<String>,
    /// Whether the source already handed back the decoded payload.
    pub pre_decoded: bool,
}

fn elapsed_micros(started: std::time::Instant) -> u64 {
    started.elapsed().as_micros().try_into().unwrap_or(u64::MAX)
}

/// A chunk source that may be read concurrently from several workers.
///
/// The synchronous engine can prefetch a bounded sliding window of chunks through this boundary while the
/// commit path stays serial. Implementations must be safe to call from multiple threads at once; a
/// source that is genuinely exclusive can be adapted with [`MutexChunkSource`], which serializes it
/// and therefore gains no throughput from concurrency.
pub trait SharedChunkSource: Send + Sync {
    /// Fetches one encoded payload.
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError>;

    /// Fetches a payload with transport accounting when the source can provide it.
    fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        let started = std::time::Instant::now();
        let payload = self.fetch(chunk)?;
        Ok(ChunkFetch {
            pre_decoded: false,
            payload,
            retry_count: 0,
            duplicate_bytes: 0,
            source_micros: elapsed_micros(started),
            decode_micros: 0,
            cdn_provider: 0,
            cdn_host: None,
        })
    }

    /// Fetches one payload under a generation-scoped cancellation signal.
    ///
    /// Production network sources override this method so cancellation reaches their real transport/body.
    /// The default preserves custom source compatibility while fencing cancelled output from callers.
    fn fetch_with_telemetry_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_transport::OperationCancellation,
    ) -> Result<ChunkFetch, DownloadError> {
        if cancellation.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        let fetched = self.fetch_with_telemetry(chunk)?;
        if cancellation.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        Ok(fetched)
    }
}

/// Adapts an exclusive [`ChunkSource`] to the shared boundary by serializing access.
pub struct MutexChunkSource<C> {
    source: std::sync::Mutex<C>,
}

impl<C> MutexChunkSource<C> {
    /// Wraps an exclusive source.
    pub fn new(source: C) -> Self {
        Self {
            source: std::sync::Mutex::new(source),
        }
    }

    /// Returns the wrapped source.
    pub fn into_inner(self) -> C {
        self.source
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl<C> fmt::Debug for MutexChunkSource<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MutexChunkSource")
            .finish_non_exhaustive()
    }
}

impl<C: ChunkSource + Send> SharedChunkSource for MutexChunkSource<C> {
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        let mut source = self
            .source
            .lock()
            .map_err(|_| DownloadError::Source("chunk source lock is poisoned".to_owned()))?;
        source.fetch(chunk)
    }

    fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        let mut source = self
            .source
            .lock()
            .map_err(|_| DownloadError::Source("chunk source lock is poisoned".to_owned()))?;
        source.fetch_with_telemetry(chunk)
    }
}

/// An owned local chunk source for deterministic tests and offline callers.
#[derive(Clone, Debug, Default)]
pub struct InMemoryChunkSource {
    payloads: BTreeMap<ChunkId, Vec<u8>>,
    fetches: BTreeMap<ChunkId, u64>,
}

impl InMemoryChunkSource {
    /// Creates an empty source.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces an encoded payload.
    pub fn insert(&mut self, id: ChunkId, payload: impl Into<Vec<u8>>) {
        self.payloads.insert(id, payload.into());
    }

    /// Returns how many times a chunk has been requested.
    pub fn fetch_count(&self, id: ChunkId) -> u64 {
        self.fetches.get(&id).copied().unwrap_or(0)
    }
}

impl ChunkSource for InMemoryChunkSource {
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        let count = self.fetches.entry(chunk.id).or_insert(0);
        *count = count
            .checked_add(1)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        self.payloads
            .get(&chunk.id)
            .cloned()
            .ok_or(DownloadError::MissingChunk(chunk.id))
    }
}

/// Independent limits for the three bounded data stages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StageBudgets {
    pub max_network_buffer_bytes: u64,
    pub max_decode_buffer_bytes: u64,
    pub max_write_buffer_bytes: u64,
}

impl Default for StageBudgets {
    fn default() -> Self {
        Self {
            max_network_buffer_bytes: 64 * 1024 * 1024,
            max_decode_buffer_bytes: 256 * 1024 * 1024,
            max_write_buffer_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Engine configuration for bounded decoding and staging.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DownloadConfig {
    pub budgets: StageBudgets,
    pub decode_limits: DecodeLimits,
}

/// Thread-safe boundary controls for a synchronous run.
#[derive(Clone, Debug, Default)]
pub struct TaskControl {
    inner: Arc<TaskControlInner>,
}

#[derive(Debug, Default)]
struct TaskControlInner {
    paused: AtomicBool,
    cancelled: AtomicBool,
}

impl TaskControl {
    /// Requests a pause at the next durable chunk boundary.
    pub fn pause(&self) {
        self.inner.paused.store(true, Ordering::Release);
    }

    /// Clears a prior pause request.
    pub fn resume(&self) {
        self.inner.paused.store(false, Ordering::Release);
        self.inner.cancelled.store(false, Ordering::Release);
    }

    /// Clears a prior pause request without touching a cancellation.
    ///
    /// A host that resumes a run the pause never reached only wants the pause gone. Clearing the cancellation
    /// latch as well is what let a resume undo a cancel the host had already issued against a live run.
    pub fn clear_pause(&self) {
        self.inner.paused.store(false, Ordering::Release);
    }

    /// Requests cancellation.  Durable checkpoints remain available for a later resume.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
    }

    /// Returns whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Returns whether pausing was requested.
    pub fn is_paused(&self) -> bool {
        self.inner.paused.load(Ordering::Acquire)
    }
}

/// Monotonic time used for deterministic synchronous telemetry.
pub trait Clock {
    /// Returns elapsed monotonic microseconds in an arbitrary process-local epoch.
    fn now_micros(&self) -> u64;
}

/// The default process-local monotonic clock.
#[derive(Clone, Debug)]
pub struct SystemClock {
    started: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now_micros(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }
}

/// Observations for one bounded synchronous pipeline stage.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StageTelemetry {
    pub operations: u64,
    pub queued: u64,
    pub peak_queued: u64,
    pub active: u64,
    pub peak_active: u64,
    pub wait_micros: u64,
    pub duration_micros: u64,
}

impl StageTelemetry {
    fn observe<T>(
        &mut self,
        clock: &impl Clock,
        operation: impl FnOnce() -> Result<T, DownloadError>,
    ) -> Result<T, DownloadError> {
        self.operations = checked_add(self.operations, 1)?;
        let started = clock.now_micros();
        self.active = checked_add(self.active, 1)?;
        self.peak_active = self.peak_active.max(self.active);
        let result = operation();
        let finished = clock.now_micros();
        self.active = self
            .active
            .checked_sub(1)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        let elapsed = finished
            .checked_sub(started)
            .ok_or(DownloadError::ClockNotMonotonic)?;
        self.duration_micros = checked_add(self.duration_micros, elapsed)?;
        result
    }
}

/// Cumulative byte rates sampled at a durable Chunk boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThroughputSample {
    pub elapsed_micros: u64,
    pub network_bytes_per_second: u64,
    pub decoded_bytes_per_second: u64,
    pub written_bytes_per_second: u64,
    pub committed_bytes_per_second: u64,
}

/// Observable bounded-stage counters.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DownloadTelemetry {
    pub network_bytes: u64,
    pub decoded_bytes: u64,
    pub written_bytes: u64,
    pub committed_bytes: u64,
    pub duplicate_bytes: u64,
    pub retry_count: u64,
    pub network_peak_bytes: u64,
    pub decode_peak_bytes: u64,
    pub write_peak_bytes: u64,
    pub network: StageTelemetry,
    pub decode: StageTelemetry,
    pub write: StageTelemetry,
    pub checkpoint: StageTelemetry,
    pub throughput_samples: Vec<ThroughputSample>,
    pub staging_preflight: Option<StagingPreflight>,
    pub checkpoint_count: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
}

/// The result of a run, including all typed events emitted during that run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadResult {
    pub task: DownloadTask,
    pub outcome: DownloadOutcome,
    pub telemetry: DownloadTelemetry,
}

/// One-shot boundaries in preparation and the first durable chunk commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DownloadMilestone {
    /// The durable progress established by validating staged chunks, before any new fetch starts.
    ResumeScanCompleted(TaskProgress),
    FirstNetworkReceived,
    FirstWriteCompleted,
    FirstCheckpointCompleted,
}

/// A terminal outcome that is not an engine error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DownloadOutcome {
    Completed,
    Paused,
    Cancelled,
}

/// A task snapshot and its typed event history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadTask {
    pub id: TaskId,
    pub state: TaskState,
    pub progress: TaskProgress,
    pub events: Vec<TaskEvent>,
}

impl DownloadTask {
    /// Returns the task's event history.
    pub fn events(&self) -> &[TaskEvent] {
        &self.events
    }
}

/// A synchronous download engine over an injected storage provider.
pub struct DownloadEngine<S, C = SystemClock> {
    storage: S,
    config: DownloadConfig,
    retry_policy: TransientRetryPolicy,
    clock: C,
}

impl<S> DownloadEngine<S, SystemClock> {
    /// Creates an engine with independent network/decode/write budgets.
    pub fn new(storage: S, config: DownloadConfig) -> Self {
        Self {
            storage,
            config,
            retry_policy: TransientRetryPolicy::default(),
            clock: SystemClock::default(),
        }
    }
}

impl<S, C> DownloadEngine<S, C> {
    /// Creates an engine with an injected monotonic clock.
    pub fn with_clock(storage: S, config: DownloadConfig, clock: C) -> Self {
        Self {
            storage,
            config,
            retry_policy: TransientRetryPolicy::default(),
            clock,
        }
    }

    /// Replaces the transient chunk retry policy without changing the legacy config shape.
    pub fn with_retry_policy(mut self, retry_policy: TransientRetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }

    /// Returns the configured storage provider.
    pub fn storage(&self) -> &S {
        &self.storage
    }
}

impl<S: StorageProvider, T: Clock> DownloadEngine<S, T> {
    /// Runs a request synchronously until completion, pause, cancellation, or failure.
    pub fn run<C: ChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &mut C,
        control: &TaskControl,
    ) -> Result<DownloadResult, DownloadError> {
        self.run_with_progress(request, source, control, None)
    }

    /// Runs a request and hands each durably committed chunk to a caller-supplied progress sink.
    ///
    /// The engine already counts committed bytes for its own task vector, so a host that renders a determinate
    /// bar needs no second computation: the sink receives that same snapshot immediately after the chunk's
    /// checkpoint is appended, and a caller with no host to inform passes `None` and gets exactly the old
    /// behavior. The snapshot is a handful of counters by value - the payload never travels with it - and the
    /// sink is called at most once per committed chunk.
    pub fn run_with_progress<C: ChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &mut C,
        control: &TaskControl,
        progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
    ) -> Result<DownloadResult, DownloadError> {
        self.run_observed(request, source, control, progress, None)
    }

    /// Runs a serial request while reporting one-shot preparation and durability milestones.
    pub fn run_observed<C: ChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &mut C,
        control: &TaskControl,
        progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
        milestones: Option<&mut dyn FnMut(DownloadMilestone)>,
    ) -> Result<DownloadResult, DownloadError> {
        let order = request.plan.order().to_vec();
        let mut provider = match DirectProvider::new(source, control) {
            Ok(provider) => provider,
            Err(DownloadError::Paused) => {
                return control_result_before_admission(request, DownloadOutcome::Paused);
            }
            Err(error) => return Err(error),
        };
        self.run_with_provider(
            request,
            control,
            &order,
            &mut provider,
            progress,
            milestones,
        )
    }

    /// Runs a request in an explicit chunk order while keeping the same durability semantics.
    ///
    /// The order only changes which chunk is fetched next. Committed work is still recorded in the
    /// journal before it is reported, so a schedule can never commit more than an interrupted run
    /// had already durably written.
    pub fn run_with_schedule<C: ChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &mut C,
        control: &TaskControl,
        schedule: &DownloadSchedule,
    ) -> Result<DownloadResult, DownloadError> {
        schedule.validate_for(&request.plan)?;
        let order = schedule.order();
        let mut provider = match DirectProvider::new(source, control) {
            Ok(provider) => provider,
            Err(DownloadError::Paused) => {
                return control_result_before_admission(request, DownloadOutcome::Paused);
            }
            Err(error) => return Err(error),
        };
        self.run_with_provider(request, control, &order, &mut provider, None, None)
    }

    /// Runs a request with bounded concurrent prefetching in front of the serial commit path.
    ///
    /// At most `schedule.max_in_flight()` chunks are in flight and held in memory at once. The
    /// journal, cancellation, pause, verification, and publication behavior is identical to
    /// [`DownloadEngine::run_with_schedule`]; only the waiting for network payloads overlaps.
    pub fn run_concurrent<C: SharedChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &C,
        control: &TaskControl,
        schedule: &DownloadSchedule,
    ) -> Result<DownloadResult, DownloadError> {
        self.run_concurrent_with_progress(request, source, control, schedule, None)
    }

    /// Runs a request with bounded concurrent prefetching and reports each committed chunk to `progress`.
    ///
    /// The sink sees the commit path's own order, not the prefetch order: a chunk is reported only once its
    /// checkpoint is durable, so a host can never render more progress than the run could resume from.
    pub fn run_concurrent_with_progress<C: SharedChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &C,
        control: &TaskControl,
        schedule: &DownloadSchedule,
        progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
    ) -> Result<DownloadResult, DownloadError> {
        self.run_concurrent_observed(request, source, control, schedule, progress, None)
    }

    /// Runs a concurrent request while reporting one-shot preparation and durability milestones.
    pub fn run_concurrent_observed<C: SharedChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &C,
        control: &TaskControl,
        schedule: &DownloadSchedule,
        progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
        milestones: Option<&mut dyn FnMut(DownloadMilestone)>,
    ) -> Result<DownloadResult, DownloadError> {
        schedule.validate_for(&request.plan)?;
        let order = schedule.order();
        let budget = usize::try_from(schedule.max_in_flight()).unwrap_or(usize::MAX);
        let task_permit = match TaskPermit::acquire(control) {
            Ok(permit) => permit,
            Err(DownloadError::Paused) => {
                return control_result_before_admission(request, DownloadOutcome::Paused);
            }
            Err(error) => return Err(error),
        };
        // The workers have to outlive the loop that feeds them, so they are scoped to this call rather than
        // detached: the provider stops and joins them as it is dropped, and nothing is still fetching once the
        // result is returned.
        let workers = FetchWorkers::new();
        std::thread::scope(|scope| {
            let mut provider = SlidingWindowProvider::new(
                scope,
                &workers,
                source,
                control,
                request.plan.manifest(),
                budget,
                &task_permit,
            );
            self.run_with_provider(
                request,
                control,
                &order,
                &mut provider,
                progress,
                milestones,
            )
        })
    }

    fn run_with_provider<P: PayloadProvider>(
        &self,
        request: &DownloadRequest,
        control: &TaskControl,
        order: &[ChunkKey],
        provider: &mut P,
        mut progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
        mut milestones: Option<&mut dyn FnMut(DownloadMilestone)>,
    ) -> Result<DownloadResult, DownloadError> {
        let task_number = NEXT_TASK_ID
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                value.checked_add(1)
            })
            .map_err(|_| DownloadError::ArithmeticOverflow)?;
        let task_id = TaskId::new(task_number);
        let mut task = DownloadTask {
            id: task_id,
            state: TaskState::Queued,
            progress: TaskProgress::new(Some(request.plan.total_bytes())),
            events: vec![TaskEvent::TaskCreated { task_id }],
        };
        let mut telemetry = DownloadTelemetry {
            staging_preflight: Some(
                self.storage
                    .preflight_staging(request.plan.required_staging_bytes())?,
            ),
            ..DownloadTelemetry::default()
        };
        phase(&mut task, TaskState::Resolving);
        task.events.push(TaskEvent::ManifestResolved {
            manifest_id: request.plan.manifest.manifest_id,
        });

        let (mut journal, replay) = match CheckpointJournal::open(
            &request.checkpoint_path,
            request.plan.manifest.app_id,
            request.plan.manifest.depot_id,
            request.plan.manifest.manifest_id,
        ) {
            Ok(opened) => opened,
            // A journal that names another manifest is not damage, it is a different download: nothing in it
            // may be replayed, so the run starts over on a fresh file instead of refusing. The run path used to
            // return the error and leave the file in place, which made every later attempt fail identically.
            //
            // Damage is deliberately *not* in this arm: a journal that fails its own checksum or holds an
            // oversized record still stops the run with its typed error, and a host that would rather start
            // over calls `reconcile`, which discards and reports it. Silent re-downloads are the wrong answer
            // to a read error.
            Err(StorageError::CheckpointIdentityMismatch) => {
                CheckpointJournal::remove(&request.checkpoint_path)?;
                CheckpointJournal::open(
                    &request.checkpoint_path,
                    request.plan.manifest.app_id,
                    request.plan.manifest.depot_id,
                    request.plan.manifest.manifest_id,
                )?
            }
            Err(error) => return Err(DownloadError::Storage(error)),
        };
        if replay.recovered_torn_tail() {
            task.events.push(TaskEvent::CheckpointRecovered {
                discarded_tail_bytes: replay.discarded_tail_bytes,
            });
        }
        // A resumed journal can hold a record for every chunk of the plan, so membership is a set: scanning the
        // plan order once per record made the resume path quadratic in exactly the case the journal exists for.
        let planned: BTreeSet<ChunkKey> = order.iter().copied().collect();
        let mut durable = BTreeMap::new();
        for record in replay.records {
            let key = ChunkKey {
                file_index: record.identity.file_index,
                chunk_index: record.identity.chunk_index,
            };
            if planned.contains(&key) {
                durable.insert(key, record);
            }
        }

        let mut sinks: Vec<Option<S::Sink>> = (0..request.plan.manifest.files.len())
            .map(|_| None)
            .collect();
        let mut published = vec![false; request.plan.manifest.files.len()];
        for (file_index, file) in request.plan.manifest.files.iter().enumerate() {
            // A manifest entry for a directory is not content: it has no chunks and is never published, and
            // the directory itself is created by publishing the files under it. Opening it as a sink or a
            // source is what made a run over an existing destination fail with `storage path is unsafe`, and
            // staging one is what left a zero-byte `.part` behind for every directory in the manifest.
            if file.is_directory() {
                continue;
            }
            let file_index =
                u32::try_from(file_index).map_err(|_| DownloadError::ArithmeticOverflow)?;
            let staging = request.staging_for(file_index)?;
            let destination = request.destination_for(file)?;
            if self.storage.staging_exists(&staging)? {
                sinks[file_index as usize] = Some(self.storage.open_staging(&staging, file.size)?);
            } else {
                match self.storage.open_source(&destination) {
                    Ok(mut existing) => {
                        if verify_file_source(
                            &mut existing,
                            file,
                            request.expected_file_hashes.get(&file.path),
                            &self.config.budgets,
                        )? {
                            published[file_index as usize] = true;
                            add_progress(&mut task.progress.committed_bytes, file.size)?;
                            add_progress(&mut task.progress.decoded_bytes, file.size)?;
                            add_progress(&mut task.progress.cache_bytes, file.size)?;
                            add_progress(&mut telemetry.committed_bytes, file.size)?;
                            telemetry.cache_hits = checked_add(telemetry.cache_hits, 1)?;
                        } else {
                            telemetry.cache_misses = checked_add(telemetry.cache_misses, 1)?;
                            sinks[file_index as usize] =
                                Some(self.storage.open_staging(&staging, file.size)?);
                        }
                    }
                    Err(StorageError::Io(error))
                        if error.kind() == std::io::ErrorKind::NotFound =>
                    {
                        telemetry.cache_misses = checked_add(telemetry.cache_misses, 1)?;
                        sinks[file_index as usize] =
                            Some(self.storage.open_staging(&staging, file.size)?);
                    }
                    Err(error) => return Err(DownloadError::Storage(error)),
                }
            }
        }

        // Resolve chunk validity once, so a prefetching provider can be told exactly which keys the
        // run still needs and a resumed chunk is not read twice.
        let mut valid: BTreeMap<ChunkKey, bool> = BTreeMap::new();
        let mut pending: Vec<ChunkKey> = Vec::new();
        for key in order {
            if published[key.file_index as usize] {
                continue;
            }
            let chunk = &request.plan.manifest.files[key.file_index as usize].chunks
                [key.chunk_index as usize];
            let is_valid = checkpoint_is_valid(
                durable.get(key),
                request,
                *key,
                chunk,
                &self.config.budgets,
                sinks[key.file_index as usize]
                    .as_mut()
                    .ok_or(DownloadError::PlanInvalid("missing staging sink"))?,
            )?;
            if is_valid {
                // A validated journal record is already durable progress for this run. Account for the whole
                // resume baseline during the scan, before the provider is allowed to fetch anything; it is
                // cache reuse, not a new chunk or network traffic, so no `ChunkProgress` callback is emitted.
                add_progress(&mut task.progress.committed_bytes, chunk.uncompressed_size)?;
                add_progress(&mut task.progress.decoded_bytes, chunk.uncompressed_size)?;
                add_progress(&mut task.progress.cache_bytes, chunk.uncompressed_size)?;
                add_progress(&mut telemetry.committed_bytes, chunk.uncompressed_size)?;
                telemetry.cache_hits = checked_add(telemetry.cache_hits, 1)?;
            } else {
                pending.push(*key);
            }
            valid.insert(*key, is_valid);
        }
        if let Some(observer) = milestones.as_mut() {
            observer(DownloadMilestone::ResumeScanCompleted(task.progress));
        }
        // Planning a concurrent provider can start its first fetch immediately, so it must happen only after
        // the observer has made the validated durable baseline visible to the public task snapshot.
        provider.plan_pending(&pending);

        phase(&mut task, TaskState::Downloading);
        if task.progress.committed_bytes != 0 {
            task.events.push(TaskEvent::CheckpointCommitted {
                committed_bytes: task.progress.committed_bytes,
            });
            task.events.push(TaskEvent::Resumed);
        }
        let throughput_started = self.clock.now_micros();
        let throughput_committed_base = telemetry.committed_bytes;

        let all_keys: Vec<ChunkKey> = pending.clone();
        let mut written: std::collections::HashSet<ChunkKey> = std::collections::HashSet::new();
        let mut next = 0usize;
        while written.len() < all_keys.len() {
            if control.is_cancelled() {
                return Ok(finish_control(task, telemetry, DownloadOutcome::Cancelled));
            }
            if control.is_paused() {
                return Ok(finish_control(task, telemetry, DownloadOutcome::Paused));
            }
            provider.log_stats_public();
            let acquire_started = Instant::now();
            let (chosen_key, fetched) =
                if let Some((ready_key, ready_result)) = provider.try_take_any() {
                    (ready_key, ready_result)
                } else {
                    while next < all_keys.len() && written.contains(&all_keys[next]) {
                        next += 1;
                    }
                    if next < all_keys.len() {
                        let candidate = all_keys[next];
                        next += 1;
                        let candidate_chunk = &request.plan.manifest.files
                            [candidate.file_index as usize]
                            .chunks[candidate.chunk_index as usize];
                        (
                            candidate,
                            telemetry.network.observe(&self.clock, || {
                                provider.fetch(candidate, candidate_chunk)
                            }),
                        )
                    } else {
                        match provider.take_any_blocking() {
                            Some((ready_key, ready_result)) => (ready_key, ready_result),
                            None => break,
                        }
                    }
                };
            let acquire_us = acquire_started.elapsed().as_micros() as u64;
            let key = &chosen_key;
            let chunk = &request.plan.manifest.files[key.file_index as usize].chunks
                [key.chunk_index as usize];
            let mut attempt = 1_u32;
            let mut outcome = fetched;
            let fetched = loop {
                match outcome {
                    Ok(result) => {
                        if acquire_us > 1_000_000 {
                            fetch_log(&format!(
                                "slow_acquire us={} host={}",
                                acquire_us,
                                result.cdn_host.as_deref().unwrap_or("-")
                            ));
                        }
                        break result;
                    }
                    Err(error)
                        if attempt < self.retry_policy.attempts()
                            && error.retry_disposition() == RetryDisposition::Retry =>
                    {
                        attempt += 1;
                        telemetry.retry_count = checked_add(telemetry.retry_count, 1)?;
                        let delay_ms = transient_backoff_ms(self.retry_policy, chunk, attempt);
                        task.events
                            .push(TaskEvent::RetryScheduled { attempt, delay_ms });
                        match wait_for_retry(control, delay_ms) {
                            Ok(()) => {}
                            Err(DownloadError::Cancelled) => {
                                return Ok(finish_control(
                                    task,
                                    telemetry,
                                    DownloadOutcome::Cancelled,
                                ));
                            }
                            Err(DownloadError::Paused) => {
                                return Ok(finish_control(
                                    task,
                                    telemetry,
                                    DownloadOutcome::Paused,
                                ));
                            }
                            Err(error) => return Err(error),
                        }
                        provider.defer_ready_except(*key);
                        outcome = telemetry
                            .network
                            .observe(&self.clock, || provider.fetch(*key, chunk));
                    }
                    Err(DownloadError::Cancelled) if control.is_paused() => {
                        return Ok(finish_control(task, telemetry, DownloadOutcome::Paused));
                    }
                    Err(error) => return Err(error),
                }
            };
            if written.contains(key) {
                continue;
            }
            ensure_budget(
                "network",
                chunk.compressed_size,
                self.config.budgets.max_network_buffer_bytes,
            )?;
            ensure_budget(
                "decode",
                chunk.uncompressed_size,
                self.config.budgets.max_decode_buffer_bytes,
            )?;
            ensure_budget(
                "write",
                chunk.uncompressed_size,
                self.config.budgets.max_write_buffer_bytes,
            )?;
            let payload = fetched.payload;
            let network_length =
                u64::try_from(payload.len()).map_err(|_| DownloadError::ArithmeticOverflow)?;
            let total_network_length = checked_add(network_length, fetched.duplicate_bytes)?;
            telemetry.network_peak_bytes = telemetry.network_peak_bytes.max(network_length);
            ensure_budget(
                "network",
                network_length,
                self.config.budgets.max_network_buffer_bytes,
            )?;
            telemetry.retry_count = checked_add(telemetry.retry_count, fetched.retry_count)?;
            telemetry.duplicate_bytes =
                checked_add(telemetry.duplicate_bytes, fetched.duplicate_bytes)?;
            task.progress.duplicate_bytes =
                checked_add(task.progress.duplicate_bytes, fetched.duplicate_bytes)?;
            add_progress(&mut telemetry.network_bytes, total_network_length)?;
            add_progress(&mut task.progress.network_bytes, total_network_length)?;
            let decoded = if fetched.pre_decoded {
                payload
            } else {
                telemetry.decode.observe(&self.clock, || {
                    decode_chunk_auto(
                        &payload,
                        chunk,
                        request.decode_key.as_ref(),
                        self.config.decode_limits,
                    )
                    .map_err(DownloadError::from)
                })?
            };
            let decoded_length =
                u64::try_from(decoded.len()).map_err(|_| DownloadError::ArithmeticOverflow)?;
            telemetry.decode_peak_bytes = telemetry.decode_peak_bytes.max(decoded_length);
            ensure_budget(
                "decode",
                decoded_length,
                self.config.budgets.max_decode_buffer_bytes,
            )?;
            telemetry.write_peak_bytes = telemetry.write_peak_bytes.max(decoded_length);
            ensure_budget(
                "write",
                decoded_length,
                self.config.budgets.max_write_buffer_bytes,
            )?;
            let sink = sinks[key.file_index as usize]
                .as_mut()
                .ok_or(DownloadError::PlanInvalid("missing staging sink"))?;
            telemetry.write.observe(&self.clock, || {
                let write_started = Instant::now();
                sink.write_at(chunk.offset, &decoded)?;
                let sync_started = Instant::now();
                sink.sync()?;
                commit_log(&format!(
                    "chunk file={} off={} write_us={} sync_us={}",
                    key.file_index,
                    chunk.offset,
                    write_started.elapsed().as_micros(),
                    sync_started.elapsed().as_micros()
                ));
                Ok(())
            })?;
            if telemetry.written_bytes == 0 {
                if let Some(observer) = milestones.as_mut() {
                    observer(DownloadMilestone::FirstWriteCompleted);
                }
            }
            add_progress(&mut telemetry.decoded_bytes, decoded_length)?;
            add_progress(&mut task.progress.decoded_bytes, decoded_length)?;
            add_progress(&mut telemetry.written_bytes, decoded_length)?;
            add_progress(&mut task.progress.written_bytes, decoded_length)?;
            let record = CheckpointRecord {
                identity: checkpoint_identity(&request.plan.manifest, *key, chunk),
                committed_bytes: chunk.uncompressed_size,
            };
            telemetry.checkpoint.observe(&self.clock, || {
                journal.append(record)?;
                Ok(())
            })?;
            if telemetry.checkpoint_count == 0 {
                if let Some(observer) = milestones.as_mut() {
                    observer(DownloadMilestone::FirstCheckpointCompleted);
                }
            }
            durable.insert(*key, record);
            add_progress(&mut telemetry.committed_bytes, decoded_length)?;
            add_progress(&mut task.progress.committed_bytes, decoded_length)?;
            telemetry.checkpoint_count = checked_add(telemetry.checkpoint_count, 1)?;
            telemetry.throughput_samples.push(throughput_sample(
                throughput_started,
                self.clock.now_micros(),
                throughput_committed_base,
                &telemetry,
            )?);
            task.events.push(TaskEvent::ChunkProgress {
                chunk_id: chunk.id,
                progress: task.progress,
            });
            task.events.push(TaskEvent::CheckpointCommitted {
                committed_bytes: task.progress.committed_bytes,
            });
            // The relay a host actually polls: the engine's own event vector stays internal, and this is the
            // same durable count the journal just accepted. It runs after the append, so a host can never
            // render more progress than an interrupted run could resume from.
            if let Some(sink) = progress.as_mut() {
                sink(chunk.id, task.progress);
            }
            written.insert(*key);
        }

        phase(&mut task, TaskState::Verifying);
        for (file_index, file) in request.plan.manifest.files.iter().enumerate() {
            if published[file_index] || file.is_directory() {
                continue;
            }
            let sink = sinks[file_index]
                .as_mut()
                .ok_or(DownloadError::PlanInvalid("missing staging sink"))?;
            verify_file_sink(
                sink,
                file,
                request.expected_file_hashes.get(&file.path),
                &self.config.budgets,
            )?;
        }

        if control.is_cancelled() {
            return Ok(finish_control(task, telemetry, DownloadOutcome::Cancelled));
        }
        if control.is_paused() {
            return Ok(finish_control(task, telemetry, DownloadOutcome::Paused));
        }
        drop(sinks);
        phase(&mut task, TaskState::Committing);
        // A manifest states one entry per directory as well as one per file, and a directory entry is not
        // published: the path it names is a directory the content entries below it already created, so
        // publishing it would meet that directory and refuse the whole run. The reference filters the same
        // entries for the same reason, and the count the run reports counts content only.
        let content_files: Vec<(usize, &ManifestFile)> = request
            .plan
            .manifest
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| !file.is_directory())
            .collect();
        let total_files = u32::try_from(content_files.len()).unwrap_or(u32::MAX);
        let already_committed = u32::try_from(
            published
                .iter()
                .enumerate()
                .filter(|(index, done)| {
                    **done && !request.plan.manifest.files[*index].is_directory()
                })
                .count(),
        )
        .unwrap_or(u32::MAX);
        let mut published_now = 0_u32;
        for (file_index, file) in content_files {
            if published[file_index] {
                continue;
            }
            let file_index =
                u32::try_from(file_index).map_err(|_| DownloadError::ArithmeticOverflow)?;
            let result = self.storage.publish(
                &request.staging_for(file_index)?,
                &request.destination_for(file)?,
            );
            if let Err(cause) = result {
                let committed = already_committed.saturating_add(published_now);
                if committed == 0 {
                    // Nothing reached a destination, so this is an ordinary storage failure.
                    return Err(DownloadError::Storage(cause));
                }
                return Err(DownloadError::PartialCommit {
                    published_files: committed,
                    total_files,
                    file_index,
                    cause: Box::new(cause),
                });
            }
            published_now = published_now.saturating_add(1);
        }
        drop(journal);
        CheckpointJournal::remove(&request.checkpoint_path)?;
        phase(&mut task, TaskState::Completed);
        task.events.push(TaskEvent::Completed);
        Ok(DownloadResult {
            task,
            outcome: DownloadOutcome::Completed,
            telemetry,
        })
    }

    /// Removes this request's resumable staging files and journal.
    pub fn cleanup(&self, request: &DownloadRequest) -> Result<(), DownloadError> {
        for (index, _) in request.plan.manifest.files.iter().enumerate() {
            let index = u32::try_from(index).map_err(|_| DownloadError::ArithmeticOverflow)?;
            self.storage.remove(&request.staging_for(index)?)?;
        }
        CheckpointJournal::remove(&request.checkpoint_path)?;
        Ok(())
    }

    /// Removes old files from SDK-private staging without touching published destinations.
    pub fn cleanup_abandoned(
        &self,
        policy: StagingCleanupPolicy,
    ) -> Result<StagingCleanupReport, DownloadError> {
        self.storage.cleanup_staging(policy).map_err(Into::into)
    }

    /// Runs a download while keeping a durable task record for restart reconciliation.
    ///
    /// The record is written before any chunk work starts and removed once the download completes.
    /// Paused, cancelled, or failed downloads keep their record, because they are exactly the work a
    /// restart must be able to find. Resuming still requires the caller's own plan, since the SDK
    /// deliberately does not persist Steam manifests.
    pub fn run_registered<Q: ChunkSource>(
        &self,
        request: &DownloadRequest,
        source: &mut Q,
        control: &TaskControl,
        registry: &mut TaskRegistry,
    ) -> Result<DownloadResult, DownloadError> {
        let record = task_record_for(request)?;
        registry
            .register(record.clone())
            .map_err(DownloadError::Registry)?;
        let result = self.run(request, source, control);
        if let Ok(value) = &result {
            if value.outcome == DownloadOutcome::Completed {
                registry
                    .remove(record.manifest_id, &record.destination)
                    .map_err(DownloadError::Registry)?;
            }
        }
        result
    }

    /// Reconciles one planned download against the durable state left by a previous process.
    ///
    /// Staging exists to be resumed, so it must be judged by whether a valid checkpoint journal
    /// still covers it rather than by age alone:
    ///
    /// - a valid journal plus staged files is resumable and is retained;
    /// - a valid journal with nothing staged is stale and is removed so the next run starts clean;
    /// - staging with no valid journal (a deleted task, a replaced manifest, or a corrupted
    ///   journal) is an orphan and is removed.
    ///
    /// Published destination files are never touched.
    pub fn reconcile(
        &self,
        request: &DownloadRequest,
    ) -> Result<ReconciliationReport, DownloadError> {
        let mut report = ReconciliationReport::default();
        let mut staging = Vec::new();
        for (index, _) in request.plan.manifest.files.iter().enumerate() {
            let index = u32::try_from(index).map_err(|_| DownloadError::ArithmeticOverflow)?;
            let path = request.staging_for(index)?;
            if self.storage.staging_exists(&path)? {
                staging.push(path);
            }
        }

        let journal = if request.checkpoint_path.exists() {
            match CheckpointJournal::open(
                &request.checkpoint_path,
                request.plan.manifest.app_id,
                request.plan.manifest.depot_id,
                request.plan.manifest.manifest_id,
            ) {
                Ok((_, replay)) => Some(replay),
                Err(error) if journal_is_unusable(&error) => {
                    CheckpointJournal::remove(&request.checkpoint_path)?;
                    report.discarded_journal = true;
                    None
                }
                Err(error) => return Err(DownloadError::Storage(error)),
            }
        } else {
            None
        };

        match journal {
            Some(replay) if !staging.is_empty() => {
                report.resumable_files = u32::try_from(staging.len()).unwrap_or(u32::MAX);
                report.resumable_chunks = u32::try_from(replay.records.len()).unwrap_or(u32::MAX);
            }
            Some(_) => {
                CheckpointJournal::remove(&request.checkpoint_path)?;
                report.discarded_journal = true;
            }
            None => {
                for path in staging {
                    self.storage.remove(&path)?;
                    report.discarded_staging_files =
                        report.discarded_staging_files.saturating_add(1);
                }
            }
        }
        Ok(report)
    }
}

/// Builds the durable task record for one request.
fn task_record_for(request: &DownloadRequest) -> Result<DownloadTaskRecord, DownloadError> {
    let checkpoint_file = request
        .checkpoint_path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or(DownloadError::PlanInvalid(
            "checkpoint path has no file name",
        ))?;
    let manifest = &request.plan.manifest;
    DownloadTaskRecord::new(
        manifest.app_id,
        manifest.depot_id,
        manifest.manifest_id,
        &request.destination,
        checkpoint_file,
    )
    .map_err(DownloadError::Registry)
}

/// Returns whether a journal error means the journal can no longer be trusted.
fn journal_is_unusable(error: &StorageError) -> bool {
    matches!(
        error,
        StorageError::InvalidCheckpoint(_)
            | StorageError::CheckpointIdentityMismatch
            | StorageError::RecordTooLarge(_)
    )
}

/// What a restart reconciliation found for one planned download.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReconciliationReport {
    /// Staging files retained because a valid checkpoint journal still covers them.
    pub resumable_files: u32,
    /// Durable chunk records the retained journal replays.
    pub resumable_chunks: u32,
    /// Orphan staging files removed because no valid journal covers them.
    pub discarded_staging_files: u32,
    /// Whether the checkpoint journal itself was removed as stale or unusable.
    pub discarded_journal: bool,
}

impl ReconciliationReport {
    /// Returns whether the download can be resumed without re-downloading committed chunks.
    pub const fn is_resumable(&self) -> bool {
        self.resumable_files != 0
    }

    /// Returns whether reconciliation changed any durable state.
    pub const fn changed_state(&self) -> bool {
        self.discarded_staging_files != 0 || self.discarded_journal
    }
}

fn throughput_sample(
    started: u64,
    finished: u64,
    committed_base: u64,
    telemetry: &DownloadTelemetry,
) -> Result<ThroughputSample, DownloadError> {
    let elapsed_micros = finished
        .checked_sub(started)
        .ok_or(DownloadError::ClockNotMonotonic)?;
    let committed_bytes = telemetry
        .committed_bytes
        .checked_sub(committed_base)
        .ok_or(DownloadError::ArithmeticOverflow)?;
    Ok(ThroughputSample {
        elapsed_micros,
        network_bytes_per_second: byte_rate(telemetry.network_bytes, elapsed_micros)?,
        decoded_bytes_per_second: byte_rate(telemetry.decoded_bytes, elapsed_micros)?,
        written_bytes_per_second: byte_rate(telemetry.written_bytes, elapsed_micros)?,
        committed_bytes_per_second: byte_rate(committed_bytes, elapsed_micros)?,
    })
}

fn byte_rate(bytes: u64, elapsed_micros: u64) -> Result<u64, DownloadError> {
    if elapsed_micros == 0 {
        return Ok(0);
    }
    let rate = u128::from(bytes)
        .checked_mul(1_000_000)
        .ok_or(DownloadError::ArithmeticOverflow)?
        / u128::from(elapsed_micros);
    u64::try_from(rate).map_err(|_| DownloadError::ArithmeticOverflow)
}

fn checkpoint_identity(
    manifest: &DepotManifest,
    key: ChunkKey,
    chunk: &ManifestChunk,
) -> CheckpointIdentity {
    CheckpointIdentity {
        app_id: manifest.app_id,
        depot_id: manifest.depot_id,
        manifest_id: manifest.manifest_id,
        file_index: key.file_index,
        chunk_index: key.chunk_index,
        chunk_id: chunk.id,
        offset: chunk.offset,
        compressed_size: chunk.compressed_size,
        uncompressed_size: chunk.uncompressed_size,
        checksum: chunk.checksum,
    }
}

/// Supplies encoded payloads to the download loop.
///
/// The loop asks for a payload only after it has decided the chunk is not already durable, and it
/// first reports the exact list of keys the run still needs, so an implementation can prefetch them.
trait PayloadProvider {
    /// Reports the keys this run still needs, in execution order.
    fn plan_pending(&mut self, _pending: &[ChunkKey]) {}

    /// Fetches one payload.
    fn fetch(&mut self, key: ChunkKey, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError>;

    /// Samples the dispatch bookkeeping; a no-op for providers without one.
    fn log_stats_public(&mut self) {}

    /// Pops one already-completed chunk in completion order, without waiting.
    fn try_take_any(&mut self) -> Option<(ChunkKey, Result<ChunkFetch, DownloadError>)> {
        None
    }

    /// Releases leases for ready results while retaining them for ordered consumption.
    fn defer_ready_except(&mut self, _key: ChunkKey) {}

    /// Waits for any completed chunk, or `None` when no worker can produce one.
    fn take_any_blocking(&mut self) -> Option<(ChunkKey, Result<ChunkFetch, DownloadError>)> {
        None
    }
}

/// Fetches each chunk exactly when the loop asks for it.
struct DirectProvider<'a, C> {
    source: &'a mut C,
    control: &'a TaskControl,
    // Rust drops fields in declaration order: the payload lease must release its fetch accounting before
    // TaskPermit unregisters the task and asserts that no fetches remain.
    held_lease: Option<DecodedLease>,
    task_permit: TaskPermit,
}

impl<'a, C> DirectProvider<'a, C> {
    fn new(source: &'a mut C, control: &'a TaskControl) -> Result<Self, DownloadError> {
        Ok(Self {
            source,
            control,
            held_lease: None,
            task_permit: TaskPermit::register()?,
        })
    }
}

impl<C: ChunkSource> PayloadProvider for DirectProvider<'_, C> {
    fn plan_pending(&mut self, _pending: &[ChunkKey]) {
        self.task_permit.ready();
    }

    fn fetch(
        &mut self,
        _key: ChunkKey,
        chunk: &ManifestChunk,
    ) -> Result<ChunkFetch, DownloadError> {
        self.held_lease = None;
        let lease = self
            .task_permit
            .acquire_fetch(
                chunk.compressed_size,
                chunk.uncompressed_size,
                self.control,
                true,
            )?
            .ok_or(DownloadError::Cancelled)?;
        let fetched = self.source.fetch_with_telemetry(chunk);
        self.held_lease = Some(lease.into_decoded());
        fetched
    }
}

/// Work the resident fetch workers pull from, and the results they publish back.
///
/// One queue and one result map are shared by every worker: the queue decides *when* a chunk is fetched (in
/// plan order), the map decides only *which* result the loop may consume next. Keeping those apart is what
/// lets a chunk that finished early wait in the map instead of blocking the ones behind it.
struct FetchWork {
    key: ChunkKey,
    lease: EncodedLease,
}

struct GovernedFetch {
    result: Result<ChunkFetch, DownloadError>,
    lease: Option<EncodedLease>,
}

struct FetchWorkers {
    queue: Mutex<VecDeque<FetchWork>>,
    results: Mutex<BTreeMap<ChunkKey, GovernedFetch>>,
    completed: Mutex<VecDeque<ChunkKey>>,
    signal: Condvar,
    stopping: AtomicBool,
    live: AtomicUsize,
}

impl FetchWorkers {
    fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            results: Mutex::new(BTreeMap::new()),
            completed: Mutex::new(VecDeque::new()),
            signal: Condvar::new(),
            stopping: AtomicBool::new(false),
            live: AtomicUsize::new(0),
        }
    }

    /// Adds one key to the fetched-in-plan-order queue. The caller has already counted it in the window.
    fn push(&self, work: FetchWork) {
        match self.queue.lock() {
            Ok(mut queue) => queue.push_back(work),
            Err(poisoned) => poisoned.into_inner().push_back(work),
        }
        self.signal.notify_all();
    }

    /// Takes the next key, or `None` once the provider has stopped handing out work.
    ///
    /// A worker blocks here rather than exiting when the window is briefly empty, which is what makes the pool
    /// resident for the whole run. The queue is drained before the stop flag is read, so work that was already
    /// dispatched still completes; a lock poisoned by a panicking sibling is recovered from, because the queue
    /// itself is still consistent and losing the run over a diagnostic is worse than carrying on.
    fn next_work(&self) -> Option<FetchWork> {
        let mut queue = match self.queue.lock() {
            Ok(queue) => queue,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if let Some(key) = queue.pop_front() {
                return Some(key);
            }
            if self.stopping.load(Ordering::Acquire) {
                return None;
            }
            queue = match self.signal.wait(queue) {
                Ok(queue) => queue,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    /// Publishes one fetched chunk for the consuming loop.
    fn publish(&self, key: ChunkKey, result: GovernedFetch) {
        match self.results.lock() {
            Ok(mut results) => {
                results.insert(key, result);
            }
            Err(poisoned) => {
                poisoned.into_inner().insert(key, result);
            }
        }
        match self.completed.lock() {
            Ok(mut completed) => completed.push_back(key),
            Err(poisoned) => poisoned.into_inner().push_back(key),
        }
        self.signal.notify_all();
    }

    /// Stops handing out work and drops what has not been started, so a cancelled or paused run does not keep
    /// fetching chunks nobody will ever read.
    fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        match self.queue.lock() {
            Ok(mut queue) => queue.clear(),
            Err(poisoned) => poisoned.into_inner().clear(),
        }
        self.signal.notify_all();
    }
}

/// Counts a worker out on every exit path, including a panic, and wakes a provider that is waiting on a result
/// no living worker can produce.
struct WorkerExit<'a> {
    workers: &'a FetchWorkers,
}

impl Drop for WorkerExit<'_> {
    fn drop(&mut self) {
        self.workers.live.fetch_sub(1, Ordering::AcqRel);
        self.workers.signal.notify_all();
    }
}

/// Prefetches a bounded window of pending chunks on resident fetch workers and serves them in plan order.
///
/// The window bounds memory: at most `budget` fetched but unconsumed chunks are held, so the ceiling stays the
/// budget times the chunk size. Workers live for the whole run, the loop waits only for the chunk it asked for,
/// every consumed key immediately opens a position for the next pending eligible key, and fetching continues
/// ahead in plan order while the consumer decodes and commits serially.
///
/// A worker that is already fetching is never interrupted: cancellation stops new work from being dispatched and
/// stops workers from taking anything further, which keeps commit semantics unchanged.
struct SlidingWindowProvider<'scope, 'env, C: SharedChunkSource> {
    scope: &'scope Scope<'scope, 'env>,
    workers: &'env FetchWorkers,
    source: &'env C,
    control: &'env TaskControl,
    manifest: &'env DepotManifest,
    budget: usize,
    last_stat: Instant,
    adapt_count: u64,
    adapt_started: Instant,
    adapt_last_rate: f64,
    task_permit: &'env TaskPermit,
    pending: Vec<ChunkKey>,
    dispatched: usize,
    outstanding: BTreeSet<ChunkKey>,
    held_lease: Option<DecodedLease>,
    handles: Vec<ScopedJoinHandle<'scope, ()>>,
    deferred: BTreeMap<ChunkKey, Result<ChunkFetch, DownloadError>>,
}

impl<'scope, 'env, C: SharedChunkSource> SlidingWindowProvider<'scope, 'env, C> {
    fn new(
        scope: &'scope Scope<'scope, 'env>,
        workers: &'env FetchWorkers,
        source: &'env C,
        control: &'env TaskControl,
        manifest: &'env DepotManifest,
        budget: usize,
        task_permit: &'env TaskPermit,
    ) -> Self {
        start_sampler();
        Self {
            scope,
            workers,
            source,
            control,
            manifest,
            budget: budget.clamp(8, 20),
            last_stat: Instant::now(),
            adapt_count: 0,
            adapt_started: Instant::now(),
            adapt_last_rate: 0.0,
            task_permit,
            pending: Vec::new(),
            dispatched: 0,
            outstanding: BTreeSet::new(),
            held_lease: None,
            handles: Vec::new(),
            deferred: BTreeMap::new(),
        }
    }

    /// Emits one line per second with the dispatch bookkeeping, so a stalled floor can be attributed.
    fn log_stats(&mut self) {
        if self.last_stat.elapsed() < Duration::from_millis(100) {
            return;
        }
        self.last_stat = Instant::now();
        let ready = match self.workers.results.lock() {
            Ok(results) => results.len(),
            Err(poisoned) => poisoned.into_inner().len(),
        };
        let live = self.workers.live.load(Ordering::Acquire);
        stat_log(&format!(
            "outstanding={} ready={} pending={} dispatched={} live={} budget={}",
            self.outstanding.len(),
            ready,
            self.pending.len(),
            self.dispatched,
            live,
            self.budget
        ));
    }

    /// Adds a connection only while the completion rate keeps improving, Steam-style.
    fn adapt_budget(&mut self) {
        self.adapt_count += 1;
        if self.adapt_count % 32 != 0 {
            return;
        }
        let secs = self.adapt_started.elapsed().as_secs_f64();
        if secs < 0.5 {
            return;
        }
        let rate = 32.0 / secs;
        if self.adapt_last_rate > 0.0 {
            if rate > self.adapt_last_rate * 1.10 && self.budget < 20 {
                self.budget += 1;
            } else if rate < self.adapt_last_rate * 0.90 && self.budget > 8 {
                self.budget -= 1;
            }
        }
        self.adapt_last_rate = rate;
        self.adapt_started = Instant::now();
    }

    fn chunk(&self, key: ChunkKey) -> Result<&ManifestChunk, DownloadError> {
        self.manifest
            .files
            .get(key.file_index as usize)
            .and_then(|file| file.chunks.get(key.chunk_index as usize))
            .ok_or(DownloadError::PlanInvalid(
                "schedule key is not in the plan",
            ))
    }

    /// Starts one worker, which stays alive until the provider is dropped.
    ///
    /// The first key is handed to this thread rather than queued. A worker that starts first would otherwise
    /// drain the shared queue and run a whole window by itself whenever the source answers quickly, which is
    /// exactly the serial behavior the window exists to avoid; a key per thread up to the budget keeps the
    /// window spread across workers without ever creating more threads than the budget allows.
    fn spawn_worker(&mut self, first: FetchWork) {
        let workers = self.workers;
        let source = self.source;
        let manifest = self.manifest;
        self.workers.live.fetch_add(1, Ordering::AcqRel);
        self.handles.push(self.scope.spawn(move || {
            let _exit = WorkerExit { workers };
            let mut handed = Some(first);
            while let Some(work) = handed.take().or_else(|| workers.next_work()) {
                let FetchWork { key, lease } = work;
                // Lookup and fetch both run inside the guard: a panic has to become *this* chunk's error
                // result, because the loop is waiting on that key and no other worker will produce it.
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    match manifest
                        .files
                        .get(key.file_index as usize)
                        .and_then(|file| file.chunks.get(key.chunk_index as usize))
                    {
                        Some(chunk) => source.fetch_with_telemetry(chunk),
                        None => Err(DownloadError::PlanInvalid(
                            "schedule key is not in the plan",
                        )),
                    }
                }))
                .unwrap_or_else(|_| Err(DownloadError::Source("chunk worker panicked".to_owned())));
                workers.publish(
                    key,
                    GovernedFetch {
                        result: outcome,
                        lease: Some(lease),
                    },
                );
            }
        }));
    }

    /// Fills the window from the pending list in plan order, adding workers only to cover the window.
    fn dispatch(&mut self) {
        while self.dispatch_one() {}
    }

    /// Dispatches at most one pending key, returning whether it did.
    fn dispatch_one(&mut self) -> bool {
        if self.outstanding.len() >= self.budget || self.dispatched >= self.pending.len() {
            return false;
        }
        if self.control.is_cancelled() || self.control.is_paused() {
            return false;
        }
        {
            let key = self.pending[self.dispatched];
            let chunk = match self.chunk(key) {
                Ok(chunk) => chunk,
                Err(error) => {
                    self.workers
                        .results
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(
                            key,
                            GovernedFetch {
                                result: Err(error),
                                lease: None,
                            },
                        );
                    self.dispatched += 1;
                    self.outstanding.insert(key);
                    OUTSTANDING.fetch_add(1, Ordering::Relaxed);
                    return true;
                }
            };
            let wait = self.outstanding.is_empty();
            let lease = match self.task_permit.acquire_fetch(
                chunk.compressed_size,
                chunk.uncompressed_size,
                self.control,
                wait,
            ) {
                Ok(Some(lease)) => lease,
                Ok(None) | Err(DownloadError::Cancelled) => return false,
                Err(error) => {
                    self.workers.publish(
                        key,
                        GovernedFetch {
                            result: Err(error),
                            lease: None,
                        },
                    );
                    self.dispatched += 1;
                    self.outstanding.insert(key);
                    OUTSTANDING.fetch_add(1, Ordering::Relaxed);
                    return true;
                }
            };
            let work = FetchWork { key, lease };
            if self.handles.len() < self.budget {
                self.spawn_worker(work);
            } else {
                self.workers.push(work);
            }
            self.dispatched += 1;
            self.outstanding.insert(key);
            OUTSTANDING.fetch_add(1, Ordering::Relaxed);
            true
        }
    }

    /// Waits for one dispatched key's result, leaving every other chunk in flight alone.
    ///
    /// The keys are dispatched in plan order and consumed in plan order, so waiting for the key the loop asked
    /// for never waits for a chunk behind it.
    fn take(&mut self, key: ChunkKey) -> Option<Result<ChunkFetch, DownloadError>> {
        if !self.outstanding.remove(&key) {
            return None;
        }
        OUTSTANDING.fetch_sub(1, Ordering::Relaxed);
        let mut results = match self.workers.results.lock() {
            Ok(results) => results,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if let Some(mut result) = results.remove(&key) {
                self.held_lease = result.lease.take().map(EncodedLease::into_decoded);
                return Some(result.result);
            }
            if self.workers.live.load(Ordering::Acquire) == 0 {
                // No worker can produce it any more, so the caller falls back to fetching it directly rather
                // than waiting for a result that will never arrive.
                return None;
            }
            results = match self.workers.signal.wait(results) {
                Ok(results) => results,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    /// Fetches one key alone, for work that was not prefetched.
    fn fetch_single(&mut self, key: ChunkKey) -> Result<ChunkFetch, DownloadError> {
        // A worker can disappear after a key was dispatched (for example after a panic). Its synchronous
        // fallback is still governed, so it cannot bypass aggregate fetch or byte capacity.
        let chunk = self.chunk(key)?;
        let lease = self
            .task_permit
            .acquire_fetch(
                chunk.compressed_size,
                chunk.uncompressed_size,
                self.control,
                true,
            )?
            .ok_or(DownloadError::Cancelled)?;
        let fetched = self.source.fetch_with_telemetry(chunk);
        self.held_lease = Some(lease.into_decoded());
        fetched
    }
}

/// Joining every worker as the provider is dropped is what keeps a fetch from outliving the loop that asked for
/// it: the window is cleared, the workers are told to stop taking new keys, and the ones already fetching are
/// waited for before the run returns.
impl<C: SharedChunkSource> Drop for SlidingWindowProvider<'_, '_, C> {
    fn drop(&mut self) {
        self.workers.stop();
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
        // Results the ordered consumer never reached still own their encoded leases. Release them before the
        // borrowed task permit unregisters and checks that this task has no governed fetches left.
        self.workers
            .results
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

impl<C: SharedChunkSource> PayloadProvider for SlidingWindowProvider<'_, '_, C> {
    fn log_stats_public(&mut self) {
        self.log_stats();
    }

    fn try_take_any(&mut self) -> Option<(ChunkKey, Result<ChunkFetch, DownloadError>)> {
        let mut completed = match self.workers.completed.lock() {
            Ok(completed) => completed,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            let key = completed.pop_front()?;
            let mut results = match self.workers.results.lock() {
                Ok(results) => results,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(mut result) = results.remove(&key) {
                self.outstanding.remove(&key);
                OUTSTANDING.fetch_sub(1, Ordering::Relaxed);
                self.held_lease = result.lease.take().map(EncodedLease::into_decoded);
                return Some((key, result.result));
            }
        }
    }

    fn defer_ready_except(&mut self, retry_key: ChunkKey) {
        let mut results = self
            .workers
            .results
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ready: Vec<ChunkKey> = results
            .keys()
            .copied()
            .filter(|key| *key != retry_key)
            .collect();
        for key in ready {
            if let Some(mut result) = results.remove(&key) {
                drop(result.lease.take());
                self.outstanding.remove(&key);
                OUTSTANDING.fetch_sub(1, Ordering::Relaxed);
                self.deferred.insert(key, result.result);
            }
        }
    }

    fn take_any_blocking(&mut self) -> Option<(ChunkKey, Result<ChunkFetch, DownloadError>)> {
        let mut completed = match self.workers.completed.lock() {
            Ok(completed) => completed,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if let Some(key) = completed.pop_front() {
                let mut results = match self.workers.results.lock() {
                    Ok(results) => results,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if let Some(mut result) = results.remove(&key) {
                    self.outstanding.remove(&key);
                    OUTSTANDING.fetch_sub(1, Ordering::Relaxed);
                    self.held_lease = result.lease.take().map(EncodedLease::into_decoded);
                    return Some((key, result.result));
                }
                continue;
            }
            if self.workers.live.load(Ordering::Acquire) == 0 {
                return None;
            }
            completed = match self.workers.signal.wait(completed) {
                Ok(completed) => completed,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    fn plan_pending(&mut self, pending: &[ChunkKey]) {
        self.task_permit.ready();
        self.pending = pending.to_vec();
        self.dispatched = 0;
        self.outstanding.clear();
    }

    fn fetch(
        &mut self,
        key: ChunkKey,
        _chunk: &ManifestChunk,
    ) -> Result<ChunkFetch, DownloadError> {
        self.log_stats();
        self.adapt_budget();
        // The prior payload has left the provider and completed decode/write before the loop asks again.
        self.held_lease = None;
        if let Some(result) = self.deferred.remove(&key) {
            return result;
        }
        // The prior payload has left the provider, so its fetch/byte lease is now free. Refill immediately,
        // before waiting for the next ordered key, so a slow key cannot drain the active window behind it.
        self.dispatch();
        let result = if let Some(result) = self.deferred.remove(&key) {
            result
        } else if let Some(result) = self.take(key) {
            result
        } else {
            if self.control.is_cancelled() || self.control.is_paused() {
                return Err(DownloadError::Cancelled);
            }
            self.fetch_single(key)
        };
        // `take` opened a logical window position. Use any capacity still available after accepting this
        // payload to queue the next pending eligible key while decode/write/commit proceeds serially.
        self.dispatch();
        result
    }
}

fn checkpoint_is_valid<S: RandomAccessSink>(
    record: Option<&CheckpointRecord>,
    request: &DownloadRequest,
    key: ChunkKey,
    chunk: &ManifestChunk,
    budgets: &StageBudgets,
    sink: &mut S,
) -> Result<bool, DownloadError> {
    let Some(record) = record else {
        return Ok(false);
    };
    if record.identity != checkpoint_identity(&request.plan.manifest, key, chunk)
        || record.committed_bytes != chunk.uncompressed_size
    {
        return Ok(false);
    }
    ensure_budget(
        "decode",
        chunk.uncompressed_size,
        budgets.max_decode_buffer_bytes,
    )?;
    let length =
        usize::try_from(chunk.uncompressed_size).map_err(|_| DownloadError::ArithmeticOverflow)?;
    let mut bytes = vec![0_u8; length];
    read_exact_sink(sink, chunk.offset, &mut bytes)?;
    if sc_depot::adler32_checksum(&bytes) != chunk.checksum {
        return Ok(false);
    }
    Ok(true)
}

fn verify_file_source(
    source: &mut impl RandomAccessSource,
    file: &ManifestFile,
    expected_hash: Option<&[u8; 20]>,
    budgets: &StageBudgets,
) -> Result<bool, DownloadError> {
    if source.len()? != file.size {
        return Ok(false);
    }
    let mut hasher = Sha1::new();
    let mut chunks: Vec<&ManifestChunk> = file.chunks.iter().collect();
    chunks.sort_by_key(|chunk| chunk.offset);
    for chunk in chunks {
        ensure_budget(
            "decode",
            chunk.uncompressed_size,
            budgets.max_decode_buffer_bytes,
        )?;
        let length = usize::try_from(chunk.uncompressed_size)
            .map_err(|_| DownloadError::ArithmeticOverflow)?;
        let mut bytes = vec![0_u8; length];
        read_exact_source(source, chunk.offset, &mut bytes)?;
        if sc_depot::adler32_checksum(&bytes) != chunk.checksum {
            return Ok(false);
        }
        hasher.update(&bytes);
    }
    let actual: [u8; 20] = hasher.finalize().into();
    if let Some(expected) = expected_hash {
        if expected != &actual {
            return Ok(false);
        }
    }
    Ok(true)
}

fn verify_file_sink<S: RandomAccessSink>(
    sink: &mut S,
    file: &ManifestFile,
    expected_hash: Option<&[u8; 20]>,
    budgets: &StageBudgets,
) -> Result<(), DownloadError> {
    if sink.len()? != file.size {
        return Err(DownloadError::LengthMismatch {
            path: file.path.clone(),
            expected: file.size,
            actual: sink.len()?,
        });
    }
    let mut hasher = Sha1::new();
    let mut chunks: Vec<&ManifestChunk> = file.chunks.iter().collect();
    chunks.sort_by_key(|chunk| chunk.offset);
    for chunk in chunks {
        ensure_budget(
            "decode",
            chunk.uncompressed_size,
            budgets.max_decode_buffer_bytes,
        )?;
        let length = usize::try_from(chunk.uncompressed_size)
            .map_err(|_| DownloadError::ArithmeticOverflow)?;
        let mut bytes = vec![0_u8; length];
        read_exact_sink(sink, chunk.offset, &mut bytes)?;
        let actual_checksum = sc_depot::adler32_checksum(&bytes);
        if actual_checksum != chunk.checksum {
            return Err(DownloadError::ChecksumMismatch {
                chunk_id: chunk.id,
                expected: chunk.checksum,
                actual: actual_checksum,
            });
        }
        hasher.update(&bytes);
    }
    let actual: [u8; 20] = hasher.finalize().into();
    if let Some(expected) = expected_hash {
        if expected != &actual {
            return Err(DownloadError::HashMismatch {
                path: file.path.clone(),
                expected: *expected,
                actual,
            });
        }
    }
    Ok(())
}

fn read_exact_sink<S: RandomAccessSink>(
    sink: &mut S,
    offset: u64,
    bytes: &mut [u8],
) -> Result<(), DownloadError> {
    let mut read = 0_usize;
    while read < bytes.len() {
        let read_offset = offset
            .checked_add(u64::try_from(read).map_err(|_| DownloadError::ArithmeticOverflow)?)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        let count = sink.read_at(read_offset, &mut bytes[read..])?;
        if count == 0 {
            return Err(DownloadError::LengthMismatch {
                path: RelativePath::new("staging").expect("literal path is safe"),
                expected: u64::try_from(bytes.len())
                    .map_err(|_| DownloadError::ArithmeticOverflow)?,
                actual: u64::try_from(read).map_err(|_| DownloadError::ArithmeticOverflow)?,
            });
        }
        read = read
            .checked_add(count)
            .ok_or(DownloadError::ArithmeticOverflow)?;
    }
    Ok(())
}

fn read_exact_source<S: RandomAccessSource>(
    source: &mut S,
    offset: u64,
    bytes: &mut [u8],
) -> Result<(), DownloadError> {
    let mut read = 0_usize;
    while read < bytes.len() {
        let read_offset = offset
            .checked_add(u64::try_from(read).map_err(|_| DownloadError::ArithmeticOverflow)?)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        let count = source.read_at(read_offset, &mut bytes[read..])?;
        if count == 0 {
            return Err(DownloadError::PlanInvalid("file is shorter than manifest"));
        }
        read = read
            .checked_add(count)
            .ok_or(DownloadError::ArithmeticOverflow)?;
    }
    Ok(())
}

fn ensure_budget(stage: &'static str, requested: u64, limit: u64) -> Result<(), DownloadError> {
    if requested > limit {
        return Err(DownloadError::BudgetExceeded {
            stage,
            requested,
            limit,
        });
    }
    Ok(())
}

fn phase(task: &mut DownloadTask, state: TaskState) {
    task.state = state;
    task.events.push(TaskEvent::PhaseChanged { state });
}

fn control_result_before_admission(
    request: &DownloadRequest,
    outcome: DownloadOutcome,
) -> Result<DownloadResult, DownloadError> {
    let task_number = NEXT_TASK_ID
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value.checked_add(1)
        })
        .map_err(|_| DownloadError::ArithmeticOverflow)?;
    let task_id = TaskId::new(task_number);
    let task = DownloadTask {
        id: task_id,
        state: TaskState::Queued,
        progress: TaskProgress::new(Some(request.plan.total_bytes())),
        events: vec![TaskEvent::TaskCreated { task_id }],
    };
    Ok(finish_control(task, DownloadTelemetry::default(), outcome))
}

fn finish_control(
    mut task: DownloadTask,
    telemetry: DownloadTelemetry,
    outcome: DownloadOutcome,
) -> DownloadResult {
    task.state = match outcome {
        DownloadOutcome::Paused => TaskState::Paused,
        DownloadOutcome::Cancelled => TaskState::Cancelled,
        DownloadOutcome::Completed => TaskState::Completed,
    };
    task.events
        .push(TaskEvent::PhaseChanged { state: task.state });
    match outcome {
        DownloadOutcome::Paused => task.events.push(TaskEvent::Paused),
        DownloadOutcome::Cancelled => task.events.push(TaskEvent::Cancelled),
        DownloadOutcome::Completed => task.events.push(TaskEvent::Completed),
    }
    DownloadResult {
        task,
        outcome,
        telemetry,
    }
}

fn add_progress(value: &mut u64, amount: u64) -> Result<(), DownloadError> {
    *value = value
        .checked_add(amount)
        .ok_or(DownloadError::ArithmeticOverflow)?;
    Ok(())
}

fn checked_add(left: u64, right: u64) -> Result<u64, DownloadError> {
    left.checked_add(right)
        .ok_or(DownloadError::ArithmeticOverflow)
}

/// Download-specific failures.  No variant carries payload bytes or credentials.
#[derive(Debug)]
pub enum DownloadError {
    Storage(StorageError),
    Decode(DepotError),
    Source(String),
    /// A CDN source already walked its complete candidate set and ended on a transient failure.
    ///
    /// The engine must not repeat that same set within this run, but the stable host-facing family remains
    /// retryable so a later run can try against changed network conditions.
    CandidateSetExhausted(String),
    /// Every candidate in one authorized window returned a candidate-scoped permanent refusal.
    ///
    /// A later bounded authorization window may still serve the content. If none remains, this preserves the
    /// service-refusal family rather than relabelling the final answer as a transient network failure.
    CandidateWindowRefused(String),
    /// The authenticated control plane could not obtain a usable live content-server directory.
    ContentDirectoryUnavailable,
    /// Every bounded CDN candidate/window failed while transporting the manifest.
    ManifestTransportUnavailable,
    /// The authenticated source belongs to an older session generation.
    SessionGenerationLost,
    /// Candidate traversal ended at transport connection establishment.
    TransportConnect,
    /// Candidate traversal ended during TLS establishment.
    TransportTls,
    /// Candidate traversal ended while receiving or validating the response body.
    TransportBody,
    /// The operation was cancelled: the caller asked to stop and a read stopped before its next step.
    ///
    /// A synchronous read cannot be interrupted inside one request, so cancellation is observed between steps;
    /// this variant is what carries that observation up from a source without being retried (a retry would
    /// ignore the caller's decision) and without being reported as a transport failure.
    Cancelled,
    /// Admission stopped because the caller requested a resumable pause before transfer began.
    Paused,
    /// A chunk source refused the request in a way another pass cannot change.
    ///
    /// The source itself is responsible for failover (a CDN fetch walks every candidate before it returns), so a
    /// caller's retry ceiling exists for transient transport failures only: a status, a malformed answer, an
    /// invalid range, or a refused authorization is the service's answer and must not be repeated once per outer
    /// attempt. Splitting this out of [`Self::Source`] is what lets a retry decision tell the two apart without
    /// parsing the reason string.
    SourcePermanent(String),
    /// Every CDN candidate rejected or exhausted its authorization.
    ///
    /// This remains distinct from other permanent source refusals so the async content owner can invalidate
    /// its prepared target and re-resolve authorization exactly once without parsing diagnostic text or asking
    /// a synchronous CDN callback to drive the async account session.
    AuthorizationExhausted,
    MissingChunk(ChunkId),
    PlanInvalid(&'static str),
    ArithmeticOverflow,
    ClockNotMonotonic,
    BudgetExceeded {
        stage: &'static str,
        requested: u64,
        limit: u64,
    },
    LengthMismatch {
        path: RelativePath,
        expected: u64,
        actual: u64,
    },
    ChecksumMismatch {
        chunk_id: ChunkId,
        expected: u32,
        actual: u32,
    },
    HashMismatch {
        path: RelativePath,
        expected: [u8; 20],
        actual: [u8; 20],
    },
    /// The durable task registry could not be read or updated.
    Registry(TaskRegistryError),
    /// Publishing stopped after at least one file was already committed to its destination.
    ///
    /// Each file publication is individually atomic, but the file set is not one transaction. The
    /// remaining files stay staged and checkpointed, and a retry reconciles by verifying the
    /// already-published destinations instead of downloading them again.
    PartialCommit {
        published_files: u32,
        total_files: u32,
        /// Position in the manifest of the file that could not be published.
        file_index: u32,
        cause: Box<StorageError>,
    },
}

impl fmt::Display for DownloadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => error.fmt(formatter),
            Self::Registry(error) => error.fmt(formatter),
            Self::PartialCommit {
                published_files,
                total_files,
                file_index,
                cause,
            } => write!(
                formatter,
                "download committed {published_files} of {total_files} files before publication stopped on \
                 manifest file {file_index}: {cause}"
            ),
            Self::Decode(error) => error.fmt(formatter),
            Self::Source(summary) => write!(formatter, "chunk source failed: {summary}"),
            Self::CandidateSetExhausted(summary) => {
                write!(formatter, "CDN candidate set exhausted: {summary}")
            }
            Self::CandidateWindowRefused(summary) => {
                write!(formatter, "CDN candidate window refused the request: {summary}")
            }
            Self::ContentDirectoryUnavailable => {
                formatter.write_str("Steam content-server directory is unavailable")
            }
            Self::ManifestTransportUnavailable => {
                formatter.write_str("Steam manifest transport is unavailable")
            }
            Self::SessionGenerationLost => formatter.write_str("CDN session generation changed"),
            Self::TransportConnect => formatter.write_str("CDN transport connect failed"),
            Self::TransportTls => formatter.write_str("CDN TLS transport failed"),
            Self::TransportBody => formatter.write_str("CDN response body transport failed"),
            Self::Cancelled => formatter.write_str("operation was cancelled"),
            Self::Paused => formatter.write_str("operation paused before transfer admission"),
            Self::MissingChunk(id) => write!(formatter, "chunk source has no payload for {id}"),
            Self::SourcePermanent(reason) => {
                write!(formatter, "chunk source refused the request: {reason}")
            }
            Self::AuthorizationExhausted => {
                formatter.write_str("chunk source authorization was exhausted")
            }
            Self::PlanInvalid(reason) => write!(formatter, "invalid download plan: {reason}"),
            Self::ArithmeticOverflow => formatter.write_str("download arithmetic overflowed"),
            Self::ClockNotMonotonic => formatter.write_str("download clock is not monotonic"),
            Self::BudgetExceeded {
                stage,
                requested,
                limit,
            } => {
                write!(
                    formatter,
                    "{stage} stage request {requested} exceeds budget {limit}"
                )
            }
            Self::LengthMismatch {
                path,
                expected,
                actual,
            } => {
                write!(
                    formatter,
                    "file {path} has length {actual}, expected {expected}"
                )
            }
            Self::ChecksumMismatch {
                chunk_id,
                expected,
                actual,
            } => {
                write!(
                    formatter,
                    "chunk {chunk_id} checksum {actual:#x}, expected {expected:#x}"
                )
            }
            Self::HashMismatch { path, .. } => write!(formatter, "file {path} hash does not match"),
        }
    }
}

impl std::error::Error for DownloadError {}

impl From<StorageError> for DownloadError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

impl From<DepotError> for DownloadError {
    fn from(error: DepotError) -> Self {
        Self::Decode(error)
    }
}

impl DownloadError {
    /// Returns the typed retry contract consumed by the engine.
    ///
    /// Source text remains diagnostic-only; retry policy never parses or matches it.
    pub const fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::Source(_)
            | Self::ContentDirectoryUnavailable
            | Self::ManifestTransportUnavailable
            | Self::MissingChunk(_)
            | Self::TransportConnect
            | Self::TransportTls
            | Self::TransportBody => RetryDisposition::Retry,
            Self::Cancelled | Self::Paused => RetryDisposition::Cancelled,
            _ => RetryDisposition::Permanent,
        }
    }

    /// Maps the failure to the stable shared error family.
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Storage(StorageError::CheckpointIdentityMismatch)
            | Self::Storage(StorageError::InvalidCheckpoint(_)) => ErrorCode::CheckpointInvalid,
            Self::Storage(StorageError::StorageFull { .. }) => ErrorCode::StorageFull,
            Self::Storage(_)
            | Self::LengthMismatch { .. }
            | Self::PartialCommit { .. }
            | Self::Registry(_) => ErrorCode::StorageUnavailable,
            Self::Decode(_) | Self::ChecksumMismatch { .. } | Self::HashMismatch { .. } => {
                ErrorCode::ContentCorrupted
            }
            Self::BudgetExceeded { .. } => ErrorCode::LimitExceeded,
            Self::PlanInvalid(_) | Self::ArithmeticOverflow | Self::ClockNotMonotonic => {
                ErrorCode::InvalidInput
            }
            // A source failure that can clear keeps the network family and its retry advice; a refusal that
            // repeats gets its own family, because telling a host to retry in a second what the service has
            // already refused is advice it can only follow forever.
            Self::SessionGenerationLost => ErrorCode::SessionGenerationLost,
            Self::ContentDirectoryUnavailable => ErrorCode::ContentDirectoryUnavailable,
            Self::ManifestTransportUnavailable => ErrorCode::ManifestTransportUnavailable,
            Self::Source(_)
            | Self::CandidateSetExhausted(_)
            | Self::MissingChunk(_)
            | Self::TransportConnect
            | Self::TransportTls
            | Self::TransportBody => ErrorCode::CdnUnavailable,
            Self::SourcePermanent(_)
            | Self::CandidateWindowRefused(_)
            | Self::AuthorizationExhausted => ErrorCode::CdnRefused,
            Self::Cancelled | Self::Paused => ErrorCode::Cancelled,
        }
    }

    /// Produces the shared sanitized error value.
    pub fn sdk_error(&self) -> SdkError {
        SdkError::new(self.code(), self.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_depot::adler32_checksum;
    use sc_storage::{AvailableSpace, FileSink, FileSource, FileStorage};
    use sc_types::{
        AppId, ChunkCompression, DepotId, ManifestId, RetryAdvice, DEPOT_FILE_FLAG_DIRECTORY,
    };
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEST_ROOT: AtomicUsize = AtomicUsize::new(0);
    // These tests deliberately stop several transfers inside the process-wide governor. Running two such
    // fixtures together can make each wait for capacity held by the other, which tests the harness rather than
    // the governor. Ordinary download tests remain parallel; only the blocking governor fixtures are serialized.
    static BLOCKING_GOVERNOR_TEST: Mutex<()> = Mutex::new(());

    fn blocking_governor_test_guard() -> std::sync::MutexGuard<'static, ()> {
        BLOCKING_GOVERNOR_TEST
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn root() -> PathBuf {
        let suffix = NEXT_TEST_ROOT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("sc-download-test-{}-{suffix}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    fn chunk(id: u8, offset: u64, data: &[u8]) -> ManifestChunk {
        ManifestChunk {
            id: ChunkId::from_bytes([id; 20]),
            offset,
            compressed_size: u64::try_from(data.len()).unwrap(),
            uncompressed_size: u64::try_from(data.len()).unwrap(),
            checksum: adler32_checksum(data),
            compression: ChunkCompression::Stored,
        }
    }

    fn fixture() -> (DepotManifest, InMemoryChunkSource) {
        let first = b"alpha";
        let second = b"bravo!";
        let third = b"charlie";
        let manifest = DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
            vec![
                ManifestFile {
                    path: RelativePath::new("one.txt").unwrap(),
                    size: 11,
                    flags: 0,
                    chunks: vec![chunk(1, 0, first), chunk(2, 5, second)],
                },
                ManifestFile {
                    path: RelativePath::new("nested/two.txt").unwrap(),
                    size: 7,
                    flags: 0,
                    chunks: vec![chunk(3, 0, third)],
                },
            ],
        );
        let mut source = InMemoryChunkSource::new();
        source.insert(ChunkId::from_bytes([1; 20]), first);
        source.insert(ChunkId::from_bytes([2; 20]), second);
        source.insert(ChunkId::from_bytes([3; 20]), third);
        (manifest, source)
    }

    #[test]
    fn a_file_whose_chunks_are_listed_out_of_offset_order_is_plannable() {
        // The listing order of a file's chunks is not part of the format: the decode preflight accepts a
        // rotation as long as the ranges cover the file exactly once, and a live manifest states one. The plan
        // has to accept it too and keep the listing order only as the fetch sequence - requiring offset order
        // here made a manifest the decode path had already accepted unplannable, which a device reading
        // reported as `invalid download plan: chunk layout is not contiguous`.
        let first = b"alpha";
        let second = b"bravo!";
        let manifest = DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
            vec![ManifestFile {
                path: RelativePath::new("one.txt").unwrap(),
                size: 11,
                flags: 0,
                chunks: vec![chunk(2, 5, second), chunk(1, 0, first)],
            }],
        );

        let plan = DownloadPlan::new(manifest).expect("a rotated chunk listing covers the file");

        assert_eq!(plan.total_bytes(), 11);
        assert_eq!(
            plan.order(),
            vec![
                ChunkKey {
                    file_index: 0,
                    chunk_index: 0,
                },
                ChunkKey {
                    file_index: 0,
                    chunk_index: 1,
                },
            ]
        );
    }

    #[test]
    fn a_file_hash_uses_logical_offsets_when_chunks_are_listed_out_of_order() {
        let root = root();
        let first = b"alpha";
        let second = b"bravo!";
        let manifest = DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
            vec![ManifestFile {
                path: RelativePath::new("one.txt").unwrap(),
                size: 11,
                flags: 0,
                chunks: vec![chunk(2, 5, second), chunk(1, 0, first)],
            }],
        );
        let plan = DownloadPlan::new(manifest).unwrap();
        let expected: [u8; 20] = Sha1::digest(b"alphabravo!").into();
        let request = DownloadRequest::new(plan, "output", root.join("checkpoint.journal"))
            .unwrap()
            .with_file_sha1("one.txt", expected)
            .unwrap();
        let mut source = InMemoryChunkSource::new();
        source.insert(ChunkId::from_bytes([1; 20]), first);
        source.insert(ChunkId::from_bytes([2; 20]), second);
        let engine =
            DownloadEngine::new(FileStorage::new(&root).unwrap(), DownloadConfig::default());

        engine
            .run(&request, &mut source, &TaskControl::default())
            .expect("the file hash is over file order, not manifest listing order");
        assert_eq!(
            fs::read(root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_manifest_directory_entry_is_not_published_as_a_file() {
        // A real manifest states one entry per directory beside one per file, with the directory flag set and
        // no content. The run creates those directories by publishing the files below them, so publishing the
        // entry itself meets a directory where it wants a file and stops the whole publication - which a device
        // reading reported as `storage path is unsafe` after 108 of 886 files.
        let root = root();
        let (manifest, mut source) = fixture();
        let mut files = manifest.files.clone();
        files.push(ManifestFile {
            path: RelativePath::new("nested").unwrap(),
            size: 0,
            flags: DEPOT_FILE_FLAG_DIRECTORY,
            chunks: Vec::new(),
        });
        let manifest =
            DepotManifest::new(AppId::new(1), DepotId::new(2), ManifestId::new(3), files);
        let request = request(&root, manifest);
        let storage = FileStorage::new(&root).unwrap();
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let result = engine
            .run(&request, &mut source, &TaskControl::default())
            .expect("a directory entry must not stop publication");

        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert_eq!(
            fs::read(root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );
        assert!(root.join("output/nested/two.txt").is_file());
        // The entry named a directory that the file below it already created, so the run leaves a directory.
        assert!(root.join("output/nested").is_dir());
        let _ = fs::remove_dir_all(root);
    }

    /// A destination that already holds the manifest's tree must be re-downloadable, not fatal.
    ///
    /// A run over a kept destination meets a directory entry as a path that exists and is not a file, and
    /// `open_source` refuses that, so the run stopped with `storage path is unsafe` before it published
    /// anything. The entry has no content, so it must be passed over like the publication loop does.
    #[test]
    fn a_directory_entry_does_not_fail_a_run_over_an_existing_destination() {
        let root = root();
        let (manifest, mut source) = fixture();
        let mut files = manifest.files.clone();
        files.push(ManifestFile {
            path: RelativePath::new("nested").unwrap(),
            size: 0,
            flags: DEPOT_FILE_FLAG_DIRECTORY,
            chunks: Vec::new(),
        });
        let manifest =
            DepotManifest::new(AppId::new(1), DepotId::new(2), ManifestId::new(3), files);
        let request = request(&root, manifest);
        let storage = FileStorage::new(&root).unwrap();
        let engine = DownloadEngine::new(storage, DownloadConfig::default());
        engine
            .run(&request, &mut source, &TaskControl::default())
            .expect("the first run must complete");
        assert!(root.join("output/nested").is_dir());

        // Drop the resume state but keep the destination: the second run has to re-verify what is there, and
        // the directory the manifest names already exists.
        CheckpointJournal::remove(&request.checkpoint_path).unwrap();
        fs::remove_dir_all(root.join(".sc-staging")).unwrap();
        let storage = FileStorage::new(&root).unwrap();
        let engine = DownloadEngine::new(storage, DownloadConfig::default());
        let second = engine
            .run(&request, &mut source, &TaskControl::default())
            .expect("a run over an existing destination must not fail");
        assert_eq!(second.outcome, DownloadOutcome::Completed);
        assert_eq!(
            fs::read(root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );

        // Nothing may be staged for a directory entry, so publication leaves its staging directory empty.
        let mut leftovers: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(entries) = fs::read_dir(root.join(".sc-staging/output")) {
            for entry in entries.flatten() {
                leftovers.push(entry.path());
            }
        }
        assert!(leftovers.is_empty(), "staging left {leftovers:?}");
        let _ = fs::remove_dir_all(root);
    }

    /// A journal left by another manifest must not brick this one.
    ///
    /// Every record is manifest-bound and replay refuses one that disagrees, so a file left by a different
    /// download of the same depot cannot be replayed - but refusing the run and leaving the file in place (what
    /// the run path used to do) made every later attempt fail identically. Reconciliation already discarded
    /// such a file; the run now does too, and the download completes on a fresh journal.
    #[test]
    fn a_journal_for_another_manifest_is_discarded_instead_of_failing_the_run() {
        let root = root();
        let (manifest, mut source) = fixture();
        let request = request(&root, manifest);
        // A file one earlier item of the same depot would have left: its records name another manifest.
        let (mut foreign, _) = CheckpointJournal::open(
            &request.checkpoint_path,
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(99),
        )
        .unwrap();
        foreign
            .append(CheckpointRecord {
                identity: CheckpointIdentity {
                    app_id: AppId::new(1),
                    depot_id: DepotId::new(2),
                    manifest_id: ManifestId::new(99),
                    file_index: 0,
                    chunk_index: 0,
                    chunk_id: ChunkId::from_bytes([9; 20]),
                    offset: 0,
                    compressed_size: 5,
                    uncompressed_size: 5,
                    checksum: 0,
                },
                committed_bytes: 5,
            })
            .unwrap();
        drop(foreign);
        assert!(request.checkpoint_path.exists());

        let engine =
            DownloadEngine::new(FileStorage::new(&root).unwrap(), DownloadConfig::default());
        let result = engine
            .run(&request, &mut source, &TaskControl::default())
            .expect("a foreign journal must not fail the download");

        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert_eq!(
            fs::read(root.join("output").join("one.txt")).unwrap(),
            b"alphabravo!"
        );
        let _ = fs::remove_dir_all(root);
    }

    fn request(root: &Path, manifest: DepotManifest) -> DownloadRequest {
        DownloadRequest::new(
            DownloadPlan::new(manifest).unwrap(),
            "output",
            root.join("checkpoint.journal"),
        )
        .unwrap()
    }

    #[test]
    fn a_cancelled_source_failure_is_the_cancelled_family() {
        // A cancelled read is the host's own decision, so it must not be reported as a transport or content
        // failure: the family is what a host uses to tell "I stopped this" from "the network did".
        assert_eq!(DownloadError::Cancelled.code(), ErrorCode::Cancelled);
    }

    #[test]
    fn exhausted_authorization_is_typed_without_exposing_material() {
        let error = DownloadError::AuthorizationExhausted;
        assert_eq!(error.code(), ErrorCode::CdnRefused);
        assert_eq!(
            error.to_string(),
            "chunk source authorization was exhausted"
        );
    }

    #[test]
    fn partial_publication_failure_is_typed_and_recoverable_without_redownload() {
        /// Fails the nth `publish` call so a multi-file commit stops mid-way.
        struct FailingPublishStorage {
            inner: FileStorage,
            fail_on: usize,
            calls: AtomicUsize,
        }

        impl StorageProvider for FailingPublishStorage {
            type Source = FileSource;
            type Sink = FileSink;

            fn available_staging_space(&self) -> Result<AvailableSpace, StorageError> {
                self.inner.available_staging_space()
            }

            fn open_source(&self, path: &RelativePath) -> Result<Self::Source, StorageError> {
                self.inner.open_source(path)
            }

            fn open_staging(
                &self,
                path: &RelativePath,
                length: u64,
            ) -> Result<Self::Sink, StorageError> {
                self.inner.open_staging(path, length)
            }

            fn staging_exists(&self, path: &RelativePath) -> Result<bool, StorageError> {
                self.inner.staging_exists(path)
            }

            fn publish(
                &self,
                staging: &RelativePath,
                destination: &RelativePath,
            ) -> Result<(), StorageError> {
                let call = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
                if call == self.fail_on {
                    return Err(StorageError::Io(std::io::Error::other(
                        "synthetic publish failure",
                    )));
                }
                self.inner.publish(staging, destination)
            }

            fn remove(&self, path: &RelativePath) -> Result<(), StorageError> {
                self.inner.remove(path)
            }

            fn cleanup_staging(
                &self,
                policy: StagingCleanupPolicy,
            ) -> Result<StagingCleanupReport, StorageError> {
                self.inner.cleanup_staging(policy)
            }
        }

        let root = root();
        let (manifest, mut source) = fixture();
        let request = request(&root, manifest);
        let control = TaskControl::default();
        let storage = FailingPublishStorage {
            inner: FileStorage::new(&root).unwrap(),
            fail_on: 2,
            calls: AtomicUsize::new(0),
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let error = engine.run(&request, &mut source, &control).unwrap_err();
        assert_eq!(error.code(), ErrorCode::StorageUnavailable);
        assert!(
            matches!(
                error,
                DownloadError::PartialCommit {
                    published_files: 1,
                    total_files: 2,
                    ..
                }
            ),
            "expected a typed partial commit, got {error:?}"
        );

        // The first file reached its destination; the second did not, and stays resumable.
        assert_eq!(
            fs::read(root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );
        assert!(!root.join("output/nested/two.txt").exists());
        assert!(request.checkpoint_path.exists());

        // A retry completes by verifying the published destination instead of downloading again.
        let resumed =
            DownloadEngine::new(FileStorage::new(&root).unwrap(), DownloadConfig::default())
                .run(&request, &mut source, &control)
                .unwrap();
        assert_eq!(resumed.outcome, DownloadOutcome::Completed);
        assert_eq!(
            fs::read(root.join("output/nested/two.txt")).unwrap(),
            b"charlie"
        );
        assert!(resumed.telemetry.cache_hits >= 1);
        assert_eq!(source.fetch_count(ChunkId::from_bytes([1; 20])), 1);
        assert_eq!(source.fetch_count(ChunkId::from_bytes([2; 20])), 1);
        assert_eq!(source.fetch_count(ChunkId::from_bytes([3; 20])), 1);
        let _ = fs::remove_dir_all(root);
    }

    /// A shared source that records which threads fetched what and how many fetches overlapped.
    struct ObservingSharedSource {
        payloads: BTreeMap<ChunkId, Vec<u8>>,
        threads: std::sync::Mutex<Vec<String>>,
        in_flight: AtomicUsize,
        peak_in_flight: AtomicUsize,
        control: Option<TaskControl>,
        cancel_after: usize,
        fetched: AtomicUsize,
    }

    impl ObservingSharedSource {
        fn new() -> Self {
            Self {
                payloads: BTreeMap::new(),
                threads: std::sync::Mutex::new(Vec::new()),
                in_flight: AtomicUsize::new(0),
                peak_in_flight: AtomicUsize::new(0),
                control: None,
                cancel_after: usize::MAX,
                fetched: AtomicUsize::new(0),
            }
        }

        fn insert(&mut self, id: ChunkId, payload: &[u8]) {
            self.payloads.insert(id, payload.to_vec());
        }

        fn distinct_threads(&self) -> usize {
            let threads = self.threads.lock().unwrap();
            threads
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        }

        fn peak(&self) -> usize {
            self.peak_in_flight.load(Ordering::Acquire)
        }
    }

    impl SharedChunkSource for ObservingSharedSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let current = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
            self.peak_in_flight.fetch_max(current, Ordering::AcqRel);
            // Give a concurrent worker the chance to overlap before this one finishes.
            for _ in 0..256 {
                std::hint::spin_loop();
            }
            self.threads
                .lock()
                .unwrap()
                .push(format!("{:?}", std::thread::current().id()));
            let count = self.fetched.fetch_add(1, Ordering::AcqRel) + 1;
            if let Some(control) = &self.control {
                if count >= self.cancel_after {
                    control.cancel();
                }
            }
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    fn shared_fixture_source() -> ObservingSharedSource {
        let mut source = ObservingSharedSource::new();
        source.insert(ChunkId::from_bytes([1; 20]), b"alpha");
        source.insert(ChunkId::from_bytes([2; 20]), b"bravo!");
        source.insert(ChunkId::from_bytes([3; 20]), b"charlie");
        source
    }

    struct FairGateSource {
        payloads: BTreeMap<ChunkId, Vec<u8>>,
        // current, peak, first-task starts, second-task starts, released
        state: Mutex<(usize, usize, usize, usize, bool)>,
        changed: Condvar,
    }

    impl FairGateSource {
        fn wait_for(&self, condition: impl Fn((usize, usize, usize, usize, bool)) -> bool) {
            let mut state = self.state.lock().unwrap();
            for _ in 0..100 {
                if condition(*state) {
                    return;
                }
                state = self
                    .changed
                    .wait_timeout(state, std::time::Duration::from_millis(50))
                    .unwrap()
                    .0;
            }
            panic!("timed out waiting for transfer state: {:?}", *state);
        }

        fn release(&self) {
            self.state.lock().unwrap().4 = true;
            self.changed.notify_all();
        }
    }

    impl SharedChunkSource for FairGateSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let second = chunk.id.as_bytes()[0] >= 100;
            let mut state = self.state.lock().unwrap();
            state.0 += 1;
            state.1 = state.1.max(state.0);
            if second {
                state.3 += 1;
            } else {
                state.2 += 1;
            }
            self.changed.notify_all();
            while !state.4 {
                state = self.changed.wait(state).unwrap();
            }
            state.0 -= 1;
            self.changed.notify_all();
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    fn many_chunk_request(root: &Path, base: u8) -> (DownloadRequest, BTreeMap<ChunkId, Vec<u8>>) {
        let mut chunks = Vec::new();
        let mut payloads = BTreeMap::new();
        for index in 0..8_u8 {
            let data = vec![base.wrapping_add(index); 4];
            let chunk = chunk(base.wrapping_add(index), u64::from(index) * 4, &data);
            payloads.insert(chunk.id, data);
            chunks.push(chunk);
        }
        let manifest = DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(u64::from(base)),
            vec![ManifestFile {
                path: RelativePath::new("many.bin").unwrap(),
                size: u64::try_from(chunks.len()).unwrap() * 4,
                flags: 0,
                chunks,
            }],
        );
        (request(root, manifest), payloads)
    }

    #[test]
    fn simultaneous_plans_share_hard_fetch_bounds_and_new_tasks_are_not_starved() {
        let _serial = blocking_governor_test_guard();
        let first_root = root();
        let second_root = root();
        let (first_request, mut payloads) = many_chunk_request(&first_root, 10);
        let (second_request, second_payloads) = many_chunk_request(&second_root, 100);
        payloads.extend(second_payloads);
        let source = Arc::new(FairGateSource {
            payloads,
            state: Mutex::new((0, 0, 0, 0, false)),
            changed: Condvar::new(),
        });
        let first_control = TaskControl::default();
        let second_control = TaskControl::default();
        let policy = SchedulePolicy {
            max_in_flight: MAX_CHUNK_CONCURRENCY,
            interleave: true,
        };
        let first_schedule = first_request.plan.schedule(policy).unwrap();
        let second_schedule = second_request.plan.schedule(policy).unwrap();

        let first_storage_root = first_root.clone();
        let second_storage_root = second_root.clone();
        std::thread::scope(|scope| {
            let first_source = Arc::clone(&source);
            let first = scope.spawn(move || {
                DownloadEngine::new(
                    FileStorage::new(&first_storage_root).unwrap(),
                    DownloadConfig::default(),
                )
                .run_concurrent(
                    &first_request,
                    first_source.as_ref(),
                    &first_control,
                    &first_schedule,
                )
            });
            source.wait_for(|state| state.2 == governor::MAX_FETCHES_PER_TASK);
            let second_source = Arc::clone(&source);
            let second = scope.spawn(move || {
                DownloadEngine::new(
                    FileStorage::new(&second_storage_root).unwrap(),
                    DownloadConfig::default(),
                )
                .run_concurrent(
                    &second_request,
                    second_source.as_ref(),
                    &second_control,
                    &second_schedule,
                )
            });
            source.wait_for(|state| state.3 >= 1);
            let observed = *source.state.lock().unwrap();
            assert!(observed.1 <= MAX_PROCESS_CHUNK_CONCURRENCY);
            assert_eq!(observed.2, governor::MAX_FETCHES_PER_TASK);
            assert!(
                observed.3 >= 1,
                "the second task never obtained its startup slot"
            );
            source.release();
            assert_eq!(
                first.join().unwrap().unwrap().outcome,
                DownloadOutcome::Completed
            );
            assert_eq!(
                second.join().unwrap().unwrap().outcome,
                DownloadOutcome::Completed
            );
        });
        let _ = fs::remove_dir_all(first_root);
        let _ = fs::remove_dir_all(second_root);
    }

    #[test]
    fn drained_fetch_window_does_not_restore_startup_priority() {
        let _serial = blocking_governor_test_guard();
        let first_control = TaskControl::default();
        let second_control = TaskControl::default();
        let first = TaskPermit::acquire(&first_control).unwrap();
        first.ready();
        drop(first.acquire_fetch(1, 1, &first_control, true).unwrap());

        let second = TaskPermit::acquire(&second_control).unwrap();
        second.ready();
        assert!(
            first
                .acquire_fetch(1, 1, &first_control, false)
                .unwrap()
                .is_none(),
            "a drained incumbent must yield to a task that has never started"
        );
        assert!(
            second
                .acquire_fetch(1, 1, &second_control, false)
                .unwrap()
                .is_some(),
            "the new task must receive its one startup permit"
        );
    }

    #[test]
    fn registered_serial_tasks_share_one_shot_startup_fairness() {
        let _serial = blocking_governor_test_guard();
        let first_control = TaskControl::default();
        let second_control = TaskControl::default();
        let first = TaskPermit::register().unwrap();
        first.ready();
        drop(first.acquire_fetch(1, 1, &first_control, true).unwrap());
        let second = TaskPermit::register().unwrap();
        second.ready();
        assert!(first
            .acquire_fetch(1, 1, &first_control, false)
            .unwrap()
            .is_none());
        assert!(second
            .acquire_fetch(1, 1, &second_control, false)
            .unwrap()
            .is_some());
    }

    #[test]
    fn the_last_global_fetch_slot_prefers_the_lower_byte_cost_task() {
        let _serial = blocking_governor_test_guard();
        let first_control = TaskControl::default();
        let second_control = TaskControl::default();
        let third_control = TaskControl::default();
        let first = TaskPermit::acquire(&first_control).unwrap();
        first.ready();
        let mut permits = vec![first
            .acquire_fetch(4_000_000, 0, &first_control, true)
            .unwrap()
            .unwrap()];
        let second = TaskPermit::acquire(&second_control).unwrap();
        second.ready();
        permits.push(
            second
                .acquire_fetch(1_000_000, 0, &second_control, true)
                .unwrap()
                .unwrap(),
        );
        let third = TaskPermit::acquire(&third_control).unwrap();
        third.ready();
        permits.push(
            third
                .acquire_fetch(1_000_000, 0, &third_control, true)
                .unwrap()
                .unwrap(),
        );

        for _ in 0..4 {
            permits.push(
                first
                    .acquire_fetch(4_000_000, 0, &first_control, true)
                    .unwrap()
                    .unwrap(),
            );
        }
        for _ in 0..2 {
            permits.push(
                second
                    .acquire_fetch(1_000_000, 0, &second_control, true)
                    .unwrap()
                    .unwrap(),
            );
            permits.push(
                third
                    .acquire_fetch(1_000_000, 0, &third_control, true)
                    .unwrap()
                    .unwrap(),
            );
        }
        assert_eq!(governor::snapshot().2, governor::MAX_ACTIVE_FETCHES - 1);
        assert!(
            first
                .acquire_fetch(1, 0, &first_control, false)
                .unwrap()
                .is_none(),
            "the heavily charged task must yield the final process slot"
        );
        permits.push(
            second
                .acquire_fetch(1, 0, &second_control, false)
                .unwrap()
                .unwrap(),
        );
        assert_eq!(governor::snapshot().2, governor::MAX_ACTIVE_FETCHES);
        drop(permits);
    }

    fn declared_size_request(
        root: &Path,
        base: u8,
        chunk_count: u8,
        compressed: u64,
        decoded: u64,
    ) -> (DownloadRequest, BTreeMap<ChunkId, Vec<u8>>) {
        let mut chunks = Vec::new();
        let mut payloads = BTreeMap::new();
        for index in 0..chunk_count {
            let id = base.wrapping_add(index);
            chunks.push(ManifestChunk {
                id: ChunkId::from_bytes([id; 20]),
                offset: u64::from(index) * decoded,
                compressed_size: compressed,
                uncompressed_size: decoded,
                checksum: 0,
                compression: ChunkCompression::Stored,
            });
            payloads.insert(ChunkId::from_bytes([id; 20]), vec![id]);
        }
        let manifest = DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(u64::from(base)),
            vec![ManifestFile {
                path: RelativePath::new("sized.bin").unwrap(),
                size: u64::from(chunk_count) * decoded,
                flags: 0,
                chunks,
            }],
        );
        (request(root, manifest), payloads)
    }

    #[test]
    fn estimated_byte_high_water_is_hard_and_oversized_chunks_are_exclusive() {
        let _serial = blocking_governor_test_guard();
        let normal_root = root();
        let six_mib = 6 * 1024 * 1024;
        let (normal_request, payloads) =
            declared_size_request(&normal_root, 120, 8, six_mib, six_mib);
        let normal_source = Arc::new(FairGateSource {
            payloads,
            state: Mutex::new((0, 0, 0, 0, false)),
            changed: Condvar::new(),
        });
        let normal_control = TaskControl::default();
        let normal_schedule = normal_request
            .plan
            .schedule(SchedulePolicy {
                max_in_flight: MAX_CHUNK_CONCURRENCY,
                interleave: true,
            })
            .unwrap();
        let normal_storage_root = normal_root.clone();
        std::thread::scope(|scope| {
            let source = Arc::clone(&normal_source);
            let run = scope.spawn(move || {
                DownloadEngine::new(
                    FileStorage::new(&normal_storage_root).unwrap(),
                    DownloadConfig::default(),
                )
                .run_concurrent(
                    &normal_request,
                    source.as_ref(),
                    &normal_control,
                    &normal_schedule,
                )
            });
            normal_source.wait_for(|state| state.0 == 5);
            let (_, _, fetches, bytes) = governor::snapshot();
            assert_eq!(fetches, 5);
            assert_eq!(bytes, 60 * 1024 * 1024);
            assert!(bytes <= MAX_PROCESS_IN_FLIGHT_ESTIMATED_BYTES);
            normal_source.release();
            assert!(run.join().unwrap().is_err());
        });
        let _ = fs::remove_dir_all(normal_root);

        let roots = [root(), root()];
        let forty_mib = 40 * 1024 * 1024;
        let (first_request, mut payloads) =
            declared_size_request(&roots[0], 160, 1, forty_mib, forty_mib);
        let (second_request, second_payloads) =
            declared_size_request(&roots[1], 180, 1, forty_mib, forty_mib);
        payloads.extend(second_payloads);
        let source = Arc::new(FairGateSource {
            payloads,
            state: Mutex::new((0, 0, 0, 0, false)),
            changed: Condvar::new(),
        });
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for (index, request) in [first_request, second_request].into_iter().enumerate() {
                let source = Arc::clone(&source);
                let root = roots[index].clone();
                handles.push(scope.spawn(move || {
                    let schedule = request.plan.schedule(SchedulePolicy::default()).unwrap();
                    DownloadEngine::new(FileStorage::new(root).unwrap(), DownloadConfig::default())
                        .run_concurrent(
                            &request,
                            source.as_ref(),
                            &TaskControl::default(),
                            &schedule,
                        )
                }));
            }
            source.wait_for(|state| state.0 == 1);
            let (_, _, fetches, bytes) = governor::snapshot();
            assert_eq!(fetches, 1);
            assert_eq!(bytes, 80 * 1024 * 1024);
            source.release();
            for handle in handles {
                assert!(handle.join().unwrap().is_err());
            }
            assert_eq!(source.state.lock().unwrap().1, 1);
        });
        for root in roots {
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn eight_tasks_are_admitted_while_the_ninth_waits() {
        let _serial = blocking_governor_test_guard();
        assert_eq!(MAX_PROCESS_ACTIVE_TASKS, 8);
        let active_control = TaskControl::default();
        let mut permits: Vec<_> = (0..8)
            .map(|_| TaskPermit::acquire(&active_control).unwrap())
            .collect();
        assert_eq!(
            governor::snapshot().0,
            8,
            "the eighth task must be admitted"
        );

        std::thread::scope(|scope| {
            let waiting_control = TaskControl::default();
            let ninth = scope.spawn(move || TaskPermit::acquire(&waiting_control).unwrap());
            for _ in 0..10_000 {
                if governor::snapshot().1 == 1 {
                    break;
                }
                std::thread::yield_now();
            }
            assert_eq!(
                governor::snapshot(),
                (8, 1, 0, 0),
                "the ninth task must wait without consuming fetch or byte capacity"
            );
            drop(permits.pop());
            permits.push(ninth.join().unwrap());
            assert_eq!(governor::snapshot().0, 8);
            assert_eq!(governor::snapshot().1, 0);
        });
    }

    #[test]
    fn pause_while_waiting_for_task_admission_stays_resumable() {
        let _serial = blocking_governor_test_guard();
        let active_control = TaskControl::default();
        let permits: Vec<_> = (0..MAX_PROCESS_ACTIVE_TASKS)
            .map(|_| TaskPermit::acquire(&active_control).unwrap())
            .collect();
        let paused = TaskControl::default();
        paused.pause();
        assert!(matches!(
            TaskPermit::acquire(&paused),
            Err(DownloadError::Paused)
        ));
        drop(permits);
        paused.resume();
        assert!(TaskPermit::acquire(&paused).is_ok());
    }

    #[test]
    fn cancellation_while_waiting_for_task_admission_does_not_leak_the_slot() {
        let _serial = blocking_governor_test_guard();
        let mut requests = Vec::new();
        let mut roots = Vec::new();
        let mut payloads = BTreeMap::new();
        let task_count = MAX_PROCESS_ACTIVE_TASKS + 1;
        for index in 0..task_count {
            let base = u8::try_from((index + 1) * 20).unwrap();
            let root = root();
            let data = vec![base; 4];
            let manifest = DepotManifest::new(
                AppId::new(1),
                DepotId::new(2),
                ManifestId::new(u64::from(base)),
                vec![ManifestFile {
                    path: RelativePath::new("one.bin").unwrap(),
                    size: 4,
                    flags: 0,
                    chunks: vec![chunk(base, 0, &data)],
                }],
            );
            payloads.insert(ChunkId::from_bytes([base; 20]), data);
            requests.push(request(&root, manifest));
            roots.push(root);
        }
        let source = Arc::new(FairGateSource {
            payloads,
            state: Mutex::new((0, 0, 0, 0, false)),
            changed: Condvar::new(),
        });
        let controls: Vec<_> = (0..task_count).map(|_| TaskControl::default()).collect();
        let schedules: Vec<_> = requests
            .iter()
            .map(|request| request.plan.schedule(SchedulePolicy::default()).unwrap())
            .collect();

        std::thread::scope(|scope| {
            let mut active = Vec::new();
            for index in 0..MAX_PROCESS_ACTIVE_TASKS {
                let source = Arc::clone(&source);
                let root = roots[index].clone();
                let request = requests[index].clone();
                let control = controls[index].clone();
                let schedule = schedules[index].clone();
                active.push(scope.spawn(move || {
                    DownloadEngine::new(FileStorage::new(root).unwrap(), DownloadConfig::default())
                        .run_concurrent(&request, source.as_ref(), &control, &schedule)
                }));
            }
            source.wait_for(|state| state.0 == MAX_PROCESS_ACTIVE_TASKS);
            let waiting_index = MAX_PROCESS_ACTIVE_TASKS;
            let waiting_source = Arc::clone(&source);
            let waiting_root = roots[waiting_index].clone();
            let waiting_request = requests[waiting_index].clone();
            let waiting_control = controls[waiting_index].clone();
            let waiting_schedule = schedules[waiting_index].clone();
            let waiting = scope.spawn(move || {
                DownloadEngine::new(
                    FileStorage::new(waiting_root).unwrap(),
                    DownloadConfig::default(),
                )
                .run_concurrent(
                    &waiting_request,
                    waiting_source.as_ref(),
                    &waiting_control,
                    &waiting_schedule,
                )
            });
            for _ in 0..10_000 {
                if governor::snapshot().1 == 1 {
                    break;
                }
                std::thread::yield_now();
            }
            assert_eq!(governor::snapshot().1, 1);
            controls[waiting_index].cancel();
            assert!(matches!(
                waiting.join().unwrap(),
                Err(DownloadError::Cancelled)
            ));
            assert_eq!(governor::snapshot().1, 0);
            source.release();
            for handle in active {
                assert_eq!(
                    handle.join().unwrap().unwrap().outcome,
                    DownloadOutcome::Completed
                );
            }
        });
        for root in roots {
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn concurrent_execution_prefetches_within_budget_and_publishes_identical_bytes() {
        let _serial = blocking_governor_test_guard();
        let serial_root = root();
        let (manifest, mut serial_source) = fixture();
        let serial_request = request(&serial_root, manifest.clone());
        let serial = DownloadEngine::new(
            FileStorage::new(&serial_root).unwrap(),
            DownloadConfig::default(),
        )
        .run(&serial_request, &mut serial_source, &TaskControl::default())
        .unwrap();
        assert_eq!(serial.outcome, DownloadOutcome::Completed);

        let concurrent_root = root();
        let concurrent_request = request(&concurrent_root, manifest);
        let schedule = concurrent_request
            .plan
            .schedule(SchedulePolicy {
                max_in_flight: 2,
                interleave: true,
            })
            .unwrap();
        let source = shared_fixture_source();
        let result = DownloadEngine::new(
            FileStorage::new(&concurrent_root).unwrap(),
            DownloadConfig::default(),
        )
        .run_concurrent(
            &concurrent_request,
            &source,
            &TaskControl::default(),
            &schedule,
        )
        .unwrap();

        assert_eq!(result.outcome, DownloadOutcome::Completed);
        // Concurrency changes only the waiting: the published tree is byte-identical to the serial run.
        for relative in ["output/one.txt", "output/nested/two.txt"] {
            assert_eq!(
                fs::read(serial_root.join(relative)).unwrap(),
                fs::read(concurrent_root.join(relative)).unwrap()
            );
        }
        assert!(!concurrent_request.checkpoint_path.exists());
        // Work really was dispatched to more than one worker (a serial implementation would use
        // exactly one thread), and the in-flight budget was never exceeded.
        assert!(
            source.distinct_threads() >= 2,
            "expected concurrent workers, saw {}",
            source.distinct_threads()
        );
        assert!(source.peak() >= 1);
        assert!(
            source.peak() <= 2,
            "peak {} exceeded the budget",
            source.peak()
        );

        // The exclusive-source adapter works through the same path.
        let adapted_root = root();
        let (manifest, exclusive) = fixture();
        let adapted_request = request(&adapted_root, manifest);
        let adapted = DownloadEngine::new(
            FileStorage::new(&adapted_root).unwrap(),
            DownloadConfig::default(),
        )
        .run_concurrent(
            &adapted_request,
            &MutexChunkSource::new(exclusive),
            &TaskControl::default(),
            &schedule_from(&adapted_request),
        )
        .unwrap();
        assert_eq!(adapted.outcome, DownloadOutcome::Completed);
        assert_eq!(
            fs::read(adapted_root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );
        let _ = fs::remove_dir_all(serial_root);
        let _ = fs::remove_dir_all(concurrent_root);
        let _ = fs::remove_dir_all(adapted_root);
    }

    /// Wraps the observing source with a gate on one chunk, so a test can tell whether the chunk dispatched in
    /// front of it was served on its own.
    struct GatedSharedSource {
        inner: ObservingSharedSource,
        gate_id: ChunkId,
        gate: std::sync::Mutex<bool>,
        signal: std::sync::Condvar,
        tripped: AtomicBool,
    }

    impl GatedSharedSource {
        fn new(inner: ObservingSharedSource, gate_id: ChunkId) -> Self {
            Self {
                inner,
                gate_id,
                gate: std::sync::Mutex::new(false),
                signal: std::sync::Condvar::new(),
                tripped: AtomicBool::new(false),
            }
        }

        fn release(&self) {
            *self.gate.lock().unwrap() = true;
            self.signal.notify_all();
        }

        /// Whether the gate had to open itself, which is what the regression looks like.
        fn tripped(&self) -> bool {
            self.tripped.load(Ordering::Acquire)
        }
    }

    impl SharedChunkSource for GatedSharedSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            if chunk.id == self.gate_id {
                let mut open = self.gate.lock().unwrap();
                while !*open {
                    // A barrier implementation would serve the chunk in front of this one only after this one
                    // finished, so the wait is bounded: a regression must fail the test rather than hang it.
                    let (guard, timeout) = self
                        .signal
                        .wait_timeout(open, std::time::Duration::from_secs(5))
                        .unwrap();
                    open = guard;
                    if timeout.timed_out() {
                        self.tripped.store(true, Ordering::Release);
                        break;
                    }
                }
            }
            self.inner.fetch(chunk)
        }
    }

    struct RefillGateSource {
        payloads: BTreeMap<ChunkId, Vec<u8>>,
        blocked_id: ChunkId,
        refill_id: ChunkId,
        state: Mutex<(bool, bool)>, // refill started, blocked key released
        changed: Condvar,
        timed_out: AtomicBool,
    }

    impl RefillGateSource {
        fn wait_for_refill_before_release(&self) -> bool {
            let state = self.state.lock().unwrap();
            let (state, _) = self
                .changed
                .wait_timeout_while(state, std::time::Duration::from_secs(1), |state| !state.0)
                .unwrap();
            state.0 && !self.timed_out.load(Ordering::Acquire)
        }
    }

    impl SharedChunkSource for RefillGateSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            if chunk.id == self.refill_id {
                let mut state = self.state.lock().unwrap();
                state.0 = true;
                state.1 = true;
                self.changed.notify_all();
            } else if chunk.id == self.blocked_id {
                let mut state = self.state.lock().unwrap();
                while !state.1 {
                    let (next, timeout) = self
                        .changed
                        .wait_timeout(state, std::time::Duration::from_secs(2))
                        .unwrap();
                    state = next;
                    if timeout.timed_out() {
                        self.timed_out.store(true, Ordering::Release);
                        state.1 = true;
                    }
                }
            }
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    #[test]
    fn consuming_a_fetched_key_refills_the_bounded_window() {
        let _serial = blocking_governor_test_guard();
        let root = root();
        let (mut request, mut payloads) = many_chunk_request(&root, 10);
        let mut manifest = request.plan.manifest().clone();
        for index in 8..governor::MAX_FETCHES_PER_TASK as u8 + 2 {
            let data = vec![10_u8.wrapping_add(index); 4];
            let next = chunk(10_u8.wrapping_add(index), u64::from(index) * 4, &data);
            payloads.insert(next.id, data);
            manifest.files[0].chunks.push(next);
        }
        manifest.files[0].size = u64::try_from(manifest.files[0].chunks.len()).unwrap() * 4;
        request.plan = DownloadPlan::new(manifest).unwrap();
        let manifest = request.plan.manifest();
        let order = request.plan.order().to_vec();
        assert!(
            order.len() > governor::MAX_FETCHES_PER_TASK,
            "this test needs a key beyond the initial fetch window"
        );
        let blocked_id = manifest.files[0].chunks[1].id;
        let refill_id = manifest.files[0].chunks[governor::MAX_FETCHES_PER_TASK].id;
        let source = RefillGateSource {
            payloads,
            blocked_id,
            refill_id,
            state: Mutex::new((false, false)),
            changed: Condvar::new(),
            timed_out: AtomicBool::new(false),
        };
        let control = TaskControl::default();
        let workers = FetchWorkers::new();
        let task_permit = TaskPermit::acquire(&control).unwrap();

        std::thread::scope(|scope| {
            let mut provider = SlidingWindowProvider::new(
                scope,
                &workers,
                &source,
                &control,
                manifest,
                governor::MAX_FETCHES_PER_TASK,
                &task_permit,
            );
            provider.plan_pending(&order);
            provider
                .fetch(order[0], &manifest.files[0].chunks[0])
                .expect("the first fetched key must be consumed");
            assert!(
                source.wait_for_refill_before_release(),
                "the network slot was not refilled while the first payload remained held for decode"
            );
            provider
                .fetch(order[1], &manifest.files[0].chunks[1])
                .expect("the blocked key must finish after the refill starts");
        });
        let _ = fs::remove_dir_all(root);
    }

    /// The loop must not wait for a chunk behind the one it asked for.
    ///
    /// A barrier implementation joined every worker before it served the first result, so one slow chunk delayed
    /// every chunk dispatched in front of it and left the network idle while the loop caught up. Serving the
    /// requested key on its own is what removes that.
    #[test]
    fn a_chunk_behind_the_requested_one_does_not_gate_it() {
        let _serial = blocking_governor_test_guard();
        let (manifest, _) = fixture();
        let order: Vec<ChunkKey> = (0..manifest.files[0].chunks.len() as u32)
            .map(|chunk_index| ChunkKey {
                file_index: 0,
                chunk_index,
            })
            .collect();
        assert!(
            order.len() >= 2,
            "this test needs a file with at least two chunks"
        );
        let gate_id = manifest.files[0].chunks[1].id;
        let mut inner = ObservingSharedSource::new();
        for chunk in &manifest.files[0].chunks {
            inner.insert(chunk.id, b"payload");
        }
        let source = GatedSharedSource::new(inner, gate_id);
        let control = TaskControl::default();
        let workers = FetchWorkers::new();
        let task_permit = TaskPermit::acquire(&control).unwrap();
        std::thread::scope(|scope| {
            let mut provider = SlidingWindowProvider::new(
                scope,
                &workers,
                &source,
                &control,
                &manifest,
                2,
                &task_permit,
            );
            provider.plan_pending(&order);
            let first = provider
                .fetch(order[0], &manifest.files[0].chunks[0])
                .expect("the requested chunk must be served");
            assert_eq!(first.payload, b"payload");
            assert!(
                !source.tripped(),
                "the requested chunk waited for the chunk dispatched behind it"
            );
            // The gated chunk is still in flight here, which is the point: it was fetched alongside the first
            // one and is now waiting in the result map, not blocking it.
            source.release();
            let second = provider
                .fetch(order[1], &manifest.files[0].chunks[1])
                .expect("the gated chunk must be served once released");
            assert_eq!(second.payload, b"payload");
        });
    }

    fn schedule_from(request: &DownloadRequest) -> DownloadSchedule {
        request
            .plan
            .schedule(SchedulePolicy {
                max_in_flight: 3,
                interleave: true,
            })
            .unwrap()
    }

    #[test]
    fn concurrent_execution_still_honours_cancellation() {
        let _serial = blocking_governor_test_guard();
        let root = root();
        let (manifest, _) = fixture();
        let download = request(&root, manifest);
        let schedule = schedule_from(&download);
        let control = TaskControl::default();
        let mut source = shared_fixture_source();
        source.control = Some(control.clone());
        source.cancel_after = 1;

        let result =
            DownloadEngine::new(FileStorage::new(&root).unwrap(), DownloadConfig::default())
                .run_concurrent(&download, &source, &control, &schedule)
                .unwrap();
        assert_eq!(result.outcome, DownloadOutcome::Cancelled);
        // Cancellation is still observed at a durable chunk boundary, and resuming completes.
        assert!(download.checkpoint_path.exists());
        control.resume();
        let resumed =
            DownloadEngine::new(FileStorage::new(&root).unwrap(), DownloadConfig::default())
                .run_concurrent(&download, &shared_fixture_source(), &control, &schedule)
                .unwrap();
        assert_eq!(resumed.outcome, DownloadOutcome::Completed);
        assert_eq!(
            fs::read(root.join("output/nested/two.txt")).unwrap(),
            b"charlie"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scheduled_execution_follows_the_schedule_and_publishes_identical_bytes() {
        struct RecordingSource {
            inner: InMemoryChunkSource,
            fetched: Vec<ChunkId>,
        }

        impl ChunkSource for RecordingSource {
            fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
                self.fetched.push(chunk.id);
                self.inner.fetch(chunk)
            }
        }

        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let download = request(&root, manifest);
        let schedule = download.plan.schedule(SchedulePolicy::default()).unwrap();

        let ids_for = |keys: &[ChunkKey]| -> Vec<ChunkId> {
            keys.iter()
                .map(|key| {
                    download.plan.manifest().files[key.file_index as usize].chunks
                        [key.chunk_index as usize]
                        .id
                })
                .collect()
        };
        let planned = ids_for(download.plan.order());
        let scheduled = ids_for(&schedule.order());
        // The fixture's first file holds two chunks, so a fair schedule really does reorder work.
        assert_ne!(scheduled, planned);

        let mut source = RecordingSource {
            inner: source,
            fetched: Vec::new(),
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());
        let result = engine
            .run_with_schedule(&download, &mut source, &TaskControl::default(), &schedule)
            .unwrap();

        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert_eq!(source.fetched, scheduled);
        // Scheduling only changes the order: the published result is byte-identical.
        assert_eq!(
            fs::read(root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );
        assert_eq!(
            fs::read(root.join("output/nested/two.txt")).unwrap(),
            b"charlie"
        );
        assert!(!download.checkpoint_path.exists());

        // A schedule that does not describe this plan is refused before any work starts.
        let (other_manifest, _) = fixture_with_extra_chunk();
        let other = request(&root, other_manifest);
        assert!(matches!(
            engine.run_with_schedule(&other, &mut source, &TaskControl::default(), &schedule),
            Err(DownloadError::PlanInvalid(_))
        ));
        let _ = fs::remove_dir_all(root);
    }

    fn fixture_with_extra_chunk() -> (DepotManifest, InMemoryChunkSource) {
        let (mut manifest, source) = fixture();
        let extra = b"delta";
        manifest.files[0].chunks.push(chunk(4, 11, extra));
        manifest.files[0].size += u64::try_from(extra.len()).unwrap();
        (manifest, source)
    }

    #[test]
    fn registered_tasks_survive_interruption_and_clear_on_completion() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let control = TaskControl::default();
        let mut source = ProcessLikeInterruptSource {
            source,
            control: control.clone(),
            boundary: 1,
            fetches: 0,
            interrupted: false,
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());
        let registry_path = root.join("tasks.registry");
        let (mut registry, _) = TaskRegistry::open(&registry_path).unwrap();

        let interrupted = engine
            .run_registered(&request, &mut source, &control, &mut registry)
            .unwrap();
        assert_eq!(interrupted.outcome, DownloadOutcome::Cancelled);
        // Interrupted work stays registered because it is resumable.
        assert_eq!(registry.records().len(), 1);
        assert_eq!(
            registry.records()[0].manifest_id,
            request.plan.manifest.manifest_id
        );
        assert_eq!(registry.records()[0].destination, "output");
        assert_eq!(
            registry.records()[0].checkpoint_path(&root),
            request.checkpoint_path
        );
        // A separate registry handle observes the same durable record.
        let (reopened, load) = TaskRegistry::open(&registry_path).unwrap();
        assert_eq!(load.discarded_records, 0);
        assert_eq!(reopened.records(), registry.records());

        // The registered record is visible to restart reconciliation.
        let report = engine.reconcile(&request).unwrap();
        assert!(report.is_resumable());

        control.resume();
        let completed = engine
            .run_registered(&request, &mut source, &control, &mut registry)
            .unwrap();
        assert_eq!(completed.outcome, DownloadOutcome::Completed);
        assert!(registry.records().is_empty());
        let (reopened, _) = TaskRegistry::open(&registry_path).unwrap();
        assert!(reopened.records().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconciliation_removes_orphan_staging_without_a_journal() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let probe = storage.clone();
        let (manifest, _) = fixture();
        let request = request(&root, manifest);

        // A staging file left behind with no checkpoint journal is an orphan. Staging lives in the
        // provider's private staging area, so it is created through the storage boundary.
        let staging = request.staging_for(0).unwrap();
        {
            let mut sink = storage.open_staging(&staging, 7).unwrap();
            sink.write_at(0, b"partial").unwrap();
            sink.sync().unwrap();
        }
        assert!(probe.staging_exists(&staging).unwrap());

        let engine = DownloadEngine::new(storage, DownloadConfig::default());
        let report = engine.reconcile(&request).unwrap();
        assert_eq!(report.discarded_staging_files, 1);
        assert!(!report.discarded_journal);
        assert!(!report.is_resumable());
        assert!(report.changed_state());
        assert!(!probe.staging_exists(&staging).unwrap());
        assert!(!request.checkpoint_path.exists());

        // Reconciling again is a no-op.
        let second = engine.reconcile(&request).unwrap();
        assert_eq!(second, ReconciliationReport::default());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconciliation_keeps_staging_covered_by_a_valid_journal() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let control = TaskControl::default();
        let mut source = ProcessLikeInterruptSource {
            source,
            control: control.clone(),
            boundary: 1,
            fetches: 0,
            interrupted: false,
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let interrupted = engine.run(&request, &mut source, &control).unwrap();
        assert_eq!(interrupted.outcome, DownloadOutcome::Cancelled);
        assert!(request.checkpoint_path.exists());

        let report = engine.reconcile(&request).unwrap();
        assert!(report.is_resumable());
        assert!(report.resumable_files >= 1);
        assert!(report.resumable_chunks >= 1);
        assert!(!report.changed_state());
        assert!(request.checkpoint_path.exists());

        // The retained state still resumes without re-fetching the committed chunk.
        control.resume();
        let resumed = engine.run(&request, &mut source, &control).unwrap();
        assert_eq!(resumed.outcome, DownloadOutcome::Completed);
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([1; 20])), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconciliation_drops_a_stale_journal_with_nothing_staged() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, mut source) = fixture();
        let request = request(&root, manifest);
        let control = TaskControl::default();
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        // Complete the download so staging is published and the journal is removed.
        let completed = engine.run(&request, &mut source, &control).unwrap();
        assert_eq!(completed.outcome, DownloadOutcome::Completed);
        assert!(!request.checkpoint_path.exists());

        // A journal that survives a restart with nothing staged can no longer be resumed.
        let manifest = request.plan.manifest.clone();
        let key = request.plan.order[0];
        let chunk = &manifest.files[key.file_index as usize].chunks[key.chunk_index as usize];
        let (mut journal, _) = CheckpointJournal::open(
            &request.checkpoint_path,
            manifest.app_id,
            manifest.depot_id,
            manifest.manifest_id,
        )
        .unwrap();
        journal
            .append(CheckpointRecord {
                identity: checkpoint_identity(&manifest, key, chunk),
                committed_bytes: chunk.uncompressed_size,
            })
            .unwrap();
        drop(journal);

        let report = engine.reconcile(&request).unwrap();
        assert!(report.discarded_journal);
        assert_eq!(report.discarded_staging_files, 0);
        assert!(!report.is_resumable());
        assert!(!request.checkpoint_path.exists());
        // The published destination survives reconciliation.
        assert_eq!(
            fs::read(root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn multi_file_out_of_order_download_is_atomic_and_verified() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, mut source) = fixture();
        let plan = DownloadPlan::new(manifest)
            .unwrap()
            .with_chunk_order(vec![
                ChunkKey {
                    file_index: 1,
                    chunk_index: 0,
                },
                ChunkKey {
                    file_index: 0,
                    chunk_index: 1,
                },
                ChunkKey {
                    file_index: 0,
                    chunk_index: 0,
                },
            ])
            .unwrap();
        let request =
            DownloadRequest::new(plan, "output", root.join("checkpoint.journal")).unwrap();
        let result = DownloadEngine::new(storage, DownloadConfig::default())
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();
        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert_eq!(
            fs::read(root.join("output/one.txt")).unwrap(),
            b"alphabravo!"
        );
        assert_eq!(
            fs::read(root.join("output/nested/two.txt")).unwrap(),
            b"charlie"
        );
        assert_eq!(source.fetch_count(ChunkId::from_bytes([1; 20])), 1);
        assert!(!root.join("checkpoint.journal").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[derive(Debug)]
    struct ControlSource {
        source: InMemoryChunkSource,
        control: TaskControl,
        triggered: bool,
        cancel: bool,
    }

    impl ChunkSource for ControlSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let payload = self.source.fetch(chunk)?;
            if !self.triggered {
                self.triggered = true;
                if self.cancel {
                    self.control.cancel();
                } else {
                    self.control.pause();
                }
            }
            Ok(payload)
        }
    }

    #[derive(Debug)]
    /// Fails one chunk transiently a bounded number of times, then serves it.
    struct CdnTransientFailureSource {
        source: InMemoryChunkSource,
        failure_id: ChunkId,
        remaining: u32,
    }

    impl ChunkSource for CdnTransientFailureSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            if chunk.id == self.failure_id && self.remaining > 0 {
                self.remaining -= 1;
                return Err(DownloadError::Source(
                    "synthetic retryable CDN failure".to_owned(),
                ));
            }
            self.source.fetch(chunk)
        }
    }

    /// Reports that one complete CDN candidate walk ended transiently.
    struct ExhaustedCandidateSetSource {
        failure_id: ChunkId,
        fetches: u64,
    }

    impl ChunkSource for ExhaustedCandidateSetSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            if chunk.id == self.failure_id {
                self.fetches = self.fetches.saturating_add(1);
                return Err(DownloadError::CandidateSetExhausted(
                    "synthetic candidate set exhausted".to_owned(),
                ));
            }
            Err(DownloadError::MissingChunk(chunk.id))
        }
    }

    /// Fails one chunk permanently, which must never be retried.
    struct CdnPermanentFailureSource {
        source: InMemoryChunkSource,
        failure_id: ChunkId,
        fetches: u64,
    }

    impl ChunkSource for CdnPermanentFailureSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            if chunk.id == self.failure_id {
                self.fetches = self.fetches.saturating_add(1);
                return Err(DownloadError::SourcePermanent(
                    "synthetic permanent CDN failure".to_owned(),
                ));
            }
            self.source.fetch(chunk)
        }
    }

    #[derive(Debug)]
    struct PayloadFaultSource {
        source: InMemoryChunkSource,
        fault_id: ChunkId,
        payload: Vec<u8>,
    }

    impl ChunkSource for PayloadFaultSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let payload = self.source.fetch(chunk)?;
            if chunk.id == self.fault_id {
                Ok(self.payload.clone())
            } else {
                Ok(payload)
            }
        }
    }

    /// Requests cancellation only after a selected chunk has crossed its durable boundary.
    #[derive(Debug)]
    struct ProcessLikeInterruptSource {
        source: InMemoryChunkSource,
        control: TaskControl,
        boundary: usize,
        fetches: usize,
        interrupted: bool,
    }

    impl ChunkSource for ProcessLikeInterruptSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let payload = self.source.fetch(chunk)?;
            self.fetches += 1;
            if self.fetches == self.boundary && !self.interrupted {
                self.interrupted = true;
                self.control.cancel();
            }
            Ok(payload)
        }
    }

    struct PartialReadStorage {
        inner: FileStorage,
        max_read: usize,
    }

    impl PartialReadStorage {
        fn new(root: &Path, max_read: usize) -> Self {
            assert!(max_read > 0);
            Self {
                inner: FileStorage::new(root).unwrap(),
                max_read,
            }
        }
    }

    struct PartialReadSource {
        inner: FileSource,
        max_read: usize,
    }

    impl RandomAccessSource for PartialReadSource {
        fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError> {
            let length = buffer.len().min(self.max_read);
            self.inner.read_at(offset, &mut buffer[..length])
        }

        fn len(&mut self) -> Result<u64, StorageError> {
            self.inner.len()
        }
    }

    struct PartialReadSink {
        inner: FileSink,
        max_read: usize,
    }

    impl RandomAccessSink for PartialReadSink {
        fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError> {
            let length = buffer.len().min(self.max_read);
            self.inner.read_at(offset, &mut buffer[..length])
        }

        fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), StorageError> {
            self.inner.write_at(offset, bytes)
        }

        fn sync(&mut self) -> Result<(), StorageError> {
            self.inner.sync()
        }

        fn len(&mut self) -> Result<u64, StorageError> {
            self.inner.len()
        }
    }

    impl StorageProvider for PartialReadStorage {
        type Source = PartialReadSource;
        type Sink = PartialReadSink;

        fn open_source(&self, path: &RelativePath) -> Result<Self::Source, StorageError> {
            self.inner.open_source(path).map(|inner| PartialReadSource {
                inner,
                max_read: self.max_read,
            })
        }

        fn open_staging(
            &self,
            path: &RelativePath,
            length: u64,
        ) -> Result<Self::Sink, StorageError> {
            self.inner
                .open_staging(path, length)
                .map(|inner| PartialReadSink {
                    inner,
                    max_read: self.max_read,
                })
        }

        fn staging_exists(&self, path: &RelativePath) -> Result<bool, StorageError> {
            self.inner.staging_exists(path)
        }

        fn publish(
            &self,
            staging: &RelativePath,
            destination: &RelativePath,
        ) -> Result<(), StorageError> {
            self.inner.publish(staging, destination)
        }

        fn remove(&self, path: &RelativePath) -> Result<(), StorageError> {
            self.inner.remove(path)
        }

        fn cleanup_staging(
            &self,
            policy: StagingCleanupPolicy,
        ) -> Result<StagingCleanupReport, StorageError> {
            self.inner.cleanup_staging(policy)
        }
    }

    struct CapacityStorage {
        inner: FileStorage,
        available: AvailableSpace,
        staging_opens: Arc<AtomicUsize>,
    }

    impl StorageProvider for CapacityStorage {
        type Source = FileSource;
        type Sink = FileSink;

        fn available_staging_space(&self) -> Result<AvailableSpace, StorageError> {
            Ok(self.available)
        }

        fn open_source(&self, path: &RelativePath) -> Result<Self::Source, StorageError> {
            self.inner.open_source(path)
        }

        fn open_staging(
            &self,
            path: &RelativePath,
            length: u64,
        ) -> Result<Self::Sink, StorageError> {
            self.staging_opens.fetch_add(1, Ordering::Relaxed);
            self.inner.open_staging(path, length)
        }

        fn staging_exists(&self, path: &RelativePath) -> Result<bool, StorageError> {
            self.inner.staging_exists(path)
        }

        fn publish(
            &self,
            staging: &RelativePath,
            destination: &RelativePath,
        ) -> Result<(), StorageError> {
            self.inner.publish(staging, destination)
        }

        fn remove(&self, path: &RelativePath) -> Result<(), StorageError> {
            self.inner.remove(path)
        }

        fn cleanup_staging(
            &self,
            policy: StagingCleanupPolicy,
        ) -> Result<StagingCleanupReport, StorageError> {
            self.inner.cleanup_staging(policy)
        }
    }

    #[derive(Clone)]
    struct StepClock {
        now: Arc<AtomicU64>,
        step_micros: u64,
    }

    impl Clock for StepClock {
        fn now_micros(&self) -> u64 {
            self.now.fetch_add(self.step_micros, Ordering::Relaxed)
        }
    }

    struct AccountedSource {
        source: InMemoryChunkSource,
    }

    impl ChunkSource for AccountedSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            self.source.fetch(chunk)
        }

        fn fetch_with_telemetry(
            &mut self,
            chunk: &ManifestChunk,
        ) -> Result<ChunkFetch, DownloadError> {
            Ok(ChunkFetch {
                pre_decoded: false,
                payload: self.source.fetch(chunk)?,
                retry_count: 2,
                duplicate_bytes: 3,
                source_micros: 0,
                decode_micros: 0,
                cdn_provider: 0,
                cdn_host: None,
            })
        }
    }

    #[test]
    fn preflight_maps_storage_full_and_creates_no_download_artifacts() {
        let root = root();
        let opens = Arc::new(AtomicUsize::new(0));
        let storage = CapacityStorage {
            inner: FileStorage::new(&root).unwrap(),
            available: AvailableSpace::Known(17),
            staging_opens: Arc::clone(&opens),
        };
        let (manifest, mut source) = fixture();
        let request = request(&root, manifest);

        let error = DownloadEngine::new(storage, DownloadConfig::default())
            .run(&request, &mut source, &TaskControl::default())
            .unwrap_err();

        assert!(matches!(
            &error,
            DownloadError::Storage(StorageError::StorageFull {
                required: 18,
                available: 17
            })
        ));
        assert_eq!(error.code(), ErrorCode::StorageFull);
        assert_eq!(opens.load(Ordering::Relaxed), 0);
        assert!(!request.checkpoint_path.exists());
        assert!(!root.join("output/one.txt").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_space_is_explicit_and_does_not_block_the_download() {
        let root = root();
        let storage = CapacityStorage {
            inner: FileStorage::new(&root).unwrap(),
            available: AvailableSpace::Unknown,
            staging_opens: Arc::new(AtomicUsize::new(0)),
        };
        let (manifest, mut source) = fixture();
        let request = request(&root, manifest);

        let result = DownloadEngine::new(storage, DownloadConfig::default())
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();

        assert_eq!(
            result.telemetry.staging_preflight,
            Some(StagingPreflight {
                required_bytes: 18,
                available_space: AvailableSpace::Unknown,
            })
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn plan_and_source_accounting_use_checked_arithmetic() {
        let huge_file = |path: &str, id: u8| ManifestFile {
            path: RelativePath::new(path).unwrap(),
            size: u64::MAX,
            flags: 0,
            chunks: vec![ManifestChunk {
                id: ChunkId::from_bytes([id; 20]),
                offset: 0,
                compressed_size: 1,
                uncompressed_size: u64::MAX,
                checksum: 0,
                compression: ChunkCompression::Stored,
            }],
        };
        let manifest = DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
            vec![huge_file("one", 1), huge_file("two", 2)],
        );
        assert!(matches!(
            DownloadPlan::new(manifest),
            Err(DownloadError::ArithmeticOverflow)
        ));

        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let source = AccountedSource { source };
        struct OverflowSource(AccountedSource);
        impl ChunkSource for OverflowSource {
            fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
                self.0.fetch(chunk)
            }

            fn fetch_with_telemetry(
                &mut self,
                chunk: &ManifestChunk,
            ) -> Result<ChunkFetch, DownloadError> {
                Ok(ChunkFetch {
                    pre_decoded: false,
                    payload: self.0.source.fetch(chunk)?,
                    retry_count: 0,
                    duplicate_bytes: u64::MAX,
                    source_micros: 0,
                    decode_micros: 0,
                    cdn_provider: 0,
                    cdn_host: None,
                })
            }
        }
        let error = DownloadEngine::new(storage, DownloadConfig::default())
            .run(
                &request,
                &mut OverflowSource(source),
                &TaskControl::default(),
            )
            .unwrap_err();
        assert!(matches!(error, DownloadError::ArithmeticOverflow));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn synchronous_telemetry_reports_observed_stage_and_throughput_values() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let mut source = AccountedSource { source };
        let clock = StepClock {
            now: Arc::new(AtomicU64::new(0)),
            step_micros: 100_000,
        };

        let result = DownloadEngine::with_clock(storage, DownloadConfig::default(), clock)
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();

        for stage in [
            result.telemetry.network,
            result.telemetry.decode,
            result.telemetry.write,
            result.telemetry.checkpoint,
        ] {
            assert_eq!(stage.operations, 3);
            assert_eq!(stage.queued, 0);
            assert_eq!(stage.active, 0);
            assert_eq!(stage.peak_queued, 0);
            assert_eq!(stage.peak_active, 1);
            assert_eq!(stage.wait_micros, 0);
            assert_eq!(stage.duration_micros, 300_000);
        }
        assert_eq!(result.telemetry.retry_count, 6);
        assert_eq!(result.telemetry.duplicate_bytes, 9);
        assert_eq!(result.telemetry.network_bytes, 27);
        assert_eq!(result.telemetry.decoded_bytes, 18);
        assert_eq!(result.telemetry.written_bytes, 18);
        assert_eq!(result.telemetry.committed_bytes, 18);
        assert_eq!(result.telemetry.throughput_samples.len(), 3);
        for sample in &result.telemetry.throughput_samples {
            assert!(sample.elapsed_micros > 0);
            assert!(sample.network_bytes_per_second > 0);
            assert!(sample.decoded_bytes_per_second > 0);
            assert!(sample.written_bytes_per_second > 0);
            assert!(sample.committed_bytes_per_second > 0);
            assert!(sample.network_bytes_per_second >= sample.decoded_bytes_per_second);
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn abandoned_cleanup_keeps_final_files_and_respects_cutoff() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let staging = RelativePath::new("abandoned.part").unwrap();
        storage.open_staging(&staging, 2).unwrap();
        fs::write(root.join("final.bin"), b"ok").unwrap();
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let retained = engine
            .cleanup_abandoned(StagingCleanupPolicy {
                modified_before: UNIX_EPOCH,
            })
            .unwrap();
        assert_eq!(retained.removed_files, 0);
        assert!(engine.storage().staging_exists(&staging).unwrap());

        let removed = engine
            .cleanup_abandoned(StagingCleanupPolicy {
                modified_before: SystemTime::now(),
            })
            .unwrap();
        assert_eq!(removed.removed_files, 1);
        assert_eq!(removed.removed_bytes, 2);
        assert_eq!(fs::read(root.join("final.bin")).unwrap(), b"ok");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pause_and_resume_skip_durable_chunks() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let engine = DownloadEngine::new(storage, DownloadConfig::default());
        let control = TaskControl::default();
        let mut controlled = ControlSource {
            source,
            control: control.clone(),
            triggered: false,
            cancel: false,
        };
        let paused = engine.run(&request, &mut controlled, &control).unwrap();
        assert_eq!(paused.outcome, DownloadOutcome::Paused);
        assert_eq!(
            controlled.source.fetch_count(ChunkId::from_bytes([1; 20])),
            1
        );
        control.resume();
        let mut resumed_progress = Vec::new();
        let mut milestones = Vec::new();
        let mut observe_progress = |_, progress| resumed_progress.push(progress);
        let mut observe_milestone = |milestone| milestones.push(milestone);
        let completed = engine
            .run_observed(
                &request,
                &mut controlled,
                &control,
                Some(&mut observe_progress),
                Some(&mut observe_milestone),
            )
            .unwrap();
        assert_eq!(completed.outcome, DownloadOutcome::Completed);
        assert_eq!(completed.task.progress.committed_bytes, 18);
        assert_eq!(completed.telemetry.committed_bytes, 18);
        assert!(matches!(
            milestones.first(),
            Some(DownloadMilestone::ResumeScanCompleted(progress))
                if progress.committed_bytes == 5
                    && progress.network_bytes == 0
                    && progress.cache_bytes == 5
        ));
        assert_eq!(
            completed
                .task
                .events()
                .iter()
                .find_map(|event| match event {
                    TaskEvent::CheckpointCommitted { committed_bytes } => Some(*committed_bytes),
                    _ => None,
                }),
            Some(5),
            "the validated journal prefix is observable before a new chunk commits",
        );
        assert_eq!(
            resumed_progress
                .first()
                .map(|progress| progress.committed_bytes),
            Some(11),
            "the durable baseline is included in the first newly fetched chunk report",
        );
        assert_eq!(
            controlled.source.fetch_count(ChunkId::from_bytes([1; 20])),
            1
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cancellation_preserves_committed_resume_state() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let engine = DownloadEngine::new(storage, DownloadConfig::default());
        let control = TaskControl::default();
        let mut controlled = ControlSource {
            source,
            control: control.clone(),
            triggered: false,
            cancel: true,
        };
        let cancelled = engine.run(&request, &mut controlled, &control).unwrap();
        assert_eq!(cancelled.outcome, DownloadOutcome::Cancelled);
        control.resume();
        let completed = engine.run(&request, &mut controlled, &control).unwrap();
        assert_eq!(completed.outcome, DownloadOutcome::Completed);
        assert_eq!(
            controlled.source.fetch_count(ChunkId::from_bytes([1; 20])),
            1
        );
        let _ = fs::remove_dir_all(root);
    }

    /// A transient source failure is absorbed inside the run instead of failing it.
    ///
    /// A dropped connection used to end the whole download and make the person watching press retry; the CDN
    /// client has already walked its candidates by then, so one more pass from the engine is what a transient
    /// class is worth. The attempt is reported as retry traffic.
    #[test]
    fn runtime_retry_policy_is_validated_and_controls_attempts() {
        assert!(matches!(
            TransientRetryPolicy::new(0, Duration::from_millis(1), Duration::from_millis(1)),
            Err(RuntimePolicyError::InvalidRetryPolicy(_))
        ));
        assert!(matches!(
            TransientRetryPolicy::new(
                MAX_TRANSIENT_FETCH_ATTEMPTS + 1,
                Duration::from_millis(1),
                Duration::from_millis(1),
            ),
            Err(RuntimePolicyError::LimitExceeded { .. })
        ));
        assert!(matches!(
            TransientRetryPolicy::new(2, Duration::from_millis(2), Duration::from_millis(1),),
            Err(RuntimePolicyError::InvalidRetryPolicy(_))
        ));

        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let failed_id = ChunkId::from_bytes([1; 20]);
        let mut source = CdnTransientFailureSource {
            source,
            failure_id: failed_id,
            remaining: 2,
        };
        let retry_policy =
            TransientRetryPolicy::new(2, Duration::from_millis(1), Duration::from_millis(1))
                .unwrap();
        let error = DownloadEngine::new(storage, DownloadConfig::default())
            .with_retry_policy(retry_policy)
            .run(&request, &mut source, &TaskControl::default())
            .unwrap_err();

        assert!(matches!(error, DownloadError::Source(_)));
        assert_eq!(source.remaining, 0, "the configured two attempts are used");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_transient_source_failure_is_retried_within_the_run() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let mut source = CdnTransientFailureSource {
            source,
            failure_id: ChunkId::from_bytes([2; 20]),
            remaining: 1,
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let result = engine
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();

        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert_eq!(result.telemetry.retry_count, 1);
        assert!(!request.checkpoint_path.exists());
        let _ = fs::remove_dir_all(root);
    }

    /// A CDN source has already walked every candidate, so the engine must not repeat that whole set. The
    /// failure stays retryable to the host, which can start a fresh run later.
    #[test]
    fn an_exhausted_cdn_candidate_set_is_walked_once_per_run() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, _source) = fixture();
        let request = request(&root, manifest);
        let mut source = ExhaustedCandidateSetSource {
            failure_id: ChunkId::from_bytes([1; 20]),
            fetches: 0,
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let error = engine
            .run(&request, &mut source, &TaskControl::default())
            .unwrap_err();

        assert_eq!(source.fetches, 1, "the candidate set is walked only once");
        assert_eq!(error.retry_disposition(), RetryDisposition::Permanent);
        assert_eq!(error.code(), ErrorCode::CdnUnavailable);
        assert!(error.sdk_error().is_retryable());
        let _ = fs::remove_dir_all(root);
    }

    /// A permanent failure is not retried: the service already answered.
    #[test]
    fn a_permanent_source_failure_is_not_retried() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let mut source = CdnPermanentFailureSource {
            source,
            failure_id: ChunkId::from_bytes([2; 20]),
            fetches: 0,
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let error = engine
            .run(&request, &mut source, &TaskControl::default())
            .unwrap_err();

        assert_eq!(source.fetches, 1, "a permanent failure is attempted once");
        // The engine decides with the split, and the host is told the same thing: a refusal that repeats has
        // its own family and no retry advice, so a host cannot be left retrying what the source refused. This
        // test used to assert `CdnUnavailable` here, which advertised a permanent refusal as retry-in-a-second.
        assert_eq!(error.code(), ErrorCode::CdnRefused);
        assert_eq!(error.code().default_retry_advice(), RetryAdvice::Never);
        let _ = fs::remove_dir_all(root);
    }

    /// A source failure that can clear keeps the family a host retries on a timer.
    #[test]
    fn a_retryable_source_failure_keeps_the_network_family() {
        let error = DownloadError::Source("cdn candidate failed".to_owned());

        assert_eq!(error.code(), ErrorCode::CdnUnavailable);
        assert_eq!(
            error.code().default_retry_advice(),
            RetryAdvice::AfterDelay { delay_ms: 1_000 }
        );
    }

    #[test]
    fn retryable_cdn_source_failure_resumes_after_the_durable_prefix() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let failed_id = ChunkId::from_bytes([2; 20]);
        // More failures than one run retries: the run has to end retryably so the host's retry can resume.
        let mut source = CdnTransientFailureSource {
            source,
            failure_id: failed_id,
            remaining: TransientRetryPolicy::default().attempts(),
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let error = engine
            .run(&request, &mut source, &TaskControl::default())
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::CdnUnavailable);
        let sdk_error = error.sdk_error();
        assert!(sdk_error.is_retryable());
        assert_eq!(
            sdk_error.retry_advice(),
            sc_types::RetryAdvice::AfterDelay { delay_ms: 1_000 }
        );
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([1; 20])), 1);
        assert!(request.checkpoint_path.exists());

        let result = engine
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();
        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([1; 20])), 1);
        assert_eq!(source.source.fetch_count(failed_id), 1);
        assert!(!request.checkpoint_path.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn zero_and_truncated_payloads_are_non_retryable_content_failures() {
        for (payload, actual) in [(Vec::new(), 0_u64), (b"alph".to_vec(), 4_u64)] {
            let root = root();
            let storage = FileStorage::new(&root).unwrap();
            let (manifest, source) = fixture();
            let request = request(&root, manifest);
            let first_id = ChunkId::from_bytes([1; 20]);
            let mut source = PayloadFaultSource {
                source,
                fault_id: first_id,
                payload,
            };

            let error = DownloadEngine::new(storage, DownloadConfig::default())
                .run(&request, &mut source, &TaskControl::default())
                .unwrap_err();
            assert!(matches!(
                &error,
                DownloadError::Decode(DepotError::CompressedSizeMismatch {
                    expected: 5,
                    actual: value
                }) if *value == actual
            ));
            assert_eq!(error.code(), ErrorCode::ContentCorrupted);
            assert!(!error.sdk_error().is_retryable());
            assert_eq!(source.source.fetch_count(first_id), 1);
            assert!(!root.join("output/one.txt").exists());
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn a_rebuilt_engine_resumes_from_committed_state_in_storage_alone() {
        // The engine and its storage handle are dropped between the two runs, so nothing but the journal can
        // tell the second engine what was committed. Every chunk is still fetched exactly once, which is what
        // rules out a restart from zero.
        let (manifest, source) = fixture();
        let plan = DownloadPlan::new(manifest.clone()).unwrap();
        let root = root();
        let boundary = 2_usize;
        let document = request(&root, manifest);
        let control = TaskControl::default();
        let mut source = ProcessLikeInterruptSource {
            source,
            control: control.clone(),
            boundary,
            fetches: 0,
            interrupted: false,
        };

        let interrupted = {
            let storage = FileStorage::new(&root).unwrap();
            let engine = DownloadEngine::new(storage, DownloadConfig::default());
            engine.run(&document, &mut source, &control).unwrap()
        };
        assert_eq!(interrupted.outcome, DownloadOutcome::Cancelled);
        assert_eq!(
            interrupted.telemetry.checkpoint_count,
            u64::try_from(boundary).unwrap()
        );

        control.resume();
        let completed = {
            // A fresh handle over the same root stands in for a restarted process.
            let storage = FileStorage::new(&root).unwrap();
            let engine = DownloadEngine::new(storage, DownloadConfig::default());
            engine.run(&document, &mut source, &control).unwrap()
        };
        assert_eq!(completed.outcome, DownloadOutcome::Completed);
        assert_eq!(
            completed.telemetry.cache_hits,
            u64::try_from(boundary).unwrap()
        );
        assert_eq!(completed.telemetry.cache_misses, 0);
        for key in plan.order() {
            let chunk = &document.plan.manifest.files[key.file_index as usize].chunks
                [key.chunk_index as usize];
            assert_eq!(source.source.fetch_count(chunk.id), 1);
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_checkpoint_is_rejected_before_restart_and_cleanup_allows_a_fresh_run() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let control = TaskControl::default();
        let mut source = ProcessLikeInterruptSource {
            source,
            control: control.clone(),
            boundary: 1,
            fetches: 0,
            interrupted: false,
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let interrupted = engine.run(&request, &mut source, &control).unwrap();
        assert_eq!(interrupted.outcome, DownloadOutcome::Cancelled);
        // A crash leaves no open handle behind, so the resumed run gets a fresh engine. That is also what
        // rewriting the checkpoint needs: Windows refuses to truncate a file another handle still holds.
        drop(engine);
        let mut journal = fs::read(&request.checkpoint_path).unwrap();
        *journal.last_mut().unwrap() ^= 1;
        fs::write(&request.checkpoint_path, journal).unwrap();
        control.resume();
        let engine =
            DownloadEngine::new(FileStorage::new(&root).unwrap(), DownloadConfig::default());

        let error = engine.run(&request, &mut source, &control).unwrap_err();
        assert_eq!(error.code(), ErrorCode::CheckpointInvalid);
        assert!(matches!(
            error,
            DownloadError::Storage(StorageError::InvalidCheckpoint("record checksum mismatch"))
        ));

        engine.cleanup(&request).unwrap();
        let restarted = engine.run(&request, &mut source, &control).unwrap();
        assert_eq!(restarted.outcome, DownloadOutcome::Completed);
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([1; 20])), 2);
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([2; 20])), 1);
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([3; 20])), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn torn_checkpoint_tail_is_recovered_and_committed_chunks_are_reused() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, source) = fixture();
        let request = request(&root, manifest);
        let control = TaskControl::default();
        let mut source = ProcessLikeInterruptSource {
            source,
            control: control.clone(),
            boundary: 1,
            fetches: 0,
            interrupted: false,
        };
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let interrupted = engine.run(&request, &mut source, &control).unwrap();
        assert_eq!(interrupted.outcome, DownloadOutcome::Cancelled);

        // Simulate a crash that left a partially written trailing record. The engine is dropped first
        // because a crash leaves no open handle behind - and because Windows refuses to truncate the
        // checkpoint while the storage that wrote it still holds it open.
        drop(engine);
        let mut journal = fs::read(&request.checkpoint_path).unwrap();
        journal.extend_from_slice(&[0x20, 0x00, 0x00, 0x00, 0xAA]);
        fs::write(&request.checkpoint_path, journal).unwrap();
        control.resume();
        let engine =
            DownloadEngine::new(FileStorage::new(&root).unwrap(), DownloadConfig::default());

        let resumed = engine.run(&request, &mut source, &control).unwrap();
        assert_eq!(resumed.outcome, DownloadOutcome::Completed);
        assert!(
            resumed.task.events().iter().any(|event| matches!(
                event,
                TaskEvent::CheckpointRecovered {
                    discarded_tail_bytes: 5
                }
            )),
            "recovery must be observable: {:?}",
            resumed.task.events()
        );
        // The chunk committed before the crash is reused instead of being fetched again.
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([1; 20])), 1);
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([2; 20])), 1);
        assert_eq!(source.source.fetch_count(ChunkId::from_bytes([3; 20])), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn partial_random_access_reads_are_reassembled_for_staging_and_cache_validation() {
        let root = root();
        let storage = PartialReadStorage::new(&root, 1);
        let (manifest, mut source) = fixture();
        let request = request(&root, manifest);
        let engine = DownloadEngine::new(storage, DownloadConfig::default());

        let first = engine
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();
        assert_eq!(first.outcome, DownloadOutcome::Completed);
        assert_eq!(first.telemetry.cache_misses, 2);

        let storage = PartialReadStorage::new(&root, 1);
        let cached_engine = DownloadEngine::new(storage, DownloadConfig::default());
        let cached = cached_engine
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();
        assert_eq!(cached.outcome, DownloadOutcome::Completed);
        assert_eq!(cached.telemetry.cache_hits, 2);
        assert_eq!(cached.telemetry.cache_misses, 0);
        assert_eq!(source.fetch_count(ChunkId::from_bytes([1; 20])), 1);
        assert_eq!(source.fetch_count(ChunkId::from_bytes([2; 20])), 1);
        assert_eq!(source.fetch_count(ChunkId::from_bytes([3; 20])), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn restart_after_every_durable_chunk_boundary_skips_committed_chunks() {
        let (manifest, _) = fixture();
        let plan = DownloadPlan::new(manifest.clone()).unwrap();
        for boundary in 1..=plan.order().len() {
            let root = root();
            let storage = FileStorage::new(&root).unwrap();
            let (manifest, source) = fixture();
            let request = request(&root, manifest);
            let control = TaskControl::default();
            let mut source = ProcessLikeInterruptSource {
                source,
                control: control.clone(),
                boundary,
                fetches: 0,
                interrupted: false,
            };
            let engine = DownloadEngine::new(storage, DownloadConfig::default());

            let interrupted = engine.run(&request, &mut source, &control).unwrap();
            assert_eq!(interrupted.outcome, DownloadOutcome::Cancelled);
            assert_eq!(
                interrupted.telemetry.checkpoint_count,
                u64::try_from(boundary).unwrap()
            );
            control.resume();
            let completed = engine.run(&request, &mut source, &control).unwrap();
            assert_eq!(completed.outcome, DownloadOutcome::Completed);
            assert_eq!(
                completed.telemetry.cache_hits,
                u64::try_from(boundary).unwrap()
            );
            assert_eq!(completed.telemetry.cache_misses, 0);
            for key in plan.order() {
                let chunk = &request.plan.manifest.files[key.file_index as usize].chunks
                    [key.chunk_index as usize];
                assert_eq!(source.source.fetch_count(chunk.id), 1);
            }
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn wrong_checksum_and_length_are_rejected() {
        let first_root = root();
        let storage = FileStorage::new(&first_root).unwrap();
        let (mut manifest, mut source) = fixture();
        manifest.files[0].chunks[0].checksum ^= 1;
        let first_request = request(&first_root, manifest);
        let error = DownloadEngine::new(storage, DownloadConfig::default())
            .run(&first_request, &mut source, &TaskControl::default())
            .unwrap_err();
        assert!(matches!(
            error,
            DownloadError::Decode(DepotError::ChecksumMismatch { .. })
        ));
        let _ = fs::remove_dir_all(first_root);

        let root2 = root();
        let storage = FileStorage::new(&root2).unwrap();
        let (manifest, mut source) = fixture();
        source.insert(ChunkId::from_bytes([1; 20]), b"wrong!");
        let second_request = request(&root2, manifest);
        let error = DownloadEngine::new(storage, DownloadConfig::default())
            .run(&second_request, &mut source, &TaskControl::default())
            .unwrap_err();
        assert!(matches!(
            error,
            DownloadError::Decode(DepotError::CompressedSizeMismatch { .. })
        ));
        let _ = fs::remove_dir_all(root2);
    }

    #[test]
    fn budgets_report_peaks_and_reject_oversized_stages() {
        let root = root();
        let storage = FileStorage::new(&root).unwrap();
        let (manifest, mut source) = fixture();
        let config = DownloadConfig {
            budgets: StageBudgets {
                max_network_buffer_bytes: 7,
                max_decode_buffer_bytes: 7,
                max_write_buffer_bytes: 7,
            },
            ..DownloadConfig::default()
        };
        let request = request(&root, manifest);
        let result = DownloadEngine::new(storage, config)
            .run(&request, &mut source, &TaskControl::default())
            .unwrap();
        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert!(result.telemetry.network_peak_bytes <= 7);
        assert!(result.telemetry.decode_peak_bytes <= 7);
        assert!(result.telemetry.write_peak_bytes <= 7);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn final_file_hash_and_budget_error_are_deterministic() {
        let first_root = root();
        let storage = FileStorage::new(&first_root).unwrap();
        let (manifest, mut source) = fixture();
        let first_request = request(&first_root, manifest)
            .with_file_sha1("one.txt", [0x11; 20])
            .unwrap();
        let error = DownloadEngine::new(storage, DownloadConfig::default())
            .run(&first_request, &mut source, &TaskControl::default())
            .unwrap_err();
        assert!(matches!(error, DownloadError::HashMismatch { .. }));
        let _ = fs::remove_dir_all(first_root);

        let second_root = root();
        let storage = FileStorage::new(&second_root).unwrap();
        let (manifest, mut source) = fixture();
        let second_request = request(&second_root, manifest);
        let config = DownloadConfig {
            budgets: StageBudgets {
                max_network_buffer_bytes: 5,
                ..StageBudgets::default()
            },
            ..DownloadConfig::default()
        };
        let error = DownloadEngine::new(storage, config)
            .run(&second_request, &mut source, &TaskControl::default())
            .unwrap_err();
        assert!(matches!(
            error,
            DownloadError::BudgetExceeded {
                stage: "network",
                requested: 6,
                limit: 5
            }
        ));
        let _ = fs::remove_dir_all(second_root);
    }

    #[test]
    fn sha1_matches_standard_vector() {
        let actual: [u8; 20] = Sha1::digest(b"abc").into();
        assert_eq!(
            actual,
            [
                0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50,
                0xc2, 0x6c, 0x9c, 0xd0, 0xd8, 0x9d
            ]
        );
    }
}
