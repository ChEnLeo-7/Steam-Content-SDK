use sc_depot::{
    adler32_checksum, decode_chunk, encode_manifest, encrypt_chunk_for_fixture, parse_manifest,
    DecodeLimits,
};
use sc_stream::{ChunkReader, RangeStream};
use sc_types::{
    AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
    ManifestId, RelativePath,
};
use std::collections::BTreeMap;

const PAYLOAD: &[u8] = b"android-arm64-synthetic-conformance";
const KEY: [u8; 32] = [0x31; 32];
const IV: [u8; 16] = [0x72; 16];

struct Reader {
    chunks: BTreeMap<ChunkId, Vec<u8>>,
}

impl ChunkReader for Reader {
    type Error = &'static str;

    fn read_chunk(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        self.chunks.get(&chunk.id).cloned().ok_or("missing chunk")
    }
}

fn main() {
    let chunk_id = ChunkId::from_bytes([0x5a; 20]);
    let encrypted = encrypt_chunk_for_fixture(PAYLOAD, &KEY, &IV).expect("encrypt fixture");
    let chunk = ManifestChunk {
        id: chunk_id,
        offset: 0,
        compressed_size: encrypted.len() as u64,
        uncompressed_size: PAYLOAD.len() as u64,
        checksum: adler32_checksum(PAYLOAD),
        compression: ChunkCompression::Stored,
    };
    let manifest = DepotManifest::new(
        AppId::new(10),
        DepotId::new(20),
        ManifestId::new(30),
        vec![ManifestFile {
            path: RelativePath::new("media/conformance.bin").expect("safe path"),
            size: PAYLOAD.len() as u64,
            flags: 0,
            chunks: vec![chunk.clone()],
        }],
    );

    let encoded_manifest = encode_manifest(&manifest).expect("encode manifest");
    let parsed = parse_manifest(&encoded_manifest).expect("parse manifest");
    assert_eq!(parsed, manifest);

    let decoded = decode_chunk(&encrypted, &chunk, Some(&KEY), DecodeLimits::default())
        .expect("decode chunk");
    assert_eq!(decoded, PAYLOAD);

    let mut chunks = BTreeMap::new();
    chunks.insert(chunk_id, decoded);
    let mut stream = RangeStream::new(parsed.files[0].clone(), Reader { chunks }, 4096)
        .expect("open range stream");
    let mut range = [0_u8; 13];
    stream.read_at(8, &mut range).expect("read range");
    assert_eq!(&range, b"arm64-synthet");

    println!(
        "SC_ANDROID_CONFORMANCE_OK checksum={:08x} manifest_bytes={} range={}",
        adler32_checksum(PAYLOAD),
        encoded_manifest.len(),
        String::from_utf8_lossy(&range)
    );
}
