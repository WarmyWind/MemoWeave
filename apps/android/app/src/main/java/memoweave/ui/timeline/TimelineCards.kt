package memoweave.ui.timeline

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import memoweave.capture.OFFLINE_DRAFT_BADGE
import memoweave.capture.OfflineDraftRecord
import memoweave.capture.SpeakerClaimRecord
import memoweave.capture.VoiceBookmark
import memoweave.capture.formatVoiceBookmarkCardTitle
import memoweave.syncwire.MobileTaskItem
import memoweave.syncwire.MobileTimelineItem
import memoweave.syncwire.PhoneTimelineEvent
import memoweave.ui.buildHighlightedSearchText
import memoweave.ui.chat.formatMobileTaskStateLabel
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.voiceBookmarkCategoryColors
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

data class ParsedTaskHeadline(
    val headline: String,
    val meta: String?,
)

fun parseTaskHeadline(raw: String): ParsedTaskHeadline {
    val regex = Regex("^(?:待办\\s*\\d*|任务\\s*\\d*)?[（(]([^）)]+)[）)][:：]\\s*(.+)$")
    val match = regex.find(raw.trim())
    return if (match != null) {
        ParsedTaskHeadline(headline = match.groupValues[2].trim(), meta = match.groupValues[1].trim())
    } else {
        ParsedTaskHeadline(headline = raw.trim(), meta = null)
    }
}

private val VOICE_SOURCE_TYPES = setOf("audio", "voice", "microphone", "system_audio", "imported_audio", "mobile_audio")
private val VOICE_ENTRY_TYPES = setOf("audio", "voice", "voice_note")

fun isVoiceTimelineItem(item: MobileTimelineItem): Boolean {
    val src = item.source_type.lowercase()
    val et = item.entry_type.lowercase()
    if (src in VOICE_SOURCE_TYPES || et in VOICE_ENTRY_TYPES) return true
    return et == "work_event" && item.tags.any { it == "语音" || it == "录音" }
}

fun entryTypeLabel(entryType: String): String = when (entryType.lowercase()) {
    "decision" -> "决策"
    "milestone" -> "里程碑"
    "meeting" -> "会议"
    "todo" -> "待办"
    "audio", "voice", "voice_note" -> "语音"
    "screen" -> "屏幕"
    "import", "import_doc", "import_batch", "document" -> "资料导入"
    "digest", "curated_digest" -> "梳理摘要"
    "work_event" -> "工作记录"
    else -> "手记"
}

fun timelineEntryBadgeLabel(item: MobileTimelineItem): String {
    val et = item.entry_type.lowercase()
    val src = item.source_type.lowercase()
    if (et == "todo" && (item.todo_status == "done" || item.todo_status == "completed")) return "已完成"
    if (isVoiceTimelineItem(item)) return "语音"
    if (src == "screen" || et == "screen") return "屏幕"
    if (src == "curated" || et == "curated_digest") return "梳理摘要"
    return entryTypeLabel(item.entry_type)
}

fun sourceTypeLabel(sourceType: String): String = when (sourceType.lowercase()) {
    "mobile" -> "手机记录"
    "mobile_audio" -> "手机语音"
    "desktop", "import", "document" -> "电脑同步"
    "audio", "voice", "microphone", "system_audio", "imported_audio" -> "语音转写"
    "screen" -> "窗口观察"
    "curated" -> "智能梳理"
    else -> "知识库"
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun KbTimelineCard(
    item: MobileTimelineItem,
    onClick: () -> Unit,
    onToggleTodo: ((Boolean) -> Unit)? = null,
    modifier: Modifier = Modifier,
    speakerClaim: SpeakerClaimRecord? = null,
    searchTokens: List<String> = emptyList(),
    searchPreview: String? = null,
) {
    val colors = MemoWeaveTheme.colors
    val isTodo = item.entry_type == "todo"
    val isDone = item.todo_status == "done" || item.todo_status == "completed"
    val isVoice = isVoiceTimelineItem(item)
    val (badgeBg, badgeFg) = when {
        isVoice -> colors.cyanSoft to colors.cyan
        item.source_type.equals("screen", ignoreCase = true) -> colors.indigoSoft to colors.indigo
        item.entry_type == "decision" -> colors.amberSurface to colors.amberText
        item.entry_type == "milestone" -> colors.violetSoft to colors.violet
        item.entry_type == "todo" -> if (isDone) colors.greenSurface to colors.green else colors.brandSoft to colors.brandDark
        item.entry_type in setOf("import", "import_doc", "import_batch", "document") -> colors.cyanSoft to colors.cyan
        item.entry_type == "meeting" -> colors.indigoSoft to colors.indigo
        else -> colors.brandSoft to colors.brandDark
    }

    Card(
        onClick = onClick,
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, if (item.archived) colors.disabledBorder else colors.border),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (isTodo && onToggleTodo != null) {
                    IconButton(
                        onClick = { onToggleTodo(!isDone) },
                        modifier = Modifier.size(26.dp).padding(top = 1.dp),
                    ) {
                        Icon(
                            if (isDone) MemoWeaveIcons.CheckCircle else MemoWeaveIcons.CircleOutline,
                            contentDescription = if (isDone) "标记未完成" else "标记完成",
                            tint = if (isDone) colors.green else colors.brand,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
                val displayTitle = sanitizeDisplayText(item.title).ifEmpty { item.title.trim() }
                Text(
                    text = buildHighlightedSearchText(displayTitle, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.titleMedium.copy(
                        color = if (isDone) colors.textMuted else colors.textPrimary,
                        fontWeight = FontWeight.SemiBold,
                        textDecoration = if (isDone) TextDecoration.LineThrough else TextDecoration.None,
                    ),
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Surface(shape = RoundedCornerShape(99.dp), color = badgeBg) {
                    Text(
                        timelineEntryBadgeLabel(item),
                        style = MaterialTheme.typography.labelSmall.copy(color = badgeFg),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        maxLines = 1,
                    )
                }
            }

            val snippet = searchPreview?.takeIf { it.isNotBlank() } ?: formatTimelineSnippet(item.body)
            if (snippet.isNotEmpty()) {
                Text(
                    text = buildHighlightedSearchText(snippet, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.textSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                val timeMeta = listOfNotNull(
                    item.occurred_time.takeIf { it.isNotBlank() },
                    sourceTypeLabel(item.source_type),
                ).joinToString(" · ")
                Text(timeMeta, style = MaterialTheme.typography.labelSmall, color = colors.textMuted)
                resolveSpeakerDisplay(speakerClaim, extractSpeakerTrackMeta(item))?.let { sp ->
                    MetaPill(
                        text = sp.label,
                        bg = if (sp.isRemote) colors.indigoSoft else colors.brandSoft,
                        fg = if (sp.isRemote) colors.indigo else colors.brandDark,
                    )
                    sp.claimBadge?.let { badge ->
                        SpeakerClaimStatusBadge(badge = badge, pending = sp.isPendingSync)
                    }
                }
                item.project_label?.takeIf { it.isNotBlank() }?.let { proj ->
                    MetaPill(text = proj, bg = colors.brandSoft, fg = colors.brandDark)
                }
                visibleTimelineTags(item.tags).take(2).forEach { tag ->
                    MetaPill(text = "#$tag", bg = colors.surfaceMuted, fg = colors.textSecondary)
                }
                if (item.archived) {
                    MetaPill(text = "已归档", bg = colors.surfaceMuted, fg = colors.textMuted)
                }
            }
        }
    }
}

@Composable
fun DesktopTodoCard(
    task: MobileTaskItem,
    doneOverride: Boolean?,
    onClick: () -> Unit,
    onToggleDone: () -> Unit,
    modifier: Modifier = Modifier,
    searchTokens: List<String> = emptyList(),
) {
    val colors = MemoWeaveTheme.colors
    val parsed = parseTaskHeadline(task.title)
    val isCand = task.is_candidate == true || task.state == "candidate"
    val isDone = doneOverride ?: (task.state == "completed" || task.state == "done")

    Card(
        onClick = onClick,
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(7.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                IconButton(
                    onClick = onToggleDone,
                    modifier = Modifier.size(26.dp).padding(top = 1.dp),
                ) {
                    Icon(
                        if (isDone) MemoWeaveIcons.CheckCircle else MemoWeaveIcons.CircleOutline,
                        contentDescription = if (isDone) "已处理待办" else "确认或完成待办",
                        tint = if (isDone) colors.green else colors.brand,
                        modifier = Modifier.size(20.dp),
                    )
                }
                Text(
                    buildHighlightedSearchText(parsed.headline, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.titleMedium.copy(
                        color = if (isDone) colors.textMuted else colors.textPrimary,
                        fontWeight = FontWeight.Medium,
                        textDecoration = if (isDone) TextDecoration.LineThrough else TextDecoration.None,
                    ),
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Surface(
                    shape = RoundedCornerShape(99.dp),
                    color = if (isDone) colors.greenSurface else if (isCand) colors.amberSurface else colors.brandSoft,
                ) {
                    Text(
                        if (isDone) "已完成" else formatMobileTaskStateLabel(task.state, isCand),
                        style = MaterialTheme.typography.labelSmall.copy(
                            color = if (isDone) colors.green else if (isCand) colors.amberText else colors.brandDark,
                        ),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        maxLines = 1,
                    )
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth().padding(start = 34.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                parsed.meta?.let { meta ->
                    MetaPill(text = meta, bg = colors.surfaceMuted, fg = colors.textSecondary)
                }
                task.due_display?.takeIf { it.isNotBlank() }?.let { due ->
                    MetaPill(text = "截止 $due", bg = colors.amberSurface, fg = colors.amberText)
                }
            }
        }
    }
}

@Composable
fun SyncedDesktopEventCard(
    title: String,
    summary: String?,
    timeLabel: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    searchTokens: List<String> = emptyList(),
    searchPreview: String? = null,
) {
    val colors = MemoWeaveTheme.colors
    Card(
        onClick = onClick,
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    buildHighlightedSearchText(title, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.titleMedium.copy(
                        color = colors.textPrimary,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    modifier = Modifier.weight(1f),
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                MetaPill(text = "电脑事件", bg = colors.cyanSoft, fg = colors.cyan)
            }
            val snippet = searchPreview?.takeIf { it.isNotBlank() } ?: formatTimelineSnippet(summary)
            snippet.takeIf { it.isNotEmpty() }?.let {
                Text(
                    buildHighlightedSearchText(it, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.textSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(timeLabel, style = MaterialTheme.typography.labelSmall, color = colors.textMuted)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun LocalAudioRowCard(
    row: LocalTimelineRow,
    zone: ZoneId,
    durationText: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    speakerClaim: SpeakerClaimRecord? = null,
    offlineDraft: OfflineDraftRecord? = null,
    searchTokens: List<String> = emptyList(),
    searchPreview: String? = null,
) {
    val colors = MemoWeaveTheme.colors
    Card(
        onClick = onClick,
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                    Box(Modifier.size(8.dp).clip(CircleShape).background(colors.brand))
                    Text(
                        row.occurred?.atZone(zone)?.format(DateTimeFormatter.ofPattern("HH:mm:ss")) ?: "时间待核对",
                        style = MaterialTheme.typography.titleMedium.copy(
                            color = colors.textPrimary,
                            fontWeight = FontWeight.SemiBold,
                            fontFeatureSettings = "tnum",
                        ),
                    )
                }
                val (bg, fg, label) = when {
                    row.processed -> Triple(colors.greenSurface, colors.green, "电脑已整理")
                    row.onComputer -> Triple(colors.brandSoft, colors.brandDark, "电脑已保存")
                    row.isForeign -> Triple(colors.surfaceMuted, colors.textMuted, "原电脑录音")
                    else -> Triple(colors.amberSurface, colors.amberText, "待同步电脑")
                }
                MetaPill(text = label, bg = bg, fg = fg)
            }
            Text(
                "语音片段$durationText · ${if (row.onPhone) "手机已保存" else "原音已不在本机"}",
                style = MaterialTheme.typography.bodyMedium,
                color = colors.textSecondary,
            )
            offlineDraft?.let { draft ->
                MetaPill(text = draft.badge.ifBlank { OFFLINE_DRAFT_BADGE }, bg = colors.indigoSoft, fg = colors.indigo)
                val draftSnippet = searchPreview?.takeIf { it.isNotBlank() } ?: draft.draftText
                Text(
                    text = buildHighlightedSearchText(draftSnippet, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.textPrimary,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            speakerClaim?.let { claim ->
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    MetaPill(text = claim.personName, bg = colors.brandSoft, fg = colors.brandDark)
                    SpeakerClaimStatusBadge(
                        badge = if (claim.pending) "已认领 · 待同步" else "已认领 · 已同步",
                        pending = claim.pending,
                    )
                }
            }
        }
    }
}

@Composable
private fun MetaPill(text: String, bg: Color, fg: Color) {
    Surface(shape = RoundedCornerShape(99.dp), color = bg) {
        Text(
            text,
            style = MaterialTheme.typography.labelSmall.copy(color = fg),
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}


@Composable
fun OfflineDraftTimelineCard(
    draft: OfflineDraftRecord,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    searchTokens: List<String> = emptyList(),
    searchPreview: String? = null,
) {
    val colors = MemoWeaveTheme.colors
    Card(
        onClick = onClick,
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    "${draft.occurredDate} ${draft.occurredTime}".trim(),
                    style = MaterialTheme.typography.titleMedium.copy(
                        color = colors.textPrimary,
                        fontWeight = FontWeight.SemiBold,
                        fontFeatureSettings = "tnum",
                    ),
                )
                MetaPill(
                    text = draft.badge.ifBlank { OFFLINE_DRAFT_BADGE },
                    bg = colors.indigoSoft,
                    fg = colors.indigo,
                )
            }
            val body = searchPreview?.takeIf { it.isNotBlank() } ?: draft.draftText
            Text(
                text = buildHighlightedSearchText(body, searchTokens, colors.brandSoft, colors.brandDark),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.textPrimary,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                "本机离线识别草稿 · 连回电脑后将自动精校替换",
                style = MaterialTheme.typography.labelSmall,
                color = colors.textMuted,
            )
        }
    }
}

@Composable
fun VoiceBookmarkTimelineCard(
    bookmark: VoiceBookmark,
    zone: ZoneId,
    onDelete: () -> Unit,
    modifier: Modifier = Modifier,
    searchTokens: List<String> = emptyList(),
) {
    val colors = MemoWeaveTheme.colors
    val timeText = runCatching {
        Instant.ofEpochMilli(bookmark.createdMs).atZone(zone).format(DateTimeFormatter.ofPattern("HH:mm:ss"))
    }.getOrDefault("")
    val titleText = formatVoiceBookmarkCardTitle(bookmark)

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.amberBorder),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    MemoWeaveIcons.StarFilled,
                    contentDescription = null,
                    tint = colors.amber,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = buildHighlightedSearchText(titleText, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.titleMedium.copy(
                        color = colors.textPrimary,
                        fontWeight = FontWeight.SemiBold,
                        fontFeatureSettings = "tnum",
                    ),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = onDelete,
                    modifier = Modifier.size(28.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.Close,
                        contentDescription = "删除语音重点标记",
                        tint = colors.textMuted,
                        modifier = Modifier.size(15.dp),
                    )
                }
            }
            if (bookmark.note.isNotBlank()) {
                Text(
                    text = buildHighlightedSearchText(bookmark.note, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.textSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = if (timeText.isNotBlank()) "$timeText · 现场一键标记" else "现场一键标记",
                style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                color = colors.textMuted,
            )
        }
    }
}
