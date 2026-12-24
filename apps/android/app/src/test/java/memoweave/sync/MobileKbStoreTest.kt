package memoweave.sync

import memoweave.contracts.OccurrenceTime
import memoweave.contracts.TimeMark
import memoweave.syncwire.*
import memoweave.ui.chat.ComposerDraftBackend
import memoweave.ui.chat.FileMobileChatStore
import memoweave.ui.timeline.dedupeMobileMemoTimelineEntries
import memoweave.ui.timeline.isDuplicateDesktopEvent
import memoweave.ui.timeline.parseTaskHeadline
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.nio.file.Files

class MobileKbStoreTest {
    private class MemBackend : ComposerDraftBackend {
        var v = ""
        override fun readComposerDraft(): String = v
        override fun writeComposerDraft(text: String) { v = text }
    }

    @Test
    fun supportsTimelineAndGraphCrudUndoArchiveAndColdRestartPersistence() {
        val dir = Files.createTempDirectory("memoweave-kb-store-test").toFile()
        try {
            val file = File(dir, "mobile-kb-store.json")
            val store = FileMobileKbStore(file)

            // 1. Create, edit, toggle todo, archive/unarchive, delete+undo timeline entry
            val (createdEntry, createMut) = store.createTimelineEntry(
                title = "完成阿波罗验收清单",
                body = "检查延迟指标与同步一致性",
                entryType = "todo",
                occurredDate = "2026-12-15",
                occurredTime = "14:20",
                tags = listOf("阿波罗", "验收"),
            )
            assertEquals("open", createdEntry.todo_status)
            assertEquals("create_timeline_entry", createMut.op)
            assertTrue("2026-12-15" in store.state.value.activeDates)

            store.updateTimelineEntry(
                entryId = createdEntry.id,
                title = "完成阿波罗最终验收清单",
                body = "补充端到端压测结果",
                entryType = "todo",
                occurredDate = "2026-12-15",
                tags = listOf("阿波罗", "压测"),
            )
            assertEquals("完成阿波罗最终验收清单", store.state.value.timelineEntries.single().title)

            store.toggleTodo(createdEntry.id, done = true)
            assertEquals("done", store.state.value.timelineEntries.single().todo_status)

            store.setArchived("timeline", createdEntry.id, archived = true)
            assertTrue(store.state.value.timelineEntries.single().archived)
            assertEquals(1L, store.state.value.archivedCount)

            store.setArchived("timeline", createdEntry.id, archived = false)
            assertFalse(store.state.value.timelineEntries.single().archived)

            val timelineBackup = store.deleteTimelineEntry(createdEntry.id)
            assertNotNull(timelineBackup)
            assertTrue(store.state.value.timelineEntries.isEmpty())

            store.restoreTimelineEntry(timelineBackup!!)
            assertEquals(1, store.state.value.timelineEntries.size)

            // 2. Create, edit, archive, delete+undo graph node
            val (node, nodeMut) = store.createNode(
                kind = "project",
                title = "阿波罗重构",
                summary = "核心知识库与端云同步架构",
                tags = listOf("Q4"),
                aliases = listOf("Apollo"),
                role = null,
            )
            assertEquals("create_node", nodeMut.op)
            store.updateNode(node.id, "project", "阿波罗重构 v2", "已通过压测", listOf("Q4", "核心"), listOf("Apollo"), null)
            assertEquals("阿波罗重构 v2", store.state.value.nodes.single().label)

            store.setArchived("node", node.id, archived = true)
            assertTrue(store.state.value.nodes.single().archived)
            store.setArchived("node", node.id, archived = false)

            val nodeBackup = store.deleteNode(node.id)
            assertNotNull(nodeBackup)
            assertTrue(store.state.value.nodes.isEmpty())
            store.restoreNode(nodeBackup!!)
            assertEquals(1, store.state.value.nodes.size)

            // 3. Cold restart persistence check
            val restarted = FileMobileKbStore(file)
            assertEquals(1, restarted.state.value.timelineEntries.size)
            assertEquals("完成阿波罗最终验收清单", restarted.state.value.timelineEntries.single().title)
            assertEquals(1, restarted.state.value.nodes.size)
            assertEquals("阿波罗重构 v2", restarted.state.value.nodes.single().label)

            // 4. Desktop bracketed task parsing
            val parsed = parseTaskHeadline("待办2（周远帆、林知微，2026-12-16）：提交扩展预算延迟压测报告。")
            assertEquals("提交扩展预算延迟压测报告。", parsed.headline)
            assertEquals("周远帆、林知微，2026-12-16", parsed.meta)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun resetsStaleKbAndRecentDesktopSessionsWhenDesktopProfileChanges() {
        val dir = Files.createTempDirectory("memoweave-profile-iso-test").toFile()
        try {
            val kbStore = FileMobileKbStore(File(dir, "kb.json"))
            val chatStore = FileMobileChatStore(File(dir, "chat.json"), MemBackend())

            // Seed old Desktop profile A
            val snapA = MobileKbSnapshotData(
                active_dates = listOf("2026-12-14"),
                archived_count = 0L,
                duplicate_suggestions_count = 0L,
                edges = emptyList(),
                nodes = listOf(
                    MobileKbNode(
                        aliases = emptyList(),
                        archived = false,
                        id = "node-old",
                        kind = "project",
                        label = "旧 Profile 项目",
                        relation_count = 0L,
                        summary = "来自旧电脑",
                        tags = emptyList(),
                        verified = true,
                    ),
                ),
                profile_id = "profile-aaa",
                timeline_entries = emptyList(),
            )
            kbStore.applyServerSnapshot(snapA)
            chatStore.markDraftsSynced(
                syncedIds = emptyList(),
                recentSessions = listOf(
                    MobileChatSessionSummary(
                        backend = "mobile",
                        id = "old-sess",
                        preview = "授权手机采集60分钟",
                        title = "来自旧 Profile 的对话",
                        turn_count = 5,
                        updated_at_ms = 1_765_000_000_000L,
                    ),
                ),
                profileId = "profile-aaa",
            )
            assertEquals(1, chatStore.state.value.recentDesktopSessions.size)
            assertEquals("profile-aaa", kbStore.state.value.profileId)

            // Pair/sync with fresh Desktop profile B (with 0 recent sessions)
            var changedNewId: String? = null
            val snapB = MobileKbSnapshotData(
                active_dates = listOf("2026-12-15"),
                archived_count = 0L,
                duplicate_suggestions_count = 1L,
                edges = emptyList(),
                nodes = emptyList(),
                profile_id = "profile-bbb",
                timeline_entries = emptyList(),
            )
            kbStore.applyServerSnapshot(snapB) { _, newId ->
                changedNewId = newId
                chatStore.resetForDesktopProfile(newId)
            }
            assertEquals("profile-bbb", changedNewId)
            assertEquals("profile-bbb", kbStore.state.value.profileId)
            assertTrue(kbStore.state.value.nodes.isEmpty())
            assertTrue("Stale sessions from profile A must be cleared!", chatStore.state.value.recentDesktopSessions.isEmpty())

            // Even a MobileDraftSyncAck with empty recent_sessions on profile B must keep sessions empty
            chatStore.markDraftsSynced(
                syncedIds = emptyList(),
                recentSessions = emptyList(),
                profileId = "profile-bbb",
            )
            assertTrue(chatStore.state.value.recentDesktopSessions.isEmpty())
            assertEquals("profile-bbb", chatStore.state.value.desktopProfileId)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun reconcilingOptimisticNodeAndTimelineCreationWithServerSnapshotProducesZeroDuplicates() {
        val dir = Files.createTempDirectory("memoweave-kb-dedupe-create-test").toFile()
        try {
            val store = FileMobileKbStore(File(dir, "kb.json"))
            val existingNodes = (1..29).map { idx ->
                MobileKbNode(
                    aliases = emptyList(),
                    archived = false,
                    id = "server-node-$idx",
                    kind = "project",
                    label = "Existing_$idx",
                    relation_count = 0L,
                    summary = "Seeded node $idx",
                    tags = emptyList(),
                    verified = true,
                )
            }
            store.applyServerSnapshot(
                MobileKbSnapshotData(
                    active_dates = listOf("2026-12-16"),
                    archived_count = 0L,
                    duplicate_suggestions_count = 0L,
                    edges = emptyList(),
                    nodes = existingNodes,
                    profile_id = "profile-r17",
                    timeline_entries = emptyList(),
                ),
            )
            assertEquals(29, store.state.value.nodes.size)

            // 1. Optimistically create 1 node (inserts local-node:... temp card -> 30)
            val (localNode, mut) = store.createNode(
                kind = "project",
                title = "R17_PhoneNode_KeepCreate",
                summary = "Zero duplicate verification",
                tags = listOf("R17"),
                aliases = emptyList(),
                role = null,
            )
            assertTrue(localNode.id.startsWith("local-node:"))
            assertEquals(30, store.state.value.nodes.size)
            assertEquals(1, store.state.value.pendingMutations.size)

            // 2. Desktop MobileKbMutateAck returns snapshot with real server UUID -> MUST be strictly 30 (never 31!)
            val serverPersistedNode = localNode.copy(id = "kb-node-server-uuid-30")
            val serverSnap = MobileKbSnapshotData(
                active_dates = listOf("2026-12-16"),
                archived_count = 0L,
                duplicate_suggestions_count = 0L,
                edges = emptyList(),
                nodes = listOf(serverPersistedNode) + existingNodes,
                profile_id = "profile-r17",
                timeline_entries = emptyList(),
            )
            store.reconcileMutationAck(
                mutationId = mut.id,
                ackOk = true,
                createdItemId = serverPersistedNode.id,
                snapshot = serverSnap,
            )
            assertEquals("Must have strictly 30 nodes (zero duplicates)!", 30, store.state.value.nodes.size)
            assertEquals(1, store.state.value.nodes.count { it.label == "R17_PhoneNode_KeepCreate" })
            assertEquals("kb-node-server-uuid-30", store.state.value.nodes.first { it.label == "R17_PhoneNode_KeepCreate" }.id)
            assertTrue(store.state.value.pendingMutations.isEmpty())

            // 3. Even if an out-of-order MobileKbQuery snapshot arrives before reconcileMutationAck, zero duplicates!
            val (_, mut2) = store.createNode("decision", "R17_OutOfOrderNode", "Body", emptyList(), emptyList(), null)
            assertEquals(31, store.state.value.nodes.size)
            val snapWithNode2 = serverSnap.copy(
                nodes = listOf(
                    MobileKbNode(
                        aliases = emptyList(),
                        archived = false,
                        id = "kb-node-server-uuid-31",
                        kind = "decision",
                        label = "R17_OutOfOrderNode",
                        relation_count = 0L,
                        summary = "Body",
                        tags = emptyList(),
                        verified = true,
                    ),
                ) + serverSnap.nodes,
            )
            store.applyServerSnapshot(snapWithNode2)
            assertEquals(31, store.state.value.nodes.size)
            assertEquals(1, store.state.value.nodes.count { it.label == "R17_OutOfOrderNode" })
            store.removeMutation(mut2.id)

            // 4. Optimistic timeline entry creation also reconciles cleanly to strictly 1 entry
            val (localEntry, tlMut) = store.createTimelineEntry(
                title = "R17_Android_Manual_Timeline_Entry",
                body = "Created on phone",
                entryType = "note",
                occurredDate = "2026-12-16",
                occurredTime = "09:15",
            )
            val serverEntry = localEntry.copy(id = "kb-tl-server-uuid-1")
            store.reconcileMutationAck(
                mutationId = tlMut.id,
                ackOk = true,
                createdItemId = serverEntry.id,
                snapshot = snapWithNode2.copy(timeline_entries = listOf(serverEntry)),
            )
            assertEquals(1, store.state.value.timelineEntries.size)
            assertEquals("kb-tl-server-uuid-1", store.state.value.timelineEntries.single().id)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun suggestLocalSmartArchiveNeverFlagsActiveCurrentYearNotes() {
        val dir = Files.createTempDirectory("memoweave-smart-archive-local-test").toFile()
        try {
            val store = FileMobileKbStore(File(dir, "kb.json"))
            store.applyServerSnapshot(
                MobileKbSnapshotData(
                    active_dates = listOf("2026-12-16", "2025-11-20"),
                    archived_count = 0L,
                    duplicate_suggestions_count = 0L,
                    edges = emptyList(),
                    nodes = listOf(
                        MobileKbNode(
                            aliases = emptyList(),
                            archived = false,
                            id = "active-2026-doc",
                            kind = "project",
                            label = "织记知识库产品需求",
                            relation_count = 3L,
                            summary = "支持对已完成项目提供智能归档功能与建议归档预览",
                            tags = listOf("2026", "核心"),
                            verified = true,
                        ),
                        MobileKbNode(
                            aliases = emptyList(),
                            archived = false,
                            id = "old-2025-proj",
                            kind = "project",
                            label = "2025 旧版客户端",
                            relation_count = 1L,
                            summary = "历史版本",
                            tags = emptyList(),
                            verified = true,
                        ),
                    ),
                    profile_id = "profile-r17",
                    timeline_entries = listOf(
                        MobileTimelineItem(
                            archived = false,
                            body = "正在推进 2026 Q4 交付",
                            entry_type = "note",
                            id = "tl-active",
                            occurred_date = "2026-12-15",
                            occurred_time = "10:00",
                            source_type = "mobile",
                            tags = emptyList(),
                            title = "跨项目周会纪要",
                        ),
                        MobileTimelineItem(
                            archived = false,
                            body = "全部验收通过",
                            entry_type = "todo",
                            id = "tl-done-todo",
                            occurred_date = "2026-12-15",
                            occurred_time = "11:00",
                            source_type = "mobile",
                            tags = emptyList(),
                            title = "提交压测报告",
                            todo_status = "done",
                        ),
                        MobileTimelineItem(
                            archived = false,
                            body = "2025年归档复盘",
                            entry_type = "note",
                            id = "tl-2025",
                            occurred_date = "2025-11-20",
                            occurred_time = "14:00",
                            source_type = "desktop",
                            tags = emptyList(),
                            title = "2025 项目总结",
                        ),
                    ),
                ),
            )

            val suggestions = store.suggestLocalSmartArchive(currentYear = 2026)
            val suggestedIds = suggestions.map { it.id }.toSet()
            assertFalse("Active 2026 doc must NOT be suggested!", "active-2026-doc" in suggestedIds)
            assertFalse("Active 2026 note must NOT be suggested!", "tl-active" in suggestedIds)
            assertTrue("old-2025-proj" in suggestedIds)
            assertTrue("tl-done-todo" in suggestedIds)
            assertTrue("tl-2025" in suggestedIds)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun deduplicatesTruncatedMobileMemoCardsAndLegacyDesktopEvents() {
        val truncated = MobileTimelineItem(
            archived = false,
            body = "R17_Mobile_Memo_Apollo_Check 回复: 电脑端织记已收到你的消息...",
            entry_type = "note",
            id = "legacy-truncated",
            occurred_date = "2026-12-16",
            occurred_time = "08:40",
            source_type = "mobile",
            tags = listOf("手机同步"),
            title = "[手机] R17_Mobile_Memo_Apollo_C",
        )
        val full = MobileTimelineItem(
            archived = false,
            body = "手机记录: R17_Mobile_Memo_Apollo_Check 电脑回复 (织记同步信箱)...",
            entry_type = "note",
            id = "full-entry",
            occurred_date = "2026-12-16",
            occurred_time = "08:40",
            source_type = "mobile",
            tags = listOf("手机同步"),
            title = "[手机] R17_Mobile_Memo_Apollo_Check",
        )
        val distinct = MobileTimelineItem(
            archived = false,
            body = "准备下周客户汇报",
            entry_type = "note",
            id = "other-memo",
            occurred_date = "2026-12-16",
            occurred_time = "10:15",
            source_type = "mobile",
            tags = listOf("手机同步"),
            title = "[手机] 下周客户汇报要点",
        )
        val deduped = dedupeMobileMemoTimelineEntries(listOf(truncated, full, distinct))
        assertEquals(2, deduped.size)
        assertEquals(listOf("full-entry", "other-memo"), deduped.map { it.id })

        val legacyDesktopEvent = PhoneTimelineEvent(
            id = "ev-1",
            occurred = OccurrenceTime.Known(TimeMark("Asia/Shanghai", 1, "2026-12-16T00:40:00Z")),
            stage = PhoneEventStage.MENTIONED,
            summary = "[手机] R17_Mobile_Memo_Apollo_C",
        )
        val distinctDesktopEvent = PhoneTimelineEvent(
            id = "ev-2",
            occurred = OccurrenceTime.Known(TimeMark("Asia/Shanghai", 1, "2026-12-16T01:00:00Z")),
            stage = PhoneEventStage.IMPORT_STARTED,
            summary = "导入 8 份资料 · fixtures",
        )
        assertTrue(isDuplicateDesktopEvent(legacyDesktopEvent, deduped))
        assertFalse(isDuplicateDesktopEvent(distinctDesktopEvent, deduped))
    }
}
