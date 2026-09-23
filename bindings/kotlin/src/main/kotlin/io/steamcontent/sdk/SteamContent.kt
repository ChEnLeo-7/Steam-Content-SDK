package io.steamcontent.sdk

import java.io.Closeable
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withContext

/** Preview JVM wrapper over the versioned native C ABI. */
class SteamContentEngine private constructor(@Volatile private var nativeHandle: Long) : Closeable {
    data class Options @JvmOverloads constructor(val eventCapacity: Int = DEFAULT_EVENT_CAPACITY)

    data class Event(val kind: Int, val id: Long, val value: Long)

    /**
     * Host-owned engine settings (ADR 0025).
     *
     * A non-zero [sessionMode] performs a bounded CM directory fetch and channel construction, so creation
     * must not run on a UI thread. [trustRootsPem] is required in that case; there is no permissive or
     * plaintext fallback.
     */
    data class SessionOptions
    @JvmOverloads
    constructor(
        val eventCapacity: Int = DEFAULT_EVENT_CAPACITY,
        val trustRootsPem: ByteArray? = null,
        val sessionMode: Int = SessionMode.NONE,
        val transport: Int = SessionTransportKind.STEAM3,
        val protocolVersion: Int = 0,
        val connectAttempts: Int = 0,
        val connectTimeoutMs: Int = 0,
        val readTimeoutMs: Int = 0,
        val writeTimeoutMs: Int = 0,
        val handshakeTimeoutMs: Int = 0,
        /**
         * Newline-separated `host:port` CM endpoints. A non-empty list skips discovery entirely, which is how
         * a host supplies its own route (for example a local transport bridge).
         */
        val cmCandidates: String? = null,
        /**
         * Storage root for the SDK-owned data plane. A non-empty root installs it, which is what makes
         * [EngineCapability.DOWNLOAD_CONTROL] available and lets downloads run without a platform backend.
         */
        val storageRoot: String? = null,
        /** Optional `host:port` HTTP proxy for CDN requests, for a network that blocks the CDN edges. */
        val cdnProxy: String? = null,
        /**
         * Optional `host:port` HTTP proxy for the CM transport, for a network that passes no Steam CM traffic
         * directly. The proxy receives one CONNECT naming the CM authority; TLS still runs end to end to the
         * origin, so certificate verification is unchanged.
         */
        val cmProxy: String? = null,
        /**
         * Optional `Proxy-Authorization` value for [cmProxy], taken from the platform's own secure store.
         *
         * It is written to exactly one header: the SDK never logs it, echoes it in a status or diagnostic, or
         * keeps it in a durable artifact. A value without [cmProxy] is rejected as an argument error.
         */
        val cmProxyAuthorization: String? = null,
    )

    /** What the library and this engine negotiated (ADR 0024). */
    data class Info(
        val abiMajor: Int,
        val abiMinor: Int,
        val state: Int,
        val features: Long,
        val capabilities: Long,
    ) {
        fun supports(capability: Long): Boolean = (capabilities and capability) == capability

        fun provides(feature: Long): Boolean = (features and feature) == feature
    }

    companion object {
        const val REQUIRED_ABI_MAJOR: Int = 0
        const val DEFAULT_EVENT_CAPACITY: Int = 64
        const val MAX_POLL_TIMEOUT_MS: Int = 60_000

        @JvmStatic
        @JvmOverloads
        fun create(options: Options = Options()): SteamContentEngine {
            require(options.eventCapacity > 0) { "eventCapacity must be positive" }
            val abiMajor = nativeAbiMajor()
            check(abiMajor == REQUIRED_ABI_MAJOR) {
                "native ABI major $abiMajor is incompatible with required major $REQUIRED_ABI_MAJOR"
            }
            return SteamContentEngine(NativeBindings.engineCreate(options.eventCapacity))
        }

        @JvmStatic
        fun create(eventCapacity: Int): SteamContentEngine = create(Options(eventCapacity))

        /** Creates an engine with host-owned settings, optionally bootstrapping a session. */
        @JvmStatic
        fun createWithSession(options: SessionOptions): SteamContentEngine {
            require(options.eventCapacity > 0) { "eventCapacity must be positive" }
            val abiMajor = nativeAbiMajor()
            check(abiMajor == REQUIRED_ABI_MAJOR) {
                "native ABI major $abiMajor is incompatible with required major $REQUIRED_ABI_MAJOR"
            }
            val token =
                NativeBindings.engineCreateWithSettings(
                    eventCapacity = options.eventCapacity,
                    trustRootsPem = options.trustRootsPem,
                    sessionMode = options.sessionMode,
                    transport = options.transport,
                    protocolVersion = options.protocolVersion,
                    connectAttempts = options.connectAttempts,
                    connectTimeoutMs = options.connectTimeoutMs,
                    readTimeoutMs = options.readTimeoutMs,
                    writeTimeoutMs = options.writeTimeoutMs,
                    handshakeTimeoutMs = options.handshakeTimeoutMs,
                    cmCandidates = options.cmCandidates?.toByteArray(Charsets.UTF_8),
                    storageRoot = options.storageRoot?.toByteArray(Charsets.UTF_8),
                    cdnProxy = options.cdnProxy?.toByteArray(Charsets.UTF_8),
                    cmProxy = options.cmProxy?.toByteArray(Charsets.UTF_8),
                    cmProxyAuthorization = options.cmProxyAuthorization?.toByteArray(Charsets.UTF_8),
                )
            return SteamContentEngine(token)
        }

        /** Loads the JNI library and returns the native C ABI major for explicit negotiation. */
        @JvmStatic
        fun nativeAbiMajor(): Int {
            NativeBindings.load()
            return NativeBindings.abiMajor()
        }

        /** Returns the feature mask the library's ABI provides. */
        @JvmStatic
        fun abiFeatures(): Long {
            NativeBindings.load()
            return NativeBindings.abiFeatures()
        }
    }

    @Synchronized
    fun start() {
        NativeBindings.engineStart(requireOpen())
    }

    /** Reports the negotiated ABI version, lifecycle state, feature mask, and capability mask. */
    @Synchronized
    fun info(): Info {
        val raw = NativeBindings.engineInfo(requireOpen())
        return Info(
            abiMajor = raw[0].toInt(),
            abiMinor = raw[1].toInt(),
            state = raw[2].toInt(),
            features = raw[3],
            capabilities = raw[4],
        )
    }

    /** Polls at most one event, waiting no longer than [timeoutMs]. */
    @JvmOverloads
    fun poll(timeoutMs: Int = 0): Event? {
        require(timeoutMs in 0..SteamContentEngine.MAX_POLL_TIMEOUT_MS) {
            "timeoutMs must be between 0 and ${SteamContentEngine.MAX_POLL_TIMEOUT_MS}"
        }
        return NativeBindings.enginePoll(requireOpen(), timeoutMs)
    }

    /** Preview coroutine adapter. Native polling runs off the caller thread. */
    suspend fun awaitEvent(timeoutMs: Int): Event? = withContext(Dispatchers.IO) { poll(timeoutMs) }

    /** Preview Flow adapter. Collection is cancellable; closing the engine terminates it with an error. */
    @JvmSynthetic
    fun events(pollTimeoutMs: Int = 100): Flow<Event> {
        require(pollTimeoutMs in 1..MAX_POLL_TIMEOUT_MS) {
            "pollTimeoutMs must be between 1 and $MAX_POLL_TIMEOUT_MS"
        }
        return flow {
            while (true) {
                currentCoroutineContext().ensureActive()
                val event = awaitEvent(pollTimeoutMs)
                if (event != null) emit(event) else delay(1)
            }
        }
    }

    @Synchronized
    fun openPreviewStream(bytes: ByteArray): PreviewStream {
        require(bytes.size <= PreviewStream.MAX_PREVIEW_BYTES) {
            "preview stream exceeds ${PreviewStream.MAX_PREVIEW_BYTES} bytes"
        }
        requireOpen()
        return PreviewStream.fromNativeHandle(NativeBindings.streamCreate(bytes))
    }

    /** What the Workshop family can do here: what the provider advertises and what this ABI can call. */
    data class WorkshopCapabilities(
        val provider: Long,
        val abi: Long,
        val known: Long,
    ) {
        fun providerSupports(operation: Long): Boolean = (provider and operation) == operation

        fun abiSupports(operation: Long): Boolean = (abi and operation) == operation
    }

    /** The state a Workshop mutation confirmed. */
    data class WorkshopInteractionState(
        val itemId: Long,
        val accountId: Long,
        val enabled: Boolean,
        val source: Int,
    )

    /**
     * Reports the Workshop negotiation report, or null when this engine has no Workshop provider.
     *
     * A host gates on [WorkshopCapabilities.abiSupports] intersected with the provider's own answer, so a call
     * that is not implemented yet is never attempted.
     */
    @Synchronized
    fun workshopCapabilities(): WorkshopCapabilities? {
        val handle = requireOpen()
        val values =
            try {
                NativeBindings.workshopCapabilities(handle)
            } catch (error: IllegalStateException) {
                return null
            }
        return WorkshopCapabilities(provider = values[0], abi = values[1], known = values[2])
    }

    /**
     * Sets or clears one item's subscription, answering with the confirmed state.
     *
     * [accountId] is the acting account - an identifier the caller already holds, never a credential.
     */
    @Synchronized
    fun setSubscribed(itemId: Long, accountId: Long, enabled: Boolean): WorkshopInteractionState {
        require(itemId > 0 && accountId > 0) { "a subscription needs a positive item and account" }
        val values = NativeBindings.workshopSetSubscribed(requireOpen(), itemId, accountId, enabled)
        return WorkshopInteractionState(values[0], values[1], values[2] != 0L, values[3].toInt())
    }

    /** Sets or clears one item's favourite, answering with the confirmed state. */
    @Synchronized
    fun setFavorited(itemId: Long, accountId: Long, enabled: Boolean): WorkshopInteractionState {
        require(itemId > 0 && accountId > 0) { "a favourite needs a positive item and account" }
        val values = NativeBindings.workshopSetFavorited(requireOpen(), itemId, accountId, enabled)
        return WorkshopInteractionState(values[0], values[1], values[2] != 0L, values[3].toInt())
    }

    /**
     * Opens a range stream over one manifest file of one depot (ADR 0028).
     *
     * The SDK resolves and authorizes the content through the open session, so the engine must report
     * [EngineCapability.RANGE_STREAM]. [filePath] must be a file the decoded manifest describes; nothing here
     * exposes a Depot Key, a CDN token, or a URL.
     */
    @Synchronized
    @JvmOverloads
    fun openRangeStream(
        appId: Long,
        depotId: Long,
        filePath: String,
        manifestId: Long = 0L,
        cacheCapacityBytes: Long = 0L,
        retryLimit: Int = 0,
    ): DepotRangeStream {
        require(appId > 0 && depotId > 0) { "a range stream needs a positive app and depot" }
        require(filePath.isNotEmpty()) { "a range stream needs a file path" }
        require(cacheCapacityBytes >= 0 && retryLimit >= 0) { "cache capacity and retry limit must not be negative" }
        val handle =
            NativeBindings.streamOpen(
                requireOpen(),
                appId,
                depotId,
                manifestId,
                filePath.toByteArray(Charsets.UTF_8),
                cacheCapacityBytes,
                retryLimit,
            )
        return DepotRangeStream(handle)
    }

    /**
     * Starts a provider-backed download and returns its task handle.
     *
     * Throws [IllegalStateException] when the engine has no data plane, so a caller checks the
     * [EngineCapability.DOWNLOAD_CONTROL] bit instead of assuming one exists.
     */
    @Synchronized
    /**
     * Starts a download the SDK resolves and performs itself.
     *
     * [destination] is an optional relative directory under the engine's storage root where the published files
     * land, for a host whose consumers already read a fixed layout. When null, the SDK names the directory. A
     * value that is not a safe relative path is rejected before any network work starts.
     *
     * `@JvmOverloads` keeps the Java-facing overloads the earlier release had, so a Java consumer that calls the
     * three-argument form (the conformance harness does) still compiles.
     */
    @JvmOverloads
    fun startDownload(
        appId: Long,
        depotId: Long,
        manifestId: Long = 0L,
        destination: String? = null,
    ): SteamDownloadTask {
        require(appId > 0 && depotId > 0) { "a download needs a positive app and depot" }
        val relative = destination?.takeIf { it.isNotEmpty() }?.toByteArray(Charsets.UTF_8)
        return SteamDownloadTask(
            NativeBindings.downloadStart(requireOpen(), appId, depotId, manifestId, relative)
        )
    }

    /** Opens a session handle, or returns null when this engine has no session provider. */
    @Synchronized
    fun openSession(): SteamSession? {
        val token = NativeBindings.sessionCreate(requireOpen())
        return if (token == 0L) null else SteamSession(token)
    }

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.engineRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long = nativeHandle.takeIf { it != 0L }
        ?: throw IllegalStateException("engine is closed")
}

/** Caller-buffer random-access stream over the C ABI preview stream handle. */
class PreviewStream private constructor(private var nativeHandle: Long) : Closeable {
    companion object {
        const val MAX_PREVIEW_BYTES: Int = 16 * 1024 * 1024

        internal fun fromNativeHandle(nativeHandle: Long): PreviewStream = PreviewStream(nativeHandle)
    }

    /** Reads into [destination] and returns the bytes written; zero means EOF. */
    @Synchronized
    @JvmOverloads
    fun readAt(position: Long, destination: ByteArray, offset: Int = 0, length: Int = destination.size - offset): Int {
        require(position >= 0) { "position must not be negative" }
        require(offset >= 0 && length >= 0 && offset <= destination.size - length) {
            "offset and length must describe a valid destination range"
        }
        return NativeBindings.streamRead(requireOpen(), position, destination, offset, length)
    }

    @Synchronized
    fun cancel() {
        NativeBindings.streamCancel(requireOpen())
    }

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.streamRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long = nativeHandle.takeIf { it != 0L }
        ?: throw IllegalStateException("stream is closed")
}

/**
 * A depot-backed range stream over one manifest file (ADR 0028).
 *
 * The read contract is the preview stream's: a caller-owned buffer, a position, and the bytes written. The
 * difference is where the bytes come from - the SDK's own authorized chunk source and read-through cache.
 */
class DepotRangeStream internal constructor(@Volatile private var nativeHandle: Long) : Closeable {
    /** Reads into [destination] and returns the bytes written; zero means EOF. */
    @Synchronized
    @JvmOverloads
    fun readAt(
        position: Long,
        destination: ByteArray,
        offset: Int = 0,
        length: Int = destination.size - offset,
    ): Int {
        require(position >= 0) { "position must not be negative" }
        require(offset >= 0 && length >= 0 && offset <= destination.size - length) {
            "offset and length must describe a valid destination range"
        }
        return NativeBindings.streamRead(requireOpen(), position, destination, offset, length)
    }

    @Synchronized
    fun cancel() {
        NativeBindings.streamCancel(requireOpen())
    }

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.streamRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long =
        nativeHandle.takeIf { it != 0L } ?: throw IllegalStateException("stream is closed")
}

/**
 * A provider-backed download task (ADR 0026).
 *
 * Status and events are pulled from the handle; nothing here carries a Depot Key, a CDN token, or a path
 * outside the host's own layout.
 */
class SteamDownloadTask internal constructor(@Volatile private var nativeHandle: Long) : Closeable {
    data class Status(
        val state: Int,
        val networkBytes: Long,
        val decodedBytes: Long,
        val writtenBytes: Long,
        val committedBytes: Long,
        val cacheBytes: Long,
        val duplicateBytes: Long,
        val totalDecodedBytes: Long,
        val errorOrdinal: Long,
    )

    data class Event(val kind: Int, val value: Long)

    /** Reads one status snapshot, draining the events published so far. */
    fun status(): Status {
        val raw = NativeBindings.taskGetStatus(requireOpen())
        return Status(
            state = raw[0].toInt(),
            networkBytes = raw[1],
            decodedBytes = raw[2],
            writtenBytes = raw[3],
            committedBytes = raw[4],
            cacheBytes = raw[5],
            duplicateBytes = raw[6],
            totalDecodedBytes = raw[7],
            errorOrdinal = raw[8],
        )
    }

    /** Polls the oldest unpolled task event; null means the queue was empty. */
    @JvmOverloads
    fun pollEvent(timeoutMs: Int = 0): Event? {
        require(timeoutMs in 0..SteamContentEngine.MAX_POLL_TIMEOUT_MS) {
            "timeoutMs must be between 0 and ${SteamContentEngine.MAX_POLL_TIMEOUT_MS}"
        }
        val raw = NativeBindings.taskPollEvent(requireOpen(), timeoutMs) ?: return null
        return Event(raw[0].toInt(), raw[1])
    }

    /** Returns the last redacted task diagnostic, or null when there is none. */
    fun lastError(): String? =
        NativeBindings.taskLastError(requireOpen())?.toString(Charsets.UTF_8)

    fun cancel() {
        NativeBindings.taskCancel(requireOpen())
    }

    /**
     * Asks the download to stop at its next durable chunk boundary.
     *
     * The call returns immediately; the task reports [TaskState.PAUSED] once the boundary is reached, and the
     * durable journal is what [resume] continues from.
     */
    fun pause() {
        NativeBindings.taskPause(requireOpen())
    }

    /** Clears a pause and, when the run already stopped, starts a new run over the same request. */
    fun resume() {
        NativeBindings.taskResume(requireOpen())
    }

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.taskRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long = nativeHandle.takeIf { it != 0L }
        ?: throw IllegalStateException("download task is closed")
}

/**
 * A session handle owned by an engine (ADR 0025).
 *
 * Commands are asynchronous: they return immediately and their outcome arrives as a
 * [SessionEventKind.COMMAND_FAILED] event plus [lastError]. Credentials are byte arrays that exist only for
 * the call; the SDK never returns, logs, or stores them.
 */
class SteamSession internal constructor(@Volatile private var nativeHandle: Long) : Closeable {
    data class Capabilities(val available: Long, val known: Long) {
        fun supports(capability: Long): Boolean = (available and capability) == capability
    }

    data class Event(val kind: Int, val value: Long)

    data class Challenge(val kind: Int, val idLength: Long, val uriLength: Long)

    fun capabilities(): Capabilities {
        val raw = NativeBindings.sessionCapabilities(requireOpen())
        return Capabilities(raw[0], raw[1])
    }

    /** Returns the lifecycle state, or throws when the provider cannot report one. */
    fun state(): Int = NativeBindings.sessionState(requireOpen())

    /** Polls at most one event; null means the queue was empty. */
    @JvmOverloads
    fun pollEvent(timeoutMs: Int = 0): Event? {
        require(timeoutMs in 0..SteamContentEngine.MAX_POLL_TIMEOUT_MS) {
            "timeoutMs must be between 0 and ${SteamContentEngine.MAX_POLL_TIMEOUT_MS}"
        }
        val raw = NativeBindings.sessionPollEvent(requireOpen(), timeoutMs) ?: return null
        return Event(raw[0].toInt(), raw[1])
    }

    /** Returns the pending authentication challenge, or null when none is pending. */
    fun challenge(): Challenge? {
        val raw = NativeBindings.sessionChallenge(requireOpen()) ?: return null
        return Challenge(raw[0].toInt(), raw[1], raw[2])
    }

    /** Reads the pending challenge identifier or QR URI. A QR URI is a secret; never log it. */
    fun challengeText(field: Int): ByteArray? = NativeBindings.sessionChallengeText(requireOpen(), field)

    fun beginAnonymousLogon() {
        NativeBindings.sessionBeginAnonymousLogon(requireOpen())
    }

    /** The password exists only for this call and is not retained by this layer. */
    fun beginAccountLogon(accountName: ByteArray, password: ByteArray) {
        NativeBindings.sessionBeginAccountLogon(requireOpen(), accountName, password)
    }

    fun respondToChallenge(challengeId: ByteArray, answer: ByteArray) {
        NativeBindings.sessionRespondToChallenge(requireOpen(), challengeId, answer)
    }

    fun restore(accountName: ByteArray, token: ByteArray) {
        NativeBindings.sessionRestore(requireOpen(), accountName, token)
    }

    fun logout() {
        NativeBindings.sessionLogout(requireOpen())
    }

    /** Returns the last redacted session diagnostic, or null when there is none. */
    fun lastError(): String? =
        NativeBindings.sessionLastError(requireOpen())?.toString(Charsets.UTF_8)

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.sessionRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long = nativeHandle.takeIf { it != 0L }
        ?: throw IllegalStateException("session is closed")
}

/** How an engine obtains a session, mirroring the C constants. */
object SessionMode {
    const val NONE: Int = 0
    const val ANONYMOUS: Int = 1
    const val ACCOUNT: Int = 2
}

/** Transport used for a bootstrapped session, mirroring the C constants. */
object SessionTransportKind {
    const val STEAM3: Int = 0
    const val WEBSOCKET: Int = 1
}

object EventKind {
    const val TASK_CREATED: Int = 1
    const val TASK_CANCELLED: Int = 2
    const val TASK_CLOSED: Int = 3
    const val STREAM_CREATED: Int = 4
    const val STREAM_CANCELLED: Int = 5
    const val STREAM_CLOSED: Int = 6
    const val ENGINE_CLOSED: Int = 7
}

/** Feature bits the ABI provides, mirroring the C constants (ADR 0024). */
object AbiFeature {
    const val CHUNK_PRIMITIVES: Long = 1L shl 0
    const val STRUCT_SIZE_VALIDATION: Long = 1L shl 1
    const val CAPABILITY_QUERY: Long = 1L shl 2
}

/**
 * Capability bits an engine can report, mirroring the C constants (ADR 0024).
 *
 * The library sets a bit only when the family is implemented, so [SESSION] and the families after it stay
 * clear until they land. A host must negotiate with [SteamContentEngine.Info.supports] instead of assuming.
 */
object EngineCapability {
    const val TASK_HANDLES: Long = 1L shl 0
    const val PREVIEW_STREAM: Long = 1L shl 1
    const val SESSION: Long = 1L shl 2
    const val RESOLUTION: Long = 1L shl 3
    const val DOWNLOAD_CONTROL: Long = 1L shl 4
    const val RANGE_STREAM: Long = 1L shl 5
    const val WORKSHOP: Long = 1L shl 6
}

/** Session operation bits, mirroring the C constants (ADR 0025). */
object SessionCapabilityBits {
    const val STATE: Long = 1L shl 0
    const val EVENTS: Long = 1L shl 1
    const val ANONYMOUS_LOGIN: Long = 1L shl 2
    const val ACCOUNT_LOGIN: Long = 1L shl 3
    const val CHALLENGE_RESPONSE: Long = 1L shl 4
    const val LOGOUT: Long = 1L shl 5
    const val RECONNECT: Long = 1L shl 6
    const val RESTORE: Long = 1L shl 7
    const val MAINTENANCE: Long = 1L shl 8
}

/** Session event kinds, mirroring the C constants. */
object SessionEventKind {
    const val STATE_CHANGED: Int = 1
    const val HEARTBEAT: Int = 2
    const val AUTHENTICATION_CHALLENGE: Int = 3
    const val PENDING_FAILED: Int = 4
    const val LOGGED_OUT: Int = 5
    const val COMMAND_FAILED: Int = 6
}

/** Session lifecycle states, mirroring the C constants. */
object SessionState {
    const val DISCONNECTED: Int = 0
    const val CONNECTING: Int = 1
    const val CONNECTED: Int = 2
    const val AUTHENTICATING: Int = 3
    const val AUTHENTICATED: Int = 4
    const val RECONNECTING: Int = 5
    const val CLOSED: Int = 6
}

/** Authentication challenge kinds. */
object ChallengeKind {
    const val NONE: Int = 0
    const val EMAIL: Int = 1
    const val MOBILE: Int = 2
    const val DEVICE_CONFIRMATION: Int = 3
    const val QR: Int = 4
}

/** Challenge text fields for [SteamSession.challengeText]. */
object ChallengeField {
    const val ID: Int = 0
    const val QR_URI: Int = 1
}

/** Download task states, mirroring the C constants. */
object TaskState {
    const val QUEUED: Int = 0
    const val RESOLVING: Int = 1
    const val AUTHENTICATING: Int = 2
    const val DOWNLOADING: Int = 3
    const val PAUSED: Int = 4
    const val VERIFYING: Int = 5
    const val COMMITTING: Int = 6
    const val COMPLETED: Int = 7
    const val FAILED: Int = 8
    const val CANCELLED: Int = 9
}

/** Download task event kinds, mirroring the C constants. */
object TaskEventKind {
    const val PHASE_CHANGED: Int = 8
    const val MANIFEST_RESOLVED: Int = 9
    const val CHUNK_PROGRESS: Int = 10
    const val CHECKPOINT_COMMITTED: Int = 11
    const val RETRY_SCHEDULED: Int = 12
    const val THROUGHPUT_UPDATED: Int = 13
    const val COMPLETED: Int = 14
    const val FAILED: Int = 15
    const val CANCELLED: Int = 16
    const val PAUSED: Int = 17
    const val RESUMED: Int = 18
}

/** Stable task failure ordinals carried by [TaskEventKind.FAILED]. */
object TaskFailure {
    const val NONE: Long = 0
    const val CANCELLED: Long = 1
    const val NETWORK: Long = 2
    const val STORAGE: Long = 3
    const val CONTENT_CORRUPTED: Long = 4
    const val AUTHORIZATION: Long = 5
    const val INVALID_INPUT: Long = 6
    const val INTERNAL: Long = 7
}

/** Stable failure ordinals carried by [SessionEventKind.COMMAND_FAILED]. */
object SessionFailure {
    const val NONE: Long = 0
    const val INVALID_INPUT: Long = 1
    const val AUTHENTICATION_FAILED: Long = 2
    const val NETWORK: Long = 3
    const val UNSUPPORTED: Long = 4
    const val SESSION_EXPIRED: Long = 5
    const val CANCELLED: Long = 6
    const val INTERNAL: Long = 7
}

/**
 * Preview JVM wrapper over the C ABI's chunk content primitives.
 *
 * These calls are pure computation over caller memory: no engine handle, no session, and no network. A
 * caller that already holds an encrypted depot chunk, its AES-256 key, the checksum the manifest states for
 * the decompressed bytes, and the uncompressed length can decode it without assembling any other SDK state,
 * which lets a host keep ownership of HTTP transport and CDN authorization.
 */
object SteamChunkCodec {
    /** Steam's Adler-32 variant, the checksum a manifest states for decompressed chunk bytes. */
    @JvmStatic
    fun checksum(data: ByteArray): Int {
        NativeBindings.load()
        return NativeBindings.chunkChecksum(data)
    }

    /** Reports whether [data] already matches [expectedChecksum]. */
    @JvmStatic
    fun verify(data: ByteArray, expectedChecksum: Int): Boolean {
        NativeBindings.load()
        return NativeBindings.chunkVerify(data, expectedChecksum)
    }

    /**
     * Decrypts and decompresses one depot chunk.
     *
     * [key] is empty for a plaintext payload or 32 bytes for AES-256. The container is read from the
     * decrypted first four bytes. Returns exactly [uncompressedLength] bytes and throws when the checksum or
     * the decoded length disagrees with the stated values.
     */
    @JvmStatic
    fun decode(
        encrypted: ByteArray,
        key: ByteArray,
        expectedChecksum: Int,
        uncompressedLength: Int,
    ): ByteArray {
        require(uncompressedLength >= 0) { "uncompressedLength must not be negative" }
        require(key.isEmpty() || key.size == 32) { "key must be empty or 32 bytes" }
        NativeBindings.load()
        return NativeBindings.chunkDecode(encrypted, key, expectedChecksum, uncompressedLength)
    }
}

internal object NativeBindings {
    @Volatile private var loaded = false

    @Synchronized
    fun load() {
        if (!loaded) {
            System.loadLibrary("sc_content_jni")
            loaded = true
        }
    }

    @JvmSynthetic external fun abiMajor(): Int
    @JvmSynthetic external fun abiFeatures(): Long
    @JvmSynthetic external fun engineInfo(handle: Long): LongArray
    @JvmSynthetic external fun engineCreate(eventCapacity: Int): Long
    @JvmSynthetic external fun engineStart(handle: Long)
    @JvmSynthetic external fun enginePoll(handle: Long, timeoutMs: Int): SteamContentEngine.Event?
    @JvmSynthetic external fun engineRelease(handle: Long)
    @JvmSynthetic external fun workshopCapabilities(engine: Long): LongArray
    @JvmSynthetic external fun workshopSetSubscribed(
        engine: Long,
        itemId: Long,
        accountId: Long,
        enabled: Boolean,
    ): LongArray
    @JvmSynthetic external fun workshopSetFavorited(
        engine: Long,
        itemId: Long,
        accountId: Long,
        enabled: Boolean,
    ): LongArray
    @JvmSynthetic external fun streamCreate(bytes: ByteArray): Long
    @JvmSynthetic external fun streamOpen(
        engine: Long,
        appId: Long,
        depotId: Long,
        manifestId: Long,
        filePath: ByteArray,
        cacheCapacityBytes: Long,
        retryLimit: Int,
    ): Long
    @JvmSynthetic external fun streamRead(handle: Long, position: Long, destination: ByteArray, offset: Int, length: Int): Int
    @JvmSynthetic external fun streamCancel(handle: Long)
    @JvmSynthetic external fun streamRelease(handle: Long)
    @JvmSynthetic external fun chunkChecksum(data: ByteArray): Int
    @JvmSynthetic external fun chunkVerify(data: ByteArray, expectedChecksum: Int): Boolean
    @JvmSynthetic external fun engineCreateWithSettings(
        eventCapacity: Int,
        trustRootsPem: ByteArray?,
        sessionMode: Int,
        transport: Int,
        protocolVersion: Int,
        connectAttempts: Int,
        connectTimeoutMs: Int,
        readTimeoutMs: Int,
        writeTimeoutMs: Int,
        handshakeTimeoutMs: Int,
        cmCandidates: ByteArray?,
        storageRoot: ByteArray?,
        cdnProxy: ByteArray?,
        cmProxy: ByteArray?,
        cmProxyAuthorization: ByteArray?,
    ): Long
    @JvmSynthetic external fun downloadStart(
        engine: Long,
        appId: Long,
        depotId: Long,
        manifestId: Long,
        destination: ByteArray?,
    ): Long
    @JvmSynthetic external fun taskGetStatus(task: Long): LongArray
    @JvmSynthetic external fun taskPollEvent(task: Long, timeoutMs: Int): LongArray?
    @JvmSynthetic external fun taskLastError(task: Long): ByteArray?
    @JvmSynthetic external fun taskCancel(task: Long)
    @JvmSynthetic external fun taskPause(task: Long)
    @JvmSynthetic external fun taskResume(task: Long)
    @JvmSynthetic external fun taskRelease(task: Long)
    @JvmSynthetic external fun sessionCreate(handle: Long): Long
    @JvmSynthetic external fun sessionCapabilities(session: Long): LongArray
    @JvmSynthetic external fun sessionState(session: Long): Int
    @JvmSynthetic external fun sessionPollEvent(session: Long, timeoutMs: Int): LongArray?
    @JvmSynthetic external fun sessionChallenge(session: Long): LongArray?
    @JvmSynthetic external fun sessionChallengeText(session: Long, field: Int): ByteArray?
    @JvmSynthetic external fun sessionBeginAnonymousLogon(session: Long)
    @JvmSynthetic external fun sessionBeginAccountLogon(session: Long, accountName: ByteArray, password: ByteArray)
    @JvmSynthetic external fun sessionRespondToChallenge(session: Long, challengeId: ByteArray, answer: ByteArray)
    @JvmSynthetic external fun sessionRestore(session: Long, accountName: ByteArray, token: ByteArray)
    @JvmSynthetic external fun sessionLogout(session: Long)
    @JvmSynthetic external fun sessionLastError(session: Long): ByteArray?
    @JvmSynthetic external fun sessionRelease(session: Long)
    @JvmSynthetic external fun chunkDecode(
        encrypted: ByteArray,
        key: ByteArray,
        expectedChecksum: Int,
        uncompressedLength: Int,
    ): ByteArray
}
