/// <reference types="node" />

export interface ScEvent {
  readonly kind: number;
  readonly id: bigint;
  readonly value: bigint;
}

export interface EngineOptions {
  readonly eventCapacity?: number;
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

export const STATUS: Readonly<{
  OK: 0;
  NO_EVENT: 1;
  INVALID_ARGUMENT: 2;
  INVALID_HANDLE: 3;
  CLOSED: 4;
  INTERNAL: 5;
  PANIC: 6;
  EVENT_OVERFLOW: 7;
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

export class SteamContentEngine {
  private constructor();
  static create(options?: EngineOptions): Promise<SteamContentEngine>;
  readonly state: EngineState;
  start(): void;
  createTask(): PreviewTask;
  createPreviewStream(data: Buffer): PreviewStream;
  /** Performs one native poll. timeoutMs is bounded to 0..1000; null means no event. */
  poll(timeoutMs?: number): ScEvent | null;
  events(options?: EventIteratorOptions): AsyncIterableIterator<ScEvent>;
  /** Idempotently closes and releases the engine and its native child task handles. */
  close(): void;
}
