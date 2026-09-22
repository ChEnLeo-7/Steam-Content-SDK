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
        require(timeoutMs in 0..MAX_POLL_TIMEOUT_MS) {
            "timeoutMs must be between 0 and $MAX_POLL_TIMEOUT_MS"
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
    @JvmSynthetic external fun streamCreate(bytes: ByteArray): Long
    @JvmSynthetic external fun streamRead(handle: Long, position: Long, destination: ByteArray, offset: Int, length: Int): Int
    @JvmSynthetic external fun streamCancel(handle: Long)
    @JvmSynthetic external fun streamRelease(handle: Long)
    @JvmSynthetic external fun chunkChecksum(data: ByteArray): Int
    @JvmSynthetic external fun chunkVerify(data: ByteArray, expectedChecksum: Int): Boolean
    @JvmSynthetic external fun chunkDecode(
        encrypted: ByteArray,
        key: ByteArray,
        expectedChecksum: Int,
        uncompressedLength: Int,
    ): ByteArray
}
