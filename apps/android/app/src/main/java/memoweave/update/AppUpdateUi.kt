package memoweave.update

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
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
import memoweave.BuildConfig
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@Composable
fun AppUpdatePushBanner(
    state: AppUpdateUiState,
    onOpenUpdateSettings: () -> Unit,
    onDownloadAndInstall: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    AnimatedVisibility(
        visible = state.bannerVisible && state.info != null,
        enter = fadeIn() + slideInVertically { -it / 2 },
        exit = fadeOut() + slideOutVertically { -it / 2 },
        modifier = modifier,
    ) {
        val info = state.info ?: return@AnimatedVisibility
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 4.dp),
            shape = RoundedCornerShape(14.dp),
            color = colors.surface,
            border = BorderStroke(1.dp, colors.brandBorder),
        ) {
            Column(Modifier.fillMaxWidth()) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(2.5.dp)
                        .background(Brush.horizontalGradient(listOf(colors.brand, colors.weave))),
                )
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.Sparkles,
                        contentDescription = null,
                        tint = colors.brand,
                        modifier = Modifier.size(18.dp),
                    )
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            "发现新版本 v${info.latestVersion}",
                            style = MaterialTheme.typography.labelLarge.copy(
                                fontWeight = FontWeight.SemiBold,
                                color = colors.textPrimary,
                            ),
                            maxLines = 1,
                        )
                        val firstLine = info.releaseNotes
                            ?.lineSequence()
                            ?.map { it.trim().trimStart('#', '-', '*', ' ') }
                            ?.firstOrNull { it.isNotEmpty() }
                            ?: "来自 GitHub 官方仓库 ${OfficialUpdateChannel.GITHUB_REPO}"
                        Text(
                            firstLine,
                            style = MaterialTheme.typography.bodySmall.copy(color = colors.textSecondary),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    FilledTonalButton(
                        onClick = if (info.canAutoInstallInApp) onDownloadAndInstall else onOpenUpdateSettings,
                        enabled = !state.downloading,
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 0.dp),
                        modifier = Modifier.height(34.dp),
                        shape = RoundedCornerShape(9.dp),
                        colors = ButtonDefaults.filledTonalButtonColors(
                            containerColor = colors.brand,
                            contentColor = colors.onBrand,
                        ),
                    ) {
                        Text(
                            when {
                                state.downloading -> "${state.downloadProgress}%"
                                info.canAutoInstallInApp -> "升级"
                                else -> "查看"
                            },
                            style = MaterialTheme.typography.labelMedium,
                            maxLines = 1,
                        )
                    }
                    IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
                        Icon(
                            MemoWeaveIcons.Close,
                            contentDescription = "忽略此版本",
                            tint = colors.textMuted,
                            modifier = Modifier.size(15.dp),
                        )
                    }
                }
            }
        }
    }
}

private fun formatCheckTime(ms: Long): String {
    if (ms <= 0L) return "尚未检查"
    return runCatching {
        Instant.ofEpochMilli(ms)
            .atZone(ZoneId.systemDefault())
            .format(DateTimeFormatter.ofPattern("MM-dd HH:mm"))
    }.getOrDefault("刚刚")
}

@Composable
fun AppUpdateSettingsCard(
    state: AppUpdateUiState,
    onToggleAutoCheck: (Boolean) -> Unit,
    onCheckNow: () -> Unit,
    onDownloadAndInstall: () -> Unit,
    onOpenReleasePage: () -> Unit,
    onDismissVersion: () -> Unit,
    onSelectMirrorMode: (String) -> Unit = {},
    onProbeMirrors: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, if (state.hasPendingUpdate) colors.brandBorder else colors.border),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        "软件更新与自动推送",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                    )
                    Text(
                        "当前版本 v${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}) · ${OfficialUpdateChannel.GITHUB_REPO}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textMuted,
                    )
                }
                OutlinedButton(
                    onClick = onCheckNow,
                    enabled = !state.checking && !state.downloading,
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Text(
                        if (state.checking) "检查中…" else "检查更新",
                        style = MaterialTheme.typography.labelMedium.copy(color = colors.textPrimary),
                    )
                }
            }

            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
                color = colors.surfaceMuted,
                border = BorderStroke(1.dp, colors.border),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            "自动检查并推送新版本",
                            style = MaterialTheme.typography.labelLarge.copy(
                                fontWeight = FontWeight.Medium,
                                color = colors.textPrimary,
                            ),
                        )
                        Text(
                            "定期检查 GitHub Releases，有新版时推送横幅与通知 · 上次检查：${formatCheckTime(state.lastCheckedAtMs)}",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.textMuted,
                        )
                    }
                    Switch(
                        checked = state.autoCheckEnabled,
                        onCheckedChange = onToggleAutoCheck,
                        colors = SwitchDefaults.colors(
                            checkedThumbColor = colors.onBrand,
                            checkedTrackColor = colors.brand,
                            uncheckedThumbColor = colors.surface,
                            uncheckedTrackColor = colors.switchUncheckedTrack,
                        ),
                    )
                }
            }

            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
                color = colors.surfaceMuted,
                border = BorderStroke(1.dp, colors.border),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                "中国大陆加速节点",
                                style = MaterialTheme.typography.labelLarge.copy(
                                    fontWeight = FontWeight.Medium,
                                    color = colors.textPrimary,
                                ),
                            )
                            Text(
                                "当前：${state.activeMirrorLabel}${state.activeMirrorLatencyMs?.let { "（${it}ms）" } ?: ""} · 强制 SHA-256 校验",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                            )
                        }
                        OutlinedButton(
                            onClick = onProbeMirrors,
                            enabled = !state.probingMirrors && !state.downloading,
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                            shape = RoundedCornerShape(9.dp),
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Text(
                                if (state.probingMirrors) "测速中…" else "测速优选",
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.textPrimary),
                            )
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        val quickModes = listOf(
                            "auto" to "自动优选",
                            "direct" to "官方直连",
                            "node:cn-ghproxy-org" to "大陆主线",
                        )
                        quickModes.forEach { (modeKey, label) ->
                            val selected = state.mirrorMode == modeKey
                            FilterChip(
                                selected = selected,
                                onClick = { onSelectMirrorMode(modeKey) },
                                label = { Text(label, style = MaterialTheme.typography.labelSmall) },
                                colors = FilterChipDefaults.filterChipColors(
                                    selectedContainerColor = colors.brandSoft,
                                    selectedLabelColor = colors.brandDark,
                                    labelColor = colors.textSecondary,
                                ),
                            )
                        }
                    }
                }
            }

            state.info?.let { info ->
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = if (info.updateAvailable) colors.brandSoft else colors.surfaceMuted,
                    border = BorderStroke(1.dp, if (info.updateAvailable) colors.brandBorder else colors.border),
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            info.message,
                            style = MaterialTheme.typography.labelLarge.copy(
                                fontWeight = FontWeight.SemiBold,
                                color = if (info.updateAvailable) colors.brandDark else colors.textPrimary,
                            ),
                        )
                        if (!info.releaseNotes.isNullOrBlank()) {
                            Text(
                                info.releaseNotes.trim(),
                                style = MaterialTheme.typography.bodySmall.copy(color = colors.textSecondary),
                                maxLines = 6,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (state.downloading) {
                            LinearProgressIndicator(
                                progress = { (state.downloadProgress / 100f).coerceIn(0f, 1f) },
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(6.dp)
                                    .clip(RoundedCornerShape(99.dp)),
                                color = colors.brand,
                                trackColor = colors.border,
                            )
                            Text(
                                "正在下载安装包 ${state.downloadProgress}%…",
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.textSecondary,
                            )
                        }
                        val preflight = if (info.updateAvailable) evaluateInAppInstallPreflight(info) else null
                        if (preflight is InAppInstallPreflight.RefusedOpenBrowser) {
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(10.dp),
                                color = colors.amberSurface,
                                border = BorderStroke(1.dp, colors.amberBorder),
                            ) {
                                Text(
                                    preflight.reasonMessage,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.amberText,
                                    modifier = Modifier.padding(10.dp),
                                )
                            }
                        }
                        if (info.updateAvailable) {
                            val canAutoInstall = preflight is InAppInstallPreflight.Allowed
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Button(
                                    onClick = if (canAutoInstall) onDownloadAndInstall else onOpenReleasePage,
                                    enabled = !state.downloading,
                                    modifier = Modifier.weight(1f),
                                    shape = RoundedCornerShape(10.dp),
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = colors.brand,
                                        contentColor = colors.onBrand,
                                    ),
                                ) {
                                    Text(if (canAutoInstall) "下载并安装" else "前往 GitHub 下载")
                                }
                                if (state.bannerVisible) {
                                    OutlinedButton(
                                        onClick = onDismissVersion,
                                        shape = RoundedCornerShape(10.dp),
                                        border = BorderStroke(1.dp, colors.border),
                                    ) {
                                        Text("忽略", color = colors.textSecondary)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            state.statusNotice?.takeIf { state.info == null || it != state.info.message }?.let { msg ->
                Text(msg, style = MaterialTheme.typography.bodySmall, color = colors.textSecondary)
            }
            val inlinePreflightMsg = state.info
                ?.takeIf { it.updateAvailable }
                ?.let { evaluateInAppInstallPreflight(it) as? InAppInstallPreflight.RefusedOpenBrowser }
                ?.reasonMessage
            state.error?.takeIf { it != inlinePreflightMsg }?.let { err ->
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.amberSurface,
                    border = BorderStroke(1.dp, colors.amberBorder),
                ) {
                    Text(
                        err,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.amberText,
                        modifier = Modifier.padding(10.dp),
                    )
                }
            }
        }
    }
}
