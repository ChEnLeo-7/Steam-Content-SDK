//! Range streaming over one manifest file: the streaming family's composition root.
//!
//! A player does not want a depot downloaded; it wants a byte range of one file, served from the same chunk
//! pipeline and the same cache the download plane uses. This module composes exactly that from the host-owned
//! pieces an engine already holds - a resolver that authorizes content and a factory that opens a bounded chunk
//! source - so a host never assembles a CDN client, a manifest lookup, or a cache itself.
//!
//! Nothing here exposes a Depot Key, a CDN token, or a URL: the caller names content and a file path and gets
//! bytes back.

use sc_download::{ChunkFetch, DownloadError, SharedChunkSource};
use sc_stream::{RangeStream, RangeStreamConfig};
use sc_types::{ErrorCode, SdkError};
use sc_types::{ManifestChunk, RelativePath};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::{
    chunk_reader::SourceChunkReader, ContentChunkSourceFactory, ContentError, ContentId,
    ContentResolver,
};

pub use crate::chunk_reader::MAX_STREAM_RETRY_LIMIT;

/// Owns one factory-opened source so both planes can hold it: a stream reads it, a download shares it.
///
/// A factory hands out a source that is already safe to read from several workers - the CDN source's own client
/// pool provides that - so sharing costs no lock here. Wrapping it in one would re-serialize exactly what the
/// pool exists to overlap.
pub struct SharedOpenedSource {
    inner: Box<dyn SharedChunkSource + Send + Sync>,
}

impl SharedOpenedSource {
    /// Wraps one opened source.
    pub fn new(source: Box<dyn SharedChunkSource + Send + Sync>) -> Self {
        Self { inner: source }
    }
}

impl SharedChunkSource for SharedOpenedSource {
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.inner.fetch(chunk)
    }

    fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        self.inner.fetch_with_telemetry(chunk)
    }

    fn fetch_with_telemetry_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_transport::OperationCancellation,
    ) -> Result<ChunkFetch, DownloadError> {
        self.inner
            .fetch_with_telemetry_cancellable(chunk, cancellation)
    }
}

/// A bounded read-through range stream over one manifest file of one authorized depot.
pub type ContentRangeStream = RangeStream<SourceChunkReader<SharedOpenedSource>>;

/// Cloneable cancellation control checked before every range-stream fetch and retry.
#[derive(Clone, Debug, Default)]
pub struct ContentStreamCancellation {
    cancelled: Arc<AtomicBool>,
    transport: sc_cdn::HttpCancellation,
}

impl ContentStreamCancellation {
    /// Requests that this stream stop before its next source fetch.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.transport.cancel();
    }

    /// Whether cancellation has already been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

struct CancellableSourceFactory<'a> {
    inner: &'a dyn ContentChunkSourceFactory,
    cancellation: ContentStreamCancellation,
}

impl ContentChunkSourceFactory for CancellableSourceFactory<'_> {
    fn open(
        &self,
        target: &crate::ContentTarget,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        self.open_with_transport(
            target,
            sc_download::MAX_PROCESS_CHUNK_CONCURRENCY,
            self.cancellation.transport.clone(),
        )
    }

    fn open_with_budget(
        &self,
        target: &crate::ContentTarget,
        fetch_window: usize,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        self.open_with_transport(target, fetch_window, self.cancellation.transport.clone())
    }

    fn open_with_transport(
        &self,
        target: &crate::ContentTarget,
        fetch_window: usize,
        transport_cancellation: sc_cdn::HttpCancellation,
    ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
        Ok(Box::new(CancellableSource {
            inner: self
                .inner
                .open_with_transport(target, fetch_window, transport_cancellation)?,
            cancellation: self.cancellation.clone(),
        }))
    }
}

struct CancellableSource {
    inner: Box<dyn SharedChunkSource + Send + Sync>,
    cancellation: ContentStreamCancellation,
}

impl SharedChunkSource for CancellableSource {
    fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.check_cancelled()?;
        self.inner.fetch(chunk)
    }

    fn fetch_with_telemetry(&self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        self.check_cancelled()?;
        self.inner.fetch_with_telemetry(chunk)
    }

    fn fetch_with_telemetry_cancellable(
        &self,
        chunk: &ManifestChunk,
        cancellation: &sc_transport::OperationCancellation,
    ) -> Result<ChunkFetch, DownloadError> {
        self.check_cancelled()?;
        let linked =
            sc_transport::OperationCancellation::linked(&self.cancellation.transport, cancellation);
        let result = self.inner.fetch_with_telemetry_cancellable(chunk, &linked);
        cancellation
            .record_received_bytes(usize::try_from(linked.received_bytes()).unwrap_or(usize::MAX));
        result
    }
}

impl CancellableSource {
    fn check_cancelled(&self) -> Result<(), DownloadError> {
        if self.cancellation.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        Ok(())
    }
}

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
            Self::UnsafePath | Self::UnknownFile | Self::InvalidConfiguration => {
                ErrorCode::InvalidInput
            }
            Self::Source => ErrorCode::CdnUnavailable,
        }
    }
}

/// Retry and cancellation policy for one session-backed range stream.
pub struct ContentStreamControl {
    pub retry_limit: u32,
    pub cancellation: ContentStreamCancellation,
}

/// Opens a range stream whose source checks [ContentStreamCancellation] before every fetch and retry.
pub async fn open_cancellable_content_range_stream(
    resolver: &dyn ContentResolver,
    sources: &dyn ContentChunkSourceFactory,
    content: ContentId,
    file_path: &str,
    trust_roots_pem: &[u8],
    config: RangeStreamConfig,
    control: ContentStreamControl,
) -> Result<ContentRangeStream, ContentError> {
    let ContentStreamControl {
        retry_limit,
        cancellation,
    } = control;
    let sources = CancellableSourceFactory {
        inner: sources,
        cancellation,
    };
    open_content_range_stream(
        resolver,
        &sources,
        content,
        file_path,
        trust_roots_pem,
        config,
        retry_limit,
    )
    .await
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
    if retry_limit > MAX_STREAM_RETRY_LIMIT {
        return Err(ContentError::Sdk(SdkError::new(
            ContentStreamError::InvalidConfiguration.error_code(),
            "the range stream retry limit exceeds the absolute maximum",
        )));
    }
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
    use sc_stream::ChunkReader;
    use sc_types::{
        AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
        ManifestId, RelativePath,
    };
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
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

    struct CountingResolver {
        calls: Arc<AtomicUsize>,
    }

    impl ContentResolver for CountingResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> crate::BoxFuture<'a, Result<Arc<crate::ContentTarget>, crate::ContentResolutionError>>
        {
            self.calls.fetch_add(1, AtomicOrdering::Relaxed);
            panic!("an invalid retry limit must be rejected before resolution")
        }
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

    impl SharedChunkSource for FixedSource {
        fn fetch(&self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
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
        ) -> Result<Box<dyn SharedChunkSource + Send + Sync>, SdkError> {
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
        let stream = open_content_range_stream(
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
    async fn a_retry_limit_above_the_absolute_maximum_is_rejected_before_work() {
        let calls = Arc::new(AtomicUsize::new(0));
        let resolver = CountingResolver {
            calls: Arc::clone(&calls),
        };
        let factory = FixedFactory { payloads: data() };
        let error = open_content_range_stream(
            &resolver,
            &factory,
            ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9)),
            "video/a.bin",
            b"not-a-bundle",
            RangeStreamConfig {
                cache_capacity_bytes: 4096,
            },
            MAX_STREAM_RETRY_LIMIT + 1,
        )
        .await
        .err()
        .expect("an excessive retry limit must not open a stream");

        let ContentError::Sdk(ref inner) = error else {
            panic!("an invalid retry limit must be an SDK error")
        };
        assert_eq!(inner.code, ErrorCode::InvalidInput);
        assert!(error.to_string().contains("retry"));
        assert_eq!(calls.load(AtomicOrdering::Relaxed), 0);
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

    #[test]
    fn cancellation_is_checked_before_a_retry_fetch() {
        struct CancellingSource {
            cancellation: ContentStreamCancellation,
            fetches: Arc<AtomicUsize>,
        }
        impl SharedChunkSource for CancellingSource {
            fn fetch(&self, _chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
                self.fetches.fetch_add(1, AtomicOrdering::Relaxed);
                self.cancellation.cancel();
                Err(DownloadError::Source("transport failure".to_owned()))
            }
        }

        let fetches = Arc::new(AtomicUsize::new(0));
        let cancellation = ContentStreamCancellation::default();
        let source = CancellableSource {
            inner: Box::new(CancellingSource {
                cancellation: cancellation.clone(),
                fetches: Arc::clone(&fetches),
            }),
            cancellation,
        };
        let reader = SourceChunkReader::new(source, 2);

        assert!(matches!(
            reader.read_chunk(&payload(4, b"retry").0),
            Err(DownloadError::Cancelled)
        ));
        assert_eq!(fetches.load(AtomicOrdering::Relaxed), 1);
        assert_eq!(reader.retries(), 1);
    }

    #[test]
    fn linked_transport_bytes_are_projected_to_the_range_request_token() {
        struct PartialSource;
        impl SharedChunkSource for PartialSource {
            fn fetch(&self, _chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
                unreachable!("the cancellable path is required")
            }

            fn fetch_with_telemetry_cancellable(
                &self,
                _chunk: &ManifestChunk,
                cancellation: &sc_transport::OperationCancellation,
            ) -> Result<ChunkFetch, DownloadError> {
                cancellation.record_received_bytes(7);
                Err(DownloadError::Cancelled)
            }
        }

        let source = CancellableSource {
            inner: Box::new(PartialSource),
            cancellation: ContentStreamCancellation::default(),
        };
        let request = sc_transport::OperationCancellation::new();
        assert!(matches!(
            source.fetch_with_telemetry_cancellable(&payload(4, b"partial").0, &request),
            Err(DownloadError::Cancelled)
        ));
        assert_eq!(request.received_bytes(), 7);
    }

    #[test]
    fn cancellation_stops_the_source_before_another_fetch() {
        struct CountingSource(Arc<AtomicUsize>);
        impl SharedChunkSource for CountingSource {
            fn fetch(&self, _chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
                self.0.fetch_add(1, AtomicOrdering::Relaxed);
                Ok(Vec::new())
            }
        }
        let fetches = Arc::new(AtomicUsize::new(0));
        let cancellation = ContentStreamCancellation::default();
        let transport_cancellation = cancellation.transport.clone();
        let source = CancellableSource {
            inner: Box::new(CountingSource(Arc::clone(&fetches))),
            cancellation: cancellation.clone(),
        };
        let chunk = payload(4, b"").0;

        assert!(source.fetch(&chunk).is_ok());
        cancellation.cancel();
        assert!(transport_cancellation.is_cancelled());
        assert!(matches!(
            source.fetch(&chunk),
            Err(DownloadError::Cancelled)
        ));
        assert_eq!(fetches.load(AtomicOrdering::Relaxed), 1);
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
        assert_eq!(inner.code, ErrorCode::ManifestTransportUnavailable);
        assert!(inner.code.default_retry_advice().is_automatic());
        assert!(
            error.to_string().contains("manifest_fetch"),
            "the failure must name the stage: {error}"
        );
    }
}
