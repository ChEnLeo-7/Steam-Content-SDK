package io.steamcontent.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class ApiValidationTest {
    @Test
    fun eventKindsMatchTheCAbi() {
        assertEquals(1, EventKind.TASK_CREATED)
        assertEquals(7, EventKind.ENGINE_CLOSED)
    }

    @Test
    fun optionsRejectInvalidCapacityBeforeNativeLoading() {
        assertThrows(IllegalArgumentException::class.java) {
            SteamContentEngine.create(SteamContentEngine.Options(0))
        }
    }

    @Test
    fun previewLimitMatchesTheNativeBoundary() {
        assertEquals(16 * 1024 * 1024, PreviewStream.MAX_PREVIEW_BYTES)
        assertEquals(0, SteamContentEngine.REQUIRED_ABI_MAJOR)
    }

    @Test
    fun chunkCodecRejectsInvalidArgumentsBeforeNativeLoading() {
        assertThrows(IllegalArgumentException::class.java) {
            SteamChunkCodec.decode(byteArrayOf(), ByteArray(0), 0, -1)
        }
        assertThrows(IllegalArgumentException::class.java) {
            SteamChunkCodec.decode(byteArrayOf(), ByteArray(16), 0, 0)
        }
    }

    @Test
    fun sessionConstantsMatchTheCAbi() {
        assertEquals(1L shl 0, SessionCapabilityBits.STATE)
        assertEquals(1L shl 8, SessionCapabilityBits.MAINTENANCE)
        assertEquals(3, SessionEventKind.AUTHENTICATION_CHALLENGE)
        assertEquals(4, SessionState.AUTHENTICATED)
        assertEquals(1, ChallengeKind.EMAIL)
        assertEquals(2L, SessionFailure.AUTHENTICATION_FAILED)
    }

    @Test
    fun downloadConstantsMatchTheCAbi() {
        assertEquals(3, TaskState.DOWNLOADING)
        assertEquals(7, TaskState.COMPLETED)
        assertEquals(14, TaskEventKind.COMPLETED)
        assertEquals(18, TaskEventKind.RESUMED)
        assertEquals(5L, TaskFailure.AUTHORIZATION)
    }

    @Test
    fun frameConstantsMatchTheCAbi() {
        assertEquals(1L shl 0, AbiFeature.CHUNK_PRIMITIVES)
        assertEquals(1L shl 1, AbiFeature.STRUCT_SIZE_VALIDATION)
        assertEquals(1L shl 2, AbiFeature.CAPABILITY_QUERY)
        assertEquals(1L shl 1, EngineCapability.PREVIEW_STREAM)
        assertEquals(1L shl 2, EngineCapability.SESSION)
        assertEquals(1L shl 6, EngineCapability.WORKSHOP)
    }
}
