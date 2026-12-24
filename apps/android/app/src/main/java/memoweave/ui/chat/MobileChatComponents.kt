package memoweave.ui.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

fun formatDesktopSessionSubtitle(
    session: DesktopSessionCard,
    zone: ZoneId = ZoneId.systemDefault(),
): String {
    val cleanTitle = session.title.trim()
    val cleanPreview = session.preview?.trim().orEmpty()
    val isDuplicate = cleanPreview.isEmpty() ||
        cleanPreview.equals(cleanTitle, ignoreCase = true) ||
        (cleanTitle.length >= 6 && cleanPreview.startsWith(cleanTitle, ignoreCase = true) && cleanPreview.length <= cleanTitle.length + 2)
    if (!isDuplicate) return cleanPreview
    if (session.updatedAtMs > 0L) {
        val formatted = runCatching {
            Instant.ofEpochMilli(session.updatedAtMs)
                .atZone(zone)
                .format(DateTimeFormatter.ofPattern("MM-dd HH:mm"))
        }.getOrNull()
        if (!formatted.isNullOrBlank()) return "更新于 $formatted"
    }
    return if (session.backend.isNotBlank()) session.backend else "点击继续对话"
}

data class StarterPrompt(val label: String, val prompt: String)

val DEFAULT_STARTER_PROMPTS = listOf(
    StarterPrompt("总结刚才录音", "帮我总结刚才录音里的关键工作事项和下一步待办"),
    StarterPrompt("今日待办", "今天有哪些待办"),
    StarterPrompt("查看采集状态", "查看采集状态"),
    StarterPrompt("开启主动感知", "开启主动感知"),
    StarterPrompt("切换深色模式", "切换深色模式"),
    StarterPrompt("同步到电脑", "同步到电脑"),
)

fun starterPromptsFor(isDark: Boolean, proactiveEnabled: Boolean): List<StarterPrompt> = listOf(
    StarterPrompt("总结刚才录音", "帮我总结刚才录音里的关键工作事项和下一步待办"),
    StarterPrompt("今日待办", "今天有哪些待办"),
    StarterPrompt("查看采集状态", "查看采集状态"),
    if (proactiveEnabled) {
        StarterPrompt("关闭主动感知", "关闭主动感知")
    } else {
        StarterPrompt("开启主动感知", "开启主动感知")
    },
    if (isDark) {
        StarterPrompt("切换浅色模式", "切换浅色模式")
    } else {
        StarterPrompt("切换深色模式", "切换深色模式")
    },
    StarterPrompt("同步到电脑", "同步到电脑"),
)

@Composable
fun StarterPromptChipRow(
    prompts: List<StarterPrompt>,
    onSelect: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    LazyRow(
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(prompts, key = { it.label }) { item ->
            Surface(
                onClick = { onSelect(item.prompt) },
                shape = RoundedCornerShape(99.dp),
                color = colors.surface,
                border = BorderStroke(1.dp, colors.border),
            ) {
                Text(
                    item.label,
                    style = MaterialTheme.typography.labelMedium.copy(color = colors.textPrimary),
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
fun RecentDesktopSessionsStrip(
    sessions: List<DesktopSessionCard>,
    onSelectSession: (DesktopSessionCard) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (sessions.isEmpty()) return
    val colors = MemoWeaveTheme.colors
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            "最近电脑对话",
            style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted),
            modifier = Modifier.padding(horizontal = 16.dp),
        )
        LazyRow(
            contentPadding = PaddingValues(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(sessions.take(8), key = { it.id }) { session ->
                Surface(
                    onClick = { onSelectSession(session) },
                    shape = RoundedCornerShape(12.dp),
                    color = colors.surface,
                    border = BorderStroke(1.dp, colors.border),
                    modifier = Modifier.widthIn(min = 148.dp, max = 216.dp),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 11.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(3.dp),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                session.title.ifBlank { "电脑对话" },
                                style = MaterialTheme.typography.labelMedium.copy(
                                    color = colors.textPrimary,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            Text(
                                "${session.turnCount}轮",
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted),
                            )
                        }
                        val subtitle = formatDesktopSessionSubtitle(session)
                        Text(
                            subtitle,
                            style = MaterialTheme.typography.bodySmall.copy(color = colors.textSecondary),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun MobileChatEmptyState(
    paired: Boolean,
    prompts: List<StarterPrompt> = DEFAULT_STARTER_PROMPTS,
    onSelectPrompt: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 20.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            modifier = Modifier
                .size(48.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(Brush.linearGradient(listOf(colors.brandSoft, colors.weaveSoft)))
                .border(1.dp, colors.brandBorder, RoundedCornerShape(14.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                MemoWeaveIcons.Sparkles,
                contentDescription = null,
                tint = colors.brand,
                modifier = Modifier.size(22.dp),
            )
        }
        Text(
            "织记随身对话",
            style = MaterialTheme.typography.titleLarge.copy(
                color = colors.textPrimary,
                fontWeight = FontWeight.SemiBold,
            ),
        )
        Text(
            if (paired) {
                "已连接电脑配对配置：直接提问工作记忆、远程控制电脑设置，或在离线时记下多条备忘。"
            } else {
                "随时记下多条工作备忘，也可以直接用自然语言控制手机主动感知、录音或切换深色模式。"
            },
            style = MaterialTheme.typography.bodyMedium.copy(color = colors.textSecondary),
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Spacer(Modifier.height(4.dp))
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            prompts.chunked(2).forEach { row ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    row.forEach { item ->
                        Surface(
                            onClick = { onSelectPrompt(item.prompt) },
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 46.dp),
                            shape = RoundedCornerShape(12.dp),
                            color = colors.surface,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 12.dp),
                                contentAlignment = Alignment.CenterStart,
                            ) {
                                Text(
                                    item.label,
                                    style = MaterialTheme.typography.labelMedium.copy(
                                        color = colors.textPrimary,
                                        fontWeight = FontWeight.Medium,
                                    ),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                    if (row.size == 1) Spacer(Modifier.weight(1f))
                }
            }
        }
    }
}

@Composable
fun MobileChatBubble(
    item: MobileChatItem,
    paired: Boolean,
    onCopy: (String) -> Unit,
    onRetrySync: (MobileChatItem) -> Unit,
    onDelete: (MobileChatItem) -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val clock = formatClockTime(item.updatedAtIso)

    if (item.role == ChatItemRole.USER) {
        Column(
            modifier = Modifier.fillMaxWidth(),
            horizontalAlignment = Alignment.End,
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Surface(
                shape = RoundedCornerShape(topStart = 18.dp, topEnd = 6.dp, bottomStart = 18.dp, bottomEnd = 18.dp),
                color = if (item.syncState == ChatSyncState.PENDING_SYNC || item.syncState == ChatSyncState.VOICE_MEMO) {
                    colors.surfaceElevated
                } else {
                    colors.userBubble
                },
                border = if (item.syncState == ChatSyncState.PENDING_SYNC || item.syncState == ChatSyncState.VOICE_MEMO) {
                    BorderStroke(1.dp, colors.brandBorder)
                } else {
                    null
                },
                modifier = Modifier.widthIn(max = 316.dp),
            ) {
                Column(Modifier.padding(horizontal = 14.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        item.text,
                        style = MaterialTheme.typography.bodyLarge.copy(
                            color = if (item.syncState == ChatSyncState.PENDING_SYNC || item.syncState == ChatSyncState.VOICE_MEMO) {
                                colors.textPrimary
                            } else {
                                colors.onUserBubble
                            },
                        ),
                    )
                    item.referenceDate?.takeIf { it.isNotBlank() }?.let { refDate ->
                        Text(
                            "参考日期 $refDate",
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = if (item.syncState == ChatSyncState.PENDING_SYNC || item.syncState == ChatSyncState.VOICE_MEMO) {
                                    colors.textMuted
                                } else {
                                    colors.onUserBubble.copy(alpha = 0.78f)
                                },
                            ),
                        )
                    }
                }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(horizontal = 4.dp),
            ) {
                SyncBadgeChip(item.syncState)
                if (clock.isNotEmpty()) {
                    Text(clock, style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted))
                }
                if (paired && (item.syncState == ChatSyncState.PENDING_SYNC || item.syncState == ChatSyncState.VOICE_MEMO)) {
                    TextButton(
                        onClick = { onRetrySync(item) },
                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                        modifier = Modifier.height(26.dp),
                    ) {
                        Text("发到电脑", style = MaterialTheme.typography.labelSmall.copy(color = colors.brand))
                    }
                }
                IconButton(onClick = { onCopy(item.text) }, modifier = Modifier.size(26.dp)) {
                    Icon(MemoWeaveIcons.Copy, contentDescription = "复制", tint = colors.textMuted, modifier = Modifier.size(14.dp))
                }
                IconButton(onClick = { onDelete(item) }, modifier = Modifier.size(26.dp)) {
                    Icon(MemoWeaveIcons.Trash, contentDescription = "删除", tint = colors.textMuted, modifier = Modifier.size(14.dp))
                }
            }
        }
    } else {
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(topStart = 6.dp, topEnd = 18.dp, bottomStart = 18.dp, bottomEnd = 18.dp),
            color = colors.assistantBubble,
            border = BorderStroke(1.dp, colors.border),
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(MemoWeaveIcons.Sparkles, contentDescription = null, tint = colors.brand, modifier = Modifier.size(14.dp))
                    Text(
                        item.provider ?: "织记助手",
                        style = MaterialTheme.typography.labelMedium.copy(
                            color = colors.textSecondary,
                            fontWeight = FontWeight.SemiBold,
                        ),
                    )
                    item.actionSummary?.takeIf { it.isNotBlank() }?.let { summary ->
                        Surface(
                            shape = RoundedCornerShape(99.dp),
                            color = colors.greenSurface,
                            border = BorderStroke(1.dp, colors.greenBorder),
                        ) {
                            Text(
                                summary,
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.green),
                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    Spacer(Modifier.weight(1f))
                    if (clock.isNotEmpty()) {
                        Text(clock, style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted))
                    }
                }
                MarkdownAnnotatedText(
                    markdown = item.text,
                    style = MaterialTheme.typography.bodyLarge,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(
                        onClick = { onCopy(item.text) },
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                        modifier = Modifier.height(28.dp),
                    ) {
                        Icon(MemoWeaveIcons.Copy, contentDescription = null, tint = colors.textMuted, modifier = Modifier.size(13.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("复制", style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted))
                    }
                    TextButton(
                        onClick = { onDelete(item) },
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                        modifier = Modifier.height(28.dp),
                    ) {
                        Icon(MemoWeaveIcons.Trash, contentDescription = null, tint = colors.textMuted, modifier = Modifier.size(13.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("删除", style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted))
                    }
                }
            }
        }
    }
}

@Composable
private fun SyncBadgeChip(syncState: ChatSyncState) {
    val colors = MemoWeaveTheme.colors
    val (label, textColor, bgColor) = when (syncState) {
        ChatSyncState.SYNCED_DESKTOP -> Triple("✓ 已同步到电脑", colors.green, colors.greenSurface)
        ChatSyncState.PENDING_SYNC -> Triple("待同步", colors.amberText, colors.amberSurface)
        ChatSyncState.LOCAL_ONLY -> Triple("本机执行", colors.brandDark, colors.brandSoft)
        ChatSyncState.SENDING -> Triple("发送中…", colors.brandDark, colors.brandSoft)
        ChatSyncState.VOICE_MEMO -> Triple("语音备忘 · 待同步", colors.brandDark, colors.brandSoft)
    }
    Surface(shape = RoundedCornerShape(99.dp), color = bgColor) {
        Text(
            label,
            style = MaterialTheme.typography.labelSmall.copy(color = textColor),
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}
