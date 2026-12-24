package memoweave.capture

import memoweave.ui.LocalSearchScope
import memoweave.ui.matchLocalSearchDocument
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.time.LocalDate
import java.time.ZoneOffset

class VoiceBookmarkStoreTest {
    private fun tempBookmarkFile(): File =
        File(Files.createTempDirectory("mw-bookmarks-test").toFile(), VoiceBookmarkStore.FILE_NAME)

    @Test
    fun addsListsDeletesCountsPerDayAndPersistsAcrossReload() {
        val file = tempBookmarkFile()
        val zone = ZoneOffset.UTC
        val day1Start = LocalDate.of(2026, 12, 21).atStartOfDay(zone).toInstant().toEpochMilli()
        val day2Start = LocalDate.of(2026, 12, 22).atStartOfDay(zone).toInstant().toEpochMilli()
        var now = day1Start + 10_000L

        val store = VoiceBookmarkStore(stateFile = file, clockMs = { now }, zoneId = { zone })
        assertTrue(store.listRecent(10).isEmpty())
        assertEquals(0, store.countForDay("2026-12-21"))

        val b1 = store.add(offsetMs = 18_400L, category = "highlight", note = "Q4 预算确认")
        now += 5_000L
        val b2 = store.add(offsetMs = 64_000L, category = "decision", label = "采用方案 B")
        now += 5_000L
        val b3 = store.add(offsetMs = 125_000L, category = "action", note = "明天同步客户")
        now = day2Start + 30_000L
        val b4 = store.add(offsetMs = 9_000L, category = "question", note = "接口限流上限是多少？")

        assertEquals("highlight", b1.category)
        assertEquals("重点 · 00:18", b1.label)
        assertEquals("decision", b2.category)
        assertEquals("采用方案 B", b2.label)
        assertEquals("action", b3.category)
        assertEquals("question", b4.category)

        // Most recent first + respects limit
        val top2 = store.listRecent(2)
        assertEquals(listOf(b4.id, b3.id), top2.map { it.id })
        assertEquals(4, store.listRecent(10).size)

        // Per-day counts and day filtering
        assertEquals(3, store.countForDay("2026-12-21"))
        assertEquals(1, store.countForDay("2026-12-22"))
        assertEquals(0, store.countForDay("2026-12-23"))
        assertEquals(listOf(b3.id, b2.id, b1.id), store.listForDay("2026-12-21").map { it.id })

        // Persistence across fresh reload from voice_bookmarks.json
        val reloaded = VoiceBookmarkStore(stateFile = file, clockMs = { now }, zoneId = { zone })
        assertEquals(4, reloaded.listRecent(20).size)
        assertEquals(3, reloaded.countForDay("2026-12-21"))
        assertEquals(1, reloaded.countForDay("2026-12-22"))
        assertEquals("Q4 预算确认", reloaded.listRecent(20).first { it.id == b1.id }.note)

        // Delete removes item and persists across next reload
        assertTrue(reloaded.delete(b2.id))
        assertFalse(reloaded.delete("non-existent-id"))
        assertEquals(2, reloaded.countForDay("2026-12-21"))

        val reloadedAfterDelete = VoiceBookmarkStore(stateFile = file, clockMs = { now }, zoneId = { zone })
        assertEquals(3, reloadedAfterDelete.listRecent(20).size)
        assertEquals(2, reloadedAfterDelete.countForDay("2026-12-21"))
        assertFalse(reloadedAfterDelete.listRecent(20).any { it.id == b2.id })
    }

    @Test
    fun recoversFromCorruptJsonNormalizesUnknownCategoryAndFormatsOffsets() {
        val file = tempBookmarkFile()
        file.writeText("{corrupt_bookmarks_json", Charsets.UTF_8)

        val store = VoiceBookmarkStore(stateFile = file)
        assertTrue(store.listRecent(10).isEmpty())

        val fallback = store.add(offsetMs = -500L, category = "invalid_cat", note = "回退到重点分类")
        assertEquals("highlight", fallback.category)
        assertEquals(0L, fallback.offsetMs)

        assertEquals("00:00", formatBookmarkOffset(0L))
        assertEquals("00:18", formatBookmarkOffset(18_900L))
        assertEquals("02:05", formatBookmarkOffset(125_000L))
        assertEquals("1:01:09", formatBookmarkOffset(3_669_000L))

        val doc = buildVoiceBookmarkSearchDocument(
            VoiceBookmark(
                id = "bm-search",
                createdMs = 1_765_000_000_000L,
                offsetMs = 42_000L,
                category = "decision",
                label = "确定发布时间",
                note = "周五上午十点切流",
            ),
        )
        assertTrue(matchLocalSearchDocument(doc, "切流", LocalSearchScope.ALL).matched)
        assertTrue(matchLocalSearchDocument(doc, "决策", LocalSearchScope.VOICE).matched)
        assertFalse(matchLocalSearchDocument(doc, "切流", LocalSearchScope.DOCUMENT).matched)
    }
}
