use sc_stream::{ChunkRead, ChunkReadCancellation, ChunkReader, PlaybackDemand, RangeStream};
use sc_types::{ChunkCompression, ChunkId, ManifestChunk, ManifestFile, RelativePath};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

const EXPECTED_HEALTHY_WORKERS: usize = 32;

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
    cancelled: Vec<u8>,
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
        self.read_chunk_measured_cancellable(chunk, &ChunkReadCancellation::new())
            .map(|read| read.payload)
    }

    fn read_chunk_measured_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &ChunkReadCancellation,
    ) -> Result<ChunkRead, Self::Error> {
        let marker = chunk.id.as_bytes()[0];
        let (lock, wake) = &*self.state;
        let mut state = lock.lock().unwrap();
        state.started.push(marker);
        cancellation.record_received_bytes(1);
        state.threads.insert(std::thread::current().id());
        state.active += 1;
        state.peak = state.peak.max(state.active);
        wake.notify_all();
        while !state.released && !cancellation.is_cancelled() {
            state = wake
                .wait_timeout(state, Duration::from_millis(5))
                .unwrap()
                .0;
        }
        state.active -= 1;
        if cancellation.is_cancelled() {
            state.cancelled.push(marker);
            wake.notify_all();
            return Err("cancelled");
        }
        wake.notify_all();
        Ok(ChunkRead {
            payload: self.payloads.get(&chunk.id).cloned().ok_or("missing")?,
            source_micros: 0,
            decode_micros: 0,
            cdn_provider: 0,
            cdn_host: None,
        })
    }
}

#[derive(Clone)]
struct NonCooperativeReader(BlockingReader);

impl ChunkReader for NonCooperativeReader {
    type Error = &'static str;

    fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        let marker = chunk.id.as_bytes()[0];
        let (lock, wake) = &*self.0.state;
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
        self.0.payloads.get(&chunk.id).cloned().ok_or("missing")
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
fn an_empty_playback_window_does_not_speculate_the_foreground_chunk() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = RangeStream::new(file, reader, 48).unwrap();
    stream.update_playback_demand(demand(0)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let observed = state.0.lock().unwrap();
    assert!(
        !observed.started.contains(&1),
        "foreground chunk was speculated: {:?}",
        observed.started
    );
    drop(observed);
    state.0.lock().unwrap().released = true;
    state.1.notify_all();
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
    assert!(
        (2..=EXPECTED_HEALTHY_WORKERS).contains(&observed.peak),
        "peak={}",
        observed.peak
    );
    assert!(observed.started.len() <= EXPECTED_HEALTHY_WORKERS);
    observed.released = true;
    wake.notify_all();
}

#[test]
fn an_explicit_rebuffer_can_admit_eight_workers_without_network_throughput_hint() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(64);
    let stream = RangeStream::new(file, reader, 1024).unwrap();
    stream
        .update_playback_demand(PlaybackDemand {
            position: 0,
            buffered_bytes: 0,
            throughput_bytes_per_second: 0,
            bitrate_bits_per_second: 8_000,
            rebuffered: true,
        })
        .unwrap();
    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| value.peak < 7)
        .unwrap()
        .0;
    assert!(
        ((EXPECTED_HEALTHY_WORKERS - 1)..=EXPECTED_HEALTHY_WORKERS).contains(&observed.peak),
        "peak={}",
        observed.peak
    );
    drop(observed);
    state.0.lock().unwrap().released = true;
    state.1.notify_all();
}

#[test]
fn repeated_demands_with_a_satisfied_buffer_do_not_start_speculation() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(24);
    let stream = RangeStream::new(file, reader, 96).unwrap();

    for position in [0, 16, 32, 48, 64] {
        stream
            .update_playback_demand(PlaybackDemand {
                position,
                buffered_bytes: 100,
                throughput_bytes_per_second: 0,
                bitrate_bits_per_second: 8_000,
                rebuffered: false,
            })
            .unwrap();
    }

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let mut observed = wake
        .wait_timeout_while(observed, Duration::from_millis(100), |value| {
            value.started.is_empty()
        })
        .unwrap()
        .0;
    assert_eq!(observed.peak, 0);
    assert!(observed.started.is_empty());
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
        observed_threads.len() <= EXPECTED_HEALTHY_WORKERS,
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
    let deadline = Instant::now() + Duration::from_secs(2);
    while queued.decoded_memory_snapshot().reserved_bytes == 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(queued.decoded_memory_snapshot().reserved_bytes > 0);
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
    let (mut observed, timeout) = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 2
        })
        .unwrap();
    assert!(
        !timeout.timed_out(),
        "prefetch window did not start both chunks"
    );
    let memory = stream.decoded_memory_snapshot();
    assert!(memory.reserved_bytes <= memory.capacity_bytes);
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
fn foreground_cancels_inflight_speculation_without_waiting() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(8);
    let stream = Arc::new(RangeStream::new(file, reader, 32).unwrap());
    stream
        .update_playback_demand(PlaybackDemand {
            position: 0,
            buffered_bytes: 1,
            throughput_bytes_per_second: 1_000,
            bitrate_bits_per_second: 8_000,
            rebuffered: false,
        })
        .unwrap();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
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
    {
        let observed = lock.lock().unwrap();
        let observed = wake
            .wait_timeout_while(observed, Duration::from_secs(2), |value| {
                value.started.iter().filter(|marker| **marker == 1).count() < 2
                    || !value.cancelled.contains(&1)
            })
            .unwrap()
            .0;
        assert!(
            observed.cancelled.contains(&1),
            "overlapping speculation is cancelled"
        );
        assert_eq!(
            observed
                .started
                .iter()
                .filter(|marker| **marker == 1)
                .count(),
            2,
            "the speculative and foreground attempts both start"
        );
    }
    assert_eq!(stream.telemetry().foreground_waits, 0);

    let mut observed = lock.lock().unwrap();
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
    assert_eq!(telemetry.foreground_waits, 0);
    assert_eq!(telemetry.foreground_reused, 0);
    assert!(telemetry.cancelled_requests >= 1);
    assert!(telemetry.fetch_completed <= telemetry.fetch_started);
    assert_eq!(
        lock.lock()
            .unwrap()
            .started
            .iter()
            .filter(|marker| **marker == 1)
            .count(),
        2,
        "speculative overlap is cancelled and the foreground result is cached"
    );
}

#[test]
fn foreground_takeover_keeps_running_speculation_reserved_until_reader_returns() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(8);
    let stream = Arc::new(RangeStream::new(file, NonCooperativeReader(reader), 8).unwrap());
    stream
        .update_playback_demand(PlaybackDemand {
            position: 0,
            buffered_bytes: 1,
            throughput_bytes_per_second: 1_000,
            bitrate_bits_per_second: 8_000,
            rebuffered: false,
        })
        .unwrap();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            !value.started.contains(&2)
        })
        .unwrap()
        .0;
    assert!(observed.started.contains(&2));
    assert_eq!(stream.decoded_memory_snapshot().reserved_bytes, 8);
    drop(observed);

    let foreground = Arc::clone(&stream);
    let read = std::thread::spawn(move || {
        let mut byte = [0_u8; 1];
        foreground.read_at(4, &mut byte).map(|_| byte)
    });
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(stream.telemetry().foreground_waits, 0);
    {
        let observed = lock.lock().unwrap();
        assert!(
            observed.active >= 1,
            "cancelled reader is still physically active"
        );
        assert!(observed.peak <= 2, "takeover must respect worker capacity");
        assert_eq!(
            observed
                .started
                .iter()
                .filter(|marker| **marker == 2)
                .count(),
            1,
            "same chunk must not be fetched twice yet"
        );
    }
    assert_eq!(stream.decoded_memory_snapshot().reserved_bytes, 8);

    let mut observed = lock.lock().unwrap();
    observed.released = true;
    wake.notify_all();
    drop(observed);

    assert_eq!(read.join().unwrap().unwrap(), [2]);
    let observed = lock.lock().unwrap();
    assert!(
        observed.peak <= 2,
        "replacement starts only within worker capacity"
    );
    assert_eq!(
        observed
            .started
            .iter()
            .filter(|marker| **marker == 2)
            .count(),
        2
    );
    drop(observed);
    let memory = stream.decoded_memory_snapshot();
    assert!(memory.cached_bytes + memory.reserved_bytes <= memory.capacity_bytes);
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
fn a_new_generation_cancels_old_speculation_without_stale_completion() {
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
    assert_eq!(stream.telemetry().stale_completions, 0);
    assert!(stream.telemetry().cancelled_requests >= 1);
}

#[test]
fn concurrent_seeks_publish_only_the_latest_generation() {
    let _guard = executor_test_guard();
    let (file, reader, _) = fixture(12);
    let stream = Arc::new(RangeStream::new(file, reader, 48).unwrap());
    let mut seeks = (0..16)
        .map(|index| {
            let stream = Arc::clone(&stream);
            std::thread::spawn(move || stream.seek((index % 12) * 4).unwrap())
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|seek| seek.join().unwrap())
        .collect::<Vec<_>>();
    seeks.sort_unstable();
    assert_eq!(seeks, (1..=16).collect::<Vec<_>>());
    assert_eq!(stream.seek_generation(), 16);
}

#[test]
fn seek_cancels_a_running_foreground_read_as_normal_control_flow() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = Arc::new(RangeStream::new(file, reader, 48).unwrap());
    let reading = Arc::clone(&stream);
    let read = std::thread::spawn(move || {
        let mut byte = [0_u8; 1];
        reading.read_at(0, &mut byte)
    });

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.is_empty()
        })
        .unwrap()
        .0;
    assert_eq!(observed.started, vec![1]);
    drop(observed);

    assert_eq!(stream.seek(32).unwrap(), 1);
    assert!(matches!(
        read.join().unwrap(),
        Err(sc_stream::RangeStreamError::Cancelled)
    ));
    let telemetry = stream.telemetry();
    assert_eq!(telemetry.foreground_fetch_failed, 0);
    assert_eq!(telemetry.cancelled_requests, 1);
    assert_eq!(telemetry.cancelled_bytes, 1);
}

#[test]
fn close_interrupts_a_running_foreground_read_and_fences_cache_admission() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = Arc::new(RangeStream::new(file, reader, 48).unwrap());
    let reading = Arc::clone(&stream);
    let read = std::thread::spawn(move || {
        let mut byte = [0_u8; 1];
        reading.read_at(0, &mut byte)
    });
    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.is_empty()
        })
        .unwrap()
        .0;
    assert_eq!(observed.started, vec![1]);
    drop(observed);

    assert!(stream.close());
    assert!(matches!(
        read.join().unwrap(),
        Err(sc_stream::RangeStreamError::Cancelled)
    ));
    assert_eq!(stream.cache_stats().entries, 0);
}

#[test]
fn concurrent_foreground_cancellation_counts_each_requests_bytes_once() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = Arc::new(RangeStream::new(file, reader, 48).unwrap());
    let reads = [0_u64, 4]
        .into_iter()
        .map(|position| {
            let stream = Arc::clone(&stream);
            std::thread::spawn(move || {
                let mut byte = [0_u8; 1];
                stream.read_at(position, &mut byte)
            })
        })
        .collect::<Vec<_>>();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < 2
        })
        .unwrap()
        .0;
    assert_eq!(observed.started.len(), 2);
    drop(observed);

    stream.seek(32).unwrap();
    for read in reads {
        assert!(matches!(
            read.join().unwrap(),
            Err(sc_stream::RangeStreamError::Cancelled)
        ));
    }
    let telemetry = stream.telemetry();
    assert_eq!(telemetry.cancelled_requests, 2);
    assert_eq!(telemetry.cancelled_bytes, 2);
}

#[test]
fn seek_cancels_running_old_generation_before_starting_new_generation() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = RangeStream::new(file, reader, 48).unwrap();
    stream
        .update_playback_demand(PlaybackDemand {
            rebuffered: true,
            ..demand(0)
        })
        .unwrap();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            value.started.len() < EXPECTED_HEALTHY_WORKERS
        })
        .unwrap()
        .0;
    assert_eq!(observed.started.len(), EXPECTED_HEALTHY_WORKERS);
    drop(observed);

    let generation = stream.seek(32).unwrap();
    assert_eq!(generation, 1);
    stream.update_playback_demand(demand(32)).unwrap();

    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(5), |value| {
            value.cancelled.len() < EXPECTED_HEALTHY_WORKERS || value.active != 0
        })
        .unwrap()
        .0;
    assert_eq!(
        observed.cancelled.len(),
        EXPECTED_HEALTHY_WORKERS,
        "old bodies must observe cancellation"
    );
    assert_eq!(observed.active, 0, "old workers must return their permits");
    assert!(!observed.released);
    drop(observed);

    stream.update_playback_demand(demand(32)).unwrap();
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            !value.started.iter().any(|marker| *marker >= 9)
        })
        .unwrap()
        .0;
    assert!(
        observed.started.iter().any(|marker| *marker >= 9),
        "new-generation work starts after old physical permits are returned"
    );
    drop(observed);

    let telemetry = stream.telemetry();
    assert_eq!(telemetry.stale_completions, 0);
    assert!(telemetry.cancelled_requests >= 8);

    let mut observed = lock.lock().unwrap();
    observed.released = true;
    wake.notify_all();
}

#[test]
fn non_cooperative_old_generation_keeps_physical_resource_ownership() {
    let _guard = executor_test_guard();
    let (file, reader, state) = fixture(12);
    let stream = RangeStream::new(file, NonCooperativeReader(reader), 16).unwrap();
    stream.update_playback_demand(demand(0)).unwrap();

    let (lock, wake) = &*state;
    let observed = lock.lock().unwrap();
    let (observed, timeout) = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| value.active < 3)
        .unwrap();
    assert!(
        !timeout.timed_out(),
        "available prefetch workers did not start"
    );
    assert_eq!(observed.active, 3);
    assert_eq!(observed.peak, 3);
    drop(observed);

    for position in [32, 0, 32, 0, 32] {
        stream.seek(position).unwrap();
        stream.update_playback_demand(demand(position)).unwrap();
    }

    let observed = lock.lock().unwrap();
    assert!(
        observed.active >= 3,
        "cancelled work is still physically running"
    );
    assert!(
        observed.peak <= 4,
        "later generations must not exceed the worker cap"
    );
    assert_eq!(
        observed.started.len(),
        observed.active,
        "no replacement may start before a permit is returned"
    );
    assert!(stream.decoded_memory_snapshot().reserved_bytes <= 16);
    drop(observed);

    let mut observed = lock.lock().unwrap();
    observed.released = true;
    wake.notify_all();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| value.active != 0)
        .unwrap()
        .0;
    assert_eq!(observed.active, 0);
    drop(observed);

    stream.update_playback_demand(demand(32)).unwrap();
    let observed = lock.lock().unwrap();
    let observed = wake
        .wait_timeout_while(observed, Duration::from_secs(2), |value| {
            !value.started.iter().any(|marker| *marker >= 9)
        })
        .unwrap()
        .0;
    assert!(observed.started.iter().any(|marker| *marker >= 9));
}
