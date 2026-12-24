package memoweave.ui.timeline

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import memoweave.ui.theme.*
import java.time.LocalDate
import java.time.YearMonth

@Composable
fun CalendarDialog(
    selected: LocalDate,
    today: LocalDate,
    recordedDates: Set<LocalDate> = emptySet(),
    onDay: (LocalDate) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    var year by remember(selected) { mutableIntStateOf(selected.year) }
    var month by remember(selected) { mutableIntStateOf(selected.monthValue) }
    var level by remember { mutableStateOf("days") }
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.85f).dp
    val canPrevMonth = year > CalendarNavigation.MIN_YEAR || month > 1
    val canNextMonth = YearMonth.of(year, month) < YearMonth.from(today)

    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        SyncDialogSystemBars(darkTheme = colors.isDark)
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .heightIn(max = maxHeight),
            shape = RoundedCornerShape(20.dp),
            color = colors.surface,
            border = BorderStroke(1.dp, colors.border),
            shadowElevation = 8.dp,
        ) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(
                        onClick = {
                            val previous = YearMonth.of(year, month).minusMonths(1)
                            year = previous.year
                            month = previous.monthValue
                            level = "days"
                        },
                        enabled = canPrevMonth,
                    ) {
                        Icon(
                            MemoWeaveIcons.ChevronLeft,
                            contentDescription = "上月",
                            tint = if (canPrevMonth) colors.textPrimary else colors.futureDateText,
                        )
                    }
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = { level = if (level == "years") "days" else "years" },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                        ) {
                            Text(
                                "${year}年",
                                style = MaterialTheme.typography.titleMedium.copy(
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                            )
                        }
                        TextButton(
                            onClick = { level = if (level == "months") "days" else "months" },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                        ) {
                            Text(
                                "${month}月",
                                style = MaterialTheme.typography.titleMedium.copy(
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                            )
                        }
                    }
                    IconButton(
                        onClick = {
                            val next = YearMonth.of(year, month).plusMonths(1)
                            year = next.year
                            month = next.monthValue
                            level = "days"
                        },
                        enabled = canNextMonth,
                    ) {
                        Icon(
                            MemoWeaveIcons.ChevronRight,
                            contentDescription = "下月",
                            tint = if (canNextMonth) colors.textPrimary else colors.futureDateText,
                        )
                    }
                }

                Column(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(max = 420.dp)
                        .weight(1f, false)
                        .verticalScroll(rememberScrollState()),
                ) {
                    when (level) {
                        "years" -> (today.year downTo CalendarNavigation.MIN_YEAR).toList().chunked(3).forEach { years ->
                            Row(Modifier.fillMaxWidth()) {
                                years.forEach { value ->
                                    TextButton(
                                        onClick = { year = value; level = "months" },
                                        modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                                    ) {
                                        Text(
                                            "${value}年",
                                            color = if (value == year) colors.brand else colors.textPrimary,
                                            fontWeight = if (value == year) FontWeight.SemiBold else FontWeight.Normal,
                                        )
                                    }
                                }
                            }
                        }
                        "months" -> (1..12).toList().chunked(3).forEach { months ->
                            Row(Modifier.fillMaxWidth()) {
                                months.forEach { value ->
                                    val enabled = CalendarNavigation.monthSelectable(year, value, today)
                                    TextButton(
                                        onClick = { month = value; level = "days" },
                                        enabled = enabled,
                                        modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                                    ) {
                                        Text(
                                            "${value}月",
                                            color = if (!enabled) colors.futureDateText
                                            else if (value == month) colors.brand else colors.textPrimary,
                                            fontWeight = if (value == month) FontWeight.SemiBold else FontWeight.Normal,
                                        )
                                    }
                                }
                            }
                        }
                        else -> {
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .padding(bottom = 6.dp),
                            ) {
                                listOf("一", "二", "三", "四", "五", "六", "日").forEach { label ->
                                    Text(
                                        label,
                                        modifier = Modifier.weight(1f),
                                        textAlign = TextAlign.Center,
                                        style = MaterialTheme.typography.labelMedium.copy(color = colors.textMuted),
                                    )
                                }
                            }
                            CalendarNavigation.cells(year, month).chunked(7).forEach { week ->
                                Row(
                                    Modifier
                                        .fillMaxWidth()
                                        .padding(vertical = 2.dp),
                                ) {
                                    week.forEach { day ->
                                        if (day == null) {
                                            Spacer(Modifier.weight(1f).height(46.dp))
                                        } else {
                                            val selectable = CalendarNavigation.selectable(day, today)
                                            val isSelected = day == selected
                                            val isToday = day == today
                                            val hasRecord = day in recordedDates
                                            Box(
                                                modifier = Modifier
                                                    .weight(1f)
                                                    .height(46.dp)
                                                    .semantics {
                                                        contentDescription = "日期 $day"
                                                        if (!selectable) disabled()
                                                    }
                                                    .clickable(enabled = selectable) { onDay(day) },
                                                contentAlignment = Alignment.Center,
                                            ) {
                                                Column(
                                                    horizontalAlignment = Alignment.CenterHorizontally,
                                                    verticalArrangement = Arrangement.Center,
                                                ) {
                                                    Box(
                                                        modifier = Modifier
                                                            .size(34.dp)
                                                            .clip(CircleShape)
                                                            .background(if (isSelected) colors.brand else Color.Transparent)
                                                            .then(
                                                                if (isToday && !isSelected) {
                                                                    Modifier.border(1.5.dp, colors.brand, CircleShape)
                                                                } else {
                                                                    Modifier
                                                                },
                                                            ),
                                                        contentAlignment = Alignment.Center,
                                                    ) {
                                                        Text(
                                                            day.dayOfMonth.toString(),
                                                            textAlign = TextAlign.Center,
                                                            style = MaterialTheme.typography.bodyMedium.copy(
                                                                fontWeight = if (isSelected || isToday) FontWeight.SemiBold else FontWeight.Normal,
                                                                color = when {
                                                                    !selectable -> colors.futureDateText
                                                                    isSelected -> colors.onBrand
                                                                    isToday -> colors.brand
                                                                    else -> colors.textPrimary
                                                                },
                                                            ),
                                                        )
                                                    }
                                                    Spacer(Modifier.height(3.dp))
                                                    Box(
                                                        Modifier
                                                            .size(5.dp)
                                                            .clip(CircleShape)
                                                            .background(
                                                                if (hasRecord) colors.brand else Color.Transparent,
                                                            ),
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

                HorizontalDivider(color = colors.border)
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            Modifier
                                .size(6.dp)
                                .clip(CircleShape)
                                .background(colors.brand),
                        )
                        Text(
                            "青绿圆点表示当天有记录",
                            style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted),
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                        TextButton(onClick = { onDay(today) }) {
                            Text("今天", color = colors.brand)
                        }
                        TextButton(onClick = onDismiss) {
                            Text("关闭日历", color = colors.textSecondary)
                        }
                    }
                }
            }
        }
    }
}
