//! The Workshop family's negotiation surface and first read operation (ADR 0029).
//!
//! The Workshop scope note fixes what the product actually calls, and the Rust half of every one of those
//! operations already exists in `sc-workshop`. The host-facing ABI grows one operation at a time, so this
//! release lands the call a host needs *first* - what the installed provider can serve and what this ABI can
//! actually call today - and then `details`, the one read that fixes the shape every later read follows. A
//! host gates on the intersection instead of discovering a gap when a screen opens.
//!
//! `details` resolves one item into a process-local result handle. The host then reads one field at a time
//! through `sc_workshop_field_read`, which is what lets a field be added later as one ordinal plus one match
//! arm rather than as growth in every caller's struct, and copies a text field through the frame's existing
//! two-pass convention. A field the provider cannot answer is a reading, not a missing value, so the ABI
//! keeps the core's four `Field<T>` states instead of flattening them.

use sc_content::{Field, SourceReport, WorkshopCapability, WorkshopDetail};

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
}

/// Every operation ordinal this ABI release defines.
const KNOWN: u64 = workshop_capability::DETAILS
    | workshop_capability::SEARCH
    | workshop_capability::AUTHOR_ITEMS
    | workshop_capability::PERSONAL_ITEMS
    | workshop_capability::COMMENTS
    | workshop_capability::SET_SUBSCRIBED
    | workshop_capability::SET_FAVORITED;

/// Operations this ABI release can actually call.
///
/// This is deliberately separate from what the provider supports: the family bit stays unset and a host sees
/// `abi = 0` until an operation call exists, rather than a capability that promises a call nobody can make.
/// `details` joins the two mutations here in the same release that lands its call, so the mask never
/// advertises an operation the library cannot serve.
const ABI_OPERATIONS: u64 = workshop_capability::DETAILS
    | workshop_capability::SET_SUBSCRIBED
    | workshop_capability::SET_FAVORITED;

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
}

/// Every field ordinal this release defines, for the module's own contiguity test.
#[cfg(test)]
const ITEM_FIELD_ORDINALS: [u32; 16] = [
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
        assert_eq!(workshop_capability::SET_FAVORITED, 1 << 6);
        // A default field is the "nothing reported yet" value a caller sees before a call writes it.
        assert_eq!(ScWorkshopField::default().state, 0);
    }

    /// The `details` field ordinals are published before the first read uses them, so they are data rather
    /// than a later decision: sixteen rows, one-based and contiguous.
    #[test]
    fn the_item_field_ordinals_are_the_adr_table_in_order() {
        for (index, field) in ITEM_FIELD_ORDINALS.iter().enumerate() {
            assert_eq!(*field, u32::try_from(index + 1).unwrap());
        }
        // The copy ordinals are a second, independent numbering the ADR fixes alongside this one: the item
        // table's text entries are ordinals 4, 11, and 6, while the copy ordinal is 1, 2, or 3.
        assert_eq!(workshop_item_field::TITLE, 4);
        assert_eq!(workshop_text_field::TITLE, 1);
        assert_eq!(workshop_item_field::DESCRIPTION, 11);
        assert_eq!(workshop_text_field::DESCRIPTION, 2);
        assert_eq!(workshop_item_field::PREVIEW_URL, 6);
        assert_eq!(workshop_text_field::PREVIEW_URL, 3);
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

/// Resolves one Workshop item into a result handle (ADR 0029).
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
#[no_mangle]
pub unsafe extern "C" fn sc_workshop_details(
    engine: u64,
    item_id: u64,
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
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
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
            let answer = client.details(sc_content::WorkshopId::new(item_id)).await;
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
    /// [`sc_workshop_text_copy`].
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

/// The whole of the `details` field table: one ordinal in, one versioned reading out.
///
/// Every arm goes through [`FieldReading`], so the four presence states, the source that reported them, and
/// the state's detail are mapped in exactly one place and a new field is one ordinal plus one arm.
fn field_of(
    detail: &WorkshopDetail,
    response_source: u32,
    field_ordinal: u32,
) -> Result<ScWorkshopFieldValue, ScStatus> {
    let summary = &detail.summary;
    let mut reading = FieldReading(ScWorkshopFieldValue::default());
    match field_ordinal {
        workshop_item_field::ITEM => {
            // The item's identity is the one field the core does not wrap in a `Field`, because the
            // resolution already matched it; it is present whenever the handle exists, and its source is the
            // source that answered the resolution.
            reading.0.state = workshop_field::VALUE;
            reading.0.source = response_source;
            reading.0.value = summary.id.get();
        }
        workshop_item_field::APP => {
            reading.set(&summary.app_id, response_source, |app| Some(app.get()));
        }
        workshop_item_field::CONTENT_TYPE => {
            reading.set(&summary.content_type, response_source, |kind| {
                Some(content_type_ordinal(*kind))
            });
        }
        workshop_item_field::TITLE => reading.set_text(&summary.title, response_source),
        workshop_item_field::AUTHOR => {
            reading.set(&summary.author_id, response_source, |id| Some(id.get()));
        }
        workshop_item_field::PREVIEW_URL => reading.set_text(&summary.preview_url, response_source),
        workshop_item_field::TAG_COUNT => {
            reading.set(&summary.tags, response_source, |tags| {
                Some(tags.len() as u64)
            });
        }
        workshop_item_field::SUBSCRIPTIONS => {
            reading.set(&summary.subscriptions, response_source, |count| {
                Some(*count)
            });
        }
        workshop_item_field::FAVOURITES => {
            reading.set(&summary.favorites, response_source, |count| Some(*count));
        }
        workshop_item_field::UPDATED_AT => {
            reading.set(&summary.updated_at_unix_ms, response_source, |stamp| {
                Some(*stamp)
            });
        }
        workshop_item_field::DESCRIPTION => reading.set_text(&detail.description, response_source),
        workshop_item_field::CREATED_AT => {
            reading.set(&detail.created_at_unix_ms, response_source, |stamp| {
                Some(*stamp)
            });
        }
        workshop_item_field::FILE_SIZE => {
            reading.set(&detail.file_size, response_source, |size| Some(*size));
        }
        workshop_item_field::VISIBILITY => {
            // The core's filter vocabulary covers one case the ABI's does not (any visibility), so a value
            // that has no ordinal is reported as unknown rather than as an invented number.
            reading.set(&detail.visibility, response_source, |visibility| {
                visibility_ordinal(*visibility)
            });
        }
        workshop_item_field::SUBSCRIBED => {
            reading.set(&detail.interaction.subscribed, response_source, |value| {
                Some(u64::from(*value))
            });
        }
        workshop_item_field::FAVOURITED => {
            reading.set(&detail.interaction.favorited, response_source, |value| {
                Some(u64::from(*value))
            });
        }
        _ => {
            set_error("workshop field ordinal is not defined by this release");
            return Err(ScStatus::InvalidArgument);
        }
    }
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
        let bytes = text.map_or(&[][..], str::as_bytes);
        let count = bytes.len().min(capacity);
        if count != 0 {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, count) };
        }
        unsafe { *out_length = bytes.len() as u64 };
        // The status mirrors `sc_last_error_message`: a field that is not present has nothing to copy and
        // succeeds with a zero length, while a present field whose bytes did not fit - including the
        // zero-capacity measure pass - reports the length and answers `INVALID_ARGUMENT` so a caller knows
        // to pass a buffer of the reported size.
        let complete = text.is_none() || count == bytes.len();
        if complete {
            ScStatus::Ok
        } else {
            ScStatus::InvalidArgument
        }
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

/// One text field of a resolved item, in the copy ordinals' numbering.
fn field_text_for(detail: &WorkshopDetail, field_ordinal: u32) -> Option<&str> {
    match field_ordinal {
        workshop_text_field::TITLE => match &detail.summary.title {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        workshop_text_field::DESCRIPTION => match &detail.description {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        workshop_text_field::PREVIEW_URL => match &detail.summary.preview_url {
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
    use sc_content::WorkshopContentType;
    u64::from(match kind {
        WorkshopContentType::Item => workshop_content_type::ITEM,
        WorkshopContentType::Collection => workshop_content_type::COLLECTION,
        WorkshopContentType::Artwork => workshop_content_type::ARTWORK,
        WorkshopContentType::Video => workshop_content_type::VIDEO,
        WorkshopContentType::Screenshot => workshop_content_type::SCREENSHOT,
        WorkshopContentType::Guide => workshop_content_type::GUIDE,
        WorkshopContentType::IntegratedGuide => workshop_content_type::INTEGRATED_GUIDE,
        WorkshopContentType::ControllerBinding => workshop_content_type::CONTROLLER_BINDING,
        WorkshopContentType::GameManagedItem => workshop_content_type::GAME_MANAGED_ITEM,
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
fn field_state<T>(field: &Field<T>, fallback: u32) -> (u32, u32, u32) {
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
        AccountId, AppId, AuthorizationRequirement, VisibilityFilter, WorkshopContentType,
        WorkshopInteraction, WorkshopSummary,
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
                updated_at_unix_ms: Field::Value {
                    value: 1_700_000_000_000,
                    source: sc_content::DataSource::WebApi,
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
}
