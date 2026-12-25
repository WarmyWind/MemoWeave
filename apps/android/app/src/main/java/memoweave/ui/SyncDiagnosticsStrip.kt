package memoweave.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.cache.SyncedAudioStorageStats
import memoweave.sync.KbSyncModeKind
import memoweave.sync.PhoneSyncStatus
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import java.util.Locale

/** Formats elapsed time since last successful sync into calm, jargon-free Chinese copy. */
fun formatRelativeSyncTime(
    lastSuccessElapsedMs: Long?,
    nowElapsedMs: Long,
    lastSyncClock: String?,
): String {
    if (lastSuccessElapsedMs == null) {
        return if (!lastSyncClock.isNullOrBlank()) "上次 $lastSyncClock" else "尚未同步"
    }
    val deltaSec = ((nowElapsedMs - lastSuccessElapsedMs) / 1000L).coerceAtLeast(0L)
    return when {
        deltaSec < 45L -> "刚刚"
        deltaSec < 3600L -> "${deltaSec / 60L} 分钟前"
        deltaSec < 86400L -> "${deltaSec / 3600L} 小时前"
        !lastSyncClock.isNullOrBlank() -> "上次 $lastSyncClock"
        else -> "${deltaSec / 86400L} 天前"
    }
}

fun formatStorageBytes(bytes: Long): String {
    val safe = bytes.coerceAtLeast(0L)
    return when {
        safe < 1024L -> "${safe} B"
        safe < 1024L * 1024L -> "${(safe + 512L) / 1024L} KB"
        safe < 1024L * 1024L * 1024L -> String.format(Locale.ROOT, "%.1f MB", safe / (1024.0 * 1024.0))
        else -> String.format(Locale.ROOT, "%.2f GB", safe / (1024.0 * 1024.0 * 1024.0))
    }
}

/** Calm, jargon-free sync mode summary (never exposes raw protocol/hash terms). */
fun resolveSyncModeLabel(mode: KbSyncModeKind, paired: Boolean): String = when {
    !paired -> "离线本机模式"
    mode == KbSyncModeKind.DELTA_NOT_MODIFIED -> "轻量同步 · 已是最新"
    mode == KbSyncModeKind.DELTA_INCREMENTAL -> "轻量同步 · 仅传变更"
    mode == KbSyncModeKind.FULL_SNAPSHOT -> "完整知识库同步"
    else -> "等待首次同步"
}

@Composable
fun SyncDiagnosticsCard(
    sync: PhoneSyncStatus,
    nowElapsedMs: Long,
    storageStats: SyncedAudioStorageStats,
    cleaning: Boolean,
    cleanupFeedback: String?,
    onCleanupSyncedAudio: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val relativeTime = formatRelativeSyncTime(sync.lastSuccessElapsedMs, nowElapsedMs, sync.lastSyncClock)
    val modeLabel = resolveSyncModeLabel(sync.lastKbSyncMode, sync.paired)
    val isLightweightMode = sync.paired &&
        (sync.lastKbSyncMode == KbSyncModeKind.DELTA_NOT_MODIFIED || sync.lastKbSyncMode == KbSyncModeKind.DELTA_INCREMENTAL)

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    modifier = Modifier.weight(1f).padding(end = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.Shield,
                        contentDescription = null,
                        tint = colors.brand,
                        modifier = Modifier.size(17.dp),
                    )
                    Text(
                        "同步状态与存储整理",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Surface(
                    shape = RoundedCornerShape(99.dp),
                    color = if (isLightweightMode) colors.brandSoft else colors.surfaceMuted,
                    border = BorderStroke(1.dp, if (isLightweightMode) colors.brandBorder else colors.border),
                ) {
                    Text(
                        modeLabel,
                        style = MaterialTheme.typography.labelSmall.copy(
                            color = if (isLightweightMode) colors.brandDark else colors.textSecondary,
                            fontWeight = FontWeight.Medium,
                        ),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        maxLines = 1,
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                DiagMetricCell(
                    label = "上次同步",
                    value = relativeTime,
                    modifier = Modifier.weight(1f),
                )
                DiagMetricCell(
                    label = "本机录音",
                    value = "${storageStats.totalClips} 段",
                    modifier = Modifier.weight(1f),
                )
                DiagMetricCell(
                    label = "缓存占用",
                    value = formatStorageBytes(storageStats.totalBytes),
                    modifier = Modifier.weight(1f),
                )
            }

            if (storageStats.cleanableSyncedClips > 0) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = colors.surfaceMuted,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            "可安全清理 ${storageStats.cleanableSyncedClips} 段电脑已整理录音（约 ${formatStorageBytes(storageStats.cleanableSyncedBytes)}）",
                            style = MaterialTheme.typography.bodySmall.copy(
                                color = colors.textPrimary,
                                fontWeight = FontWeight.Medium,
                            ),
                        )
                        Text(
                            "仅清理电脑已确认保存并完成转写整理的本机副本，未同步与待整理录音会永久保留。",
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.textMuted,
                        )
                        OutlinedButton(
                            onClick = onCleanupSyncedAudio,
                            enabled = !cleaning,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 42.dp)
                                .semantics {
                                    contentDescription = "清理 ${storageStats.cleanableSyncedClips} 段已整理缓存录音"
                                },
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, colors.brandBorder),
                            colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                        ) {
                            if (cleaning) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(14.dp),
                                    strokeWidth = 2.dp,
                                    color = colors.brand,
                                )
                                Spacer(Modifier.width(6.dp))
                                Text("正在安全清理…", maxLines = 1)
                            } else {
                                Icon(MemoWeaveIcons.CheckCircle, contentDescription = null, modifier = Modifier.size(15.dp))
                                Spacer(Modifier.width(6.dp))
                                Text(
                                    "一键清理已整理缓存（释放 ${formatStorageBytes(storageStats.cleanableSyncedBytes)}）",
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            } else {
                Text(
                    if (storageStats.totalClips == 0) {
                        "本机暂无待清理录音缓存。"
                    } else {
                        "当前 ${storageStats.preservedUnsyncedClips} 段本机录音正待同步或等待电脑整理，已安全保留。"
                    },
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.textMuted,
                )
            }

            cleanupFeedback?.takeIf { it.isNotBlank() }?.let { msg ->
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.greenSurface,
                    border = BorderStroke(1.dp, colors.greenBorder),
                ) {
                    Text(
                        msg,
                        style = MaterialTheme.typography.bodySmall.copy(color = colors.green),
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun DiagMetricCell(
    label: String,
    value: String,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(10.dp),
        color = colors.surfaceMuted,
        border = BorderStroke(1.dp, colors.border.copy(alpha = 0.7f)),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 6.dp, vertical = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                value,
                style = MaterialTheme.typography.labelLarge.copy(
                    fontWeight = FontWeight.SemiBold,
                    color = colors.textPrimary,
                    fontFeatureSettings = "tnum",
                ),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                label,
                style = MaterialTheme.typography.labelSmall,
                color = colors.textMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
