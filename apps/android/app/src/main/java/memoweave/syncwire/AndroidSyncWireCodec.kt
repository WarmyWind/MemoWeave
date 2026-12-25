package memoweave.syncwire

import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.*
import java.time.OffsetDateTime
import java.time.LocalDate
import java.time.ZoneId

const val WORK_VIEW_FEATURE = "work-view-v1"
const val TIMELINE_VIEW_FEATURE = "timeline-view-v1"
const val MOBILE_CHAT_FEATURE = "mobile-chat-v1"
const val MOBILE_KB_FEATURE = "mobile-kb-v1"
const val TASK_CACHE_RECEIPT = "task-cache-receipt-v1"
const val TIMELINE_CACHE_RECEIPT = "timeline-cache-receipt-v1"

/**
 * Android transport wire codec mirroring `crates/sync/src/contracts.rs` (including 64 KiB
 * `mobile_kb_mutate_ack.item_id` payload limit for `suggest_smart_archive` candidate previews).
 */
class SyncWireCodec(schemaText: String) {
    private val json = Json { ignoreUnknownKeys = false; classDiscriminator = "kind"; encodeDefaults = false }
    private val validator = WireSchemaValidator(json.parseToJsonElement(schemaText).jsonObject)
    private val max = 9007199254740991L
    private fun JsonObject.num(key: String) = getValue(key).jsonPrimitive.long
    private fun JsonObject.str(key: String) = getValue(key).jsonPrimitive.content
    private fun JsonObject.obj(key: String) = getValue(key).jsonObject
    private fun JsonObject.arr(key: String) = getValue(key).jsonArray
    private fun digest(s: String) = Regex("[a-f0-9]{64}").matches(s)
    private fun control(c: JsonObject) {
        require(c.num("version") in 1..max)
        require(c.obj("epochs").num("policy") in 1..max)
        require(c.obj("epochs").num("deletion") in 1..max)
    }
    private fun day(value: JsonObject) {
        val date = LocalDate.parse(value.str("date"))
        require(date.year >= 1900 && date.toString() == value.str("date"))
        require(value.str("timezone") in ZoneId.getAvailableZoneIds())
    }
    private fun lease(body: JsonObject, hasItems: Boolean) {
        control(body.obj("control"))
        val expires = body["readable_until"]
        val hasExpiry = expires != null && expires != JsonNull
        val seq = body.num("memory_seq")
        val checked = OffsetDateTime.parse(body.obj("as_of").str("utc")).toInstant()
        require(seq in 0..max && hasExpiry == hasItems)
        if (hasExpiry) {
            require(seq > 0 && OffsetDateTime.parse(body.obj("readable_until").str("utc")).toInstant() > checked)
        }
    }
    fun decode(text: String): SyncMessage {
        require(text.toByteArray(Charsets.UTF_8).size <= 1024 * 1024)
        val m = json.parseToJsonElement(text).jsonObject
        require(validator.errors(m).isEmpty())
        require(m.num("schema_version") == 1L)
        val features = m.arr("required_features").map { it.jsonPrimitive.content }
        val b = m.obj("body")
        val supported = listOf(
            "source-manifest-v1", "control-before-content-v1", "durable-receipts-v1",
            "audio-core-v1", "receipt-state-v1", "primary-clock-v1",
            WORK_VIEW_FEATURE, TIMELINE_VIEW_FEATURE, MOBILE_CHAT_FEATURE, MOBILE_KB_FEATURE,
            MOBILE_KB_DELTA_FEATURE, MOBILE_SCHEDULE_FEATURE, MOBILE_HOTWORDS_FEATURE, MOBILE_SPEAKER_CLAIM_FEATURE,
        )
        require(features.size <= 16 && features.all { feature ->
            feature in supported || (b.str("kind") == "control_applied" &&
                feature in listOf(TASK_CACHE_RECEIPT, TIMELINE_CACHE_RECEIPT))
        })
        if (b.str("kind") == "manifest") {
            val layout = b.obj("manifest")["audio_layout"]
            if (layout != null && layout != JsonNull) {
                val a = layout.jsonObject
                require(
                    a.num("sample_rate") == 16000L && a.num("input_start") >= 0 &&
                        a.num("input_start") <= a.num("core_start") && a.num("core_start") < a.num("core_end") &&
                        a.num("core_end") <= a.num("input_end") && a.num("input_end") <= max &&
                        a.num("input_end") - a.num("input_start") <= 480000,
                )
            }
        }
        when (b.str("kind")) {
            "hello" -> {
                control(b.obj("control"))
                require(b.obj("identity").str("device_id") == m.str("device_id"))
                require(digest(b.obj("identity").str("certificate_sha256")))
            }
            "control_snapshot" -> {
                control(b.obj("control"))
                val s = b.arr("sources"); val p = b.arr("purges")
                require(s.size <= 16 && p.size <= 1000)
                require(s.map { it.jsonObject.str("source_id") }.toSet().size == s.size)
                s.forEach {
                    val c = it.jsonObject
                    require(c.str("source_id").isNotEmpty() && c.str("source_id").toByteArray().size <= 128)
                    if (c.str("desired") == "active") require(c["active_until"] != null && c["active_until"] != JsonNull)
                }
                p.forEach { require(it.jsonObject.arr("sources").size in 1..4096) }
            }
            "control_applied" -> {
                control(b.obj("control"))
                val p = b.arr("positions")
                require(p.size <= 16 && b.arr("purge_receipts").size <= 1000)
                require(p.map { it.jsonObject.str("source_id") }.toSet().size == p.size)
                p.forEach {
                    val v = it.jsonObject
                    require(v.str("source_id").isNotEmpty() && v.str("source_id").toByteArray().size <= 128)
                    val stamp = v["stopped_at"]; val last = v["last_source"]
                    if (stamp != null && stamp != JsonNull) {
                        require(stamp.jsonObject.num("elapsed_ms") in 0..max)
                        require(stamp.jsonObject.str("device_id") == m.str("device_id"))
                        require(stamp.jsonObject.str("boot_id") == b.str("boot_id"))
                    }
                    if (last != null && last != JsonNull) {
                        require(last.jsonObject.str("device_id") == m.str("device_id"))
                        if (v.str("observed") in listOf("paused", "stopped")) require(stamp != null && stamp != JsonNull)
                    }
                }
            }
            "manifest" -> {
                val f = b.obj("manifest")
                control(f.obj("control"))
                require(f.str("kind") == "microphone")
                require(f.obj("source").str("device_id") == m.str("device_id"))
                val total = f.num("total_bytes")
                require(total in 1..134217728L)
                require(f.str("mime_type").isNotEmpty() && f.str("mime_type").toByteArray().size <= 128)
                require(digest(f.str("content_sha256")))
                val chunks = f.arr("chunks")
                require(chunks.size.toLong() == (total + 262143) / 262144)
                chunks.forEachIndexed { i, v ->
                    val c = v.jsonObject
                    require(c.num("index") == i.toLong() && c.num("bytes") == minOf(262144, total - i * 262144L))
                    require(digest(c.str("sha256")))
                }
            }
            "missing_chunks" -> {
                require(digest(b.str("manifest_sha256")))
                val a = b.arr("indices")
                require(a.size <= 512 && a.size == a.toSet().size && a.all { it.jsonPrimitive.long in 0..511 })
            }
            "chunk" -> {
                require(digest(b.str("manifest_sha256")) && digest(b.str("sha256")))
                require(b.num("index") in 0..511 && b.num("bytes") in 1..262144)
            }
            "receipt" -> {
                val r = b.obj("receipt")
                require(digest(r.str("manifest_sha256")))
                val receipt = r.obj("receipt")
                if (receipt.str("kind") == "processed_at_memory_seq") require(receipt.num("memory_seq") in 1..max)
            }
            "work_query" -> {
                val sources = b.arr("sources")
                require(WORK_VIEW_FEATURE in features && sources.size in 1..64 && sources.size == sources.toSet().size)
                require(sources.all { it.jsonObject.str("device_id") == m.str("device_id") })
            }
            "work_snapshot" -> {
                val tasks = b.arr("tasks").map { it.jsonObject }
                require(WORK_VIEW_FEATURE in features && tasks.size <= 32)
                lease(b, tasks.isNotEmpty())
                require(tasks.map { it.obj("revision").str("entity_id") }.toSet().size == tasks.size)
                for (task in tasks) {
                    val sources = task.arr("sources")
                    val title = task.str("title")
                    require(task.obj("revision").num("number") in 1..max && sources.size in 1..64 && sources.size == sources.toSet().size)
                    require(title.isNotBlank() && title.codePointCount(0, title.length) <= 128 && title.none { Character.isISOControl(it) })
                }
            }
            "timeline_query" -> {
                require(TIMELINE_VIEW_FEATURE in features)
                day(b.obj("day"))
            }
            "timeline_snapshot" -> {
                require(TIMELINE_VIEW_FEATURE in features)
                day(b.obj("day"))
                val events = b.arr("events").map { it.jsonObject }
                require(events.size <= 64 && events.map { it.str("id") }.toSet().size == events.size)
                lease(b, events.isNotEmpty())
                events.forEach { event ->
                    val occurred = event.obj("occurred")
                    when (occurred.str("kind")) {
                        "known" -> OffsetDateTime.parse(occurred.obj("at").str("utc"))
                        "interval" -> {
                            val range = occurred.obj("range")
                            require(
                                OffsetDateTime.parse(range.obj("start").str("utc")).toInstant() <=
                                    OffsetDateTime.parse(range.obj("end").str("utc")).toInstant(),
                            )
                        }
                        else -> error("timeline event has no occurrence date")
                    }
                }
            }
            "clock_reply" -> {
                require(
                    OffsetDateTime.parse(b.obj("receiver_sent").str("utc")).toInstant() >=
                        OffsetDateTime.parse(b.obj("receiver_received").str("utc")).toInstant(),
                )
                val stamp = b["receiver_monotonic"]
                if (stamp != null && stamp != JsonNull) {
                    require(
                        stamp.jsonObject.str("device_id") == m.str("device_id") &&
                            stamp.jsonObject.str("boot_id") == b.str("receiver_boot") &&
                            stamp.jsonObject.num("elapsed_ms") in 0..max,
                    )
                }
            }
            "clock_probe" -> {}
            "mobile_chat_send" -> {
                require(MOBILE_CHAT_FEATURE in features)
                val sid = b.str("session_id")
                val msg = b.str("message")
                val refDate = b["reference_date"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                require(sid.isNotBlank() && sid.toByteArray().size <= 128)
                require(msg.isNotBlank() && msg.toByteArray().size <= 16384)
                require(refDate == null || refDate.toByteArray().size <= 32)
            }
            "mobile_chat_reply" -> {
                require(MOBILE_CHAT_FEATURE in features)
                OffsetDateTime.parse(b.obj("replied_at").str("utc"))
                val sid = b.str("session_id")
                val replyText = b.str("reply")
                val provider = b.str("provider")
                val summary = b["action_summary"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                require(sid.isNotBlank() && sid.toByteArray().size <= 128)
                require(replyText.toByteArray().size <= 65536)
                require(provider.toByteArray().size <= 128)
                require(summary == null || summary.toByteArray().size <= 512)
            }
            "mobile_draft_sync" -> {
                require(MOBILE_CHAT_FEATURE in features)
                val drafts = b.arr("drafts")
                require(drafts.size <= 64)
                drafts.forEach { el ->
                    val d = el.jsonObject
                    val id = d.str("id")
                    val text = d.str("text")
                    val updated = d.str("updated_at")
                    val refDate = d["reference_date"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                    require(id.isNotBlank() && id.toByteArray().size <= 128)
                    require(text.isNotBlank() && text.toByteArray().size <= 16384)
                    require(updated.isNotBlank() && updated.toByteArray().size <= 64)
                    require(refDate == null || refDate.toByteArray().size <= 32)
                }
            }
            "mobile_draft_sync_ack" -> {
                require(MOBILE_CHAT_FEATURE in features)
                OffsetDateTime.parse(b.obj("synced_at").str("utc"))
                val syncedIds = b.arr("synced_ids")
                val sessions = b.arr("recent_sessions")
                val profileId = b["profile_id"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                require(profileId == null || (profileId.isNotBlank() && profileId.toByteArray().size <= 128))
                require(syncedIds.size <= 64 && syncedIds.all { val s = it.jsonPrimitive.content; s.isNotEmpty() && s.toByteArray().size <= 128 })
                require(sessions.size <= 20)
                sessions.forEach { el ->
                    val s = el.jsonObject
                    val preview = s["preview"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                    require(s.str("id").isNotBlank() && s.str("id").toByteArray().size <= 128)
                    require(s.str("title").toByteArray().size <= 256)
                    require(s.str("backend").toByteArray().size <= 64)
                    require(preview == null || preview.toByteArray().size <= 512)
                }
            }
            "mobile_work_query" -> {
                require(MOBILE_CHAT_FEATURE in features)
            }
            "mobile_work_snapshot" -> {
                require(MOBILE_CHAT_FEATURE in features)
                OffsetDateTime.parse(b.obj("as_of").str("utc"))
                val tasks = b.arr("tasks")
                val hint = b["status_hint"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                require(tasks.size <= 64)
                require(hint == null || hint.toByteArray().size <= 512)
                tasks.forEach { el ->
                    val t = el.jsonObject
                    val due = t["due_display"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                    require(t.str("id").isNotBlank() && t.str("id").toByteArray().size <= 128)
                    require(t.str("title").isNotBlank() && t.str("title").toByteArray().size <= 512)
                    require(t.str("state").isNotBlank() && t.str("state").toByteArray().size <= 64)
                    require(due == null || due.toByteArray().size <= 128)
                }
            }
            "mobile_kb_query" -> {
                require(MOBILE_KB_FEATURE in features)
                val month = b["month"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                val date = b["date"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                val query = b["query"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                val archiveMode = b["archive_mode"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                require(month == null || month.length == 7)
                require(date == null || date.length == 10)
                require(query == null || query.toByteArray().size <= 512)
                require(archiveMode == null || archiveMode in listOf("active", "archived", "all"))
            }
            "mobile_kb_snapshot" -> {
                require(MOBILE_KB_FEATURE in features)
                OffsetDateTime.parse(b.obj("as_of").str("utc"))
                require(b.str("profile_id").isNotBlank() && b.str("profile_id").toByteArray().size <= 128)
                require(b.arr("active_dates").size <= 64)
                require(b.arr("nodes").size <= 250)
                require(b.arr("edges").size <= 500)
                require(b.arr("timeline_entries").size <= 120)
            }
            "mobile_kb_mutate" -> {
                require(MOBILE_KB_FEATURE in features)
                val op = b.str("op")
                val payload = b.str("payload_json")
                require(op.isNotBlank() && op.toByteArray().size <= 64)
                require(payload.toByteArray().size <= 65536)
            }
            "mobile_kb_mutate_ack" -> {
                require(MOBILE_KB_FEATURE in features)
                val itemId = b["item_id"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                require(itemId == null || (itemId.isNotEmpty() && itemId.toByteArray().size <= 65536))
                require(b.str("summary").toByteArray().size <= 1024)
            }
            else -> error("unknown mandatory action")
        }
        // Cross-field business intervals retain original clocks, including skew.
        fun ranges(value: JsonElement) {
            if (value is JsonArray) value.forEach { ranges(it) }
            if (value is JsonObject) {
                if (value["start"] is JsonObject && value["end"] is JsonObject && value.obj("start")["utc"] != null) {
                    require(
                        OffsetDateTime.parse(value.obj("start").str("utc")).toInstant() <=
                            OffsetDateTime.parse(value.obj("end").str("utc")).toInstant(),
                    )
                }
                value.values.forEach { ranges(it) }
            }
        }
        ranges(m)
        return json.decodeFromString<SyncMessage>(text)
    }
    fun encode(message: SyncMessage): String {
        val text = json.encodeToString(message)
        decode(text)
        return text
    }
    private val scheduleJson = Json { ignoreUnknownKeys = false; encodeDefaults = false }
    private val schemaHasHotwords = schemaText.contains("\"mobile_hotwords_snapshot\"")
    private val schemaHasSpeakerClaim = schemaText.contains("\"mobile_speaker_claim_ack\"")
    private val schemaHasKbDelta = schemaText.contains("\"mobile_kb_delta_snapshot\"")
    private val supportedFeatures = setOf(
        "source-manifest-v1", "control-before-content-v1", "durable-receipts-v1",
        "audio-core-v1", "receipt-state-v1", "primary-clock-v1",
        WORK_VIEW_FEATURE, TIMELINE_VIEW_FEATURE, MOBILE_CHAT_FEATURE, MOBILE_KB_FEATURE,
        MOBILE_KB_DELTA_FEATURE, MOBILE_SCHEDULE_FEATURE, MOBILE_HOTWORDS_FEATURE, MOBILE_SPEAKER_CLAIM_FEATURE,
    )
    fun encodeMobileScheduleQuery(
        deviceId: String,
        messageId: String,
        sessionId: String,
        requestId: String,
        features: List<String>,
    ): String {
        require(MOBILE_SCHEDULE_FEATURE in features) { "missing $MOBILE_SCHEDULE_FEATURE" }
        require(features.size <= 16 && features.all { it in supportedFeatures }) { "unsupported feature" }
        val envelope = buildJsonObject {
            put("body", buildJsonObject {
                put("kind", "mobile_schedule_query")
                put("request_id", requestId)
            })
            put("device_id", deviceId)
            put("message_id", messageId)
            put("required_features", JsonArray(features.map { JsonPrimitive(it) }))
            put("schema_version", 1)
            put("session_id", sessionId)
        }
        val errors = validator.errors(envelope)
        require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        return scheduleJson.encodeToString(JsonObject.serializer(), envelope)
    }
    fun decodeScheduleOrMessage(text: String): DecodedScheduleMessage {
        require(text.toByteArray(Charsets.UTF_8).size <= 1024 * 1024)
        val m = json.parseToJsonElement(text).jsonObject
        val errors = validator.errors(m)
        require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        require(m.num("schema_version") == 1L)
        val b = m.obj("body")
        if (b.str("kind") != "mobile_schedule_snapshot") {
            return DecodedScheduleMessage.Envelope(decode(text))
        }
        val features = m.arr("required_features").map { it.jsonPrimitive.content }
        require(features.size <= 16 && MOBILE_SCHEDULE_FEATURE in features && features.all { it in supportedFeatures })
        validateMobileScheduleSnapshotBody(b)
        val snap = scheduleJson.decodeFromJsonElement(MobileScheduleSnapshotWire.serializer(), b)
        return DecodedScheduleMessage.ScheduleSnapshot(
            deviceId = m.str("device_id"),
            sessionId = m.str("session_id"),
            messageId = m.str("message_id"),
            snapshot = snap,
        )
    }
    fun encodeMobileHotwordsQuery(
        deviceId: String,
        messageId: String,
        sessionId: String,
        requestId: String,
        features: List<String>,
    ): String {
        require(MOBILE_HOTWORDS_FEATURE in features) { "missing $MOBILE_HOTWORDS_FEATURE" }
        require(features.size <= 16 && features.all { it in supportedFeatures }) { "unsupported feature" }
        require(isValidNonNilUuid(requestId)) { "invalid request_id" }
        val envelope = buildJsonObject {
            put("body", buildJsonObject {
                put("kind", "mobile_hotwords_query")
                put("request_id", requestId)
            })
            put("device_id", deviceId)
            put("message_id", messageId)
            put("required_features", JsonArray(features.map { JsonPrimitive(it) }))
            put("schema_version", 1)
            put("session_id", sessionId)
        }
        validateHotwordsEnvelopeFields(envelope)
        if (schemaHasHotwords) {
            val errors = validator.errors(envelope)
            require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        }
        return scheduleJson.encodeToString(JsonObject.serializer(), envelope)
    }
    fun encodeMobileHotwordsMutate(
        deviceId: String,
        messageId: String,
        sessionId: String,
        mutate: MobileHotwordsMutateWire,
        features: List<String>,
    ): String {
        require(MOBILE_HOTWORDS_FEATURE in features) { "missing $MOBILE_HOTWORDS_FEATURE" }
        require(features.size <= 16 && features.all { it in supportedFeatures }) { "unsupported feature" }
        require(isValidNonNilUuid(mutate.request_id)) { "invalid request_id" }
        require(mutate.client_updated_at_ms >= 0L) { "invalid client_updated_at_ms" }
        validateHotwordsList(mutate.hotwords)
        val envelope = buildJsonObject {
            put("body", buildJsonObject {
                put("client_updated_at_ms", mutate.client_updated_at_ms)
                put("hotword_correction_enabled", mutate.hotword_correction_enabled)
                put("hotword_fuzzy_pinyin", mutate.hotword_fuzzy_pinyin)
                put("hotword_use_kb_names", mutate.hotword_use_kb_names)
                put("hotwords", JsonArray(mutate.hotwords.map { JsonPrimitive(it) }))
                put("kind", "mobile_hotwords_mutate")
                put("request_id", mutate.request_id)
            })
            put("device_id", deviceId)
            put("message_id", messageId)
            put("required_features", JsonArray(features.map { JsonPrimitive(it) }))
            put("schema_version", 1)
            put("session_id", sessionId)
        }
        validateHotwordsEnvelopeFields(envelope)
        if (schemaHasHotwords) {
            val errors = validator.errors(envelope)
            require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        }
        return scheduleJson.encodeToString(JsonObject.serializer(), envelope)
    }
    fun decodeHotwordsOrMessage(text: String): DecodedHotwordsMessage {
        require(text.toByteArray(Charsets.UTF_8).size <= 1024 * 1024)
        val m = json.parseToJsonElement(text).jsonObject
        val b = m.obj("body")
        if (b.str("kind") != "mobile_hotwords_snapshot") {
            return DecodedHotwordsMessage.Envelope(decode(text))
        }
        validateHotwordsEnvelopeFields(m)
        val features = m.arr("required_features").map { it.jsonPrimitive.content }
        require(features.size <= 16 && MOBILE_HOTWORDS_FEATURE in features && features.all { it in supportedFeatures }) {
            "missing or unsupported hotwords feature"
        }
        validateMobileHotwordsSnapshotBody(b)
        val normalizedBody = normalizeSnapshotAsOf(b)
        if (schemaHasHotwords) {
            val schemaEnvelope = JsonObject(m.toMutableMap().apply { put("body", normalizedBody) })
            val errors = validator.errors(schemaEnvelope)
            require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        }
        val snap = scheduleJson.decodeFromJsonElement(MobileHotwordsSnapshotWire.serializer(), normalizedBody)
        return DecodedHotwordsMessage.HotwordsSnapshot(
            deviceId = m.str("device_id"),
            sessionId = m.str("session_id"),
            messageId = m.str("message_id"),
            snapshot = snap,
        )
    }
    fun encodeMobileSpeakerClaim(
        deviceId: String,
        messageId: String,
        sessionId: String,
        claim: MobileSpeakerClaimWire,
        features: List<String>,
    ): String {
        require(MOBILE_SPEAKER_CLAIM_FEATURE in features) { "missing $MOBILE_SPEAKER_CLAIM_FEATURE" }
        require(features.size <= 16 && features.all { it in supportedFeatures }) { "unsupported feature" }
        validateMobileSpeakerClaim(claim)
        val envelope = buildJsonObject {
            put("body", buildJsonObject {
                put("claimed_at_ms", claim.claimed_at_ms)
                put("enroll_voiceprint", claim.enroll_voiceprint)
                put("kind", "mobile_speaker_claim")
                put("person_name", claim.person_name.trim())
                put("request_id", claim.request_id)
                put("source_id", claim.source_id.trim())
                put(
                    "speaker_cluster_id",
                    claim.speaker_cluster_id?.trim()?.let(::JsonPrimitive) ?: JsonNull,
                )
                put("unit_index", claim.unit_index)
            })
            put("device_id", deviceId)
            put("message_id", messageId)
            put("required_features", JsonArray(features.map { JsonPrimitive(it) }))
            put("schema_version", 1)
            put("session_id", sessionId)
        }
        validateHotwordsEnvelopeFields(envelope)
        if (schemaHasSpeakerClaim) {
            val errors = validator.errors(envelope)
            require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        }
        return scheduleJson.encodeToString(JsonObject.serializer(), envelope)
    }
    fun decodeSpeakerClaimOrMessage(text: String): DecodedSpeakerClaimMessage {
        require(text.toByteArray(Charsets.UTF_8).size <= 1024 * 1024)
        val m = json.parseToJsonElement(text).jsonObject
        val b = m.obj("body")
        if (b.str("kind") != "mobile_speaker_claim_ack") {
            return DecodedSpeakerClaimMessage.Envelope(decode(text))
        }
        validateHotwordsEnvelopeFields(m)
        val features = m.arr("required_features").map { it.jsonPrimitive.content }
        require(features.size <= 16 && MOBILE_SPEAKER_CLAIM_FEATURE in features && features.all { it in supportedFeatures }) {
            "missing or unsupported speaker claim feature"
        }
        validateMobileSpeakerClaimAckBody(b)
        val normalizedBody = normalizeSnapshotAsOf(b)
        if (schemaHasSpeakerClaim) {
            val schemaEnvelope = JsonObject(m.toMutableMap().apply { put("body", normalizedBody) })
            val errors = validator.errors(schemaEnvelope)
            require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        }
        val ack = scheduleJson.decodeFromJsonElement(MobileSpeakerClaimAckWire.serializer(), normalizedBody)
        return DecodedSpeakerClaimMessage.ClaimAck(
            deviceId = m.str("device_id"),
            sessionId = m.str("session_id"),
            messageId = m.str("message_id"),
            ack = ack,
        )
    }

    fun encodeMobileKbDeltaQuery(
        deviceId: String,
        messageId: String,
        sessionId: String,
        query: MobileKbDeltaQueryWire,
        features: List<String>,
    ): String {
        require(MOBILE_KB_DELTA_FEATURE in features) { "missing $MOBILE_KB_DELTA_FEATURE" }
        require(features.size <= 16 && features.all { it in supportedFeatures }) { "unsupported feature" }
        validateMobileKbDeltaQuery(query)
        val envelope = buildJsonObject {
            put("body", buildJsonObject {
                query.archive_mode?.let { put("archive_mode", it) }
                query.date?.let { put("date", it) }
                put("kind", "mobile_kb_delta_query")
                query.known_cursor?.let { put("known_cursor", it) }
                query.known_etag?.let { put("known_etag", it) }
                query.month?.let { put("month", it) }
                query.query?.let { put("query", it) }
                put("request_id", query.request_id)
            })
            put("device_id", deviceId)
            put("message_id", messageId)
            put("required_features", JsonArray(features.map { JsonPrimitive(it) }))
            put("schema_version", 1)
            put("session_id", sessionId)
        }
        validateHotwordsEnvelopeFields(envelope)
        if (schemaHasKbDelta) {
            val errors = validator.errors(envelope)
            require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        }
        return scheduleJson.encodeToString(JsonObject.serializer(), envelope)
    }

    fun decodeKbDeltaOrMessage(text: String): DecodedKbDeltaMessage {
        require(text.toByteArray(Charsets.UTF_8).size <= 1024 * 1024)
        val m = json.parseToJsonElement(text).jsonObject
        val b = m.obj("body")
        if (b.str("kind") != "mobile_kb_delta_snapshot") {
            return DecodedKbDeltaMessage.Envelope(decode(text))
        }
        validateHotwordsEnvelopeFields(m)
        val features = m.arr("required_features").map { it.jsonPrimitive.content }
        require(features.size <= 16 && MOBILE_KB_DELTA_FEATURE in features && features.all { it in supportedFeatures }) {
            "missing or unsupported kb delta feature"
        }
        validateMobileKbDeltaSnapshotBody(b)
        val normalizedBody = normalizeSnapshotAsOf(b)
        if (schemaHasKbDelta) {
            val schemaEnvelope = JsonObject(m.toMutableMap().apply { put("body", normalizedBody) })
            val errors = validator.errors(schemaEnvelope)
            require(errors.isEmpty()) { "schema validation failed: ${errors.joinToString("; ")}" }
        }
        val snap = scheduleJson.decodeFromJsonElement(MobileKbDeltaSnapshotWire.serializer(), normalizedBody)
        return DecodedKbDeltaMessage.DeltaSnapshot(
            deviceId = m.str("device_id"),
            sessionId = m.str("session_id"),
            messageId = m.str("message_id"),
            snapshot = snap,
        )
    }
}
