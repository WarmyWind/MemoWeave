package memoweave.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import memoweave.sync.BackgroundSyncStatus
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

@Composable
fun LanAutoSyncSection(
    paired: Boolean,
    pairedEndpoint: String?,
    bgSyncStatus: BackgroundSyncStatus,
    scanning: Boolean,
    scanFeedback: String?,
    onToggleAutoSync: (Boolean) -> Unit,
    onDiscoverLan: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        HorizontalDivider(color = colors.border)

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    "后台定时自动同步 & 局域网自动发现",
                    style = MaterialTheme.typography.bodyMedium.copy(
                        fontWeight = FontWeight.SemiBold,
                        color = colors.textPrimary,
                    ),
                )
                val subtitle = buildString {
                    append("回到局域网 Wi-Fi 自动发现电脑并同步，每 15 分钟静默同步；电脑 IP 变动自动更新")
                    bgSyncStatus.lastRunClock?.takeIf { it.isNotBlank() }?.let { clk ->
                        append(" · 上次后台 $clk")
                    }
                }
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.textMuted)
            }
            Switch(
                checked = bgSyncStatus.enabled,
                onCheckedChange = onToggleAutoSync,
                colors = SwitchDefaults.colors(
                    checkedThumbColor = colors.onBrand,
                    checkedTrackColor = colors.brand,
                    uncheckedThumbColor = colors.textMuted,
                    uncheckedTrackColor = colors.surfaceMuted,
                    uncheckedBorderColor = colors.border,
                ),
            )
        }

        if (paired && !pairedEndpoint.isNullOrBlank()) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(10.dp),
                color = colors.surfaceMuted,
                border = BorderStroke(1.dp, colors.border),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text("电脑局域网地址", style = MaterialTheme.typography.labelSmall, color = colors.textMuted)
                    Text(
                        pairedEndpoint,
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontFamily = FontFamily.Monospace,
                            color = colors.textPrimary,
                        ),
                    )
                }
            }
        }

        OutlinedButton(
            onClick = onDiscoverLan,
            enabled = !scanning,
            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
            shape = RoundedCornerShape(12.dp),
            border = BorderStroke(1.dp, colors.brandBorder),
        ) {
            if (scanning) {
                CircularProgressIndicator(Modifier.size(15.dp), strokeWidth = 2.dp, color = colors.brand)
                Spacer(Modifier.width(8.dp))
                Text("正在扫描局域网电脑…", color = colors.brandDark)
            } else {
                Icon(MemoWeaveIcons.Search, contentDescription = null, tint = colors.brand, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(if (paired) "自动发现电脑 · 扫描局域网" else "扫描局域网电脑", color = colors.brandDark)
            }
        }

        scanFeedback?.takeIf { it.isNotBlank() }?.let { msg ->
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(10.dp),
                color = colors.brandSoft,
                border = BorderStroke(1.dp, colors.brandBorder),
            ) {
                Text(
                    msg,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.brandDark,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }
    }
}
