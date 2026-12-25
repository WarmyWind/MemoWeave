package memoweave.ui.timeline

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import java.time.DayOfWeek
import java.time.LocalDate

private fun DayOfWeek.zhLabel(): String = when (this) {
    DayOfWeek.MONDAY -> "周一"
    DayOfWeek.TUESDAY -> "周二"
    DayOfWeek.WEDNESDAY -> "周三"
    DayOfWeek.THURSDAY -> "周四"
    DayOfWeek.FRIDAY -> "周五"
    DayOfWeek.SATURDAY -> "周六"
    DayOfWeek.SUNDAY -> "周日"
}

/**
 * Sticky Timeline date & utility bar: date switcher, optional `今天` shortcut,
 * collapsible search toggle (`🔍`), unified sync refresh (`↻`), and overflow menu (`···`)
 * housing `智能梳理` and `智能归档` so Timeline cards rise cleanly near the top of the viewport.
 */
@Composable
fun TimelineDateBar(
    selected: LocalDate,
    today: LocalDate,
    scrolled: Boolean,
    syncing: Boolean,
    onPrevDay: () -> Unit,
    onNextDay: () -> Unit,
    onOpenCalendar: () -> Unit,
    onToday: () -> Unit,
    onRefresh: () -> Unit,
    searchActive: Boolean = false,
    onToggleSearch: (() -> Unit)? = null,
    paired: Boolean = false,
    curating: Boolean = false,
    onSmartCurate: (() -> Unit)? = null,
    onSmartArchive: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val canNext = selected.isBefore(today)
    val canPrev = selected.year > CalendarNavigation.MIN_YEAR || selected.dayOfYear > 1
    val barBg = if (scrolled) colors.surface else colors.background
    var overflowOpen by remember { mutableStateOf(false) }

    Surface(
        modifier = modifier.fillMaxWidth(),
        color = barBg,
        shadowElevation = if (scrolled) 3.dp else 0.dp,
    ) {
        Column(Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 4.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                IconButton(
                    onClick = onPrevDay,
                    enabled = canPrev,
                    modifier = Modifier.size(34.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.ChevronLeft,
                        contentDescription = "前一天",
                        tint = if (canPrev) colors.textPrimary else colors.futureDateText,
                        modifier = Modifier.size(19.dp),
                    )
                }

                Surface(
                    onClick = onOpenCalendar,
                    shape = RoundedCornerShape(10.dp),
                    color = colors.surface,
                    border = BorderStroke(1.dp, colors.border),
                    modifier = Modifier.semantics {
                        contentDescription = "当前日期 $selected ${selected.dayOfWeek.zhLabel()}，点击打开日历选择日期"
                    },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            "$selected ▾",
                            style = MaterialTheme.typography.titleSmall.copy(
                                fontWeight = FontWeight.SemiBold,
                                color = colors.textPrimary,
                                fontFeatureSettings = "tnum",
                            ),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            selected.dayOfWeek.zhLabel(),
                            style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted),
                            maxLines = 1,
                        )
                    }
                }

                IconButton(
                    onClick = onNextDay,
                    enabled = canNext,
                    modifier = Modifier.size(34.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.ChevronRight,
                        contentDescription = "后一天",
                        tint = if (canNext) colors.textPrimary else colors.futureDateText,
                        modifier = Modifier.size(19.dp),
                    )
                }

                if (selected != today) {
                    Surface(
                        onClick = onToday,
                        shape = RoundedCornerShape(99.dp),
                        color = colors.brandSoft,
                        border = BorderStroke(1.dp, colors.brandBorder),
                        modifier = Modifier.semantics { contentDescription = "回到今天" },
                    ) {
                        Text(
                            "今天",
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = colors.brandDark,
                                fontWeight = FontWeight.SemiBold,
                            ),
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
                            maxLines = 1,
                        )
                    }
                }

                Spacer(Modifier.weight(1f))

                if (onToggleSearch != null) {
                    IconButton(
                        onClick = onToggleSearch,
                        modifier = Modifier.size(34.dp),
                    ) {
                        Icon(
                            MemoWeaveIcons.Search,
                            contentDescription = if (searchActive) "收起搜索" else "搜索记录",
                            tint = if (searchActive) colors.brand else colors.textSecondary,
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }

                IconButton(
                    onClick = onRefresh,
                    enabled = !syncing,
                    modifier = Modifier.size(34.dp),
                ) {
                    if (syncing) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = colors.brand,
                        )
                    } else {
                        Icon(
                            MemoWeaveIcons.Refresh,
                            contentDescription = "刷新时间线与电脑同步",
                            tint = colors.brand,
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }

                if (onSmartCurate != null || onSmartArchive != null) {
                    Box {
                        IconButton(
                            onClick = { overflowOpen = true },
                            modifier = Modifier.size(34.dp),
                        ) {
                            Icon(
                                MemoWeaveIcons.MoreHoriz,
                                contentDescription = "更多操作",
                                tint = colors.textSecondary,
                                modifier = Modifier.size(19.dp),
                            )
                        }
                        DropdownMenu(
                            expanded = overflowOpen,
                            onDismissRequest = { overflowOpen = false },
                            containerColor = colors.surface,
                        ) {
                            if (onSmartCurate != null) {
                                DropdownMenuItem(
                                    enabled = !curating,
                                    leadingIcon = {
                                        Icon(
                                            MemoWeaveIcons.Sparkles,
                                            contentDescription = null,
                                            tint = colors.brand,
                                            modifier = Modifier.size(17.dp),
                                        )
                                    },
                                    text = {
                                        Text(
                                            if (curating) "梳理中…" else "智能梳理",
                                            color = colors.textPrimary,
                                        )
                                    },
                                    onClick = {
                                        overflowOpen = false
                                        onSmartCurate()
                                    },
                                )
                            }
                            if (onSmartArchive != null) {
                                DropdownMenuItem(
                                    enabled = !curating,
                                    leadingIcon = {
                                        Icon(
                                            MemoWeaveIcons.Archive,
                                            contentDescription = null,
                                            tint = colors.textSecondary,
                                            modifier = Modifier.size(17.dp),
                                        )
                                    },
                                    text = {
                                        Text(
                                            if (paired) "智能归档" else "归档建议",
                                            color = colors.textPrimary,
                                        )
                                    },
                                    onClick = {
                                        overflowOpen = false
                                        onSmartArchive()
                                    },
                                )
                            }
                        }
                    }
                }
            }
            HorizontalDivider(
                color = if (scrolled) colors.border else colors.border.copy(alpha = 0.5f),
                thickness = 1.dp,
            )
        }
    }
}
