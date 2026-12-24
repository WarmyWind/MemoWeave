package memoweave.update

import android.content.Context
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.math.BigInteger
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.Base64
import java.util.Locale
import java.util.TimeZone
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

data class MirrorNodeInfo(
    val id: String,
    val label: String,
    val region: String,
    val kind: String,
    val prefix: String,
    val priority: Int,
    val latencyMs: Long? = null,
    val reachable: Boolean? = null,
)

data class ResolvedMirrorRoute(
    val nodeId: String,
    val nodeLabel: String,
    val isDirect: Boolean,
    val url: String,
)

data class MirrorProbeSnapshot(
    val probedAtMs: Long,
    val latencies: Map<String, Long?>,
    val bestAutoId: String,
)

object Ed25519ManifestVerifier {
    private val P = BigInteger.ONE.shiftLeft(255).subtract(BigInteger.valueOf(19))
    private val L = BigInteger.ONE.shiftLeft(252).add(BigInteger("27742317777372353535851937790883648493"))
    private val D = BigInteger.valueOf(-121665)
        .multiply(BigInteger.valueOf(121666).modInverse(P))
        .mod(P)
    private val I = BigInteger.valueOf(2).modPow(P.subtract(BigInteger.ONE).shiftRight(2), P)
    private val TWO = BigInteger.valueOf(2)
    private val EIGHT = BigInteger.valueOf(8)
    private val IDENTITY = Point(BigInteger.ZERO, BigInteger.ONE, BigInteger.ONE, BigInteger.ZERO)

    private data class Point(val x: BigInteger, val y: BigInteger, val z: BigInteger, val t: BigInteger)

    private val BASE: Point by lazy {
        val by = BigInteger.valueOf(4).multiply(BigInteger.valueOf(5).modInverse(P)).mod(P)
        val bx = recoverX(by, 0) ?: error("Invalid Ed25519 base point")
        Point(bx, by, BigInteger.ONE, bx.multiply(by).mod(P))
    }

    private fun recoverX(y: BigInteger, sign: Int): BigInteger? {
        if (y >= P) return null
        val y2 = y.multiply(y).mod(P)
        val u = y2.subtract(BigInteger.ONE).mod(P)
        val v = D.multiply(y2).add(BigInteger.ONE).mod(P)
        val x2 = u.multiply(v.modInverse(P)).mod(P)
        if (x2 == BigInteger.ZERO) return if (sign == 0) BigInteger.ZERO else null
        var x = x2.modPow(P.add(BigInteger.valueOf(3)).shiftRight(3), P)
        if (x.multiply(x).subtract(x2).mod(P) != BigInteger.ZERO) {
            x = x.multiply(I).mod(P)
            if (x.multiply(x).subtract(x2).mod(P) != BigInteger.ZERO) return null
        }
        if ((if (x.testBit(0)) 1 else 0) != sign) x = P.subtract(x)
        return x
    }

    private fun pointAdd(p1: Point, p2: Point): Point {
        val a = p1.y.subtract(p1.x).multiply(p2.y.subtract(p2.x)).mod(P)
        val b = p1.y.add(p1.x).multiply(p2.y.add(p2.x)).mod(P)
        val c = p1.t.multiply(TWO).multiply(D).multiply(p2.t).mod(P)
        val d = p1.z.multiply(TWO).multiply(p2.z).mod(P)
        val e = b.subtract(a).mod(P)
        val f = d.subtract(c).mod(P)
        val g = d.add(c).mod(P)
        val h = b.add(a).mod(P)
        return Point(
            e.multiply(f).mod(P),
            g.multiply(h).mod(P),
            f.multiply(g).mod(P),
            e.multiply(h).mod(P),
        )
    }

    private fun scalarMult(scalar: BigInteger, pt: Point): Point {
        var s = scalar
        var res = IDENTITY
        var cur = pt
        while (s > BigInteger.ZERO) {
            if (s.testBit(0)) res = pointAdd(res, cur)
            cur = pointAdd(cur, cur)
            s = s.shiftRight(1)
        }
        return res
    }

    private fun pointEqual(p1: Point, p2: Point): Boolean {
        val xEq = p1.x.multiply(p2.z).subtract(p2.x.multiply(p1.z)).mod(P) == BigInteger.ZERO
        val yEq = p1.y.multiply(p2.z).subtract(p2.y.multiply(p1.z)).mod(P) == BigInteger.ZERO
        return xEq && yEq
    }

    private fun decodeLittleEndian(bytes: ByteArray): BigInteger {
        val be = ByteArray(bytes.size)
        for (i in bytes.indices) be[bytes.size - 1 - i] = bytes[i]
        return BigInteger(1, be)
    }

    private fun decodePoint(raw: ByteArray): Point? {
        if (raw.size != 32) return null
        val sign = (raw[31].toInt() ushr 7) and 1
        val copy = raw.copyOf()
        copy[31] = (copy[31].toInt() and 0x7F).toByte()
        val y = decodeLittleEndian(copy)
        val x = recoverX(y, sign) ?: return null
        return Point(x, y, BigInteger.ONE, x.multiply(y).mod(P))
    }

    fun canonicalPayload(version: String, sha256: String, url: String): ByteArray =
        "${version.trim()}\n${sha256.trim()}\n${url.trim()}".toByteArray(Charsets.UTF_8)

    fun verifyBase64(pubKeyB64: String, version: String, sha256: String, url: String, sigB64: String): Boolean {
        val pub = runCatching { Base64.getDecoder().decode(pubKeyB64.trim()) }.getOrNull() ?: return false
        val sig = runCatching { Base64.getDecoder().decode(sigB64.trim()) }.getOrNull() ?: return false
        return verify(pub, canonicalPayload(version, sha256, url), sig)
    }

    fun verify(publicKey: ByteArray, message: ByteArray, signature: ByteArray): Boolean {
        if (publicKey.size != 32 || signature.size != 64) return false
        val aPt = decodePoint(publicKey) ?: return false
        val rBytes = signature.copyOfRange(0, 32)
        val sBytes = signature.copyOfRange(32, 64)
        val rPt = decodePoint(rBytes) ?: return false
        if (pointEqual(scalarMult(EIGHT, aPt), IDENTITY) || pointEqual(scalarMult(EIGHT, rPt), IDENTITY)) {
            return false
        }
        val s = decodeLittleEndian(sBytes)
        if (s >= L) return false
        val md = MessageDigest.getInstance("SHA-512")
        md.update(rBytes)
        md.update(publicKey)
        md.update(message)
        val k = decodeLittleEndian(md.digest()).mod(L)
        val lhs = scalarMult(s, BASE)
        val rhs = pointAdd(rPt, scalarMult(k, aPt))
        return pointEqual(lhs, rhs)
    }
}

object DownloadMirrorRouter {
    private const val PREFS_NAME = "memoweave-download-mirrors"
    private const val KEY_MODE = "mirror_mode"
    private const val KEY_CUSTOM_PREFIX = "custom_prefix"
    private const val KEY_REMOTE_JSON = "remote_mirrors_json"
    private const val KEY_REMOTE_FETCHED_MS = "remote_mirrors_fetched_ms"
    private const val REMOTE_MIRRORS_URL =
        "https://raw.githubusercontent.com/WarmyWind/MemoWeave/main/packaging/mirrors.json"
    private const val PROBE_CACHE_TTL_MS = 30L * 60L * 1000L
    private const val REMOTE_CACHE_TTL_MS = 12L * 60L * 60L * 1000L
    private const val DIRECT_FAST_PATH_MS = 650L

    private val jsonParser = Json { ignoreUnknownKeys = true }
    @Volatile
    private var cachedProbe: MirrorProbeSnapshot? = null

    val builtinNodes: List<MirrorNodeInfo> = listOf(
        MirrorNodeInfo("cn-edgeone", "中国大陆加速 · EdgeOne", "cn", "github_prefix", "https://edgeone.gh-proxy.org/", 10),
        MirrorNodeInfo("cn-ghproxy-org", "中国大陆加速 · 主线", "cn", "github_prefix", "https://gh-proxy.org/", 20),
        MirrorNodeInfo("cn-cdn", "中国大陆加速 · CDN", "cn", "github_prefix", "https://cdn.gh-proxy.org/", 30),
        MirrorNodeInfo("cn-hk", "中国香港加速节点", "cn", "github_prefix", "https://hk.gh-proxy.org/", 40),
        MirrorNodeInfo("cn-ghproxy-com", "中国大陆加速 · 备用", "cn", "github_prefix", "https://gh-proxy.com/", 50),
        MirrorNodeInfo("github-direct", "GitHub 官方直连", "global", "direct", "", 100),
    )

    fun detectChinaMainlandHint(): Boolean {
        val tz = TimeZone.getDefault()
        if (tz.rawOffset == 8 * 3600 * 1000 || tz.id.equals("Asia/Shanghai", ignoreCase = true)) {
            return true
        }
        val locale = Locale.getDefault()
        return locale.country.equals("CN", ignoreCase = true)
    }

    fun isGithubAcceleratableUrl(url: String): Boolean {
        val lower = url.trim().lowercase(Locale.ROOT)
        return lower.startsWith("https://github.com/") || lower.startsWith("https://raw.githubusercontent.com/")
    }

    fun isSafeMirrorPrefix(prefix: String?): Boolean {
        val p = prefix?.trim().orEmpty()
        return p.startsWith("https://") && p.length in 12..256 && p.none { it.isISOControl() }
    }

    private fun normalizePrefix(prefix: String): String {
        val p = prefix.trim()
        return if (p.endsWith("/")) p else "$p/"
    }

    fun rewriteUrlForNode(canonicalUrl: String, node: MirrorNodeInfo): String? {
        val target = canonicalUrl.trim()
        if (!isGithubAcceleratableUrl(target)) {
            return if (node.kind == "direct") target else null
        }
        return when (node.kind) {
            "direct" -> target
            "github_prefix", "custom" -> {
                if (!isSafeMirrorPrefix(node.prefix)) return null
                normalizePrefix(node.prefix) + target
            }
            "release_base" -> {
                if (!isSafeMirrorPrefix(node.prefix)) return null
                val prefix = normalizePrefix(node.prefix)
                val dlIdx = target.indexOf("/releases/download/")
                if (dlIdx >= 0) {
                    return prefix + target.substring(dlIdx + "/releases/download/".length)
                }
                val latestIdx = target.indexOf("/releases/latest/download/")
                if (latestIdx >= 0) {
                    return prefix + "latest/" + target.substring(latestIdx + "/releases/latest/download/".length)
                }
                null
            }
            else -> null
        }
    }

    fun parseMirrorsJson(rawJson: String): List<MirrorNodeInfo>? {
        val root = runCatching { jsonParser.parseToJsonElement(rawJson).jsonObject }.getOrNull() ?: return null
        val arr = root["nodes"]?.jsonArray ?: return null
        val out = mutableListOf<MirrorNodeInfo>()
        val seen = mutableSetOf<String>()
        for (el in arr) {
            val obj = el as? JsonObject ?: continue
            val id = obj["id"]?.jsonPrimitive?.contentOrNull?.trim().orEmpty()
            val label = obj["label"]?.jsonPrimitive?.contentOrNull?.trim().orEmpty()
            val region = obj["region"]?.jsonPrimitive?.contentOrNull?.trim().orEmpty().ifEmpty { "cn" }
            val kind = obj["kind"]?.jsonPrimitive?.contentOrNull?.trim().orEmpty().ifEmpty { "github_prefix" }
            val prefix = obj["prefix"]?.jsonPrimitive?.contentOrNull?.trim().orEmpty()
            val priority = obj["priority"]?.jsonPrimitive?.intOrNull ?: 50
            if (id.isEmpty() || label.isEmpty() || !seen.add(id)) continue
            if (kind == "direct") {
                out.add(MirrorNodeInfo(id, label, region, "direct", "", priority))
            } else if ((kind == "github_prefix" || kind == "release_base") && isSafeMirrorPrefix(prefix)) {
                out.add(MirrorNodeInfo(id, label, region, kind, normalizePrefix(prefix), priority))
            }
        }
        if (out.isEmpty()) return null
        if (out.none { it.kind == "direct" }) {
            out.add(MirrorNodeInfo("github-direct", "GitHub 官方直连", "global", "direct", "", 100))
        }
        return out.sortedBy { it.priority }
    }

    fun selectBestAutoNode(
        nodes: List<MirrorNodeInfo>,
        latencies: Map<String, Long?>,
        chinaHint: Boolean,
    ): String {
        val directId = nodes.firstOrNull { it.kind == "direct" }?.id ?: "github-direct"
        val directMs = latencies[directId]
        val fastestCn = nodes
            .filter { it.kind != "direct" }
            .mapNotNull { n -> latencies[n.id]?.let { n.id to it } }
            .minByOrNull { it.second }

        if (directMs != null && directMs <= DIRECT_FAST_PATH_MS) return directId
        if (fastestCn != null) {
            val (cnId, cnMs) = fastestCn
            if (directMs == null || cnMs * 100 <= directMs * 75 || (chinaHint && cnMs < directMs)) {
                return cnId
            }
            return directId
        }
        if (directMs != null) return directId
        if (chinaHint) {
            nodes.firstOrNull { it.kind != "direct" }?.let { return it.id }
        }
        return directId
    }

    fun readMode(context: Context): String =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_MODE, "auto").orEmpty().ifBlank { "auto" }

    fun readCustomPrefix(context: Context): String? =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_CUSTOM_PREFIX, null)?.takeIf { isSafeMirrorPrefix(it) }

    fun saveMode(context: Context, mode: String, customPrefix: String? = null) {
        val cleanMode = mode.trim().ifEmpty { "auto" }
        val editor = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE).edit()
        editor.putString(KEY_MODE, cleanMode)
        if (customPrefix != null) {
            val clean = customPrefix.trim()
            if (isSafeMirrorPrefix(clean)) editor.putString(KEY_CUSTOM_PREFIX, normalizePrefix(clean))
            else editor.remove(KEY_CUSTOM_PREFIX)
        }
        editor.apply()
    }

    fun loadCatalog(context: Context, allowRemoteRefresh: Boolean = false): List<MirrorNodeInfo> {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val cachedJson = prefs.getString(KEY_REMOTE_JSON, null)
        val cachedAt = prefs.getLong(KEY_REMOTE_FETCHED_MS, 0L)
        var nodes = cachedJson?.let(::parseMirrorsJson) ?: builtinNodes
        val now = System.currentTimeMillis()
        if (allowRemoteRefresh && (cachedAt <= 0L || now - cachedAt >= REMOTE_CACHE_TTL_MS)) {
            refreshRemoteMirrors(nodes)?.let { (raw, parsed) ->
                prefs.edit()
                    .putString(KEY_REMOTE_JSON, raw)
                    .putLong(KEY_REMOTE_FETCHED_MS, now)
                    .apply()
                nodes = parsed
            }
        }
        return nodes
    }

    private fun refreshRemoteMirrors(currentNodes: List<MirrorNodeInfo>): Pair<String, List<MirrorNodeInfo>>? {
        val attempts = buildList {
            for (n in currentNodes.take(4)) {
                rewriteUrlForNode(REMOTE_MIRRORS_URL, n)?.let(::add)
            }
            if (!contains(REMOTE_MIRRORS_URL)) add(REMOTE_MIRRORS_URL)
        }
        for (url in attempts) {
            runCatching {
                val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                    connectTimeout = 2_500
                    readTimeout = 3_000
                    requestMethod = "GET"
                    setRequestProperty("Accept", "application/json")
                }
                try {
                    if (conn.responseCode in 200..299) {
                        val raw = conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
                        val parsed = parseMirrorsJson(raw)
                        if (parsed != null) return raw to parsed
                    }
                } finally {
                    conn.disconnect()
                }
            }
        }
        return null
    }

    private fun probeSingleUrl(url: String): Long? {
        val started = System.nanoTime()
        return runCatching {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = true
                connectTimeout = 2_500
                readTimeout = 3_000
                requestMethod = "GET"
                setRequestProperty("Range", "bytes=0-63")
                setRequestProperty("Accept", "application/json, */*")
            }
            try {
                val code = conn.responseCode
                if (code in 200..299 || code == 206) {
                    val ms = (System.nanoTime() - started) / 1_000_000L
                    ms.coerceAtLeast(1L)
                } else {
                    null
                }
            } finally {
                conn.disconnect()
            }
        }.getOrNull()
    }

    fun probeNodes(context: Context, force: Boolean = false): Pair<List<MirrorNodeInfo>, MirrorProbeSnapshot> {
        val nodes = loadCatalog(context, allowRemoteRefresh = force)
        val existing = cachedProbe
        val now = System.currentTimeMillis()
        if (!force && existing != null && now - existing.probedAtMs < PROBE_CACHE_TTL_MS) {
            return decorateWithLatencies(nodes, existing) to existing
        }
        val pool = Executors.newFixedThreadPool(nodes.size.coerceIn(1, 6))
        val latencies = mutableMapOf<String, Long?>()
        try {
            val futures = nodes.mapNotNull { n ->
                val url = rewriteUrlForNode(OfficialUpdateChannel.DEFAULT_FEED_URL, n) ?: return@mapNotNull null
                n.id to pool.submit(Callable { probeSingleUrl(url) })
            }
            for ((id, fut) in futures) {
                latencies[id] = runCatching { fut.get(4, TimeUnit.SECONDS) }.getOrNull()
            }
        } finally {
            pool.shutdownNow()
        }
        val bestId = selectBestAutoNode(nodes, latencies, detectChinaMainlandHint())
        val snap = MirrorProbeSnapshot(now, latencies, bestId)
        cachedProbe = snap
        return decorateWithLatencies(nodes, snap) to snap
    }

    fun decorateWithLatencies(nodes: List<MirrorNodeInfo>, snap: MirrorProbeSnapshot?): List<MirrorNodeInfo> {
        if (snap == null) return nodes
        return nodes.map { n ->
            val lat = snap.latencies[n.id]
            val reach = if (snap.latencies.containsKey(n.id)) lat != null else null
            n.copy(latencyMs = lat, reachable = reach)
        }
    }

    fun currentActiveLabel(context: Context, nodes: List<MirrorNodeInfo>, snap: MirrorProbeSnapshot? = cachedProbe): Pair<String, Long?> {
        val mode = readMode(context)
        return when {
            mode == "direct" -> "GitHub 官方直连" to snap?.latencies?.get("github-direct")
            mode == "custom" -> {
                val p = readCustomPrefix(context)?.trimEnd('/') ?: "自定义镜像"
                "自定义镜像（$p）" to null
            }
            mode.startsWith("node:") -> {
                val id = mode.removePrefix("node:")
                val node = nodes.firstOrNull { it.id == id }
                (node?.label ?: "GitHub 官方直连") to snap?.latencies?.get(id)
            }
            else -> {
                val bestId = snap?.bestAutoId ?: if (detectChinaMainlandHint()) {
                    nodes.firstOrNull { it.kind != "direct" }?.id ?: "github-direct"
                } else {
                    "github-direct"
                }
                val node = nodes.firstOrNull { it.id == bestId }
                (node?.label ?: "GitHub 官方直连") to snap?.latencies?.get(bestId)
            }
        }
    }

    fun buildRoutesForUrl(context: Context, canonicalUrl: String, allowProbe: Boolean = true): List<ResolvedMirrorRoute> {
        val target = canonicalUrl.trim()
        if (!isGithubAcceleratableUrl(target)) {
            return listOf(ResolvedMirrorRoute("direct", "直连", true, target))
        }
        val mode = readMode(context)
        if (mode == "direct") {
            return listOf(ResolvedMirrorRoute("github-direct", "GitHub 官方直连", true, target))
        }
        val (nodes, snap) = if (allowProbe) {
            probeNodes(context, force = false)
        } else {
            val cat = loadCatalog(context, allowRemoteRefresh = false)
            decorateWithLatencies(cat, cachedProbe) to (cachedProbe ?: MirrorProbeSnapshot(0L, emptyMap(), "github-direct"))
        }

        val ordered = mutableListOf<MirrorNodeInfo>()
        if (mode == "custom") {
            readCustomPrefix(context)?.let { custom ->
                ordered.add(MirrorNodeInfo("custom", "自定义加速镜像", "custom", "custom", custom, 0))
            }
        } else if (mode.startsWith("node:")) {
            val id = mode.removePrefix("node:")
            nodes.firstOrNull { it.id == id }?.let { ordered.add(it) }
        }

        if (mode == "auto" && snap.latencies.isNotEmpty()) {
            val sorted = nodes.sortedWith(
                compareBy<MirrorNodeInfo>(
                    { if (it.id == snap.bestAutoId) 0 else 1 },
                    { snap.latencies[it.id] ?: 99_999L },
                    { it.priority },
                ),
            )
            for (n in sorted) {
                if (ordered.none { it.id == n.id }) ordered.add(n)
            }
        } else {
            for (n in nodes) {
                if (ordered.none { it.id == n.id }) ordered.add(n)
            }
        }

        val routes = ordered.mapNotNull { n ->
            rewriteUrlForNode(target, n)?.let { rewritten ->
                ResolvedMirrorRoute(n.id, n.label, n.kind == "direct", rewritten)
            }
        }
        return routes.ifEmpty { listOf(ResolvedMirrorRoute("github-direct", "GitHub 官方直连", true, target)) }
    }
}
