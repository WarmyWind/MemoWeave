package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ProactiveVadTrackerTest {
    @Test
    fun ignoresSilenceAndSingleFrameTransientClicks() {
        val tracker = ProactiveVadTracker()
        var pos = 0L
        // Sustained quiet room: stays inactive and emits nothing
        repeat(80) {
            assertNull(tracker.updateSegment(0.05f, pos, 512, unavailable = false))
            assertFalse(tracker.active)
            pos += 512
        }
        // Single-frame 32ms click: must not trigger recording
        assertNull(tracker.updateSegment(0.85f, pos, 512, unavailable = false))
        pos += 512
        assertNull(tracker.updateSegment(0.05f, pos, 512, unavailable = false))
        assertFalse(tracker.active)
    }

    @Test
    fun activatesPromptlyEvenWithMidOnsetDipAndHoldsAcrossInterWordPauses() {
        val tracker = ProactiveVadTracker()
        var pos = 16000L // 1s into stream so pre-roll has audio available

        // Onset with brief syllable dip (0.55 -> 0.30 -> 0.58) activates AutoRecording
        assertNull(tracker.updateSegment(0.55f, pos, 512, unavailable = false))
        assertFalse(tracker.active)
        pos += 512
        assertNull(tracker.updateSegment(0.30f, pos, 512, unavailable = false))
        assertFalse(tracker.active)
        pos += 512
        assertNull(tracker.updateSegment(0.58f, pos, 512, unavailable = false))
        assertTrue(tracker.active)
        pos += 512

        // Simulate realistic 8-second Mandarin speech with two 800ms breathing pauses (25 frames each < 1.5s hangover)
        repeat(60) { // ~1.9s speech
            assertNull(tracker.updateSegment(0.75f, pos, 512, unavailable = false))
            assertTrue(tracker.active)
            pos += 512
        }
        repeat(25) { // 800ms pause: MUST remain in AutoRecording, NOT chop into 1s stub
            assertNull(tracker.updateSegment(0.04f, pos, 512, unavailable = false))
            assertTrue(tracker.active)
            pos += 512
        }
        repeat(75) { // ~2.4s more speech
            assertNull(tracker.updateSegment(0.62f, pos, 512, unavailable = false))
            assertTrue(tracker.active)
            pos += 512
        }
        repeat(25) { // another 800ms pause
            assertNull(tracker.updateSegment(0.06f, pos, 512, unavailable = false))
            assertTrue(tracker.active)
            pos += 512
        }
        repeat(50) { // ~1.6s concluding speech
            assertNull(tracker.updateSegment(0.70f, pos, 512, unavailable = false))
            assertTrue(tracker.active)
            pos += 512
        }

        // Now 1.5s silence hangover (47 frames = 24064 samples >= 24000) ends speech and emits ONE cohesive multi-second clip
        var emitted: memoweave.speech.AudioSegment? = null
        repeat(47) {
            val seg = tracker.updateSegment(0.03f, pos, 512, unavailable = false)
            if (seg != null) emitted = seg
            pos += 512
        }
        assertFalse(tracker.active)
        val segment = emitted
        assertNotNull("Expected cohesive multi-second segment after speech hangover", segment)
        val durationSec = (segment!!.inputEnd - segment.inputStart) / 16000.0
        assertTrue("Expected multi-second segment (> 6s), got ${durationSec}s", durationSec > 6.0)
        assertEquals("normal", segment.quality)
        // Includes 800ms pre-roll (12800 samples = 25 frames x 512) before speech onset
        val preRollSamples = segment.coreStart - segment.inputStart
        assertEquals(12_800L, preRollSamples)
        assertEquals(ProactiveVadTracker.DEFAULT_PRE_ROLL_SAMPLES.toLong(), preRollSamples)
    }

    @Test
    fun dropsShortNoiseBurstBelowMinimumVoicedDuration() {
        val tracker = ProactiveVadTracker()
        var pos = 16000L
        // 3 frames (96ms) loud thump then 2s silence -> activates briefly, but < 400ms voiced so drops cleanly
        repeat(3) {
            assertNull(tracker.updateSegment(0.72f, pos, 512, unavailable = false))
            pos += 512
        }
        assertTrue(tracker.active)
        var emitted: memoweave.speech.AudioSegment? = null
        repeat(50) {
            val seg = tracker.updateSegment(0.02f, pos, 512, unavailable = false)
            if (seg != null) emitted = seg
            pos += 512
        }
        assertFalse(tracker.active)
        assertNull("Short <400ms noise burst must not persist an audio clip", emitted)
    }

    @Test
    fun resetsImmediatelyWhenAudioInputUnavailable() {
        val tracker = ProactiveVadTracker()
        var pos = 0L
        repeat(3) {
            tracker.updateSegment(0.8f, pos, 512, unavailable = false)
            pos += 512
        }
        assertTrue(tracker.active)
        tracker.updateSegment(0.9f, pos, 512, unavailable = true)
        assertFalse(tracker.active)
    }

    @Test
    fun rejectsSub250msSpikeAndAcceptsValidShortWordWithHangover() {
        // Explicit small thresholds test low-level 250ms voiced & 1000ms hangover mechanics
        val tracker = ProactiveVadTracker(minVoicedSamples = 4_000, minCoreSamples = 4_000)
        var pos = 16000L
        // 7 frames = 224ms (< 250ms) -> rejected after hangover
        repeat(7) {
            assertNull(tracker.updateSegment(0.80f, pos, 512, unavailable = false))
            pos += 512
        }
        var emitted: memoweave.speech.AudioSegment? = null
        repeat(35) {
            tracker.updateSegment(0.02f, pos, 512, unavailable = false)?.let { emitted = it }
            pos += 512
        }
        assertNull("224ms spike (< 250ms) must be dropped", emitted)

        // 10 frames = 320ms (>= 250ms) -> finalized cleanly after 32 frames (1024ms >= 1000ms) silence
        repeat(10) {
            assertNull(tracker.updateSegment(0.78f, pos, 512, unavailable = false))
            pos += 512
        }
        // 31 frames = 992ms (< 1000ms hangover): still active
        repeat(31) {
            assertNull(tracker.updateSegment(0.02f, pos, 512, unavailable = false))
            assertTrue(tracker.active)
            pos += 512
        }
        // 32nd frame = 1024ms (>= 1000ms hangover): emits segment with 800ms pre-roll
        val seg = tracker.updateSegment(0.02f, pos, 512, unavailable = false)
        assertNotNull(seg)
        assertFalse(tracker.active)
        assertEquals(12_800L, seg!!.coreStart - seg.inputStart)
    }

    @Test
    fun flushesLongContinuousSpeechAtMaxUtteranceDuration() {
        val tracker = ProactiveVadTracker()
        var pos = 16000L
        val segments = mutableListOf<memoweave.speech.AudioSegment>()
        // 380 frames * 512 = 194560 samples (~12.16s > 12s max)
        repeat(380) {
            tracker.updateSegment(0.85f, pos, 512, unavailable = false)?.let { segments.add(it) }
            pos += 512
        }
        assertEquals(1, segments.size)
        assertTrue(segments[0].forced)
        val coreMs = (segments[0].coreEnd - segments[0].coreStart) * 1000 / 16000
        assertTrue("Expected max utterance flush in 12000..15000ms, got ${coreMs}ms", coreMs in 12000L..15000L)

        // Reset discards in-progress speech (used when entering schedule sleep)
        tracker.reset()
        assertFalse(tracker.active)
        assertNull(tracker.finish(pos))
    }

    @Test
    fun clampsEarlyPreRollToZeroAndKeepsZeroFalseTriggersOnSilence() {
        val tracker = ProactiveVadTracker()
        var pos = 0L
        // 4 silent warmup frames (128ms < 800ms pre-roll), then 34 voiced frames (~1.09s >= 1.0s core & 900ms voiced)
        repeat(4) {
            assertNull(tracker.updateSegment(0.04f, pos, 512, unavailable = false))
            pos += 512
        }
        repeat(34) {
            assertNull(tracker.updateSegment(0.82f, pos, 512, unavailable = false))
            pos += 512
        }
        var emitted: memoweave.speech.AudioSegment? = null
        repeat(35) {
            tracker.updateSegment(0.02f, pos, 512, unavailable = false)?.let { emitted = it }
            pos += 512
        }
        assertNotNull(emitted)
        assertEquals(2048L, emitted!!.coreStart)
        assertEquals(0L, emitted!!.inputStart)

        // 5s silence with 96ms burst in the middle -> 0 false triggers
        val quiet = ProactiveVadTracker()
        var qPos = 0L
        val quietEmitted = mutableListOf<memoweave.speech.AudioSegment>()
        repeat(78) { quiet.updateSegment(0.03f, qPos, 512, false)?.let(quietEmitted::add); qPos += 512 }
        repeat(3) { quiet.updateSegment(0.85f, qPos, 512, false)?.let(quietEmitted::add); qPos += 512 }
        repeat(78) { quiet.updateSegment(0.03f, qPos, 512, false)?.let(quietEmitted::add); qPos += 512 }
        quiet.finish(qPos)?.let(quietEmitted::add)
        assertTrue("Expected 0 false triggers on silence + 96ms click", quietEmitted.isEmpty())
    }

    @Test
    fun filtersShortAmbientCoughsAndDeskTapsUnderOneSecondWithDefaultThresholds() {
        assertEquals(12_800, ProactiveVadTracker.DEFAULT_PRE_ROLL_SAMPLES)
        assertEquals(14_400, ProactiveVadTracker.DEFAULT_MIN_VOICED_SAMPLES)
        assertEquals(16_000, ProactiveVadTracker.DEFAULT_MIN_CORE_SAMPLES)
        assertEquals(0.012f, ProactiveVadTracker.DEFAULT_MIN_SPEECH_RMS, 0.0001f)

        // Test 0.32s (10 frames), 0.51s (16 frames), and 0.80s (25 frames) bursts with loud speech RMS:
        // Previously all three became ~1.1s-1.8s garbage clips with 800ms pre-roll + 256ms tail.
        // Now all three MUST be 100% filtered and NOT saved!
        for (burstFrames in intArrayOf(10, 16, 25)) {
            val tracker = ProactiveVadTracker()
            var pos = 16_000L
            repeat(burstFrames) {
                assertNull(tracker.updateSegment(0.88f, pos, 512, unavailable = false, frameRms = 0.08f))
                pos += 512
            }
            var emitted: memoweave.speech.AudioSegment? = null
            repeat(40) {
                tracker.updateSegment(0.02f, pos, 512, unavailable = false, frameRms = 0.002f)?.let { emitted = it }
                pos += 512
            }
            assertNull("Short ${burstFrames * 32}ms cough/tap must be dropped", emitted)
        }

        // Two short 0.38s clicks separated by 0.45s pause -> core span ~1.2s (>= 1.0s),
        // but total voiced samples = 0.76s (< 900ms) -> MUST be filtered!
        val splitTracker = ProactiveVadTracker()
        var pos = 16_000L
        repeat(12) { splitTracker.updateSegment(0.85f, pos, 512, false, frameRms = 0.07f); pos += 512 }
        repeat(14) { splitTracker.updateSegment(0.05f, pos, 512, false, frameRms = 0.002f); pos += 512 }
        repeat(12) { splitTracker.updateSegment(0.85f, pos, 512, false, frameRms = 0.07f); pos += 512 }
        var splitEmitted: memoweave.speech.AudioSegment? = null
        repeat(40) {
            splitTracker.updateSegment(0.02f, pos, 512, false, frameRms = 0.002f)?.let { splitEmitted = it }
            pos += 512
        }
        assertNull("Two short taps totaling <900ms voiced must be dropped", splitEmitted)
    }

    @Test
    fun filtersLowAmplitudeFanOrHumNoiseEvenWhenVadTriggersForMultipleSeconds() {
        // Synthesize low-amplitude 120 Hz fan hum (peak 220 -> RMS ~0.0047 < 0.012)
        val humFrame = ShortArray(512) { i ->
            (220.0 * kotlin.math.sin(2.0 * Math.PI * 120.0 * i / 16000.0)).toInt().toShort()
        }
        val humRms = ProactiveVadTracker.computeFrameRms(humFrame)
        assertTrue("Expected fan hum RMS < 0.012, got $humRms", humRms < ProactiveVadTracker.DEFAULT_MIN_SPEECH_RMS)

        val tracker = ProactiveVadTracker()
        var pos = 16_000L
        val emitted = mutableListOf<memoweave.speech.AudioSegment>()
        // 3 seconds of steady low-RMS hum even if VAD falsely reports high probability
        repeat(94) {
            tracker.updateSegment(0.70f, pos, 512, unavailable = false, frameRms = humRms)?.let(emitted::add)
            pos += 512
        }
        repeat(40) {
            tracker.updateSegment(0.02f, pos, 512, unavailable = false, frameRms = 0.001f)?.let(emitted::add)
            pos += 512
        }
        assertTrue("3s low-amplitude hum must be 100% filtered", emitted.isEmpty())

        // Even 13s continuous low-RMS hum hitting forced max-segment flush must be 100% filtered
        val longTracker = ProactiveVadTracker()
        var lPos = 16_000L
        val longEmitted = mutableListOf<memoweave.speech.AudioSegment>()
        repeat(410) {
            longTracker.updateSegment(0.75f, lPos, 512, unavailable = false, frameRms = humRms)?.let(longEmitted::add)
            lPos += 512
        }
        longTracker.finish(lPos)?.let(longEmitted::add)
        assertTrue("13s continuous low-amplitude hum must never save a clip", longEmitted.isEmpty())
    }

    @Test
    fun capturesGenuineOneSecondPlusHumanSpeechWithFull800msPreRoll() {
        // Synthesize clear human speech energy (peak 3600 -> RMS ~0.077 >= 0.012)
        val speechFrame = ShortArray(512) { i ->
            (3600.0 * kotlin.math.sin(2.0 * Math.PI * 300.0 * i / 16000.0)).toInt().toShort()
        }
        val speechRms = ProactiveVadTracker.computeFrameRms(speechFrame)
        assertTrue("Expected speech RMS >= 0.012, got $speechRms", speechRms >= ProactiveVadTracker.DEFAULT_MIN_SPEECH_RMS)

        val tracker = ProactiveVadTracker()
        var pos = 16_000L // 1.0s into stream
        // 34 frames = 1.088s of genuine human speech
        repeat(34) {
            assertNull(tracker.updateSegment(0.82f, pos, 512, unavailable = false, frameRms = speechRms))
            pos += 512
        }
        var emitted: memoweave.speech.AudioSegment? = null
        repeat(35) {
            tracker.updateSegment(0.02f, pos, 512, unavailable = false, frameRms = 0.002f)?.let { emitted = it }
            pos += 512
        }
        assertNotNull("Genuine >=1.0s human speech must be captured", emitted)
        assertEquals("normal", emitted!!.quality)
        // Standing regression guard: full 800ms (12,800 samples) pre-roll preserved!
        assertEquals(12_800L, emitted!!.coreStart - emitted!!.inputStart)
    }

    @Test
    fun manualCaptureFilterDiscardsAccidentalMicroClipsAndPureSilence() {
        // Accidental 0.8s tap with 0.2s voiced -> discarded
        assertTrue(
            ManualCaptureFilter.shouldDiscardManualRecording(
                totalSamples = 12_800L,
                voicedSamples = 3_200L,
                overallRms = 0.04f,
                maxFrameRms = 0.08f,
            ),
        )
        // Pure silence for 3.0s -> discarded
        assertTrue(
            ManualCaptureFilter.shouldDiscardManualRecording(
                totalSamples = 48_000L,
                voicedSamples = 0L,
                overallRms = 0.002f,
                maxFrameRms = 0.005f,
            ),
        )
        // Crisp 0.9s command with 0.6s clear voiced speech -> KEPT
        assertFalse(
            ManualCaptureFilter.shouldDiscardManualRecording(
                totalSamples = 14_400L,
                voicedSamples = 9_600L,
                overallRms = 0.05f,
                maxFrameRms = 0.11f,
            ),
        )
        // Intentional 2.0s manual recording with clear non-silent audio -> KEPT
        assertFalse(
            ManualCaptureFilter.shouldDiscardManualRecording(
                totalSamples = 32_000L,
                voicedSamples = 4_000L,
                overallRms = 0.03f,
                maxFrameRms = 0.06f,
            ),
        )
    }
}
