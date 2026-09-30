//! The player family's host-facing surface (ADR 0032).
//!
//! The product makes exactly two readings that are not Workshop facts: an account's public profile name and
//! avatar hash (`Player.GetPlayerLinkDetails#1`) and the signed-in account's playtime for one App
//! (`Player.GetOwnedGames#1`). Both ride the same authenticated unified-message path the Workshop family
//! uses, and both are reached here through the core player seam rather than a second protocol path.
//!
//! Profiles are resolved once into a process-local handle and then read one field at a time, exactly as a
//! resolved Workshop item is: [`sc_player_profile_field_read`] answers with one field's presence state and
//! [`sc_player_profile_text_copy`] copies a text field through the frame's two-pass convention. The handle is
//! a child of the engine that produced it and is retired with that engine.
//!
//! Playtime answers with one caller-owned row whose `present` flag is separate from its counters, because
//! "this account has no record for this App" is a different answer from "the account played it for zero
//! minutes", and this ABI's status set has no not-found value. The avatar crosses this surface as the hash
//! the service reported and never as a URL.

use sc_content::{DataSource, Field};

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::workshop::{copy_text, field_state, workshop_field};
use crate::{catch_abi, engines, invalid_handle, lock, next_handle, set_error, ScStatus};

/// The profile field ordinals, one-based and append-only.
///
/// These numbers cross the ABI, so they are published before the first read uses them: a host that stored an
/// ordinal from an earlier release keeps its meaning, and a later field takes the next number.
pub mod player_profile_field {
    /// The account the profile belongs to. A scalar identity, carried in `value`.
    pub const ACCOUNT_ID: u32 = 1;
    /// The account's public display name. A text field, copied with `player_profile_field::PERSONA_NAME`.
    pub const PERSONA_NAME: u32 = 2;
    /// The avatar's content hash as lowercase hexadecimal text. A text field, copied with
    /// `player_profile_field::AVATAR_HASH`. Never a URL.
    pub const AVATAR_HASH: u32 = 3;
}

/// Every profile field ordinal this release defines, for the module's own contiguity test.
#[cfg(test)]
const PROFILE_FIELD_ORDINALS: [u32; 3] = [
    player_profile_field::ACCOUNT_ID,
    player_profile_field::PERSONA_NAME,
    player_profile_field::AVATAR_HASH,
];

/// One profile field: its presence state, its reporting source, and the state's detail.
///
/// The four presence states are the frame's own vocabulary, so `state` is the same number
/// [`crate::workshop::workshop_field`] publishes and the C header spells as `SC_PLAYER_FIELD_*`; there is no
/// second numbering to translate. `value` carries the scalar account identity, and `length` carries a text
/// field's byte length, which is copied with [`sc_player_profile_text_copy`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScPlayerFieldValue {
    pub struct_size: u32,
    pub reserved: u32,
    pub state: u32,
    pub source: u32,
    pub detail: u32,
    pub reserved2: u32,
    pub value: u64,
    pub length: u64,
}

/// One App's playtime for the signed-in account.
///
/// `present` is the answer to "does this account have a record for this App at all": a call that completes
/// with no row reports `present == 0` and zero counters, while a row the service returned reports
/// `present == 1` even when the counters are zero, which is the "played zero minutes" reading. `app_id` is
/// always the App the caller asked about, so a refusal a host logs can name it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScPlayerPlaytimeRow {
    pub struct_size: u32,
    pub reserved: u32,
    /// The App this row describes; the request's own value.
    pub app_id: u32,
    /// Non-zero when the account has a record for this App at all.
    pub present: u32,
    /// Total minutes played. Zero when the record states none, or when no record was returned.
    pub playtime_forever_minutes: u32,
    /// Minutes played in the last two weeks. Zero when the record states none.
    pub playtime_2weeks_minutes: u32,
    /// When the account last played, in Unix seconds. Zero when the record states none.
    pub last_played_unix_seconds: u32,
    pub reserved1: u32,
}

/// One engine's resolved profiles, held until the host retires the handle.
///
/// `owner` is the engine the profiles were resolved from, so releasing an engine also retires the handles it
/// produced, the way every other child handle on this frame dies with its owner.
struct PlayerProfilesEntry {
    profiles: Vec<sc_content::PlayerProfile>,
    owner: u64,
}

/// The process-local handle table for resolved profiles.
type ProfilesRegistry = Mutex<HashMap<u64, PlayerProfilesEntry>>;

static PLAYER_PROFILES: OnceLock<ProfilesRegistry> = OnceLock::new();

fn player_profiles() -> &'static ProfilesRegistry {
    PLAYER_PROFILES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Retires every resolved profile set an engine produced. Called when the engine is released.
pub(crate) fn release_engine_profiles(owner: u64) {
    if let Ok(mut registry) = lock(player_profiles(), "player profiles") {
        registry.retain(|_, entry| entry.owner != owner);
    }
}

/// The state, source, and detail one profile field reports.
///
/// The two text fields keep the core's `Field<String>` states, so an absent persona is `UNKNOWN` and the
/// account identity is always `VALUE`: the resolution already matched it, and the core wraps no `Field`
/// around it.
fn profile_field_state(
    profile: &sc_content::PlayerProfile,
    field_ordinal: u32,
) -> Option<(u32, u32, u32, u64, u64)> {
    match field_ordinal {
        player_profile_field::ACCOUNT_ID => Some((
            workshop_field::VALUE,
            workshop_source_of(DataSource::UnifiedMessages),
            0,
            profile.account_id,
            0,
        )),
        player_profile_field::PERSONA_NAME => {
            let (state, source, detail) = field_state(&profile.persona_name, 0);
            let length = match &profile.persona_name {
                Field::Value { value, .. } => value.len() as u64,
                _ => 0,
            };
            Some((state, source, detail, 0, length))
        }
        player_profile_field::AVATAR_HASH => {
            let (state, source, detail) = field_state(&profile.avatar_hash, 0);
            let length = match &profile.avatar_hash {
                Field::Value { value, .. } => value.len() as u64,
                _ => 0,
            };
            Some((state, source, detail, 0, length))
        }
        _ => None,
    }
}

/// The text one profile field copies, in the copy ordinals' numbering.
///
/// Only the two text ordinals have bytes; the identity ordinal is scalar and is refused before this is
/// reached.
fn profile_text_for(profile: &sc_content::PlayerProfile, field_ordinal: u32) -> Option<&str> {
    match field_ordinal {
        player_profile_field::PERSONA_NAME => match &profile.persona_name {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        player_profile_field::AVATAR_HASH => match &profile.avatar_hash {
            Field::Value { value, .. } => Some(value.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// Maps a core data source onto the ordinal space the frame publishes.
///
/// The player family's reads are unified-message reads, so this is the one source they report; the mapping
/// still goes through the shared vocabulary rather than a literal so the two never drift.
fn workshop_source_of(source: DataSource) -> u32 {
    match source {
        DataSource::WebApi => crate::workshop::workshop_source::WEB_API,
        DataSource::Community => crate::workshop::workshop_source::COMMUNITY,
        DataSource::UnifiedMessages => crate::workshop::workshop_source::UNIFIED_MESSAGES,
        DataSource::Synthetic => crate::workshop::workshop_source::SYNTHETIC,
    }
}

/// Reports whether one field ordinal is defined by this release.
fn profile_field_is_defined(field_ordinal: u32) -> bool {
    matches!(
        field_ordinal,
        player_profile_field::ACCOUNT_ID
            | player_profile_field::PERSONA_NAME
            | player_profile_field::AVATAR_HASH
    )
}

/// Resolves a bounded set of account ids into a process-local profile handle (ADR 0032).
///
/// The accounts are read once, on the library runtime, through the core player plane, and the profiles are
/// held until [`sc_player_profiles_release`] retires them. Reports `SC_STATUS_UNSUPPORTED` when the engine
/// has no player plane, so a host that found the player capability bit clear gets the same answer from the
/// call rather than an empty profile set it could mistake for "no persona".
///
/// # Safety
/// `account_ids` must point to `account_count` readable `u64`s when `account_count` is non-zero, and
/// `out_handle` must point to writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_player_profiles_open(
    engine: u64,
    account_ids: *const u64,
    account_count: usize,
    out_handle: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_handle.is_null() {
            set_error("player profiles output is null");
            return ScStatus::InvalidArgument;
        }
        if account_count == 0 || account_count > sc_content::MAX_PLAYER_ACCOUNT_IDS {
            set_error("a player profile read needs between one and the maximum number of accounts");
            return ScStatus::InvalidArgument;
        }
        if account_ids.is_null() {
            set_error("player profiles input is null");
            return ScStatus::InvalidArgument;
        }
        let accounts: Vec<u64> =
            unsafe { std::slice::from_raw_parts(account_ids, account_count) }.to_vec();
        if accounts.contains(&0) {
            set_error("a player profile read needs non-zero accounts");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        if engine_entry
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return ScStatus::Closed;
        }
        let client = engine_entry.engine.player();
        if !client.is_available() {
            set_error("this engine has no player plane");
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
        // exactly like the Workshop reads.
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let answer = client.profiles(&accounts).await;
            let _ = sender.send(answer);
        });
        let answer = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the player read did not answer");
                return ScStatus::Internal;
            }
        };
        let profiles = match answer {
            Ok(value) => value,
            Err(error) => {
                set_error(error.to_string());
                return ScStatus::Internal;
            }
        };
        let _gate = match engine_entry.gate.lock() {
            Ok(gate) => gate,
            Err(_) => {
                set_error("engine lifecycle gate is poisoned");
                return ScStatus::Internal;
            }
        };
        if engine_entry
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return ScStatus::Closed;
        }
        match lock(player_profiles(), "player profiles") {
            Ok(mut registry) => registry.insert(
                token,
                PlayerProfilesEntry {
                    profiles,
                    owner: engine,
                },
            ),
            Err(status) => return status,
        };
        unsafe { *out_handle = token };
        ScStatus::Ok
    })
}

/// Reports how many profiles a resolved handle holds.
///
/// # Safety
/// `out_count` must point to writable storage for one `u32`.
#[no_mangle]
pub unsafe extern "C" fn sc_player_profiles_count(handle: u64, out_count: *mut u32) -> ScStatus {
    catch_abi(|| {
        if out_count.is_null() {
            set_error("player profile count output is null");
            return ScStatus::InvalidArgument;
        }
        let guard = match lock(player_profiles(), "player profiles") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&handle) else {
            return invalid_handle("player profiles");
        };
        let count = match u32::try_from(entry.profiles.len()) {
            Ok(count) => count,
            Err(_) => {
                set_error("player profile count cannot be represented");
                return ScStatus::Internal;
            }
        };
        unsafe { *out_count = count };
        ScStatus::Ok
    })
}

/// Reads one field of one resolved profile into a versioned value.
///
/// `state` is one of the frame's four presence ordinals, so "the service did not state a persona" is a
/// reading rather than an empty string. The identity ordinal reports the account in `value`; the two text
/// ordinals report their byte length in `length` and are copied with [`sc_player_profile_text_copy`]. An
/// index outside the handle's count, and an ordinal this release does not define, are caller errors.
///
/// # Safety
/// `out` must point to a writable `sc_player_field_value` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_player_profile_field_read(
    handle: u64,
    index: u32,
    ordinal: u32,
    out: *mut ScPlayerFieldValue,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("player profile field output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let full = std::mem::size_of::<ScPlayerFieldValue>() as u32;
        if declared < full {
            set_error("player profile field struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        if !profile_field_is_defined(ordinal) {
            set_error("player profile field ordinal is not defined by this release");
            return ScStatus::InvalidArgument;
        }
        // The guard is held for the whole mapping so a release cannot free the profiles mid-read; the
        // profiles are already resolved, so nothing that blocks or calls back into the host runs while it
        // is held.
        let reading = match lock(player_profiles(), "player profiles") {
            Ok(registry) => match registry.get(&handle) {
                Some(entry) => match entry.profiles.get(index as usize) {
                    Some(profile) => profile_field_state(profile, ordinal),
                    None => {
                        set_error("player profile index is outside the resolved set");
                        return ScStatus::InvalidArgument;
                    }
                },
                None => return invalid_handle("player profiles"),
            },
            Err(status) => return status,
        };
        let Some((state, source, detail, value, length)) = reading else {
            set_error("player profile field ordinal is not defined by this release");
            return ScStatus::InvalidArgument;
        };
        unsafe {
            std::ptr::write(
                out,
                ScPlayerFieldValue {
                    struct_size: declared,
                    reserved: 0,
                    state,
                    source,
                    detail,
                    reserved2: 0,
                    value,
                    length,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Copies one text field of one resolved profile into caller-owned memory.
///
/// This is the frame's existing two-pass rule: capacity zero with a null buffer writes the byte length and
/// answers `SC_STATUS_INVALID_ARGUMENT`, which is how a host measures before it allocates; a buffer below
/// that length copies what fits, reports the full length, and answers the same status rather than
/// truncating silently; a buffer of at least that length copies the bytes and succeeds. The identity
/// ordinal is scalar and is refused, and an ordinal this release does not define is refused with it. A text
/// field the service did not state copies nothing and reports a zero length; its state is what
/// [`sc_player_profile_field_read`] answers.
///
/// # Safety
/// `out` must be writable for `capacity` bytes when non-null and `out_length` must point to writable storage
/// for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_player_profile_text_copy(
    handle: u64,
    index: u32,
    ordinal: u32,
    out: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("player profile text length output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && out.is_null() {
            set_error("player profile text buffer is null");
            return ScStatus::InvalidArgument;
        }
        if !matches!(
            ordinal,
            player_profile_field::PERSONA_NAME | player_profile_field::AVATAR_HASH
        ) {
            set_error("player profile text ordinal is not a text field this release defines");
            return ScStatus::InvalidArgument;
        }
        // The guard is held only for the copy, so nothing the host supplied runs while a registry lock is
        // held.
        let guard = match lock(player_profiles(), "player profiles") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&handle) else {
            return invalid_handle("player profiles");
        };
        let Some(profile) = entry.profiles.get(index as usize) else {
            set_error("player profile index is outside the resolved set");
            return ScStatus::InvalidArgument;
        };
        let text = profile_text_for(profile, ordinal);
        copy_text(text, out, capacity, out_length)
    })
}

/// Retires a resolved profile set. Repeating release reports invalid handle and never dereferences it.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_player_profiles_release(handle: u64) -> ScStatus {
    catch_abi(|| match lock(player_profiles(), "player profiles") {
        Ok(mut registry) => match registry.remove(&handle) {
            Some(_) => ScStatus::Ok,
            None => invalid_handle("player profiles"),
        },
        Err(status) => status,
    })
}

/// Reads one App's playtime for the signed-in account into a caller-owned row (ADR 0032).
///
/// The account is the session's own; the caller never names one. `present` is separate from the counters so
/// "no record" is distinguishable from "played zero minutes". Reports `SC_STATUS_UNSUPPORTED` when the
/// engine has no player plane, and a caller error for a null output, a short struct, or a zero App before
/// the plane is consulted.
///
/// # Safety
/// `out_row` must point to a writable `sc_player_playtime_row` of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_player_playtime_read(
    engine: u64,
    app_id: u64,
    out_row: *mut ScPlayerPlaytimeRow,
) -> ScStatus {
    catch_abi(|| {
        if out_row.is_null() {
            set_error("player playtime output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out_row.cast::<u32>()) };
        let full = std::mem::size_of::<ScPlayerPlaytimeRow>() as u32;
        if declared < full {
            set_error("player playtime struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let Ok(app_id) = u32::try_from(app_id) else {
            set_error("a player playtime read needs an App this release can carry");
            return ScStatus::InvalidArgument;
        };
        if app_id == 0 {
            set_error("a player playtime read needs a non-zero app");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        if engine_entry
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return ScStatus::Closed;
        }
        let client = engine_entry.engine.player();
        if !client.is_available() {
            set_error("this engine has no player plane");
            return ScStatus::Unsupported;
        }
        let runtime = match crate::session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let answer = client.playtime(app_id).await;
            let _ = sender.send(answer);
        });
        let answer = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the player read did not answer");
                return ScStatus::Internal;
            }
        };
        let playtime = match answer {
            Ok(value) => value,
            Err(error) => {
                set_error(error.to_string());
                return ScStatus::Internal;
            }
        };
        let row = ScPlayerPlaytimeRow {
            struct_size: declared,
            reserved: 0,
            app_id: playtime.app_id,
            present: u32::from(playtime.present),
            playtime_forever_minutes: minutes_of(&playtime.playtime_forever_minutes),
            playtime_2weeks_minutes: minutes_of(&playtime.playtime_2weeks_minutes),
            last_played_unix_seconds: seconds_of(&playtime.last_played_unix_seconds),
            reserved1: 0,
        };
        unsafe { std::ptr::write(out_row, row) };
        ScStatus::Ok
    })
}

/// One present counter as the row's `u32`, or zero when the record did not state it.
///
/// A record the service returned states its counters, so a present row carries real numbers; a counter the
/// record genuinely omitted reads as the zero the field itself defaults to. `present` on the row is what
/// separates that from "no record at all".
fn minutes_of(field: &Field<u32>) -> u32 {
    match field {
        Field::Value { value, .. } => *value,
        _ => 0,
    }
}

/// One present instant as the row's `u32`, or zero when the record did not state it.
fn seconds_of(field: &Field<u32>) -> u32 {
    match field {
        Field::Value { value, .. } => *value,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_content::{
        BoxFuture, ContentEngine, ContentEngineOptions, PlayerPlaytime, PlayerProfile,
        PlayerProvider, RetryAdvice, WorkshopError, WorkshopErrorCode, WorkshopResult,
    };
    use std::sync::Arc;

    /// A synthetic account identity below Steam's individual-account range, so no real account owns it.
    const SYNTHETIC_ACCOUNT: u64 = 76_561_197_000_000_001;
    /// A synthetic persona, never a real account's display name.
    const SYNTHETIC_PERSONA: &str = "Synthetic Persona";
    /// A synthetic avatar hash, never a real account's avatar digest.
    const SYNTHETIC_AVATAR: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";

    /// A synthetic player plane: one profile with a persona and hash, and a fixed playtime row.
    struct SyntheticPlayerProvider {
        present: bool,
    }

    impl PlayerProvider for SyntheticPlayerProvider {
        fn profiles<'a>(
            &'a self,
            account_ids: &'a [u64],
        ) -> BoxFuture<'a, WorkshopResult<Vec<PlayerProfile>>> {
            let account = account_ids.first().copied().unwrap_or(0);
            Box::pin(async move {
                Ok(vec![PlayerProfile {
                    account_id: account,
                    persona_name: Field::Value {
                        value: SYNTHETIC_PERSONA.to_owned(),
                        source: DataSource::UnifiedMessages,
                    },
                    avatar_hash: Field::Value {
                        value: SYNTHETIC_AVATAR.to_owned(),
                        source: DataSource::UnifiedMessages,
                    },
                }])
            })
        }

        fn playtime<'a>(&'a self, app_id: u32) -> BoxFuture<'a, WorkshopResult<PlayerPlaytime>> {
            let present = self.present;
            Box::pin(async move {
                Ok(PlayerPlaytime {
                    app_id,
                    present,
                    playtime_forever_minutes: Field::Value {
                        value: 0,
                        source: DataSource::UnifiedMessages,
                    },
                    playtime_2weeks_minutes: Field::Value {
                        value: 0,
                        source: DataSource::UnifiedMessages,
                    },
                    last_played_unix_seconds: Field::Value {
                        value: 0,
                        source: DataSource::UnifiedMessages,
                    },
                })
            })
        }
    }

    /// A plane that answers every read with a refusal, so a typed failure path is reachable.
    struct RefusingPlayerProvider;

    impl PlayerProvider for RefusingPlayerProvider {
        fn profiles<'a>(
            &'a self,
            _account_ids: &'a [u64],
        ) -> BoxFuture<'a, WorkshopResult<Vec<PlayerProfile>>> {
            Box::pin(async {
                Err(WorkshopError::new(
                    WorkshopErrorCode::AccessDenied,
                    "the service refused the read",
                    RetryAdvice::Never,
                ))
            })
        }

        fn playtime<'a>(&'a self, _app_id: u32) -> BoxFuture<'a, WorkshopResult<PlayerPlaytime>> {
            Box::pin(async {
                Err(WorkshopError::new(
                    WorkshopErrorCode::AccessDenied,
                    "the service refused the read",
                    RetryAdvice::Never,
                ))
            })
        }
    }

    fn engine_with(provider: Option<Arc<dyn PlayerProvider>>) -> u64 {
        let options = match provider {
            Some(provider) => ContentEngineOptions::default().with_player_provider(provider),
            None => ContentEngineOptions::default(),
        };
        let engine = ContentEngine::new(options).expect("engine builds");
        crate::register_engine_for_test(
            engine,
            Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("engine registers")
    }

    fn open_profiles(engine: u64) -> u64 {
        let accounts = [SYNTHETIC_ACCOUNT];
        let mut handle = 0_u64;
        assert_eq!(
            unsafe {
                sc_player_profiles_open(engine, accounts.as_ptr(), accounts.len(), &mut handle)
            },
            ScStatus::Ok
        );
        handle
    }

    /// The ordinal space is contiguous from one: a host switches on these numbers, so a gap would be a
    /// silently unreachable case.
    #[test]
    fn the_profile_field_ordinals_are_contiguous_and_one_based() {
        for (index, ordinal) in PROFILE_FIELD_ORDINALS.iter().enumerate() {
            assert_eq!(*ordinal, u32::try_from(index + 1).unwrap());
        }
    }

    #[test]
    fn the_profile_field_value_layout_is_the_declared_size() {
        assert_eq!(std::mem::size_of::<ScPlayerFieldValue>(), 40);
        assert_eq!(std::mem::size_of::<ScPlayerPlaytimeRow>(), 32);
    }

    #[test]
    fn a_profile_read_reports_the_identity_and_both_text_fields() {
        let engine = engine_with(Some(Arc::new(SyntheticPlayerProvider { present: true })));
        let handle = open_profiles(engine);
        let mut count = 0_u32;
        assert_eq!(
            unsafe { sc_player_profiles_count(handle, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(count, 1);

        let mut value = ScPlayerFieldValue {
            struct_size: std::mem::size_of::<ScPlayerFieldValue>() as u32,
            ..ScPlayerFieldValue::default()
        };
        assert_eq!(
            unsafe {
                sc_player_profile_field_read(
                    handle,
                    0,
                    player_profile_field::ACCOUNT_ID,
                    &mut value,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.value, SYNTHETIC_ACCOUNT);

        assert_eq!(
            unsafe {
                sc_player_profile_field_read(
                    handle,
                    0,
                    player_profile_field::PERSONA_NAME,
                    &mut value,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(value.state, workshop_field::VALUE);
        assert_eq!(value.value, 0);
        assert_eq!(value.length, SYNTHETIC_PERSONA.len() as u64);

        assert_eq!(
            unsafe {
                sc_player_profile_field_read(
                    handle,
                    0,
                    player_profile_field::AVATAR_HASH,
                    &mut value,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(value.length, SYNTHETIC_AVATAR.len() as u64);

        assert_eq!(unsafe { sc_player_profiles_release(handle) }, ScStatus::Ok);
        // Repeating the release reports invalid handle rather than freeing a second time.
        assert_eq!(
            unsafe { sc_player_profiles_release(handle) },
            ScStatus::InvalidHandle
        );
    }

    #[test]
    fn both_text_copies_measure_and_report_a_short_buffer() {
        let engine = engine_with(Some(Arc::new(SyntheticPlayerProvider { present: true })));
        let handle = open_profiles(engine);

        for (ordinal, expected) in [
            (player_profile_field::PERSONA_NAME, SYNTHETIC_PERSONA),
            (player_profile_field::AVATAR_HASH, SYNTHETIC_AVATAR),
        ] {
            // The measure pass: capacity zero with a null buffer reports the full length.
            let mut length = 0_u64;
            assert_eq!(
                unsafe {
                    sc_player_profile_text_copy(
                        handle,
                        0,
                        ordinal,
                        std::ptr::null_mut(),
                        0,
                        &mut length,
                    )
                },
                ScStatus::InvalidArgument
            );
            assert_eq!(length, expected.len() as u64);

            // A buffer below the length copies what fits and still reports the full length.
            let mut small = [0_u8; 4];
            assert_eq!(
                unsafe {
                    sc_player_profile_text_copy(
                        handle,
                        0,
                        ordinal,
                        small.as_mut_ptr(),
                        small.len(),
                        &mut length,
                    )
                },
                ScStatus::InvalidArgument
            );
            assert_eq!(length, expected.len() as u64);
            assert_eq!(&small[..4], &expected.as_bytes()[..4]);

            // A buffer of at least the length copies the bytes and succeeds.
            let mut buffer = vec![0_u8; expected.len()];
            assert_eq!(
                unsafe {
                    sc_player_profile_text_copy(
                        handle,
                        0,
                        ordinal,
                        buffer.as_mut_ptr(),
                        buffer.len(),
                        &mut length,
                    )
                },
                ScStatus::Ok
            );
            assert_eq!(length, expected.len() as u64);
            assert_eq!(buffer, expected.as_bytes());
        }

        // The identity ordinal is scalar and is refused for a text copy.
        let mut length = 0_u64;
        assert_eq!(
            unsafe {
                sc_player_profile_text_copy(
                    handle,
                    0,
                    player_profile_field::ACCOUNT_ID,
                    std::ptr::null_mut(),
                    0,
                    &mut length,
                )
            },
            ScStatus::InvalidArgument
        );
    }

    #[test]
    fn a_playtime_row_distinguishes_no_record_from_zero_minutes() {
        // A record the plane returned reports present even though every counter is zero.
        let engine = engine_with(Some(Arc::new(SyntheticPlayerProvider { present: true })));
        let mut row = ScPlayerPlaytimeRow {
            struct_size: std::mem::size_of::<ScPlayerPlaytimeRow>() as u32,
            ..ScPlayerPlaytimeRow::default()
        };
        assert_eq!(
            unsafe { sc_player_playtime_read(engine, 431_960, &mut row) },
            ScStatus::Ok
        );
        assert_eq!(row.app_id, 431_960);
        assert_eq!(row.present, 1);
        assert_eq!(row.playtime_forever_minutes, 0);

        // No record is a completed call with `present == 0`, not a failed one.
        let engine = engine_with(Some(Arc::new(SyntheticPlayerProvider { present: false })));
        assert_eq!(
            unsafe { sc_player_playtime_read(engine, 431_960, &mut row) },
            ScStatus::Ok
        );
        assert_eq!(row.present, 0);
    }

    #[test]
    fn a_null_pointer_and_an_unknown_handle_are_refused() {
        let engine = engine_with(Some(Arc::new(SyntheticPlayerProvider { present: true })));
        let accounts = [SYNTHETIC_ACCOUNT];
        assert_eq!(
            unsafe {
                sc_player_profiles_open(
                    engine,
                    accounts.as_ptr(),
                    accounts.len(),
                    std::ptr::null_mut(),
                )
            },
            ScStatus::InvalidArgument
        );
        let mut handle = 0_u64;
        assert_eq!(
            unsafe {
                sc_player_profiles_open(engine, std::ptr::null(), accounts.len(), &mut handle)
            },
            ScStatus::InvalidArgument
        );
        // Zero accounts and a zero account id are caller errors, not empty answers.
        assert_eq!(
            unsafe { sc_player_profiles_open(engine, accounts.as_ptr(), 0, &mut handle) },
            ScStatus::InvalidArgument
        );
        let zero = [0_u64];
        assert_eq!(
            unsafe { sc_player_profiles_open(engine, zero.as_ptr(), 1, &mut handle) },
            ScStatus::InvalidArgument
        );

        let handle = open_profiles(engine);
        let mut value = ScPlayerFieldValue {
            struct_size: std::mem::size_of::<ScPlayerFieldValue>() as u32,
            ..ScPlayerFieldValue::default()
        };
        let mut count = 0_u32;
        // The handle counter is process-global and tests run in parallel, so the neighbour of a live
        // handle can belong to another test. A value the counter can never reach is the only safe probe.
        assert_eq!(
            unsafe { sc_player_profiles_count(u64::MAX, &mut count) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe { sc_player_profile_field_read(handle, 0, 1, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        // An index outside the resolved set and an undefined ordinal are caller errors.
        assert_eq!(
            unsafe {
                sc_player_profile_field_read(
                    handle,
                    9,
                    player_profile_field::ACCOUNT_ID,
                    &mut value,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_player_profile_field_read(handle, 0, 99, &mut value) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_player_profiles_release(u64::MAX) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe { sc_player_playtime_read(engine, 431_960, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
    }

    #[test]
    fn an_engine_without_a_player_plane_reports_unsupported() {
        let engine = engine_with(None);
        let accounts = [SYNTHETIC_ACCOUNT];
        let mut handle = 0_u64;
        assert_eq!(
            unsafe {
                sc_player_profiles_open(engine, accounts.as_ptr(), accounts.len(), &mut handle)
            },
            ScStatus::Unsupported
        );
        // Nothing was registered, so the handle the caller passed is untouched.
        assert_eq!(handle, 0);
        let mut row = ScPlayerPlaytimeRow {
            struct_size: std::mem::size_of::<ScPlayerPlaytimeRow>() as u32,
            ..ScPlayerPlaytimeRow::default()
        };
        assert_eq!(
            unsafe { sc_player_playtime_read(engine, 431_960, &mut row) },
            ScStatus::Unsupported
        );
        assert_eq!(row.present, 0);
    }

    #[test]
    fn a_typed_provider_refusal_is_reported_as_an_internal_failure() {
        let engine = engine_with(Some(Arc::new(RefusingPlayerProvider)));
        let accounts = [SYNTHETIC_ACCOUNT];
        let mut handle = 0_u64;
        assert_eq!(
            unsafe {
                sc_player_profiles_open(engine, accounts.as_ptr(), accounts.len(), &mut handle)
            },
            ScStatus::Internal
        );
        assert_eq!(handle, 0);
    }

    #[test]
    fn the_player_capability_bit_is_set_only_with_a_player_plane() {
        let mut info = crate::ScEngineInfo {
            struct_size: std::mem::size_of::<crate::ScEngineInfo>() as u32,
            ..crate::ScEngineInfo::default()
        };
        // An engine with no player plane reports the bit clear, which is what lets a host report
        // "unsupported" instead of reading an empty persona.
        let engine = engine_with(None);
        assert_eq!(
            unsafe { crate::sc_engine_get_info(engine, &mut info) },
            ScStatus::Ok
        );
        assert_eq!(info.capabilities & crate::capability::PLAYER, 0);

        // A session-backed player plane sets it.
        let engine = engine_with(Some(Arc::new(SyntheticPlayerProvider { present: true })));
        assert_eq!(
            unsafe { crate::sc_engine_get_info(engine, &mut info) },
            ScStatus::Ok
        );
        assert_eq!(
            info.capabilities & crate::capability::PLAYER,
            crate::capability::PLAYER
        );
    }

    #[test]
    fn a_resolved_profiles_child_dies_with_its_engine() {
        let engine = engine_with(Some(Arc::new(SyntheticPlayerProvider { present: true })));
        let handle = open_profiles(engine);
        assert_eq!(unsafe { crate::sc_engine_release(engine) }, ScStatus::Ok);
        let mut count = 0_u32;
        assert_eq!(
            unsafe { sc_player_profiles_count(handle, &mut count) },
            ScStatus::InvalidHandle
        );
    }
}
