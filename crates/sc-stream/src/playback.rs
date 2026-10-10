use sc_types::{ChunkId, ManifestFile};

/// Current player and network feedback used to size the contiguous buffer window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackDemand {
    pub position: u64,
    pub buffered_bytes: u64,
    pub throughput_bytes_per_second: u64,
    pub bitrate_bits_per_second: u64,
    pub rebuffered: bool,
}

/// Strict bounds and response rate for adaptive buffering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BufferPlannerConfig {
    pub min_window_bytes: u64,
    pub max_window_bytes: u64,
    pub target_buffer_millis: u64,
}

/// A checked contiguous prefetch decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BufferWindow {
    pub target_bytes: u64,
    pub offset: u64,
    pub length: u64,
}

/// Observable state of the bounded rolling playback buffer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlaybackBufferSnapshot {
    pub position: u64,
    pub target_bytes: u64,
    pub prefetch_offset: u64,
    pub prefetch_bytes: u64,
    pub generation: u64,
    pub cached_bytes: u64,
    /// Bytes cached without a gap from the current demand cursor.
    pub contiguous_cached_bytes: u64,
    pub cancelled: bool,
}

/// Failures from invalid or overflowing playback feedback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackPlanError {
    InvalidBounds,
    OutOfBounds,
    ArithmeticOverflow,
}

/// Stateful adaptive planner. Feedback changes are intentionally bounded to one half-window per
/// observation so a single sample cannot jump between the configured extremes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AdaptiveBufferPlanner {
    config: BufferPlannerConfig,
    target_bytes: u64,
}

impl AdaptiveBufferPlanner {
    pub fn new(config: BufferPlannerConfig) -> Result<Self, PlaybackPlanError> {
        if config.min_window_bytes == 0
            || config.min_window_bytes > config.max_window_bytes
            || config.target_buffer_millis == 0
        {
            return Err(PlaybackPlanError::InvalidBounds);
        }
        Ok(Self {
            target_bytes: config.min_window_bytes,
            config,
        })
    }

    pub const fn target_bytes(&self) -> u64 {
        self.target_bytes
    }

    pub fn plan(
        &mut self,
        file_size: u64,
        demand: PlaybackDemand,
    ) -> Result<BufferWindow, PlaybackPlanError> {
        if demand.position > file_size {
            return Err(PlaybackPlanError::OutOfBounds);
        }
        if demand.bitrate_bits_per_second == 0 {
            return Err(PlaybackPlanError::InvalidBounds);
        }

        let bitrate_bytes = demand
            .bitrate_bits_per_second
            .checked_mul(self.config.target_buffer_millis)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?
            .checked_add(7_999)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?
            / 8_000;
        let baseline =
            bitrate_bytes.clamp(self.config.min_window_bytes, self.config.max_window_bytes);
        let step = self.target_bytes / 2 + self.target_bytes % 2;

        let throughput_bits = demand
            .throughput_bytes_per_second
            .checked_mul(8)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        let twice_bitrate = demand
            .bitrate_bits_per_second
            .checked_mul(2)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        let adjusted = if demand.rebuffered {
            self.target_bytes.saturating_add(step).max(baseline)
        } else if demand.throughput_bytes_per_second != 0
            && throughput_bits < demand.bitrate_bits_per_second
        {
            self.target_bytes.saturating_sub(step).max(baseline)
        } else if throughput_bits >= twice_bitrate {
            self.target_bytes.saturating_add(step).max(baseline)
        } else {
            self.target_bytes.max(baseline)
        };
        self.target_bytes =
            adjusted.clamp(self.config.min_window_bytes, self.config.max_window_bytes);

        let remaining = file_size
            .checked_sub(demand.position)
            .ok_or(PlaybackPlanError::OutOfBounds)?;
        let buffered_end = demand
            .position
            .checked_add(demand.buffered_bytes.min(remaining))
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        let target_end = demand
            .position
            .checked_add(self.target_bytes.min(remaining))
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        Ok(BufferWindow {
            target_bytes: self.target_bytes,
            offset: buffered_end,
            length: target_end.saturating_sub(buffered_end),
        })
    }
}

/// Byte regions used to prime container metadata and initial contiguous playback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitialPrefetch {
    pub head_bytes: u64,
    pub tail_bytes: u64,
    pub contiguous_offset: u64,
    pub contiguous_bytes: u64,
}

/// Durable progress for optional complete-file background caching.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompleteFileCacheState {
    file_size: u64,
    chunks: Vec<(ChunkId, u64, bool)>,
    committed_bytes: u64,
}

impl CompleteFileCacheState {
    pub fn new(file: &ManifestFile) -> Self {
        Self {
            file_size: file.size,
            chunks: file
                .chunks
                .iter()
                .map(|chunk| (chunk.id, chunk.uncompressed_size, false))
                .collect(),
            committed_bytes: 0,
        }
    }

    /// Marks a chunk only after the injected store's durability boundary has completed.
    pub fn mark_committed(
        &mut self,
        file: &ManifestFile,
        chunk_index: usize,
        chunk_id: ChunkId,
    ) -> Result<bool, PlaybackPlanError> {
        if file.size != self.file_size || file.chunks.len() != self.chunks.len() {
            return Err(PlaybackPlanError::InvalidBounds);
        }
        let chunk = file
            .chunks
            .get(chunk_index)
            .ok_or(PlaybackPlanError::OutOfBounds)?;
        let (expected_id, expected_size, committed) = self.chunks[chunk_index];
        if chunk.id != chunk_id
            || chunk.id != expected_id
            || chunk.uncompressed_size != expected_size
        {
            return Err(PlaybackPlanError::InvalidBounds);
        }
        if committed {
            return Ok(false);
        }
        let committed_bytes = self
            .committed_bytes
            .checked_add(chunk.uncompressed_size)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        if committed_bytes > self.file_size {
            return Err(PlaybackPlanError::InvalidBounds);
        }
        self.committed_bytes = committed_bytes;
        self.chunks[chunk_index].2 = true;
        Ok(true)
    }

    pub const fn committed_bytes(&self) -> u64 {
        self.committed_bytes
    }

    pub const fn file_size(&self) -> u64 {
        self.file_size
    }

    pub fn is_complete(&self) -> bool {
        self.committed_bytes == self.file_size
            && self.chunks.iter().all(|(_, _, committed)| *committed)
    }

    pub(crate) fn is_committed(&self, index: usize) -> Option<bool> {
        self.chunks.get(index).map(|(_, _, committed)| *committed)
    }

    pub(crate) fn matches(&self, file: &ManifestFile) -> bool {
        self.file_size == file.size
            && self.chunks.len() == file.chunks.len()
            && self
                .chunks
                .iter()
                .zip(&file.chunks)
                .all(|((id, size, _), chunk)| *id == chunk.id && *size == chunk.uncompressed_size)
    }
}

/// Checked stream-level playback and cancellation counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StreamMetrics {
    pub seeks: u64,
    pub rebuffers: u64,
    pub cancelled_requests: u64,
    pub cancelled_bytes: u64,
    pub cancellation_waste_bytes: u64,
}

impl StreamMetrics {
    pub(crate) fn add_seek(&mut self) -> Result<(), PlaybackPlanError> {
        self.seeks = self
            .seeks
            .checked_add(1)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        Ok(())
    }

    pub fn record_rebuffer(&mut self) -> Result<(), PlaybackPlanError> {
        self.rebuffers = self
            .rebuffers
            .checked_add(1)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        Ok(())
    }

    pub(crate) fn add_cancellation(
        &mut self,
        cancelled_bytes: u64,
        waste_bytes: u64,
    ) -> Result<(), PlaybackPlanError> {
        if waste_bytes > cancelled_bytes {
            return Err(PlaybackPlanError::InvalidBounds);
        }
        self.cancelled_requests = self
            .cancelled_requests
            .checked_add(1)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        self.cancelled_bytes = self
            .cancelled_bytes
            .checked_add(cancelled_bytes)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        self.cancellation_waste_bytes = self
            .cancellation_waste_bytes
            .checked_add(waste_bytes)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        Ok(())
    }
}
