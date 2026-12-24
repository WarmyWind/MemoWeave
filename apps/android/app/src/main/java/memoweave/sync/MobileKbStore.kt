package memoweave.sync

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileKbSnapshotData
import memoweave.syncwire.MobileTimelineItem
import java.io.File
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.format.DateTimeFormatter
import java.util.UUID

class FileMobileKbStore(private val stateFile: File) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val lock = Any()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state = mutableState.asStateFlow()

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

    /**
     * Enqueues a persistent offline `add_voice_bookmark` KB mutation using the exact Desktop
     * wire contract (`client_bookmark_id`, `created_at_ms`, `offset_ms`, `recording_started_ms`,
     * `category`, `label`, `note`).
     */
    fun enqueueVoiceBookmark(bookmark: memoweave.capture.VoiceBookmark): QueuedKbMutation {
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
        val mutation = QueuedKbMutation(
            id = UUID.randomUUID().toString(),
            op = "add_voice_bookmark",
            payloadJson = MobileKbPayloadJson.addVoiceBookmark(payload),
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

    fun removeMutation(mutationId: String) = updateState { cur ->
        cur.copy(pendingMutations = cur.pendingMutations.filterNot { it.id == mutationId })
    }

    /**
     * Atomically reconciles a completed `MobileKbMutateAck`: removes the completed queued mutation
     * and its optimistic temp item (`local-node:...` or optimistic timeline entry) BEFORE merging
     * `snapshot`, guaranteeing zero duplicate cards immediately after creation (`GTFUNC-R17-05`).
     */
    fun reconcileMutationAck(
        mutationId: String?,
        ackOk: Boolean,
        createdItemId: String? = null,
        snapshot: MobileKbSnapshotData? = null,
        asOfIso: String? = Instant.now().toString(),
        onProfileChanged: (String?, String) -> Unit = { _, _ -> },
    ) {
        var profileSwitch: Pair<String?, String>? = null
        updateState { cur ->
            val completed = mutationId?.let { id -> cur.pendingMutations.firstOrNull { it.id == id } }
            val remainingPending = if (mutationId != null) {
                cur.pendingMutations.filterNot { it.id == mutationId }
            } else {
                cur.pendingMutations
            }
            val tempId = completed?.localItemId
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

    fun applyServerSnapshot(
        snapshot: MobileKbSnapshotData,
        asOfIso: String? = Instant.now().toString(),
        onProfileChanged: (String?, String) -> Unit = { _, _ -> },
    ) {
        var profileSwitch: Pair<String?, String>? = null
        updateState { cur ->
            val (merged, switchPair) = mergeServerSnapshot(cur, snapshot, asOfIso)
            profileSwitch = switchPair
            merged
        }
        profileSwitch?.let { (oldId, newId) -> onProfileChanged(oldId, newId) }
    }

    private fun mergeServerSnapshot(
        cur: MobileKbState,
        snapshot: MobileKbSnapshotData,
        asOfIso: String?,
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
        val mergedTimeline = (localOnlyTimeline + snapshot.timeline_entries).distinctBy { it.id }
        val mergedNodes = (localOnlyNodes + snapshot.nodes).distinctBy { it.id }
        val mergedDates = (snapshot.active_dates + localOnlyTimeline.map { it.occurred_date }).distinct().sortedDescending()
        val next = cur.copy(
            profileId = snapshot.profile_id,
            asOfIso = asOfIso,
            activeDates = mergedDates,
            nodes = mergedNodes,
            edges = snapshot.edges,
            timelineEntries = mergedTimeline,
            archivedCount = snapshot.archived_count,
            duplicateSuggestionsCount = snapshot.duplicate_suggestions_count,
            pendingMutations = keepPending,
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

    fun clearAll() = updateState { MobileKbState() }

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
