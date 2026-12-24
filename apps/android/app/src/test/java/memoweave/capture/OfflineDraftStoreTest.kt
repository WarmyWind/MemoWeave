package memoweave.capture

import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.LocalSearchScope
import memoweave.ui.matchLocalSearchDocument
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class OfflineDraftStoreTest {
    private fun tempFile(name: String = "offline-drafts.json"): File =
        File(Files.createTempDirectory("mw-draft-test").toFile(), name)

    @Test
    fun persistsOptInToggleAndDraftsWithExplicitBadgeAcrossReload() {
        val file = tempFile()
        var now = 1_765_000_000_000L
        val store = FileOfflineDraftStore(file) { now }

        assertFalse("Offline draft ASR must be opt-in (default false)", store.current().enabled)
        store.setEnabled(true)
        assertTrue(store.current().enabled)

        val saved = store.upsertDraft(
            clipId = "clip-001",
            text = "下午三点和星海团队评审织记离线搜索方案",
            occurredDate = "2026-12-20",
            occurredTime = "14:35:10",
            sourceId = "dev-1:stream-1:7",
        )
        assertNotNull(saved)
        assertEquals("手机草稿 · 待桌面精校", saved!!.badge)
        assertEquals(OFFLINE_DRAFT_BADGE, saved.badge)

        val reloaded = FileOfflineDraftStore(file) { now + 5000L }
        assertTrue(reloaded.current().enabled)
        val byClip = reloaded.draftFor("clip-001")
        val bySource = reloaded.draftFor("dev-1:stream-1:7")
        assertNotNull(byClip)
        assertEquals(byClip, bySource)
        assertEquals("手机草稿 · 待桌面精校", byClip!!.badge)
        assertEquals("下午三点和星海团队评审织记离线搜索方案", byClip.draftText)
    }

    @Test
    fun offlineDraftIsImmediatelySearchableViaTimelineLocalSearch() {
        val file = tempFile()
        val store = FileOfflineDraftStore(file) { 1_765_000_010_000L }
        val draft = store.upsertDraft(
            clipId = "clip-search-1",
            text = "提醒王工明天提交 Apollo v3 接口压测报告",
            occurredDate = "2026-12-20",
            occurredTime = "10:12:00",
            sourceId = "dev-1:stream-2:1",
        )!!

        val doc = buildOfflineDraftSearchDocument(draft, speakerLabel = "林知微")
        val hitAll = matchLocalSearchDocument(doc, "apollo 压测", LocalSearchScope.ALL)
        assertTrue(hitAll.matched)
        assertEquals("转写", hitAll.matchedFieldLabel)
        assertTrue(hitAll.previewText!!.contains("Apollo"))

        val hitVoice = matchLocalSearchDocument(doc, "王工 手机草稿", LocalSearchScope.VOICE)
        assertTrue(hitVoice.matched)
        assertFalse(matchLocalSearchDocument(doc, "Apollo", LocalSearchScope.DOCUMENT).matched)
    }

    @Test
    fun supersedesDraftAutomaticallyWhenDesktopReceiptOrTranscriptArrives() {
        val file = tempFile()
        val store = FileOfflineDraftStore(file) { 1_765_000_020_000L }

        store.upsertDraft("clip-a", "草稿 A 讨论预算", "2026-12-20", "09:15:22", sourceId = "dev:s1:1")
        store.upsertDraft("clip-b", "草稿 B 评审接口", "2026-12-20", "11:40:05", sourceId = "dev:s1:2")
        store.upsertDraft("clip-c", "草稿 C 晚间总结", "2026-12-20", "20:05:00", sourceId = "dev:s1:3")

        // 1. Desktop receipt marks clip-a processed -> clip-a superseded automatically
        val r1 = store.supersedeFromDesktopTranscripts(
            processedClipIds = setOf("clip-a"),
            processedSourceIds = setOf("dev:s1:1"),
        )
        assertEquals(1, r1)
        assertNull(store.draftFor("clip-a"))
        assertNotNull(store.draftFor("clip-b"))
        assertNotNull(store.draftFor("clip-c"))

        // 2. Desktop SenseVoice + hotword-corrected transcript arrives for 11:40 -> clip-b superseded, clip-c preserved
        val desktopVoice = MobileTimelineItem(
            archived = false,
            body = "经过桌面 SenseVoice 与热词纠偏精校后的接口评审完整纪要。",
            entry_type = "audio",
            id = "desktop-item-99",
            occurred_date = "2026-12-20",
            occurred_time = "11:40",
            project_label = "Apollo",
            source_type = "mobile_audio",
            tags = listOf("语音"),
            title = "接口评审语音转写",
            todo_status = null,
        )
        val r2 = store.supersedeFromDesktopTranscripts(desktopTimelineItems = listOf(desktopVoice))
        assertEquals(1, r2)
        assertNull(store.draftFor("clip-b"))
        assertNotNull(store.draftFor("clip-c"))

        // Reload confirms superseding was atomically persisted
        val reloaded = FileOfflineDraftStore(file)
        assertEquals(1, reloaded.allDrafts().size)
        assertNotNull(reloaded.draftFor("clip-c"))
    }

    @Test
    fun recoversCleanlyFromCorruptJsonAndEncodesPcmLittleEndian() {
        val file = tempFile()
        file.writeText("{corrupt json", Charsets.UTF_8)
        val store = FileOfflineDraftStore(file)
        assertFalse(store.current().enabled)
        assertTrue(store.allDrafts().isEmpty())

        val bytes = OfflineDraftAsr.pcm16ToLittleEndianBytes(shortArrayOf(0x0102, -1))
        assertArrayEquals(byteArrayOf(0x02, 0x01, 0xFF.toByte(), 0xFF.toByte()), bytes)
    }
}
