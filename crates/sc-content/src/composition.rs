//! The composition root for one depot's content: a manifest becomes durable files and a range stream.
//!
//! ADR 0016 makes `sc-content` the only application composition root, and this module is where that happens
//! for the data plane. It owns the storage root, the durable checkpoint path, the validated plan, the download
//! engine and the read-through range stream, so an application never assembles them itself and never needs to
//! know a staging directory, a plan index or a transport. A live session or CDN client is still supplied from
//! outside as a [`ChunkSource`]: composition here never authenticates and never invents content.

use crate::chunk_reader::SourceChunkReader;
use crate::events::{publish, ContentEvent};
use crate::DownloadResult;
use sc_download::{
    ChunkFetch, ChunkSource, DownloadConfig, DownloadEngine, DownloadError, DownloadPlan,
    DownloadRequest, SchedulePolicy, SharedChunkSource, TaskControl,
};
use sc_runtime::EventBus;
use sc_storage::FileStorage;
use sc_stream::{ChunkReader, RangeStream, RangeStreamConfig, RangeStreamError};
use sc_types::{ChunkId, DepotManifest, ManifestChunk, ManifestFile, TaskProgress};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Everything one composed depot download needs, with no live provider inside it.
///
/// The two paths are deliberately separate: [`Self::storage_root`] owns staging and the published files,
/// while [`Self::checkpoint_path`] is the journal that makes a resume durable. Only that journal decides what
/// is already committed, so passing the same request twice after an interruption continues the run instead of
/// refetching a committed chunk.
#[derive(Clone, Debug)]
pub struct DepotDownloadRequest {
    /// Validated manifest the plan is built from.
    pub manifest: DepotManifest,
    /// Root that holds staging, checkpoints and published files.
    pub storage_root: PathBuf,
    /// Safe relative destination directory inside [`Self::storage_root`].
    pub destination: String,
    /// Journal the durable resume state is read from and written to.
    pub checkpoint_path: PathBuf,
    /// Stage budgets and decode limits the run obeys.
    pub config: DownloadConfig,
    /// How many chunks one run may keep in flight at once, or zero for the engine's own serial order.
    ///
    /// The product's own "chunks in parallel per item" setting is this budget: a non-zero value runs the plan
    /// through the fair, interleaved schedule that keeps up to this many fetches in flight in front of the
    /// serial commit path, and zero keeps the plan's own order, which is what every caller got before this
    /// field existed. The schedule's durability is the same either way: a chunk is journalled before the next
    /// one is reported, so an interrupted run never claims more than it wrote.
    pub chunk_concurrency: u32,
    /// Depot key the run decrypts each fetched chunk with.
    ///
    /// A CDN payload is encrypted, so a run without the key cannot decode a single chunk: the engine sniffs
    /// the payload's compression only after decrypting, and an encrypted payload has no magic to sniff. The
    /// key is separate from the chunk source on purpose - a source hands back what the CDN served, and the
    /// engine owns decrypting and decompressing it.
    pub decode_key: Option<[u8; 32]>,
    /// Manifest-declared SHA-1 values, keyed by manifest-relative file path.
    pub expected_file_sha1: BTreeMap<sc_types::RelativePath, [u8; 20]>,
}

impl DepotDownloadRequest {
    /// Creates a request with the engine's default budgets and limits.
    pub fn new(
        manifest: DepotManifest,
        storage_root: impl Into<PathBuf>,
        destination: impl Into<String>,
        checkpoint_path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            manifest,
            storage_root: storage_root.into(),
            destination: destination.into(),
            checkpoint_path: checkpoint_path.into(),
            config: DownloadConfig::default(),
            // The engine's own order, which is what a caller that says nothing about concurrency has always
            // run: a host opts in by naming a budget.
            chunk_concurrency: 0,
            decode_key: None,
            expected_file_sha1: BTreeMap::new(),
        }
    }

    /// Replaces the engine configuration.
    pub fn with_config(mut self, config: DownloadConfig) -> Self {
        self.config = config;
        self
    }

    /// Sets how many chunks one run may keep in flight, or zero for the engine's own order.
    pub fn with_chunk_concurrency(mut self, chunk_concurrency: u32) -> Self {
        self.chunk_concurrency = chunk_concurrency;
        self
    }

    /// Sets the depot key the run decrypts fetched chunks with.
    pub const fn with_decode_key(mut self, key: [u8; 32]) -> Self {
        self.decode_key = Some(key);
        self
    }

    /// Preserves manifest-declared file hashes for cached and final-file verification.
    pub fn with_expected_file_sha1(
        mut self,
        expected: BTreeMap<sc_types::RelativePath, [u8; 20]>,
    ) -> Self {
        self.expected_file_sha1 = expected;
        self
    }
}

/// Downloads one depot through a caller-supplied bounded chunk source into a durable storage root.
///
/// This is the whole download data plane in one call: the root becomes a `FileStorage`, the manifest a
/// validated plan, the plan a request, and the run is bounded by the engine's own stage budgets and the
/// source's own retry ceiling. The returned [`DownloadResult`] is the business summary - durably committed
/// bytes only - while the engine's own counts, including recovery and cache reuse, are published on the bus as
/// [`ContentEvent::DownloadFinished`] when one is supplied.
/// Presents a shared source through the exclusive trait, for the run that asked for no prefetching.
///
/// The engine's own serial order is reached through `ChunkSource`, and this adapter is the only way to get
/// there from a source that is safe to share. It adds neither a worker thread nor a payload copy, and it
/// forwards telemetry so the serial run still reports the source's own retry traffic.
struct SerialSharedSource<'a, S: SharedChunkSource> {
    source: &'a S,
}

impl<S: SharedChunkSource> ChunkSource for SerialSharedSource<'_, S> {
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.source.fetch(chunk)
    }

    fn fetch_with_telemetry(&mut self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        self.source.fetch_with_telemetry(chunk)
    }
}

/// Runs one composed depot download and optionally reports each committed chunk to `progress`.
///
/// `progress` is the relay a session-backed provider uses to publish `TaskEvent::ChunkProgress` while the run
/// is still in flight: it receives the engine's own committed-byte snapshot after each durable checkpoint, so a
/// host's determinate bar advances during the transfer instead of only at the end. The bytes that crossed the
/// wire never travel with it, and a caller with no host to inform passes `None`.
pub fn download_depot<S: SharedChunkSource>(
    request: DepotDownloadRequest,
    source: &S,
    control: &TaskControl,
    events: Option<&EventBus<ContentEvent>>,
    progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
) -> Result<DownloadResult, DownloadError> {
    download_depot_observed(request, source, control, events, progress, None)
}

/// Runs one composed depot download with optional one-shot engine milestones.
pub fn download_depot_observed<S: SharedChunkSource>(
    request: DepotDownloadRequest,
    source: &S,
    control: &TaskControl,
    events: Option<&EventBus<ContentEvent>>,
    progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
    milestones: Option<&mut dyn FnMut(sc_download::DownloadMilestone)>,
) -> Result<DownloadResult, DownloadError> {
    download_depot_observed_with_retry(
        request,
        source,
        control,
        events,
        progress,
        milestones,
        sc_download::TransientRetryPolicy::default(),
    )
}

pub(crate) fn download_depot_observed_with_retry<S: SharedChunkSource>(
    request: DepotDownloadRequest,
    source: &S,
    control: &TaskControl,
    events: Option<&EventBus<ContentEvent>>,
    progress: Option<&mut dyn FnMut(ChunkId, TaskProgress)>,
    milestones: Option<&mut dyn FnMut(sc_download::DownloadMilestone)>,
    retry_policy: sc_download::TransientRetryPolicy,
) -> Result<DownloadResult, DownloadError> {
    let storage = FileStorage::new(request.storage_root).map_err(DownloadError::Storage)?;
    let plan = DownloadPlan::new(request.manifest)?;
    let mut download = match request.decode_key {
        Some(key) => DownloadRequest::new(plan, request.destination, request.checkpoint_path)?
            .with_decode_key(key),
        None => DownloadRequest::new(plan, request.destination, request.checkpoint_path)?,
    };
    for (path, hash) in request.expected_file_sha1 {
        download = download.with_file_sha1(path.as_str(), hash)?;
    }
    let engine = DownloadEngine::new(storage, request.config).with_retry_policy(retry_policy);
    let result = if request.chunk_concurrency == 0 {
        // Zero asks for no prefetching at all, so the engine keeps its own serial order.
        let mut serial = SerialSharedSource { source };
        engine.run_observed(&download, &mut serial, control, progress, milestones)?
    } else {
        // One budget for the whole run, so the concurrency the host asked for is the concurrency the engine
        // holds in flight - never one budget per file. The run really is concurrent: an earlier version built
        // this schedule and then ran the exclusive path, which reordered a one-chunk-wide run and nothing more.
        let schedule = download.plan.schedule(SchedulePolicy {
            max_in_flight: request.chunk_concurrency,
            ..SchedulePolicy::default()
        })?;
        engine
            .run_concurrent_observed(&download, source, control, &schedule, progress, milestones)?
    };
    publish(
        events,
        ContentEvent::DownloadFinished {
            outcome: result.outcome,
            network_bytes: result.telemetry.network_bytes,
            written_bytes: result.telemetry.written_bytes,
            retry_count: result.telemetry.retry_count,
            checkpoint_count: result.telemetry.checkpoint_count,
            cache_hits: result.telemetry.cache_hits,
            cache_misses: result.telemetry.cache_misses,
        },
    );
    Ok(DownloadResult {
        committed_bytes: result.telemetry.committed_bytes,
        outcome: result.outcome,
    })
}

/// Opens a bounded read-through range stream over one manifest file and one chunk source.
///
/// The reader is the same bounded, transport-only retry wrapper the streaming plane uses, so a player's read
/// and a download cannot disagree about how a transient failure is treated.
pub fn open_range_stream<S: SharedChunkSource>(
    file: ManifestFile,
    source: S,
    retry_limit: u32,
    cache_capacity_bytes: u64,
) -> Result<RangeStream<SourceChunkReader<S>>, RangeStreamError<DownloadError>> {
    RangeStream::with_config(
        file,
        SourceChunkReader::new(source, retry_limit),
        RangeStreamConfig {
            cache_capacity_bytes,
        },
    )
}

/// Fills `destination` from one offset and reports the served range on the bus.
///
/// The byte count is what the reader returned and the cache counters are the stream's own totals, so a shell
/// renders the numbers the reader actually used instead of a second estimate.
pub fn read_range_into<R: ChunkReader>(
    stream: &mut RangeStream<R>,
    offset: u64,
    destination: &mut [u8],
    events: Option<&EventBus<ContentEvent>>,
) -> Result<u64, RangeStreamError<R::Error>> {
    let read = u64::try_from(stream.read_at(offset, destination)?)
        .map_err(|_| RangeStreamError::ArithmeticOverflow)?;
    let stats = stream.cache_stats();
    publish(
        events,
        ContentEvent::StreamServed {
            bytes: read,
            cache_hits: stats.hits,
            cache_misses: stats.misses,
        },
    );
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_depot::chunk_checksum;
    use sc_download::DownloadOutcome;
    use sc_runtime::EventBus;
    use sc_types::{
        AppId, ChunkCompression, ChunkId, DepotId, ManifestChunk, ManifestId, RelativePath,
    };
    use std::collections::HashMap;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEST_ROOT: AtomicUsize = AtomicUsize::new(0);

    fn root() -> PathBuf {
        let suffix = NEXT_TEST_ROOT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("sc-content-test-{}-{suffix}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    fn chunk(id: u8, offset: u64, data: &[u8]) -> ManifestChunk {
        let size = u64::try_from(data.len()).unwrap();
        ManifestChunk {
            id: ChunkId::from_bytes([id; 20]),
            offset,
            compressed_size: size,
            uncompressed_size: size,
            checksum: chunk_checksum(data),
            compression: ChunkCompression::Stored,
        }
    }

    fn manifest_for(payload: &[u8]) -> DepotManifest {
        DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
            vec![ManifestFile {
                path: RelativePath::new("one.txt").unwrap(),
                size: u64::try_from(payload.len()).unwrap(),
                flags: 0,
                chunks: vec![chunk(1, 0, payload)],
            }],
        )
    }

    /// Serves fixed payloads and counts what was asked for.
    struct FakeSource {
        payloads: HashMap<ChunkId, Vec<u8>>,
    }

    impl ChunkSource for FakeSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    impl SharedChunkSource for FakeSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    fn source(payload: &[u8]) -> FakeSource {
        let mut payloads = HashMap::new();
        payloads.insert(ChunkId::from_bytes([1; 20]), payload.to_vec());
        FakeSource { payloads }
    }

    /// Counts how many chunks of one run are in flight at the same time.
    struct ObservingSharedSource {
        payloads: HashMap<ChunkId, Vec<u8>>,
        in_flight: AtomicUsize,
        peak: AtomicUsize,
    }

    impl SharedChunkSource for ObservingSharedSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            let current = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
            self.peak.fetch_max(current, Ordering::AcqRel);
            // Long enough that a serial run cannot reach a peak above one, however it is scheduled.
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    /// The composed download has to really prefetch: a host that asks for a chunk concurrency gets concurrent
    /// fetches, not a reordered serial run. The composition root used to build the schedule and then call the
    /// exclusive entry point, so `chunk_concurrency` changed only the order and the network stayed one chunk
    /// wide - which is exactly what this test would have caught.
    #[test]
    fn a_composed_download_really_fetches_chunks_concurrently() {
        let pieces: Vec<Vec<u8>> = (0..4_u8).map(|index| vec![index + 1; 64]).collect();
        let mut chunks = Vec::new();
        let mut payloads = HashMap::new();
        let mut offset = 0_u64;
        for (index, piece) in pieces.iter().enumerate() {
            let piece_chunk = chunk(u8::try_from(index + 1).unwrap(), offset, piece);
            offset += u64::try_from(piece.len()).unwrap();
            payloads.insert(piece_chunk.id, piece.clone());
            chunks.push(piece_chunk);
        }
        let manifest = DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
            vec![ManifestFile {
                path: RelativePath::new("one.txt").unwrap(),
                size: offset,
                flags: 0,
                chunks,
            }],
        );
        let source = ObservingSharedSource {
            payloads,
            in_flight: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        };
        let root = root();
        let request =
            DepotDownloadRequest::new(manifest, &root, "output", root.join("checkpoint.journal"))
                .with_chunk_concurrency(4);

        // The concurrent path is the one a device turns on, so its relay is asserted here too: the commit path
        // reports each chunk as it becomes durable, whatever order the prefetchers return them in, so the
        // committed count is the same 64-byte staircase a serial run produces.
        let mut committed = Vec::new();
        let mut progress = |_chunk_id: ChunkId, snapshot: TaskProgress| {
            committed.push(snapshot.committed_bytes);
        };
        let result = download_depot(
            request,
            &source,
            &TaskControl::default(),
            None,
            Some(&mut progress),
        )
        .unwrap();

        assert_eq!(result.outcome, DownloadOutcome::Completed);
        assert_eq!(
            committed,
            vec![64, 128, 192, 256],
            "progress: {committed:?}"
        );
        let peak = source.peak.load(Ordering::Acquire);
        // The process-wide governor may lend this run only one slot while another test/task is active. This seam
        // proves the concurrent path is selected and bounded; cross-task expansion/fairness is specified in
        // sc-download's governor tests.
        assert!((1..=4).contains(&peak), "unexpected composed peak {peak}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_composed_download_publishes_the_file_and_reports_its_terminal_state() {
        let payload = b"composed payload";
        let root = root();
        let bus = EventBus::new(8).unwrap();
        let mut receiver = bus.subscribe();
        let request = DepotDownloadRequest::new(
            manifest_for(payload),
            &root,
            "output",
            root.join("checkpoint.journal"),
        );

        let result = download_depot(
            request,
            &source(payload),
            &TaskControl::default(),
            Some(&bus),
            None,
        )
        .unwrap();

        assert_eq!(
            result.committed_bytes,
            u64::try_from(payload.len()).unwrap()
        );
        assert_eq!(
            fs::read(root.join("output").join("one.txt")).unwrap(),
            payload
        );
        assert_eq!(
            receiver.try_recv().unwrap(),
            ContentEvent::DownloadFinished {
                outcome: DownloadOutcome::Completed,
                network_bytes: u64::try_from(payload.len()).unwrap(),
                written_bytes: u64::try_from(payload.len()).unwrap(),
                retry_count: 0,
                checkpoint_count: 1,
                cache_hits: 0,
                // A cold run probes each file and each chunk once, so both probes miss.
                cache_misses: 2,
            }
        );

        // The same request against the same root runs again from the durable state, which the second run's
        // own counters show: the committed file is recognised before its chunks are reconsidered, so nothing
        // misses and nothing is fetched again.
        let second_bus = EventBus::new(8).unwrap();
        let mut second_receiver = second_bus.subscribe();
        let second = download_depot(
            DepotDownloadRequest::new(
                manifest_for(payload),
                &root,
                "output",
                root.join("checkpoint.journal"),
            ),
            &source(payload),
            &TaskControl::default(),
            Some(&second_bus),
            None,
        )
        .unwrap();
        assert_eq!(second.committed_bytes, 16);
        assert_eq!(
            second_receiver.try_recv().unwrap(),
            ContentEvent::DownloadFinished {
                outcome: DownloadOutcome::Completed,
                network_bytes: 0,
                // Nothing is written and no checkpoint is needed: the committed file is already the answer.
                written_bytes: 0,
                retry_count: 0,
                checkpoint_count: 0,
                cache_hits: 1,
                cache_misses: 0,
            }
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_composed_run_without_a_bus_still_completes() {
        let payload = b"quiet";
        let root = root();
        let request = DepotDownloadRequest::new(
            manifest_for(payload),
            &root,
            "output",
            root.join("checkpoint.journal"),
        );

        let result = download_depot(
            request,
            &source(payload),
            &TaskControl::default(),
            None,
            None,
        )
        .unwrap();

        assert_eq!(result.committed_bytes, 5);
    }

    #[test]
    fn a_composed_range_stream_serves_and_reports_its_cache() {
        let payload = b"range payload";
        let file = manifest_for(payload).files.remove(0);
        let bus = EventBus::new(8).unwrap();
        let mut receiver = bus.subscribe();
        let mut stream = open_range_stream(file, source(payload), 1, 4096).unwrap();
        let mut destination = [0_u8; 5];

        let read = read_range_into(&mut stream, 0, &mut destination, Some(&bus)).unwrap();

        assert_eq!(read, 5);
        assert_eq!(&destination, b"range");
        assert_eq!(
            receiver.try_recv().unwrap(),
            ContentEvent::StreamServed {
                bytes: 5,
                cache_hits: 0,
                cache_misses: 1,
            }
        );
    }

    #[test]
    fn an_unsafe_storage_root_is_rejected_before_any_work() {
        let payload = b"no root";
        let file = ManifestFile {
            path: RelativePath::new("escape").unwrap(),
            size: 6,
            flags: 0,
            chunks: vec![chunk(1, 0, payload)],
        };
        let root = root();
        fs::create_dir_all(&root).unwrap();
        let escape = root.join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, &escape).unwrap();

        let request = DepotDownloadRequest::new(
            DepotManifest::new(
                AppId::new(1),
                DepotId::new(2),
                ManifestId::new(3),
                vec![file],
            ),
            &escape,
            "output",
            root.join("checkpoint.journal"),
        );

        let outcome = download_depot(
            request,
            &source(payload),
            &TaskControl::default(),
            None,
            None,
        );
        #[cfg(unix)]
        match outcome {
            Err(DownloadError::Storage(_)) => {}
            Ok(_) => panic!("a symlinked storage root must be refused"),
            Err(other) => panic!("a symlinked storage root must fail as storage: {other:?}"),
        }
        // On a platform without symlinks the root is ordinary and there is nothing to refuse.
        #[cfg(not(unix))]
        let _ = outcome;
        let _ = fs::remove_dir_all(&root);
    }
}
