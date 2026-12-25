package memoweave.capture

import android.content.Context
import android.os.SystemClock
import memoweave.cache.*
import memoweave.speech.*
import java.time.Instant
import java.time.ZoneId
import java.util.UUID
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/**
 * Stateful Silero VAD speech-activity tracker and proactive utterance segmenter (16 kHz mono):
 * - Requires >= 2 onset frames (>= 64ms) >= onsetThreshold (0.40f), tolerating brief mid-onset dips >= continuationThreshold (0.25f)
 * - Retains 12800 samples (800ms, 25 frames x 512) pre-roll so opening syllables survive mic/AEC ramp-up
 * - Rejects short ambient noises/coughs/taps with < 14400 samples (900ms) sustained voiced speech OR < 16000 samples (1.0s) core span
 * - Rejects low-amplitude steady fan/hum noise whose voiced PCM RMS < 0.012f
 * - Holds through 16000 samples (1000ms) of natural inter-word/clause silence hangover (matching Desktop)
 * - Flushes long continuous speech at 192000 samples (12s) without unbounded buffers
 */
internal class ProactiveVadTracker(
    private var onsetThreshold: Float = 0.40f,
    private var continuationThreshold: Float = 0.25f,
    private val minOnsetSamples: Int = 1024,
    private val silenceHangoverSamples: Int = DEFAULT_SILENCE_HANGOVER_SAMPLES,
    private val preRollSamples: Int = DEFAULT_PRE_ROLL_SAMPLES,
    private val tailPadSamples: Int = 4096,
    private var minVoicedSamples: Int = DEFAULT_MIN_VOICED_SAMPLES,
    private var minCoreSamples: Int = DEFAULT_MIN_CORE_SAMPLES,
    private var minSpeechRms: Float = DEFAULT_MIN_SPEECH_RMS,
    private val maxSegmentSamples: Int = DEFAULT_MAX_SEGMENT_SAMPLES,
) {
    val currentOnsetThreshold: Float
        get() = onsetThreshold

    val currentContinuationThreshold: Float
        get() = continuationThreshold

    val currentMinSpeechRms: Float
        get() = minSpeechRms

    fun applySensitivity(
        preset: AudioSensitivityPreset,
        effectiveMinRms: Float = preset.absMinRms,
    ) {
        minVoicedSamples = preset.minVoicedSamples
        minCoreSamples = preset.minCoreSamples
        val safeRms = if (effectiveMinRms.isFinite()) effectiveMinRms else preset.absMinRms
        val targetRms = maxOf(preset.absMinRms, safeRms)
        if (active) {
            // Smooth upward/downward threshold transitions during active speech so switching presets
            // or walking into a noisier area mid-sentence does not abruptly chop an in-progress utterance.
            val delta = targetRms - minSpeechRms
            minSpeechRms = when {
                delta > MAX_ACTIVE_RMS_STEP -> minSpeechRms + MAX_ACTIVE_RMS_STEP
                delta < -MAX_ACTIVE_RMS_STEP -> minSpeechRms - MAX_ACTIVE_RMS_STEP
                else -> targetRms
            }
            val onsetDelta = preset.vadOnsetThreshold - onsetThreshold
            onsetThreshold += onsetDelta.coerceIn(-MAX_ACTIVE_PROB_STEP, MAX_ACTIVE_PROB_STEP)
            val contDelta = preset.vadContinuationThreshold - continuationThreshold
            continuationThreshold += contDelta.coerceIn(-MAX_ACTIVE_PROB_STEP, MAX_ACTIVE_PROB_STEP)
        } else {
            minSpeechRms = targetRms
            onsetThreshold = preset.vadOnsetThreshold
            continuationThreshold = preset.vadContinuationThreshold
        }
    }
    var active: Boolean = false
        private set
    private var onsetSamples: Int = 0
    private var onsetStart: Long? = null
    private var onsetEnergySumSquares: Double = 0.0
    private var onsetEnergySamples: Long = 0L
    private var segmentStart: Long = 0L
    private var lastVoiceEnd: Long = 0L
    private var voicedSamples: Long = 0L
    private var voicedEnergySumSquares: Double = 0.0
    private var voicedEnergySamples: Long = 0L
    private var silenceSamples: Int = 0

    fun update(probability: Float, samples: Int, unavailable: Boolean, frameRms: Float = DEFAULT_SYNTHETIC_SPEECH_RMS): Boolean {
        updateSegment(probability, 0L, samples, unavailable, frameRms)
        return active
    }

    fun updateSegment(
        probability: Float,
        frameStart: Long,
        samples: Int,
        unavailable: Boolean,
        frameRms: Float = DEFAULT_SYNTHETIC_SPEECH_RMS,
    ): AudioSegment? {
        val frameEnd = frameStart + samples
        val safeRms = if (frameRms.isFinite() && frameRms > 0f) frameRms else 0f
        if (unavailable) {
            val flushed = finish(frameStart)
            reset()
            return flushed
        }
        if (!active) {
            // Gate onset on minimum acoustic energy (with a soft 0.72x margin for quiet opening consonants)
            // so steady low-amplitude fan/hum noise never flickers AutoRecording UI/notifications.
            val onsetRmsFloor = minSpeechRms * ONSET_RMS_MARGIN
            val hasSpeechEnergy = safeRms >= onsetRmsFloor
            when {
                probability >= onsetThreshold && hasSpeechEnergy -> {
                    if (onsetStart == null) onsetStart = frameStart
                    onsetSamples += samples
                    onsetEnergySumSquares += safeRms.toDouble() * safeRms.toDouble() * samples
                    onsetEnergySamples += samples
                    if (onsetSamples >= minOnsetSamples) {
                        active = true
                        segmentStart = onsetStart ?: frameStart
                        lastVoiceEnd = frameEnd
                        voicedSamples = onsetSamples.toLong()
                        voicedEnergySumSquares = onsetEnergySumSquares
                        voicedEnergySamples = onsetEnergySamples
                        silenceSamples = 0
                        onsetStart = null
                        onsetSamples = 0
                        onsetEnergySumSquares = 0.0
                        onsetEnergySamples = 0L
                    }
                }
                probability >= continuationThreshold && onsetSamples > 0 -> {
                    // Preserve accumulated onset across brief syllable dips up to 256ms
                    val span = frameEnd - (onsetStart ?: frameStart)
                    if (span > 4096L) {
                        onsetSamples = 0
                        onsetStart = null
                        onsetEnergySumSquares = 0.0
                        onsetEnergySamples = 0L
                    }
                }
                else -> {
                    onsetSamples = 0
                    onsetStart = null
                    onsetEnergySumSquares = 0.0
                    onsetEnergySamples = 0L
                }
            }
            return null
        } else {
            if (probability >= continuationThreshold) {
                lastVoiceEnd = frameEnd
                voicedSamples += samples
                voicedEnergySumSquares += safeRms.toDouble() * safeRms.toDouble() * samples
                voicedEnergySamples += samples
                silenceSamples = 0
            } else {
                silenceSamples += samples
                if (silenceSamples >= silenceHangoverSamples) {
                    val seg = buildSegment(frameEnd, forced = false)
                    reset()
                    return seg
                }
            }
            if (frameEnd - segmentStart >= maxSegmentSamples) {
                val seg = buildSegment(frameEnd, forced = true)
                segmentStart = frameEnd
                lastVoiceEnd = frameEnd
                voicedSamples = 0L
                voicedEnergySumSquares = 0.0
                voicedEnergySamples = 0L
                silenceSamples = 0
                return seg
            }
            return null
        }
    }

    /**
     * Bridges a brief hardware audio route handoff (e.g. Bluetooth earbuds disconnecting mid-sentence
     * and switching to the phone's built-in microphone within ~220ms) WITHOUT invoking `finish(); reset()`.
     * Preserves `active`, `segmentStart`, `voicedSamples`, and buffered pre-disconnect PCM in the ring
     * so opening syllables (< 0.9s) are never discarded and ongoing sentences stay intact as one utterance.
     */
    fun onRouteHandoff(frameStart: Long, samples: Int): AudioSegment? {
        val safeSamples = samples.coerceAtLeast(0)
        if (safeSamples == 0) return null
        val frameEnd = frameStart + safeSamples
        if (!active) {
            if (onsetSamples > 0) {
                val span = frameEnd - (onsetStart ?: frameStart)
                if (span > MAX_ROUTE_HANDOFF_SAMPLES) {
                    onsetSamples = 0
                    onsetStart = null
                    onsetEnergySumSquares = 0.0
                    onsetEnergySamples = 0L
                }
            }
            return null
        }
        silenceSamples += safeSamples
        if (silenceSamples >= silenceHangoverSamples) {
            val seg = buildSegment(frameEnd, forced = false)
            reset()
            return seg
        }
        if (frameEnd - segmentStart >= maxSegmentSamples) {
            val seg = buildSegment(frameEnd, forced = true)
            segmentStart = frameEnd
            lastVoiceEnd = frameEnd
            voicedSamples = 0L
            voicedEnergySumSquares = 0.0
            voicedEnergySamples = 0L
            silenceSamples = 0
            return seg
        }
        return null
    }

    fun finish(currentPosition: Long): AudioSegment? {
        if (!active) {
            reset()
            return null
        }
        val seg = buildSegment(currentPosition, forced = false)
        reset()
        return seg
    }

    private fun buildSegment(currentPosition: Long, forced: Boolean): AudioSegment? {
        val coreEnd = if (forced) currentPosition else maxOf(segmentStart, lastVoiceEnd)
        val coreSpan = coreEnd - segmentStart
        if (coreSpan <= 0L) return null
        val speechRms = if (voicedEnergySamples > 0L) {
            kotlin.math.sqrt(voicedEnergySumSquares / voicedEnergySamples.toDouble()).toFloat()
        } else {
            0f
        }
        if (speechRms < minSpeechRms) return null
        if (!forced && (voicedSamples < minVoicedSamples || coreSpan < minCoreSamples)) return null
        if (forced && voicedSamples == 0L) return null
        val inputStart = maxOf(0L, segmentStart - preRollSamples)
        val inputEnd = minOf(currentPosition, coreEnd + tailPadSamples)
        if (inputEnd <= inputStart) return null
        return AudioSegment(
            coreStart = segmentStart,
            coreEnd = coreEnd,
            inputStart = inputStart,
            inputEnd = inputEnd,
            forced = forced,
            quality = "normal",
        )
    }

    fun reset() {
        active = false
        onsetSamples = 0
        onsetStart = null
        onsetEnergySumSquares = 0.0
        onsetEnergySamples = 0L
        segmentStart = 0L
        lastVoiceEnd = 0L
        voicedSamples = 0L
        voicedEnergySumSquares = 0.0
        voicedEnergySamples = 0L
        silenceSamples = 0
    }

    companion object {
        const val SAMPLE_RATE = 16_000
        const val DEFAULT_PRE_ROLL_SAMPLES = 12_800         // 800 ms (25 frames x 512)
        const val DEFAULT_MIN_VOICED_SAMPLES = 14_400       // 900 ms sustained active speech
        const val DEFAULT_MIN_CORE_SAMPLES = 16_000         // 1.0 s minimum core utterance span
        const val DEFAULT_MIN_SPEECH_RMS = 0.012f           // Minimum voiced PCM RMS energy
        const val DEFAULT_SYNTHETIC_SPEECH_RMS = 0.05f      // Default synthetic speech level for timing-only tests
        const val DEFAULT_SILENCE_HANGOVER_SAMPLES = 16_000 // 1000 ms
        const val DEFAULT_MAX_SEGMENT_SAMPLES = 192_000     // 12 s
        const val MAX_ROUTE_HANDOFF_SAMPLES = 12_800L       // 800 ms max bridgeable route swap gap
        const val ONSET_RMS_MARGIN = 0.72f                  // Soft consonant margin below minSpeechRms
        const val MAX_ACTIVE_RMS_STEP = 0.004f              // Smooth per-frame RMS threshold step while speaking
        const val MAX_ACTIVE_PROB_STEP = 0.02f              // Smooth per-frame probability threshold step while speaking

        fun computeFrameRms(samples: ShortArray, count: Int = samples.size): Float {
            val n = count.coerceIn(0, samples.size)
            if (n == 0) return 0f
            var sumSq = 0.0
            for (i in 0 until n) {
                val norm = samples[i].toDouble() / 32768.0
                sumSq += norm * norm
            }
            return kotlin.math.sqrt(sumSq / n.toDouble()).toFloat()
        }
    }
}

/**
 * Discards accidental manual micro-clips (< 1.2s with < 0.5s voiced speech) and pure silence
 * recordings so pocket taps / quick-cancel taps never pollute the timeline.
 */
internal object ManualCaptureFilter {
    const val MIN_DURATION_SAMPLES = 19_200L // 1.2 s @ 16 kHz
    const val MIN_VOICED_SAMPLES = 8_000L    // 0.5 s @ 16 kHz
    const val MIN_NON_SILENCE_RMS = 0.008f   // ~ -42 dBFS floor for pure silence detection

    fun shouldDiscardManualRecording(
        totalSamples: Long,
        voicedSamples: Long,
        overallRms: Float,
        maxFrameRms: Float,
    ): Boolean {
        if (totalSamples <= 0L) return true
        val safeOverall = if (overallRms.isFinite() && overallRms > 0f) overallRms else 0f
        val safeMax = if (maxFrameRms.isFinite() && maxFrameRms > 0f) maxFrameRms else 0f
        val isPureSilence = safeOverall < MIN_NON_SILENCE_RMS && safeMax < ProactiveVadTracker.DEFAULT_MIN_SPEECH_RMS
        if (isPureSilence) return true
        if (totalSamples < MIN_DURATION_SAMPLES && voicedSamples < MIN_VOICED_SAMPLES) return true
        return false
    }
}

/** One stream's recurrent VAD and bounded PCM ring; Opus work has one shared bounded executor. */
class AudioPipeline(
    context: Context,
    private val proactiveVad: Boolean = false,
    private val onSpeechStateChanged: (Boolean) -> Unit = {},
    private val sensitivityProvider: () -> AudioSensitivityPreset = {
        AudioSensitivityRepository.get(context).current()
    },
    private val liveMeter: LiveAudioMeterTracker? = null,
    private val onFailure: (Exception) -> Unit,
) : AutoCloseable {
    private val app=context.applicationContext
    private val vad:SileroVad
    private val cache=AudioCache(app)
    private val segmenter=Segmenter()
    private val vadTracker = ProactiveVadTracker()
    private val noiseFloor = AdaptiveNoiseFloor()
    private val frame=ShortArray(512)
    private val ring=ShortArray(524288)
    private var valid=0
    private var unavailableFrame=false
    private val gaps=ArrayDeque<LongRange>()
    private var position=0L
    private var sequence=0L
    private var emittedSamples=0L
    private var emittedSegments=0
    private var manualVoicedSamples=0L
    private var manualEnergySumSquares=0.0
    private var manualEnergySamples=0L
    private var manualMaxFrameRms=0f
    @Volatile var discardedMicroClipOnClose: Boolean = false
        private set
    private val aborted = AtomicBoolean(false)
    private var closed=false
    private var streamId=UUID.randomUUID().toString()
    private var startUtc:String?=null
    private var startElapsedMs:Long?=null
    private var clockUncertaintyMs=1000L
    private val timezone=ZoneId.systemDefault().id
    private val captureControl=memoweave.sync.PhoneControls.current(app).version
    private val deviceId:String
    private val bootId:String
    init {
        cache.recover()
        deviceId=memoweave.sync.PhoneIds.device(app)
        bootId=memoweave.sync.PhoneIds.boot(app)
        CaptureState.update {it.copy(savedOnPhone=cache.committedCount())}
        vad=SileroVad(app)
    }
    fun accept(samples:ShortArray,count:Int,available:Boolean=true) {
        check(!closed);require(count in 1..samples.size)
        if(startUtc==null)beginAt(System.currentTimeMillis(),SystemClock.elapsedRealtime(),1000)
        var from=0
        while(from<count) {
            val size=minOf(count-from,512-valid);samples.copyInto(frame,valid,from,from+size);valid+=size;from+=size
            if(!available)unavailableFrame=true
            if(valid==512)consumeFrame()
        }
    }
    fun beginAt(utcMs:Long,elapsedMs:Long,uncertaintyMs:Long) {
        require(position==0L && valid==0 && startUtc==null && elapsedMs>=0 && uncertaintyMs in 0..60000)
        startUtc=Instant.ofEpochMilli(utcMs).toString();startElapsedMs=elapsedMs;clockUncertaintyMs=uncertaintyMs
    }

    /**
     * Seamlessly bridges a transient microphone route handoff (e.g. Bluetooth earbuds disconnecting
     * mid-sentence -> fallback to phone built-in mic). Preserves all buffered PCM and active VAD
     * utterance state inside [ring] without discarding < 0.9s opening syllables or prematurely
     * splitting the sentence, while resetting Silero LSTM state and ambient noise floor for the new mic.
     */
    fun bridgeRouteHandoffGap(gapMs: Long) {
        if (closed) return
        if (startUtc == null) beginAt(System.currentTimeMillis(), SystemClock.elapsedRealtime(), 1000)
        // Flush any partial frame cleanly with zero-padding rather than marking unavailableFrame=true.
        if (valid > 0) {
            for (i in valid until 512) frame[i] = 0
            val from = position
            for (i in 0 until 512) ring[((position + i) % ring.size).toInt()] = frame[i]
            position += 512
            if (proactiveVad) {
                val wasSpeaking = vadTracker.active
                val emitted = vadTracker.onRouteHandoff(from, 512)
                if (wasSpeaking != vadTracker.active) onSpeechStateChanged(vadTracker.active)
                if (emitted != null && emitted.quality != "too_short") submit(emitted)
            } else {
                segmenter.push(VadFrame(from, 512, 0f)).forEach { seg ->
                    if (seg.quality != "too_short") submit(seg)
                }
            }
            valid = 0
            frame.fill(0)
            unavailableFrame = false
        }
        // Reset recurrent Silero state + noise floor so the fallback mic starts with clean acoustic calibration.
        vad.reset()
        noiseFloor.reset()

        val clampedMs = gapMs.coerceIn(32L, MAX_ROUTE_HANDOFF_MS)
        val gapFrames = ((clampedMs * 16L) / 512L).coerceIn(1L, MAX_ROUTE_HANDOFF_FRAMES).toInt()
        repeat(gapFrames) {
            val from = position
            for (i in 0 until 512) ring[((position + i) % ring.size).toInt()] = 0
            position += 512
            if (proactiveVad) {
                val wasSpeaking = vadTracker.active
                val emitted = vadTracker.onRouteHandoff(from, 512)
                if (wasSpeaking != vadTracker.active) onSpeechStateChanged(vadTracker.active)
                if (emitted != null && emitted.quality != "too_short") submit(emitted)
            } else {
                segmenter.push(VadFrame(from, 512, 0f)).forEach { seg ->
                    if (seg.quality != "too_short") submit(seg)
                }
            }
        }
        while (gaps.firstOrNull()?.let { it.last < position - ring.size } == true) gaps.removeFirst()
    }
    /** Drops buffered PCM and resets Silero/tracker state without emitting any segment (used on schedule sleep). */
    fun discardAndResetForSleep() {
        if (closed) return
        val wasSpeaking = proactiveVad && vadTracker.active
        vadTracker.reset()
        vad.reset()
        liveMeter?.resetToIdle()
        valid = 0
        unavailableFrame = false
        frame.fill(0)
        ring.fill(0)
        gaps.clear()
        if (wasSpeaking) onSpeechStateChanged(false)
    }
    /** Opens a fresh stream UUID & wall-clock origin when waking from schedule sleep. */
    fun resetForNewStreamWindow(utcMs: Long, elapsedMs: Long, uncertaintyMs: Long = 256L) {
        if (closed) return
        require(elapsedMs >= 0 && uncertaintyMs in 0..60000)
        discardAndResetForSleep()
        noiseFloor.reset()
        position = 0L
        sequence = 0L
        emittedSamples = 0L
        emittedSegments = 0
        manualVoicedSamples = 0L
        manualEnergySumSquares = 0.0
        manualEnergySamples = 0L
        manualMaxFrameRms = 0f
        discardedMicroClipOnClose = false
        streamId = UUID.randomUUID().toString()
        startUtc = Instant.ofEpochMilli(utcMs).toString()
        startElapsedMs = elapsedMs
        clockUncertaintyMs = uncertaintyMs
    }
    private fun consumeFrame() {
        val frameRms = if (unavailableFrame) 0f else ProactiveVadTracker.computeFrameRms(frame, valid)
        val peakAbs = if (unavailableFrame) 0 else LiveAudioMeter.computePeakAbs(frame, valid)
        val probability=if(unavailableFrame){vad.reset();0f}else vad.probability(frame,valid)
        val preset = sensitivityProvider()
        if (!unavailableFrame && probability < 0.25f && (!proactiveVad || !vadTracker.active)) {
            noiseFloor.recordSilentFrame(frameRms)
        }
        val effectiveRmsThreshold = noiseFloor.effectiveRmsThreshold(preset)
        val from=position
        if(unavailableFrame)gaps.addLast(from until from+valid)
        for(i in 0 until valid)ring[((position+i)%ring.size).toInt()]=frame[i]
        position+=valid
        val speakingForMeter: Boolean
        if (proactiveVad) {
            vadTracker.applySensitivity(preset, effectiveRmsThreshold)
            val wasSpeaking = vadTracker.active
            val emitted = vadTracker.updateSegment(probability, from, valid, unavailableFrame, frameRms)
            val isSpeaking = vadTracker.active
            speakingForMeter = isSpeaking && !unavailableFrame
            if (wasSpeaking != isSpeaking) {
                onSpeechStateChanged(isSpeaking)
            }
            if (emitted != null && emitted.quality != "too_short") {
                submit(emitted)
            }
        } else {
            var manualSpeaking = false
            if (!unavailableFrame) {
                manualEnergySumSquares += frameRms.toDouble() * frameRms.toDouble() * valid
                manualEnergySamples += valid
                if (frameRms > manualMaxFrameRms) manualMaxFrameRms = frameRms
                if (probability >= 0.35f && frameRms >= effectiveRmsThreshold) {
                    manualVoicedSamples += valid
                    manualSpeaking = true
                }
            }
            speakingForMeter = manualSpeaking
            segmenter.push(VadFrame(from,valid,probability)).forEach { seg ->
                if (seg.quality != "too_short") {
                    submit(seg)
                }
            }
        }
        liveMeter?.onFrame(
            rms = frameRms,
            peakAbs = peakAbs,
            noiseFloorDb = noiseFloor.noiseFloorDb,
            vadSpeaking = speakingForMeter,
            nowMs = SystemClock.elapsedRealtime(),
        )
        valid=0;frame.fill(0);unavailableFrame=false
        while(gaps.firstOrNull()?.let {it.last<position-ring.size}==true)gaps.removeFirst()
    }
    /** Marks this pipeline as aborted (e.g., remote emergency stop / revocation) so pending/tail encodes bail out cleanly. */
    fun abort() {
        aborted.set(true)
    }

    /** Waits up to [timeoutMs] for all in-flight Opus encode/save tasks to drain (`outstanding == 0`). */
    fun awaitDrain(timeoutMs: Long): Boolean = Companion.awaitDrain(timeoutMs)

    private fun isCaptureAuthorized(): Boolean =
        !aborted.get() && memoweave.sync.PhoneControls.captureAllowed(app)

    private fun submit(segment:AudioSegment) {
        check(segment.inputStart>=position-ring.size && segment.inputEnd<=position)
        if (!isCaptureAuthorized()) return
        emittedSamples += (segment.coreEnd - segment.coreStart).coerceAtLeast(0L)
        emittedSegments++
        val pcm=ShortArray((segment.inputEnd-segment.inputStart).toInt()) {ring[((segment.inputStart+it)%ring.size).toInt()]}
        val next=++sequence
        val quality=if(gaps.any {it.first<segment.inputEnd && it.last>=segment.inputStart})"source_unavailable" else segment.quality
        try {
            submitTracked(
                targetExecutor = encoder,
                onRejected = {
                    pcm.fill(0)
                    runCatching {
                        android.util.Log.w(
                            "MemoWeaveAudio",
                            "Opus encoder queue full (capacity=$ENCODER_QUEUE_CAPACITY); dropped segment seq=$next without aborting capture",
                        )
                    }
                },
                onFailure = { error ->
                    pcm.fill(0)
                    if (isCaptureAuthorized()) onFailure(error)
                },
            ) {
                try {
                    if (!isCaptureAuthorized()) return@submitTracked
                    val opus = OpusEncoder(app).encode(pcm)
                    try {
                        if (!isCaptureAuthorized()) return@submitTracked
                        val manifest = CachedAudio(
                            id = UUID.randomUUID().toString(),
                            deviceId = deviceId,
                            streamId = streamId,
                            sequence = next,
                            bootId = bootId,
                            captureStartUtc = requireNotNull(startUtc),
                            originalTimezone = timezone,
                            captureStartElapsedMs = requireNotNull(startElapsedMs),
                            inputStart = segment.inputStart,
                            inputEnd = segment.inputEnd,
                            coreStart = segment.coreStart,
                            coreEnd = segment.coreEnd,
                            vadSha256 = SileroVad.SHA256,
                            audioSha256 = AudioCache.sha256(opus),
                            audioBytes = opus.size,
                            quality = quality,
                            captureControl = captureControl,
                            clockUncertaintyMs = clockUncertaintyMs,
                        )
                        cache.save(manifest, opus)
                        val wire = memoweave.sync.ManifestCodec.build(manifest, opus)
                        memoweave.sync.ReceiptLedger(app).bind(wire.source, memoweave.sync.ManifestCodec.hash(wire), wire, manifest.id)
                        CaptureState.update { it.copy(savedOnPhone = cache.committedCount(), cacheBytes = cache.bytesUsed()) }
                        if (isCaptureAuthorized() && OfflineDraftRepository.get(app).current().enabled) {
                            val occurredInstant = Instant.parse(manifest.captureStartUtc).plusNanos(manifest.coreStart * 62500L)
                            val zoned = occurredInstant.atZone(ZoneId.of(manifest.originalTimezone))
                            val sid = "${manifest.deviceId}:${manifest.streamId}:${manifest.sequence}"
                            OfflineDraftAsr.transcribePcmSegmentAsync(
                                context = app,
                                clipId = manifest.id,
                                sourceId = sid,
                                occurredDate = zoned.toLocalDate().toString(),
                                occurredTime = zoned.toLocalTime().toString().take(8),
                                pcm16kMono = pcm.copyOf(),
                            )
                        }
                        if (!isCaptureAuthorized()) return@submitTracked
                        memoweave.sync.SyncCoordinator.triggerUploadNow(app)
                        memoweave.sync.SyncCoordinator.schedule(app)
                    } finally {
                        opus.fill(0)
                    }
                } finally {
                    pcm.fill(0)
                }
            }
        } catch (error: Exception) {
            pcm.fill(0)
            throw error
        }
    }
    override fun close() {
        if(closed)return
        try {
            if (aborted.get()) return
            if(valid>0)consumeFrame()
            if (proactiveVad) {
                val wasSpeaking = vadTracker.active
                val tail = vadTracker.finish(position)
                if (wasSpeaking) {
                    onSpeechStateChanged(false)
                }
                if (tail != null && tail.quality != "too_short") {
                    submit(tail)
                }
            } else {
                val overallRms = if (manualEnergySamples > 0L) {
                    kotlin.math.sqrt(manualEnergySumSquares / manualEnergySamples.toDouble()).toFloat()
                } else {
                    0f
                }
                val discardManual = emittedSegments == 0 && ManualCaptureFilter.shouldDiscardManualRecording(
                    totalSamples = position,
                    voicedSamples = manualVoicedSamples,
                    overallRms = overallRms,
                    maxFrameRms = manualMaxFrameRms,
                )
                val tailSegments = segmenter.finish()
                if (discardManual) {
                    discardedMicroClipOnClose = true
                } else {
                    tailSegments.forEach { seg ->
                        if (seg.quality != "too_short") {
                            submit(seg)
                        }
                    }
                    // In manual mode only: if the user explicitly recorded non-silent audio (>= 1.2s
                    // or >= 0.5s voiced) where Silero VAD stayed below threshold, persist the window.
                    // Accidental < 1.2s micro-clips with < 0.5s voiced or pure silence are discarded above.
                    if (position >= ManualCaptureFilter.MIN_DURATION_SAMPLES && emittedSamples < 16000L) {
                        val windowStart = maxOf(0L, position - minOf(position, ring.size.toLong()))
                        val windowEnd = position
                        if (windowEnd - windowStart >= ManualCaptureFilter.MIN_DURATION_SAMPLES) {
                            submit(
                                AudioSegment(
                                    coreStart = windowStart,
                                    coreEnd = windowEnd,
                                    inputStart = windowStart,
                                    inputEnd = windowEnd,
                                    forced = true,
                                    quality = "normal",
                                )
                            )
                        }
                    }
                }
            }
        } finally {
            closed=true;frame.fill(0);ring.fill(0);liveMeter?.resetToIdle();vad.close()
        }
    }
    companion object {
        internal const val ENCODER_QUEUE_CAPACITY = 16
        internal const val MAX_ROUTE_HANDOFF_MS = 800L
        internal const val MAX_ROUTE_HANDOFF_FRAMES = 25L
        internal const val ENCODER_THREAD_NAME = "memoweave-opus"
        private val encoderThreadId = AtomicLong(-1L)
        private val inEncoderTask = ThreadLocal<Boolean>()
        private val encoder = ThreadPoolExecutor(
            1,
            1,
            30,
            TimeUnit.SECONDS,
            ArrayBlockingQueue(ENCODER_QUEUE_CAPACITY),
            { r ->
                Thread(r, ENCODER_THREAD_NAME).apply {
                    isDaemon = true
                    @Suppress("DEPRECATION")
                    encoderThreadId.set(id)
                }
            },
            ThreadPoolExecutor.AbortPolicy(),
        )
        val outstanding = AtomicInteger(0)
        val backpressureDrops = AtomicLong(0)
        private val drainLock = Object()

        @Suppress("DEPRECATION")
        internal fun isOnEncoderThread(): Boolean {
            val current = Thread.currentThread()
            return current.id == encoderThreadId.get() ||
                current.name == ENCODER_THREAD_NAME ||
                inEncoderTask.get() == true
        }

        internal fun incrementOutstanding(): Int = outstanding.incrementAndGet()

        internal fun decrementOutstanding(): Int {
            val remaining = outstanding.decrementAndGet()
            if (remaining <= 0) {
                synchronized(drainLock) {
                    drainLock.notifyAll()
                }
            }
            return remaining
        }

        /**
         * Submits [work] onto [targetExecutor] with tracked [outstanding] accounting, catching
         * [RejectedExecutionException] without propagating it to the caller (records backpressure).
         * On failure, decrements [outstanding] once BEFORE invoking [onFailure] so failure handlers
         * never observe a phantom in-flight task or self-deadlock on [awaitDrain].
         */
        internal fun submitTracked(
            targetExecutor: ThreadPoolExecutor = encoder,
            onRejected: () -> Unit = {},
            onFailure: ((Exception) -> Unit)? = null,
            work: () -> Unit,
        ): Boolean {
            incrementOutstanding()
            return try {
                targetExecutor.execute {
                    if (targetExecutor === encoder) {
                        @Suppress("DEPRECATION")
                        encoderThreadId.set(Thread.currentThread().id)
                    }
                    inEncoderTask.set(true)
                    var decremented = false
                    fun releaseOutstandingOnce() {
                        if (!decremented) {
                            decremented = true
                            decrementOutstanding()
                        }
                    }
                    try {
                        work()
                    } catch (error: Exception) {
                        releaseOutstandingOnce()
                        if (onFailure != null) {
                            onFailure(error)
                        } else {
                            throw error
                        }
                    } finally {
                        releaseOutstandingOnce()
                        inEncoderTask.remove()
                    }
                }
                true
            } catch (_: RejectedExecutionException) {
                decrementOutstanding()
                backpressureDrops.incrementAndGet()
                onRejected()
                false
            } catch (error: Exception) {
                decrementOutstanding()
                throw error
            }
        }

        fun awaitDrain(timeoutMs: Long): Boolean {
            if (outstanding.get() <= 0) return true
            // Defense-in-depth: never self-block when called from the memoweave-opus encoder thread.
            if (isOnEncoderThread()) return outstanding.get() <= 0
            if (timeoutMs <= 0L) return outstanding.get() <= 0
            val deadlineNs = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs)
            synchronized(drainLock) {
                while (outstanding.get() > 0) {
                    val remainingNs = deadlineNs - System.nanoTime()
                    if (remainingNs <= 0L) return false
                    val waitMs = remainingNs / 1_000_000L
                    val waitNs = (remainingNs % 1_000_000L).toInt()
                    try {
                        drainLock.wait(waitMs, waitNs)
                    } catch (_: InterruptedException) {
                        Thread.currentThread().interrupt()
                        return outstanding.get() <= 0
                    }
                }
                return true
            }
        }
    }
}
