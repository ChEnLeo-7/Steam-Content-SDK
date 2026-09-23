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
const ABI_OPERATIONS: u64 = 0;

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
