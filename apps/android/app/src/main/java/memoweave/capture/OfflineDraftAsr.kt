package memoweave.capture

import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

data class OfflineAsrAvailability(
    val recognitionAvailable: Boolean,
    val onDeviceAvailable: Boolean,
    val supportsAudioPipe: Boolean,
    val summary: String,
    val onnxModelReady: Boolean = false,
    val onnxStatusLabel: String = OnnxAsrModelManager.FALLBACK_STATUS_LABEL,
) {
    val usable: Boolean get() = onnxModelReady || recognitionAvailable || onDeviceAvailable
}

object OfflineDraftAsr {
    private val inFlight = AtomicBoolean(false)
    private val pipeWriter = Executors.newSingleThreadExecutor { r ->
        Thread(r, "memoweave-offline-asr").apply { isDaemon = true }
    }

    fun inspectAvailability(context: Context): OfflineAsrAvailability {
        val app = context.applicationContext
        val onnxState = runCatching { OnnxAsrModelRepository.get(app).current() }.getOrNull()
        val onnxReady = onnxState?.isReady == true
        val onnxLabel = onnxState?.statusLabel ?: OnnxAsrModelManager.FALLBACK_STATUS_LABEL
        val generic = runCatching { SpeechRecognizer.isRecognitionAvailable(app) }.getOrDefault(false)
        val onDevice = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            runCatching { SpeechRecognizer.isOnDeviceRecognitionAvailable(app) }.getOrDefault(false)
        } else {
            false
        }
        val pipeSupported = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
        val summary = when {
            onnxReady -> OnnxAsrModelManager.READY_STATUS_LABEL
            onDevice -> "本机离线语音识别已就绪"
            generic -> "系统语音识别服务可用（优先离线）"
            else -> "未检测到系统语音识别服务，将仅保存加密音频待电脑转写"
        }
        return OfflineAsrAvailability(
            recognitionAvailable = generic,
            onDeviceAvailable = onDevice,
            supportsAudioPipe = pipeSupported,
            summary = summary,
            onnxModelReady = onnxReady,
            onnxStatusLabel = onnxLabel,
        )
    }

    fun buildRecognitionIntent(
        languageTag: String = "zh-CN",
        preferOffline: Boolean = true,
    ): Intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
        putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
        putExtra(RecognizerIntent.EXTRA_LANGUAGE, languageTag)
        putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, preferOffline)
        putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, false)
        putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
    }

    internal fun pcm16ToLittleEndianBytes(pcm: ShortArray): ByteArray {
        val out = ByteArray(pcm.size * 2)
        val buf = ByteBuffer.wrap(out).order(ByteOrder.LITTLE_ENDIAN)
        for (s in pcm) buf.putShort(s)
        return out
    }

    /**
     * Best-effort on-device offline draft transcription for an already-captured 16kHz mono PCM clip.
     * Uses Android 13+ `EXTRA_AUDIO_SOURCE` pipe so it NEVER competes with `AudioRecord` microphone
     * ownership, checks availability safely, and never throws or crashes if unavailable.
     */
    fun transcribePcmSegmentAsync(
        context: Context,
        clipId: String,
        sourceId: String?,
        occurredDate: String,
        occurredTime: String,
        pcm16kMono: ShortArray,
        languageTag: String = "zh-CN",
        onComplete: ((String?) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        val store = OfflineDraftRepository.get(app)
        if (!store.current().enabled || pcm16kMono.isEmpty()) {
            pcm16kMono.fill(0)
            onComplete?.invoke(null)
            return
        }
        val avail = inspectAvailability(app)
        val systemUsable = (avail.recognitionAvailable || avail.onDeviceAvailable) &&
            avail.supportsAudioPipe &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
        if (!avail.onnxModelReady && !systemUsable) {
            pcm16kMono.fill(0)
            onComplete?.invoke(null)
            return
        }
        if (!inFlight.compareAndSet(false, true)) {
            pcm16kMono.fill(0)
            onComplete?.invoke(null)
            return
        }
        val mainHandler = Handler(Looper.getMainLooper())
        if (avail.onnxModelReady) {
            pipeWriter.execute {
                val onnxManager = OnnxAsrModelRepository.get(app)
                val onnxText = runCatching {
                    OnnxAsrModelManager.tryLightweightWaveformTranscribe(
                        modelFile = onnxManager.modelFile(),
                        tokensFile = onnxManager.tokensFile(),
                        pcm16kMono = pcm16kMono,
                    )
                }.getOrNull()
                if (!onnxText.isNullOrBlank()) {
                    store.upsertDraft(
                        clipId = clipId,
                        text = onnxText,
                        occurredDate = occurredDate,
                        occurredTime = occurredTime,
                        sourceId = sourceId,
                        languageTag = languageTag,
                        engine = "onnx-asr-int8",
                    )
                    pcm16kMono.fill(0)
                    inFlight.set(false)
                    onComplete?.invoke(onnxText)
                    return@execute
                }
                if (!systemUsable) {
                    pcm16kMono.fill(0)
                    inFlight.set(false)
                    onComplete?.invoke(null)
                    return@execute
                }
                mainHandler.post {
                    runPipeRecognitionOnMain(
                        app = app,
                        store = store,
                        avail = avail,
                        clipId = clipId,
                        sourceId = sourceId,
                        occurredDate = occurredDate,
                        occurredTime = occurredTime,
                        pcm16kMono = pcm16kMono,
                        languageTag = languageTag,
                        mainHandler = mainHandler,
                        onComplete = onComplete,
                    )
                }
            }
            return
        }
        mainHandler.post {
            runPipeRecognitionOnMain(
                app = app,
                store = store,
                avail = avail,
                clipId = clipId,
                sourceId = sourceId,
                occurredDate = occurredDate,
                occurredTime = occurredTime,
                pcm16kMono = pcm16kMono,
                languageTag = languageTag,
                mainHandler = mainHandler,
                onComplete = onComplete,
            )
        }
    }

    private fun runPipeRecognitionOnMain(
        app: Context,
        store: FileOfflineDraftStore,
        avail: OfflineAsrAvailability,
        clipId: String,
        sourceId: String?,
        occurredDate: String,
        occurredTime: String,
        pcm16kMono: ShortArray,
        languageTag: String,
        mainHandler: Handler,
        onComplete: ((String?) -> Unit)?,
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            pcm16kMono.fill(0)
            inFlight.set(false)
            onComplete?.invoke(null)
            return
        }
        val finished = AtomicBoolean(false)
        var recognizer: SpeechRecognizer? = null
        var readFd: ParcelFileDescriptor? = null
        var writeFd: ParcelFileDescriptor? = null
        var watchdog: Runnable? = null

        fun cleanup(resultText: String?) {
            if (!finished.compareAndSet(false, true)) return
            watchdog?.let(mainHandler::removeCallbacks)
            runCatching { recognizer?.cancel() }
            runCatching { recognizer?.destroy() }
            runCatching { readFd?.close() }
            runCatching { writeFd?.close() }
            pcm16kMono.fill(0)
            inFlight.set(false)
            onComplete?.invoke(resultText)
        }

        val watchdogTask = Runnable { cleanup(null) }
        watchdog = watchdogTask
        try {
            val pipe = ParcelFileDescriptor.createPipe()
            readFd = pipe[0]
            writeFd = pipe[1]
            recognizer = if (avail.onDeviceAvailable) {
                SpeechRecognizer.createOnDeviceSpeechRecognizer(app)
            } else {
                SpeechRecognizer.createSpeechRecognizer(app)
            }
            recognizer.setRecognitionListener(object : RecognitionListener {
                override fun onReadyForSpeech(params: Bundle?) {}
                override fun onBeginningOfSpeech() {}
                override fun onRmsChanged(rmsdB: Float) {}
                override fun onBufferReceived(buffer: ByteArray?) {}
                override fun onEndOfSpeech() {}
                override fun onEvent(eventType: Int, params: Bundle?) {}
                override fun onPartialResults(partialResults: Bundle?) {}
                override fun onError(error: Int) {
                    mainHandler.removeCallbacks(watchdogTask)
                    cleanup(null)
                }
                override fun onResults(results: Bundle?) {
                    mainHandler.removeCallbacks(watchdogTask)
                    val text = results
                        ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                        ?.firstOrNull()
                        ?.trim()
                        ?.takeIf { it.isNotEmpty() }
                    if (text != null) {
                        store.upsertDraft(clipId, text, occurredDate, occurredTime, sourceId, languageTag)
                    }
                    cleanup(text)
                }
            })
            val pcmBytes = pcm16ToLittleEndianBytes(pcm16kMono)
            pcm16kMono.fill(0)
            val intent = buildRecognitionIntent(languageTag = languageTag, preferOffline = true).apply {
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, readFd)
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, 1)
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, 16_000)
            }
            mainHandler.postDelayed(watchdogTask, 12_000L)
            recognizer.startListening(intent)
            val writerPipe = writeFd
            pipeWriter.execute {
                try {
                    FileOutputStream(writerPipe.fileDescriptor).use { out ->
                        out.write(pcmBytes)
                        out.flush()
                    }
                } catch (_: Exception) {
                } finally {
                    pcmBytes.fill(0)
                    runCatching { writerPipe.close() }
                }
            }
        } catch (_: Throwable) {
            mainHandler.removeCallbacks(watchdogTask)
            cleanup(null)
        }
    }
}
