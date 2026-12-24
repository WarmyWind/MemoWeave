package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import android.os.Bundle
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import memoweave.cache.AudioCache
import memoweave.cache.CachedAudio
import memoweave.capture.CaptureState
import memoweave.capture.OpusEncoder
import memoweave.capture.SileroVad
import memoweave.contracts.SourceRef
import memoweave.sync.NativeSyncClient
import memoweave.sync.PhoneControls
import memoweave.sync.PhoneIds
import memoweave.sync.ReceiptLedger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.time.Instant
import java.util.UUID
import javax.net.ssl.SSLHandshakeException

@RunWith(AndroidJUnit4::class)
class PrimaryHandoffSyncTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    private fun status(key: String, value: String) {
        instrumentation.sendStatus(2, Bundle().apply { putString(key, value) })
    }

    private fun await(message: String, timeoutMs: Long, condition: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + timeoutMs
        do {
            if (condition()) return
            SystemClock.sleep(200)
        } while (SystemClock.elapsedRealtime() < deadline)
        error(message)
    }

    private fun cachePublicClip(scope: Context, cache: AudioCache): SourceRef {
        val fixture = instrumentation.context.assets.open("public/public-04.pcm").use { it.readBytes() }
        val input = ByteBuffer.wrap(fixture).order(ByteOrder.LITTLE_ENDIAN)
        val samples = ShortArray(fixture.size / 2) { input.short }
        fixture.fill(0)
        val device = PhoneIds.device(scope)
        val stream = UUID.randomUUID().toString()
        try {
            val audio = OpusEncoder(scope).encode(samples)
            try {
                cache.save(CachedAudio(
                    id = UUID.randomUUID().toString(), deviceId = device, streamId = stream, sequence = 1,
                    bootId = PhoneIds.boot(scope), captureStartUtc = Instant.now().toString(), originalTimezone = "UTC",
                    captureStartElapsedMs = SystemClock.elapsedRealtime(), inputStart = 0, inputEnd = samples.size.toLong(),
                    coreStart = 0, coreEnd = samples.size.toLong(), vadSha256 = SileroVad.SHA256,
                    audioSha256 = AudioCache.sha256(audio), audioBytes = audio.size, quality = "normal",
                    captureControl = PhoneControls.current(scope).version,
                ), audio)
            } finally {
                audio.fill(0)
            }
        } finally {
            samples.fill(0)
        }
        return SourceRef(device, 1, stream)
    }

    @Test fun preservesPhoneIdentityAndRequiresNewPrimaryApproval() {
        val base = instrumentation.targetContext
        val id = requireNotNull(InstrumentationRegistry.getArguments().getString("primaryHandoffId"))
        check(UUID.fromString(id).toString() == id)
        val folder = File(base.cacheDir, "primary-handoff-$id")
        check(folder.mkdir())
        val preferences = linkedSetOf<String>()
        val scope = object : ContextWrapper(base) {
            override fun getApplicationContext(): Context = this
            override fun getNoBackupFilesDir(): File = folder
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences {
                val scoped = "${folder.name}-$name"
                preferences.add(scoped)
                return super.getSharedPreferences(scoped, mode)
            }
        }
        val originalCode = File(base.filesDir, "${folder.name}-original.json")
        val receivingCode = File(base.filesDir, "${folder.name}-receiving.json")
        try {
            val client = NativeSyncClient(scope)
            val phone = PhoneIds.device(scope)
            client.pair(originalCode.readText()) { status("old_phone_fingerprint", it) }
            val original = requireNotNull(client.paired())
            val originalPrimary = requireNotNull(original.primaryDeviceId)
            assertFalse(CaptureState.captureOpen.get())
            status("primary_handoff_stage", "paired_to_original")
            await("Original capture permission did not reach the paired test phone", 30_000) {
                client.refreshControls()
                PhoneControls.captureAllowed(scope)
            }
            assertFalse(CaptureState.captureOpen.get())
            val cache = AudioCache(scope)
            val ledger = ReceiptLedger(scope)
            val source = cachePublicClip(scope, cache)
            client.syncOnce()
            assertTrue(ledger.current(source)?.storageReceipt != null)
            assertEquals(1, cache.committedCount())
            status("original_primary_id", originalPrimary)

            await("The receiving primary did not publish a fresh pairing offer", 120_000) {
                receivingCode.isFile && receivingCode.length() > 100
            }
            val stale = runCatching { client.refreshControls() }.exceptionOrNull()
            assertTrue("Expected pinned TLS to reject the previous pairing", stale is SSLHandshakeException)
            assertEquals(original, client.paired())
            status("primary_handoff_stage", "previous_pair_rejected_by_tls")

            client.pair(receivingCode.readText()) { status("new_phone_fingerprint", it) }
            val receiving = requireNotNull(client.paired())
            val receivingPrimary = requireNotNull(receiving.primaryDeviceId)
            assertEquals(original.endpoint, receiving.endpoint)
            assertNotEquals(original.fingerprint, receiving.fingerprint)
            assertNotEquals(originalPrimary, receivingPrimary)
            assertEquals(phone, PhoneIds.device(scope))
            client.refreshControls()
            client.syncOnce()
            assertFalse(PhoneControls.captureAllowed(scope))
            assertFalse(CaptureState.captureOpen.get())
            assertEquals(1, cache.committedCount())
            assertEquals(source, ledger.current(source)?.source)
            assertEquals(null, ledger.current(source)?.storageReceipt)
            assertEquals(null, ledger.current(source)?.processedSeq)
            status("local_cache_retained", "1")
            status("receiving_primary_id", receivingPrimary)
            status("primary_handoff_stage", "new_primary_controls_received")
        } finally {
            originalCode.delete()
            receivingCode.delete()
            for (name in preferences) base.deleteSharedPreferences(name)
            check(folder.parentFile?.canonicalFile == base.cacheDir.canonicalFile)
            check(folder.name == "primary-handoff-$id")
            folder.deleteRecursively()
        }
    }
}
