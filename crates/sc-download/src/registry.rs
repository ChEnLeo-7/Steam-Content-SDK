//! A durable registry of resumable download tasks.
//!
//! The checkpoint journal remains the durability authority for downloaded bytes. This registry is a
//! rebuildable *index* over tasks: it records which durable task artifacts exist so a restart can
//! enumerate resumable work instead of waiting for the caller to re-supply every request.
//!
//! The registry is deliberately tolerant where the journal is strict. A journal that loses bytes must
//! fail loudly, because those bytes were reported as committed. A registry entry is only an index, so
//! an unreadable entry is skipped and counted rather than blocking unrelated work. Writes rewrite the
//! whole bounded file through a temporary file and an atomic rename, so a crash leaves either the old
//! or the new index, never a mixture.

use sc_types::{AppId, DepotId, ManifestId, RelativePath};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const REGISTRY_MAGIC: [u8; 4] = *b"SCRT";
const REGISTRY_VERSION: u16 = 1;
const RECORD_HEADER_BYTES: u64 = 4;
const RECORD_CHECKSUM_BYTES: u64 = 4;
const MAX_NAME_BYTES: usize = 255;
const TEMP_CREATE_ATTEMPTS: u32 = 128;
static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

/// Bounds for a registry file. Both limits exist so a corrupted file cannot force unbounded work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TaskRegistryLimits {
    pub max_records: u32,
    pub max_record_bytes: u64,
}

impl Default for TaskRegistryLimits {
    fn default() -> Self {
        Self {
            max_records: 256,
            max_record_bytes: 4 * 1024,
        }
    }
}

impl TaskRegistryLimits {
    fn validate(self) -> Result<Self, TaskRegistryError> {
        if self.max_records == 0 || self.max_record_bytes == 0 {
            return Err(TaskRegistryError::InvalidLimits);
        }
        Ok(self)
    }
}

/// One durable, resumable download task.
///
/// The identity of a task is the pair `(manifest_id, destination)`. The checkpoint file is stored as a
/// bare name resolved against the registry directory, so the registry never records an absolute host
/// path or a user-visible directory layout.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DownloadTaskRecord {
    pub app_id: AppId,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
    pub destination: String,
    pub checkpoint_file: String,
}

impl DownloadTaskRecord {
    /// Creates a validated record.
    pub fn new(
        app_id: AppId,
        depot_id: DepotId,
        manifest_id: ManifestId,
        destination: &RelativePath,
        checkpoint_file: &str,
    ) -> Result<Self, TaskRegistryError> {
        if app_id.is_zero() || depot_id.is_zero() || manifest_id.is_zero() {
            return Err(TaskRegistryError::InvalidRecord("zero identity"));
        }
        validate_checkpoint_file(checkpoint_file)?;
        Ok(Self {
            app_id,
            depot_id,
            manifest_id,
            destination: destination.as_str().to_owned(),
            checkpoint_file: checkpoint_file.to_owned(),
        })
    }

    /// Resolves the checkpoint path this record refers to inside `directory`.
    pub fn checkpoint_path(&self, directory: &Path) -> PathBuf {
        directory.join(&self.checkpoint_file)
    }

    fn validate(&self) -> Result<(), TaskRegistryError> {
        if self.app_id.is_zero() || self.depot_id.is_zero() || self.manifest_id.is_zero() {
            return Err(TaskRegistryError::InvalidRecord("zero identity"));
        }
        RelativePath::new(self.destination.clone())
            .map_err(|_| TaskRegistryError::InvalidRecord("unsafe destination"))?;
        validate_checkpoint_file(&self.checkpoint_file)
    }

    fn key(&self) -> (ManifestId, &str) {
        (self.manifest_id, self.destination.as_str())
    }
}

fn validate_checkpoint_file(name: &str) -> Result<(), TaskRegistryError> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(TaskRegistryError::InvalidRecord("checkpoint name length"));
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(TaskRegistryError::InvalidRecord(
            "checkpoint name is not a bare file",
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(TaskRegistryError::InvalidRecord(
            "checkpoint name has control bytes",
        ));
    }
    Ok(())
}

/// What a registry load found, including entries it had to skip.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TaskRegistryLoad {
    pub records: Vec<DownloadTaskRecord>,
    /// Entries skipped because their checksum or fields were invalid, or because they exceeded a limit.
    pub discarded_records: u32,
    /// Trailing bytes of an uncommitted final write that were discarded.
    pub discarded_tail_bytes: u64,
}

/// Errors raised by the durable task registry.
#[derive(Debug)]
pub enum TaskRegistryError {
    Io(io::Error),
    InvalidLimits,
    InvalidRecord(&'static str),
    UnsupportedVersion { version: u16 },
    TooManyRecords { limit: u32 },
    RecordTooLarge { length: u64, limit: u64 },
    ArithmeticOverflow,
}

impl fmt::Display for TaskRegistryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "task registry I/O failed: {error}"),
            Self::InvalidLimits => formatter.write_str("task registry limits are invalid"),
            Self::InvalidRecord(reason) => write!(formatter, "invalid task record: {reason}"),
            Self::UnsupportedVersion { version } => {
                write!(formatter, "unsupported task registry version {version}")
            }
            Self::TooManyRecords { limit } => {
                write!(formatter, "task registry record limit {limit} reached")
            }
            Self::RecordTooLarge { length, limit } => write!(
                formatter,
                "task record of {length} bytes exceeds the {limit}-byte limit"
            ),
            Self::ArithmeticOverflow => formatter.write_str("task registry arithmetic overflowed"),
        }
    }
}

impl std::error::Error for TaskRegistryError {}

impl From<io::Error> for TaskRegistryError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A durable, bounded index of resumable download tasks.
#[derive(Debug)]
pub struct TaskRegistry {
    path: PathBuf,
    limits: TaskRegistryLimits,
    records: Vec<DownloadTaskRecord>,
}

impl TaskRegistry {
    /// Opens a registry file, creating an empty one when it does not exist.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<(Self, TaskRegistryLoad), TaskRegistryError> {
        Self::open_with_limits(path, TaskRegistryLimits::default())
    }

    /// Opens a registry file with explicit limits.
    pub fn open_with_limits<P: AsRef<Path>>(
        path: P,
        limits: TaskRegistryLimits,
    ) -> Result<(Self, TaskRegistryLoad), TaskRegistryError> {
        let limits = limits.validate()?;
        let path = path.as_ref().to_path_buf();
        reject_symlink_file(&path)?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let load = if path.exists() {
            read_registry(&path, limits)?
        } else {
            TaskRegistryLoad::default()
        };
        Ok((
            Self {
                path,
                limits,
                records: load.records.clone(),
            },
            load,
        ))
    }

    /// Returns the registry file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the records in stable order.
    pub fn records(&self) -> &[DownloadTaskRecord] {
        &self.records
    }

    /// Inserts or replaces one record and persists the registry.
    ///
    /// Returns whether the registry changed.
    pub fn register(&mut self, record: DownloadTaskRecord) -> Result<bool, TaskRegistryError> {
        record.validate()?;
        let mut next = self.records.clone();
        match next
            .iter_mut()
            .find(|existing| existing.key() == record.key())
        {
            Some(existing) => {
                if *existing == record {
                    return Ok(false);
                }
                *existing = record;
            }
            None => {
                let count = u32::try_from(next.len())
                    .map_err(|_| TaskRegistryError::ArithmeticOverflow)?
                    .checked_add(1)
                    .ok_or(TaskRegistryError::ArithmeticOverflow)?;
                if count > self.limits.max_records {
                    return Err(TaskRegistryError::TooManyRecords {
                        limit: self.limits.max_records,
                    });
                }
                next.push(record);
            }
        }
        next.sort();
        write_registry(&self.path, &next, self.limits)?;
        self.records = next;
        Ok(true)
    }

    /// Removes one record by identity and persists the registry.
    pub fn remove(
        &mut self,
        manifest_id: ManifestId,
        destination: &str,
    ) -> Result<bool, TaskRegistryError> {
        let mut next = self.records.clone();
        let before = next.len();
        next.retain(|record| record.key() != (manifest_id, destination));
        if next.len() == before {
            return Ok(false);
        }
        write_registry(&self.path, &next, self.limits)?;
        self.records = next;
        Ok(true)
    }

    /// Drops every record whose checkpoint journal is missing from `directory`.
    ///
    /// This is the restart-reconciliation step: a journal is removed when a task completes or is
    /// cleaned up, so a record without a journal describes work that no longer exists.
    pub fn prune_missing_journals(
        &mut self,
        directory: &Path,
    ) -> Result<Vec<DownloadTaskRecord>, TaskRegistryError> {
        let mut next = self.records.clone();
        let mut pruned = Vec::new();
        next.retain(|record| {
            if record.checkpoint_path(directory).is_file() {
                true
            } else {
                pruned.push(record.clone());
                false
            }
        });
        if pruned.is_empty() {
            return Ok(pruned);
        }
        write_registry(&self.path, &next, self.limits)?;
        self.records = next;
        Ok(pruned)
    }
}

fn reject_symlink_file(path: &Path) -> Result<(), TaskRegistryError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_file() => {
            Err(TaskRegistryError::InvalidRecord(
                "registry path is not a file",
            ))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(TaskRegistryError::Io(error)),
    }
}

fn read_registry(
    path: &Path,
    limits: TaskRegistryLimits,
) -> Result<TaskRegistryLoad, TaskRegistryError> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut bytes = Vec::new();
    bytes
        .try_reserve(usize::try_from(length).unwrap_or(0))
        .map_err(|_| TaskRegistryError::ArithmeticOverflow)?;
    file.read_to_end(&mut bytes)?;

    if bytes.len() < 8 {
        // A header that never landed is an uncommitted write, not evidence of a corrupt registry.
        return Ok(TaskRegistryLoad {
            records: Vec::new(),
            discarded_records: 0,
            discarded_tail_bytes: u64::try_from(bytes.len()).unwrap_or(0),
        });
    }
    if bytes[..4] != REGISTRY_MAGIC {
        return Err(TaskRegistryError::InvalidRecord("registry magic"));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != REGISTRY_VERSION {
        return Err(TaskRegistryError::UnsupportedVersion { version });
    }

    let mut load = TaskRegistryLoad::default();
    let mut cursor = 8_usize;
    loop {
        // The tail is reported from the last complete record boundary, so the count describes every
        // uncommitted trailing byte rather than just the bytes after the length prefix.
        let record_start = cursor;
        let remaining = bytes.len() - cursor;
        if remaining == 0 {
            return Ok(load);
        }
        if u64::try_from(remaining).unwrap_or(u64::MAX) < RECORD_HEADER_BYTES {
            load.discarded_tail_bytes =
                u64::try_from(bytes.len() - record_start).unwrap_or(u64::MAX);
            return Ok(load);
        }
        let body_length = u64::from(u32::from_le_bytes(
            bytes[cursor..cursor + 4].try_into().unwrap_or([0; 4]),
        ));
        cursor += 4;
        if body_length > limits.max_record_bytes {
            return Err(TaskRegistryError::RecordTooLarge {
                length: body_length,
                limit: limits.max_record_bytes,
            });
        }
        let framed = body_length
            .checked_add(RECORD_CHECKSUM_BYTES)
            .ok_or(TaskRegistryError::ArithmeticOverflow)?;
        let available = u64::try_from(bytes.len() - cursor).unwrap_or(u64::MAX);
        if available < framed {
            load.discarded_tail_bytes =
                u64::try_from(bytes.len() - record_start).unwrap_or(u64::MAX);
            return Ok(load);
        }
        let body_end = cursor + usize::try_from(body_length).unwrap_or(0);
        let body = &bytes[cursor..body_end];
        let stored = u32::from_le_bytes(bytes[body_end..body_end + 4].try_into().unwrap_or([0; 4]));
        cursor = body_end + 4;

        if checksum(body) != stored {
            // The registry is a rebuildable index, so a damaged entry is skipped and counted rather
            // than failing the whole index. The journal still decides what is truly resumable.
            load.discarded_records = load.discarded_records.saturating_add(1);
            continue;
        }
        match decode_record(body) {
            Ok(record) => {
                let count = u32::try_from(load.records.len())
                    .unwrap_or(u32::MAX)
                    .saturating_add(1);
                if count > limits.max_records {
                    load.discarded_records = load.discarded_records.saturating_add(1);
                    continue;
                }
                load.records.push(record);
            }
            Err(_) => {
                load.discarded_records = load.discarded_records.saturating_add(1);
            }
        }
    }
}

fn write_registry(
    path: &Path,
    records: &[DownloadTaskRecord],
    limits: TaskRegistryLimits,
) -> Result<(), TaskRegistryError> {
    if u32::try_from(records.len()).unwrap_or(u32::MAX) > limits.max_records {
        return Err(TaskRegistryError::TooManyRecords {
            limit: limits.max_records,
        });
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&REGISTRY_MAGIC);
    bytes.extend_from_slice(&REGISTRY_VERSION.to_le_bytes());
    bytes.extend_from_slice(&0_u16.to_le_bytes());
    for record in records {
        let body = encode_record(record)?;
        let length =
            u64::try_from(body.len()).map_err(|_| TaskRegistryError::ArithmeticOverflow)?;
        if length > limits.max_record_bytes {
            return Err(TaskRegistryError::RecordTooLarge {
                length,
                limit: limits.max_record_bytes,
            });
        }
        bytes.extend_from_slice(
            &u32::try_from(body.len())
                .map_err(|_| TaskRegistryError::ArithmeticOverflow)?
                .to_le_bytes(),
        );
        bytes.extend_from_slice(&body);
        bytes.extend_from_slice(&checksum(&body).to_le_bytes());
    }
    write_atomic(path, &bytes)
}

/// Writes through a private temporary file in the same directory and atomically replaces `path`.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), TaskRegistryError> {
    reject_symlink_file(path)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or(TaskRegistryError::InvalidRecord("registry file name"))?;
    let (mut file, temporary) = create_temporary(parent, name)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    let destination_exists = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_file() => {
            return Err(TaskRegistryError::InvalidRecord(
                "registry path is not a file",
            ));
        }
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(TaskRegistryError::Io(error)),
    };
    replace_file(temporary.path(), path, destination_exists)?;
    sync_parent_directory(parent)?;
    Ok(())
}

struct TemporaryFile {
    path: PathBuf,
}

impl TemporaryFile {
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
    }
}

fn create_temporary(parent: &Path, name: &str) -> Result<(File, TemporaryFile), TaskRegistryError> {
    for _ in 0..TEMP_CREATE_ATTEMPTS {
        let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, TemporaryFile { path })),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(TaskRegistryError::Io(error)),
        }
    }
    Err(TaskRegistryError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique registry temporary file",
    )))
}

#[cfg(not(windows))]
fn replace_file(
    source: &Path,
    destination: &Path,
    _destination_exists: bool,
) -> Result<(), TaskRegistryError> {
    fs::rename(source, destination)?;
    Ok(())
}

#[cfg(windows)]
fn replace_file(
    source: &Path,
    destination: &Path,
    destination_exists: bool,
) -> Result<(), TaskRegistryError> {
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
        // Windows' ordinary rename does not replace an existing target. ReplaceFileW does so without
        // creating a delete-before-move window.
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
        unsafe {
            MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        }
    };
    if moved == 0 {
        return Err(TaskRegistryError::Io(io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(unix)]
fn sync_parent_directory(path: &Path) -> Result<(), TaskRegistryError> {
    File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn sync_parent_directory(_path: &Path) -> Result<(), TaskRegistryError> {
    // MoveFileExW uses WRITE_THROUGH when creating a target. ReplaceFileW is the supported atomic
    // replacement primitive; Windows directory handles require separate access flags and cannot be
    // opened as ordinary files.
    Ok(())
}

fn encode_record(record: &DownloadTaskRecord) -> Result<Vec<u8>, TaskRegistryError> {
    let destination = record.destination.as_bytes();
    let checkpoint = record.checkpoint_file.as_bytes();
    let destination_length = u16::try_from(destination.len())
        .map_err(|_| TaskRegistryError::InvalidRecord("destination length"))?;
    let checkpoint_length = u16::try_from(checkpoint.len())
        .map_err(|_| TaskRegistryError::InvalidRecord("checkpoint name length"))?;
    let mut body = Vec::with_capacity(32 + destination.len() + checkpoint.len());
    body.extend_from_slice(&record.app_id.get().to_le_bytes());
    body.extend_from_slice(&record.depot_id.get().to_le_bytes());
    body.extend_from_slice(&record.manifest_id.get().to_le_bytes());
    body.extend_from_slice(&destination_length.to_le_bytes());
    body.extend_from_slice(&checkpoint_length.to_le_bytes());
    body.extend_from_slice(destination);
    body.extend_from_slice(checkpoint);
    Ok(body)
}

fn decode_record(body: &[u8]) -> Result<DownloadTaskRecord, TaskRegistryError> {
    if body.len() < 30 {
        return Err(TaskRegistryError::InvalidRecord("record is too short"));
    }
    let app_id = AppId::new(u64::from_le_bytes(body[0..8].try_into().unwrap_or([0; 8])));
    let depot_id = DepotId::new(u64::from_le_bytes(body[8..16].try_into().unwrap_or([0; 8])));
    let manifest_id = ManifestId::new(u64::from_le_bytes(
        body[16..24].try_into().unwrap_or([0; 8]),
    ));
    let destination_length = usize::from(u16::from_le_bytes(
        body[24..26].try_into().unwrap_or([0; 2]),
    ));
    let checkpoint_length = usize::from(u16::from_le_bytes(
        body[26..28].try_into().unwrap_or([0; 2]),
    ));
    if body.len() != 28 + destination_length + checkpoint_length {
        return Err(TaskRegistryError::InvalidRecord("record length mismatch"));
    }
    let destination = std::str::from_utf8(&body[28..28 + destination_length])
        .map_err(|_| TaskRegistryError::InvalidRecord("destination is not UTF-8"))?;
    let checkpoint_file = std::str::from_utf8(&body[28 + destination_length..])
        .map_err(|_| TaskRegistryError::InvalidRecord("checkpoint name is not UTF-8"))?;
    let record = DownloadTaskRecord {
        app_id,
        depot_id,
        manifest_id,
        destination: destination.to_owned(),
        checkpoint_file: checkpoint_file.to_owned(),
    };
    record.validate()?;
    Ok(record)
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut value = 0x811c_9dc5_u32;
    for byte in bytes {
        value ^= u32::from(*byte);
        value = value.wrapping_mul(0x0100_0193);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ROOT: AtomicUsize = AtomicUsize::new(0);

    fn root() -> PathBuf {
        let suffix = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("sc-registry-test-{}-{suffix}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn record(manifest_id: u64, destination: &str, checkpoint: &str) -> DownloadTaskRecord {
        DownloadTaskRecord::new(
            AppId::new(10),
            DepotId::new(20),
            ManifestId::new(manifest_id),
            &RelativePath::new(destination).unwrap(),
            checkpoint,
        )
        .unwrap()
    }

    #[test]
    fn registry_round_trips_registers_and_removes_records() {
        let root = root();
        let path = root.join("tasks.registry");
        let (mut registry, load) = TaskRegistry::open(&path).unwrap();
        assert!(load.records.is_empty());
        assert_eq!(load.discarded_records, 0);

        let first = record(30, "output", "a.journal");
        let second = record(31, "other", "b.journal");
        assert!(registry.register(first.clone()).unwrap());
        assert!(registry.register(second.clone()).unwrap());
        // Re-registering an identical record is not a change.
        assert!(!registry.register(first.clone()).unwrap());

        let (reopened, load) = TaskRegistry::open(&path).unwrap();
        assert_eq!(load.discarded_records, 0);
        assert_eq!(load.discarded_tail_bytes, 0);
        assert_eq!(reopened.records(), &[first.clone(), second]);
        assert_eq!(
            reopened.records()[0].checkpoint_path(&root),
            root.join("a.journal")
        );

        let (mut registry, _) = TaskRegistry::open(&path).unwrap();
        assert!(registry.remove(ManifestId::new(30), "output").unwrap());
        assert!(!registry.remove(ManifestId::new(30), "output").unwrap());
        let (reopened, _) = TaskRegistry::open(&path).unwrap();
        assert_eq!(reopened.records().len(), 1);
        assert_eq!(reopened.records()[0].manifest_id, ManifestId::new(31));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn repeated_registry_updates_replace_the_target_without_reusing_a_temp_file() {
        let root = root();
        let path = root.join("tasks.registry");
        let conventional_temporary = root.join(".tasks.registry.tmp");
        fs::create_dir(&conventional_temporary).unwrap();
        fs::write(conventional_temporary.join("unrelated"), b"keep").unwrap();

        let (mut registry, _) = TaskRegistry::open(&path).unwrap();
        for sequence in 0..8 {
            let checkpoint = format!("checkpoint-{sequence}.journal");
            assert!(registry
                .register(record(30, "output", &checkpoint))
                .unwrap());
            let (reopened, load) = TaskRegistry::open(&path).unwrap();
            assert_eq!(load.discarded_records, 0);
            assert_eq!(load.discarded_tail_bytes, 0);
            assert_eq!(reopened.records(), registry.records());
            assert_eq!(reopened.records()[0].checkpoint_file, checkpoint);
        }

        assert_eq!(
            fs::read(conventional_temporary.join("unrelated")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read_dir(&conventional_temporary).unwrap().count(), 1);
        let mut remaining: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        remaining.sort();
        assert_eq!(remaining, vec![".tasks.registry.tmp", "tasks.registry"]);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn registry_replaces_an_existing_file_on_windows() {
        let root = root();
        let path = root.join("tasks.registry");
        let (mut registry, _) = TaskRegistry::open(&path).unwrap();
        registry
            .register(record(30, "output", "first.journal"))
            .unwrap();
        registry
            .register(record(30, "output", "replacement.journal"))
            .unwrap();

        let (reopened, _) = TaskRegistry::open(&path).unwrap();
        assert_eq!(reopened.records()[0].checkpoint_file, "replacement.journal");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn registry_rejects_unsafe_records() {
        assert!(matches!(
            DownloadTaskRecord::new(
                AppId::new(0),
                DepotId::new(20),
                ManifestId::new(30),
                &RelativePath::new("output").unwrap(),
                "a.journal",
            ),
            Err(TaskRegistryError::InvalidRecord(_))
        ));
        for checkpoint in ["", "..", "a/b.journal", "a\\b.journal"] {
            assert!(
                matches!(
                    DownloadTaskRecord::new(
                        AppId::new(10),
                        DepotId::new(20),
                        ManifestId::new(30),
                        &RelativePath::new("output").unwrap(),
                        checkpoint,
                    ),
                    Err(TaskRegistryError::InvalidRecord(_))
                ),
                "checkpoint {checkpoint:?} must be rejected"
            );
        }
    }

    #[test]
    fn registry_discards_a_torn_tail_and_skips_a_damaged_entry() {
        let root = root();
        let path = root.join("tasks.registry");
        let (mut registry, _) = TaskRegistry::open(&path).unwrap();
        registry
            .register(record(30, "output", "a.journal"))
            .unwrap();
        registry.register(record(31, "other", "b.journal")).unwrap();
        let complete = fs::read(&path).unwrap();

        // A partially written rewrite leaves a torn tail, which is discarded with the committed
        // prefix preserved.
        let mut torn = complete.clone();
        torn.extend_from_slice(&[0x20, 0x00, 0x00, 0x00, 0xAA]);
        fs::write(&path, &torn).unwrap();
        let (registry, load) = TaskRegistry::open(&path).unwrap();
        assert_eq!(registry.records().len(), 2);
        assert_eq!(load.discarded_tail_bytes, 5);
        assert_eq!(load.discarded_records, 0);

        // A complete entry whose checksum no longer matches is skipped and counted; later entries
        // are still readable.
        let first_body = 28 + "output".len() + "a.journal".len();
        let first_end = 8 + 4 + first_body + 4;
        let mut damaged = fs::read(&path).unwrap();
        damaged[first_end - 1] ^= 0xFF;
        fs::write(&path, &damaged).unwrap();
        let (registry, load) = TaskRegistry::open(&path).unwrap();
        assert_eq!(load.discarded_records, 1);
        assert_eq!(registry.records().len(), 1);
        assert_eq!(registry.records()[0].manifest_id, ManifestId::new(31));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn registry_prunes_records_whose_journal_is_gone() {
        let root = root();
        let path = root.join("tasks.registry");
        let (mut registry, _) = TaskRegistry::open(&path).unwrap();
        registry
            .register(record(30, "output", "a.journal"))
            .unwrap();
        registry.register(record(31, "other", "b.journal")).unwrap();
        fs::write(root.join("b.journal"), b"journal").unwrap();

        let pruned = registry.prune_missing_journals(&root).unwrap();
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].manifest_id, ManifestId::new(30));
        assert_eq!(registry.records().len(), 1);
        assert_eq!(registry.records()[0].manifest_id, ManifestId::new(31));

        // Pruning again finds nothing to remove and leaves the file untouched.
        let before = fs::read(&path).unwrap();
        assert!(registry.prune_missing_journals(&root).unwrap().is_empty());
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn registry_enforces_its_record_limit() {
        let root = root();
        let path = root.join("tasks.registry");
        let limits = TaskRegistryLimits {
            max_records: 1,
            ..TaskRegistryLimits::default()
        };
        let (mut registry, _) = TaskRegistry::open_with_limits(&path, limits).unwrap();
        registry
            .register(record(30, "output", "a.journal"))
            .unwrap();
        assert!(matches!(
            registry.register(record(31, "other", "b.journal")),
            Err(TaskRegistryError::TooManyRecords { limit: 1 })
        ));
        assert_eq!(registry.records().len(), 1);
        let _ = fs::remove_dir_all(root);
    }
}
