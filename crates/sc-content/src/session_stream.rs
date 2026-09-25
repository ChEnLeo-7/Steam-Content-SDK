//! Range streaming over one manifest file: the streaming family's composition root.
//!
//! A player does not want a depot downloaded; it wants a byte range of one file, served from the same chunk
//! pipeline and the same cache the download plane uses. This module composes exactly that from the host-owned
//! pieces an engine already holds - a resolver that authorizes content and a factory that opens a bounded chunk
//! source - so a host never assembles a CDN client, a manifest lookup, or a cache itself.
//!
//! Nothing here exposes a Depot Key, a CDN token, or a URL: the caller names content and a file path and gets
//! bytes back.

use std::sync::Mutex;

use sc_download::{ChunkSource, DownloadError, SharedChunkSource};
use sc_stream::{RangeStream, RangeStreamConfig};
use sc_types::{ErrorCode, SdkError};
use sc_types::{ManifestChunk, RelativePath};

use crate::{
    chunk_reader::SourceChunkReader, ContentChunkSourceFactory, ContentError, ContentId,
    ContentResolver,
};

/// A factory-opened source shared behind one lock, which is the interior mutability a reader needs.
///
/// The download plane owns its source exclusively; a range stream is read from several positions in sequence and
/// may be read from more than one host thread, so the exclusive source is wrapped once instead of being opened
/// per read.
pub struct SharedOpenedSource {
    inner: Mutex<Box<dyn ChunkSource + Send>>,
}

impl SharedOpenedSource {
    /// Wraps one opened source for shared reads.
    pub fn new(source: Box<dyn ChunkSource + Send>) -> Self {
        Self {
            inner: Mutex::new(source),
        }
    }
}

impl SharedChunkSource for SharedOpenedSource {
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        let mut source = self
            .inner
            .lock()
            .map_err(|_| DownloadError::Source("the chunk source lock is poisoned".to_owned()))?;
        source.fetch(chunk)
    }
}

/// A bounded read-through range stream over one manifest file of one authorized depot.
pub type ContentRangeStream = RangeStream<SourceChunkReader<SharedOpenedSource>>;

/// Why a range stream could not be opened.
///
/// This is an internal catalogue, not a public error type: [`open_content_range_stream`] returns
/// [`crate::ContentError`], and a binding matches on that. Each variant carries no host data and supplies the
/// stable code and reason string the returned error is built from, so the words a host reads stay fixed even
/// though the type it matches is the crate's own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentStreamError {
    /// The manifest for the requested content does not describe the requested file.
    UnknownFile,
    /// The file path is not a safe relative path.
    UnsafePath,
    /// The chunk source could not be opened.
    Source,
    /// The cache capacity or retry limit is not usable.
    InvalidConfiguration,
}

impl ContentStreamError {
    /// A redacted, stable reason string safe to surface in diagnostics.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::UnknownFile => "the manifest does not describe the requested file",
            Self::UnsafePath => "the requested file path is not a safe relative path",
            Self::Source => "the chunk source could not be opened",
            Self::InvalidConfiguration => "the range stream configuration is not usable",
        }
    }

    /// The error code a binding should report for this failure.
    pub const fn error_code(self) -> ErrorCode {
        match self {
            Self::UnsafePath | Self::InvalidConfiguration => ErrorCode::InvalidInput,
            Self::UnknownFile => ErrorCode::ManifestUnavailable,
            Self::Source => ErrorCode::CdnUnavailable,
        }
    }
}

/// Resolves one content target, opens its chunk source, and returns a range stream over one file.
///
/// The path is matched against the decoded manifest exactly, so a caller cannot ask for a file the depot does
/// not describe. The trust bundle is the same one the session used; a stream never installs a second one.
pub async fn open_content_range_stream(
    resolver: &dyn ContentResolver,
    sources: &dyn ContentChunkSourceFactory,
    content: ContentId,
    file_path: &str,
    trust_roots_pem: &[u8],
    config: RangeStreamConfig,
    retry_limit: u32,
) -> Result<ContentRangeStream, ContentError> {
    if config.cache_capacity_bytes == 0 {
        return Err(ContentError::Sdk(SdkError::new(
            ContentStreamError::InvalidConfiguration.error_code(),
            ContentStreamError::InvalidConfiguration.reason(),
        )));
    }
    if RelativePath::new(file_path).is_err() {
        return Err(ContentError::Sdk(SdkError::new(
            ContentStreamError::UnsafePath.error_code(),
            ContentStreamError::UnsafePath.reason(),
        )));
    }
    let target = resolver
        .resolve(content, trust_roots_pem)
        .await
        .map_err(|error| {
            // The failing stage's own family, so a network or decode failure is not reported as an
            // unauthenticated session; the message keeps the stage text the resolution already renders.
            ContentError::Sdk(SdkError::new(error.error_code(), error.to_string()))
        })?;
    let file = target
        .manifest()
        .files
        .iter()
        .find(|file| file.path.as_str() == file_path)
        .cloned()
        .ok_or_else(|| {
            ContentError::Sdk(SdkError::new(
                ContentStreamError::UnknownFile.error_code(),
                ContentStreamError::UnknownFile.reason(),
            ))
        })?;
    // The factory's own text says which input it refused, and it carries no key, host, or token: without it a
    // host cannot tell an unusable trust bundle from an unusable CDN authorization.
    let source = sources.open(&target).map_err(|error| {
        ContentError::Sdk(SdkError::new(
            ContentStreamError::Source.error_code(),
            format!("{}: {}", ContentStreamError::Source.reason(), error.summary),
        ))
    })?;
    let shared = SharedOpenedSource::new(source);
    // A manifest whose chunks do not tile the file contiguously is a content-shape problem, not a caller
    // problem: it is reported as an unusable source rather than as an argument error.
    // The stream's own text names the manifest rule it refused ("chunks are not contiguous and ordered"),
    // which is a shape problem rather than a caller problem and is the difference between an unusable
    // manifest and an unusable CDN authorization.
    RangeStream::with_config(file, SourceChunkReader::new(shared, retry_limit), config).map_err(
        |error| {
            ContentError::Sdk(SdkError::new(
                ContentStreamError::Source.error_code(),
                format!("{}: {error}", ContentStreamError::Source.reason()),
            ))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{
        AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
        ManifestId, RelativePath,
    };
    use std::collections::HashMap;
    use std::sync::Arc;

    fn payload(id: u8, text: &[u8]) -> (ManifestChunk, Vec<u8>) {
        let size = u64::try_from(text.len()).unwrap();
        (
            ManifestChunk {
                id: ChunkId::from_bytes([id; 20]),
                offset: 0,
                compressed_size: size,
                uncompressed_size: size,
                checksum: sc_depot::chunk_checksum(text),
                compression: ChunkCompression::Stored,
            },
            text.to_vec(),
        )
    }

    /// A two-file manifest whose chunks are laid out the way a real one is: contiguous within each file.
    fn manifest() -> DepotManifest {
        let mut files = Vec::new();
        let entries: [(&str, &[u8]); 2] =
            [("video/a.bin", b"first-chunk"), ("video/b.bin", b"second")];
        for (index, (path, text)) in entries.into_iter().enumerate() {
            let (chunk, _) = payload(u8::try_from(index + 1).unwrap(), text);
            files.push(ManifestFile {
                path: RelativePath::new(path).unwrap(),
                size: u64::try_from(text.len()).unwrap(),
                flags: 0,
                chunks: vec![chunk],
            });
        }
        DepotManifest::new(AppId::new(7), DepotId::new(8), ManifestId::new(9), files)
    }

    struct FixedResolver {
        manifest: DepotManifest,
    }

    impl ContentResolver for FixedResolver {
        fn resolve<'a>(
            &'a self,
            content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> crate::BoxFuture<'a, Result<Arc<crate::ContentTarget>, crate::ContentResolutionError>>
        {
            let manifest = self.manifest.clone();
            Box::pin(async move {
                Ok(Arc::new(crate::ContentTarget::new(
                    content,
                    manifest,
                    [0x11; 32],
                    12,
                    Vec::new(),
                    Vec::new(),
                )))
            })
        }
    }

    struct RefusingResolver {
        stage: crate::ContentResolutionStage,
    }

    impl ContentResolver for RefusingResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> crate::BoxFuture<'a, Result<Arc<crate::ContentTarget>, crate::ContentResolutionError>>
        {
            let stage = self.stage;
            Box::pin(async move {
                Err(crate::ContentResolutionError {
                    stage,
                    result: None,
                    cdn: Some(crate::CdnFailure {
                        kind: "transport_dns",
                        http_status: None,
                    }),
                    manifest: None,
                })
            })
        }
    }

    struct FixedSource {
        payloads: HashMap<ChunkId, Vec<u8>>,
    }

    impl ChunkSource for FixedSource {
        fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
            self.payloads
                .get(&chunk.id)
                .cloned()
                .ok_or(DownloadError::MissingChunk(chunk.id))
        }
    }

    struct FixedFactory {
        payloads: HashMap<ChunkId, Vec<u8>>,
    }

    impl ContentChunkSourceFactory for FixedFactory {
        fn open(
            &self,
            _target: &crate::ContentTarget,
        ) -> Result<Box<dyn ChunkSource + Send>, SdkError> {
            Ok(Box::new(FixedSource {
                payloads: self.payloads.clone(),
            }))
        }
    }

    fn data() -> HashMap<ChunkId, Vec<u8>> {
        let mut map = HashMap::new();
        for (index, text) in [b"first-chunk".as_slice(), b"second".as_slice()]
            .into_iter()
            .enumerate()
        {
            let (chunk, bytes) = payload(u8::try_from(index + 1).unwrap(), text);
            map.insert(chunk.id, bytes);
        }
        map
    }

    /// A stream serves any range of the named file without downloading the depot, and it only ever asks its
    /// source for the chunks that range needs.
    #[tokio::test]
    async fn a_stream_serves_ranges_of_one_manifest_file() {
        let resolver = FixedResolver {
            manifest: manifest(),
        };
        let factory = FixedFactory { payloads: data() };
        let mut stream = open_content_range_stream(
            &resolver,
            &factory,
            ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9)),
            "video/a.bin",
            b"not-a-bundle",
            RangeStreamConfig {
                cache_capacity_bytes: 4096,
            },
            2,
        )
        .await
        .expect("stream");

        let mut middle = [0_u8; 5];
        let read = stream.read_at(5, &mut middle).expect("read");
        assert_eq!(read, 5);
        assert_eq!(&middle, b"-chun");

        // The same range again is served from the stream's own cache rather than the source.
        let mut again = [0_u8; 5];
        stream.read_at(5, &mut again).expect("read");
        let stats = stream.cache_stats();
        assert!(stats.hits > 0, "a repeated range must hit the cache");

        // A range past the end of the file is a typed error, not a short read.
        let mut past = [0_u8; 4];
        assert!(stream.read_at(11, &mut past).is_err());
    }

    #[tokio::test]
    async fn an_unknown_or_unsafe_path_is_a_typed_failure() {
        let resolver = FixedResolver {
            manifest: manifest(),
        };
        let factory = FixedFactory { payloads: data() };
        let content = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));
        let unknown = open_content_range_stream(
            &resolver,
            &factory,
            content,
            "video/missing.bin",
            b"not-a-bundle",
            RangeStreamConfig {
                cache_capacity_bytes: 4096,
            },
            0,
        )
        .await
        .err()
        .expect("an unknown file must not open a stream");
        assert!(
            unknown.to_string().contains("does not describe"),
            "the failure must name the shape, not a host path"
        );

        let unsafe_path = open_content_range_stream(
            &resolver,
            &factory,
            content,
            "../escape",
            b"not-a-bundle",
            RangeStreamConfig {
                cache_capacity_bytes: 4096,
            },
            0,
        )
        .await
        .err()
        .expect("an unsafe path must not open a stream");
        assert!(unsafe_path.to_string().contains("safe relative"));
    }

    /// A refused resolution keeps the failing stage's own family, so a DNS or TLS failure is not reported as an
    /// unauthenticated session whose advice is to ask the user to sign in again.
    #[tokio::test]
    async fn a_refused_resolution_keeps_the_stage_that_failed() {
        let factory = FixedFactory { payloads: data() };
        let error = open_content_range_stream(
            &RefusingResolver {
                stage: crate::ContentResolutionStage::ManifestFetch,
            },
            &factory,
            ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9)),
            "video/a.bin",
            b"not-a-bundle",
            RangeStreamConfig {
                cache_capacity_bytes: 4096,
            },
            0,
        )
        .await
        .err()
        .expect("a refused resolution must not open a stream");

        let ContentError::Sdk(inner) = &error else {
            panic!("a refused resolution must be an SDK error: {error}");
        };
        assert_eq!(inner.code, ErrorCode::CdnUnavailable);
        assert!(inner.code.default_retry_advice().is_automatic());
        assert!(
            error.to_string().contains("manifest_fetch"),
            "the failure must name the stage: {error}"
        );
    }
}
