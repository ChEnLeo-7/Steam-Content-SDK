//! Bounded codecs for the published-file service calls this SDK makes.
//!
//! Every field number here is the generated descriptor constant for the approved schema path, never a
//! literal, so a schema change that moved a field cannot leave this codec quietly wrong: regenerating the
//! descriptor table changes the constant, and this file stops compiling until it is reviewed.
//!
//! Only the fields this SDK consumes are modelled. A field the response carries and this file does not name
//! is read as an unknown number and skipped, which is what protobuf prescribes, so a service that adds
//! fields does not break the read.

use crate::generated::authentication::{
    cpublished_file_get_details_request as get_details_request,
    cpublished_file_get_details_response as get_details_response,
    published_file_details as details,
};
use crate::{
    push_bool, push_fixed64, push_message, push_string, push_u32, push_u64, read_bool, read_bytes,
    read_fixed64, read_string, read_u32, read_u64, repeated_count, validate_limits, Field,
    ProtoError, ProtoLimits, ProtoMessage, Reader,
};

/// `PublishedFile.GetDetails#1`'s request, bounded to the fields this SDK sets.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileGetDetailsRequest {
    /// The Workshop items to read, in the order the caller asked for them.
    pub published_file_ids: Vec<u64>,
    /// Whether the service should include tag lists.
    pub include_tags: bool,
    /// Whether the service should include the caller's vote state.
    pub include_votes: bool,
    /// The App the items belong to, when the caller knows it.
    pub app_id: Option<u32>,
}

impl ProtoMessage for PublishedFileGetDetailsRequest {
    const FULL_NAME: &'static str = "CPublishedFile_GetDetails_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.published_file_ids.len(), limits)?;
        let mut output = Vec::new();
        // `publishedfileids` is `repeated fixed64`, so it is eight little-endian bytes per identity and not
        // a varint; the descriptor table records that type, and this line follows it.
        for id in &self.published_file_ids {
            push_fixed64(
                &mut output,
                get_details_request::PUBLISHEDFILEIDS,
                *id,
                limits,
            )?;
        }
        if self.include_tags {
            push_bool(&mut output, get_details_request::INCLUDETAGS, true, limits)?;
        }
        if self.include_votes {
            push_bool(&mut output, get_details_request::INCLUDEVOTES, true, limits)?;
        }
        if let Some(app_id) = self.app_id {
            push_u32(&mut output, get_details_request::APPID, app_id, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                get_details_request::PUBLISHEDFILEIDS => {
                    request.published_file_ids.push(read_fixed64(field)?);
                }
                get_details_request::INCLUDETAGS => request.include_tags = read_bool(field)?,
                get_details_request::INCLUDEVOTES => request.include_votes = read_bool(field)?,
                get_details_request::APPID => request.app_id = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(request)
    }
}

/// One Workshop item as the published-file service reports it, bounded to the fields this SDK consumes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileDetails {
    /// The service's result for this item; `1` is success.
    pub result: u32,
    /// The item's identity.
    pub published_file_id: u64,
    /// The App that created the item, when the service reports it.
    pub creator_app_id: Option<u32>,
    /// The App the item is consumed by, when the service reports it.
    pub consumer_app_id: Option<u32>,
    /// The item's title, when the service reports it.
    pub title: Option<String>,
    /// The item's file name inside its content, when the service reports it.
    pub file_name: Option<String>,
    /// The item's content size in bytes.
    pub file_size: u64,
    /// The item's preview image URL, when the service reports it.
    pub preview_url: Option<String>,
    /// When the item was created, in Unix seconds.
    pub time_created: u32,
    /// The item's visibility.
    pub visibility: u32,
    /// Whether the item is banned.
    pub banned: bool,
    /// How many accounts subscribe to the item.
    pub subscriptions: u32,
    /// How many accounts have favourited the item.
    pub favorited: u32,
}

impl ProtoMessage for PublishedFileDetails {
    const FULL_NAME: &'static str = "PublishedFileDetails";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u32(&mut output, details::RESULT, self.result, limits)?;
        push_u64(
            &mut output,
            details::PUBLISHEDFILEID,
            self.published_file_id,
            limits,
        )?;
        if let Some(app_id) = self.creator_app_id {
            push_u32(&mut output, details::CREATOR_APPID, app_id, limits)?;
        }
        if let Some(app_id) = self.consumer_app_id {
            push_u32(&mut output, details::CONSUMER_APPID, app_id, limits)?;
        }
        if let Some(title) = &self.title {
            push_string(&mut output, details::TITLE, title, limits)?;
        }
        if let Some(file_name) = &self.file_name {
            push_string(&mut output, details::FILENAME, file_name, limits)?;
        }
        if self.file_size != 0 {
            push_u64(&mut output, details::FILE_SIZE, self.file_size, limits)?;
        }
        if let Some(url) = &self.preview_url {
            push_string(&mut output, details::PREVIEW_URL, url, limits)?;
        }
        if self.time_created != 0 {
            push_u32(
                &mut output,
                details::TIME_CREATED,
                self.time_created,
                limits,
            )?;
        }
        if self.visibility != 0 {
            push_u32(&mut output, details::VISIBILITY, self.visibility, limits)?;
        }
        if self.banned {
            push_bool(&mut output, details::BANNED, true, limits)?;
        }
        if self.subscriptions != 0 {
            push_u32(
                &mut output,
                details::SUBSCRIPTIONS,
                self.subscriptions,
                limits,
            )?;
        }
        if self.favorited != 0 {
            push_u32(&mut output, details::FAVORITED, self.favorited, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut item = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                details::RESULT => item.result = read_u32(field)?,
                details::PUBLISHEDFILEID => item.published_file_id = read_u64(field)?,
                details::CREATOR_APPID => item.creator_app_id = Some(read_u32(field)?),
                details::CONSUMER_APPID => item.consumer_app_id = Some(read_u32(field)?),
                details::TITLE => item.title = Some(read_string(field)?),
                details::FILENAME => item.file_name = Some(read_string(field)?),
                details::FILE_SIZE => item.file_size = read_u64(field)?,
                details::PREVIEW_URL => item.preview_url = Some(read_string(field)?),
                details::TIME_CREATED => item.time_created = read_u32(field)?,
                details::VISIBILITY => item.visibility = read_u32(field)?,
                details::BANNED => item.banned = read_bool(field)?,
                details::SUBSCRIPTIONS => item.subscriptions = read_u32(field)?,
                details::FAVORITED => item.favorited = read_u32(field)?,
                // A field this SDK does not consume, or one the service added after the schema was locked.
                _ => {}
            }
        }
        Ok(item)
    }
}

/// `PublishedFile.GetDetails#1`'s response: the items the service reported, in its own order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileGetDetailsResponse {
    /// One entry per item the service answered about.
    pub published_file_details: Vec<PublishedFileDetails>,
}

impl ProtoMessage for PublishedFileGetDetailsResponse {
    const FULL_NAME: &'static str = "CPublishedFile_GetDetails_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.published_file_details.len(), limits)?;
        let mut output = Vec::new();
        for item in &self.published_file_details {
            push_message(
                &mut output,
                get_details_response::PUBLISHEDFILEDETAILS,
                item,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == get_details_response::PUBLISHEDFILEDETAILS {
                response
                    .published_file_details
                    .push(read_nested(field, limits)?);
            }
        }
        Ok(response)
    }
}

/// Reads one length-delimited nested message through its own decoder.
fn read_nested<T: ProtoMessage>(field: Field<'_>, limits: ProtoLimits) -> Result<T, ProtoError> {
    let bytes = read_bytes(field, limits)?;
    T::decode(&bytes, limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ProtoLimits {
        ProtoLimits::default()
    }

    #[test]
    fn the_details_request_writes_a_fixed64_identity_and_a_varint_app() {
        let request = PublishedFileGetDetailsRequest {
            published_file_ids: vec![1_513_497_429],
            include_tags: true,
            include_votes: false,
            app_id: Some(431_960),
        };
        let encoded = request.encode(limits()).expect("encodes");
        // Field 1 is `repeated fixed64`: key `0x09`, then eight little-endian bytes of the identity.
        assert_eq!(
            &encoded[..9],
            &[0x09, 0x55, 0x23, 0x36, 0x5a, 0x00, 0x00, 0x00, 0x00]
        );
        assert_eq!(
            u64::from_le_bytes(encoded[1..9].try_into().unwrap()),
            1_513_497_429
        );
        // Then field 2 `includetags` = 1, and field 14 `appid` as a varint.
        assert_eq!(&encoded[9..11], &[0x10, 0x01]);
        assert_eq!(encoded[11], 0x70);
        assert_eq!(
            PublishedFileGetDetailsRequest::decode(&encoded, limits())
                .expect("decodes")
                .app_id,
            Some(431_960)
        );
        assert_eq!(
            PublishedFileGetDetailsRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
    }

    #[test]
    fn an_item_decodes_the_consumed_fields_and_skips_the_rest() {
        // A response holding one item, then a field number no reading consumes, which must be skipped
        // rather than rejected: the service may add fields after the schema was locked.
        let item = PublishedFileDetails {
            result: 1,
            published_file_id: 1_513_497_429,
            creator_app_id: Some(431_960),
            consumer_app_id: Some(431_960),
            title: Some("A synthetic wallpaper".to_owned()),
            file_name: Some("scene.pkg".to_owned()),
            file_size: 4_194_304,
            preview_url: Some("https://example.invalid/preview.jpg".to_owned()),
            time_created: 1_700_000_000,
            visibility: 0,
            banned: false,
            subscriptions: 12,
            favorited: 3,
        };
        let response = PublishedFileGetDetailsResponse {
            published_file_details: vec![item],
        };
        let body = response.encode(limits()).unwrap();
        assert_eq!(
            PublishedFileGetDetailsResponse::decode(&body, limits()).expect("decodes"),
            response,
            "the codec is stable over its own output"
        );

        // Field 99, varint 7: a number no reading consumes, appended as a service that added a field after
        // the schema was locked would. It must be skipped, not rejected, and must not change the item.
        let mut extended = body.clone();
        push_u32(&mut extended, 99, 7, limits()).unwrap();
        assert_eq!(
            PublishedFileGetDetailsResponse::decode(&extended, limits()).expect("decodes"),
            response
        );
    }

    #[test]
    fn a_truncated_nested_item_is_rejected() {
        let mut body = Vec::new();
        push_message(
            &mut body,
            get_details_response::PUBLISHEDFILEDETAILS,
            &PublishedFileDetails::default(),
            limits(),
        )
        .unwrap();
        body.pop();
        assert!(PublishedFileGetDetailsResponse::decode(&body, limits()).is_err());
    }

    #[test]
    fn field_numbers_come_from_the_generated_descriptor_table() {
        // The codec above is only as trustworthy as this link: these are the generated constants, so a
        // schema change that moved a field would change them and fail this test.
        assert_eq!(get_details_request::PUBLISHEDFILEIDS, 1);
        assert_eq!(get_details_request::APPID, 14);
        assert_eq!(get_details_response::PUBLISHEDFILEDETAILS, 1);
        assert_eq!(details::PUBLISHEDFILEID, 2);
        assert_eq!(details::FILE_SIZE, 8);
        assert_eq!(details::TITLE, 16);
        assert_eq!(details::SUBSCRIPTIONS, 36);
        assert_eq!(details::FAVORITED, 37);
    }
}
