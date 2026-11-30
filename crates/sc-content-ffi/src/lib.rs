//! Preview C ABI for the proven runtime lifecycle and task-handle seam.
//!
//! The ABI intentionally exposes only behavior that exists in the Rust API.  Handles are opaque
//! numeric registry tokens rather than Rust pointers, so double release and stale-token use can be
//! reported without dereferencing arbitrary caller memory.  The registry is process-local; durable
//! download state remains in `sc-storage` and is never represented by a native handle.

mod download;
mod manifest_files;
mod player;
mod session;
mod workshop;

pub use player::{
    player_profile_field, sc_player_playtime_read, sc_player_profile_field_read,
    sc_player_profile_text_copy, sc_player_profiles_count, sc_player_profiles_open,
    sc_player_profiles_release, ScPlayerFieldValue, ScPlayerPlaytimeRow,
};

pub use workshop::{
    sc_workshop_author_items, sc_workshop_capabilities, sc_workshop_comments, sc_workshop_details,
    sc_workshop_details_in_app, sc_workshop_details_many, sc_workshop_details_many_in_app,
    sc_workshop_field_read, sc_workshop_page_comment_field_read,
    sc_workshop_page_comment_text_copy, sc_workshop_page_field_read, sc_workshop_page_release,
    sc_workshop_page_size, sc_workshop_page_state, sc_workshop_page_text_copy,
    sc_workshop_personal_items, sc_workshop_result_release, sc_workshop_search,
    sc_workshop_set_favorited, sc_workshop_set_subscribed, sc_workshop_text_copy,
    workshop_authorization, workshop_capability, workshop_comment_field, workshop_comment_sort,
    workshop_content_type, workshop_details_status, workshop_field, workshop_item_field,
    workshop_personal_list, workshop_personal_sort, workshop_sort, workshop_source,
    workshop_text_field, workshop_trend_window, workshop_visibility, ScWorkshopAuthorRequest,
    ScWorkshopCapabilityReport, ScWorkshopCommentsRequest, ScWorkshopDetailsResult,
    ScWorkshopField, ScWorkshopFieldValue, ScWorkshopInteractionRequest,
    ScWorkshopInteractionState, ScWorkshopPersonalRequest, ScWorkshopSearchPage,
    ScWorkshopSearchRequest, ScWorkshopSearchTag,
};

pub use download::{
    sc_download_start, sc_task_get_status, sc_task_last_error, sc_task_poll_event, task_event_kind,
    task_failure, task_state, ScDownloadRequest, ScTaskStatus,
};
pub use session::{
    challenge_field, challenge_kind, sc_session_begin_account_logon,
    sc_session_begin_anonymous_logon, sc_session_challenge_text, sc_session_create,
    sc_session_get_capabilities, sc_session_get_challenge, sc_session_get_state,
    sc_session_last_error, sc_session_logout, sc_session_poll_event, sc_session_refresh_token,
    sc_session_release, sc_session_respond_to_challenge, sc_session_restore, session_capability,
    session_event_kind, session_failure, ScSessionCapabilities, ScSessionChallenge, ScSessionEvent,
    ScSessionState,
};

use sc_content::{ContentEngine, SessionBootstrap, SessionTransport};
use sc_depot::{chunk_checksum, decode_chunk_auto, DecodeLimits};
use sc_runtime::{EngineOptions, EngineState, EventBusError, EventReceiver, RuntimeEvent};
use sc_types::{ChunkCompression, ChunkId, ManifestChunk};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

const ABI_MAJOR: u16 = 0;
// 21 lets a page row answer `FILE_SIZE` (the same ordinal a
// details read already answered), 22 adds an App-scoped details entry point plus the App field the
// personal request's spare word now carries, 23 lets the resolve request name the App its own details
// read is scoped to, 24 lets the download request name how many chunks one run keeps in flight, and 25 lets a
// search tag say whether it is asked for or excluded, and 26 lets a search name a creation window and a
// language while the trend-window vocabulary becomes a real window, and 27 appends the tag groups an item must
// satisfy (the group list is a size-tolerant tail, so an older caller is read as naming none; the details read
// also fills the two interaction rows a live read left unknown), and 28 exports the host-scheduled session
// maintenance, drain, and reconnect calls the session capability mask already advertised, so a host can keep a
// connection alive and learn when it has gone (three new symbols and three new output structs; no earlier
// signature, struct offset, or ordinal changed; ADR 0035), and 29 lets a host see every confirmation a logon
// challenge allows and select one of them, so an account whose owner approves in the Steam mobile app is no
// longer asked to type a code and an account holder who prefers a code can still ask for one (two new symbols;
// ADR 0036), and 30 appends task snapshot revision, live network rate, and first-content visibility to
// `sc_task_status` while preserving its original 72-byte prefix (ADR 0038). No earlier change in this list
// altered a signature or ordinal (ADR 0024). 32 appends a published-file App/manifest identity hint to the
// Workshop resolve request; the original 16-byte prefix remains accepted (ADR 0026). 33 appends the existing
// per-session failure ordinal to the reconnect result so a synchronous reconnect failure is typed without text
// parsing; its original 24-byte prefix remains accepted. 34 appends the true multi-ID Workshop details call
// and its per-item result record; every earlier single-item entry point and handle remains unchanged. 35 appends
// the App-scoped form of that multi-ID call without changing the unscoped call. 36 appends the optional CDN
// proxy authorization byte span to engine settings; older declared struct sizes remain accepted.
// 40 adds sc_stream_read_ex and append-only foreground/buffer telemetry (ADR 0028).
// 41 appends the Workshop item's SDK-produced content-manifest field ordinal (ADR 0029).
// 42 appends typed download no-progress, abort-timeout, and session-generation-loss outcomes.
// 43 adds explicit retained-task opt-in; legacy engine-owned task retirement remains the default (ADR 0044).
// 44 appends the Workshop resolution stage that distinguishes an in-flight session-generation loss.
// 47 adds explicit depot Range seek and appends cancellation request/byte telemetry.
// ABI minor values remain monotonic when a preview surface is removed.
const ABI_MINOR: u16 = 49;
const ABI_PATCH: u16 = 0;
const PREVIEW_STREAM_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Maximum UTF-8 endpoint text accepted from engine settings before caller memory is read.
const MAX_SETTINGS_TEXT_BYTES: usize = 4 * 1024;
/// Maximum storage-root text accepted from engine settings before caller memory is read.
const MAX_STORAGE_ROOT_BYTES: usize = 16 * 1024;
/// Maximum proxy authorization text accepted before the secret is copied.
const MAX_PROXY_AUTHORIZATION_BYTES: usize = 16 * 1024;
/// Maximum encoded CM candidate list accepted before caller memory is read.
const MAX_CM_CANDIDATE_TOTAL_BYTES: usize = 64 * 1024;
/// Maximum number of non-comment CM candidates accepted from one settings value.
const MAX_CM_CANDIDATE_COUNT: usize = 256;
/// Maximum bytes accepted for one CM candidate line before parsing or allocation.
const MAX_CM_CANDIDATE_LINE_BYTES: usize = 1024;
/// Event capacity a caller gets when it leaves the field zero, matching every binding's own default.
const DEFAULT_EVENT_CAPACITY: u32 = 64;

/// Stable status values returned by every C ABI function.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScStatus {
    Ok = 0,
    NoEvent = 1,
    InvalidArgument = 2,
    InvalidHandle = 3,
    Closed = 4,
    Internal = 5,
    Panic = 6,
    EventOverflow = 7,
    BufferTooSmall = 8,
    InvalidStructSize = 9,
    Unsupported = 10,
}

/// Runtime ABI version.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
    pub reserved: u16,
}

/// Engine creation options. Zero means the documented default.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ScEngineOptions {
    pub event_capacity: u32,
}

/// One event returned by the caller-owned event buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScEvent {
    pub kind: u32,
    pub id: u64,
    pub value: u64,
}

/// Event kinds exposed by the preview ABI.
pub mod event_kind {
    pub const TASK_CREATED: u32 = 1;
    pub const TASK_CANCELLED: u32 = 2;
    pub const TASK_CLOSED: u32 = 3;
    pub const STREAM_CREATED: u32 = 4;
    pub const STREAM_CANCELLED: u32 = 5;
    pub const STREAM_CLOSED: u32 = 6;
    pub const ENGINE_CLOSED: u32 = 7;
}

/// What the ABI itself provides, independent of any engine state (ADR 0024).
pub mod feature {
    /// `sc_chunk_checksum`, `sc_chunk_verify`, and `sc_chunk_decode`.
    pub const CHUNK_PRIMITIVES: u64 = 1 << 0;
    /// Every struct introduced from frame v1 starts with a validated `struct_size`.
    pub const STRUCT_SIZE_VALIDATION: u64 = 1 << 1;
    /// `sc_engine_info` reports the engine's capability mask.
    pub const CAPABILITY_QUERY: u64 = 1 << 2;
}

/// What an engine can actually do (ADR 0024). A bit is set only when the family is implemented *and* the
/// provider or plane behind it is installed on that engine.
pub mod capability {
    pub const TASK_HANDLES: u64 = 1 << 0;
    pub const PREVIEW_STREAM: u64 = 1 << 1;
    /// Set when a session provider is installed on this engine (ADR 0025).
    pub const SESSION: u64 = 1 << 2;
    /// Set when the session-backed content resolver is installed, so this engine can authorize content
    /// (ADR 0026).
    pub const RESOLUTION: u64 = 1 << 3;
    /// Set when a download provider is installed on this engine (ADR 0026).
    pub const DOWNLOAD_CONTROL: u64 = 1 << 4;
    /// Set when the session-backed range-stream plane is installed on this engine (ADR 0028).
    pub const RANGE_STREAM: u64 = 1 << 5;
    /// Set when a Workshop provider is installed on this engine. The read family is complete, so the coarse
    /// bit is no longer withheld while the ABI operation mask is empty (ADR 0029, ADR 0033).
    pub const WORKSHOP: u64 = 1 << 6;
    /// Set when a session-backed player plane is installed (ADR 0032).
    pub const PLAYER: u64 = 1 << 7;
}

const FEATURES: u64 =
    feature::CHUNK_PRIMITIVES | feature::STRUCT_SIZE_VALIDATION | feature::CAPABILITY_QUERY;

const ENGINE_CAPABILITIES: u64 = capability::TASK_HANDLES | capability::PREVIEW_STREAM;

/// One versioned struct reporting the library's and the engine's negotiated state.
///
/// `struct_size` must be set by the caller to `sizeof(sc_engine_info)`. A larger value is accepted and
/// trailing bytes are left untouched; a value below the library's minimum reports
/// `SC_STATUS_INVALID_STRUCT_SIZE`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScEngineInfo {
    pub struct_size: u32,
    pub abi_major: u32,
    pub abi_minor: u32,
    pub engine_state: u32,
    pub features: u64,
    pub capabilities: u64,
    pub reserved0: u64,
    pub reserved1: u64,
}

const MIN_ENGINE_INFO_SIZE: u32 = std::mem::size_of::<ScEngineInfo>() as u32;

/// How the engine should obtain a session. `NONE` leaves the engine without a session provider.
pub mod sc_session_mode {
    pub const NONE: u32 = 0;
    pub const ANONYMOUS: u32 = 1;
    pub const ACCOUNT: u32 = 2;
}

/// Transport used for a bootstrapped session.
pub mod sc_session_transport {
    pub const STEAM3: u32 = 0;
    pub const WEBSOCKET: u32 = 1;
}

/// Versioned engine settings. The caller sets `struct_size` to `sizeof(sc_engine_settings)`.
///
/// A zero numeric field means "library default". `trust_roots_pem` is required whenever `session_mode` is not
/// `NONE`; there is no permissive fallback and no plaintext fallback.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ScEngineSettings {
    pub struct_size: u32,
    pub event_capacity: u32,
    pub trust_roots_pem: *const u8,
    pub trust_roots_length: usize,
    pub session_mode: u32,
    pub transport: u32,
    pub protocol_version: u32,
    pub connect_attempts: u32,
    pub connect_timeout_ms: u32,
    pub read_timeout_ms: u32,
    pub write_timeout_ms: u32,
    pub handshake_timeout_ms: u32,
    pub reserved0: u32,
    pub reserved1: u32,
    /// Newline-separated `host:port` CM endpoints. A non-empty list skips discovery entirely.
    ///
    /// Appended after this struct's first release, so a caller compiled against the earlier layout keeps
    /// working: its smaller `struct_size` means these fields are absent and discovery is used instead.
    pub cm_candidates: *const u8,
    pub cm_candidates_length: usize,
    /// Storage root for the Rust-owned data plane, as UTF-8. Empty leaves the engine without a data plane.
    pub storage_root: *const u8,
    pub storage_root_length: usize,
    /// Optional proxy for CDN requests, as UTF-8. Legacy `host:port` means HTTP; URI forms accept
    /// `http://`, `https://`, `socks://`, and `socks5://`.
    pub cdn_proxy: *const u8,
    pub cdn_proxy_length: usize,
    /// Optional proxy for the CM transport, with the same UTF-8 forms as `cdn_proxy`.
    ///
    /// Appended after the CDN proxy pair, so a caller built against that layout still gets its candidates,
    /// storage root, and CDN proxy: each appended group is read only when the declared size covers it.
    pub cm_proxy: *const u8,
    pub cm_proxy_length: usize,
    /// Optional `Proxy-Authorization` value for an HTTP(S) CM proxy, as UTF-8; rejected for SOCKS.
    ///
    /// A host-supplied route credential. It is written to exactly one header and never echoed in a status,
    /// diagnostic, or error message; it is not a Steam credential and never leaves the engine.
    pub cm_proxy_authorization: *const u8,
    pub cm_proxy_authorization_length: usize,
    /// Host-owned device seed, as raw bytes.
    ///
    /// Appended after the CM proxy group, so a caller from that layout keeps every field it knew about. The
    /// seed is not a credential: it is the stable input the `machine_id` Steam's logons carry is derived from
    /// (ADR 0010 makes the host the owner of device identity), and it never appears in a status, diagnostic, or
    /// log. An empty seed leaves the engine without a device identity, which is what earlier layouts did.
    pub device_seed: *const u8,
    pub device_seed_length: usize,
    /// Optional `Proxy-Authorization` value for the CDN proxy, as UTF-8.
    pub cdn_proxy_authorization: *const u8,
    pub cdn_proxy_authorization_length: usize,
}

/// The first release of the settings struct, kept so its prefix can be read for every accepted size.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ScEngineSettingsPrefix {
    struct_size: u32,
    event_capacity: u32,
    trust_roots_pem: *const u8,
    trust_roots_length: usize,
    session_mode: u32,
    transport: u32,
    protocol_version: u32,
    connect_attempts: u32,
    connect_timeout_ms: u32,
    read_timeout_ms: u32,
    write_timeout_ms: u32,
    handshake_timeout_ms: u32,
    reserved0: u32,
    reserved1: u32,
}

/// Smallest accepted settings struct: the first release, without the appended candidate list.
const MIN_ENGINE_SETTINGS_SIZE: u32 = std::mem::size_of::<ScEngineSettingsPrefix>() as u32;
/// Offset of `cm_candidates` inside the current struct.
const CM_CANDIDATES_OFFSET: usize = MIN_ENGINE_SETTINGS_SIZE as usize;
/// Offset of `cm_candidates_length` inside the current struct.
const CM_CANDIDATES_LENGTH_OFFSET: usize = CM_CANDIDATES_OFFSET + std::mem::size_of::<*const u8>();
/// Offset of `storage_root` inside the current struct.
const STORAGE_ROOT_OFFSET: usize = CM_CANDIDATES_LENGTH_OFFSET + std::mem::size_of::<usize>();
/// Offset of `storage_root_length` inside the current struct.
const STORAGE_ROOT_LENGTH_OFFSET: usize = STORAGE_ROOT_OFFSET + std::mem::size_of::<*const u8>();
/// Offset of `cdn_proxy` inside the current struct.
const CDN_PROXY_OFFSET: usize = STORAGE_ROOT_LENGTH_OFFSET + std::mem::size_of::<usize>();
/// Offset of `cdn_proxy_length` inside the current struct.
const CDN_PROXY_LENGTH_OFFSET: usize = CDN_PROXY_OFFSET + std::mem::size_of::<*const u8>();
/// Offset of `cm_proxy` inside the current struct.
const CM_PROXY_OFFSET: usize = CDN_PROXY_LENGTH_OFFSET + std::mem::size_of::<usize>();
/// Offset of `cm_proxy_length` inside the current struct.
const CM_PROXY_LENGTH_OFFSET: usize = CM_PROXY_OFFSET + std::mem::size_of::<*const u8>();
/// Offset of `cm_proxy_authorization` inside the current struct.
const CM_PROXY_AUTHORIZATION_OFFSET: usize = CM_PROXY_LENGTH_OFFSET + std::mem::size_of::<usize>();
/// Offset of `cm_proxy_authorization_length` inside the current struct.
const CM_PROXY_AUTHORIZATION_LENGTH_OFFSET: usize =
    CM_PROXY_AUTHORIZATION_OFFSET + std::mem::size_of::<*const u8>();
/// Offset of `device_seed` inside the current struct.
const DEVICE_SEED_OFFSET: usize =
    CM_PROXY_AUTHORIZATION_LENGTH_OFFSET + std::mem::size_of::<usize>();
/// Offset of `device_seed_length` inside the current struct.
const DEVICE_SEED_LENGTH_OFFSET: usize = DEVICE_SEED_OFFSET + std::mem::size_of::<*const u8>();
/// Size of the settings struct through the CDN proxy pair: the point where the first appended group ends.
const SETTINGS_SIZE_THROUGH_CDN_PROXY: u32 =
    (CDN_PROXY_LENGTH_OFFSET + std::mem::size_of::<usize>()) as u32;
/// Size of the settings struct through the CM proxy pair: the point where that appended group ends.
const SETTINGS_SIZE_THROUGH_CM_PROXY: u32 =
    (CM_PROXY_AUTHORIZATION_LENGTH_OFFSET + std::mem::size_of::<usize>()) as u32;
/// Size of the settings struct through the device seed pair: the point where this appended group ends.
const SETTINGS_SIZE_THROUGH_DEVICE_SEED: u32 =
    (DEVICE_SEED_LENGTH_OFFSET + std::mem::size_of::<usize>()) as u32;
const CDN_PROXY_AUTHORIZATION_OFFSET: usize = SETTINGS_SIZE_THROUGH_DEVICE_SEED as usize;
const CDN_PROXY_AUTHORIZATION_LENGTH_OFFSET: usize =
    CDN_PROXY_AUTHORIZATION_OFFSET + std::mem::size_of::<*const u8>();
const SETTINGS_SIZE_THROUGH_CDN_PROXY_AUTHORIZATION: u32 =
    (CDN_PROXY_AUTHORIZATION_LENGTH_OFFSET + std::mem::size_of::<usize>()) as u32;

/// Reads one bounded UTF-8 text field from caller memory.
fn read_text(
    pointer: *const u8,
    length: usize,
    max_length: usize,
    label: &str,
) -> Result<String, ScStatus> {
    if length > max_length {
        set_error(format!("{label} exceeds the maximum byte length"));
        return Err(ScStatus::InvalidArgument);
    }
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

/// Parses a newline-separated `host:port` candidate list. Blank lines and `#` comments are skipped.
fn parse_cm_candidates(pointer: *const u8, length: usize) -> Result<Vec<(String, u16)>, ScStatus> {
    if length > MAX_CM_CANDIDATE_TOTAL_BYTES {
        set_error("the CM candidate list exceeds the maximum byte length");
        return Err(ScStatus::InvalidArgument);
    }
    if length == 0 {
        return Ok(Vec::new());
    }
    if pointer.is_null() {
        set_error("CM candidates are null for a non-zero length");
        return Err(ScStatus::InvalidArgument);
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
    let text = match std::str::from_utf8(bytes) {
        Ok(value) => value,
        Err(_) => {
            set_error("the CM candidate list is not valid UTF-8");
            return Err(ScStatus::InvalidArgument);
        }
    };
    let mut entries = Vec::new();
    for line in text.lines() {
        if line.len() > MAX_CM_CANDIDATE_LINE_BYTES {
            set_error("a CM candidate line exceeds the maximum byte length");
            return Err(ScStatus::InvalidArgument);
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if entries.len() == MAX_CM_CANDIDATE_COUNT {
            set_error("the CM candidate list exceeds the maximum entry count");
            return Err(ScStatus::InvalidArgument);
        }
        let Some((host, port)) = line.rsplit_once(':') else {
            set_error("a CM candidate must be written as host:port");
            return Err(ScStatus::InvalidArgument);
        };
        let host = host.trim().trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            set_error("a CM candidate has an empty host");
            return Err(ScStatus::InvalidArgument);
        }
        let port: u16 = match port.trim().parse() {
            Ok(value) => value,
            Err(_) => {
                set_error("a CM candidate port is not a number");
                return Err(ScStatus::InvalidArgument);
            }
        };
        if port == 0 {
            set_error("a CM candidate port must not be zero");
            return Err(ScStatus::InvalidArgument);
        }
        entries.push((host.to_owned(), port));
    }
    Ok(entries)
}

/// Parses one proxy text field without changing its existing C ABI layout.
///
/// Legacy `host:port` selects HTTP. URI input accepts only `http://`, `https://`, `socks://`, and
/// `socks5://`; credentials and URL tails remain invalid.
fn parse_proxy_endpoint(
    endpoint: &str,
    label: &str,
) -> Result<(sc_content::ProxyScheme, String, u16), ScStatus> {
    let proxy = sc_content::ProxyEndpoint::parse(endpoint).map_err(|_| {
        set_error(format!("the {label} endpoint is not usable"));
        ScStatus::InvalidArgument
    })?;
    Ok((proxy.scheme(), proxy.host().to_owned(), proxy.port()))
}

fn validate_proxy_authorization(
    scheme: sc_content::ProxyScheme,
    has_authorization: bool,
    label: &str,
) -> Result<(), ScStatus> {
    if scheme == sc_content::ProxyScheme::Socks5 && has_authorization {
        set_error(format!("{label} authorization is not supported for SOCKS5"));
        return Err(ScStatus::InvalidArgument);
    }
    Ok(())
}

/// Parses an optional CM proxy and its optional authorization.
///
/// An empty endpoint means "no proxy"; an authorization without an endpoint is a caller error rather than a
/// silently ignored credential.
fn parse_proxy(
    endpoint: &str,
    authorization: &str,
) -> Result<Option<sc_content::ProxyEndpoint>, ScStatus> {
    let endpoint = endpoint.trim();
    if endpoint.is_empty() {
        if !authorization.is_empty() {
            set_error("a CM proxy authorization needs a CM proxy endpoint");
            return Err(ScStatus::InvalidArgument);
        }
        return Ok(None);
    }
    let mut proxy = sc_content::ProxyEndpoint::parse(endpoint).map_err(|_| {
        set_error("the CM proxy endpoint is not usable");
        ScStatus::InvalidArgument
    })?;
    validate_proxy_authorization(proxy.scheme(), !authorization.is_empty(), "CM proxy")?;
    if !authorization.is_empty() {
        proxy = proxy
            .with_authorization(authorization.to_owned())
            .map_err(|_| {
                // The value is never echoed: the caller supplied it and knows what it sent.
                set_error("the CM proxy authorization value is not usable");
                ScStatus::InvalidArgument
            })?;
    }
    Ok(Some(proxy))
}

/// A bootstrap parsed from caller settings, or `None` when the engine should own no session.
fn bootstrap_from_settings(
    settings: &ScEngineSettingsPrefix,
    candidates: Vec<(String, u16)>,
    trust_roots_pem: Vec<u8>,
    cm_proxy: Option<sc_content::ProxyEndpoint>,
) -> Result<Option<SessionBootstrap>, ScStatus> {
    match settings.session_mode {
        sc_session_mode::NONE => Ok(None),
        sc_session_mode::ANONYMOUS | sc_session_mode::ACCOUNT => {
            let transport = match settings.transport {
                sc_session_transport::STEAM3 => SessionTransport::Steam3,
                sc_session_transport::WEBSOCKET => SessionTransport::WebSocket,
                _ => {
                    set_error("unknown session transport");
                    return Err(ScStatus::InvalidArgument);
                }
            };
            let defaults = SessionBootstrap::default();
            let millis = |value: u32, fallback: std::time::Duration| {
                if value == 0 {
                    fallback
                } else {
                    std::time::Duration::from_millis(u64::from(value))
                }
            };
            Ok(Some(SessionBootstrap {
                transport,
                trust_roots_pem,
                protocol_version: if settings.protocol_version == 0 {
                    sc_content::DEFAULT_PROTOCOL_VERSION
                } else {
                    settings.protocol_version
                },
                connect_attempts: if settings.connect_attempts == 0 {
                    defaults.connect_attempts
                } else {
                    settings.connect_attempts
                },
                connect_timeout: millis(settings.connect_timeout_ms, defaults.connect_timeout),
                handshake_timeout: millis(
                    settings.handshake_timeout_ms,
                    defaults.handshake_timeout,
                ),
                read_timeout: millis(settings.read_timeout_ms, defaults.read_timeout),
                write_timeout: millis(settings.write_timeout_ms, defaults.write_timeout),
                heartbeat: None,
                candidates,
                cm_proxy,
            }))
        }
        _ => {
            set_error("unknown session mode");
            Err(ScStatus::InvalidArgument)
        }
    }
}

/// Builds the options an engine is created from, including a bootstrapped session when asked for.
/// The host inputs a Rust-owned data plane needs, when the host asked for one.
struct DataPlaneWiring {
    storage_root: String,
    cdn_proxy: Option<(
        sc_content::ProxyScheme,
        String,
        u16,
        Option<sc_content::CdnSecret>,
    )>,
    trust_roots_pem: Vec<u8>,
}

fn build_engine_with_session(
    event_capacity: u32,
    session_mode: u32,
    bootstrap: Option<SessionBootstrap>,
    password_slot: &Arc<session::SlotPasswordProvider>,
    data_plane: Option<DataPlaneWiring>,
    machine_id: Option<Vec<u8>>,
) -> Result<sc_content::BuiltSessionContentEngine, ScStatus> {
    let capacity = usize::try_from(event_capacity).unwrap_or(64);
    let config = sc_content::SessionContentEngineConfig {
        event_capacity: capacity,
        session: bootstrap.map(|bootstrap| {
            let mode = if matches!(session_mode, sc_session_mode::ACCOUNT) {
                sc_content::SessionEngineMode::Account
            } else {
                sc_content::SessionEngineMode::Anonymous
            };
            (mode, bootstrap)
        }),
        account_password_provider: Arc::clone(password_slot)
            as Arc<dyn sc_content::AccountPasswordProvider>,
        machine_id,
        data_plane: data_plane.map(|wiring| sc_content::SessionDataPlaneConfig {
            storage_root: wiring.storage_root,
            trust_roots_pem: wiring.trust_roots_pem,
            cdn_proxy: wiring.cdn_proxy,
        }),
    };
    let runtime = session::runtime()?;
    // The async composition root runs on the library runtime; this synchronous ABI waits only on its channel.
    let (sender, receiver) = std::sync::mpsc::channel();
    runtime.spawn(async move {
        let _ = sender.send(sc_content::build_session_content_engine(config).await);
    });
    match receiver.recv() {
        Ok(Ok(built)) => Ok(built),
        Ok(Err(error)) => {
            set_error(error.to_string());
            match &error {
                sc_content::ContentError::Sdk(inner)
                    if inner.code == sc_types::ErrorCode::InvalidInput =>
                {
                    Err(ScStatus::InvalidArgument)
                }
                sc_content::ContentError::Sdk(inner)
                    if inner.code == sc_types::ErrorCode::AuthenticationRequired =>
                {
                    Err(ScStatus::Unsupported)
                }
                _ => Err(ScStatus::Internal),
            }
        }
        Err(_) => {
            set_error("the session bootstrap task ended without producing an engine");
            Err(ScStatus::Internal)
        }
    }
}

pub(crate) struct EngineEntry {
    pub(crate) engine: ContentEngine,
    pub(crate) password_slot: Arc<session::SlotPasswordProvider>,
    /// Present when the engine holds the session-backed content resolver, so `RESOLUTION` is a real
    /// capability. It is recorded at creation because the resolver is consumed to compose the data plane and
    /// is not reachable from the built engine.
    pub(crate) resolution_plane: bool,
    /// Present when this engine can authorize content, so `RANGE_STREAM` is a real capability.
    pub(crate) stream_plane: Option<Arc<sc_content::SessionContentPlane>>,
    events: Mutex<EventReceiver<RuntimeEvent>>,
    pub(crate) gate: Mutex<()>,
    pub(crate) closed: std::sync::atomic::AtomicBool,
    /// Append-only opt-in: preserve typed download tokens across generation close for bindings that poll them.
    retain_download_tasks_after_close: std::sync::atomic::AtomicBool,
    in_flight: Mutex<usize>,
    in_flight_drained: Condvar,
}

pub(crate) struct EngineOperationLease {
    entry: Arc<EngineEntry>,
}

impl Drop for EngineOperationLease {
    fn drop(&mut self) {
        if let Ok(mut count) = self.entry.in_flight.lock() {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.entry.in_flight_drained.notify_all();
            }
        }
    }
}

pub(crate) fn admit_engine_operation(
    entry: &Arc<EngineEntry>,
) -> Result<EngineOperationLease, ScStatus> {
    let _gate = entry.gate.lock().map_err(|_| {
        set_error("engine lifecycle gate is poisoned");
        ScStatus::Internal
    })?;
    if entry.closed.load(Ordering::Acquire) {
        return Err(ScStatus::Closed);
    }
    let mut count = entry.in_flight.lock().map_err(|_| {
        set_error("engine operation counter is poisoned");
        ScStatus::Internal
    })?;
    *count = count.checked_add(1).ok_or_else(|| {
        set_error("engine operation counter exhausted");
        ScStatus::Internal
    })?;
    Ok(EngineOperationLease {
        entry: Arc::clone(entry),
    })
}

pub(crate) fn clear_engine_resolution_cache(owner: u64) {
    if let Ok(registry) = lock(engines(), "engine") {
        if let Some(entry) = registry.get(&owner) {
            entry.engine.invalidate_session_preparation();
            if let Some(plane) = entry.stream_plane.as_ref() {
                plane.clear_resolution_cache();
            }
        }
    }
}

pub(crate) struct TaskEntry {
    pub(crate) owner: u64,
    pub(crate) handle: sc_runtime::TaskHandle,
    /// Present when this task is a provider-backed download rather than a placeholder handle.
    pub(crate) download: Option<Mutex<download::DownloadState>>,
}

impl TaskEntry {
    fn cancel_and_close(&self) {
        if let Some(download) = &self.download {
            if let Ok(download) = download.lock() {
                download.cancel();
            }
        }
        self.handle.cancel();
        self.handle.close();
    }
}

/// What one stream serves: an in-memory buffer, or a depot-backed range stream over one manifest file.
enum StreamBody {
    Preview { bytes: Vec<u8> },
    Depot(Arc<sc_content::ContentRangeStream>),
}

struct StreamState {
    body: StreamBody,
    closed: bool,
    cancelled: bool,
}

struct StreamEntry {
    owner: Option<u64>,
    state: Mutex<StreamState>,
    /// Process-wide cache admission held only while this stream is open.
    _cache_permit: Mutex<Option<StreamCachePermit>>,
    /// Set by cancel/close without taking `state`, so a host is never blocked behind an in-flight read.
    ///
    /// The same core cancellation control is retained by the stream's chunk source, which is the only way a
    /// read that is already inside a request can notice the decision: a synchronous C ABI read cannot be
    /// interrupted inside one fetch, but it can stop before the next one and before each of its own retries.
    cancelled: sc_content::ContentStreamCancellation,
    closed: Arc<AtomicBool>,
}

/// A versioned request for one depot-backed range stream.
///
/// This is the first release of the struct, so the whole size is required: a caller either knows this family or
/// it does not call it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScStreamRequest {
    pub struct_size: u32,
    pub reserved: u32,
    pub app_id: u64,
    pub depot_id: u64,
    pub manifest_id: u64,
    /// Safe relative path of the manifest file to stream, as UTF-8.
    pub file_path: *const u8,
    pub file_path_length: usize,
    /// Cache capacity in bytes. Zero uses the library default.
    pub cache_capacity_bytes: u64,
    /// Transport retry ceiling per chunk. Zero uses the library default.
    pub retry_limit: u32,
    pub reserved2: u32,
}

impl Default for ScStreamRequest {
    fn default() -> Self {
        Self {
            struct_size: 0,
            reserved: 0,
            app_id: 0,
            depot_id: 0,
            manifest_id: 0,
            file_path: std::ptr::null(),
            file_path_length: 0,
            cache_capacity_bytes: 0,
            retry_limit: 0,
            reserved2: 0,
        }
    }
}

/// Logical byte demand supplied by a player. Android may map media time to these byte values.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScStreamDemand {
    pub struct_size: u32,
    pub reserved: u32,
    pub position: u64,
    pub buffered_bytes: u64,
    pub throughput_bytes_per_second: u64,
    pub bitrate_bits_per_second: u64,
    pub rebuffered: u32,
    pub reserved2: u32,
}

/// Snapshot of the bounded rolling playback buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScStreamBufferSnapshot {
    pub struct_size: u32,
    pub cancelled: u32,
    pub position: u64,
    pub target_bytes: u64,
    pub prefetch_offset: u64,
    pub prefetch_bytes: u64,
    pub generation: u64,
    pub cached_bytes: u64,
    pub contiguous_cached_bytes: u64,
}

/// Bounded cumulative stream outcomes; all duration fields are microseconds.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScStreamTelemetry {
    pub struct_size: u32,
    pub reserved: u32,
    pub fetch_started: u64,
    pub fetch_completed: u64,
    pub fetch_failed: u64,
    pub deduplicated: u64,
    pub foreground_waits: u64,
    pub stale_completions: u64,
    pub fetch_micros: u64,
    pub queue_micros: u64,
    pub lock_micros: u64,
    pub decode_micros: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub cache_evictions: u64,
    pub foreground_fetch_started: u64,
    pub foreground_fetch_completed: u64,
    pub foreground_fetch_failed: u64,
    pub foreground_fetch_micros: u64,
    pub foreground_decode_micros: u64,
    /// Appended in ABI minor 47.
    pub cancelled_requests: u64,
    /// Body bytes received before cancelled request transport shutdown settled; appended in ABI minor 47.
    pub cancelled_bytes: u64,
    /// Foreground reads that reused completed speculative fetches; appended in ABI minor 49.
    pub foreground_reused: u64,
}

/// One coherent extended stream-read result.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScStreamReadResult {
    pub struct_size: u32,
    pub failure: u32,
    pub written: u64,
    pub generation: u64,
    pub cdn_provider: u32,
    pub reserved: u32,
}

pub mod stream_failure {
    pub const NONE: u32 = 0;
    pub const CLOSED: u32 = 1;
    pub const CANCELLED: u32 = 2;
    pub const SESSION_GENERATION_LOST: u32 = 3;
    pub const CDN_CANDIDATES_EXHAUSTED: u32 = 4;
    pub const TRANSPORT_CONNECT: u32 = 5;
    pub const TRANSPORT_TLS: u32 = 6;
    pub const TRANSPORT_BODY: u32 = 7;
    pub const CONTENT_CORRUPTED: u32 = 8;
    pub const INVALID_RANGE: u32 = 9;
    pub const INTERNAL: u32 = 10;
}

pub mod cdn_provider {
    pub const UNKNOWN: u32 = 0;
    pub const VALVE: u32 = 1;
    pub const STEAMCHINA: u32 = 2;
    pub const HUAWEI_CLOUD: u32 = 3;
    pub const BAISHAN_CLOUD: u32 = 4;
    pub const TENCENT_CLOUD: u32 = 5;
    pub const ALIBABA_CLOUD: u32 = 6;
    pub const NETEASE_CLOUD: u32 = 7;
    pub const CHINANETCENTER: u32 = 8;
    pub const FASTLY: u32 = 9;
    pub const EDGECAST: u32 = 10;
    pub const OTHER: u32 = 11;
    pub const SINA_CLOUD: u32 = 12;
}

/// Default read-through cache for a host that does not size one.
const DEFAULT_STREAM_CACHE_BYTES: u64 = 16 * 1024 * 1024;
/// Hard ceiling for one stream cache, including explicit host requests. Keep room for two streams
/// inside the process-wide 128 MiB reservation while allowing a 64 MiB playback window plus headroom.
const MAX_STREAM_CACHE_BYTES: u64 = 96 * 1024 * 1024;
/// Process-wide ceiling reserved by all open depot stream caches.
const MAX_PROCESS_STREAM_CACHE_BYTES: u64 = 128 * 1024 * 1024;
/// Default per-chunk transport retry ceiling for a host that does not set one.
const DEFAULT_STREAM_RETRY_LIMIT: u32 = 3;

static RESERVED_STREAM_CACHE_BYTES: AtomicU64 = AtomicU64::new(0);

struct StreamCachePermit(u64);

impl StreamCachePermit {
    fn acquire(bytes: u64) -> Result<Self, ScStatus> {
        if bytes > MAX_STREAM_CACHE_BYTES {
            set_error("stream cache capacity exceeds the per-stream ceiling");
            return Err(ScStatus::InvalidArgument);
        }
        RESERVED_STREAM_CACHE_BYTES
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |reserved| {
                reserved
                    .checked_add(bytes)
                    .filter(|total| *total <= MAX_PROCESS_STREAM_CACHE_BYTES)
            })
            .map_err(|_| {
                set_error("process-wide stream cache capacity is exhausted");
                ScStatus::Internal
            })?;
        Ok(Self(bytes))
    }
}

impl Drop for StreamCachePermit {
    fn drop(&mut self) {
        RESERVED_STREAM_CACHE_BYTES.fetch_sub(self.0, Ordering::AcqRel);
    }
}

static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);
static ENGINES: OnceLock<Mutex<HashMap<u64, Arc<EngineEntry>>>> = OnceLock::new();
static TASKS: OnceLock<Mutex<HashMap<u64, Arc<TaskEntry>>>> = OnceLock::new();
static STREAMS: OnceLock<Mutex<HashMap<u64, Arc<StreamEntry>>>> = OnceLock::new();
thread_local! {
    static LAST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(crate) fn engines() -> &'static Mutex<HashMap<u64, Arc<EngineEntry>>> {
    ENGINES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn tasks() -> &'static Mutex<HashMap<u64, Arc<TaskEntry>>> {
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn streams() -> &'static Mutex<HashMap<u64, Arc<StreamEntry>>> {
    STREAMS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn next_handle() -> Result<u64, ScStatus> {
    NEXT_HANDLE
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value.checked_add(1)
        })
        .map_err(|_| {
            set_error("native handle counter exhausted");
            ScStatus::Internal
        })
}

pub(crate) fn set_error(message: impl Into<String>) {
    LAST_ERROR.with(|error| *error.borrow_mut() = Some(message.into()));
}

fn clear_error() {
    LAST_ERROR.with(|error| *error.borrow_mut() = None);
}

pub(crate) fn invalid_handle(kind: &str) -> ScStatus {
    set_error(format!("invalid {kind} handle"));
    ScStatus::InvalidHandle
}

/// The coarse ABI status for a content failure, taken from the error's own typed family.
///
/// The frame's status set is smaller than `ErrorCode`, so this is the honest coarsening: caller input is
/// `InvalidArgument`, a closed or cancelled operation is `Closed`, and a service/content family the frame cannot
/// express stays `Internal`. `sc_last_error_message` still carries the failing stage's own text.
pub(crate) fn status_for_content_error(error: &sc_content::ContentError) -> ScStatus {
    match error {
        sc_content::ContentError::Sdk(inner) => match inner.code {
            sc_types::ErrorCode::InvalidInput => ScStatus::InvalidArgument,
            sc_types::ErrorCode::Cancelled => ScStatus::Closed,
            _ => ScStatus::Internal,
        },
        sc_content::ContentError::Closed | sc_content::ContentError::Cancelled => ScStatus::Closed,
        _ => ScStatus::Internal,
    }
}

pub(crate) fn lock<'a, T>(
    value: &'a Mutex<T>,
    name: &str,
) -> Result<std::sync::MutexGuard<'a, T>, ScStatus> {
    value.lock().map_err(|_| {
        set_error(format!("{name} registry is poisoned"));
        ScStatus::Internal
    })
}

pub(crate) fn catch_abi(function: impl FnOnce() -> ScStatus + std::panic::UnwindSafe) -> ScStatus {
    clear_error();
    catch_abi_preserving_error(function)
}

fn catch_abi_preserving_error(
    function: impl FnOnce() -> ScStatus + std::panic::UnwindSafe,
) -> ScStatus {
    match std::panic::catch_unwind(function) {
        Ok(status) => status,
        Err(_) => {
            set_error("Rust panic was contained at the C ABI boundary");
            ScStatus::Panic
        }
    }
}

fn engine_status(entry: &EngineEntry) -> ScStatus {
    match entry.engine.state() {
        EngineState::Closed | EngineState::Closing => ScStatus::Closed,
        EngineState::Created | EngineState::Running => ScStatus::InvalidArgument,
    }
}

fn close_entry(owner: u64, entry: &Arc<EngineEntry>) -> ScStatus {
    let _gate = match entry.gate.lock() {
        Ok(value) => value,
        Err(_) => {
            set_error("engine lifecycle gate is poisoned");
            return ScStatus::Internal;
        }
    };
    entry.closed.store(true, Ordering::Release);
    let retain_download_tasks = entry
        .retain_download_tasks_after_close
        .load(Ordering::Acquire);
    let task_status = match lock(tasks(), "task") {
        Ok(mut registry) => {
            let owned: Vec<u64> = registry
                .iter()
                .filter_map(|(handle, task)| (task.owner == owner).then_some(*handle))
                .collect();
            if retain_download_tasks {
                // Fence the binding-visible result before engine.close cancels runtime children. Otherwise the
                // provider's cooperative cancellation can win the race and erase SESSION_GENERATION_LOST.
                for handle in owned {
                    let Some(task) = registry.get(&handle) else {
                        continue;
                    };
                    if let Some(download) = &task.download {
                        match download.lock() {
                            Ok(mut download) => download.fail_session_generation_lost(),
                            Err(_) => {
                                set_error("task state is poisoned");
                                return ScStatus::Internal;
                            }
                        }
                    } else if let Some(task) = registry.remove(&handle) {
                        task.cancel_and_close();
                    }
                }
            } else {
                // Legacy ABI ownership: child task tokens die with their engine unless the caller explicitly
                // opted into retained terminal-result handles.
                for handle in owned {
                    if let Some(task) = registry.remove(&handle) {
                        task.cancel_and_close();
                    }
                }
            }
            ScStatus::Ok
        }
        Err(status) => status,
    };
    if task_status != ScStatus::Ok {
        return task_status;
    }
    let close_error = entry.engine.close().err();
    let mut in_flight = match entry.in_flight.lock() {
        Ok(count) => count,
        Err(_) => {
            set_error("engine operation counter is poisoned");
            return ScStatus::Internal;
        }
    };
    while *in_flight != 0 {
        in_flight = match entry.in_flight_drained.wait(in_flight) {
            Ok(count) => count,
            Err(_) => {
                set_error("engine operation drain is poisoned");
                return ScStatus::Internal;
            }
        };
    }
    drop(in_flight);
    // Child handles die with their owner (ADR 0024).
    session::release_engine_sessions(owner);
    workshop::release_engine_results(owner);
    workshop::release_engine_pages(owner);
    player::release_engine_profiles(owner);
    manifest_files::release_engine_manifest_lists(owner);
    let owned_streams = if let Ok(mut registry) = lock(streams(), "stream") {
        let handles: Vec<u64> = registry
            .iter()
            .filter_map(|(handle, stream)| (stream.owner == Some(owner)).then_some(*handle))
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| registry.remove(&handle))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    // No registry or stream-state lock is held while invoking the public RangeStream close seam.
    for stream in owned_streams {
        stream.cancelled.cancel();
        stream.closed.store(true, Ordering::Release);
        let depot = stream.state.lock().ok().and_then(|mut state| {
            state.closed = true;
            state.cancelled = true;
            match &state.body {
                StreamBody::Depot(depot) => Some(Arc::clone(depot)),
                StreamBody::Preview { .. } => None,
            }
        });
        if let Some(depot) = depot {
            depot.close();
        }
        retain_stream_admission_until_workers_finish(Arc::clone(&stream));
    }
    if let Some(error) = close_error {
        set_error(error.to_string());
        ScStatus::Internal
    } else {
        ScStatus::Ok
    }
}

/// Registers an engine the tests built themselves, so the session family can be exercised without a
/// live CM. Never exported and never reachable from the C ABI.
#[cfg(test)]
pub(crate) fn register_engine_for_test(
    engine: ContentEngine,
    password_slot: Arc<session::SlotPasswordProvider>,
) -> Result<u64, ScStatus> {
    let token = next_handle()?;
    let entry = Arc::new(EngineEntry {
        events: Mutex::new(engine.events()),
        gate: Mutex::new(()),
        closed: std::sync::atomic::AtomicBool::new(false),
        retain_download_tasks_after_close: std::sync::atomic::AtomicBool::new(false),
        in_flight: Mutex::new(0),
        in_flight_drained: Condvar::new(),
        engine,
        password_slot,
        // A test registers an engine whose providers were injected directly, so it never holds the
        // session-backed resolver `RESOLUTION` reports on. Callers that need the bit set go through
        // `create_engine`, which records the resolver it built.
        resolution_plane: false,
        stream_plane: None,
    });
    lock(engines(), "engine")?.insert(token, entry);
    Ok(token)
}

fn engine_options(options: *const ScEngineOptions) -> Result<EngineOptions, ScStatus> {
    let capacity = if options.is_null() {
        EngineOptions::default().event_capacity
    } else {
        let capacity = unsafe { (*options).event_capacity };
        usize::try_from(if capacity == 0 { 64 } else { capacity }).map_err(|_| {
            set_error("event capacity is too large");
            ScStatus::InvalidArgument
        })?
    };
    Ok(EngineOptions {
        event_capacity: capacity,
    })
}

fn map_runtime_event(event: RuntimeEvent) -> ScEvent {
    match event {
        RuntimeEvent::TaskCreated { task_id } => ScEvent {
            kind: event_kind::TASK_CREATED,
            id: task_id.get(),
            value: 0,
        },
        RuntimeEvent::TaskCancelled { task_id } => ScEvent {
            kind: event_kind::TASK_CANCELLED,
            id: task_id.get(),
            value: 0,
        },
        RuntimeEvent::TaskClosed { task_id } => ScEvent {
            kind: event_kind::TASK_CLOSED,
            id: task_id.get(),
            value: 0,
        },
        RuntimeEvent::StreamCreated { stream_id } => ScEvent {
            kind: event_kind::STREAM_CREATED,
            id: stream_id.get(),
            value: 0,
        },
        RuntimeEvent::StreamCancelled { stream_id } => ScEvent {
            kind: event_kind::STREAM_CANCELLED,
            id: stream_id.get(),
            value: 0,
        },
        RuntimeEvent::StreamClosed { stream_id } => ScEvent {
            kind: event_kind::STREAM_CLOSED,
            id: stream_id.get(),
            value: 0,
        },
        RuntimeEvent::EngineClosed => ScEvent {
            kind: event_kind::ENGINE_CLOSED,
            id: 0,
            value: 0,
        },
    }
}

/// Returns the C ABI version supported by this library.
///
/// # Safety
/// `out` must be null or point to writable storage for one `ScVersion`.
#[no_mangle]
pub unsafe extern "C" fn sc_abi_version(out: *mut ScVersion) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("version output is null");
            return ScStatus::InvalidArgument;
        }
        unsafe {
            *out = ScVersion {
                major: ABI_MAJOR,
                minor: ABI_MINOR,
                patch: ABI_PATCH,
                reserved: 0,
            };
        }
        ScStatus::Ok
    })
}

/// Builds an engine, registers it, and writes its handle. Shared by both creation entry points.
fn create_engine(
    event_capacity: u32,
    session_mode: u32,
    bootstrap: Option<SessionBootstrap>,
    data_plane: Option<DataPlaneWiring>,
    machine_id: Option<Vec<u8>>,
    out_engine: *mut u64,
) -> ScStatus {
    let password_slot = Arc::new(session::SlotPasswordProvider::new());
    let built = match build_engine_with_session(
        event_capacity,
        session_mode,
        bootstrap,
        &password_slot,
        data_plane,
        machine_id,
    ) {
        Ok(value) => value,
        Err(status) => return status,
    };
    let engine = built.engine;
    let resolution_plane = built.has_resolution_plane;
    let stream_plane = built.plane;
    let token = match next_handle() {
        Ok(value) => value,
        Err(status) => return status,
    };
    let entry = Arc::new(EngineEntry {
        events: Mutex::new(engine.events()),
        gate: Mutex::new(()),
        closed: std::sync::atomic::AtomicBool::new(false),
        retain_download_tasks_after_close: std::sync::atomic::AtomicBool::new(false),
        in_flight: Mutex::new(0),
        in_flight_drained: Condvar::new(),
        engine,
        password_slot,
        resolution_plane,
        stream_plane,
    });
    match lock(engines(), "engine") {
        Ok(mut registry) => {
            registry.insert(token, entry);
            unsafe { *out_engine = token };
            ScStatus::Ok
        }
        Err(status) => status,
    }
}

/// Creates an engine from versioned settings, optionally with a session the SDK bootstraps itself.
///
/// A non-zero `session_mode` performs a bounded CM directory fetch and channel construction, so it must be
/// called off a host UI thread. The trust bundle is required in that case; empty or unusable roots report
/// `SC_STATUS_INVALID_ARGUMENT` and a discovery or channel failure reports `SC_STATUS_INTERNAL`.
///
/// # Safety
/// `settings` must point to a readable `sc_engine_settings` of at least its declared `struct_size`; the trust
/// bundle must point to its stated length for the duration of the call. `out_engine` must be writable.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_create_with_settings(
    settings: *const ScEngineSettings,
    out_engine: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_engine.is_null() {
            set_error("engine output is null");
            return ScStatus::InvalidArgument;
        }
        if settings.is_null() {
            set_error("engine settings are null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(settings.cast::<u32>()) };
        if declared < MIN_ENGINE_SETTINGS_SIZE {
            set_error("engine settings struct size is below the supported minimum");
            return ScStatus::InvalidStructSize;
        }
        // The first release's prefix is always present; the appended candidate list only when the caller's
        // struct covers it, which is exactly what keeps an older caller working unchanged.
        let prefix = unsafe { std::ptr::read_unaligned(settings.cast::<ScEngineSettingsPrefix>()) };
        let base = settings.cast::<u8>();
        let (candidates, storage_root, cdn_proxy) = if declared >= SETTINGS_SIZE_THROUGH_CDN_PROXY {
            let candidate_pointer: *const u8 = unsafe {
                std::ptr::read_unaligned(base.add(CM_CANDIDATES_OFFSET).cast::<*const u8>())
            };
            let candidate_length: usize = unsafe {
                std::ptr::read_unaligned(base.add(CM_CANDIDATES_LENGTH_OFFSET).cast::<usize>())
            };
            let candidates = match parse_cm_candidates(candidate_pointer, candidate_length) {
                Ok(value) => value,
                Err(status) => return status,
            };
            let storage_pointer: *const u8 = unsafe {
                std::ptr::read_unaligned(base.add(STORAGE_ROOT_OFFSET).cast::<*const u8>())
            };
            let storage_length: usize = unsafe {
                std::ptr::read_unaligned(base.add(STORAGE_ROOT_LENGTH_OFFSET).cast::<usize>())
            };
            let storage_root = match read_text(
                storage_pointer,
                storage_length,
                MAX_STORAGE_ROOT_BYTES,
                "storage root",
            ) {
                Ok(value) => value,
                Err(status) => return status,
            };
            let proxy_pointer: *const u8 =
                unsafe { std::ptr::read_unaligned(base.add(CDN_PROXY_OFFSET).cast::<*const u8>()) };
            let proxy_length: usize = unsafe {
                std::ptr::read_unaligned(base.add(CDN_PROXY_LENGTH_OFFSET).cast::<usize>())
            };
            let proxy_text = match read_text(
                proxy_pointer,
                proxy_length,
                MAX_SETTINGS_TEXT_BYTES,
                "CDN proxy",
            ) {
                Ok(value) => value,
                Err(status) => return status,
            };
            let cdn_proxy = if proxy_text.trim().is_empty() {
                None
            } else {
                match parse_proxy_endpoint(&proxy_text, "CDN proxy") {
                    Ok(value) => Some(value),
                    Err(status) => return status,
                }
            };
            (candidates, storage_root, cdn_proxy)
        } else {
            (Vec::new(), String::new(), None)
        };
        let cdn_proxy_authorization = if declared >= SETTINGS_SIZE_THROUGH_CDN_PROXY_AUTHORIZATION {
            let pointer: *const u8 = unsafe {
                std::ptr::read_unaligned(
                    base.add(CDN_PROXY_AUTHORIZATION_OFFSET).cast::<*const u8>(),
                )
            };
            let length: usize = unsafe {
                std::ptr::read_unaligned(
                    base.add(CDN_PROXY_AUTHORIZATION_LENGTH_OFFSET)
                        .cast::<usize>(),
                )
            };
            let text = match read_text(
                pointer,
                length,
                MAX_PROXY_AUTHORIZATION_BYTES,
                "CDN proxy authorization",
            ) {
                Ok(value) => value,
                Err(status) => return status,
            };
            if text.is_empty() {
                None
            } else {
                match sc_content::CdnSecret::new(text) {
                    Ok(value) => Some(value),
                    Err(_) => {
                        set_error("the CDN proxy authorization value is not usable");
                        return ScStatus::InvalidArgument;
                    }
                }
            }
        } else {
            None
        };
        if cdn_proxy.is_none() && cdn_proxy_authorization.is_some() {
            set_error("a CDN proxy authorization needs a CDN proxy endpoint");
            return ScStatus::InvalidArgument;
        }
        if let Some((scheme, _, _)) = cdn_proxy.as_ref() {
            if let Err(status) = validate_proxy_authorization(
                *scheme,
                cdn_proxy_authorization.is_some(),
                "CDN proxy",
            ) {
                return status;
            }
        }
        let cdn_proxy =
            cdn_proxy.map(|(scheme, host, port)| (scheme, host, port, cdn_proxy_authorization));
        // The CM proxy pair is its own appended group: a caller from the layout before it keeps every field it
        // knew about, which is the whole point of versioning the struct by size rather than by a flag.
        // Keyed on this group's own end, not on the current struct size: a caller from the CM proxy layout
        // must keep its proxy now that a later group exists.
        let cm_proxy = if declared >= SETTINGS_SIZE_THROUGH_CM_PROXY {
            let proxy_pointer: *const u8 =
                unsafe { std::ptr::read_unaligned(base.add(CM_PROXY_OFFSET).cast::<*const u8>()) };
            let proxy_length: usize = unsafe {
                std::ptr::read_unaligned(base.add(CM_PROXY_LENGTH_OFFSET).cast::<usize>())
            };
            let proxy_text = match read_text(
                proxy_pointer,
                proxy_length,
                MAX_SETTINGS_TEXT_BYTES,
                "CM proxy",
            ) {
                Ok(value) => value,
                Err(status) => return status,
            };
            let authorization_pointer: *const u8 = unsafe {
                std::ptr::read_unaligned(
                    base.add(CM_PROXY_AUTHORIZATION_OFFSET).cast::<*const u8>(),
                )
            };
            let authorization_length: usize = unsafe {
                std::ptr::read_unaligned(
                    base.add(CM_PROXY_AUTHORIZATION_LENGTH_OFFSET)
                        .cast::<usize>(),
                )
            };
            let authorization_text = match read_text(
                authorization_pointer,
                authorization_length,
                MAX_PROXY_AUTHORIZATION_BYTES,
                "CM proxy authorization",
            ) {
                Ok(value) => value,
                Err(status) => return status,
            };
            match parse_proxy(&proxy_text, &authorization_text) {
                Ok(value) => value,
                Err(status) => return status,
            }
        } else {
            None
        };
        // The device seed is its own appended group, read only when the caller's struct covers it.
        let device_seed = if declared >= SETTINGS_SIZE_THROUGH_DEVICE_SEED {
            let seed_pointer: *const u8 = unsafe {
                std::ptr::read_unaligned(base.add(DEVICE_SEED_OFFSET).cast::<*const u8>())
            };
            let seed_length: usize = unsafe {
                std::ptr::read_unaligned(base.add(DEVICE_SEED_LENGTH_OFFSET).cast::<usize>())
            };
            if seed_length == 0 {
                Vec::new()
            } else if seed_pointer.is_null() {
                set_error("device seed is null for a non-zero length");
                return ScStatus::InvalidArgument;
            } else {
                unsafe { std::slice::from_raw_parts(seed_pointer, seed_length) }.to_vec()
            }
        } else {
            Vec::new()
        };
        // The host owns the device identity (ADR 0010); this derives the `machine_id` Steam's logons carry from
        // the stable seed it supplied. A seed that cannot form an identity is a caller error rather than a
        // silently identity-less logon, which is what a remote peer would refuse without saying why.
        let machine_id = if device_seed.is_empty() {
            None
        } else {
            match sc_content::SeedDeviceIdentity::new(device_seed) {
                Ok(identity) => Some(identity.machine_id()),
                Err(_) => {
                    set_error("the device seed is not usable");
                    return ScStatus::InvalidArgument;
                }
            }
        };
        // The trust bundle is read once and serves the session route, the CDN route, and the chunk fetches.
        let trust_roots_pem = if prefix.trust_roots_length == 0 {
            Vec::new()
        } else if prefix.trust_roots_pem.is_null() {
            set_error("trust roots are null for a non-zero length");
            return ScStatus::InvalidArgument;
        } else {
            unsafe { std::slice::from_raw_parts(prefix.trust_roots_pem, prefix.trust_roots_length) }
                .to_vec()
        };
        // Zero means "the library default", and the default is the same one every binding publishes; the
        // previous expression read a derived zero and then rejected its own default.
        let event_capacity = if prefix.event_capacity == 0 {
            DEFAULT_EVENT_CAPACITY
        } else {
            prefix.event_capacity
        };
        if event_capacity == 0 {
            set_error("event capacity must be positive");
            return ScStatus::InvalidArgument;
        }
        let bootstrap =
            match bootstrap_from_settings(&prefix, candidates, trust_roots_pem.clone(), cm_proxy) {
                Ok(value) => value,
                Err(status) => return status,
            };
        let data_plane = if storage_root.is_empty() && cdn_proxy.is_none() {
            None
        } else {
            Some(DataPlaneWiring {
                storage_root,
                cdn_proxy,
                trust_roots_pem,
            })
        };
        create_engine(
            event_capacity,
            prefix.session_mode,
            bootstrap,
            data_plane,
            machine_id,
            out_engine,
        )
    })
}

/// Creates an engine and returns an opaque registry token.
///
/// # Safety
/// `options` may be null or point to a readable `ScEngineOptions`, and `out_engine` must point to
/// writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_create(
    options: *const ScEngineOptions,
    out_engine: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_engine.is_null() {
            set_error("engine output is null");
            return ScStatus::InvalidArgument;
        }
        let event_capacity = match engine_options(options) {
            Ok(value) => u32::try_from(value.event_capacity).unwrap_or(0),
            Err(status) => return status,
        };
        create_engine(
            event_capacity,
            sc_session_mode::NONE,
            None,
            None,
            None,
            out_engine,
        )
    })
}

/// Starts an engine.
///
/// # Safety
/// The numeric handle must be an engine token returned by this library, or the call returns an
/// error without dereferencing it.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_start(engine: u64) -> ScStatus {
    catch_abi(|| {
        let entry = match lock(engines(), "engine") {
            Ok(registry) => match registry.get(&engine) {
                Some(entry) => Arc::clone(entry),
                None => return invalid_handle("engine"),
            },
            Err(status) => return status,
        };
        let _gate = match entry.gate.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("engine lifecycle gate is poisoned");
                return ScStatus::Internal;
            }
        };
        match entry.engine.start() {
            Ok(()) => ScStatus::Ok,
            Err(error) => {
                set_error(error.to_string());
                engine_status(&entry)
            }
        }
    })
}

/// Returns the lifecycle state as 0=created, 1=running, 2=closing, 3=closed.
///
/// # Safety
/// `out_state` must point to writable storage for one `u32`. The engine token is validated before
/// use.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_state(engine: u64, out_state: *mut u32) -> ScStatus {
    catch_abi(|| {
        if out_state.is_null() {
            set_error("state output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(value) => value,
            Err(status) => return status,
        }
        .get(&engine)
        .cloned();
        let Some(entry) = entry else {
            return invalid_handle("engine");
        };
        let state = match entry.engine.state() {
            EngineState::Created => 0,
            EngineState::Running => 1,
            EngineState::Closing => 2,
            EngineState::Closed => 3,
        };
        unsafe { *out_state = state };
        ScStatus::Ok
    })
}

/// Creates a runtime task handle that emits events through the engine queue.
///
/// # Safety
/// `out_task` must point to writable storage for one handle. The engine token is validated before
/// use.
#[no_mangle]
pub unsafe extern "C" fn sc_task_create(engine: u64, out_task: *mut u64) -> ScStatus {
    catch_abi(|| {
        if out_task.is_null() {
            set_error("task output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(value) => value.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("engine");
        };
        let _gate = match entry.gate.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("engine lifecycle gate is poisoned");
                return ScStatus::Internal;
            }
        };
        if entry.closed.load(Ordering::Acquire) {
            return ScStatus::Closed;
        }
        let task = match entry.engine.runtime_task_for_ffi() {
            Ok(value) => value,
            Err(error) => {
                set_error(error.to_string());
                return engine_status(&entry);
            }
        };
        let token = match next_handle() {
            Ok(value) => value,
            Err(status) => return status,
        };
        match lock(tasks(), "task") {
            Ok(mut registry) => {
                registry.insert(
                    token,
                    Arc::new(TaskEntry {
                        owner: engine,
                        handle: task,
                        download: None,
                    }),
                );
                unsafe { *out_task = token };
                ScStatus::Ok
            }
            Err(status) => status,
        }
    })
}

/// Requests task cancellation. Repeating the call is safe.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_task_cancel(task: u64) -> ScStatus {
    catch_abi(|| match lock(tasks(), "task") {
        Ok(registry) => match registry.get(&task) {
            Some(entry) => {
                entry.cancel_and_close();
                ScStatus::Ok
            }
            None => invalid_handle("task"),
        },
        Err(status) => status,
    })
}

/// Closes an engine and all child handles.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_close(engine: u64) -> ScStatus {
    catch_abi(|| {
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("engine");
        };
        close_entry(engine, &entry)
    })
}

/// Polls one event into caller-owned memory. `timeout_ms` is a bounded best-effort wait.
///
/// # Safety
/// `out_event` must point to writable storage for one `ScEvent`. The engine token is validated
/// before use.
#[no_mangle]
pub unsafe extern "C" fn sc_event_poll(
    engine: u64,
    out_event: *mut ScEvent,
    timeout_ms: u32,
) -> ScStatus {
    catch_abi(|| {
        if out_event.is_null() {
            set_error("event output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(value) => value.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("engine");
        };
        let mut events = match entry.events.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("engine event receiver is poisoned");
                return ScStatus::Internal;
            }
        };
        let deadline = std::time::Instant::now()
            .checked_add(std::time::Duration::from_millis(u64::from(timeout_ms)));
        loop {
            match events.try_recv() {
                Ok(event) => {
                    unsafe { *out_event = map_runtime_event(event) };
                    return ScStatus::Ok;
                }
                Err(EventBusError::Overflow { dropped }) => {
                    set_error(format!("event queue overflowed; dropped {dropped} events"));
                    return ScStatus::EventOverflow;
                }
                Err(EventBusError::Closed) => return ScStatus::Closed,
                Err(EventBusError::Empty) => {}
            }
            if timeout_ms == 0 || deadline.is_none_or(|value| std::time::Instant::now() >= value) {
                return ScStatus::NoEvent;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    })
}

/// Copies the last error for the current calling thread into a caller-owned UTF-8 buffer.
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes when non-null and `out_length` must point to
/// writable storage for one `usize`.
#[no_mangle]
pub unsafe extern "C" fn sc_last_error_message(
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut usize,
) -> ScStatus {
    catch_abi_preserving_error(|| {
        if out_length.is_null() {
            set_error("error length output is null");
            return ScStatus::InvalidArgument;
        }
        let message = LAST_ERROR.with(|error| error.borrow().clone().unwrap_or_default());
        let bytes = message.as_bytes();
        if capacity != 0 && buffer.is_null() {
            set_error("error buffer is null");
            return ScStatus::InvalidArgument;
        }
        let count = bytes.len().min(capacity);
        if count != 0 {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, count) };
        }
        unsafe { *out_length = bytes.len() };
        if count < bytes.len() {
            ScStatus::InvalidArgument
        } else {
            ScStatus::Ok
        }
    })
}

/// Releases a task token. Repeating release reports invalid handle and never dereferences it.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_task_release(task: u64) -> ScStatus {
    catch_abi(|| match lock(tasks(), "task") {
        Ok(mut registry) => match registry.remove(&task) {
            Some(entry) => {
                entry.cancel_and_close();
                ScStatus::Ok
            }
            None => invalid_handle("task"),
        },
        Err(status) => status,
    })
}

/// Copies caller-owned bytes into a bounded preview stream.
///
/// `data` may be null only when `length` is zero. The stream owns its copy after this call.
///
/// # Safety
/// `data` must point to `length` readable bytes when `length` is non-zero, and `out_stream` must
/// point to writable storage for one handle.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_preview_create(
    data: *const u8,
    length: usize,
    out_stream: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_stream.is_null() {
            set_error("stream output is null");
            return ScStatus::InvalidArgument;
        }
        if length > PREVIEW_STREAM_MAX_BYTES {
            set_error("preview stream is too large");
            return ScStatus::InvalidArgument;
        }
        if length != 0 && data.is_null() {
            set_error("stream data is null for non-empty input");
            return ScStatus::InvalidArgument;
        }
        let bytes = if length == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(data, length) }.to_vec()
        };
        let token = match next_handle() {
            Ok(token) => token,
            Err(status) => return status,
        };
        let entry = Arc::new(StreamEntry {
            owner: None,
            state: Mutex::new(StreamState {
                body: StreamBody::Preview { bytes },
                closed: false,
                cancelled: false,
            }),
            _cache_permit: Mutex::new(None),
            cancelled: sc_content::ContentStreamCancellation::default(),
            closed: Arc::new(AtomicBool::new(false)),
        });
        match lock(streams(), "stream") {
            Ok(mut registry) => registry.insert(token, entry),
            Err(status) => return status,
        };
        unsafe { *out_stream = token };
        ScStatus::Ok
    })
}

fn stream_read_failure(error: &sc_content::RangeStreamError<sc_content::DownloadError>) -> u32 {
    use sc_content::{DownloadError, RangeStreamError};
    match error {
        RangeStreamError::Closed => stream_failure::CLOSED,
        RangeStreamError::Cancelled
        | RangeStreamError::ChunkRead {
            error: DownloadError::Cancelled,
            ..
        } => stream_failure::CANCELLED,
        RangeStreamError::OutOfBounds { .. } => stream_failure::INVALID_RANGE,
        RangeStreamError::ChunkRead {
            error: DownloadError::SessionGenerationLost,
            ..
        } => stream_failure::SESSION_GENERATION_LOST,
        RangeStreamError::ChunkRead {
            error: DownloadError::CandidateSetExhausted(_),
            ..
        }
        | RangeStreamError::ChunkRead {
            error: DownloadError::AuthorizationExhausted,
            ..
        } => stream_failure::CDN_CANDIDATES_EXHAUSTED,
        RangeStreamError::ChunkRead {
            error: DownloadError::TransportConnect,
            ..
        } => stream_failure::TRANSPORT_CONNECT,
        RangeStreamError::ChunkRead {
            error: DownloadError::TransportTls,
            ..
        } => stream_failure::TRANSPORT_TLS,
        RangeStreamError::ChunkRead {
            error: DownloadError::TransportBody,
            ..
        } => stream_failure::TRANSPORT_BODY,
        RangeStreamError::ChunkRead {
            error: DownloadError::Decode(_),
            ..
        }
        | RangeStreamError::ChunkLengthMismatch { .. }
        | RangeStreamError::ChunkChecksumMismatch { .. } => stream_failure::CONTENT_CORRUPTED,
        _ => stream_failure::INTERNAL,
    }
}

/// Versioned additive read that atomically returns written bytes, typed failure, and generation.
///
/// Operational read failures are reported in `out.failure` with `SC_STATUS_OK`; ABI misuse still returns a
/// non-OK status. `sc_stream_read` remains unchanged for existing callers.
///
/// # Safety
/// `out` must point to writable storage whose first field declares a supported result prefix. `data` must
/// point to `capacity` writable bytes when `capacity` is non-zero; the handle is treated as an opaque token.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_read_ex(
    stream: u64,
    position: u64,
    data: *mut u8,
    capacity: usize,
    out: *mut ScStreamReadResult,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("extended stream read output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if declared < std::mem::size_of::<ScStreamReadResult>() as u32 {
            set_error("extended stream read result struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        if capacity != 0 && data.is_null() {
            set_error("stream data is null for non-empty extended read");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        let body = match entry.state.lock() {
            Ok(state) => match &state.body {
                StreamBody::Preview { bytes } => {
                    let Ok(position) = usize::try_from(position) else {
                        return ScStatus::InvalidArgument;
                    };
                    let count = capacity.min(bytes.len().saturating_sub(position));
                    if count != 0 {
                        unsafe {
                            std::ptr::copy_nonoverlapping(bytes.as_ptr().add(position), data, count)
                        };
                    }
                    let failure = if entry.closed.load(Ordering::Acquire) {
                        stream_failure::CLOSED
                    } else if entry.cancelled.is_cancelled() {
                        stream_failure::CANCELLED
                    } else {
                        stream_failure::NONE
                    };
                    unsafe {
                        std::ptr::write(
                            out,
                            ScStreamReadResult {
                                struct_size: declared,
                                failure,
                                written: if failure == stream_failure::NONE {
                                    count as u64
                                } else {
                                    0
                                },
                                generation: 0,
                                cdn_provider: cdn_provider::UNKNOWN,
                                reserved: 0,
                            },
                        );
                    }
                    return ScStatus::Ok;
                }
                StreamBody::Depot(stream) => Arc::clone(stream),
            },
            Err(_) => return ScStatus::Internal,
        };
        let destination: &mut [u8] = if capacity == 0 {
            &mut []
        } else {
            unsafe { std::slice::from_raw_parts_mut(data, capacity) }
        };
        let result = body.read_at_ex(position, destination);
        let mut failure = result
            .failure
            .as_ref()
            .map_or(stream_failure::NONE, stream_read_failure);
        let mut written = result.written as u64;
        if entry.closed.load(Ordering::Acquire) {
            failure = stream_failure::CLOSED;
            written = 0;
        } else if entry.cancelled.is_cancelled() {
            failure = stream_failure::CANCELLED;
            written = 0;
        }
        unsafe {
            std::ptr::write(
                out,
                ScStreamReadResult {
                    struct_size: declared,
                    failure,
                    written,
                    generation: result.generation,
                    cdn_provider: result.cdn_provider,
                    reserved: 0,
                },
            );
        }
        ScStatus::Ok
    })
}

/// Copies the last successful bare CDN transport hostname for a stream into caller-owned UTF-8 storage.
/// An empty result means no network-backed read has completed yet.
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes when non-null and `out_length` must be writable.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_current_cdn_host(
    stream: u64,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut usize,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() || (capacity != 0 && buffer.is_null()) {
            set_error("CDN hostname output is invalid");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        let body = match entry.state.lock() {
            Ok(state) => match &state.body {
                StreamBody::Preview { .. } => None,
                StreamBody::Depot(stream) => Some(Arc::clone(stream)),
            },
            Err(_) => return ScStatus::Internal,
        };
        let host = body
            .and_then(|stream| stream.current_cdn_host())
            .unwrap_or_default();
        let bytes = host.as_bytes();
        unsafe { *out_length = bytes.len() };
        if capacity < bytes.len() {
            return ScStatus::InvalidArgument;
        }
        if !bytes.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, bytes.len()) };
        }
        ScStatus::Ok
    })
}

/// Reads up to `capacity` bytes at `position` into caller-owned memory.
///
/// Reads at or beyond EOF succeed with zero bytes written. A null `data` pointer is valid only
/// for a zero-capacity read. `written` is always required, including on failure.
///
/// # Safety
/// `data` must point to `capacity` writable bytes when `capacity` is non-zero, and `written` must
/// point to writable storage for one `usize`.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_read(
    stream: u64,
    position: u64,
    data: *mut u8,
    capacity: usize,
    written: *mut usize,
) -> ScStatus {
    catch_abi(|| {
        if written.is_null() {
            set_error("stream written output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && data.is_null() {
            set_error("stream data is null for non-empty read");
            return ScStatus::InvalidArgument;
        }
        let entry = match match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        } {
            Some(entry) => entry,
            None => return invalid_handle("stream"),
        };
        // Cancellation and close are honoured before the state lock is taken, so a host that cancels while
        // another thread is reading is never blocked behind that read.
        if entry.cancelled.is_cancelled() || entry.closed.load(Ordering::Acquire) {
            return ScStatus::Closed;
        }
        let mut state = match entry.state.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("stream state is poisoned");
                return ScStatus::Internal;
            }
        };
        if state.closed || state.cancelled {
            return ScStatus::Closed;
        }
        let status = match &mut state.body {
            StreamBody::Preview { bytes } => {
                let position = match usize::try_from(position) {
                    Ok(position) => position,
                    Err(_) => {
                        set_error("stream position is too large");
                        return ScStatus::InvalidArgument;
                    }
                };
                if position.checked_add(capacity).is_none() {
                    set_error("stream read range overflowed");
                    return ScStatus::InvalidArgument;
                }
                let count = capacity.min(bytes.len().saturating_sub(position));
                if count != 0 {
                    unsafe {
                        std::ptr::copy_nonoverlapping(bytes.as_ptr().add(position), data, count)
                    };
                }
                unsafe { *written = count };
                ScStatus::Ok
            }
            StreamBody::Depot(stream) => {
                // Clone the stream owner and release the FFI state lock before any network/decode work.
                let stream = Arc::clone(stream);
                drop(state);
                // A range past the end of the file is a zero-length read, exactly like the preview path: a player
                // asking for the tail of a file learns the file ended rather than receiving an error.
                let destination = unsafe { std::slice::from_raw_parts_mut(data, capacity) };
                match sc_content::read_range_into(&stream, position, destination, None) {
                    Ok(count) => {
                        unsafe { *written = usize::try_from(count).unwrap_or(0) };
                        ScStatus::Ok
                    }
                    Err(sc_content::RangeStreamError::OutOfBounds { .. }) => {
                        unsafe { *written = 0 };
                        ScStatus::Ok
                    }
                    Err(sc_content::RangeStreamError::Closed) => ScStatus::Closed,
                    Err(sc_content::RangeStreamError::Cancelled) => ScStatus::Closed,
                    Err(_) if entry.cancelled.is_cancelled() => {
                        // The source stops before its next fetch when the flag is set, so a cancelled in-flight
                        // read surfaces here as a closed stream rather than as an internal failure.
                        ScStatus::Closed
                    }
                    Err(error) => {
                        // The reader's own diagnostic is redacted by construction and never carries a URL or
                        // token, and it is the only reading of *why* a read failed: without it a manifest
                        // shape, a decode, and a CDN refusal all read the same.
                        set_error(format!(
                            "the range stream could not serve that read: {error}"
                        ));
                        ScStatus::Internal
                    }
                }
            }
        };
        // A cancel or close that arrived while the read was running must not be answered with bytes: the host
        // asked to stop, so the read reports the closed stream and writes nothing.
        if entry.cancelled.is_cancelled() || entry.closed.load(Ordering::Acquire) {
            unsafe { *written = 0 };
            return ScStatus::Closed;
        }
        status
    })
}

/// Opens one depot-backed range stream over a single manifest file.
///
/// The engine must have a session-backed data plane, which is exactly what the `RANGE_STREAM` capability
/// reports: the SDK resolves the content, authorizes it through the open session, opens the bounded chunk source,
/// and returns a handle a host reads ranges from. The named file must be one the decoded manifest describes, so
/// this cannot be pointed at an arbitrary path, and a stream never exposes a Depot Key, a CDN token, or a URL.
///
/// # Safety
/// `request` must point to a readable `sc_stream_request` of at least its declared size, its path must point to
/// `file_path_length` readable bytes, and `out_stream` must be writable.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_open(
    engine: u64,
    request: *const ScStreamRequest,
    out_stream: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_stream.is_null() {
            set_error("stream output is null");
            return ScStatus::InvalidArgument;
        }
        if request.is_null() {
            set_error("stream request is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        let full = std::mem::size_of::<ScStreamRequest>() as u32;
        if declared < full {
            set_error("stream request struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let values = unsafe { std::ptr::read_unaligned(request) };
        if values.app_id == 0 || values.depot_id == 0 {
            set_error("a stream request needs a non-zero app and depot");
            return ScStatus::InvalidArgument;
        }
        if values.file_path_length == 0 || values.file_path.is_null() {
            set_error("a stream request needs a file path");
            return ScStatus::InvalidArgument;
        }
        if values.retry_limit > sc_content::MAX_STREAM_RETRY_LIMIT {
            set_error("stream retry limit exceeds the absolute maximum");
            return ScStatus::InvalidArgument;
        }
        let path_bytes =
            unsafe { std::slice::from_raw_parts(values.file_path, values.file_path_length) };
        let file_path = match std::str::from_utf8(path_bytes) {
            Ok(value) => value.to_owned(),
            Err(_) => {
                set_error("the stream file path is not valid UTF-8");
                return ScStatus::InvalidArgument;
            }
        };
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        let _operation = match admit_engine_operation(&engine_entry) {
            Ok(operation) => operation,
            Err(status) => return status,
        };
        let Some(plane) = engine_entry.stream_plane.clone() else {
            set_error("this engine cannot authorize content for streaming");
            return ScStatus::Unsupported;
        };
        let content = sc_content::ContentId::new(
            sc_types::AppId::new(values.app_id),
            sc_types::DepotId::new(values.depot_id),
            sc_types::ManifestId::new(values.manifest_id),
        );
        let cache_capacity_bytes = if values.cache_capacity_bytes == 0 {
            DEFAULT_STREAM_CACHE_BYTES
        } else {
            values.cache_capacity_bytes
        };
        let cache_permit = match StreamCachePermit::acquire(cache_capacity_bytes) {
            Ok(permit) => permit,
            Err(status) => return status,
        };
        let config = sc_content::RangeStreamConfig {
            cache_capacity_bytes,
        };
        // This stream's own cancellation flag, created before the open because the source that observes it is
        // built during the open: a cancel during a stalled read has to reach a fetch that is already running.
        let cancellation = sc_content::ContentStreamCancellation::default();
        let retry_limit = if values.retry_limit == 0 {
            DEFAULT_STREAM_RETRY_LIMIT
        } else {
            values.retry_limit
        };
        let runtime = match session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        // Resolving and opening are network work, so they run on the library runtime and the caller waits on a
        // channel; the returned stream is then owned by the stream registry.
        let (sender, receiver) = std::sync::mpsc::channel();
        let stream_cancellation = cancellation.clone();
        runtime.spawn(async move {
            let opened = plane
                .open_range_stream(
                    content,
                    &file_path,
                    config,
                    retry_limit,
                    stream_cancellation,
                )
                .await;
            let _ = sender.send(opened);
        });
        let opened = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the stream task did not answer");
                return ScStatus::Internal;
            }
        };
        let stream = match opened {
            Ok(stream) => stream,
            Err(error) => {
                set_error(error.to_string());
                return status_for_content_error(&error);
            }
        };
        let token = match next_handle() {
            Ok(token) => token,
            Err(status) => return status,
        };
        let entry = Arc::new(StreamEntry {
            owner: Some(engine),
            state: Mutex::new(StreamState {
                body: StreamBody::Depot(Arc::new(stream)),
                closed: false,
                cancelled: false,
            }),
            _cache_permit: Mutex::new(Some(cache_permit)),
            cancelled: cancellation,
            closed: Arc::new(AtomicBool::new(false)),
        });
        match lock(streams(), "stream") {
            Ok(mut registry) => registry.insert(token, entry),
            Err(status) => return status,
        };
        unsafe { *out_stream = token };
        ScStatus::Ok
    })
}

/// Updates one depot stream's bounded rolling prefetch from logical playback byte demand.
///
/// This call publishes bounded speculative work and returns without waiting for network or decode. It never
/// enables durable or complete-file caching.
///
/// # Safety
/// `demand` must point to a readable full `ScStreamDemand`.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_update_demand(
    stream: u64,
    demand: *const ScStreamDemand,
) -> ScStatus {
    catch_abi(|| {
        if demand.is_null() {
            set_error("stream demand is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(demand.cast::<u32>()) };
        if declared < std::mem::size_of::<ScStreamDemand>() as u32 {
            set_error("stream demand struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let values = unsafe { std::ptr::read_unaligned(demand) };
        if values.bitrate_bits_per_second == 0 || values.rebuffered > 1 {
            set_error("stream demand needs a bitrate and a boolean rebuffered value");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        if entry.cancelled.is_cancelled() || entry.closed.load(Ordering::Acquire) {
            return ScStatus::Closed;
        }
        let mut state = match entry.state.lock() {
            Ok(state) => state,
            Err(_) => {
                set_error("stream state is poisoned");
                return ScStatus::Internal;
            }
        };
        match &mut state.body {
            StreamBody::Preview { .. } => {
                set_error("preview streams do not support playback demand");
                ScStatus::Unsupported
            }
            StreamBody::Depot(stream) => {
                let stream = Arc::clone(stream);
                drop(state);
                match stream.update_playback_demand(sc_content::PlaybackDemand {
                    position: values.position,
                    buffered_bytes: values.buffered_bytes,
                    throughput_bytes_per_second: values.throughput_bytes_per_second,
                    bitrate_bits_per_second: values.bitrate_bits_per_second,
                    rebuffered: values.rebuffered != 0,
                }) {
                    Ok(_) => ScStatus::Ok,
                    Err(sc_content::RangeStreamError::OutOfBounds { .. })
                    | Err(sc_content::RangeStreamError::InvalidPrefetch(_)) => {
                        ScStatus::InvalidArgument
                    }
                    Err(sc_content::RangeStreamError::Closed)
                    | Err(sc_content::RangeStreamError::Cancelled) => ScStatus::Closed,
                    Err(error) => {
                        set_error(format!("stream demand failed: {error}"));
                        ScStatus::Internal
                    }
                }
            }
        }
    })
}

/// Advances one depot stream's seek generation and cancels old-generation speculative work.
///
/// # Safety
/// `out_generation` must point to writable `u64` storage.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_seek(
    stream: u64,
    position: u64,
    out_generation: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_generation.is_null() {
            set_error("stream seek generation output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        if entry.cancelled.is_cancelled() || entry.closed.load(Ordering::Acquire) {
            return ScStatus::Closed;
        }
        let range = match entry.state.lock() {
            Ok(state) => match &state.body {
                StreamBody::Depot(range) => Arc::clone(range),
                StreamBody::Preview { .. } => {
                    set_error("preview streams do not support seek generations");
                    return ScStatus::Unsupported;
                }
            },
            Err(_) => {
                set_error("stream state is poisoned");
                return ScStatus::Internal;
            }
        };
        match range.seek(position) {
            Ok(generation) => {
                unsafe { *out_generation = generation };
                ScStatus::Ok
            }
            Err(sc_content::RangeStreamError::OutOfBounds { .. }) => ScStatus::InvalidArgument,
            Err(sc_content::RangeStreamError::Closed)
            | Err(sc_content::RangeStreamError::Cancelled) => ScStatus::Closed,
            Err(error) => {
                set_error(format!("stream seek failed: {error}"));
                ScStatus::Internal
            }
        }
    })
}

/// Reads one stream's bounded playback-buffer snapshot.
///
/// # Safety
/// `out` must point to writable storage whose first field declares at least the full struct size.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_get_buffer_snapshot(
    stream: u64,
    out: *mut ScStreamBufferSnapshot,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("stream buffer snapshot output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        const ORIGINAL_SIZE: u32 = 56;
        if declared < ORIGINAL_SIZE {
            set_error("stream buffer snapshot struct size is below the supported prefix");
            return ScStatus::InvalidStructSize;
        }
        let entry = match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        let state = match entry.state.lock() {
            Ok(state) => state,
            Err(_) => {
                set_error("stream state is poisoned");
                return ScStatus::Internal;
            }
        };
        let StreamBody::Depot(stream) = &state.body else {
            set_error("preview streams do not have a playback buffer");
            return ScStatus::Unsupported;
        };
        let snapshot = stream.buffer_snapshot();
        let value = ScStreamBufferSnapshot {
            struct_size: declared,
            cancelled: u32::from(snapshot.cancelled),
            position: snapshot.position,
            target_bytes: snapshot.target_bytes,
            prefetch_offset: snapshot.prefetch_offset,
            prefetch_bytes: snapshot.prefetch_bytes,
            generation: snapshot.generation,
            cached_bytes: snapshot.cached_bytes,
            contiguous_cached_bytes: snapshot.contiguous_cached_bytes,
        };
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&value as *const ScStreamBufferSnapshot).cast::<u8>(),
                out.cast::<u8>(),
                usize::try_from(declared.min(std::mem::size_of::<ScStreamBufferSnapshot>() as u32))
                    .unwrap_or(std::mem::size_of::<ScStreamBufferSnapshot>()),
            )
        };
        ScStatus::Ok
    })
}

/// Reads bounded cumulative queue/fetch/decode/cache coordination telemetry.
///
/// # Safety
/// `out` must point to writable storage whose first field declares at least the full struct size.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_get_telemetry(
    stream: u64,
    out: *mut ScStreamTelemetry,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        const ORIGINAL_SIZE: u32 = 112;
        if declared < ORIGINAL_SIZE {
            return ScStatus::InvalidStructSize;
        }
        let entry = match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        let range = match entry.state.lock() {
            Ok(state) => match &state.body {
                StreamBody::Depot(range) => Arc::clone(range),
                StreamBody::Preview { .. } => return ScStatus::Unsupported,
            },
            Err(_) => return ScStatus::Internal,
        };
        let t = range.telemetry();
        let value = ScStreamTelemetry {
            struct_size: declared,
            reserved: 0,
            fetch_started: t.fetch_started,
            fetch_completed: t.fetch_completed,
            fetch_failed: t.fetch_failed,
            deduplicated: t.deduplicated,
            foreground_waits: t.foreground_waits,
            stale_completions: t.stale_completions,
            fetch_micros: t.fetch_micros,
            queue_micros: t.queue_micros,
            lock_micros: t.lock_micros,
            decode_micros: t.decode_micros,
            cache_hits: t.cache_hits,
            cache_misses: t.cache_misses,
            cache_evictions: t.cache_evictions,
            foreground_fetch_started: t.foreground_fetch_started,
            foreground_fetch_completed: t.foreground_fetch_completed,
            foreground_fetch_failed: t.foreground_fetch_failed,
            foreground_fetch_micros: t.foreground_fetch_micros,
            foreground_decode_micros: t.foreground_decode_micros,
            cancelled_requests: t.cancelled_requests,
            cancelled_bytes: t.cancelled_bytes,
            foreground_reused: t.foreground_reused,
        };
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&value as *const ScStreamTelemetry).cast::<u8>(),
                out.cast::<u8>(),
                usize::try_from(declared.min(std::mem::size_of::<ScStreamTelemetry>() as u32))
                    .unwrap_or(std::mem::size_of::<ScStreamTelemetry>()),
            );
        }
        ScStatus::Ok
    })
}

/// Cancels only the current rolling playback-demand generation; later reads and demands remain valid.
///
/// # Safety
/// `stream` must be an open range-stream handle returned by this library.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_cancel_demand(stream: u64) -> ScStatus {
    catch_abi(|| {
        let entry = match lock(streams(), "stream") {
            Ok(registry) => registry.get(&stream).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        let mut state = match entry.state.lock() {
            Ok(state) => state,
            Err(_) => {
                set_error("stream state is poisoned");
                return ScStatus::Internal;
            }
        };
        let StreamBody::Depot(stream) = &mut state.body else {
            set_error("preview streams do not support playback demand");
            return ScStatus::Unsupported;
        };
        match stream.cancel_playback_demand() {
            Ok(()) => ScStatus::Ok,
            Err(sc_content::RangeStreamError::Closed)
            | Err(sc_content::RangeStreamError::Cancelled) => ScStatus::Closed,
            Err(error) => {
                set_error(format!("stream demand cancellation failed: {error}"));
                ScStatus::Internal
            }
        }
    })
}

fn stream_mark(stream: u64, close: bool) -> ScStatus {
    let entry = match lock(streams(), "stream") {
        Ok(registry) => registry.get(&stream).cloned(),
        Err(status) => return status,
    };
    let Some(entry) = entry else {
        return invalid_handle("stream");
    };
    entry.cancelled.cancel();
    if close {
        entry.closed.store(true, Ordering::Release);
    }
    // Clone the public RangeStream seam while holding state, then invoke it only after releasing that lock.
    // Its close path waits boundedly and may need locks also used by a finishing read/worker.
    let depot = if let Ok(mut state) = entry.state.lock() {
        if close {
            state.closed = true;
        }
        state.cancelled = true;
        match &state.body {
            StreamBody::Depot(stream) => Some(Arc::clone(stream)),
            StreamBody::Preview { .. } => None,
        }
    } else {
        set_error("stream state is poisoned");
        return ScStatus::Internal;
    };
    if let Some(depot) = depot {
        if close {
            depot.close();
        } else {
            depot.cancel();
        }
    }
    ScStatus::Ok
}

fn retain_stream_admission_until_workers_finish(entry: Arc<StreamEntry>) {
    let depot = entry.state.lock().ok().and_then(|state| match &state.body {
        StreamBody::Depot(stream) => Some(Arc::clone(stream)),
        StreamBody::Preview { .. } => None,
    });
    let Some(depot) = depot else {
        return;
    };
    if depot.decoded_memory_snapshot().reserved_bytes == 0 && !depot.has_active_workers() {
        return;
    }
    // A source fetch may not be synchronously interruptible. The detached owner is only a lifetime fence:
    // no work is started here, and process-wide admission remains charged until every decoded reservation ends.
    std::thread::spawn(move || {
        while depot.decoded_memory_snapshot().reserved_bytes != 0 || depot.has_active_workers() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(entry);
    });
}

/// Requests cancellation. Repeating the call is safe.
///
/// # Safety
/// `stream` is treated as an opaque token and is not dereferenced.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_cancel(stream: u64) -> ScStatus {
    catch_abi(|| stream_mark(stream, false))
}

/// Closes the stream and cancels future reads. Repeating the call is safe.
///
/// # Safety
/// `stream` is treated as an opaque token and is not dereferenced.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_close(stream: u64) -> ScStatus {
    catch_abi(|| stream_mark(stream, true))
}

/// Releases a stream token. Repeating release reports invalid handle.
///
/// # Safety
/// `stream` is treated as an opaque token and is not dereferenced.
#[no_mangle]
pub unsafe extern "C" fn sc_stream_release(stream: u64) -> ScStatus {
    catch_abi(|| {
        let entry = match lock(streams(), "stream") {
            Ok(mut registry) => registry.remove(&stream),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("stream");
        };
        entry.cancelled.cancel();
        entry.closed.store(true, Ordering::Release);
        let depot = match entry.state.lock() {
            Ok(mut state) => {
                state.closed = true;
                state.cancelled = true;
                match &state.body {
                    StreamBody::Depot(stream) => Some(Arc::clone(stream)),
                    StreamBody::Preview { .. } => None,
                }
            }
            Err(_) => {
                set_error("stream state is poisoned");
                return ScStatus::Internal;
            }
        };
        // Never call the inner RangeStream while the FFI state lock is held.
        if let Some(depot) = depot {
            depot.close();
        }
        // The registry token is gone now, but an uninterruptible worker may still own decoded memory.
        // Transfer the entry (and therefore its process admission permit) to a lifetime fence in that case.
        retain_stream_admission_until_workers_finish(Arc::clone(&entry));
        ScStatus::Ok
    })
}

/// Retains typed download task handles after their owning engine closes.
///
/// This append-only opt-in exists for bindings that must poll `SESSION_GENERATION_LOST` after closing a session
/// generation. Legacy callers that never invoke it keep owner-scoped lifetime: engine close/release retires tasks.
/// The only currently defined flag is bit 0 (`SC_ENGINE_TASK_RETENTION_AFTER_CLOSE`).
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_set_task_retention(engine: u64, flags: u32) -> ScStatus {
    catch_abi(|| {
        if flags & !1 != 0 {
            set_error("unknown engine task-retention flag");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("engine");
        };
        let _gate = match entry.gate.lock() {
            Ok(gate) => gate,
            Err(_) => {
                set_error("engine lifecycle gate is poisoned");
                return ScStatus::Internal;
            }
        };
        if entry.closed.load(Ordering::Acquire) {
            return ScStatus::Closed;
        }
        entry
            .retain_download_tasks_after_close
            .store(flags & 1 != 0, Ordering::Release);
        ScStatus::Ok
    })
}

/// Releases an engine token after closing it. Repeating release reports invalid handle.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_release(engine: u64) -> ScStatus {
    catch_abi(|| {
        let entry = match lock(engines(), "engine") {
            Ok(mut registry) => registry.remove(&engine),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("engine");
        };
        close_entry(engine, &entry)
    })
}

/// Compatibility symbol for bindings that carry a generic handle kind.
///
/// # Safety
/// The numeric handle is treated as an opaque token and is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_handle_release(handle: u64, kind: u32) -> ScStatus {
    catch_abi(|| match kind {
        1 => sc_engine_release(handle),
        2 => sc_task_release(handle),
        3 => sc_stream_release(handle),
        4 => manifest_files::sc_manifest_files_release(handle),
        5 => player::sc_player_profiles_release(handle),
        _ => {
            set_error("unknown handle kind");
            ScStatus::InvalidArgument
        }
    })
}

/// Returns Steam's Adler-32 variant of a decompressed chunk payload.
///
/// A manifest states this checksum for the **decompressed** chunk bytes, so a caller that holds
/// decoded bytes compares them with one rule instead of reimplementing the variant.
///
/// # Safety
/// `data` must point to `length` readable bytes when `length` is non-zero, and `out_checksum` must
/// point to writable storage for one `u32`.
#[no_mangle]
pub unsafe extern "C" fn sc_chunk_checksum(
    data: *const u8,
    length: usize,
    out_checksum: *mut u32,
) -> ScStatus {
    catch_abi(|| {
        if out_checksum.is_null() {
            set_error("chunk checksum output is null");
            return ScStatus::InvalidArgument;
        }
        let bytes = match input_bytes(data, length, "chunk") {
            Ok(value) => value,
            Err(status) => return status,
        };
        unsafe { *out_checksum = chunk_checksum(bytes) };
        ScStatus::Ok
    })
}

/// Reports whether bytes already match an expected chunk checksum.
///
/// Writes `1` for a match and `0` for a mismatch. The output is left untouched when the call fails.
///
/// # Safety
/// `data` must point to `length` readable bytes when `length` is non-zero, and `out_matches` must
/// point to writable storage for one `u8`.
#[no_mangle]
pub unsafe extern "C" fn sc_chunk_verify(
    data: *const u8,
    length: usize,
    expected_checksum: u32,
    out_matches: *mut u8,
) -> ScStatus {
    catch_abi(|| {
        if out_matches.is_null() {
            set_error("chunk verify output is null");
            return ScStatus::InvalidArgument;
        }
        let bytes = match input_bytes(data, length, "chunk") {
            Ok(value) => value,
            Err(status) => return status,
        };
        let matches = chunk_checksum(bytes) == expected_checksum;
        unsafe { *out_matches = u8::from(matches) };
        ScStatus::Ok
    })
}

/// Decrypts, decompresses, and verifies one depot chunk into a caller-owned buffer.
///
/// `key_length` must be 0 (a payload that is already plaintext) or 32 (AES-256). The compression
/// container is read from the decrypted first four bytes (`VSZa`, `VZa`, `PK\x03\x04`) and the
/// decompressed bytes must hash to `expected_checksum` and be exactly `uncompressed_length` long.
/// Output is written only on success; when the buffer is too small the call returns
/// `SC_STATUS_BUFFER_TOO_SMALL` and reports the required length so the caller can retry.
///
/// # Safety
/// `encrypted` must point to `length` readable bytes when `length` is non-zero, `key` must point to
/// 32 readable bytes when `key_length` is 32, `out` must point to `out_capacity` writable bytes when
/// `out_capacity` is non-zero, and `out_length` must be writable.
#[no_mangle]
pub unsafe extern "C" fn sc_chunk_decode(
    encrypted: *const u8,
    length: usize,
    key: *const u8,
    key_length: usize,
    expected_checksum: u32,
    uncompressed_length: u32,
    out: *mut u8,
    out_capacity: usize,
    out_length: *mut usize,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("chunk decode length output is null");
            return ScStatus::InvalidArgument;
        }
        unsafe { *out_length = 0 };
        let payload = match input_bytes(encrypted, length, "encrypted chunk") {
            Ok(value) => value,
            Err(status) => return status,
        };
        if out_capacity != 0 && out.is_null() {
            set_error("chunk decode output is null for a non-zero capacity");
            return ScStatus::InvalidArgument;
        }
        let key_bytes: Option<[u8; 32]> = match key_length {
            0 => None,
            32 => {
                if key.is_null() {
                    set_error("chunk key is null for a 32-byte key length");
                    return ScStatus::InvalidArgument;
                }
                let mut buffer = [0_u8; 32];
                unsafe { std::ptr::copy_nonoverlapping(key, buffer.as_mut_ptr(), 32) };
                Some(buffer)
            }
            _ => {
                set_error("chunk key length must be 0 or 32");
                return ScStatus::InvalidArgument;
            }
        };
        let compressed_size = match u64::try_from(length) {
            Ok(value) => value,
            Err(_) => {
                set_error("encrypted chunk length does not fit in 64 bits");
                return ScStatus::InvalidArgument;
            }
        };
        let metadata = ManifestChunk {
            id: ChunkId::from_bytes([0_u8; 20]),
            offset: 0,
            compressed_size,
            uncompressed_size: u64::from(uncompressed_length),
            checksum: expected_checksum,
            // A real depot manifest carries no compression field, so the payload declares the
            // container itself and this placeholder selects the self-describing path.
            compression: ChunkCompression::Stored,
        };
        let decoded = match decode_chunk_auto(
            payload,
            &metadata,
            key_bytes.as_ref(),
            DecodeLimits::default(),
        ) {
            Ok(value) => value,
            Err(error) => {
                set_error(error.to_string());
                return ScStatus::Internal;
            }
        };
        if decoded.len() > out_capacity {
            unsafe { *out_length = decoded.len() };
            set_error("chunk decode buffer is too small");
            return ScStatus::BufferTooSmall;
        }
        if !decoded.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(decoded.as_ptr(), out, decoded.len()) };
        }
        unsafe { *out_length = decoded.len() };
        ScStatus::Ok
    })
}

/// Reports the feature mask the library's ABI provides (ADR 0024).
///
/// # Safety
/// `out_features` must point to writable storage for one `uint64_t`.
#[no_mangle]
pub unsafe extern "C" fn sc_abi_features(out_features: *mut u64) -> ScStatus {
    catch_abi(|| {
        if out_features.is_null() {
            set_error("feature output is null");
            return ScStatus::InvalidArgument;
        }
        unsafe { *out_features = FEATURES };
        ScStatus::Ok
    })
}

/// Reports the ABI version, lifecycle state, feature mask, and capability mask in one struct.
///
/// The caller sets `struct_size` to `sizeof(sc_engine_info)`. A value below the library's minimum
/// reports `SC_STATUS_INVALID_STRUCT_SIZE`; a larger value is accepted and the caller's trailing
/// bytes are left untouched.
///
/// # Safety
/// `out` must point to a readable and writable `sc_engine_info` of at least its declared
/// `struct_size` bytes. The engine token is validated before use.
#[no_mangle]
pub unsafe extern "C" fn sc_engine_get_info(engine: u64, out: *mut ScEngineInfo) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("engine info output is null");
            return ScStatus::InvalidArgument;
        }
        // Only the declared size may be read before it has been validated.
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if declared < MIN_ENGINE_INFO_SIZE {
            set_error("engine info struct size is below the supported minimum");
            return ScStatus::InvalidStructSize;
        }
        let entry = match lock(engines(), "engine") {
            Ok(value) => value,
            Err(status) => return status,
        }
        .get(&engine)
        .cloned();
        let Some(entry) = entry else {
            return invalid_handle("engine");
        };
        let state = match entry.engine.state() {
            EngineState::Created => 0,
            EngineState::Running => 1,
            EngineState::Closing => 2,
            EngineState::Closed => 3,
        };
        // A coarse family bit is reported only when the provider or plane behind it is actually installed on
        // this engine, so an engine created without a session claims none of the session-backed families.
        let mut capabilities = ENGINE_CAPABILITIES;
        if entry.engine.session().capabilities().is_ok() {
            capabilities |= capability::SESSION;
        }
        if entry.resolution_plane {
            capabilities |= capability::RESOLUTION;
        }
        if entry.engine.downloads().is_configured() {
            capabilities |= capability::DOWNLOAD_CONTROL;
        }
        if entry.stream_plane.is_some() {
            capabilities |= capability::RANGE_STREAM;
        }
        if entry.engine.workshop().capabilities().is_ok() {
            capabilities |= capability::WORKSHOP;
        }
        if entry.engine.player().is_available() {
            capabilities |= capability::PLAYER;
        }
        let info = ScEngineInfo {
            struct_size: declared,
            abi_major: u32::from(ABI_MAJOR),
            abi_minor: u32::from(ABI_MINOR),
            engine_state: state,
            features: FEATURES,
            capabilities,
            reserved0: 0,
            reserved1: 0,
        };
        unsafe { std::ptr::write(out, info) };
        ScStatus::Ok
    })
}

/// Borrows a caller byte span, rejecting a null pointer for non-empty input.
///
/// # Safety
/// The caller guarantees that `data` points to `length` readable bytes when `length` is non-zero.
unsafe fn input_bytes<'a>(
    data: *const u8,
    length: usize,
    label: &str,
) -> Result<&'a [u8], ScStatus> {
    if length != 0 && data.is_null() {
        set_error(format!("{label} data is null for non-empty input"));
        return Err(ScStatus::InvalidArgument);
    }
    if length == 0 {
        return Ok(&[]);
    }
    Ok(unsafe { std::slice::from_raw_parts(data, length) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_version_and_lifecycle_are_usable() {
        let mut version = ScVersion::default();
        assert_eq!(unsafe { sc_abi_version(&mut version) }, ScStatus::Ok);
        assert_eq!(version.major, ABI_MAJOR);
        let mut engine = 0;
        assert_eq!(
            unsafe { sc_engine_create(std::ptr::null(), &mut engine) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_start(engine) }, ScStatus::Ok);
        let mut task = 0;
        assert_eq!(unsafe { sc_task_create(engine, &mut task) }, ScStatus::Ok);
        let mut event = ScEvent::default();
        assert_eq!(
            unsafe { sc_event_poll(engine, &mut event, 0) },
            ScStatus::Ok
        );
        assert_eq!(event.kind, event_kind::TASK_CREATED);
        assert_eq!(unsafe { sc_task_cancel(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::InvalidHandle);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_engine_release(engine) },
            ScStatus::InvalidHandle
        );
    }

    #[test]
    fn null_and_bad_handles_are_reported() {
        assert_eq!(
            unsafe { sc_engine_create(std::ptr::null(), std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_engine_start(999_999) }, ScStatus::InvalidHandle);
    }

    #[test]
    fn preview_stream_reads_ranges_and_has_safe_lifecycle() {
        let bytes = b"abcdef";
        let mut stream = 0;
        assert_eq!(
            unsafe { sc_stream_preview_create(bytes.as_ptr(), bytes.len(), &mut stream) },
            ScStatus::Ok
        );
        let mut output = [0_u8; 4];
        let mut written = 0;
        assert_eq!(
            unsafe { sc_stream_read(stream, 1, output.as_mut_ptr(), output.len(), &mut written) },
            ScStatus::Ok
        );
        assert_eq!(&output[..written], b"bcde");
        assert_eq!(
            unsafe { sc_stream_read(stream, 6, output.as_mut_ptr(), output.len(), &mut written) },
            ScStatus::Ok
        );
        assert_eq!(written, 0);
        assert_eq!(
            unsafe { sc_stream_read(stream, 0, std::ptr::null_mut(), 0, &mut written) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_stream_close(stream) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_stream_read(stream, 0, output.as_mut_ptr(), 1, &mut written) },
            ScStatus::Closed
        );
        assert_eq!(unsafe { sc_stream_release(stream) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_stream_release(stream) },
            ScStatus::InvalidHandle
        );
    }

    #[test]
    fn explicit_seek_validates_output_handle_and_stream_family() {
        let mut stream = 0;
        assert_eq!(
            unsafe { sc_stream_preview_create(std::ptr::null(), 0, &mut stream) },
            ScStatus::Ok
        );
        let mut generation = 77_u64;
        assert_eq!(
            unsafe { sc_stream_seek(stream, 0, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_stream_seek(999_999, 0, &mut generation) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe { sc_stream_seek(stream, 0, &mut generation) },
            ScStatus::Unsupported
        );
        assert_eq!(generation, 77, "failed seek must not write output storage");
        assert_eq!(unsafe { sc_stream_release(stream) }, ScStatus::Ok);
    }

    #[test]
    fn preview_stream_validates_copy_and_cancel_inputs() {
        let mut stream = 0;
        assert_eq!(
            unsafe { sc_stream_preview_create(std::ptr::null(), 1, &mut stream) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_stream_preview_create(std::ptr::null(), 0, &mut stream) },
            ScStatus::Ok
        );
        let mut written = 0;
        assert_eq!(unsafe { sc_stream_cancel(stream) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_stream_read(stream, 0, std::ptr::null_mut(), 0, &mut written) },
            ScStatus::Closed
        );
        assert_eq!(
            unsafe { sc_stream_read(stream, 0, std::ptr::null_mut(), 1, &mut written) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_stream_release(stream) }, ScStatus::Ok);
    }

    #[test]
    fn last_error_is_readable_and_child_handles_are_retired_on_engine_close() {
        assert_eq!(unsafe { sc_engine_start(888_888) }, ScStatus::InvalidHandle);
        let mut buffer = [0_u8; 64];
        let mut length = 0_usize;
        assert_eq!(
            unsafe { sc_last_error_message(buffer.as_mut_ptr(), buffer.len(), &mut length) },
            ScStatus::Ok
        );
        assert_eq!(&buffer[..length], b"invalid engine handle");

        let mut engine = 0;
        assert_eq!(
            unsafe { sc_engine_create(std::ptr::null(), &mut engine) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_start(engine) }, ScStatus::Ok);
        let mut task = 0;
        assert_eq!(unsafe { sc_task_create(engine, &mut task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_close(engine) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_cancel(task) }, ScStatus::InvalidHandle);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    // Bounded, dependency-free property coverage for the preview ABI. Handles are numeric registry
    // tokens, so arbitrary tokens can be fuzzed in-process without dereferencing caller memory: the
    // contract is that they are validated and reported, never trusted.

    struct AbiRng(u64);

    impl AbiRng {
        fn new(seed: u64) -> Self {
            Self(seed | 1)
        }

        fn next_u64(&mut self) -> u64 {
            let mut value = self.0;
            value ^= value << 13;
            value ^= value >> 7;
            value ^= value << 17;
            self.0 = value;
            value
        }

        fn below(&mut self, bound: u64) -> u64 {
            if bound == 0 {
                0
            } else {
                self.next_u64() % bound
            }
        }
    }

    #[test]
    fn arbitrary_handle_tokens_are_rejected_without_a_panic() {
        // Only tokens outside any live range are used: this test shares one process-wide registry
        // with the other tests running in parallel, and a token that matches a live handle is a
        // legitimate call rather than a fuzz case.
        const LIVE_HANDLE_CEILING: u64 = 1 << 40;
        let handles = [0_u64, u64::MAX, u64::MAX - 1, LIVE_HANDLE_CEILING + 1];
        let mut rng = AbiRng::new(0xfeed_face_cafe_beef);
        for index in 0..2_000 {
            let handle = if index < handles.len() {
                handles[index]
            } else {
                rng.next_u64() | LIVE_HANDLE_CEILING
            };
            let mut state = 0_u32;
            let mut written = 0_usize;
            let mut buffer = [0_u8; 4];
            let statuses = [
                unsafe { sc_task_cancel(handle) },
                unsafe { sc_task_release(handle) },
                unsafe { sc_engine_start(handle) },
                unsafe { sc_engine_state(handle, &mut state) },
                unsafe { sc_engine_close(handle) },
                unsafe { sc_engine_release(handle) },
                unsafe { sc_stream_cancel(handle) },
                unsafe { sc_stream_close(handle) },
                unsafe { sc_stream_release(handle) },
                unsafe {
                    sc_stream_read(handle, 0, buffer.as_mut_ptr(), buffer.len(), &mut written)
                },
                unsafe { sc_handle_release(handle, 1) },
            ];
            for status in statuses {
                assert_ne!(status, ScStatus::Panic, "handle {handle} panicked");
                assert!(
                    matches!(
                        status,
                        ScStatus::InvalidHandle | ScStatus::InvalidArgument | ScStatus::Closed
                    ),
                    "handle {handle} produced {status:?}"
                );
            }
            // An unknown handle kind is rejected before any registry lookup.
            assert_eq!(
                unsafe { sc_handle_release(handle, 99) },
                ScStatus::InvalidArgument
            );
        }
        // The fuzzed tokens never entered a registry, so they stay invalid after the sweep.
        assert_eq!(
            unsafe { sc_task_release(u64::MAX) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe { sc_stream_release(u64::MAX) },
            ScStatus::InvalidHandle
        );
    }

    #[test]
    fn error_message_copy_never_writes_past_capacity() {
        // Provoke a real error message, then copy it into buffers of every interesting capacity.
        assert_eq!(
            unsafe { sc_task_cancel(123_456_789) },
            ScStatus::InvalidHandle
        );
        let mut full = vec![0_u8; 256];
        let mut length = 0_usize;
        assert_eq!(
            unsafe { sc_last_error_message(full.as_mut_ptr(), full.len(), &mut length) },
            ScStatus::Ok
        );
        assert!(length > 0 && length <= full.len());

        for capacity in 0..=length + 2 {
            // `0xAA` canaries make a one-byte overflow visible in the assertion below.
            let mut buffer = vec![0xAA_u8; capacity + 8];
            let mut reported = 0_usize;
            let status =
                unsafe { sc_last_error_message(buffer.as_mut_ptr(), capacity, &mut reported) };
            assert_eq!(
                reported, length,
                "capacity {capacity} reported the wrong length"
            );
            if capacity < length {
                assert_eq!(status, ScStatus::InvalidArgument);
            } else {
                assert_eq!(status, ScStatus::Ok);
                assert_eq!(&buffer[..length], &full[..length]);
            }
            for byte in &buffer[capacity..] {
                assert_eq!(*byte, 0xAA, "capacity {capacity} wrote past its buffer");
            }
        }
    }

    #[test]
    fn preview_stream_reads_are_clamped_for_arbitrary_positions() {
        let payload = b"abcdefghij";
        let mut stream = 0;
        assert_eq!(
            unsafe { sc_stream_preview_create(payload.as_ptr(), payload.len(), &mut stream) },
            ScStatus::Ok
        );

        let mut rng = AbiRng::new(0x0bad_c0de_dead_1234);
        for _ in 0..1_500 {
            let position = rng.below(32);
            let capacity = usize::try_from(rng.below(24)).unwrap_or(0);
            let mut buffer = vec![0xAA_u8; capacity + 4];
            let mut written = usize::MAX;
            let status = unsafe {
                sc_stream_read(
                    stream,
                    position,
                    buffer.as_mut_ptr(),
                    capacity,
                    &mut written,
                )
            };
            assert_eq!(status, ScStatus::Ok);
            assert!(
                written <= capacity,
                "wrote {written} into a {capacity}-byte buffer"
            );
            let expected_start = usize::try_from(position).unwrap_or(usize::MAX);
            let expected = payload.len().saturating_sub(expected_start).min(capacity);
            assert_eq!(written, expected);
            if written != 0 {
                assert_eq!(
                    &buffer[..written],
                    &payload[expected_start..expected_start + written]
                );
            }
            for byte in &buffer[capacity..] {
                assert_eq!(*byte, 0xAA, "read wrote past its buffer");
            }
        }

        // A position that cannot be represented is rejected rather than wrapped.
        let mut written = 0_usize;
        let mut buffer = [0_u8; 4];
        assert_eq!(
            unsafe {
                sc_stream_read(
                    stream,
                    u64::MAX,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut written,
                )
            },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_stream_release(stream) }, ScStatus::Ok);
    }

    #[test]
    fn event_overflow_has_a_distinct_status() {
        let options = ScEngineOptions { event_capacity: 1 };
        let mut engine = 0;
        assert_eq!(
            unsafe { sc_engine_create(&options, &mut engine) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_start(engine) }, ScStatus::Ok);
        let mut first = 0;
        let mut second = 0;
        assert_eq!(unsafe { sc_task_create(engine, &mut first) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_create(engine, &mut second) }, ScStatus::Ok);
        let mut event = ScEvent::default();
        assert_eq!(
            unsafe { sc_event_poll(engine, &mut event, 0) },
            ScStatus::EventOverflow
        );
        assert_eq!(unsafe { sc_task_release(first) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(second) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn chunk_checksum_and_verify_answer_with_one_steam_rule() {
        let payload = b"wallhub chunk fixture payload";
        assert_eq!(
            unsafe { sc_chunk_checksum(std::ptr::null(), 0, &mut 0_u32) },
            ScStatus::Ok
        );
        let mut actual = 0_u32;
        assert_eq!(
            unsafe { sc_chunk_checksum(payload.as_ptr(), payload.len(), &mut actual) },
            ScStatus::Ok
        );
        assert_eq!(actual, sc_depot::chunk_checksum(payload));

        let mut matches = 0xAA_u8;
        assert_eq!(
            unsafe { sc_chunk_verify(payload.as_ptr(), payload.len(), actual, &mut matches) },
            ScStatus::Ok
        );
        assert_eq!(matches, 1);
        assert_eq!(
            unsafe {
                sc_chunk_verify(
                    payload.as_ptr(),
                    payload.len(),
                    actual.wrapping_add(1),
                    &mut matches,
                )
            },
            ScStatus::Ok
        );
        assert_eq!(matches, 0);

        // A rejected call leaves the caller's output untouched.
        let mut untouched = 0xAA_u8;
        assert_eq!(
            unsafe { sc_chunk_verify(std::ptr::null(), 4, actual, &mut untouched) },
            ScStatus::InvalidArgument
        );
        assert_eq!(untouched, 0xAA);
    }

    #[test]
    fn chunk_decode_round_trips_plaintext_and_encrypted_payloads() {
        let key = [7_u8; 32];
        let iv = [9_u8; 16];
        let plaintext = b"wallhub chunk fixture payload".to_vec();
        let checksum = sc_depot::chunk_checksum(&plaintext);
        let uncompressed = u32::try_from(plaintext.len()).unwrap();

        // A payload without a container magic is stored bytes, with and without a key.
        for encrypted in [
            plaintext.clone(),
            sc_depot::encrypt_chunk_for_fixture(&plaintext, &key, &iv).unwrap(),
        ] {
            let key_bytes: &[u8] = if encrypted == plaintext { &[] } else { &key };
            let mut buffer = vec![0xAA_u8; plaintext.len() + 8];
            let mut written = usize::MAX;
            let status = unsafe {
                sc_chunk_decode(
                    encrypted.as_ptr(),
                    encrypted.len(),
                    key_bytes.as_ptr(),
                    key_bytes.len(),
                    checksum,
                    uncompressed,
                    buffer.as_mut_ptr(),
                    plaintext.len(),
                    &mut written,
                )
            };
            assert_eq!(status, ScStatus::Ok);
            assert_eq!(written, plaintext.len());
            assert_eq!(&buffer[..written], plaintext.as_slice());
            for byte in &buffer[plaintext.len()..] {
                assert_eq!(*byte, 0xAA, "decode wrote past its reported length");
            }
        }
    }

    #[test]
    fn chunk_decode_reports_required_length_without_partial_output() {
        let plaintext = b"wallhub short buffer fixture".to_vec();
        let checksum = sc_depot::chunk_checksum(&plaintext);
        let mut buffer = vec![0xAA_u8; 4];
        let mut written = usize::MAX;
        assert_eq!(
            unsafe {
                sc_chunk_decode(
                    plaintext.as_ptr(),
                    plaintext.len(),
                    std::ptr::null(),
                    0,
                    checksum,
                    u32::try_from(plaintext.len()).unwrap(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut written,
                )
            },
            ScStatus::BufferTooSmall
        );
        assert_eq!(written, plaintext.len());
        assert!(buffer.iter().all(|byte| *byte == 0xAA));

        // A mismatched checksum and an unusable key length are distinct, typed failures.
        let mut full = vec![0_u8; plaintext.len()];
        let mut written = 0_usize;
        assert_eq!(
            unsafe {
                sc_chunk_decode(
                    plaintext.as_ptr(),
                    plaintext.len(),
                    std::ptr::null(),
                    0,
                    checksum.wrapping_add(1),
                    u32::try_from(plaintext.len()).unwrap(),
                    full.as_mut_ptr(),
                    full.len(),
                    &mut written,
                )
            },
            ScStatus::Internal
        );
        assert_eq!(written, 0);
        assert_eq!(
            unsafe {
                sc_chunk_decode(
                    plaintext.as_ptr(),
                    plaintext.len(),
                    plaintext.as_ptr(),
                    16,
                    checksum,
                    u32::try_from(plaintext.len()).unwrap(),
                    full.as_mut_ptr(),
                    full.len(),
                    &mut written,
                )
            },
            ScStatus::InvalidArgument
        );
    }

    #[test]
    fn chunk_primitives_reject_null_outputs() {
        assert_eq!(
            unsafe { sc_chunk_checksum(std::ptr::null(), 0, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_chunk_verify(std::ptr::null(), 0, 0, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe {
                sc_chunk_decode(
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                )
            },
            ScStatus::InvalidArgument
        );
    }

    #[test]
    fn engine_settings_validate_before_touching_the_network() {
        // A struct below the minimum is rejected.
        let mut settings = ScEngineSettings {
            struct_size: 8,
            ..zeroed_settings()
        };
        let mut engine = 0_u64;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
            ScStatus::InvalidStructSize
        );

        // Session mode NONE needs no trust bundle and yields an engine without a session provider.
        settings = ScEngineSettings {
            struct_size: MIN_ENGINE_SETTINGS_SIZE,
            event_capacity: 8,
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
            ScStatus::Ok
        );
        let mut info = ScEngineInfo {
            struct_size: std::mem::size_of::<ScEngineInfo>() as u32,
            ..ScEngineInfo::default()
        };
        assert_eq!(
            unsafe { sc_engine_get_info(engine, &mut info) },
            ScStatus::Ok
        );
        assert_eq!(
            info.capabilities & capability::SESSION,
            0,
            "an engine without a provider must not advertise the session family"
        );
        let mut session = 0_u64;
        assert_eq!(
            unsafe { session::sc_session_create(engine, &mut session) },
            ScStatus::Unsupported
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A session mode without trust roots is rejected before any request is attempted.
        settings = ScEngineSettings {
            struct_size: MIN_ENGINE_SETTINGS_SIZE,
            event_capacity: 8,
            session_mode: sc_session_mode::ANONYMOUS,
            ..zeroed_settings()
        };
        let mut failed = 0_u64;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut failed) },
            ScStatus::InvalidArgument
        );
        settings.session_mode = sc_session_mode::ACCOUNT;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut failed) },
            ScStatus::InvalidArgument
        );

        // An unknown mode or transport is a caller error, not a silent default.
        settings.session_mode = 7;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut failed) },
            ScStatus::InvalidArgument
        );
        settings = ScEngineSettings {
            struct_size: MIN_ENGINE_SETTINGS_SIZE,
            event_capacity: 8,
            session_mode: sc_session_mode::ANONYMOUS,
            transport: 9,
            trust_roots_pem: b"x".as_ptr(),
            trust_roots_length: 1,
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut failed) },
            ScStatus::InvalidArgument
        );
        assert!(failed == 0, "a failed creation must not hand out a handle");
    }

    /// The device seed is the appended group that carries the host's device identity (ADR 0010): read only
    /// when the caller's struct covers it, and refused rather than ignored when it cannot form an identity.
    #[test]
    fn a_device_seed_is_read_only_from_a_struct_that_declares_it() {
        let mut engine = 0_u64;
        // A caller from the CM proxy layout keeps working: its smaller struct simply has no device seed.
        let through_cm_proxy = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_CM_PROXY,
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&through_cm_proxy, &mut engine) },
            ScStatus::Ok
        );
        assert_ne!(engine, 0);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A seed with no pointer is a caller error, not an identity-less logon.
        let null_seed = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            device_seed_length: 8,
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&null_seed, &mut engine) },
            ScStatus::InvalidArgument
        );

        // A seed beyond the bounded maximum is refused too, so a host learns instead of logging on without one.
        let oversized = vec![0x11_u8; 257];
        let too_long = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            device_seed: oversized.as_ptr(),
            device_seed_length: oversized.len(),
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&too_long, &mut engine) },
            ScStatus::InvalidArgument
        );

        // An accepted seed creates an engine exactly as before.
        let seed = b"wallhub-device-seed".to_vec();
        let usable = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            device_seed: seed.as_ptr(),
            device_seed_length: seed.len(),
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&usable, &mut engine) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    fn zeroed_settings() -> ScEngineSettings {
        ScEngineSettings {
            struct_size: 0,
            event_capacity: 0,
            trust_roots_pem: std::ptr::null(),
            trust_roots_length: 0,
            session_mode: 0,
            transport: 0,
            protocol_version: 0,
            connect_attempts: 0,
            connect_timeout_ms: 0,
            read_timeout_ms: 0,
            write_timeout_ms: 0,
            handshake_timeout_ms: 0,
            reserved0: 0,
            reserved1: 0,
            cm_candidates: std::ptr::null(),
            cm_candidates_length: 0,
            storage_root: std::ptr::null(),
            storage_root_length: 0,
            cdn_proxy: std::ptr::null(),
            cdn_proxy_length: 0,
            cm_proxy: std::ptr::null(),
            cm_proxy_length: 0,
            cm_proxy_authorization: std::ptr::null(),
            cm_proxy_authorization_length: 0,
            device_seed: std::ptr::null(),
            device_seed_length: 0,
            cdn_proxy_authorization: std::ptr::null(),
            cdn_proxy_authorization_length: 0,
        }
    }

    #[test]
    fn proxy_text_accepts_supported_uri_schemes_and_legacy_http() {
        let cases = [
            ("proxy.test:8080", sc_content::ProxyScheme::Http),
            ("http://proxy.test:8080", sc_content::ProxyScheme::Http),
            ("https://proxy.test:8443", sc_content::ProxyScheme::Https),
            ("socks://proxy.test:1080", sc_content::ProxyScheme::Socks5),
            ("socks5://proxy.test:1081", sc_content::ProxyScheme::Socks5),
        ];
        for (text, scheme) in cases {
            let cm = parse_proxy(text, "")
                .expect("CM proxy parse")
                .expect("CM proxy");
            assert_eq!(cm.scheme(), scheme, "CM proxy {text}");
            let cdn = parse_proxy_endpoint(text, "CDN proxy").expect("CDN proxy parse");
            assert_eq!(cdn, (scheme, "proxy.test".to_owned(), cm.port()));
        }
    }

    #[test]
    fn socks_proxy_authorization_is_rejected_for_cm_and_cdn() {
        let authorization = "Basic dXNlcjpwYXNz";
        assert_eq!(
            parse_proxy("socks5://proxy.test:1080", authorization),
            Err(ScStatus::InvalidArgument)
        );
        let diagnostic = last_error_message();
        assert!(!diagnostic.contains(authorization));

        let endpoint = parse_proxy_endpoint("socks://proxy.test:1080", "CDN proxy")
            .expect("SOCKS endpoint itself is valid");
        assert_eq!(endpoint.0, sc_content::ProxyScheme::Socks5);
        assert!(validate_proxy_authorization(endpoint.0, true, "CDN proxy").is_err());
    }

    /// A CM proxy group is read only when the declared size covers it, and its authorization cannot travel
    /// alone: a host that sends a credential without an endpoint is told so instead of being ignored.
    #[test]
    fn engine_settings_read_the_cm_proxy_group_by_declared_size() {
        let endpoint = "127.0.0.1:8080";
        let authorization = "Basic dXNlcjpwYXNz";

        let mut authorization_only = ScEngineSettings {
            cm_proxy: std::ptr::null(),
            cm_proxy_length: 0,
            cm_proxy_authorization: authorization.as_ptr(),
            cm_proxy_authorization_length: authorization.len(),
            ..zeroed_settings()
        };
        authorization_only.struct_size = SETTINGS_SIZE_THROUGH_DEVICE_SEED;
        let mut engine = 0_u64;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&authorization_only, &mut engine) },
            ScStatus::InvalidArgument
        );
        assert_eq!(engine, 0);
        // The rejected value is never echoed back to the caller that supplied it.
        let diagnostic = last_error_message();
        assert!(!diagnostic.contains(authorization));
        assert!(!diagnostic.is_empty());

        let mut usable = ScEngineSettings {
            cm_proxy: endpoint.as_ptr(),
            cm_proxy_length: endpoint.len(),
            cm_proxy_authorization: authorization.as_ptr(),
            cm_proxy_authorization_length: authorization.len(),
            ..zeroed_settings()
        };
        usable.struct_size = SETTINGS_SIZE_THROUGH_DEVICE_SEED;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&usable, &mut engine) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A caller from the layout before this group keeps working and simply has no proxy.
        let older = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_CDN_PROXY,
            ..usable
        };
        let mut older_engine = 0_u64;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&older, &mut older_engine) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(older_engine) }, ScStatus::Ok);
    }

    /// Reads the redacted diagnostic the ABI keeps for the calling thread.
    fn last_error_message() -> String {
        let mut buffer = vec![0_u8; 512];
        let mut length = 0_usize;
        let status =
            unsafe { sc_last_error_message(buffer.as_mut_ptr(), buffer.len(), &mut length) };
        assert_eq!(status, ScStatus::Ok);
        buffer.truncate(length);
        String::from_utf8_lossy(&buffer).into_owned()
    }

    #[test]
    fn engine_settings_reject_oversized_text_before_reading_caller_memory() {
        let dangling = std::ptr::NonNull::<u8>::dangling().as_ptr().cast_const();
        let mut engine = 0_u64;

        for settings in [
            ScEngineSettings {
                struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
                storage_root: dangling,
                storage_root_length: MAX_STORAGE_ROOT_BYTES + 1,
                ..zeroed_settings()
            },
            ScEngineSettings {
                struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
                cdn_proxy: dangling,
                cdn_proxy_length: MAX_SETTINGS_TEXT_BYTES + 1,
                ..zeroed_settings()
            },
            ScEngineSettings {
                struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
                cm_proxy: dangling,
                cm_proxy_length: MAX_SETTINGS_TEXT_BYTES + 1,
                ..zeroed_settings()
            },
            ScEngineSettings {
                struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
                cm_proxy_authorization: dangling,
                cm_proxy_authorization_length: MAX_PROXY_AUTHORIZATION_BYTES + 1,
                ..zeroed_settings()
            },
        ] {
            assert_eq!(
                unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
                ScStatus::InvalidArgument
            );
            assert_eq!(engine, 0);
        }
    }

    #[test]
    fn engine_settings_bound_candidate_bytes_count_and_line_length() {
        let dangling = std::ptr::NonNull::<u8>::dangling().as_ptr().cast_const();
        let mut engine = 0_u64;
        let oversized_total = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            cm_candidates: dangling,
            cm_candidates_length: MAX_CM_CANDIDATE_TOTAL_BYTES + 1,
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&oversized_total, &mut engine) },
            ScStatus::InvalidArgument
        );

        let oversized_line = format!("{}:443", "x".repeat(MAX_CM_CANDIDATE_LINE_BYTES));
        let settings = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            cm_candidates: oversized_line.as_ptr(),
            cm_candidates_length: oversized_line.len(),
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
            ScStatus::InvalidArgument
        );

        let too_many = "a:1\n".repeat(MAX_CM_CANDIDATE_COUNT + 1);
        let settings = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            cm_candidates: too_many.as_ptr(),
            cm_candidates_length: too_many.len(),
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
            ScStatus::InvalidArgument
        );
    }

    #[test]
    fn engine_settings_accept_a_host_route_and_keep_the_earlier_layout_working() {
        // The first release's size is still accepted; the appended candidate list is then simply absent.
        let prefix_only = ScEngineSettings {
            struct_size: MIN_ENGINE_SETTINGS_SIZE,
            event_capacity: 8,
            ..zeroed_settings()
        };
        let mut engine = 0_u64;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&prefix_only, &mut engine) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        // A malformed candidate list is a caller error, whether the port is not a number, the host is empty,
        // the port is zero, or the entry has no port at all.
        let malformed = [
            "cm.invalid:not-a-port",
            ":27017",
            "cm.invalid:0",
            "cm.invalid",
        ];
        for entry in malformed {
            let settings = ScEngineSettings {
                struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
                event_capacity: 8,
                session_mode: sc_session_mode::ANONYMOUS,
                trust_roots_pem: b"x".as_ptr(),
                trust_roots_length: 1,
                cm_candidates: entry.as_ptr(),
                cm_candidates_length: entry.len(),
                ..zeroed_settings()
            };
            assert_eq!(
                unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
                ScStatus::InvalidArgument,
                "candidate {entry} must be rejected"
            );
        }

        // A well-formed list parses, including a bracketed IPv6 literal and a comment line.
        let list = "# route supplied by the host\n127.0.0.1:27017\n[::1]:27018\n";
        let parsed = parse_cm_candidates(list.as_ptr(), list.len()).expect("parsed");
        assert_eq!(
            parsed,
            vec![("127.0.0.1".to_owned(), 27017), ("::1".to_owned(), 27018)]
        );
        assert!(parse_cm_candidates(std::ptr::null(), 0)
            .expect("empty")
            .is_empty());
    }

    /// The Workshop family reports what the provider can serve and what this ABI can call, and an engine with no
    /// provider says so instead of answering with an empty report.
    #[test]
    fn workshop_capabilities_are_reported_or_refused() {
        let engine =
            ContentEngine::new(sc_content::ContentEngineOptions::default()).expect("engine");
        let token =
            register_engine_for_test(engine, Arc::new(session::SlotPasswordProvider::new()))
                .expect("registered");
        let mut report = ScWorkshopCapabilityReport {
            struct_size: std::mem::size_of::<ScWorkshopCapabilityReport>() as u32,
            ..ScWorkshopCapabilityReport::default()
        };
        // No Workshop provider: unsupported, and nothing is written into the report.
        assert_eq!(
            unsafe { sc_workshop_capabilities(token, &mut report) },
            ScStatus::Unsupported
        );
        assert_eq!(report.provider, 0);

        // A short struct is refused before the provider is consulted.
        report.struct_size = 8;
        assert_eq!(
            unsafe { sc_workshop_capabilities(token, &mut report) },
            ScStatus::InvalidStructSize
        );

        // A null output is a caller error too.
        assert_eq!(
            unsafe { sc_workshop_capabilities(token, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// The Workshop mutations follow the same rules as every other op: the request and the output are
    /// validated first, a provider-less engine reports unsupported, and the negotiation call now advertises
    /// exactly the two operations this release implements.
    #[test]
    fn workshop_mutations_are_validated_and_advertised() {
        let engine =
            ContentEngine::new(sc_content::ContentEngineOptions::default()).expect("engine");
        let token =
            register_engine_for_test(engine, Arc::new(session::SlotPasswordProvider::new()))
                .expect("registered");

        let mut request = ScWorkshopInteractionRequest {
            struct_size: std::mem::size_of::<ScWorkshopInteractionRequest>() as u32,
            item_id: 42,
            account_id: 7,
            enabled: 1,
            ..ScWorkshopInteractionRequest::default()
        };
        let mut state = ScWorkshopInteractionState {
            struct_size: std::mem::size_of::<ScWorkshopInteractionState>() as u32,
            ..ScWorkshopInteractionState::default()
        };
        assert_eq!(
            unsafe { sc_workshop_set_subscribed(token, &request, &mut state) },
            ScStatus::Unsupported
        );
        assert_eq!(
            unsafe { sc_workshop_set_favorited(token, &request, &mut state) },
            ScStatus::Unsupported
        );

        // A zero item or account is a caller error before the provider is consulted.
        request.item_id = 0;
        assert_eq!(
            unsafe { sc_workshop_set_subscribed(token, &request, &mut state) },
            ScStatus::InvalidArgument
        );
        request.item_id = 42;
        // A short request or output struct is refused rather than guessed.
        request.struct_size = 4;
        assert_eq!(
            unsafe { sc_workshop_set_subscribed(token, &request, &mut state) },
            ScStatus::InvalidStructSize
        );
        request.struct_size = std::mem::size_of::<ScWorkshopInteractionRequest>() as u32;
        state.struct_size = 4;
        assert_eq!(
            unsafe { sc_workshop_set_subscribed(token, &request, &mut state) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    /// A depot-backed range stream is gated on the data plane, and its request is validated first, so a host
    /// that has no `RANGE_STREAM` capability learns that instead of receiving an unusable handle.
    #[test]
    fn a_stream_request_is_validated_and_gated_on_the_data_plane() {
        let engine =
            ContentEngine::new(sc_content::ContentEngineOptions::default()).expect("engine");
        let token =
            register_engine_for_test(engine, Arc::new(session::SlotPasswordProvider::new()))
                .expect("registered");

        let path = "video/a.bin";
        let mut request = ScStreamRequest {
            struct_size: std::mem::size_of::<ScStreamRequest>() as u32,
            app_id: 7,
            depot_id: 8,
            manifest_id: 9,
            file_path: path.as_ptr(),
            file_path_length: path.len(),
            ..ScStreamRequest::default()
        };
        let mut stream = 0_u64;
        // No data plane: unsupported, and no handle.
        assert_eq!(
            unsafe { sc_stream_open(token, &request, &mut stream) },
            ScStatus::Unsupported
        );
        assert_eq!(stream, 0);

        // An excessive retry setting is rejected before capability lookup or network work.
        request.retry_limit = sc_content::MAX_STREAM_RETRY_LIMIT + 1;
        assert_eq!(
            unsafe { sc_stream_open(token, &request, &mut stream) },
            ScStatus::InvalidArgument
        );
        assert_eq!(stream, 0);
        request.retry_limit = 0;

        // A missing file path is a caller error before any capability is consulted.
        request.file_path_length = 0;
        assert_eq!(
            unsafe { sc_stream_open(token, &request, &mut stream) },
            ScStatus::InvalidArgument
        );
        request.file_path_length = path.len();

        // A declared size below this family's struct is refused rather than guessed.
        request.struct_size = 8;
        assert_eq!(
            unsafe { sc_stream_open(token, &request, &mut stream) },
            ScStatus::InvalidStructSize
        );
        request.struct_size = std::mem::size_of::<ScStreamRequest>() as u32;

        // A zero app or depot is refused too.
        request.depot_id = 0;
        assert_eq!(
            unsafe { sc_stream_open(token, &request, &mut stream) },
            ScStatus::InvalidArgument
        );

        // The preview family still serves reads, so the two stream bodies share one read path.
        let payload = b"preview-bytes";
        assert_eq!(
            unsafe { sc_stream_preview_create(payload.as_ptr(), payload.len(), &mut stream) },
            ScStatus::Ok
        );
        let mut buffer = [0_u8; 5];
        let mut written = 0_usize;
        assert_eq!(
            unsafe { sc_stream_read(stream, 2, buffer.as_mut_ptr(), buffer.len(), &mut written) },
            ScStatus::Ok
        );
        assert_eq!(written, 5);
        // "preview-bytes" from offset 2, so the same read path the depot body uses is exercised here.
        assert_eq!(&buffer, b"eview");
        assert_eq!(unsafe { sc_stream_release(stream) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);
    }

    #[test]
    fn releasing_an_engine_removes_its_owned_streams() {
        let engine =
            ContentEngine::new(sc_content::ContentEngineOptions::default()).expect("engine");
        let owner =
            register_engine_for_test(engine, Arc::new(session::SlotPasswordProvider::new()))
                .expect("registered");
        let stream = next_handle().expect("stream token");
        assert!(streams()
            .lock()
            .expect("stream registry")
            .insert(
                stream,
                Arc::new(StreamEntry {
                    owner: Some(owner),
                    state: Mutex::new(StreamState {
                        body: StreamBody::Preview { bytes: vec![1] },
                        closed: false,
                        cancelled: false,
                    }),
                    _cache_permit: Mutex::new(None),
                    cancelled: sc_content::ContentStreamCancellation::default(),
                    closed: Arc::new(AtomicBool::new(false)),
                }),
            )
            .is_none());

        assert_eq!(unsafe { sc_engine_release(owner) }, ScStatus::Ok);
        assert_eq!(
            unsafe { sc_stream_release(stream) },
            ScStatus::InvalidHandle
        );
    }

    /// A resolution failure is translated from the family the failing stage published: caller input is
    /// `InvalidArgument`, cancellation is `Closed`, and service-side manifest failure stays `Internal`.
    #[test]
    fn a_resolution_failure_maps_from_its_own_family() {
        let sdk = |code| sc_content::ContentError::Sdk(sc_types::SdkError::new(code, "diagnostic"));
        assert_eq!(
            status_for_content_error(&sdk(sc_types::ErrorCode::InvalidInput)),
            ScStatus::InvalidArgument
        );
        assert_eq!(
            status_for_content_error(&sdk(sc_types::ErrorCode::ManifestUnavailable)),
            ScStatus::Internal
        );
        assert_eq!(
            status_for_content_error(&sdk(sc_types::ErrorCode::Cancelled)),
            ScStatus::Closed
        );
        assert_eq!(
            status_for_content_error(&sdk(sc_types::ErrorCode::CdnUnavailable)),
            ScStatus::Internal
        );
        assert_eq!(
            status_for_content_error(&sc_content::ContentError::Closed),
            ScStatus::Closed
        );
    }

    #[test]
    fn a_cdn_proxy_and_storage_root_are_validated_before_any_network_work() {
        let engine =
            ContentEngine::new(sc_content::ContentEngineOptions::default()).expect("engine");
        let token =
            register_engine_for_test(engine, Arc::new(session::SlotPasswordProvider::new()))
                .expect("registered");
        assert_eq!(unsafe { sc_engine_release(token) }, ScStatus::Ok);

        // A malformed proxy is a caller error even when the session mode is NONE, because the host asked for a
        // data plane it cannot use.
        let proxy = "not-a-proxy";
        let settings = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            event_capacity: 8,
            session_mode: sc_session_mode::ANONYMOUS,
            trust_roots_pem: b"x".as_ptr(),
            trust_roots_length: 1,
            cdn_proxy: proxy.as_ptr(),
            cdn_proxy_length: proxy.len(),
            ..zeroed_settings()
        };
        let mut engine = 0_u64;
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
            ScStatus::InvalidArgument
        );
        let default_http = parse_proxy_endpoint("cdn.invalid:443", "CDN proxy").expect("parsed");
        assert_eq!(default_http.1, "cdn.invalid");
        assert_eq!(default_http.2, 443);
        let ipv6 = parse_proxy_endpoint("http://[::1]:8080", "CDN proxy").expect("parsed");
        assert_eq!(ipv6.1, "::1");
        assert_eq!(ipv6.2, 8080);
        assert!(parse_proxy_endpoint("cdn.invalid:0", "CDN proxy").is_err());
        assert!(parse_proxy_endpoint("cdn.invalid", "CDN proxy").is_err());

        // A storage root without an account session is refused rather than silently ignored.
        let root = "/tmp/sc-no-session";
        let settings = ScEngineSettings {
            struct_size: SETTINGS_SIZE_THROUGH_DEVICE_SEED,
            event_capacity: 8,
            session_mode: sc_session_mode::NONE,
            storage_root: root.as_ptr(),
            storage_root_length: root.len(),
            ..zeroed_settings()
        };
        assert_eq!(
            unsafe { sc_engine_create_with_settings(&settings, &mut engine) },
            ScStatus::Unsupported
        );
    }

    #[test]
    fn frame_features_and_engine_info_negotiate_without_overclaiming() {
        let mut features = 0_u64;
        assert_eq!(unsafe { sc_abi_features(&mut features) }, ScStatus::Ok);
        assert_eq!(
            features,
            feature::CHUNK_PRIMITIVES | feature::STRUCT_SIZE_VALIDATION | feature::CAPABILITY_QUERY
        );
        assert_eq!(
            unsafe { sc_abi_features(std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );

        let mut engine = 0_u64;
        assert_eq!(
            unsafe { sc_engine_create(std::ptr::null(), &mut engine) },
            ScStatus::Ok
        );
        let size = std::mem::size_of::<ScEngineInfo>() as u32;

        let mut info = ScEngineInfo {
            struct_size: size,
            ..ScEngineInfo::default()
        };
        assert_eq!(
            unsafe { sc_engine_get_info(engine, &mut info) },
            ScStatus::Ok
        );
        assert_eq!(info.abi_major, u32::from(ABI_MAJOR));
        assert_eq!(info.abi_minor, u32::from(ABI_MINOR));
        assert_eq!(info.engine_state, 0);
        assert_eq!(
            info.features & feature::CHUNK_PRIMITIVES,
            feature::CHUNK_PRIMITIVES
        );
        assert_eq!(info.capabilities, ENGINE_CAPABILITIES);
        for family in [
            capability::SESSION,
            capability::RESOLUTION,
            capability::DOWNLOAD_CONTROL,
            capability::RANGE_STREAM,
            capability::WORKSHOP,
            capability::PLAYER,
        ] {
            assert_eq!(
                info.capabilities & family,
                0,
                "a session-backed family bit must not be set on an engine with no provider or plane"
            );
        }

        // A struct smaller than the library knows is rejected without touching the caller's bytes.
        let mut small = ScEngineInfo {
            struct_size: 8,
            ..ScEngineInfo::default()
        };
        let untouched = small;
        assert_eq!(
            unsafe { sc_engine_get_info(engine, &mut small) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(small, untouched);

        // A larger struct is accepted and the caller's trailing bytes stay untouched.
        let mut storage = vec![u64::MAX; (size as usize + 32) / 8];
        let pointer = storage.as_mut_ptr().cast::<ScEngineInfo>();
        unsafe { std::ptr::write(pointer.cast::<u32>(), size + 32) };
        assert_eq!(unsafe { sc_engine_get_info(engine, pointer) }, ScStatus::Ok);
        let tail = size as usize / 8;
        assert!(
            storage[tail..].iter().all(|slot| *slot == u64::MAX),
            "the library wrote past the struct it knows"
        );

        assert_eq!(
            unsafe { sc_engine_get_info(0xfeed_beef, &mut info) },
            ScStatus::InvalidHandle
        );
        assert_eq!(
            unsafe { sc_engine_get_info(engine, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn diagnostic_text_never_carries_caller_bytes() {
        let mut key = [0x41_u8; 32];
        key[..16].copy_from_slice(b"CANARY-KEY-LEAK!");
        let payload = b"WALLHUB-PAYLOAD-MARKER";
        let mut out = vec![0_u8; payload.len()];
        let mut written = 0_usize;
        assert_eq!(
            unsafe {
                sc_chunk_decode(
                    payload.as_ptr(),
                    payload.len(),
                    key.as_ptr(),
                    key.len(),
                    0,
                    u32::try_from(payload.len()).unwrap(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                )
            },
            ScStatus::Internal
        );

        let mut buffer = [0_u8; 512];
        let mut length = 0_usize;
        assert_eq!(
            unsafe { sc_last_error_message(buffer.as_mut_ptr(), buffer.len(), &mut length) },
            ScStatus::Ok
        );
        let text = std::str::from_utf8(&buffer[..length.min(buffer.len())]).unwrap_or_default();
        assert!(
            !text.is_empty(),
            "a failure must leave a diagnostic message"
        );
        assert!(
            !text.contains("CANARY-KEY-LEAK"),
            "diagnostic text carried key material: {text}"
        );
        assert!(
            !text.contains("WALLHUB-PAYLOAD-MARKER"),
            "diagnostic text carried payload bytes: {text}"
        );
    }

    #[test]
    fn independent_handles_are_safe_from_several_threads() {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    let mut engine = 0_u64;
                    assert_eq!(
                        unsafe { sc_engine_create(std::ptr::null(), &mut engine) },
                        ScStatus::Ok
                    );
                    assert_eq!(unsafe { sc_engine_start(engine) }, ScStatus::Ok);
                    let mut info = ScEngineInfo {
                        struct_size: std::mem::size_of::<ScEngineInfo>() as u32,
                        ..ScEngineInfo::default()
                    };
                    assert_eq!(
                        unsafe { sc_engine_get_info(engine, &mut info) },
                        ScStatus::Ok
                    );
                    assert_eq!(info.engine_state, 1);
                    let mut checksum = 0_u32;
                    assert_eq!(
                        unsafe { sc_chunk_checksum(b"thread".as_ptr(), 6, &mut checksum) },
                        ScStatus::Ok
                    );
                    assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
                })
            })
            .collect();
        for worker in workers {
            worker.join().expect("an engine thread panicked");
        }
    }
}
