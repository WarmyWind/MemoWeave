package memoweave.capture

import android.media.AudioRecord
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AudioResilienceWave1Test {

    @Test
    fun proactiveVadOnsetEnergyGatePreventsPhantomUiActivationOnLowAmplitudeFanHum() {
        val tracker = ProactiveVadTracker()
        tracker.applySensitivity(AudioSensitivityPreset.BALANCED, AudioSensitivityPreset.BALANCED.absMinRms)

        var pos = 16_000L
        var everActivated = false
        // Feed 40 frames of steady low-amplitude hum (RMS 0.004 < 0.012 * 0.72) even with high VAD prob
        repeat(40) {
            tracker.updateSegment(0.85f, pos, 512, unavailable = false, frameRms = 0.004f)
            if (tracker.active) everActivated = true
            pos += 512
        }
        assertFalse("Low-amplitude fan hum must never flicker active=true UI state", everActivated)

        // Genuine speech immediately activates & completes cleanly
        repeat(34) {
            tracker.updateSegment(0.80f, pos, 512, unavailable = false, frameRms = 0.05f)
            pos += 512
        }
        assertTrue(tracker.active)
        var emitted: memoweave.speech.AudioSegment? = null
        repeat(36) {
            tracker.updateSegment(0.02f, pos, 512, unavailable = false, frameRms = 0.002f)?.let { emitted = it }
            pos += 512
        }
        assertNotNull(emitted)
        assertEquals(12_800L, emitted!!.coreStart - emitted!!.inputStart)
    }

    @Test
    fun proactiveVadSmoothlyRampsSensitivityChangesMidUtteranceWithoutAbruptJumps() {
        val tracker = ProactiveVadTracker()
        tracker.applySensitivity(AudioSensitivityPreset.QUIET_STUDY, AudioSensitivityPreset.QUIET_STUDY.absMinRms)
        assertEquals(0.36f, tracker.currentOnsetThreshold, 1e-4f)
        assertEquals(0.22f, tracker.currentContinuationThreshold, 1e-4f)
        assertEquals(0.007f, tracker.currentMinSpeechRms, 1e-4f)

        // Start active speech in QUIET_STUDY
        var pos = 16_000L
        repeat(4) {
            tracker.updateSegment(0.75f, pos, 512, unavailable = false, frameRms = 0.025f)
            pos += 512
        }
        assertTrue(tracker.active)

        // User switches preset to NOISY_OFFICE (target RMS 0.060) mid-utterance -> ramps gradually!
        tracker.applySensitivity(AudioSensitivityPreset.NOISY_OFFICE, effectiveMinRms = 0.060f)
        assertTrue(
            "Mid-utterance RMS threshold should step smoothly (<= 0.012), was ${tracker.currentMinSpeechRms}",
            tracker.currentMinSpeechRms <= 0.007f + ProactiveVadTracker.MAX_ACTIVE_RMS_STEP + 1e-5f,
        )
        assertTrue(
            "Mid-utterance continuation threshold should ramp gently",
            tracker.currentContinuationThreshold < AudioSensitivityPreset.NOISY_OFFICE.vadContinuationThreshold,
        )
    }

    @Test
    fun audioInputRouterSkipsRedundantHardwareReapplyWhenActiveMicUnchanged() {
        val builtin = AudioInputDeviceDescriptor(1, AudioInputKind.BUILTIN_MIC, "Phone Mic", false)
        val btSco = AudioInputDeviceDescriptor(10, AudioInputKind.BLUETOOTH_SCO, "AirPods", true)
        val extraUsb = AudioInputDeviceDescriptor(20, AudioInputKind.USB_HEADSET, "USB Dock", true)

        val store = InMemoryAudioInputPreferenceStore()
        val controller = AudioInputRouterController(store)
        var applierInvocations = 0

        // Initial activation on Bluetooth SCO applies hardware route once
        controller.evaluate(
            candidates = listOf(builtin, btSco),
            bluetoothPermissionGranted = true,
            communicationApplier = { applierInvocations++; true },
            trackDisconnect = false,
        )
        assertEquals(1, applierInvocations)

        // Unrelated lower-priority USB dock plugs in while AirPods remain top priority -> 0 redundant HAL calls!
        controller.evaluate(
            candidates = listOf(builtin, btSco, extraUsb),
            bluetoothPermissionGranted = true,
            communicationApplier = { applierInvocations++; true },
            trackDisconnect = true,
        )
        assertEquals("Unrelated peripheral arrival must NOT trigger redundant HAL re-routing", 1, applierInvocations)

        // AirPods disconnect -> switches to USB dock and applies hardware route cleanly!
        val afterDrop = controller.evaluate(
            candidates = listOf(builtin, extraUsb),
            bluetoothPermissionGranted = true,
            communicationApplier = { applierInvocations++; true },
            trackDisconnect = true,
        )
        assertEquals(2, applierInvocations)
        assertEquals(AudioInputKind.USB_HEADSET, afterDrop.activeKind)
        assertNotNull(afterDrop.fallbackNotice)
    }

    @Test
    fun audioReadRecoveryTrackerToleratesBriefZeroGlitchesAndBoundsHotSwapBudget() {
        val tracker = AudioReadRecoveryTracker(
            maxRecoveriesInWindow = 2,
            windowMs = 15_000L,
            maxConsecutiveZeroReads = 3,
        )

        // 2 brief zero reads tolerated during BT SCO transition
        assertEquals(AudioReadFailureAction.CONTINUE_ZERO_GLITCH, tracker.evaluateReadResult(0, 1_000L))
        assertEquals(AudioReadFailureAction.CONTINUE_ZERO_GLITCH, tracker.evaluateReadResult(0, 1_050L))
        // Successful read resets consecutive zero counter
        tracker.recordSuccessfulRead()
        assertEquals(AudioReadFailureAction.CONTINUE_ZERO_GLITCH, tracker.evaluateReadResult(0, 1_100L))
        assertEquals(AudioReadFailureAction.CONTINUE_ZERO_GLITCH, tracker.evaluateReadResult(0, 1_150L))

        // 3rd consecutive zero read triggers hot-swap recovery #1
        assertEquals(AudioReadFailureAction.RECOVER_HOT_SWAP, tracker.evaluateReadResult(0, 1_200L))

        // ERROR_DEAD_OBJECT triggers hot-swap recovery #2 within 15s window
        assertEquals(
            AudioReadFailureAction.RECOVER_HOT_SWAP,
            tracker.evaluateReadResult(AudioRecord.ERROR_DEAD_OBJECT, 5_000L),
        )

        // 3rd failure inside same 15s window hits budget cap -> STOP_UNAVAILABLE (never spin-loops!)
        assertEquals(
            AudioReadFailureAction.STOP_UNAVAILABLE,
            tracker.evaluateReadResult(AudioRecord.ERROR_INVALID_OPERATION, 8_000L),
        )

        // After 15s sliding window expires (t = 22_000ms), recovery budget replenishes cleanly
        assertEquals(
            AudioReadFailureAction.RECOVER_HOT_SWAP,
            tracker.evaluateReadResult(AudioRecord.ERROR_DEAD_OBJECT, 22_000L),
        )

        // Non-route fatal error code stops immediately without rebuilding
        assertEquals(
            AudioReadFailureAction.STOP_UNAVAILABLE,
            tracker.evaluateReadResult(AudioRecord.ERROR_BAD_VALUE, 25_000L),
        )
    }
}
