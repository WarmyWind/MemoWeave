package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AudioSensitivityTest {
    @Test
    fun presetConstantsMatchSpecification() {
        assertEquals(10_400, AudioSensitivityPreset.QUIET_STUDY.minVoicedSamples)
        assertEquals(12_800, AudioSensitivityPreset.QUIET_STUDY.minCoreSamples)
        assertEquals(0.007f, AudioSensitivityPreset.QUIET_STUDY.absMinRms, 1e-6f)
        assertEquals(2.2f, AudioSensitivityPreset.QUIET_STUDY.snrMultiplier, 1e-6f)

        assertEquals(14_400, AudioSensitivityPreset.BALANCED.minVoicedSamples)
        assertEquals(16_000, AudioSensitivityPreset.BALANCED.minCoreSamples)
        assertEquals(0.012f, AudioSensitivityPreset.BALANCED.absMinRms, 1e-6f)
        assertEquals(2.8f, AudioSensitivityPreset.BALANCED.snrMultiplier, 1e-6f)

        assertEquals(17_600, AudioSensitivityPreset.NOISY_OFFICE.minVoicedSamples)
        assertEquals(19_200, AudioSensitivityPreset.NOISY_OFFICE.minCoreSamples)
        assertEquals(0.020f, AudioSensitivityPreset.NOISY_OFFICE.absMinRms, 1e-6f)
        assertEquals(3.5f, AudioSensitivityPreset.NOISY_OFFICE.snrMultiplier, 1e-6f)

        assertEquals(AudioSensitivityPreset.BALANCED, AudioSensitivityPreset.fromKey(null))
        assertEquals(AudioSensitivityPreset.BALANCED, AudioSensitivityPreset.fromKey("unknown"))
        assertEquals(AudioSensitivityPreset.QUIET_STUDY, AudioSensitivityPreset.fromKey("quiet_study"))
        assertEquals(AudioSensitivityPreset.NOISY_OFFICE, AudioSensitivityPreset.fromKey("noisy_office"))
    }

    @Test
    fun adaptiveNoiseFloorComputes10thPercentileAndRollsWindowAt64Frames() {
        val floor = AdaptiveNoiseFloor()
        assertEquals(64, floor.windowSize)
        assertEquals(0, floor.sampleCount)
        assertEquals(0f, floor.floorRms, 1e-6f)

        // Feed 64 frames: 6 low frames at 0.004, 1 frame at 0.010 (index 6 = 10th percentile), 57 louder frames at 0.040
        repeat(6) { floor.recordSilentFrame(0.004f) }
        floor.recordSilentFrame(0.010f)
        repeat(57) { floor.recordSilentFrame(0.040f) }

        assertEquals(64, floor.sampleCount)
        assertEquals(0.010f, floor.floorRms, 1e-5f)
        assertEquals(-40.0f, floor.noiseFloorDb, 0.2f)

        // Effective thresholds scale cleanly with preset SNR multipliers:
        // QUIET_STUDY: max(0.007, min(0.010 * 2.2, 0.08)) = 0.022
        // BALANCED:    max(0.012, min(0.010 * 2.8, 0.08)) = 0.028
        // NOISY_OFFICE:max(0.020, min(0.010 * 3.5, 0.08)) = 0.035
        assertEquals(0.022f, floor.effectiveRmsThreshold(AudioSensitivityPreset.QUIET_STUDY), 1e-5f)
        assertEquals(0.028f, floor.effectiveRmsThreshold(AudioSensitivityPreset.BALANCED), 1e-5f)
        assertEquals(0.035f, floor.effectiveRmsThreshold(AudioSensitivityPreset.NOISY_OFFICE), 1e-5f)

        // Push 64 new quiet frames at 0.002 -> evicts all prior frames cleanly
        repeat(64) { floor.recordSilentFrame(0.002f) }
        assertEquals(64, floor.sampleCount)
        assertEquals(0.002f, floor.floorRms, 1e-5f)

        // In a quiet room (0.002 * mult < absMinRms), thresholds stay pinned at preset.absMinRms
        assertEquals(0.007f, floor.effectiveRmsThreshold(AudioSensitivityPreset.QUIET_STUDY), 1e-5f)
        assertEquals(0.012f, floor.effectiveRmsThreshold(AudioSensitivityPreset.BALANCED), 1e-5f)
        assertEquals(0.020f, floor.effectiveRmsThreshold(AudioSensitivityPreset.NOISY_OFFICE), 1e-5f)

        // Invalid values (NaN, Infinity, negative) are ignored without corrupting state
        floor.recordSilentFrame(Float.NaN)
        floor.recordSilentFrame(Float.POSITIVE_INFINITY)
        floor.recordSilentFrame(-0.5f)
        assertEquals(0.002f, floor.floorRms, 1e-5f)

        // Very loud ambient room (0.05 RMS) caps effective threshold cleanly at 0.08f
        repeat(64) { floor.recordSilentFrame(0.05f) }
        assertEquals(0.08f, floor.effectiveRmsThreshold(AudioSensitivityPreset.QUIET_STUDY), 1e-5f)
        assertEquals(0.08f, floor.effectiveRmsThreshold(AudioSensitivityPreset.BALANCED), 1e-5f)
        assertEquals(0.08f, floor.effectiveRmsThreshold(AudioSensitivityPreset.NOISY_OFFICE), 1e-5f)

        floor.reset()
        assertEquals(0, floor.sampleCount)
        assertEquals(0f, floor.floorRms, 1e-6f)
    }

    @Test
    fun sensitivityStoreDefaultsToBalancedAndPersistsSelection() {
        val persistence = InMemoryAudioSensitivityPersistence()
        val store = AudioSensitivityStore(persistence)

        assertEquals(AudioSensitivityPreset.BALANCED, store.current())
        assertEquals(AudioSensitivityPreset.BALANCED, store.state.value)

        store.setPreset(AudioSensitivityPreset.QUIET_STUDY)
        assertEquals(AudioSensitivityPreset.QUIET_STUDY, store.current())
        assertEquals(AudioSensitivityPreset.QUIET_STUDY, persistence.load())

        val reloaded = AudioSensitivityStore(persistence)
        assertEquals(AudioSensitivityPreset.QUIET_STUDY, reloaded.current())

        reloaded.setPreset(AudioSensitivityPreset.NOISY_OFFICE)
        assertEquals(AudioSensitivityPreset.NOISY_OFFICE, reloaded.state.value)
    }

    @Test
    fun proactiveVadRespectsQuietBalancedAndNoisyPresetsWhilePreserving800msPreRoll() {
        fun runUtterance(
            preset: AudioSensitivityPreset,
            ambientRms: Float,
            speechFrames: Int,
            speechRms: Float,
        ): memoweave.speech.AudioSegment? {
            val floor = AdaptiveNoiseFloor()
            repeat(32) { floor.recordSilentFrame(ambientRms) }
            val tracker = ProactiveVadTracker()
            tracker.applySensitivity(preset, floor.effectiveRmsThreshold(preset))

            var pos = 16_000L // 1.0 s into stream so full 800 ms pre-roll is available
            repeat(speechFrames) {
                assertNull(tracker.updateSegment(0.84f, pos, 512, unavailable = false, frameRms = speechRms))
                pos += 512
            }
            var emitted: memoweave.speech.AudioSegment? = null
            repeat(40) {
                tracker.updateSegment(0.02f, pos, 512, unavailable = false, frameRms = ambientRms)?.let { emitted = it }
                pos += 512
            }
            return emitted
        }

        // Soft 0.83s utterance (26 frames = 13,312 samples, RMS = 0.009) in quiet study:
        // QUIET_STUDY captures with full 12,800-sample (800ms) pre-roll; BALANCED & NOISY_OFFICE reject it.
        val quietHit = runUtterance(AudioSensitivityPreset.QUIET_STUDY, ambientRms = 0.0015f, speechFrames = 26, speechRms = 0.009f)
        assertNotNull("QUIET_STUDY should capture soft 832ms speech", quietHit)
        assertEquals(12_800L, quietHit!!.coreStart - quietHit.inputStart)

        assertNull(
            "BALANCED must reject soft 832ms/0.009 RMS speech",
            runUtterance(AudioSensitivityPreset.BALANCED, ambientRms = 0.0015f, speechFrames = 26, speechRms = 0.009f),
        )
        assertNull(
            "NOISY_OFFICE must reject soft 832ms/0.009 RMS speech",
            runUtterance(AudioSensitivityPreset.NOISY_OFFICE, ambientRms = 0.0015f, speechFrames = 26, speechRms = 0.009f),
        )

        // Moderate 1.05s utterance (33 frames = 16,896 samples, RMS = 0.016) in quiet room:
        // BALANCED captures; NOISY_OFFICE rejects (below 19,200 core / 0.020 RMS).
        val balancedHit = runUtterance(AudioSensitivityPreset.BALANCED, ambientRms = 0.002f, speechFrames = 33, speechRms = 0.016f)
        assertNotNull("BALANCED should capture normal 1.05s speech", balancedHit)
        assertEquals(12_800L, balancedHit!!.coreStart - balancedHit.inputStart)

        assertNull(
            "NOISY_OFFICE must reject 1.05s/0.016 RMS speech",
            runUtterance(AudioSensitivityPreset.NOISY_OFFICE, ambientRms = 0.002f, speechFrames = 33, speechRms = 0.016f),
        )

        // Noisy office (ambient 0.015 RMS -> NOISY_OFFICE threshold = 0.0525):
        // Distant background chatter (0.035 RMS, 1.3s) is rejected, while close voice (0.075 RMS, 1.3s) is captured!
        assertNull(
            "NOISY_OFFICE adaptive threshold (0.0525) must reject 0.035 RMS background chatter",
            runUtterance(AudioSensitivityPreset.NOISY_OFFICE, ambientRms = 0.015f, speechFrames = 40, speechRms = 0.035f),
        )
        val closeVoice = runUtterance(AudioSensitivityPreset.NOISY_OFFICE, ambientRms = 0.015f, speechFrames = 40, speechRms = 0.075f)
        assertNotNull("NOISY_OFFICE must capture clear close voice above adaptive threshold", closeVoice)
        assertEquals(12_800L, closeVoice!!.coreStart - closeVoice.inputStart)
        assertTrue(closeVoice.coreEnd > closeVoice.coreStart)
    }
}
