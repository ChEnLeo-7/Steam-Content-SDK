//! Resumable download with a durable task record.
//!
//! This example is offline by design: the chunk payloads come from an in-memory source, so it shows
//! the recovery contract rather than a Steam/CDN path. Replace `InMemoryChunkSource` with the real
//! CDN-backed source to download permitted content; nothing else in this flow changes.
//!
//! Run with:
//!
//! ```sh
//! cargo run -p sc-download --example resume_after_interruption
//! ```

use sc_depot::adler32_checksum;
use sc_download::{
    ChunkSource, DownloadConfig, DownloadEngine, DownloadOutcome, DownloadPlan, DownloadRequest,
    InMemoryChunkSource, TaskControl, TaskRegistry,
};
use sc_storage::FileStorage;
use sc_types::{
    AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
    ManifestId, RelativePath,
};

/// Cancels the task once the first chunk has been fetched, imitating a process that went away.
struct InterruptAfterFirstFetch {
    inner: InMemoryChunkSource,
    control: TaskControl,
    fetched: usize,
    fired: bool,
}

impl ChunkSource for InterruptAfterFirstFetch {
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, sc_download::DownloadError> {
        let payload = self.inner.fetch(chunk)?;
        self.fetched += 1;
        if self.fetched == 1 && !self.fired {
            self.fired = true;
            self.control.cancel();
        }
        Ok(payload)
    }
}

fn chunk(id: u8, offset: u64, data: &[u8]) -> ManifestChunk {
    ManifestChunk {
        id: ChunkId::from_bytes([id; 20]),
        offset,
        compressed_size: u64::try_from(data.len()).expect("chunk fits a u64"),
        uncompressed_size: u64::try_from(data.len()).expect("chunk fits a u64"),
        checksum: adler32_checksum(data),
        compression: ChunkCompression::Stored,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("sc-example-resume-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    let first = b"alpha";
    let second = b"bravo!";
    let manifest = DepotManifest::new(
        AppId::new(431_960),
        DepotId::new(431_961),
        ManifestId::new(9_000_001),
        vec![ManifestFile {
            path: RelativePath::new("example/payload.bin")?,
            size: u64::try_from(first.len() + second.len())?,
            flags: 0,
            chunks: vec![chunk(1, 0, first), chunk(2, 5, second)],
        }],
    );
    let plan = DownloadPlan::new(manifest)?;
    let request = DownloadRequest::new(plan, "example-output", root.join("download.journal"))?;

    let storage = FileStorage::new(&root)?;
    let engine = DownloadEngine::new(storage, DownloadConfig::default());

    let mut source = InMemoryChunkSource::new();
    source.insert(ChunkId::from_bytes([1; 20]), first);
    source.insert(ChunkId::from_bytes([2; 20]), second);

    let (mut registry, load) = TaskRegistry::open(root.join("tasks.registry"))?;
    println!(
        "registry opened with {} recorded task(s), {} discarded entry(ies)",
        load.records.len(),
        load.discarded_records
    );

    // First attempt: the task is interrupted after one chunk.
    let control = TaskControl::default();
    let mut interrupting = InterruptAfterFirstFetch {
        inner: source.clone(),
        control: control.clone(),
        fetched: 0,
        fired: false,
    };
    let interrupted =
        engine.run_registered(&request, &mut interrupting, &control, &mut registry)?;
    println!("first attempt outcome: {:?}", interrupted.outcome);
    assert_eq!(interrupted.outcome, DownloadOutcome::Cancelled);

    // The interrupted attempt stays registered and its journal still covers staged bytes.
    println!(
        "registered tasks after interruption: {}",
        registry.records().len()
    );
    let reconciliation = engine.reconcile(&request)?;
    println!(
        "reconcile: resumable_files={} resumable_chunks={} discarded_journal={}",
        reconciliation.resumable_files,
        reconciliation.resumable_chunks,
        reconciliation.discarded_journal
    );
    assert!(reconciliation.is_resumable());

    // Second attempt: it completes and clears the durable record.
    let mut resumed_source = source.clone();
    let finished = engine.run_registered(
        &request,
        &mut resumed_source,
        &TaskControl::default(),
        &mut registry,
    )?;
    println!("second attempt outcome: {:?}", finished.outcome);
    assert_eq!(finished.outcome, DownloadOutcome::Completed);
    println!(
        "registered tasks after completion: {}",
        registry.records().len()
    );
    assert!(registry.records().is_empty());

    // The resumed attempt fetches only what the journal did not already cover: the committed first
    // chunk is skipped entirely and the remaining chunk is fetched once.
    let committed_refetches = resumed_source.fetch_count(ChunkId::from_bytes([1; 20]));
    let remaining_fetches = resumed_source.fetch_count(ChunkId::from_bytes([2; 20]));
    println!(
        "resumed attempt fetched the committed chunk {committed_refetches} time(s) and the remaining chunk {remaining_fetches} time(s)"
    );
    assert_eq!(committed_refetches, 0);
    assert_eq!(remaining_fetches, 1);

    let published = std::fs::read(root.join("example-output/example/payload.bin"))?;
    println!("published {} byte(s)", published.len());
    assert_eq!(published, b"alphabravo!");

    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
