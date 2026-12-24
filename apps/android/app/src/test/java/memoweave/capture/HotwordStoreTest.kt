package memoweave.capture

import memoweave.syncwire.MAX_MOBILE_HOTWORDS
import memoweave.ui.HotwordPillTone
import memoweave.ui.resolveHotwordsStatusPill
import memoweave.ui.resolveHotwordsSyncFooterText
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class HotwordStoreTest {
    @get:Rule
    val tempFolder = TemporaryFolder()

    @Test
    fun persistsAtomicallyAndReloadsAcrossInstances() {
        val file = File(tempFolder.root, "hotwords.json")
        var now = 1_797_660_000_000L
        val store = FileHotwordStore(file) { now }
        assertTrue(store.current().hotwordCorrectionEnabled)
        assertTrue(store.current().hotwords.isEmpty())
        assertFalse(store.current().dirty)

        val r1 = store.addTerm("  林知微  ")
        assertTrue(r1 is HotwordAddResult.Added)
        now += 1_000L
        val r2 = store.addTerm("林芝威=>林知微")
        assertTrue(r2 is HotwordAddResult.Added)
        assertEquals("林芝威 => 林知微", (r2 as HotwordAddResult.Added).term)
        now += 1_000L
        store.setFlags(fuzzyPinyin = false)

        val reloaded = FileHotwordStore(file) { now }
        val loaded = reloaded.current()
        assertEquals(listOf("林知微", "林芝威 => 林知微"), loaded.hotwords)
        assertTrue(loaded.hotwordCorrectionEnabled)
        assertTrue(loaded.hotwordUseKbNames)
        assertFalse(loaded.hotwordFuzzyPinyin)
        assertTrue(loaded.dirty)

        reloaded.removeTerm("林知微")
        val reloaded2 = FileHotwordStore(file) { now }
        assertEquals(listOf("林芝威 => 林知微"), reloaded2.current().hotwords)
    }

    @Test
    fun validatesNormalizesAndDeduplicatesTerms() {
        val file = File(tempFolder.root, "validate.json")
        val store = FileHotwordStore(file) { 1_800_000_000_000L }

        assertTrue(store.addTerm("   ") is HotwordAddResult.Rejected)
        assertTrue(store.addTerm("abc\ndef") is HotwordAddResult.Rejected)
        assertTrue(store.addTerm("bad\u007Fterm") is HotwordAddResult.Rejected)
        assertTrue(store.addTerm("=> 右侧") is HotwordAddResult.Rejected)
        assertTrue(store.addTerm("左侧 => ") is HotwordAddResult.Rejected)
        assertTrue(store.addTerm("中".repeat(43)) is HotwordAddResult.Rejected) // 129 UTF-8 bytes
        assertTrue(store.addTerm("中".repeat(42)) is HotwordAddResult.Added) // 126 UTF-8 bytes

        assertTrue(store.addTerm("Q4") is HotwordAddResult.Added)
        assertTrue(store.addTerm("q4") is HotwordAddResult.Rejected)
        assertTrue(store.addTerm("林芝威 => 林知微") is HotwordAddResult.Added)
        assertTrue(store.addTerm("林芝威=>林知微") is HotwordAddResult.Rejected)
    }

    @Test
    fun enforcesMax512CapacityAndSanitizesCorruptDiskState() {
        val capFile = File(tempFolder.root, "cap.json")
        val capStore = FileHotwordStore(capFile) { 1_800_000_000_000L }
        repeat(MAX_MOBILE_HOTWORDS) { idx ->
            assertTrue(capStore.addTerm("term-$idx") is HotwordAddResult.Added)
        }
        assertEquals(MAX_MOBILE_HOTWORDS, capStore.current().hotwords.size)
        assertTrue(capStore.addTerm("overflow-term") is HotwordAddResult.Rejected)

        val corrupt = File(tempFolder.root, "corrupt.json")
        corrupt.writeText("")
        assertEquals(HotwordState(), FileHotwordStore(corrupt).current())
        corrupt.writeText("{bad json")
        assertEquals(HotwordState(), FileHotwordStore(corrupt).current())
        corrupt.writeText("""{"hotwords":["  有效词  ","bad\nctrl","${"长".repeat(45)}","有效词"]}""")
        assertEquals(listOf("有效词"), FileHotwordStore(corrupt).current().hotwords)
    }

    @Test
    fun mergesRemoteSnapshotsRespectingDirtyAndResetBaseline() {
        val file = File(tempFolder.root, "sync.json")
        var now = 1_797_660_000_000L
        val store = FileHotwordStore(file) { now }

        val snap1 = RemoteHotwordsSnapshot(
            hotwordCorrectionEnabled = true,
            hotwordUseKbNames = true,
            hotwordFuzzyPinyin = true,
            hotwords = listOf("林知微", "Q4", "灯塔计划"),
            kbTermCount = 12,
            revision = 3L,
            updatedAtMs = 1_797_660_000_000L,
        )
        assertTrue(store.applyRemoteSnapshot(snap1, fromMutationPush = false))
        assertEquals(3L, store.current().revision)
        assertEquals(12, store.current().kbTermCount)
        assertFalse(store.current().dirty)
        assertNotNull(store.current().lastSyncedAtMs)

        // Stale remote snapshot ignored
        now += 1_000L
        assertFalse(store.applyRemoteSnapshot(snap1.copy(revision = 2L, updatedAtMs = 1_797_650_000_000L)))
        assertEquals(3L, store.current().revision)

        // Local edit marks dirty; passive pull does not overwrite local unsynced edits
        now += 1_000L
        store.addTerm("星云检索引擎")
        assertTrue(store.current().dirty)
        assertFalse(store.applyRemoteSnapshot(snap1.copy(revision = 4L, updatedAtMs = now + 5_000L), fromMutationPush = false))
        assertTrue("星云检索引擎" in store.current().hotwords)
        assertTrue(store.current().dirty)

        // Authoritative mutation push response adopts server state and clears dirty
        val ackSnap = snap1.copy(
            hotwords = listOf("林知微", "Q4", "灯塔计划", "星云检索引擎"),
            revision = 5L,
            updatedAtMs = now + 10_000L,
        )
        assertTrue(store.applyRemoteSnapshot(ackSnap, fromMutationPush = true))
        assertFalse(store.current().dirty)
        assertEquals(5L, store.current().revision)

        // Reset baseline on re-pair/profile switch allows adopting a fresh rev=1 Desktop
        store.resetSyncBaseline()
        assertEquals(0L, store.current().revision)
        assertNull(store.current().lastSyncedAtMs)
        val freshDesktop = RemoteHotwordsSnapshot(
            hotwordCorrectionEnabled = false,
            hotwordUseKbNames = false,
            hotwordFuzzyPinyin = true,
            hotwords = listOf("新项目"),
            kbTermCount = 2,
            revision = 1L,
            updatedAtMs = 1_790_000_000_000L,
        )
        assertTrue(store.applyRemoteSnapshot(freshDesktop, fromMutationPush = false))
        assertEquals(listOf("新项目"), store.current().hotwords)
        assertFalse(store.current().hotwordCorrectionEnabled)
    }

    @Test
    fun resolvesStatusPillAndFooterForUiStates() {
        val disabled = resolveHotwordsStatusPill(HotwordState(hotwordCorrectionEnabled = false))
        assertEquals("已关闭", disabled.label)
        assertEquals(HotwordPillTone.DISABLED, disabled.tone)

        val dirty = resolveHotwordsStatusPill(HotwordState(hotwords = listOf("林知微"), dirty = true))
        assertEquals("已开启 · 1 词", dirty.label)
        assertEquals("待同步", dirty.syncTag)
        assertEquals(HotwordPillTone.PENDING, dirty.tone)

        val synced = resolveHotwordsStatusPill(HotwordState(hotwords = listOf("林知微", "Q4"), lastSyncedAtMs = 1000L))
        assertEquals("已开启 · 2 词", synced.label)
        assertEquals("已同步", synced.syncTag)
        assertEquals(HotwordPillTone.SYNCED, synced.tone)

        val unpairedFooter = resolveHotwordsSyncFooterText(HotwordState(), paired = false, syncFeedback = null)
        assertTrue(unpairedFooter.primary.contains("未配对电脑"))
        assertNull(unpairedFooter.secondary)

        val syncedFooter = resolveHotwordsSyncFooterText(HotwordState(revision = 4L, lastSyncedAtMs = 1000L), paired = true, syncFeedback = "已与桌面端同步 · 修订 #4")
        assertEquals("已与桌面端同步 · 修订 #4", syncedFooter.primary)
        assertNull(syncedFooter.secondary)
    }
}
