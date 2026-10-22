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
        assertEquals(8L, SessionFailure.PROTOCOL_ADAPTER)
        val failedReconnect = SteamSession.Reconnect(0, 0, SessionFailure.PROTOCOL_ADAPTER)
        assertEquals(SessionFailure.PROTOCOL_ADAPTER, failedReconnect.failureOrdinal)
        assertEquals(false, failedReconnect.succeeded)
        assertEquals(true, SteamSession.Reconnect(1, 2, SessionFailure.NONE).succeeded)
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
    fun taskStatusMapsRevisionAndLiveTransferVisibility() {
        val status = SteamDownloadTask.Status.fromNative(
            longArrayOf(
                TaskState.DOWNLOADING.toLong(),
                4_096L,
                2_048L,
                2_048L,
                1_024L,
                0L,
                0L,
                8_192L,
                TaskFailure.NONE,
                7L,
                16_384L,
                1L,
            ),
        )
        assertEquals(TaskState.DOWNLOADING, status.state)
        assertEquals(7L, status.revision)
        assertEquals(16_384L, status.networkBytesPerSecond)
        assertEquals(true, status.firstContentReceived)
    }

    @Test
    fun taskStatusRejectsAnOldNativePayloadInsteadOfInventingVisibility() {
        assertThrows(IllegalArgumentException::class.java) {
            SteamDownloadTask.Status.fromNative(LongArray(9))
        }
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

    @Test
    fun workshopConstantsMatchTheCAbi() {
        assertEquals(1L shl 0, WorkshopOperation.DETAILS)
        assertEquals(1L shl 4, WorkshopOperation.COMMENTS)
        assertEquals(1L shl 6, WorkshopOperation.SET_FAVORITED)
        // The bit the comment write took, one past the resolution bit (ADR 0033).
        assertEquals(1L shl 8, WorkshopOperation.POST_COMMENT)
        assertEquals(16, SteamContentEngine.MAX_WORKSHOP_DETAILS_ITEMS)
        assertEquals(0, WorkshopDetailsStatus.OK)
        assertEquals(1, WorkshopDetailsStatus.NOT_FOUND)
        assertEquals(6, WorkshopDetailsStatus.INTERNAL)
        assertEquals(1, WorkshopField.VALUE)
        assertEquals(4, WorkshopField.DENIED)
        assertEquals(3, WorkshopAuthorization.ITEM_AUTHOR)
        assertEquals(4, WorkshopSource.SYNTHETIC)
        // The item table and the text-copy table are separate numberings on the same fields.
        assertEquals(1, WorkshopItemField.ITEM)
        assertEquals(16, WorkshopItemField.FAVOURITED)
        // The one row past FAVOURITED a page row can also answer (ADR 0033).
        assertEquals(17, WorkshopItemField.VIEWS)
        // Detail-only and appended, so every earlier stored ordinal keeps its meaning.
        assertEquals(18, WorkshopItemField.CONTENT_MANIFEST)
        assertEquals(4, WorkshopItemField.TITLE)
        assertEquals(1, WorkshopTextField.TITLE)
        assertEquals(11, WorkshopItemField.DESCRIPTION)
        assertEquals(2, WorkshopTextField.DESCRIPTION)
        assertEquals(6, WorkshopItemField.PREVIEW_URL)
        assertEquals(3, WorkshopTextField.PREVIEW_URL)
        assertEquals(4, WorkshopCommentField.BODY)
        assertEquals(6, WorkshopCommentField.UPDATED_AT)
        assertEquals(1, WorkshopSort.RELEVANCE)
        // The three rankings the family completes (ADR 0033).
        assertEquals(7, WorkshopSort.TOTAL_VOTES)
        assertEquals(8, WorkshopSort.FRIENDS_FAVORITED)
        assertEquals(9, WorkshopSort.FRIENDS_CREATED)
        assertEquals(0, WorkshopTrendWindow.DEFAULT)
        assertEquals(3, WorkshopPersonalList.FAVORITED)
        // Appended so the three earlier ordinals keep their meaning (ADR 0024).
        assertEquals(4, WorkshopPersonalList.VOTED)
        assertEquals(2, WorkshopCommentSort.NEWEST_FIRST)
        assertEquals(9, WorkshopContentType.GAME_MANAGED_ITEM)
        assertEquals(4, WorkshopVisibility.PRIVATE)
    }

    @Test
    fun workshopUserVoteConstantsAndSignaturesMatchTheCAbi() {
        assertEquals(0, WorkshopUserVote.NONE)
        assertEquals(1, WorkshopUserVote.UP)
        assertEquals(2, WorkshopUserVote.DOWN)
        val engineMethod = SteamContentEngine::class.java.getDeclaredMethod(
            "workshopUserVote", Long::class.javaPrimitiveType,
        )
        assertEquals(Int::class.javaPrimitiveType, engineMethod.returnType)
        val nativeMethod = NativeBindings::class.java.getDeclaredMethod(
            "workshopUserVote", Long::class.javaPrimitiveType, Long::class.javaPrimitiveType,
        )
        assertEquals(Int::class.javaPrimitiveType, nativeMethod.returnType)
    }

    @Test
    fun playerConstantsMatchTheCAbi() {
        // The capability bit and the field ordinals ADR 0032 fixes. The four presence states are the
        // frame's own vocabulary, so they share the Workshop numbers rather than opening a second space.
        assertEquals(1L shl 7, EngineCapability.PLAYER)
        assertEquals(1, PlayerProfileField.ACCOUNT_ID)
        assertEquals(3, PlayerProfileField.AVATAR_HASH)
        assertEquals(1, PlayerField.VALUE)
        assertEquals(4, PlayerField.DENIED)
    }
}
