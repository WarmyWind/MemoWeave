package memoweave.capture

import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.timeline.LocalTimelineRow
import memoweave.ui.timeline.isMeetingTimelineItem
import memoweave.ui.timeline.isVoiceBookmarkTimelineItem
import memoweave.ui.timeline.isVoiceTimelineItem
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import kotlin.math.abs

sealed class VoiceBookmarkMomentTarget {
    data class SyncedTranscript(
        val item: MobileTimelineItem,
        val matchedExcerpt: String?,
        val timeDeltaMs: Long,
    ) : VoiceBookmarkMomentTarget()

    data class LocalRecording(
        val row: LocalTimelineRow,
        val draftText: String?,
        val timeDeltaMs: Long,
    ) : VoiceBookmarkMomentTarget()
}

/**
 * Pure-JVM offline correlation engine linking a live [VoiceBookmark] to either:
 * 1. Its synced Desktop voice/meeting transcript ([VoiceBookmarkMomentTarget.SyncedTranscript]), OR
 * 2. Its local encrypted recording clip ([VoiceBookmarkMomentTarget.LocalRecording]).
 *
 * Operates 100% locally with zero network dependency.
 */
object VoiceBookmarkCorrelation {
    private const val TRANSCRIPT_WINDOW_MS = 30L * 60L * 1000L
    private const val EXPLICIT_OFFSET_WINDOW_MS = 2L * TRANSCRIPT_WINDOW_MS
    private const val LOCAL_AUDIO_WINDOW_MS = 15L * 60L * 1000L
    private const val SPAN_LEAD_TOLERANCE_MS = 5_000L
    private const val SPAN_TAIL_TOLERANCE_MS = 15_000L

    private fun standaloneTimeRegex(token: String): Regex =
        Regex("(?:^|[^\\d:])${Regex.escape(token)}(?:$|[^\\d:])")

    private fun parseTimelineItemEpochMs(item: MobileTimelineItem, zone: ZoneId): Long? {
        val date = runCatching { LocalDate.parse(item.occurred_date.trim()) }.getOrNull() ?: return null
        val timeStr = item.occurred_time.trim()
        val time = when {
            timeStr.isEmpty() -> return null
            timeStr.length == 5 -> runCatching { LocalTime.parse("$timeStr:00") }.getOrNull()
            else -> runCatching { LocalTime.parse(timeStr) }.getOrNull()
        } ?: return null
        return date.atTime(time).atZone(zone).toInstant().toEpochMilli()
    }

    internal fun extractExcerptAroundBookmark(
        body: String,
        bookmark: VoiceBookmark,
        maxChars: Int = 120,
    ): String? {
        val clean = body.trim()
        if (clean.isEmpty()) return null
        val offset = formatBookmarkOffset(bookmark.offsetMs)
        val offsetRegex = standaloneTimeRegex(offset)
        val lines = clean.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.toList()
        val offsetHit = lines.firstOrNull { offsetRegex.containsMatchIn(it) }
        if (offsetHit != null) return offsetHit.take(maxChars)

        val customLabel = bookmark.label.trim()
        val autoDefault = "${bookmark.categoryEnum.label} · $offset"
        if (customLabel.length >= 2 && customLabel != autoDefault && customLabel != bookmark.categoryEnum.label) {
            val labelHit = lines.firstOrNull { it.contains(customLabel, ignoreCase = true) }
            if (labelHit != null) return labelHit.take(maxChars)
        }
        if (bookmark.note.trim().length >= 2) {
            val noteToken = bookmark.note.trim().take(12)
            val noteHit = lines.firstOrNull { it.contains(noteToken, ignoreCase = true) }
            if (noteHit != null) return noteHit.take(maxChars)
        }
        return lines.firstOrNull()?.take(maxChars)
    }

    fun correlateToMoment(
        bookmark: VoiceBookmark,
        localAudioRows: List<LocalTimelineRow>,
        offlineDrafts: Map<String, OfflineDraftRecord>,
        timelineEntries: List<MobileTimelineItem>,
        zone: ZoneId = ZoneId.systemDefault(),
    ): VoiceBookmarkMomentTarget? {
        val bookmarkDay = VoiceBookmarkStore.dayKeyOf(bookmark.createdMs, zone)
        val estimatedStartMs = (bookmark.createdMs - bookmark.offsetMs.coerceAtLeast(0L)).coerceAtLeast(0L)
        val offsetToken = formatBookmarkOffset(bookmark.offsetMs)
        val offsetRegex = standaloneTimeRegex(offsetToken)

        // 1. Prefer a synced Desktop voice/meeting transcript on the same day if already organized.
        var bestTranscript: VoiceBookmarkMomentTarget.SyncedTranscript? = null
        var bestTranscriptRank = Long.MAX_VALUE
        for (item in timelineEntries) {
            if (item.archived) continue
            if (isVoiceBookmarkTimelineItem(item)) continue
            if (!isVoiceTimelineItem(item) && !isMeetingTimelineItem(item)) continue
            if (item.occurred_date != bookmarkDay) continue

            val itemMs = parseTimelineItemEpochMs(item, zone)
            val deltaMs = if (itemMs != null) {
                minOf(abs(itemMs - bookmark.createdMs), abs(itemMs - estimatedStartMs))
            } else {
                Long.MAX_VALUE
            }
            val explicitOffsetMention = offsetRegex.containsMatchIn(item.body) || offsetRegex.containsMatchIn(item.title)
            val maxWindowMs = if (explicitOffsetMention) EXPLICIT_OFFSET_WINDOW_MS else TRANSCRIPT_WINDOW_MS
            if (itemMs != null && deltaMs > maxWindowMs) continue
            if (itemMs == null && !explicitOffsetMention) continue

            // Explicit offset mention wins decisively within the bounded time window.
            val rank = if (explicitOffsetMention) deltaMs / 10L else deltaMs + 60_000L
            if (rank < bestTranscriptRank) {
                bestTranscriptRank = rank
                bestTranscript = VoiceBookmarkMomentTarget.SyncedTranscript(
                    item = item,
                    matchedExcerpt = extractExcerptAroundBookmark(item.body, bookmark),
                    timeDeltaMs = if (deltaMs == Long.MAX_VALUE) 0L else deltaMs,
                )
            }
        }
        if (bestTranscript != null) return bestTranscript

        // 2. Fallback to the matching local encrypted recording segment (works 100% offline!).
        var bestLocal: VoiceBookmarkMomentTarget.LocalRecording? = null
        var bestLocalRank = Long.MAX_VALUE
        for (row in localAudioRows) {
            val startMs = row.occurred?.toEpochMilli() ?: continue
            val durMs = (row.durationMs ?: 0L).coerceAtLeast(0L)
            val endMs = startMs + durMs
            val containsBookmark = bookmark.createdMs in (startMs - SPAN_LEAD_TOLERANCE_MS)..(endMs + SPAN_TAIL_TOLERANCE_MS)
            val deltaMs = when {
                containsBookmark -> 0L
                else -> minOf(abs(startMs - bookmark.createdMs), abs(startMs - estimatedStartMs))
            }
            if (!containsBookmark && deltaMs > LOCAL_AUDIO_WINDOW_MS) continue
            val rank = if (containsBookmark) 0L else deltaMs + 1_000L
            if (rank < bestLocalRank) {
                bestLocalRank = rank
                val sid = "${row.source.device_id}:${row.source.stream_id}:${row.source.sequence}"
                val draft = row.localId?.let { offlineDrafts[it] } ?: offlineDrafts[sid]
                bestLocal = VoiceBookmarkMomentTarget.LocalRecording(
                    row = row,
                    draftText = draft?.draftText?.takeIf { it.isNotBlank() },
                    timeDeltaMs = deltaMs,
                )
            }
        }
        return bestLocal
    }
}
