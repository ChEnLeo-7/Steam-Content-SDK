//! Streaming reads served by the same bounded chunk source the download engine uses.

use sc_download::{DownloadError, SharedChunkSource};
use sc_stream::{ChunkRead, ChunkReader};
use sc_types::ManifestChunk;
use std::time::Duration;

/// Absolute ceiling on transient retries for one streamed chunk.
///
/// All public stream settings are validated against this ceiling before network or resolver work begins.
pub const MAX_STREAM_RETRY_LIMIT: u32 = 8;

const INITIAL_RETRY_DELAY: Duration = Duration::from_millis(5);
const MAX_RETRY_DELAY: Duration = Duration::from_millis(40);

/// Fetches the chunks a streaming reader asks for through a shared chunk source.
///
/// `RangeStream` reads and prefetches through `ChunkReader`, so presenting the scheduler's source here
/// means one file is fetched once and the stream's cache sees every byte the engine served. Retries are
/// bounded by the caller's limit and only a transport failure is retried: a missing chunk or a rejected
/// plan is returned at once, so no read can spin.
pub struct SourceChunkReader<S> {
    source: S,
    retry_limit: u32,
    retries: std::sync::atomic::AtomicU64,
}

impl<S> SourceChunkReader<S> {
    /// Wraps a source with an explicit ceiling on retries of transient failures.
    pub const fn new(source: S, retry_limit: u32) -> Self {
        Self {
            source,
            retry_limit,
            retries: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Retries this reader has performed. Counted, never inferred from a successful read.
    pub fn retries(&self) -> u64 {
        self.retries.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Returns the wrapped source.
    pub fn into_inner(self) -> S {
        self.source
    }
}

/// Whether a failed read may be attempted again under the caller's ceiling.
fn is_retryable(error: &DownloadError) -> bool {
    matches!(
        error,
        DownloadError::Source(_)
            | DownloadError::TransportConnect
            | DownloadError::TransportTls
            | DownloadError::TransportBody
    )
}

fn retry_delay(retry: u32) -> Duration {
    let shift = retry.saturating_sub(1).min(3);
    INITIAL_RETRY_DELAY
        .checked_mul(1_u32 << shift)
        .unwrap_or(MAX_RETRY_DELAY)
        .min(MAX_RETRY_DELAY)
}

impl<S: SharedChunkSource + 'static> ChunkReader for SourceChunkReader<S> {
    type Error = DownloadError;

    fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        self.read_chunk_measured(chunk).map(|read| read.payload)
    }

    fn read_chunk_measured(&self, chunk: &ManifestChunk) -> Result<ChunkRead, Self::Error> {
        self.read_chunk_measured_cancellable(chunk, &sc_stream::ChunkReadCancellation::new())
    }

    fn read_chunk_measured_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_stream::ChunkReadCancellation,
    ) -> Result<ChunkRead, Self::Error> {
        let mut attempt = 0_u32;
        let mut source_micros = 0_u64;
        let mut decode_micros = 0_u64;
        loop {
            if cancellation.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            match self
                .source
                .fetch_with_telemetry_cancellable(chunk, cancellation)
            {
                Ok(fetch) => {
                    source_micros = source_micros.saturating_add(fetch.source_micros);
                    decode_micros = decode_micros.saturating_add(fetch.decode_micros);
                    if cancellation.is_cancelled() {
                        return Err(DownloadError::Cancelled);
                    }
                    return Ok(ChunkRead {
                        payload: fetch.payload,
                        source_micros,
                        decode_micros,
                        cdn_provider: fetch.cdn_provider,
                        cdn_host: fetch.cdn_host,
                    });
                }
                Err(DownloadError::Cancelled) => return Err(DownloadError::Cancelled),
                Err(error) if attempt < self.retry_limit && is_retryable(&error) => {
                    attempt = attempt.saturating_add(1);
                    self.retries
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let deadline = std::time::Instant::now() + retry_delay(attempt);
                    while std::time::Instant::now() < deadline {
                        if cancellation.is_cancelled() {
                            return Err(DownloadError::Cancelled);
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_stream::RangeStream;
    use sc_types::{ChunkCompression, ChunkId, ManifestFile, RelativePath};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// Serves fixed payloads and fails a bounded number of times first, so a retry can be observed.
    struct FakeSource {
        payloads: HashMap<ChunkId, Vec<u8>>,
        failures: Mutex<HashMap<ChunkId, u32>>,
        /// Identities answered with [`DownloadError::SourcePermanent`], which a retry ceiling must not repeat.
        refused: Mutex<std::collections::HashSet<ChunkId>>,
        fetches: Arc<Mutex<u32>>,
    }

    impl FakeSource {
        fn new(payloads: impl IntoIterator<Item = (ChunkId, Vec<u8>)>) -> (Self, Arc<Mutex<u32>>) {
            let fetches = Arc::new(Mutex::new(0));
            (
                Self {
                    payloads: payloads.into_iter().collect(),
                    failures: Mutex::new(HashMap::new()),
                    refused: Mutex::new(std::collections::HashSet::new()),
                    fetches: Arc::clone(&fetches),
                },
                fetches,
            )
        }

        fn fail_first(&self, id: ChunkId, times: u32) {
            self.failures.lock().unwrap().insert(id, times);
        }

        /// Makes every fetch of `id` fail permanently, as a refused status or a malformed answer does.
        fn refuse(&self, id: ChunkId) {
            self.refused.lock().unwrap().insert(id);
        }
    }

    impl SharedChunkSource for FakeSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            *self.fetches.lock().unwrap() += 1;
            if self.refused.lock().unwrap().contains(&chunk.id) {
                return Err(DownloadError::SourcePermanent("status 404".to_owned()));
            }
            let mut failures = self.failures.lock().unwrap();
            let remaining = failures.entry(chunk.id).or_insert(0);
            if *remaining > 0 {
                *remaining -= 1;
                return Err(DownloadError::Source("transport failure".to_owned()));
            }
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    /// Steam's Adler-32 variant, which the stream validates a stored chunk against. The stream keeps its
    /// own copy private, so this test computes the same value independently rather than exporting it.
    fn steam_adler32(bytes: &[u8]) -> u32 {
        const BASE: u32 = 65_521;
        let mut first = 0_u32;
        let mut second = 0_u32;
        for byte in bytes {
            first = (first + u32::from(*byte)) % BASE;
            second = (second + first) % BASE;
        }
        (second << 16) | first
    }

    fn chunk_with_checksum(id: u8, offset: u64, payload: &[u8], checksum: u32) -> ManifestChunk {
        let mut chunk = chunk(id, offset, payload);
        chunk.checksum = checksum;
        chunk
    }

    fn chunk(id: u8, offset: u64, payload: &[u8]) -> ManifestChunk {
        let size = u64::try_from(payload.len()).unwrap();
        ManifestChunk {
            id: ChunkId::from_bytes([id; 20]),
            offset,
            compressed_size: size,
            uncompressed_size: size,
            checksum: steam_adler32(payload),
            compression: ChunkCompression::Stored,
        }
    }

    fn file(chunks: Vec<ManifestChunk>, size: u64) -> ManifestFile {
        ManifestFile {
            path: RelativePath::new("shared/data.bin").unwrap(),
            size,
            flags: 0,
            chunks,
        }
    }

    fn count(fetches: &Arc<Mutex<u32>>) -> u32 {
        *fetches.lock().unwrap()
    }

    #[test]
    fn serves_a_chunk_without_retrying() {
        let id = ChunkId::from_bytes([1; 20]);
        let (source, fetches) = FakeSource::new([(id, b"payload".to_vec())]);
        let reader = SourceChunkReader::new(source, 2);
        assert_eq!(
            reader.read_chunk(&chunk(1, 0, b"payload")).unwrap(),
            b"payload"
        );
        assert_eq!(reader.retries(), 0);
        assert_eq!(count(&fetches), 1);
    }

    #[test]
    fn retries_a_transport_failure_within_the_ceiling() {
        let id = ChunkId::from_bytes([2; 20]);
        let (source, fetches) = FakeSource::new([(id, b"payload".to_vec())]);
        source.fail_first(id, 2);
        let reader = SourceChunkReader::new(source, 2);
        assert_eq!(
            reader.read_chunk(&chunk(2, 0, b"payload")).unwrap(),
            b"payload"
        );
        assert_eq!(reader.retries(), 2);
        assert_eq!(count(&fetches), 3);
    }

    #[test]
    fn stops_at_the_retry_ceiling() {
        let id = ChunkId::from_bytes([3; 20]);
        let (source, fetches) = FakeSource::new([(id, b"payload".to_vec())]);
        source.fail_first(id, 3);
        let reader = SourceChunkReader::new(source, 1);
        assert!(matches!(
            reader.read_chunk(&chunk(3, 0, b"payload")),
            Err(DownloadError::Source(_))
        ));
        assert_eq!(reader.retries(), 1);
        assert_eq!(count(&fetches), 2);
    }

    #[test]
    fn does_not_retry_a_chunk_the_source_does_not_hold() {
        let (source, fetches) = FakeSource::new([]);
        let reader = SourceChunkReader::new(source, 4);
        assert!(matches!(
            reader.read_chunk(&chunk(4, 0, b"payload")),
            Err(DownloadError::MissingChunk(_))
        ));
        assert_eq!(reader.retries(), 0);
        assert_eq!(count(&fetches), 1);
    }

    #[test]
    fn the_stream_accepts_the_checksum_the_manifest_states() {
        // sc-stream validates a chunk's payload with Steam's Adler-32 and sc-depot states the same checksum
        // for a manifest chunk. If the two implementations ever diverged, every payload the manifest
        // describes would be rejected by the reader, so this pins them to one another.
        let first = ChunkId::from_bytes([21; 20]);
        let second = ChunkId::from_bytes([22; 20]);
        let (source, fetches) =
            FakeSource::new([(first, b"wxyz".to_vec()), (second, b"0123".to_vec())]);
        let manifest = ManifestFile {
            path: RelativePath::new("shared/checked.bin").unwrap(),
            size: 8,
            flags: 0,
            // The checksums come from sc-depot's implementation, not from this test's own copy.
            chunks: vec![
                chunk_with_checksum(21, 0, b"wxyz", sc_depot::chunk_checksum(b"wxyz")),
                chunk_with_checksum(22, 4, b"0123", sc_depot::chunk_checksum(b"0123")),
            ],
        };
        let stream = RangeStream::new(manifest, SourceChunkReader::new(source, 0), 64).unwrap();
        let mut bytes = [0_u8; 8];
        assert_eq!(stream.read_at(0, &mut bytes).unwrap(), 8);
        assert_eq!(&bytes, b"wxyz0123");
        assert_eq!(count(&fetches), 2);
    }

    #[test]
    fn a_permanent_source_failure_is_not_retried_under_the_ceiling() {
        // A refused status or a malformed answer is the service's own answer: the CDN client already walked
        // every candidate before returning it, so a fresh pass through this reader can only repeat the same
        // four requests and delay the failure. Only a transient `Source` failure earns the ceiling.
        let id = ChunkId::from_bytes([7; 20]);
        let (source, fetches) = FakeSource::new([(id, b"abcd".to_vec())]);
        source.refuse(id);
        let manifest = file(vec![chunk(7, 0, b"abcd")], 4);
        let reader = SourceChunkReader::new(source, 3);

        let error = reader.read_chunk(&manifest.chunks[0]).unwrap_err();

        assert!(
            matches!(error, DownloadError::SourcePermanent(_)),
            "{error:?}"
        );
        assert_eq!(
            count(&fetches),
            1,
            "a permanent failure must be attempted once"
        );
        assert_eq!(reader.retries(), 0);
    }

    #[test]
    fn streams_a_range_across_two_chunks_and_then_serves_it_from_cache() {
        let first = ChunkId::from_bytes([5; 20]);
        let second = ChunkId::from_bytes([6; 20]);
        let (source, fetches) =
            FakeSource::new([(first, b"abcd".to_vec()), (second, b"efgh".to_vec())]);
        let manifest = file(vec![chunk(5, 0, b"abcd"), chunk(6, 4, b"efgh")], 8);
        let stream = RangeStream::new(manifest, SourceChunkReader::new(source, 0), 64).unwrap();
        let mut bytes = [0_u8; 8];
        assert_eq!(stream.read_at(0, &mut bytes).unwrap(), 8);
        assert_eq!(&bytes, b"abcdefgh");
        // Each chunk was fetched once, and a second read of the same range comes from the cache.
        assert_eq!(count(&fetches), 2);
        let mut again = [0_u8; 8];
        assert_eq!(stream.read_at(0, &mut again).unwrap(), 8);
        assert_eq!(&again, b"abcdefgh");
        assert_eq!(count(&fetches), 2);
        assert!(stream.cache_stats().hits > 0);
    }
}
