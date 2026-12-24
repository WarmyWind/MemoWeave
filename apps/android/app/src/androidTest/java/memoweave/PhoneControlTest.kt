package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import memoweave.contracts.*
import memoweave.sync.*
import memoweave.syncwire.*
import memoweave.capture.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.time.Instant
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class PhoneControlTest {
    private val instrumentation=InstrumentationRegistry.getInstrumentation()
    private val context=instrumentation.targetContext
    @Test fun receiptOrderingWrongSourceHashAndTransportDoNotInventPrimaryProgress() {
        val device=PhoneIds.device(context);val prefix="receipt-test-${UUID.randomUUID()}-"
        val scoped=object:ContextWrapper(context){override fun getSharedPreferences(name:String,mode:Int):SharedPreferences=super.getSharedPreferences(prefix+name,mode)}
        val ledger=ReceiptLedger(scoped);val source=SourceRef(device,1,UUID.randomUUID().toString());val hash="a".repeat(64);ledger.bind(source,hash)
        repeat(100){assertNull(ledger.current(source)!!.storageReceipt);assertNull(ledger.current(source)!!.processedSeq)}
        val storage=UUID.randomUUID().toString()
        assertTrue(runCatching{ledger.apply(SourceReceipt(hash,ReceiptKind.ProcessedAtMemorySeq(10,storage),source))}.isFailure)
        assertTrue(runCatching{ledger.apply(SourceReceipt("b".repeat(64),ReceiptKind.StoredOnPrimary(storage),source))}.isFailure)
        ledger.apply(SourceReceipt(hash,ReceiptKind.StoredOnPrimary(storage),source));assertNull(ledger.current(source)!!.processedSeq)
        assertTrue(runCatching{ledger.apply(SourceReceipt(hash,ReceiptKind.ProcessedAtMemorySeq(10,UUID.randomUUID().toString()),source))}.isFailure)
        ledger.apply(SourceReceipt(hash,ReceiptKind.ProcessedAtMemorySeq(42,storage),source));ledger.apply(SourceReceipt(hash,ReceiptKind.ProcessedAtMemorySeq(12,storage),source))
        assertEquals(42L,ReceiptLedger(scoped).current(source)!!.processedSeq)
        instrumentation.addResults(android.os.Bundle().apply {putString("receipt_metrics","AND_RECEIPTS transport_without_ack=100 premature_primary=0 premature_processed=0 wrong_hash_denied=true wrong_receipt_denied=true reopened_seq=42")})
        scoped.getSharedPreferences("sync-receipts",Context.MODE_PRIVATE).edit().clear().commit()
    }
    @Test fun controlsAreMonotonicDoNotAutoStartAndBinaryOnlyDoesNotRevokeTextScope() {
        val prefix="control-test-${UUID.randomUUID()}-";val scoped=object:ContextWrapper(context){override fun getSharedPreferences(name:String,mode:Int):SharedPreferences=super.getSharedPreferences(prefix+name,mode)}
        val device=PhoneIds.device(context);val boot=PhoneIds.boot(context);val sourceId="phone-microphone:$device"
        val before=PhoneControls.current(scoped).version
        val active=SyncBody.ControlSnapshot(ControlVersion(Epochs(before.epochs.deletion,before.epochs.policy+1),before.version+1),emptyList(),listOf(SourceControl(TimeMark("UTC",0,Instant.now().plusSeconds(300).toString()),DesiredState.ACTIVE,sourceId)))
        val clock=ClockEstimate(0,1,SystemClock.elapsedRealtime(),boot);val hash=ManifestCodec.snapshotHash(active)
        val first=PhoneControls.apply(scoped,active,hash,clock){};assertFalse(CaptureState.captureOpen.get());assertTrue(PhoneControls.captureAllowed(scoped));assertTrue(first.positions.single().observed in listOf(ObservedState.PAUSED,ObservedState.STOPPED))
        val deadline=PhoneControls.current(scoped).activeUntilElapsedMs
        PhoneControls.apply(scoped,active,hash,clock){};assertTrue(PhoneControls.current(scoped).activeUntilElapsedMs!!<=deadline!!)
        assertTrue(runCatching{PhoneControls.apply(scoped,active.copy(control=before),hash,clock){}}.isFailure)
        val source=SourceRef(device,1,UUID.randomUUID().toString());val operation=DevicePurge(UUID.randomUUID().toString(),PurgeScope.BINARY_ONLY,listOf(source))
        val pause=SyncBody.ControlSnapshot(ControlVersion(Epochs(before.epochs.deletion+1,before.epochs.policy+2),before.version+2),listOf(operation),listOf(SourceControl(null,DesiredState.PAUSED,sourceId)))
        var calls=0;PhoneControls.apply(scoped,pause,ManifestCodec.snapshotHash(pause),clock){calls++;assertFalse(PhoneControls.allowsBinary(scoped,source));assertTrue(PhoneControls.allowsSource(scoped,source))}
        PhoneControls.apply(scoped,pause,ManifestCodec.snapshotHash(pause),clock){calls++};assertEquals(1,calls);assertFalse(PhoneControls.captureAllowed(scoped))
        instrumentation.addResults(android.os.Bundle().apply {putString("control_metrics","AND_CONTROLS stale_denied=true active_does_not_start=true repeated_snapshot_no_deadline_extension=true binary_only_keeps_source=true purge_replayed=0")})
        scoped.getSharedPreferences("remote-controls",Context.MODE_PRIVATE).edit().clear().commit()
    }

    @Test fun newPrimaryKeepsDeletionDenialsAndSeparatesWatermarksAndReceipts() {
        val prefix = "primary-control-test-${UUID.randomUUID()}-"
        val scope = object : ContextWrapper(context) {
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
                super.getSharedPreferences(prefix + name, mode)
        }
        val device = PhoneIds.device(scope)
        val oldPrimary = UUID.randomUUID().toString()
        val newPrimary = UUID.randomUUID().toString()
        val deleted = SourceRef(device, 1, UUID.randomUUID().toString())
        val binaryOnly = SourceRef(device, 2, UUID.randomUUID().toString())
        val retained = SourceRef(device, 3, UUID.randomUUID().toString())
        val localClip = UUID.randomUUID().toString()
        val unindexedClip = UUID.randomUUID().toString()
        val old = SyncBody.ControlSnapshot(ControlVersion(Epochs(7, 9), 16), listOf(
            DevicePurge(UUID.randomUUID().toString(), PurgeScope.ALL_ARTIFACTS, listOf(deleted)),
            DevicePurge(UUID.randomUUID().toString(), PurgeScope.BINARY_ONLY, listOf(binaryOnly)),
        ), emptyList())
        val oldHash = ManifestCodec.snapshotHash(old)
        val ledger = ReceiptLedger(scope)
        try {
            // Previously saved data has no binding key until its pinned peer reconnects.
            PhoneControls.apply(scope, old, oldHash, null) {}
            val hash = "c".repeat(64)
            val receipt = UUID.randomUUID().toString()
            ledger.bind(retained, hash, localId = localClip)
            ledger.apply(SourceReceipt(hash, ReceiptKind.StoredOnPrimary(receipt), retained))
            ledger.apply(SourceReceipt(hash, ReceiptKind.ProcessedAtMemorySeq(57, receipt), retained))
            PhoneControls.bindPrimary(scope, oldPrimary, oldPrimary, approvedPairing = false)
            ledger.bindPrimary(oldPrimary, oldPrimary) { error("No scan required for the same primary") }
            assertEquals(old.control, PhoneControls.current(scope).version)
            assertEquals(57L, ledger.current(retained)?.processedSeq)

            assertTrue(runCatching {
                PhoneControls.bindPrimary(scope, newPrimary, oldPrimary, approvedPairing = false)
            }.isFailure)
            PhoneControls.markPaired(scope)
            PhoneControls.bindPrimary(scope, newPrimary, oldPrimary, approvedPairing = true)
            ledger.bindPrimary(newPrimary, oldPrimary) { listOf(localClip, unindexedClip) }
            assertFalse(PhoneControls.captureAllowed(scope))
            assertFalse(PhoneControls.allowsSource(scope, deleted))
            assertTrue(PhoneControls.allowsSource(scope, binaryOnly))
            assertFalse(PhoneControls.allowsBinary(scope, binaryOnly))
            assertEquals(2, PhoneControls.current(scope).completedPurges.size)
            val after = requireNotNull(ledger.current(retained))
            assertNull(after.storageReceipt)
            assertNull(after.processedSeq)
            assertEquals(hash, after.manifestHash)
            assertEquals(setOf(localClip, unindexedClip), ledger.foreignLocalIds())

            assertTrue(runCatching { PhoneControls.apply(scope, old, oldHash, null, oldPrimary) {} }.isFailure)
            val new = SyncBody.ControlSnapshot(ControlVersion(Epochs(7, 2), 2), emptyList(), emptyList())
            PhoneControls.apply(scope, new, ManifestCodec.snapshotHash(new), null, newPrimary) {}
            assertEquals(new.control, PhoneControls.current(scope).version)
            assertEquals(old.control, PhoneControls.current(scope).previousPrimaries.getValue(oldPrimary).version)
            assertFalse(PhoneControls.allowsSource(scope, deleted))
            val state = scope.getSharedPreferences("remote-controls", Context.MODE_PRIVATE)
            assertFalse(requireNotNull(state.getString("state", null)).contains("primaryDeviceId"))
            assertTrue(requireNotNull(state.getString("primary-binding", null)).contains(oldPrimary))

            PhoneControls.bindPrimary(scope, oldPrimary, newPrimary, approvedPairing = true)
            val newClip = UUID.randomUUID().toString()
            ledger.bindPrimary(oldPrimary, newPrimary) { listOf(localClip, unindexedClip, newClip) }
            assertEquals(setOf(newClip), ledger.foreignLocalIds())
            // Explicit re-pair resets control baseline for oldPrimary while preserving all deletion denials.
            assertEquals(INITIAL_CONTROL_VERSION, PhoneControls.current(scope).version)
            assertNull(PhoneControls.current(scope).snapshotHash)
            assertFalse(PhoneControls.allowsSource(scope, deleted))
            assertFalse(PhoneControls.allowsBinary(scope, binaryOnly))
            // Fresh snapshot from re-paired primary succeeds, and subsequent non-pairing rollback is rejected.
            PhoneControls.apply(scope, old, oldHash, null, oldPrimary) {}
            PhoneControls.bindPrimary(scope, oldPrimary, oldPrimary, approvedPairing = false)
            val stale = old.copy(control = old.control.copy(version = 15))
            assertTrue(runCatching {
                PhoneControls.apply(scope, stale, ManifestCodec.snapshotHash(stale), null, oldPrimary) {}
            }.isFailure)
            assertEquals(oldHash, PhoneControls.current(scope).snapshotHash)
            assertFalse(PhoneControls.allowsBinary(scope, binaryOnly))
        } finally {
            context.deleteSharedPreferences(prefix + "remote-controls")
            context.deleteSharedPreferences(prefix + "sync-receipts")
        }
    }
}
