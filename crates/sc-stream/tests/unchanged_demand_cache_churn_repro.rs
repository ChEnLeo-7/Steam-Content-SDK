//! Synthetic regression: a chunk-unaligned window must not evict its unread prefix.
use sc_stream::{ChunkReader, PlaybackDemand, PrefetchPriority, RangeStream};
use sc_types::{ChunkCompression, ChunkId, ManifestChunk, ManifestFile, RelativePath};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIB: u64 = 1024 * 1024;
const CAPACITY: u64 = 32 * MIB;

#[derive(Clone)]
struct CountingReader(Arc<Mutex<Vec<usize>>>);

impl ChunkReader for CountingReader {
    type Error = &'static str;

    fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        let index = (chunk.offset / MIB) as usize;
        self.0.lock().unwrap().push(index);
        Ok(vec![index as u8; MIB as usize])
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (0_u32, 0_u32);
    for byte in bytes {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn fixture() -> (RangeStream<CountingReader>, Arc<Mutex<Vec<usize>>>) {
    let chunks = (0..64_u8)
        .map(|index| ManifestChunk {
            id: ChunkId::from_bytes([index + 1; 20]),
            offset: u64::from(index) * MIB,
            compressed_size: MIB,
            uncompressed_size: MIB,
            checksum: checksum(&vec![index; MIB as usize]),
            compression: ChunkCompression::Stored,
        })
        .collect();
    let file = ManifestFile {
        path: RelativePath::new("synthetic/cache-churn.bin").unwrap(),
        size: 64 * MIB,
        flags: 0,
        chunks,
    };
    let fetches = Arc::new(Mutex::new(Vec::new()));
    let stream = RangeStream::new(file, CountingReader(Arc::clone(&fetches)), CAPACITY).unwrap();
    (stream, fetches)
}

fn drain(stream: &RangeStream<CountingReader>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while stream.has_active_workers() || stream.decoded_memory_snapshot().reserved_bytes != 0 {
        assert!(Instant::now() < deadline, "workers failed to drain");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn playback_demand(position: u64) -> PlaybackDemand {
    PlaybackDemand {
        position,
        buffered_bytes: 0,
        throughput_bytes_per_second: CAPACITY,
        bitrate_bits_per_second: CAPACITY * 8,
        rebuffered: false,
    }
}

fn verify_unchanged_demand(position: u64) {
    let (mut stream, fetches) = fixture();
    // Establish a deterministic completed LRU: chunk 0 is oldest, chunk 31 newest.
    // This is a public synchronous API, with no foreground/speculative overlap.
    stream
        .prefetch_range(0, CAPACITY, PrefetchPriority::Background)
        .unwrap();
    drain(&stream);
    assert_eq!(*fetches.lock().unwrap(), (0..32).collect::<Vec<_>>());
    let demand = playback_demand(position);
    let mut prefix = vec![0_u8; 16 * 1024];
    let mut contiguous_after_demand = Vec::new();
    for round in 0..3 {
        let planned = stream.update_playback_demand(demand).unwrap();
        assert_eq!(planned.target_bytes, CAPACITY);
        drain(&stream);
        let snapshot = stream.buffer_snapshot();
        contiguous_after_demand.push(snapshot.contiguous_cached_bytes);
        let before_read = fetches.lock().unwrap().len();
        stream.read_at(position, &mut prefix).unwrap();
        drain(&stream);
        assert_eq!(prefix, vec![0_u8; prefix.len()]);
        let observed = fetches.lock().unwrap().clone();
        eprintln!(
            "position={position} round={round} cached={} contiguous_before_read={} contiguous_after_read={} prefix_fetches={} fetches={observed:?}",
            snapshot.cached_bytes,
            snapshot.contiguous_cached_bytes,
            stream.buffer_snapshot().contiguous_cached_bytes,
            observed.len() - before_read,
        );
    }
    let observed = fetches.lock().unwrap().clone();
    let duplicates: Vec<_> = (0..33)
        .filter_map(|index| {
            let count = observed.iter().filter(|&&value| value == index).count();
            (count > 1).then_some((index, count))
        })
        .collect();
    eprintln!("position={position} duplicates={duplicates:?} contiguous_after_demand={contiguous_after_demand:?}");
    assert!(
        duplicates.is_empty(),
        "unchanged demand re-fetched completed, unconsumed chunks: {duplicates:?}; contiguous after each drained demand: {contiguous_after_demand:?}"
    );
}

#[test]
fn cursor_advance_releases_consumed_prefix_for_tail_admission() {
    let (mut stream, fetches) = fixture();
    stream
        .prefetch_range(0, CAPACITY, PrefetchPriority::Background)
        .unwrap();
    drain(&stream);
    assert_eq!(*fetches.lock().unwrap(), (0..32).collect::<Vec<_>>());

    // The first window protects its unread prefix. Advancing by one full chunk makes chunk 0 consumed,
    // so a new tail chunk may evict it while retaining the new cursor window.
    stream.update_playback_demand(playback_demand(0)).unwrap();
    drain(&stream);
    stream.update_playback_demand(playback_demand(MIB)).unwrap();
    drain(&stream);
    let mut prefix = vec![0_u8; 16 * 1024];
    stream.read_at(MIB, &mut prefix).unwrap();
    drain(&stream);
    assert_eq!(prefix, vec![1_u8; prefix.len()]);
    let observed = fetches.lock().unwrap().clone();
    assert_eq!(observed.iter().filter(|&&index| index == 0).count(), 1);
    assert_eq!(observed.iter().filter(|&&index| index == 1).count(), 1);
    assert_eq!(observed.iter().filter(|&&index| index == 32).count(), 1);
    assert!(stream.buffer_snapshot().contiguous_cached_bytes >= CAPACITY - MIB);
}

#[test]
fn full_cache_foreground_miss_preserves_the_next_unread_chunk() {
    let (mut stream, fetches) = fixture();
    stream
        .prefetch_range(MIB, CAPACITY, PrefetchPriority::Background)
        .unwrap();
    drain(&stream);
    assert_eq!(*fetches.lock().unwrap(), (1..33).collect::<Vec<_>>());
    let demand = playback_demand(256 * 1024);
    stream.update_playback_demand(demand).unwrap();
    drain(&stream);
    let mut prefix = vec![0_u8; 16 * 1024];
    stream.read_at(demand.position, &mut prefix).unwrap();
    drain(&stream);
    assert_eq!(prefix, vec![0_u8; prefix.len()]);
    let mut next = vec![0_u8; 16 * 1024];
    stream.read_at(MIB, &mut next).unwrap();
    drain(&stream);
    assert_eq!(next, vec![1_u8; next.len()]);
    let observed = fetches.lock().unwrap().clone();
    assert_eq!(observed.iter().filter(|&&index| index == 0).count(), 1);
    assert_eq!(observed.iter().filter(|&&index| index == 1).count(), 1);
    assert!(stream.buffer_snapshot().contiguous_cached_bytes > 0);
}

#[test]
fn aligned_capacity_window_retains_completed_unconsumed_chunks() {
    verify_unchanged_demand(0);
}

#[test]
fn unaligned_capacity_window_retains_completed_unconsumed_chunks() {
    verify_unchanged_demand(256 * 1024);
}
