"use strict";

const path = require("node:path");

const STATUS = Object.freeze({
  OK: 0,
  NO_EVENT: 1,
  INVALID_ARGUMENT: 2,
  INVALID_HANDLE: 3,
  CLOSED: 4,
  INTERNAL: 5,
  PANIC: 6,
  EVENT_OVERFLOW: 7,
  BUFFER_TOO_SMALL: 8,
  INVALID_STRUCT_SIZE: 9,
  UNSUPPORTED: 10,
});

const ENGINE_STATES = Object.freeze(["created", "running", "closing", "closed"]);

/** Session lifecycle states, in the C ABI's own ordinal order. */
const SESSION_STATES = Object.freeze([
  "disconnected",
  "connecting",
  "connected",
  "authenticating",
  "authenticated",
  "reconnecting",
  "closed",
]);

/** How an engine obtains a session, mirroring `SC_SESSION_MODE_*`. */
const SESSION_MODE = Object.freeze({ NONE: 0, ANONYMOUS: 1, ACCOUNT: 2 });

/** CM transport for a bootstrapped session, mirroring `SC_SESSION_TRANSPORT_*`. */
const SESSION_TRANSPORT = Object.freeze({ STEAM3: 0, WEBSOCKET: 1 });

/** Download task states, in the C ABI's own ordinal order, mirroring `SC_TASK_STATE_*`. */
const TASK_STATES = Object.freeze([
  "queued",
  "resolving",
  "authenticating",
  "downloading",
  "paused",
  "verifying",
  "committing",
  "completed",
  "failed",
  "cancelled",
]);

/** Task event kinds, mirroring `SC_TASK_EVENT_*`. */
const TASK_EVENT_KINDS = Object.freeze({
  PHASE_CHANGED: 8,
  MANIFEST_RESOLVED: 9,
  CHUNK_PROGRESS: 10,
  CHECKPOINT_COMMITTED: 11,
  RETRY_SCHEDULED: 12,
  THROUGHPUT_UPDATED: 13,
  COMPLETED: 14,
  FAILED: 15,
  CANCELLED: 16,
  PAUSED: 17,
  RESUMED: 18,
  PREPARATION_RESOLUTION_STARTED: 19,
  PREPARATION_MANIFEST_REQUEST_CODE_READY: 20,
  PREPARATION_CONTENT_SERVERS_READY: 21,
  PREPARATION_DEPOT_KEY_READY: 22,
  PREPARATION_CDN_TOKENS_READY: 23,
  PREPARATION_MANIFEST_FETCHED: 24,
  PREPARATION_MANIFEST_DECODED: 25,
  PREPARATION_EXECUTION_ADMITTED: 26,
  PREPARATION_RESUME_SCAN_COMPLETED: 27,
  PREPARATION_FIRST_NETWORK_RECEIVED: 28,
  PREPARATION_FIRST_WRITE_COMPLETED: 29,
  PREPARATION_FIRST_CHECKPOINT_COMPLETED: 30,
});

/** Stable task failure ordinals carried by a `FAILED` task event, mirroring `SC_TASK_FAILURE_*`. */
const TASK_FAILURES = Object.freeze({
  NONE: 0,
  CANCELLED: 1,
  NETWORK: 2,
  STORAGE: 3,
  CONTENT_CORRUPTED: 4,
  AUTHORIZATION: 5,
  INVALID_INPUT: 6,
  INTERNAL: 7,
  CDN_REFUSED: 8,
  NO_PROGRESS: 9,
  ABORT_TIMEOUT: 10,
  SESSION_GENERATION_LOST: 11,
  CONTENT_DIRECTORY_UNAVAILABLE: 12,
  MANIFEST_TRANSPORT_UNAVAILABLE: 13,
});

/** Feature bits the library's ABI provides, mirroring `SC_FEATURE_*` (ADR 0024). */
const FEATURES = Object.freeze({
  CHUNK_PRIMITIVES: 1 << 0,
  STRUCT_SIZE_VALIDATION: 1 << 1,
  CAPABILITY_QUERY: 1 << 2,
});

/**
 * Engine capability bits, mirroring `SC_CAPABILITY_*`.
 *
 * The C ABI sets a bit only when the family is implemented and installed, so `DOWNLOAD_CONTROL`,
 * `RANGE_STREAM`, `SESSION`, `WORKSHOP`, and `PLAYER` stay clear until the engine actually has the
 * provider behind them. `SteamContentEngine.info()` reports the mask this engine answered with, and the
 * entry points report `UNSUPPORTED` when the matching capability is clear.
 */
const CAPABILITIES = Object.freeze({
  TASK_HANDLES: 1 << 0,
  PREVIEW_STREAM: 1 << 1,
  SESSION: 1 << 2,
  RESOLUTION: 1 << 3,
  DOWNLOAD_CONTROL: 1 << 4,
  RANGE_STREAM: 1 << 5,
  WORKSHOP: 1 << 6,
  PLAYER: 1 << 7,
});

/**
 * One bit per Workshop operation, mirroring the `SC_WORKSHOP_*` operation constants (ADR 0029).
 *
 * The ordinals are append-only and the same mask carries what a provider advertises and what this ABI
 * release can call, so a host gates on the intersection the negotiation report computes.
 */
const WORKSHOP_OPERATIONS = Object.freeze({
  DETAILS: 1 << 0,
  SEARCH: 1 << 1,
  AUTHOR_ITEMS: 1 << 2,
  PERSONAL_ITEMS: 1 << 3,
  COMMENTS: 1 << 4,
  SET_SUBSCRIBED: 1 << 5,
  SET_FAVORITED: 1 << 6,
  RESOLVE: 1 << 7,
  POST_COMMENT: 1 << 8,
});

/**
 * The stage a Workshop item resolution stopped at, mirroring `SC_WORKSHOP_RESOLVE_STAGE_*` (ADR 0026).
 *
 * `RESOLVED` is zero and is not part of the mirrored run: zero is what an unwritten response holds, so a
 * stage of zero a caller somehow read would not be a claim that a resolution happened. Every other number
 * mirrors the core's `ContentResolutionStage` in its declaration order.
 */
const WORKSHOP_RESOLVE_STAGES = Object.freeze({
  RESOLVED: 0,
  NOT_AUTHENTICATED: 1,
  PRODUCT_INFO: 2,
  MANIFEST_REQUEST_CODE: 3,
  CONTENT_SERVERS: 4,
  DEPOT_KEY: 5,
  MANIFEST_FETCH: 6,
  MANIFEST_DECODE: 7,
  WORKSHOP_DETAILS: 8,
  SESSION_UNAVAILABLE: 9,
  WORKSHOP_DEPOT: 10,
  MANIFEST_IDENTITY: 11,
  CLOSED: 12,
  SESSION_GENERATION_LOST: 13,
});

/** The three identity rows a resolution reports, in the order the response carries them. */
const WORKSHOP_IDENTITY_FIELDS = Object.freeze({
  APP: 1,
  DEPOT: 2,
  MANIFEST: 3,
});

/** The presence state of a Workshop field, mirroring the `SC_WORKSHOP_FIELD_*` ordinals (ADR 0029). */
/** The one reading this release publishes for a manifest file row, mirroring `SC_MANIFEST_FILE_STATE_*`. */
const MANIFEST_FILE_STATES = Object.freeze({
  PRESENT: 0,
});

const WORKSHOP_FIELD_STATES = Object.freeze({
  VALUE: 1,
  UNKNOWN: 2,
  UNSUPPORTED: 3,
  DENIED: 4,
});

/** The logical source that reported a Workshop field or response, mirroring `SC_WORKSHOP_SOURCE_*`. */
const WORKSHOP_SOURCES = Object.freeze({
  NONE: 0,
  WEB_API: 1,
  COMMUNITY: 2,
  UNIFIED_MESSAGES: 3,
  SYNTHETIC: 4,
});

/** What a `DENIED` field requires, carried as `detail`, mirroring `SC_WORKSHOP_AUTH_*`. */
const WORKSHOP_AUTHORIZATIONS = Object.freeze({
  NONE: 0,
  SIGNED_IN: 1,
  ACCOUNT_OWNER: 2,
  ITEM_AUTHOR: 3,
});

/** One resolved item's field ordinals, the rows of the ADR 0029 details table. */
const WORKSHOP_ITEM_FIELDS = Object.freeze({
  ITEM: 1,
  APP: 2,
  CONTENT_TYPE: 3,
  TITLE: 4,
  AUTHOR: 5,
  PREVIEW_URL: 6,
  TAG_COUNT: 7,
  SUBSCRIPTIONS: 8,
  FAVOURITES: 9,
  UPDATED_AT: 10,
  DESCRIPTION: 11,
  CREATED_AT: 12,
  FILE_SIZE: 13,
  VISIBILITY: 14,
  SUBSCRIBED: 15,
  FAVOURITED: 16,
  VIEWS: 17,
});

/** The text-copy ordinals, a second numbering the ADR fixes alongside `WORKSHOP_ITEM_FIELDS`. */
const WORKSHOP_TEXT_FIELDS = Object.freeze({
  TITLE: 1,
  DESCRIPTION: 2,
  PREVIEW_URL: 3,
});

/**
 * A comment's field ordinals, printed by the Rust FFI's `workshop_comment_field` and named in the C
 * header's `SC_WORKSHOP_COMMENT_*` space.
 *
 * This is a different vocabulary from `WORKSHOP_ITEM_FIELDS`: a comment is not a summary, so the same
 * number means a different row on each page kind. `BODY` is also the comment text-copy ordinal.
 */
const WORKSHOP_COMMENT_FIELDS = Object.freeze({
  ID: 1,
  ITEM: 2,
  AUTHOR: 3,
  BODY: 4,
  CREATED_AT: 5,
  UPDATED_AT: 6,
});

/** How a browse or search response is ordered, append-only, mirroring `SC_WORKSHOP_SORT_*`. */
const WORKSHOP_SORTS = Object.freeze({
  RELEVANCE: 1,
  MOST_RECENT: 2,
  LAST_UPDATED: 3,
  MOST_SUBSCRIBED: 4,
  MOST_FAVORITED: 5,
  MOST_POPULAR: 6,
  TOTAL_VOTES: 7,
  FRIENDS_FAVORITED: 8,
  FRIENDS_CREATED: 9,
});

/**
 * The trend window a browse or search request asks for, mirroring `SC_WORKSHOP_TREND_*`.
 *
 * This release publishes the vocabulary but can only express `DEFAULT`; every other value is refused
 * with a typed `UNSUPPORTED` rather than answered as a different query.
 */
const WORKSHOP_TREND_WINDOWS = Object.freeze({
  DEFAULT: 0,
  DAY: 1,
  WEEK: 2,
  MONTH: 3,
  YEAR: 4,
  ALL_TIME: 5,
});

/** The personal-content collection a personal-items request asks for, mirroring `SC_WORKSHOP_PERSONAL_*`. */
const WORKSHOP_PERSONAL_SORTS = Object.freeze({
  DEFAULT: 0,
  RELATIONSHIP_DATE_DESC: 1,
  TITLE_ASC: 2,
  UPDATED_DESC: 3,
  CREATED_DESC: 4,
});

const WORKSHOP_PERSONAL_LISTS = Object.freeze({
  PUBLISHED: 1,
  SUBSCRIBED: 2,
  FAVORITED: 3,
});

/** The ordering a comments request asks for, a separate space from `WORKSHOP_SORTS`. */
const WORKSHOP_COMMENT_SORTS = Object.freeze({
  OLDEST_FIRST: 1,
  NEWEST_FIRST: 2,
});

/**
 * What kind of Workshop content an item is, in the same numbering a content-type filter and a field
 * read share.
 *
 * The C header's content-type field row names this space but does not print its values, so the numbers
 * come from the Rust FFI's `workshop_content_type` module, which the header's filter comment points at.
 */
const WORKSHOP_CONTENT_TYPES = Object.freeze({
  ITEM: 1,
  COLLECTION: 2,
  ARTWORK: 3,
  VIDEO: 4,
  SCREENSHOT: 5,
  GUIDE: 6,
  INTEGRATED_GUIDE: 7,
  CONTROLLER_BINDING: 8,
  GAME_MANAGED_ITEM: 9,
});

/**
 * An item's visibility, as a field read reports it.
 *
 * Like the content types, the C header's `SC_WORKSHOP_ITEM_VISIBILITY` row names the space without
 * printing its values; the Rust FFI's `workshop_visibility` module fixes them.
 */
const WORKSHOP_VISIBILITIES = Object.freeze({
  ANY: 1,
  PUBLIC: 2,
  FRIENDS_ONLY: 3,
  PRIVATE: 4,
  UNLISTED: 5,
});

/**
 * One profile's field ordinals, one-based and append-only, mirroring `SC_PLAYER_PROFILE_*` (ADR 0032).
 *
 * `ACCOUNT_ID` is a scalar and is read through `PlayerProfiles.field`, where it carries its number in
 * `value`; `PERSONA_NAME` and `AVATAR_HASH` are text fields and are copied through
 * `PlayerProfiles.text`. The avatar crosses this surface as the hash the service reported, never a URL.
 */
const PLAYER_PROFILE_FIELDS = Object.freeze({
  ACCOUNT_ID: 1,
  PERSONA_NAME: 2,
  AVATAR_HASH: 3,
});

/**
 * The presence state of a player field, mirroring the `SC_PLAYER_FIELD_*` ordinals (ADR 0032).
 *
 * This is the same four-number vocabulary `WORKSHOP_FIELD_STATES` publishes, so a host translates
 * nothing between the two families, and `detail` keeps the same `UNSUPPORTED`/`DENIED` meaning.
 */
const PLAYER_FIELD_STATES = Object.freeze({
  VALUE: 1,
  UNKNOWN: 2,
  UNSUPPORTED: 3,
  DENIED: 4,
});

const DEFAULT_EVENT_CAPACITY = 64;
const MAX_U32 = 0xffffffff;
const MAX_POLL_TIMEOUT_MS = 1000;

let loadedPath;
let native;

function loadNative(explicitPath) {
  const configuredPath = explicitPath || process.env.SC_CONTENT_NODE_ADDON;
  if (!configuredPath) {
    throw new Error(
      "Steam Content SDK Node native addon is not installed. Set SC_CONTENT_NODE_ADDON " +
        "or pass nativeAddonPath to the explicit Linux x64 preview .node file; package import " +
        "does not compile or download native code.",
    );
  }

  const resolvedPath = path.resolve(configuredPath);
  if (native && loadedPath !== resolvedPath) {
    throw new Error(`Steam Content SDK native addon is already loaded from ${loadedPath}`);
  }
  if (!native) {
    try {
      native = require(resolvedPath);
    } catch (error) {
      error.message = `Failed to load Steam Content SDK native addon at ${resolvedPath}: ${error.message}`;
      throw error;
    }
    const version = native.abiVersion();
    if (version.major !== 0) {
      native = undefined;
      throw new Error(`Unsupported sc-content-ffi ABI major ${version.major}; expected 0`);
    }
    loadedPath = resolvedPath;
  }
  return native;
}

function integer(value, name, minimum, maximum) {
  if (!Number.isInteger(value) || value < minimum || value > maximum) {
    throw new RangeError(`${name} must be an integer from ${minimum} through ${maximum}`);
  }
  return value;
}

/**
 * Normalizes an unsigned 64-bit ABI value. Every native entry point takes an id, a position, or a byte
 * count as a bigint, so a safe non-negative number is converted here and a bigint must fit the range.
 */
function u64(value, name) {
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value) || value < 0) {
      throw new RangeError(`${name} must be a non-negative safe integer or bigint`);
    }
    return BigInt(value);
  }
  if (typeof value !== "bigint" || value < 0n || value > 0xffffffffffffffffn) {
    throw new RangeError(`${name} must be an unsigned 64-bit bigint`);
  }
  return value;
}

function position(value) {
  return u64(value, "position");
}

/** Normalizes an operation, feature, or capability mask so a `CAPABILITIES` number can meet a bigint. */
function operationMask(value, name) {
  if (typeof value !== "number" && typeof value !== "bigint") {
    throw new TypeError(`${name} must be a number or bigint`);
  }
  const mask = BigInt(value);
  if (mask < 0n) throw new RangeError(`${name} must be a non-negative integer`);
  return mask;
}

/** Requires a Workshop request object, so an absent request is named before a field is read. */
function requestObject(request, label) {
  if (request === null || typeof request !== "object") {
    throw new TypeError(`${label} request must be an object`);
  }
  return request;
}

/** The `enabled` field of a mutation is a boolean, never a truthy number. */
function enabledBoolean(enabled) {
  if (typeof enabled !== "boolean") throw new TypeError("enabled must be a boolean");
  return enabled;
}

/** Maps the native mutation answer to the confirmed state a host reads, with `enabled` as a boolean. */
function interactionState(state) {
  return {
    itemId: state.itemId,
    accountId: state.accountId,
    enabled: state.enabled !== 0,
    source: state.source,
  };
}

/**
 * Normalizes one resolution answer.
 *
 * The three rows are flattened into `app*`, `depot*`, and `manifest*` readings rather than nested objects, so
 * a caller renders "the depot is unknown" without reaching into a second shape. `stage` and `source` are the
 * response-level readings; the identity fields are zero unless the resolution completed.
 */
function resolveResponse(response) {
  return {
    itemId: response.itemId,
    appId: response.appId,
    depotId: response.depotId,
    manifestId: response.manifestId,
    appState: response.appState,
    appSource: response.appSource,
    appDetail: response.appDetail,
    depotState: response.depotState,
    depotSource: response.depotSource,
    depotDetail: response.depotDetail,
    manifestState: response.manifestState,
    manifestSource: response.manifestSource,
    manifestDetail: response.manifestDetail,
    stage: response.stage,
    source: response.source,
  };
}

/**
 * Copies the settings fields the C ABI knows about out of a host options object, so
 * `nativeAddonPath` and `signal` stay on the JS side. The native marshaller is the authority on field
 * types; this function only resolves the event capacity the ABI entry point requires.
 */
function nativeSettings(settings) {
  const eventCapacity = integer(
    settings.eventCapacity ?? DEFAULT_EVENT_CAPACITY,
    "eventCapacity",
    1,
    MAX_U32,
  );
  return {
    eventCapacity,
    trustRootsPem: settings.trustRootsPem,
    sessionMode: settings.sessionMode,
    transport: settings.transport,
    protocolVersion: settings.protocolVersion,
    connectAttempts: settings.connectAttempts,
    connectTimeoutMs: settings.connectTimeoutMs,
    readTimeoutMs: settings.readTimeoutMs,
    writeTimeoutMs: settings.writeTimeoutMs,
    handshakeTimeoutMs: settings.handshakeTimeoutMs,
    cmCandidates: settings.cmCandidates,
    storageRoot: settings.storageRoot,
    cdnProxy: settings.cdnProxy,
    cmProxy: settings.cmProxy,
    cmProxyAuthorization: settings.cmProxyAuthorization,
    deviceSeed: settings.deviceSeed,
  };
}

function abortError(signal) {
  const error = new Error(signal.reason === undefined ? "The operation was aborted" : String(signal.reason));
  error.name = "AbortError";
  error.code = "ABORT_ERR";
  return error;
}

function checkSignal(signal) {
  if (signal !== undefined && !(signal instanceof AbortSignal)) {
    throw new TypeError("signal must be an AbortSignal");
  }
  if (signal?.aborted) throw abortError(signal);
}

function delay(milliseconds, signal) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(finish, milliseconds);
    function finish() {
      signal?.removeEventListener("abort", abort);
      resolve();
    }
    function abort() {
      clearTimeout(timer);
      signal.removeEventListener("abort", abort);
      reject(abortError(signal));
    }
    signal?.addEventListener("abort", abort, { once: true });
  });
}

/**
 * What the library and this engine negotiated (ADR 0024), read once by `SteamContentEngine.info()`.
 *
 * `capabilities` is the reading a host gates on: `supports(CAPABILITIES.WORKSHOP)` answers whether the
 * Workshop provider is installed, and the same call answers the session, download-control, and
 * range-stream families. `features` is what the ABI itself provides, independent of engine state.
 */
class EngineInfo {
  constructor(report) {
    this.abiMajor = report.abiMajor;
    this.abiMinor = report.abiMinor;
    this.state = report.state;
    this.features = report.features;
    this.capabilities = report.capabilities;
  }

  /** Whether the library's ABI provides a `FEATURES` bit. */
  provides(feature) {
    const mask = operationMask(feature, "feature");
    return (this.features & mask) === mask;
  }

  /** Whether this engine offers a `CAPABILITIES` family. */
  supports(capability) {
    const mask = operationMask(capability, "capability");
    return (this.capabilities & mask) === mask;
  }
}

/**
 * The Workshop negotiation frame (ADR 0029): what the installed provider advertises (`provider`), what
 * this ABI release can actually call (`abi`), and every operation ordinal the release defines
 * (`known`).
 *
 * `supports` answers the question a host actually asks - whether the operation is callable here - by
 * intersecting the two masks, so a call that neither half serves is never attempted.
 */
class WorkshopCapabilities {
  constructor(provider, abi, known) {
    this.provider = provider;
    this.abi = abi;
    this.known = known;
  }

  /** Whether the installed provider advertises the operation. */
  providerSupports(operation) {
    const mask = operationMask(operation, "operation");
    return (this.provider & mask) === mask;
  }

  /** Whether this ABI release can call the operation. */
  abiSupports(operation) {
    const mask = operationMask(operation, "operation");
    return (this.abi & mask) === mask;
  }

  /** Whether the operation is callable: the provider advertises it and this ABI release can call it. */
  supports(operation) {
    const mask = operationMask(operation, "operation");
    return (this.provider & this.abi & mask) === mask;
  }
}

class PreviewTask {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  cancel() {
    if (this.#handle !== 0n) this.#native.taskCancel(this.#handle);
  }

  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    try {
      this.#native.taskRelease(handle);
    } catch (error) {
      if (error.status !== STATUS.INVALID_HANDLE) throw error;
    }
    this.#handle = 0n;
  }
}

/**
 * A provider-backed download task (ADR 0026).
 *
 * Status and events are pulled from the handle. A task's diagnostics are redacted by construction:
 * `lastError()` carries the SDK's own summary and never a Depot Key, a CDN token, a signed URL, or a
 * path outside the engine's storage root. The destination named when the task started is a safe
 * relative directory under that root, checked before any network work begins.
 *
 * Pausing ends the run at its next durable chunk boundary with its journal in place, so `resume()`
 * starts a new run over the same request rather than continuing the old one.
 */
class DownloadTask {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  /** One status snapshot; reading it also drains the events published so far. */
  status() {
    this.#requireOpen();
    return this.#native.taskStatus(this.#handle);
  }

  /** The oldest unpolled task event, or null when the queue was empty. */
  pollEvent(timeoutMs = 0) {
    this.#requireOpen();
    integer(timeoutMs, "timeoutMs", 0, MAX_POLL_TIMEOUT_MS);
    return this.#native.taskPollEvent(this.#handle, timeoutMs);
  }

  /** The last redacted task diagnostic, or null when there is none. */
  lastError() {
    this.#requireOpen();
    return this.#native.taskLastError(this.#handle);
  }

  cancel() {
    if (this.#handle !== 0n) this.#native.taskCancel(this.#handle);
  }

  pause() {
    this.#requireOpen();
    this.#native.taskPause(this.#handle);
  }

  resume() {
    this.#requireOpen();
    this.#native.taskResume(this.#handle);
  }

  /** Idempotently releases the native task. */
  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    try {
      this.#native.taskRelease(handle);
    } catch (error) {
      if (error.status !== STATUS.INVALID_HANDLE) throw error;
    }
    this.#handle = 0n;
  }

  #requireOpen() {
    if (this.#handle !== 0n) return;
    const error = new Error("download task is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    throw error;
  }
}

class PreviewStream {
  #native;
  #handle;

  constructor(binding, data) {
    if (!Buffer.isBuffer(data)) throw new TypeError("preview stream data must be a Buffer");
    this.#native = binding;
    this.#handle = binding.streamCreate(data);
  }

  readAt(positionValue, destination, destinationOffset = 0, length = destination?.length - destinationOffset) {
    if (this.#handle === 0n) throw this.#closedError();
    if (!Buffer.isBuffer(destination)) throw new TypeError("destination must be a caller-owned Buffer");
    integer(destinationOffset, "destinationOffset", 0, destination.length);
    integer(length, "length", 0, destination.length - destinationOffset);
    return this.#native.streamRead(
      this.#handle,
      position(positionValue),
      destination,
      destinationOffset,
      length,
    );
  }

  cancel() {
    if (this.#handle !== 0n) this.#native.streamCancel(this.#handle);
  }

  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    this.#native.streamClose(handle);
    this.#native.streamRelease(handle);
    this.#handle = 0n;
  }

  #closedError() {
    const error = new Error("preview stream is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    return error;
  }
}

/**
 * A depot-backed range stream over one manifest file (ADR 0028).
 *
 * The read contract is the preview stream's - a caller-owned buffer, an absolute position, and the
 * bytes written - and it is the same native call, so this class needs no read of its own. The bytes
 * come from the SDK's authorized chunk source and read-through cache, and the file path named when
 * the stream opened must be one the decoded manifest describes. Nothing here exposes a Depot Key, a
 * CDN token, or a URL.
 */
class RangeStream {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  readAt(positionValue, destination, destinationOffset = 0, length = destination?.length - destinationOffset) {
    if (this.#handle === 0n) throw this.#closedError();
    if (!Buffer.isBuffer(destination)) throw new TypeError("destination must be a caller-owned Buffer");
    integer(destinationOffset, "destinationOffset", 0, destination.length);
    integer(length, "length", 0, destination.length - destinationOffset);
    return this.#native.streamRead(
      this.#handle,
      position(positionValue),
      destination,
      destinationOffset,
      length,
    );
  }

  seek(positionValue) {
    if (this.#handle === 0n) throw this.#closedError();
    return this.#native.streamSeek(this.#handle, position(positionValue));
  }

  cancel() {
    if (this.#handle !== 0n) this.#native.streamCancel(this.#handle);
  }

  /** Idempotently closes and releases the native stream. */
  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    this.#native.streamClose(handle);
    this.#native.streamRelease(handle);
    this.#handle = 0n;
  }

  #closedError() {
    const error = new Error("range stream is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    return error;
  }
}

/**
 * One decoded manifest's file list, held until `close()` (ADR 0030).
 *
 * Rows are read one at a time and paths are copied on request, so a host sees only what it asks for.
 * A row exists exactly when its index is inside `size()`; anything else is the SDK's own argument
 * failure rather than a row that reads as empty.
 */
class ManifestFileList {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  /** How many files the manifest describes. */
  size() {
    this.#requireOpen();
    return this.#native.manifestFilesCount(this.#handle);
  }

  /** One file row: `state`, `flags`, `size`, and `chunkCount`. */
  file(index) {
    this.#requireOpen();
    return this.#native.manifestFileRead(this.#handle, integer(index, "index", 0, MAX_U32));
  }

  /** One file's manifest path, which is also a valid `openRangeStream` file path. */
  path(index) {
    this.#requireOpen();
    return this.#native.manifestFilePathCopy(this.#handle, integer(index, "index", 0, MAX_U32));
  }

  /** Idempotently releases the native list. */
  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    this.#native.manifestFilesRelease(handle);
    this.#handle = 0n;
  }

  #requireOpen() {
    if (this.#handle !== 0n) return;
    const error = new Error("manifest file list is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    throw error;
  }
}

/**
 * A resolved Workshop item, held until `close()` (ADR 0029).
 *
 * The item is read one field at a time rather than flattened into one wide value, so a field the
 * provider cannot answer keeps its own reading instead of becoming a zero. `field(ordinal)` takes a
 * `WORKSHOP_ITEM_FIELDS` ordinal; `text(ordinal)` takes a `WORKSHOP_TEXT_FIELDS` ordinal, which is a
 * second numbering the ABI fixes alongside the item fields.
 */
class WorkshopResult {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  /** One field's presence, source, and state detail; a scalar field carries its number in `value`. */
  field(ordinal) {
    this.#requireOpen();
    integer(ordinal, "ordinal", 0, MAX_U32);
    return this.#native.workshopFieldRead(this.#handle, ordinal);
  }

  /**
   * Copies one text field, or null when the field has no bytes. An absent field and an empty present
   * one both have no bytes, so `field(ordinal)` is what distinguishes them through state and length.
   */
  text(ordinal) {
    this.#requireOpen();
    integer(ordinal, "ordinal", 0, MAX_U32);
    return this.#native.workshopTextCopy(this.#handle, ordinal);
  }

  /**
   * The number of ordered children a resolved collection states (ADR 0033).
   *
   * The children are part of the same details response, ordered by the response's own `sortorder`
   * ascending, so no second handle is opened to read them. An item that is not a collection reports zero.
   */
  childCount() {
    this.#requireOpen();
    return this.#native.workshopResultChildCount(this.#handle);
  }

  /** One child identity, in the order `childCount()` bounds; an index outside it is a caller error. */
  child(index) {
    this.#requireOpen();
    integer(index, "index", 0, MAX_U32);
    return this.#native.workshopResultChildRead(this.#handle, index);
  }

  /**
   * Copies one tag of this item, or null when the copy produced no bytes (ADR 0033).
   *
   * `tagIndex` indexes the list `WORKSHOP_ITEM_FIELDS.TAG_COUNT` reports; the tags are copied one at a
   * time and are never joined into one delimiter string, so a caller that needs one joins them itself.
   */
  tagText(tagIndex) {
    this.#requireOpen();
    integer(tagIndex, "tagIndex", 0, MAX_U32);
    return this.#native.workshopResultTagTextCopy(this.#handle, tagIndex);
  }

  /** Idempotently releases the native result. */
  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    try {
      this.#native.workshopResultRelease(handle);
    } catch (error) {
      if (error.status !== STATUS.INVALID_HANDLE) throw error;
    }
    this.#handle = 0n;
  }

  #requireOpen() {
    if (this.#handle !== 0n) return;
    const error = new Error("workshop result is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    throw error;
  }
}

/**
 * A resolved page of Workshop items, held until `close()` (ADR 0029).
 *
 * A page holds either summaries or comments, and the two item types have different field vocabularies,
 * so `field(index, ordinal)` and `text(index, ordinal)` answer the space that belongs to the page's own
 * kind: a summary page reads `WORKSHOP_ITEM_FIELDS` through `field` and `WORKSHOP_TEXT_FIELDS` through
 * `text`, while a comment page reads `WORKSHOP_COMMENT_FIELDS` through both, where `BODY` is the only
 * ordinal that carries bytes. `size()` and `state()` report the response-level readings both kinds
 * share.
 */
class WorkshopPage {
  #native;
  #handle;
  #comments;

  constructor(binding, handle, comments) {
    this.#native = binding;
    this.#handle = handle;
    this.#comments = comments;
  }

  /** The page's item count, which bounds the index of every read. */
  size() {
    this.#requireOpen();
    return this.#native.workshopPageSize(this.#handle);
  }

  /** The page's own readings: the item count, the next cursor, the result total, and the source. */
  state() {
    this.#requireOpen();
    const count = this.#native.workshopPageSize(this.#handle);
    const state = this.#native.workshopPageState(this.#handle);
    return { count, nextOffset: state.nextOffset, total: state.total, source: state.source };
  }

  /** One field of the item at `index`, in the page kind's own field space. */
  field(index, ordinal) {
    this.#requireOpen();
    integer(index, "index", 0, MAX_U32);
    integer(ordinal, "ordinal", 0, MAX_U32);
    return this.#comments
      ? this.#native.workshopPageCommentField(this.#handle, index, ordinal)
      : this.#native.workshopPageField(this.#handle, index, ordinal);
  }

  /** Copies one text field of the item at `index`, or null when the copy produced no bytes. */
  text(index, ordinal) {
    this.#requireOpen();
    integer(index, "index", 0, MAX_U32);
    integer(ordinal, "ordinal", 0, MAX_U32);
    return this.#comments
      ? this.#native.workshopPageCommentText(this.#handle, index, ordinal)
      : this.#native.workshopPageText(this.#handle, index, ordinal);
  }

  /**
   * Copies one tag of the item at `index`, or null when the copy produced no bytes (ADR 0033).
   *
   * This is the page half of `WorkshopResult.tagText`: the tags are never joined into one string, an item
   * index outside the page is refused, and an index outside the item's stated tag list is refused too. A
   * comment page has no tags, so it is refused rather than answered from the wrong numbering.
   */
  tagText(index, tagIndex) {
    this.#requireOpen();
    if (this.#comments) {
      const error = new Error("a comment page has no tags");
      error.status = STATUS.INVALID_ARGUMENT;
      error.code = "INVALID_ARGUMENT";
      throw error;
    }
    integer(index, "index", 0, MAX_U32);
    integer(tagIndex, "tagIndex", 0, MAX_U32);
    return this.#native.workshopPageTagTextCopy(this.#handle, index, tagIndex);
  }

  /** Idempotently releases the native page. */
  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    try {
      this.#native.workshopPageRelease(handle);
    } catch (error) {
      if (error.status !== STATUS.INVALID_HANDLE) throw error;
    }
    this.#handle = 0n;
  }

  #requireOpen() {
    if (this.#handle !== 0n) return;
    const error = new Error("workshop page is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    throw error;
  }
}

/**
 * A resolved set of player profiles, held until `close()` (ADR 0032).
 *
 * The set is resolved once and read one field at a time, so a field the service did not state keeps its
 * own reading instead of becoming an empty string. `field(index, ordinal)` takes a
 * `PLAYER_PROFILE_FIELDS` ordinal; the account identity is scalar and carries its number in `value`,
 * while the persona and avatar hash are copied through `text(index, ordinal)`. The avatar crosses as
 * its hash, never a URL.
 */
class PlayerProfiles {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  /** How many profiles the resolved set holds, which bounds the profile index of every read. */
  count() {
    this.#requireOpen();
    return this.#native.playerProfilesCount(this.#handle);
  }

  /** One field of one profile: its presence, source, and state detail; a scalar field carries `value`. */
  field(index, ordinal) {
    this.#requireOpen();
    integer(index, "index", 0, MAX_U32);
    integer(ordinal, "ordinal", 0, MAX_U32);
    return this.#native.playerProfileField(this.#handle, index, ordinal);
  }

  /**
   * Copies one text field of one profile, or null when the field has no bytes.
   *
   * An absent field and an empty present one both have no bytes, so `field(index, ordinal)` is what
   * distinguishes them through state and length. The account-identity ordinal is scalar and has no bytes.
   */
  text(index, ordinal) {
    this.#requireOpen();
    integer(index, "index", 0, MAX_U32);
    integer(ordinal, "ordinal", 0, MAX_U32);
    return this.#native.playerProfileTextCopy(this.#handle, index, ordinal);
  }

  /** Idempotently releases the native profile set. */
  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    try {
      this.#native.playerProfilesRelease(handle);
    } catch (error) {
      if (error.status !== STATUS.INVALID_HANDLE) throw error;
    }
    this.#handle = 0n;
  }

  #requireOpen() {
    if (this.#handle !== 0n) return;
    const error = new Error("player profiles are closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    throw error;
  }
}

/**
 * A session handle owned by an engine (ADR 0025).
 *
 * Commands are asynchronous: they return immediately, and their outcome arrives as a
 * `COMMAND_FAILED` session event plus `lastError()`. Credentials are passed straight to the native
 * call; this class never retains, logs, or stores them.
 *
 * Releasing the owning engine invalidates its session handles (ADR 0024), so a call after that
 * reports `INVALID_HANDLE` rather than touching freed memory.
 */
class Session {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  capabilities() {
    this.#requireOpen();
    return this.#native.sessionCapabilities(this.#handle);
  }

  state() {
    this.#requireOpen();
    return this.#native.sessionState(this.#handle);
  }

  /**
   * The signed-in account's SteamID64 as a BigInt, or 0n when nobody is signed in.
   *
   * The value is an identifier, not a credential: it names the account the session is authorized as, which
   * is what an account-scoped Workshop call takes. Nothing else about the account crosses this call, and no
   * token is read or returned. A Steam id is never zero, so 0n means "nobody".
   */
  accountId() {
    this.#requireOpen();
    return this.#native.sessionAccountId(this.#handle);
  }

  pollEvent(timeoutMs = 0) {
    this.#requireOpen();
    integer(timeoutMs, "timeoutMs", 0, MAX_POLL_TIMEOUT_MS);
    return this.#native.sessionPollEvent(this.#handle, timeoutMs);
  }

  challenge() {
    this.#requireOpen();
    return this.#native.sessionChallenge(this.#handle);
  }

  /**
   * Reads the pending challenge identifier or QR URI. A QR URI is a secret: render it, never log it.
   */
  challengeText(field) {
    this.#requireOpen();
    integer(field, "field", 0, MAX_U32);
    return this.#native.sessionChallengeText(this.#handle, field);
  }

  beginAnonymousLogon() {
    this.#requireOpen();
    this.#native.sessionBeginAnonymousLogon(this.#handle);
  }

  /**
   * The password is passed straight to the native call. This binding never retains, logs, or stores
   * it.
   */
  beginAccountLogon(accountName, password) {
    this.#requireOpen();
    this.#native.sessionBeginAccountLogon(this.#handle, accountName, password);
  }

  /**
   * The token is opaque host-retained restore material. It is passed straight to the native call and
   * never retained, logged, or stored by this binding.
   */
  restore(accountName, token) {
    this.#requireOpen();
    this.#native.sessionRestore(this.#handle, accountName, token);
  }

  respondToChallenge(id, answer) {
    this.#requireOpen();
    this.#native.sessionRespondToChallenge(this.#handle, id, answer);
  }

  logout() {
    this.#requireOpen();
    this.#native.sessionLogout(this.#handle);
  }

  lastError() {
    this.#requireOpen();
    return this.#native.sessionLastError(this.#handle);
  }

  /** Idempotently releases the native session. */
  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    try {
      this.#native.sessionRelease(handle);
    } catch (error) {
      if (error.status !== STATUS.INVALID_HANDLE) throw error;
    }
    this.#handle = 0n;
  }

  #requireOpen() {
    if (this.#handle !== 0n) return;
    const error = new Error("session is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    throw error;
  }
}

class SteamContentEngine {
  #native;
  #handle;

  constructor(binding, handle) {
    this.#native = binding;
    this.#handle = handle;
  }

  static async create(options = {}) {
    if (options === null || typeof options !== "object") throw new TypeError("options must be an object");
    checkSignal(options.signal);
    const eventCapacity = integer(options.eventCapacity ?? 0, "eventCapacity", 0, 0xffffffff);
    const binding = loadNative(options.nativeAddonPath);
    const handle = binding.engineCreate(eventCapacity);
    if (options.signal?.aborted) {
      binding.engineRelease(handle);
      throw abortError(options.signal);
    }
    return new SteamContentEngine(binding, handle);
  }

  /**
   * Creates an engine from host-owned settings (ADR 0025).
   *
   * A non-zero `sessionMode` performs bounded network work, a CM directory fetch and channel
   * construction, before the returned promise resolves. A missing `eventCapacity` takes the published
   * default of 64; the native entry point still refuses a missing or non-positive capacity.
   */
  static async createWithSettings(settings = {}) {
    if (settings === null || typeof settings !== "object") {
      throw new TypeError("settings must be an object");
    }
    checkSignal(settings.signal);
    const fields = nativeSettings(settings);
    const binding = loadNative(settings.nativeAddonPath);
    const handle = binding.engineCreateWithSettings(fields);
    if (settings.signal?.aborted) {
      binding.engineRelease(handle);
      throw abortError(settings.signal);
    }
    return new SteamContentEngine(binding, handle);
  }

  get state() {
    if (this.#handle === 0n) return "closed";
    return ENGINE_STATES[this.#native.engineState(this.#handle)];
  }

  start() {
    this.#requireOpen();
    this.#native.engineStart(this.#handle);
  }

  /**
   * Opens a session handle owned by this engine and invalidated when it closes (ADR 0024).
   *
   * Throws `UNSUPPORTED` when the engine has no session provider, which is the C ABI's answer for an
   * engine created without a session mode.
   */
  openSession() {
    this.#requireOpen();
    return new Session(this.#native, this.#native.sessionCreate(this.#handle));
  }

  createTask() {
    this.#requireOpen();
    return new PreviewTask(this.#native, this.#native.taskCreate(this.#handle));
  }

  createPreviewStream(data) {
    this.#requireOpen();
    return new PreviewStream(this.#native, data);
  }

  /**
   * Starts a provider-backed download and returns its task handle (ADR 0026).
   *
   * `destination` is an optional relative directory under the engine's storage root where the published
   * files land, for a host whose consumers already read a fixed layout; when it is null the SDK names
   * the directory. A value that is not a safe relative path is rejected before any network work starts,
   * which is why it is a host input this binding passes through rather than interprets.
   *
   * A task's diagnostics are redacted by construction: `lastError()` carries the SDK's own summary and
   * never a Depot Key, a CDN token, a signed URL, or a path outside the storage root. Throws
   * `UNSUPPORTED` when the engine has no data plane, which is the C ABI's answer for an engine created
   * without a storage root and session.
   */
  startDownload(appId, depotId, manifestId = 0, destination = null) {
    this.#requireOpen();
    return new DownloadTask(
      this.#native,
      this.#native.downloadStart(
        this.#handle,
        u64(appId, "appId"),
        u64(depotId, "depotId"),
        u64(manifestId, "manifestId"),
        destination,
      ),
    );
  }

  /**
   * Opens a depot-backed range stream over one manifest file (ADR 0028).
   *
   * `filePath` must name a file the decoded manifest describes; the SDK resolves and authorizes the
   * content through the open session, so a zero `cacheCapacityBytes` or `retryLimit` takes the
   * library's own default. Throws `UNSUPPORTED` when the engine cannot authorize content, which is the
   * C ABI's answer for an engine without a session-backed data plane.
   */
  openRangeStream(appId, depotId, filePath, manifestId = 0, cacheCapacityBytes = 0, retryLimit = 0) {
    this.#requireOpen();
    return new RangeStream(
      this.#native,
      this.#native.streamOpen(this.#handle, {
        appId: u64(appId, "appId"),
        depotId: u64(depotId, "depotId"),
        manifestId: u64(manifestId, "manifestId"),
        filePath,
        cacheCapacityBytes: u64(cacheCapacityBytes, "cacheCapacityBytes"),
        retryLimit: integer(retryLimit, "retryLimit", 0, MAX_U32),
      }),
    );
  }

  /**
   * Resolves one content identity and lists the decoded manifest's files (ADR 0030).
   *
   * A host that must name one file inside a depot cannot read the manifest itself: it is decoded with
   * the Depot Key inside the SDK and its names may be encrypted on the wire. The paths this list
   * reports are the paths the manifest states, so one can be passed straight to `openRangeStream`.
   * Throws `UNSUPPORTED` when the engine has no session-backed data plane, the same gate the range
   * family has, rather than answering with an empty list.
   */
  openManifestFiles(appId, depotId, manifestId = 0) {
    this.#requireOpen();
    return new ManifestFileList(
      this.#native,
      this.#native.manifestFilesOpen(this.#handle, {
        appId: u64(appId, "appId"),
        depotId: u64(depotId, "depotId"),
        manifestId: u64(manifestId, "manifestId"),
      }),
    );
  }

  /**
   * Reports what the library and this engine negotiated (ADR 0024).
   *
   * `capabilities` is the mask to gate on: a host checks `CAPABILITIES.WORKSHOP` before its first
   * Workshop call and the other family bits the same way, rather than discovering an absent provider
   * from a failure. The reading comes from the C ABI each call, so it reflects the engine's providers.
   */
  info() {
    this.#requireOpen();
    return new EngineInfo(this.#native.engineInfo(this.#handle));
  }

  /**
   * Reports the Workshop negotiation frame (ADR 0029), or throws `UNSUPPORTED` when this engine has no
   * Workshop provider - the same rule the session and download families follow.
   */
  workshopCapabilities() {
    this.#requireOpen();
    const report = this.#native.workshopCapabilities(this.#handle);
    return new WorkshopCapabilities(report.provider, report.abi, report.known);
  }

  /**
   * Sets or clears one item's subscription, answering with the state the provider confirmed.
   *
   * `accountId` is the acting account - an identifier the host already knows, never a credential. This
   * binding only forwards it; it never retains, logs, or stores it.
   */
  setSubscribed(itemId, accountId, enabled) {
    this.#requireOpen();
    return interactionState(
      this.#native.workshopSetSubscribed(
        this.#handle,
        u64(itemId, "itemId"),
        u64(accountId, "accountId"),
        enabledBoolean(enabled),
      ),
    );
  }

  /** Sets or clears one item's favourite; the same contract as `setSubscribed`. */
  setFavorited(itemId, accountId, enabled) {
    this.#requireOpen();
    return interactionState(
      this.#native.workshopSetFavorited(
        this.#handle,
        u64(itemId, "itemId"),
        u64(accountId, "accountId"),
        enabledBoolean(enabled),
      ),
    );
  }

  /**
   * Writes one comment to an item's public thread (ADR 0033).
   *
   * This is the family's first write that changes account-visible state on an item the caller may not own.
   * `ownerId` is the account that owns the thread - an identifier the host already knows, never a
   * credential. `text` is encoded as UTF-8 for the call only: this binding never retains, logs, or returns
   * it, and the native layer refuses an empty, non-UTF-8, or oversized body. The operation is gated on
   * `WORKSHOP_OPERATIONS.POST_COMMENT`.
   */
  postComment(itemId, ownerId, text) {
    this.#requireOpen();
    if (typeof text !== "string") {
      throw new TypeError("text must be a string");
    }
    return this.#native.workshopPostComment(
      this.#handle,
      u64(itemId, "itemId"),
      u64(ownerId, "ownerId"),
      text,
    );
  }

  /**
   * Resolves one Workshop item (ADR 0029) into a `WorkshopResult` its fields are read through.
   *
   * The item is resolved when the result is opened and held until the result is closed. The provider
   * must be installed, so an engine without one throws `UNSUPPORTED`.
   */
  openWorkshopItem(request) {
    this.#requireOpen();
    const details = requestObject(request, "workshop details");
    return new WorkshopResult(
      this.#native,
      this.#native.workshopDetails(this.#handle, u64(details.itemId, "itemId")),
    );
  }

  /**
   * Resolves one Workshop item to the content identity `startDownload` accepts (ADR 0026).
   *
   * The item's details name the consumer App and the session's product-info read names the depot and its
   * manifest, so the call needs both a Workshop provider and a session. A chain that could not establish a
   * value reports `stage` and that row's state instead of a zero identity, and throws the C ABI's typed
   * status; the identity itself is not material, so no Depot Key, CDN token, or URL crosses this call.
   */
  resolveWorkshop(itemId) {
    this.#requireOpen();
    return resolveResponse(this.#native.workshopResolve(this.#handle, u64(itemId, "itemId")));
  }

  /**
   * Resolves one page of browse or search results (ADR 0029), read through `WorkshopPage`.
   *
   * `sort` defaults to `WORKSHOP_SORTS.RELEVANCE`, `trendWindow` to `WORKSHOP_TREND_WINDOWS.DEFAULT`,
   * and `appId` and `pageOffset` to zero. `pageSize` is required by the C ABI. A trend window this
   * release cannot express is refused rather than answered as a different query.
   */
  workshopSearch(request) {
    this.#requireOpen();
    const fields = requestObject(request, "workshop search");
    return new WorkshopPage(
      this.#native,
      this.#native.workshopSearch(this.#handle, {
        appId: integer(fields.appId ?? 0, "appId", 0, MAX_U32),
        sort: integer(fields.sort ?? WORKSHOP_SORTS.RELEVANCE, "sort", 0, MAX_U32),
        trendWindow: integer(
          fields.trendWindow ?? WORKSHOP_TREND_WINDOWS.DEFAULT,
          "trendWindow",
          0,
          MAX_U32,
        ),
        pageSize: integer(fields.pageSize ?? 0, "pageSize", 0, MAX_U32),
        pageOffset: integer(fields.pageOffset ?? 0, "pageOffset", 0, MAX_U32),
        contentTypes: fields.contentTypes,
        queryText: fields.queryText,
        tags: fields.tags,
      }),
      false,
    );
  }

  /**
   * Resolves one page of one author's published items (ADR 0029), read through the same `WorkshopPage`
   * a search returns. `authorId` is the account whose profile screen is open; the request carries no
   * ordering, so the SDK asks the core for its own default.
   */
  workshopAuthorItems(request) {
    this.#requireOpen();
    const fields = requestObject(request, "workshop author");
    return new WorkshopPage(
      this.#native,
      this.#native.workshopAuthorItems(this.#handle, {
        authorId: u64(fields.authorId, "authorId"),
        pageSize: integer(fields.pageSize ?? 0, "pageSize", 0, MAX_U32),
        pageOffset: integer(fields.pageOffset ?? 0, "pageOffset", 0, MAX_U32),
        contentTypes: fields.contentTypes,
      }),
      false,
    );
  }

  /**
   * Resolves one page of the signed-in account's own items (ADR 0029), read through the same
   * `WorkshopPage` a search returns.
   *
   * `accountId` is both the account the list belongs to and the account the read is authorized as - an
   * identifier the host already knows, never a credential. `list` is a `WORKSHOP_PERSONAL_LISTS`
   * ordinal.
   */
  workshopPersonalItems(request) {
    this.#requireOpen();
    const fields = requestObject(request, "workshop personal");
    return new WorkshopPage(
      this.#native,
      this.#native.workshopPersonalItems(this.#handle, {
        accountId: u64(fields.accountId, "accountId"),
        list: integer(fields.list ?? 0, "list", 0, MAX_U32),
        sort: integer(fields.sort ?? 0, "sort", 0, 4),
        appId: integer(fields.appId ?? 0, "appId", 0, MAX_U32),
        pageSize: integer(fields.pageSize ?? 0, "pageSize", 0, MAX_U32),
        pageOffset: integer(fields.pageOffset ?? 0, "pageOffset", 0, MAX_U32),
      }),
      false,
    );
  }

  /**
   * Resolves one page of an item's comments (ADR 0029), read through the same `WorkshopPage` a search
   * returns but answering the `WORKSHOP_COMMENT_FIELDS` space rather than the summary one.
   *
   * `sort` defaults to `WORKSHOP_COMMENT_SORTS.NEWEST_FIRST`. Comments take no authorization of their
   * own, so the request carries no account.
   */
  workshopComments(request) {
    this.#requireOpen();
    const fields = requestObject(request, "workshop comments");
    return new WorkshopPage(
      this.#native,
      this.#native.workshopComments(this.#handle, {
        itemId: u64(fields.itemId, "itemId"),
        sort: integer(fields.sort ?? WORKSHOP_COMMENT_SORTS.NEWEST_FIRST, "sort", 0, MAX_U32),
        pageSize: integer(fields.pageSize ?? 0, "pageSize", 0, MAX_U32),
        pageOffset: integer(fields.pageOffset ?? 0, "pageOffset", 0, MAX_U32),
      }),
      true,
    );
  }

  /**
   * Resolves a bounded set of account profiles (ADR 0032), read through `PlayerProfiles`.
   *
   * `accountIds` are identities the host already knows, never credentials, and this binding only
   * forwards them. The set is resolved when the handle is opened and held until it is closed. Throws
   * `UNSUPPORTED` when the engine has no player plane, the same gate the Workshop family has, rather
   * than answering with an empty profile set a host could mistake for "no persona".
   */
  openPlayerProfiles(accountIds) {
    this.#requireOpen();
    if (!Array.isArray(accountIds)) {
      throw new TypeError("accountIds must be an array of account ids");
    }
    return new PlayerProfiles(
      this.#native,
      this.#native.playerProfilesOpen(
        this.#handle,
        accountIds.map((accountId) => u64(accountId, "accountId")),
      ),
    );
  }

  /**
   * Reads one App's playtime for the signed-in account (ADR 0032).
   *
   * The caller never names the account: it is the session's own. `present` is separate from the
   * counters, so `false` is "this account has no record for this App" while a `true` reading can still
   * state zero minutes for every counter. Throws `UNSUPPORTED` when the engine has no player plane.
   */
  playerPlaytime(appId) {
    this.#requireOpen();
    const row = this.#native.playerPlaytimeRead(this.#handle, u64(appId, "appId"));
    return {
      appId: row.appId,
      present: row.present !== 0,
      playtimeForeverMinutes: row.playtimeForeverMinutes,
      playtime2WeeksMinutes: row.playtime2WeeksMinutes,
      lastPlayedUnixSeconds: row.lastPlayedUnixSeconds,
    };
  }

  poll(timeoutMs = 0) {
    this.#requireOpen();
    integer(timeoutMs, "timeoutMs", 0, MAX_POLL_TIMEOUT_MS);
    return this.#native.eventPoll(this.#handle, timeoutMs);
  }

  async *events(options = {}) {
    const pollIntervalMs = integer(options.pollIntervalMs ?? 10, "pollIntervalMs", 1, 1000);
    checkSignal(options.signal);
    while (this.#handle !== 0n) {
      checkSignal(options.signal);
      const event = this.poll(0);
      if (event !== null) yield event;
      else await delay(pollIntervalMs, options.signal);
    }
  }

  close() {
    if (this.#handle === 0n) return;
    const handle = this.#handle;
    this.#native.engineClose(handle);
    this.#native.engineRelease(handle);
    this.#handle = 0n;
  }

  #requireOpen() {
    if (this.#handle !== 0n) return;
    const error = new Error("engine is closed");
    error.status = STATUS.CLOSED;
    error.code = "CLOSED";
    throw error;
  }
}

module.exports = {
  CAPABILITIES,
  DownloadTask,
  EngineInfo,
  MANIFEST_FILE_STATES,
  ManifestFileList,
  FEATURES,
  PLAYER_FIELD_STATES,
  PLAYER_PROFILE_FIELDS,
  PlayerProfiles,
  PreviewStream,
  PreviewTask,
  RangeStream,
  SESSION_MODE,
  SESSION_STATES,
  SESSION_TRANSPORT,
  STATUS,
  Session,
  SteamContentEngine,
  TASK_EVENT_KINDS,
  TASK_FAILURES,
  TASK_STATES,
  WORKSHOP_AUTHORIZATIONS,
  WORKSHOP_COMMENT_FIELDS,
  WORKSHOP_COMMENT_SORTS,
  WORKSHOP_CONTENT_TYPES,
  WORKSHOP_FIELD_STATES,
  WORKSHOP_IDENTITY_FIELDS,
  WORKSHOP_ITEM_FIELDS,
  WORKSHOP_OPERATIONS,
  WORKSHOP_PERSONAL_LISTS,
  WORKSHOP_PERSONAL_SORTS,
  WORKSHOP_RESOLVE_STAGES,
  WORKSHOP_SORTS,
  WORKSHOP_SOURCES,
  WORKSHOP_TEXT_FIELDS,
  WORKSHOP_TREND_WINDOWS,
  WORKSHOP_VISIBILITIES,
  WorkshopCapabilities,
  WorkshopPage,
  WorkshopResult,
};
