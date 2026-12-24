package memoweave

import memoweave.sync.DiscoveredDesktop
import memoweave.sync.SyncWireTransport
import memoweave.syncwire.PinnedChannel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetAddress
import java.util.Base64

class DeepLinkPairConfirmationTest {

    private fun makeTestCert(seed: Int): Pair<String, String> {
        val bytes = ByteArray(256) { (it * 31 + seed).toByte() }
        val derB64 = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)
        val sha256 = PinnedChannel.fingerprint(bytes)
        return derB64 to sha256
    }

    @Test
    fun validCompactDeepLinkBuildsConfirmationModelWithoutAutoPairing() {
        val (certB64, fp) = makeTestCert(7)
        val token = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-AbCdE"
        val uri = "memoweave://pair/2:192.168.1.42:54321~$token~8c~$certB64"

        val unpairedResolution = resolveIncomingDeepLinkPair(
            rawUri = uri,
            currentlyPaired = false,
            currentPairedEndpoint = null,
        )
        assertTrue(unpairedResolution is DeepLinkPairResolution.NeedsConfirmation)
        val pendingUnpaired = (unpairedResolution as DeepLinkPairResolution.NeedsConfirmation).pending
        assertEquals(uri, pendingUnpaired.rawUri)
        assertEquals("192.168.1.42:54321", pendingUnpaired.endpoint)
        assertEquals(fp, pendingUnpaired.fullFingerprint)
        assertEquals(SyncWireTransport.formatFingerprintPrefix(fp, 16), pendingUnpaired.fingerprintPrefix)
        assertEquals(19, pendingUnpaired.fingerprintPrefix.length) // 16 hex chars + 3 spaces ("XXXX XXXX XXXX XXXX")
        assertFalse(pendingUnpaired.alreadyPaired)
        assertNull(pendingUnpaired.currentPairedEndpoint)

        val pairedResolution = resolveIncomingDeepLinkPair(
            rawUri = "  $uri  ",
            currentlyPaired = true,
            currentPairedEndpoint = "192.168.1.10:37277",
        )
        assertTrue(pairedResolution is DeepLinkPairResolution.NeedsConfirmation)
        val pendingPaired = (pairedResolution as DeepLinkPairResolution.NeedsConfirmation).pending
        assertTrue(pendingPaired.alreadyPaired)
        assertEquals("192.168.1.10:37277", pendingPaired.currentPairedEndpoint)
        assertEquals("192.168.1.42:54321", pendingPaired.endpoint)
    }

    @Test
    fun validLegacyJsonDeepLinkBuildsConfirmationModelAndRejectsMalformedOrInternalPayloads() {
        val (certB64, fp) = makeTestCert(19)
        val token = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFG"
        val rawJson = """{"schema_version":1,"endpoint":"192.168.10.25:37277","certificate_der":"$certB64","certificate_sha256":"$fp","token":"$token","expires_in_seconds":300}"""
        val legacyUri = "memoweave://pair/" + Base64.getUrlEncoder().withoutPadding().encodeToString(rawJson.toByteArray(Charsets.UTF_8))

        val res = resolveIncomingDeepLinkPair(
            rawUri = legacyUri,
            currentlyPaired = false,
            currentPairedEndpoint = null,
        )
        assertTrue(res is DeepLinkPairResolution.NeedsConfirmation)
        val pending = (res as DeepLinkPairResolution.NeedsConfirmation).pending
        assertEquals("192.168.10.25:37277", pending.endpoint)
        assertEquals(fp, pending.fullFingerprint)

        // Malformed URI must produce Invalid, never throw
        val bad = resolveIncomingDeepLinkPair(
            rawUri = "memoweave://pair/not-a-valid-payload",
            currentlyPaired = false,
            currentPairedEndpoint = null,
        )
        assertTrue(bad is DeepLinkPairResolution.Invalid)
        assertTrue((bad as DeepLinkPairResolution.Invalid).errorMessage.contains("配对码"))

        // Internal pinned short-code URI must NEVER be accepted as external deep link
        val desktop = DiscoveredDesktop(
            hostAddress = "192.168.10.25",
            syncPort = 37277,
            hostDeviceId = "pc-internal",
            hostName = "StudioPC",
            certificateDer = certB64,
            certificateSha256 = fp,
            pairingActive = true,
        )
        val internalPinned = SyncWireTransport.encodePinnedShortCodePairing(desktop, "482916", InetAddress::getByName)
        val rejectedInternal = resolveIncomingDeepLinkPair(
            rawUri = internalPinned,
            currentlyPaired = false,
            currentPairedEndpoint = null,
        )
        assertTrue(rejectedInternal is DeepLinkPairResolution.Invalid)
    }

    @Test
    fun shortCodeDiscoveryPreservesMultipleActiveHostsAndExposesHostVerificationDetails() {
        val (certA, fpA) = makeTestCert(3)
        val (certB, fpB) = makeTestCert(11)
        val hostA = DiscoveredDesktop(
            hostAddress = "192.168.10.10",
            syncPort = 37277,
            hostDeviceId = "pc-legit",
            hostName = "Office-PC",
            certificateDer = certA,
            certificateSha256 = fpA,
            pairingActive = true,
        )
        val hostB = DiscoveredDesktop(
            hostAddress = "192.168.10.99",
            syncPort = 37277,
            hostDeviceId = "pc-rogue",
            hostName = "Unknown-PC",
            certificateDer = certB,
            certificateSha256 = fpB,
            pairingActive = true,
        )

        // Single host -> ReadyForConfirmation (not ambiguous), exposes name, IP:port, cert fingerprint prefix
        val singleRes = resolveShortCodeDiscovery(
            rawCode = "482 916",
            discovered = listOf(hostA),
            currentlyPaired = false,
            currentPairedEndpoint = null,
            parseNumericIp = InetAddress::getByName,
        )
        assertTrue(singleRes is ShortCodeDiscoveryResolution.ReadyForConfirmation)
        val singlePending = (singleRes as ShortCodeDiscoveryResolution.ReadyForConfirmation).pending
        assertFalse(singlePending.isAmbiguous)
        assertEquals("482916", singlePending.sixDigits)
        assertEquals(1, singlePending.candidates.size)
        assertEquals("Office-PC", singlePending.candidates[0].hostName)
        assertEquals("192.168.10.10:37277", singlePending.candidates[0].endpoint)
        assertEquals(SyncWireTransport.formatFingerprintPrefix(fpA, 16), singlePending.candidates[0].fingerprintPrefix)

        // Multiple pairing_active=true hosts -> ReadyForConfirmation with isAmbiguous=true and BOTH hosts preserved!
        val multiRes = resolveShortCodeDiscovery(
            rawCode = "482916",
            discovered = listOf(hostA, hostB),
            currentlyPaired = true,
            currentPairedEndpoint = "192.168.10.5:37277",
            parseNumericIp = InetAddress::getByName,
        )
        assertTrue(multiRes is ShortCodeDiscoveryResolution.ReadyForConfirmation)
        val multiPending = (multiRes as ShortCodeDiscoveryResolution.ReadyForConfirmation).pending
        assertTrue("Multiple pairing_active hosts MUST be flagged ambiguous!", multiPending.isAmbiguous)
        assertEquals(2, multiPending.candidates.size)
        assertTrue(multiPending.alreadyPaired)
        assertEquals("192.168.10.5:37277", multiPending.currentPairedEndpoint)
        assertEquals(setOf("Office-PC", "Unknown-PC"), multiPending.candidates.map { it.hostName }.toSet())
        assertEquals(
            setOf(
                SyncWireTransport.formatFingerprintPrefix(fpA, 16),
                SyncWireTransport.formatFingerprintPrefix(fpB, 16),
            ),
            multiPending.candidates.map { it.fingerprintPrefix }.toSet(),
        )
    }
}
