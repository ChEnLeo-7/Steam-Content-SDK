//! Stable, platform-neutral data types shared by the Steam Content SDK.
//!
//! The types in this crate deliberately contain no filesystem, networking, async runtime, or
//! platform bindings.  Paths use UTF-8 and forward slashes; byte counters and identities use
//! fixed-width integers so their meaning does not depend on the host process.

use std::fmt;
use std::ops::Deref;

/// An application identity.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AppId(u64);

/// A depot identity.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DepotId(u64);

/// A Steam package identity used for account entitlement checks.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PackageId(u64);

/// A manifest identity.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ManifestId(u64);

/// A Workshop item identity.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WorkshopId(u64);

macro_rules! numeric_id_impl {
    ($type:ty) => {
        impl $type {
            /// Creates an identity from its wire value.
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            /// Returns the fixed-width wire value.
            pub const fn get(self) -> u64 {
                self.0
            }

            /// Returns whether this value is the reserved zero identity.
            pub const fn is_zero(self) -> bool {
                self.0 == 0
            }
        }

        impl From<u64> for $type {
            fn from(value: u64) -> Self {
                Self::new(value)
            }
        }

        impl From<$type> for u64 {
            fn from(value: $type) -> Self {
                value.get()
            }
        }

        impl fmt::Display for $type {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }
    };
}

numeric_id_impl!(AppId);
numeric_id_impl!(DepotId);
numeric_id_impl!(PackageId);
numeric_id_impl!(ManifestId);
numeric_id_impl!(WorkshopId);

/// The content-addressing identity of a depot chunk.
///
/// Chunk IDs are kept as their 20-byte wire representation rather than being converted to a
/// host integer.  This preserves leading zeroes and gives every architecture the same value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChunkId([u8; 20]);

impl ChunkId {
    /// The size of a chunk identity on the wire.
    pub const LEN: usize = 20;

    /// Creates an identity from its wire bytes.
    pub const fn from_bytes(bytes: [u8; Self::LEN]) -> Self {
        Self(bytes)
    }

    /// Returns the identity's wire bytes.
    pub const fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }

    /// Returns the identity's bytes by value.
    pub const fn into_bytes(self) -> [u8; Self::LEN] {
        self.0
    }

    /// Returns the all-zero identity.
    pub const fn zero() -> Self {
        Self([0; Self::LEN])
    }

    /// Returns whether every identity byte is zero.
    pub fn is_zero(self) -> bool {
        self.0 == [0; Self::LEN]
    }
}

impl Default for ChunkId {
    fn default() -> Self {
        Self::zero()
    }
}

impl From<[u8; ChunkId::LEN]> for ChunkId {
    fn from(bytes: [u8; ChunkId::LEN]) -> Self {
        Self::from_bytes(bytes)
    }
}

impl fmt::Display for ChunkId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// Owned, validated UTF-8 text that has no platform-specific encoding semantics.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Utf8Text(String);

impl Utf8Text {
    /// Creates UTF-8 text from a Rust string slice.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Decodes a byte slice as strict UTF-8.
    pub fn from_bytes(value: &[u8]) -> Result<Self, std::str::Utf8Error> {
        Ok(Self::new(std::str::from_utf8(value)?))
    }

    /// Borrows the UTF-8 text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the owned string.
    pub fn into_string(self) -> String {
        self.0
    }
}

impl Deref for Utf8Text {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl AsRef<str> for Utf8Text {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl From<String> for Utf8Text {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for Utf8Text {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl fmt::Display for Utf8Text {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// A normalized, relative content path using only `/` as a separator.
///
/// The depot crate performs the full security policy for external filenames.  This value type
/// additionally rejects the path forms that would make its representation ambiguous when it is
/// constructed by another caller.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RelativePath(String);

/// Basic validation failures for [`RelativePath`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelativePathError {
    Empty,
    Absolute,
    Traversal,
    EmptySegment,
    InvalidCharacter,
    DeviceName,
    DrivePrefix,
}

impl fmt::Display for RelativePathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Empty => "path is empty",
            Self::Absolute => "path is absolute",
            Self::Traversal => "path contains traversal",
            Self::EmptySegment => "path contains an empty segment",
            Self::InvalidCharacter => "path contains an invalid character",
            Self::DeviceName => "path contains a device name",
            Self::DrivePrefix => "path contains a drive prefix",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for RelativePathError {}

impl RelativePath {
    /// Constructs a normalized relative path.
    pub fn new(value: impl AsRef<str>) -> Result<Self, RelativePathError> {
        let value = value.as_ref();
        if value.is_empty() {
            return Err(RelativePathError::Empty);
        }
        if value.contains(':') {
            return Err(RelativePathError::DrivePrefix);
        }
        if value.starts_with('/') || value.starts_with('\\') {
            return Err(RelativePathError::Absolute);
        }
        if value.as_bytes().get(1) == Some(&b':') {
            return Err(RelativePathError::DrivePrefix);
        }

        let mut normalized = String::with_capacity(value.len());
        let value = value.replace('\\', "/");
        for (index, segment) in value.split('/').enumerate() {
            if segment.is_empty() {
                return Err(RelativePathError::EmptySegment);
            }
            if segment == "." || segment == ".." {
                return Err(RelativePathError::Traversal);
            }
            if segment.chars().any(|character| {
                character == '\0'
                    || character.is_control()
                    || matches!(character, '"' | '*' | ':' | '<' | '>' | '?' | '|')
            }) {
                return Err(RelativePathError::InvalidCharacter);
            }
            if segment.ends_with([' ', '.']) {
                return Err(RelativePathError::InvalidCharacter);
            }
            if is_device_name(segment) {
                return Err(RelativePathError::DeviceName);
            }
            if index != 0 {
                normalized.push('/');
            }
            normalized.push_str(segment);
        }
        Ok(Self(normalized))
    }

    /// Borrows the normalized path.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for RelativePath {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for RelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

fn is_device_name(segment: &str) -> bool {
    let trimmed = segment.trim_end_matches([' ', '.']);
    let base = trimmed
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches([' ', '.']);
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// A task identity allocated by the runtime.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TaskId(u64);

numeric_id_impl!(TaskId);

/// Whether repeating a failed fetch can change its outcome.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RetryDisposition {
    /// A bounded retry may clear the failure.
    Retry,
    /// Repeating the same operation cannot change the observed answer.
    Permanent,
    /// The caller requested cancellation; it must never be retried.
    Cancelled,
}

/// Stable error families exposed to callers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ErrorCode {
    AuthenticationRequired,
    GuardCodeRequired,
    DeviceConfirmationRequired,
    SessionExpired,
    LicenseMissing,
    WorkshopNotFound,
    WorkshopAccessDenied,
    DepotNotFound,
    DepotAccessDenied,
    ManifestUnavailable,
    CdnUnavailable,
    NetworkTimeout,
    NetworkChanged,
    ProxyFailure,
    StorageFull,
    StorageUnavailable,
    CheckpointInvalid,
    ContentCorrupted,
    UnsupportedCompression,
    Cancelled,
    InvalidInput,
    LimitExceeded,
    InternalError,
    /// A source refused this request in a way that repeats: no candidate served it and none will.
    ///
    /// Appended, never renumbered, and deliberately distinct from [`Self::CdnUnavailable`]: one is "try
    /// again", the other is "this will not work until something about the content or the account changes".
    CdnRefused,
    /// An admitted operation reached no observable progress before its outer policy deadline.
    NoProgress,
    /// A cooperative pause/cancel request was accepted but the provider did not settle before its grace ended.
    AbortTimeout,
    /// The authenticated session generation that admitted the operation no longer exists.
    SessionGenerationLost,
    /// The authenticated control plane could not obtain a usable live content-server directory.
    ContentDirectoryUnavailable,
    /// Every bounded CDN candidate/window failed while transporting the manifest.
    ManifestTransportUnavailable,
}

impl ErrorCode {
    /// Returns the stable snake-case-free identifier used in diagnostics and bindings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthenticationRequired => "authentication_required",
            Self::GuardCodeRequired => "guard_code_required",
            Self::DeviceConfirmationRequired => "device_confirmation_required",
            Self::SessionExpired => "session_expired",
            Self::LicenseMissing => "license_missing",
            Self::WorkshopNotFound => "workshop_not_found",
            Self::WorkshopAccessDenied => "workshop_access_denied",
            Self::DepotNotFound => "depot_not_found",
            Self::DepotAccessDenied => "depot_access_denied",
            Self::ManifestUnavailable => "manifest_unavailable",
            Self::CdnUnavailable => "cdn_unavailable",
            Self::NetworkTimeout => "network_timeout",
            Self::NetworkChanged => "network_changed",
            Self::ProxyFailure => "proxy_failure",
            Self::StorageFull => "storage_full",
            Self::StorageUnavailable => "storage_unavailable",
            Self::CheckpointInvalid => "checkpoint_invalid",
            Self::ContentCorrupted => "content_corrupted",
            Self::UnsupportedCompression => "unsupported_compression",
            Self::Cancelled => "cancelled",
            Self::InvalidInput => "invalid_input",
            Self::LimitExceeded => "limit_exceeded",
            Self::InternalError => "internal_error",
            Self::CdnRefused => "cdn_refused",
            Self::NoProgress => "no_progress",
            Self::AbortTimeout => "abort_timeout",
            Self::SessionGenerationLost => "session_generation_lost",
            Self::ContentDirectoryUnavailable => "content_directory_unavailable",
            Self::ManifestTransportUnavailable => "manifest_transport_unavailable",
        }
    }

    /// Returns the default retry behavior for this error family.
    pub const fn default_retry_advice(self) -> RetryAdvice {
        match self {
            Self::CdnUnavailable
            | Self::ContentDirectoryUnavailable
            | Self::ManifestTransportUnavailable
            | Self::NetworkTimeout
            | Self::NetworkChanged
            | Self::ProxyFailure => RetryAdvice::AfterDelay { delay_ms: 1_000 },
            Self::AuthenticationRequired
            | Self::GuardCodeRequired
            | Self::DeviceConfirmationRequired
            | Self::SessionExpired => RetryAdvice::AfterUserAction,
            Self::StorageFull
            | Self::StorageUnavailable
            | Self::CheckpointInvalid
            | Self::ContentCorrupted
            | Self::UnsupportedCompression
            | Self::Cancelled
            | Self::InvalidInput
            | Self::LimitExceeded
            | Self::InternalError
            | Self::LicenseMissing
            | Self::WorkshopNotFound
            | Self::WorkshopAccessDenied
            | Self::DepotNotFound
            | Self::DepotAccessDenied
            | Self::ManifestUnavailable
            // A refusal that repeats is not retried on a timer: the host is told, and whether anything can
            // change the answer is the host's decision.
            | Self::CdnRefused
            | Self::NoProgress
            | Self::AbortTimeout
            | Self::SessionGenerationLost => RetryAdvice::Never,
        }
    }

    /// Returns the retry policy for this error family.
    pub const fn retry_advice(self) -> RetryAdvice {
        self.default_retry_advice()
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Advice a caller can use without parsing an error string.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RetryAdvice {
    Never,
    Immediately,
    AfterDelay { delay_ms: u64 },
    AfterUserAction,
}

impl RetryAdvice {
    /// Returns whether retrying without a user action is appropriate.
    pub const fn is_automatic(self) -> bool {
        matches!(self, Self::Immediately | Self::AfterDelay { .. })
    }
}

/// A public SDK error with stable classification and sanitized context.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SdkError {
    pub code: ErrorCode,
    pub summary: Utf8Text,
    pub retry: RetryAdvice,
    pub context: Option<Utf8Text>,
}

impl SdkError {
    /// Creates an error using the error code's default retry policy.
    pub fn new(code: ErrorCode, summary: impl Into<Utf8Text>) -> Self {
        Self {
            code,
            summary: summary.into(),
            retry: code.default_retry_advice(),
            context: None,
        }
    }

    /// Replaces the retry policy.
    pub const fn with_retry(mut self, retry: RetryAdvice) -> Self {
        self.retry = retry;
        self
    }

    /// Adds already-sanitized diagnostic context.
    pub fn with_context(mut self, context: impl Into<Utf8Text>) -> Self {
        self.context = Some(context.into());
        self
    }

    /// Returns the recommended retry policy.
    pub const fn retry_advice(&self) -> RetryAdvice {
        self.retry
    }

    /// Returns whether an automatic retry is recommended.
    pub const fn is_retryable(&self) -> bool {
        self.retry.is_automatic()
    }
}

impl fmt::Display for SdkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.summary)
    }
}

impl std::error::Error for SdkError {}

/// The broad phase of a task.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TaskState {
    Queued,
    Resolving,
    Authenticating,
    Downloading,
    Paused,
    Verifying,
    Committing,
    Completed,
    Failed,
    Cancelled,
}

/// Explicit byte accounting for a task.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TaskProgress {
    pub network_bytes: u64,
    pub decoded_bytes: u64,
    pub written_bytes: u64,
    pub committed_bytes: u64,
    pub cache_bytes: u64,
    pub duplicate_bytes: u64,
    pub total_decoded_bytes: Option<u64>,
}

impl TaskProgress {
    /// Creates empty progress with an optional decoded-byte total.
    pub const fn new(total_decoded_bytes: Option<u64>) -> Self {
        Self {
            network_bytes: 0,
            decoded_bytes: 0,
            written_bytes: 0,
            committed_bytes: 0,
            cache_bytes: 0,
            duplicate_bytes: 0,
            total_decoded_bytes,
        }
    }

    /// Returns the decoded fraction as integer numerator and denominator.
    pub const fn decoded_fraction(self) -> Option<(u64, u64)> {
        match self.total_decoded_bytes {
            Some(total) if total != 0 => Some((
                if self.decoded_bytes < total {
                    self.decoded_bytes
                } else {
                    total
                },
                total,
            )),
            _ => None,
        }
    }
}

/// Typed events emitted by a task-oriented runtime.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TaskEvent {
    TaskCreated {
        task_id: TaskId,
    },
    PhaseChanged {
        state: TaskState,
    },
    AuthenticationRequired,
    ManifestResolved {
        manifest_id: ManifestId,
    },
    ChunkProgress {
        chunk_id: ChunkId,
        progress: TaskProgress,
    },
    /// Live HTTP response-body progress. It never advances durable or decoded progress.
    NetworkProgress {
        network_bytes: u64,
    },
    ThroughputUpdated {
        network_bytes_per_second: u64,
    },
    RetryScheduled {
        attempt: u32,
        delay_ms: u64,
    },
    CheckpointCommitted {
        committed_bytes: u64,
    },
    /// An uncommitted, partially written trailing checkpoint record was discarded at open time.
    CheckpointRecovered {
        discarded_tail_bytes: u64,
    },
    /// One redacted preparation milestone measured from the provider run's monotonic origin.
    PreparationTiming {
        stage: u32,
        elapsed_micros: u64,
    },
    Paused,
    Resumed,
    Completed,
    Failed {
        error: SdkError,
    },
    Cancelled,
}

/// The compression recorded for a manifest chunk.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChunkCompression {
    Stored,
    Vzstd,
    Vzip,
    ZipStored,
}

impl ChunkCompression {
    /// Returns the compact SCMF wire tag.
    pub const fn wire_tag(self) -> u8 {
        match self {
            Self::Stored => 0,
            Self::Vzstd => 1,
            Self::Vzip => 2,
            Self::ZipStored => 3,
        }
    }

    /// Decodes a compact SCMF wire tag.
    pub const fn from_wire_tag(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Stored),
            1 => Some(Self::Vzstd),
            2 => Some(Self::Vzip),
            3 => Some(Self::ZipStored),
            _ => None,
        }
    }
}

/// A chunk entry in a depot file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestChunk {
    pub id: ChunkId,
    pub offset: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub checksum: u32,
    pub compression: ChunkCompression,
}

/// A file entry in a depot manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestFile {
    pub path: RelativePath,
    pub size: u64,
    pub flags: u32,
    pub chunks: Vec<ManifestChunk>,
}

/// The depot-file flag a manifest sets on an entry that describes a directory rather than content.
///
/// Steam's own `EDepotFileFlag` numbers it 64, and a real manifest states one entry per directory as well as
/// one per file. Such an entry carries no chunks and no size, so it contributes nothing to a download - but it
/// must not be *published* as a file either, because the path it names is a directory the run's own files
/// already created.
pub const DEPOT_FILE_FLAG_DIRECTORY: u32 = 64;

impl ManifestFile {
    /// Returns whether this entry describes a directory rather than content.
    pub const fn is_directory(&self) -> bool {
        self.flags & DEPOT_FILE_FLAG_DIRECTORY != 0
    }
}

/// A parsed, versioned depot manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DepotManifest {
    pub app_id: AppId,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
    pub files: Vec<ManifestFile>,
}

impl DepotManifest {
    /// Creates a manifest model.
    pub fn new(
        app_id: AppId,
        depot_id: DepotId,
        manifest_id: ManifestId,
        files: Vec<ManifestFile>,
    ) -> Self {
        Self {
            app_id,
            depot_id,
            manifest_id,
            files,
        }
    }
}

/// Compatibility alias for callers that use the shorter model name.
pub type Manifest = DepotManifest;

/// Compatibility alias for callers that call the compression field a format.
pub type CompressionFormat = ChunkCompression;

/// Names used by the download-oriented API for the task model.
pub type DownloadTaskState = TaskState;
/// Names used by the download-oriented API for the event model.
pub type DownloadEvent = TaskEvent;
/// Names used by the download-oriented API for the progress model.
pub type DownloadProgress = TaskProgress;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_chunk_hex_are_stable() {
        assert_eq!(AppId::new(42).get(), 42);
        assert_eq!(ChunkId::from_bytes([0xab; 20]).to_string(), "ab".repeat(20));
    }

    #[test]
    fn relative_paths_are_host_independent() {
        assert_eq!(
            RelativePath::new(r"folder\file.txt").unwrap().as_str(),
            "folder/file.txt"
        );
        assert_eq!(
            RelativePath::new("../file"),
            Err(RelativePathError::Traversal)
        );
        assert_eq!(
            RelativePath::new("CON.txt"),
            Err(RelativePathError::DeviceName)
        );
        for character in ['"', '*', ':', '<', '>', '?', '|'] {
            let expected = if character == ':' {
                RelativePathError::DrivePrefix
            } else {
                RelativePathError::InvalidCharacter
            };
            assert_eq!(
                RelativePath::new(format!("name{character}value")),
                Err(expected)
            );
        }
        for device in ["COM1", "COM¹", "LPT2", "LPT²"] {
            assert_eq!(
                RelativePath::new(device),
                Err(RelativePathError::DeviceName)
            );
        }
    }

    #[test]
    fn error_has_retry_advice() {
        let error = SdkError::new(ErrorCode::NetworkTimeout, "timed out");
        assert!(error.retry.is_automatic());
        assert_eq!(error.code.as_str(), "network_timeout");
    }

    // Bounded, dependency-free property test over untrusted path input. Steam filenames arrive from
    // a Manifest, so the contract is "never panic, and anything accepted is already normalized and
    // stays normalized".

    struct PathRng(u64);

    impl PathRng {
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
    fn arbitrary_path_input_never_panics_and_stays_normalized() {
        const POOL: [char; 24] = [
            'a', 'b', 'Z', '0', '9', '/', '\\', ':', '.', ' ', '-', '_', 'é', '中', '\u{0}',
            '\u{1}', '\u{7f}', '*', '?', '"', '<', '>', '|', '\t',
        ];
        const PREFIXES: [&str; 8] = ["", "/", "//", "C:", "C:\\", "../", "CON", "COM1"];

        let mut rng = PathRng::new(0x9e37_79b9_7f4a_7c15);
        let mut accepted = 0_u32;
        for _ in 0..4_000 {
            let prefix = PREFIXES[usize::try_from(rng.below(PREFIXES.len() as u64)).unwrap_or(0)];
            let length = usize::try_from(rng.below(20)).unwrap_or(0);
            let mut text = String::from(prefix);
            for _ in 0..length {
                text.push(POOL[usize::try_from(rng.below(POOL.len() as u64)).unwrap_or(0)]);
            }

            let Ok(path) = RelativePath::new(text.clone()) else {
                continue;
            };
            accepted += 1;
            let normalized = path.as_str();
            assert!(!normalized.is_empty(), "accepted path {text:?} is empty");
            assert!(
                !normalized.starts_with('/'),
                "accepted path {text:?} is absolute"
            );
            for component in normalized.split('/') {
                assert!(
                    !component.is_empty() && component != "." && component != "..",
                    "accepted path {text:?} keeps an unsafe component"
                );
            }
            for forbidden in ['\\', ':', '*', '?', '"', '<', '>', '|'] {
                assert!(
                    !normalized.contains(forbidden),
                    "accepted path {text:?} keeps {forbidden:?}"
                );
            }
            assert!(
                !normalized.chars().any(char::is_control),
                "accepted path {text:?} keeps a control character"
            );
            // Normalization is idempotent, so the accepted form is already stable.
            assert_eq!(
                RelativePath::new(normalized),
                Ok(path),
                "normalizing {text:?} again changed it"
            );
        }
        assert!(
            accepted > 0,
            "the generator must accept at least one path to be meaningful"
        );
    }
}
