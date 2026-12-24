package memoweave.ui.timeline

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

enum class TimelineFilter(val label: String) {
    ALL("全部"),
    AUDIO("语音"),
    MANUAL("手记"),
    DESKTOP("文档"),
    TODO("待办"),
    ARCHIVED("已归档"),
}

@Composable
fun TimelineFilterStrip(
    query: String,
    onQueryChange: (String) -> Unit,
    activeFilter: TimelineFilter,
    onFilterChange: (TimelineFilter) -> Unit,
    archivedCount: Int,
    paired: Boolean = false,
    curating: Boolean = false,
    onNewEntry: () -> Unit = {},
    onSmartCurate: () -> Unit = {},
    onSmartArchive: () -> Unit = {},
    modifier: Modifier = Modifier,
    showSearchInput: Boolean = false,
) {
    val colors = MemoWeaveTheme.colors
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (showSearchInput) Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(12.dp),
            color = colors.surface,
            border = BorderStroke(1.dp, colors.border),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 9.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Search,
                    contentDescription = null,
                    tint = colors.textMuted,
                    modifier = Modifier.size(16.dp),
                )
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (query.isEmpty()) {
                        Text(
                            "离线搜索标题、转写、说话人或标签…",
                            style = MaterialTheme.typography.bodyMedium.copy(color = colors.textMuted),
                            maxLines = 1,
                        )
                    }
                    BasicTextField(
                        value = query,
                        onValueChange = onQueryChange,
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.textPrimary),
                        cursorBrush = SolidColor(colors.brand),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (query.isNotEmpty()) {
                    IconButton(onClick = { onQueryChange("") }, modifier = Modifier.size(24.dp)) {
                        Icon(MemoWeaveIcons.Close, contentDescription = "清除搜索", tint = colors.textMuted, modifier = Modifier.size(14.dp))
                    }
                }
            }
        }

        // Unified single horizontal scrollable filter strip: 全部 / 语音 / 手记 / 文档 / 待办 / 已归档
        val chipRowState = rememberLazyListState()
        val fadeStart by remember { derivedStateOf { chipRowState.canScrollBackward } }
        val fadeEnd by remember { derivedStateOf { chipRowState.canScrollForward } }
        Box(modifier = Modifier.fillMaxWidth()) {
            LazyRow(
                state = chipRowState,
                modifier = Modifier.fillMaxWidth(),
                contentPadding = PaddingValues(end = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                items(TimelineFilter.entries, key = { it.name }) { filter ->
                    val selected = filter == activeFilter
                    val label = if (filter == TimelineFilter.ARCHIVED && archivedCount > 0) {
                        "${filter.label} ($archivedCount)"
                    } else {
                        filter.label
                    }
                    val chipBg by animateColorAsState(
                        if (selected) colors.brand else colors.surface,
                        tween(180),
                        label = "tl-chip-bg-${filter.name}",
                    )
                    val chipBorder by animateColorAsState(
                        if (selected) colors.brand else colors.border,
                        tween(180),
                        label = "tl-chip-border-${filter.name}",
                    )
                    val chipFg by animateColorAsState(
                        if (selected) colors.onBrand else colors.textSecondary,
                        tween(180),
                        label = "tl-chip-fg-${filter.name}",
                    )
                    Surface(
                        onClick = { onFilterChange(filter) },
                        shape = RoundedCornerShape(99.dp),
                        color = chipBg,
                        border = BorderStroke(1.dp, chipBorder),
                    ) {
                        Text(
                            label,
                            style = MaterialTheme.typography.labelMedium.copy(
                                color = chipFg,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                            maxLines = 1,
                        )
                    }
                }
            }
            if (fadeStart) {
                Box(
                    Modifier
                        .align(Alignment.CenterStart)
                        .width(20.dp)
                        .height(34.dp)
                        .background(Brush.horizontalGradient(listOf(colors.background, Color.Transparent))),
                )
            }
            if (fadeEnd) {
                Box(
                    Modifier
                        .align(Alignment.CenterEnd)
                        .width(24.dp)
                        .height(34.dp)
                        .background(Brush.horizontalGradient(listOf(Color.Transparent, colors.background))),
                )
            }
        }
    }
}
