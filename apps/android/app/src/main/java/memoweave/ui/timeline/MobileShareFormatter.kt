package memoweave.ui.timeline

import android.app.Activity
import android.content.Context
import android.content.Intent
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkMomentTarget
import memoweave.capture.formatBookmarkOffset
import memoweave.capture.formatVoiceBookmarkCardTitle
import memoweave.syncwire.MobileTaskItem
import memoweave.syncwire.MobileTimelineItem
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

data class FormattedSharePayload(
    val subject: String,
    val text: String,
)

/**
 * Pure-JVM Chinese Markdown/Text formatter producing clean, jargon-free shareable snippets
 * for WeChat, Feishu, DingTalk, email, or notes via Android's native Share Sheet (`ACTION_SEND`).
 */
object MobileShareFormatter {
    private val EMPTY_BRACKETS = Regex("\\[\\s*]|【\\s*】")

    private fun cleanMultiline(raw: String?): String =
        raw.orEmpty()
            .replace(EMPTY_BRACKETS, "")
            .lines()
            .map { it.trimEnd() }
            .joinToString("\n")
            .trim()

    fun formatKbEntry(
        item: MobileTimelineItem,
        speakerLabel: String? = null,
        linkedNodeLabels: List<String> = emptyList(),
    ): FormattedSharePayload {
        val badge = timelineEntryBadgeLabel(item)
        val title = sanitizeDisplayText(item.title).ifEmpty { item.title.trim() }.ifEmpty { "织记记录" }
        val body = cleanMultiline(item.body)
        val timeLine = listOfNotNull(
            listOf(item.occurred_date.trim(), item.occurred_time.trim()).filter { it.isNotEmpty() }.joinToString(" ").takeIf { it.isNotEmpty() },
            sourceTypeLabel(item.source_type),
        ).joinToString(" · ")
        val tags = visibleTimelineTags(item.tags)
        val cleanNodes = linkedNodeLabels.map { it.trim() }.filter { it.isNotEmpty() }.distinct().take(6)

        val text = buildString {
            append("【").append(badge).append("】").append(title)
            if (timeLine.isNotEmpty()) {
                append("\n时间：").append(timeLine)
            }
            item.project_label?.trim()?.takeIf { it.isNotEmpty() }?.let { proj ->
                append("\n项目：").append(proj)
            }
            speakerLabel?.trim()?.takeIf { it.isNotEmpty() }?.let { sp ->
                append("\n说话人：").append(sp)
            }
            if (item.entry_type.equals("todo", ignoreCase = true)) {
                val done = item.todo_status == "done" || item.todo_status == "completed"
                append("\n状态：").append(if (done) "已完成" else "待处理")
            }
            if (body.isNotEmpty()) {
                append("\n\n").append(body)
            }
            if (tags.isNotEmpty()) {
                append("\n\n标签：").append(tags.joinToString(" ") { "#$it" })
            }
            if (cleanNodes.isNotEmpty()) {
                append("\n关联知识：").append(cleanNodes.joinToString("、"))
            }
            append("\n\n—— 整理自「织记」")
        }
        return FormattedSharePayload(subject = "【$badge】$title", text = text)
    }

    fun formatDesktopEvent(
        title: String,
        summary: String?,
        timeLabel: String,
    ): FormattedSharePayload {
        val cleanTitle = sanitizeDisplayText(title).ifEmpty { "电脑工作事件" }
        val cleanSummary = cleanMultiline(summary)
        val text = buildString {
            append("【工作事件】").append(cleanTitle)
            if (timeLabel.isNotBlank()) {
                append("\n时间：").append(timeLabel.trim())
            }
            if (cleanSummary.isNotEmpty()) {
                append("\n\n").append(cleanSummary)
            }
            append("\n\n—— 整理自「织记」")
        }
        return FormattedSharePayload(subject = cleanTitle, text = text)
    }

    fun formatDesktopTask(
        task: MobileTaskItem,
        done: Boolean,
    ): FormattedSharePayload {
        val parsed = parseTaskHeadline(task.title)
        val headline = sanitizeDisplayText(parsed.headline).ifEmpty { "待办事项" }
        val status = if (done) "已完成" else "待处理"
        val text = buildString {
            append("【待办·").append(status).append("】").append(headline)
            parsed.meta?.takeIf { it.isNotBlank() }?.let { meta ->
                append("\n相关人员/日期：").append(meta.trim())
            }
            task.due_display?.takeIf { it.isNotBlank() }?.let { due ->
                append("\n截止时间：").append(due.trim())
            }
            append("\n\n—— 整理自「织记」")
        }
        return FormattedSharePayload(subject = "【待办】$headline", text = text)
    }

    fun formatLocalAudio(
        timeLabel: String,
        durationText: String,
        statusLabel: String,
        speakerLabel: String? = null,
        offlineDraftText: String? = null,
    ): FormattedSharePayload {
        val cleanDraft = cleanMultiline(offlineDraftText)
        val header = "语音记录（${timeLabel.trim()}${durationText.trim()}）"
        val text = buildString {
            append("【语音记录】").append(timeLabel.trim()).append(durationText.trim())
            if (statusLabel.isNotBlank()) {
                append("\n状态：").append(statusLabel.trim())
            }
            speakerLabel?.trim()?.takeIf { it.isNotEmpty() }?.let { sp ->
                append("\n说话人：").append(sp)
            }
            if (cleanDraft.isNotEmpty()) {
                append("\n\n草稿内容：\n").append(cleanDraft)
            }
            append("\n\n—— 整理自「织记」")
        }
        return FormattedSharePayload(subject = header, text = text)
    }

    fun formatVoiceBookmark(
        bookmark: VoiceBookmark,
        zone: ZoneId = ZoneId.systemDefault(),
        correlatedMoment: VoiceBookmarkMomentTarget? = null,
    ): FormattedSharePayload {
        val catLabel = bookmark.categoryEnum.label
        val title = formatVoiceBookmarkCardTitle(bookmark)
        val offsetStr = formatBookmarkOffset(bookmark.offsetMs)
        val clockStr = runCatching {
            Instant.ofEpochMilli(bookmark.createdMs).atZone(zone)
                .format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss"))
        }.getOrDefault("")
        val cleanNote = cleanMultiline(bookmark.note)

        val text = buildString {
            append("【语音").append(catLabel).append("】").append(title)
            append("\n录音位置：").append(offsetStr)
            if (clockStr.isNotEmpty()) {
                append(" · ").append(clockStr)
            }
            if (cleanNote.isNotEmpty()) {
                append("\n\n备注要点：\n").append(cleanNote)
            }
            when (correlatedMoment) {
                is VoiceBookmarkMomentTarget.SyncedTranscript -> {
                    val trTitle = sanitizeDisplayText(correlatedMoment.item.title)
                        .ifEmpty { correlatedMoment.item.title.trim() }
                    if (trTitle.isNotEmpty()) {
                        append("\n\n关联转写：").append(trTitle)
                    }
                    correlatedMoment.matchedExcerpt?.trim()?.takeIf { it.isNotEmpty() }?.let { excerpt ->
                        append("\n> ").append(excerpt)
                    }
                }
                is VoiceBookmarkMomentTarget.LocalRecording -> {
                    correlatedMoment.draftText?.trim()?.takeIf { it.isNotEmpty() }?.let { draft ->
                        append("\n\n关联录音草稿：\n> ").append(draft.take(240))
                    }
                }
                null -> Unit
            }
            append("\n\n—— 整理自「织记」")
        }
        return FormattedSharePayload(subject = "【语音$catLabel】$title", text = text)
    }
}

/**
 * Opens Android's native Share Sheet (`Intent.ACTION_SEND`) with a formatted Chinese summary.
 * Returns `true` if a share target chooser was launched, `false` if no handler is available
 * (callers can gracefully copy to clipboard as fallback).
 */
fun launchAndroidShareSheet(
    context: Context,
    payload: FormattedSharePayload,
): Boolean {
    if (payload.text.isBlank()) return false
    val sendIntent = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_SUBJECT, payload.subject)
        putExtra(Intent.EXTRA_TEXT, payload.text)
    }
    val chooser = Intent.createChooser(sendIntent, "分享到…").apply {
        if (context !is Activity) {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
    }
    return runCatching {
        context.startActivity(chooser)
        true
    }.getOrDefault(false)
}
