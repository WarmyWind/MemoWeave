package memoweave.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import memoweave.capture.PerceptionSchedulePolicy
import memoweave.capture.PerceptionSchedulePresets
import memoweave.capture.PerceptionScheduleRule
import memoweave.capture.formatHm
import memoweave.capture.isCrossMidnight
import memoweave.capture.isValidHm
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars
import java.util.UUID

private val WEEKDAY_LABELS = listOf("一", "二", "三", "四", "五", "六", "日")

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PerceptionScheduleCard(
    policy: PerceptionSchedulePolicy,
    paired: Boolean,
    syncBusy: Boolean,
    scheduleSyncing: Boolean,
    syncFeedback: String?,
    onSetEnabled: (Boolean) -> Unit,
    onSnoozeToday: () -> Unit,
    onClearSnooze: () -> Unit,
    onApplyPreset: (PerceptionScheduleRule) -> Unit,
    onUpsertRule: (PerceptionScheduleRule) -> Unit,
    onToggleRule: (String, Boolean) -> Unit,
    onDeleteRule: (String) -> Unit,
    onSyncNow: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    var editingRule by remember { mutableStateOf<PerceptionScheduleRule?>(null) }
    var showAddDialog by remember { mutableStateOf(false) }
    val nowMs = System.currentTimeMillis()
    val snoozeUntil = policy.snoozeUntilMs?.takeIf { nowMs < it }

    val statusChip = when {
        snoozeUntil != null -> Triple("已暂停", colors.indigoSoft, colors.indigo)
        policy.scheduleEnabled -> Triple("按时段运行", colors.brandSoft, colors.brandDark)
        else -> Triple("全天不限制", colors.surfaceMuted, colors.textMuted)
    }

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.border),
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
                ) {
                    Icon(MemoWeaveIcons.Timeline, contentDescription = null, tint = colors.brand, modifier = Modifier.size(18.dp))
                    Text(
                        "主动感知时段",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                    )
                }
                Surface(shape = RoundedCornerShape(99.dp), color = statusChip.second) {
                    Text(
                        statusChip.first,
                        style = MaterialTheme.typography.labelSmall.copy(
                            color = statusChip.third,
                            fontWeight = FontWeight.Medium,
                        ),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
            }

            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
                color = colors.surfaceMuted,
                border = BorderStroke(1.dp, if (policy.scheduleEnabled) colors.brandBorder else colors.border),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            "按时间段主动感知",
                            style = MaterialTheme.typography.labelLarge.copy(
                                fontWeight = FontWeight.SemiBold,
                                color = colors.textPrimary,
                            ),
                        )
                        Text(
                            "仅在启用时段内自动监听，非时段静默不录音",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.textMuted,
                        )
                    }
                    Switch(
                        checked = policy.scheduleEnabled,
                        onCheckedChange = onSetEnabled,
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

            if (snoozeUntil != null) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = colors.indigoSoft,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(
                                "今日已暂停",
                                style = MaterialTheme.typography.labelLarge.copy(
                                    color = colors.indigo,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                            )
                            Text(
                                "已暂停至明日，期间不录音（次日 ${formatHm(snoozeUntil)} 恢复）",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textSecondary,
                            )
                        }
                        FilledTonalButton(
                            onClick = onClearSnooze,
                            shape = RoundedCornerShape(10.dp),
                            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 0.dp),
                            modifier = Modifier.heightIn(min = 36.dp),
                            colors = ButtonDefaults.filledTonalButtonColors(
                                containerColor = colors.brand,
                                contentColor = colors.onBrand,
                            ),
                        ) { Text("恢复感知", style = MaterialTheme.typography.labelMedium) }
                    }
                }
            } else {
                OutlinedButton(
                    onClick = onSnoozeToday,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 42.dp),
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, colors.border),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.textPrimary),
                ) {
                    Icon(MemoWeaveIcons.Pause, contentDescription = null, modifier = Modifier.size(14.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("今天暂停至明天", style = MaterialTheme.typography.labelMedium)
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("快速预设", style = MaterialTheme.typography.labelMedium, color = colors.textMuted)
                CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides Dp.Unspecified) {
                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        SchedulePresetChip("工作日 09:00–18:00") { onApplyPreset(PerceptionSchedulePresets.workdays()) }
                        SchedulePresetChip("全天 08:00–22:00") { onApplyPreset(PerceptionSchedulePresets.allDay()) }
                        SchedulePresetChip("夜间 22:00–02:00") { onApplyPreset(PerceptionSchedulePresets.night()) }
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    "时段列表（${policy.schedules.size}）",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.textMuted,
                )
                TextButton(
                    onClick = { showAddDialog = true },
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                    modifier = Modifier.heightIn(min = 34.dp),
                ) {
                    Icon(MemoWeaveIcons.Plus, contentDescription = null, tint = colors.brand, modifier = Modifier.size(15.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("添加时段", color = colors.brand, style = MaterialTheme.typography.labelMedium)
                }
            }

            if (policy.schedules.isEmpty()) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.surfaceMuted,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Text(
                        "尚未配置时段。可点击上方预设或「添加时段」创建。",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textMuted,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    policy.schedules.forEach { rule ->
                        PerceptionScheduleRuleItem(
                            rule = rule,
                            onEdit = { editingRule = rule },
                            onToggle = { enabled -> onToggleRule(rule.id, enabled) },
                            onUpdate = onUpsertRule,
                            onDelete = { onDeleteRule(rule.id) },
                        )
                    }
                }
            }

            HorizontalDivider(color = colors.border)

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    val footer = resolveScheduleSyncFooterText(policy, syncFeedback)
                    Text(footer.primary, style = MaterialTheme.typography.bodySmall, color = colors.textMuted)
                    footer.secondary?.let {
                        Text(it, style = MaterialTheme.typography.labelSmall, color = colors.brandDark)
                    }
                }
                if (paired) {
                    TextButton(
                        onClick = onSyncNow,
                        enabled = !syncBusy && !scheduleSyncing,
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                    ) {
                        if (scheduleSyncing) {
                            CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.8.dp, color = colors.brand)
                            Spacer(Modifier.width(6.dp))
                        } else {
                            Icon(MemoWeaveIcons.Refresh, contentDescription = null, tint = colors.brand, modifier = Modifier.size(14.dp))
                            Spacer(Modifier.width(4.dp))
                        }
                        Text("立即同步", style = MaterialTheme.typography.labelMedium, color = colors.brand)
                    }
                }
            }
        }
    }

    if (showAddDialog) {
        PerceptionScheduleRuleDialog(
            initial = null,
            onDismiss = { showAddDialog = false },
            onSave = { rule ->
                onUpsertRule(rule)
                showAddDialog = false
            },
        )
    }

    editingRule?.let { target ->
        PerceptionScheduleRuleDialog(
            initial = target,
            onDismiss = { editingRule = null },
            onSave = { rule ->
                onUpsertRule(rule)
                editingRule = null
            },
        )
    }
}

@Composable
private fun SchedulePresetChip(label: String, onClick: () -> Unit) {
    val colors = MemoWeaveTheme.colors
    Surface(
        onClick = onClick,
        modifier = Modifier.heightIn(min = 34.dp),
        shape = RoundedCornerShape(99.dp),
        color = colors.surfaceMuted,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp)) {
            Text(
                label,
                style = MaterialTheme.typography.labelSmall.copy(
                    color = colors.textSecondary,
                    fontWeight = FontWeight.Medium,
                    fontFeatureSettings = "tnum",
                ),
                maxLines = 1,
            )
        }
    }
}

@Composable
private fun WeekdayChipsRow(
    selectedDays: List<Int>,
    onToggleDay: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val daySet = selectedDays.toSet()
    Row(modifier = modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        WEEKDAY_LABELS.forEachIndexed { index, label ->
            val day = index + 1
            val isSelected = day in daySet
            val a11yDesc = "周$label，${if (isSelected) "已选" else "未选"}"
            val chipShape = RoundedCornerShape(8.dp)
            // Keep clearAndSetSemantics after toggleable (Compose collapses semantics tail-to-head)
            // so the outer node stays a single leaf CheckBox with checkable/checked/clickable/focusable
            // and contentDescription directly on it (no synthetic child View in uiautomator).
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 32.dp)
                    .minimumInteractiveComponentSize()
                    .background(if (isSelected) colors.brandSoft else colors.surface, chipShape)
                    .border(1.dp, if (isSelected) colors.brand else colors.border, chipShape)
                    .clip(chipShape)
                    .toggleable(
                        value = isSelected,
                        role = Role.Checkbox,
                        onValueChange = { onToggleDay(day) },
                    )
                    .clearAndSetSemantics {
                        selected = isSelected
                        contentDescription = a11yDesc
                    }
                    .padding(vertical = 4.dp),
            ) {
                Text(
                    label,
                    style = MaterialTheme.typography.labelSmall.copy(
                        color = if (isSelected) colors.brandDark else colors.textMuted,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                    ),
                    maxLines = 1,
                    modifier = Modifier.clearAndSetSemantics {},
                )
            }
        }
    }
}

@Composable
private fun PerceptionScheduleRuleItem(
    rule: PerceptionScheduleRule,
    onEdit: () -> Unit,
    onToggle: (Boolean) -> Unit,
    onUpdate: (PerceptionScheduleRule) -> Unit,
    onDelete: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    var startText by remember(rule.id, rule.startHm) { mutableStateOf(rule.startHm) }
    var endText by remember(rule.id, rule.endHm) { mutableStateOf(rule.endHm) }
    val startValid = isValidHm(startText)
    val endValid = isValidHm(endText)
    val crosses = startValid && endValid && isCrossMidnight(startText, endText)

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = colors.surfaceMuted,
        border = BorderStroke(1.dp, if (rule.enabled) colors.brandBorder else colors.border),
    ) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(
                    modifier = Modifier.weight(1f).clickable(onClick = onEdit).padding(vertical = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        rule.label,
                        style = MaterialTheme.typography.labelLarge.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = if (rule.enabled) colors.textPrimary else colors.textMuted,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (crosses) {
                        Surface(shape = RoundedCornerShape(6.dp), color = colors.indigoSoft) {
                            Text(
                                "跨午夜",
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.indigo),
                                modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
                            )
                        }
                    }
                    Icon(MemoWeaveIcons.Edit, contentDescription = "编辑时段名称", tint = colors.textMuted, modifier = Modifier.size(13.dp))
                }
                Switch(
                    checked = rule.enabled,
                    onCheckedChange = onToggle,
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = colors.onBrand,
                        checkedTrackColor = colors.brand,
                        uncheckedThumbColor = Color.White,
                        uncheckedTrackColor = colors.switchUncheckedTrack,
                        uncheckedBorderColor = Color.Transparent,
                    ),
                )
                IconButton(onClick = onDelete, modifier = Modifier.size(34.dp)) {
                    Icon(MemoWeaveIcons.Trash, contentDescription = "删除时段", tint = colors.textMuted, modifier = Modifier.size(16.dp))
                }
            }

            WeekdayChipsRow(
                selectedDays = rule.daysOfWeek,
                onToggleDay = { day ->
                    val current = rule.daysOfWeek.toMutableSet()
                    if (day in current) {
                        if (current.size > 1) current.remove(day)
                    } else {
                        current.add(day)
                    }
                    val sorted = current.sorted()
                    if (sorted != rule.daysOfWeek) onUpdate(rule.copy(daysOfWeek = sorted))
                },
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = startText,
                    onValueChange = { raw ->
                        val next = raw.filter { it.isDigit() || it == ':' }.take(5)
                        startText = next
                        if (isValidHm(next) && isValidHm(endText) && next != rule.startHm) {
                            onUpdate(rule.copy(startHm = next, endHm = endText))
                        }
                    },
                    label = { Text("开始") },
                    placeholder = { Text("09:00") },
                    isError = !startValid,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii),
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.weight(1f),
                )
                Text("–", style = MaterialTheme.typography.titleMedium, color = colors.textMuted)
                OutlinedTextField(
                    value = endText,
                    onValueChange = { raw ->
                        val next = raw.filter { it.isDigit() || it == ':' }.take(5)
                        endText = next
                        if (isValidHm(startText) && isValidHm(next) && next != rule.endHm) {
                            onUpdate(rule.copy(startHm = startText, endHm = next))
                        }
                    },
                    label = { Text("结束") },
                    placeholder = { Text("18:00") },
                    isError = !endValid,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii),
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.weight(1f),
                )
            }

            if (!startValid || !endValid) {
                Text("请输入 24 小时制 HH:mm（如 09:00）", style = MaterialTheme.typography.labelSmall, color = colors.liveRed)
            } else if (crosses) {
                Text("跨午夜时段：将于次日 $endText 结束", style = MaterialTheme.typography.labelSmall, color = colors.indigo)
            }
        }
    }
}

@Composable
private fun PerceptionScheduleRuleDialog(
    initial: PerceptionScheduleRule?,
    onDismiss: () -> Unit,
    onSave: (PerceptionScheduleRule) -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    var label by remember(initial) { mutableStateOf(initial?.label ?: "自定义时段") }
    var days by remember(initial) { mutableStateOf(initial?.daysOfWeek ?: listOf(1, 2, 3, 4, 5)) }
    var startHm by remember(initial) { mutableStateOf(initial?.startHm ?: "09:00") }
    var endHm by remember(initial) { mutableStateOf(initial?.endHm ?: "18:00") }
    var error by remember { mutableStateOf<String?>(null) }

    val startOk = isValidHm(startHm)
    val endOk = isValidHm(endHm)
    val crosses = startOk && endOk && isCrossMidnight(startHm, endHm)
    val fullDay = startOk && endOk && startHm == endHm

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        titleContentColor = colors.textPrimary,
        textContentColor = colors.textSecondary,
        title = {
            SyncDialogSystemBars(darkTheme = colors.isDark)
            Text(if (initial == null) "添加感知时段" else "编辑感知时段", style = MaterialTheme.typography.titleLarge)
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = label,
                    onValueChange = { if (it.length <= 64) { label = it; error = null } },
                    label = { Text("时段名称") },
                    placeholder = { Text("如：工作日、夜间值守") },
                    singleLine = true,
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.fillMaxWidth(),
                )
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("重复星期", style = MaterialTheme.typography.labelMedium, color = colors.textMuted)
                    WeekdayChipsRow(
                        selectedDays = days,
                        onToggleDay = { day ->
                            val set = days.toMutableSet()
                            if (day in set) set.remove(day) else set.add(day)
                            days = set.sorted()
                            error = null
                        },
                    )
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = startHm,
                        onValueChange = { startHm = it.filter { c -> c.isDigit() || c == ':' }.take(5); error = null },
                        label = { Text("开始 HH:mm") },
                        placeholder = { Text("22:00") },
                        isError = startHm.isNotEmpty() && !startOk,
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii),
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.weight(1f),
                    )
                    OutlinedTextField(
                        value = endHm,
                        onValueChange = { endHm = it.filter { c -> c.isDigit() || c == ':' }.take(5); error = null },
                        label = { Text("结束 HH:mm") },
                        placeholder = { Text("02:00") },
                        isError = endHm.isNotEmpty() && !endOk,
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii),
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.weight(1f),
                    )
                }
                when {
                    crosses -> Text("跨午夜时段：例如 $startHm 至次日 $endHm", style = MaterialTheme.typography.bodySmall, color = colors.indigo)
                    fullDay -> Text("开始与结束相同，将覆盖连续 24 小时", style = MaterialTheme.typography.bodySmall, color = colors.textMuted)
                }
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = colors.liveRed)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    val cleanLabel = label.trim()
                    when {
                        cleanLabel.isEmpty() -> error = "请输入时段名称"
                        days.isEmpty() -> error = "请至少选择一天"
                        !startOk || !endOk -> error = "请填写正确的 24 小时制 HH:mm（00:00–23:59）"
                        else -> onSave(
                            PerceptionScheduleRule(
                                id = initial?.id ?: UUID.randomUUID().toString(),
                                label = cleanLabel,
                                enabled = initial?.enabled ?: true,
                                daysOfWeek = days,
                                startHm = startHm,
                                endHm = endHm,
                                scope = initial?.scope ?: "both",
                            ),
                        )
                    }
                },
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
            ) { Text(if (initial == null) "添加" else "保存") }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("取消") }
        },
    )
}

internal data class ScheduleSyncFooterText(
    val primary: String,
    val secondary: String? = null,
)

internal fun resolveScheduleSyncFooterText(
    policy: PerceptionSchedulePolicy,
    syncFeedback: String?,
): ScheduleSyncFooterText {
    val primary = if (policy.syncedFromDesktop) {
        "已与桌面端同步 · 修订 #${policy.revision}"
    } else {
        "本机独立配置"
    }
    val trimmed = syncFeedback?.trim().orEmpty()
    val secondary = when {
        trimmed.isEmpty() -> null
        trimmed == primary -> null
        trimmed.startsWith("已与桌面端同步") -> null
        else -> trimmed
    }
    return ScheduleSyncFooterText(primary = primary, secondary = secondary)
}
