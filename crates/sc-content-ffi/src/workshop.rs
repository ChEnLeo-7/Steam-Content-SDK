//! The Workshop family's negotiation surface (ADR 0029).
//!
//! The Workshop scope note fixes what the product actually calls, and the Rust half of every one of those
//! operations already exists in `sc-workshop`. The host-facing ABI grows one operation at a time, so this
//! release lands the call a host needs *first*: what the installed provider can serve, and what this ABI can
//! actually call today. A host gates on the intersection instead of discovering a gap when a screen opens.

use sc_content::WorkshopCapability;

use crate::{catch_abi, engines, invalid_handle, lock, set_error, ScStatus};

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
const ABI_OPERATIONS: u64 =
    workshop_capability::SET_SUBSCRIBED | workshop_capability::SET_FAVORITED;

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
fn source_ordinal_of_report(report: &sc_content::SourceReport) -> u32 {
    match report.source {
        sc_content::DataSource::WebApi => workshop_source::WEB_API,
        sc_content::DataSource::Community => workshop_source::COMMUNITY,
        sc_content::DataSource::UnifiedMessages => workshop_source::UNIFIED_MESSAGES,
        sc_content::DataSource::Synthetic => workshop_source::SYNTHETIC,
    }
}
