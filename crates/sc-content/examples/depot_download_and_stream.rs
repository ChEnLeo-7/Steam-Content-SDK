//! One depot through the composition root: download to durable files, then stream a range.
//!
//! Every input here is synthetic and offline. The manifest, the chunk payloads and the chunk source are
//! built inside this file; nothing contacts Steam, a CDN or a filesystem outside a temporary directory.
//! What is real is the composition: the same `download_depot` an application calls with a live source, the
//! same durable checkpoint, the same bounded reader, and the same events and wire records a frontend
//! receives.
//!
//! Run with:
//!
//! ```sh
//! cargo run -p sc-content --example depot_download_and_stream
//! ```

use sc_content::{
    download_depot, encode_content_event, open_range_stream, read_range_into, ChunkSource,
    ContentEvent, DepotDownloadRequest, DownloadError, EventBus, SharedChunkSource, TaskControl,
};
use sc_depot::chunk_checksum;
use sc_types::{
    AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
    ManifestId, RelativePath,
};
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

/// Serves synthetic payloads by chunk id, as a live CDN client would.
struct SyntheticSource {
    payloads: HashMap<ChunkId, Vec<u8>>,
}

impl SyntheticSource {
    fn new(payloads: &[(&ManifestChunk, &[u8])]) -> Self {
        let payloads = payloads
            .iter()
            .map(|(chunk, payload)| (chunk.id, payload.to_vec()))
            .collect();
        Self { payloads }
    }
}

impl ChunkSource for SyntheticSource {
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.payloads
            .get(&chunk.id)
            .cloned()
            .ok_or(DownloadError::MissingChunk(chunk.id))
    }
}

impl SharedChunkSource for SyntheticSource {
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.payloads
            .get(&chunk.id)
            .cloned()
            .ok_or(DownloadError::MissingChunk(chunk.id))
    }
}

/// Builds a chunk whose checksum is the manifest's own checksum rule for its payload.
fn chunk(id: u8, offset: u64, payload: &[u8]) -> ManifestChunk {
    let size = u64::try_from(payload.len()).expect("payload fits u64");
    ManifestChunk {
        id: ChunkId::from_bytes([id; 20]),
        offset,
        compressed_size: size,
        uncompressed_size: size,
        checksum: chunk_checksum(payload),
        compression: ChunkCompression::Stored,
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    println!("all inputs below are synthetic; no network or Steam access happens");

    let parts: [&[u8]; 3] = [
        b"the first span ",
        b"the second span ",
        b"and the third span.",
    ];
    let mut offset = 0_u64;
    let chunks: Vec<ManifestChunk> = parts
        .iter()
        .enumerate()
        .map(|(index, payload)| {
            let chunk = chunk(u8::try_from(index).expect("few parts") + 1, offset, payload);
            offset += u64::try_from(payload.len()).expect("payload fits u64");
            chunk
        })
        .collect();
    let file = ManifestFile {
        path: RelativePath::new("synthetic/file.txt")?,
        size: parts
            .iter()
            .try_fold(0_u64, |total, part| {
                total.checked_add(u64::try_from(part.len()).expect("payload fits u64"))
            })
            .expect("total fits u64"),
        flags: 0,
        chunks: chunks.clone(),
    };
    let manifest = DepotManifest::new(
        AppId::new(431960),
        DepotId::new(431961),
        ManifestId::new(1),
        vec![file.clone()],
    );
    let payloads: Vec<(&ManifestChunk, &[u8])> = chunks.iter().zip(parts.iter().copied()).collect();

    let root: PathBuf =
        std::env::temp_dir().join(format!("sc-content-example-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let journal = root.join("checkpoint.journal");

    // The composed download: a manifest, a host-owned placement and a bounded source become files.
    let bus = EventBus::new(8)?;
    let mut receiver = bus.subscribe();
    let request = DepotDownloadRequest::new(manifest.clone(), &root, "output", &journal);
    let result = download_depot(
        request,
        &SyntheticSource::new(&payloads),
        &TaskControl::default(),
        Some(&bus),
        None,
    )?;
    let written = fs::read(root.join("output").join("synthetic/file.txt"))?;
    println!(
        "cold download: committed_bytes={} file_bytes={} matches_manifest={}",
        result.committed_bytes,
        written.len(),
        written == parts.concat()
    );
    println!("  event {}", encode_content_event(&receiver.try_recv()?));

    // The same request again: durable state, not the caller's memory, decides what is already done.
    let second_bus = EventBus::new(8)?;
    let mut second_receiver = second_bus.subscribe();
    let second = download_depot(
        DepotDownloadRequest::new(manifest, &root, "output", &journal),
        &SyntheticSource::new(&payloads),
        &TaskControl::default(),
        Some(&second_bus),
        None,
    )?;
    println!("warm download: committed_bytes={}", second.committed_bytes);
    println!(
        "  event {}",
        encode_content_event(&second_receiver.try_recv()?)
    );

    // The streaming plane over the same kind of source, reading a range that spans two chunks.
    let stream_bus = EventBus::new(8)?;
    let mut stream_receiver = stream_bus.subscribe();
    let mut stream = open_range_stream(file, SyntheticSource::new(&payloads), 2, 64 * 1024)?;
    let mut destination = vec![0_u8; 20];
    let read = read_range_into(&mut stream, 4, &mut destination, Some(&stream_bus))?;
    println!(
        "range read: bytes={} text={:?}",
        read,
        String::from_utf8_lossy(&destination)
    );
    let served: ContentEvent = stream_receiver.try_recv()?;
    println!("  event {}", encode_content_event(&served));
    let cache = stream.cache_stats();
    println!(
        "stream cache: hits={} misses={} entries={} bytes={}",
        cache.hits, cache.misses, cache.entries, cache.bytes
    );

    let _ = fs::remove_dir_all(&root);
    println!("temporary root removed; nothing was written outside it");
    Ok(())
}
