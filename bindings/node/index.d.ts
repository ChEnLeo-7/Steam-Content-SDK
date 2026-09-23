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
  /** Optional `host:port` HTTP proxy for CDN requests. */
  readonly cdnProxy?: string;
  /** Optional `host:port` HTTP proxy for the CM transport. */
  readonly cmProxy?: string;
  /**
   * Optional `Proxy-Authorization` value for `cmProxy`, taken from the host's own secure store.
   *
   * It is written to exactly one header. This binding never logs it, echoes it in a status or
   * diagnostic, or retains it after the native call returns; a value without `cmProxy` is rejected as
   * an argument error.
   */
  readonly cmProxyAuthorization?: string;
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
}>;

/**
 * Engine capability bits, mirroring `SC_CAPABILITY_*`.
 *
 * The C ABI sets a bit only when the family is implemented, so `DOWNLOAD_CONTROL` and `RANGE_STREAM`
 * stay clear until an engine has a session-backed data plane. This binding does not yet surface the
 * `sc_engine_get_info` call that reports the mask; the download and range-stream entry points report
 * `UNSUPPORTED` while the bit is clear.
 */
export const CAPABILITIES: Readonly<{
  TASK_HANDLES: 1;
  PREVIEW_STREAM: 2;
  SESSION: 4;
  RESOLUTION: 8;
  DOWNLOAD_CONTROL: 16;
  RANGE_STREAM: 32;
  WORKSHOP: 64;
}>;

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
  cancel(): void;
  /** Idempotently closes and releases the native stream. */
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
  /** Performs one native poll. timeoutMs is bounded to 0..1000; null means no event. */
  poll(timeoutMs?: number): ScEvent | null;
  events(options?: EventIteratorOptions): AsyncIterableIterator<ScEvent>;
  /** Idempotently closes and releases the engine and its native child task handles. */
  close(): void;
}
