//! An operational content target: everything one authorized depot download needs, kept in-process.
//!
//! The diagnostics probes in `account_session` deliberately return *facts about* a run - counts, shapes,
//! redacted labels - because their output is evidence. A download needs the material itself: the decoded
//! manifest, the Depot key, and the authorized CDN candidates. This module is that operational counterpart.
//!
//! Nothing here formats its own material. [`ContentTarget`] implements `Debug` by hand so a log line, a panic
//! message, or a test failure can print a target without printing a key, a host, or a token. The pieces a CDN
//! client needs leave only through the crate-internal [`ContentTarget::into_parts`], so a host can only ever
//! hold the target as a whole.

use std::fmt;

use sc_cdn::{CandidateAuthorization, CdnCandidate};
use sc_types::{AppId, DepotId, DepotManifest, ManifestId};

use crate::ContentId;

/// The stage a content resolution stopped at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentResolutionStage {
    /// The session was not authenticated when resolution started.
    NotAuthenticated,
    /// Product info did not name a default-branch manifest for the depot.
    ProductInfo,
    /// The Manifest Request Code was refused or absent.
    ManifestRequestCode,
    /// No usable CDN content server was returned.
    ContentServers,
    /// The Depot Key was refused.
    DepotKey,
    /// The manifest container could not be fetched.
    ManifestFetch,
    /// The manifest container was fetched but could not be decoded.
    ManifestDecode,
    /// The Workshop item's details did not name a consumer App.
    WorkshopDetails,
    /// The engine holds no session provider, so product info cannot be read at all.
    SessionUnavailable,
    /// The consumer App's product info declares no Workshop depot.
    WorkshopDepot,
    /// The Workshop depot declares no manifest for the requested branch.
    ManifestIdentity,
    /// The engine was closed when resolution started.
    Closed,
}

impl ContentResolutionStage {
    /// A stable, secret-free name for diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotAuthenticated => "not_authenticated",
            Self::ProductInfo => "product_info",
            Self::ManifestRequestCode => "manifest_request_code",
            Self::ContentServers => "content_servers",
            Self::DepotKey => "depot_key",
            Self::ManifestFetch => "manifest_fetch",
            Self::ManifestDecode => "manifest_decode",
            Self::WorkshopDetails => "workshop_details",
            Self::SessionUnavailable => "session_unavailable",
            Self::WorkshopDepot => "workshop_depot",
            Self::ManifestIdentity => "manifest_identity",
            Self::Closed => "closed",
        }
    }
}

/// Why a content resolution stopped. Carries a stage and Steam's result code, never material.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentResolutionError {
    /// The stage that failed.
    pub stage: ContentResolutionStage,
    /// Steam's `EResult` when the failure answered with one.
    pub result: Option<i32>,
}

impl fmt::Display for ContentResolutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "content resolution failed at {}",
            self.stage.as_str()
        )?;
        match self.result {
            Some(result) => write!(formatter, " (result={result})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for ContentResolutionError {}

/// One authorized depot, ready to download or stream inside this process.
pub struct ContentTarget {
    identity: ContentId,
    manifest: DepotManifest,
    depot_key: [u8; 32],
    candidates: Vec<CdnCandidate>,
    authorizations: Vec<CandidateAuthorization>,
}

impl ContentTarget {
    pub(crate) fn new(
        identity: ContentId,
        manifest: DepotManifest,
        depot_key: [u8; 32],
        candidates: Vec<CdnCandidate>,
        authorizations: Vec<CandidateAuthorization>,
    ) -> Self {
        Self {
            identity,
            manifest,
            depot_key,
            candidates,
            authorizations,
        }
    }

    /// The depot identity this target authorizes.
    pub const fn identity(&self) -> ContentId {
        self.identity
    }

    /// The decoded manifest.
    pub const fn manifest(&self) -> &DepotManifest {
        &self.manifest
    }

    /// Number of files the manifest describes.
    pub fn files(&self) -> usize {
        self.manifest.files.len()
    }

    /// Number of chunks across every file.
    pub fn chunks(&self) -> usize {
        self.manifest
            .files
            .iter()
            .map(|file| file.chunks.len())
            .sum()
    }

    /// Number of authorized CDN candidates, in preference order.
    pub fn candidate_count(&self) -> usize {
        self.candidates.len()
    }

    /// Total bytes the manifest states for its files.
    pub fn total_bytes(&self) -> u64 {
        self.manifest
            .files
            .iter()
            .fold(0_u64, |total, file| total.saturating_add(file.size))
    }

    /// Consumes the target into the pieces a CDN client needs.
    ///
    /// Crate-internal on purpose: a caller outside this crate sees a target as one value and cannot peel the
    /// Depot key out of it.
    /// Borrows the pieces a CDN client needs, cloning only what its constructor owns.
    ///
    /// Crate-internal on purpose: a caller outside this crate sees a target as one value and cannot peel the
    /// Depot key out of it.
    pub(crate) fn parts_ref(
        &self,
    ) -> (
        ContentId,
        &DepotManifest,
        [u8; 32],
        Vec<CdnCandidate>,
        Vec<CandidateAuthorization>,
    ) {
        (
            self.identity,
            &self.manifest,
            self.depot_key,
            self.candidates.clone(),
            self.authorizations.clone(),
        )
    }
}

impl fmt::Debug for ContentTarget {
    /// Prints the identity and the shape of the target, never its material.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentTarget")
            .field("app_id", &u64::from(self.identity.app_id))
            .field("depot_id", &u64::from(self.identity.depot_id))
            .field("manifest_id", &u64::from(self.identity.manifest_id))
            .field("files", &self.files())
            .field("chunks", &self.chunks())
            .field("total_bytes", &self.total_bytes())
            .field("candidates", &self.candidates.len())
            .field("depot_key_bits", &(self.depot_key.len() * 8))
            .finish()
    }
}

/// Builds a target identity from raw Steam identifiers.
pub(crate) fn content_identity(app_id: u32, depot_id: u32, manifest_id: u64) -> ContentId {
    ContentId::new(
        AppId::new(u64::from(app_id)),
        DepotId::new(u64::from(depot_id)),
        ManifestId::new(manifest_id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_types::{ManifestChunk, ManifestFile, RelativePath};

    fn chunk(id: u8, size: u32) -> ManifestChunk {
        ManifestChunk {
            id: sc_types::ChunkId::from_bytes([id; 20]),
            offset: 0,
            compressed_size: u64::from(size),
            uncompressed_size: u64::from(size),
            checksum: u32::from(id),
            compression: sc_types::ChunkCompression::Stored,
        }
    }

    fn manifest() -> DepotManifest {
        DepotManifest {
            app_id: AppId::new(431_960),
            depot_id: DepotId::new(431_961),
            manifest_id: ManifestId::new(7),
            files: vec![ManifestFile {
                path: RelativePath::new("scene.pkg").expect("path"),
                size: 4096,
                flags: 0,
                chunks: vec![chunk(1, 2048), chunk(2, 2048)],
            }],
        }
    }

    fn target() -> ContentTarget {
        ContentTarget::new(
            content_identity(431_960, 431_961, 7),
            manifest(),
            [0xAB; 32],
            Vec::new(),
            Vec::new(),
        )
    }

    #[test]
    fn a_target_reports_its_shape() {
        let target = target();
        assert_eq!(u64::from(target.identity().app_id), 431_960);
        assert_eq!(target.files(), 1);
        assert_eq!(target.chunks(), 2);
        assert_eq!(target.total_bytes(), 4096);
    }

    #[test]
    fn debug_never_prints_material() {
        let text = format!("{:?}", target());
        assert!(
            text.contains("depot_key_bits: 256"),
            "shape is reported: {text}"
        );
        assert!(
            !text.contains("171") && !text.contains("ab") && !text.contains("AB"),
            "a target must not print key bytes: {text}"
        );
    }

    #[test]
    fn a_resolution_error_names_its_stage_and_never_material() {
        let error = ContentResolutionError {
            stage: ContentResolutionStage::ManifestDecode,
            result: Some(9),
        };
        assert_eq!(
            error.to_string(),
            "content resolution failed at manifest_decode (result=9)"
        );
        assert_eq!(error.stage.as_str(), "manifest_decode");
    }

    #[test]
    fn workshop_stages_name_the_fact_that_was_missing() {
        // Each Workshop stage has its own stable name, so a caller reads which fact stopped resolution
        // instead of parsing text or receiving a zero identity.
        for (stage, name) in [
            (ContentResolutionStage::WorkshopDetails, "workshop_details"),
            (
                ContentResolutionStage::SessionUnavailable,
                "session_unavailable",
            ),
            (ContentResolutionStage::WorkshopDepot, "workshop_depot"),
            (
                ContentResolutionStage::ManifestIdentity,
                "manifest_identity",
            ),
            (ContentResolutionStage::Closed, "closed"),
        ] {
            assert_eq!(stage.as_str(), name);
        }
    }
}
