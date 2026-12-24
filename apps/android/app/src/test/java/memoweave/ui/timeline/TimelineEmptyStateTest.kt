package memoweave.ui.timeline

import memoweave.syncwire.MobileTimelineItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.LocalDate

class TimelineEmptyStateTest {
    private val today = LocalDate.of(2026, 12, 16)
    private val yesterday = LocalDate.of(2026, 12, 15)

    @Test
    fun activeSourceFilterEmptyShowsFilterCopyAndResetCta() {
        val filters = listOf(
            TimelineFilter.AUDIO,
            TimelineFilter.MANUAL,
            TimelineFilter.DESKTOP,
            TimelineFilter.TODO,
        )
        for (filter in filters) {
            val copy = resolveTimelineEmptyState(
                activeFilter = filter,
                searchQuery = "",
                selected = today,
                today = today,
                latestActiveDate = yesterday,
            )
            assertEquals("当前筛选下暂无记录", copy.title)
            assertEquals("查看全部记录", copy.actionLabel)
            assertEquals(TimelineEmptyAction.RESET_FILTER, copy.action)
        }
    }

    @Test
    fun allFilterEmptyTodayShowsTodayCopyAndJumpCta() {
        val copy = resolveTimelineEmptyState(
            activeFilter = TimelineFilter.ALL,
            searchQuery = "",
            selected = today,
            today = today,
            latestActiveDate = yesterday,
        )
        assertEquals("今天还没有记录", copy.title)
        assertEquals("前往 2026-12-15", copy.actionLabel)
        assertEquals(TimelineEmptyAction.JUMP_TO_DATE, copy.action)
    }

    @Test
    fun allFilterEmptyPastDayWithoutLatestActiveOmitsJumpCta() {
        val copy = resolveTimelineEmptyState(
            activeFilter = TimelineFilter.ALL,
            searchQuery = "",
            selected = yesterday,
            today = today,
            latestActiveDate = null,
        )
        assertEquals("2026-12-15 暂无记录", copy.title)
        assertNull(copy.actionLabel)
        assertEquals(TimelineEmptyAction.NONE, copy.action)
    }

    @Test
    fun archivedAndSearchEmptyStatesRemainDistinct() {
        val archived = resolveTimelineEmptyState(
            activeFilter = TimelineFilter.ARCHIVED,
            searchQuery = "",
            selected = today,
            today = today,
            latestActiveDate = yesterday,
        )
        assertEquals("暂无已归档时间线记录", archived.title)
        assertEquals("查看全部记录", archived.actionLabel)
        assertEquals(TimelineEmptyAction.RESET_FILTER, archived.action)

        val searched = resolveTimelineEmptyState(
            activeFilter = TimelineFilter.ALL,
            searchQuery = "阿波罗",
            selected = today,
            today = today,
            latestActiveDate = yesterday,
        )
        assertEquals("未找到匹配「阿波罗」的记录", searched.title)
        assertEquals("清除搜索", searched.actionLabel)
        assertEquals(TimelineEmptyAction.CLEAR_SEARCH, searched.action)
    }

    @Test
    fun mapsSyncedDesktopVoiceEntriesToVoiceBadgeAndFilter() {
        fun item(entryType: String, sourceType: String, tags: List<String> = emptyList()) = MobileTimelineItem(
            archived = false,
            body = "body",
            entry_type = entryType,
            id = "id-$entryType-$sourceType",
            occurred_date = "2026-12-19",
            occurred_time = "05:45",
            source_type = sourceType,
            tags = tags,
            title = "语音记录 · 测试",
        )
        val desktopVoice = item("work_event", "audio", listOf("自动感知", "语音"))
        assertTrue(isVoiceTimelineItem(desktopVoice))
        assertEquals("语音", timelineEntryBadgeLabel(desktopVoice))
        assertTrue(desktopVoice.matchesFilter(TimelineFilter.AUDIO, ""))
        assertFalse(desktopVoice.matchesFilter(TimelineFilter.MANUAL, ""))
        assertFalse(desktopVoice.matchesFilter(TimelineFilter.DESKTOP, ""))

        val mobileVoice = item("work_event", "mobile", listOf("自动感知", "语音"))
        assertEquals("语音", timelineEntryBadgeLabel(mobileVoice))
        assertTrue(mobileVoice.matchesFilter(TimelineFilter.AUDIO, ""))

        assertEquals("语音", timelineEntryBadgeLabel(item("note", "microphone")))
        assertEquals("语音", timelineEntryBadgeLabel(item("voice", "desktop")))
        assertEquals("屏幕", timelineEntryBadgeLabel(item("work_event", "screen")))
        assertEquals("资料导入", timelineEntryBadgeLabel(item("import_doc", "import")))
        assertEquals("梳理摘要", timelineEntryBadgeLabel(item("curated_digest", "curated")))
        assertEquals("手记", timelineEntryBadgeLabel(item("note", "manual")))
    }

    @Test
    fun collapsesNewlinesAndWhitespaceInTimelineSnippet() {
        assertEquals("line1 line2 line3", formatTimelineSnippet("line1\n\nline2\n\nline3"))
        assertEquals(
            "来源依据：手机语音片段 · 2026-12-19 07:29 [07:29:05] Q4预算控制在120万元以内",
            formatTimelineSnippet("来源依据：手机语音片段 · 2026-12-19 07:29\n\n[07:29:05] Q4预算控制在120万元以内"),
        )
        assertEquals("a b c", formatTimelineSnippet("  a\r\n\t  b   \n\r c  "))
        assertEquals("", formatTimelineSnippet("   \r\n\t  "))
        assertEquals("", formatTimelineSnippet(null))
    }

    @Test
    fun extractsSpeakerAndTrackLabelsWithoutEmptyBrackets() {
        fun item(
            title: String = "语音记录",
            body: String = "内容",
            sourceType: String = "audio",
            tags: List<String> = emptyList(),
        ) = MobileTimelineItem(
            archived = false,
            body = body,
            entry_type = "voice",
            id = "sp-${title.hashCode()}-${tags.hashCode()}",
            occurred_date = "2026-12-19",
            occurred_time = "10:00",
            source_type = sourceType,
            tags = tags,
            title = title,
        )

        assertEquals("会议纪要", sanitizeDisplayText("[] 会议纪要 【 】"))
        assertEquals("讨论灯塔计划", formatTimelineSnippet("[] 【】 讨论灯塔计划"))

        val withSpeakerTag = item(tags = listOf("speaker:林知微", "语音", "speaker_label:   "))
        val sp1 = extractSpeakerTrackMeta(withSpeakerTag)
        assertEquals("林知微", sp1?.label)
        assertFalse(sp1!!.isRemote)
        assertEquals(listOf("语音"), visibleTimelineTags(withSpeakerTag.tags))

        val withRemoteTrack = item(tags = listOf("track_role:system", "会议"))
        val sp2 = extractSpeakerTrackMeta(withRemoteTrack)
        assertEquals("对方/系统", sp2?.label)
        assertTrue(sp2!!.isRemote)
        assertEquals(listOf("会议"), visibleTimelineTags(withRemoteTrack.tags))

        val withEmptySpeaker = item(body = "[]  正常转写内容", sourceType = "audio", tags = listOf("speaker:  "))
        assertNull(extractSpeakerTrackMeta(withEmptySpeaker))

        val withTimestampOnly = item(body = "[07:29:05] Q4预算确认", sourceType = "audio")
        assertNull(extractSpeakerTrackMeta(withTimestampOnly))

        val withSystemAudioSource = item(body = "对方确认下周上线", sourceType = "system_audio")
        val sp3 = extractSpeakerTrackMeta(withSystemAudioSource)
        assertEquals("系统音频", sp3?.label)
        assertTrue(sp3!!.isRemote)
    }
}
