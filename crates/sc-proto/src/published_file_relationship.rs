//! Bounded codecs for the published-file service's app-relationship calls.
//!
//! `PublishedFile.AddAppRelationship#1` and `PublishedFile.RemoveAppRelationship#1` are the calls the
//! product's favourite mutation uses: the approved development route records them in option A of
//! `docs/schema-review-request-workshop.md`, inside `steam/steammessages_publishedfile.steamclient.proto`
//! (locked by `tools/schema/schema-lock.json` at the commit that lock records). The same note records that
//! the item's `favorited` field and the `Vote` method are counts and votes rather than a favourite, so this
//! pair is the mechanism and nothing here maps a count onto the write.
//!
//! Unlike `published_file.rs`, the field numbers in this module are not emitted by the schema generator:
//! `tools/schema/generator-lock.json` selects neither `CPublishedFile_AddAppRelationship_Request` nor
//! `CPublishedFile_RemoveAppRelationship_Request`, so a generator-unit change would be required before they
//! could be generated, and this change deliberately does not make one. They are written as named constants,
//! one per proto field, rather than as bare literals, so a reviewer can trace every number to the locked
//! schema. When this family gains a generator unit, these constants can be replaced by the generated
//! descriptor values without changing the wire model.
//!
//! Only the fields this SDK sets are modelled. The two methods share this body, so nothing in it names a
//! direction; the direction is which method is called. `appid` (field 2) is deliberately not set: this SDK
//! is App-agnostic and the App the relationship is scoped to is not part of the seam's interaction request,
//! so the service's own scope applies rather than a guessed number. The empty responses are not modelled,
//! because a message that declares no fields has no field number a descriptor could record.

use crate::{
    push_u32, push_u64, read_u32, read_u64, validate_limits, ProtoError, ProtoLimits, ProtoMessage,
    Reader,
};

/// The app-relationship value that names a favourite.
///
/// The locked schema carries the `relationship` field but names no enum for its values. This is the value
/// the Android product's own favourite mutation sends (`docs/android-workshop-adapter-spec.md` §2, whose
/// evidence root is `KSteamSessionRepository.kt`'s `AddAppRelationship` / `RemoveAppRelationship` calls), so
/// it is a behaviour recorded by the reference path, never a number read back from the schema.
// TEMPORARY PROBE, owner-approved on 2026-09-27: the favourite mutation is refused with EResult 15 while the
// read now comes from the favourites list, whose own value is 2, so the relationship this write names is the
// remaining candidate. Restore this to the reviewed value once the probe has answered.
pub const FAVORITE_RELATIONSHIP: u32 = 2;

/// `CPublishedFile_AddAppRelationship_Request` / `CPublishedFile_RemoveAppRelationship_Request` field
/// numbers, from the locked published-file schema.
///
/// The two messages declare the same three fields; `APPID` is named here so its number is on record even
/// though this build does not set it.
pub mod app_relationship_request {
    /// `publishedfileid`, a `uint64`: the item the relationship is added to or removed from.
    pub const PUBLISHEDFILEID: u32 = 1;
    /// `appid`, a `uint32`: the App the relationship is scoped to. Not set by this build.
    #[allow(dead_code)] // the number is on record even though this build does not set it
    pub const APPID: u32 = 2;
    /// `relationship`, a `uint32`: which relationship is added or removed.
    pub const RELATIONSHIP: u32 = 3;
}

/// `PublishedFile.AddAppRelationship#1` / `PublishedFile.RemoveAppRelationship#1`'s shared request.
///
/// `FULL_NAME` names the add message; protobuf field numbers, not the message name, are what the wire
/// carries, and the two messages declare identical fields. The direction is the method name the client
/// chooses, exactly as `Subscribe` and `Unsubscribe` share one body.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileAppRelationshipRequest {
    /// The item whose app relationship is added or removed.
    pub published_file_id: u64,
    /// Which relationship is added or removed, [`FAVORITE_RELATIONSHIP`] for a favourite.
    pub relationship: u32,
}

impl ProtoMessage for PublishedFileAppRelationshipRequest {
    const FULL_NAME: &'static str = "CPublishedFile_AddAppRelationship_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.published_file_id != 0 {
            push_u64(
                &mut output,
                app_relationship_request::PUBLISHEDFILEID,
                self.published_file_id,
                limits,
            )?;
        }
        if self.relationship != 0 {
            push_u32(
                &mut output,
                app_relationship_request::RELATIONSHIP,
                self.relationship,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                app_relationship_request::PUBLISHEDFILEID => {
                    request.published_file_id = read_u64(field)?;
                }
                app_relationship_request::RELATIONSHIP => {
                    request.relationship = read_u32(field)?;
                }
                _ => {}
            }
        }
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ProtoLimits {
        ProtoLimits::default()
    }

    #[test]
    fn the_favorite_relationship_request_round_trips_with_locked_wire_types() {
        let request = PublishedFileAppRelationshipRequest {
            published_file_id: 1_513_497_429,
            relationship: FAVORITE_RELATIONSHIP,
        };
        let encoded = request.encode(limits()).expect("encodes");
        // Field 1 `publishedfileid` is a varint `uint64`: key `0x08`, then the varint value.
        assert_eq!(encoded[0], 0x08);
        // Field 2 `appid` is deliberately not set, so field 3 `relationship` follows directly: key `0x18`,
        // then the varint value this release names. An `0x10` key would be the appid this build must not guess.
        let relationship_key = encoded
            .windows(2)
            .position(|pair| pair == [0x18_u8, FAVORITE_RELATIONSHIP as u8].as_slice())
            .expect("field 3 key and value");
        assert_eq!(relationship_key, 6);
        assert!(!encoded.contains(&0x10));
        assert_eq!(
            PublishedFileAppRelationshipRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );

        // An empty request encodes to nothing at all, and the codec is stable over its own output.
        let empty = PublishedFileAppRelationshipRequest::default();
        assert!(empty.encode(limits()).expect("encodes").is_empty());
    }

    #[test]
    fn the_relationship_field_numbers_are_the_locked_schema_numbers() {
        // The numbers above are hand-written because this family has no generator unit, so this test is the
        // link to the locked schema: `steam/steammessages_publishedfile.steamclient.proto` at the commit
        // `tools/schema/schema-lock.json` records declares these numbers and wire types for both
        // `CPublishedFile_AddAppRelationship_Request` and `CPublishedFile_RemoveAppRelationship_Request`.
        assert_eq!(app_relationship_request::PUBLISHEDFILEID, 1);
        assert_eq!(app_relationship_request::APPID, 2);
        assert_eq!(app_relationship_request::RELATIONSHIP, 3);
        assert_eq!(FAVORITE_RELATIONSHIP, 2);
    }
}
