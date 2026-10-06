//! Synchronous, durable storage primitives for the content data plane.
//!
//! The filesystem implementation keeps staging and checkpoints private to a store root.  It does
//! not follow symlinks while resolving a relative path, and publication is a rename within that
//! root after every staged file has been verified and synchronized.

use sc_types::{AppId, ChunkId, DepotId, ManifestId, RelativePath};
use sha1::{Digest, Sha1};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// The version of the durable Manifest/Chunk cache entry format.
pub const CONTENT_CACHE_FORMAT_VERSION: u16 = 1;
const CONTENT_CACHE_MAGIC: [u8; 4] = *b"SCC1";
const CONTENT_CACHE_HEADER_BYTES: usize = 80;
const CONTENT_CACHE_KIND_MANIFEST: u8 = 1;
const CONTENT_CACHE_KIND_CHUNK: u8 = 2;
static NEXT_CACHE_STAGING_ID: AtomicU64 = AtomicU64::new(1);

/// The format version for checkpoint journal records.
pub const CHECKPOINT_FORMAT_VERSION: u16 = 1;
const JOURNAL_MAGIC: [u8; 4] = *b"SCJ1";
const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// Storage failures with sanitized context.
#[derive(Debug)]
pub enum StorageError {
    Io(io::Error),
    UnsafePath,
    InvalidCheckpoint(&'static str),
    InvalidCache(&'static str),
    CheckpointIdentityMismatch,
    RecordTooLarge(u64),
    ArithmeticOverflow,
    StorageFull {
        required: u64,
        available: u64,
    },
    Unsupported(&'static str),
    /// A content-cache scan found more entries than the caller's limit allows.
    CacheIndexTooLarge {
        entries: u64,
        limit: u32,
    },
}

impl fmt::Display for StorageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "storage I/O failed: {error}"),
            Self::UnsafePath => formatter.write_str("storage path is unsafe"),
            Self::InvalidCheckpoint(reason) => write!(formatter, "invalid checkpoint: {reason}"),
            Self::InvalidCache(reason) => write!(formatter, "invalid content cache: {reason}"),
            Self::CheckpointIdentityMismatch => formatter.write_str("checkpoint identity mismatch"),
            Self::RecordTooLarge(size) => {
                write!(formatter, "checkpoint record is too large: {size}")
            }
            Self::ArithmeticOverflow => formatter.write_str("storage arithmetic overflowed"),
            Self::StorageFull {
                required,
                available,
            } => write!(
                formatter,
                "storage is full: {required} staging bytes required, {available} available"
            ),
            Self::Unsupported(operation) => {
                write!(formatter, "storage operation is unsupported: {operation}")
            }
            Self::CacheIndexTooLarge { entries, limit } => write!(
                formatter,
                "content cache has {entries} entries, above the {limit}-entry scan limit"
            ),
        }
    }
}

/// Capacity reported by a storage provider for its private staging area.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AvailableSpace {
    Known(u64),
    Unknown,
}

/// The result of checking capacity before creating any staging artifacts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StagingPreflight {
    pub required_bytes: u64,
    pub available_space: AvailableSpace,
}

/// Selects abandoned files by their last modification time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StagingCleanupPolicy {
    pub modified_before: SystemTime,
}

/// Effects of one cleanup pass over the private SDK staging tree.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StagingCleanupReport {
    pub removed_files: u64,
    pub removed_bytes: u64,
}

impl std::error::Error for StorageError {}

impl From<io::Error> for StorageError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A random-access byte source.
pub trait RandomAccessSource {
    /// Reads up to `buffer.len()` bytes from `offset`, returning the number read.
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError>;
    /// Returns the source's logical length.
    fn len(&mut self) -> Result<u64, StorageError>;
    /// Returns whether the source is empty.
    fn is_empty(&mut self) -> Result<bool, StorageError> {
        Ok(self.len()? == 0)
    }
}

/// A random-access byte sink with an explicit durability boundary.
pub trait RandomAccessSink {
    /// Reads up to `buffer.len()` bytes at `offset` from the staged output.
    fn read_at(&mut self, _offset: u64, _buffer: &mut [u8]) -> Result<usize, StorageError> {
        Err(StorageError::Unsupported("staged reads"))
    }
    /// Writes all bytes at `offset` without changing the caller's buffer.
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), StorageError>;
    /// Flushes bytes and metadata so a subsequent checkpoint may report them as committed.
    fn sync(&mut self) -> Result<(), StorageError>;
    /// Returns the current logical length.
    fn len(&mut self) -> Result<u64, StorageError>;
    /// Returns whether the sink is empty.
    fn is_empty(&mut self) -> Result<bool, StorageError> {
        Ok(self.len()? == 0)
    }
}

/// A provider for private staging and final files.
pub trait StorageProvider {
    type Source: RandomAccessSource;
    type Sink: RandomAccessSink;

    /// Reports capacity available to the private staging area.
    fn available_staging_space(&self) -> Result<AvailableSpace, StorageError> {
        Ok(AvailableSpace::Unknown)
    }
    /// Checks staging capacity without creating or changing any storage artifacts.
    fn preflight_staging(&self, required_bytes: u64) -> Result<StagingPreflight, StorageError> {
        let available_space = self.available_staging_space()?;
        if let AvailableSpace::Known(available) = available_space {
            if available < required_bytes {
                return Err(StorageError::StorageFull {
                    required: required_bytes,
                    available,
                });
            }
        }
        Ok(StagingPreflight {
            required_bytes,
            available_space,
        })
    }

    /// Opens a random-access source, rejecting unsafe paths.
    fn open_source(&self, path: &RelativePath) -> Result<Self::Source, StorageError>;
    /// Opens or creates a private random-access staging sink.
    fn open_staging(&self, path: &RelativePath, length: u64) -> Result<Self::Sink, StorageError>;
    /// Reports whether a staging file exists without following a symlink.
    fn staging_exists(&self, _path: &RelativePath) -> Result<bool, StorageError> {
        Ok(false)
    }
    /// Publishes a completed staging file atomically under the destination path.
    fn publish(
        &self,
        staging: &RelativePath,
        destination: &RelativePath,
    ) -> Result<(), StorageError>;
    /// Removes an abandoned staging file if it exists.
    fn remove(&self, path: &RelativePath) -> Result<(), StorageError>;
    /// Removes abandoned files selected by `policy` from private SDK staging only.
    fn cleanup_staging(
        &self,
        policy: StagingCleanupPolicy,
    ) -> Result<StagingCleanupReport, StorageError>;
}

/// A filesystem-backed provider whose root is the app-private storage area.
#[derive(Clone, Debug)]
pub struct FileStorage {
    root: PathBuf,
    staging: PathBuf,
}

/// The default atomic staging/publishing file store.
pub type AtomicFileStore = FileStorage;

impl FileStorage {
    /// Creates a provider and its private root/staging directories.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let root = root.into();
        reject_symlink_components(&root)?;
        let staging = root.join(".sc-staging");
        match fs::symlink_metadata(&staging) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() => {
                return Err(StorageError::UnsafePath)
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir_all(&staging)?,
            Err(error) => return Err(StorageError::Io(error)),
        }
        // Creation can race with replacement of any pathname component, so validate the completed
        // tree rather than relying only on the pre-creation check.
        reject_symlink_components(&staging)?;
        validate_private_directory(&root)?;
        validate_private_directory(&staging)?;
        Ok(Self { root, staging })
    }

    /// Returns the provider root, for diagnostics and tests.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Removes one published file after re-validating its path and symlink state.
    pub fn remove_published(&self, path: &RelativePath) -> Result<(), StorageError> {
        let path = self.checked_path(path)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata)
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() =>
            {
                Err(StorageError::UnsafePath)
            }
            Ok(_) => {
                self.revalidate_parent(&path)?;
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                    return Err(StorageError::UnsafePath);
                }
                fs::remove_file(path)?;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(StorageError::Io(error)),
        }
    }

    fn checked_path(&self, path: &RelativePath) -> Result<PathBuf, StorageError> {
        reject_symlink_components(&self.root)?;
        validate_private_directory(&self.root)?;
        let relative = Path::new(path.as_str());
        if relative.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        }) {
            return Err(StorageError::UnsafePath);
        }
        for ancestor in relative.ancestors().skip(1) {
            let candidate = self.root.join(ancestor);
            if candidate.is_symlink() {
                return Err(StorageError::UnsafePath);
            }
        }
        Ok(self.root.join(relative))
    }

    fn checked_staging_path(&self, path: &RelativePath) -> Result<PathBuf, StorageError> {
        reject_symlink_components(&self.staging)?;
        validate_private_directory(&self.root)?;
        validate_private_directory(&self.staging)?;
        let relative = Path::new(path.as_str());
        if relative.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        }) {
            return Err(StorageError::UnsafePath);
        }
        let path = self.staging.join(relative);
        if !path.starts_with(&self.staging)
            || path
                .ancestors()
                .take_while(|candidate| candidate.starts_with(&self.staging))
                .any(|candidate| candidate.is_symlink())
        {
            return Err(StorageError::UnsafePath);
        }
        Ok(path)
    }

    fn ensure_parent(&self, path: &Path) -> Result<(), StorageError> {
        if let Some(parent) = path.parent() {
            reject_symlink_components(parent)?;
            fs::create_dir_all(parent)?;
            // `create_dir_all` operates by pathname. Recheck all components after creation so a
            // symlink installed during creation cannot be accepted as an application-private tree.
            reject_symlink_components(parent)?;
        }
        Ok(())
    }

    fn revalidate_parent(&self, path: &Path) -> Result<(), StorageError> {
        let parent = path.parent().ok_or(StorageError::UnsafePath)?;
        reject_symlink_components(parent)?;
        if !parent.starts_with(&self.root) {
            return Err(StorageError::UnsafePath);
        }
        Ok(())
    }
}

/// Identity of one durable Manifest cache entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ManifestCacheKey {
    pub app_id: AppId,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
}

/// Identity of one durable encoded Chunk cache entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkCacheKey {
    pub app_id: AppId,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
    pub chunk_id: ChunkId,
}

/// Whether one durable cache entry holds a Manifest or an encoded Chunk.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum CacheEntryKind {
    Manifest,
    Chunk,
}

/// One entry observed while scanning the durable content cache.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentCacheEntry {
    pub kind: CacheEntryKind,
    pub bytes: u64,
    /// Last-use time, updated when a live read validates this entry.
    pub modified: SystemTime,
    /// Path relative to the cache root, for diagnostics and targeted removal.
    pub path: String,
}

/// A bounded scan of the durable content cache.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentCacheIndex {
    /// Entries ordered by path, so a scan is reproducible.
    pub entries: Vec<ContentCacheEntry>,
    pub total_bytes: u64,
}

impl ContentCacheIndex {
    /// Returns whether the scan observed any entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Bounds for one cache scan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentCacheLimits {
    pub max_entries: u32,
}

impl Default for ContentCacheLimits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
        }
    }
}

/// What one eviction pass removed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CacheEvictionReport {
    pub removed_files: u32,
    pub removed_bytes: u64,
    pub remaining_bytes: u64,
}

/// A bounded, atomically replaced cache for validated Manifest bytes and encoded Chunk bytes.
///
/// Cache entries are integrity-checked storage artifacts, not authenticity or authorization
/// evidence. Secrets and access material must never be passed to this type.
#[derive(Clone, Debug)]
pub struct ContentCache {
    storage: FileStorage,
    max_entry_bytes: u64,
}

impl ContentCache {
    /// Creates a cache rooted at an application-private directory.
    pub fn new(root: impl Into<PathBuf>, max_entry_bytes: u64) -> Result<Self, StorageError> {
        if max_entry_bytes == 0 {
            return Err(StorageError::InvalidCache("entry limit must be non-zero"));
        }
        Ok(Self {
            storage: FileStorage::new(root)?,
            max_entry_bytes,
        })
    }

    /// Returns one cached Manifest, or `None` when it is absent or corrupt.
    pub fn load_manifest(&self, key: ManifestCacheKey) -> Result<Option<Vec<u8>>, StorageError> {
        self.load(
            &manifest_cache_path(key)?,
            CONTENT_CACHE_KIND_MANIFEST,
            key.app_id,
            key.depot_id,
            key.manifest_id,
            ChunkId::zero(),
        )
    }

    /// Atomically replaces one cached Manifest after writing and syncing a private staging file.
    pub fn store_manifest(&self, key: ManifestCacheKey, bytes: &[u8]) -> Result<(), StorageError> {
        self.store(
            &manifest_cache_path(key)?,
            CONTENT_CACHE_KIND_MANIFEST,
            key.app_id,
            key.depot_id,
            key.manifest_id,
            ChunkId::zero(),
            bytes,
        )
    }

    /// Removes one cached Manifest.
    ///
    /// Callers use this after the content decoder rejects an otherwise storage-valid entry. Missing entries
    /// are accepted so corruption recovery can remain best effort and immediately continue to the network.
    pub fn remove_manifest(&self, key: ManifestCacheKey) -> Result<(), StorageError> {
        self.storage.remove_published(&manifest_cache_path(key)?)
    }

    /// Returns one cached encoded Chunk, or `None` when it is absent or corrupt.
    pub fn load_chunk(&self, key: ChunkCacheKey) -> Result<Option<Vec<u8>>, StorageError> {
        self.load(
            &chunk_cache_path(key)?,
            CONTENT_CACHE_KIND_CHUNK,
            key.app_id,
            key.depot_id,
            key.manifest_id,
            key.chunk_id,
        )
    }

    /// Atomically replaces one cached encoded Chunk after bounded validation.
    pub fn store_chunk(&self, key: ChunkCacheKey, bytes: &[u8]) -> Result<(), StorageError> {
        self.store(
            &chunk_cache_path(key)?,
            CONTENT_CACHE_KIND_CHUNK,
            key.app_id,
            key.depot_id,
            key.manifest_id,
            key.chunk_id,
            bytes,
        )
    }

    fn load(
        &self,
        path: &RelativePath,
        kind: u8,
        app_id: AppId,
        depot_id: DepotId,
        manifest_id: ManifestId,
        chunk_id: ChunkId,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let mut source = match self.storage.open_source(path) {
            Ok(source) => source,
            Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        let length = source.len()?;
        let max_file_length = u64::try_from(CONTENT_CACHE_HEADER_BYTES)
            .map_err(|_| StorageError::ArithmeticOverflow)?
            .checked_add(self.max_entry_bytes)
            .ok_or(StorageError::ArithmeticOverflow)?;
        if length < u64::try_from(CONTENT_CACHE_HEADER_BYTES).unwrap_or(u64::MAX)
            || length > max_file_length
        {
            self.storage.remove_published(path)?;
            return Ok(None);
        }
        let bytes = read_source(&mut source, length)?;
        match decode_cache_entry(
            &bytes,
            kind,
            app_id,
            depot_id,
            manifest_id,
            chunk_id,
            self.max_entry_bytes,
        ) {
            Ok(payload) => {
                self.touch_recency(path);
                Ok(Some(payload))
            }
            Err(_) => {
                self.storage.remove_published(path)?;
                Ok(None)
            }
        }
    }

    /// Marks a validated entry as recently used so eviction can prefer colder entries.
    ///
    /// Recency is best effort: a failure to update the timestamp must never fail a cache read.
    fn touch_recency(&self, path: &RelativePath) {
        let full = self.storage.root().join(path.as_str());
        if let Ok(file) = File::open(&full) {
            let _ = file.set_modified(SystemTime::now());
        }
    }

    /// Returns a bounded scan of the durable cache, ordered by path.
    pub fn index(&self) -> Result<ContentCacheIndex, StorageError> {
        self.index_with_limits(ContentCacheLimits::default())
    }

    /// Returns a bounded scan of the durable cache with explicit limits.
    pub fn index_with_limits(
        &self,
        limits: ContentCacheLimits,
    ) -> Result<ContentCacheIndex, StorageError> {
        if limits.max_entries == 0 {
            return Err(StorageError::InvalidCache("scan limit must be non-zero"));
        }
        let root = self.storage.root().to_path_buf();
        let mut index = ContentCacheIndex::default();
        for (directory, kind) in [
            ("manifests", CacheEntryKind::Manifest),
            ("chunks", CacheEntryKind::Chunk),
        ] {
            let base = root.join(directory);
            if base.is_dir() {
                scan_cache_directory(&base, &root, kind, limits, &mut index)?;
            }
        }
        index
            .entries
            .sort_by(|left, right| left.path.cmp(&right.path));
        Ok(index)
    }

    /// Removes least-recently-used entries until the cache fits `max_bytes`.
    ///
    /// A pass within budget removes nothing. Eviction only deletes cache entries; it never touches
    /// staging, published content, or checkpoint state, and it never follows a symlink.
    pub fn evict_to_budget(
        &self,
        max_bytes: u64,
        limits: ContentCacheLimits,
    ) -> Result<CacheEvictionReport, StorageError> {
        let index = self.index_with_limits(limits)?;
        let mut report = CacheEvictionReport {
            remaining_bytes: index.total_bytes,
            ..CacheEvictionReport::default()
        };
        if index.total_bytes <= max_bytes {
            return Ok(report);
        }
        let mut entries = index.entries;
        entries.sort_by(|left, right| {
            left.modified
                .cmp(&right.modified)
                .then_with(|| left.path.cmp(&right.path))
        });
        let root = self.storage.root().to_path_buf();
        for entry in entries {
            if report.remaining_bytes <= max_bytes {
                break;
            }
            let path = root.join(&entry.path);
            match fs::symlink_metadata(&path) {
                Ok(metadata)
                    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() =>
                {
                    continue
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    report.remaining_bytes = report.remaining_bytes.saturating_sub(entry.bytes);
                    continue;
                }
                Err(error) => return Err(StorageError::Io(error)),
            }
            self.storage.revalidate_parent(&path)?;
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(StorageError::UnsafePath);
            }
            fs::remove_file(&path)?;
            report.removed_files = report.removed_files.saturating_add(1);
            report.removed_bytes = report.removed_bytes.saturating_add(entry.bytes);
            report.remaining_bytes = report.remaining_bytes.saturating_sub(entry.bytes);
        }
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    fn store(
        &self,
        destination: &RelativePath,
        kind: u8,
        app_id: AppId,
        depot_id: DepotId,
        manifest_id: ManifestId,
        chunk_id: ChunkId,
        payload: &[u8],
    ) -> Result<(), StorageError> {
        let encoded = encode_cache_entry(
            kind,
            app_id,
            depot_id,
            manifest_id,
            chunk_id,
            payload,
            self.max_entry_bytes,
        )?;
        let staging = RelativePath::new(format!(
            "cache-entry-{}-{}.tmp",
            std::process::id(),
            NEXT_CACHE_STAGING_ID.fetch_add(1, Ordering::Relaxed)
        ))
        .map_err(|_| StorageError::UnsafePath)?;
        let result = (|| {
            let mut sink = self.storage.open_staging(
                &staging,
                u64::try_from(encoded.len()).map_err(|_| StorageError::ArithmeticOverflow)?,
            )?;
            sink.write_at(0, &encoded)?;
            sink.sync()?;
            // Windows replacement primitives require the source handle to be closed before it can be moved.
            // The bytes are already durable, so release the staging sink before publication on every platform.
            drop(sink);
            self.storage.publish(&staging, destination)
        })();
        if result.is_err() {
            let _ = self.storage.remove(&staging);
        }
        result
    }
}

fn scan_cache_directory(
    directory: &Path,
    root: &Path,
    kind: CacheEntryKind,
    limits: ContentCacheLimits,
    index: &mut ContentCacheIndex,
) -> Result<(), StorageError> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.file_type().is_dir() {
            scan_cache_directory(&path, root, kind, limits, index)?;
            continue;
        }
        if !metadata.file_type().is_file() {
            continue;
        }
        let entries = u64::try_from(index.entries.len())
            .map_err(|_| StorageError::ArithmeticOverflow)?
            .checked_add(1)
            .ok_or(StorageError::ArithmeticOverflow)?;
        if entries > u64::from(limits.max_entries) {
            return Err(StorageError::CacheIndexTooLarge {
                entries,
                limit: limits.max_entries,
            });
        }
        let bytes = metadata.len();
        index.total_bytes = index
            .total_bytes
            .checked_add(bytes)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        index.entries.push(ContentCacheEntry {
            kind,
            bytes,
            modified: metadata.modified()?,
            path: relative,
        });
    }
    Ok(())
}

fn manifest_cache_path(key: ManifestCacheKey) -> Result<RelativePath, StorageError> {
    RelativePath::new(format!(
        "manifests/{}/{}/{}.manifest",
        key.app_id, key.depot_id, key.manifest_id
    ))
    .map_err(|_| StorageError::UnsafePath)
}

fn chunk_cache_path(key: ChunkCacheKey) -> Result<RelativePath, StorageError> {
    RelativePath::new(format!(
        "chunks/{}/{}/{}/{}.chunk",
        key.app_id, key.depot_id, key.manifest_id, key.chunk_id
    ))
    .map_err(|_| StorageError::UnsafePath)
}

fn encode_cache_entry(
    kind: u8,
    app_id: AppId,
    depot_id: DepotId,
    manifest_id: ManifestId,
    chunk_id: ChunkId,
    payload: &[u8],
    max_entry_bytes: u64,
) -> Result<Vec<u8>, StorageError> {
    let payload_length =
        u64::try_from(payload.len()).map_err(|_| StorageError::ArithmeticOverflow)?;
    if payload_length > max_entry_bytes {
        return Err(StorageError::InvalidCache("entry exceeds configured limit"));
    }
    let mut encoded = Vec::new();
    encoded
        .try_reserve_exact(
            CONTENT_CACHE_HEADER_BYTES
                .checked_add(payload.len())
                .ok_or(StorageError::ArithmeticOverflow)?,
        )
        .map_err(|_| StorageError::InvalidCache("cache entry allocation failed"))?;
    encoded.extend_from_slice(&CONTENT_CACHE_MAGIC);
    encoded.extend_from_slice(&CONTENT_CACHE_FORMAT_VERSION.to_le_bytes());
    encoded.push(kind);
    encoded.push(0);
    encoded.extend_from_slice(&app_id.get().to_le_bytes());
    encoded.extend_from_slice(&depot_id.get().to_le_bytes());
    encoded.extend_from_slice(&manifest_id.get().to_le_bytes());
    encoded.extend_from_slice(chunk_id.as_bytes());
    encoded.extend_from_slice(&payload_length.to_le_bytes());
    encoded.extend_from_slice(&Sha1::digest(payload));
    encoded.extend_from_slice(payload);
    Ok(encoded)
}

fn decode_cache_entry(
    encoded: &[u8],
    expected_kind: u8,
    app_id: AppId,
    depot_id: DepotId,
    manifest_id: ManifestId,
    chunk_id: ChunkId,
    max_entry_bytes: u64,
) -> Result<Vec<u8>, StorageError> {
    if encoded.len() < CONTENT_CACHE_HEADER_BYTES || encoded[..4] != CONTENT_CACHE_MAGIC {
        return Err(StorageError::InvalidCache("header mismatch"));
    }
    if u16::from_le_bytes([encoded[4], encoded[5]]) != CONTENT_CACHE_FORMAT_VERSION
        || encoded[6] != expected_kind
        || encoded[7] != 0
    {
        return Err(StorageError::InvalidCache("version or kind mismatch"));
    }
    let read_u64 = |offset: usize| -> Result<u64, StorageError> {
        let end = offset
            .checked_add(8)
            .ok_or(StorageError::ArithmeticOverflow)?;
        let bytes = encoded
            .get(offset..end)
            .ok_or(StorageError::InvalidCache("header truncated"))?;
        Ok(u64::from_le_bytes(
            bytes
                .try_into()
                .map_err(|_| StorageError::InvalidCache("header field"))?,
        ))
    };
    if read_u64(8)? != app_id.get()
        || read_u64(16)? != depot_id.get()
        || read_u64(24)? != manifest_id.get()
    {
        return Err(StorageError::InvalidCache("identity mismatch"));
    }
    if encoded.get(32..52) != Some(chunk_id.as_bytes()) {
        return Err(StorageError::InvalidCache("chunk identity mismatch"));
    }
    let payload_length = read_u64(52)?;
    if payload_length > max_entry_bytes {
        return Err(StorageError::InvalidCache(
            "payload exceeds configured limit",
        ));
    }
    let payload_length_usize =
        usize::try_from(payload_length).map_err(|_| StorageError::ArithmeticOverflow)?;
    let payload_end = CONTENT_CACHE_HEADER_BYTES
        .checked_add(payload_length_usize)
        .ok_or(StorageError::ArithmeticOverflow)?;
    if payload_end != encoded.len() {
        return Err(StorageError::InvalidCache("payload length mismatch"));
    }
    let payload = encoded[CONTENT_CACHE_HEADER_BYTES..].to_vec();
    if encoded[60..80] != Sha1::digest(&payload)[..] {
        return Err(StorageError::InvalidCache("payload checksum mismatch"));
    }
    Ok(payload)
}

fn read_source<S: RandomAccessSource>(
    source: &mut S,
    length: u64,
) -> Result<Vec<u8>, StorageError> {
    let length_usize = usize::try_from(length).map_err(|_| StorageError::ArithmeticOverflow)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(length_usize)
        .map_err(|_| StorageError::InvalidCache("cache entry allocation failed"))?;
    output.resize(length_usize, 0);
    let mut offset = 0_u64;
    while offset < length {
        let offset_usize = usize::try_from(offset).map_err(|_| StorageError::ArithmeticOverflow)?;
        let count = source.read_at(offset, &mut output[offset_usize..])?;
        if count == 0 {
            return Err(StorageError::InvalidCache("cache entry truncated"));
        }
        offset = offset
            .checked_add(u64::try_from(count).map_err(|_| StorageError::ArithmeticOverflow)?)
            .ok_or(StorageError::ArithmeticOverflow)?;
    }
    Ok(output)
}

impl StorageProvider for FileStorage {
    type Source = FileSource;
    type Sink = FileSink;

    fn open_source(&self, path: &RelativePath) -> Result<Self::Source, StorageError> {
        let path = self.checked_path(path)?;
        let path_metadata = safe_regular_file_metadata(&path, false)?;
        let file = File::open(&path)?;
        validate_opened_file(&path_metadata, &file.metadata()?, false)?;
        Ok(FileSource { file })
    }

    fn open_staging(&self, path: &RelativePath, length: u64) -> Result<Self::Sink, StorageError> {
        let path = self.checked_staging_path(path)?;
        self.ensure_parent(&path)?;
        let file = match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                validate_regular_file_metadata(&metadata, true)?;
                OpenOptions::new().read(true).write(true).open(&path)?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .open(&path)?,
            Err(error) => return Err(StorageError::Io(error)),
        };
        let path_metadata = safe_regular_file_metadata(&path, true)?;
        validate_opened_file(&path_metadata, &file.metadata()?, true)?;
        file.set_len(length)?;
        Ok(FileSink { file, length })
    }

    fn publish(
        &self,
        staging: &RelativePath,
        destination: &RelativePath,
    ) -> Result<(), StorageError> {
        let source = self.checked_staging_path(staging)?;
        match fs::symlink_metadata(&source) {
            Ok(metadata) => validate_regular_file_metadata(&metadata, true)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(StorageError::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    "staging file does not exist",
                )))
            }
            Err(error) => return Err(StorageError::Io(error)),
        }
        let destination = self.checked_path(destination)?;
        self.ensure_parent(&destination)?;
        let destination_exists = match fs::symlink_metadata(&destination) {
            Ok(metadata) => {
                validate_regular_file_metadata(&metadata, false)?;
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(StorageError::Io(error)),
        };
        self.revalidate_parent(&source)?;
        self.revalidate_parent(&destination)?;
        validate_regular_file_metadata(&fs::symlink_metadata(&source)?, true)?;
        replace_file(&source, &destination, destination_exists)?;
        sync_directory_chain(destination.parent(), &self.root)?;
        Ok(())
    }

    fn staging_exists(&self, path: &RelativePath) -> Result<bool, StorageError> {
        let path = self.checked_staging_path(path)?;
        Ok(path.is_file())
    }

    fn remove(&self, path: &RelativePath) -> Result<(), StorageError> {
        let path = self.checked_staging_path(path)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                validate_regular_file_metadata(&metadata, true)?;
                self.revalidate_parent(&path)?;
                validate_regular_file_metadata(&fs::symlink_metadata(&path)?, true)?;
                fs::remove_file(path)?;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(StorageError::Io(error)),
        }
    }

    fn cleanup_staging(
        &self,
        policy: StagingCleanupPolicy,
    ) -> Result<StagingCleanupReport, StorageError> {
        reject_symlink_components(&self.staging)?;
        validate_private_directory(&self.root)?;
        validate_private_directory(&self.staging)?;
        clean_tree(&self.staging, policy)
    }
}

fn clean_tree(
    path: &Path,
    policy: StagingCleanupPolicy,
) -> Result<StagingCleanupReport, StorageError> {
    let mut report = StagingCleanupReport::default();
    for entry in fs::read_dir(path)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.file_type().is_dir() {
            let child = clean_tree(&path, policy)?;
            report.removed_files = report
                .removed_files
                .checked_add(child.removed_files)
                .ok_or(StorageError::ArithmeticOverflow)?;
            report.removed_bytes = report
                .removed_bytes
                .checked_add(child.removed_bytes)
                .ok_or(StorageError::ArithmeticOverflow)?;
            reject_symlink_components(path.parent().unwrap_or_else(|| Path::new("")))?;
            let current = fs::symlink_metadata(&path)?;
            if current.file_type().is_symlink() || !current.file_type().is_dir() {
                return Err(StorageError::UnsafePath);
            }
            match fs::remove_dir(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {}
                Err(error) => return Err(StorageError::Io(error)),
            }
        } else if metadata.file_type().is_file() && metadata.modified()? <= policy.modified_before {
            let length = metadata.len();
            reject_symlink_components(path.parent().unwrap_or_else(|| Path::new("")))?;
            validate_regular_file_metadata(&fs::symlink_metadata(&path)?, true)?;
            fs::remove_file(path)?;
            report.removed_files = report
                .removed_files
                .checked_add(1)
                .ok_or(StorageError::ArithmeticOverflow)?;
            report.removed_bytes = report
                .removed_bytes
                .checked_add(length)
                .ok_or(StorageError::ArithmeticOverflow)?;
        }
    }
    Ok(report)
}

/// A random-access filesystem source.
pub struct FileSource {
    file: File,
}

impl RandomAccessSource for FileSource {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError> {
        self.file.seek(SeekFrom::Start(offset))?;
        Ok(self.file.read(buffer)?)
    }

    fn len(&mut self) -> Result<u64, StorageError> {
        Ok(self.file.metadata()?.len())
    }
}

/// A random-access filesystem sink.
pub struct FileSink {
    file: File,
    length: u64,
}

impl RandomAccessSink for FileSink {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError> {
        self.file.seek(SeekFrom::Start(offset))?;
        Ok(self.file.read(buffer)?)
    }

    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), StorageError> {
        let byte_length =
            u64::try_from(bytes.len()).map_err(|_| StorageError::ArithmeticOverflow)?;
        let end = offset
            .checked_add(byte_length)
            .ok_or(StorageError::ArithmeticOverflow)?;
        if end > self.length {
            return Err(StorageError::InvalidCheckpoint(
                "write exceeds staging length",
            ));
        }
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(bytes)?;
        Ok(())
    }

    fn sync(&mut self) -> Result<(), StorageError> {
        self.file.sync_all()?;
        Ok(())
    }

    fn len(&mut self) -> Result<u64, StorageError> {
        Ok(self.length)
    }
}

#[cfg(not(windows))]
fn replace_file(
    source: &Path,
    destination: &Path,
    _destination_exists: bool,
) -> Result<(), StorageError> {
    fs::rename(source, destination)?;
    Ok(())
}

#[cfg(windows)]
fn replace_file(
    source: &Path,
    destination: &Path,
    destination_exists: bool,
) -> Result<(), StorageError> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

    #[link(name = "kernel32")]
    extern "system" {
        fn ReplaceFileW(
            replaced: *const u16,
            replacement: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *const core::ffi::c_void,
            reserved: *const core::ffi::c_void,
        ) -> i32;
        fn MoveFileExW(existing: *const u16, replacement: *const u16, flags: u32) -> i32;
    }

    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let moved = if destination_exists {
        // ReplaceFileW is Windows' atomic existing-file replacement primitive: the destination is
        // never deleted before the replacement is installed.
        unsafe {
            ReplaceFileW(
                destination.as_ptr(),
                source.as_ptr(),
                ptr::null(),
                0,
                ptr::null(),
                ptr::null(),
            )
        }
    } else {
        // A new destination needs only an atomic move; no replacement semantics are involved.
        unsafe {
            MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        }
    };
    if moved == 0 {
        return Err(StorageError::Io(io::Error::last_os_error()));
    }
    Ok(())
}

fn sync_directory_chain(parent: Option<&Path>, root: &Path) -> Result<(), StorageError> {
    let Some(parent) = parent else {
        return Ok(());
    };
    for directory in parent.ancestors() {
        sync_published_directory(directory)?;
        if directory == root {
            break;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn sync_published_directory(path: &Path) -> Result<(), StorageError> {
    File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn sync_published_directory(_path: &Path) -> Result<(), StorageError> {
    // Windows directory handles need platform-specific access flags; MoveFileExW with
    // MOVEFILE_WRITE_THROUGH supplies the supported publication durability boundary there.
    Ok(())
}

fn sync_directory(path: Option<&Path>) -> Result<(), StorageError> {
    if let Some(path) = path {
        if let Ok(directory) = File::open(path) {
            directory.sync_all()?;
        }
    }
    Ok(())
}

/// Identity of one manifest-bound chunk checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckpointIdentity {
    pub app_id: AppId,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
    pub file_index: u32,
    pub chunk_index: u32,
    pub chunk_id: ChunkId,
    pub offset: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub checksum: u32,
}

/// A durable committed checkpoint journal entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckpointRecord {
    pub identity: CheckpointIdentity,
    pub committed_bytes: u64,
}

/// A versioned append-only checkpoint journal.
pub struct CheckpointJournal {
    file: File,
    identity: (AppId, DepotId, ManifestId),
}

/// The result of replaying a checkpoint journal at open time.
///
/// A crash can leave a partially written trailing record. That record was never committed, so it is
/// discarded and reported here; the journal is truncated back to the last complete record so the
/// next append starts on a clean boundary. A complete record that fails its checksum is corruption
/// and remains a hard error.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CheckpointReplay {
    pub records: Vec<CheckpointRecord>,
    /// Bytes of uncommitted trailing data discarded to reach the last complete record.
    pub discarded_tail_bytes: u64,
}

impl CheckpointReplay {
    /// Returns whether a partially written trailing record was discarded.
    pub const fn recovered_torn_tail(&self) -> bool {
        self.discarded_tail_bytes != 0
    }
}

impl CheckpointJournal {
    /// Opens a journal, discards an uncommitted torn tail, and replays valid records for the
    /// supplied manifest identity.
    pub fn open(
        path: impl AsRef<Path>,
        app_id: AppId,
        depot_id: DepotId,
        manifest_id: ManifestId,
    ) -> Result<(Self, CheckpointReplay), StorageError> {
        let path = path.as_ref();
        reject_symlink_components(path)?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
                reject_symlink_components(parent)?;
            }
        }
        let mut file = match fs::symlink_metadata(path) {
            Ok(metadata) => {
                validate_regular_file_metadata(&metadata, true)?;
                OpenOptions::new().read(true).append(true).open(path)?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => OpenOptions::new()
                .create_new(true)
                .read(true)
                .append(true)
                .open(path)?,
            Err(error) => return Err(StorageError::Io(error)),
        };
        let path_metadata = safe_regular_file_metadata(path, true)?;
        validate_opened_file(&path_metadata, &file.metadata()?, true)?;
        let (records, good_offset, truncated) = replay(&mut file, app_id, depot_id, manifest_id)?;
        let mut discarded_tail_bytes = 0_u64;
        if truncated {
            let length = file.metadata()?.len();
            discarded_tail_bytes = length.saturating_sub(good_offset);
            // The journal handle is opened for appending, and Windows refuses to truncate through such a
            // handle (`set_len` answers ACCESS_DENIED, with or without `write`), while Unix does not care.
            // The truncation therefore goes through a second handle opened for writing; the append handle
            // stays valid and its next append lands at the new end.
            {
                reject_symlink_components(path)?;
                let metadata = safe_regular_file_metadata(path, true)?;
                let truncate = OpenOptions::new().write(true).open(path)?;
                validate_opened_file(&metadata, &truncate.metadata()?, true)?;
                truncate.set_len(good_offset)?;
            }
            file.sync_all()?;
        }
        Ok((
            Self {
                file,
                identity: (app_id, depot_id, manifest_id),
            },
            CheckpointReplay {
                records,
                discarded_tail_bytes,
            },
        ))
    }

    /// Appends one record, flushes it, and crosses the journal durability boundary.
    pub fn append(&mut self, record: CheckpointRecord) -> Result<(), StorageError> {
        let identity = record.identity;
        if (identity.app_id, identity.depot_id, identity.manifest_id) != self.identity {
            return Err(StorageError::CheckpointIdentityMismatch);
        }
        if record.committed_bytes != identity.uncompressed_size {
            return Err(StorageError::InvalidCheckpoint("committed length mismatch"));
        }
        let body = encode_record(record)?;
        let length = u32::try_from(body.len()).map_err(|_| StorageError::ArithmeticOverflow)?;
        self.file.write_all(&length.to_le_bytes())?;
        self.file.write_all(&body)?;
        let crc = checksum(&body);
        self.file.write_all(&crc.to_le_bytes())?;
        self.file.sync_all()?;
        Ok(())
    }

    /// Removes a completed journal and synchronizes its parent directory.
    pub fn remove(path: impl AsRef<Path>) -> Result<(), StorageError> {
        let path = path.as_ref();
        reject_symlink_components(path)?;
        if let Ok(metadata) = fs::symlink_metadata(path) {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(StorageError::UnsafePath);
            }
        }
        reject_symlink_components(path.parent().unwrap_or_else(|| Path::new("")))?;
        if let Ok(metadata) = fs::symlink_metadata(path) {
            validate_regular_file_metadata(&metadata, true)?;
        }
        match fs::remove_file(path) {
            Ok(()) => sync_directory(path.parent()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(StorageError::Io(error)),
        }
    }
}

/// Replays complete records and reports whether the file ends with an uncommitted partial record.
///
/// Returns the decoded records, the byte offset of the last complete record boundary, and whether a
/// torn tail was detected. Truncation (EOF) inside a record's length, body, or checksum is a torn
/// tail; a checksum mismatch or an implausible length on a complete record is corruption.
fn replay(
    file: &mut File,
    app_id: AppId,
    depot_id: DepotId,
    manifest_id: ManifestId,
) -> Result<(Vec<CheckpointRecord>, u64, bool), StorageError> {
    file.seek(SeekFrom::Start(0))?;
    let mut records = Vec::new();
    let mut good_offset = 0_u64;
    loop {
        let record_start = good_offset;
        let mut length_bytes = [0_u8; 4];
        let read = file.read(&mut length_bytes)?;
        if read == 0 {
            return Ok((records, good_offset, false));
        }
        if read != length_bytes.len() {
            return Ok((records, record_start, true));
        }
        let length = u64::from(u32::from_le_bytes(length_bytes));
        if length > MAX_RECORD_BYTES {
            return Err(StorageError::RecordTooLarge(length));
        }
        let body_len = usize::try_from(length).map_err(|_| StorageError::ArithmeticOverflow)?;
        let mut body = vec![0_u8; body_len];
        if let Err(error) = file.read_exact(&mut body) {
            return match error.kind() {
                io::ErrorKind::UnexpectedEof => Ok((records, record_start, true)),
                _ => Err(StorageError::Io(error)),
            };
        }
        let mut crc_bytes = [0_u8; 4];
        if let Err(error) = file.read_exact(&mut crc_bytes) {
            return match error.kind() {
                io::ErrorKind::UnexpectedEof => Ok((records, record_start, true)),
                _ => Err(StorageError::Io(error)),
            };
        }
        if checksum(&body) != u32::from_le_bytes(crc_bytes) {
            return Err(StorageError::InvalidCheckpoint("record checksum mismatch"));
        }
        let record = decode_record(&body)?;
        let identity = record.identity;
        if (identity.app_id, identity.depot_id, identity.manifest_id)
            != (app_id, depot_id, manifest_id)
        {
            return Err(StorageError::CheckpointIdentityMismatch);
        }
        if record.committed_bytes != identity.uncompressed_size {
            return Err(StorageError::InvalidCheckpoint("committed length mismatch"));
        }
        records.push(record);
        good_offset = file.stream_position().map_err(StorageError::Io)?;
    }
}

#[cfg(unix)]
fn private_directory_identity_is_safe(
    mode: u32,
    owner_uid: u32,
    owner_gid: u32,
    process_uid: u32,
    process_gid: u32,
    allow_owned_group_write: bool,
) -> bool {
    owner_uid == process_uid
        && owner_gid == process_gid
        && mode & 0o002 == 0
        && (allow_owned_group_write || mode & 0o020 == 0)
}

#[cfg(unix)]
fn validate_private_directory(path: &Path) -> Result<(), StorageError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = fs::symlink_metadata(path)?;
    // Android's application sandbox commonly creates filesDir as 0770/0771. The group is the same
    // isolated app identity and SELinux domain, so group write is not a second principal there. Other Unix
    // hosts retain the stricter owner-only rule. Both paths still reject another owner/group and other-write.
    let process_uid = unsafe { libc::geteuid() };
    let process_gid = unsafe { libc::getegid() };
    if metadata.file_type().is_symlink()
        || !metadata.file_type().is_dir()
        || !private_directory_identity_is_safe(
            metadata.permissions().mode(),
            metadata.uid(),
            metadata.gid(),
            process_uid,
            process_gid,
            cfg!(target_os = "android"),
        )
    {
        return Err(StorageError::UnsafePath);
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_private_directory(path: &Path) -> Result<(), StorageError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(StorageError::UnsafePath);
    }
    Ok(())
}

fn safe_regular_file_metadata(
    path: &Path,
    reject_multiple_links: bool,
) -> Result<fs::Metadata, StorageError> {
    let metadata = fs::symlink_metadata(path)?;
    validate_regular_file_metadata(&metadata, reject_multiple_links)?;
    Ok(metadata)
}

fn validate_regular_file_metadata(
    metadata: &fs::Metadata,
    reject_multiple_links: bool,
) -> Result<(), StorageError> {
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(StorageError::UnsafePath);
    }
    validate_link_count(metadata, reject_multiple_links)
}

#[cfg(unix)]
fn validate_link_count(
    metadata: &fs::Metadata,
    reject_multiple_links: bool,
) -> Result<(), StorageError> {
    use std::os::unix::fs::MetadataExt;

    if reject_multiple_links && metadata.nlink() != 1 {
        return Err(StorageError::UnsafePath);
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_link_count(
    _metadata: &fs::Metadata,
    _reject_multiple_links: bool,
) -> Result<(), StorageError> {
    Ok(())
}

#[cfg(unix)]
fn validate_opened_file(
    path_metadata: &fs::Metadata,
    opened_metadata: &fs::Metadata,
    reject_multiple_links: bool,
) -> Result<(), StorageError> {
    use std::os::unix::fs::MetadataExt;

    validate_regular_file_metadata(opened_metadata, reject_multiple_links)?;
    if path_metadata.dev() != opened_metadata.dev() || path_metadata.ino() != opened_metadata.ino()
    {
        return Err(StorageError::UnsafePath);
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_opened_file(
    _path_metadata: &fs::Metadata,
    opened_metadata: &fs::Metadata,
    reject_multiple_links: bool,
) -> Result<(), StorageError> {
    validate_regular_file_metadata(opened_metadata, reject_multiple_links)
}

fn reject_symlink_components(path: &Path) -> Result<(), StorageError> {
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StorageError::UnsafePath)
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(StorageError::Io(error)),
        }
    }
    Ok(())
}

fn encode_record(record: CheckpointRecord) -> Result<Vec<u8>, StorageError> {
    let mut body = Vec::with_capacity(96);
    body.extend_from_slice(&JOURNAL_MAGIC);
    body.extend_from_slice(&CHECKPOINT_FORMAT_VERSION.to_le_bytes());
    body.extend_from_slice(&0_u16.to_le_bytes());
    let identity = record.identity;
    body.extend_from_slice(&identity.app_id.get().to_le_bytes());
    body.extend_from_slice(&identity.depot_id.get().to_le_bytes());
    body.extend_from_slice(&identity.manifest_id.get().to_le_bytes());
    body.extend_from_slice(&identity.file_index.to_le_bytes());
    body.extend_from_slice(&identity.chunk_index.to_le_bytes());
    body.extend_from_slice(identity.chunk_id.as_bytes());
    body.extend_from_slice(&identity.offset.to_le_bytes());
    body.extend_from_slice(&identity.compressed_size.to_le_bytes());
    body.extend_from_slice(&identity.uncompressed_size.to_le_bytes());
    body.extend_from_slice(&identity.checksum.to_le_bytes());
    body.extend_from_slice(&record.committed_bytes.to_le_bytes());
    Ok(body)
}

fn decode_record(body: &[u8]) -> Result<CheckpointRecord, StorageError> {
    if body.len() != 96 || body[..4] != JOURNAL_MAGIC {
        return Err(StorageError::InvalidCheckpoint("record header or length"));
    }
    let mut cursor = Cursor::new(&body[4..]);
    let version = read_u16(&mut cursor)?;
    if version != CHECKPOINT_FORMAT_VERSION {
        return Err(StorageError::InvalidCheckpoint(
            "unsupported journal version",
        ));
    }
    if read_u16(&mut cursor)? != 0 {
        return Err(StorageError::InvalidCheckpoint("reserved journal flags"));
    }
    let app_id = AppId::new(read_u64(&mut cursor)?);
    let depot_id = DepotId::new(read_u64(&mut cursor)?);
    let manifest_id = ManifestId::new(read_u64(&mut cursor)?);
    let file_index = read_u32(&mut cursor)?;
    let chunk_index = read_u32(&mut cursor)?;
    let mut id = [0_u8; ChunkId::LEN];
    cursor.read_exact(&mut id)?;
    let identity = CheckpointIdentity {
        app_id,
        depot_id,
        manifest_id,
        file_index,
        chunk_index,
        chunk_id: ChunkId::from_bytes(id),
        offset: read_u64(&mut cursor)?,
        compressed_size: read_u64(&mut cursor)?,
        uncompressed_size: read_u64(&mut cursor)?,
        checksum: read_u32(&mut cursor)?,
    };
    let committed_bytes = read_u64(&mut cursor)?;
    Ok(CheckpointRecord {
        identity,
        committed_bytes,
    })
}

fn read_u16(cursor: &mut Cursor<&[u8]>) -> Result<u16, StorageError> {
    let mut bytes = [0_u8; 2];
    cursor.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32(cursor: &mut Cursor<&[u8]>) -> Result<u32, StorageError> {
    let mut bytes = [0_u8; 4];
    cursor.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64(cursor: &mut Cursor<&[u8]>) -> Result<u64, StorageError> {
    let mut bytes = [0_u8; 8];
    cursor.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut value = 0x811c_9dc5_u32;
    for byte in bytes {
        value ^= u32::from(*byte);
        value = value.wrapping_mul(0x0100_0193);
    }
    value
}

/// A process-local in-memory random-access file useful for deterministic callers and tests.
#[derive(Clone, Debug, Default)]
pub struct MemoryFile {
    bytes: Vec<u8>,
}

impl MemoryFile {
    /// Creates a zero-filled file of `length` bytes.
    pub fn new(length: u64) -> Result<Self, StorageError> {
        let length = usize::try_from(length).map_err(|_| StorageError::ArithmeticOverflow)?;
        Ok(Self {
            bytes: vec![0; length],
        })
    }

    /// Borrows the complete file contents.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl RandomAccessSource for MemoryFile {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError> {
        let offset = usize::try_from(offset).map_err(|_| StorageError::ArithmeticOverflow)?;
        if offset >= self.bytes.len() {
            return Ok(0);
        }
        let length = buffer.len().min(self.bytes.len() - offset);
        buffer[..length].copy_from_slice(&self.bytes[offset..offset + length]);
        Ok(length)
    }

    fn len(&mut self) -> Result<u64, StorageError> {
        u64::try_from(self.bytes.len()).map_err(|_| StorageError::ArithmeticOverflow)
    }
}

impl RandomAccessSink for MemoryFile {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, StorageError> {
        RandomAccessSource::read_at(self, offset, buffer)
    }

    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), StorageError> {
        let offset = usize::try_from(offset).map_err(|_| StorageError::ArithmeticOverflow)?;
        let end = offset
            .checked_add(bytes.len())
            .ok_or(StorageError::ArithmeticOverflow)?;
        if end > self.bytes.len() {
            return Err(StorageError::InvalidCheckpoint("write exceeds memory file"));
        }
        self.bytes[offset..end].copy_from_slice(bytes);
        Ok(())
    }

    fn sync(&mut self) -> Result<(), StorageError> {
        Ok(())
    }

    fn len(&mut self) -> Result<u64, StorageError> {
        u64::try_from(self.bytes.len()).map_err(|_| StorageError::ArithmeticOverflow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEST_ROOT: AtomicU64 = AtomicU64::new(0);

    fn temp_root() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let ordinal = NEXT_TEST_ROOT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sc-storage-{}-{suffix}-{ordinal}",
            std::process::id()
        ))
    }

    fn identity() -> CheckpointIdentity {
        CheckpointIdentity {
            app_id: AppId::new(1),
            depot_id: DepotId::new(2),
            manifest_id: ManifestId::new(3),
            file_index: 4,
            chunk_index: 5,
            chunk_id: ChunkId::from_bytes([6; 20]),
            offset: 7,
            compressed_size: 8,
            uncompressed_size: 9,
            checksum: 10,
        }
    }

    #[test]
    fn checkpoint_round_trips_and_corruption_is_rejected() {
        let root = temp_root();
        let path = root.join("checkpoints.journal");
        let (mut journal, _) =
            CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
                .unwrap();
        let record = CheckpointRecord {
            identity: identity(),
            committed_bytes: 9,
        };
        journal.append(record).unwrap();
        drop(journal);
        let (_, replay) =
            CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
                .unwrap();
        assert!(!replay.recovered_torn_tail());
        assert_eq!(replay.discarded_tail_bytes, 0);
        assert_eq!(replay.records, vec![record]);
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3)),
            Err(StorageError::InvalidCheckpoint("record checksum mismatch"))
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn checkpoint_discards_an_uncommitted_torn_tail_and_keeps_committed_records() {
        let root = temp_root();
        let path = root.join("torn.journal");
        let (mut journal, _) =
            CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
                .unwrap();
        let record = CheckpointRecord {
            identity: identity(),
            committed_bytes: 9,
        };
        journal.append(record).unwrap();
        drop(journal);
        let committed_len = fs::read(&path).unwrap().len();

        for tail in [
            // A crash inside the 4-byte length prefix.
            vec![0x01_u8],
            vec![0x01, 0x00, 0x00],
            // A crash after the length prefix but before the body completed.
            vec![0x20, 0x00, 0x00, 0x00, 0xAA, 0xBB],
            // A crash after a complete body but before the checksum landed.
            vec![0x04, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0xDE, 0xAD],
        ] {
            let mut bytes = fs::read(&path).unwrap();
            bytes.truncate(committed_len as usize);
            bytes.extend_from_slice(&tail);
            fs::write(&path, &bytes).unwrap();

            let (mut journal, replay) =
                CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
                    .unwrap();
            assert_eq!(replay.records, vec![record], "tail {tail:?}");
            assert!(replay.recovered_torn_tail(), "tail {tail:?}");
            assert_eq!(
                replay.discarded_tail_bytes,
                u64::try_from(tail.len()).unwrap(),
                "tail {tail:?}"
            );

            // The journal is truncated to the last complete record, so a new append is readable.
            let second = CheckpointRecord {
                identity: CheckpointIdentity {
                    chunk_index: 2,
                    ..identity()
                },
                committed_bytes: 9,
            };
            journal.append(second).unwrap();
            drop(journal);
            let (_, replay) =
                CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
                    .unwrap();
            assert!(!replay.recovered_torn_tail(), "tail {tail:?}");
            assert_eq!(replay.records, vec![record, second], "tail {tail:?}");
        }

        // A complete record whose checksum is wrong is corruption, not a torn tail.
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(
            CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3)),
            Err(StorageError::InvalidCheckpoint("record checksum mismatch"))
        ));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn memory_file_is_random_access() {
        let mut file = MemoryFile::new(5).unwrap();
        file.write_at(2, b"xy").unwrap();
        let mut output = [0; 2];
        assert_eq!(
            RandomAccessSource::read_at(&mut file, 2, &mut output).unwrap(),
            2
        );
        assert_eq!(&output, b"xy");
    }

    #[test]
    fn preflight_preserves_unknown_capacity_and_types_insufficient_capacity() {
        struct Capacity(AvailableSpace);

        impl StorageProvider for Capacity {
            type Source = MemoryFile;
            type Sink = MemoryFile;

            fn available_staging_space(&self) -> Result<AvailableSpace, StorageError> {
                Ok(self.0)
            }

            fn open_source(&self, _: &RelativePath) -> Result<Self::Source, StorageError> {
                Err(StorageError::Unsupported("test source"))
            }

            fn open_staging(
                &self,
                _: &RelativePath,
                length: u64,
            ) -> Result<Self::Sink, StorageError> {
                MemoryFile::new(length)
            }

            fn publish(&self, _: &RelativePath, _: &RelativePath) -> Result<(), StorageError> {
                Ok(())
            }

            fn remove(&self, _: &RelativePath) -> Result<(), StorageError> {
                Ok(())
            }

            fn cleanup_staging(
                &self,
                _: StagingCleanupPolicy,
            ) -> Result<StagingCleanupReport, StorageError> {
                Ok(StagingCleanupReport::default())
            }
        }

        assert_eq!(
            Capacity(AvailableSpace::Unknown)
                .preflight_staging(17)
                .unwrap(),
            StagingPreflight {
                required_bytes: 17,
                available_space: AvailableSpace::Unknown,
            }
        );
        assert!(matches!(
            Capacity(AvailableSpace::Known(16)).preflight_staging(17),
            Err(StorageError::StorageFull {
                required: 17,
                available: 16
            })
        ));
    }

    fn publish_bytes(storage: &FileStorage, staging: &str, destination: &str, bytes: &[u8]) {
        let staging = RelativePath::new(staging).unwrap();
        let destination = RelativePath::new(destination).unwrap();
        let mut sink = storage
            .open_staging(&staging, u64::try_from(bytes.len()).unwrap())
            .unwrap();
        sink.write_at(0, bytes).unwrap();
        sink.sync().unwrap();
        drop(sink);
        storage.publish(&staging, &destination).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn android_private_directory_policy_allows_only_the_apps_own_group() {
        assert!(private_directory_identity_is_safe(
            0o771, 10_123, 10_123, 10_123, 10_123, true,
        ));
        assert!(!private_directory_identity_is_safe(
            0o771, 10_124, 10_123, 10_123, 10_123, true,
        ));
        assert!(!private_directory_identity_is_safe(
            0o771, 10_123, 10_124, 10_123, 10_123, true,
        ));
        assert!(!private_directory_identity_is_safe(
            0o777, 10_123, 10_123, 10_123, 10_123, true,
        ));
        assert!(!private_directory_identity_is_safe(
            0o770, 10_123, 10_123, 10_123, 10_123, false,
        ));
    }

    #[cfg(unix)]
    #[test]
    fn file_storage_rejects_a_group_or_other_writable_root() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o777)).unwrap();

        assert!(matches!(
            FileStorage::new(&root),
            Err(StorageError::UnsafePath)
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn staging_rejects_a_hardlinked_regular_file() {
        let root = temp_root();
        let storage = FileStorage::new(&root).unwrap();
        let staging = RelativePath::new("linked.part").unwrap();
        let original = root.join(".sc-staging/linked.part");
        fs::write(&original, b"data").unwrap();
        fs::hard_link(&original, root.join("outside-link")).unwrap();

        assert!(matches!(
            storage.open_staging(&staging, 4),
            Err(StorageError::UnsafePath)
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn checkpoint_rejects_a_hardlinked_journal() {
        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("linked.journal");
        fs::write(&path, []).unwrap();
        fs::hard_link(&path, root.join("outside-link")).unwrap();

        assert!(matches!(
            CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3)),
            Err(StorageError::UnsafePath)
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn staging_rejects_a_directory_swapped_to_a_symlink() {
        use std::os::unix::fs::symlink;

        let root = temp_root();
        let outside = temp_root();
        let storage = FileStorage::new(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::remove_dir(root.join(".sc-staging")).unwrap();
        symlink(&outside, root.join(".sc-staging")).unwrap();

        let staging = RelativePath::new("escaped.part").unwrap();
        assert!(matches!(
            storage.open_staging(&staging, 4),
            Err(StorageError::UnsafePath)
        ));
        assert!(!outside.join("escaped.part").exists());
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn publish_creates_nested_destination_directories() {
        let root = temp_root();
        let storage = FileStorage::new(&root).unwrap();

        publish_bytes(
            &storage,
            "incoming.part",
            "one/two/three/content.bin",
            b"published",
        );

        let destination = RelativePath::new("one/two/three/content.bin").unwrap();
        let mut source = storage.open_source(&destination).unwrap();
        let mut bytes = [0_u8; 9];
        assert_eq!(source.read_at(0, &mut bytes).unwrap(), bytes.len());
        assert_eq!(&bytes, b"published");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn publish_atomically_replaces_an_existing_destination() {
        let root = temp_root();
        let storage = FileStorage::new(&root).unwrap();

        publish_bytes(&storage, "first.part", "nested/content.bin", b"old");
        publish_bytes(
            &storage,
            "replacement.part",
            "nested/content.bin",
            b"replacement",
        );

        let destination = RelativePath::new("nested/content.bin").unwrap();
        let mut source = storage.open_source(&destination).unwrap();
        let mut bytes = [0_u8; 11];
        assert_eq!(source.read_at(0, &mut bytes).unwrap(), bytes.len());
        assert_eq!(&bytes, b"replacement");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn abandoned_cleanup_is_scoped_to_private_staging() {
        let root = temp_root();
        let storage = FileStorage::new(&root).unwrap();
        let staging = RelativePath::new("nested/old.part").unwrap();
        let mut sink = storage.open_staging(&staging, 4).unwrap();
        sink.write_at(0, b"part").unwrap();
        sink.sync().unwrap();
        fs::write(root.join("final.bin"), b"final").unwrap();

        let report = storage
            .cleanup_staging(StagingCleanupPolicy {
                modified_before: SystemTime::now(),
            })
            .unwrap();

        assert_eq!(report.removed_files, 1);
        assert_eq!(report.removed_bytes, 4);
        assert!(!storage.staging_exists(&staging).unwrap());
        assert_eq!(fs::read(root.join("final.bin")).unwrap(), b"final");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn content_cache_round_trips_manifest_and_chunk_entries() {
        let root = temp_root();
        let cache = ContentCache::new(&root, 1024).unwrap();
        let manifest_key = ManifestCacheKey {
            app_id: AppId::new(1),
            depot_id: DepotId::new(2),
            manifest_id: ManifestId::new(3),
        };
        let chunk_key = ChunkCacheKey {
            app_id: manifest_key.app_id,
            depot_id: manifest_key.depot_id,
            manifest_id: manifest_key.manifest_id,
            chunk_id: ChunkId::from_bytes([4; 20]),
        };

        assert_eq!(cache.load_manifest(manifest_key).unwrap(), None);
        cache
            .store_manifest(manifest_key, b"manifest-bytes")
            .unwrap();
        cache.store_chunk(chunk_key, b"encoded-chunk").unwrap();
        assert_eq!(
            cache.load_manifest(manifest_key).unwrap(),
            Some(b"manifest-bytes".to_vec())
        );
        assert_eq!(
            cache.load_chunk(chunk_key).unwrap(),
            Some(b"encoded-chunk".to_vec())
        );

        let _ = fs::remove_dir_all(root);
    }

    use std::time::Duration;

    struct JournalRng(u64);

    impl JournalRng {
        fn new(seed: u64) -> Self {
            Self(seed | 1)
        }

        fn next_u64(&mut self) -> u64 {
            let mut value = self.0;
            value ^= value << 13;
            value ^= value >> 7;
            value ^= value << 17;
            self.0 = value;
            value
        }

        fn below(&mut self, bound: u64) -> u64 {
            if bound == 0 {
                0
            } else {
                self.next_u64() % bound
            }
        }
    }

    #[test]
    fn arbitrary_journal_bytes_never_panic_and_truncation_always_recovers() {
        let root = temp_root();
        let path = root.join("fuzz.journal");
        let (mut journal, _) =
            CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
                .unwrap();
        for chunk_index in 0..3_u32 {
            journal
                .append(CheckpointRecord {
                    identity: CheckpointIdentity {
                        chunk_index,
                        ..identity()
                    },
                    committed_bytes: 9,
                })
                .unwrap();
        }
        drop(journal);
        let valid = fs::read(&path).unwrap();
        assert!(!valid.is_empty());

        // Truncation at any point of a committed journal recovers the surviving prefix. The sweep is
        // sampled every few bytes and always includes every exact record boundary, so the interesting
        // cases are covered without one fsync per byte.
        let mut keep_points: Vec<usize> = (0..=valid.len()).step_by(5).collect();
        let mut boundary = 0_usize;
        while boundary + 4 <= valid.len() {
            for offset in [boundary.saturating_sub(1), boundary, boundary + 1] {
                if offset <= valid.len() {
                    keep_points.push(offset);
                }
            }
            let body = u64::from(u32::from_le_bytes(
                valid[boundary..boundary + 4].try_into().unwrap_or([0; 4]),
            ));
            let step = 4 + usize::try_from(body).unwrap_or(0) + 4;
            if step == 0 {
                break;
            }
            boundary += step;
        }
        keep_points.push(valid.len());
        keep_points.sort_unstable();
        keep_points.dedup();

        for keep in keep_points {
            fs::write(&path, &valid[..keep]).unwrap();
            let (journal, replay) =
                CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
                    .unwrap();
            assert!(replay.records.len() <= 3);
            if keep == valid.len() {
                assert_eq!(replay.records.len(), 3);
                assert!(!replay.recovered_torn_tail());
            }
            drop(journal);
        }

        // Arbitrary bytes produce a typed result, never a panic.
        let mut rng = JournalRng::new(0x1234_5678_9abc_def0);
        let mut recovered = 0_u32;
        for _ in 0..400 {
            let length = usize::try_from(rng.below(96)).unwrap_or(0);
            let mut bytes = Vec::with_capacity(length);
            for _ in 0..length {
                bytes.push(u8::try_from(rng.next_u64() >> 24).unwrap_or(0));
            }
            fs::write(&path, &bytes).unwrap();
            if let Ok((journal, replay)) =
                CheckpointJournal::open(&path, AppId::new(1), DepotId::new(2), ManifestId::new(3))
            {
                assert!(replay.records.len() <= 3);
                drop(journal);
                recovered += 1;
            }
            let _ = fs::remove_file(&path);
        }
        // The generator is expected to reach the recovery path sometimes; a run that never does would
        // make the property vacuous.
        assert!(recovered > 0, "no arbitrary input exercised recovery");
        let _ = fs::remove_dir_all(root);
    }

    fn cache_root_entry(root: &Path, relative: &RelativePath) -> PathBuf {
        root.join(relative.as_str())
    }

    #[test]
    fn cache_index_reports_entries_and_total_bytes() {
        let root = temp_root();
        let cache = ContentCache::new(&root, 1024).unwrap();
        assert!(cache.index().unwrap().is_empty());

        let manifest_key = ManifestCacheKey {
            app_id: AppId::new(1),
            depot_id: DepotId::new(2),
            manifest_id: ManifestId::new(3),
        };
        let chunk_key = ChunkCacheKey {
            chunk_id: ChunkId::from_bytes([4; 20]),
            ..ChunkCacheKey {
                app_id: manifest_key.app_id,
                depot_id: manifest_key.depot_id,
                manifest_id: manifest_key.manifest_id,
                chunk_id: ChunkId::zero(),
            }
        };
        cache
            .store_manifest(manifest_key, b"manifest-bytes")
            .unwrap();
        cache.store_chunk(chunk_key, b"encoded-chunk").unwrap();

        let index = cache.index().unwrap();
        assert_eq!(index.entries.len(), 2);
        // Entries are ordered by path, so the chunk tree sorts before the manifest tree.
        assert_eq!(index.entries[0].kind, CacheEntryKind::Chunk);
        assert_eq!(index.entries[1].kind, CacheEntryKind::Manifest);
        let expected: u64 = index.entries.iter().map(|entry| entry.bytes).sum();
        assert_eq!(index.total_bytes, expected);
        assert_eq!(index.entries[1].path, "manifests/1/2/3.manifest");
        assert!(index.entries[0].path.starts_with("chunks/1/2/3/"));

        let limited = cache
            .index_with_limits(ContentCacheLimits { max_entries: 1 })
            .unwrap_err();
        assert!(matches!(
            limited,
            StorageError::CacheIndexTooLarge { limit: 1, .. }
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cache_eviction_removes_the_least_recently_used_entries_to_a_budget() {
        let root = temp_root();
        let cache = ContentCache::new(&root, 4096).unwrap();
        let key = |id: u8| ChunkCacheKey {
            app_id: AppId::new(1),
            depot_id: DepotId::new(2),
            manifest_id: ManifestId::new(3),
            chunk_id: ChunkId::from_bytes([id; 20]),
        };
        for id in [1_u8, 2, 3] {
            cache.store_chunk(key(id), b"payload").unwrap();
        }

        // Pin recency deterministically instead of relying on filesystem timestamp resolution.
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        for (id, age) in [(1_u8, 30_u64), (2, 20), (3, 0)] {
            let path = cache_root_entry(&root, &chunk_cache_path(key(id)).unwrap());
            let file = File::options().write(true).open(&path).unwrap();
            file.set_modified(base - Duration::from_secs(age)).unwrap();
        }

        let index = cache.index().unwrap();
        let total = index.total_bytes;
        let single = index.entries[0].bytes;

        // A budget that fits one entry evicts the two coldest ones.
        let report = cache
            .evict_to_budget(single, ContentCacheLimits::default())
            .unwrap();
        assert_eq!(report.removed_files, 2);
        assert_eq!(report.removed_bytes, total - single);
        assert_eq!(report.remaining_bytes, single);
        assert!(report.remaining_bytes <= single);
        assert!(cache.load_chunk(key(1)).unwrap().is_none());
        assert!(cache.load_chunk(key(2)).unwrap().is_none());
        assert_eq!(cache.load_chunk(key(3)).unwrap(), Some(b"payload".to_vec()));

        // A pass that already fits the budget removes nothing.
        let noop = cache
            .evict_to_budget(single, ContentCacheLimits::default())
            .unwrap();
        assert_eq!(noop.removed_files, 0);
        assert_eq!(noop.remaining_bytes, single);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cache_recency_keeps_a_recently_read_entry_during_eviction() {
        let root = temp_root();
        let cache = ContentCache::new(&root, 4096).unwrap();
        let key = |id: u8| ChunkCacheKey {
            app_id: AppId::new(1),
            depot_id: DepotId::new(2),
            manifest_id: ManifestId::new(3),
            chunk_id: ChunkId::from_bytes([id; 20]),
        };
        for id in [1_u8, 2] {
            cache.store_chunk(key(id), b"payload").unwrap();
        }
        // Age both entries to the same past instant, then let a live read refresh one of them.
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        for id in [1_u8, 2] {
            let path = cache_root_entry(&root, &chunk_cache_path(key(id)).unwrap());
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(base)
                .unwrap();
        }
        assert_eq!(cache.load_chunk(key(2)).unwrap(), Some(b"payload".to_vec()));

        let single = cache.index().unwrap().entries[0].bytes;
        let report = cache
            .evict_to_budget(single, ContentCacheLimits::default())
            .unwrap();
        assert_eq!(report.removed_files, 1);
        // The entry that was read is the one kept.
        assert!(cache.load_chunk(key(1)).unwrap().is_none());
        assert_eq!(cache.load_chunk(key(2)).unwrap(), Some(b"payload".to_vec()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn content_cache_replaces_entries_atomically_and_discards_corruption() {
        let root = temp_root();
        let cache = ContentCache::new(&root, 1024).unwrap();
        let key = ManifestCacheKey {
            app_id: AppId::new(10),
            depot_id: DepotId::new(20),
            manifest_id: ManifestId::new(30),
        };
        cache.store_manifest(key, b"first").unwrap();
        cache.store_manifest(key, b"replacement").unwrap();
        assert_eq!(
            cache.load_manifest(key).unwrap(),
            Some(b"replacement".to_vec())
        );

        let path = root.join("manifests/10/20/30.manifest");
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert_eq!(cache.load_manifest(key).unwrap(), None);
        assert!(!path.exists());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn content_cache_rejects_entries_over_the_configured_limit() {
        let root = temp_root();
        let cache = ContentCache::new(&root, 4).unwrap();
        let key = ManifestCacheKey {
            app_id: AppId::new(1),
            depot_id: DepotId::new(2),
            manifest_id: ManifestId::new(3),
        };
        assert!(matches!(
            cache.store_manifest(key, b"12345"),
            Err(StorageError::InvalidCache("entry exceeds configured limit"))
        ));
        let _ = fs::remove_dir_all(root);
    }
}
