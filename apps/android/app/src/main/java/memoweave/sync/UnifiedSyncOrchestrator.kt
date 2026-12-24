package memoweave.sync

import memoweave.syncwire.TimelineDay
import java.io.IOException

internal data class UnifiedSyncReport(
    val succeeded: Boolean,
    val anyOk: Boolean,
    val hostUnreachable: Boolean,
    val flushedMutations: Int,
    val receiptsPending: Boolean,
    val lastError: Throwable? = null,
)

internal interface UnifiedSyncGateway {
    fun isPaired(): Boolean
    fun pendingKbMutations(): List<QueuedKbMutation>
    fun flushKbMutation(mutation: QueuedKbMutation)
    fun uploadAudioAndSyncDrafts()
    fun pullKbSnapshot(day: TimelineDay)
    fun pullTimelineDay(day: TimelineDay)
    fun pullTodos()
    fun pullScheduleOptional() {}
    fun syncHotwordsOptional() {}
    fun flushSpeakerClaimsOptional() {}
    fun refreshLocalReceiptsAndControls()
    fun hasPendingReceipts(): Boolean
}

/**
 * Pure, deterministic bidirectional sync pipeline executed by `SyncCoordinator.syncAllWithDesktop()`,
 * `LanReconnectMonitor`, `SyncWorker`, `BackgroundSyncWorker`, Timeline refresh, pull-to-refresh,
 * and `立即同步` (`现在同步`).
 *
 * Step order:
 * 1. Flush non-bookmark offline KB mutations (`create_timeline_entry`, edits, todos, deletes, archives),
 * 2. Upload pending audio chunks + pull storage/processed receipts + sync chat drafts
 *    (BEFORE flushing `add_voice_bookmark` so offline audio reaches Desktop first for accurate correlation!),
 * 3. Flush queued `add_voice_bookmark` mutations (carrying `recording_started_ms`),
 * 4. Pull fresh Desktop KB snapshot (`MobileKbSnapshot` -> Timeline + Graph + active dates),
 * 5. Pull selected-day Timeline events + pending receipts,
 * 6. Pull Desktop Todos + optional schedule/hotwords/speaker claims,
 * 7. Emit fresh reactive local receipt & remote-control StateFlow updates.
 */
internal object UnifiedSyncOrchestrator {
    internal const val OP_ADD_VOICE_BOOKMARK = "add_voice_bookmark"

    fun execute(gateway: UnifiedSyncGateway, day: TimelineDay): UnifiedSyncReport {
        if (!gateway.isPaired()) {
            return UnifiedSyncReport(
                succeeded = false,
                anyOk = false,
                hostUnreachable = false,
                flushedMutations = 0,
                receiptsPending = false,
            )
        }
        var anyOk = false
        var hostUnreachable = false
        var flushedMutations = 0
        var lastError: Throwable? = null

        val (voiceBookmarkMutations, nonBookmarkMutations) = gateway.pendingKbMutations()
            .partition { it.op == OP_ADD_VOICE_BOOKMARK }

        // 1. Flush non-bookmark offline KB mutations (notes, todos, graph edits, deletes, archives)
        for (mutation in nonBookmarkMutations) {
            val res = runCatching { gateway.flushKbMutation(mutation) }
            if (res.isSuccess) {
                anyOk = true
                flushedMutations++
            } else {
                val err = res.exceptionOrNull()
                lastError = err
                if (err is IOException) {
                    hostUnreachable = true
                    break
                }
            }
        }

        // 2. Upload pending audio chunks, pull organized receipts & sync chat drafts BEFORE voice bookmarks
        if (!hostUnreachable) {
            runCatching { gateway.uploadAudioAndSyncDrafts() }
                .onSuccess { anyOk = true }
                .onFailure { err ->
                    lastError = err
                    if (err is IOException) hostUnreachable = true
                }
        }

        // 3. Flush queued add_voice_bookmark mutations now that pending offline audio has reached Desktop
        if (!hostUnreachable) {
            for (mutation in voiceBookmarkMutations) {
                val res = runCatching { gateway.flushKbMutation(mutation) }
                if (res.isSuccess) {
                    anyOk = true
                    flushedMutations++
                } else {
                    val err = res.exceptionOrNull()
                    if (lastError == null) lastError = err
                    if (err is IOException) {
                        hostUnreachable = true
                        break
                    }
                }
            }
        }

        // 4. Pull fresh Desktop KB snapshot (Timeline cards + Graph + active dates)
        if (!hostUnreachable) {
            runCatching { gateway.pullKbSnapshot(day) }
                .onSuccess { anyOk = true }
                .onFailure { err ->
                    if (lastError == null) lastError = err
                    if (err is IOException) hostUnreachable = true
                }
        }

        // 5. Refresh selected-day Timeline events (also polls pending processed receipts)
        if (!hostUnreachable) {
            runCatching { gateway.pullTimelineDay(day) }
                .onSuccess { anyOk = true }
                .onFailure { err ->
                    if (lastError == null) lastError = err
                    if (err is IOException) hostUnreachable = true
                }
        }

        // 6. Refresh Desktop Todos
        if (!hostUnreachable) {
            runCatching { gateway.pullTodos() }
                .onSuccess { anyOk = true }
                .onFailure { err ->
                    if (lastError == null) lastError = err
                    if (err is IOException) hostUnreachable = true
                }
        }

        // 7. Optional companion state (perception schedule, hotwords, pending speaker claims)
        if (!hostUnreachable) {
            runCatching { gateway.pullScheduleOptional() }
            runCatching { gateway.syncHotwordsOptional() }
            runCatching { gateway.flushSpeakerClaimsOptional() }
        }

        // 8. Always refresh reactive local receipt counts & control authorization StateFlow
        runCatching { gateway.refreshLocalReceiptsAndControls() }

        val pendingReceipts = runCatching { gateway.hasPendingReceipts() }.getOrDefault(false)
        return UnifiedSyncReport(
            succeeded = anyOk && !hostUnreachable,
            anyOk = anyOk,
            hostUnreachable = hostUnreachable,
            flushedMutations = flushedMutations,
            receiptsPending = pendingReceipts,
            lastError = lastError,
        )
    }
}
