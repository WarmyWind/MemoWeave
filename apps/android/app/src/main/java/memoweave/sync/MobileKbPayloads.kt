package memoweave.sync

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import memoweave.syncwire.MobileKbEdge
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileKbSnapshotData
import memoweave.syncwire.MobileTimelineItem

@Serializable
data class QueuedKbMutation(
    val id: String,
    val op: String,
    val payloadJson: String,
    val createdAtIso: String,
    val localItemId: String? = null,
)

@Serializable
data class MobileKbState(
    val profileId: String? = null,
    val asOfIso: String? = null,
    val activeDates: List<String> = emptyList(),
    val nodes: List<MobileKbNode> = emptyList(),
    val edges: List<MobileKbEdge> = emptyList(),
    val timelineEntries: List<MobileTimelineItem> = emptyList(),
    val archivedCount: Long = 0L,
    val duplicateSuggestionsCount: Long = 0L,
    val pendingMutations: List<QueuedKbMutation> = emptyList(),
    val serverBaseline: MobileKbSnapshotData? = null,
    val serverBaselineEtag: String? = null,
    val serverBaselineCursor: Long = 0L,
    val serverBaselineScopeKey: String? = null,
)

enum class KbDeltaApplyOutcome {
    APPLIED_NOT_MODIFIED,
    APPLIED_DELTA,
    APPLIED_FULL,
    ETAG_MISMATCH,
}

data class DeletedTimelineBackup(
    val index: Int,
    val item: MobileTimelineItem,
    val queuedMutationId: String?,
)

data class DeletedNodeBackup(
    val index: Int,
    val node: MobileKbNode,
    val incidentEdges: List<MobileKbEdge>,
    val queuedMutationId: String?,
)

@Serializable
data class CreateTimelinePayload(
    val entry_type: String,
    val title: String,
    val body: String = "",
    val occurred_date: String,
    val occurred_time: String = "",
    val tags: List<String> = emptyList(),
    val todo_status: String? = null,
)

@Serializable
data class UpdateTimelinePayload(
    val entry_id: String,
    val entry_type: String? = null,
    val title: String? = null,
    val body: String? = null,
    val occurred_date: String? = null,
    val occurred_time: String? = null,
    val tags: List<String>? = null,
    val todo_status: String? = null,
)

@Serializable
data class DeleteTimelinePayload(val entry_id: String)

@Serializable
data class ToggleTodoPayload(val entry_id: String, val todo_status: String)

@Serializable
data class CreateNodePayload(
    val kind: String,
    val title: String,
    val summary: String = "",
    val tags: List<String> = emptyList(),
    val aliases: List<String> = emptyList(),
    val role: String? = null,
)

@Serializable
data class UpdateNodePayload(
    val node_id: String,
    val kind: String? = null,
    val title: String? = null,
    val summary: String? = null,
    val tags: List<String>? = null,
    val aliases: List<String>? = null,
    val role: String? = null,
)

@Serializable
data class DeleteNodePayload(val node_id: String)

@Serializable
data class ArchiveTargetPayload(val target_kind: String, val target_id: String)

@Serializable
data class ArchiveItemsPayload(
    val targets: List<ArchiveTargetPayload>,
    val archive_bucket: String? = null,
    val archive_reason: String? = null,
)

@Serializable
data class CurateTimelinePayload(val date: String? = null)

@Serializable
data class AddVoiceBookmarkPayload(
    val client_bookmark_id: String,
    val created_at_ms: Long,
    val offset_ms: Long,
    val recording_started_ms: Long = maxOf(0L, created_at_ms - offset_ms),
    val category: String,
    val label: String,
    val note: String,
)

fun mapVoiceBookmarkCategoryToWire(raw: String?): String = when (raw?.trim()?.lowercase()) {
    "decision" -> "decision"
    "action", "todo" -> "todo"
    "question" -> "question"
    else -> "highlight"
}

@Serializable
data class SmartArchiveCandidate(
    val id: String,
    val kind: String,
    val title: String,
    val reason: String,
    val bucket: String,
    val occurredDate: String? = null,
)

@Serializable
data class ApplySmartArchivePayload(
    val ids: List<String>,
    val targets: List<ArchiveTargetPayload>,
)

object MobileKbPayloadJson {
    private val json = Json { encodeDefaults = false }
    private val wireJson = Json { encodeDefaults = true }
    private val parser = Json { ignoreUnknownKeys = true }
    fun createTimeline(p: CreateTimelinePayload): String = json.encodeToString(p)
    fun updateTimeline(p: UpdateTimelinePayload): String = json.encodeToString(p)
    fun deleteTimeline(entryId: String): String = json.encodeToString(DeleteTimelinePayload(entryId))
    fun toggleTodo(entryId: String, status: String): String = json.encodeToString(ToggleTodoPayload(entryId, status))
    fun createNode(p: CreateNodePayload): String = json.encodeToString(p)
    fun updateNode(p: UpdateNodePayload): String = json.encodeToString(p)
    fun deleteNode(nodeId: String): String = json.encodeToString(DeleteNodePayload(nodeId))
    fun archiveItems(kind: String, id: String, bucket: String? = null, reason: String? = null): String =
        json.encodeToString(ArchiveItemsPayload(listOf(ArchiveTargetPayload(kind, id)), bucket, reason))
    fun archiveTargets(targets: List<ArchiveTargetPayload>, bucket: String? = null, reason: String? = null): String =
        json.encodeToString(ArchiveItemsPayload(targets, bucket, reason))
    fun applySmartArchive(candidates: List<SmartArchiveCandidate>): String = json.encodeToString(
        ApplySmartArchivePayload(
            ids = candidates.map { it.id }.distinct(),
            targets = candidates.map { ArchiveTargetPayload(it.kind, it.id) }.distinct(),
        ),
    )
    fun curateTimeline(date: String?): String = json.encodeToString(CurateTimelinePayload(date))
    fun addVoiceBookmark(p: AddVoiceBookmarkPayload): String = wireJson.encodeToString(p)

    /**
     * Parses Desktop's `suggest_smart_archive` response (`MobileKbMutateAck.item_id`).
     * Supports both compact `{id, kind, title, reason, bucket}` objects and Desktop's
     * `{target_id, target_kind, title, reason, archive_bucket, occurred_date}` format.
     */
    fun parseSmartArchiveCandidates(raw: String?): List<SmartArchiveCandidate> {
        val text = raw?.trim().orEmpty()
        if (text.isEmpty()) return emptyList()
        val root = runCatching { parser.parseToJsonElement(text) }.getOrNull() ?: return emptyList()
        val array: JsonArray = when (root) {
            is JsonArray -> root
            is JsonObject -> root["candidates"]?.jsonArray
                ?: root["suggestions"]?.jsonArray
                ?: return emptyList()
            else -> return emptyList()
        }
        return array.mapNotNull { elem ->
            val obj = runCatching { elem.jsonObject }.getOrNull() ?: return@mapNotNull null
            val id = obj["id"]?.jsonPrimitive?.contentOrNull
                ?: obj["target_id"]?.jsonPrimitive?.contentOrNull
                ?: return@mapNotNull null
            if (id.isBlank()) return@mapNotNull null
            val rawKind = obj["kind"]?.jsonPrimitive?.contentOrNull
                ?: obj["target_kind"]?.jsonPrimitive?.contentOrNull
                ?: "node"
            val kind = if (rawKind.equals("timeline", ignoreCase = true)) "timeline" else "node"
            val title = (obj["title"]?.jsonPrimitive?.contentOrNull ?: id).trim().ifBlank { id }
            val reason = (obj["reason"]?.jsonPrimitive?.contentOrNull ?: "建议归档收纳").trim()
            val bucket = (obj["bucket"]?.jsonPrimitive?.contentOrNull
                ?: obj["archive_bucket"]?.jsonPrimitive?.contentOrNull
                ?: "智能归档").trim()
            val occurredDate = obj["occurred_date"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
            SmartArchiveCandidate(
                id = id,
                kind = kind,
                title = title,
                reason = reason,
                bucket = bucket,
                occurredDate = occurredDate,
            )
        }.distinctBy { "${it.kind}:${it.id}" }
    }
}
