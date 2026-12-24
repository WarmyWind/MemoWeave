package memoweave.capture

import memoweave.contracts.TimeMark
import memoweave.syncwire.MobileSpeakerClaimAckWire
import memoweave.ui.timeline.SpeakerTrackMeta
import memoweave.ui.timeline.resolveSpeakerDisplay
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.util.UUID

class SpeakerClaimStoreTest {
    @get:Rule
    val tmp = TemporaryFolder()

    @Test
    fun persistsLocallyQueuesPendingAndClearsOnMatchingAck() {
        val file = File(tmp.root, FileSpeakerClaimStore.FILE_NAME)
        var clock = 1_797_700_000_000L
        val store = FileSpeakerClaimStore(file) { clock }

        val reqId = UUID.randomUUID().toString()
        val saved = store.saveLocalClaim(
            sourceId = "audio-src-1",
            personName = "林知微",
            enrollVoiceprint = true,
            requestId = reqId,
        ) as SpeakerClaimSaveResult.Saved
        assertTrue(saved.record.pending)
        assertEquals(1, store.pendingClaims().size)

        // Reload from disk verifies atomic persistence
        val reloaded = FileSpeakerClaimStore(file) { clock + 5_000L }
        val loadedRec = reloaded.claimFor("audio-src-1")
        assertNotNull(loadedRec)
        assertEquals("林知微", loadedRec!!.personName)
        assertTrue(loadedRec.pending)

        val pendingDisplay = resolveSpeakerDisplay(loadedRec, SpeakerTrackMeta("说话人 1", false))
        assertEquals("林知微", pendingDisplay?.label)
        assertEquals("已认领 · 待同步", pendingDisplay?.claimBadge)

        // Stale ACK for wrong request_id is ignored
        val staleAck = MobileSpeakerClaimAckWire(
            request_id = UUID.randomUUID().toString(),
            as_of = TimeMark("Asia/Shanghai", 0L, "2026-12-19T19:00:00Z"),
            applied = true,
            source_id = "audio-src-1",
            speaker_label = "旧名字",
            updated_units = 1,
            enrolled_voiceprint = false,
            message = "stale",
        )
        assertFalse(reloaded.applyAck("audio-src-1", staleAck.request_id, staleAck))
        assertTrue(reloaded.claimFor("audio-src-1")!!.pending)

        // Matching ACK clears pending and updates synced display
        val ack = staleAck.copy(
            request_id = reqId,
            speaker_label = "林知微",
            updated_units = 3,
            enrolled_voiceprint = true,
            message = "已同步说话人认领",
        )
        assertTrue(reloaded.applyAck("audio-src-1", reqId, ack))
        val synced = reloaded.claimFor("audio-src-1")!!
        assertFalse(synced.pending)
        assertTrue(synced.enrolledVoiceprint)
        assertEquals(3, synced.updatedUnits)
        assertEquals(0, reloaded.pendingClaims().size)

        val syncedDisplay = resolveSpeakerDisplay(synced, null)
        assertEquals("林知微", syncedDisplay?.label)
        assertEquals("已认领 · 已同步", syncedDisplay?.claimBadge)
    }

    @Test
    fun rejectsInvalidInputsKeepsLegacyPendingAndRecoversCorruptJson() {
        val file = File(tmp.root, FileSpeakerClaimStore.FILE_NAME)
        val store = FileSpeakerClaimStore(file) { 1_797_700_000_000L }

        assertTrue(store.saveLocalClaim("", "林知微") is SpeakerClaimSaveResult.Rejected)
        assertTrue(store.saveLocalClaim("src-1", "   ") is SpeakerClaimSaveResult.Rejected)
        assertTrue(store.saveLocalClaim("src-1", "坏\n名") is SpeakerClaimSaveResult.Rejected)
        assertTrue(store.saveLocalClaim("src-1", "字".repeat(43)) is SpeakerClaimSaveResult.Rejected)

        val reqId = UUID.randomUUID().toString()
        assertTrue(store.saveLocalClaim("legacy-src", "陈远航", requestId = reqId) is SpeakerClaimSaveResult.Saved)
        // Legacy peer deferred -> stays pending locally, UI still shows claimed name
        store.markSyncDeferred("legacy-src", "待电脑同步")
        assertTrue(store.claimFor("legacy-src")!!.pending)

        // Unapplied ACK keeps pending for retry
        val notApplied = MobileSpeakerClaimAckWire(
            request_id = reqId,
            as_of = TimeMark("Asia/Shanghai", 0L, "2026-12-19T19:01:00Z"),
            applied = false,
            source_id = "legacy-src",
            speaker_label = "陈远航",
            updated_units = 0,
            enrolled_voiceprint = false,
            message = "源音频尚在转写队列中",
        )
        assertTrue(store.applyAck("legacy-src", reqId, notApplied))
        assertTrue(store.claimFor("legacy-src")!!.pending)

        store.clearAll()
        assertNull(store.claimFor("legacy-src"))

        // Corrupt JSON recovers cleanly
        file.writeText("{not valid json")
        val recovered = FileSpeakerClaimStore(file)
        assertTrue(recovered.current().claims.isEmpty())
    }
}
