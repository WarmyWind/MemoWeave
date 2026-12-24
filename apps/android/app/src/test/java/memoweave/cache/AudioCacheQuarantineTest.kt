package memoweave.cache

import memoweave.capture.SileroVad
import memoweave.contracts.SourceRef
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.util.UUID
import javax.crypto.spec.SecretKeySpec

class AudioCacheQuarantineTest {

    private fun testKey(): SecretKeySpec =
        SecretKeySpec(ByteArray(32) { (it * 13 + 7).toByte() }, "AES")

    private fun fakeOggOpusBytes(seed: Int = 1): ByteArray {
        val body = ByteArray(128) { ((it * 31 + seed) and 0xFF).toByte() }
        return "OggS".toByteArray(Charsets.US_ASCII) + body
    }

    private fun buildManifest(
        audio: ByteArray,
        vadSha256: String = SileroVad.SHA256,
        id: String = UUID.randomUUID().toString(),
        sequence: Long = 1L,
        deviceId: String = UUID.randomUUID().toString(),
        streamId: String = UUID.randomUUID().toString(),
    ): CachedAudio = CachedAudio(
        id = id,
        deviceId = deviceId,
        streamId = streamId,
        sequence = sequence,
        bootId = UUID.randomUUID().toString(),
        captureStartUtc = "2026-12-24T08:00:0${sequence.coerceIn(0, 9)}Z",
        originalTimezone = "Asia/Shanghai",
        captureStartElapsedMs = 1000L * sequence,
        inputStart = 0L,
        inputEnd = 32_000L,
        coreStart = 0L,
        coreEnd = 32_000L,
        vadSha256 = vadSha256,
        audioSha256 = AudioCache.sha256(audio),
        audioBytes = audio.size,
        quality = "normal",
    )

    @Test
    fun recoverQuarantinesCorruptMwcFilesWhileKeepingHealthyClipsReadableAndPurgeable() {
        val dir = Files.createTempDirectory("mw-audiocache-quarantine-test").toFile()
        try {
            val cache = AudioCache(directory = dir, key = testKey())

            val healthyAudio1 = fakeOggOpusBytes(1)
            val healthy1 = buildManifest(healthyAudio1, sequence = 1L)
            cache.save(healthy1, healthyAudio1)

            val healthyAudio2 = fakeOggOpusBytes(2)
            val healthy2 = buildManifest(healthyAudio2, sequence = 2L)
            cache.save(healthy2, healthyAudio2)

            // 1. Corrupt an existing committed .mwc file (bit-flip AEAD tag/ciphertext)
            val corruptId = UUID.randomUUID().toString()
            val corruptAudio = fakeOggOpusBytes(3)
            val corruptManifest = buildManifest(corruptAudio, id = corruptId, sequence = 3L)
            cache.save(corruptManifest, corruptAudio)
            val corruptFile = File(dir, "$corruptId.mwc")
            val tampered = corruptFile.readBytes()
            tampered[tampered.lastIndex] = (tampered.last().toInt() xor 0xFF).toByte()
            corruptFile.writeBytes(tampered)

            // 2. Drop a truncated/garbage .mwc file with non-UUID name and an orphan .new temp file
            val garbageMwc = File(dir, "not-a-uuid-garbage.mwc").apply { writeText("corrupt-bytes") }
            val orphanNew = File(dir, "${UUID.randomUUID()}.new").apply { writeText("partial-write") }

            assertEquals(4, cache.committedCount())

            // recover() MUST NOT throw; it must clean up .new and quarantine both corrupt .mwc files
            val recoveredCount = cache.recover()
            assertEquals(3, recoveredCount)
            assertFalse(orphanNew.exists())
            assertFalse(corruptFile.exists())
            assertFalse(garbageMwc.exists())

            val quarantinedFiles = cache.quarantineDirectory().listFiles().orEmpty().map { it.name }.toSet()
            assertTrue("Corrupt AEAD clip must be moved into quarantine/", "$corruptId.mwc.corrupt" in quarantinedFiles)
            assertTrue("Garbage .mwc must be moved into quarantine/", "not-a-uuid-garbage.mwc.corrupt" in quarantinedFiles)

            // Healthy clips remain intact, readable, listable, and purgeable!
            assertEquals(2, cache.committedCount())
            val listedIds = cache.list().map { it.id }.toSet()
            assertEquals(setOf(healthy1.id, healthy2.id), listedIds)
            cache.read(healthy1.id).use { payload ->
                assertEquals(healthy1, payload.manifest)
                assertArrayEquals(healthyAudio1, payload.audio)
            }

            // Even if another .mwc corrupts AFTER recover(), purge() skips/quarantines it cleanly
            // without bricking Desktop purge confirmations for healthy clips!
            val lateCorrupt = File(dir, "${UUID.randomUUID()}.mwc").apply { writeBytes(ByteArray(64) { 0x5A }) }
            assertTrue(lateCorrupt.exists())
            val purged = cache.purge(listOf(SourceRef(healthy1.deviceId, healthy1.sequence, healthy1.streamId)))
            assertEquals(1, purged)
            assertFalse(lateCorrupt.exists())
            assertEquals(listOf(healthy2.id), cache.committedIds())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun validateAcceptsValid64HexVadSha256FromPriorSileroVersionAndRejectsMalformedHash() {
        val dir = Files.createTempDirectory("mw-audiocache-vad-version-test").toFile()
        try {
            val cache = AudioCache(directory = dir, key = testKey())
            val priorVersionVadHash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            assertNotEquals(SileroVad.SHA256, priorVersionVadHash)

            val audio = fakeOggOpusBytes(9)
            val priorClip = buildManifest(audio = audio, vadSha256 = priorVersionVadHash, sequence = 1L)
            cache.save(priorClip, audio)

            // Must survive recover(), list(), and authenticated read() without getting quarantined
            assertEquals(0, cache.recover())
            assertEquals(1, cache.committedCount())
            val listed = cache.list()
            assertEquals(1, listed.size)
            assertEquals(priorVersionVadHash, listed.single().vadSha256)
            cache.read(priorClip.id).use { payload ->
                assertEquals(priorVersionVadHash, payload.manifest.vadSha256)
                assertArrayEquals(audio, payload.audio)
            }

            // Malformed non-64-hex vadSha256 must still be rejected cleanly
            val invalidHashes = listOf("", "short", "Z".repeat(64), "A".repeat(64), "0".repeat(63))
            for (badHash in invalidHashes) {
                val badManifest = buildManifest(audio = audio, vadSha256 = badHash, sequence = 2L)
                try {
                    cache.save(badManifest, audio)
                    fail("Expected malformed vadSha256='$badHash' to be rejected")
                } catch (_: IllegalArgumentException) {
                    // expected
                }
            }
        } finally {
            dir.deleteRecursively()
        }
    }
}
