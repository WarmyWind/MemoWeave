package memoweave.ui.timeline

import memoweave.contracts.OccurrenceTime
import memoweave.syncwire.MobileTimelineItem
import memoweave.syncwire.PhoneEventStage
import memoweave.syncwire.PhoneTimelineEvent
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

private val WHITESPACE_RUN = Regex("\\s+")
private val EMPTY_BRACKETS = Regex("\\[\\s*]|【\\s*】")
private val LEADING_SPEAKER_BRACKET = Regex("^(?:\\[([^\\]]{1,24})]|【([^】]{1,24})】)\\s*")
private val CLOCK_TOKEN = Regex("^\\d{1,2}:\\d{2}(?::\\d{2})?$")
private val INTERNAL_META_TAG = Regex("^(?:speaker|speaker_label|speakerLabel|track|track_role|trackRole):(.*)$", RegexOption.IGNORE_CASE)

/**
 * Collapses line breaks and runs of whitespace into a single space for 2-line card previews
 * so blank lines (`\n\n`) never leave an orphan ellipsis (`...`) on line 2, and strips
 * raw empty brackets (`[]`, `【】`) from unattributed speaker prefixes.
 */
fun formatTimelineSnippet(raw: String?): String =
    raw?.replace(EMPTY_BRACKETS, " ")?.trim()?.replace(WHITESPACE_RUN, " ").orEmpty()

fun sanitizeDisplayText(raw: String): String =
    raw.replace(EMPTY_BRACKETS, " ").trim().replace(WHITESPACE_RUN, " ")

data class SpeakerTrackMeta(
    val label: String,
    val isRemote: Boolean,
)

private fun normalizeTrackRoleLabel(raw: String): SpeakerTrackMeta? {
    val clean = sanitizeDisplayText(raw)
    if (clean.isEmpty()) return null
    return when (clean.lowercase()) {
        "mic", "microphone", "self", "local", "me", "我", "本机" -> SpeakerTrackMeta("本机", isRemote = false)
        "system", "system_audio", "loopback", "remote", "other", "peer", "对方", "系统", "系统音频" ->
            SpeakerTrackMeta("对方/系统", isRemote = true)
        else -> SpeakerTrackMeta(clean, isRemote = clean.contains("对方") || clean.contains("系统") || clean.contains("远程"))
    }
}

fun extractSpeakerTrackMeta(item: MobileTimelineItem): SpeakerTrackMeta? {
    for (tag in item.tags) {
        val m = INTERNAL_META_TAG.matchEntire(tag.trim()) ?: continue
        val prefix = tag.trim().substringBefore(':').lowercase()
        val value = sanitizeDisplayText(m.groupValues[1])
        if (value.isEmpty()) continue
        if (prefix.startsWith("speaker")) {
            return SpeakerTrackMeta(
                label = value,
                isRemote = value.contains("对方") || value.contains("系统") || value.contains("远程"),
            )
        }
        normalizeTrackRoleLabel(value)?.let { return it }
    }
    if (isVoiceTimelineItem(item)) {
        val lead = LEADING_SPEAKER_BRACKET.find(item.body.trim())
        if (lead != null) {
            val candidate = sanitizeDisplayText(lead.groupValues[1].ifEmpty { lead.groupValues[2] })
            if (candidate.isNotEmpty() && candidate != "手机" && !CLOCK_TOKEN.matches(candidate)) {
                return normalizeTrackRoleLabel(candidate)
            }
        }
        return when (item.source_type.lowercase()) {
            "system_audio" -> SpeakerTrackMeta("系统音频", isRemote = true)
            "microphone" -> SpeakerTrackMeta("麦克风", isRemote = false)
            else -> null
        }
    }
    return null
}

fun visibleTimelineTags(tags: List<String>): List<String> =
    tags.mapNotNull { raw ->
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || INTERNAL_META_TAG.matches(trimmed)) return@mapNotNull null
        sanitizeDisplayText(trimmed).takeIf { it.isNotEmpty() }
    }

fun formatSegmentDuration(durationMs: Long?): String {
    if (durationMs == null || durationMs <= 0L) return ""
    val secs = ((durationMs + 500L) / 1000L).coerceAtLeast(1L)
    return if (secs < 60L) " · ${secs}秒" else " · ${secs / 60}分${secs % 60}秒"
}

fun OccurrenceTime.formatClock(zone: ZoneId): String {
    val clock = DateTimeFormatter.ofPattern("HH:mm")
    fun time(utc: String) = Instant.parse(utc).atZone(zone).format(clock)
    return when (this) {
        is OccurrenceTime.Known -> time(at.utc)
        is OccurrenceTime.Interval -> "${time(range.start.utc)}–${time(range.end.utc)}"
        is OccurrenceTime.Unknown -> "时间待核对"
    }
}

fun PhoneEventStage.zhTitle(): String = when (this) {
    PhoneEventStage.MENTIONED -> "工作提及"
    PhoneEventStage.ASSIGNED -> "工作交办"
    PhoneEventStage.PLANNED -> "工作计划"
    PhoneEventStage.VIEWED -> "查看记录"
    PhoneEventStage.EDITING -> "正在编辑"
    PhoneEventStage.CONTENTS_CHANGED -> "内容已变更"
    PhoneEventStage.ARTIFACT_AVAILABLE -> "产物可查看"
    PhoneEventStage.DRAFT_CREATED -> "已创建草稿"
    PhoneEventStage.SAVED_COPY -> "草稿已保存"
    PhoneEventStage.SUBMISSION_ATTEMPTED -> "已尝试提交"
    PhoneEventStage.SUBMISSION_FAILED -> "提交未成功"
    PhoneEventStage.DELIVERED -> "已有交付回执"
    PhoneEventStage.ACCEPTED -> "已验收"
    PhoneEventStage.UNKNOWN_RESULT -> "结果待核对"
    PhoneEventStage.CANCELLED -> "工作已取消"
    PhoneEventStage.IMPORT_STARTED -> "发起资料导入"
    PhoneEventStage.IMPORT_RECEIPT_RECOVERED -> "恢复资料接收回执"
}

fun MobileTimelineItem.matchesFilter(filter: TimelineFilter, queryLower: String): Boolean {
    val archiveOk = if (filter == TimelineFilter.ARCHIVED) archived else !archived
    if (!archiveOk) return false
    val isVoice = isVoiceTimelineItem(this)
    val isScreen = isScreenTimelineItem(this)
    val isMeeting = isMeetingTimelineItem(this)
    val isBookmark = isVoiceBookmarkTimelineItem(this)
    val typeOk = when (filter) {
        TimelineFilter.ALL, TimelineFilter.ARCHIVED -> true
        TimelineFilter.MANUAL -> !isVoice && !isScreen && !isBookmark &&
            (source_type == "mobile" || entry_type in setOf("note", "decision", "milestone"))
        TimelineFilter.DESKTOP -> isScreen || isMeeting || (source_type != "mobile" && !isVoice && !isBookmark)
        TimelineFilter.AUDIO -> isVoice || isMeeting || isBookmark
        TimelineFilter.TODO -> entry_type == "todo"
    }
    if (!typeOk) return false
    if (queryLower.isEmpty()) return true
    return title.lowercase().contains(queryLower) ||
        body.lowercase().contains(queryLower) ||
        (project_label?.lowercase()?.contains(queryLower) == true) ||
        tags.any { it.lowercase().contains(queryLower) }
}

private val MOBILE_MEMO_PREFIX = Regex("^(\\[手机]|【手机】)\\s*")

internal fun extractNormalizedMobileMemoKey(raw: String?): String? {
    val trimmed = raw?.trim().orEmpty()
    if (!MOBILE_MEMO_PREFIX.containsMatchIn(trimmed)) return null
    val stripped = trimmed
        .replace(MOBILE_MEMO_PREFIX, "")
        .trim()
        .trimEnd('.', '…')
        .trim()
        .lowercase()
    return stripped.takeIf { it.isNotEmpty() }
}

/**
 * Deduplicates legacy truncated `[手机]` timeline entries whose normalized prefix matches a fuller
 * `[手机]` entry on the same date (`GTFUNC-R17-04`), preferring the fuller title/body card.
 */
fun dedupeMobileMemoTimelineEntries(entries: List<MobileTimelineItem>): List<MobileTimelineItem> {
    if (entries.size <= 1) return entries
    val mobileKeys = entries.map { extractNormalizedMobileMemoKey(it.title) }
    val dropIndices = mutableSetOf<Int>()
    for (i in entries.indices) {
        if (i in dropIndices) continue
        val keyI = mobileKeys[i] ?: continue
        val a = entries[i]
        for (j in i + 1 until entries.size) {
            if (j in dropIndices) continue
            val keyJ = mobileKeys[j] ?: continue
            val b = entries[j]
            if (a.occurred_date != b.occurred_date) continue
            val exactMatch = keyI == keyJ
            val minLen = minOf(keyI.length, keyJ.length)
            val prefixMatch = minLen >= 8 && (keyI.startsWith(keyJ) || keyJ.startsWith(keyI))
            if (!exactMatch && !prefixMatch) continue
            val sameClock = a.occurred_time.isNotBlank() && a.occurred_time == b.occurred_time
            val bodyOverlap = a.body.lowercase().contains(keyJ) || b.body.lowercase().contains(keyI)
            if (!exactMatch && !sameClock && !bodyOverlap) continue
            // Keep the fuller (longer title, then longer body) entry
            val keepA = when {
                keyI.length != keyJ.length -> keyI.length > keyJ.length
                a.title.length != b.title.length -> a.title.length > b.title.length
                else -> a.body.length >= b.body.length
            }
            if (keepA) dropIndices.add(j) else {
                dropIndices.add(i)
                break
            }
        }
    }
    return entries.filterIndexed { idx, _ -> idx !in dropIndices }
}

/**
 * Checks whether a legacy synced Desktop `PhoneTimelineEvent` duplicates an existing
 * `MobileTimelineItem` (exact summary match or `[手机]` prefix match on the same day).
 */
fun isDuplicateDesktopEvent(event: PhoneTimelineEvent, kbEntries: List<MobileTimelineItem>): Boolean {
    val summary = event.summary?.trim().orEmpty()
    if (summary.isEmpty()) return false
    val summaryLower = summary.lowercase()
    val evMobileKey = extractNormalizedMobileMemoKey(summary)
    return kbEntries.any { entry ->
        val titleTrim = entry.title.trim()
        if (summary == titleTrim || summary == entry.body.trim()) return@any true
        val entryMobileKey = extractNormalizedMobileMemoKey(titleTrim)
        if (evMobileKey != null && entryMobileKey != null) {
            val exact = evMobileKey == entryMobileKey
            val minLen = minOf(evMobileKey.length, entryMobileKey.length)
            if (exact || (minLen >= 8 && (evMobileKey.startsWith(entryMobileKey) || entryMobileKey.startsWith(evMobileKey)))) {
                return@any true
            }
        }
        if (evMobileKey != null && evMobileKey.length >= 8 && entry.body.lowercase().contains(evMobileKey)) {
            return@any true
        }
        if (entryMobileKey != null && entryMobileKey.length >= 8 && summaryLower.contains(entryMobileKey)) {
            return@any true
        }
        false
    }
}
