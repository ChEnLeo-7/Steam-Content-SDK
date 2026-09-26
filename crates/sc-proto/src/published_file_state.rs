//! Bounded codecs for the published-file calls that read *this account's* relation to an item.
//!
//! `PublishedFileDetails` carries how many accounts subscribe to an item and how many favourited it - counts,
//! not the caller's own state - so a details read alone cannot answer "am I subscribed to this?". The two
//! calls modelled here do: `PublishedFile.AreFilesInSubscriptionList#1` answers whether one account's
//! subscription list holds the item, and `PublishedFile.GetAppRelationships#1` answers the app relationships
//! an item has, of which one value is the favourite. They are the same two calls the removed Android path
//! made (`KSteamSessionRepository.readInteraction`, recovered at `6347a30^`, whose own constants this module
//! keeps: `SUBSCRIPTION_LIST_TYPE = 1`, `FAVORITE_RELATIONSHIP = 1`).
//!
//! Like [`crate::published_file_relationship`], the field numbers are **not** emitted by the schema
//! generator: `tools/schema/generator-lock.json` selects neither message, so a generator-unit change would be
//! required before they could be generated, and this change deliberately does not make one. Every number is
//! therefore a named constant traced to the locked schema
//! (`steam/steammessages_publishedfile.steamclient.proto`), and can be replaced by the generated descriptor
//! values once this family has a generator unit, without changing the wire model.

use crate::{
    push_bool, push_fixed64, push_message, push_u32, push_u64, read_bool, read_fixed64,
    read_nested, read_u32, read_u64, repeated_count, reserve_repeated, validate_limits, ProtoError,
    ProtoLimits, ProtoMessage, Reader,
};

/// `CPublishedFile_AreFilesInSubscriptionList_Request` field numbers, from the locked published-file schema.
pub mod subscription_list_request {
    /// `appid`, a `uint32`: the App whose Workshop the question is scoped to.
    pub const APPID: u32 = 1;
    /// `publishedfileids`, a repeated `fixed64`: the items to answer about.
    pub const PUBLISHEDFILEIDS: u32 = 2;
    /// `listtype`, a `uint32`: which of the account's lists the question asks about.
    pub const LISTTYPE: u32 = 3;
}

/// The `listtype` value that names the subscription list.
///
/// The schema carries the field but names no enum for its values. This is the value the removed Android path
/// sent (`SUBSCRIPTION_LIST_TYPE`, `UnifiedWorkshopDetails.kt:181` at `6347a30^`), so it is a behaviour the
/// reference path recorded rather than a number read back from the schema.
pub const SUBSCRIPTION_LIST_TYPE: u32 = 1;

/// The `listtype` value that names the favourites list.
///
/// Read back from the service rather than inherited: with the subscription read fixed at `1`, item
/// `3774904326` (in `mysubscriptions`) answered `in-list` under `1` and not under `2`, while item
/// `2905017768` (in `myfavorites`) answered the exact reverse on the same two builds. `GetAppRelationships`
/// is not a substitute for this: it answers an empty relationship list for a favourited item.
pub const FAVORITES_LIST_TYPE: u32 = 2;

/// `PublishedFile.AreFilesInSubscriptionList#1`'s request.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileSubscriptionListRequest {
    /// The App whose Workshop the question is scoped to.
    pub app_id: u32,
    /// The items to answer about.
    pub published_file_ids: Vec<u64>,
    /// Which of the account's lists to ask about, [`SUBSCRIPTION_LIST_TYPE`] for subscriptions.
    pub list_type: u32,
}

impl ProtoMessage for PublishedFileSubscriptionListRequest {
    const FULL_NAME: &'static str = "CPublishedFile_AreFilesInSubscriptionList_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u32(
            &mut output,
            subscription_list_request::APPID,
            self.app_id,
            limits,
        )?;
        repeated_count(self.published_file_ids.len(), limits)?;
        for id in &self.published_file_ids {
            push_fixed64(
                &mut output,
                subscription_list_request::PUBLISHEDFILEIDS,
                *id,
                limits,
            )?;
        }
        push_u32(
            &mut output,
            subscription_list_request::LISTTYPE,
            self.list_type,
            limits,
        )?;
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                subscription_list_request::APPID => request.app_id = read_u32(field)?,
                subscription_list_request::PUBLISHEDFILEIDS => {
                    reserve_repeated(&mut request.published_file_ids, limits)?;
                    // The schema declares this repeated `fixed64`, so it is eight little-endian bytes per
                    // element and not a varint.
                    request.published_file_ids.push(read_fixed64(field)?);
                }
                subscription_list_request::LISTTYPE => request.list_type = read_u32(field)?,
                _ => {}
            }
        }
        Ok(request)
    }
}

/// The response field numbers of `CPublishedFile_AreFilesInSubscriptionList_Response`.
pub mod subscription_list_response {
    /// `files`, a repeated record: one answer per requested item.
    pub const FILES: u32 = 1;

    /// The `InList` record's own field numbers.
    pub mod in_list {
        /// `publishedfileid`, a `fixed64`.
        pub const PUBLISHEDFILEID: u32 = 1;
        /// `inlist`, a `bool`.
        pub const INLIST: u32 = 2;
    }
}

/// One item's answer: whether the account's list holds it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileSubscriptionList {
    /// The item the answer is about.
    pub published_file_id: u64,
    /// Whether the account's list holds it.
    pub in_list: bool,
}

impl ProtoMessage for PublishedFileSubscriptionList {
    const FULL_NAME: &'static str = "CPublishedFile_AreFilesInSubscriptionList_Response.InList";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_fixed64(
            &mut output,
            subscription_list_response::in_list::PUBLISHEDFILEID,
            self.published_file_id,
            limits,
        )?;
        if self.in_list {
            push_bool(
                &mut output,
                subscription_list_response::in_list::INLIST,
                true,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut answer = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                subscription_list_response::in_list::PUBLISHEDFILEID => {
                    answer.published_file_id = read_fixed64(field)?
                }
                subscription_list_response::in_list::INLIST => answer.in_list = read_bool(field)?,
                _ => {}
            }
        }
        Ok(answer)
    }
}

/// `PublishedFile.AreFilesInSubscriptionList#1`'s response.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileSubscriptionListResponse {
    /// One answer per item the request named.
    pub files: Vec<PublishedFileSubscriptionList>,
}

impl ProtoMessage for PublishedFileSubscriptionListResponse {
    const FULL_NAME: &'static str = "CPublishedFile_AreFilesInSubscriptionList_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        repeated_count(self.files.len(), limits)?;
        for answer in &self.files {
            push_message(
                &mut output,
                subscription_list_response::FILES,
                answer,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == subscription_list_response::FILES {
                reserve_repeated(&mut response.files, limits)?;
                response.files.push(read_nested(field, limits)?);
            }
        }
        Ok(response)
    }
}

/// The field numbers of `CPublishedFile_GetAppRelationships_Request` and its response.
pub mod app_relationships {
    /// `publishedfileid`, a `uint64`: the item whose relationships are asked for.
    pub const PUBLISHEDFILEID: u32 = 1;
    /// `app_relationships`, a repeated record in the response.
    pub const APP_RELATIONSHIPS: u32 = 3;

    /// The `AppRelationship` record's own field numbers.
    pub mod relationship {
        /// `appid`, a `uint32`: the App the relationship is scoped to.
        pub const APPID: u32 = 1;
        /// `relationship`, a `uint32`: which relationship it is; `FAVORITE_RELATIONSHIP` names a favourite.
        pub const RELATIONSHIP: u32 = 2;
    }
}

/// `PublishedFile.GetAppRelationships#1`'s request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileAppRelationshipsRequest {
    /// The item whose relationships are asked for.
    pub published_file_id: u64,
}

impl ProtoMessage for PublishedFileAppRelationshipsRequest {
    const FULL_NAME: &'static str = "CPublishedFile_GetAppRelationships_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u64(
            &mut output,
            app_relationships::PUBLISHEDFILEID,
            self.published_file_id,
            limits,
        )?;
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == app_relationships::PUBLISHEDFILEID {
                request.published_file_id = read_u64(field)?;
            }
        }
        Ok(request)
    }
}

/// One app relationship as the service reports it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileAppRelationship {
    /// The App the relationship is scoped to.
    pub app_id: u32,
    /// Which relationship it is.
    pub relationship: u32,
}

impl ProtoMessage for PublishedFileAppRelationship {
    const FULL_NAME: &'static str = "CPublishedFile_GetAppRelationships_Response.AppRelationship";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u32(
            &mut output,
            app_relationships::relationship::APPID,
            self.app_id,
            limits,
        )?;
        push_u32(
            &mut output,
            app_relationships::relationship::RELATIONSHIP,
            self.relationship,
            limits,
        )?;
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut relationship = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                app_relationships::relationship::APPID => relationship.app_id = read_u32(field)?,
                app_relationships::relationship::RELATIONSHIP => {
                    relationship.relationship = read_u32(field)?
                }
                _ => {}
            }
        }
        Ok(relationship)
    }
}

/// `PublishedFile.GetAppRelationships#1`'s response.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileAppRelationshipsResponse {
    /// The relationships the service reports for the item.
    pub relationships: Vec<PublishedFileAppRelationship>,
}

impl ProtoMessage for PublishedFileAppRelationshipsResponse {
    const FULL_NAME: &'static str = "CPublishedFile_GetAppRelationships_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        repeated_count(self.relationships.len(), limits)?;
        for relationship in &self.relationships {
            push_message(
                &mut output,
                app_relationships::APP_RELATIONSHIPS,
                relationship,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == app_relationships::APP_RELATIONSHIPS {
                reserve_repeated(&mut response.relationships, limits)?;
                response.relationships.push(read_nested(field, limits)?);
            }
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ProtoLimits {
        ProtoLimits::default()
    }

    /// The request and its answer round-trip, and every field number is pinned to the locked schema: a
    /// generator unit that later emits these messages must keep these numbers, so a schema change that moved
    /// one fails here rather than on the wire.
    #[test]
    fn the_subscription_question_round_trips_with_the_schemas_numbers() {
        assert_eq!(subscription_list_request::APPID, 1);
        assert_eq!(subscription_list_request::PUBLISHEDFILEIDS, 2);
        assert_eq!(subscription_list_request::LISTTYPE, 3);
        assert_eq!(subscription_list_response::FILES, 1);
        assert_eq!(subscription_list_response::in_list::PUBLISHEDFILEID, 1);
        assert_eq!(subscription_list_response::in_list::INLIST, 2);
        assert_eq!(SUBSCRIPTION_LIST_TYPE, 1);

        let request = PublishedFileSubscriptionListRequest {
            app_id: 431_960,
            published_file_ids: vec![1_513_497_429, 1_513_497_430],
            list_type: SUBSCRIPTION_LIST_TYPE,
        };
        let encoded = request.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileSubscriptionListRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
        // The identities are `fixed64`, so the first one is its eight bytes in little-endian order after the
        // field key `(2 << 3) | 1` = 0x11.
        let first_id = 1_513_497_429_u64.to_le_bytes();
        let mut expected = vec![0x11_u8];
        expected.extend_from_slice(&first_id);
        assert!(
            encoded
                .windows(expected.len())
                .any(|window| window == expected),
            "a fixed64 identity must travel as eight little-endian bytes"
        );

        let response = PublishedFileSubscriptionListResponse {
            files: vec![
                PublishedFileSubscriptionList {
                    published_file_id: 1_513_497_429,
                    in_list: true,
                },
                PublishedFileSubscriptionList {
                    published_file_id: 1_513_497_430,
                    in_list: false,
                },
            ],
        };
        let encoded = response.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileSubscriptionListResponse::decode(&encoded, limits()).expect("decodes"),
            response
        );
    }

    /// The favourite question is a different call: the request names only the item, and the answer is the list
    /// of app relationships the caller then reads the favourite out of.
    #[test]
    fn the_app_relationship_read_round_trips_with_the_schemas_numbers() {
        assert_eq!(app_relationships::PUBLISHEDFILEID, 1);
        assert_eq!(app_relationships::APP_RELATIONSHIPS, 3);
        assert_eq!(app_relationships::relationship::APPID, 1);
        assert_eq!(app_relationships::relationship::RELATIONSHIP, 2);
        assert_eq!(crate::FAVORITE_RELATIONSHIP, 2);

        let request = PublishedFileAppRelationshipsRequest {
            published_file_id: 1_513_497_429,
        };
        let encoded = request.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileAppRelationshipsRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );

        let response = PublishedFileAppRelationshipsResponse {
            relationships: vec![
                PublishedFileAppRelationship {
                    app_id: 431_960,
                    relationship: crate::FAVORITE_RELATIONSHIP,
                },
                PublishedFileAppRelationship {
                    app_id: 480,
                    relationship: 2,
                },
            ],
        };
        let encoded = response.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileAppRelationshipsResponse::decode(&encoded, limits()).expect("decodes"),
            response
        );
    }
}
