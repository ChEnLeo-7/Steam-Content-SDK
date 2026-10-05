use sc_stream::{CacheStats, ChunkReader, RangeStream};
use sc_types::{ChunkCompression, ChunkId, ManifestChunk, ManifestFile, RelativePath};
use std::collections::BTreeMap;

#[derive(Default)]
struct PublicFixtureReader {
    chunks: BTreeMap<ChunkId, Vec<u8>>,
}

impl ChunkReader for PublicFixtureReader {
    type Error = &'static str;

    fn read_chunk(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        self.chunks
            .get(&chunk.id)
            .cloned()
            .ok_or("missing fixture chunk")
    }
}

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

fn fixture(chunk_count: u8, chunk_size: usize) -> (ManifestFile, PublicFixtureReader) {
    let mut chunks = Vec::with_capacity(usize::from(chunk_count));
    let mut reader = PublicFixtureReader::default();
    for index in 0..chunk_count {
        let bytes = vec![index; chunk_size];
        let id = ChunkId::from_bytes([index.checked_add(1).unwrap(); 20]);
        let offset = u64::from(index)
            .checked_mul(u64::try_from(chunk_size).unwrap())
            .unwrap();
        chunks.push(ManifestChunk {
            id,
            offset,
            compressed_size: u64::try_from(chunk_size).unwrap(),
            uncompressed_size: u64::try_from(chunk_size).unwrap(),
            checksum: steam_adler32(&bytes),
            compression: ChunkCompression::Stored,
        });
        reader.chunks.insert(id, bytes);
    }
    (
        ManifestFile {
            path: RelativePath::new("media/range.bin").unwrap(),
            size: u64::from(chunk_count)
                .checked_mul(u64::try_from(chunk_size).unwrap())
                .unwrap(),
            flags: 0,
            chunks,
        },
        reader,
    )
}

#[test]
fn read_at_serves_only_the_overlapping_chunks_and_reports_reuse() {
    let (file, reader) = fixture(64, 4);
    let mut stream = RangeStream::new(file, reader, 32).unwrap();
    let mut bytes = [0_u8; 6];

    assert_eq!(stream.read_at(125, &mut bytes).unwrap(), bytes.len());
    assert_eq!(bytes, [31, 31, 31, 32, 32, 32]);
    assert_eq!(
        stream.cache_stats(),
        CacheStats {
            hits: 0,
            misses: 2,
            evictions: 0,
            bytes: 8,
            entries: 2,
        }
    );

    bytes.fill(0);
    assert_eq!(stream.read_at(125, &mut bytes).unwrap(), bytes.len());
    assert_eq!(bytes, [31, 31, 31, 32, 32, 32]);
    assert_eq!(
        stream.cache_stats(),
        CacheStats {
            hits: 2,
            misses: 2,
            evictions: 0,
            bytes: 8,
            entries: 2,
        }
    );
}

#[test]
fn read_at_preserves_byte_capacity_and_lru_eviction_telemetry() {
    let (file, reader) = fixture(3, 4);
    let mut stream = RangeStream::new(file, reader, 8).unwrap();
    let mut byte = [0_u8; 1];

    assert_eq!(stream.read_at(0, &mut byte).unwrap(), 1);
    assert_eq!(stream.read_at(4, &mut byte).unwrap(), 1);
    assert_eq!(stream.read_at(0, &mut byte).unwrap(), 1);
    assert_eq!(stream.read_at(8, &mut byte).unwrap(), 1);
    assert_eq!(stream.read_at(4, &mut byte).unwrap(), 1);
    assert_eq!(byte, [1]);
    assert_eq!(
        stream.cache_stats(),
        CacheStats {
            hits: 1,
            misses: 4,
            evictions: 2,
            bytes: 8,
            entries: 2,
        }
    );
}
