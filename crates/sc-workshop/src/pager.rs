//! Bounded, sequential Workshop pagination over the validated client boundary.
//!
//! The module is intentionally runtime-agnostic. It only uses Rust futures and awaits one page
//! at a time, so an application can drive it with its own executor or task system. The client
//! methods used by [`WorkshopPaginationCollector`] remain the authority for provider, source,
//! authorization, field, and page validation.

use crate::model::validate_page;
use crate::{
    AuthorQuery, Authorization, CommentId, CommentQuery, Field, PageRequest, PersonalQuery,
    SourceReport, Sourced, WorkshopClient, WorkshopComment, WorkshopError, WorkshopErrorCode,
    WorkshopPage, WorkshopQuery, WorkshopResult, WorkshopSummary,
};
use sc_types::WorkshopId;
use std::future::Future;
use std::hash::Hash;

/// Bounds applied to one pagination operation.
///
/// Both values are counts, not byte sizes. A zero bound is rejected because a pagination
/// operation cannot make progress under it. The fields are public for configuration ergonomics;
/// callers should still use [`WorkshopPaginationLimits::validate`] when constructing values with a
/// struct literal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkshopPaginationLimits {
    /// Maximum number of pages that may be fetched.
    pub max_pages: u64,
    /// Maximum number of unique items that may be collected.
    pub max_items: u64,
}

impl WorkshopPaginationLimits {
    /// Creates non-zero pagination bounds.
    pub fn new(max_pages: u64, max_items: u64) -> WorkshopResult<Self> {
        let limits = Self {
            max_pages,
            max_items,
        };
        limits.validate()?;
        Ok(limits)
    }

    /// Validates bounds before any provider call is made.
    pub fn validate(self) -> WorkshopResult<()> {
        if self.max_pages == 0 {
            return Err(WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "maximum Workshop page count must be non-zero",
                crate::RetryAdvice::Never,
            ));
        }
        if self.max_items == 0 {
            return Err(WorkshopError::new(
                WorkshopErrorCode::InvalidInput,
                "maximum Workshop item count must be non-zero",
                crate::RetryAdvice::Never,
            ));
        }
        Ok(())
    }
}

/// Flattened results from a bounded pagination operation.
///
/// `reports` and `totals` are aligned with the pages that were fetched. Reports are moved from
/// the page results without merging or rewriting them, preserving every selected source and
/// degradation claim. Each total also retains its [`Field`] provenance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopCollection<T> {
    /// Items in provider order, with no duplicate identities.
    pub items: Vec<T>,
    /// Source and degradation report for each fetched page.
    pub reports: Vec<SourceReport>,
    /// Total field returned by each fetched page, including its source state.
    pub totals: Vec<Field<u64>>,
    /// Number of fetched pages represented by `reports` and `totals`.
    pub page_count: u64,
}

/// Stable identity used by the default collector to reject duplicate entries.
pub trait WorkshopItem {
    /// Identity type used for duplicate detection.
    type Id: Eq + Hash;

    /// Returns the stable identity of this entry.
    fn id(&self) -> Self::Id;
}

impl WorkshopItem for WorkshopSummary {
    type Id = WorkshopId;

    fn id(&self) -> Self::Id {
        self.id
    }
}

impl WorkshopItem for WorkshopComment {
    type Id = CommentId;

    fn id(&self) -> Self::Id {
        self.id
    }
}

/// Collects sequential pages while using an explicit identity function for duplicate detection.
///
/// The fetch function is called only after the requested page count and input bounds have been
/// checked. It should normally call a [`WorkshopClient`] operation; doing so preserves that
/// operation's full validation contract. This function additionally applies the model page
/// contract before accepting each result.
pub async fn collect_pages_by<T, K, Fetch, Fut, Identity>(
    first_page: PageRequest,
    limits: WorkshopPaginationLimits,
    mut fetch: Fetch,
    identity: Identity,
) -> WorkshopResult<WorkshopCollection<T>>
where
    K: Eq + Hash,
    Fetch: FnMut(PageRequest) -> Fut,
    Fut: Future<Output = WorkshopResult<Sourced<WorkshopPage<T>>>>,
    Identity: Fn(&T) -> K,
{
    limits.validate()?;
    first_page.end()?;

    let mut request = first_page;
    let mut page_count = 0_u64;
    let mut item_count = 0_u64;
    let mut seen = std::collections::HashSet::<K>::new();
    let mut items = Vec::new();
    let mut reports = Vec::new();
    let mut totals = Vec::new();

    loop {
        let next_page_count = page_count.checked_add(1).ok_or_else(|| {
            limit_exceeded("Workshop pagination page count overflows 64-bit bounds")
        })?;
        if next_page_count > limits.max_pages {
            return Err(limit_exceeded("Workshop pagination page limit exceeded"));
        }

        let sourced = fetch(request).await?;
        let source = sourced.report.source;
        validate_returned_page(&sourced.value, request, source)?;

        let page_item_count = u64::try_from(sourced.value.items.len()).map_err(|_| {
            provider_contract(
                "provider page item count cannot be represented in 64-bit bounds",
                source,
            )
        })?;
        let next_item_count = item_count.checked_add(page_item_count).ok_or_else(|| {
            limit_exceeded("Workshop pagination item count overflows 64-bit bounds")
        })?;
        if next_item_count > limits.max_items {
            return Err(limit_exceeded("Workshop pagination item limit exceeded"));
        }

        for item in &sourced.value.items {
            if !seen.insert(identity(item)) {
                return Err(provider_contract(
                    "provider returned a duplicate Workshop item identity",
                    source,
                ));
            }
        }

        let next_request = sourced.value.next;
        if next_request.is_some()
            && (next_page_count == limits.max_pages || next_item_count == limits.max_items)
        {
            return Err(limit_exceeded(
                "Workshop pagination result exceeds configured bounds",
            ));
        }

        let Sourced {
            value: page,
            report,
        } = sourced;
        items.extend(page.items);
        reports.push(report);
        totals.push(page.total);
        page_count = next_page_count;
        item_count = next_item_count;

        match next_request {
            Some(next) => request = next,
            None => {
                return Ok(WorkshopCollection {
                    items,
                    reports,
                    totals,
                    page_count,
                });
            }
        }
    }
}

/// Collects pages using the identity supplied by [`WorkshopItem`].
pub async fn collect_pages<T, Fetch, Fut>(
    first_page: PageRequest,
    limits: WorkshopPaginationLimits,
    fetch: Fetch,
) -> WorkshopResult<WorkshopCollection<T>>
where
    T: WorkshopItem,
    Fetch: FnMut(PageRequest) -> Fut,
    Fut: Future<Output = WorkshopResult<Sourced<WorkshopPage<T>>>>,
{
    collect_pages_by(first_page, limits, fetch, |item: &T| item.id()).await
}

/// Runtime-agnostic bounded collector over a validated [`WorkshopClient`].
#[derive(Clone)]
pub struct WorkshopPaginationCollector {
    client: WorkshopClient,
    limits: WorkshopPaginationLimits,
}

impl WorkshopPaginationCollector {
    /// Creates a collector after validating its hard bounds.
    pub fn new(client: WorkshopClient, limits: WorkshopPaginationLimits) -> WorkshopResult<Self> {
        limits.validate()?;
        Ok(Self { client, limits })
    }

    /// Returns the immutable bounds used by this collector.
    pub const fn limits(&self) -> WorkshopPaginationLimits {
        self.limits
    }

    /// Collects a validated search query and all of its checked continuation pages.
    pub async fn search(
        &self,
        query: WorkshopQuery,
    ) -> WorkshopResult<WorkshopCollection<WorkshopSummary>> {
        let client = &self.client;
        let limits = self.limits;
        collect_pages(query.page, limits, move |page| {
            let mut next_query = query.clone();
            next_query.page = page;
            client.search(next_query)
        })
        .await
    }

    /// Collects validated author-content pages and all of their checked continuations.
    pub async fn author_items(
        &self,
        query: AuthorQuery,
    ) -> WorkshopResult<WorkshopCollection<WorkshopSummary>> {
        let client = &self.client;
        let limits = self.limits;
        collect_pages(query.page, limits, move |page| {
            let mut next_query = query.clone();
            next_query.page = page;
            client.author_items(next_query)
        })
        .await
    }

    /// Collects validated personal-content pages and all of their checked continuations.
    pub async fn personal_items(
        &self,
        authorization: Authorization,
        query: PersonalQuery,
    ) -> WorkshopResult<WorkshopCollection<WorkshopSummary>> {
        let client = &self.client;
        let limits = self.limits;
        collect_pages(query.page, limits, move |page| {
            let mut next_query = query.clone();
            next_query.page = page;
            client.personal_items(authorization, next_query)
        })
        .await
    }

    /// Collects validated comment pages and all of their checked continuations.
    pub async fn comments(
        &self,
        query: CommentQuery,
    ) -> WorkshopResult<WorkshopCollection<WorkshopComment>> {
        let client = &self.client;
        let limits = self.limits;
        collect_pages(query.page, limits, move |page| {
            let mut next_query = query;
            next_query.page = page;
            client.comments(next_query)
        })
        .await
    }
}

fn validate_returned_page<T>(
    page: &WorkshopPage<T>,
    expected_request: PageRequest,
    source: crate::DataSource,
) -> WorkshopResult<()> {
    validate_page(page, expected_request).map_err(|error| provider_contract(error.summary, source))
}

fn limit_exceeded(summary: &'static str) -> WorkshopError {
    WorkshopError::new(
        WorkshopErrorCode::LimitExceeded,
        summary,
        crate::RetryAdvice::Never,
    )
}

fn provider_contract(summary: &'static str, source: crate::DataSource) -> WorkshopError {
    WorkshopError::new(
        WorkshopErrorCode::ProviderContractViolation,
        summary,
        crate::RetryAdvice::Never,
    )
    .with_source(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BoxFuture;
    use crate::{
        AccountId, CapabilityDescriptor, CapabilityReport, DataSource, Degradation,
        DegradationReason, RetryAdvice, SourceCapabilities, WorkshopCapability,
        WorkshopContentType,
    };
    use sc_types::{AppId, Utf8Text};
    use std::sync::Arc;
    use std::task::{Context, Poll, Waker};

    const SOURCE: DataSource = DataSource::Synthetic;

    #[test]
    fn limits_require_non_zero_bounds() {
        assert_eq!(
            WorkshopPaginationLimits::new(0, 1).unwrap_err().code,
            WorkshopErrorCode::InvalidInput
        );
        assert_eq!(
            WorkshopPaginationLimits::new(1, 0).unwrap_err().code,
            WorkshopErrorCode::InvalidInput
        );
    }

    #[test]
    fn collector_flattens_pages_and_preserves_reports() {
        block_on(async {
            let first = PageRequest::new(0, 2).unwrap();
            let second = PageRequest::new(2, 2).unwrap();
            let limits = WorkshopPaginationLimits::new(2, 4).unwrap();
            let result = collect_pages(first, limits, move |request| async move {
                let (items, next, report_source) = if request == first {
                    (vec![summary(1), summary(2)], Some(second), SOURCE)
                } else {
                    (vec![summary(3)], None, DataSource::Community)
                };
                Ok(Sourced {
                    value: WorkshopPage {
                        items,
                        request,
                        next,
                        total: Field::Unknown {
                            source: report_source,
                        },
                    },
                    report: SourceReport {
                        source: report_source,
                        degraded: if report_source == SOURCE {
                            vec![Degradation {
                                source: SOURCE,
                                reason: DegradationReason::FieldUnavailable,
                            }]
                        } else {
                            vec![Degradation {
                                source: DataSource::Community,
                                reason: DegradationReason::RateLimited,
                            }]
                        },
                    },
                })
            })
            .await
            .unwrap();

            assert_eq!(
                result
                    .items
                    .iter()
                    .map(|item| item.id.get())
                    .collect::<Vec<_>>(),
                vec![1, 2, 3]
            );
            assert_eq!(result.page_count, 2);
            assert_eq!(result.reports.len(), 2);
            assert_eq!(result.reports[0].source, SOURCE);
            assert_eq!(result.reports[1].source, DataSource::Community);
            assert_eq!(
                result.reports[0].degraded[0].reason,
                DegradationReason::FieldUnavailable
            );
            assert_eq!(result.totals.len(), 2);
            assert!(matches!(
                result.totals[1],
                Field::Unknown {
                    source: DataSource::Community
                }
            ));
        });
    }

    #[test]
    fn collector_rejects_duplicate_identities() {
        block_on(async {
            let request = PageRequest::new(0, 2).unwrap();
            let result =
                collect_pages(
                    request,
                    WorkshopPaginationLimits::new(1, 2).unwrap(),
                    move |_| async move {
                        Ok(sourced_page(request, vec![summary(7), summary(7)], None))
                    },
                )
                .await;

            let error = result.unwrap_err();
            assert_eq!(error.code, WorkshopErrorCode::ProviderContractViolation);
            assert_eq!(error.context.source, Some(SOURCE));
        });
    }

    #[test]
    fn collector_rejects_non_advancing_and_overlapping_next_pages() {
        block_on(async {
            let request = PageRequest::new(0, 2).unwrap();
            for next in [
                Some(PageRequest::new(0, 2).unwrap()),
                Some(PageRequest::new(1, 2).unwrap()),
            ] {
                let result = collect_pages(
                    request,
                    WorkshopPaginationLimits::new(2, 4).unwrap(),
                    move |_| async move {
                        Ok(sourced_page(request, vec![summary(1), summary(2)], next))
                    },
                )
                .await;
                assert_eq!(
                    result.unwrap_err().code,
                    WorkshopErrorCode::ProviderContractViolation
                );
            }
        });
    }

    #[test]
    fn collector_returns_limit_exceeded_before_fetching_past_bounds() {
        block_on(async {
            let request = PageRequest::new(0, 1).unwrap();
            let calls = Arc::new(std::sync::Mutex::new(0_u64));
            let observed_calls = Arc::clone(&calls);
            let result = collect_pages(
                request,
                WorkshopPaginationLimits::new(1, 1).unwrap(),
                move |request| {
                    *observed_calls.lock().unwrap() += 1;
                    async move {
                        Ok(sourced_page(
                            request,
                            vec![summary(1)],
                            Some(PageRequest::new(1, 1).unwrap()),
                        ))
                    }
                },
            )
            .await;

            assert_eq!(result.unwrap_err().code, WorkshopErrorCode::LimitExceeded);
            assert_eq!(*calls.lock().unwrap(), 1);
        });
    }

    #[test]
    fn collector_rejects_a_page_that_exceeds_the_item_bound() {
        block_on(async {
            let request = PageRequest::new(0, 2).unwrap();
            let result =
                collect_pages(
                    request,
                    WorkshopPaginationLimits::new(1, 1).unwrap(),
                    move |_| async move {
                        Ok(sourced_page(request, vec![summary(1), summary(2)], None))
                    },
                )
                .await;

            assert_eq!(result.unwrap_err().code, WorkshopErrorCode::LimitExceeded);
        });
    }

    #[test]
    fn collector_preserves_rate_limited_provider_error() {
        block_on(async {
            let request = PageRequest::new(0, 1).unwrap();
            let result =
                collect_pages::<WorkshopSummary, _, _>(
                    request,
                    WorkshopPaginationLimits::new(1, 1).unwrap(),
                    move |_| async move {
                        Err(WorkshopError::rate_limited(1_250, DataSource::Community))
                    },
                )
                .await;

            let error = result.unwrap_err();
            assert_eq!(error.code, WorkshopErrorCode::RateLimited);
            assert_eq!(
                error.retry,
                RetryAdvice::AfterRateLimit {
                    retry_after_ms: 1_250
                }
            );
            assert_eq!(error.context.source, Some(DataSource::Community));
        });
    }

    #[test]
    fn client_collector_uses_validated_search_pages() {
        block_on(async {
            let client = WorkshopClient::new(Arc::new(SyntheticProvider));
            let collector = WorkshopPaginationCollector::new(
                client,
                WorkshopPaginationLimits::new(2, 2).unwrap(),
            )
            .unwrap();
            let result = collector.search(WorkshopQuery::default()).await.unwrap();

            assert_eq!(result.page_count, 1);
            assert_eq!(result.items.len(), 1);
            assert_eq!(result.reports[0].source, SOURCE);
        });
    }

    struct SyntheticProvider;

    impl crate::WorkshopProvider for SyntheticProvider {
        fn capabilities(&self) -> CapabilityReport {
            CapabilityReport {
                sources: vec![SourceCapabilities {
                    source: SOURCE,
                    capabilities: vec![CapabilityDescriptor {
                        capability: WorkshopCapability::Search,
                        available: true,
                        authorization: crate::AuthorizationRequirement::None,
                    }],
                }],
            }
        }

        fn details<'a>(
            &'a self,
            _item_id: WorkshopId,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<crate::WorkshopDetail>>> {
            unreachable!()
        }

        fn search<'a>(
            &'a self,
            query: WorkshopQuery,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
            Box::pin(async move { Ok(sourced_page(query.page, vec![summary(11)], None)) })
        }

        fn author_items<'a>(
            &'a self,
            _query: AuthorQuery,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
            unreachable!()
        }

        fn personal_items<'a>(
            &'a self,
            _authorization: Authorization,
            _query: PersonalQuery,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
            unreachable!()
        }

        fn comments<'a>(
            &'a self,
            _query: CommentQuery,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopComment>>>> {
            unreachable!()
        }

        fn post_comment<'a>(
            &'a self,
            _post: crate::CommentPost,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<crate::CommentId>>> {
            unreachable!()
        }

        fn set_subscribed<'a>(
            &'a self,
            _request: crate::InteractionRequest,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<crate::InteractionResult>>> {
            unreachable!()
        }

        fn set_favorited<'a>(
            &'a self,
            _request: crate::InteractionRequest,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<crate::InteractionResult>>> {
            unreachable!()
        }
    }

    fn sourced_page<T>(
        request: PageRequest,
        items: Vec<T>,
        next: Option<PageRequest>,
    ) -> Sourced<WorkshopPage<T>> {
        Sourced {
            value: WorkshopPage {
                items,
                request,
                next,
                total: Field::Unknown { source: SOURCE },
            },
            report: SourceReport {
                source: SOURCE,
                degraded: Vec::new(),
            },
        }
    }

    fn summary(id: u64) -> WorkshopSummary {
        WorkshopSummary {
            id: WorkshopId::new(id),
            app_id: value(AppId::new(5)),
            content_type: value(WorkshopContentType::Item),
            title: value(Utf8Text::new(format!("Item {id}"))),
            author_id: value(AccountId::new(7)),
            preview_url: Field::Unknown { source: SOURCE },
            tags: value(Vec::new()),
            subscriptions: value(0),
            favorites: value(0),
            views: value(0),
            file_size: value(0),
            updated_at_unix_ms: value(0),
        }
    }

    fn value<T>(value: T) -> Field<T> {
        Field::Value {
            value,
            source: SOURCE,
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut context = Context::from_waker(Waker::noop());
        let mut future = Box::pin(future);
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("synthetic provider unexpectedly yielded"),
        }
    }
}
