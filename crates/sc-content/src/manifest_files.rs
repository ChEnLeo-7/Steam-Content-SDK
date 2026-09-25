//! Listing one decoded manifest's files: what a host needs to name a file it cannot see (ADR 0030).
//!
//! A host that wants one file out of a depot - a player naming the video it should stream - cannot read the
//! manifest itself: the manifest is decoded with the Depot Key inside the SDK, and its names may be encrypted on
//! the wire. So the SDK resolves the content and hands back only what a host may see: the relative path exactly
//! as the manifest states it, the size, the manifest's own flags, and how many chunks the file is made of.
//!
//! What the list means is deliberately not decided here. Choosing *which* file is a video, or the largest one,
//! is a product rule; this module only names what the manifest contains.

use sc_types::{ErrorCode, SdkError};

use crate::{ContentError, ContentId, ContentResolver};

/// One file of a decoded manifest, as a host may read it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestFileSummary {
    /// The path exactly as the manifest states it, which is also a valid range-stream file path.
    pub path: String,
    /// The decoded file's size in bytes.
    pub size: u64,
    /// The manifest's own file flags, the directory bit included.
    pub flags: u32,
    /// How many chunks the file is made of.
    pub chunk_count: u32,
}

/// Why a manifest's file list could not be read.
///
/// The variants are stable and carry no host data, so a binding maps them without parsing text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManifestFilesError {
    /// The resolver refused or failed to authorize the requested content.
    Resolution,
}

impl ManifestFilesError {
    /// A redacted, stable reason string safe to surface in diagnostics.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Resolution => "the content target could not be resolved",
        }
    }

    /// The error code a binding should report for this failure.
    pub const fn error_code(self) -> ErrorCode {
        match self {
            Self::Resolution => ErrorCode::AuthenticationRequired,
        }
    }
}

/// Resolves one content target and returns its decoded file list in manifest order.
///
/// The trust bundle is the same one the session used; a listing never installs a second one. The path a caller
/// reads back is the path the manifest itself states, so it can be handed straight to
/// [`crate::open_content_range_stream`] without the caller reconstructing or normalizing anything.
pub async fn list_manifest_files(
    resolver: &dyn ContentResolver,
    content: ContentId,
    trust_roots_pem: &[u8],
) -> Result<Vec<ManifestFileSummary>, ContentError> {
    let target = resolver
        .resolve(content, trust_roots_pem)
        .await
        .map_err(|error| {
            // The failing stage's own family, so a network or decode failure is not reported as an
            // unauthenticated session; the message keeps the stage text the resolution already renders.
            ContentError::Sdk(SdkError::new(error.error_code(), error.to_string()))
        })?;
    Ok(target
        .manifest()
        .files
        .iter()
        .map(|file| ManifestFileSummary {
            path: file.path.as_str().to_owned(),
            size: file.size,
            flags: file.flags,
            chunk_count: u32::try_from(file.chunks.len()).unwrap_or(u32::MAX),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BoxFuture, ContentResolutionError, ContentResolutionStage, ContentTarget};
    use sc_types::{AppId, DepotId, DepotManifest, ManifestFile, ManifestId, RelativePath};

    fn manifest() -> DepotManifest {
        let files = vec![
            ManifestFile {
                path: RelativePath::new("preview.jpg").unwrap(),
                size: 11,
                flags: 0,
                chunks: Vec::new(),
            },
            ManifestFile {
                path: RelativePath::new("video/scene.mp4").unwrap(),
                size: 4_321,
                flags: 1 << 2,
                chunks: Vec::new(),
            },
        ];
        DepotManifest::new(AppId::new(7), DepotId::new(8), ManifestId::new(9), files)
    }

    struct FixedResolver;

    impl ContentResolver for FixedResolver {
        fn resolve<'a>(
            &'a self,
            content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> BoxFuture<'a, Result<ContentTarget, ContentResolutionError>> {
            let manifest = manifest();
            Box::pin(async move {
                Ok(ContentTarget::new(
                    content,
                    manifest,
                    [0x11; 32],
                    12,
                    Vec::new(),
                    Vec::new(),
                ))
            })
        }
    }

    struct RefusingResolver {
        stage: ContentResolutionStage,
    }

    impl ContentResolver for RefusingResolver {
        fn resolve<'a>(
            &'a self,
            _content: ContentId,
            _trust_roots_pem: &'a [u8],
        ) -> BoxFuture<'a, Result<ContentTarget, ContentResolutionError>> {
            let stage = self.stage;
            Box::pin(async move {
                Err(ContentResolutionError {
                    stage,
                    result: None,
                    cdn: None,
                    manifest: None,
                })
            })
        }
    }

    fn content() -> ContentId {
        ContentId::new(AppId::new(7), DepotId::new(8), ManifestId::new(9))
    }

    #[tokio::test]
    async fn the_listing_is_the_manifests_own_files_in_its_own_order() {
        let files = list_manifest_files(&FixedResolver, content(), &[])
            .await
            .expect("a resolved target lists its files");

        assert_eq!(
            vec![
                ManifestFileSummary {
                    path: "preview.jpg".to_owned(),
                    size: 11,
                    flags: 0,
                    chunk_count: 0,
                },
                ManifestFileSummary {
                    path: "video/scene.mp4".to_owned(),
                    size: 4_321,
                    flags: 1 << 2,
                    chunk_count: 0,
                },
            ],
            files
        );
    }

    #[tokio::test]
    async fn a_resolver_that_refuses_keeps_the_stage_that_failed() {
        let error = list_manifest_files(
            &RefusingResolver {
                stage: ContentResolutionStage::SessionUnavailable,
            },
            content(),
            &[],
        )
        .await
        .expect_err("a refused resolution lists nothing");

        // The stage's own family reaches `SdkError.code`, and the message names the stage instead of one
        // constant "could not be resolved" line every failure shared.
        let ContentError::Sdk(inner) = &error else {
            panic!("a refused resolution must be an SDK error: {error}");
        };
        assert_eq!(inner.code, ErrorCode::AuthenticationRequired);
        assert!(
            error.to_string().contains("session_unavailable"),
            "the failure must name the stage: {error}"
        );

        // A network stage keeps the network family, whose retry advice is automatic rather than a user action.
        let error = list_manifest_files(
            &RefusingResolver {
                stage: ContentResolutionStage::ManifestFetch,
            },
            content(),
            &[],
        )
        .await
        .expect_err("a refused resolution lists nothing");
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
