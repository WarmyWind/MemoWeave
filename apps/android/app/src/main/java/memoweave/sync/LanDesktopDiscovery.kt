package memoweave.sync

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.SocketTimeoutException
import java.security.SecureRandom
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

const val LAN_DISCOVERY_UDP_PORT = 43918
const val LAN_DISCOVERY_PROBE_KIND = "memoweave_discover_v1"
const val LAN_DISCOVERY_ANNOUNCE_KIND = "memoweave_announce_v1"
const val LAN_DISCOVERY_MAX_PROBE_BYTES = 512
const val LAN_DISCOVERY_MAX_ANNOUNCE_BYTES = 4096
const val LAN_NSD_SERVICE_TYPE = "_memoweave._tcp."
const val DEFAULT_PAIRING_COLLECTION_WINDOW_MS = 600L

@Serializable
data class LanDiscoverProbe(
    val kind: String = LAN_DISCOVERY_PROBE_KIND,
    val nonce: String,
)

@Serializable
data class LanAnnouncePayload(
    val kind: String,
    val nonce: String,
    val host_device_id: String,
    val host_name: String = "",
    val sync_port: Int,
    val protocol_version: Int = 1,
    val features: List<String> = emptyList(),
    val certificate_der: String? = null,
    val certificate_sha256: String? = null,
    val pairing_active: Boolean = false,
)

data class DiscoveredDesktop(
    val hostAddress: String,
    val syncPort: Int,
    val hostDeviceId: String,
    val hostName: String,
    val protocolVersion: Int = 1,
    val features: List<String> = emptyList(),
    val viaNsd: Boolean = false,
    val certificateDer: String? = null,
    val certificateSha256: String? = null,
    val pairingActive: Boolean = false,
) {
    val endpoint: String
        get() = formatLanEndpoint(hostAddress, syncPort)

    val hasValidCertPin: Boolean
        get() = !certificateDer.isNullOrBlank() && !certificateSha256.isNullOrBlank()
}

data class EndpointRelocationResult(
    val matched: Boolean,
    val changed: Boolean,
    val host: PairedHost,
)

fun formatLanEndpoint(hostAddress: String, syncPort: Int): String {
    val clean = hostAddress.trim().removePrefix("[").removeSuffix("]")
    return if (clean.contains(':')) "[$clean]:$syncPort" else "$clean:$syncPort"
}

object LanDesktopDiscovery {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val random = SecureRandom()
    private val nonceRegex = Regex("^[0-9a-fA-F]{8,64}$")

    fun generateNonce(): String {
        val bytes = ByteArray(8)
        random.nextBytes(bytes)
        return bytes.joinToString("") { "%02x".format(it) }
    }

    fun encodeDiscoverProbe(nonce: String = generateNonce()): ByteArray {
        val clean = nonce.trim()
        require(nonceRegex.matches(clean)) { "Invalid discovery nonce" }
        val payload = json.encodeToString(LanDiscoverProbe(kind = LAN_DISCOVERY_PROBE_KIND, nonce = clean))
        val bytes = payload.toByteArray(Charsets.UTF_8)
        require(bytes.size <= LAN_DISCOVERY_MAX_PROBE_BYTES) { "Discovery probe exceeds $LAN_DISCOVERY_MAX_PROBE_BYTES bytes" }
        return bytes
    }

    fun decodeAnnouncePacket(
        rawBytes: ByteArray,
        length: Int = rawBytes.size,
        expectedNonce: String? = null,
    ): LanAnnouncePayload? {
        if (length <= 0 || length > LAN_DISCOVERY_MAX_ANNOUNCE_BYTES || length > rawBytes.size) return null
        val text = runCatching { String(rawBytes, 0, length, Charsets.UTF_8).trim() }.getOrNull() ?: return null
        if (text.isEmpty() || !text.startsWith("{")) return null
        val decoded = runCatching { json.decodeFromString<LanAnnouncePayload>(text) }.getOrNull() ?: return null
        if (decoded.kind != LAN_DISCOVERY_ANNOUNCE_KIND) return null
        if (decoded.protocol_version != 1) return null
        if (decoded.sync_port !in 1..65535) return null
        if (decoded.host_device_id.isBlank()) return null
        if (expectedNonce != null && decoded.nonce != expectedNonce) return null
        return decoded
    }

    fun isMatchingPairedHost(announce: LanAnnouncePayload, expectedDeviceId: String?): Boolean {
        val expected = expectedDeviceId?.trim().orEmpty()
        if (expected.isEmpty()) return false
        return announce.host_device_id.trim() == expected
    }

    fun isLanReachableAddress(address: InetAddress?): Boolean {
        if (address == null) return false
        val raw = address.address
        val localIpv6 = raw.size == 16 && (raw[0].toInt() and 0xfe) == 0xfc
        return address.isSiteLocalAddress || address.isLinkLocalAddress || address.isLoopbackAddress || localIpv6
    }

    fun applyEndpointRelocation(
        current: PairedHost,
        discovered: DiscoveredDesktop,
    ): EndpointRelocationResult {
        val expected = current.primaryDeviceId?.trim().orEmpty()
        if (expected.isEmpty() || expected != discovered.hostDeviceId.trim() || discovered.syncPort !in 1..65535) {
            return EndpointRelocationResult(matched = false, changed = false, host = current)
        }
        val cleanAddr = discovered.hostAddress.trim()
        if (cleanAddr.isEmpty()) {
            return EndpointRelocationResult(matched = false, changed = false, host = current)
        }
        val nextEndpoint = formatLanEndpoint(cleanAddr, discovered.syncPort)
        val changed = nextEndpoint != current.endpoint
        return EndpointRelocationResult(
            matched = true,
            changed = changed,
            host = if (changed) current.copy(endpoint = nextEndpoint) else current,
        )
    }

    /**
     * Parses a strict numeric IPv4 literal (`a.b.c.d` or `a.b.c.d:port`) into an [InetAddress]
     * using [InetAddress.getByAddress] with zero synchronous DNS resolution, accepting ONLY
     * private/link-local/loopback LAN-reachable addresses. Rejects hostnames, IPv6, and public IPs.
     */
    internal fun parseNumericLanIpv4Endpoint(endpoint: String?): InetAddress? {
        val trimmed = endpoint?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        if (trimmed.startsWith("[") || trimmed.contains(']')) return null
        val firstColon = trimmed.indexOf(':')
        val hostPart = if (firstColon >= 0) {
            // Multiple colons indicate bare IPv6 or malformed input; reject without DNS lookup.
            if (trimmed.indexOf(':', firstColon + 1) >= 0) return null
            val portStr = trimmed.substring(firstColon + 1)
            val port = portStr.toIntOrNull() ?: return null
            if (port !in 1..65535) return null
            trimmed.substring(0, firstColon)
        } else {
            trimmed
        }
        val parts = hostPart.split('.')
        if (parts.size != 4) return null
        val octets = ByteArray(4)
        for (i in 0 until 4) {
            val part = parts[i]
            if (part.isEmpty() || part.length > 3 || !part.all { it in '0'..'9' }) return null
            val value = part.toIntOrNull() ?: return null
            if (value !in 0..255) return null
            octets[i] = value.toByte()
        }
        val addr = runCatching { InetAddress.getByAddress(octets) }.getOrNull() ?: return null
        return if (isLanReachableAddress(addr)) addr else null
    }

    fun collectBroadcastTargets(lastKnownEndpoint: String? = null): List<InetAddress> {
        val out = linkedMapOf<String, InetAddress>()
        // Probe the last-known private LAN unicast IPv4 first (zero DNS lookup) so mesh/enterprise
        // Wi-Fi routers that block 255.255.255.255 broadcast still resolve the paired Desktop in < 5ms.
        parseNumericLanIpv4Endpoint(lastKnownEndpoint)?.let { addr ->
            addr.hostAddress?.let { out[it] = addr }
        }
        runCatching {
            val global = InetAddress.getByAddress(byteArrayOf(-1, -1, -1, -1))
            out.putIfAbsent(global.hostAddress ?: "255.255.255.255", global)
        }
        runCatching {
            val ifaces = NetworkInterface.getNetworkInterfaces() ?: return@runCatching
            while (ifaces.hasMoreElements()) {
                val iface = ifaces.nextElement()
                if (!iface.isUp || iface.isLoopback) continue
                for (addr in iface.interfaceAddresses) {
                    val bcast = addr.broadcast ?: continue
                    if (bcast is Inet4Address) {
                        out.putIfAbsent(bcast.hostAddress ?: continue, bcast)
                    }
                }
            }
        }
        return out.values.toList()
    }

    internal fun discoveryDedupeKey(desktop: DiscoveredDesktop): String =
        "${desktop.hostDeviceId.trim()}|${desktop.endpoint.trim().lowercase()}|${desktop.certificateSha256.orEmpty().trim().lowercase()}"

    fun discoverDesktopsUdp(
        expectedDeviceId: String? = null,
        timeoutMs: Long = 1800L,
        udpPort: Int = LAN_DISCOVERY_UDP_PORT,
        targets: List<InetAddress>? = null,
        stopOnPairingActive: Boolean = false,
        pairingCollectionWindowMs: Long = DEFAULT_PAIRING_COLLECTION_WINDOW_MS,
        lastKnownEndpoint: String? = null,
    ): List<DiscoveredDesktop> {
        val boundedTimeout = timeoutMs.coerceIn(200L, 10_000L)
        val boundedPairingWindow = pairingCollectionWindowMs.coerceIn(250L, boundedTimeout)
        val nonce = generateNonce()
        val probeBytes = encodeDiscoverProbe(nonce)
        val sendTargets = targets?.takeIf { it.isNotEmpty() } ?: collectBroadcastTargets(lastKnownEndpoint)
        if (sendTargets.isEmpty()) return emptyList()
        val found = linkedMapOf<String, DiscoveredDesktop>()
        val socket = runCatching {
            DatagramSocket().apply {
                broadcast = true
                reuseAddress = true
            }
        }.getOrNull() ?: return emptyList()
        try {
            fun broadcastOnce() {
                for (target in sendTargets) {
                    runCatching {
                        socket.send(DatagramPacket(probeBytes, probeBytes.size, target, udpPort))
                    }
                }
            }
            val started = System.currentTimeMillis()
            var deadline = started + boundedTimeout
            val retryAt = started + (boundedTimeout / 3L).coerceAtLeast(250L)
            var retried = false
            var pairingWindowArmed = false
            broadcastOnce()
            val buf = ByteArray(LAN_DISCOVERY_MAX_ANNOUNCE_BYTES)
            while (true) {
                val now = System.currentTimeMillis()
                val remaining = deadline - now
                if (remaining <= 0L) break
                if (!retried && now >= retryAt && found.isEmpty()) {
                    retried = true
                    broadcastOnce()
                }
                socket.soTimeout = remaining.coerceAtMost(200L).toInt().coerceAtLeast(50)
                val packet = DatagramPacket(buf, buf.size)
                try {
                    socket.receive(packet)
                } catch (_: SocketTimeoutException) {
                    continue
                } catch (_: java.net.PortUnreachableException) {
                    continue
                } catch (_: Exception) {
                    break
                }
                val sender = packet.address ?: continue
                if (!isLanReachableAddress(sender)) continue
                val announce = decodeAnnouncePacket(packet.data, packet.length, expectedNonce = nonce) ?: continue
                val hostIp = sender.hostAddress?.substringBefore('%') ?: continue
                val desktop = DiscoveredDesktop(
                    hostAddress = hostIp,
                    syncPort = announce.sync_port,
                    hostDeviceId = announce.host_device_id.trim(),
                    hostName = announce.host_name.trim().ifEmpty { hostIp },
                    protocolVersion = announce.protocol_version,
                    features = announce.features,
                    viaNsd = false,
                    certificateDer = announce.certificate_der?.trim()?.takeIf { it.isNotEmpty() },
                    certificateSha256 = announce.certificate_sha256?.trim()?.lowercase()?.takeIf { it.isNotEmpty() },
                    pairingActive = announce.pairing_active,
                )
                found[discoveryDedupeKey(desktop)] = desktop
                if (!expectedDeviceId.isNullOrBlank() && isMatchingPairedHost(announce, expectedDeviceId)) {
                    break
                }
                if (stopOnPairingActive && desktop.pairingActive && desktop.hasValidCertPin && !pairingWindowArmed) {
                    // Never stop immediately on the first pairing_active UDP packet (anti-MITM race protection):
                    // keep listening for a bounded collection window so all responding LAN hosts are collected.
                    pairingWindowArmed = true
                    val windowDeadline = System.currentTimeMillis() + boundedPairingWindow
                    if (windowDeadline < deadline) {
                        deadline = windowDeadline
                    }
                }
            }
        } finally {
            runCatching { socket.close() }
        }
        return found.values.toList()
    }

    @Suppress("DEPRECATION")
    fun discoverDesktopsNsd(
        context: Context,
        expectedDeviceId: String? = null,
        timeoutMs: Long = 1200L,
    ): List<DiscoveredDesktop> {
        val manager = runCatching {
            context.applicationContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
        }.getOrNull() ?: return emptyList()
        val bounded = timeoutMs.coerceIn(250L, 5_000L)
        val collected = CopyOnWriteArrayList<DiscoveredDesktop>()
        val matchedLatch = CountDownLatch(1)
        val listener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String?, errorCode: Int) {}
            override fun onStopDiscoveryFailed(serviceType: String?, errorCode: Int) {}
            override fun onDiscoveryStarted(serviceType: String?) {}
            override fun onDiscoveryStopped(serviceType: String?) {}
            override fun onServiceLost(serviceInfo: NsdServiceInfo?) {}
            override fun onServiceFound(serviceInfo: NsdServiceInfo?) {
                val info = serviceInfo ?: return
                runCatching {
                    manager.resolveService(info, object : NsdManager.ResolveListener {
                        override fun onResolveFailed(si: NsdServiceInfo?, errorCode: Int) {}
                        override fun onServiceResolved(resolved: NsdServiceInfo) {
                            val host = resolved.host ?: return
                            if (!isLanReachableAddress(host)) return
                            val port = resolved.port
                            if (port !in 1..65535) return
                            val attrs = resolved.attributes
                            val devId = (attrs["host_device_id"] ?: attrs["device_id"])
                                ?.toString(Charsets.UTF_8)?.trim().orEmpty()
                            if (devId.isEmpty()) return
                            val hostName = attrs["host_name"]?.toString(Charsets.UTF_8)?.trim()
                                ?.takeIf { it.isNotEmpty() } ?: resolved.serviceName.orEmpty().ifBlank { host.hostAddress ?: "" }
                            val featuresRaw = attrs["features"]?.toString(Charsets.UTF_8).orEmpty()
                            val features = featuresRaw.split(',').map { it.trim() }.filter { it.isNotEmpty() }
                            val certDer = attrs["certificate_der"]?.toString(Charsets.UTF_8)?.trim()?.takeIf { it.isNotEmpty() }
                            val certSha256 = attrs["certificate_sha256"]?.toString(Charsets.UTF_8)?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
                            val pairingActive = attrs["pairing_active"]?.toString(Charsets.UTF_8)?.trim()?.equals("true", ignoreCase = true) == true
                            val ip = host.hostAddress?.substringBefore('%') ?: return
                            val desktop = DiscoveredDesktop(
                                hostAddress = ip,
                                syncPort = port,
                                hostDeviceId = devId,
                                hostName = hostName,
                                protocolVersion = 1,
                                features = features,
                                viaNsd = true,
                                certificateDer = certDer,
                                certificateSha256 = certSha256,
                                pairingActive = pairingActive,
                            )
                            val dedupeKey = discoveryDedupeKey(desktop)
                            if (collected.none { discoveryDedupeKey(it) == dedupeKey }) {
                                collected.add(desktop)
                            }
                            if (!expectedDeviceId.isNullOrBlank() && devId == expectedDeviceId.trim()) {
                                matchedLatch.countDown()
                            }
                        }
                    })
                }
            }
        }
        val started = runCatching {
            manager.discoverServices(LAN_NSD_SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
            true
        }.getOrDefault(false)
        if (!started) return emptyList()
        try {
            matchedLatch.await(bounded, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        } finally {
            runCatching { manager.stopServiceDiscovery(listener) }
        }
        return collected.toList()
    }

    fun discoverDesktopOnLan(
        expectedDeviceId: String?,
        timeoutMs: Long = 1800L,
        context: Context? = null,
        lastKnownEndpoint: String? = null,
    ): DiscoveredDesktop? {
        val lock = acquireMulticastLock(context)
        try {
            val udpResults = discoverDesktopsUdp(
                expectedDeviceId = expectedDeviceId,
                timeoutMs = timeoutMs,
                lastKnownEndpoint = lastKnownEndpoint,
            )
            val udpPick = selectCandidate(udpResults, expectedDeviceId)
            if (udpPick != null) return udpPick
            if (context != null) {
                val nsdResults = discoverDesktopsNsd(
                    context = context,
                    expectedDeviceId = expectedDeviceId,
                    timeoutMs = minOf(timeoutMs, 1200L),
                )
                return selectCandidate(nsdResults, expectedDeviceId)
            }
            return null
        } finally {
            releaseMulticastLock(lock)
        }
    }

    fun discoverAllDesktopsOnLan(
        context: Context? = null,
        timeoutMs: Long = 1800L,
    ): List<DiscoveredDesktop> {
        val lock = acquireMulticastLock(context)
        try {
            val merged = linkedMapOf<String, DiscoveredDesktop>()
            discoverDesktopsUdp(expectedDeviceId = null, timeoutMs = timeoutMs).forEach {
                merged[discoveryDedupeKey(it)] = it
            }
            if (merged.isEmpty() && context != null) {
                discoverDesktopsNsd(context = context, expectedDeviceId = null, timeoutMs = minOf(timeoutMs, 1200L)).forEach {
                    merged.putIfAbsent(discoveryDedupeKey(it), it)
                }
            }
            return merged.values.toList()
        } finally {
            releaseMulticastLock(lock)
        }
    }

    fun pairingCandidates(candidates: List<DiscoveredDesktop>): List<DiscoveredDesktop> {
        val unique = linkedMapOf<String, DiscoveredDesktop>()
        for (candidate in candidates) {
            if (!candidate.hasValidCertPin) continue
            unique[discoveryDedupeKey(candidate)] = candidate
        }
        val active = unique.values.filter { it.pairingActive }
        return if (active.isNotEmpty()) active else unique.values.toList()
    }

    fun selectPairingCandidate(candidates: List<DiscoveredDesktop>): DiscoveredDesktop? =
        pairingCandidates(candidates).singleOrNull()

    fun discoverPairingDesktopsOnLan(
        context: Context? = null,
        timeoutMs: Long = 2400L,
        pairingCollectionWindowMs: Long = DEFAULT_PAIRING_COLLECTION_WINDOW_MS,
    ): List<DiscoveredDesktop> {
        val lock = acquireMulticastLock(context)
        return try {
            discoverDesktopsUdp(
                expectedDeviceId = null,
                timeoutMs = timeoutMs,
                stopOnPairingActive = true,
                pairingCollectionWindowMs = pairingCollectionWindowMs,
            )
        } finally {
            releaseMulticastLock(lock)
        }
    }

    private fun selectCandidate(candidates: List<DiscoveredDesktop>, expectedDeviceId: String?): DiscoveredDesktop? {
        val expected = expectedDeviceId?.trim().orEmpty()
        return if (expected.isNotEmpty()) {
            candidates.firstOrNull { it.hostDeviceId == expected }
        } else {
            candidates.firstOrNull()
        }
    }

    private fun acquireMulticastLock(context: Context?): WifiManager.MulticastLock? {
        if (context == null) return null
        return runCatching {
            val wifi = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
            wifi?.createMulticastLock("memoweave-lan-discover")?.apply {
                setReferenceCounted(false)
                acquire()
            }
        }.getOrNull()
    }

    private fun releaseMulticastLock(lock: WifiManager.MulticastLock?) {
        runCatching { if (lock?.isHeld == true) lock.release() }
    }
}
