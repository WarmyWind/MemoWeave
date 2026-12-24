package memoweave.sync

import memoweave.capture.CapturePhase
import memoweave.contracts.Epochs
import memoweave.contracts.SourceRef
import memoweave.contracts.TimeMark
import memoweave.syncwire.ControlVersion
import memoweave.syncwire.DesiredState
import memoweave.syncwire.DevicePurge
import memoweave.syncwire.ObservedState
import memoweave.syncwire.PurgeScope
import memoweave.syncwire.SourceControl
import memoweave.syncwire.SyncBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class PhoneControlUpdateTest {
    private val sourceId = "phone-microphone:11111111-1111-4111-8111-111111111111"
    private val leaseUntil = TimeMark("UTC", 0, "2026-12-14T03:45:16Z")

    private fun activeSnapshot(version: Long, policy: Long, deletion: Long = 1L) =
        SyncBody.ControlSnapshot(
            control = ControlVersion(Epochs(deletion = deletion, policy = policy), version = version),
            purges = emptyList(),
            sources = listOf(SourceControl(leaseUntil, DesiredState.ACTIVE, sourceId)),
        )

    @Test
    fun desktopVersionAndPolicyBumpWhilePhoneRemainsActiveDoesNotStopCapture() {
        val v6 = activeSnapshot(version = 6, policy = 5, deletion = 1)
        val v6Hash = ManifestCodec.snapshotHash(v6)
        val previous = LocalControls(
            paired = true,
            version = v6.control,
            snapshotHash = v6Hash,
            desired = DesiredState.ACTIVE,
        )

        // Desktop toggles its own proactive VAD -> control version bumps v6 -> v7 AND policy epoch bumps 5 -> 6,
        // while this phone's source authorization & deletion epoch remain completely unchanged.
        val v7 = activeSnapshot(version = 7, policy = 6, deletion = 1)
        val v7Hash = ManifestCodec.snapshotHash(v7)

        assertTrue(
            "Unrelated desktop control/policy version bump must NOT stop active Android capture",
            PhoneControls.isControlUnchangedForCapture(previous, v7, v7Hash),
        )
    }

    @Test
    fun revokingPhoneAuthorizationOrBumpingDeletionEpochRequiresStop() {
        val v6 = activeSnapshot(version = 6, policy = 5, deletion = 1)
        val previous = LocalControls(
            paired = true,
            version = v6.control,
            snapshotHash = ManifestCodec.snapshotHash(v6),
            desired = DesiredState.ACTIVE,
        )

        val paused = SyncBody.ControlSnapshot(
            control = ControlVersion(Epochs(deletion = 1, policy = 6), version = 7),
            purges = emptyList(),
            sources = listOf(SourceControl(null, DesiredState.PAUSED, sourceId)),
        )
        assertFalse(
            "Revoking phone capture authorization must require stop",
            PhoneControls.isControlUnchangedForCapture(previous, paused, ManifestCodec.snapshotHash(paused)),
        )

        val deleted = activeSnapshot(version = 7, policy = 6, deletion = 2)
        assertFalse(
            "Deletion epoch bump must require stop",
            PhoneControls.isControlUnchangedForCapture(previous, deleted, ManifestCodec.snapshotHash(deleted)),
        )

        val purged = v6.copy(
            control = ControlVersion(Epochs(deletion = 1, policy = 6), version = 7),
            purges = listOf(
                DevicePurge(
                    operation_id = "op-1",
                    scope = PurgeScope.BINARY_ONLY,
                    sources = listOf(SourceRef("11111111-1111-4111-8111-111111111111", 1L, "stream-1")),
                ),
            ),
        )
        assertFalse(
            "Non-empty purges must require stop",
            PhoneControls.isControlUnchangedForCapture(previous, purged, ManifestCodec.snapshotHash(purged)),
        )
    }

    @Test
    fun receiptRevisionAndCountersAdvanceMonotonicallyOnReceiptUpdate() {
        val before = memoweave.capture.CaptureState.state.value
        memoweave.capture.CaptureState.update {
            it.copy(
                storedOnPrimary = it.storedOnPrimary + 1,
                receiptRevision = it.receiptRevision + 1L,
            )
        }
        val afterStored = memoweave.capture.CaptureState.state.value
        assertTrue(afterStored.storedOnPrimary == before.storedOnPrimary + 1)
        assertTrue(afterStored.receiptRevision == before.receiptRevision + 1L)

        memoweave.capture.CaptureState.update {
            it.copy(
                processedOnPrimary = it.processedOnPrimary + 1,
                receiptRevision = it.receiptRevision + 1L,
            )
        }
        val afterProcessed = memoweave.capture.CaptureState.state.value
        assertTrue(afterProcessed.processedOnPrimary == before.processedOnPrimary + 1)
        assertTrue(afterProcessed.receiptRevision == before.receiptRevision + 2L)
    }

    @Test
    fun resolveObservedStateMapsCapturePhasesAccurately() {
        // Active open microphone sessions (manual Recording/Quiet or Proactive Standby/AutoRecording)
        assertEquals(
            ObservedState.ACTIVE,
            PhoneControls.resolveObservedState(true, CapturePhase.Recording, DesiredState.ACTIVE),
        )
        assertEquals(
            ObservedState.ACTIVE,
            PhoneControls.resolveObservedState(true, CapturePhase.Quiet, DesiredState.ACTIVE),
        )
        assertEquals(
            ObservedState.ACTIVE,
            PhoneControls.resolveObservedState(true, CapturePhase.AutoRecording, DesiredState.ACTIVE),
        )
        assertEquals(
            ObservedState.ACTIVE,
            PhoneControls.resolveObservedState(true, CapturePhase.Standby, DesiredState.ACTIVE),
        )
        assertEquals(
            ObservedState.UNAVAILABLE,
            PhoneControls.resolveObservedState(true, CapturePhase.Unavailable, DesiredState.ACTIVE),
        )

        // Closed microphone sessions: Stopped -> STOPPED, Paused/Interrupted -> PAUSED, Unavailable -> UNAVAILABLE
        assertEquals(
            ObservedState.STOPPED,
            PhoneControls.resolveObservedState(false, CapturePhase.Stopped, DesiredState.ACTIVE),
        )
        assertEquals(
            ObservedState.PAUSED,
            PhoneControls.resolveObservedState(false, CapturePhase.Paused, DesiredState.ACTIVE),
        )
        assertEquals(
            ObservedState.PAUSED,
            PhoneControls.resolveObservedState(false, CapturePhase.Interrupted, DesiredState.ACTIVE),
        )
        assertEquals(
            ObservedState.UNAVAILABLE,
            PhoneControls.resolveObservedState(false, CapturePhase.Unavailable, DesiredState.ACTIVE),
        )
        // Remote emergency stop always reports STOPPED once microphone is closed
        assertEquals(
            ObservedState.STOPPED,
            PhoneControls.resolveObservedState(false, CapturePhase.Paused, DesiredState.STOPPED),
        )
        assertEquals(
            ObservedState.PAUSED,
            PhoneControls.resolveObservedState(false, CapturePhase.Unavailable, DesiredState.PAUSED),
        )
    }

    @Test
    fun evaluateCaptureAllowedRespectsActiveLeasePausedSnapshotAndExpiry() {
        val boot = "boot-1"
        val active = LocalControls(
            paired = true,
            snapshotHash = "hash-1",
            desired = DesiredState.ACTIVE,
            bootId = boot,
            activeUntilElapsedMs = 50_000L,
        )
        assertTrue(PhoneControls.evaluateCaptureAllowed(active, boot, nowElapsedMs = 10_000L))
        assertFalse(
            "Expired lease must immediately disallow capture",
            PhoneControls.evaluateCaptureAllowed(active, boot, nowElapsedMs = 50_000L),
        )
        assertFalse(
            "Different boot ID must require fresh lease",
            PhoneControls.evaluateCaptureAllowed(active, "boot-2", nowElapsedMs = 10_000L),
        )
        val pausedByDesktop = active.copy(desired = DesiredState.PAUSED, activeUntilElapsedMs = null)
        assertFalse(
            "Desktop PAUSED control snapshot must immediately disallow capture",
            PhoneControls.evaluateCaptureAllowed(pausedByDesktop, boot, nowElapsedMs = 10_000L),
        )
        val unpaired = LocalControls(paired = false, desired = DesiredState.PAUSED, activeUntilElapsedMs = null)
        assertTrue(PhoneControls.evaluateCaptureAllowed(unpaired, boot, nowElapsedMs = 10_000L))
    }

    @Test
    fun persistentDesktopGrantSurvivesMultiDayOfflineAndPhoneRebootUntilRevoked() {
        val nowEpoch = 1_800_000_000_000L
        val oneYearLater = nowEpoch + 365L * 24L * 60L * 60L * 1000L
        val persistent = LocalControls(
            paired = true,
            snapshotHash = "hash-persistent",
            desired = DesiredState.ACTIVE,
            bootId = "boot-1",
            activeUntilElapsedMs = 365L * 24L * 60L * 60L * 1000L,
            activeUntilEpochMs = oneYearLater,
            persistentGrant = true,
        )
        // Hours/days offline on the same boot: NO 60-minute or 24-hour cutoff!
        assertTrue(
            PhoneControls.evaluateCaptureAllowed(
                persistent,
                currentBootId = "boot-1",
                nowElapsedMs = 48L * 60L * 60L * 1000L,
                nowEpochMs = nowEpoch + 48L * 60L * 60L * 1000L,
            ),
        )
        // Phone rebooted offline while away from LAN -> persistent grant remains active!
        assertTrue(
            PhoneControls.evaluateCaptureAllowed(
                persistent,
                currentBootId = "boot-2",
                nowElapsedMs = 5_000L,
                nowEpochMs = nowEpoch + 72L * 60L * 60L * 1000L,
            ),
        )
        // Explicit Desktop revocation immediately disables capture
        val revoked = persistent.copy(desired = DesiredState.PAUSED, activeUntilElapsedMs = null, activeUntilEpochMs = null, persistentGrant = false)
        assertFalse(PhoneControls.evaluateCaptureAllowed(revoked, "boot-2", 5_000L, nowEpoch))
    }

    @Test
    fun controlStateChangeNotifiesBothGrantAndPauseRevokeReactively() {
        val originalStatus = memoweave.capture.CaptureState.state.value
        try {
            memoweave.capture.CaptureState.update {
                it.copy(phase = CapturePhase.Unavailable, reason = "电脑尚未授权手机采集，请授权后重试")
            }
            val controlSeqBefore = memoweave.capture.CaptureState.controlStateSeq.value
            val grantSeqBefore = memoweave.capture.CaptureState.authGrantSeq.value

            // 1. Desktop grants capture authorization -> advances BOTH controlStateSeq & authGrantSeq, clears warning
            memoweave.capture.CaptureState.notifyControlStateChanged(captureAllowed = true)
            assertEquals(controlSeqBefore + 1L, memoweave.capture.CaptureState.controlStateSeq.value)
            assertEquals(grantSeqBefore + 1L, memoweave.capture.CaptureState.authGrantSeq.value)
            assertEquals(CapturePhase.Stopped, memoweave.capture.CaptureState.state.value.phase)
            assertTrue(memoweave.capture.CaptureState.state.value.reason.contains("授权"))

            // 2. Desktop pauses/revokes capture authorization -> advances controlStateSeq WITHOUT spurious authGrantSeq bump,
            // and replaces stale "电脑已授权" reason so UI immediately flips Green -> Amber!
            memoweave.capture.CaptureState.notifyControlStateChanged(captureAllowed = false)
            assertEquals(controlSeqBefore + 2L, memoweave.capture.CaptureState.controlStateSeq.value)
            assertEquals(grantSeqBefore + 1L, memoweave.capture.CaptureState.authGrantSeq.value)
            assertTrue(memoweave.capture.CaptureState.state.value.reason.contains("尚未授权"))
        } finally {
            memoweave.capture.CaptureState.update { originalStatus }
        }
    }

    @Test
    fun explicitRepairingSamePrimaryResetsBaselineAndAcceptsFreshV1Snapshot() {
        val device = "11111111-1111-4111-8111-111111111111"
        val boot = "boot-r42-01"
        val primaryA = "2cbcb4d4-0757-4a61-a685-7be7b798484c"
        val primaryB = "99999999-9999-4999-8999-999999999999"
        val deletedSource = SourceRef(device, 1L, "stream-deleted")
        val nowElapsed = 20_000L
        val clock = ClockEstimate(offsetMs = 0L, uncertaintyMs = 10L, measuredElapsedMs = nowElapsed, bootId = boot)

        fun applyToState(
            current: LocalControls,
            snapshot: SyncBody.ControlSnapshot,
            primary: String?,
        ): PhoneControls.AppliedSnapshotResult = PhoneControls.applySnapshot(
            previous = current,
            snapshot = snapshot,
            canonicalHash = ManifestCodec.snapshotHash(snapshot),
            clock = clock,
            primary = primary,
            device = device,
            boot = boot,
            nowElapsedMs = nowElapsed,
            nowEpochMs = 1_790_000_000_000L,
            captureOpen = { false },
            capturePhase = { CapturePhase.Stopped },
            saveState = { _, _ -> },
            stopCapture = { null },
            purge = { },
            onControlChanged = { },
        )

        // 1. Initial explicit pairing to primary A and advancing to v3 (with deletion purge)
        val initialBind = PhoneControls.transitionPrimaryBinding(
            previous = LocalControls(),
            primary = primaryA,
            previousPairedPrimary = null,
            approvedPairing = true,
        )
        assertTrue(initialBind.persist)
        assertEquals(primaryA, initialBind.state.primaryDeviceId)
        assertEquals(INITIAL_CONTROL_VERSION, initialBind.state.version)
        assertNull(initialBind.state.snapshotHash)

        val v3 = activeSnapshot(version = 3, policy = 4, deletion = 2).copy(
            purges = listOf(DevicePurge("purge-op-1", PurgeScope.ALL_ARTIFACTS, listOf(deletedSource))),
        )
        val appliedV3 = applyToState(initialBind.state, v3, primaryA)
        assertEquals(3L, appliedV3.state.version.version)
        assertEquals(ManifestCodec.snapshotHash(v3), appliedV3.state.snapshotHash)
        assertTrue(deletedSource in appliedV3.state.denied)
        assertTrue("purge-op-1" in appliedV3.state.completedPurges)

        // 2. Normal reconnect (approvedPairing = false) keeps strict rollback protection & primary lock
        val normalReconnect = PhoneControls.transitionPrimaryBinding(
            previous = appliedV3.state,
            primary = primaryA,
            previousPairedPrimary = primaryA,
            approvedPairing = false,
        )
        assertFalse(normalReconnect.persist)
        assertEquals(3L, normalReconnect.state.version.version)
        assertEquals(appliedV3.state.snapshotHash, normalReconnect.state.snapshotHash)

        val freshV1 = activeSnapshot(version = 1, policy = 1, deletion = 1)
        try {
            applyToState(normalReconnect.state, freshV1, primaryA)
            fail("Non-pairing reconnect must reject rollback from v3 to v1")
        } catch (_: IllegalArgumentException) {
            // expected
        }
        try {
            PhoneControls.transitionPrimaryBinding(appliedV3.state, primaryB, primaryA, approvedPairing = false)
            fail("Non-pairing reconnect must reject switching to a different primary")
        } catch (_: IllegalArgumentException) {
            // expected
        }

        // 3. Explicit user re-pairing (approvedPairing = true) to SAME primary A (reinstalled/restored Desktop)
        val repairedA = PhoneControls.transitionPrimaryBinding(
            previous = appliedV3.state,
            primary = primaryA,
            previousPairedPrimary = primaryA,
            approvedPairing = true,
        )
        assertTrue("Explicit re-pair must persist clean baseline immediately", repairedA.persist)
        assertTrue(repairedA.restrictFirst)
        assertTrue(repairedA.notifyControlReset)
        assertEquals(primaryA, repairedA.state.primaryDeviceId)
        assertEquals(INITIAL_CONTROL_VERSION, repairedA.state.version)
        assertNull(repairedA.state.snapshotHash)
        assertEquals(DesiredState.PAUSED, repairedA.state.desired)
        assertFalse(primaryA in repairedA.state.previousPrimaries)
        assertTrue("Deletion denials must survive explicit re-pair", deletedSource in repairedA.state.denied)
        assertTrue("Completed purges must survive explicit re-pair", "purge-op-1" in repairedA.state.completedPurges)

        // 4. Applying fresh Desktop v1 snapshot now SUCCEEDS and produces a valid ControlApplied ACK
        val appliedFreshV1 = applyToState(repairedA.state, freshV1, primaryA)
        assertEquals(freshV1.control, appliedFreshV1.ack.control)
        assertEquals(boot, appliedFreshV1.ack.boot_id)
        assertEquals(sourceId, appliedFreshV1.ack.positions.single().source_id)
        assertNotNull(appliedFreshV1.state.snapshotHash)
        assertEquals(ManifestCodec.snapshotHash(freshV1), appliedFreshV1.state.snapshotHash)

        // 5. After re-pair baseline is established, strict hash mismatch check is active again
        val mutatedV1 = freshV1.copy(sources = listOf(SourceControl(null, DesiredState.PAUSED, sourceId)))
        try {
            applyToState(appliedFreshV1.state, mutatedV1, primaryA)
            fail("Different snapshot hash at same v1 without re-pair must be rejected")
        } catch (_: IllegalArgumentException) {
            // expected
        }
    }

    @Test
    fun explicitRepairingAfterSwitchingAToBToAClearsStaleWatermarkAndAcceptsFreshV1() {
        val device = "11111111-1111-4111-8111-111111111111"
        val boot = "boot-r42-switch"
        val primaryA = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        val primaryB = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
        val binaryOnlySource = SourceRef(device, 2L, "stream-bin")
        val nowElapsed = 30_000L
        val clock = ClockEstimate(offsetMs = 0L, uncertaintyMs = 10L, measuredElapsedMs = nowElapsed, bootId = boot)

        fun applyToState(
            current: LocalControls,
            snapshot: SyncBody.ControlSnapshot,
            primary: String,
        ): PhoneControls.AppliedSnapshotResult = PhoneControls.applySnapshot(
            previous = current,
            snapshot = snapshot,
            canonicalHash = ManifestCodec.snapshotHash(snapshot),
            clock = clock,
            primary = primary,
            device = device,
            boot = boot,
            nowElapsedMs = nowElapsed,
            nowEpochMs = 1_790_000_000_000L,
            captureOpen = { false },
            capturePhase = { CapturePhase.Stopped },
            saveState = { _, _ -> },
            stopCapture = { null },
            purge = { },
            onControlChanged = { },
        )

        // A reaches v3
        val bindA = PhoneControls.transitionPrimaryBinding(LocalControls(), primaryA, null, approvedPairing = true)
        val snapA3 = activeSnapshot(version = 3, policy = 3, deletion = 2).copy(
            purges = listOf(DevicePurge("purge-bin-1", PurgeScope.BINARY_ONLY, listOf(binaryOnlySource))),
        )
        val stateA3 = applyToState(bindA.state, snapA3, primaryA).state
        assertEquals(3L, stateA3.version.version)

        // Switch explicitly A -> B and apply B v1
        val bindB = PhoneControls.transitionPrimaryBinding(stateA3, primaryB, primaryA, approvedPairing = true)
        assertEquals(primaryB, bindB.state.primaryDeviceId)
        assertEquals(3L, bindB.state.previousPrimaries.getValue(primaryA).version.version)
        assertNull(bindB.state.snapshotHash)
        val snapB1 = activeSnapshot(version = 1, policy = 1, deletion = 1)
        val stateB1 = applyToState(bindB.state, snapB1, primaryB).state
        assertEquals(1L, stateB1.version.version)

        // Explicitly re-pair back B -> A (fresh/reset A starting at v1)
        val repairA = PhoneControls.transitionPrimaryBinding(stateB1, primaryA, primaryB, approvedPairing = true)
        assertEquals(primaryA, repairA.state.primaryDeviceId)
        assertFalse("Stale watermark for primary A must be cleared on explicit re-pair", primaryA in repairA.state.previousPrimaries)
        assertEquals(1L, repairA.state.previousPrimaries.getValue(primaryB).version.version)
        assertEquals(INITIAL_CONTROL_VERSION, repairA.state.version)
        assertNull(repairA.state.snapshotHash)
        assertTrue("Binary denial from A must remain enforced", binaryOnlySource in repairA.state.binaryDenied)

        val freshA1 = activeSnapshot(version = 1, policy = 1, deletion = 1)
        val appliedA1 = applyToState(repairA.state, freshA1, primaryA)
        assertEquals(1L, appliedA1.ack.control.version)
        assertEquals(ManifestCodec.snapshotHash(freshA1), appliedA1.state.snapshotHash)
        assertTrue(binaryOnlySource in appliedA1.state.binaryDenied)
    }
}
