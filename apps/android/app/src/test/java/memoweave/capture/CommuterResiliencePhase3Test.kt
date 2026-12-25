package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CommuterResiliencePhase3Test {

    @Test
    fun proactiveVadBridgesMidSentenceBluetoothHandoffWithoutDroppingOpeningSpeech() {
        val tracker = ProactiveVadTracker()
        var pos = 0L

        // 1. User speaks 0.704s (22 x 512 = 11,264 samples < 14,400 minVoicedSamples) through BT earbuds.
        repeat(22) {
            assertNull(tracker.updateSegment(probability = 0.85f, frameStart = pos, samples = 512, unavailable = false, frameRms = 0.06f))
            pos += 512L
        }
        assertTrue("Tracker should be actively recording mid-sentence", tracker.active)

        // 2. BT earbuds disconnect mid-sentence -> 256ms route handoff gap (8 x 512 = 4,096 samples) to phone mic.
        //    Unlike unavailable=true (which calls finish()+reset() and PERMANENTLY drops <0.9s speech!),
        //    onRouteHandoff preserves active utterance state and buffered PCM!
        repeat(8) {
            assertNull(tracker.onRouteHandoff(frameStart = pos, samples = 512))
            pos += 512L
        }
        assertTrue("Active utterance MUST survive transient 256ms BT->builtin mic handoff", tracker.active)

        // 3. User finishes the sentence on phone built-in mic (+0.512s = 16 x 512 = 8,192 voiced samples).
        repeat(16) {
            assertNull(tracker.updateSegment(probability = 0.82f, frameStart = pos, samples = 512, unavailable = false, frameRms = 0.05f))
            pos += 512L
        }
        assertTrue(tracker.active)

        // 4. Natural 1.0s silence hangover flushes ONE continuous segment preserving pre-disconnect opening syllables!
        var emitted = null as memoweave.speech.AudioSegment?
        repeat(35) {
            if (emitted == null) {
                emitted = tracker.updateSegment(probability = 0.05f, frameStart = pos, samples = 512, unavailable = false, frameRms = 0.002f)
                pos += 512L
            }
        }
        assertNotNull("Combined pre-disconnect + post-disconnect utterance MUST be emitted intact", emitted)
        assertEquals("Original pre-disconnect sentence start must be preserved", 0L, emitted!!.coreStart)
        assertEquals("Core end must cover continuation after fallback to phone mic", (22L + 8L + 16L) * 512L, emitted!!.coreEnd)
        assertFalse(emitted!!.forced)
    }

    @Test
    fun proactiveVadFlushesPreDisconnectSpeechIfSpeakerStopsDuringRouteHandoff() {
        val tracker = ProactiveVadTracker()
        var pos = 0L

        // User speaks 1.5s (48 x 512 = 24,576 samples >= 14,400 minVoicedSamples) before earbuds drop.
        repeat(48) {
            assertNull(tracker.updateSegment(probability = 0.88f, frameStart = pos, samples = 512, unavailable = false, frameRms = 0.06f))
            pos += 512L
        }
        assertTrue(tracker.active)

        // 256ms route handoff gap
        repeat(8) {
            assertNull(tracker.onRouteHandoff(frameStart = pos, samples = 512))
            pos += 512L
        }
        assertTrue(tracker.active)

        // Speaker finished talking right as earbuds disconnected; remaining hangover flushes all 1.5s cleanly!
        var emitted = null as memoweave.speech.AudioSegment?
        repeat(30) {
            if (emitted == null) {
                emitted = tracker.updateSegment(probability = 0.02f, frameStart = pos, samples = 512, unavailable = false, frameRms = 0.001f)
                pos += 512L
            }
        }
        assertNotNull("Pre-disconnect 1.5s speech must flush cleanly after hangover", emitted)
        assertEquals(0L, emitted!!.coreStart)
        assertEquals(48L * 512L, emitted!!.coreEnd)
        assertFalse(tracker.active)
    }

    @Test
    fun silentRouteDisconnectDetectorTripsOnceOnStuckZeroPcmAndSharesBoundedBudget() {
        val detector = SilentRouteDisconnectDetector()
        val tracker = AudioReadRecoveryTracker(maxRecoveriesInWindow = 2, windowMs = 15_000L)

        // 1. Unarmed detector NEVER trips on quiet-room zero frames.
        repeat(60) { i ->
            assertFalse(detector.observeFrame(peakAbs = 0, sampleCount = 512, nowMs = i * 32L))
        }

        // 2. Armed on external BT disconnect, live audio immediately disarms without false hot-swap.
        detector.armOnExternalDisconnect(nowMs = 10_000L)
        assertTrue(detector.isArmed)
        assertFalse(detector.observeFrame(peakAbs = 0, sampleCount = 512, nowMs = 10_032L))
        assertFalse(detector.observeFrame(peakAbs = 420, sampleCount = 512, nowMs = 10_064L))
        assertFalse("Live audio must disarm silent-route detector immediately", detector.isArmed)

        // 3. Armed on stuck BT SCO teardown delivering 20 consecutive all-zero frames (~640ms) -> trips ONCE!
        //    (640ms detection + ~220ms hot-swap = ~860ms < 1000ms VAD hangover, preserving mid-sentence speech!)
        detector.armOnExternalDisconnect(nowMs = 20_000L)
        var tripped = false
        for (i in 1..20) {
            val hit = detector.observeFrame(peakAbs = 0, sampleCount = 512, nowMs = 20_000L + i * 32L)
            if (i < 20) assertFalse("Should not trip before 640ms threshold (frame $i)", hit)
            if (i == 20) tripped = hit
        }
        assertTrue("Detector must trip at 640ms of stuck all-zero PCM post-disconnect", tripped)
        assertFalse("Detector must disarm after tripping", detector.isArmed)

        // 4. Shares AudioReadRecoveryTracker budget strictly (2 recoveries allowed, 3rd stops cleanly).
        assertEquals(AudioReadFailureAction.RECOVER_HOT_SWAP, tracker.requestExternalRouteRecovery(21_000L))
        assertEquals(AudioReadFailureAction.RECOVER_HOT_SWAP, tracker.requestExternalRouteRecovery(22_000L))
        assertEquals(AudioReadFailureAction.STOP_UNAVAILABLE, tracker.requestExternalRouteRecovery(23_000L))

        // 5. Armed detector expires cleanly after 5s observation window if quiet frames arrive later.
        detector.armOnExternalDisconnect(nowMs = 30_000L)
        assertFalse(detector.observeFrame(peakAbs = 0, sampleCount = 512, nowMs = 36_000L))
        assertFalse(detector.isArmed)

        // 6. AudioInputRoutingPolicy sets externalDisconnected=true ONLY on actual external disconnect,
        //    never on BT permission denial when already on BUILTIN_MIC!
        val builtin = AudioInputDeviceDescriptor(id = 1, kind = AudioInputKind.BUILTIN_MIC, displayName = "Built-in")
        val bt = AudioInputDeviceDescriptor(id = 2, kind = AudioInputKind.BLUETOOTH_SCO, displayName = "Buds", isCommunicationCapable = true)
        val permDenied = AudioInputRoutingPolicy.selectRoute(
            preference = AudioInputPreference.AUTO_PREFER_BLUETOOTH,
            candidates = listOf(builtin, bt),
            bluetoothPermissionGranted = false,
            previousActiveDeviceId = builtin.id,
            previousActiveKind = AudioInputKind.BUILTIN_MIC,
        )
        assertNotNull(permDenied.fallbackNotice)
        assertFalse("BT permission denial must NOT set externalDisconnected", permDenied.externalDisconnected)

        val actualDrop = AudioInputRoutingPolicy.selectRoute(
            preference = AudioInputPreference.AUTO_PREFER_BLUETOOTH,
            candidates = listOf(builtin),
            bluetoothPermissionGranted = true,
            previousActiveDeviceId = bt.id,
            previousActiveKind = AudioInputKind.BLUETOOTH_SCO,
        )
        assertNotNull(actualDrop.fallbackNotice)
        assertTrue("Actual BT disconnect MUST set externalDisconnected=true", actualDrop.externalDisconnected)
    }

    @Test
    fun captureWakeLockPolicyHoldsDuringActiveCaptureAndReleasesOnScheduleSleepOrStop() {
        assertTrue(CaptureWakeLockPolicy.shouldHoldWakeLock(running = true, proactive = false, scheduleActive = false))
        assertTrue(CaptureWakeLockPolicy.shouldHoldWakeLock(running = true, proactive = true, scheduleActive = true))
        assertFalse("Schedule sleep MUST release WakeLock for 0% sleep drain", CaptureWakeLockPolicy.shouldHoldWakeLock(running = true, proactive = true, scheduleActive = false))
        assertFalse(CaptureWakeLockPolicy.shouldHoldWakeLock(running = false, proactive = false, scheduleActive = true))
        assertFalse(CaptureWakeLockPolicy.shouldHoldWakeLock(running = false, proactive = true, scheduleActive = true))

        assertTrue(CaptureWakeLockPolicy.shouldRenewWakeLock(lastRenewElapsedMs = 0L, nowElapsedMs = 1_000L))
        assertFalse(CaptureWakeLockPolicy.shouldRenewWakeLock(lastRenewElapsedMs = 1_000L, nowElapsedMs = 1_000L + 60_000L))
        assertTrue(
            CaptureWakeLockPolicy.shouldRenewWakeLock(
                lastRenewElapsedMs = 1_000L,
                nowElapsedMs = 1_000L + CaptureWakeLockPolicy.WAKE_LOCK_RENEW_INTERVAL_MS,
            ),
        )
    }
}
