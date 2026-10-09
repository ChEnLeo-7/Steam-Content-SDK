use crate::ChunkReader;
use sc_types::{ChunkId, ManifestChunk};
use std::fmt;
use std::sync::Mutex;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheEntry {
    pub chunk_id: ChunkId,
    pub decoded_size: u64,
    pub checksum: u32,
    pub bytes: Vec<u8>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedCacheEntry(CacheEntry);
impl ValidatedCacheEntry {
    pub fn as_entry(&self) -> &CacheEntry {
        &self.0
    }
}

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
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(e) => write!(f, "chunk source failed: {e}"),
            Self::Store(e) => write!(f, "cache store failed: {e}"),
            Self::InvalidSource(r) => write!(f, "invalid source chunk: {r}"),
            Self::ArithmeticOverflow => f.write_str("cache arithmetic overflowed"),
        }
    }
}
impl<S: std::error::Error + 'static, C: std::error::Error + 'static> std::error::Error
    for CachedChunkError<S, C>
{
}

pub struct CachingChunkReader<R, C> {
    inner: Mutex<(R, C, u64)>,
}
impl<R, C> CachingChunkReader<R, C> {
    pub const fn new(source: R, store: C) -> Self {
        Self {
            inner: Mutex::new((source, store, 0)),
        }
    }
    pub fn corrupt_entries(&self) -> u64 {
        self.inner.lock().map(|v| v.2).unwrap_or(u64::MAX)
    }
    pub fn into_parts(self) -> (R, C) {
        let (r, c, _) = self.inner.into_inner().unwrap_or_else(|p| p.into_inner());
        (r, c)
    }
}
impl<R, C> ChunkReader for CachingChunkReader<R, C>
where
    R: ChunkReader + Send + 'static,
    C: CacheStore + Send + 'static,
    R::Error: Send + Sync + 'static,
    C::Error: Send + Sync + 'static,
{
    type Error = CachedChunkError<R::Error, C::Error>;
    fn read_chunk(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, Self::Error> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| CachedChunkError::ArithmeticOverflow)?;
        let (source, store, corrupt) = &mut *inner;
        if let Some(entry) = store.load(chunk.id).map_err(CachedChunkError::Store)? {
            match validate_entry(chunk, entry) {
                Ok(e) => return Ok(e.0.bytes),
                Err(()) => {
                    *corrupt = corrupt
                        .checked_add(1)
                        .ok_or(CachedChunkError::ArithmeticOverflow)?
                }
            }
        }
        let bytes = source.read_chunk(chunk).map_err(CachedChunkError::Source)?;
        let entry = CacheEntry {
            chunk_id: chunk.id,
            decoded_size: u64::try_from(bytes.len())
                .map_err(|_| CachedChunkError::ArithmeticOverflow)?,
            checksum: steam_adler32(&bytes),
            bytes,
        };
        let validated = validate_entry(chunk, entry)
            .map_err(|()| CachedChunkError::InvalidSource("metadata or checksum mismatch"))?;
        store
            .publish_atomic(&validated)
            .map_err(CachedChunkError::Store)?;
        Ok(validated.0.bytes)
    }
}
fn validate_entry(chunk: &ManifestChunk, entry: CacheEntry) -> Result<ValidatedCacheEntry, ()> {
    let actual = u64::try_from(entry.bytes.len()).map_err(|_| ())?;
    if entry.chunk_id != chunk.id
        || entry.decoded_size != chunk.uncompressed_size
        || actual != entry.decoded_size
        || entry.checksum != chunk.checksum
        || steam_adler32(&entry.bytes) != entry.checksum
    {
        return Err(());
    }
    Ok(ValidatedCacheEntry(entry))
}
pub(crate) fn steam_adler32(bytes: &[u8]) -> u32 {
    const BASE: u32 = 65_521;
    let (mut a, mut b) = (0, 0);
    for byte in bytes {
        a = (a + u32::from(*byte)) % BASE;
        b = (b + a) % BASE;
    }
    (b << 16) | a
}
