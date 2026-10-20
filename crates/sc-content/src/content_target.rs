//! An operational content target: everything one authorized depot download needs, kept in-process.
//!
//! The diagnostics probes in `account_session` deliberately return *facts about* a run - counts, shapes,
//! redacted labels - because their output is evidence. A download needs the material itself: the decoded
//! manifest, the Depot key, the Manifest Request Code Steam issued for it, and the authorized CDN candidates.
//! This module is that operational counterpart.
//!
//! Nothing here formats its own material. [`ContentTarget`] implements `Debug` by hand so a log line, a panic
//! message, or a test failure can print a target without printing a key, a host, or a token. The pieces a CDN
//! client needs leave only through the crate-internal [`ContentTarget::into_parts`], so a host can only ever
//! hold the target as a whole.

use std::collections::BTreeMap;
use std::fmt;

use sc_cdn::{CandidateAuthorization, CandidateScheme, CdnCandidate};
use sc_types::{AppId, DepotId, DepotManifest, ErrorCode, ManifestId};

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
    /// Authorization belonged to a session or transport generation that was replaced while work was active.
    SessionGenerationLost,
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
            Self::SessionGenerationLost => "session_generation_lost",
        }
    }

    /// The stable error family this stage reports through [`SdkError::code`](sc_types::SdkError::code).
    ///
    /// The family is the coarse half a host switches on - and, through
    /// [`default_retry_advice`](sc_types::ErrorCode::default_retry_advice), the half that decides whether a
    /// retry is worth attempting - while [`as_str`](Self::as_str) stays the precise half in the diagnostic
    /// text. The set is the frozen [`ErrorCode`] list, so two stages may share a family; the point is that a
    /// stage which names a network, image, or decode failure keeps that family instead of being relabelled
    /// [`ErrorCode::AuthenticationRequired`], whose advice is to wait for a user action.
    pub const fn error_code(self) -> ErrorCode {
        match self {
            Self::NotAuthenticated | Self::SessionUnavailable => ErrorCode::AuthenticationRequired,
            Self::SessionGenerationLost => ErrorCode::SessionGenerationLost,
            Self::ContentServers => ErrorCode::ContentDirectoryUnavailable,
            Self::ManifestFetch => ErrorCode::ManifestTransportUnavailable,
            Self::DepotKey | Self::ManifestRequestCode => ErrorCode::DepotAccessDenied,
            Self::ManifestDecode => ErrorCode::ContentCorrupted,
            Self::ProductInfo
            | Self::WorkshopDetails
            | Self::WorkshopDepot
            | Self::ManifestIdentity => ErrorCode::ManifestUnavailable,
            // The frame's own closed state is reported as `SC_STATUS_CLOSED`; the frozen code set has no
            // closed family, and `Cancelled` is the existing family for an operation that stopped without
            // the content itself failing, which is what the FFI translates back to `Closed`.
            Self::Closed => ErrorCode::Cancelled,
        }
    }
}

/// The redacted shape of a CDN request failure a resolution stopped on.
///
/// A CDN node's answer is the one part of a refusal a Steam call cannot state, and it is also the only party
/// that can say whether the request itself was refused or never arrived. It is carried as a short word plus
/// the node's own status and nothing else: no URL, host, token, or request code can reach a host through it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CdnFailure {
    /// Short, stable word naming the kind of failure - the CDN error's variant, or the local step that failed.
    pub kind: &'static str,
    /// The HTTP status a CDN node answered with, when it answered at all.
    pub http_status: Option<u16>,
}

impl fmt::Display for CdnFailure {
    /// One flat, parseable token: the kind, then the node's status after a slash when it answered. The same
    /// shape the diagnostics probes use, so a receipt and a host's own line read alike.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.http_status {
            Some(status) => write!(formatter, "{}/{status}", self.kind),
            None => formatter.write_str(self.kind),
        }
    }
}

/// Why a content resolution stopped. Carries a stage, Steam's result code, the redacted CDN answer when there
/// was one, and the redacted local step a manifest was refused at - never material.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentResolutionError {
    /// The stage that failed.
    pub stage: ContentResolutionStage,
    /// Steam's `EResult` when the failure answered with one.
    pub result: Option<i32>,
    /// The redacted CDN answer when the stage failed on a CDN request rather than on Steam's own reply.
    pub cdn: Option<CdnFailure>,
    /// The redacted reason word when [`ContentResolutionStage::ManifestDecode`] refused a fetched manifest.
    ///
    /// It is a short, stable word naming the local step - the container, envelope, name, or structural rule -
    /// exactly as the diagnostics probes already report a downloaded-manifest rejection. It carries no byte,
    /// path, size, identity, key, or URL from the document, which is what lets a host print the failing stage
    /// and its reason without holding any of the material.
    pub manifest: Option<&'static str>,
}

impl ContentResolutionError {
    /// The stable error family the failing stage reports, so a caller maps a failure without parsing text.
    pub fn error_code(self) -> ErrorCode {
        match (self.stage, self.cdn) {
            (
                ContentResolutionStage::ContentServers,
                Some(CdnFailure {
                    kind:
                        "no_eligible_candidate"
                        | "no_eligible_candidate_proxy"
                        | "no_eligible_candidate_allowed_app",
                    ..
                }),
            ) => ErrorCode::CdnRefused,
            (
                ContentResolutionStage::ManifestFetch,
                Some(CdnFailure {
                    kind: "transport_tls_trust" | "transport_tls_alert" | "trust_bundle",
                    ..
                }),
            ) => ErrorCode::CdnRefused,
            _ => self.stage.error_code(),
        }
    }
}

impl fmt::Display for ContentResolutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "content resolution failed at {}",
            self.stage.as_str()
        )?;
        if let Some(result) = self.result {
            write!(formatter, " (result={result})")?;
        }
        if let Some(cdn) = self.cdn {
            write!(formatter, " (cdn={cdn})")?;
        }
        match self.manifest {
            Some(kind) => write!(formatter, " (manifest={kind})"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for ContentResolutionError {}

/// One not-yet-authorized CDN record retained entirely inside the session process.
#[derive(Clone)]
pub(crate) struct PendingCdnHost {
    pub(crate) token_host: String,
    /// Candidate label, transport host, TLS/HTTP request authority, scheme, and rank.
    pub(crate) candidates: Vec<(String, String, String, CandidateScheme, u32)>,
}

/// Opaque bounded continuation for one generation-bound content-access operation.
#[derive(Clone)]
pub(crate) struct CdnContinuation {
    pub(crate) session_generation: u64,
    pub(crate) transport_generation: u64,
    pub(crate) remaining: Vec<PendingCdnHost>,
    pub(crate) next_host: usize,
    pub(crate) authorized_hosts: usize,
    pub(crate) attempted_hosts: usize,
    pub(crate) max_hosts: usize,
    pub(crate) hosts_per_window: usize,
    pub(crate) directory_refreshed: bool,
}

/// One authorized depot, ready to download or stream inside this process.
#[derive(Clone)]
pub struct ContentTarget {
    identity: ContentId,
    manifest: DepotManifest,
    expected_file_sha1: BTreeMap<sc_types::RelativePath, [u8; 20]>,
    depot_key: [u8; 32],
    /// The code Steam issued for this exact manifest identity, or zero after a verified durable cache hit.
    /// Chunk URLs do not use this value; a manifest fetch refuses the zero sentinel.
    manifest_request_code: u64,
    candidates: Vec<CdnCandidate>,
    authorizations: Vec<CandidateAuthorization>,
    authorization_generation: u64,
    continuation: Option<CdnContinuation>,
}

impl ContentTarget {
    #[cfg(test)]
    pub(crate) fn new(
        identity: ContentId,
        manifest: DepotManifest,
        depot_key: [u8; 32],
        manifest_request_code: u64,
        candidates: Vec<CdnCandidate>,
        authorizations: Vec<CandidateAuthorization>,
    ) -> Self {
        Self::new_with_file_sha1(
            identity,
            manifest,
            BTreeMap::new(),
            depot_key,
            manifest_request_code,
            candidates,
            authorizations,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_file_sha1(
        identity: ContentId,
        manifest: DepotManifest,
        expected_file_sha1: BTreeMap<sc_types::RelativePath, [u8; 20]>,
        depot_key: [u8; 32],
        manifest_request_code: u64,
        candidates: Vec<CdnCandidate>,
        authorizations: Vec<CandidateAuthorization>,
        authorization_generation: u64,
    ) -> Self {
        Self {
            identity,
            manifest,
            expected_file_sha1,
            depot_key,
            manifest_request_code,
            candidates,
            authorizations,
            authorization_generation,
            continuation: None,
        }
    }

    pub(crate) fn expected_file_sha1(&self) -> &BTreeMap<sc_types::RelativePath, [u8; 20]> {
        &self.expected_file_sha1
    }

    pub(crate) fn with_continuation(mut self, continuation: CdnContinuation) -> Self {
        self.continuation = Some(continuation);
        self
    }

    pub(crate) fn continuation(&self) -> Option<&CdnContinuation> {
        self.continuation.as_ref()
    }

    pub(crate) fn replacement_access(
        &self,
        candidates: Vec<CdnCandidate>,
        authorizations: Vec<CandidateAuthorization>,
        continuation: CdnContinuation,
    ) -> Self {
        Self {
            identity: self.identity,
            manifest: self.manifest.clone(),
            expected_file_sha1: self.expected_file_sha1.clone(),
            depot_key: self.depot_key,
            manifest_request_code: self.manifest_request_code,
            candidates,
            authorizations,
            authorization_generation: self.authorization_generation,
            continuation: Some(continuation),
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
        u64,
        Vec<CdnCandidate>,
        Vec<CandidateAuthorization>,
        u64,
    ) {
        (
            self.identity,
            &self.manifest,
            self.depot_key,
            self.manifest_request_code,
            self.candidates.clone(),
            self.authorizations.clone(),
            self.authorization_generation,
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
            12,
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
        assert!(
            !text.contains("request_code"),
            "a target must not print the Manifest Request Code: {text}"
        );
    }

    #[test]
    fn continuation_replacement_uses_only_the_new_active_window() {
        let old_candidate = CdnCandidate::new("old", "old.example", "", 0).unwrap();
        let old_authorization = CandidateAuthorization::new(
            "old",
            Some(sc_cdn::Secret::new("old-token").unwrap()),
            Some(10),
        )
        .unwrap();
        let target = ContentTarget::new(
            content_identity(431_960, 431_961, 7),
            manifest(),
            [0xAB; 32],
            12,
            vec![old_candidate],
            vec![old_authorization],
        );
        let new_candidate = CdnCandidate::new("new", "new.example", "", 1).unwrap();
        let new_authorization = CandidateAuthorization::new(
            "new",
            Some(sc_cdn::Secret::new("new-token").unwrap()),
            Some(11),
        )
        .unwrap();
        let continuation = CdnContinuation {
            session_generation: 3,
            transport_generation: 4,
            remaining: Vec::new(),
            next_host: 0,
            authorized_hosts: 2,
            attempted_hosts: 2,
            max_hosts: 8,
            hosts_per_window: 2,
            directory_refreshed: false,
        };

        let replacement =
            target.replacement_access(vec![new_candidate], vec![new_authorization], continuation);
        let (_, _, _, _, candidates, authorizations, _) = replacement.parts_ref();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id(), "new");
        assert_eq!(authorizations[0].candidate_id(), "new");
    }

    #[test]
    fn a_target_carries_the_request_code_a_cdn_client_validates() {
        // A CDN client is built from the target's own material, and its constructor refuses Depot access whose
        // request code is zero even when the client will only ever be asked for chunks. A target that dropped
        // the code could therefore never open a source, so the code travels with the rest of the material and
        // stays behind the crate-internal parts boundary with the Depot key.
        let target = target();
        let (_, _, _, request_code, _, _, _) = target.parts_ref();
        assert_eq!(request_code, 12);
    }

    #[test]
    fn a_resolution_error_names_its_stage_and_never_material() {
        let error = ContentResolutionError {
            stage: ContentResolutionStage::ManifestDecode,
            result: Some(9),
            cdn: None,
            manifest: None,
        };
        assert_eq!(
            error.to_string(),
            "content resolution failed at manifest_decode (result=9)"
        );
        assert_eq!(error.stage.as_str(), "manifest_decode");
    }

    #[test]
    fn a_manifest_token_is_printed_beside_the_stage_and_never_replaces_it() {
        // The token is additive: the stage stays the first thing a reading states, so a host that already
        // switches on `manifest_decode` keeps working while the reason becomes nameable.
        let error = ContentResolutionError {
            stage: ContentResolutionStage::ManifestDecode,
            result: None,
            cdn: None,
            manifest: Some("manifest_path_collision"),
        };
        assert_eq!(
            error.to_string(),
            "content resolution failed at manifest_decode (manifest=manifest_path_collision)"
        );
        // A resolution that failed somewhere else states no manifest token at all, so an old reading and a new
        // one stay comparable. The kinds themselves are asserted where the descriptor maps them, per variant.
        let elsewhere = ContentResolutionError {
            stage: ContentResolutionStage::ManifestFetch,
            result: None,
            cdn: None,
            manifest: None,
        };
        assert_eq!(
            elsewhere.to_string(),
            "content resolution failed at manifest_fetch"
        );
    }

    #[test]
    fn a_cdn_failure_reports_only_its_kind_and_status() {
        // The one reading a Steam-side reply cannot give: what the CDN node itself answered. The word and the
        // status are the whole report - a host prints the line and still holds no host, token, or code.
        assert_eq!(
            CdnFailure {
                kind: "unauthorized",
                http_status: Some(403),
            }
            .to_string(),
            "unauthorized/403"
        );
        // A failure where no node answered - a transport failure or a local client step - states its kind only.
        assert_eq!(
            CdnFailure {
                kind: "transport",
                http_status: None,
            }
            .to_string(),
            "transport"
        );
        let error = ContentResolutionError {
            stage: ContentResolutionStage::ManifestFetch,
            result: None,
            cdn: Some(CdnFailure {
                kind: "unauthorized",
                http_status: Some(403),
            }),
            manifest: None,
        };
        assert_eq!(
            error.to_string(),
            "content resolution failed at manifest_fetch (cdn=unauthorized/403)"
        );
    }

    #[test]
    fn a_resolution_stage_reports_its_own_error_family() {
        // A stage names the coarse family a host switches on, so a network, decode, or entitlement failure
        // never arrives as `AuthenticationRequired` (whose retry advice is "ask the user to sign in again").
        let expected = [
            (
                ContentResolutionStage::NotAuthenticated,
                ErrorCode::AuthenticationRequired,
            ),
            (
                ContentResolutionStage::SessionUnavailable,
                ErrorCode::AuthenticationRequired,
            ),
            (
                ContentResolutionStage::ContentServers,
                ErrorCode::ContentDirectoryUnavailable,
            ),
            (
                ContentResolutionStage::ManifestFetch,
                ErrorCode::ManifestTransportUnavailable,
            ),
            (
                ContentResolutionStage::DepotKey,
                ErrorCode::DepotAccessDenied,
            ),
            (
                ContentResolutionStage::ManifestRequestCode,
                ErrorCode::DepotAccessDenied,
            ),
            (
                ContentResolutionStage::ManifestDecode,
                ErrorCode::ContentCorrupted,
            ),
            (
                ContentResolutionStage::ProductInfo,
                ErrorCode::ManifestUnavailable,
            ),
            (
                ContentResolutionStage::WorkshopDetails,
                ErrorCode::ManifestUnavailable,
            ),
            (
                ContentResolutionStage::WorkshopDepot,
                ErrorCode::ManifestUnavailable,
            ),
            (
                ContentResolutionStage::ManifestIdentity,
                ErrorCode::ManifestUnavailable,
            ),
            (ContentResolutionStage::Closed, ErrorCode::Cancelled),
            (
                ContentResolutionStage::SessionGenerationLost,
                ErrorCode::SessionGenerationLost,
            ),
        ];
        for (stage, code) in expected {
            assert_eq!(stage.error_code(), code, "stage {}", stage.as_str());
        }

        // A network stage must not claim a user action is needed, and a retry must remain automatic.
        let network = ContentResolutionError {
            stage: ContentResolutionStage::ManifestFetch,
            result: None,
            cdn: None,
            manifest: None,
        };
        assert_eq!(
            network.error_code(),
            ErrorCode::ManifestTransportUnavailable
        );
        assert!(network.error_code().default_retry_advice().is_automatic());
    }

    #[test]
    fn permanent_directory_and_tls_trust_refusals_are_not_automatic_transport_retries() {
        for error in [
            ContentResolutionError {
                stage: ContentResolutionStage::ContentServers,
                result: None,
                cdn: Some(CdnFailure {
                    kind: "no_eligible_candidate",
                    http_status: None,
                }),
                manifest: None,
            },
            ContentResolutionError {
                stage: ContentResolutionStage::ManifestFetch,
                result: None,
                cdn: Some(CdnFailure {
                    kind: "transport_tls_trust",
                    http_status: None,
                }),
                manifest: None,
            },
        ] {
            assert_eq!(error.error_code(), ErrorCode::CdnRefused);
            assert!(!error.error_code().default_retry_advice().is_automatic());
        }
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
            (
                ContentResolutionStage::SessionGenerationLost,
                "session_generation_lost",
            ),
        ] {
            assert_eq!(stage.as_str(), name);
        }
    }
}
