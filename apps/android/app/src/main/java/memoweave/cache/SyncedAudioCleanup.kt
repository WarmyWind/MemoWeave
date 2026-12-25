package memoweave.cache

import memoweave.contracts.SourceRef
import memoweave.sync.ReceiptLedger
import memoweave.sync.ReceiptRow
import java.io.File

data class SyncedAudioStorageStats(
    val totalClips: Int,
    val totalBytes: Long,
    val cleanableSyncedClips: Int,
    val cleanableSyncedBytes: Long,
    val preservedUnsyncedClips: Int,
    val quarantinedFiles: Int,
)

data class SyncedAudioCleanupResult(
    val removedClips: Int,
    val freedBytes: Long,
    val remainingClips: Int,
    val remainingBytes: Long,
)

/**
 * Safe storage hygiene for locally encrypted `.mwc` audio clips.
 *
 * IRON SAFETY INVARIANT:
 * Only removes a committed `.mwc` audio clip when ALL of the following hold:
 * 1. Its `ReceiptRow` in [ReceiptLedger] has BOTH a durable `storageReceipt != null`
 *    AND a confirmed `processedSeq != null && processedSeq > 0L` (transcribed & ingested by Desktop).
 * 2. Its local clip ID is NOT a foreign-origin clip from a prior paired Desktop.
 * 3. Its `ReceiptRow.localId` (when set) matches the exact clip `id`.
 *
 * Unsynced clips, clips stored on Desktop but awaiting transcription (`processedSeq == null`),
 * foreign clips, `.new` temporary files, `quarantine/` files, and `ReceiptLedger` history rows
 * are STRICTLY PRESERVED.
 */
object SyncedAudioCleanup {

    internal fun isClipConfirmedForCleanup(
        clip: CachedAudio,
        receipt: ReceiptRow?,
        foreignLocalIds: Set<String>,
    ): Boolean {
        if (receipt == null) return false
        if (clip.id in foreignLocalIds) return false
        if (receipt.localId != null && receipt.localId != clip.id) return false
        val hasStorageReceipt = !receipt.storageReceipt.isNullOrBlank()
        val hasProcessedSeq = (receipt.processedSeq ?: 0L) > 0L
        return hasStorageReceipt && hasProcessedSeq
    }

    private fun countQuarantinedFiles(cache: AudioCache): Int {
        val qDir = cache.quarantineDirectory()
        if (!qDir.exists() || !qDir.isDirectory) return 0
        return qDir.listFiles().orEmpty().count { it.isFile }
    }

    private fun clipFileSizeBytes(cache: AudioCache, clipId: String, fallbackAudioBytes: Int): Long {
        val f = File(cache.quarantineDirectory().parentFile, "$clipId.mwc")
        return if (f.isFile) f.length() else fallbackAudioBytes.toLong().coerceAtLeast(0L)
    }

    fun inspect(cache: AudioCache, ledger: ReceiptLedger): SyncedAudioStorageStats {
        val clips = cache.list()
        val foreign = ledger.foreignLocalIds()
        var cleanableCount = 0
        var cleanableBytes = 0L
        for (clip in clips) {
            val source = SourceRef(clip.deviceId, clip.sequence, clip.streamId)
            val row = ledger.current(source)
            if (isClipConfirmedForCleanup(clip, row, foreign)) {
                cleanableCount++
                cleanableBytes += clipFileSizeBytes(cache, clip.id, clip.audioBytes)
            }
        }
        return SyncedAudioStorageStats(
            totalClips = clips.size,
            totalBytes = cache.bytesUsed(),
            cleanableSyncedClips = cleanableCount,
            cleanableSyncedBytes = cleanableBytes,
            preservedUnsyncedClips = (clips.size - cleanableCount).coerceAtLeast(0),
            quarantinedFiles = countQuarantinedFiles(cache),
        )
    }

    /**
     * Deletes ONLY Desktop-confirmed & transcribed `.mwc` clips from [cache].
     * Leaves [ledger] rows intact so Timeline history continues displaying `电脑已整理`.
     */
    fun cleanupConfirmedSynced(cache: AudioCache, ledger: ReceiptLedger): SyncedAudioCleanupResult {
        val beforeBytes = cache.bytesUsed()
        val clips = cache.list()
        val foreign = ledger.foreignLocalIds()
        val eligibleSources = ArrayList<SourceRef>()
        for (clip in clips) {
            val source = SourceRef(clip.deviceId, clip.sequence, clip.streamId)
            val row = ledger.current(source)
            if (isClipConfirmedForCleanup(clip, row, foreign)) {
                eligibleSources.add(source)
            }
        }
        val removed = if (eligibleSources.isNotEmpty()) {
            cache.purge(eligibleSources)
        } else {
            0
        }
        val afterBytes = cache.bytesUsed()
        val remainingClips = cache.committedCount()
        return SyncedAudioCleanupResult(
            removedClips = removed,
            freedBytes = (beforeBytes - afterBytes).coerceAtLeast(0L),
            remainingClips = remainingClips,
            remainingBytes = afterBytes,
        )
    }
}
