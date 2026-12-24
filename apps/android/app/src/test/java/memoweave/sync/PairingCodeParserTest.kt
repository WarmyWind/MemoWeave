package memoweave.sync

import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import memoweave.syncwire.PinnedChannel
import memoweave.ui.QrFrameDecoder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.IOException
import java.net.InetAddress
import java.nio.ByteBuffer
import java.util.Base64

class PairingCodeParserTest {
    @Test
    fun parsesCompactV2PairingUriAndDerivesSha256Fingerprint() {
        val fakeCert = ByteArray(330) { (it * 31 + 7).toByte() }
        val certB64 = Base64.getUrlEncoder().withoutPadding().encodeToString(fakeCert)
        val token = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-AbCdE" // 43 chars
        val expectedFp = PinnedChannel.fingerprint(fakeCert)
        val compactUri = "memoweave://pair/2:192.168.1.42:54321~$token~8c~$certB64"

        assertNull(NativeSyncClient.validatePairingCode(compactUri))
        val parsed = NativeSyncClient.parsePairingCode(compactUri)
        assertEquals("192.168.1.42:54321", parsed.host.endpoint)
        assertEquals(certB64, parsed.host.certificate)
        assertEquals(expectedFp, parsed.host.fingerprint)
        assertEquals(token, parsed.token)
        assertTrue(parsed.cert.contentEquals(fakeCert))
    }

    @Test
    fun preservesLegacyBase64JsonAndRawJsonPairingCodes() {
        val fakeCert = ByteArray(256) { (it * 17 + 3).toByte() }
        val certB64 = Base64.getUrlEncoder().withoutPadding().encodeToString(fakeCert)
        val fp = PinnedChannel.fingerprint(fakeCert)
        val token = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFG" // 43 chars
        val rawJson = """{"schema_version":1,"endpoint":"192.168.0.10:49152","certificate_der":"$certB64","certificate_sha256":"$fp","token":"$token","expires_in_seconds":300}"""
        val legacyUri = "memoweave://pair/" + Base64.getUrlEncoder().withoutPadding().encodeToString(rawJson.toByteArray(Charsets.UTF_8))

        assertNull(NativeSyncClient.validatePairingCode(rawJson))
        assertNull(NativeSyncClient.validatePairingCode(legacyUri))
        val fromRaw = NativeSyncClient.parsePairingCode(rawJson)
        val fromLegacy = NativeSyncClient.parsePairingCode(legacyUri)
        assertEquals(fromRaw.host, fromLegacy.host)
        assertEquals(fromRaw.token, fromLegacy.token)
    }

    @Test
    fun parsesDesktop0151SevenKeyJsonWithOptionalShortCodeAndRejectsUnknownOrMalformedKeys() {
        val fakeCert = ByteArray(256) { (it * 23 + 11).toByte() }
        val certB64 = Base64.getUrlEncoder().withoutPadding().encodeToString(fakeCert)
        val fp = PinnedChannel.fingerprint(fakeCert)
        val token = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFG" // 43 chars

        // Desktop 0.1.51 7-key full credential JSON (+ "short_code")
        val sevenKeyJson = """{"schema_version":1,"endpoint":"192.168.5.25:37277","certificate_der":"$certB64","certificate_sha256":"$fp","token":"$token","short_code":"673267","expires_in_seconds":300}"""
        val sevenKeyUri = "memoweave://pair/" + Base64.getUrlEncoder().withoutPadding().encodeToString(sevenKeyJson.toByteArray(Charsets.UTF_8))

        assertNull(NativeSyncClient.validatePairingCode(sevenKeyJson))
        assertNull(NativeSyncClient.validatePairingCode(sevenKeyUri))
        val parsedJson = NativeSyncClient.parsePairingCode(sevenKeyJson)
        val parsedUri = NativeSyncClient.parsePairingCode(sevenKeyUri)
        assertEquals("192.168.5.25:37277", parsedJson.host.endpoint)
        assertEquals(fp, parsedJson.host.fingerprint)
        assertEquals(token, parsedJson.token)
        assertEquals(parsedJson.host, parsedUri.host)
        assertEquals(parsedJson.token, parsedUri.token)

        // Unknown extra key must still be rejected
        val unknownKeyJson = """{"schema_version":1,"endpoint":"192.168.5.25:37277","certificate_der":"$certB64","certificate_sha256":"$fp","token":"$token","short_code":"673267","expires_in_seconds":300,"unexpected":"nope"}"""
        assertNotNull(NativeSyncClient.validatePairingCode(unknownKeyJson))
        try {
            NativeSyncClient.parsePairingCode(unknownKeyJson)
            fail("Unknown JSON key must be rejected")
        } catch (_: IllegalArgumentException) {
            // expected
        }

        // Missing required key must still be rejected
        val missingTokenJson = """{"schema_version":1,"endpoint":"192.168.5.25:37277","certificate_der":"$certB64","certificate_sha256":"$fp","short_code":"673267","expires_in_seconds":300}"""
        assertNotNull(NativeSyncClient.validatePairingCode(missingTokenJson))

        // Malformed short_code values (wrong length, non-digit, empty, non-string integer, null) must fail cleanly
        val badShortCodes = listOf(
            """"12345"""",
            """"1234567"""",
            """"67326a"""",
            """""""",
            """673267""",
            """null""",
        )
        for (bad in badShortCodes) {
            val badJson = """{"schema_version":1,"endpoint":"192.168.5.25:37277","certificate_der":"$certB64","certificate_sha256":"$fp","token":"$token","short_code":$bad,"expires_in_seconds":300}"""
            assertNotNull("Malformed short_code=$bad must fail validation", NativeSyncClient.validatePairingCode(badJson))
        }
    }

    @Test
    fun normalizesAndValidatesSixDigitShortCodes() {
        assertTrue(NativeSyncClient.isSixDigitPairingCode("482916"))
        assertEquals("482916", NativeSyncClient.normalizeSixDigitCode("482916"))
        assertEquals("482916", NativeSyncClient.normalizeSixDigitCode("482 916"))
        assertEquals("482916", NativeSyncClient.normalizeSixDigitCode("  482-916  "))
        assertEquals("482916", NativeSyncClient.normalizeSixDigitCode("４８２ ９１６"))

        assertFalse(NativeSyncClient.isSixDigitPairingCode(""))
        assertFalse(NativeSyncClient.isSixDigitPairingCode("12345"))
        assertFalse(NativeSyncClient.isSixDigitPairingCode("1234567"))
        assertFalse(NativeSyncClient.isSixDigitPairingCode("48291a"))
        assertNull(NativeSyncClient.normalizeSixDigitCode("memoweave://pair/2:192.168.1.2:1234~tok~8c~cert"))
    }

    @Test
    fun resolvesShortCodeTargetWithCertPinVerificationAndActivePreference() {
        val certA = ByteArray(200) { (it * 11 + 2).toByte() }
        val certADer = Base64.getUrlEncoder().withoutPadding().encodeToString(certA)
        val certASha = PinnedChannel.fingerprint(certA)

        val certB = ByteArray(220) { (it * 19 + 9).toByte() }
        val certBDer = Base64.getUrlEncoder().withoutPadding().encodeToString(certB)
        val certBSha = PinnedChannel.fingerprint(certB)

        val idleDesktop = DiscoveredDesktop(
            hostAddress = "192.168.5.10",
            syncPort = 37277,
            hostDeviceId = "pc-idle",
            hostName = "IdlePC",
            certificateDer = certADer,
            certificateSha256 = certASha,
            pairingActive = false,
        )
        val activeDesktop = DiscoveredDesktop(
            hostAddress = "192.168.5.20",
            syncPort = 37277,
            hostDeviceId = "pc-active",
            hostName = "ActivePC",
            certificateDer = certBDer,
            certificateSha256 = certBSha,
            pairingActive = true,
        )

        val resolvedActive = SyncWireTransport.resolveShortCodePairTarget(
            rawCode = "482 916",
            discovered = listOf(idleDesktop, activeDesktop),
            parseNumericIp = InetAddress::getByName,
        )
        assertEquals("192.168.5.20:37277", resolvedActive.host.endpoint)
        assertEquals("pc-active", resolvedActive.host.primaryDeviceId)
        assertEquals(certBSha, resolvedActive.host.fingerprint)
        assertEquals("482916", resolvedActive.token)
        assertTrue(resolvedActive.cert.contentEquals(certB))

        // Falls back to cert-bearing desktop when none advertises pairingActive=true
        val fallback = SyncWireTransport.resolveShortCodePairTarget(
            rawCode = "000111",
            discovered = listOf(idleDesktop),
            parseNumericIp = InetAddress::getByName,
        )
        assertEquals("pc-idle", fallback.host.primaryDeviceId)
        assertEquals("000111", fallback.token)

        // Spoofed SHA-256 fingerprint must be rejected
        val spoofed = activeDesktop.copy(certificateSha256 = "0".repeat(64))
        try {
            SyncWireTransport.resolveShortCodePairTarget("482916", listOf(spoofed), InetAddress::getByName)
            fail("Mismatched certificate SHA-256 must fail")
        } catch (_: IllegalArgumentException) {
            // expected
        }

        // Empty discovery throws IOException
        try {
            SyncWireTransport.resolveShortCodePairTarget("482916", emptyList(), InetAddress::getByName)
            fail("Empty discovery list must throw IOException")
        } catch (_: IOException) {
            // expected
        }
    }

    @Test
    fun offlineZxingQrFrameDecoderHandlesPaddedRowStrideAndValidatesPairingPayload() {
        val fakeCert = ByteArray(330) { (it * 29 + 5).toByte() }
        val certB64 = Base64.getUrlEncoder().withoutPadding().encodeToString(fakeCert)
        val token = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-AbCdE"
        val payload = "memoweave://pair/2:192.168.5.42:37277~$token~8c~$certB64"

        val width = 360
        val height = 360
        val matrix = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, width, height)
        val rowStride = width + 64 // Simulate OEM camera Y-plane padding
        val padded = ByteArray(rowStride * height) { 0x7F.toByte() }
        for (y in 0 until height) {
            val rowOff = y * rowStride
            for (x in 0 until width) {
                padded[rowOff + x] = if (matrix[x, y]) 0x10.toByte() else 0xF0.toByte()
            }
        }

        val tight = QrFrameDecoder.extractTightYPlane(
            buffer = ByteBuffer.wrap(padded),
            width = width,
            height = height,
            rowStride = rowStride,
            pixelStride = 1,
        )
        assertEquals(width * height, tight.size)

        val decoded = QrFrameDecoder.decodeQrFromLuminance(tight, width, height)
        assertNotNull(decoded)
        assertEquals(payload, decoded)
        assertTrue(QrFrameDecoder.isValidPairingQrPayload(decoded!!))
        assertFalse(QrFrameDecoder.isValidPairingQrPayload("https://example.com/not-memoweave"))
    }
}
