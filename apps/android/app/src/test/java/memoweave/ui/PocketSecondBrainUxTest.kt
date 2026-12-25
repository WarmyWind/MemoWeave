package memoweave.ui

import memoweave.sync.AutoSyncDisposition
import memoweave.sync.KbSyncModeKind
import memoweave.sync.MobileKbState
import memoweave.sync.QueuedKbMutation
import memoweave.sync.SyncPowerDecision
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.timeline.FileQuickCaptureDraftStore
import memoweave.ui.timeline.QuickCaptureDraft
import memoweave.ui.timeline.TimelineFilter
import memoweave.ui.timeline.computeDailyPulseSummary
import memoweave.ui.timeline.extractQuickCaptureHashtags
import memoweave.ui.timeline.isMeetingTimelineItem
import memoweave.ui.timeline.isScreenTimelineItem
import memoweave.ui.timeline.isVoiceBookmarkTimelineItem
import memoweave.ui.timeline.isVoiceTimelineItem
import memoweave.ui.timeline.matchesFilter
import memoweave.ui.timeline.resolveOpenTodoFocusView
import memoweave.ui.timeline.sourceTypeLabel
import memoweave.ui.timeline.timelineEntryBadgeLabel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class PocketSecondBrainUxTest {

    @Test
    fun syncQueueSummaryBreaksDownPendingItemsCalmlyAcrossOfflineMeteredAndErrorStates() {
        val mutations = listOf(
            QueuedKbMutation("m1", "create_timeline_entry", "{}", "2026-12-25T09:00:00Z"),
            QueuedKbMutation("m2", "toggle_todo", "{}", "2026-12-25T09:01:00Z"),
            QueuedKbMutation("m3", "add_voice_bookmark", "{}", "2026-12-25T09:02:00Z"),
            QueuedKbMutation("m4", "update_node", "{}", "2026-12-25T09:03:00Z"),
        )

        // 1. Everything synced cleanly -> null (no banner noise!)
        assertNull(
            resolveSyncQueueSummary(
                pendingMutations = emptyList(),
                pendingAudioUploads = 0,
                pendingChatDrafts = 0,
                paired = true,
                syncBusy = false,
                lastSyncFailed = false,
                lastSyncClock = "09:30",
            ),
        )

        // 2. Unpaired offline -> calm neutral summary (never red / never misleading error)
        val unpaired = resolveSyncQueueSummary(
            pendingMutations = mutations,
            pendingAudioUploads = 2,
            pendingChatDrafts = 1,
            paired = false,
            syncBusy = false,
            lastSyncFailed = false,
            lastSyncClock = null,
        )
        assertNotNull(unpaired)
        assertEquals(SyncQueueBannerTone.OFFLINE_NEUTRAL, unpaired!!.tone)
        assertEquals(7, unpaired.totalPending)
        assertEquals(2, unpaired.pendingTimelineAndTodo)
        assertEquals(1, unpaired.pendingVoiceBookmarks)
        assertEquals(1, unpaired.pendingGraphEdits)
        assertEquals(2, unpaired.pendingAudioUploads)
        assertEquals(1, unpaired.pendingChatDrafts)
        assertFalse(unpaired.showSyncAction)
        assertTrue(unpaired.detail.contains("2 条记录"))
        assertTrue(unpaired.detail.contains("1 条重点标记"))
        assertTrue(unpaired.detail.contains("1 项图谱修改"))
        assertTrue(unpaired.detail.contains("2 段录音"))
        assertTrue(unpaired.detail.contains("1 条备忘"))

        // 3. Paired on metered cellular -> calm amber metered deferral copy with manual sync button
        val metered = resolveSyncQueueSummary(
            pendingMutations = mutations.take(1),
            pendingAudioUploads = 1,
            pendingChatDrafts = 0,
            paired = true,
            syncBusy = false,
            lastSyncFailed = false,
            lastSyncClock = "09:10",
            powerDecision = SyncPowerDecision(
                disposition = AutoSyncDisposition.DEFER_METERED_CELLULAR,
                heartbeatIntervalMs = 60_000L,
                foregroundPollIntervalMs = 30_000L,
                calmNotice = "当前为移动网络",
            ),
        )
        assertNotNull(metered)
        assertEquals(SyncQueueBannerTone.CALM_AMBER, metered!!.tone)
        assertTrue(metered.headline.contains("移动网络"))
        assertTrue(metered.showSyncAction)
        assertEquals("立即同步", metered.actionLabel)

        // 4. Paired with unreachable Desktop and 0 pending -> still surfaces honest amber banner
        val unreachable = resolveSyncQueueSummary(
            pendingMutations = emptyList(),
            pendingAudioUploads = 0,
            pendingChatDrafts = 0,
            paired = true,
            syncBusy = false,
            lastSyncFailed = true,
            lastSyncClock = "09:10",
        )
        assertNotNull(unreachable)
        assertEquals(SyncQueueBannerTone.CALM_AMBER, unreachable!!.tone)
        assertTrue(unreachable.headline.contains("暂未连通"))
    }

    @Test
    fun offlineGraphSearchSupportsChineseDelimitersMultiTokenAndRelevanceRanking() {
        assertEquals(
            listOf("阿波罗", "林知微", "q4"),
            tokenizeLocalSearchQuery("阿波罗，林知微、Q4　"),
        )

        val exactMatch = MobileKbNode(
            aliases = listOf("Apollo"),
            archived = false,
            id = "n-exact",
            kind = "project",
            label = "阿波罗",
            relation_count = 2L,
            summary = "核心项目",
            tags = listOf("Q4"),
            verified = true,
        )
        val aliasMatch = MobileKbNode(
            aliases = listOf("阿波罗负责人"),
            archived = false,
            id = "n-alias",
            kind = "person",
            label = "林知微",
            relation_count = 8L,
            role = "产品经理",
            summary = "负责多端体验",
            tags = listOf("核心"),
            verified = true,
        )
        val summaryMatch = MobileKbNode(
            aliases = emptyList(),
            archived = false,
            id = "n-summary",
            kind = "decision",
            label = "数据库选型",
            relation_count = 1L,
            summary = "阿波罗计划采用本地 SQLite",
            tags = listOf("架构"),
            verified = true,
        )
        val archivedNode = exactMatch.copy(id = "n-archived", archived = true)

        val ranked = rankGraphNodesForSearch(
            nodes = listOf(summaryMatch, aliasMatch, exactMatch, archivedNode),
            kindFilter = "all",
            showArchived = false,
            query = "阿波罗",
        )
        assertEquals(listOf("n-exact", "n-alias", "n-summary"), ranked.map { it.first.id })
        assertEquals("别名", ranked[1].second.matchedFieldLabel)
        assertEquals("摘要", ranked[2].second.matchedFieldLabel)

        // Multi-token across label + role + tag matches aliasMatch specifically
        val multiToken = rankGraphNodesForSearch(
            nodes = listOf(summaryMatch, aliasMatch, exactMatch),
            kindFilter = "person",
            showArchived = false,
            query = "林知微，产品经理、核心",
        )
        assertEquals(listOf("n-alias"), multiToken.map { it.first.id })
    }

    @Test
    fun localCrossLinkEngineMatchesBidirectionallyWithAliasesAndNoiseGuard() {
        val projectNode = MobileKbNode(
            aliases = listOf("Apollo", "A"),
            archived = false,
            id = "kb:proj-apollo",
            kind = "project",
            label = "阿波罗重构",
            relation_count = 6L,
            summary = "跨端知识库项目",
            tags = listOf("Q4"),
            verified = true,
        )
        val personNode = MobileKbNode(
            aliases = listOf("知微"),
            archived = false,
            id = "kb:person-lin",
            kind = "person",
            label = "林知微",
            relation_count = 4L,
            role = "PM",
            summary = "产品负责人",
            tags = listOf("核心"),
            verified = true,
        )
        val archivedNode = projectNode.copy(id = "kb:proj-archived", archived = true)

        val entries = listOf(
            MobileTimelineItem(
                archived = false,
                body = "讨论 Apollo 架构升级计划",
                entry_type = "decision",
                id = "tl-alias",
                occurred_date = "2026-12-24",
                occurred_time = "10:00",
                project_label = null,
                source_type = "manual",
                tags = listOf("架构"),
                title = "Apollo 增量协议评审",
                todo_status = null,
            ),
            MobileTimelineItem(
                archived = false,
                body = "知微确认了发布节奏",
                entry_type = "note",
                id = "tl-proj",
                occurred_date = "2026-12-25",
                occurred_time = "09:30",
                project_label = "阿波罗重构",
                source_type = "desktop",
                tags = listOf("里程碑"),
                title = "周会同步",
                todo_status = null,
            ),
            MobileTimelineItem(
                archived = false,
                body = "Apple pie recipe without project mention",
                entry_type = "note",
                id = "tl-noise",
                occurred_date = "2026-12-25",
                occurred_time = "12:00",
                project_label = null,
                source_type = "manual",
                tags = emptyList(),
                title = "Lunch menu",
                todo_status = null,
            ),
            MobileTimelineItem(
                archived = true,
                body = "阿波罗重构历史归档",
                entry_type = "note",
                id = "tl-archived",
                occurred_date = "2026-12-01",
                occurred_time = "08:00",
                project_label = "阿波罗重构",
                source_type = "desktop",
                tags = emptyList(),
                title = "阿波罗重构旧记录",
                todo_status = null,
            ),
        )

        // Graph -> Timeline: matches project_label + alias, excludes archived & single-char "A" noise!
        val linkedEvents = LocalCrossLinkEngine.findTimelineEntriesForGraphNode(projectNode, entries)
        assertEquals(listOf("tl-proj", "tl-alias"), linkedEvents.map { it.item.id })
        assertEquals("所属项目", linkedEvents[0].matchedVia)
        assertEquals("别名命中", linkedEvents[1].matchedVia)

        // Timeline -> Graph: tl-proj mentions project_label "阿波罗重构" AND alias "知微" in body; archived node excluded.
        val linkedNodes = LocalCrossLinkEngine.findGraphNodesForTimelineEntry(
            entries[1],
            listOf(personNode, archivedNode, projectNode),
        )
        assertEquals(listOf("kb:proj-apollo", "kb:person-lin"), linkedNodes.map { it.id })

        // Noise entry ("Apple pie") must NOT link to projectNode via single-char alias "A"
        val noiseNodes = LocalCrossLinkEngine.findGraphNodesForTimelineEntry(
            entries[2],
            listOf(projectNode, personNode),
        )
        assertTrue(noiseNodes.isEmpty())

        // Pure-ASCII short labels/aliases ("AI", "Go", "UI", "OS") enforce ASCII word boundaries:
        // must NOT false-link inside "email", "good", "build", "cost", while matching "AI 方案" / "Go 服务" / "AI方案".
        val aiNode = projectNode.copy(id = "kb:ai", label = "AI", aliases = listOf("UI"))
        val goNode = projectNode.copy(id = "kb:go", label = "Go", aliases = listOf("OS"))
        val englishNoiseEntry = entries[2].copy(
            id = "tl-en-noise",
            title = "Send email about good build cost",
            body = "Details regarding email and good build cost estimation",
        )
        val aiPlanEntry = entries[2].copy(
            id = "tl-ai-plan",
            title = "AI 方案评审",
            body = "同时更新 Go服务 接口设计",
        )
        assertTrue(
            "Short ASCII entities must not false-link inside unrelated English words",
            LocalCrossLinkEngine.findGraphNodesForTimelineEntry(englishNoiseEntry, listOf(aiNode, goNode)).isEmpty(),
        )
        assertEquals(
            listOf("kb:ai", "kb:go"),
            LocalCrossLinkEngine.findGraphNodesForTimelineEntry(aiPlanEntry, listOf(aiNode, goNode)).map { it.id },
        )
        assertEquals(
            listOf("tl-ai-plan"),
            LocalCrossLinkEngine.findTimelineEntriesForGraphNode(aiNode, listOf(englishNoiseEntry, aiPlanEntry)).map { it.item.id },
        )
        assertEquals(
            listOf("tl-ai-plan"),
            LocalCrossLinkEngine.findTimelineEntriesForGraphNode(goNode, listOf(englishNoiseEntry, aiPlanEntry)).map { it.item.id },
        )
    }

    @Test
    fun dailyPulseSummaryComputesOfflineMetricsRanksTodayActiveEntitiesAndHidesWhenEmpty() {
        val emptyPulse = computeDailyPulseSummary(
            kbState = MobileKbState(),
            todayDate = "2026-12-25",
            paired = false,
        )
        assertFalse(emptyPulse.shouldShow)

        val activeTodayProject = MobileKbNode(
            aliases = listOf("Apollo"),
            archived = false,
            id = "n-apollo",
            kind = "project",
            label = "阿波罗",
            relation_count = 2L,
            summary = "",
            tags = emptyList(),
            verified = true,
        )
        val inactiveHighDegreeProject = MobileKbNode(
            aliases = emptyList(),
            archived = false,
            id = "n-legacy",
            kind = "project",
            label = "旧项目",
            relation_count = 20L,
            summary = "",
            tags = emptyList(),
            verified = true,
        )
        val todayNote = MobileTimelineItem(
            archived = false,
            body = "推进阿波罗端到端联调",
            entry_type = "note",
            id = "tl-today-1",
            occurred_date = "2026-12-25",
            occurred_time = "10:00",
            project_label = "阿波罗",
            source_type = "mobile",
            tags = emptyList(),
            title = "阿波罗进度",
            todo_status = null,
        )
        val openTodo1 = todayNote.copy(
            id = "tl-todo-1",
            entry_type = "todo",
            title = "完成离线验证",
            occurred_date = "2026-12-25",
            occurred_time = "11:00",
            todo_status = "open",
        )
        val openTodo2 = todayNote.copy(
            id = "tl-todo-2",
            entry_type = "todo",
            title = "整理周报",
            occurred_date = "2026-12-24",
            occurred_time = "18:00",
            todo_status = "open",
        )
        val openTodo3 = todayNote.copy(
            id = "tl-todo-3",
            entry_type = "todo",
            title = "更早待办",
            occurred_date = "2026-12-20",
            occurred_time = "09:00",
            todo_status = "open",
        )
        val doneTodo = todayNote.copy(
            id = "tl-todo-done",
            entry_type = "todo",
            title = "已完成项",
            todo_status = "done",
        )

        val pulse = computeDailyPulseSummary(
            kbState = MobileKbState(
                nodes = listOf(inactiveHighDegreeProject, activeTodayProject),
                timelineEntries = listOf(todayNote, openTodo1, openTodo2, openTodo3, doneTodo),
                pendingMutations = listOf(QueuedKbMutation("m1", "create_timeline_entry", "{}", "2026-12-25T10:00:00Z")),
            ),
            todayDate = "2026-12-25",
            pendingAudioUploads = 2,
            pendingChatDrafts = 1,
            paired = true,
        )
        assertTrue(pulse.shouldShow)
        assertEquals(3, pulse.todayMomentCount)
        assertEquals(3, pulse.openTodoCount)
        assertEquals(listOf("tl-todo-1", "tl-todo-2"), pulse.previewTodos.map { it.id })
        // Today's mentioned project ranks BEFORE higher-degree inactive project!
        assertEquals(listOf("n-apollo", "n-legacy"), pulse.activeEntities.map { it.id })
        assertEquals(4, pulse.pendingQueueCount)
    }

    @Test
    fun quickCaptureHashtagExtractionMatchesDesktopAndDraftStoreIsAtomicAndZeroLoss() {
        val extracted = extractQuickCaptureHashtags(
            titleInput = "完成 #阿波罗 联调 #Q4_Review，整理要点",
            bodyInput = "补充 #同步 与 #阿波罗（重复不计）",
            manualTagsInput = "评审, #Q4_Review, 待跟进",
        )
        assertEquals("完成 联调，整理要点", extracted.cleanTitle)
        assertEquals(listOf("阿波罗", "Q4_Review", "同步", "评审", "待跟进"), extracted.tags)

        // Hashtag-only title must NEVER collapse to blank!
        val onlyTags = extractQuickCaptureHashtags(titleInput = "#阿波罗 #紧急")
        assertEquals("#阿波罗 #紧急", onlyTags.cleanTitle)
        assertEquals(listOf("阿波罗", "紧急"), onlyTags.tags)

        // Draft store roundtrip: save -> reload -> overwrite -> clear
        val dir = Files.createTempDirectory("mw-quickcap-draft-test").toFile()
        try {
            val store = FileQuickCaptureDraftStore(File(dir, "draft.json"))
            assertNull(store.load())

            // Blank draft never persisted
            store.save(QuickCaptureDraft(entryType = "note", title = "   ", body = ""))
            assertNull(store.load())

            store.save(
                QuickCaptureDraft(
                    entryType = "decision",
                    title = "未提交的重要决策 #架构",
                    body = "意外下滑关闭也不能丢",
                    dateText = "2026-12-25",
                    tagsText = "核心",
                ),
            )
            val restored = store.load()
            assertNotNull(restored)
            assertEquals("decision", restored!!.entryType)
            assertEquals("未提交的重要决策 #架构", restored.title)
            assertEquals("意外下滑关闭也不能丢", restored.body)
            assertEquals("2026-12-25", restored.dateText)
            assertEquals("核心", restored.tagsText)

            store.clear()
            assertNull(store.load())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun syncDiagnosticsFormattersAndOpenTodoFocusViewProduceCalmZeroJargonCopy() {
        // 1. Calm relative sync time formatting
        assertEquals("尚未同步", formatRelativeSyncTime(null, 100_000L, null))
        assertEquals("上次 09:30", formatRelativeSyncTime(null, 100_000L, "09:30"))
        assertEquals("刚刚", formatRelativeSyncTime(100_000L, 125_000L, "09:30"))
        assertEquals("5 分钟前", formatRelativeSyncTime(100_000L, 400_000L, "09:30"))
        assertEquals("2 小时前", formatRelativeSyncTime(100_000L, 7_300_000L, "09:30"))

        // 2. Human-readable storage formatting
        assertEquals("512 B", formatStorageBytes(512L))
        assertEquals("12 KB", formatStorageBytes(12_288L))
        assertEquals("2.5 MB", formatStorageBytes((2.5 * 1024 * 1024).toLong()))

        // 3. Calm sync mode labels with zero forbidden engineering jargon
        val bannedJargon = listOf("ETag", "VAD", "ASR", "落盘", "削波", "Delta")
        for (mode in KbSyncModeKind.entries) {
            val pairedLabel = resolveSyncModeLabel(mode, paired = true)
            val unpairedLabel = resolveSyncModeLabel(mode, paired = false)
            assertTrue(pairedLabel.isNotBlank())
            assertEquals("离线本机模式", unpairedLabel)
            for (bad in bannedJargon) {
                assertFalse("Sync mode copy must not leak jargon '$bad': $pairedLabel", pairedLabel.contains(bad, ignoreCase = true))
            }
        }
        assertTrue(resolveSyncModeLabel(KbSyncModeKind.DELTA_NOT_MODIFIED, paired = true).contains("轻量同步"))
        assertTrue(resolveSyncModeLabel(KbSyncModeKind.DELTA_INCREMENTAL, paired = true).contains("轻量同步"))

        // 4. Offline Open-Todos Focus View aggregates cross-date open todos and celebrates once cleared
        val baseTodo = MobileTimelineItem(
            archived = false,
            body = "",
            entry_type = "todo",
            id = "todo-today",
            occurred_date = "2026-12-25",
            occurred_time = "09:00",
            project_label = null,
            source_type = "mobile",
            tags = emptyList(),
            title = "今日待办",
            todo_status = "open",
        )
        val yesterdayTodo = baseTodo.copy(id = "todo-prev", occurred_date = "2026-12-24", title = "昨日遗留待办")
        val doneToday = baseTodo.copy(id = "todo-done", title = "已完成待办", todo_status = "done")
        val archivedTodo = baseTodo.copy(id = "todo-arch", archived = true, title = "已归档待办")

        val activeFocus = resolveOpenTodoFocusView(
            entries = listOf(yesterdayTodo, baseTodo, doneToday, archivedTodo),
            todayDate = "2026-12-25",
        )
        assertFalse(activeFocus.allCleared)
        assertEquals(listOf("todo-today", "todo-prev"), activeFocus.openTodos.map { it.id })
        assertEquals(1, activeFocus.completedTodayTodos.size)

        // Checking off all open todos triggers warm calm completion celebration!
        val clearedFocus = resolveOpenTodoFocusView(
            entries = listOf(
                baseTodo.copy(todo_status = "done"),
                yesterdayTodo.copy(todo_status = "done"),
                doneToday,
                archivedTodo,
            ),
            todayDate = "2026-12-25",
        )
        assertTrue(clearedFocus.allCleared)
        assertTrue(clearedFocus.openTodos.isEmpty())
        assertEquals("今天待办已全部清空", clearedFocus.celebrationTitle)
        assertTrue(clearedFocus.celebrationSubtitle.contains("2 项待办"))
    }

    @Test
    fun firstClassDesktopModalitiesRenderDistinctCalmBadgesAndFilterAccurately() {
        fun item(id: String, entryType: String, sourceType: String) = MobileTimelineItem(
            archived = false,
            body = "内容详情",
            entry_type = entryType,
            id = id,
            occurred_date = "2026-12-25",
            occurred_time = "15:00",
            project_label = null,
            source_type = sourceType,
            tags = emptyList(),
            title = "测试记录 $id",
            todo_status = null,
        )

        val screenObs = item("m-screen", "screen_episode", "screen")
        val screenOcr = item("m-ocr", "note", "screen_ocr")
        val meetingRecap = item("m-meeting", "meeting_recap", "meeting")
        val decisionItem = item("m-decision", "decision", "desktop")
        val syncedBookmark = item("m-vbm", "voice_bookmark", "voice_bookmark")
        val mobileNote = item("m-note", "note", "mobile")

        // Modality predicates
        assertTrue(isScreenTimelineItem(screenObs))
        assertTrue(isScreenTimelineItem(screenOcr))
        assertFalse(isVoiceTimelineItem(screenObs))
        assertTrue(isMeetingTimelineItem(meetingRecap))
        assertTrue(isVoiceTimelineItem(meetingRecap))
        assertTrue(isVoiceBookmarkTimelineItem(syncedBookmark))
        assertTrue(isVoiceTimelineItem(syncedBookmark))
        assertFalse(isScreenTimelineItem(mobileNote))

        // Distinct calm Chinese badge & source labels (zero engineering jargon)
        assertEquals("屏幕", timelineEntryBadgeLabel(screenObs))
        assertEquals("窗口观察", sourceTypeLabel(screenObs.source_type))
        assertEquals("屏幕", timelineEntryBadgeLabel(screenOcr))
        assertEquals("会议纪要", timelineEntryBadgeLabel(meetingRecap))
        assertEquals("会议录制", sourceTypeLabel(meetingRecap.source_type))
        assertEquals("决策", timelineEntryBadgeLabel(decisionItem))
        assertEquals("语音重点", timelineEntryBadgeLabel(syncedBookmark))
        assertEquals("语音重点", sourceTypeLabel(syncedBookmark.source_type))

        // Filter routing:
        // - screen items appear in ALL & DESKTOP, never AUDIO or MANUAL
        assertTrue(screenObs.matchesFilter(TimelineFilter.DESKTOP, ""))
        assertFalse(screenObs.matchesFilter(TimelineFilter.AUDIO, ""))
        assertFalse(screenObs.matchesFilter(TimelineFilter.MANUAL, ""))
        assertTrue(screenOcr.matchesFilter(TimelineFilter.DESKTOP, ""))
        assertFalse(screenOcr.matchesFilter(TimelineFilter.MANUAL, ""))

        // - meeting recaps appear in both AUDIO and DESKTOP (cross-modal meeting bridge)
        assertTrue(meetingRecap.matchesFilter(TimelineFilter.AUDIO, ""))
        assertTrue(meetingRecap.matchesFilter(TimelineFilter.DESKTOP, ""))
        assertFalse(meetingRecap.matchesFilter(TimelineFilter.MANUAL, ""))

        // - voice bookmarks appear in AUDIO, never MANUAL or DESKTOP
        assertTrue(syncedBookmark.matchesFilter(TimelineFilter.AUDIO, ""))
        assertFalse(syncedBookmark.matchesFilter(TimelineFilter.MANUAL, ""))
        assertFalse(syncedBookmark.matchesFilter(TimelineFilter.DESKTOP, ""))

        // - decisions appear in MANUAL & DESKTOP (for desktop-synced decisions), never AUDIO
        assertTrue(decisionItem.matchesFilter(TimelineFilter.MANUAL, ""))
        assertTrue(decisionItem.matchesFilter(TimelineFilter.DESKTOP, ""))
        assertFalse(decisionItem.matchesFilter(TimelineFilter.AUDIO, ""))
    }
}
