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
    cpublished_file_can_subscribe_request as can_subscribe_request,
    cpublished_file_can_subscribe_response as can_subscribe_response,
    cpublished_file_get_details_request as get_details_request,
    cpublished_file_get_details_response as get_details_response,
    cpublished_file_get_user_files_request as get_user_files_request,
    cpublished_file_get_user_files_response as get_user_files_response,
    cpublished_file_query_files_request as query_files_request,
    cpublished_file_query_files_request_date_range as query_files_request_date_range,
    cpublished_file_query_files_request_tag_group as query_files_request_tag_group,
    cpublished_file_query_files_response as query_files_response,
    cpublished_file_subscribe_request as subscribe_request,
    epublished_file_query_type as query_type, published_file_details as details,
    published_file_details_child as details_child, published_file_details_tag as details_tag,
};
use crate::{
    push_bool, push_fixed64, push_i32, push_message, push_string, push_u32, push_u64, read_bool,
    read_fixed64, read_i32, read_nested, read_string, read_u32, read_u64, repeated_count,
    reserve_repeated, validate_limits, ProtoError, ProtoLimits, ProtoMessage, Reader,
};

/// The `EPublishedFileQueryType` members this SDK maps a seam sort onto.
///
/// Each value is generated from `steam/enums.proto` at the locked commit, so none of them is a hand-copied
/// number. Which member a seam sort maps to is a judgement recorded where the mapping lives, not here.
pub const QUERY_TYPE_RANKED_BY_TEXT_SEARCH: i32 =
    query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYTEXTSEARCH;
/// The service's default vote ranking.
pub const QUERY_TYPE_RANKED_BY_VOTE: i32 = query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYVOTE;
/// The most recently published first.
pub const QUERY_TYPE_RANKED_BY_PUBLICATION_DATE: i32 =
    query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYPUBLICATIONDATE;
/// The most recently updated first.
pub const QUERY_TYPE_RANKED_BY_LAST_UPDATED_DATE: i32 =
    query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYLASTUPDATEDDATE;
/// The most subscribed first.
pub const QUERY_TYPE_RANKED_BY_TOTAL_UNIQUE_SUBSCRIPTIONS: i32 =
    query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYTOTALUNIQUESUBSCRIPTIONS;
/// The service's trend ranking.
pub const QUERY_TYPE_RANKED_BY_TREND: i32 = query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYTREND;
/// The most up-voted first.
pub const QUERY_TYPE_RANKED_BY_VOTES_UP: i32 = query_type::K_PUBLISHEDFILEQUERYTYPE_RANKEDBYVOTESUP;
/// The items the caller's friends favourited, most recently published first.
pub const QUERY_TYPE_FAVORITED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE: i32 =
    query_type::K_PUBLISHEDFILEQUERYTYPE_FAVORITEDBYFRIENDSRANKEDBYPUBLICATIONDATE;
/// The items the caller's friends created, most recently published first.
pub const QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE: i32 =
    query_type::K_PUBLISHEDFILEQUERYTYPE_CREATEDBYFRIENDSRANKEDBYPUBLICATIONDATE;

/// One created/updated window as `QueryFiles` states it, bounded to the two timestamps this SDK sets.
///
/// The schema declares both as `uint32` epoch seconds, so a window travels as two varints rather than as the
/// nested record it is: the record is modelled because that is what the wire carries, and an absent window is
/// not written at all.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileDateRange {
    /// Inclusive start of the window, or `None` for "no lower bound".
    pub start: Option<u32>,
    /// Inclusive end of the window, or `None` for "no upper bound".
    pub end: Option<u32>,
}

impl ProtoMessage for PublishedFileDateRange {
    const FULL_NAME: &'static str = "CPublishedFile_QueryFiles_Request.DateRange";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(start) = self.start {
            push_u32(
                &mut output,
                query_files_request_date_range::TIMESTAMP_START,
                start,
                limits,
            )?;
        }
        if let Some(end) = self.end {
            push_u32(
                &mut output,
                query_files_request_date_range::TIMESTAMP_END,
                end,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut range = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                query_files_request_date_range::TIMESTAMP_START => {
                    range.start = Some(read_u32(field)?)
                }
                query_files_request_date_range::TIMESTAMP_END => range.end = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(range)
    }
}

/// One tag group as `QueryFiles` states it: a list of tags of which an item must carry at least one.
///
/// The schema nests a repeated string inside a record, so a group is a message and not a bare list; a request
/// that names none writes none at all, which is the service's own "no group filter".
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileTagGroup {
    /// The tags this group offers.
    pub tags: Vec<String>,
}

impl ProtoMessage for PublishedFileTagGroup {
    const FULL_NAME: &'static str = "CPublishedFile_QueryFiles_Request.TagGroup";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        repeated_count(self.tags.len(), limits)?;
        for tag in &self.tags {
            push_string(
                &mut output,
                query_files_request_tag_group::TAGS,
                tag,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut group = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == query_files_request_tag_group::TAGS {
                reserve_repeated(&mut group.tags, limits)?;
                group.tags.push(read_string(field)?);
            }
        }
        Ok(group)
    }
}

/// `PublishedFile.GetDetails#1`'s request, bounded to the fields this SDK sets.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileGetDetailsRequest {
    /// The Workshop items to read, in the order the caller asked for them.
    pub published_file_ids: Vec<u64>,
    /// Whether the service should include tag lists.
    pub include_tags: bool,
    /// Whether the service should include each item's child list.
    pub include_children: bool,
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
        if self.include_children {
            push_bool(
                &mut output,
                get_details_request::INCLUDECHILDREN,
                true,
                limits,
            )?;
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
                get_details_request::INCLUDECHILDREN => {
                    request.include_children = read_bool(field)?
                }
                get_details_request::APPID => request.app_id = Some(read_u32(field)?),
                _ => {}
            }
        }
        Ok(request)
    }
}

/// One child of a collection, as the published-file service reports it.
///
/// Only the two fields the seam uses are modelled: the child's identity and the service's own ordering
/// number. The child's `file_type` is not consumed, so it is read as an unknown number and skipped rather
/// than carried as a meaning this build cannot justify.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileChild {
    /// The child item's identity.
    pub published_file_id: u64,
    /// The service's ordering number for this child within its collection.
    pub sort_order: u32,
}

impl ProtoMessage for PublishedFileChild {
    const FULL_NAME: &'static str = "PublishedFileDetails.Child";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        push_u64(
            &mut output,
            details_child::PUBLISHEDFILEID,
            self.published_file_id,
            limits,
        )?;
        push_u32(
            &mut output,
            details_child::SORTORDER,
            self.sort_order,
            limits,
        )?;
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut child = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                // `publishedfileid` is declared `uint64` on this record, so it is a varint here and not the
                // `fixed64` the item's own identity uses on `PublishedFileDetails`.
                details_child::PUBLISHEDFILEID => child.published_file_id = read_u64(field)?,
                details_child::SORTORDER => child.sort_order = read_u32(field)?,
                _ => {}
            }
        }
        Ok(child)
    }
}

/// One tag as `PublishedFileDetails.Tag` states it, bounded to the field this SDK consumes.
///
/// The locked schema nests the text: field 52 of an item is a repeated record whose own field 1 is the tag
/// string, so an item's tag list is a list of records rather than a list of strings.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileTag {
    /// The tag's own text, when the service reports it.
    pub tag: Option<String>,
}

impl ProtoMessage for PublishedFileTag {
    const FULL_NAME: &'static str = "PublishedFileDetails.Tag";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(tag) = &self.tag {
            push_string(&mut output, details_tag::TAG, tag, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut tag = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == details_tag::TAG {
                tag.tag = Some(read_string(field)?);
            }
        }
        Ok(tag)
    }
}

/// One Workshop item as the published-file service reports it, bounded to the fields this SDK consumes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileDetails {
    /// The service's result for this item; `1` is success.
    pub result: u32,
    /// The item's identity.
    pub published_file_id: u64,
    /// The account that created the item, when the service reports it.
    pub creator: Option<u64>,
    /// The App that created the item, when the service reports it.
    pub creator_app_id: Option<u32>,
    /// The App the item is consumed by, when the service reports it.
    pub consumer_app_id: Option<u32>,
    /// The item's title, when the service reports it.
    pub title: Option<String>,
    /// The item's file name inside its content, when the service reports it.
    pub file_name: Option<String>,
    /// The item's description, when the service reports it.
    pub file_description: Option<String>,
    /// The item's content size in bytes.
    pub file_size: u64,
    /// The identity the item's own content publishes, when the service reports one.
    ///
    /// The pinned reference takes this value as the manifest identity of a published-file download, paired
    /// with the Consumer App's Workshop depot, and only asks the App's product info for a branch manifest when
    /// the item stated none - so it is read as an identity here rather than as a name this build interprets.
    pub content_file: u64,
    /// The item's preview image URL, when the service reports it.
    pub preview_url: Option<String>,
    /// When the item was created, in Unix seconds.
    pub time_created: u32,
    /// When the item was last updated, in Unix seconds.
    pub time_updated: u32,
    /// The service's own file-type number for the item.
    ///
    /// The locked schema names this field but not the values it carries. The owner approved reading them
    /// through this SDK's published `WorkshopContentType` vocabulary on 2026-09-25 (the same one-based
    /// numbering a content-type filter and a read share), so the codec still carries the number and the
    /// *mapping* lives in one place: `WorkshopContentType::from_number`, which refuses any number it does
    /// not name.
    pub file_type: u32,
    /// The item's tags, when the service reports them.
    ///
    /// The schema nests each one: this is field 52's record list, whose own field 1 carries the text. Reading
    /// the field as a list of strings instead would hand every consumer the record's own bytes - a value the
    /// Workshop seam refuses as a control-character tag, which is how a live details read reported every tag
    /// absent while the service had sent them.
    pub tags: Vec<PublishedFileTag>,
    /// The item's visibility.
    pub visibility: u32,
    /// Whether the item is banned.
    pub banned: bool,
    /// How many accounts have viewed the item.
    pub views: u32,
    /// How many accounts subscribe to the item.
    pub subscriptions: u32,
    /// How many accounts have favourited the item.
    pub favorited: u32,
    /// The collection's children, in the order the service reported them.
    pub children: Vec<PublishedFileChild>,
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
        if let Some(creator) = self.creator {
            push_fixed64(&mut output, details::CREATOR, creator, limits)?;
        }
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
        if let Some(description) = &self.file_description {
            push_string(&mut output, details::FILE_DESCRIPTION, description, limits)?;
        }
        if self.file_size != 0 {
            push_u64(&mut output, details::FILE_SIZE, self.file_size, limits)?;
        }
        // The descriptor declares this field `fixed64`, so it is eight little-endian bytes and never a varint,
        // which is what lets an identity above `i64::MAX` survive the codec unchanged.
        if self.content_file != 0 {
            push_fixed64(
                &mut output,
                details::HCONTENT_FILE,
                self.content_file,
                limits,
            )?;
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
        if self.time_updated != 0 {
            push_u32(
                &mut output,
                details::TIME_UPDATED,
                self.time_updated,
                limits,
            )?;
        }
        if self.file_type != 0 {
            push_u32(&mut output, details::FILE_TYPE, self.file_type, limits)?;
        }
        repeated_count(self.tags.len(), limits)?;
        for tag in &self.tags {
            push_message(&mut output, details::TAGS, tag, limits)?;
        }
        if self.banned {
            push_bool(&mut output, details::BANNED, true, limits)?;
        }
        if self.views != 0 {
            push_u32(&mut output, details::VIEWS, self.views, limits)?;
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
        repeated_count(self.children.len(), limits)?;
        for child in &self.children {
            push_message(&mut output, details::CHILDREN, child, limits)?;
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
                details::CREATOR => item.creator = Some(read_fixed64(field)?),
                details::CREATOR_APPID => item.creator_app_id = Some(read_u32(field)?),
                details::CONSUMER_APPID => item.consumer_app_id = Some(read_u32(field)?),
                details::TITLE => item.title = Some(read_string(field)?),
                details::FILENAME => item.file_name = Some(read_string(field)?),
                details::FILE_DESCRIPTION => {
                    item.file_description = Some(read_string(field)?);
                }
                details::FILE_SIZE => item.file_size = read_u64(field)?,
                details::HCONTENT_FILE => item.content_file = read_fixed64(field)?,
                details::PREVIEW_URL => item.preview_url = Some(read_string(field)?),
                details::TIME_CREATED => item.time_created = read_u32(field)?,
                details::VISIBILITY => item.visibility = read_u32(field)?,
                details::BANNED => item.banned = read_bool(field)?,
                details::VIEWS => item.views = read_u32(field)?,
                details::SUBSCRIPTIONS => item.subscriptions = read_u32(field)?,
                details::FAVORITED => item.favorited = read_u32(field)?,
                details::TIME_UPDATED => item.time_updated = read_u32(field)?,
                details::FILE_TYPE => item.file_type = read_u32(field)?,
                details::TAGS => {
                    reserve_repeated(&mut item.tags, limits)?;
                    item.tags.push(read_nested(field, limits)?);
                }
                details::CHILDREN => {
                    reserve_repeated(&mut item.children, limits)?;
                    // The service's own order is preserved; the seam orders by `sort_order` when it
                    // projects the list, so a reordering decision lives in one place rather than here.
                    item.children.push(read_nested(field, limits)?);
                }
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

/// Which optional result payload a published-file read asks the service to include.
///
/// The wire carries one boolean per payload, and the numbers differ between `QueryFiles` and
/// `GetUserFiles`, so each request's own encoder writes them from this one shape. A read that asks for
/// nothing gets back little more than item identities - which is what the product saw when its own page rows
/// arrived with no title, preview, tag or count - so the Android product's reads ask for these five, exactly
/// as the calls it replaced did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublishedFileResultFields {
    /// Include each item's tag list.
    pub tags: bool,
    /// Include each item's preview URL.
    pub previews: bool,
    /// Include each item's short description.
    pub short_description: bool,
    /// Include each item's vote data.
    pub vote_data: bool,
    /// Include each item's metadata, which is where the file size and file type travel.
    pub metadata: bool,
}

impl PublishedFileResultFields {
    /// Ask for nothing beyond the fields every read carries.
    pub const NONE: Self = Self {
        tags: false,
        previews: false,
        short_description: false,
        vote_data: false,
        metadata: false,
    };

    /// The five payloads a page row's model is built from.
    pub const PAGE_ROWS: Self = Self {
        tags: true,
        previews: true,
        short_description: true,
        vote_data: true,
        metadata: true,
    };
}

impl Default for PublishedFileResultFields {
    fn default() -> Self {
        Self::NONE
    }
}

/// `PublishedFile.QueryFiles#1`'s request, bounded to the fields this SDK sets.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileQueryFilesRequest {
    /// The ranking the service should apply; [`QUERY_TYPE_RANKED_BY_TEXT_SEARCH`] for a text search.
    pub query_type: i32,
    /// One-based result page.
    pub page: u32,
    /// How many items one page may hold.
    pub num_per_page: u32,
    /// The App that created the Workshop item definitions.
    pub creator_app_id: u32,
    /// The App whose Workshop is queried.
    pub app_id: u32,
    /// The text to search for, when the caller is searching rather than listing.
    pub search_text: Option<String>,
    /// Tags every returned item must carry, when the caller asked for any.
    pub required_tags: Vec<String>,
    /// Tags no returned item may carry, when the caller named any.
    ///
    /// The service's own `excludedtags` field: a product's filter vocabulary has both halves - "must have" and
    /// "must not have" - and only the first can be answered by filtering the page afterwards, because a page
    /// the service already narrowed is the only one whose size the product's paging can trust.
    pub excluded_tags: Vec<String>,
    /// Whether `required_tags` must all match rather than any of them.
    pub match_all_tags: bool,
    /// The trend window in days, when the caller's ranking is a trend. Zero means the service's own window.
    pub days: Option<u32>,
    /// Which language the service should answer text in, or `None` for the service's own default.
    pub language: Option<i32>,
    /// The creation window to restrict the answer to, when the caller named one.
    pub created_range: Option<PublishedFileDateRange>,
    /// Tag groups, of which an item must satisfy at least one tag per group.
    pub tag_groups: Vec<PublishedFileTagGroup>,
    /// Whether each row should include the service's ordinary detail fields.
    pub return_details: bool,
    /// The optional result payloads this read asks the service to include.
    pub result_fields: PublishedFileResultFields,
}

impl ProtoMessage for PublishedFileQueryFilesRequest {
    const FULL_NAME: &'static str = "CPublishedFile_QueryFiles_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.query_type != 0 {
            push_i32(
                &mut output,
                query_files_request::QUERY_TYPE,
                self.query_type,
                limits,
            )?;
        }
        if self.page != 0 {
            push_u32(&mut output, query_files_request::PAGE, self.page, limits)?;
        }
        if self.num_per_page != 0 {
            push_u32(
                &mut output,
                query_files_request::NUMPERPAGE,
                self.num_per_page,
                limits,
            )?;
        }
        if self.creator_app_id != 0 {
            push_u32(
                &mut output,
                query_files_request::CREATOR_APPID,
                self.creator_app_id,
                limits,
            )?;
        }
        if self.app_id != 0 {
            push_u32(&mut output, query_files_request::APPID, self.app_id, limits)?;
        }
        if let Some(text) = &self.search_text {
            push_string(&mut output, query_files_request::SEARCH_TEXT, text, limits)?;
        }
        repeated_count(self.excluded_tags.len(), limits)?;
        for tag in &self.excluded_tags {
            push_string(&mut output, query_files_request::EXCLUDEDTAGS, tag, limits)?;
        }
        repeated_count(self.required_tags.len(), limits)?;
        for tag in &self.required_tags {
            push_string(&mut output, query_files_request::REQUIREDTAGS, tag, limits)?;
        }
        if let Some(days) = self.days.filter(|days| *days != 0) {
            push_u32(&mut output, query_files_request::DAYS, days, limits)?;
        }
        if let Some(language) = self.language.filter(|language| *language != 0) {
            push_i32(&mut output, query_files_request::LANGUAGE, language, limits)?;
        }
        repeated_count(self.tag_groups.len(), limits)?;
        for group in &self.tag_groups {
            push_message(&mut output, query_files_request::TAGGROUPS, group, limits)?;
        }
        if let Some(range) = &self.created_range {
            push_message(
                &mut output,
                query_files_request::DATE_RANGE_CREATED,
                range,
                limits,
            )?;
        }
        if self.match_all_tags {
            push_bool(
                &mut output,
                query_files_request::MATCH_ALL_TAGS,
                true,
                limits,
            )?;
        }
        if self.return_details {
            push_bool(
                &mut output,
                query_files_request::RETURN_DETAILS,
                true,
                limits,
            )?;
        }
        // The five result payloads, each on its own field number in this request's space.
        let fields = self.result_fields;
        if fields.vote_data {
            push_bool(
                &mut output,
                query_files_request::RETURN_VOTE_DATA,
                true,
                limits,
            )?;
        }
        if fields.tags {
            push_bool(&mut output, query_files_request::RETURN_TAGS, true, limits)?;
        }
        if fields.previews {
            push_bool(
                &mut output,
                query_files_request::RETURN_PREVIEWS,
                true,
                limits,
            )?;
        }
        if fields.short_description {
            push_bool(
                &mut output,
                query_files_request::RETURN_SHORT_DESCRIPTION,
                true,
                limits,
            )?;
        }
        if fields.metadata {
            push_bool(
                &mut output,
                query_files_request::RETURN_METADATA,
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
                query_files_request::QUERY_TYPE => request.query_type = read_i32(field)?,
                query_files_request::PAGE => request.page = read_u32(field)?,
                query_files_request::NUMPERPAGE => request.num_per_page = read_u32(field)?,
                query_files_request::CREATOR_APPID => request.creator_app_id = read_u32(field)?,
                query_files_request::APPID => request.app_id = read_u32(field)?,
                query_files_request::SEARCH_TEXT => request.search_text = Some(read_string(field)?),
                query_files_request::EXCLUDEDTAGS => {
                    reserve_repeated(&mut request.excluded_tags, limits)?;
                    request.excluded_tags.push(read_string(field)?);
                }
                query_files_request::REQUIREDTAGS => {
                    reserve_repeated(&mut request.required_tags, limits)?;
                    request.required_tags.push(read_string(field)?);
                }
                query_files_request::MATCH_ALL_TAGS => request.match_all_tags = read_bool(field)?,
                query_files_request::DAYS => request.days = Some(read_u32(field)?),
                query_files_request::LANGUAGE => request.language = Some(read_i32(field)?),
                query_files_request::TAGGROUPS => {
                    reserve_repeated(&mut request.tag_groups, limits)?;
                    request.tag_groups.push(read_nested(field, limits)?);
                }
                query_files_request::DATE_RANGE_CREATED => {
                    request.created_range = Some(read_nested(field, limits)?)
                }
                query_files_request::RETURN_DETAILS => request.return_details = read_bool(field)?,
                query_files_request::RETURN_VOTE_DATA => {
                    request.result_fields.vote_data = read_bool(field)?
                }
                query_files_request::RETURN_TAGS => request.result_fields.tags = read_bool(field)?,
                query_files_request::RETURN_PREVIEWS => {
                    request.result_fields.previews = read_bool(field)?
                }
                query_files_request::RETURN_SHORT_DESCRIPTION => {
                    request.result_fields.short_description = read_bool(field)?
                }
                query_files_request::RETURN_METADATA => {
                    request.result_fields.metadata = read_bool(field)?
                }
                _ => {}
            }
        }
        Ok(request)
    }
}

/// `PublishedFile.QueryFiles#1`'s response: how many items matched and the page that came back.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileQueryFilesResponse {
    /// How many items the query matched in total.
    pub total: u32,
    /// The page the service returned.
    pub published_file_details: Vec<PublishedFileDetails>,
    /// The cursor for the next page, when the service offered one.
    pub next_cursor: Option<String>,
}

impl ProtoMessage for PublishedFileQueryFilesResponse {
    const FULL_NAME: &'static str = "CPublishedFile_QueryFiles_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.published_file_details.len(), limits)?;
        let mut output = Vec::new();
        if self.total != 0 {
            push_u32(&mut output, query_files_response::TOTAL, self.total, limits)?;
        }
        for item in &self.published_file_details {
            push_message(
                &mut output,
                query_files_response::PUBLISHEDFILEDETAILS,
                item,
                limits,
            )?;
        }
        if let Some(cursor) = &self.next_cursor {
            push_string(
                &mut output,
                query_files_response::NEXT_CURSOR,
                cursor,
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
                query_files_response::TOTAL => response.total = read_u32(field)?,
                query_files_response::PUBLISHEDFILEDETAILS => {
                    reserve_repeated(&mut response.published_file_details, limits)?;
                    response
                        .published_file_details
                        .push(read_nested(field, limits)?);
                }
                query_files_response::NEXT_CURSOR => {
                    response.next_cursor = Some(read_string(field)?);
                }
                _ => {}
            }
        }
        Ok(response)
    }
}

/// `PublishedFile.Subscribe#1` and `PublishedFile.Unsubscribe#1`'s request.
///
/// The two methods take the same body; which one is called decides the direction, so nothing in this request
/// says whether the caller is subscribing or unsubscribing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileSubscribeRequest {
    /// The item being subscribed to or unsubscribed from.
    pub published_file_id: u64,
    /// Which of the account's lists the change is about, or `None` for the service's own default.
    ///
    /// The field is not named by the schema's own comments; it is the same `listtype` vocabulary the
    /// subscription-list read uses, where `1` is the subscription list and `2` the favourites list.
    pub list_type: Option<u32>,
    /// Whether the service should notify the client of the change.
    pub notify_client: bool,
}

impl ProtoMessage for PublishedFileSubscribeRequest {
    const FULL_NAME: &'static str = "CPublishedFile_Subscribe_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.published_file_id != 0 {
            push_u64(
                &mut output,
                subscribe_request::PUBLISHEDFILEID,
                self.published_file_id,
                limits,
            )?;
        }
        if let Some(list_type) = self.list_type {
            push_u32(&mut output, subscribe_request::LIST_TYPE, list_type, limits)?;
        }
        if self.notify_client {
            push_bool(&mut output, subscribe_request::NOTIFY_CLIENT, true, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                subscribe_request::PUBLISHEDFILEID => request.published_file_id = read_u64(field)?,
                subscribe_request::LIST_TYPE => request.list_type = Some(read_u32(field)?),
                subscribe_request::NOTIFY_CLIENT => request.notify_client = read_bool(field)?,
                _ => {}
            }
        }
        Ok(request)
    }
}

/// The `type` selector a `PublishedFile.GetUserFiles#1` read sends.
///
/// The locked schema names the field (`type`, number 6) but not its accepted string vocabulary. These values
/// are the ones the approved development route records for the supported account-collection lists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublishedFileUserFilesType {
    /// The account's own published files.
    Published,
    /// The account's favourited files.
    Favorited,
    /// The account's subscriptions.
    Subscribed,
}

impl PublishedFileUserFilesType {
    /// The `type` string the service expects for this selection.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Published => "myfiles",
            Self::Favorited => "myfavorites",
            Self::Subscribed => "mysubscriptions",
        }
    }
}

/// Explicit personal-list ordering. Valve documents these Workshop `sortmethod` strings at
/// <https://partner.steamgames.com/doc/api/ISteamUGC#EUserUGCListSortOrder>.
/// This vocabulary alone does not prove that `myfavorites` interprets `subscriptiondate` as favorite time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublishedFileUserFilesSort {
    RelationshipDateDescending,
    TitleAscending,
    LastUpdatedDescending,
    CreationDateDescending,
}

impl PublishedFileUserFilesSort {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RelationshipDateDescending => "subscriptiondate",
            Self::TitleAscending => "alpha",
            Self::LastUpdatedDescending => "lastupdated",
            Self::CreationDateDescending => "newestfirst",
        }
    }
}

/// `PublishedFile.GetUserFiles#1`'s request, bounded to the fields this SDK sets.
///
/// `sortmethod` uses field 7 from the locked schema. `None` preserves the service's default
/// (`lastupdated`). The optional explicit values follow Valve's documented `EUserUGCListSortOrder`
/// workshop-page strings; see [`PublishedFileUserFilesSort`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileGetUserFilesRequest {
    /// The account whose files are requested.
    pub steam_id: u64,
    /// The App whose Workshop is queried, or zero for the service's own scope.
    pub app_id: u32,
    /// One-based page of results.
    pub page: u32,
    /// How many items one page may hold.
    pub num_per_page: u32,
    /// The `type` selector, one of the strings [`PublishedFileUserFilesType`] names, or `None` for the
    /// service's documented default (`myfiles`).
    pub user_files_type: Option<String>,
    /// Explicit server ordering, or `None` to leave field 7 absent for legacy callers.
    pub sort_method: Option<String>,
    /// The optional result payloads this read asks the service to include. This request's own field numbers
    /// differ from `QueryFiles`, so [`PublishedFileResultFields`] is written here through
    /// `get_user_files_request`.
    pub result_fields: PublishedFileResultFields,
}

impl ProtoMessage for PublishedFileGetUserFilesRequest {
    const FULL_NAME: &'static str = "CPublishedFile_GetUserFiles_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.steam_id != 0 {
            push_fixed64(
                &mut output,
                get_user_files_request::STEAMID,
                self.steam_id,
                limits,
            )?;
        }
        if self.app_id != 0 {
            push_u32(
                &mut output,
                get_user_files_request::APPID,
                self.app_id,
                limits,
            )?;
        }
        if self.page != 0 {
            push_u32(&mut output, get_user_files_request::PAGE, self.page, limits)?;
        }
        if self.num_per_page != 0 {
            push_u32(
                &mut output,
                get_user_files_request::NUMPERPAGE,
                self.num_per_page,
                limits,
            )?;
        }
        if let Some(user_files_type) = &self.user_files_type {
            push_string(
                &mut output,
                get_user_files_request::TYPE,
                user_files_type,
                limits,
            )?;
        }
        if let Some(sort_method) = &self.sort_method {
            push_string(
                &mut output,
                get_user_files_request::SORTMETHOD,
                sort_method,
                limits,
            )?;
        }
        // The same five payloads as the search, on this request's own field numbers.
        let fields = self.result_fields;
        if fields.vote_data {
            push_bool(
                &mut output,
                get_user_files_request::RETURN_VOTE_DATA,
                true,
                limits,
            )?;
        }
        if fields.tags {
            push_bool(
                &mut output,
                get_user_files_request::RETURN_TAGS,
                true,
                limits,
            )?;
        }
        if fields.previews {
            push_bool(
                &mut output,
                get_user_files_request::RETURN_PREVIEWS,
                true,
                limits,
            )?;
        }
        if fields.short_description {
            push_bool(
                &mut output,
                get_user_files_request::RETURN_SHORT_DESCRIPTION,
                true,
                limits,
            )?;
        }
        if fields.metadata {
            push_bool(
                &mut output,
                get_user_files_request::RETURN_METADATA,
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
                get_user_files_request::STEAMID => request.steam_id = read_fixed64(field)?,
                get_user_files_request::APPID => request.app_id = read_u32(field)?,
                get_user_files_request::PAGE => request.page = read_u32(field)?,
                get_user_files_request::NUMPERPAGE => request.num_per_page = read_u32(field)?,
                get_user_files_request::SORTMETHOD => {
                    request.sort_method = Some(read_string(field)?)
                }
                get_user_files_request::TYPE => {
                    request.user_files_type = Some(read_string(field)?);
                }
                get_user_files_request::RETURN_VOTE_DATA => {
                    request.result_fields.vote_data = read_bool(field)?
                }
                get_user_files_request::RETURN_TAGS => {
                    request.result_fields.tags = read_bool(field)?
                }
                get_user_files_request::RETURN_PREVIEWS => {
                    request.result_fields.previews = read_bool(field)?
                }
                get_user_files_request::RETURN_SHORT_DESCRIPTION => {
                    request.result_fields.short_description = read_bool(field)?
                }
                get_user_files_request::RETURN_METADATA => {
                    request.result_fields.metadata = read_bool(field)?
                }
                _ => {}
            }
        }
        Ok(request)
    }
}

/// `PublishedFile.GetUserFiles#1`'s response: how many files the account has and the page that came back.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileGetUserFilesResponse {
    /// How many files the query matched in total.
    pub total: u32,
    /// The index the service started this page at.
    pub start_index: u32,
    /// The page the service returned.
    pub published_file_details: Vec<PublishedFileDetails>,
}

impl ProtoMessage for PublishedFileGetUserFilesResponse {
    const FULL_NAME: &'static str = "CPublishedFile_GetUserFiles_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.published_file_details.len(), limits)?;
        let mut output = Vec::new();
        if self.total != 0 {
            push_u32(
                &mut output,
                get_user_files_response::TOTAL,
                self.total,
                limits,
            )?;
        }
        if self.start_index != 0 {
            push_u32(
                &mut output,
                get_user_files_response::STARTINDEX,
                self.start_index,
                limits,
            )?;
        }
        for item in &self.published_file_details {
            push_message(
                &mut output,
                get_user_files_response::PUBLISHEDFILEDETAILS,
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
            match field.number {
                get_user_files_response::TOTAL => response.total = read_u32(field)?,
                get_user_files_response::STARTINDEX => response.start_index = read_u32(field)?,
                get_user_files_response::PUBLISHEDFILEDETAILS => {
                    reserve_repeated(&mut response.published_file_details, limits)?;
                    response
                        .published_file_details
                        .push(read_nested(field, limits)?);
                }
                _ => {}
            }
        }
        Ok(response)
    }
}

/// `PublishedFile.CanSubscribe#1`'s request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileCanSubscribeRequest {
    /// The item the caller is about to offer a subscribe action for.
    pub published_file_id: u64,
}

impl ProtoMessage for PublishedFileCanSubscribeRequest {
    const FULL_NAME: &'static str = "CPublishedFile_CanSubscribe_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.published_file_id != 0 {
            push_u64(
                &mut output,
                can_subscribe_request::PUBLISHEDFILEID,
                self.published_file_id,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == can_subscribe_request::PUBLISHEDFILEID {
                request.published_file_id = read_u64(field)?;
            }
        }
        Ok(request)
    }
}

/// `PublishedFile.CanSubscribe#1`'s response: whether the service would accept a subscription.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileCanSubscribeResponse {
    /// Whether the account may subscribe to the item.
    pub can_subscribe: bool,
}

impl ProtoMessage for PublishedFileCanSubscribeResponse {
    const FULL_NAME: &'static str = "CPublishedFile_CanSubscribe_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if self.can_subscribe {
            push_bool(
                &mut output,
                can_subscribe_response::CAN_SUBSCRIBE,
                true,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == can_subscribe_response::CAN_SUBSCRIBE {
                response.can_subscribe = read_bool(field)?;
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
    fn the_details_request_writes_a_fixed64_identity_and_a_varint_app() {
        let request = PublishedFileGetDetailsRequest {
            published_file_ids: vec![1_513_497_429],
            include_tags: true,
            include_children: false,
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
    fn the_details_request_asks_for_children_and_an_item_carries_views_and_children() {
        // The request writes `includechildren` as field 4, beside `includeadditionalpreviews` at 3, which
        // this seam does not set.
        let request = PublishedFileGetDetailsRequest {
            published_file_ids: vec![1_513_497_429],
            include_children: true,
            ..PublishedFileGetDetailsRequest::default()
        };
        let encoded = request.encode(limits()).expect("encodes");
        assert_eq!(&encoded[9..11], &[0x20, 0x01]);
        assert_eq!(
            PublishedFileGetDetailsRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );

        // `views` is field 42 and `children` field 53, and the children keep the service's own order: the
        // seam is what orders them by `sortorder`, so a reordering decision is not hidden in the codec.
        let item = PublishedFileDetails {
            result: 1,
            published_file_id: 1_513_497_429,
            // Above `i64::MAX`, because the descriptor declares this field `fixed64` and a real content
            // identity is unsigned: the codec must carry the whole value rather than a sign-extended one.
            content_file: 18_000_000_000_000_000_001,
            views: 4_242,
            children: vec![
                PublishedFileChild {
                    published_file_id: 1_513_497_430,
                    sort_order: 7,
                },
                PublishedFileChild {
                    published_file_id: 1_513_497_431,
                    sort_order: 2,
                },
            ],
            ..PublishedFileDetails::default()
        };
        let body = item.encode(limits()).expect("encodes");
        let decoded = PublishedFileDetails::decode(&body, limits()).expect("decodes");
        assert_eq!(decoded.views, 4_242);
        assert_eq!(decoded.content_file, item.content_file);
        assert_eq!(decoded.children, item.children);
        assert_eq!(
            decoded
                .children
                .iter()
                .map(|child| child.published_file_id)
                .collect::<Vec<_>>(),
            vec![1_513_497_430, 1_513_497_431],
            "the codec preserves the service's own child order"
        );

        // The child record's `publishedfileid` is declared `uint64`, so its key is the varint wire type
        // `0x08` and not the `fixed64` `0x09` the item's own identity uses.
        let child = PublishedFileChild {
            published_file_id: 1_513_497_429,
            sort_order: 2,
        };
        let encoded = child.encode(limits()).expect("encodes");
        assert_eq!(encoded[0], 0x08);
        assert_eq!(&encoded[encoded.len() - 2..], &[0x10, 0x02]);
    }

    #[test]
    fn an_item_decodes_the_consumed_fields_and_skips_the_rest() {
        // A response holding one item, then a field number no reading consumes, which must be skipped
        // rather than rejected: the service may add fields after the schema was locked.
        let item = PublishedFileDetails {
            result: 1,
            published_file_id: 1_513_497_429,
            creator: Some(76_561_197_999_999_999),
            creator_app_id: Some(431_960),
            consumer_app_id: Some(431_960),
            title: Some("A synthetic wallpaper".to_owned()),
            file_name: Some("scene.pkg".to_owned()),
            file_description: Some("A synthetic description".to_owned()),
            file_size: 4_194_304,
            content_file: 18_000_000_000_000_000_001,
            preview_url: Some("https://example.invalid/preview.jpg".to_owned()),
            time_created: 1_700_000_000,
            time_updated: 1_700_000_100,
            file_type: 9,
            tags: vec![
                PublishedFileTag {
                    tag: Some("Synthetic".to_owned()),
                },
                PublishedFileTag {
                    tag: Some("Scene".to_owned()),
                },
            ],
            visibility: 0,
            banned: false,
            views: 4_242,
            subscriptions: 12,
            favorited: 3,
            children: vec![
                PublishedFileChild {
                    published_file_id: 1_513_497_430,
                    sort_order: 1,
                },
                PublishedFileChild {
                    published_file_id: 1_513_497_431,
                    sort_order: 0,
                },
            ],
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
    fn the_query_request_round_trips_with_generated_field_numbers() {
        let request = PublishedFileQueryFilesRequest {
            query_type: QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
            page: 1,
            num_per_page: 12,
            creator_app_id: 431_960,
            app_id: 431_960,
            search_text: Some("synthetic search text".to_owned()),
            required_tags: vec!["Synthetic".to_owned()],
            excluded_tags: vec!["Preset".to_owned()],
            days: Some(7),
            language: Some(6),
            created_range: Some(PublishedFileDateRange {
                start: Some(1_600_000_000),
                end: Some(1_700_000_000),
            }),
            tag_groups: vec![PublishedFileTagGroup {
                tags: vec!["Scene".to_owned(), "Video".to_owned()],
            }],
            match_all_tags: true,
            return_details: true,
            result_fields: PublishedFileResultFields::PAGE_ROWS,
        };
        let encoded = request.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileQueryFilesRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
        // The result payloads travel on this request's own field numbers, and a request that asks for
        // nothing writes none of them: the two spaces are distinct, so a number from the other one would be
        // a different field entirely. These numbers are past 15, so their keys are two-byte varints.
        assert_eq!(query_files_request::REQUIREDTAGS, 6);
        assert_eq!(query_files_request::EXCLUDEDTAGS, 7);
        assert_eq!(query_files_request::MATCH_ALL_TAGS, 8);
        assert_eq!(query_files_request::DAYS, 14);
        assert_eq!(query_files_request::LANGUAGE, 33);
        assert_eq!(query_files_request::DATE_RANGE_CREATED, 44);
        assert_eq!(query_files_request::TAGGROUPS, 42);
        assert_eq!(query_files_request_tag_group::TAGS, 1);
        assert_eq!(query_files_request_date_range::TIMESTAMP_START, 1);
        assert_eq!(query_files_request_date_range::TIMESTAMP_END, 2);
        assert_eq!(query_files_request::RETURN_VOTE_DATA, 17);
        assert_eq!(query_files_request::RETURN_TAGS, 18);
        assert_eq!(query_files_request::RETURN_PREVIEWS, 20);
        assert_eq!(query_files_request::RETURN_SHORT_DESCRIPTION, 22);
        assert_eq!(query_files_request::RETURN_METADATA, 32);
        let asked = |number: u32| -> Vec<u8> {
            let mut key = number << 3;
            let mut bytes = Vec::new();
            while key >= 0x80 {
                bytes.push((key as u8 & 0x7f) | 0x80);
                key >>= 7;
            }
            bytes.push(key as u8);
            bytes.push(1);
            bytes
        };
        let contains =
            |haystack: &[u8], needle: &[u8]| haystack.windows(needle.len()).any(|w| w == needle);
        for number in [17_u32, 18, 20, 22, 32] {
            assert!(
                contains(&encoded, &asked(number)),
                "field {number} should be asked for"
            );
        }
        // The exclusion list travels on its own field, so a request that names one is not a request that
        // merely asks for fewer tags.
        assert!(
            contains(&encoded, b"Preset"),
            "an excluded tag must reach the wire"
        );
        let quiet = PublishedFileQueryFilesRequest {
            result_fields: PublishedFileResultFields::NONE,
            ..request.clone()
        };
        let quiet_encoded = quiet.encode(limits()).expect("encodes");
        for number in [17_u32, 18, 20, 22, 32] {
            assert!(
                !contains(&quiet_encoded, &asked(number)),
                "field {number} should not be asked for"
            );
        }
        // The query type is the generated member, not a number written here.
        assert_eq!(QUERY_TYPE_RANKED_BY_TEXT_SEARCH, 12);
        assert_eq!(query_files_request::SEARCH_TEXT, 11);
    }

    #[test]
    fn the_query_response_bounds_the_page_it_accepts() {
        let response = PublishedFileQueryFilesResponse {
            total: 1_234,
            published_file_details: vec![PublishedFileDetails {
                result: 1,
                published_file_id: 1_513_497_429,
                title: Some("A synthetic wallpaper".to_owned()),
                ..PublishedFileDetails::default()
            }],
            next_cursor: Some("synthetic-cursor".to_owned()),
        };
        let encoded = response.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileQueryFilesResponse::decode(&encoded, limits()).expect("decodes"),
            response
        );

        // A page larger than the configured ceiling is refused rather than allocated.
        let tight = ProtoLimits {
            max_repeated_items: 1,
            ..limits()
        };
        let two_items = PublishedFileQueryFilesResponse {
            total: 2,
            published_file_details: vec![
                PublishedFileDetails::default(),
                PublishedFileDetails::default(),
            ],
            next_cursor: None,
        };
        assert!(two_items.encode(tight).is_err());
        let mut body = Vec::new();
        push_message(
            &mut body,
            query_files_response::PUBLISHEDFILEDETAILS,
            &PublishedFileDetails::default(),
            limits(),
        )
        .unwrap();
        push_message(
            &mut body,
            query_files_response::PUBLISHEDFILEDETAILS,
            &PublishedFileDetails::default(),
            limits(),
        )
        .unwrap();
        assert!(PublishedFileQueryFilesResponse::decode(&body, tight).is_err());
    }

    #[test]
    fn the_subscribe_request_round_trips_without_stating_a_direction() {
        let request = PublishedFileSubscribeRequest {
            published_file_id: 1_513_497_429,
            list_type: None,
            notify_client: true,
        };
        let encoded = request.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileSubscribeRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
        // The two methods share this body, so nothing here names a direction.
        assert_eq!(subscribe_request::PUBLISHEDFILEID, 1);
        assert_eq!(subscribe_request::NOTIFY_CLIENT, 4);
        assert_eq!(subscribe_request::LIST_TYPE, 2);
        assert!(!encoded.contains(&0x10));
    }

    #[test]
    fn the_user_files_pair_round_trips_and_carries_only_the_named_type_selector() {
        let request = PublishedFileGetUserFilesRequest {
            steam_id: 76_561_197_999_999_999,
            app_id: 431_960,
            page: 1,
            num_per_page: 8,
            user_files_type: Some(PublishedFileUserFilesType::Favorited.as_str().to_owned()),
            sort_method: None,
            result_fields: PublishedFileResultFields::PAGE_ROWS,
        };
        let encoded = request.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileGetUserFilesRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
        // Field 6 `type` is a length-delimited string: its key is `(6 << 3) | 2` = `0x32`, and the value is
        // the selector the caller named. Legacy requests keep field 7 absent.
        assert_eq!(get_user_files_request::TYPE, 6);
        assert_eq!(get_user_files_request::SORTMETHOD, 7);
        assert_eq!(
            PublishedFileUserFilesType::Published.as_str(),
            "myfiles",
            "the schema's own default for field 6"
        );
        assert_eq!(
            PublishedFileUserFilesType::Favorited.as_str(),
            "myfavorites"
        );
        assert_eq!(
            PublishedFileUserFilesType::Subscribed.as_str(),
            "mysubscriptions"
        );
        assert_eq!(encoded[0], 0x09);
        let selector_key = encoded
            .windows(2)
            .position(|pair| pair == [0x32_u8, 11].as_slice())
            .expect("field 6 key and length");
        assert_eq!(
            &encoded[selector_key + 2..selector_key + 13],
            b"myfavorites"
        );
        assert!(!encoded.contains(&0x3a));

        // Omitting the selector leaves field 6 unwritten too, so the service's own `myfiles` default applies.
        let defaulted = PublishedFileGetUserFilesRequest {
            user_files_type: None,
            ..request
        };
        let encoded = defaulted.encode(limits()).expect("encodes");
        assert!(!encoded.contains(&0x32));
        assert_eq!(
            PublishedFileGetUserFilesRequest::decode(&encoded, limits()).expect("decodes"),
            defaulted
        );

        let response = PublishedFileGetUserFilesResponse {
            total: 3,
            start_index: 8,
            published_file_details: vec![PublishedFileDetails {
                result: 1,
                published_file_id: 1_513_497_429,
                title: Some("A synthetic wallpaper".to_owned()),
                ..PublishedFileDetails::default()
            }],
        };
        let encoded = response.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileGetUserFilesResponse::decode(&encoded, limits()).expect("decodes"),
            response
        );
    }

    #[test]
    fn explicit_user_file_sort_encodes_exact_field_seven_and_preserves_defaults() {
        for (sort, text) in [
            (
                PublishedFileUserFilesSort::RelationshipDateDescending,
                "subscriptiondate",
            ),
            (PublishedFileUserFilesSort::TitleAscending, "alpha"),
            (
                PublishedFileUserFilesSort::LastUpdatedDescending,
                "lastupdated",
            ),
            (
                PublishedFileUserFilesSort::CreationDateDescending,
                "newestfirst",
            ),
        ] {
            assert_eq!(sort.as_str(), text);
            let request = PublishedFileGetUserFilesRequest {
                sort_method: Some(sort.as_str().to_owned()),
                ..Default::default()
            };
            let encoded = request.encode(limits()).expect("encode");
            let mut expected = vec![0x3a, text.len() as u8];
            expected.extend_from_slice(text.as_bytes());
            assert_eq!(encoded, expected);
            assert_eq!(
                PublishedFileGetUserFilesRequest::decode(&encoded, limits()).expect("decode"),
                request
            );
        }
        assert!(PublishedFileGetUserFilesRequest::default()
            .encode(limits())
            .expect("default")
            .is_empty());
        assert!(PublishedFileGetUserFilesRequest {
            sort_method: Some("long".repeat(100)),
            ..Default::default()
        }
        .encode(ProtoLimits {
            max_field_bytes: 8,
            ..limits()
        })
        .is_err());
    }

    #[test]
    fn personal_selectors_differ_in_nothing_but_the_selector() {
        // With every other field equal, the encoded bodies differ only inside field 6's value.
        let request = PublishedFileGetUserFilesRequest {
            steam_id: 76_561_197_999_999_999,
            app_id: 431_960,
            page: 1,
            num_per_page: 1,
            user_files_type: None,
            sort_method: None,
            result_fields: PublishedFileResultFields::PAGE_ROWS,
        };
        let encode = |selector: &str| {
            let request = PublishedFileGetUserFilesRequest {
                user_files_type: Some(selector.to_owned()),
                ..request.clone()
            };
            request.encode(limits()).expect("encodes")
        };
        let favorites = encode(PublishedFileUserFilesType::Favorited.as_str());
        let subscriptions = encode(PublishedFileUserFilesType::Subscribed.as_str());

        // Field 6 key and length, then the selector itself, which is all the three bodies may differ in.
        let body_without_selector = |body: &Vec<u8>| {
            let mut decoded =
                PublishedFileGetUserFilesRequest::decode(body, limits()).expect("decodes");
            decoded.user_files_type = None;
            decoded.encode(limits()).expect("encodes")
        };
        assert_eq!(
            body_without_selector(&favorites),
            body_without_selector(&subscriptions)
        );
    }

    #[test]
    fn the_can_subscribe_pair_round_trips() {
        let request = PublishedFileCanSubscribeRequest {
            published_file_id: 1_513_497_429,
        };
        let encoded = request.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileCanSubscribeRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
        for can_subscribe in [true, false] {
            let response = PublishedFileCanSubscribeResponse { can_subscribe };
            let encoded = response.encode(limits()).expect("encodes");
            assert_eq!(
                PublishedFileCanSubscribeResponse::decode(&encoded, limits()).expect("decodes"),
                response
            );
        }
    }

    #[test]
    fn field_numbers_come_from_the_generated_descriptor_table() {
        // The codec above is only as trustworthy as this link: these are the generated constants, so a
        // schema change that moved a field would change them and fail this test.
        assert_eq!(get_details_request::PUBLISHEDFILEIDS, 1);
        assert_eq!(get_details_request::INCLUDEADDITIONALPREVIEWS, 3);
        assert_eq!(get_details_request::INCLUDECHILDREN, 4);
        assert_eq!(get_details_request::APPID, 14);
        assert_eq!(get_details_response::PUBLISHEDFILEDETAILS, 1);
        assert_eq!(details::PUBLISHEDFILEID, 2);
        assert_eq!(details::FILE_SIZE, 8);
        // The item's own content identity is field 14 and declared `fixed64`, which is why the codec reads it
        // with `read_fixed64` rather than a varint reader.
        assert_eq!(details::HCONTENT_FILE, 14);
        assert_eq!(details::TITLE, 16);
        assert_eq!(details::SUBSCRIPTIONS, 36);
        assert_eq!(details::FAVORITED, 37);
        assert_eq!(details::VIEWS, 42);
        assert_eq!(details::CHILDREN, 53);
        assert_eq!(details_child::PUBLISHEDFILEID, 1);
        assert_eq!(details_child::SORTORDER, 2);
        assert_eq!(details_child::FILE_TYPE, 3);
        // The item's tag list is field 52, and each element is its own record whose text is that record's
        // field 1 - not a bare string on the item.
        assert_eq!(details::TAGS, 52);
        assert_eq!(details_tag::TAG, 1);
        assert_eq!(details_tag::ADMINONLY, 2);
        assert_eq!(details_tag::DISPLAY_NAME, 3);
        // The three rankings the seam completes map to generated members, never to written numbers.
        assert_eq!(QUERY_TYPE_RANKED_BY_VOTES_UP, 11);
        assert_eq!(
            QUERY_TYPE_FAVORITED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE,
            4
        );
        assert_eq!(QUERY_TYPE_CREATED_BY_FRIENDS_RANKED_BY_PUBLICATION_DATE, 5);
    }

    /// The item's tag list is a list of records, and the wire form is pinned to the bytes a service sends
    /// rather than to this codec's own output.
    ///
    /// Reading field 52 as a bare string - which this codec did - hands every consumer the nested record's own
    /// bytes (`\n\u{5}Scene` for `Tag { tag: "Scene" }`), and the Workshop seam refuses a control character as
    /// a tag, so the whole list collapsed to "absent" while the service had sent it. A live details read
    /// reports exactly that: `SC_WORKSHOP_FACADE ... tags_present=false`.
    #[test]
    fn a_tag_travels_as_its_own_record_and_carries_its_text() {
        let tag = PublishedFileTag {
            tag: Some("Scene".to_owned()),
        };
        let mut wire = Vec::new();
        push_message(&mut wire, details::TAGS, &tag, limits()).expect("wire");
        // Field 52, length-delimited: key `(52 << 3) | 2` = 418 = `0xa2 0x03`, length 7, then the record's
        // own field 1 (`0x0a`), length 5, and the text.
        assert_eq!(
            wire,
            vec![0xa2, 0x03, 0x07, 0x0a, 0x05, b'S', b'c', b'e', b'n', b'e']
        );
        let item = PublishedFileDetails {
            published_file_id: 1_513_497_429,
            tags: vec![
                tag,
                PublishedFileTag {
                    tag: Some("Video".to_owned()),
                },
            ],
            ..PublishedFileDetails::default()
        };
        let encoded = item.encode(limits()).expect("encodes");
        assert_eq!(
            PublishedFileDetails::decode(&encoded, limits()).expect("decodes"),
            item
        );

        // The text is what a consumer sees, and a record without one reads as absent rather than as an empty
        // string that could be mistaken for a tag.
        let bare = PublishedFileTag { tag: None };
        let encoded = bare.encode(limits()).expect("encodes");
        assert!(encoded.is_empty());
        assert_eq!(
            PublishedFileTag::decode(&encoded, limits()).expect("decodes"),
            bare
        );
    }
}
