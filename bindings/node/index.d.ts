/// <reference types="node" />

export interface ScEvent {
  readonly kind: number;
  readonly id: bigint;
  readonly value: bigint;
}

/**
 * An unsigned 64-bit ABI value: a non-negative safe integer or a bigint. Every id, position, and byte
 * count on the C ABI is 64-bit, so the binding accepts either and converts before the native call.
 */
export type U64 = number | bigint;

export interface EngineOptions {
  readonly eventCapacity?: number;
  /** Explicit path to the locally built Linux x64 `.node` addon. */
  readonly nativeAddonPath?: string;
  /** Cancels creation if already aborted. */
  readonly signal?: AbortSignal;
}

/**
 * Host-owned engine settings, mirroring `sc_engine_settings` (ADR 0025, ADR 0027).
 *
 * A non-zero `sessionMode` makes creation perform bounded network work — a CM directory fetch and
 * channel construction — so it must run off any event-loop-critical path. The library requires
 * `trustRootsPem` in that case; there is no permissive or plaintext fallback.
 *
 * `nativeAddonPath` and `signal` are JS-only fields and never cross into native code.
 */
export interface EngineSettings {
  /** Positive event queue capacity. Defaults to the published 64 when omitted. */
  readonly eventCapacity?: number;
  /** PEM trust bundle as a Buffer or Uint8Array. Required when `sessionMode` is not NONE. */
  readonly trustRootsPem?: Buffer | Uint8Array;
  /** `SESSION_MODE` value. */
  readonly sessionMode?: number;
  /** `SESSION_TRANSPORT` value. */
  readonly transport?: number;
  readonly protocolVersion?: number;
  readonly connectAttempts?: number;
  readonly connectTimeoutMs?: number;
  readonly readTimeoutMs?: number;
  readonly writeTimeoutMs?: number;
  readonly handshakeTimeoutMs?: number;
  /**
   * Newline-separated `host:port` CM endpoints. A non-empty list skips discovery entirely, which is
   * how a host supplies its own route.
   */
  readonly cmCandidates?: string;
  /** Storage root for the SDK-owned data plane; a non-empty root needs an account session. */
  readonly storageRoot?: string;
  /** Optional CDN proxy; legacy `host:port` means HTTP, or use `http://`, `https://`, `socks://`, or `socks5://`. */
  readonly cdnProxy?: string;
  /** Optional CM proxy using the same forms; `socks` is credentialless SOCKS5 and HTTPS verifies the proxy host. */
  readonly cmProxy?: string;
  /**
   * Optional `Proxy-Authorization` value for `cmProxy`, taken from the host's own secure store.
   *
   * It is written to exactly one header. This binding never logs it, echoes it in a status or
   * diagnostic, or retains it after the native call returns; a value without `cmProxy` is rejected as
   * an argument error.
   */
  readonly cmProxyAuthorization?: string;
  /**
   * Host-owned device seed for the `machine_id` Steam's logons carry (ADR 0010). Persist one stable seed per
   * install; it is not a credential, and an absent seed leaves the engine without a device identity.
   */
  readonly deviceSeed?: Buffer;
  /** Explicit path to the locally built Linux x64 `.node` addon. */
  readonly nativeAddonPath?: string;
  /** Cancels creation if already aborted. */
  readonly signal?: AbortSignal;
}

export interface EventIteratorOptions {
  /** Delay between non-blocking native polls. Defaults to 10 ms. */
  readonly pollIntervalMs?: number;
  /** Aborts a pending iterator `next()` with an `AbortError`. */
  readonly signal?: AbortSignal;
}

export type EngineState = "created" | "running" | "closing" | "closed";

/** Per-session operation masks, mirroring `sc_session_capabilities`. */
export interface SessionCapabilities {
  readonly available: bigint;
  readonly known: bigint;
}

/** One session event, mirroring `sc_session_event`. */
export interface SessionEvent {
  readonly kind: number;
  readonly value: bigint;
}

/** The pending authentication challenge, mirroring `sc_session_challenge`. */
export interface SessionChallenge {
  readonly kind: number;
  /** Byte length of the challenge identifier, read with `challengeText(0)`. */
  readonly idLength: bigint;
  /** Byte length of the QR URI, read with `challengeText(1)`; zero when the challenge has none. */
  readonly uriLength: bigint;
}

/** One task event, mirroring `sc_event` on a download task. */
export interface TaskEvent {
  readonly kind: number;
  /** The task handle the event belongs to. */
  readonly id: bigint;
  readonly value: bigint;
}

/** One task status snapshot, mirroring `sc_task_status`. */
export interface TaskStatus {
  /** State ordinal, indexed by `TASK_STATES`. */
  readonly state: number;
  readonly networkBytes: bigint;
  readonly decodedBytes: bigint;
  readonly writtenBytes: bigint;
  readonly committedBytes: bigint;
  readonly cacheBytes: bigint;
  readonly duplicateBytes: bigint;
  readonly totalDecodedBytes: bigint;
  /** A `TASK_FAILURES` ordinal; `NONE` until the task fails. */
  readonly errorOrdinal: bigint;
}

/**
 * One Workshop field's presence, reporting source, and the state's detail (ADR 0029).
 *
 * `state` is a `WORKSHOP_FIELD_STATES` ordinal and `source` a `WORKSHOP_SOURCES` ordinal, so a
 * provider that answered "unknown" stays distinct from one that cannot answer the field and from one
 * that needs an authorization the caller lacks. `detail` carries a `WORKSHOP_OPERATIONS` ordinal when
 * the state is `UNSUPPORTED` and a `WORKSHOP_AUTHORIZATIONS` ordinal when it is `DENIED`, and is zero
 * otherwise. A scalar field reports its number in `value`; a text field reports its byte length in
 * `length` and is read with `WorkshopResult.text` or `WorkshopPage.text`.
 */
/** One file of a decoded manifest, as `ManifestFileList.file(index)` reports it. */
export interface ManifestFile {
  /** The one reading this release publishes, `MANIFEST_FILE_STATES.PRESENT`. */
  readonly state: number;
  /** The manifest's own file flags, the directory bit included. */
  readonly flags: number;
  /** The decoded file's size in bytes. */
  readonly size: bigint;
  /** How many chunks the file is made of. */
  readonly chunkCount: number;
}

/** The one reading this release publishes for a manifest file row. */
export declare const MANIFEST_FILE_STATES: Readonly<{ PRESENT: number }>;

export interface WorkshopFieldValue {
  readonly state: number;
  readonly source: number;
  readonly detail: number;
  readonly value: bigint;
  readonly length: bigint;
}

/**
 * One player profile field's presence, reporting source, and the state's detail (ADR 0032).
 *
 * `state` is a `PLAYER_FIELD_STATES` ordinal and `source` a `WORKSHOP_SOURCES` ordinal, the same spaces
 * the Workshop family publishes, so a host translates nothing between the two families. `detail` keeps
 * the same `UNSUPPORTED`/`DENIED` meaning. The account identity is scalar and reports its number in
 * `value`; a text field reports its byte length in `length` and is read with `PlayerProfiles.text`.
 */
export interface PlayerFieldValue {
  readonly state: number;
  readonly source: number;
  readonly detail: number;
  readonly value: bigint;
  readonly length: bigint;
}

/**
 * One App's playtime for the signed-in account (ADR 0032).
 *
 * `present` is separate from the counters, so `false` is "this account has no record for this App" while
 * a present row can still state zero minutes for every counter. `appId` is always the App the caller
 * asked about, and `lastPlayedUnixSeconds` is Unix seconds.
 */
export interface PlayerPlaytime {
  readonly appId: number;
  readonly present: boolean;
  readonly playtimeForeverMinutes: number;
  readonly playtime2WeeksMinutes: number;
  readonly lastPlayedUnixSeconds: number;
}

/**
 * What a resolved Workshop page reports about itself, apart from its items.
 *
 * `count` bounds the item index of every `WorkshopPage` read. `nextOffset` is the cursor a caller
 * passes as the next request's offset and is zero when the provider reported no further page; `total`
 * is zero when no total was reported. Both are clamped by the native layer rather than wrapped.
 * `source` is the `WORKSHOP_SOURCES` ordinal that answered.
 */
export interface WorkshopPageState {
  readonly count: number;
  readonly nextOffset: number;
  readonly total: number;
  readonly source: number;
}

/**
 * The state a Workshop mutation confirmed, so a host never guesses what a write did.
 *
 * `accountId` is the acting account from the request: an identifier, never a credential.
 */
export interface WorkshopInteractionState {
  readonly itemId: bigint;
  readonly accountId: bigint;
  readonly enabled: boolean;
  /** The `WORKSHOP_SOURCES` ordinal that confirmed the state. */
  readonly source: number;
}

/**
 * One Workshop item resolved to the identity `startDownload` accepts (ADR 0026).
 *
 * `appId`, `depotId`, and `manifestId` are the consumer App the item's details named, the Workshop depot
 * the App's product info declared, and that depot's default-branch manifest. Each also has a row reading -
 * `app*`, `depot*`, `manifest*` - so a value the chain could not establish is `WORKSHOP_FIELD_STATES.UNKNOWN`
 * (with the resolve stage that blocked it in `detail`), `DENIED` with the `WORKSHOP_AUTHORIZATIONS`
 * requirement it lacked, or `UNSUPPORTED`; a row is `VALUE` only when the call built it. A call that throws
 * leaves all three identity fields zero, and `stage` names where the chain stopped. The reading is not
 * material, so no Depot Key, CDN token, or URL is present.
 */
export interface WorkshopResolveResponse {
  readonly itemId: bigint;
  readonly appId: bigint;
  readonly depotId: bigint;
  readonly manifestId: bigint;
  readonly appState: number;
  readonly appSource: number;
  readonly appDetail: number;
  readonly depotState: number;
  readonly depotSource: number;
  readonly depotDetail: number;
  readonly manifestState: number;
  readonly manifestSource: number;
  readonly manifestDetail: number;
  /** A `WORKSHOP_RESOLVE_STAGES` ordinal. */
  readonly stage: number;
  /** The `WORKSHOP_SOURCES` ordinal that answered the item's details, or zero on a failed call. */
  readonly source: number;
}

/** A request for one item's resolved details, the shape behind `openWorkshopItem`. */
export interface WorkshopDetailsRequest {
  readonly itemId: U64;
}

/**
 * A browse or search request, carrying only what the host knows.
 *
 * `appId` scopes the search to one App and zero means every App. `trendWindow` is published vocabulary,
 * but this release can only express `WORKSHOP_TREND_WINDOWS.DEFAULT`; any other value is refused with
 * `UNSUPPORTED` rather than answered as a different query. `contentTypes` carries
 * `WORKSHOP_CONTENT_TYPES` ordinals and `tags` free-form strings; an omitted or empty list is no
 * filter. `pageSize` is required and non-zero.
 */
export interface WorkshopSearchRequest {
  readonly pageSize: number;
  /** A `WORKSHOP_SORTS` ordinal. Defaults to `RELEVANCE`. */
  readonly sort?: number;
  /** A `WORKSHOP_TREND_WINDOWS` ordinal. Defaults to `DEFAULT`. */
  readonly trendWindow?: number;
  readonly pageOffset?: number;
  /** Application id, 0 through 2^32-1; zero means every App. */
  readonly appId?: number;
  readonly queryText?: string | null;
  readonly contentTypes?: readonly number[];
  readonly tags?: readonly string[];
}

/**
 * A request for one author's published items.
 *
 * `authorId` is the account whose profile screen is open - an identifier, never a credential. The
 * request carries no ordering: the SDK asks the core for its own default. `pageSize` is required.
 */
export interface WorkshopAuthorRequest {
  readonly authorId: U64;
  readonly pageSize: number;
  readonly pageOffset?: number;
  readonly contentTypes?: readonly number[];
}

/**
 * A request for the signed-in account's own Workshop items.
 *
 * `accountId` is the acting account - an identifier the host already knows, never a credential - and is
 * both the account the list belongs to and the account the read is authorized as. `list` is a
 * `WORKSHOP_PERSONAL_LISTS` ordinal. `pageSize` is required.
 */
export interface WorkshopPersonalRequest {
  /** Personal server ordering; defaults to service ordering. Favorite relationship date is Unsupported. */
  readonly sort?: number;
  readonly appId?: number;
  readonly accountId: U64;
  readonly list: number;
  readonly pageSize: number;
  readonly pageOffset?: number;
}

/**
 * A request for one item's comment page; `sort` is a `WORKSHOP_COMMENT_SORTS` ordinal and defaults to
 * `NEWEST_FIRST`.
 *
 * Comments take no authorization of their own, so the request carries no account. `pageSize` is
 * required.
 */
export interface WorkshopCommentsRequest {
  readonly itemId: U64;
  readonly pageSize: number;
  readonly sort?: number;
  readonly pageOffset?: number;
}

export const STATUS: Readonly<{
  OK: 0;
  NO_EVENT: 1;
  INVALID_ARGUMENT: 2;
  INVALID_HANDLE: 3;
  CLOSED: 4;
  INTERNAL: 5;
  PANIC: 6;
  EVENT_OVERFLOW: 7;
  BUFFER_TOO_SMALL: 8;
  INVALID_STRUCT_SIZE: 9;
  UNSUPPORTED: 10;
}>;

/** How an engine obtains a session, mirroring `SC_SESSION_MODE_*`. */
export const SESSION_MODE: Readonly<{ NONE: 0; ANONYMOUS: 1; ACCOUNT: 2 }>;

/** CM transport for a bootstrapped session, mirroring `SC_SESSION_TRANSPORT_*`. */
export const SESSION_TRANSPORT: Readonly<{ STEAM3: 0; WEBSOCKET: 1 }>;

/** Session lifecycle state names, indexed by the C ABI's own ordinal. */
export const SESSION_STATES: readonly string[];

/** Download task state names, indexed by the C ABI's own ordinal. */
export const TASK_STATES: readonly string[];

/** Task event kinds, mirroring `SC_TASK_EVENT_*`. */
export const TASK_EVENT_KINDS: Readonly<{
  PHASE_CHANGED: 8;
  MANIFEST_RESOLVED: 9;
  CHUNK_PROGRESS: 10;
  CHECKPOINT_COMMITTED: 11;
  RETRY_SCHEDULED: 12;
  THROUGHPUT_UPDATED: 13;
  COMPLETED: 14;
  FAILED: 15;
  CANCELLED: 16;
  PAUSED: 17;
  RESUMED: 18;
  PREPARATION_RESOLUTION_STARTED: 19;
  PREPARATION_MANIFEST_REQUEST_CODE_READY: 20;
  PREPARATION_CONTENT_SERVERS_READY: 21;
  PREPARATION_DEPOT_KEY_READY: 22;
  PREPARATION_CDN_TOKENS_READY: 23;
  PREPARATION_MANIFEST_FETCHED: 24;
  PREPARATION_MANIFEST_DECODED: 25;
  PREPARATION_EXECUTION_ADMITTED: 26;
  PREPARATION_RESUME_SCAN_COMPLETED: 27;
  PREPARATION_FIRST_NETWORK_RECEIVED: 28;
  PREPARATION_FIRST_WRITE_COMPLETED: 29;
  PREPARATION_FIRST_CHECKPOINT_COMPLETED: 30;
}>;

/** Stable task failure ordinals carried by a `FAILED` task event, mirroring `SC_TASK_FAILURE_*`. */
export const TASK_FAILURES: Readonly<{
  NONE: 0;
  CANCELLED: 1;
  NETWORK: 2;
  STORAGE: 3;
  CONTENT_CORRUPTED: 4;
  AUTHORIZATION: 5;
  INVALID_INPUT: 6;
  INTERNAL: 7;
  CDN_REFUSED: 8;
  NO_PROGRESS: 9;
  ABORT_TIMEOUT: 10;
  SESSION_GENERATION_LOST: 11;
  CONTENT_DIRECTORY_UNAVAILABLE: 12;
  MANIFEST_TRANSPORT_UNAVAILABLE: 13;
}>;

/**
 * Engine capability bits, mirroring `SC_CAPABILITY_*`.
 *
 * The C ABI sets a bit only when the family is implemented and installed, so `SESSION`,
 * `DOWNLOAD_CONTROL`, `RANGE_STREAM`, `WORKSHOP`, and `PLAYER` stay clear until the engine actually has
 * the provider behind them. `SteamContentEngine.info()` reports the mask this engine answered with; the
 * matching entry points report `UNSUPPORTED` while the bit is clear.
 */
export const CAPABILITIES: Readonly<{
  TASK_HANDLES: 1;
  PREVIEW_STREAM: 2;
  SESSION: 4;
  RESOLUTION: 8;
  DOWNLOAD_CONTROL: 16;
  RANGE_STREAM: 32;
  WORKSHOP: 64;
  PLAYER: 128;
}>;

/** Feature bits the library's ABI provides, mirroring `SC_FEATURE_*` (ADR 0024). */
export const FEATURES: Readonly<{
  CHUNK_PRIMITIVES: 1;
  STRUCT_SIZE_VALIDATION: 2;
  CAPABILITY_QUERY: 4;
}>;

/**
 * One bit per Workshop operation, mirroring the `SC_WORKSHOP_*` operation constants (ADR 0029).
 *
 * The ordinals are append-only and the same mask carries what a provider advertises and what this ABI
 * release can call; `WorkshopCapabilities.supports` answers the intersection.
 */
export const WORKSHOP_OPERATIONS: Readonly<{
  DETAILS: 1;
  SEARCH: 2;
  AUTHOR_ITEMS: 4;
  PERSONAL_ITEMS: 8;
  COMMENTS: 16;
  SET_SUBSCRIBED: 32;
  SET_FAVORITED: 64;
  RESOLVE: 128;
  POST_COMMENT: 256;
}>;

/**
 * The stage a Workshop item resolution stopped at, mirroring `SC_WORKSHOP_RESOLVE_STAGE_*` (ADR 0026).
 *
 * `RESOLVED` is zero and outside the mirrored run: zero is what an unwritten response holds, so a zeroed
 * struct never claims a resolution happened. Every other number mirrors the core's
 * `ContentResolutionStage` in declaration order.
 */
export const WORKSHOP_RESOLVE_STAGES: Readonly<{
  RESOLVED: 0;
  NOT_AUTHENTICATED: 1;
  PRODUCT_INFO: 2;
  MANIFEST_REQUEST_CODE: 3;
  CONTENT_SERVERS: 4;
  DEPOT_KEY: 5;
  MANIFEST_FETCH: 6;
  MANIFEST_DECODE: 7;
  WORKSHOP_DETAILS: 8;
  SESSION_UNAVAILABLE: 9;
  WORKSHOP_DEPOT: 10;
  MANIFEST_IDENTITY: 11;
  CLOSED: 12;
  SESSION_GENERATION_LOST: 13;
}>;

/** The three identity rows a resolution reports, in the order the response carries them. */
export const WORKSHOP_IDENTITY_FIELDS: Readonly<{
  APP: 1;
  DEPOT: 2;
  MANIFEST: 3;
}>;

/** The presence state of a Workshop field, mirroring the `SC_WORKSHOP_FIELD_*` ordinals (ADR 0029). */
export const WORKSHOP_FIELD_STATES: Readonly<{
  VALUE: 1;
  UNKNOWN: 2;
  UNSUPPORTED: 3;
  DENIED: 4;
}>;

/** The logical source that reported a Workshop field or response, mirroring `SC_WORKSHOP_SOURCE_*`. */
export const WORKSHOP_SOURCES: Readonly<{
  NONE: 0;
  WEB_API: 1;
  COMMUNITY: 2;
  UNIFIED_MESSAGES: 3;
  SYNTHETIC: 4;
}>;

/** What a `DENIED` field requires, carried as `detail`, mirroring `SC_WORKSHOP_AUTH_*`. */
export const WORKSHOP_AUTHORIZATIONS: Readonly<{
  NONE: 0;
  SIGNED_IN: 1;
  ACCOUNT_OWNER: 2;
  ITEM_AUTHOR: 3;
}>;

/** One resolved item's field ordinals, the rows of the ADR 0029 details table. */
export const WORKSHOP_ITEM_FIELDS: Readonly<{
  ITEM: 1;
  APP: 2;
  CONTENT_TYPE: 3;
  TITLE: 4;
  AUTHOR: 5;
  PREVIEW_URL: 6;
  TAG_COUNT: 7;
  SUBSCRIPTIONS: 8;
  FAVOURITES: 9;
  UPDATED_AT: 10;
  DESCRIPTION: 11;
  CREATED_AT: 12;
  FILE_SIZE: 13;
  VISIBILITY: 14;
  SUBSCRIBED: 15;
  FAVOURITED: 16;
  VIEWS: 17;
}>;

/** The text-copy ordinals, a second numbering the ADR fixes alongside `WORKSHOP_ITEM_FIELDS`. */
export const WORKSHOP_TEXT_FIELDS: Readonly<{
  TITLE: 1;
  DESCRIPTION: 2;
  PREVIEW_URL: 3;
}>;

/**
 * A comment's field ordinals, a different vocabulary from `WORKSHOP_ITEM_FIELDS`.
 *
 * A comment is not a summary, so the same number names a different row on a comment page than on a
 * summary page; a comment page and a summary page use different field vocabularies. `BODY` is also the
 * comment text-copy ordinal.
 */
export const WORKSHOP_COMMENT_FIELDS: Readonly<{
  ID: 1;
  ITEM: 2;
  AUTHOR: 3;
  BODY: 4;
  CREATED_AT: 5;
  UPDATED_AT: 6;
}>;

/** How a browse or search response is ordered, mirroring `SC_WORKSHOP_SORT_*`. */
export const WORKSHOP_SORTS: Readonly<{
  RELEVANCE: 1;
  MOST_RECENT: 2;
  LAST_UPDATED: 3;
  MOST_SUBSCRIBED: 4;
  MOST_FAVORITED: 5;
  MOST_POPULAR: 6;
  TOTAL_VOTES: 7;
  FRIENDS_FAVORITED: 8;
  FRIENDS_CREATED: 9;
}>;

/**
 * The trend window a browse or search request asks for, mirroring `SC_WORKSHOP_TREND_*`.
 *
 * This release publishes the vocabulary but can only express `DEFAULT`; every other value is refused
 * with `UNSUPPORTED` rather than answered as a different query.
 */
export const WORKSHOP_TREND_WINDOWS: Readonly<{
  DEFAULT: 0;
  DAY: 1;
  WEEK: 2;
  MONTH: 3;
  YEAR: 4;
  ALL_TIME: 5;
}>;

/** The personal-content collection a personal-items request asks for, mirroring `SC_WORKSHOP_PERSONAL_*`. */
export const WORKSHOP_PERSONAL_SORTS: Readonly<{
  DEFAULT: 0;
  RELATIONSHIP_DATE_DESC: 1;
  TITLE_ASC: 2;
  UPDATED_DESC: 3;
  CREATED_DESC: 4;
}>;

export const WORKSHOP_PERSONAL_LISTS: Readonly<{
  PUBLISHED: 1;
  SUBSCRIBED: 2;
  FAVORITED: 3;
}>;

/** The ordering a comments request asks for, a separate space from `WORKSHOP_SORTS`. */
export const WORKSHOP_COMMENT_SORTS: Readonly<{
  OLDEST_FIRST: 1;
  NEWEST_FIRST: 2;
}>;

/**
 * What kind of Workshop content an item is, in the same numbering a content-type filter and a field
 * read share.
 *
 * The C header names the content-type field row without printing the space's values; the numbers come
 * from the Rust FFI's `workshop_content_type` module the header's filter comment points at.
 */
export const WORKSHOP_CONTENT_TYPES: Readonly<{
  ITEM: 1;
  COLLECTION: 2;
  ARTWORK: 3;
  VIDEO: 4;
  SCREENSHOT: 5;
  GUIDE: 6;
  INTEGRATED_GUIDE: 7;
  CONTROLLER_BINDING: 8;
  GAME_MANAGED_ITEM: 9;
}>;

/**
 * An item's visibility, as a field read reports it.
 *
 * Like the content types, the C header's visibility field row names the space without printing its
 * values; the Rust FFI's `workshop_visibility` module fixes them.
 */
export const WORKSHOP_VISIBILITIES: Readonly<{
  ANY: 1;
  PUBLIC: 2;
  FRIENDS_ONLY: 3;
  PRIVATE: 4;
  UNLISTED: 5;
}>;

/**
 * One profile's field ordinals, one-based and append-only, mirroring `SC_PLAYER_PROFILE_*` (ADR 0032).
 *
 * `ACCOUNT_ID` is a scalar read through `PlayerProfiles.field`; `PERSONA_NAME` and `AVATAR_HASH` are text
 * fields copied through `PlayerProfiles.text`. The avatar crosses as its hash, never a URL.
 */
export const PLAYER_PROFILE_FIELDS: Readonly<{
  ACCOUNT_ID: 1;
  PERSONA_NAME: 2;
  AVATAR_HASH: 3;
}>;

/**
 * The presence state of a player field, mirroring the `SC_PLAYER_FIELD_*` ordinals (ADR 0032).
 *
 * This is the same four-number vocabulary `WORKSHOP_FIELD_STATES` publishes, so a host translates
 * nothing between the two families, and `detail` keeps the same `UNSUPPORTED`/`DENIED` meaning.
 */
export const PLAYER_FIELD_STATES: Readonly<{
  VALUE: 1;
  UNKNOWN: 2;
  UNSUPPORTED: 3;
  DENIED: 4;
}>;

/**
 * What the library and this engine negotiated (ADR 0024), read once by `SteamContentEngine.info()`.
 *
 * `capabilities` is the reading a host gates on: `supports(CAPABILITIES.WORKSHOP)` answers whether the
 * Workshop provider is installed, and the same call answers the session, download-control, and
 * range-stream families. `features` is what the ABI itself provides, independent of engine state.
 */
export class EngineInfo {
  private constructor();
  /** The ABI major the library was built with; a host compares this against its own expectation. */
  readonly abiMajor: number;
  readonly abiMinor: number;
  /** The lifecycle state ordinal, indexed by `EngineState`. */
  readonly state: number;
  readonly features: bigint;
  readonly capabilities: bigint;
  /** Whether the library's ABI provides a `FEATURES` bit. */
  provides(feature: number | bigint): boolean;
  /** Whether this engine offers a `CAPABILITIES` family. */
  supports(capability: number | bigint): boolean;
}

/**
 * The Workshop negotiation frame (ADR 0029): what the installed provider advertises (`provider`), what
 * this ABI release can actually call (`abi`), and every operation ordinal the release defines
 * (`known`).
 *
 * A host intersects the two masks, which `supports` does directly: a host that reads the report never
 * has to guess which half of a screen is served, and a call that is not implemented yet is never
 * attempted.
 */
export class WorkshopCapabilities {
  constructor(provider: bigint, abi: bigint, known: bigint);
  readonly provider: bigint;
  readonly abi: bigint;
  readonly known: bigint;
  /** Whether the installed provider advertises the operation. */
  providerSupports(operation: number | bigint): boolean;
  /** Whether this ABI release can call the operation. */
  abiSupports(operation: number | bigint): boolean;
  /** Whether the operation is callable: the provider advertises it and this ABI release can call it. */
  supports(operation: number | bigint): boolean;
}

/** Preview runtime task handle used to exercise lifecycle events. */
export class PreviewTask {
  private constructor();
  cancel(): void;
  /** Idempotently releases the native task. */
  close(): void;
}

/** In-memory preview stream; this is not a live Steam/CDN stream. */
export class PreviewStream {
  private constructor();
  /** Reads into the caller-owned Buffer and returns the number of bytes written. */
  readAt(position: number | bigint, destination: Buffer, destinationOffset?: number, length?: number): number;
  cancel(): void;
  /** Idempotently closes and releases the native stream. */
  close(): void;
}

/**
 * A provider-backed download task (ADR 0026).
 *
 * Status and events are pulled from the handle. A task's diagnostics are redacted by construction:
 * `lastError()` carries the SDK's own summary and never a Depot Key, a CDN token, a signed URL, or a
 * path outside the engine's storage root. The destination named when the task started is a safe
 * relative directory under that root, checked before any network work begins.
 */
export class DownloadTask {
  private constructor();
  /** One status snapshot; reading it also drains the events published so far. */
  status(): TaskStatus;
  /** The oldest unpolled task event; null means the queue was empty. `timeoutMs` is bounded to 0..1000. */
  pollEvent(timeoutMs?: number): TaskEvent | null;
  /** The last redacted task diagnostic, or null when there is none. */
  lastError(): string | null;
  /** Requests cancellation; a released task is a no-op. */
  cancel(): void;
  /** Pauses at the next durable chunk boundary; `resume()` starts a new run over the same request. */
  pause(): void;
  /** Clears a pause and, when the run already stopped, starts a new run over the same request. */
  resume(): void;
  /** Idempotently releases the native task. */
  close(): void;
}

/**
 * A depot-backed range stream over one manifest file (ADR 0028).
 *
 * The read contract is the preview stream's; the file path named when the stream opened must be one
 * the decoded manifest describes, and nothing here exposes a Depot Key, a CDN token, or a URL.
 */
export class RangeStream {
  private constructor();
  /** Reads into the caller-owned Buffer and returns the number of bytes written; zero means EOF. */
  readAt(position: U64, destination: Buffer, destinationOffset?: number, length?: number): number;
  /** Advances the Range generation synchronously before the next-position read. */
  seek(position: U64): bigint;
  cancel(): void;
  /** Idempotently closes and releases the native stream. */
  close(): void;
}

/**
 * One decoded manifest's file list, held until `close()` (ADR 0030).
 *
 * A row exists exactly when its index is inside `size()`; anything else is the SDK's own argument
 * failure rather than a row that reads as empty.
 */
export class ManifestFileList {
  private constructor();
  /** How many files the manifest describes. */
  size(): number;
  /** One file row. */
  file(index: number): ManifestFile;
  /**
   * Copies one file's manifest path, which is also a valid `openRangeStream` file path.
   *
   * Returns null when the copy produced no bytes, which cannot happen for a row inside `size()`.
   */
  path(index: number): string | null;
  /** Idempotently releases the native list. */
  close(): void;
}

/**
 * A resolved Workshop item, held until `close()` (ADR 0029).
 *
 * The item is read one field at a time rather than flattened into one wide value, so a field the
 * provider cannot answer keeps its own reading instead of becoming a zero. The ordinal spaces are
 * append-only and distinct: `field` takes a `WORKSHOP_ITEM_FIELDS` ordinal and `text` takes a
 * `WORKSHOP_TEXT_FIELDS` ordinal.
 */
export class WorkshopResult {
  private constructor();
  /** One field's presence, source, and state detail; a scalar field carries its number in `value`. */
  field(ordinal: number): WorkshopFieldValue;
  /**
   * Copies one text field, or null when the field has no bytes. An absent field and an empty present
   * one both have no bytes, so `field(ordinal)` is what distinguishes them through state and length.
   */
  text(ordinal: number): string | null;
  /**
   * The number of ordered children a resolved collection states (ADR 0033).
   *
   * The children are part of the same details response, ordered by the response's own `sortorder`
   * ascending, so no second handle is opened. An item that is not a collection reports zero.
   */
  childCount(): number;
  /** One child identity, in the order `childCount()` bounds; an index outside it is a caller error. */
  child(index: number): bigint;
  /**
   * Copies one tag of this item, or null when the copy produced no bytes (ADR 0033).
   *
   * `tagIndex` indexes the list `WORKSHOP_ITEM_FIELDS.TAG_COUNT` reports; the tags are never joined into
   * one delimiter string, so a caller that needs one joins them itself.
   */
  tagText(tagIndex: number): string | null;
  /** Idempotently releases the native result. */
  close(): void;
}

/**
 * A resolved page of Workshop items, held until `close()` (ADR 0029).
 *
 * A page holds either summaries or comments, and a comment page and a summary page use different field
 * vocabularies: `field` and `text` answer the space that belongs to the page's own kind. A summary page
 * reads `WORKSHOP_ITEM_FIELDS` through `field` and `WORKSHOP_TEXT_FIELDS` through `text`; a comment page
 * reads `WORKSHOP_COMMENT_FIELDS` through both, where `BODY` is the only ordinal that carries bytes.
 * `size` and `state` report the response-level readings both kinds share.
 */
export class WorkshopPage {
  private constructor();
  /** The page's item count, which bounds the index of every read. */
  size(): number;
  /** The page's own readings: the item count, the next cursor, the result total, and the source. */
  state(): WorkshopPageState;
  /** One field of the item at `index`, in the page kind's own field space. */
  field(index: number, ordinal: number): WorkshopFieldValue;
  /** Copies one text field of the item at `index`, or null when the copy produced no bytes. */
  text(index: number, ordinal: number): string | null;
  /**
   * Copies one tag of the item at `index`, or null when the copy produced no bytes (ADR 0033).
   *
   * The tags are never joined into one string; an item index outside the page and a tag index outside the
   * item's stated list are both refused, and a comment page has no tags at all.
   */
  tagText(index: number, tagIndex: number): string | null;
  /** Idempotently releases the native page. */
  close(): void;
}

/**
 * A resolved set of player profiles, held until `close()` (ADR 0032).
 *
 * The set is resolved once and read one field at a time, so a field the service did not state keeps its
 * own reading instead of becoming an empty string. `field` takes a `PLAYER_PROFILE_FIELDS` ordinal; the
 * account identity is scalar and carries its number in `value`, while the persona and avatar hash are
 * copied through `text`. The avatar crosses as its hash, never a URL.
 */
export class PlayerProfiles {
  private constructor();
  /** How many profiles the resolved set holds, which bounds the profile index of every read. */
  count(): number;
  /** One field of one profile: its presence, source, and state detail; a scalar field carries `value`. */
  field(index: number, ordinal: number): PlayerFieldValue;
  /**
   * Copies one text field of one profile, or null when the field has no bytes.
   *
   * An absent field and an empty present one both have no bytes, so `field` is what distinguishes them
   * through state and length. The account-identity ordinal is scalar and has no bytes.
   */
  text(index: number, ordinal: number): string | null;
  /** Idempotently releases the native profile set. */
  close(): void;
}

/**
 * A session handle owned by an engine (ADR 0025).
 *
 * Commands are asynchronous: they return immediately, and their outcome arrives as a
 * `COMMAND_FAILED` session event plus `lastError()`. Releasing the owning engine invalidates its
 * session handles, so a call after that reports `INVALID_HANDLE` (ADR 0024).
 */
export class Session {
  private constructor();
  /** What this session can do, as the provider reports it. */
  capabilities(): SessionCapabilities;
  /** The provider's lifecycle state ordinal, indexed by `SESSION_STATES`. */
  state(): number;
  /**
   * The signed-in account's SteamID64, or `0n` when nobody is signed in. The value is an identifier, not a
   * credential: no token is read or returned, and a Steam id is never zero.
   */
  accountId(): bigint;
  /** Performs one native poll. `timeoutMs` is bounded to 0..1000; null means no event. */
  pollEvent(timeoutMs?: number): SessionEvent | null;
  /** The pending authentication challenge, or null when none is pending. */
  challenge(): SessionChallenge | null;
  /** Reads the pending challenge identifier or QR URI. A QR URI is a secret: render it, never log it. */
  challengeText(field: number): string | null;
  beginAnonymousLogon(): void;
  /**
   * Starts an account logon. The password is passed straight to the native call; this binding never
   * retains, logs, or stores it.
   */
  beginAccountLogon(accountName: string, password: string): void;
  /**
   * Restores a session from host-retained opaque material. The token is passed straight to the native
   * call; this binding never retains, logs, or stores it.
   */
  restore(accountName: string, token: string): void;
  respondToChallenge(id: string, answer: string): void;
  logout(): void;
  /** The last redacted session diagnostic, or null when there is none. */
  lastError(): string | null;
  /** Idempotently releases the native session. */
  close(): void;
}

export class SteamContentEngine {
  private constructor();
  static create(options?: EngineOptions): Promise<SteamContentEngine>;
  /**
   * Creates an engine from host-owned settings, optionally bootstrapping a session. A non-zero
   * `sessionMode` performs bounded network work before the promise resolves.
   */
  static createWithSettings(settings?: EngineSettings): Promise<SteamContentEngine>;
  readonly state: EngineState;
  start(): void;
  /**
   * Opens a session handle owned by this engine. Throws `UNSUPPORTED` when the engine has no session
   * provider, which is the C ABI's answer for an engine created without a session mode.
   */
  openSession(): Session;
  createTask(): PreviewTask;
  createPreviewStream(data: Buffer): PreviewStream;
  /**
   * Starts a provider-backed download (ADR 0026). `destination` is an optional safe relative directory
   * under the engine's storage root where the published files land; null lets the SDK name it. Throws
   * `UNSUPPORTED` when the engine has no data plane.
   */
  startDownload(appId: U64, depotId: U64, manifestId?: U64, destination?: string | null): DownloadTask;
  /**
   * Opens a depot-backed range stream over one manifest file (ADR 0028). `filePath` must be one the
   * decoded manifest describes. Throws `UNSUPPORTED` when the engine cannot authorize content.
   */
  openRangeStream(
    appId: U64,
    depotId: U64,
    filePath: string,
    manifestId?: U64,
    cacheCapacityBytes?: U64,
    retryLimit?: number,
  ): RangeStream;

  /**
   * Resolves one content identity and lists the decoded manifest's files (ADR 0030).
   *
   * The paths a list reports are the paths the manifest states, so one can be passed straight to
   * `openRangeStream`. Throws `UNSUPPORTED` when the engine has no session-backed data plane, the same
   * gate the range family has, rather than answering with an empty list.
   */
  openManifestFiles(appId: U64, depotId: U64, manifestId?: U64): ManifestFileList;
  /**
   * Reports what the library and this engine negotiated (ADR 0024). `capabilities` is the mask to gate
   * on: a host checks `CAPABILITIES.WORKSHOP` before its first Workshop call and the other family bits
   * the same way, rather than discovering an absent provider from a failure.
   */
  info(): EngineInfo;
  /**
   * Reports the Workshop negotiation frame (ADR 0029). Throws `UNSUPPORTED` when this engine has no
   * Workshop provider, the same rule the session and download families follow.
   */
  workshopCapabilities(): WorkshopCapabilities;
  /**
   * Sets or clears one item's subscription, answering with the confirmed state.
   *
   * `accountId` is the acting account - an identifier the host already knows, never a credential. This
   * binding only forwards it; it never retains, logs, or stores it.
   */
  setSubscribed(itemId: U64, accountId: U64, enabled: boolean): WorkshopInteractionState;
  /** Sets or clears one item's favourite; the same contract as `setSubscribed`. */
  setFavorited(itemId: U64, accountId: U64, enabled: boolean): WorkshopInteractionState;
  /**
   * Writes one comment to an item's public thread (ADR 0033).
   *
   * `ownerId` is the account that owns the thread - an identifier the host already knows, never a
   * credential. `text` is encoded for the call only: this binding never retains, logs, or returns it, and
   * the native layer refuses an empty, non-UTF-8, or oversized body. The operation is gated on
   * `WORKSHOP_OPERATIONS.POST_COMMENT`.
   */
  postComment(itemId: U64, ownerId: U64, text: string): void;
  /**
   * Resolves one Workshop item (ADR 0029) into a `WorkshopResult` its fields are read through. Throws
   * `UNSUPPORTED` when the engine has no Workshop provider.
   */
  openWorkshopItem(request: WorkshopDetailsRequest): WorkshopResult;
  /**
   * Resolves one Workshop item to the content identity `startDownload` accepts (ADR 0026).
   *
   * The item's details name the consumer App and the session's product-info read names the depot and its
   * manifest, so the call needs both a Workshop provider and a session. A chain that could not establish a
   * value reports `stage` and that row's state instead of a zero identity and throws the C ABI's typed
   * status; the identity is not material, so no Depot Key, CDN token, or URL crosses this call.
   */
  resolveWorkshop(itemId: U64): WorkshopResolveResponse;
  /** Resolves one page of browse or search results, read through `WorkshopPage`. */
  workshopSearch(request: WorkshopSearchRequest): WorkshopPage;
  /** Resolves one page of an author's published items, read through the same `WorkshopPage`. */
  workshopAuthorItems(request: WorkshopAuthorRequest): WorkshopPage;
  /**
   * Resolves one page of the signed-in account's own items, read through the same `WorkshopPage`.
   * `accountId` is an identifier, never a credential.
   */
  workshopPersonalItems(request: WorkshopPersonalRequest): WorkshopPage;
  /**
   * Resolves one item's comment page, read through the same `WorkshopPage` but answering the
   * `WORKSHOP_COMMENT_FIELDS` vocabulary rather than the summary one.
   */
  workshopComments(request: WorkshopCommentsRequest): WorkshopPage;
  /**
   * Resolves a bounded set of account profiles (ADR 0032), read through `PlayerProfiles`.
   *
   * `accountIds` are identities the host already knows, never credentials, and this binding only
   * forwards them. Throws `UNSUPPORTED` when the engine has no player plane, the same gate the Workshop
   * family has, rather than answering with an empty profile set.
   */
  openPlayerProfiles(accountIds: readonly U64[]): PlayerProfiles;
  /**
   * Reads one App's playtime for the signed-in account (ADR 0032). The caller never names the account:
   * it is the session's own. `present` is separate from the counters, so `false` is "no record" while a
   * present row can still state zero minutes. Throws `UNSUPPORTED` when the engine has no player plane.
   */
  playerPlaytime(appId: U64): PlayerPlaytime;
  /** Performs one native poll. timeoutMs is bounded to 0..1000; null means no event. */
  poll(timeoutMs?: number): ScEvent | null;
  events(options?: EventIteratorOptions): AsyncIterableIterator<ScEvent>;
  /** Idempotently closes and releases the engine and its native child task handles. */
  close(): void;
}
