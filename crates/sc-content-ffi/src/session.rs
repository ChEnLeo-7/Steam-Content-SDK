//! Session family on the host-facing ABI frame (ADR 0024) with the SDK-owned bootstrap (ADR 0025).
//!
//! A session handle is a child of an engine handle: it is created explicitly, it is invalidated when its
//! engine is released, and every command is gated by a per-operation capability report so a host negotiates
//! instead of assuming. Credentials enter only through one command, are consumed by one provider operation,
//! and never leave it.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use sc_content::{
    AccountPasswordProvider, AuthenticationChallenge, AuthenticationFailureCause,
    AutoReconnectPolicy, BoxFuture, ChallengeResponse, ConnectionState, ContentError, LoginRequest,
    ReconnectFailureCause, SecretText, Session, SessionCapability, SessionCapabilityReport,
    SessionError, SessionEvent, SessionMaintenance, SessionPump, SteamGuardChoice,
};
use sc_runtime::EventReceiver;
use sc_types::ErrorCode;

use crate::{catch_abi, engines, invalid_handle, lock, next_handle, set_error, ScStatus};

/// Capability bits, one per session operation.
pub mod session_capability {
    pub const STATE: u64 = 1 << 0;
    pub const EVENTS: u64 = 1 << 1;
    pub const ANONYMOUS_LOGIN: u64 = 1 << 2;
    pub const ACCOUNT_LOGIN: u64 = 1 << 3;
    pub const CHALLENGE_RESPONSE: u64 = 1 << 4;
    pub const LOGOUT: u64 = 1 << 5;
    pub const RECONNECT: u64 = 1 << 6;
    pub const RESTORE: u64 = 1 << 7;
    pub const MAINTENANCE: u64 = 1 << 8;
}

/// Session event kinds. Appended, never renumbered.
pub mod session_event_kind {
    pub const STATE_CHANGED: u32 = 1;
    pub const HEARTBEAT: u32 = 2;
    pub const AUTHENTICATION_CHALLENGE: u32 = 3;
    pub const PENDING_FAILED: u32 = 4;
    pub const LOGGED_OUT: u32 = 5;
    pub const COMMAND_FAILED: u32 = 6;
}

/// Authentication challenge kinds.
pub mod challenge_kind {
    pub const NONE: u32 = 0;
    pub const EMAIL: u32 = 1;
    pub const MOBILE: u32 = 2;
    pub const DEVICE_CONFIRMATION: u32 = 3;
    pub const QR: u32 = 4;
}

/// Which challenge text a caller asks for.
pub mod challenge_field {
    pub const ID: u32 = 0;
    pub const QR_URI: u32 = 1;
}

/// Stable failure ordinals carried by a `COMMAND_FAILED` event.
pub mod session_failure {
    pub const NONE: u64 = 0;
    pub const INVALID_INPUT: u64 = 1;
    pub const AUTHENTICATION_FAILED: u64 = 2;
    pub const NETWORK: u64 = 3;
    pub const UNSUPPORTED: u64 = 4;
    pub const SESSION_EXPIRED: u64 = 5;
    pub const CANCELLED: u64 = 6;
    pub const INTERNAL: u64 = 7;
    /// The Steam protocol adapter could not complete the operation; a host may rebuild the engine/session route.
    pub const PROTOCOL_ADAPTER: u64 = 8;
    /// Steam explicitly rate-limited the session operation; credentials remain valid and must not be cleared.
    pub const RATE_LIMITED: u64 = 9;
}

/// What one host-scheduled maintenance step did. Appended, never renumbered.
///
/// A host drives maintenance because the SDK runs no background loop of its own (ADR 0025 section 4), so
/// these ordinals are the only description of a step it ever gets.
pub mod session_maintenance_step {
    pub const IDLE: u32 = 0;
    pub const HEARTBEAT_SENT: u32 = 1;
    pub const TIMED_OUT: u32 = 2;
    pub const RECONNECTED: u32 = 3;
    pub const SESSION_ENDED: u32 = 4;
}

/// What one host-scheduled drain found. Appended, never renumbered.
pub mod session_pump_outcome {
    pub const IDLE: u32 = 0;
    pub const READ: u32 = 1;
}

/// How a pending logon challenge may be confirmed. Appended, never renumbered.
///
/// The ordinals are what `sc_session_choose_guard` takes; the bits are what `sc_session_guard_choices`
/// reports. Both name the same three things, and they are genuinely different flows rather than three
/// spellings of one: an emailed code, a code from the mobile authenticator, and an approval tapped in the
/// Steam mobile app.
pub mod session_guard_choice {
    /// A code Steam emailed to the account's address.
    pub const EMAIL_CODE: u32 = 1;
    /// A code from the account's Steam Guard mobile authenticator.
    pub const DEVICE_CODE: u32 = 2;
    /// An approval tapped in the Steam mobile app.
    pub const DEVICE_CONFIRMATION: u32 = 3;

    pub const EMAIL_CODE_BIT: u64 = 1 << 0;
    pub const DEVICE_CODE_BIT: u64 = 1 << 1;
    pub const DEVICE_CONFIRMATION_BIT: u64 = 1 << 2;
}

fn guard_choice_bit(choice: SteamGuardChoice) -> u64 {
    match choice {
        SteamGuardChoice::EmailCode => session_guard_choice::EMAIL_CODE_BIT,
        SteamGuardChoice::DeviceCode => session_guard_choice::DEVICE_CODE_BIT,
        SteamGuardChoice::DeviceConfirmation => session_guard_choice::DEVICE_CONFIRMATION_BIT,
    }
}

fn guard_choice_mask(choices: &[SteamGuardChoice]) -> u64 {
    choices
        .iter()
        .fold(0_u64, |mask, choice| mask | guard_choice_bit(*choice))
}

fn guard_choice_for_ordinal(ordinal: u32) -> Option<SteamGuardChoice> {
    match ordinal {
        session_guard_choice::EMAIL_CODE => Some(SteamGuardChoice::EmailCode),
        session_guard_choice::DEVICE_CODE => Some(SteamGuardChoice::DeviceCode),
        session_guard_choice::DEVICE_CONFIRMATION => Some(SteamGuardChoice::DeviceConfirmation),
        _ => None,
    }
}

/// A versioned per-operation capability report.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScSessionCapabilities {
    pub struct_size: u32,
    pub reserved: u32,
    pub available: u64,
    pub known: u64,
}

/// A versioned session lifecycle state.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScSessionState {
    pub struct_size: u32,
    pub state: u32,
    pub reserved: u64,
}

/// A versioned session event.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScSessionEvent {
    pub struct_size: u32,
    pub kind: u32,
    pub value: u64,
    pub reserved: u64,
}

/// A versioned description of the pending authentication challenge.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScSessionChallenge {
    pub struct_size: u32,
    pub kind: u32,
    pub id_length: u64,
    pub uri_length: u64,
}

/// A versioned result of one host-scheduled maintenance step.
///
/// `step` is a `session_maintenance_step` ordinal. The two request counts are filled only by
/// `RECONNECTED`; `service_result` is filled only by `SESSION_ENDED` when the service named a result, and
/// `service_result_present` says whether it did, because zero is a valid service result.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScSessionMaintenanceResult {
    pub struct_size: u32,
    pub step: u32,
    pub replayable_requests: u64,
    pub abandoned_requests: u64,
    pub service_result: i32,
    pub service_result_present: u32,
}

/// A versioned result of one host-scheduled drain.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScSessionPumpResult {
    pub struct_size: u32,
    pub outcome: u32,
    pub messages: u32,
    pub reserved: u32,
}

/// A versioned summary of what a reconnect abandoned or why it failed.
///
/// `failure_ordinal` is zero on success and otherwise uses the existing `session_failure` vocabulary. It is
/// an appended ABI-minor field: callers declaring the original 24-byte prefix remain valid.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScSessionReconnectResult {
    pub struct_size: u32,
    pub reserved: u32,
    pub replayable_requests: u64,
    pub abandoned_requests: u64,
    pub failure_ordinal: u64,
}

const CAPABILITIES_SIZE: u32 = std::mem::size_of::<ScSessionCapabilities>() as u32;
const STATE_SIZE: u32 = std::mem::size_of::<ScSessionState>() as u32;
const EVENT_SIZE: u32 = std::mem::size_of::<ScSessionEvent>() as u32;
const CHALLENGE_SIZE: u32 = std::mem::size_of::<ScSessionChallenge>() as u32;
const MAINTENANCE_SIZE: u32 = std::mem::size_of::<ScSessionMaintenanceResult>() as u32;
const PUMP_SIZE: u32 = std::mem::size_of::<ScSessionPumpResult>() as u32;
const RECONNECT_PREFIX_SIZE: u32 = 24;
const RECONNECT_SIZE: u32 = std::mem::size_of::<ScSessionReconnectResult>() as u32;
const KNOWN_CAPABILITIES: u64 = session_capability::STATE
    | session_capability::EVENTS
    | session_capability::ANONYMOUS_LOGIN
    | session_capability::ACCOUNT_LOGIN
    | session_capability::CHALLENGE_RESPONSE
    | session_capability::LOGOUT
    | session_capability::RECONNECT
    | session_capability::RESTORE
    | session_capability::MAINTENANCE;

/// A one-shot password source. The host hands the password to one logon command, the provider takes it
/// once, and it is dropped inside that operation.
pub struct SlotPasswordProvider {
    slot: Mutex<Option<SecretText>>,
}

impl SlotPasswordProvider {
    pub fn new() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }

    fn place(&self, password: SecretText) -> Result<(), ScStatus> {
        match self.slot.lock() {
            Ok(mut slot) => {
                *slot = Some(password);
                Ok(())
            }
            Err(_) => {
                set_error("credential slot is poisoned");
                Err(ScStatus::Internal)
            }
        }
    }
}

impl AccountPasswordProvider for SlotPasswordProvider {
    fn password<'a>(
        &'a self,
        _account_name: &'a str,
    ) -> BoxFuture<'a, Result<SecretText, SessionError>> {
        Box::pin(async move {
            self.slot
                .lock()
                .map_err(|_| SessionError::CredentialStoreFailure)?
                .take()
                .ok_or(SessionError::CredentialStoreFailure)
        })
    }
}

struct PendingChallenge {
    kind: u32,
    id: String,
    uri: Option<String>,
}

struct SessionEntry {
    owner: u64,
    session: Session,
    capabilities: u64,
    events: Mutex<EventReceiver<SessionEvent>>,
    challenge: Mutex<Option<PendingChallenge>>,
    outcomes: Mutex<VecDeque<ScSessionEvent>>,
    last_error: Mutex<Option<String>>,
}

static SESSIONS: OnceLock<Mutex<HashMap<u64, Arc<SessionEntry>>>> = OnceLock::new();
static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<u64, Arc<SessionEntry>>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn runtime() -> Result<&'static tokio::runtime::Runtime, ScStatus> {
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
    }) {
        Ok(runtime) => Ok(runtime),
        Err(_) => {
            set_error("the session runtime could not be created");
            Err(ScStatus::Internal)
        }
    }
}

fn entry_for(token: u64) -> Result<Arc<SessionEntry>, ScStatus> {
    match lock(sessions(), "session") {
        Ok(registry) => registry.get(&token).cloned().ok_or(ScStatus::InvalidHandle),
        Err(status) => Err(status),
    }
    .map_err(|status| {
        if status == ScStatus::InvalidHandle {
            invalid_handle("session")
        } else {
            status
        }
    })
}

/// Releases every session owned by an engine. Called when the engine is released.
pub(crate) fn release_engine_sessions(owner: u64) {
    if let Ok(mut registry) = lock(sessions(), "session") {
        registry.retain(|_, entry| entry.owner != owner);
    }
}

fn capability_mask(report: &SessionCapabilityReport) -> u64 {
    let mut mask = 0_u64;
    for descriptor in &report.capabilities {
        let bit = match descriptor.capability {
            SessionCapability::State => session_capability::STATE,
            SessionCapability::Events => session_capability::EVENTS,
            SessionCapability::AnonymousLogin => session_capability::ANONYMOUS_LOGIN,
            SessionCapability::AccountLogin => session_capability::ACCOUNT_LOGIN,
            SessionCapability::ChallengeResponse => session_capability::CHALLENGE_RESPONSE,
            SessionCapability::Logout => session_capability::LOGOUT,
            SessionCapability::Reconnect => session_capability::RECONNECT,
            SessionCapability::SessionRestore => session_capability::RESTORE,
            SessionCapability::Maintenance => session_capability::MAINTENANCE,
        };
        if descriptor.available {
            mask |= bit;
        }
    }
    mask
}

fn state_ordinal(state: ConnectionState) -> u32 {
    match state {
        ConnectionState::Disconnected => 0,
        ConnectionState::Connecting => 1,
        ConnectionState::Connected => 2,
        ConnectionState::Authenticating => 3,
        ConnectionState::Authenticated => 4,
        ConnectionState::Reconnecting => 5,
        ConnectionState::Closed => 6,
    }
}

fn challenge_ordinal(challenge: &AuthenticationChallenge) -> u32 {
    match challenge {
        AuthenticationChallenge::Email { .. } => challenge_kind::EMAIL,
        AuthenticationChallenge::Mobile { .. } => challenge_kind::MOBILE,
        AuthenticationChallenge::DeviceConfirmation { .. } => challenge_kind::DEVICE_CONFIRMATION,
        AuthenticationChallenge::Qr { .. } => challenge_kind::QR,
    }
}

fn session_error_ordinal(error: &SessionError) -> u64 {
    match error {
        SessionError::AuthenticationFailure {
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(84),
            ..
        } => session_failure::RATE_LIMITED,
        SessionError::AuthenticationFailure {
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(48),
            ..
        } => session_failure::NETWORK,
        SessionError::AuthenticationFailure {
            cause: AuthenticationFailureCause::CmTypedMessageNonProtobuf,
            ..
        } => session_failure::PROTOCOL_ADAPTER,
        SessionError::AuthenticationFailure { cause, .. } if cause.is_transport() => {
            session_failure::NETWORK
        }
        SessionError::AuthenticationFailure { .. } => session_failure::AUTHENTICATION_FAILED,
        SessionError::UnsupportedSchema { .. } => session_failure::UNSUPPORTED,
        SessionError::TransportFailure | SessionError::NotConnected { .. } => {
            session_failure::NETWORK
        }
        SessionError::AdapterFailure => session_failure::PROTOCOL_ADAPTER,
        SessionError::ReconnectFailure { cause, .. } => match cause {
            ReconnectFailureCause::Authentication => session_failure::AUTHENTICATION_FAILED,
            ReconnectFailureCause::SessionExpired => session_failure::SESSION_EXPIRED,
            ReconnectFailureCause::Transport => session_failure::NETWORK,
            ReconnectFailureCause::ProtocolAdapter => session_failure::PROTOCOL_ADAPTER,
            ReconnectFailureCause::Internal => session_failure::INTERNAL,
        },
        SessionError::PayloadTooLarge { .. } => session_failure::INVALID_INPUT,
        SessionError::Closed => session_failure::SESSION_EXPIRED,
        SessionError::InvalidTransition { .. }
        | SessionError::TooManyPending { .. }
        | SessionError::CredentialStoreFailure
        | SessionError::LogoutCredentialRevocationFailed { .. }
        | SessionError::DeviceIdentityFailure
        | SessionError::Pending(_) => session_failure::INTERNAL,
    }
}

fn failure_ordinal(error: &ContentError) -> u64 {
    match error {
        ContentError::Session(error) => session_error_ordinal(error),
        ContentError::Unsupported { .. } => session_failure::UNSUPPORTED,
        ContentError::Sdk(error) => match error.code {
            ErrorCode::InvalidInput => session_failure::INVALID_INPUT,
            ErrorCode::NetworkTimeout | ErrorCode::NetworkChanged | ErrorCode::ProxyFailure => {
                session_failure::NETWORK
            }
            ErrorCode::SessionExpired | ErrorCode::AuthenticationRequired => {
                session_failure::SESSION_EXPIRED
            }
            ErrorCode::Cancelled => session_failure::CANCELLED,
            _ => session_failure::INTERNAL,
        },
        _ => session_failure::INTERNAL,
    }
}

/// Stores a redacted, bounded diagnostic and queues the `COMMAND_FAILED` event for the host.
fn record_failure(entry: &Arc<SessionEntry>, ordinal: u64, summary: &str) {
    let bounded: String = summary
        .chars()
        .filter(|character| !character.is_control())
        .take(240)
        .collect();
    if let Ok(mut last_error) = entry.last_error.lock() {
        *last_error = Some(bounded);
    }
    if let Ok(mut outcomes) = entry.outcomes.lock() {
        outcomes.push_back(ScSessionEvent {
            struct_size: EVENT_SIZE,
            kind: session_event_kind::COMMAND_FAILED,
            value: ordinal,
            reserved: 0,
        });
    }
}

fn spawn<F>(entry: Arc<SessionEntry>, work: F)
where
    F: std::future::Future<Output = Result<(), ContentError>> + Send + 'static,
{
    let Ok(runtime) = runtime() else {
        record_failure(
            &entry,
            session_failure::INTERNAL,
            "the session runtime is unavailable",
        );
        return;
    };
    let task_entry = Arc::clone(&entry);
    runtime.spawn(async move {
        if let Err(error) = work.await {
            let ordinal = failure_ordinal(&error);
            record_failure(&task_entry, ordinal, &error.to_string());
        }
    });
}

fn input_text(pointer: *const u8, length: usize, label: &str) -> Result<String, ScStatus> {
    if length == 0 {
        return Ok(String::new());
    }
    if pointer.is_null() {
        set_error(format!("{label} is null for a non-zero length"));
        return Err(ScStatus::InvalidArgument);
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(_) => {
            set_error(format!("{label} is not valid UTF-8"));
            Err(ScStatus::InvalidArgument)
        }
    }
}

fn check_size(declared: u32, minimum: u32) -> Result<(), ScStatus> {
    if declared < minimum {
        set_error("struct size is below the supported minimum");
        return Err(ScStatus::InvalidStructSize);
    }
    Ok(())
}

/// Creates a session handle owned by an engine.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no session provider, so a host negotiates against the
/// engine capability mask instead of assuming a session exists.
///
/// # Safety
/// `out_session` must point to writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_session_create(engine: u64, out_session: *mut u64) -> ScStatus {
    catch_abi(|| {
        if out_session.is_null() {
            set_error("session output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        if engine_entry.closed.load(Ordering::Acquire) {
            return ScStatus::Closed;
        }
        let session = engine_entry.engine.session();
        let capabilities = match session.capabilities() {
            Ok(report) => capability_mask(&report),
            Err(_) => {
                set_error("this engine has no session provider");
                return ScStatus::Unsupported;
            }
        };
        let events = match session.events() {
            Ok(receiver) => receiver,
            Err(_) => {
                set_error("this engine cannot report session events");
                return ScStatus::Unsupported;
            }
        };
        let token = match next_handle() {
            Ok(value) => value,
            Err(status) => return status,
        };
        let _gate = match engine_entry.gate.lock() {
            Ok(gate) => gate,
            Err(_) => {
                set_error("engine lifecycle gate is poisoned");
                return ScStatus::Internal;
            }
        };
        if engine_entry.closed.load(Ordering::Acquire) {
            return ScStatus::Closed;
        }
        let session_entry = Arc::new(SessionEntry {
            owner: engine,
            session,
            capabilities,
            events: Mutex::new(events),
            challenge: Mutex::new(None),
            outcomes: Mutex::new(VecDeque::new()),
            last_error: Mutex::new(None),
        });
        match lock(sessions(), "session") {
            Ok(mut registry) => registry.insert(token, session_entry),
            Err(status) => return status,
        };
        unsafe { *out_session = token };
        ScStatus::Ok
    })
}

/// Reports which session operations are available and which bits this library knows.
///
/// # Safety
/// `out` must point to a writable `sc_session_capabilities` whose `struct_size` is set.
#[no_mangle]
pub unsafe extern "C" fn sc_session_get_capabilities(
    session: u64,
    out: *mut ScSessionCapabilities,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("session capabilities output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if let Err(status) = check_size(declared, CAPABILITIES_SIZE) {
            return status;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let value = ScSessionCapabilities {
            struct_size: declared,
            reserved: 0,
            available: entry.capabilities,
            known: KNOWN_CAPABILITIES,
        };
        unsafe { std::ptr::write(out, value) };
        ScStatus::Ok
    })
}

/// Reports the provider's lifecycle state.
///
/// # Safety
/// `out` must point to a writable `sc_session_state` whose `struct_size` is set.
#[no_mangle]
pub unsafe extern "C" fn sc_session_get_state(session: u64, out: *mut ScSessionState) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("session state output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if let Err(status) = check_size(declared, STATE_SIZE) {
            return status;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let state = match entry.session.state() {
            Ok(state) => state_ordinal(state),
            Err(error) => {
                set_error(error.to_string());
                return ScStatus::Unsupported;
            }
        };
        unsafe {
            std::ptr::write(
                out,
                ScSessionState {
                    struct_size: declared,
                    state,
                    reserved: 0,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Writes the signed-in account's SteamID64, or zero when no account is signed in.
///
/// The value is an identifier, not a credential: it names the account the session is authorized as, which is
/// what an account-scoped Workshop read or mutation takes. Nothing else about the account crosses this call -
/// no token, no expiry, no persona, no name - and no credential is read to produce it. A SteamID64 is never
/// zero, so a host reads zero as "nobody signed in" rather than as an account.
///
/// # Safety
/// `out_account_id` must point to writable storage for one identifier.
#[no_mangle]
pub unsafe extern "C" fn sc_session_account_id(session: u64, out_account_id: *mut u64) -> ScStatus {
    catch_abi(|| {
        if out_account_id.is_null() {
            set_error("session account id output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let target = Arc::clone(&entry);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = sender.send(target.session.account_id().await);
        });
        let account_id = match receiver.recv() {
            Ok(Ok(account_id)) => account_id.unwrap_or(0),
            Ok(Err(error)) => {
                set_error(error.to_string());
                return ScStatus::Unsupported;
            }
            Err(_) => {
                set_error("the session did not answer the account id read");
                return ScStatus::Internal;
            }
        };
        unsafe { *out_account_id = account_id };
        ScStatus::Ok
    })
}

/// Polls at most one session event, waiting no longer than `timeout_ms`.
///
/// A challenge event stores the pending challenge on the session; its text is read with
/// `sc_session_challenge_text`.
///
/// # Safety
/// `out` must point to a writable `sc_session_event` whose `struct_size` is set.
#[no_mangle]
pub unsafe extern "C" fn sc_session_poll_event(
    session: u64,
    out: *mut ScSessionEvent,
    timeout_ms: u32,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("session event output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if let Err(status) = check_size(declared, EVENT_SIZE) {
            return status;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        // Command outcomes are reported before provider events so a host sees the result of what it asked for.
        if let Ok(mut outcomes) = entry.outcomes.lock() {
            if let Some(mut event) = outcomes.pop_front() {
                event.struct_size = declared;
                unsafe { std::ptr::write(out, event) };
                return ScStatus::Ok;
            }
        }
        let event = {
            let mut events = match entry.events.lock() {
                Ok(value) => value,
                Err(_) => {
                    set_error("session event receiver is poisoned");
                    return ScStatus::Internal;
                }
            };
            match events.try_recv() {
                Ok(event) => Some(event),
                Err(sc_runtime::EventBusError::Empty) => None,
                Err(sc_runtime::EventBusError::Closed) => {
                    set_error("session event bus is closed");
                    return ScStatus::Closed;
                }
                Err(_) => {
                    set_error("session event bus reported an unexpected condition");
                    return ScStatus::Internal;
                }
            }
        };
        if event.is_none() && timeout_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(u64::from(timeout_ms)));
            let mut events = match entry.events.lock() {
                Ok(value) => value,
                Err(_) => {
                    set_error("session event receiver is poisoned");
                    return ScStatus::Internal;
                }
            };
            if let Ok(event) = events.try_recv() {
                return finish_event(&entry, out, declared, event);
            }
        }
        let Some(event) = event else {
            return ScStatus::NoEvent;
        };
        finish_event(&entry, out, declared, event)
    })
}

fn finish_event(
    entry: &Arc<SessionEntry>,
    out: *mut ScSessionEvent,
    declared: u32,
    event: SessionEvent,
) -> ScStatus {
    let (kind, value) = match event {
        SessionEvent::StateChanged(state) => (
            session_event_kind::STATE_CHANGED,
            u64::from(state_ordinal(state)),
        ),
        SessionEvent::Heartbeat(decision) => (
            session_event_kind::HEARTBEAT,
            match decision {
                sc_content::HeartbeatDecision::Idle => 0,
                sc_content::HeartbeatDecision::Send => 1,
                sc_content::HeartbeatDecision::TimedOut => 2,
            },
        ),
        SessionEvent::AuthenticationChallenge(challenge) => {
            let kind = challenge_ordinal(&challenge);
            let pending = match challenge {
                AuthenticationChallenge::Email { challenge_id }
                | AuthenticationChallenge::Mobile { challenge_id }
                | AuthenticationChallenge::DeviceConfirmation { challenge_id } => {
                    PendingChallenge {
                        kind,
                        id: challenge_id,
                        uri: None,
                    }
                }
                AuthenticationChallenge::Qr { challenge_id, uri } => PendingChallenge {
                    kind,
                    id: challenge_id,
                    uri: Some(uri.expose_secret().to_owned()),
                },
            };
            match entry.challenge.lock() {
                Ok(mut slot) => *slot = Some(pending),
                Err(_) => {
                    set_error("pending challenge slot is poisoned");
                    return ScStatus::Internal;
                }
            }
            (
                session_event_kind::AUTHENTICATION_CHALLENGE,
                u64::from(kind),
            )
        }
        SessionEvent::PendingFailed { .. } => (session_event_kind::PENDING_FAILED, 0),
        SessionEvent::LoggedOut { revoked } => (session_event_kind::LOGGED_OUT, u64::from(revoked)),
    };
    unsafe {
        std::ptr::write(
            out,
            ScSessionEvent {
                struct_size: declared,
                kind,
                value,
                reserved: 0,
            },
        )
    };
    ScStatus::Ok
}

/// Describes the pending authentication challenge, if one was reported.
///
/// # Safety
/// `out` must point to a writable `sc_session_challenge` whose `struct_size` is set.
#[no_mangle]
pub unsafe extern "C" fn sc_session_get_challenge(
    session: u64,
    out: *mut ScSessionChallenge,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("session challenge output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if let Err(status) = check_size(declared, CHALLENGE_SIZE) {
            return status;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let challenge = match entry.challenge.lock() {
            Ok(slot) => slot.as_ref().map(|pending| {
                (
                    pending.kind,
                    pending.id.len() as u64,
                    pending.uri.as_ref().map_or(0, |uri| uri.len() as u64),
                )
            }),
            Err(_) => {
                set_error("pending challenge slot is poisoned");
                return ScStatus::Internal;
            }
        };
        let Some((kind, id_length, uri_length)) = challenge else {
            unsafe {
                std::ptr::write(
                    out,
                    ScSessionChallenge {
                        struct_size: declared,
                        kind: challenge_kind::NONE,
                        id_length: 0,
                        uri_length: 0,
                    },
                )
            };
            return ScStatus::NoEvent;
        };
        unsafe {
            std::ptr::write(
                out,
                ScSessionChallenge {
                    struct_size: declared,
                    kind,
                    id_length,
                    uri_length,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Copies the pending challenge's identifier or QR URI into a caller-owned buffer.
///
/// A QR URI is a secret: a host may render it but must never log, persist, or transmit it.
///
/// # Safety
/// `out` must point to `capacity` writable bytes when `capacity` is non-zero.
#[no_mangle]
pub unsafe extern "C" fn sc_session_challenge_text(
    session: u64,
    field: u32,
    out: *mut u8,
    capacity: usize,
    out_length: *mut usize,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("challenge text length output is null");
            return ScStatus::InvalidArgument;
        }
        unsafe { *out_length = 0 };
        if capacity != 0 && out.is_null() {
            set_error("challenge text output is null for a non-zero capacity");
            return ScStatus::InvalidArgument;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let text = match entry.challenge.lock() {
            Ok(slot) => match (field, slot.as_ref()) {
                (challenge_field::ID, Some(pending)) => Some(pending.id.clone()),
                (challenge_field::QR_URI, Some(pending)) => pending.uri.clone(),
                (challenge_field::ID | challenge_field::QR_URI, None) => None,
                _ => {
                    set_error("unknown challenge field");
                    return ScStatus::InvalidArgument;
                }
            },
            Err(_) => {
                set_error("pending challenge slot is poisoned");
                return ScStatus::Internal;
            }
        };
        let Some(text) = text else {
            return ScStatus::NoEvent;
        };
        let bytes = text.as_bytes();
        if bytes.len() > capacity {
            unsafe { *out_length = bytes.len() };
            set_error("challenge text buffer is too small");
            return ScStatus::BufferTooSmall;
        }
        if !bytes.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
        }
        unsafe { *out_length = bytes.len() };
        ScStatus::Ok
    })
}

/// Starts an anonymous logon. The result arrives as session events.
///
/// # Safety
/// The session token is an opaque registry token validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_session_begin_anonymous_logon(session: u64) -> ScStatus {
    catch_abi(|| {
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        crate::clear_engine_resolution_cache(entry.owner);
        let target = Arc::clone(&entry);
        spawn(entry, async move {
            target.session.login(LoginRequest::Anonymous).await
        });
        ScStatus::Ok
    })
}

/// Starts an account logon with a one-shot password.
///
/// The password exists only for the provider operation this call starts. It is never returned, logged,
/// persisted, or placed in an event or diagnostic.
///
/// # Safety
/// `account_name` and `password` must point to their stated readable lengths.
#[no_mangle]
pub unsafe extern "C" fn sc_session_begin_account_logon(
    session: u64,
    account_name: *const u8,
    account_name_length: usize,
    password: *const u8,
    password_length: usize,
) -> ScStatus {
    catch_abi(|| {
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let account = match input_text(account_name, account_name_length, "account name") {
            Ok(value) => value,
            Err(status) => return status,
        };
        if account.is_empty() {
            set_error("account name must not be empty");
            return ScStatus::InvalidArgument;
        }
        let secret = match input_text(password, password_length, "password") {
            Ok(value) => value,
            Err(status) => return status,
        };
        if secret.is_empty() {
            set_error("password must not be empty");
            return ScStatus::InvalidArgument;
        }
        let provider = match lock(engines(), "engine") {
            Ok(registry) => match registry.get(&entry.owner) {
                Some(engine) => Arc::clone(&engine.password_slot),
                None => return invalid_handle("engine"),
            },
            Err(status) => return status,
        };
        if let Err(status) = provider.place(SecretText::new(secret)) {
            return status;
        }
        crate::clear_engine_resolution_cache(entry.owner);
        let target = Arc::clone(&entry);
        spawn(entry, async move {
            target
                .session
                .login(LoginRequest::Account {
                    account_name: account,
                })
                .await
        });
        ScStatus::Ok
    })
}

/// Answers the pending authentication challenge.
///
/// # Safety
/// The identifier and answer must point to their stated readable lengths.
#[no_mangle]
pub unsafe extern "C" fn sc_session_respond_to_challenge(
    session: u64,
    challenge_id: *const u8,
    challenge_id_length: usize,
    answer: *const u8,
    answer_length: usize,
) -> ScStatus {
    catch_abi(|| {
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let id = match input_text(challenge_id, challenge_id_length, "challenge identifier") {
            Ok(value) => value,
            Err(status) => return status,
        };
        let answer = match input_text(answer, answer_length, "challenge answer") {
            Ok(value) => value,
            Err(status) => return status,
        };
        let response = match ChallengeResponse::new(id, answer) {
            Ok(value) => value,
            Err(_) => {
                set_error("challenge response is not usable");
                return ScStatus::InvalidArgument;
            }
        };
        let target = Arc::clone(&entry);
        spawn(entry, async move {
            target.session.respond_to_challenge(response).await
        });
        ScStatus::Ok
    })
}

/// Restores a session from a host-retained opaque token.
///
/// # Safety
/// The account name and token must point to their stated readable lengths.
#[no_mangle]
pub unsafe extern "C" fn sc_session_restore(
    session: u64,
    account_name: *const u8,
    account_name_length: usize,
    token: *const u8,
    token_length: usize,
) -> ScStatus {
    catch_abi(|| {
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let account = match input_text(account_name, account_name_length, "account name") {
            Ok(value) => value,
            Err(status) => return status,
        };
        if account.is_empty() {
            set_error("account name must not be empty");
            return ScStatus::InvalidArgument;
        }
        let secret = match input_text(token, token_length, "restore token") {
            Ok(value) => value,
            Err(status) => return status,
        };
        if secret.is_empty() {
            set_error("restore token must not be empty");
            return ScStatus::InvalidArgument;
        }
        crate::clear_engine_resolution_cache(entry.owner);
        let target = Arc::clone(&entry);
        spawn(entry, async move {
            target
                .session
                .restore_session(&account, SecretText::new(secret))
                .await
        });
        ScStatus::Ok
    })
}

/// Copies the refresh token the session retained after a logon into a caller-owned buffer.
///
/// A host persists this in its own encrypted store so a later start restores without a password. The value is a
/// secret: it is written only into the caller's buffer and never into a diagnostic, a log, or the registry. A
/// session that has not logged on reports `SC_STATUS_NO_EVENT` with a zero length, and a buffer that is too
/// small reports the required length without truncating.
///
/// # Safety
/// `out` must point to `capacity` writable bytes when `capacity` is non-zero, and `out_length` must be
/// writable.
#[no_mangle]
pub unsafe extern "C" fn sc_session_refresh_token(
    session: u64,
    out: *mut u8,
    capacity: usize,
    out_length: *mut usize,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("refresh token length output is null");
            return ScStatus::InvalidArgument;
        }
        unsafe { *out_length = 0 };
        if capacity != 0 && out.is_null() {
            set_error("refresh token output is null for a non-zero capacity");
            return ScStatus::InvalidArgument;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let target = Arc::clone(&entry);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = sender.send(target.session.retained_refresh_token().await);
        });
        let token = match receiver.recv() {
            Ok(Ok(token)) => token,
            Ok(Err(error)) => {
                set_error(error.to_string());
                return ScStatus::Internal;
            }
            Err(_) => {
                set_error("the session did not answer the refresh token read");
                return ScStatus::Internal;
            }
        };
        let Some(token) = token else {
            // Nothing was retained is a reading rather than a failure, the same answer a missing challenge
            // text gives.
            return ScStatus::NoEvent;
        };
        let bytes = token.expose_secret().as_bytes();
        if bytes.len() > capacity {
            unsafe { *out_length = bytes.len() };
            set_error("refresh token buffer is too small");
            return ScStatus::BufferTooSmall;
        }
        if !bytes.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
        }
        unsafe { *out_length = bytes.len() };
        ScStatus::Ok
    })
}

/// Reports every confirmation the pending logon challenge may be answered with, as a bitmask.
///
/// The bits are the `session_guard_choice` ones: an emailed code, a code from the Steam Guard mobile
/// authenticator, and an approval tapped in the Steam mobile app. Zero means no challenge is pending. The
/// set is the service's answer for this account, so a host offers exactly these - which is what lets an
/// account holder whose account allows an approval in the mobile app choose to type a code instead, and the
/// other way round.
///
/// # Safety
/// `out_mask` must point to writable storage for one mask.
#[no_mangle]
pub unsafe extern "C" fn sc_session_guard_choices(session: u64, out_mask: *mut u64) -> ScStatus {
    catch_abi(|| {
        if out_mask.is_null() {
            set_error("session guard choices output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let target = Arc::clone(&entry);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = sender.send(target.session.guard_choices().await);
        });
        let choices = match receiver.recv() {
            Ok(Ok(choices)) => choices,
            Ok(Err(error)) => {
                set_error(error.to_string());
                return ScStatus::Unsupported;
            }
            Err(_) => {
                set_error("the session did not answer the guard choices");
                return ScStatus::Internal;
            }
        };
        unsafe { *out_mask = guard_choice_mask(&choices) };
        ScStatus::Ok
    })
}

/// Selects which of the reported confirmations this logon will use.
///
/// Only a choice `sc_session_guard_choices` reported is accepted. The session publishes its challenge again
/// with the selection, so a host re-renders from what it asked for; an account that was being asked for a
/// code and is switched to a mobile approval - or the reverse - is therefore one call away.
///
/// # Safety
/// The session token is an opaque registry token validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_session_choose_guard(session: u64, choice: u32) -> ScStatus {
    catch_abi(|| {
        let Some(choice) = guard_choice_for_ordinal(choice) else {
            set_error("the guard choice is not email code, device code, or device confirmation");
            return ScStatus::InvalidArgument;
        };
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let target = Arc::clone(&entry);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = sender.send(target.session.choose_guard(choice).await);
        });
        match receiver.recv() {
            Ok(Ok(())) => ScStatus::Ok,
            Ok(Err(error)) => {
                set_error(error.to_string());
                ScStatus::Unsupported
            }
            Err(_) => {
                set_error("the session did not answer the guard choice");
                ScStatus::Internal
            }
        }
    })
}

/// Ends the session.
///
/// # Safety
/// The session token is an opaque registry token validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_session_logout(session: u64) -> ScStatus {
    catch_abi(|| {
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        crate::clear_engine_resolution_cache(entry.owner);
        let target = Arc::clone(&entry);
        spawn(entry, async move { target.session.logout().await });
        ScStatus::Ok
    })
}

/// Performs one host-scheduled maintenance step.
///
/// The SDK runs no background loop of its own, so an established connection is only kept alive, and only
/// recovered, when the host calls this on its own schedule (ADR 0025 section 4). A non-zero `auto_reconnect`
/// opts in to rebuilding the session from the retained token once the connection has timed out; zero reports
/// the timeout instead. Either way a peer that has stopped answering moves the session off `Authenticated`
/// and publishes the change as a `STATE_CHANGED` event, so a host that did not opt in still learns the
/// connection is gone rather than reading `Authenticated` from a link that will refuse every later read.
///
/// # Safety
/// `out` must point to a writable `sc_session_maintenance` whose `struct_size` is set.
#[no_mangle]
pub unsafe extern "C" fn sc_session_maintain(
    session: u64,
    auto_reconnect: u32,
    out: *mut ScSessionMaintenanceResult,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("session maintenance output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if let Err(status) = check_size(declared, MAINTENANCE_SIZE) {
            return status;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let engine_entry = match lock(engines(), "engine") {
            Ok(registry) => match registry.get(&entry.owner) {
                Some(engine) => Arc::clone(engine),
                None => return invalid_handle("engine"),
            },
            Err(status) => return status,
        };
        let _operation = match crate::admit_engine_operation(&engine_entry) {
            Ok(lease) => lease,
            Err(status) => return status,
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let policy = if auto_reconnect == 0 {
            AutoReconnectPolicy::Disabled
        } else {
            AutoReconnectPolicy::Enabled
        };
        let target = Arc::clone(&entry);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = sender.send(target.session.maintain(policy).await);
        });
        let maintenance = match receiver.recv() {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                set_error(error.to_string());
                return ScStatus::Unsupported;
            }
            Err(_) => {
                set_error("the session did not answer the maintenance step");
                return ScStatus::Internal;
            }
        };
        let (step, replayable, abandoned, service_result, service_result_present) =
            match maintenance {
                SessionMaintenance::Idle => {
                    (session_maintenance_step::IDLE, 0_u64, 0_u64, 0_i32, 0_u32)
                }
                SessionMaintenance::HeartbeatSent => {
                    (session_maintenance_step::HEARTBEAT_SENT, 0, 0, 0, 0)
                }
                SessionMaintenance::TimedOut => (session_maintenance_step::TIMED_OUT, 0, 0, 0, 0),
                SessionMaintenance::Reconnected {
                    replayable_requests,
                    abandoned_requests,
                } => (
                    session_maintenance_step::RECONNECTED,
                    u64::try_from(replayable_requests).unwrap_or(u64::MAX),
                    u64::try_from(abandoned_requests).unwrap_or(u64::MAX),
                    0,
                    0,
                ),
                SessionMaintenance::SessionEnded { result } => (
                    session_maintenance_step::SESSION_ENDED,
                    0,
                    0,
                    result.unwrap_or(0),
                    u32::from(result.is_some()),
                ),
            };
        unsafe {
            std::ptr::write(
                out,
                ScSessionMaintenanceResult {
                    struct_size: declared,
                    step,
                    replayable_requests: replayable,
                    abandoned_requests: abandoned,
                    service_result,
                    service_result_present,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Drains whatever the peer has already sent, without sending anything.
///
/// This is the read half of session maintenance: a heartbeat writes and this reads, so a host that runs both
/// on its own schedule keeps an established connection alive through a long data-plane phase. An idle link
/// reports `IDLE` and is left untouched. A link that has actually gone is reported as a failure and publishes
/// the loss as a `STATE_CHANGED` event, which is how a host that only drains learns the connection died.
///
/// # Safety
/// `out` must point to a writable `sc_session_pump` whose `struct_size` is set.
#[no_mangle]
pub unsafe extern "C" fn sc_session_pump(session: u64, out: *mut ScSessionPumpResult) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("session pump output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if let Err(status) = check_size(declared, PUMP_SIZE) {
            return status;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let target = Arc::clone(&entry);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = sender.send(target.session.pump().await);
        });
        let pumped = match receiver.recv() {
            Ok(Ok(value)) => value,
            // A drain that failed because the link is gone has already published the state change; the host
            // reads the same status an in-flight read would have produced.
            Ok(Err(error)) => {
                set_error(error.to_string());
                return ScStatus::Unsupported;
            }
            Err(_) => {
                set_error("the session did not answer the drain");
                return ScStatus::Internal;
            }
        };
        let (outcome, messages) = match pumped {
            SessionPump::Idle => (session_pump_outcome::IDLE, 0_u32),
            SessionPump::Read { messages } => (session_pump_outcome::READ, messages),
        };
        unsafe {
            std::ptr::write(
                out,
                ScSessionPumpResult {
                    struct_size: declared,
                    outcome,
                    messages,
                    reserved: 0,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Re-establishes the session after a connection loss using the retained refresh token.
///
/// The pair of counts describes what the reconnect abandoned: pending requests the caller had marked safe to
/// re-issue, and pending requests dropped without a response. Nothing is re-sent automatically, so a host
/// re-issues what it marked safe. Without a retained token this reports a failure, because only the host can
/// obtain a new one.
///
/// # Safety
/// `out` must point to a writable `sc_session_reconnect` whose `struct_size` is set.
#[no_mangle]
pub unsafe extern "C" fn sc_session_reconnect(
    session: u64,
    out: *mut ScSessionReconnectResult,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("session reconnect output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if let Err(status) = check_size(declared, RECONNECT_PREFIX_SIZE) {
            return status;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let engine_entry = match lock(engines(), "engine") {
            Ok(registry) => match registry.get(&entry.owner) {
                Some(engine) => Arc::clone(engine),
                None => return invalid_handle("engine"),
            },
            Err(status) => return status,
        };
        let _operation = match crate::admit_engine_operation(&engine_entry) {
            Ok(lease) => lease,
            Err(status) => return status,
        };
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        let target = Arc::clone(&entry);
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = sender.send(target.session.reconnect().await);
        });
        let (replayable_requests, abandoned_requests, failure) = match receiver.recv() {
            Ok(Ok(value)) => (
                u64::try_from(value.replayable_requests).unwrap_or(u64::MAX),
                u64::try_from(value.abandoned_requests).unwrap_or(u64::MAX),
                session_failure::NONE,
            ),
            Ok(Err(error)) => {
                let summary = error.to_string();
                let ordinal = failure_ordinal(&error);
                let (replayable, abandoned) = match &error {
                    ContentError::Session(SessionError::ReconnectFailure {
                        replayable_requests,
                        abandoned_requests,
                        ..
                    }) => (
                        u64::try_from(*replayable_requests).unwrap_or(u64::MAX),
                        u64::try_from(*abandoned_requests).unwrap_or(u64::MAX),
                    ),
                    _ => (0, 0),
                };
                record_failure(&entry, ordinal, &summary);
                if declared < RECONNECT_SIZE {
                    // ABI-minor-32 callers have no failure field. Preserve their former non-OK contract rather
                    // than answering a failed reconnect as zero-count success.
                    set_error(summary);
                    return ScStatus::Unsupported;
                }
                (replayable, abandoned, ordinal)
            }
            Err(_) => {
                let summary = "the session did not answer the reconnect";
                record_failure(&entry, session_failure::INTERNAL, summary);
                set_error(summary);
                return ScStatus::Internal;
            }
        };
        let bytes = out.cast::<u8>();
        unsafe {
            std::ptr::write_unaligned(bytes.cast::<u32>(), declared);
            std::ptr::write_unaligned(bytes.add(4).cast::<u32>(), 0);
            std::ptr::write_unaligned(bytes.add(8).cast::<u64>(), replayable_requests);
            std::ptr::write_unaligned(bytes.add(16).cast::<u64>(), abandoned_requests);
            if declared >= RECONNECT_SIZE {
                std::ptr::write_unaligned(bytes.add(24).cast::<u64>(), failure);
            }
        };
        ScStatus::Ok
    })
}

/// Copies the last redacted session diagnostic into a caller-owned buffer.
///
/// # Safety
/// `out` must point to `capacity` writable bytes when `capacity` is non-zero.
#[no_mangle]
pub unsafe extern "C" fn sc_session_last_error(
    session: u64,
    out: *mut u8,
    capacity: usize,
    out_length: *mut usize,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("session error length output is null");
            return ScStatus::InvalidArgument;
        }
        unsafe { *out_length = 0 };
        if capacity != 0 && out.is_null() {
            set_error("session error output is null for a non-zero capacity");
            return ScStatus::InvalidArgument;
        }
        let entry = match entry_for(session) {
            Ok(value) => value,
            Err(status) => return status,
        };
        let text = match entry.last_error.lock() {
            Ok(slot) => slot.clone(),
            Err(_) => {
                set_error("session diagnostic slot is poisoned");
                return ScStatus::Internal;
            }
        };
        let Some(text) = text else {
            return ScStatus::NoEvent;
        };
        let bytes = text.as_bytes();
        if bytes.len() > capacity {
            unsafe { *out_length = bytes.len() };
            set_error("session error buffer is too small");
            return ScStatus::BufferTooSmall;
        }
        if !bytes.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
        }
        unsafe { *out_length = bytes.len() };
        ScStatus::Ok
    })
}

/// Releases a session handle. Repeating release reports an invalid handle.
///
/// # Safety
/// The session token is an opaque registry token validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_session_release(session: u64) -> ScStatus {
    catch_abi(|| {
        let removed = match lock(sessions(), "session") {
            Ok(mut registry) => registry.remove(&session),
            Err(status) => return status,
        };
        if removed.is_none() {
            return invalid_handle("session");
        }
        ScStatus::Ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{register_engine_for_test, sc_engine_release};
    use sc_content::{
        AuthenticationFailureCause, AuthenticationFailureStage, ContentEngine,
        ContentEngineOptions, SessionCapabilityDescriptor, SessionMetrics, SessionProvider,
    };
    use sc_runtime::EventBus;
    use std::time::{Duration, Instant};

    #[test]
    fn every_reconnect_cause_has_one_stable_failure_ordinal() {
        let cases = [
            (
                ReconnectFailureCause::Authentication,
                session_failure::AUTHENTICATION_FAILED,
            ),
            (
                ReconnectFailureCause::SessionExpired,
                session_failure::SESSION_EXPIRED,
            ),
            (ReconnectFailureCause::Transport, session_failure::NETWORK),
            (
                ReconnectFailureCause::ProtocolAdapter,
                session_failure::PROTOCOL_ADAPTER,
            ),
            (ReconnectFailureCause::Internal, session_failure::INTERNAL),
        ];
        for (cause, expected) in cases {
            let error = ContentError::Session(SessionError::ReconnectFailure {
                cause,
                replayable_requests: 2,
                abandoned_requests: 3,
            });
            assert_eq!(failure_ordinal(&error), expected, "cause {cause:?}");
        }
    }

    #[test]
    fn an_interrupted_logon_is_the_network_class_and_a_refused_token_is_not() {
        // Both arrive as the same `SessionError` variant, and they need opposite answers: a token Steam
        // refused is final until the host obtains a new one, while a connection the CM closed is what the
        // host's one live-candidate retry is for. Reporting the drop as `AUTHENTICATION_FAILED` is what left
        // the device retrying nothing after the CM hung up on the token logon.
        let dropped = ContentError::Session(SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::RemoteClosed,
            result: None,
        });
        assert_eq!(failure_ordinal(&dropped), session_failure::NETWORK);
        assert_eq!(
            failure_ordinal(&ContentError::Session(SessionError::TransportFailure)),
            session_failure::NETWORK,
        );
        assert_eq!(
            failure_ordinal(&ContentError::Session(SessionError::AdapterFailure)),
            session_failure::PROTOCOL_ADAPTER,
        );

        let refused = ContentError::Session(SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(5),
        });
        assert_eq!(
            failure_ordinal(&refused),
            session_failure::AUTHENTICATION_FAILED
        );
        let rate_limited = ContentError::Session(SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(84),
        });
        assert_eq!(
            failure_ordinal(&rate_limited),
            session_failure::RATE_LIMITED
        );
        let try_another_cm = ContentError::Session(SessionError::AuthenticationFailure {
            stage: AuthenticationFailureStage::AccessTokenLogon,
            cause: AuthenticationFailureCause::RemoteResult,
            result: Some(48),
        });
        assert_eq!(failure_ordinal(&try_another_cm), session_failure::NETWORK);
        let malformed_candidate_response =
            ContentError::Session(SessionError::AuthenticationFailure {
                stage: AuthenticationFailureStage::AccessTokenLogon,
                cause: AuthenticationFailureCause::CmTypedMessageNonProtobuf,
                result: None,
            });
        assert_eq!(
            failure_ordinal(&malformed_candidate_response),
            session_failure::PROTOCOL_ADAPTER
        );
        assert_eq!(
            failure_ordinal(&ContentError::Session(SessionError::AdapterFailure)),
            session_failure::PROTOCOL_ADAPTER
        );
        assert_eq!(
            failure_ordinal(&ContentError::Session(SessionError::NotConnected {
                state: ConnectionState::Disconnected,
            })),
            session_failure::NETWORK
        );
    }

    /// A synthetic provider: it publishes the same typed events the real providers do, so the ABI surface
    /// can be verified without a CM connection.
    struct FakeSession {
        state: Mutex<ConnectionState>,
        bus: EventBus<SessionEvent>,
        challenge: bool,
        fail_login: bool,
        password_seen: Mutex<Option<String>>,
        account_id: Mutex<Option<u64>>,
        fail_reconnect: Mutex<bool>,
    }

    impl FakeSession {
        fn new(challenge: bool, fail_login: bool) -> Self {
            Self {
                state: Mutex::new(ConnectionState::Disconnected),
                bus: EventBus::new(16).expect("event bus"),
                challenge,
                fail_login,
                password_seen: Mutex::new(None),
                account_id: Mutex::new(None),
                fail_reconnect: Mutex::new(false),
            }
        }

        fn set_state(&self, state: ConnectionState) {
            *self.state.lock().expect("state") = state;
            let _ = self.bus.publish(SessionEvent::StateChanged(state));
        }

        fn set_account_id(&self, account_id: Option<u64>) {
            *self.account_id.lock().expect("account id") = account_id;
        }

        fn take_password(&self) -> Option<String> {
            self.password_seen.lock().expect("password").take()
        }

        fn fail_reconnect(&self) {
            *self.fail_reconnect.lock().expect("reconnect failure") = true;
        }
    }

    impl SessionProvider for FakeSession {
        fn capabilities(&self) -> SessionCapabilityReport {
            SessionCapabilityReport {
                capabilities: [
                    (SessionCapability::State, true),
                    (SessionCapability::Events, true),
                    (SessionCapability::AccountLogin, true),
                    (SessionCapability::ChallengeResponse, true),
                    (SessionCapability::Logout, true),
                    (SessionCapability::AnonymousLogin, false),
                    (SessionCapability::SessionRestore, true),
                    (SessionCapability::Maintenance, true),
                    (SessionCapability::Reconnect, true),
                ]
                .into_iter()
                .map(|(capability, available)| SessionCapabilityDescriptor {
                    capability,
                    available,
                })
                .collect(),
            }
        }

        fn state(&self) -> ConnectionState {
            *self.state.lock().expect("state")
        }

        fn account_id<'a>(&'a self) -> BoxFuture<'a, Option<u64>> {
            Box::pin(async move { *self.account_id.lock().expect("account id") })
        }

        fn maintain<'a>(
            &'a self,
            policy: AutoReconnectPolicy,
        ) -> BoxFuture<'a, Result<SessionMaintenance, SessionError>> {
            Box::pin(async move {
                if policy == AutoReconnectPolicy::Enabled {
                    self.set_state(ConnectionState::Authenticated);
                    return Ok(SessionMaintenance::Reconnected {
                        replayable_requests: 3,
                        abandoned_requests: 4,
                    });
                }
                self.set_state(ConnectionState::Disconnected);
                Ok(SessionMaintenance::TimedOut)
            })
        }

        fn pump<'a>(&'a self) -> BoxFuture<'a, Result<SessionPump, SessionError>> {
            Box::pin(async move { Ok(SessionPump::Read { messages: 7 }) })
        }

        fn reconnect<'a>(
            &'a self,
        ) -> BoxFuture<'a, Result<sc_content::ReconnectOutcome, SessionError>> {
            Box::pin(async move {
                if *self.fail_reconnect.lock().expect("reconnect failure") {
                    return Err(SessionError::ReconnectFailure {
                        cause: ReconnectFailureCause::ProtocolAdapter,
                        replayable_requests: 5,
                        abandoned_requests: 6,
                    });
                }
                self.set_state(ConnectionState::Authenticated);
                Ok(sc_content::ReconnectOutcome {
                    replayable_requests: 5,
                    abandoned_requests: 6,
                })
            })
        }

        fn metrics(&self) -> Option<SessionMetrics> {
            None
        }

        fn events(&self) -> EventReceiver<SessionEvent> {
            self.bus.subscribe()
        }

        fn login<'a>(&'a self, _request: LoginRequest) -> BoxFuture<'a, Result<(), SessionError>> {
            Box::pin(async move {
                self.set_state(ConnectionState::Authenticating);
                if self.fail_login {
                    self.set_state(ConnectionState::Disconnected);
                    return Err(SessionError::AuthenticationFailure {
                        stage: AuthenticationFailureStage::BeginAuthSession,
                        cause: AuthenticationFailureCause::InvalidInput,
                        result: Some(5),
                    });
                }
                if self.challenge {
                    let _ = self.bus.publish(SessionEvent::AuthenticationChallenge(
                        AuthenticationChallenge::Email {
                            challenge_id: "steam-auth:4242".to_owned(),
                        },
                    ));
                }
                self.set_state(ConnectionState::Authenticated);
                Ok(())
            })
        }

        fn respond_to_challenge<'a>(
            &'a self,
            _response: ChallengeResponse,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            Box::pin(async move {
                self.set_state(ConnectionState::Authenticated);
                Ok(())
            })
        }

        fn logout<'a>(&'a self) -> BoxFuture<'a, Result<(), SessionError>> {
            Box::pin(async move {
                self.set_state(ConnectionState::Disconnected);
                let _ = self.bus.publish(SessionEvent::LoggedOut { revoked: false });
                Ok(())
            })
        }

        fn restore_session<'a>(
            &'a self,
            _account_name: &'a str,
            _token: SecretText,
        ) -> BoxFuture<'a, Result<(), SessionError>> {
            Box::pin(async move {
                self.set_state(ConnectionState::Authenticated);
                Ok(())
            })
        }
    }

    fn options_with(
        provider: Arc<FakeSession>,
        slot: Arc<SlotPasswordProvider>,
    ) -> ContentEngineOptions {
        ContentEngineOptions {
            session_provider: Some(provider as Arc<dyn SessionProvider>),
            account_password_provider: Some(slot as Arc<dyn AccountPasswordProvider>),
            ..ContentEngineOptions::default()
        }
    }

    fn wait_for_kind(session: u64, wanted: u32, timeout: Duration) -> ScSessionEvent {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let mut event = ScSessionEvent {
                struct_size: EVENT_SIZE,
                ..ScSessionEvent::default()
            };
            match unsafe { sc_session_poll_event(session, &mut event, 20) } {
                ScStatus::Ok => {
                    if event.kind == wanted {
                        return event;
                    }
                }
                ScStatus::NoEvent => continue,
                status => panic!("poll returned {status:?}"),
            }
        }
        panic!("event kind {wanted} did not arrive");
    }

    /// A session with nothing retained reports a reading, not a failure, and the buffer rules match the rest
    /// of the family: a null length output, a null buffer with a capacity, and an unknown handle each answer
    /// their own status without writing a byte.
    #[test]
    fn refresh_token_export_validates_its_buffer_and_reports_nothing_retained() {
        use crate::{sc_engine_release, ScStatus};
        let provider = Arc::new(FakeSession::new(false, false));
        let slot = Arc::new(SlotPasswordProvider::new());
        let engine = ContentEngine::new(options_with(Arc::clone(&provider), Arc::clone(&slot)))
            .expect("engine");
        let engine = register_engine_for_test(engine, Arc::clone(&slot)).expect("registered");
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(engine, &mut session) },
            ScStatus::Ok
        );

        // Nothing has logged on, so there is no token to export: a zero length and no bytes written.
        let mut buffer = [0xAA_u8; 32];
        let mut length = 7_usize;
        assert_eq!(
            unsafe {
                sc_session_refresh_token(session, buffer.as_mut_ptr(), buffer.len(), &mut length)
            },
            ScStatus::NoEvent
        );
        assert_eq!(length, 0);
        assert!(buffer.iter().all(|byte| *byte == 0xAA));

        // The buffer rules, and the handle rule, are the family's own.
        assert_eq!(
            unsafe {
                sc_session_refresh_token(session, std::ptr::null_mut(), 0, std::ptr::null_mut())
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_session_refresh_token(session, std::ptr::null_mut(), 8, &mut length) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_session_refresh_token(u64::MAX, buffer.as_mut_ptr(), buffer.len(), &mut length)
            },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_session_release(session) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    /// The account id is a plain `u64` identity: a signed-in value round-trips unchanged, nobody signed in
    /// answers zero rather than an absent reading, and the family's own null-pointer and handle rules hold.
    #[test]
    fn account_id_reports_the_signed_in_account_and_zero_when_nobody_is() {
        use crate::{sc_engine_release, ScStatus};
        // A synthetic SteamID64: an arbitrary numeric identity, never a real account and never a credential.
        const SYNTHETIC_ACCOUNT_ID: u64 = 76_561_197_000_000_001;
        let provider = Arc::new(FakeSession::new(false, false));
        let slot = Arc::new(SlotPasswordProvider::new());
        let engine = ContentEngine::new(options_with(Arc::clone(&provider), Arc::clone(&slot)))
            .expect("engine");
        let engine = register_engine_for_test(engine, Arc::clone(&slot)).expect("registered");
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(engine, &mut session) },
            ScStatus::Ok
        );

        // No account is signed in: the call answers zero, never an absent reading.
        let mut account_id = u64::MAX;
        assert_eq!(
            unsafe { sc_session_account_id(session, &mut account_id) },
            ScStatus::Ok
        );
        assert_eq!(account_id, 0);

        // A signed-in identifier round-trips unchanged.
        provider.set_account_id(Some(SYNTHETIC_ACCOUNT_ID));
        assert_eq!(
            unsafe { sc_session_account_id(session, &mut account_id) },
            ScStatus::Ok
        );
        assert_eq!(account_id, SYNTHETIC_ACCOUNT_ID);

        // A null out-pointer is refused, and an unknown handle is refused before any write, so the caller's
        // storage keeps the last value rather than a partial one.
        assert_eq!(
            unsafe { sc_session_account_id(session, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_session_account_id(u64::MAX, &mut account_id) },
            ScStatus::InvalidHandle
        );
        assert_eq!(account_id, SYNTHETIC_ACCOUNT_ID);

        assert_eq!(unsafe { sc_session_release(session) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn a_session_requires_a_provider_and_dies_with_its_engine() {
        let engine = ContentEngine::new(ContentEngineOptions::default()).expect("engine");
        let token = register_engine_for_test(engine, Arc::new(SlotPasswordProvider::new()))
            .expect("registered");
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(token, &mut session) },
            ScStatus::Unsupported,
            "an engine without a session provider must not pretend to have one"
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);

        let provider = Arc::new(FakeSession::new(false, false));
        let slot = Arc::new(SlotPasswordProvider::new());
        let engine = ContentEngine::new(options_with(Arc::clone(&provider), Arc::clone(&slot)))
            .expect("engine");
        let token = register_engine_for_test(engine, Arc::clone(&slot)).expect("registered");
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(token, &mut session) },
            ScStatus::Ok
        );

        // A session is a child handle: releasing the engine invalidates it.
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
        let mut state = ScSessionState {
            struct_size: STATE_SIZE,
            ..ScSessionState::default()
        };
        assert_eq!(
            unsafe { sc_session_get_state(session, &mut state) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe { sc_session_release(session) },
            ScStatus::InvalidHandle
        );
    }

    #[test]
    fn account_logon_challenge_and_logout_run_through_the_abi() {
        let provider = Arc::new(FakeSession::new(true, false));
        let slot = Arc::new(SlotPasswordProvider::new());
        let engine = ContentEngine::new(options_with(Arc::clone(&provider), Arc::clone(&slot)))
            .expect("engine");
        let token = register_engine_for_test(engine, Arc::clone(&slot)).expect("registered");
        // An engine that does have a provider reports the session family through the frame query.
        let mut info = crate::ScEngineInfo {
            struct_size: std::mem::size_of::<crate::ScEngineInfo>() as u32,
            ..crate::ScEngineInfo::default()
        };
        assert_eq!(
            unsafe { crate::sc_engine_get_info(token, &mut info) },
            ScStatus::Ok
        );
        assert_eq!(
            info.capabilities & crate::capability::SESSION,
            crate::capability::SESSION,
            "an engine with a provider must advertise the session family"
        );
        // A session alone is not a content plane and not a Workshop provider: the two session-backed
        // families must stay clear until their own provider is installed.
        assert_eq!(info.capabilities & crate::capability::RESOLUTION, 0);
        assert_eq!(info.capabilities & crate::capability::WORKSHOP, 0);
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(token, &mut session) },
            ScStatus::Ok
        );

        let mut capabilities = ScSessionCapabilities {
            struct_size: CAPABILITIES_SIZE,
            ..ScSessionCapabilities::default()
        };
        assert_eq!(
            unsafe { sc_session_get_capabilities(session, &mut capabilities) },
            ScStatus::Ok
        );
        assert_eq!(
            capabilities.available & session_capability::ACCOUNT_LOGIN,
            session_capability::ACCOUNT_LOGIN
        );
        assert_eq!(
            capabilities.available & session_capability::ANONYMOUS_LOGIN,
            0,
            "an unavailable operation must not appear in the mask"
        );
        assert_eq!(capabilities.known, KNOWN_CAPABILITIES);

        let account = b"test-account";
        let password = b"canary-password-value";
        assert_eq!(
            unsafe {
                sc_session_begin_account_logon(
                    session,
                    account.as_ptr(),
                    account.len(),
                    password.as_ptr(),
                    password.len(),
                )
            },
            ScStatus::Ok
        );

        let challenge_event = wait_for_kind(
            session,
            session_event_kind::AUTHENTICATION_CHALLENGE,
            Duration::from_secs(5),
        );
        assert_eq!(challenge_event.value, u64::from(challenge_kind::EMAIL));

        let mut challenge = ScSessionChallenge {
            struct_size: CHALLENGE_SIZE,
            ..ScSessionChallenge::default()
        };
        assert_eq!(
            unsafe { sc_session_get_challenge(session, &mut challenge) },
            ScStatus::Ok
        );
        assert_eq!(challenge.kind, challenge_kind::EMAIL);
        assert!(challenge.id_length > 0);
        let mut id = vec![0_u8; challenge.id_length as usize];
        let mut id_length = 0_usize;
        assert_eq!(
            unsafe {
                sc_session_challenge_text(
                    session,
                    challenge_field::ID,
                    id.as_mut_ptr(),
                    id.len(),
                    &mut id_length,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(&id[..id_length], b"steam-auth:4242");
        let mut uri_length = 0_usize;
        assert_eq!(
            unsafe {
                sc_session_challenge_text(
                    session,
                    challenge_field::QR_URI,
                    std::ptr::null_mut(),
                    0,
                    &mut uri_length,
                )
            },
            ScStatus::NoEvent,
            "an email challenge carries no QR URI"
        );

        wait_for_kind(
            session,
            session_event_kind::STATE_CHANGED,
            Duration::from_secs(5),
        );

        let answer = b"ABCDE";
        assert_eq!(
            unsafe {
                sc_session_respond_to_challenge(
                    session,
                    id.as_ptr(),
                    id_length,
                    answer.as_ptr(),
                    answer.len(),
                )
            },
            ScStatus::Ok
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = ScSessionState {
            struct_size: STATE_SIZE,
            ..ScSessionState::default()
        };
        loop {
            if unsafe { sc_session_get_state(session, &mut state) } == ScStatus::Ok
                && state.state == state_ordinal(ConnectionState::Authenticated)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the session never became authenticated"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        assert_eq!(unsafe { sc_session_logout(session) }, ScStatus::Ok);
        wait_for_kind(
            session,
            session_event_kind::LOGGED_OUT,
            Duration::from_secs(5),
        );

        assert_eq!(unsafe { sc_session_release(session) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_session_release(session) },
            ScStatus::InvalidHandle
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    #[test]
    fn a_failed_logon_is_typed_and_never_carries_the_password() {
        let provider = Arc::new(FakeSession::new(false, true));
        let slot = Arc::new(SlotPasswordProvider::new());
        let engine = ContentEngine::new(options_with(Arc::clone(&provider), Arc::clone(&slot)))
            .expect("engine");
        let token = register_engine_for_test(engine, Arc::clone(&slot)).expect("registered");
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(token, &mut session) },
            ScStatus::Ok
        );

        let password = b"CANARY-PASSWORD-MARKER";
        let account = b"test-account";
        assert_eq!(
            unsafe {
                sc_session_begin_account_logon(
                    session,
                    account.as_ptr(),
                    account.len(),
                    password.as_ptr(),
                    password.len(),
                )
            },
            ScStatus::Ok
        );
        let event = wait_for_kind(
            session,
            session_event_kind::COMMAND_FAILED,
            Duration::from_secs(5),
        );
        assert_eq!(event.value, session_failure::AUTHENTICATION_FAILED);

        let mut buffer = vec![0_u8; 256];
        let mut length = 0_usize;
        assert_eq!(
            unsafe {
                sc_session_last_error(session, buffer.as_mut_ptr(), buffer.len(), &mut length)
            },
            ScStatus::Ok
        );
        let text = std::str::from_utf8(&buffer[..length]).expect("utf8");
        assert!(!text.is_empty());
        assert!(
            !text.contains("CANARY-PASSWORD-MARKER"),
            "a session diagnostic carried the password: {text}"
        );
        assert_eq!(unsafe { sc_session_release(session) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    #[test]
    fn the_password_slot_hands_the_secret_over_exactly_once() {
        let slot = SlotPasswordProvider::new();
        slot.place(SecretText::new("one-shot-secret".to_owned()))
            .expect("placed");
        let taken = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async { slot.password("account").await });
        assert!(taken.is_ok(), "the first request must receive the password");
        let second = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async { slot.password("account").await });
        assert!(
            second.is_err(),
            "a consumed password must not be handed out twice"
        );
    }

    #[test]
    fn session_structs_reject_a_size_below_the_minimum() {
        let provider = Arc::new(FakeSession::new(false, false));
        let slot = Arc::new(SlotPasswordProvider::new());
        let engine = ContentEngine::new(options_with(Arc::clone(&provider), Arc::clone(&slot)))
            .expect("engine");
        let token = register_engine_for_test(engine, Arc::clone(&slot)).expect("registered");
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(token, &mut session) },
            ScStatus::Ok
        );

        let mut capabilities = ScSessionCapabilities {
            struct_size: 4,
            ..ScSessionCapabilities::default()
        };
        assert_eq!(
            unsafe { sc_session_get_capabilities(session, &mut capabilities) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(capabilities.available, 0);
        let mut state = ScSessionState {
            struct_size: 4,
            ..ScSessionState::default()
        };
        assert_eq!(
            unsafe { sc_session_get_state(session, &mut state) },
            ScStatus::InvalidStructSize
        );
        let mut event = ScSessionEvent {
            struct_size: 4,
            ..ScSessionEvent::default()
        };
        assert_eq!(
            unsafe { sc_session_poll_event(session, &mut event, 0) },
            ScStatus::InvalidStructSize
        );
        let mut challenge = ScSessionChallenge {
            struct_size: 4,
            ..ScSessionChallenge::default()
        };
        assert_eq!(
            unsafe { sc_session_get_challenge(session, &mut challenge) },
            ScStatus::InvalidStructSize
        );
        let mut maintenance = ScSessionMaintenanceResult {
            struct_size: 4,
            ..ScSessionMaintenanceResult::default()
        };
        assert_eq!(
            unsafe { sc_session_maintain(session, 0, &mut maintenance) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(maintenance.step, 0);
        let mut pump = ScSessionPumpResult {
            struct_size: 4,
            ..ScSessionPumpResult::default()
        };
        assert_eq!(
            unsafe { sc_session_pump(session, &mut pump) },
            ScStatus::InvalidStructSize
        );
        let mut reconnect = ScSessionReconnectResult {
            struct_size: 4,
            ..ScSessionReconnectResult::default()
        };
        assert_eq!(
            unsafe { sc_session_reconnect(session, &mut reconnect) },
            ScStatus::InvalidStructSize
        );

        assert_eq!(unsafe { sc_session_release(session) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
        let _ = provider.take_password();
    }

    #[test]
    fn host_scheduled_maintenance_pump_and_reconnect_run_through_the_abi() {
        let provider = Arc::new(FakeSession::new(false, false));
        let slot = Arc::new(SlotPasswordProvider::new());
        let engine = ContentEngine::new(options_with(Arc::clone(&provider), Arc::clone(&slot)))
            .expect("engine");
        let token = register_engine_for_test(engine, Arc::clone(&slot)).expect("registered");
        let mut session = 0_u64;
        assert_eq!(
            unsafe { sc_session_create(token, &mut session) },
            ScStatus::Ok
        );

        // The capability mask advertised both operations before the calls existed, which is the defect this
        // test pins: a host that negotiates honestly must find a call behind every bit it was offered.
        let mut capabilities = ScSessionCapabilities {
            struct_size: CAPABILITIES_SIZE,
            ..ScSessionCapabilities::default()
        };
        assert_eq!(
            unsafe { sc_session_get_capabilities(session, &mut capabilities) },
            ScStatus::Ok
        );
        assert_eq!(
            capabilities.available & session_capability::MAINTENANCE,
            session_capability::MAINTENANCE
        );
        assert_eq!(
            capabilities.available & session_capability::RECONNECT,
            session_capability::RECONNECT
        );

        // A host that did not opt in to reconnection is told the timeout, and the state it produced came from
        // the provider rather than from this layer.
        provider.set_state(ConnectionState::Authenticated);
        let mut maintenance = ScSessionMaintenanceResult {
            struct_size: MAINTENANCE_SIZE,
            ..ScSessionMaintenanceResult::default()
        };
        assert_eq!(
            unsafe { sc_session_maintain(session, 0, &mut maintenance) },
            ScStatus::Ok
        );
        assert_eq!(maintenance.step, session_maintenance_step::TIMED_OUT);
        assert_eq!(maintenance.replayable_requests, 0);
        assert_eq!(maintenance.service_result_present, 0);

        // Opting in reports what the reconnect abandoned.
        let mut reconnected = ScSessionMaintenanceResult {
            struct_size: MAINTENANCE_SIZE,
            ..ScSessionMaintenanceResult::default()
        };
        assert_eq!(
            unsafe { sc_session_maintain(session, 1, &mut reconnected) },
            ScStatus::Ok
        );
        assert_eq!(reconnected.step, session_maintenance_step::RECONNECTED);
        assert_eq!(reconnected.replayable_requests, 3);
        assert_eq!(reconnected.abandoned_requests, 4);

        // A drain reports what it read, and an idle link would report the idle outcome.
        let mut pump = ScSessionPumpResult {
            struct_size: PUMP_SIZE,
            ..ScSessionPumpResult::default()
        };
        assert_eq!(unsafe { sc_session_pump(session, &mut pump) }, ScStatus::Ok);
        assert_eq!(pump.outcome, session_pump_outcome::READ);
        assert_eq!(pump.messages, 7);

        // A direct reconnect reports the same disposition the maintenance path did.
        let mut reconnect = ScSessionReconnectResult {
            struct_size: RECONNECT_SIZE,
            ..ScSessionReconnectResult::default()
        };
        assert_eq!(
            unsafe { sc_session_reconnect(session, &mut reconnect) },
            ScStatus::Ok
        );
        assert_eq!(reconnect.replayable_requests, 5);
        assert_eq!(reconnect.abandoned_requests, 6);
        assert_eq!(reconnect.failure_ordinal, session_failure::NONE);

        #[repr(C)]
        struct ReconnectPrefixWithCanary {
            struct_size: u32,
            reserved: u32,
            replayable_requests: u64,
            abandoned_requests: u64,
            canary: u64,
        }
        let mut old_caller = ReconnectPrefixWithCanary {
            struct_size: RECONNECT_PREFIX_SIZE,
            reserved: u32::MAX,
            replayable_requests: 0,
            abandoned_requests: 0,
            canary: 0xA5A5_A5A5_A5A5_A5A5,
        };
        assert_eq!(
            unsafe {
                sc_session_reconnect(
                    session,
                    (&mut old_caller as *mut ReconnectPrefixWithCanary)
                        .cast::<ScSessionReconnectResult>(),
                )
            },
            ScStatus::Ok
        );
        assert_eq!(old_caller.replayable_requests, 5);
        assert_eq!(old_caller.abandoned_requests, 6);
        assert_eq!(old_caller.canary, 0xA5A5_A5A5_A5A5_A5A5);

        // A direct synchronous failure is data, not an untyped status: it uses the same stable failure family
        // as COMMAND_FAILED and records that event/diagnostic on this session.
        provider.fail_reconnect();
        let mut failed = ScSessionReconnectResult {
            struct_size: RECONNECT_SIZE,
            ..ScSessionReconnectResult::default()
        };
        assert_eq!(
            unsafe { sc_session_reconnect(session, &mut failed) },
            ScStatus::Ok
        );
        assert_eq!(failed.replayable_requests, 5);
        assert_eq!(failed.abandoned_requests, 6);
        assert_eq!(failed.failure_ordinal, session_failure::PROTOCOL_ADAPTER);
        let legacy_failure = unsafe {
            sc_session_reconnect(
                session,
                (&mut old_caller as *mut ReconnectPrefixWithCanary)
                    .cast::<ScSessionReconnectResult>(),
            )
        };
        assert_eq!(legacy_failure, ScStatus::Unsupported);
        assert_eq!(old_caller.canary, 0xA5A5_A5A5_A5A5_A5A5);
        let event = wait_for_kind(
            session,
            session_event_kind::COMMAND_FAILED,
            Duration::from_secs(1),
        );
        assert_eq!(event.value, session_failure::PROTOCOL_ADAPTER);

        assert_eq!(unsafe { sc_session_release(session) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
        let _ = provider.take_password();
    }
}
