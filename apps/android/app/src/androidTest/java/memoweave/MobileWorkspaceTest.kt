package memoweave

import android.content.Context
import android.content.ContextWrapper
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.*
import memoweave.ui.chat.QuestionDraftStore
import memoweave.ui.timeline.CalendarNavigation
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.time.LocalDate
import java.util.UUID

/** These tests may run only after the pinned endurance run finishes. */
@RunWith(AndroidJUnit4::class)
class MobileWorkspaceTest {
    @Test fun nativeCalendarBrowsesYearMonthWithoutCommitAndCommitsOnlySelectableDay() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val context=instrumentation.targetContext;val device=UiDevice.getInstance(instrumentation)
        fun find(selector:BySelector):UiObject2 = device.wait(Until.findObject(selector),8000)?:throw AssertionError("Missing calendar node: $selector")
        fun tap(selector:BySelector){
            val target=find(selector)
            val description=target.contentDescription?.takeIf {it.startsWith("日期 ")}
            assertTrue(activateReplayNode(instrumentation,description?:target.text,description!=null))
            device.waitForIdle()
        }
        openReplayActivity(instrumentation);device.waitForIdle()
        val today=LocalDate.now();val trigger=find(By.textEndsWith(" ▾"));val before=trigger.text;tap(By.textEndsWith(" ▾"))
        tap(By.text("${today.year}年"));tap(By.text("2024年"));tap(By.text("2月"));device.takeScreenshot(File(context.cacheDir,"calendar-public-2024-02.png"));device.dumpWindowHierarchy(File(context.cacheDir,"calendar-public-2024-02.xml"));assertEquals(29,device.findObjects(By.descStartsWith("日期 2024-02-")).size)
        val one=find(By.desc("日期 2024-02-01")).parent.visibleBounds;val two=find(By.desc("日期 2024-02-02")).parent.visibleBounds
        assertTrue(one.width()+1>=48*context.resources.displayMetrics.density);assertTrue(two.left>=one.right)
        device.takeScreenshot(File(context.cacheDir,"calendar-public-2024-02.png"))
        tap(By.text("关闭日历"));assertEquals(before,find(By.textEndsWith(" ▾")).text)
        tap(By.textEndsWith(" ▾"));tap(By.text("${today.year}年"));tap(By.text("2024年"));tap(By.text("2月"));tap(By.desc("日期 2024-02-29"));assertEquals("2024-02-29 ▾",find(By.textEndsWith(" ▾")).text)
        tap(By.textEndsWith(" ▾"));tap(By.text("2024年"));tap(By.text("${today.year}年"));tap(By.text("${today.monthValue}月"))
        val tomorrow=today.plusDays(1)
        if(tomorrow.monthValue==today.monthValue){val future=find(By.desc("日期 $tomorrow"));assertFalse(future.parent.isEnabled);assertFalse(activateReplayNode(instrumentation,"日期 $tomorrow",description=true));device.waitForIdle();assertNotNull(find(By.text("关闭日历")))}
        tap(By.text("今天"));assertEquals("$today ▾",find(By.textEndsWith(" ▾")).text)
        assertFalse(context.assets.list("calendar").orEmpty().contains("navigation.json"))
        val truth=JSONObject(instrumentation.context.assets.open("calendar/navigation.json").bufferedReader().use {it.readText()});val months=truth.getJSONArray("months");for(i in 0 until months.length()){val row=months.getJSONObject(i);val cells=CalendarNavigation.cells(row.getInt("year"),row.getInt("month"));assertEquals(row.getInt("days"),cells.filterNotNull().size);assertEquals(row.getInt("leading"),cells.indexOfFirst {it!=null});assertEquals(row.getInt("weeks"),cells.size/7)}
        assertFalse(memoweave.capture.CaptureState.captureOpen.get())
    }
    @Test fun actualKeystoreDraftSurvivesNewStoreAndRejectsStaleRevisionAndCiphertextTamper() {
        val base=InstrumentationRegistry.getInstrumentation().targetContext;val directory=File(base.cacheDir,"draft-probe-${UUID.randomUUID()}").apply {mkdirs()};val scoped=object:ContextWrapper(base){override fun getNoBackupFilesDir()=directory;override fun getApplicationContext():Context=this}
        val text="明确编写的未发送草稿 ${UUID.randomUUID()}：明天继续核对公开预算。";val store=QuestionDraftStore(scoped);val draft=store.save(text,LocalDate.of(2024,2,29),null);val encrypted=File(directory,"question-draft.mwd").readBytes();assertFalse(encrypted.toString(Charsets.UTF_8).contains(text));val reopened=QuestionDraftStore(scoped).load()!!;assertEquals(draft,reopened)
        try{store.save("不能覆盖旧版本",null,null);fail("stale draft revision must be rejected")}catch(_:IllegalArgumentException){}
        val changed=store.save(text+" 本次修订",LocalDate.now(),draft.revision);assertEquals(draft.revision+1,changed.revision);store.delete(changed.revision);assertNull(QuestionDraftStore(scoped).load())
        val next=store.save(text,null,null);val path=File(directory,"question-draft.mwd");val corrupt=path.readBytes();corrupt[corrupt.lastIndex]=(corrupt.last().toInt() xor 1).toByte();path.writeBytes(corrupt);try{store.load();fail("tampered encrypted draft must fail")}catch(_:javax.crypto.AEADBadTagException){};assertTrue(next.revision==1L)
    }
}
