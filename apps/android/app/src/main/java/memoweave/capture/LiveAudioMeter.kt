package memoweave.capture

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Lightweight live audio telemetry published at ~10–12 Hz while actively recording or sensing.
 * Zero work is performed while idle.
 */
data class LiveAudioMeterState(
    val active: Boolean = false,
    val rms: Float = 0f,
    val dbFs: Float = AdaptiveNoiseFloor.MIN_DB_FS,
    val noiseFloorDb: Float = AdaptiveNoiseFloor.MIN_DB_FS,
    val vadSpeaking: Boolean = false,
    val clipping: Boolean = false,
    val bars: List<Float> = List(LiveAudioMeter.BAR_COUNT) { 0f },
) {
    val highAmbientNoise: Boolean
        get() = active && noiseFloorDb > LiveAudioMeter.HIGH_AMBIENT_NOISE_DB_FS
}

enum class AudioHealthTone {
    SPEAKING,
    STANDBY,
    WARNING,
}

data class AudioHealthPresentation(
    val pillText: String,
    val tone: AudioHealthTone,
    val levelDbText: String,
)

/**
 * Resolves the crisp health pill copy and color tone shown alongside the 12-bar live waveform.
 */
fun resolveAudioHealthPresentation(meter: LiveAudioMeterState): AudioHealthPresentation {
    val floorInt = meter.noiseFloorDb.coerceIn(AdaptiveNoiseFloor.MIN_DB_FS, 0f).roundToInt()
    val levelInt = meter.dbFs.coerceIn(AdaptiveNoiseFloor.MIN_DB_FS, 0f).roundToInt()
    val levelDbText = if (meter.active && levelInt > -90) "${levelInt} dB" else "-- dB"

    return when {
        meter.active && meter.clipping -> AudioHealthPresentation(
            pillText = "音量过高 · 建议稍远一点",
            tone = AudioHealthTone.WARNING,
            levelDbText = levelDbText,
        )
        meter.highAmbientNoise -> AudioHealthPresentation(
            pillText = "背景噪声偏大",
            tone = AudioHealthTone.WARNING,
            levelDbText = "底噪 ${floorInt} dB",
        )
        meter.active && meter.vadSpeaking -> AudioHealthPresentation(
            pillText = "检测到人声",
            tone = AudioHealthTone.SPEAKING,
            levelDbText = levelDbText,
        )
        meter.active && floorInt > -90 -> AudioHealthPresentation(
            pillText = "静默监听 · 底噪 ${floorInt} dB",
            tone = AudioHealthTone.STANDBY,
            levelDbText = levelDbText,
        )
        else -> AudioHealthPresentation(
            pillText = "静默监听 · 底噪校准中",
            tone = AudioHealthTone.STANDBY,
            levelDbText = levelDbText,
        )
    }
}

/**
 * Pure-JVM testable live audio meter aggregator with ~10–12 Hz publish throttling,
 * peak-hold within each throttle window, clipping detection, and capped 12-bar rolling history.
 */
class LiveAudioMeterTracker(
    private val throttleMs: Long = LiveAudioMeter.DEFAULT_THROTTLE_MS,
    private val barCount: Int = LiveAudioMeter.BAR_COUNT,
) {
    init {
        require(throttleMs >= 0L) { "throttleMs must be >= 0" }
        require(barCount in 1..64) { "barCount must be in 1..64" }
    }

    private val lock = Any()
    private val mutableState = MutableStateFlow(idleState())
    val state: StateFlow<LiveAudioMeterState> = mutableState.asStateFlow()

    private var lastPublishMs: Long = Long.MIN_VALUE
    private var windowMaxRms: Float = 0f
    private var windowClipping: Boolean = false
    private var lastPublishedSpeaking: Boolean = false

    fun onFrame(
        rms: Float,
        peakAbs: Int = 0,
        noiseFloorDb: Float = AdaptiveNoiseFloor.MIN_DB_FS,
        vadSpeaking: Boolean = false,
        nowMs: Long,
    ): LiveAudioMeterState = synchronized(lock) {
        val safeRms = if (rms.isFinite() && rms > 0f) rms.coerceAtMost(1f) else 0f
        if (safeRms > windowMaxRms) windowMaxRms = safeRms
        val frameClipped = peakAbs >= LiveAudioMeter.CLIPPING_PEAK_THRESHOLD || safeRms >= LiveAudioMeter.CLIPPING_RMS_THRESHOLD
        if (frameClipped) windowClipping = true

        val firstFrame = lastPublishMs == Long.MIN_VALUE
        val elapsed = if (firstFrame) Long.MAX_VALUE else nowMs - lastPublishMs
        val speakingChanged = !firstFrame && vadSpeaking != lastPublishedSpeaking
        if (!firstFrame && elapsed < throttleMs && !speakingChanged) {
            return mutableState.value
        }

        val publishRms = windowMaxRms
        val dbFs = LiveAudioMeter.rmsToDbFs(publishRms)
        val safeFloorDb = if (noiseFloorDb.isFinite()) {
            noiseFloorDb.coerceIn(AdaptiveNoiseFloor.MIN_DB_FS, 0f)
        } else {
            AdaptiveNoiseFloor.MIN_DB_FS
        }
        val bar = LiveAudioMeter.normalizeBar(dbFs)
        val prevBars = mutableState.value.bars
        val nextBars = buildList(barCount) {
            val keep = (barCount - 1).coerceAtLeast(0)
            val start = (prevBars.size - keep).coerceAtLeast(0)
            for (i in start until prevBars.size) {
                add(prevBars[i].coerceIn(0f, 1f))
            }
            while (size < keep) add(0f)
            add(bar)
        }

        val next = LiveAudioMeterState(
            active = true,
            rms = publishRms,
            dbFs = dbFs,
            noiseFloorDb = safeFloorDb,
            vadSpeaking = vadSpeaking,
            clipping = windowClipping,
            bars = nextBars,
        )
        mutableState.value = next
        lastPublishMs = nowMs
        lastPublishedSpeaking = vadSpeaking
        windowMaxRms = 0f
        windowClipping = false
        next
    }

    fun resetToIdle(): LiveAudioMeterState = synchronized(lock) {
        lastPublishMs = Long.MIN_VALUE
        lastPublishedSpeaking = false
        windowMaxRms = 0f
        windowClipping = false
        val idle = idleState()
        if (mutableState.value != idle) {
            mutableState.value = idle
        }
        idle
    }

    private fun idleState(): LiveAudioMeterState = LiveAudioMeterState(
        active = false,
        rms = 0f,
        dbFs = AdaptiveNoiseFloor.MIN_DB_FS,
        noiseFloorDb = AdaptiveNoiseFloor.MIN_DB_FS,
        vadSpeaking = false,
        clipping = false,
        bars = List(barCount) { 0f },
    )
}

/** Process-wide live audio meter state exposed to Compose UI. */
object LiveAudioMeter {
    const val BAR_COUNT = 12
    const val DEFAULT_THROTTLE_MS = 90L // ~11.1 Hz
    const val HIGH_AMBIENT_NOISE_DB_FS = -28f
    const val CLIPPING_PEAK_THRESHOLD = 32_000
    const val CLIPPING_RMS_THRESHOLD = 0.85f

    internal val tracker = LiveAudioMeterTracker(
        throttleMs = DEFAULT_THROTTLE_MS,
        barCount = BAR_COUNT,
    )

    val state: StateFlow<LiveAudioMeterState> = tracker.state

    fun onFrame(
        rms: Float,
        peakAbs: Int,
        noiseFloorDb: Float,
        vadSpeaking: Boolean,
        nowMs: Long,
    ): LiveAudioMeterState = tracker.onFrame(
        rms = rms,
        peakAbs = peakAbs,
        noiseFloorDb = noiseFloorDb,
        vadSpeaking = vadSpeaking,
        nowMs = nowMs,
    )

    fun resetToIdle(): LiveAudioMeterState = tracker.resetToIdle()

    fun rmsToDbFs(rms: Float): Float = AdaptiveNoiseFloor.rmsToDbFs(rms)

    fun normalizeBar(dbFs: Float): Float {
        if (!dbFs.isFinite()) return 0f
        // Map -60 dBFS (quiet floor) .. -6 dBFS (strong speech) smoothly into 0f..1f
        return ((dbFs + 60f) / 54f).coerceIn(0f, 1f)
    }

    fun computePeakAbs(samples: ShortArray, count: Int = samples.size): Int {
        val n = count.coerceIn(0, samples.size)
        var peak = 0
        for (i in 0 until n) {
            val mag = abs(samples[i].toInt())
            if (mag > peak) peak = mag
        }
        return peak
    }

    fun detectClipping(samples: ShortArray, count: Int = samples.size): Boolean =
        computePeakAbs(samples, count) >= CLIPPING_PEAK_THRESHOLD
}
