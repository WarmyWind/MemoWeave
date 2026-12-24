package memoweave.ui.timeline

import java.time.LocalDate
import java.time.YearMonth

/** Civil dates only. Browsing a year/month never submits a timeline day. */
object CalendarNavigation {
    const val MIN_YEAR=1900
    fun selectable(date:LocalDate,today:LocalDate)=date.year>=MIN_YEAR&&!date.isAfter(today)
    fun cells(year:Int,month:Int):List<LocalDate?> {
        require(year in MIN_YEAR..9999)
        val ym=YearMonth.of(year,month);val leading=ym.atDay(1).dayOfWeek.value-1
        val size=((leading+ym.lengthOfMonth()+6)/7)*7
        return (0 until size).map {index->if(index<leading||index>=leading+ym.lengthOfMonth())null else ym.atDay(index-leading+1)}
    }
    fun monthSelectable(year:Int,month:Int,today:LocalDate)=year>=MIN_YEAR&&YearMonth.of(year,month)<=YearMonth.from(today)
    fun shift(date:LocalDate,days:Long)=date.plusDays(days)
}

data class DayRolloverResolution(
    val nextSelectedDate: LocalDate,
    val nextLastKnownToday: LocalDate,
    val advancedToNewToday: Boolean,
)

/**
 * Resolves calendar day rollover on Activity `ON_RESUME`.
 * If the system calendar moved to a newer date AND the user was viewing the prior "today"
 * (not manually browsing an older historical date), automatically advances `selectedDate` to `currentToday`.
 */
fun resolveDayRollover(
    selectedDate: LocalDate,
    lastKnownToday: LocalDate,
    currentToday: LocalDate,
): DayRolloverResolution {
    if (!currentToday.isAfter(lastKnownToday)) {
        return DayRolloverResolution(
            nextSelectedDate = selectedDate,
            nextLastKnownToday = currentToday,
            advancedToNewToday = false,
        )
    }
    val shouldAdvance = selectedDate == lastKnownToday
    return DayRolloverResolution(
        nextSelectedDate = if (shouldAdvance) currentToday else selectedDate,
        nextLastKnownToday = currentToday,
        advancedToNewToday = shouldAdvance,
    )
}
