//! A chunk source that fetches through the CDN and returns decoded payloads.

use sc_cdn::{AuthorizationRefresher, CdnClient, HttpClient, TrustProvider};
use sc_download::{DownloadError, SharedChunkSource};
use sc_types::ManifestChunk;
use std::sync::Mutex;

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
            .map_err(|error| DownloadError::Source(error.to_string()))?;
        sc_depot::decode_self_describing_chunk(
            &payload,
            chunk.uncompressed_size,
            chunk.checksum,
            &self.depot_key,
            sc_depot::DecodeLimits::default(),
        )
        .map_err(|error| DownloadError::Source(error.to_string()))
    }
}
