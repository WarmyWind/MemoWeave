package memoweave.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import memoweave.capture.AudioInputPreference
import memoweave.capture.AudioInputRouteState
import memoweave.capture.AudioSensitivityPreset
import memoweave.capture.LiveAudioMeter
import memoweave.capture.LiveAudioMeterState
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

@Composable
fun AudioSensitivityPresetSelector(
    selected: AudioSensitivityPreset,
    onSelect: (AudioSensitivityPreset) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            AudioSensitivityPreset.entries.forEach { preset ->
                val isSelected = preset == selected
                Surface(
                    onClick = { onSelect(preset) },
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 40.dp),
                    shape = RoundedCornerShape(10.dp),
                    color = if (isSelected) colors.brandSoft else colors.surfaceMuted,
                    border = BorderStroke(
                        width = if (isSelected) 1.5.dp else 1.dp,
                        color = if (isSelected) colors.brand else colors.border,
                    ),
                ) {
                    Box(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 9.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = preset.chipLabel,
                            style = MaterialTheme.typography.labelMedium.copy(
                                fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                color = if (isSelected) colors.brandDark else colors.textSecondary,
                            ),
                            maxLines = 1,
                            softWrap = false,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
        Text(
            text = selected.description,
            style = MaterialTheme.typography.bodySmall,
            color = colors.textMuted,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AudioInputRoutingCard(
    routeState: AudioInputRouteState,
    onTogglePreferBluetooth: (Boolean) -> Unit,
    onRequestBluetoothPermission: () -> Unit,
    modifier: Modifier = Modifier,
    sensitivityPreset: AudioSensitivityPreset = AudioSensitivityPreset.BALANCED,
    onSelectSensitivity: ((AudioSensitivityPreset) -> Unit)? = null,
    liveMeter: LiveAudioMeterState? = null,
) {
    val colors = MemoWeaveTheme.colors
    val preferExternal = routeState.preference == AudioInputPreference.AUTO_PREFER_BLUETOOTH
    val usingExternal = routeState.activeKind.isExternal

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, if (usingExternal) colors.brandBorder else colors.border),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Bluetooth,
                    contentDescription = null,
                    tint = if (usingExternal) colors.brand else colors.textMuted,
                    modifier = Modifier.size(18.dp),
                )
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        "音频输入与蓝牙麦克风",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        "优先使用蓝牙 / 外接麦克风",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Switch(
                    checked = preferExternal,
                    onCheckedChange = onTogglePreferBluetooth,
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = colors.onBrand,
                        checkedTrackColor = colors.brand,
                        uncheckedThumbColor = Color.White,
                        uncheckedTrackColor = colors.switchUncheckedTrack,
                        uncheckedBorderColor = Color.Transparent,
                    ),
                )
            }

            Text(
                if (preferExternal) {
                    "连接蓝牙耳机、USB 或有线耳麦时自动切换收音；断开或未授权时无缝回退手机内置麦克风。"
                } else {
                    "当前已锁定仅使用手机内置麦克风收音，不受蓝牙或外接耳机切换影响。"
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.textMuted,
            )

            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Surface(
                    shape = RoundedCornerShape(99.dp),
                    color = if (usingExternal) colors.greenSurface else colors.brandSoft,
                ) {
                    Text(
                        routeState.routeBadgeText,
                        style = MaterialTheme.typography.labelSmall.copy(
                            color = if (usingExternal) colors.green else colors.brandDark,
                            fontWeight = FontWeight.Medium,
                        ),
                        modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (routeState.availableExternalDevices.isNotEmpty()) {
                    Surface(
                        shape = RoundedCornerShape(99.dp),
                        color = colors.surfaceMuted,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Text(
                            "检测到 ${routeState.availableExternalDevices.size} 个外接设备",
                            style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary),
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                            maxLines = 1,
                        )
                    }
                }
            }

            routeState.fallbackNotice?.takeIf { it.isNotBlank() }?.let { notice ->
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.amberSurface,
                    border = BorderStroke(1.dp, colors.amberBorder),
                ) {
                    Text(
                        notice,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.amberText,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                    )
                }
            }

            if (preferExternal && !routeState.bluetoothPermissionGranted) {
                OutlinedButton(
                    onClick = onRequestBluetoothPermission,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 42.dp),
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                    border = BorderStroke(1.dp, colors.brandBorder),
                ) {
                    Icon(MemoWeaveIcons.Bluetooth, contentDescription = null, tint = colors.brand, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(
                        "授予蓝牙设备权限（以自动路由蓝牙麦克风）",
                        style = MaterialTheme.typography.labelMedium.copy(
                            color = colors.brandDark,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            if (onSelectSensitivity != null) {
                HorizontalDivider(
                    modifier = Modifier.padding(top = 2.dp),
                    color = colors.border,
                    thickness = 1.dp,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(
                        modifier = Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            "收音灵敏度与自适应底噪",
                            style = MaterialTheme.typography.labelLarge.copy(
                                fontWeight = FontWeight.SemiBold,
                                color = colors.textPrimary,
                            ),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            "动态追踪环境底噪，按场景自动调节触发门限",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.textMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    LiveNoiseFloorBadge(externalMeter = liveMeter)
                }
                AudioSensitivityPresetSelector(
                    selected = sensitivityPreset,
                    onSelect = onSelectSensitivity,
                )
            }
        }
    }
}

@Composable
private fun LiveNoiseFloorBadge(externalMeter: LiveAudioMeterState?) {
    val colors = MemoWeaveTheme.colors
    val collected by LiveAudioMeter.state.collectAsState()
    val meter = externalMeter ?: collected
    if (meter.active && meter.noiseFloorDb > -90f) {
        Surface(
            shape = RoundedCornerShape(99.dp),
            color = if (meter.highAmbientNoise) colors.amberSurface else colors.surfaceMuted,
            border = BorderStroke(
                1.dp,
                if (meter.highAmbientNoise) colors.amberBorder else colors.border,
            ),
        ) {
            Text(
                "底噪 ${meter.noiseFloorDb.roundToInt()} dB",
                style = MaterialTheme.typography.labelSmall.copy(
                    color = if (meter.highAmbientNoise) colors.amberText else colors.textSecondary,
                    fontFeatureSettings = "tnum",
                ),
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                maxLines = 1,
            )
        }
    }
}
