//! Chunk sources that fetch through the CDN: one for readers that need decoded payloads, one for the
//! download engine that decodes what it fetches.

use sc_cdn::{AuthorizationRefresher, CdnClient, HttpClient, TrustProvider};
use sc_download::{ChunkSource, DownloadError, SharedChunkSource};
use sc_types::ManifestChunk;
use std::sync::Mutex;

/// Fetches chunks through a CDN client and hands the **encoded** payloads a download engine decodes.
///
/// The download engine owns decoding - its `ChunkSource` contract is "a source of encoded payloads", and it
/// applies the manifest's compressed size, the payload's own compression magic, and the decompressed checksum
/// together in one step. Handing it a source that had already decoded, which is what a range reader needs
/// because it validates the decompressed checksum, made every chunk fail the engine's compressed-size check
/// before a byte was written; a device reading reported it as `content corrupted: encoded size is 46356,
/// expected 46416` - the decoded length beside the encoded one.
pub struct EncodedCdnSource<H, T, A> {
    client: Mutex<CdnClient<H, T, A>>,
}

impl<H, T, A> EncodedCdnSource<H, T, A> {
    /// Wraps a client.
    pub const fn new(client: CdnClient<H, T, A>) -> Self {
        Self {
            client: Mutex::new(client),
        }
    }
}

impl<H, T, A> ChunkSource for EncodedCdnSource<H, T, A>
where
    H: HttpClient + Send,
    T: TrustProvider + Send,
    A: AuthorizationRefresher + Send,
{
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        let mut client = self
            .client
            .lock()
            .map_err(|_| DownloadError::Source("chunk source lock is poisoned".to_owned()))?;
        client
            .fetch_chunk(chunk.id, chunk.compressed_size)
            .map_err(source_failure)
    }
}

/// Maps one CDN failure onto the family a retry decision reads.
///
/// The CDN client has already walked every candidate by the time it returns, so what remains is whether this
/// failure could differ on a fresh pass: a dropped socket or a timeout may, while a status, a malformed answer,
/// an invalid range, or a refused authorization is the service's own answer. Keeping the two apart is what stops
/// a permanent failure being repeated once per outer attempt - and, for a range reader, what stops a playback
/// failure costing four full passes over the candidate set.
fn source_failure(error: sc_cdn::CdnError) -> DownloadError {
    if error.is_transient() {
        DownloadError::Source(error.to_string())
    } else {
        DownloadError::SourcePermanent(error.to_string())
    }
}

/// Fetches chunks through a CDN client and hands back decoded payloads.
///
/// A streaming reader validates a chunk against the checksum the manifest states, and that checksum covers
/// the **decompressed** payload, so the source has to decode before returning: fetch, decrypt, decompress
/// by the payload's own magic, and verify against the manifest's checksum. The client is behind a mutex
/// because this boundary is shared, which serializes fetches and is the honest cost of that sharing.
pub struct DecodingCdnSource<H, T, A> {
    client: Mutex<CdnClient<H, T, A>>,
    depot_key: [u8; 32],
}

impl<H, T, A> DecodingCdnSource<H, T, A> {
    /// Wraps a client and the granted Depot key.
    pub const fn new(client: CdnClient<H, T, A>, depot_key: [u8; 32]) -> Self {
        Self {
            client: Mutex::new(client),
            depot_key,
        }
    }
}

/// The same source through the owned reader trait, so a factory whose caller holds a `Box<dyn ChunkSource>`
/// (the range-stream plane) can hand out decoded payloads too.
impl<H, T, A> ChunkSource for DecodingCdnSource<H, T, A>
where
    H: HttpClient + Send,
    T: TrustProvider + Send,
    A: AuthorizationRefresher + Send,
{
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        SharedChunkSource::fetch(self, chunk)
    }
}

impl<H, T, A> SharedChunkSource for DecodingCdnSource<H, T, A>
where
    H: HttpClient + Send,
    T: TrustProvider + Send,
    A: AuthorizationRefresher + Send,
{
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        let mut client = self
            .client
            .lock()
            .map_err(|_| DownloadError::Source("chunk source lock is poisoned".to_owned()))?;
        let payload = client
            .fetch_chunk(chunk.id, chunk.compressed_size)
            .map_err(source_failure)?;
        decode_payload(&payload, chunk, &self.depot_key)
    }
}

/// Decodes one fetched payload against the manifest's own checksum and size.
///
/// A decode failure is the manifest and the payload disagreeing about the content, so it keeps the typed
/// [`DownloadError::Decode`] family (`ContentCorrupted`) instead of collapsing into a generic source string,
/// which the FFI publishes as a network family. The distinction is what a host uses to decide whether
/// retrying the fetch can help.
fn decode_payload(
    payload: &[u8],
    chunk: &ManifestChunk,
    depot_key: &[u8; 32],
) -> Result<Vec<u8>, DownloadError> {
    sc_depot::decode_self_describing_chunk(
        payload,
        chunk.uncompressed_size,
        chunk.checksum,
        depot_key,
        sc_depot::DecodeLimits::default(),
    )
    .map_err(DownloadError::Decode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{ChunkCompression, ChunkId};

    fn chunk_of(checksum: u32) -> ManifestChunk {
        ManifestChunk {
            id: ChunkId::from_bytes([3; 20]),
            offset: 0,
            compressed_size: 16,
            uncompressed_size: 16,
            checksum,
            compression: ChunkCompression::Stored,
        }
    }

    /// A payload that does not decode is a content failure, not a transport one: the family the FFI carries is
    /// `ContentCorrupted` and its retry advice is "never", so a host does not re-fetch a corrupt chunk forever.
    #[test]
    fn a_payload_that_fails_to_decode_keeps_the_content_corrupted_family() {
        let error = decode_payload(&[0_u8; 16], &chunk_of(0), &[0_u8; 32])
            .expect_err("a payload that does not decode must fail");
        assert_eq!(error.code(), sc_types::ErrorCode::ContentCorrupted);
        assert!(!error.sdk_error().is_retryable());
    }
}
