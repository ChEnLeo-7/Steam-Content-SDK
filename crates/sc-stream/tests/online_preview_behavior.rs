use sc_stream::{ChunkReader, PlaybackDemand, RangeStream};
use sc_types::{ChunkCompression, ChunkId, ManifestChunk, ManifestFile, RelativePath};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

fn executor_test_guard() -> MutexGuard<'static, ()> {
    static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
    GUARD
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Default)]
struct BlockingState {
    started: Vec<u8>,
    threads: HashSet<ThreadId>,
    active: usize,
    peak: usize,
    released: bool,
}

#[derive(Clone)]
struct BlockingReader {
    payloads: Arc<BTreeMap<ChunkId, Vec<u8>>>,
    state: Arc<(Mutex<BlockingState>, Condvar)>,
}

impl ChunkReader for BlockingReader {
    type Error = &'static str;

    fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        let marker = chunk.id.as_bytes()[0];
        let (lock, wake) = &*self.state;
        let mut state = lock.lock().unwrap();
        state.started.push(marker);
        state.threads.insert(std::thread::current().id());
        state.active += 1;
        state.peak = state.peak.max(state.active);
        wake.notify_all();
        while !state.released {
            state = wake.wait(state).unwrap();
        }
        state.active -= 1;
        wake.notify_all();
        self.payloads.get(&chunk.id).cloned().ok_or("missing")
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    const BASE: u32 = 65_521;
    let (mut a, mut b) = (0_u32, 0_u32);
    for byte in bytes {
        a = (a + u32::from(*byte)) % BASE;
        b = (b + a) % BASE;
    }
    (b << 16) | a
}

fn fixture(
    count: u8,
) -> (
    ManifestFile,
    BlockingReader,
    Arc<(Mutex<BlockingState>, Condvar)>,
) {
    let mut chunks = Vec::new();
    let mut payloads = BTreeMap::new();
    for index in 0..count {
        let marker = index + 1;
        let bytes = vec![marker; 4];
        let id = ChunkId::from_bytes([marker; 20]);
        chunks.push(ManifestChunk {
            id,
            offset: u64::from(index) * 4,
            compressed_size: 4,
            uncompressed_size: 4,
            checksum: checksum(&bytes),
            compression: ChunkCompression::Stored,
        });
        payloads.insert(id, bytes);
    }
    let state = Arc::new((Mutex::new(BlockingState::default()), Condvar::new()));
    (
        ManifestFile {
            path: RelativePath::new("media/preview.bin").unwrap(),
            size: u64::from(count) * 4,
            flags: 0,
            chunks,
        },
        BlockingReader {
            payloads: Arc::new(payloads),
            state: Arc::clone(&state),
        },
        state,
    )
}

fn demand(position: u64) -> PlaybackDemand {
    PlaybackDemand {
        position,
        buffered_bytes: 0,
        throughput_bytes_per_second: 1_000,
        bitrate_bits_per_second: 8_000,
        rebuffered: false,
    }
}

#[test]
fn playback_demand_returns_without_waiting_and_speculation_is_bounded() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = RangeStream::new(file, reader, 48).unwrap();

    let before = Instant::now();
    stream.update_playback_demand(demand(0)).unwrap();
    assert!(before.elapsed() < Duration::from_millis(100));

    let (lock, wake) = &*state;
    let mut observed = lock.lock().unwrap();
    observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 2
        })
        .unwrap()
        .0;
    assert!((2..=4).contains(&observed.peak), "peak={}", observed.peak);
    assert!(observed.started.len() <= 4);
    observed.released = true;
    wake.notify_all();
}

#[test]
fn repeated_demands_share_one_stream_wide_four_worker_limit() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(24);
    let stream = RangeStream::new(file, reader, 96).unwrap();

    for position in [0, 16, 32, 48, 64] {
        stream.update_playback_demand(demand(position)).unwrap();
    }

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let mut observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 4
        })
        .unwrap()
        .0;
    assert_eq!(observed.peak, 4);
    assert_eq!(observed.started.len(), 4);
    observed.released = true;
    wake.notify_all();
}

#[test]
fn speculative_jobs_reuse_a_fixed_process_executor() {
    let _guard = executor_test_guard();
    let mut observed_threads = HashSet::new();

    for _ in 0..6 {
        let (file, reader, state) = fixture(8);
        state.0.lock().unwrap().released = true;
        let stream = RangeStream::new(file, reader, 16).unwrap();
        stream.update_playback_demand(demand(0)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while stream.telemetry().fetch_completed < stream.telemetry().fetch_started
            && Instant::now() < deadline
        {
            std::thread::yield_now();
        }
        observed_threads.extend(state.0.lock().unwrap().threads.iter().copied());
    }

    assert!(
        observed_threads.len() <= 8,
        "speculation created {} distinct worker threads",
        observed_threads.len()
    );
}

#[test]
fn two_streams_both_make_progress_under_speculative_load() {
    let _guard = executor_test_guard();
    let (first_file, first_reader, first_state) = fixture(12);
    let (second_file, second_reader, second_state) = fixture(12);
    let first = RangeStream::new(first_file, first_reader, 48).unwrap();
    let second = RangeStream::new(second_file, second_reader, 48).unwrap();

    first.update_playback_demand(demand(0)).unwrap();
    second.update_playback_demand(demand(0)).unwrap();

    for state in [&first_state, &second_state] {
        let (lock, wake) = &**state;
        let observed = lock.lock().unwrap();
        let observed = wake
            .wait_timeout_while(observed, Duration::from_secs(2), |value| {
                value.started.is_empty()
            })
            .unwrap()
            .0;
        assert!(!observed.started.is_empty());
    }
    for state in [first_state, second_state] {
        let (lock, wake) = &*state;
        let mut observed = lock.lock().unwrap();
        observed.released = true;
        wake.notify_all();
    }
}

#[test]
fn closing_a_stream_releases_queued_decoded_reservations() {
    let _guard = executor_test_guard();
    let (first_file, first_reader, first_state) = fixture(12);
    let (second_file, second_reader, second_state) = fixture(12);
    let first = RangeStream::new(first_file, first_reader, 48).unwrap();
    let second = RangeStream::new(second_file, second_reader, 48).unwrap();
    first.update_playback_demand(demand(0)).unwrap();
    second.update_playback_demand(demand(0)).unwrap();

    for state in [&first_state, &second_state] {
        let (lock, wake) = &**state;
        let observed = lock.lock().unwrap();
        drop(
            wake.wait_timeout_while(observed, Duration::from_secs(2), |value| {
                value.started.len() < 4
            })
            .unwrap()
            .0,
        );
    }

    let (queued_file, queued_reader, queued_state) = fixture(8);
    let queued = RangeStream::new(queued_file, queued_reader, 16).unwrap();
    queued.update_playback_demand(demand(0)).unwrap();
    assert_eq!(queued.decoded_memory_snapshot().reserved_bytes, 16);
    assert!(queued.close());
    assert_eq!(queued.decoded_memory_snapshot().reserved_bytes, 0);
    assert!(queued_state.0.lock().unwrap().started.is_empty());

    for state in [first_state, second_state] {
        let (lock, wake) = &*state;
        let mut observed = lock.lock().unwrap();
        observed.released = true;
        wake.notify_all();
    }
}

#[test]
fn inflight_decoded_reservations_and_cache_never_exceed_capacity() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(8);
    let stream = RangeStream::new(file, reader, 12).unwrap();
    stream.update_playback_demand(demand(0)).unwrap();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let mut observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 3
        })
        .unwrap()
        .0;
    let memory = stream.decoded_memory_snapshot();
    assert_eq!(memory.reserved_bytes, 12);
    assert_eq!(memory.cached_bytes, 0);
    assert!(memory.cached_bytes + memory.reserved_bytes <= memory.capacity_bytes);
    observed.released = true;
    wake.notify_all();
    drop(observed);

    let deadline = Instant::now() + Duration::from_secs(2);
    while stream.decoded_memory_snapshot().reserved_bytes != 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    let memory = stream.decoded_memory_snapshot();
    assert_eq!(memory.reserved_bytes, 0);
    assert!(memory.cached_bytes <= memory.capacity_bytes);
}

#[test]
fn close_is_bounded_and_fences_late_workers_from_cache_admission() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(8);
    let stream = RangeStream::new(file, reader, 16).unwrap();
    stream.update_playback_demand(demand(0)).unwrap();
    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 4
        })
        .unwrap()
        .0;
    drop(observed);

    let before = Instant::now();
    assert!(stream.close());
    assert!(before.elapsed() < Duration::from_millis(500));
    let mut observed = lock.lock().unwrap();
    observed.released = true;
    wake.notify_all();
    drop(observed);

    let deadline = Instant::now() + Duration::from_secs(2);
    while stream.decoded_memory_snapshot().reserved_bytes != 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    let memory = stream.decoded_memory_snapshot();
    assert_eq!(memory.reserved_bytes, 0);
    assert_eq!(memory.cached_bytes, 0);
}

#[test]
fn foreground_joins_one_inflight_chunk_instead_of_starting_a_duplicate() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(8);
    let stream = Arc::new(RangeStream::new(file, reader, 32).unwrap());
    stream.update_playback_demand(demand(0)).unwrap();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let mut observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            !value.started.contains(&1)
        })
        .unwrap()
        .0;
    drop(observed);

    let foreground = Arc::clone(&stream);
    let read = std::thread::spawn(move || {
        let mut byte = [0_u8; 1];
        foreground.read_at(0, &mut byte).map(|_| byte)
    });
    std::thread::sleep(Duration::from_millis(30));
    observed = lock.lock().unwrap();
    assert_eq!(
        observed
            .started
            .iter()
            .filter(|marker| **marker == 1)
            .count(),
        1
    );
    observed.released = true;
    wake.notify_all();
    drop(observed);

    assert_eq!(read.join().unwrap().unwrap(), [1]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while stream.telemetry().fetch_started != stream.telemetry().fetch_completed
        && Instant::now() < deadline
    {
        std::thread::yield_now();
    }
    let telemetry = stream.telemetry();
    assert_eq!(telemetry.fetch_started, telemetry.fetch_completed);
    assert!(telemetry.deduplicated >= 1);
    assert!(telemetry.foreground_waits <= 1);
}

#[test]
fn foreground_and_completed_speculation_share_one_cache_byte_budget() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(8);
    let stream = RangeStream::new(file, reader, 8).unwrap();
    stream.update_playback_demand(demand(0)).unwrap();
    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let mut observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 2
        })
        .unwrap()
        .0;
    observed.released = true;
    wake.notify_all();
    drop(observed);
    let deadline = Instant::now() + Duration::from_secs(2);
    while stream.telemetry().fetch_completed < 2 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    let mut byte = [0_u8; 1];
    stream.read_at(20, &mut byte).unwrap();
    assert!(stream.cache_stats().bytes <= 8);
    assert!(stream.cache_stats().entries <= 2);
}

#[test]
fn a_new_generation_discards_completion_from_old_speculation() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = RangeStream::new(file, reader, 48).unwrap();
    stream.update_playback_demand(demand(0)).unwrap();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let mut observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 2
        })
        .unwrap()
        .0;
    drop(observed);

    // Position advancement is normal playback. The explicit cancellation is the atomic seek boundary.
    stream.cancel_playback_demand().unwrap();
    let generation = stream
        .update_playback_demand(demand(32))
        .unwrap()
        .generation;
    observed = lock.lock().unwrap();
    observed.released = true;
    wake.notify_all();
    drop(observed);

    let deadline = Instant::now() + Duration::from_secs(2);
    while {
        let telemetry = stream.telemetry();
        telemetry.fetch_completed + telemetry.fetch_failed < telemetry.fetch_started
            && Instant::now() < deadline
    } {
        std::thread::yield_now();
    }
    assert_eq!(stream.buffer_snapshot().generation, generation);
    assert!(stream.telemetry().stale_completions >= 1);
}
