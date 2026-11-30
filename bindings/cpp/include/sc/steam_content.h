#ifndef SC_STEAM_CONTENT_H
#define SC_STEAM_CONTENT_H

#include <stddef.h>
#include <stdint.h>

#if defined(SC_STATIC)
#define SC_API
#elif defined(_WIN32)
#define SC_API __declspec(dllimport)
#else
#define SC_API __attribute__((visibility("default")))
#endif

#ifdef __cplusplus
extern "C" {
#endif

typedef uint64_t sc_engine_handle;
typedef uint64_t sc_session_handle;
typedef uint64_t sc_task_handle;
typedef uint64_t sc_stream_handle;
typedef uint64_t sc_manifest_list_handle;
typedef uint64_t sc_player_profiles_handle;

typedef int32_t sc_status;
/* Compile-time constants for callers that negotiate with sc_abi_version. */
enum {
  SC_ABI_MAJOR = 0,
  SC_ABI_MINOR = 49,
};
enum {
  SC_STATUS_OK = 0,
  SC_STATUS_NO_EVENT = 1,
  SC_STATUS_INVALID_ARGUMENT = 2,
  SC_STATUS_INVALID_HANDLE = 3,
  SC_STATUS_CLOSED = 4,
  SC_STATUS_INTERNAL = 5,
  SC_STATUS_PANIC = 6,
  SC_STATUS_EVENT_OVERFLOW = 7,
  SC_STATUS_BUFFER_TOO_SMALL = 8,
  SC_STATUS_INVALID_STRUCT_SIZE = 9,
  SC_STATUS_UNSUPPORTED = 10,
};
/* What the ABI provides, independent of engine state (ADR 0024). */
enum {
  SC_FEATURE_CHUNK_PRIMITIVES = 1u << 0,
  SC_FEATURE_STRUCT_SIZE_VALIDATION = 1u << 1,
  SC_FEATURE_CAPABILITY_QUERY = 1u << 2,
};
/* What an engine can do. A bit is set only when the family is implemented (ADR 0024). */
enum {
  SC_CAPABILITY_TASK_HANDLES = 1u << 0,
  SC_CAPABILITY_PREVIEW_STREAM = 1u << 1,
  SC_CAPABILITY_SESSION = 1u << 2,
  SC_CAPABILITY_RESOLUTION = 1u << 3,
  SC_CAPABILITY_DOWNLOAD_CONTROL = 1u << 4,
  SC_CAPABILITY_RANGE_STREAM = 1u << 5,
  SC_CAPABILITY_WORKSHOP = 1u << 6,
  /* Set only when a session-backed player plane is installed (ADR 0032). A host that finds it clear reports
     unsupported instead of reading an empty persona. */
  SC_CAPABILITY_PLAYER = 1u << 7,
};
/* Event kinds returned by sc_event_poll. */
enum {
  SC_EVENT_TASK_CREATED = 1,
  SC_EVENT_TASK_CANCELLED = 2,
  SC_EVENT_TASK_CLOSED = 3,
  SC_EVENT_STREAM_CREATED = 4,
  SC_EVENT_STREAM_CANCELLED = 5,
  SC_EVENT_STREAM_CLOSED = 6,
  SC_EVENT_ENGINE_CLOSED = 7,
};
/* How an engine obtains a session (ADR 0025). */
enum {
  SC_SESSION_MODE_NONE = 0,
  SC_SESSION_MODE_ANONYMOUS = 1,
  SC_SESSION_MODE_ACCOUNT = 2,
};
/* Transport used for a bootstrapped session. */
enum {
  SC_SESSION_TRANSPORT_STEAM3 = 0,
  SC_SESSION_TRANSPORT_WEBSOCKET = 1,
};
/* Session operations reported per session handle (ADR 0025). */
enum {
  SC_SESSION_CAPABILITY_STATE = 1u << 0,
  SC_SESSION_CAPABILITY_EVENTS = 1u << 1,
  SC_SESSION_CAPABILITY_ANONYMOUS_LOGIN = 1u << 2,
  SC_SESSION_CAPABILITY_ACCOUNT_LOGIN = 1u << 3,
  SC_SESSION_CAPABILITY_CHALLENGE_RESPONSE = 1u << 4,
  SC_SESSION_CAPABILITY_LOGOUT = 1u << 5,
  SC_SESSION_CAPABILITY_RECONNECT = 1u << 6,
  SC_SESSION_CAPABILITY_RESTORE = 1u << 7,
  SC_SESSION_CAPABILITY_MAINTENANCE = 1u << 8,
};
/* Session event kinds. Appended, never renumbered. */
enum {
  SC_SESSION_EVENT_STATE_CHANGED = 1,
  SC_SESSION_EVENT_HEARTBEAT = 2,
  SC_SESSION_EVENT_AUTHENTICATION_CHALLENGE = 3,
  SC_SESSION_EVENT_PENDING_FAILED = 4,
  SC_SESSION_EVENT_LOGGED_OUT = 5,
  SC_SESSION_EVENT_COMMAND_FAILED = 6,
};
/* Authentication challenge kinds. */
enum {
  SC_SESSION_CHALLENGE_NONE = 0,
  SC_SESSION_CHALLENGE_EMAIL = 1,
  SC_SESSION_CHALLENGE_MOBILE = 2,
  SC_SESSION_CHALLENGE_DEVICE_CONFIRMATION = 3,
  SC_SESSION_CHALLENGE_QR = 4,
};
/* Challenge text fields for sc_session_challenge_text. A QR URI is a secret; never log it. */
enum {
  SC_SESSION_CHALLENGE_FIELD_ID = 0,
  SC_SESSION_CHALLENGE_FIELD_QR_URI = 1,
};
/* Stable failure ordinals carried by SC_SESSION_EVENT_COMMAND_FAILED. */
enum {
  SC_SESSION_FAILURE_NONE = 0,
  SC_SESSION_FAILURE_INVALID_INPUT = 1,
  SC_SESSION_FAILURE_AUTHENTICATION_FAILED = 2,
  SC_SESSION_FAILURE_NETWORK = 3,
  SC_SESSION_FAILURE_UNSUPPORTED = 4,
  SC_SESSION_FAILURE_SESSION_EXPIRED = 5,
  SC_SESSION_FAILURE_CANCELLED = 6,
  SC_SESSION_FAILURE_INTERNAL = 7,
  SC_SESSION_FAILURE_PROTOCOL_ADAPTER = 8,
  SC_SESSION_FAILURE_RATE_LIMITED = 9,
};
/* What one host-scheduled maintenance step did. Appended, never renumbered. */
enum {
  SC_SESSION_MAINTENANCE_IDLE = 0,
  SC_SESSION_MAINTENANCE_HEARTBEAT_SENT = 1,
  SC_SESSION_MAINTENANCE_TIMED_OUT = 2,
  SC_SESSION_MAINTENANCE_RECONNECTED = 3,
  SC_SESSION_MAINTENANCE_SESSION_ENDED = 4,
};
/* What one host-scheduled drain found. Appended, never renumbered. */
enum {
  SC_SESSION_PUMP_IDLE = 0,
  SC_SESSION_PUMP_READ = 1,
};
/* How a pending logon challenge may be confirmed. The values are what sc_session_choose_guard takes; the
   bits are what sc_session_guard_choices reports. */
enum {
  SC_SESSION_GUARD_EMAIL_CODE = 1,
  SC_SESSION_GUARD_DEVICE_CODE = 2,
  SC_SESSION_GUARD_DEVICE_CONFIRMATION = 3,
  SC_SESSION_GUARD_EMAIL_CODE_BIT = 1u << 0,
  SC_SESSION_GUARD_DEVICE_CODE_BIT = 1u << 1,
  SC_SESSION_GUARD_DEVICE_CONFIRMATION_BIT = 1u << 2,
};
/* Download task states, mirroring the Rust task state. Appended, never renumbered. */
enum {
  SC_TASK_STATE_QUEUED = 0,
  SC_TASK_STATE_RESOLVING = 1,
  SC_TASK_STATE_AUTHENTICATING = 2,
  SC_TASK_STATE_DOWNLOADING = 3,
  SC_TASK_STATE_PAUSED = 4,
  SC_TASK_STATE_VERIFYING = 5,
  SC_TASK_STATE_COMMITTING = 6,
  SC_TASK_STATE_COMPLETED = 7,
  SC_TASK_STATE_FAILED = 8,
  SC_TASK_STATE_CANCELLED = 9,
};
/* Task event kinds, appended after the runtime lifecycle kinds 1..7. */
enum {
  SC_TASK_EVENT_PHASE_CHANGED = 8,
  SC_TASK_EVENT_MANIFEST_RESOLVED = 9,
  SC_TASK_EVENT_CHUNK_PROGRESS = 10,
  SC_TASK_EVENT_CHECKPOINT_COMMITTED = 11,
  SC_TASK_EVENT_RETRY_SCHEDULED = 12,
  SC_TASK_EVENT_THROUGHPUT_UPDATED = 13,
  SC_TASK_EVENT_COMPLETED = 14,
  SC_TASK_EVENT_FAILED = 15,
  SC_TASK_EVENT_CANCELLED = 16,
  SC_TASK_EVENT_PAUSED = 17,
  SC_TASK_EVENT_RESUMED = 18,
  SC_TASK_EVENT_PREPARATION_RESOLUTION_STARTED = 19,
  SC_TASK_EVENT_PREPARATION_MANIFEST_REQUEST_CODE_READY = 20,
  SC_TASK_EVENT_PREPARATION_CONTENT_SERVERS_READY = 21,
  SC_TASK_EVENT_PREPARATION_DEPOT_KEY_READY = 22,
  SC_TASK_EVENT_PREPARATION_CDN_TOKENS_READY = 23,
  SC_TASK_EVENT_PREPARATION_MANIFEST_FETCHED = 24,
  SC_TASK_EVENT_PREPARATION_MANIFEST_DECODED = 25,
  SC_TASK_EVENT_PREPARATION_EXECUTION_ADMITTED = 26,
  SC_TASK_EVENT_PREPARATION_RESUME_SCAN_COMPLETED = 27,
  SC_TASK_EVENT_PREPARATION_FIRST_NETWORK_RECEIVED = 28,
  SC_TASK_EVENT_PREPARATION_FIRST_WRITE_COMPLETED = 29,
  SC_TASK_EVENT_PREPARATION_FIRST_CHECKPOINT_COMPLETED = 30,
};
/* Stable task failure ordinals, so a host switches on a number rather than on text. */
enum {
  SC_TASK_FAILURE_NONE = 0,
  SC_TASK_FAILURE_CANCELLED = 1,
  SC_TASK_FAILURE_NETWORK = 2,
  SC_TASK_FAILURE_STORAGE = 3,
  SC_TASK_FAILURE_CONTENT_CORRUPTED = 4,
  SC_TASK_FAILURE_AUTHORIZATION = 5,
  SC_TASK_FAILURE_INVALID_INPUT = 6,
  SC_TASK_FAILURE_INTERNAL = 7,
  SC_TASK_FAILURE_CDN_REFUSED = 8,
  SC_TASK_FAILURE_NO_PROGRESS = 9,
  SC_TASK_FAILURE_ABORT_TIMEOUT = 10,
  SC_TASK_FAILURE_SESSION_GENERATION_LOST = 11,
  SC_TASK_FAILURE_CONTENT_DIRECTORY_UNAVAILABLE = 12,
  SC_TASK_FAILURE_MANIFEST_TRANSPORT_UNAVAILABLE = 13,
};

/* Session lifecycle states. */
enum {
  SC_SESSION_STATE_DISCONNECTED = 0,
  SC_SESSION_STATE_CONNECTING = 1,
  SC_SESSION_STATE_CONNECTED = 2,
  SC_SESSION_STATE_AUTHENTICATING = 3,
  SC_SESSION_STATE_AUTHENTICATED = 4,
  SC_SESSION_STATE_RECONNECTING = 5,
  SC_SESSION_STATE_CLOSED = 6,
};

typedef struct sc_version {
  uint16_t major;
  uint16_t minor;
  uint16_t patch;
  uint16_t reserved;
} sc_version;

typedef struct sc_engine_options {
  uint32_t event_capacity;
} sc_engine_options;

typedef struct sc_event {
  uint32_t kind;
  uint64_t id;
  uint64_t value;
} sc_event;

/* Versioned engine settings: the caller sets struct_size to sizeof(sc_engine_settings).
   A zero numeric field means the library default. trust_roots_pem is required whenever
   session_mode is not SC_SESSION_MODE_NONE; there is no permissive or plaintext fallback. */
typedef struct sc_engine_settings {
  uint32_t struct_size;
  uint32_t event_capacity;
  const uint8_t* trust_roots_pem;
  size_t trust_roots_length;
  uint32_t session_mode;
  uint32_t transport;
  uint32_t protocol_version;
  uint32_t connect_attempts;
  uint32_t connect_timeout_ms;
  uint32_t read_timeout_ms;
  uint32_t write_timeout_ms;
  uint32_t handshake_timeout_ms;
  uint32_t reserved0;
  uint32_t reserved1;
  /* Appended after the first release: newline-separated host:port CM endpoints. A non-empty list skips
     CM discovery entirely, which is how a host supplies its own route. A caller compiled against the
     earlier layout passes the smaller struct_size and these fields are simply absent. */
  const uint8_t* cm_candidates;
  size_t cm_candidates_length;
  /* Appended next: the storage root for the Rust-owned data plane and an optional CDN proxy. Legacy
     host:port means HTTP; http://, https://, socks://, and socks5:// select the explicit transport.
     A non-empty storage root installs the data plane, so DOWNLOAD_CONTROL becomes available. */
  const uint8_t* storage_root;
  size_t storage_root_length;
  const uint8_t* cdn_proxy;
  size_t cdn_proxy_length;
  /* Appended next: an optional CM proxy in the same legacy/URI forms as cdn_proxy. HTTP(S) proxies receive
     CONNECT; HTTPS proxy certificates and the final Steam origin certificate are both verified. socks:// and
     socks5:// mean credentialless SOCKS5 with proxy-side DNS. Proxy-Authorization is valid only for HTTP(S),
     is sent only to that proxy, and is never logged, echoed, or retained in a durable artifact. */
  const uint8_t* cm_proxy;
  size_t cm_proxy_length;
  const uint8_t* cm_proxy_authorization;
  size_t cm_proxy_authorization_length;
  /* Appended next: the host-owned device seed, as raw bytes. ADR 0010 makes the host the owner of device
     identity and says the core receives it explicitly; the engine derives the `machine_id` Steam's logons
     carry from this stable seed. It is not a credential and never appears in a status, diagnostic, or log:
     a seed that cannot form an identity is reported as an argument error, and an absent seed leaves the
     engine without a device identity, which is what every earlier layout did. */
  const uint8_t* device_seed;
  size_t device_seed_length;
  /* Appended in ABI 36: optional CDN proxy authorization. It is valid only with cdn_proxy and is sent only
     in the proxy-facing CONNECT or absolute-form request, never to the CDN origin. */
  const uint8_t* cdn_proxy_authorization;
  size_t cdn_proxy_authorization_length;
} sc_engine_settings;

/* Versioned download structs: the caller sets struct_size to its own sizeof. */
typedef struct sc_download_request {
  uint32_t struct_size;
  /* How many chunks one run may keep in flight, or zero for the engine's own serial order. This reuses the
     struct's spare word, so the layout is unchanged and a caller that leaves it zero asks exactly the run it
     asked for before. */
  uint32_t chunk_concurrency;
  uint64_t app_id;
  uint64_t depot_id;
  /* Appended after the first release: an optional host-chosen relative destination directory under the engine's
     storage root, as UTF-8. When supplied, the published files land where the host's own consumers already read;
     the value is a safe relative path, and an unsafe one is rejected before any network work starts. A caller
     compiled against the earlier layout passes the smaller struct_size and the library names the directory. */
  uint64_t manifest_id;
  const uint8_t* destination;
  size_t destination_length;
} sc_download_request;

typedef struct sc_task_status {
  uint32_t struct_size;
  uint32_t state;
  uint64_t network_bytes;
  uint64_t decoded_bytes;
  uint64_t written_bytes;
  uint64_t committed_bytes;
  uint64_t cache_bytes;
  uint64_t duplicate_bytes;
  uint64_t total_decoded_bytes;
  uint64_t error_ordinal;
  /* Appended in ABI minor 30 (ADR 0038). Revision changes only when this task's visible snapshot changes. */
  uint64_t revision;
  uint64_t network_bytes_per_second;
  /* Non-zero once positive network-byte progress has been observed; monotonic for this task. */
  uint32_t first_content_received;
  uint32_t reserved;
} sc_task_status;

/* Versioned session structs: the caller sets struct_size to its own sizeof. */
typedef struct sc_session_capabilities {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t available;
  uint64_t known;
} sc_session_capabilities;

typedef struct sc_session_state {
  uint32_t struct_size;
  uint32_t state;
  uint64_t reserved;
} sc_session_state;

typedef struct sc_session_event {
  uint32_t struct_size;
  uint32_t kind;
  uint64_t value;
  uint64_t reserved;
} sc_session_event;

typedef struct sc_session_challenge {
  uint32_t struct_size;
  uint32_t kind;
  uint64_t id_length;
  uint64_t uri_length;
} sc_session_challenge;

/* Result of one host-scheduled maintenance step (SC_SESSION_MAINTENANCE_*). */
typedef struct sc_session_maintenance_result {
  uint32_t struct_size;
  uint32_t step;
  uint64_t replayable_requests;
  uint64_t abandoned_requests;
  int32_t service_result;
  uint32_t service_result_present;
} sc_session_maintenance_result;

/* Result of one host-scheduled drain (SC_SESSION_PUMP_*). */
typedef struct sc_session_pump_result {
  uint32_t struct_size;
  uint32_t outcome;
  uint32_t messages;
  uint32_t reserved;
} sc_session_pump_result;

/* What a reconnect abandoned or why it failed. Reconnecting never re-sends an operation.
   failure_ordinal is SC_SESSION_FAILURE_NONE on success and uses the existing session failure vocabulary on
   failure. It is an ABI-minor tail; the original 24-byte prefix remains accepted. */
typedef struct sc_session_reconnect_result {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t replayable_requests;
  uint64_t abandoned_requests;
  uint64_t failure_ordinal;
} sc_session_reconnect_result;

/* Versioned frame struct: the caller sets struct_size to sizeof(sc_engine_info). */
typedef struct sc_engine_info {
  uint32_t struct_size;
  uint32_t abi_major;
  uint32_t abi_minor;
  uint32_t engine_state;
  uint64_t features;
  uint64_t capabilities;
  uint64_t reserved0;
  uint64_t reserved1;
} sc_engine_info;

SC_API sc_status sc_abi_version(sc_version* out);
SC_API sc_status sc_abi_features(uint64_t* out_features);
SC_API sc_status sc_engine_get_info(sc_engine_handle engine, sc_engine_info* out);
SC_API sc_status sc_engine_create(const sc_engine_options* options, sc_engine_handle* out);
/* Creates an engine from versioned settings; a non-zero session_mode performs bounded network work. */
SC_API sc_status sc_engine_create_with_settings(const sc_engine_settings* settings,
                                                sc_engine_handle* out);
SC_API sc_status sc_engine_start(sc_engine_handle engine);
SC_API sc_status sc_engine_state(sc_engine_handle engine, uint32_t* out_state);
SC_API sc_status sc_engine_close(sc_engine_handle engine);
/* Append-only opt-in. Without this flag, engine close/release retains legacy owner-scoped task lifetime. */
enum { SC_ENGINE_TASK_RETENTION_AFTER_CLOSE = 1u << 0 };
SC_API sc_status sc_engine_set_task_retention(sc_engine_handle engine, uint32_t flags);
SC_API sc_status sc_engine_release(sc_engine_handle engine);
SC_API sc_status sc_task_create(sc_engine_handle engine, sc_task_handle* out);
SC_API sc_status sc_task_cancel(sc_task_handle task);
/* Accepts a request to pause at the next durable chunk boundary; success is not settlement. Observe a later
   PAUSED status revision/event. The run ends with its journal in place, so resume starts a new run. */
SC_API sc_status sc_task_pause(sc_task_handle task);
/* Accepts clearing a pending pause or restarting a settled paused run. Observe a later revision/event for the
   settled state; terminal tasks refuse this control. */
SC_API sc_status sc_task_resume(sc_task_handle task);
SC_API sc_status sc_task_release(sc_task_handle task);
/* One bit per Workshop operation, append-only. The family grows one operation at a time, and a host gates on the
   intersection of what the provider advertises and what the ABI can call. */
enum {
  SC_WORKSHOP_DETAILS = 1u << 0,
  SC_WORKSHOP_SEARCH = 1u << 1,
  SC_WORKSHOP_AUTHOR_ITEMS = 1u << 2,
  SC_WORKSHOP_PERSONAL_ITEMS = 1u << 3,
  SC_WORKSHOP_COMMENTS = 1u << 4,
  SC_WORKSHOP_SET_SUBSCRIBED = 1u << 5,
  SC_WORKSHOP_SET_FAVORITED = 1u << 6,
  /* Resolves one item to the content identity a download accepts (ADR 0026). The core's Workshop capability
     matrix has no matching entry, so this bit never appears in a provider mask; it appears in `abi` and
     `known` because it is a call this release can make. */
  SC_WORKSHOP_RESOLVE = 1u << 7,
  /* Writes one comment to a Workshop item's public thread (ADR 0033). The provider mask carries this one,
     because the installed provider either can write the thread or cannot. */
  SC_WORKSHOP_POST_COMMENT = 1u << 8,
};

/* The stage a Workshop item resolution stopped at, mirroring the core's `ContentResolutionStage` in its
   declaration order. These numbers cross the ABI, so they are append-only from the first release that
   publishes them. SC_WORKSHOP_RESOLVE_STAGE_RESOLVED is zero and is not part of the mirrored run: zero is what
   an unwritten response holds, so a zeroed struct never claims a resolution happened. The stages the Workshop
   arm cannot reach yet are published anyway, because they are the App/Depot path's own stages and a host should
   not have to learn a second numbering when that path reports through this call. */
enum {
  SC_WORKSHOP_RESOLVE_STAGE_RESOLVED = 0,
  SC_WORKSHOP_RESOLVE_STAGE_NOT_AUTHENTICATED = 1,
  SC_WORKSHOP_RESOLVE_STAGE_PRODUCT_INFO = 2,
  SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_REQUEST_CODE = 3,
  SC_WORKSHOP_RESOLVE_STAGE_CONTENT_SERVERS = 4,
  SC_WORKSHOP_RESOLVE_STAGE_DEPOT_KEY = 5,
  SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_FETCH = 6,
  SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_DECODE = 7,
  SC_WORKSHOP_RESOLVE_STAGE_WORKSHOP_DETAILS = 8,
  SC_WORKSHOP_RESOLVE_STAGE_SESSION_UNAVAILABLE = 9,
  SC_WORKSHOP_RESOLVE_STAGE_WORKSHOP_DEPOT = 10,
  SC_WORKSHOP_RESOLVE_STAGE_MANIFEST_IDENTITY = 11,
  SC_WORKSHOP_RESOLVE_STAGE_CLOSED = 12,
  SC_WORKSHOP_RESOLVE_STAGE_SESSION_GENERATION_LOST = 13,
};

/* The three identity rows every resolution reports, in the order the response carries them: the app field, the
   depot field, then the manifest field. The numbering is data, not a struct offset. */
enum {
  SC_WORKSHOP_IDENTITY_APP = 1,
  SC_WORKSHOP_IDENTITY_DEPOT = 2,
  SC_WORKSHOP_IDENTITY_MANIFEST = 3,
};

/* The ordinal space every Workshop read shares. These numbers cross the ABI, so they are append-only from the
   first release that publishes them: a host that stored one keeps its meaning. */
enum {
  SC_WORKSHOP_FIELD_VALUE = 1,
  SC_WORKSHOP_FIELD_UNKNOWN = 2,
  SC_WORKSHOP_FIELD_UNSUPPORTED = 3,
  SC_WORKSHOP_FIELD_DENIED = 4,
};

enum {
  SC_WORKSHOP_SOURCE_NONE = 0,
  SC_WORKSHOP_SOURCE_WEB_API = 1,
  SC_WORKSHOP_SOURCE_COMMUNITY = 2,
  SC_WORKSHOP_SOURCE_UNIFIED_MESSAGES = 3,
  SC_WORKSHOP_SOURCE_SYNTHETIC = 4,
};

enum {
  SC_WORKSHOP_AUTH_NONE = 0,
  SC_WORKSHOP_AUTH_SIGNED_IN = 1,
  SC_WORKSHOP_AUTH_ACCOUNT_OWNER = 2,
  SC_WORKSHOP_AUTH_ITEM_AUTHOR = 3,
};

/* Workshop content categories carried by item fields and search filters. */
enum {
  SC_WORKSHOP_CONTENT_TYPE_ITEM = 1,
  SC_WORKSHOP_CONTENT_TYPE_COLLECTION = 2,
  SC_WORKSHOP_CONTENT_TYPE_ARTWORK = 3,
  SC_WORKSHOP_CONTENT_TYPE_VIDEO = 4,
  SC_WORKSHOP_CONTENT_TYPE_SCREENSHOT = 5,
  SC_WORKSHOP_CONTENT_TYPE_GUIDE = 6,
  SC_WORKSHOP_CONTENT_TYPE_INTEGRATED_GUIDE = 7,
  SC_WORKSHOP_CONTENT_TYPE_CONTROLLER_BINDING = 8,
  SC_WORKSHOP_CONTENT_TYPE_GAME_MANAGED_ITEM = 9,
};

/* Workshop visibility values; ANY is request-only. */
enum {
  SC_WORKSHOP_VISIBILITY_ANY = 1,
  SC_WORKSHOP_VISIBILITY_PUBLIC = 2,
  SC_WORKSHOP_VISIBILITY_FRIENDS_ONLY = 3,
  SC_WORKSHOP_VISIBILITY_PRIVATE = 4,
  SC_WORKSHOP_VISIBILITY_UNLISTED = 5,
};

enum {
  SC_WORKSHOP_TEXT_TITLE = 1,
  SC_WORKSHOP_TEXT_DESCRIPTION = 2,
  SC_WORKSHOP_TEXT_PREVIEW_URL = 3,
};

/* One resolved item's fields, in the order ADR 0029 fixes. The ordinals are append-only, so a field added
   later takes the next number and a host that stored one keeps its meaning. The three text entries are the
   ones SC_WORKSHOP_TEXT_* also copies, through a second numbering the ADR fixes alongside this one. */
enum {
  SC_WORKSHOP_ITEM_ITEM = 1,
  SC_WORKSHOP_ITEM_APP = 2,
  SC_WORKSHOP_ITEM_CONTENT_TYPE = 3,
  SC_WORKSHOP_ITEM_TITLE = 4,
  SC_WORKSHOP_ITEM_AUTHOR = 5,
  SC_WORKSHOP_ITEM_PREVIEW_URL = 6,
  SC_WORKSHOP_ITEM_TAG_COUNT = 7,
  SC_WORKSHOP_ITEM_SUBSCRIPTIONS = 8,
  SC_WORKSHOP_ITEM_FAVOURITES = 9,
  SC_WORKSHOP_ITEM_UPDATED_AT = 10,
  SC_WORKSHOP_ITEM_DESCRIPTION = 11,
  SC_WORKSHOP_ITEM_CREATED_AT = 12,
  SC_WORKSHOP_ITEM_FILE_SIZE = 13,
  SC_WORKSHOP_ITEM_VISIBILITY = 14,
  SC_WORKSHOP_ITEM_SUBSCRIBED = 15,
  SC_WORKSHOP_ITEM_FAVOURITED = 16,
  /* The item's view count (ADR 0033), the one row past SC_WORKSHOP_ITEM_UPDATED_AT that a page item can also
     answer. */
  SC_WORKSHOP_ITEM_VIEWS = 17,
  /* The item's own published-content manifest identity. Detail-only: it is produced by the details response,
     never supplied by the caller. */
  SC_WORKSHOP_ITEM_CONTENT_MANIFEST = 18,
};

/* One resolved item's summary rows, which are also a page item's field space: `sc_workshop_page_field_read`
   reads the summary-backed SC_WORKSHOP_ITEM_* values, including VIEWS, with the same four-state
   SC_WORKSHOP_FIELD_* mapping. DESCRIPTION, CREATED_AT, VISIBILITY, SUBSCRIBED, FAVOURITED, and
   CONTENT_MANIFEST are detail-only and have no meaning for a summary. */

/* How a browse or search response is ordered, append-only. A host sends one of these in a search request. */
enum {
  SC_WORKSHOP_SORT_RELEVANCE = 1,
  SC_WORKSHOP_SORT_MOST_RECENT = 2,
  SC_WORKSHOP_SORT_LAST_UPDATED = 3,
  SC_WORKSHOP_SORT_MOST_SUBSCRIBED = 4,
  SC_WORKSHOP_SORT_MOST_FAVORITED = 5,
  SC_WORKSHOP_SORT_MOST_POPULAR = 6,
  /* The ranking by total up-votes, and the two friends rankings (ADR 0033). */
  SC_WORKSHOP_SORT_TOTAL_VOTES = 7,
  SC_WORKSHOP_SORT_FRIENDS_FAVORITED = 8,
  SC_WORKSHOP_SORT_FRIENDS_CREATED = 9,
};

/* The trend window a browse or search request asks for. Zero is the provider's own default for the requested
   ranking; every other number is reserved vocabulary this release defines but cannot express, so a request
   carrying one is refused with SC_STATUS_UNSUPPORTED rather than answered by a different query. */
enum {
  SC_WORKSHOP_TREND_DEFAULT = 0,
  SC_WORKSHOP_TREND_DAY = 1,
  SC_WORKSHOP_TREND_WEEK = 2,
  SC_WORKSHOP_TREND_MONTH = 3,
  SC_WORKSHOP_TREND_YEAR = 4,
  SC_WORKSHOP_TREND_ALL_TIME = 5,
};

/* One field's presence, its reporting source, and the state's detail: the capability ordinal for
   SC_WORKSHOP_FIELD_UNSUPPORTED, the authorization ordinal for SC_WORKSHOP_FIELD_DENIED, zero otherwise. A
   host renders those three cases differently, which is why they are separate numbers rather than "absent". */
typedef struct sc_workshop_field {
  uint32_t state;
  uint32_t source;
  uint32_t detail;
  uint32_t reserved;
} sc_workshop_field;

/* Versioned Workshop negotiation report. `provider` is what the installed provider advertises, `abi` is what
   this release can actually call, and `known` lists every ordinal the release defines. */
typedef struct sc_workshop_capability_report {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t provider;
  uint64_t abi;
  uint64_t known;
  uint32_t reserved2;
  uint32_t reserved3;
} sc_workshop_capability_report;

/* Versioned request to set one item's subscription or favourite state. `account_id` is the acting account - an
   identifier the host already knows, never a credential - and `enabled` is one to set the state, zero to clear
   it. */
typedef struct sc_workshop_interaction_request {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t item_id;
  uint64_t account_id;
  uint32_t enabled;
  uint32_t reserved2;
} sc_workshop_interaction_request;

/* The state the provider confirms, so a host never guesses what a mutation did. */
typedef struct sc_workshop_interaction_state {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t item_id;
  uint64_t account_id;
  uint32_t enabled;
  uint32_t source;
} sc_workshop_interaction_state;

/* One field of a resolved item: its state, its reporting source, and the state's detail. `state` is a
   SC_WORKSHOP_FIELD_* ordinal and `source` a SC_WORKSHOP_SOURCE_* ordinal; `detail` is the capability
   ordinal for SC_WORKSHOP_FIELD_UNSUPPORTED and the authorization ordinal for SC_WORKSHOP_FIELD_DENIED,
   zero otherwise. `value` carries a scalar field and is zero for a text field, whose byte length is in
   `length`; a text field is read with sc_workshop_text_copy. */
typedef struct sc_workshop_field_value {
  uint32_t struct_size;
  uint32_t reserved;
  uint32_t state;
  uint32_t source;
  uint32_t detail;
  uint32_t reserved2;
  uint64_t value;
  uint64_t length;
} sc_workshop_field_value;

/* One tag in a search request: a pointer into caller memory and its byte length. The list is an array of
   these rather than one packed blob, so the SDK never guesses at a separator a tag could contain. */
typedef struct sc_workshop_search_tag {
  uint32_t struct_size;
  /* Zero asks for the tag, one excludes it, and any other value is a caller error. This reuses the struct's
     spare word, so the layout is unchanged and a caller that leaves it zero asks for the tag exactly as it did
     before. Both halves of a filter travel in one array because the service's own request carries both. */
  uint32_t exclude;
  const uint8_t* value;
  size_t value_length;
} sc_workshop_search_tag;

/* Versioned Workshop browse/search request, carrying only what a host knows. `app_id` is the App to filter
   by and zero means every App. `sort` is an SC_WORKSHOP_SORT_* ordinal, `trend_window` an
   SC_WORKSHOP_TREND_* ordinal, and `content_types` an array of content-type ordinals (the values the
   content-type field reads report); zero of them means no content-type restriction. `query_text` is absent
   when its length is zero. `page_offset` and `page_size` are the cursor the response starts at and the hard
   ceiling on its item count, so the provider may answer with fewer items at the end of a result set. The
   whole struct is required. */
/* One tag group: an item must carry at least one of these tags. A group states alternatives, which is what a
   discover route means, rather than the "all of these" a required tag list means. */
typedef struct sc_workshop_tag_group {
  uint32_t struct_size;
  uint32_t reserved;
  const sc_workshop_search_tag* tags;
  uint32_t tag_count;
} sc_workshop_tag_group;

typedef struct sc_workshop_search_request {
  uint32_t struct_size;
  /* Inclusive lower bound on an item's creation time in epoch seconds, or zero for no bound. This,
     `created_before`, and `language` reuse the struct's spare words, so the layout is unchanged and a caller
     that leaves them zero asks exactly the question it asked before. */
  uint32_t created_after;
  uint32_t app_id;
  uint32_t sort;
  uint32_t trend_window;
  uint32_t page_size;
  uint32_t page_offset;
  const uint32_t* content_types;
  uint32_t content_type_count;
  /* Inclusive upper bound on an item's creation time in epoch seconds, or zero for no bound. */
  uint32_t created_before;
  const uint8_t* query_text;
  size_t query_text_length;
  const sc_workshop_search_tag* tags;
  uint32_t tag_count;
  /* The language the service should answer text in, or zero for the service's own default. */
  int32_t language;
  /* Appended after the first release: the tag groups an item must satisfy, one tag of each group at least.
     A caller compiled against the earlier layout passes the smaller struct_size and is read as naming none. */
  const sc_workshop_tag_group* tag_groups;
  uint32_t tag_group_count;
  uint32_t reserved4;
} sc_workshop_search_request;

/* One resolved page of summaries, reported after the page has already been read. `next_offset` is the cursor
   a host passes as the next request's `page_offset`, and is zero when the provider reported no further page;
   `total` is the result set's total item count, zero when the provider reported none; `source` is the
   SC_WORKSHOP_SOURCE_* ordinal that answered the search. */
typedef struct sc_workshop_search_page {
  uint32_t struct_size;
  uint32_t reserved;
  uint32_t next_offset;
  uint32_t total;
  uint32_t source;
  uint32_t reserved2;
} sc_workshop_search_page;

/* The personal-content collection a personal-items request asks for: the signed-in account's
   published items, subscriptions, or favourites. */
enum {
  SC_WORKSHOP_PERSONAL_PUBLISHED = 1,
  SC_WORKSHOP_PERSONAL_SUBSCRIBED = 2,
  SC_WORKSHOP_PERSONAL_FAVORITED = 3,
};

/* Versioned request for one author's published items. `author_id` is the account whose profile screen is
   open and must be non-zero. `content_types` is an array of content-type ordinals (the values the content-type
   field reads report); zero of them means no content-type restriction. `page_offset` and `page_size` are the
   cursor the response starts at and the hard ceiling on its item count. The request carries no ordering: the
   SDK asks the core for its own default. The whole struct is required. */
typedef struct sc_workshop_author_request {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t author_id;
  uint32_t page_size;
  uint32_t page_offset;
  const uint32_t* content_types;
  uint32_t content_type_count;
  uint32_t reserved2;
} sc_workshop_author_request;

enum {
  SC_WORKSHOP_PERSONAL_SORT_DEFAULT = 0,
  SC_WORKSHOP_PERSONAL_SORT_RELATIONSHIP_DATE_DESC = 1,
  SC_WORKSHOP_PERSONAL_SORT_TITLE_ASC = 2,
  SC_WORKSHOP_PERSONAL_SORT_UPDATED_DESC = 3,
  SC_WORKSHOP_PERSONAL_SORT_CREATED_DESC = 4,
};

/* Versioned request for the signed-in account's own Workshop items. `account_id` is the acting account - an
   identifier the host already knows, never a credential - and is both the account the list belongs to and the
   account the read is authorized as. `list` is an SC_WORKSHOP_PERSONAL_* ordinal. `page_offset` and
   `page_size` are the cursor the response starts at and the hard ceiling on its item count. The request
   accepts its original 32-byte prefix (service default). ABI 48 appends optional sort. */
typedef struct sc_workshop_personal_request {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t account_id;
  uint32_t list;
  uint32_t page_size;
  uint32_t page_offset;
  /* The App whose Workshop the list is scoped to, or zero for the account's files across every App. The
     service answers a personal read within an App: an unscoped read omits each row's own tags and file type,
     which leaves a row untyped. This reuses the struct's spare word, so the layout is unchanged and a caller
     that leaves it zero asks exactly the question it asked before. */
  uint32_t app_id;
  /* SC_WORKSHOP_PERSONAL_SORT_*. Favorites relationship date is currently Unsupported. */
  uint32_t sort;
  uint32_t reserved2;
} sc_workshop_personal_request;

/* The ordering a comments request asks for, append-only. A comment list is ordered by time, so this is its own
   request space rather than a reuse of SC_WORKSHOP_SORT_*, whose numbers rank items. An undefined number is a
   caller error rather than a substituted ordering. */
enum {
  SC_WORKSHOP_COMMENT_SORT_OLDEST_FIRST = 1,
  SC_WORKSHOP_COMMENT_SORT_NEWEST_FIRST = 2,
};

/* One comment's fields, in the order the Rust model declares them and ADR 0029 fixes them: one-based,
   contiguous, and append-only. A comment is not a summary, so it has its own numbering rather than reusing
   SC_WORKSHOP_ITEM_*. SC_WORKSHOP_COMMENT_BODY is the only text field, and its copy ordinal is this same
   number: sc_workshop_page_comment_text_copy takes a value from this enum. */
enum {
  SC_WORKSHOP_COMMENT_ID = 1,
  SC_WORKSHOP_COMMENT_ITEM = 2,
  SC_WORKSHOP_COMMENT_AUTHOR = 3,
  SC_WORKSHOP_COMMENT_BODY = 4,
  SC_WORKSHOP_COMMENT_CREATED_AT = 5,
  SC_WORKSHOP_COMMENT_UPDATED_AT = 6,
};

/* Versioned request for one item's comment list. `item_id` is the item whose detail screen is open and must be
   non-zero. `sort` is an SC_WORKSHOP_COMMENT_SORT_* ordinal. `page_offset` and `page_size` are the cursor the
   response starts at and the hard ceiling on its item count. Comments take no authorization of their own, so
   the request carries no account. The whole struct is required. */
typedef struct sc_workshop_comments_request {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t item_id;
  uint32_t sort;
  uint32_t page_size;
  uint32_t page_offset;
  uint32_t reserved2;
} sc_workshop_comments_request;

/* Versioned request to resolve one Workshop item to a content identity. The original 16-byte prefix remains
   accepted. `app_id` names the App the item belongs to, or zero to read it from the item's own details.
   `content_manifest_id` is an appended hint from a previous published-file details read. When both are non-zero,
   resolution skips a duplicate Workshop details request, derives only the depot through authenticated product
   info, and returns the hinted App and manifest. A manifest without an App is invalid. */
typedef struct sc_workshop_resolve_request {
  uint32_t struct_size;
  uint32_t app_id;
  uint64_t item_id;
  uint64_t content_manifest_id;
} sc_workshop_resolve_request;

/* One Workshop item resolved to the identity a download accepts. `app_id`, `depot_id`, and `manifest_id` are
   the consumer App the item's details named, the Workshop depot the App's product info declared, and that
   depot's default-branch manifest. Each also has a field row - `app`, `depot`, `manifest`, in the order of the
   SC_WORKSHOP_IDENTITY_* ordinals - so a value the chain could not establish is SC_WORKSHOP_FIELD_UNKNOWN, or
   SC_WORKSHOP_FIELD_DENIED with the SC_WORKSHOP_AUTH_* requirement it lacked, or SC_WORKSHOP_FIELD_UNSUPPORTED
   when the read behind it is missing, with the resolve stage that blocked it in `detail`; a row is
   SC_WORKSHOP_FIELD_VALUE only when the call built it. A call that does not complete leaves all three identity
   values zero, and the row states and `stage` are what say which part resolved. `stage` is an
   SC_WORKSHOP_RESOLVE_STAGE_* ordinal: SC_STATUS_OK is answered only for
   SC_WORKSHOP_RESOLVE_STAGE_RESOLVED, every other stage with SC_STATUS_UNSUPPORTED, and a closed engine with
   SC_STATUS_CLOSED. `source` is the SC_WORKSHOP_SOURCE_* ordinal that answered the item's details, or zero on
   a failed call. Nothing here is material: the identity is exactly what sc_download_start accepts, so no Depot
   Key, CDN token, signing URL, or credential passes through this call. */
typedef struct sc_workshop_resolve_response {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t item_id;
  uint64_t app_id;
  uint64_t depot_id;
  uint64_t manifest_id;
  sc_workshop_field app;
  sc_workshop_field depot;
  sc_workshop_field manifest;
  uint32_t stage;
  uint32_t source;
} sc_workshop_resolve_response;

SC_API sc_status sc_workshop_capabilities(sc_engine_handle engine, sc_workshop_capability_report* out);
/* Resolves one item into the content identity the download family consumes (ADR 0026). Reports
   SC_STATUS_UNSUPPORTED without a Workshop provider, and a stage other than
   SC_WORKSHOP_RESOLVE_STAGE_RESOLVED - with that stage's row state - when a fact the chain needed was not
   stated. The identity is written into the response rather than held as a target, so a host receives no Depot
   Key, CDN token, or URL. */
SC_API sc_status sc_workshop_resolve(sc_engine_handle engine, const sc_workshop_resolve_request* request,
                                     sc_workshop_resolve_response* out);
/* Resolves one item into a result handle, read field by field with sc_workshop_field_read. The handle is
   retired with sc_workshop_result_release, and releasing the engine that produced it retires it too. */
SC_API sc_status sc_workshop_details(sc_engine_handle engine, uint64_t item_id, uint64_t* out_result);
/* Per-item outcome of one true multi-ID details request. */
enum {
  SC_WORKSHOP_DETAILS_OK = 0,
  SC_WORKSHOP_DETAILS_NOT_FOUND = 1,
  SC_WORKSHOP_DETAILS_ACCESS_DENIED = 2,
  SC_WORKSHOP_DETAILS_INVALID = 3,
  SC_WORKSHOP_DETAILS_UNSUPPORTED = 4,
  SC_WORKSHOP_DETAILS_TEMPORARILY_UNAVAILABLE = 5,
  SC_WORKSHOP_DETAILS_INTERNAL = 6,
};
typedef struct sc_workshop_details_result {
  uint32_t struct_size;
  uint32_t status;
  uint64_t item_id;
  uint64_t result;
  int32_t service_result;
  uint32_t service_result_present;
} sc_workshop_details_result;
/* Resolves 1..16 item identities through one provider/session request. Output positions match input positions;
   missing/refused items carry a per-item status and zero handle while successful siblings remain readable. */
SC_API sc_status sc_workshop_details_many(sc_engine_handle engine, const uint64_t* item_ids,
                                          uint32_t item_count,
                                          sc_workshop_details_result* out_results,
                                          uint32_t out_result_stride);
/* The App-scoped form of sc_workshop_details_many; all items are addressed within app_id. */
SC_API sc_status sc_workshop_details_many_in_app(sc_engine_handle engine,
                                                 const uint64_t* item_ids, uint32_t item_count,
                                                 uint64_t app_id,
                                                 sc_workshop_details_result* out_results,
                                                 uint32_t out_result_stride);
/* Resolves one item's details scoped to the App it belongs to. A Workshop item is addressed within an
   App, and a read that names none can come back without the item; everything else matches
   sc_workshop_details. */
SC_API sc_status sc_workshop_details_in_app(sc_engine_handle engine, uint64_t item_id, uint64_t app_id,
                                            uint64_t* out_result);
/* Resolves one page of summaries into a page handle, read item by item with sc_workshop_page_field_read. The
   handle is retired with sc_workshop_page_release, and releasing the engine that produced it retires it too.
   Reports SC_STATUS_UNSUPPORTED without a Workshop provider. */
SC_API sc_status sc_workshop_search(sc_engine_handle engine, const sc_workshop_search_request* request,
                                    uint64_t* out_page);
/* Resolves one page of one author's published items into a page handle, read through the same
   sc_workshop_page_* calls sc_workshop_search uses. Reports SC_STATUS_UNSUPPORTED without a Workshop
   provider. */
SC_API sc_status sc_workshop_author_items(sc_engine_handle engine,
                                          const sc_workshop_author_request* request,
                                          uint64_t* out_page);
/* Resolves one page of the signed-in account's own Workshop items into a page handle, read through the same
   sc_workshop_page_* calls sc_workshop_search uses. Reports SC_STATUS_UNSUPPORTED without a Workshop
   provider. */
SC_API sc_status sc_workshop_personal_items(sc_engine_handle engine,
                                            const sc_workshop_personal_request* request,
                                            uint64_t* out_page);
/* Resolves one item's comment page into a page handle, read through sc_workshop_page_size,
   sc_workshop_page_state, sc_workshop_page_comment_field_read, and sc_workshop_page_comment_text_copy, then
   retired with sc_workshop_page_release. Reports SC_STATUS_UNSUPPORTED without a Workshop provider. */
SC_API sc_status sc_workshop_comments(sc_engine_handle engine,
                                      const sc_workshop_comments_request* request,
                                      uint64_t* out_page);
/* Reports a resolved page's item count, which bounds the item index of every page field read. */
SC_API sc_status sc_workshop_page_size(uint64_t page, uint32_t* out_count);
/* Reports the page's own readings: the cursor for the next page, the result set's total, and the
   SC_WORKSHOP_SOURCE_* ordinal that answered. Zero means "no further page", "no total", or "unavailable". */
SC_API sc_status sc_workshop_page_state(uint64_t page, sc_workshop_search_page* out);
/* Reads one SC_WORKSHOP_ITEM_* summary field of one item in a resolved page. Only the summary rows a page
   carries are defined, and an item index outside the page's count is a caller error. */
SC_API sc_status sc_workshop_page_field_read(uint64_t page, uint32_t index, uint32_t field_ordinal,
                                             sc_workshop_field_value* out);
/* Copies one SC_WORKSHOP_TEXT_* field of one item in a resolved page, through the same two-pass rule
   sc_workshop_text_copy follows. */
SC_API sc_status sc_workshop_page_text_copy(uint64_t page, uint32_t index, uint32_t field_ordinal,
                                            uint8_t* buffer, size_t capacity, uint64_t* out_length);
/* Reads one SC_WORKSHOP_COMMENT_* field of one comment in a resolved comment page. An ordinal outside the
   comment field space, an item index outside the page's count, and a page that holds summaries are each a
   caller error rather than a reading from the wrong numbering. */
SC_API sc_status sc_workshop_page_comment_field_read(uint64_t page, uint32_t index,
                                                     uint32_t field_ordinal,
                                                     sc_workshop_field_value* out);
/* Copies one comment's body out of a resolved comment page, through the same two-pass rule
   sc_workshop_text_copy follows. `field_ordinal` is an SC_WORKSHOP_COMMENT_* value: only
   SC_WORKSHOP_COMMENT_BODY carries bytes, and a defined scalar ordinal reads as an absent field. */
SC_API sc_status sc_workshop_page_comment_text_copy(uint64_t page, uint32_t index,
                                                    uint32_t field_ordinal, uint8_t* buffer,
                                                    size_t capacity, uint64_t* out_length);
SC_API sc_status sc_workshop_page_release(uint64_t page);
SC_API sc_status sc_workshop_field_read(uint64_t result,
                                        uint32_t field_ordinal,
                                        sc_workshop_field_value* out);
/* Copies one SC_WORKSHOP_TEXT_* field through the frame's two-pass rule, exactly as sc_last_error_message
   states it: capacity zero with a null buffer writes the byte length and answers SC_STATUS_INVALID_ARGUMENT,
   a smaller buffer loses nothing silently, and a buffer of at least the reported length succeeds. A field
   that is not present copies nothing and succeeds with a zero length. */
SC_API sc_status sc_workshop_text_copy(uint64_t result,
                                       uint32_t field_ordinal,
                                       uint8_t* buffer,
                                       size_t capacity,
                                       uint64_t* out_length);
SC_API sc_status sc_workshop_result_release(uint64_t result);
/* Reports how many ordered children a resolved collection states (ADR 0033). The children are part of the
   same details response, so this reads the details result handle rather than opening a second kind; an item
   whose response stated no children reports zero. */
SC_API sc_status sc_workshop_result_child_count(uint64_t result, uint32_t* out_count);
/* Reads one child identity of a resolved collection, in the order the count bounds (ordered by the response's
   own sortorder ascending). An index outside the stated list is a caller error. */
SC_API sc_status sc_workshop_result_child_read(uint64_t result, uint32_t index, uint64_t* out_value);
/* Copies one tag of a resolved item through the same two-pass rule sc_workshop_text_copy follows (ADR 0033).
   The count is SC_WORKSHOP_ITEM_TAG_COUNT; the tags are never joined into one delimiter string, and an index
   outside the item's stated list is a caller error. */
SC_API sc_status sc_workshop_result_tag_text_copy(uint64_t result, uint32_t tag_index, uint8_t* buffer,
                                                  size_t capacity, uint64_t* out_length);
/* Copies one tag of one item in a resolved page, through the same two-pass rule and the same tag numbering as
   sc_workshop_result_tag_text_copy (ADR 0033). */
SC_API sc_status sc_workshop_page_tag_text_copy(uint64_t page, uint32_t item_index, uint32_t tag_index,
                                                uint8_t* buffer, size_t capacity,
                                                uint64_t* out_length);
/* Writes one comment to a Workshop item's public thread (ADR 0033). `text` is a bounded caller-owned buffer
   borrowed only for the call and never retained or logged; a zero item or thread owner, an empty body, a body
   that is not UTF-8, and a body past the SDK's ceiling are caller errors. Reports SC_STATUS_UNSUPPORTED
   without a Workshop provider. */
SC_API sc_status sc_workshop_post_comment(sc_engine_handle engine, uint64_t item_id, uint64_t owner_id,
                                          const uint8_t* text, size_t text_length);
SC_API sc_status sc_workshop_set_subscribed(sc_engine_handle engine,
                                            const sc_workshop_interaction_request* request,
                                            sc_workshop_interaction_state* out);
SC_API sc_status sc_workshop_set_favorited(sc_engine_handle engine,
                                           const sc_workshop_interaction_request* request,
                                           sc_workshop_interaction_state* out);


/* The player family (ADR 0032): the two readings the Workshop family cannot answer. Both ride the same
   authenticated unified-message path the Workshop reads use, and both are reported through the engine's
   SC_CAPABILITY_PLAYER bit, which is set only when a player plane is installed. */

/* Profile field ordinals, one-based and append-only. SC_PLAYER_PROFILE_ACCOUNT_ID is a scalar carried in
   `value`; the other two are text fields, read through sc_player_profile_text_copy. */
enum {
  SC_PLAYER_PROFILE_ACCOUNT_ID = 1,
  SC_PLAYER_PROFILE_PERSONA_NAME = 2,
  SC_PLAYER_PROFILE_AVATAR_HASH = 3,
};

/* The presence vocabulary is the frame's own four states: these are the player spelling of the same numbers
   SC_WORKSHOP_FIELD_* publishes, so a host translates nothing between the two families. `source` is the same
   SC_WORKSHOP_SOURCE_* space, and `detail` keeps the same UNSUPPORTED/DENIED meaning. */
enum {
  SC_PLAYER_FIELD_VALUE = SC_WORKSHOP_FIELD_VALUE,
  SC_PLAYER_FIELD_UNKNOWN = SC_WORKSHOP_FIELD_UNKNOWN,
  SC_PLAYER_FIELD_UNSUPPORTED = SC_WORKSHOP_FIELD_UNSUPPORTED,
  SC_PLAYER_FIELD_DENIED = SC_WORKSHOP_FIELD_DENIED,
};

/* One field of one resolved profile: its state, its reporting source, and the state's detail. `state` is an
   SC_PLAYER_FIELD_* ordinal and `source` a SC_WORKSHOP_SOURCE_* ordinal. `value` carries the scalar account
   identity and is zero for a text field, whose byte length is in `length`; a text field is read with
   sc_player_profile_text_copy. */
typedef struct sc_player_field_value {
  uint32_t struct_size;
  uint32_t reserved;
  uint32_t state;
  uint32_t source;
  uint32_t detail;
  uint32_t reserved2;
  uint64_t value;
  uint64_t length;
} sc_player_field_value;

/* One App's playtime for the signed-in account. `present` is the answer to "does this account have a record
   for this App at all": it is 0 when the call completed with no row, and 1 when the service returned a row,
   even if every counter is zero. This is separate from the counters because the status set has no not-found
   value. `app_id` is always the App the caller asked about. All three counters are zero when the record
   states none, and `last_played_unix_seconds` is Unix seconds. */
typedef struct sc_player_playtime_row {
  uint32_t struct_size;
  uint32_t reserved;
  uint32_t app_id;
  uint32_t present;
  uint32_t playtime_forever_minutes;
  uint32_t playtime_2weeks_minutes;
  uint32_t last_played_unix_seconds;
  uint32_t reserved1;
} sc_player_playtime_row;

/* Resolves a bounded set of account ids into a process-local profile handle, read one field at a time with
   sc_player_profile_field_read / sc_player_profile_text_copy. `account_ids` is an array of `account_count`
   identities, all non-zero; a zero count, a zero identity, or more than the SDK's ceiling is a caller error.
   Reports SC_STATUS_UNSUPPORTED when the engine has no player plane, so a host that found SC_CAPABILITY_PLAYER
   clear does not mistake an empty profile set for "no persona". The handle is a child of the engine and is
   retired by sc_player_profiles_release or by releasing the engine. */
SC_API sc_status sc_player_profiles_open(sc_engine_handle engine, const uint64_t* account_ids,
                                         size_t account_count, sc_player_profiles_handle* out_handle);
/* Reports how many profiles a resolved handle holds, which bounds the index of every field read. */
SC_API sc_status sc_player_profiles_count(sc_player_profiles_handle handle, uint32_t* out_count);
/* Reads one SC_PLAYER_PROFILE_* field of one resolved profile. An index outside the handle's count and an
   ordinal this release does not define are caller errors. */
SC_API sc_status sc_player_profile_field_read(sc_player_profiles_handle handle, uint32_t index,
                                              uint32_t ordinal, sc_player_field_value* out);
/* Copies one text field of one resolved profile through the frame's two-pass rule: capacity zero with a null
   buffer writes the byte length and answers SC_STATUS_INVALID_ARGUMENT, a smaller buffer loses nothing
   silently, and a buffer of at least the reported length succeeds. The account-identity ordinal is scalar and
   is refused. The avatar is copied as its hash, never a URL. */
SC_API sc_status sc_player_profile_text_copy(sc_player_profiles_handle handle, uint32_t index,
                                             uint32_t ordinal, uint8_t* out, size_t capacity,
                                             uint64_t* out_length);
/* Retires a resolved profile set. Repeating release reports SC_STATUS_INVALID_HANDLE. */
SC_API sc_status sc_player_profiles_release(sc_player_profiles_handle handle);
/* Reads one App's playtime for the signed-in account into a caller-owned row. The caller never names the
   account: it is the session's own. Reports SC_STATUS_UNSUPPORTED when the engine has no player plane, and a
   caller error for a null output, a short struct, or a zero App. */
SC_API sc_status sc_player_playtime_read(sc_engine_handle engine, uint64_t app_id,
                                         sc_player_playtime_row* out_row);

/* Versioned request for one depot-backed range stream. The whole struct is required: a caller either knows this
   family or does not call it. The named file must be one the decoded manifest describes, and the engine must
   advertise SC_CAPABILITY_RANGE_STREAM, which it does exactly when a session-backed data plane is installed. */
typedef struct sc_stream_request {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t app_id;
  uint64_t depot_id;
  uint64_t manifest_id;
  const uint8_t* file_path;
  size_t file_path_length;
  uint64_t cache_capacity_bytes;
  uint32_t retry_limit;
  uint32_t reserved2;
} sc_stream_request;

/* Logical byte demand from a player. Android may map media time to position/buffered bytes before calling. */
typedef struct sc_stream_demand {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t position;
  uint64_t buffered_bytes;
  uint64_t throughput_bytes_per_second;
  uint64_t bitrate_bits_per_second;
  uint32_t rebuffered;
  uint32_t reserved2;
} sc_stream_demand;

/* Observable bounded rolling buffer state. No field represents durable or complete-file cache progress. */
typedef struct sc_stream_buffer_snapshot {
  uint32_t struct_size;
  uint32_t cancelled;
  uint64_t position;
  uint64_t target_bytes;
  uint64_t prefetch_offset;
  uint64_t prefetch_bytes;
  uint64_t generation;
  uint64_t cached_bytes;
  /* Bytes resident without a gap from position. Appended in ABI minor 40. */
  uint64_t contiguous_cached_bytes;
} sc_stream_buffer_snapshot;

typedef struct sc_stream_telemetry {
  uint32_t struct_size; uint32_t reserved;
  uint64_t fetch_started, fetch_completed, fetch_failed, deduplicated, foreground_waits, stale_completions;
  uint64_t fetch_micros, queue_micros, lock_micros, decode_micros;
  uint64_t cache_hits, cache_misses, cache_evictions;
  /* Foreground-only fetch accounting, appended in ABI minor 40. */
  uint64_t foreground_fetch_started, foreground_fetch_completed, foreground_fetch_failed;
  uint64_t foreground_fetch_micros, foreground_decode_micros;
  /* Real generation-cancellation outcomes, appended in ABI minor 47. */
  uint64_t cancelled_requests, cancelled_bytes;
  /* Foreground reads reusing completed speculative fetches, appended in ABI minor 49. */
  uint64_t foreground_reused;
} sc_stream_telemetry;

/* Typed read failures. Append-only: existing ordinals must never be renumbered. */
enum {
  SC_STREAM_FAILURE_NONE = 0,
  SC_STREAM_FAILURE_CLOSED = 1,
  SC_STREAM_FAILURE_CANCELLED = 2,
  SC_STREAM_FAILURE_SESSION_GENERATION_LOST = 3,
  SC_STREAM_FAILURE_CDN_CANDIDATES_EXHAUSTED = 4,
  SC_STREAM_FAILURE_TRANSPORT_CONNECT = 5,
  SC_STREAM_FAILURE_TRANSPORT_TLS = 6,
  SC_STREAM_FAILURE_TRANSPORT_BODY = 7,
  SC_STREAM_FAILURE_CONTENT_CORRUPTED = 8,
  SC_STREAM_FAILURE_INVALID_RANGE = 9,
  SC_STREAM_FAILURE_INTERNAL = 10,
};

/* Sanitized provider family derived inside the SDK from a successful candidate hostname. */
enum {
  SC_CDN_PROVIDER_UNKNOWN = 0,
  SC_CDN_PROVIDER_VALVE = 1,
  SC_CDN_PROVIDER_STEAMCHINA = 2,
  SC_CDN_PROVIDER_HUAWEI_CLOUD = 3,
  SC_CDN_PROVIDER_BAISHAN_CLOUD = 4,
  SC_CDN_PROVIDER_TENCENT_CLOUD = 5,
  SC_CDN_PROVIDER_ALIBABA_CLOUD = 6,
  SC_CDN_PROVIDER_NETEASE_CLOUD = 7,
  SC_CDN_PROVIDER_CHINANETCENTER = 8,
  SC_CDN_PROVIDER_FASTLY = 9,
  SC_CDN_PROVIDER_EDGECAST = 10,
  SC_CDN_PROVIDER_OTHER = 11,
  SC_CDN_PROVIDER_SINA_CLOUD = 12,
};

/* One coherent read result: all fields describe the same call. */
typedef struct sc_stream_read_result {
  uint32_t struct_size;
  uint32_t failure;
  uint64_t written;
  uint64_t generation;
  uint32_t cdn_provider;
  uint32_t reserved;
} sc_stream_read_result;

/* Opens a range stream over one manifest file. Resolving and authorizing happen inside the SDK; the handle
   serves any range of that file through the same bounded chunk source and cache the download plane uses. */
SC_API sc_status sc_stream_open(sc_engine_handle engine, const sc_stream_request* request,
                                sc_stream_handle* out);
SC_API sc_status sc_stream_preview_create(const uint8_t* data, size_t length, sc_stream_handle* out);
SC_API sc_status sc_stream_read(sc_stream_handle stream, uint64_t position, uint8_t* data,
                                size_t capacity, size_t* written);
/* Versioned additive read. The legacy call above retains its exact signature and status behavior. */
SC_API sc_status sc_stream_read_ex(sc_stream_handle stream, uint64_t position, uint8_t* data,
                                   size_t capacity, sc_stream_read_result* out);
/* Copies the last successful bare transport hostname; empty means no CDN-backed read has completed. */
SC_API sc_status sc_stream_current_cdn_host(sc_stream_handle stream, uint8_t* buffer,
                                            size_t capacity, size_t* out_length);
/* Publishes bounded speculative work without waiting for network or decode. */
SC_API sc_status sc_stream_update_demand(sc_stream_handle stream, const sc_stream_demand* demand);
/* Advances generation synchronously before a new-position read and cancels old speculative requests. */
SC_API sc_status sc_stream_seek(sc_stream_handle stream, uint64_t position, uint64_t* out_generation);
SC_API sc_status sc_stream_get_buffer_snapshot(sc_stream_handle stream, sc_stream_buffer_snapshot* out);
SC_API sc_status sc_stream_get_telemetry(sc_stream_handle stream, sc_stream_telemetry* out);
/* Invalidates only the current demand generation; the stream remains readable and accepts later demand. */
SC_API sc_status sc_stream_cancel_demand(sc_stream_handle stream);
SC_API sc_status sc_stream_cancel(sc_stream_handle stream);
SC_API sc_status sc_stream_close(sc_stream_handle stream);
SC_API sc_status sc_stream_release(sc_stream_handle stream);

/* Versioned request for one decoded manifest's file list. The whole struct is required: a caller either knows
   this family or does not call it. It takes the same content identity a range stream takes, and the engine must
   advertise SC_CAPABILITY_RANGE_STREAM, which it does exactly when a session-backed data plane is installed:
   the manifest is decoded with the Depot Key inside the SDK, so this is part of the same family as streaming,
   not a capability of its own. */
typedef struct sc_manifest_files_request {
  uint32_t struct_size;
  uint32_t reserved;
  uint64_t app_id;
  uint64_t depot_id;
  uint64_t manifest_id;
} sc_manifest_files_request;

/* The ordinal space a file row's state uses. Append-only from the first release that publishes it; this
   release defines one reading, because a row exists exactly when its index is inside the list. */
enum {
  SC_MANIFEST_FILE_STATE_PRESENT = 0,
};

/* One file of a decoded manifest, read by index. `size` is the decoded file's size and `chunk_count` is how
   many chunks it is made of; `flags` is the manifest's own file flag word, the directory bit included. */
typedef struct sc_manifest_file_row {
  uint32_t struct_size;
  uint32_t reserved;
  uint32_t state;
  uint32_t flags;
  uint64_t size;
  uint32_t chunk_count;
  uint32_t reserved2;
} sc_manifest_file_row;

/* Resolves one content identity and lists the decoded manifest's files. The paths it reports are the paths the
   manifest states, so one can be handed straight to sc_stream_open. */
SC_API sc_status sc_manifest_files_open(sc_engine_handle engine,
                                        const sc_manifest_files_request* request,
                                        sc_manifest_list_handle* out);
/* Reports how many files a list holds. */
SC_API sc_status sc_manifest_files_count(sc_manifest_list_handle list, uint32_t* out_count);
/* Reads one file row by index. An index outside the list is an argument error, not an absent row. */
SC_API sc_status sc_manifest_file_read(sc_manifest_list_handle list, uint32_t index,
                                       sc_manifest_file_row* out);
/* Copies one file's manifest path. `*out_length` always receives the path's full length; a buffer too small
   reports SC_STATUS_BUFFER_TOO_SMALL and copies nothing. */
SC_API sc_status sc_manifest_file_path_copy(sc_manifest_list_handle list, uint32_t index,
                                            uint8_t* buffer, size_t capacity, size_t* out_length);
SC_API sc_status sc_manifest_files_release(sc_manifest_list_handle list);

SC_API sc_status sc_event_poll(sc_engine_handle engine, sc_event* out, uint32_t timeout_ms);
SC_API sc_status sc_last_error_message(uint8_t* buffer, size_t capacity, size_t* out_length);
SC_API sc_status sc_handle_release(uint64_t handle, uint32_t kind);
/* Starts a provider-backed download. Reports SC_STATUS_UNSUPPORTED without a data plane. */
SC_API sc_status sc_download_start(sc_engine_handle engine, const sc_download_request* request,
                                   sc_task_handle* out_task);
SC_API sc_status sc_task_get_status(sc_task_handle task, sc_task_status* out);
SC_API sc_status sc_task_poll_event(sc_task_handle task, sc_event* out, uint32_t timeout_ms);
SC_API sc_status sc_task_last_error(sc_task_handle task, uint8_t* out, size_t capacity,
                                    size_t* out_length);
SC_API sc_status sc_session_create(sc_engine_handle engine, sc_session_handle* out_session);
SC_API sc_status sc_session_get_capabilities(sc_session_handle session, sc_session_capabilities* out);
SC_API sc_status sc_session_get_state(sc_session_handle session, sc_session_state* out);
/* Writes the signed-in account's SteamID64 as an identifier, or 0 when no account is signed in. The value is
   account data, not a credential: no token is read or returned, and a Steam id is never zero. */
SC_API sc_status sc_session_account_id(sc_session_handle session, uint64_t* out_account_id);
SC_API sc_status sc_session_poll_event(sc_session_handle session, sc_session_event* out, uint32_t timeout_ms);
SC_API sc_status sc_session_get_challenge(sc_session_handle session, sc_session_challenge* out);
SC_API sc_status sc_session_challenge_text(sc_session_handle session, uint32_t field, uint8_t* out,
                                           size_t capacity, size_t* out_length);
SC_API sc_status sc_session_begin_anonymous_logon(sc_session_handle session);
SC_API sc_status sc_session_begin_account_logon(sc_session_handle session, const uint8_t* account_name,
                                                size_t account_name_length, const uint8_t* password,
                                                size_t password_length);
SC_API sc_status sc_session_respond_to_challenge(sc_session_handle session, const uint8_t* challenge_id,
                                                 size_t challenge_id_length, const uint8_t* answer,
                                                 size_t answer_length);
/* Copies the refresh token the session retained after a logon into a caller-owned buffer, for the host to
   persist in its own encrypted store. The value is a secret: it is written only into the caller's buffer and
   never into a diagnostic. A session with nothing retained reports SC_STATUS_NO_EVENT with a zero length, and
   a short buffer reports the required length without truncating. */
SC_API sc_status sc_session_refresh_token(sc_session_handle session, uint8_t* out, size_t capacity,
                                          size_t* out_length);
SC_API sc_status sc_session_restore(sc_session_handle session, const uint8_t* account_name,
                                    size_t account_name_length, const uint8_t* token,
                                    size_t token_length);
SC_API sc_status sc_session_logout(sc_session_handle session);
/* Performs one host-scheduled maintenance step. Non-zero auto_reconnect opts in to rebuilding the session. */
SC_API sc_status sc_session_maintain(sc_session_handle session, uint32_t auto_reconnect,
                                     sc_session_maintenance_result* out);
/* Drains whatever the peer already sent. An idle link reports SC_SESSION_PUMP_IDLE and is left untouched. */
SC_API sc_status sc_session_pump(sc_session_handle session, sc_session_pump_result* out);
/* Re-establishes the session from the retained token. Nothing is re-sent automatically. */
SC_API sc_status sc_session_reconnect(sc_session_handle session, sc_session_reconnect_result* out);
/* Every confirmation the pending logon challenge allows, as a mask of SC_SESSION_GUARD_*_BIT; 0 means none. */
SC_API sc_status sc_session_guard_choices(sc_session_handle session, uint64_t* out_mask);
/* Selects which of those confirmations this logon uses; takes an SC_SESSION_GUARD_* value. */
SC_API sc_status sc_session_choose_guard(sc_session_handle session, uint32_t choice);
SC_API sc_status sc_session_last_error(sc_session_handle session, uint8_t* out, size_t capacity,
                                       size_t* out_length);
SC_API sc_status sc_session_release(sc_session_handle session);
SC_API sc_status sc_chunk_checksum(const uint8_t* data, size_t length, uint32_t* out_checksum);
SC_API sc_status sc_chunk_verify(const uint8_t* data, size_t length, uint32_t expected_checksum,
                                 uint8_t* out_matches);
SC_API sc_status sc_chunk_decode(const uint8_t* encrypted, size_t length, const uint8_t* key,
                                 size_t key_length, uint32_t expected_checksum,
                                 uint32_t uncompressed_length, uint8_t* out, size_t out_capacity,
                                 size_t* out_length);

#ifdef __cplusplus
}

#include <cstddef>
#include <cstdint>
#include <stdexcept>
#include <string>
#include <utility>

namespace sc {

inline std::string last_error_message() {
  std::size_t length = 0;
  (void)sc_last_error_message(nullptr, 0, &length);
  if (length == 0) return "Steam Content SDK native call failed";

  std::string message(length, '\0');
  std::size_t actual_length = 0;
  if (sc_last_error_message(reinterpret_cast<std::uint8_t*>(message.data()), message.size(),
                            &actual_length) != SC_STATUS_OK) {
    return "Steam Content SDK native call failed";
  }
  message.resize(actual_length);
  return message;
}

class status_error : public std::runtime_error {
 public:
  status_error(sc_status status, std::string message)
      : std::runtime_error(std::move(message)), status_(status) {}

  sc_status status() const noexcept { return status_; }

 private:
  sc_status status_;
};

inline void check(sc_status status) {
  if (status != SC_STATUS_OK) throw status_error(status, last_error_message());
}

/// Copies text from an ABI function that reports its required length with BUFFER_TOO_SMALL.
template <typename Copy>
inline std::string copy_text(Copy&& copy) {
  std::size_t length = 0;
  const sc_status query = copy(nullptr, 0, &length);
  if (query != SC_STATUS_OK && query != SC_STATUS_BUFFER_TOO_SMALL) check(query);
  if (length == 0) return {};

  std::string text(length, '\0');
  for (;;) {
    std::size_t actual = 0;
    const sc_status status = copy(reinterpret_cast<std::uint8_t*>(text.data()), text.size(), &actual);
    if (status == SC_STATUS_BUFFER_TOO_SMALL) {
      text.resize(actual);
      continue;
    }
    check(status);
    text.resize(actual);
    return text;
  }
}

/// Returns the feature mask the library's ABI provides.
inline std::uint64_t abi_features() {
  std::uint64_t features = 0;
  check(sc_abi_features(&features));
  return features;
}

class task {
 public:
  task() noexcept = default;
  task(const task&) = delete;
  task& operator=(const task&) = delete;
  task(task&& other) noexcept : value_(std::exchange(other.value_, 0)) {}
  task& operator=(task&& other) noexcept {
    if (this != &other) {
      reset();
      value_ = std::exchange(other.value_, 0);
    }
    return *this;
  }
  ~task() { reset(); }

  sc_task_handle get() const noexcept { return value_; }
  explicit operator bool() const noexcept { return value_ != 0; }
  void cancel() const { check(sc_task_cancel(value_)); }
  void pause() const { check(sc_task_pause(value_)); }
  void resume() const { check(sc_task_resume(value_)); }
  void reset() noexcept {
    if (value_ != 0) {
      (void)sc_task_release(value_);
      value_ = 0;
    }
  }

 private:
  explicit task(sc_task_handle value) noexcept : value_(value) {}

  sc_task_handle value_ = 0;
  friend class engine;
};

class session {
 public:
  session() noexcept = default;
  session(const session&) = delete;
  session& operator=(const session&) = delete;
  session(session&& other) noexcept : value_(std::exchange(other.value_, 0)) {}
  session& operator=(session&& other) noexcept {
    if (this != &other) {
      reset();
      value_ = std::exchange(other.value_, 0);
    }
    return *this;
  }
  ~session() { reset(); }

  sc_session_handle get() const noexcept { return value_; }
  explicit operator bool() const noexcept { return value_ != 0; }

  sc_session_capabilities capabilities() const {
    sc_session_capabilities value{};
    value.struct_size = sizeof(value);
    check(sc_session_get_capabilities(value_, &value));
    return value;
  }
  std::uint32_t state() const {
    sc_session_state value{};
    value.struct_size = sizeof(value);
    check(sc_session_get_state(value_, &value));
    return value.state;
  }
  sc_session_event poll_event(std::uint32_t timeout_ms = 0) const {
    sc_session_event value{};
    value.struct_size = sizeof(value);
    check(sc_session_poll_event(value_, &value, timeout_ms));
    return value;
  }
  sc_session_challenge challenge() const {
    sc_session_challenge value{};
    value.struct_size = sizeof(value);
    check(sc_session_get_challenge(value_, &value));
    return value;
  }
  /// Reads the pending challenge identifier or QR URI. A QR URI is a secret; never log it.
  std::string challenge_text(std::uint32_t field) const {
    return copy_text([&](std::uint8_t* out, std::size_t capacity, std::size_t* length) {
      return sc_session_challenge_text(value_, field, out, capacity, length);
    });
  }
  void begin_anonymous_logon() const { check(sc_session_begin_anonymous_logon(value_)); }
  /// The password exists only for this call; the SDK never returns, logs, or stores it.
  void begin_account_logon(const std::string& account_name, const std::string& password) const {
    check(sc_session_begin_account_logon(
        value_, reinterpret_cast<const std::uint8_t*>(account_name.data()), account_name.size(),
        reinterpret_cast<const std::uint8_t*>(password.data()), password.size()));
  }
  void respond_to_challenge(const std::string& challenge_id, const std::string& answer) const {
    check(sc_session_respond_to_challenge(
        value_, reinterpret_cast<const std::uint8_t*>(challenge_id.data()), challenge_id.size(),
        reinterpret_cast<const std::uint8_t*>(answer.data()), answer.size()));
  }
  void restore(const std::string& account_name, const std::string& token) const {
    check(sc_session_restore(value_, reinterpret_cast<const std::uint8_t*>(account_name.data()),
                             account_name.size(),
                             reinterpret_cast<const std::uint8_t*>(token.data()), token.size()));
  }
  void logout() const { check(sc_session_logout(value_)); }
  sc_session_maintenance_result maintain(bool auto_reconnect) const {
    sc_session_maintenance_result value{};
    value.struct_size = sizeof(value);
    check(sc_session_maintain(value_, auto_reconnect ? 1u : 0u, &value));
    return value;
  }
  sc_session_pump_result pump() const {
    sc_session_pump_result value{};
    value.struct_size = sizeof(value);
    check(sc_session_pump(value_, &value));
    return value;
  }
  sc_session_reconnect_result reconnect() const {
    sc_session_reconnect_result value{};
    value.struct_size = sizeof(value);
    check(sc_session_reconnect(value_, &value));
    return value;
  }
  std::string last_error() const {
    return copy_text([&](std::uint8_t* out, std::size_t capacity, std::size_t* length) {
      return sc_session_last_error(value_, out, capacity, length);
    });
  }
  void release() {
    if (value_ != 0) {
      check(sc_session_release(value_));
      value_ = 0;
    }
  }
  void reset() noexcept {
    if (value_ != 0) {
      (void)sc_session_release(value_);
      value_ = 0;
    }
  }

 private:
  explicit session(sc_session_handle value) noexcept : value_(value) {}
  sc_session_handle value_ = 0;
  friend class engine;
};

class engine {
 public:
  engine() noexcept = default;
  engine(const engine&) = delete;
  engine& operator=(const engine&) = delete;
  engine(engine&& other) noexcept : value_(std::exchange(other.value_, 0)) {}
  engine& operator=(engine&& other) noexcept {
    if (this != &other) {
      reset();
      value_ = std::exchange(other.value_, 0);
    }
    return *this;
  }
  ~engine() { reset(); }

  /// Creates an engine with host-owned settings; a session mode performs bounded network work.
  static engine create_with_settings(const sc_engine_settings& settings) {
    sc_engine_handle value = 0;
    check(sc_engine_create_with_settings(&settings, &value));
    return engine(value);
  }
  static engine create(const sc_engine_options* options = nullptr) {
    sc_engine_handle value = 0;
    check(sc_engine_create(options, &value));
    return engine(value);
  }

  sc_engine_handle get() const noexcept { return value_; }
  explicit operator bool() const noexcept { return value_ != 0; }
  void start() const { check(sc_engine_start(value_)); }
  std::uint32_t state() const {
    std::uint32_t value = 0;
    check(sc_engine_state(value_, &value));
    return value;
  }
  sc_engine_info info() const {
    sc_engine_info value{};
    value.struct_size = sizeof(sc_engine_info);
    check(sc_engine_get_info(value_, &value));
    return value;
  }
  task create_task() const {
    sc_task_handle value = 0;
    check(sc_task_create(value_, &value));
    return task(value);
  }
  session open_session() const {
    sc_session_handle value = 0;
    check(sc_session_create(value_, &value));
    return session(value);
  }
  sc_event poll_event(std::uint32_t timeout_ms = 0) const {
    sc_event event{};
    check(sc_event_poll(value_, &event, timeout_ms));
    return event;
  }
  void close() const { check(sc_engine_close(value_)); }
  void reset() noexcept {
    if (value_ != 0) {
      (void)sc_engine_release(value_);
      value_ = 0;
    }
  }

 private:
  explicit engine(sc_engine_handle value) noexcept : value_(value) {}

  sc_engine_handle value_ = 0;
};

class preview_stream {
 public:
  preview_stream() noexcept = default;
  preview_stream(const preview_stream&) = delete;
  preview_stream& operator=(const preview_stream&) = delete;
  preview_stream(preview_stream&& other) noexcept : value_(std::exchange(other.value_, 0)) {}
  preview_stream& operator=(preview_stream&& other) noexcept {
    if (this != &other) {
      reset();
      value_ = std::exchange(other.value_, 0);
    }
    return *this;
  }
  ~preview_stream() { reset(); }

  static preview_stream create(const std::uint8_t* data, std::size_t length) {
    sc_stream_handle value = 0;
    check(sc_stream_preview_create(data, length, &value));
    return preview_stream(value);
  }

  sc_stream_handle get() const noexcept { return value_; }
  explicit operator bool() const noexcept { return value_ != 0; }
  std::size_t read(std::uint64_t position, std::uint8_t* data, std::size_t capacity) const {
    std::size_t written = 0;
    check(sc_stream_read(value_, position, data, capacity, &written));
    return written;
  }
  void cancel() const { check(sc_stream_cancel(value_)); }
  void close() const { check(sc_stream_close(value_)); }
  void reset() noexcept {
    if (value_ != 0) {
      (void)sc_stream_release(value_);
      value_ = 0;
    }
  }

 private:
  explicit preview_stream(sc_stream_handle value) noexcept : value_(value) {}

  sc_stream_handle value_ = 0;
};

}  // namespace sc
#endif

#endif
