package memoweave.capture

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlin.math.floor
import kotlin.math.log10

/**
 * Three user-selectable ambient sensitivity presets governing proactive VAD onset/utterance
 * validation and adaptive ambient noise floor SNR gating (16 kHz mono).
 */
enum class AudioSensitivityPreset(
    val key: String,
    val label: String,
    val chipLabel: String,
    val description: String,
    val minVoicedSamples: Int,
    val minCoreSamples: Int,
    val absMinRms: Float,
    val snrMultiplier: Float,
    val vadOnsetThreshold: Float,
    val vadContinuationThreshold: Float,
) {
    QUIET_STUDY(
        key = "quiet_study",
        label = "安静书房",
        chipLabel = "安静书房",
        description = "灵敏捕捉轻声细语（650ms 触发 · 2.2x 信噪比门限）",
        minVoicedSamples = 10_400, // 650 ms @ 16 kHz
        minCoreSamples = 12_800,   // 800 ms @ 16 kHz
        absMinRms = 0.007f,
        snrMultiplier = 2.2f,
        vadOnsetThreshold = 0.36f,
        vadContinuationThreshold = 0.22f,
    ),
    BALANCED(
        key = "balanced",
        label = "日常办公 · 默认",
        chipLabel = "日常办公",
        description = "均衡人声捕捉与环境降噪（900ms 触发 · 2.8x 信噪比门限）",
        minVoicedSamples = 14_400, // 900 ms @ 16 kHz
        minCoreSamples = 16_000,   // 1.0 s @ 16 kHz
        absMinRms = 0.012f,
        snrMultiplier = 2.8f,
        vadOnsetThreshold = 0.40f,
        vadContinuationThreshold = 0.25f,
    ),
    NOISY_OFFICE(
        key = "noisy_office",
        label = "嘈杂环境",
        chipLabel = "嘈杂环境",
        description = "强抑制背景喧闹与空调底噪（1.1s 触发 · 3.5x 信噪比门限）",
        minVoicedSamples = 17_600, // 1.1 s @ 16 kHz
        minCoreSamples = 19_200,   // 1.2 s @ 16 kHz
        absMinRms = 0.020f,
        snrMultiplier = 3.5f,
        vadOnsetThreshold = 0.46f,
        vadContinuationThreshold = 0.30f,
    );

    companion object {
        fun fromKey(raw: String?): AudioSensitivityPreset =
            entries.firstOrNull { it.key == raw } ?: BALANCED
    }
}

/**
 * Rolling 10th-percentile ambient noise floor estimator over the most recent [windowSize]
 * silent/non-speech frame RMS measurements (default 64 frames, ~2.0 s @ 512 samples/16 kHz).
 *
 * Uses a pre-allocated ring buffer and scratch buffer for zero-allocation hot-path updates.
 */
class AdaptiveNoiseFloor(
    val windowSize: Int = DEFAULT_WINDOW_SIZE,
) {
    init {
        require(windowSize in 1..1024) { "windowSize must be in 1..1024" }
    }

    private val lock = Any()
    private val ring = FloatArray(windowSize)
    private val scratch = FloatArray(windowSize)
    private var head: Int = 0
    private var count: Int = 0
    private var cachedFloorRms: Float = 0f

    val sampleCount: Int
        get() = synchronized(lock) { count }

    val floorRms: Float
        get() = synchronized(lock) { cachedFloorRms }

    val noiseFloorDb: Float
        get() = synchronized(lock) { rmsToDbFs(cachedFloorRms) }

    fun recordSilentFrame(rms: Float): Float = synchronized(lock) {
        if (!rms.isFinite() || rms < 0f) return cachedFloorRms
        val clamped = rms.coerceIn(0f, 1f)
        ring[head] = clamped
        head = (head + 1) % windowSize
        if (count < windowSize) count++
        cachedFloorRms = computePercentile10Locked()
        cachedFloorRms
    }

    fun effectiveRmsThreshold(preset: AudioSensitivityPreset): Float = synchronized(lock) {
        val adaptive = minOf(cachedFloorRms * preset.snrMultiplier, MAX_ADAPTIVE_RMS_THRESHOLD)
        maxOf(preset.absMinRms, adaptive)
    }

    fun reset() = synchronized(lock) {
        ring.fill(0f)
        head = 0
        count = 0
        cachedFloorRms = 0f
    }

    private fun computePercentile10Locked(): Float {
        if (count == 0) return 0f
        for (i in 0 until count) {
            scratch[i] = ring[i]
        }
        scratch.sort(0, count)
        val idx = floor((count - 1) * 0.10).toInt().coerceIn(0, count - 1)
        return scratch[idx]
    }

    companion object {
        const val DEFAULT_WINDOW_SIZE = 64
        const val MAX_ADAPTIVE_RMS_THRESHOLD = 0.08f
        const val MIN_DB_FS = -96f

        fun rmsToDbFs(rms: Float): Float {
            if (!rms.isFinite() || rms <= 0f) return MIN_DB_FS
            val clamped = rms.coerceIn(1e-5f, 1f)
            return (20.0 * log10(clamped.toDouble())).toFloat().coerceIn(MIN_DB_FS, 0f)
        }
    }
}

interface AudioSensitivityPersistence {
    fun load(): AudioSensitivityPreset
    fun save(preset: AudioSensitivityPreset)
}

class InMemoryAudioSensitivityPersistence(
    initial: AudioSensitivityPreset = AudioSensitivityPreset.BALANCED,
) : AudioSensitivityPersistence {
    @Volatile
    private var current: AudioSensitivityPreset = initial

    override fun load(): AudioSensitivityPreset = current

    override fun save(preset: AudioSensitivityPreset) {
        current = preset
    }
}

/**
 * SharedPreferences-backed (and pure-JVM testable) audio sensitivity preset store.
 * Defaults to [AudioSensitivityPreset.BALANCED].
 */
class AudioSensitivityStore(
    private val persistence: AudioSensitivityPersistence,
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow(persistence.load())
    val state: StateFlow<AudioSensitivityPreset> = mutableState.asStateFlow()

    constructor(context: Context) : this(
        SharedPrefsAudioSensitivityPersistence(context.applicationContext),
    )

    fun current(): AudioSensitivityPreset = mutableState.value

    fun setPreset(preset: AudioSensitivityPreset): AudioSensitivityPreset = synchronized(lock) {
        if (mutableState.value != preset) {
            persistence.save(preset)
            mutableState.value = preset
        }
        preset
    }

    private class SharedPrefsAudioSensitivityPersistence(context: Context) : AudioSensitivityPersistence {
        private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

        override fun load(): AudioSensitivityPreset =
            AudioSensitivityPreset.fromKey(prefs.getString(KEY_PRESET, null))

        override fun save(preset: AudioSensitivityPreset) {
            prefs.edit().putString(KEY_PRESET, preset.key).commit()
        }
    }

    companion object {
        private const val PREFS_NAME = "audio-sensitivity"
        private const val KEY_PRESET = "preset"
    }
}

object AudioSensitivityRepository {
    private val lock = Any()

    @Volatile
    private var instance: AudioSensitivityStore? = null

    fun get(context: Context): AudioSensitivityStore = instance ?: synchronized(lock) {
        instance ?: AudioSensitivityStore(context.applicationContext).also { instance = it }
    }
}
