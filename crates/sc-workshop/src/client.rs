use crate::{
    invalid, validate_filter, validate_page, AccountId, AuthorQuery, Authorization,
    AuthorizationRequirement, CapabilityReport, CommentId, CommentPost, CommentQuery, DataSource,
    DegradationReason, Field, InteractionRequest, InteractionResult, PersonalList, PersonalQuery,
    RetryAdvice, Sourced, WorkshopCapability, WorkshopComment, WorkshopDetail, WorkshopDetailsItem,
    WorkshopError, WorkshopErrorCode, WorkshopPage, WorkshopQuery, WorkshopResult, WorkshopSummary,
    MAX_COMMENT_BYTES, MAX_DETAILS_ITEMS, MAX_QUERY_BYTES,
};
use sc_types::{AppId, WorkshopId};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// A boxed asynchronous provider operation without a prescribed runtime.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Injected Workshop service implementation.
///
/// Providers own source selection and protocol translation. Every result must report its selected
/// source and degradation, and every field must retain its own source and availability state.
pub trait WorkshopProvider: Send + Sync {
    fn capabilities(&self) -> CapabilityReport;

    fn details<'a>(
        &'a self,
        item_id: WorkshopId,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>>;

    /// Reads multiple item identities in one provider operation.
    ///
    /// Providers must override this only when their transport supports one true multi-ID request. The default
    /// is explicitly unsupported rather than silently degrading into N network operations.
    fn details_many<'a>(
        &'a self,
        _item_ids: &'a [WorkshopId],
    ) -> BoxFuture<'a, WorkshopResult<Vec<WorkshopDetailsItem>>> {
        Box::pin(async {
            Err(WorkshopError::new(
                WorkshopErrorCode::Unsupported,
                "the Workshop provider has no multi-item details operation",
                RetryAdvice::Never,
            ))
        })
    }

    /// Reads multiple item identities scoped to the App they belong to.
    ///
    /// Providers without an App notion retain their existing multi-item behavior by default.
    fn details_many_in_app<'a>(
        &'a self,
        item_ids: &'a [WorkshopId],
        _app_id: AppId,
    ) -> BoxFuture<'a, WorkshopResult<Vec<WorkshopDetailsItem>>> {
        self.details_many(item_ids)
    }

    /// Reads one item's details scoped to the App it belongs to.
    ///
    /// A provider that can address an App uses it: the service answers about an item within an App, and a
    /// request that names none is an unscoped question whose answer may omit the item entirely. A provider
    /// with no App notion answers exactly as [`WorkshopProvider::details`] does, which is why the default
    /// implementation is that call.
    fn details_in_app<'a>(
        &'a self,
        item_id: WorkshopId,
        _app_id: AppId,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
        self.details(item_id)
    }

    /// Reads only the details needed to resolve an item's content identity.
    ///
    /// Providers without a cheaper resolution read retain their existing behavior by default.
    fn resolution_details<'a>(
        &'a self,
        item_id: WorkshopId,
        app_id: Option<AppId>,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
        match app_id {
            Some(app_id) => self.details_in_app(item_id, app_id),
            None => self.details(item_id),
        }
    }

    fn search<'a>(
        &'a self,
        query: WorkshopQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>;

    fn author_items<'a>(
        &'a self,
        query: AuthorQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>;

    fn personal_items<'a>(
        &'a self,
        authorization: Authorization,
        query: PersonalQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>>;

    fn comments<'a>(
        &'a self,
        query: CommentQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopComment>>>>;

    fn post_comment<'a>(
        &'a self,
        post: CommentPost,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<CommentId>>>;

    fn set_subscribed<'a>(
        &'a self,
        request: InteractionRequest,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>>;

    fn set_favorited<'a>(
        &'a self,
        request: InteractionRequest,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>>;
}

/// Validating client over an injected Workshop provider.
#[derive(Clone)]
pub struct WorkshopClient {
    provider: Arc<dyn WorkshopProvider>,
}

impl WorkshopClient {
    pub fn new(provider: Arc<dyn WorkshopProvider>) -> Self {
        Self { provider }
    }

    /// Returns the provider's source-level capability report.
    pub fn capabilities(&self) -> CapabilityReport {
        self.provider.capabilities()
    }

    pub async fn details(&self, item_id: WorkshopId) -> WorkshopResult<Sourced<WorkshopDetail>> {
        self.details_with(item_id, None, false).await
    }

    /// Reads a bounded set of details while retaining one output position per input identity.
    pub async fn details_many(
        &self,
        item_ids: &[WorkshopId],
    ) -> WorkshopResult<Vec<WorkshopDetailsItem>> {
        self.details_many_with(item_ids, None).await
    }

    /// Reads a bounded set of details scoped to the App the items belong to.
    pub async fn details_many_in_app(
        &self,
        item_ids: &[WorkshopId],
        app_id: AppId,
    ) -> WorkshopResult<Vec<WorkshopDetailsItem>> {
        self.details_many_with(item_ids, Some(app_id)).await
    }

    async fn details_many_with(
        &self,
        item_ids: &[WorkshopId],
        app_id: Option<AppId>,
    ) -> WorkshopResult<Vec<WorkshopDetailsItem>> {
        let capabilities = self.require(WorkshopCapability::Details)?;
        if item_ids.is_empty() {
            return Err(invalid("a details request needs at least one item"));
        }
        if item_ids.len() > MAX_DETAILS_ITEMS {
            return Err(WorkshopError::new(
                WorkshopErrorCode::LimitExceeded,
                "details item count exceeds the maximum",
                RetryAdvice::Never,
            ));
        }
        for &item_id in item_ids {
            validate_item(item_id)?;
        }
        let authorization = AuthorizationContext::anonymous();
        validate_preflight(&capabilities, WorkshopCapability::Details, authorization)?;
        let results = match app_id {
            Some(app_id) => self.provider.details_many_in_app(item_ids, app_id).await?,
            None => self.provider.details_many(item_ids).await?,
        };
        if results.len() != item_ids.len() {
            return Err(contract(
                "provider returned a different details result count",
            ));
        }
        for (&expected, item) in item_ids.iter().zip(&results) {
            if item.item_id != expected {
                return Err(contract("provider changed multi-details input order"));
            }
            if let Ok(result) = &item.result {
                if result.value.summary.id != expected {
                    return Err(contract("provider returned details for a different item"));
                }
                validate_sourced(result, &capabilities, WorkshopCapability::Details)?;
                validate_selected_authorization(
                    &capabilities,
                    result.report.source,
                    WorkshopCapability::Details,
                    authorization,
                )?;
                validate_detail(&result.value, &result.report, &capabilities)?;
            }
        }
        Ok(results)
    }

    /// Reads details for content identity resolution while retaining the normal details validation.
    pub fn resolution_details(
        &self,
        item_id: WorkshopId,
        app_id: Option<AppId>,
    ) -> BoxFuture<'_, WorkshopResult<Sourced<WorkshopDetail>>> {
        Box::pin(self.details_with(item_id, app_id, true))
    }

    /// Reads one item's details scoped to [app_id].
    ///
    /// The service answers about an item within an App; naming none is an unscoped question whose answer may
    /// omit the item. Everything else is identical to [`WorkshopClient::details`], so the two share one body.
    pub async fn details_in_app(
        &self,
        item_id: WorkshopId,
        app_id: AppId,
    ) -> WorkshopResult<Sourced<WorkshopDetail>> {
        self.details_with(item_id, Some(app_id), false).await
    }

    async fn details_with(
        &self,
        item_id: WorkshopId,
        app_id: Option<AppId>,
        resolution: bool,
    ) -> WorkshopResult<Sourced<WorkshopDetail>> {
        let capabilities = self.require(WorkshopCapability::Details)?;
        validate_item(item_id)?;
        let authorization = AuthorizationContext::anonymous();
        validate_preflight(&capabilities, WorkshopCapability::Details, authorization)?;
        let result = if resolution {
            self.provider.resolution_details(item_id, app_id).await?
        } else {
            match app_id {
                Some(app_id) => self.provider.details_in_app(item_id, app_id).await?,
                None => self.provider.details(item_id).await?,
            }
        };
        if result.value.summary.id != item_id {
            return Err(contract("provider returned details for a different item"));
        }
        validate_sourced(&result, &capabilities, WorkshopCapability::Details)?;
        validate_selected_authorization(
            &capabilities,
            result.report.source,
            WorkshopCapability::Details,
            authorization,
        )?;
        validate_detail(&result.value, &result.report, &capabilities)?;
        Ok(result)
    }

    pub async fn search(
        &self,
        query: WorkshopQuery,
    ) -> WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>> {
        let capabilities = self.require(WorkshopCapability::Search)?;
        validate_query(&query)?;
        let authorization = AuthorizationContext::anonymous();
        validate_preflight(&capabilities, WorkshopCapability::Search, authorization)?;
        let expected_page = query.page;
        let result = self.provider.search(query).await?;
        validate_page(&result.value, expected_page)?;
        validate_sourced(&result, &capabilities, WorkshopCapability::Search)?;
        validate_selected_authorization(
            &capabilities,
            result.report.source,
            WorkshopCapability::Search,
            authorization,
        )?;
        validate_summary_page(&result.value, &result.report, &capabilities, None)?;
        Ok(result)
    }

    pub async fn author_items(
        &self,
        query: AuthorQuery,
    ) -> WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>> {
        let capabilities = self.require(WorkshopCapability::AuthorItems)?;
        validate_account(query.author_id)?;
        query.page.end()?;
        validate_filter(&query.filter)?;
        let authorization = AuthorizationContext::anonymous();
        validate_preflight(
            &capabilities,
            WorkshopCapability::AuthorItems,
            authorization,
        )?;
        let expected_page = query.page;
        let expected_author = query.author_id;
        let result = self.provider.author_items(query).await?;
        validate_page(&result.value, expected_page)?;
        validate_sourced(&result, &capabilities, WorkshopCapability::AuthorItems)?;
        validate_selected_authorization(
            &capabilities,
            result.report.source,
            WorkshopCapability::AuthorItems,
            authorization,
        )?;
        validate_summary_page(
            &result.value,
            &result.report,
            &capabilities,
            Some(expected_author),
        )?;
        Ok(result)
    }

    pub async fn personal_items(
        &self,
        authorization: Authorization,
        query: PersonalQuery,
    ) -> WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>> {
        let capabilities = self.require(WorkshopCapability::PersonalItems)?;
        validate_account(authorization.account_id)?;
        validate_account(query.account_id)?;
        if authorization.account_id != query.account_id {
            return Err(WorkshopError::new(
                WorkshopErrorCode::AccessDenied,
                "personal query must target the authorized account",
                RetryAdvice::Never,
            )
            .with_operation(WorkshopCapability::PersonalItems));
        }
        query.page.end()?;
        validate_filter(&query.filter)?;
        let operation_authorization =
            AuthorizationContext::personal(authorization.account_id, query.account_id);
        validate_preflight(
            &capabilities,
            WorkshopCapability::PersonalItems,
            operation_authorization,
        )?;
        let expected_page = query.page;
        let expected_author = (query.list == PersonalList::Published).then_some(query.account_id);
        let result = self.provider.personal_items(authorization, query).await?;
        validate_page(&result.value, expected_page)?;
        validate_sourced(&result, &capabilities, WorkshopCapability::PersonalItems)?;
        validate_selected_authorization(
            &capabilities,
            result.report.source,
            WorkshopCapability::PersonalItems,
            operation_authorization,
        )?;
        validate_summary_page(
            &result.value,
            &result.report,
            &capabilities,
            expected_author,
        )?;
        Ok(result)
    }

    pub async fn comments(
        &self,
        query: CommentQuery,
    ) -> WorkshopResult<Sourced<WorkshopPage<WorkshopComment>>> {
        let capabilities = self.require(WorkshopCapability::Comments)?;
        validate_item(query.item_id)?;
        query.page.end()?;
        let authorization = AuthorizationContext::anonymous();
        validate_preflight(&capabilities, WorkshopCapability::Comments, authorization)?;
        let expected_page = query.page;
        let result = self.provider.comments(query).await?;
        validate_page(&result.value, expected_page)?;
        if result
            .value
            .items
            .iter()
            .any(|comment| comment.item_id != query.item_id)
        {
            return Err(contract("provider returned a comment for a different item"));
        }
        validate_sourced(&result, &capabilities, WorkshopCapability::Comments)?;
        validate_selected_authorization(
            &capabilities,
            result.report.source,
            WorkshopCapability::Comments,
            authorization,
        )?;
        validate_comment_page(&result.value, &result.report, &capabilities)?;
        Ok(result)
    }

    /// Writes one comment to an item's public thread, answering the identity the service created.
    ///
    /// This is the only operation in this client that changes account-visible state on an item the caller may
    /// not own, so it is gated on the provider's own advertisement and the body is bounded before anything is
    /// sent. The body is never reported in an error: a refusal names the shape of the input, not its bytes.
    pub async fn post_comment(&self, post: CommentPost) -> WorkshopResult<Sourced<CommentId>> {
        let capabilities = self.require(WorkshopCapability::PostComment)?;
        validate_item(post.item_id)?;
        validate_account(post.owner_id)?;
        validate_comment_body(&post.body)?;
        let authorization = AuthorizationContext::anonymous();
        validate_preflight(
            &capabilities,
            WorkshopCapability::PostComment,
            authorization,
        )?;
        let result = self.provider.post_comment(post).await?;
        if result.value.is_zero() {
            return Err(contract("provider returned a zero comment identity"));
        }
        validate_sourced(&result, &capabilities, WorkshopCapability::PostComment)?;
        validate_selected_authorization(
            &capabilities,
            result.report.source,
            WorkshopCapability::PostComment,
            authorization,
        )?;
        Ok(result)
    }

    pub async fn set_subscribed(
        &self,
        request: InteractionRequest,
    ) -> WorkshopResult<Sourced<InteractionResult>> {
        self.interaction(WorkshopCapability::Subscribe, request)
            .await
    }

    pub async fn set_favorited(
        &self,
        request: InteractionRequest,
    ) -> WorkshopResult<Sourced<InteractionResult>> {
        self.interaction(WorkshopCapability::Favorite, request)
            .await
    }

    async fn interaction(
        &self,
        capability: WorkshopCapability,
        request: InteractionRequest,
    ) -> WorkshopResult<Sourced<InteractionResult>> {
        let capabilities = self.require(capability)?;
        validate_item(request.item_id)?;
        validate_account(request.authorization.account_id)?;
        let authorization = AuthorizationContext::authenticated(request.authorization.account_id);
        validate_preflight(&capabilities, capability, authorization)?;
        let result = match capability {
            WorkshopCapability::Subscribe => self.provider.set_subscribed(request).await?,
            WorkshopCapability::Favorite => self.provider.set_favorited(request).await?,
            _ => return Err(contract("invalid interaction capability")),
        };
        if result.value.item_id != request.item_id
            || result.value.account_id != request.authorization.account_id
            || result.value.enabled != request.enabled
        {
            return Err(contract("provider returned a mismatched interaction state"));
        }
        validate_sourced(&result, &capabilities, capability)?;
        validate_selected_authorization(
            &capabilities,
            result.report.source,
            capability,
            authorization,
        )?;
        Ok(result)
    }

    fn require(&self, capability: WorkshopCapability) -> WorkshopResult<CapabilityReport> {
        let report = self.provider.capabilities();
        if !report.supports(capability) {
            return Err(WorkshopError::new(
                WorkshopErrorCode::Unsupported,
                "Workshop provider does not support this operation",
                RetryAdvice::Never,
            )
            .with_operation(capability));
        }
        Ok(report)
    }
}

#[derive(Clone, Copy)]
struct AuthorizationContext {
    account_id: Option<AccountId>,
    target_account_id: Option<AccountId>,
}

impl AuthorizationContext {
    const fn anonymous() -> Self {
        Self {
            account_id: None,
            target_account_id: None,
        }
    }

    const fn authenticated(account_id: AccountId) -> Self {
        Self {
            account_id: Some(account_id),
            target_account_id: None,
        }
    }

    const fn personal(account_id: AccountId, target_account_id: AccountId) -> Self {
        Self {
            account_id: Some(account_id),
            target_account_id: Some(target_account_id),
        }
    }

    fn satisfies(self, requirement: AuthorizationRequirement) -> bool {
        match requirement {
            AuthorizationRequirement::None => true,
            AuthorizationRequirement::SignedIn => self.account_id.is_some(),
            AuthorizationRequirement::AccountOwner => {
                self.account_id.is_some() && self.target_account_id == self.account_id
            }
            AuthorizationRequirement::ItemAuthor => false,
        }
    }
}

fn validate_preflight(
    capabilities: &CapabilityReport,
    operation: WorkshopCapability,
    authorization: AuthorizationContext,
) -> WorkshopResult<()> {
    if capabilities.sources.iter().any(|source| {
        source.capabilities.iter().any(|descriptor| {
            descriptor.capability == operation
                && descriptor.available
                && authorization.satisfies(descriptor.authorization)
        })
    }) {
        return Ok(());
    }

    let requirement = capabilities.authorization_for(operation).ok_or_else(|| {
        WorkshopError::new(
            WorkshopErrorCode::Unsupported,
            "Workshop provider does not support this operation",
            RetryAdvice::Never,
        )
        .with_operation(operation)
    })?;
    Err(authorization_error(
        operation,
        requirement,
        authorization,
        None,
    ))
}

fn validate_selected_authorization(
    capabilities: &CapabilityReport,
    source: DataSource,
    operation: WorkshopCapability,
    authorization: AuthorizationContext,
) -> WorkshopResult<()> {
    let Some(requirement) = source_authorization(capabilities, source, operation) else {
        return Ok(());
    };
    if authorization.satisfies(requirement) {
        return Ok(());
    }
    Err(authorization_error(
        operation,
        requirement,
        authorization,
        Some(source),
    ))
}

fn authorization_error(
    operation: WorkshopCapability,
    requirement: AuthorizationRequirement,
    authorization: AuthorizationContext,
    source: Option<DataSource>,
) -> WorkshopError {
    let (code, summary, retry) = match requirement {
        AuthorizationRequirement::None => (
            WorkshopErrorCode::ProviderContractViolation,
            "provider authorization validation failed unexpectedly",
            RetryAdvice::Never,
        ),
        AuthorizationRequirement::SignedIn => (
            WorkshopErrorCode::AuthenticationRequired,
            "Workshop operation requires authentication",
            RetryAdvice::AfterAuthentication,
        ),
        AuthorizationRequirement::AccountOwner | AuthorizationRequirement::ItemAuthor
            if authorization.account_id.is_none() =>
        {
            (
                WorkshopErrorCode::AuthenticationRequired,
                "Workshop operation requires authentication",
                RetryAdvice::AfterAuthentication,
            )
        }
        AuthorizationRequirement::AccountOwner | AuthorizationRequirement::ItemAuthor => (
            WorkshopErrorCode::AccessDenied,
            "Workshop operation requires account or item authorization",
            RetryAdvice::Never,
        ),
    };
    let error = WorkshopError::new(code, summary, retry).with_operation(operation);
    if let Some(source) = source {
        error.with_source(source)
    } else {
        error
    }
}

fn validate_sourced<T>(
    result: &Sourced<T>,
    capabilities: &CapabilityReport,
    operation: WorkshopCapability,
) -> WorkshopResult<()> {
    if !source_supports(capabilities, result.report.source, operation) {
        return Err(contract(
            "provider selected a source that does not advertise the operation",
        ));
    }
    for (index, degradation) in result.report.degraded.iter().enumerate() {
        if !source_is_known(capabilities, degradation.source) {
            return Err(contract(
                "provider degradation references an unknown source",
            ));
        }
        if result.report.degraded[..index].contains(degradation) {
            return Err(contract("provider returned duplicate degradation claims"));
        }
        match degradation.reason {
            DegradationReason::CapabilityUnavailable
                if source_supports(capabilities, degradation.source, operation) =>
            {
                return Err(contract(
                    "provider degradation contradicts advertised capability",
                ));
            }
            DegradationReason::AuthorizationMissing
                if source_authorization(capabilities, degradation.source, operation)
                    .is_none_or(|requirement| requirement == AuthorizationRequirement::None) =>
            {
                return Err(contract(
                    "provider degradation contradicts authorization requirements",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_detail(
    detail: &WorkshopDetail,
    report: &crate::SourceReport,
    capabilities: &CapabilityReport,
) -> WorkshopResult<()> {
    validate_summary(&detail.summary, report, capabilities, None)?;
    validate_field(&detail.description, report, capabilities)?;
    validate_field(&detail.created_at_unix_ms, report, capabilities)?;
    validate_field(&detail.file_size, report, capabilities)?;
    validate_field(&detail.content_manifest, report, capabilities)?;
    validate_field(&detail.visibility, report, capabilities)?;
    validate_field(&detail.interaction.subscribed, report, capabilities)?;
    validate_field(&detail.interaction.favorited, report, capabilities)?;
    validate_field(&detail.children, report, capabilities)
}

fn validate_summary_page(
    page: &WorkshopPage<WorkshopSummary>,
    report: &crate::SourceReport,
    capabilities: &CapabilityReport,
    expected_author: Option<AccountId>,
) -> WorkshopResult<()> {
    validate_field(&page.total, report, capabilities)?;
    for summary in &page.items {
        validate_summary(summary, report, capabilities, expected_author)?;
    }
    Ok(())
}

fn validate_summary(
    summary: &WorkshopSummary,
    report: &crate::SourceReport,
    capabilities: &CapabilityReport,
    expected_author: Option<AccountId>,
) -> WorkshopResult<()> {
    if summary.id.is_zero() {
        return Err(contract("provider returned a zero Workshop identity"));
    }
    if let Field::Value { value, .. } = &summary.author_id {
        if value.is_zero() {
            return Err(contract("provider returned a zero author identity"));
        }
        if expected_author.is_some_and(|expected| *value != expected) {
            return Err(contract("provider returned an item for a different author"));
        }
    }
    validate_field(&summary.app_id, report, capabilities)?;
    validate_field(&summary.content_type, report, capabilities)?;
    validate_field(&summary.title, report, capabilities)?;
    validate_field(&summary.author_id, report, capabilities)?;
    validate_field(&summary.preview_url, report, capabilities)?;
    validate_field(&summary.tags, report, capabilities)?;
    validate_field(&summary.subscriptions, report, capabilities)?;
    validate_field(&summary.favorites, report, capabilities)?;
    validate_field(&summary.views, report, capabilities)?;
    validate_field(&summary.updated_at_unix_ms, report, capabilities)
}

fn validate_comment_page(
    page: &WorkshopPage<WorkshopComment>,
    report: &crate::SourceReport,
    capabilities: &CapabilityReport,
) -> WorkshopResult<()> {
    validate_field(&page.total, report, capabilities)?;
    for comment in &page.items {
        if comment.id.is_zero() {
            return Err(contract("provider returned a zero comment identity"));
        }
        if matches!(&comment.author_id, Field::Value { value, .. } if value.is_zero()) {
            return Err(contract("provider returned a zero comment author identity"));
        }
        validate_field(&comment.author_id, report, capabilities)?;
        validate_field(&comment.body, report, capabilities)?;
        validate_field(&comment.created_at_unix_ms, report, capabilities)?;
        validate_field(&comment.updated_at_unix_ms, report, capabilities)?;
    }
    Ok(())
}

fn validate_field<T>(
    field: &Field<T>,
    report: &crate::SourceReport,
    capabilities: &CapabilityReport,
) -> WorkshopResult<()> {
    let source = field.source();
    if !source_is_known(capabilities, source) {
        return Err(contract("provider field references an unknown source"));
    }
    if source != report.source
        && !report
            .degraded
            .iter()
            .any(|degradation| degradation.source == source)
    {
        return Err(contract(
            "provider field source is absent from the source report",
        ));
    }
    match field {
        Field::Unsupported { capability, .. }
            if source_supports(capabilities, source, *capability) =>
        {
            Err(contract(
                "provider field state contradicts advertised capability",
            ))
        }
        Field::Denied { authorization, .. } if *authorization == AuthorizationRequirement::None => {
            Err(contract("provider field has an invalid denial requirement"))
        }
        _ => Ok(()),
    }
}

fn source_is_known(capabilities: &CapabilityReport, source: DataSource) -> bool {
    capabilities
        .sources
        .iter()
        .any(|candidate| candidate.source == source)
}

fn source_supports(
    capabilities: &CapabilityReport,
    source: DataSource,
    capability: WorkshopCapability,
) -> bool {
    capabilities.sources.iter().any(|candidate| {
        candidate.source == source
            && candidate
                .capabilities
                .iter()
                .any(|descriptor| descriptor.capability == capability && descriptor.available)
    })
}

fn source_authorization(
    capabilities: &CapabilityReport,
    source: DataSource,
    capability: WorkshopCapability,
) -> Option<AuthorizationRequirement> {
    capabilities
        .sources
        .iter()
        .filter(|candidate| candidate.source == source)
        .flat_map(|candidate| candidate.capabilities.iter())
        .find(|descriptor| descriptor.capability == capability && descriptor.available)
        .map(|descriptor| descriptor.authorization)
}

fn validate_query(query: &WorkshopQuery) -> WorkshopResult<()> {
    query.page.end()?;
    validate_filter(&query.filter)?;
    if let Some(text) = &query.text {
        if text.is_empty() || text.len() > MAX_QUERY_BYTES || text.chars().any(char::is_control) {
            return Err(invalid("Workshop query text is invalid"));
        }
    }
    Ok(())
}

/// A comment body is bounded but not otherwise constrained: it is free text, so a newline is a legitimate
/// byte and only an empty or oversized body is refused.
fn validate_comment_body(body: &sc_types::Utf8Text) -> WorkshopResult<()> {
    if body.is_empty() || body.len() > MAX_COMMENT_BYTES {
        return Err(invalid("Workshop comment body is invalid"));
    }
    Ok(())
}

fn validate_item(item_id: WorkshopId) -> WorkshopResult<()> {
    if item_id.is_zero() {
        return Err(invalid("Workshop identity must be non-zero"));
    }
    Ok(())
}

fn validate_account(account_id: AccountId) -> WorkshopResult<()> {
    if account_id.is_zero() {
        return Err(invalid("account identity must be non-zero"));
    }
    Ok(())
}

fn contract(summary: &'static str) -> WorkshopError {
    WorkshopError::new(
        WorkshopErrorCode::ProviderContractViolation,
        summary,
        RetryAdvice::Never,
    )
}
