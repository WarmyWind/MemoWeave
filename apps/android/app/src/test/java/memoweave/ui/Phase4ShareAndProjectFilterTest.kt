package memoweave.ui

import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCategory
import memoweave.capture.VoiceBookmarkMomentTarget
import memoweave.syncwire.MobileKbEdge
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTaskItem
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.timeline.MobileShareFormatter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId

class Phase4ShareAndProjectFilterTest {

    private val shanghai: ZoneId = ZoneId.of("Asia/Shanghai")

    @Test
    fun shareFormatterProducesCleanJargonFreeChineseSnippetsAcrossModalities() {
        val meeting = MobileTimelineItem(
            archived = false,
            body = "[] 确认 Q4 上线节奏\n【】优先保障离线可用性",
            entry_type = "meeting_recap",
            id = "tl-meeting-1",
            occurred_date = "2026-12-25",
            occurred_time = "14:30",
            project_label = "阿波罗重构",
            source_type = "meeting",
            tags = listOf("speaker:林知微", "评审", "Q4"),
            title = "[] 阿波罗评审会纪要",
            todo_status = null,
        )
        val meetingShare = MobileShareFormatter.formatKbEntry(
            item = meeting,
            speakerLabel = "林知微",
            linkedNodeLabels = listOf("阿波罗重构", "林知微"),
        )
        assertEquals("【会议纪要】阿波罗评审会纪要", meetingShare.subject)
        assertTrue(meetingShare.text.contains("项目：阿波罗重构"))
        assertTrue(meetingShare.text.contains("说话人：林知微"))
        assertTrue(meetingShare.text.contains("确认 Q4 上线节奏"))
        assertTrue(meetingShare.text.contains("#评审 #Q4"))
        assertTrue(meetingShare.text.contains("关联知识：阿波罗重构、林知微"))
        assertTrue(meetingShare.text.contains("整理自「织记」"))
        assertFalse("Internal speaker tag must not leak", meetingShare.text.contains("speaker:"))
        assertFalse("Empty brackets must be stripped", meetingShare.text.contains("[]") || meetingShare.text.contains("【】"))

        val todo = meeting.copy(
            id = "tl-todo-1",
            entry_type = "todo",
            source_type = "mobile",
            title = "完成离线压测验证",
            body = "覆盖 1200 节点图谱筛选",
            todo_status = "open",
        )
        val todoShare = MobileShareFormatter.formatKbEntry(todo)
        assertTrue(todoShare.text.contains("【待办】完成离线压测验证"))
        assertTrue(todoShare.text.contains("状态：待处理"))

        val createdMs = LocalDate.of(2026, 12, 25).atTime(LocalTime.of(15, 10, 5))
            .atZone(shanghai).toInstant().toEpochMilli()
        val bookmark = VoiceBookmark(
            id = "bm-share-1",
            createdMs = createdMs,
            offsetMs = 95_000L,
            category = VoiceBookmarkCategory.DECISION.key,
            label = "统一采用本地优先同步",
            note = "无网环境下保持完整读写体验",
        )
        val bmShare = MobileShareFormatter.formatVoiceBookmark(
            bookmark = bookmark,
            zone = shanghai,
            correlatedMoment = VoiceBookmarkMomentTarget.SyncedTranscript(
                item = meeting,
                matchedExcerpt = "01:35 大家一致确认统一采用本地优先同步架构",
                timeDeltaMs = 10_000L,
            ),
        )
        assertTrue(bmShare.subject.contains("【语音决策】"))
        assertTrue(bmShare.text.contains("录音位置：01:35"))
        assertTrue(bmShare.text.contains("无网环境下保持完整读写体验"))
        assertTrue(bmShare.text.contains("关联转写：阿波罗评审会纪要"))
        assertTrue(bmShare.text.contains("> 01:35 大家一致确认统一采用本地优先同步架构"))

        val taskShare = MobileShareFormatter.formatDesktopTask(
            task = MobileTaskItem(
                due_display = "明天 18:00",
                id = "task-1",
                is_candidate = false,
                state = "open",
                title = "待办（张伟）：发送架构评审结论",
            ),
            done = false,
        )
        assertTrue(taskShare.text.contains("【待办·待处理】发送架构评审结论"))
        assertTrue(taskShare.text.contains("截止时间：明天 18:00"))

        val bannedJargon = listOf("VAD", "ASR", "ETag", "落盘", "削波")
        for (payload in listOf(meetingShare, todoShare, bmShare, taskShare)) {
            for (bad in bannedJargon) {
                assertFalse("Share output must not leak jargon '$bad'", payload.text.contains(bad, ignoreCase = true))
            }
        }
    }

    @Test
    fun offlineProjectFilterRanksTopProjectsAndFiltersTimelineAndGraphWithAsciiBoundaryGuard() {
        val projApollo = MobileKbNode(
            aliases = listOf("Apollo"),
            archived = false,
            id = "n-proj-apollo",
            kind = "project",
            label = "阿波罗",
            relation_count = 6L,
            summary = "跨端核心重构",
            tags = emptyList(),
            verified = true,
        )
        val projAi = MobileKbNode(
            aliases = emptyList(),
            archived = false,
            id = "n-proj-ai",
            kind = "project",
            label = "AI",
            relation_count = 3L,
            summary = "智能工作台",
            tags = emptyList(),
            verified = true,
        )
        val archivedProj = projApollo.copy(id = "n-proj-old", label = "历史归档项目", archived = true)
        val personLin = MobileKbNode(
            aliases = emptyList(),
            archived = false,
            id = "n-person-lin",
            kind = "person",
            label = "林知微",
            relation_count = 4L,
            role = "产品经理",
            summary = "负责多端同步",
            tags = emptyList(),
            verified = true,
        )
        val unrelatedNode = MobileKbNode(
            aliases = emptyList(),
            archived = false,
            id = "n-unrelated",
            kind = "note",
            label = "Send email checklist",
            relation_count = 1L,
            summary = "Regular email follow-up",
            tags = emptyList(),
            verified = true,
        )

        val entries = listOf(
            MobileTimelineItem(
                archived = false,
                body = "同步 Apollo 进度",
                entry_type = "note",
                id = "tl-1",
                occurred_date = "2026-12-25",
                occurred_time = "10:00",
                project_label = "阿波罗",
                source_type = "desktop",
                tags = emptyList(),
                title = "周会记录",
                todo_status = null,
            ),
            MobileTimelineItem(
                archived = false,
                body = "Apollo 接口联调完成",
                entry_type = "decision",
                id = "tl-2",
                occurred_date = "2026-12-24",
                occurred_time = "16:00",
                project_label = null,
                source_type = "mobile",
                tags = listOf("阿波罗"),
                title = "联调确认",
                todo_status = null,
            ),
            MobileTimelineItem(
                archived = false,
                body = "Send email to finance team",
                entry_type = "note",
                id = "tl-email-noise",
                occurred_date = "2026-12-25",
                occurred_time = "11:00",
                project_label = null,
                source_type = "mobile",
                tags = emptyList(),
                title = "Email follow-up",
                todo_status = null,
            ),
            MobileTimelineItem(
                archived = true,
                body = "已归档",
                entry_type = "note",
                id = "tl-arch",
                occurred_date = "2026-12-01",
                occurred_time = "09:00",
                project_label = "历史归档项目",
                source_type = "desktop",
                tags = emptyList(),
                title = "旧记录",
                todo_status = null,
            ),
        )

        val allNodes = listOf(projAi, archivedProj, projApollo, personLin, unrelatedNode)
        val allEdges = listOf(
            MobileKbEdge(
                count = 1L,
                from = "n-proj-apollo",
                id = "e-1",
                relation = "owner",
                relation_label = "负责人",
                status = "active",
                to = "n-person-lin",
            ),
        )

        val topProjects = OfflineProjectFilter.extractTopSyncedProjects(entries, allNodes)
        assertEquals(listOf("阿波罗", "AI"), topProjects.map { it.label })
        assertEquals(1, topProjects[0].timelineCount)
        assertFalse(topProjects.any { it.label == "历史归档项目" })

        val apolloOption = topProjects[0]
        val aiOption = topProjects[1]

        // Timeline filtering matches both project_label and tag/alias, excludes unrelated
        assertTrue(OfflineProjectFilter.itemMatchesProject(entries[0], apolloOption))
        assertTrue(OfflineProjectFilter.itemMatchesProject(entries[1], apolloOption))
        assertFalse(OfflineProjectFilter.itemMatchesProject(entries[2], apolloOption))

        // Short ASCII project "AI" must NOT false-match inside "Email"
        assertFalse(OfflineProjectFilter.itemMatchesProject(entries[2], aiOption))

        // Graph filtering includes the project node itself + 1-hop connected people via edges, excludes unrelated
        val rankedAll = rankGraphNodesForSearch(allNodes, "all", showArchived = false, query = "")
        val apolloGraph = OfflineProjectFilter.filterGraphNodesByProject(rankedAll, allNodes, allEdges, apolloOption)
        assertEquals(setOf("n-proj-apollo", "n-person-lin"), apolloGraph.map { it.first.id }.toSet())

        // Short ASCII project "AI" must NOT false-match "Send email checklist"
        val aiGraph = OfflineProjectFilter.filterGraphNodesByProject(rankedAll, allNodes, allEdges, aiOption)
        assertEquals(setOf("n-proj-ai"), aiGraph.map { it.first.id }.toSet())

        // Shared textMatchesProject enforces ASCII word boundaries across tasks, bookmarks, and offline drafts
        assertTrue(OfflineProjectFilter.textMatchesProject("Apollo 接口联调任务", apolloOption))
        assertTrue(OfflineProjectFilter.textMatchesProject("AI 工作台评审", aiOption))
        assertFalse(OfflineProjectFilter.textMatchesProject("Send email reminder", aiOption))
        assertFalse(OfflineProjectFilter.textMatchesProject("日常报销与行政事务草稿", apolloOption))
        assertTrue(OfflineProjectFilter.textMatchesProject("任意文本", null))
    }
}
