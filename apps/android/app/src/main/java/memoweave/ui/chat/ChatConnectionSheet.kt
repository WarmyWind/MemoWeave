package memoweave.ui.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.capture.CaptureStatus
import memoweave.sync.PhoneSyncStatus
import memoweave.ui.ConnectionIndicatorTone
import memoweave.ui.ConnectionPillState
import memoweave.ui.PairedSyncBannerTone
import memoweave.ui.resolvePairedSyncBannerState
import memoweave.ui.theme.AppThemeMode
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatConnectionSheet(
    pillState: ConnectionPillState,
    captureStatus: CaptureStatus,
    sync: PhoneSyncStatus,
    themeMode: AppThemeMode,
    onSelectTheme: (AppThemeMode) -> Unit,
    onToggleProactive: ((Boolean) -> Unit)?,
    onSyncNow: () -> Unit,
    onCancelSync: () -> Unit,
    onOpenFullSettings: () -> Unit,
    onScanQrToPair: (() -> Unit)? = null,
    onOpenPairing: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val dotColor = when (pillState.tone) {
        ConnectionIndicatorTone.RECORDING_RED -> colors.liveRed
        ConnectionIndicatorTone.STANDBY_BLUE -> colors.brand
        ConnectionIndicatorTone.SLEEPING_SLATE -> colors.indigo
        ConnectionIndicatorTone.HEALTHY_GREEN -> colors.green
        ConnectionIndicatorTone.WARNING_AMBER -> colors.amber
        ConnectionIndicatorTone.UNPAIRED_GREY -> colors.greyDot
    }

    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        contentColor = colors.textPrimary,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.border) },
        contentWindowInsets = { WindowInsets(0, 0, 0, 0) },
    ) {
        SyncDialogSystemBars(darkTheme = colors.isDark)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(
                    Modifier
                        .size(10.dp)
                        .clip(CircleShape)
                        .background(dotColor),
                )
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        pillState.label,
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                    )
                    Text(
                        pillState.detail,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textSecondary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                SheetMetricChip("待同步备忘", pillState.pendingDrafts, Modifier.weight(1f))
                SheetMetricChip("手机录音", captureStatus.savedOnPhone, Modifier.weight(1f))
                SheetMetricChip("电脑整理", captureStatus.processedOnPrimary, Modifier.weight(1f))
            }

            if (onToggleProactive != null) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = colors.surfaceMuted,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                memoweave.ui.PROACTIVE_PERCEPTION_TOGGLE_LABEL,
                                style = MaterialTheme.typography.labelLarge.copy(
                                    color = colors.textPrimary,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                            )
                            Text(
                                "检测到人声自动录制，静音不存空片",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                            )
                        }
                        Switch(
                            checked = captureStatus.proactiveEnabled,
                            onCheckedChange = onToggleProactive,
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = colors.onBrand,
                                checkedTrackColor = colors.brand,
                                uncheckedThumbColor = Color.White,
                                uncheckedTrackColor = colors.switchUncheckedTrack,
                                uncheckedBorderColor = Color.Transparent,
                            ),
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    "手机端外观",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.textMuted,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    AppThemeMode.entries.forEach { option ->
                        val selected = themeMode == option
                        Surface(
                            onClick = { onSelectTheme(option) },
                            modifier = Modifier.weight(1f),
                            shape = RoundedCornerShape(10.dp),
                            color = if (selected) colors.brandSoft else colors.surfaceMuted,
                            border = BorderStroke(1.dp, if (selected) colors.brand else colors.border),
                        ) {
                            Box(
                                modifier = Modifier.padding(vertical = 9.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    option.label,
                                    style = MaterialTheme.typography.labelMedium.copy(
                                        color = if (selected) colors.brandDark else colors.textSecondary,
                                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                    ),
                                )
                            }
                        }
                    }
                }
            }

            if (sync.busy) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = colors.brand)
                    Text(sync.text, style = MaterialTheme.typography.bodySmall, color = colors.textSecondary, modifier = Modifier.weight(1f))
                    OutlinedButton(onClick = onCancelSync) { Text("取消") }
                }
            } else if (sync.paired) {
                val banner = resolvePairedSyncBannerState(
                    sync = sync,
                    captureAllowed = pillState.isAuthorized,
                    pendingSyncCount = pillState.pendingDrafts,
                )
                val isWarning = banner.tone == PairedSyncBannerTone.WARNING_AMBER
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = if (isWarning) colors.amberSurface else colors.greenSurface,
                    border = BorderStroke(1.dp, if (isWarning) colors.amberBorder else colors.greenBorder),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            if (isWarning) MemoWeaveIcons.AlertCircle else MemoWeaveIcons.CheckCircle,
                            contentDescription = null,
                            tint = if (isWarning) colors.amber else colors.green,
                            modifier = Modifier.size(15.dp),
                        )
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                banner.headline,
                                style = MaterialTheme.typography.bodySmall.copy(
                                    color = if (isWarning) colors.amberText else colors.green,
                                    fontWeight = FontWeight.Medium,
                                ),
                            )
                            if (isWarning) {
                                banner.detail?.let { note ->
                                    Text(
                                        note,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = colors.textSecondary,
                                    )
                                }
                            }
                        }
                    }
                }
                Button(
                    onClick = onSyncNow,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
                ) {
                    Icon(MemoWeaveIcons.Refresh, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("现在同步（语音 + 备忘 + 图谱）")
                }
            } else {
                Button(
                    onClick = {
                        onDismiss()
                        (onScanQrToPair ?: onOpenFullSettings).invoke()
                    },
                    modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
                ) {
                    Icon(MemoWeaveIcons.QrCode, contentDescription = null, modifier = Modifier.size(17.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("扫码连接电脑")
                }
                OutlinedButton(
                    onClick = {
                        onDismiss()
                        (onOpenPairing ?: onOpenFullSettings).invoke()
                    },
                    modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(1.dp, colors.brandBorder),
                ) {
                    Icon(MemoWeaveIcons.Link, contentDescription = null, tint = colors.brand, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("输入 6 位同步码连接", color = colors.brandDark)
                }
            }

            TextButton(
                onClick = { onDismiss(); onOpenFullSettings() },
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Text("打开完整收音与配对设置", color = colors.textSecondary)
            }
            Spacer(Modifier.height(16.dp))
        }
    }
}

@Composable
private fun SheetMetricChip(label: String, value: Int, modifier: Modifier = Modifier) {
    val colors = MemoWeaveTheme.colors
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(10.dp),
        color = colors.surfaceMuted,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier.padding(vertical = 8.dp, horizontal = 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                value.toString(),
                style = MaterialTheme.typography.titleMedium.copy(
                    fontWeight = FontWeight.SemiBold,
                    color = colors.textPrimary,
                    fontFeatureSettings = "tnum",
                ),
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
