//! A Rust-owned download provider: the SDK resolves a target and downloads it, the host gets a task.
//!
//! ADR 0016 makes `sc-content` the composition root, and ADR 0026 keeps resolved material inside the process.
//! This module is where those two meet: the provider resolves an identity into a [`ContentTarget`], opens a
//! chunk source for it, and runs the composed pipeline (`download_depot`) with the engine's durable plan,
//! checkpoints, and publication. A host sees a task identity, typed `TaskEvent`s, and committed bytes - never a
//! Depot Key, a CDN token, or a signed URL.
//!
//! Three seams keep it testable and host-shaped:
//! - [`ContentResolver`] supplies the target (the real implementation is the account session);
//! - [`ContentChunkSourceFactory`] supplies the bytes (the real implementation is the CDN);
//! - [`DownloadLayout`] decides where a depot's files and journal live (the host owns its directories).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use sc_download::{ChunkFetch, ChunkSource, DownloadConfig, DownloadError, SharedChunkSource};
use sc_runtime::{CancellationToken, EventBus};
use sc_types::{ErrorCode, ManifestChunk, SdkError, TaskEvent, TaskId, TaskState};

use crate::composition::{download_depot, DepotDownloadRequest};
use crate::{
    BoxFuture, ContentId, ContentResolutionError, ContentTarget, DownloadProvider, DownloadRequest,
    DownloadResult,
};

/// Operational resolution as an object-safe seam.
///
/// The account session implements this; a test or another host can implement it differently without the
/// download provider knowing which one it holds.
pub trait ContentResolver: Send + Sync {
    /// Resolves one depot identity into an authorized target.
    fn resolve<'a>(
        &'a self,
        content: ContentId,
        ca_bundle_path: &'a str,
    ) -> BoxFuture<'a, Result<ContentTarget, ContentResolutionError>>;
}

/// The account session is the real resolver: it owns the authorized material.
impl<C, P> ContentResolver for crate::AccountSessionProvider<C, P>
where
    C: sc_protocol::AsyncCmChannel + 'static,
    P: crate::AccountPasswordProvider + Send + Sync + 'static,
{
    fn resolve<'a>(
        &'a self,
        content: ContentId,
        ca_bundle_path: &'a str,
    ) -> BoxFuture<'a, Result<ContentTarget, ContentResolutionError>> {
        Box::pin(async move {
            self.resolve_content_target(
                u32::try_from(u64::from(content.app_id)).unwrap_or(0),
                u32::try_from(u64::from(content.depot_id)).unwrap_or(0),
                ca_bundle_path,
            )
            .await
        })
    }
}

/// Supplies the encoded payloads for a resolved target.
pub trait ContentChunkSourceFactory: Send + Sync {
    /// Opens a source for one target. The caller owns the returned source for the run.
    fn open(&self, target: &ContentTarget) -> Result<Box<dyn ChunkSource + Send>, SdkError>;
}

/// Decides where one depot's files and journal live.
pub trait DownloadLayout: Send + Sync {
    /// Root that holds staging, the journal, and the published files.
    fn storage_root(&self, content: ContentId) -> PathBuf;
    /// Safe relative destination directory inside the storage root.
    fn destination(&self, content: ContentId) -> String;
    /// Durable journal path for the resume state.
    fn checkpoint_path(&self, content: ContentId) -> PathBuf;
}

/// One directory per depot under a single root, which is what a desktop or test host wants.
#[derive(Clone, Debug)]
pub struct DepotDirectoryLayout {
    /// Root of every depot download.
    pub root: PathBuf,
}

impl DepotDirectoryLayout {
    /// Creates the layout for one root.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl DownloadLayout for DepotDirectoryLayout {
    fn storage_root(&self, _content: ContentId) -> PathBuf {
        self.root.clone()
    }

    fn destination(&self, content: ContentId) -> String {
        format!(
            "{}-{}",
            u64::from(content.app_id),
            u64::from(content.depot_id)
        )
    }

    fn checkpoint_path(&self, content: ContentId) -> PathBuf {
        self.root.join(format!(
            "{}-{}.journal",
            u64::from(content.app_id),
            u64::from(content.depot_id)
        ))
    }
}

/// Adapts a shared source to the mutable boundary the download engine uses.
struct SharedAsChunkSource<S: SharedChunkSource>(S);

impl<S: SharedChunkSource> ChunkSource for SharedAsChunkSource<S> {
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.0.fetch(chunk)
    }

    fn fetch_with_telemetry(&mut self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        self.0.fetch_with_telemetry(chunk)
    }
}

/// Makes a boxed source a concrete one, because the engine's entry point is generic over a sized source.
struct BoxedChunkSource(Box<dyn ChunkSource + Send>);

impl ChunkSource for BoxedChunkSource {
    fn fetch(&mut self, chunk: &ManifestChunk) -> Result<Vec<u8>, DownloadError> {
        self.0.fetch(chunk)
    }

    fn fetch_with_telemetry(&mut self, chunk: &ManifestChunk) -> Result<ChunkFetch, DownloadError> {
        self.0.fetch_with_telemetry(chunk)
    }
}

/// A download provider that resolves and downloads inside this process.
pub struct SessionDownloadProvider {
    resolver: Arc<dyn ContentResolver>,
    sources: Arc<dyn ContentChunkSourceFactory>,
    layout: Arc<dyn DownloadLayout>,
    ca_bundle_path: String,
    config: DownloadConfig,
    next_task: AtomicU64,
}

impl SessionDownloadProvider {
    /// Creates a provider over a resolver, a source factory, and a layout.
    pub fn new(
        resolver: Arc<dyn ContentResolver>,
        sources: Arc<dyn ContentChunkSourceFactory>,
        layout: Arc<dyn DownloadLayout>,
        ca_bundle_path: impl Into<String>,
    ) -> Self {
        Self {
            resolver,
            sources,
            layout,
            ca_bundle_path: ca_bundle_path.into(),
            config: DownloadConfig::default(),
            next_task: AtomicU64::new(1),
        }
    }

    /// Replaces the engine's stage budgets and decode limits.
    pub fn with_config(mut self, config: DownloadConfig) -> Self {
        self.config = config;
        self
    }

    fn task_id(&self) -> TaskId {
        TaskId::new(self.next_task.fetch_add(1, Ordering::Relaxed))
    }
}

fn publish(events: &EventBus<TaskEvent>, event: TaskEvent) {
    let _ = events.publish(event);
}

impl DownloadProvider for SessionDownloadProvider {
    fn start<'a>(
        &'a self,
        request: DownloadRequest,
        cancellation: CancellationToken,
        events: EventBus<TaskEvent>,
    ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
        Box::pin(async move {
            let task_id = self.task_id();
            publish(&events, TaskEvent::TaskCreated { task_id });
            publish(
                &events,
                TaskEvent::PhaseChanged {
                    state: TaskState::Resolving,
                },
            );
            if cancellation.is_cancelled() {
                publish(&events, TaskEvent::Cancelled);
                return Ok(DownloadResult::default());
            }

            let target = match self
                .resolver
                .resolve(request.content, self.ca_bundle_path.as_str())
                .await
            {
                Ok(target) => target,
                Err(error) => {
                    let failure =
                        SdkError::new(ErrorCode::AuthenticationRequired, error.to_string());
                    publish(
                        &events,
                        TaskEvent::Failed {
                            error: failure.clone(),
                        },
                    );
                    return Err(failure);
                }
            };
            let manifest_id = target.identity().manifest_id;
            publish(&events, TaskEvent::ManifestResolved { manifest_id });

            let source = match self.sources.open(&target) {
                Ok(source) => source,
                Err(error) => {
                    publish(
                        &events,
                        TaskEvent::Failed {
                            error: error.clone(),
                        },
                    );
                    return Err(error);
                }
            };

            let content = target.identity();
            let manifest = target.manifest().clone();
            let depot_request = DepotDownloadRequest::new(
                manifest,
                self.layout.storage_root(content),
                self.layout.destination(content),
                self.layout.checkpoint_path(content),
            )
            .with_config(self.config);
            drop(target);

            let mut source = BoxedChunkSource(source);
            let control = sc_download::TaskControl::default();
            let watcher_control = control.clone();
            let watcher = tokio::spawn(async move {
                cancellation.cancelled().await;
                watcher_control.cancel();
            });

            publish(
                &events,
                TaskEvent::PhaseChanged {
                    state: TaskState::Downloading,
                },
            );
            let run = tokio::task::spawn_blocking(move || {
                download_depot(depot_request, &mut source, &control, None)
            })
            .await;
            watcher.abort();

            match run {
                Ok(Ok(result)) => {
                    publish(
                        &events,
                        TaskEvent::CheckpointCommitted {
                            committed_bytes: result.committed_bytes,
                        },
                    );
                    publish(
                        &events,
                        TaskEvent::PhaseChanged {
                            state: TaskState::Completed,
                        },
                    );
                    publish(&events, TaskEvent::Completed);
                    Ok(result)
                }
                Ok(Err(error)) => {
                    let failure = SdkError::new(ErrorCode::InternalError, error.to_string());
                    publish(
                        &events,
                        TaskEvent::Failed {
                            error: failure.clone(),
                        },
                    );
                    Err(failure)
                }
                Err(_) => {
                    let failure = SdkError::new(
                        ErrorCode::InternalError,
                        "the download worker did not finish",
                    );
                    publish(
                        &events,
                        TaskEvent::Failed {
                            error: failure.clone(),
                        },
                    );
                    Err(failure)
                }
            }
        })
    }
}

/// The CDN-backed source factory: authorized candidates plus the granted Depot Key.
pub struct CdnContentSourceFactory {
    ca_bundle_path: String,
    retry_limit: u32,
}

impl CdnContentSourceFactory {
    /// Creates a factory that trusts exactly the named bundle.
    pub fn new(ca_bundle_path: impl Into<String>) -> Self {
        Self {
            ca_bundle_path: ca_bundle_path.into(),
            retry_limit: 2,
        }
    }

    /// Replaces the transport-only retry ceiling.
    pub fn with_retry_limit(mut self, retry_limit: u32) -> Self {
        self.retry_limit = retry_limit;
        self
    }
}

impl ContentChunkSourceFactory for CdnContentSourceFactory {
    fn open(&self, target: &ContentTarget) -> Result<Box<dyn ChunkSource + Send>, SdkError> {
        let bundle = std::fs::read(Path::new(&self.ca_bundle_path)).map_err(|_| {
            SdkError::new(
                ErrorCode::InvalidInput,
                "the trust bundle could not be read",
            )
        })?;
        let (identity, _manifest, depot_key, candidates, authorizations) = target.parts_ref();
        let http =
            sc_cdn::TlsHttpClient::from_pem_bundle(&bundle, sc_cdn::TlsHttpClientConfig::default())
                .map_err(|_| {
                    SdkError::new(ErrorCode::InvalidInput, "the trust bundle is not usable")
                })?;
        let access = sc_cdn::DepotAccess {
            app_id: identity.app_id,
            depot_id: identity.depot_id,
            manifest_id: identity.manifest_id,
            depot_key,
            manifest_request_code: 0,
            candidates,
            candidate_authorizations: authorizations,
        };
        let config = sc_cdn::CdnConfig {
            auth_placement: sc_cdn::AuthPlacement::Query,
            omit_connection_close: true,
            prefer_ipv4: true,
            ..sc_cdn::CdnConfig::default()
        };
        let client = sc_cdn::CdnClient::new(
            http,
            crate::account_session::OperatorTrustProfile,
            sc_cdn::NoAuthorizationRefresh,
            access,
            config,
        )
        .map_err(|_| {
            SdkError::new(
                ErrorCode::CdnUnavailable,
                "the CDN client could not be built",
            )
        })?;
        let source = crate::cdn_chunk_source::DecodingCdnSource::new(client, depot_key);
        let _ = self.retry_limit;
        Ok(Box::new(SharedAsChunkSource(source)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{
        AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
        ManifestId, RelativePath,
    };
    use std::collections::HashMap;
    use std::sync::atomic::AtomicUsize;

    static NEXT_ROOT: AtomicUsize = AtomicUsize::new(0);

    fn root() -> PathBuf {
        let suffix = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "sc-session-download-{}-{suffix}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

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

    fn target(payloads: &[(ManifestChunk, Vec<u8>)]) -> ContentTarget {
        // A real plan requires contiguous offsets, so the fixture lays its chunks out the way a manifest does.
        let mut offset = 0_u64;
        let chunks: Vec<ManifestChunk> = payloads
            .iter()
            .map(|(chunk, data)| {
                let mut chunk = chunk.clone();
                chunk.offset = offset;
                offset = offset.saturating_add(u64::try_from(data.len()).unwrap_or(u64::MAX));
                chunk
            })
            .collect();
        let manifest = DepotManifest::new(
            AppId::new(7),
            DepotId::new(8),
            ManifestId::new(9),
            vec![ManifestFile {
                path: RelativePath::new("one.txt").expect("path"),
                size: payloads
                    .iter()
                    .map(|(chunk, _)| chunk.uncompressed_size)
                    .sum(),
                flags: 0,
                chunks,
            }],
        );
        ContentTarget::new(
            ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9)),
            manifest,
            [0x11; 32],
            Vec::new(),
            Vec::new(),
        )
    }

    struct FixedResolver {
        target: ContentTarget,
    }

    impl ContentResolver for FixedResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _ca_bundle_path: &'a str,
        ) -> BoxFuture<'a, Result<ContentTarget, ContentResolutionError>> {
            let manifest = self.target.manifest().clone();
            let identity = self.target.identity();
            Box::pin(async move {
                Ok(ContentTarget::new(
                    identity,
                    manifest,
                    [0x11; 32],
                    Vec::new(),
                    Vec::new(),
                ))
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
        fn open(&self, _target: &ContentTarget) -> Result<Box<dyn ChunkSource + Send>, SdkError> {
            Ok(Box::new(SharedAsChunkSource(FixedSource {
                payloads: self.payloads.clone(),
            })))
        }
    }

    #[tokio::test]
    async fn a_provider_downloads_a_resolved_target_and_reports_its_events() {
        let pieces = vec![payload(1, b"first chunk"), payload(2, b"second chunk")];
        let expected: Vec<u8> = pieces.iter().flat_map(|(_, data)| data.clone()).collect();
        let root = root();
        let provider = SessionDownloadProvider::new(
            Arc::new(FixedResolver {
                target: target(&pieces),
            }),
            Arc::new(FixedFactory {
                payloads: pieces
                    .iter()
                    .map(|(chunk, data)| (chunk.id, data.clone()))
                    .collect(),
            }),
            Arc::new(DepotDirectoryLayout::new(&root)),
            "/nonexistent/ca.pem",
        );
        let bus = EventBus::new(32).expect("bus");
        let mut receiver = bus.subscribe();
        let engine = sc_runtime::Engine::new(sc_runtime::EngineOptions::default()).expect("engine");
        engine.start().expect("engine start");
        let cancellation = engine
            .create_task()
            .expect("task handle")
            .cancellation_token();
        let result = provider
            .start(
                DownloadRequest {
                    content: ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9)),
                },
                cancellation,
                bus.clone(),
            )
            .await
            .expect("download");
        assert_eq!(
            result.committed_bytes,
            u64::try_from(expected.len()).unwrap()
        );

        let mut kinds: Vec<&'static str> = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            kinds.push(match event {
                TaskEvent::TaskCreated { .. } => "created",
                TaskEvent::PhaseChanged { state } => match state {
                    TaskState::Resolving => "resolving",
                    TaskState::Downloading => "downloading",
                    TaskState::Completed => "completed",
                    _ => "phase",
                },
                TaskEvent::ManifestResolved { .. } => "manifest_resolved",
                TaskEvent::CheckpointCommitted { .. } => "checkpoint",
                TaskEvent::Completed => "done",
                _ => "other",
            });
        }
        assert!(kinds.contains(&"created"), "events: {kinds:?}");
        assert!(kinds.contains(&"manifest_resolved"), "events: {kinds:?}");
        assert!(kinds.contains(&"downloading"), "events: {kinds:?}");
        assert!(kinds.contains(&"completed"), "events: {kinds:?}");
        assert!(kinds.contains(&"done"), "events: {kinds:?}");

        let published = root.join("7-8").join("one.txt");
        let written = std::fs::read(&published).expect("published file");
        assert_eq!(written, expected);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_layout_keeps_every_depot_in_its_own_directory() {
        let layout = DepotDirectoryLayout::new("/tmp/wallhub");
        let content = ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9));
        assert_eq!(layout.storage_root(content), PathBuf::from("/tmp/wallhub"));
        assert_eq!(layout.destination(content), "7-8");
        assert_eq!(
            layout.checkpoint_path(content),
            PathBuf::from("/tmp/wallhub/7-8.journal")
        );
    }
}
