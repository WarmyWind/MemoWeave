package memoweave.capture

import kotlinx.serialization.Serializable
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@Serializable
data class PerceptionScheduleRule(
    val id: String,
    val label: String,
    val enabled: Boolean = true,
    /** ISO weekdays: 1 = Monday .. 7 = Sunday. */
    val daysOfWeek: List<Int> = listOf(1, 2, 3, 4, 5),
    /** Local wall-clock "HH:mm". */
    val startHm: String = "09:00",
    /** Local wall-clock "HH:mm". When startHm >= endHm, wraps past midnight. */
    val endHm: String = "18:00",
    /** "both", "audio", or "screen". Android enforces audio/both and ignores screen-only. */
    val scope: String = "both",
)

@Serializable
data class PerceptionSchedulePolicy(
    val scheduleEnabled: Boolean = false,
    val snoozeUntilMs: Long? = null,
    val schedules: List<PerceptionScheduleRule> = emptyList(),
    val revision: Long = 0L,
    val updatedAtMs: Long = 0L,
    val syncedFromDesktop: Boolean = false,
    val lastSyncedAtMs: Long? = null,
)

enum class ScheduleReason {
    ACTIVE,
    DISABLED,
    SNOOZED,
    OUTSIDE_SCHEDULE,
}

data class ScheduleDecision(
    val active: Boolean,
    val reason: ScheduleReason,
    val nextTransitionMs: Long? = null,
    val activeRuleLabel: String? = null,
) {
    val stateName: String
        get() = when {
            active -> SCHEDULE_STATE_ACTIVE
            reason == ScheduleReason.SNOOZED -> SCHEDULE_STATE_SNOOZED
            else -> SCHEDULE_STATE_SLEEPING
        }
}

const val SCHEDULE_STATE_ACTIVE = "active"
const val SCHEDULE_STATE_SLEEPING = "sleeping_schedule"
const val SCHEDULE_STATE_SNOOZED = "snoozed"

data class DesktopScheduleSnapshot(
    val scheduleEnabled: Boolean,
    val snoozeUntilMs: Long? = null,
    val schedules: List<PerceptionScheduleRule>,
    val revision: Long,
    val updatedAtMs: Long,
)

object PerceptionSchedulePresets {
    fun workdays(): PerceptionScheduleRule = PerceptionScheduleRule(
        id = "preset-workdays",
        label = "工作日",
        enabled = true,
        daysOfWeek = listOf(1, 2, 3, 4, 5),
        startHm = "09:00",
        endHm = "18:00",
        scope = "both",
    )

    fun allDay(): PerceptionScheduleRule = PerceptionScheduleRule(
        id = "preset-allday",
        label = "全天",
        enabled = true,
        daysOfWeek = listOf(1, 2, 3, 4, 5, 6, 7),
        startHm = "08:00",
        endHm = "22:00",
        scope = "both",
    )

    fun night(): PerceptionScheduleRule = PerceptionScheduleRule(
        id = "preset-night",
        label = "夜间",
        enabled = true,
        daysOfWeek = listOf(1, 2, 3, 4, 5, 6, 7),
        startHm = "22:00",
        endHm = "02:00",
        scope = "both",
    )
}

private val HM_FORMATTER: DateTimeFormatter = DateTimeFormatter.ofPattern("HH:mm")
private val WEEKDAY_ZH = arrayOf("周一", "周二", "周三", "周四", "周五", "周六", "周日")

fun isValidHm(value: String): Boolean = PerceptionScheduleEvaluator.parseHm(value) != null

fun isCrossMidnight(startHm: String, endHm: String): Boolean {
    val start = PerceptionScheduleEvaluator.parseHm(startHm) ?: return false
    val end = PerceptionScheduleEvaluator.parseHm(endHm) ?: return false
    return start.isAfter(end)
}

fun formatHm(epochMs: Long, zoneId: ZoneId = ZoneId.systemDefault()): String =
    Instant.ofEpochMilli(epochMs).atZone(zoneId).format(HM_FORMATTER)

fun formatNextOpenTime(
    epochMs: Long,
    nowMs: Long = System.currentTimeMillis(),
    zoneId: ZoneId = ZoneId.systemDefault(),
): String {
    val target = Instant.ofEpochMilli(epochMs).atZone(zoneId)
    val today = Instant.ofEpochMilli(nowMs).atZone(zoneId).toLocalDate()
    val targetDate = target.toLocalDate()
    val hm = target.format(HM_FORMATTER)
    return when (targetDate) {
        today -> hm
        today.plusDays(1) -> "明天 $hm"
        else -> "${WEEKDAY_ZH[targetDate.dayOfWeek.value - 1]} $hm"
    }
}

fun formatScheduleSleepBadge(
    scheduleState: String,
    nextTransitionMs: Long?,
    zoneId: ZoneId = ZoneId.systemDefault(),
    nowMs: Long = System.currentTimeMillis(),
): String = when (scheduleState) {
    SCHEDULE_STATE_SNOOZED -> "今日已暂停"
    SCHEDULE_STATE_SLEEPING -> {
        if (nextTransitionMs != null) {
            "非感知时段 · 下次 ${formatNextOpenTime(nextTransitionMs, nowMs, zoneId)} 开启"
        } else {
            "非感知时段 · 暂无启用时段"
        }
    }
    else -> ""
}
