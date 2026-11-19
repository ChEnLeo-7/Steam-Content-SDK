//! A Workshop seam implementation over the real session's published-file reads.
//!
//! This is the composition root's Workshop provider: it holds an injected [`PublishedFileSource`] rather than
//! a concrete session, maps its typed reads onto the seam's model, and states honestly which operations it
//! does not implement. Every operation the family advertises is implemented: `details`, `search`,
//! `author_items`, `personal_items`, `comments`, `post_comment`, `set_subscribed` and `set_favorited`, and the
//! capability report advertises that same matrix.
//!
//! `author_items` and `personal_items` are the same `PublishedFile.GetUserFiles#1` read `search` does not use:
//! the author read is addressed by the creator's account and the `myfiles` selector the old path sent, and a
//! personal read is addressed by the signed-in account and the selector the seam's list names. Both the App
//! and the ordering are optional in that call, so a caller that names no App gets the service's own scope
//! rather than a substituted one.
//!
//! `comments` is the one read that is not a published-file call: a Workshop item's comment thread lives on
//! the community service, so the provider resolves the item's author from its details and then reads
//! `Community.GetCommentThread#1`. The seam's query carries only the item, and the provider does not widen
//! it: the owner is read, never asked for from the host.
//!
//! `set_favorited` is the published-file service's app-relationship call
//! (`PublishedFile.AddAppRelationship#1` / `PublishedFile.RemoveAppRelationship#1`), not a vote and not the
//! item's `favorited` count, which is a count of accounts rather than this account's state.
//!
//! Two refusals are deliberate rather than incidental:
//!
//! * A query filter this build cannot express is refused instead of being dropped. A content-type or
//!   visibility filter needs the enum that names those numbers, which is outside the approved schema closure,
//!   so a search that asks for one reports `Unsupported` rather than silently returning everything.
//! * A sort without a ranking member this build can justify is refused the same way.
//!
//! The provider never fabricates a field: the item mapping decides what is known, and a value the service did
//! not report stays [`Field::Unknown`].

use crate::account_session::{
    AccountContentProbeCause, AccountContentProbeError, PublishedFileSource,
};
use crate::published_file_model::{
    comment_from_community_comment, detail_from_published_file, summary_from_published_file,
};
use sc_protocol::{
    ProtoCommunityGetCommentThreadRequest, ProtoCommunityGetCommentThreadResponse,
    ProtoCommunityPostCommentToThreadRequest, ProtoCommunityPostCommentToThreadResponse,
    ProtoPublishedFileAppRelationship, ProtoPublishedFileDetails,
    ProtoPublishedFileQueryFilesRequest as QueryFilesRequest,
    ProtoPublishedFileUserFilesType as PublishedFileUserFilesType, PublishedFileResultFields,
    COMMENT_THREAD_FEATURE2_PUBLISHED_FILE, COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
    QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE,
    QUERY_TYPE_FAVORITED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE, QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
    QUERY_TYPE_RANKED_BY_VOTES_UP,
};
use sc_types::WorkshopId;
use sc_workshop::{
    AuthorQuery, Authorization, CapabilityDescriptor, CapabilityReport, CommentId, CommentPost,
    CommentQuery, CommentSort, DataSource, Degradation, DegradationReason, Field,
    InteractionRequest, InteractionResult, PageRequest, PersonalList, PersonalQuery, RetryAdvice,
    SourceCapabilities, SourceReport, Sourced, TagMatch, WorkshopCapability, WorkshopComment,
    WorkshopDetail, WorkshopDetailsItem, WorkshopError, WorkshopErrorCode, WorkshopPage,
    WorkshopProvider, WorkshopQuery, WorkshopResult, WorkshopSort, WorkshopSummary,
};
use std::sync::Arc;

/// The ranking member a seam sort maps to, or `None` when this build cannot justify one.
///
/// The numbers themselves come from the generated `EPublishedFileQueryType` members; the choice of member is
/// a judgement recorded here, and a sort with no defensible member returns `None` so the caller is told
/// rather than given a different ordering than it asked for.
fn query_type_for(sort: WorkshopSort, searching: bool) -> Option<u32> {
    let member = match sort {
        // A text search is its own ranking; a browse with no text uses the service's default vote ranking.
        WorkshopSort::Relevance if searching => QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
        WorkshopSort::Relevance => sc_protocol::QUERY_TYPE_RANKED_BY_VOTE,
        WorkshopSort::MostRecent => sc_protocol::QUERY_TYPE_RANKED_BY_PUBLICATION_DATE,
        WorkshopSort::LastUpdated => sc_protocol::QUERY_TYPE_RANKED_BY_LAST_UPDATED_DATE,
        WorkshopSort::MostSubscribed => {
            sc_protocol::QUERY_TYPE_RANKED_BY_TOTAL_UNIQUE_SUBSCRIPTIONS
        }
        WorkshopSort::MostPopular => sc_protocol::QUERY_TYPE_RANKED_BY_TREND,
        // The three rankings the product's own sorts use: total up-votes, and the two friends orderings.
        WorkshopSort::TotalVotes => QUERY_TYPE_RANKED_BY_VOTES_UP,
        WorkshopSort::FriendsFavorited => {
            QUERY_TYPE_FAVORITED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE
        }
        WorkshopSort::FriendsCreated => QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE,
        // No member names a favourites ranking, so this sort is reported rather than approximated.
        WorkshopSort::MostFavorited
        | WorkshopSort::TitleAscending
        | WorkshopSort::RelationshipDateDescending => return None,
    };
    u32::try_from(member).ok()
}

/// Maps personal intent to the official Workshop sort strings without changing default calls.
fn personal_sort_for(
    sort: WorkshopSort,
    list: PersonalList,
) -> WorkshopResult<Option<sc_protocol::ProtoPublishedFileUserFilesSort>> {
    use sc_protocol::ProtoPublishedFileUserFilesSort as Sort;
    Ok(match sort {
        WorkshopSort::Relevance => None,
        WorkshopSort::MostRecent => Some(Sort::CreationDateDescending),
        WorkshopSort::LastUpdated => Some(Sort::LastUpdatedDescending),
        WorkshopSort::TitleAscending => Some(Sort::TitleAscending),
        WorkshopSort::RelationshipDateDescending if list == PersonalList::Subscribed => {
            Some(Sort::RelationshipDateDescending)
        }
        _ => {
            return Err(WorkshopError::new(
                WorkshopErrorCode::Unsupported,
                "personal ordering is not evidenced for this list",
                RetryAdvice::Never,
            ))
        }
    })
}

/// Whether a seam comment sort asks the community thread for the oldest-first ordering.
///
/// The service orders a thread newest first by default and carries one flag for the other state, so the
/// seam's two comment sorts map exactly onto it and neither is approximated. The mapping is written out
/// rather than inferred from the ordinal positions.
fn comment_oldest_first(sort: CommentSort) -> bool {
    // The service's flag is exactly the seam's older-first state; the other state is its own default.
    sort == CommentSort::OldestFirst
}

/// Narrows one seam page window to the service's one-based page number and page size.
///
/// The service counts whole pages, so a window that starts inside one cannot be asked for: rounding it down
/// would return different entries than the caller requested. Every paged read this provider serves shares
/// this rule, so it is written once instead of repeated per arm.
fn user_page_numbers(page: PageRequest) -> WorkshopResult<(u32, u32)> {
    if page.limit == 0 || page.offset % page.limit != 0 {
        return Err(WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the page window must start on a page boundary",
            RetryAdvice::Never,
        ));
    }
    let num_per_page = u32::try_from(page.limit).map_err(|_| {
        WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the page size cannot be represented",
            RetryAdvice::Never,
        )
    })?;
    let page_number = u32::try_from(page.offset / page.limit).map_err(|_| {
        WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the page number cannot be represented",
            RetryAdvice::Never,
        )
    })?;
    // The service numbers pages from one, while the seam counts entries from zero.
    Ok((page_number.saturating_add(1), num_per_page))
}

/// Narrows a seam filter's App to the service's `u32`, or zero when the caller named none.
///
/// The author and personal reads are `GetUserFiles` calls whose `appid` is optional, so a caller that names
/// no App gets the service's own scope rather than a substituted App. The search arm still requires an App,
/// because `QueryFiles` is addressed per App; that refusal stays in `request_for`.
fn app_id_for(filter: &sc_workshop::WorkshopFilter) -> WorkshopResult<u32> {
    match filter.app_id {
        Some(app_id) => u32::try_from(app_id.get()).map_err(|_| {
            WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "the application identity cannot be represented",
                RetryAdvice::Never,
            )
        }),
        None => Ok(0),
    }
}

/// Maps one published-file failure onto the seam's error.
pub(crate) fn workshop_error(error: AccountContentProbeError) -> WorkshopError {
    match error.cause {
        AccountContentProbeCause::RemoteClosed
        | AccountContentProbeCause::ReadTimeout
        | AccountContentProbeCause::TransportIo
        | AccountContentProbeCause::TransportOther => WorkshopError::new(
            WorkshopErrorCode::TemporarilyUnavailable,
            "the connection failed before the service answered",
            RetryAdvice::Immediately,
        ),
        // The request never left this process: a caller that retries the same call repeats the same refusal.
        AccountContentProbeCause::Unsupported => WorkshopError::new(
            WorkshopErrorCode::Unsupported,
            "source does not implement explicit personal ordering",
            RetryAdvice::Never,
        ),
        AccountContentProbeCause::Protocol => WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the request was refused before it was sent",
            RetryAdvice::Never,
        ),
        // The three local refusals name their own precondition, so a device reading says which one it was: a
        // session still coming up, a paging window outside the bounds, or an absent identity.
        AccountContentProbeCause::LocalSessionNotReady => WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the session was not authenticated when the request was sent",
            RetryAdvice::Never,
        ),
        AccountContentProbeCause::LocalBoundsRejected => WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the paging window is outside the bounds this release accepts",
            RetryAdvice::Never,
        ),
        AccountContentProbeCause::LocalIdentityMissing => WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the request named no account or App identity",
            RetryAdvice::Never,
        ),
        AccountContentProbeCause::LocalUserFilesRequestRefused => WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the user-files request named no account or page size",
            RetryAdvice::Never,
        ),
        AccountContentProbeCause::UnenumeratedClientRefusal => WorkshopError::new(
            WorkshopErrorCode::InvalidInput,
            "the client refused the request and this release does not classify that error",
            RetryAdvice::Never,
        ),
        AccountContentProbeCause::PicsTokenDenied
        | AccountContentProbeCause::PicsTokenMissing
        | AccountContentProbeCause::RemoteResult => WorkshopError::new(
            WorkshopErrorCode::AccessDenied,
            "the service refused the request",
            RetryAdvice::Never,
        )
        .with_service_result(error.result),
        _ => WorkshopError::new(
            WorkshopErrorCode::ProviderContractViolation,
            "the response could not be read as this service's model",
            RetryAdvice::Never,
        ),
    }
}

/// The error an operation this provider does not implement reports.
pub(crate) fn unsupported() -> WorkshopError {
    WorkshopError::new(
        WorkshopErrorCode::Unsupported,
        "this provider does not implement the operation",
        RetryAdvice::Never,
    )
}

/// Adapts an injected session to the published-file reads a Workshop facade needs.
///
/// The composition root uses this so a host that supplies one session gets one Workshop interface: the reads
/// are part of the session contract, and a session that does not implement one reports it as unsupported
/// rather than inventing an answer.
pub struct SessionPublishedFileSource {
    session: Arc<dyn crate::SessionProvider>,
}

impl SessionPublishedFileSource {
    /// Wraps an injected session.
    pub fn new(session: Arc<dyn crate::SessionProvider>) -> Self {
        Self { session }
    }
}

/// The typed rejection one session-level failure becomes for the seam.
pub(crate) fn probe_error(error: crate::SessionError) -> AccountContentProbeError {
    let cause = match error {
        crate::SessionError::NotConnected { .. } | crate::SessionError::Closed => {
            AccountContentProbeCause::TransportOther
        }
        _ => AccountContentProbeCause::Protocol,
    };
    AccountContentProbeError {
        stage: crate::AccountContentProbeStage::PublishedFileDetails,
        cause,
        result: None,
        product_info_pages_received: None,
        product_info_response_pending: None,
        product_info_diagnostics: None,
    }
}

impl PublishedFileSource for SessionPublishedFileSource {
    fn workshop_capabilities(&self) -> crate::SessionWorkshopCapabilities {
        self.session.workshop_capabilities()
    }

    fn published_file_details<'a>(
        &'a self,
        app_id: Option<u32>,
        published_file_ids: &'a [u64],
    ) -> crate::BoxFuture<'a, Result<Vec<ProtoPublishedFileDetails>, AccountContentProbeError>>
    {
        Box::pin(async move {
            self.session
                .published_file_details(app_id, published_file_ids)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_subscription_state<'a>(
        &'a self,
        app_id: u32,
        published_file_id: u64,
        list_type: u32,
    ) -> crate::BoxFuture<'a, Result<Option<bool>, AccountContentProbeError>> {
        Box::pin(async move {
            self.session
                .published_file_subscription_state(app_id, published_file_id, list_type)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_app_relationships<'a>(
        &'a self,
        published_file_id: u64,
    ) -> crate::BoxFuture<
        'a,
        Result<Vec<ProtoPublishedFileAppRelationship>, AccountContentProbeError>,
    > {
        Box::pin(async move {
            self.session
                .published_file_app_relationships(published_file_id)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_search<'a>(
        &'a self,
        request: QueryFilesRequest,
    ) -> crate::BoxFuture<
        'a,
        Result<sc_protocol::ProtoPublishedFileQueryFilesResponse, AccountContentProbeError>,
    > {
        Box::pin(async move {
            self.session
                .published_file_search(request)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_set_subscribed<'a>(
        &'a self,
        published_file_id: u64,
        subscribed: bool,
    ) -> crate::BoxFuture<'a, Result<(), AccountContentProbeError>> {
        Box::pin(async move {
            self.session
                .published_file_set_subscribed(published_file_id, subscribed)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_set_favorited<'a>(
        &'a self,
        published_file_id: u64,
        favorited: bool,
    ) -> crate::BoxFuture<'a, Result<(), AccountContentProbeError>> {
        Box::pin(async move {
            self.session
                .published_file_set_favorited(published_file_id, favorited)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_user_files<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
    ) -> crate::BoxFuture<
        'a,
        Result<sc_protocol::ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>,
    > {
        Box::pin(async move {
            self.session
                .published_file_user_files(steam_id, app_id, page, num_per_page, user_files_type)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_user_files_sorted<'a>(
        &'a self,
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        user_files_type: PublishedFileUserFilesType,
        sort: Option<sc_protocol::ProtoPublishedFileUserFilesSort>,
    ) -> crate::BoxFuture<
        'a,
        Result<sc_protocol::ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>,
    > {
        Box::pin(async move {
            self.session
                .published_file_user_files_sorted(
                    steam_id,
                    app_id,
                    page,
                    num_per_page,
                    user_files_type,
                    sort,
                )
                .await
                .map_err(|error| {
                    if sort.is_some()
                        && matches!(error, crate::SessionError::UnsupportedSchema { .. })
                    {
                        AccountContentProbeError {
                            cause: AccountContentProbeCause::Unsupported,
                            ..probe_error(error)
                        }
                    } else {
                        probe_error(error)
                    }
                })
        })
    }

    fn published_file_can_subscribe<'a>(
        &'a self,
        published_file_id: u64,
    ) -> crate::BoxFuture<'a, Result<bool, AccountContentProbeError>> {
        Box::pin(async move {
            self.session
                .published_file_can_subscribe(published_file_id)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_comments<'a>(
        &'a self,
        request: ProtoCommunityGetCommentThreadRequest,
    ) -> crate::BoxFuture<
        'a,
        Result<ProtoCommunityGetCommentThreadResponse, AccountContentProbeError>,
    > {
        Box::pin(async move {
            self.session
                .published_file_comments(request)
                .await
                .map_err(probe_error)
        })
    }

    fn published_file_post_comment<'a>(
        &'a self,
        request: ProtoCommunityPostCommentToThreadRequest,
    ) -> crate::BoxFuture<
        'a,
        Result<ProtoCommunityPostCommentToThreadResponse, AccountContentProbeError>,
    > {
        Box::pin(async move {
            self.session
                .published_file_post_comment(request)
                .await
                .map_err(probe_error)
        })
    }
}

/// A Workshop provider whose reads come from the real session.
pub struct SessionWorkshopProvider<S: PublishedFileSource + ?Sized> {
    source: Arc<S>,
}

impl<S: PublishedFileSource + ?Sized> SessionWorkshopProvider<S> {
    /// Creates a provider over an injected published-file source.
    pub fn new(source: Arc<S>) -> Self {
        Self { source }
    }

    /// Returns the injected source.
    pub fn source(&self) -> &Arc<S> {
        &self.source
    }

    /// Builds the advertised capability matrix: what this provider implements, and what it does not.
    fn capability_report(&self) -> CapabilityReport {
        let supported = self.source.workshop_capabilities();
        let descriptor = |capability, available, authorization| CapabilityDescriptor {
            capability,
            available,
            authorization,
        };
        CapabilityReport {
            sources: vec![SourceCapabilities {
                source: DataSource::UnifiedMessages,
                capabilities: vec![
                    // The authenticated session is supplied by the host, not by the caller, so the two
                    // implemented operations require no caller-supplied authorization.
                    descriptor(
                        WorkshopCapability::Details,
                        supported.details,
                        sc_workshop::AuthorizationRequirement::None,
                    ),
                    descriptor(
                        WorkshopCapability::Search,
                        supported.search,
                        sc_workshop::AuthorizationRequirement::None,
                    ),
                    // The author read is addressed by the account named in the query and authorized by the
                    // host-supplied session, so, like details and search, it needs nothing from the caller.
                    descriptor(
                        WorkshopCapability::AuthorItems,
                        supported.author_items,
                        sc_workshop::AuthorizationRequirement::None,
                    ),
                    // A personal list is read as the signed-in account and for that same account, so the
                    // caller must be signed in; the seam client refuses a query that targets another account.
                    descriptor(
                        WorkshopCapability::PersonalItems,
                        supported.personal_items,
                        sc_workshop::AuthorizationRequirement::SignedIn,
                    ),
                    descriptor(
                        WorkshopCapability::Comments,
                        supported.comments,
                        sc_workshop::AuthorizationRequirement::None,
                    ),
                    // The comment write rides the same host-supplied authenticated session, so, like the
                    // comments read, it requires no caller-supplied authorization of its own.
                    descriptor(
                        WorkshopCapability::PostComment,
                        supported.post_comment,
                        sc_workshop::AuthorizationRequirement::None,
                    ),
                    // Both mutations act on the signed-in account the caller names; the session is the
                    // account, so neither needs the caller to prove ownership of a target beyond that id.
                    descriptor(
                        WorkshopCapability::Subscribe,
                        supported.subscribe,
                        sc_workshop::AuthorizationRequirement::SignedIn,
                    ),
                    descriptor(
                        WorkshopCapability::Favorite,
                        supported.favorite,
                        sc_workshop::AuthorizationRequirement::SignedIn,
                    ),
                ],
            }],
        }
    }

    /// Turns one seam query into the service request, or reports why it cannot.
    fn request_for(
        &self,
        query: WorkshopQuery,
    ) -> WorkshopResult<(QueryFilesRequest, PageRequest)> {
        let Some(app_id) = query.filter.app_id else {
            return Err(WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "a Workshop search needs an App",
                RetryAdvice::Never,
            ));
        };
        if !query.filter.content_types.is_empty()
            || query.filter.visibility != sc_workshop::VisibilityFilter::Any
        {
            return Err(WorkshopError::new(
                WorkshopErrorCode::Unsupported,
                "this provider cannot express a content-type or visibility filter",
                RetryAdvice::Never,
            ));
        }
        let page = query.page;
        let query_type = query_type_for(query.sort, query.text.is_some()).ok_or_else(|| {
            WorkshopError::new(
                WorkshopErrorCode::Unsupported,
                "this provider has no ranking member for the requested sort",
                RetryAdvice::Never,
            )
        })?;
        let (page_number, num_per_page) = user_page_numbers(page)?;
        let request = QueryFilesRequest {
            query_type: i32::try_from(query_type).unwrap_or(0),
            page: page_number,
            num_per_page,
            creator_app_id: u32::try_from(app_id.get()).unwrap_or(0),
            app_id: u32::try_from(app_id.get()).unwrap_or(0),
            search_text: query.text.map(|text| text.into_string()),
            // The seam's tag match mode is carried through, so "any tag" is not silently read as "all tags".
            required_tags: query
                .filter
                .tags
                .iter()
                .map(|tag| tag.as_str().to_owned())
                .collect(),
            excluded_tags: query
                .filter
                .excluded_tags
                .iter()
                .map(|tag| tag.as_str().to_owned())
                .collect(),
            match_all_tags: query.filter.tag_match == TagMatch::All,
            tag_groups: query
                .filter
                .tag_groups
                .iter()
                .map(|group| {
                    group
                        .iter()
                        .map(|tag| tag.as_str().to_owned())
                        .collect::<Vec<_>>()
                })
                .map(|tags| sc_protocol::ProtoPublishedFileTagGroup { tags })
                .collect(),
            days: query.filter.days,
            language: query.filter.language,
            // One window means the times the caller named; a bound it did not name is left absent rather than
            // sent as zero, because zero is the epoch and would be a window the caller never asked for.
            created_range: (query.filter.created_after.is_some()
                || query.filter.created_before.is_some())
            .then_some(sc_protocol::ProtoPublishedFileDateRange {
                start: query.filter.created_after,
                end: query.filter.created_before,
            }),
            // The public service expects the ordinary details payload to be requested explicitly, including
            // for anonymous sessions. Page-row options then add the display fields the product renders.
            return_details: true,
            result_fields: PublishedFileResultFields::PAGE_ROWS,
        };
        Ok((request, page))
    }

    /// Maps one service page of published-file entries onto the seam's page, including the next window.
    ///
    /// `search`, `author_items` and `personal_items` share this mapping, so the three reads cannot drift in
    /// how they paginate, which entries they drop, or how they report a degraded page.
    fn summary_page_from_items(
        &self,
        details: &[ProtoPublishedFileDetails],
        total: u32,
        request: PageRequest,
    ) -> Sourced<WorkshopPage<WorkshopSummary>> {
        // The service's own item count decides where the next window starts, so an entry this provider drops
        // still advances pagination; the page the caller sees holds only items the service answered about.
        let returned = u64::try_from(details.len()).unwrap_or(u64::MAX);
        let mut dropped = false;
        let mut banned = false;
        let items: Vec<WorkshopSummary> = details
            .iter()
            .filter(|item| {
                if item.result == 1 {
                    banned |= item.banned;
                    true
                } else {
                    // An entry the service refused is not an item: reporting it would present a refusal as
                    // content, so it is dropped and the page says a field was unavailable.
                    dropped = true;
                    false
                }
            })
            .map(|item| summary_from_published_file(item).value)
            .collect();
        let total = u64::from(total);
        let more = request
            .offset
            .checked_add(returned)
            .is_some_and(|end| end < total && returned > 0);
        let next = more
            .then(|| PageRequest {
                offset: request.offset.saturating_add(returned),
                limit: request.limit,
            })
            .filter(|next| next.end().is_ok());
        // One degradation covers every field the mapping left unknown: the report is per source, not per
        // field, and a page whose first item carried an unavailable field says so once.
        let degraded = dropped
            || banned
            || details
                .first()
                .is_some_and(|item| !summary_from_published_file(item).report.degraded.is_empty());
        Sourced {
            value: WorkshopPage {
                items,
                request,
                next,
                total: Field::Value {
                    value: total,
                    source: DataSource::UnifiedMessages,
                },
            },
            report: SourceReport {
                source: DataSource::UnifiedMessages,
                degraded: if degraded {
                    vec![Degradation {
                        source: DataSource::UnifiedMessages,
                        reason: DegradationReason::FieldUnavailable,
                    }]
                } else {
                    Vec::new()
                },
            },
        }
    }

    /// Turns one seam comment query and the item's author into the community service request, or reports
    /// why it cannot be expressed.
    fn comment_request_for(
        &self,
        query: &CommentQuery,
        owner_id: u64,
    ) -> WorkshopResult<ProtoCommunityGetCommentThreadRequest> {
        let start = i32::try_from(query.page.offset).map_err(|_| {
            WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "the comment cursor cannot be represented",
                RetryAdvice::Never,
            )
        })?;
        let count = i32::try_from(query.page.limit).map_err(|_| {
            WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "the comment page size cannot be represented",
                RetryAdvice::Never,
            )
        })?;
        if count <= 0 {
            return Err(WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "the comment page size must be positive",
                RetryAdvice::Never,
            ));
        }
        Ok(ProtoCommunityGetCommentThreadRequest {
            steam_id: owner_id,
            comment_thread_type: COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
            feature_id: query.item_id.get(),
            feature_id2: COMMENT_THREAD_FEATURE2_PUBLISHED_FILE,
            start,
            count,
            // The service orders newest first unless asked for oldest first, which is the seam's other state.
            oldest_first: comment_oldest_first(query.sort),
        })
    }

    /// Maps one community thread page onto the seam's comment page, including the next window.
    fn comment_page_from_response(
        &self,
        query: &CommentQuery,
        response: ProtoCommunityGetCommentThreadResponse,
    ) -> Sourced<WorkshopPage<WorkshopComment>> {
        let returned = u64::try_from(response.comments.len()).unwrap_or(u64::MAX);
        let items: Vec<WorkshopComment> = response
            .comments
            .iter()
            .map(|comment| comment_from_community_comment(comment, query.item_id).value)
            .collect();
        // The thread reports its own size, but a service that omits it still lets a full page advance: the
        // next window is only offered when the page came back full.
        let total = response
            .total_count
            .and_then(|total| u64::try_from(total).ok());
        let more = match total {
            Some(total) => query
                .page
                .offset
                .checked_add(returned)
                .is_some_and(|end| end < total && returned > 0),
            None => returned > 0 && returned >= query.page.limit,
        };
        let next = more
            .then(|| PageRequest {
                offset: query.page.offset.saturating_add(returned),
                limit: query.page.limit,
            })
            .filter(|next| next.end().is_ok());
        // Every mapped comment leaves `updated_at` unknown because the thread reports no edit time, so a
        // page that holds comments reports one unavailable field and an empty page reports none.
        let degraded = !items.is_empty();
        Sourced {
            value: WorkshopPage {
                items,
                request: query.page,
                next,
                total: match total {
                    Some(total) => Field::Value {
                        value: total,
                        source: DataSource::UnifiedMessages,
                    },
                    None => Field::Unknown {
                        source: DataSource::UnifiedMessages,
                    },
                },
            },
            report: SourceReport {
                source: DataSource::UnifiedMessages,
                degraded: if degraded {
                    vec![Degradation {
                        source: DataSource::UnifiedMessages,
                        reason: DegradationReason::FieldUnavailable,
                    }]
                } else {
                    Vec::new()
                },
            },
        }
    }
}

/// One details read, with or without the App the item belongs to.
fn details_request<'a, S: PublishedFileSource + ?Sized>(
    provider: &'a SessionWorkshopProvider<S>,
    item_id: WorkshopId,
    app_id: Option<u32>,
    enrich_interactions: bool,
) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
    Box::pin(async move {
        let items = provider
            .source
            .published_file_details(app_id, &[item_id.get()])
            .await
            .map_err(workshop_error)?;
        let item = items
            .iter()
            .find(|item| item.published_file_id == item_id.get())
            .ok_or_else(|| {
                WorkshopError::new(
                    WorkshopErrorCode::NotFound,
                    "the service returned no item with this identity",
                    RetryAdvice::Never,
                )
            })?;
        ensure_success(item)?;
        let mut detail = detail_from_published_file(item);
        if !enrich_interactions {
            return Ok(detail);
        }
        // The item's details state how many accounts subscribe to it, never whether *this* account does, so the
        // two rows that answer the caller's own state are read here: the subscription list for one, and the
        // item's app relationships - of which one value is the favourite - for the other. Each is the same call
        // the removed Android path made. A read that fails, or a service that answers about another item, leaves
        // its row `Unknown` rather than inventing a state: a wrong "subscribed" is worse than an absent one,
        // because the product's toggle derives the state it asks for from this row.
        let item_id = item_id.get();
        let app_for_state = match app_id {
            Some(app_id) => Some(app_id),
            None => match detail.value.summary.app_id {
                Field::Value { value, .. } => u32::try_from(value.get()).ok(),
                _ => None,
            },
        };
        if let Some(app_id) = app_for_state {
            if let Ok(Some(subscribed)) = provider
                .source
                .published_file_subscription_state(
                    app_id,
                    item_id,
                    sc_protocol::SUBSCRIPTION_LIST_TYPE,
                )
                .await
            {
                detail.value.interaction.subscribed = Field::Value {
                    value: subscribed,
                    source: DataSource::UnifiedMessages,
                };
            }
        }
        // The favourite is the same question about the other list, not a relationship read: the service
        // answers an empty `GetAppRelationships` list for items it lists as favourited, while this call
        // answers `in-list` for them under `FAVORITES_LIST_TYPE` and not under the subscription value.
        if let Some(app_id) = app_for_state {
            if let Ok(Some(favorited)) = provider
                .source
                .published_file_subscription_state(
                    app_id,
                    item_id,
                    sc_protocol::FAVORITES_LIST_TYPE,
                )
                .await
            {
                detail.value.interaction.favorited = Field::Value {
                    value: favorited,
                    source: DataSource::UnifiedMessages,
                };
            }
        }
        Ok(detail)
    })
}

fn details_many_request<'a, S: PublishedFileSource + ?Sized + 'static>(
    provider: &'a SessionWorkshopProvider<S>,
    item_ids: &'a [WorkshopId],
    app_id: Option<u32>,
) -> sc_workshop::BoxFuture<'a, WorkshopResult<Vec<WorkshopDetailsItem>>> {
    Box::pin(async move {
        let raw_ids: Vec<u64> = item_ids.iter().map(|item| item.get()).collect();
        let returned = provider
            .source
            .published_file_details(app_id, &raw_ids)
            .await
            .map_err(workshop_error)?;
        let mut by_id = std::collections::HashMap::with_capacity(returned.len());
        for item in &returned {
            by_id.entry(item.published_file_id).or_insert(item);
        }
        Ok(item_ids
            .iter()
            .map(|&item_id| {
                let result = match by_id.get(&item_id.get()) {
                    Some(item) => ensure_success(item).map(|()| detail_from_published_file(item)),
                    None => Err(WorkshopError::new(
                        WorkshopErrorCode::NotFound,
                        "the service returned no item with this identity",
                        RetryAdvice::Never,
                    )
                    .with_item(item_id)),
                };
                WorkshopDetailsItem { item_id, result }
            })
            .collect())
    })
}

impl<S: PublishedFileSource + ?Sized + 'static> WorkshopProvider for SessionWorkshopProvider<S> {
    fn capabilities(&self) -> CapabilityReport {
        self.capability_report()
    }

    fn details<'a>(
        &'a self,
        item_id: WorkshopId,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
        details_request(self, item_id, None, true)
    }

    /// Reads one item's details with the App named in the request.
    ///
    /// The service's `GetDetails` is addressed within an App, and the product's own path sent the App id it
    /// knew; a details read that names none is an unscoped question whose answer may omit the item, which is
    /// the intermittent failure a device run showed. An App the protocol's field cannot carry is refused
    /// rather than quietly turned back into that unscoped question.
    fn details_many<'a>(
        &'a self,
        item_ids: &'a [WorkshopId],
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Vec<WorkshopDetailsItem>>> {
        details_many_request(self, item_ids, None)
    }

    fn details_many_in_app<'a>(
        &'a self,
        item_ids: &'a [WorkshopId],
        app_id: sc_types::AppId,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Vec<WorkshopDetailsItem>>> {
        match u32::try_from(app_id.get()) {
            Ok(app_id) => details_many_request(self, item_ids, Some(app_id)),
            Err(_) => Box::pin(async move {
                Err(WorkshopError::new(
                    WorkshopErrorCode::InvalidInput,
                    "the App identity exceeds the protocol field",
                    RetryAdvice::Never,
                ))
            }),
        }
    }

    fn details_in_app<'a>(
        &'a self,
        item_id: WorkshopId,
        app_id: sc_types::AppId,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
        match u32::try_from(app_id.get()) {
            Ok(app_id) => details_request(self, item_id, Some(app_id), true),
            Err(_) => Box::pin(async move {
                Err(WorkshopError::new(
                    WorkshopErrorCode::InvalidInput,
                    "the App id is beyond the range this protocol carries",
                    RetryAdvice::Never,
                ))
            }),
        }
    }

    fn resolution_details<'a>(
        &'a self,
        item_id: WorkshopId,
        app_id: Option<sc_types::AppId>,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
        match app_id.map(|app_id| u32::try_from(app_id.get())).transpose() {
            Ok(app_id) => details_request(self, item_id, app_id, false),
            Err(_) => Box::pin(async move {
                Err(WorkshopError::new(
                    WorkshopErrorCode::InvalidInput,
                    "the App id is beyond the range this protocol carries",
                    RetryAdvice::Never,
                ))
            }),
        }
    }

    fn search<'a>(
        &'a self,
        query: WorkshopQuery,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        Box::pin(async move {
            let (request, page) = self.request_for(query)?;
            let response = self
                .source
                .published_file_search(request)
                .await
                .map_err(workshop_error)?;
            Ok(
                self.summary_page_from_items(
                    &response.published_file_details,
                    response.total,
                    page,
                ),
            )
        })
    }

    fn author_items<'a>(
        &'a self,
        query: AuthorQuery,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        Box::pin(async move {
            // The author read is the same `GetUserFiles` call the personal lists use, addressed by the
            // creator's account and the "myfiles" selector the old path sent for a creator's items. The
            // service's own count and the shared page mapping keep paging identical to `search`.
            let app_id = app_id_for(&query.filter)?;
            let (page_number, num_per_page) = user_page_numbers(query.page)?;
            let response = self
                .source
                .published_file_user_files(
                    query.author_id.get(),
                    app_id,
                    page_number,
                    num_per_page,
                    PublishedFileUserFilesType::Published,
                )
                .await
                .map_err(workshop_error)?;
            Ok(self.summary_page_from_items(
                &response.published_file_details,
                response.total,
                query.page,
            ))
        })
    }

    fn personal_items<'a>(
        &'a self,
        authorization: Authorization,
        query: PersonalQuery,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        Box::pin(async move {
            // The seam client refuses a query that targets an account other than the authorized one; the
            // provider repeats that check because it can be called directly.
            if authorization.account_id != query.account_id {
                return Err(WorkshopError::new(
                    WorkshopErrorCode::AccessDenied,
                    "a personal read must target the authorized account",
                    RetryAdvice::Never,
                ));
            }
            // A zero identity is nobody, never an account, so the read is refused here with the same taxonomy
            // the session source's own guard produces for an unauthenticated or zero-account call.
            if query.account_id.is_zero() {
                return Err(WorkshopError::new(
                    WorkshopErrorCode::InvalidInput,
                    "a personal read needs a non-zero account",
                    RetryAdvice::Never,
                ));
            }
            let sort = personal_sort_for(query.sort, query.list)?;
            let selector = match query.list {
                PersonalList::Published => PublishedFileUserFilesType::Published,
                PersonalList::Subscribed => PublishedFileUserFilesType::Subscribed,
                PersonalList::Favorited => PublishedFileUserFilesType::Favorited,
            };
            let app_id = app_id_for(&query.filter)?;
            let (page_number, num_per_page) = user_page_numbers(query.page)?;
            let response = self
                .source
                .published_file_user_files_sorted(
                    query.account_id.get(),
                    app_id,
                    page_number,
                    num_per_page,
                    selector,
                    sort,
                )
                .await
                .map_err(workshop_error)?;
            Ok(self.summary_page_from_items(
                &response.published_file_details,
                response.total,
                query.page,
            ))
        })
    }

    fn comments<'a>(
        &'a self,
        query: CommentQuery,
    ) -> sc_workshop::BoxFuture<
        'a,
        WorkshopResult<Sourced<WorkshopPage<sc_workshop::WorkshopComment>>>,
    > {
        Box::pin(async move {
            let item_id = query.item_id.get();
            // The seam's query carries only the item, while the community thread is addressed by the item's
            // owner and its identity. The owner is read from the item's details first, the same order the
            // platform caller resolves it, so the provider never asks its host for an account it can read.
            let details = self
                .source
                .published_file_details(None, &[item_id])
                .await
                .map_err(workshop_error)?;
            let item = details
                .iter()
                .find(|item| item.published_file_id == item_id)
                .ok_or_else(|| {
                    WorkshopError::new(
                        WorkshopErrorCode::NotFound,
                        "the service returned no item with this identity",
                        RetryAdvice::Never,
                    )
                })?;
            ensure_success(item)?;
            let owner_id = item.creator.ok_or_else(|| {
                WorkshopError::new(
                    WorkshopErrorCode::ProviderContractViolation,
                    "the service did not report the item's author, so its comment thread cannot be addressed",
                    RetryAdvice::Never,
                )
            })?;
            let request = self.comment_request_for(&query, owner_id)?;
            let response = self
                .source
                .published_file_comments(request)
                .await
                .map_err(workshop_error)?;
            Ok(self.comment_page_from_response(&query, response))
        })
    }

    fn post_comment<'a>(
        &'a self,
        post: CommentPost,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<CommentId>>> {
        Box::pin(async move {
            // The write goes to the same thread the comments read addresses: the item's owner, the published
            // file thread kind, and the same `-1` second key. The body is the only free-form field, and it is
            // carried no further than the request.
            let request = ProtoCommunityPostCommentToThreadRequest {
                steam_id: post.owner_id.get(),
                comment_thread_type: COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
                feature_id: post.item_id.get(),
                feature_id2: COMMENT_THREAD_FEATURE2_PUBLISHED_FILE,
                text: post.body.into_string(),
                // A top-level comment: this seam does not carry a parent comment.
                parent_comment_id: None,
            };
            let response = self
                .source
                .published_file_post_comment(request)
                .await
                .map_err(workshop_error)?;
            // The service answers with the identity of the comment it created; reporting it is the write's
            // confirmed state, and a zero identity is refused by the seam client as a contract violation.
            Ok(Sourced {
                value: CommentId::new(response.comment_id),
                report: SourceReport {
                    source: DataSource::UnifiedMessages,
                    degraded: Vec::new(),
                },
            })
        })
    }

    fn set_subscribed<'a>(
        &'a self,
        request: InteractionRequest,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
        Box::pin(async move {
            self.source
                .published_file_set_subscribed(request.item_id.get(), request.enabled)
                .await
                .map_err(workshop_error)?;
            // The service's answer to subscribe and unsubscribe carries no fields this SDK reads, so the
            // confirmed state is the state that was requested, reported from the same source as every read.
            Ok(Sourced {
                value: InteractionResult {
                    item_id: request.item_id,
                    account_id: request.authorization.account_id,
                    enabled: request.enabled,
                },
                report: SourceReport {
                    source: DataSource::UnifiedMessages,
                    degraded: Vec::new(),
                },
            })
        })
    }

    fn set_favorited<'a>(
        &'a self,
        request: InteractionRequest,
    ) -> sc_workshop::BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
        Box::pin(async move {
            // The favourite is the published-file service's app relationship, not a vote and not the item's
            // `favorited` count, so it goes through the source's app-relationship call. The answer carries no
            // fields, so, as with subscribe, the confirmed state is the state that was requested, reported
            // from the same source as every read.
            self.source
                .published_file_set_favorited(request.item_id.get(), request.enabled)
                .await
                .map_err(workshop_error)?;
            Ok(Sourced {
                value: InteractionResult {
                    item_id: request.item_id,
                    account_id: request.authorization.account_id,
                    enabled: request.enabled,
                },
                report: SourceReport {
                    source: DataSource::UnifiedMessages,
                    degraded: Vec::new(),
                },
            })
        })
    }
}

/// Whether the service's own result for one item is the success result.
///
/// The result number is carried, not interpreted: only `1` is treated as success, and anything else is
/// reported as a refusal rather than translated into a guessed meaning.
fn ensure_success(item: &ProtoPublishedFileDetails) -> WorkshopResult<()> {
    if item.result == 1 {
        return Ok(());
    }
    Err(WorkshopError::new(
        WorkshopErrorCode::AccessDenied,
        "the service did not return this item",
        RetryAdvice::Never,
    )
    .with_service_result(i32::try_from(item.result).ok()))
}

/// The account identity used by interaction tests.
#[cfg(test)]
mod tests {
    use super::*;
    use sc_protocol::ProtoCommunityComment;
    use sc_protocol::ProtoPublishedFileTag as ProtoPublishedFileTagRow;
    use sc_types::Utf8Text;
    use sc_workshop::{AccountId, CommentId};
    use std::sync::Mutex;

    /// One recorded `GetUserFiles` request: the account, App, page window and selector.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct UserFileRequest {
        steam_id: u64,
        app_id: u32,
        page: u32,
        num_per_page: u32,
        selector: PublishedFileUserFilesType,
        sort: Option<sc_protocol::ProtoPublishedFileUserFilesSort>,
    }

    /// A synthetic source: fixed items, pages and comments, and a recorded request log.
    struct SyntheticSource {
        details: Vec<ProtoPublishedFileDetails>,
        page: sc_protocol::ProtoPublishedFileQueryFilesResponse,
        comments: Vec<ProtoCommunityComment>,
        comment_total: Option<i32>,
        failure: Option<AccountContentProbeCause>,
        /// One entry per details read: the App it named, or `None` for the unscoped question.
        detail_app_ids: Mutex<Vec<Option<u32>>>,
        /// The complete identity slice supplied to each details read.
        detail_item_ids: Mutex<Vec<Vec<u64>>>,
        /// One entry per subscription-state read: the App it was scoped to.
        state_app_ids: Mutex<Vec<u32>>,
        /// What the subscription read answers: `Some(true)`/`Some(false)` for this item, `None` for a service
        /// that answered about a different item.
        subscription_state: Option<bool>,
        /// What the favourites-list read answers, the same shape as `subscription_state`.
        favorite_state: Option<bool>,
        /// When set, only the two account-state reads fail: the details read still answers, so the rows an
        /// unanswered read leaves alone are observable.
        state_failure: Option<AccountContentProbeCause>,
        requests: Mutex<Vec<QueryFilesRequest>>,
        user_file_requests: Mutex<Vec<UserFileRequest>>,
        favorites: Mutex<Vec<(u64, bool)>>,
        comment_requests: Mutex<Vec<ProtoCommunityGetCommentThreadRequest>>,
        comment_posts: Mutex<Vec<ProtoCommunityPostCommentToThreadRequest>>,
    }

    impl SyntheticSource {
        fn new(details: Vec<ProtoPublishedFileDetails>, total: u32) -> Self {
            Self {
                details: details.clone(),
                page: sc_protocol::ProtoPublishedFileQueryFilesResponse {
                    total,
                    published_file_details: details,
                    next_cursor: None,
                },
                comments: Vec::new(),
                comment_total: None,
                failure: None,
                detail_app_ids: Mutex::new(Vec::new()),
                detail_item_ids: Mutex::new(Vec::new()),
                state_app_ids: Mutex::new(Vec::new()),
                subscription_state: None,
                favorite_state: None,
                state_failure: None,
                requests: Mutex::new(Vec::new()),
                user_file_requests: Mutex::new(Vec::new()),

                favorites: Mutex::new(Vec::new()),
                comment_requests: Mutex::new(Vec::new()),
                comment_posts: Mutex::new(Vec::new()),
            }
        }

        fn failing(cause: AccountContentProbeCause) -> Self {
            Self {
                details: Vec::new(),
                page: sc_protocol::ProtoPublishedFileQueryFilesResponse::default(),
                comments: Vec::new(),
                comment_total: None,
                failure: Some(cause),
                detail_app_ids: Mutex::new(Vec::new()),
                detail_item_ids: Mutex::new(Vec::new()),
                state_app_ids: Mutex::new(Vec::new()),
                subscription_state: None,
                favorite_state: None,
                state_failure: None,
                requests: Mutex::new(Vec::new()),
                user_file_requests: Mutex::new(Vec::new()),
                favorites: Mutex::new(Vec::new()),
                comment_requests: Mutex::new(Vec::new()),
                comment_posts: Mutex::new(Vec::new()),
            }
        }
    }

    fn error(cause: AccountContentProbeCause) -> AccountContentProbeError {
        AccountContentProbeError {
            stage: crate::AccountContentProbeStage::PublishedFileDetails,
            cause,
            result: None,
            product_info_pages_received: None,
            product_info_response_pending: None,
            product_info_diagnostics: None,
        }
    }

    impl PublishedFileSource for SyntheticSource {
        fn published_file_details<'a>(
            &'a self,
            app_id: Option<u32>,
            published_file_ids: &'a [u64],
        ) -> crate::BoxFuture<'a, Result<Vec<ProtoPublishedFileDetails>, AccountContentProbeError>>
        {
            Box::pin(async move {
                self.detail_app_ids.lock().expect("lock").push(app_id);
                self.detail_item_ids
                    .lock()
                    .expect("lock")
                    .push(published_file_ids.to_vec());
                match self.failure {
                    Some(cause) => Err(error(cause)),
                    None => Ok(self.details.clone()),
                }
            })
        }

        fn published_file_subscription_state<'a>(
            &'a self,
            app_id: u32,
            published_file_id: u64,
            list_type: u32,
        ) -> crate::BoxFuture<'a, Result<Option<bool>, AccountContentProbeError>> {
            Box::pin(async move {
                self.state_app_ids.lock().expect("lock").push(app_id);
                let _ = published_file_id;
                match self.state_failure.or(self.failure) {
                    Some(cause) => Err(error(cause)),
                    // Each list answers for itself: a test that sets one list's state must not have the other
                    // list answer it.
                    None => Ok(match list_type {
                        sc_protocol::SUBSCRIPTION_LIST_TYPE => self.subscription_state,
                        sc_protocol::FAVORITES_LIST_TYPE => self.favorite_state,
                        _ => None,
                    }),
                }
            })
        }

        fn published_file_app_relationships<'a>(
            &'a self,
            _published_file_id: u64,
        ) -> crate::BoxFuture<
            'a,
            Result<Vec<ProtoPublishedFileAppRelationship>, AccountContentProbeError>,
        > {
            Box::pin(async move {
                match self.state_failure.or(self.failure) {
                    Some(cause) => Err(error(cause)),
                    // The service answers this read with no relationships at all for a favourited item, which
                    // is exactly why the favourite no longer comes from here; the stub keeps that shape.
                    None => Ok(Vec::new()),
                }
            })
        }

        fn published_file_search<'a>(
            &'a self,
            request: QueryFilesRequest,
        ) -> crate::BoxFuture<
            'a,
            Result<sc_protocol::ProtoPublishedFileQueryFilesResponse, AccountContentProbeError>,
        > {
            Box::pin(async move {
                self.requests.lock().expect("lock").push(request);
                match self.failure {
                    Some(cause) => Err(error(cause)),
                    None => Ok(self.page.clone()),
                }
            })
        }

        fn published_file_set_subscribed<'a>(
            &'a self,
            _published_file_id: u64,
            _subscribed: bool,
        ) -> crate::BoxFuture<'a, Result<(), AccountContentProbeError>> {
            Box::pin(async move {
                match self.failure {
                    Some(cause) => Err(error(cause)),
                    None => Ok(()),
                }
            })
        }

        fn published_file_set_favorited<'a>(
            &'a self,
            published_file_id: u64,
            favorited: bool,
        ) -> crate::BoxFuture<'a, Result<(), AccountContentProbeError>> {
            Box::pin(async move {
                self.favorites
                    .lock()
                    .expect("lock")
                    .push((published_file_id, favorited));
                match self.failure {
                    Some(cause) => Err(error(cause)),
                    None => Ok(()),
                }
            })
        }

        fn published_file_user_files<'a>(
            &'a self,
            steam_id: u64,
            app_id: u32,
            page: u32,
            num_per_page: u32,
            selector: PublishedFileUserFilesType,
        ) -> crate::BoxFuture<
            'a,
            Result<sc_protocol::ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>,
        > {
            Box::pin(async move {
                // The account is recorded as the source received it, so a test can prove the read was
                // addressed to the account the query named rather than to the host's own.
                self.user_file_requests
                    .lock()
                    .expect("lock")
                    .push(UserFileRequest {
                        steam_id,
                        app_id,
                        page,
                        num_per_page,
                        selector,
                        sort: None,
                    });
                match self.failure {
                    Some(cause) => Err(error(cause)),
                    None => Ok(sc_protocol::ProtoPublishedFileGetUserFilesResponse {
                        total: self.page.total,
                        start_index: 0,
                        published_file_details: self.details.clone(),
                    }),
                }
            })
        }

        fn published_file_user_files_sorted<'a>(
            &'a self,
            steam_id: u64,
            app_id: u32,
            page: u32,
            num_per_page: u32,
            selector: PublishedFileUserFilesType,
            sort: Option<sc_protocol::ProtoPublishedFileUserFilesSort>,
        ) -> crate::BoxFuture<
            'a,
            Result<sc_protocol::ProtoPublishedFileGetUserFilesResponse, AccountContentProbeError>,
        > {
            Box::pin(async move {
                let result = self
                    .published_file_user_files(steam_id, app_id, page, num_per_page, selector)
                    .await;
                self.user_file_requests
                    .lock()
                    .expect("lock")
                    .last_mut()
                    .expect("record")
                    .sort = sort;
                result
            })
        }

        fn published_file_can_subscribe<'a>(
            &'a self,
            _published_file_id: u64,
        ) -> crate::BoxFuture<'a, Result<bool, AccountContentProbeError>> {
            Box::pin(async move { Ok(true) })
        }

        fn published_file_comments<'a>(
            &'a self,
            request: ProtoCommunityGetCommentThreadRequest,
        ) -> crate::BoxFuture<
            'a,
            Result<ProtoCommunityGetCommentThreadResponse, AccountContentProbeError>,
        > {
            Box::pin(async move {
                self.comment_requests.lock().expect("lock").push(request);
                match self.failure {
                    Some(cause) => Err(error(cause)),
                    None => Ok(ProtoCommunityGetCommentThreadResponse {
                        comments: self.comments.clone(),
                        total_count: self.comment_total,
                    }),
                }
            })
        }

        fn published_file_post_comment<'a>(
            &'a self,
            request: ProtoCommunityPostCommentToThreadRequest,
        ) -> crate::BoxFuture<
            'a,
            Result<ProtoCommunityPostCommentToThreadResponse, AccountContentProbeError>,
        > {
            Box::pin(async move {
                self.comment_posts.lock().expect("lock").push(request);
                match self.failure {
                    Some(cause) => Err(error(cause)),
                    None => Ok(ProtoCommunityPostCommentToThreadResponse {
                        comment_id: 1_513_497_429,
                    }),
                }
            })
        }
    }

    fn comment(id: u64, text: &str) -> ProtoCommunityComment {
        ProtoCommunityComment {
            comment_id: id,
            author_id: Some(2),
            created_at: Some(1_700_000_000),
            body: Some(text.to_owned()),
        }
    }

    fn item(id: u64) -> ProtoPublishedFileDetails {
        ProtoPublishedFileDetails {
            result: 1,
            published_file_id: id,
            creator: Some(76_561_197_999_999_999),
            consumer_app_id: Some(431_960),
            title: Some("A synthetic wallpaper".to_owned()),
            file_size: 4_194_304,
            preview_url: Some("https://example.invalid/preview.jpg".to_owned()),
            time_created: 1_700_000_000,
            time_updated: 1_700_000_100,
            subscriptions: 12,
            favorited: 3,
            tags: vec![ProtoPublishedFileTagRow {
                tag: Some("Synthetic".to_owned()),
            }],
            ..ProtoPublishedFileDetails::default()
        }
    }

    fn provider(source: SyntheticSource) -> SessionWorkshopProvider<SyntheticSource> {
        SessionWorkshopProvider::new(Arc::new(source))
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    #[test]
    fn the_capability_report_advertises_every_operation_the_provider_serves() {
        // Every operation the family defines is implemented now, so the matrix advertises all eight rather
        // than claiming an operation is missing. This assertion was deliberately flipped with the three arms
        // below; the previous expectation was that AuthorItems, PersonalItems and Favorite were false.
        let capabilities = provider(SyntheticSource::new(Vec::new(), 0)).capabilities();
        for served in [
            WorkshopCapability::Details,
            WorkshopCapability::Search,
            WorkshopCapability::AuthorItems,
            WorkshopCapability::PersonalItems,
            WorkshopCapability::Comments,
            WorkshopCapability::PostComment,
            WorkshopCapability::Subscribe,
            WorkshopCapability::Favorite,
        ] {
            assert!(
                capabilities.supports(served),
                "{served:?} must be advertised"
            );
        }
        // The author read takes nothing from the caller beyond the account in the query, while the personal
        // read and both mutations act as the caller-named signed-in account.
        assert_eq!(
            capabilities.authorization_for(WorkshopCapability::AuthorItems),
            Some(sc_workshop::AuthorizationRequirement::None)
        );
        assert_eq!(
            capabilities.authorization_for(WorkshopCapability::PersonalItems),
            Some(sc_workshop::AuthorizationRequirement::SignedIn)
        );
        assert_eq!(
            capabilities.authorization_for(WorkshopCapability::Favorite),
            Some(sc_workshop::AuthorizationRequirement::SignedIn)
        );
    }

    #[test]
    fn comments_resolve_the_item_author_then_map_the_page() {
        let mut source = SyntheticSource::new(vec![item(7)], 1);
        source.comments = vec![
            comment(11, "A synthetic comment"),
            comment(12, "Another synthetic comment"),
        ];
        source.comment_total = Some(3);
        let source = Arc::new(source);
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let page = block_on(provider.comments(CommentQuery {
            item_id: WorkshopId::new(7),
            sort: CommentSort::OldestFirst,
            page: PageRequest::new(0, 2).expect("page"),
        }))
        .expect("comments");
        assert_eq!(page.value.items.len(), 2);
        let first = &page.value.items[0];
        assert_eq!(first.id, CommentId::new(11));
        assert_eq!(first.item_id, WorkshopId::new(7));
        assert_eq!(
            first.author_id,
            Field::Value {
                value: AccountId::new(2),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            first.body,
            Field::Value {
                value: Utf8Text::new("A synthetic comment"),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            first.created_at_unix_ms,
            Field::Value {
                value: 1_700_000_000_000,
                source: DataSource::UnifiedMessages
            }
        );
        assert!(matches!(
            first.updated_at_unix_ms,
            Field::Unknown {
                source: DataSource::UnifiedMessages
            }
        ));
        assert_eq!(
            page.value.total,
            Field::Value {
                value: 3,
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            page.value.next,
            Some(PageRequest {
                offset: 2,
                limit: 2
            })
        );
        assert_eq!(page.report.source, DataSource::UnifiedMessages);

        // The request is the evidence for the address: the item's author read from its details, the public
        // thread kind, the platform's second key, the page window and the oldest-first ordering.
        let requests = source.comment_requests.lock().expect("lock").clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].steam_id, 76_561_197_999_999_999);
        assert_eq!(
            requests[0].comment_thread_type,
            COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC
        );
        assert_eq!(requests[0].feature_id, 7);
        assert_eq!(
            requests[0].feature_id2,
            COMMENT_THREAD_FEATURE2_PUBLISHED_FILE
        );
        assert_eq!(requests[0].start, 0);
        assert_eq!(requests[0].count, 2);
        assert!(requests[0].oldest_first);
    }

    #[test]
    fn comments_report_an_item_without_a_reported_author_as_a_contract_violation() {
        // The thread is addressed by the item's author, so an item whose author the service did not report
        // cannot be read: reporting an empty comment page would present a missing address as no comments.
        let mut source = SyntheticSource::new(vec![item(7)], 1);
        source.details[0].creator = None;
        let refused = block_on(provider(source).comments(CommentQuery {
            item_id: WorkshopId::new(7),
            sort: CommentSort::NewestFirst,
            page: PageRequest::new(0, 10).expect("page"),
        }))
        .expect_err("no author");
        assert_eq!(refused.code, WorkshopErrorCode::ProviderContractViolation);
    }

    #[test]
    fn the_seam_client_accepts_a_comment_page_and_refuses_a_missing_item() {
        let mut source = SyntheticSource::new(vec![item(7)], 1);
        source.comments = vec![comment(11, "A synthetic comment")];
        source.comment_total = Some(1);
        let client = sc_workshop::WorkshopClient::new(Arc::new(provider(source)));
        let page = block_on(client.comments(CommentQuery {
            item_id: WorkshopId::new(7),
            sort: CommentSort::OldestFirst,
            page: PageRequest::new(0, 10).expect("page"),
        }))
        .expect("client comments");
        assert_eq!(page.value.items.len(), 1);
        assert_eq!(page.value.items[0].id, CommentId::new(11));
        assert_eq!(page.value.items[0].item_id, WorkshopId::new(7));

        // The provider resolves the item before the thread, so an item the service does not return is
        // reported as not found rather than as an empty comment page.
        let missing = block_on(provider(SyntheticSource::new(vec![item(8)], 1)).comments(
            CommentQuery {
                item_id: WorkshopId::new(7),
                sort: CommentSort::OldestFirst,
                page: PageRequest::new(0, 10).expect("page"),
            },
        ))
        .expect_err("missing item");
        assert_eq!(missing.code, WorkshopErrorCode::NotFound);
    }

    #[test]
    fn details_maps_the_item_and_reports_a_missing_one_as_not_found() {
        let details =
            block_on(provider(SyntheticSource::new(vec![item(7)], 0)).details(WorkshopId::new(7)))
                .expect("details");
        assert_eq!(details.value.summary.id, WorkshopId::new(7));
        assert_eq!(
            details.value.summary.title,
            Field::Value {
                value: Utf8Text::new("A synthetic wallpaper"),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            details.value.file_size,
            Field::Value {
                value: 4_194_304,
                source: DataSource::UnifiedMessages
            }
        );

        // An item the service did not return is not found, and an item it returned with another result is a
        // refusal: neither becomes a fabricated detail.
        let missing =
            block_on(provider(SyntheticSource::new(vec![item(8)], 0)).details(WorkshopId::new(7)))
                .expect_err("must not be found");
        assert_eq!(missing.code, WorkshopErrorCode::NotFound);

        let mut refused = item(7);
        refused.result = 9;
        let refused =
            block_on(provider(SyntheticSource::new(vec![refused], 0)).details(WorkshopId::new(7)))
                .expect_err("must be refused");
        assert_eq!(refused.code, WorkshopErrorCode::AccessDenied);
    }

    #[test]
    fn details_many_uses_one_call_preserves_input_order_and_keeps_partial_results() {
        let mut refused = item(8);
        refused.result = 9;
        let source = Arc::new(SyntheticSource::new(vec![item(9), refused, item(7)], 0));
        let provider = Arc::new(SessionWorkshopProvider::new(Arc::clone(&source)));
        let requested = [
            WorkshopId::new(7),
            WorkshopId::new(8),
            WorkshopId::new(6),
            WorkshopId::new(7),
        ];

        let results = block_on(sc_workshop::WorkshopClient::new(provider).details_many(&requested))
            .expect("batch transport");

        assert_eq!(
            results.iter().map(|item| item.item_id).collect::<Vec<_>>(),
            requested
        );
        assert_eq!(
            results[0].result.as_ref().expect("first").value.summary.id,
            WorkshopId::new(7)
        );
        assert_eq!(
            results[1].result.as_ref().expect_err("refused").code,
            WorkshopErrorCode::AccessDenied
        );
        assert_eq!(
            results[2].result.as_ref().expect_err("missing").code,
            WorkshopErrorCode::NotFound
        );
        assert_eq!(
            results[3]
                .result
                .as_ref()
                .expect("duplicate")
                .value
                .summary
                .id,
            WorkshopId::new(7)
        );
        assert_eq!(
            source.detail_item_ids.lock().expect("lock").clone(),
            vec![vec![7, 8, 6, 7]],
        );
        assert!(source.state_app_ids.lock().expect("lock").is_empty());
    }

    #[test]
    fn details_many_in_app_uses_one_scoped_call() {
        let source = Arc::new(SyntheticSource::new(vec![item(8), item(7)], 0));
        let client = sc_workshop::WorkshopClient::new(Arc::new(SessionWorkshopProvider::new(
            Arc::clone(&source),
        )));
        let requested = [WorkshopId::new(7), WorkshopId::new(8)];

        let results =
            block_on(client.details_many_in_app(&requested, sc_types::AppId::new(431_960)))
                .expect("scoped batch details");

        assert_eq!(results.len(), 2);
        assert_eq!(
            source.detail_app_ids.lock().expect("lock").clone(),
            vec![Some(431_960)]
        );
        assert_eq!(
            source.detail_item_ids.lock().expect("lock").clone(),
            vec![vec![7, 8]]
        );
    }

    #[test]
    fn details_many_rejects_empty_zero_and_over_limit_before_calling_the_source() {
        let source = Arc::new(SyntheticSource::new(vec![], 0));
        let client = sc_workshop::WorkshopClient::new(Arc::new(SessionWorkshopProvider::new(
            Arc::clone(&source),
        )));
        for ids in [
            Vec::new(),
            vec![WorkshopId::new(0)],
            vec![WorkshopId::new(1); sc_workshop::MAX_DETAILS_ITEMS + 1],
        ] {
            assert!(block_on(client.details_many(&ids)).is_err());
        }
        assert!(source.detail_item_ids.lock().expect("lock").is_empty());
    }

    #[test]
    fn resolution_details_performs_only_the_published_file_details_read() {
        let source = Arc::new(SyntheticSource::new(vec![item(7)], 0));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));

        let detail = block_on(
            provider.resolution_details(WorkshopId::new(7), Some(sc_types::AppId::new(431_960))),
        )
        .expect("resolution details");

        assert_eq!(detail.value.summary.id, WorkshopId::new(7));
        assert_eq!(
            source.detail_app_ids.lock().expect("lock").clone(),
            vec![Some(431_960)]
        );
        assert!(source.state_app_ids.lock().expect("lock").is_empty());
    }

    /// A details read answers *this account's* own state, which the item's counts cannot: the subscription
    /// list supplies the subscribe row and the favourites list the favourite row, both read with the App the
    /// details read named, and each under its own `listtype`.
    #[test]
    fn details_answer_the_callers_own_subscription_and_favorite_state() {
        let mut fixture = SyntheticSource::new(vec![item(7)], 0);
        fixture.subscription_state = Some(true);
        fixture.favorite_state = Some(true);
        let source = Arc::new(fixture);
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let detail =
            block_on(provider.details_in_app(WorkshopId::new(7), sc_types::AppId::new(431_960)))
                .expect("details");
        assert_eq!(
            detail.value.interaction.subscribed,
            Field::Value {
                value: true,
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            detail.value.interaction.favorited,
            Field::Value {
                value: true,
                source: DataSource::UnifiedMessages
            }
        );
        // Both questions are App-scoped, so the App the read named is the one each of them asked about.
        assert_eq!(
            source.state_app_ids.lock().expect("lock").clone(),
            vec![431_960, 431_960]
        );

        // An unscoped read still asks about the App the item's own details name, because the subscription
        // question cannot be answered without one.
        let mut fixture = SyntheticSource::new(vec![item(7)], 0);
        fixture.subscription_state = Some(false);
        let source = Arc::new(fixture);
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let detail = block_on(provider.details(WorkshopId::new(7))).expect("details");
        assert_eq!(
            source.state_app_ids.lock().expect("lock").clone(),
            vec![431_960, 431_960]
        );
        assert_eq!(
            detail.value.interaction.subscribed,
            Field::Value {
                value: false,
                source: DataSource::UnifiedMessages
            }
        );
        // The favourites list answered about no item here, which is not an answer about this one, so the row
        // stays unknown rather than reading as "not favourited".
        assert!(matches!(
            detail.value.interaction.favorited,
            Field::Unknown { .. }
        ));
    }

    /// A state the service does not answer, or a read that fails, leaves its row unknown: the product derives
    /// the state its toggle asks for from these rows, so a guessed one would ask for the wrong thing.
    #[test]
    fn a_state_the_service_does_not_answer_stays_unknown() {
        // The service answered about a different item for both lists, so neither row has an answer for this
        // one: a state the service did not state stays unknown rather than being reported as "not there".
        let source = Arc::new(SyntheticSource::new(vec![item(7)], 0));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let detail = block_on(provider.details(WorkshopId::new(7))).expect("details");
        assert!(matches!(
            detail.value.interaction.subscribed,
            Field::Unknown { .. }
        ));
        assert!(matches!(
            detail.value.interaction.favorited,
            Field::Unknown { .. }
        ));

        // A read that fails leaves its own row alone rather than failing the item: a details read is still
        // worth answering when the account-state reads cannot be served.
        let mut fixture = SyntheticSource::new(vec![item(7)], 0);
        fixture.state_failure = Some(AccountContentProbeCause::RemoteClosed);
        let provider = SessionWorkshopProvider::new(Arc::new(fixture));
        let detail = block_on(provider.details(WorkshopId::new(7))).expect("details");
        assert!(matches!(
            detail.value.interaction.subscribed,
            Field::Unknown { .. }
        ));
        assert!(matches!(
            detail.value.interaction.favorited,
            Field::Unknown { .. }
        ));
        assert_eq!(detail.value.summary.id, WorkshopId::new(7));
    }

    #[test]
    fn a_scoped_details_read_names_the_app_and_the_unscoped_one_names_none() {
        // The service answers about an item within an App, so which App the seam asked about is the evidence:
        // the unscoped call must stay unscoped, and the scoped call must carry the App through unchanged.
        let source = Arc::new(SyntheticSource::new(vec![item(7)], 0));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        block_on(provider.details(WorkshopId::new(7))).expect("details");
        block_on(provider.details_in_app(WorkshopId::new(7), sc_types::AppId::new(431_960)))
            .expect("scoped details");
        let app_ids = source.detail_app_ids.lock().expect("lock").clone();
        assert_eq!(app_ids, vec![None, Some(431_960)]);
    }

    #[test]
    fn a_transport_failure_is_reported_as_retryable_and_a_protocol_one_is_not() {
        let transport = block_on(
            provider(SyntheticSource::failing(
                AccountContentProbeCause::RemoteClosed,
            ))
            .details(WorkshopId::new(7)),
        )
        .expect_err("transport failure");
        assert_eq!(transport.code, WorkshopErrorCode::TemporarilyUnavailable);
        assert!(transport.retry.is_automatic());

        let protocol = block_on(
            provider(SyntheticSource::failing(AccountContentProbeCause::Protocol))
                .details(WorkshopId::new(7)),
        )
        .expect_err("protocol failure");
        assert_eq!(protocol.code, WorkshopErrorCode::InvalidInput);
        assert!(!protocol.retry.is_automatic());
    }

    #[test]
    fn a_search_builds_the_page_and_the_next_window_from_the_total() {
        let source = SyntheticSource::new(vec![item(1), item(2)], 5);
        let result = block_on(provider(source).search(WorkshopQuery {
            text: Some(Utf8Text::new("synthetic")),
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                ..sc_workshop::WorkshopFilter::default()
            },
            page: PageRequest::new(0, 2).expect("page"),
            ..WorkshopQuery::default()
        }))
        .expect("search");
        assert_eq!(result.value.items.len(), 2);
        assert_eq!(
            result.value.total,
            Field::Value {
                value: 5,
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            result.value.next,
            Some(PageRequest {
                offset: 2,
                limit: 2
            })
        );
        assert_eq!(
            result.value.request,
            PageRequest {
                offset: 0,
                limit: 2
            }
        );
    }

    #[test]
    fn a_search_carries_the_tag_match_mode_and_the_tags_through_to_the_request() {
        // The request log is the evidence: "any tag" must not reach the service as "all tags".
        let source = Arc::new(SyntheticSource::new(vec![item(1)], 1));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let query = |tag_match| WorkshopQuery {
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                tags: vec![sc_workshop::WorkshopTag::new("Synthetic").expect("tag")],
                tag_match,
                ..sc_workshop::WorkshopFilter::default()
            },
            page: PageRequest::new(0, 4).expect("page"),
            ..WorkshopQuery::default()
        };
        block_on(provider.search(query(TagMatch::All))).expect("search");
        block_on(provider.search(query(TagMatch::Any))).expect("search");
        let requests = source.requests.lock().expect("lock").clone();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].required_tags, vec!["Synthetic".to_owned()]);
        assert!(requests[0].match_all_tags);
        assert!(!requests[1].match_all_tags);
        // The service numbers pages from one while the seam counts entries from zero.
        assert_eq!(requests[0].page, 1);
        assert_eq!(requests[0].num_per_page, 4);
    }

    #[test]
    fn a_page_window_that_starts_inside_a_page_is_refused() {
        // The service counts whole pages, so a window starting at entry three of a four-entry page cannot be
        // asked for; rounding it down would return different entries than the caller requested.
        let provider = provider(SyntheticSource::new(vec![item(1)], 1));
        let refused = block_on(provider.search(WorkshopQuery {
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                ..sc_workshop::WorkshopFilter::default()
            },
            page: PageRequest::new(3, 4).expect("page"),
            ..WorkshopQuery::default()
        }))
        .expect_err("must refuse a partial window");
        assert_eq!(refused.code, WorkshopErrorCode::InvalidInput);
    }

    #[test]
    fn an_entry_the_service_refused_is_dropped_and_pagination_still_advances() {
        // One entry answered with a non-success result, two answered normally: the page holds the two, the
        // report says a field was unavailable, and the next window still starts after all three entries.
        let mut refused = item(2);
        refused.result = 9;
        let provider = provider(SyntheticSource::new(vec![item(1), refused, item(3)], 5));
        let result = block_on(provider.search(WorkshopQuery {
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                ..sc_workshop::WorkshopFilter::default()
            },
            page: PageRequest::new(0, 4).expect("page"),
            ..WorkshopQuery::default()
        }))
        .expect("search");
        assert_eq!(result.value.items.len(), 2);
        assert_eq!(result.value.items[0].id, WorkshopId::new(1));
        assert_eq!(result.value.items[1].id, WorkshopId::new(3));
        assert_eq!(
            result.value.next,
            Some(PageRequest {
                offset: 3,
                limit: 4
            }),
            "the next window follows the service's own count, not the filtered page"
        );
        assert_eq!(result.report.degraded.len(), 1);
    }

    #[test]
    fn a_page_with_no_items_offers_no_next_window() {
        let provider = provider(SyntheticSource::new(Vec::new(), 0));
        let result = block_on(provider.search(WorkshopQuery {
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                ..sc_workshop::WorkshopFilter::default()
            },
            page: PageRequest::new(0, 4).expect("page"),
            ..WorkshopQuery::default()
        }))
        .expect("search");
        assert!(result.value.items.is_empty());
        assert_eq!(result.value.next, None);
        assert_eq!(
            result.value.total,
            Field::Value {
                value: 0,
                source: DataSource::UnifiedMessages
            }
        );
        assert!(result.report.degraded.is_empty());
    }

    #[test]
    fn a_search_refuses_a_filter_or_sort_this_build_cannot_express() {
        let source = SyntheticSource::new(vec![item(1)], 1);
        // No App, a content-type filter and a visibility filter are all refused rather than dropped.
        let no_app =
            block_on(provider(source).search(WorkshopQuery::default())).expect_err("needs an app");
        assert_eq!(no_app.code, WorkshopErrorCode::InvalidInput);

        let source = SyntheticSource::new(vec![item(1)], 1);
        let filtered = block_on(provider(source).search(WorkshopQuery {
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                content_types: vec![sc_workshop::WorkshopContentType::Video],
                ..sc_workshop::WorkshopFilter::default()
            },
            ..WorkshopQuery::default()
        }))
        .expect_err("cannot express a content type");
        assert_eq!(filtered.code, WorkshopErrorCode::Unsupported);

        let source = SyntheticSource::new(vec![item(1)], 1);
        let sort = block_on(provider(source).search(WorkshopQuery {
            sort: WorkshopSort::MostFavorited,
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                ..sc_workshop::WorkshopFilter::default()
            },
            ..WorkshopQuery::default()
        }))
        .expect_err("no favourites ranking");
        assert_eq!(sort.code, WorkshopErrorCode::Unsupported);
    }

    #[test]
    fn the_completed_sorts_map_to_their_generated_ranking_members() {
        // The three members the family completes, and the members that were already there, are all judged
        // here so a mapping that drifted would be caught without a live call. The generated members are
        // `i32`, so each is narrowed the same way `query_type_for` narrows it.
        assert_eq!(
            query_type_for(WorkshopSort::TotalVotes, false),
            Some(u32::try_from(QUERY_TYPE_RANKED_BY_VOTES_UP).expect("fits"))
        );
        assert_eq!(
            query_type_for(WorkshopSort::FriendsFavorited, false),
            Some(
                u32::try_from(QUERY_TYPE_FAVORITED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE)
                    .expect("fits")
            )
        );
        assert_eq!(
            query_type_for(WorkshopSort::FriendsCreated, false),
            Some(
                u32::try_from(QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE)
                    .expect("fits")
            )
        );
        assert_eq!(query_type_for(WorkshopSort::TotalVotes, false), Some(11));
        assert_eq!(
            query_type_for(WorkshopSort::FriendsFavorited, false),
            Some(4)
        );
        assert_eq!(query_type_for(WorkshopSort::FriendsCreated, false), Some(5));
        // A text search stays its own ranking, a browse uses the default vote ranking, and the one sort no
        // member names is still refused rather than approximated.
        assert_eq!(
            query_type_for(WorkshopSort::Relevance, true),
            Some(u32::try_from(QUERY_TYPE_RANKED_BY_TEXT_SEARCH).expect("fits"))
        );
        assert_eq!(
            query_type_for(WorkshopSort::Relevance, false),
            Some(u32::try_from(sc_protocol::QUERY_TYPE_RANKED_BY_VOTE).expect("fits"))
        );
        assert_eq!(query_type_for(WorkshopSort::MostPopular, false), Some(3));
        assert_eq!(query_type_for(WorkshopSort::MostFavorited, false), None);
    }

    #[test]
    fn a_search_carries_a_completed_sort_through_to_the_request() {
        let source = Arc::new(SyntheticSource::new(vec![item(1)], 1));
        block_on(
            SessionWorkshopProvider::new(Arc::clone(&source)).search(WorkshopQuery {
                sort: WorkshopSort::FriendsCreated,
                filter: sc_workshop::WorkshopFilter {
                    app_id: Some(sc_types::AppId::new(431_960)),
                    ..sc_workshop::WorkshopFilter::default()
                },
                ..WorkshopQuery::default()
            }),
        )
        .expect("friends-created search");
        let requests = source.requests.lock().expect("lock").clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].query_type,
            QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE
        );
    }

    #[test]
    fn details_project_a_collections_children_in_sortorder() {
        let mut collection = item(7);
        collection.children = vec![
            sc_protocol::ProtoPublishedFileChild {
                published_file_id: 30,
                sort_order: 2,
            },
            sc_protocol::ProtoPublishedFileChild {
                published_file_id: 10,
                sort_order: 0,
            },
            sc_protocol::ProtoPublishedFileChild {
                published_file_id: 20,
                sort_order: 1,
            },
        ];
        let details = block_on(
            provider(SyntheticSource::new(vec![collection], 1)).details(WorkshopId::new(7)),
        )
        .expect("details");
        match &details.value.children {
            Field::Value { value, .. } => assert_eq!(
                value.iter().map(|child| child.get()).collect::<Vec<_>>(),
                vec![10, 20, 30],
                "the response's sortorder decides the order, not the wire order"
            ),
            other => panic!("expected stated children, got {other:?}"),
        }
    }

    #[test]
    fn a_comment_write_addresses_the_items_thread_and_reports_the_created_comment() {
        let source = Arc::new(SyntheticSource::new(vec![item(7)], 1));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let written = block_on(provider.post_comment(CommentPost {
            item_id: WorkshopId::new(7),
            owner_id: AccountId::new(76_561_197_999_999_999),
            body: Utf8Text::new("A synthetic comment"),
        }))
        .expect("post comment");
        assert_eq!(written.value, CommentId::new(1_513_497_429));
        assert_eq!(written.report.source, DataSource::UnifiedMessages);

        // The request is the evidence for the address: the item's owner as the request named it, the public
        // thread kind, the platform's second key, and the body.
        let requests = source.comment_posts.lock().expect("lock").clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].steam_id, 76_561_197_999_999_999);
        assert_eq!(
            requests[0].comment_thread_type,
            COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC
        );
        assert_eq!(requests[0].feature_id, 7);
        assert_eq!(
            requests[0].feature_id2,
            COMMENT_THREAD_FEATURE2_PUBLISHED_FILE
        );
        assert_eq!(requests[0].text, "A synthetic comment");
        assert_eq!(requests[0].parent_comment_id, None);
    }

    #[test]
    fn the_seam_client_accepts_a_comment_write_and_reports_a_transport_failure() {
        let source = SyntheticSource::new(vec![item(7)], 1);
        let client = sc_workshop::WorkshopClient::new(Arc::new(provider(source)));
        let written = block_on(client.post_comment(CommentPost {
            item_id: WorkshopId::new(7),
            owner_id: AccountId::new(76_561_197_999_999_999),
            body: Utf8Text::new("A synthetic comment"),
        }))
        .expect("client post comment");
        assert_eq!(written.value, CommentId::new(1_513_497_429));

        let failing = sc_workshop::WorkshopClient::new(Arc::new(provider(
            SyntheticSource::failing(AccountContentProbeCause::TransportIo),
        )));
        let refused = block_on(failing.post_comment(CommentPost {
            item_id: WorkshopId::new(7),
            owner_id: AccountId::new(76_561_197_999_999_999),
            body: Utf8Text::new("A synthetic comment"),
        }))
        .expect_err("transport failure");
        assert_eq!(refused.code, WorkshopErrorCode::TemporarilyUnavailable);
    }

    #[test]
    fn the_seam_client_accepts_the_providers_details_and_search() {
        // The client applies the seam's own contract validation - field sources, degradation uniqueness, page
        // windows - so driving the provider through it is what proves the mapping satisfies the seam rather
        // than only looking right.
        let source = SyntheticSource::new(vec![item(7)], 1);
        let client = sc_workshop::WorkshopClient::new(Arc::new(provider(source)));
        let details = block_on(client.details(WorkshopId::new(7))).expect("client details");
        assert_eq!(details.value.summary.id, WorkshopId::new(7));
        assert_eq!(details.report.source, DataSource::UnifiedMessages);

        let source = SyntheticSource::new(vec![item(1), item(2)], 5);
        let client = sc_workshop::WorkshopClient::new(Arc::new(provider(source)));
        let page = block_on(client.search(WorkshopQuery {
            text: Some(Utf8Text::new("synthetic")),
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(431_960)),
                ..sc_workshop::WorkshopFilter::default()
            },
            page: PageRequest::new(0, 2).expect("page"),
            ..WorkshopQuery::default()
        }))
        .expect("client search");
        assert_eq!(page.value.items.len(), 2);
        assert_eq!(
            page.value.next,
            Some(PageRequest {
                offset: 2,
                limit: 2
            })
        );

        // The author read is advertised now, so the client reaches the provider instead of refusing the
        // capability. The seam client checks that every returned item names the queried author, and the
        // synthetic item's creator is that account.
        let source = Arc::new(SyntheticSource::new(vec![item(1), item(2)], 5));
        let client = sc_workshop::WorkshopClient::new(Arc::new(SessionWorkshopProvider::new(
            Arc::clone(&source),
        )));
        let author_page = block_on(client.author_items(sc_workshop::AuthorQuery {
            author_id: AccountId::new(76_561_197_999_999_999),
            sort: WorkshopSort::Relevance,
            filter: sc_workshop::WorkshopFilter::default(),
            page: PageRequest::new(0, 10).expect("page"),
        }))
        .expect("client author items");
        assert_eq!(author_page.value.items.len(), 2);
        assert_eq!(author_page.report.source, DataSource::UnifiedMessages);
        assert_eq!(
            source.user_file_requests.lock().expect("lock")[0].steam_id,
            76_561_197_999_999_999
        );
    }

    #[test]
    fn the_seam_client_accepts_both_interaction_changes() {
        // The client validates that the confirmed state matches the request and that the selected source
        // advertises the capability, so both mutations driven through it are checked against the seam. This
        // assertion was deliberately flipped: the favourite half previously expected `Unsupported`.
        let source = Arc::new(SyntheticSource::new(vec![item(7)], 1));
        let client = sc_workshop::WorkshopClient::new(Arc::new(SessionWorkshopProvider::new(
            Arc::clone(&source),
        )));
        let account = AccountId::new(1);
        let authorization = Authorization {
            account_id: account,
        };
        let subscribed = block_on(client.set_subscribed(InteractionRequest {
            item_id: WorkshopId::new(1_513_497_429),
            authorization,
            enabled: true,
        }))
        .expect("subscribe");
        assert_eq!(
            subscribed.value,
            InteractionResult {
                item_id: WorkshopId::new(1_513_497_429),
                account_id: account,
                enabled: true,
            }
        );
        assert_eq!(subscribed.report.source, DataSource::UnifiedMessages);

        // The favourite goes through the app-relationship mutation and confirms exactly the requested state.
        let favorite = block_on(client.set_favorited(InteractionRequest {
            item_id: WorkshopId::new(1_513_497_429),
            authorization,
            enabled: true,
        }))
        .expect("favorite");
        assert_eq!(
            favorite.value,
            InteractionResult {
                item_id: WorkshopId::new(1_513_497_429),
                account_id: account,
                enabled: true,
            }
        );
        assert_eq!(favorite.report.source, DataSource::UnifiedMessages);
        assert_eq!(
            source.favorites.lock().expect("lock").clone(),
            vec![(1_513_497_429, true)]
        );
    }

    #[test]
    fn personal_ordering_reaches_source_and_unproven_relationships_are_refused() {
        use sc_protocol::ProtoPublishedFileUserFilesSort as Sort;
        let source = Arc::new(SyntheticSource::new(vec![item(1)], 5));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let account = AccountId::new(11);
        let authorization = Authorization {
            account_id: account,
        };
        for list in [PersonalList::Subscribed, PersonalList::Favorited] {
            for (sort, expected) in [
                (WorkshopSort::Relevance, None),
                (WorkshopSort::TitleAscending, Some(Sort::TitleAscending)),
                (WorkshopSort::LastUpdated, Some(Sort::LastUpdatedDescending)),
                (WorkshopSort::MostRecent, Some(Sort::CreationDateDescending)),
                (
                    WorkshopSort::RelationshipDateDescending,
                    Some(Sort::RelationshipDateDescending),
                ),
            ] {
                let before = source.user_file_requests.lock().expect("lock").len();
                let result = block_on(provider.personal_items(
                    authorization,
                    PersonalQuery {
                        account_id: account,
                        list,
                        sort,
                        filter: sc_workshop::WorkshopFilter {
                            app_id: Some(sc_types::AppId::new(431960)),
                            ..Default::default()
                        },
                        page: PageRequest::new(8, 8).expect("page"),
                    },
                ));
                if list == PersonalList::Favorited
                    && sort == WorkshopSort::RelationshipDateDescending
                {
                    assert_eq!(
                        result.expect_err("unproven favorite date").code,
                        WorkshopErrorCode::Unsupported
                    );
                    assert_eq!(
                        source.user_file_requests.lock().expect("lock").len(),
                        before
                    );
                } else {
                    result.expect("page");
                    let records = source.user_file_requests.lock().expect("lock");
                    let request = records.last().expect("record");
                    assert_eq!(request.sort, expected);
                    assert_eq!(
                        (request.app_id, request.page, request.num_per_page),
                        (431960, 2, 8)
                    );
                }
            }
        }
        assert!(personal_sort_for(
            WorkshopSort::RelationshipDateDescending,
            PersonalList::Published
        )
        .is_err());
        assert!(personal_sort_for(WorkshopSort::MostPopular, PersonalList::Subscribed).is_err());
    }

    #[test]
    fn the_completed_reads_and_mutation_reach_their_source() {
        // This test replaces `every_unimplemented_operation_reports_unsupported`: there is no longer an
        // unimplemented operation to report, so each of the three arms is driven and its source call checked.
        let source = Arc::new(SyntheticSource::new(vec![item(1), item(2)], 5));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let account = AccountId::new(76_561_197_999_999_999);
        let authorization = Authorization {
            account_id: account,
        };

        // The author read is addressed by the queried account and the creator selector, and it maps the
        // service's page through the same pagination and source report as `search`.
        let author = block_on(provider.author_items(AuthorQuery {
            author_id: account,
            sort: WorkshopSort::MostRecent,
            filter: sc_workshop::WorkshopFilter {
                app_id: Some(sc_types::AppId::new(900_001)),
                ..sc_workshop::WorkshopFilter::default()
            },
            page: PageRequest::new(0, 2).expect("page"),
        }))
        .expect("author items");
        assert_eq!(author.value.items.len(), 2);
        assert_eq!(
            author.value.total,
            Field::Value {
                value: 5,
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            author.value.next,
            Some(PageRequest {
                offset: 2,
                limit: 2
            })
        );
        assert_eq!(author.report.source, DataSource::UnifiedMessages);

        // Each personal list passes its own selector through, and every read targets the signed-in account.
        for (list, selector) in [
            (
                sc_workshop::PersonalList::Published,
                PublishedFileUserFilesType::Published,
            ),
            (
                sc_workshop::PersonalList::Subscribed,
                PublishedFileUserFilesType::Subscribed,
            ),
            (
                sc_workshop::PersonalList::Favorited,
                PublishedFileUserFilesType::Favorited,
            ),
        ] {
            let page = block_on(provider.personal_items(
                authorization,
                sc_workshop::PersonalQuery {
                    account_id: account,
                    list,
                    sort: WorkshopSort::Relevance,
                    filter: sc_workshop::WorkshopFilter::default(),
                    page: PageRequest::new(0, 2).expect("page"),
                },
            ))
            .expect("personal items");
            assert_eq!(page.value.items.len(), 2);
            assert_eq!(
                source
                    .user_file_requests
                    .lock()
                    .expect("lock")
                    .last()
                    .expect("recorded")
                    .selector,
                selector
            );
        }

        let records = source.user_file_requests.lock().expect("lock").clone();
        assert_eq!(records.len(), 4);
        for record in &records {
            assert_eq!(record.steam_id, 76_561_197_999_999_999);
            // The service numbers pages from one while the seam counts entries from zero.
            assert_eq!(record.page, 1);
            assert_eq!(record.num_per_page, 2);
        }
        assert_eq!(records[0].selector, PublishedFileUserFilesType::Published);
        assert_eq!(records[0].app_id, 900_001);
        assert_eq!(
            records[1].app_id, 0,
            "a personal read that names no App uses the service's own scope"
        );

        // The favourite mutation reaches the source and reports the state that was requested.
        let favorited = block_on(provider.set_favorited(InteractionRequest {
            item_id: WorkshopId::new(1),
            authorization,
            enabled: true,
        }))
        .expect("favorite");
        assert_eq!(
            favorited.value,
            InteractionResult {
                item_id: WorkshopId::new(1),
                account_id: account,
                enabled: true,
            }
        );
        assert_eq!(
            source.favorites.lock().expect("lock").clone(),
            vec![(1, true)]
        );
    }

    #[test]
    fn a_personal_read_for_a_zero_account_is_refused_as_input() {
        // A zero identity is nobody, never an account, so the provider refuses it before the source is
        // consulted; the session source refuses it the same way, with the same taxonomy.
        let source = Arc::new(SyntheticSource::new(vec![item(1)], 1));
        let provider = SessionWorkshopProvider::new(Arc::clone(&source));
        let zero = Authorization {
            account_id: AccountId::new(0),
        };
        let refused = block_on(provider.personal_items(
            zero,
            sc_workshop::PersonalQuery {
                account_id: AccountId::new(0),
                list: sc_workshop::PersonalList::Subscribed,
                sort: WorkshopSort::Relevance,
                filter: sc_workshop::WorkshopFilter::default(),
                page: PageRequest::new(0, 10).expect("page"),
            },
        ))
        .expect_err("zero account");
        assert_eq!(refused.code, WorkshopErrorCode::InvalidInput);
        assert!(!refused.retry.is_automatic());
        assert!(source.user_file_requests.lock().expect("lock").is_empty());
    }

    #[test]
    fn a_service_refusal_keeps_the_result_the_service_sent() {
        // A personal read Steam answers with a non-OK result reaches the host as `access_denied` with one
        // sentence; the code is what says which refusal it was, and it must survive the mapping.
        let refused = workshop_error(AccountContentProbeError {
            stage: crate::AccountContentProbeStage::PublishedFileDetails,
            cause: AccountContentProbeCause::RemoteResult,
            result: Some(15),
            product_info_pages_received: None,
            product_info_response_pending: None,
            product_info_diagnostics: None,
        });
        assert_eq!(refused.code, WorkshopErrorCode::AccessDenied);
        assert_eq!(refused.service_result, Some(15));
        assert!(
            refused.to_string().ends_with("(service result 15)"),
            "the device reads this sentence: {refused}"
        );

        // A refusal this process raised before the wire has no service code to report.
        let local = workshop_error(AccountContentProbeError {
            stage: crate::AccountContentProbeStage::PublishedFileDetails,
            cause: AccountContentProbeCause::LocalBoundsRejected,
            result: None,
            product_info_pages_received: None,
            product_info_response_pending: None,
            product_info_diagnostics: None,
        });
        assert_eq!(local.service_result, None);
        assert_eq!(
            local.to_string(),
            "invalid_input: the paging window is outside the bounds this release accepts"
        );
    }

    #[test]
    fn a_personal_read_for_another_account_is_refused() {
        // The seam client refuses this pair; the provider repeats the check because it can be called directly.
        let provider = provider(SyntheticSource::new(vec![item(1)], 1));
        let refused = block_on(provider.personal_items(
            Authorization {
                account_id: AccountId::new(7),
            },
            sc_workshop::PersonalQuery {
                account_id: AccountId::new(8),
                list: sc_workshop::PersonalList::Favorited,
                sort: WorkshopSort::Relevance,
                filter: sc_workshop::WorkshopFilter::default(),
                page: PageRequest::new(0, 10).expect("page"),
            },
        ))
        .expect_err("another account");
        assert_eq!(refused.code, WorkshopErrorCode::AccessDenied);
    }

    #[test]
    fn an_author_page_window_that_starts_inside_a_page_is_refused() {
        // The user-files reads share the search arm's page-boundary rule, so a window that cannot be asked
        // for is refused rather than rounded down.
        let provider = provider(SyntheticSource::new(vec![item(1)], 1));
        let refused = block_on(provider.author_items(AuthorQuery {
            author_id: AccountId::new(76_561_197_999_999_999),
            sort: WorkshopSort::Relevance,
            filter: sc_workshop::WorkshopFilter::default(),
            page: PageRequest::new(3, 4).expect("page"),
        }))
        .expect_err("partial window");
        assert_eq!(refused.code, WorkshopErrorCode::InvalidInput);
    }
}
