package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import android.os.Bundle
import android.os.SystemClock
import android.view.inputmethod.InputMethodManager
import androidx.activity.compose.setContent
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.BySelector
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import memoweave.cache.AudioCache
import memoweave.cache.CachedAudio
import memoweave.capture.CaptureState
import memoweave.capture.OpusEncoder
import memoweave.capture.SileroVad
import memoweave.contracts.SourceRef
import memoweave.sync.ManifestCodec
import memoweave.sync.NativeSyncClient
import memoweave.sync.PhoneControls
import memoweave.sync.PhoneIds
import memoweave.sync.PhoneSyncView
import memoweave.sync.PhoneWorkStore
import memoweave.sync.ReceiptLedger
import memoweave.sync.SyncCoordinator
import memoweave.syncwire.PhoneTaskState
import memoweave.syncwire.TimelineDay
import memoweave.ui.PhoneWorkspace
import memoweave.ui.chat.QuestionDraftStore
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.time.Instant
import java.time.ZoneId
import java.time.LocalDate
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class DesktopHostSyncTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    private fun milestone(name: String, value: String) {
        instrumentation.sendStatus(2, Bundle().apply { putString(name, value) })
    }

    private fun await(message: String, condition: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + 40000
        do {
            if (condition()) return
            SystemClock.sleep(250)
        } while (SystemClock.elapsedRealtime() < deadline)
        fail(message)
    }

    @Test fun pairedDesktopPersistsTwentyPublicClipsAcrossListenerRestartAndRevocation() {
        val base = instrumentation.targetContext
        val folder = File(base.cacheDir, "desktop-host-sync-${UUID.randomUUID()}").apply { mkdirs() }
        val scope = object : ContextWrapper(base) {
            override fun getApplicationContext(): Context = this
            override fun getNoBackupFilesDir(): File = folder
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
                super.getSharedPreferences("${folder.name}-$name", mode)
        }
        val pairCode = File(base.filesDir, "desktop-host-sync-test.json")
        val checkOfflineDeletion = InstrumentationRegistry.getArguments().getString("checkOfflineDeletion") == "true"
        val checkUnuploadedCopy = InstrumentationRegistry.getArguments().getString("checkUnuploadedCopy") == "true"
        val checkEmergencyStop = InstrumentationRegistry.getArguments().getString("checkEmergencyStop") == "true"
        val checkPhoneWork = InstrumentationRegistry.getArguments().getString("checkPhoneWork") == "true"
        val dualCaptureReplay = InstrumentationRegistry.getArguments().getString("dualCaptureReplay") == "true"
        val checkTimelineAbsent = InstrumentationRegistry.getArguments().getString("checkTimelineAbsent") == "true"
        check(!checkUnuploadedCopy || checkOfflineDeletion)
        check(!dualCaptureReplay || checkPhoneWork)
        try {
            val client = NativeSyncClient(scope)
            client.pair(pairCode.readText()) { milestone("phone_fingerprint", it) }
            assertFalse(CaptureState.captureOpen.get())
            await("The desktop did not grant capture to the paired device") {
                client.refreshControls()
                PhoneControls.captureAllowed(scope)
            }
            assertFalse(CaptureState.captureOpen.get())

            val cache = AudioCache(scope)
            val device = PhoneIds.device(scope)
            val boot = PhoneIds.boot(scope)
            val control = PhoneControls.current(scope).version
            val assets = instrumentation.context.assets
            val recordings = assets.list("public").orEmpty()
                .filter { it.startsWith("public-") && it.endsWith(".pcm") }.sorted()
            assertEquals(8, recordings.size)
            val encoder = OpusEncoder(scope)
            repeat(20) { index ->
                val name = recordings[index % recordings.size]
                val bytes = if (dualCaptureReplay && index < 2) {
                    File(base.filesDir, "desktop-dual-$index.pcm").let { file ->
                        check(file.length() == 224_000L)
                        file.readBytes()
                    }
                } else {
                    assets.open("public/$name").use { it.readBytes() }
                }
                val input = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
                val samples = ShortArray(bytes.size / 2) { input.short }
                bytes.fill(0)
                try {
                    val audio = encoder.encode(samples)
                    try {
                        cache.save(
                            CachedAudio(
                                id = UUID.randomUUID().toString(), deviceId = device,
                                streamId = UUID.randomUUID().toString(), sequence = 1,
                                bootId = boot, captureStartUtc = Instant.now().minusSeconds(index.toLong()).toString(),
                                originalTimezone = "UTC", captureStartElapsedMs = SystemClock.elapsedRealtime(),
                                inputStart = 0, inputEnd = samples.size.toLong(), coreStart = 0,
                                coreEnd = samples.size.toLong(), vadSha256 = SileroVad.SHA256,
                                audioSha256 = AudioCache.sha256(audio), audioBytes = audio.size,
                                quality = "normal", captureControl = control,
                            ),
                            audio,
                        )
                    } finally {
                        audio.fill(0)
                    }
                } finally {
                    samples.fill(0)
                }
            }

            val ledger = ReceiptLedger(scope)
            client.syncOnce()
            val original = ledger.rows().associate { it.source to it.storageReceipt }
            val originalFiles = ledger.rows().associate { it.source to requireNotNull(it.localId) }
            assertEquals(20, original.size)
            assertEquals(20, original.values.filterNotNull().toSet().size)
            if (checkTimelineAbsent) {
                val zone = ZoneId.systemDefault()
                val day = TimelineDay(LocalDate.now(zone).toString(), zone.id)
                assertTrue(runCatching { client.refreshTimeline(day) }.isFailure)
                assertEquals(original, ledger.rows().associate { it.source to it.storageReceipt })
                milestone("timeline_unsupported_preserved_audio", "20")
            }
            val targets = if (checkOfflineDeletion) ledger.rows().take(2).map { it.source } else emptyList()
            val stale = targets.firstOrNull()
            val binary = targets.getOrNull(1)
            if (stale != null && binary != null) {
                milestone("offline_delete_source", "${stale.device_id}:${stale.stream_id}:${stale.sequence}")
                milestone("offline_binary_source", "${binary.device_id}:${binary.stream_id}:${binary.sequence}")
            }
            milestone("desktop_sync_stage", "stored")

            if (checkPhoneWork) {
                verifyPhoneWork(base, scope, client, ledger)
                return
            }

            await("Expected a connection failure while the desktop listener is stopped") {
                runCatching { client.refreshControls() }.isFailure
            }
            assertEquals(20, cache.committedCount())
            assertEquals(original, ledger.rows().associate { it.source to it.storageReceipt })
            val lateCopies = if (checkUnuploadedCopy) {
                cache.read(originalFiles.getValue(requireNotNull(stale))).use { payload ->
                    val originalCapture = payload.manifest
                    val replay = originalCapture.copy(id = UUID.randomUUID().toString(), streamId = UUID.randomUUID().toString())
                    // A separate capture can legitimately have the same bytes.
                    val eligible = originalCapture.copy(
                        id = UUID.randomUUID().toString(),
                        streamId = UUID.randomUUID().toString(),
                        captureStartUtc = Instant.now().toString(),
                        captureStartElapsedMs = maxOf(originalCapture.captureStartElapsedMs + 1, SystemClock.elapsedRealtime()),
                    )
                    listOf("offline_unuploaded_source" to replay, "offline_eligible_source" to eligible).associate { (name, clip) ->
                        cache.save(clip, payload.audio)
                        val manifest = ManifestCodec.build(clip, payload.audio)
                        assertNull(ledger.current(manifest.source))
                        milestone(name, "${manifest.source.device_id}:${manifest.source.stream_id}:${manifest.source.sequence}")
                        name to (clip.id to manifest.source)
                    }.also { assertEquals(22, cache.committedCount()) }
                }
            } else emptyMap()
            val unuploaded = lateCopies["offline_unuploaded_source"]
            val eligible = lateCopies["offline_eligible_source"]
            val previousDeletion = PhoneControls.current(scope).version.epochs.deletion
            milestone("desktop_sync_stage", "disconnected")
            if (checkEmergencyStop) {
                await("The paired phone did not acknowledge the actual desktop stop") {
                    runCatching { client.refreshControls() }.isSuccess && !PhoneControls.captureAllowed(scope)
                }
                assertFalse(CaptureState.captureOpen.get())
                assertEquals(original, ledger.rows().associate { it.source to it.storageReceipt })
                assertEquals(20, cache.committedCount())
                milestone("desktop_sync_stage", "emergency_observed")
                return
            }
            if (stale != null && binary != null) {
                await("One synchronization must apply cleanup before finishing content transfer") {
                    runCatching { client.syncOnce() }.isSuccess &&
                        PhoneControls.current(scope).version.epochs.deletion > previousDeletion &&
                        !PhoneControls.allowsSource(scope, stale) && !PhoneControls.allowsBinary(scope, binary)
                }
                assertFalse(PhoneControls.allowsBinary(scope, stale))
                assertTrue(PhoneControls.allowsSource(scope, binary))
                val retainedIds = cache.committedIds().toSet()
                assertEquals((originalFiles - stale - binary).values.toSet() + lateCopies.values.map { it.first }, retainedIds)
                val currentReceipts = ledger.rows().associate { it.source to it.storageReceipt }
                assertEquals(original - stale, currentReceipts - lateCopies.values.map { it.second }.toSet())
                if (unuploaded != null) {
                    assertNull(ledger.current(unuploaded.second)?.storageReceipt)
                    assertNotNull(ledger.current(requireNotNull(eligible).second)?.storageReceipt)
                    assertEquals("本次同步已结束，仍有 1 段未取得电脑保存回执", PhoneSyncView.state.value.text)
                    milestone("offline_unuploaded_outcome", "local_copy=true:sync_completed=true")
                    milestone("offline_eligible_outcome", "saved_receipt")
                } else {
                    assertTrue(PhoneSyncView.state.value.text.startsWith("本次同步已完成"))
                }
                milestone("desktop_sync_stage", "delete_applied")
                assertEquals(original[binary], ledger.current(binary)?.storageReceipt)
                milestone("offline_binary_receipt", "unchanged")
                milestone("offline_delete_replay", "remaining_sources_synchronized")
                milestone("offline_delete_retention", "${cache.committedCount()}:${ledger.current(stale) != null}")
                milestone("desktop_sync_stage", "delete_replay")
                await("Revoked device could still connect") { runCatching { client.refreshControls() }.isFailure }
                assertFalse(CaptureState.captureOpen.get())
                return
            }
            await("The re-opened desktop listener did not accept the pinned host") {
                runCatching { client.syncOnce() }.isSuccess
            }
            client.syncOnce()
            assertEquals(original, ledger.rows().associate { it.source to it.storageReceipt })
            milestone("desktop_sync_stage", "reconnected")

            await("The paused control did not reach Android") {
                client.refreshControls()
                !PhoneControls.captureAllowed(scope)
            }
            assertFalse(CaptureState.captureOpen.get())
            milestone("desktop_sync_stage", "paused")
            await("The former pairing remained usable") {
                runCatching { client.refreshControls() }.isFailure
            }
            assertEquals(original, ledger.rows().associate { it.source to it.storageReceipt })
            assertFalse(CaptureState.captureOpen.get())
            instrumentation.addResults(Bundle().apply {
                putString("root_sync_metrics", "stored=20 stable_receipts=20 public_recordings=8 " +
                    "listener_restart=true pause_applied=true old_pairing_rejected=true automatic_capture=false")
            })
        } finally {
            pairCode.delete()
            for (name in listOf("paired-host", "remote-controls", "sync-receipts")) {
                scope.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit()
            }
            check(folder.parentFile == base.cacheDir && folder.name.startsWith("desktop-host-sync-"))
            folder.deleteRecursively()
        }
    }

    private fun verifyPhoneWork(base: Context, scope: Context, client: NativeSyncClient, ledger: ReceiptLedger) {
        await("Expected durable processing receipts from the desktop") {
            client.syncOnce()
            ledger.rows().count { it.processedSeq != null } == 20
        }
        milestone("phone_work_sources", Json.encodeToString(ledger.rows().map { it.source }))
        milestone("desktop_sync_stage", "work_sources_ready")
        val expected = File(base.filesDir, "desktop-phone-work-test.json")
        var fixture: JsonObject? = null
        await("The desktop did not confirm a task from the uploaded public audio") {
            fixture = runCatching { Json.parseToJsonElement(expected.readText()).jsonObject }.getOrNull()
            fixture != null
        }
        val source = Json.decodeFromJsonElement<SourceRef>(fixture!!.getValue("source"))
        val task = fixture!!.getValue("task").jsonObject
        val title = task.getValue("title").jsonPrimitive.content
        val revision = task.getValue("revision").jsonObject
        val number = revision.getValue("number").jsonPrimitive.long
        val id = revision.getValue("entity_id").jsonPrimitive.content
        val store = PhoneWorkStore(scope)
        fun readTask() = store.load()?.snapshot?.tasks?.singleOrNull()
        val unrelated = ledger.rows().first { it.source != source && it.processedSeq != null }.source
        await("Unrelated processed audio must not reveal this task") {
            runCatching { client.refreshWork(listOf(unrelated)) }.isSuccess &&
                store.load()?.let { it.requested == listOf(unrelated) && it.snapshot.tasks.isEmpty() } == true
        }
        await("The confirmed task did not reach the phone") {
            runCatching { client.refreshWork(listOf(source)) }.isSuccess && readTask()?.revision?.entity_id == id
        }
        val received = requireNotNull(readTask())
        assertEquals(title, received.title)
        assertEquals(number, received.revision.number)
        assertEquals(revision.getValue("revision_id").jsonPrimitive.content, received.revision.revision_id)
        assertEquals(listOf(source), received.sources)
        val encrypted = File(scope.noBackupFilesDir, "phone-work.mww")
        assertTrue(encrypted.isFile)
        assertFalse(encrypted.readText().contains(title))

        val day = Instant.parse(requireNotNull(ledger.current(source)?.manifest).time.captured_at.utc)
            .atZone(ZoneId.systemDefault()).toLocalDate()
        fun openWorkspace() = openReplayActivity(instrumentation).also { owner ->
            instrumentation.runOnMainSync {
                owner.setContent {
                    MaterialTheme {
                        val status by CaptureState.state.collectAsState()
                        var tab by remember { mutableIntStateOf(0) }
                        var date by remember { mutableStateOf(day) }
                        val draft = remember { mutableStateOf<String?>(null) }
                        PhoneWorkspace(scope, status, tab, { tab = it }, date, { date = it }, draft,
                            {}, { error("Public-audio replay must never start a microphone") }, {}, {})
                    }
                }
            }
            SyncCoordinator.refresh(scope)
        }
        var activity = openWorkspace()
        val ui = UiDevice.getInstance(instrumentation)
        fun find(selector: BySelector) = checkNotNull(ui.wait(Until.findObject(selector), 8000)) {
            "Missing Android UI element $selector"
        }
        fun tap(text: String) {
            find(By.text(text))
            await("Workspace action unavailable for $text") {
                activateReplayNode(instrumentation, text)
            }
            ui.waitForIdle()
        }
        try {
            find(By.text(title))
            assertFalse(CaptureState.captureOpen.get())
            milestone("desktop_sync_stage", "work_visible")

            await("The desktop listener did not go offline") { runCatching { client.refreshControls() }.isFailure }
            assertEquals(received, PhoneWorkStore(scope).load()?.snapshot?.tasks?.single())
            tap("刷新电脑待办")
            find(By.text("暂时无法连接电脑核对待办"))
            find(By.text(title))
            val earlier = if (day.dayOfMonth > 1) day.withDayOfMonth(1) else day.minusMonths(1)
            tap("$day ▾")
            if (earlier.month != day.month) tap("上月")
            find(By.desc("日期 $earlier"))
            check(activateReplayNode(instrumentation, "日期 $earlier", description = true))
            find(By.text("$earlier ▾"))
            assertTrue(ui.wait(Until.gone(By.text(title)), 6000))
            tap("$earlier ▾")
            tap("今天")
            find(By.text(title))
            tap("对话")
            val draftText = "Review the public work replay later"
            find(By.clazz("android.widget.EditText")).text = draftText
            instrumentation.runOnMainSync {
                val window = activity.window.decorView
                activity.getSystemService(InputMethodManager::class.java)
                    .hideSoftInputFromWindow(window.windowToken, 0)
                activity.currentFocus?.clearFocus()
            }
            ui.waitForIdle()
            tap("保存未发送草稿")
            find(By.textContains("尚未发送"))
            await("The offline draft was not durably saved") { QuestionDraftStore(scope).load()?.text == draftText }
            val offlineDraft = requireNotNull(QuestionDraftStore(scope).load())
            val previousView = requireNotNull(store.load()).snapshot
            milestone("desktop_sync_stage", "work_offline")

            val checkRetention = InstrumentationRegistry.getArguments().getString("checkRetention") == "true"
            if (checkRetention) {
                await("Expected to reconnect for the new retention policy") {
                    runCatching { client.refreshControls() }.isSuccess
                }
                val control = PhoneControls.current(scope).version
                assertEquals(previousView.control.epochs, control.epochs)
                assertTrue("Retention did not advance the control version", control.version > previousView.control.version)
                assertFalse(encrypted.exists())
                assertNull(store.load())
                assertEquals(20, AudioCache(scope).committedCount())
                assertEquals(20, ReceiptLedger(scope).rows().size)
                client.refreshWork(listOf(source))
                val current = requireNotNull(store.load()).snapshot
                assertEquals(received, current.tasks.single())
                assertTrue(Instant.parse(requireNotNull(current.readable_until).utc)
                    .isBefore(Instant.parse(requireNotNull(previousView.readable_until).utc)))
                milestone("phone_retention_metrics", "kind=work controls=${previousView.control.version}->${current.control.version} " +
                    "epochs_unchanged=true cache_removed=true refreshed_with_shorter_deadline=true raw_audio=20")
                milestone("desktop_sync_stage", "work_policy_refreshed")
            }
            await("The next task revision did not replace the offline view") {
                runCatching { client.refreshWork(listOf(source)) }.isSuccess &&
                    readTask()?.let { it.revision.number == number + 1 && it.state == PhoneTaskState.IN_PROGRESS } == true
            }
            assertEquals(draftText, QuestionDraftStore(scope).load()?.text)
            find(By.textContains("电脑暂不支持手机提问"))
            assertEquals(draftText, find(By.clazz("android.widget.EditText")).text)
            tap("保存未发送草稿")
            await("Saving while the desktop is online must still produce only a local draft") {
                QuestionDraftStore(scope).load()?.let {
                    it.revision == offlineDraft.revision + 1 && it.text == draftText
                } == true
            }
            val closed = activity
            instrumentation.runOnMainSync { closed.finish() }
            await("The first workspace did not close") { closed.isDestroyed }
            CaptureState.update { it.copy(cacheReady=false) }
            activity = openWorkspace()
            find(By.text("进行中"))
            assertFalse(CaptureState.captureOpen.get())
            milestone("desktop_sync_stage", "work_updated")

            await("Deletion did not remove the authorized task view") {
                runCatching { client.refreshWork(listOf(source)) }.isSuccess &&
                    !PhoneControls.allowsSource(scope, source) && store.load() == null
            }
            assertFalse(encrypted.exists())
            assertTrue(ui.wait(Until.gone(By.text(title)), 6000))
            assertFalse(CaptureState.captureOpen.get())
            instrumentation.addResults(Bundle().apply {
                putString("phone_work_metrics", "verified_task_revisions=2 offline=true calendar=true " +
                    "draft_preserved=true online_save_stayed_local=true encrypted_cache=true deleted=true automatic_capture=false")
            })
            milestone("desktop_sync_stage", "work_deleted")
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
            expected.delete()
        }
    }
}
