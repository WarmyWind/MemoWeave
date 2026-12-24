package memoweave.syncwire

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import memoweave.contracts.TimeMark
import java.time.OffsetDateTime
import java.util.UUID

const val MOBILE_HOTWORDS_FEATURE = "mobile-hotwords-v1"
const val MAX_MOBILE_HOTWORDS = 512
const val MAX_MOBILE_HOTWORD_BYTES = 128

@Serializable
data class MobileHotwordsQueryWire(
    val kind: String = "mobile_hotwords_query",
    val request_id: String,
)

@Serializable
data class MobileHotwordsMutateWire(
    val kind: String = "mobile_hotwords_mutate",
    val request_id: String,
    val hotword_correction_enabled: Boolean,
    val hotword_use_kb_names: Boolean,
    val hotword_fuzzy_pinyin: Boolean,
    val hotwords: List<String>,
    val client_updated_at_ms: Long,
)

@Serializable
data class MobileHotwordsSnapshotWire(
    val kind: String = "mobile_hotwords_snapshot",
    val request_id: String,
    val as_of: TimeMark,
    val hotword_correction_enabled: Boolean,
    val hotword_use_kb_names: Boolean,
    val hotword_fuzzy_pinyin: Boolean,
    val hotwords: List<String>,
    val kb_term_count: Int,
    val revision: Long,
    val updated_at_ms: Long,
)

sealed class DecodedHotwordsMessage {
    data class Envelope(val message: SyncMessage) : DecodedHotwordsMessage()
    data class HotwordsSnapshot(
        val deviceId: String,
        val sessionId: String,
        val messageId: String,
        val snapshot: MobileHotwordsSnapshotWire,
    ) : DecodedHotwordsMessage()
}

fun supportsHotwordsFeature(features: Collection<String>): Boolean =
    MOBILE_HOTWORDS_FEATURE in features

fun isValidHotwordTerm(term: String): Boolean {
    if (term.trim().isEmpty()) return false
    if (term.toByteArray(Charsets.UTF_8).size > MAX_MOBILE_HOTWORD_BYTES) return false
    return term.none { ch -> ch.code < 0x20 || ch.code == 0x7F }
}

internal fun isValidNonNilUuid(value: String): Boolean {
    if (value == "00000000-0000-0000-0000-000000000000") return false
    if (!UUID_REGEX.matches(value)) return false
    return runCatching { UUID.fromString(value) }.isSuccess
}

internal fun validateHotwordsList(words: List<String>) {
    require(words.size <= MAX_MOBILE_HOTWORDS) { "too many hotwords: ${words.size}" }
    words.forEach { term ->
        require(isValidHotwordTerm(term)) { "invalid hotword term" }
    }
}

internal fun validateHotwordsEnvelopeFields(envelope: JsonObject) {
    require(envelope.keys == ENVELOPE_KEYS) { "invalid hotwords envelope keys" }
    val schemaVersion = envelope["schema_version"]?.jsonPrimitive?.longOrNull
    require(schemaVersion == 1L) { "invalid schema_version" }
    require(isValidNonNilUuid(envelope["device_id"]?.jsonPrimitive?.contentOrNull.orEmpty())) { "invalid device_id" }
    require(isValidNonNilUuid(envelope["message_id"]?.jsonPrimitive?.contentOrNull.orEmpty())) { "invalid message_id" }
    require(isValidNonNilUuid(envelope["session_id"]?.jsonPrimitive?.contentOrNull.orEmpty())) { "invalid session_id" }
}

internal fun validateMobileHotwordsSnapshotBody(body: JsonObject) {
    require(body.keys == SNAPSHOT_BODY_KEYS) { "invalid hotwords snapshot keys" }
    require(body["kind"]?.jsonPrimitive?.contentOrNull == "mobile_hotwords_snapshot") { "invalid kind" }
    require(isValidNonNilUuid(body["request_id"]?.jsonPrimitive?.contentOrNull.orEmpty())) { "invalid request_id" }
    val asOf = body["as_of"]?.jsonObject ?: throw IllegalArgumentException("missing as_of")
    val utc = asOf["utc"]?.jsonPrimitive?.contentOrNull ?: throw IllegalArgumentException("missing as_of.utc")
    OffsetDateTime.parse(utc)
    requireBoolField(body, "hotword_correction_enabled")
    requireBoolField(body, "hotword_use_kb_names")
    requireBoolField(body, "hotword_fuzzy_pinyin")
    val kbCount = body["kb_term_count"]?.jsonPrimitive?.intOrNull
    require(kbCount != null && kbCount >= 0) { "invalid kb_term_count" }
    val revision = body["revision"]?.jsonPrimitive?.longOrNull
    val updatedAt = body["updated_at_ms"]?.jsonPrimitive?.longOrNull
    require(revision != null && revision >= 0L) { "invalid hotwords revision" }
    require(updatedAt != null && updatedAt >= 0L) { "invalid hotwords updated_at_ms" }
    val arr = body["hotwords"] as? JsonArray ?: throw IllegalArgumentException("missing hotwords array")
    require(arr.size <= MAX_MOBILE_HOTWORDS) { "too many hotwords" }
    arr.forEach { el ->
        val p = el as? JsonPrimitive ?: throw IllegalArgumentException("hotword must be string")
        require(p.isString && isValidHotwordTerm(p.content)) { "invalid hotword entry" }
    }
}

internal fun normalizeSnapshotAsOf(body: JsonObject): JsonObject {
    val asOf = body["as_of"]?.jsonObject ?: return body
    if ("original_timezone" in asOf && "uncertainty_ms" in asOf) return body
    val utc = asOf["utc"]?.jsonPrimitive?.contentOrNull ?: return body
    val zone = asOf["original_timezone"]?.jsonPrimitive?.contentOrNull
        ?: asOf["zone"]?.jsonPrimitive?.contentOrNull
        ?: "UTC"
    val uncertainty = asOf["uncertainty_ms"]?.jsonPrimitive?.longOrNull ?: 0L
    val normalizedAsOf = buildJsonObject {
        put("original_timezone", zone)
        put("uncertainty_ms", uncertainty)
        put("utc", utc)
    }
    val mapped = LinkedHashMap<String, JsonElement>(body.size)
    body.forEach { (k, v) -> mapped[k] = if (k == "as_of") normalizedAsOf else v }
    return JsonObject(mapped)
}

private fun requireBoolField(body: JsonObject, key: String) {
    val p = body[key] as? JsonPrimitive ?: throw IllegalArgumentException("missing $key")
    require(!p.isString && p.booleanOrNull != null) { "invalid boolean $key" }
}

private val UUID_REGEX = Regex("[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
private val ENVELOPE_KEYS = setOf("body", "device_id", "message_id", "required_features", "schema_version", "session_id")
private val SNAPSHOT_BODY_KEYS = setOf(
    "as_of",
    "hotword_correction_enabled",
    "hotword_fuzzy_pinyin",
    "hotword_use_kb_names",
    "hotwords",
    "kb_term_count",
    "kind",
    "request_id",
    "revision",
    "updated_at_ms",
)
