package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LiveAudioMeterTest {
    @Test
    fun convertsRmsToDbFsAccuratelyWithSafeClamping() {
        assertEquals(0f, LiveAudioMeter.rmsToDbFs(1.0f), 0.01f)
        assertEquals(-20f, LiveAudioMeter.rmsToDbFs(0.1f), 0.05f)
        assertEquals(-40f, LiveAudioMeter.rmsToDbFs(0.01f), 0.05f)
        assertEquals(-60f, LiveAudioMeter.rmsToDbFs(0.001f), 0.05f)
        assertEquals(AdaptiveNoiseFloor.MIN_DB_FS, LiveAudioMeter.rmsToDbFs(0f), 0.01f)
        assertEquals(AdaptiveNoiseFloor.MIN_DB_FS, LiveAudioMeter.rmsToDbFs(-0.2f), 0.01f)
        assertEquals(AdaptiveNoiseFloor.MIN_DB_FS, LiveAudioMeter.rmsToDbFs(Float.NaN), 0.01f)
    }

    @Test
    fun detectsClippingFromHighPeaksAndShortMinValue() {
        assertFalse(LiveAudioMeter.detectClipping(shortArrayOf(0, 1200, -15000, 31_999)))
        assertTrue(LiveAudioMeter.detectClipping(shortArrayOf(0, 32_000, 100)))
        assertTrue(LiveAudioMeter.detectClipping(shortArrayOf(0, Short.MIN_VALUE, 100)))
        assertTrue(LiveAudioMeter.detectClipping(shortArrayOf(Short.MAX_VALUE)))
    }

    @Test
    fun maintainsExactly12RollingNormalizedBarsAndThrottlesAt10To12Hz() {
        val tracker = LiveAudioMeterTracker(throttleMs = 90L, barCount = 12)
        assertFalse(tracker.state.value.active)
        assertEquals(12, tracker.state.value.bars.size)

        // Frame 0 at t=1000ms publishes immediately
        val s0 = tracker.onFrame(rms = 0.01f, peakAbs = 500, noiseFloorDb = -48f, vadSpeaking = false, nowMs = 1000L)
        assertTrue(s0.active)
        assertEquals(12, s0.bars.size)
        assertEquals(-40f, s0.dbFs, 0.2f)
        assertFalse(s0.clipping)

        // Frames inside 90ms throttle window accumulate peak RMS & clipping without churning state
        val sMid1 = tracker.onFrame(rms = 0.25f, peakAbs = 32_400, noiseFloorDb = -48f, vadSpeaking = false, nowMs = 1032L)
        assertEquals("Throttled frame should return previous published state", s0, sMid1)

        // Frame at t=1096ms (>= 90ms elapsed) publishes accumulated peak RMS + clipping flag
        val s1 = tracker.onFrame(rms = 0.02f, peakAbs = 800, noiseFloorDb = -48f, vadSpeaking = false, nowMs = 1096L)
        assertEquals(0.25f, s1.rms, 1e-4f)
        assertTrue("Clipping inside throttle window must survive into published frame", s1.clipping)

        // Feed 30 more spaced updates ramping across -50..-9 dBFS -> strictly capped at 12 bars in 0f..1f
        var t = 1200L
        for (i in 1..30) {
            val rms = 0.003f + (i / 30f) * 0.35f
            val st = tracker.onFrame(rms = rms, peakAbs = 1000, noiseFloorDb = -45f, vadSpeaking = true, nowMs = t)
            assertEquals(12, st.bars.size)
            assertTrue(st.bars.all { it in 0f..1f })
            t += 100L
        }
        val latest = tracker.state.value
        assertEquals(12, latest.bars.size)
        assertTrue("Latest bar (${latest.bars.last()}) should be stronger than oldest bar (${latest.bars.first()}) on rising ramp", latest.bars.last() > latest.bars.first())

        // Reset to idle returns zeroed 12 bars with active=false
        val idle = tracker.resetToIdle()
        assertFalse(idle.active)
        assertFalse(idle.vadSpeaking)
        assertFalse(idle.clipping)
        assertEquals(12, idle.bars.size)
        assertTrue(idle.bars.all { it == 0f })
    }

    @Test
    fun resolvesAudioHealthPillsForSpeakingStandbyHighNoiseAndClipping() {
        val speaking = resolveAudioHealthPresentation(
            LiveAudioMeterState(active = true, rms = 0.08f, dbFs = -22f, noiseFloorDb = -46f, vadSpeaking = true, clipping = false),
        )
        assertEquals("检测到人声", speaking.pillText)
        assertEquals(AudioHealthTone.SPEAKING, speaking.tone)

        val standby = resolveAudioHealthPresentation(
            LiveAudioMeterState(active = true, rms = 0.004f, dbFs = -48f, noiseFloorDb = -49f, vadSpeaking = false, clipping = false),
        )
        assertEquals("静默监听 · 底噪 -49 dB", standby.pillText)
        assertEquals(AudioHealthTone.STANDBY, standby.tone)

        val highNoise = resolveAudioHealthPresentation(
            LiveAudioMeterState(active = true, rms = 0.05f, dbFs = -26f, noiseFloorDb = -25f, vadSpeaking = false, clipping = false),
        )
        assertEquals("背景噪声偏大", highNoise.pillText)
        assertEquals(AudioHealthTone.WARNING, highNoise.tone)

        val clipped = resolveAudioHealthPresentation(
            LiveAudioMeterState(active = true, rms = 0.92f, dbFs = -0.7f, noiseFloorDb = -42f, vadSpeaking = true, clipping = true),
        )
        assertEquals("音量过高 · 建议稍远一点", clipped.pillText)
        assertFalse("Must never expose engineering jargon 削波", clipped.pillText.contains("削波"))
        assertEquals(AudioHealthTone.WARNING, clipped.tone)
    }
}
