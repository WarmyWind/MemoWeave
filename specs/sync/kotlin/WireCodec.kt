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

/** Shared by the JVM conformance runner and the Android transport consumer. */
class SyncWireCodec(schemaText:String) {
    private val json=Json { ignoreUnknownKeys=false; classDiscriminator="kind"; encodeDefaults=false }
    private val validator=WireSchemaValidator(json.parseToJsonElement(schemaText).jsonObject)
    private val max=9007199254740991L
    private fun JsonObject.num(key:String)=getValue(key).jsonPrimitive.long
    private fun JsonObject.str(key:String)=getValue(key).jsonPrimitive.content
    private fun JsonObject.obj(key:String)=getValue(key).jsonObject
    private fun JsonObject.arr(key:String)=getValue(key).jsonArray
    private fun digest(s:String)=Regex("[a-f0-9]{64}").matches(s)
    private fun control(c:JsonObject){require(c.num("version") in 1..max);require(c.obj("epochs").num("policy") in 1..max);require(c.obj("epochs").num("deletion") in 1..max)}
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
    fun decode(text:String):SyncMessage {
        require(text.toByteArray(Charsets.UTF_8).size<=1024*1024)
        val m=json.parseToJsonElement(text).jsonObject
        require(validator.errors(m).isEmpty())
        require(m.num("schema_version")==1L)
        val features=m.arr("required_features").map { it.jsonPrimitive.content }
        val b=m.obj("body")
        val supported = listOf("source-manifest-v1", "control-before-content-v1", "durable-receipts-v1",
            "audio-core-v1", "receipt-state-v1", "primary-clock-v1", WORK_VIEW_FEATURE, TIMELINE_VIEW_FEATURE, MOBILE_CHAT_FEATURE, MOBILE_KB_FEATURE)
        require(features.size <= 16 && features.all { feature ->
            feature in supported || (b.str("kind") == "control_applied" &&
                feature in listOf(TASK_CACHE_RECEIPT, TIMELINE_CACHE_RECEIPT))
        })
        if(b.str("kind")=="manifest") {
            val layout=b.obj("manifest")["audio_layout"]
            if(layout!=null && layout!=JsonNull) {
                val a=layout.jsonObject
                require(a.num("sample_rate")==16000L && a.num("input_start")>=0 && a.num("input_start")<=a.num("core_start") && a.num("core_start")<a.num("core_end") && a.num("core_end")<=a.num("input_end") && a.num("input_end")<=max && a.num("input_end")-a.num("input_start")<=480000)
            }
        }
        when(b.str("kind")){
            "hello"->{control(b.obj("control"));require(b.obj("identity").str("device_id")==m.str("device_id"));require(digest(b.obj("identity").str("certificate_sha256")))}
            "control_snapshot"->{
                control(b.obj("control"));val s=b.arr("sources");val p=b.arr("purges");require(s.size<=16 && p.size<=1000)
                require(s.map{it.jsonObject.str("source_id")}.toSet().size==s.size)
                s.forEach{val c=it.jsonObject;require(c.str("source_id").isNotEmpty() && c.str("source_id").toByteArray().size<=128);if(c.str("desired")=="active")require(c["active_until"]!=null && c["active_until"]!=JsonNull)}
                p.forEach{require(it.jsonObject.arr("sources").size in 1..4096)}
            }
            "control_applied"->{
                control(b.obj("control"));val p=b.arr("positions");require(p.size<=16 && b.arr("purge_receipts").size<=1000)
                require(p.map{it.jsonObject.str("source_id")}.toSet().size==p.size)
                p.forEach{val v=it.jsonObject;require(v.str("source_id").isNotEmpty() && v.str("source_id").toByteArray().size<=128)
                    val stamp=v["stopped_at"];val last=v["last_source"]
                    if(stamp!=null && stamp!=JsonNull){require(stamp.jsonObject.num("elapsed_ms") in 0..max);require(stamp.jsonObject.str("device_id")==m.str("device_id"));require(stamp.jsonObject.str("boot_id")==b.str("boot_id"))}
                    if(last!=null && last!=JsonNull){require(last.jsonObject.str("device_id")==m.str("device_id"));if(v.str("observed") in listOf("paused","stopped"))require(stamp!=null && stamp!=JsonNull)}
                }
            }
            "manifest"->{val f=b.obj("manifest");control(f.obj("control"));require(f.str("kind")=="microphone");require(f.obj("source").str("device_id")==m.str("device_id"));val total=f.num("total_bytes");require(total in 1..134217728L);require(f.str("mime_type").isNotEmpty() && f.str("mime_type").toByteArray().size<=128);require(digest(f.str("content_sha256")));val chunks=f.arr("chunks");require(chunks.size.toLong()==(total+262143)/262144);chunks.forEachIndexed{i,v->val c=v.jsonObject;require(c.num("index")==i.toLong() && c.num("bytes")==minOf(262144,total-i*262144L));require(digest(c.str("sha256")))}}
            "missing_chunks"->{require(digest(b.str("manifest_sha256")));val a=b.arr("indices");require(a.size<=512 && a.size==a.toSet().size && a.all{it.jsonPrimitive.long in 0..511})}
            "chunk"->{require(digest(b.str("manifest_sha256")) && digest(b.str("sha256")));require(b.num("index") in 0..511 && b.num("bytes") in 1..262144)}
            "receipt"->{val r=b.obj("receipt");require(digest(r.str("manifest_sha256")));val receipt=r.obj("receipt");if(receipt.str("kind")=="processed_at_memory_seq")require(receipt.num("memory_seq") in 1..max)}
            "work_query" -> {
                val sources=b.arr("sources")
                require(WORK_VIEW_FEATURE in features && sources.size in 1..64 && sources.size==sources.toSet().size)
                require(sources.all { it.jsonObject.str("device_id")==m.str("device_id") })
            }
            "work_snapshot" -> {
                val tasks=b.arr("tasks").map { it.jsonObject }
                require(WORK_VIEW_FEATURE in features && tasks.size<=32)
                lease(b, tasks.isNotEmpty())
                require(tasks.map { it.obj("revision").str("entity_id") }.toSet().size==tasks.size)
                for (task in tasks) {
                    val sources=task.arr("sources")
                    val title=task.str("title")
                    require(task.obj("revision").num("number") in 1..max && sources.size in 1..64 && sources.size==sources.toSet().size)
                    require(title.isNotBlank() && title.codePointCount(0,title.length)<=128 && title.none { Character.isISOControl(it) })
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
                            require(OffsetDateTime.parse(range.obj("start").str("utc")).toInstant() <=
                                OffsetDateTime.parse(range.obj("end").str("utc")).toInstant())
                        }
                        else -> error("timeline event has no occurrence date")
                    }
                }
            }
            "clock_reply"->{require(OffsetDateTime.parse(b.obj("receiver_sent").str("utc")).toInstant()>=OffsetDateTime.parse(b.obj("receiver_received").str("utc")).toInstant());val stamp=b["receiver_monotonic"];if(stamp!=null && stamp!=JsonNull){require(stamp.jsonObject.str("device_id")==m.str("device_id") && stamp.jsonObject.str("boot_id")==b.str("receiver_boot") && stamp.jsonObject.num("elapsed_ms") in 0..max)}}
            "clock_probe"->{}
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
                require(itemId == null || (itemId.isNotEmpty() && itemId.toByteArray().size <= 256))
                require(b.str("summary").toByteArray().size <= 1024)
            }
            else->error("unknown mandatory action")
        }
        // Cross-field business intervals retain original clocks, including skew.
        fun ranges(value:JsonElement){
            if(value is JsonArray)value.forEach{ranges(it)}
            if(value is JsonObject){
                if(value["start"] is JsonObject && value["end"] is JsonObject && value.obj("start")["utc"]!=null)
                    require(OffsetDateTime.parse(value.obj("start").str("utc")).toInstant()<=OffsetDateTime.parse(value.obj("end").str("utc")).toInstant())
                value.values.forEach{ranges(it)}
            }
        };ranges(m)
        return json.decodeFromString<SyncMessage>(text)
    }
    fun encode(message:SyncMessage):String {val text=json.encodeToString(message);decode(text);return text}
}
