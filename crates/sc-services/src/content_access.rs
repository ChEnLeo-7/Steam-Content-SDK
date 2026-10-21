//! Content access orchestration over a host-owned Steam control-plane provider.
//!
//! The provider owns CM connections, approved schemas, authentication, PICS/license resolution,
//! Depot Key retrieval, Manifest Request Code retrieval, Content Directory discovery, and CDN
//! authorization. This module only validates the resulting handoff before the existing CDN and
//! download data plane consumes it.

use sc_cdn::{CandidateAuthorization, CdnError, DepotAccess};
use sc_protocol::{AsyncCmChannel, AsyncCmClient, AsyncCmClientError, ProtoContentServerInfo};
use sc_types::{AppId, DepotId, ManifestId, PackageId};
use std::fmt;
use std::future::Future;
use std::pin::Pin;

/// The content identity requested from the Steam control plane.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContentAccessRequest {
    pub app_id: AppId,
    /// The package whose account license grants access to this content.
    pub package_id: Option<PackageId>,
    pub depot_id: DepotId,
    pub manifest_id: ManifestId,
}

impl ContentAccessRequest {
    /// Creates a request. Zero identities are rejected when the request is resolved.
    pub const fn new(app_id: AppId, depot_id: DepotId, manifest_id: ManifestId) -> Self {
        Self {
            app_id,
            package_id: None,
            depot_id,
            manifest_id,
        }
    }

    /// Associates the request with the package entitlement that must be present on the account.
    pub const fn with_package(mut self, package_id: PackageId) -> Self {
        self.package_id = Some(package_id);
        self
    }

    fn validate(self) -> Result<(), ContentAccessError> {
        if self.app_id.is_zero() {
            return Err(ContentAccessError::InvalidRequest {
                field: ContentIdentityField::App,
            });
        }
        if self.depot_id.is_zero() {
            return Err(ContentAccessError::InvalidRequest {
                field: ContentIdentityField::Depot,
            });
        }
        if self.manifest_id.is_zero() {
            return Err(ContentAccessError::InvalidRequest {
                field: ContentIdentityField::Manifest,
            });
        }
        if self.package_id.is_none() || self.package_id.is_some_and(PackageId::is_zero) {
            return Err(ContentAccessError::InvalidRequest {
                field: ContentIdentityField::Package,
            });
        }
        Ok(())
    }
}

/// The control-plane stage at which a provider failed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ContentAccessStage {
    /// CM connection/session and authentication state.
    Session,
    /// App/license/PICS entitlement resolution.
    License,
    /// Depot decryption key resolution.
    DepotKey,
    /// Manifest request-code resolution.
    ManifestRequestCode,
    /// Content Directory/CDN candidate discovery.
    ContentDirectory,
    /// CDN authorization material resolution.
    CdnAuthorization,
}

/// Sanitized provider failure categories. No provider diagnostic text or secret is retained.
///
/// The `Missing*` variants exist so a caller can tell "this account or response does not carry the
/// material" apart from "the control plane refused the request" and from a transport/protocol
/// defect. None of them asserts that content is unavailable for reasons the SDK cannot observe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentAccessFailure {
    UnsupportedSchema,
    /// The control plane rejected the request as not authorized.
    Unauthorized,
    /// The request did not name the package entitlement required to resolve it.
    PackageEntitlementRequired,
    /// The authenticated account holds no license for the requested package.
    MissingPackageLicense,
    /// The control plane returned no usable Depot Key for the requested depot.
    MissingDepotKey,
    /// The control plane returned no Manifest Request Code for the requested Manifest.
    MissingManifestRequestCode,
    /// The content directory returned no eligible CDN candidate.
    MissingContentDirectoryEntry,
    /// No CDN authorization material was returned for an eligible candidate.
    MissingCdnAuthorization,
    RequiresCallerAction,
    Transport,
    InvalidResponse,
}

/// A typed, secret-free failure reported by the host-owned control-plane provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentAccessProviderError {
    pub stage: ContentAccessStage,
    pub failure: ContentAccessFailure,
}

impl fmt::Display for ContentAccessProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "content access provider failed at {:?}: {:?}",
            self.stage, self.failure
        )
    }
}

impl std::error::Error for ContentAccessProviderError {}

/// The identity field that failed validation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentIdentityField {
    App,
    Package,
    Depot,
    Manifest,
}

/// Errors raised before a resolved access grant crosses into the CDN data plane.
#[derive(Debug, Eq, PartialEq)]
pub enum ContentAccessError {
    InvalidRequest { field: ContentIdentityField },
    Provider(ContentAccessProviderError),
    IdentityMismatch { field: ContentIdentityField },
    ZeroDepotKey,
    InvalidMaterial(CdnError),
}

impl fmt::Display for ContentAccessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest { field } => {
                write!(
                    formatter,
                    "content access request has a zero {field:?} identity"
                )
            }
            Self::Provider(error) => error.fmt(formatter),
            Self::IdentityMismatch { field } => {
                write!(
                    formatter,
                    "content access material does not match {field:?} identity"
                )
            }
            Self::ZeroDepotKey => formatter.write_str("content access returned a zero Depot Key"),
            Self::InvalidMaterial(error) => {
                write!(formatter, "invalid content access material: {error}")
            }
        }
    }
}

impl std::error::Error for ContentAccessError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidMaterial(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ContentAccessProviderError> for ContentAccessError {
    fn from(error: ContentAccessProviderError) -> Self {
        Self::Provider(error)
    }
}

/// A provider-owned control-plane implementation.
///
/// A real implementation can use [`sc_session::SessionController`] and approved typed service
/// messages internally. The interface intentionally has one operation so the CM/PICS/depot/CDN
/// sequence remains behind one deep module seam.
pub trait ContentAccessProvider {
    fn resolve(
        &mut self,
        request: &ContentAccessRequest,
    ) -> Result<DepotAccess, ContentAccessProviderError>;
}

/// A non-blocking control-plane provider for the Rust-owned Tokio composition root.
pub trait AsyncContentAccessProvider: Send + Sync {
    fn resolve<'a>(
        &'a self,
        request: &'a ContentAccessRequest,
    ) -> Pin<Box<dyn Future<Output = Result<DepotAccess, ContentAccessProviderError>> + Send + 'a>>;
}

/// Owns the ordered Steam control-plane sequence behind one async seam.
pub struct AsyncContentAccessClient<C: AsyncCmChannel> {
    client: tokio::sync::Mutex<AsyncCmClient<C>>,
    cell_id: u32,
    max_servers: u32,
}

impl<C: AsyncCmChannel> AsyncContentAccessClient<C> {
    pub fn new(client: AsyncCmClient<C>, cell_id: u32, max_servers: u32) -> Self {
        Self {
            client: tokio::sync::Mutex::new(client),
            cell_id,
            max_servers,
        }
    }
}

impl<C: AsyncCmChannel + 'static> AsyncContentAccessProvider for AsyncContentAccessClient<C> {
    fn resolve<'a>(
        &'a self,
        request: &'a ContentAccessRequest,
    ) -> Pin<Box<dyn Future<Output = Result<DepotAccess, ContentAccessProviderError>> + Send + 'a>>
    {
        Box::pin(async move {
            let mut client = self.client.lock().await;
            let app_id =
                u32::try_from(request.app_id.get()).map_err(|_| ContentAccessProviderError {
                    stage: ContentAccessStage::Session,
                    failure: ContentAccessFailure::InvalidResponse,
                })?;
            let depot_id =
                u32::try_from(request.depot_id.get()).map_err(|_| ContentAccessProviderError {
                    stage: ContentAccessStage::Session,
                    failure: ContentAccessFailure::InvalidResponse,
                })?;
            let package_id = request.package_id.ok_or(ContentAccessProviderError {
                stage: ContentAccessStage::License,
                failure: ContentAccessFailure::PackageEntitlementRequired,
            })?;
            let package_id =
                u32::try_from(package_id.get()).map_err(|_| ContentAccessProviderError {
                    stage: ContentAccessStage::License,
                    failure: ContentAccessFailure::InvalidResponse,
                })?;
            let licenses = client
                .get_licenses()
                .await
                .map_err(|error| map_async_provider_error(ContentAccessStage::License, error))?;
            if !licenses
                .iter()
                .any(|license| license.package_id == Some(package_id))
            {
                return Err(ContentAccessProviderError {
                    stage: ContentAccessStage::License,
                    failure: ContentAccessFailure::MissingPackageLicense,
                });
            }
            let manifest_id = request.manifest_id.get();
            let depot_key = client
                .get_depot_decryption_key(app_id, depot_id)
                .await
                .map_err(|error| map_async_provider_error(ContentAccessStage::DepotKey, error))?;
            if depot_key.iter().all(|byte| *byte == 0) {
                return Err(ContentAccessProviderError {
                    stage: ContentAccessStage::DepotKey,
                    failure: ContentAccessFailure::MissingDepotKey,
                });
            }
            let manifest_request_code = client
                .get_manifest_request_code(app_id, depot_id, manifest_id)
                .await
                .map_err(|error| {
                    map_async_provider_error(ContentAccessStage::ManifestRequestCode, error)
                })?;
            let servers = client
                .get_content_servers(self.cell_id, self.max_servers)
                .await
                .map_err(|error| {
                    map_async_provider_error(ContentAccessStage::ContentDirectory, error)
                })?;
            // The record rules need the App the request is for, which is the same id the directory was read
            // for; the title's own platform type is not a filter here.
            let candidates = select_cdn_candidates(&servers, app_id).map_err(|failure| {
                ContentAccessProviderError {
                    stage: ContentAccessStage::ContentDirectory,
                    failure,
                }
            })?;
            let mut candidate_authorizations = Vec::new();
            candidate_authorizations
                .try_reserve(candidates.len())
                .map_err(|_| ContentAccessProviderError {
                    stage: ContentAccessStage::CdnAuthorization,
                    failure: ContentAccessFailure::InvalidResponse,
                })?;
            for candidate in &candidates {
                let (token, expiration_time) = client
                    .get_cdn_auth_token(app_id, depot_id, candidate.host())
                    .await
                    .map_err(|error| {
                        map_async_provider_error(ContentAccessStage::CdnAuthorization, error)
                    })?;
                let authorization = sc_cdn::Secret::new(token.expose_secret()).map_err(|_| {
                    ContentAccessProviderError {
                        stage: ContentAccessStage::CdnAuthorization,
                        failure: ContentAccessFailure::InvalidResponse,
                    }
                })?;
                candidate_authorizations.push(
                    CandidateAuthorization::new(
                        candidate.id(),
                        Some(authorization),
                        Some(expiration_time),
                    )
                    .map_err(|_| ContentAccessProviderError {
                        stage: ContentAccessStage::CdnAuthorization,
                        failure: ContentAccessFailure::InvalidResponse,
                    })?,
                );
            }
            Ok(DepotAccess {
                app_id: request.app_id,
                depot_id: request.depot_id,
                manifest_id: request.manifest_id,
                depot_key,
                manifest_request_code,
                candidates,
                candidate_authorizations,
            })
        })
    }
}

fn map_async_provider_error(
    stage: ContentAccessStage,
    error: AsyncCmClientError,
) -> ContentAccessProviderError {
    let failure = match error {
        AsyncCmClientError::DepotKeyFailed { .. }
        | AsyncCmClientError::InvalidDepotKeyLength { .. } => ContentAccessFailure::MissingDepotKey,
        AsyncCmClientError::InvalidManifestRequestCode => {
            ContentAccessFailure::MissingManifestRequestCode
        }
        AsyncCmClientError::InvalidCdnAuthToken => ContentAccessFailure::MissingCdnAuthorization,
        AsyncCmClientError::LicenseListFailed { .. }
        | AsyncCmClientError::PicsTokenDenied { .. }
        | AsyncCmClientError::PicsTokenMissing { .. }
        | AsyncCmClientError::ServiceMethodFailed { .. } => ContentAccessFailure::Unauthorized,
        AsyncCmClientError::InvalidDepotKeyRequest
        | AsyncCmClientError::InvalidManifestRequest
        | AsyncCmClientError::InvalidContentServerRequest
        | AsyncCmClientError::ContentServerListTooLarge { .. }
        | AsyncCmClientError::Typed(_)
        | AsyncCmClientError::LicensePackageIdInvalid => ContentAccessFailure::InvalidResponse,
        _ => ContentAccessFailure::Transport,
    };
    ContentAccessProviderError { stage, failure }
}

/// Builds the CDN candidates one App may use from a directory response.
///
/// Every rule a content-server record answers is asked of [`sc_cdn::ContentServerRecord`], the same view the
/// operational content path uses, and the eligibility selection is the same function: a proxy record is not a
/// node, a record that names Apps serves only those, DNS/TCP and proxy CONNECT use the record's `host`, and
/// TLS/HTTP authority uses a usable `vhost` otherwise that host, and Steam's explicit HTTPS capability selects
/// HTTPS or HTTP; absent or unknown capability remains HTTPS-only.
/// This path used to ignore the allowed-App list and to require `https_support` to name port 443, so the same
/// directory produced different candidates here than in `sc-content`; both now read one implementation.
///
/// Filtering is a preference, exactly as it is there: a directory the rules empty entirely falls back to the
/// records the service named rather than reporting a directory that yielded nothing.
fn select_cdn_candidates(
    servers: &[ProtoContentServerInfo],
    app_id: u32,
) -> Result<Vec<sc_cdn::CdnCandidate>, ContentAccessFailure> {
    let records: Vec<sc_cdn::ContentServerRecord<'_>> = servers.iter().map(record_of).collect();
    let indices = sc_cdn::eligible_content_server_indices(&records, app_id).0;
    let mut candidates = Vec::new();
    candidates
        .try_reserve(indices.len())
        .map_err(|_| ContentAccessFailure::InvalidResponse)?;
    for index in indices {
        let record = &records[index];
        if record.use_as_proxy {
            continue;
        }
        let id = format!("steam-cdn-{index}");
        let candidate = sc_cdn::CdnCandidate::new(
            id,
            record.host,
            "",
            u32::try_from(record.load.unwrap_or(0).max(0)).unwrap_or(u32::MAX),
        )
        .and_then(|candidate| candidate.with_request_authority(record.authority()))
        .map_err(|_| ContentAccessFailure::InvalidResponse)?;
        for scheme in record.schemes() {
            candidates.push(candidate.clone().with_scheme(*scheme));
        }
    }
    if candidates.is_empty() {
        return Err(ContentAccessFailure::MissingContentDirectoryEntry);
    }
    Ok(candidates)
}

/// Borrows one protocol record as the shared directory-record view.
fn record_of(server: &ProtoContentServerInfo) -> sc_cdn::ContentServerRecord<'_> {
    sc_cdn::ContentServerRecord {
        host: server.host.as_deref().unwrap_or_default(),
        vhost: server.vhost.as_deref(),
        use_as_proxy: server.use_as_proxy == Some(true),
        https_support: server.https_support.as_deref(),
        allowed_app_ids: server.allowed_app_ids.as_slice(),
        load: server.load,
    }
}

/// A validated handoff from the Steam control plane to the CDN/data plane.
#[derive(Clone, Eq, PartialEq)]
pub struct ContentAccessGrant {
    access: DepotAccess,
}

impl fmt::Debug for ContentAccessGrant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentAccessGrant")
            .field("access", &self.access)
            .finish()
    }
}

impl ContentAccessGrant {
    /// Returns the validated access material without exposing secret values in formatting.
    pub fn access(&self) -> &DepotAccess {
        &self.access
    }

    /// Transfers the validated access material to a CDN client constructor.
    pub fn into_access(self) -> DepotAccess {
        self.access
    }
}

/// Validates one provider result and produces a data-plane grant.
pub struct ContentAccessClient<P> {
    provider: P,
}

impl<P> ContentAccessClient<P> {
    /// Creates a client around a host-owned control-plane provider.
    pub const fn new(provider: P) -> Self {
        Self { provider }
    }

    /// Returns the provider for host integration or deterministic test inspection.
    pub fn provider_mut(&mut self) -> &mut P {
        &mut self.provider
    }
}

impl<P: ContentAccessProvider> ContentAccessClient<P> {
    /// Resolves and validates all material required by the existing CDN data plane.
    pub fn resolve(
        &mut self,
        request: ContentAccessRequest,
    ) -> Result<ContentAccessGrant, ContentAccessError> {
        request.validate()?;
        let access = self.provider.resolve(&request)?;
        validate_access(request, &access)?;
        Ok(ContentAccessGrant { access })
    }
}

/// Async counterpart to [`ContentAccessClient`] for the Tokio-owned protocol composition.
pub struct AsyncContentAccessResolver<P> {
    provider: P,
}

impl<P> AsyncContentAccessResolver<P> {
    pub const fn new(provider: P) -> Self {
        Self { provider }
    }

    pub fn provider(&self) -> &P {
        &self.provider
    }
}

impl<P: AsyncContentAccessProvider> AsyncContentAccessResolver<P> {
    pub async fn resolve(
        &self,
        request: ContentAccessRequest,
    ) -> Result<ContentAccessGrant, ContentAccessError> {
        request.validate()?;
        let access = self.provider.resolve(&request).await?;
        validate_access(request, &access)?;
        Ok(ContentAccessGrant { access })
    }
}

fn validate_access(
    request: ContentAccessRequest,
    access: &DepotAccess,
) -> Result<(), ContentAccessError> {
    if access.app_id != request.app_id {
        return Err(ContentAccessError::IdentityMismatch {
            field: ContentIdentityField::App,
        });
    }
    if access.depot_id != request.depot_id {
        return Err(ContentAccessError::IdentityMismatch {
            field: ContentIdentityField::Depot,
        });
    }
    if access.manifest_id != request.manifest_id {
        return Err(ContentAccessError::IdentityMismatch {
            field: ContentIdentityField::Manifest,
        });
    }
    if access.depot_key.iter().all(|byte| *byte == 0) {
        return Err(ContentAccessError::ZeroDepotKey);
    }
    access
        .validate()
        .map_err(ContentAccessError::InvalidMaterial)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_cdn::{CdnCandidate, Secret};

    #[derive(Clone)]
    struct SyntheticProvider {
        access: DepotAccess,
        failure: Option<ContentAccessProviderError>,
    }

    impl ContentAccessProvider for SyntheticProvider {
        fn resolve(
            &mut self,
            _request: &ContentAccessRequest,
        ) -> Result<DepotAccess, ContentAccessProviderError> {
            if let Some(failure) = self.failure.take() {
                return Err(failure);
            }
            Ok(self.access.clone())
        }
    }

    fn request() -> ContentAccessRequest {
        ContentAccessRequest::new(AppId::new(10), DepotId::new(20), ManifestId::new(30))
            .with_package(PackageId::new(20))
    }

    fn access() -> DepotAccess {
        DepotAccess {
            app_id: AppId::new(10),
            depot_id: DepotId::new(20),
            manifest_id: ManifestId::new(30),
            depot_key: [7; 32],
            manifest_request_code: 40,
            candidates: vec![CdnCandidate::new("synthetic", "cdn.example", "", 0).unwrap()],
            candidate_authorizations: vec![CandidateAuthorization::new(
                "synthetic",
                Some(Secret::new("synthetic-token").unwrap()),
                Some(1000),
            )
            .unwrap()],
        }
    }

    #[test]
    fn resolves_valid_material_for_the_cdn_data_plane() {
        let mut client = ContentAccessClient::new(SyntheticProvider {
            access: access(),
            failure: None,
        });
        let grant = client.resolve(request()).unwrap();
        assert_eq!(grant.access().app_id, AppId::new(10));
        assert_eq!(grant.access().manifest_request_code, 40);
        assert!(!format!("{grant:?}").contains("synthetic-token"));
        assert_eq!(grant.into_access(), access());
    }

    #[test]
    fn rejects_provider_material_for_a_different_identity() {
        let mut wrong = access();
        wrong.depot_id = DepotId::new(21);
        let mut client = ContentAccessClient::new(SyntheticProvider {
            access: wrong,
            failure: None,
        });
        assert_eq!(
            client.resolve(request()),
            Err(ContentAccessError::IdentityMismatch {
                field: ContentIdentityField::Depot,
            })
        );
    }

    #[test]
    fn preserves_stage_failure_without_provider_diagnostics() {
        let failure = ContentAccessProviderError {
            stage: ContentAccessStage::License,
            failure: ContentAccessFailure::UnsupportedSchema,
        };
        let mut client = ContentAccessClient::new(SyntheticProvider {
            access: access(),
            failure: Some(failure),
        });
        assert_eq!(
            client.resolve(request()),
            Err(ContentAccessError::Provider(failure))
        );
    }

    #[test]
    fn rejects_zero_depot_keys_and_zero_requests() {
        let mut zero_key = access();
        zero_key.depot_key = [0; 32];
        let mut client = ContentAccessClient::new(SyntheticProvider {
            access: zero_key,
            failure: None,
        });
        assert_eq!(
            client.resolve(request()),
            Err(ContentAccessError::ZeroDepotKey)
        );

        assert_eq!(
            client.resolve(ContentAccessRequest::new(
                AppId::new(0),
                DepotId::new(20),
                ManifestId::new(30),
            )),
            Err(ContentAccessError::InvalidRequest {
                field: ContentIdentityField::App,
            })
        );
        assert_eq!(
            client.resolve(ContentAccessRequest::new(
                AppId::new(10),
                DepotId::new(20),
                ManifestId::new(30),
            )),
            Err(ContentAccessError::InvalidRequest {
                field: ContentIdentityField::Package,
            })
        );
        assert_eq!(
            client.resolve(
                ContentAccessRequest::new(AppId::new(10), DepotId::new(20), ManifestId::new(30))
                    .with_package(PackageId::new(0)),
            ),
            Err(ContentAccessError::InvalidRequest {
                field: ContentIdentityField::Package,
            })
        );
    }

    #[test]
    fn selects_only_verified_https_content_servers() {
        let servers = vec![
            ProtoContentServerInfo {
                host: Some("proxy.example".to_owned()),
                use_as_proxy: Some(true),
                ..ProtoContentServerInfo::default()
            },
            ProtoContentServerInfo {
                host: Some("cdn.example".to_owned()),
                https_support: Some("443".to_owned()),
                load: Some(4),
                ..ProtoContentServerInfo::default()
            },
            ProtoContentServerInfo {
                host: Some("transport.example".to_owned()),
                vhost: Some("edge.example".to_owned()),
                https_support: Some("80,443".to_owned()),
                load: Some(2),
                ..ProtoContentServerInfo::default()
            },
        ];
        let candidates = select_cdn_candidates(&servers, 10).unwrap();
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].host(), "cdn.example");
        assert_eq!(candidates[1].host(), "transport.example");
        assert_eq!(candidates[1].request_authority(), "edge.example");
    }

    struct AsyncSyntheticProvider(DepotAccess);

    impl AsyncContentAccessProvider for AsyncSyntheticProvider {
        fn resolve<'a>(
            &'a self,
            _request: &'a ContentAccessRequest,
        ) -> Pin<
            Box<dyn Future<Output = Result<DepotAccess, ContentAccessProviderError>> + Send + 'a>,
        > {
            Box::pin(async move { Ok(self.0.clone()) })
        }
    }

    #[tokio::test]
    async fn async_resolver_validates_the_same_grant_seam() {
        let resolver = AsyncContentAccessResolver::new(AsyncSyntheticProvider(access()));
        let grant = resolver
            .resolve(request().with_package(PackageId::new(20)))
            .await
            .unwrap();
        assert_eq!(grant.access().manifest_request_code, 40);
        assert!(!format!("{grant:?}").contains("synthetic-token"));
    }

    #[test]
    fn missing_material_is_typed_apart_from_refusals_and_defects() {
        let cases = [
            (
                AsyncCmClientError::DepotKeyFailed { result: 15 },
                ContentAccessStage::DepotKey,
                ContentAccessFailure::MissingDepotKey,
            ),
            (
                AsyncCmClientError::InvalidDepotKeyLength { actual: 31 },
                ContentAccessStage::DepotKey,
                ContentAccessFailure::MissingDepotKey,
            ),
            (
                AsyncCmClientError::InvalidManifestRequestCode,
                ContentAccessStage::ManifestRequestCode,
                ContentAccessFailure::MissingManifestRequestCode,
            ),
            (
                AsyncCmClientError::InvalidCdnAuthToken,
                ContentAccessStage::CdnAuthorization,
                ContentAccessFailure::MissingCdnAuthorization,
            ),
            (
                AsyncCmClientError::ServiceMethodFailed { result: Some(5) },
                ContentAccessStage::License,
                ContentAccessFailure::Unauthorized,
            ),
            (
                AsyncCmClientError::LicenseListFailed { result: 2 },
                ContentAccessStage::License,
                ContentAccessFailure::Unauthorized,
            ),
            (
                AsyncCmClientError::InvalidDepotKeyRequest,
                ContentAccessStage::DepotKey,
                ContentAccessFailure::InvalidResponse,
            ),
        ];

        for (error, stage, failure) in cases {
            assert_eq!(
                map_async_provider_error(stage, error),
                ContentAccessProviderError { stage, failure }
            );
        }
    }

    #[test]
    fn the_directory_rules_are_the_shared_ones() {
        // A record that names other Apps is not eligible for this one, and a record that does not state port 443
        // is still reachable: this path used to ignore the App list and to require the port, so the same directory
        // produced candidates here that `sc-content` never would have.
        let servers = vec![
            ProtoContentServerInfo {
                host: Some("for-app.example".to_owned()),
                allowed_app_ids: vec![10],
                ..ProtoContentServerInfo::default()
            },
            ProtoContentServerInfo {
                host: Some("for-other.example".to_owned()),
                allowed_app_ids: vec![99],
                ..ProtoContentServerInfo::default()
            },
            ProtoContentServerInfo {
                host: Some("no-port.example".to_owned()),
                https_support: Some("optional".to_owned()),
                ..ProtoContentServerInfo::default()
            },
        ];

        let candidates = select_cdn_candidates(&servers, 10).unwrap();
        let hosts: Vec<&str> = candidates
            .iter()
            .map(|candidate| candidate.host())
            .collect();
        assert_eq!(hosts, ["for-app.example", "no-port.example"]);
    }

    #[test]
    fn empty_content_directory_is_a_typed_missing_entry() {
        assert!(matches!(
            select_cdn_candidates(&[], 10),
            Err(ContentAccessFailure::MissingContentDirectoryEntry)
        ));

        let proxy_only = vec![ProtoContentServerInfo {
            host: Some("proxy.example".to_owned()),
            use_as_proxy: Some(true),
            https_support: Some("443".to_owned()),
            ..ProtoContentServerInfo::default()
        }];
        assert!(matches!(
            select_cdn_candidates(&proxy_only, 10),
            Err(ContentAccessFailure::MissingContentDirectoryEntry)
        ));
    }

    #[test]
    fn typed_failure_display_is_stable_and_secret_free() {
        for failure in [
            ContentAccessFailure::PackageEntitlementRequired,
            ContentAccessFailure::MissingPackageLicense,
            ContentAccessFailure::MissingDepotKey,
            ContentAccessFailure::MissingManifestRequestCode,
            ContentAccessFailure::MissingContentDirectoryEntry,
            ContentAccessFailure::MissingCdnAuthorization,
        ] {
            let error = ContentAccessProviderError {
                stage: ContentAccessStage::License,
                failure,
            };
            let rendered = format!("{error}");
            assert!(rendered.contains("License"));
            for forbidden in ["token", "key=", "password", "http"] {
                assert!(
                    !rendered.to_lowercase().contains(forbidden),
                    "provider error must not leak {forbidden}: {rendered}"
                );
            }
        }
    }
}
