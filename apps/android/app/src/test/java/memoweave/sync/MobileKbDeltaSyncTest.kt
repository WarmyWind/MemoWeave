package memoweave.sync

import memoweave.contracts.TimeMark
import memoweave.syncwire.DecodedKbDeltaMessage
import memoweave.syncwire.KB_DELTA_MODE_DELTA
import memoweave.syncwire.KB_DELTA_MODE_FULL
import memoweave.syncwire.KB_DELTA_MODE_NOT_MODIFIED
import memoweave.syncwire.MOBILE_KB_DELTA_FEATURE
import memoweave.syncwire.MOBILE_KB_FEATURE
import memoweave.syncwire.MobileKbDeltaQueryWire
import memoweave.syncwire.MobileKbDeltaSnapshotWire
import memoweave.syncwire.MobileKbEdge
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileKbSnapshotData
import memoweave.syncwire.MobileTimelineItem
import memoweave.syncwire.SyncWireCodec
import memoweave.syncwire.TimelineDay
import memoweave.syncwire.buildKbDeltaScopeKey
import memoweave.syncwire.computeCanonicalKbSnapshotEtag
import memoweave.syncwire.supportsKbDeltaFeature
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.EOFException
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.util.UUID

class MobileKbDeltaSyncTest {
    private val codec: SyncWireCodec by lazy {
        val schema = File(System.getProperty("memoweave.workspaceRoot"), "specs/sync/messages.schema.json").readText()
        SyncWireCodec(schema)
    }

    private val baseFeatures = listOf(
        "source-manifest-v1",
        "control-before-content-v1",
        "durable-receipts-v1",
        "audio-core-v1",
        "receipt-state-v1",
        "primary-clock-v1",
    )

    private fun goldenSnapshot(): MobileKbSnapshotData = MobileKbSnapshotData(
        profile_id = "profile-golden-v1",
        active_dates = listOf("2026-12-16", "2026-12-15"),
        nodes = listOf(
            MobileKbNode(
                aliases = listOf("知微"),
                archived = false,
                id = "kb:node-b",
                kind = "person",
                label = "林知微",
                project_id = "kb:node-a",
                relation_count = 2L,
                role = "PM",
                summary = "产品负责人",
                tags = listOf("核心", "产品"),
                verified = true,
            ),
            MobileKbNode(
                aliases = listOf("Apollo"),
                archived = false,
                id = "kb:node-a",
                kind = "project",
                label = "阿波罗重构",
                project_id = null,
                relation_count = 5L,
                role = null,
                summary = "跨端知识库增量同步",
                tags = listOf("Q4"),
                verified = true,
            ),
        ),
        edges = listOf(
            MobileKbEdge(
                count = 3L,
                from = "kb:node-b",
                id = "kb:edge-1",
                relation = "project",
                relation_label = "属于项目",
                status = "confirmed",
                to = "kb:node-a",
            ),
        ),
        timeline_entries = listOf(
            MobileTimelineItem(
                archived = false,
                body = "检查 ETag 与回退机制",
                entry_type = "todo",
                id = "tl-2",
                occurred_date = "2026-12-16",
                occurred_time = "09:30",
                project_label = "阿波罗重构",
                source_type = "mobile",
                tags = listOf("同步"),
                title = "完成增量同步验证",
                todo_status = "open",
            ),
            MobileTimelineItem(
                archived = false,
                body = "Rust 与 Kotlin 字节级对齐",
                entry_type = "decision",
                id = "tl-1",
                occurred_date = "2026-12-15",
                occurred_time = "18:00",
                project_label = null,
                source_type = "desktop",
                tags = listOf("架构"),
                title = "采用长度前缀规范哈希",
                todo_status = null,
            ),
        ),
        archived_count = 1L,
        duplicate_suggestions_count = 0L,
    )

    @Test
    fun canonicalEtagIsOrderInvariantAndDeltaWireCodecValidatesStrictly() {
        val snap = goldenSnapshot()
        val etag = computeCanonicalKbSnapshotEtag(snap)
        assertEquals(64, etag.length)
        assertTrue(Regex("^[a-f0-9]{64}$").matches(etag))
        // Exact cross-language byte-parity lock shared with Rust `crates/sync/tests/mobile_kb.rs`.
        assertEquals(
            "6ebc3b5ff8cbd890c10ffb4576a6c9e3f9e8705be6dfe26a30940a4ed96b9ab5",
            etag,
        )

        val reordered = snap.copy(
            active_dates = snap.active_dates.reversed(),
            nodes = snap.nodes.reversed(),
            timeline_entries = snap.timeline_entries.reversed(),
        )
        assertEquals(etag, computeCanonicalKbSnapshotEtag(reordered))

        val dev = UUID.randomUUID().toString()
        val msg = UUID.randomUUID().toString()
        val ses = UUID.randomUUID().toString()
        val req = UUID.randomUUID().toString()

        val queryJson = codec.encodeMobileKbDeltaQuery(
            deviceId = dev,
            messageId = msg,
            sessionId = ses,
            query = MobileKbDeltaQueryWire(
                request_id = req,
                month = "2026-12",
                archive_mode = "all",
                known_etag = etag,
                known_cursor = 2L,
            ),
            features = baseFeatures + MOBILE_KB_DELTA_FEATURE,
        )
        assertTrue(queryJson.contains("\"kind\":\"mobile_kb_delta_query\""))
        assertTrue(queryJson.contains("\"known_etag\":\"$etag\""))
        assertTrue(queryJson.contains("\"$MOBILE_KB_DELTA_FEATURE\""))

        val notModifiedJson = """
            {
              "schema_version": 1,
              "message_id": "${UUID.randomUUID()}",
              "session_id": "$ses",
              "device_id": "${UUID.randomUUID()}",
              "required_features": ["source-manifest-v1","control-before-content-v1","durable-receipts-v1","mobile-kb-delta-v1"],
              "body": {
                "kind": "mobile_kb_delta_snapshot",
                "request_id": "$req",
                "profile_id": "profile-golden-v1",
                "as_of": {"utc":"2026-12-16T10:00:00Z","original_timezone":"UTC","uncertainty_ms":1},
                "mode": "not_modified",
                "etag": "$etag",
                "cursor": 2,
                "active_dates": [],
                "upserted_nodes": [],
                "removed_node_ids": [],
                "upserted_edges": [],
                "removed_edge_ids": [],
                "upserted_timeline": [],
                "removed_timeline_ids": [],
                "archived_count": 1,
                "duplicate_suggestions_count": 0
              }
            }
        """.trimIndent()
        val decoded = codec.decodeKbDeltaOrMessage(notModifiedJson) as DecodedKbDeltaMessage.DeltaSnapshot
        assertEquals(KB_DELTA_MODE_NOT_MODIFIED, decoded.snapshot.mode)
        assertEquals(etag, decoded.snapshot.etag)
        assertEquals(2L, decoded.snapshot.cursor)

        // Reject invalid cases
        fun assertRejected(label: String, block: () -> Unit) {
            var rejected = false
            try {
                block()
            } catch (_: IllegalArgumentException) {
                rejected = true
            }
            assertTrue("Expected rejection for $label", rejected)
        }

        assertRejected("missing delta feature") {
            codec.encodeMobileKbDeltaQuery(
                dev, msg, ses,
                MobileKbDeltaQueryWire(request_id = req),
                baseFeatures + MOBILE_KB_FEATURE,
            )
        }
        assertRejected("bad etag") {
            codec.encodeMobileKbDeltaQuery(
                dev, msg, ses,
                MobileKbDeltaQueryWire(request_id = req, known_etag = "not-a-sha256"),
                baseFeatures + MOBILE_KB_DELTA_FEATURE,
            )
        }
        assertRejected("delta without base_etag") {
            codec.decodeKbDeltaOrMessage(notModifiedJson.replace("\"mode\": \"not_modified\"", "\"mode\": \"delta\""))
        }
        assertRejected("not_modified with non-empty removed_node_ids") {
            codec.decodeKbDeltaOrMessage(notModifiedJson.replace("\"removed_node_ids\": []", "\"removed_node_ids\": [\"n1\"]"))
        }

        assertFalse(supportsKbDeltaFeature(baseFeatures + MOBILE_KB_FEATURE))
        assertTrue(supportsKbDeltaFeature(baseFeatures + MOBILE_KB_DELTA_FEATURE))
    }

    @Test
    fun storeAppliesFullNotModifiedDeltaAndSelfHealsOnEtagMismatch() {
        val dir = Files.createTempDirectory("mw-delta-store-test").toFile()
        try {
            val store = FileMobileKbStore(File(dir, "kb.json"))
            val scopeKey = buildKbDeltaScopeKey("2026-12", null, null, "all")
            val base = goldenSnapshot()
            val baseEtag = computeCanonicalKbSnapshotEtag(base)
            val now = TimeMark("UTC", 1, "2026-12-16T10:00:00Z")

            // 1. Full delta establishes clean server baseline & scope hint
            val fullOutcome = store.applyServerDelta(
                delta = MobileKbDeltaSnapshotWire(
                    request_id = UUID.randomUUID().toString(),
                    profile_id = base.profile_id,
                    as_of = now,
                    mode = KB_DELTA_MODE_FULL,
                    etag = baseEtag,
                    base_etag = null,
                    cursor = 1L,
                    active_dates = base.active_dates,
                    upserted_nodes = base.nodes,
                    upserted_edges = base.edges,
                    upserted_timeline = base.timeline_entries,
                    archived_count = base.archived_count,
                    duplicate_suggestions_count = base.duplicate_suggestions_count,
                ),
                scopeKey = scopeKey,
                asOfIso = "2026-12-16T10:00:00Z",
            )
            assertEquals(KbDeltaApplyOutcome.APPLIED_FULL, fullOutcome)
            assertEquals(baseEtag to 1L, store.deltaSyncHintForScope(scopeKey))
            assertEquals(null to null, store.deltaSyncHintForScope(buildKbDeltaScopeKey("2026-11", null, null, "all")))

            // 2. NotModified refreshes timestamp & cursor with zero entity churn
            val nmOutcome = store.applyServerDelta(
                delta = MobileKbDeltaSnapshotWire(
                    request_id = UUID.randomUUID().toString(),
                    profile_id = base.profile_id,
                    as_of = now,
                    mode = KB_DELTA_MODE_NOT_MODIFIED,
                    etag = baseEtag,
                    cursor = 1L,
                    archived_count = base.archived_count,
                    duplicate_suggestions_count = base.duplicate_suggestions_count,
                ),
                scopeKey = scopeKey,
                asOfIso = "2026-12-16T10:05:00Z",
            )
            assertEquals(KbDeltaApplyOutcome.APPLIED_NOT_MODIFIED, nmOutcome)
            assertEquals("2026-12-16T10:05:00Z", store.state.value.asOfIso)
            assertEquals(2, store.state.value.nodes.size)

            // 3. Incremental Delta updates 1 node & removes 1 timeline entry while verifying ETag
            val updatedNode = base.nodes[0].copy(summary = "产品与同步负责人")
            val newTimeline = MobileTimelineItem(
                archived = false,
                body = "增量同步测试",
                entry_type = "note",
                id = "tl-3",
                occurred_date = "2026-12-16",
                occurred_time = "11:00",
                source_type = "desktop",
                tags = listOf("同步"),
                title = "新增增量笔记",
            )
            val expectedNext = base.copy(
                nodes = listOf(updatedNode, base.nodes[1]),
                timeline_entries = listOf(base.timeline_entries[0], newTimeline),
            )
            val nextEtag = computeCanonicalKbSnapshotEtag(expectedNext)
            assertNotEquals(baseEtag, nextEtag)

            val deltaOutcome = store.applyServerDelta(
                delta = MobileKbDeltaSnapshotWire(
                    request_id = UUID.randomUUID().toString(),
                    profile_id = base.profile_id,
                    as_of = now,
                    mode = KB_DELTA_MODE_DELTA,
                    etag = nextEtag,
                    base_etag = baseEtag,
                    cursor = 2L,
                    active_dates = expectedNext.active_dates,
                    upserted_nodes = listOf(updatedNode),
                    upserted_timeline = listOf(newTimeline),
                    removed_timeline_ids = listOf("tl-1"),
                    archived_count = expectedNext.archived_count,
                    duplicate_suggestions_count = expectedNext.duplicate_suggestions_count,
                ),
                scopeKey = scopeKey,
                asOfIso = "2026-12-16T11:01:00Z",
            )
            assertEquals(KbDeltaApplyOutcome.APPLIED_DELTA, deltaOutcome)
            assertEquals(nextEtag to 2L, store.deltaSyncHintForScope(scopeKey))
            assertEquals("产品与同步负责人", store.state.value.nodes.first { it.id == "kb:node-b" }.summary)
            assertEquals(setOf("tl-2", "tl-3"), store.state.value.timelineEntries.map { it.id }.toSet())

            // 4. Tampered ETag returns ETAG_MISMATCH without corrupting stored state
            val mismatchOutcome = store.applyServerDelta(
                delta = MobileKbDeltaSnapshotWire(
                    request_id = UUID.randomUUID().toString(),
                    profile_id = base.profile_id,
                    as_of = now,
                    mode = KB_DELTA_MODE_DELTA,
                    etag = "0".repeat(64),
                    base_etag = nextEtag,
                    cursor = 3L,
                    active_dates = expectedNext.active_dates,
                    archived_count = expectedNext.archived_count,
                    duplicate_suggestions_count = expectedNext.duplicate_suggestions_count,
                ),
                scopeKey = scopeKey,
            )
            assertEquals(KbDeltaApplyOutcome.ETAG_MISMATCH, mismatchOutcome)
            assertEquals(nextEtag to 2L, store.deltaSyncHintForScope(scopeKey))

            // 5. Untagged snapshot (e.g. MobileKbMutateAck) invalidates scope baseline safely
            store.applyServerSnapshot(expectedNext, scopeKey = null)
            assertEquals(null to null, store.deltaSyncHintForScope(scopeKey))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun offlinePendingEditsTogglesDeletesAndArchivesSurviveConcurrentServerSnapshotsConflictSafely() {
        val dir = Files.createTempDirectory("mw-conflict-safe-merge-test").toFile()
        try {
            val store = FileMobileKbStore(File(dir, "kb.json"))
            val scopeKey = buildKbDeltaScopeKey("2026-12", null, null, "all")
            val serverSnap = goldenSnapshot()
            val serverEtag = computeCanonicalKbSnapshotEtag(serverSnap)

            store.applyServerSnapshot(serverSnap, scopeKey = scopeKey)

            // Perform offline edits across timeline & graph BEFORE server receives them:
            // - Edit tl-2 title & toggle tl-2 to done
            // - Delete tl-1
            // - Edit kb:node-b summary & archive kb:node-a
            store.updateTimelineEntry(
                entryId = "tl-2",
                title = "离线更新后的待办标题",
                body = "补充离线细节",
                entryType = "todo",
                occurredDate = "2026-12-16",
                tags = listOf("离线"),
            )
            store.toggleTodo("tl-2", done = true)
            store.deleteTimelineEntry("tl-1")
            store.updateNode(
                nodeId = "kb:node-b",
                kind = "person",
                title = "林知微（离线编辑）",
                summary = "本地离线更新的职责",
                tags = listOf("核心"),
                aliases = listOf("知微"),
                role = "Lead PM",
            )
            store.setArchived("node", "kb:node-a", archived = true)

            // Server sends a stale snapshot (pre-mutation) — MUST NOT clobber any offline edits!
            store.applyServerSnapshot(serverSnap, scopeKey = scopeKey)

            val merged = store.state.value
            val tl2 = merged.timelineEntries.firstOrNull { it.id == "tl-2" }
            assertNotNull(tl2)
            assertEquals("离线更新后的待办标题", tl2!!.title)
            assertEquals("done", tl2.todo_status)
            assertNull("Locally deleted tl-1 must remain hidden while delete mutation is pending", merged.timelineEntries.firstOrNull { it.id == "tl-1" })

            val nodeB = merged.nodes.first { it.id == "kb:node-b" }
            assertEquals("林知微（离线编辑）", nodeB.label)
            assertEquals("本地离线更新的职责", nodeB.summary)
            assertTrue("Locally archived kb:node-a must remain archived while pending", merged.nodes.first { it.id == "kb:node-a" }.archived)

            // Critically: the stored serverBaseline ETag remains the clean SERVER ETag (unpolluted by local pending overlays)!
            assertEquals(serverEtag to 0L, store.deltaSyncHintForScope(scopeKey))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun unifiedSyncOrchestratorReportsFailureWhenNonIoMutationFailsOrStaysPending() {
        val dir = Files.createTempDirectory("mw-orch-mutation-fail-test").toFile()
        try {
            val kbStore = FileMobileKbStore(File(dir, "kb.json"))
            val (_, mut1) = kbStore.createTimelineEntry(
                title = "RetryableFailEntry",
                body = "Body",
                entryType = "note",
                occurredDate = "2026-12-25",
                occurredTime = "09:00",
            )
            val (_, mut2) = kbStore.createTimelineEntry(
                title = "ThrowNonIoEntry",
                body = "Body",
                entryType = "note",
                occurredDate = "2026-12-25",
                occurredTime = "09:05",
            )

            val gateway = object : UnifiedSyncGateway {
                override fun isPaired(): Boolean = true
                override fun pendingKbMutations(): List<QueuedKbMutation> =
                    kbStore.state.value.pendingMutations.toList()

                override fun flushKbMutation(mutation: QueuedKbMutation) {
                    if (mutation.id == mut1.id) {
                        // Simulates Desktop returning ack.ok = false (retryable) -> remains pending in store!
                        kbStore.reconcileMutationAck(mutation.id, ackOk = false, errorSummary = "memory_disabled")
                    } else if (mutation.id == mut2.id) {
                        throw IllegalArgumentException("validation failed")
                    }
                }

                override fun isMutationStillPending(mutationId: String): Boolean =
                    kbStore.hasPendingMutation(mutationId)

                override fun uploadAudioAndSyncDrafts() {}
                override fun pullKbSnapshot(day: TimelineDay) {}
                override fun pullTimelineDay(day: TimelineDay) {}
                override fun pullTodos() {}
                override fun refreshLocalReceiptsAndControls() {}
                override fun hasPendingReceipts(): Boolean = false
            }

            val report = UnifiedSyncOrchestrator.execute(gateway, TimelineDay("2026-12-25", "Asia/Shanghai"))
            assertFalse("Failed offline mutations MUST prevent report.succeeded from claiming true!", report.succeeded)
            assertTrue(report.anyOk)
            assertFalse(report.hostUnreachable)
            assertEquals(0, report.flushedMutations)
            assertEquals(2, report.failedMutations)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun legacyHostDeltaFallbackClassificationAndCacheWorkCleanly() {
        assertTrue(NativeSyncClient.isDeltaProtocolRejection(EOFException("old server closed")))
        assertTrue(NativeSyncClient.isDeltaProtocolRejection(IllegalArgumentException("unsupported feature")))
        assertFalse(NativeSyncClient.isDeltaProtocolRejection(IOException("transient socket error")))

        val fp = "f".repeat(64)
        NativeSyncClient.clearHostDeltaUnsupported(fp)
        assertFalse(NativeSyncClient.isHostDeltaUnsupported(fp))

        // 1. Transient EOFException (Wi-Fi drop / Desktop sleep): BOTH delta and legacy fallback fail ->
        // MUST NOT poison `deltaUnsupportedFingerprints`!
        var deltaAttempts = 0
        var legacyAttempts = 0
        var threw = false
        try {
            NativeSyncClient.executeSmartDeltaWithFallback(
                hostFingerprint = fp,
                runDelta = {
                    deltaAttempts++
                    throw EOFException("transient wifi drop")
                },
                runLegacyFull = {
                    legacyAttempts++
                    throw IOException("still unreachable")
                },
            )
        } catch (_: IOException) {
            threw = true
        }
        assertTrue(threw)
        assertEquals(1, deltaAttempts)
        assertEquals(1, legacyAttempts)
        assertFalse(
            "Transient disconnect must NEVER mark a modern Desktop as delta-unsupported",
            NativeSyncClient.isHostDeltaUnsupported(fp),
        )

        // 2. Real legacy v1 Desktop: delta throws EOFException AND legacy v1 fallback SUCCEEDS ->
        // host IS marked delta-unsupported so subsequent pulls skip delta cleanly.
        val fallbackOutcome = NativeSyncClient.executeSmartDeltaWithFallback(
            hostFingerprint = fp,
            runDelta = {
                deltaAttempts++
                throw EOFException("legacy desktop rejected mobile-kb-delta-v1")
            },
            runLegacyFull = {
                legacyAttempts++
            },
        )
        assertEquals(KbDeltaApplyOutcome.APPLIED_FULL, fallbackOutcome)
        assertEquals(2, deltaAttempts)
        assertEquals(2, legacyAttempts)
        assertTrue(NativeSyncClient.isHostDeltaUnsupported(fp))

        // 3. Subsequent call on cached legacy host bypasses delta directly.
        val cachedOutcome = NativeSyncClient.executeSmartDeltaWithFallback(
            hostFingerprint = fp,
            runDelta = {
                deltaAttempts++
                KbDeltaApplyOutcome.APPLIED_DELTA
            },
            runLegacyFull = {
                legacyAttempts++
            },
        )
        assertEquals(KbDeltaApplyOutcome.APPLIED_FULL, cachedOutcome)
        assertEquals(2, deltaAttempts)
        assertEquals(3, legacyAttempts)

        NativeSyncClient.clearHostDeltaUnsupported(fp)
        assertFalse(NativeSyncClient.isHostDeltaUnsupported(fp))
    }

    @Test
    fun adversarialEmojiUtf8ShuffleMassChurnAndMalformedFramesPreserveLocalKb() {
        // 1. Exact cross-language 4-byte emoji / ZWJ / CJK / NFC-vs-NFD ETag lock shared with Rust `crates/sync/tests/mobile_kb.rs`.
        val emojiSnap = MobileKbSnapshotData(
            profile_id = "profile-emoji-\uD83E\uDDE0-v1",
            active_dates = listOf("2026-12-25", "2026-12-20"),
            nodes = listOf(
                MobileKbNode(
                    aliases = listOf("Rocket\uD83D\uDE80"),
                    archived = false,
                    id = "kb:\uD83D\uDE80-1",
                    kind = "project",
                    label = "\uD83D\uDE80 阿波罗 · 全局升级",
                    project_id = null,
                    relation_count = 4L,
                    role = null,
                    summary = "UTF-8 4-byte emoji \uD83D\uDCA1 + café + e\u0301",
                    tags = listOf("\uD83D\uDD25Q4", "架构"),
                    verified = true,
                ),
                MobileKbNode(
                    aliases = listOf("知微"),
                    archived = false,
                    id = "kb:\uD83E\uDDD1\u200D\uD83D\uDCBB-2",
                    kind = "person",
                    label = "林知微 \uD83D\uDC69\u200D\uD83D\uDCBC",
                    project_id = "kb:\uD83D\uDE80-1",
                    relation_count = 2L,
                    role = "PM \uD83C\uDFAF",
                    summary = "ZWJ emoji + CJK \u200B zero-width test",
                    tags = listOf("核心"),
                    verified = true,
                ),
            ),
            edges = listOf(
                MobileKbEdge(
                    count = 1L,
                    from = "kb:\uD83E\uDDD1\u200D\uD83D\uDCBB-2",
                    id = "kb:e-\uD83D\uDD17-1",
                    relation = "owner",
                    relation_label = "负责 \uD83D\uDCCC",
                    status = "confirmed",
                    to = "kb:\uD83D\uDE80-1",
                ),
            ),
            timeline_entries = listOf(
                MobileTimelineItem(
                    archived = false,
                    body = "NFC 与 NFD 字节区分不隐式归一",
                    entry_type = "decision",
                    id = "tl-\uD83D\uDCDD-1",
                    occurred_date = "2026-12-25",
                    occurred_time = "10:30",
                    project_label = "\uD83D\uDE80 阿波罗 · 全局升级",
                    source_type = "mobile",
                    tags = listOf("\uD83D\uDD12安全"),
                    title = "确定采用 café vs e\u0301 字节精确哈希 \uD83D\uDD12",
                    todo_status = null,
                ),
            ),
            archived_count = 2L,
            duplicate_suggestions_count = 1L,
        )
        val expectedEmojiEtag = "b2b9db7af355868200e2ac7508b25339e7440ea923a47118ab69c5a6642ea158"
        assertEquals(expectedEmojiEtag, computeCanonicalKbSnapshotEtag(emojiSnap))

        // NFC vs NFD difference MUST yield a distinct ETag (no silent normalization drift).
        val nfcVariant = emojiSnap.copy(
            timeline_entries = listOf(
                emojiSnap.timeline_entries[0].copy(title = "确定采用 café vs é 字节精确哈希 \uD83D\uDD12"),
            ),
        )
        assertNotEquals(expectedEmojiEtag, computeCanonicalKbSnapshotEtag(nfcVariant))

        // 2. Deterministic 12-permutation shuffle order invariance across nodes/edges/timeline/dates.
        val rnd = java.util.Random(42L)
        repeat(12) {
            val shuffled = emojiSnap.copy(
                active_dates = emojiSnap.active_dates.shuffled(rnd),
                nodes = emojiSnap.nodes.shuffled(rnd),
                edges = emojiSnap.edges.shuffled(rnd),
                timeline_entries = emojiSnap.timeline_entries.shuffled(rnd),
            )
            assertEquals(expectedEmojiEtag, computeCanonicalKbSnapshotEtag(shuffled))
        }

        // 3. Mass delete-all -> recreate -> partial update delta roundtrip inside FileMobileKbStore
        //    while preserving an unsynced local offline memo intact!
        val dir = Files.createTempDirectory("mw-delta-adversarial-test").toFile()
        try {
            val store = FileMobileKbStore(File(dir, "kb.json"))
            val scopeKey = buildKbDeltaScopeKey("2026-12", null, null, "all")
            store.applyServerSnapshot(emojiSnap, scopeKey = scopeKey)
            val (localMemo, localMut) = store.createTimelineEntry(
                title = "离线未同步备忘（绝不能损坏）",
                body = "即使收到恶意或清空帧也必须保留",
                entryType = "note",
                occurredDate = "2026-12-25",
                occurredTime = "11:00",
            )

            // Mass delete all server items via Delta
            val emptySnap = MobileKbSnapshotData(
                profile_id = emojiSnap.profile_id,
                active_dates = emptyList(),
                nodes = emptyList(),
                edges = emptyList(),
                timeline_entries = emptyList(),
                archived_count = 0L,
                duplicate_suggestions_count = 0L,
            )
            val emptyEtag = computeCanonicalKbSnapshotEtag(emptySnap)
            val delAllOutcome = store.applyServerDelta(
                delta = MobileKbDeltaSnapshotWire(
                    request_id = UUID.randomUUID().toString(),
                    profile_id = emojiSnap.profile_id,
                    as_of = TimeMark("Asia/Shanghai", 0L, "2026-12-25T11:05:00Z"),
                    mode = KB_DELTA_MODE_DELTA,
                    etag = emptyEtag,
                    base_etag = expectedEmojiEtag,
                    cursor = 2L,
                    removed_node_ids = emojiSnap.nodes.map { it.id },
                    removed_edge_ids = emojiSnap.edges.map { it.id },
                    removed_timeline_ids = emojiSnap.timeline_entries.map { it.id },
                    archived_count = 0L,
                    duplicate_suggestions_count = 0L,
                ),
                scopeKey = scopeKey,
            )
            assertEquals(KbDeltaApplyOutcome.APPLIED_DELTA, delAllOutcome)
            assertTrue(store.state.value.nodes.isEmpty())
            assertTrue("Pending offline memo MUST survive mass server delete!", store.state.value.timelineEntries.any { it.id == localMemo.id })
            assertTrue(store.hasPendingMutation(localMut.id))

            // Recreate all via Full mode
            val recreateOutcome = store.applyServerDelta(
                delta = MobileKbDeltaSnapshotWire(
                    request_id = UUID.randomUUID().toString(),
                    profile_id = emojiSnap.profile_id,
                    as_of = TimeMark("Asia/Shanghai", 0L, "2026-12-25T11:06:00Z"),
                    mode = KB_DELTA_MODE_FULL,
                    etag = expectedEmojiEtag,
                    cursor = 3L,
                    active_dates = emojiSnap.active_dates,
                    upserted_nodes = emojiSnap.nodes,
                    upserted_edges = emojiSnap.edges,
                    upserted_timeline = emojiSnap.timeline_entries,
                    archived_count = emojiSnap.archived_count,
                    duplicate_suggestions_count = emojiSnap.duplicate_suggestions_count,
                ),
                scopeKey = scopeKey,
            )
            assertEquals(KbDeltaApplyOutcome.APPLIED_FULL, recreateOutcome)
            assertEquals(2, store.state.value.nodes.size)
            assertTrue(store.state.value.timelineEntries.any { it.id == localMemo.id })

            // 4. Adversarial malformed / oversized wire frames MUST be rejected cleanly by codec
            //    without mutating or corrupting FileMobileKbStore!
            val dev = UUID.randomUUID().toString()
            val msg = UUID.randomUUID().toString()
            val ses = UUID.randomUUID().toString()
            val req = UUID.randomUUID().toString()
            val featsJson = (baseFeatures + MOBILE_KB_DELTA_FEATURE).joinToString(",") { "\"$it\"" }
            val nodeJson = """{"id":"kb:dup-1","kind":"project","label":"P","summary":"S","tags":[],"aliases":[],"verified":true,"archived":false,"relation_count":1}"""

            fun assertCodecRejects(rawFrame: String, label: String) {
                var rejected = false
                try {
                    codec.decodeKbDeltaOrMessage(rawFrame)
                } catch (_: Exception) {
                    rejected = true
                }
                assertTrue("Expected codec rejection for: $label", rejected)
            }

            // (a) Oversized > 1 MiB frame
            assertCodecRejects(" ".repeat(1024 * 1024 + 32), "oversized >1MiB frame")

            // (b) Duplicate upserted_nodes ID
            val dupUpsertFrame = """{"schema_version":1,"message_id":"$msg","session_id":"$ses","device_id":"$dev","required_features":[$featsJson],"body":{"kind":"mobile_kb_delta_snapshot","request_id":"$req","profile_id":"p1","as_of":{"utc":"2026-12-25T11:10:00Z","original_timezone":"Asia/Shanghai","uncertainty_ms":0},"mode":"delta","etag":"$expectedEmojiEtag","base_etag":"$emptyEtag","cursor":4,"upserted_nodes":[$nodeJson,$nodeJson],"archived_count":0,"duplicate_suggestions_count":0}}"""
            assertCodecRejects(dupUpsertFrame, "duplicate upserted_nodes ID")

            // (c) Contradictory ID present in BOTH upserted_nodes AND removed_node_ids
            val conflictFrame = """{"schema_version":1,"message_id":"$msg","session_id":"$ses","device_id":"$dev","required_features":[$featsJson],"body":{"kind":"mobile_kb_delta_snapshot","request_id":"$req","profile_id":"p1","as_of":{"utc":"2026-12-25T11:10:00Z","original_timezone":"Asia/Shanghai","uncertainty_ms":0},"mode":"delta","etag":"$expectedEmojiEtag","base_etag":"$emptyEtag","cursor":4,"upserted_nodes":[$nodeJson],"removed_node_ids":["kb:dup-1"],"archived_count":0,"duplicate_suggestions_count":0}}"""
            assertCodecRejects(conflictFrame, "contradictory upsert + remove node ID")

            // (d) Malformed active_dates entry (wrong length)
            val badDateFrame = """{"schema_version":1,"message_id":"$msg","session_id":"$ses","device_id":"$dev","required_features":[$featsJson],"body":{"kind":"mobile_kb_delta_snapshot","request_id":"$req","profile_id":"p1","as_of":{"utc":"2026-12-25T11:10:00Z","original_timezone":"Asia/Shanghai","uncertainty_ms":0},"mode":"full","etag":"$expectedEmojiEtag","cursor":4,"active_dates":["2026-12"],"archived_count":0,"duplicate_suggestions_count":0}}"""
            assertCodecRejects(badDateFrame, "invalid active_dates length")

            // (e) Missing mobile-kb-delta-v1 capability in required_features
            val noFeatureFeats = baseFeatures.joinToString(",") { "\"$it\"" }
            val missingFeatFrame = """{"schema_version":1,"message_id":"$msg","session_id":"$ses","device_id":"$dev","required_features":[$noFeatureFeats],"body":{"kind":"mobile_kb_delta_snapshot","request_id":"$req","profile_id":"p1","as_of":{"utc":"2026-12-25T11:10:00Z","original_timezone":"Asia/Shanghai","uncertainty_ms":0},"mode":"not_modified","etag":"$expectedEmojiEtag","cursor":4,"archived_count":0,"duplicate_suggestions_count":0}}"""
            assertCodecRejects(missingFeatFrame, "missing mobile-kb-delta-v1 feature")

            // Confirm local KB and pending offline memo remain 100% untouched after all rejections!
            assertEquals(2, store.state.value.nodes.size)
            assertEquals(expectedEmojiEtag to 3L, store.deltaSyncHintForScope(scopeKey))
            assertTrue(store.hasPendingMutation(localMut.id))
            assertTrue(store.state.value.timelineEntries.any { it.id == localMemo.id })
        } finally {
            dir.deleteRecursively()
        }
    }
}
