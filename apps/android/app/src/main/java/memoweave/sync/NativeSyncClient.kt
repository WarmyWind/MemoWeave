package memoweave.sync

import android.content.Context
import android.os.SystemClock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.cache.AudioCache
import memoweave.capture.CaptureState
import memoweave.contracts.*
import memoweave.syncwire.*
import java.io.IOException
import java.util.Base64
import java.util.UUID

@Serializable
data class PairedHost(val endpoint: String, val certificate: String, val fingerprint: String, val primaryDeviceId: String? = null)

enum class KbSyncModeKind {
    NONE,
    DELTA_NOT_MODIFIED,
    DELTA_INCREMENTAL,
    FULL_SNAPSHOT,
}

data class PhoneSyncStatus(
    val paired: Boolean = false,
    val busy: Boolean = false,
    val pairing: Boolean = false,
    val connected: Boolean = false,
    val text: String = "尚未配对电脑",
    val pairingFingerprint: String? = null,
    val workError: String? = null,
    val timelineError: String? = null,
    val lastSuccessElapsedMs: Long? = null,
    val lastSyncFailed: Boolean = false,
    val lastSyncClock: String? = null,
    val lastKbSyncMode: KbSyncModeKind = KbSyncModeKind.NONE,
)

object PhoneSyncView {
    private val mutable = MutableStateFlow(PhoneSyncStatus())
    val state = mutable.asStateFlow()

    @Synchronized
    fun update(change: (PhoneSyncStatus) -> PhoneSyncStatus) {
        mutable.value = change(mutable.value)
    }
}

/** One authenticated exchange; WorkManager may schedule another. No upload before control application/ACK. */
class NativeSyncClient(
    private val context: Context,
    private val onSocket: (AutoCloseable) -> Unit = {},
    private val current: () -> Boolean = { true },
) {
    private val json = Json { classDiscriminator = "kind"; ignoreUnknownKeys = false }
    private val prefs = context.getSharedPreferences("paired-host", Context.MODE_PRIVATE)
    private val cache by lazy { AudioCache(context) }
    private val ledger by lazy { ReceiptLedger(context) }
    private val workStore by lazy { PhoneWorkStore(context) }
    private val mobileWorkStore by lazy { MobileWorkStore(context) }
    private val timelineStore by lazy { PhoneTimelineStore(context) }
    private val codec = SyncWireCodec(context.assets.open("sync/messages.schema.json").bufferedReader().use { it.readText() })

    private data class ApprovedPairing(val previous: PairedHost?, val previousControls: LocalControls)

    fun paired(): PairedHost? = prefs.getString("host", null)?.let { json.decodeFromString(it) }

    private fun save(host: PairedHost) {
        check(prefs.edit().putString("host", json.encodeToString(host)).commit())
    }

    private fun clearPairedHost() {
        check(prefs.edit().remove("host").commit())
    }

    fun updatePairedEndpoint(newEndpoint: String): PairedHost? {
        val currentHost = paired() ?: return null
        SyncWireTransport.parseLanSocketAddress(newEndpoint)
        if (currentHost.endpoint == newEndpoint) return currentHost
        val updated = currentHost.copy(endpoint = newEndpoint)
        save(updated)
        return updated
    }

    fun tryRelocatePairedHostOnLan(timeoutMs: Long = 1800L, force: Boolean = false): DiscoveredDesktop? {
        val currentHost = paired() ?: return null
        val expectedId = currentHost.primaryDeviceId?.takeIf { it.isNotBlank() } ?: return null
        val now = SystemClock.elapsedRealtime()
        if (!force && now - lastAutoRelocateElapsedMs < AUTO_RELOCATE_COOLDOWN_MS) return null
        lastAutoRelocateElapsedMs = now
        val found = LanDesktopDiscovery.discoverDesktopOnLan(
            expectedDeviceId = expectedId,
            timeoutMs = timeoutMs,
            context = context,
            lastKnownEndpoint = currentHost.endpoint,
        ) ?: return null
        if (supportsKbDeltaFeature(found.features)) {
            deltaUnsupportedFingerprints.remove(currentHost.fingerprint)
        }
        val relocation = LanDesktopDiscovery.applyEndpointRelocation(currentHost, found)
        if (!relocation.matched) return null
        if (relocation.changed) {
            runCatching {
                SyncWireTransport.parseLanSocketAddress(relocation.host.endpoint)
                save(relocation.host)
            }.onFailure { return null }
        }
        return found
    }

    fun pair(
        code: String,
        uploadDuringPair: Boolean = true,
        showDeviceFingerprint: (String) -> Unit = {},
    ): PairedHost {
        val trimmed = code.trim()
        SyncWireTransport.tryParsePinnedShortCodePairing(trimmed)?.let { pinned ->
            return pairWithParsed(pinned, uploadDuringPair = uploadDuringPair, showDeviceFingerprint = showDeviceFingerprint)
        }
        if (SyncWireTransport.isSixDigitPairingCode(trimmed)) {
            return pairWithShortCode(trimmed, uploadDuringPair = uploadDuringPair, showDeviceFingerprint = showDeviceFingerprint)
        }
        return pairWithParsed(parsePairingCode(trimmed), uploadDuringPair = uploadDuringPair, showDeviceFingerprint = showDeviceFingerprint)
    }

    fun pairWithShortCode(
        rawCode: String,
        timeoutMs: Long = 2400L,
        uploadDuringPair: Boolean = true,
        showDeviceFingerprint: (String) -> Unit = {},
    ): PairedHost {
        val sixDigits = SyncWireTransport.normalizeSixDigitCode(rawCode)
            ?: throw IllegalArgumentException("请输入 6 位数字同步码")
        check(current())
        val discovered = LanDesktopDiscovery.discoverPairingDesktopsOnLan(
            context = context,
            timeoutMs = timeoutMs,
        )
        check(current())
        val parsed = SyncWireTransport.resolveShortCodePairTarget(sixDigits, discovered)
        return pairWithParsed(parsed, uploadDuringPair = uploadDuringPair, showDeviceFingerprint = showDeviceFingerprint)
    }

    private fun pairWithParsed(
        parsed: Companion.ParsedPairPayload,
        uploadDuringPair: Boolean = true,
        showDeviceFingerprint: (String) -> Unit,
    ): PairedHost {
        val host = parsed.host
        val keys = DeviceKeys.identity()
        val previous = paired()
        val previousControls = PhoneControls.current(context)
        check(current())
        showDeviceFingerprint(PinnedChannel.fingerprint(PinnedChannel.publicBytes(keys)))
        val needsFollowUp = PinnedChannel.connect(
            SyncWireTransport.parseLanSocketAddress(host.endpoint),
            parsed.cert,
            host.fingerprint,
            PhoneIds.device(context),
            keys,
            parsed.token,
            onSocket,
        ).use { channel ->
            check(current())
            exchange(
                channel,
                host,
                controlOnly = !uploadDuringPair,
                approvedPairing = ApprovedPairing(previous, previousControls),
                syncCompanion = uploadDuringPair,
            )
        }
        if (needsFollowUp && current()) {
            if (uploadDuringPair) {
                syncOnce(syncCompanion = true)
            } else {
                refreshControls()
            }
        }
        val pairedHost = requireNotNull(paired())
        deltaUnsupportedFingerprints.remove(pairedHost.fingerprint)
        return pairedHost
    }

    companion object {
        private const val AUTO_RELOCATE_COOLDOWN_MS = 10_000L
        @Volatile
        private var lastAutoRelocateElapsedMs = -AUTO_RELOCATE_COOLDOWN_MS
        private val deltaUnsupportedFingerprints = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

        internal fun isDeltaProtocolRejection(error: Throwable): Boolean =
            error is java.io.EOFException ||
                error is IllegalArgumentException ||
                error is IllegalStateException

        internal fun markHostDeltaUnsupported(fingerprint: String) {
            deltaUnsupportedFingerprints.add(fingerprint)
        }

        internal fun clearHostDeltaUnsupported(fingerprint: String) {
            deltaUnsupportedFingerprints.remove(fingerprint)
        }

        internal fun isHostDeltaUnsupported(fingerprint: String): Boolean =
            deltaUnsupportedFingerprints.contains(fingerprint)

        internal fun executeSmartDeltaWithFallback(
            hostFingerprint: String,
            runDelta: () -> KbDeltaApplyOutcome,
            runLegacyFull: () -> Unit,
        ): KbDeltaApplyOutcome {
            if (isHostDeltaUnsupported(hostFingerprint)) {
                runLegacyFull()
                return KbDeltaApplyOutcome.APPLIED_FULL
            }
            return try {
                runDelta()
            } catch (err: Exception) {
                if (!isDeltaProtocolRejection(err)) throw err
                // Only mark the host delta-unsupported AFTER legacy v1 fallback succeeds.
                // A transient Wi-Fi drop or Desktop sleep throws EOFException on BOTH paths
                // and must NEVER permanently downgrade a delta-capable Desktop.
                runLegacyFull()
                markHostDeltaUnsupported(hostFingerprint)
                KbDeltaApplyOutcome.APPLIED_FULL
            }
        }

        data class ParsedPairPayload(val host: PairedHost, val cert: ByteArray, val token: String)

        internal fun shouldClearSpeakerClaimsAfterPair(
            previousPrimaryDeviceId: String?,
            newPrimaryDeviceId: String?,
        ): Boolean {
            val prev = previousPrimaryDeviceId?.trim()?.takeIf { it.isNotEmpty() } ?: return false
            val next = newPrimaryDeviceId?.trim()?.takeIf { it.isNotEmpty() } ?: return false
            return prev != next
        }

        internal inline fun <T> runApprovedPairingTransaction(
            previousHost: PairedHost?,
            onBindPrimaryOccurred: () -> Boolean,
            resolvedNewPrimary: () -> String?,
            restoreHost: (PairedHost?) -> Unit,
            restoreControls: () -> Unit,
            restoreLedger: () -> Unit = {},
            clearSpeakerClaimsOnHostSwitch: () -> Unit,
            block: () -> T,
        ): T {
            var committed = false
            return try {
                val result = block()
                committed = true
                if (shouldClearSpeakerClaimsAfterPair(previousHost?.primaryDeviceId, resolvedNewPrimary())) {
                    clearSpeakerClaimsOnHostSwitch()
                }
                result
            } catch (err: Throwable) {
                if (!committed && onBindPrimaryOccurred()) {
                    try {
                        restoreHost(previousHost)
                    } catch (rollbackErr: Throwable) {
                        err.addSuppressed(rollbackErr)
                    }
                    try {
                        restoreControls()
                    } catch (rollbackErr: Throwable) {
                        err.addSuppressed(rollbackErr)
                    }
                    try {
                        restoreLedger()
                    } catch (rollbackErr: Throwable) {
                        err.addSuppressed(rollbackErr)
                    }
                }
                throw err
            }
        }

        fun parsePairingCode(rawInput: String): ParsedPairPayload =
            SyncWireTransport.parsePairingCode(rawInput)

        fun validatePairingCode(rawInput: String): String? =
            SyncWireTransport.validatePairingCode(rawInput)

        fun isSixDigitPairingCode(rawInput: String): Boolean =
            SyncWireTransport.isSixDigitPairingCode(rawInput)

        fun normalizeSixDigitCode(rawInput: String): String? =
            SyncWireTransport.normalizeSixDigitCode(rawInput)
    }

    fun syncOnce(syncCompanion: Boolean = false) = syncUntilCurrent(syncCompanion = syncCompanion)

    fun refreshWork(sources: List<SourceRef>) = syncUntilCurrent(sources = sources)

    fun refreshTimeline(day: TimelineDay) = syncUntilCurrent(day = day)

    fun sendMobileChat(sessionId: String, message: String, referenceDate: String?): SyncBody.MobileChatReply {
        val req = CompanionRequest.Chat(sessionId, message, referenceDate)
        syncUntilCurrent(companion = req)
        return requireNotNull(req.reply)
    }

    fun syncMobileDrafts(drafts: List<MobileDraftItem>): SyncBody.MobileDraftSyncAck {
        val req = CompanionRequest.DraftSync(drafts)
        syncUntilCurrent(companion = req)
        return requireNotNull(req.ack)
    }

    fun refreshMobileWork(): SyncBody.MobileWorkSnapshot {
        val req = CompanionRequest.WorkSnapshotQuery()
        syncUntilCurrent(companion = req)
        return requireNotNull(req.snapshot)
    }

    fun queryMobileKb(
        month: String? = null,
        date: String? = null,
        query: String? = null,
        archiveMode: String? = "all",
    ): SyncBody.MobileKbSnapshot {
        val req = CompanionRequest.KbQuery(month, date, query, archiveMode)
        syncUntilCurrent(companion = req)
        return requireNotNull(req.snapshot)
    }

    /**
     * Negotiates `mobile-kb-delta-v1` (NotModified / Delta / Full with canonical SHA-256 ETag)
     * and falls back transparently to legacy v1 `MobileKbQuery` when paired with an older Desktop.
     * Self-heals automatically with a full fetch if local baseline ETag verification ever mismatches.
     */
    fun queryMobileKbSmart(
        month: String? = null,
        date: String? = null,
        query: String? = null,
        archiveMode: String? = "all",
    ): KbDeltaApplyOutcome {
        val host = requireNotNull(paired())
        return executeSmartDeltaWithFallback(
            hostFingerprint = host.fingerprint,
            runDelta = {
                val kbStore = MobileKbRepository.get(context)
                val scopeKey = buildKbDeltaScopeKey(month, date, query, archiveMode)
                val (knownEtag, knownCursor) = kbStore.deltaSyncHintForScope(scopeKey)
                val req = CompanionRequest.KbDeltaQuery(
                    month = month,
                    date = date,
                    query = query,
                    archiveMode = archiveMode,
                    knownEtag = knownEtag,
                    knownCursor = knownCursor,
                )
                syncUntilCurrent(companion = req)
                val outcome = req.outcome ?: KbDeltaApplyOutcome.ETAG_MISMATCH
                if (outcome == KbDeltaApplyOutcome.ETAG_MISMATCH) {
                    // Self-heal once with a clean full delta request (knownEtag = null).
                    val fullReq = CompanionRequest.KbDeltaQuery(
                        month = month,
                        date = date,
                        query = query,
                        archiveMode = archiveMode,
                        knownEtag = null,
                        knownCursor = null,
                    )
                    syncUntilCurrent(companion = fullReq)
                    fullReq.outcome ?: KbDeltaApplyOutcome.APPLIED_FULL
                } else {
                    outcome
                }
            },
            runLegacyFull = {
                queryMobileKb(month = month, date = date, query = query, archiveMode = archiveMode)
            },
        )
    }

    fun mutateMobileKb(
        op: String,
        payloadJson: String,
        mutationId: String? = null,
    ): SyncBody.MobileKbMutateAck {
        val req = CompanionRequest.KbMutate(op, payloadJson, mutationId)
        syncUntilCurrent(companion = req)
        return requireNotNull(req.ack)
    }

    fun queryMobileSchedule(): MobileScheduleSnapshotWire {
        val req = CompanionRequest.ScheduleQuery()
        syncUntilCurrent(companion = req)
        return requireNotNull(req.snapshot)
    }

    fun queryMobileHotwords(): MobileHotwordsSnapshotWire {
        val req = CompanionRequest.HotwordsQuery()
        syncUntilCurrent(companion = req)
        return requireNotNull(req.snapshot)
    }

    fun mutateMobileHotwords(mutate: MobileHotwordsMutateWire): MobileHotwordsSnapshotWire {
        val req = CompanionRequest.HotwordsMutate(mutate)
        syncUntilCurrent(companion = req)
        return requireNotNull(req.snapshot)
    }

    fun sendMobileSpeakerClaim(claim: MobileSpeakerClaimWire): MobileSpeakerClaimAckWire {
        val req = CompanionRequest.SpeakerClaim(claim)
        syncUntilCurrent(companion = req)
        return requireNotNull(req.ack)
    }

    fun syncMobileHotwords(): MobileHotwordsSnapshotWire {
        val state = memoweave.capture.HotwordRepository.get(context).current()
        return if (state.dirty) {
            val mutate = MobileHotwordsMutateWire(
                request_id = UUID.randomUUID().toString(),
                hotword_correction_enabled = state.hotwordCorrectionEnabled,
                hotword_use_kb_names = state.hotwordUseKbNames,
                hotword_fuzzy_pinyin = state.hotwordFuzzyPinyin,
                hotwords = state.hotwords,
                client_updated_at_ms = maxOf(state.updatedAtMs, System.currentTimeMillis()),
            )
            mutateMobileHotwords(mutate)
        } else {
            queryMobileHotwords()
        }
    }

    internal fun refreshControls() = synchronize(controlOnly = true)

    private fun syncUntilCurrent(
        sources: List<SourceRef>? = null,
        day: TimelineDay? = null,
        syncCompanion: Boolean = false,
        companion: CompanionRequest? = null,
    ) {
        if (!synchronize(controlOnly = false, workSources = sources, day = day, syncCompanion = syncCompanion, companion = companion)) return
        val deadline = SystemClock.elapsedRealtime() + 15_000
        while (SystemClock.elapsedRealtime() < deadline && current()) {
            if (!synchronize(controlOnly = false, workSources = sources, day = day, syncCompanion = syncCompanion, companion = companion)) return
        }
        throw java.net.SocketTimeoutException("Pending phone cleanup needs another control exchange")
    }

    private fun synchronize(
        controlOnly: Boolean,
        workSources: List<SourceRef>? = null,
        day: TimelineDay? = null,
        syncCompanion: Boolean = false,
        companion: CompanionRequest? = null,
    ): Boolean {
        val initialHost = requireNotNull(paired())
        val cert = Base64.getUrlDecoder().decode(initialHost.certificate)
        fun openAndExchange(target: PairedHost): Boolean =
            PinnedChannel.connect(
                SyncWireTransport.parseLanSocketAddress(target.endpoint),
                cert,
                target.fingerprint,
                PhoneIds.device(context),
                DeviceKeys.identity(),
                null,
                onSocket,
            ).use { channel ->
                check(current())
                exchange(channel, target, controlOnly, workSources, day, syncCompanion = syncCompanion, companion = companion)
            }
        return try {
            openAndExchange(initialHost)
        } catch (err: IOException) {
            if (!current() || !SyncWireTransport.isRelocatableConnectError(err) || initialHost.primaryDeviceId.isNullOrBlank()) throw err
            val found = tryRelocatePairedHostOnLan(timeoutMs = 1800L, force = false) ?: throw err
            val updated = paired() ?: throw err
            if (updated.endpoint == initialHost.endpoint && found.endpoint == initialHost.endpoint) throw err
            openAndExchange(updated)
        }
    }

    // True when a purge-bearing connection applied its controls and needs a fresh snapshot.
    private fun exchange(
        channel: PinnedChannel,
        initialHost: PairedHost,
        controlOnly: Boolean = false,
        workSources: List<SourceRef>? = null,
        day: TimelineDay? = null,
        approvedPairing: ApprovedPairing? = null,
        syncCompanion: Boolean = false,
        companion: CompanionRequest? = null,
    ): Boolean {
        if (SyncCompanionRpc.shouldAnnounceControlCheck(controlOnly, companion)) {
            PhoneSyncView.update { it.copy(paired = true, connected = true, text = "已连接，正在核对控制") }
        }
        val device = PhoneIds.device(context)
        val boot = PhoneIds.boot(context)
        val session = UUID.randomUUID().toString()
        var boundHost = initialHost
        var onBindPrimaryRan = false
        var boundPrimaryId: String? = null
        var previousLedgerSnapshot = if (approvedPairing != null) ledger.snapshot() else null

        val transport = SyncSessionTransport(
            channel = channel,
            codec = codec,
            deviceId = device,
            bootId = boot,
            sessionId = session,
            current = current,
            initialHost = initialHost,
            onBindPrimary = { primaryDeviceId ->
                val previousPrimary = if (approvedPairing != null) {
                    approvedPairing.previous?.primaryDeviceId
                } else {
                    boundHost.primaryDeviceId
                }
                val switchingPrimary = shouldClearSpeakerClaimsAfterPair(previousPrimary, primaryDeviceId)
                val firstBind = !onBindPrimaryRan
                onBindPrimaryRan = true
                boundPrimaryId = primaryDeviceId
                if (approvedPairing != null) {
                    workStore.clear()
                    mobileWorkStore.clear()
                    timelineStore.clear()
                    MobileKbRepository.get(context).resetForDesktopProfile(null)
                    memoweave.ui.chat.MobileChatRepository.get(context).resetForDesktopProfile(null)
                    memoweave.capture.CaptureService.stopFromRemote(context)
                    if (firstBind) {
                        previousLedgerSnapshot = ledger.snapshot()
                    }
                } else if (switchingPrimary) {
                    MobileKbRepository.get(context).resetForDesktopProfile(null)
                    memoweave.ui.chat.MobileChatRepository.get(context).clearConversationForProfileSwitch(null)
                }
                PhoneControls.bindPrimary(context, primaryDeviceId, previousPrimary, approvedPairing != null)
                ledger.bindPrimary(
                    primary = primaryDeviceId,
                    previousPairedPrimary = previousPrimary,
                    presentClips = { cache.committedIds() },
                    previousHostFingerprint = approvedPairing?.previous?.fingerprint,
                    newHostFingerprint = boundHost.fingerprint,
                    approvedPairing = approvedPairing != null,
                )
                if (approvedPairing != null || switchingPrimary) {
                    memoweave.capture.PerceptionScheduleRepository.get(context).resetSyncBaseline()
                    memoweave.capture.HotwordRepository.get(context).resetSyncBaseline()
                }
                if (approvedPairing == null && switchingPrimary) {
                    memoweave.capture.SpeakerClaimRepository.get(context).clearAll()
                }
                if (approvedPairing != null || boundHost.primaryDeviceId == null || boundHost.primaryDeviceId != primaryDeviceId) {
                    boundHost = boundHost.copy(primaryDeviceId = primaryDeviceId)
                    save(boundHost)
                }
                boundHost
            },
        )

        val certificate = java.security.KeyStore.getInstance("AndroidKeyStore")
            .apply { load(null) }
            .getCertificate("memoweave.device.ed25519.v1")
            .encoded
        val advertised = if (approvedPairing != null) {
            INITIAL_CONTROL_VERSION
        } else {
            PhoneControls.current(context).version
        }

        var applied: ControlVersion? = null
        var handshakeClock: ClockEstimate? = null
        fun applyControl(body: SyncBody.ControlSnapshot, acknowledge: Boolean = true): Boolean {
            val previousHash = PhoneControls.current(context).snapshotHash
            val ack = try {
                PhoneControls.apply(
                    context,
                    body,
                    ManifestCodec.snapshotHash(body),
                    handshakeClock,
                    requireNotNull(transport.host.primaryDeviceId),
                ) { operation ->
                    cache.purge(operation.sources)
                    if (operation.scope == PurgeScope.ALL_ARTIFACTS) ledger.purge(operation.sources)
                    runCatching {
                        memoweave.capture.OfflineDraftRepository.get(context)
                            .supersedeBySourceIds(operation.sources.map { "${it.device_id}:${it.stream_id}:${it.sequence}" })
                    }
                }
            } finally {
                if (PhoneControls.current(context).snapshotHash != previousHash) {
                    workStore.controlsChanged()
                    timelineStore.clear()
                }
            }
            if (acknowledge) {
                val cacheReceipts = if (transport.supportsCacheReceipts) buildList {
                    if (workStore.verifyCurrentCache()) add(TASK_CACHE_RECEIPT)
                    if (timelineStore.verifyCurrentCache()) add(TIMELINE_CACHE_RECEIPT)
                } else {
                    emptyList()
                }
                transport.send(ack, cacheReceipts)
            }
            applied = body.control
            val cleanup = body.purges.isNotEmpty()
            if (!controlOnly || cleanup) {
                CaptureState.update { it.copy(savedOnPhone = cache.committedCount(), cacheBytes = cache.bytesUsed()) }
                ledger.refresh()
            }
            if (!controlOnly && cleanup) {
                PhoneSyncView.update { it.copy(connected = false, text = "已应用清理要求，正在重新核对控制") }
            }
            return cleanup
        }

        val cleanup = if (approvedPairing != null) {
            runApprovedPairingTransaction(
                previousHost = approvedPairing.previous,
                onBindPrimaryOccurred = { onBindPrimaryRan },
                resolvedNewPrimary = { boundPrimaryId ?: transport.host.primaryDeviceId },
                restoreHost = { prev -> if (prev != null) save(prev) else clearPairedHost() },
                restoreControls = { PhoneControls.restoreAfterFailedPairing(context, approvedPairing.previousControls) },
                restoreLedger = { previousLedgerSnapshot?.let { ledger.restore(it) } },
                clearSpeakerClaimsOnHostSwitch = { memoweave.capture.SpeakerClaimRepository.get(context).clearAll() },
            ) {
                val handshake = transport.performHandshakeAndClockSync(certificate, advertised)
                handshakeClock = handshake.clock
                applyControl(handshake.snapshot, true)
            }
        } else {
            val handshake = transport.performHandshakeAndClockSync(certificate, advertised)
            handshakeClock = handshake.clock
            applyControl(handshake.snapshot, true)
        }
        if (controlOnly || cleanup) {
            if (!cleanup) {
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    )
                }
            }
            return cleanup
        }

        val kbStore = MobileKbRepository.get(context)
        val chatStoreRef = memoweave.ui.chat.MobileChatRepository.get(context)
        fun onDesktopProfileChanged(newProfileId: String) {
            chatStoreRef.resetForDesktopProfile(newProfileId)
            mobileWorkStore.clear()
            timelineStore.clear()
            workStore.clear()
            memoweave.capture.PerceptionScheduleRepository.get(context).resetSyncBaseline()
            memoweave.capture.HotwordRepository.get(context).resetSyncBaseline()
            memoweave.capture.SpeakerClaimRepository.get(context).clearAll()
        }

        if (companion != null) {
            return SyncCompanionRpc.execute(
                context = context,
                transport = transport,
                codec = codec,
                mobileWorkStore = mobileWorkStore,
                kbStore = kbStore,
                companion = companion,
                applyControl = ::applyControl,
                onDesktopProfileChanged = ::onDesktopProfileChanged,
            )
        }

        if (day != null) {
            return SyncUploadSession.fetchTimelineDay(
                context = context,
                transport = transport,
                ledger = ledger,
                timelineStore = timelineStore,
                day = day,
                appliedControl = { applied },
                applyControl = ::applyControl,
            )
        }

        if (workSources != null) {
            if (SyncUploadSession.refreshPendingReceipts(context, transport, ledger, { applied }, ::applyControl)) return true
            return SyncUploadSession.fetchWorkSnapshot(
                context = context,
                transport = transport,
                ledger = ledger,
                workStore = workStore,
                requested = workSources,
                status = "没有可核对的已整理片段",
                manual = true,
                appliedControl = { applied },
                applyControl = ::applyControl,
            )
        }

        return SyncUploadSession.uploadCachedAudioAndSyncDrafts(
            context = context,
            transport = transport,
            cache = cache,
            ledger = ledger,
            workStore = workStore,
            kbStore = kbStore,
            syncCompanion = syncCompanion,
            appliedControl = { applied },
            applyControl = ::applyControl,
            onDesktopProfileChanged = ::onDesktopProfileChanged,
        )
    }
}
