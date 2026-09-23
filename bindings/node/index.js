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

function position(value) {
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value) || value < 0) {
      throw new RangeError("position must be a non-negative safe integer or bigint");
    }
    return BigInt(value);
  }
  if (typeof value !== "bigint" || value < 0n || value > 0xffffffffffffffffn) {
    throw new RangeError("position must be an unsigned 64-bit bigint");
  }
  return value;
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
  PreviewStream,
  PreviewTask,
  SESSION_MODE,
  SESSION_STATES,
  SESSION_TRANSPORT,
  STATUS,
  Session,
  SteamContentEngine,
};
