use crate::{RetryAdvice, WorkshopError, WorkshopErrorCode, WorkshopResult};
use sc_types::{AppId, ManifestId, Utf8Text, WorkshopId};

/// Hard maximum for items or comments returned by one request.
pub const MAX_PAGE_SIZE: u64 = 100;
/// Hard maximum for item identities accepted by one details request.
///
/// This matches the existing page ceiling and bounds both provider response work and binding allocations.
pub const MAX_DETAILS_ITEMS: usize = 16;

/// One position in a multi-item details response.
///
/// The input identity is retained even when that item failed, so callers can handle partial service answers
/// without correlating by response order or losing duplicate input positions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopDetailsItem {
    pub item_id: WorkshopId,
    pub result: WorkshopResult<Sourced<WorkshopDetail>>,
}
/// Hard maximum for query text accepted at the provider boundary.
pub const MAX_QUERY_BYTES: usize = 512;
/// Hard maximum for tags in one query.
pub const MAX_QUERY_TAGS: usize = 64;
/// Hard maximum for one tag in UTF-8 bytes.
pub const MAX_TAG_BYTES: usize = 128;

/// Hard maximum for a comment body in UTF-8 bytes.
///
/// The locked schema names no bound, so this is this SDK's own ceiling rather than a service limit: it keeps a
/// caller-supplied body from being an unbounded allocation on the wire.
pub const MAX_COMMENT_BYTES: usize = 4_096;

/// Stable account identity used for author and personal-content routing.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AccountId(u64);

impl AccountId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

/// Logical data source used by a provider without exposing transport details.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DataSource {
    WebApi,
    Community,
    UnifiedMessages,
    Synthetic,
}

/// Workshop operations independently advertised by a provider.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WorkshopCapability {
    Details,
    Search,
    AuthorItems,
    PersonalItems,
    Comments,
    Subscribe,
    Favorite,
    PostComment,
}

/// Authentication or ownership required by an operation or unavailable field.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AuthorizationRequirement {
    None,
    SignedIn,
    AccountOwner,
    ItemAuthor,
}

/// One source's support for an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapabilityDescriptor {
    pub capability: WorkshopCapability,
    pub available: bool,
    pub authorization: AuthorizationRequirement,
}

/// Provider capability matrix grouped by logical data source.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CapabilityReport {
    pub sources: Vec<SourceCapabilities>,
}

impl CapabilityReport {
    /// Returns whether any source advertises the requested operation.
    pub fn supports(&self, capability: WorkshopCapability) -> bool {
        self.sources.iter().any(|source| {
            source
                .capabilities
                .iter()
                .any(|descriptor| descriptor.capability == capability && descriptor.available)
        })
    }

    /// Returns the least restrictive advertised authorization requirement.
    pub fn authorization_for(
        &self,
        capability: WorkshopCapability,
    ) -> Option<AuthorizationRequirement> {
        self.sources
            .iter()
            .flat_map(|source| source.capabilities.iter())
            .filter(|descriptor| descriptor.capability == capability && descriptor.available)
            .map(|descriptor| descriptor.authorization)
            .min_by_key(|requirement| match requirement {
                AuthorizationRequirement::None => 0,
                AuthorizationRequirement::SignedIn => 1,
                AuthorizationRequirement::AccountOwner => 2,
                AuthorizationRequirement::ItemAuthor => 3,
            })
    }
}

/// Capabilities offered by one source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceCapabilities {
    pub source: DataSource,
    pub capabilities: Vec<CapabilityDescriptor>,
}

/// Why the preferred source could not fully satisfy a response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DegradationReason {
    PreferredSourceUnavailable,
    CapabilityUnavailable,
    FieldUnavailable,
    AuthorizationMissing,
    RateLimited,
}

/// One source fallback or partial-result event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Degradation {
    pub source: DataSource,
    pub reason: DegradationReason,
}

/// Source selection and any explicit degradation for an operation result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReport {
    pub source: DataSource,
    pub degraded: Vec<Degradation>,
}

/// A value and its operation-level source report.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sourced<T> {
    pub value: T,
    pub report: SourceReport,
}

/// Availability state for a field, always retaining the reporting source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Field<T> {
    Value {
        value: T,
        source: DataSource,
    },
    Unknown {
        source: DataSource,
    },
    Unsupported {
        source: DataSource,
        capability: WorkshopCapability,
    },
    Denied {
        source: DataSource,
        authorization: AuthorizationRequirement,
    },
}

impl<T> Field<T> {
    /// Returns the source that supplied this state.
    pub const fn source(&self) -> DataSource {
        match self {
            Self::Value { source, .. }
            | Self::Unknown { source }
            | Self::Unsupported { source, .. }
            | Self::Denied { source, .. } => *source,
        }
    }

    /// Maps a present value while preserving provenance and unavailability state.
    pub fn map<U>(self, map: impl FnOnce(T) -> U) -> Field<U> {
        match self {
            Self::Value { value, source } => Field::Value {
                value: map(value),
                source,
            },
            Self::Unknown { source } => Field::Unknown { source },
            Self::Unsupported { source, capability } => Field::Unsupported { source, capability },
            Self::Denied {
                source,
                authorization,
            } => Field::Denied {
                source,
                authorization,
            },
        }
    }
}

/// Validated zero-based pagination window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageRequest {
    pub offset: u64,
    pub limit: u64,
}

impl PageRequest {
    /// Creates a checked page window with a non-zero bounded limit.
    pub fn new(offset: u64, limit: u64) -> WorkshopResult<Self> {
        if limit == 0 {
            return Err(invalid("page limit must be non-zero"));
        }
        if limit > MAX_PAGE_SIZE {
            return Err(WorkshopError::new(
                WorkshopErrorCode::LimitExceeded,
                "page limit exceeds the maximum",
                RetryAdvice::Never,
            ));
        }
        offset
            .checked_add(limit)
            .ok_or_else(|| invalid("page window overflows 64-bit bounds"))?;
        Ok(Self { offset, limit })
    }

    /// Returns the checked exclusive end of this page window.
    pub fn end(self) -> WorkshopResult<u64> {
        if self.limit == 0 {
            return Err(invalid("page limit must be non-zero"));
        }
        if self.limit > MAX_PAGE_SIZE {
            return Err(WorkshopError::new(
                WorkshopErrorCode::LimitExceeded,
                "page limit exceeds the maximum",
                RetryAdvice::Never,
            ));
        }
        self.offset
            .checked_add(self.limit)
            .ok_or_else(|| invalid("page window overflows 64-bit bounds"))
    }
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            offset: 0,
            limit: 20,
        }
    }
}

/// Validated Workshop tag.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WorkshopTag(Utf8Text);

impl WorkshopTag {
    pub fn new(value: impl Into<String>) -> WorkshopResult<Self> {
        let value = value.into();
        if value.is_empty() || value.len() > MAX_TAG_BYTES || value.chars().any(char::is_control) {
            return Err(invalid("Workshop tag is invalid"));
        }
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Platform-neutral category of Workshop content.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WorkshopContentType {
    Item,
    Collection,
    Artwork,
    Video,
    Screenshot,
    Guide,
    IntegratedGuide,
    ControllerBinding,
    GameManagedItem,
}

impl WorkshopContentType {
    /// The number this category travels as, in the numbering a content-type filter and a read share.
    ///
    /// The locked schema names the request field and the response field but not the values they carry, so
    /// this table is the vocabulary the ABI publishes (`workshop_content_type`, one-based and append-only)
    /// and the values the service uses for both. Keeping the number here is what lets a read map what a
    /// filter would send without a second table that could drift from it.
    pub const fn number(self) -> u32 {
        match self {
            Self::Item => 1,
            Self::Collection => 2,
            Self::Artwork => 3,
            Self::Video => 4,
            Self::Screenshot => 5,
            Self::Guide => 6,
            Self::IntegratedGuide => 7,
            Self::ControllerBinding => 8,
            Self::GameManagedItem => 9,
        }
    }

    /// The category a service-reported number names, or `None` for a number this build does not define.
    ///
    /// Zero is "the service stated nothing" and every undefined number is likewise refused, so a caller can
    /// report an unavailable field rather than invent a category.
    pub const fn from_number(number: u32) -> Option<Self> {
        match number {
            1 => Some(Self::Item),
            2 => Some(Self::Collection),
            3 => Some(Self::Artwork),
            4 => Some(Self::Video),
            5 => Some(Self::Screenshot),
            6 => Some(Self::Guide),
            7 => Some(Self::IntegratedGuide),
            8 => Some(Self::ControllerBinding),
            9 => Some(Self::GameManagedItem),
            _ => None,
        }
    }
}

/// Visibility filter independent of source-specific numeric values.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum VisibilityFilter {
    Any,
    Public,
    FriendsOnly,
    Private,
    Unlisted,
}

/// Search ordering independent of source-specific parameter names.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WorkshopSort {
    Relevance,
    MostRecent,
    LastUpdated,
    MostSubscribed,
    MostFavorited,
    MostPopular,
    /// The ranking by total up-votes.
    TotalVotes,
    /// The items the caller's friends favourited.
    FriendsFavorited,
    /// The items the caller's friends created.
    FriendsCreated,
    /// Personal-list title ordering; unsupported for general search.
    TitleAscending,
    /// Personal subscription date; favorite-date semantics require separate live evidence.
    RelationshipDateDescending,
}

/// Tag matching mode for a query.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TagMatch {
    Any,
    All,
}

/// Search and browse filters.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopFilter {
    pub app_id: Option<AppId>,
    pub content_types: Vec<WorkshopContentType>,
    pub tags: Vec<WorkshopTag>,
    /// Tags no returned item may carry.
    ///
    /// The other half of a product's filter vocabulary: a rating, genre, or resolution the caller did not
    /// select is expressed here rather than by hoping the page can be trimmed afterwards. A provider that can
    /// only ask for required tags answers with what it has; the request that names neither half is unchanged.
    pub excluded_tags: Vec<WorkshopTag>,
    /// Tag groups, of which an item must satisfy at least one tag per group.
    ///
    /// A group is a list of alternatives, which is what an official discover route states: "one of these
    /// genres" rather than "all of these tags". An empty list asks for no group filter.
    pub tag_groups: Vec<Vec<WorkshopTag>>,
    /// The trend window in days, for a ranking that is a trend. `None` asks for the service's own window.
    pub days: Option<u32>,
    /// The language the service should answer text in. `None` asks for the service's own default.
    pub language: Option<i32>,
    /// Inclusive lower bound on an item's creation time, in epoch seconds.
    pub created_after: Option<u32>,
    /// Inclusive upper bound on an item's creation time, in epoch seconds.
    pub created_before: Option<u32>,
    pub tag_match: TagMatch,
    pub visibility: VisibilityFilter,
}

impl Default for WorkshopFilter {
    fn default() -> Self {
        Self {
            app_id: None,
            content_types: Vec::new(),
            tags: Vec::new(),
            excluded_tags: Vec::new(),
            tag_groups: Vec::new(),
            days: None,
            language: None,
            created_after: None,
            created_before: None,
            tag_match: TagMatch::All,
            visibility: VisibilityFilter::Any,
        }
    }
}

/// A provider-neutral Workshop search request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopQuery {
    pub text: Option<Utf8Text>,
    pub sort: WorkshopSort,
    pub filter: WorkshopFilter,
    pub page: PageRequest,
}

impl Default for WorkshopQuery {
    fn default() -> Self {
        Self {
            text: None,
            sort: WorkshopSort::Relevance,
            filter: WorkshopFilter::default(),
            page: PageRequest::default(),
        }
    }
}

/// Query for content authored by an account.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthorQuery {
    pub author_id: AccountId,
    pub sort: WorkshopSort,
    pub filter: WorkshopFilter,
    pub page: PageRequest,
}

/// Personal-content collection selected for an authenticated account.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PersonalList {
    Published,
    Subscribed,
    Favorited,
}

/// Query for account-scoped Workshop content.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PersonalQuery {
    pub account_id: AccountId,
    pub list: PersonalList,
    pub sort: WorkshopSort,
    pub filter: WorkshopFilter,
    pub page: PageRequest,
}

/// Stable comment identity.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CommentId(u64);

impl CommentId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

/// Comment ordering.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CommentSort {
    OldestFirst,
    NewestFirst,
}

/// Paginated comment request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommentQuery {
    pub item_id: WorkshopId,
    pub sort: CommentSort,
    pub page: PageRequest,
}

/// A comment a caller asks to write to one item's public thread.
///
/// `owner_id` is the account that owns the thread the comment is written to - an identifier the caller
/// already holds, never a credential. The comment read resolves that owner from the item's details; the
/// write takes it explicitly because the community method addresses the thread by it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommentPost {
    pub item_id: WorkshopId,
    pub owner_id: AccountId,
    pub body: Utf8Text,
}

/// Compact browse result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopSummary {
    pub id: WorkshopId,
    pub app_id: Field<AppId>,
    pub content_type: Field<WorkshopContentType>,
    pub title: Field<Utf8Text>,
    pub author_id: Field<AccountId>,
    pub preview_url: Field<Utf8Text>,
    pub tags: Field<Vec<WorkshopTag>>,
    pub subscriptions: Field<u64>,
    pub favorites: Field<u64>,
    /// How many accounts have viewed the item.
    pub views: Field<u64>,
    /// The item's published size in bytes, when the read asked the service for its metadata.
    ///
    /// A detail carries this too; a page row carries it exactly when the request asked for the item's
    /// metadata, which is why it is a field of the summary rather than of the detail alone.
    pub file_size: Field<u64>,
    pub updated_at_unix_ms: Field<u64>,
}

/// Full detail result; absent values remain explicit [`Field`] states.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopDetail {
    pub summary: WorkshopSummary,
    pub description: Field<Utf8Text>,
    pub created_at_unix_ms: Field<u64>,
    pub file_size: Field<u64>,
    /// The manifest identity the item's own published content declares, when the service reports one.
    ///
    /// A Workshop item's content identity is a fact of the item, not of the App whose Workshop it belongs to,
    /// so a resolution reads it here and treats the App's product-info branch manifest as the fallback.
    pub content_manifest: Field<ManifestId>,
    pub visibility: Field<VisibilityFilter>,
    pub interaction: WorkshopInteraction,
    /// The collection's child item ids, ordered by the response's own `sortorder` ascending.
    pub children: Field<Vec<WorkshopId>>,
}

/// Authenticated account state for one item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopInteraction {
    pub subscribed: Field<bool>,
    pub favorited: Field<bool>,
}

/// One Workshop comment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopComment {
    pub id: CommentId,
    pub item_id: WorkshopId,
    pub author_id: Field<AccountId>,
    pub body: Field<Utf8Text>,
    pub created_at_unix_ms: Field<u64>,
    pub updated_at_unix_ms: Field<u64>,
}

/// Checked page of provider results.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkshopPage<T> {
    pub items: Vec<T>,
    pub request: PageRequest,
    pub next: Option<PageRequest>,
    pub total: Field<u64>,
}

/// Account context for authenticated operations. Credentials remain outside this crate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Authorization {
    pub account_id: AccountId,
}

/// Desired boolean state for subscription or favorite mutation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InteractionRequest {
    pub item_id: WorkshopId,
    pub authorization: Authorization,
    pub enabled: bool,
}

/// Confirmed state returned after an interaction mutation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InteractionResult {
    pub item_id: WorkshopId,
    pub account_id: AccountId,
    pub enabled: bool,
}

pub(crate) fn validate_page<T>(
    page: &WorkshopPage<T>,
    expected_request: PageRequest,
) -> WorkshopResult<()> {
    page.request.end()?;
    if page.request != expected_request {
        return Err(WorkshopError::new(
            WorkshopErrorCode::ProviderContractViolation,
            "provider returned a page for a different window",
            RetryAdvice::Never,
        ));
    }
    let item_count = u64::try_from(page.items.len()).map_err(|_| {
        WorkshopError::new(
            WorkshopErrorCode::ProviderContractViolation,
            "provider page length cannot be represented",
            RetryAdvice::Never,
        )
    })?;
    if item_count > page.request.limit {
        return Err(WorkshopError::new(
            WorkshopErrorCode::ProviderContractViolation,
            "provider returned more entries than requested",
            RetryAdvice::Never,
        ));
    }
    if let Some(next) = page.next {
        next.end().map_err(|_| {
            WorkshopError::new(
                WorkshopErrorCode::ProviderContractViolation,
                "provider returned an invalid next page",
                RetryAdvice::Never,
            )
        })?;
        let returned_end = page.request.offset.checked_add(item_count).ok_or_else(|| {
            WorkshopError::new(
                WorkshopErrorCode::ProviderContractViolation,
                "provider page result overflows 64-bit bounds",
                RetryAdvice::Never,
            )
        })?;
        if next.offset <= page.request.offset {
            return Err(WorkshopError::new(
                WorkshopErrorCode::ProviderContractViolation,
                "provider next page does not advance pagination",
                RetryAdvice::Never,
            ));
        }
        if next.offset < returned_end {
            return Err(WorkshopError::new(
                WorkshopErrorCode::ProviderContractViolation,
                "provider next page overlaps returned entries",
                RetryAdvice::Never,
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_filter(filter: &WorkshopFilter) -> WorkshopResult<()> {
    if filter.app_id.is_some_and(AppId::is_zero) {
        return Err(invalid("application identity must be non-zero"));
    }
    if filter.tags.len() > MAX_QUERY_TAGS {
        return Err(WorkshopError::new(
            WorkshopErrorCode::LimitExceeded,
            "query has too many tags",
            RetryAdvice::Never,
        ));
    }
    Ok(())
}

pub(crate) fn invalid(summary: &'static str) -> WorkshopError {
    WorkshopError::new(WorkshopErrorCode::InvalidInput, summary, RetryAdvice::Never)
}
