package memoweave.sync

import android.content.Context
import android.os.SystemClock
import memoweave.contracts.*
import memoweave.syncwire.*
import java.time.Instant
import java.util.UUID

internal sealed class CompanionRequest {
    data class Chat(
        val sessionId: String,
        val message: String,
        val referenceDate: String?,
        var reply: SyncBody.MobileChatReply? = null,
    ) : CompanionRequest()

    data class DraftSync(
        val drafts: List<MobileDraftItem>,
        var ack: SyncBody.MobileDraftSyncAck? = null,
    ) : CompanionRequest()

    data class WorkSnapshotQuery(
        var snapshot: SyncBody.MobileWorkSnapshot? = null,
    ) : CompanionRequest()

    data class KbQuery(
        val month: String?,
        val date: String?,
        val query: String?,
        val archiveMode: String?,
        var snapshot: SyncBody.MobileKbSnapshot? = null,
    ) : CompanionRequest()

    data class KbDeltaQuery(
        val month: String?,
        val date: String?,
        val query: String?,
        val archiveMode: String?,
        val knownEtag: String?,
        val knownCursor: Long?,
        var delta: MobileKbDeltaSnapshotWire? = null,
        var outcome: KbDeltaApplyOutcome? = null,
    ) : CompanionRequest()

    data class KbMutate(
        val op: String,
        val payloadJson: String,
        val mutationId: String? = null,
        var ack: SyncBody.MobileKbMutateAck? = null,
    ) : CompanionRequest()

    data class ScheduleQuery(
        var snapshot: MobileScheduleSnapshotWire? = null,
    ) : CompanionRequest()

    data class HotwordsQuery(
        var snapshot: MobileHotwordsSnapshotWire? = null,
    ) : CompanionRequest()

    data class HotwordsMutate(
        val mutate: MobileHotwordsMutateWire,
        var snapshot: MobileHotwordsSnapshotWire? = null,
    ) : CompanionRequest()

    data class SpeakerClaim(
        val claim: MobileSpeakerClaimWire,
        var ack: MobileSpeakerClaimAckWire? = null,
    ) : CompanionRequest()
}

internal object SyncCompanionRpc {
    fun shouldAnnounceControlCheck(controlOnly: Boolean, companion: CompanionRequest?): Boolean =
        !controlOnly &&
            companion !is CompanionRequest.Chat &&
            companion !is CompanionRequest.ScheduleQuery &&
            companion !is CompanionRequest.HotwordsQuery &&
            companion !is CompanionRequest.HotwordsMutate &&
            companion !is CompanionRequest.SpeakerClaim

    fun execute(
        context: Context,
        transport: SyncSessionTransport,
        codec: SyncWireCodec,
        mobileWorkStore: MobileWorkStore,
        kbStore: FileMobileKbStore,
        companion: CompanionRequest,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
        onDesktopProfileChanged: (String) -> Unit,
    ): Boolean = when (companion) {
        is CompanionRequest.Chat -> executeChat(transport, companion, applyControl)
        is CompanionRequest.DraftSync -> executeDraftSync(context, transport, kbStore, companion, applyControl, onDesktopProfileChanged)
        is CompanionRequest.WorkSnapshotQuery -> executeWorkSnapshotQuery(transport, mobileWorkStore, companion, applyControl)
        is CompanionRequest.KbQuery -> executeKbQuery(context, transport, kbStore, companion, applyControl, onDesktopProfileChanged)
        is CompanionRequest.KbDeltaQuery -> executeKbDeltaQuery(context, transport, codec, kbStore, companion, applyControl, onDesktopProfileChanged)
        is CompanionRequest.KbMutate -> executeKbMutate(transport, kbStore, companion, applyControl, onDesktopProfileChanged)
        is CompanionRequest.ScheduleQuery -> executeScheduleQuery(context, transport, codec, companion, applyControl)
        is CompanionRequest.HotwordsQuery, is CompanionRequest.HotwordsMutate ->
            executeHotwords(context, transport, codec, companion, applyControl)
        is CompanionRequest.SpeakerClaim -> executeSpeakerClaim(context, transport, codec, companion, applyControl)
    }

    private fun executeChat(
        transport: SyncSessionTransport,
        companion: CompanionRequest.Chat,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        val reqId = UUID.randomUUID().toString()
        transport.setReadTimeout(55_000)
        transport.send(
            SyncBody.MobileChatSend(
                message = companion.message,
                reference_date = companion.referenceDate,
                request_id = reqId,
                session_id = companion.sessionId,
            ),
        )
        return when (val reply = transport.receive().body) {
            is SyncBody.ControlSnapshot -> {
                applyControl(reply, false)
                true
            }
            is SyncBody.MobileChatReply -> {
                transport.checkCurrent()
                require(reply.request_id == reqId)
                companion.reply = reply
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    )
                }
                false
            }
            else -> error("unexpected mobile chat response")
        }
    }

    private fun executeDraftSync(
        context: Context,
        transport: SyncSessionTransport,
        kbStore: FileMobileKbStore,
        companion: CompanionRequest.DraftSync,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
        onDesktopProfileChanged: (String) -> Unit,
    ): Boolean {
        val reqId = UUID.randomUUID().toString()
        val chatStoreRef = memoweave.ui.chat.MobileChatRepository.get(context)
        transport.send(SyncBody.MobileDraftSync(drafts = companion.drafts, request_id = reqId))
        return when (val reply = transport.receive().body) {
            is SyncBody.ControlSnapshot -> {
                applyControl(reply, false)
                true
            }
            is SyncBody.MobileDraftSyncAck -> {
                transport.checkCurrent()
                require(reply.request_id == reqId)
                companion.ack = reply
                reply.profile_id?.let { pid ->
                    kbStore.observeProfileId(pid) { _, newId -> onDesktopProfileChanged(newId) }
                }
                chatStoreRef.markDraftsSynced(
                    syncedIds = reply.synced_ids,
                    recentSessions = reply.recent_sessions,
                    syncedAtIso = reply.synced_at.utc,
                    profileId = reply.profile_id,
                )
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                        text = if (reply.synced_ids.isNotEmpty()) {
                            "已同步 ${reply.synced_ids.size} 条备忘到电脑"
                        } else {
                            "已同步电脑最近对话"
                        },
                    )
                }
                false
            }
            else -> error("unexpected mobile draft sync response")
        }
    }

    private fun executeWorkSnapshotQuery(
        transport: SyncSessionTransport,
        mobileWorkStore: MobileWorkStore,
        companion: CompanionRequest.WorkSnapshotQuery,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        val reqId = UUID.randomUUID().toString()
        transport.send(SyncBody.MobileWorkQuery(request_id = reqId))
        return when (val reply = transport.receive().body) {
            is SyncBody.ControlSnapshot -> {
                applyControl(reply, false)
                true
            }
            is SyncBody.MobileWorkSnapshot -> {
                transport.checkCurrent()
                require(reply.request_id == reqId)
                companion.snapshot = reply
                mobileWorkStore.save(transport.host, reply)
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        workError = null,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                        text = if (reply.owner_ready) "已核对电脑待办" else "已核对电脑状态，待办需在电脑完成前置设置",
                    )
                }
                false
            }
            else -> error("unexpected mobile work response")
        }
    }

    private fun executeKbQuery(
        context: Context,
        transport: SyncSessionTransport,
        kbStore: FileMobileKbStore,
        companion: CompanionRequest.KbQuery,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
        onDesktopProfileChanged: (String) -> Unit,
    ): Boolean {
        val reqId = UUID.randomUUID().toString()
        transport.send(
            SyncBody.MobileKbQuery(
                archive_mode = companion.archiveMode,
                date = companion.date,
                month = companion.month,
                query = companion.query,
                request_id = reqId,
            ),
        )
        return when (val reply = transport.receive().body) {
            is SyncBody.ControlSnapshot -> {
                applyControl(reply, false)
                true
            }
            is SyncBody.MobileKbSnapshot -> {
                transport.checkCurrent()
                require(reply.request_id == reqId)
                companion.snapshot = reply
                val data = MobileKbSnapshotData(
                    active_dates = reply.active_dates,
                    archived_count = reply.archived_count,
                    duplicate_suggestions_count = reply.duplicate_suggestions_count,
                    edges = reply.edges,
                    nodes = reply.nodes,
                    profile_id = reply.profile_id,
                    timeline_entries = reply.timeline_entries,
                )
                val scopeKey = buildKbDeltaScopeKey(
                    month = companion.month,
                    date = companion.date,
                    query = companion.query,
                    archiveMode = companion.archiveMode,
                )
                kbStore.applyServerSnapshot(data, reply.as_of.utc, scopeKey = scopeKey) { _, newId ->
                    onDesktopProfileChanged(newId)
                }
                runCatching {
                    memoweave.capture.OfflineDraftRepository.get(context)
                        .supersedeFromDesktopTranscripts(desktopTimelineItems = reply.timeline_entries)
                }
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        timelineError = null,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                        lastKbSyncMode = KbSyncModeKind.FULL_SNAPSHOT,
                        text = "已同步电脑知识库与时间线",
                    )
                }
                false
            }
            else -> error("unexpected mobile kb response")
        }
    }

    private fun executeKbDeltaQuery(
        context: Context,
        transport: SyncSessionTransport,
        codec: SyncWireCodec,
        kbStore: FileMobileKbStore,
        companion: CompanionRequest.KbDeltaQuery,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
        onDesktopProfileChanged: (String) -> Unit,
    ): Boolean {
        val reqId = UUID.randomUUID().toString()
        val features = SyncWireTransport.featuresWithExtra(MOBILE_KB_DELTA_FEATURE)
        val wireQuery = MobileKbDeltaQueryWire(
            request_id = reqId,
            month = companion.month,
            date = companion.date,
            query = companion.query,
            archive_mode = companion.archiveMode,
            known_etag = companion.knownEtag,
            known_cursor = companion.knownCursor,
        )
        val encoded = codec.encodeMobileKbDeltaQuery(
            deviceId = transport.deviceId,
            messageId = UUID.randomUUID().toString(),
            sessionId = transport.sessionId,
            query = wireQuery,
            features = features,
        )
        transport.sendRawEncoded(encoded)
        val decoded = codec.decodeKbDeltaOrMessage(transport.receiveRawText())
        return when (decoded) {
            is DecodedKbDeltaMessage.Envelope -> {
                transport.verifyEnvelopeHeader(decoded.message.session_id, decoded.message.device_id)
                when (val reply = decoded.message.body) {
                    is SyncBody.ControlSnapshot -> {
                        applyControl(reply, false)
                        true
                    }
                    else -> error("unexpected mobile kb delta response")
                }
            }
            is DecodedKbDeltaMessage.DeltaSnapshot -> {
                transport.verifyEnvelopeHeader(decoded.sessionId, decoded.deviceId)
                val reply = decoded.snapshot
                require(reply.request_id == reqId)
                companion.delta = reply
                val scopeKey = buildKbDeltaScopeKey(
                    month = companion.month,
                    date = companion.date,
                    query = companion.query,
                    archiveMode = companion.archiveMode,
                )
                val outcome = kbStore.applyServerDelta(
                    delta = reply,
                    scopeKey = scopeKey,
                    asOfIso = reply.as_of.utc,
                ) { _, newId ->
                    onDesktopProfileChanged(newId)
                }
                companion.outcome = outcome
                if (outcome != KbDeltaApplyOutcome.ETAG_MISMATCH) {
                    if (reply.upserted_timeline.isNotEmpty()) {
                        runCatching {
                            memoweave.capture.OfflineDraftRepository.get(context)
                                .supersedeFromDesktopTranscripts(desktopTimelineItems = reply.upserted_timeline)
                        }
                    }
                    val syncMode = when (outcome) {
                        KbDeltaApplyOutcome.APPLIED_NOT_MODIFIED -> KbSyncModeKind.DELTA_NOT_MODIFIED
                        KbDeltaApplyOutcome.APPLIED_DELTA -> KbSyncModeKind.DELTA_INCREMENTAL
                        else -> KbSyncModeKind.FULL_SNAPSHOT
                    }
                    PhoneSyncView.update {
                        it.copy(
                            paired = true,
                            connected = false,
                            timelineError = null,
                            lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                            lastSyncFailed = false,
                            lastSyncClock = SyncWireTransport.clockNowHHmm(),
                            lastKbSyncMode = syncMode,
                            text = if (outcome == KbDeltaApplyOutcome.APPLIED_NOT_MODIFIED) {
                                "知识库已是最新状态"
                            } else {
                                "已增量同步电脑知识库与时间线"
                            },
                        )
                    }
                }
                false
            }
        }
    }

    private fun executeKbMutate(
        transport: SyncSessionTransport,
        kbStore: FileMobileKbStore,
        companion: CompanionRequest.KbMutate,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
        onDesktopProfileChanged: (String) -> Unit,
    ): Boolean {
        // Carry deterministic mutationId as wire request_id so retries preserve an idempotency key.
        val reqId = resolveClientMutationRequestId(companion.mutationId)
        transport.setReadTimeout(30_000)
        transport.send(
            SyncBody.MobileKbMutate(
                op = companion.op,
                payload_json = companion.payloadJson,
                request_id = reqId,
            ),
        )
        return when (val reply = transport.receive().body) {
            is SyncBody.ControlSnapshot -> {
                applyControl(reply, false)
                true
            }
            is SyncBody.MobileKbMutateAck -> {
                transport.checkCurrent()
                require(reply.request_id == reqId)
                companion.ack = reply
                kbStore.reconcileMutationAck(
                    mutationId = companion.mutationId,
                    ackOk = reply.ok,
                    createdItemId = reply.item_id,
                    snapshot = reply.snapshot,
                    asOfIso = Instant.now().toString(),
                    errorSummary = reply.summary,
                ) { _, newId ->
                    onDesktopProfileChanged(newId)
                }
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                        text = reply.summary.ifBlank { "已完成知识库同步" },
                    )
                }
                false
            }
            else -> error("unexpected mobile kb mutate response")
        }
    }

    private fun executeScheduleQuery(
        context: Context,
        transport: SyncSessionTransport,
        codec: SyncWireCodec,
        companion: CompanionRequest.ScheduleQuery,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        val reqId = UUID.randomUUID().toString()
        val features = SyncWireTransport.featuresWithExtra(MOBILE_SCHEDULE_FEATURE)
        val encoded = codec.encodeMobileScheduleQuery(
            transport.deviceId,
            UUID.randomUUID().toString(),
            transport.sessionId,
            reqId,
            features,
        )
        transport.sendRawEncoded(encoded)
        val decoded = codec.decodeScheduleOrMessage(transport.receiveRawText())
        return when (decoded) {
            is DecodedScheduleMessage.Envelope -> {
                transport.verifyEnvelopeHeader(decoded.message.session_id, decoded.message.device_id)
                when (val reply = decoded.message.body) {
                    is SyncBody.ControlSnapshot -> {
                        applyControl(reply, false)
                        true
                    }
                    else -> error("unexpected mobile schedule response")
                }
            }
            is DecodedScheduleMessage.ScheduleSnapshot -> {
                transport.verifyEnvelopeHeader(decoded.sessionId, decoded.deviceId)
                val reply = decoded.snapshot
                require(reply.request_id == reqId)
                companion.snapshot = reply
                val mapped = memoweave.capture.DesktopScheduleSnapshot(
                    scheduleEnabled = reply.schedule_enabled,
                    snoozeUntilMs = reply.snooze_until_ms,
                    schedules = reply.schedules.map { r ->
                        memoweave.capture.PerceptionScheduleRule(
                            id = r.id,
                            label = r.label,
                            enabled = r.enabled,
                            daysOfWeek = r.days_of_week,
                            startHm = r.start_hm,
                            endHm = r.end_hm,
                            scope = r.scope,
                        )
                    },
                    revision = reply.revision,
                    updatedAtMs = reply.updated_at_ms,
                )
                if (memoweave.capture.PerceptionScheduleRepository.get(context).applyDesktopSnapshot(mapped)) {
                    memoweave.capture.CaptureService.notifyScheduleChanged()
                }
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    )
                }
                false
            }
        }
    }

    private fun executeHotwords(
        context: Context,
        transport: SyncSessionTransport,
        codec: SyncWireCodec,
        companion: CompanionRequest,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        val features = SyncWireTransport.featuresWithExtra(MOBILE_HOTWORDS_FEATURE)
        val isMutate = companion is CompanionRequest.HotwordsMutate
        val reqId = if (companion is CompanionRequest.HotwordsMutate) {
            companion.mutate.request_id
        } else {
            UUID.randomUUID().toString()
        }
        val encoded = if (companion is CompanionRequest.HotwordsMutate) {
            codec.encodeMobileHotwordsMutate(
                transport.deviceId,
                UUID.randomUUID().toString(),
                transport.sessionId,
                companion.mutate,
                features,
            )
        } else {
            codec.encodeMobileHotwordsQuery(
                transport.deviceId,
                UUID.randomUUID().toString(),
                transport.sessionId,
                reqId,
                features,
            )
        }
        transport.sendRawEncoded(encoded)
        val decoded = codec.decodeHotwordsOrMessage(transport.receiveRawText())
        return when (decoded) {
            is DecodedHotwordsMessage.Envelope -> {
                transport.verifyEnvelopeHeader(decoded.message.session_id, decoded.message.device_id)
                when (val reply = decoded.message.body) {
                    is SyncBody.ControlSnapshot -> {
                        applyControl(reply, false)
                        true
                    }
                    else -> error("unexpected mobile hotwords response")
                }
            }
            is DecodedHotwordsMessage.HotwordsSnapshot -> {
                transport.verifyEnvelopeHeader(decoded.sessionId, decoded.deviceId)
                val reply = decoded.snapshot
                require(reply.request_id == reqId)
                if (companion is CompanionRequest.HotwordsMutate) companion.snapshot = reply
                if (companion is CompanionRequest.HotwordsQuery) companion.snapshot = reply
                memoweave.capture.HotwordRepository.get(context).applyRemoteSnapshot(
                    snapshot = memoweave.capture.RemoteHotwordsSnapshot(
                        hotwordCorrectionEnabled = reply.hotword_correction_enabled,
                        hotwordUseKbNames = reply.hotword_use_kb_names,
                        hotwordFuzzyPinyin = reply.hotword_fuzzy_pinyin,
                        hotwords = reply.hotwords,
                        kbTermCount = reply.kb_term_count,
                        revision = reply.revision,
                        updatedAtMs = reply.updated_at_ms,
                    ),
                    fromMutationPush = isMutate,
                )
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    )
                }
                false
            }
        }
    }

    private fun executeSpeakerClaim(
        context: Context,
        transport: SyncSessionTransport,
        codec: SyncWireCodec,
        companion: CompanionRequest.SpeakerClaim,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        val features = SyncWireTransport.featuresWithExtra(MOBILE_SPEAKER_CLAIM_FEATURE)
        val encoded = codec.encodeMobileSpeakerClaim(
            deviceId = transport.deviceId,
            messageId = UUID.randomUUID().toString(),
            sessionId = transport.sessionId,
            claim = companion.claim,
            features = features,
        )
        transport.sendRawEncoded(encoded)
        val decoded = codec.decodeSpeakerClaimOrMessage(transport.receiveRawText())
        return when (decoded) {
            is DecodedSpeakerClaimMessage.Envelope -> {
                transport.verifyEnvelopeHeader(decoded.message.session_id, decoded.message.device_id)
                when (val reply = decoded.message.body) {
                    is SyncBody.ControlSnapshot -> {
                        applyControl(reply, false)
                        true
                    }
                    else -> error("unexpected mobile speaker claim response")
                }
            }
            is DecodedSpeakerClaimMessage.ClaimAck -> {
                transport.verifyEnvelopeHeader(decoded.sessionId, decoded.deviceId)
                val ack = decoded.ack
                require(ack.request_id == companion.claim.request_id)
                companion.ack = ack
                memoweave.capture.SpeakerClaimRepository.get(context)
                    .applyAck(companion.claim.source_id, companion.claim.request_id, ack)
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    )
                }
                false
            }
        }
    }
}
