package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedReader
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.file.Files

class OnnxAsrModelManagerTest {
    private fun tempModelDir(): File =
        File(Files.createTempDirectory("mw-onnx-asr-test").toFile(), "onnx-asr-int8")

    @Test
    fun startsNotInstalledWithSystemFallbackStatusAndValidatesUrls() {
        val dir = tempModelDir()
        val mgr = FileOnnxAsrModelManager(
            modelDir = dir,
            sessionValidator = { Result.success(OnnxSessionMetadata(listOf("audio"), listOf("logits"))) },
        )

        assertEquals(OnnxAsrModelStatus.NOT_INSTALLED, mgr.current().status)
        assertFalse(mgr.isReady())
        assertEquals(OnnxAsrModelManager.FALLBACK_STATUS_LABEL, mgr.current().statusLabel)

        assertNotNull(OnnxAsrModelManager.validateDownloadUrl("https://cdn.example.com/model.int8.onnx"))
        assertNull(OnnxAsrModelManager.validateDownloadUrl("http://cdn.example.com/model.int8.onnx"))
        assertNull(OnnxAsrModelManager.validateDownloadUrl("file:///etc/passwd"))
        assertNotNull(
            OnnxAsrModelManager.validateDownloadUrl("http://127.0.0.1:8080/model.int8.onnx", allowLocalHttp = true),
        )
    }

    @Test
    fun verifiesSha256AtomicallyInstallsPersistsAcrossReloadAndDeletesCleanly() {
        val dir = tempModelDir()
        val fakeOnnxBytes = "FAKE-INT8-ONNX-MODEL-PAYLOAD-0123456789".toByteArray(Charsets.UTF_8)
        val expectedSha = OnnxAsrModelManager.computeSha256Hex(fakeOnnxBytes)
        val fakeTokensBytes = "<blk> 0\n你 1\n好 2\n".toByteArray(Charsets.UTF_8)
        val tokensSha = OnnxAsrModelManager.computeSha256Hex(fakeTokensBytes)

        val mgr = FileOnnxAsrModelManager(
            modelDir = dir,
            sessionValidator = { Result.success(OnnxSessionMetadata(listOf("x"), listOf("logits"))) },
            clockMs = { 1_765_000_000_000L },
        )

        val result = mgr.installFromStreams(
            modelUrl = "https://models.example.com/asr.int8.onnx",
            expectedModelSha256 = expectedSha.uppercase(),
            modelStream = ByteArrayInputStream(fakeOnnxBytes),
            modelTotalBytes = fakeOnnxBytes.size.toLong(),
            tokensUrl = "https://models.example.com/tokens.txt",
            expectedTokensSha256 = tokensSha,
            tokensStream = ByteArrayInputStream(fakeTokensBytes),
        )

        assertTrue(result.isSuccess)
        assertTrue(mgr.isReady())
        assertEquals(OnnxAsrModelStatus.READY, mgr.current().status)
        assertEquals(OnnxAsrModelManager.READY_STATUS_LABEL, mgr.current().statusLabel)
        assertTrue(mgr.modelFile().isFile)
        assertTrue(mgr.tokensFile().isFile)
        assertTrue(mgr.manifestFile().isFile)
        assertFalse(File(dir, "${OnnxAsrModelManager.MODEL_FILE_NAME}.tmp").exists())

        // Reloading from disk verifies manifest + SHA-256 and stays READY
        val reloaded = FileOnnxAsrModelManager(
            modelDir = dir,
            sessionValidator = { Result.success(OnnxSessionMetadata(listOf("x"), listOf("logits"))) },
        )
        assertTrue(reloaded.isReady())
        assertEquals(expectedSha, reloaded.current().manifest?.modelSha256)
        assertEquals(fakeOnnxBytes.size.toLong(), reloaded.current().manifest?.modelBytes)

        // Tampering with the installed file on disk is caught on refresh
        reloaded.modelFile().writeBytes("TAMPERED-BYTES-SAME-LENGTH-01234567890".toByteArray(Charsets.UTF_8))
        val afterTamper = reloaded.refresh()
        assertFalse(afterTamper.isReady)
        assertEquals(OnnxAsrModelStatus.ERROR, afterTamper.status)
        assertEquals(OnnxAsrModelManager.FALLBACK_STATUS_LABEL, afterTamper.statusLabel)

        // 1-tap delete resets cleanly to NOT_INSTALLED
        val deleted = reloaded.deleteModel()
        assertEquals(OnnxAsrModelStatus.NOT_INSTALLED, deleted.status)
        assertFalse(reloaded.modelFile().exists())
        assertFalse(reloaded.tokensFile().exists())
        assertFalse(reloaded.manifestFile().exists())
    }

    @Test
    fun rejectsChecksumMismatchCleansTempFileAndRollsBackFailedOrtSession() {
        val dir = tempModelDir()
        val payload = "CORRUPTED-DOWNLOAD-STREAM".toByteArray(Charsets.UTF_8)
        val wrongSha = "0".repeat(64)

        val mgr = FileOnnxAsrModelManager(
            modelDir = dir,
            sessionValidator = { Result.success(OnnxSessionMetadata(listOf("x"), listOf("y"))) },
        )
        val mismatch = mgr.installFromStreams(
            modelUrl = "https://models.example.com/bad.int8.onnx",
            expectedModelSha256 = wrongSha,
            modelStream = ByteArrayInputStream(payload),
            modelTotalBytes = payload.size.toLong(),
        )
        assertTrue(mismatch.isFailure)
        assertFalse(mgr.isReady())
        assertEquals(OnnxAsrModelStatus.ERROR, mgr.current().status)
        assertTrue(mgr.current().errorMessage!!.contains("SHA-256"))
        assertFalse("Temp file must be deleted on mismatch", File(dir, "${OnnxAsrModelManager.MODEL_FILE_NAME}.tmp").exists())
        assertFalse("Final model must NOT exist after mismatch", mgr.modelFile().exists())

        // Valid SHA-256 but ORT session validator rejects invalid ONNX protobuf -> rolls back cleanly
        val validSha = OnnxAsrModelManager.computeSha256Hex(payload)
        val failingOrtMgr = FileOnnxAsrModelManager(
            modelDir = dir,
            sessionValidator = { Result.failure(IllegalArgumentException("invalid protobuf")) },
        )
        val ortFail = failingOrtMgr.installFromStreams(
            modelUrl = "https://models.example.com/not-onnx.bin",
            expectedModelSha256 = validSha,
            modelStream = ByteArrayInputStream(payload),
        )
        assertTrue(ortFail.isFailure)
        assertFalse(failingOrtMgr.isReady())
        assertFalse(failingOrtMgr.modelFile().exists())
        assertTrue(failingOrtMgr.current().errorMessage!!.contains("ONNX Runtime"))
    }

    @Test
    fun downloadsAndVerifiesOverLocalHttpLoopbackServer() {
        val modelBytes = ByteArray(32 * 1024) { (it * 13 + 5).toByte() }
        val expectedSha = OnnxAsrModelManager.computeSha256Hex(modelBytes)
        val server = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        val serverThread = Thread {
            runCatching {
                server.accept().use { client ->
                    val reader = BufferedReader(InputStreamReader(client.getInputStream()))
                    while (true) {
                        val line = reader.readLine()
                        if (line.isNullOrEmpty()) break
                    }
                    val header = "HTTP/1.1 200 OK\r\n" +
                        "Content-Type: application/octet-stream\r\n" +
                        "Content-Length: ${modelBytes.size}\r\n" +
                        "Connection: close\r\n\r\n"
                    val out = client.getOutputStream()
                    out.write(header.toByteArray(Charsets.US_ASCII))
                    out.write(modelBytes)
                    out.flush()
                }
            }
        }.apply { isDaemon = true; start() }
        try {
            val port = server.localPort
            val dir = tempModelDir()
            val mgr = FileOnnxAsrModelManager(
                modelDir = dir,
                sessionValidator = { Result.success(OnnxSessionMetadata(listOf("audio"), listOf("logits"))) },
                allowLocalHttp = true,
            )
            val res = mgr.downloadAndInstall(
                modelUrl = "http://127.0.0.1:$port/model.int8.onnx",
                expectedModelSha256 = expectedSha,
            )
            assertTrue(res.isSuccess)
            assertTrue(mgr.isReady())
            assertEquals(modelBytes.size.toLong(), mgr.modelFile().length())
            assertEquals(expectedSha, res.getOrThrow().modelSha256)
        } finally {
            runCatching { server.close() }
            serverThread.join(2_000L)
        }
    }
}
