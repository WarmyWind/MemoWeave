package memoweave.syncwire

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import memoweave.contracts.TimeMark
import java.time.OffsetDateTime

const val MOBILE_SCHEDULE_FEATURE = "mobile-schedule-v1"
private const val MAX_MOBILE_SCHEDULES = 64
private val HM_REGEX = Regex("^([01][0-9]|2[0-3]):[0-5][0-9]$")

@Serializable
data class MobileScheduleRuleWire(
    val id: String,
    val label: String,
    val enabled: Boolean,
    val days_of_week: List<Int>,
    val start_hm: String,
    val end_hm: String,
    val scope: String,
)

@Serializable
data class MobileScheduleSnapshotWire(
    val kind: String = "mobile_schedule_snapshot",
    val request_id: String,
    val as_of: TimeMark,
    val schedule_enabled: Boolean,
    val snooze_until_ms: Long? = null,
    val schedules: List<MobileScheduleRuleWire>,
    val revision: Long,
    val updated_at_ms: Long,
)

sealed class DecodedScheduleMessage {
    data class Envelope(val message: SyncMessage) : DecodedScheduleMessage()
    data class ScheduleSnapshot(
        val deviceId: String,
        val sessionId: String,
        val messageId: String,
        val snapshot: MobileScheduleSnapshotWire,
    ) : DecodedScheduleMessage()
}

internal fun validateMobileScheduleSnapshotBody(body: JsonObject) {
    OffsetDateTime.parse(body.getValue("as_of").jsonObject.getValue("utc").jsonPrimitive.content)
    val revision = body.getValue("revision").jsonPrimitive.longOrNull
    val updatedAt = body.getValue("updated_at_ms").jsonPrimitive.longOrNull
    require(revision != null && revision >= 0L) { "invalid schedule revision" }
    require(updatedAt != null && updatedAt >= 0L) { "invalid schedule updated_at_ms" }
    val snoozeEl = body["snooze_until_ms"]
    if (snoozeEl != null && snoozeEl != JsonNull) {
        val snooze = snoozeEl.jsonPrimitive.longOrNull
        require(snooze != null && snooze >= 0L) { "invalid snooze_until_ms" }
    }
    val schedules = body.getValue("schedules").jsonArray
    require(schedules.size <= MAX_MOBILE_SCHEDULES) { "too many schedule rules" }
    schedules.forEach { el ->
        val r = el.jsonObject
        val id = r.getValue("id").jsonPrimitive.content
        val label = r.getValue("label").jsonPrimitive.content
        require(id.isNotBlank() && id.toByteArray(Charsets.UTF_8).size <= 128) { "invalid rule id" }
        require(label.isNotBlank() && label.toByteArray(Charsets.UTF_8).size <= 128) { "invalid rule label" }
        val days = r.getValue("days_of_week").jsonArray
        require(days.size in 1..7) { "invalid days_of_week size" }
        days.forEach { d ->
            val v = d.jsonPrimitive.intOrNull
            require(v != null && v in 1..7) { "invalid weekday $d" }
        }
        val startHm = r.getValue("start_hm").jsonPrimitive.contentOrNull.orEmpty()
        val endHm = r.getValue("end_hm").jsonPrimitive.contentOrNull.orEmpty()
        require(HM_REGEX.matches(startHm) && HM_REGEX.matches(endHm)) { "invalid HH:mm" }
        val scope = r.getValue("scope").jsonPrimitive.contentOrNull.orEmpty()
        require(scope == "audio" || scope == "both") { "invalid mobile schedule scope: $scope" }
    }
}
