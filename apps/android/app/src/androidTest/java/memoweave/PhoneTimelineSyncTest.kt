package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import android.os.Bundle
import android.os.SystemClock
import androidx.activity.compose.setContent
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.BySelector
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import memoweave.capture.CaptureState
import memoweave.contracts.OccurrenceTime
import memoweave.sync.NativeSyncClient
import memoweave.sync.PhoneControls
import memoweave.sync.PhoneSyncView
import memoweave.sync.PhoneTimelineStore
import memoweave.sync.ReceiptLedger
import memoweave.sync.SyncCoordinator
import memoweave.syncwire.PhoneEventStage
import memoweave.syncwire.TimelineDay
import memoweave.ui.PhoneWorkspace
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class PhoneTimelineSyncTest {
    @Serializable
    private data class Fixture(val events: List<Expected>)

    @Serializable
    private data class Expected(val id: String, val stage: PhoneEventStage, val at: String, val label: String)

    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val ui = UiDevice.getInstance(instrumentation)
    private fun stage(name: String, value: String) {
        instrumentation.sendStatus(2, Bundle().apply { putString(name, value) })
    }
    private fun find(selector: BySelector) = checkNotNull(ui.wait(Until.findObject(selector), 8000)) {
        "Missing timeline UI element $selector"
    }
    private fun tap(label: String) {
        find(By.text(label))
        check(activateReplayNode(instrumentation, label)) { "Timeline action unavailable for $label" }
        ui.waitForIdle()
    }
    private fun await(message: String, ready: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 40000
        do {
            if (ready()) return
            SystemClock.sleep(220)
        } while (SystemClock.elapsedRealtime() < end)
        fail(message)
    }

    @Test fun actualDesktopDayRemainsReadableOfflineAndReflectsSourceDeletion() {
        val base = instrumentation.targetContext
        val directory = File(base.cacheDir, "phone-timeline-replay-${UUID.randomUUID()}").apply { mkdirs() }
        val scope = object : ContextWrapper(base) {
            override fun getApplicationContext(): Context = this
            override fun getNoBackupFilesDir(): File = directory
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
                super.getSharedPreferences("${directory.name}-$name", mode)
        }
        val fixture = File(base.filesDir, "desktop-phone-timeline-test.json")
        val code = File(base.filesDir, "desktop-host-sync-test.json")
        var activity: MainActivity? = null
        try {
            val expected = Json.decodeFromString(Fixture.serializer(), fixture.readText()).events
            val client = NativeSyncClient(scope)
            val store = PhoneTimelineStore(scope)
            client.pair(code.readText()) { stage("phone_fingerprint", it) }
            val zone = ZoneId.systemDefault()
            val date = Instant.parse(expected.first().at).atZone(zone).toLocalDate()
            assertEquals(LocalDate.now(zone), date)
            val day = TimelineDay(date.toString(), zone.id)
            val earlier = if (date.dayOfMonth > 1) date.withDayOfMonth(1) else date.minusMonths(1)
            val previous = TimelineDay(earlier.toString(), zone.id)
            val alternateZone = if (zone.id == "Asia/Shanghai") ZoneId.of("UTC") else ZoneId.of("Asia/Shanghai")
            val alternateDate = Instant.parse(expected.first().at).atZone(alternateZone).toLocalDate()
            val alternate = TimelineDay(alternateDate.toString(), alternateZone.id)
            fun assertEvents(selected: TimelineDay) {
                val snapshot = requireNotNull(store.load(selected)).snapshot
                assertEquals(expected.map { it.id }.toSet(), snapshot.events.map { it.id }.toSet())
                expected.forEach { entry ->
                    val event = snapshot.events.single { it.id == entry.id }
                    assertEquals(entry.stage, event.stage)
                    val at = (event.occurred as OccurrenceTime.Known).at
                    assertEquals(Instant.parse(entry.at), Instant.parse(at.utc))
                }
            }
            client.refreshTimeline(alternate)
            assertEvents(alternate)
            stage("desktop_sync_stage", "timeline_transport")
            val owner = openReplayActivity(instrumentation)
            activity = owner
            instrumentation.runOnMainSync {
                owner.setContent {
                    MaterialTheme {
                        val capture by CaptureState.state.collectAsState()
                        var selected by remember { mutableStateOf(date) }
                        val draft = remember { mutableStateOf<String?>(null) }
                        PhoneWorkspace(scope, capture, 0, {}, selected, { selected = it }, draft,
                            {}, { error("The desktop-event test never opens a microphone") }, {}, {})
                    }
                }
            }
            SyncCoordinator.refresh(scope)
            tap("刷新电脑事件")
            await("The selected day did not receive an authenticated result") {
                val status = PhoneSyncView.state.value
                check(status.timelineError == null) { status.text }
                store.load(day)?.snapshot?.events?.map { it.id }?.toSet() == expected.map { it.id }.toSet()
            }
            expected.forEach { find(By.text(it.label)) }
            assertEvents(day)
            val encrypted = File(directory, "phone-timeline.mwt").readText()
            assertTrue(expected.none { encrypted.contains(it.id) })
            assertFalse(CaptureState.captureOpen.get())
            assertTrue(ReceiptLedger(scope).rows().isEmpty())

            tap("$date ▾")
            if (earlier.month != date.month) tap("上月")
            find(By.desc("日期 $earlier"))
            check(activateReplayNode(instrumentation, "日期 $earlier", description = true))
            find(By.text("$earlier ▾"))
            expected.forEach { assertTrue(ui.wait(Until.gone(By.text(it.label)), 4000)) }
            tap("刷新电脑事件")
            find(By.text("这一天没有返回可查看的电脑事件"))
            assertTrue(requireNotNull(store.load(previous)).snapshot.events.isEmpty())
            tap("$earlier ▾")
            tap("今天")
            expected.forEach { find(By.text(it.label)) }
            stage("desktop_sync_stage", "timeline_online")

            await("Expected to be offline on the paired loopback endpoint") {
                runCatching { client.refreshControls() }.isFailure
            }
            tap("刷新电脑事件")
            find(By.text("暂时无法连接电脑核对事件"))
            expected.forEach { find(By.text(it.label)) }
            assertEvents(day)
            assertEvents(alternate)
            assertTrue(requireNotNull(PhoneTimelineStore(scope).load(previous)).snapshot.events.isEmpty())
            val args = InstrumentationRegistry.getArguments()
            val checkReceipts = args.getString("checkCacheReceipts") == "true"
            val blockedWorkFile = File(directory, "phone-work.mww.new")
            val obstruction = File(blockedWorkFile, "injected-io-failure")
            if (checkReceipts) {
                check(blockedWorkFile.mkdir())
                obstruction.writeText("Test-owned directory entry")
            }
            stage("desktop_sync_stage", "timeline_offline")

            val checkRetention = args.getString("checkRetention") == "true"
            val previousView = requireNotNull(store.load(day)).snapshot
            if (checkRetention) {
                await("Expected to reconnect for the new retention policy") {
                    runCatching { client.refreshControls() }.isSuccess
                }
                val newControl = PhoneControls.current(scope).version
                assertEquals(previousView.control.epochs, newControl.epochs)
                assertTrue("Retention did not advance the control version", newControl.version > previousView.control.version)
                assertFalse(File(directory, "phone-timeline.mwt").exists())
                for (cachedDay in listOf(day, previous, alternate)) assertNull(store.load(cachedDay))
                expected.forEach { assertTrue(ui.wait(Until.gone(By.text(it.label)), 4000)) }
                if (checkReceipts) {
                    assertTrue(obstruction.isFile)
                    stage("desktop_sync_stage", "retention_receipt_partial")
                    await("Expected the listener to close for the receipt checkpoint") {
                        runCatching { client.refreshControls() }.isFailure
                    }
                    assertTrue(obstruction.delete())
                    assertTrue(blockedWorkFile.delete())
                    stage("desktop_sync_stage", "retention_receipt_retry_ready")
                    await("Expected to retry the failed cache proof") {
                        runCatching { client.refreshControls() }.isSuccess
                    }
                    assertEquals("Retry should settle the same control", newControl, PhoneControls.current(scope).version)
                    stage("desktop_sync_stage", "retention_receipt_retried")
                }
            }
            await("Expected the same events after listener restart") {
                runCatching { client.refreshTimeline(day) }.isSuccess
            }
            assertEvents(day)
            if (checkRetention) {
                val current = requireNotNull(store.load(day)).snapshot
                assertTrue(Instant.parse(requireNotNull(current.readable_until).utc)
                    .isBefore(Instant.parse(requireNotNull(previousView.readable_until).utc)))
                stage("phone_retention_metrics", "kind=timeline controls=${previousView.control.version}->${current.control.version} " +
                    "epochs_unchanged=true cached_days=3 cache_removed=true refreshed_with_shorter_deadline=true")
            }
            val deletion = PhoneControls.current(scope).version.epochs.deletion
            stage("desktop_sync_stage", "timeline_reconnected")
            await("Desktop deletion did not retract the projected day") {
                runCatching { client.refreshTimeline(day) }.isSuccess &&
                    PhoneControls.current(scope).version.epochs.deletion > deletion &&
                    store.load(day)?.snapshot?.events?.isEmpty() == true
            }
            expected.forEach { assertTrue(ui.wait(Until.gone(By.text(it.label)), 4000)) }
            find(By.text("这一天没有返回可查看的电脑事件"))
            assertNull(store.load(previous))
            assertNull(store.load(alternate))
            assertFalse(CaptureState.captureOpen.get())
            instrumentation.addResults(Bundle().apply {
                putString("phone_timeline_metrics", "same_events=${expected.size} multiple_dates=true timezone=true " +
                    "encrypted=true offline=true deletion=true automatic_capture=false")
            })
            stage("desktop_sync_stage", "timeline_deleted")
        } finally {
            activity?.let { owner -> instrumentation.runOnMainSync { owner.finish() } }
            fixture.delete()
            code.delete()
            for (name in listOf("paired-host", "remote-controls", "sync-receipts")) {
                scope.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit()
            }
            check(directory.parentFile == base.cacheDir && directory.name.startsWith("phone-timeline-replay-"))
            directory.deleteRecursively()
        }
    }
}
