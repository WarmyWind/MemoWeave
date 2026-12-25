package memoweave.syncwire

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import memoweave.contracts.TimeMark
import java.security.MessageDigest
import java.time.OffsetDateTime

const val MOBILE_KB_DELTA_FEATURE = "mobile-kb-delta-v1"
const val KB_DELTA_MODE_FULL = "full"
const val KB_DELTA_MODE_DELTA = "delta"
const val KB_DELTA_MODE_NOT_MODIFIED = "not_modified"

private val KB_SNAPSHOT_ETAG_DOMAIN = "MemoWeave/MobileKbSnapshot/etag-v1\u0000".toByteArray(Charsets.UTF_8)
private val ETAG_HEX_REGEX = Regex("^[a-f0-9]{64}$")

@Serializable
data class MobileKbDeltaQueryWire(
    val kind: String = "mobile_kb_delta_query",
    val request_id: String,
    val month: String? = null,
    val date: String? = null,
    val query: String? = null,
    val archive_mode: String? = null,
    val known_etag: String? = null,
    val known_cursor: Long? = null,
)

@Serializable
data class MobileKbDeltaSnapshotWire(
    val kind: String = "mobile_kb_delta_snapshot",
    val request_id: String,
    val profile_id: String,
    val as_of: TimeMark,
    val mode: String,
    val etag: String,
    val base_etag: String? = null,
    val cursor: Long,
    val active_dates: List<String> = emptyList(),
    val upserted_nodes: List<MobileKbNode> = emptyList(),
    val removed_node_ids: List<String> = emptyList(),
    val upserted_edges: List<MobileKbEdge> = emptyList(),
    val removed_edge_ids: List<String> = emptyList(),
    val upserted_timeline: List<MobileTimelineItem> = emptyList(),
    val removed_timeline_ids: List<String> = emptyList(),
    val archived_count: Long,
    val duplicate_suggestions_count: Long,
)

sealed class DecodedKbDeltaMessage {
    data class Envelope(val message: SyncMessage) : DecodedKbDeltaMessage()
    data class DeltaSnapshot(
        val deviceId: String,
        val sessionId: String,
        val messageId: String,
        val snapshot: MobileKbDeltaSnapshotWire,
    ) : DecodedKbDeltaMessage()
}

fun supportsKbDeltaFeature(features: Collection<String>): Boolean =
    MOBILE_KB_DELTA_FEATURE in features

fun isValidKbEtag(value: String?): Boolean =
    value != null && ETAG_HEX_REGEX.matches(value)

fun buildKbDeltaScopeKey(
    month: String?,
    date: String?,
    query: String?,
    archiveMode: String?,
): String = listOf(
    month?.trim().orEmpty(),
    date?.trim().orEmpty(),
    query?.trim().orEmpty(),
    archiveMode?.trim().orEmpty(),
).joinToString("|")

private fun compareUtf8Bytes(a: String, b: String): Int {
    val ab = a.toByteArray(Charsets.UTF_8)
    val bb = b.toByteArray(Charsets.UTF_8)
    val len = minOf(ab.size, bb.size)
    for (i in 0 until len) {
        val diff = (ab[i].toInt() and 0xFF) - (bb[i].toInt() and 0xFF)
        if (diff != 0) return diff
    }
    return ab.size - bb.size
}

private class CanonicalEtagWriter {
    private val digest = MessageDigest.getInstance("SHA-256")
    private val u32Buf = ByteArray(4)
    private val byteBuf = ByteArray(1)

    fun updateRaw(bytes: ByteArray) {
        digest.update(bytes)
    }

    fun feedU32(value: Long) {
        val v = value.toInt()
        u32Buf[0] = ((v ushr 24) and 0xFF).toByte()
        u32Buf[1] = ((v ushr 16) and 0xFF).toByte()
        u32Buf[2] = ((v ushr 8) and 0xFF).toByte()
        u32Buf[3] = (v and 0xFF).toByte()
        digest.update(u32Buf)
    }

    fun feedBool(value: Boolean) {
        byteBuf[0] = if (value) 1 else 0
        digest.update(byteBuf)
    }

    fun feedStr(value: String) {
        val bytes = value.toByteArray(Charsets.UTF_8)
        feedU32(bytes.size.toLong())
        digest.update(bytes)
    }

    fun feedOptStr(value: String?) {
        if (value == null) {
            byteBuf[0] = 0
            digest.update(byteBuf)
        } else {
            byteBuf[0] = 1
            digest.update(byteBuf)
            feedStr(value)
        }
    }

    fun feedStrList(items: List<String>) {
        feedU32(items.size.toLong())
        for (item in items) {
            feedStr(item)
        }
    }

    fun finishHex(): String {
        val hash = digest.digest()
        val chars = CharArray(hash.size * 2)
        for (i in hash.indices) {
            val v = hash[i].toInt() and 0xFF
            chars[i * 2] = HEX_CHARS[v ushr 4]
            chars[i * 2 + 1] = HEX_CHARS[v and 0x0F]
        }
        return String(chars)
    }

    companion object {
        private val HEX_CHARS = charArrayOf(
            '0', '1', '2', '3', '4', '5', '6', '7',
            '8', '9', 'a', 'b', 'c', 'd', 'e', 'f',
        )
    }
}

/**
 * Computes the exact byte-identical canonical SHA-256 ETag matching Rust
 * `memoweave_sync::mobile_kb::MobileKbSnapshotData::canonical_etag()`.
 */
fun computeCanonicalKbSnapshotEtag(snapshot: MobileKbSnapshotData): String {
    val w = CanonicalEtagWriter()
    w.updateRaw(KB_SNAPSHOT_ETAG_DOMAIN)
    w.feedStr(snapshot.profile_id)
    w.feedU32(snapshot.archived_count)
    w.feedU32(snapshot.duplicate_suggestions_count)

    val sortedDates = snapshot.active_dates.sortedWith(::compareUtf8Bytes)
    w.feedU32(sortedDates.size.toLong())
    for (d in sortedDates) {
        w.feedStr(d)
    }

    val sortedNodes = snapshot.nodes.sortedWith { a, b -> compareUtf8Bytes(a.id, b.id) }
    w.feedU32(sortedNodes.size.toLong())
    for (n in sortedNodes) {
        w.feedStr(n.id)
        w.feedStr(n.kind)
        w.feedStr(n.label)
        w.feedStr(n.summary)
        w.feedStrList(n.tags)
        w.feedStrList(n.aliases)
        w.feedOptStr(n.project_id)
        w.feedOptStr(n.role)
        w.feedBool(n.verified)
        w.feedBool(n.archived)
        w.feedU32(n.relation_count)
    }

    val sortedEdges = snapshot.edges.sortedWith { a, b -> compareUtf8Bytes(a.id, b.id) }
    w.feedU32(sortedEdges.size.toLong())
    for (e in sortedEdges) {
        w.feedStr(e.id)
        w.feedStr(e.from)
        w.feedStr(e.to)
        w.feedStr(e.relation)
        w.feedStr(e.relation_label)
        w.feedStr(e.status)
        w.feedU32(e.count)
    }

    val sortedEntries = snapshot.timeline_entries.sortedWith { a, b -> compareUtf8Bytes(a.id, b.id) }
    w.feedU32(sortedEntries.size.toLong())
    for (t in sortedEntries) {
        w.feedStr(t.id)
        w.feedStr(t.entry_type)
        w.feedStr(t.source_type)
        w.feedStr(t.title)
        w.feedStr(t.body)
        w.feedStr(t.occurred_date)
        w.feedStr(t.occurred_time)
        w.feedStrList(t.tags)
        w.feedOptStr(t.project_label)
        w.feedOptStr(t.todo_status)
        w.feedBool(t.archived)
    }

    return w.finishHex()
}

internal fun validateMobileKbDeltaQuery(query: MobileKbDeltaQueryWire) {
    require(isValidNonNilUuid(query.request_id)) { "invalid request_id" }
    query.month?.let { require(it.length == 7) { "invalid month" } }
    query.date?.let { require(it.length == 10) { "invalid date" } }
    query.query?.let { require(it.toByteArray(Charsets.UTF_8).size <= 512) { "query too long" } }
    query.archive_mode?.let { require(it in listOf("active", "archived", "all")) { "invalid archive_mode" } }
    query.known_etag?.let { require(isValidKbEtag(it)) { "invalid known_etag" } }
    query.known_cursor?.let { require(it in 0L..9007199254740991L) { "invalid known_cursor" } }
}

internal fun validateMobileKbDeltaSnapshotBody(body: JsonObject) {
    require(body.keys.all { it in DELTA_SNAPSHOT_ALLOWED_KEYS }) { "unknown delta snapshot field" }
    require(body["kind"]?.jsonPrimitive?.contentOrNull == "mobile_kb_delta_snapshot") { "invalid kind" }
    require(isValidNonNilUuid(body["request_id"]?.jsonPrimitive?.contentOrNull.orEmpty())) { "invalid request_id" }
    val profileId = body["profile_id"]?.jsonPrimitive?.contentOrNull.orEmpty()
    require(profileId.isNotBlank() && profileId.toByteArray(Charsets.UTF_8).size <= 128) { "invalid profile_id" }
    val asOf = body["as_of"]?.jsonObject ?: throw IllegalArgumentException("missing as_of")
    val utc = asOf["utc"]?.jsonPrimitive?.contentOrNull ?: throw IllegalArgumentException("missing as_of.utc")
    OffsetDateTime.parse(utc)
    val mode = body["mode"]?.jsonPrimitive?.contentOrNull.orEmpty()
    require(mode in listOf(KB_DELTA_MODE_FULL, KB_DELTA_MODE_DELTA, KB_DELTA_MODE_NOT_MODIFIED)) { "invalid delta mode" }
    val etag = body["etag"]?.jsonPrimitive?.contentOrNull
    require(isValidKbEtag(etag)) { "invalid etag" }
    val baseEtagEl = body["base_etag"]
    val baseEtag = if (baseEtagEl == null || baseEtagEl is JsonNull) null else baseEtagEl.jsonPrimitive.contentOrNull
    if (baseEtag != null) require(isValidKbEtag(baseEtag)) { "invalid base_etag" }
    val cursor = body["cursor"]?.jsonPrimitive?.longOrNull
    require(cursor != null && cursor in 0L..9007199254740991L) { "invalid cursor" }
    val archivedCount = body["archived_count"]?.jsonPrimitive?.longOrNull
    val dupCount = body["duplicate_suggestions_count"]?.jsonPrimitive?.longOrNull
    require(archivedCount != null && archivedCount >= 0L) { "invalid archived_count" }
    require(dupCount != null && dupCount >= 0L) { "invalid duplicate_suggestions_count" }

    fun optArr(key: String): JsonArray = (body[key] as? JsonArray) ?: JsonArray(emptyList())
    val dates = optArr("active_dates")
    val upNodes = optArr("upserted_nodes")
    val rmNodes = optArr("removed_node_ids")
    val upEdges = optArr("upserted_edges")
    val rmEdges = optArr("removed_edge_ids")
    val upTl = optArr("upserted_timeline")
    val rmTl = optArr("removed_timeline_ids")

    require(dates.size <= 64) { "too many active_dates" }
    require(upNodes.size <= 250 && rmNodes.size <= 250) { "too many nodes" }
    require(upEdges.size <= 500 && rmEdges.size <= 500) { "too many edges" }
    require(upTl.size <= 120 && rmTl.size <= 120) { "too many timeline entries" }

    val seenDates = HashSet<String>(dates.size)
    for (el in dates) {
        val d = (el as? JsonPrimitive)?.takeIf { it.isString }?.content
            ?: throw IllegalArgumentException("active_date must be string")
        require(d.length == 10 && seenDates.add(d)) { "invalid or duplicate active_date" }
    }

    fun checkUniqueIds(arr: JsonArray, maxBytes: Int): Set<String> {
        val seen = HashSet<String>(arr.size)
        for (el in arr) {
            val s = (el as? JsonPrimitive)?.takeIf { it.isString }?.content
                ?: throw IllegalArgumentException("removed id must be string")
            require(s.isNotBlank() && s.toByteArray(Charsets.UTF_8).size <= maxBytes && seen.add(s)) {
                "invalid or duplicate removed id"
            }
        }
        return seen
    }

    fun checkUniqueObjectIds(arr: JsonArray, maxBytes: Int, forbiddenOverlap: Set<String>) {
        val seen = HashSet<String>(arr.size)
        for (el in arr) {
            val obj = el as? JsonObject ?: throw IllegalArgumentException("upserted item must be object")
            val id = (obj["id"] as? JsonPrimitive)?.takeIf { it.isString }?.content
                ?: throw IllegalArgumentException("upserted item missing string id")
            require(
                id.isNotBlank() &&
                    id.toByteArray(Charsets.UTF_8).size <= maxBytes &&
                    seen.add(id) &&
                    id !in forbiddenOverlap,
            ) {
                "invalid, duplicate, or conflicting upserted id"
            }
        }
    }

    val rmNodeSet = checkUniqueIds(rmNodes, 256)
    val rmEdgeSet = checkUniqueIds(rmEdges, 256)
    val rmTlSet = checkUniqueIds(rmTl, 128)
    checkUniqueObjectIds(upNodes, 256, rmNodeSet)
    checkUniqueObjectIds(upEdges, 256, rmEdgeSet)
    checkUniqueObjectIds(upTl, 128, rmTlSet)

    when (mode) {
        KB_DELTA_MODE_NOT_MODIFIED -> {
            require(
                baseEtag == null &&
                    dates.isEmpty() &&
                    upNodes.isEmpty() &&
                    rmNodes.isEmpty() &&
                    upEdges.isEmpty() &&
                    rmEdges.isEmpty() &&
                    upTl.isEmpty() &&
                    rmTl.isEmpty(),
            ) { "not_modified must carry empty collections" }
        }
        KB_DELTA_MODE_DELTA -> {
            require(baseEtag != null) { "delta mode requires base_etag" }
        }
        KB_DELTA_MODE_FULL -> {
            require(baseEtag == null && rmNodes.isEmpty() && rmEdges.isEmpty() && rmTl.isEmpty()) {
                "full mode must not carry base_etag or removed ids"
            }
        }
    }
}

private val DELTA_SNAPSHOT_ALLOWED_KEYS = setOf(
    "kind",
    "request_id",
    "profile_id",
    "as_of",
    "mode",
    "etag",
    "base_etag",
    "cursor",
    "active_dates",
    "upserted_nodes",
    "removed_node_ids",
    "upserted_edges",
    "removed_edge_ids",
    "upserted_timeline",
    "removed_timeline_ids",
    "archived_count",
    "duplicate_suggestions_count",
)
