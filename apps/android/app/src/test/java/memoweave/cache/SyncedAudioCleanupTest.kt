package memoweave.cache

import android.content.SharedPreferences
import memoweave.capture.SileroVad
import memoweave.contracts.SourceRef
import memoweave.sync.ReceiptLedger
import memoweave.syncwire.ReceiptKind
import memoweave.syncwire.SourceReceipt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.util.UUID
import javax.crypto.spec.SecretKeySpec

class SyncedAudioCleanupTest {

    private class InMemorySharedPreferences : SharedPreferences {
        private val data = linkedMapOf<String, Any?>()

        override fun getAll(): MutableMap<String, *> = linkedMapOf<String, Any?>().apply { putAll(data) }
        override fun getString(key: String?, defValue: String?): String? = data[key] as? String ?: defValue
        @Suppress("UNCHECKED_CAST")
        override fun getStringSet(key: String?, defValues: MutableSet<String>?): MutableSet<String>? =
            (data[key] as? Set<String>)?.toMutableSet() ?: defValues
        override fun getInt(key: String?, defValue: Int): Int = data[key] as? Int ?: defValue
        override fun getLong(key: String?, defValue: Long): Long = data[key] as? Long ?: defValue
        override fun getFloat(key: String?, defValue: Float): Float = data[key] as? Float ?: defValue
        override fun getBoolean(key: String?, defValue: Boolean): Boolean = data[key] as? Boolean ?: defValue
        override fun contains(key: String?): Boolean = data.containsKey(key)
        override fun registerOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) {}
        override fun unregisterOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) {}
        override fun edit(): SharedPreferences.Editor = object : SharedPreferences.Editor {
            private val pending = linkedMapOf<String, Any?>()
            private val removals = mutableSetOf<String>()
            private var clearAll = false

            override fun putString(key: String?, value: String?) = apply { if (key != null) pending[key] = value }
            override fun putStringSet(key: String?, values: MutableSet<String>?) =
                apply { if (key != null) pending[key] = values?.toSet() }
            override fun putInt(key: String?, value: Int) = apply { if (key != null) pending[key] = value }
            override fun putLong(key: String?, value: Long) = apply { if (key != null) pending[key] = value }
            override fun putFloat(key: String?, value: Float) = apply { if (key != null) pending[key] = value }
            override fun putBoolean(key: String?, value: Boolean) = apply { if (key != null) pending[key] = value }
            override fun remove(key: String?) = apply { if (key != null) removals.add(key) }
            override fun clear() = apply { clearAll = true }
            override fun commit(): Boolean {
                if (clearAll) data.clear()
                removals.forEach { data.remove(it) }
                data.putAll(pending)
                return true
            }
            override fun apply() {
                commit()
            }
        }
    }

    private fun testKey(): SecretKeySpec =
        SecretKeySpec(ByteArray(32) { (it * 19 + 5).toByte() }, "AES")

    private fun fakeOggBytes(seed: Int): ByteArray =
        "OggS".toByteArray(Charsets.US_ASCII) + ByteArray(512) { ((it * 17 + seed) and 0xFF).toByte() }

    private fun buildClip(deviceId: String, streamId: String, seq: Long, audio: ByteArray): CachedAudio =
        CachedAudio(
            id = UUID.randomUUID().toString(),
            deviceId = deviceId,
            streamId = streamId,
            sequence = seq,
            bootId = UUID.randomUUID().toString(),
            captureStartUtc = "2026-12-25T08:00:0${seq.coerceIn(1, 9)}Z",
            originalTimezone = "Asia/Shanghai",
            captureStartElapsedMs = seq * 1000L,
            inputStart = 0L,
            inputEnd = 32_000L,
            coreStart = 0L,
            coreEnd = 32_000L,
            vadSha256 = SileroVad.SHA256,
            audioSha256 = AudioCache.sha256(audio),
            audioBytes = audio.size,
            quality = "normal",
        )

    @Test
    fun cleanupRemovesOnlyConfirmedProcessedClipsAndStrictlyPreservesUnsyncedPendingForeignAndQuarantine() {
        val dir = Files.createTempDirectory("mw-synced-cleanup-test").toFile()
        try {
            val deviceId = UUID.randomUUID().toString()
            val streamId = UUID.randomUUID().toString()
            val cache = AudioCache(directory = dir, key = testKey())
            val prefs = InMemorySharedPreferences()
            val ledger = ReceiptLedger(
                prefs = prefs,
                deviceIdProvider = { deviceId },
                allowsSourceCheck = { true },
                allowsBinaryCheck = { true },
                warmControls = {},
                onProcessedSupersede = { _, _ -> },
            )

            // Clip 1: Confirmed stored AND transcribed/processed on Desktop -> ELIGIBLE for safe cleanup!
            val audio1 = fakeOggBytes(1)
            val clip1 = buildClip(deviceId, streamId, 1L, audio1)
            cache.save(clip1, audio1)
            val ref1 = SourceRef(deviceId, 1L, streamId)
            val hash1 = "1".repeat(64)
            ledger.bind(ref1, hash1, localId = clip1.id)
            ledger.apply(SourceReceipt(hash1, ReceiptKind.StoredOnPrimary("rcpt-1"), ref1))
            ledger.apply(SourceReceipt(hash1, ReceiptKind.ProcessedAtMemorySeq(42L, "rcpt-1"), ref1))

            // Clip 2: Stored on Desktop, NOT YET transcribed (processedSeq == null) -> MUST BE PRESERVED!
            val audio2 = fakeOggBytes(2)
            val clip2 = buildClip(deviceId, streamId, 2L, audio2)
            cache.save(clip2, audio2)
            val ref2 = SourceRef(deviceId, 2L, streamId)
            val hash2 = "2".repeat(64)
            ledger.bind(ref2, hash2, localId = clip2.id)
            ledger.apply(SourceReceipt(hash2, ReceiptKind.StoredOnPrimary("rcpt-2"), ref2))

            // Clip 3: Offline unsynced (no storageReceipt, no processedSeq) -> MUST BE PRESERVED!
            val audio3 = fakeOggBytes(3)
            val clip3 = buildClip(deviceId, streamId, 3L, audio3)
            cache.save(clip3, audio3)
            val ref3 = SourceRef(deviceId, 3L, streamId)
            ledger.bind(ref3, "3".repeat(64), localId = clip3.id)

            // Clip 4: Foreign-origin clip from a prior PC (simulated via bindPrimary marking clip4 foreign) -> MUST BE PRESERVED!
            val audio4 = fakeOggBytes(4)
            val clip4 = buildClip(deviceId, streamId, 4L, audio4)
            cache.save(clip4, audio4)
            val ref4 = SourceRef(deviceId, 4L, streamId)
            val hash4 = "4".repeat(64)
            ledger.bind(ref4, hash4, localId = clip4.id)
            // Mark clip4 foreign by binding a new primary while clip4 is present, then re-confirm clip1 on new primary
            ledger.bindPrimary(
                primary = "primary-new",
                previousPairedPrimary = "primary-old",
                presentClips = { listOf(clip4.id) },
                approvedPairing = true,
            )
            // Re-apply receipts to clip1 & clip2 on the active primary (bindPrimary reset them as expected!)
            ledger.apply(SourceReceipt(hash1, ReceiptKind.StoredOnPrimary("rcpt-1-new"), ref1))
            ledger.apply(SourceReceipt(hash1, ReceiptKind.ProcessedAtMemorySeq(88L, "rcpt-1-new"), ref1))
            ledger.apply(SourceReceipt(hash2, ReceiptKind.StoredOnPrimary("rcpt-2-new"), ref2))

            // Quarantined corrupt file & in-progress .new file -> MUST BE PRESERVED!
            val qFile = File(cache.quarantineDirectory().apply { mkdirs() }, "bad-clip.mwc.corrupt").apply {
                writeText("quarantined-evidence")
            }
            val tmpNew = File(dir, "${UUID.randomUUID()}.new").apply {
                writeText("in-flight-write")
            }

            val statsBefore = SyncedAudioCleanup.inspect(cache, ledger)
            assertEquals(4, statsBefore.totalClips)
            assertEquals(1, statsBefore.cleanableSyncedClips)
            assertEquals(3, statsBefore.preservedUnsyncedClips)
            assertEquals(1, statsBefore.quarantinedFiles)
            assertTrue(statsBefore.cleanableSyncedBytes > 0L)

            // Run safe cleanup
            val result = SyncedAudioCleanup.cleanupConfirmedSynced(cache, ledger)
            assertEquals(1, result.removedClips)
            assertTrue(result.freedBytes > 0L)
            assertEquals(3, result.remainingClips)

            // Clip 1 file removed; Clips 2, 3, 4 intact and readable!
            assertFalse("Confirmed processed clip1 must be removed", File(dir, "${clip1.id}.mwc").exists())
            assertTrue("Storage-only clip2 must be preserved", File(dir, "${clip2.id}.mwc").exists())
            assertTrue("Offline unsynced clip3 must be preserved", File(dir, "${clip3.id}.mwc").exists())
            assertTrue("Foreign-origin clip4 must be preserved", File(dir, "${clip4.id}.mwc").exists())
            assertTrue("Quarantined file must never be touched", qFile.exists())
            assertTrue("In-flight .new file must never be touched", tmpNew.exists())

            // ReceiptLedger row for clip1 MUST remain intact so Timeline still displays `电脑已整理`!
            val preservedReceipt = ledger.current(ref1)
            assertNotNull(preservedReceipt)
            assertEquals(88L, preservedReceipt!!.processedSeq)

            // Second inspection sees 0 cleanable clips left
            val statsAfter = SyncedAudioCleanup.inspect(cache, ledger)
            assertEquals(3, statsAfter.totalClips)
            assertEquals(0, statsAfter.cleanableSyncedClips)
            assertEquals(3, statsAfter.preservedUnsyncedClips)
        } finally {
            dir.deleteRecursively()
        }
    }
}
