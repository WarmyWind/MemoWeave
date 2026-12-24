package memoweave.syncwire

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import memoweave.contracts.TimeMark
import java.time.OffsetDateTime

const val MOBILE_SPEAKER_CLAIM_FEATURE = "mobile-speaker-claim-v1"
const val MAX_SPEAKER_CLAIM_SOURCE_ID_BYTES = 256
const val MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES = 128
const val MAX_SPEAKER_CLAIM_CLUSTER_ID_BYTES = 128
const val MAX_SPEAKER_CLAIM_MESSAGE_BYTES = 512

@Serializable
data class MobileSpeakerClaimWire(
    val kind: String = "mobile_speaker_claim",
    val request_id: String,
    val source_id: String,
    val unit_index: Int = 0,
    val speaker_cluster_id: String? = null,
    val person_name: String,
    val enroll_voiceprint: Boolean = true,
    val claimed_at_ms: Long,
)

@Serializable
data class MobileSpeakerClaimAckWire(
    val kind: String = "mobile_speaker_claim_ack",
    val request_id: String,
    val as_of: TimeMark,
    val applied: Boolean,
    val source_id: String,
    val speaker_label: String,
    val updated_units: Int,
    val enrolled_voiceprint: Boolean,
    val message: String,
)

sealed class DecodedSpeakerClaimMessage {
    data class Envelope(val message: SyncMessage) : DecodedSpeakerClaimMessage()
    data class ClaimAck(
        val deviceId: String,
        val sessionId: String,
        val messageId: String,
        val ack: MobileSpeakerClaimAckWire,
    ) : DecodedSpeakerClaimMessage()
}

fun supportsSpeakerClaimFeature(features: Collection<String>): Boolean =
    MOBILE_SPEAKER_CLAIM_FEATURE in features

private fun hasControlChar(raw: String): Boolean =
    raw.any { ch -> ch.code < 0x20 || ch.code == 0x7F }

fun isValidSpeakerClaimSourceId(raw: String): Boolean {
    if (hasControlChar(raw)) return false
    val trimmed = raw.trim()
    return trimmed.isNotEmpty() && trimmed.toByteArray(Charsets.UTF_8).size <= MAX_SPEAKER_CLAIM_SOURCE_ID_BYTES
}

fun isValidSpeakerClaimPersonName(raw: String): Boolean {
    if (hasControlChar(raw)) return false
    val trimmed = raw.trim()
    return trimmed.isNotEmpty() && trimmed.toByteArray(Charsets.UTF_8).size <= MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES
}

fun validateMobileSpeakerClaim(claim: MobileSpeakerClaimWire) {
    require(claim.kind == "mobile_speaker_claim") { "invalid kind" }
    require(isValidNonNilUuid(claim.request_id)) { "invalid request_id" }
    require(isValidSpeakerClaimSourceId(claim.source_id)) { "invalid source_id" }
    require(claim.unit_index >= 0) { "invalid unit_index" }
    claim.speaker_cluster_id?.let { cid ->
        require(!hasControlChar(cid)) { "invalid speaker_cluster_id" }
        val trimmed = cid.trim()
        require(trimmed.isNotEmpty() && trimmed.toByteArray(Charsets.UTF_8).size <= MAX_SPEAKER_CLAIM_CLUSTER_ID_BYTES) {
            "invalid speaker_cluster_id"
        }
    }
    require(isValidSpeakerClaimPersonName(claim.person_name)) { "invalid person_name" }
    require(claim.claimed_at_ms >= 0L) { "invalid claimed_at_ms" }
}

internal fun validateMobileSpeakerClaimAckBody(body: JsonObject) {
    require(body.keys == CLAIM_ACK_BODY_KEYS) { "invalid speaker claim ack keys" }
    require(body["kind"]?.jsonPrimitive?.contentOrNull == "mobile_speaker_claim_ack") { "invalid kind" }
    require(isValidNonNilUuid(body["request_id"]?.jsonPrimitive?.contentOrNull.orEmpty())) { "invalid request_id" }
    val asOf = body["as_of"]?.jsonObject ?: throw IllegalArgumentException("missing as_of")
    val utc = asOf["utc"]?.jsonPrimitive?.contentOrNull ?: throw IllegalArgumentException("missing as_of.utc")
    OffsetDateTime.parse(utc)
    val applied = requireStrictBool(body, "applied")
    requireStrictBool(body, "enrolled_voiceprint")
    val sourceId = requireStrictString(body, "source_id")
    require(isValidSpeakerClaimSourceId(sourceId)) { "invalid source_id" }
    val speakerLabel = requireStrictString(body, "speaker_label")
    require(!hasControlChar(speakerLabel) && speakerLabel.toByteArray(Charsets.UTF_8).size <= MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES) {
        "invalid speaker_label"
    }
    if (applied) {
        require(speakerLabel.trim().isNotEmpty()) { "applied ack missing speaker_label" }
    }
    val updatedUnits = body["updated_units"]?.jsonPrimitive?.intOrNull
    require(updatedUnits != null && updatedUnits >= 0) { "invalid updated_units" }
    val message = requireStrictString(body, "message")
    require(message.toByteArray(Charsets.UTF_8).size <= MAX_SPEAKER_CLAIM_MESSAGE_BYTES) { "message too long" }
}

private fun requireStrictBool(body: JsonObject, key: String): Boolean {
    val p = body[key] as? JsonPrimitive ?: throw IllegalArgumentException("missing $key")
    require(!p.isString) { "invalid boolean $key" }
    return p.booleanOrNull ?: throw IllegalArgumentException("invalid boolean $key")
}

private fun requireStrictString(body: JsonObject, key: String): String {
    val p = body[key] as? JsonPrimitive ?: throw IllegalArgumentException("missing $key")
    require(p.isString) { "invalid string $key" }
    return p.content
}

private val CLAIM_ACK_BODY_KEYS = setOf(
    "applied",
    "as_of",
    "enrolled_voiceprint",
    "kind",
    "message",
    "request_id",
    "source_id",
    "speaker_label",
    "updated_units",
)
