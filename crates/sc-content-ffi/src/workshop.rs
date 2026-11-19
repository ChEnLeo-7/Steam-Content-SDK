//! The Workshop family's negotiation surface and its read operations (ADR 0029).
//!
//! The Workshop scope note fixes what the product actually calls, and the Rust half of every one of those
//! operations already exists in `sc-workshop`. The host-facing ABI grows one operation at a time, so this
//! release lands the call a host needs *first* - what the installed provider can serve and what this ABI can
//! actually call today - and then the reads: `details` (one item), `search` (the first paged one), and the
//! paged reads that follow, ending with `comments`, which completes the read surface. A host gates on the
//! intersection instead of discovering a gap when a screen opens.
//!
//! `details` resolves one item into a process-local result handle, and a paged read resolves one page of
//! summaries - or, for `comments`, one page of comments - into a page handle. The host then reads one field at
//! a time through `sc_workshop_field_read`, `sc_workshop_page_field_read`, or
//! `sc_workshop_page_comment_field_read`, which is what lets a field be added later as one ordinal plus one
//! match arm rather than as growth in every caller's struct, and copies a text field through the frame's
//! existing two-pass convention. A field the provider cannot answer is a reading, not a missing value, so the
//! ABI keeps the core's four `Field<T>` states instead of flattening them, and a page's item ordinal is the
//! same identity ordering the details table fixes.

use sc_content::{
    ContentResolutionStage, Field, SourceReport, WorkshopCapability, WorkshopComment,
    WorkshopDetail, WorkshopSummary,
};

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::{catch_abi, engines, invalid_handle, lock, next_handle, set_error, ScStatus};

/// One bit per Workshop operation, in the order this family grows.
///
/// The ordinals are stable and append-only, exactly like every other enumeration on this frame.
pub mod workshop_capability {
    pub const DETAILS: u64 = 1 << 0;
    pub const SEARCH: u64 = 1 << 1;
    pub const AUTHOR_ITEMS: u64 = 1 << 2;
    pub const PERSONAL_ITEMS: u64 = 1 << 3;
    pub const COMMENTS: u64 = 1 << 4;
    pub const SET_SUBSCRIBED: u64 = 1 << 5;
    pub const SET_FAVORITED: u64 = 1 << 6;
    /// Resolves one item to the content identity the download family consumes.
    ///
    /// This is the Workshop arm of the resolution family (ADR 0026), and it is the one operation whose work
    /// spans two providers: the item's details name the App and the session's product-info read names the
    /// depot and its manifest. The core's Workshop capability matrix has no matching entry, so this bit never
    /// appears in a provider mask; it appears in `abi` and `known` because it is a call this ABI release can
    /// make, and a host that gates on `provider & abi` therefore does not read it as an advertisement.
    pub const RESOLVE: u64 = 1 << 7;
    /// Writes one comment to a Workshop item's public thread (ADR 0033).
    ///
    /// The provider mask does advertise this one: the installed provider either can write the comment thread
    /// or cannot, and the core's capability matrix carries the matching entry, so a host gating on
    /// `provider & abi` learns whether the write is available before it offers it.
    pub const POST_COMMENT: u64 = 1 << 8;
}

/// Every operation ordinal this ABI release defines.
const KNOWN: u64 = workshop_capability::DETAILS
    | workshop_capability::SEARCH
    | workshop_capability::AUTHOR_ITEMS
    | workshop_capability::PERSONAL_ITEMS
    | workshop_capability::COMMENTS
    | workshop_capability::SET_SUBSCRIBED
    | workshop_capability::SET_FAVORITED
    | workshop_capability::RESOLVE
    | workshop_capability::POST_COMMENT;

/// Operations this ABI release can actually call.
///
/// This is deliberately separate from what the provider supports: the family bit stays unset and a host sees
/// `abi = 0` until an operation call exists, rather than a capability that promises a call nobody can make.
/// `details`, `search`, `author_items`, `personal_items`, and `comments` join the two mutations here in the
/// same release that lands each call, so the mask never advertises an operation the library cannot serve.
/// `RESOLVE` joins them in the release that lands `sc_workshop_resolve`, and `POST_COMMENT` in the release
/// that lands `sc_workshop_post_comment`, so `abi` and `known` stay equal: every ordinal this release defines
/// is one it can call.
const ABI_OPERATIONS: u64 = workshop_capability::DETAILS
    | workshop_capability::SEARCH
    | workshop_capability::AUTHOR_ITEMS
    | workshop_capability::PERSONAL_ITEMS
    | workshop_capability::COMMENTS
    | workshop_capability::SET_SUBSCRIBED
    | workshop_capability::SET_FAVORITED
    | workshop_capability::RESOLVE
    | workshop_capability::POST_COMMENT;

/// A versioned report of what the Workshop family can do on one engine.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopCapabilityReport {
    pub struct_size: u32,
    pub reserved: u32,
    /// Operations the installed provider advertises, as `workshop_capability` bits.
    pub provider: u64,
    /// Operations this ABI release can call, as the same bits.
    pub abi: u64,
    /// Every operation ordinal this release defines.
    pub known: u64,
    /// Reserved for a source ordinal once operations report one.
    pub reserved2: u32,
    pub reserved3: u32,
}

/// A versioned request to resolve one Workshop item to a content identity.
///
/// The original 16-byte prefix remains accepted. `item_id` is the Workshop item the host already has and must
/// be non-zero. `app_id` names the App the item belongs to, or zero to read it from the item's own details.
/// `content_manifest_id` is an appended identity hint from an earlier published-file details read. When both it
/// and `app_id` are non-zero and valid, resolution skips a duplicate Workshop details request, derives only the
/// depot through the authenticated product-info seam, and returns the hinted App and manifest. A zero manifest
/// keeps the original details-based path; a manifest without an App is rejected as an incomplete hint.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopResolveRequest {
    pub struct_size: u32,
    /// The App the item belongs to, or zero to read it from the item's own details.
    pub app_id: u32,
    /// The Workshop item to resolve; must be non-zero.
    pub item_id: u64,
    /// The item's own content manifest from published-file details, or zero for the original details path.
    pub content_manifest_id: u64,
}

/// One Workshop item resolved to the identity the download family consumes.
///
/// The three identity values are the App the item's details name, the depot the App's product info declares
/// for its Workshop content, and that depot's manifest for the default branch. Each also has its own
/// [`ScWorkshopField`] row, in [`workshop_identity_field`] order, so a chain that could not establish a value
/// reports *that* rather than a zero standing in for an identity: a row is `VALUE` only when the call built
/// it, `DENIED` with the authorization requirement in `detail` when an unauthenticated session stopped it,
/// `UNSUPPORTED` when the read behind it is missing, and `UNKNOWN` with the resolve stage that blocked it in
/// `detail` otherwise. Nothing here is material: the identity is exactly what `sc_download_start` already
/// accepts, so no Depot Key, CDN token, signing URL, or credential passes through this call.
///
/// `stage` is a [`workshop_resolve_stage`] ordinal, and the call answers `SC_STATUS_OK` only when it is
/// [`RESOLVED`](workshop_resolve_stage::RESOLVED); every other stage is reported with
/// `SC_STATUS_UNSUPPORTED`, and a closed engine with `SC_STATUS_CLOSED`. All three identity values stay zero
/// unless the call completed, because the core's typed failure carries the stage and not a partial identity
/// and this ABI does not present a value the library did not hand it; the rows are what report which part
/// resolved. `source` is the [`workshop_source`] ordinal that answered the item's details, and is zero on a
/// failed call.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopResolveResponse {
    pub struct_size: u32,
    pub reserved: u32,
    /// The Workshop item this resolution was asked about.
    pub item_id: u64,
    /// The consumer App the item's details named, written only when the call completed.
    pub app_id: u64,
    /// The Workshop depot the App's product info declared, written only when the call completed.
    pub depot_id: u64,
    /// The default branch's manifest for that depot, written only when the call completed.
    pub manifest_id: u64,
    /// The App row, in [`workshop_identity_field::APP`] order.
    pub app: ScWorkshopField,
    /// The depot row, in [`workshop_identity_field::DEPOT`] order.
    pub depot: ScWorkshopField,
    /// The manifest row, in [`workshop_identity_field::MANIFEST`] order.
    pub manifest: ScWorkshopField,
    /// The stage the resolution stopped at, as a [`workshop_resolve_stage`] ordinal.
    pub stage: u32,
    /// The source that answered the item's details, or zero when the call failed.
    pub source: u32,
}

/// Reports what the Workshop family can do on this engine.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, so a host negotiates with the
/// capability answer instead of assuming the family exists.
///
/// # Safety
/// `out` must point to a writable `sc_workshop_capabilities` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_capabilities(
    engine: u64,
    out: *mut ScWorkshopCapabilityReport,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("workshop capabilities output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopCapabilityReport>() as u32;
        if declared < full {
            set_error("workshop capabilities struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        let report = match engine_entry.engine.workshop().capabilities() {
            Ok(report) => report,
            Err(_) => {
                set_error("this engine has no Workshop provider");
                return ScStatus::Unsupported;
            }
        };
        // The provider's own matrix decides the first mask; the ABI's own implemented set decides the second.
        let mut provider = 0_u64;
        for (capability, bit) in [
            (WorkshopCapability::Details, workshop_capability::DETAILS),
            (WorkshopCapability::Search, workshop_capability::SEARCH),
            (
                WorkshopCapability::AuthorItems,
                workshop_capability::AUTHOR_ITEMS,
            ),
            (
                WorkshopCapability::PersonalItems,
                workshop_capability::PERSONAL_ITEMS,
            ),
            (WorkshopCapability::Comments, workshop_capability::COMMENTS),
            (
                WorkshopCapability::Subscribe,
                workshop_capability::SET_SUBSCRIBED,
            ),
            (
                WorkshopCapability::Favorite,
                workshop_capability::SET_FAVORITED,
            ),
            (
                WorkshopCapability::PostComment,
                workshop_capability::POST_COMMENT,
            ),
        ] {
            if report.supports(capability) {
                provider |= bit;
            }
        }
        unsafe {
            std::ptr::write(
                out,
                ScWorkshopCapabilityReport {
                    struct_size: declared,
                    reserved: 0,
                    provider,
                    abi: ABI_OPERATIONS,
                    known: KNOWN,
                    reserved2: 0,
                    reserved3: 0,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Resolves one Workshop item to the content identity the download family consumes (ADR 0026).
///
/// This is the Workshop arm of the resolution family on the host-facing ABI: the item's details name the
/// consumer App, and the session's operational product-info read names the Workshop depot and that depot's
/// default-branch manifest. Every fact is required, so a call that cannot produce one reports the
/// [`workshop_resolve_stage`] that stopped it and leaves that row `UNKNOWN`/`UNSUPPORTED`/`DENIED` rather than
/// returning a zero identity in its place. The identity is written into the response instead of held as a
/// target, so a host receives no Depot Key, CDN token, signing URL, or credential - those stay inside the
/// engine between this call and a later download.
///
/// The call answers `SC_STATUS_OK` only when the stage is
/// [`RESOLVED`](workshop_resolve_stage::RESOLVED); a read the chain could not complete is reported with
/// `SC_STATUS_UNSUPPORTED` and the stage ordinal, a closed engine with `SC_STATUS_CLOSED`, and a caller error
/// with its own status before any provider is consulted. The response's `item_id` is always the request's own,
/// so a host that logs a refusal can name what it asked about.
///
/// # Safety
/// `request` must point to a readable `sc_workshop_resolve_request` of at least its declared size, and `out`
/// must point to a writable `sc_workshop_resolve_response` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_resolve(
    engine: u64,
    request: *const ScWorkshopResolveRequest,
    out: *mut ScWorkshopResolveResponse,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() || request.is_null() {
            set_error("workshop resolve needs a request and an output");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        const ORIGINAL_SIZE: u32 = 16;
        if declared < ORIGINAL_SIZE {
            set_error("workshop resolve struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let out_declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let out_full = std::mem::size_of::<ScWorkshopResolveResponse>() as u32;
        if out_declared < out_full {
            set_error("workshop resolve output struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // Read the stable prefix independently so a 16-byte caller is never read past its allocation. The
        // appended hint exists only when the caller's declared size reaches that field.
        let app_id = unsafe { std::ptr::read_unaligned(request.cast::<u8>().add(4).cast::<u32>()) };
        let item_id =
            unsafe { std::ptr::read_unaligned(request.cast::<u8>().add(8).cast::<u64>()) };
        let content_manifest_id =
            if declared >= std::mem::size_of::<ScWorkshopResolveRequest>() as u32 {
                unsafe { std::ptr::read_unaligned(request.cast::<u8>().add(16).cast::<u64>()) }
            } else {
                0
            };
        if item_id == 0 {
            set_error("a workshop resolution needs a non-zero item");
            return ScStatus::InvalidArgument;
        }
        if content_manifest_id != 0 && app_id == 0 {
            set_error("a workshop content manifest hint needs a non-zero app");
            return ScStatus::InvalidArgument;
        }
        let hint = if content_manifest_id != 0 {
            match sc_content::WorkshopContentIdentityHint::new(
                sc_types::AppId::new(u64::from(app_id)),
                sc_types::ManifestId::new(content_manifest_id),
            ) {
                Some(hint) => Some(hint),
                None => {
                    set_error("the workshop identity hint is invalid");
                    return ScStatus::InvalidArgument;
                }
            }
        } else {
            None
        };
        // Every path below writes a response, including the refusals, so a caller always has the stage and the
        // row states for the item it asked about instead of whatever its own buffer happened to hold.
        let mut response = ScWorkshopResolveResponse {
            struct_size: out_declared,
            item_id,
            ..ScWorkshopResolveResponse::default()
        };
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        // A closed engine refuses before it reads anything, exactly as the core's own lifecycle guard does.
        if engine_entry
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            response.stage = workshop_resolve_stage::CLOSED;
            response.app = unknown_identity_row(workshop_resolve_stage::CLOSED);
            response.depot = unknown_identity_row(workshop_resolve_stage::CLOSED);
            response.manifest = unknown_identity_row(workshop_resolve_stage::CLOSED);
            unsafe { std::ptr::write(out, response) };
            set_error("the engine is closed");
            return ScStatus::Closed;
        }
        let client = engine_entry.engine.workshop();
        if hint.is_none() && client.capabilities().is_err() {
            // Without a complete identity hint, an engine with no Workshop provider cannot read the item's
            // details at all. A complete hint deliberately bypasses only that duplicate public read.
            response.stage = workshop_resolve_stage::WORKSHOP_DETAILS;
            response.app = unknown_identity_row(workshop_resolve_stage::WORKSHOP_DETAILS);
            response.depot = unknown_identity_row(workshop_resolve_stage::WORKSHOP_DETAILS);
            response.manifest = unknown_identity_row(workshop_resolve_stage::WORKSHOP_DETAILS);
            unsafe { std::ptr::write(out, response) };
            set_error("this engine has no Workshop provider");
            return ScStatus::Unsupported;
        }
        let runtime = match crate::session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        // Resolution reads a provider, so it runs on the library runtime and the caller waits on a channel,
        // exactly like the other Workshop operations.
        let item_id = sc_content::WorkshopId::new(item_id);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let answer = engine_entry
                .engine
                .resolve_workshop_content_with_hint(
                    item_id,
                    (app_id != 0).then(|| sc_types::AppId::new(u64::from(app_id))),
                    hint,
                )
                .await;
            let _ = sender.send(answer);
        });
        let answer = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the workshop resolution did not answer");
                return ScStatus::Internal;
            }
        };
        match answer {
            Ok(identity) => {
                response.app_id = identity.app_id.get();
                response.depot_id = identity.depot_id.get();
                response.manifest_id = identity.manifest_id.get();
                response.app = present_identity_row(workshop_source::WEB_API);
                response.depot = present_identity_row(workshop_source::WEB_API);
                response.manifest = present_identity_row(workshop_source::WEB_API);
                response.stage = workshop_resolve_stage::RESOLVED;
                response.source = workshop_source::WEB_API;
                unsafe { std::ptr::write(out, response) };
                ScStatus::Ok
            }
            Err(error) => {
                // The whole chain produced no identity to act on, so all three identity values stay zero and
                // each row says why: a missing record is `UNKNOWN` with the stage that needed it, a session
                // that was not authenticated is `DENIED` with the authorization it lacked, and a read the
                // session cannot perform at all is `UNSUPPORTED`. A value the chain did establish before it
                // stopped reports `VALUE`, because that reading is true even though the core's typed failure
                // carries the stage and not the partial identity. The stage is also the response's own
                // reading, so a caller that switches on one number needs nothing else.
                let stage = resolve_stage_ordinal(error.stage);
                response.stage = stage;
                response.app = identity_row_for(error.stage, workshop_identity_field::APP);
                response.depot = identity_row_for(error.stage, workshop_identity_field::DEPOT);
                response.manifest =
                    identity_row_for(error.stage, workshop_identity_field::MANIFEST);
                unsafe { std::ptr::write(out, response) };
                // The diagnostic is the core's own, which names the stage and Steam's result and never an
                // input: an item id, a credential, or a URL cannot reach it.
                set_error(error.to_string());
                ScStatus::Unsupported
            }
        }
    })
}

/// Maps the core's resolution stage to the ordinal space this ABI mirrors.
///
/// The two lists are written out rather than derived by position so a variant added to the core has to be a
/// deliberate decision about its number, and so a missing arm is a compile error rather than a silent
/// renumbering of everything after it.
fn resolve_stage_ordinal(stage: ContentResolutionStage) -> u32 {
    match stage {
        ContentResolutionStage::NotAuthenticated => workshop_resolve_stage::NOT_AUTHENTICATED,
        ContentResolutionStage::ProductInfo => workshop_resolve_stage::PRODUCT_INFO,
        ContentResolutionStage::ManifestRequestCode => {
            workshop_resolve_stage::MANIFEST_REQUEST_CODE
        }
        ContentResolutionStage::ContentServers => workshop_resolve_stage::CONTENT_SERVERS,
        ContentResolutionStage::DepotKey => workshop_resolve_stage::DEPOT_KEY,
        ContentResolutionStage::ManifestFetch => workshop_resolve_stage::MANIFEST_FETCH,
        ContentResolutionStage::ManifestDecode => workshop_resolve_stage::MANIFEST_DECODE,
        ContentResolutionStage::WorkshopDetails => workshop_resolve_stage::WORKSHOP_DETAILS,
        ContentResolutionStage::SessionUnavailable => workshop_resolve_stage::SESSION_UNAVAILABLE,
        ContentResolutionStage::WorkshopDepot => workshop_resolve_stage::WORKSHOP_DEPOT,
        ContentResolutionStage::ManifestIdentity => workshop_resolve_stage::MANIFEST_IDENTITY,
        ContentResolutionStage::Closed => workshop_resolve_stage::CLOSED,
        ContentResolutionStage::SessionGenerationLost => {
            workshop_resolve_stage::SESSION_GENERATION_LOST
        }
    }
}

/// The row a failed resolution reports for one identity value.
///
/// The chain is ordered - App, then depot, then manifest - so a stage names the first value it could not
/// establish and every value after it is unestablished for that same reason. A value the item's own details
/// were supposed to name reads `UNKNOWN` carrying the stage that needed it, which is what tells a caller
/// whether the depot was absent from the document or the manifest was. An unauthenticated session is the one
/// case with a requirement to name, so it is `DENIED`; a product-info read the session cannot perform at all
/// is `UNSUPPORTED`. A value the chain did establish before it stopped reports `VALUE` with the stage that
/// stopped everything after it. Every identity value nevertheless stays zero in the response, so a host can
/// never mistake a refusal for the identity zero.
fn identity_row_for(stage: ContentResolutionStage, row: u32) -> ScWorkshopField {
    use ContentResolutionStage as Stage;
    // A stage names the first value the chain could not settle, and the chain is ordered App, then depot,
    // then manifest. The row the failure stage belongs to, and every row after it, is the one that could not
    // be established; a row before it was read successfully and reports that rather than the later refusal.
    let unestablished = match row {
        workshop_identity_field::APP => {
            matches!(stage, Stage::WorkshopDetails | Stage::Closed)
        }
        workshop_identity_field::DEPOT => matches!(
            stage,
            Stage::WorkshopDetails
                | Stage::Closed
                | Stage::SessionUnavailable
                | Stage::NotAuthenticated
                | Stage::ProductInfo
                | Stage::WorkshopDepot
        ),
        _ => !matches!(stage, Stage::Closed),
    };
    if unestablished {
        return match stage {
            Stage::NotAuthenticated => ScWorkshopField {
                state: workshop_field::DENIED,
                source: workshop_source::NONE,
                detail: workshop_authorization::SIGNED_IN,
                reserved: 0,
            },
            Stage::SessionUnavailable | Stage::ProductInfo => ScWorkshopField {
                state: workshop_field::UNSUPPORTED,
                source: workshop_source::NONE,
                detail: 0,
                reserved: 0,
            },
            // Every other stage means the record was read and a fact in it was missing, which is "the provider
            // could not determine this value", not "the provider cannot answer this value at all".
            _ => unknown_identity_row(resolve_stage_ordinal(stage)),
        };
    }
    // The value was established before the stage that stopped the resolution, so the row reports it with the
    // source that stated it and names the stage that stopped everything after it.
    ScWorkshopField {
        state: workshop_field::VALUE,
        source: workshop_source::WEB_API,
        detail: resolve_stage_ordinal(stage),
        reserved: 0,
    }
}

/// A row for a value the chain did not establish, naming the resolve stage that blocked it in `detail`.
fn unknown_identity_row(stage: u32) -> ScWorkshopField {
    ScWorkshopField {
        state: workshop_field::UNKNOWN,
        source: workshop_source::NONE,
        detail: stage,
        reserved: 0,
    }
}

/// A row for a value the chain established.
///
/// The value itself travels in the response's own identity field, and the row says where it came from: the
/// three values are product-info facts on this path, so their source is the Web API read that stated them.
fn present_identity_row(source: u32) -> ScWorkshopField {
    ScWorkshopField {
        state: workshop_field::VALUE,
        source,
        detail: 0,
        reserved: 0,
    }
}

///
/// The core's stage values are what a caller switches on, so the ABI publishes the same stages in the same
/// declaration order, one-based and contiguous, rather than inventing a second vocabulary. The ordinals are
/// append-only exactly like every other enumeration on this frame: a later stage takes the next number and a
/// host that stored one keeps its meaning. [`RESOLVED`](workshop_resolve_stage::RESOLVED) is zero and is not
/// part of the mirrored space, because zero is "the call did not produce a stage" - a response a caller never
/// wrote is a zeroed struct, not a claim about resolution.
///
/// The stages the Workshop arm cannot currently reach are published anyway. `manifest_request_code`,
/// `content_servers`, `depot_key`, `manifest_fetch`, and `manifest_decode` belong to the App/Depot
/// operational path, whose resolution can fail there; a host that reads the stage of one family's resolution
/// should not have to learn a second numbering when the other family starts reporting through this call.
pub mod workshop_resolve_stage {
    /// The item resolved to a complete content identity.
    ///
    /// Zero rather than the next ordinal: an unwritten response and a resolved one are different readings, and
    /// only a call that actually resolved something reports this number.
    pub const RESOLVED: u32 = 0;
    pub const NOT_AUTHENTICATED: u32 = 1;
    pub const PRODUCT_INFO: u32 = 2;
    pub const MANIFEST_REQUEST_CODE: u32 = 3;
    pub const CONTENT_SERVERS: u32 = 4;
    pub const DEPOT_KEY: u32 = 5;
    pub const MANIFEST_FETCH: u32 = 6;
    pub const MANIFEST_DECODE: u32 = 7;
    pub const WORKSHOP_DETAILS: u32 = 8;
    pub const SESSION_UNAVAILABLE: u32 = 9;
    pub const WORKSHOP_DEPOT: u32 = 10;
    pub const MANIFEST_IDENTITY: u32 = 11;
    pub const CLOSED: u32 = 12;
    pub const SESSION_GENERATION_LOST: u32 = 13;
}

/// Every stage ordinal this release mirrors, for the module's own contiguity test.
#[cfg(test)]
const RESOLVE_STAGE_ORDINALS: [u32; 13] = [
    workshop_resolve_stage::NOT_AUTHENTICATED,
    workshop_resolve_stage::PRODUCT_INFO,
    workshop_resolve_stage::MANIFEST_REQUEST_CODE,
    workshop_resolve_stage::CONTENT_SERVERS,
    workshop_resolve_stage::DEPOT_KEY,
    workshop_resolve_stage::MANIFEST_FETCH,
    workshop_resolve_stage::MANIFEST_DECODE,
    workshop_resolve_stage::WORKSHOP_DETAILS,
    workshop_resolve_stage::SESSION_UNAVAILABLE,
    workshop_resolve_stage::WORKSHOP_DEPOT,
    workshop_resolve_stage::MANIFEST_IDENTITY,
    workshop_resolve_stage::CLOSED,
    workshop_resolve_stage::SESSION_GENERATION_LOST,
];

/// The three identity rows a resolution reports, in the order the response carries them.
///
/// A resolution builds exactly three values - the consumer App, the Workshop depot, and the branch manifest -
/// so their row numbers are a small fixed space rather than an open one. The numbering is append-only in the
/// same sense as every other ordinal here: it is published as data, not inferred from a struct offset.
pub mod workshop_identity_field {
    pub const APP: u32 = 1;
    pub const DEPOT: u32 = 2;
    pub const MANIFEST: u32 = 3;
}

/// The ordinal space every Workshop read operation shares.
///
/// These numbers cross the ABI, so they are published before the first operation uses them and are
/// append-only from here: a host that stored an ordinal from an earlier release keeps its meaning, and a
/// provider that starts reporting a new source or content type only ever adds a number.
pub mod workshop_field {
    /// The field is present and `value`/text carries it.
    pub const VALUE: u32 = 1;
    /// The provider could not determine the field for this item.
    pub const UNKNOWN: u32 = 2;
    /// The provider cannot answer this field at all; `detail` carries the capability ordinal.
    pub const UNSUPPORTED: u32 = 3;
    /// The field needs an authorization the caller lacks; `detail` carries the requirement ordinal.
    pub const DENIED: u32 = 4;
}

/// Which logical source reported a field or a response.
pub mod workshop_source {
    pub const NONE: u32 = 0;
    pub const WEB_API: u32 = 1;
    pub const COMMUNITY: u32 = 2;
    pub const UNIFIED_MESSAGES: u32 = 3;
    pub const SYNTHETIC: u32 = 4;
}

/// What a `Denied` field requires.
pub mod workshop_authorization {
    pub const NONE: u32 = 0;
    pub const SIGNED_IN: u32 = 1;
    pub const ACCOUNT_OWNER: u32 = 2;
    pub const ITEM_AUTHOR: u32 = 3;
}

/// What kind of Workshop content an item is.
pub mod workshop_content_type {
    pub const ITEM: u32 = 1;
    pub const COLLECTION: u32 = 2;
    pub const ARTWORK: u32 = 3;
    pub const VIDEO: u32 = 4;
    pub const SCREENSHOT: u32 = 5;
    pub const GUIDE: u32 = 6;
    pub const INTEGRATED_GUIDE: u32 = 7;
    pub const CONTROLLER_BINDING: u32 = 8;
    pub const GAME_MANAGED_ITEM: u32 = 9;
}

/// An item's visibility, as the provider reports it.
pub mod workshop_visibility {
    pub const ANY: u32 = 1;
    pub const PUBLIC: u32 = 2;
    pub const FRIENDS_ONLY: u32 = 3;
    pub const PRIVATE: u32 = 4;
    pub const UNLISTED: u32 = 5;
}

/// How a browse or search response is ordered, in the core enum's declared order.
///
/// These numbers are request vocabulary rather than readings: a host sends one and the SDK maps it to the
/// ranking the provider can express. They are append-only, so a new ranking takes the next number.
pub mod workshop_sort {
    pub const RELEVANCE: u32 = 1;
    pub const MOST_RECENT: u32 = 2;
    pub const LAST_UPDATED: u32 = 3;
    pub const MOST_SUBSCRIBED: u32 = 4;
    pub const MOST_FAVORITED: u32 = 5;
    pub const MOST_POPULAR: u32 = 6;
    /// The ranking by total up-votes (ADR 0033).
    pub const TOTAL_VOTES: u32 = 7;
    /// The items the caller's friends favourited (ADR 0033).
    pub const FRIENDS_FAVORITED: u32 = 8;
    /// The items the caller's friends created (ADR 0033).
    pub const FRIENDS_CREATED: u32 = 9;
}

/// The trend window a browse or search request asks for, as an interval before now.
///
/// The product's browse surface carries a trend window alongside the sort, and `sc_workshop_sort::MOST_POPULAR`
/// is the core's trend ranking. This release publishes the vocabulary, but the core's `WorkshopQuery` has no
/// window field yet, so only [`workshop_trend_window::DEFAULT`] is accepted: a window the SDK cannot still be
/// holding would make the response a different query than the one the host asked for. The numbering is
/// one-based and append-only, so a later release that can express a window keeps these meanings.
pub mod workshop_trend_window {
    /// No window restriction: the provider's own default for the requested ranking.
    pub const DEFAULT: u32 = 0;
    pub const DAY: u32 = 1;
    pub const WEEK: u32 = 2;
    pub const MONTH: u32 = 3;
    pub const YEAR: u32 = 4;
    pub const ALL_TIME: u32 = 5;
}

/// The personal-content collection a `personal_items` request asks for.
///
/// The product's library and "my items" views each show one of these for the signed-in account, and the
/// account that owns them is the account the request is authorized as. This is request vocabulary, so the
/// numbering is one-based and append-only: a later collection takes the next number.
pub mod workshop_personal_list {
    pub const PUBLISHED: u32 = 1;
    pub const SUBSCRIBED: u32 = 2;
    pub const FAVORITED: u32 = 3;
}

/// Personal-list ordering, separate from general search ranking.
pub mod workshop_personal_sort {
    pub const DEFAULT: u32 = 0;
    pub const RELATIONSHIP_DATE_DESC: u32 = 1;
    pub const TITLE_ASC: u32 = 2;
    pub const UPDATED_DESC: u32 = 3;
    pub const CREATED_DESC: u32 = 4;
}

/// The ordering a `comments` request asks for, one-based and append-only.
///
/// A comment list is ordered by time and the core's `CommentSort` carries exactly two states, so this is its
/// own request space rather than a reuse of [`workshop_sort`], whose rankings are relevance orderings of
/// items. A number this release does not define is a caller error: the SDK will not substitute an ordering a
/// host did not ask for, because the returned page would then answer a different question.
pub mod workshop_comment_sort {
    pub const OLDEST_FIRST: u32 = 1;
    pub const NEWEST_FIRST: u32 = 2;
}

/// One field's presence, its reporting source, and the state's detail.
///
/// `detail` carries the capability ordinal for [`workshop_field::UNSUPPORTED`] and the authorization
/// ordinal for [`workshop_field::DENIED`], and is zero otherwise. A host renders those three cases
/// differently - unknown, cannot answer, not signed in - which is why they are separate numbers rather
/// than one "absent".
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopField {
    pub state: u32,
    pub source: u32,
    pub detail: u32,
    pub reserved: u32,
}

/// Text fields a read result can copy out, append-only.
pub mod workshop_text_field {
    pub const TITLE: u32 = 1;
    pub const DESCRIPTION: u32 = 2;
    pub const PREVIEW_URL: u32 = 3;
}

/// One resolved item's fields, in the order ADR 0029 fixes.
///
/// These ordinals are the row numbers of the `details` field table and are append-only exactly like every
/// other ordinal on this frame: they are published here before the first read uses them, so a field added
/// later takes the next number and a host that stored one keeps its meaning. The three text fields also
/// carry their `workshop_text_field` copy ordinal, in the same numbering.
pub mod workshop_item_field {
    pub const ITEM: u32 = 1;
    pub const APP: u32 = 2;
    pub const CONTENT_TYPE: u32 = 3;
    pub const TITLE: u32 = 4;
    pub const AUTHOR: u32 = 5;
    pub const PREVIEW_URL: u32 = 6;
    pub const TAG_COUNT: u32 = 7;
    pub const SUBSCRIPTIONS: u32 = 8;
    pub const FAVOURITES: u32 = 9;
    pub const UPDATED_AT: u32 = 10;
    pub const DESCRIPTION: u32 = 11;
    pub const CREATED_AT: u32 = 12;
    pub const FILE_SIZE: u32 = 13;
    pub const VISIBILITY: u32 = 14;
    pub const SUBSCRIBED: u32 = 15;
    pub const FAVOURITED: u32 = 16;
    /// The item's view count, readable on a page row as well as on a details result (ADR 0033).
    pub const VIEWS: u32 = 17;
    /// The item's own published-content manifest identity, available only on a details result.
    pub const CONTENT_MANIFEST: u32 = 18;
}

/// Every field ordinal this release defines, for the module's own contiguity test.
#[cfg(test)]
const ITEM_FIELD_ORDINALS: [u32; 18] = [
    workshop_item_field::ITEM,
    workshop_item_field::APP,
    workshop_item_field::CONTENT_TYPE,
    workshop_item_field::TITLE,
    workshop_item_field::AUTHOR,
    workshop_item_field::PREVIEW_URL,
    workshop_item_field::TAG_COUNT,
    workshop_item_field::SUBSCRIPTIONS,
    workshop_item_field::FAVOURITES,
    workshop_item_field::UPDATED_AT,
    workshop_item_field::DESCRIPTION,
    workshop_item_field::CREATED_AT,
    workshop_item_field::FILE_SIZE,
    workshop_item_field::VISIBILITY,
    workshop_item_field::SUBSCRIBED,
    workshop_item_field::FAVOURITED,
    workshop_item_field::VIEWS,
    workshop_item_field::CONTENT_MANIFEST,
];

/// One comment's fields, in the order [`WorkshopComment`] declares them and ADR 0029 fixes them.
///
/// A comment is not a [`WorkshopSummary`], so it does not reuse [`workshop_item_field`]: it has its own space,
/// one-based, contiguous, and append-only like every other ordinal on this frame. The body is the only text
/// field, and its copy ordinal is its number here - there is no second copy numbering, because one text field
/// does not need one.
pub mod workshop_comment_field {
    pub const ID: u32 = 1;
    pub const ITEM: u32 = 2;
    pub const AUTHOR: u32 = 3;
    pub const BODY: u32 = 4;
    pub const CREATED_AT: u32 = 5;
    pub const UPDATED_AT: u32 = 6;
}

/// Every comment field ordinal this release defines, for the module's own contiguity test.
#[cfg(test)]
const COMMENT_FIELD_ORDINALS: [u32; 6] = [
    workshop_comment_field::ID,
    workshop_comment_field::ITEM,
    workshop_comment_field::AUTHOR,
    workshop_comment_field::BODY,
    workshop_comment_field::CREATED_AT,
    workshop_comment_field::UPDATED_AT,
];

/// One field of a resolved item: its state, its reporting source, and the state's detail.
///
/// `state` is a `workshop_field` ordinal and `source` a `workshop_source` ordinal. `detail` is the
/// capability ordinal for `UNSUPPORTED` and the authorization ordinal for `DENIED`, and zero otherwise.
/// `value` carries a scalar field and is zero for a text field, whose byte length is in `length`; a text
/// field is read with [`sc_workshop_text_copy`], so one wide struct never has to grow when a field is added.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopFieldValue {
    pub struct_size: u32,
    pub reserved: u32,
    pub state: u32,
    pub source: u32,
    pub detail: u32,
    pub reserved2: u32,
    pub value: u64,
    pub length: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared ordinal space is contiguous from one: a host switches on these numbers, so a gap would be a
    /// silently unreachable case.
    #[test]
    fn the_ordinal_space_is_contiguous_and_one_based() {
        let states = [
            workshop_field::VALUE,
            workshop_field::UNKNOWN,
            workshop_field::UNSUPPORTED,
            workshop_field::DENIED,
        ];
        for (index, state) in states.iter().enumerate() {
            assert_eq!(*state, u32::try_from(index + 1).unwrap());
        }
        let sources = [
            workshop_source::WEB_API,
            workshop_source::COMMUNITY,
            workshop_source::UNIFIED_MESSAGES,
            workshop_source::SYNTHETIC,
        ];
        for (index, source) in sources.iter().enumerate() {
            assert_eq!(*source, u32::try_from(index + 1).unwrap());
        }
        // The vocabulary covers every capability the negotiation call reports, in the same order.
        assert_eq!(workshop_capability::DETAILS, 1);
        assert_eq!(workshop_capability::COMMENTS, 1 << 4);
        assert_eq!(workshop_capability::SET_FAVORITED, 1 << 6);
        // `RESOLVE` is appended after the read-and-write surface the core's matrix already names, so the
        // provider mask never carries it while `abi` and `known` do.
        assert_eq!(workshop_capability::RESOLVE, 1 << 7);
        // `POST_COMMENT` is the next free ordinal and the one appended operation the provider mask does carry,
        // because the core's matrix has a matching entry for it.
        assert_eq!(workshop_capability::POST_COMMENT, 1 << 8);
        // The whole operation mask, so a host reading the device harness line and a host reading this test
        // agree on one number: the nine ordinals are one more than a byte's worth of bits.
        assert_eq!(KNOWN, 0x1ff);
        assert_eq!(ABI_OPERATIONS, 0x1ff);
        // The read surface is complete: every operation this release defines is one it can call, so a host
        // gating on `provider & abi` is never refused by a missing read on a provider that advertises it.
        assert_eq!(ABI_OPERATIONS, KNOWN);

        // The resolution stages mirror the core's `ContentResolutionStage` in declaration order, one-based and
        // contiguous. `RESOLVED` is outside that run: zero is what an unwritten response holds.
        assert_eq!(workshop_resolve_stage::RESOLVED, 0);
        for (index, stage) in RESOLVE_STAGE_ORDINALS.iter().enumerate() {
            assert_eq!(*stage, u32::try_from(index + 1).unwrap());
        }
        // Each mirrored ordinal is the core stage of the same name, so a host switching on the number and a
        // caller reading the core's own `as_str` never disagree about which stage stopped the chain.
        for (core, ordinal, name) in [
            (
                ContentResolutionStage::NotAuthenticated,
                workshop_resolve_stage::NOT_AUTHENTICATED,
                "not_authenticated",
            ),
            (
                ContentResolutionStage::ProductInfo,
                workshop_resolve_stage::PRODUCT_INFO,
                "product_info",
            ),
            (
                ContentResolutionStage::ManifestRequestCode,
                workshop_resolve_stage::MANIFEST_REQUEST_CODE,
                "manifest_request_code",
            ),
            (
                ContentResolutionStage::ContentServers,
                workshop_resolve_stage::CONTENT_SERVERS,
                "content_servers",
            ),
            (
                ContentResolutionStage::DepotKey,
                workshop_resolve_stage::DEPOT_KEY,
                "depot_key",
            ),
            (
                ContentResolutionStage::ManifestFetch,
                workshop_resolve_stage::MANIFEST_FETCH,
                "manifest_fetch",
            ),
            (
                ContentResolutionStage::ManifestDecode,
                workshop_resolve_stage::MANIFEST_DECODE,
                "manifest_decode",
            ),
            (
                ContentResolutionStage::WorkshopDetails,
                workshop_resolve_stage::WORKSHOP_DETAILS,
                "workshop_details",
            ),
            (
                ContentResolutionStage::SessionUnavailable,
                workshop_resolve_stage::SESSION_UNAVAILABLE,
                "session_unavailable",
            ),
            (
                ContentResolutionStage::WorkshopDepot,
                workshop_resolve_stage::WORKSHOP_DEPOT,
                "workshop_depot",
            ),
            (
                ContentResolutionStage::ManifestIdentity,
                workshop_resolve_stage::MANIFEST_IDENTITY,
                "manifest_identity",
            ),
            (
                ContentResolutionStage::Closed,
                workshop_resolve_stage::CLOSED,
                "closed",
            ),
            (
                ContentResolutionStage::SessionGenerationLost,
                workshop_resolve_stage::SESSION_GENERATION_LOST,
                "session_generation_lost",
            ),
        ] {
            assert_eq!(resolve_stage_ordinal(core), ordinal);
            assert_eq!(core.as_str(), name);
        }

        // A default field is the "nothing reported yet" value a caller sees before a call writes it.
        assert_eq!(ScWorkshopField::default().state, 0);
        // The three identity rows are a small fixed space in the order the response carries them.
        assert_eq!(workshop_identity_field::APP, 1);
        assert_eq!(workshop_identity_field::DEPOT, 2);
        assert_eq!(workshop_identity_field::MANIFEST, 3);
    }

    /// The `details` field ordinals are published before the first read uses them, so they are data rather
    /// than a later decision: eighteen rows, one-based and contiguous, with the details-only content manifest
    /// appended after `VIEWS` so every earlier ordinal keeps its meaning.
    #[test]
    fn the_item_field_ordinals_are_the_adr_table_in_order() {
        for (index, field) in ITEM_FIELD_ORDINALS.iter().enumerate() {
            assert_eq!(*field, u32::try_from(index + 1).unwrap());
        }
        assert_eq!(workshop_item_field::VIEWS, 17);
        assert_eq!(workshop_item_field::CONTENT_MANIFEST, 18);
        // The copy ordinals are a second, independent numbering the ADR fixes alongside this one: the item
        // table's text entries are ordinals 4, 11, and 6, while the copy ordinal is 1, 2, or 3.
        assert_eq!(workshop_item_field::TITLE, 4);
        assert_eq!(workshop_text_field::TITLE, 1);
        assert_eq!(workshop_item_field::DESCRIPTION, 11);
        assert_eq!(workshop_text_field::DESCRIPTION, 2);
        assert_eq!(workshop_item_field::PREVIEW_URL, 6);
        assert_eq!(workshop_text_field::PREVIEW_URL, 3);
        // A comment's fields are their own read space rather than a reuse of the item table, because a
        // comment is not a summary: six rows, one-based and contiguous, and the body is also its copy ordinal.
        for (index, field) in COMMENT_FIELD_ORDINALS.iter().enumerate() {
            assert_eq!(*field, u32::try_from(index + 1).unwrap());
        }
        assert_eq!(workshop_comment_field::BODY, 4);
        assert_eq!(workshop_comment_field::UPDATED_AT, 6);
    }

    /// The request vocabulary a host sends is append-only too, so the numbers an earlier host stored keep
    /// their meaning. Sort and the content-type filter are one-based; the trend window is the one space
    /// whose first number is zero, because zero is itself a meaning.
    #[test]
    fn the_request_vocabulary_is_contiguous_and_one_based() {
        let sorts = [
            workshop_sort::RELEVANCE,
            workshop_sort::MOST_RECENT,
            workshop_sort::LAST_UPDATED,
            workshop_sort::MOST_SUBSCRIBED,
            workshop_sort::MOST_FAVORITED,
            workshop_sort::MOST_POPULAR,
            workshop_sort::TOTAL_VOTES,
            workshop_sort::FRIENDS_FAVORITED,
            workshop_sort::FRIENDS_CREATED,
        ];
        for (index, sort) in sorts.iter().enumerate() {
            assert_eq!(*sort, u32::try_from(index + 1).unwrap());
        }
        let content_types = [
            workshop_content_type::ITEM,
            workshop_content_type::COLLECTION,
            workshop_content_type::ARTWORK,
            workshop_content_type::VIDEO,
            workshop_content_type::SCREENSHOT,
            workshop_content_type::GUIDE,
            workshop_content_type::INTEGRATED_GUIDE,
            workshop_content_type::CONTROLLER_BINDING,
            workshop_content_type::GAME_MANAGED_ITEM,
        ];
        for (index, kind) in content_types.iter().enumerate() {
            assert_eq!(*kind, u32::try_from(index + 1).unwrap());
        }
        let windows = [
            workshop_trend_window::DAY,
            workshop_trend_window::WEEK,
            workshop_trend_window::MONTH,
            workshop_trend_window::YEAR,
            workshop_trend_window::ALL_TIME,
        ];
        for (index, window) in windows.iter().enumerate() {
            assert_eq!(*window, u32::try_from(index + 1).unwrap());
        }
        assert_eq!(workshop_trend_window::DEFAULT, 0);
        // The personal-list space is request vocabulary too: one-based and contiguous, so a host switches on
        // these numbers rather than translating them.
        let personal_lists = [
            workshop_personal_list::PUBLISHED,
            workshop_personal_list::SUBSCRIBED,
            workshop_personal_list::FAVORITED,
        ];
        for (index, list) in personal_lists.iter().enumerate() {
            assert_eq!(*list, u32::try_from(index + 1).unwrap());
        }
        // The comment sort is request vocabulary like the item sort, but a separate space: a comment list is
        // ordered by time, not by any of the item rankings.
        let comment_sorts = [
            workshop_comment_sort::OLDEST_FIRST,
            workshop_comment_sort::NEWEST_FIRST,
        ];
        for (index, sort) in comment_sorts.iter().enumerate() {
            assert_eq!(*sort, u32::try_from(index + 1).unwrap());
        }
        // The content-type filter and the content-type field read are one numbering, so a host that filters
        // by a content type and a host that reads one back speak the same numbers.
        assert_eq!(workshop_content_type::ITEM, 1);
        assert_eq!(workshop_item_field::CONTENT_TYPE, 3);
    }
}

/// A versioned request to set one item's subscription or favourite state.
///
/// `account_id` is the acting account, which the SDK records as an `Authorization`; it is an identifier the
/// host already knows, never a credential or a token. `enabled` is one to set the state and zero to clear it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopInteractionRequest {
    pub struct_size: u32,
    pub reserved: u32,
    pub item_id: u64,
    pub account_id: u64,
    pub enabled: u32,
    pub reserved2: u32,
}

/// The state the provider confirms after a mutation, so a host never guesses what happened.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopInteractionState {
    pub struct_size: u32,
    pub reserved: u32,
    pub item_id: u64,
    pub account_id: u64,
    pub enabled: u32,
    /// Which source answered, as a `workshop_source` ordinal.
    pub source: u32,
}

/// Sets or clears one item's subscription.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, and a typed failure when the
/// provider refuses the mutation - a write never answers with a bare `false`.
///
/// # Safety
/// `request` must point to a readable `sc_workshop_interaction_request` of at least its declared size, and `out`
/// must be writable.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_set_subscribed(
    engine: u64,
    request: *const ScWorkshopInteractionRequest,
    out: *mut ScWorkshopInteractionState,
) -> ScStatus {
    interaction(engine, request, out, WorkshopCapability::Subscribe)
}

/// Sets or clears one item's favourite. The same contract as [`sc_workshop_set_subscribed`].
///
/// # Safety
/// The same requirements as [`sc_workshop_set_subscribed`].
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_set_favorited(
    engine: u64,
    request: *const ScWorkshopInteractionRequest,
    out: *mut ScWorkshopInteractionState,
) -> ScStatus {
    interaction(engine, request, out, WorkshopCapability::Favorite)
}

/// The shared body of both mutations: validate, call on the runtime, map the confirmed state back.
unsafe fn interaction(
    engine: u64,
    request: *const ScWorkshopInteractionRequest,
    out: *mut ScWorkshopInteractionState,
    capability: WorkshopCapability,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() || request.is_null() {
            set_error("workshop interaction needs a request and an output");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopInteractionRequest>() as u32;
        if declared < full {
            set_error("workshop interaction struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let values = unsafe { std::ptr::read_unaligned(request) };
        if values.item_id == 0 || values.account_id == 0 {
            set_error("a workshop interaction needs a non-zero item and account");
            return ScStatus::InvalidArgument;
        }
        let out_declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let out_full = std::mem::size_of::<ScWorkshopInteractionState>() as u32;
        if out_declared < out_full {
            set_error("workshop interaction output struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        let _operation = match crate::admit_engine_operation(&engine_entry) {
            Ok(operation) => operation,
            Err(status) => return status,
        };
        let client = engine_entry.engine.workshop();
        if client.capabilities().is_err() {
            set_error("this engine has no Workshop provider");
            return ScStatus::Unsupported;
        }
        let interaction = sc_content::InteractionRequest {
            item_id: sc_content::WorkshopId::new(values.item_id),
            authorization: sc_content::Authorization {
                account_id: sc_content::AccountId::new(values.account_id),
            },
            enabled: values.enabled != 0,
        };
        let runtime = match crate::session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        // Mutations are network work, so they run on the library runtime and the caller waits on a channel.
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let answer = match capability {
                WorkshopCapability::Subscribe => client.set_subscribed(interaction).await,
                _ => client.set_favorited(interaction).await,
            };
            let _ = sender.send(answer);
        });
        let answer = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the workshop task did not answer");
                return ScStatus::Internal;
            }
        };
        let sourced = match answer {
            Ok(value) => value,
            Err(error) => {
                set_error(error.to_string());
                return ScStatus::Internal;
            }
        };
        let source = source_ordinal_of_report(&sourced.report);
        unsafe {
            std::ptr::write(
                out,
                ScWorkshopInteractionState {
                    struct_size: out_declared,
                    reserved: 0,
                    item_id: sourced.value.item_id.get(),
                    account_id: sourced.value.account_id.get(),
                    enabled: u32::from(sourced.value.enabled),
                    source,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Writes one comment to a Workshop item's public thread (ADR 0033).
///
/// This is the family's first write that changes account-visible state on an item the caller may not own. The
/// text is a bounded caller-owned buffer borrowed only for the call: it is never logged, retained, or reported
/// in an error, and the diagnostic a refusal carries names the shape of the input rather than its bytes. A
/// zero item or thread owner, an empty body, a non-UTF-8 body, and a body past this SDK's ceiling are all
/// caller errors before any provider is consulted. The thread is the public published-file thread the comments
/// read uses, addressed by the same kind and second key, and the service's answer names the comment it created.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, and a typed failure when the
/// provider refuses the write - never a silent success.
///
/// # Safety
/// `text` must be readable for `text_length` bytes when `text_length` is non-zero.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_post_comment(
    engine: u64,
    item_id: u64,
    owner_id: u64,
    text: *const u8,
    text_length: usize,
) -> ScStatus {
    catch_abi(|| {
        if item_id == 0 || owner_id == 0 {
            set_error("a workshop comment needs a non-zero item and thread owner");
            return ScStatus::InvalidArgument;
        }
        // The body is borrowed for this call only; nothing below copies it anywhere but the request.
        let bytes = match unsafe { caller_slice(text, text_length, "workshop comment text") } {
            Ok(bytes) => bytes,
            Err(status) => return status,
        };
        if bytes.is_empty() {
            set_error("a workshop comment needs a non-empty body");
            return ScStatus::InvalidArgument;
        }
        let body = match std::str::from_utf8(bytes) {
            Ok(body) => body,
            Err(_) => {
                set_error("the workshop comment text is not valid UTF-8");
                return ScStatus::InvalidArgument;
            }
        };
        if body.len() > sc_content::MAX_COMMENT_BYTES {
            set_error("the workshop comment text exceeds the byte ceiling");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        let _operation = match crate::admit_engine_operation(&engine_entry) {
            Ok(operation) => operation,
            Err(status) => return status,
        };
        let client = engine_entry.engine.workshop();
        if client.capabilities().is_err() {
            set_error("this engine has no Workshop provider");
            return ScStatus::Unsupported;
        }
        let post = sc_content::CommentPost {
            item_id: sc_content::WorkshopId::new(item_id),
            owner_id: sc_content::AccountId::new(owner_id),
            body: sc_types::Utf8Text::new(body),
        };
        let runtime = match crate::session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        // A write is network work, so it runs on the library runtime and the caller waits on a channel,
        // exactly like the reads and the two mutations.
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let answer = client.post_comment(post).await;
            let _ = sender.send(answer);
        });
        let answer = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the workshop comment write did not answer");
                return ScStatus::Internal;
            }
        };
        match answer {
            Ok(_) => ScStatus::Ok,
            Err(error) => {
                // The core's diagnostic names the refusal and never an input, so no body byte reaches it.
                set_error(error.to_string());
                ScStatus::Internal
            }
        }
    })
}

/// Maps a response's own source report to the shared ordinal space.
///
/// The report always names the source that answered, so a host can show that a value came from a fallback
/// instead of the preferred source.
fn source_ordinal_of_report(report: &SourceReport) -> u32 {
    match report.source {
        sc_content::DataSource::WebApi => workshop_source::WEB_API,
        sc_content::DataSource::Community => workshop_source::COMMUNITY,
        sc_content::DataSource::UnifiedMessages => workshop_source::UNIFIED_MESSAGES,
        sc_content::DataSource::Synthetic => workshop_source::SYNTHETIC,
    }
}

/// Per-item outcome of a multi-ID details read. These ordinals are append-only.
pub mod workshop_details_status {
    pub const OK: u32 = 0;
    pub const NOT_FOUND: u32 = 1;
    pub const ACCESS_DENIED: u32 = 2;
    pub const INVALID: u32 = 3;
    pub const UNSUPPORTED: u32 = 4;
    pub const TEMPORARILY_UNAVAILABLE: u32 = 5;
    pub const INTERNAL: u32 = 6;
}

/// One output slot of [`sc_workshop_details_many`], in the caller's input order.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopDetailsResult {
    pub struct_size: u32,
    pub status: u32,
    pub item_id: u64,
    /// A normal Workshop result handle when `status == OK`, otherwise zero.
    pub result: u64,
    /// The service result for a refused item when present.
    pub service_result: i32,
    pub service_result_present: u32,
}

/// One resolved item, held until the host retires the handle.
///
/// The response's own source travels with the item because `sc_workshop_field_read` reports each field's
/// source on its own; the resolution's source is what a field falls back to when the core gave the field no
/// source of its own. `owner` is the engine the handle was resolved from, so releasing an engine also
/// retires the results it produced, the way every other child handle on this frame dies with its owner.
struct WorkshopResultEntry {
    detail: WorkshopDetail,
    response_source: u32,
    owner: u64,
}

/// The process-local handle table for resolved items.
type ResultRegistry = Mutex<HashMap<u64, WorkshopResultEntry>>;

static WORKSHOP_RESULTS: OnceLock<ResultRegistry> = OnceLock::new();

fn workshop_results() -> &'static ResultRegistry {
    WORKSHOP_RESULTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Retires every resolved item an engine produced. Called when the engine is released.
///
/// A result is a reading of one engine's provider, so it cannot outlive that engine: leaving it readable
/// would let a host keep rendering an answer after the provider that gave it is gone.
pub(crate) fn release_engine_results(owner: u64) {
    if let Ok(mut registry) = lock(workshop_results(), "workshop result") {
        registry.retain(|_, entry| entry.owner != owner);
    }
}

#[cfg(test)]
pub(crate) fn register_result_for_test(detail: WorkshopDetail, response_source: u32) -> u64 {
    let token = next_handle().expect("test handle");
    lock(workshop_results(), "workshop result")
        .expect("workshop result registry")
        .insert(
            token,
            WorkshopResultEntry {
                detail,
                response_source,
                owner: 0,
            },
        );
    token
}

fn details_status(error: &sc_content::WorkshopError) -> u32 {
    match error.code {
        sc_content::WorkshopErrorCode::NotFound => workshop_details_status::NOT_FOUND,
        sc_content::WorkshopErrorCode::AccessDenied
        | sc_content::WorkshopErrorCode::AuthenticationRequired => {
            workshop_details_status::ACCESS_DENIED
        }
        sc_content::WorkshopErrorCode::InvalidInput
        | sc_content::WorkshopErrorCode::LimitExceeded
        | sc_content::WorkshopErrorCode::ProviderContractViolation => {
            workshop_details_status::INVALID
        }
        sc_content::WorkshopErrorCode::Unsupported => workshop_details_status::UNSUPPORTED,
        sc_content::WorkshopErrorCode::RateLimited
        | sc_content::WorkshopErrorCode::TemporarilyUnavailable => {
            workshop_details_status::TEMPORARILY_UNAVAILABLE
        }
        _ => workshop_details_status::INTERNAL,
    }
}

/// Resolves a bounded identity array through one provider/session details call.
///
/// Every output position corresponds to the same input position. A missing or refused item is written as a
/// per-item status and a zero handle; it does not discard successful siblings. Duplicate inputs retain duplicate
/// output positions and each successful position receives its own independently releasable result handle.
///
/// # Safety
/// `item_ids` must be readable for `item_count` identities and `out_results` writable for the same number of
/// records. Every output record must declare at least `sizeof(sc_workshop_details_result)`.
unsafe fn workshop_details_many_into(
    engine: u64,
    item_ids: *const u64,
    item_count: u32,
    app_id: Option<sc_types::AppId>,
    out_results: *mut ScWorkshopDetailsResult,
    out_result_stride: u32,
) -> ScStatus {
    catch_abi(|| {
        if item_count == 0 || item_count as usize > sc_content::MAX_DETAILS_ITEMS {
            set_error("workshop details item count is outside the supported bounds");
            return ScStatus::InvalidArgument;
        }
        if item_ids.is_null() || out_results.is_null() {
            set_error("workshop multi-details needs item and output arrays");
            return ScStatus::InvalidArgument;
        }
        if out_result_stride < std::mem::size_of::<ScWorkshopDetailsResult>() as u32 {
            set_error("workshop multi-details output stride is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let ids = unsafe { std::slice::from_raw_parts(item_ids, item_count as usize) };
        if ids.contains(&0) {
            set_error("a workshop multi-details item must be non-zero");
            return ScStatus::InvalidArgument;
        }
        for index in 0..item_count as usize {
            let declared = unsafe {
                std::ptr::read_unaligned(
                    out_results
                        .cast::<u8>()
                        .add(index * out_result_stride as usize)
                        .cast::<u32>(),
                )
            };
            if declared < std::mem::size_of::<ScWorkshopDetailsResult>() as u32 {
                set_error("workshop multi-details output struct size is below the supported size");
                return ScStatus::InvalidStructSize;
            }
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        let _operation = match crate::admit_engine_operation(&engine_entry) {
            Ok(operation) => operation,
            Err(status) => return status,
        };
        let client = engine_entry.engine.workshop();
        if client.capabilities().is_err() {
            set_error("this engine has no Workshop provider");
            return ScStatus::Unsupported;
        }
        let requested: Vec<_> = ids
            .iter()
            .copied()
            .map(sc_content::WorkshopId::new)
            .collect();
        let runtime = match crate::session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let answer = match app_id {
                Some(app_id) => client.details_many_in_app(&requested, app_id).await,
                None => client.details_many(&requested).await,
            };
            let _ = sender.send(answer);
        });
        let items = match receiver.recv() {
            Ok(Ok(items)) => items,
            Ok(Err(error)) => {
                set_error(error.to_string());
                return ScStatus::Internal;
            }
            Err(_) => {
                set_error("the workshop multi-details read did not answer");
                return ScStatus::Internal;
            }
        };
        let mut registered = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let declared = unsafe {
                std::ptr::read_unaligned(
                    out_results
                        .cast::<u8>()
                        .add(index * out_result_stride as usize)
                        .cast::<u32>(),
                )
            };
            let mut output = ScWorkshopDetailsResult {
                struct_size: declared,
                item_id: item.item_id.get(),
                ..Default::default()
            };
            match item.result {
                Ok(sourced) => {
                    let token = match next_handle() {
                        Ok(token) => token,
                        Err(status) => {
                            if let Ok(mut registry) = lock(workshop_results(), "workshop result") {
                                for token in registered {
                                    registry.remove(&token);
                                }
                            }
                            return status;
                        }
                    };
                    output.status = workshop_details_status::OK;
                    output.result = token;
                    let response_source = source_ordinal_of_report(&sourced.report);
                    match lock(workshop_results(), "workshop result") {
                        Ok(mut registry) => {
                            registry.insert(
                                token,
                                WorkshopResultEntry {
                                    detail: sourced.value,
                                    response_source,
                                    owner: engine,
                                },
                            );
                        }
                        Err(status) => return status,
                    }
                    registered.push(token);
                }
                Err(error) => {
                    output.status = details_status(&error);
                    if let Some(result) = error.service_result {
                        output.service_result = result;
                        output.service_result_present = 1;
                    }
                }
            }
            unsafe {
                std::ptr::write(
                    out_results
                        .cast::<u8>()
                        .add(index * out_result_stride as usize)
                        .cast::<ScWorkshopDetailsResult>(),
                    output,
                )
            };
        }
        ScStatus::Ok
    })
}

/// Resolves multiple item identities in one provider request.
///
/// # Safety
/// `item_ids` must name `item_count` readable identities. `out_results` must name the same number of writable
/// records, each `out_result_stride` bytes apart and at least the current result size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_details_many(
    engine: u64,
    item_ids: *const u64,
    item_count: u32,
    out_results: *mut ScWorkshopDetailsResult,
    out_result_stride: u32,
) -> ScStatus {
    unsafe {
        workshop_details_many_into(
            engine,
            item_ids,
            item_count,
            None,
            out_results,
            out_result_stride,
        )
    }
}

/// Resolves multiple items scoped to the App they belong to in one provider request.
///
/// # Safety
/// `item_ids` must name `item_count` readable identities. `out_results` must name the same number of writable
/// records, each `out_result_stride` bytes apart and at least the current result size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_details_many_in_app(
    engine: u64,
    item_ids: *const u64,
    item_count: u32,
    app_id: u64,
    out_results: *mut ScWorkshopDetailsResult,
    out_result_stride: u32,
) -> ScStatus {
    if app_id == 0 || u32::try_from(app_id).is_err() {
        set_error("a workshop multi-details App must fit the non-zero protocol field");
        return ScStatus::InvalidArgument;
    }
    unsafe {
        workshop_details_many_into(
            engine,
            item_ids,
            item_count,
            Some(sc_types::AppId::new(app_id)),
            out_results,
            out_result_stride,
        )
    }
}

/// Resolves one item's details into a result handle (ADR 0029).
///
/// The item is resolved once and held by the library until the result is closed. This read names no App, so
/// the service answers the unscoped question; [`sc_workshop_details_in_app`] is the scoped one.
///
/// # Safety
/// `engine` must be a live engine handle and `out_result` must point to writable storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_details(
    engine: u64,
    item_id: u64,
    out_result: *mut u64,
) -> ScStatus {
    unsafe { workshop_details_into(engine, item_id, None, out_result) }
}

/// Resolves one item's details scoped to the App it belongs to.
///
/// A Workshop item is addressed within an App, and a details read that names none can come back without the
/// item at all - the intermittent "did not return this Workshop item" a device run reported. Everything else
/// matches [`sc_workshop_details`], including the handle's lifetime and the fields it reports.
///
/// # Safety
/// `engine` must be a live engine handle and `out_result` must point to writable storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_details_in_app(
    engine: u64,
    item_id: u64,
    app_id: u64,
    out_result: *mut u64,
) -> ScStatus {
    unsafe { workshop_details_into(engine, item_id, Some(app_id), out_result) }
}

/// Resolves one Workshop item into a result handle (ADR 0029), with or without an App.
///
/// The item is resolved once, on the library runtime, and the `WorkshopDetail` is held until
/// [`sc_workshop_result_release`] retires it. The resolution's own source is kept with the item so a host
/// can show that an answer came from a fallback. A field is then read one at a time with
/// [`sc_workshop_field_read`] / [`sc_workshop_text_copy`], which is what keeps an unavailable field a
/// per-field reading instead of a struct that half-fills.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, and a typed failure when the
/// provider refuses the read or the runtime cannot run it - never a silent zero handle.
///
/// # Safety
/// `out_result` must point to writable storage for one handle.
unsafe fn workshop_details_into(
    engine: u64,
    item_id: u64,
    app_id: Option<u64>,
    out_result: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_result.is_null() {
            set_error("workshop details output is null");
            return ScStatus::InvalidArgument;
        }
        if item_id == 0 {
            set_error("a workshop details read needs a non-zero item");
            return ScStatus::InvalidArgument;
        }
        // The scoped entry point's whole contract is the App it names, so a zero App is a caller error rather
        // than a silent fallback to the unscoped question `sc_workshop_details` already answers.
        if matches!(app_id, Some(0)) {
            set_error("a scoped workshop details read needs a non-zero app");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        let _operation = match crate::admit_engine_operation(&engine_entry) {
            Ok(operation) => operation,
            Err(status) => return status,
        };
        let client = engine_entry.engine.workshop();
        if client.capabilities().is_err() {
            set_error("this engine has no Workshop provider");
            return ScStatus::Unsupported;
        }
        let token = match next_handle() {
            Ok(token) => token,
            Err(status) => return status,
        };
        let runtime = match crate::session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        // A read is network work, so it runs on the library runtime and the caller waits on a channel,
        // exactly like the two mutations.
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let item = sc_content::WorkshopId::new(item_id);
            let answer = match app_id {
                Some(app_id) => {
                    client
                        .details_in_app(item, sc_types::AppId::new(app_id))
                        .await
                }
                None => client.details(item).await,
            };
            let _ = sender.send(answer);
        });
        let answer = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the workshop read did not answer");
                return ScStatus::Internal;
            }
        };
        let sourced = match answer {
            Ok(value) => value,
            Err(error) => {
                set_error(error.to_string());
                return ScStatus::Internal;
            }
        };
        let response_source = source_ordinal_of_report(&sourced.report);
        match lock(workshop_results(), "workshop result") {
            Ok(mut registry) => registry.insert(
                token,
                WorkshopResultEntry {
                    detail: sourced.value,
                    response_source,
                    owner: engine,
                },
            ),
            Err(status) => return status,
        };
        unsafe { *out_result = token };
        ScStatus::Ok
    })
}

/// Reads one field of a resolved item into a versioned value.
///
/// `state` is one of `workshop_field`'s four ordinals, so "the provider does not know", "the provider
/// cannot answer this" and "this needs an authorization you lack" stay distinct readings. `detail` carries
/// the capability ordinal for `UNSUPPORTED` and the authorization ordinal for `DENIED`. A scalar field
/// reports its number in `value`; a text field reports its byte length in `length` and is copied with
/// [`sc_workshop_text_copy`]. A field ordinal this release does not define is a caller error.
///
/// # Safety
/// `out` must point to a writable `sc_workshop_field_value` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_field_read(
    result: u64,
    field_ordinal: u32,
    out: *mut ScWorkshopFieldValue,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("workshop field output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopFieldValue>() as u32;
        if declared < full {
            set_error("workshop field struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // The guard is held for the whole mapping so a release cannot free the item mid-read; the item is
        // already resolved, so nothing that blocks or calls back into the host runs while it is held.
        let field = match lock(workshop_results(), "workshop result") {
            Ok(registry) => match registry.get(&result) {
                Some(entry) => field_of(&entry.detail, entry.response_source, field_ordinal),
                None => Err(invalid_handle("workshop result")),
            },
            Err(status) => Err(status),
        };
        let mut value = match field {
            Ok(value) => value,
            Err(status) => return status,
        };
        value.struct_size = declared;
        unsafe { std::ptr::write(out, value) };
        ScStatus::Ok
    })
}

/// The reading under construction, so each field arm is one statement instead of four assignments.
struct FieldReading(ScWorkshopFieldValue);

impl FieldReading {
    /// The "nothing reported yet" reading a field arm starts from.
    fn new() -> Self {
        Self(ScWorkshopFieldValue::default())
    }

    /// The identity a resolution already matched. The core wraps no `Field` around it, so it is present
    /// whenever the handle exists and its source is the source that answered the resolution.
    fn identity(value: u64, response_source: u32) -> Self {
        let mut reading = Self::new();
        reading.0.state = workshop_field::VALUE;
        reading.0.source = response_source;
        reading.0.value = value;
        reading
    }

    fn into_value(self) -> ScWorkshopFieldValue {
        self.0
    }

    /// Reads a scalar field. `detail` keeps the capability or authorization ordinal an unavailable state
    /// named; a present value reports its number in `value` and zero detail.
    ///
    /// `resolve` is applied only to a present value, so an unavailable field never invents a number. A
    /// resolver that returns `None` means the present value has no number in this release's vocabulary, which
    /// is reported as unknown rather than as zero.
    fn set<T, U>(&mut self, field: &Field<T>, fallback: u32, resolve: impl FnOnce(&T) -> Option<U>)
    where
        U: FieldValue,
    {
        let (state, source, detail) = field_state(field, fallback);
        let value = match field {
            Field::Value { value, .. } => match resolve(value) {
                Some(value) => value.field_value(),
                // A value this release cannot name is reported the same way an absent one is, because
                // inventing a number a host would act on is worse than reporting the reading is unavailable.
                None => {
                    self.0.state = workshop_field::UNKNOWN;
                    self.0.source = source;
                    self.0.detail = 0;
                    return;
                }
            },
            _ => 0,
        };
        self.0.state = state;
        self.0.source = source;
        self.0.detail = detail;
        self.0.value = value;
    }

    /// Reads a text field, which has a byte length instead of a value and is copied with
    /// [`sc_workshop_text_copy`] or [`sc_workshop_page_text_copy`].
    fn set_text<T>(&mut self, field: &Field<T>, fallback: u32)
    where
        T: AsRef<str>,
    {
        let (state, source, detail) = field_state(field, fallback);
        let length = match field {
            Field::Value { value, .. } => value.as_ref().len() as u64,
            _ => 0,
        };
        self.0.state = state;
        self.0.source = source;
        self.0.detail = detail;
        self.0.length = length;
    }
}

/// The summary rows of the field table: one ordinal in, one versioned reading out.
///
/// This is the half of the table that a page's [`WorkshopSummary`] actually carries, and both reads share it:
/// `details` reaches it through [`field_of`] and a page item through [`sc_workshop_page_field_read`]. Every
/// arm goes through [`FieldReading`], so the four presence states, the source that reported them, and the
/// state's detail are mapped in exactly one place and a new field is one ordinal plus one arm.
fn summary_field(
    summary: &WorkshopSummary,
    response_source: u32,
    field_ordinal: u32,
) -> Result<ScWorkshopFieldValue, ScStatus> {
    let reading = match field_ordinal {
        workshop_item_field::ITEM => FieldReading::identity(summary.id.get(), response_source),
        workshop_item_field::APP => {
            let mut reading = FieldReading::new();
            reading.set(&summary.app_id, response_source, |app| Some(app.get()));
            reading
        }
        workshop_item_field::CONTENT_TYPE => {
            let mut reading = FieldReading::new();
            reading.set(&summary.content_type, response_source, |kind| {
                Some(content_type_ordinal(*kind))
            });
            reading
        }
        workshop_item_field::TITLE => {
            let mut reading = FieldReading::new();
            reading.set_text(&summary.title, response_source);
            reading
        }
        workshop_item_field::AUTHOR => {
            let mut reading = FieldReading::new();
            reading.set(&summary.author_id, response_source, |id| Some(id.get()));
            reading
        }
        workshop_item_field::PREVIEW_URL => {
            let mut reading = FieldReading::new();
            reading.set_text(&summary.preview_url, response_source);
            reading
        }
        workshop_item_field::TAG_COUNT => {
            let mut reading = FieldReading::new();
            reading.set(&summary.tags, response_source, |tags| {
                Some(tags.len() as u64)
            });
            reading
        }
        workshop_item_field::SUBSCRIPTIONS => {
            let mut reading = FieldReading::new();
            reading.set(&summary.subscriptions, response_source, |count| {
                Some(*count)
            });
            reading
        }
        workshop_item_field::FAVOURITES => {
            let mut reading = FieldReading::new();
            reading.set(&summary.favorites, response_source, |count| Some(*count));
            reading
        }
        workshop_item_field::UPDATED_AT => {
            let mut reading = FieldReading::new();
            reading.set(&summary.updated_at_unix_ms, response_source, |stamp| {
                Some(*stamp)
            });
            reading
        }
        // The one row past `UPDATED_AT` a page item can answer. Appending it here, rather than only in the
        // details half, is deliberate: a page row that could not report views would make the detail header
        // depend on which call produced the item.
        workshop_item_field::VIEWS => {
            let mut reading = FieldReading::new();
            reading.set(&summary.views, response_source, |views| Some(*views));
            reading
        }
        // A page row carries the size exactly when the read asked the service for the item's metadata, which
        // every read this SDK issues does; a row from a response that omitted it stays unavailable rather
        // than reporting a zero.
        workshop_item_field::FILE_SIZE => {
            let mut reading = FieldReading::new();
            reading.set(&summary.file_size, response_source, |size| Some(*size));
            reading
        }
        _ => {
            set_error("workshop field ordinal is not defined by this release");
            return Err(ScStatus::InvalidArgument);
        }
    };
    Ok(reading.into_value())
}

/// The whole `details` field table: the summary rows, then the rows only a resolved item carries.
///
/// The summary half is [`summary_field`], so the ordinals a page item shares with an item are read through
/// exactly the same arm as the details operation reads them.
fn field_of(
    detail: &WorkshopDetail,
    response_source: u32,
    field_ordinal: u32,
) -> Result<ScWorkshopFieldValue, ScStatus> {
    match field_ordinal {
        workshop_item_field::DESCRIPTION => {
            let mut reading = FieldReading::new();
            reading.set_text(&detail.description, response_source);
            Ok(reading.into_value())
        }
        workshop_item_field::CREATED_AT => {
            let mut reading = FieldReading::new();
            reading.set(&detail.created_at_unix_ms, response_source, |stamp| {
                Some(*stamp)
            });
            Ok(reading.into_value())
        }
        workshop_item_field::FILE_SIZE => {
            let mut reading = FieldReading::new();
            reading.set(&detail.file_size, response_source, |size| Some(*size));
            Ok(reading.into_value())
        }
        workshop_item_field::VISIBILITY => {
            let mut reading = FieldReading::new();
            // The core's filter vocabulary covers one case the ABI's does not (any visibility), so a value
            // that has no ordinal is reported as unknown rather than as an invented number.
            reading.set(&detail.visibility, response_source, |visibility| {
                visibility_ordinal(*visibility)
            });
            Ok(reading.into_value())
        }
        workshop_item_field::SUBSCRIBED => {
            let mut reading = FieldReading::new();
            reading.set(&detail.interaction.subscribed, response_source, |value| {
                Some(u64::from(*value))
            });
            Ok(reading.into_value())
        }
        workshop_item_field::FAVOURITED => {
            let mut reading = FieldReading::new();
            reading.set(&detail.interaction.favorited, response_source, |value| {
                Some(u64::from(*value))
            });
            Ok(reading.into_value())
        }
        workshop_item_field::CONTENT_MANIFEST => {
            let mut reading = FieldReading::new();
            reading.set(&detail.content_manifest, response_source, |manifest| {
                Some(manifest.get())
            });
            Ok(reading.into_value())
        }
        other => summary_field(&detail.summary, response_source, other),
    }
}

/// The comment field table: one `workshop_comment_field` ordinal in, one versioned reading out.
///
/// Every arm goes through [`FieldReading`], so a comment reports the same four presence states, the same
/// source, and the same state detail the item tables report. A comment's `id` and `item_id` are identities
/// the core does not wrap in a `Field`, so they are present whenever the handle is and report the response's
/// own source, exactly as the summary identity does; `author`, `body`, `created_at`, and `updated_at` keep
/// the core's per-field states. An ordinal this release does not define is a caller error.
fn comment_field(
    comment: &WorkshopComment,
    response_source: u32,
    field_ordinal: u32,
) -> Result<ScWorkshopFieldValue, ScStatus> {
    let reading = match field_ordinal {
        workshop_comment_field::ID => FieldReading::identity(comment.id.get(), response_source),
        workshop_comment_field::ITEM => {
            FieldReading::identity(comment.item_id.get(), response_source)
        }
        workshop_comment_field::AUTHOR => {
            let mut reading = FieldReading::new();
            reading.set(&comment.author_id, response_source, |id| Some(id.get()));
            reading
        }
        workshop_comment_field::BODY => {
            let mut reading = FieldReading::new();
            reading.set_text(&comment.body, response_source);
            reading
        }
        workshop_comment_field::CREATED_AT => {
            let mut reading = FieldReading::new();
            reading.set(&comment.created_at_unix_ms, response_source, |stamp| {
                Some(*stamp)
            });
            reading
        }
        workshop_comment_field::UPDATED_AT => {
            let mut reading = FieldReading::new();
            reading.set(&comment.updated_at_unix_ms, response_source, |stamp| {
                Some(*stamp)
            });
            reading
        }
        _ => {
            set_error("workshop comment field ordinal is not defined by this release");
            return Err(ScStatus::InvalidArgument);
        }
    };
    Ok(reading.into_value())
}

/// Copies one text field of a resolved item into caller-owned memory.
///
/// This is the frame's existing two-pass rule, exactly as `sc_last_error_message` states it: capacity zero
/// with a null buffer writes the byte length and answers `SC_STATUS_INVALID_ARGUMENT`, which is how a host
/// measures before it allocates; a buffer below that length copies what fits, reports the full length, and
/// answers the same status rather than truncating silently; a buffer of at least that length copies the
/// bytes and succeeds. A text field that is absent or unavailable copies nothing and reports a zero length,
/// and the field's own state is read with [`sc_workshop_field_read`].
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes when non-null and `out_length` must point to writable
/// storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_text_copy(
    result: u64,
    field_ordinal: u32,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("workshop text length output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && buffer.is_null() {
            set_error("workshop text buffer is null");
            return ScStatus::InvalidArgument;
        }
        match field_ordinal {
            workshop_text_field::TITLE
            | workshop_text_field::DESCRIPTION
            | workshop_text_field::PREVIEW_URL => {}
            _ => {
                set_error("workshop text field ordinal is not defined by this release");
                return ScStatus::InvalidArgument;
            }
        }
        // The guard is held only for the copy, so nothing the host supplied runs while a registry lock is
        // held. An absent or unavailable field has no bytes: its state is what a host reads, not its length.
        let guard = match lock(workshop_results(), "workshop result") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&result) else {
            return invalid_handle("workshop result");
        };
        let text = field_text_for(&entry.detail, field_ordinal);
        copy_text(text, buffer, capacity, out_length)
    })
}

/// Reports how many ordered children a resolved collection states (ADR 0033).
///
/// A collection's children are part of the same details response the item is resolved from, so this reads the
/// details result handle rather than opening a second kind. The count is the length of the list the response
/// stated, ordered by the service's own `sortorder` ascending; an item whose response stated no children
/// reports zero, and an item that is not a collection reports zero too, because a repeated field the response
/// did not carry is empty rather than unknown.
///
/// # Safety
/// `out_count` must point to writable storage for one `u32`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_result_child_count(
    result: u64,
    out_count: *mut u32,
) -> ScStatus {
    catch_abi(|| {
        if out_count.is_null() {
            set_error("workshop child count output is null");
            return ScStatus::InvalidArgument;
        }
        // The guard is held only for the read, so nothing the host supplied runs while a registry lock is
        // held.
        let guard = match lock(workshop_results(), "workshop result") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&result) else {
            return invalid_handle("workshop result");
        };
        let count = match &entry.detail.children {
            Field::Value { value, .. } => match u32::try_from(value.len()) {
                Ok(count) => count,
                Err(_) => {
                    set_error("workshop child count cannot be represented");
                    return ScStatus::Internal;
                }
            },
            _ => 0,
        };
        unsafe { *out_count = count };
        ScStatus::Ok
    })
}

/// Reads one child identity of a resolved collection (ADR 0033).
///
/// The child is reported as the identity the collection lists it under; the order is the one
/// [`sc_workshop_result_child_count`] bounds, ordered by the response's own `sortorder` ascending. An index
/// outside the stated list is a caller error, exactly as a page item index is, and the count is what tells a
/// host how many are readable.
///
/// # Safety
/// `out_value` must point to writable storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_result_child_read(
    result: u64,
    index: u32,
    out_value: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_value.is_null() {
            set_error("workshop child output is null");
            return ScStatus::InvalidArgument;
        }
        // The guard is held only for the read, so nothing the host supplied runs while a registry lock is
        // held.
        let guard = match lock(workshop_results(), "workshop result") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&result) else {
            return invalid_handle("workshop result");
        };
        let Field::Value { value, .. } = &entry.detail.children else {
            return invalid_child_index(index, 0);
        };
        let Some(child) = value.get(index as usize) else {
            return invalid_child_index(index, value.len());
        };
        unsafe { *out_value = child.get() };
        ScStatus::Ok
    })
}

/// Copies one tag of a resolved item into caller-owned memory (ADR 0033).
///
/// The count is the row [`workshop_item_field::TAG_COUNT`] reports; this is the text half of that ordinal, so
/// a page whose rows report a tag count can also read the tag strings rather than only the number. The two
/// tags are never joined into one delimiter string: a host that needs a single string joins the copies itself.
/// This is the same two-pass rule [`sc_workshop_text_copy`] follows, and the tag list is read in the order the
/// service reported it. An index outside the stated list is a caller error, and an item that stated no tags has
/// no index at all.
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes when non-null and `out_length` must point to writable
/// storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_result_tag_text_copy(
    result: u64,
    tag_index: u32,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("workshop tag text length output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && buffer.is_null() {
            set_error("workshop tag text buffer is null");
            return ScStatus::InvalidArgument;
        }
        // The guard is held only for the copy, so nothing the host supplied runs while a registry lock is
        // held.
        let guard = match lock(workshop_results(), "workshop result") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&result) else {
            return invalid_handle("workshop result");
        };
        let text = match &entry.detail.summary.tags {
            Field::Value { value, .. } => match value.get(tag_index as usize) {
                Some(tag) => Some(tag.as_str()),
                None => return invalid_tag_index(tag_index, value.len()),
            },
            _ => return invalid_tag_index(tag_index, 0),
        };
        copy_text(text, buffer, capacity, out_length)
    })
}

/// Retires a resolved item. Repeating release reports invalid handle and never dereferences it.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_result_release(result: u64) -> ScStatus {
    catch_abi(|| match lock(workshop_results(), "workshop result") {
        Ok(mut registry) => match registry.remove(&result) {
            Some(_) => ScStatus::Ok,
            None => invalid_handle("workshop result"),
        },
        Err(status) => status,
    })
}

/// One tag in a search request: a pointer into caller memory and its byte length.
///
/// The tag list is an array of these rather than one packed blob, so a host that already holds its tags
/// separately passes them without joining and re-splitting them, and the SDK never has to guess at a
/// separator that a tag could legitimately contain.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScWorkshopSearchTag {
    pub struct_size: u32,
    /// Zero asks for the tag, one excludes it, and any other value is a caller error.
    ///
    /// This reuses the struct's spare word, so the layout is unchanged and a caller that leaves it zero asks
    /// for the tag exactly as it did before. Both halves of a filter vocabulary travel in one array because the
    /// service's own request carries both: a host that can only ask for tags cannot express "any rating but
    /// this one", and a page the host then trims itself is a page whose size the product's paging cannot trust.
    pub exclude: u32,
    /// The tag's UTF-8 bytes, borrowed for the duration of the call.
    pub value: *const u8,
    pub value_length: usize,
}

impl Default for ScWorkshopSearchTag {
    fn default() -> Self {
        Self {
            struct_size: 0,
            exclude: 0,
            value: std::ptr::null(),
            value_length: 0,
        }
    }
}

/// One tag group in a search request: an item must carry at least one of these tags.
///
/// A group is a list of alternatives, which is what a discover route states ("one of these genres") rather than
/// the "all of these" a required tag list means. The words inside a group travel as the same records the tag
/// array uses, so one vocabulary has one shape.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScWorkshopTagGroup {
    pub struct_size: u32,
    pub reserved: u32,
    /// Array of [`ScWorkshopSearchTag`], or null when `tag_count` is zero. Every entry must ask for its tag.
    pub tags: *const ScWorkshopSearchTag,
    pub tag_count: u32,
}

impl Default for ScWorkshopTagGroup {
    fn default() -> Self {
        Self {
            struct_size: 0,
            reserved: 0,
            tags: std::ptr::null(),
            tag_count: 0,
        }
    }
}

/// A versioned Workshop browse/search request, carrying only what a host knows.
///
/// `app_id` is the App to filter by and zero means every App the provider can serve. `sort` is a
/// `workshop_sort` ordinal, `trend_window` a `workshop_trend_window` ordinal, and `content_types` an array of
/// `workshop_content_type` ordinals; zero of them means the SDK's default of "no content-type restriction".
/// `query_text` is absent when its length is zero. `page_offset` and `page_size` are the cursor the response
/// starts at and the hard ceiling on its item count; the provider may answer with fewer items at the end of a
/// result set. The whole struct is required, so a caller either knows this family or does not call it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScWorkshopSearchRequest {
    pub struct_size: u32,
    /// Inclusive lower bound on an item's creation time in epoch seconds, or zero for no bound.
    ///
    /// This, `created_before`, and `language` reuse the struct's spare words, so the layout is unchanged and a
    /// caller that leaves them zero asks exactly the question it asked before. A window is one field per bound
    /// because a bound the caller did not name must stay absent: zero is the epoch, which is a window.
    pub created_after: u32,
    /// The App the browse or search is scoped to; zero means every App.
    pub app_id: u32,
    pub sort: u32,
    pub trend_window: u32,
    pub page_size: u32,
    /// The zero-based item cursor this page starts at.
    pub page_offset: u32,
    /// Array of `workshop_content_type` ordinals, or null when `content_type_count` is zero.
    pub content_types: *const u32,
    pub content_type_count: u32,
    /// Inclusive upper bound on an item's creation time in epoch seconds, or zero for no bound.
    pub created_before: u32,
    /// The query text's UTF-8 bytes, or null when `query_text_length` is zero.
    pub query_text: *const u8,
    pub query_text_length: usize,
    /// Array of [`ScWorkshopSearchTag`], or null when `tag_count` is zero.
    pub tags: *const ScWorkshopSearchTag,
    pub tag_count: u32,
    /// The language the service should answer text in, or zero for the service's own default.
    pub language: i32,
    /// Array of [`ScWorkshopTagGroup`], or null when `tag_group_count` is zero.
    ///
    /// Appended after the first release of this struct, so a caller compiled against the earlier layout keeps
    /// working: its smaller `struct_size` means there are no tag groups, exactly as the earlier release read it.
    pub tag_groups: *const ScWorkshopTagGroup,
    pub tag_group_count: u32,
    pub reserved4: u32,
}

impl Default for ScWorkshopSearchRequest {
    fn default() -> Self {
        Self {
            struct_size: 0,
            created_after: 0,
            app_id: 0,
            sort: 0,
            trend_window: 0,
            page_size: 0,
            page_offset: 0,
            content_types: std::ptr::null(),
            content_type_count: 0,
            created_before: 0,
            query_text: std::ptr::null(),
            query_text_length: 0,
            tags: std::ptr::null(),
            tag_count: 0,
            language: 0,
            tag_groups: std::ptr::null(),
            tag_group_count: 0,
            reserved4: 0,
        }
    }
}

/// The search request as the first release declared it, kept so its prefix can be read for every accepted size.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ScWorkshopSearchRequestPrefix {
    struct_size: u32,
    created_after: u32,
    app_id: u32,
    sort: u32,
    trend_window: u32,
    page_size: u32,
    page_offset: u32,
    content_types: *const u32,
    content_type_count: u32,
    created_before: u32,
    query_text: *const u8,
    query_text_length: usize,
    tags: *const ScWorkshopSearchTag,
    tag_count: u32,
    language: i32,
}

impl Default for ScWorkshopSearchRequestPrefix {
    fn default() -> Self {
        Self {
            struct_size: 0,
            created_after: 0,
            app_id: 0,
            sort: 0,
            trend_window: 0,
            page_size: 0,
            page_offset: 0,
            content_types: std::ptr::null(),
            content_type_count: 0,
            created_before: 0,
            query_text: std::ptr::null(),
            query_text_length: 0,
            tags: std::ptr::null(),
            tag_count: 0,
            language: 0,
        }
    }
}

/// What one resolved page reports about itself, apart from its items.
///
/// `next_offset` is the cursor a host passes as the next request's `page_offset`, and is zero when the
/// provider reported no further page. `total` is the result set's total item count as the provider reported
/// it, and is zero when the provider reported none or could not say. `source` is the `workshop_source`
/// ordinal that answered the search, so a host can show that a page came from a fallback. Both numbers are
/// clamped to `u32::MAX` rather than wrapping when a provider reports one this frame cannot hold, because a
/// host paginates on them and a wrapped cursor would silently revisit or skip items.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopSearchPage {
    pub struct_size: u32,
    pub reserved: u32,
    pub next_offset: u32,
    pub total: u32,
    pub source: u32,
    pub reserved2: u32,
}

/// A versioned request for one author's published items, carrying only what a host knows.
///
/// `author_id` is the account whose profile screen is open and must be non-zero. `content_types` is an array of
/// `workshop_content_type` ordinals - the same numbering a content-type field read reports - and zero of them
/// means "no content-type restriction". `page_offset` and `page_size` are the cursor the response starts at and
/// the hard ceiling on its item count, exactly as [`ScWorkshopSearchRequest`] defines them. The ABI request
/// carries no ordering: the product's profile screen shows one author's items in the provider's own default
/// order, so the SDK asks the core for its default rather than inventing a ranking the host did not send. The
/// whole struct is required, so a caller either knows this family or does not call it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScWorkshopAuthorRequest {
    pub struct_size: u32,
    pub reserved: u32,
    /// The account whose published items are listed; must be non-zero.
    pub author_id: u64,
    pub page_size: u32,
    /// The zero-based item cursor this page starts at.
    pub page_offset: u32,
    /// Array of `workshop_content_type` ordinals, or null when `content_type_count` is zero.
    pub content_types: *const u32,
    pub content_type_count: u32,
    pub reserved2: u32,
}

impl Default for ScWorkshopAuthorRequest {
    fn default() -> Self {
        Self {
            struct_size: 0,
            reserved: 0,
            author_id: 0,
            page_size: 0,
            page_offset: 0,
            content_types: std::ptr::null(),
            content_type_count: 0,
            reserved2: 0,
        }
    }
}

/// A versioned request for the signed-in account's own Workshop items.
///
/// `account_id` is the acting account - an identifier the host already knows, never a credential - and is both
/// the account the query targets and the account it is authorized as, which is the one pair the core accepts.
/// `list` is a [`workshop_personal_list`] ordinal naming the collection; a number this release does not define
/// is a caller error rather than a silent fallback to published items. `page_offset` and `page_size` are the
/// cursor the response starts at and the hard ceiling on its item count. As with the author request, the
/// the original 32-byte prefix defaults to service ordering; ABI 48 appends optional `sort`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopPersonalRequest {
    pub struct_size: u32,
    pub reserved: u32,
    /// The acting account, and the account the list belongs to; must be non-zero.
    pub account_id: u64,
    /// A [`workshop_personal_list`] ordinal.
    pub list: u32,
    pub page_size: u32,
    /// The zero-based item cursor this page starts at.
    pub page_offset: u32,
    /// The App whose Workshop the list is scoped to, or zero for the account's files across every App.
    ///
    /// The service answers a personal read within an App: an unscoped read omits the item's own tags and
    /// file type, which is what leaves a page row untyped and, on the Android product, without its video
    /// play action. This field reuses the struct's spare word, so the layout is unchanged and a caller that
    /// leaves it zero asks exactly the question it asked before.
    pub app_id: u32,
    /// Optional ABI 48 tail; zero omits sortmethod.
    pub sort: u32,
    pub reserved2: u32,
}

/// A versioned request for one item's comment list.
///
/// `item_id` is the item whose detail screen is open and must be non-zero. `sort` is a
/// [`workshop_comment_sort`] ordinal; a number this release does not define is a caller error rather than a
/// silent substitution, because the returned page would then be ordered differently than the host asked.
/// `page_offset` and `page_size` are the cursor the response starts at and the hard ceiling on its item count.
/// Comments need no authorization of their own - the core's `comments` call takes only the item - so the
/// request carries no account, and the SDK does not invent one. The whole struct is required.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScWorkshopCommentsRequest {
    pub struct_size: u32,
    pub reserved: u32,
    /// The item whose comments are listed; must be non-zero.
    pub item_id: u64,
    /// A [`workshop_comment_sort`] ordinal.
    pub sort: u32,
    pub page_size: u32,
    /// The zero-based comment cursor this page starts at.
    pub page_offset: u32,
    pub reserved2: u32,
}

/// The items one resolved page holds.
///
/// A page is one list, but the family's paged reads do not all return the same item: a browse, search, author,
/// or personal read returns `WorkshopSummary` values, while `comments` returns `WorkshopComment` values. They
/// share one handle table, one count, one state, and one release - the response-level readings do not depend
/// on the item type - so the entry carries which list it is and the type-specific field readers accept only
/// the list whose ordinal space they speak.
enum PageItems {
    Summaries(Vec<WorkshopSummary>),
    Comments(Vec<WorkshopComment>),
}

impl PageItems {
    /// The page's item count, which bounds every item index a host may pass.
    fn len(&self) -> usize {
        match self {
            PageItems::Summaries(items) => items.len(),
            PageItems::Comments(items) => items.len(),
        }
    }

    /// The summaries, when this page holds them. A summary read of a comment page is a caller error.
    fn summaries(&self) -> Option<&[WorkshopSummary]> {
        match self {
            PageItems::Summaries(items) => Some(items),
            PageItems::Comments(_) => None,
        }
    }

    /// The comments, when this page holds them. A comment read of a summary page is a caller error.
    fn comments(&self) -> Option<&[WorkshopComment]> {
        match self {
            PageItems::Comments(items) => Some(items),
            PageItems::Summaries(_) => None,
        }
    }
}

/// One resolved page of Workshop items, held until the host retires the handle.
///
/// The page's own source travels with the items because `sc_workshop_page_field_read` reports each field's
/// source on its own; the read's source is what a field falls back to when the core gave the field no
/// source of its own. `total` and `next` are the page's response-level fields, reported through
/// [`sc_workshop_page_state`]. `owner` is the engine the page was resolved from, so releasing an engine also
/// retires the pages it produced, exactly like the result handles.
struct WorkshopPageEntry {
    items: PageItems,
    response_source: u32,
    total: Option<u64>,
    next: Option<u64>,
    owner: u64,
}

/// The process-local handle table for resolved pages.
type PageRegistry = Mutex<HashMap<u64, WorkshopPageEntry>>;

static WORKSHOP_PAGES: OnceLock<PageRegistry> = OnceLock::new();

fn workshop_pages() -> &'static PageRegistry {
    WORKSHOP_PAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Retires every resolved page an engine produced. Called when the engine is released.
///
/// A page is a reading of one engine's provider, so it cannot outlive that engine: leaving it readable
/// would let a host keep rendering an answer after the provider that gave it is gone.
pub(crate) fn release_engine_pages(owner: u64) {
    if let Ok(mut registry) = lock(workshop_pages(), "workshop page") {
        registry.retain(|_, entry| entry.owner != owner);
    }
}

/// Registers a page for the test fixtures, going through the same table the operations use.
#[cfg(test)]
fn register_page(
    items: PageItems,
    response_source: u32,
    total: Option<u64>,
    next: Option<u64>,
    owner: u64,
) -> u64 {
    let token = next_handle().expect("test handle");
    lock(workshop_pages(), "workshop page")
        .expect("workshop page registry")
        .insert(
            token,
            WorkshopPageEntry {
                items,
                response_source,
                total,
                next,
                owner,
            },
        );
    token
}

#[cfg(test)]
pub(crate) fn register_page_for_test(items: Vec<WorkshopSummary>, response_source: u32) -> u64 {
    register_page_for_test_for_owner(items, response_source, None, None, 0)
}

#[cfg(test)]
pub(crate) fn register_page_for_test_for_owner(
    items: Vec<WorkshopSummary>,
    response_source: u32,
    total: Option<u64>,
    next: Option<u64>,
    owner: u64,
) -> u64 {
    register_page(
        PageItems::Summaries(items),
        response_source,
        total,
        next,
        owner,
    )
}

#[cfg(test)]
pub(crate) fn register_comment_page_for_test(
    items: Vec<WorkshopComment>,
    response_source: u32,
    total: Option<u64>,
    next: Option<u64>,
    owner: u64,
) -> u64 {
    register_page(
        PageItems::Comments(items),
        response_source,
        total,
        next,
        owner,
    )
}

/// Borrows a caller-supplied slice, checking the one pair rule every pointer-and-length field follows: a
/// zero length means "absent" whatever the pointer holds, and a non-zero length with a null pointer is a
/// caller error rather than a dereference.
unsafe fn caller_slice<'a, T>(
    pointer: *const T,
    length: usize,
    label: &str,
) -> Result<&'a [T], ScStatus> {
    if length == 0 {
        return Ok(&[]);
    }
    if pointer.is_null() {
        set_error(format!("{label} is null for a non-zero length"));
        return Err(ScStatus::InvalidArgument);
    }
    Ok(unsafe { std::slice::from_raw_parts(pointer, length) })
}

/// Reads one request's query text, which is absent when it has no bytes.
unsafe fn request_text(request: &ScWorkshopSearchRequest) -> Result<Option<String>, ScStatus> {
    let bytes = unsafe {
        caller_slice(
            request.query_text,
            request.query_text_length,
            "workshop query text",
        )?
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| {
        set_error("the workshop query text is not valid UTF-8");
        ScStatus::InvalidArgument
    })?;
    Ok(Some(text.to_owned()))
}

/// The two halves of one request's tag filter: the tags it asks for, and the tags it excludes.
///
/// One array carries both, so an entry's `exclude` word decides which half it belongs to; the order the host
/// supplied is kept inside each half.
unsafe fn request_tags(
    request: &ScWorkshopSearchRequest,
) -> Result<(Vec<sc_content::WorkshopTag>, Vec<sc_content::WorkshopTag>), ScStatus> {
    let entries = usize::try_from(request.tag_count).map_err(|_| {
        set_error("workshop tag count is too large");
        ScStatus::InvalidArgument
    })?;
    let entries = unsafe { caller_slice(request.tags, entries, "workshop tag list")? };
    let mut tags = Vec::with_capacity(entries.len());
    let mut excluded_tags = Vec::with_capacity(entries.len());
    for entry in entries {
        let declared = entry.struct_size;
        let full = std::mem::size_of::<ScWorkshopSearchTag>() as u32;
        if declared < full {
            set_error("workshop tag struct size is below the supported size");
            return Err(ScStatus::InvalidStructSize);
        }
        let bytes = unsafe { caller_slice(entry.value, entry.value_length, "workshop tag value")? };
        let text = std::str::from_utf8(bytes).map_err(|_| {
            set_error("a workshop tag is not valid UTF-8");
            ScStatus::InvalidArgument
        })?;
        // The core's own tag constructor is the one validator: an empty tag, one over the byte ceiling, or
        // one with a control character is the same refusal whether it arrived through this ABI or the Rust
        // API, rather than a second set of rules that could drift.
        let tag = sc_content::WorkshopTag::new(text).map_err(|error| {
            set_error(error.to_string());
            ScStatus::InvalidArgument
        })?;
        match entry.exclude {
            0 => tags.push(tag),
            1 => excluded_tags.push(tag),
            _ => {
                set_error("a workshop tag's exclude word is neither zero nor one");
                return Err(ScStatus::InvalidArgument);
            }
        }
    }
    Ok((tags, excluded_tags))
}

/// Reads one request's tag groups into the core's vocabulary.
///
/// A group's own tags are read with the same reader the request's tag array uses, so one array's rules cover
/// both; an entry that asks to *exclude* a tag is refused inside a group, because a group states alternatives
/// an item must satisfy rather than tags it must avoid.
unsafe fn request_tag_groups(
    request: &ScWorkshopSearchRequest,
) -> Result<Vec<Vec<sc_content::WorkshopTag>>, ScStatus> {
    if request.tag_groups.is_null() || request.tag_group_count == 0 {
        return Ok(Vec::new());
    }
    let count = usize::try_from(request.tag_group_count).map_err(|_| {
        set_error("workshop tag-group count is too large");
        ScStatus::InvalidArgument
    })?;
    let groups = unsafe { caller_slice(request.tag_groups, count, "workshop tag-group list")? };
    let mut collected = Vec::with_capacity(groups.len());
    for group in groups {
        let declared = group.struct_size;
        let full = std::mem::size_of::<ScWorkshopTagGroup>() as u32;
        if declared < full {
            set_error("workshop tag-group struct size is below the supported size");
            return Err(ScStatus::InvalidStructSize);
        }
        let entries = usize::try_from(group.tag_count).map_err(|_| {
            set_error("workshop tag-group tag count is too large");
            ScStatus::InvalidArgument
        })?;
        if entries == 0 {
            // An empty group asks for nothing, and a filter that asks for nothing must not be a filter that
            // matches nothing: the service is asked without it.
            continue;
        }
        let tags = unsafe { caller_slice(group.tags, entries, "workshop tag-group tags")? };
        let mut alternatives = Vec::with_capacity(tags.len());
        for entry in tags {
            if entry.exclude != 0 {
                set_error("a tag group states alternatives, so its tags cannot be excluded");
                return Err(ScStatus::InvalidArgument);
            }
            // A group's tag bytes are read through the same rule as the request's tag array: one tag, one
            // validator.
            let bytes = unsafe {
                caller_slice(entry.value, entry.value_length, "workshop tag-group value")?
            };
            let text = std::str::from_utf8(bytes).map_err(|_| {
                set_error("a workshop tag is not valid UTF-8");
                ScStatus::InvalidArgument
            })?;
            let tag = sc_content::WorkshopTag::new(text).map_err(|error| {
                set_error(error.to_string());
                ScStatus::InvalidArgument
            })?;
            alternatives.push(tag);
        }
        collected.push(alternatives);
    }
    Ok(collected)
}

/// Reads a content-type filter's pointer pair into the core's vocabulary.
///
/// Both the search request and the author request carry this array, so the ordinal check is written once: the
/// content-type ordinals a host filters by and the ones a field read reports are one numbering, and an ordinal
/// this release does not define is a caller error rather than an empty filter that would answer a wider query.
unsafe fn content_types_from(
    pointer: *const u32,
    count: u32,
) -> Result<Vec<sc_content::WorkshopContentType>, ScStatus> {
    let count = usize::try_from(count).map_err(|_| {
        set_error("workshop content-type count is too large");
        ScStatus::InvalidArgument
    })?;
    // The vocabulary is nine numbers, so a longer list can only repeat or overrun it; the count is bounded
    // before anything is allocated for it.
    let distinct = workshop_content_type::GAME_MANAGED_ITEM as usize;
    if count > distinct {
        set_error("workshop content-type list is longer than the vocabulary");
        return Err(ScStatus::InvalidArgument);
    }
    let ordinals = unsafe { caller_slice(pointer, count, "workshop content-type list")? };
    let mut content_types = Vec::with_capacity(ordinals.len());
    for ordinal in ordinals {
        match content_type_from_ordinal(*ordinal) {
            Some(kind) => content_types.push(kind),
            None => {
                set_error("workshop content-type ordinal is not defined by this release");
                return Err(ScStatus::InvalidArgument);
            }
        }
    }
    Ok(content_types)
}

/// Builds the core's query from a validated request, mirroring what the ABI can express one-to-one.
unsafe fn search_query(
    request: &ScWorkshopSearchRequest,
) -> Result<sc_content::WorkshopQuery, ScStatus> {
    let sort = match sort_from_ordinal(request.sort) {
        Some(sort) => sort,
        None => {
            set_error("workshop sort ordinal is not defined by this release");
            return Err(ScStatus::InvalidArgument);
        }
    };
    // The window travels as the service's own number of days, so a ranking the product shows as a trend is the
    // same question the removed Android path asked. Only this vocabulary's numbers are accepted: a window the
    // host invented would be answered as a different query than the one it named.
    let days = match request.trend_window {
        workshop_trend_window::DEFAULT => None,
        workshop_trend_window::DAY => Some(1),
        workshop_trend_window::WEEK => Some(7),
        workshop_trend_window::MONTH => Some(30),
        workshop_trend_window::YEAR => Some(365),
        // Every time the service holds is the service's own window, so this asks for no bound at all.
        workshop_trend_window::ALL_TIME => None,
        _ => {
            set_error("workshop trend-window ordinal is not defined by this release");
            return Err(ScStatus::InvalidArgument);
        }
    };
    let text = unsafe { request_text(request) }?.map(sc_types::Utf8Text::new);
    let (tags, excluded_tags) = unsafe { request_tags(request) }?;
    let tag_groups = unsafe { request_tag_groups(request) }?;
    let content_types =
        unsafe { content_types_from(request.content_types, request.content_type_count) }?;
    let app_id = if request.app_id == 0 {
        None
    } else {
        Some(sc_types::AppId::new(u64::from(request.app_id)))
    };
    let page =
        sc_content::PageRequest::new(u64::from(request.page_offset), u64::from(request.page_size))
            .map_err(|error| {
                set_error(error.to_string());
                ScStatus::InvalidArgument
            })?;
    Ok(sc_content::WorkshopQuery {
        text,
        sort,
        filter: sc_content::WorkshopFilter {
            app_id,
            content_types,
            tags,
            excluded_tags,
            tag_groups,
            days,
            language: (request.language != 0).then_some(request.language),
            created_after: (request.created_after != 0).then_some(request.created_after),
            created_before: (request.created_before != 0).then_some(request.created_before),
            ..sc_content::WorkshopFilter::default()
        },
        page,
    })
}

/// Builds the core's author query from a validated request.
///
/// The ABI request carries only what the profile screen knows, so the ordering is the core's own default
/// (`Relevance`) rather than a ranking the host never sent, and the filter carries the content-type list and
/// nothing else. The author identity is the request's own, which the core validates as non-zero.
unsafe fn author_query(
    request: &ScWorkshopAuthorRequest,
) -> Result<sc_content::AuthorQuery, ScStatus> {
    let content_types =
        unsafe { content_types_from(request.content_types, request.content_type_count) }?;
    let page =
        sc_content::PageRequest::new(u64::from(request.page_offset), u64::from(request.page_size))
            .map_err(|error| {
                set_error(error.to_string());
                ScStatus::InvalidArgument
            })?;
    Ok(sc_content::AuthorQuery {
        author_id: sc_content::AccountId::new(request.author_id),
        sort: sc_content::WorkshopSort::Relevance,
        filter: sc_content::WorkshopFilter {
            content_types,
            ..sc_content::WorkshopFilter::default()
        },
        page,
    })
}

/// Builds the core's personal query and its authorization from a validated request.
///
/// The core takes the account twice - once as the acting authorization and once as the target of the query -
/// and refuses the pair when they differ, so the ABI's single `account_id` becomes both. Reporting the same
/// number on both sides is what keeps this ABI from answering for an account the host did not authorize.
/// Because one field fills both roles, this builder takes no raw pointers and needs no caller contract.
fn personal_query(
    request: &ScWorkshopPersonalRequest,
) -> Result<(sc_content::Authorization, sc_content::PersonalQuery), ScStatus> {
    let list = match personal_list_from_ordinal(request.list) {
        Some(list) => list,
        None => {
            set_error("workshop personal-list ordinal is not defined by this release");
            return Err(ScStatus::InvalidArgument);
        }
    };
    let page =
        sc_content::PageRequest::new(u64::from(request.page_offset), u64::from(request.page_size))
            .map_err(|error| {
                set_error(error.to_string());
                ScStatus::InvalidArgument
            })?;
    let account_id = sc_content::AccountId::new(request.account_id);
    let filter = sc_content::WorkshopFilter {
        app_id: (request.app_id != 0).then(|| sc_types::AppId::new(u64::from(request.app_id))),
        ..sc_content::WorkshopFilter::default()
    };
    Ok((
        sc_content::Authorization { account_id },
        sc_content::PersonalQuery {
            account_id,
            list,
            sort: match request.sort {
                workshop_personal_sort::DEFAULT => sc_content::WorkshopSort::Relevance,
                workshop_personal_sort::RELATIONSHIP_DATE_DESC => {
                    sc_content::WorkshopSort::RelationshipDateDescending
                }
                workshop_personal_sort::TITLE_ASC => sc_content::WorkshopSort::TitleAscending,
                workshop_personal_sort::UPDATED_DESC => sc_content::WorkshopSort::LastUpdated,
                workshop_personal_sort::CREATED_DESC => sc_content::WorkshopSort::MostRecent,
                _ => {
                    set_error("workshop personal-sort ordinal is not defined");
                    return Err(ScStatus::InvalidArgument);
                }
            },
            filter,
            page,
        },
    ))
}

/// Maps a `workshop_personal_list` ordinal to the core's collection, written out rather than derived by
/// position because the numbering is a contract, not an enum position.
fn personal_list_from_ordinal(ordinal: u32) -> Option<sc_content::PersonalList> {
    use sc_content::PersonalList;
    Some(match ordinal {
        workshop_personal_list::PUBLISHED => PersonalList::Published,
        workshop_personal_list::SUBSCRIBED => PersonalList::Subscribed,
        workshop_personal_list::FAVORITED => PersonalList::Favorited,
        _ => return None,
    })
}

/// Builds the core's comment query from a validated request.
///
/// The item identity and the page window are the request's own, and the ordering is the sort ordinal's, so the
/// query the core runs is the one the host asked for. A sort ordinal this release does not define is a caller
/// error: substituting the core's default would return a correctly populated page in the wrong order.
fn comment_query(
    request: &ScWorkshopCommentsRequest,
) -> Result<sc_content::CommentQuery, ScStatus> {
    let sort = match comment_sort_from_ordinal(request.sort) {
        Some(sort) => sort,
        None => {
            set_error("workshop comment sort ordinal is not defined by this release");
            return Err(ScStatus::InvalidArgument);
        }
    };
    let page =
        sc_content::PageRequest::new(u64::from(request.page_offset), u64::from(request.page_size))
            .map_err(|error| {
                set_error(error.to_string());
                ScStatus::InvalidArgument
            })?;
    Ok(sc_content::CommentQuery {
        item_id: sc_content::WorkshopId::new(request.item_id),
        sort,
        page,
    })
}

/// Maps a `workshop_comment_sort` ordinal to the core's ordering, written out rather than derived by position
/// because the numbering is a contract, not an enum position.
fn comment_sort_from_ordinal(ordinal: u32) -> Option<sc_content::CommentSort> {
    use sc_content::CommentSort;
    Some(match ordinal {
        workshop_comment_sort::OLDEST_FIRST => CommentSort::OldestFirst,
        workshop_comment_sort::NEWEST_FIRST => CommentSort::NewestFirst,
        _ => return None,
    })
}

/// One page of items as the Workshop client answers it, for whichever item type the operation returns.
type PageAnswer<T> =
    Result<sc_content::Sourced<sc_content::WorkshopPage<T>>, sc_content::ContentError>;

/// Resolves one page of items on an engine's Workshop provider into a page handle.
///
/// This is the tail every paged read shares: the engine's provider is checked, the operation runs once on the
/// library runtime, the response's own source and response-level cursor and total travel with the items, and
/// the handle is issued only after the page exists. `read` is the one operation-specific part - which client
/// method the query goes to - and `into_items` names which list the page holds, so `search`, `author_items`,
/// `personal_items`, and `comments` cannot drift in how they resolve or register a page.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, and a typed failure when the
/// provider refuses the read or the runtime cannot run it - never a silent zero handle.
fn resolve_page<T, F, G>(engine: u64, out_page: *mut u64, read: F, into_items: G) -> ScStatus
where
    T: Send + 'static,
    F: FnOnce(sc_content::WorkshopClient) -> sc_content::BoxFuture<'static, PageAnswer<T>>
        + Send
        + 'static,
    G: FnOnce(Vec<T>) -> PageItems,
{
    let entry = match lock(engines(), "engine") {
        Ok(registry) => registry.get(&engine).cloned(),
        Err(status) => return status,
    };
    let Some(engine_entry) = entry else {
        return invalid_handle("engine");
    };
    let _operation = match crate::admit_engine_operation(&engine_entry) {
        Ok(operation) => operation,
        Err(status) => return status,
    };
    let client = engine_entry.engine.workshop();
    if client.capabilities().is_err() {
        set_error("this engine has no Workshop provider");
        return ScStatus::Unsupported;
    }
    let token = match next_handle() {
        Ok(token) => token,
        Err(status) => return status,
    };
    let runtime = match crate::session::runtime() {
        Ok(runtime) => runtime,
        Err(status) => return status,
    };
    // A read is network work, so it runs on the library runtime and the caller waits on a channel, exactly
    // like `details` and the two mutations.
    let (sender, receiver) = std::sync::mpsc::channel();
    runtime.spawn(async move {
        let answer = read(client).await;
        let _ = sender.send(answer);
    });
    let answer = match receiver.recv() {
        Ok(value) => value,
        Err(_) => {
            set_error("the workshop read did not answer");
            return ScStatus::Internal;
        }
    };
    let sourced = match answer {
        Ok(value) => value,
        Err(error) => {
            set_error(error.to_string());
            return ScStatus::Internal;
        }
    };
    let response_source = source_ordinal_of_report(&sourced.report);
    // The page's response-level fields travel with the items so `sc_workshop_page_state` can report them;
    // the core keeps each as a `Field`, and only a present value is a number the host can use.
    let total = match sourced.value.total {
        Field::Value { value, .. } => Some(value),
        _ => None,
    };
    let next = sourced.value.next.map(|page| page.offset);
    let items = into_items(sourced.value.items);
    match lock(workshop_pages(), "workshop page") {
        Ok(mut registry) => registry.insert(
            token,
            WorkshopPageEntry {
                items,
                response_source,
                total,
                next,
                owner: engine,
            },
        ),
        Err(status) => return status,
    };
    unsafe { *out_page = token };
    ScStatus::Ok
}

/// Resolves one page of summaries, which is the shape `search`, `author_items`, and `personal_items` share.
fn resolve_summary_page<F>(engine: u64, out_page: *mut u64, read: F) -> ScStatus
where
    F: FnOnce(
            sc_content::WorkshopClient,
        ) -> sc_content::BoxFuture<'static, PageAnswer<WorkshopSummary>>
        + Send
        + 'static,
{
    resolve_page(engine, out_page, read, PageItems::Summaries)
}

/// Resolves one page of Workshop summaries into a page handle (ADR 0029).
///
/// The page is resolved once, on the library runtime, and its summaries are held until
/// [`sc_workshop_page_release`] retires it. The response's own source travels with the page, and the page's
/// summary - including which item the provider put in each slot - is read one field at a time with
/// [`sc_workshop_page_field_read`] / [`sc_workshop_page_text_copy`], so a page never has to flatten the
/// core's per-field presence states into a wide struct.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider or the request asks for
/// vocabulary this release cannot express, and a typed failure when the provider refuses the read or the
/// runtime cannot run it - never a silent zero handle.
///
/// # Safety
/// `request` must point to a readable `sc_workshop_search_request` of at least its declared size, including
/// every pointer it names, and `out_page` must point to writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_search(
    engine: u64,
    request: *const ScWorkshopSearchRequest,
    out_page: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_page.is_null() || request.is_null() {
            set_error("workshop search needs a request and an output");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        let prefix_size = std::mem::size_of::<ScWorkshopSearchRequestPrefix>() as u32;
        let full = std::mem::size_of::<ScWorkshopSearchRequest>() as u32;
        if declared < prefix_size {
            set_error("workshop search struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // The request is read and validated before the provider is consulted, so a malformed request is a
        // caller error on every engine rather than a provider answer. Only the prefix is read for every accepted
        // size; the appended tag groups are read when the caller's struct covers them, so a caller compiled
        // against the earlier layout asks the question it always asked.
        let base =
            unsafe { std::ptr::read_unaligned(request.cast::<ScWorkshopSearchRequestPrefix>()) };
        let mut values = ScWorkshopSearchRequest {
            struct_size: base.struct_size,
            created_after: base.created_after,
            app_id: base.app_id,
            sort: base.sort,
            trend_window: base.trend_window,
            page_size: base.page_size,
            page_offset: base.page_offset,
            content_types: base.content_types,
            content_type_count: base.content_type_count,
            created_before: base.created_before,
            query_text: base.query_text,
            query_text_length: base.query_text_length,
            tags: base.tags,
            tag_count: base.tag_count,
            language: base.language,
            tag_groups: std::ptr::null(),
            tag_group_count: 0,
            reserved4: 0,
        };
        if declared >= full {
            let tail = unsafe { std::ptr::read_unaligned(request) };
            values.tag_groups = tail.tag_groups;
            values.tag_group_count = tail.tag_group_count;
        }
        if values.page_size == 0 {
            set_error("a workshop search needs a non-zero page size");
            return ScStatus::InvalidArgument;
        }
        let query = match unsafe { search_query(&values) } {
            Ok(query) => query,
            Err(status) => return status,
        };
        resolve_summary_page(engine, out_page, move |client| {
            Box::pin(async move { client.search(query).await })
        })
    })
}

/// Resolves one page of one author's published items into a page handle (ADR 0029).
///
/// This is the same paged read `sc_workshop_search` performs, with the request that a profile screen carries:
/// the page is held until [`sc_workshop_page_release`] retires it, and its summaries are read item by item and
/// field by field through [`sc_workshop_page_size`] / [`sc_workshop_page_field_read`] /
/// [`sc_workshop_page_text_copy`] / [`sc_workshop_page_state`], exactly as a search page is. The request is
/// validated before the provider is consulted, and the author identity, page bounds, page size, and
/// content-type ordinals are all caller errors rather than values the SDK substitutes.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, and a typed failure when the
/// provider refuses the read or the runtime cannot run it - never a silent zero handle.
///
/// # Safety
/// `request` must point to a readable `sc_workshop_author_request` of at least its declared size, including
/// every pointer it names, and `out_page` must point to writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_author_items(
    engine: u64,
    request: *const ScWorkshopAuthorRequest,
    out_page: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_page.is_null() || request.is_null() {
            set_error("workshop author items needs a request and an output");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopAuthorRequest>() as u32;
        if declared < full {
            set_error("workshop author items struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // The request is read and validated before the provider is consulted, so a malformed request is a
        // caller error on every engine rather than a provider answer.
        let values = unsafe { std::ptr::read_unaligned(request) };
        if values.author_id == 0 {
            set_error("a workshop author read needs a non-zero author");
            return ScStatus::InvalidArgument;
        }
        if values.page_size == 0 {
            set_error("a workshop author read needs a non-zero page size");
            return ScStatus::InvalidArgument;
        }
        let query = match unsafe { author_query(&values) } {
            Ok(query) => query,
            Err(status) => return status,
        };
        resolve_summary_page(engine, out_page, move |client| {
            Box::pin(async move { client.author_items(query).await })
        })
    })
}

/// Resolves one page of the signed-in account's own Workshop items into a page handle (ADR 0029).
///
/// This is the same paged read `sc_workshop_search` performs, with the personal request that the library and
/// "my items" screens carry. `account_id` is both the account the list belongs to and the account the read is
/// authorized as, so the SDK cannot answer for an account the host did not authorize. The request is validated
/// before the provider is consulted, including the personal-list ordinal, the page bounds, and the page size.
/// The page is read through the same shared page calls as any other paged read.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, and a typed failure when the
/// provider refuses the read or the runtime cannot run it - never a silent zero handle.
///
/// # Safety
/// `request` must point to a readable `sc_workshop_personal_request` of at least its declared size, and
/// `out_page` must point to writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_personal_items(
    engine: u64,
    request: *const ScWorkshopPersonalRequest,
    out_page: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_page.is_null() || request.is_null() {
            set_error("workshop personal items needs a request and an output");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        let minimum = std::mem::offset_of!(ScWorkshopPersonalRequest, sort) as u32;
        if declared < minimum {
            set_error("workshop personal items struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // The request is read and validated before the provider is consulted, so a malformed request is a
        // caller error on every engine rather than a provider answer.
        let mut values = ScWorkshopPersonalRequest::default();
        unsafe {
            std::ptr::copy_nonoverlapping(
                request.cast::<u8>(),
                (&mut values as *mut ScWorkshopPersonalRequest).cast::<u8>(),
                minimum as usize,
            );
        }
        let sort_end =
            std::mem::offset_of!(ScWorkshopPersonalRequest, sort) + std::mem::size_of::<u32>();
        if declared as usize >= sort_end {
            values.sort = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!((*request).sort)) };
        }
        if values.account_id == 0 {
            set_error("a workshop personal read needs a non-zero account");
            return ScStatus::InvalidArgument;
        }
        if values.page_size == 0 {
            set_error("a workshop personal read needs a non-zero page size");
            return ScStatus::InvalidArgument;
        }
        let (authorization, query) = match personal_query(&values) {
            Ok(query) => query,
            Err(status) => return status,
        };
        resolve_summary_page(engine, out_page, move |client| {
            Box::pin(async move { client.personal_items(authorization, query).await })
        })
    })
}

/// Resolves one page of an item's comments into a page handle (ADR 0029).
///
/// The page is resolved once, on the library runtime, and its comments are held until
/// [`sc_workshop_page_release`] retires it. `sc_workshop_page_size` and `sc_workshop_page_state` read the same
/// count, cursor, total, and source a summary page reports, and each comment is then read one field at a time
/// with [`sc_workshop_page_comment_field_read`] / [`sc_workshop_page_comment_text_copy`], so a comment page is
/// not a second page shape and does not open a second handle table. The request is validated before the
/// provider is consulted, including the item identity, the comment sort ordinal, the page bounds, and the page
/// size; comments take no authorization, so the request carries no account.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no Workshop provider, and a typed failure when the
/// provider refuses the read or the runtime cannot run it - never a silent zero handle.
///
/// # Safety
/// `request` must point to a readable `sc_workshop_comments_request` of at least its declared size, and
/// `out_page` must point to writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_comments(
    engine: u64,
    request: *const ScWorkshopCommentsRequest,
    out_page: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_page.is_null() || request.is_null() {
            set_error("workshop comments needs a request and an output");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopCommentsRequest>() as u32;
        if declared < full {
            set_error("workshop comments struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // The request is read and validated before the provider is consulted, so a malformed request is a
        // caller error on every engine rather than a provider answer.
        let values = unsafe { std::ptr::read_unaligned(request) };
        if values.item_id == 0 {
            set_error("a workshop comments read needs a non-zero item");
            return ScStatus::InvalidArgument;
        }
        if values.page_size == 0 {
            set_error("a workshop comments read needs a non-zero page size");
            return ScStatus::InvalidArgument;
        }
        let query = match comment_query(&values) {
            Ok(query) => query,
            Err(status) => return status,
        };
        resolve_page(
            engine,
            out_page,
            move |client| Box::pin(async move { client.comments(query).await }),
            PageItems::Comments,
        )
    })
}

/// Reports a resolved page's item count, so a host can size a read loop without allocating anything.
///
/// A host that only needs the count never reads a field at all; the count is what bounds the item index of
/// [`sc_workshop_page_field_read`], [`sc_workshop_page_text_copy`],
/// [`sc_workshop_page_comment_field_read`], and [`sc_workshop_page_comment_text_copy`].
///
/// # Safety
/// `out_count` must point to writable storage for one `u32`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_size(page: u64, out_count: *mut u32) -> ScStatus {
    catch_abi(|| {
        if out_count.is_null() {
            set_error("workshop page size output is null");
            return ScStatus::InvalidArgument;
        }
        let guard = match lock(workshop_pages(), "workshop page") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&page) else {
            return invalid_handle("workshop page");
        };
        let count = match u32::try_from(entry.items.len()) {
            Ok(count) => count,
            Err(_) => {
                set_error("workshop page item count cannot be represented");
                return ScStatus::Internal;
            }
        };
        unsafe { *out_count = count };
        ScStatus::Ok
    })
}

/// Reports what a resolved page says about itself: the cursor for the next page, the result set's total,
/// and the source that answered.
///
/// This is the read's whole-response reading, which the field accessor deliberately does not carry: a host
/// uses `next_offset` to keep paging and `total` to size a result count, and `source` to show that a page
/// came from a fallback rather than the preferred source. A provider that reported no further page, no
/// total, or an unavailable total leaves the matching field zero.
///
/// # Safety
/// `out` must point to a writable `sc_workshop_search_page` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_state(
    page: u64,
    out: *mut ScWorkshopSearchPage,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("workshop page state output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopSearchPage>() as u32;
        if declared < full {
            set_error("workshop page state struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let guard = match lock(workshop_pages(), "workshop page") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&page) else {
            return invalid_handle("workshop page");
        };
        unsafe {
            std::ptr::write(
                out,
                ScWorkshopSearchPage {
                    struct_size: declared,
                    reserved: 0,
                    next_offset: clamp_to_u32(entry.next),
                    total: clamp_to_u32(entry.total),
                    source: entry.response_source,
                    reserved2: 0,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Narrows a provider-reported count or cursor to the `u32` this frame publishes.
///
/// The core models both as `u64`, so a provider can report a number this frame cannot hold. A host
/// paginates on `next_offset` and renders `total`, so a wrapped value would silently revisit or skip items;
/// the value is clamped to the largest representable one instead, which a host treats as "at least this
/// many" and "no further page is representable".
fn clamp_to_u32(value: Option<u64>) -> u32 {
    match value {
        Some(value) => u32::try_from(value).unwrap_or(u32::MAX),
        None => 0,
    }
}

/// Reads one field of one item in a resolved page.
///
/// The ordinal is the same `workshop_item_field` space the details table fixes, because a page item is a
/// `WorkshopSummary` and the details read reports the same summary: the summary rows a page can answer are
/// the identity, app, content type, title, author, preview URL, tag count, subscriptions, favourites, and
/// updated at. An ordinal that names a detail-only row is refused as a caller error rather than answered
/// with a zero, and the four presence states are the same readings [`sc_workshop_field_read`] returns. A page
/// that holds comments is refused too, because a comment's fields have their own numbering.
///
/// # Safety
/// `out` must point to a writable `sc_workshop_field_value` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_field_read(
    page: u64,
    index: u32,
    field_ordinal: u32,
    out: *mut ScWorkshopFieldValue,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("workshop page field output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopFieldValue>() as u32;
        if declared < full {
            set_error("workshop page field struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // The guard is held for the whole mapping so a release cannot free the page mid-read; the page is
        // already resolved, so nothing that blocks or calls back into the host runs while it is held.
        let field = match lock(workshop_pages(), "workshop page") {
            Ok(registry) => match registry.get(&page) {
                Some(entry) => match entry.items.summaries() {
                    Some(items) => match items.get(index as usize) {
                        Some(summary) => {
                            summary_field(summary, entry.response_source, field_ordinal)
                        }
                        None => Err(invalid_index(index, items.len())),
                    },
                    None => Err(not_a_summary_page()),
                },
                None => Err(invalid_handle("workshop page")),
            },
            Err(status) => Err(status),
        };
        let mut value = match field {
            Ok(value) => value,
            Err(status) => return status,
        };
        value.struct_size = declared;
        unsafe { std::ptr::write(out, value) };
        ScStatus::Ok
    })
}

/// Copies one text field of one item in a resolved page into caller-owned memory.
///
/// This is the same two-pass rule [`sc_workshop_text_copy`] follows, and the same copy ordinals: a page item
/// carries `TITLE` and `PREVIEW_URL`, while `DESCRIPTION` is a detail-only row and reads as an absent field
/// here. An item index outside the page's count is a caller error, and the page's own count is reported by
/// [`sc_workshop_page_size`]. A page that holds comments is refused, because a comment body is copied through
/// [`sc_workshop_page_comment_text_copy`] and its ordinal is a comment field, not a summary text field.
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes when non-null and `out_length` must point to writable
/// storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_text_copy(
    page: u64,
    index: u32,
    field_ordinal: u32,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("workshop page text length output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && buffer.is_null() {
            set_error("workshop page text buffer is null");
            return ScStatus::InvalidArgument;
        }
        // The guard is held only for the copy, so nothing the host supplied runs while a registry lock is
        // held. An absent or unavailable field has no bytes: its state is what a host reads, not its length.
        let guard = match lock(workshop_pages(), "workshop page") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&page) else {
            return invalid_handle("workshop page");
        };
        let Some(items) = entry.items.summaries() else {
            return not_a_summary_page();
        };
        let Some(summary) = items.get(index as usize) else {
            return invalid_index(index, items.len());
        };
        let text = summary_text_for(summary, field_ordinal);
        copy_text(text, buffer, capacity, out_length)
    })
}

/// Copies one tag of one item in a resolved page into caller-owned memory (ADR 0033).
///
/// This is the page half of the tag text [`sc_workshop_result_tag_text_copy`] copies, so a row's
/// [`workshop_item_field::TAG_COUNT`] and its tag strings are read through the same numbering and the same
/// two-pass rule. The tag list is read in the order the service reported it, a tag is never joined with
/// another into one string, an item index outside the page's count is a caller error, and a tag index outside
/// the item's stated list is a caller error. A page that holds comments is refused, because a comment has no
/// tags.
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes when non-null and `out_length` must point to writable
/// storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_tag_text_copy(
    page: u64,
    item_index: u32,
    tag_index: u32,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("workshop page tag text length output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && buffer.is_null() {
            set_error("workshop page tag text buffer is null");
            return ScStatus::InvalidArgument;
        }
        // The guard is held only for the copy, so nothing the host supplied runs while a registry lock is
        // held.
        let guard = match lock(workshop_pages(), "workshop page") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&page) else {
            return invalid_handle("workshop page");
        };
        let Some(items) = entry.items.summaries() else {
            return not_a_summary_page();
        };
        let Some(summary) = items.get(item_index as usize) else {
            return invalid_index(item_index, items.len());
        };
        let text = match &summary.tags {
            Field::Value { value, .. } => match value.get(tag_index as usize) {
                Some(tag) => Some(tag.as_str()),
                None => return invalid_tag_index(tag_index, value.len()),
            },
            _ => return invalid_tag_index(tag_index, 0),
        };
        copy_text(text, buffer, capacity, out_length)
    })
}

/// Reads one field of one comment in a resolved comment page.
///
/// The ordinal is the [`workshop_comment_field`] space ADR 0029 fixes, because a comment is not a summary and
/// does not reuse the item table: an ordinal this release does not define is refused as a caller error rather
/// than answered with a zero, and the four presence states, the source, and the state's detail are the same
/// readings [`sc_workshop_field_read`] returns. A page that holds summaries is refused, because its items are
/// read through [`sc_workshop_page_field_read`] and its ordinals mean different things.
///
/// # Safety
/// `out` must point to a writable `sc_workshop_field_value` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_comment_field_read(
    page: u64,
    index: u32,
    field_ordinal: u32,
    out: *mut ScWorkshopFieldValue,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("workshop comment field output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let full = std::mem::size_of::<ScWorkshopFieldValue>() as u32;
        if declared < full {
            set_error("workshop comment field struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        // The guard is held for the whole mapping so a release cannot free the page mid-read; the page is
        // already resolved, so nothing that blocks or calls back into the host runs while it is held.
        let field = match lock(workshop_pages(), "workshop page") {
            Ok(registry) => match registry.get(&page) {
                Some(entry) => match entry.items.comments() {
                    Some(items) => match items.get(index as usize) {
                        Some(comment) => {
                            comment_field(comment, entry.response_source, field_ordinal)
                        }
                        None => Err(invalid_index(index, items.len())),
                    },
                    None => Err(not_a_comment_page()),
                },
                None => Err(invalid_handle("workshop page")),
            },
            Err(status) => Err(status),
        };
        let mut value = match field {
            Ok(value) => value,
            Err(status) => return status,
        };
        value.struct_size = declared;
        unsafe { std::ptr::write(out, value) };
        ScStatus::Ok
    })
}

/// Copies one comment's body out of a resolved comment page into caller-owned memory.
///
/// The ordinal is a [`workshop_comment_field`] ordinal in the same numbering the field read uses, and
/// [`workshop_comment_field::BODY`] is the one that carries bytes: there is no second copy numbering for
/// comments, because a comment has exactly one text field. A defined ordinal that names a scalar field has no
/// bytes and succeeds with a zero length, which is the same reading an absent field gives; the field's state
/// is what tells a host which case it is. An ordinal outside the space is a caller error, an item index
/// outside the page's count is a caller error, and the page's own count is reported by
/// [`sc_workshop_page_size`].
///
/// This is the same two-pass rule [`sc_workshop_text_copy`] follows: capacity zero with a null buffer writes
/// the byte length and answers `SC_STATUS_INVALID_ARGUMENT`, and a buffer below that length reports the full
/// length and refuses rather than truncating silently.
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes when non-null and `out_length` must point to writable
/// storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_comment_text_copy(
    page: u64,
    index: u32,
    field_ordinal: u32,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("workshop comment text length output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && buffer.is_null() {
            set_error("workshop comment text buffer is null");
            return ScStatus::InvalidArgument;
        }
        // The ordinal is validated before the page is looked up, so an undefined number is a caller error
        // whether or not the handle exists, exactly as the field read reports it.
        match field_ordinal {
            workshop_comment_field::ID
            | workshop_comment_field::ITEM
            | workshop_comment_field::AUTHOR
            | workshop_comment_field::BODY
            | workshop_comment_field::CREATED_AT
            | workshop_comment_field::UPDATED_AT => {}
            _ => {
                set_error("workshop comment field ordinal is not defined by this release");
                return ScStatus::InvalidArgument;
            }
        }
        // The guard is held only for the copy, so nothing the host supplied runs while a registry lock is
        // held. An absent or unavailable field has no bytes: its state is what a host reads, not its length.
        let guard = match lock(workshop_pages(), "workshop page") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&page) else {
            return invalid_handle("workshop page");
        };
        let Some(items) = entry.items.comments() else {
            return not_a_comment_page();
        };
        let Some(comment) = items.get(index as usize) else {
            return invalid_index(index, items.len());
        };
        let text = comment_text_for(comment, field_ordinal);
        copy_text(text, buffer, capacity, out_length)
    })
}

/// Retires a resolved page. Repeating release reports invalid handle and never dereferences it.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_page_release(page: u64) -> ScStatus {
    catch_abi(|| match lock(workshop_pages(), "workshop page") {
        Ok(mut registry) => match registry.remove(&page) {
            Some(_) => ScStatus::Ok,
            None => invalid_handle("workshop page"),
        },
        Err(status) => status,
    })
}

/// Reports an item index outside a page, naming the count that bounds it.
fn invalid_index(index: u32, count: usize) -> ScStatus {
    set_error(format!(
        "workshop page item index {index} is outside the page's {count} items"
    ));
    ScStatus::InvalidArgument
}

/// Reports an index outside an item's stated tag list, naming the count that bounds it.
///
/// A tag that does not exist is a caller error rather than an absent string: the item's own tag count is the
/// reading that says how many tags there are, and a host that read it would not ask for this index.
fn invalid_tag_index(index: u32, count: usize) -> ScStatus {
    set_error(format!(
        "workshop tag index {index} is outside the item's {count} tags"
    ));
    ScStatus::InvalidArgument
}

/// Reports an index outside a collection's stated children, naming the count that bounds it.
fn invalid_child_index(index: u32, count: usize) -> ScStatus {
    set_error(format!(
        "workshop child index {index} is outside the item's {count} children"
    ));
    ScStatus::InvalidArgument
}

/// Reports a summary-item read of a page that holds comments.
///
/// The two item types have separate field spaces, so answering a comment page from the summary table would
/// report numbers that mean something else. The mismatch is a caller error rather than a substituted reading.
fn not_a_summary_page() -> ScStatus {
    set_error("this workshop page holds comments, not summaries");
    ScStatus::InvalidArgument
}

/// Reports a comment read of a page that holds summaries.
fn not_a_comment_page() -> ScStatus {
    set_error("this workshop page holds summaries, not comments");
    ScStatus::InvalidArgument
}

/// The frame's two-pass copy, shared by both text operations so they cannot drift.
///
/// Capacity zero with a null buffer writes the byte length and answers `SC_STATUS_INVALID_ARGUMENT`, which is
/// how a host measures before it allocates; a buffer below that length copies what fits, reports the full
/// length, and answers the same status rather than truncating silently; a buffer of at least that length
/// copies the bytes and succeeds. An absent field has no bytes and succeeds with a zero length.
/// Copies one caller-owned text field through the frame's two-pass convention.
///
/// Shared with the player family so the measure-pass rule and the short-buffer status are the frame's own
/// behaviour in one place rather than two copies that could drift.
pub(crate) fn copy_text(
    text: Option<&str>,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    let bytes = text.map_or(&[][..], str::as_bytes);
    let count = bytes.len().min(capacity);
    if count != 0 {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, count) };
    }
    unsafe { *out_length = bytes.len() as u64 };
    let complete = text.is_none() || count == bytes.len();
    if complete {
        ScStatus::Ok
    } else {
        ScStatus::InvalidArgument
    }
}

/// One text field of a resolved item, in the copy ordinals' numbering.
fn field_text_for(detail: &WorkshopDetail, field_ordinal: u32) -> Option<&str> {
    match field_ordinal {
        workshop_text_field::DESCRIPTION => match &detail.description {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        other => summary_text_for(&detail.summary, other),
    }
}

/// One text field of a summary, in the copy ordinals' numbering.
///
/// This is the half of the copy vocabulary a page item carries, and both copies share it: `sc_workshop_text_copy`
/// reaches it through [`field_text_for`] and a page item through [`sc_workshop_page_text_copy`]. An ordinal
/// this release does not define, or one only a resolved item carries, reads as an absent field here.
fn summary_text_for(summary: &WorkshopSummary, field_ordinal: u32) -> Option<&str> {
    match field_ordinal {
        workshop_text_field::TITLE => match &summary.title {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        workshop_text_field::PREVIEW_URL => match &summary.preview_url {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// The comment body, which is the one text field a comment carries.
///
/// The ordinal is the comment field space's own [`workshop_comment_field::BODY`]: a comment needs no second
/// copy numbering. A defined ordinal that names a scalar field has no bytes and reads as an absent field,
/// which is a reading a host distinguishes through [`sc_workshop_page_comment_field_read`]; an ordinal outside
/// the space is refused before this is reached.
fn comment_text_for(comment: &WorkshopComment, field_ordinal: u32) -> Option<&str> {
    match field_ordinal {
        workshop_comment_field::BODY => match &comment.body {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// Maps the core's content type to the shared ordinal space, in the enum's declared order.
///
/// `workshop_content_type` is append-only, so the two lists are written out here rather than derived by
/// position: adding a variant to the core has to be a deliberate decision about its number.
fn content_type_ordinal(kind: sc_content::WorkshopContentType) -> u64 {
    // The core's own number is the ABI's ordinal: `workshop_content_type` publishes one-based values in
    // declaration order, and `WorkshopContentType::number` is the same table, so reading one from the other
    // cannot drift.
    u64::from(kind.number())
}

/// Maps a `workshop_content_type` ordinal back to the core's content type, for a request's filter.
///
/// This is the inverse of [`content_type_ordinal`] and is written as its own list for the same reason: the
/// numbering is a contract, not an enum position.
fn content_type_from_ordinal(ordinal: u32) -> Option<sc_content::WorkshopContentType> {
    use sc_content::WorkshopContentType;
    Some(match ordinal {
        workshop_content_type::ITEM => WorkshopContentType::Item,
        workshop_content_type::COLLECTION => WorkshopContentType::Collection,
        workshop_content_type::ARTWORK => WorkshopContentType::Artwork,
        workshop_content_type::VIDEO => WorkshopContentType::Video,
        workshop_content_type::SCREENSHOT => WorkshopContentType::Screenshot,
        workshop_content_type::GUIDE => WorkshopContentType::Guide,
        workshop_content_type::INTEGRATED_GUIDE => WorkshopContentType::IntegratedGuide,
        workshop_content_type::CONTROLLER_BINDING => WorkshopContentType::ControllerBinding,
        workshop_content_type::GAME_MANAGED_ITEM => WorkshopContentType::GameManagedItem,
        _ => return None,
    })
}

/// Maps a `workshop_sort` ordinal to the core's ordering, in the enum's declared order.
fn sort_from_ordinal(ordinal: u32) -> Option<sc_content::WorkshopSort> {
    use sc_content::WorkshopSort;
    Some(match ordinal {
        workshop_sort::RELEVANCE => WorkshopSort::Relevance,
        workshop_sort::MOST_RECENT => WorkshopSort::MostRecent,
        workshop_sort::LAST_UPDATED => WorkshopSort::LastUpdated,
        workshop_sort::MOST_SUBSCRIBED => WorkshopSort::MostSubscribed,
        workshop_sort::MOST_FAVORITED => WorkshopSort::MostFavorited,
        workshop_sort::MOST_POPULAR => WorkshopSort::MostPopular,
        workshop_sort::TOTAL_VOTES => WorkshopSort::TotalVotes,
        workshop_sort::FRIENDS_FAVORITED => WorkshopSort::FriendsFavorited,
        workshop_sort::FRIENDS_CREATED => WorkshopSort::FriendsCreated,
        _ => return None,
    })
}

/// Maps the core's visibility filter to the shared ordinal space, in the enum's declared order.
///
/// `Any` is a filter meaning "no visibility restriction", not a visibility a provider reported, so it has no
/// ordinal; see the `VISIBILITY` arm above for what the ABI reports instead.
fn visibility_ordinal(visibility: sc_content::VisibilityFilter) -> Option<u64> {
    use sc_content::VisibilityFilter;
    match visibility {
        VisibilityFilter::Any => None,
        VisibilityFilter::Public => Some(u64::from(workshop_visibility::PUBLIC)),
        VisibilityFilter::FriendsOnly => Some(u64::from(workshop_visibility::FRIENDS_ONLY)),
        VisibilityFilter::Private => Some(u64::from(workshop_visibility::PRIVATE)),
        VisibilityFilter::Unlisted => Some(u64::from(workshop_visibility::UNLISTED)),
    }
}

/// Maps an authorization requirement to the shared ordinal space.
fn authorization_ordinal(requirement: sc_content::AuthorizationRequirement) -> u32 {
    use sc_content::AuthorizationRequirement;
    match requirement {
        AuthorizationRequirement::None => workshop_authorization::NONE,
        AuthorizationRequirement::SignedIn => workshop_authorization::SIGNED_IN,
        AuthorizationRequirement::AccountOwner => workshop_authorization::ACCOUNT_OWNER,
        AuthorizationRequirement::ItemAuthor => workshop_authorization::ITEM_AUTHOR,
    }
}

/// A field's own source when it has one, falling back to the response's source otherwise.
fn resolved_source(field: &Field<impl Sized>, fallback: u32) -> u32 {
    match field {
        Field::Value { source, .. }
        | Field::Unknown { source }
        | Field::Unsupported { source, .. }
        | Field::Denied { source, .. } => source_ordinal_of_source(*source).unwrap_or(fallback),
    }
}

/// The source a response named, when it is one this release defines.
///
/// A source this release does not know cannot be named to a host, and naming the wrong one would be worse
/// than naming the response's own, so the caller substitutes the response source.
fn source_ordinal_of_source(source: sc_content::DataSource) -> Option<u32> {
    match source {
        sc_content::DataSource::WebApi => Some(workshop_source::WEB_API),
        sc_content::DataSource::Community => Some(workshop_source::COMMUNITY),
        sc_content::DataSource::UnifiedMessages => Some(workshop_source::UNIFIED_MESSAGES),
        sc_content::DataSource::Synthetic => Some(workshop_source::SYNTHETIC),
    }
}

/// Maps a `Field<T>` to its state ordinal, reporting source, and the state's detail.
///
/// `Unsupported` keeps the capability the core named, and `Denied` the authorization requirement, so the
/// two cases a host must render differently stay different numbers. Every other state reports zero detail.
/// Shared with the player family, whose two text fields are the same core `Field<T>` states: one presence
/// vocabulary for the whole frame rather than a second numbering.
pub(crate) fn field_state<T>(field: &Field<T>, fallback: u32) -> (u32, u32, u32) {
    let source = resolved_source(field, fallback);
    match field {
        Field::Value { .. } => (workshop_field::VALUE, source, 0),
        Field::Unknown { .. } => (workshop_field::UNKNOWN, source, 0),
        Field::Unsupported { capability, .. } => (
            workshop_field::UNSUPPORTED,
            source,
            capability_ordinal(*capability),
        ),
        Field::Denied { authorization, .. } => (
            workshop_field::DENIED,
            source,
            authorization_ordinal(*authorization),
        ),
    }
}

/// The capability bit a `Field::Unsupported` state named, as the `workshop_capability` ordinal a host reads.
fn capability_ordinal(capability: WorkshopCapability) -> u32 {
    match capability {
        WorkshopCapability::Details => workshop_capability::DETAILS as u32,
        WorkshopCapability::Search => workshop_capability::SEARCH as u32,
        WorkshopCapability::AuthorItems => workshop_capability::AUTHOR_ITEMS as u32,
        WorkshopCapability::PersonalItems => workshop_capability::PERSONAL_ITEMS as u32,
        WorkshopCapability::Comments => workshop_capability::COMMENTS as u32,
        WorkshopCapability::Subscribe => workshop_capability::SET_SUBSCRIBED as u32,
        WorkshopCapability::Favorite => workshop_capability::SET_FAVORITED as u32,
        WorkshopCapability::PostComment => workshop_capability::POST_COMMENT as u32,
    }
}

/// A field's scalar value, when the core has one to hand across the ABI.
trait FieldValue {
    fn field_value(&self) -> u64;
}

impl FieldValue for u64 {
    fn field_value(&self) -> u64 {
        *self
    }
}

impl FieldValue for sc_content::AppId {
    fn field_value(&self) -> u64 {
        self.get()
    }
}

impl FieldValue for sc_content::AccountId {
    fn field_value(&self) -> u64 {
        self.get()
    }
}

impl FieldValue for &str {
    fn field_value(&self) -> u64 {
        self.len() as u64
    }
}

impl FieldValue for sc_types::Utf8Text {
    fn field_value(&self) -> u64 {
        self.as_str().len() as u64
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;
    use sc_content::{
        AccountId, AppId, AuthorizationRequirement, BoxFuture, CommentId, DataSource, DepotId,
        ManifestId, SessionCapability, SessionCapabilityDescriptor, SessionError, SessionState,
        Sourced, VisibilityFilter, WorkshopCapabilityDescriptor, WorkshopCapabilityReport,
        WorkshopContentType, WorkshopDepotFacts, WorkshopInteraction, WorkshopResult,
        WorkshopSummary,
    };
    use sc_types::{Utf8Text, WorkshopId};

    use crate::sc_engine_release;

    /// A detail whose fields cover all four presence states, so one fixture reads every arm of the field
    /// table and a state cannot pass because it was never exercised.
    fn detail() -> WorkshopDetail {
        WorkshopDetail {
            summary: WorkshopSummary {
                id: WorkshopId::new(4242),
                app_id: Field::Value {
                    value: AppId::new(7),
                    source: sc_content::DataSource::WebApi,
                },
                content_type: Field::Value {
                    value: WorkshopContentType::Collection,
                    source: sc_content::DataSource::Community,
                },
                title: Field::Value {
                    value: Utf8Text::new("a title"),
                    source: sc_content::DataSource::WebApi,
                },
                author_id: Field::Value {
                    value: AccountId::new(11),
                    source: sc_content::DataSource::WebApi,
                },
                // The synthetic provider leaves the preview URL unknown, which is the state a host must not
                // confuse with "this provider cannot answer".
                preview_url: Field::Unknown {
                    source: sc_content::DataSource::Community,
                },
                tags: Field::Value {
                    value: vec![],
                    source: sc_content::DataSource::WebApi,
                },
                subscriptions: Field::Unsupported {
                    source: sc_content::DataSource::Community,
                    capability: WorkshopCapability::Details,
                },
                favorites: Field::Denied {
                    source: sc_content::DataSource::WebApi,
                    authorization: AuthorizationRequirement::SignedIn,
                },
                views: Field::Value {
                    value: 4_242,
                    source: sc_content::DataSource::WebApi,
                },
                updated_at_unix_ms: Field::Value {
                    value: 1_700_000_000_000,
                    source: sc_content::DataSource::WebApi,
                },
                file_size: Field::Unknown {
                    source: sc_content::DataSource::UnifiedMessages,
                },
            },
            description: Field::Value {
                value: Utf8Text::new("a description"),
                source: sc_content::DataSource::WebApi,
            },
            created_at_unix_ms: Field::Value {
                value: 1_600_000_000_000,
                source: sc_content::DataSource::WebApi,
            },
            file_size: Field::Value {
                value: 4096,
                source: sc_content::DataSource::WebApi,
            },
            // The item's own content identity is a fact this fixture leaves unstated, so a resolution that
            // reads it falls back to the product-info manifest the fixtures below supply.
            content_manifest: Field::Unknown {
                source: sc_content::DataSource::WebApi,
            },
            visibility: Field::Value {
                value: VisibilityFilter::Public,
                source: sc_content::DataSource::WebApi,
            },
            interaction: WorkshopInteraction {
                subscribed: Field::Value {
                    value: true,
                    source: sc_content::DataSource::WebApi,
                },
                favorited: Field::Value {
                    value: false,
                    source: sc_content::DataSource::WebApi,
                },
            },
            // The seam orders a collection's children by the response's `sortorder`; the ABI is a pass-through
            // of that list, so this fixture carries an already-ordered list and the child read reports it in
            // the same order.
            children: Field::Value {
                value: vec![
                    WorkshopId::new(11),
                    WorkshopId::new(21),
                    WorkshopId::new(31),
                ],
                source: sc_content::DataSource::WebApi,
            },
        }
    }

    /// The same fixture with its visibility replaced, so the one value this release cannot name is read
    /// through the same mapping as every other field.
    fn with_visibility(mut detail: WorkshopDetail, visibility: VisibilityFilter) -> WorkshopDetail {
        detail.visibility = Field::Value {
            value: visibility,
            source: sc_content::DataSource::WebApi,
        };
        detail
    }

    fn read(result: u64, field_ordinal: u32) -> ScWorkshopFieldValue {
        let mut value = ScWorkshopFieldValue {
            struct_size: std::mem::size_of::<ScWorkshopFieldValue>() as u32,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe { sc_workshop_field_read(result, field_ordinal, &mut value) },
            ScStatus::Ok
        );
        assert_eq!(
            value.struct_size,
            std::mem::size_of::<ScWorkshopFieldValue>() as u32
        );
        value
    }

    /// The measure pass (capacity zero, null buffer) reports the length and answers `INVALID_ARGUMENT`,
    /// following [`crate::sc_last_error_message`]; a buffer of exactly that length then succeeds. A smaller
    /// buffer reports the full length and refuses rather than truncating silently.
    fn copy_text(result: u64, field_ordinal: u32) -> String {
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_text_copy(result, field_ordinal, std::ptr::null_mut(), 0, &mut length)
            },
            ScStatus::InvalidArgument
        );
        let mut buffer = vec![0_u8; usize::try_from(length).expect("length")];
        let mut written = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_text_copy(
                    result,
                    field_ordinal,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut written,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(written, length);
        String::from_utf8(buffer).expect("utf8")
    }

    /// The read reports a typed refusal and writes nothing when the engine has no Workshop provider.
    #[test]
    fn details_refuses_an_engine_without_a_provider() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut result = u64::MAX;
        assert_eq!(
            unsafe { sc_workshop_details(token, 42, &mut result) },
            ScStatus::Unsupported
        );
        assert_eq!(result, u64::MAX, "a refused read writes no handle");
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// The coarse Workshop bit is set only when a Workshop provider is installed, mirroring the session and
    /// player families, and the completed read family means the bit is no longer withheld while the ABI
    /// operation mask is empty (ADR 0029, ADR 0033).
    #[test]
    fn the_workshop_capability_bit_is_set_only_with_a_workshop_provider() {
        let mut info = crate::ScEngineInfo {
            struct_size: std::mem::size_of::<crate::ScEngineInfo>() as u32,
            ..crate::ScEngineInfo::default()
        };
        // A provider-less engine reports the bit clear, which is what lets a host report "unsupported"
        // instead of discovering the gap at the first read.
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        assert_eq!(
            unsafe { crate::sc_engine_get_info(token, &mut info) },
            ScStatus::Ok
        );
        assert_eq!(info.capabilities & crate::capability::WORKSHOP, 0);
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);

        // A provider that can answer the read family sets it.
        let engine = sc_content::ContentEngine::new(
            sc_content::ContentEngineOptions::default().with_workshop_provider(
                std::sync::Arc::new(ResolveWorkshopProvider {
                    app_id: Field::Value {
                        value: AppId::new(431_960),
                        source: DataSource::WebApi,
                    },
                }),
            ),
        )
        .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        assert_eq!(
            unsafe { crate::sc_engine_get_info(token, &mut info) },
            ScStatus::Ok
        );
        assert_eq!(
            info.capabilities & crate::capability::WORKSHOP,
            crate::capability::WORKSHOP
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// The request and the output are validated before the provider is consulted, and a null output is a
    /// caller error rather than a crash.
    #[test]
    fn details_validates_its_arguments() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut result = 0_u64;
        assert_eq!(
            unsafe { sc_workshop_details(token, 42, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        // A zero item is a caller error before the provider is consulted.
        assert_eq!(
            unsafe { sc_workshop_details(token, 0, &mut result) },
            ScStatus::InvalidArgument
        );
        // An unknown engine handle is reported, not dereferenced.
        assert_eq!(
            unsafe { sc_workshop_details(999_999, 42, &mut result) },
            ScStatus::InvalidHandle
        );
        // The scoped entry point validates the same two arguments and refuses a zero App, which would
        // otherwise be a silent second spelling of the unscoped read.
        assert_eq!(
            unsafe { sc_workshop_details_in_app(token, 42, 431_960, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_details_in_app(token, 0, 431_960, &mut result) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_details_in_app(token, 42, 0, &mut result) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_details_in_app(999_999, 42, 431_960, &mut result) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// A scoped details read reaches the provider with the App the caller named, and the result reports it;
    /// the unscoped entry point still reports the provider's own App.
    #[test]
    fn details_in_app_carries_the_app_through_to_the_provider() {
        let engine = sc_content::ContentEngine::new(
            sc_content::ContentEngineOptions::default().with_workshop_provider(
                std::sync::Arc::new(ResolveWorkshopProvider {
                    app_id: Field::Value {
                        value: AppId::new(1),
                        source: DataSource::WebApi,
                    },
                }),
            ),
        )
        .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");

        let mut scoped = 0_u64;
        assert_eq!(
            unsafe { sc_workshop_details_in_app(token, 7, 431_960, &mut scoped) },
            ScStatus::Ok
        );
        let mut unscoped = 0_u64;
        assert_eq!(
            unsafe { sc_workshop_details(token, 7, &mut unscoped) },
            ScStatus::Ok
        );

        let scoped_app = read(scoped, workshop_item_field::APP);
        assert_eq!(scoped_app.state, workshop_field::VALUE);
        assert_eq!(scoped_app.value, 431_960);
        let unscoped_app = read(unscoped, workshop_item_field::APP);
        assert_eq!(unscoped_app.state, workshop_field::VALUE);
        assert_eq!(unscoped_app.value, 1);

        assert_eq!(unsafe { sc_workshop_result_release(scoped) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_workshop_result_release(unscoped) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// A field read refuses a short output struct before it looks the result up, and a null output is a
    /// caller error.
    #[test]
    fn field_read_validates_its_output() {
        let mut value = ScWorkshopFieldValue {
            struct_size: 8,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe { sc_workshop_field_read(1, workshop_item_field::APP, &mut value) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(
            unsafe { sc_workshop_field_read(1, workshop_item_field::APP, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        // A handle this process never issued is reported rather than treated as an item.
        let mut value = ScWorkshopFieldValue {
            struct_size: std::mem::size_of::<ScWorkshopFieldValue>() as u32,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe { sc_workshop_field_read(999_999, workshop_item_field::APP, &mut value) },
            ScStatus::InvalidHandle
        );
    }

    /// Every field of the table maps to the value and state the core reported, including the three
    /// unavailable states that must stay distinct readings.
    #[test]
    fn every_field_reads_its_documented_state() {
        let result = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        // The item's identity has no `Field` of its own, so it reports the source that answered the
        // resolution rather than a field's own source.
        let value = read(result, workshop_item_field::ITEM);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::SYNTHETIC);
        assert_eq!(value.value, 4242);

        let value = read(result, workshop_item_field::APP);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.value, 7);

        let value = read(result, workshop_item_field::CONTENT_TYPE);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::COMMUNITY);
        assert_eq!(value.value, u64::from(workshop_content_type::COLLECTION));

        let value = read(result, workshop_item_field::AUTHOR);
        assert_eq!(value.value, 11);

        let value = read(result, workshop_item_field::TAG_COUNT);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.value, 0);

        // A provider that cannot answer a field names the capability; that is not the same reading as a
        // provider that answered "unknown".
        let value = read(result, workshop_item_field::SUBSCRIPTIONS);
        assert_eq!(value.state, workshop_field::UNSUPPORTED);
        assert_eq!(value.detail, workshop_capability::DETAILS as u32);
        assert_eq!(value.value, 0);

        // A field the caller is not authorized for names the requirement instead.
        let value = read(result, workshop_item_field::FAVOURITES);
        assert_eq!(value.state, workshop_field::DENIED);
        assert_eq!(value.detail, workshop_authorization::SIGNED_IN);

        let value = read(result, workshop_item_field::UPDATED_AT);
        assert_eq!(value.value, 1_700_000_000_000);

        let value = read(result, workshop_item_field::CREATED_AT);
        assert_eq!(value.value, 1_600_000_000_000);

        let value = read(result, workshop_item_field::FILE_SIZE);
        assert_eq!(value.value, 4096);

        let value = read(result, workshop_item_field::VISIBILITY);
        assert_eq!(value.value, u64::from(workshop_visibility::PUBLIC));

        // `Any` is a filter meaning "no restriction", not a visibility a provider reported; it has no
        // ordinal in this release, so the reading is unknown rather than a zero a host would act on.
        let any = register_result_for_test(
            with_visibility(detail(), VisibilityFilter::Any),
            workshop_source::SYNTHETIC,
        );
        let value = read(any, workshop_item_field::VISIBILITY);
        assert_eq!(value.state, workshop_field::UNKNOWN);
        assert_eq!(value.detail, 0);
        assert_eq!(value.value, 0);
        assert_eq!(unsafe { sc_workshop_result_release(any) }, ScStatus::Ok);

        let value = read(result, workshop_item_field::SUBSCRIBED);
        assert_eq!(value.value, 1);

        let value = read(result, workshop_item_field::FAVOURITED);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.value, 0);

        // `VIEWS` is the row appended past `UPDATED_AT`, and it is a real decoded counter rather than a zero.
        let value = read(result, workshop_item_field::VIEWS);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::WEB_API);
        assert_eq!(value.value, 4_242);

        // The three text fields report a byte length, and the absent one reports the unknown state with no
        // bytes rather than an empty value that looks present.
        let value = read(result, workshop_item_field::TITLE);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.length, 7);
        let value = read(result, workshop_item_field::DESCRIPTION);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.length, 13);
        let value = read(result, workshop_item_field::PREVIEW_URL);
        assert_eq!(value.state, workshop_field::UNKNOWN);
        assert_eq!(value.source, workshop_source::COMMUNITY);
        assert_eq!(value.length, 0);

        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_workshop_result_release(result) },
            ScStatus::InvalidHandle
        );
    }

    /// The item's own published-content identity is exposed on the resolved item that carried it. A missing
    /// identity keeps the core field's unavailable state rather than becoming zero, and no caller input is
    /// involved in either reading.
    #[test]
    fn an_item_content_manifest_maps_to_the_appended_field_and_missing_stays_unavailable() {
        let mut stated = detail();
        stated.content_manifest = Field::Value {
            value: ManifestId::new(18_000_000_000_000_000_001),
            source: sc_content::DataSource::UnifiedMessages,
        };
        let result = register_result_for_test(stated, workshop_source::SYNTHETIC);
        let value = read(result, workshop_item_field::CONTENT_MANIFEST);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::UNIFIED_MESSAGES);
        assert_eq!(value.value, 18_000_000_000_000_000_001);
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);

        let missing = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        let value = read(missing, workshop_item_field::CONTENT_MANIFEST);
        assert_eq!(value.state, workshop_field::UNKNOWN);
        assert_eq!(value.source, workshop_source::WEB_API);
        assert_eq!(value.value, 0);
        assert_eq!(unsafe { sc_workshop_result_release(missing) }, ScStatus::Ok);
    }

    /// A field ordinal this release does not define is a caller error, in both the field read and the text
    /// copy.
    #[test]
    fn an_unknown_field_ordinal_is_a_caller_error() {
        let result = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        let mut value = ScWorkshopFieldValue {
            struct_size: std::mem::size_of::<ScWorkshopFieldValue>() as u32,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe { sc_workshop_field_read(result, 0, &mut value) },
            ScStatus::InvalidArgument
        );
        let mut length = 0_u64;
        assert_eq!(
            unsafe { sc_workshop_text_copy(result, 0, std::ptr::null_mut(), 0, &mut length) },
            ScStatus::InvalidArgument
        );
        // An ordinal above the table is refused too, rather than being read off the end of the match.
        assert_eq!(
            unsafe { sc_workshop_field_read(result, 99, &mut value) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
    }

    /// The two-pass copy returns the text for a present field, reports the length when asked to measure, and
    /// refuses a short buffer instead of truncating it.
    #[test]
    fn text_copy_is_two_pass_and_never_truncates_silently() {
        let result = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        assert_eq!(
            copy_text(result, workshop_text_field::TITLE),
            "a title".to_owned()
        );
        assert_eq!(
            copy_text(result, workshop_text_field::DESCRIPTION),
            "a description".to_owned()
        );
        // An unknown text field has nothing to copy: the call succeeds with a zero length, and the reason it
        // is empty is the field's state, which `sc_workshop_field_read` reports separately.
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_text_copy(
                    result,
                    workshop_text_field::PREVIEW_URL,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(length, 0);

        // A buffer that is too small reports the full length and refuses the copy.
        let mut short = [0_u8; 4];
        let mut reported = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_text_copy(
                    result,
                    workshop_text_field::TITLE,
                    short.as_mut_ptr(),
                    short.len(),
                    &mut reported,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(reported, 7);
        // A null buffer with a non-zero capacity, and a null length output, are caller errors.
        assert_eq!(
            unsafe {
                sc_workshop_text_copy(
                    result,
                    workshop_text_field::TITLE,
                    std::ptr::null_mut(),
                    4,
                    &mut reported,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_text_copy(
                    result,
                    workshop_text_field::TITLE,
                    short.as_mut_ptr(),
                    short.len(),
                    std::ptr::null_mut(),
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
    }

    /// The text copy ordinals name the same fields as the item table's text entries, so a host that reads a
    /// field's ordinal can copy exactly that field.
    #[test]
    fn text_copy_ordinals_match_the_item_table() {
        let result = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        assert_eq!(
            read(result, workshop_item_field::TITLE).length,
            copy_text(result, workshop_text_field::TITLE).len() as u64
        );
        assert_eq!(
            read(result, workshop_item_field::DESCRIPTION).length,
            copy_text(result, workshop_text_field::DESCRIPTION).len() as u64
        );
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
    }

    /// A detail whose summary carries a stated tag list, so the tag text copy has something to copy.
    fn with_tags(tags: &[&str]) -> WorkshopDetail {
        let mut detail = detail();
        detail.summary.tags = Field::Value {
            value: tags
                .iter()
                .map(|tag| sc_content::WorkshopTag::new(*tag).expect("synthetic tag"))
                .collect(),
            source: sc_content::DataSource::WebApi,
        };
        detail
    }

    /// The measure/allocate/copy round trip for one tag of one resolved item.
    fn copy_tag(result: u64, tag_index: u32) -> String {
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_result_tag_text_copy(
                    result,
                    tag_index,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
        let mut buffer = vec![0_u8; usize::try_from(length).expect("length")];
        let mut written = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_result_tag_text_copy(
                    result,
                    tag_index,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut written,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(written, length);
        String::from_utf8(buffer).expect("utf8")
    }

    /// A collection's children are read from the details result handle that already exists, in the order the
    /// seam stated, and an index outside that list is a caller error.
    #[test]
    fn child_reads_report_the_ordered_list_and_refuse_an_index_outside_it() {
        let result = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        let mut count = u32::MAX;
        assert_eq!(
            unsafe { sc_workshop_result_child_count(result, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(count, 3);
        for (index, expected) in [(0_u32, 11_u64), (1, 21), (2, 31)] {
            let mut child = 0_u64;
            assert_eq!(
                unsafe { sc_workshop_result_child_read(result, index, &mut child) },
                ScStatus::Ok
            );
            assert_eq!(child, expected, "the seam's order is a pass-through");
        }
        // An index at the count is outside the list, exactly as a page item index is.
        let mut child = 0_u64;
        assert_eq!(
            unsafe { sc_workshop_result_child_read(result, 3, &mut child) },
            ScStatus::InvalidArgument
        );
        assert_eq!(child, 0);
        // A null output, a null count, and a retired handle are the same caller errors the other result
        // readers report.
        assert_eq!(
            unsafe { sc_workshop_result_child_read(result, 0, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_result_child_count(result, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_workshop_result_child_count(result, &mut count) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe { sc_workshop_result_child_read(result, 0, &mut child) },
            ScStatus::InvalidHandle
        );

        // An item whose children are not a stated list has none to read, so the count is zero and every index
        // is outside it rather than a fabricated identity.
        let unknown = register_result_for_test(
            with_children(Field::Unknown {
                source: sc_content::DataSource::Community,
            }),
            workshop_source::SYNTHETIC,
        );
        assert_eq!(
            unsafe { sc_workshop_result_child_count(unknown, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(count, 0);
        assert_eq!(
            unsafe { sc_workshop_result_child_read(unknown, 0, &mut child) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_workshop_result_release(unknown) }, ScStatus::Ok);
    }

    /// The same fixture with its children replaced, so both the stated and the unavailable readings are
    /// exercised without a second fixture function.
    fn with_children(children: Field<Vec<WorkshopId>>) -> WorkshopDetail {
        let mut detail = detail();
        detail.children = children;
        detail
    }

    /// Tag text is two-pass and caller-owned like every other copy in this module, and it is never joined
    /// into one delimiter string.
    #[test]
    fn result_tag_text_copy_is_two_pass_and_never_truncates_silently() {
        let result = register_result_for_test(
            with_tags(&["Synthetic", "Scene"]),
            workshop_source::SYNTHETIC,
        );
        assert_eq!(copy_tag(result, 0), "Synthetic".to_owned());
        assert_eq!(copy_tag(result, 1), "Scene".to_owned());

        // A buffer below the tag's length copies what fits but reports the full length and refuses, rather
        // than silently truncating.
        let mut short = [0_u8; 4];
        let mut reported = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_result_tag_text_copy(
                    result,
                    0,
                    short.as_mut_ptr(),
                    short.len(),
                    &mut reported,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(reported, 9);
        // A tag index outside the item's stated list is a caller error rather than an absent string.
        assert_eq!(
            unsafe {
                sc_workshop_result_tag_text_copy(
                    result,
                    2,
                    short.as_mut_ptr(),
                    short.len(),
                    &mut reported,
                )
            },
            ScStatus::InvalidArgument
        );
        // A null length output, a non-zero capacity with a null buffer, and a retired handle are caller errors.
        assert_eq!(
            unsafe {
                sc_workshop_result_tag_text_copy(
                    result,
                    0,
                    short.as_mut_ptr(),
                    short.len(),
                    std::ptr::null_mut(),
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_result_tag_text_copy(result, 0, std::ptr::null_mut(), 4, &mut reported)
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
        assert_eq!(
            unsafe {
                sc_workshop_result_tag_text_copy(
                    result,
                    0,
                    short.as_mut_ptr(),
                    short.len(),
                    &mut reported,
                )
            },
            ScStatus::InvalidHandle
        );
    }

    /// A page row reports a tag count and its tag strings through the same numbering, and a page that holds
    /// comments has no tags to copy at all.
    #[test]
    fn page_tag_text_copy_reads_a_rows_tags() {
        let mut tagged = summary(4242, "a title");
        tagged.tags = Field::Value {
            value: vec![
                sc_content::WorkshopTag::new("Synthetic").expect("tag"),
                sc_content::WorkshopTag::new("Scene").expect("tag"),
            ],
            source: sc_content::DataSource::WebApi,
        };
        let page = register_page_for_test(
            vec![tagged, summary(4343, "another title")],
            workshop_source::SYNTHETIC,
        );
        assert_eq!(read_page(page, 0, workshop_item_field::TAG_COUNT).value, 2);

        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_page_tag_text_copy(page, 0, 1, std::ptr::null_mut(), 0, &mut length)
            },
            ScStatus::InvalidArgument
        );
        let mut buffer = vec![0_u8; usize::try_from(length).expect("length")];
        let mut written = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_page_tag_text_copy(
                    page,
                    0,
                    1,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut written,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(String::from_utf8(buffer).expect("utf8"), "Scene");
        // The second item stated no tags, so every tag index is outside its list; an item index outside the
        // page is a caller error too.
        assert_eq!(
            unsafe {
                sc_workshop_page_tag_text_copy(page, 1, 0, std::ptr::null_mut(), 0, &mut length)
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_tag_text_copy(page, 2, 0, std::ptr::null_mut(), 0, &mut length)
            },
            ScStatus::InvalidArgument
        );

        // A comment page has no tags, so the summary tag copy refuses it rather than answering a space whose
        // numbers mean something else.
        let comments = register_comment_page_for_test(
            vec![sc_content::WorkshopComment {
                id: sc_content::CommentId::new(11),
                item_id: WorkshopId::new(4242),
                author_id: Field::Value {
                    value: AccountId::new(2),
                    source: sc_content::DataSource::Community,
                },
                body: Field::Value {
                    value: Utf8Text::new("a synthetic comment"),
                    source: sc_content::DataSource::Community,
                },
                created_at_unix_ms: Field::Unknown {
                    source: sc_content::DataSource::Community,
                },
                updated_at_unix_ms: Field::Unknown {
                    source: sc_content::DataSource::Community,
                },
            }],
            workshop_source::COMMUNITY,
            None,
            None,
            0,
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_tag_text_copy(comments, 0, 0, std::ptr::null_mut(), 0, &mut length)
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_workshop_page_release(comments) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
    }

    /// The appended `VIEWS` row is the same reading on a page row and on a details result, which is what keeps
    /// a detail header from depending on which call produced the item.
    #[test]
    fn the_views_ordinal_reads_on_a_page_row_and_on_a_result() {
        let page = register_page_for_test(summary_page(), workshop_source::SYNTHETIC);
        let value = read_page(page, 0, workshop_item_field::VIEWS);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::WEB_API);
        assert_eq!(value.value, 4_242);
        let second = read_page(page, 1, workshop_item_field::VIEWS);
        assert_eq!(second.value, 4_242);
        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);

        let result = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        assert_eq!(read(result, workshop_item_field::VIEWS).value, 4_242);
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
    }

    /// A comment write refuses a zero identity, an empty body, a non-UTF-8 body, an over-ceiling body, and a
    /// null buffer before any provider is consulted, and an unknown engine after that.
    #[test]
    fn a_comment_write_validates_its_arguments_before_the_provider() {
        let body = b"a synthetic comment";
        assert_eq!(
            unsafe { sc_workshop_post_comment(1, 0, 2, body.as_ptr(), body.len()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_post_comment(1, 1, 0, body.as_ptr(), body.len()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_post_comment(1, 1, 2, std::ptr::null(), 0) },
            ScStatus::InvalidArgument
        );
        // A non-zero length with a null pointer is a caller error rather than a dereference.
        assert_eq!(
            unsafe { sc_workshop_post_comment(1, 1, 2, std::ptr::null(), body.len()) },
            ScStatus::InvalidArgument
        );
        // A body that is not UTF-8 is refused with the same status the neighbouring text readers use.
        let invalid = [0xff_u8, 0xfe];
        assert_eq!(
            unsafe { sc_workshop_post_comment(1, 1, 2, invalid.as_ptr(), invalid.len()) },
            ScStatus::InvalidArgument
        );
        // A body past this SDK's ceiling is refused the same way.
        let oversized = vec![b'x'; sc_content::MAX_COMMENT_BYTES + 1];
        assert_eq!(
            unsafe { sc_workshop_post_comment(1, 1, 2, oversized.as_ptr(), oversized.len()) },
            ScStatus::InvalidArgument
        );
        // A well-formed request with an unknown engine is a handle error, and nothing was sent.
        assert_eq!(
            unsafe { sc_workshop_post_comment(999_999, 1, 2, body.as_ptr(), body.len()) },
            ScStatus::InvalidHandle
        );
        // A well-formed request on an engine that has no Workshop provider is the same typed refusal the
        // other operations report, rather than a silent success.
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        assert_eq!(
            unsafe { sc_workshop_post_comment(token, 1, 2, body.as_ptr(), body.len()) },
            ScStatus::Unsupported
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// An item as a browse or search page reports it: the same summary the details read reports, with its
    /// own presence state per field. This is the first item of every page fixture below.
    fn summary(id: u64, title: &str) -> WorkshopSummary {
        WorkshopSummary {
            id: WorkshopId::new(id),
            app_id: Field::Value {
                value: AppId::new(7),
                source: sc_content::DataSource::WebApi,
            },
            content_type: Field::Value {
                value: WorkshopContentType::Item,
                source: sc_content::DataSource::Community,
            },
            title: Field::Value {
                value: Utf8Text::new(title),
                source: sc_content::DataSource::WebApi,
            },
            author_id: Field::Value {
                value: AccountId::new(11),
                source: sc_content::DataSource::WebApi,
            },
            // A page item can be just as unavailable as a resolved one, so the page reads must keep the four
            // states distinct rather than flattening them.
            preview_url: Field::Unknown {
                source: sc_content::DataSource::Community,
            },
            tags: Field::Value {
                value: vec![],
                source: sc_content::DataSource::WebApi,
            },
            subscriptions: Field::Unsupported {
                source: sc_content::DataSource::Community,
                capability: WorkshopCapability::Search,
            },
            favorites: Field::Denied {
                source: sc_content::DataSource::WebApi,
                authorization: AuthorizationRequirement::SignedIn,
            },
            // The one row past `UPDATED_AT` a page item can answer, so a page-row read and a details read
            // report the same counter for the same item.
            views: Field::Value {
                value: 4_242,
                source: sc_content::DataSource::WebApi,
            },
            // A page row carries the size only when the read asked the service for the item's metadata.
            file_size: Field::Value {
                value: 1_048_576,
                source: sc_content::DataSource::WebApi,
            },
            updated_at_unix_ms: Field::Value {
                value: 1_700_000_000_000,
                source: sc_content::DataSource::WebApi,
            },
        }
    }

    /// A two-item page, so an item index has something to be wrong about and the second item proves the
    /// index selects the summary rather than always the first.
    fn summary_page() -> Vec<WorkshopSummary> {
        vec![summary(4242, "a title"), summary(4343, "another title")]
    }

    fn read_page(page: u64, index: u32, field_ordinal: u32) -> ScWorkshopFieldValue {
        let mut value = ScWorkshopFieldValue {
            struct_size: std::mem::size_of::<ScWorkshopFieldValue>() as u32,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_field_read(page, index, field_ordinal, &mut value) },
            ScStatus::Ok
        );
        assert_eq!(
            value.struct_size,
            std::mem::size_of::<ScWorkshopFieldValue>() as u32
        );
        value
    }

    /// The same measure-pass convention as the item copy: capacity zero reports the length and answers
    /// `INVALID_ARGUMENT`, and a buffer of exactly that length then succeeds.
    fn copy_page_text(page: u64, index: u32, field_ordinal: u32) -> String {
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    index,
                    field_ordinal,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
        let mut buffer = vec![0_u8; usize::try_from(length).expect("length")];
        let mut written = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    index,
                    field_ordinal,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut written,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(written, length);
        String::from_utf8(buffer).expect("utf8")
    }

    fn search_request() -> ScWorkshopSearchRequest {
        ScWorkshopSearchRequest {
            struct_size: std::mem::size_of::<ScWorkshopSearchRequest>() as u32,
            sort: workshop_sort::RELEVANCE,
            trend_window: workshop_trend_window::DEFAULT,
            page_size: 20,
            ..ScWorkshopSearchRequest::default()
        }
    }

    /// The search refuses an engine with no Workshop provider, and the refusal happens before a handle is
    /// issued so a caller never sees a page it cannot read.
    #[test]
    fn search_refuses_an_engine_without_a_provider() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let request = search_request();
        let mut page = u64::MAX;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        assert_eq!(page, u64::MAX, "a refused search writes no handle");
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// A request is validated before the provider is consulted: a short struct, a zero page size, an
    /// unknown sort or content-type ordinal, and a null output are all caller errors on a provider-less
    /// engine, which could not otherwise tell them apart from "no provider".
    #[test]
    fn search_validates_its_request_and_output() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut page = 0_u64;
        let mut request = search_request();
        request.struct_size = 4;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::InvalidStructSize
        );
        // A zero page size is refused rather than defaulted, so a host cannot ask for an unbounded page.
        let mut request = search_request();
        request.page_size = 0;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // A sort this release does not define, and a content type it does not define, are both refused.
        let mut request = search_request();
        request.sort = 99;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        let mut request = search_request();
        let kinds = [99_u32];
        request.content_types = kinds.as_ptr();
        request.content_type_count = 1;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // A content-type ordinal in range is accepted by validation, so the refusal above is the ordinal and
        // not the list.
        let mut request = search_request();
        let kinds = [workshop_content_type::ITEM];
        request.content_types = kinds.as_ptr();
        request.content_type_count = 1;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        // A window the core cannot express is refused rather than silently answered without it.
        let mut request = search_request();
        request.trend_window = workshop_trend_window::WEEK;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        // Null request and null output are caller errors rather than crashes.
        let request = search_request();
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_search(token, std::ptr::null(), &mut page) },
            ScStatus::InvalidArgument
        );
        // An unknown engine handle is reported, not dereferenced.
        assert_eq!(
            unsafe { sc_workshop_search(999_999, &request, &mut page) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// A tag entry's own size, and the pointer pairs a request names, are validated the same way every other
    /// request on this frame validates them.
    #[test]
    fn search_validates_its_tag_list() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut page = 0_u64;
        let tag = b"horror";
        let mut request = search_request();
        // A null tag list with a non-zero count is a caller error, not a dereference.
        request.tag_count = 1;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // A short tag entry is refused before its pointer is read.
        let mut entry = ScWorkshopSearchTag {
            struct_size: 4,
            ..ScWorkshopSearchTag::default()
        };
        request.tags = &entry;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::InvalidStructSize
        );
        // A well-formed entry passes validation, so the refusals above are the entry and not the tags.
        entry.struct_size = std::mem::size_of::<ScWorkshopSearchTag>() as u32;
        entry.value = tag.as_ptr();
        entry.value_length = tag.len();
        request.tags = &entry;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        // An empty tag is the core's own refusal, mapped to a caller error.
        let empty = ScWorkshopSearchTag {
            struct_size: std::mem::size_of::<ScWorkshopSearchTag>() as u32,
            exclude: 0,
            value: tag.as_ptr(),
            value_length: 0,
        };
        request.tags = &empty;
        assert_eq!(
            unsafe { sc_workshop_search(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// A page reads item by item and field by field, through the same summary rows and the same four
    /// presence states the details operation reports.
    #[test]
    fn page_fields_read_every_item_and_documented_state() {
        let page = register_page_for_test(summary_page(), workshop_source::SYNTHETIC);
        let mut count = 0_u32;
        assert_eq!(
            unsafe { sc_workshop_page_size(page, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(count, 2);

        // The index selects the item: the identity and the title both follow it.
        let value = read_page(page, 0, workshop_item_field::ITEM);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::SYNTHETIC);
        assert_eq!(value.value, 4242);
        assert_eq!(
            read_page(page, 0, workshop_item_field::TITLE).length,
            "a title".len() as u64
        );
        assert_eq!(read_page(page, 1, workshop_item_field::ITEM).value, 4343);
        assert_eq!(
            read_page(page, 1, workshop_item_field::TITLE).length,
            "another title".len() as u64
        );

        let value = read_page(page, 0, workshop_item_field::APP);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.value, 7);
        let value = read_page(page, 0, workshop_item_field::CONTENT_TYPE);
        assert_eq!(value.source, workshop_source::COMMUNITY);
        assert_eq!(value.value, u64::from(workshop_content_type::ITEM));
        assert_eq!(read_page(page, 0, workshop_item_field::AUTHOR).value, 11);
        assert_eq!(read_page(page, 0, workshop_item_field::TAG_COUNT).value, 0);
        assert_eq!(
            read_page(page, 0, workshop_item_field::UPDATED_AT).value,
            1_700_000_000_000
        );
        // A page row answers the item's size from the same summary the details half reads: the row's own
        // request is what decides whether the service sent one, not the ordinal's availability.
        let value = read_page(page, 0, workshop_item_field::FILE_SIZE);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.value, 1_048_576);

        // The three unavailable states stay distinct readings, exactly as they are for a resolved item.
        let value = read_page(page, 0, workshop_item_field::SUBSCRIPTIONS);
        assert_eq!(value.state, workshop_field::UNSUPPORTED);
        assert_eq!(value.detail, workshop_capability::SEARCH as u32);
        let value = read_page(page, 0, workshop_item_field::FAVOURITES);
        assert_eq!(value.state, workshop_field::DENIED);
        assert_eq!(value.detail, workshop_authorization::SIGNED_IN);
        let value = read_page(page, 0, workshop_item_field::PREVIEW_URL);
        assert_eq!(value.state, workshop_field::UNKNOWN);
        assert_eq!(value.source, workshop_source::COMMUNITY);
        assert_eq!(value.length, 0);

        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_workshop_page_release(page) },
            ScStatus::InvalidHandle
        );
    }

    /// A page reports its own source and cursor as well as its items, so a host can keep paging and show
    /// that an answer came from a fallback.
    #[test]
    fn page_state_reports_the_source_cursor_and_total() {
        let page = register_page_for_test_for_owner(
            summary_page(),
            workshop_source::COMMUNITY,
            Some(57),
            Some(2),
            0,
        );
        let mut state = ScWorkshopSearchPage {
            struct_size: std::mem::size_of::<ScWorkshopSearchPage>() as u32,
            ..ScWorkshopSearchPage::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_state(page, &mut state) },
            ScStatus::Ok
        );
        assert_eq!(
            state.struct_size,
            std::mem::size_of::<ScWorkshopSearchPage>() as u32
        );
        assert_eq!(state.source, workshop_source::COMMUNITY);
        assert_eq!(state.next_offset, 2);
        assert_eq!(state.total, 57);

        // A page the provider gave no cursor or total for reports zero in both, which is the same reading
        // as "no further page" and "no total".
        let bare = register_page_for_test(summary_page(), workshop_source::SYNTHETIC);
        let mut state = ScWorkshopSearchPage {
            struct_size: std::mem::size_of::<ScWorkshopSearchPage>() as u32,
            ..ScWorkshopSearchPage::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_state(bare, &mut state) },
            ScStatus::Ok
        );
        assert_eq!(state.next_offset, 0);
        assert_eq!(state.total, 0);
        assert_eq!(state.source, workshop_source::SYNTHETIC);

        // A short output struct, a null output, and an unknown handle are each reported.
        let mut short = ScWorkshopSearchPage {
            struct_size: 8,
            ..ScWorkshopSearchPage::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_state(page, &mut short) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(
            unsafe { sc_workshop_page_state(page, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        // An unknown handle is reported once the output struct's own size is accepted, so the two refusals
        // stay distinguishable.
        let mut unknown = ScWorkshopSearchPage {
            struct_size: std::mem::size_of::<ScWorkshopSearchPage>() as u32,
            ..ScWorkshopSearchPage::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_state(999_999, &mut unknown) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_workshop_page_release(bare) }, ScStatus::Ok);
    }

    /// A page's text copy follows the item copy's two-pass rule and its copy ordinals, and a detail-only
    /// ordinal reads as an absent field rather than an error.
    #[test]
    fn page_text_copy_is_two_pass_and_bound_to_the_page() {
        let page = register_page_for_test(summary_page(), workshop_source::SYNTHETIC);
        assert_eq!(
            copy_page_text(page, 0, workshop_text_field::TITLE),
            "a title".to_owned()
        );
        assert_eq!(
            copy_page_text(page, 1, workshop_text_field::TITLE),
            "another title".to_owned()
        );
        // An unknown text field has nothing to copy: the call succeeds with a zero length, and the reason it
        // is empty is the field's state, which the field read reports separately.
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    0,
                    workshop_text_field::PREVIEW_URL,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(length, 0);
        // `DESCRIPTION` is a detail-only row, so a page item has no bytes for it either.
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    0,
                    workshop_text_field::DESCRIPTION,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(length, 0);
        // A buffer that is too small reports the full length and refuses the copy.
        let mut short = [0_u8; 4];
        let mut reported = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    0,
                    workshop_text_field::TITLE,
                    short.as_mut_ptr(),
                    short.len(),
                    &mut reported,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(reported, 7);
        // A null buffer with a non-zero capacity, and a null length output, are caller errors.
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    0,
                    workshop_text_field::TITLE,
                    std::ptr::null_mut(),
                    4,
                    &mut reported,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    0,
                    workshop_text_field::TITLE,
                    short.as_mut_ptr(),
                    short.len(),
                    std::ptr::null_mut(),
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
    }

    /// An ordinal or an item index a page cannot answer is a caller error, and the two reads that carry an
    /// item index both report it rather than reading off the end.
    #[test]
    fn page_reads_refuse_an_unknown_ordinal_or_index() {
        let page = register_page_for_test(summary_page(), workshop_source::SYNTHETIC);
        let mut value = ScWorkshopFieldValue {
            struct_size: std::mem::size_of::<ScWorkshopFieldValue>() as u32,
            ..ScWorkshopFieldValue::default()
        };
        // An ordinal above the item table, and the zero ordinal, are both undefined.
        assert_eq!(
            unsafe { sc_workshop_page_field_read(page, 0, 99, &mut value) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_page_field_read(page, 0, 0, &mut value) },
            ScStatus::InvalidArgument
        );
        // A detail-only row is an item's row, not a page item's, so a page refuses it too.
        assert_eq!(
            unsafe {
                sc_workshop_page_field_read(page, 0, workshop_item_field::DESCRIPTION, &mut value)
            },
            ScStatus::InvalidArgument
        );
        // The second item is the last valid index; the one past it is a caller error.
        assert_eq!(
            unsafe { sc_workshop_page_field_read(page, 2, workshop_item_field::ITEM, &mut value) },
            ScStatus::InvalidArgument
        );
        let mut length = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    2,
                    workshop_text_field::TITLE,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
        // A short output struct, a null output, and a handle this process never issued are each reported.
        let mut short = ScWorkshopFieldValue {
            struct_size: 8,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_field_read(page, 0, workshop_item_field::ITEM, &mut short) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_field_read(
                    page,
                    0,
                    workshop_item_field::ITEM,
                    std::ptr::null_mut(),
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_page_size(page, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_page_size(999_999, &mut 0_u32) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_field_read(999_999, 0, workshop_item_field::ITEM, &mut value)
            },
            ScStatus::InvalidHandle
        );
        // A result handle is not a page handle, so it is not accepted by the page reads.
        let result = register_result_for_test(detail(), workshop_source::SYNTHETIC);
        assert_eq!(
            unsafe {
                sc_workshop_page_field_read(result, 0, workshop_item_field::ITEM, &mut value)
            },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_workshop_result_release(result) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
    }

    /// Releasing the engine that resolved a page retires it, exactly as it retires a resolved item.
    #[test]
    fn releasing_an_engine_retires_its_pages() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let page = register_page_for_test_for_owner(
            summary_page(),
            workshop_source::SYNTHETIC,
            None,
            None,
            token,
        );
        // A comment page lives in the same table, so it dies with its engine the same way.
        let comments = register_comment_page_for_test(
            comment_page(),
            workshop_source::SYNTHETIC,
            None,
            None,
            token,
        );
        let mut count = 0_u32;
        assert_eq!(
            unsafe { sc_workshop_page_size(page, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(
            unsafe { sc_workshop_page_size(comments, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_workshop_page_size(page, &mut count) },
            ScStatus::InvalidHandle,
            "a page cannot outlive the engine that resolved it"
        );
        assert_eq!(
            unsafe { sc_workshop_page_size(comments, &mut count) },
            ScStatus::InvalidHandle,
            "a comment page cannot outlive its engine either"
        );
    }

    fn author_request() -> ScWorkshopAuthorRequest {
        ScWorkshopAuthorRequest {
            struct_size: std::mem::size_of::<ScWorkshopAuthorRequest>() as u32,
            author_id: 11,
            page_size: 20,
            ..ScWorkshopAuthorRequest::default()
        }
    }

    #[test]
    fn personal_sort_ordinals_map_without_changing_legacy_default() {
        for (ordinal, expected) in [
            (0, sc_content::WorkshopSort::Relevance),
            (1, sc_content::WorkshopSort::RelationshipDateDescending),
            (2, sc_content::WorkshopSort::TitleAscending),
            (3, sc_content::WorkshopSort::LastUpdated),
            (4, sc_content::WorkshopSort::MostRecent),
        ] {
            let mut request = personal_request();
            request.sort = ordinal;
            assert_eq!(personal_query(&request).expect("query").1.sort, expected);
        }
        let mut request = personal_request();
        request.sort = 99;
        assert_eq!(personal_query(&request), Err(ScStatus::InvalidArgument));
    }

    #[test]
    fn personal_abi_accepts_old_allocation_without_reading_sort_tail() {
        // Exactly 32 readable bytes: a full-struct dereference would exceed this allocation.
        #[repr(C)]
        struct OldRequest {
            size: u32,
            reserved: u32,
            account: u64,
            list: u32,
            page_size: u32,
            offset: u32,
            app: u32,
        }
        let old = OldRequest {
            size: 32,
            reserved: 0,
            account: 11,
            list: 2,
            page_size: 8,
            offset: 0,
            app: 431960,
        };
        assert_eq!(std::mem::size_of_val(&old), 32);
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut page = 912;
        assert_eq!(
            unsafe {
                sc_workshop_personal_items(token, (&old as *const OldRequest).cast(), &mut page)
            },
            ScStatus::Unsupported
        );
        assert_eq!(page, 912);
        let mut request = personal_request();
        request.sort = 99;
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        request.struct_size = 32;
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        unsafe { crate::sc_engine_release(token) };
    }

    fn personal_request() -> ScWorkshopPersonalRequest {
        ScWorkshopPersonalRequest {
            struct_size: std::mem::size_of::<ScWorkshopPersonalRequest>() as u32,
            account_id: 11,
            list: workshop_personal_list::PUBLISHED,
            page_size: 20,
            ..ScWorkshopPersonalRequest::default()
        }
    }

    /// Both new reads refuse an engine with no Workshop provider, and the refusal happens before a handle is
    /// issued so a caller never sees a page it cannot read.
    #[test]
    fn author_and_personal_items_refuse_an_engine_without_a_provider() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let request = author_request();
        let mut page = u64::MAX;
        assert_eq!(
            unsafe { sc_workshop_author_items(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        assert_eq!(page, u64::MAX, "a refused author read writes no handle");
        let request = personal_request();
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        assert_eq!(page, u64::MAX, "a refused personal read writes no handle");
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// The author request is validated before the provider is consulted: a short struct, a zero author, a zero
    /// page size, an unknown content-type ordinal, and a null output or request are all caller errors on a
    /// provider-less engine, which could not otherwise tell them apart from "no provider".
    #[test]
    fn author_items_validates_its_request_and_output() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut page = 0_u64;
        let mut request = author_request();
        request.struct_size = 4;
        assert_eq!(
            unsafe { sc_workshop_author_items(token, &request, &mut page) },
            ScStatus::InvalidStructSize
        );
        // A zero author and a zero page size are both refused rather than defaulted, so a host cannot ask for
        // an author nobody authored as, or for an unbounded page.
        let mut request = author_request();
        request.author_id = 0;
        assert_eq!(
            unsafe { sc_workshop_author_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        let mut request = author_request();
        request.page_size = 0;
        assert_eq!(
            unsafe { sc_workshop_author_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // The content-type filter is the same ordinal space a field read reports, so an undefined number is a
        // caller error rather than an ignored filter that would answer a wider query.
        let mut request = author_request();
        let kinds = [99_u32];
        request.content_types = kinds.as_ptr();
        request.content_type_count = 1;
        assert_eq!(
            unsafe { sc_workshop_author_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // An ordinal in range passes validation, so the refusal above is the ordinal and not the list.
        let mut request = author_request();
        let kinds = [workshop_content_type::ITEM];
        request.content_types = kinds.as_ptr();
        request.content_type_count = 1;
        assert_eq!(
            unsafe { sc_workshop_author_items(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        // Null request and null output are caller errors rather than crashes, and an unknown engine handle is
        // reported rather than dereferenced.
        let request = author_request();
        assert_eq!(
            unsafe { sc_workshop_author_items(token, &request, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_author_items(token, std::ptr::null(), &mut page) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_author_items(999_999, &request, &mut page) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// The personal request is validated before the provider is consulted, including the personal-list
    /// ordinal: a number this release does not define is a caller error rather than a silent fallback to the
    /// published list.
    #[test]
    fn personal_items_validates_its_request_and_output() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut page = 0_u64;
        let mut request = personal_request();
        request.struct_size = 4;
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::InvalidStructSize
        );
        // A zero account is refused: the request names both the list's owner and the acting account, and
        // neither can be the anonymous identity.
        let mut request = personal_request();
        request.account_id = 0;
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        let mut request = personal_request();
        request.page_size = 0;
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // The zero list ordinal and one past the vocabulary are both undefined.
        let mut request = personal_request();
        request.list = 0;
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        let mut request = personal_request();
        request.list = 99;
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // Every defined ordinal passes validation, so the refusals above are the ordinal and not the list.
        for list in [
            workshop_personal_list::PUBLISHED,
            workshop_personal_list::SUBSCRIBED,
            workshop_personal_list::FAVORITED,
        ] {
            let mut request = personal_request();
            request.list = list;
            assert_eq!(
                unsafe { sc_workshop_personal_items(token, &request, &mut page) },
                ScStatus::Unsupported
            );
        }
        // Null request and null output are caller errors rather than crashes, and an unknown engine handle is
        // reported rather than dereferenced.
        let request = personal_request();
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, &request, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_personal_items(token, std::ptr::null(), &mut page) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_personal_items(999_999, &request, &mut page) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// The personal request's App field becomes the filter the read is asked with. Zero is the unscoped
    /// question the request asked before the field existed - the spare word it reuses was always zero - and a
    /// named App scopes the read to that App's Workshop.
    #[test]
    fn a_personal_request_maps_its_app_field_to_the_filter() {
        let (_, query) = personal_query(&personal_request()).expect("an unscoped personal query");
        assert_eq!(query.filter.app_id, None);

        let mut request = personal_request();
        request.app_id = 431_960;
        let (_, query) = personal_query(&request).expect("a scoped personal query");
        assert_eq!(query.filter.app_id, Some(AppId::new(431_960)));
    }

    /// Both new operations resolve into the same page registry `search` uses and are read through the same
    /// calls, so a page of synthetic summaries is registered here with the same fixture the search page tests
    /// use and read item by item, field by field, through the shared readers.
    #[test]
    fn author_and_personal_pages_share_the_page_readers() {
        let page = register_page_for_test_for_owner(
            summary_page(),
            workshop_source::COMMUNITY,
            Some(2),
            Some(2),
            0,
        );
        let mut count = 0_u32;
        assert_eq!(
            unsafe { sc_workshop_page_size(page, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(count, 2);
        // The item index selects the summary, and the field ordinals are the summary rows of the item table.
        assert_eq!(read_page(page, 1, workshop_item_field::ITEM).value, 4343);
        assert_eq!(
            read_page(page, 1, workshop_item_field::TITLE).length,
            "another title".len() as u64
        );
        assert_eq!(
            copy_page_text(page, 0, workshop_text_field::TITLE),
            "a title".to_owned()
        );
        // The page's own readings are the same response-level source, cursor, and total a search page reports.
        let mut state = ScWorkshopSearchPage {
            struct_size: std::mem::size_of::<ScWorkshopSearchPage>() as u32,
            ..ScWorkshopSearchPage::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_state(page, &mut state) },
            ScStatus::Ok
        );
        assert_eq!(state.source, workshop_source::COMMUNITY);
        assert_eq!(state.next_offset, 2);
        assert_eq!(state.total, 2);
        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
    }

    fn comments_request() -> ScWorkshopCommentsRequest {
        ScWorkshopCommentsRequest {
            struct_size: std::mem::size_of::<ScWorkshopCommentsRequest>() as u32,
            item_id: 4242,
            sort: workshop_comment_sort::NEWEST_FIRST,
            page_size: 20,
            ..ScWorkshopCommentsRequest::default()
        }
    }

    /// One comment as a comment page reports it: the two identities the core does not wrap in a `Field`, and
    /// the four fields it does, so one fixture exercises the whole comment table.
    fn comment(id: u64, body: &str) -> WorkshopComment {
        WorkshopComment {
            id: CommentId::new(id),
            item_id: WorkshopId::new(4242),
            author_id: Field::Value {
                value: AccountId::new(11),
                source: sc_content::DataSource::WebApi,
            },
            body: Field::Value {
                value: Utf8Text::new(body),
                source: sc_content::DataSource::WebApi,
            },
            created_at_unix_ms: Field::Value {
                value: 1_600_000_000_000,
                source: sc_content::DataSource::WebApi,
            },
            // A page item can be just as unavailable as a resolved one, so the comment reads must keep the
            // four states distinct rather than flattening them.
            updated_at_unix_ms: Field::Unknown {
                source: sc_content::DataSource::Community,
            },
        }
    }

    /// A two-comment page, so the item index has something to be wrong about and the second comment proves
    /// the index selects the comment rather than always the first.
    fn comment_page() -> Vec<WorkshopComment> {
        vec![
            comment(77, "a comment body"),
            comment(78, "another comment body"),
        ]
    }

    fn read_comment(page: u64, index: u32, field_ordinal: u32) -> ScWorkshopFieldValue {
        let mut value = ScWorkshopFieldValue {
            struct_size: std::mem::size_of::<ScWorkshopFieldValue>() as u32,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_comment_field_read(page, index, field_ordinal, &mut value) },
            ScStatus::Ok
        );
        assert_eq!(
            value.struct_size,
            std::mem::size_of::<ScWorkshopFieldValue>() as u32
        );
        value
    }

    /// The same measure-pass convention as the item copy: capacity zero reports the length and answers
    /// `INVALID_ARGUMENT`, and a buffer of exactly that length then succeeds.
    fn copy_comment_text(page: u64, index: u32, field_ordinal: u32) -> String {
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_text_copy(
                    page,
                    index,
                    field_ordinal,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
        let mut buffer = vec![0_u8; usize::try_from(length).expect("length")];
        let mut written = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_text_copy(
                    page,
                    index,
                    field_ordinal,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut written,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(written, length);
        String::from_utf8(buffer).expect("utf8")
    }

    /// The comments read refuses an engine with no Workshop provider, and the refusal happens before a handle
    /// is issued so a caller never sees a page it cannot read.
    #[test]
    fn comments_refuse_an_engine_without_a_provider() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let request = comments_request();
        let mut page = u64::MAX;
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, &mut page) },
            ScStatus::Unsupported
        );
        assert_eq!(page, u64::MAX, "a refused comments read writes no handle");
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// The comments request is validated before the provider is consulted: a short struct, a zero item, a
    /// zero page size, an undefined sort, a page window the core refuses, and a null request or output are
    /// all caller errors on a provider-less engine, which could not otherwise tell them apart from "no
    /// provider".
    #[test]
    fn comments_validate_their_request_and_output() {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        let token = crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut page = 0_u64;
        let mut request = comments_request();
        request.struct_size = 4;
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, &mut page) },
            ScStatus::InvalidStructSize
        );
        // A zero item and a zero page size are refused rather than defaulted, so a host cannot ask for the
        // comments of nothing or for an unbounded page.
        let mut request = comments_request();
        request.item_id = 0;
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        let mut request = comments_request();
        request.page_size = 0;
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // A comment sort this release does not define is refused rather than substituted: a page returned in
        // an order the host did not ask for would be a different answer, not a degraded one.
        let mut request = comments_request();
        request.sort = 0;
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        let mut request = comments_request();
        request.sort = 99;
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // A page size over the core's own ceiling is the core's refusal rather than a second set of bounds.
        let mut request = comments_request();
        request.page_size = 101;
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, &mut page) },
            ScStatus::InvalidArgument
        );
        // Every defined sort passes validation, so the refusals above are the ordinal and not the request.
        for sort in [
            workshop_comment_sort::OLDEST_FIRST,
            workshop_comment_sort::NEWEST_FIRST,
        ] {
            let mut request = comments_request();
            request.sort = sort;
            assert_eq!(
                unsafe { sc_workshop_comments(token, &request, &mut page) },
                ScStatus::Unsupported
            );
        }
        // Null request and null output are caller errors rather than crashes, and an unknown engine handle is
        // reported rather than dereferenced.
        let request = comments_request();
        assert_eq!(
            unsafe { sc_workshop_comments(token, &request, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_comments(token, std::ptr::null(), &mut page) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_comments(999_999, &request, &mut page) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// A comment page is registered in the same table every other page uses, so the shared count, state, and
    /// release calls read it unchanged while the comment reads report every field and copy the body.
    #[test]
    fn comment_page_reads_every_field_and_copies_the_body() {
        let page = register_comment_page_for_test(
            comment_page(),
            workshop_source::SYNTHETIC,
            Some(2),
            Some(2),
            0,
        );
        let mut count = 0_u32;
        assert_eq!(
            unsafe { sc_workshop_page_size(page, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(count, 2);

        // The index selects the comment, and the two identities report the response's own source because the
        // core wraps no `Field` around them.
        let value = read_comment(page, 0, workshop_comment_field::ID);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::SYNTHETIC);
        assert_eq!(value.value, 77);
        assert_eq!(
            read_comment(page, 0, workshop_comment_field::ITEM).value,
            4242
        );
        assert_eq!(read_comment(page, 1, workshop_comment_field::ID).value, 78);
        assert_eq!(
            read_comment(page, 1, workshop_comment_field::ITEM).value,
            4242
        );

        assert_eq!(
            read_comment(page, 0, workshop_comment_field::AUTHOR).value,
            11
        );
        assert_eq!(
            read_comment(page, 0, workshop_comment_field::CREATED_AT).value,
            1_600_000_000_000
        );
        // An unavailable field stays a reading: the provider answered "unknown" from the community source,
        // which is not the same as "this provider cannot answer".
        let value = read_comment(page, 0, workshop_comment_field::UPDATED_AT);
        assert_eq!(value.state, workshop_field::UNKNOWN);
        assert_eq!(value.source, workshop_source::COMMUNITY);
        assert_eq!(value.detail, 0);
        assert_eq!(value.value, 0);

        // The body reports its byte length and is copied through the same two-pass rule every text field uses.
        let value = read_comment(page, 0, workshop_comment_field::BODY);
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.source, workshop_source::WEB_API);
        assert_eq!(value.length, "a comment body".len() as u64);
        assert_eq!(
            copy_comment_text(page, 0, workshop_comment_field::BODY),
            "a comment body".to_owned()
        );
        assert_eq!(
            read_comment(page, 1, workshop_comment_field::BODY).length,
            "another comment body".len() as u64
        );
        assert_eq!(
            copy_comment_text(page, 1, workshop_comment_field::BODY),
            "another comment body".to_owned()
        );

        // The page's own readings are the same cursor, total, and source a summary page reports.
        let mut state = ScWorkshopSearchPage {
            struct_size: std::mem::size_of::<ScWorkshopSearchPage>() as u32,
            ..ScWorkshopSearchPage::default()
        };
        assert_eq!(
            unsafe { sc_workshop_page_state(page, &mut state) },
            ScStatus::Ok
        );
        assert_eq!(state.source, workshop_source::SYNTHETIC);
        assert_eq!(state.next_offset, 2);
        assert_eq!(state.total, 2);

        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_workshop_page_release(page) },
            ScStatus::InvalidHandle
        );
    }

    /// An ordinal or an item index a comment page cannot answer is a caller error, and a summary page and a
    /// comment page each refuse the other's field readers because their ordinals mean different things.
    #[test]
    fn comment_reads_refuse_an_unknown_ordinal_index_or_page_kind() {
        let page = register_comment_page_for_test(
            comment_page(),
            workshop_source::SYNTHETIC,
            None,
            None,
            0,
        );
        let mut value = ScWorkshopFieldValue {
            struct_size: std::mem::size_of::<ScWorkshopFieldValue>() as u32,
            ..ScWorkshopFieldValue::default()
        };
        // The zero ordinal and one past the comment table are both undefined.
        assert_eq!(
            unsafe { sc_workshop_page_comment_field_read(page, 0, 0, &mut value) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_page_comment_field_read(page, 0, 99, &mut value) },
            ScStatus::InvalidArgument
        );
        // The second comment is the last valid index; the one past it is a caller error.
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_field_read(page, 2, workshop_comment_field::ID, &mut value)
            },
            ScStatus::InvalidArgument
        );
        // An undefined copy ordinal is a caller error too, and a defined scalar one reads as an absent field:
        // the copy reports no bytes, and the field read is what reports the reason.
        let mut length = u64::MAX;
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_text_copy(page, 0, 0, std::ptr::null_mut(), 0, &mut length)
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_text_copy(
                    page,
                    0,
                    99,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_text_copy(
                    page,
                    0,
                    workshop_comment_field::AUTHOR,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(length, 0);
        // A short output struct, a null output, and a handle this process never issued are each reported.
        let mut short = ScWorkshopFieldValue {
            struct_size: 8,
            ..ScWorkshopFieldValue::default()
        };
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_field_read(page, 0, workshop_comment_field::ID, &mut short)
            },
            ScStatus::InvalidStructSize
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_field_read(
                    page,
                    0,
                    workshop_comment_field::ID,
                    std::ptr::null_mut(),
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_field_read(
                    999_999,
                    0,
                    workshop_comment_field::ID,
                    &mut value,
                )
            },
            ScStatus::InvalidHandle
        );
        // Each field reader accepts only the page whose ordinals it speaks.
        let summaries = register_page_for_test(summary_page(), workshop_source::SYNTHETIC);
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_field_read(
                    summaries,
                    0,
                    workshop_comment_field::ID,
                    &mut value,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_page_field_read(page, 0, workshop_item_field::ITEM, &mut value) },
            ScStatus::InvalidArgument
        );
        let mut length = 0_u64;
        assert_eq!(
            unsafe {
                sc_workshop_page_comment_text_copy(
                    summaries,
                    0,
                    workshop_comment_field::BODY,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_workshop_page_text_copy(
                    page,
                    0,
                    workshop_text_field::TITLE,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
        // The shared count and release still work on both kinds of page, because there is one page table.
        assert_eq!(
            unsafe { sc_workshop_page_size(summaries, &mut 0_u32) },
            ScStatus::Ok
        );
        assert_eq!(
            unsafe { sc_workshop_page_size(page, &mut 0_u32) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_workshop_page_release(summaries) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_workshop_page_release(page) }, ScStatus::Ok);
    }

    /// A Workshop provider that resolves one fixed item, so the resolution chain can run offline.
    ///
    /// It answers `details` for whichever item is asked and reports the App the construction chose; every
    /// other operation is reported unsupported, because resolution uses none of them. The fixture keeps the
    /// same shape the core's own tests use, so a provider contract change breaks both.
    struct ResolveWorkshopProvider {
        app_id: Field<AppId>,
    }

    impl sc_content::WorkshopProvider for ResolveWorkshopProvider {
        fn capabilities(&self) -> WorkshopCapabilityReport {
            // The details fixture reports fields from two sources, so both have to be advertised: the client
            // refuses a field whose source the capability report does not name, which is what keeps a provider
            // from attributing a value to a source it never claimed.
            WorkshopCapabilityReport {
                sources: vec![
                    sc_content::SourceCapabilities {
                        source: DataSource::WebApi,
                        capabilities: vec![WorkshopCapabilityDescriptor {
                            capability: WorkshopCapability::Details,
                            available: true,
                            authorization: AuthorizationRequirement::None,
                        }],
                    },
                    sc_content::SourceCapabilities {
                        source: DataSource::Community,
                        // The fixture reports one field as `Unsupported` for `Details` from this source, and
                        // the client refuses a state that contradicts the advertised capability - so this
                        // source is known without claiming the capability that field says it lacks.
                        capabilities: vec![WorkshopCapabilityDescriptor {
                            capability: WorkshopCapability::Subscribe,
                            available: true,
                            authorization: AuthorizationRequirement::None,
                        }],
                    },
                ],
            }
        }

        fn details<'a>(
            &'a self,
            item_id: WorkshopId,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
            let app_id = self.app_id.clone();
            Box::pin(async move {
                let mut resolved = detail();
                resolved.summary.id = item_id;
                resolved.summary.app_id = app_id;
                Ok(Sourced {
                    value: resolved,
                    report: SourceReport {
                        source: DataSource::WebApi,
                        // The fixture's fields name a second source, so the report has to say that source
                        // answered part of the read; a provider that stayed silent about it would be
                        // attributing those fields to a source that did not report them.
                        degraded: vec![sc_content::Degradation {
                            source: DataSource::Community,
                            reason: sc_content::DegradationReason::FieldUnavailable,
                        }],
                    },
                })
            })
        }

        fn search<'a>(
            &'a self,
            _query: sc_content::WorkshopQuery,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<sc_content::WorkshopPage<WorkshopSummary>>>>
        {
            resolve_unsupported()
        }

        /// A scoped details read reports the App it was asked about, so a test can read the App the caller
        /// named back out of the result instead of trusting that the argument was carried.
        fn details_in_app<'a>(
            &'a self,
            item_id: WorkshopId,
            app_id: AppId,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<WorkshopDetail>>> {
            let answer = self.details(item_id);
            Box::pin(async move {
                let mut answer = answer.await?;
                answer.value.summary.app_id = Field::Value {
                    value: app_id,
                    source: DataSource::WebApi,
                };
                Ok(answer)
            })
        }

        fn author_items<'a>(
            &'a self,
            _query: sc_content::AuthorQuery,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<sc_content::WorkshopPage<WorkshopSummary>>>>
        {
            resolve_unsupported()
        }

        fn personal_items<'a>(
            &'a self,
            _authorization: sc_content::Authorization,
            _query: sc_content::PersonalQuery,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<sc_content::WorkshopPage<WorkshopSummary>>>>
        {
            resolve_unsupported()
        }

        fn comments<'a>(
            &'a self,
            _query: sc_content::CommentQuery,
        ) -> BoxFuture<
            'a,
            WorkshopResult<Sourced<sc_content::WorkshopPage<sc_content::WorkshopComment>>>,
        > {
            resolve_unsupported()
        }

        fn post_comment<'a>(
            &'a self,
            _post: sc_content::CommentPost,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<sc_content::CommentId>>> {
            resolve_unsupported()
        }

        fn set_subscribed<'a>(
            &'a self,
            _request: sc_content::InteractionRequest,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<sc_content::InteractionResult>>> {
            resolve_unsupported()
        }

        fn set_favorited<'a>(
            &'a self,
            _request: sc_content::InteractionRequest,
        ) -> BoxFuture<'a, WorkshopResult<Sourced<sc_content::InteractionResult>>> {
            resolve_unsupported()
        }
    }

    fn resolve_unsupported<'a, T>() -> BoxFuture<'a, WorkshopResult<T>> {
        Box::pin(async {
            Err(sc_content::WorkshopError::new(
                sc_content::WorkshopErrorCode::Unsupported,
                "not used by the resolution fixture",
                sc_content::RetryAdvice::Never,
            ))
        })
    }

    /// A session whose only operational read is the Workshop product-info seam.
    ///
    /// The resolution chain needs exactly two things from a session - its state and those two facts - so this
    /// fixture supplies both and refuses everything else loudly. A state other than authenticated answers the
    /// way a real provider does: the read is refused with the state it is in, which is what makes the
    /// unauthenticated stage reachable without a network.
    struct ResolveSessionProvider {
        state: SessionState,
        /// When false the seam reports the read as one this session cannot perform at all, which is the
        /// contract the trait's default keeps for a provider that predates the read.
        supports_product_info: bool,
        facts: WorkshopDepotFacts,
    }

    impl sc_content::SessionProvider for ResolveSessionProvider {
        fn capabilities(&self) -> sc_content::SessionCapabilityReport {
            sc_content::SessionCapabilityReport {
                capabilities: vec![SessionCapabilityDescriptor {
                    capability: SessionCapability::State,
                    available: true,
                }],
            }
        }

        fn state(&self) -> SessionState {
            self.state
        }

        fn events(&self) -> sc_content::EventReceiver<sc_content::SessionEvent> {
            panic!("the workshop facts seam is the only operation this fixture serves")
        }

        fn login<'a>(
            &'a self,
            _request: sc_content::LoginRequest,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("the workshop facts seam is the only operation this fixture serves")
        }

        fn respond_to_challenge<'a>(
            &'a self,
            _response: sc_content::ChallengeResponse,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("the workshop facts seam is the only operation this fixture serves")
        }

        fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
            panic!("the workshop facts seam is the only operation this fixture serves")
        }

        fn workshop_depot_facts<'a>(
            &'a self,
            _app_id: u32,
            _branch: &'a str,
        ) -> BoxFuture<'a, Result<WorkshopDepotFacts, SessionError>> {
            let (state, supports, facts) = (self.state, self.supports_product_info, self.facts);
            Box::pin(async move {
                if !supports {
                    return Err(SessionError::UnsupportedSchema {
                        capability: sc_content::ServiceCapability(
                            "workshop_depot_facts".to_owned(),
                        ),
                    });
                }
                if state != SessionState::Authenticated {
                    return Err(SessionError::NotConnected { state });
                }
                Ok(facts)
            })
        }
    }

    /// Registers an engine whose Workshop details answer `app_id` and whose session reports `facts`.
    fn engine_for_resolve(
        app_id: Field<AppId>,
        session: std::sync::Arc<dyn sc_content::SessionProvider>,
    ) -> u64 {
        let engine = sc_content::ContentEngine::new(
            sc_content::ContentEngineOptions::default()
                .with_session_provider(session)
                .with_workshop_provider(std::sync::Arc::new(ResolveWorkshopProvider { app_id })),
        )
        .expect("engine");
        crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered")
    }

    /// Registers an engine that has no Workshop provider at all, so the first stage of the chain is missing.
    fn engine_without_workshop_provider() -> u64 {
        let engine = sc_content::ContentEngine::new(
            sc_content::ContentEngineOptions::default().with_session_provider(std::sync::Arc::new(
                ResolveSessionProvider {
                    state: SessionState::Authenticated,
                    supports_product_info: true,
                    facts: WorkshopDepotFacts {
                        depot_id: Some(DepotId::new(431_961)),
                        manifest_id: Some(ManifestId::new(7)),
                    },
                },
            )),
        )
        .expect("engine");
        crate::register_engine_for_test(
            engine,
            std::sync::Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered")
    }

    fn resolve_request(item_id: u64) -> ScWorkshopResolveRequest {
        ScWorkshopResolveRequest {
            struct_size: std::mem::size_of::<ScWorkshopResolveRequest>() as u32,
            app_id: 0,
            item_id,
            content_manifest_id: 0,
        }
    }

    fn resolve_response() -> ScWorkshopResolveResponse {
        ScWorkshopResolveResponse {
            struct_size: std::mem::size_of::<ScWorkshopResolveResponse>() as u32,
            ..ScWorkshopResolveResponse::default()
        }
    }

    /// The full identity: each row carries its state, its source, and its value, and the stage says the chain
    /// completed rather than stopping.
    #[test]
    fn a_resolved_identity_reports_every_row_as_present() {
        let engine = engine_for_resolve(
            Field::Value {
                value: AppId::new(431_960),
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Authenticated,
                supports_product_info: true,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(3_687_007_859_740_550_172)),
                },
            }),
        );
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(1_513_497_429), &mut response) },
            ScStatus::Ok
        );
        assert_eq!(response.item_id, 1_513_497_429);
        assert_eq!(response.app_id, 431_960);
        assert_eq!(response.depot_id, 431_961);
        assert_eq!(response.manifest_id, 3_687_007_859_740_550_172);
        assert_eq!(response.stage, workshop_resolve_stage::RESOLVED);
        assert_eq!(response.source, workshop_source::WEB_API);
        for row in [response.app, response.depot, response.manifest] {
            assert_eq!(row.state, workshop_field::VALUE);
            assert_eq!(row.detail, 0);
        }
        assert_eq!(response.app.source, workshop_source::WEB_API);
        assert_eq!(response.depot.source, workshop_source::WEB_API);
        assert_eq!(response.manifest.source, workshop_source::WEB_API);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    /// A request that names an App asks the scoped details question, and the App it named is what the chain
    /// works with; leaving the field zero keeps the unscoped question.
    ///
    /// The fixture's scoped read reports the App it was asked about, so the response's own `app_id` is the
    /// reading: it moves from the fixture's App to the requested one, which could only happen if the App
    /// travelled through the request into the details read.
    #[test]
    fn a_resolve_request_names_the_app_it_was_given() {
        let engine = engine_for_resolve(
            Field::Value {
                value: AppId::new(7),
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Authenticated,
                supports_product_info: true,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(3_687_007_859_740_550_172)),
                },
            }),
        );
        let mut unscoped = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(1_513_497_429), &mut unscoped) },
            ScStatus::Ok
        );
        assert_eq!(unscoped.app_id, 7);
        assert_eq!(unscoped.depot_id, 431_961);

        let mut scoped = resolve_response();
        let request = ScWorkshopResolveRequest {
            app_id: 431_960,
            ..resolve_request(1_513_497_429)
        };
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &request, &mut scoped) },
            ScStatus::Ok
        );
        assert_eq!(scoped.app_id, 431_960);
        assert_eq!(scoped.depot_id, 431_961);
        assert_eq!(scoped.stage, workshop_resolve_stage::RESOLVED);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn a_complete_identity_hint_bypasses_workshop_details() {
        let engine = engine_without_workshop_provider();
        let request = ScWorkshopResolveRequest {
            app_id: 431_960,
            content_manifest_id: 18_000_000_000_000_000_001,
            ..resolve_request(42)
        };
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &request, &mut response) },
            ScStatus::Ok
        );
        assert_eq!(response.app_id, 431_960);
        assert_eq!(response.depot_id, 431_961);
        assert_eq!(response.manifest_id, 18_000_000_000_000_000_001);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    /// An engine with no Workshop provider cannot read the item at all, so the first stage is the reading and
    /// the response still names the item that was asked about.
    #[test]
    fn resolve_refuses_an_engine_without_a_provider() {
        let engine = engine_without_workshop_provider();
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(42), &mut response) },
            ScStatus::Unsupported
        );
        assert_eq!(response.item_id, 42);
        assert_eq!(response.stage, workshop_resolve_stage::WORKSHOP_DETAILS);
        assert_eq!(response.app.state, workshop_field::UNKNOWN);
        assert_eq!(response.depot.state, workshop_field::UNKNOWN);
        assert_eq!(response.manifest.state, workshop_field::UNKNOWN);
        assert_eq!(response.app_id, 0);
        assert_eq!(response.depot_id, 0);
        assert_eq!(response.manifest_id, 0);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    /// A short request or output, a null pointer, and a zero item are caller errors before any provider is
    /// consulted, so a malformed request cannot become a provider answer.
    #[test]
    fn resolve_validates_its_request_and_output() {
        let engine = engine_without_workshop_provider();
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, std::ptr::null(), &mut response) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(1), std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );

        let mut short = resolve_request(1);
        short.struct_size = 4;
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &short, &mut response) },
            ScStatus::InvalidStructSize
        );

        let mut short_out = resolve_response();
        short_out.struct_size = 8;
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(1), &mut short_out) },
            ScStatus::InvalidStructSize
        );

        let mut zero = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(0), &mut zero) },
            ScStatus::InvalidArgument
        );
        // A caller error leaves the caller's own bytes alone rather than writing a zero identity into them.
        assert_eq!(zero, resolve_response());

        let incomplete_hint = ScWorkshopResolveRequest {
            content_manifest_id: 9,
            ..resolve_request(1)
        };
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &incomplete_hint, &mut response) },
            ScStatus::InvalidArgument
        );

        // The original 16-byte prefix remains accepted and ignores bytes in the appended tail.
        let old_prefix = ScWorkshopResolveRequest {
            struct_size: 16,
            content_manifest_id: 9,
            ..resolve_request(1)
        };
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &old_prefix, &mut response) },
            ScStatus::Unsupported
        );

        // An unknown engine handle is reported, not dereferenced.
        assert_eq!(
            unsafe { sc_workshop_resolve(999_999, &resolve_request(1), &mut response) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    /// Every failure the core can produce offline is a distinct reading: the stage names which fact was
    /// missing, the row that fact belongs to says the same thing, and no failure ever returns a zero identity
    /// as if it were one.
    #[test]
    fn each_offline_failure_has_its_own_stage_and_row_state() {
        // An unauthenticated session: the seam answers with the state it is in, which is a denied read.
        let engine = engine_for_resolve(
            Field::Value {
                value: AppId::new(431_960),
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Disconnected,
                supports_product_info: true,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(7)),
                },
            }),
        );
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(9), &mut response) },
            ScStatus::Unsupported
        );
        assert_eq!(response.stage, workshop_resolve_stage::NOT_AUTHENTICATED);
        assert_eq!(response.app.state, workshop_field::VALUE);
        assert_eq!(response.depot.state, workshop_field::DENIED);
        assert_eq!(response.depot.detail, workshop_authorization::SIGNED_IN);
        assert_eq!(response.manifest.state, workshop_field::DENIED);
        assert_eq!(response.depot_id, 0);
        assert_eq!(response.manifest_id, 0);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A provider that cannot read product info at all: unsupported, not denied.
        let engine = engine_for_resolve(
            Field::Value {
                value: AppId::new(431_960),
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Authenticated,
                supports_product_info: false,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(7)),
                },
            }),
        );
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(9), &mut response) },
            ScStatus::Unsupported
        );
        assert_eq!(response.stage, workshop_resolve_stage::PRODUCT_INFO);
        assert_eq!(response.depot.state, workshop_field::UNSUPPORTED);
        assert_eq!(response.manifest.state, workshop_field::UNSUPPORTED);
        // A capability a host can switch on has no ordinal in this release's vocabulary, so `detail` is zero
        // here and the response's own stage is what names why the read could not happen.
        assert_eq!(response.depot.detail, 0);
        assert_eq!(response.manifest.detail, 0);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // Details that name no App stop at the first stage, so no row is present.
        let engine = engine_for_resolve(
            Field::Unknown {
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Authenticated,
                supports_product_info: true,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(7)),
                },
            }),
        );
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(9), &mut response) },
            ScStatus::Unsupported
        );
        assert_eq!(response.stage, workshop_resolve_stage::WORKSHOP_DETAILS);
        assert_eq!(response.app.state, workshop_field::UNKNOWN);
        assert_eq!(
            response.app.detail,
            workshop_resolve_stage::WORKSHOP_DETAILS
        );
        assert_eq!(response.app_id, 0);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A document that omits the depot.
        let engine = engine_for_resolve(
            Field::Value {
                value: AppId::new(431_960),
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Authenticated,
                supports_product_info: true,
                facts: WorkshopDepotFacts::default(),
            }),
        );
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(9), &mut response) },
            ScStatus::Unsupported
        );
        assert_eq!(response.stage, workshop_resolve_stage::WORKSHOP_DEPOT);
        // The App was established by the details read, so its row says so. The response's own `app_id` stays
        // zero because the core's typed failure carries the stage and not the partial identity, and this ABI
        // will not present a value the library did not hand it; the row state is what tells a host the App was
        // the part that did resolve.
        assert_eq!(response.app.state, workshop_field::VALUE);
        assert_eq!(response.app_id, 0);
        assert_eq!(response.depot.state, workshop_field::UNKNOWN);
        assert_eq!(
            response.depot.detail,
            workshop_resolve_stage::WORKSHOP_DEPOT
        );
        // The manifest was never reached, so it names the stage that stopped the chain rather than the depot.
        assert_eq!(response.manifest.state, workshop_field::UNKNOWN);
        assert_eq!(response.depot_id, 0);
        assert_eq!(response.manifest_id, 0);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A document that names the depot but omits the manifest: the same shape one stage later.
        let engine = engine_for_resolve(
            Field::Value {
                value: AppId::new(431_960),
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Authenticated,
                supports_product_info: true,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: None,
                },
            }),
        );
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(9), &mut response) },
            ScStatus::Unsupported
        );
        assert_eq!(response.stage, workshop_resolve_stage::MANIFEST_IDENTITY);
        assert_eq!(response.app.state, workshop_field::VALUE);
        assert_eq!(response.depot.state, workshop_field::VALUE);
        // Both established rows report their state, and neither carries a value in the response's own identity
        // fields: the call did not complete, so the identity a host could act on is exactly zero.
        assert_eq!(response.depot_id, 0);
        assert_eq!(response.manifest.state, workshop_field::UNKNOWN);
        assert_eq!(
            response.manifest.detail,
            workshop_resolve_stage::MANIFEST_IDENTITY
        );
        assert_eq!(response.manifest_id, 0);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A closed engine refuses before it reads anything, with its own stage and status.
        let engine = engine_for_resolve(
            Field::Value {
                value: AppId::new(431_960),
                source: DataSource::WebApi,
            },
            std::sync::Arc::new(ResolveSessionProvider {
                state: SessionState::Authenticated,
                supports_product_info: true,
                facts: WorkshopDepotFacts {
                    depot_id: Some(DepotId::new(431_961)),
                    manifest_id: Some(ManifestId::new(7)),
                },
            }),
        );
        assert_eq!(unsafe { crate::sc_engine_close(engine) }, ScStatus::Ok);
        let mut response = resolve_response();
        assert_eq!(
            unsafe { sc_workshop_resolve(engine, &resolve_request(9), &mut response) },
            ScStatus::Closed
        );
        assert_eq!(response.stage, workshop_resolve_stage::CLOSED);
        assert_eq!(response.app.state, workshop_field::UNKNOWN);
        assert_eq!(response.depot.state, workshop_field::UNKNOWN);
        assert_eq!(response.manifest.state, workshop_field::UNKNOWN);
        assert_eq!(response.item_id, 9, "the refusal still names the item");
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }
}
