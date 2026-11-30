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
        /**
         * Optional proxy for CDN requests: legacy `host:port` means HTTP, while `http://`, `https://`,
         * `socks://`, and `socks5://` select an explicit transport. SOCKS is the credentialless SOCKS5 protocol.
         */
        val cdnProxy: String? = null,
        /**
         * Optional proxy for the CM transport using the same legacy/URI forms as [cdnProxy]. HTTP(S) proxies
         * receive CONNECT; HTTPS proxy certificates and the final Steam origin certificate are both verified.
         * SOCKS uses proxy-side DNS, followed by end-to-end TLS to the original Steam authority.
         */
        val cmProxy: String? = null,
        /**
         * Optional `Proxy-Authorization` value for [cmProxy], taken from the platform's own secure store.
         *
         * It is written to exactly one header: the SDK never logs it, echoes it in a status or diagnostic, or
         * keeps it in a durable artifact. A value without [cmProxy] is rejected as an argument error.
         */
        val cmProxyAuthorization: String? = null,
        /**
         * Host-owned device seed for the `machine_id` Steam's logons carry (ADR 0010).
         *
         * The host owns device identity and persists one stable seed; the engine derives the identity from it.
         * It is not a credential and never appears in a status or diagnostic. Null or empty leaves the engine
         * without a device identity, which is what earlier layouts did.
         */
        val deviceSeed: ByteArray? = null,
        /** Optional Proxy-Authorization value for [cdnProxy]; rejected when no CDN proxy is configured. */
        val cdnProxyAuthorization: String? = null,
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
        const val MAX_WORKSHOP_DETAILS_ITEMS: Int = 16

        /**
         * The slots a native resolution answer carries: item, app, depot, manifest, then state/source/detail
         * for each of the three identity rows, then the stage and the response source.
         */
        private const val WORKSHOP_RESOLVE_SLOTS: Int = 15

        /**
         * The slots one native playtime row carries, in the order the Kotlin binding reads them: app, present,
         * forever minutes, two-week minutes, and the last-played instant.
         */
        private const val PLAYER_PLAYTIME_SLOTS: Int = 5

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
                    deviceSeed = options.deviceSeed,
                    cdnProxyAuthorization = options.cdnProxyAuthorization?.toByteArray(Charsets.UTF_8),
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
     * Writes one comment to an item's public thread (ADR 0033).
     *
     * This is the family's first write that changes account-visible state on an item the caller may not own.
     * [ownerId] is the account that owns the thread - an identifier the caller already holds, never a
     * credential. [text] is encoded as UTF-8 for the call only: the SDK never logs it, retains it, or returns
     * it, and the native layer refuses an empty, non-UTF-8, or oversized body. The operation is gated on
     * [WorkshopOperation.POST_COMMENT].
     */
    @Synchronized
    fun postComment(itemId: Long, ownerId: Long, text: String) {
        require(itemId > 0 && ownerId > 0) { "a comment needs a positive item and thread owner" }
        require(text.isNotEmpty()) { "a comment needs a non-empty body" }
        NativeBindings.workshopPostComment(
            requireOpen(),
            itemId,
            ownerId,
            text.toByteArray(Charsets.UTF_8),
        )
    }

    /**
     * One Workshop field's presence, reporting source, and the state's detail (ADR 0029).
     *
     * [state] is a [WorkshopField] ordinal and [source] a [WorkshopSource] ordinal, so a provider that
     * answered "unknown" stays distinct from one that cannot answer the field and from one that needs an
     * authorization the caller lacks. [detail] carries the capability bit as a [WorkshopOperation] ordinal for
     * [WorkshopField.UNSUPPORTED] and the requirement as a [WorkshopAuthorization] ordinal for
     * [WorkshopField.DENIED], and is zero otherwise. A scalar field reports its number in [value]; a text
     * field reports its byte length in [length] and is read with [WorkshopResult.text].
     */
    data class WorkshopFieldValue(
        val state: Int,
        val source: Int,
        val detail: Int,
        val value: Long,
        val length: Long,
    )

    /**
     * One player profile field's presence, reporting source, and the state's detail (ADR 0032).
     *
     * The four presence states are the frame's own vocabulary, so [state] is a [PlayerField] ordinal that
     * shares [WorkshopField]'s numbers and [source] is a [WorkshopSource] ordinal; [detail] keeps the same
     * UNSUPPORTED/DENIED meaning the Workshop fields publish. [value] carries the scalar account identity and
     * [length] carries a text field's byte length, which [PlayerProfiles.text] copies.
     */
    data class PlayerFieldValue(
        val state: Long,
        val source: Long,
        val detail: Long,
        val value: Long,
        val length: Long,
    )

    /**
     * One App's playtime for the signed-in account (ADR 0032).
     *
     * [present] is the answer to "does this account have a record for this App at all": it is false when the
     * call completed with no row and true when the service returned one, even if every counter is zero, so
     * "no record" stays distinct from "played zero minutes". [appId] is always the App the caller asked
     * about. All three counters are zero when the record states none, and [lastPlayedUnixSeconds] is Unix
     * seconds.
     */
    data class PlayerPlaytime(
        val appId: Long,
        val present: Boolean,
        val playtimeForeverMinutes: Long,
        val playtime2WeeksMinutes: Long,
        val lastPlayedUnixSeconds: Long,
    )

    /**
     * What a resolved Workshop page reports about itself, apart from its items.
     *
     * [count] bounds the item index of every [WorkshopPage] read. [nextOffset] is the cursor a caller passes as
     * the next request's offset and is zero when the provider reported no further page; [total] is zero when no
     * total was reported. Both are clamped by the native layer rather than wrapped. [source] is the
     * [WorkshopSource] ordinal that answered.
     */
    data class WorkshopPageState(
        val count: Int,
        val nextOffset: Int,
        val total: Int,
        val source: Int,
    )

    /**
     * A request for one item's resolved details, the shape behind [openWorkshopItem].
     *
     * [appId] is the App the item belongs to, or zero to ask without naming one. A Workshop item is addressed
     * within an App and the service answers a details read within that App, so a read that names none is an
     * unscoped question whose answer may omit the item entirely; a caller that knows the App should name it.
     */
    data class WorkshopDetailsRequest
    @JvmOverloads
    constructor(
        val itemId: Long,
        val appId: Long = 0L,
    )

    /**
     * One identity row of a resolution: its state, the source that reported it, and the state's detail.
     *
     * [state] is a [WorkshopField] ordinal and [source] a [WorkshopSource] ordinal, so a value the chain
     * could not establish stays distinct from one the provider cannot answer and from one the caller is not
     * authorized for. [detail] carries the resolve stage that blocked the row for [WorkshopField.UNKNOWN],
     * the [WorkshopAuthorization] ordinal for [WorkshopField.DENIED], and is zero for a present row.
     */
    data class WorkshopResolveRow(
        val state: Int,
        val source: Int,
        val detail: Int,
    ) {
        /** Whether the resolution built this value. */
        val isPresent: Boolean get() = state == WorkshopField.VALUE
    }

    /**
     * One Workshop item resolved to the identity a download accepts (ADR 0026).
     *
     * [appId], [depotId], and [manifestId] are the consumer App the item's details named, the Workshop depot
     * the App's product info declared, and that depot's default-branch manifest; each also has a row reading,
     * so a value the chain could not establish is reported rather than replaced by a zero. [stage] is a
     * [WorkshopResolveStage] ordinal: a call that does not complete leaves all three identity values zero and
     * the rows and stage are what say which part resolved. [source] is the [WorkshopSource] ordinal that
     * answered the item's details.
     *
     * The identity is not material: no Depot Key, CDN token, signing URL, or credential crosses this call.
     */
    data class WorkshopResolveResponse(
        val itemId: Long,
        val appId: Long,
        val depotId: Long,
        val manifestId: Long,
        val app: WorkshopResolveRow,
        val depot: WorkshopResolveRow,
        val manifest: WorkshopResolveRow,
        val stage: Int,
        val source: Int,
    ) {
        /** Whether the chain built the whole identity, which is the only reading a download can use. */
        val isResolved: Boolean get() = stage == WorkshopResolveStage.RESOLVED
    }

    /**
     * A browse or search request, carrying only what a caller knows.
     *
     * [appId] scopes the search to one App and zero means every App. [trendWindow] is published vocabulary, but
     * this release can only express [WorkshopTrendWindow.DEFAULT]; any other value is refused rather than
     * answered as a different query. [contentTypes] and [tags] are optional filters, and an empty list is the
     * same as no filter.
     */
    data class WorkshopSearchRequest
    @JvmOverloads
    constructor(
        val pageSize: Int,
        val sort: Int = WorkshopSort.RELEVANCE,
        val trendWindow: Int = WorkshopTrendWindow.DEFAULT,
        val pageOffset: Int = 0,
        val appId: Long = 0L,
        val queryText: String? = null,
        val contentTypes: List<Int> = emptyList(),
        val tags: List<String> = emptyList(),
        /**
         * Tags no returned item may carry.
         *
         * Both halves of a filter travel in one request because the service's own request carries both, and a
         * page the caller trims itself is a page whose size its paging cannot trust: naming a rating, genre, or
         * resolution to exclude here is what keeps a page full instead of nearly empty.
         */
        val excludedTags: List<String> = emptyList(),
        /** Inclusive lower bound on an item's creation time in epoch seconds, or zero for no bound. */
        val createdAfter: Long = 0L,
        /** Inclusive upper bound on an item's creation time in epoch seconds, or zero for no bound. */
        val createdBefore: Long = 0L,
        /** The language the service should answer text in, or zero for the service's own default. */
        val language: Int = 0,
        /**
         * Tag groups, of which an item must satisfy at least one tag per group.
         *
         * A group is a list of alternatives - "one of these genres" - which is what a discover route means,
         * rather than the "all of these" [tags] means. An empty inner list names no group and is skipped.
         */
        val tagGroups: List<List<String>> = emptyList(),
    )

    /** A request for one author's published items; [authorId] is the account whose profile is open. */
    data class WorkshopAuthorRequest
    @JvmOverloads
    constructor(
        val authorId: Long,
        val pageSize: Int,
        val pageOffset: Int = 0,
        val contentTypes: List<Int> = emptyList(),
    )

    /**
     * A request for the signed-in account's own Workshop items.
     *
     * [accountId] is both the account the list belongs to and the account the read is authorized as - an
     * identifier the caller already holds, never a credential. [list] is a [WorkshopPersonalList] ordinal.
     * [appId] is the App whose Workshop the list is scoped to, or zero for the account's files across every
     * App: the service answers a personal read within an App, and an unscoped read omits each row's own tags
     * and file type, which leaves a row untyped.
     */
    data class WorkshopPersonalRequest
    @JvmOverloads
    constructor(
        val accountId: Long,
        val list: Int,
        val pageSize: Int,
        val pageOffset: Int = 0,
        val appId: Long = 0L,
        val sort: Int = WorkshopPersonalSort.DEFAULT,
    )

    /**
     * A request for one item's comment page; [sort] is a [WorkshopCommentSort] ordinal.
     *
     * Comments take no authorization of their own, so the request carries no account.
     */
    data class WorkshopCommentsRequest
    @JvmOverloads
    constructor(
        val itemId: Long,
        val pageSize: Int,
        val sort: Int = WorkshopCommentSort.NEWEST_FIRST,
        val pageOffset: Int = 0,
    )

    /**
     * Resolves one Workshop item (ADR 0029), returning a handle its fields are read through.
     *
     * The item is resolved once and held by the library until the result is closed. The provider must be
     * installed, so an engine without one throws [IllegalStateException]; a provider that refuses the read is a
     * typed failure, never a partial result. [appId] names the App the item belongs to, and zero asks the
     * unscoped question - see [WorkshopDetailsRequest].
     */
    @Synchronized
    @JvmOverloads
    fun openWorkshopItem(itemId: Long, appId: Long = 0L): WorkshopResult {
        require(itemId > 0) { "a workshop item needs a positive item" }
        require(appId >= 0L) { "a workshop item's app needs a non-negative app" }
        val handle =
            if (appId > 0L) {
                NativeBindings.workshopDetailsInApp(requireOpen(), itemId, appId)
            } else {
                NativeBindings.workshopDetails(requireOpen(), itemId)
            }
        check(handle > 0L) { "the native workshop details read produced no handle" }
        return WorkshopResult(handle)
    }

    /** One position in a true multi-ID Workshop details response. */
    data class WorkshopDetailsEntry(
        val itemId: Long,
        val status: Int,
        val result: WorkshopResult?,
        val serviceResult: Int?,
    )

    /**
     * Resolves 1..[MAX_WORKSHOP_DETAILS_ITEMS] identities in one provider/session request.
     *
     * The returned list has exactly the input order and length. Missing or refused items have a null [WorkshopDetailsEntry.result]
     * and their own status; they do not discard successful siblings. Duplicate inputs retain duplicate positions.
     */
    @Synchronized
    @JvmOverloads
    fun openWorkshopItems(itemIds: LongArray, appId: Long = 0L): List<WorkshopDetailsEntry> {
        require(itemIds.isNotEmpty() && itemIds.size <= MAX_WORKSHOP_DETAILS_ITEMS) {
            "a workshop multi-details read needs 1..$MAX_WORKSHOP_DETAILS_ITEMS items"
        }
        require(itemIds.all { it > 0L }) { "workshop item identities must be positive" }
        require(appId >= 0L) { "a workshop item's app needs a non-negative app" }
        val raw =
            if (appId > 0L) {
                NativeBindings.workshopDetailsManyInApp(requireOpen(), itemIds, appId)
            } else {
                NativeBindings.workshopDetailsMany(requireOpen(), itemIds)
            }
        check(raw.size == itemIds.size * 5) { "the native workshop multi-details answer is malformed" }
        return itemIds.indices.map { index ->
            val offset = index * 5
            WorkshopDetailsEntry(
                itemId = raw[offset],
                status = raw[offset + 1].toInt(),
                result = raw[offset + 2].takeIf { it > 0L }?.let(::WorkshopResult),
                serviceResult = raw[offset + 4].toInt().takeIf { raw[offset + 3] != 0L },
            )
        }
    }

    /** Resolves the item a [WorkshopDetailsRequest] names, in the App it names when it names one. */
    @Synchronized
    fun openWorkshopItem(request: WorkshopDetailsRequest): WorkshopResult =
        openWorkshopItem(request.itemId, request.appId)

    /**
     * Resolves a bounded set of account ids into a profile handle (ADR 0032), read one field at a time
     * through [PlayerProfiles].
     *
     * The accounts are resolved once and held by the library until the profiles are closed. The player plane
     * must be installed, so an engine without one throws [IllegalStateException] rather than answering with
     * an empty profile set a caller could mistake for "no persona".
     */
    @Synchronized
    fun openPlayerProfiles(accountIds: LongArray): PlayerProfiles {
        require(accountIds.isNotEmpty()) { "a player profile read needs at least one account" }
        val handle = NativeBindings.playerProfilesOpen(requireOpen(), accountIds)
        check(handle > 0L) { "the native player profile read produced no handle" }
        return PlayerProfiles(handle)
    }

    /**
     * Reads one App's playtime for the signed-in account (ADR 0032).
     *
     * The account is the session's own; the caller never names one. [PlayerPlaytime.present] is separate from
     * the counters, so "no record" stays distinct from "played zero minutes". An engine without a player
     * plane throws [IllegalStateException].
     */
    @Synchronized
    fun playerPlaytime(appId: Long): PlayerPlaytime {
        require(appId > 0) { "a player playtime read needs a positive app" }
        val values = NativeBindings.playerPlaytime(requireOpen(), appId)
        check(values.size == PLAYER_PLAYTIME_SLOTS) { "the native player playtime answer is malformed" }
        return PlayerPlaytime(
            appId = values[0],
            present = values[1] != 0L,
            playtimeForeverMinutes = values[2],
            playtime2WeeksMinutes = values[3],
            lastPlayedUnixSeconds = values[4],
        )
    }

    /**
     * Resolves one Workshop item to the content identity a download accepts (ADR 0026).
     *
     * The item's details name the consumer App and the session's product-info read names the depot and its
     * manifest, so the call needs both a Workshop provider and a session. A chain that could not establish a
     * value throws the native typed failure: the caller reads the refusal from the exception, which never
     * carries material. The identity itself is not material, so no Depot Key, CDN token, or URL crosses this
     * call. [appId] names the App the item belongs to, and zero reads it from the item's own details; naming it
     * is what keeps the resolution's own details read scoped, since the service answers a details read within
     * an App and a read that names none can come back without the item.
     */
    @Synchronized
    @JvmOverloads
    fun resolveWorkshop(
        itemId: Long,
        appId: Long = 0L,
        contentManifestId: Long = 0L,
    ): WorkshopResolveResponse {
        require(itemId > 0) { "a workshop resolution needs a positive item" }
        require(appId >= 0L) { "a workshop resolution needs a non-negative app" }
        require(contentManifestId == 0L || appId > 0L) {
            "a workshop content manifest hint needs a positive app"
        }
        val values = NativeBindings.workshopResolve(requireOpen(), itemId, appId, contentManifestId)
        check(values.size == WORKSHOP_RESOLVE_SLOTS) { "the native workshop resolution answer is malformed" }
        return WorkshopResolveResponse(
            itemId = values[0],
            appId = values[1],
            depotId = values[2],
            manifestId = values[3],
            app = WorkshopResolveRow(values[4].toInt(), values[5].toInt(), values[6].toInt()),
            depot = WorkshopResolveRow(values[7].toInt(), values[8].toInt(), values[9].toInt()),
            manifest = WorkshopResolveRow(values[10].toInt(), values[11].toInt(), values[12].toInt()),
            stage = values[13].toInt(),
            source = values[14].toInt(),
        )
    }

    /** Resolves one page of browse or search results, read through [WorkshopPage]. */
    @Synchronized
    fun workshopSearch(request: WorkshopSearchRequest): WorkshopPage {
        require(request.pageSize > 0) { "a workshop search needs a positive page size" }
        require(request.pageOffset >= 0 && request.appId >= 0) {
            "a workshop search needs a non-negative offset and app"
        }
        val handle =
            NativeBindings.workshopSearch(
                requireOpen(),
                request.appId,
                request.sort,
                request.trendWindow,
                request.pageSize,
                request.pageOffset,
                request.contentTypes.toIntArray().takeIf { it.isNotEmpty() },
                request.queryText?.toByteArray(Charsets.UTF_8),
                request.tags.map { it.toByteArray(Charsets.UTF_8) }.toTypedArray().takeIf { it.isNotEmpty() },
                request.excludedTags
                    .map { it.toByteArray(Charsets.UTF_8) }
                    .toTypedArray()
                    .takeIf { it.isNotEmpty() },
                request.createdAfter,
                request.createdBefore,
                request.language,
                request.tagGroups
                    .map { group -> group.map { tag -> tag.toByteArray(Charsets.UTF_8) }.toTypedArray() }
                    .toTypedArray()
                    .takeIf { groups -> groups.any { it.isNotEmpty() } },
            )
        check(handle > 0L) { "the native workshop search produced no handle" }
        return WorkshopPage(handle, comments = false)
    }

    /** Resolves one page of an author's published items, read through [WorkshopPage]. */
    @Synchronized
    fun workshopAuthorItems(request: WorkshopAuthorRequest): WorkshopPage {
        require(request.authorId > 0) { "a workshop author read needs a positive author" }
        require(request.pageSize > 0) { "a workshop author read needs a positive page size" }
        require(request.pageOffset >= 0) { "a workshop author read needs a non-negative offset" }
        val handle =
            NativeBindings.workshopAuthorItems(
                requireOpen(),
                request.authorId,
                request.pageSize,
                request.pageOffset,
                request.contentTypes.toIntArray().takeIf { it.isNotEmpty() },
            )
        check(handle > 0L) { "the native workshop author read produced no handle" }
        return WorkshopPage(handle, comments = false)
    }

    /** Resolves one page of the signed-in account's own items, read through [WorkshopPage]. */
    @Synchronized
    fun workshopPersonalItems(request: WorkshopPersonalRequest): WorkshopPage {
        require(request.accountId > 0) { "a workshop personal read needs a positive account" }
        require(request.list > 0) { "a workshop personal read needs a defined list ordinal" }
        require(request.pageSize > 0) { "a workshop personal read needs a positive page size" }
        require(request.pageOffset >= 0) { "a workshop personal read needs a non-negative offset" }
        require(request.appId >= 0L) { "a workshop personal read needs a non-negative app" }
        require(request.sort in WorkshopPersonalSort.DEFAULT..WorkshopPersonalSort.CREATED_DESC) { "undefined personal sort" }
        val handle =
            NativeBindings.workshopPersonalItems(
                requireOpen(),
                request.accountId,
                request.list,
                request.pageSize,
                request.pageOffset,
                request.appId,
                request.sort,
            )
        check(handle > 0L) { "the native workshop personal read produced no handle" }
        return WorkshopPage(handle, comments = false)
    }

    /**
     * Resolves one page of an item's comments, read through [WorkshopPage].
     *
     * A comment page answers the [WorkshopCommentField] space, where a summary page answers
     * [WorkshopItemField]; [WorkshopPage] routes each read to the page's own native call.
     */
    @Synchronized
    fun workshopComments(request: WorkshopCommentsRequest): WorkshopPage {
        require(request.itemId > 0) { "a workshop comments read needs a positive item" }
        require(request.sort > 0) { "a workshop comments read needs a defined sort ordinal" }
        require(request.pageSize > 0) { "a workshop comments read needs a positive page size" }
        require(request.pageOffset >= 0) { "a workshop comments read needs a non-negative offset" }
        val handle =
            NativeBindings.workshopComments(
                requireOpen(),
                request.itemId,
                request.sort,
                request.pageSize,
                request.pageOffset,
            )
        check(handle > 0L) { "the native workshop comments read produced no handle" }
        return WorkshopPage(handle, comments = true)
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
     * Resolves one content identity and lists the decoded manifest's files (ADR 0030).
     *
     * A host that must name one file inside a depot cannot read the manifest itself: it is decoded with the
     * Depot Key inside the SDK and its names may be encrypted on the wire. The list reports the paths exactly as
     * the manifest states them, so one can be handed straight to [openRangeStream].
     *
     * The engine must report [EngineCapability.RANGE_STREAM]; without a data plane the call throws rather than
     * answering with an empty list, because "this engine cannot read a manifest" is a different answer.
     */
    @Synchronized
    @JvmOverloads
    fun openManifestFiles(
        appId: Long,
        depotId: Long,
        manifestId: Long = 0L,
    ): ManifestFileList {
        require(appId > 0 && depotId > 0) { "a manifest file list needs a positive app and depot" }
        val handle = NativeBindings.manifestFilesOpen(requireOpen(), appId, depotId, manifestId)
        check(handle > 0L) { "the native manifest file list produced no handle" }
        return ManifestFileList(handle)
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
        chunkConcurrency: Int = 0,
    ): SteamDownloadTask {
        require(appId > 0 && depotId > 0) { "a download needs a positive app and depot" }
        require(chunkConcurrency >= 0) { "a download needs a non-negative chunk concurrency" }
        val relative = destination?.takeIf { it.isNotEmpty() }?.toByteArray(Charsets.UTF_8)
        val engine = requireOpen()
        // Kotlin tasks remain independently closeable and must report generation loss after this engine closes.
        // Native callers preserve legacy owner-scoped task lifetime unless they explicitly make the same opt-in.
        NativeBindings.engineRetainDownloadTasks(engine)
        return SteamDownloadTask(
            NativeBindings.downloadStart(
                engine,
                appId,
                depotId,
                manifestId,
                relative,
                chunkConcurrency,
            )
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

/** Stable append-only failure family returned by [DepotRangeStream.readAtEx]. */
enum class StreamReadFailure(val ordinalValue: Int) {
    NONE(0), CLOSED(1), CANCELLED(2), SESSION_GENERATION_LOST(3),
    CDN_CANDIDATES_EXHAUSTED(4), TRANSPORT_CONNECT(5), TRANSPORT_TLS(6),
    TRANSPORT_BODY(7), CONTENT_CORRUPTED(8), INVALID_RANGE(9), INTERNAL(10);

    companion object {
        internal fun fromOrdinal(value: Int): StreamReadFailure =
            entries.firstOrNull { it.ordinalValue == value } ?: INTERNAL
    }
}

/** Sanitized CDN provider family for stable telemetry and diagnostics. */
enum class CdnProvider(val ordinalValue: Int) {
    UNKNOWN(0), VALVE(1), STEAMCHINA(2), HUAWEI_CLOUD(3), BAISHAN_CLOUD(4),
    TENCENT_CLOUD(5), ALIBABA_CLOUD(6), NETEASE_CLOUD(7), CHINANETCENTER(8),
    FASTLY(9), EDGECAST(10), OTHER(11), SINA_CLOUD(12);

    companion object {
        internal fun fromOrdinal(value: Int): CdnProvider =
            entries.firstOrNull { it.ordinalValue == value } ?: UNKNOWN
    }
}

/**
 * A depot-backed range stream over one manifest file (ADR 0028).
 *
 * The read contract is the preview stream's: a caller-owned buffer, a position, and the bytes written. The
 * difference is where the bytes come from - the SDK's own authorized chunk source and read-through cache.
 */
class DepotRangeStream internal constructor(@Volatile private var nativeHandle: Long) : Closeable {
    data class BufferSnapshot(
        val position: Long,
        val targetBytes: Long,
        val prefetchOffset: Long,
        val prefetchBytes: Long,
        val generation: Long,
        val cachedBytes: Long,
        val cancelled: Boolean,
        val contiguousCachedBytes: Long = 0,
    )

    data class Telemetry(
        val fetchStarted: Long, val fetchCompleted: Long, val fetchFailed: Long,
        val deduplicated: Long, val foregroundWaits: Long, val staleCompletions: Long,
        val fetchMicros: Long, val queueMicros: Long, val lockMicros: Long, val decodeMicros: Long,
        val cacheHits: Long, val cacheMisses: Long, val cacheEvictions: Long,
        val foregroundFetchStarted: Long = 0, val foregroundFetchCompleted: Long = 0,
        val foregroundFetchFailed: Long = 0, val foregroundFetchMicros: Long = 0,
        val foregroundDecodeMicros: Long = 0,
        val cancelledRequests: Long = 0, val cancelledBytes: Long = 0,
        val foregroundReused: Long = 0,
    )

    data class ReadResult(
        val written: Int,
        val failure: StreamReadFailure,
        val generation: Long,
        val cdnProvider: CdnProvider,
    )

    /** Reads into [destination] and returns the bytes written; zero means EOF. */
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

    /** Returns the last successful CDN transport hostname, without scheme, port, path, credentials, or token. */
    @Synchronized
    fun currentCdnHost(): String? = NativeBindings.streamCurrentCdnHost(requireOpen())

    /** Atomically returns bytes written, typed failure, seek generation, and sanitized CDN provider. */
    @JvmOverloads
    fun readAtEx(
        position: Long,
        destination: ByteArray,
        offset: Int = 0,
        length: Int = destination.size - offset,
    ): ReadResult {
        require(position >= 0) { "position must not be negative" }
        require(offset >= 0 && length >= 0 && offset <= destination.size - length) {
            "offset and length must describe a valid destination range"
        }
        val values = NativeBindings.streamReadEx(requireOpen(), position, destination, offset, length)
        return ReadResult(
            written = values[0].toInt(),
            failure = StreamReadFailure.fromOrdinal(values[1].toInt()),
            generation = values[2],
            cdnProvider = CdnProvider.fromOrdinal(values[3].toInt()),
        )
    }

    /**
     * Updates bounded rolling prefetch using logical byte offsets. Map media time to bytes before calling.
     * This only publishes bounded speculative work and returns without waiting for network or decode.
     */
    @Synchronized
    fun updatePlaybackDemand(
        position: Long,
        bufferedBytes: Long,
        throughputBytesPerSecond: Long,
        bitrateBitsPerSecond: Long,
        rebuffered: Boolean = false,
    ) {
        require(position >= 0 && bufferedBytes >= 0 && throughputBytesPerSecond >= 0) {
            "stream demand byte values must not be negative"
        }
        require(bitrateBitsPerSecond > 0) { "stream demand bitrate must be positive" }
        NativeBindings.streamUpdateDemand(
            requireOpen(),
            position,
            bufferedBytes,
            throughputBytesPerSecond,
            bitrateBitsPerSecond,
            rebuffered,
        )
    }

    /** Advances the seek generation and interrupts old native reads without waiting for their monitor. */
    fun seek(position: Long): Long {
        require(position >= 0) { "position must not be negative" }
        return NativeBindings.streamSeek(requireOpen(), position)
    }

    @Synchronized
    fun bufferSnapshot(): BufferSnapshot {
        val values = NativeBindings.streamBufferSnapshot(requireOpen())
        return BufferSnapshot(
            position = values[0],
            targetBytes = values[1],
            prefetchOffset = values[2],
            prefetchBytes = values[3],
            generation = values[4],
            cachedBytes = values[5],
            cancelled = values[6] != 0L,
            contiguousCachedBytes = values[7],
        )
    }

    fun telemetry(): Telemetry {
        val v = NativeBindings.streamTelemetry(requireOpen())
        return Telemetry(
            v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11], v[12],
            v[13], v[14], v[15], v[16], v[17], v[18], v[19], v[20],
        )
    }

    /** Cancels only current prefetch demand; later reads and demand updates remain valid. */
    @Synchronized
    fun cancelPlaybackDemand() {
        NativeBindings.streamCancelDemand(requireOpen())
    }

    /** Cancels an in-flight transport without waiting for the synchronized read or speculative demand call. */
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
 * One decoded manifest's file list, held until [close] (ADR 0030).
 *
 * The rows are read one at a time and the paths are copied on request, so a host sees only what it asks for.
 * A row exists exactly when its index is inside [size]; anything else is the SDK's own argument failure rather
 * than a row that reads as empty.
 */
class ManifestFileList internal constructor(@Volatile private var nativeHandle: Long) : Closeable {
    /** One file of a decoded manifest. */
    data class ManifestFile(
        /** [STATE_PRESENT] for every row this release answers with. */
        val state: Int,
        /** The manifest's own file flags, the directory bit included. */
        val flags: Int,
        /** The decoded file's size in bytes. */
        val size: Long,
        /** How many chunks the file is made of. */
        val chunkCount: Int,
    )

    /** How many files the manifest describes. */
    @Synchronized
    fun size(): Int = NativeBindings.manifestFilesCount(requireOpen())

    /** Reads one file row by index. */
    @Synchronized
    fun file(index: Int): ManifestFile {
        val values = NativeBindings.manifestFileRead(requireOpen(), index)
        return ManifestFile(
            state = values[0].toInt(),
            flags = values[1].toInt(),
            size = values[2],
            chunkCount = values[3].toInt(),
        )
    }

    /**
     * Copies one file's manifest path.
     *
     * The path is what the manifest states, so it is exactly what [SteamContentEngine.openRangeStream] takes.
     */
    @Synchronized
    fun path(index: Int): String =
        NativeBindings.manifestFilePathCopy(requireOpen(), index)?.toString(Charsets.UTF_8).orEmpty()

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.manifestFilesRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long =
        nativeHandle.takeIf { it != 0L } ?: throw IllegalStateException("manifest file list is closed")

    companion object {
        /** The one reading this release publishes for a row's state. */
        const val STATE_PRESENT: Int = 0
    }
}

/**
 * A resolved Workshop item, held until [close] (ADR 0029).
 *
 * The item is read one field at a time rather than flattened into one wide value, so a field the provider
 * cannot answer keeps its own reading instead of becoming a zero. The copy ordinals [text] takes are a second
 * numbering the ABI fixes alongside the field ordinals [field] takes.
 */
class WorkshopResult internal constructor(@Volatile private var nativeHandle: Long) : Closeable {
    /** Reads one item field; [ordinal] is a [WorkshopItemField] value. */
    @Synchronized
    fun field(ordinal: Int): SteamContentEngine.WorkshopFieldValue {
        val values = NativeBindings.workshopResultField(requireOpen(), ordinal)
        return SteamContentEngine.WorkshopFieldValue(
            state = values[0].toInt(),
            source = values[1].toInt(),
            detail = values[2].toInt(),
            value = values[3],
            length = values[4],
        )
    }

    /**
     * Copies one text field; [ordinal] is a [WorkshopTextField] value.
     *
     * Returns null when the copy produced no bytes, which is the reading for a field that is absent or
     * unavailable. An empty present value also has no bytes, so [field] is what distinguishes the two through
     * the field's own state and length.
     */
    @Synchronized
    fun text(ordinal: Int): String? {
        val bytes = NativeBindings.workshopResultTextCopy(requireOpen(), ordinal) ?: return null
        return if (bytes.isEmpty()) null else bytes.toString(Charsets.UTF_8)
    }

    /**
     * The number of ordered children a resolved collection states (ADR 0033).
     *
     * The children are part of the same details response the item was resolved from, ordered by the response's
     * own `sortorder` ascending, so no second handle is opened to read them. An item that is not a collection,
     * or one whose response stated no children, reports zero.
     */
    @Synchronized
    fun childCount(): Int = NativeBindings.workshopResultChildCount(requireOpen())

    /**
     * Reads one child identity of this collection, in the order [childCount] bounds.
     *
     * An index outside that count is refused by the native layer rather than answered with a zero, and
     * [childCount] is what tells a caller how many are readable.
     */
    @Synchronized
    fun child(index: Int): Long {
        require(index >= 0) { "a workshop child index must not be negative" }
        return NativeBindings.workshopResultChildRead(requireOpen(), index)
    }

    /**
     * Copies one tag of this item; [tagIndex] indexes the list [field] reports through
     * [WorkshopItemField.TAG_COUNT].
     *
     * The tags are copied one at a time and are never joined into a delimiter string, so a caller that needs
     * one string joins the copies itself. Returns null when the copy produced no bytes, exactly as [text]
     * does, and an index outside the item's stated list is refused by the native layer.
     */
    @Synchronized
    fun tagText(tagIndex: Int): String? {
        require(tagIndex >= 0) { "a workshop tag index must not be negative" }
        val bytes = NativeBindings.workshopResultTagTextCopy(requireOpen(), tagIndex) ?: return null
        return if (bytes.isEmpty()) null else bytes.toString(Charsets.UTF_8)
    }

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.workshopResultRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long =
        nativeHandle.takeIf { it != 0L } ?: throw IllegalStateException("workshop result is closed")
}

/**
 * One engine's resolved player profiles, held until [close] (ADR 0032).
 *
 * The profiles are resolved once and read one field at a time rather than flattened into one wide value, so a
 * field the service did not state keeps its own reading instead of becoming an empty string. [field] reads a
 * [PlayerProfileField] ordinal; [text] copies the two text ordinals through the frame's two-pass rule.
 */
class PlayerProfiles internal constructor(@Volatile private var nativeHandle: Long) : Closeable {
    /** How many profiles the resolved set holds, which bounds the index of every read. */
    @Synchronized
    fun count(): Int = NativeBindings.playerProfilesCount(requireOpen())

    /**
     * Reads one field of the profile at [index]; [ordinal] is a [PlayerProfileField] value.
     *
     * [PlayerProfileField.ACCOUNT_ID] is scalar and reports the account in
     * [SteamContentEngine.PlayerFieldValue.value]; the two text ordinals report a byte length and are copied
     * with [text]. An index outside [count] and an ordinal this release does not define are refused by the
     * native layer.
     */
    @Synchronized
    fun field(index: Int, ordinal: Int): SteamContentEngine.PlayerFieldValue {
        val values = NativeBindings.playerProfileField(requireOpen(), index, ordinal)
        return SteamContentEngine.PlayerFieldValue(
            state = values[0],
            source = values[1],
            detail = values[2],
            value = values[3],
            length = values[4],
        )
    }

    /**
     * Copies one text field of the profile at [index]; [ordinal] is [PlayerProfileField.PERSONA_NAME] or
     * [PlayerProfileField.AVATAR_HASH].
     *
     * Returns null when the copy produced no bytes, which is the reading for a field the service did not
     * state. An empty present value also has no bytes, so [field] is what distinguishes the two through the
     * field's own state and length. The avatar is copied as its hash, never a URL.
     */
    @Synchronized
    fun text(index: Int, ordinal: Int): String? {
        val bytes = NativeBindings.playerProfileTextCopy(requireOpen(), index, ordinal) ?: return null
        return if (bytes.isEmpty()) null else bytes.toString(Charsets.UTF_8)
    }

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.playerProfilesRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long =
        nativeHandle.takeIf { it != 0L } ?: throw IllegalStateException("player profiles are closed")
}

/**
 * A resolved page of Workshop items, held until [close] (ADR 0029).
 *
 * A page holds either summaries or comments; the two item types have separate field spaces, so [field] and
 * [text] answer the space that belongs to the page's own kind. [size] and [state] report the response-level
 * readings both kinds share.
 */
class WorkshopPage internal constructor(
    @Volatile private var nativeHandle: Long,
    private val comments: Boolean,
) : Closeable {
    /** The page's item count, which bounds the index of every read. */
    @Synchronized
    fun size(): Int = NativeBindings.workshopPageSize(requireOpen())

    /** The page's own readings, including the item count. */
    @Synchronized
    fun state(): SteamContentEngine.WorkshopPageState {
        val handle = requireOpen()
        val count = NativeBindings.workshopPageSize(handle)
        val values = NativeBindings.workshopPageState(handle)
        return SteamContentEngine.WorkshopPageState(
            count = count,
            nextOffset = values[0].toInt(),
            total = values[1].toInt(),
            source = values[2].toInt(),
        )
    }

    /**
     * Reads one field of the item at [index].
     *
     * [ordinal] is a [WorkshopItemField] value on a summary page and a [WorkshopCommentField] value on a
     * comment page, matching the call that resolved the page.
     */
    @Synchronized
    fun field(index: Int, ordinal: Int): SteamContentEngine.WorkshopFieldValue {
        val handle = requireOpen()
        val values =
            if (comments) {
                NativeBindings.workshopPageCommentField(handle, index, ordinal)
            } else {
                NativeBindings.workshopPageField(handle, index, ordinal)
            }
        return SteamContentEngine.WorkshopFieldValue(
            state = values[0].toInt(),
            source = values[1].toInt(),
            detail = values[2].toInt(),
            value = values[3],
            length = values[4],
        )
    }

    /**
     * Copies one text field of the item at [index].
     *
     * [ordinal] is a [WorkshopTextField] value on a summary page and a [WorkshopCommentField] value on a
     * comment page; [WorkshopCommentField.BODY] is the only comment field that carries bytes. Returns null when
     * the copy produced no bytes, exactly as [WorkshopResult.text] does.
     */
    @Synchronized
    fun text(index: Int, ordinal: Int): String? {
        val handle = requireOpen()
        val bytes =
            if (comments) {
                NativeBindings.workshopPageCommentTextCopy(handle, index, ordinal)
            } else {
                NativeBindings.workshopPageTextCopy(handle, index, ordinal)
            } ?: return null
        return if (bytes.isEmpty()) null else bytes.toString(Charsets.UTF_8)
    }

    /**
     * Copies one tag of the item at [index]; [tagIndex] indexes that item's reported tag list (ADR 0033).
     *
     * This is the page half of [WorkshopResult.tagText] and follows the same rules: the tags are never joined
     * into one string, an item index outside the page is refused, and an index outside the item's stated tag
     * list is refused too. A comment page has no tags, so it is refused rather than answered from the wrong
     * numbering.
     */
    @Synchronized
    fun tagText(index: Int, tagIndex: Int): String? {
        require(!comments) { "a comment page has no tags" }
        require(index >= 0 && tagIndex >= 0) { "workshop page indices must not be negative" }
        val bytes = NativeBindings.workshopPageTagTextCopy(requireOpen(), index, tagIndex) ?: return null
        return if (bytes.isEmpty()) null else bytes.toString(Charsets.UTF_8)
    }

    @Synchronized
    override fun close() {
        if (nativeHandle != 0L) {
            NativeBindings.workshopPageRelease(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun requireOpen(): Long =
        nativeHandle.takeIf { it != 0L } ?: throw IllegalStateException("workshop page is closed")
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
        /** Monotonic for this task; unchanged status reads preserve the same value. */
        val revision: Long,
        /** Latest interval-derived network rate; zero until enough elapsed transfer time is observed. */
        val networkBytesPerSecond: Long,
        /** True after positive network-byte progress is first observed; monotonic for the task lifetime. */
        val firstContentReceived: Boolean,
    ) {
        internal companion object {
            fun fromNative(raw: LongArray): Status {
                require(raw.size >= 12) { "native task status is missing ABI minor 30 fields" }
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
                    revision = raw[9],
                    networkBytesPerSecond = raw[10],
                    firstContentReceived = raw[11] != 0L,
                )
            }
        }
    }

    data class Event(val kind: Int, val value: Long)

    /** Reads one status snapshot, draining the events published so far. */
    fun status(): Status {
        val raw = NativeBindings.taskGetStatus(requireOpen())
        return Status.fromNative(raw)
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

    /**
     * Requests cooperative cancellation and returns once native code accepts it.
     *
     * Acceptance is not settlement; observe a later [Status.revision] whose state is [TaskState.CANCELLED], or
     * poll [TaskEventKind.CANCELLED]. Repeating the request is harmless.
     */
    fun cancel() {
        NativeBindings.taskCancel(requireOpen())
    }

    /**
     * Asks the download to stop at its next durable chunk boundary.
     *
     * The call returns when native code accepts the request, not when it settles; the task reports a later
     * [Status.revision] with [TaskState.PAUSED] once the boundary is reached, and the durable journal is what
     * [resume] continues from.
     */
    fun pause() {
        NativeBindings.taskPause(requireOpen())
    }

    /**
     * Accepts clearing a pending pause or restarting a settled paused run over the same durable request.
     * Settlement is visible through a later [Status.revision] or [TaskEventKind.RESUMED]; terminal tasks refuse
     * this control instead of pretending to act.
     */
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

    /** What one host-scheduled maintenance step did; [step] is a [SessionMaintenanceStep]. */
    data class Maintenance(
        val step: Int,
        val replayableRequests: Long,
        val abandonedRequests: Long,
        val serviceResult: Int,
        val serviceResultPresent: Boolean,
    )

    /** What one host-scheduled drain found; [outcome] is a [SessionPumpOutcome]. */
    data class Pump(val outcome: Int, val messages: Int)

    /** What a reconnect abandoned or why it failed. [failureOrdinal] uses [SessionFailure]. */
    data class Reconnect(
        val replayableRequests: Long,
        val abandonedRequests: Long,
        val failureOrdinal: Long,
    ) {
        val succeeded: Boolean get() = failureOrdinal == SessionFailure.NONE
    }

    fun capabilities(): Capabilities {
        val raw = NativeBindings.sessionCapabilities(requireOpen())
        return Capabilities(raw[0], raw[1])
    }

    /** Returns the lifecycle state, or throws when the provider cannot report one. */
    fun state(): Int = NativeBindings.sessionState(requireOpen())

    /**
     * Returns the signed-in account's SteamID64, or 0 when no account is signed in.
     *
     * The value is an identifier, not a credential: it names the account the session is authorized as, which
     * is what an account-scoped Workshop call takes. Nothing else about the account crosses this call, and no
     * token is read or returned. A Steam id is never zero, so 0 means "nobody".
     */
    fun accountId(): Long = NativeBindings.sessionAccountId(requireOpen())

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

    /**
     * Performs one host-scheduled maintenance step.
     *
     * The SDK runs no background loop of its own, so this call is what keeps an established connection alive
     * and what recovers it once the peer has stopped answering. [autoReconnect] opts in to rebuilding the
     * session from the retained token after a timeout; without it the timeout is reported as
     * [SessionMaintenanceStep.TIMED_OUT] and the session still moves off `AUTHENTICATED`, with the change
     * arriving as a [SessionEventKind.STATE_CHANGED] event. A host that never calls this leaves an idle
     * connection to be closed by the peer.
     */
    fun maintain(autoReconnect: Boolean): Maintenance {
        val raw = NativeBindings.sessionMaintain(requireOpen(), autoReconnect)
        return Maintenance(
            step = raw[0].toInt(),
            replayableRequests = raw[1],
            abandonedRequests = raw[2],
            serviceResult = raw[3].toInt(),
            serviceResultPresent = raw[4] != 0L,
        )
    }

    /** Drains whatever the peer already sent. [Pump.outcome] is [SessionPumpOutcome.IDLE] for an idle link. */
    fun pump(): Pump {
        val raw = NativeBindings.sessionPump(requireOpen())
        return Pump(outcome = raw[0].toInt(), messages = raw[1].toInt())
    }

    /**
     * Re-establishes the session from the retained token. Nothing is re-sent automatically.
     *
     * A provider failure is returned as [Reconnect.failureOrdinal], using the same [SessionFailure] vocabulary
     * as [SessionEventKind.COMMAND_FAILED], so Android never parses diagnostic text to choose recovery.
     */
    fun reconnect(): Reconnect {
        val raw = NativeBindings.sessionReconnect(requireOpen())
        require(raw.size >= 3) { "native reconnect result is missing ABI minor 33 fields" }
        return Reconnect(
            replayableRequests = raw[0],
            abandonedRequests = raw[1],
            failureOrdinal = raw[2],
        )
    }

    /**
     * Every confirmation the pending logon challenge may be answered with, as a bitmask of
     * [SessionGuardChoice] bits; 0 means no challenge is pending.
     *
     * The set is the service's answer for this account, so a caller offers exactly these. The provider selects
     * one itself when it publishes the challenge; this is what lets the account holder pick another, such as
     * typing a code instead of approving in the mobile app.
     */
    fun guardChoices(): Long = NativeBindings.sessionGuardChoices(requireOpen())

    /**
     * Selects which of [guardChoices] this logon will use.
     *
     * The session publishes its challenge again with the selection, so a caller re-renders from what it asked
     * for. A choice the service did not offer is refused.
     */
    fun chooseGuard(choice: Int) {
        NativeBindings.sessionChooseGuard(requireOpen(), choice)
    }

    /**
     * Returns the refresh token this session retained after a logon, or null when it has none.
     *
     * A host persists this in its own encrypted store so a later start restores without a password. The value
     * is a secret: it is never logged, formatted, or kept by this binding, and the caller owns the copy it
     * receives. A session that has not logged on answers null rather than an empty array.
     */
    @Synchronized
    fun refreshToken(): ByteArray? = NativeBindings.sessionRefreshToken(requireOpen())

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
 * The library sets a bit only when the family is implemented *and* the provider or plane behind it is
 * installed on that engine, so [SESSION] and the families after it stay clear on an engine that does not
 * hold them. A host must negotiate with [SteamContentEngine.Info.supports] instead of assuming.
 */
object EngineCapability {
    const val TASK_HANDLES: Long = 1L shl 0
    const val PREVIEW_STREAM: Long = 1L shl 1
    const val SESSION: Long = 1L shl 2
    const val RESOLUTION: Long = 1L shl 3
    const val DOWNLOAD_CONTROL: Long = 1L shl 4
    const val RANGE_STREAM: Long = 1L shl 5
    const val WORKSHOP: Long = 1L shl 6

    /** Set only when a session-backed player plane is installed (ADR 0032). */
    const val PLAYER: Long = 1L shl 7
}

/**
 * One bit per Workshop operation, mirroring the C constants (ADR 0029).
 *
 * The ordinals are append-only and the same mask is used for what a provider advertises and what this ABI can
 * call, so a host gates on the intersection through
 * [SteamContentEngine.WorkshopCapabilities.providerSupports] and
 * [SteamContentEngine.WorkshopCapabilities.abiSupports].
 */
object WorkshopOperation {
    const val DETAILS: Long = 1L shl 0
    const val SEARCH: Long = 1L shl 1
    const val AUTHOR_ITEMS: Long = 1L shl 2
    const val PERSONAL_ITEMS: Long = 1L shl 3
    const val COMMENTS: Long = 1L shl 4
    const val SET_SUBSCRIBED: Long = 1L shl 5
    const val SET_FAVORITED: Long = 1L shl 6

    /**
     * Resolves one item to the content identity a download accepts (ADR 0026).
     *
     * The core's Workshop capability matrix has no matching entry, so this bit never appears in a provider
     * mask; it appears in `abi` and `known` because it is a call this release can make.
     */
    const val RESOLVE: Long = 1L shl 7

    /**
     * Writes one comment to a Workshop item's public thread (ADR 0033).
     *
     * The provider mask carries this one, because the installed provider either can write the thread or
     * cannot.
     */
    const val POST_COMMENT: Long = 1L shl 8
}

/**
 * The stage a Workshop item resolution stopped at, mirroring the C ordinals (ADR 0026).
 *
 * [RESOLVED] is zero and is not part of the mirrored run: zero is what an unwritten response holds, so a
 * stage of zero would not be a claim that a resolution happened. Every other number mirrors the core's
 * `ContentResolutionStage` in declaration order, one-based and contiguous and append-only.
 */
object WorkshopDetailsStatus {
    const val OK: Int = 0
    const val NOT_FOUND: Int = 1
    const val ACCESS_DENIED: Int = 2
    const val INVALID: Int = 3
    const val UNSUPPORTED: Int = 4
    const val TEMPORARILY_UNAVAILABLE: Int = 5
    const val INTERNAL: Int = 6
}

object WorkshopResolveStage {
    const val RESOLVED: Int = 0
    const val NOT_AUTHENTICATED: Int = 1
    const val PRODUCT_INFO: Int = 2
    const val MANIFEST_REQUEST_CODE: Int = 3
    const val CONTENT_SERVERS: Int = 4
    const val DEPOT_KEY: Int = 5
    const val MANIFEST_FETCH: Int = 6
    const val MANIFEST_DECODE: Int = 7
    const val WORKSHOP_DETAILS: Int = 8
    const val SESSION_UNAVAILABLE: Int = 9
    const val SESSION_GENERATION_LOST: Int = 13
    const val WORKSHOP_DEPOT: Int = 10
    const val MANIFEST_IDENTITY: Int = 11
    const val CLOSED: Int = 12
}

/** The three identity rows a resolution reports, in the order the response carries them. */
object WorkshopIdentityField {
    const val APP: Int = 1
    const val DEPOT: Int = 2
    const val MANIFEST: Int = 3
}


/** The presence state of a Workshop field, mirroring the C ordinals (ADR 0029). */
object WorkshopField {
    const val VALUE: Int = 1
    const val UNKNOWN: Int = 2
    const val UNSUPPORTED: Int = 3
    const val DENIED: Int = 4
}

/**
 * One resolved profile's field ordinals, one-based and append-only (ADR 0032).
 *
 * [ACCOUNT_ID] is a scalar carried in [SteamContentEngine.PlayerFieldValue.value]; the other two are text
 * fields, read through [PlayerProfiles.text].
 */
object PlayerProfileField {
    const val ACCOUNT_ID: Int = 1
    const val PERSONA_NAME: Int = 2
    const val AVATAR_HASH: Int = 3
}

/**
 * The presence state of one player profile field, mirroring the C ordinals (ADR 0032).
 *
 * The four states are the frame's own vocabulary and share [WorkshopField]'s numbers, so a host translates
 * nothing between the two families. `source` is the same [WorkshopSource] space and `detail` keeps the same
 * UNSUPPORTED/DENIED meaning.
 */
object PlayerField {
    const val VALUE: Int = 1
    const val UNKNOWN: Int = 2
    const val UNSUPPORTED: Int = 3
    const val DENIED: Int = 4
}

/** The logical source that reported a Workshop field or response. */
object WorkshopSource {
    const val NONE: Int = 0
    const val WEB_API: Int = 1
    const val COMMUNITY: Int = 2
    const val UNIFIED_MESSAGES: Int = 3
    const val SYNTHETIC: Int = 4
}

/** What a [WorkshopField.DENIED] field requires, carried as `detail`. */
object WorkshopAuthorization {
    const val NONE: Int = 0
    const val SIGNED_IN: Int = 1
    const val ACCOUNT_OWNER: Int = 2
    const val ITEM_AUTHOR: Int = 3
}

/** One resolved item's field ordinals, the rows of the ADR 0029 details table. */
object WorkshopItemField {
    const val ITEM: Int = 1
    const val APP: Int = 2
    const val CONTENT_TYPE: Int = 3
    const val TITLE: Int = 4
    const val AUTHOR: Int = 5
    const val PREVIEW_URL: Int = 6
    const val TAG_COUNT: Int = 7
    const val SUBSCRIPTIONS: Int = 8
    const val FAVOURITES: Int = 9
    const val UPDATED_AT: Int = 10
    const val DESCRIPTION: Int = 11
    const val CREATED_AT: Int = 12
    const val FILE_SIZE: Int = 13
    const val VISIBILITY: Int = 14
    const val SUBSCRIBED: Int = 15
    const val FAVOURITED: Int = 16

    /** The item's view count (ADR 0033), readable on a page row as well as on a result. */
    const val VIEWS: Int = 17

    /** The item's own published-content manifest identity, available only on a [WorkshopResult]. */
    const val CONTENT_MANIFEST: Int = 18
}

/** The text-copy ordinals, a second numbering the ADR fixes alongside [WorkshopItemField]. */
object WorkshopTextField {
    const val TITLE: Int = 1
    const val DESCRIPTION: Int = 2
    const val PREVIEW_URL: Int = 3
}

/** A comment's field ordinals; [BODY] is also the comment text-copy ordinal. */
object WorkshopCommentField {
    const val ID: Int = 1
    const val ITEM: Int = 2
    const val AUTHOR: Int = 3
    const val BODY: Int = 4
    const val CREATED_AT: Int = 5
    const val UPDATED_AT: Int = 6
}

/** How a browse or search response is ordered, append-only. */
object WorkshopSort {
    const val RELEVANCE: Int = 1
    const val MOST_RECENT: Int = 2
    const val LAST_UPDATED: Int = 3
    const val MOST_SUBSCRIBED: Int = 4
    const val MOST_FAVORITED: Int = 5
    const val MOST_POPULAR: Int = 6

    /** The ranking by total up-votes, and the two friends rankings (ADR 0033). */
    const val TOTAL_VOTES: Int = 7
    const val FRIENDS_FAVORITED: Int = 8
    const val FRIENDS_CREATED: Int = 9
}

/**
 * The trend window a browse or search request asks for.
 *
 * This release publishes the vocabulary but can only express [DEFAULT]; every other value is refused with a
 * typed failure rather than answered as a different query.
 */
object WorkshopTrendWindow {
    const val DEFAULT: Int = 0
    const val DAY: Int = 1
    const val WEEK: Int = 2
    const val MONTH: Int = 3
    const val YEAR: Int = 4
    const val ALL_TIME: Int = 5
}

/** Personal server ordering. Favorite relationship date currently returns Unsupported. */
object WorkshopPersonalSort {
    const val DEFAULT: Int = 0
    const val RELATIONSHIP_DATE_DESC: Int = 1
    const val TITLE_ASC: Int = 2
    const val UPDATED_DESC: Int = 3
    const val CREATED_DESC: Int = 4
}

/** The personal-content collection a personal-items request asks for, append-only. */
object WorkshopPersonalList {
    const val PUBLISHED: Int = 1
    const val SUBSCRIBED: Int = 2
    const val FAVORITED: Int = 3

}

/** The ordering a comments request asks for, a separate space from [WorkshopSort]. */
object WorkshopCommentSort {
    const val OLDEST_FIRST: Int = 1
    const val NEWEST_FIRST: Int = 2
}

/** What kind of Workshop content an item is, in the same numbering a content-type filter and read share. */
object WorkshopContentType {
    const val ITEM: Int = 1
    const val COLLECTION: Int = 2
    const val ARTWORK: Int = 3
    const val VIDEO: Int = 4
    const val SCREENSHOT: Int = 5
    const val GUIDE: Int = 6
    const val INTEGRATED_GUIDE: Int = 7
    const val CONTROLLER_BINDING: Int = 8
    const val GAME_MANAGED_ITEM: Int = 9
}

/** An item's visibility, as a field read reports it. */
object WorkshopVisibility {
    const val ANY: Int = 1
    const val PUBLIC: Int = 2
    const val FRIENDS_ONLY: Int = 3
    const val PRIVATE: Int = 4
    const val UNLISTED: Int = 5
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

/** What one host-scheduled maintenance step did, mirroring the C constants. */
object SessionMaintenanceStep {
    const val IDLE: Int = 0
    const val HEARTBEAT_SENT: Int = 1
    const val TIMED_OUT: Int = 2
    const val RECONNECTED: Int = 3
    const val SESSION_ENDED: Int = 4
}

/** What one host-scheduled drain found, mirroring the C constants. */
object SessionPumpOutcome {
    const val IDLE: Int = 0
    const val READ: Int = 1
}

/**
 * How a pending logon challenge may be confirmed, mirroring the C constants.
 *
 * These are genuinely different flows: [EMAIL_CODE] is a code Steam emailed, [DEVICE_CODE] is a code from the
 * Steam Guard mobile authenticator, and [DEVICE_CONFIRMATION] is an approval tapped in the Steam mobile app.
 * A host offers whichever of them the service allows for the account.
 */
object SessionGuardChoice {
    const val EMAIL_CODE: Int = 1
    const val DEVICE_CODE: Int = 2
    const val DEVICE_CONFIRMATION: Int = 3

    const val EMAIL_CODE_BIT: Long = 1L shl 0
    const val DEVICE_CODE_BIT: Long = 1L shl 1
    const val DEVICE_CONFIRMATION_BIT: Long = 1L shl 2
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
    const val PREPARATION_RESOLUTION_STARTED: Int = 19
    const val PREPARATION_MANIFEST_REQUEST_CODE_READY: Int = 20
    const val PREPARATION_CONTENT_SERVERS_READY: Int = 21
    const val PREPARATION_DEPOT_KEY_READY: Int = 22
    const val PREPARATION_CDN_TOKENS_READY: Int = 23
    const val PREPARATION_MANIFEST_FETCHED: Int = 24
    const val PREPARATION_MANIFEST_DECODED: Int = 25
    const val PREPARATION_EXECUTION_ADMITTED: Int = 26
    const val PREPARATION_RESUME_SCAN_COMPLETED: Int = 27
    const val PREPARATION_FIRST_NETWORK_RECEIVED: Int = 28
    const val PREPARATION_FIRST_WRITE_COMPLETED: Int = 29
    const val PREPARATION_FIRST_CHECKPOINT_COMPLETED: Int = 30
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
    const val CDN_REFUSED: Long = 8
    /** No manifest/network/chunk progress arrived before the SDK's outer task deadline. */
    const val NO_PROGRESS: Long = 9
    /** A cooperative pause/cancel was accepted but the provider did not settle within its grace. */
    const val ABORT_TIMEOUT: Long = 10
    /** The session generation that admitted the task was closed or replaced. */
    const val SESSION_GENERATION_LOST: Long = 11
    const val CONTENT_DIRECTORY_UNAVAILABLE: Long = 12
    const val MANIFEST_TRANSPORT_UNAVAILABLE: Long = 13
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
    /** The protocol adapter failed; the host may need to rebuild the engine/session route. */
    const val PROTOCOL_ADAPTER: Long = 8
    /** Steam explicitly rate-limited the operation; the host must preserve stored credentials. */
    const val RATE_LIMITED: Long = 9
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
    /** Hard ceiling applied before JNI allocates the decoded byte array. */
    const val MAX_DECODED_CHUNK_BYTES: Int = 256 * 1024 * 1024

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
        require(uncompressedLength in 0..MAX_DECODED_CHUNK_BYTES) {
            "uncompressedLength exceeds the chunk decode limit"
        }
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
    @JvmSynthetic external fun engineRetainDownloadTasks(handle: Long)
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
    @JvmSynthetic external fun workshopPostComment(
        engine: Long,
        itemId: Long,
        ownerId: Long,
        text: ByteArray,
    )
    @JvmSynthetic external fun workshopDetails(engine: Long, itemId: Long): Long
    @JvmSynthetic external fun workshopDetailsMany(engine: Long, itemIds: LongArray): LongArray
    @JvmSynthetic external fun workshopDetailsManyInApp(engine: Long, itemIds: LongArray, appId: Long): LongArray
    @JvmSynthetic external fun workshopDetailsInApp(engine: Long, itemId: Long, appId: Long): Long
    @JvmSynthetic external fun workshopResolve(
        engine: Long,
        itemId: Long,
        appId: Long,
        contentManifestId: Long,
    ): LongArray
    @JvmSynthetic external fun workshopResultField(result: Long, fieldOrdinal: Int): LongArray
    @JvmSynthetic external fun workshopResultTextCopy(result: Long, fieldOrdinal: Int): ByteArray?
    @JvmSynthetic external fun workshopResultChildCount(result: Long): Int
    @JvmSynthetic external fun workshopResultChildRead(result: Long, index: Int): Long
    @JvmSynthetic external fun workshopResultTagTextCopy(result: Long, tagIndex: Int): ByteArray?
    @JvmSynthetic external fun workshopResultRelease(result: Long)
    @JvmSynthetic external fun workshopSearch(
        engine: Long,
        appId: Long,
        sort: Int,
        trendWindow: Int,
        pageSize: Int,
        pageOffset: Int,
        contentTypes: IntArray?,
        queryText: ByteArray?,
        tags: Array<ByteArray>?,
        excludedTags: Array<ByteArray>?,
        createdAfter: Long,
        createdBefore: Long,
        language: Int,
        tagGroups: Array<Array<ByteArray>>?,
    ): Long
    @JvmSynthetic external fun workshopAuthorItems(
        engine: Long,
        authorId: Long,
        pageSize: Int,
        pageOffset: Int,
        contentTypes: IntArray?,
    ): Long
    @JvmSynthetic external fun workshopPersonalItems(
        engine: Long,
        accountId: Long,
        list: Int,
        pageSize: Int,
        pageOffset: Int,
        appId: Long,
        sort: Int,
    ): Long
    @JvmSynthetic external fun workshopComments(
        engine: Long,
        itemId: Long,
        sort: Int,
        pageSize: Int,
        pageOffset: Int,
    ): Long
    @JvmSynthetic external fun workshopPageSize(page: Long): Int
    @JvmSynthetic external fun workshopPageState(page: Long): LongArray
    @JvmSynthetic external fun workshopPageField(page: Long, index: Int, fieldOrdinal: Int): LongArray
    @JvmSynthetic external fun workshopPageTextCopy(page: Long, index: Int, fieldOrdinal: Int): ByteArray?
    @JvmSynthetic external fun workshopPageTagTextCopy(page: Long, index: Int, tagIndex: Int): ByteArray?
    @JvmSynthetic external fun workshopPageCommentField(page: Long, index: Int, fieldOrdinal: Int): LongArray
    @JvmSynthetic external fun workshopPageCommentTextCopy(page: Long, index: Int, fieldOrdinal: Int): ByteArray?
    @JvmSynthetic external fun workshopPageRelease(page: Long)
    @JvmSynthetic external fun playerProfilesOpen(engine: Long, accountIds: LongArray): Long
    @JvmSynthetic external fun playerProfilesCount(handle: Long): Int
    @JvmSynthetic external fun playerProfileField(handle: Long, index: Int, ordinal: Int): LongArray
    @JvmSynthetic external fun playerProfileTextCopy(handle: Long, index: Int, ordinal: Int): ByteArray?
    @JvmSynthetic external fun playerProfilesRelease(handle: Long)
    @JvmSynthetic external fun playerPlaytime(engine: Long, appId: Long): LongArray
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
    @JvmSynthetic external fun streamReadEx(handle: Long, position: Long, destination: ByteArray, offset: Int, length: Int): LongArray
    @JvmSynthetic external fun streamCurrentCdnHost(handle: Long): String?
    @JvmSynthetic external fun streamUpdateDemand(
        handle: Long,
        position: Long,
        bufferedBytes: Long,
        throughputBytesPerSecond: Long,
        bitrateBitsPerSecond: Long,
        rebuffered: Boolean,
    )
    @JvmSynthetic external fun streamSeek(handle: Long, position: Long): Long
    @JvmSynthetic external fun streamBufferSnapshot(handle: Long): LongArray
    @JvmSynthetic external fun streamTelemetry(handle: Long): LongArray
    @JvmSynthetic external fun streamCancelDemand(handle: Long)
    @JvmSynthetic external fun streamCancel(handle: Long)
    @JvmSynthetic external fun streamRelease(handle: Long)
    @JvmSynthetic external fun manifestFilesOpen(
        engine: Long,
        appId: Long,
        depotId: Long,
        manifestId: Long,
    ): Long
    @JvmSynthetic external fun manifestFilesCount(list: Long): Int
    @JvmSynthetic external fun manifestFileRead(list: Long, index: Int): LongArray
    @JvmSynthetic external fun manifestFilePathCopy(list: Long, index: Int): ByteArray?
    @JvmSynthetic external fun manifestFilesRelease(list: Long)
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
        deviceSeed: ByteArray?,
        cdnProxyAuthorization: ByteArray?,
    ): Long
    @JvmSynthetic external fun downloadStart(
        engine: Long,
        appId: Long,
        depotId: Long,
        manifestId: Long,
        destination: ByteArray?,
        chunkConcurrency: Int,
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
    @JvmSynthetic external fun sessionAccountId(session: Long): Long
    @JvmSynthetic external fun sessionPollEvent(session: Long, timeoutMs: Int): LongArray?
    @JvmSynthetic external fun sessionChallenge(session: Long): LongArray?
    @JvmSynthetic external fun sessionChallengeText(session: Long, field: Int): ByteArray?
    @JvmSynthetic external fun sessionBeginAnonymousLogon(session: Long)
    @JvmSynthetic external fun sessionBeginAccountLogon(session: Long, accountName: ByteArray, password: ByteArray)
    @JvmSynthetic external fun sessionRespondToChallenge(session: Long, challengeId: ByteArray, answer: ByteArray)
    @JvmSynthetic external fun sessionRestore(session: Long, accountName: ByteArray, token: ByteArray)
    @JvmSynthetic external fun sessionLogout(session: Long)
    @JvmSynthetic external fun sessionMaintain(session: Long, autoReconnect: Boolean): LongArray
    @JvmSynthetic external fun sessionPump(session: Long): LongArray
    @JvmSynthetic external fun sessionReconnect(session: Long): LongArray
    @JvmSynthetic external fun sessionGuardChoices(session: Long): Long
    @JvmSynthetic external fun sessionChooseGuard(session: Long, choice: Int)
    @JvmSynthetic external fun sessionRefreshToken(session: Long): ByteArray?
    @JvmSynthetic external fun sessionLastError(session: Long): ByteArray?
    @JvmSynthetic external fun sessionRelease(session: Long)
    @JvmSynthetic external fun chunkDecode(
        encrypted: ByteArray,
        key: ByteArray,
        expectedChecksum: Int,
        uncompressedLength: Int,
    ): ByteArray
}
