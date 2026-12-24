package memoweave.sync

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class LanDesktopDiscoveryTest {
    @Test
    fun encodesFrozenDiscoverProbeWithin512Bytes() {
        val nonce = LanDesktopDiscovery.generateNonce()
        assertTrue("Expected 16-hex nonce, got $nonce", Regex("^[0-9a-f]{16}$").matches(nonce))

        val bytes = LanDesktopDiscovery.encodeDiscoverProbe(nonce)
        assertTrue("Probe must be <= 512 bytes", bytes.size <= LAN_DISCOVERY_MAX_PROBE_BYTES)
        val obj = Json.parseToJsonElement(String(bytes, Charsets.UTF_8)).jsonObject
        assertEquals("memoweave_discover_v1", obj["kind"]?.jsonPrimitive?.content)
        assertEquals(nonce, obj["nonce"]?.jsonPrimitive?.content)
        assertEquals(2, obj.size)
    }

    @Test(expected = IllegalArgumentException::class)
    fun rejectsInvalidDiscoveryNonce() {
        LanDesktopDiscovery.encodeDiscoverProbe("not-hex-nonce!!")
    }

    @Test
    fun decodesFrozenAnnounceAndRejectsMalformedOrMismatchedNonce() {
        val sample = """
            {
              "kind": "memoweave_announce_v1",
              "nonce": "a1b2c3d4e5f60718",
              "host_device_id": "desktop-dev-001",
              "host_name": "WORKSTATION-WIN",
              "sync_port": 37277,
              "protocol_version": 1,
              "features": ["mobile-schedule-v1", "mobile-hotwords-v1", "mobile-speaker-claim-v1"]
            }
        """.trimIndent().toByteArray(Charsets.UTF_8)

        val parsed = LanDesktopDiscovery.decodeAnnouncePacket(sample, sample.size, expectedNonce = "a1b2c3d4e5f60718")
        assertNotNull(parsed)
        assertEquals("desktop-dev-001", parsed!!.host_device_id)
        assertEquals("WORKSTATION-WIN", parsed.host_name)
        assertEquals(37277, parsed.sync_port)
        assertEquals(1, parsed.protocol_version)
        assertEquals(
            listOf("mobile-schedule-v1", "mobile-hotwords-v1", "mobile-speaker-claim-v1"),
            parsed.features,
        )

        assertNull(LanDesktopDiscovery.decodeAnnouncePacket(sample, sample.size, expectedNonce = "deadbeefdeadbeef"))
        val badKind = """{"kind":"other","nonce":"a1b2c3d4e5f60718","host_device_id":"d","sync_port":37277}""".toByteArray()
        assertNull(LanDesktopDiscovery.decodeAnnouncePacket(badKind))
        val badPort = """{"kind":"memoweave_announce_v1","nonce":"a1b2c3d4e5f60718","host_device_id":"d","sync_port":0}""".toByteArray()
        assertNull(LanDesktopDiscovery.decodeAnnouncePacket(badPort))
        assertNull(LanDesktopDiscovery.decodeAnnouncePacket("not json".toByteArray()))
    }

    @Test
    fun matchesPairedHostAndRelocatesDhcpEndpointSafely() {
        val announce = LanAnnouncePayload(
            kind = LAN_DISCOVERY_ANNOUNCE_KIND,
            nonce = "0123456789abcdef",
            host_device_id = "desktop-paired-uuid",
            host_name = "Alice-PC",
            sync_port = 37277,
            protocol_version = 1,
            features = listOf("mobile-schedule-v1", "mobile-hotwords-v1", "mobile-speaker-claim-v1"),
        )
        assertTrue(LanDesktopDiscovery.isMatchingPairedHost(announce, "desktop-paired-uuid"))
        assertFalse(LanDesktopDiscovery.isMatchingPairedHost(announce, "desktop-other-uuid"))
        assertFalse(LanDesktopDiscovery.isMatchingPairedHost(announce, null))
        assertFalse(LanDesktopDiscovery.isMatchingPairedHost(announce, "   "))

        val oldPaired = PairedHost(
            endpoint = "192.168.5.10:37277",
            certificate = "cert-b64",
            fingerprint = "fp-sha256",
            primaryDeviceId = "desktop-paired-uuid",
        )
        val movedDesktop = DiscoveredDesktop(
            hostAddress = "192.168.5.88",
            syncPort = 37277,
            hostDeviceId = "desktop-paired-uuid",
            hostName = "Alice-PC",
        )
        val relocated = LanDesktopDiscovery.applyEndpointRelocation(oldPaired, movedDesktop)
        assertTrue(relocated.matched)
        assertTrue(relocated.changed)
        assertEquals("192.168.5.88:37277", relocated.host.endpoint)

        val sameIp = LanDesktopDiscovery.applyEndpointRelocation(relocated.host, movedDesktop)
        assertTrue(sameIp.matched)
        assertFalse(sameIp.changed)

        val intruder = movedDesktop.copy(hostDeviceId = "foreign-desktop-id", hostAddress = "192.168.5.99")
        val rejected = LanDesktopDiscovery.applyEndpointRelocation(oldPaired, intruder)
        assertFalse(rejected.matched)
        assertFalse(rejected.changed)
        assertEquals("192.168.5.10:37277", rejected.host.endpoint)
    }

    @Test
    fun roundTripsUdpProbeAndUnicastAnnounceOverLoopback() {
        val loopback = InetAddress.getByName("127.0.0.1")
        val server = DatagramSocket(0, loopback)
        val port = server.localPort
        val ready = CountDownLatch(1)
        val responder = Thread {
            try {
                server.soTimeout = 2000
                ready.countDown()
                val buf = ByteArray(512)
                val req = DatagramPacket(buf, buf.size)
                server.receive(req)
                val probe = Json.parseToJsonElement(String(req.data, 0, req.length, Charsets.UTF_8)).jsonObject
                val nonce = probe["nonce"]!!.jsonPrimitive.content
                val reply = """{"kind":"memoweave_announce_v1","nonce":"$nonce","host_device_id":"pc-loop-1","host_name":"LoopPC","sync_port":37277,"protocol_version":1,"features":["mobile-schedule-v1"]}""".toByteArray(Charsets.UTF_8)
                server.send(DatagramPacket(reply, reply.size, req.address, req.port))
            } catch (_: Exception) {
            } finally {
                server.close()
            }
        }
        responder.start()
        assertTrue(ready.await(1, TimeUnit.SECONDS))

        val results = LanDesktopDiscovery.discoverDesktopsUdp(
            expectedDeviceId = "pc-loop-1",
            timeoutMs = 1200L,
            udpPort = port,
            targets = listOf(loopback),
        )
        responder.join(1500)
        assertEquals(1, results.size)
        assertEquals("pc-loop-1", results[0].hostDeviceId)
        assertEquals("LoopPC", results[0].hostName)
        assertEquals("127.0.0.1:37277", results[0].endpoint)
        assertNull(results[0].certificateDer)
        assertNull(results[0].certificateSha256)
        assertFalse(results[0].pairingActive)
    }

    @Test
    fun parsesCertPinAndPairingActiveAndPreservesBackwardCompatibility() {
        val certBytes = ByteArray(256) { (it * 13 + 5).toByte() }
        val certDer = java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(certBytes)
        val certSha = memoweave.syncwire.PinnedChannel.fingerprint(certBytes)

        // New v41 announce with cert pin + pairing_active=true
        val enriched = """
            {
              "kind": "memoweave_announce_v1",
              "nonce": "1122334455667788",
              "host_device_id": "desktop-41a",
              "host_name": "Studio-PC",
              "sync_port": 37277,
              "protocol_version": 1,
              "features": ["mobile-schedule-v1", "mobile-hotwords-v1"],
              "certificate_der": "$certDer",
              "certificate_sha256": "$certSha",
              "pairing_active": true
            }
        """.trimIndent().toByteArray(Charsets.UTF_8)

        val decodedNew = LanDesktopDiscovery.decodeAnnouncePacket(enriched, enriched.size, "1122334455667788")
        assertNotNull(decodedNew)
        assertEquals(certDer, decodedNew!!.certificate_der)
        assertEquals(certSha, decodedNew.certificate_sha256)
        assertTrue(decodedNew.pairing_active)

        // Old announce packet without cert/pairing fields still parses cleanly with safe defaults
        val legacy = """
            {
              "kind": "memoweave_announce_v1",
              "nonce": "1122334455667788",
              "host_device_id": "desktop-old",
              "host_name": "Legacy-PC",
              "sync_port": 37277,
              "protocol_version": 1
            }
        """.trimIndent().toByteArray(Charsets.UTF_8)
        val decodedOld = LanDesktopDiscovery.decodeAnnouncePacket(legacy, legacy.size, "1122334455667788")
        assertNotNull(decodedOld)
        assertNull(decodedOld!!.certificate_der)
        assertNull(decodedOld.certificate_sha256)
        assertFalse(decodedOld.pairing_active)

        // Candidate selection prefers pairingActive + valid cert, then falls back to any valid cert
        val noCert = DiscoveredDesktop("192.168.5.10", 37277, "d0", "OldPC", pairingActive = true)
        val idleWithCert = DiscoveredDesktop(
            "192.168.5.11", 37277, "d1", "IdlePC",
            certificateDer = certDer, certificateSha256 = certSha, pairingActive = false,
        )
        val activeWithCert = DiscoveredDesktop(
            "192.168.5.12", 37277, "d2", "ActivePC",
            certificateDer = certDer, certificateSha256 = certSha, pairingActive = true,
        )
        assertEquals(activeWithCert, LanDesktopDiscovery.selectPairingCandidate(listOf(noCert, idleWithCert, activeWithCert)))
        assertEquals(idleWithCert, LanDesktopDiscovery.selectPairingCandidate(listOf(noCert, idleWithCert)))
        assertNull(LanDesktopDiscovery.selectPairingCandidate(listOf(noCert)))
    }

    @Test
    fun udpLoopbackPropagatesCertificateAndPairingActiveFlag() {
        val certBytes = ByteArray(180) { (it * 7 + 1).toByte() }
        val certDer = java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(certBytes)
        val certSha = memoweave.syncwire.PinnedChannel.fingerprint(certBytes)
        val loopback = InetAddress.getByName("127.0.0.1")
        val server = DatagramSocket(0, loopback)
        val port = server.localPort
        val ready = CountDownLatch(1)
        val responder = Thread {
            try {
                server.soTimeout = 2000
                ready.countDown()
                val buf = ByteArray(512)
                val req = DatagramPacket(buf, buf.size)
                server.receive(req)
                val probe = Json.parseToJsonElement(String(req.data, 0, req.length, Charsets.UTF_8)).jsonObject
                val nonce = probe["nonce"]!!.jsonPrimitive.content
                val reply = """{"kind":"memoweave_announce_v1","nonce":"$nonce","host_device_id":"pc-41a","host_name":"PairPC","sync_port":37277,"protocol_version":1,"features":[],"certificate_der":"$certDer","certificate_sha256":"$certSha","pairing_active":true}""".toByteArray(Charsets.UTF_8)
                server.send(DatagramPacket(reply, reply.size, req.address, req.port))
            } catch (_: Exception) {
            } finally {
                server.close()
            }
        }
        responder.start()
        assertTrue(ready.await(1, TimeUnit.SECONDS))

        val results = LanDesktopDiscovery.discoverDesktopsUdp(
            expectedDeviceId = null,
            timeoutMs = 1500L,
            udpPort = port,
            targets = listOf(loopback),
            stopOnPairingActive = true,
        )
        responder.join(1500)
        assertEquals(1, results.size)
        assertEquals("pc-41a", results[0].hostDeviceId)
        assertEquals(certDer, results[0].certificateDer)
        assertEquals(certSha, results[0].certificateSha256)
        assertTrue(results[0].pairingActive)
        assertTrue(results[0].hasValidCertPin)
    }
}
