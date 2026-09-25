//! Mapping from a published-file read to the Workshop seam's model.
//!
//! The seam's model states availability per field, and this module is where a service response becomes that
//! model. Two rules are deliberate:
//!
//! * A field the response did not carry becomes [`Field::Unknown`], never a default and never a fabricated
//!   value. A caller that wants to render "unknown" can, and a caller that requires the value is stopped by
//!   the type rather than by a zero.
//! * A meaning this build cannot justify becomes [`Field::Unknown`] too. The service reports a file-type
//!   number and a visibility number, and the enum that names either of them is outside the approved schema
//!   closure, so this module carries the numbers no further instead of guessing what they mean.
//!
//! Every field reports the source it came from, which for a published-file read is the unified-message
//! service.

use sc_protocol::{
    ProtoCommunityComment, ProtoPublishedFileChild, ProtoPublishedFileDetails,
    ProtoPublishedFileTag,
};
use sc_types::{ManifestId, Utf8Text, WorkshopId};
use sc_workshop::{
    AccountId, CommentId, DataSource, Degradation, DegradationReason, Field, SourceReport, Sourced,
    WorkshopComment, WorkshopContentType, WorkshopDetail, WorkshopInteraction, WorkshopSummary,
    WorkshopTag,
};

/// The source every field of a published-file read reports.
const SOURCE: DataSource = DataSource::UnifiedMessages;

/// A field that is present only when the service reported it.
fn present<T>(value: Option<T>) -> Field<T> {
    match value {
        Some(value) => Field::Value {
            value,
            source: SOURCE,
        },
        None => Field::Unknown { source: SOURCE },
    }
}

/// The tags a response carried, as seam tags.
///
/// One entry this build refuses makes the whole list unavailable: a list with a hole in it is not the item's
/// tag list, and reporting the surviving entries as the list would be a quiet half-truth. Nothing is carried
/// from a refused entry, so a tag with a control character never reaches a caller. A record the service sent
/// without its own text is refused the same way, because an absent text is not a tag.
fn tags(values: &[ProtoPublishedFileTag]) -> Field<Vec<WorkshopTag>> {
    if values.is_empty() {
        return Field::Unknown { source: SOURCE };
    }
    let mut accepted = Vec::with_capacity(values.len());
    let mut refused = false;
    for value in values {
        match value
            .tag
            .as_deref()
            .map(|text| WorkshopTag::new(text.to_owned()))
        {
            Some(Ok(tag)) => accepted.push(tag),
            _ => refused = true,
        }
    }
    if refused {
        return Field::Unknown { source: SOURCE };
    }
    Field::Value {
        value: accepted,
        source: SOURCE,
    }
}

/// The report every mapped read carries: the source, and one degradation when a field is unavailable.
fn report(degraded: bool) -> SourceReport {
    SourceReport {
        source: SOURCE,
        degraded: if degraded {
            vec![Degradation {
                source: SOURCE,
                reason: DegradationReason::FieldUnavailable,
            }]
        } else {
            Vec::new()
        },
    }
}

/// The children a response carried, ordered by the `sortorder` the service attached to each.
///
/// The details request asks for children, so the response's own list is the reading: a collection with no
/// children states an empty list rather than an unavailable one. A tie in `sortorder` keeps the order the
/// service reported, because the sort is stable.
fn children(values: &[ProtoPublishedFileChild]) -> Field<Vec<WorkshopId>> {
    let mut ordered: Vec<&ProtoPublishedFileChild> = values.iter().collect();
    ordered.sort_by_key(|child| child.sort_order);
    Field::Value {
        value: ordered
            .into_iter()
            .map(|child| WorkshopId::new(child.published_file_id))
            .collect(),
        source: SOURCE,
    }
}

/// Maps one published-file item to the seam's summary.
///
/// `content_type` is mapped through the vocabulary this SDK publishes (`WorkshopContentType::from_number`):
/// the owner approved reading the service's file-type number that way on 2026-09-25, because the numbering is
/// the one a content-type filter and a read already share and the Android Library needs the type to know an
/// item is a video. A zero, or a number this release does not name, stays [`Field::Unknown`].
pub fn summary_from_published_file(item: &ProtoPublishedFileDetails) -> Sourced<WorkshopSummary> {
    let tags = tags(&item.tags);
    let field = |value: Option<u64>| present(value);
    let summary = WorkshopSummary {
        id: WorkshopId::new(item.published_file_id),
        app_id: present(
            item.consumer_app_id
                .map(|app_id| sc_types::AppId::new(u64::from(app_id))),
        ),
        content_type: match WorkshopContentType::from_number(item.file_type) {
            Some(kind) => Field::Value {
                value: kind,
                source: SOURCE,
            },
            None => Field::Unknown { source: SOURCE },
        },
        title: present(item.title.clone().map(Utf8Text::new)),
        author_id: present(item.creator.map(AccountId::new)),
        preview_url: present(item.preview_url.clone().map(Utf8Text::new)),
        tags,
        subscriptions: field(Some(u64::from(item.subscriptions))),
        favorites: field(Some(u64::from(item.favorited))),
        views: field(Some(u64::from(item.views))),
        // A zero size is the service stating nothing, exactly as an absent field does.
        file_size: present((item.file_size != 0).then_some(item.file_size)),
        updated_at_unix_ms: field(Some(u64::from(item.time_updated).saturating_mul(1_000))),
    };
    // A summary is degraded when a field the response should have carried is unavailable: an absent field
    // and a refused tag are the same kind of unavailability, and the report is per source rather than per
    // field, so one entry covers them all.
    let degraded = [
        unavailable(&summary.app_id),
        unavailable(&summary.content_type),
        unavailable(&summary.title),
        unavailable(&summary.author_id),
        unavailable(&summary.preview_url),
        unavailable(&summary.tags),
        unavailable(&summary.subscriptions),
        unavailable(&summary.favorites),
        unavailable(&summary.views),
        unavailable(&summary.file_size),
    ]
    .into_iter()
    .any(|field| field);
    Sourced {
        value: summary,
        report: report(degraded),
    }
}

/// Whether a mapped field carries no value, whatever the reason it carries none.
fn unavailable<T>(field: &Field<T>) -> bool {
    !matches!(field, Field::Value { .. })
}

/// Maps one published-file item to the seam's detail.
///
/// The interaction fields are [`Field::Unknown`] by decision: `favorited` and `subscriptions` are counts of
/// accounts, not this account's own state, and the fields this SDK consumes carry no per-account flag.
pub fn detail_from_published_file(item: &ProtoPublishedFileDetails) -> Sourced<WorkshopDetail> {
    let summary = summary_from_published_file(item);
    let detail = WorkshopDetail {
        summary: summary.value,
        description: present(item.file_description.clone().map(Utf8Text::new)),
        created_at_unix_ms: present(Some(u64::from(item.time_created).saturating_mul(1_000))),
        file_size: present((item.file_size != 0).then_some(item.file_size)),
        // A zero content identity is the service stating nothing, exactly as an absent field does, so it maps
        // to unknown rather than to a zero a resolution could act on.
        content_manifest: present(
            (item.content_file != 0).then_some(ManifestId::new(item.content_file)),
        ),
        // The service's visibility number is not translated: the enum that names it is outside the approved
        // schema closure, so this build reports it as unavailable rather than guessing.
        visibility: Field::Unknown { source: SOURCE },
        interaction: WorkshopInteraction {
            subscribed: Field::Unknown { source: SOURCE },
            favorited: Field::Unknown { source: SOURCE },
        },
        children: children(&item.children),
    };
    Sourced {
        value: detail,
        report: report(true),
    }
}

/// Maps one community comment to the seam's comment model.
///
/// The seam's comment carries an item identity and an edit time that the community thread does not report
/// for this read: the item is the caller's own query, so it is supplied here, and `updated_at_unix_ms` stays
/// [`Field::Unknown`] rather than copying the creation time, which is a different fact. The service's
/// deleted and hidden flags have no field in this model, so they are carried no further than the codec.
pub fn comment_from_community_comment(
    comment: &ProtoCommunityComment,
    item_id: WorkshopId,
) -> Sourced<WorkshopComment> {
    let value = WorkshopComment {
        id: CommentId::new(comment.comment_id),
        item_id,
        author_id: present(comment.author_id.map(AccountId::new)),
        body: present(comment.body.clone().map(Utf8Text::new)),
        created_at_unix_ms: present(
            comment
                .created_at
                .map(|seconds| u64::from(seconds).saturating_mul(1_000)),
        ),
        updated_at_unix_ms: Field::Unknown { source: SOURCE },
    };
    Sourced {
        value,
        report: report(true),
    }
}

/// Test helper: whether a mapped field carries no value.
#[cfg(test)]
trait FieldState {
    fn is_unknown(&self) -> bool;
}

#[cfg(test)]
impl<T> FieldState for Field<T> {
    fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> ProtoPublishedFileDetails {
        ProtoPublishedFileDetails {
            result: 1,
            published_file_id: 1_513_497_429,
            creator: Some(76_561_197_999_999_999),
            consumer_app_id: Some(431_960),
            title: Some("A synthetic wallpaper".to_owned()),
            file_name: Some("scene.pkg".to_owned()),
            file_description: Some("A synthetic description".to_owned()),
            file_size: 4_194_304,
            preview_url: Some("https://example.invalid/preview.jpg".to_owned()),
            time_created: 1_700_000_000,
            time_updated: 1_700_000_100,
            file_type: 9,
            tags: vec![
                ProtoPublishedFileTag {
                    tag: Some("Synthetic".to_owned()),
                },
                ProtoPublishedFileTag {
                    tag: Some("Scene".to_owned()),
                },
            ],
            views: 4_242,
            subscriptions: 12,
            favorited: 3,
            children: vec![
                ProtoPublishedFileChild {
                    published_file_id: 1_513_497_432,
                    sort_order: 2,
                },
                ProtoPublishedFileChild {
                    published_file_id: 1_513_497_430,
                    sort_order: 0,
                },
                ProtoPublishedFileChild {
                    published_file_id: 1_513_497_431,
                    sort_order: 1,
                },
            ],
            ..ProtoPublishedFileDetails::default()
        }
    }

    #[test]
    fn a_present_item_maps_its_fields_and_reports_the_source() {
        let mapped = summary_from_published_file(&item());
        assert_eq!(mapped.report.source, DataSource::UnifiedMessages);
        assert_eq!(mapped.value.id, WorkshopId::new(1_513_497_429));
        assert_eq!(
            mapped.value.app_id,
            Field::Value {
                value: sc_types::AppId::new(431_960),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.title,
            Field::Value {
                value: Utf8Text::new("A synthetic wallpaper"),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.author_id,
            Field::Value {
                value: AccountId::new(76_561_197_999_999_999),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.updated_at_unix_ms,
            Field::Value {
                value: 1_700_000_100_000,
                source: DataSource::UnifiedMessages
            }
        );
        // Counts, not this account's state: the service reports twelve subscribers and three favourites.
        assert_eq!(
            mapped.value.subscriptions,
            Field::Value {
                value: 12,
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.favorites,
            Field::Value {
                value: 3,
                source: DataSource::UnifiedMessages
            }
        );
        // The view counter is a real field, reported as the service stated it.
        assert_eq!(
            mapped.value.views,
            Field::Value {
                value: 4_242,
                source: DataSource::UnifiedMessages
            }
        );
        assert!(matches!(mapped.value.tags, Field::Value { .. }));
        // The file-type number is mapped through the vocabulary this SDK publishes, so the category the
        // fixture states (9, a game-managed item) is the one the model reports.
        assert_eq!(
            mapped.value.content_type,
            Field::Value {
                value: WorkshopContentType::GameManagedItem,
                source: DataSource::UnifiedMessages
            }
        );
        // Every summary field the response carried mapped to a value, so this item is not degraded: the
        // report now depends on the response rather than on the file-type decision it used to carry.
        assert!(mapped.report.degraded.is_empty());
    }

    #[test]
    fn a_summary_missing_a_field_reports_the_degradation_it_represents() {
        let muted = summary_from_published_file(&ProtoPublishedFileDetails {
            result: 1,
            published_file_id: 7,
            // No title and no preview: two of the fields a page row shows.
            ..ProtoPublishedFileDetails::default()
        });
        assert_eq!(muted.report.degraded.len(), 1);
        assert_eq!(
            muted.report.degraded[0].reason,
            DegradationReason::FieldUnavailable
        );
    }

    #[test]
    fn an_empty_item_maps_to_unknown_fields_rather_than_zeroes() {
        let mapped = summary_from_published_file(&ProtoPublishedFileDetails::default());
        assert_eq!(mapped.value.id, WorkshopId::new(0));
        for unknown in [
            mapped.value.app_id.is_unknown(),
            mapped.value.title.is_unknown(),
            mapped.value.author_id.is_unknown(),
            mapped.value.preview_url.is_unknown(),
            mapped.value.tags.is_unknown(),
            mapped.value.content_type.is_unknown(),
        ] {
            assert!(unknown, "an absent field must be unknown, not defaulted");
        }
        // The counts are present as the service reports them, which for an absent response is zero; the
        // distinction that matters is the identity and the text fields above.
        assert_eq!(mapped.report.degraded.len(), 1);
    }

    #[test]
    fn a_tag_list_with_one_unusable_entry_is_unavailable_rather_than_partial() {
        let mut item = item();
        item.tags = vec![
            ProtoPublishedFileTag {
                tag: Some("Synthetic".to_owned()),
            },
            ProtoPublishedFileTag {
                tag: Some("bad\ntag".to_owned()),
            },
        ];
        let mapped = summary_from_published_file(&item);
        assert!(
            mapped.value.tags.is_unknown(),
            "a list with a hole in it is not the item's tag list"
        );
        assert_eq!(mapped.report.degraded.len(), 1);

        // A list in which nothing was usable is unknown too, and an all-usable list is a value.
        item.tags = vec![ProtoPublishedFileTag {
            tag: Some("bad\ntag".to_owned()),
        }];
        assert!(summary_from_published_file(&item).value.tags.is_unknown());
        item.tags = vec![
            ProtoPublishedFileTag {
                tag: Some("Synthetic".to_owned()),
            },
            ProtoPublishedFileTag {
                tag: Some("Scene".to_owned()),
            },
        ];
        match &summary_from_published_file(&item).value.tags {
            Field::Value { value, .. } => assert_eq!(value.len(), 2),
            other => panic!("expected both usable tags, got {other:?}"),
        }
    }

    #[test]
    fn a_detail_maps_the_description_time_and_size_and_leaves_state_unknown() {
        let mapped = detail_from_published_file(&item());
        assert_eq!(
            mapped.value.description,
            Field::Value {
                value: Utf8Text::new("A synthetic description"),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.created_at_unix_ms,
            Field::Value {
                value: 1_700_000_000_000,
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.file_size,
            Field::Value {
                value: 4_194_304,
                source: DataSource::UnifiedMessages
            }
        );
        assert!(mapped.value.visibility.is_unknown());
        assert!(mapped.value.interaction.subscribed.is_unknown());
        assert!(mapped.value.interaction.favorited.is_unknown());

        // A zero size means the service did not report one, so it is unknown rather than a real zero.
        let mut empty = item();
        empty.file_size = 0;
        assert!(detail_from_published_file(&empty)
            .value
            .file_size
            .is_unknown());
    }

    #[test]
    fn an_items_own_content_identity_maps_to_its_content_manifest() {
        // The item's own published content names the manifest a download fetches, and a real identity is
        // routinely above `i64::MAX`, so the mapping must carry the whole unsigned value.
        let mut stated = item();
        stated.content_file = 18_000_000_000_000_000_001;
        assert_eq!(
            detail_from_published_file(&stated).value.content_manifest,
            Field::Value {
                value: ManifestId::new(18_000_000_000_000_000_001),
                source: DataSource::UnifiedMessages
            }
        );

        // A zero is the service stating nothing, which is unknown rather than an identity to act on.
        assert!(detail_from_published_file(&item())
            .value
            .content_manifest
            .is_unknown());
    }

    #[test]
    fn a_collections_children_are_ordered_by_the_services_own_sortorder() {
        let mapped = detail_from_published_file(&item());
        match &mapped.value.children {
            Field::Value { value, source } => {
                assert_eq!(*source, DataSource::UnifiedMessages);
                assert_eq!(
                    value.iter().map(|child| child.get()).collect::<Vec<_>>(),
                    vec![1_513_497_430, 1_513_497_431, 1_513_497_432],
                    "the response's sortorder decides the order, not the wire order"
                );
            }
            other => panic!("expected the stated children, got {other:?}"),
        }

        // A response that stated no children states an empty list, which is a reading rather than a value
        // this build refused to guess.
        let mut empty = item();
        empty.children = Vec::new();
        match detail_from_published_file(&empty).value.children {
            Field::Value { value, .. } => assert!(value.is_empty()),
            other => panic!("expected an empty stated list, got {other:?}"),
        }
    }

    #[test]
    fn a_comment_maps_identity_author_body_and_creation_time() {
        let comment = ProtoCommunityComment {
            comment_id: 11,
            author_id: Some(2),
            created_at: Some(1_700_000_000),
            body: Some("A synthetic comment".to_owned()),
        };
        let mapped = comment_from_community_comment(&comment, WorkshopId::new(7));
        assert_eq!(mapped.value.id, CommentId::new(11));
        assert_eq!(mapped.value.item_id, WorkshopId::new(7));
        assert_eq!(
            mapped.value.author_id,
            Field::Value {
                value: AccountId::new(2),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.body,
            Field::Value {
                value: Utf8Text::new("A synthetic comment"),
                source: DataSource::UnifiedMessages
            }
        );
        assert_eq!(
            mapped.value.created_at_unix_ms,
            Field::Value {
                value: 1_700_000_000_000,
                source: DataSource::UnifiedMessages
            }
        );
        // The thread reports no edit time, so the updated field is unknown rather than a copy of the
        // creation time, which is a different fact.
        assert!(mapped.value.updated_at_unix_ms.is_unknown());
        assert_eq!(mapped.report.source, DataSource::UnifiedMessages);
        assert_eq!(mapped.report.degraded.len(), 1);
    }

    #[test]
    fn a_reported_file_type_names_the_category_and_an_unnamed_one_stays_unknown() {
        // The service's own number 4 is a video, which is the reading the Android Library gates its play
        // action on; the numbering is the one the ABI publishes for a content-type filter and a read.
        let video = summary_from_published_file(&ProtoPublishedFileDetails {
            file_type: 4,
            ..ProtoPublishedFileDetails::default()
        });
        assert!(matches!(
            video.value.content_type,
            Field::Value {
                value: WorkshopContentType::Video,
                ..
            }
        ));

        // Zero is the service stating nothing, and a number past the published table is not a category this
        // release can name - neither may be invented.
        for number in [0, 10, 999] {
            let unknown = summary_from_published_file(&ProtoPublishedFileDetails {
                file_type: number,
                ..ProtoPublishedFileDetails::default()
            });
            assert!(
                unknown.value.content_type.is_unknown(),
                "file type {number} should stay unknown"
            );
        }
    }

    #[test]
    fn a_comment_without_an_author_or_body_leaves_both_unknown() {
        let mapped =
            comment_from_community_comment(&ProtoCommunityComment::default(), WorkshopId::new(7));
        assert!(mapped.value.author_id.is_unknown());
        assert!(mapped.value.body.is_unknown());
        assert!(mapped.value.created_at_unix_ms.is_unknown());
    }
}
