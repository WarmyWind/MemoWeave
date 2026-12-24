package memoweave.ui

import memoweave.ui.timeline.CalendarNavigation
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.time.LocalDate

class CalendarNavigationTest {
    @Test fun sharedDesktopAndroidCivilTruth() {
        val truth=Json.parseToJsonElement(File(System.getProperty("memoweave.workspaceRoot"),"evals/fixtures/calendar/navigation.json").readText()).jsonObject
        truth.getValue("months").jsonArray.forEach {item->val row=item.jsonObject;val cells=CalendarNavigation.cells(row.getValue("year").jsonPrimitive.int,row.getValue("month").jsonPrimitive.int);assertEquals(row.getValue("days").jsonPrimitive.int,cells.filterNotNull().size);assertEquals(row.getValue("leading").jsonPrimitive.int,cells.indexOfFirst {it!=null});assertEquals(row.getValue("weeks").jsonPrimitive.int,cells.size/7)}
        truth.getValue("shifts").jsonArray.forEach {item->val row=item.jsonObject;assertEquals(row.getValue("expected").jsonPrimitive.content,CalendarNavigation.shift(LocalDate.parse(row.getValue("from").jsonPrimitive.content),row.getValue("days").jsonPrimitive.long).toString())}
        truth.getValue("selectable").jsonArray.forEach {item->val row=item.jsonObject;assertEquals(row.getValue("expected").jsonPrimitive.boolean,CalendarNavigation.selectable(LocalDate.parse(row.getValue("date").jsonPrimitive.content),LocalDate.parse(row.getValue("today").jsonPrimitive.content)))}
    }
}
