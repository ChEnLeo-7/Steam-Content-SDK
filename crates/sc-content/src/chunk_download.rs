//! Bounded chunk downloads over any chunk source, with checksum accounting.

use crate::events::{publish, ContentEvent};
use sc_depot::chunk_checksum;
use sc_download::{ChunkSource, DownloadError};
use sc_runtime::EventBus;
use sc_types::ManifestChunk;

/// The bounds one download obeys. Concurrency is supplied by the source's own shared boundary; this type
/// bounds how much one call takes on and how many times it may retry a single chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkDownloadLimits {
    /// Greatest number of chunks one call fetches.
    pub max_chunks: u32,
    /// Greatest number of retries one chunk may cost after its first attempt.
    pub max_attempts_per_chunk: u32,
}

impl Default for ChunkDownloadLimits {
    fn default() -> Self {
        // A manifest-sized sweep with two retries per chunk: bounded on both axes, never unbounded.
        Self {
            max_chunks: 4096,
            max_attempts_per_chunk: 2,
        }
    }
}

/// What one bounded download observed.
///
/// Counts only: no chunk byte, path or checksum is retained here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ChunkDownloadReport {
    /// Chunks whose bytes arrived.
    pub downloaded: u32,
    /// Retries spent on chunks whose first attempt failed transiently.
    pub retried: u32,
    /// Fetched chunks whose bytes match the checksum the manifest states.
    pub matched: u32,
    /// Fetched chunks whose bytes do not match it.
    pub mismatched: u32,
    /// Fetched chunks whose checksum is absent or zero, so no comparison was possible.
    pub absent: u32,
    /// Chunks the ceiling stopped this call from fetching.
    pub not_fetched: u32,
    /// Total bytes received.
    pub bytes: u64,
}

impl ChunkDownloadReport {
    /// Every chunk this call took responsibility for.
    pub const fn total(&self) -> u32 {
        self.downloaded.saturating_add(self.not_fetched)
    }
}

/// Whether a failed fetch may be attempted again under the caller's ceiling.
fn is_retryable(error: &DownloadError) -> bool {
    matches!(error, DownloadError::Source(_))
}

/// One chunk a caller expects to fetch.
///
/// It carries exactly what a fetch, a decode and a checksum comparison need: the identity and compressed size
/// a request states, the decompressed size and checksum the manifest states for the payload. Compression is
/// deliberately absent: a real chunk declares its own method in its first four decrypted bytes, which is what
/// [`sc_depot::decode_self_describing_chunk`] reads. The checksum a manifest states is Steam's Adler-32 over
/// the **decompressed** payload, so a caller must supply decoded bytes for it to mean anything.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExpectedChunk {
    /// Chunk identity the request names.
    pub id: sc_types::ChunkId,
    /// Compressed size the request states.
    pub compressed_size: u64,
    /// Checksum the received payload must carry; zero means the manifest states none.
    pub checksum: u32,
    /// Decompressed size the manifest states for this chunk.
    pub uncompressed_size: u64,
}

/// The bounded loop both entry points share, driven by an accessor and a fetch.
fn run<C, A, F>(
    items: &[C],
    accessor: A,
    mut fetch: F,
    limits: ChunkDownloadLimits,
    events: Option<&EventBus<ContentEvent>>,
) -> Result<ChunkDownloadReport, DownloadError>
where
    A: Fn(&C) -> (sc_types::ChunkId, u64, u32),
    F: FnMut(&C) -> Result<Vec<u8>, DownloadError>,
{
    let mut report = ChunkDownloadReport::default();
    let taken = u32::try_from(items.len())
        .unwrap_or(u32::MAX)
        .min(limits.max_chunks);
    let taken = usize::try_from(taken).unwrap_or(usize::MAX);
    for item in items.iter().take(taken) {
        let (_, _, checksum) = accessor(item);
        let mut attempt = 0_u32;
        let payload = loop {
            match fetch(item) {
                Ok(payload) => break payload,
                Err(error) if attempt < limits.max_attempts_per_chunk && is_retryable(&error) => {
                    attempt = attempt.saturating_add(1);
                    report.retried = report.retried.saturating_add(1);
                }
                Err(error) => return Err(error),
            }
        };
        report.downloaded = report.downloaded.saturating_add(1);
        report.bytes = report
            .bytes
            .saturating_add(u64::try_from(payload.len()).unwrap_or(u64::MAX));
        match checksum {
            0 => report.absent = report.absent.saturating_add(1),
            expected if chunk_checksum(&payload) == expected => {
                report.matched = report.matched.saturating_add(1);
            }
            _ => report.mismatched = report.mismatched.saturating_add(1),
        }
    }
    report.not_fetched = u32::try_from(items.len())
        .unwrap_or(u32::MAX)
        .saturating_sub(report.downloaded);
    publish(
        events,
        ContentEvent::ChunksFetched {
            downloaded: report.downloaded,
            retried: report.retried,
            bytes: report.bytes,
        },
    );
    publish(
        events,
        ContentEvent::ChunksVerified {
            matched: report.matched,
            mismatched: report.mismatched,
            absent: report.absent,
            missing: report.not_fetched,
        },
    );
    Ok(report)
}

/// Fetches chunks in order through a chunk source and counts what their bytes are worth.
///
/// Only a transport failure is retried, and only up to the ceiling: a source that keeps failing returns
/// its error rather than being called forever. A chunk whose checksum is absent or zero cannot be compared
/// and is counted as absent, so "nothing to check" never becomes "checked and equal". The comparison uses
/// the same checksum rule as [`sc_depot::verify_chunk_checksums`].
pub fn download_chunks<S: ChunkSource>(
    source: &mut S,
    chunks: &[ManifestChunk],
    limits: ChunkDownloadLimits,
) -> Result<ChunkDownloadReport, DownloadError> {
    run(
        chunks,
        |chunk| (chunk.id, chunk.compressed_size, chunk.checksum),
        |chunk| source.fetch(chunk),
        limits,
        None,
    )
}

/// Fetches expected chunks in order through a caller-supplied fetch and counts what their payloads are worth.
///
/// This is the entry point for a caller that holds the fields a request needs but no download model - a real
/// Steam manifest, whose intermediate model records no compression - so the fetch-and-verify path does not
/// depend on metadata this path never uses. Bounds and retry rules are those of [`download_chunks`].
pub fn download_expected_chunks<F>(
    fetch: &mut F,
    chunks: &[ExpectedChunk],
    limits: ChunkDownloadLimits,
) -> Result<ChunkDownloadReport, DownloadError>
where
    F: FnMut(&ExpectedChunk) -> Result<Vec<u8>, DownloadError>,
{
    run(
        chunks,
        |chunk| (chunk.id, chunk.compressed_size, chunk.checksum),
        |chunk| fetch(chunk),
        limits,
        None,
    )
}

/// The same bounded download, reporting each stage on a bus as it completes.
///
/// Events carry counts and identities only, so a graphical shell can render progress without receiving a
/// path, a key, a token or a payload byte.
pub fn download_expected_chunks_with_events<F>(
    fetch: &mut F,
    chunks: &[ExpectedChunk],
    limits: ChunkDownloadLimits,
    events: &EventBus<ContentEvent>,
) -> Result<ChunkDownloadReport, DownloadError>
where
    F: FnMut(&ExpectedChunk) -> Result<Vec<u8>, DownloadError>,
{
    run(
        chunks,
        |chunk| (chunk.id, chunk.compressed_size, chunk.checksum),
        |chunk| fetch(chunk),
        limits,
        Some(events),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{ChunkCompression, ChunkId};
    use std::collections::HashMap;

    /// Serves fixed payloads and fails a bounded number of times first.
    struct FakeSource {
        payloads: HashMap<ChunkId, Vec<u8>>,
        failures: HashMap<ChunkId, u32>,
    }

    impl FakeSource {
        fn new(payloads: impl IntoIterator<Item = (ChunkId, Vec<u8>)>) -> Self {
            Self {
                payloads: payloads.into_iter().collect(),
                failures: HashMap::new(),
            }
        }

        fn fail_first(mut self, id: ChunkId, times: u32) -> Self {
            self.failures.insert(id, times);
            self
        }
    }

    impl ChunkSource for FakeSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let remaining = self.failures.entry(chunk.id).or_insert(0);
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

    fn id(byte: u8) -> ChunkId {
        ChunkId::from_bytes([byte; 20])
    }

    fn chunk(id: ChunkId, payload: &[u8], checksum: u32) -> ManifestChunk {
        let size = u64::try_from(payload.len()).unwrap();
        ManifestChunk {
            id,
            offset: 0,
            compressed_size: size,
            uncompressed_size: size,
            checksum,
            compression: ChunkCompression::Stored,
        }
    }

    #[test]
    fn counts_matches_mismatches_and_bytes() {
        let good = id(1);
        let bad = id(2);
        let mut source = FakeSource::new([(good, b"alpha".to_vec()), (bad, b"bravo".to_vec())]);
        let chunks = [
            chunk(good, b"alpha", chunk_checksum(b"alpha")),
            chunk(bad, b"bravo", chunk_checksum(b"not-bravo")),
        ];
        let report = download_chunks(&mut source, &chunks, ChunkDownloadLimits::default()).unwrap();
        assert_eq!(report.downloaded, 2);
        assert_eq!(report.matched, 1);
        assert_eq!(report.mismatched, 1);
        assert_eq!(report.absent, 0);
        assert_eq!(report.not_fetched, 0);
        assert_eq!(report.bytes, 10);
        assert_eq!(report.retried, 0);
        assert_eq!(report.total(), 2);
    }

    #[test]
    fn a_chunk_without_a_checksum_is_absent_rather_than_matched() {
        let only = id(3);
        let mut source = FakeSource::new([(only, b"alpha".to_vec())]);
        let chunks = [chunk(only, b"alpha", 0)];
        let report = download_chunks(&mut source, &chunks, ChunkDownloadLimits::default()).unwrap();
        assert_eq!(report.downloaded, 1);
        assert_eq!(report.absent, 1);
        assert_eq!(report.matched, 0);
        assert_eq!(report.mismatched, 0);
    }

    #[test]
    fn retries_a_transport_failure_within_the_ceiling() {
        let only = id(4);
        let mut source = FakeSource::new([(only, b"alpha".to_vec())]).fail_first(only, 1);
        let chunks = [chunk(only, b"alpha", chunk_checksum(b"alpha"))];
        let report = download_chunks(&mut source, &chunks, ChunkDownloadLimits::default()).unwrap();
        assert_eq!(report.downloaded, 1);
        assert_eq!(report.matched, 1);
        assert_eq!(report.retried, 1);
    }

    #[test]
    fn stops_at_the_retry_ceiling_instead_of_retrying_forever() {
        let only = id(5);
        let mut source = FakeSource::new([(only, b"alpha".to_vec())]).fail_first(only, 9);
        let chunks = [chunk(only, b"alpha", chunk_checksum(b"alpha"))];
        let limits = ChunkDownloadLimits {
            max_chunks: 8,
            max_attempts_per_chunk: 2,
        };
        assert!(matches!(
            download_chunks(&mut source, &chunks, limits),
            Err(DownloadError::Source(_))
        ));
    }

    #[test]
    fn does_not_retry_a_chunk_the_source_does_not_hold() {
        let only = id(6);
        let mut source = FakeSource::new([]);
        let chunks = [chunk(only, b"alpha", chunk_checksum(b"alpha"))];
        assert!(matches!(
            download_chunks(&mut source, &chunks, ChunkDownloadLimits::default()),
            Err(DownloadError::MissingChunk(_))
        ));
    }

    #[test]
    fn the_chunk_ceiling_bounds_one_call() {
        let first = id(7);
        let second = id(8);
        let third = id(9);
        let mut source = FakeSource::new([
            (first, b"alpha".to_vec()),
            (second, b"bravo".to_vec()),
            (third, b"charl".to_vec()),
        ]);
        let chunks = [
            chunk(first, b"alpha", chunk_checksum(b"alpha")),
            chunk(second, b"bravo", chunk_checksum(b"bravo")),
            chunk(third, b"charl", chunk_checksum(b"charl")),
        ];
        let limits = ChunkDownloadLimits {
            max_chunks: 2,
            max_attempts_per_chunk: 0,
        };
        let report = download_chunks(&mut source, &chunks, limits).unwrap();
        assert_eq!(report.downloaded, 2);
        assert_eq!(report.matched, 2);
        assert_eq!(report.not_fetched, 1);
        assert_eq!(report.total(), 3);
    }
    #[test]
    fn reports_each_stage_on_a_bus() {
        let bus = EventBus::new(8).unwrap();
        let mut receiver = bus.subscribe();
        let first = ExpectedChunk {
            id: id(20),
            compressed_size: 5,
            checksum: chunk_checksum(b"alpha"),
            uncompressed_size: 5,
        };
        let second = ExpectedChunk {
            id: id(21),
            compressed_size: 5,
            checksum: 0,
            uncompressed_size: 5,
        };
        let mut payloads = std::collections::HashMap::new();
        payloads.insert(first.id, b"alpha".to_vec());
        payloads.insert(second.id, b"charl".to_vec());
        let report = download_expected_chunks_with_events(
            &mut |chunk: &ExpectedChunk| {
                payloads
                    .get(&chunk.id)
                    .cloned()
                    .ok_or(DownloadError::MissingChunk(chunk.id))
            },
            &[first, second],
            ChunkDownloadLimits::default(),
            &bus,
        )
        .unwrap();
        assert_eq!(report.matched, 1);
        assert_eq!(
            receiver.try_recv().unwrap(),
            ContentEvent::ChunksFetched {
                downloaded: 2,
                retried: 0,
                bytes: 10,
            }
        );
        assert_eq!(
            receiver.try_recv().unwrap(),
            ContentEvent::ChunksVerified {
                matched: 1,
                mismatched: 0,
                absent: 1,
                missing: 0,
            }
        );
    }

    #[test]
    fn fetches_expected_chunks_without_a_download_model() {
        let first = ExpectedChunk {
            id: id(10),
            compressed_size: 5,
            checksum: chunk_checksum(b"alpha"),
            uncompressed_size: 5,
        };
        let second = ExpectedChunk {
            id: id(11),
            compressed_size: 5,
            checksum: chunk_checksum(b"not-bravo"),
            uncompressed_size: 5,
        };
        let third = ExpectedChunk {
            id: id(12),
            compressed_size: 5,
            checksum: 0,
            uncompressed_size: 5,
        };
        let mut payloads = std::collections::HashMap::new();
        payloads.insert(first.id, b"alpha".to_vec());
        payloads.insert(second.id, b"bravo".to_vec());
        payloads.insert(third.id, b"charl".to_vec());
        let report = download_expected_chunks(
            &mut |chunk: &ExpectedChunk| {
                payloads
                    .get(&chunk.id)
                    .cloned()
                    .ok_or(DownloadError::MissingChunk(chunk.id))
            },
            &[first, second, third],
            ChunkDownloadLimits::default(),
        )
        .unwrap();
        assert_eq!(report.downloaded, 3);
        assert_eq!(report.matched, 1);
        assert_eq!(report.mismatched, 1);
        assert_eq!(report.absent, 1);
        assert_eq!(report.bytes, 15);
        assert_eq!(report.not_fetched, 0);
    }

    #[test]
    fn an_expected_chunk_fetch_obeys_the_same_retry_ceiling() {
        let only = ExpectedChunk {
            id: id(13),
            compressed_size: 5,
            checksum: chunk_checksum(b"alpha"),
            uncompressed_size: 5,
        };
        let mut attempts = 0_u32;
        let report = download_expected_chunks(
            &mut |_chunk: &ExpectedChunk| {
                attempts = attempts.saturating_add(1);
                if attempts < 3 {
                    return Err(DownloadError::Source("transport failure".to_owned()));
                }
                Ok(b"alpha".to_vec())
            },
            &[only],
            ChunkDownloadLimits {
                max_chunks: 4,
                max_attempts_per_chunk: 2,
            },
        )
        .unwrap();
        assert_eq!(report.matched, 1);
        assert_eq!(report.retried, 2);

        let mut always = |_chunk: &ExpectedChunk| {
            Err::<Vec<u8>, _>(DownloadError::Source("transport failure".to_owned()))
        };
        assert!(matches!(
            download_expected_chunks(
                &mut always,
                &[only],
                ChunkDownloadLimits {
                    max_chunks: 4,
                    max_attempts_per_chunk: 1,
                },
            ),
            Err(DownloadError::Source(_))
        ));
    }
}
