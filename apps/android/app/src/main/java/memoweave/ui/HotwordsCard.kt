package memoweave.ui

import androidx.compose.foundation.BorderStroke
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import memoweave.capture.HotwordAddResult
import memoweave.capture.HotwordState
import memoweave.syncwire.MAX_MOBILE_HOTWORDS
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

private const val COLLAPSED_CHIP_LIMIT = 16

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun HotwordsCard(
    state: HotwordState,
    paired: Boolean,
    syncBusy: Boolean,
    hotwordsSyncing: Boolean,
    syncFeedback: String?,
    onSetCorrectionEnabled: (Boolean) -> Unit,
    onSetUseKbNames: (Boolean) -> Unit,
    onSetFuzzyPinyin: (Boolean) -> Unit,
    onAddTerm: (String) -> HotwordAddResult,
    onRemoveTerm: (String) -> Unit,
    onSyncNow: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    var draft by remember { mutableStateOf("") }
    var inputError by remember { mutableStateOf<String?>(null) }
    var expandedAll by remember { mutableStateOf(false) }

    val statusPill = resolveHotwordsStatusPill(state)
    val statusColors = when (statusPill.tone) {
        HotwordPillTone.DISABLED -> colors.surfaceMuted to colors.textMuted
        HotwordPillTone.PENDING -> colors.amberSurface to colors.amberText
        HotwordPillTone.SYNCED -> colors.greenSurface to colors.green
        HotwordPillTone.ACTIVE -> colors.brandSoft to colors.brandDark
    }

    fun submitDraft() {
        when (val res = onAddTerm(draft)) {
            is HotwordAddResult.Added -> {
                draft = ""
                inputError = null
            }
            is HotwordAddResult.Rejected -> {
                inputError = res.reason
            }
        }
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
                    Icon(MemoWeaveIcons.Sparkles, contentDescription = null, tint = colors.brand, modifier = Modifier.size(18.dp))
                    Text(
                        "语音热词纠偏",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                    )
                }
                HotwordBadgePill(text = statusPill.label, bg = statusColors.first, fg = statusColors.second)
            }

            if (statusPill.syncTag != null || state.kbTermCount > 0) {
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    statusPill.syncTag?.let { tag ->
                        val isDirtyTag = state.dirty
                        HotwordBadgePill(
                            text = tag,
                            bg = if (isDirtyTag) colors.amberSurface else colors.greenSurface,
                            fg = if (isDirtyTag) colors.amberText else colors.green,
                        )
                    }
                    if (state.kbTermCount > 0) {
                        HotwordBadgePill(
                            text = "KB 词库 +${state.kbTermCount}",
                            bg = colors.cyanSoft,
                            fg = colors.cyan,
                        )
                    }
                }
            }

            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
                color = colors.surfaceMuted,
                border = BorderStroke(1.dp, if (state.hotwordCorrectionEnabled) colors.brandBorder else colors.border),
            ) {
                Column {
                    HotwordToggleRow(
                        title = "启用热词纠偏",
                        subtitle = "转写后自动修正人名、项目名与专业术语",
                        checked = state.hotwordCorrectionEnabled,
                        enabled = true,
                        onCheckedChange = onSetCorrectionEnabled,
                    )
                    HorizontalDivider(color = colors.border, modifier = Modifier.padding(horizontal = 12.dp))
                    HotwordToggleRow(
                        title = "联动知识库词条",
                        subtitle = "自动引入桌面知识图谱中的人名与项目词",
                        checked = state.hotwordUseKbNames,
                        enabled = state.hotwordCorrectionEnabled,
                        onCheckedChange = onSetUseKbNames,
                    )
                    HorizontalDivider(color = colors.border, modifier = Modifier.padding(horizontal = 12.dp))
                    HotwordToggleRow(
                        title = "拼音模糊纠偏",
                        subtitle = "匹配中文同音与近音错别字，提升命中率",
                        checked = state.hotwordFuzzyPinyin,
                        enabled = state.hotwordCorrectionEnabled,
                        onCheckedChange = onSetFuzzyPinyin,
                    )
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = draft,
                        onValueChange = { raw ->
                            if (raw.length <= 140) {
                                draft = raw
                                if (inputError != null) inputError = null
                            }
                        },
                        placeholder = {
                            Text(
                                "添加热词或别名，如 林芝威 => 林知微",
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                        isError = inputError != null,
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { submitDraft() }),
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.weight(1f),
                    )
                    Button(
                        onClick = { submitDraft() },
                        shape = RoundedCornerShape(10.dp),
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                        modifier = Modifier.heightIn(min = 48.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.brand,
                            contentColor = colors.onBrand,
                        ),
                    ) {
                        Text("添加", style = MaterialTheme.typography.labelLarge, maxLines = 1)
                    }
                }
                inputError?.let { err ->
                    Text(err, style = MaterialTheme.typography.labelSmall, color = colors.liveRed)
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    "自定义词表（${state.hotwords.size} / $MAX_MOBILE_HOTWORDS）",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.textMuted,
                )
                if (state.hotwords.size > COLLAPSED_CHIP_LIMIT) {
                    TextButton(
                        onClick = { expandedAll = !expandedAll },
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                        modifier = Modifier.heightIn(min = 32.dp),
                    ) {
                        Text(
                            if (expandedAll) "收起" else "展开全部（${state.hotwords.size}）",
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.brand,
                        )
                    }
                }
            }

            if (state.hotwords.isEmpty()) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.surfaceMuted,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Text(
                        "尚未添加自定义热词。支持人名/术语（如 灯塔计划）或纠偏映射（如 林芝威 => 林知微）。",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textMuted,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            } else {
                val visibleTerms = if (expandedAll || state.hotwords.size <= COLLAPSED_CHIP_LIMIT) {
                    state.hotwords
                } else {
                    state.hotwords.take(COLLAPSED_CHIP_LIMIT)
                }
                CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides Dp.Unspecified) {
                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        visibleTerms.forEach { term ->
                            HotwordChip(term = term, onRemove = { onRemoveTerm(term) })
                        }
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
                    val footer = resolveHotwordsSyncFooterText(state, paired, syncFeedback)
                    Text(footer.primary, style = MaterialTheme.typography.bodySmall, color = colors.textMuted)
                    footer.secondary?.let {
                        Text(it, style = MaterialTheme.typography.labelSmall, color = colors.brandDark)
                    }
                }
                if (paired) {
                    TextButton(
                        onClick = onSyncNow,
                        enabled = !syncBusy && !hotwordsSyncing,
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                    ) {
                        if (hotwordsSyncing) {
                            CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.8.dp, color = colors.brand)
                            Spacer(Modifier.width(6.dp))
                        } else {
                            Icon(MemoWeaveIcons.Refresh, contentDescription = null, tint = colors.brand, modifier = Modifier.size(14.dp))
                            Spacer(Modifier.width(4.dp))
                        }
                        Text("立即同步热词", style = MaterialTheme.typography.labelMedium, color = colors.brand)
                    }
                }
            }
        }
    }
}

@Composable
private fun HotwordBadgePill(text: String, bg: Color, fg: Color) {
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

@Composable
private fun HotwordToggleRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                title,
                style = MaterialTheme.typography.labelLarge.copy(
                    fontWeight = FontWeight.SemiBold,
                    color = if (enabled) colors.textPrimary else colors.textMuted,
                ),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = colors.textMuted,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Switch(
            checked = checked,
            enabled = enabled,
            onCheckedChange = onCheckedChange,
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

@Composable
private fun HotwordChip(term: String, onRemove: () -> Unit) {
    val colors = MemoWeaveTheme.colors
    val isAlias = term.contains("=>")
    Surface(
        shape = RoundedCornerShape(99.dp),
        color = if (isAlias) colors.indigoSoft else colors.surfaceMuted,
        border = BorderStroke(1.dp, if (isAlias) colors.border else colors.border),
    ) {
        Row(
            modifier = Modifier.padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                term,
                style = MaterialTheme.typography.labelSmall.copy(
                    color = if (isAlias) colors.indigo else colors.textPrimary,
                    fontWeight = FontWeight.Medium,
                ),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .size(24.dp)
                    .clickable(role = Role.Button, onClickLabel = "删除热词 $term", onClick = onRemove),
            ) {
                Icon(
                    MemoWeaveIcons.Close,
                    contentDescription = "删除热词 $term",
                    tint = colors.textMuted,
                    modifier = Modifier.size(13.dp),
                )
            }
        }
    }
}

internal enum class HotwordPillTone { DISABLED, PENDING, SYNCED, ACTIVE }

internal data class HotwordsStatusPill(
    val label: String,
    val tone: HotwordPillTone,
    val syncTag: String? = null,
)

internal fun resolveHotwordsStatusPill(state: HotwordState): HotwordsStatusPill {
    if (!state.hotwordCorrectionEnabled) {
        return HotwordsStatusPill(
            label = "已关闭",
            tone = HotwordPillTone.DISABLED,
            syncTag = if (state.dirty) "待同步" else null,
        )
    }
    val syncTag = when {
        state.dirty -> "待同步"
        state.lastSyncedAtMs != null -> "已同步"
        else -> null
    }
    val tone = when {
        state.dirty -> HotwordPillTone.PENDING
        state.lastSyncedAtMs != null -> HotwordPillTone.SYNCED
        else -> HotwordPillTone.ACTIVE
    }
    return HotwordsStatusPill(
        label = "已开启 · ${state.hotwords.size} 词",
        tone = tone,
        syncTag = syncTag,
    )
}

internal data class HotwordsSyncFooterText(
    val primary: String,
    val secondary: String? = null,
)

internal fun resolveHotwordsSyncFooterText(
    state: HotwordState,
    paired: Boolean,
    syncFeedback: String?,
): HotwordsSyncFooterText {
    val primary = when {
        !paired -> "未配对电脑 · 热词已保存在本机，配对后自动同步"
        state.dirty -> "有未同步修改 · 连上桌面端自动推送"
        state.lastSyncedAtMs != null -> "已与桌面端同步 · 修订 #${state.revision}"
        else -> "已配对电脑 · 点击右侧同步桌面端热词"
    }
    val trimmed = syncFeedback?.trim().orEmpty()
    val secondary = when {
        trimmed.isEmpty() -> null
        trimmed == primary -> null
        trimmed.startsWith("已与桌面端同步") && !state.dirty && state.lastSyncedAtMs != null -> null
        else -> trimmed
    }
    return HotwordsSyncFooterText(primary = primary, secondary = secondary)
}
