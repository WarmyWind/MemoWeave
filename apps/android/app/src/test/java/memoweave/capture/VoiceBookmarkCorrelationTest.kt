package memoweave.capture

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import memoweave.contracts.SourceRef
import memoweave.sync.FileMobileKbStore
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.formatClockDuration
import memoweave.ui.timeline.LocalTimelineRow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.util.Locale

class VoiceBookmarkCorrelationTest {

    private val testZone: ZoneId = ZoneId.of("Asia/Shanghai")

    private fun epochMs(date: String, time: String): Long =
        LocalDate.parse(date).atTime(LocalTime.parse(time)).atZone(testZone).toInstant().toEpochMilli()

    @Test
    fun formatBookmarkOffsetAndClockDurationRemainAsciiDigitsUnderNonLatinLocales() {
        val prev = Locale.getDefault()
        try {
            Locale.setDefault(Locale("ar", "EG"))
            assertEquals("01:05", formatBookmarkOffset(65_000L))
            assertEquals("1:02:03", formatBookmarkOffset(3_723_000L))
            assertEquals("00:00", formatBookmarkOffset(-100L))
            assertEquals("04:09", formatClockDuration(249L))
        } finally {
            Locale.setDefault(prev)
        }
    }

    @Test
    fun voiceBookmarkStoreUpdatePersistsAtomicallyAndRefreshesPendingKbPayloadInPlace() {
        val dir = Files.createTempDirectory("mw-vbm-update-test").toFile()
        try {
            val bmFile = File(dir, "voice_bookmarks.json")
            val store = VoiceBookmarkStore(bmFile, zoneId = { testZone })
            val createdMs = epochMs("2026-12-25", "10:15:30")
            val added = store.add(
                offsetMs = 83_000L,
                category = VoiceBookmarkCategory.HIGHLIGHT.key,
                id = "bm-edit-1",
                createdMs = createdMs,
            )
            assertEquals("重点 · 01:23", added.label)

            // Queue into KB store alongside another mutation to prove FIFO order + ID preservation
            val kbStore = FileMobileKbStore(File(dir, "kb.json"))
            val (_, noteMut) = kbStore.createTimelineEntry("前序笔记", "正文", "note", "2026-12-25")
            val bmMut = kbStore.enqueueVoiceBookmark(added)
            assertEquals(listOf(noteMut.id, bmMut.id), kbStore.state.value.pendingMutations.map { it.id })

            // Edit category, label, and note offline
            val updated = store.update(
                id = "bm-edit-1",
                category = VoiceBookmarkCategory.DECISION.key,
                label = "确定采用 Delta Sync",
                note = "林知微和架构组一致同意下周一灰度",
            )
            assertNotNull(updated)
            assertEquals(VoiceBookmarkCategory.DECISION.key, updated!!.category)
            assertEquals("确定采用 Delta Sync", updated.label)
            assertEquals("林知微和架构组一致同意下周一灰度", updated.note)
            assertEquals(83_000L, updated.offsetMs)
            assertEquals(createdMs, updated.createdMs)

            // Reload from disk to confirm atomic persistence
            val reloaded = VoiceBookmarkStore(bmFile, zoneId = { testZone }).listRecent(10)
            assertEquals(1, reloaded.size)
            assertEquals("decision", reloaded[0].category)
            assertEquals("确定采用 Delta Sync", reloaded[0].label)
            assertEquals("林知微和架构组一致同意下周一灰度", reloaded[0].note)

            // Updating a missing ID returns null without altering existing state
            assertNull(store.update("non-existent", "action", "foo", "bar"))

            // 1. Pending offline edit: upsertVoiceBookmarkMutation refreshes payload in-place
            //    preserving mutation ID and FIFO position without duplicating!
            val inPlaceMut = kbStore.upsertVoiceBookmarkMutation(updated)
            assertEquals(bmMut.id, inPlaceMut.id)
            val pendingAfter = kbStore.state.value.pendingMutations
            assertEquals(listOf(noteMut.id, bmMut.id), pendingAfter.map { it.id })
            val payloadObj = Json.parseToJsonElement(pendingAfter[1].payloadJson).jsonObject
            assertEquals("decision", payloadObj["category"]?.jsonPrimitive?.content)
            assertEquals("确定采用 Delta Sync", payloadObj["label"]?.jsonPrimitive?.content)
            assertEquals("林知微和架构组一致同意下周一灰度", payloadObj["note"]?.jsonPrimitive?.content)

            // Refresh returns false for unknown bookmark ID
            assertFalse(kbStore.refreshPendingVoiceBookmark(updated.copy(id = "other-id")))

            // 2. Already-synced bookmark edit: once original mutation has flushed from pendingMutations,
            //    editing again re-enqueues an idempotent add_voice_bookmark carrying the exact same client_bookmark_id!
            kbStore.removeMutation(bmMut.id)
            assertEquals(listOf(noteMut.id), kbStore.state.value.pendingMutations.map { it.id })
            val secondEdit = store.update(
                id = "bm-edit-1",
                category = VoiceBookmarkCategory.ACTION.key,
                label = "补充压测指标",
                note = "已完成同步后的二次补充备注",
            )!!
            val reEnqueuedMut = kbStore.upsertVoiceBookmarkMutation(secondEdit)
            assertEquals("add_voice_bookmark", reEnqueuedMut.op)
            assertEquals("bm-edit-1", reEnqueuedMut.localItemId)
            val rePayload = Json.parseToJsonElement(reEnqueuedMut.payloadJson).jsonObject
            assertEquals("bm-edit-1", rePayload["client_bookmark_id"]?.jsonPrimitive?.content)
            assertEquals("todo", rePayload["category"]?.jsonPrimitive?.content)
            assertEquals("补充压测指标", rePayload["label"]?.jsonPrimitive?.content)
            assertEquals("已完成同步后的二次补充备注", rePayload["note"]?.jsonPrimitive?.content)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun categorySwitchRefreshesAutoDefaultLabelWhilePreservingCustomUserLabel() {
        assertEquals(
            "决策 · 01:23",
            resolveBookmarkLabelOnCategorySwitch(
                currentLabel = "重点 · 01:23",
                previousCategory = VoiceBookmarkCategory.HIGHLIGHT,
                nextCategory = VoiceBookmarkCategory.DECISION,
                offsetMs = 83_000L,
            ),
        )
        assertEquals(
            "待办 · 01:23",
            resolveBookmarkLabelOnCategorySwitch(
                currentLabel = "决策",
                previousCategory = VoiceBookmarkCategory.DECISION,
                nextCategory = VoiceBookmarkCategory.ACTION,
                offsetMs = 83_000L,
            ),
        )
        assertEquals(
            "确定采用覆盖索引",
            resolveBookmarkLabelOnCategorySwitch(
                currentLabel = "确定采用覆盖索引",
                previousCategory = VoiceBookmarkCategory.HIGHLIGHT,
                nextCategory = VoiceBookmarkCategory.DECISION,
                offsetMs = 83_000L,
            ),
        )
    }

    @Test
    fun correlateToMomentEnforcesTimeWindowAndTokenBoundariesAgainstUnrelatedMorningMeeting() {
        // Afternoon 16:10 bookmark with offset 10:00 (recording started ~16:00)
        val afternoonBm = VoiceBookmark(
            id = "bm-afternoon",
            createdMs = epochMs("2026-12-25", "16:10:00"),
            offsetMs = 600_000L, // "10:00"
            category = VoiceBookmarkCategory.HIGHLIGHT.key,
            label = "重点 · 10:00",
            note = "",
        )
        // Unrelated morning 10:00 meeting literally mentioning "10:00" in title and body!
        val morningMeeting = MobileTimelineItem(
            archived = false,
            body = "10:00 晨会同步各小组排期",
            entry_type = "meeting",
            id = "tl-morning-1000",
            occurred_date = "2026-12-25",
            occurred_time = "10:00",
            project_label = null,
            source_type = "meeting",
            tags = emptyList(),
            title = "10:00 产品晨会",
            todo_status = null,
        )
        val afternoonLocalRow = LocalTimelineRow(
            source = SourceRef(device_id = "dev-phone", sequence = 12L, stream_id = "s2"),
            occurred = Instant.ofEpochMilli(epochMs("2026-12-25", "16:00:00")),
            durationMs = 900_000L, // 16:00:00 .. 16:15:00
            onPhone = true,
            onComputer = false,
            processed = false,
            localId = "clip-afternoon-12",
        )

        val result = VoiceBookmarkCorrelation.correlateToMoment(
            bookmark = afternoonBm,
            localAudioRows = listOf(afternoonLocalRow),
            offlineDrafts = emptyMap(),
            timelineEntries = listOf(morningMeeting),
            zone = testZone,
        )
        assertTrue(
            "Unrelated morning 10:00 meeting must NOT hijack afternoon 16:10 bookmark (got $result)",
            result is VoiceBookmarkMomentTarget.LocalRecording,
        )
        assertEquals("clip-afternoon-12", (result as VoiceBookmarkMomentTarget.LocalRecording).row.localId)

        // Excerpt extraction must enforce non-digit/non-colon boundaries:
        // "10:01:30" must NOT falsely match offset "01:30", while "[01:30]" matches cleanly!
        val bm0130 = afternoonBm.copy(offsetMs = 90_000L, label = "重点 · 01:30")
        val excerpt = VoiceBookmarkCorrelation.extractExcerptAroundBookmark(
            body = "10:01:30 误匹配时钟前缀\n[01:30] 真正对应的语音重点段落",
            bookmark = bm0130,
        )
        assertEquals("[01:30] 真正对应的语音重点段落", excerpt)
    }

    @Test
    fun correlateToMomentPrefersSyncedTranscriptWithExcerptAndFallsBackToOfflineLocalRecording() {
        val bmTime = epochMs("2026-12-25", "14:05:30")
        val bookmark = VoiceBookmark(
            id = "bm-corr-1",
            createdMs = bmTime,
            offsetMs = 90_000L, // 01:30 into recording (started ~14:04:00)
            category = VoiceBookmarkCategory.DECISION.key,
            label = "数据库索引方案",
            note = "优先使用覆盖索引",
        )

        val localSource = SourceRef(device_id = "dev-phone", sequence = 7L, stream_id = "s1")
        val localRow = LocalTimelineRow(
            source = localSource,
            occurred = Instant.ofEpochMilli(epochMs("2026-12-25", "14:04:00")),
            durationMs = 180_000L, // 14:04:00 .. 14:07:00 contains 14:05:30
            onPhone = true,
            onComputer = false,
            processed = false,
            localId = "clip-local-7",
        )
        val localDraft = OfflineDraftRecord(
            clipId = "clip-local-7",
            sourceId = "dev-phone:s1:7",
            occurredDate = "2026-12-25",
            occurredTime = "14:04:00",
            draftText = "离线草稿：讨论数据库索引方案，决定优先上覆盖索引",
            createdAtMs = bmTime,
            updatedAtMs = bmTime,
        )

        val syncedBookmarkItem = MobileTimelineItem(
            archived = false,
            body = "语音重点 · 01:30",
            entry_type = "voice_bookmark",
            id = "tl-self-bm",
            occurred_date = "2026-12-25",
            occurred_time = "14:05",
            project_label = null,
            source_type = "voice_bookmark",
            tags = emptyList(),
            title = "语音重点",
            todo_status = null,
        )
        val archivedTranscript = MobileTimelineItem(
            archived = true,
            body = "01:30 已归档的旧转写",
            entry_type = "audio",
            id = "tl-archived-voice",
            occurred_date = "2026-12-25",
            occurred_time = "14:04",
            project_label = null,
            source_type = "mobile_audio",
            tags = emptyList(),
            title = "已归档会议",
            todo_status = null,
        )
        val syncedTranscript = MobileTimelineItem(
            archived = false,
            body = "00:15 开场同步本周进展\n01:30 讨论数据库索引方案，确认采用覆盖索引提速\n02:45 安排下周压测",
            entry_type = "meeting",
            id = "tl-meeting-1",
            occurred_date = "2026-12-25",
            occurred_time = "14:04",
            project_label = "阿波罗",
            source_type = "meeting",
            tags = listOf("会议"),
            title = "阿波罗性能优化评审会",
            todo_status = null,
        )

        // 1. When synced Desktop transcript is present, correlate directly to it and extract matching offset line!
        val transcriptHit = VoiceBookmarkCorrelation.correlateToMoment(
            bookmark = bookmark,
            localAudioRows = listOf(localRow),
            offlineDrafts = mapOf(localDraft.clipId to localDraft),
            timelineEntries = listOf(syncedBookmarkItem, archivedTranscript, syncedTranscript),
            zone = testZone,
        )
        assertTrue(transcriptHit is VoiceBookmarkMomentTarget.SyncedTranscript)
        val synced = transcriptHit as VoiceBookmarkMomentTarget.SyncedTranscript
        assertEquals("tl-meeting-1", synced.item.id)
        assertNotNull(synced.matchedExcerpt)
        assertTrue(synced.matchedExcerpt!!.contains("01:30"))
        assertTrue(synced.matchedExcerpt!!.contains("覆盖索引"))

        // 2. When offline (no synced transcript yet, only self bookmark entry), fall back to LocalRecording + offline draft!
        val offlineHit = VoiceBookmarkCorrelation.correlateToMoment(
            bookmark = bookmark,
            localAudioRows = listOf(localRow),
            offlineDrafts = mapOf(localDraft.clipId to localDraft),
            timelineEntries = listOf(syncedBookmarkItem, archivedTranscript),
            zone = testZone,
        )
        assertTrue(offlineHit is VoiceBookmarkMomentTarget.LocalRecording)
        val local = offlineHit as VoiceBookmarkMomentTarget.LocalRecording
        assertEquals("clip-local-7", local.row.localId)
        assertEquals(0L, local.timeDeltaMs)
        assertEquals(localDraft.draftText, local.draftText)

        // 3. Different day / out-of-window bookmark cleanly returns null
        val otherDayBookmark = bookmark.copy(
            id = "bm-other-day",
            createdMs = epochMs("2026-12-20", "08:00:00"),
        )
        val noHit = VoiceBookmarkCorrelation.correlateToMoment(
            bookmark = otherDayBookmark,
            localAudioRows = listOf(localRow),
            offlineDrafts = mapOf(localDraft.clipId to localDraft),
            timelineEntries = listOf(syncedTranscript),
            zone = testZone,
        )
        assertNull(noHit)
    }
}
