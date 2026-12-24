package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.time.ZoneId

class PerceptionScheduleStoreTest {
    @get:Rule
    val tempFolder = TemporaryFolder()

    @Test
    fun persistsAndReloadsAtomicallyAcrossInstances() {
        val file = File(tempFolder.root, "schedule.json")
        var now = 1_700_000_000_000L
        val store = FilePerceptionScheduleStore(file) { now }
        assertFalse(store.current().scheduleEnabled)
        assertTrue(store.current().schedules.isEmpty())

        store.applyPreset(PerceptionSchedulePresets.workdays())
        now += 1000L
        store.upsertRule(PerceptionScheduleRule("night", "夜间", true, listOf(7), "22:00", "02:00", "audio"))
        store.toggleRule("preset-workdays", false)
        now += 1000L
        store.snoozeToday(ZoneId.of("UTC"))

        val reloaded = FilePerceptionScheduleStore(file) { now }
        val loaded = reloaded.current()
        assertTrue(loaded.scheduleEnabled)
        assertEquals(2, loaded.schedules.size)
        assertFalse(loaded.schedules.first { it.id == "preset-workdays" }.enabled)
        assertEquals(listOf(7), loaded.schedules.first { it.id == "night" }.daysOfWeek)
        assertNotNull(loaded.snoozeUntilMs)
        assertFalse(loaded.syncedFromDesktop)
    }

    @Test
    fun fallsBackToDefaultOnEmptyOrCorruptJson() {
        val file = File(tempFolder.root, "corrupt.json")
        file.writeText("")
        assertEquals(PerceptionSchedulePolicy(), FilePerceptionScheduleStore(file).current())

        file.writeText("{not valid json")
        assertEquals(PerceptionSchedulePolicy(), FilePerceptionScheduleStore(file).current())

        file.writeText("""{"scheduleEnabled":true,"schedules":[{"id":"bad","label":"x","daysOfWeek":[],"startHm":"99:99","endHm":"18:00"}]}""")
        val sanitized = FilePerceptionScheduleStore(file).current()
        assertTrue(sanitized.scheduleEnabled)
        assertTrue(sanitized.schedules.isEmpty())
    }

    @Test
    fun adoptsNewerDesktopSnapshotAndIgnoresStaleOrScreenOnlyRules() {
        val file = File(tempFolder.root, "sync-schedule.json")
        var now = 1_800_000_000_000L
        val store = FilePerceptionScheduleStore(file) { now }

        val snap1 = DesktopScheduleSnapshot(
            scheduleEnabled = true,
            snoozeUntilMs = 1_800_050_000_000L,
            schedules = listOf(
                PerceptionScheduleRule("r1", "工作日", true, listOf(1, 2, 3, 4, 5), "09:00", "18:00", "both"),
                PerceptionScheduleRule("r2", "仅屏幕", true, listOf(1), "10:00", "12:00", "screen"),
            ),
            revision = 3L,
            updatedAtMs = 1_799_999_000_000L,
        )
        assertTrue(store.applyDesktopSnapshot(snap1))
        val after1 = store.current()
        assertTrue(after1.syncedFromDesktop)
        assertEquals(3L, after1.revision)
        assertEquals(now, after1.lastSyncedAtMs)
        assertEquals(1, after1.schedules.size)
        assertEquals("r1", after1.schedules[0].id)

        // Stale snapshot (lower rev & lower updatedAtMs) is ignored
        now += 5000L
        val stale = snap1.copy(scheduleEnabled = false, revision = 2L, updatedAtMs = 1_799_998_000_000L)
        assertFalse(store.applyDesktopSnapshot(stale))
        assertTrue(store.current().scheduleEnabled)
        assertEquals(3L, store.current().revision)

        // Same revision but newer updatedAtMs is adopted (with snooze cleared)
        now += 5000L
        val newerTs = snap1.copy(snoozeUntilMs = null, updatedAtMs = 1_800_000_005_000L)
        assertTrue(store.applyDesktopSnapshot(newerTs))
        assertNull(store.current().snoozeUntilMs)
        assertTrue(store.current().syncedFromDesktop)

        // Local edit marks syncedFromDesktop = false and preserves updated rule
        store.deleteRule("r1")
        assertFalse(store.current().syncedFromDesktop)
        assertTrue(store.current().schedules.isEmpty())
    }

    @Test
    fun resetsSyncBaselineOnRepairAndAdoptsFreshDesktopSnapshot() {
        val file = File(tempFolder.root, "repair-schedule.json")
        var now = 1_800_000_000_000L
        val store = FilePerceptionScheduleStore(file) { now }
        val oldRule = PerceptionScheduleRule("old-r1", "旧桌面", true, listOf(1, 2, 3, 4, 5), "08:30", "19:30", "audio")
        assertTrue(
            store.applyDesktopSnapshot(
                DesktopScheduleSnapshot(
                    scheduleEnabled = true,
                    snoozeUntilMs = null,
                    schedules = listOf(oldRule),
                    revision = 5L,
                    updatedAtMs = 1_800_000_000_000L,
                ),
            ),
        )
        assertEquals(5L, store.current().revision)
        assertTrue(store.current().syncedFromDesktop)

        val reset = store.resetSyncBaseline()
        assertEquals(0L, reset.revision)
        assertEquals(0L, reset.updatedAtMs)
        assertFalse(reset.syncedFromDesktop)
        assertNull(reset.lastSyncedAtMs)
        assertTrue(reset.scheduleEnabled)
        assertEquals(listOf(oldRule), reset.schedules)

        // Persisted across reload
        val reloaded = FilePerceptionScheduleStore(file) { now }
        assertEquals(0L, reloaded.current().revision)
        assertEquals(0L, reloaded.current().updatedAtMs)
        assertFalse(reloaded.current().syncedFromDesktop)
        assertEquals(listOf(oldRule), reloaded.current().schedules)

        // Fresh Desktop starting at revision = 1 (even with an earlier clock timestamp) is adopted
        now += 1_000L
        val freshRule = PerceptionScheduleRule("new-r1", "新桌面", true, listOf(1, 2, 3), "09:00", "18:00", "both")
        assertTrue(
            reloaded.applyDesktopSnapshot(
                DesktopScheduleSnapshot(
                    scheduleEnabled = true,
                    snoozeUntilMs = null,
                    schedules = listOf(freshRule),
                    revision = 1L,
                    updatedAtMs = 1_799_000_000_000L,
                ),
            ),
        )
        assertEquals(1L, reloaded.current().revision)
        assertTrue(reloaded.current().syncedFromDesktop)
        assertEquals(listOf(freshRule), reloaded.current().schedules)

        // Unanchored baseline also adopts an initial rev=0, updatedAtMs=0 snapshot once,
        // without clobbering a subsequent local edit before Desktop bumps to rev >= 1.
        reloaded.resetSyncBaseline()
        assertTrue(
            reloaded.applyDesktopSnapshot(
                DesktopScheduleSnapshot(false, null, emptyList(), revision = 0L, updatedAtMs = 0L),
            ),
        )
        assertTrue(reloaded.current().syncedFromDesktop)
        assertEquals(0L, reloaded.current().revision)
        assertTrue(reloaded.current().schedules.isEmpty())

        now += 1_000L
        reloaded.applyPreset(PerceptionSchedulePresets.workdays())
        assertFalse(reloaded.current().syncedFromDesktop)
        assertFalse(
            reloaded.applyDesktopSnapshot(
                DesktopScheduleSnapshot(false, null, emptyList(), revision = 0L, updatedAtMs = 0L),
            ),
        )
        assertEquals(1, reloaded.current().schedules.size)
    }
}
