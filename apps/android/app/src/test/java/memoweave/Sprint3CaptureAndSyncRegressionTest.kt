package memoweave

import android.os.Build
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import memoweave.capture.AudioPipeline
import memoweave.capture.CapturePhase
import memoweave.capture.CaptureQuickActions
import memoweave.capture.CaptureService
import memoweave.capture.CaptureStatus
import memoweave.capture.StartGrant
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCategory
import memoweave.sync.FileMobileKbStore
import memoweave.sync.QueuedKbMutation
import memoweave.sync.SyncCoordinator
import memoweave.sync.isRetryableKbMutationError
import memoweave.sync.resolveClientMutationRequestId
import memoweave.sync.rewriteTempIdInPayloadJson
import memoweave.ui.computeLiveBookmarkOffsetMs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.util.UUID
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

class Sprint3CaptureAndSyncRegressionTest {

    // -------------------------------------------------------------------------
    // P1-14: AudioPipeline bounded queue backpressure & awaitDrain
    // -------------------------------------------------------------------------

    @Test
    fun audioPipelineHandlesBackpressureWithoutThrowingAndDrainsCleanly() {
        assertTrue(
            "Encoder queue capacity must be expanded beyond 2 (at least 16)",
            AudioPipeline.ENCODER_QUEUE_CAPACITY >= 16,
        )
        // Ensure clean baseline before test
        assertTrue(AudioPipeline.awaitDrain(1_000L))
        val dropsBefore = AudioPipeline.backpressureDrops.get()

        val testExecutor = ThreadPoolExecutor(
            1,
            1,
            5,
            TimeUnit.SECONDS,
            ArrayBlockingQueue(1),
            ThreadPoolExecutor.AbortPolicy(),
        )
        val startedFirst = CountDownLatch(1)
        val releaseFirst = CountDownLatch(1)
        val executed = AtomicInteger(0)
        val rejected = AtomicInteger(0)
        try {
            // 1. Occupy the single worker thread
            assertTrue(
                AudioPipeline.submitTracked(testExecutor, onRejected = { rejected.incrementAndGet() }) {
                    startedFirst.countDown()
                    releaseFirst.await(2, TimeUnit.SECONDS)
                    executed.incrementAndGet()
                },
            )
            assertTrue(startedFirst.await(1, TimeUnit.SECONDS))

            // 2. Fill the 1-slot queue
            assertTrue(
                AudioPipeline.submitTracked(testExecutor, onRejected = { rejected.incrementAndGet() }) {
                    executed.incrementAndGet()
                },
            )

            // 3. Third submit hits AbortPolicy -> must NOT throw, must decrement outstanding & record backpressure!
            val accepted3 = AudioPipeline.submitTracked(testExecutor, onRejected = { rejected.incrementAndGet() }) {
                executed.incrementAndGet()
            }
            assertFalse("Saturated queue must return false without throwing", accepted3)
            assertEquals(1, rejected.get())
            assertEquals(dropsBefore + 1L, AudioPipeline.backpressureDrops.get())
            assertEquals(2, AudioPipeline.outstanding.get())

            // While blocked, short awaitDrain returns false (bounded wait, no deadlock!)
            assertFalse(AudioPipeline.awaitDrain(50L))

            // Release worker -> awaitDrain returns true cleanly as soon as outstanding hits 0
            releaseFirst.countDown()
            assertTrue(AudioPipeline.awaitDrain(2_000L))
            assertEquals(0, AudioPipeline.outstanding.get())
            assertEquals(2, executed.get())
        } finally {
            releaseFirst.countDown()
            testExecutor.shutdownNow()
        }
    }

    // -------------------------------------------------------------------------
    // Blocker #6 [P2]: AudioPipeline.onFailure must never self-block memoweave-opus on awaitDrain(2500)
    // -------------------------------------------------------------------------

    @Test
    fun audioPipelineOnFailureInvokingAwaitDrainCompletesImmediatelyWithoutSelfBlocking() {
        assertTrue("Clean baseline before test", AudioPipeline.awaitDrain(1_000L))
        assertEquals(0, AudioPipeline.outstanding.get())

        // 1. Single failing task on real memoweave-opus executor: outstanding decremented BEFORE onFailure,
        //    awaitDrain(2500) returns true in < 200ms, and finally does NOT double-decrement.
        val singleDone = CountDownLatch(1)
        val singleElapsedMs = AtomicLong(-1L)
        val singleDrained = AtomicBoolean(false)
        val singleOutstandingInsideOnFailure = AtomicInteger(-1)
        val singleThreadName = AtomicReference<String?>(null)

        assertTrue(
            AudioPipeline.submitTracked(
                onFailure = {
                    singleThreadName.set(Thread.currentThread().name)
                    singleOutstandingInsideOnFailure.set(AudioPipeline.outstanding.get())
                    val t0 = System.nanoTime()
                    singleDrained.set(AudioPipeline.awaitDrain(2_500L))
                    singleElapsedMs.set(TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - t0))
                    singleDone.countDown()
                },
            ) {
                throw IllegalStateException("simulated CacheFull")
            },
        )
        assertTrue("onFailure must complete promptly", singleDone.await(1, TimeUnit.SECONDS))
        assertEquals(AudioPipeline.ENCODER_THREAD_NAME, singleThreadName.get())
        assertEquals("outstanding must be decremented before onFailure runs", 0, singleOutstandingInsideOnFailure.get())
        assertTrue("awaitDrain must return true when no other tasks are queued", singleDrained.get())
        assertTrue(
            "awaitDrain inside onFailure must complete immediately (<200ms), was ${singleElapsedMs.get()}ms",
            singleElapsedMs.get() in 0L..199L,
        )
        assertTrue(AudioPipeline.awaitDrain(1_000L))
        assertEquals("finally must never double-decrement outstanding", 0, AudioPipeline.outstanding.get())

        // 2. Failing task with a 2nd task queued behind it on the single memoweave-opus thread:
        //    awaitDrain(2500) called inline inside onFailure MUST still short-circuit in < 200ms (never 2.5s!)
        //    so task #2 can proceed and drain cleanly.
        val task1Started = CountDownLatch(1)
        val allowTask1ToFail = CountDownLatch(1)
        val task1FailureDone = CountDownLatch(1)
        val task2Ran = CountDownLatch(1)
        val queuedElapsedMs = AtomicLong(-1L)
        val queuedDrained = AtomicBoolean(true)
        val queuedOutstandingInsideOnFailure = AtomicInteger(-1)

        assertTrue(
            AudioPipeline.submitTracked(
                onFailure = {
                    queuedOutstandingInsideOnFailure.set(AudioPipeline.outstanding.get())
                    val t0 = System.nanoTime()
                    queuedDrained.set(AudioPipeline.awaitDrain(2_500L))
                    queuedElapsedMs.set(TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - t0))
                    task1FailureDone.countDown()
                },
            ) {
                task1Started.countDown()
                assertTrue(allowTask1ToFail.await(2, TimeUnit.SECONDS))
                throw IllegalStateException("simulated encode failure with queued sibling")
            },
        )
        assertTrue(task1Started.await(1, TimeUnit.SECONDS))
        // Queue task #2 while task #1 occupies memoweave-opus
        assertTrue(
            AudioPipeline.submitTracked {
                task2Ran.countDown()
            },
        )
        allowTask1ToFail.countDown()

        assertTrue("Task #1 onFailure must finish without stalling", task1FailureDone.await(1, TimeUnit.SECONDS))
        assertEquals("Task #1 already decremented; only task #2 remains outstanding", 1, queuedOutstandingInsideOnFailure.get())
        assertFalse("Short-circuit on encoder thread returns false when sibling task is still queued", queuedDrained.get())
        assertTrue(
            "awaitDrain on memoweave-opus with queued sibling must short-circuit (<200ms), was ${queuedElapsedMs.get()}ms",
            queuedElapsedMs.get() in 0L..199L,
        )
        assertTrue("Queued task #2 must execute right after task #1's onFailure returns", task2Ran.await(1, TimeUnit.SECONDS))
        assertTrue(AudioPipeline.awaitDrain(1_000L))
        assertEquals(0, AudioPipeline.outstanding.get())

        // 3. CaptureService async failure-stop dispatches off memoweave-opus onto dedicated stop thread
        val stopDispatchedDone = CountDownLatch(1)
        val stopThreadName = AtomicReference<String?>(null)
        val stopAwaitElapsedMs = AtomicLong(-1L)
        val stopDrained = AtomicBoolean(false)
        assertTrue(
            AudioPipeline.submitTracked(
                onFailure = {
                    CaptureService.dispatchAsyncFailureStop {
                        stopThreadName.set(Thread.currentThread().name)
                        val t0 = System.nanoTime()
                        stopDrained.set(AudioPipeline.awaitDrain(2_500L))
                        stopAwaitElapsedMs.set(TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - t0))
                        stopDispatchedDone.countDown()
                    }
                },
            ) {
                throw IllegalStateException("simulated failure triggering CaptureService async stop")
            },
        )
        assertTrue("Async failure stop must complete promptly", stopDispatchedDone.await(1, TimeUnit.SECONDS))
        assertEquals(CaptureService.FAILURE_STOP_THREAD_NAME, stopThreadName.get())
        assertTrue("Off-thread stop awaitDrain must see drained pipeline", stopDrained.get())
        assertTrue(
            "Off-thread stop awaitDrain must complete in <200ms, was ${stopAwaitElapsedMs.get()}ms",
            stopAwaitElapsedMs.get() in 0L..199L,
        )
        assertEquals(0, AudioPipeline.outstanding.get())
    }

    // -------------------------------------------------------------------------
    // P1-15: StartGrant multi-token concurrency & Android 14+ Widget/Tile routing
    // -------------------------------------------------------------------------

    @Test
    fun startGrantSupportsConcurrentAndRapidTokensWithoutInvalidatingEarlierToken() {
        StartGrant.resetForTest()
        try {
            val t0 = 100_000L
            // Rapid double-tap or proactive + manual overlap issues two tokens back-to-back
            val firstToken = StartGrant.issue(nowMs = t0)
            val secondToken = StartGrant.issue(nowMs = t0 + 50L)
            assertNotEquals(firstToken, secondToken)
            assertNotEquals(-1L, firstToken)
            assertNotEquals(-1L, secondToken)
            assertEquals(2, StartGrant.activeTokenCount(nowMs = t0 + 50L))

            // Invalid token must NOT invalidate valid tokens
            assertFalse(StartGrant.consume(-1L, nowMs = t0 + 60L))
            assertFalse(StartGrant.consume(firstToken xor 0x1234L, nowMs = t0 + 60L))
            assertEquals(2, StartGrant.activeTokenCount(nowMs = t0 + 60L))

            // Both first AND second token consume cleanly once each
            assertTrue("First token must still be valid after second token was issued", StartGrant.consume(firstToken, nowMs = t0 + 100L))
            assertFalse("First token must be single-use", StartGrant.consume(firstToken, nowMs = t0 + 110L))
            assertTrue("Second token must still be valid", StartGrant.consume(secondToken, nowMs = t0 + 120L))
            assertFalse("Second token must be single-use", StartGrant.consume(secondToken, nowMs = t0 + 130L))

            // TTL expiration rejects stale grants
            val expiring = StartGrant.issue(nowMs = t0)
            assertFalse(StartGrant.consume(expiring, nowMs = t0 + StartGrant.DEFAULT_TTL_MS + 1L))

            // Bounded FIFO cap at MAX_TOKENS (16): issuing 20 evicts oldest 4, retains newest 16
            val batch = (1..20).map { i -> StartGrant.issue(nowMs = t0 + i) }
            assertEquals(StartGrant.MAX_TOKENS, StartGrant.activeTokenCount(nowMs = t0 + 20))
            for (i in 0 until 4) {
                assertFalse("Oldest token #$i must be evicted when cap exceeded", StartGrant.consume(batch[i], nowMs = t0 + 25))
            }
            for (i in 4 until 20) {
                assertTrue("Retained token #$i must consume cleanly", StartGrant.consume(batch[i], nowMs = t0 + 25))
            }

            // Concurrent multithreaded issue + consume produces zero lost tokens
            val pool = Executors.newFixedThreadPool(4)
            try {
                val successCount = AtomicInteger(0)
                val done = CountDownLatch(12)
                repeat(12) { idx ->
                    pool.execute {
                        try {
                            val tok = StartGrant.issue(nowMs = t0 + 1_000L + idx)
                            if (StartGrant.consume(tok, nowMs = t0 + 1_050L + idx)) {
                                successCount.incrementAndGet()
                            }
                        } finally {
                            done.countDown()
                        }
                    }
                }
                assertTrue(done.await(3, TimeUnit.SECONDS))
                assertEquals(12, successCount.get())
            } finally {
                pool.shutdownNow()
            }
        } finally {
            StartGrant.resetForTest()
        }
    }

    @Test
    fun quickStartRoutesViaMainActivityOnAndroid14PlusWhenNotForegrounded() {
        assertTrue(
            CaptureQuickActions.shouldRouteQuickStartViaActivity(
                sdkInt = Build.VERSION_CODES.UPSIDE_DOWN_CAKE,
                alreadyCapturing = false,
                appInForeground = false,
            ),
        )
        assertTrue(
            CaptureQuickActions.shouldRouteQuickStartViaActivity(
                sdkInt = 35,
                alreadyCapturing = false,
                appInForeground = false,
            ),
        )
        assertFalse(
            CaptureQuickActions.shouldRouteQuickStartViaActivity(
                sdkInt = Build.VERSION_CODES.TIRAMISU,
                alreadyCapturing = false,
                appInForeground = false,
            ),
        )
        assertFalse(
            CaptureQuickActions.shouldRouteQuickStartViaActivity(
                sdkInt = Build.VERSION_CODES.UPSIDE_DOWN_CAKE,
                alreadyCapturing = true,
                appInForeground = false,
            ),
        )
        assertFalse(
            CaptureQuickActions.shouldRouteQuickStartViaActivity(
                sdkInt = Build.VERSION_CODES.UPSIDE_DOWN_CAKE,
                alreadyCapturing = false,
                appInForeground = true,
            ),
        )
    }

    // -------------------------------------------------------------------------
    // P1-16: Offline KB outbox retry retention, tempId chain remap, & dedup guard
    // -------------------------------------------------------------------------

    @Test
    fun reconcileMutationAckRetainsRetryableErrorsUpToCapAndDropsValidationErrors() {
        val dir = Files.createTempDirectory("mw-p116-retry-test").toFile()
        try {
            val file = File(dir, "kb.json")
            val store = FileMobileKbStore(file)

            assertTrue(isRetryableKbMutationError("memory_disabled"))
            assertTrue(isRetryableKbMutationError("kb_storage_error: sqlite busy"))
            assertTrue(isRetryableKbMutationError("temporary timeout"))
            assertTrue(isRetryableKbMutationError(""))
            assertTrue(isRetryableKbMutationError(null))
            assertFalse(isRetryableKbMutationError("invalid_request"))
            assertFalse(isRetryableKbMutationError("entry_not_found"))
            assertFalse(isRetryableKbMutationError("node_not_found"))
            assertFalse(isRetryableKbMutationError("permission_denied"))
            assertFalse(isRetryableKbMutationError("时间线记录参数无效。"))

            // 1. Retryable error keeps mutation in outbox for attempts 1..4, drops on attempt 5 with error notice
            val (entry, createMut) = store.createTimelineEntry(
                title = "离线会议记录",
                body = "网络恢复前不得丢失",
                entryType = "note",
                occurredDate = "2026-12-24",
                occurredTime = "10:00",
            )
            for (attempt in 1..4) {
                store.reconcileMutationAck(
                    mutationId = createMut.id,
                    ackOk = false,
                    errorSummary = "memory_disabled",
                    maxRetries = 5,
                )
                assertTrue("Attempt $attempt must retain pending mutation", store.hasPendingMutation(createMut.id))
                assertEquals(attempt, store.mutationRetryCount(createMut.id))
                assertTrue(
                    "Optimistic timeline entry must survive retryable failure",
                    store.state.value.timelineEntries.any { it.id == entry.id },
                )
            }

            // Retry count persists across cold restart
            val reloaded = FileMobileKbStore(file)
            assertTrue(reloaded.hasPendingMutation(createMut.id))
            assertEquals(4, reloaded.mutationRetryCount(createMut.id))

            // 5th consecutive failure exhausts retry cap, drops mutation, and surfaces error notice
            reloaded.reconcileMutationAck(
                mutationId = createMut.id,
                ackOk = false,
                errorSummary = "memory_disabled",
                maxRetries = 5,
            )
            assertFalse(reloaded.hasPendingMutation(createMut.id))
            assertEquals(0, reloaded.mutationRetryCount(createMut.id))
            assertEquals("memory_disabled", reloaded.lastMutationError.value)
            assertFalse(reloaded.state.value.timelineEntries.any { it.id == entry.id })

            // 2. Non-retryable validation error is dropped immediately on first failure
            val (_, badMut) = reloaded.createNode(
                kind = "topic",
                title = "非法节点",
                summary = "",
                tags = emptyList(),
                aliases = emptyList(),
                role = null,
            )
            reloaded.reconcileMutationAck(
                mutationId = badMut.id,
                ackOk = false,
                errorSummary = "invalid_request: missing required field",
                maxRetries = 5,
            )
            assertFalse("Non-retryable validation error must be dropped immediately", reloaded.hasPendingMutation(badMut.id))
            assertNotNull(reloaded.lastMutationError.value)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun reconcileMutationAckRemapsTempIdAcrossQueuedEditToggleArchiveAndGraphMutations() {
        val dir = Files.createTempDirectory("mw-p116-remap-test").toFile()
        try {
            val store = FileMobileKbStore(File(dir, "kb.json"))

            // 1. Offline timeline chain: Create -> Edit -> Toggle Todo -> Archive
            val (tempEntry, createMut) = store.createTimelineEntry(
                title = "离线待办初始标题",
                body = "初始正文",
                entryType = "todo",
                occurredDate = "2026-12-24",
                occurredTime = "14:00",
            )
            val editMut = store.updateTimelineEntry(
                entryId = tempEntry.id,
                title = "离线待办已修改标题",
                body = "补充细节",
                entryType = "todo",
                occurredDate = "2026-12-24",
                tags = listOf("Q4"),
            )
            val toggleMut = store.toggleTodo(tempEntry.id, done = true)
            val archiveMut = store.setArchived("timeline", tempEntry.id, archived = true)

            val serverEntryId = "77777777-7777-4777-8777-777777777777"
            store.reconcileMutationAck(
                mutationId = createMut.id,
                ackOk = true,
                createdItemId = serverEntryId,
            )

            assertFalse(store.hasPendingMutation(createMut.id))
            assertEquals(3, store.state.value.pendingMutations.size)

            val remappedEdit = store.pendingMutationById(editMut.id)!!
            assertEquals(serverEntryId, remappedEdit.localItemId)
            val editObj = Json.parseToJsonElement(remappedEdit.payloadJson).jsonObject
            assertEquals(serverEntryId, editObj["entry_id"]?.jsonPrimitive?.content)
            assertEquals("离线待办已修改标题", editObj["title"]?.jsonPrimitive?.content)

            val remappedToggle = store.pendingMutationById(toggleMut.id)!!
            assertEquals(serverEntryId, remappedToggle.localItemId)
            val toggleObj = Json.parseToJsonElement(remappedToggle.payloadJson).jsonObject
            assertEquals(serverEntryId, toggleObj["entry_id"]?.jsonPrimitive?.content)
            assertEquals("done", toggleObj["todo_status"]?.jsonPrimitive?.content)

            val remappedArchive = store.pendingMutationById(archiveMut.id)!!
            assertEquals(serverEntryId, remappedArchive.localItemId)
            val archiveTarget = Json.parseToJsonElement(remappedArchive.payloadJson)
                .jsonObject["targets"]!!.jsonArray.single().jsonObject
            assertEquals(serverEntryId, archiveTarget["target_id"]?.jsonPrimitive?.content)

            // 2. Offline node chain: Create -> Edit -> Archive
            val (tempNode, createNodeMut) = store.createNode(
                kind = "project",
                title = "离线项目节点",
                summary = "初始描述",
                tags = emptyList(),
                aliases = emptyList(),
                role = null,
            )
            val updateNodeMut = store.updateNode(
                nodeId = tempNode.id,
                kind = "project",
                title = "离线项目节点 v2",
                summary = "更新描述",
                tags = listOf("核心"),
                aliases = listOf("OfflineProj"),
                role = null,
            )
            val serverNodeId = "kb:proj-server-999"
            store.reconcileMutationAck(
                mutationId = createNodeMut.id,
                ackOk = true,
                createdItemId = serverNodeId,
            )
            val remappedNodeEdit = store.pendingMutationById(updateNodeMut.id)!!
            assertEquals(serverNodeId, remappedNodeEdit.localItemId)
            val nodeEditObj = Json.parseToJsonElement(remappedNodeEdit.payloadJson).jsonObject
            assertEquals(serverNodeId, nodeEditObj["node_id"]?.jsonPrimitive?.content)

            // 3. Direct JSON rewriter covers source_id, target_id, item_ids, project_id while leaving body text untouched
            val complexPayload = """{"source_id":"tmp-1","target_id":"tmp-1","project_id":"tmp-1","item_ids":["tmp-1","keep-2"],"body":"tmp-1"}"""
            val rewritten = rewriteTempIdInPayloadJson(complexPayload, "tmp-1", "real-99")
            val complexObj = Json.parseToJsonElement(rewritten).jsonObject
            assertEquals("real-99", complexObj["source_id"]?.jsonPrimitive?.content)
            assertEquals("real-99", complexObj["target_id"]?.jsonPrimitive?.content)
            assertEquals("real-99", complexObj["project_id"]?.jsonPrimitive?.content)
            assertEquals(
                listOf("real-99", "keep-2"),
                complexObj["item_ids"]!!.jsonArray.map { it.jsonPrimitive.content },
            )
            assertEquals("Non-ID body text must not be corrupted", "tmp-1", complexObj["body"]?.jsonPrimitive?.content)

            // 4. Deterministic wire request_id across retries
            val mutUuid = UUID.randomUUID().toString()
            assertEquals(mutUuid, resolveClientMutationRequestId(mutUuid))
            assertEquals(mutUuid, resolveClientMutationRequestId(mutUuid))
            val nonUuidKey = resolveClientMutationRequestId("custom-mutation-key")
            assertEquals(nonUuidKey, resolveClientMutationRequestId("custom-mutation-key"))
            assertEquals(UUID.fromString(nonUuidKey).toString(), nonUuidKey)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun syncCoordinatorSkipsDuplicateDispatchWhenMutationAlreadyFlushedAndUsesRemappedPayload() {
        val dir = Files.createTempDirectory("mw-p116-dedup-dispatch-test").toFile()
        try {
            val store = FileMobileKbStore(File(dir, "kb.json"))
            val (tempEntry, createMut) = store.createTimelineEntry(
                title = "避免重复创建",
                body = "测试并发锁后复查",
                entryType = "note",
                occurredDate = "2026-12-24",
            )
            val editMut = store.updateTimelineEntry(
                entryId = tempEntry.id,
                title = "编辑后标题",
                body = "新正文",
                entryType = "note",
                occurredDate = "2026-12-24",
                tags = emptyList(),
            )

            // Simulate UnifiedSyncOrchestrator flushing createMut BEFORE mutateKbDetailed acquires connection lock
            val serverId = "88888888-8888-4888-8888-888888888888"
            store.reconcileMutationAck(createMut.id, ackOk = true, createdItemId = serverId)

            // 1. Late mutateKbDetailed for already-flushed createMut MUST skip cleanly (0 network calls!)
            var createCalled = false
            val skipped = SyncCoordinator.dispatchKbMutationLockedIfStillPending(
                kbStore = store,
                mutationId = createMut.id,
                fallbackOp = createMut.op,
                fallbackPayloadJson = createMut.payloadJson,
            ) { _, _, _ ->
                createCalled = true
                "should-not-run"
            }
            assertNull(skipped)
            assertFalse("Already-flushed mutation must NOT be dispatched twice", createCalled)

            // 2. Late mutateKbDetailed for editMut MUST read the remapped serverId payload, NOT stale tempEntry.id!
            var sentPayload: String? = null
            val dispatched = SyncCoordinator.dispatchKbMutationLockedIfStillPending(
                kbStore = store,
                mutationId = editMut.id,
                fallbackOp = editMut.op,
                fallbackPayloadJson = editMut.payloadJson, // stale pre-remap JSON containing tempEntry.id!
            ) { _, effectivePayload, _ ->
                sentPayload = effectivePayload
                "sent-ok"
            }
            assertEquals("sent-ok", dispatched)
            val sentObj = Json.parseToJsonElement(sentPayload!!).jsonObject
            assertEquals(serverId, sentObj["entry_id"]?.jsonPrimitive?.content)
        } finally {
            dir.deleteRecursively()
        }
    }

    // -------------------------------------------------------------------------
    // P2-07 (Android): Pause/Resume Voice Bookmark Offset Drift Fix
    // -------------------------------------------------------------------------

    @Test
    fun pauseResumeVoiceBookmarkAnchorsToPostResumeSegmentInsteadOfCumulativePrePauseDuration() {
        val dir = Files.createTempDirectory("mw-p207-bookmark-offset-test").toFile()
        try {
            val kbStore = FileMobileKbStore(File(dir, "kb.json"))

            // 1. Pre-pause segment #1 recorded 60s (960,000 samples @ 16kHz), then Paused.
            // 2. Resumed segment #2 at wall clock T1 (elapsed = 200_000L, utc = 1_766_550_000_000L).
            val resumeElapsedMs = 200_000L
            val resumeUtcMs = 1_766_550_000_000L
            CaptureService.beginCurrentSegment(
                startedElapsedMs = resumeElapsedMs,
                startedUtcMs = resumeUtcMs,
                trackSampleFrames = true,
            )

            // 10s into post-resume segment #2 -> segment frames = 160_000, cumulative UI sampleFrames = 960_000 + 160_000 = 1_120_000
            CaptureService.updateCurrentSegmentSampleFrames(160_000L)
            val resumedStatus = CaptureStatus(
                phase = CapturePhase.Recording,
                sampleFrames = 1_120_000L, // cumulative 70s shown on UI clock
                speechFrames = 0L,
                startedElapsedMs = resumeElapsedMs,
            )

            val offsetMs = computeLiveBookmarkOffsetMs(resumedStatus, nowElapsedMs = resumeElapsedMs + 10_000L)
            assertEquals("Bookmark offset must be 10s (active post-resume segment), NEVER 70s!", 10_000L, offsetMs)

            val bookmarkCreatedMs = resumeUtcMs + offsetMs
            val bm = VoiceBookmark(
                id = "bm-post-resume-1",
                createdMs = bookmarkCreatedMs,
                offsetMs = offsetMs,
                category = VoiceBookmarkCategory.HIGHLIGHT.key,
                label = "重点 · 00:10",
            )
            val mut: QueuedKbMutation = kbStore.enqueueVoiceBookmark(bm)
            val wireObj = Json.parseToJsonElement(mut.payloadJson).jsonObject
            assertEquals(10_000L, wireObj["offset_ms"]?.jsonPrimitive?.long)
            assertEquals(
                "recording_started_ms must match post-resume segment start T1 exactly!",
                resumeUtcMs,
                wireObj["recording_started_ms"]?.jsonPrimitive?.long,
            )

            // Fallback path when CaptureService segment tracker is cleared still uses post-resume startedElapsedMs
            CaptureService.clearCurrentSegment()
            val fallbackOffsetMs = computeLiveBookmarkOffsetMs(resumedStatus, nowElapsedMs = resumeElapsedMs + 12_500L)
            assertEquals(12_500L, fallbackOffsetMs)

            // Proactive AutoRecording still uses speechFrames, and Standby returns 0L (never hours of idle)
            val autoStatus = CaptureStatus(
                phase = CapturePhase.AutoRecording,
                sampleFrames = 960_000L,
                speechFrames = 64_000L, // 4s
                startedElapsedMs = 1_000L,
            )
            assertEquals(4_000L, computeLiveBookmarkOffsetMs(autoStatus, nowElapsedMs = 7_200_000L))

            val standbyStatus = CaptureStatus(
                phase = CapturePhase.Standby,
                sampleFrames = 960_000L,
                speechFrames = 0L,
                startedElapsedMs = 1_000L,
            )
            assertEquals(0L, computeLiveBookmarkOffsetMs(standbyStatus, nowElapsedMs = 7_200_000L))
        } finally {
            CaptureService.clearCurrentSegment()
            dir.deleteRecursively()
        }
    }
}
