use super::*;
use sc_types::{AppId, Utf8Text, WorkshopId};
use std::sync::{Arc, Mutex};

const SOURCE: DataSource = DataSource::Synthetic;

#[derive(Default)]
struct Calls {
    operations: Mutex<Vec<WorkshopCapability>>,
}

struct SyntheticProvider {
    calls: Arc<Calls>,
    attack: Attack,
    capabilities: CapabilityReport,
}

#[derive(Clone, Copy, Default)]
enum Attack {
    #[default]
    None,
    EmptyPaginationLoop,
    ZeroSummaryId,
    WrongAuthor,
    WrongPublishedAuthor,
    ZeroCommentId,
    UnknownFieldSource,
    UnsupportedCapabilityClaim,
    DeniedWithoutRequirement,
    UnsupportedReportSource,
    ContradictoryDegradation,
    WrongInteractionItem,
    WrongInteractionAccount,
    WrongInteractionState,
    SelectStricterSource,
}

impl SyntheticProvider {
    fn new(calls: Arc<Calls>) -> Self {
        Self::configured(calls, Attack::None, default_capabilities())
    }

    fn malicious(attack: Attack) -> Self {
        Self::configured(Arc::new(Calls::default()), attack, default_capabilities())
    }

    fn configured(calls: Arc<Calls>, attack: Attack, capabilities: CapabilityReport) -> Self {
        Self {
            calls,
            attack,
            capabilities,
        }
    }

    fn record(&self, capability: WorkshopCapability) {
        self.calls.operations.lock().unwrap().push(capability);
    }
}

impl WorkshopProvider for SyntheticProvider {
    fn capabilities(&self) -> CapabilityReport {
        self.capabilities.clone()
    }

    fn details<'a>(
        &'a self,
        item_id: WorkshopId,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
        self.record(WorkshopCapability::Details);
        let attack = self.attack;
        Box::pin(async move {
            let mut detail = WorkshopDetail {
                summary: summary(item_id),
                description: value("Synthetic description".into()),
                created_at_unix_ms: Field::Unknown { source: SOURCE },
                file_size: Field::Unsupported {
                    source: DataSource::Community,
                    capability: WorkshopCapability::Details,
                },
                visibility: value(VisibilityFilter::Public),
                interaction: WorkshopInteraction {
                    subscribed: Field::Denied {
                        source: SOURCE,
                        authorization: AuthorizationRequirement::SignedIn,
                    },
                    favorited: Field::Denied {
                        source: SOURCE,
                        authorization: AuthorizationRequirement::SignedIn,
                    },
                },
                children: value(vec![WorkshopId::new(21), WorkshopId::new(22)]),
                // The item's own content identity is a fact a provider may not state, and unknown says so
                // without claiming the read is unsupported.
                content_manifest: Field::Unknown { source: SOURCE },
            };
            if matches!(attack, Attack::UnknownFieldSource) {
                detail.description = Field::Value {
                    value: "Synthetic description".into(),
                    source: DataSource::WebApi,
                };
            }
            if matches!(attack, Attack::UnsupportedCapabilityClaim) {
                detail.file_size = Field::Unsupported {
                    source: SOURCE,
                    capability: WorkshopCapability::Details,
                };
            }
            if matches!(attack, Attack::DeniedWithoutRequirement) {
                detail.interaction.subscribed = Field::Denied {
                    source: SOURCE,
                    authorization: AuthorizationRequirement::None,
                };
            }
            let mut result = sourced(detail);
            result.report.degraded.push(Degradation {
                source: DataSource::Community,
                reason: DegradationReason::CapabilityUnavailable,
            });
            Ok(result)
        })
    }

    fn search<'a>(
        &'a self,
        query: WorkshopQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        self.record(WorkshopCapability::Search);
        let attack = self.attack;
        Box::pin(async move {
            let items = if matches!(attack, Attack::EmptyPaginationLoop) {
                Vec::new()
            } else {
                vec![summary(if matches!(attack, Attack::ZeroSummaryId) {
                    WorkshopId::new(0)
                } else {
                    WorkshopId::new(11)
                })]
            };
            let mut result = sourced(page(query.page, items));
            if matches!(attack, Attack::EmptyPaginationLoop) {
                result.value.next = Some(query.page);
            }
            if matches!(attack, Attack::ContradictoryDegradation) {
                result.report.degraded[0].source = SOURCE;
                result.report.degraded[0].reason = DegradationReason::CapabilityUnavailable;
            }
            if matches!(attack, Attack::UnsupportedReportSource) {
                result.report.source = DataSource::Community;
            }
            if matches!(attack, Attack::SelectStricterSource) {
                result.report.source = DataSource::Community;
            }
            Ok(result)
        })
    }

    fn author_items<'a>(
        &'a self,
        query: AuthorQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        self.record(WorkshopCapability::AuthorItems);
        let attack = self.attack;
        Box::pin(async move {
            let mut item = summary(WorkshopId::new(12));
            if matches!(attack, Attack::WrongAuthor) {
                item.author_id = value(AccountId::new(8));
            }
            Ok(sourced(page(query.page, vec![item])))
        })
    }

    fn personal_items<'a>(
        &'a self,
        _authorization: Authorization,
        query: PersonalQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        self.record(WorkshopCapability::PersonalItems);
        let attack = self.attack;
        Box::pin(async move {
            let mut item = summary(WorkshopId::new(13));
            if matches!(attack, Attack::WrongPublishedAuthor) {
                item.author_id = value(AccountId::new(8));
            }
            Ok(sourced(page(query.page, vec![item])))
        })
    }

    fn comments<'a>(
        &'a self,
        query: CommentQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopComment>>>> {
        self.record(WorkshopCapability::Comments);
        let attack = self.attack;
        Box::pin(async move {
            Ok(sourced(page(
                query.page,
                vec![WorkshopComment {
                    id: CommentId::new(if matches!(attack, Attack::ZeroCommentId) {
                        0
                    } else {
                        1
                    }),
                    item_id: query.item_id,
                    author_id: value(AccountId::new(7)),
                    body: value(Utf8Text::new("Synthetic comment")),
                    created_at_unix_ms: value(1_000),
                    updated_at_unix_ms: Field::Unknown { source: SOURCE },
                }],
            )))
        })
    }

    fn post_comment<'a>(
        &'a self,
        post: CommentPost,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<CommentId>>> {
        self.record(WorkshopCapability::PostComment);
        let attack = self.attack;
        Box::pin(async move {
            // The write's own answer names the comment the service created; the attack returns no identity so
            // the client's confirmation check is exercised.
            let _ = post;
            Ok(sourced(CommentId::new(
                if matches!(attack, Attack::ZeroCommentId) {
                    0
                } else {
                    1_513_497_429
                },
            )))
        })
    }

    fn set_subscribed<'a>(
        &'a self,
        request: InteractionRequest,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
        self.record(WorkshopCapability::Subscribe);
        let attack = self.attack;
        Box::pin(async move {
            let mut state = interaction_result(request);
            match attack {
                Attack::WrongInteractionItem => state.item_id = WorkshopId::new(99),
                Attack::WrongInteractionAccount => state.account_id = AccountId::new(99),
                Attack::WrongInteractionState => state.enabled = !state.enabled,
                _ => {}
            }
            if matches!(attack, Attack::SelectStricterSource) {
                let mut result = sourced(state);
                result.report.source = DataSource::Community;
                return Ok(result);
            }
            Ok(sourced(state))
        })
    }

    fn set_favorited<'a>(
        &'a self,
        request: InteractionRequest,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
        self.record(WorkshopCapability::Favorite);
        Box::pin(async move { Ok(sourced(interaction_result(request))) })
    }
}

struct OversizedPageProvider;

impl WorkshopProvider for OversizedPageProvider {
    fn capabilities(&self) -> CapabilityReport {
        CapabilityReport {
            sources: vec![SourceCapabilities {
                source: SOURCE,
                capabilities: vec![descriptor(
                    WorkshopCapability::Search,
                    AuthorizationRequirement::None,
                )],
            }],
        }
    }

    fn search<'a>(
        &'a self,
        query: WorkshopQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        Box::pin(async move {
            Ok(sourced(page(
                query.page,
                vec![summary(WorkshopId::new(1)), summary(WorkshopId::new(2))],
            )))
        })
    }

    fn details<'a>(
        &'a self,
        _item_id: WorkshopId,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
        unreachable_future()
    }

    fn author_items<'a>(
        &'a self,
        _query: AuthorQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        unreachable_future()
    }

    fn personal_items<'a>(
        &'a self,
        _authorization: Authorization,
        _query: PersonalQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopSummary>>>> {
        unreachable_future()
    }

    fn comments<'a>(
        &'a self,
        _query: CommentQuery,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopPage<WorkshopComment>>>> {
        unreachable_future()
    }

    fn post_comment<'a>(
        &'a self,
        _post: CommentPost,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<CommentId>>> {
        unreachable_future()
    }

    fn set_subscribed<'a>(
        &'a self,
        _request: InteractionRequest,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
        unreachable_future()
    }

    fn set_favorited<'a>(
        &'a self,
        _request: InteractionRequest,
    ) -> BoxFuture<'a, WorkshopResult<Sourced<InteractionResult>>> {
        unreachable_future()
    }
}

#[test]
fn client_routes_all_operations_and_preserves_field_states() {
    block_on(async {
        let calls = Arc::new(Calls::default());
        let client = WorkshopClient::new(Arc::new(SyntheticProvider::new(Arc::clone(&calls))));
        let authorization = Authorization {
            account_id: AccountId::new(7),
        };

        let detail = client.details(WorkshopId::new(10)).await.unwrap();
        assert_eq!(detail.report.source, SOURCE);
        assert_eq!(
            detail.report.degraded,
            vec![
                Degradation {
                    source: SOURCE,
                    reason: DegradationReason::FieldUnavailable,
                },
                Degradation {
                    source: DataSource::Community,
                    reason: DegradationReason::CapabilityUnavailable,
                },
            ]
        );
        assert!(matches!(
            detail.value.created_at_unix_ms,
            Field::Unknown { source: SOURCE }
        ));
        assert!(matches!(
            detail.value.file_size,
            Field::Unsupported {
                source: DataSource::Community,
                capability: WorkshopCapability::Details
            }
        ));
        assert!(matches!(
            detail.value.interaction.subscribed,
            Field::Denied {
                source: SOURCE,
                authorization: AuthorizationRequirement::SignedIn
            }
        ));

        client.search(WorkshopQuery::default()).await.unwrap();
        client.author_items(author_query()).await.unwrap();
        client
            .personal_items(authorization, personal_query())
            .await
            .unwrap();
        client.comments(comment_query()).await.unwrap();
        assert_eq!(
            client
                .post_comment(comment_post())
                .await
                .unwrap()
                .value
                .get(),
            1_513_497_429
        );
        client
            .set_subscribed(interaction_request(true))
            .await
            .unwrap();
        client
            .set_favorited(interaction_request(false))
            .await
            .unwrap();

        assert_eq!(
            *calls.operations.lock().unwrap(),
            vec![
                WorkshopCapability::Details,
                WorkshopCapability::Search,
                WorkshopCapability::AuthorItems,
                WorkshopCapability::PersonalItems,
                WorkshopCapability::Comments,
                WorkshopCapability::PostComment,
                WorkshopCapability::Subscribe,
                WorkshopCapability::Favorite,
            ]
        );
    });
}

#[test]
fn client_rejects_inputs_before_calling_provider() {
    block_on(async {
        let calls = Arc::new(Calls::default());
        let client = WorkshopClient::new(Arc::new(SyntheticProvider::new(Arc::clone(&calls))));

        assert_eq!(
            client.details(WorkshopId::new(0)).await.unwrap_err().code,
            WorkshopErrorCode::InvalidInput
        );
        let query = WorkshopQuery {
            text: Some(Utf8Text::new("bad\nquery")),
            ..WorkshopQuery::default()
        };
        assert_eq!(
            client.search(query).await.unwrap_err().code,
            WorkshopErrorCode::InvalidInput
        );
        let authorization = Authorization {
            account_id: AccountId::new(7),
        };
        let mut personal = personal_query();
        personal.account_id = AccountId::new(8);
        assert_eq!(
            client
                .personal_items(authorization, personal)
                .await
                .unwrap_err()
                .code,
            WorkshopErrorCode::AccessDenied
        );
        // A comment write refuses a zero item, a zero thread owner, an empty body, and an oversized one before
        // the provider is consulted, so a malformed write is never sent.
        for invalid in [
            CommentPost {
                item_id: WorkshopId::new(0),
                ..comment_post()
            },
            CommentPost {
                owner_id: AccountId::new(0),
                ..comment_post()
            },
            CommentPost {
                body: Utf8Text::new(""),
                ..comment_post()
            },
            CommentPost {
                body: Utf8Text::new("x".repeat(MAX_COMMENT_BYTES + 1)),
                ..comment_post()
            },
        ] {
            assert_eq!(
                client.post_comment(invalid).await.unwrap_err().code,
                WorkshopErrorCode::InvalidInput
            );
        }
        assert!(calls.operations.lock().unwrap().is_empty());
    });
}

#[test]
fn a_comment_write_that_names_no_created_comment_is_a_contract_violation() {
    block_on(async {
        let calls = Arc::new(Calls::default());
        let client = WorkshopClient::new(Arc::new(SyntheticProvider::configured(
            calls.clone(),
            Attack::ZeroCommentId,
            default_capabilities(),
        )));
        assert_contract(client.post_comment(comment_post()).await);
        assert_eq!(
            *calls.operations.lock().unwrap(),
            vec![WorkshopCapability::PostComment]
        );
    });
}

#[test]
fn client_preflights_authorization_without_calling_provider_operations() {
    block_on(async {
        let calls = Arc::new(Calls::default());
        let client = WorkshopClient::new(Arc::new(SyntheticProvider::configured(
            Arc::clone(&calls),
            Attack::None,
            CapabilityReport {
                sources: vec![SourceCapabilities {
                    source: SOURCE,
                    capabilities: vec![
                        descriptor(
                            WorkshopCapability::Details,
                            AuthorizationRequirement::SignedIn,
                        ),
                        descriptor(
                            WorkshopCapability::Search,
                            AuthorizationRequirement::SignedIn,
                        ),
                        descriptor(
                            WorkshopCapability::AuthorItems,
                            AuthorizationRequirement::AccountOwner,
                        ),
                        descriptor(
                            WorkshopCapability::PersonalItems,
                            AuthorizationRequirement::AccountOwner,
                        ),
                        descriptor(
                            WorkshopCapability::Comments,
                            AuthorizationRequirement::ItemAuthor,
                        ),
                        descriptor(
                            WorkshopCapability::Subscribe,
                            AuthorizationRequirement::AccountOwner,
                        ),
                        descriptor(
                            WorkshopCapability::Favorite,
                            AuthorizationRequirement::ItemAuthor,
                        ),
                    ],
                }],
            },
        )));
        let authorization = Authorization {
            account_id: AccountId::new(7),
        };

        assert_authentication_required(
            client.details(WorkshopId::new(10)).await,
            WorkshopCapability::Details,
        );
        assert_authentication_required(
            client.search(WorkshopQuery::default()).await,
            WorkshopCapability::Search,
        );
        assert_authentication_required(
            client.author_items(author_query()).await,
            WorkshopCapability::AuthorItems,
        );
        assert_authentication_required(
            client.comments(comment_query()).await,
            WorkshopCapability::Comments,
        );

        client
            .personal_items(authorization, personal_query())
            .await
            .unwrap();

        assert_access_denied(
            client.set_subscribed(interaction_request(true)).await,
            WorkshopCapability::Subscribe,
        );
        assert_access_denied(
            client.set_favorited(interaction_request(false)).await,
            WorkshopCapability::Favorite,
        );

        assert_eq!(
            *calls.operations.lock().unwrap(),
            vec![WorkshopCapability::PersonalItems]
        );
    });
}

#[test]
fn client_validates_selected_source_authorization_after_provider_selection() {
    block_on(async {
        let calls = Arc::new(Calls::default());
        let client = WorkshopClient::new(Arc::new(SyntheticProvider::configured(
            Arc::clone(&calls),
            Attack::SelectStricterSource,
            CapabilityReport {
                sources: vec![
                    SourceCapabilities {
                        source: SOURCE,
                        capabilities: vec![
                            descriptor(WorkshopCapability::Search, AuthorizationRequirement::None),
                            descriptor(
                                WorkshopCapability::Subscribe,
                                AuthorizationRequirement::SignedIn,
                            ),
                        ],
                    },
                    SourceCapabilities {
                        source: DataSource::Community,
                        capabilities: vec![
                            descriptor(
                                WorkshopCapability::Search,
                                AuthorizationRequirement::SignedIn,
                            ),
                            descriptor(
                                WorkshopCapability::Subscribe,
                                AuthorizationRequirement::AccountOwner,
                            ),
                        ],
                    },
                ],
            },
        )));

        let error = client.search(WorkshopQuery::default()).await.unwrap_err();
        assert_eq!(error.code, WorkshopErrorCode::AuthenticationRequired);
        assert_eq!(error.context.operation, Some(WorkshopCapability::Search));
        assert_eq!(error.context.source, Some(DataSource::Community));

        let error = client
            .set_subscribed(interaction_request(true))
            .await
            .unwrap_err();
        assert_eq!(error.code, WorkshopErrorCode::AccessDenied);
        assert_eq!(error.context.operation, Some(WorkshopCapability::Subscribe));
        assert_eq!(error.context.source, Some(DataSource::Community));

        assert_eq!(
            *calls.operations.lock().unwrap(),
            vec![WorkshopCapability::Search, WorkshopCapability::Subscribe]
        );
    });
}

#[test]
fn pagination_checks_limit_overflow_and_provider_bounds() {
    assert_eq!(
        PageRequest::new(0, 0).unwrap_err().code,
        WorkshopErrorCode::InvalidInput
    );
    assert_eq!(
        PageRequest::new(0, MAX_PAGE_SIZE + 1).unwrap_err().code,
        WorkshopErrorCode::LimitExceeded
    );
    assert_eq!(
        PageRequest::new(u64::MAX, 1).unwrap_err().code,
        WorkshopErrorCode::InvalidInput
    );

    block_on(async {
        let client = WorkshopClient::new(Arc::new(OversizedPageProvider));
        let query = WorkshopQuery {
            page: PageRequest::new(0, 1).unwrap(),
            ..WorkshopQuery::default()
        };
        assert_eq!(
            client.search(query).await.unwrap_err().code,
            WorkshopErrorCode::ProviderContractViolation
        );
    });
}

#[test]
fn client_rejects_non_advancing_empty_page() {
    block_on(async {
        let client = WorkshopClient::new(Arc::new(SyntheticProvider::malicious(
            Attack::EmptyPaginationLoop,
        )));
        assert_contract(client.search(WorkshopQuery::default()).await);
    });
}

#[test]
fn client_rejects_invalid_provider_identities_and_account_routing() {
    block_on(async {
        let client = WorkshopClient::new(Arc::new(SyntheticProvider::malicious(
            Attack::ZeroSummaryId,
        )));
        assert_contract(client.search(WorkshopQuery::default()).await);

        let client =
            WorkshopClient::new(Arc::new(SyntheticProvider::malicious(Attack::WrongAuthor)));
        assert_contract(client.author_items(author_query()).await);

        let client = WorkshopClient::new(Arc::new(SyntheticProvider::malicious(
            Attack::WrongPublishedAuthor,
        )));
        let mut query = personal_query();
        query.list = PersonalList::Published;
        assert_contract(
            client
                .personal_items(
                    Authorization {
                        account_id: query.account_id,
                    },
                    query,
                )
                .await,
        );

        let client = WorkshopClient::new(Arc::new(SyntheticProvider::malicious(
            Attack::ZeroCommentId,
        )));
        assert_contract(client.comments(comment_query()).await);
    });
}

#[test]
fn client_rejects_inconsistent_source_and_degradation_claims() {
    block_on(async {
        for attack in [
            Attack::UnknownFieldSource,
            Attack::UnsupportedCapabilityClaim,
            Attack::DeniedWithoutRequirement,
        ] {
            let client = WorkshopClient::new(Arc::new(SyntheticProvider::malicious(attack)));
            assert_contract(client.details(WorkshopId::new(10)).await);
        }

        for attack in [
            Attack::UnsupportedReportSource,
            Attack::ContradictoryDegradation,
        ] {
            let client = WorkshopClient::new(Arc::new(SyntheticProvider::malicious(attack)));
            assert_contract(client.search(WorkshopQuery::default()).await);
        }
    });
}

#[test]
fn client_requires_interaction_results_to_echo_identity_and_state() {
    block_on(async {
        for attack in [
            Attack::WrongInteractionItem,
            Attack::WrongInteractionAccount,
            Attack::WrongInteractionState,
        ] {
            let client = WorkshopClient::new(Arc::new(SyntheticProvider::malicious(attack)));
            assert_contract(client.set_subscribed(interaction_request(true)).await);
        }
    });
}

#[test]
fn secrets_and_errors_are_redacted() {
    let raw = "synthetic-secret-value";
    let secret = SecretString::new(raw).unwrap();
    assert_eq!(secret.expose(), raw);
    assert!(!format!("{secret:?}").contains(raw));
    assert!(!secret.to_string().contains(raw));

    let error = WorkshopError::rate_limited(2_500, SOURCE)
        .with_operation(WorkshopCapability::Search)
        .with_item(WorkshopId::new(9));
    assert_eq!(
        error.retry,
        RetryAdvice::AfterRateLimit {
            retry_after_ms: 2_500
        }
    );
    assert!(error.retry.is_automatic());
    assert!(!format!("{error:?}").contains(raw));
    assert!(!error.to_string().contains(raw));
}

fn descriptor(
    capability: WorkshopCapability,
    authorization: AuthorizationRequirement,
) -> CapabilityDescriptor {
    CapabilityDescriptor {
        capability,
        available: true,
        authorization,
    }
}

fn default_capabilities() -> CapabilityReport {
    CapabilityReport {
        sources: vec![
            SourceCapabilities {
                source: SOURCE,
                capabilities: vec![
                    descriptor(WorkshopCapability::Details, AuthorizationRequirement::None),
                    descriptor(WorkshopCapability::Search, AuthorizationRequirement::None),
                    descriptor(
                        WorkshopCapability::AuthorItems,
                        AuthorizationRequirement::None,
                    ),
                    descriptor(
                        WorkshopCapability::PersonalItems,
                        AuthorizationRequirement::AccountOwner,
                    ),
                    descriptor(WorkshopCapability::Comments, AuthorizationRequirement::None),
                    descriptor(
                        WorkshopCapability::PostComment,
                        AuthorizationRequirement::None,
                    ),
                    descriptor(
                        WorkshopCapability::Subscribe,
                        AuthorizationRequirement::SignedIn,
                    ),
                    descriptor(
                        WorkshopCapability::Favorite,
                        AuthorizationRequirement::SignedIn,
                    ),
                ],
            },
            SourceCapabilities {
                source: DataSource::Community,
                capabilities: vec![CapabilityDescriptor {
                    capability: WorkshopCapability::Details,
                    available: false,
                    authorization: AuthorizationRequirement::None,
                }],
            },
        ],
    }
}

fn sourced<T>(value: T) -> Sourced<T> {
    Sourced {
        value,
        report: SourceReport {
            source: SOURCE,
            degraded: vec![Degradation {
                source: SOURCE,
                reason: DegradationReason::FieldUnavailable,
            }],
        },
    }
}

fn value<T>(value: T) -> Field<T> {
    Field::Value {
        value,
        source: SOURCE,
    }
}

fn summary(id: WorkshopId) -> WorkshopSummary {
    WorkshopSummary {
        id,
        app_id: value(AppId::new(5)),
        content_type: value(WorkshopContentType::Item),
        title: value(Utf8Text::new(format!("Synthetic item {}", id.get()))),
        author_id: value(AccountId::new(7)),
        preview_url: Field::Unknown { source: SOURCE },
        tags: value(vec![WorkshopTag::new("synthetic").unwrap()]),
        subscriptions: value(3),
        favorites: value(2),
        views: value(6),
        file_size: value(1_024),
        updated_at_unix_ms: value(2_000),
    }
}

fn page<T>(request: PageRequest, items: Vec<T>) -> WorkshopPage<T> {
    WorkshopPage {
        items,
        request,
        next: None,
        total: Field::Unknown { source: SOURCE },
    }
}

fn author_query() -> AuthorQuery {
    AuthorQuery {
        author_id: AccountId::new(7),
        sort: WorkshopSort::MostRecent,
        filter: WorkshopFilter::default(),
        page: PageRequest::default(),
    }
}

fn personal_query() -> PersonalQuery {
    PersonalQuery {
        account_id: AccountId::new(7),
        list: PersonalList::Subscribed,
        sort: WorkshopSort::LastUpdated,
        filter: WorkshopFilter::default(),
        page: PageRequest::default(),
    }
}

fn comment_query() -> CommentQuery {
    CommentQuery {
        item_id: WorkshopId::new(10),
        sort: CommentSort::NewestFirst,
        page: PageRequest::default(),
    }
}

fn comment_post() -> CommentPost {
    CommentPost {
        item_id: WorkshopId::new(10),
        owner_id: AccountId::new(7),
        body: Utf8Text::new("Synthetic comment"),
    }
}

fn interaction_request(enabled: bool) -> InteractionRequest {
    InteractionRequest {
        item_id: WorkshopId::new(10),
        authorization: Authorization {
            account_id: AccountId::new(7),
        },
        enabled,
    }
}

fn interaction_result(request: InteractionRequest) -> InteractionResult {
    InteractionResult {
        item_id: request.item_id,
        account_id: request.authorization.account_id,
        enabled: request.enabled,
    }
}

fn assert_contract<T>(result: WorkshopResult<T>) {
    assert_eq!(
        result.err().expect("malicious result was accepted").code,
        WorkshopErrorCode::ProviderContractViolation
    );
}

fn assert_authentication_required<T>(result: WorkshopResult<T>, operation: WorkshopCapability) {
    let error = result
        .err()
        .expect("operation unexpectedly passed authorization preflight");
    assert_eq!(error.code, WorkshopErrorCode::AuthenticationRequired);
    assert_eq!(error.context.operation, Some(operation));
    assert_eq!(error.context.source, None);
}

fn assert_access_denied<T>(result: WorkshopResult<T>, operation: WorkshopCapability) {
    let error = result
        .err()
        .expect("operation unexpectedly passed authorization preflight");
    assert_eq!(error.code, WorkshopErrorCode::AccessDenied);
    assert_eq!(error.context.operation, Some(operation));
    assert_eq!(error.context.source, None);
}

fn unreachable_future<'a, T>() -> BoxFuture<'a, WorkshopResult<T>> {
    Box::pin(async {
        Err(WorkshopError::new(
            WorkshopErrorCode::Internal,
            "unexpected synthetic operation",
            RetryAdvice::Never,
        ))
    })
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Waker};

    let mut context = Context::from_waker(Waker::noop());
    let mut future = Box::pin(future);
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("synthetic provider unexpectedly yielded"),
    }
}
