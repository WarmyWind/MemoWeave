package memoweave.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.sync.AutoSyncDisposition
import memoweave.sync.QueuedKbMutation
import memoweave.sync.SyncPowerDecision
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

enum class SyncQueueBannerTone {
    CALM_AMBER,
    OFFLINE_NEUTRAL,
}

data class SyncQueueSummary(
    val pendingTimelineAndTodo: Int,
    val pendingVoiceBookmarks: Int,
    val pendingGraphEdits: Int,
    val pendingAudioUploads: Int,
    val pendingChatDrafts: Int,
    val totalPending: Int,
    val tone: SyncQueueBannerTone,
    val headline: String,
    val detail: String,
    val showSyncAction: Boolean,
    val actionLabel: String?,
)

fun resolveSyncQueueSummary(
    pendingMutations: List<QueuedKbMutation>,
    pendingAudioUploads: Int,
    pendingChatDrafts: Int,
    paired: Boolean,
    syncBusy: Boolean,
    lastSyncFailed: Boolean,
    lastSyncClock: String?,
    lastMutationError: String? = null,
    powerDecision: SyncPowerDecision? = null,
): SyncQueueSummary? {
    var bookmarkCount = 0
    var graphCount = 0
    var timelineCount = 0
    for (m in pendingMutations) {
        when (m.op) {
            "add_voice_bookmark" -> bookmarkCount++
            "create_node", "update_node", "delete_node" -> graphCount++
            else -> timelineCount++
        }
    }
    val safeAudio = pendingAudioUploads.coerceAtLeast(0)
    val safeDrafts = pendingChatDrafts.coerceAtLeast(0)
    val total = timelineCount + bookmarkCount + graphCount + safeAudio + safeDrafts
    val cleanError = lastMutationError?.trim()?.takeIf { it.isNotEmpty() }

    if (total == 0 && cleanError == null && !(paired && lastSyncFailed)) {
        return null
    }

    val parts = buildList {
        if (timelineCount > 0) add("$timelineCount 条记录")
        if (bookmarkCount > 0) add("$bookmarkCount 条重点标记")
        if (graphCount > 0) add("$graphCount 项图谱修改")
        if (safeAudio > 0) add("$safeAudio 段录音")
        if (safeDrafts > 0) add("$safeDrafts 条备忘")
    }
    val breakdown = parts.joinToString(" · ")

    if (cleanError != null && total == 0) {
        return SyncQueueSummary(
            pendingTimelineAndTodo = 0,
            pendingVoiceBookmarks = 0,
            pendingGraphEdits = 0,
            pendingAudioUploads = 0,
            pendingChatDrafts = 0,
            totalPending = 0,
            tone = SyncQueueBannerTone.CALM_AMBER,
            headline = "部分离线修改未应用到电脑",
            detail = cleanError,
            showSyncAction = paired && !syncBusy,
            actionLabel = if (paired && !syncBusy) "重新同步" else null,
        )
    }

    if (!paired) {
        return SyncQueueSummary(
            pendingTimelineAndTodo = timelineCount,
            pendingVoiceBookmarks = bookmarkCount,
            pendingGraphEdits = graphCount,
            pendingAudioUploads = safeAudio,
            pendingChatDrafts = safeDrafts,
            totalPending = total,
            tone = SyncQueueBannerTone.OFFLINE_NEUTRAL,
            headline = "本机已保存 $total 项内容",
            detail = "$breakdown · 配对电脑后自动同步，离线可随时查看与搜索",
            showSyncAction = false,
            actionLabel = null,
        )
    }

    val meteredDeferred = powerDecision?.disposition == AutoSyncDisposition.DEFER_METERED_CELLULAR
    val lowBatteryDeferred = powerDecision?.disposition == AutoSyncDisposition.DEFER_LOW_BATTERY

    val headline = when {
        total > 0 && meteredDeferred -> "有 $total 项待同步 · 移动网络暂存中"
        total > 0 && lowBatteryDeferred -> "有 $total 项待同步 · 低电量暂缓自动同步"
        total > 0 && lastSyncFailed -> "有 $total 项待同步 · 电脑暂未连通"
        total > 0 -> "有 $total 项待同步到电脑"
        else -> "电脑暂未连通 · 离线记录照常保存"
    }

    val detail = buildString {
        if (breakdown.isNotEmpty()) {
            append(breakdown)
            append(" · ")
        }
        when {
            meteredDeferred -> append("已安全保存在本机，回到 Wi-Fi 后自动同步")
            lowBatteryDeferred -> append("已安全保存在本机，充电或手动点击后立即同步")
            lastSyncFailed -> append("确认电脑已开启局域网监听且在同一 Wi-Fi 下即可同步")
            !lastSyncClock.isNullOrBlank() -> append("上次同步 $lastSyncClock · 回到局域网自动同步")
            else -> append("回到局域网后自动同步，也可手动立即同步")
        }
        if (cleanError != null) {
            append("（$cleanError）")
        }
    }

    return SyncQueueSummary(
        pendingTimelineAndTodo = timelineCount,
        pendingVoiceBookmarks = bookmarkCount,
        pendingGraphEdits = graphCount,
        pendingAudioUploads = safeAudio,
        pendingChatDrafts = safeDrafts,
        totalPending = total,
        tone = SyncQueueBannerTone.CALM_AMBER,
        headline = headline,
        detail = detail,
        showSyncAction = !syncBusy,
        actionLabel = if (!syncBusy) "立即同步" else null,
    )
}

@Composable
fun SyncQueueStatusBanner(
    summary: SyncQueueSummary,
    onSyncNow: () -> Unit,
    onDismissError: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val isAmber = summary.tone == SyncQueueBannerTone.CALM_AMBER
    val bg = if (isAmber) colors.amberSurface else colors.surfaceMuted
    val border = if (isAmber) colors.amberBorder else colors.border
    val accent = if (isAmber) colors.amberText else colors.textPrimary
    val iconTint = if (isAmber) colors.amber else colors.brand

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = bg,
        border = BorderStroke(1.dp, border),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = if (isAmber) MemoWeaveIcons.AlertCircle else MemoWeaveIcons.Shield,
                contentDescription = null,
                tint = iconTint,
                modifier = Modifier.size(16.dp),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = summary.headline,
                    style = MaterialTheme.typography.labelLarge.copy(
                        color = accent,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = summary.detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.textSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (summary.showSyncAction && summary.actionLabel != null) {
                OutlinedButton(
                    onClick = onSyncNow,
                    shape = RoundedCornerShape(9.dp),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                    modifier = Modifier.heightIn(min = 34.dp),
                    border = BorderStroke(1.dp, if (isAmber) colors.amberBorder else colors.brandBorder),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = accent),
                ) {
                    Text(
                        summary.actionLabel,
                        style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                        maxLines = 1,
                    )
                }
            } else if (onDismissError != null && summary.totalPending == 0) {
                IconButton(onClick = onDismissError, modifier = Modifier.size(28.dp)) {
                    Icon(
                        MemoWeaveIcons.Close,
                        contentDescription = "关闭提示",
                        tint = colors.textMuted,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
        }
    }
}
