package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.ZoneId
import java.time.ZonedDateTime

class PerceptionScheduleEvaluatorTest {
    private val zone = ZoneId.of("Asia/Shanghai")

    private fun ms(y: Int, m: Int, d: Int, h: Int, min: Int): Long =
        ZonedDateTime.of(y, m, d, h, min, 0, 0, zone).toInstant().toEpochMilli()

    @Test
    fun disabledScheduleRemainsActiveUnlessSnoozed() {
        val now = ms(2026, 12, 14, 10, 0) // Mon
        val decision = PerceptionScheduleEvaluator.evaluate(PerceptionSchedulePolicy(scheduleEnabled = false), now, zone)
        assertTrue(decision.active)
        assertEquals(ScheduleReason.DISABLED, decision.reason)
        assertNull(decision.nextTransitionMs)

        val snoozeUntil = PerceptionScheduleEvaluator.snoozeUntilTomorrowMorning(now, zone)
        assertEquals(ms(2026, 12, 15, 0, 0), snoozeUntil)
        val snoozed = PerceptionScheduleEvaluator.evaluate(
            PerceptionSchedulePolicy(scheduleEnabled = false, snoozeUntilMs = snoozeUntil),
            now,
            zone,
        )
        assertFalse(snoozed.active)
        assertEquals(ScheduleReason.SNOOZED, snoozed.reason)
        assertEquals(snoozeUntil, snoozed.nextTransitionMs)
        assertEquals("今日已暂停", formatScheduleSleepBadge(snoozed.stateName, snoozed.nextTransitionMs, zone))
    }

    @Test
    fun normalWindowBoundariesAndNextTransition() {
        val policy = PerceptionSchedulePolicy(
            scheduleEnabled = true,
            schedules = listOf(PerceptionScheduleRule("r1", "工作日", true, listOf(1, 2, 3, 4, 5), "09:00", "18:00", "both")),
        )
        val before = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 8, 30), zone)
        assertFalse(before.active)
        assertEquals(ScheduleReason.OUTSIDE_SCHEDULE, before.reason)
        assertEquals(ms(2026, 12, 14, 9, 0), before.nextTransitionMs)
        assertEquals(
            "非感知时段 · 下次 09:00 开启",
            formatScheduleSleepBadge(before.stateName, before.nextTransitionMs, zone, nowMs = ms(2026, 12, 14, 8, 30)),
        )

        val atStart = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 9, 0), zone)
        assertTrue(atStart.active)
        assertEquals(ScheduleReason.ACTIVE, atStart.reason)
        assertEquals("工作日", atStart.activeRuleLabel)
        assertEquals(ms(2026, 12, 14, 18, 0), atStart.nextTransitionMs)

        val atEnd = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 18, 0), zone)
        assertFalse(atEnd.active)
        assertEquals(ms(2026, 12, 15, 9, 0), atEnd.nextTransitionMs)
    }

    @Test
    fun crossMidnightIncludingSundayToMondayWrap() {
        // 2026-12-20 is Sunday (7), 2026-12-21 is Monday (1)
        val policy = PerceptionSchedulePolicy(
            scheduleEnabled = true,
            schedules = listOf(PerceptionScheduleRule("r-sun", "周日晚班", true, listOf(7), "22:00", "02:00", "audio")),
        )
        assertTrue(isCrossMidnight("22:00", "02:00"))
        assertFalse(isCrossMidnight("09:00", "18:00"))

        val sunNight = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 20, 23, 30), zone)
        assertTrue(sunNight.active)
        assertEquals("周日晚班", sunNight.activeRuleLabel)
        assertEquals(ms(2026, 12, 21, 2, 0), sunNight.nextTransitionMs)

        val monEarly = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 21, 1, 59), zone)
        assertTrue(monEarly.active)
        assertEquals(ms(2026, 12, 21, 2, 0), monEarly.nextTransitionMs)

        val monEnd = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 21, 2, 0), zone)
        assertFalse(monEnd.active)
        assertEquals(ms(2026, 12, 27, 22, 0), monEnd.nextTransitionMs)

        val monNight = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 21, 23, 0), zone)
        assertFalse(monNight.active)
    }

    @Test
    fun overlappingRulesDisabledRulesAndScopeFiltering() {
        val policy = PerceptionSchedulePolicy(
            scheduleEnabled = true,
            schedules = listOf(
                PerceptionScheduleRule("a", "上午", true, listOf(1), "09:00", "12:00", "both"),
                PerceptionScheduleRule("b", "下午", true, listOf(1), "11:00", "15:00", "audio"),
                PerceptionScheduleRule("c", "已禁用", false, listOf(1), "16:00", "20:00", "both"),
                PerceptionScheduleRule("d", "仅屏幕", true, listOf(1), "20:00", "22:00", "screen"),
            ),
        )
        val morning = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 10, 0), zone, "audio")
        assertTrue(morning.active)
        assertEquals(ms(2026, 12, 14, 15, 0), morning.nextTransitionMs)

        val afternoon = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 13, 0), zone, "audio")
        assertTrue(afternoon.active)
        assertEquals("下午", afternoon.activeRuleLabel)
        assertEquals(ms(2026, 12, 14, 15, 0), afternoon.nextTransitionMs)

        val disabled = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 17, 0), zone, "audio")
        assertFalse(disabled.active)

        val screenOnlyForAudio = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 21, 0), zone, "audio")
        assertFalse(screenOnlyForAudio.active)
        assertEquals(ms(2026, 12, 21, 9, 0), screenOnlyForAudio.nextTransitionMs)

        val screenOnlyForScreen = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 21, 0), zone, "screen")
        assertTrue(screenOnlyForScreen.active)
    }

    @Test
    fun snoozeOverridesActiveWindowAndExpiresCleanly() {
        val policy = PerceptionSchedulePolicy(
            scheduleEnabled = true,
            snoozeUntilMs = ms(2026, 12, 14, 12, 0),
            schedules = listOf(PerceptionScheduleRule("r1", "全天", true, listOf(1), "09:00", "18:00", "both")),
        )
        val duringSnooze = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 11, 0), zone)
        assertFalse(duringSnooze.active)
        assertEquals(ScheduleReason.SNOOZED, duringSnooze.reason)
        assertEquals(ms(2026, 12, 14, 12, 0), duringSnooze.nextTransitionMs)

        val afterSnooze = PerceptionScheduleEvaluator.evaluate(policy, ms(2026, 12, 14, 12, 0), zone)
        assertTrue(afterSnooze.active)
        assertEquals(ScheduleReason.ACTIVE, afterSnooze.reason)
        assertEquals(ms(2026, 12, 14, 18, 0), afterSnooze.nextTransitionMs)
    }

    @Test
    fun enabledWithNoRulesIsOutsideScheduleWithNullTransition() {
        val d = PerceptionScheduleEvaluator.evaluate(PerceptionSchedulePolicy(scheduleEnabled = true), ms(2026, 12, 14, 10, 0), zone)
        assertFalse(d.active)
        assertEquals(ScheduleReason.OUTSIDE_SCHEDULE, d.reason)
        assertNull(d.nextTransitionMs)
        assertEquals("非感知时段 · 暂无启用时段", formatScheduleSleepBadge(d.stateName, d.nextTransitionMs, zone, ms(2026, 12, 14, 10, 0)))
    }

    @Test
    fun formatsNextOpenTimeForTodayTomorrowAndFutureWeekday() {
        // 2026-12-19 is Saturday, 2026-12-20 is Sunday, 2026-12-21 is Monday
        val satMorning = ms(2026, 12, 19, 5, 41)
        assertEquals("14:00", formatNextOpenTime(ms(2026, 12, 19, 14, 0), satMorning, zone))
        assertEquals(
            "非感知时段 · 下次 14:00 开启",
            formatScheduleSleepBadge(SCHEDULE_STATE_SLEEPING, ms(2026, 12, 19, 14, 0), zone, satMorning),
        )
        assertEquals("明天 09:00", formatNextOpenTime(ms(2026, 12, 20, 9, 0), satMorning, zone))
        assertEquals(
            "非感知时段 · 下次 明天 09:00 开启",
            formatScheduleSleepBadge(SCHEDULE_STATE_SLEEPING, ms(2026, 12, 20, 9, 0), zone, satMorning),
        )
        assertEquals("周一 08:30", formatNextOpenTime(ms(2026, 12, 21, 8, 30), satMorning, zone))
        assertEquals(
            "非感知时段 · 下次 周一 08:30 开启",
            formatScheduleSleepBadge(SCHEDULE_STATE_SLEEPING, ms(2026, 12, 21, 8, 30), zone, satMorning),
        )
        assertEquals("周日 22:00", formatNextOpenTime(ms(2026, 12, 27, 22, 0), ms(2026, 12, 21, 20, 0), zone))
    }
}
