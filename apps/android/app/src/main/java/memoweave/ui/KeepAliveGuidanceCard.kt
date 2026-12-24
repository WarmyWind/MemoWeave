package memoweave.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.capture.KeepAliveSnapshot
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun KeepAliveGuidanceCard(
    snapshot: KeepAliveSnapshot,
    feedback: String?,
    onRequestBatteryWhitelist: () -> Unit,
    onOpenOemPowerSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    var checklistExpanded by remember(snapshot.ignoringBatteryOptimizations) {
        mutableStateOf(!snapshot.ignoringBatteryOptimizations)
    }

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(
            1.dp,
            if (snapshot.ignoringBatteryOptimizations) colors.border else colors.amberBorder,
        ),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    Icon(
                        MemoWeaveIcons.Shield,
                        contentDescription = null,
                        tint = if (snapshot.isHealthy) colors.green else colors.amber,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        "后台保活与省电建议",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                KeepAlivePill(
                    text = if (snapshot.isHealthy) "保活良好" else "建议配置",
                    bg = if (snapshot.isHealthy) colors.greenSurface else colors.amberSurface,
                    fg = if (snapshot.isHealthy) colors.green else colors.amberText,
                )
            }

            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                KeepAlivePill(
                    text = if (snapshot.ignoringBatteryOptimizations) "电池优化：已放行" else "电池优化：受限（易杀后台）",
                    bg = if (snapshot.ignoringBatteryOptimizations) colors.greenSurface else colors.amberSurface,
                    fg = if (snapshot.ignoringBatteryOptimizations) colors.green else colors.amberText,
                )
                KeepAlivePill(
                    text = if (snapshot.notificationsEnabled) "常驻通知：已开启" else "常驻通知：未开启",
                    bg = if (snapshot.notificationsEnabled) colors.greenSurface else colors.amberSurface,
                    fg = if (snapshot.notificationsEnabled) colors.green else colors.amberText,
                )
                KeepAlivePill(
                    text = snapshot.oemLabel,
                    bg = colors.brandSoft,
                    fg = colors.brandDark,
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Button(
                    onClick = onRequestBatteryWhitelist,
                    modifier = Modifier.weight(1f).heightIn(min = 44.dp),
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = if (snapshot.ignoringBatteryOptimizations) colors.surfaceMuted else colors.brand,
                        contentColor = if (snapshot.ignoringBatteryOptimizations) colors.textPrimary else colors.onBrand,
                    ),
                ) {
                    Text(
                        "一键放行电池优化",
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                OutlinedButton(
                    onClick = onOpenOemPowerSettings,
                    modifier = Modifier.weight(1f).heightIn(min = 44.dp),
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                    border = BorderStroke(1.dp, colors.border),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.textPrimary),
                ) {
                    Text(
                        "自启动与省电策略",
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            feedback?.takeIf { it.isNotBlank() }?.let { msg ->
                Text(msg, style = MaterialTheme.typography.bodySmall, color = colors.brandDark)
            }

            HorizontalDivider(color = colors.border)

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { checklistExpanded = !checklistExpanded }
                        .padding(vertical = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        "3 步防杀后台检查清单",
                        style = MaterialTheme.typography.labelMedium.copy(
                            color = colors.textSecondary,
                            fontWeight = FontWeight.SemiBold,
                        ),
                    )
                    Icon(
                        if (checklistExpanded) MemoWeaveIcons.ChevronUp else MemoWeaveIcons.ChevronDown,
                        contentDescription = if (checklistExpanded) "收起检查清单" else "展开检查清单",
                        tint = colors.textMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
                AnimatedVisibility(visible = checklistExpanded) {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.surfaceMuted,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Column(
                            Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            snapshot.checklistSteps.forEachIndexed { idx, step ->
                                Row(
                                    verticalAlignment = Alignment.Top,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Surface(
                                        shape = RoundedCornerShape(6.dp),
                                        color = colors.brandSoft,
                                    ) {
                                        Box(
                                            contentAlignment = Alignment.Center,
                                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                                        ) {
                                            Text(
                                                "${idx + 1}",
                                                style = MaterialTheme.typography.labelSmall.copy(
                                                    color = colors.brandDark,
                                                    fontWeight = FontWeight.SemiBold,
                                                ),
                                            )
                                        }
                                    }
                                    Text(
                                        step,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.textSecondary,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun KeepAlivePill(text: String, bg: Color, fg: Color) {
    Surface(shape = RoundedCornerShape(99.dp), color = bg) {
        Text(
            text,
            style = MaterialTheme.typography.labelSmall.copy(
                color = fg,
                fontWeight = FontWeight.Medium,
            ),
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
