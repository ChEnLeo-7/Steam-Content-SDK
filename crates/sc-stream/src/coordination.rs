use crate::{PlaybackPlanError, PrefetchPriority, StreamMetrics};
use sc_types::ManifestFile;
use std::collections::{BTreeMap, BTreeSet};

/// Whether a request starts a chunk transfer or joins an existing one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkCoordination {
    Owner,
    Joined { owner_request: u64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CoordinatedChunk {
    pub chunk_index: usize,
    pub coordination: ChunkCoordination,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoordinatedRequest {
    pub request_id: u64,
    pub generation: u64,
    pub priority: PrefetchPriority,
    pub chunks: Vec<CoordinatedChunk>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CancellationReport {
    pub request_id: u64,
    pub transferred_owners: Vec<(usize, u64)>,
    pub cancelled_chunks: Vec<usize>,
    pub cancelled_bytes: u64,
    pub waste_bytes: u64,
}

#[derive(Debug)]
struct InFlightChunk {
    owner: u64,
    subscribers: BTreeSet<u64>,
}

#[derive(Debug)]
struct RequestState {
    generation: u64,
    chunks: BTreeSet<usize>,
}

/// Deterministic chunk-level ownership for overlapping byte-range requests.
///
/// This type schedules no work. The host starts transfers for `Owner` results and routes their
/// completion to joined requests. If an owner is cancelled, ownership moves to the lowest request
/// ID, making races reproducible in tests and across runtimes.
#[derive(Debug)]
pub struct InFlightCoordinator {
    file_size: u64,
    chunk_ranges: Vec<(u64, u64)>,
    next_request_id: u64,
    chunks: BTreeMap<usize, InFlightChunk>,
    requests: BTreeMap<u64, RequestState>,
    metrics: StreamMetrics,
}

impl InFlightCoordinator {
    pub fn new(file: &ManifestFile) -> Result<Self, PlaybackPlanError> {
        let mut chunk_ranges = Vec::with_capacity(file.chunks.len());
        let mut expected_offset = 0_u64;
        for chunk in &file.chunks {
            if chunk.uncompressed_size == 0 || chunk.offset != expected_offset {
                return Err(PlaybackPlanError::InvalidBounds);
            }
            let end = chunk
                .offset
                .checked_add(chunk.uncompressed_size)
                .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
            if end > file.size {
                return Err(PlaybackPlanError::InvalidBounds);
            }
            chunk_ranges.push((chunk.offset, end));
            expected_offset = end;
        }
        if expected_offset != file.size {
            return Err(PlaybackPlanError::InvalidBounds);
        }
        Ok(Self {
            file_size: file.size,
            chunk_ranges,
            next_request_id: 0,
            chunks: BTreeMap::new(),
            requests: BTreeMap::new(),
            metrics: StreamMetrics::default(),
        })
    }

    pub fn begin(
        &mut self,
        generation: u64,
        offset: u64,
        length: u64,
        priority: PrefetchPriority,
    ) -> Result<CoordinatedRequest, PlaybackPlanError> {
        let end = offset
            .checked_add(length)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        if end > self.file_size {
            return Err(PlaybackPlanError::OutOfBounds);
        }
        self.next_request_id = self
            .next_request_id
            .checked_add(1)
            .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
        let request_id = self.next_request_id;
        let indices: Vec<usize> = self
            .chunk_ranges
            .iter()
            .enumerate()
            .filter_map(|(index, (start, chunk_end))| {
                (*start < end && *chunk_end > offset).then_some(index)
            })
            .collect();
        let mut coordinated = Vec::with_capacity(indices.len());
        for chunk_index in &indices {
            let coordination = if let Some(chunk) = self.chunks.get_mut(chunk_index) {
                chunk.subscribers.insert(request_id);
                ChunkCoordination::Joined {
                    owner_request: chunk.owner,
                }
            } else {
                self.chunks.insert(
                    *chunk_index,
                    InFlightChunk {
                        owner: request_id,
                        subscribers: BTreeSet::new(),
                    },
                );
                ChunkCoordination::Owner
            };
            coordinated.push(CoordinatedChunk {
                chunk_index: *chunk_index,
                coordination,
            });
        }
        if !indices.is_empty() {
            self.requests.insert(
                request_id,
                RequestState {
                    generation,
                    chunks: indices.into_iter().collect(),
                },
            );
        }
        Ok(CoordinatedRequest {
            request_id,
            generation,
            priority,
            chunks: coordinated,
        })
    }

    /// Completes one shared chunk and returns every request satisfied by that transfer.
    pub fn complete_chunk(&mut self, chunk_index: usize) -> Vec<u64> {
        let Some(chunk) = self.chunks.remove(&chunk_index) else {
            return Vec::new();
        };
        let mut requests = vec![chunk.owner];
        requests.extend(chunk.subscribers);
        for request_id in &requests {
            if let Some(request) = self.requests.get_mut(request_id) {
                request.chunks.remove(&chunk_index);
            }
        }
        self.requests
            .retain(|_, request| !request.chunks.is_empty());
        requests
    }

    /// Cancels one request. `received_bytes` is per-chunk transfer progress observed by the host.
    pub fn cancel(
        &mut self,
        request_id: u64,
        received_bytes: &[(usize, u64)],
    ) -> Result<Option<CancellationReport>, PlaybackPlanError> {
        let Some(request) = self.requests.get(&request_id) else {
            return Ok(None);
        };
        let progress: BTreeMap<usize, u64> = received_bytes.iter().copied().collect();
        let mut cancelled_bytes = 0_u64;
        let mut waste_bytes = 0_u64;
        for chunk_index in &request.chunks {
            let (start, end) = self.chunk_ranges[*chunk_index];
            let chunk_length = end
                .checked_sub(start)
                .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
            let chunk = self
                .chunks
                .get(chunk_index)
                .ok_or(PlaybackPlanError::InvalidBounds)?;
            if chunk.owner == request_id {
                if progress.get(chunk_index).copied().unwrap_or(0) > chunk_length {
                    return Err(PlaybackPlanError::InvalidBounds);
                }
                if chunk.subscribers.is_empty() {
                    cancelled_bytes = cancelled_bytes
                        .checked_add(chunk_length)
                        .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
                    waste_bytes = waste_bytes
                        .checked_add(progress.get(chunk_index).copied().unwrap_or(0))
                        .ok_or(PlaybackPlanError::ArithmeticOverflow)?;
                }
            }
        }
        let mut metrics = self.metrics;
        metrics.add_cancellation(cancelled_bytes, waste_bytes)?;
        let request = self
            .requests
            .remove(&request_id)
            .ok_or(PlaybackPlanError::InvalidBounds)?;
        let mut report = CancellationReport {
            request_id,
            transferred_owners: Vec::new(),
            cancelled_chunks: Vec::new(),
            cancelled_bytes,
            waste_bytes,
        };
        for chunk_index in request.chunks {
            let chunk = self
                .chunks
                .get_mut(&chunk_index)
                .ok_or(PlaybackPlanError::InvalidBounds)?;
            if chunk.owner == request_id {
                if let Some(next_owner) = chunk.subscribers.pop_first() {
                    chunk.owner = next_owner;
                    report.transferred_owners.push((chunk_index, next_owner));
                } else {
                    report.cancelled_chunks.push(chunk_index);
                }
            } else {
                chunk.subscribers.remove(&request_id);
            }
        }
        for index in &report.cancelled_chunks {
            self.chunks.remove(index);
        }
        self.metrics = metrics;
        Ok(Some(report))
    }

    /// Cancels every request older than `generation`, in request-ID order.
    pub fn cancel_before_generation(
        &mut self,
        generation: u64,
        received_bytes: &[(usize, u64)],
    ) -> Result<Vec<CancellationReport>, PlaybackPlanError> {
        let stale: Vec<u64> = self
            .requests
            .iter()
            .filter_map(|(id, request)| (request.generation < generation).then_some(*id))
            .collect();
        let mut reports = Vec::with_capacity(stale.len());
        for request_id in stale {
            if let Some(report) = self.cancel(request_id, received_bytes)? {
                reports.push(report);
            }
        }
        Ok(reports)
    }

    pub const fn metrics(&self) -> StreamMetrics {
        self.metrics
    }
}
