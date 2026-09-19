use sc_depot::adler32_checksum;
use sc_download::{
    ChunkSource, DownloadConfig, DownloadEngine, DownloadError, DownloadPlan, DownloadRequest,
    TaskControl,
};
use sc_storage::FileStorage;
use sc_types::{
    AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
    ManifestId, RelativePath,
};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const FILE: &str = "payload.bin";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("parent") => parent(PathBuf::from(args.next().ok_or("missing run directory")?)),
        Some("child") => child(PathBuf::from(args.next().ok_or("missing run directory")?)),
        Some("resume") => resume(PathBuf::from(args.next().ok_or("missing run directory")?)),
        _ => Err("usage: sc-process-resume parent|child|resume RUN_DIRECTORY".into()),
    }
}

fn parent(run: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(&run)?;
    let marker = run.join("first-fetch.marker");
    let child = env::current_exe()?;
    let mut process = Command::new(child)
        .args(["child", run.to_str().ok_or("non-UTF8 run path")?])
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() {
        if process.try_wait()?.is_some() {
            return Err("child exited before the fetch marker".into());
        }
        if Instant::now() >= deadline {
            let _ = process.kill();
            return Err("timed out waiting for the fetch marker".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    let checkpoint = run.join("checkpoint.journal");
    while fs::metadata(&checkpoint)
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(true)
    {
        if process.try_wait()?.is_some() {
            return Err("child exited before the checkpoint became durable".into());
        }
        if Instant::now() >= deadline {
            let _ = process.kill();
            return Err("timed out waiting for the durable checkpoint".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    kill_sigkill(process.id())?;
    let status = process.wait()?;
    if status.success() {
        return Err("child unexpectedly exited normally".into());
    }
    resume(run)
}

fn kill_sigkill(pid: u32) -> io::Result<()> {
    let status = Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("kill -KILL failed"))
    }
}

fn child(run: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let marker = run.join("first-fetch.marker");
    let mut source = BlockingSource::new(chunks(), Some(marker));
    let request = request(&run)?;
    let engine = DownloadEngine::new(
        FileStorage::new(run.join("store"))?,
        DownloadConfig::default(),
    );
    let _ = engine.run(&request, &mut source, &TaskControl::default());
    Ok(())
}

fn resume(run: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut source = BlockingSource::new(chunks(), None);
    let request = request(&run)?;
    let engine = DownloadEngine::new(
        FileStorage::new(run.join("store"))?,
        DownloadConfig::default(),
    );
    let result = engine.run(&request, &mut source, &TaskControl::default())?;
    if !matches!(result.outcome, sc_download::DownloadOutcome::Completed) {
        return Err("resume did not complete".into());
    }
    if source
        .fetches
        .get(&ChunkId::from_bytes([1; 20]))
        .copied()
        .unwrap_or(0)
        != 0
    {
        return Err("first chunk was fetched again during resume".into());
    }
    let output = fs::read(run.join("store").join("output").join(FILE))?;
    let expected = expected_bytes();
    if output != expected || sha1_bytes(&output) != sha1_bytes(&expected) {
        return Err("resumed output bytes or SHA-1 do not match".into());
    }
    println!("process-resume: child SIGKILL recovery passed; first chunk fetches on resume: 0");
    Ok(())
}

#[derive(Clone)]
struct BlockingSource {
    chunks: BTreeMap<ChunkId, Vec<u8>>,
    marker: Option<PathBuf>,
    block_after_first: bool,
    fetches: BTreeMap<ChunkId, u64>,
}

impl BlockingSource {
    fn new(chunks: BTreeMap<ChunkId, Vec<u8>>, marker: Option<PathBuf>) -> Self {
        let block_after_first = marker.is_some();
        Self {
            chunks,
            marker,
            block_after_first,
            fetches: BTreeMap::new(),
        }
    }
}

impl ChunkSource for BlockingSource {
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        let count = self.fetches.entry(chunk.id).or_insert(0);
        *count = count
            .checked_add(1)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        let payload = self
            .chunks
            .get(&chunk.id)
            .cloned()
            .ok_or_else(|| DownloadError::Source("missing synthetic chunk".to_string()))?;
        let should_block = self.block_after_first && chunk.id == ChunkId::from_bytes([2; 20]);
        if let Some(marker) = self.marker.take() {
            fs::write(marker, b"first fetch returned; child is now blocked")
                .map_err(|_| DownloadError::Source("marker write failed".to_string()))?;
        }
        if *count == 1 && should_block {
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        Ok(payload)
    }
}

fn chunks() -> BTreeMap<ChunkId, Vec<u8>> {
    [
        (1, b"alpha-".to_vec()),
        (2, b"bravo-".to_vec()),
        (3, b"charlie".to_vec()),
    ]
    .into_iter()
    .map(|(id, bytes)| (ChunkId::from_bytes([id; 20]), bytes))
    .collect()
}

fn expected_bytes() -> Vec<u8> {
    b"alpha-bravo-charlie".to_vec()
}

fn request(run: &Path) -> Result<DownloadRequest, Box<dyn std::error::Error>> {
    let payloads = chunks();
    let mut offset = 0_u64;
    let manifest_chunks = (1_u8..=3)
        .map(|id| {
            let bytes = &payloads[&ChunkId::from_bytes([id; 20])];
            let chunk = ManifestChunk {
                id: ChunkId::from_bytes([id; 20]),
                offset,
                compressed_size: bytes.len() as u64,
                uncompressed_size: bytes.len() as u64,
                checksum: adler32_checksum(bytes),
                compression: ChunkCompression::Stored,
            };
            offset += bytes.len() as u64;
            chunk
        })
        .collect();
    let manifest = DepotManifest::new(
        AppId::new(7),
        DepotId::new(8),
        ManifestId::new(9),
        vec![ManifestFile {
            path: RelativePath::new(FILE)?,
            size: expected_bytes().len() as u64,
            flags: 0,
            chunks: manifest_chunks,
        }],
    );
    let plan = DownloadPlan::new(manifest)?;
    Ok(
        DownloadRequest::new(plan, "output", run.join("checkpoint.journal"))?
            .with_file_sha1(FILE, sha1_bytes(&expected_bytes()))?,
    )
}

fn sha1_bytes(bytes: &[u8]) -> [u8; 20] {
    let digest = Sha1::digest(bytes);
    let mut result = [0; 20];
    result.copy_from_slice(&digest);
    result
}
