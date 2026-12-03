//! Synchronous, runtime-free byte-range streaming over manifest chunks.
//!
//! The stream owns only in-memory coordination state.  A caller supplies decoded chunk bytes
//! through [`ChunkReader`], so transport, authentication, decompression, and persistence remain
//! outside this crate.  A [`sc_storage::RandomAccessSource`] can also be used directly; its
//! logical file bytes are read one manifest chunk at a time through the blanket adapter below.

mod cache;
mod coordination;
mod executor;
mod playback;
mod playback_diag;

pub use cache::{
    CacheEntry, CacheStore, CachedChunkError, CachingChunkReader, ValidatedCacheEntry,
};
pub use coordination::{
    CancellationReport, ChunkCoordination, CoordinatedChunk, CoordinatedRequest,
    InFlightCoordinator,
};
pub use playback::{
    AdaptiveBufferPlanner, BufferPlannerConfig, BufferWindow, CompleteFileCacheState,
    InitialPrefetch, PlaybackBufferSnapshot, PlaybackDemand, PlaybackPlanError, StreamMetrics,
};
pub use sc_storage::{RandomAccessSource, StorageError};
pub use sc_transport::OperationCancellation as ChunkReadCancellation;
use sc_types::{ChunkId, ManifestChunk, ManifestFile};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

fn elapsed_micros(started: Instant) -> u64 {
    started.elapsed().as_micros().try_into().unwrap_or(u64::MAX)
}

/// One decoded chunk with reader-observed phase durations.
///
/// `source_micros` covers obtaining bytes from the underlying source. `decode_micros` is nonzero
/// only when the reader can distinguish a transform/validation phase from source work.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkRead {
    pub payload: Vec<u8>,
    pub source_micros: u64,
    pub decode_micros: u64,
    /// Sanitized CDN provider ordinal. Zero means unknown or not a CDN read.
    pub cdn_provider: u32,
    /// Validated bare transport hostname for the successful source read, when known.
    pub cdn_host: Option<String>,
}

/// A source of decoded bytes for one manifest chunk.
pub trait ChunkReader: Send + Sync + 'static {
    /// The caller-defined failure returned while obtaining a chunk.
    type Error: Send + Sync + 'static;

    /// Reads the complete decoded payload described by `chunk`.
    ///
    /// Calls may overlap for different chunks. Exclusive sources must serialize internally rather
    /// than making the range stream hold its coordination lock across network or decode work.
    fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error>;

    /// Reads a chunk with truthful phase accounting where the implementation supports it.
    ///
    /// The default measures the complete operation as source time and reports no separate decode
    /// phase. This preserves useful evidence without pretending an unsupported split.
    fn read_chunk_measured(&self, chunk: &ManifestChunk) -> Result<ChunkRead, Self::Error> {
        let started = Instant::now();
        let payload = self.read_chunk(chunk)?;
        Ok(ChunkRead {
            payload,
            source_micros: started.elapsed().as_micros().try_into().unwrap_or(u64::MAX),
            decode_micros: 0,
            cdn_provider: 0,
            cdn_host: None,
        })
    }

    /// Reads one chunk under a generation-scoped cancellation signal.
    ///
    /// The default preserves source compatibility for non-transport readers. An already-cancelled call returns a
    /// zero-length marker without invoking the reader; `RangeStream` observes the token and never admits that
    /// marker. Production readers should override this method and pass the signal through every blocking source,
    /// decode, and validation phase.
    fn read_chunk_measured_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &ChunkReadCancellation,
    ) -> Result<ChunkRead, Self::Error> {
        if cancellation.is_cancelled() {
            return Ok(ChunkRead {
                payload: Vec::new(),
                source_micros: 0,
                decode_micros: 0,
                cdn_provider: 0,
                cdn_host: None,
            });
        }
        self.read_chunk_measured(chunk)
    }
}

/// Serializes a legacy mutable random-access source at the source boundary.
pub struct RandomAccessChunkReader<S>(Mutex<S>);

impl<S> RandomAccessChunkReader<S> {
    pub const fn new(source: S) -> Self {
        Self(Mutex::new(source))
    }
}

impl<S: RandomAccessSource + Send + 'static> ChunkReader for RandomAccessChunkReader<S> {
    type Error = StorageError;

    fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        self.read_chunk_measured_cancellable(chunk, &ChunkReadCancellation::new())
            .map(|read| read.payload)
    }

    fn read_chunk_measured_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &ChunkReadCancellation,
    ) -> Result<ChunkRead, Self::Error> {
        let started = Instant::now();
        let mut source = self.0.lock().map_err(|_| {
            StorageError::InvalidCheckpoint("random-access source lock is poisoned")
        })?;
        let length = usize::try_from(chunk.uncompressed_size)
            .map_err(|_| StorageError::ArithmeticOverflow)?;
        let mut bytes = vec![0_u8; length];
        let mut filled = 0_usize;
        while filled < bytes.len() {
            if cancellation.is_cancelled() {
                return Err(StorageError::Unsupported(
                    "random-access read was cancelled",
                ));
            }
            let filled_u64 = u64::try_from(filled).map_err(|_| StorageError::ArithmeticOverflow)?;
            let offset = chunk
                .offset
                .checked_add(filled_u64)
                .ok_or(StorageError::ArithmeticOverflow)?;
            let count = source.read_at(offset, &mut bytes[filled..])?;
            if count > bytes.len() - filled {
                return Err(StorageError::InvalidCheckpoint(
                    "random-access source returned too many bytes",
                ));
            }
            if count == 0 {
                return Err(StorageError::InvalidCheckpoint(
                    "random-access source ended before the chunk",
                ));
            }
            filled = filled
                .checked_add(count)
                .ok_or(StorageError::ArithmeticOverflow)?;
        }
        if cancellation.is_cancelled() {
            return Err(StorageError::Unsupported(
                "random-access read was cancelled",
            ));
        }
        Ok(ChunkRead {
            payload: bytes,
            source_micros: started.elapsed().as_micros().try_into().unwrap_or(u64::MAX),
            decode_micros: 0,
            cdn_provider: 0,
            cdn_host: None,
        })
    }
}

/// Errors produced by a range stream.
#[derive(Debug)]
pub enum RangeStreamError<E> {
    /// The stream has been explicitly closed.
    Closed,
    /// The stream has been cancelled.
    Cancelled,
    /// The requested range is not wholly inside the manifest file.
    OutOfBounds {
        offset: u64,
        length: u64,
        file_size: u64,
    },
    /// A 64-bit offset, length, counter, or conversion could not be checked.
    ArithmeticOverflow,
    /// The supplied manifest file is not a contiguous chunk layout.
    InvalidManifest(&'static str),
    /// The injected reader failed to obtain a chunk.
    ChunkRead { chunk_id: ChunkId, error: E },
    /// The reader returned a payload with a different decoded length.
    ChunkLengthMismatch {
        chunk_id: ChunkId,
        expected: u64,
        actual: u64,
    },
    /// The reader returned the expected length but not the Manifest checksum.
    ChunkChecksumMismatch {
        chunk_id: ChunkId,
        expected: u32,
        actual: u32,
    },
    /// A prefetch plan was created for an older seek generation.
    StalePrefetch {
        plan_generation: u64,
        current_generation: u64,
    },
    /// A caller supplied an invalid prefetch request.
    InvalidPrefetch(&'static str),
}

impl<E: fmt::Display> fmt::Display for RangeStreamError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => formatter.write_str("range stream is closed"),
            Self::Cancelled => formatter.write_str("range stream is cancelled"),
            Self::OutOfBounds {
                offset,
                length,
                file_size,
            } => write!(
                formatter,
                "range {offset}..{} exceeds file size {file_size}",
                offset.saturating_add(*length)
            ),
            Self::ArithmeticOverflow => formatter.write_str("range stream arithmetic overflowed"),
            Self::InvalidManifest(reason) => write!(formatter, "invalid manifest file: {reason}"),
            Self::ChunkRead { chunk_id, error } => {
                write!(formatter, "chunk {chunk_id} read failed: {error}")
            }
            Self::ChunkLengthMismatch {
                chunk_id,
                expected,
                actual,
            } => write!(
                formatter,
                "chunk {chunk_id} returned {actual} bytes, expected {expected}"
            ),
            Self::ChunkChecksumMismatch {
                chunk_id,
                expected,
                actual,
            } => write!(
                formatter,
                "chunk {chunk_id} checksum {actual:#010x}, expected {expected:#010x}"
            ),
            Self::StalePrefetch {
                plan_generation,
                current_generation,
            } => write!(
                formatter,
                "prefetch generation {plan_generation} is stale; current generation is {current_generation}"
            ),
            Self::InvalidPrefetch(reason) => write!(formatter, "invalid prefetch: {reason}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for RangeStreamError<E> {}

/// A bounded cache's counters and current occupancy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub bytes: u64,
    pub entries: u64,
}

/// Current decoded-memory accounting for one stream.
///
/// `reserved_bytes` covers declared decoded chunk sizes from before a fetch starts until the
/// resulting allocation is either discarded or atomically admitted to the LRU. The sum of cached
/// and reserved bytes never exceeds `capacity_bytes`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DecodedMemorySnapshot {
    pub capacity_bytes: u64,
    pub cached_bytes: u64,
    pub reserved_bytes: u64,
}

/// The priority attached to a prefetch request.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PrefetchPriority {
    /// Data needed by the caller's current read demand.
    Foreground,
    /// Speculative data that must not outrank foreground demand.
    Background,
}

/// One chunk request in a prefetch plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrefetchChunk {
    pub chunk_index: usize,
    pub offset: u64,
    pub length: u64,
    pub priority: PrefetchPriority,
}

/// A seek-generation-bound set of chunk requests.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrefetchPlan {
    pub generation: u64,
    pub chunks: Vec<PrefetchChunk>,
}

impl PrefetchPlan {
    /// Returns the number of planned chunk requests.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Returns whether no chunks are planned.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }
}

/// The deterministic result of executing a prefetch plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrefetchReport {
    pub generation: u64,
    pub requested_chunks: u64,
    pub loaded_chunks: u64,
    pub cache_hits: u64,
    pub stale: bool,
}

/// Configuration for a [`RangeStream`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RangeStreamConfig {
    /// Maximum total decoded bytes retained by the in-memory LRU cache.
    pub cache_capacity_bytes: u64,
}

impl Default for RangeStreamConfig {
    fn default() -> Self {
        Self {
            cache_capacity_bytes: 8 * 1024 * 1024,
        }
    }
}

/// Bounded operational counters for one stream. Durations are accumulated in microseconds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RangeStreamTelemetry {
    pub fetch_started: u64,
    pub fetch_completed: u64,
    pub fetch_failed: u64,
    pub deduplicated: u64,
    pub foreground_waits: u64,
    /// Foreground reads that consumed a completed in-flight speculative result.
    pub foreground_reused: u64,
    pub stale_completions: u64,
    /// Requests that observed generation or stream cancellation before completion.
    pub cancelled_requests: u64,
    /// Body bytes received by those cancelled requests before transport shutdown settled.
    pub cancelled_bytes: u64,
    pub fetch_micros: u64,
    pub queue_micros: u64,
    pub lock_micros: u64,
    pub decode_micros: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub cache_evictions: u64,
    /// Chunks fetched synchronously because a foreground read needed them.
    pub foreground_fetch_started: u64,
    pub foreground_fetch_completed: u64,
    pub foreground_fetch_failed: u64,
    pub foreground_fetch_micros: u64,
    pub foreground_decode_micros: u64,
}

/// One coherent foreground read observation.
#[derive(Debug)]
pub struct RangeReadResult<E> {
    pub written: usize,
    pub failure: Option<RangeStreamError<E>>,
    /// Seek generation observed when this read was admitted.
    pub generation: u64,
    /// Provider used by this read, or zero when every chunk was cache-served.
    /// For a multi-chunk read whose misses use different providers, the last actual source provider wins.
    pub cdn_provider: u32,
    /// Bare transport hostname used by the last source-backed chunk in this read, when known.
    pub cdn_host: Option<String>,
}

#[derive(Default)]
struct TelemetryCounters {
    fetch_started: AtomicU64,
    fetch_completed: AtomicU64,
    fetch_failed: AtomicU64,
    deduplicated: AtomicU64,
    foreground_waits: AtomicU64,
    foreground_reused: AtomicU64,
    stale_completions: AtomicU64,
    cancelled_requests: AtomicU64,
    cancelled_bytes: AtomicU64,
    fetch_micros: AtomicU64,
    queue_micros: AtomicU64,
    lock_micros: AtomicU64,
    decode_micros: AtomicU64,
    foreground_fetch_started: AtomicU64,
    foreground_fetch_completed: AtomicU64,
    foreground_fetch_failed: AtomicU64,
    foreground_fetch_micros: AtomicU64,
    foreground_decode_micros: AtomicU64,
}

const FETCH_QUEUED: u8 = 0;
const FETCH_RUNNING: u8 = 1;
const FETCH_FINISHED: u8 = 2;
const FETCH_CANCELLED_BEFORE_START: u8 = 3;

struct FetchSlot {
    generation: u64,
    reserved_bytes: u64,
    reservation_active: AtomicBool,
    lifecycle: AtomicU8,
    cancellation: ChunkReadCancellation,
    result: Mutex<Option<Option<LoadedChunk>>>,
    ready: Condvar,
}

impl FetchSlot {
    fn new(generation: u64, reserved_bytes: u64) -> Self {
        Self {
            generation,
            reserved_bytes,
            reservation_active: AtomicBool::new(true),
            lifecycle: AtomicU8::new(FETCH_QUEUED),
            cancellation: ChunkReadCancellation::new(),
            result: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    fn take_reservation(&self) -> Option<u64> {
        self.reservation_active
            .swap(false, Ordering::AcqRel)
            .then_some(self.reserved_bytes)
    }

    fn wait_for_result(&self, timeout: Duration) -> Option<LoadedChunk> {
        let deadline = Instant::now() + timeout;
        let mut result = self.result.lock().ok()?;
        while result.is_none() {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            if remaining.is_zero() {
                return None;
            }
            let (next, wait) = self.ready.wait_timeout(result, remaining).ok()?;
            result = next;
            if wait.timed_out() && result.is_none() {
                return None;
            }
        }
        result.as_ref()?.as_ref().cloned()
    }
}

#[derive(Default)]
struct SpeculativeState {
    in_flight: HashMap<(u64, ChunkId), Arc<FetchSlot>>,
    workers_by_generation: HashMap<u64, usize>,
}

// Filling the buffer should use the whole link: eight workers plateaued near 41 MB/s and sixteen near
// and the peak scales with in-flight fetches until the per-task cap. A rebuffer may use 32; the shared
// also runs 32 workers; the shared process lease still caps all sources at 48 active fetches.
const BASE_SPECULATIVE_WORKERS: usize = 32;
const MAX_SPECULATIVE_WORKERS: usize = 32;
// Compatibility comparison: foreground reads cancel speculative overlap immediately.
const FOREGROUND_SPECULATIVE_REUSE_TIMEOUT: Duration = Duration::ZERO;

#[derive(Clone, Copy, Debug)]
enum SpeculativeAdmission {
    Started,
    GenerationChanged,
    CacheHit,
    InFlight,
    WorkerLimit,
    MemoryBudget,
}
static NEXT_SPECULATIVE_STREAM_ID: AtomicU64 = AtomicU64::new(1);

struct Speculative<R> {
    executor_id: u64,
    reader: Arc<R>,
    cache: Arc<Mutex<LruCache>>,
    state: Mutex<SpeculativeState>,
    drained: Condvar,
    memory_available: Condvar,
    generation: AtomicU64,
    telemetry: TelemetryCounters,
    last_cdn_host: Arc<Mutex<Option<String>>>,
    closed: AtomicBool,
}

impl<R: ChunkReader> Speculative<R> {
    fn cancel_job(&self, chunk: &ManifestChunk, slot: &Arc<FetchSlot>, worker_finished: bool) {
        slot.cancellation.cancel();
        // A queued job will never enter run_job, so its accounting can be released here. Once
        // run_job starts, the reader may ignore cancellation and retain a decoded payload; keep
        // both permits until run_job's completion path returns them. The executor also calls this
        // after a worker panic, when the running job has physically exited.
        let cancelled_before_start = slot
            .lifecycle
            .compare_exchange(
                FETCH_QUEUED,
                FETCH_CANCELLED_BEFORE_START,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok();
        let exited_after_start = worker_finished
            && slot
                .lifecycle
                .compare_exchange(
                    FETCH_RUNNING,
                    FETCH_FINISHED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok();
        if cancelled_before_start || exited_after_start {
            self.release_job_accounting(chunk, slot);
        }
        if let Ok(mut result) = slot.result.lock() {
            if result.is_none() {
                *result = Some(None);
                slot.ready.notify_all();
            }
        }
    }

    fn release_job_accounting(&self, chunk: &ManifestChunk, slot: &Arc<FetchSlot>) {
        if let Ok(mut state) = self.state.lock() {
            let key = (slot.generation, chunk.id);
            let owns_slot = state
                .in_flight
                .get(&key)
                .is_some_and(|current| Arc::ptr_eq(current, slot));
            if owns_slot {
                if let Ok(mut cache) = self.cache.lock() {
                    if let Some(bytes) = slot.take_reservation() {
                        let _ = cache.release_reservation::<R::Error>(bytes);
                    }
                    state.in_flight.remove(&key);
                    if let Some(workers) = state.workers_by_generation.get_mut(&slot.generation) {
                        *workers = workers.saturating_sub(1);
                        if *workers == 0 {
                            state.workers_by_generation.remove(&slot.generation);
                        }
                    }
                    self.memory_available.notify_all();
                    self.drained.notify_all();
                }
            }
        }
    }

    fn cancel_before_generation(&self, generation: u64) {
        self.retire_slots(|job_generation| job_generation < generation);
    }

    fn cancel_all(&self) {
        self.retire_slots(|_| true);
    }

    fn retire_slots(&self, retire: impl Fn(u64) -> bool) {
        // A generation may be logically stale while its reader is still doing physical I/O or decode. Keep its
        // slot, worker permit, and decoded-memory reservation until `run_job` actually returns; otherwise a
        // non-cooperative reader lets later generations exceed this stream's hard resource bounds.
        let retired = self
            .state
            .lock()
            .map(|state| {
                state
                    .in_flight
                    .iter()
                    .filter(|((generation, _), _)| retire(*generation))
                    .map(|(_, slot)| Arc::clone(slot))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for slot in retired {
            slot.cancellation.cancel();
            if let Ok(mut result) = slot.result.lock() {
                if result.is_none() {
                    *result = Some(None);
                    slot.ready.notify_all();
                }
            }
        }
    }

    fn run_job(
        self: &Arc<Self>,
        chunk: ManifestChunk,
        generation: u64,
        slot: Arc<FetchSlot>,
        queued: Instant,
    ) {
        if slot
            .lifecycle
            .compare_exchange(
                FETCH_QUEUED,
                FETCH_RUNNING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return;
        }
        self.telemetry
            .queue_micros
            .fetch_add(elapsed_micros(queued), Ordering::Relaxed);
        let measured = (!slot.cancellation.is_cancelled())
            .then(|| {
                self.reader
                    .read_chunk_measured_cancellable(&chunk, &slot.cancellation)
                    .ok()
            })
            .flatten();
        playback_diag::emit(
            "worker_read_return",
            format_args!(
                "chunk={} offset={} generation={} measured={}",
                chunk.id,
                chunk.offset,
                generation,
                measured.is_some()
            ),
        );
        let cancelled = slot.cancellation.is_cancelled();
        if cancelled {
            self.telemetry
                .cancelled_requests
                .fetch_add(1, Ordering::Relaxed);
            self.telemetry
                .cancelled_bytes
                .fetch_add(slot.cancellation.received_bytes(), Ordering::Relaxed);
        }
        let source_host = measured.as_ref().and_then(|read| read.cdn_host.clone());
        if let Some(read) = measured.as_ref() {
            self.telemetry
                .fetch_micros
                .fetch_add(read.source_micros, Ordering::Relaxed);
            self.telemetry
                .decode_micros
                .fetch_add(read.decode_micros, Ordering::Relaxed);
        }
        let validation_started = Instant::now();
        let result = (!cancelled).then_some(measured).flatten().and_then(|read| {
            let bytes = Arc::<[u8]>::from(read.payload);
            (u64::try_from(bytes.len()).ok() == Some(chunk.uncompressed_size)
                && cache::steam_adler32(&bytes) == chunk.checksum)
                .then_some(LoadedChunk {
                    bytes,
                    cache_hit: false,
                    cdn_provider: read.cdn_provider,
                    cdn_host: read.cdn_host,
                })
        });
        self.telemetry
            .decode_micros
            .fetch_add(elapsed_micros(validation_started), Ordering::Relaxed);
        if result.is_some() {
            if let Some(host) = source_host {
                if let Ok(mut last) = self.last_cdn_host.lock() {
                    *last = Some(host);
                }
            }
            self.telemetry
                .fetch_completed
                .fetch_add(1, Ordering::Relaxed);
        } else if !cancelled {
            self.telemetry.fetch_failed.fetch_add(1, Ordering::Relaxed);
        }
        let current = !cancelled
            && generation == self.generation.load(Ordering::Acquire)
            && !self.closed.load(Ordering::Acquire);
        let state_lock_started = Instant::now();
        let state_guard = self.state.lock();
        self.telemetry
            .lock_micros
            .fetch_add(elapsed_micros(state_lock_started), Ordering::Relaxed);
        if let Ok(mut state) = state_guard {
            let cache_lock_started = Instant::now();
            let cache_guard = self.cache.lock();
            self.telemetry
                .lock_micros
                .fetch_add(elapsed_micros(cache_lock_started), Ordering::Relaxed);
            if let Ok(mut cache) = cache_guard {
                if let Some(reserved_bytes) = slot.take_reservation() {
                    if current {
                        if let Some(loaded) = result.as_ref() {
                            let commit_started = Instant::now();
                            let committed = cache.commit_reserved::<R::Error>(
                                chunk.id,
                                Arc::clone(&loaded.bytes),
                                reserved_bytes,
                            );
                            playback_diag::emit("memory_commit", format_args!("chunk={} offset={} generation={} foreground=false commit_us={} bytes={} ok={} durable=false", chunk.id, chunk.offset, generation, elapsed_micros(commit_started), reserved_bytes, committed.is_ok()));
                        } else {
                            let _ = cache.release_reservation::<R::Error>(reserved_bytes);
                        }
                    } else {
                        let _ = cache.release_reservation::<R::Error>(reserved_bytes);
                    }
                }
                let key = (generation, chunk.id);
                if state
                    .in_flight
                    .get(&key)
                    .is_some_and(|current| Arc::ptr_eq(current, &slot))
                {
                    state.in_flight.remove(&key);
                    if let Some(workers) = state.workers_by_generation.get_mut(&generation) {
                        *workers = workers.saturating_sub(1);
                        if *workers == 0 {
                            state.workers_by_generation.remove(&generation);
                        }
                    }
                }
                self.memory_available.notify_all();
                self.drained.notify_all();
            }
        }
        if !current && !cancelled {
            self.telemetry
                .stale_completions
                .fetch_add(1, Ordering::Relaxed);
        }
        let slot_lock_started = Instant::now();
        let slot_guard = slot.result.lock();
        self.telemetry
            .lock_micros
            .fetch_add(elapsed_micros(slot_lock_started), Ordering::Relaxed);
        if let Ok(mut value) = slot_guard {
            *value = Some(result);
            slot.ready.notify_all();
        }
        slot.lifecycle.store(FETCH_FINISHED, Ordering::Release);
    }
}

/// A synchronous random-access stream over one [`ManifestFile`] with nonblocking bounded speculation.
pub struct RangeStream<R> {
    file: ManifestFile,
    reader: Arc<R>,
    cache: Arc<Mutex<LruCache>>,
    speculative: Arc<Speculative<R>>,
    generation: AtomicU64,
    generation_transition: Mutex<()>,
    generation_cancellation: Mutex<(u64, ChunkReadCancellation)>,
    playback_planner: Mutex<AdaptiveBufferPlanner>,
    playback_snapshot: Mutex<PlaybackBufferSnapshot>,
    last_cdn_host: Arc<Mutex<Option<String>>>,
    closed: AtomicBool,
    cancelled: AtomicBool,
    metrics: Mutex<StreamMetrics>,
}

impl<R: ChunkReader> RangeStream<R> {
    /// Creates a stream with an explicit byte capacity for its read-through LRU cache.
    pub fn new(
        file: ManifestFile,
        reader: R,
        cache_capacity_bytes: u64,
    ) -> Result<Self, RangeStreamError<R::Error>> {
        Self::with_config(
            file,
            reader,
            RangeStreamConfig {
                cache_capacity_bytes,
            },
        )
    }

    /// Creates a stream using [`RangeStreamConfig`].
    pub fn with_config(
        mut file: ManifestFile,
        reader: R,
        config: RangeStreamConfig,
    ) -> Result<Self, RangeStreamError<R::Error>> {
        // The order a manifest lists a file's chunks in is not part of the format. The decode preflight accepts
        // any listing that covers the file exactly once - a live manifest states a file's chunks as a rotation
        // of the offset order - and the download plan was taught the same thing after a device reading. A read
        // walks the chunks to find the ones its range overlaps, so this stream keeps them in offset order:
        // requiring the listing order made a manifest the earlier stages had already accepted unstreamable,
        // and it is also what makes the coverage check below mean what it says.
        file.chunks.sort_by_key(|chunk| chunk.offset);
        validate_file(&file)?;
        let min_playback_window = config.cache_capacity_bytes.clamp(1, 8 * 1024 * 1024);
        let max_playback_window = config
            .cache_capacity_bytes
            .min(64 * 1024 * 1024)
            .max(min_playback_window);
        let playback_planner = AdaptiveBufferPlanner::new(BufferPlannerConfig {
            min_window_bytes: min_playback_window,
            max_window_bytes: max_playback_window,
            target_buffer_millis: 15_000,
        })
        .map_err(|_| RangeStreamError::InvalidPrefetch("invalid playback buffer bounds"))?;
        let reader = Arc::new(reader);
        let cache = Arc::new(Mutex::new(LruCache::new(config.cache_capacity_bytes)));
        let last_cdn_host = Arc::new(Mutex::new(None));
        let speculative = Arc::new(Speculative {
            executor_id: NEXT_SPECULATIVE_STREAM_ID.fetch_add(1, Ordering::Relaxed),
            reader: Arc::clone(&reader),
            cache: Arc::clone(&cache),
            state: Mutex::new(SpeculativeState::default()),
            drained: Condvar::new(),
            memory_available: Condvar::new(),
            generation: AtomicU64::new(0),
            telemetry: TelemetryCounters::default(),
            last_cdn_host: Arc::clone(&last_cdn_host),
            closed: AtomicBool::new(false),
        });
        Ok(Self {
            file,
            reader,
            cache,
            speculative,
            generation: AtomicU64::new(0),
            generation_transition: Mutex::new(()),
            generation_cancellation: Mutex::new((0, ChunkReadCancellation::new())),
            playback_planner: Mutex::new(playback_planner),
            playback_snapshot: Mutex::new(PlaybackBufferSnapshot::default()),
            last_cdn_host,
            closed: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            metrics: Mutex::new(StreamMetrics::default()),
        })
    }

    /// Returns the manifest file owned by this stream.
    pub fn file(&self) -> &ManifestFile {
        &self.file
    }

    /// Returns the last validated successful bare transport hostname, including speculative fetches.
    pub fn current_cdn_host(&self) -> Option<String> {
        self.last_cdn_host.lock().ok().and_then(|host| host.clone())
    }

    /// Reads exactly the requested range into `destination`.
    ///
    /// A valid empty destination returns zero.  Non-empty ranges must be wholly within the file;
    /// short reads are represented as errors rather than silently returning a partial range.
    pub fn read_at(
        &self,
        offset: u64,
        destination: &mut [u8],
    ) -> Result<usize, RangeStreamError<R::Error>> {
        let result = self.read_at_ex(offset, destination);
        match result.failure {
            Some(error) => Err(error),
            None => Ok(result.written),
        }
    }

    /// Reads a range and returns bytes written, failure, admission generation, and actual source provider.
    /// For multi-chunk reads the last non-cache source provider is reported deterministically.
    pub fn read_at_ex(&self, offset: u64, destination: &mut [u8]) -> RangeReadResult<R::Error> {
        let generation = self.generation.load(Ordering::Acquire);
        let mut written = 0_usize;
        let mut cdn_provider = 0_u32;
        let mut cdn_host = None;
        let outcome = (|| {
            self.ensure_open()?;
            let length = u64::try_from(destination.len())
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            let end = checked_range_end(offset, length)?;
            if end > self.file.size {
                return Err(RangeStreamError::OutOfBounds {
                    offset,
                    length,
                    file_size: self.file.size,
                });
            }
            if destination.is_empty() {
                return Ok(());
            }

            for chunk_index in self.chunk_indices(offset, end)? {
                let chunk = self.file.chunks[chunk_index].clone();
                let loaded = self.load_chunk(&chunk, generation)?;
                if loaded.cdn_provider != 0 {
                    cdn_provider = loaded.cdn_provider;
                    cdn_host = loaded.cdn_host.clone();
                }
                let chunk_end = chunk
                    .offset
                    .checked_add(chunk.uncompressed_size)
                    .ok_or(RangeStreamError::ArithmeticOverflow)?;
                let copy_start = offset.max(chunk.offset);
                let copy_end = end.min(chunk_end);
                let copy_length = copy_end
                    .checked_sub(copy_start)
                    .ok_or(RangeStreamError::ArithmeticOverflow)?;
                let source_start = usize::try_from(copy_start - chunk.offset)
                    .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
                let copy_length = usize::try_from(copy_length)
                    .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
                let destination_end = written
                    .checked_add(copy_length)
                    .ok_or(RangeStreamError::ArithmeticOverflow)?;
                let source_end = source_start
                    .checked_add(copy_length)
                    .ok_or(RangeStreamError::ArithmeticOverflow)?;
                destination[written..destination_end]
                    .copy_from_slice(&loaded.bytes[source_start..source_end]);
                written = destination_end;
            }
            if written != destination.len() {
                return Err(RangeStreamError::InvalidManifest(
                    "range was not covered by manifest chunks",
                ));
            }
            Ok(())
        })();
        RangeReadResult {
            written,
            failure: outcome.err(),
            generation,
            cdn_provider,
            cdn_host,
        }
    }

    /// Builds a background prefetch plan for a byte range.
    pub fn prefetch_plan(
        &self,
        offset: u64,
        length: u64,
    ) -> Result<PrefetchPlan, RangeStreamError<R::Error>> {
        self.prefetch_plan_with_priority(offset, length, PrefetchPriority::Background)
    }

    /// Builds a prefetch plan with explicit foreground/background priority metadata.
    pub fn prefetch_plan_with_priority(
        &self,
        offset: u64,
        length: u64,
        priority: PrefetchPriority,
    ) -> Result<PrefetchPlan, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        let end = checked_range_end(offset, length)?;
        if end > self.file.size {
            return Err(RangeStreamError::OutOfBounds {
                offset,
                length,
                file_size: self.file.size,
            });
        }
        let chunks = self
            .chunk_indices(offset, end)?
            .map(|chunk_index| {
                let chunk = &self.file.chunks[chunk_index];
                PrefetchChunk {
                    chunk_index,
                    offset: chunk.offset,
                    length: chunk.uncompressed_size,
                    priority,
                }
            })
            .collect();
        Ok(PrefetchPlan {
            generation: self.generation.load(Ordering::Acquire),
            chunks,
        })
    }

    /// Builds one deterministic, chunk-deduplicated head/tail/contiguous startup plan.
    pub fn initial_prefetch_plan(
        &self,
        initial: InitialPrefetch,
    ) -> Result<PrefetchPlan, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        let contiguous_end =
            checked_range_end(initial.contiguous_offset, initial.contiguous_bytes)?;
        if initial.head_bytes > self.file.size
            || initial.tail_bytes > self.file.size
            || contiguous_end > self.file.size
        {
            return Err(RangeStreamError::OutOfBounds {
                offset: initial.contiguous_offset,
                length: initial.contiguous_bytes,
                file_size: self.file.size,
            });
        }
        let tail_offset = self
            .file
            .size
            .checked_sub(initial.tail_bytes)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        let mut chunks = BTreeMap::new();
        for (offset, end) in [
            (0, initial.head_bytes),
            (tail_offset, self.file.size),
            (initial.contiguous_offset, contiguous_end),
        ] {
            for chunk_index in self.chunk_indices(offset, end)? {
                let chunk = &self.file.chunks[chunk_index];
                chunks.entry(chunk_index).or_insert(PrefetchChunk {
                    chunk_index,
                    offset: chunk.offset,
                    length: chunk.uncompressed_size,
                    priority: PrefetchPriority::Background,
                });
            }
        }
        Ok(PrefetchPlan {
            generation: self.generation.load(Ordering::Acquire),
            chunks: chunks.into_values().collect(),
        })
    }

    /// Plans every chunk not yet durably committed by complete-file cache mode.
    pub fn complete_file_cache_plan(
        &self,
        state: &CompleteFileCacheState,
    ) -> Result<PrefetchPlan, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        if !state.matches(&self.file) {
            return Err(RangeStreamError::InvalidPrefetch(
                "complete-file state belongs to another file",
            ));
        }
        let mut chunks = Vec::new();
        for (chunk_index, chunk) in self.file.chunks.iter().enumerate() {
            match state.is_committed(chunk_index) {
                Some(true) => {}
                Some(false) => chunks.push(PrefetchChunk {
                    chunk_index,
                    offset: chunk.offset,
                    length: chunk.uncompressed_size,
                    priority: PrefetchPriority::Background,
                }),
                None => {
                    return Err(RangeStreamError::InvalidPrefetch(
                        "complete-file state has a different chunk count",
                    ))
                }
            }
        }
        Ok(PrefetchPlan {
            generation: self.generation.load(Ordering::Acquire),
            chunks,
        })
    }

    /// Builds and immediately executes a priority-tagged prefetch plan.
    pub fn prefetch_range(
        &mut self,
        offset: u64,
        length: u64,
        priority: PrefetchPriority,
    ) -> Result<PrefetchReport, RangeStreamError<R::Error>> {
        let plan = self.prefetch_plan_with_priority(offset, length, priority)?;
        self.prefetch(&plan)
    }

    /// Executes a plan, loading complete missing chunks into the read-through cache.
    ///
    /// Foreground requests are processed before background requests.  A plan from an earlier seek
    /// generation is invalidated without calling the injected reader.
    pub fn prefetch(
        &mut self,
        plan: &PrefetchPlan,
    ) -> Result<PrefetchReport, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        if plan.generation != self.generation.load(Ordering::Acquire) {
            return Ok(PrefetchReport {
                generation: plan.generation,
                requested_chunks: 0,
                loaded_chunks: 0,
                cache_hits: 0,
                stale: true,
            });
        }

        let mut order: Vec<usize> = (0..plan.chunks.len()).collect();
        order.sort_by_key(|index| (plan.chunks[*index].priority, *index));
        let mut report = PrefetchReport {
            generation: self.generation.load(Ordering::Acquire),
            requested_chunks: 0,
            loaded_chunks: 0,
            cache_hits: 0,
            stale: false,
        };
        for request_index in order {
            if plan.generation != self.generation.load(Ordering::Acquire) {
                report.stale = true;
                break;
            }
            let request =
                plan.chunks
                    .get(request_index)
                    .ok_or(RangeStreamError::InvalidPrefetch(
                        "request index is missing",
                    ))?;
            let chunk = self.file.chunks.get(request.chunk_index).ok_or(
                RangeStreamError::InvalidPrefetch("chunk index is outside the manifest"),
            )?;
            if chunk.offset != request.offset || chunk.uncompressed_size != request.length {
                return Err(RangeStreamError::InvalidPrefetch(
                    "request metadata does not match the manifest",
                ));
            }
            let chunk = chunk.clone();
            let loaded = self.load_chunk(&chunk, plan.generation)?;
            report.requested_chunks = report
                .requested_chunks
                .checked_add(1)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            if loaded.cache_hit {
                report.cache_hits = report
                    .cache_hits
                    .checked_add(1)
                    .ok_or(RangeStreamError::ArithmeticOverflow)?;
            } else {
                report.loaded_chunks = report
                    .loaded_chunks
                    .checked_add(1)
                    .ok_or(RangeStreamError::ArithmeticOverflow)?;
            }
        }
        Ok(report)
    }

    /// Publishes the player's logical byte demand and returns without waiting for network or decode.
    ///
    /// Normal cursor progress stays in the current generation; explicit seek/cancel advances the generation
    /// atomically. The speculative window and shared LRU are capped by this stream's cache byte capacity, and
    /// this method never enters complete-file cache mode or writes durable state.
    pub fn update_playback_demand(
        &self,
        demand: PlaybackDemand,
    ) -> Result<PlaybackBufferSnapshot, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        // A demand must publish against one stable seek generation. Holding the same gate as seek/cancel keeps an
        // older demand from overwriting the new-generation snapshot after a concurrent seek completes.
        let _transition = self
            .generation_transition
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        self.ensure_open()?;
        // Normal playback advances this position on every observation. Only an explicit seek/cancel
        // advances the generation; treating cursor progress as a seek would discard useful lookahead.
        let generation = self.generation.load(Ordering::Acquire);
        let window = self
            .playback_planner
            .lock()
            .map_err(|_| RangeStreamError::InvalidPrefetch("playback planner lock is poisoned"))?
            .plan(self.file.size, demand)
            .map_err(|error| match error {
                PlaybackPlanError::OutOfBounds => RangeStreamError::OutOfBounds {
                    offset: demand.position,
                    length: 0,
                    file_size: self.file.size,
                },
                PlaybackPlanError::ArithmeticOverflow => RangeStreamError::ArithmeticOverflow,
                PlaybackPlanError::InvalidBounds => {
                    RangeStreamError::InvalidPrefetch("invalid playback demand")
                }
            })?;
        let plan = self.prefetch_plan(window.offset, window.length)?;
        // The Android adapter's throughput hint is playback consumption rather than transport capacity. The
        // stream now shares the complete-download active-fetch budget; decoded-memory admission remains the
        // separate limiter that prevents the rolling playback cache from exceeding its capacity.
        let worker_limit = if demand.rebuffered {
            MAX_SPECULATIVE_WORKERS
        } else {
            BASE_SPECULATIVE_WORKERS
        };
        let planned_chunks = plan.chunks.len();
        let memory_before = self.decoded_memory_snapshot();
        let workers_before = self
            .speculative
            .state
            .lock()
            .map(|state| state.workers_by_generation.values().copied().sum::<usize>())
            .unwrap_or_default();
        let mut started = 0_usize;
        // Preserve the plan prefix while admitting farther speculative chunks. If the window spans one
        // more chunk than the cache can hold because the cursor is unaligned, the tail must skip admission
        // rather than evicting an unread chunk at the cursor. The prefix advances with the plan, so a later
        // cursor naturally makes the old prefix evictable again.
        let mut protected_prefix = HashSet::new();
        let mut skip_worker_limit = 0_usize;
        let mut skip_foreground_chunk = 0_usize;
        let mut skip_generation = 0_usize;
        let mut skip_cache_hit = 0_usize;
        let mut skip_inflight = 0_usize;
        let mut skip_memory_budget = 0_usize;
        for request in plan.chunks {
            let candidate = self.file.chunks[request.chunk_index].clone();
            protected_prefix.insert(candidate.id);
            if started >= worker_limit {
                skip_worker_limit += 1;
                crate::playback_diag::emit("plan_candidate", format_args!("generation={} chunk={} offset={} bytes={} result=skip reason=worker_limit started={} worker_limit={}", generation, candidate.id, candidate.offset, candidate.uncompressed_size, started, worker_limit));
                continue;
            }
            // The first unbuffered chunk is the foreground critical block. Let read_at fetch it directly instead
            // of making the foreground reader wait behind an ordinary speculative job for the same chunk.
            if demand.buffered_bytes == 0
                && request.offset <= demand.position
                && demand.position < request.offset.saturating_add(request.length)
            {
                skip_foreground_chunk += 1;
                crate::playback_diag::emit("plan_candidate", format_args!("generation={} chunk={} offset={} bytes={} result=skip reason=foreground_critical_chunk", generation, candidate.id, candidate.offset, candidate.uncompressed_size));
                continue;
            }
            let outcome = self.start_speculative(
                candidate.clone(),
                generation,
                worker_limit,
                &protected_prefix,
            )?;
            match outcome {
                SpeculativeAdmission::Started => started += 1,
                SpeculativeAdmission::GenerationChanged => skip_generation += 1,
                SpeculativeAdmission::CacheHit => skip_cache_hit += 1,
                SpeculativeAdmission::InFlight => skip_inflight += 1,
                SpeculativeAdmission::WorkerLimit => skip_worker_limit += 1,
                SpeculativeAdmission::MemoryBudget => skip_memory_budget += 1,
            }
            crate::playback_diag::emit(
                "plan_candidate",
                format_args!(
                    "generation={} chunk={} offset={} bytes={} result={:?}",
                    generation,
                    candidate.id,
                    candidate.offset,
                    candidate.uncompressed_size,
                    outcome
                ),
            );
        }
        let memory_after = self.decoded_memory_snapshot();
        crate::playback_diag::emit(
            "demand_plan",
            format_args!(
                "generation={} position={} buffered_bytes={} throughput_bps={} bitrate_bps={} rebuffered={} window_target={} window_offset={} window_length={} planned_chunks={} started={} worker_limit={} workers_before={} skip_worker_limit={} skip_foreground_chunk={} skip_generation={} skip_cache_hit={} skip_inflight={} skip_memory_budget={} memory_capacity={} memory_cached_before={} memory_reserved_before={} memory_cached_after={} memory_reserved_after={}",
                generation,
                demand.position,
                demand.buffered_bytes,
                demand.throughput_bytes_per_second,
                demand.bitrate_bits_per_second,
                demand.rebuffered,
                window.target_bytes,
                window.offset,
                window.length,
                planned_chunks,
                started,
                worker_limit,
                workers_before,
                skip_worker_limit,
                skip_foreground_chunk,
                skip_generation,
                skip_cache_hit,
                skip_inflight,
                skip_memory_budget,
                memory_after.capacity_bytes,
                memory_before.cached_bytes,
                memory_before.reserved_bytes,
                memory_after.cached_bytes,
                memory_after.reserved_bytes,
            ),
        );
        let cached_bytes = self.cache_stats().bytes;
        let contiguous_cached_bytes = self.contiguous_cached_bytes(demand.position);
        let snapshot = PlaybackBufferSnapshot {
            position: demand.position,
            target_bytes: window.target_bytes,
            prefetch_offset: window.offset,
            prefetch_bytes: window.length,
            generation,
            cached_bytes,
            contiguous_cached_bytes,
            cancelled: false,
        };
        *self.playback_snapshot.lock().map_err(|_| {
            RangeStreamError::InvalidPrefetch("playback snapshot lock is poisoned")
        })? = snapshot;
        Ok(snapshot)
    }

    /// Cancels the current rolling prefetch generation without closing the readable stream.
    pub fn cancel_playback_demand(&self) -> Result<(), RangeStreamError<R::Error>> {
        self.ensure_open()?;
        let _transition = self
            .generation_transition
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        self.ensure_open()?;
        let generation = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .checked_add(1)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        self.speculative
            .generation
            .store(generation, Ordering::Release);
        self.replace_generation_cancellation(generation)?;
        self.speculative.cancel_before_generation(generation);
        executor::cancel_before_generation(self.speculative.executor_id, generation);
        let mut snapshot = self
            .playback_snapshot
            .lock()
            .map_err(|_| RangeStreamError::InvalidPrefetch("playback snapshot lock is poisoned"))?;
        snapshot.generation = generation;
        snapshot.prefetch_bytes = 0;
        snapshot.cancelled = true;
        Ok(())
    }

    /// Returns the last playback-demand observation and current bounded cache occupancy.
    pub fn buffer_snapshot(&self) -> PlaybackBufferSnapshot {
        let snapshot = self
            .playback_snapshot
            .lock()
            .map(|value| *value)
            .unwrap_or_default();
        PlaybackBufferSnapshot {
            cached_bytes: self.cache_stats().bytes,
            contiguous_cached_bytes: self.contiguous_cached_bytes(snapshot.position),
            ..snapshot
        }
    }

    fn contiguous_cached_bytes(&self, position: u64) -> u64 {
        // Chunks are validated and sorted by offset at construction. Find the first chunk whose end is after
        // the cursor before taking the cache mutex, so a late playback cursor does not scan the whole manifest
        // while excluding foreground reads and speculative completions from the cache.
        let first = self.file.chunks.partition_point(|chunk| {
            chunk
                .offset
                .checked_add(chunk.uncompressed_size)
                .is_some_and(|end| end <= position)
        });
        let Ok(cache) = self.cache.lock() else {
            return 0;
        };
        let mut cursor = position;
        for chunk in &self.file.chunks[first..] {
            let Some(end) = chunk.offset.checked_add(chunk.uncompressed_size) else {
                return 0;
            };
            if chunk.offset > cursor || !cache.entries.contains_key(&chunk.id) {
                break;
            }
            cursor = end;
        }
        cursor.saturating_sub(position)
    }

    /// Advances the seek generation and atomically invalidates older speculative work.
    pub fn seek(&self, offset: u64) -> Result<u64, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        if offset > self.file.size {
            return Err(RangeStreamError::OutOfBounds {
                offset,
                length: 0,
                file_size: self.file.size,
            });
        }
        let _transition = self
            .generation_transition
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        self.ensure_open()?;
        let generation = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .checked_add(1)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        self.speculative
            .generation
            .store(generation, Ordering::Release);
        self.replace_generation_cancellation(generation)?;
        self.speculative.cancel_before_generation(generation);
        executor::cancel_before_generation(self.speculative.executor_id, generation);
        self.metrics
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?
            .add_seek()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        Ok(generation)
    }

    fn replace_generation_cancellation(
        &self,
        generation: u64,
    ) -> Result<(), RangeStreamError<R::Error>> {
        let mut current = self
            .generation_cancellation
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        current.1.cancel();
        *current = (generation, ChunkReadCancellation::new());
        Ok(())
    }

    pub fn seek_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn cache_stats(&self) -> CacheStats {
        self.cache
            .lock()
            .map(|cache| cache.stats())
            .unwrap_or_default()
    }

    /// Returns strict decoded-memory accounting for the shared LRU and active fetch reservations.
    pub fn decoded_memory_snapshot(&self) -> DecodedMemorySnapshot {
        self.cache
            .lock()
            .map(|cache| cache.memory_snapshot())
            .unwrap_or_default()
    }

    /// Reports whether a speculative worker still retains this stream's reader or decoded state.
    pub fn has_active_workers(&self) -> bool {
        self.speculative
            .state
            .lock()
            .map(|state| {
                state
                    .workers_by_generation
                    .values()
                    .any(|workers| *workers != 0)
            })
            .unwrap_or(true)
    }

    pub fn record_rebuffer(&self) -> Result<(), RangeStreamError<R::Error>> {
        self.ensure_open()?;
        self.metrics
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?
            .record_rebuffer()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)
    }

    pub fn metrics(&self) -> StreamMetrics {
        self.metrics.lock().map(|value| *value).unwrap_or_default()
    }

    pub fn telemetry(&self) -> RangeStreamTelemetry {
        let t = &self.speculative.telemetry;
        let cache = self.cache_stats();
        RangeStreamTelemetry {
            fetch_started: t.fetch_started.load(Ordering::Relaxed),
            fetch_completed: t.fetch_completed.load(Ordering::Relaxed),
            fetch_failed: t.fetch_failed.load(Ordering::Relaxed),
            deduplicated: t.deduplicated.load(Ordering::Relaxed),
            foreground_waits: t.foreground_waits.load(Ordering::Relaxed),
            foreground_reused: t.foreground_reused.load(Ordering::Relaxed),
            stale_completions: t.stale_completions.load(Ordering::Relaxed),
            cancelled_requests: t.cancelled_requests.load(Ordering::Relaxed),
            cancelled_bytes: t.cancelled_bytes.load(Ordering::Relaxed),
            fetch_micros: t.fetch_micros.load(Ordering::Relaxed),
            queue_micros: t.queue_micros.load(Ordering::Relaxed),
            lock_micros: t.lock_micros.load(Ordering::Relaxed),
            decode_micros: t.decode_micros.load(Ordering::Relaxed),
            cache_hits: cache.hits,
            cache_misses: cache.misses,
            cache_evictions: cache.evictions,
            foreground_fetch_started: t.foreground_fetch_started.load(Ordering::Relaxed),
            foreground_fetch_completed: t.foreground_fetch_completed.load(Ordering::Relaxed),
            foreground_fetch_failed: t.foreground_fetch_failed.load(Ordering::Relaxed),
            foreground_fetch_micros: t.foreground_fetch_micros.load(Ordering::Relaxed),
            foreground_decode_micros: t.foreground_decode_micros.load(Ordering::Relaxed),
        }
    }

    pub fn cancel(&self) -> bool {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return false;
        }
        let _transition = self
            .generation_transition
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Ok(current) = self.generation_cancellation.lock() {
            current.1.cancel();
        }
        self.speculative.cancel_all();
        executor::close_stream(self.speculative.executor_id);
        true
    }

    pub fn close(&self) -> bool {
        if self.closed.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.cancelled.store(true, Ordering::Release);
        self.speculative.closed.store(true, Ordering::Release);
        let _transition = self
            .generation_transition
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Ok(current) = self.generation_cancellation.lock() {
            current.1.cancel();
        }
        self.speculative.cancel_all();
        // Queued jobs have not acquired source or decode resources. Remove them immediately so their
        // decoded reservations cannot survive close behind unrelated process-wide work.
        executor::close_stream(self.speculative.executor_id);
        // Give cooperative readers a bounded opportunity to finish. A worker that outlives this wait
        // retains the shared reader/cache state itself and is fenced from cache admission by `closed`.
        if let Ok(state) = self.speculative.state.lock() {
            let _ = self.speculative.drained.wait_timeout_while(
                state,
                Duration::from_millis(100),
                |state| {
                    state
                        .workers_by_generation
                        .values()
                        .any(|workers| *workers != 0)
                },
            );
        }
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
        true
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn ensure_open(&self) -> Result<(), RangeStreamError<R::Error>> {
        if self.is_closed() {
            Err(RangeStreamError::Closed)
        } else if self.is_cancelled() {
            Err(RangeStreamError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn chunk_indices(
        &self,
        offset: u64,
        end: u64,
    ) -> Result<Range<usize>, RangeStreamError<R::Error>> {
        if offset == end {
            return Ok(0..0);
        }
        let first = self.file.chunks.partition_point(|chunk| {
            chunk.offset.saturating_add(chunk.uncompressed_size) <= offset
        });
        let relative_last = self.file.chunks[first..].partition_point(|chunk| chunk.offset < end);
        Ok(first
            ..first
                .checked_add(relative_last)
                .ok_or(RangeStreamError::ArithmeticOverflow)?)
    }

    fn start_speculative(
        &self,
        chunk: ManifestChunk,
        generation: u64,
        worker_limit: usize,
        protected_prefix: &HashSet<ChunkId>,
    ) -> Result<SpeculativeAdmission, RangeStreamError<R::Error>> {
        let slot = Arc::new(FetchSlot::new(generation, chunk.uncompressed_size));
        {
            // Admission and completion always take state before cache. Keeping the cache check,
            // decoded-budget reservation, worker permit, and in-flight insertion in one critical
            // section prevents a completed chunk from being restarted between cache commit and
            // in-flight removal.
            let mut state = self
                .speculative
                .state
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            if generation != self.generation.load(Ordering::Acquire) {
                return Ok(SpeculativeAdmission::GenerationChanged);
            }
            let mut cache = self
                .cache
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            if cache.entries.contains_key(&chunk.id) {
                return Ok(SpeculativeAdmission::CacheHit);
            }
            let key = (generation, chunk.id);
            if state.in_flight.contains_key(&key) {
                self.speculative
                    .telemetry
                    .deduplicated
                    .fetch_add(1, Ordering::Relaxed);
                return Ok(SpeculativeAdmission::InFlight);
            }
            if state
                .workers_by_generation
                .values()
                .try_fold(0_usize, |total, workers| total.checked_add(*workers))
                .ok_or(RangeStreamError::ArithmeticOverflow)?
                >= worker_limit
            {
                return Ok(SpeculativeAdmission::WorkerLimit);
            }
            // Reserve the declared decoded allocation before starting work. Speculation is optional,
            // so insufficient budget simply skips this chunk rather than exceeding the hard cap.
            if !cache
                .try_reserve_preserving::<R::Error>(chunk.uncompressed_size, protected_prefix)?
            {
                crate::playback_diag::emit("admission_skip", format_args!("reason=memory_budget chunk={} offset={} chunk_bytes={} capacity={} cached={} reserved={} workers={}", chunk.id, chunk.offset, chunk.uncompressed_size, cache.capacity_bytes, cache.bytes, cache.reserved_bytes, state.workers_by_generation.values().sum::<usize>()));
                return Ok(SpeculativeAdmission::MemoryBudget);
            }
            *state.workers_by_generation.entry(generation).or_default() += 1;
            state
                .in_flight
                .insert((generation, chunk.id), Arc::clone(&slot));
        }
        self.speculative
            .telemetry
            .fetch_started
            .fetch_add(1, Ordering::Relaxed);
        let stream_id = self.speculative.executor_id;
        let queued = Instant::now();
        let run_shared = Arc::clone(&self.speculative);
        let run_chunk = chunk.clone();
        let run_slot = Arc::clone(&slot);
        let cancel_shared = Arc::clone(&self.speculative);
        executor::submit(
            stream_id,
            generation,
            Box::new(move || run_shared.run_job(run_chunk, generation, run_slot, queued)),
            Box::new(move || cancel_shared.cancel_job(&chunk, &slot, true)),
        );
        Ok(SpeculativeAdmission::Started)
    }

    fn load_chunk(
        &self,
        chunk: &ManifestChunk,
        generation: u64,
    ) -> Result<LoadedChunk, RangeStreamError<R::Error>> {
        let cancellation = {
            let current = self
                .generation_cancellation
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            if current.0 != generation {
                return Err(RangeStreamError::Cancelled);
            }
            ChunkReadCancellation::child(&current.1)
        };
        if generation != self.generation.load(Ordering::Acquire) {
            return Err(RangeStreamError::Cancelled);
        }
        if let Some(bytes) = self
            .cache
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?
            .get(&chunk.id)?
        {
            if cancellation.is_cancelled() || generation != self.generation.load(Ordering::Acquire)
            {
                return Err(RangeStreamError::Cancelled);
            }
            return Ok(LoadedChunk {
                bytes,
                cache_hit: true,
                cdn_provider: 0,
                cdn_host: None,
            });
        }
        let slot = self
            .speculative
            .state
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?
            .in_flight
            .get(&(generation, chunk.id))
            .cloned();
        if let Some(slot) = slot {
            if !FOREGROUND_SPECULATIVE_REUSE_TIMEOUT.is_zero() {
                self.speculative
                    .telemetry
                    .foreground_waits
                    .fetch_add(1, Ordering::Relaxed);
            }
            let wait_started = Instant::now();
            let waited = slot.wait_for_result(FOREGROUND_SPECULATIVE_REUSE_TIMEOUT);
            playback_diag::emit(
                "foreground_slot_wait",
                format_args!(
                    "chunk={} offset={} generation={} wait_us={} reused={}",
                    chunk.id,
                    chunk.offset,
                    generation,
                    elapsed_micros(wait_started),
                    waited.is_some()
                ),
            );
            if let Some(loaded) = waited {
                if generation != self.generation.load(Ordering::Acquire) {
                    return Err(RangeStreamError::Cancelled);
                }
                self.speculative
                    .telemetry
                    .deduplicated
                    .fetch_add(1, Ordering::Relaxed);
                self.speculative
                    .telemetry
                    .foreground_reused
                    .fetch_add(1, Ordering::Relaxed);
                return Ok(loaded);
            }
            // Do not let an optional slow fetch stall playback indefinitely. After the bounded reuse
            // window, cancel it and continue with the foreground request's own read budget.
            self.speculative.cancel_job(chunk, &slot, false);
            self.speculative
                .telemetry
                .deduplicated
                .fetch_add(1, Ordering::Relaxed);
            if let Some(bytes) = self
                .cache
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                .get(&chunk.id)?
            {
                return Ok(LoadedChunk {
                    bytes,
                    cache_hit: true,
                    cdn_provider: 0,
                    cdn_host: None,
                });
            }
        }
        // Foreground does not consume a speculative-worker permit. It does reserve the declared decoded
        // allocation, waiting for optional speculation to relinquish budget rather than exceeding the cap.
        let memory_wait_started = Instant::now();
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        // A foreground miss must not evict the immediately following unread chunk. Keep the
        // nearest whole-chunk prefix that fits beside this allocation; consumed chunks and the
        // far tail remain evictable. This also covers a cache filled before the current demand.
        let mut protected_prefix = HashSet::new();
        let mut protected_bytes = chunk.uncompressed_size;
        let next = self
            .file
            .chunks
            .partition_point(|candidate| candidate.offset <= chunk.offset);
        for candidate in &self.file.chunks[next..] {
            let Some(total) = protected_bytes.checked_add(candidate.uncompressed_size) else {
                break;
            };
            if total > cache.capacity_bytes {
                break;
            }
            protected_bytes = total;
            protected_prefix.insert(candidate.id);
        }
        while !cache
            .try_reserve_preserving::<R::Error>(chunk.uncompressed_size, &protected_prefix)?
        {
            if chunk.uncompressed_size > cache.capacity_bytes || cache.capacity_bytes == 0 {
                return Err(RangeStreamError::InvalidPrefetch(
                    "decoded chunk exceeds the stream memory budget",
                ));
            }
            cache = self
                .speculative
                .memory_available
                .wait_timeout(cache, Duration::from_millis(10))
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                .0;
            self.ensure_open()?;
        }
        drop(cache);
        playback_diag::emit(
            "foreground_memory_wait",
            format_args!(
                "chunk={} offset={} generation={} wait_us={}",
                chunk.id,
                chunk.offset,
                generation,
                elapsed_micros(memory_wait_started)
            ),
        );
        self.speculative
            .telemetry
            .foreground_fetch_started
            .fetch_add(1, Ordering::Relaxed);
        if cancellation.is_cancelled() {
            self.cache
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                .release_reservation::<R::Error>(chunk.uncompressed_size)?;
            self.speculative.memory_available.notify_all();
            return Err(RangeStreamError::Cancelled);
        }
        let read = self
            .reader
            .read_chunk_measured_cancellable(chunk, &cancellation);
        let (bytes, cdn_provider, cdn_host): (Arc<[u8]>, u32, Option<String>) = match read {
            Ok(read) => {
                self.speculative
                    .telemetry
                    .foreground_fetch_completed
                    .fetch_add(1, Ordering::Relaxed);
                self.speculative
                    .telemetry
                    .foreground_fetch_micros
                    .fetch_add(read.source_micros, Ordering::Relaxed);
                self.speculative
                    .telemetry
                    .foreground_decode_micros
                    .fetch_add(read.decode_micros, Ordering::Relaxed);
                (read.payload.into(), read.cdn_provider, read.cdn_host)
            }
            Err(error) => {
                let cancelled = cancellation.is_cancelled();
                if cancelled {
                    self.speculative
                        .telemetry
                        .cancelled_requests
                        .fetch_add(1, Ordering::Relaxed);
                    self.speculative
                        .telemetry
                        .cancelled_bytes
                        .fetch_add(cancellation.received_bytes(), Ordering::Relaxed);
                } else {
                    self.speculative
                        .telemetry
                        .foreground_fetch_failed
                        .fetch_add(1, Ordering::Relaxed);
                }
                self.cache
                    .lock()
                    .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                    .release_reservation::<R::Error>(chunk.uncompressed_size)?;
                self.speculative.memory_available.notify_all();
                if cancelled {
                    return Err(RangeStreamError::Cancelled);
                }
                return Err(RangeStreamError::ChunkRead {
                    chunk_id: chunk.id,
                    error,
                });
            }
        };
        if cancellation.is_cancelled() || generation != self.generation.load(Ordering::Acquire) {
            self.speculative
                .telemetry
                .cancelled_requests
                .fetch_add(1, Ordering::Relaxed);
            self.speculative
                .telemetry
                .cancelled_bytes
                .fetch_add(cancellation.received_bytes(), Ordering::Relaxed);
            self.cache
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                .release_reservation::<R::Error>(chunk.uncompressed_size)?;
            self.speculative.memory_available.notify_all();
            return Err(RangeStreamError::Cancelled);
        }
        let actual =
            u64::try_from(bytes.len()).map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        if actual != chunk.uncompressed_size {
            self.cache
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                .release_reservation::<R::Error>(chunk.uncompressed_size)?;
            self.speculative.memory_available.notify_all();
            return Err(RangeStreamError::ChunkLengthMismatch {
                chunk_id: chunk.id,
                expected: chunk.uncompressed_size,
                actual,
            });
        }
        let actual_checksum = cache::steam_adler32(&bytes);
        if actual_checksum != chunk.checksum {
            self.cache
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                .release_reservation::<R::Error>(chunk.uncompressed_size)?;
            self.speculative.memory_available.notify_all();
            return Err(RangeStreamError::ChunkChecksumMismatch {
                chunk_id: chunk.id,
                expected: chunk.checksum,
                actual: actual_checksum,
            });
        }
        {
            let current = self
                .generation_cancellation
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            if current.0 != generation
                || generation != self.generation.load(Ordering::Acquire)
                || cancellation.is_cancelled()
                || self.closed.load(Ordering::Acquire)
                || self.cancelled.load(Ordering::Acquire)
            {
                self.cache
                    .lock()
                    .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                    .release_reservation::<R::Error>(chunk.uncompressed_size)?;
                self.speculative.memory_available.notify_all();
                self.speculative
                    .telemetry
                    .cancelled_requests
                    .fetch_add(1, Ordering::Relaxed);
                self.speculative
                    .telemetry
                    .cancelled_bytes
                    .fetch_add(cancellation.received_bytes(), Ordering::Relaxed);
                return Err(RangeStreamError::Cancelled);
            }
            let commit_started = Instant::now();
            let committed = self
                .cache
                .lock()
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?
                .commit_reserved(chunk.id, Arc::clone(&bytes), chunk.uncompressed_size);
            playback_diag::emit("memory_commit", format_args!("chunk={} offset={} generation={} foreground=true commit_us={} bytes={} ok={} durable=false", chunk.id, chunk.offset, generation, elapsed_micros(commit_started), chunk.uncompressed_size, committed.is_ok()));
            committed?;
        }
        self.speculative.memory_available.notify_all();
        if let Some(host) = cdn_host.as_ref() {
            if let Ok(mut last) = self.last_cdn_host.lock() {
                *last = Some(host.clone());
            }
        }
        Ok(LoadedChunk {
            bytes,
            cache_hit: false,
            cdn_provider,
            cdn_host,
        })
    }
}

#[derive(Clone)]
struct LoadedChunk {
    bytes: Arc<[u8]>,
    cache_hit: bool,
    cdn_provider: u32,
    cdn_host: Option<String>,
}

fn checked_range_end<E>(offset: u64, length: u64) -> Result<u64, RangeStreamError<E>> {
    offset
        .checked_add(length)
        .ok_or(RangeStreamError::ArithmeticOverflow)
}

fn validate_file<E>(file: &ManifestFile) -> Result<(), RangeStreamError<E>> {
    let mut expected_offset = 0_u64;
    for chunk in &file.chunks {
        if chunk.compressed_size == 0 || chunk.uncompressed_size == 0 {
            return Err(RangeStreamError::InvalidManifest(
                "chunk encoded or decoded length is zero",
            ));
        }
        if chunk.offset != expected_offset {
            return Err(RangeStreamError::InvalidManifest(
                "chunks are not contiguous and ordered",
            ));
        }
        expected_offset = chunk
            .offset
            .checked_add(chunk.uncompressed_size)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        if expected_offset > file.size {
            return Err(RangeStreamError::InvalidManifest(
                "chunk extends past the file size",
            ));
        }
    }
    if expected_offset != file.size {
        return Err(RangeStreamError::InvalidManifest(
            "chunks do not cover the complete file",
        ));
    }
    Ok(())
}

struct LruCacheEntry {
    bytes: Arc<[u8]>,
    last_used: u64,
}

struct LruCache {
    capacity_bytes: u64,
    bytes: u64,
    reserved_bytes: u64,
    clock: u64,
    entries: HashMap<ChunkId, LruCacheEntry>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl LruCache {
    fn new(capacity_bytes: u64) -> Self {
        Self {
            capacity_bytes,
            bytes: 0,
            reserved_bytes: 0,
            clock: 0,
            entries: HashMap::new(),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    fn get<E>(&mut self, id: &ChunkId) -> Result<Option<Arc<[u8]>>, RangeStreamError<E>> {
        let time = self.next_clock()?;
        if let Some(entry) = self.entries.get_mut(id) {
            self.hits = self
                .hits
                .checked_add(1)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            entry.last_used = time;
            Ok(Some(Arc::clone(&entry.bytes)))
        } else {
            self.misses = self
                .misses
                .checked_add(1)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            Ok(None)
        }
    }

    fn try_reserve_preserving<E>(
        &mut self,
        length: u64,
        protected: &HashSet<ChunkId>,
    ) -> Result<bool, RangeStreamError<E>> {
        if self.capacity_bytes == 0 || length > self.capacity_bytes {
            return Ok(false);
        }
        let used = self
            .bytes
            .checked_add(self.reserved_bytes)
            .and_then(|used| used.checked_add(length))
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        if used <= self.capacity_bytes {
            self.reserved_bytes = self
                .reserved_bytes
                .checked_add(length)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            return Ok(true);
        }

        let needed = used - self.capacity_bytes;
        let mut reclaimable = 0_u64;
        let mut candidates: Vec<_> = self
            .entries
            .iter()
            .filter(|(id, entry)| !protected.contains(id) && Arc::strong_count(&entry.bytes) == 1)
            .map(|(id, entry)| (*id, entry.last_used, entry.bytes.len()))
            .collect();
        candidates.sort_by_key(|(_, last_used, _)| *last_used);
        for (_, _, bytes) in &candidates {
            reclaimable = reclaimable
                .checked_add(
                    u64::try_from(*bytes).map_err(|_| RangeStreamError::ArithmeticOverflow)?,
                )
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            if reclaimable >= needed {
                break;
            }
        }
        if reclaimable < needed {
            return Ok(false);
        }

        let mut remaining = needed;
        for (oldest, _, entry_bytes) in candidates {
            if remaining == 0 {
                break;
            }
            let entry_bytes =
                u64::try_from(entry_bytes).map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            remaining = remaining.saturating_sub(entry_bytes);
            let removed = self
                .entries
                .remove(&oldest)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            let removed_length = u64::try_from(removed.bytes.len())
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            self.bytes = self
                .bytes
                .checked_sub(removed_length)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            self.evictions = self
                .evictions
                .checked_add(1)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
        }
        self.reserved_bytes = self
            .reserved_bytes
            .checked_add(length)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        Ok(true)
    }

    fn release_reservation<E>(&mut self, length: u64) -> Result<(), RangeStreamError<E>> {
        self.reserved_bytes = self
            .reserved_bytes
            .checked_sub(length)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        Ok(())
    }

    fn commit_reserved<E>(
        &mut self,
        id: ChunkId,
        bytes: Arc<[u8]>,
        reserved: u64,
    ) -> Result<(), RangeStreamError<E>> {
        self.release_reservation::<E>(reserved)?;
        self.insert(id, bytes)
    }

    fn insert<E>(&mut self, id: ChunkId, bytes: Arc<[u8]>) -> Result<(), RangeStreamError<E>> {
        let length =
            u64::try_from(bytes.len()).map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        if self.capacity_bytes == 0 || length > self.capacity_bytes {
            return Ok(());
        }

        if let Some(previous) = self.entries.remove(&id) {
            let previous_length = u64::try_from(previous.bytes.len())
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            self.bytes = self
                .bytes
                .checked_sub(previous_length)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
        }
        while self
            .bytes
            .checked_add(length)
            .ok_or(RangeStreamError::ArithmeticOverflow)?
            > self.capacity_bytes
        {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(id, _)| *id)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            let removed = self
                .entries
                .remove(&oldest)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            let removed_length = u64::try_from(removed.bytes.len())
                .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            self.bytes = self
                .bytes
                .checked_sub(removed_length)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            self.evictions = self
                .evictions
                .checked_add(1)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
        }
        let last_used = self.next_clock()?;
        self.bytes = self
            .bytes
            .checked_add(length)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        self.entries.insert(id, LruCacheEntry { bytes, last_used });
        Ok(())
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    fn memory_snapshot(&self) -> DecodedMemorySnapshot {
        DecodedMemorySnapshot {
            capacity_bytes: self.capacity_bytes,
            cached_bytes: self.bytes,
            reserved_bytes: self.reserved_bytes,
        }
    }

    fn next_clock<E>(&mut self) -> Result<u64, RangeStreamError<E>> {
        self.clock = self
            .clock
            .checked_add(1)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        Ok(self.clock)
    }

    fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            bytes: self.bytes,
            entries: u64::try_from(self.entries.len()).unwrap_or(u64::MAX),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_storage::RandomAccessSource;
    use sc_types::{ChunkCompression, RelativePath};
    use std::collections::BTreeMap;

    #[derive(Debug, Default)]
    struct FixtureReader {
        chunks: BTreeMap<ChunkId, Vec<u8>>,
        providers: BTreeMap<ChunkId, u32>,
        reads: Mutex<BTreeMap<ChunkId, u64>>,
    }

    impl FixtureReader {
        fn insert(&mut self, id: ChunkId, bytes: &[u8]) {
            self.chunks.insert(id, bytes.to_vec());
        }

        fn reads(&self, id: ChunkId) -> u64 {
            self.reads.lock().unwrap().get(&id).copied().unwrap_or(0)
        }

        fn provider(&mut self, id: ChunkId, provider: u32) {
            self.providers.insert(id, provider);
        }
    }

    impl ChunkReader for FixtureReader {
        type Error = &'static str;

        fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
            let mut reads = self.reads.lock().unwrap();
            let count = reads.entry(chunk.id).or_insert(0);
            *count += 1;
            self.chunks
                .get(&chunk.id)
                .cloned()
                .ok_or("missing fixture chunk")
        }

        fn read_chunk_measured(&self, chunk: &ManifestChunk) -> Result<ChunkRead, Self::Error> {
            Ok(ChunkRead {
                payload: self.read_chunk(chunk)?,
                source_micros: 0,
                decode_micros: 0,
                cdn_provider: self.providers.get(&chunk.id).copied().unwrap_or(0),
                cdn_host: self
                    .providers
                    .contains_key(&chunk.id)
                    .then(|| format!("cdn-{}.example", chunk.id)),
            })
        }
    }

    fn chunk(id: u8, offset: u64, bytes: &[u8]) -> ManifestChunk {
        ManifestChunk {
            id: ChunkId::from_bytes([id; 20]),
            offset,
            compressed_size: u64::try_from(bytes.len()).unwrap(),
            uncompressed_size: u64::try_from(bytes.len()).unwrap(),
            checksum: cache::steam_adler32(bytes),
            compression: ChunkCompression::Stored,
        }
    }

    fn fixture() -> (ManifestFile, FixtureReader) {
        let first = chunk(1, 0, b"abc");
        let second = chunk(2, 3, b"defg");
        let third = chunk(3, 7, b"hi");
        let file = ManifestFile {
            path: RelativePath::new("media/test.bin").unwrap(),
            size: 9,
            flags: 0,
            chunks: vec![first.clone(), second.clone(), third.clone()],
        };
        let mut reader = FixtureReader::default();
        reader.insert(first.id, b"abc");
        reader.insert(second.id, b"defg");
        reader.insert(third.id, b"hi");
        (file, reader)
    }

    #[test]
    fn default_cancellable_reader_does_not_start_pre_cancelled_work() {
        let (file, reader) = fixture();
        let chunk = &file.chunks[0];
        let cancellation = ChunkReadCancellation::new();
        cancellation.cancel();

        let read = reader
            .read_chunk_measured_cancellable(chunk, &cancellation)
            .unwrap();

        assert!(read.payload.is_empty());
        assert_eq!(reader.reads(chunk.id), 0);
    }

    /// A file whose chunks the manifest lists out of offset order streams correctly: the stream orders them
    /// itself, so a range that spans two chunks is assembled in offset order rather than listing order.
    ///
    /// This is the shape a live manifest sends - the download plan was taught it after a device reading, and
    /// the stream refuses the same listing for the same reason if it does not order it.
    #[test]
    fn a_file_listed_out_of_offset_order_streams_every_range() {
        let first = chunk(1, 0, b"abc");
        let second = chunk(2, 3, b"defg");
        let third = chunk(3, 7, b"hi");
        let file = ManifestFile {
            path: RelativePath::new("media/rotated.bin").unwrap(),
            size: 9,
            flags: 0,
            // The listing is a rotation of the offset order.
            chunks: vec![third.clone(), first.clone(), second.clone()],
        };
        let mut reader = FixtureReader::default();
        reader.insert(first.id, b"abc");
        reader.insert(second.id, b"defg");
        reader.insert(third.id, b"hi");
        let stream = RangeStream::new(file, reader, 16).expect("the listing covers the file");
        let mut output = [0_u8; 9];
        assert_eq!(stream.read_at(0, &mut output).unwrap(), 9);
        assert_eq!(&output, b"abcdefghi");
        // A read that spans the rotated boundary is the case listing order would have corrupted.
        let mut middle = [0_u8; 4];
        assert_eq!(stream.read_at(2, &mut middle).unwrap(), 4);
        assert_eq!(&middle, b"cdef");
    }

    #[test]
    fn read_at_maps_ranges_and_reads_through_the_cache() {
        let (file, reader) = fixture();
        let first_id = file.chunks[0].id;
        let second_id = file.chunks[1].id;
        let stream = RangeStream::new(file, reader, 16).unwrap();
        let mut output = [0_u8; 5];
        assert_eq!(stream.read_at(2, &mut output).unwrap(), 5);
        assert_eq!(&output, b"cdefg");
        assert_eq!(stream.reader.reads(first_id), 1);
        assert_eq!(stream.reader.reads(second_id), 1);
        assert_eq!(stream.read_at(2, &mut output).unwrap(), 5);
        assert_eq!(stream.reader.reads(first_id), 1);
        assert_eq!(stream.reader.reads(second_id), 1);
        assert_eq!(stream.cache_stats().misses, 2);
        assert_eq!(stream.cache_stats().hits, 2);
        assert_eq!(stream.cache_stats().bytes, 7);
    }

    #[test]
    fn extended_read_reports_only_sources_used_by_that_read() {
        let (file, mut reader) = fixture();
        reader.provider(file.chunks[0].id, 3);
        reader.provider(file.chunks[1].id, 6);
        let stream = RangeStream::new(file, reader, 16).unwrap();

        let mut first = [0_u8; 3];
        let fetched = stream.read_at_ex(0, &mut first);
        assert_eq!(fetched.cdn_provider, 3);
        assert_eq!(
            fetched.cdn_host.as_deref(),
            Some(format!("cdn-{}.example", stream.file.chunks[0].id).as_str())
        );

        let cached = stream.read_at_ex(0, &mut first);
        assert_eq!(cached.cdn_provider, 0);
        assert_eq!(cached.cdn_host, None);

        let mut spanning = [0_u8; 7];
        let mixed = stream.read_at_ex(0, &mut spanning);
        assert_eq!(&spanning, b"abcdefg");
        assert_eq!(mixed.cdn_provider, 6);
        assert_eq!(
            mixed.cdn_host.as_deref(),
            Some(format!("cdn-{}.example", stream.file.chunks[1].id).as_str())
        );
    }

    #[test]
    fn playback_demand_is_serialized_by_the_seek_generation_gate() {
        let (file, reader) = fixture();
        let stream = Arc::new(RangeStream::new(file, reader, 16).unwrap());
        let transition = stream.generation_transition.lock().unwrap();
        let updating = Arc::clone(&stream);
        let (sender, receiver) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let result = updating.update_playback_demand(PlaybackDemand {
                position: 0,
                buffered_bytes: 0,
                throughput_bytes_per_second: 1_000,
                bitrate_bits_per_second: 8_000,
                rebuffered: false,
            });
            sender
                .send(result.map(|snapshot| snapshot.generation))
                .unwrap();
        });

        assert!(
            receiver.recv_timeout(Duration::from_millis(100)).is_err(),
            "demand publication must wait behind an active seek transition"
        );
        drop(transition);
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ok(0)
        ));
        handle.join().unwrap();
    }

    #[test]
    fn extended_read_captures_generation_at_admission() {
        #[derive(Debug)]
        struct BlockingReader {
            bytes: Vec<u8>,
            entered: Arc<std::sync::Barrier>,
            release: Arc<std::sync::Barrier>,
        }

        impl ChunkReader for BlockingReader {
            type Error = &'static str;

            fn read_chunk(&self, _chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
                self.entered.wait();
                self.release.wait();
                Ok(self.bytes.clone())
            }
        }

        let (file, _) = fixture();
        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let stream = Arc::new(
            RangeStream::new(
                file,
                BlockingReader {
                    bytes: b"abc".to_vec(),
                    entered: Arc::clone(&entered),
                    release: Arc::clone(&release),
                },
                16,
            )
            .unwrap(),
        );
        let reading = Arc::clone(&stream);
        let handle = std::thread::spawn(move || reading.read_at_ex(0, &mut [0_u8; 1]));
        entered.wait();
        assert_eq!(stream.seek(3).unwrap(), 1);
        release.wait();

        let result = handle.join().unwrap();
        assert_eq!(result.generation, 0);
        assert_eq!(stream.seek_generation(), 1);
    }

    #[test]
    fn bounds_are_checked_before_any_chunk_read() {
        let (file, reader) = fixture();
        let stream = RangeStream::new(file, reader, 16).unwrap();
        let mut output = [0_u8; 1];
        assert!(matches!(
            stream.read_at(9, &mut output),
            Err(RangeStreamError::OutOfBounds { .. })
        ));
        assert!(matches!(
            stream.read_at(u64::MAX, &mut []),
            Err(RangeStreamError::OutOfBounds { .. })
        ));
        assert!(matches!(
            stream.read_at(u64::MAX, &mut [0_u8; 2]),
            Err(RangeStreamError::ArithmeticOverflow)
        ));
        assert_eq!(stream.read_at(9, &mut []).unwrap(), 0);
        assert_eq!(stream.reader.reads(ChunkId::from_bytes([1; 20])), 0);
    }

    #[test]
    fn invalid_manifest_layout_is_rejected() {
        let (mut file, reader) = fixture();
        file.chunks[1].offset = 4;
        assert!(matches!(
            RangeStream::new(file, reader, 16),
            Err(RangeStreamError::InvalidManifest(_))
        ));

        let (mut file, reader) = fixture();
        file.size = 8;
        assert!(matches!(
            RangeStream::new(file, reader, 16),
            Err(RangeStreamError::InvalidManifest(_))
        ));
    }

    #[test]
    fn failed_preserving_reservation_does_not_evict_any_entries() {
        let mut cache = LruCache::new(10);
        let protected_id = ChunkId::from_bytes([1; 20]);
        let reclaimable_id = ChunkId::from_bytes([2; 20]);
        cache.entries.insert(
            protected_id,
            LruCacheEntry {
                bytes: Arc::from([0_u8; 7]),
                last_used: 1,
            },
        );
        cache.entries.insert(
            reclaimable_id,
            LruCacheEntry {
                bytes: Arc::from([1_u8; 1]),
                last_used: 2,
            },
        );
        cache.bytes = 8;
        cache.reserved_bytes = 2;
        let protected = HashSet::from([protected_id]);

        let reserved = cache
            .try_reserve_preserving::<std::convert::Infallible>(2, &protected)
            .unwrap();

        assert!(!reserved);
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.entries.contains_key(&protected_id));
        assert!(cache.entries.contains_key(&reclaimable_id));
        assert_eq!(cache.bytes, 8);
        assert_eq!(cache.reserved_bytes, 2);
        assert_eq!(cache.evictions, 0);
    }

    #[test]
    fn lru_eviction_is_bounded_and_deterministic() {
        let (file, reader) = fixture();
        let first_id = file.chunks[0].id;
        let second_id = file.chunks[1].id;
        let third_id = file.chunks[2].id;
        let stream = RangeStream::new(file, reader, 7).unwrap();
        let mut first = [0_u8; 3];
        let mut second = [0_u8; 4];
        let mut third = [0_u8; 2];
        stream.read_at(0, &mut first).unwrap();
        stream.read_at(3, &mut second).unwrap();
        stream.read_at(0, &mut first).unwrap();
        stream.read_at(7, &mut third).unwrap();
        stream.read_at(3, &mut second).unwrap();
        assert_eq!(stream.reader.reads(first_id), 1);
        assert_eq!(stream.reader.reads(second_id), 2);
        assert_eq!(stream.reader.reads(third_id), 1);
        let stats = stream.cache_stats();
        assert_eq!(stats.evictions, 2);
        assert_eq!(stats.bytes, 6);
        assert_eq!(stats.entries, 2);
    }

    #[test]
    fn prefetch_priority_and_seek_generation_are_observable() {
        let (file, reader) = fixture();
        let first_id = file.chunks[0].id;
        let second_id = file.chunks[1].id;
        let mut stream = RangeStream::new(file, reader, 16).unwrap();
        let plan = stream
            .prefetch_plan_with_priority(0, 3, PrefetchPriority::Foreground)
            .unwrap();
        assert_eq!(plan.generation, 0);
        assert_eq!(plan.chunks[0].priority, PrefetchPriority::Foreground);
        let report = stream.prefetch(&plan).unwrap();
        assert_eq!(report.loaded_chunks, 1);
        assert!(!report.stale);
        assert_eq!(stream.reader.reads(first_id), 1);

        let stale_plan = stream.prefetch_plan(3, 4).unwrap();
        assert_eq!(stream.seek(7).unwrap(), 1);
        let stale_report = stream.prefetch(&stale_plan).unwrap();
        assert!(stale_report.stale);
        assert_eq!(stream.reader.reads(second_id), 0);
    }

    #[test]
    fn cancellation_and_close_are_idempotent() {
        let (file, reader) = fixture();
        let stream = RangeStream::new(file, reader, 16).unwrap();
        assert!(stream.cancel());
        assert!(!stream.cancel());
        assert!(matches!(
            stream.read_at(0, &mut [0_u8; 1]),
            Err(RangeStreamError::Cancelled)
        ));
        assert!(stream.close());
        assert!(!stream.close());
        assert!(stream.is_cancelled());
        assert!(stream.is_closed());
        assert!(matches!(
            stream.read_at(0, &mut [0_u8; 1]),
            Err(RangeStreamError::Closed)
        ));
    }

    #[derive(Debug)]
    struct SourceFile {
        bytes: Vec<u8>,
    }

    impl RandomAccessSource for SourceFile {
        fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError> {
            let offset = usize::try_from(offset).map_err(|_| StorageError::ArithmeticOverflow)?;
            if offset >= self.bytes.len() {
                return Ok(0);
            }
            let count = buffer.len().min(self.bytes.len() - offset).min(2);
            buffer[..count].copy_from_slice(&self.bytes[offset..offset + count]);
            Ok(count)
        }

        fn len(&mut self) -> Result<u64, StorageError> {
            u64::try_from(self.bytes.len()).map_err(|_| StorageError::ArithmeticOverflow)
        }
    }

    #[test]
    fn random_access_source_adapter_retries_short_reads() {
        let (file, _) = fixture();
        let source = SourceFile {
            bytes: b"abcdefghi".to_vec(),
        };
        let stream = RangeStream::new(file, RandomAccessChunkReader::new(source), 16).unwrap();
        let mut output = [0_u8; 6];
        assert_eq!(stream.read_at(1, &mut output).unwrap(), 6);
        assert_eq!(&output, b"bcdefg");
    }

    #[test]
    fn reader_length_mismatch_does_not_enter_the_cache() {
        let (file, mut reader) = fixture();
        reader.chunks.insert(file.chunks[0].id, b"wrong".to_vec());
        let id = file.chunks[0].id;
        let stream = RangeStream::new(file, reader, 16).unwrap();
        assert!(matches!(
            stream.read_at(0, &mut [0_u8; 1]),
            Err(RangeStreamError::ChunkLengthMismatch { chunk_id, .. }) if chunk_id == id
        ));
        assert_eq!(stream.cache_stats().bytes, 0);
        assert_eq!(stream.cache_stats().entries, 0);
    }

    #[test]
    fn reader_checksum_mismatch_does_not_return_or_cache_bytes() {
        let (file, mut reader) = fixture();
        let id = file.chunks[0].id;
        reader.chunks.insert(id, b"xyz".to_vec());
        let stream = RangeStream::new(file, reader, 16).unwrap();
        assert!(matches!(
            stream.read_at(0, &mut [0_u8; 1]),
            Err(RangeStreamError::ChunkChecksumMismatch { chunk_id, .. }) if chunk_id == id
        ));
        assert_eq!(stream.cache_stats().bytes, 0);
        assert_eq!(stream.cache_stats().entries, 0);
    }

    #[test]
    fn adaptive_windows_follow_feedback_with_strict_bounds() {
        let config = BufferPlannerConfig {
            min_window_bytes: 100,
            max_window_bytes: 800,
            target_buffer_millis: 1_000,
        };
        let mut planner = AdaptiveBufferPlanner::new(config).unwrap();
        let mut demand = PlaybackDemand {
            position: 100,
            buffered_bytes: 20,
            throughput_bytes_per_second: 1_000,
            bitrate_bits_per_second: 1_600,
            rebuffered: false,
        };

        let first = planner.plan(10_000, demand).unwrap();
        assert_eq!(first.target_bytes, 200);
        assert_eq!((first.offset, first.length), (120, 180));
        assert_eq!(planner.plan(10_000, demand).unwrap().target_bytes, 300);

        demand.throughput_bytes_per_second = 100;
        assert_eq!(planner.plan(10_000, demand).unwrap().target_bytes, 200);
        demand.rebuffered = true;
        assert_eq!(planner.plan(10_000, demand).unwrap().target_bytes, 300);

        for _ in 0..10 {
            assert!(planner.plan(10_000, demand).unwrap().target_bytes <= 800);
        }
        assert_eq!(planner.target_bytes(), 800);
        assert_eq!(planner.plan(850, demand).unwrap().length, 730);

        let mut edge = AdaptiveBufferPlanner::new(BufferPlannerConfig {
            min_window_bytes: 1,
            max_window_bytes: u64::MAX,
            target_buffer_millis: 1,
        })
        .unwrap();
        assert_eq!(
            edge.plan(
                u64::MAX,
                PlaybackDemand {
                    position: u64::MAX - 1,
                    buffered_bytes: u64::MAX,
                    throughput_bytes_per_second: 1,
                    bitrate_bits_per_second: 1,
                    rebuffered: true,
                }
            )
            .unwrap()
            .length,
            0
        );
    }

    #[test]
    fn adaptive_planner_rejects_invalid_bounds_and_overflow() {
        assert_eq!(
            AdaptiveBufferPlanner::new(BufferPlannerConfig {
                min_window_bytes: 2,
                max_window_bytes: 1,
                target_buffer_millis: 1,
            }),
            Err(PlaybackPlanError::InvalidBounds)
        );
        let mut planner = AdaptiveBufferPlanner::new(BufferPlannerConfig {
            min_window_bytes: 1,
            max_window_bytes: u64::MAX,
            target_buffer_millis: u64::MAX,
        })
        .unwrap();
        assert_eq!(
            planner.plan(
                u64::MAX,
                PlaybackDemand {
                    position: 0,
                    buffered_bytes: 0,
                    throughput_bytes_per_second: 1,
                    bitrate_bits_per_second: 2,
                    rebuffered: false,
                }
            ),
            Err(PlaybackPlanError::ArithmeticOverflow)
        );
    }

    #[test]
    fn head_tail_and_contiguous_initial_plan_deduplicates_chunks() {
        let (file, reader) = fixture();
        let stream = RangeStream::new(file, reader, 16).unwrap();
        let plan = stream
            .initial_prefetch_plan(InitialPrefetch {
                head_bytes: 3,
                tail_bytes: 2,
                contiguous_offset: 2,
                contiguous_bytes: 5,
            })
            .unwrap();
        assert_eq!(
            plan.chunks
                .iter()
                .map(|chunk| chunk.chunk_index)
                .collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
    }

    #[test]
    fn overlapping_requests_share_chunks_and_transfer_ownership() {
        let (file, _) = fixture();
        let mut coordinator = InFlightCoordinator::new(&file).unwrap();
        let first = coordinator
            .begin(0, 1, 5, PrefetchPriority::Background)
            .unwrap();
        let second = coordinator
            .begin(0, 2, 6, PrefetchPriority::Foreground)
            .unwrap();
        assert!(first
            .chunks
            .iter()
            .all(|chunk| chunk.coordination == ChunkCoordination::Owner));
        assert_eq!(
            second.chunks[0].coordination,
            ChunkCoordination::Joined {
                owner_request: first.request_id
            }
        );
        assert_eq!(
            second.chunks[1].coordination,
            ChunkCoordination::Joined {
                owner_request: first.request_id
            }
        );
        assert_eq!(second.chunks[2].coordination, ChunkCoordination::Owner);

        let report = coordinator
            .cancel(first.request_id, &[(0, 2), (1, 1)])
            .unwrap()
            .unwrap();
        assert_eq!(
            report.transferred_owners,
            vec![(0, second.request_id), (1, second.request_id)]
        );
        assert_eq!(report.waste_bytes, 0);
        assert_eq!(coordinator.complete_chunk(0), vec![second.request_id]);
    }

    #[test]
    fn seek_cancellation_records_only_abandoned_transfer_waste() {
        let (file, reader) = fixture();
        let stream = RangeStream::new(file.clone(), reader, 16).unwrap();
        let mut coordinator = InFlightCoordinator::new(&file).unwrap();
        let stale = coordinator
            .begin(0, 0, 3, PrefetchPriority::Background)
            .unwrap();
        assert_eq!(stream.seek(7).unwrap(), 1);
        stream.record_rebuffer().unwrap();
        let reports = coordinator
            .cancel_before_generation(stream.seek_generation(), &[(0, 2)])
            .unwrap();
        assert_eq!(reports[0].request_id, stale.request_id);
        assert_eq!(reports[0].cancelled_bytes, 3);
        assert_eq!(reports[0].waste_bytes, 2);
        assert_eq!(stream.metrics().seeks, 1);
        assert_eq!(stream.metrics().rebuffers, 1);
        assert_eq!(coordinator.metrics().cancelled_requests, 1);
        assert_eq!(coordinator.metrics().cancellation_waste_bytes, 2);
    }

    #[test]
    fn complete_file_mode_plans_only_uncommitted_chunks() {
        let (file, reader) = fixture();
        let mut state = CompleteFileCacheState::new(&file);
        assert!(state.mark_committed(&file, 1, file.chunks[1].id).unwrap());
        assert!(!state.mark_committed(&file, 1, file.chunks[1].id).unwrap());
        let stream = RangeStream::new(file.clone(), reader, 16).unwrap();
        let plan = stream.complete_file_cache_plan(&state).unwrap();
        assert_eq!(
            plan.chunks
                .iter()
                .map(|chunk| chunk.chunk_index)
                .collect::<Vec<_>>(),
            vec![0, 2]
        );
        assert_eq!(state.committed_bytes(), 4);
        state.mark_committed(&file, 0, file.chunks[0].id).unwrap();
        state.mark_committed(&file, 2, file.chunks[2].id).unwrap();
        assert!(state.is_complete());
        assert!(stream.complete_file_cache_plan(&state).unwrap().is_empty());

        let mut other = file.clone();
        other.chunks[0].id = ChunkId::from_bytes([9; 20]);
        let other_state = CompleteFileCacheState::new(&other);
        assert!(matches!(
            stream.complete_file_cache_plan(&other_state),
            Err(RangeStreamError::InvalidPrefetch(_))
        ));
    }

    #[derive(Debug, Default)]
    struct MemoryCacheStore {
        entries: BTreeMap<ChunkId, CacheEntry>,
        publications: u64,
    }

    impl CacheStore for MemoryCacheStore {
        type Error = &'static str;

        fn load(&mut self, chunk_id: ChunkId) -> Result<Option<CacheEntry>, Self::Error> {
            Ok(self.entries.get(&chunk_id).cloned())
        }

        fn publish_atomic(&mut self, entry: &ValidatedCacheEntry) -> Result<(), Self::Error> {
            self.publications += 1;
            self.entries
                .insert(entry.as_entry().chunk_id, entry.as_entry().clone());
            Ok(())
        }
    }

    #[test]
    fn persistent_cache_rejects_invalid_entries_before_atomic_replacement() {
        let (mut file, source) = fixture();
        for chunk in &mut file.chunks {
            let bytes = source.chunks.get(&chunk.id).unwrap();
            chunk.checksum = super::cache::steam_adler32(bytes);
        }
        let first = file.chunks[0].clone();
        let mut store = MemoryCacheStore::default();
        store.entries.insert(
            first.id,
            CacheEntry {
                chunk_id: first.id,
                decoded_size: first.uncompressed_size + 1,
                checksum: first.checksum,
                bytes: b"abc".to_vec(),
            },
        );
        let reader = CachingChunkReader::new(source, store);
        assert_eq!(reader.read_chunk(&first).unwrap(), b"abc");
        assert_eq!(reader.corrupt_entries(), 1);
        let (source, store) = reader.into_parts();
        assert_eq!(source.reads(first.id), 1);
        assert_eq!(store.publications, 1);
        assert_eq!(store.entries[&first.id].decoded_size, 3);

        let reader = CachingChunkReader::new(source, store);
        assert_eq!(reader.read_chunk(&first).unwrap(), b"abc");
        let (source, store) = reader.into_parts();
        assert_eq!(source.reads(first.id), 1);
        assert_eq!(store.publications, 1);
    }

    #[test]
    fn in_flight_bounds_and_cancellation_progress_are_checked() {
        let (file, _) = fixture();
        let mut coordinator = InFlightCoordinator::new(&file).unwrap();
        assert_eq!(
            coordinator.begin(0, u64::MAX, 1, PrefetchPriority::Foreground),
            Err(PlaybackPlanError::ArithmeticOverflow)
        );
        let request = coordinator
            .begin(0, 0, 3, PrefetchPriority::Foreground)
            .unwrap();
        assert_eq!(
            coordinator.cancel(request.request_id, &[(0, 4)]),
            Err(PlaybackPlanError::InvalidBounds)
        );
    }
}
