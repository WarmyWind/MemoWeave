package memoweave.capture

import ai.onnxruntime.OnnxTensor
import ai.onnxruntime.OrtEnvironment
import ai.onnxruntime.OrtSession
import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.nio.FloatBuffer
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

enum class OnnxAsrModelStatus {
    NOT_INSTALLED,
    DOWNLOADING,
    READY,
    ERROR,
}

@Serializable
data class OnnxAsrModelManifest(
    val schemaVersion: Int = 1,
    val modelId: String = "onnx-asr-int8",
    val displayName: String = "INT8 ONNX 轻量语音模型",
    val sourceUrl: String,
    val modelSha256: String,
    val modelBytes: Long,
    val tokensUrl: String? = null,
    val tokensSha256: String? = null,
    val installedAtMs: Long,
    val ortValidated: Boolean = false,
    val inputNames: List<String> = emptyList(),
    val outputNames: List<String> = emptyList(),
)

data class OnnxSessionMetadata(
    val inputNames: List<String>,
    val outputNames: List<String>,
)

data class VerifiedFileInstall(
    val file: File,
    val sha256: String,
    val bytesWritten: Long,
)

data class OnnxAsrModelState(
    val status: OnnxAsrModelStatus = OnnxAsrModelStatus.NOT_INSTALLED,
    val manifest: OnnxAsrModelManifest? = null,
    val progressPercent: Int = 0,
    val bytesDownloaded: Long = 0L,
    val totalBytes: Long = -1L,
    val errorMessage: String? = null,
) {
    val isReady: Boolean
        get() = status == OnnxAsrModelStatus.READY && manifest != null

    val statusLabel: String
        get() = when (status) {
            OnnxAsrModelStatus.READY -> OnnxAsrModelManager.READY_STATUS_LABEL
            OnnxAsrModelStatus.DOWNLOADING ->
                if (progressPercent in 1..99) "正在下载并校验 ONNX 模型 ($progressPercent%)"
                else "正在下载并校验 ONNX 模型…"
            OnnxAsrModelStatus.ERROR -> OnnxAsrModelManager.FALLBACK_STATUS_LABEL
            OnnxAsrModelStatus.NOT_INSTALLED -> OnnxAsrModelManager.FALLBACK_STATUS_LABEL
        }
}

object OnnxAsrModelManager {
    const val MODEL_SUBDIR = "models/onnx-asr-int8"
    const val MODEL_FILE_NAME = "model.int8.onnx"
    const val TOKENS_FILE_NAME = "tokens.txt"
    const val MANIFEST_FILE_NAME = "manifest.json"
    const val READY_STATUS_LABEL = "内置轻量 ONNX 模型已就绪"
    const val FALLBACK_STATUS_LABEL = "未下载 · 自动回退系统语音识别"
    const val MAX_MODEL_BYTES = 256L * 1024L * 1024L
    const val MAX_TOKENS_BYTES = 8L * 1024L * 1024L

    private val SHA256_REGEX = Regex("^[0-9a-f]{64}$")
    private val manifestJson = Json { ignoreUnknownKeys = true; encodeDefaults = true }

    fun normalizeSha256(raw: String?): String? {
        val clean = raw?.trim()?.lowercase(Locale.US) ?: return null
        return clean.takeIf { SHA256_REGEX.matches(it) }
    }

    fun validateDownloadUrl(raw: String?, allowLocalHttp: Boolean = false): String? {
        val clean = raw?.trim()?.takeIf { it.isNotEmpty() && it.length <= 2048 } ?: return null
        val uri = runCatching { URI(clean) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase(Locale.US) ?: return null
        val host = uri.host?.lowercase(Locale.US)?.takeIf { it.isNotBlank() } ?: return null
        return when (scheme) {
            "https" -> clean
            "http" -> if (allowLocalHttp && isLocalHost(host)) clean else null
            else -> null
        }
    }

    private fun isLocalHost(host: String): Boolean =
        host == "127.0.0.1" || host == "localhost" || host == "::1"

    fun computeSha256Hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return bytesToHex(digest)
    }

    fun computeSha256Hex(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(16 * 1024)
        FileInputStream(file).use { input ->
            while (true) {
                val read = input.read(buf)
                if (read <= 0) break
                digest.update(buf, 0, read)
            }
        }
        return bytesToHex(digest.digest())
    }

    fun encodeManifest(manifest: OnnxAsrModelManifest): String =
        manifestJson.encodeToString(manifest)

    fun parseManifest(raw: String?): OnnxAsrModelManifest? {
        if (raw.isNullOrBlank()) return null
        val parsed = runCatching { manifestJson.decodeFromString<OnnxAsrModelManifest>(raw) }.getOrNull()
            ?: return null
        val validHash = normalizeSha256(parsed.modelSha256) ?: return null
        if (parsed.modelBytes <= 0L) return null
        return parsed.copy(modelSha256 = validHash)
    }

    fun formatByteSize(bytes: Long): String {
        if (bytes < 1024L) return "$bytes B"
        val kb = bytes / 1024.0
        if (kb < 1024.0) return String.format(Locale.US, "%.1f KB", kb)
        val mb = kb / 1024.0
        return String.format(Locale.US, "%.1f MB", mb)
    }

    /**
     * Streams bytes to `<targetFileName>.tmp`, calculates SHA-256 on the fly, verifies exact
     * match against `expectedSha256`, and atomically renames to `<targetFileName>`.
     * Always deletes `.tmp` and leaves any previous final file untouched on mismatch or error.
     */
    fun installStreamVerified(
        input: InputStream,
        expectedSha256: String,
        targetDir: File,
        targetFileName: String,
        expectedContentLength: Long = -1L,
        maxBytes: Long = MAX_MODEL_BYTES,
        cancelled: () -> Boolean = { false },
        onProgress: (bytesRead: Long, totalBytes: Long) -> Unit = { _, _ -> },
    ): Result<VerifiedFileInstall> {
        val normalizedExpected = normalizeSha256(expectedSha256)
            ?: return Result.failure(IllegalArgumentException("SHA-256 校验值格式无效（需 64 位十六进制字符）"))
        targetDir.mkdirs()
        val tmpFile = File(targetDir, "$targetFileName.tmp")
        val finalFile = File(targetDir, targetFileName)
        runCatching { if (tmpFile.exists()) tmpFile.delete() }

        return try {
            val digest = MessageDigest.getInstance("SHA-256")
            val buffer = ByteArray(16 * 1024)
            var totalRead = 0L
            FileOutputStream(tmpFile).use { out ->
                while (true) {
                    if (cancelled()) {
                        throw InterruptedException("已取消模型下载")
                    }
                    val n = input.read(buffer)
                    if (n < 0) break
                    if (n == 0) continue
                    totalRead += n
                    if (totalRead > maxBytes) {
                        throw IllegalArgumentException("文件体积超过安全上限（${formatByteSize(maxBytes)}）")
                    }
                    digest.update(buffer, 0, n)
                    out.write(buffer, 0, n)
                    onProgress(totalRead, expectedContentLength)
                }
                out.flush()
                runCatching { out.fd.sync() }
            }
            if (totalRead <= 0L) {
                tmpFile.delete()
                return Result.failure(IllegalArgumentException("下载文件为空"))
            }
            val actualSha = bytesToHex(digest.digest())
            if (actualSha != normalizedExpected) {
                tmpFile.delete()
                return Result.failure(
                    IllegalStateException(
                        "SHA-256 校验不通过：期望 ${normalizedExpected.take(12)}…，实际 ${actualSha.take(12)}…，已自动清理临时文件",
                    ),
                )
            }
            if (!atomicReplace(tmpFile, finalFile)) {
                tmpFile.delete()
                return Result.failure(IllegalStateException("无法原子写入目标模型文件"))
            }
            Result.success(VerifiedFileInstall(finalFile, actualSha, totalRead))
        } catch (err: Throwable) {
            runCatching { tmpFile.delete() }
            Result.failure(err)
        }
    }

    fun validateOrtSession(modelFile: File): Result<OnnxSessionMetadata> = runCatching {
        require(modelFile.isFile && modelFile.length() > 0L) { "模型文件不存在或为空" }
        val env = OrtEnvironment.getEnvironment()
        OrtSession.SessionOptions().use { opts ->
            opts.setIntraOpNumThreads(1)
            opts.setInterOpNumThreads(1)
            env.createSession(modelFile.absolutePath, opts).use { session ->
                OnnxSessionMetadata(
                    inputNames = session.inputNames.toList(),
                    outputNames = session.outputNames.toList(),
                )
            }
        }
    }

    /**
     * Best-effort lightweight CTC greedy decode for compatible end-to-end waveform ONNX ASR models
     * (single float32 input `[1, N]` + optional `tokens.txt`). Returns `null` cleanly if the model
     * expects external feature preprocessing or produces empty output so caller falls back safely.
     */
    fun tryLightweightWaveformTranscribe(
        modelFile: File,
        tokensFile: File,
        pcm16kMono: ShortArray,
    ): String? {
        if (!modelFile.isFile || !tokensFile.isFile || pcm16kMono.isEmpty()) return null
        val tokens = runCatching {
            tokensFile.readLines(Charsets.UTF_8)
                .map { line -> line.trim().substringBefore(' ') }
                .filter { it.isNotEmpty() }
        }.getOrNull()?.takeIf { it.isNotEmpty() } ?: return null

        return runCatching {
            val env = OrtEnvironment.getEnvironment()
            val floats = FloatArray(pcm16kMono.size) { pcm16kMono[it] / 32768f }
            OrtSession.SessionOptions().use { opts ->
                opts.setIntraOpNumThreads(1)
                opts.setInterOpNumThreads(1)
                env.createSession(modelFile.absolutePath, opts).use { session ->
                    if (session.inputNames.size != 1) return null
                    val inputName = session.inputNames.first()
                    OnnxTensor.createTensor(
                        env,
                        FloatBuffer.wrap(floats),
                        longArrayOf(1L, floats.size.toLong()),
                    ).use { tensor ->
                        session.run(mapOf(inputName to tensor)).use { results ->
                            val first = results[0] as? OnnxTensor ?: return null
                            val shape = first.info.shape
                            val fb = first.floatBuffer ?: return null
                            val vocabSize = shape.lastOrNull()?.toInt() ?: return null
                            if (vocabSize <= 1 || vocabSize > tokens.size + 4) return null
                            val steps = (fb.remaining() / vocabSize).coerceAtLeast(0)
                            if (steps == 0) return null
                            val out = StringBuilder()
                            var prevIdx = -1
                            for (t in 0 until steps) {
                                var bestIdx = 0
                                var bestVal = Float.NEGATIVE_INFINITY
                                val base = t * vocabSize
                                for (v in 0 until vocabSize) {
                                    val score = fb.get(base + v)
                                    if (score > bestVal) {
                                        bestVal = score
                                        bestIdx = v
                                    }
                                }
                                if (bestIdx != 0 && bestIdx != prevIdx && bestIdx < tokens.size) {
                                    val tok = tokens[bestIdx]
                                    if (tok != "<blk>" && tok != "<pad>" && tok != "<eps>") {
                                        out.append(tok.replace('▁', ' '))
                                    }
                                }
                                prevIdx = bestIdx
                            }
                            out.toString().trim().takeIf { it.isNotEmpty() }
                        }
                    }
                }
            }
        }.getOrNull()
    }

    internal fun atomicReplace(tmpFile: File, finalFile: File): Boolean {
        if (tmpFile.renameTo(finalFile)) return true
        if (finalFile.exists() && finalFile.delete() && tmpFile.renameTo(finalFile)) return true
        return runCatching {
            FileInputStream(tmpFile).use { src ->
                FileOutputStream(finalFile).use { dst ->
                    src.copyTo(dst)
                    dst.flush()
                    runCatching { dst.fd.sync() }
                }
            }
            tmpFile.delete()
            true
        }.getOrDefault(false)
    }

    private fun bytesToHex(bytes: ByteArray): String = buildString(bytes.size * 2) {
        for (b in bytes) {
            append(HEX_CHARS[(b.toInt() ushr 4) and 0x0F])
            append(HEX_CHARS[b.toInt() and 0x0F])
        }
    }

    private const val HEX_CHARS = "0123456789abcdef"
}

/**
 * Pure-JVM testable manager for the opt-in downloadable checksum-verified INT8 ONNX ASR model bundle
 * under `<filesDir>/models/onnx-asr-int8/`.
 */
class FileOnnxAsrModelManager(
    val modelDir: File,
    private val sessionValidator: (File) -> Result<OnnxSessionMetadata> = OnnxAsrModelManager::validateOrtSession,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    private val allowLocalHttp: Boolean = false,
) {
    private val lock = Any()
    private val cancelRequested = AtomicBoolean(false)
    private val mutableState = MutableStateFlow(inspectInstalledState())
    val state: StateFlow<OnnxAsrModelState> = mutableState.asStateFlow()

    fun modelFile(): File = File(modelDir, OnnxAsrModelManager.MODEL_FILE_NAME)
    fun tokensFile(): File = File(modelDir, OnnxAsrModelManager.TOKENS_FILE_NAME)
    fun manifestFile(): File = File(modelDir, OnnxAsrModelManager.MANIFEST_FILE_NAME)

    fun current(): OnnxAsrModelState = mutableState.value

    fun isReady(): Boolean = mutableState.value.isReady && modelFile().isFile

    fun refresh(): OnnxAsrModelState = synchronized(lock) {
        val inspected = inspectInstalledState()
        mutableState.value = inspected
        inspected
    }

    fun cancelDownload() {
        cancelRequested.set(true)
    }

    fun installFromStreams(
        modelUrl: String,
        expectedModelSha256: String,
        modelStream: InputStream,
        modelTotalBytes: Long = -1L,
        tokensUrl: String? = null,
        expectedTokensSha256: String? = null,
        tokensStream: InputStream? = null,
        displayName: String = "INT8 ONNX 轻量语音模型",
    ): Result<OnnxAsrModelManifest> {
        val validUrl = OnnxAsrModelManager.validateDownloadUrl(modelUrl, allowLocalHttp)
            ?: return failWith("模型下载地址无效，请提供 https:// 开头的模型链接")
        val normalizedModelSha = OnnxAsrModelManager.normalizeSha256(expectedModelSha256)
            ?: return failWith("模型 SHA-256 格式无效（需 64 位十六进制校验值）")

        val normalizedTokensUrl = tokensUrl?.trim()?.takeIf { it.isNotEmpty() }
        val normalizedTokensSha = if (normalizedTokensUrl != null || tokensStream != null) {
            OnnxAsrModelManager.normalizeSha256(expectedTokensSha256)
                ?: return failWith("词表 tokens.txt 的 SHA-256 格式无效")
        } else {
            null
        }
        if (normalizedTokensUrl != null && OnnxAsrModelManager.validateDownloadUrl(normalizedTokensUrl, allowLocalHttp) == null) {
            return failWith("词表下载地址无效，请提供 https:// 开头的链接")
        }

        cancelRequested.set(false)
        mutableState.value = OnnxAsrModelState(
            status = OnnxAsrModelStatus.DOWNLOADING,
            manifest = mutableState.value.manifest,
            progressPercent = 0,
            bytesDownloaded = 0L,
            totalBytes = modelTotalBytes,
        )

        val hadPreviousModel = modelFile().isFile && manifestFile().isFile
        val installedModel = OnnxAsrModelManager.installStreamVerified(
            input = modelStream,
            expectedSha256 = normalizedModelSha,
            targetDir = modelDir,
            targetFileName = OnnxAsrModelManager.MODEL_FILE_NAME,
            expectedContentLength = modelTotalBytes,
            maxBytes = OnnxAsrModelManager.MAX_MODEL_BYTES,
            cancelled = { cancelRequested.get() },
            onProgress = { read, total ->
                val pct = if (total > 0L) ((read * 100L) / total).toInt().coerceIn(0, 99) else 0
                mutableState.value = OnnxAsrModelState(
                    status = OnnxAsrModelStatus.DOWNLOADING,
                    manifest = mutableState.value.manifest,
                    progressPercent = pct,
                    bytesDownloaded = read,
                    totalBytes = total,
                )
            },
        )
        val modelResult = installedModel.getOrElse { err ->
            return failWith(err.message ?: "模型下载或校验失败")
        }

        val sessionCheck = sessionValidator(modelResult.file)
        val meta = sessionCheck.getOrElse { err ->
            if (!hadPreviousModel) {
                runCatching { modelResult.file.delete() }
            }
            return failWith("ONNX Runtime 会话校验失败：${err.message ?: "模型格式不兼容"}")
        }

        if (tokensStream != null && normalizedTokensSha != null) {
            val tokensInstall = OnnxAsrModelManager.installStreamVerified(
                input = tokensStream,
                expectedSha256 = normalizedTokensSha,
                targetDir = modelDir,
                targetFileName = OnnxAsrModelManager.TOKENS_FILE_NAME,
                maxBytes = OnnxAsrModelManager.MAX_TOKENS_BYTES,
                cancelled = { cancelRequested.get() },
            )
            tokensInstall.getOrElse { err ->
                return failWith("词表 tokens.txt 校验失败：${err.message ?: "校验不通过"}")
            }
        }

        val manifest = OnnxAsrModelManifest(
            schemaVersion = 1,
            modelId = "onnx-asr-int8",
            displayName = displayName.trim().ifBlank { "INT8 ONNX 轻量语音模型" },
            sourceUrl = validUrl,
            modelSha256 = modelResult.sha256,
            modelBytes = modelResult.bytesWritten,
            tokensUrl = normalizedTokensUrl,
            tokensSha256 = normalizedTokensSha,
            installedAtMs = clockMs(),
            ortValidated = true,
            inputNames = meta.inputNames,
            outputNames = meta.outputNames,
        )

        val manifestWritten = persistManifestAtomic(manifest)
        if (!manifestWritten) {
            return failWith("无法保存模型清单文件 manifest.json")
        }

        mutableState.value = OnnxAsrModelState(
            status = OnnxAsrModelStatus.READY,
            manifest = manifest,
            progressPercent = 100,
            bytesDownloaded = modelResult.bytesWritten,
            totalBytes = modelResult.bytesWritten,
            errorMessage = null,
        )
        return Result.success(manifest)
    }

    fun downloadAndInstall(
        modelUrl: String,
        expectedModelSha256: String,
        tokensUrl: String? = null,
        expectedTokensSha256: String? = null,
        displayName: String = "INT8 ONNX 轻量语音模型",
    ): Result<OnnxAsrModelManifest> {
        val validUrl = OnnxAsrModelManager.validateDownloadUrl(modelUrl, allowLocalHttp)
            ?: return failWith("模型下载地址无效，请提供 https:// 开头的模型链接")
        if (OnnxAsrModelManager.normalizeSha256(expectedModelSha256) == null) {
            return failWith("模型 SHA-256 格式无效（需 64 位十六进制校验值）")
        }
        val cleanTokensUrl = tokensUrl?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanTokensUrl != null) {
            if (OnnxAsrModelManager.validateDownloadUrl(cleanTokensUrl, allowLocalHttp) == null) {
                return failWith("词表下载地址无效，请提供 https:// 开头的链接")
            }
            if (OnnxAsrModelManager.normalizeSha256(expectedTokensSha256) == null) {
                return failWith("词表 tokens.txt 的 SHA-256 格式无效")
            }
        }

        return try {
            val modelConn = openConnection(validUrl)
            try {
                val code = modelConn.responseCode
                if (code !in 200..299) {
                    return failWith("模型下载失败（HTTP $code）")
                }
                val total = modelConn.contentLengthLong
                val tokensConn = cleanTokensUrl?.let { openConnection(it) }
                try {
                    if (tokensConn != null && tokensConn.responseCode !in 200..299) {
                        return failWith("词表下载失败（HTTP ${tokensConn.responseCode}）")
                    }
                    modelConn.inputStream.use { modelIn ->
                        if (tokensConn != null) {
                            tokensConn.inputStream.use { tokensIn ->
                                installFromStreams(
                                    modelUrl = validUrl,
                                    expectedModelSha256 = expectedModelSha256,
                                    modelStream = modelIn,
                                    modelTotalBytes = total,
                                    tokensUrl = cleanTokensUrl,
                                    expectedTokensSha256 = expectedTokensSha256,
                                    tokensStream = tokensIn,
                                    displayName = displayName,
                                )
                            }
                        } else {
                            installFromStreams(
                                modelUrl = validUrl,
                                expectedModelSha256 = expectedModelSha256,
                                modelStream = modelIn,
                                modelTotalBytes = total,
                                displayName = displayName,
                            )
                        }
                    }
                } finally {
                    tokensConn?.disconnect()
                }
            } finally {
                modelConn.disconnect()
            }
        } catch (err: Throwable) {
            failWith("模型下载出错：${err.message ?: err.javaClass.simpleName}")
        }
    }

    fun downloadAndInstallAsync(
        modelUrl: String,
        expectedModelSha256: String,
        tokensUrl: String? = null,
        expectedTokensSha256: String? = null,
        onComplete: ((Result<OnnxAsrModelManifest>) -> Unit)? = null,
    ) {
        downloadExecutor.execute {
            val result = downloadAndInstall(
                modelUrl = modelUrl,
                expectedModelSha256 = expectedModelSha256,
                tokensUrl = tokensUrl,
                expectedTokensSha256 = expectedTokensSha256,
            )
            onComplete?.invoke(result)
        }
    }

    fun deleteModel(): OnnxAsrModelState = synchronized(lock) {
        cancelRequested.set(true)
        if (modelDir.exists()) {
            modelDir.listFiles()?.forEach { child ->
                runCatching { child.delete() }
            }
        }
        val cleared = OnnxAsrModelState(
            status = OnnxAsrModelStatus.NOT_INSTALLED,
            manifest = null,
            progressPercent = 0,
            bytesDownloaded = 0L,
            totalBytes = -1L,
            errorMessage = null,
        )
        mutableState.value = cleared
        cleared
    }

    private fun openConnection(url: String): HttpURLConnection =
        (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = 15_000
            readTimeout = 30_000
            instanceFollowRedirects = true
            requestMethod = "GET"
            setRequestProperty("Accept", "application/octet-stream,*/*")
        }

    private fun inspectInstalledState(): OnnxAsrModelState {
        val mfFile = manifestFile()
        val mFile = modelFile()
        if (!mfFile.isFile || !mFile.isFile) {
            return OnnxAsrModelState(status = OnnxAsrModelStatus.NOT_INSTALLED)
        }
        val manifest = OnnxAsrModelManager.parseManifest(
            runCatching { mfFile.readText(Charsets.UTF_8) }.getOrNull(),
        ) ?: return OnnxAsrModelState(
            status = OnnxAsrModelStatus.ERROR,
            errorMessage = "模型清单已损坏，请重新下载或删除后重试",
        )
        if (mFile.length() != manifest.modelBytes) {
            return OnnxAsrModelState(
                status = OnnxAsrModelStatus.ERROR,
                errorMessage = "本地模型体积校验不一致，已自动回退系统语音识别",
            )
        }
        val actualSha = runCatching { OnnxAsrModelManager.computeSha256Hex(mFile) }.getOrNull()
        if (actualSha != manifest.modelSha256) {
            return OnnxAsrModelState(
                status = OnnxAsrModelStatus.ERROR,
                errorMessage = "本地模型 SHA-256 校验不一致，已自动回退系统语音识别",
            )
        }
        return OnnxAsrModelState(
            status = OnnxAsrModelStatus.READY,
            manifest = manifest,
            progressPercent = 100,
            bytesDownloaded = manifest.modelBytes,
            totalBytes = manifest.modelBytes,
            errorMessage = null,
        )
    }

    private fun persistManifestAtomic(manifest: OnnxAsrModelManifest): Boolean = runCatching {
        modelDir.mkdirs()
        val bytes = OnnxAsrModelManager.encodeManifest(manifest).toByteArray(Charsets.UTF_8)
        val tmp = File(modelDir, "${OnnxAsrModelManager.MANIFEST_FILE_NAME}.tmp")
        FileOutputStream(tmp).use { out ->
            out.write(bytes)
            out.flush()
            runCatching { out.fd.sync() }
        }
        OnnxAsrModelManager.atomicReplace(tmp, manifestFile())
    }.getOrDefault(false)

    private fun failWith(message: String): Result<OnnxAsrModelManifest> {
        val currentInstalled = inspectInstalledState()
        mutableState.value = if (currentInstalled.isReady) {
            currentInstalled.copy(errorMessage = message)
        } else {
            OnnxAsrModelState(
                status = OnnxAsrModelStatus.ERROR,
                manifest = null,
                progressPercent = 0,
                errorMessage = message,
            )
        }
        return Result.failure(IllegalStateException(message))
    }

    companion object {
        private val downloadExecutor = Executors.newSingleThreadExecutor { r ->
            Thread(r, "memoweave-onnx-model-dl").apply { isDaemon = true }
        }
    }
}

object OnnxAsrModelRepository {
    private val lock = Any()

    @Volatile
    private var instance: FileOnnxAsrModelManager? = null

    fun get(context: Context): FileOnnxAsrModelManager = instance ?: synchronized(lock) {
        instance ?: FileOnnxAsrModelManager(
            modelDir = File(context.applicationContext.filesDir, OnnxAsrModelManager.MODEL_SUBDIR),
            sessionValidator = OnnxAsrModelManager::validateOrtSession,
        ).also { instance = it }
    }
}
