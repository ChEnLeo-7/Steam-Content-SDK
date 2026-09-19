use crate::ChunkReader;
use sc_types::{ChunkId, ManifestChunk};
use std::fmt;

/// Untrusted bytes loaded from persistent cache storage.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheEntry {
    pub chunk_id: ChunkId,
    pub decoded_size: u64,
    pub checksum: u32,
    pub bytes: Vec<u8>,
}

/// An entry whose identity, length, and Steam checksum have been validated.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedCacheEntry(CacheEntry);

impl ValidatedCacheEntry {
    pub fn as_entry(&self) -> &CacheEntry {
        &self.0
    }
}

/// Persistent cache boundary. Implementations must durably replace an entry as one atomic action.
pub trait CacheStore {
    type Error;

    fn load(&mut self, chunk_id: ChunkId) -> Result<Option<CacheEntry>, Self::Error>;
    fn publish_atomic(&mut self, entry: &ValidatedCacheEntry) -> Result<(), Self::Error>;
}

#[derive(Debug)]
pub enum CachedChunkError<SourceError, StoreError> {
    Source(SourceError),
    Store(StoreError),
    InvalidSource(&'static str),
    ArithmeticOverflow,
}

impl<S: fmt::Display, C: fmt::Display> fmt::Display for CachedChunkError<S, C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => write!(formatter, "chunk source failed: {error}"),
            Self::Store(error) => write!(formatter, "cache store failed: {error}"),
            Self::InvalidSource(reason) => write!(formatter, "invalid source chunk: {reason}"),
            Self::ArithmeticOverflow => formatter.write_str("cache arithmetic overflowed"),
        }
    }
}

impl<S: std::error::Error + 'static, C: std::error::Error + 'static> std::error::Error
    for CachedChunkError<S, C>
{
}

/// Read-through persistent chunk cache with validation before use and atomic publication.
pub struct CachingChunkReader<R, C> {
    source: R,
    store: C,
    corrupt_entries: u64,
}

impl<R, C> CachingChunkReader<R, C> {
    pub const fn new(source: R, store: C) -> Self {
        Self {
            source,
            store,
            corrupt_entries: 0,
        }
    }

    pub const fn corrupt_entries(&self) -> u64 {
        self.corrupt_entries
    }

    pub fn into_parts(self) -> (R, C) {
        (self.source, self.store)
    }
}

impl<R: ChunkReader, C: CacheStore> ChunkReader for CachingChunkReader<R, C> {
    type Error = CachedChunkError<R::Error, C::Error>;

    fn read_chunk(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        if let Some(entry) = self.store.load(chunk.id).map_err(CachedChunkError::Store)? {
            match validate_entry(chunk, entry) {
                Ok(entry) => return Ok(entry.0.bytes),
                Err(()) => {
                    self.corrupt_entries = self
                        .corrupt_entries
                        .checked_add(1)
                        .ok_or(CachedChunkError::ArithmeticOverflow)?;
                }
            }
        }

        let bytes = self
            .source
            .read_chunk(chunk)
            .map_err(CachedChunkError::Source)?;
        let decoded_size =
            u64::try_from(bytes.len()).map_err(|_| CachedChunkError::ArithmeticOverflow)?;
        let entry = CacheEntry {
            chunk_id: chunk.id,
            decoded_size,
            checksum: steam_adler32(&bytes),
            bytes,
        };
        let validated = validate_entry(chunk, entry)
            .map_err(|()| CachedChunkError::InvalidSource("metadata or checksum mismatch"))?;
        self.store
            .publish_atomic(&validated)
            .map_err(CachedChunkError::Store)?;
        Ok(validated.0.bytes)
    }
}

fn validate_entry(chunk: &ManifestChunk, entry: CacheEntry) -> Result<ValidatedCacheEntry, ()> {
    let actual_size = u64::try_from(entry.bytes.len()).map_err(|_| ())?;
    if entry.chunk_id != chunk.id
        || entry.decoded_size != chunk.uncompressed_size
        || actual_size != entry.decoded_size
        || entry.checksum != chunk.checksum
        || steam_adler32(&entry.bytes) != entry.checksum
    {
        return Err(());
    }
    Ok(ValidatedCacheEntry(entry))
}

pub(crate) fn steam_adler32(bytes: &[u8]) -> u32 {
    const BASE: u32 = 65_521;
    let mut first = 0_u32;
    let mut second = 0_u32;
    for byte in bytes {
        first = (first + u32::from(*byte)) % BASE;
        second = (second + first) % BASE;
    }
    (second << 16) | first
}
