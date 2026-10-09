//! Synchronous, runtime-free byte-range streaming over manifest chunks.
//!
//! The stream owns only in-memory coordination state.  A caller supplies decoded chunk bytes
//! through [`ChunkReader`], so transport, authentication, decompression, and persistence remain
//! outside this crate.  A [`sc_storage::RandomAccessSource`] can also be used directly; its
//! logical file bytes are read one manifest chunk at a time through the blanket adapter below.

mod cache;
mod coordination;
mod playback;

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
use sc_types::{ChunkId, ManifestChunk, ManifestFile};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

/// A source of decoded bytes for one manifest chunk.
pub trait ChunkReader {
    /// The caller-defined failure returned while obtaining a chunk.
    type Error;

    /// Reads the complete decoded payload described by `chunk`.
    fn read_chunk(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error>;
}

/// Adapts an existing random-access source to [`ChunkReader`].
///
/// The source is expected to contain the logical file bytes at the offsets recorded in the
/// manifest.  Short reads are retried, which permits sources backed by files, network buffers, or
/// deterministic test fixtures to return fewer bytes than requested.
impl<S: RandomAccessSource> ChunkReader for S {
    type Error = StorageError;

    fn read_chunk(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        let length = usize::try_from(chunk.uncompressed_size)
            .map_err(|_| StorageError::ArithmeticOverflow)?;
        let mut bytes = vec![0_u8; length];
        let mut filled = 0_usize;
        while filled < bytes.len() {
            let filled_u64 = u64::try_from(filled).map_err(|_| StorageError::ArithmeticOverflow)?;
            let offset = chunk
                .offset
                .checked_add(filled_u64)
                .ok_or(StorageError::ArithmeticOverflow)?;
            let count = self.read_at(offset, &mut bytes[filled..])?;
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
        Ok(bytes)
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

/// A synchronous random-access stream over one [`ManifestFile`].
pub struct RangeStream<R> {
    file: ManifestFile,
    reader: R,
    cache: LruCache,
    generation: u64,
    playback_planner: AdaptiveBufferPlanner,
    playback_snapshot: PlaybackBufferSnapshot,
    closed: bool,
    cancelled: bool,
    metrics: StreamMetrics,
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
            .min(24 * 1024 * 1024)
            .max(min_playback_window);
        let playback_planner = AdaptiveBufferPlanner::new(BufferPlannerConfig {
            min_window_bytes: min_playback_window,
            max_window_bytes: max_playback_window,
            target_buffer_millis: 15_000,
        })
        .map_err(|_| RangeStreamError::InvalidPrefetch("invalid playback buffer bounds"))?;
        Ok(Self {
            file,
            reader,
            cache: LruCache::new(config.cache_capacity_bytes),
            generation: 0,
            playback_planner,
            playback_snapshot: PlaybackBufferSnapshot::default(),
            closed: false,
            cancelled: false,
            metrics: StreamMetrics::default(),
        })
    }

    /// Returns the manifest file owned by this stream.
    pub fn file(&self) -> &ManifestFile {
        &self.file
    }

    /// Reads exactly the requested range into `destination`.
    ///
    /// A valid empty destination returns zero.  Non-empty ranges must be wholly within the file;
    /// short reads are represented as errors rather than silently returning a partial range.
    pub fn read_at(
        &mut self,
        offset: u64,
        destination: &mut [u8],
    ) -> Result<usize, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        let length =
            u64::try_from(destination.len()).map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        let end = checked_range_end(offset, length)?;
        if end > self.file.size {
            return Err(RangeStreamError::OutOfBounds {
                offset,
                length,
                file_size: self.file.size,
            });
        }
        if destination.is_empty() {
            return Ok(0);
        }

        let chunk_indices = self.chunk_indices(offset, end)?;
        let mut destination_position = 0_usize;
        for chunk_index in chunk_indices {
            let chunk = self.file.chunks[chunk_index].clone();
            let loaded = self.load_chunk(&chunk)?;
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
            let copy_length_usize =
                usize::try_from(copy_length).map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            let destination_end = destination_position
                .checked_add(copy_length_usize)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            let source_end = source_start
                .checked_add(copy_length_usize)
                .ok_or(RangeStreamError::ArithmeticOverflow)?;
            destination[destination_position..destination_end]
                .copy_from_slice(&loaded.bytes[source_start..source_end]);
            destination_position = destination_end;
        }
        if destination_position != destination.len() {
            return Err(RangeStreamError::InvalidManifest(
                "range was not covered by manifest chunks",
            ));
        }
        Ok(destination_position)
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
            generation: self.generation,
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
            generation: self.generation,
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
            generation: self.generation,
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
        if plan.generation != self.generation {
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
            generation: self.generation,
            requested_chunks: 0,
            loaded_chunks: 0,
            cache_hits: 0,
            stale: false,
        };
        for request_index in order {
            if plan.generation != self.generation {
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
            let loaded = self.load_chunk(&chunk)?;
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

    /// Updates the player's logical byte demand and synchronously fills only the bounded rolling window.
    ///
    /// Each update advances the seek generation, invalidating older plans. The window is capped by this
    /// stream's cache capacity; this method never enters complete-file cache mode or writes durable state.
    pub fn update_playback_demand(
        &mut self,
        demand: PlaybackDemand,
    ) -> Result<PlaybackBufferSnapshot, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        let generation = self.seek(demand.position)?;
        let window =
            self.playback_planner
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
        if window.length != 0 {
            let plan = self.prefetch_plan(window.offset, window.length)?;
            // One demand observation may fetch at most one missing Depot chunk. The host reports demand
            // repeatedly, so the rolling window still fills, while a foreground read or a newer seek can be
            // delayed by at most one speculative network object rather than the entire cache-sized window.
            if let Some(chunk) = plan
                .chunks
                .iter()
                .find(|chunk| {
                    !self
                        .cache
                        .entries
                        .contains_key(&self.file.chunks[chunk.chunk_index].id)
                })
                .cloned()
            {
                let incremental = PrefetchPlan {
                    generation: plan.generation,
                    chunks: vec![chunk],
                };
                let report = self.prefetch(&incremental)?;
                if report.stale {
                    return Err(RangeStreamError::StalePrefetch {
                        plan_generation: report.generation,
                        current_generation: self.generation,
                    });
                }
            }
        }
        self.playback_snapshot = PlaybackBufferSnapshot {
            position: demand.position,
            target_bytes: window.target_bytes,
            prefetch_offset: window.offset,
            prefetch_bytes: window.length,
            generation,
            cached_bytes: self.cache.stats().bytes,
            cancelled: false,
        };
        Ok(self.playback_snapshot)
    }

    /// Cancels the current rolling prefetch generation without closing the readable stream.
    pub fn cancel_playback_demand(&mut self) -> Result<(), RangeStreamError<R::Error>> {
        self.ensure_open()?;
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        self.playback_snapshot.generation = self.generation;
        self.playback_snapshot.prefetch_bytes = 0;
        self.playback_snapshot.cancelled = true;
        Ok(())
    }

    /// Returns the last playback-demand observation and current bounded cache occupancy.
    pub fn buffer_snapshot(&self) -> PlaybackBufferSnapshot {
        PlaybackBufferSnapshot {
            cached_bytes: self.cache.stats().bytes,
            ..self.playback_snapshot
        }
    }

    /// Advances the seek generation and invalidates plans from earlier generations.
    pub fn seek(&mut self, offset: u64) -> Result<u64, RangeStreamError<R::Error>> {
        self.ensure_open()?;
        if offset > self.file.size {
            return Err(RangeStreamError::OutOfBounds {
                offset,
                length: 0,
                file_size: self.file.size,
            });
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        self.metrics
            .add_seek()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        self.generation = generation;
        Ok(self.generation)
    }

    /// Returns the current seek generation.
    pub const fn seek_generation(&self) -> u64 {
        self.generation
    }

    /// Returns cache hit, miss, eviction, and occupancy statistics.
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// Records one player rebuffer observation.
    pub fn record_rebuffer(&mut self) -> Result<(), RangeStreamError<R::Error>> {
        self.ensure_open()?;
        self.metrics
            .record_rebuffer()
            .map_err(|_| RangeStreamError::ArithmeticOverflow)
    }

    /// Returns checked seek and rebuffer counters owned by this stream.
    pub const fn metrics(&self) -> StreamMetrics {
        self.metrics
    }

    /// Requests cooperative cancellation.  Only the first request returns `true`.
    pub fn cancel(&mut self) -> bool {
        if self.cancelled {
            false
        } else {
            self.cancelled = true;
            true
        }
    }

    /// Closes the stream and cancels future work.  Repeated calls are harmless.
    pub fn close(&mut self) -> bool {
        if self.closed {
            false
        } else {
            self.closed = true;
            self.cancelled = true;
            self.cache.clear();
            true
        }
    }

    /// Returns whether cancellation has been requested.
    pub const fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// Returns whether the stream has been closed.
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    fn ensure_open(&self) -> Result<(), RangeStreamError<R::Error>> {
        if self.closed {
            Err(RangeStreamError::Closed)
        } else if self.cancelled {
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

        // Construction validates a contiguous, non-empty layout, so the first chunk whose end is
        // after `offset` is also the chunk containing `offset`. Find it without scanning or
        // allocating, then stop at the first chunk that starts at or beyond the requested end.
        let first = self.file.chunks.partition_point(|chunk| {
            chunk.offset.saturating_add(chunk.uncompressed_size) <= offset
        });
        let relative_last = self.file.chunks[first..].partition_point(|chunk| chunk.offset < end);
        let last = first
            .checked_add(relative_last)
            .ok_or(RangeStreamError::ArithmeticOverflow)?;
        Ok(first..last)
    }

    fn load_chunk(
        &mut self,
        chunk: &ManifestChunk,
    ) -> Result<LoadedChunk, RangeStreamError<R::Error>> {
        if let Some(bytes) = self.cache.get(&chunk.id)? {
            let actual =
                u64::try_from(bytes.len()).map_err(|_| RangeStreamError::ArithmeticOverflow)?;
            if actual != chunk.uncompressed_size {
                return Err(RangeStreamError::ChunkLengthMismatch {
                    chunk_id: chunk.id,
                    expected: chunk.uncompressed_size,
                    actual,
                });
            }
            return Ok(LoadedChunk {
                bytes,
                cache_hit: true,
            });
        }
        let bytes: Arc<[u8]> = self
            .reader
            .read_chunk(chunk)
            .map_err(|error| RangeStreamError::ChunkRead {
                chunk_id: chunk.id,
                error,
            })?
            .into();
        let actual =
            u64::try_from(bytes.len()).map_err(|_| RangeStreamError::ArithmeticOverflow)?;
        if actual != chunk.uncompressed_size {
            return Err(RangeStreamError::ChunkLengthMismatch {
                chunk_id: chunk.id,
                expected: chunk.uncompressed_size,
                actual,
            });
        }
        let checksum = cache::steam_adler32(&bytes);
        if checksum != chunk.checksum {
            return Err(RangeStreamError::ChunkChecksumMismatch {
                chunk_id: chunk.id,
                expected: chunk.checksum,
                actual: checksum,
            });
        }
        self.cache.insert(chunk.id, Arc::clone(&bytes))?;
        Ok(LoadedChunk {
            bytes,
            cache_hit: false,
        })
    }
}

struct LoadedChunk {
    bytes: Arc<[u8]>,
    cache_hit: bool,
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
        reads: BTreeMap<ChunkId, u64>,
    }

    impl FixtureReader {
        fn insert(&mut self, id: ChunkId, bytes: &[u8]) {
            self.chunks.insert(id, bytes.to_vec());
        }

        fn reads(&self, id: ChunkId) -> u64 {
            self.reads.get(&id).copied().unwrap_or(0)
        }
    }

    impl ChunkReader for FixtureReader {
        type Error = &'static str;

        fn read_chunk(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
            let count = self.reads.entry(chunk.id).or_insert(0);
            *count += 1;
            self.chunks
                .get(&chunk.id)
                .cloned()
                .ok_or("missing fixture chunk")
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
        let mut stream = RangeStream::new(file, reader, 16).expect("the listing covers the file");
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
        let mut stream = RangeStream::new(file, reader, 16).unwrap();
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
    fn bounds_are_checked_before_any_chunk_read() {
        let (file, reader) = fixture();
        let mut stream = RangeStream::new(file, reader, 16).unwrap();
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
    fn lru_eviction_is_bounded_and_deterministic() {
        let (file, reader) = fixture();
        let first_id = file.chunks[0].id;
        let second_id = file.chunks[1].id;
        let third_id = file.chunks[2].id;
        let mut stream = RangeStream::new(file, reader, 7).unwrap();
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
        let mut stream = RangeStream::new(file, reader, 16).unwrap();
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
        let mut stream = RangeStream::new(file, source, 16).unwrap();
        let mut output = [0_u8; 6];
        assert_eq!(stream.read_at(1, &mut output).unwrap(), 6);
        assert_eq!(&output, b"bcdefg");
    }

    #[test]
    fn reader_length_mismatch_does_not_enter_the_cache() {
        let (file, mut reader) = fixture();
        reader.chunks.insert(file.chunks[0].id, b"wrong".to_vec());
        let id = file.chunks[0].id;
        let mut stream = RangeStream::new(file, reader, 16).unwrap();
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
        let mut stream = RangeStream::new(file, reader, 16).unwrap();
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
        let mut stream = RangeStream::new(file.clone(), reader, 16).unwrap();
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
        let mut reader = CachingChunkReader::new(source, store);
        assert_eq!(reader.read_chunk(&first).unwrap(), b"abc");
        assert_eq!(reader.corrupt_entries(), 1);
        let (source, store) = reader.into_parts();
        assert_eq!(source.reads(first.id), 1);
        assert_eq!(store.publications, 1);
        assert_eq!(store.entries[&first.id].decoded_size, 3);

        let mut reader = CachingChunkReader::new(source, store);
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
