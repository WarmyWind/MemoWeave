package memoweave

import android.Manifest
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.os.Bundle
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.cache.AudioCache
import memoweave.cache.CachedAudio
import memoweave.capture.CaptureState
import memoweave.capture.OpusEncoder
import memoweave.capture.SileroVad
import memoweave.contracts.Epochs
import memoweave.contracts.SourceRef
import memoweave.sync.ManifestCodec
import memoweave.sync.PhoneControls
import memoweave.sync.PhoneIds
import memoweave.sync.ReceiptLedger
import memoweave.syncwire.ControlVersion
import memoweave.syncwire.DevicePurge
import memoweave.syncwire.PurgeScope
import memoweave.syncwire.ReceiptKind
import memoweave.syncwire.SourceReceipt
import memoweave.syncwire.SyncBody
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class VersionedInstallTest {
    @Serializable
    private data class Fixture(
        val kept: CachedAudio,
        val deleted: CachedAudio,
        val ciphertextSha256: String,
        val storageReceipt: String,
        val control: ControlVersion,
        val purgeId: String,
    )

    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext
    private val marker get() = File(context.noBackupFilesDir, "versioned-install-fixture.json")

    @Before fun onlyIsolatedReleaseInstall() {
        assumeTrue(context.packageName == "org.memoweave.app.upgradelab")
        assertEquals(0, context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE)
    }

    @Test fun seedVersionOne() {
        assertEquals(1L, installedVersion())
        assertFalse(marker.exists())
        val cache = AudioCache(context)
        assertEquals(0, cache.committedCount())
        val raw = instrumentation.context.assets.open("public/public-04.pcm").use { it.readBytes() }
        val samples = try {
            val buffer = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
            ShortArray(raw.size / 2) { buffer.short }
        } finally {
            raw.fill(0)
        }
        val audio = try { OpusEncoder(context).encode(samples) } finally { samples.fill(0) }
        val ledger = ReceiptLedger(context)
        val stream = UUID.randomUUID().toString()
        val kept = record(stream, 1, samples.size.toLong(), audio)
        val deleted = record(stream, 2, samples.size.toLong(), audio)
        try {
            for (record in listOf(kept, deleted)) {
                cache.save(record, audio)
                ledger.bind(source(record), record.audioSha256, localId = record.id)
            }
        } finally {
            audio.fill(0)
        }
        val storage = UUID.randomUUID().toString()
        ledger.apply(SourceReceipt(kept.audioSha256, ReceiptKind.StoredOnPrimary(storage), source(kept)))
        val previous = PhoneControls.current(context).version
        val control = ControlVersion(Epochs(previous.epochs.deletion + 1, previous.epochs.policy), previous.version + 1)
        val purge = DevicePurge(UUID.randomUUID().toString(), PurgeScope.ALL_ARTIFACTS, listOf(source(deleted)))
        val snapshot = SyncBody.ControlSnapshot(control, listOf(purge), emptyList())
        PhoneControls.apply(context, snapshot, ManifestCodec.snapshotHash(snapshot), null) { operation ->
            assertEquals(1, cache.purge(operation.sources))
            ledger.purge(operation.sources)
        }
        marker.writeText(Json.encodeToString(Fixture(kept, deleted, ciphertextHash(kept), storage, control, purge.operation_id)))
        verifyPreservedData()
    }

    @Test fun verifyPreservedData() {
        val fixture = Json.decodeFromString<Fixture>(marker.readText())
        val cache = AudioCache(context)
        assertEquals(0, cache.recover())
        assertEquals(listOf(fixture.kept), cache.list())
        cache.read(fixture.kept.id).use { payload ->
            assertEquals(fixture.kept.audioSha256, AudioCache.sha256(payload.audio))
        }
        assertEquals(fixture.ciphertextSha256, ciphertextHash(fixture.kept))
        assertFalse(PhoneControls.allowsSource(context, source(fixture.deleted)))
        assertFalse(PhoneControls.allowsBinary(context, source(fixture.deleted)))
        assertFalse(cache.committedIds().contains(fixture.deleted.id))
        assertEquals(fixture.control, PhoneControls.current(context).version)
        assertTrue(PhoneControls.current(context).completedPurges.contains(fixture.purgeId))
        val ledger = ReceiptLedger(context)
        assertEquals(fixture.storageReceipt, ledger.current(source(fixture.kept))?.storageReceipt)
        assertNull(ledger.current(source(fixture.deleted)))
        assertFalse(CaptureState.captureOpen.get())
        assertEquals(PackageManager.PERMISSION_DENIED, context.checkSelfPermission(Manifest.permission.RECORD_AUDIO))
        instrumentation.addResults(Bundle().apply {
            putString("upgrade_metrics", "version=${installedVersion()} retained=1 deleted=0 deletion_epoch=${fixture.control.epochs.deletion} ciphertext_unchanged=true receipt_unchanged=true microphone_granted=false")
        })
    }

    private fun installedVersion() = context.packageManager.getPackageInfo(context.packageName, 0).longVersionCode

    private fun source(record: CachedAudio) = SourceRef(record.deviceId, record.sequence, record.streamId)

    private fun ciphertextHash(record: CachedAudio) = AudioCache.sha256(File(context.noBackupFilesDir, "audio-cache/${record.id}.mwc").readBytes())

    private fun record(stream: String, sequence: Long, count: Long, audio: ByteArray) = CachedAudio(
        id = UUID.randomUUID().toString(), deviceId = PhoneIds.device(context), streamId = stream, sequence = sequence,
        bootId = PhoneIds.boot(context), captureStartUtc = "2026-11-01T01:00:00Z", originalTimezone = "Asia/Shanghai",
        captureStartElapsedMs = 1000, inputStart = 0, inputEnd = count, coreStart = 0, coreEnd = count,
        vadSha256 = SileroVad.SHA256, audioSha256 = AudioCache.sha256(audio), audioBytes = audio.size, quality = "normal",
    )
}
