//! Bounded, clean-room depot data-plane primitives.
//!
//! This crate intentionally uses a small synthetic manifest format for its executable tests.
//! It is not a claim that SCMF is a Steam wire format.  The format is documented here so its
//! parser and encoder can be tested without proprietary captures:
//!
//! ```text
//! SCMF manifest, little endian, version 1
//!   4 bytes  magic = "SCMF"
//!   u16      version = 1
//!   u16      flags = 0 (reserved)
//!   u64      app id
//!   u64      depot id
//!   u64      manifest id
//!   u32      file count
//!   repeated files:
//!     u16      UTF-8 path byte length
//!     bytes    normalized relative path
//!     u32      file flags
//!     u64      logical file size
//!     u32      chunk count
//!     repeated chunks:
//!       [u8;20] chunk id
//!       u64      logical file offset
//!       u64      encoded payload length (including encryption envelope)
//!       u64      decoded payload length
//!       u32      Adler-32 of decoded bytes
//!       u8       compression: 0 stored, 1 VZstd, 2 VZip/LZMA, 3 stored ZIP
//!       [u8;3]   reserved = zero
//! ```
//!
//! A VZstd test payload is the documented `VSZa` container: an eight-byte header, one Zstandard
//! frame, and a fifteen-byte `zsv` footer carrying the decoded size.  A VZip test payload is the
//! documented `VZa` container: a seven-byte header, an lzma-rs-compatible LZMA stream, and a
//! ten-byte `zv` footer carrying the decoded size.  Encrypted payloads begin with one AES-256-ECB
//! block containing the CBC IV, followed by AES-256-CBC ciphertext with PKCS#7 padding.  These
//! envelopes are deliberately explicit and synthetic; no external or proprietary fixture is
//! included in this repository.

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};

mod filename;
use aes::Aes256;
pub use filename::{
    decrypt_manifest_filename, decrypt_payload_filenames, encrypt_manifest_filename_for_fixture,
    stored_name_shape, FilenameDecryptError, StoredNameShape,
};
use sc_proto::{
    ContentManifestMetadata as WireContentManifestMetadata,
    ContentManifestPayload as WireContentManifestPayload,
    ContentManifestSignature as WireContentManifestSignature, ProtoError, ProtoLimits,
    ProtoMessage,
};
use sc_types::{AppId, DepotId, ManifestId};
use sc_types::{
    ChunkCompression, ChunkId, DepotManifest, ManifestChunk, ManifestFile, RelativePath,
    RelativePathError,
};
use std::collections::HashSet;
use std::fmt;
use std::io::{self, Cursor, Read, Write};

/// The format version emitted by [`encode_manifest`].
pub const SCMF_VERSION: u16 = 1;
/// The four-byte synthetic manifest magic.
pub const SCMF_MAGIC: [u8; 4] = *b"SCMF";

/// The current raw Steam Manifest payload section marker.
pub const CONTENT_MANIFEST_PAYLOAD_MARKER: u32 = 0x71f6_17d0;
/// The current raw Steam Manifest metadata section marker.
pub const CONTENT_MANIFEST_METADATA_MARKER: u32 = 0x1f48_12be;
/// The current raw Steam Manifest signature section marker.
pub const CONTENT_MANIFEST_SIGNATURE_MARKER: u32 = 0x1b81_b817;
/// The current raw Steam Manifest end marker.
pub const CONTENT_MANIFEST_END_MARKER: u32 = 0x32c4_15ab;

/// A decoded real Manifest chunk independent of protobuf representation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentManifestChunk {
    pub sha: Option<Vec<u8>>,
    pub crc: Option<u32>,
    pub offset: Option<u64>,
    pub size_original: Option<u32>,
    pub size_compressed: Option<u32>,
}

/// A decoded real Manifest file mapping independent of protobuf representation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentManifestFile {
    pub filename: Option<String>,
    pub size: Option<u64>,
    pub flags: Option<u32>,
    pub sha_filename: Option<Vec<u8>>,
    pub sha_content: Option<Vec<u8>>,
    pub chunks: Vec<ContentManifestChunk>,
    pub linktarget: Option<String>,
}

/// A decoded real Manifest payload independent of protobuf representation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentManifestPayload {
    pub mappings: Vec<ContentManifestFile>,
}

/// A decoded real Manifest metadata section independent of protobuf representation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContentManifestMetadata {
    pub depot_id: Option<u32>,
    pub gid_manifest: Option<u64>,
    pub creation_time: Option<u32>,
    pub filenames_encrypted: Option<bool>,
    pub disk_size_original: Option<u64>,
    pub disk_size_compressed: Option<u64>,
    pub unique_chunks: Option<u32>,
    pub crc_encrypted: Option<u32>,
    pub crc_clear: Option<u32>,
}

/// A decoded real Manifest signature section. The bytes are not a verified signature.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ContentManifestSignature {
    pub signature: Option<Vec<u8>>,
}

impl fmt::Debug for ContentManifestSignature {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentManifestSignature")
            .field("signature_len", &self.signature.as_ref().map(Vec::len))
            .finish()
    }
}

#[cfg(test)]
impl ContentManifestChunk {
    fn into_wire(self) -> sc_proto::ManifestChunk {
        sc_proto::ManifestChunk {
            sha: self.sha,
            crc: self.crc,
            offset: self.offset,
            size_original: self.size_original,
            size_compressed: self.size_compressed,
        }
    }
}

#[cfg(test)]
impl ContentManifestFile {
    fn into_wire(self) -> sc_proto::ManifestFile {
        sc_proto::ManifestFile {
            filename: self.filename,
            size: self.size,
            flags: self.flags,
            sha_filename: self.sha_filename,
            sha_content: self.sha_content,
            chunks: self
                .chunks
                .into_iter()
                .map(ContentManifestChunk::into_wire)
                .collect(),
            linktarget: self.linktarget,
        }
    }
}

#[cfg(test)]
impl ContentManifestPayload {
    fn into_wire(self) -> WireContentManifestPayload {
        WireContentManifestPayload {
            mappings: self
                .mappings
                .into_iter()
                .map(ContentManifestFile::into_wire)
                .collect(),
        }
    }
}

#[cfg(test)]
impl ContentManifestMetadata {
    fn into_wire(self) -> WireContentManifestMetadata {
        WireContentManifestMetadata {
            depot_id: self.depot_id,
            gid_manifest: self.gid_manifest,
            creation_time: self.creation_time,
            filenames_encrypted: self.filenames_encrypted,
            disk_size_original: self.disk_size_original,
            disk_size_compressed: self.disk_size_compressed,
            unique_chunks: self.unique_chunks,
            crc_encrypted: self.crc_encrypted,
            crc_clear: self.crc_clear,
        }
    }
}

#[cfg(test)]
impl ContentManifestSignature {
    fn into_wire(self) -> WireContentManifestSignature {
        WireContentManifestSignature {
            signature: self.signature,
        }
    }
}

fn try_content_manifest_payload_from_wire(
    value: WireContentManifestPayload,
) -> Result<ContentManifestPayload, ContentManifestError> {
    let mut mappings = Vec::new();
    mappings
        .try_reserve(value.mappings.len())
        .map_err(|_| ContentManifestError::AllocationFailed)?;
    for mapping in value.mappings {
        let mut chunks = Vec::new();
        chunks
            .try_reserve(mapping.chunks.len())
            .map_err(|_| ContentManifestError::AllocationFailed)?;
        for chunk in mapping.chunks {
            chunks.push(ContentManifestChunk {
                sha: chunk.sha,
                crc: chunk.crc,
                offset: chunk.offset,
                size_original: chunk.size_original,
                size_compressed: chunk.size_compressed,
            });
        }
        mappings.push(ContentManifestFile {
            filename: mapping.filename,
            size: mapping.size,
            flags: mapping.flags,
            sha_filename: mapping.sha_filename,
            sha_content: mapping.sha_content,
            chunks,
            linktarget: mapping.linktarget,
        });
    }
    Ok(ContentManifestPayload { mappings })
}

fn content_manifest_metadata_from_wire(
    value: WireContentManifestMetadata,
) -> ContentManifestMetadata {
    ContentManifestMetadata {
        depot_id: value.depot_id,
        gid_manifest: value.gid_manifest,
        creation_time: value.creation_time,
        filenames_encrypted: value.filenames_encrypted,
        disk_size_original: value.disk_size_original,
        disk_size_compressed: value.disk_size_compressed,
        unique_chunks: value.unique_chunks,
        crc_encrypted: value.crc_encrypted,
        crc_clear: value.crc_clear,
    }
}

fn content_manifest_signature_from_wire(
    value: WireContentManifestSignature,
) -> ContentManifestSignature {
    ContentManifestSignature {
        signature: value.signature,
    }
}

fn validate_content_manifest_limits(
    limits: ContentManifestLimits,
) -> Result<(), ContentManifestError> {
    if limits.max_files == 0
        || limits.max_chunks_per_file == 0
        || limits.max_total_chunks == 0
        || limits.max_path_bytes == 0
        || limits.max_signature_bytes == 0
        || limits.max_encoded_bytes == 0
        || limits.max_total_original_bytes == 0
        || limits.max_total_compressed_bytes == 0
    {
        return Err(ContentManifestError::InvalidLimits);
    }
    Ok(())
}

/// Bounds applied while parsing and encoding synthetic manifests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ManifestLimits {
    pub max_manifest_bytes: u64,
    pub max_files: u32,
    pub max_chunks_per_file: u32,
    pub max_path_bytes: u16,
    pub max_total_compressed_bytes: u64,
    pub max_total_uncompressed_bytes: u64,
}

impl Default for ManifestLimits {
    fn default() -> Self {
        Self {
            max_manifest_bytes: 64 * 1024 * 1024,
            max_files: 100_000,
            max_chunks_per_file: 1_000_000,
            max_path_bytes: 4_096,
            max_total_compressed_bytes: 64 * 1024 * 1024 * 1024,
            max_total_uncompressed_bytes: 64 * 1024 * 1024 * 1024,
        }
    }
}

/// Parser and encoder failures, including all bound violations.
#[derive(Debug, Eq, PartialEq)]
pub enum ManifestError {
    InputTooLarge {
        actual: u64,
        limit: u64,
    },
    Truncated {
        field: &'static str,
    },
    InvalidMagic,
    UnsupportedVersion {
        version: u16,
    },
    NonZeroFlags {
        flags: u16,
    },
    InvalidUtf8,
    UnsafePath(RelativePathError),
    PathTooLong {
        length: u64,
        limit: u64,
    },
    TooManyFiles {
        count: u64,
        limit: u64,
    },
    TooManyChunks {
        count: u64,
        limit: u64,
    },
    UnknownCompression {
        tag: u8,
    },
    NonZeroReserved,
    ArithmeticOverflow,
    SizeLimitExceeded {
        kind: SizeKind,
        requested: u64,
        limit: u64,
    },
    InvalidChunkLayout {
        file: u32,
        chunk: u32,
    },
    DuplicatePath,
    PathCollision,
    AllocationFailed,
    TrailingBytes {
        count: u64,
    },
}

/// Validated real Steam Manifest data that has not yet been assigned a compression or checksum
/// interpretation for the existing download data plane.
#[derive(Clone, Eq, PartialEq)]
pub struct StructurallyValidatedContentManifest {
    app_id: AppId,
    depot_id: DepotId,
    manifest_id: ManifestId,
    filenames_encrypted: bool,
    signature: Vec<u8>,
    disk_size_original: Option<u64>,
    disk_size_compressed: Option<u64>,
    files: Vec<StructurallyValidatedContentManifestFile>,
}

impl fmt::Debug for StructurallyValidatedContentManifest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StructurallyValidatedContentManifest")
            .field("app_id", &self.app_id)
            .field("depot_id", &self.depot_id)
            .field("manifest_id", &self.manifest_id)
            .field("filenames_encrypted", &self.filenames_encrypted)
            .field("signature_len", &self.signature.len())
            .field("disk_size_original", &self.disk_size_original)
            .field("disk_size_compressed", &self.disk_size_compressed)
            .field("files", &self.files)
            .finish()
    }
}

impl StructurallyValidatedContentManifest {
    pub const fn app_id(&self) -> AppId {
        self.app_id
    }

    pub const fn depot_id(&self) -> DepotId {
        self.depot_id
    }

    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    pub const fn filenames_encrypted(&self) -> bool {
        self.filenames_encrypted
    }

    pub fn signature(&self) -> &[u8] {
        &self.signature
    }

    pub const fn disk_size_original(&self) -> Option<u64> {
        self.disk_size_original
    }

    pub const fn disk_size_compressed(&self) -> Option<u64> {
        self.disk_size_compressed
    }

    pub fn files(&self) -> &[StructurallyValidatedContentManifestFile] {
        &self.files
    }
}

/// A validated real Manifest file mapping.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StructurallyValidatedContentManifestFile {
    filename: RelativePath,
    size: u64,
    flags: u32,
    sha_filename: Option<[u8; 20]>,
    sha_content: Option<[u8; 20]>,
    chunks: Vec<StructurallyValidatedContentManifestChunk>,
}

impl StructurallyValidatedContentManifestFile {
    pub fn filename(&self) -> &RelativePath {
        &self.filename
    }

    pub const fn size(&self) -> u64 {
        self.size
    }

    pub const fn flags(&self) -> u32 {
        self.flags
    }

    pub const fn sha_filename(&self) -> Option<&[u8; 20]> {
        self.sha_filename.as_ref()
    }

    pub const fn sha_content(&self) -> Option<&[u8; 20]> {
        self.sha_content.as_ref()
    }

    pub fn chunks(&self) -> &[StructurallyValidatedContentManifestChunk] {
        &self.chunks
    }
}

/// A validated real Manifest chunk mapping. Compression and checksum semantics remain explicit
/// until the live Steam data-plane format is independently established.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StructurallyValidatedContentManifestChunk {
    id: ChunkId,
    crc: u32,
    offset: u64,
    size_original: u64,
    size_compressed: u64,
}

impl StructurallyValidatedContentManifestChunk {
    pub const fn id(&self) -> ChunkId {
        self.id
    }

    pub const fn crc(&self) -> u32 {
        self.crc
    }

    pub const fn offset(&self) -> u64 {
        self.offset
    }

    pub const fn size_original(&self) -> u64 {
        self.size_original
    }

    pub const fn size_compressed(&self) -> u64 {
        self.size_compressed
    }
}

/// Failures raised while validating a decoded real Steam Manifest payload.
#[derive(Debug, Eq, PartialEq)]
pub enum ContentManifestError {
    InvalidLimits,
    InvalidDecodeLimits,
    DecodeFailed,
    AllocationFailed,
    DecodedMemoryEstimateExceeded {
        requested: u64,
        limit: u64,
    },
    MissingMetadata(&'static str),
    MissingSignature,
    /// A declared-encrypted filename could not be decrypted with the supplied key.
    FilenameDecryption(FilenameDecryptError),
    IdentityMismatch(&'static str),
    FilenamesEncrypted,
    TooManyFiles {
        count: u64,
        limit: u64,
    },
    TooManyChunks {
        file: u64,
        count: u64,
        limit: u64,
    },
    TooManyTotalChunks {
        count: u64,
        limit: u64,
    },
    MissingFilename {
        file: u64,
    },
    MissingFileSize {
        file: u64,
    },
    InvalidPath {
        file: u64,
    },
    PathCollision {
        file: u64,
    },
    InvalidHash {
        file: u64,
        field: &'static str,
    },
    /// Retained in the error vocabulary, and no longer produced by validation.
    ///
    /// It refused a non-ASCII file name; file names are content, and the path rules that matter are about shape
    /// rather than bytes. The reason string `manifest_non_portable_path` stays mapped so a host that matches on
    /// it keeps compiling and keeps its behaviour.
    NonPortablePath {
        file: u64,
    },
    UnsupportedLinkTarget {
        file: u64,
    },
    MissingChunkField {
        file: u64,
        chunk: u64,
        field: &'static str,
    },
    InvalidChunkId {
        file: u64,
        chunk: u64,
        length: u64,
    },
    InvalidChunkLayout {
        file: u64,
        chunk: u64,
        /// Which invariant the layout broke, as a word with nothing from the document in it.
        reason: &'static str,
        /// The file size the document states for this file.
        file_size: u64,
        /// The chunk's offset, or the running total where no single chunk applies.
        offset: u64,
        /// The chunk's original size, zero where no single chunk applies.
        size_original: u64,
        /// The chunk's compressed size, zero where no single chunk applies.
        size_compressed: u64,
    },
    SizeLimitExceeded {
        kind: SizeKind,
        requested: u64,
        limit: u64,
    },
    MetadataMismatch {
        field: &'static str,
        expected: u64,
        actual: u64,
    },
    UniqueChunkCountMismatch {
        expected: u64,
        actual: u64,
    },
    DuplicateEnvelopeSection {
        section: &'static str,
    },
    MissingEnvelopeSection {
        section: &'static str,
    },
    TruncatedEnvelope {
        field: &'static str,
    },
    EnvelopeSectionTooLarge {
        section: &'static str,
        length: u64,
        limit: u64,
    },
    EnvelopeTrailingBytes {
        count: u64,
    },
    ArithmeticOverflow,
}

impl fmt::Display for ContentManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => formatter.write_str("real Manifest limits are invalid"),
            Self::InvalidDecodeLimits => {
                formatter.write_str("real Manifest decode limits are invalid")
            }
            Self::DecodeFailed => formatter.write_str("real Manifest protobuf is invalid"),
            Self::AllocationFailed => formatter.write_str("real Manifest allocation failed"),
            Self::DecodedMemoryEstimateExceeded { requested, limit } => write!(
                formatter,
                "decoded Manifest data is estimated at {requested} bytes, limit is {limit}"
            ),
            Self::MissingMetadata(field) => {
                write!(formatter, "Manifest metadata is missing {field}")
            }
            Self::MissingSignature => formatter.write_str("Manifest signature is missing"),
            Self::FilenameDecryption(_) => {
                formatter.write_str("Manifest filename could not be decrypted")
            }
            Self::IdentityMismatch(field) => write!(
                formatter,
                "Manifest {field} does not match the requested identity"
            ),
            Self::FilenamesEncrypted => {
                formatter.write_str("encrypted Manifest filenames are not yet supported")
            }
            Self::TooManyFiles { count, limit } => {
                write!(formatter, "Manifest has {count} files, limit is {limit}")
            }
            Self::TooManyChunks { file, count, limit } => write!(
                formatter,
                "Manifest file {file} has {count} chunks, limit is {limit}"
            ),
            Self::TooManyTotalChunks { count, limit } => {
                write!(
                    formatter,
                    "Manifest has {count} total chunks, limit is {limit}"
                )
            }
            Self::MissingFilename { file } => {
                write!(formatter, "Manifest file {file} has no filename")
            }
            Self::MissingFileSize { file } => {
                write!(formatter, "Manifest file {file} has no size")
            }
            Self::InvalidPath { file } => {
                write!(formatter, "Manifest file {file} has an invalid filename")
            }
            Self::PathCollision { file } => {
                write!(
                    formatter,
                    "Manifest file {file} collides on a case-insensitive filesystem"
                )
            }
            Self::InvalidHash { file, field } => write!(
                formatter,
                "Manifest file {file} has an invalid {field} hash"
            ),
            Self::NonPortablePath { file } => write!(
                formatter,
                "Manifest file {file} uses a non-ASCII path that is not portable"
            ),
            Self::UnsupportedLinkTarget { file } => write!(
                formatter,
                "Manifest file {file} has an unsupported link target"
            ),
            Self::MissingChunkField { file, chunk, field } => write!(
                formatter,
                "Manifest file {file} chunk {chunk} is missing {field}"
            ),
            Self::InvalidChunkId {
                file,
                chunk,
                length,
            } => write!(
                formatter,
                "Manifest file {file} chunk {chunk} has SHA length {length}, expected 20"
            ),
            Self::InvalidChunkLayout {
                file,
                chunk,
                reason,
                ..
            } => write!(
                formatter,
                "Manifest file {file} has invalid chunk layout at chunk {chunk}: {reason}"
            ),
            Self::SizeLimitExceeded {
                kind,
                requested,
                limit,
            } => write!(formatter, "{kind:?} size {requested} exceeds limit {limit}"),
            Self::MetadataMismatch {
                field,
                expected,
                actual,
            } => write!(
                formatter,
                "Manifest metadata {field} is {actual}, expected {expected}"
            ),
            Self::UniqueChunkCountMismatch { expected, actual } => write!(
                formatter,
                "Manifest has {actual} unique chunks, metadata declares {expected}"
            ),
            Self::DuplicateEnvelopeSection { section } => {
                write!(formatter, "Manifest envelope repeats the {section} section")
            }
            Self::MissingEnvelopeSection { section } => {
                write!(
                    formatter,
                    "Manifest envelope is missing the {section} section"
                )
            }
            Self::TruncatedEnvelope { field } => {
                write!(formatter, "Manifest envelope is truncated at {field}")
            }
            Self::EnvelopeSectionTooLarge {
                section,
                length,
                limit,
            } => write!(
                formatter,
                "Manifest envelope {section} section is {length} bytes, limit is {limit}"
            ),
            Self::EnvelopeTrailingBytes { count } => {
                write!(formatter, "Manifest envelope has {count} trailing bytes")
            }
            Self::ArithmeticOverflow => {
                formatter.write_str("real Manifest size arithmetic overflowed")
            }
        }
    }
}

impl std::error::Error for ContentManifestError {}

/// Bounds applied while validating a decoded real Steam Manifest payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentManifestLimits {
    pub max_files: u32,
    pub max_chunks_per_file: u32,
    pub max_total_chunks: u64,
    pub max_path_bytes: u64,
    pub max_signature_bytes: u64,
    pub max_encoded_bytes: u64,
    pub max_total_original_bytes: u64,
    pub max_total_compressed_bytes: u64,
}

/// Generic protobuf bounds used while decoding the known Manifest sections.
///
/// Manifest-specific repeated-item and encoded-section bounds are supplied by
/// [`ContentManifestLimits`] and are applied by the composite decoder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentManifestDecodeLimits {
    pub max_message_bytes: u64,
    pub max_field_bytes: u64,
    pub max_fields: u32,
    /// Conservative estimate for owned decoded memory, not a hard allocator ceiling.
    pub max_decoded_memory_estimate: u64,
}

impl Default for ContentManifestDecodeLimits {
    fn default() -> Self {
        Self {
            max_message_bytes: 8 * 1024 * 1024,
            max_field_bytes: 2 * 1024 * 1024,
            max_fields: 1_000_000,
            max_decoded_memory_estimate: 64 * 1024 * 1024,
        }
    }
}

impl ContentManifestDecodeLimits {
    fn to_proto_limits(
        self,
        manifest: ContentManifestLimits,
    ) -> Result<ProtoLimits, ContentManifestError> {
        if self.max_message_bytes == 0
            || self.max_field_bytes == 0
            || self.max_fields == 0
            || self.max_decoded_memory_estimate == 0
        {
            return Err(ContentManifestError::InvalidDecodeLimits);
        }
        Ok(ProtoLimits {
            max_message_bytes: self.max_message_bytes,
            max_field_bytes: self.max_field_bytes,
            max_fields: self.max_fields,
            max_repeated_items: manifest.max_files.max(manifest.max_chunks_per_file),
            max_multi_messages: 1,
        })
    }
}

/// The control-plane identity that a downloaded Manifest must echo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentManifestIdentity {
    pub app_id: AppId,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
}

impl Default for ContentManifestLimits {
    fn default() -> Self {
        Self {
            max_files: 100_000,
            max_chunks_per_file: 1_000_000,
            max_total_chunks: 4_000_000,
            max_path_bytes: 4_096,
            max_signature_bytes: 4 * 1024,
            max_encoded_bytes: 24 * 1024 * 1024,
            max_total_original_bytes: 64 * 1024 * 1024 * 1024,
            max_total_compressed_bytes: 64 * 1024 * 1024 * 1024,
        }
    }
}

/// Validates the real protobuf Manifest metadata and payload without guessing its downloaded
/// envelope, filename encryption, compression, or CRC interpretation.
pub fn validate_content_manifest(
    identity: ContentManifestIdentity,
    metadata: &ContentManifestMetadata,
    payload: &ContentManifestPayload,
    signature: &ContentManifestSignature,
    limits: ContentManifestLimits,
) -> Result<StructurallyValidatedContentManifest, ContentManifestError> {
    validate_content_manifest_limits(limits)?;
    if identity.app_id.is_zero() || identity.depot_id.is_zero() || identity.manifest_id.is_zero() {
        return Err(ContentManifestError::IdentityMismatch("app id"));
    }
    let depot_id = metadata
        .depot_id
        .filter(|value| *value != 0)
        .ok_or(ContentManifestError::MissingMetadata("depot_id"))?;
    let manifest_id = metadata
        .gid_manifest
        .filter(|value| *value != 0)
        .ok_or(ContentManifestError::MissingMetadata("manifest_id"))?;
    if u64::from(depot_id) != identity.depot_id.get() {
        return Err(ContentManifestError::IdentityMismatch("depot id"));
    }
    if manifest_id != identity.manifest_id.get() {
        return Err(ContentManifestError::IdentityMismatch("manifest id"));
    }
    if metadata.filenames_encrypted == Some(true) {
        return Err(ContentManifestError::FilenamesEncrypted);
    }
    let signature = signature
        .signature
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or(ContentManifestError::MissingSignature)?;
    let signature_length =
        u64::try_from(signature.len()).map_err(|_| ContentManifestError::ArithmeticOverflow)?;
    if signature_length > limits.max_signature_bytes {
        return Err(ContentManifestError::SizeLimitExceeded {
            kind: SizeKind::Manifest,
            requested: signature_length,
            limit: limits.max_signature_bytes,
        });
    }
    let mut signature_bytes = Vec::new();
    signature_bytes
        .try_reserve_exact(signature.len())
        .map_err(|_| ContentManifestError::AllocationFailed)?;
    signature_bytes.extend_from_slice(signature);
    let file_count = u64::try_from(payload.mappings.len())
        .map_err(|_| ContentManifestError::ArithmeticOverflow)?;
    if file_count > u64::from(limits.max_files) {
        return Err(ContentManifestError::TooManyFiles {
            count: file_count,
            limit: u64::from(limits.max_files),
        });
    }

    let mut files = Vec::new();
    files
        .try_reserve(payload.mappings.len())
        .map_err(|_| ContentManifestError::AllocationFailed)?;
    let mut paths = HashSet::new();
    paths
        .try_reserve(payload.mappings.len())
        .map_err(|_| ContentManifestError::AllocationFailed)?;
    let mut portable_paths = HashSet::new();
    portable_paths
        .try_reserve(payload.mappings.len())
        .map_err(|_| ContentManifestError::AllocationFailed)?;
    let mut total_original = 0_u64;
    let mut total_compressed = 0_u64;
    let mut unique_chunks = HashSet::new();
    let mut total_chunks = 0_u64;

    for (file_index, mapping) in payload.mappings.iter().enumerate() {
        let file_index =
            u64::try_from(file_index).map_err(|_| ContentManifestError::ArithmeticOverflow)?;
        let filename = mapping
            .filename
            .as_deref()
            .ok_or(ContentManifestError::MissingFilename { file: file_index })?;
        let path_bytes =
            u64::try_from(filename.len()).map_err(|_| ContentManifestError::ArithmeticOverflow)?;
        if path_bytes > limits.max_path_bytes {
            return Err(ContentManifestError::SizeLimitExceeded {
                kind: SizeKind::Manifest,
                requested: path_bytes,
                limit: limits.max_path_bytes,
            });
        }
        // A file name is content, and content is not ASCII: Workshop items routinely ship Chinese, Japanese, or
        // accented names, and requiring ASCII refused the whole manifest for them - a device reported it as
        // `content corrupted: content resolution failed at manifest_decode (manifest=manifest_non_portable_path)`
        // for an item whose only sin was a non-ASCII name. What protects storage is the *shape* of the path,
        // which `normalize_filename` still enforces above: UTF-8, relative, no drive prefix, no traversal. The
        // bytes are validated as UTF-8 by that call, so a name that is not valid UTF-8 is still refused as an
        // invalid path.
        let filename = normalize_filename(filename)
            .map_err(|_| ContentManifestError::InvalidPath { file: file_index })?;
        if !paths.insert(filename.clone()) {
            return Err(ContentManifestError::InvalidPath { file: file_index });
        }
        let portable_path = portable_path_key(&filename)?;
        if !portable_paths.insert(portable_path) {
            return Err(ContentManifestError::PathCollision { file: file_index });
        }
        if mapping.linktarget.is_some() {
            return Err(ContentManifestError::UnsupportedLinkTarget { file: file_index });
        }
        let sha_filename = optional_hash(mapping.sha_filename.as_deref(), file_index, "filename")?;
        let sha_content = optional_hash(mapping.sha_content.as_deref(), file_index, "content")?;
        let file_size = mapping
            .size
            .ok_or(ContentManifestError::MissingFileSize { file: file_index })?;
        let chunk_count = u64::try_from(mapping.chunks.len())
            .map_err(|_| ContentManifestError::ArithmeticOverflow)?;
        if chunk_count > u64::from(limits.max_chunks_per_file) {
            return Err(ContentManifestError::TooManyChunks {
                file: file_index,
                count: chunk_count,
                limit: u64::from(limits.max_chunks_per_file),
            });
        }
        total_chunks = total_chunks
            .checked_add(chunk_count)
            .ok_or(ContentManifestError::ArithmeticOverflow)?;
        if total_chunks > limits.max_total_chunks {
            return Err(ContentManifestError::TooManyTotalChunks {
                count: total_chunks,
                limit: limits.max_total_chunks,
            });
        }
        unique_chunks
            .try_reserve(mapping.chunks.len())
            .map_err(|_| ContentManifestError::AllocationFailed)?;
        let mut chunks = Vec::new();
        chunks
            .try_reserve(mapping.chunks.len())
            .map_err(|_| ContentManifestError::AllocationFailed)?;
        let mut ranges: Vec<(u64, u64, u64)> = Vec::new();
        for (chunk_index, chunk) in mapping.chunks.iter().enumerate() {
            let chunk_index =
                u64::try_from(chunk_index).map_err(|_| ContentManifestError::ArithmeticOverflow)?;
            let sha = chunk
                .sha
                .as_deref()
                .ok_or(ContentManifestError::MissingChunkField {
                    file: file_index,
                    chunk: chunk_index,
                    field: "sha",
                })?;
            let sha_length =
                u64::try_from(sha.len()).map_err(|_| ContentManifestError::ArithmeticOverflow)?;
            if sha.len() != ChunkId::LEN {
                return Err(ContentManifestError::InvalidChunkId {
                    file: file_index,
                    chunk: chunk_index,
                    length: sha_length,
                });
            }
            let mut chunk_id = [0_u8; ChunkId::LEN];
            chunk_id.copy_from_slice(sha);
            let crc = chunk.crc.ok_or(ContentManifestError::MissingChunkField {
                file: file_index,
                chunk: chunk_index,
                field: "crc",
            })?;
            let offset = chunk
                .offset
                .ok_or(ContentManifestError::MissingChunkField {
                    file: file_index,
                    chunk: chunk_index,
                    field: "offset",
                })?;
            let size_original = u64::from(chunk.size_original.ok_or(
                ContentManifestError::MissingChunkField {
                    file: file_index,
                    chunk: chunk_index,
                    field: "size_original",
                },
            )?);
            let size_compressed = u64::from(chunk.size_compressed.ok_or(
                ContentManifestError::MissingChunkField {
                    file: file_index,
                    chunk: chunk_index,
                    field: "size_compressed",
                },
            )?);
            let end = offset
                .checked_add(size_original)
                .ok_or(ContentManifestError::ArithmeticOverflow)?;
            // The chunks cover the file; their order in the payload is not part of the format, so the coverage
            // is checked after the walk instead of requiring array order. A live manifest placed the last
            // chunk's offset exactly one chunk past the first, which is contiguous coverage in another order.
            ranges.push((offset, end, chunk_index));
            if size_original == 0 || size_compressed == 0 {
                return Err(ContentManifestError::InvalidChunkLayout {
                    file: file_index,
                    chunk: chunk_index,
                    reason: "zero_size",
                    file_size,
                    offset,
                    size_original,
                    size_compressed,
                });
            }
            if end > file_size {
                return Err(ContentManifestError::InvalidChunkLayout {
                    file: file_index,
                    chunk: chunk_index,
                    reason: "beyond_file_size",
                    file_size,
                    offset,
                    size_original,
                    size_compressed,
                });
            }
            total_original = total_original
                .checked_add(size_original)
                .ok_or(ContentManifestError::ArithmeticOverflow)?;
            total_compressed = total_compressed
                .checked_add(size_compressed)
                .ok_or(ContentManifestError::ArithmeticOverflow)?;
            if total_original > limits.max_total_original_bytes {
                return Err(ContentManifestError::SizeLimitExceeded {
                    kind: SizeKind::Uncompressed,
                    requested: total_original,
                    limit: limits.max_total_original_bytes,
                });
            }
            if total_compressed > limits.max_total_compressed_bytes {
                return Err(ContentManifestError::SizeLimitExceeded {
                    kind: SizeKind::Compressed,
                    requested: total_compressed,
                    limit: limits.max_total_compressed_bytes,
                });
            }
            unique_chunks.insert(ChunkId::from_bytes(chunk_id));
            chunks.push(StructurallyValidatedContentManifestChunk {
                id: ChunkId::from_bytes(chunk_id),
                crc,
                offset,
                size_original,
                size_compressed,
            });
        }
        ranges.sort_unstable_by_key(|(start, _, _)| *start);
        let mut covered = 0_u64;
        for (start, end, chunk) in &ranges {
            if *start != covered {
                return Err(ContentManifestError::InvalidChunkLayout {
                    file: file_index,
                    chunk: *chunk,
                    reason: if *start < covered {
                        "chunk_range_overlap"
                    } else {
                        "chunk_range_gap"
                    },
                    file_size,
                    offset: *start,
                    size_original: end.saturating_sub(*start),
                    size_compressed: 0,
                });
            }
            covered = *end;
        }
        if covered != file_size || (file_size == 0 && !ranges.is_empty()) {
            return Err(ContentManifestError::InvalidChunkLayout {
                file: file_index,
                chunk: chunk_count,
                reason: "chunk_ranges_do_not_cover_file",
                file_size,
                offset: covered,
                size_original: 0,
                size_compressed: 0,
            });
        }
        files.push(StructurallyValidatedContentManifestFile {
            filename,
            size: file_size,
            flags: mapping.flags.unwrap_or(0),
            sha_filename,
            sha_content,
            chunks,
        });
    }
    // `disk_size_original` is recorded by the reference and never validated: a live manifest that the reference
    // downloads does not agree with this model's per-chunk total, so it is advisory rather than an
    // invariant. The value stays in the metadata the validated model exposes.
    // `disk_size_compressed` is recorded by the reference and never validated: a live manifest that the reference
    // downloads does not agree with this model's per-chunk total, so it is advisory rather than an
    // invariant. The value stays in the metadata the validated model exposes.
    if let Some(expected) = metadata.unique_chunks {
        let actual = u64::try_from(unique_chunks.len())
            .map_err(|_| ContentManifestError::ArithmeticOverflow)?;
        if u64::from(expected) != actual {
            return Err(ContentManifestError::UniqueChunkCountMismatch {
                expected: u64::from(expected),
                actual,
            });
        }
    }
    Ok(StructurallyValidatedContentManifest {
        app_id: identity.app_id,
        depot_id: DepotId::new(u64::from(depot_id)),
        manifest_id: ManifestId::new(manifest_id),
        filenames_encrypted: metadata.filenames_encrypted.unwrap_or(false),
        signature: signature_bytes,
        disk_size_original: metadata.disk_size_original,
        disk_size_compressed: metadata.disk_size_compressed,
        files,
    })
}

/// Decodes the current raw Steam Manifest envelope and validates its shared control-plane identity.
/// The envelope is structural only: CDN ZIP extraction and signature verification remain separate.
pub fn decode_content_manifest_envelope(
    identity: ContentManifestIdentity,
    input: &[u8],
    decode_limits: ContentManifestDecodeLimits,
    limits: ContentManifestLimits,
) -> Result<StructurallyValidatedContentManifest, ContentManifestError> {
    decode_content_manifest_envelope_with_key(identity, input, decode_limits, limits, None)
}

/// Decodes the raw Steam Manifest envelope, decrypting declared-encrypted filenames when a key is given.
///
/// A manifest whose metadata declares encrypted names cannot be validated directly, because every name
/// must pass the model's single validated path constructor. Supplying the Depot key lets this entry
/// decrypt those names first, so validation sees plaintext; without a key the previous rejection stands.
/// When names are decrypted the validated model reports `filenames_encrypted` as false, because that flag
/// describes the names the model holds rather than what the wire declared.
pub fn decode_content_manifest_envelope_with_key(
    identity: ContentManifestIdentity,
    input: &[u8],
    decode_limits: ContentManifestDecodeLimits,
    limits: ContentManifestLimits,
    depot_key: Option<&[u8]>,
) -> Result<StructurallyValidatedContentManifest, ContentManifestError> {
    validate_content_manifest_limits(limits)?;
    decode_limits.to_proto_limits(limits)?;
    let input_length =
        u64::try_from(input.len()).map_err(|_| ContentManifestError::ArithmeticOverflow)?;
    if input_length > limits.max_encoded_bytes {
        return Err(ContentManifestError::SizeLimitExceeded {
            kind: SizeKind::Manifest,
            requested: input_length,
            limit: limits.max_encoded_bytes,
        });
    }

    let mut cursor = 0_usize;
    let mut payload = None;
    let mut metadata = None;
    let mut signature = None;
    let mut found_end_marker = false;
    while cursor < input.len() {
        let marker = read_content_manifest_envelope_u32(input, &mut cursor, "section marker")?;
        if marker == CONTENT_MANIFEST_END_MARKER {
            found_end_marker = true;
            break;
        }
        let (section, target) = match marker {
            CONTENT_MANIFEST_PAYLOAD_MARKER => ("payload", &mut payload),
            CONTENT_MANIFEST_METADATA_MARKER => ("metadata", &mut metadata),
            CONTENT_MANIFEST_SIGNATURE_MARKER => ("signature", &mut signature),
            _ => return Err(ContentManifestError::DecodeFailed),
        };
        if target.is_some() {
            return Err(ContentManifestError::DuplicateEnvelopeSection { section });
        }
        *target = Some(read_content_manifest_section(
            input,
            &mut cursor,
            section,
            decode_limits,
        )?);
    }
    if !found_end_marker {
        return Err(ContentManifestError::TruncatedEnvelope {
            field: "end marker",
        });
    }
    let payload =
        payload.ok_or(ContentManifestError::MissingEnvelopeSection { section: "payload" })?;
    let metadata = metadata.ok_or(ContentManifestError::MissingEnvelopeSection {
        section: "metadata",
    })?;
    let signature = signature.ok_or(ContentManifestError::MissingEnvelopeSection {
        section: "signature",
    })?;
    let trailing = input
        .len()
        .checked_sub(cursor)
        .ok_or(ContentManifestError::ArithmeticOverflow)?;
    if trailing != 0 {
        return Err(ContentManifestError::EnvelopeTrailingBytes {
            count: u64::try_from(trailing).map_err(|_| ContentManifestError::ArithmeticOverflow)?,
        });
    }

    decode_content_manifest_parts(
        identity,
        metadata,
        payload,
        signature,
        decode_limits,
        limits,
        depot_key,
    )
}

/// Decodes independently bounded metadata, payload, and signature protobuf sections and validates
/// their shared control-plane identity.
pub fn decode_content_manifest_parts(
    identity: ContentManifestIdentity,
    metadata_bytes: &[u8],
    payload_bytes: &[u8],
    signature_bytes: &[u8],
    decode_limits: ContentManifestDecodeLimits,
    limits: ContentManifestLimits,
    depot_key: Option<&[u8]>,
) -> Result<StructurallyValidatedContentManifest, ContentManifestError> {
    validate_content_manifest_limits(limits)?;
    let proto_limits = decode_limits.to_proto_limits(limits)?;
    let encoded_bytes = metadata_bytes
        .len()
        .checked_add(payload_bytes.len())
        .and_then(|length| length.checked_add(signature_bytes.len()))
        .ok_or(ContentManifestError::ArithmeticOverflow)?;
    if u64::try_from(encoded_bytes).map_err(|_| ContentManifestError::ArithmeticOverflow)?
        > limits.max_encoded_bytes
    {
        return Err(ContentManifestError::SizeLimitExceeded {
            kind: SizeKind::Manifest,
            requested: u64::try_from(encoded_bytes)
                .map_err(|_| ContentManifestError::ArithmeticOverflow)?,
            limit: limits.max_encoded_bytes,
        });
    }
    let payload_memory = sc_proto::estimate_manifest_decoded_bytes_strict(
        payload_bytes,
        proto_limits,
        limits.max_files,
        limits.max_chunks_per_file,
        limits.max_path_bytes,
        limits.max_total_chunks,
    )
    .map_err(map_content_manifest_decode_error)?;
    let signature_memory = u64::try_from(signature_bytes.len())
        .map_err(|_| ContentManifestError::ArithmeticOverflow)?
        .checked_mul(4)
        .ok_or(ContentManifestError::ArithmeticOverflow)?;
    let metadata_memory = u64::try_from(metadata_bytes.len())
        .map_err(|_| ContentManifestError::ArithmeticOverflow)?
        .checked_mul(2)
        .ok_or(ContentManifestError::ArithmeticOverflow)?;
    let decoded_memory = payload_memory
        .checked_add(signature_memory)
        .and_then(|value| value.checked_add(metadata_memory))
        .ok_or(ContentManifestError::ArithmeticOverflow)?;
    if decoded_memory > decode_limits.max_decoded_memory_estimate {
        return Err(ContentManifestError::DecodedMemoryEstimateExceeded {
            requested: decoded_memory,
            limit: decode_limits.max_decoded_memory_estimate,
        });
    }
    let mut metadata = content_manifest_metadata_from_wire(
        WireContentManifestMetadata::decode(metadata_bytes, proto_limits)
            .map_err(map_content_manifest_decode_error)?,
    );
    let payload = try_content_manifest_payload_from_wire({
        let mut wire = WireContentManifestPayload::decode_with_manifest_limits_and_memory_strict(
            payload_bytes,
            proto_limits,
            limits.max_files,
            limits.max_chunks_per_file,
            limits.max_path_bytes,
            limits.max_total_chunks,
            decode_limits.max_decoded_memory_estimate,
        )
        .map_err(map_content_manifest_decode_error)?;
        decrypt_manifest_payload_names(&mut metadata, &mut wire, depot_key)?;
        wire
    })?;
    let signature = content_manifest_signature_from_wire(
        WireContentManifestSignature::decode_with_signature_limit_and_memory(
            signature_bytes,
            proto_limits,
            limits.max_signature_bytes,
            decode_limits.max_decoded_memory_estimate,
        )
        .map_err(map_content_manifest_decode_error)?,
    );
    validate_content_manifest(identity, &metadata, &payload, &signature, limits)
}

/// Decrypts the names a payload holds when the manifest declares them encrypted.
///
/// Returns how many names were decrypted. With no key the declaration is left for validation to reject,
/// so the model never silently accepts ciphertext as a path.
fn decrypt_manifest_payload_names(
    metadata: &mut ContentManifestMetadata,
    payload: &mut WireContentManifestPayload,
    depot_key: Option<&[u8]>,
) -> Result<u32, ContentManifestError> {
    if metadata.filenames_encrypted != Some(true) {
        return Ok(0);
    }
    let Some(key) = depot_key else {
        return Ok(0);
    };
    let decrypted = filename::decrypt_payload_filenames(payload, key)
        .map_err(ContentManifestError::FilenameDecryption)?;
    metadata.filenames_encrypted = Some(false);
    Ok(decrypted)
}

/// What one downloaded manifest yielded. Counts, identities and lengths only; no content, no secrets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadedManifestSummary {
    /// Bytes of the manifest entry inside the container.
    pub manifest_bytes: u64,
    pub app_id: u64,
    pub depot_id: u64,
    pub manifest_id: u64,
    /// Length of the signature section. It is recorded, never verified.
    pub signature_bytes: u64,
    /// Whether the validated model still holds encrypted names. False once a key decrypted them.
    pub filenames_encrypted: bool,
    /// Whether a Depot key was supplied for this parse.
    pub key_supplied: bool,
    pub files: u32,
    pub chunks: u32,
    /// Chunks that carry a CRC, so a download can check what it received.
    pub chunks_with_crc: u32,
    /// Chunks whose CRC is absent or zero, which cannot be checked at all.
    pub chunks_without_crc: u32,
}

/// How a manifest's per-chunk checksums compare with the bytes a caller supplies for those chunks.
///
/// Only counts are produced: no chunk byte, checksum or path leaves a verification call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ChunkChecksumCounts {
    /// Chunks whose supplied bytes matched the checksum the manifest states.
    pub matched: u32,
    /// Chunks whose supplied bytes did not match it.
    pub mismatched: u32,
    /// Chunks whose checksum is absent or zero, so no comparison is possible.
    pub absent: u32,
    /// Chunks that state a checksum but whose bytes the caller did not supply.
    pub missing: u32,
}

impl ChunkChecksumCounts {
    /// Every chunk this report covers.
    pub const fn total(&self) -> u32 {
        self.matched
            .saturating_add(self.mismatched)
            .saturating_add(self.absent)
            .saturating_add(self.missing)
    }
}

/// Steam's Adler-32 variant, which is the checksum a manifest chunk states for its **decompressed**
/// payload.
///
/// The reference hashes the decompressed bytes with this function after decrypting and decompressing them
/// (`DepotChunk.Process`), which is why a chunk checksum cannot be compared against the bytes as fetched.
pub fn chunk_checksum(payload: &[u8]) -> u32 {
    adler32_checksum(payload)
}

/// The checksum a manifest chunk states for its bytes.
///
/// This is the same function `verify_chunk_checksums` compares against, exposed so a caller that holds
/// bytes and an expected checksum but no decoded manifest compares them with one rule instead of two.
pub fn chunk_crc32(bytes: &[u8]) -> u32 {
    crc32(bytes)
}

/// Compares checksum/byte pairs. A pair with no checksum, or a zero checksum, is counted as absent so a
/// caller cannot mistake "nothing to check" for "checked and equal".
fn count_chunk_checksums<'a, I>(chunks: I) -> ChunkChecksumCounts
where
    I: IntoIterator<Item = (Option<u32>, Option<&'a [u8]>)>,
{
    let mut counts = ChunkChecksumCounts::default();
    for (expected, bytes) in chunks {
        match (expected.filter(|value| *value != 0), bytes) {
            (None, _) => counts.absent = counts.absent.saturating_add(1),
            (Some(_), None) => counts.missing = counts.missing.saturating_add(1),
            (Some(expected), Some(bytes)) => {
                // A manifest chunk's checksum is Steam's Adler-32 over the decompressed payload, not a CRC-32.
                if chunk_checksum(bytes) == expected {
                    counts.matched = counts.matched.saturating_add(1);
                } else {
                    counts.mismatched = counts.mismatched.saturating_add(1);
                }
            }
        }
    }
    counts
}

/// Verifies the chunk checksums a decoded manifest states against the bytes supplied for those chunks.
///
/// `chunk_bytes` yields one entry per manifest chunk, in manifest order, and `None` means those bytes are
/// not available yet: such a chunk is reported as missing rather than as a mismatch, and a chunk whose
/// checksum is absent or zero is reported as absent. The result is counts only.
pub fn verify_chunk_checksums<'a, I>(
    manifest: &StructurallyValidatedContentManifest,
    chunk_bytes: I,
) -> ChunkChecksumCounts
where
    I: IntoIterator<Item = Option<&'a [u8]>>,
{
    let mut supplied = chunk_bytes.into_iter();
    let chunks = manifest
        .files()
        .iter()
        .flat_map(|file| file.chunks().iter())
        .map(|chunk| (Some(chunk.crc()), supplied.next().flatten()));
    count_chunk_checksums(chunks)
}

/// A short, redaction-safe descriptor of why a downloaded manifest was rejected.
///
/// It names the stage and a reason word only: no path, byte, size or field value from the document appears
/// in it, which is what lets a live probe report why a real container was refused.
pub fn downloaded_manifest_rejection(error: &DownloadedManifestError) -> &'static str {
    match error {
        DownloadedManifestError::Container(inner) => match inner {
            ManifestContainerError::InvalidZip(reason) => reason,
            ManifestContainerError::UnexpectedEntryCount { .. } => "container_entry_count",
            ManifestContainerError::EntryLimitExceeded { .. } => "container_entry_limit",
            ManifestContainerError::ContainerLimitExceeded { .. } => "container_size_limit",
            ManifestContainerError::ZipCrcMismatch { .. } => "container_crc",
            ManifestContainerError::ArithmeticOverflow => "container_overflow",
            ManifestContainerError::UnsupportedMethod(_) => "container_method",
        },
        DownloadedManifestError::Manifest(inner) => match inner {
            ContentManifestError::InvalidLimits => "manifest_limits",
            ContentManifestError::InvalidDecodeLimits => "manifest_decode_limits",
            ContentManifestError::DecodeFailed => "manifest_decode",
            ContentManifestError::AllocationFailed => "manifest_allocation",
            ContentManifestError::DecodedMemoryEstimateExceeded { .. } => "manifest_memory",
            ContentManifestError::MissingMetadata(reason) => reason,
            ContentManifestError::MissingSignature => "manifest_signature_missing",
            ContentManifestError::FilenameDecryption(inner) => match inner {
                FilenameDecryptError::InvalidKeyLength => "manifest_filename_key",
                FilenameDecryptError::TooShort => "manifest_filename_too_short",
                FilenameDecryptError::NotBlockAligned => "manifest_filename_alignment",
                FilenameDecryptError::TooLong => "manifest_filename_too_long",
                FilenameDecryptError::InvalidPadding => "manifest_filename_padding",
                FilenameDecryptError::InvalidUtf8 => "manifest_filename_utf8",
                FilenameDecryptError::DecodedTooLong => "manifest_filename_decoded_too_long",
                FilenameDecryptError::InvalidBase64(_) => "manifest_filename_base64",
            },
            ContentManifestError::IdentityMismatch(reason) => reason,
            ContentManifestError::FilenamesEncrypted => "manifest_filenames_encrypted",
            ContentManifestError::TooManyFiles { .. } => "manifest_too_many_files",
            ContentManifestError::TooManyChunks { .. } => "manifest_too_many_chunks",
            ContentManifestError::TooManyTotalChunks { .. } => "manifest_too_many_total_chunks",
            ContentManifestError::MissingFilename { .. } => "manifest_missing_filename",
            ContentManifestError::MissingFileSize { .. } => "manifest_missing_file_size",
            ContentManifestError::InvalidPath { .. } => "manifest_invalid_path",
            ContentManifestError::PathCollision { .. } => "manifest_path_collision",
            ContentManifestError::InvalidHash { .. } => "manifest_invalid_hash",
            ContentManifestError::NonPortablePath { .. } => "manifest_non_portable_path",
            ContentManifestError::UnsupportedLinkTarget { .. } => "manifest_link_target",
            ContentManifestError::MissingChunkField { .. } => "manifest_missing_chunk_field",
            ContentManifestError::InvalidChunkId { .. } => "manifest_invalid_chunk_id",
            ContentManifestError::InvalidChunkLayout { reason, .. } => reason,
            ContentManifestError::SizeLimitExceeded { .. } => "manifest_size_limit",
            ContentManifestError::MetadataMismatch { .. } => "manifest_metadata_mismatch",
            ContentManifestError::UniqueChunkCountMismatch { .. } => "manifest_unique_chunk_count",
            // The envelope's own structural refusals. Naming each one separately is what lets a reading tell
            // "this was not the envelope shape at all" from "one section was too long" without any byte of the
            // document, so a single generic word would erase the distinction the reader needs.
            ContentManifestError::DuplicateEnvelopeSection { .. } => "manifest_envelope_duplicate",
            ContentManifestError::MissingEnvelopeSection { .. } => "manifest_envelope_missing",
            ContentManifestError::TruncatedEnvelope { .. } => "manifest_envelope_truncated",
            ContentManifestError::EnvelopeSectionTooLarge { .. } => {
                "manifest_envelope_section_size"
            }
            ContentManifestError::EnvelopeTrailingBytes { .. } => "manifest_envelope_trailing",
            ContentManifestError::ArithmeticOverflow => "manifest_overflow",
        },
    }
}

/// A downloaded manifest that could not be read.
#[derive(Debug, Eq, PartialEq)]
pub enum DownloadedManifestError {
    /// The container was not the single-entry ZIP the CDN serves.
    Container(ManifestContainerError),
    /// The manifest itself was rejected by the envelope decoder or the structural preflight.
    Manifest(ContentManifestError),
}

impl fmt::Display for DownloadedManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Container(error) => write!(formatter, "manifest container rejected: {error}"),
            Self::Manifest(error) => write!(formatter, "manifest rejected: {error}"),
        }
    }
}

impl From<ManifestContainerError> for DownloadedManifestError {
    fn from(error: ManifestContainerError) -> Self {
        Self::Container(error)
    }
}

impl From<ContentManifestError> for DownloadedManifestError {
    fn from(error: ContentManifestError) -> Self {
        Self::Manifest(error)
    }
}

/// Reads one downloaded manifest: ZIP container, envelope, decryption and the structural preflight.
///
/// This is the whole data-plane read path with nothing left to interpret. The Depot key is optional: with
/// it, a manifest whose metadata declares encrypted filenames has those names decrypted before the
/// model's path constructor sees them; without it the previous rejection stands. The returned summary
/// carries identities, counts, and the signature length - the signature is recorded, never verified.
pub fn parse_downloaded_manifest(
    identity: ContentManifestIdentity,
    container: &[u8],
    container_limits: ManifestContainerLimits,
    decode_limits: ContentManifestDecodeLimits,
    limits: ContentManifestLimits,
    depot_key: Option<&[u8]>,
) -> Result<DownloadedManifestSummary, DownloadedManifestError> {
    let manifest = extract_manifest_container(container, container_limits)?;
    let validated = decode_content_manifest_envelope_with_key(
        identity,
        &manifest,
        decode_limits,
        limits,
        depot_key,
    )?;
    let mut chunks = 0_u32;
    let mut chunks_with_crc = 0_u32;
    for file in validated.files() {
        chunks = chunks.saturating_add(u32::try_from(file.chunks().len()).unwrap_or(u32::MAX));
        for chunk in file.chunks() {
            if chunk.crc() != 0 {
                chunks_with_crc = chunks_with_crc.saturating_add(1);
            }
        }
    }
    let chunks_without_crc = chunks.saturating_sub(chunks_with_crc);
    Ok(DownloadedManifestSummary {
        manifest_bytes: u64::try_from(manifest.len()).unwrap_or(u64::MAX),
        app_id: validated.app_id().get(),
        depot_id: validated.depot_id().get(),
        manifest_id: validated.manifest_id().get(),
        signature_bytes: u64::try_from(validated.signature().len()).unwrap_or(u64::MAX),
        filenames_encrypted: validated.filenames_encrypted(),
        key_supplied: depot_key.is_some(),
        files: u32::try_from(validated.files().len()).unwrap_or(u32::MAX),
        chunks,
        chunks_with_crc,
        chunks_without_crc,
    })
}

fn map_content_manifest_decode_error(error: ProtoError) -> ContentManifestError {
    match error {
        ProtoError::DecodedMemoryEstimateExceeded { requested, limit } => {
            ContentManifestError::DecodedMemoryEstimateExceeded { requested, limit }
        }
        _ => ContentManifestError::DecodeFailed,
    }
}

fn read_content_manifest_section<'a>(
    input: &'a [u8],
    cursor: &mut usize,
    section: &'static str,
    decode_limits: ContentManifestDecodeLimits,
) -> Result<&'a [u8], ContentManifestError> {
    let length = u64::from(read_content_manifest_envelope_u32(
        input,
        cursor,
        "section length",
    )?);
    if length > decode_limits.max_message_bytes {
        return Err(ContentManifestError::EnvelopeSectionTooLarge {
            section,
            length,
            limit: decode_limits.max_message_bytes,
        });
    }
    let length = usize::try_from(length).map_err(|_| ContentManifestError::ArithmeticOverflow)?;
    let end = cursor
        .checked_add(length)
        .ok_or(ContentManifestError::ArithmeticOverflow)?;
    let section_bytes = input
        .get(*cursor..end)
        .ok_or(ContentManifestError::TruncatedEnvelope {
            field: "section bytes",
        })?;
    *cursor = end;
    Ok(section_bytes)
}

fn read_content_manifest_envelope_u32(
    input: &[u8],
    cursor: &mut usize,
    field: &'static str,
) -> Result<u32, ContentManifestError> {
    let end = cursor
        .checked_add(4)
        .ok_or(ContentManifestError::ArithmeticOverflow)?;
    let bytes = input
        .get(*cursor..end)
        .ok_or(ContentManifestError::TruncatedEnvelope { field })?;
    *cursor = end;
    Ok(u32::from_le_bytes(
        bytes
            .try_into()
            .map_err(|_| ContentManifestError::ArithmeticOverflow)?,
    ))
}

fn optional_hash(
    value: Option<&[u8]>,
    file: u64,
    field: &'static str,
) -> Result<Option<[u8; 20]>, ContentManifestError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.len() != 20 {
        return Err(ContentManifestError::InvalidHash { file, field });
    }
    let mut output = [0_u8; 20];
    output.copy_from_slice(value);
    Ok(Some(output))
}

fn portable_path_key(path: &RelativePath) -> Result<String, ContentManifestError> {
    let mut key = String::new();
    for character in path.as_str().chars() {
        for lower in character.to_lowercase() {
            key.try_reserve(lower.len_utf8())
                .map_err(|_| ContentManifestError::AllocationFailed)?;
            key.push(lower);
        }
    }
    Ok(key)
}

fn portable_path_key_for_manifest(path: &RelativePath) -> Result<String, ManifestError> {
    let mut key = String::new();
    for character in path.as_str().chars() {
        for lower in character.to_lowercase() {
            key.try_reserve(lower.len_utf8())
                .map_err(|_| ManifestError::AllocationFailed)?;
            key.push(lower);
        }
    }
    Ok(key)
}

/// Which manifest byte budget was exceeded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SizeKind {
    Manifest,
    Compressed,
    Uncompressed,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge { actual, limit } => {
                write!(
                    formatter,
                    "manifest input is {actual} bytes, limit is {limit}"
                )
            }
            Self::Truncated { field } => write!(formatter, "manifest is truncated at {field}"),
            Self::InvalidMagic => formatter.write_str("invalid SCMF magic"),
            Self::UnsupportedVersion { version } => {
                write!(formatter, "unsupported SCMF version {version}")
            }
            Self::NonZeroFlags { flags } => write!(formatter, "reserved SCMF flags are {flags:#x}"),
            Self::InvalidUtf8 => formatter.write_str("manifest path is not UTF-8"),
            Self::UnsafePath(error) => write!(formatter, "unsafe manifest path: {error}"),
            Self::PathTooLong { length, limit } => {
                write!(formatter, "path is {length} bytes, limit is {limit}")
            }
            Self::TooManyFiles { count, limit } => {
                write!(formatter, "manifest has {count} files, limit is {limit}")
            }
            Self::TooManyChunks { count, limit } => {
                write!(formatter, "file has {count} chunks, limit is {limit}")
            }
            Self::UnknownCompression { tag } => write!(formatter, "unknown compression tag {tag}"),
            Self::NonZeroReserved => formatter.write_str("reserved manifest bytes are non-zero"),
            Self::ArithmeticOverflow => formatter.write_str("manifest size arithmetic overflowed"),
            Self::SizeLimitExceeded {
                kind,
                requested,
                limit,
            } => write!(formatter, "{kind:?} size {requested} exceeds limit {limit}"),
            Self::InvalidChunkLayout { file, chunk } => {
                write!(formatter, "invalid layout at file {file}, chunk {chunk}")
            }
            Self::DuplicatePath => formatter.write_str("manifest contains a duplicate path"),
            Self::PathCollision => formatter
                .write_str("manifest contains paths that collide on a case-insensitive filesystem"),
            Self::AllocationFailed => formatter.write_str("manifest allocation failed"),
            Self::TrailingBytes { count } => {
                write!(formatter, "manifest has {count} trailing bytes")
            }
        }
    }
}

impl std::error::Error for ManifestError {}

/// Parses a bounded synthetic SCMF manifest with default limits.
pub fn parse_manifest(input: &[u8]) -> Result<DepotManifest, ManifestError> {
    parse_manifest_with_limits(input, ManifestLimits::default())
}

/// Alias naming the synthetic container explicitly.
pub fn parse_scmf(input: &[u8]) -> Result<DepotManifest, ManifestError> {
    parse_manifest(input)
}

/// Parses a bounded synthetic SCMF manifest.
pub fn parse_manifest_with_limits(
    input: &[u8],
    limits: ManifestLimits,
) -> Result<DepotManifest, ManifestError> {
    let input_len = u64::try_from(input.len()).map_err(|_| ManifestError::ArithmeticOverflow)?;
    if input_len > limits.max_manifest_bytes {
        return Err(ManifestError::InputTooLarge {
            actual: input_len,
            limit: limits.max_manifest_bytes,
        });
    }

    let mut reader = Reader::new(input);
    if reader.take(4, "magic")? != SCMF_MAGIC {
        return Err(ManifestError::InvalidMagic);
    }
    let version = reader.u16("version")?;
    if version != SCMF_VERSION {
        return Err(ManifestError::UnsupportedVersion { version });
    }
    let flags = reader.u16("flags")?;
    if flags != 0 {
        return Err(ManifestError::NonZeroFlags { flags });
    }

    let app_id = sc_types::AppId::new(reader.u64("app id")?);
    let depot_id = sc_types::DepotId::new(reader.u64("depot id")?);
    let manifest_id = sc_types::ManifestId::new(reader.u64("manifest id")?);
    let file_count = reader.u32("file count")?;
    check_count(
        u64::from(file_count),
        u64::from(limits.max_files),
        |count, limit| ManifestError::TooManyFiles { count, limit },
    )?;

    let mut files = Vec::new();
    let mut paths = HashSet::new();
    let mut portable_paths = HashSet::new();
    let mut total_compressed = 0_u64;
    let mut total_uncompressed = 0_u64;
    for file_index in 0..file_count {
        let path_len = reader.u16("path length")?;
        if u64::from(path_len) > u64::from(limits.max_path_bytes) {
            return Err(ManifestError::PathTooLong {
                length: u64::from(path_len),
                limit: u64::from(limits.max_path_bytes),
            });
        }
        let path_bytes = reader.take(usize::from(path_len), "path")?;
        let path_text = std::str::from_utf8(path_bytes).map_err(|_| ManifestError::InvalidUtf8)?;
        let path = normalize_filename(path_text).map_err(|error| match error {
            DepotError::UnsafePath(error) => ManifestError::UnsafePath(error),
            _ => ManifestError::InvalidUtf8,
        })?;
        if !paths.insert(path.clone()) {
            return Err(ManifestError::DuplicatePath);
        }
        let portable_path = portable_path_key_for_manifest(&path)?;
        if !portable_paths.insert(portable_path) {
            return Err(ManifestError::PathCollision);
        }
        let file_flags = reader.u32("file flags")?;
        let file_size = reader.u64("file size")?;
        let chunk_count = reader.u32("chunk count")?;
        check_count(
            u64::from(chunk_count),
            u64::from(limits.max_chunks_per_file),
            |count, limit| ManifestError::TooManyChunks { count, limit },
        )?;

        let mut chunks = Vec::new();
        let mut expected_offset = 0_u64;
        for chunk_index in 0..chunk_count {
            let mut id = [0_u8; ChunkId::LEN];
            id.copy_from_slice(reader.take(ChunkId::LEN, "chunk id")?);
            let offset = reader.u64("chunk offset")?;
            let compressed_size = reader.u64("compressed size")?;
            let uncompressed_size = reader.u64("uncompressed size")?;
            let checksum = reader.u32("checksum")?;
            let compression_tag = reader.u8("compression")?;
            let reserved = reader.take(3, "chunk reserved bytes")?;
            if reserved != [0, 0, 0] {
                return Err(ManifestError::NonZeroReserved);
            }
            let compression = ChunkCompression::from_wire_tag(compression_tag).ok_or(
                ManifestError::UnknownCompression {
                    tag: compression_tag,
                },
            )?;
            let end = offset
                .checked_add(uncompressed_size)
                .ok_or(ManifestError::ArithmeticOverflow)?;
            if offset != expected_offset
                || end > file_size
                || compressed_size == 0
                || uncompressed_size == 0
            {
                return Err(ManifestError::InvalidChunkLayout {
                    file: file_index,
                    chunk: chunk_index,
                });
            }
            expected_offset = end;
            total_compressed = total_compressed
                .checked_add(compressed_size)
                .ok_or(ManifestError::ArithmeticOverflow)?;
            total_uncompressed = total_uncompressed
                .checked_add(uncompressed_size)
                .ok_or(ManifestError::ArithmeticOverflow)?;
            check_size(
                total_compressed,
                limits.max_total_compressed_bytes,
                SizeKind::Compressed,
            )?;
            check_size(
                total_uncompressed,
                limits.max_total_uncompressed_bytes,
                SizeKind::Uncompressed,
            )?;
            chunks.push(ManifestChunk {
                id: ChunkId::from_bytes(id),
                offset,
                compressed_size,
                uncompressed_size,
                checksum,
                compression,
            });
        }
        if expected_offset != file_size {
            return Err(ManifestError::InvalidChunkLayout {
                file: file_index,
                chunk: chunk_count,
            });
        }
        files.push(ManifestFile {
            path,
            size: file_size,
            flags: file_flags,
            chunks,
        });
    }

    let remaining =
        u64::try_from(reader.remaining()).map_err(|_| ManifestError::ArithmeticOverflow)?;
    if remaining != 0 {
        return Err(ManifestError::TrailingBytes { count: remaining });
    }
    Ok(DepotManifest::new(app_id, depot_id, manifest_id, files))
}

/// Parses a synthetic SCMF manifest with caller-provided bounds.
pub fn parse_scmf_with_limits(
    input: &[u8],
    limits: ManifestLimits,
) -> Result<DepotManifest, ManifestError> {
    parse_manifest_with_limits(input, limits)
}

/// Encodes an SCMF manifest with default bounds.
pub fn encode_manifest(manifest: &DepotManifest) -> Result<Vec<u8>, ManifestError> {
    encode_manifest_with_limits(manifest, ManifestLimits::default())
}

/// Alias naming the synthetic container explicitly.
pub fn encode_scmf(manifest: &DepotManifest) -> Result<Vec<u8>, ManifestError> {
    encode_manifest(manifest)
}

/// Encodes an SCMF manifest while applying the same limits as the parser.
pub fn encode_manifest_with_limits(
    manifest: &DepotManifest,
    limits: ManifestLimits,
) -> Result<Vec<u8>, ManifestError> {
    check_count(
        u64::try_from(manifest.files.len()).map_err(|_| ManifestError::ArithmeticOverflow)?,
        u64::from(limits.max_files),
        |count, limit| ManifestError::TooManyFiles { count, limit },
    )?;
    let mut output = Vec::new();
    append_manifest_bytes(&mut output, &SCMF_MAGIC, limits.max_manifest_bytes)?;
    append_manifest_bytes(
        &mut output,
        &SCMF_VERSION.to_le_bytes(),
        limits.max_manifest_bytes,
    )?;
    append_manifest_bytes(&mut output, &0_u16.to_le_bytes(), limits.max_manifest_bytes)?;
    append_manifest_bytes(
        &mut output,
        &manifest.app_id.get().to_le_bytes(),
        limits.max_manifest_bytes,
    )?;
    append_manifest_bytes(
        &mut output,
        &manifest.depot_id.get().to_le_bytes(),
        limits.max_manifest_bytes,
    )?;
    append_manifest_bytes(
        &mut output,
        &manifest.manifest_id.get().to_le_bytes(),
        limits.max_manifest_bytes,
    )?;
    let file_count =
        u32::try_from(manifest.files.len()).map_err(|_| ManifestError::ArithmeticOverflow)?;
    append_manifest_bytes(
        &mut output,
        &file_count.to_le_bytes(),
        limits.max_manifest_bytes,
    )?;
    let mut total_compressed = 0_u64;
    let mut total_uncompressed = 0_u64;
    let mut paths = HashSet::new();
    let mut portable_paths = HashSet::new();
    for (file_index, file) in manifest.files.iter().enumerate() {
        let file_index =
            u32::try_from(file_index).map_err(|_| ManifestError::ArithmeticOverflow)?;
        let path = file.path.as_str().as_bytes();
        let path_length =
            u64::try_from(path.len()).map_err(|_| ManifestError::ArithmeticOverflow)?;
        if path_length > u64::from(limits.max_path_bytes) {
            return Err(ManifestError::PathTooLong {
                length: path_length,
                limit: u64::from(limits.max_path_bytes),
            });
        }
        let path_len = u16::try_from(path.len()).map_err(|_| ManifestError::ArithmeticOverflow)?;
        let normalized = normalize_filename(path).map_err(|error| match error {
            DepotError::UnsafePath(error) => ManifestError::UnsafePath(error),
            _ => ManifestError::InvalidUtf8,
        })?;
        if normalized != file.path {
            return Err(ManifestError::UnsafePath(
                RelativePathError::InvalidCharacter,
            ));
        }
        if !paths.insert(file.path.clone()) {
            return Err(ManifestError::DuplicatePath);
        }
        let portable_path = portable_path_key_for_manifest(&file.path)?;
        if !portable_paths.insert(portable_path) {
            return Err(ManifestError::PathCollision);
        }
        let chunk_count =
            u32::try_from(file.chunks.len()).map_err(|_| ManifestError::ArithmeticOverflow)?;
        check_count(
            u64::from(chunk_count),
            u64::from(limits.max_chunks_per_file),
            |count, limit| ManifestError::TooManyChunks { count, limit },
        )?;
        validate_file_layout(file, file_index)?;

        push_u16(&mut output, path_len, limits.max_manifest_bytes)?;
        append_manifest_bytes(&mut output, path, limits.max_manifest_bytes)?;
        append_manifest_bytes(
            &mut output,
            &file.flags.to_le_bytes(),
            limits.max_manifest_bytes,
        )?;
        append_manifest_bytes(
            &mut output,
            &file.size.to_le_bytes(),
            limits.max_manifest_bytes,
        )?;
        push_u32(&mut output, chunk_count, limits.max_manifest_bytes)?;
        for chunk in &file.chunks {
            append_manifest_bytes(&mut output, chunk.id.as_bytes(), limits.max_manifest_bytes)?;
            append_manifest_bytes(
                &mut output,
                &chunk.offset.to_le_bytes(),
                limits.max_manifest_bytes,
            )?;
            append_manifest_bytes(
                &mut output,
                &chunk.compressed_size.to_le_bytes(),
                limits.max_manifest_bytes,
            )?;
            append_manifest_bytes(
                &mut output,
                &chunk.uncompressed_size.to_le_bytes(),
                limits.max_manifest_bytes,
            )?;
            append_manifest_bytes(
                &mut output,
                &chunk.checksum.to_le_bytes(),
                limits.max_manifest_bytes,
            )?;
            append_manifest_bytes(
                &mut output,
                &[chunk.compression.wire_tag()],
                limits.max_manifest_bytes,
            )?;
            append_manifest_bytes(&mut output, &[0, 0, 0], limits.max_manifest_bytes)?;
            total_compressed = total_compressed
                .checked_add(chunk.compressed_size)
                .ok_or(ManifestError::ArithmeticOverflow)?;
            total_uncompressed = total_uncompressed
                .checked_add(chunk.uncompressed_size)
                .ok_or(ManifestError::ArithmeticOverflow)?;
        }
        check_size(
            total_compressed,
            limits.max_total_compressed_bytes,
            SizeKind::Compressed,
        )?;
        check_size(
            total_uncompressed,
            limits.max_total_uncompressed_bytes,
            SizeKind::Uncompressed,
        )?;
    }
    let output_len = u64::try_from(output.len()).map_err(|_| ManifestError::ArithmeticOverflow)?;
    check_size(output_len, limits.max_manifest_bytes, SizeKind::Manifest)?;
    Ok(output)
}

/// Encodes a synthetic SCMF manifest with caller-provided bounds.
pub fn encode_scmf_with_limits(
    manifest: &DepotManifest,
    limits: ManifestLimits,
) -> Result<Vec<u8>, ManifestError> {
    encode_manifest_with_limits(manifest, limits)
}

fn validate_file_layout(file: &ManifestFile, file_index: u32) -> Result<(), ManifestError> {
    let mut offset = 0_u64;
    for (chunk_index, chunk) in file.chunks.iter().enumerate() {
        let chunk_index =
            u32::try_from(chunk_index).map_err(|_| ManifestError::ArithmeticOverflow)?;
        if chunk.compressed_size == 0 || chunk.uncompressed_size == 0 || chunk.offset != offset {
            return Err(ManifestError::InvalidChunkLayout {
                file: file_index,
                chunk: chunk_index,
            });
        }
        offset = offset
            .checked_add(chunk.uncompressed_size)
            .ok_or(ManifestError::ArithmeticOverflow)?;
    }
    if offset != file.size {
        return Err(ManifestError::InvalidChunkLayout {
            file: file_index,
            chunk: u32::try_from(file.chunks.len())
                .map_err(|_| ManifestError::ArithmeticOverflow)?,
        });
    }
    Ok(())
}

fn check_count<E>(count: u64, limit: u64, error: impl FnOnce(u64, u64) -> E) -> Result<(), E> {
    if count > limit {
        Err(error(count, limit))
    } else {
        Ok(())
    }
}

fn check_size(value: u64, limit: u64, kind: SizeKind) -> Result<(), ManifestError> {
    if value > limit {
        Err(ManifestError::SizeLimitExceeded {
            kind,
            requested: value,
            limit,
        })
    } else {
        Ok(())
    }
}

fn push_u16(output: &mut Vec<u8>, value: u16, limit: u64) -> Result<(), ManifestError> {
    append_manifest_bytes(output, &value.to_le_bytes(), limit)
}

fn push_u32(output: &mut Vec<u8>, value: u32, limit: u64) -> Result<(), ManifestError> {
    append_manifest_bytes(output, &value.to_le_bytes(), limit)
}

fn append_manifest_bytes(
    output: &mut Vec<u8>,
    bytes: &[u8],
    limit: u64,
) -> Result<(), ManifestError> {
    let current = u64::try_from(output.len()).map_err(|_| ManifestError::ArithmeticOverflow)?;
    let requested = current
        .checked_add(u64::try_from(bytes.len()).map_err(|_| ManifestError::ArithmeticOverflow)?)
        .ok_or(ManifestError::ArithmeticOverflow)?;
    check_size(requested, limit, SizeKind::Manifest)?;
    output.extend_from_slice(bytes);
    Ok(())
}

struct Reader<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self { input, position: 0 }
    }

    fn remaining(&self) -> usize {
        self.input.len() - self.position
    }

    fn position(&self) -> usize {
        self.position
    }

    fn starts_with(&self, prefix: &[u8]) -> bool {
        self.input[self.position..].starts_with(prefix)
    }

    fn take(&mut self, length: usize, field: &'static str) -> Result<&'a [u8], ManifestError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or(ManifestError::ArithmeticOverflow)?;
        if end > self.input.len() {
            return Err(ManifestError::Truncated { field });
        }
        let value = &self.input[self.position..end];
        self.position = end;
        Ok(value)
    }

    fn u8(&mut self, field: &'static str) -> Result<u8, ManifestError> {
        Ok(self.take(1, field)?[0])
    }

    fn u16(&mut self, field: &'static str) -> Result<u16, ManifestError> {
        let mut value = [0_u8; 2];
        let length = value.len();
        value.copy_from_slice(self.take(length, field)?);
        Ok(u16::from_le_bytes(value))
    }

    fn u32(&mut self, field: &'static str) -> Result<u32, ManifestError> {
        let mut value = [0_u8; 4];
        let length = value.len();
        value.copy_from_slice(self.take(length, field)?);
        Ok(u32::from_le_bytes(value))
    }

    fn u64(&mut self, field: &'static str) -> Result<u64, ManifestError> {
        let mut value = [0_u8; 8];
        let length = value.len();
        value.copy_from_slice(self.take(length, field)?);
        Ok(u64::from_le_bytes(value))
    }
}

/// Normalizes a service-provided filename without consulting the host filesystem.
pub fn normalize_filename(value: impl AsRef<[u8]>) -> Result<RelativePath, DepotError> {
    let value = std::str::from_utf8(value.as_ref()).map_err(|_| DepotError::InvalidUtf8)?;
    RelativePath::new(value).map_err(DepotError::UnsafePath)
}

/// Calculates the Steam depot Adler-32 checksum for decoded bytes.
pub fn adler32_checksum(value: &[u8]) -> u32 {
    // Steam's manifest variant seeds both accumulators with zero rather than using the RFC
    // 1950 Adler-32 seed of one. Keep this implementation local so a standard Adler dependency
    // cannot silently change the wire-compatible checksum semantics.
    const BASE: u32 = 65_521;
    let mut s1 = 0_u32;
    let mut s2 = 0_u32;
    for byte in value {
        s1 = (s1 + u32::from(*byte)) % BASE;
        s2 = (s2 + s1) % BASE;
    }
    (s2 << 16) | s1
}

/// Decode bounds for one encoded chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodeLimits {
    pub max_compressed_bytes: u64,
    pub max_decompressed_bytes: u64,
    pub max_zstd_window_bytes: u64,
    pub max_lzma_dictionary_bytes: u64,
    pub max_zip_entries: u32,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_compressed_bytes: 64 * 1024 * 1024,
            max_decompressed_bytes: 256 * 1024 * 1024,
            max_zstd_window_bytes: 100 * 1024 * 1024,
            max_lzma_dictionary_bytes: 8 * 1024 * 1024,
            max_zip_entries: 1,
        }
    }
}

/// Chunk decode failures.  No error contains payload bytes or credentials.
#[derive(Debug, Eq, PartialEq)]
pub enum DepotError {
    InvalidUtf8,
    UnsafePath(RelativePathError),
    CompressedSizeMismatch {
        expected: u64,
        actual: u64,
    },
    CompressedLimitExceeded {
        requested: u64,
        limit: u64,
    },
    DecompressedLimitExceeded {
        requested: u64,
        limit: u64,
    },
    DecompressedSizeMismatch {
        expected: u64,
        actual: u64,
    },
    UnsupportedCompression(ChunkCompression),
    InvalidEncryption(&'static str),
    InvalidPadding,
    InvalidCompressionEnvelope {
        expected: &'static str,
    },
    CompressionFailure(&'static str),
    ChecksumMismatch {
        expected: u32,
        actual: u32,
    },
    InvalidZip(&'static str),
    ZipCrcMismatch {
        expected: u32,
        actual: u32,
    },
    ZipTooManyEntries {
        count: u64,
        limit: u64,
    },
    /// The caller cancelled this bounded decode before its payload could be admitted.
    Cancelled,
    ArithmeticOverflow,
}

impl fmt::Display for DepotError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8 => formatter.write_str("value is not UTF-8"),
            Self::UnsafePath(error) => write!(formatter, "unsafe path: {error}"),
            Self::CompressedSizeMismatch { expected, actual } => {
                write!(formatter, "encoded size is {actual}, expected {expected}")
            }
            Self::CompressedLimitExceeded { requested, limit } => {
                write!(formatter, "encoded size {requested} exceeds limit {limit}")
            }
            Self::DecompressedLimitExceeded { requested, limit } => {
                write!(
                    formatter,
                    "decoded size exceeds limit {limit} (at least {requested})"
                )
            }
            Self::DecompressedSizeMismatch { expected, actual } => {
                write!(formatter, "decoded size is {actual}, expected {expected}")
            }
            Self::UnsupportedCompression(compression) => {
                write!(formatter, "unsupported compression {compression:?}")
            }
            Self::InvalidEncryption(reason) => {
                write!(formatter, "invalid encryption envelope: {reason}")
            }
            Self::InvalidPadding => formatter.write_str("invalid PKCS#7 padding"),
            Self::InvalidCompressionEnvelope { expected } => {
                write!(formatter, "missing {expected} compression envelope")
            }
            Self::CompressionFailure(codec) => write!(formatter, "{codec} decompression failed"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(formatter, "Adler-32 is {actual:#x}, expected {expected:#x}")
            }
            Self::InvalidZip(reason) => write!(formatter, "invalid stored ZIP: {reason}"),
            Self::ZipCrcMismatch { expected, actual } => {
                write!(
                    formatter,
                    "ZIP CRC-32 is {actual:#x}, expected {expected:#x}"
                )
            }
            Self::ZipTooManyEntries { count, limit } => {
                write!(formatter, "ZIP has {count} entries, limit is {limit}")
            }
            Self::Cancelled => formatter.write_str("chunk decode was cancelled"),
            Self::ArithmeticOverflow => formatter.write_str("chunk arithmetic overflowed"),
        }
    }
}

impl std::error::Error for DepotError {}

impl From<ManifestError> for DepotError {
    fn from(error: ManifestError) -> Self {
        match error {
            ManifestError::UnsafePath(error) => Self::UnsafePath(error),
            ManifestError::InvalidUtf8 => Self::InvalidUtf8,
            _ => Self::InvalidZip("malformed ZIP metadata"),
        }
    }
}

/// Builds the download model from a validated real manifest.
///
/// The intermediate model deliberately records no compression: a real payload declares its own in its first
/// four decrypted bytes, which `decode_chunk_auto` reads. The download model requires a value, so every
/// chunk states `Stored` here as the placeholder that makes the decoder take the method from the payload.
/// Identities, paths, sizes, offsets and checksums cross unchanged, and each path is the one the
/// intermediate model already validated through the single path constructor.
pub fn validated_to_download_manifest(
    manifest: &StructurallyValidatedContentManifest,
) -> DepotManifest {
    let files = manifest
        .files()
        .iter()
        .map(|file| ManifestFile {
            path: file.filename().clone(),
            size: file.size(),
            flags: file.flags(),
            chunks: file
                .chunks()
                .iter()
                .map(|chunk| ManifestChunk {
                    id: chunk.id(),
                    offset: chunk.offset(),
                    compressed_size: chunk.size_compressed(),
                    uncompressed_size: chunk.size_original(),
                    checksum: chunk.crc(),
                    compression: ChunkCompression::Stored,
                })
                .collect(),
        })
        .collect();
    DepotManifest::new(
        manifest.app_id(),
        manifest.depot_id(),
        manifest.manifest_id(),
        files,
    )
}

/// Decodes and verifies a chunk payload, taking the method from the payload when the model states none.
///
/// A real depot manifest carries no compression at all - the payload declares it in its first four decrypted
/// bytes - while this model always has a value, so a caller that fills it from a real manifest states
/// `Stored` as a placeholder. This reads the payload in exactly that case and honours the model otherwise,
/// which keeps an SCMF manifest's stated method authoritative and lets a real manifest drive the same path.
pub fn decode_chunk_auto(
    payload: &[u8],
    metadata: &ManifestChunk,
    key: Option<&[u8; 32]>,
    limits: DecodeLimits,
) -> Result<Vec<u8>, DepotError> {
    if metadata.compression != ChunkCompression::Stored {
        return decode_chunk(payload, metadata, key, limits);
    }
    let actual_compressed =
        u64::try_from(payload.len()).map_err(|_| DepotError::ArithmeticOverflow)?;
    if actual_compressed != metadata.compressed_size {
        return Err(DepotError::CompressedSizeMismatch {
            expected: metadata.compressed_size,
            actual: actual_compressed,
        });
    }
    if actual_compressed > limits.max_compressed_bytes {
        return Err(DepotError::CompressedLimitExceeded {
            requested: actual_compressed,
            limit: limits.max_compressed_bytes,
        });
    }
    if metadata.uncompressed_size > limits.max_decompressed_bytes {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: metadata.uncompressed_size,
            limit: limits.max_decompressed_bytes,
        });
    }
    let decoded = match key {
        Some(key) => {
            let decrypted = decrypt_chunk(payload, key)?;
            match decrypted.as_slice() {
                [b'V', b'S', b'Z', b'a', ..] => {
                    decode_vzstd(&decrypted, metadata.uncompressed_size, limits)?
                }
                [b'V', b'Z', b'a', ..] => {
                    decode_vzip(&decrypted, metadata.uncompressed_size, limits)?
                }
                [b'P', b'K', 0x03, 0x04, ..] => {
                    decode_zip_stored(&decrypted, metadata.uncompressed_size, limits)?
                }
                _ => decode_stored(&decrypted, metadata.uncompressed_size, limits)?,
            }
        }
        None => match payload {
            [b'V', b'S', b'Z', b'a', ..] => {
                decode_vzstd(payload, metadata.uncompressed_size, limits)?
            }
            [b'V', b'Z', b'a', ..] => decode_vzip(payload, metadata.uncompressed_size, limits)?,
            [b'P', b'K', 0x03, 0x04, ..] => {
                decode_zip_stored(payload, metadata.uncompressed_size, limits)?
            }
            _ => decode_stored(payload, metadata.uncompressed_size, limits)?,
        },
    };
    let checksum = adler32_checksum(&decoded);
    if checksum != metadata.checksum {
        return Err(DepotError::ChecksumMismatch {
            expected: metadata.checksum,
            actual: checksum,
        });
    }
    Ok(decoded)
}

/// Decodes and verifies a chunk payload.
pub fn decode_chunk(
    payload: &[u8],
    metadata: &ManifestChunk,
    key: Option<&[u8; 32]>,
    limits: DecodeLimits,
) -> Result<Vec<u8>, DepotError> {
    let actual_compressed =
        u64::try_from(payload.len()).map_err(|_| DepotError::ArithmeticOverflow)?;
    if actual_compressed != metadata.compressed_size {
        return Err(DepotError::CompressedSizeMismatch {
            expected: metadata.compressed_size,
            actual: actual_compressed,
        });
    }
    if actual_compressed > limits.max_compressed_bytes {
        return Err(DepotError::CompressedLimitExceeded {
            requested: actual_compressed,
            limit: limits.max_compressed_bytes,
        });
    }
    if metadata.uncompressed_size > limits.max_decompressed_bytes {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: metadata.uncompressed_size,
            limit: limits.max_decompressed_bytes,
        });
    }
    let addressable_limit = u64::try_from(usize::MAX).unwrap_or(u64::MAX);
    if metadata.uncompressed_size > addressable_limit {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: metadata.uncompressed_size,
            limit: addressable_limit,
        });
    }

    let decrypted = match key {
        Some(key) => decrypt_chunk(payload, key)?,
        None => payload.to_vec(),
    };
    let decoded = match metadata.compression {
        ChunkCompression::Stored => decode_stored(&decrypted, metadata.uncompressed_size, limits)?,
        ChunkCompression::Vzstd => decode_vzstd(&decrypted, metadata.uncompressed_size, limits)?,
        ChunkCompression::Vzip => decode_vzip(&decrypted, metadata.uncompressed_size, limits)?,
        ChunkCompression::ZipStored => {
            decode_zip_stored(&decrypted, metadata.uncompressed_size, limits)?
        }
    };
    let checksum = adler32_checksum(&decoded);
    if checksum != metadata.checksum {
        return Err(DepotError::ChecksumMismatch {
            expected: metadata.checksum,
            actual: checksum,
        });
    }
    Ok(decoded)
}

/// Decodes a depot chunk whose compression the payload itself declares.
///
/// A real depot manifest carries no compression field, so the reference reads the method from the decrypted
/// payload's own first four bytes - `VSZa` for Zstandard, `VZa` for LZMA, `PK\x03\x04` for PKZIP
/// (`DepotChunk.Process` at SteamKit2 `9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4`) - and then hashes the
/// decompressed bytes with Steam's Adler-32. This mirrors that order; a payload with none of those magics
/// is treated as stored and must already be the stated length.
pub fn decode_self_describing_chunk(
    payload: &[u8],
    uncompressed_size: u64,
    checksum: u32,
    key: &[u8; 32],
    limits: DecodeLimits,
) -> Result<Vec<u8>, DepotError> {
    decode_self_describing_chunk_cancellable(
        payload,
        uncompressed_size,
        checksum,
        key,
        limits,
        &|| false,
    )
}

/// Decodes a depot chunk while observing a caller-owned cancellation signal between bounded crypto, decode, and
/// validation work units. Cancellation is control flow, not a content-corruption reading.
pub fn decode_self_describing_chunk_cancellable(
    payload: &[u8],
    uncompressed_size: u64,
    checksum: u32,
    key: &[u8; 32],
    limits: DecodeLimits,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    let decrypted = decrypt_chunk_cancellable(payload, key, is_cancelled)?;
    let decoded = match decrypted.as_slice() {
        [b'V', b'S', b'Z', b'a', ..] => {
            decode_vzstd_cancellable(&decrypted, uncompressed_size, limits, is_cancelled)?
        }
        [b'V', b'Z', b'a', ..] => {
            decode_vzip_cancellable(&decrypted, uncompressed_size, limits, is_cancelled)?
        }
        [b'P', b'K', 0x03, 0x04, ..] => {
            decode_zip_stored_cancellable(&decrypted, uncompressed_size, limits, is_cancelled)?
        }
        _ => decode_stored_cancellable(&decrypted, uncompressed_size, limits, is_cancelled)?,
    };
    let actual = adler32_checksum_cancellable(&decoded, is_cancelled)?;
    if actual != checksum {
        return Err(DepotError::ChecksumMismatch {
            expected: checksum,
            actual,
        });
    }
    Ok(decoded)
}

fn check_decode_cancelled(is_cancelled: &dyn Fn() -> bool) -> Result<(), DepotError> {
    if is_cancelled() {
        Err(DepotError::Cancelled)
    } else {
        Ok(())
    }
}

fn adler32_checksum_cancellable(
    value: &[u8],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<u32, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    const BASE: u32 = 65_521;
    let mut first = 0_u32;
    let mut second = 0_u32;
    for chunk in value.chunks(8 * 1024) {
        check_decode_cancelled(is_cancelled)?;
        for byte in chunk {
            first = (first + u32::from(*byte)) % BASE;
            second = (second + first) % BASE;
        }
    }
    check_decode_cancelled(is_cancelled)?;
    Ok((second << 16) | first)
}

fn decrypt_chunk(payload: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, DepotError> {
    decrypt_chunk_cancellable(payload, key, &|| false)
}

fn decrypt_chunk_cancellable(
    payload: &[u8],
    key: &[u8; 32],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    if payload.len() < 32 {
        return Err(DepotError::InvalidEncryption(
            "missing wrapped IV or ciphertext",
        ));
    }
    let wrapped_iv = &payload[..16];
    let ciphertext = &payload[16..];
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(DepotError::InvalidEncryption(
            "CBC ciphertext is not block aligned",
        ));
    }
    let cipher = Aes256::new_from_slice(key)
        .map_err(|_| DepotError::InvalidEncryption("invalid AES-256 key"))?;
    let mut iv = [0_u8; 16];
    iv.copy_from_slice(wrapped_iv);
    cipher.decrypt_block((&mut iv).into());

    let mut plaintext = Vec::with_capacity(ciphertext.len());
    let mut previous = iv;
    for work_unit in ciphertext.chunks(8 * 1024) {
        check_decode_cancelled(is_cancelled)?;
        for block_bytes in work_unit.chunks_exact(16) {
            let mut block = [0_u8; 16];
            block.copy_from_slice(block_bytes);
            cipher.decrypt_block((&mut block).into());
            for (byte, previous_byte) in block.iter_mut().zip(previous) {
                *byte ^= previous_byte;
            }
            plaintext.extend_from_slice(&block);
            previous.copy_from_slice(block_bytes);
        }
    }
    let padding = usize::from(*plaintext.last().ok_or(DepotError::InvalidPadding)?);
    if !(1..=16).contains(&padding) || padding > plaintext.len() {
        return Err(DepotError::InvalidPadding);
    }
    if !plaintext[plaintext.len() - padding..]
        .iter()
        .all(|byte| usize::from(*byte) == padding)
    {
        return Err(DepotError::InvalidPadding);
    }
    plaintext.truncate(plaintext.len() - padding);
    Ok(plaintext)
}

/// Decrypts an AES-256-ECB-wrapped-IV plus AES-256-CBC/PKCS#7 payload.
pub fn decrypt_chunk_payload(payload: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, DepotError> {
    decrypt_chunk(payload, key)
}

fn decode_stored(
    payload: &[u8],
    expected: u64,
    limits: DecodeLimits,
) -> Result<Vec<u8>, DepotError> {
    decode_stored_cancellable(payload, expected, limits, &|| false)
}

fn decode_stored_cancellable(
    payload: &[u8],
    expected: u64,
    limits: DecodeLimits,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    let length = u64::try_from(payload.len()).map_err(|_| DepotError::ArithmeticOverflow)?;
    if length > limits.max_decompressed_bytes {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: length,
            limit: limits.max_decompressed_bytes,
        });
    }
    if length != expected {
        return Err(DepotError::DecompressedSizeMismatch {
            expected,
            actual: length,
        });
    }
    Ok(payload.to_vec())
}

fn decode_vzstd(
    payload: &[u8],
    expected: u64,
    limits: DecodeLimits,
) -> Result<Vec<u8>, DepotError> {
    decode_vzstd_cancellable(payload, expected, limits, &|| false)
}

fn decode_vzstd_cancellable(
    payload: &[u8],
    expected: u64,
    limits: DecodeLimits,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    const HEADER_LENGTH: usize = 8;
    const FOOTER_LENGTH: usize = 15;
    if payload.len() < HEADER_LENGTH + FOOTER_LENGTH {
        return Err(DepotError::InvalidCompressionEnvelope { expected: "VSZa" });
    }
    if !payload.starts_with(b"VSZa") {
        return Err(DepotError::InvalidCompressionEnvelope { expected: "VSZa" });
    }
    let footer_start = payload
        .len()
        .checked_sub(FOOTER_LENGTH)
        .ok_or(DepotError::ArithmeticOverflow)?;
    if &payload[footer_start + 12..] != b"zsv" {
        return Err(DepotError::CompressionFailure("VZstd footer"));
    }
    let footer_size = u64::from(read_u32(&payload[footer_start + 4..footer_start + 8])?);
    if footer_size != expected {
        return Err(DepotError::DecompressedSizeMismatch {
            expected,
            actual: footer_size,
        });
    }
    let data = &payload[HEADER_LENGTH..footer_start];
    let mut header_cursor = Cursor::new(data);
    let (frame, _) = ruzstd::frame::read_frame_header(&mut header_cursor)
        .map_err(|_| DepotError::CompressionFailure("Zstandard header"))?;
    let window = frame
        .header
        .window_size()
        .map_err(|_| DepotError::CompressionFailure("Zstandard window"))?;
    if window > limits.max_zstd_window_bytes {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: window,
            limit: limits.max_zstd_window_bytes,
        });
    }
    let addressable_limit = u64::try_from(usize::MAX).unwrap_or(u64::MAX);
    if window > addressable_limit {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: window,
            limit: addressable_limit,
        });
    }
    if frame.header.frame_content_size() != 0 && frame.header.frame_content_size() != expected {
        return Err(DepotError::DecompressedSizeMismatch {
            expected,
            actual: frame.header.frame_content_size(),
        });
    }
    let mut decoder = ruzstd::StreamingDecoder::new(Cursor::new(data))
        .map_err(|_| DepotError::CompressionFailure("Zstandard header"))?;
    let output = read_limited_cancellable(
        &mut decoder,
        expected,
        limits.max_decompressed_bytes,
        "Zstandard",
        is_cancelled,
    )?;
    let (source, _) = decoder.into_parts();
    if source.position() != u64::try_from(data.len()).map_err(|_| DepotError::ArithmeticOverflow)? {
        return Err(DepotError::CompressionFailure("Zstandard trailing data"));
    }
    exact_output(output, expected)
}

fn decode_vzip(payload: &[u8], expected: u64, limits: DecodeLimits) -> Result<Vec<u8>, DepotError> {
    decode_vzip_cancellable(payload, expected, limits, &|| false)
}

fn decode_vzip_cancellable(
    payload: &[u8],
    expected: u64,
    limits: DecodeLimits,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    const HEADER_LENGTH: usize = 7;
    const FOOTER_LENGTH: usize = 10;
    const LZMA_PROPERTIES_LENGTH: usize = 5;
    if payload.len() < HEADER_LENGTH + LZMA_PROPERTIES_LENGTH + FOOTER_LENGTH {
        return Err(DepotError::InvalidCompressionEnvelope { expected: "VZa" });
    }
    if !payload.starts_with(b"VZa") {
        return Err(DepotError::InvalidCompressionEnvelope { expected: "VZa" });
    }
    let footer_start = payload
        .len()
        .checked_sub(FOOTER_LENGTH)
        .ok_or(DepotError::ArithmeticOverflow)?;
    if &payload[footer_start + 8..] != b"zv" {
        return Err(DepotError::CompressionFailure("VZip footer"));
    }
    let footer_size = u64::from(read_u32(&payload[footer_start + 4..footer_start + 8])?);
    if footer_size != expected {
        return Err(DepotError::DecompressedSizeMismatch {
            expected,
            actual: footer_size,
        });
    }
    let data = &payload[HEADER_LENGTH..footer_start];
    let dictionary_size = u64::from(read_u32(&data[1..5])?);
    if dictionary_size > limits.max_lzma_dictionary_bytes {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: dictionary_size,
            limit: limits.max_lzma_dictionary_bytes,
        });
    }
    let mut source = Cursor::new(data);
    let mut output = CancellableWriter::new(expected, limits.max_decompressed_bytes, is_cancelled);
    let memlimit = usize::try_from(limits.max_lzma_dictionary_bytes).unwrap_or(usize::MAX);
    let options = lzma_rs::decompress::Options {
        unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(expected)),
        memlimit: Some(memlimit),
        allow_incomplete: false,
    };
    let result = lzma_rs::lzma_decompress_with_options(&mut source, &mut output, &options);
    if result.is_err() {
        if is_cancelled() {
            return Err(DepotError::Cancelled);
        }
        if let Some(error) = output.inner.failure.take() {
            return Err(match error {
                DecodeWriteError::Limit { requested, limit } => {
                    DepotError::DecompressedLimitExceeded { requested, limit }
                }
                DecodeWriteError::Expected {
                    requested,
                    expected,
                } => DepotError::DecompressedSizeMismatch {
                    expected,
                    actual: requested,
                },
            });
        }
        return Err(DepotError::CompressionFailure("LZMA"));
    }
    if source.position() != u64::try_from(data.len()).map_err(|_| DepotError::ArithmeticOverflow)? {
        return Err(DepotError::CompressionFailure("LZMA trailing data"));
    }
    check_decode_cancelled(is_cancelled)?;
    exact_output(output.finish(), expected)
}

/// SHA-256 of the bytes one manifest fetch received, for the probe's receipt.
///
/// The digest is the only thing reported about the payload: the bytes themselves never leave the caller.
pub fn received_bytes_sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0_u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// Lowercase hexadecimal form of a digest, for redacted reporting.
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Bounds for one manifest container.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ManifestContainerLimits {
    /// Entries the container may hold. The reference asserts exactly one.
    pub max_entries: u32,
    /// Compressed bytes the container may hold.
    pub max_compressed_bytes: u64,
    /// Bytes one entry may expand to.
    pub max_entry_bytes: u64,
}

impl Default for ManifestContainerLimits {
    fn default() -> Self {
        Self {
            max_entries: 1,
            max_compressed_bytes: 64 * 1024 * 1024,
            max_entry_bytes: 64 * 1024 * 1024,
        }
    }
}

/// A rejected manifest container. No error carries payload bytes or credentials.
#[derive(Debug, Eq, PartialEq)]
pub enum ManifestContainerError {
    /// The archive structure was not the shape this reader accepts.
    InvalidZip(&'static str),
    /// The container did not hold exactly the accepted number of entries.
    UnexpectedEntryCount { count: u32, limit: u32 },
    /// One entry expanded past the accepted bound.
    EntryLimitExceeded { requested: u64, limit: u64 },
    /// The compressed container exceeded the accepted bound.
    ContainerLimitExceeded { requested: u64, limit: u64 },
    /// The entry's CRC did not match the received bytes.
    ZipCrcMismatch { expected: u32, actual: u32 },
    /// A size or offset did not fit the arithmetic.
    ArithmeticOverflow,
    /// The entry's compression method is not one this reader implements.
    UnsupportedMethod(u16),
}

impl fmt::Display for ManifestContainerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidZip(reason) => write!(formatter, "invalid manifest container: {reason}"),
            Self::UnexpectedEntryCount { count, limit } => write!(
                formatter,
                "manifest container holds {count} entries, accepted at most {limit}"
            ),
            Self::EntryLimitExceeded { requested, limit } => write!(
                formatter,
                "manifest entry expands to {requested} bytes, limit is {limit}"
            ),
            Self::ContainerLimitExceeded { requested, limit } => write!(
                formatter,
                "manifest container is {requested} bytes, limit is {limit}"
            ),
            Self::ZipCrcMismatch { expected, actual } => write!(
                formatter,
                "manifest entry CRC {actual:#010x} does not match {expected:#010x}"
            ),
            Self::ArithmeticOverflow => {
                formatter.write_str("manifest container arithmetic overflow")
            }
            Self::UnsupportedMethod(method) => {
                write!(formatter, "manifest entry method {method} is not supported")
            }
        }
    }
}

/// Extracts the single manifest entry from the ZIP container the CDN serves.
///
/// The pinned reference unzips the response and asserts the archive holds exactly one file, taking that
/// file as the manifest; the signature is a section inside the manifest rather than a second entry. This
/// reader follows that contract: one entry, stored or deflated, CRC-checked, with a name that cannot
/// escape the archive, and every size bounded before it is allocated.
pub fn extract_manifest_container(
    payload: &[u8],
    limits: ManifestContainerLimits,
) -> Result<Vec<u8>, ManifestContainerError> {
    use std::io::Read;

    if u64::try_from(payload.len()).unwrap_or(u64::MAX) > limits.max_compressed_bytes {
        return Err(ManifestContainerError::ContainerLimitExceeded {
            requested: u64::try_from(payload.len()).unwrap_or(u64::MAX),
            limit: limits.max_compressed_bytes,
        });
    }
    if limits.max_entries == 0 {
        return Err(ManifestContainerError::UnexpectedEntryCount { count: 1, limit: 0 });
    }
    let mut reader = Reader::new(payload);
    if reader
        .take(4, "ZIP signature")
        .map_err(ManifestContainerError::from)?
        != b"PK\x03\x04"
    {
        return Err(ManifestContainerError::InvalidZip(
            "missing local-file signature",
        ));
    }
    let _version = reader
        .u16("ZIP version")
        .map_err(ManifestContainerError::from)?;
    let flags = reader
        .u16("ZIP flags")
        .map_err(ManifestContainerError::from)?;
    let method = reader
        .u16("ZIP method")
        .map_err(ManifestContainerError::from)?;
    let _time = reader
        .u16("ZIP modification time")
        .map_err(ManifestContainerError::from)?;
    let _date = reader
        .u16("ZIP modification date")
        .map_err(ManifestContainerError::from)?;
    let expected_crc = reader
        .u32("ZIP CRC")
        .map_err(ManifestContainerError::from)?;
    let compressed_size = u64::from(
        reader
            .u32("ZIP compressed size")
            .map_err(ManifestContainerError::from)?,
    );
    let uncompressed_size = u64::from(
        reader
            .u32("ZIP uncompressed size")
            .map_err(ManifestContainerError::from)?,
    );
    let name_len = usize::from(
        reader
            .u16("ZIP filename length")
            .map_err(ManifestContainerError::from)?,
    );
    let extra_len = usize::from(
        reader
            .u16("ZIP extra length")
            .map_err(ManifestContainerError::from)?,
    );
    if flags & 0x0001 != 0 || flags & 0x0008 != 0 {
        return Err(ManifestContainerError::InvalidZip(
            "encrypted or data-descriptor entry",
        ));
    }
    let name = reader
        .take(name_len, "ZIP filename")
        .map_err(ManifestContainerError::from)?;
    normalize_filename(name).map_err(ManifestContainerError::from)?;
    let _extra = reader
        .take(extra_len, "ZIP extra field")
        .map_err(ManifestContainerError::from)?;
    if uncompressed_size > limits.max_entry_bytes {
        return Err(ManifestContainerError::EntryLimitExceeded {
            requested: uncompressed_size,
            limit: limits.max_entry_bytes,
        });
    }
    let data = reader
        .take(
            usize::try_from(compressed_size)
                .map_err(|_| ManifestContainerError::ArithmeticOverflow)?,
            "ZIP data",
        )
        .map_err(ManifestContainerError::from)?;

    let manifest = match method {
        0 => {
            if compressed_size != uncompressed_size {
                return Err(ManifestContainerError::InvalidZip(
                    "stored entry has unequal sizes",
                ));
            }
            data.to_vec()
        }
        8 => {
            let mut decoder = flate2::read::DeflateDecoder::new(data);
            let mut output = Vec::new();
            let limit = limits.max_entry_bytes.saturating_add(1);
            decoder
                .by_ref()
                .take(limit)
                .read_to_end(&mut output)
                .map_err(|_| ManifestContainerError::InvalidZip("deflate stream failed"))?;
            if u64::try_from(output.len()).unwrap_or(u64::MAX) > limits.max_entry_bytes {
                return Err(ManifestContainerError::EntryLimitExceeded {
                    requested: u64::try_from(output.len()).unwrap_or(u64::MAX),
                    limit: limits.max_entry_bytes,
                });
            }
            output
        }
        other => return Err(ManifestContainerError::UnsupportedMethod(other)),
    };
    if u64::try_from(manifest.len()).unwrap_or(u64::MAX) != uncompressed_size {
        return Err(ManifestContainerError::InvalidZip(
            "entry size does not match the header",
        ));
    }
    let actual_crc = crc32(&manifest);
    if actual_crc != expected_crc {
        return Err(ManifestContainerError::ZipCrcMismatch {
            expected: expected_crc,
            actual: actual_crc,
        });
    }

    // The central directory must follow, and it must describe exactly one entry.
    let trailing = reader.remaining();
    if trailing == 0 {
        return Err(ManifestContainerError::InvalidZip(
            "missing end-of-central-directory record",
        ));
    }
    let rest = reader
        .take(trailing, "ZIP directory")
        .map_err(ManifestContainerError::from)?;
    let mut central = Reader::new(rest);
    if central
        .take(4, "ZIP central signature")
        .map_err(ManifestContainerError::from)?
        != b"PK\x01\x02"
    {
        return Err(ManifestContainerError::InvalidZip(
            "missing central directory",
        ));
    }
    let _made_by = central
        .u16("ZIP creator version")
        .map_err(ManifestContainerError::from)?;
    let _needed = central
        .u16("ZIP needed version")
        .map_err(ManifestContainerError::from)?;
    let _central_flags = central
        .u16("ZIP central flags")
        .map_err(ManifestContainerError::from)?;
    let _central_method = central
        .u16("ZIP central method")
        .map_err(ManifestContainerError::from)?;
    let _central_time = central
        .u16("ZIP central modification time")
        .map_err(ManifestContainerError::from)?;
    let _central_date = central
        .u16("ZIP central modification date")
        .map_err(ManifestContainerError::from)?;
    let central_crc = central
        .u32("ZIP central CRC")
        .map_err(ManifestContainerError::from)?;
    let _central_compressed = central
        .u32("ZIP central compressed size")
        .map_err(ManifestContainerError::from)?;
    let _central_uncompressed = central
        .u32("ZIP central uncompressed size")
        .map_err(ManifestContainerError::from)?;
    let central_name_len = usize::from(
        central
            .u16("ZIP central filename length")
            .map_err(ManifestContainerError::from)?,
    );
    let central_extra_len = usize::from(
        central
            .u16("ZIP central extra length")
            .map_err(ManifestContainerError::from)?,
    );
    let central_comment_len = usize::from(
        central
            .u16("ZIP central comment length")
            .map_err(ManifestContainerError::from)?,
    );
    let _central_disk = central
        .u16("ZIP central disk")
        .map_err(ManifestContainerError::from)?;
    let _internal = central
        .u16("ZIP internal attributes")
        .map_err(ManifestContainerError::from)?;
    let _external = central
        .u32("ZIP external attributes")
        .map_err(ManifestContainerError::from)?;
    let _local_offset = central
        .u32("ZIP local header offset")
        .map_err(ManifestContainerError::from)?;
    let central_name = central
        .take(central_name_len, "ZIP central filename")
        .map_err(ManifestContainerError::from)?;
    let _central_extra = central
        .take(central_extra_len, "ZIP central extra field")
        .map_err(ManifestContainerError::from)?;
    let _central_comment = central
        .take(central_comment_len, "ZIP central comment")
        .map_err(ManifestContainerError::from)?;
    if central_name != name {
        return Err(ManifestContainerError::InvalidZip(
            "central directory name does not match the entry",
        ));
    }
    if central_crc != expected_crc {
        return Err(ManifestContainerError::InvalidZip(
            "central directory CRC does not match the entry",
        ));
    }
    let central_trailing = central.remaining();
    if central_trailing == 0 {
        return Err(ManifestContainerError::InvalidZip(
            "missing end-of-central-directory record",
        ));
    }
    let end = central
        .take(central_trailing, "ZIP end record")
        .map_err(ManifestContainerError::from)?;
    if !end.starts_with(b"PK\x05\x06") {
        return Err(ManifestContainerError::InvalidZip(
            "missing end-of-central-directory record",
        ));
    }
    let mut end_reader = Reader::new(end);
    let _ = end_reader
        .take(4, "ZIP end signature")
        .map_err(ManifestContainerError::from)?;
    let _disk = end_reader
        .u16("ZIP disk")
        .map_err(ManifestContainerError::from)?;
    let _start_disk = end_reader
        .u16("ZIP directory start disk")
        .map_err(ManifestContainerError::from)?;
    let entries_on_disk = end_reader
        .u16("ZIP entries on disk")
        .map_err(ManifestContainerError::from)?;
    let total_entries = end_reader
        .u16("ZIP total entries")
        .map_err(ManifestContainerError::from)?;
    let _directory_size = end_reader
        .u32("ZIP directory size")
        .map_err(ManifestContainerError::from)?;
    let _directory_offset = end_reader
        .u32("ZIP directory offset")
        .map_err(ManifestContainerError::from)?;
    let comment_len = usize::from(
        end_reader
            .u16("ZIP comment length")
            .map_err(ManifestContainerError::from)?,
    );
    if u32::from(entries_on_disk) > limits.max_entries
        || u32::from(total_entries) > limits.max_entries
    {
        return Err(ManifestContainerError::UnexpectedEntryCount {
            count: u32::from(total_entries),
            limit: limits.max_entries,
        });
    }
    // The end record must account for every remaining byte: a second entry, or anything else appended
    // after the archive, is not the one-entry contract this reader accepts.
    if end_reader.remaining() != comment_len {
        return Err(ManifestContainerError::InvalidZip(
            "trailing bytes after the end record",
        ));
    }
    Ok(manifest)
}

impl From<ManifestError> for ManifestContainerError {
    fn from(_: ManifestError) -> Self {
        // The shared reader reports truncation and arithmetic failures; the container layer only needs
        // to say the structure was rejected, without echoing any byte of the archive.
        Self::InvalidZip("container structure rejected")
    }
}

impl From<DepotError> for ManifestContainerError {
    fn from(error: DepotError) -> Self {
        match error {
            DepotError::InvalidZip(reason) => Self::InvalidZip(reason),
            DepotError::ZipTooManyEntries { count, limit } => Self::UnexpectedEntryCount {
                count: u32::try_from(count).unwrap_or(u32::MAX),
                limit: u32::try_from(limit).unwrap_or(u32::MAX),
            },
            DepotError::ZipCrcMismatch { expected, actual } => {
                Self::ZipCrcMismatch { expected, actual }
            }
            DepotError::ArithmeticOverflow => Self::ArithmeticOverflow,
            DepotError::DecompressedLimitExceeded { requested, limit } => {
                Self::EntryLimitExceeded { requested, limit }
            }
            _ => Self::InvalidZip("container structure rejected"),
        }
    }
}

fn decode_zip_stored(
    payload: &[u8],
    expected: u64,
    limits: DecodeLimits,
) -> Result<Vec<u8>, DepotError> {
    decode_zip_stored_cancellable(payload, expected, limits, &|| false)
}

fn decode_zip_stored_cancellable(
    payload: &[u8],
    expected: u64,
    limits: DecodeLimits,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    if limits.max_zip_entries == 0 {
        return Err(DepotError::ZipTooManyEntries { count: 1, limit: 0 });
    }
    let mut reader = Reader::new(payload);
    if reader.take(4, "ZIP signature")? != b"PK\x03\x04" {
        return Err(DepotError::InvalidZip("missing local-file signature"));
    }
    let _version = reader.u16("ZIP version")?;
    let flags = reader.u16("ZIP flags")?;
    let method = reader.u16("ZIP method")?;
    let _time = reader.u16("ZIP modification time")?;
    let _date = reader.u16("ZIP modification date")?;
    let expected_crc = reader.u32("ZIP CRC")?;
    let compressed_size = u64::from(reader.u32("ZIP compressed size")?);
    let uncompressed_size = u64::from(reader.u32("ZIP uncompressed size")?);
    let name_len = usize::from(reader.u16("ZIP filename length")?);
    let extra_len = usize::from(reader.u16("ZIP extra length")?);
    if flags & 0x0001 != 0 || flags & 0x0008 != 0 {
        return Err(DepotError::InvalidZip("encrypted or data-descriptor entry"));
    }
    if method != 0 {
        return Err(DepotError::InvalidZip("entry is not stored"));
    }
    let name = reader.take(name_len, "ZIP filename")?;
    normalize_filename(name)?;
    let extra = reader.take(extra_len, "ZIP extra field")?;
    if compressed_size != uncompressed_size {
        return Err(DepotError::InvalidZip("stored entry has unequal sizes"));
    }
    if uncompressed_size > limits.max_decompressed_bytes {
        return Err(DepotError::DecompressedLimitExceeded {
            requested: uncompressed_size,
            limit: limits.max_decompressed_bytes,
        });
    }
    let data = reader.take(
        usize::try_from(uncompressed_size).map_err(|_| DepotError::ArithmeticOverflow)?,
        "ZIP data",
    )?;
    let central_offset =
        u32::try_from(reader.position()).map_err(|_| DepotError::ArithmeticOverflow)?;
    if uncompressed_size != expected {
        return Err(DepotError::DecompressedSizeMismatch {
            expected,
            actual: uncompressed_size,
        });
    }
    let actual_crc = crc32_cancellable(data, is_cancelled)?;
    if actual_crc != expected_crc {
        return Err(DepotError::ZipCrcMismatch {
            expected: expected_crc,
            actual: actual_crc,
        });
    }
    let trailing = reader.remaining();
    if trailing == 0 {
        return Err(DepotError::InvalidZip(
            "missing end-of-central-directory record",
        ));
    }
    let rest = reader.take(trailing, "ZIP directory")?;
    if !rest.starts_with(b"PK\x01\x02") {
        return Err(DepotError::InvalidZip("missing central directory"));
    }
    let mut central = Reader::new(rest);
    if central.take(4, "ZIP central signature")? != b"PK\x01\x02" {
        return Err(DepotError::InvalidZip("missing central directory"));
    }
    let _made_by = central.u16("ZIP creator version")?;
    let _needed = central.u16("ZIP needed version")?;
    let central_flags = central.u16("ZIP central flags")?;
    let central_method = central.u16("ZIP central method")?;
    let _central_time = central.u16("ZIP central modification time")?;
    let _central_date = central.u16("ZIP central modification date")?;
    let central_crc = central.u32("ZIP central CRC")?;
    let central_compressed_size = u64::from(central.u32("ZIP central compressed size")?);
    let central_uncompressed_size = u64::from(central.u32("ZIP central uncompressed size")?);
    let central_name_len = usize::from(central.u16("ZIP central filename length")?);
    let central_extra_len = usize::from(central.u16("ZIP central extra length")?);
    let central_comment_len = usize::from(central.u16("ZIP central comment length")?);
    let central_disk = central.u16("ZIP central disk")?;
    let _internal_attributes = central.u16("ZIP internal attributes")?;
    let _external_attributes = central.u32("ZIP external attributes")?;
    let local_offset = central.u32("ZIP local header offset")?;
    let central_name = central.take(central_name_len, "ZIP central filename")?;
    let central_extra = central.take(central_extra_len, "ZIP central extra field")?;
    let _central_comment = central.take(central_comment_len, "ZIP central comment")?;
    if central_flags != flags
        || central_method != method
        || central_crc != expected_crc
        || central_compressed_size != compressed_size
        || central_uncompressed_size != uncompressed_size
        || central_name != name
        || central_extra != extra
        || central_disk != 0
        || local_offset != 0
    {
        return Err(DepotError::InvalidZip(
            "central directory does not match entry",
        ));
    }
    if central.starts_with(b"PK\x01\x02") {
        return Err(DepotError::ZipTooManyEntries {
            count: 2,
            limit: u64::from(limits.max_zip_entries),
        });
    }
    let central_size =
        u32::try_from(central.position()).map_err(|_| DepotError::ArithmeticOverflow)?;
    let eocd = central.take(central.remaining(), "ZIP end record")?;
    let mut eocd_reader = Reader::new(eocd);
    if eocd_reader.take(4, "ZIP end signature")? != b"PK\x05\x06" {
        return Err(DepotError::InvalidZip(
            "missing end-of-central-directory record",
        ));
    }
    let disk_number = eocd_reader.u16("ZIP end disk")?;
    let central_disk_number = eocd_reader.u16("ZIP central disk number")?;
    let entries_on_disk = eocd_reader.u16("ZIP entries on disk")?;
    let total_entries = eocd_reader.u16("ZIP total entries")?;
    let declared_central_size = eocd_reader.u32("ZIP central size")?;
    let declared_central_offset = eocd_reader.u32("ZIP central offset")?;
    let comment_len = usize::from(eocd_reader.u16("ZIP comment length")?);
    let _comment = eocd_reader.take(comment_len, "ZIP comment")?;
    if eocd_reader.remaining() != 0 {
        return Err(DepotError::InvalidZip("trailing bytes after end record"));
    }
    if u64::from(total_entries) > u64::from(limits.max_zip_entries) {
        return Err(DepotError::ZipTooManyEntries {
            count: u64::from(total_entries),
            limit: u64::from(limits.max_zip_entries),
        });
    }
    if disk_number != 0
        || central_disk_number != 0
        || entries_on_disk != 1
        || total_entries != 1
        || declared_central_size != central_size
        || declared_central_offset != central_offset
    {
        return Err(DepotError::InvalidZip("unsupported ZIP directory layout"));
    }
    Ok(data.to_vec())
}

fn read_limited_cancellable<R: Read>(
    source: &mut R,
    expected: u64,
    limit: u64,
    codec: &'static str,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, DepotError> {
    let mut writer = BoundedWriter::new(expected, limit);
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        check_decode_cancelled(is_cancelled)?;
        let read = source
            .read(&mut buffer)
            .map_err(|_| DepotError::CompressionFailure(codec))?;
        if read == 0 {
            break;
        }
        writer
            .append(&buffer[..read])
            .map_err(|error| match error {
                DecodeWriteError::Limit { requested, limit } => {
                    DepotError::DecompressedLimitExceeded { requested, limit }
                }
                DecodeWriteError::Expected {
                    requested,
                    expected,
                } => DepotError::DecompressedSizeMismatch {
                    expected,
                    actual: requested,
                },
            })?;
    }
    Ok(writer.finish())
}

fn exact_output(output: Vec<u8>, expected: u64) -> Result<Vec<u8>, DepotError> {
    let actual = u64::try_from(output.len()).map_err(|_| DepotError::ArithmeticOverflow)?;
    if actual != expected {
        return Err(DepotError::DecompressedSizeMismatch { expected, actual });
    }
    Ok(output)
}

#[derive(Debug)]
enum DecodeWriteError {
    Limit { requested: u64, limit: u64 },
    Expected { requested: u64, expected: u64 },
}

struct CancellableWriter<'a> {
    inner: BoundedWriter,
    is_cancelled: &'a dyn Fn() -> bool,
}

impl<'a> CancellableWriter<'a> {
    fn new(expected: u64, limit: u64, is_cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            inner: BoundedWriter::new(expected, limit),
            is_cancelled,
        }
    }

    fn finish(self) -> Vec<u8> {
        self.inner.finish()
    }
}

impl Write for CancellableWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if (self.is_cancelled)() {
            return Err(io::Error::new(
                // write_all retries Interrupted indefinitely; cancellation is terminal.
                io::ErrorKind::Other,
                "chunk decode cancelled",
            ));
        }
        self.inner.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct BoundedWriter {
    output: Vec<u8>,
    expected: u64,
    limit: u64,
    failure: Option<DecodeWriteError>,
}

impl BoundedWriter {
    fn new(expected: u64, limit: u64) -> Self {
        Self {
            output: Vec::new(),
            expected,
            limit,
            failure: None,
        }
    }

    fn append(&mut self, data: &[u8]) -> Result<(), DecodeWriteError> {
        let current = u64::try_from(self.output.len()).map_err(|_| DecodeWriteError::Limit {
            requested: u64::MAX,
            limit: self.limit,
        })?;
        let requested = current
            .checked_add(
                u64::try_from(data.len()).map_err(|_| DecodeWriteError::Limit {
                    requested: u64::MAX,
                    limit: self.limit,
                })?,
            )
            .ok_or(DecodeWriteError::Limit {
                requested: u64::MAX,
                limit: self.limit,
            })?;
        if requested > self.limit {
            return Err(DecodeWriteError::Limit {
                requested,
                limit: self.limit,
            });
        }
        if requested > self.expected {
            return Err(DecodeWriteError::Expected {
                requested,
                expected: self.expected,
            });
        }
        self.output.extend_from_slice(data);
        Ok(())
    }

    fn finish(self) -> Vec<u8> {
        self.output
    }
}

impl Write for BoundedWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self.append(data) {
            Ok(()) => Ok(data.len()),
            Err(error) => {
                self.failure = Some(error);
                Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "decode output limit",
                ))
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn crc32_cancellable(data: &[u8], is_cancelled: &dyn Fn() -> bool) -> Result<u32, DepotError> {
    check_decode_cancelled(is_cancelled)?;
    let mut crc = 0xffff_ffff_u32;
    for chunk in data.chunks(8 * 1024) {
        check_decode_cancelled(is_cancelled)?;
        for byte in chunk {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 0 {
                    crc >> 1
                } else {
                    (crc >> 1) ^ 0xedb8_8320
                };
            }
        }
    }
    check_decode_cancelled(is_cancelled)?;
    Ok(!crc)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn read_u32(value: &[u8]) -> Result<u32, DepotError> {
    let bytes: [u8; 4] = value
        .try_into()
        .map_err(|_| DepotError::ArithmeticOverflow)?;
    Ok(u32::from_le_bytes(bytes))
}

/// Encrypts a synthetic chunk using the envelope accepted by [`decode_chunk`].
///
/// This helper is useful for deterministic caller-owned fixtures and tests.  It does not derive
/// keys, persist them, or accept a variable-length key: callers must provide an AES-256 key.
pub fn encrypt_chunk_for_fixture(
    plaintext: &[u8],
    key: &[u8; 32],
    iv: &[u8; 16],
) -> Result<Vec<u8>, DepotError> {
    let padding = 16 - (plaintext.len() % 16);
    let padded_len = plaintext
        .len()
        .checked_add(padding)
        .ok_or(DepotError::ArithmeticOverflow)?;
    let mut padded = Vec::with_capacity(padded_len);
    padded.extend_from_slice(plaintext);
    padded.resize(
        padded_len,
        u8::try_from(padding).map_err(|_| DepotError::ArithmeticOverflow)?,
    );
    let cipher = Aes256::new_from_slice(key)
        .map_err(|_| DepotError::InvalidEncryption("invalid AES-256 key"))?;
    let mut wrapped_iv = *iv;
    cipher.encrypt_block((&mut wrapped_iv).into());
    let mut result = Vec::with_capacity(16 + padded.len());
    result.extend_from_slice(&wrapped_iv);
    let mut previous = *iv;
    for block_bytes in padded.chunks_exact(16) {
        let mut block = [0_u8; 16];
        block.copy_from_slice(block_bytes);
        for (byte, previous_byte) in block.iter_mut().zip(previous) {
            *byte ^= previous_byte;
        }
        cipher.encrypt_block((&mut block).into());
        result.extend_from_slice(&block);
        previous = block;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{AppId, DepotId, ManifestId};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    const TINY_MANIFEST_LIMITS: ManifestLimits = ManifestLimits {
        max_manifest_bytes: 1_024,
        max_files: 4,
        max_chunks_per_file: 4,
        max_path_bytes: 48,
        max_total_compressed_bytes: 256,
        max_total_uncompressed_bytes: 256,
    };
    const TINY_DECODE_LIMITS: DecodeLimits = DecodeLimits {
        max_compressed_bytes: 192,
        max_decompressed_bytes: 64,
        max_zstd_window_bytes: 64,
        max_lzma_dictionary_bytes: 64,
        max_zip_entries: 1,
    };

    #[test]
    fn self_describing_decode_observes_cancellation_during_decryption() {
        let plaintext = vec![0x5a; 256 * 1024];
        let key = [0x31; 32];
        let encrypted = encrypt_chunk_for_fixture(&plaintext, &key, &[0x72; 16]).unwrap();
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let result = decode_self_describing_chunk_cancellable(
            &encrypted,
            plaintext.len() as u64,
            adler32_checksum(&plaintext),
            &key,
            DecodeLimits::default(),
            &|| polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 8,
        );

        assert_eq!(result, Err(DepotError::Cancelled));
        assert!(polls.load(std::sync::atomic::Ordering::SeqCst) > 8);
    }

    struct CorpusRng(u64);

    impl CorpusRng {
        fn new(seed: u64) -> Self {
            assert_ne!(seed, 0);
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            let mut value = self.0;
            value ^= value << 13;
            value ^= value >> 7;
            value ^= value << 17;
            self.0 = value;
            value
        }

        fn usize(&mut self, upper_exclusive: usize) -> usize {
            usize::try_from(self.next_u64() % upper_exclusive as u64).unwrap()
        }

        fn bytes(&mut self, maximum_length: usize) -> Vec<u8> {
            let mut bytes = vec![0; self.usize(maximum_length + 1)];
            for byte in &mut bytes {
                *byte = self.next_u64() as u8;
            }
            bytes
        }
    }

    fn assert_manifest_corpus_case(input: &[u8]) {
        let result = catch_unwind(|| parse_scmf_with_limits(input, TINY_MANIFEST_LIMITS));
        let parsed =
            result.unwrap_or_else(|_| panic!("SCMF parser panicked for {} bytes", input.len()));
        if let Ok(manifest) = parsed {
            assert!(manifest.files.len() <= TINY_MANIFEST_LIMITS.max_files as usize);
            assert!(manifest.files.iter().all(|file| {
                file.path.as_str().len() <= TINY_MANIFEST_LIMITS.max_path_bytes as usize
                    && file.chunks.len() <= TINY_MANIFEST_LIMITS.max_chunks_per_file as usize
            }));
            assert!(manifest
                .files
                .iter()
                .flat_map(|file| &file.chunks)
                .try_fold((0_u64, 0_u64), |(compressed, uncompressed), chunk| Some((
                    compressed.checked_add(chunk.compressed_size)?,
                    uncompressed.checked_add(chunk.uncompressed_size)?,
                )))
                .is_some_and(|(compressed, uncompressed)| {
                    compressed <= TINY_MANIFEST_LIMITS.max_total_compressed_bytes
                        && uncompressed <= TINY_MANIFEST_LIMITS.max_total_uncompressed_bytes
                }));
        }
    }

    fn assert_chunk_corpus_case(payload: &[u8], metadata: &ManifestChunk, key: Option<&[u8; 32]>) {
        let result = catch_unwind(AssertUnwindSafe(|| {
            decode_chunk(payload, metadata, key, TINY_DECODE_LIMITS)
        }));
        let decoded = result.unwrap_or_else(|_| {
            panic!(
                "chunk decoder panicked for {} bytes using {:?}",
                payload.len(),
                metadata.compression
            )
        });
        if let Ok(bytes) = decoded {
            assert!(bytes.len() <= TINY_DECODE_LIMITS.max_decompressed_bytes as usize);
        }
    }

    fn sample_manifest() -> DepotManifest {
        let bytes = b"synthetic depot bytes";
        DepotManifest::new(
            AppId::new(7),
            DepotId::new(8),
            ManifestId::new(9),
            vec![ManifestFile {
                path: normalize_filename("media/demo.bin").unwrap(),
                size: bytes.len() as u64,
                flags: 0,
                chunks: vec![ManifestChunk {
                    id: ChunkId::from_bytes([3; 20]),
                    offset: 0,
                    compressed_size: bytes.len() as u64,
                    uncompressed_size: bytes.len() as u64,
                    checksum: adler32_checksum(bytes),
                    compression: ChunkCompression::Stored,
                }],
            }],
        )
    }

    #[test]
    fn manifest_round_trips() {
        let manifest = sample_manifest();
        let encoded = encode_manifest(&manifest).unwrap();
        assert_eq!(parse_manifest(&encoded).unwrap(), manifest);
    }

    #[test]
    fn synthetic_manifest_rejects_case_insensitive_path_collisions() {
        let mut manifest = sample_manifest();
        let mut second = manifest.files[0].clone();
        second.path = normalize_filename("MEDIA/DEMO.BIN").unwrap();
        manifest.files.push(second);
        assert_eq!(
            encode_manifest(&manifest),
            Err(ManifestError::PathCollision)
        );

        let mut encoded = encode_manifest(&sample_manifest()).unwrap();
        encoded[32..36].copy_from_slice(&2_u32.to_le_bytes());
        let path_length = usize::from(u16::from_le_bytes(encoded[36..38].try_into().unwrap()));
        let mut duplicate = encoded[36..].to_vec();
        for byte in &mut duplicate[2..2 + path_length] {
            *byte = (*byte).to_ascii_uppercase();
        }
        encoded.extend_from_slice(&duplicate);
        assert_eq!(parse_manifest(&encoded), Err(ManifestError::PathCollision));
    }

    fn real_manifest_fixture() -> (ContentManifestMetadata, ContentManifestPayload) {
        let chunk = ContentManifestChunk {
            sha: Some(vec![3; 20]),
            crc: Some(0x1122_3344),
            offset: Some(0),
            size_original: Some(4),
            size_compressed: Some(5),
        };
        (
            ContentManifestMetadata {
                depot_id: Some(8),
                gid_manifest: Some(9),
                filenames_encrypted: Some(false),
                disk_size_original: Some(4),
                disk_size_compressed: Some(5),
                unique_chunks: Some(1),
                ..ContentManifestMetadata::default()
            },
            ContentManifestPayload {
                mappings: vec![ContentManifestFile {
                    filename: Some("media/demo.bin".to_owned()),
                    size: Some(4),
                    flags: Some(2),
                    sha_filename: Some(vec![4; 20]),
                    sha_content: Some(vec![5; 20]),
                    chunks: vec![chunk],
                    linktarget: None,
                }],
            },
        )
    }

    fn real_manifest_signature() -> ContentManifestSignature {
        ContentManifestSignature {
            signature: Some(vec![0x5a; 128]),
        }
    }

    fn real_manifest_envelope() -> Vec<u8> {
        let (metadata, payload) = real_manifest_fixture();
        let sections = [
            (
                CONTENT_MANIFEST_PAYLOAD_MARKER,
                payload.into_wire().encode(ProtoLimits::default()).unwrap(),
            ),
            (
                CONTENT_MANIFEST_METADATA_MARKER,
                metadata.into_wire().encode(ProtoLimits::default()).unwrap(),
            ),
            (
                CONTENT_MANIFEST_SIGNATURE_MARKER,
                real_manifest_signature()
                    .into_wire()
                    .encode(ProtoLimits::default())
                    .unwrap(),
            ),
        ];
        let mut envelope = Vec::new();
        for (marker, section) in sections {
            envelope.extend_from_slice(&marker.to_le_bytes());
            envelope.extend_from_slice(&u32::try_from(section.len()).unwrap().to_le_bytes());
            envelope.extend_from_slice(&section);
        }
        envelope.extend_from_slice(&CONTENT_MANIFEST_END_MARKER.to_le_bytes());
        envelope
    }

    fn canonical_manifest_envelope() -> Vec<u8> {
        let mut payload = vec![0x0a, 0x63, 0x0a, 0x0e];
        payload.extend_from_slice(b"media/demo.bin");
        payload.extend_from_slice(&[0x10, 0x04, 0x18, 0x02, 0x22, 0x14]);
        payload.extend(std::iter::repeat_n(4, 20));
        payload.extend_from_slice(&[0x2a, 0x14]);
        payload.extend(std::iter::repeat_n(5, 20));
        payload.extend_from_slice(&[0x32, 0x21, 0x0a, 0x14]);
        payload.extend(std::iter::repeat_n(3, 20));
        payload.extend_from_slice(&[0x15, 0x44, 0x33, 0x22, 0x11, 0x18, 0, 0x20, 4, 0x28, 5]);
        let metadata: &[u8] = &[0x08, 8, 0x10, 9, 0x20, 0, 0x28, 4, 0x30, 5, 0x38, 1];
        assert_eq!(payload.len(), 101);
        assert_eq!(metadata.len(), 12);
        let mut signature = vec![0x0a, 0x80, 0x01];
        signature.extend(std::iter::repeat_n(0x5a, 128));

        let sections = [
            (CONTENT_MANIFEST_PAYLOAD_MARKER, payload.as_slice()),
            (CONTENT_MANIFEST_METADATA_MARKER, metadata),
            (CONTENT_MANIFEST_SIGNATURE_MARKER, signature.as_slice()),
        ];
        let mut envelope = Vec::new();
        for (marker, section) in sections {
            envelope.extend_from_slice(&marker.to_le_bytes());
            envelope.extend_from_slice(&u32::try_from(section.len()).unwrap().to_le_bytes());
            envelope.extend_from_slice(section);
        }
        envelope.extend_from_slice(&CONTENT_MANIFEST_END_MARKER.to_le_bytes());
        envelope
    }

    #[test]
    fn decodes_independently_authored_canonical_manifest_bytes() {
        let decoded = decode_content_manifest_envelope(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &canonical_manifest_envelope(),
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
        )
        .unwrap();
        assert_eq!(decoded.files().len(), 1);
        assert_eq!(decoded.files()[0].filename().as_str(), "media/demo.bin");
        assert_eq!(decoded.files()[0].size(), 4);
        assert_eq!(
            decoded.files()[0].chunks()[0].id(),
            ChunkId::from_bytes([3; 20])
        );
        assert_eq!(decoded.files()[0].chunks()[0].crc(), 0x1122_3344);
    }

    #[test]
    fn strict_manifest_decode_rejects_incomplete_chunk_records_before_retention() {
        let mut payload = vec![0x0a, 0x02, 0x32, 0x00];
        let error = WireContentManifestPayload::decode_with_manifest_limits_and_memory_strict(
            &payload,
            ProtoLimits::default(),
            1,
            1,
            1024,
            1,
            8192,
        )
        .unwrap_err();
        assert!(matches!(error, ProtoError::InvalidValue { .. }));
        payload[1] = 0x05;
        payload[3] = 0x03;
        payload.extend_from_slice(&[0x0a, 0x01, 0x01]);
        let second_error =
            WireContentManifestPayload::decode_with_manifest_limits_and_memory_strict(
                &payload,
                ProtoLimits::default(),
                1,
                1,
                1024,
                1,
                8192,
            )
            .unwrap_err();
        assert!(
            matches!(second_error, ProtoError::InvalidValue { .. }),
            "{second_error:?}"
        );
    }

    #[test]
    fn decodes_confirmed_raw_manifest_envelope() {
        let envelope = real_manifest_envelope();
        let decoded = decode_content_manifest_envelope(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &envelope,
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
        )
        .unwrap();
        assert_eq!(decoded.files().len(), 1);
        assert_eq!(decoded.signature().len(), 128);
    }

    #[test]
    fn raw_manifest_envelope_accepts_reordered_sections_and_rejects_invalid_boundaries() {
        let envelope = real_manifest_envelope();

        let mut unknown_marker = envelope.clone();
        unknown_marker[..4].copy_from_slice(&0_u32.to_le_bytes());
        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &unknown_marker,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::DecodeFailed)
        ));

        let payload_length =
            usize::try_from(u32::from_le_bytes(envelope[4..8].try_into().unwrap())).unwrap();
        let metadata_start = 8 + payload_length;
        let metadata_length = usize::try_from(u32::from_le_bytes(
            envelope[metadata_start + 4..metadata_start + 8]
                .try_into()
                .unwrap(),
        ))
        .unwrap();
        let signature_start = metadata_start + 8 + metadata_length;
        let signature_length = usize::try_from(u32::from_le_bytes(
            envelope[signature_start + 4..signature_start + 8]
                .try_into()
                .unwrap(),
        ))
        .unwrap();
        let mut reordered = Vec::new();
        reordered
            .extend_from_slice(&envelope[metadata_start..metadata_start + 8 + metadata_length]);
        reordered.extend_from_slice(&envelope[..8 + payload_length]);
        reordered
            .extend_from_slice(&envelope[signature_start..signature_start + 8 + signature_length]);
        reordered.extend_from_slice(&CONTENT_MANIFEST_END_MARKER.to_le_bytes());
        assert!(decode_content_manifest_envelope(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &reordered,
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
        )
        .is_ok());

        let mut duplicate_payload = envelope[..envelope.len() - 4].to_vec();
        duplicate_payload.extend_from_slice(&envelope[..8 + payload_length]);
        duplicate_payload.extend_from_slice(&CONTENT_MANIFEST_END_MARKER.to_le_bytes());
        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &duplicate_payload,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::DuplicateEnvelopeSection { section: "payload" })
        ));

        let mut missing_signature = envelope[..signature_start].to_vec();
        missing_signature.extend_from_slice(&CONTENT_MANIFEST_END_MARKER.to_le_bytes());
        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &missing_signature,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::MissingEnvelopeSection {
                section: "signature"
            })
        ));

        let mut bad_end = envelope.clone();
        let end = bad_end.len() - 4;
        bad_end[end..].copy_from_slice(&0_u32.to_le_bytes());
        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &bad_end,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::DecodeFailed)
        ));

        for length in 0..envelope.len() {
            assert!(matches!(
                decode_content_manifest_envelope(
                    ContentManifestIdentity {
                        app_id: AppId::new(7),
                        depot_id: DepotId::new(8),
                        manifest_id: ManifestId::new(9),
                    },
                    &envelope[..length],
                    ContentManifestDecodeLimits::default(),
                    ContentManifestLimits::default(),
                ),
                Err(ContentManifestError::TruncatedEnvelope { .. })
            ));
        }

        let mut trailing = envelope;
        trailing.push(0);
        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &trailing,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::EnvelopeTrailingBytes { count: 1 })
        ));
    }

    #[test]
    fn raw_manifest_envelope_applies_section_and_total_limits() {
        let envelope = real_manifest_envelope();
        let payload_length = u64::from(u32::from_le_bytes(envelope[4..8].try_into().unwrap()));
        assert_eq!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &envelope,
                ContentManifestDecodeLimits {
                    max_message_bytes: 0,
                    ..ContentManifestDecodeLimits::default()
                },
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::InvalidDecodeLimits)
        );
        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &envelope,
                ContentManifestDecodeLimits {
                    max_message_bytes: payload_length - 1,
                    ..ContentManifestDecodeLimits::default()
                },
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::EnvelopeSectionTooLarge {
                section: "payload",
                ..
            })
        ));

        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &envelope,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits {
                    max_encoded_bytes: u64::try_from(envelope.len() - 1).unwrap(),
                    ..ContentManifestLimits::default()
                },
            ),
            Err(ContentManifestError::SizeLimitExceeded {
                kind: SizeKind::Manifest,
                ..
            })
        ));

        assert!(matches!(
            decode_content_manifest_envelope(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &envelope,
                ContentManifestDecodeLimits {
                    max_decoded_memory_estimate: 512,
                    ..ContentManifestDecodeLimits::default()
                },
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::DecodedMemoryEstimateExceeded { .. })
        ));
    }

    #[test]
    fn validates_real_manifest_payload_without_guessing_compression() {
        let (metadata, payload) = real_manifest_fixture();
        let signature = real_manifest_signature();
        let validated = validate_content_manifest(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &metadata,
            &payload,
            &signature,
            ContentManifestLimits::default(),
        )
        .unwrap();
        assert_eq!(validated.app_id(), AppId::new(7));
        assert_eq!(validated.depot_id(), DepotId::new(8));
        assert_eq!(validated.manifest_id(), ManifestId::new(9));
        assert_eq!(validated.files()[0].filename().as_str(), "media/demo.bin");
        assert_eq!(validated.files()[0].chunks()[0].crc(), 0x1122_3344);
        assert_eq!(validated.files()[0].chunks()[0].size_compressed(), 5);
    }

    #[test]
    fn decodes_bounded_real_manifest_parts_as_one_validated_unit() {
        let (metadata, payload) = real_manifest_fixture();
        let signature = real_manifest_signature();
        let validated = decode_content_manifest_parts(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &metadata
                .clone()
                .into_wire()
                .encode(ProtoLimits::default())
                .unwrap(),
            &payload
                .clone()
                .into_wire()
                .encode(ProtoLimits::default())
                .unwrap(),
            &signature
                .clone()
                .into_wire()
                .encode(ProtoLimits::default())
                .unwrap(),
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
            None,
        )
        .unwrap();
        assert_eq!(validated.files().len(), 1);
        assert_eq!(validated.signature().len(), 128);
    }

    #[test]
    fn hashes_received_bytes_with_the_published_sha256_vectors() {
        // Published SHA-256 vectors, so the receipt is checked against an external standard rather than
        // against this implementation.
        assert_eq!(
            hex_lower(&received_bytes_sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_lower(&received_bytes_sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
    #[test]
    fn parses_a_downloaded_manifest_from_its_container() {
        let envelope = real_manifest_envelope();
        let stored = envelope.clone();
        let container = container_zip_fixture(
            "manifest",
            0,
            &stored,
            u32::try_from(envelope.len()).unwrap(),
            crc32(&envelope),
        );
        let summary = parse_downloaded_manifest(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &container,
            ManifestContainerLimits::default(),
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
            None,
        )
        .unwrap();
        assert_eq!(summary.app_id, 7);
        assert_eq!(summary.depot_id, 8);
        assert_eq!(summary.manifest_id, 9);
        assert_eq!(summary.files, 1);
        assert_eq!(summary.chunks, 1);
        assert_eq!(summary.chunks_with_crc, 1);
        assert_eq!(summary.chunks_without_crc, 0);
        assert_eq!(summary.signature_bytes, 128);
        assert_eq!(
            summary.manifest_bytes,
            u64::try_from(envelope.len()).unwrap()
        );
        assert!(!summary.key_supplied);
    }

    #[test]
    fn reports_a_container_and_a_manifest_rejection_separately() {
        let identity = ContentManifestIdentity {
            app_id: AppId::new(7),
            depot_id: DepotId::new(8),
            manifest_id: ManifestId::new(9),
        };
        assert!(matches!(
            parse_downloaded_manifest(
                identity,
                b"not a zip",
                ManifestContainerLimits::default(),
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
                None,
            )
            .err(),
            Some(DownloadedManifestError::Container(_))
        ));

        let junk = b"synthetic junk that is not an envelope";
        let container = container_zip_fixture(
            "manifest",
            0,
            junk,
            u32::try_from(junk.len()).unwrap(),
            crc32(junk),
        );
        assert!(matches!(
            parse_downloaded_manifest(
                identity,
                &container,
                ManifestContainerLimits::default(),
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
                None,
            )
            .err(),
            Some(DownloadedManifestError::Manifest(_))
        ));
    }
    #[test]
    fn decode_path_handles_encrypted_filenames_with_and_without_a_key() {
        use base64::Engine;

        const KEY: [u8; 32] = [0x33; 32];
        const WRONG_KEY: [u8; 32] = [0x44; 32];
        const IV: [u8; 16] = [0x22; 16];
        let plaintext = "media/demo.bin";
        let identity = ContentManifestIdentity {
            app_id: AppId::new(7),
            depot_id: DepotId::new(8),
            manifest_id: ManifestId::new(9),
        };
        let (metadata, payload) = real_manifest_fixture();
        let signature = real_manifest_signature();

        // The plaintext case still validates, with no key involved at all.
        let plain = decode_content_manifest_parts(
            identity,
            &metadata
                .clone()
                .into_wire()
                .encode(ProtoLimits::default())
                .unwrap(),
            &payload
                .clone()
                .into_wire()
                .encode(ProtoLimits::default())
                .unwrap(),
            &signature
                .clone()
                .into_wire()
                .encode(ProtoLimits::default())
                .unwrap(),
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
            None,
        )
        .unwrap();
        assert_eq!(plain.files()[0].filename().as_str(), plaintext);
        assert!(!plain.filenames_encrypted());

        // The encrypted case: the wire name is Base64 ciphertext and the metadata declares it.
        let ciphertext =
            encrypt_manifest_filename_for_fixture(plaintext.as_bytes(), &KEY, &IV).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&ciphertext);
        let mut wire_metadata = metadata.clone().into_wire();
        wire_metadata.filenames_encrypted = Some(true);
        let mut wire_payload = payload.clone().into_wire();
        wire_payload.mappings[0].filename = Some(encoded);
        let metadata_bytes = wire_metadata.encode(ProtoLimits::default()).unwrap();
        let payload_bytes = wire_payload.encode(ProtoLimits::default()).unwrap();
        let signature_bytes = signature
            .clone()
            .into_wire()
            .encode(ProtoLimits::default())
            .unwrap();

        // With the right key the names are decrypted before the path constructor sees them.
        let decrypted = decode_content_manifest_parts(
            identity,
            &metadata_bytes,
            &payload_bytes,
            &signature_bytes,
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
            Some(&KEY),
        )
        .unwrap();
        assert_eq!(decrypted.files()[0].filename().as_str(), plaintext);
        assert!(!decrypted.filenames_encrypted());

        // Without a key the previous rejection stands.
        assert_eq!(
            decode_content_manifest_parts(
                identity,
                &metadata_bytes,
                &payload_bytes,
                &signature_bytes,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
                None,
            )
            .err(),
            Some(ContentManifestError::FilenamesEncrypted)
        );

        // A wrong key is a typed decryption failure, not a generic decode failure.
        assert!(matches!(
            decode_content_manifest_parts(
                identity,
                &metadata_bytes,
                &payload_bytes,
                &signature_bytes,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits::default(),
                Some(&WRONG_KEY),
            )
            .err(),
            Some(ContentManifestError::FilenameDecryption(_))
        ));
    }
    #[test]
    fn rejects_real_manifest_identity_encryption_and_layout_errors() {
        let (mut metadata, mut payload) = real_manifest_fixture();
        let signature = real_manifest_signature();
        metadata.filenames_encrypted = Some(true);
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::FilenamesEncrypted)
        );

        metadata.filenames_encrypted = Some(false);
        metadata.depot_id = Some(0);
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::MissingMetadata("depot_id"))
        );

        metadata.depot_id = Some(8);
        payload.mappings[0].chunks[0].offset = Some(1);
        assert!(matches!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::InvalidChunkLayout { .. })
        ));

        metadata.depot_id = Some(7);
        payload.mappings[0].chunks[0].offset = Some(0);
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::IdentityMismatch("depot id"))
        );

        metadata.depot_id = Some(8);
        metadata.gid_manifest = Some(10);
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::IdentityMismatch("manifest id"))
        );
    }

    #[test]
    fn rejects_real_manifest_paths_hashes_and_links_but_not_advisory_metadata() {
        let (metadata, mut payload) = real_manifest_fixture();
        let signature = real_manifest_signature();
        payload.mappings[0].filename = Some("../escape".to_owned());
        assert!(matches!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::InvalidPath { .. })
        ));

        payload.mappings[0].filename = Some("media/demo.bin".to_owned());
        payload.mappings[0].sha_filename = Some(vec![1]);
        assert!(matches!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::InvalidHash {
                field: "filename",
                ..
            })
        ));

        payload.mappings[0].sha_filename = Some(vec![4; 20]);
        payload.mappings[0].linktarget = Some("target".to_owned());
        assert!(matches!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::UnsupportedLinkTarget { .. })
        ));

        payload.mappings[0].linktarget = None;
        // The metadata disk-size sums are advisory rather than invariants: the reference records them and
        // never validates them, and a live manifest that the reference downloads disagrees with this model's
        // per-chunk totals, so a differing value must not reject the manifest.
        let mut advisory = metadata.clone();
        advisory.disk_size_original = Some(5);
        assert!(validate_content_manifest(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &advisory,
            &payload,
            &signature,
            ContentManifestLimits::default(),
        )
        .is_ok());

        let missing_signature = ContentManifestSignature::default();
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &missing_signature,
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::MissingSignature)
        );

        let oversized_signature = ContentManifestSignature {
            signature: Some(vec![0; 5]),
        };
        assert!(matches!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &oversized_signature,
                ContentManifestLimits {
                    max_signature_bytes: 4,
                    ..ContentManifestLimits::default()
                },
            ),
            Err(ContentManifestError::SizeLimitExceeded {
                kind: SizeKind::Manifest,
                ..
            })
        ));

        let (metadata, mut payload) = real_manifest_fixture();
        let mut second = payload.mappings[0].clone();
        second.filename = Some("media/second.bin".to_owned());
        payload.mappings.push(second);
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &real_manifest_signature(),
                ContentManifestLimits {
                    max_total_chunks: 1,
                    ..ContentManifestLimits::default()
                },
            ),
            Err(ContentManifestError::TooManyTotalChunks { count: 2, limit: 1 })
        );

        let (metadata, mut payload) = real_manifest_fixture();
        let mut collision = payload.mappings[0].clone();
        collision.filename = Some("MEDIA/DEMO.BIN".to_owned());
        payload.mappings.push(collision);
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &real_manifest_signature(),
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::PathCollision { file: 1 })
        );

        let (mut metadata, mut payload) = real_manifest_fixture();
        metadata.disk_size_original = None;
        payload.mappings[0].size = None;
        assert_eq!(
            validate_content_manifest(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata,
                &payload,
                &real_manifest_signature(),
                ContentManifestLimits::default(),
            ),
            Err(ContentManifestError::MissingFileSize { file: 0 })
        );

        // A non-ASCII file name is ordinary content, and it must survive validation unchanged: refusing it made
        // every Workshop item with a Chinese or Japanese file name undownloadable.
        let (metadata, mut payload) = real_manifest_fixture();
        payload.mappings[0].filename = Some("media/Σ 中文.png".to_owned());
        let validated = validate_content_manifest(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &metadata,
            &payload,
            &real_manifest_signature(),
            ContentManifestLimits::default(),
        )
        .expect("a non-ASCII file name is content, not an unpublishable path");
        assert_eq!(validated.files()[0].filename().as_str(), "media/Σ 中文.png");

        let (metadata, payload) = real_manifest_fixture();
        let metadata_bytes = metadata
            .clone()
            .into_wire()
            .encode(ProtoLimits::default())
            .unwrap();
        let payload_bytes = payload
            .clone()
            .into_wire()
            .encode(ProtoLimits::default())
            .unwrap();
        let signature_bytes = real_manifest_signature()
            .into_wire()
            .encode(ProtoLimits::default())
            .unwrap();
        let encoded_bytes = metadata_bytes.len() + payload_bytes.len() + signature_bytes.len();
        assert!(matches!(
            decode_content_manifest_parts(
                ContentManifestIdentity {
                    app_id: AppId::new(7),
                    depot_id: DepotId::new(8),
                    manifest_id: ManifestId::new(9),
                },
                &metadata_bytes,
                &payload_bytes,
                &signature_bytes,
                ContentManifestDecodeLimits::default(),
                ContentManifestLimits {
                    max_encoded_bytes: u64::try_from(encoded_bytes - 1).unwrap(),
                    ..ContentManifestLimits::default()
                },
                None,
            ),
            Err(ContentManifestError::SizeLimitExceeded {
                kind: SizeKind::Manifest,
                ..
            })
        ));
    }

    #[test]
    fn deterministic_manifest_corpus_never_panics_or_exceeds_tiny_limits() {
        let canonical = encode_scmf_with_limits(&sample_manifest(), TINY_MANIFEST_LIMITS).unwrap();
        for end in 0..=canonical.len() {
            assert_manifest_corpus_case(&canonical[..end]);
        }
        let oversized = vec![0; TINY_MANIFEST_LIMITS.max_manifest_bytes as usize + 1];
        assert!(matches!(
            catch_unwind(|| parse_scmf_with_limits(&oversized, TINY_MANIFEST_LIMITS)),
            Ok(Err(ManifestError::InputTooLarge { .. }))
        ));

        let corrupt_fields = [
            (4, 2),
            (6, 2),
            (32, 4),
            (36, 2),
            (56, 8),
            (64, 4),
            (88, 8),
            (96, 8),
            (104, 8),
            (116, 1),
            (117, 3),
        ];
        for &(offset, length) in &corrupt_fields {
            for pattern in [0_u8, 0x7f, 0xff] {
                let mut input = canonical.clone();
                input[offset..offset + length].fill(pattern);
                assert_manifest_corpus_case(&input);
            }
        }

        let mut rng = CorpusRng::new(0x7363_6d66_5f66_757a);
        for _ in 0..256 {
            let input = rng.bytes(TINY_MANIFEST_LIMITS.max_manifest_bytes as usize + 1);
            assert_manifest_corpus_case(&input);
        }
    }

    #[test]
    fn deterministic_models_have_canonical_encode_parse_encode_round_trips() {
        let mut rng = CorpusRng::new(0x656e_636f_6465_7274);
        for case in 0..96_u64 {
            let file_count = rng.usize(4);
            let mut files = Vec::with_capacity(file_count);
            for file_index in 0..file_count {
                let chunk_count = rng.usize(4);
                let mut chunks = Vec::with_capacity(chunk_count);
                let mut offset = 0_u64;
                for chunk_index in 0..chunk_count {
                    let size = (rng.usize(16) + 1) as u64;
                    chunks.push(ManifestChunk {
                        id: ChunkId::from_bytes(
                            [case.wrapping_add(file_index as u64)
                                .wrapping_add(chunk_index as u64)
                                as u8; ChunkId::LEN],
                        ),
                        offset,
                        compressed_size: (rng.usize(16) + 1) as u64,
                        uncompressed_size: size,
                        checksum: rng.next_u64() as u32,
                        compression: match rng.usize(4) {
                            0 => ChunkCompression::Stored,
                            1 => ChunkCompression::Vzstd,
                            2 => ChunkCompression::Vzip,
                            _ => ChunkCompression::ZipStored,
                        },
                    });
                    offset += size;
                }
                files.push(ManifestFile {
                    path: normalize_filename(format!("case-{case}/file-{file_index}.bin")).unwrap(),
                    size: offset,
                    flags: rng.next_u64() as u32,
                    chunks,
                });
            }
            let model = DepotManifest::new(
                AppId::new(rng.next_u64()),
                DepotId::new(rng.next_u64()),
                ManifestId::new(rng.next_u64()),
                files,
            );
            let encoded = encode_scmf_with_limits(&model, TINY_MANIFEST_LIMITS).unwrap();
            let parsed = parse_scmf_with_limits(&encoded, TINY_MANIFEST_LIMITS).unwrap();
            assert_eq!(parsed, model);
            assert_eq!(
                encode_scmf_with_limits(&parsed, TINY_MANIFEST_LIMITS).unwrap(),
                encoded
            );
        }
    }

    #[test]
    fn malformed_manifest_is_rejected_without_panicking() {
        let manifest = sample_manifest();
        let mut encoded = encode_manifest(&manifest).unwrap();
        encoded[0] = b'X';
        assert_eq!(parse_manifest(&encoded), Err(ManifestError::InvalidMagic));

        let valid = encode_manifest(&manifest).unwrap();
        let truncated = &valid[..valid.len() - 1];
        assert!(matches!(
            parse_manifest(truncated),
            Err(ManifestError::Truncated { .. })
        ));
    }

    #[test]
    fn manifest_limits_reject_count_and_size_overflow_inputs() {
        let mut encoded = encode_manifest(&sample_manifest()).unwrap();
        encoded[32..36].copy_from_slice(&2_u32.to_le_bytes());
        let limits = ManifestLimits {
            max_files: 1,
            ..ManifestLimits::default()
        };
        assert!(matches!(
            parse_manifest_with_limits(&encoded, limits),
            Err(ManifestError::TooManyFiles { .. })
        ));

        let mut overflow = encode_manifest(&sample_manifest()).unwrap();
        overflow[88..96].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(
            parse_manifest(&overflow),
            Err(ManifestError::ArithmeticOverflow)
        );
    }

    #[test]
    fn paths_reject_absolute_traversal_devices_and_empty_segments() {
        for path in [
            "/absolute",
            "../escape",
            "folder//file",
            "CON.txt",
            "a/COM1",
            "name.",
        ] {
            assert!(matches!(
                normalize_filename(path),
                Err(DepotError::UnsafePath(_))
            ));
        }
        assert_eq!(
            normalize_filename(r"folder\file").unwrap().as_str(),
            "folder/file"
        );
    }

    #[test]
    fn deterministic_path_corpus_never_panics_and_normalization_is_idempotent() {
        let fixed: &[&[u8]] = &[
            b"",
            b".",
            b"..",
            b"/root",
            b"\\server\\share",
            b"C:\\escape",
            b"safe/file.bin",
            b"safe\\file.bin",
            b"a//b",
            b"a/./b",
            b"a/../b",
            b"CON",
            b"nul.txt",
            b"LPT9/file",
            b"name. ",
            b"zero\0byte",
            b"line\nbreak",
            &[0xff, 0xfe, b'/'],
        ];
        let mut corpus = fixed.iter().map(|value| value.to_vec()).collect::<Vec<_>>();
        let mut rng = CorpusRng::new(0x7061_7468_5f66_757a);
        for _ in 0..256 {
            corpus.push(rng.bytes(64));
        }

        for input in corpus {
            let result = catch_unwind(|| normalize_filename(&input));
            let normalized = result.unwrap_or_else(|_| {
                panic!("path normalization panicked for {} bytes", input.len())
            });
            if let Ok(path) = normalized {
                assert!(path.as_str().len() <= input.len());
                assert_eq!(normalize_filename(path.as_str()).unwrap(), path);
                assert!(!path.as_str().contains('\\'));
            }
        }
    }

    #[test]
    fn encrypted_stored_chunk_verifies_adler() {
        let plaintext = b"encrypted synthetic chunk";
        let key = [0x11_u8; 32];
        let iv = [0x22_u8; 16];
        let encrypted = encrypt_chunk_for_fixture(plaintext, &key, &iv).unwrap();
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([4; 20]),
            offset: 0,
            compressed_size: encrypted.len() as u64,
            uncompressed_size: plaintext.len() as u64,
            checksum: adler32_checksum(plaintext),
            compression: ChunkCompression::Stored,
        };
        assert_eq!(
            decode_chunk(&encrypted, &metadata, Some(&key), DecodeLimits::default()).unwrap(),
            plaintext
        );
        assert!(matches!(
            decode_chunk(
                &encrypted[..encrypted.len() - 1],
                &metadata,
                Some(&key),
                DecodeLimits::default()
            ),
            Err(DepotError::CompressedSizeMismatch { .. })
        ));
    }

    fn zstd_raw_frame(data: &[u8]) -> Vec<u8> {
        assert!(data.len() < 128 * 1024);
        let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, data.len() as u8];
        let block_header = ((data.len() as u32) << 3) | 1;
        frame.extend_from_slice(&block_header.to_le_bytes()[..3]);
        frame.extend_from_slice(data);
        frame
    }

    fn vzstd_container(data: &[u8]) -> Vec<u8> {
        let frame = zstd_raw_frame(data);
        let mut container = b"VSZa".to_vec();
        container.extend_from_slice(&[0; 4]);
        container.extend_from_slice(&frame);
        container.extend_from_slice(&[0; 4]);
        container.extend_from_slice(&(data.len() as u32).to_le_bytes());
        container.extend_from_slice(&[0; 4]);
        container.extend_from_slice(b"zsv");
        container
    }

    #[test]
    fn synthetic_vzstd_fixture_decodes() {
        let plaintext = b"zstd fixture with a raw block";
        let payload = vzstd_container(plaintext);
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([5; 20]),
            offset: 0,
            compressed_size: payload.len() as u64,
            uncompressed_size: plaintext.len() as u64,
            checksum: adler32_checksum(plaintext),
            compression: ChunkCompression::Vzstd,
        };
        assert_eq!(
            decode_chunk(&payload, &metadata, None, DecodeLimits::default()).unwrap(),
            plaintext
        );

        let key = [0x31_u8; 32];
        let iv = [0x41_u8; 16];
        let encrypted = encrypt_chunk_for_fixture(&payload, &key, &iv).unwrap();
        let encrypted_metadata = ManifestChunk {
            id: ChunkId::from_bytes([0x15; 20]),
            offset: 0,
            compressed_size: encrypted.len() as u64,
            uncompressed_size: plaintext.len() as u64,
            checksum: adler32_checksum(plaintext),
            compression: ChunkCompression::Vzstd,
        };
        assert_eq!(
            decode_chunk(
                &encrypted,
                &encrypted_metadata,
                Some(&key),
                DecodeLimits::default()
            )
            .unwrap(),
            plaintext
        );
    }

    #[test]
    fn deterministic_chunk_corpus_never_panics_or_exceeds_tiny_limits() {
        let key = [0x5a; 32];
        let valid_stored = b"small stored chunk".to_vec();
        let valid_vzstd = vzstd_container(b"small zstd chunk");
        let encrypted = encrypt_chunk_for_fixture(&valid_stored, &key, &[0x3c; 16]).unwrap();
        let seeds = [
            (valid_stored, ChunkCompression::Stored, None),
            (valid_vzstd, ChunkCompression::Vzstd, None),
            (encrypted, ChunkCompression::Stored, Some(&key)),
        ];
        for (payload, compression, key) in seeds {
            for end in 0..=payload.len() {
                let truncated = &payload[..end];
                let metadata = ManifestChunk {
                    id: ChunkId::from_bytes([0xa5; ChunkId::LEN]),
                    offset: 0,
                    compressed_size: truncated.len() as u64,
                    uncompressed_size: 16,
                    checksum: 0,
                    compression,
                };
                assert_chunk_corpus_case(truncated, &metadata, key);
            }
            for index in 0..payload.len() {
                let mut corrupted = payload.clone();
                corrupted[index] ^= 0xff;
                let metadata = ManifestChunk {
                    id: ChunkId::from_bytes([0x5a; ChunkId::LEN]),
                    offset: 0,
                    compressed_size: corrupted.len() as u64,
                    uncompressed_size: 16,
                    checksum: 0,
                    compression,
                };
                assert_chunk_corpus_case(&corrupted, &metadata, key);
            }
        }

        let oversized = vec![0; TINY_DECODE_LIMITS.max_compressed_bytes as usize + 1];
        let oversized_metadata = ManifestChunk {
            id: ChunkId::from_bytes([0xff; ChunkId::LEN]),
            offset: 0,
            compressed_size: oversized.len() as u64,
            uncompressed_size: 1,
            checksum: 0,
            compression: ChunkCompression::Stored,
        };
        assert!(matches!(
            catch_unwind(|| decode_chunk(
                &oversized,
                &oversized_metadata,
                None,
                TINY_DECODE_LIMITS
            )),
            Ok(Err(DepotError::CompressedLimitExceeded { .. }))
        ));

        let mut rng = CorpusRng::new(0x6368_756e_6b5f_667a);
        for case in 0..384 {
            let payload = rng.bytes(TINY_DECODE_LIMITS.max_compressed_bytes as usize + 1);
            let compression = match case % 4 {
                0 => ChunkCompression::Stored,
                1 => ChunkCompression::Vzstd,
                2 => ChunkCompression::Vzip,
                _ => ChunkCompression::ZipStored,
            };
            let metadata = ManifestChunk {
                id: ChunkId::from_bytes([case as u8; ChunkId::LEN]),
                offset: rng.next_u64(),
                compressed_size: if case % 3 == 0 {
                    rng.next_u64()
                } else {
                    payload.len() as u64
                },
                uncompressed_size: match case % 5 {
                    0 => u64::MAX,
                    1 => TINY_DECODE_LIMITS.max_decompressed_bytes + 1,
                    _ => rng.next_u64() % (TINY_DECODE_LIMITS.max_decompressed_bytes + 1),
                },
                checksum: rng.next_u64() as u32,
                compression,
            };
            let key = (case % 2 == 0).then_some(&key);
            assert_chunk_corpus_case(&payload, &metadata, key);
        }
    }

    #[test]
    fn vzip_cancellation_during_lzma_output_returns_without_retrying() {
        let plaintext = b"cancel at the final LZMA output flush";
        let mut compressed = Vec::new();
        let options = lzma_rs::compress::Options {
            unpacked_size: lzma_rs::compress::UnpackedSize::SkipWritingToHeader,
        };
        lzma_rs::lzma_compress_with_options(&mut Cursor::new(plaintext), &mut compressed, &options)
            .unwrap();
        let mut payload = b"VZa".to_vec();
        payload.extend_from_slice(&[0; 4]);
        payload.extend_from_slice(&compressed);
        payload.extend_from_slice(&[0; 4]);
        payload.extend_from_slice(&(plaintext.len() as u32).to_le_bytes());
        payload.extend_from_slice(b"zv");

        let polls = std::cell::Cell::new(0);
        let result = decode_vzip_cancellable(
            &payload,
            plaintext.len() as u64,
            DecodeLimits::default(),
            &|| {
                let poll = polls.get();
                polls.set(poll + 1);
                // Admit decode, then cancel at the writer. Bound retries so a regression fails
                // promptly instead of hanging inside write_all's Interrupted retry loop.
                assert!(poll < 3, "LZMA output retried terminal cancellation");
                poll != 0
            },
        );

        assert_eq!(result, Err(DepotError::Cancelled));
        assert_eq!(polls.get(), 3);
    }

    #[test]
    fn synthetic_vzip_lzma_fixture_decodes() {
        let plaintext = b"lzma fixture data";
        let mut compressed = Vec::new();
        let options = lzma_rs::compress::Options {
            unpacked_size: lzma_rs::compress::UnpackedSize::SkipWritingToHeader,
        };
        lzma_rs::lzma_compress_with_options(&mut Cursor::new(plaintext), &mut compressed, &options)
            .unwrap();
        let mut payload = b"VZa".to_vec();
        payload.extend_from_slice(&[0; 4]);
        payload.extend_from_slice(&compressed);
        payload.extend_from_slice(&[0; 4]);
        payload.extend_from_slice(&(plaintext.len() as u32).to_le_bytes());
        payload.extend_from_slice(b"zv");
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([6; 20]),
            offset: 0,
            compressed_size: payload.len() as u64,
            uncompressed_size: plaintext.len() as u64,
            checksum: adler32_checksum(plaintext),
            compression: ChunkCompression::Vzip,
        };
        assert_eq!(
            decode_chunk(&payload, &metadata, None, DecodeLimits::default()).unwrap(),
            plaintext
        );

        let key = [0x51_u8; 32];
        let iv = [0x61_u8; 16];
        let encrypted = encrypt_chunk_for_fixture(&payload, &key, &iv).unwrap();
        let encrypted_metadata = ManifestChunk {
            id: ChunkId::from_bytes([0x16; 20]),
            offset: 0,
            compressed_size: encrypted.len() as u64,
            uncompressed_size: plaintext.len() as u64,
            checksum: adler32_checksum(plaintext),
            compression: ChunkCompression::Vzip,
        };
        assert_eq!(
            decode_chunk(
                &encrypted,
                &encrypted_metadata,
                Some(&key),
                DecodeLimits::default()
            )
            .unwrap(),
            plaintext
        );
    }

    #[test]
    fn decompression_limit_is_exact() {
        let plaintext = b"bounded";
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([7; 20]),
            offset: 0,
            compressed_size: plaintext.len() as u64,
            uncompressed_size: plaintext.len() as u64,
            checksum: adler32_checksum(plaintext),
            compression: ChunkCompression::Stored,
        };
        let limits = DecodeLimits {
            max_decompressed_bytes: (plaintext.len() - 1) as u64,
            ..DecodeLimits::default()
        };
        assert!(matches!(
            decode_chunk(plaintext, &metadata, None, limits),
            Err(DepotError::DecompressedLimitExceeded { .. })
        ));

        let limits = DecodeLimits {
            max_compressed_bytes: (plaintext.len() - 1) as u64,
            ..DecodeLimits::default()
        };
        assert!(matches!(
            decode_chunk(plaintext, &metadata, None, limits),
            Err(DepotError::CompressedLimitExceeded { .. })
        ));
    }

    #[test]
    fn invalid_encryption_padding_is_typed() {
        let key = [0x71_u8; 32];
        let iv = [0x81_u8; 16];
        let mut encrypted = encrypt_chunk_for_fixture(b"padding", &key, &iv).unwrap();
        let last = encrypted.len() - 1;
        encrypted[last] = 0;
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([0x17; 20]),
            offset: 0,
            compressed_size: encrypted.len() as u64,
            uncompressed_size: 7,
            checksum: adler32_checksum(b"padding"),
            compression: ChunkCompression::Stored,
        };
        assert!(matches!(
            decode_chunk(&encrypted, &metadata, Some(&key), DecodeLimits::default()),
            Err(DepotError::InvalidPadding)
        ));
    }

    #[test]
    fn adler_checksum_mismatch_is_typed() {
        let plaintext = b"checksum";
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([8; 20]),
            offset: 0,
            compressed_size: plaintext.len() as u64,
            uncompressed_size: plaintext.len() as u64,
            checksum: 0,
            compression: ChunkCompression::Stored,
        };
        assert!(matches!(
            decode_chunk(plaintext, &metadata, None, DecodeLimits::default()),
            Err(DepotError::ChecksumMismatch { .. })
        ));
    }

    fn container_zip_fixture(
        name: &str,
        method: u16,
        stored: &[u8],
        size: u32,
        crc: u32,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let name_bytes = name.as_bytes();
        out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&u32::try_from(stored.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(stored);
        let cd_offset = u32::try_from(out.len()).unwrap();
        out.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&u32::try_from(stored.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(name_bytes);
        let cd_size = u32::try_from(out.len()).unwrap() - cd_offset;
        out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out
    }

    fn deflate_bytes(data: &[u8]) -> Vec<u8> {
        use flate2::write::DeflateEncoder;
        use std::io::Write;
        let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn extracts_a_stored_manifest_entry() {
        let data = b"synthetic manifest body";
        let zip = container_zip_fixture(
            "manifest",
            0,
            data,
            u32::try_from(data.len()).unwrap(),
            crc32(data),
        );
        assert_eq!(
            extract_manifest_container(&zip, ManifestContainerLimits::default()).unwrap(),
            data
        );
    }

    #[test]
    fn extracts_a_deflated_manifest_entry() {
        let data = b"synthetic manifest body that compresses".repeat(4);
        let stored = deflate_bytes(&data);
        let zip = container_zip_fixture(
            "manifest",
            8,
            &stored,
            u32::try_from(data.len()).unwrap(),
            crc32(&data),
        );
        assert_eq!(
            extract_manifest_container(&zip, ManifestContainerLimits::default()).unwrap(),
            data
        );
    }

    #[test]
    fn rejects_a_container_that_escapes_the_archive() {
        let data = b"x";
        let zip = container_zip_fixture("../manifest", 0, data, 1, crc32(data));
        assert!(matches!(
            extract_manifest_container(&zip, ManifestContainerLimits::default()),
            Err(ManifestContainerError::InvalidZip(_))
        ));
    }

    #[test]
    fn rejects_a_manifest_entry_whose_crc_disagrees() {
        let data = b"synthetic manifest body";
        let zip = container_zip_fixture(
            "manifest",
            0,
            data,
            u32::try_from(data.len()).unwrap(),
            0xdead_beef,
        );
        assert!(matches!(
            extract_manifest_container(&zip, ManifestContainerLimits::default()),
            Err(ManifestContainerError::ZipCrcMismatch { .. })
        ));
    }

    #[test]
    fn rejects_an_unsupported_entry_method() {
        let data = b"synthetic manifest body";
        let zip = container_zip_fixture(
            "manifest",
            12,
            data,
            u32::try_from(data.len()).unwrap(),
            crc32(data),
        );
        assert_eq!(
            extract_manifest_container(&zip, ManifestContainerLimits::default()),
            Err(ManifestContainerError::UnsupportedMethod(12))
        );
    }

    #[test]
    fn rejects_a_multi_entry_container() {
        let data = b"first";
        let mut zip = container_zip_fixture(
            "manifest",
            0,
            data,
            u32::try_from(data.len()).unwrap(),
            crc32(data),
        );
        // A second local header where the central directory belongs is not this contract.
        zip.extend_from_slice(b"PK\x03\x04");
        assert!(extract_manifest_container(&zip, ManifestContainerLimits::default()).is_err());
    }

    #[test]
    fn stored_zip_fixture_decodes() {
        let data = b"zip stored";
        let name = b"file.txt";
        let mut zip = Vec::new();
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&20_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&[0; 4]);
        zip.extend_from_slice(&crc32(data).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(name);
        zip.extend_from_slice(data);
        let central_offset = zip.len() as u32;
        zip.extend_from_slice(b"PK\x01\x02");
        zip.extend_from_slice(&20_u16.to_le_bytes());
        zip.extend_from_slice(&20_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&[0; 4]);
        zip.extend_from_slice(&crc32(data).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&0_u32.to_le_bytes());
        zip.extend_from_slice(&0_u32.to_le_bytes());
        zip.extend_from_slice(name);
        let central_size = (zip.len() as u32).saturating_sub(central_offset);
        zip.extend_from_slice(b"PK\x05\x06");
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&1_u16.to_le_bytes());
        zip.extend_from_slice(&1_u16.to_le_bytes());
        zip.extend_from_slice(&central_size.to_le_bytes());
        zip.extend_from_slice(&central_offset.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([9; 20]),
            offset: 0,
            compressed_size: zip.len() as u64,
            uncompressed_size: data.len() as u64,
            checksum: adler32_checksum(data),
            compression: ChunkCompression::ZipStored,
        };
        assert_eq!(
            decode_chunk(&zip, &metadata, None, DecodeLimits::default()).unwrap(),
            data
        );
    }
    /// A one-file manifest whose single chunk states the CRC of the payload it stands for.
    fn checksum_manifest(payload: &[u8]) -> Vec<u8> {
        let size = u64::try_from(payload.len()).unwrap();
        let (mut metadata, mut manifest) = real_manifest_fixture();
        let chunk_size = u32::try_from(payload.len()).unwrap();
        let file = &mut manifest.mappings[0];
        file.size = Some(size);
        file.chunks[0] = ContentManifestChunk {
            sha: Some(vec![3; 20]),
            crc: Some(chunk_checksum(payload)),
            offset: Some(0),
            size_original: Some(chunk_size),
            size_compressed: Some(chunk_size),
        };
        metadata.disk_size_original = Some(size);
        metadata.disk_size_compressed = Some(size);
        let sections = [
            (
                CONTENT_MANIFEST_PAYLOAD_MARKER,
                manifest.into_wire().encode(ProtoLimits::default()).unwrap(),
            ),
            (
                CONTENT_MANIFEST_METADATA_MARKER,
                metadata.into_wire().encode(ProtoLimits::default()).unwrap(),
            ),
            (
                CONTENT_MANIFEST_SIGNATURE_MARKER,
                real_manifest_signature()
                    .into_wire()
                    .encode(ProtoLimits::default())
                    .unwrap(),
            ),
        ];
        let mut envelope = Vec::new();
        for (marker, section) in sections {
            envelope.extend_from_slice(&marker.to_le_bytes());
            envelope.extend_from_slice(&u32::try_from(section.len()).unwrap().to_le_bytes());
            envelope.extend_from_slice(&section);
        }
        envelope.extend_from_slice(&CONTENT_MANIFEST_END_MARKER.to_le_bytes());
        envelope
    }

    #[test]
    fn counts_a_manifests_chunk_checksums_against_the_bytes_a_download_received() {
        let identity = ContentManifestIdentity {
            app_id: AppId::new(7),
            depot_id: DepotId::new(8),
            manifest_id: ManifestId::new(9),
        };
        let payload = b"chunk-bytes";
        let validated = decode_content_manifest_envelope(
            identity,
            &checksum_manifest(payload),
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
        )
        .unwrap();

        let matched = verify_chunk_checksums(&validated, [Some(payload.as_slice())]);
        assert_eq!(matched.matched, 1);
        assert_eq!(matched.mismatched, 0);
        assert_eq!(matched.absent, 0);
        assert_eq!(matched.missing, 0);

        // One flipped byte is a mismatch, not a missing checksum.
        let mut corrupted = payload.to_vec();
        corrupted[0] ^= 0xFF;
        let corrupted = verify_chunk_checksums(&validated, [Some(corrupted.as_slice())]);
        assert_eq!(corrupted.matched, 0);
        assert_eq!(corrupted.mismatched, 1);

        // Bytes that never arrived are missing, never silently equal.
        let absent = verify_chunk_checksums(&validated, std::iter::empty());
        assert_eq!(absent.matched, 0);
        assert_eq!(absent.mismatched, 0);
        assert_eq!(absent.missing, 1);
    }

    #[test]
    fn counts_chunk_checksums_by_outcome() {
        let payload = b"checked bytes";
        let counts = count_chunk_checksums(vec![
            (Some(chunk_checksum(payload)), Some(payload.as_slice())),
            (
                Some(chunk_checksum(payload) ^ 0xFFFF_FFFF),
                Some(payload.as_slice()),
            ),
            (Some(0), Some(payload.as_slice())),
            (None, Some(payload.as_slice())),
            (Some(chunk_checksum(payload)), None),
        ]);
        assert_eq!(counts.matched, 1);
        assert_eq!(counts.mismatched, 1);
        assert_eq!(counts.absent, 2);
        assert_eq!(counts.missing, 1);
        assert_eq!(counts.total(), 5);
    }

    #[test]
    fn a_manifest_without_supplied_bytes_reports_every_checksummed_chunk_as_missing() {
        let manifest = real_manifest_envelope();
        let validated = decode_content_manifest_envelope(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &manifest,
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
        )
        .unwrap();
        let counts = verify_chunk_checksums(&validated, std::iter::empty());
        assert_eq!(counts.matched, 0);
        assert_eq!(counts.mismatched, 0);
        assert_eq!(counts.absent, 0);
        assert_eq!(counts.missing, 1);
        assert_eq!(counts.total(), 1);
    }
    #[test]
    fn the_two_decoders_agree_on_the_reference_envelope() {
        let key = [7_u8; 32];
        let iv = [9_u8; 16];
        let plaintext = b"chunk payload bytes";
        let encrypted = encrypt_manifest_filename_for_fixture(plaintext, &key, &iv).unwrap();
        // A filename and a depot chunk share one envelope, so the chunk decoder the download path already
        // uses and the name decoder must accept the same ciphertext.
        assert_eq!(decrypt_chunk_payload(&encrypted, &key).unwrap(), plaintext);
        assert_eq!(
            decrypt_manifest_filename(&encrypted, &key).unwrap(),
            String::from_utf8(plaintext.to_vec()).unwrap()
        );
    }

    #[test]
    fn computes_steams_chunk_checksum() {
        assert_eq!(chunk_checksum(b""), 0);
        assert_eq!(chunk_checksum(b"a"), 0x0061_0061);
        // A payload larger than the modulus exercises the reduction rather than only the first block. The
        // vectors were computed with an independent implementation of the same definition.
        let payload = vec![0xFF_u8; 1024];
        assert_eq!(chunk_checksum(&payload), 0x75a6_fc2d);
        assert_eq!(chunk_checksum(b"chunk payload bytes"), 0x49cc_076a);
    }
    #[test]
    fn converts_a_validated_manifest_into_the_download_model() {
        let validated = decode_content_manifest_envelope(
            ContentManifestIdentity {
                app_id: AppId::new(7),
                depot_id: DepotId::new(8),
                manifest_id: ManifestId::new(9),
            },
            &real_manifest_envelope(),
            ContentManifestDecodeLimits::default(),
            ContentManifestLimits::default(),
        )
        .unwrap();
        let download = validated_to_download_manifest(&validated);
        assert_eq!(download.app_id, AppId::new(7));
        assert_eq!(download.depot_id, DepotId::new(8));
        assert_eq!(download.manifest_id, ManifestId::new(9));
        assert_eq!(download.files.len(), 1);
        let file = &download.files[0];
        assert_eq!(file.path.as_str(), "media/demo.bin");
        assert_eq!(file.chunks.len(), 1);
        // A real manifest records no compression, so the placeholder is `Stored` and the decoder reads the
        // payload's own magic; every other field crosses unchanged.
        assert_eq!(file.chunks[0].compression, ChunkCompression::Stored);
        assert_eq!(file.chunks[0].checksum, 0x1122_3344);
        assert_eq!(file.chunks[0].uncompressed_size, 4);
        assert_eq!(file.chunks[0].compressed_size, 5);
        assert_eq!(file.size, validated.files()[0].size());
    }

    /// The redaction-safe descriptor a decode failure travels as, asserted per rejection.
    ///
    /// A host reads the word this function returns as the whole reason a fetched manifest was refused, so a
    /// variant without its own word - or a fall-through to the catch-all - has to fail here, not silently
    /// report only that something was rejected.
    #[test]
    fn every_manifest_rejection_names_its_own_kind() {
        let manifest_cases: [(ContentManifestError, &str); 32] = [
            (ContentManifestError::InvalidLimits, "manifest_limits"),
            (
                ContentManifestError::InvalidDecodeLimits,
                "manifest_decode_limits",
            ),
            (ContentManifestError::DecodeFailed, "manifest_decode"),
            (
                ContentManifestError::AllocationFailed,
                "manifest_allocation",
            ),
            (
                ContentManifestError::DecodedMemoryEstimateExceeded {
                    requested: 1,
                    limit: 0,
                },
                "manifest_memory",
            ),
            (
                ContentManifestError::MissingMetadata("depot_id"),
                "depot_id",
            ),
            (
                ContentManifestError::MissingMetadata("manifest_id"),
                "manifest_id",
            ),
            (
                ContentManifestError::MissingSignature,
                "manifest_signature_missing",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::InvalidKeyLength),
                "manifest_filename_key",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::TooShort),
                "manifest_filename_too_short",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::NotBlockAligned),
                "manifest_filename_alignment",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::TooLong),
                "manifest_filename_too_long",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::InvalidPadding),
                "manifest_filename_padding",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::InvalidUtf8),
                "manifest_filename_utf8",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::DecodedTooLong),
                "manifest_filename_decoded_too_long",
            ),
            (
                ContentManifestError::FilenameDecryption(FilenameDecryptError::InvalidBase64(
                    StoredNameShape::default(),
                )),
                "manifest_filename_base64",
            ),
            (
                ContentManifestError::IdentityMismatch("depot id"),
                "depot id",
            ),
            (
                ContentManifestError::FilenamesEncrypted,
                "manifest_filenames_encrypted",
            ),
            (
                ContentManifestError::TooManyFiles { count: 1, limit: 0 },
                "manifest_too_many_files",
            ),
            (
                ContentManifestError::TooManyChunks {
                    file: 0,
                    count: 1,
                    limit: 0,
                },
                "manifest_too_many_chunks",
            ),
            (
                ContentManifestError::TooManyTotalChunks { count: 1, limit: 0 },
                "manifest_too_many_total_chunks",
            ),
            (
                ContentManifestError::MissingFilename { file: 0 },
                "manifest_missing_filename",
            ),
            (
                ContentManifestError::MissingFileSize { file: 0 },
                "manifest_missing_file_size",
            ),
            (
                ContentManifestError::InvalidPath { file: 0 },
                "manifest_invalid_path",
            ),
            (
                ContentManifestError::PathCollision { file: 0 },
                "manifest_path_collision",
            ),
            (
                ContentManifestError::InvalidHash {
                    file: 0,
                    field: "content",
                },
                "manifest_invalid_hash",
            ),
            (
                ContentManifestError::NonPortablePath { file: 0 },
                "manifest_non_portable_path",
            ),
            (
                ContentManifestError::UnsupportedLinkTarget { file: 0 },
                "manifest_link_target",
            ),
            (
                ContentManifestError::MissingChunkField {
                    file: 0,
                    chunk: 0,
                    field: "crc",
                },
                "manifest_missing_chunk_field",
            ),
            (
                ContentManifestError::InvalidChunkId {
                    file: 0,
                    chunk: 0,
                    length: 0,
                },
                "manifest_invalid_chunk_id",
            ),
            (
                ContentManifestError::InvalidChunkLayout {
                    file: 0,
                    chunk: 0,
                    reason: "zero_size",
                    file_size: 0,
                    offset: 0,
                    size_original: 0,
                    size_compressed: 0,
                },
                "zero_size",
            ),
            (
                ContentManifestError::SizeLimitExceeded {
                    kind: SizeKind::Manifest,
                    requested: 1,
                    limit: 0,
                },
                "manifest_size_limit",
            ),
        ];
        for (error, expected) in manifest_cases {
            assert_eq!(
                downloaded_manifest_rejection(&DownloadedManifestError::Manifest(error)),
                expected
            );
        }

        let more_manifest_cases: [(ContentManifestError, &str); 10] = [
            (
                ContentManifestError::MetadataMismatch {
                    field: "gid_manifest",
                    expected: 1,
                    actual: 2,
                },
                "manifest_metadata_mismatch",
            ),
            (
                ContentManifestError::UniqueChunkCountMismatch {
                    expected: 1,
                    actual: 2,
                },
                "manifest_unique_chunk_count",
            ),
            (
                ContentManifestError::DuplicateEnvelopeSection { section: "payload" },
                "manifest_envelope_duplicate",
            ),
            (
                ContentManifestError::MissingEnvelopeSection { section: "payload" },
                "manifest_envelope_missing",
            ),
            (
                ContentManifestError::TruncatedEnvelope {
                    field: "end marker",
                },
                "manifest_envelope_truncated",
            ),
            (
                ContentManifestError::EnvelopeSectionTooLarge {
                    section: "payload",
                    length: 1,
                    limit: 0,
                },
                "manifest_envelope_section_size",
            ),
            (
                ContentManifestError::EnvelopeTrailingBytes { count: 1 },
                "manifest_envelope_trailing",
            ),
            (
                ContentManifestError::ArithmeticOverflow,
                "manifest_overflow",
            ),
            (ContentManifestError::IdentityMismatch("app id"), "app id"),
            (
                ContentManifestError::IdentityMismatch("manifest id"),
                "manifest id",
            ),
        ];
        for (error, expected) in more_manifest_cases {
            assert_eq!(
                downloaded_manifest_rejection(&DownloadedManifestError::Manifest(error)),
                expected
            );
        }

        let container_cases: [(ManifestContainerError, &str); 17] = [
            (
                ManifestContainerError::InvalidZip("missing local-file signature"),
                "missing local-file signature",
            ),
            (
                ManifestContainerError::InvalidZip("encrypted or data-descriptor entry"),
                "encrypted or data-descriptor entry",
            ),
            (
                ManifestContainerError::InvalidZip("stored entry has unequal sizes"),
                "stored entry has unequal sizes",
            ),
            (
                ManifestContainerError::InvalidZip("deflate stream failed"),
                "deflate stream failed",
            ),
            (
                ManifestContainerError::InvalidZip("entry size does not match the header"),
                "entry size does not match the header",
            ),
            (
                ManifestContainerError::InvalidZip("missing end-of-central-directory record"),
                "missing end-of-central-directory record",
            ),
            (
                ManifestContainerError::InvalidZip("missing central directory"),
                "missing central directory",
            ),
            (
                ManifestContainerError::InvalidZip(
                    "central directory name does not match the entry",
                ),
                "central directory name does not match the entry",
            ),
            (
                ManifestContainerError::InvalidZip(
                    "central directory CRC does not match the entry",
                ),
                "central directory CRC does not match the entry",
            ),
            (
                ManifestContainerError::InvalidZip("trailing bytes after the end record"),
                "trailing bytes after the end record",
            ),
            (
                ManifestContainerError::InvalidZip("container structure rejected"),
                "container structure rejected",
            ),
            (
                ManifestContainerError::UnexpectedEntryCount { count: 2, limit: 1 },
                "container_entry_count",
            ),
            (
                ManifestContainerError::EntryLimitExceeded {
                    requested: 1,
                    limit: 0,
                },
                "container_entry_limit",
            ),
            (
                ManifestContainerError::ContainerLimitExceeded {
                    requested: 1,
                    limit: 0,
                },
                "container_size_limit",
            ),
            (
                ManifestContainerError::ZipCrcMismatch {
                    expected: 1,
                    actual: 2,
                },
                "container_crc",
            ),
            (
                ManifestContainerError::ArithmeticOverflow,
                "container_overflow",
            ),
            (
                ManifestContainerError::UnsupportedMethod(12),
                "container_method",
            ),
        ];
        for (error, expected) in container_cases {
            assert_eq!(
                downloaded_manifest_rejection(&DownloadedManifestError::Container(error)),
                expected
            );
        }
    }
}
