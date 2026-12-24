package memoweave.sync

import android.content.Context
import android.os.SystemClock
import memoweave.cache.AudioCache
import memoweave.contracts.*
import memoweave.syncwire.*
import java.io.IOException
import java.time.Instant
import java.time.ZoneId
import java.util.UUID

internal object SyncUploadSession {
    fun formatUploadSummaryStatus(
        awaitingStorage: Int,
        syncedItems: Int,
        foreignCount: Int,
        ledgerPending: Boolean,
        syncedDraftCount: Int,
    ): String {
        val draftNote = if (syncedDraftCount > 0) "，已同步 $syncedDraftCount 条手机备忘" else ""
        return when {
            awaitingStorage > 0 -> "本次同步已结束，仍有 $awaitingStorage 段未取得电脑保存回执$draftNote"
            syncedItems == 0 && foreignCount > 0 ->
                "已核对控制状态；本机有 $foreignCount 段原电脑录音仅保留在本机，新录制片段将自动同步$draftNote"
            ledgerPending -> "已上传到电脑，等待电脑完成转写整理回执$draftNote"
            else -> "本次同步已完成，电脑整理状态已更新$draftNote"
        }
    }

    fun refreshPendingReceipts(
        context: Context,
        transport: SyncSessionTransport,
        ledger: ReceiptLedger,
        appliedControl: () -> ControlVersion?,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        val foreign = ledger.foreignLocalIds()
        for (row in ledger.rows()) {
            val known = row.storageReceipt ?: continue
            val manifest = row.manifest ?: continue
            if (row.processedSeq != null || row.localId in foreign) continue
            if (!PhoneControls.allowsSource(context, row.source)) continue
            var attempts = 0
            while (attempts++ < 4 && appliedControl() == PhoneControls.current(context).version) {
                transport.send(SyncBody.Manifest(manifest = manifest, known_storage_receipt = known))
                when (val response = transport.receive().body) {
                    is SyncBody.ControlSnapshot -> {
                        if (applyControl(response, true)) return true
                        continue
                    }
                    is SyncBody.Receipt -> {
                        require(response.receipt.source == row.source && response.receipt.manifest_sha256 == row.manifestHash)
                        ledger.apply(response.receipt)
                        break
                    }
                    else -> break
                }
            }
        }
        return false
    }

    fun fetchTimelineDay(
        context: Context,
        transport: SyncSessionTransport,
        ledger: ReceiptLedger,
        timelineStore: PhoneTimelineStore,
        day: TimelineDay,
        appliedControl: () -> ControlVersion?,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        if (refreshPendingReceipts(context, transport, ledger, appliedControl, applyControl)) return true
        val id = UUID.randomUUID().toString()
        val started = SystemClock.elapsedRealtime()
        transport.send(SyncBody.TimelineQuery(day = day, request_id = id))
        return when (val reply = transport.receive().body) {
            is SyncBody.ControlSnapshot -> {
                applyControl(reply, false)
                true
            }
            is SyncBody.TimelineSnapshot -> {
                transport.checkCurrent()
                require(reply.request_id == id && reply.day == day && reply.control == appliedControl())
                val zone = ZoneId.of(day.timezone)
                require(
                    reply.events.all { event ->
                        val time = when (val occurred = event.occurred) {
                            is OccurrenceTime.Known -> occurred.at.utc
                            is OccurrenceTime.Interval -> occurred.range.start.utc
                            is OccurrenceTime.Unknown -> error("event without occurrence date")
                        }
                        Instant.parse(time).atZone(zone).toLocalDate().toString() == day.date
                    },
                )
                timelineStore.save(transport.host, reply, started)
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        text = "已核对电脑事件",
                        timelineError = null,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    )
                }
                false
            }
            else -> error("unexpected timeline response")
        }
    }

    fun fetchWorkSnapshot(
        context: Context,
        transport: SyncSessionTransport,
        ledger: ReceiptLedger,
        workStore: PhoneWorkStore,
        requested: List<SourceRef>,
        status: String,
        manual: Boolean,
        appliedControl: () -> ControlVersion?,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
    ): Boolean {
        val allowed = requested.distinct().filter { source ->
            PhoneControls.allowsSource(context, source) && ledger.current(source)?.processedSeq != null
        }.take(64)
        if (allowed.isEmpty()) {
            PhoneSyncView.update {
                it.copy(
                    connected = false,
                    text = status,
                    lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                    lastSyncFailed = false,
                    lastSyncClock = SyncWireTransport.clockNowHHmm(),
                )
            }
            return false
        }
        val requestId = UUID.randomUUID().toString()
        val started = SystemClock.elapsedRealtime()
        val response = try {
            transport.send(SyncBody.WorkQuery(request_id = requestId, sources = allowed))
            transport.receive().body
        } catch (_: IOException) {
            // Older primaries can close after the optional query. Audio receipts are already durable.
            transport.checkCurrent()
            PhoneSyncView.update {
                it.copy(
                    connected = false,
                    text = if (manual) "电脑待办暂时无法核对" else status,
                    workError = if (manual) "电脑暂时无法核对待办" else it.workError,
                )
            }
            return false
        }
        return when (response) {
            is SyncBody.ControlSnapshot -> {
                applyControl(response, false)
                true
            }
            is SyncBody.WorkSnapshot -> {
                transport.checkCurrent()
                require(response.request_id == requestId && response.control == appliedControl())
                require(response.tasks.all { task -> task.sources.all { it in allowed } })
                workStore.save(transport.host, allowed, response, started)
                PhoneSyncView.update {
                    it.copy(
                        paired = true,
                        connected = false,
                        text = if (manual) "已核对电脑待办" else status,
                        workError = null,
                        lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                        lastSyncFailed = false,
                        lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    )
                }
                false
            }
            else -> error("unexpected work response")
        }
    }

    fun uploadCachedAudioAndSyncDrafts(
        context: Context,
        transport: SyncSessionTransport,
        cache: AudioCache,
        ledger: ReceiptLedger,
        workStore: PhoneWorkStore,
        kbStore: FileMobileKbStore,
        syncCompanion: Boolean,
        appliedControl: () -> ControlVersion?,
        applyControl: (SyncBody.ControlSnapshot, Boolean) -> Boolean,
        onDesktopProfileChanged: (String) -> Unit,
    ): Boolean {
        PhoneSyncView.update { it.copy(text = "控制已核对，正在同步") }
        val foreign = ledger.foreignLocalIds()
        val indexed = ledger.rows().mapNotNull { it.localId }.toSet()
        val committed = cache.committedIds()
        val foreignCount = committed.count { it in foreign }
        for (id in committed.filter { it !in indexed && it !in foreign }) {
            cache.read(id).use { payload ->
                if (payload.manifest.captureControl != null) {
                    val manifest = ManifestCodec.build(payload.manifest, payload.audio)
                    ledger.bind(manifest.source, ManifestCodec.hash(manifest), manifest, id)
                }
            }
        }
        var awaitingStorage = 0
        var syncedItems = 0
        for (row in ledger.rows()) {
            val source = row.source
            val manifest = row.manifest ?: continue
            val manifestHash = row.manifestHash
            if (row.processedSeq != null || row.localId in foreign) continue
            syncedItems++
            var payload: memoweave.cache.CachedPayload? = null
            try {
                var done = false
                var attempts = 0
                while (!done) {
                    require(++attempts <= 1024 && appliedControl() == PhoneControls.current(context).version)
                    val known = ledger.current(source)?.storageReceipt
                    if (!PhoneControls.allowsSource(context, source) ||
                        (known == null && !PhoneControls.allowsBinary(context, source))
                    ) {
                        done = true
                        continue
                    }
                    transport.send(SyncBody.Manifest(manifest = manifest, known_storage_receipt = known))
                    when (val response = transport.receive().body) {
                        is SyncBody.ControlSnapshot -> {
                            if (applyControl(response, true)) return true
                            continue
                        }
                        is SyncBody.Receipt -> {
                            require(response.receipt.source == source && response.receipt.manifest_sha256 == manifestHash)
                            ledger.apply(response.receipt)
                            done = true
                        }
                        is SyncBody.MissingChunks -> {
                            require(response.source == source && response.manifest_sha256 == manifestHash)
                            if (response.indices.isEmpty()) {
                                if (known == null) awaitingStorage++
                                done = true
                                continue
                            }
                            if (!PhoneControls.allowsBinary(context, source) || row.localId == null) {
                                done = true
                                continue
                            }
                            if (payload == null) payload = cache.read(row.localId)
                            for (index in response.indices) {
                                require(PhoneControls.allowsBinary(context, source) && index.toInt() in manifest.chunks.indices)
                                val digest = manifest.chunks[index.toInt()]
                                val chunk = requireNotNull(payload).audio.copyOfRange(
                                    index.toInt() * 262144,
                                    index.toInt() * 262144 + digest.bytes.toInt(),
                                )
                                try {
                                    transport.send(SyncBody.Chunk(digest.bytes, index, manifestHash, digest.sha256, source))
                                    transport.sendBinaryChunk(chunk)
                                } finally {
                                    chunk.fill(0)
                                }
                                when (val reply = transport.receive().body) {
                                    is SyncBody.ControlSnapshot -> {
                                        if (applyControl(reply, true)) return true
                                        break
                                    }
                                    is SyncBody.Receipt -> {
                                        require(reply.receipt.source == source && reply.receipt.manifest_sha256 == manifestHash)
                                        ledger.apply(reply.receipt)
                                        done = true
                                    }
                                    is SyncBody.MissingChunks -> require(
                                        reply.source == source && reply.manifest_sha256 == manifestHash,
                                    )
                                    else -> error("unexpected transfer response")
                                }
                            }
                        }
                        else -> error("unexpected transfer response")
                    }
                }
            } finally {
                payload?.close()
            }
        }

        var syncedDraftCount = 0
        if (syncCompanion) {
            val chatStore = memoweave.ui.chat.MobileChatRepository.get(context)
            val pendingDrafts = chatStore.pendingDraftItems()
            try {
                val reqId = UUID.randomUUID().toString()
                transport.send(SyncBody.MobileDraftSync(drafts = pendingDrafts, request_id = reqId))
                when (val reply = transport.receive().body) {
                    is SyncBody.ControlSnapshot -> {
                        applyControl(reply, false)
                        return true
                    }
                    is SyncBody.MobileDraftSyncAck -> {
                        if (reply.request_id == reqId) {
                            reply.profile_id?.let { pid ->
                                kbStore.observeProfileId(pid) { _, newId -> onDesktopProfileChanged(newId) }
                            }
                            chatStore.markDraftsSynced(
                                syncedIds = reply.synced_ids,
                                recentSessions = reply.recent_sessions,
                                syncedAtIso = reply.synced_at.utc,
                                profileId = reply.profile_id,
                            )
                            syncedDraftCount = reply.synced_ids.size
                        }
                    }
                    else -> {}
                }
            } catch (_: Exception) {
                // Older primaries without mobile-chat-v1 can safely skip draft sync while preserving audio receipts.
            }
        }

        val status = formatUploadSummaryStatus(
            awaitingStorage = awaitingStorage,
            syncedItems = syncedItems,
            foreignCount = foreignCount,
            ledgerPending = ledger.pending(),
            syncedDraftCount = syncedDraftCount,
        )
        val recent = ledger.rows()
            .filter { it.processedSeq != null }
            .sortedByDescending { row -> row.manifest?.time?.captured_at?.utc?.let(Instant::parse) ?: Instant.MIN }
            .take(64)
            .map { it.source }
        return fetchWorkSnapshot(
            context = context,
            transport = transport,
            ledger = ledger,
            workStore = workStore,
            requested = recent,
            status = status,
            manual = false,
            appliedControl = appliedControl,
            applyControl = applyControl,
        )
    }
}
