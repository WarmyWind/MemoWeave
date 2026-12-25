package memoweave.sync

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import memoweave.syncwire.KB_DELTA_MODE_DELTA
import memoweave.syncwire.KB_DELTA_MODE_FULL
import memoweave.syncwire.KB_DELTA_MODE_NOT_MODIFIED
import memoweave.syncwire.MobileKbDeltaSnapshotWire
import memoweave.syncwire.MobileKbEdge
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileKbSnapshotData
import memoweave.syncwire.MobileTimelineItem
import memoweave.syncwire.computeCanonicalKbSnapshotEtag
import java.io.File
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.format.DateTimeFormatter
import java.util.UUID

internal fun isRetryableKbMutationError(errorSummary: String?): Boolean {
    val raw = errorSummary?.trim().orEmpty()
    if (raw.isEmpty()) return true
    val lower = raw.lowercase()
    val nonRetryableTokens = listOf(
        "invalid_request",
        "invalid_input",
        "invalid_argument",
        "invalid_param",
        "validation_error",
        "entry_not_found",
        "node_not_found",
        "not_found",
        "permission_denied",
        "unauthorized",
        "forbidden",
        "unsupported_op",
        "unknown_op",
        "参数无效",
        "缺少记录标识",
        "记录标识无效",
        "缺少待办标识",
        "待办标识无效",
        "缺少节点标识",
        "不支持的同步操作",
        "标题不能为空",
        "节点名称不能为空",
        "不存在",
        "未找到",
        "无权限",
    )
    if (nonRetryableTokens.any { lower.contains(it) }) return false
    val retryableTokens = listOf(
        "memory_disabled",
        "kb_storage_error",
        "busy",
        "locked",
        "timeout",
        "timed_out",
        "temporary",
        "temporarily",
        "unavailable",
        "storage_error",
        "database is locked",
        "sqlite",
        "io_error",
        "network",
        "retry",
        "rate_limit",
        "overloaded",
        "已关闭",
        "繁忙",
        "超时",
        "暂时",
        "存储失败",
        "数据库",
        "稍后重试",
    )
    if (retryableTokens.any { lower.contains(it) }) return true
    // Unknown server/network error -> treat as retryable up to bounded retry cap so offline edits are never silently dropped.
    return true
}

internal fun resolveClientMutationRequestId(mutationId: String?): String {
    val candidate = mutationId?.trim().orEmpty()
    if (candidate.isEmpty()) return UUID.randomUUID().toString()
    val isCanonicalNonNilUuid = runCatching {
        val parsed = UUID.fromString(candidate)
        parsed.toString().equals(candidate, ignoreCase = true) &&
            candidate != "00000000-0000-0000-0000-000000000000"
    }.getOrDefault(false)
    return if (isCanonicalNonNilUuid) {
        candidate.lowercase()
    } else {
        UUID.nameUUIDFromBytes(candidate.toByteArray(Charsets.UTF_8)).toString()
    }
}

private val REMAP_SCALAR_ID_KEYS = setOf(
    "entry_id",
    "node_id",
    "source_id",
    "target_id",
    "project_id",
    "item_id",
    "id",
)

private val REMAP_ARRAY_ID_KEYS = setOf(
    "item_ids",
    "ids",
    "entry_ids",
    "node_ids",
    "person_ids",
)

internal fun rewriteTempIdInPayloadJson(payloadJson: String, tempId: String, realId: String): String {
    if (tempId.isBlank() || realId.isBlank() || tempId == realId || !payloadJson.contains(tempId)) {
        return payloadJson
    }
    val root = runCatching { Json.parseToJsonElement(payloadJson) }.getOrNull() ?: return payloadJson
    var changed = false

    fun transform(elem: JsonElement): JsonElement = when (elem) {
        is JsonObject -> {
            val mapped = LinkedHashMap<String, JsonElement>(elem.size)
            for ((key, value) in elem) {
                val nextVal = when {
                    key in REMAP_SCALAR_ID_KEYS && value is JsonPrimitive && value.isString && value.content == tempId -> {
                        changed = true
                        JsonPrimitive(realId)
                    }
                    key in REMAP_ARRAY_ID_KEYS && value is JsonArray -> {
                        JsonArray(
                            value.map { item ->
                                if (item is JsonPrimitive && item.isString && item.content == tempId) {
                                    changed = true
                                    JsonPrimitive(realId)
                                } else {
                                    transform(item)
                                }
                            },
                        )
                    }
                    else -> transform(value)
                }
                mapped[key] = nextVal
            }
            JsonObject(mapped)
        }
        is JsonArray -> JsonArray(elem.map { transform(it) })
        else -> elem
    }

    val updated = transform(root)
    return if (changed) Json.encodeToString(JsonElement.serializer(), updated) else payloadJson
}

class FileMobileKbStore(private val stateFile: File) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val retryFile = File(stateFile.parentFile, "${stateFile.name}.retries.json")
    private val lock = Any()
    private val retryCounts: MutableMap<String, Int> = loadRetryCounts()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state = mutableState.asStateFlow()
    private val mutableLastMutationError = MutableStateFlow<String?>(null)
    val lastMutationError = mutableLastMutationError.asStateFlow()

    fun hasPendingMutation(mutationId: String): Boolean =
        mutableState.value.pendingMutations.any { it.id == mutationId }

    fun pendingMutationById(mutationId: String): QueuedKbMutation? =
        mutableState.value.pendingMutations.firstOrNull { it.id == mutationId }

    fun mutationRetryCount(mutationId: String): Int = synchronized(lock) {
        retryCounts[mutationId] ?: 0
    }

    fun clearLastMutationError() {
        mutableLastMutationError.value = null
    }

    fun createTimelineEntry(
        title: String,
        body: String,
        entryType: String,
        occurredDate: String,
        occurredTime: String = LocalTime.now().format(DateTimeFormatter.ofPattern("HH:mm")),
        tags: List<String> = emptyList(),
    ): Pair<MobileTimelineItem, QueuedKbMutation> {
        val cleanTitle = title.trim()
        require(cleanTitle.isNotEmpty()) { "标题不能为空" }
        val cleanTags = tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct().take(16)
        val todoStatus = if (entryType == "todo") "open" else null
        val item = MobileTimelineItem(
            archived = false,
            body = body.trim(),
            entry_type = entryType,
            id = UUID.randomUUID().toString(),
            occurred_date = occurredDate,
            occurred_time = occurredTime,
            project_label = null,
            source_type = "mobile",
            tags = cleanTags,
            title = cleanTitle,
            todo_status = todoStatus,
        )
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = "create_timeline_entry",
            payloadJson = MobileKbPayloadJson.createTimeline(
                CreateTimelinePayload(entryType, cleanTitle, item.body, occurredDate, occurredTime, cleanTags, todoStatus),
            ),
            createdAtIso = Instant.now().toString(),
            localItemId = item.id,
        )
        updateState { cur ->
            val dates = (cur.activeDates + occurredDate).distinct().sortedDescending()
            cur.copy(
                timelineEntries = listOf(item) + cur.timelineEntries,
                activeDates = dates,
                pendingMutations = cur.pendingMutations + mutation,
            )
        }
        return item to mutation
    }

    fun updateTimelineEntry(
        entryId: String,
        title: String,
        body: String,
        entryType: String,
        occurredDate: String,
        tags: List<String>,
    ): QueuedKbMutation {
        val cleanTitle = title.trim()
        require(cleanTitle.isNotEmpty()) { "标题不能为空" }
        val cleanTags = tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct().take(16)
        val existing = mutableState.value.timelineEntries.firstOrNull { it.id == entryId }
        val todoStatus = if (entryType == "todo") existing?.todo_status ?: "open" else null
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = "update_timeline_entry",
            payloadJson = MobileKbPayloadJson.updateTimeline(
                UpdateTimelinePayload(
                    entry_id = entryId,
                    entry_type = entryType,
                    title = cleanTitle,
                    body = body.trim(),
                    occurred_date = occurredDate,
                    tags = cleanTags,
                    todo_status = todoStatus,
                ),
            ),
            createdAtIso = Instant.now().toString(),
            localItemId = entryId,
        )
        updateState { cur ->
            val updated = cur.timelineEntries.map {
                if (it.id == entryId) {
                    it.copy(
                        title = cleanTitle,
                        body = body.trim(),
                        entry_type = entryType,
                        occurred_date = occurredDate,
                        tags = cleanTags,
                        todo_status = todoStatus,
                    )
                } else it
            }
            val dates = (cur.activeDates + occurredDate).distinct().sortedDescending()
            cur.copy(timelineEntries = updated, activeDates = dates, pendingMutations = cur.pendingMutations + mutation)
        }
        return mutation
    }

    fun toggleTodo(entryId: String, done: Boolean): QueuedKbMutation {
        val nextStatus = if (done) "done" else "open"
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = "toggle_todo",
            payloadJson = MobileKbPayloadJson.toggleTodo(entryId, nextStatus),
            createdAtIso = Instant.now().toString(),
            localItemId = entryId,
        )
        updateState { cur ->
            cur.copy(
                timelineEntries = cur.timelineEntries.map {
                    if (it.id == entryId) it.copy(todo_status = nextStatus) else it
                },
                pendingMutations = cur.pendingMutations + mutation,
            )
        }
        return mutation
    }

    fun deleteTimelineEntry(entryId: String): DeletedTimelineBackup? {
        var backup: DeletedTimelineBackup? = null
        updateState { cur ->
            val idx = cur.timelineEntries.indexOfFirst { it.id == entryId }
            if (idx < 0) return@updateState cur
            val item = cur.timelineEntries[idx]
            val wasUnsyncedCreate = cur.pendingMutations.any { it.op == "create_timeline_entry" && it.localItemId == entryId }
            val nextPending = if (wasUnsyncedCreate) {
                cur.pendingMutations.filterNot { it.localItemId == entryId }
            } else {
                val m = QueuedKbMutation(
                    id = UUID.randomUUID().toString(),
                    op = "delete_timeline_entry",
                    payloadJson = MobileKbPayloadJson.deleteTimeline(entryId),
                    createdAtIso = Instant.now().toString(),
                    localItemId = entryId,
                )
                backup = DeletedTimelineBackup(idx, item, m.id)
                cur.pendingMutations + m
            }
            if (backup == null) backup = DeletedTimelineBackup(idx, item, null)
            cur.copy(
                timelineEntries = cur.timelineEntries.filterNot { it.id == entryId },
                pendingMutations = nextPending,
            )
        }
        return backup
    }

    fun restoreTimelineEntry(backup: DeletedTimelineBackup) = updateState { cur ->
        if (cur.timelineEntries.any { it.id == backup.item.id }) return@updateState cur
        val next = cur.timelineEntries.toMutableList()
        next.add(backup.index.coerceIn(0, next.size), backup.item)
        val filteredPending = if (backup.queuedMutationId != null) {
            cur.pendingMutations.filterNot { it.id == backup.queuedMutationId }
        } else {
            cur.pendingMutations
        }
        cur.copy(timelineEntries = next, pendingMutations = filteredPending)
    }

    fun createNode(
        kind: String,
        title: String,
        summary: String,
        tags: List<String>,
        aliases: List<String>,
        role: String?,
    ): Pair<MobileKbNode, QueuedKbMutation> {
        val cleanTitle = title.trim()
        require(cleanTitle.isNotEmpty()) { "节点名称不能为空" }
        val cleanTags = tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct().take(16)
        val cleanAliases = aliases.map { it.trim() }.filter { it.isNotEmpty() }.distinct().take(16)
        val cleanRole = role?.trim()?.takeIf { it.isNotEmpty() }
        val node = MobileKbNode(
            aliases = cleanAliases,
            archived = false,
            id = "local-node:${UUID.randomUUID()}",
            kind = kind,
            label = cleanTitle,
            project_id = null,
            relation_count = 0L,
            role = cleanRole,
            summary = summary.trim(),
            tags = cleanTags,
            verified = true,
        )
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = "create_node",
            payloadJson = MobileKbPayloadJson.createNode(
                CreateNodePayload(kind, cleanTitle, node.summary, cleanTags, cleanAliases, cleanRole),
            ),
            createdAtIso = Instant.now().toString(),
            localItemId = node.id,
        )
        updateState { cur ->
            cur.copy(nodes = listOf(node) + cur.nodes, pendingMutations = cur.pendingMutations + mutation)
        }
        return node to mutation
    }

    fun updateNode(
        nodeId: String,
        kind: String,
        title: String,
        summary: String,
        tags: List<String>,
        aliases: List<String>,
        role: String?,
    ): QueuedKbMutation {
        val cleanTitle = title.trim()
        require(cleanTitle.isNotEmpty()) { "节点名称不能为空" }
        val cleanTags = tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct().take(16)
        val cleanAliases = aliases.map { it.trim() }.filter { it.isNotEmpty() }.distinct().take(16)
        val cleanRole = role?.trim()?.takeIf { it.isNotEmpty() }
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = "update_node",
            payloadJson = MobileKbPayloadJson.updateNode(
                UpdateNodePayload(nodeId, kind, cleanTitle, summary.trim(), cleanTags, cleanAliases, cleanRole),
            ),
            createdAtIso = Instant.now().toString(),
            localItemId = nodeId,
        )
        updateState { cur ->
            cur.copy(
                nodes = cur.nodes.map {
                    if (it.id == nodeId) {
                        it.copy(
                            kind = kind,
                            label = cleanTitle,
                            summary = summary.trim(),
                            tags = cleanTags,
                            aliases = cleanAliases,
                            role = cleanRole,
                        )
                    } else it
                },
                pendingMutations = cur.pendingMutations + mutation,
            )
        }
        return mutation
    }

    fun deleteNode(nodeId: String): DeletedNodeBackup? {
        var backup: DeletedNodeBackup? = null
        updateState { cur ->
            val idx = cur.nodes.indexOfFirst { it.id == nodeId }
            if (idx < 0) return@updateState cur
            val node = cur.nodes[idx]
            val incident = cur.edges.filter { it.from == nodeId || it.to == nodeId }
            val wasUnsyncedCreate = cur.pendingMutations.any { it.op == "create_node" && it.localItemId == nodeId }
            val nextPending = if (wasUnsyncedCreate) {
                cur.pendingMutations.filterNot { it.localItemId == nodeId }
            } else {
                val m = QueuedKbMutation(
                    id = UUID.randomUUID().toString(),
                    op = "delete_node",
                    payloadJson = MobileKbPayloadJson.deleteNode(nodeId),
                    createdAtIso = Instant.now().toString(),
                    localItemId = nodeId,
                )
                backup = DeletedNodeBackup(idx, node, incident, m.id)
                cur.pendingMutations + m
            }
            if (backup == null) backup = DeletedNodeBackup(idx, node, incident, null)
            cur.copy(
                nodes = cur.nodes.filterNot { it.id == nodeId },
                edges = cur.edges.filterNot { it.from == nodeId || it.to == nodeId },
                pendingMutations = nextPending,
            )
        }
        return backup
    }

    fun restoreNode(backup: DeletedNodeBackup) = updateState { cur ->
        if (cur.nodes.any { it.id == backup.node.id }) return@updateState cur
        val nextNodes = cur.nodes.toMutableList()
        nextNodes.add(backup.index.coerceIn(0, nextNodes.size), backup.node)
        val filteredPending = if (backup.queuedMutationId != null) {
            cur.pendingMutations.filterNot { it.id == backup.queuedMutationId }
        } else cur.pendingMutations
        cur.copy(
            nodes = nextNodes,
            edges = (cur.edges + backup.incidentEdges).distinctBy { it.id },
            pendingMutations = filteredPending,
        )
    }

    fun setArchived(targetKind: String, targetId: String, archived: Boolean): QueuedKbMutation {
        val op = if (archived) "archive_items" else "unarchive_items"
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = op,
            payloadJson = MobileKbPayloadJson.archiveItems(targetKind, targetId),
            createdAtIso = Instant.now().toString(),
            localItemId = targetId,
        )
        updateState { cur ->
            val nextNodes = if (targetKind == "node") {
                cur.nodes.map { if (it.id == targetId) it.copy(archived = archived) else it }
            } else cur.nodes
            val nextTimeline = if (targetKind == "timeline") {
                cur.timelineEntries.map { if (it.id == targetId) it.copy(archived = archived) else it }
            } else cur.timelineEntries
            val archivedCount = nextNodes.count { it.archived }.toLong() + nextTimeline.count { it.archived }.toLong()
            cur.copy(
                nodes = nextNodes,
                timelineEntries = nextTimeline,
                archivedCount = archivedCount,
                pendingMutations = cur.pendingMutations + mutation,
            )
        }
        return mutation
    }

    private fun buildVoiceBookmarkPayloadJson(bookmark: memoweave.capture.VoiceBookmark): String {
        val cat = bookmark.categoryEnum
        val wireCategory = mapVoiceBookmarkCategoryToWire(bookmark.category)
        val autoLabel = "${cat.label} · ${memoweave.capture.formatBookmarkOffset(bookmark.offsetMs)}"
        val wireLabel = bookmark.label.trim().let { raw ->
            if (raw.isEmpty() || raw == autoLabel) cat.label else raw
        }
        val safeOffsetMs = bookmark.offsetMs.coerceAtLeast(0L)
        val recordingStartedMs = maxOf(0L, bookmark.createdMs - safeOffsetMs)
        val payload = AddVoiceBookmarkPayload(
            client_bookmark_id = bookmark.id,
            created_at_ms = bookmark.createdMs,
            offset_ms = safeOffsetMs,
            recording_started_ms = recordingStartedMs,
            category = wireCategory,
            label = wireLabel,
            note = bookmark.note.trim(),
        )
        return MobileKbPayloadJson.addVoiceBookmark(payload)
    }

    /**
     * Enqueues a persistent offline `add_voice_bookmark` KB mutation using the exact Desktop
     * wire contract (`client_bookmark_id`, `created_at_ms`, `offset_ms`, `recording_started_ms`,
     * `category`, `label`, `note`).
     */
    fun enqueueVoiceBookmark(bookmark: memoweave.capture.VoiceBookmark): QueuedKbMutation {
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = "add_voice_bookmark",
            payloadJson = buildVoiceBookmarkPayloadJson(bookmark),
            createdAtIso = Instant.ofEpochMilli(bookmark.createdMs).toString(),
            localItemId = bookmark.id,
        )
        var effectiveMutation = mutation
        updateState { cur ->
            val existing = cur.pendingMutations.firstOrNull {
                it.op == "add_voice_bookmark" && it.localItemId == bookmark.id
            }
            if (existing != null) {
                effectiveMutation = existing
                cur
            } else {
                cur.copy(pendingMutations = cur.pendingMutations + mutation)
            }
        }
        return effectiveMutation
    }

    /**
     * Refreshes an already-queued offline `add_voice_bookmark` payload in-place after the user
     * edits category/label/note in `VoiceBookmarkDetailSheet`, preserving mutation ID and FIFO order.
     */
    fun refreshPendingVoiceBookmark(bookmark: memoweave.capture.VoiceBookmark): Boolean =
        refreshPendingVoiceBookmarkMutation(bookmark) != null

    /**
     * Refreshes a pending `add_voice_bookmark` mutation in-place (preserving ID and FIFO order)
     * and returns the updated mutation, or `null` if no pending mutation exists for this bookmark.
     */
    fun refreshPendingVoiceBookmarkMutation(bookmark: memoweave.capture.VoiceBookmark): QueuedKbMutation? {
        var refreshed: QueuedKbMutation? = null
        val nextPayload = buildVoiceBookmarkPayloadJson(bookmark)
        updateState { cur ->
            val nextList = cur.pendingMutations.map { m ->
                if (m.op == "add_voice_bookmark" && m.localItemId == bookmark.id) {
                    val updated = m.copy(payloadJson = nextPayload)
                    refreshed = updated
                    updated
                } else {
                    m
                }
            }
            if (refreshed != null) cur.copy(pendingMutations = nextList) else cur
        }
        return refreshed
    }

    /**
     * Ensures an edited bookmark propagates to Desktop both when still pending offline
     * (in-place payload refresh preserving mutation ID & FIFO order) and when already synced
     * (re-enqueuing an idempotent `add_voice_bookmark` with the same `client_bookmark_id`).
     */
    fun upsertVoiceBookmarkMutation(bookmark: memoweave.capture.VoiceBookmark): QueuedKbMutation =
        refreshPendingVoiceBookmarkMutation(bookmark) ?: enqueueVoiceBookmark(bookmark)

    fun removeMutation(mutationId: String) = updateState { cur ->
        if (retryCounts.remove(mutationId) != null) persistRetryCountsLocked()
        cur.copy(pendingMutations = cur.pendingMutations.filterNot { it.id == mutationId })
    }

    /**
     * Atomically reconciles a completed `MobileKbMutateAck`:
     * - When `ackOk == false`: retains retryable/transient errors in `pendingMutations` up to
     *   [maxRetries] attempts instead of dropping offline edits; drops non-retryable validation
     *   errors (or exhausted retries) and records a user-facing error notice.
     * - When `ackOk == true`: removes the completed queued mutation, rewrites any `tempId -> createdItemId`
     *   references in remaining `pendingMutations` (both `localItemId` and ID fields in `payloadJson`)
     *   so offline Create -> Edit/Toggle/Archive/Delete chains succeed cleanly, and reconciles
     *   optimistic temp items before merging `snapshot` with zero duplicates (`GTFUNC-R17-05`).
     */
    fun reconcileMutationAck(
        mutationId: String?,
        ackOk: Boolean,
        createdItemId: String? = null,
        snapshot: MobileKbSnapshotData? = null,
        asOfIso: String? = Instant.now().toString(),
        errorSummary: String? = null,
        maxRetries: Int = DEFAULT_MAX_MUTATION_RETRIES,
        onProfileChanged: (String?, String) -> Unit = { _, _ -> },
    ) {
        var profileSwitch: Pair<String?, String>? = null
        updateState { cur ->
            val completed = mutationId?.let { id -> cur.pendingMutations.firstOrNull { it.id == id } }
            if (!ackOk && completed != null) {
                val retryable = isRetryableKbMutationError(errorSummary)
                val boundedMax = maxRetries.coerceAtLeast(1)
                if (retryable) {
                    val attempts = (retryCounts[completed.id] ?: 0) + 1
                    if (attempts < boundedMax) {
                        retryCounts[completed.id] = attempts
                        persistRetryCountsLocked()
                        return@updateState if (snapshot != null) {
                            val (merged, switchPair) = mergeServerSnapshot(cur, snapshot, asOfIso)
                            profileSwitch = switchPair
                            merged
                        } else {
                            cur
                        }
                    }
                    retryCounts.remove(completed.id)
                    persistRetryCountsLocked()
                    mutableLastMutationError.value = errorSummary?.takeIf { it.isNotBlank() }
                        ?: "离线修改多次同步未成功，请检查电脑端状态后重试"
                } else {
                    if (retryCounts.remove(completed.id) != null) persistRetryCountsLocked()
                    mutableLastMutationError.value = errorSummary?.takeIf { it.isNotBlank() }
                        ?: "部分离线修改校验未通过，未应用到电脑"
                }
            } else if (ackOk) {
                if (mutationId != null && retryCounts.remove(mutationId) != null) {
                    persistRetryCountsLocked()
                }
                mutableLastMutationError.value = null
            }

            val remainingPendingBase = if (mutationId != null) {
                cur.pendingMutations.filterNot { it.id == mutationId }
            } else {
                cur.pendingMutations
            }
            val tempId = completed?.localItemId
            val remainingPending = if (ackOk && tempId != null && !createdItemId.isNullOrBlank() && tempId != createdItemId) {
                remainingPendingBase.map { pending ->
                    val nextLocalId = if (pending.localItemId == tempId) createdItemId else pending.localItemId
                    val nextPayload = rewriteTempIdInPayloadJson(pending.payloadJson, tempId, createdItemId)
                    if (nextLocalId != pending.localItemId || nextPayload != pending.payloadJson) {
                        pending.copy(localItemId = nextLocalId, payloadJson = nextPayload)
                    } else {
                        pending
                    }
                }
            } else {
                remainingPendingBase
            }
            val cleanedCur = if (completed != null && tempId != null) {
                when (completed.op) {
                    "create_node" -> {
                        val nextNodes = if (snapshot != null || !ackOk) {
                            cur.nodes.filterNot { it.id == tempId }
                        } else if (!createdItemId.isNullOrBlank()) {
                            cur.nodes.map { if (it.id == tempId) it.copy(id = createdItemId) else it }
                        } else {
                            cur.nodes
                        }
                        cur.copy(nodes = nextNodes, pendingMutations = remainingPending)
                    }
                    "create_timeline_entry" -> {
                        val nextEntries = if (snapshot != null || !ackOk) {
                            cur.timelineEntries.filterNot { it.id == tempId }
                        } else if (!createdItemId.isNullOrBlank()) {
                            cur.timelineEntries.map { if (it.id == tempId) it.copy(id = createdItemId) else it }
                        } else {
                            cur.timelineEntries
                        }
                        cur.copy(timelineEntries = nextEntries, pendingMutations = remainingPending)
                    }
                    else -> cur.copy(pendingMutations = remainingPending)
                }
            } else {
                cur.copy(pendingMutations = remainingPending)
            }
            if (snapshot != null) {
                val (merged, switchPair) = mergeServerSnapshot(cleanedCur, snapshot, asOfIso)
                profileSwitch = switchPair
                merged
            } else {
                cleanedCur
            }
        }
        profileSwitch?.let { (oldId, newId) -> onProfileChanged(oldId, newId) }
    }

    fun deltaSyncHintForScope(scopeKey: String): Pair<String?, Long?> {
        val st = mutableState.value
        val base = st.serverBaseline ?: return null to null
        val etag = st.serverBaselineEtag ?: return null to null
        if (st.serverBaselineScopeKey != scopeKey) return null to null
        if (computeCanonicalKbSnapshotEtag(base) != etag) return null to null
        return etag to st.serverBaselineCursor
    }

    fun applyServerDelta(
        delta: MobileKbDeltaSnapshotWire,
        scopeKey: String,
        asOfIso: String? = Instant.now().toString(),
        onProfileChanged: (String?, String) -> Unit = { _, _ -> },
    ): KbDeltaApplyOutcome {
        var outcome = KbDeltaApplyOutcome.ETAG_MISMATCH
        var profileSwitch: Pair<String?, String>? = null
        updateState { cur ->
            when (delta.mode) {
                KB_DELTA_MODE_NOT_MODIFIED -> {
                    val base = cur.serverBaseline
                    val baseEtag = cur.serverBaselineEtag
                    if (
                        base == null ||
                        baseEtag == null ||
                        base.profile_id != delta.profile_id ||
                        baseEtag != delta.etag ||
                        computeCanonicalKbSnapshotEtag(base) != delta.etag
                    ) {
                        outcome = KbDeltaApplyOutcome.ETAG_MISMATCH
                        return@updateState cur
                    }
                    outcome = KbDeltaApplyOutcome.APPLIED_NOT_MODIFIED
                    cur.copy(
                        asOfIso = asOfIso,
                        serverBaselineCursor = maxOf(cur.serverBaselineCursor, delta.cursor),
                        serverBaselineScopeKey = scopeKey,
                    )
                }
                KB_DELTA_MODE_FULL -> {
                    val full = MobileKbSnapshotData(
                        active_dates = delta.active_dates,
                        archived_count = delta.archived_count,
                        duplicate_suggestions_count = delta.duplicate_suggestions_count,
                        edges = delta.upserted_edges,
                        nodes = delta.upserted_nodes,
                        profile_id = delta.profile_id,
                        timeline_entries = delta.upserted_timeline,
                    )
                    if (computeCanonicalKbSnapshotEtag(full) != delta.etag) {
                        outcome = KbDeltaApplyOutcome.ETAG_MISMATCH
                        return@updateState cur
                    }
                    val (merged, switchPair) = mergeServerSnapshot(
                        cur = cur,
                        snapshot = full,
                        asOfIso = asOfIso,
                        scopeKey = scopeKey,
                        etagOverride = delta.etag,
                        cursorOverride = delta.cursor,
                    )
                    profileSwitch = switchPair
                    outcome = KbDeltaApplyOutcome.APPLIED_FULL
                    merged
                }
                KB_DELTA_MODE_DELTA -> {
                    val base = cur.serverBaseline
                    val expectedBase = delta.base_etag
                    if (
                        base == null ||
                        expectedBase == null ||
                        base.profile_id != delta.profile_id ||
                        computeCanonicalKbSnapshotEtag(base) != expectedBase
                    ) {
                        outcome = KbDeltaApplyOutcome.ETAG_MISMATCH
                        return@updateState cur
                    }
                    val removedNodeSet = delta.removed_node_ids.toHashSet()
                    val nodeMap = LinkedHashMap<String, MobileKbNode>()
                    for (n in base.nodes) {
                        if (n.id !in removedNodeSet) nodeMap[n.id] = n
                    }
                    for (n in delta.upserted_nodes) {
                        nodeMap[n.id] = n
                    }

                    val removedEdgeSet = delta.removed_edge_ids.toHashSet()
                    val edgeMap = LinkedHashMap<String, MobileKbEdge>()
                    for (e in base.edges) {
                        if (e.id !in removedEdgeSet) edgeMap[e.id] = e
                    }
                    for (e in delta.upserted_edges) {
                        edgeMap[e.id] = e
                    }

                    val removedTlSet = delta.removed_timeline_ids.toHashSet()
                    val tlMap = LinkedHashMap<String, MobileTimelineItem>()
                    for (t in base.timeline_entries) {
                        if (t.id !in removedTlSet) tlMap[t.id] = t
                    }
                    for (t in delta.upserted_timeline) {
                        tlMap[t.id] = t
                    }

                    val reconstructed = MobileKbSnapshotData(
                        active_dates = delta.active_dates,
                        archived_count = delta.archived_count,
                        duplicate_suggestions_count = delta.duplicate_suggestions_count,
                        edges = edgeMap.values.toList(),
                        nodes = nodeMap.values.toList(),
                        profile_id = delta.profile_id,
                        timeline_entries = tlMap.values.toList(),
                    )
                    if (computeCanonicalKbSnapshotEtag(reconstructed) != delta.etag) {
                        outcome = KbDeltaApplyOutcome.ETAG_MISMATCH
                        return@updateState cur
                    }
                    val (merged, switchPair) = mergeServerSnapshot(
                        cur = cur,
                        snapshot = reconstructed,
                        asOfIso = asOfIso,
                        scopeKey = scopeKey,
                        etagOverride = delta.etag,
                        cursorOverride = delta.cursor,
                    )
                    profileSwitch = switchPair
                    outcome = KbDeltaApplyOutcome.APPLIED_DELTA
                    merged
                }
                else -> {
                    outcome = KbDeltaApplyOutcome.ETAG_MISMATCH
                    cur
                }
            }
        }
        profileSwitch?.let { (oldId, newId) -> onProfileChanged(oldId, newId) }
        return outcome
    }

    fun applyServerSnapshot(
        snapshot: MobileKbSnapshotData,
        asOfIso: String? = Instant.now().toString(),
        scopeKey: String? = null,
        onProfileChanged: (String?, String) -> Unit = { _, _ -> },
    ) {
        var profileSwitch: Pair<String?, String>? = null
        updateState { cur ->
            val (merged, switchPair) = mergeServerSnapshot(cur, snapshot, asOfIso, scopeKey = scopeKey)
            profileSwitch = switchPair
            merged
        }
        profileSwitch?.let { (oldId, newId) -> onProfileChanged(oldId, newId) }
    }

    private fun mergeServerSnapshot(
        cur: MobileKbState,
        snapshot: MobileKbSnapshotData,
        asOfIso: String?,
        scopeKey: String? = null,
        etagOverride: String? = null,
        cursorOverride: Long? = null,
    ): Pair<MobileKbState, Pair<String?, String>?> {
        val oldId = cur.profileId
        val changed = oldId != null && oldId != snapshot.profile_id
        val profileSwitch = if (changed) oldId to snapshot.profile_id else null
        val keepPending = if (changed) emptyList() else cur.pendingMutations
        val pendingCreateTimelineIds = keepPending
            .filter { it.op == "create_timeline_entry" }
            .mapNotNull { it.localItemId }
            .toSet()
        val pendingCreateNodeIds = keepPending
            .filter { it.op == "create_node" }
            .mapNotNull { it.localItemId }
            .toSet()
        val serverNodeSignatures = snapshot.nodes
            .map { "${it.kind.lowercase()}::${it.label.trim().lowercase()}" }
            .toSet()
        val serverTimelineSignatures = snapshot.timeline_entries
            .map { "${it.occurred_date}::${it.entry_type.lowercase()}::${it.title.trim().lowercase()}" }
            .toSet()
        val localOnlyTimeline = if (changed) {
            emptyList()
        } else {
            cur.timelineEntries.filter {
                it.id in pendingCreateTimelineIds &&
                    "${it.occurred_date}::${it.entry_type.lowercase()}::${it.title.trim().lowercase()}" !in serverTimelineSignatures
            }
        }
        val localOnlyNodes = if (changed) {
            emptyList()
        } else {
            cur.nodes.filter {
                it.id in pendingCreateNodeIds &&
                    "${it.kind.lowercase()}::${it.label.trim().lowercase()}" !in serverNodeSignatures
            }
        }

        // Start from server snapshot + optimistic local creates, then deterministically replay
        // all remaining pending offline edits (update/toggle/archive/delete) in FIFO order so
        // concurrent server refreshes never silently clobber unsynced mobile edits.
        var mergedTimeline = (localOnlyTimeline + snapshot.timeline_entries).distinctBy { it.id }
        var mergedNodes = (localOnlyNodes + snapshot.nodes).distinctBy { it.id }
        var mergedEdges = snapshot.edges

        for (mut in keepPending) {
            when (mut.op) {
                "update_timeline_entry" -> {
                    val p = runCatching { json.decodeFromString<UpdateTimelinePayload>(mut.payloadJson) }.getOrNull() ?: continue
                    mergedTimeline = mergedTimeline.map { entry ->
                        if (entry.id != p.entry_id) entry
                        else entry.copy(
                            title = p.title ?: entry.title,
                            body = p.body ?: entry.body,
                            entry_type = p.entry_type ?: entry.entry_type,
                            occurred_date = p.occurred_date ?: entry.occurred_date,
                            occurred_time = p.occurred_time ?: entry.occurred_time,
                            tags = p.tags ?: entry.tags,
                            todo_status = if (p.entry_type != null && p.entry_type != "todo") null else (p.todo_status ?: entry.todo_status),
                        )
                    }
                }
                "toggle_todo" -> {
                    val p = runCatching { json.decodeFromString<ToggleTodoPayload>(mut.payloadJson) }.getOrNull() ?: continue
                    mergedTimeline = mergedTimeline.map { entry ->
                        if (entry.id == p.entry_id) entry.copy(todo_status = p.todo_status) else entry
                    }
                }
                "delete_timeline_entry" -> {
                    val p = runCatching { json.decodeFromString<DeleteTimelinePayload>(mut.payloadJson) }.getOrNull() ?: continue
                    mergedTimeline = mergedTimeline.filterNot { it.id == p.entry_id }
                }
                "update_node" -> {
                    val p = runCatching { json.decodeFromString<UpdateNodePayload>(mut.payloadJson) }.getOrNull() ?: continue
                    mergedNodes = mergedNodes.map { node ->
                        if (node.id != p.node_id) node
                        else node.copy(
                            kind = p.kind ?: node.kind,
                            label = p.title ?: node.label,
                            summary = p.summary ?: node.summary,
                            tags = p.tags ?: node.tags,
                            aliases = p.aliases ?: node.aliases,
                            role = p.role ?: node.role,
                        )
                    }
                }
                "delete_node" -> {
                    val p = runCatching { json.decodeFromString<DeleteNodePayload>(mut.payloadJson) }.getOrNull() ?: continue
                    mergedNodes = mergedNodes.filterNot { it.id == p.node_id }
                    mergedEdges = mergedEdges.filterNot { it.from == p.node_id || it.to == p.node_id }
                }
                "archive_items", "unarchive_items" -> {
                    val archived = mut.op == "archive_items"
                    val p = runCatching { json.decodeFromString<ArchiveItemsPayload>(mut.payloadJson) }.getOrNull() ?: continue
                    val nodeIds = p.targets.filter { it.target_kind == "node" }.map { it.target_id }.toSet()
                    val tlIds = p.targets.filter { it.target_kind == "timeline" }.map { it.target_id }.toSet()
                    if (nodeIds.isNotEmpty()) {
                        mergedNodes = mergedNodes.map { if (it.id in nodeIds) it.copy(archived = archived) else it }
                    }
                    if (tlIds.isNotEmpty()) {
                        mergedTimeline = mergedTimeline.map { if (it.id in tlIds) it.copy(archived = archived) else it }
                    }
                }
            }
        }

        val mergedDates = (snapshot.active_dates + mergedTimeline.filterNot { it.archived }.map { it.occurred_date })
            .filter { it.isNotBlank() }
            .distinct()
            .sortedDescending()
        val effectiveArchivedCount = if (keepPending.any { it.op in setOf("archive_items", "unarchive_items", "delete_node", "delete_timeline_entry") }) {
            mergedNodes.count { it.archived }.toLong() + mergedTimeline.count { it.archived }.toLong()
        } else {
            snapshot.archived_count
        }
        val computedEtag = etagOverride ?: computeCanonicalKbSnapshotEtag(snapshot)
        val hasExactScope = scopeKey != null
        val nextCursor = cursorOverride ?: if (changed || !hasExactScope) 0L else cur.serverBaselineCursor
        val next = cur.copy(
            profileId = snapshot.profile_id,
            asOfIso = asOfIso,
            activeDates = mergedDates,
            nodes = mergedNodes,
            edges = mergedEdges,
            timelineEntries = mergedTimeline,
            archivedCount = effectiveArchivedCount,
            duplicateSuggestionsCount = snapshot.duplicate_suggestions_count,
            pendingMutations = keepPending,
            serverBaseline = if (hasExactScope) snapshot else null,
            serverBaselineEtag = if (hasExactScope) computedEtag else null,
            serverBaselineCursor = nextCursor,
            serverBaselineScopeKey = scopeKey,
        )
        return next to profileSwitch
    }

    /**
     * Strict offline smart-archive evaluator: suggests ONLY completed todos, prior-year entries,
     * or nodes explicitly titled/tagged as completed/historical — never active current-year notes!
     */
    fun suggestLocalSmartArchive(currentYear: Int = LocalDate.now().year): List<SmartArchiveCandidate> {
        val st = mutableState.value
        val strictNodeTags = setOf("已结项", "旧版", "已下线", "历史归档", "结项报告")
        val strictTitleMarkers = listOf("已结项", "结项报告", "旧版", "已下线")
        val out = mutableListOf<SmartArchiveCandidate>()

        for (node in st.nodes) {
            if (node.archived) continue
            val priorYear = (2020 until currentYear).firstOrNull { y -> node.label.contains(y.toString()) }
            val explicitClosed = strictTitleMarkers.any { node.label.contains(it) } ||
                node.tags.any { it.trim() in strictNodeTags }
            if (priorYear != null) {
                out += SmartArchiveCandidate(
                    id = node.id,
                    kind = "node",
                    title = node.label,
                    reason = "标注为 ${priorYear} 年历史项目/知识，建议归档收纳",
                    bucket = "${priorYear} 历史项目",
                )
            } else if (explicitClosed) {
                out += SmartArchiveCandidate(
                    id = node.id,
                    kind = "node",
                    title = node.label,
                    reason = "标题或标签明确标注已结项/旧版，建议归档收纳",
                    bucket = "已结项项目",
                )
            }
        }

        for (entry in st.timelineEntries) {
            if (entry.archived) continue
            val isDoneTodo = entry.entry_type == "todo" &&
                (entry.todo_status == "done" || entry.todo_status == "completed")
            val entryYear = runCatching { LocalDate.parse(entry.occurred_date).year }.getOrNull()
            if (isDoneTodo) {
                out += SmartArchiveCandidate(
                    id = entry.id,
                    kind = "timeline",
                    title = entry.title,
                    reason = "该待办已标记完成，建议归档收纳以保持活跃清单清爽",
                    bucket = "已完成待办",
                    occurredDate = entry.occurred_date,
                )
            } else if (entryYear != null && entryYear in 2000 until currentYear) {
                out += SmartArchiveCandidate(
                    id = entry.id,
                    kind = "timeline",
                    title = entry.title,
                    reason = "发生于历史年度（${entryYear} 年），建议归档收纳",
                    bucket = "${entryYear} 历史记录",
                    occurredDate = entry.occurred_date,
                )
            }
        }
        return out
    }

    fun observeProfileId(newProfileId: String, onProfileChanged: (String?, String) -> Unit = { _, _ -> }): Boolean {
        var changed = false
        var oldId: String? = null
        updateState { cur ->
            oldId = cur.profileId
            if (cur.profileId != null && cur.profileId != newProfileId) {
                changed = true
                MobileKbState(profileId = newProfileId)
            } else if (cur.profileId == null) {
                cur.copy(profileId = newProfileId)
            } else {
                cur
            }
        }
        if (changed) onProfileChanged(oldId, newProfileId)
        return changed
    }

    /**
     * Clears cached remote Desktop snapshots (`nodes`, `edges`, remote timeline entries, `asOfIso`)
     * when pairing, re-pairing, or switching Desktop profiles, while strictly preserving all
     * unsynced `pendingMutations` and their optimistic local items (`local-node:*`, pending
     * timeline notes/todos, pending voice bookmarks) so offline user work is never lost.
     */
    fun resetForDesktopProfile(profileId: String?) = updateState { cur ->
        if (profileId != null && cur.profileId == profileId) {
            return@updateState cur
        }
        val pendingCreateTimelineIds = cur.pendingMutations
            .filter { it.op == "create_timeline_entry" }
            .mapNotNull { it.localItemId }
            .toSet()
        val pendingCreateNodeIds = cur.pendingMutations
            .filter { it.op == "create_node" }
            .mapNotNull { it.localItemId }
            .toSet()
        val preservedNodes = cur.nodes.filter {
            it.id.startsWith("local-node:") || it.id in pendingCreateNodeIds
        }
        val preservedTimeline = cur.timelineEntries.filter {
            it.id in pendingCreateTimelineIds
        }
        val preservedDates = preservedTimeline
            .map { it.occurred_date }
            .filter { it.isNotBlank() }
            .distinct()
            .sortedDescending()
        val preservedArchivedCount = preservedNodes.count { it.archived }.toLong() +
            preservedTimeline.count { it.archived }.toLong()
        MobileKbState(
            profileId = profileId,
            asOfIso = null,
            activeDates = preservedDates,
            nodes = preservedNodes,
            edges = emptyList(),
            timelineEntries = preservedTimeline,
            archivedCount = preservedArchivedCount,
            duplicateSuggestionsCount = 0L,
            pendingMutations = cur.pendingMutations,
        )
    }

    fun clearAll() = updateState {
        if (retryCounts.isNotEmpty()) {
            retryCounts.clear()
            persistRetryCountsLocked()
        }
        mutableLastMutationError.value = null
        MobileKbState()
    }

    fun activeLocalDates(): Set<LocalDate> {
        val st = mutableState.value
        val all = st.activeDates + st.timelineEntries.filterNot { it.archived }.map { it.occurred_date }
        return all.mapNotNull { runCatching { LocalDate.parse(it) }.getOrNull() }.toSet()
    }

    private fun updateState(transform: (MobileKbState) -> MobileKbState) = synchronized(lock) {
        val next = transform(mutableState.value)
        mutableState.value = next
        persistAtomic(next)
    }

    private fun loadOrInit(): MobileKbState {
        if (stateFile.exists()) {
            val loaded = runCatching {
                json.decodeFromString<MobileKbState>(stateFile.readText(Charsets.UTF_8))
            }.getOrNull()
            if (loaded != null) return loaded
        }
        return MobileKbState()
    }

    private fun loadRetryCounts(): MutableMap<String, Int> {
        if (!retryFile.exists()) return linkedMapOf()
        val parsed = runCatching {
            json.decodeFromString<Map<String, Int>>(retryFile.readText(Charsets.UTF_8))
        }.getOrNull() ?: return linkedMapOf()
        return linkedMapOf<String, Int>().apply { putAll(parsed) }
    }

    private fun persistRetryCountsLocked() {
        runCatching {
            if (retryCounts.isEmpty()) {
                if (retryFile.exists()) retryFile.delete()
                return
            }
            retryFile.parentFile?.mkdirs()
            val tmp = File(retryFile.parentFile, "${retryFile.name}.tmp")
            tmp.writeText(json.encodeToString(retryCounts.toMap()), Charsets.UTF_8)
            if (!tmp.renameTo(retryFile)) {
                retryFile.writeText(json.encodeToString(retryCounts.toMap()), Charsets.UTF_8)
                tmp.delete()
            }
        }
    }

    private fun persistAtomic(state: MobileKbState) {
        runCatching {
            stateFile.parentFile?.mkdirs()
            val tmp = File(stateFile.parentFile, "${stateFile.name}.tmp")
            tmp.writeText(json.encodeToString(state), Charsets.UTF_8)
            if (!tmp.renameTo(stateFile)) {
                stateFile.writeText(json.encodeToString(state), Charsets.UTF_8)
                tmp.delete()
            }
        }
    }

    companion object {
        const val DEFAULT_MAX_MUTATION_RETRIES = 5
    }
}

object MobileKbRepository {
    private val lock = Any()

    @Volatile
    private var instance: FileMobileKbStore? = null

    fun get(context: Context): FileMobileKbStore = instance ?: synchronized(lock) {
        instance ?: FileMobileKbStore(
            File(context.applicationContext.noBackupFilesDir, "mobile-kb-store.json"),
        ).also { instance = it }
    }
}
