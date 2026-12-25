package memoweave.ui.timeline

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.sync.MobileKbState
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.LocalCrossLinkEngine
import memoweave.ui.graph.canonicalGraphKind
import memoweave.ui.graph.graphKindBadge
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import java.time.LocalDate
import java.util.Locale

data class DailyPulseSummary(
    val todayDate: String,
    val todayMomentCount: Int,
    val openTodoCount: Int,
    val previewTodos: List<MobileTimelineItem>,
    val activeEntities: List<MobileKbNode>,
    val pendingQueueCount: Int,
    val paired: Boolean,
) {
    val shouldShow: Boolean
        get() = todayMomentCount > 0 || openTodoCount > 0 || activeEntities.isNotEmpty()
}

/**
 * Pure-JVM offline Daily Pulse computation derived exclusively from local `MobileKbState`
 * (zero network required). Ranks active projects & people by today's activity first, then graph degree.
 */
fun computeDailyPulseSummary(
    kbState: MobileKbState,
    todayDate: String,
    pendingAudioUploads: Int = 0,
    pendingChatDrafts: Int = 0,
    paired: Boolean = false,
): DailyPulseSummary {
    val activeEntries = kbState.timelineEntries.filter { !it.archived }
    val todayEntries = activeEntries.filter { it.occurred_date == todayDate }
    val openTodos = activeEntries
        .filter { it.entry_type == "todo" && it.todo_status != "done" && it.todo_status != "completed" }
        .sortedWith(
            compareByDescending<MobileTimelineItem> { it.occurred_date }
                .thenByDescending { it.occurred_time },
        )

    val todayMentionedIds = HashSet<String>()
    val candidateNodes = kbState.nodes.filter {
        !it.archived && canonicalGraphKind(it.kind) in setOf("project", "person")
    }
    for (entry in todayEntries) {
        LocalCrossLinkEngine.findGraphNodesForTimelineEntry(entry, candidateNodes, maxResults = 6)
            .forEach { todayMentionedIds.add(it.id) }
    }
    val activeEntities = candidateNodes
        .sortedWith(
            compareByDescending<MobileKbNode> { it.id in todayMentionedIds }
                .thenByDescending { it.relation_count }
                .thenBy { it.label.lowercase(Locale.ROOT) },
        )
        .take(5)

    val pendingTotal = kbState.pendingMutations.size +
        pendingAudioUploads.coerceAtLeast(0) +
        pendingChatDrafts.coerceAtLeast(0)

    return DailyPulseSummary(
        todayDate = todayDate,
        todayMomentCount = todayEntries.size,
        openTodoCount = openTodos.size,
        previewTodos = openTodos.take(2),
        activeEntities = activeEntities,
        pendingQueueCount = pendingTotal,
        paired = paired,
    )
}

@Composable
fun DailyPulseSummaryCard(
    summary: DailyPulseSummary,
    todoFilterActive: Boolean,
    onToggleTodoFilter: () -> Unit,
    onToggleTodoItem: (MobileTimelineItem, Boolean) -> Unit,
    onOpenTodoDetail: (MobileTimelineItem) -> Unit,
    onSelectEntity: (MobileKbNode) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!summary.shouldShow) return
    val colors = MemoWeaveTheme.colors
    val shortDate = runCatching {
        val d = LocalDate.parse(summary.todayDate)
        "${d.monthValue}月${d.dayOfMonth}日"
    }.getOrDefault(summary.todayDate)

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = colors.surface,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 13.dp, vertical = 11.dp),
            verticalArrangement = Arrangement.spacedBy(9.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    modifier = Modifier.weight(1f),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.Sparkles,
                        contentDescription = null,
                        tint = colors.brand,
                        modifier = Modifier.size(15.dp),
                    )
                    Text(
                        "今日脉搏 · $shortDate",
                        style = MaterialTheme.typography.labelLarge.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (summary.pendingQueueCount > 0) {
                    Surface(
                        shape = RoundedCornerShape(99.dp),
                        color = if (summary.paired) colors.amberSurface else colors.surfaceMuted,
                        border = BorderStroke(1.dp, if (summary.paired) colors.amberBorder else colors.border),
                    ) {
                        Text(
                            if (summary.paired) "${summary.pendingQueueCount} 项待同步" else "本机 ${summary.pendingQueueCount} 项",
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = if (summary.paired) colors.amberText else colors.textSecondary,
                                fontWeight = FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                            maxLines = 1,
                        )
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                PulseMetricTile(
                    label = "今日记录",
                    value = summary.todayMomentCount.toString(),
                    highlighted = false,
                    onClick = null,
                    modifier = Modifier.weight(1f),
                )
                PulseMetricTile(
                    label = if (todoFilterActive) "待办(筛选中)" else "待办事项",
                    value = summary.openTodoCount.toString(),
                    highlighted = todoFilterActive || summary.openTodoCount > 0,
                    onClick = onToggleTodoFilter,
                    modifier = Modifier.weight(1f),
                )
                PulseMetricTile(
                    label = "活跃项目/人",
                    value = summary.activeEntities.size.toString(),
                    highlighted = false,
                    onClick = summary.activeEntities.firstOrNull()?.let { first -> { onSelectEntity(first) } },
                    modifier = Modifier.weight(1f),
                )
            }

            if (summary.previewTodos.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                    summary.previewTodos.forEach { todo ->
                        val cleanTitle = sanitizeDisplayText(todo.title).ifEmpty { todo.title.trim() }
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(10.dp),
                            color = colors.surfaceMuted,
                            border = BorderStroke(1.dp, colors.border.copy(alpha = 0.7f)),
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { onOpenTodoDetail(todo) }
                                    .padding(horizontal = 10.dp, vertical = 7.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(24.dp)
                                        .clip(CircleShape)
                                        .semantics { contentDescription = "标记待办已完成：$cleanTitle" }
                                        .clickable { onToggleTodoItem(todo, true) },
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(16.dp)
                                            .clip(CircleShape)
                                            .background(colors.surface)
                                            .padding(1.dp),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Icon(
                                            MemoWeaveIcons.CheckCircle,
                                            contentDescription = null,
                                            tint = colors.brand.copy(alpha = 0.7f),
                                            modifier = Modifier.size(15.dp),
                                        )
                                    }
                                }
                                Text(
                                    cleanTitle,
                                    style = MaterialTheme.typography.bodySmall.copy(
                                        color = colors.textPrimary,
                                        fontWeight = FontWeight.Medium,
                                    ),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                if (todo.occurred_date != summary.todayDate) {
                                    Text(
                                        todo.occurred_date.takeLast(5),
                                        style = MaterialTheme.typography.labelSmall.copy(
                                            color = colors.textMuted,
                                            fontFeatureSettings = "tnum",
                                        ),
                                        maxLines = 1,
                                    )
                                }
                            }
                        }
                    }
                    if (summary.openTodoCount > summary.previewTodos.size) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.End,
                        ) {
                            Surface(
                                onClick = onToggleTodoFilter,
                                shape = RoundedCornerShape(99.dp),
                                color = colors.brandSoft,
                            ) {
                                Text(
                                    if (todoFilterActive) "显示全部记录" else "查看全部 ${summary.openTodoCount} 项待办",
                                    style = MaterialTheme.typography.labelSmall.copy(
                                        color = colors.brandDark,
                                        fontWeight = FontWeight.SemiBold,
                                    ),
                                    modifier = Modifier.padding(horizontal = 9.dp, vertical = 3.dp),
                                    maxLines = 1,
                                )
                            }
                        }
                    }
                }
            }

            if (summary.activeEntities.isNotEmpty()) {
                LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(summary.activeEntities, key = { "pulse-ent-${it.id}" }) { node ->
                        val badge = graphKindBadge(node.kind, colors)
                        Surface(
                            onClick = { onSelectEntity(node) },
                            shape = RoundedCornerShape(99.dp),
                            color = badge.bg,
                            border = BorderStroke(1.dp, colors.border.copy(alpha = 0.6f)),
                            modifier = Modifier.semantics {
                                contentDescription = "查看${badge.label}「${node.label}」详情"
                            },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    badge.label,
                                    style = MaterialTheme.typography.labelSmall.copy(
                                        color = badge.fg,
                                        fontWeight = FontWeight.SemiBold,
                                    ),
                                    maxLines = 1,
                                )
                                Text(
                                    node.label,
                                    style = MaterialTheme.typography.labelSmall.copy(
                                        color = colors.textPrimary,
                                        fontWeight = FontWeight.Medium,
                                    ),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.widthIn(max = 112.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PulseMetricTile(
    label: String,
    value: String,
    highlighted: Boolean,
    onClick: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val bg = if (highlighted) colors.brandSoft else colors.surfaceMuted
    val border = if (highlighted) colors.brandBorder else colors.border.copy(alpha = 0.7f)
    val valueColor = if (highlighted) colors.brandDark else colors.textPrimary
    val content: @Composable () -> Unit = {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 7.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            Text(
                value,
                style = MaterialTheme.typography.titleMedium.copy(
                    fontWeight = FontWeight.SemiBold,
                    color = valueColor,
                    fontFeatureSettings = "tnum",
                ),
                maxLines = 1,
            )
            Text(
                label,
                style = MaterialTheme.typography.labelSmall.copy(
                    color = if (highlighted) colors.brandDark else colors.textMuted,
                ),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
    if (onClick != null) {
        Surface(
            onClick = onClick,
            modifier = modifier,
            shape = RoundedCornerShape(10.dp),
            color = bg,
            border = BorderStroke(1.dp, border),
            content = content,
        )
    } else {
        Surface(
            modifier = modifier,
            shape = RoundedCornerShape(10.dp),
            color = bg,
            border = BorderStroke(1.dp, border),
            content = content,
        )
    }
}

data class OpenTodoFocusViewState(
    val openTodos: List<MobileTimelineItem>,
    val completedTodayTodos: List<MobileTimelineItem>,
    val allCleared: Boolean,
    val celebrationTitle: String,
    val celebrationSubtitle: String,
)

/**
 * Pure-JVM state resolver for the Offline Open-Todos Focus View launched from [DailyPulseSummaryCard].
 * Aggregates ALL non-archived open todos across dates so the count always matches `DailyPulseSummary.openTodoCount`,
 * and produces the calm completion celebration when all open todos have been checked off.
 */
fun resolveOpenTodoFocusView(
    entries: List<MobileTimelineItem>,
    todayDate: String,
): OpenTodoFocusViewState {
    val activeTodos = entries.filter { !it.archived && it.entry_type == "todo" }
    val open = activeTodos
        .filter { it.todo_status != "done" && it.todo_status != "completed" }
        .sortedWith(
            compareByDescending<MobileTimelineItem> { it.occurred_date }
                .thenByDescending { it.occurred_time },
        )
    val doneToday = activeTodos
        .filter { (it.todo_status == "done" || it.todo_status == "completed") && it.occurred_date == todayDate }
        .sortedByDescending { it.occurred_time }
    return OpenTodoFocusViewState(
        openTodos = open,
        completedTodayTodos = doneToday,
        allCleared = open.isEmpty(),
        celebrationTitle = "今天待办已全部清空",
        celebrationSubtitle = if (doneToday.isNotEmpty()) {
            "已完成今日 ${doneToday.size} 项待办，所有记录已安全保存在本机。"
        } else {
            "当前没有未完成的待办事项，随时可以新增一条或返回完整时间线。"
        },
    )
}

@Composable
fun OpenTodosFocusBanner(
    openCount: Int,
    includeCompleted: Boolean,
    onToggleIncludeCompleted: () -> Unit,
    onExitFocus: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = colors.brandSoft,
        border = BorderStroke(1.dp, colors.brandBorder),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                MemoWeaveIcons.CheckCircle,
                contentDescription = null,
                tint = colors.brand,
                modifier = Modifier.size(16.dp),
            )
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                Text(
                    if (openCount > 0) "待办专注 · 剩余 $openCount 项未完成" else "待办专注 · 全部已清空",
                    style = MaterialTheme.typography.labelLarge.copy(
                        color = colors.brandDark,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    "跨日期汇总所有待办，勾选即刻完成（支持离线）",
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.textSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Surface(
                onClick = onToggleIncludeCompleted,
                shape = RoundedCornerShape(99.dp),
                color = colors.surface,
                border = BorderStroke(1.dp, colors.border),
            ) {
                Text(
                    if (includeCompleted) "仅未完成" else "含已完成",
                    style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary),
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                    maxLines = 1,
                )
            }
            Surface(
                onClick = onExitFocus,
                shape = RoundedCornerShape(99.dp),
                color = colors.brand,
                modifier = Modifier.semantics { contentDescription = "返回完整时间线" },
            ) {
                Text(
                    "返回全部",
                    style = MaterialTheme.typography.labelSmall.copy(
                        color = colors.onBrand,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
fun AllTodosClearedCelebrationCard(
    title: String,
    subtitle: String,
    onReturnFullTimeline: () -> Unit,
    onAddNewTodo: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.greenBorder),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 22.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(44.dp)
                    .clip(CircleShape)
                    .background(colors.greenSurface),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    MemoWeaveIcons.CheckCircle,
                    contentDescription = null,
                    tint = colors.green,
                    modifier = Modifier.size(24.dp),
                )
            }
            Text(
                title,
                style = MaterialTheme.typography.titleMedium.copy(
                    color = colors.textPrimary,
                    fontWeight = FontWeight.SemiBold,
                ),
            )
            Text(
                subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = colors.textSecondary,
            )
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedButton(
                    onClick = onAddNewTodo,
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                ) {
                    Text("再加一条待办", maxLines = 1)
                }
                Button(
                    onClick = onReturnFullTimeline,
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.brand,
                        contentColor = colors.onBrand,
                    ),
                ) {
                    Text("返回完整时间线", maxLines = 1)
                }
            }
        }
    }
}
