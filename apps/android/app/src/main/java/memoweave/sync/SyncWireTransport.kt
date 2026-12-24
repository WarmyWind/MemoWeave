package memoweave.sync

import android.net.InetAddresses
import android.os.SystemClock
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import memoweave.contracts.*
import memoweave.syncwire.*
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.util.Base64
import java.util.UUID

internal val BASELINE_SYNC_FEATURES: List<String> = listOf(
    "source-manifest-v1",
    "control-before-content-v1",
    "durable-receipts-v1",
    "audio-core-v1",
    "receipt-state-v1",
    "primary-clock-v1",
)

internal data class SyncHandshakeResult(
    val clock: ClockEstimate,
    val snapshot: SyncBody.ControlSnapshot,
)

class AmbiguousPairingHostException(
    val candidates: List<DiscoveredDesktop>,
    message: String,
) : IllegalStateException(message)

internal object SyncWireTransport {
    private const val PINNED_SHORT_CODE_PREFIX = "memoweave-pinned-short:v1:"
    private val staticJson = Json { classDiscriminator = "kind"; ignoreUnknownKeys = false }
    private val clockFormatter = DateTimeFormatter.ofPattern("HH:mm")
    private val sixDigitRegex = Regex("^[0-9]{6}$")

    fun formatFingerprintPrefix(sha256Hex: String?, prefixChars: Int = 16): String {
        val clean = sha256Hex?.trim()?.uppercase().orEmpty()
        if (clean.isEmpty()) return ""
        return clean.take(prefixChars).chunked(4).joinToString(" ")
    }

    fun formatAmbiguousPairingHostsMessage(candidates: List<DiscoveredDesktop>): String {
        val summary = candidates.take(2).joinToString("；") { host ->
            val name = host.hostName.trim().ifEmpty { host.hostAddress }.take(18)
            val fpShort = host.certificateSha256?.trim()?.uppercase()?.take(8).orEmpty()
            if (fpShort.isNotEmpty()) "$name(${host.hostAddress} 指纹$fpShort)" else "$name(${host.hostAddress})"
        }
        val suffix = if (candidates.size > 2) "等${candidates.size}台" else ""
        return "局域网发现 ${candidates.size} 台可配对电脑（$summary$suffix），请核对目标电脑或改用扫码配对"
    }

    fun normalizeSixDigitCode(rawInput: String): String? {
        val sb = StringBuilder(rawInput.length)
        for (ch in rawInput) {
            when {
                ch.isWhitespace() || ch == '-' || ch == '–' || ch == '—' -> continue
                ch in '\uFF10'..'\uFF19' -> sb.append(('0'.code + (ch.code - '\uFF10'.code)).toChar())
                else -> sb.append(ch)
            }
        }
        val normalized = sb.toString()
        return if (sixDigitRegex.matches(normalized)) normalized else null
    }

    fun isSixDigitPairingCode(rawInput: String): Boolean = normalizeSixDigitCode(rawInput) != null

    fun verifyShortCodeCandidate(
        candidate: DiscoveredDesktop,
        rawCode: String,
        parseNumericIp: (String) -> InetAddress = { ipText -> InetAddresses.parseNumericAddress(ipText) },
    ): NativeSyncClient.Companion.ParsedPairPayload {
        val sixDigits = normalizeSixDigitCode(rawCode)
            ?: throw IllegalArgumentException("请输入 6 位数字同步码")
        val endpoint = candidate.endpoint
        parseLanSocketAddress(endpoint, parseNumericIp)
        val certDer = candidate.certificateDer?.trim()
            ?: throw IllegalStateException("电脑端配对证书缺失")
        val expectedSha256 = candidate.certificateSha256?.trim()?.lowercase()
            ?: throw IllegalStateException("电脑端证书指纹缺失")
        val cert = try {
            Base64.getUrlDecoder().decode(certDer)
        } catch (_: IllegalArgumentException) {
            throw IllegalArgumentException("电脑端证书编码格式无效")
        }
        require(cert.isNotEmpty() && cert.size <= 8192) { "证书格式无效" }
        val actualSha256 = PinnedChannel.fingerprint(cert)
        require(actualSha256 == expectedSha256) { "证书指纹校验不通过" }
        val host = PairedHost(
            endpoint = endpoint,
            certificate = certDer,
            fingerprint = actualSha256,
            primaryDeviceId = candidate.hostDeviceId.trim().takeIf { it.isNotEmpty() },
        )
        return NativeSyncClient.Companion.ParsedPairPayload(host, cert, sixDigits)
    }

    fun resolveShortCodePairTarget(
        rawCode: String,
        discovered: List<DiscoveredDesktop>,
        parseNumericIp: (String) -> InetAddress = { ipText -> InetAddresses.parseNumericAddress(ipText) },
    ): NativeSyncClient.Companion.ParsedPairPayload {
        val sixDigits = normalizeSixDigitCode(rawCode)
            ?: throw IllegalArgumentException("请输入 6 位数字同步码")
        if (discovered.isEmpty()) {
            throw IOException("未在局域网发现织记电脑端，请确认手机和电脑在同一 Wi-Fi 且电脑端已开启同步")
        }
        val candidates = LanDesktopDiscovery.pairingCandidates(discovered)
        if (candidates.isEmpty()) {
            throw IllegalStateException("已发现局域网电脑，但电脑端未广播配对证书；请升级电脑端或改用扫码/粘贴完整配对码")
        }
        if (candidates.size > 1) {
            throw AmbiguousPairingHostException(
                candidates = candidates,
                message = formatAmbiguousPairingHostsMessage(candidates),
            )
        }
        return verifyShortCodeCandidate(candidates.single(), sixDigits, parseNumericIp)
    }

    fun encodePinnedShortCodePairing(
        candidate: DiscoveredDesktop,
        rawCode: String,
        parseNumericIp: (String) -> InetAddress = { ipText -> InetAddresses.parseNumericAddress(ipText) },
    ): String {
        val verified = verifyShortCodeCandidate(candidate, rawCode, parseNumericIp)
        val encEndpoint = java.net.URLEncoder.encode(verified.host.endpoint, Charsets.UTF_8.name())
        val encPrimary = java.net.URLEncoder.encode(verified.host.primaryDeviceId.orEmpty(), Charsets.UTF_8.name())
        return "$PINNED_SHORT_CODE_PREFIX$encEndpoint~${verified.token}~${verified.host.fingerprint}~${verified.host.certificate}~$encPrimary"
    }

    fun tryParsePinnedShortCodePairing(
        rawInput: String,
        parseNumericIp: (String) -> InetAddress = { ipText -> InetAddresses.parseNumericAddress(ipText) },
    ): NativeSyncClient.Companion.ParsedPairPayload? {
        val trimmed = rawInput.trim()
        if (!trimmed.startsWith(PINNED_SHORT_CODE_PREFIX)) return null
        val parts = trimmed.removePrefix(PINNED_SHORT_CODE_PREFIX).split('~')
        require(parts.size == 5) { "已选电脑配对信息不完整" }
        val endpoint = java.net.URLDecoder.decode(parts[0], Charsets.UTF_8.name())
        val sixDigits = normalizeSixDigitCode(parts[1])
            ?: throw IllegalArgumentException("请输入 6 位数字同步码")
        val expectedSha256 = parts[2].trim().lowercase()
        val certDer = parts[3].trim()
        val primaryDeviceId = java.net.URLDecoder.decode(parts[4], Charsets.UTF_8.name()).trim().takeIf { it.isNotEmpty() }
        parseLanSocketAddress(endpoint, parseNumericIp)
        val cert = try {
            Base64.getUrlDecoder().decode(certDer)
        } catch (_: IllegalArgumentException) {
            throw IllegalArgumentException("电脑端证书编码格式无效")
        }
        require(cert.isNotEmpty() && cert.size <= 8192) { "证书格式无效" }
        val actualSha256 = PinnedChannel.fingerprint(cert)
        require(actualSha256 == expectedSha256) { "证书指纹校验不通过" }
        val host = PairedHost(
            endpoint = endpoint,
            certificate = certDer,
            fingerprint = actualSha256,
            primaryDeviceId = primaryDeviceId,
        )
        return NativeSyncClient.Companion.ParsedPairPayload(host, cert, sixDigits)
    }

    fun parsePairingCode(rawInput: String): NativeSyncClient.Companion.ParsedPairPayload {
        val code = rawInput.trim()
        require(code.isNotEmpty() && code.toByteArray().size <= 16384) { "配对码为空或长度无效" }
        if (code.startsWith("memoweave://pair/2:") || code.startsWith("memoweave://pair/v2/")) {
            val compact = if (code.startsWith("memoweave://pair/2:")) {
                code.removePrefix("memoweave://pair/2:")
            } else {
                code.removePrefix("memoweave://pair/v2/")
            }
            val parts = compact.split('~')
            require(parts.size == 4) { "配对码字段不完整" }
            val endpoint = java.net.URLDecoder.decode(parts[0], Charsets.UTF_8.name())
            val token = parts[1]
            val expires = parts[2].toIntOrNull(if (code.startsWith("memoweave://pair/2:")) 36 else 10)
                ?: throw IllegalArgumentException("配对码有效期无效")
            val certDer = parts[3]
            require(expires in 1..300) { "配对码有效期无效" }
            require(Regex("[A-Za-z0-9_-]{43}").matches(token)) { "配对令牌格式无效" }
            val split = endpoint.lastIndexOf(':')
            require(split > 0) { "电脑地址格式无效" }
            val port = endpoint.substring(split + 1).toInt()
            require(port in 1..65535) { "电脑端口无效" }
            val cert = Base64.getUrlDecoder().decode(certDer)
            require(cert.isNotEmpty() && cert.size <= 8192) { "证书格式无效" }
            val fingerprint = PinnedChannel.fingerprint(cert)
            return NativeSyncClient.Companion.ParsedPairPayload(
                PairedHost(endpoint, certDer, fingerprint),
                cert,
                token,
            )
        }
        val raw = if (code.startsWith("memoweave://pair/")) {
            String(Base64.getUrlDecoder().decode(code.removePrefix("memoweave://pair/")), Charsets.UTF_8)
        } else {
            code
        }
        val qr = staticJson.parseToJsonElement(raw).jsonObject
        val requiredKeys = setOf(
            "schema_version",
            "endpoint",
            "certificate_der",
            "certificate_sha256",
            "token",
            "expires_in_seconds",
        )
        val allowedKeys = requiredKeys + "short_code"
        require(qr.keys.containsAll(requiredKeys) && qr.keys.all { it in allowedKeys }) {
            "配对码字段不完整或包含未知字段"
        }
        qr["short_code"]?.let { shortCodeElem ->
            val shortCodePrim = shortCodeElem.jsonPrimitive
            require(shortCodePrim.isString && sixDigitRegex.matches(shortCodePrim.content)) {
                "配对短码格式无效"
            }
        }
        require(
            qr["schema_version"]!!.jsonPrimitive.int == 1 &&
                qr["expires_in_seconds"]!!.jsonPrimitive.int in 1..300,
        ) {
            "配对码版本或有效期无效"
        }
        val token = qr["token"]!!.jsonPrimitive.content
        require(Regex("[A-Za-z0-9_-]{43}").matches(token)) { "配对令牌格式无效" }
        val endpoint = qr["endpoint"]!!.jsonPrimitive.content
        val split = endpoint.lastIndexOf(':')
        require(split > 0) { "电脑地址格式无效" }
        val port = endpoint.substring(split + 1).toInt()
        require(port in 1..65535) { "电脑端口无效" }
        val host = PairedHost(
            endpoint,
            qr["certificate_der"]!!.jsonPrimitive.content,
            qr["certificate_sha256"]!!.jsonPrimitive.content,
        )
        val cert = Base64.getUrlDecoder().decode(host.certificate)
        require(cert.isNotEmpty() && cert.size <= 8192) { "证书格式无效" }
        require(PinnedChannel.fingerprint(cert) == host.fingerprint) { "证书指纹校验不通过" }
        return NativeSyncClient.Companion.ParsedPairPayload(host, cert, token)
    }

    fun validatePairingCode(rawInput: String): String? = try {
        parsePairingCode(rawInput)
        null
    } catch (_: Exception) {
        "配对码格式无效，请在电脑「设置 → 采集与设备 → 手机配对与同步」重新生成并复制"
    }

    fun parseLanSocketAddress(endpoint: String): InetSocketAddress =
        parseLanSocketAddress(endpoint) { ipText -> InetAddresses.parseNumericAddress(ipText) }

    internal fun parseLanSocketAddress(
        endpoint: String,
        parseNumericIp: (String) -> InetAddress,
    ): InetSocketAddress {
        val split = endpoint.lastIndexOf(':')
        require(split > 0)
        val ipText = endpoint.substring(0, split).removePrefix("[").removeSuffix("]")
        val port = endpoint.substring(split + 1).toInt()
        require(port in 1..65535)
        val ip = parseNumericIp(ipText)
        val localIpv6 = ip.address.size == 16 && (ip.address[0].toInt() and 0xfe) == 0xfc
        require(ip.isSiteLocalAddress || ip.isLinkLocalAddress || ip.isLoopbackAddress || localIpv6)
        return InetSocketAddress(ip, port)
    }

    fun isRelocatableConnectError(error: IOException): Boolean =
        error is java.net.ConnectException ||
            error is java.net.SocketTimeoutException ||
            error is java.net.NoRouteToHostException ||
            error is java.net.SocketException

    fun featuresForBody(body: SyncBody, cacheReceipts: List<String> = emptyList()): List<String> =
        when (body) {
            is SyncBody.WorkQuery -> BASELINE_SYNC_FEATURES + WORK_VIEW_FEATURE
            is SyncBody.TimelineQuery -> BASELINE_SYNC_FEATURES + TIMELINE_VIEW_FEATURE
            is SyncBody.MobileChatSend, is SyncBody.MobileDraftSync, is SyncBody.MobileWorkQuery ->
                BASELINE_SYNC_FEATURES + MOBILE_CHAT_FEATURE
            is SyncBody.MobileKbQuery, is SyncBody.MobileKbMutate ->
                BASELINE_SYNC_FEATURES + MOBILE_KB_FEATURE
            is SyncBody.ControlApplied -> BASELINE_SYNC_FEATURES + cacheReceipts
            else -> BASELINE_SYNC_FEATURES
        }

    fun featuresWithExtra(extraFeature: String?): List<String> =
        if (extraFeature.isNullOrBlank()) BASELINE_SYNC_FEATURES else BASELINE_SYNC_FEATURES + extraFeature

    fun computeClockEstimate(
        t1Ms: Long,
        t2Ms: Long,
        t3Ms: Long,
        t4Ms: Long,
        rttMs: Long,
        receivedUncertaintyMs: Long,
        sentUncertaintyMs: Long,
        elapsedMs: Long,
        bootId: String,
    ): ClockEstimate {
        require(rttMs in 0..10000)
        require(t3Ms >= t2Ms && t3Ms - t2Ms <= rttMs + 1000)
        return ClockEstimate(
            ((t2Ms - t1Ms) + (t3Ms - t4Ms)) / 2,
            (rttMs + receivedUncertaintyMs + sentUncertaintyMs) / 2 + 1,
            elapsedMs,
            bootId,
        )
    }

    fun nowTimeMark(): TimeMark = TimeMark(ZoneId.systemDefault().id, 0, Instant.now().toString())

    fun clockNowHHmm(): String = ZonedDateTime.now().format(clockFormatter)
}

internal class SyncSessionTransport(
    private val channel: PinnedChannel,
    private val codec: SyncWireCodec,
    val deviceId: String,
    val bootId: String,
    val sessionId: String,
    private val current: () -> Boolean,
    initialHost: PairedHost,
    private val onBindPrimary: (String) -> PairedHost,
) {
    var host: PairedHost = initialHost
        private set
    private var authorityBound: Boolean = false

    val supportsCacheReceipts: Boolean
        get() = channel.supportsCacheReceipts

    fun checkCurrent() {
        check(current())
    }

    fun setReadTimeout(timeoutMs: Int) {
        channel.setReadTimeout(timeoutMs)
    }

    fun send(body: SyncBody, cacheReceipts: List<String> = emptyList()) {
        check(current())
        val features = SyncWireTransport.featuresForBody(body, cacheReceipts)
        val message = SyncMessage(body, deviceId, UUID.randomUUID().toString(), features, 1, sessionId)
        channel.send(codec.encode(message).toByteArray(Charsets.UTF_8))
    }

    fun sendRawEncoded(encodedJson: String) {
        check(current())
        channel.send(encodedJson.toByteArray(Charsets.UTF_8))
    }

    fun sendBinaryChunk(chunk: ByteArray) {
        check(current())
        channel.send(chunk)
    }

    fun receiveRawText(): String {
        val raw = channel.receive()
        val text = try {
            raw.toString(Charsets.UTF_8)
        } finally {
            raw.fill(0)
        }
        check(current())
        return text
    }

    fun verifyEnvelopeHeader(envelopeSessionId: String, envelopeDeviceId: String) {
        require(envelopeSessionId == sessionId && envelopeDeviceId != deviceId)
        require(host.primaryDeviceId == null || host.primaryDeviceId == envelopeDeviceId)
    }

    fun receive(): SyncMessage {
        val raw = channel.receive()
        val message = try {
            codec.decode(raw.toString(Charsets.UTF_8))
        } finally {
            raw.fill(0)
        }
        check(current())
        verifyEnvelopeHeader(message.session_id, message.device_id)
        if (!authorityBound) {
            host = onBindPrimary(message.device_id)
            authorityBound = true
        }
        return message
    }

    fun performHandshakeAndClockSync(
        certificateEncoded: ByteArray,
        advertisedControl: ControlVersion,
    ): SyncHandshakeResult {
        send(
            SyncBody.Hello(
                bootId,
                advertisedControl,
                DeviceIdentity(PinnedChannel.fingerprint(certificateEncoded), deviceId, DeviceRole.PHONE),
            ),
        )
        val probeId = UUID.randomUUID().toString()
        val probeTime = SyncWireTransport.nowTimeMark()
        val probeElapsed = SystemClock.elapsedRealtime()
        send(SyncBody.ClockProbe(probeId, bootId, probeTime))

        var clock: ClockEstimate? = null
        var snapshot: SyncBody.ControlSnapshot? = null
        repeat(32) {
            if (clock != null && snapshot != null) return@repeat
            when (val body = receive().body) {
                is SyncBody.ClockReply -> {
                    require(body.probe_id == probeId && body.sender_time == probeTime)
                    val elapsed = SystemClock.elapsedRealtime()
                    val rtt = elapsed - probeElapsed
                    val t1 = Instant.parse(probeTime.utc).toEpochMilli()
                    val t2 = Instant.parse(body.receiver_received.utc).toEpochMilli()
                    val t3 = Instant.parse(body.receiver_sent.utc).toEpochMilli()
                    val t4 = System.currentTimeMillis()
                    clock = SyncWireTransport.computeClockEstimate(
                        t1Ms = t1,
                        t2Ms = t2,
                        t3Ms = t3,
                        t4Ms = t4,
                        rttMs = rtt,
                        receivedUncertaintyMs = body.receiver_received.uncertainty_ms,
                        sentUncertaintyMs = body.receiver_sent.uncertainty_ms,
                        elapsedMs = elapsed,
                        bootId = bootId,
                    )
                }
                is SyncBody.ControlSnapshot -> snapshot = body
                is SyncBody.ClockProbe -> {
                    val received = SyncWireTransport.nowTimeMark()
                    val sent = SyncWireTransport.nowTimeMark()
                    val position = MonotonicStamp(bootId, deviceId, SystemClock.elapsedRealtime())
                    send(
                        SyncBody.ClockReply(
                            probe_id = body.probe_id,
                            receiver_boot = bootId,
                            receiver_received = received,
                            receiver_sent = sent,
                            sender_time = body.sender_time,
                            receiver_monotonic = position,
                        ),
                    )
                }
                is SyncBody.Hello -> require(
                    body.identity.role == DeviceRole.PRIMARY &&
                        body.identity.certificate_sha256 == host.fingerprint,
                )
                else -> error("content before controls")
            }
        }
        return SyncHandshakeResult(
            clock = requireNotNull(clock),
            snapshot = requireNotNull(snapshot),
        )
    }
}
