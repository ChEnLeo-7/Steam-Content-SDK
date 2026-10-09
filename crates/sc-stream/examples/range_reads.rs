//! Random-access reads over a Manifest file with a bounded read-through cache.
//!
//! This example is offline by design: the logical file bytes come from an in-memory source, so it
//! shows the Range contract (chunk mapping, cache reuse, seek generations, cancellation) rather than
//! a Steam/CDN path. Swap `MemoryFile` for a file-backed or CDN-backed [`sc_storage::RandomAccessSource`]
//! and the read path is unchanged.
//!
//! Run with:
//!
//! ```sh
//! cargo run -p sc-stream --example range_reads
//! ```

use sc_storage::{MemoryFile, RandomAccessSink};
use sc_stream::{RandomAccessChunkReader, RangeStream};
use sc_types::{ChunkCompression, ChunkId, ManifestChunk, ManifestFile, RelativePath};

/// The Steam depot Adler-32 variant used for decoded chunk bytes.
///
/// Steam seeds both accumulators with zero rather than the RFC 1950 seed of one. A real caller uses
/// `sc_depot::adler32_checksum`; this example stays dependency-free so it reads as a single file.
fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    let mut low: u32 = 0;
    let mut high: u32 = 0;
    for byte in data {
        low = (low + u32::from(*byte)) % MODULUS;
        high = (high + low) % MODULUS;
    }
    (high << 16) | low
}

fn chunk(id: u8, offset: u64, data: &[u8], checksum: u32) -> ManifestChunk {
    ManifestChunk {
        id: ChunkId::from_bytes([id; 20]),
        offset,
        compressed_size: u64::try_from(data.len()).expect("chunk fits a u64"),
        uncompressed_size: u64::try_from(data.len()).expect("chunk fits a u64"),
        checksum,
        compression: ChunkCompression::Stored,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A 12-byte logical file split into two chunks. The media player sees one file, not chunks.
    let logical = b"hello world!";
    let file = ManifestFile {
        path: RelativePath::new("example/clip.bin")?,
        size: u64::try_from(logical.len())?,
        flags: 0,
        chunks: vec![
            chunk(1, 0, &logical[..6], adler32(&logical[..6])),
            chunk(2, 6, &logical[6..], adler32(&logical[6..])),
        ],
    };

    // The backing source holds the logical bytes at their manifest offsets.
    let mut source = MemoryFile::new(u64::try_from(logical.len())?)?;
    source.write_at(0, logical)?;

    // The cache holds at most one chunk, so the example can show a real eviction and reuse pattern.
    let stream = RangeStream::new(file, RandomAccessChunkReader::new(source), 6)?;

    // A range that spans the chunk boundary is assembled transparently.
    let mut header = [0_u8; 11];
    let read = stream.read_at(1, &mut header)?;
    println!(
        "read {read} byte(s): {:?}",
        String::from_utf8_lossy(&header)
    );
    assert_eq!(&header, b"ello world!");
    let stats = stream.cache_stats();
    println!(
        "after the spanning read: hits={} misses={} evictions={} entries={}",
        stats.hits, stats.misses, stats.evictions, stats.entries
    );

    // The last loaded chunk is still resident, so reading inside it is served from the cache. The
    // first chunk was evicted by the one-chunk capacity, which is the point of a bounded cache.
    let mut again = [0_u8; 6];
    stream.read_at(6, &mut again)?;
    let stats = stream.cache_stats();
    println!(
        "after a read inside the resident chunk: hits={} misses={} evictions={}",
        stats.hits, stats.misses, stats.evictions
    );
    assert!(stats.hits > 0);
    assert_eq!(&again, b"world!");

    // A player seek starts a new generation; a later read is still correct.
    let generation = stream.seek(6)?;
    let mut tail = [0_u8; 6];
    stream.read_at(6, &mut tail)?;
    println!(
        "after seek (generation {generation}, now {}): {:?}",
        stream.seek_generation(),
        String::from_utf8_lossy(&tail)
    );
    assert_eq!(&tail, b"world!");

    // Out-of-bounds reads are refused instead of returning partial data.
    let mut past_end = [0_u8; 4];
    let error = stream.read_at(10, &mut past_end).unwrap_err();
    println!("out-of-bounds read rejected: {error}");

    stream.record_rebuffer()?;
    let metrics = stream.metrics();
    println!("seek count: {}", metrics.seeks);
    assert!(stream.close());
    assert!(!stream.close());
    println!("stream closed");
    Ok(())
}
