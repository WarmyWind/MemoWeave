package memoweave.capture

import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZonedDateTime

/**
 * Pure active-perception schedule evaluator mirroring Desktop's `perception_policy::evaluate_schedule`:
 * - Snooze override takes precedence even when `scheduleEnabled` is false.
 * - Supports cross-midnight intervals (e.g. 22:00 -> 02:00, including Sun 7 -> Mon 1).
 * - Merges overlapping or adjacent intervals for accurate `nextTransitionMs`.
 * - Filters rules by `enabled` and `scope` ("both" / "audio" / "screen").
 * - Handles DST transitions via `ZonedDateTime.of` (advances spring-forward gaps, keeps earlier offset on overlap).
 */
object PerceptionScheduleEvaluator {
    private data class Interval(val startMs: Long, var endMs: Long, val label: String)

    fun parseHm(value: String): LocalTime? {
        if (value.length != 5 || value[2] != ':') return null
        val hour = value.substring(0, 2).toIntOrNull() ?: return null
        val minute = value.substring(3, 5).toIntOrNull() ?: return null
        if (hour !in 0..23 || minute !in 0..59) return null
        if (!value[0].isDigit() || !value[1].isDigit() || !value[3].isDigit() || !value[4].isDigit()) return null
        return LocalTime.of(hour, minute)
    }

    fun matchesScope(channel: String, scope: String): Boolean = when {
        scope == "both" -> true
        channel == "audio" && scope == "audio" -> true
        channel == "screen" && scope == "screen" -> true
        else -> false
    }

    fun resolveLocalMs(date: LocalDate, time: LocalTime, zoneId: ZoneId): Long =
        ZonedDateTime.of(date, time, zoneId).toInstant().toEpochMilli()

    /**
     * Computes next local midnight (00:00 of tomorrow), matching Desktop's `snooze_perception_today`
     * (`next_local_midnight_ms`).
     */
    fun snoozeUntilTomorrowMorning(
        nowMillis: Long,
        zoneId: ZoneId = ZoneId.systemDefault(),
    ): Long {
        val tomorrow = Instant.ofEpochMilli(nowMillis).atZone(zoneId).toLocalDate().plusDays(1)
        return resolveLocalMs(tomorrow, LocalTime.MIDNIGHT, zoneId)
    }

    fun evaluate(
        policy: PerceptionSchedulePolicy,
        nowMillis: Long,
        zoneId: ZoneId = ZoneId.systemDefault(),
        channel: String = "audio",
    ): ScheduleDecision {
        val snoozeUntil = policy.snoozeUntilMs
        if (snoozeUntil != null && nowMillis < snoozeUntil) {
            return ScheduleDecision(
                active = false,
                reason = ScheduleReason.SNOOZED,
                nextTransitionMs = snoozeUntil,
                activeRuleLabel = null,
            )
        }
        if (!policy.scheduleEnabled) {
            return ScheduleDecision(
                active = true,
                reason = ScheduleReason.DISABLED,
                nextTransitionMs = null,
                activeRuleLabel = null,
            )
        }
        val today = Instant.ofEpochMilli(nowMillis).atZone(zoneId).toLocalDate()
        val raw = mutableListOf<Interval>()
        for (rule in policy.schedules) {
            if (!rule.enabled || !matchesScope(channel, rule.scope)) continue
            val startTime = parseHm(rule.startHm) ?: continue
            val endTime = parseHm(rule.endHm) ?: continue
            val wraps = !startTime.isBefore(endTime)
            val days = rule.daysOfWeek.toSet()
            if (days.isEmpty()) continue
            for (offsetDays in -1L..8L) {
                val day = today.plusDays(offsetDays)
                if (day.dayOfWeek.value !in days) continue
                val startMs = resolveLocalMs(day, startTime, zoneId)
                val endDay = if (wraps) day.plusDays(1) else day
                val endMs = resolveLocalMs(endDay, endTime, zoneId)
                if (endMs > startMs) {
                    raw.add(Interval(startMs, endMs, rule.label))
                }
            }
        }
        if (raw.isEmpty()) {
            return ScheduleDecision(
                active = false,
                reason = ScheduleReason.OUTSIDE_SCHEDULE,
                nextTransitionMs = null,
                activeRuleLabel = null,
            )
        }
        raw.sortWith(compareBy<Interval> { it.startMs }.thenBy { it.endMs })
        val merged = mutableListOf<Interval>()
        for (interval in raw) {
            val last = merged.lastOrNull()
            if (last != null && interval.startMs <= last.endMs) {
                if (interval.endMs > last.endMs) last.endMs = interval.endMs
            } else {
                merged.add(interval.copy())
            }
        }
        for (interval in merged) {
            if (nowMillis in interval.startMs until interval.endMs) {
                val activeLabel = raw.firstOrNull { nowMillis in it.startMs until it.endMs }?.label
                    ?: interval.label
                return ScheduleDecision(
                    active = true,
                    reason = ScheduleReason.ACTIVE,
                    nextTransitionMs = interval.endMs,
                    activeRuleLabel = activeLabel,
                )
            }
        }
        val nextStart = merged.firstOrNull { it.startMs > nowMillis }?.startMs
        return ScheduleDecision(
            active = false,
            reason = ScheduleReason.OUTSIDE_SCHEDULE,
            nextTransitionMs = nextStart,
            activeRuleLabel = null,
        )
    }
}
