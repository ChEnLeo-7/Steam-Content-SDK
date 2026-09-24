//! Bounded codecs for the Steam Community service's comment-thread call.
//!
//! A Workshop item's comments are served by the community service, not the published-file service: the
//! approved development route records option B of `docs/schema-review-request-workshop.md`, which locked
//! `steam/steammessages_community.steamclient.proto` (pinned by `tools/schema/schema-lock.json` at the
//! commit that lock records) for exactly this read. The call is `Community.GetCommentThread#1`.
//!
//! Unlike `published_file.rs`, the field numbers in this module are not yet emitted by the schema
//! generator: `tools/schema/generator-lock.json` does not select these messages, so a generator-unit
//! change would be required before they could be generated, and this change deliberately does not make
//! one. They are written as named constants, one per proto field, rather than as bare literals, so a
//! reviewer can trace every number to the locked schema. When the community path gains a generator unit,
//! these constants can be replaced by the generated descriptor values without changing the wire model.
//!
//! Only the fields this SDK consumes are modelled. A field the response carries and this file does not
//! name is read as an unknown number and skipped, which is what protobuf prescribes, so a service that
//! adds fields does not break the read.

use crate::{
    push_bool, push_fixed64, push_i32, push_message, push_string, push_u32, read_bool,
    read_fixed64, read_i32, read_nested, read_string, read_u32, repeated_count, reserve_repeated,
    validate_limits, ProtoError, ProtoLimits, ProtoMessage, Reader,
};

/// The `ECommentThreadType` member that names a published file's public comment thread.
///
/// `steam/enums.proto` at the commit `tools/schema/schema-lock.json` records defines
/// `k_ECommentThreadTypePublishedFile_Public = 5`; the platform addresses a Workshop item's comments
/// with exactly this thread kind.
pub const COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC: i32 = 5;

/// The second thread key a published file's public comment thread is addressed with.
///
/// `CCommunity_GetCommentThread_Request.gidfeature2` is a `fixed64`, and the platform sends the
/// two's-complement `-1` sentinel for this thread kind. It is spelled as `u64::MAX` because the wire
/// type is unsigned; no other value has an approved meaning here.
pub const COMMENT_THREAD_FEATURE2_PUBLISHED_FILE: u64 = u64::MAX;

/// `CCommunity_GetCommentThread_Request` field numbers, from the locked community schema.
pub mod get_comment_thread_request {
    /// `steamid`, a `fixed64`: the account that owns the item's comment thread.
    pub const STEAMID: u32 = 1;
    /// `comment_thread_type`, an `ECommentThreadType` member.
    pub const COMMENT_THREAD_TYPE: u32 = 2;
    /// `gidfeature`, a `fixed64`: the item whose thread is read.
    pub const GIDFEATURE: u32 = 3;
    /// `gidfeature2`, a `fixed64`: the second thread key.
    pub const GIDFEATURE2: u32 = 4;
    /// `start`, an `int32`: the zero-based comment cursor.
    pub const START: u32 = 6;
    /// `count`, an `int32`: how many comments one page may hold.
    pub const COUNT: u32 = 7;
    /// `oldest_first`, a `bool`: whether the thread is ordered oldest first.
    pub const OLDEST_FIRST: u32 = 12;
}

/// `CCommunity_Comment` field numbers, from the locked community schema.
pub mod comment {
    /// `gidcomment`, a `fixed64`: the comment's identity.
    pub const GIDCOMMENT: u32 = 1;
    /// `steamid`, a `fixed64`: the account that wrote the comment.
    pub const STEAMID: u32 = 2;
    /// `timestamp`, a `uint32`: when the comment was written, in Unix seconds.
    pub const TIMESTAMP: u32 = 3;
    /// `text`, a `string`: the comment's body.
    pub const TEXT: u32 = 4;
}

/// `CCommunity_GetCommentThread_Response` field numbers, from the locked community schema.
pub mod get_comment_thread_response {
    /// `comments`, a `repeated CCommunity_Comment`: the page the service returned.
    pub const COMMENTS: u32 = 1;
    /// `total_count`, an `int32`: how many comments the thread holds in total.
    pub const TOTAL_COUNT: u32 = 7;
}

/// `CCommunity_PostCommentToThread_Request` field numbers, from the locked community schema.
///
/// The numbers are hand-written for the same reason the read's are: this family has no generator unit. Note
/// the gap at `5`, which a hand-written codec can silently fill with the wrong field.
pub mod post_comment_to_thread_request {
    /// `steamid`, a `fixed64`: the account that owns the item's comment thread.
    pub const STEAMID: u32 = 1;
    /// `comment_thread_type`, an `ECommentThreadType` member.
    pub const COMMENT_THREAD_TYPE: u32 = 2;
    /// `gidfeature`, a `fixed64`: the item whose thread is written.
    pub const GIDFEATURE: u32 = 3;
    /// `gidfeature2`, a `fixed64`: the second thread key.
    pub const GIDFEATURE2: u32 = 4;
    /// `text`, a `string`: the comment's body. `5` is not a field of this message.
    pub const TEXT: u32 = 6;
    /// `gidparentcomment`, a `fixed64`: the comment this one replies to, when it is a reply.
    pub const GIDPARENTCOMMENT: u32 = 7;
}

/// `CCommunity_PostCommentToThread_Response` field numbers, from the locked community schema.
pub mod post_comment_to_thread_response {
    /// `gidcomment`, a `fixed64`: the identity of the comment the service created.
    pub const GIDCOMMENT: u32 = 1;
}

/// `Community.GetCommentThread#1`'s request, bounded to the fields this SDK sets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CommunityGetCommentThreadRequest {
    /// The account that owns the thread; for a Workshop item, its author.
    pub steam_id: u64,
    /// The thread kind, an [`COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC`] member for a Workshop item.
    pub comment_thread_type: i32,
    /// The item whose comment thread is read.
    pub feature_id: u64,
    /// The second thread key, [`COMMENT_THREAD_FEATURE2_PUBLISHED_FILE`] for a Workshop item.
    pub feature_id2: u64,
    /// The zero-based comment cursor this page starts at.
    pub start: i32,
    /// How many comments one page may hold.
    pub count: i32,
    /// Whether the thread is ordered oldest first rather than the service's newest-first default.
    pub oldest_first: bool,
}

impl ProtoMessage for CommunityGetCommentThreadRequest {
    const FULL_NAME: &'static str = "CCommunity_GetCommentThread_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.steam_id != 0 {
            push_fixed64(
                &mut output,
                get_comment_thread_request::STEAMID,
                self.steam_id,
                limits,
            )?;
        }
        if self.comment_thread_type != 0 {
            push_i32(
                &mut output,
                get_comment_thread_request::COMMENT_THREAD_TYPE,
                self.comment_thread_type,
                limits,
            )?;
        }
        if self.feature_id != 0 {
            push_fixed64(
                &mut output,
                get_comment_thread_request::GIDFEATURE,
                self.feature_id,
                limits,
            )?;
        }
        if self.feature_id2 != 0 {
            push_fixed64(
                &mut output,
                get_comment_thread_request::GIDFEATURE2,
                self.feature_id2,
                limits,
            )?;
        }
        if self.start != 0 {
            push_i32(
                &mut output,
                get_comment_thread_request::START,
                self.start,
                limits,
            )?;
        }
        if self.count != 0 {
            push_i32(
                &mut output,
                get_comment_thread_request::COUNT,
                self.count,
                limits,
            )?;
        }
        if self.oldest_first {
            push_bool(
                &mut output,
                get_comment_thread_request::OLDEST_FIRST,
                true,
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
                // `steamid` and both thread keys are `fixed64`, so they are eight little-endian bytes each
                // rather than varints; the locked descriptor records that type and these lines follow it.
                get_comment_thread_request::STEAMID => request.steam_id = read_fixed64(field)?,
                get_comment_thread_request::COMMENT_THREAD_TYPE => {
                    request.comment_thread_type = read_i32(field)?;
                }
                get_comment_thread_request::GIDFEATURE => {
                    request.feature_id = read_fixed64(field)?;
                }
                get_comment_thread_request::GIDFEATURE2 => {
                    request.feature_id2 = read_fixed64(field)?;
                }
                get_comment_thread_request::START => request.start = read_i32(field)?,
                get_comment_thread_request::COUNT => request.count = read_i32(field)?,
                get_comment_thread_request::OLDEST_FIRST => {
                    request.oldest_first = read_bool(field)?;
                }
                _ => {}
            }
        }
        Ok(request)
    }
}

/// `Community.PostCommentToThread#1`'s request, bounded to the fields this SDK sets.
///
/// This is the write half of the thread family the comments read uses: the same thread kind and the same
/// `-1` second key address the same thread, and the body is the only free-form field. `parent_comment_id`
/// is absent for a top-level comment and carries the comment being replied to otherwise.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommunityPostCommentToThreadRequest {
    /// The account that owns the thread; for a Workshop item, its author.
    pub steam_id: u64,
    /// The thread kind, a [`COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC`] member for a Workshop item.
    pub comment_thread_type: i32,
    /// The item whose thread is written.
    pub feature_id: u64,
    /// The second thread key, [`COMMENT_THREAD_FEATURE2_PUBLISHED_FILE`] for a Workshop item.
    pub feature_id2: u64,
    /// The comment's body.
    pub text: String,
    /// The comment this one replies to, when it is a reply.
    pub parent_comment_id: Option<u64>,
}

impl ProtoMessage for CommunityPostCommentToThreadRequest {
    const FULL_NAME: &'static str = "CCommunity_PostCommentToThread_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.steam_id != 0 {
            push_fixed64(
                &mut output,
                post_comment_to_thread_request::STEAMID,
                self.steam_id,
                limits,
            )?;
        }
        if self.comment_thread_type != 0 {
            push_i32(
                &mut output,
                post_comment_to_thread_request::COMMENT_THREAD_TYPE,
                self.comment_thread_type,
                limits,
            )?;
        }
        if self.feature_id != 0 {
            push_fixed64(
                &mut output,
                post_comment_to_thread_request::GIDFEATURE,
                self.feature_id,
                limits,
            )?;
        }
        if self.feature_id2 != 0 {
            push_fixed64(
                &mut output,
                post_comment_to_thread_request::GIDFEATURE2,
                self.feature_id2,
                limits,
            )?;
        }
        if !self.text.is_empty() {
            push_string(
                &mut output,
                post_comment_to_thread_request::TEXT,
                &self.text,
                limits,
            )?;
        }
        if let Some(parent) = self.parent_comment_id {
            push_fixed64(
                &mut output,
                post_comment_to_thread_request::GIDPARENTCOMMENT,
                parent,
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
                // The two thread keys are `fixed64`, so they are eight little-endian bytes each rather than
                // varints; the locked descriptor records that type and these lines follow it.
                post_comment_to_thread_request::STEAMID => request.steam_id = read_fixed64(field)?,
                post_comment_to_thread_request::COMMENT_THREAD_TYPE => {
                    request.comment_thread_type = read_i32(field)?;
                }
                post_comment_to_thread_request::GIDFEATURE => {
                    request.feature_id = read_fixed64(field)?;
                }
                post_comment_to_thread_request::GIDFEATURE2 => {
                    request.feature_id2 = read_fixed64(field)?;
                }
                post_comment_to_thread_request::TEXT => request.text = read_string(field)?,
                // `gidparentcomment` is a `fixed64` too, and its absence means a top-level comment.
                post_comment_to_thread_request::GIDPARENTCOMMENT => {
                    request.parent_comment_id = Some(read_fixed64(field)?);
                }
                _ => {}
            }
        }
        Ok(request)
    }
}

/// `Community.PostCommentToThread#1`'s response: the identity of the comment the service created.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CommunityPostCommentToThreadResponse {
    /// The new comment's identity.
    pub comment_id: u64,
}

impl ProtoMessage for CommunityPostCommentToThreadResponse {
    const FULL_NAME: &'static str = "CCommunity_PostCommentToThread_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.comment_id != 0 {
            push_fixed64(
                &mut output,
                post_comment_to_thread_response::GIDCOMMENT,
                self.comment_id,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == post_comment_to_thread_response::GIDCOMMENT {
                response.comment_id = read_fixed64(field)?;
            }
        }
        Ok(response)
    }
}

/// One comment as the community service reports it, bounded to the fields this SDK consumes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommunityComment {
    /// The comment's identity.
    pub comment_id: u64,
    /// The account that wrote the comment, when the service reports it.
    pub author_id: Option<u64>,
    /// When the comment was written, in Unix seconds, when the service reports it.
    pub created_at: Option<u32>,
    /// The comment's body, when the service reports it.
    pub body: Option<String>,
}

impl ProtoMessage for CommunityComment {
    const FULL_NAME: &'static str = "CCommunity_Comment";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_fixed64(&mut output, comment::GIDCOMMENT, self.comment_id, limits)?;
        if let Some(author_id) = self.author_id {
            push_fixed64(&mut output, comment::STEAMID, author_id, limits)?;
        }
        if let Some(created_at) = self.created_at {
            // `timestamp` is declared `uint32`, so it is written as one; a post-2038 instant is not a
            // negative number on this wire.
            push_u32(&mut output, comment::TIMESTAMP, created_at, limits)?;
        }
        if let Some(body) = &self.body {
            push_string(&mut output, comment::TEXT, body, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut value = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                comment::GIDCOMMENT => value.comment_id = read_fixed64(field)?,
                comment::STEAMID => value.author_id = Some(read_fixed64(field)?),
                // `timestamp` is declared `uint32`; it is read as one so a service value above `i32::MAX`
                // stays the identity it is rather than becoming a negative instant.
                comment::TIMESTAMP => value.created_at = Some(read_u32(field)?),
                comment::TEXT => value.body = Some(read_string(field)?),
                _ => {}
            }
        }
        Ok(value)
    }
}

/// `Community.GetCommentThread#1`'s response: the page the service returned and the thread's own size.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommunityGetCommentThreadResponse {
    /// The page of comments the service answered with.
    pub comments: Vec<CommunityComment>,
    /// How many comments the thread holds in total, when the service reports it.
    pub total_count: Option<i32>,
}

impl ProtoMessage for CommunityGetCommentThreadResponse {
    const FULL_NAME: &'static str = "CCommunity_GetCommentThread_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.comments.len(), limits)?;
        let mut output = Vec::new();
        for comment in &self.comments {
            push_message(
                &mut output,
                get_comment_thread_response::COMMENTS,
                comment,
                limits,
            )?;
        }
        if let Some(total) = self.total_count {
            push_i32(
                &mut output,
                get_comment_thread_response::TOTAL_COUNT,
                total,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                get_comment_thread_response::COMMENTS => {
                    reserve_repeated(&mut response.comments, limits)?;
                    response.comments.push(read_nested(field, limits)?);
                }
                get_comment_thread_response::TOTAL_COUNT => {
                    response.total_count = Some(read_i32(field)?);
                }
                _ => {}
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

    #[test]
    fn the_comment_thread_request_round_trips_with_locked_wire_types() {
        let request = CommunityGetCommentThreadRequest {
            steam_id: 76_561_197_999_999_999,
            comment_thread_type: COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
            feature_id: 1_513_497_429,
            feature_id2: COMMENT_THREAD_FEATURE2_PUBLISHED_FILE,
            start: 0,
            count: 50,
            oldest_first: true,
        };
        let encoded = request.encode(limits()).expect("encodes");
        // Field 1 `steamid` is `fixed64`: key `0x09`, then eight little-endian bytes.
        assert_eq!(encoded[0], 0x09);
        assert_eq!(
            u64::from_le_bytes(encoded[1..9].try_into().unwrap()),
            76_561_197_999_999_999
        );
        // Field 2 `comment_thread_type` as a varint member.
        assert_eq!(&encoded[9..11], &[0x10, 0x05]);
        // Field 3 `gidfeature` and field 4 `gidfeature2` are both `fixed64`.
        assert_eq!(encoded[11], 0x19);
        assert_eq!(
            u64::from_le_bytes(encoded[12..20].try_into().unwrap()),
            1_513_497_429
        );
        assert_eq!(encoded[20], 0x21);
        assert_eq!(&encoded[21..29], &[0xff; 8]);
        // Field 6 `start` is zero and omitted, so field 7 `count` follows, then field 12 `oldest_first`.
        assert_eq!(&encoded[29..31], &[0x38, 0x32]);
        assert_eq!(&encoded[31..33], &[0x60, 0x01]);
        assert_eq!(encoded.len(), 33);
        assert_eq!(
            CommunityGetCommentThreadRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
    }

    #[test]
    fn a_comment_thread_response_round_trips_and_skips_the_fields_it_does_not_read() {
        let response = CommunityGetCommentThreadResponse {
            comments: vec![CommunityComment {
                comment_id: 1_513_497_429,
                author_id: Some(76_561_197_999_999_999),
                created_at: Some(1_700_000_000),
                body: Some("A synthetic comment".to_owned()),
            }],
            total_count: Some(3),
        };
        let body = response.encode(limits()).expect("encodes");
        assert_eq!(
            CommunityGetCommentThreadResponse::decode(&body, limits()).expect("decodes"),
            response,
            "the codec is stable over its own output"
        );

        // Field 99, varint 7: a number no reading consumes, appended as a service that added a field after
        // the schema was locked would. It must be skipped, not rejected, and must not change the response.
        let mut extended = body.clone();
        crate::push_u32(&mut extended, 99, 7, limits()).unwrap();
        assert_eq!(
            CommunityGetCommentThreadResponse::decode(&extended, limits()).expect("decodes"),
            response
        );
    }

    #[test]
    fn the_post_comment_request_round_trips_and_keeps_the_gap_at_field_five() {
        let request = CommunityPostCommentToThreadRequest {
            steam_id: 76_561_197_999_999_999,
            comment_thread_type: COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC,
            feature_id: 1_513_497_429,
            feature_id2: COMMENT_THREAD_FEATURE2_PUBLISHED_FILE,
            text: "A synthetic comment".to_owned(),
            parent_comment_id: None,
        };
        let encoded = request.encode(limits()).expect("encodes");
        // Field 1 `steamid` is `fixed64`; field 2 `comment_thread_type` is the thread kind; fields 3 and 4 are
        // the two `fixed64` thread keys and the second one is the two's-complement sentinel.
        assert_eq!(encoded[0], 0x09);
        assert_eq!(&encoded[9..11], &[0x10, 0x05]);
        assert_eq!(encoded[11], 0x19);
        assert_eq!(encoded[20], 0x21);
        assert_eq!(&encoded[21..29], &[0xff; 8]);
        // Field 6 `text` is a length-delimited string, and the key proves the gap: `(6 << 3) | 2` is `0x32`,
        // not the `0x2a` a codec that had filled field 5 would write.
        assert_eq!(encoded[29], 0x32);
        assert_eq!(encoded[30], 19);
        assert_eq!(&encoded[31..50], b"A synthetic comment");
        assert_eq!(encoded.len(), 50);
        assert!(!encoded.contains(&0x2a));
        assert_eq!(
            CommunityPostCommentToThreadRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );

        // Field 7 `gidparentcomment` carries a reply's parent and is absent for a top-level comment.
        let reply = CommunityPostCommentToThreadRequest {
            parent_comment_id: Some(1_513_497_428),
            ..request
        };
        let encoded = reply.encode(limits()).expect("encodes");
        assert_eq!(encoded[50], 0x39);
        assert_eq!(
            u64::from_le_bytes(encoded[51..59].try_into().unwrap()),
            1_513_497_428
        );
        assert_eq!(
            CommunityPostCommentToThreadRequest::decode(&encoded, limits()).expect("decodes"),
            reply
        );
    }

    #[test]
    fn the_post_comment_response_reports_the_created_comment() {
        let response = CommunityPostCommentToThreadResponse {
            comment_id: 1_513_497_429,
        };
        let encoded = response.encode(limits()).expect("encodes");
        // Field 1 `gidcomment` is `fixed64`.
        assert_eq!(encoded[0], 0x09);
        assert_eq!(encoded.len(), 9);
        assert_eq!(
            CommunityPostCommentToThreadResponse::decode(&encoded, limits()).expect("decodes"),
            response
        );
    }

    #[test]
    fn a_truncated_nested_comment_is_rejected() {
        let mut body = Vec::new();
        push_message(
            &mut body,
            get_comment_thread_response::COMMENTS,
            &CommunityComment::default(),
            limits(),
        )
        .unwrap();
        body.pop();
        assert!(CommunityGetCommentThreadResponse::decode(&body, limits()).is_err());
    }

    #[test]
    fn a_comment_page_larger_than_the_ceiling_is_refused() {
        let tight = ProtoLimits {
            max_repeated_items: 1,
            ..limits()
        };
        let two_comments = CommunityGetCommentThreadResponse {
            comments: vec![CommunityComment::default(), CommunityComment::default()],
            total_count: None,
        };
        assert!(two_comments.encode(tight).is_err());

        let mut body = Vec::new();
        push_message(
            &mut body,
            get_comment_thread_response::COMMENTS,
            &CommunityComment::default(),
            limits(),
        )
        .unwrap();
        push_message(
            &mut body,
            get_comment_thread_response::COMMENTS,
            &CommunityComment::default(),
            limits(),
        )
        .unwrap();
        assert!(CommunityGetCommentThreadResponse::decode(&body, tight).is_err());
    }

    #[test]
    fn the_comment_field_numbers_are_the_locked_schema_numbers() {
        // The numbers above are hand-written because this family has no generator unit yet, so this test is
        // the link to the locked schema: `steam/steammessages_community.steamclient.proto` at the commit
        // `tools/schema/schema-lock.json` records declares these numbers and wire types.
        assert_eq!(get_comment_thread_request::STEAMID, 1);
        assert_eq!(get_comment_thread_request::COMMENT_THREAD_TYPE, 2);
        assert_eq!(get_comment_thread_request::GIDFEATURE, 3);
        assert_eq!(get_comment_thread_request::GIDFEATURE2, 4);
        assert_eq!(get_comment_thread_request::START, 6);
        assert_eq!(get_comment_thread_request::COUNT, 7);
        assert_eq!(get_comment_thread_request::OLDEST_FIRST, 12);
        assert_eq!(comment::GIDCOMMENT, 1);
        assert_eq!(comment::STEAMID, 2);
        assert_eq!(comment::TIMESTAMP, 3);
        assert_eq!(comment::TEXT, 4);
        assert_eq!(get_comment_thread_response::COMMENTS, 1);
        assert_eq!(get_comment_thread_response::TOTAL_COUNT, 7);
        // `ECommentThreadType.K_ECOMMENTTHREADTYPEPUBLISHEDFILE_PUBLIC` in the locked `steam/enums.proto`.
        assert_eq!(COMMENT_THREAD_TYPE_PUBLISHED_FILE_PUBLIC, 5);
    }
}
