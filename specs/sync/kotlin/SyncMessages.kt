// Generated from actual Rust SYN schema; do not edit.
@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
package memoweave.syncwire
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerialName
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.json.*
import memoweave.contracts.*

@Serializable
data class AudioLayout(
    val core_end: Long,
    val core_start: Long,
    val input_end: Long,
    val input_start: Long,
    val quality: AudioQuality,
    val sample_rate: Long
)

@Serializable
enum class AudioQuality {
    @SerialName("normal") NORMAL,
    @SerialName("too_short") TOO_SHORT,
    @SerialName("source_unavailable") SOURCE_UNAVAILABLE
}

@Serializable
data class ChunkDigest(
    val bytes: Long,
    val index: Long,
    val sha256: String
)

@Serializable
data class ControlVersion(
    val epochs: Epochs,
    val version: Long
)

@Serializable
enum class DesiredState {
    @SerialName("active") ACTIVE,
    @SerialName("paused") PAUSED,
    @SerialName("stopped") STOPPED
}

@Serializable
data class DeviceIdentity(
    val certificate_sha256: String,
    val device_id: DeviceId,
    val role: DeviceRole
)

@Serializable
data class DevicePurge(
    val operation_id: RunId,
    val scope: PurgeScope,
    val sources: List<SourceRef>
)

@Serializable
enum class DeviceRole {
    @SerialName("primary") PRIMARY,
    @SerialName("phone") PHONE
}

typealias EntityId = String

@Serializable
data class MobileChatSessionSummary(
    val backend: String,
    val id: String,
    val preview: String? = null,
    val title: String,
    val turn_count: Long,
    val updated_at_ms: Long
)

@Serializable
data class MobileDraftItem(
    val id: String,
    val reference_date: String? = null,
    val text: String,
    val updated_at: String
)

@Serializable
data class MobileKbEdge(
    val count: Long,
    val from: String,
    val id: String,
    val relation: String,
    val relation_label: String,
    val status: String,
    val to: String
)

@Serializable
data class MobileKbNode(
    val aliases: List<String>,
    val archived: Boolean,
    val id: String,
    val kind: String,
    val label: String,
    val project_id: String? = null,
    val relation_count: Long,
    val role: String? = null,
    val summary: String,
    val tags: List<String>,
    val verified: Boolean
)

@Serializable
data class MobileKbSnapshotData(
    val active_dates: List<String>,
    val archived_count: Long,
    val duplicate_suggestions_count: Long,
    val edges: List<MobileKbEdge>,
    val nodes: List<MobileKbNode>,
    val profile_id: String,
    val timeline_entries: List<MobileTimelineItem>
)

@Serializable
data class MobileTaskItem(
    val due_display: String? = null,
    val id: String,
    val is_candidate: Boolean? = null,
    val state: String,
    val title: String
)

@Serializable
data class MobileTimelineItem(
    val archived: Boolean,
    val body: String,
    val entry_type: String,
    val id: String,
    val occurred_date: String,
    val occurred_time: String,
    val project_label: String? = null,
    val source_type: String,
    val tags: List<String>,
    val title: String,
    val todo_status: String? = null
)

@Serializable
enum class ObservedState {
    @SerialName("active") ACTIVE,
    @SerialName("paused") PAUSED,
    @SerialName("stopped") STOPPED,
    @SerialName("unavailable") UNAVAILABLE,
    @SerialName("unknown") UNKNOWN
}

@Serializable
enum class PhoneEventStage {
    @SerialName("mentioned") MENTIONED,
    @SerialName("assigned") ASSIGNED,
    @SerialName("planned") PLANNED,
    @SerialName("viewed") VIEWED,
    @SerialName("editing") EDITING,
    @SerialName("contents_changed") CONTENTS_CHANGED,
    @SerialName("artifact_available") ARTIFACT_AVAILABLE,
    @SerialName("draft_created") DRAFT_CREATED,
    @SerialName("saved_copy") SAVED_COPY,
    @SerialName("submission_attempted") SUBMISSION_ATTEMPTED,
    @SerialName("submission_failed") SUBMISSION_FAILED,
    @SerialName("delivered") DELIVERED,
    @SerialName("accepted") ACCEPTED,
    @SerialName("unknown_result") UNKNOWN_RESULT,
    @SerialName("cancelled") CANCELLED,
    @SerialName("import_started") IMPORT_STARTED,
    @SerialName("import_receipt_recovered") IMPORT_RECEIPT_RECOVERED
}

@Serializable
enum class PhoneTaskState {
    @SerialName("awaiting_clarification") AWAITING_CLARIFICATION,
    @SerialName("pending") PENDING,
    @SerialName("in_progress") IN_PROGRESS,
    @SerialName("waiting_others") WAITING_OTHERS,
    @SerialName("blocked") BLOCKED,
    @SerialName("awaiting_acceptance") AWAITING_ACCEPTANCE,
    @SerialName("completed") COMPLETED,
    @SerialName("cancelled") CANCELLED
}

@Serializable
data class PhoneTaskView(
    val revision: RevisionRef,
    val sources: List<SourceRef>,
    val state: PhoneTaskState,
    val title: String
)

@Serializable
data class PhoneTimelineEvent(
    val id: EntityId,
    val occurred: OccurrenceTime,
    val stage: PhoneEventStage,
    val summary: String? = null
)

@Serializable
enum class PurgeScope {
    @SerialName("binary_only") BINARY_ONLY,
    @SerialName("all_artifacts") ALL_ARTIFACTS
}

@Serializable
sealed class ReceiptKind {
    @SerialName("saved_on_phone")
    @Serializable
    data object SavedOnPhone : ReceiptKind()
    @SerialName("stored_on_primary")
    @Serializable
    data class StoredOnPrimary(
        val storage_receipt: RunId
    ) : ReceiptKind()
    @SerialName("processed_at_memory_seq")
    @Serializable
    data class ProcessedAtMemorySeq(
        val memory_seq: Long,
    val storage_receipt: RunId
    ) : ReceiptKind()
}

typealias RevisionId = String

@Serializable
data class RevisionRef(
    val entity_id: EntityId,
    val number: Long,
    val revision_id: RevisionId
)

typealias RunId = String

@Serializable
data class SourceControl(
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val active_until: TimeMark? = null,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val desired: DesiredState,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val source_id: String
)

@Serializable
data class SourceManifest(
    val audio_layout: AudioLayout? = null,
    val chunks: List<ChunkDigest>,
    val content_sha256: String,
    val control: ControlVersion,
    val kind: SourceKind,
    val mime_type: String,
    val source: SourceRef,
    val time: TemporalContext,
    val total_bytes: Long,
    val use_scope: UseScope
)

@Serializable
data class SourceReceipt(
    val manifest_sha256: String,
    val receipt: ReceiptKind,
    val source: SourceRef
)

@Serializable
data class StopPosition(
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val last_source: SourceRef? = null,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val observed: ObservedState,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val source_id: String,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val stopped_at: MonotonicStamp? = null
)

@Serializable
sealed class SyncBody {
    @SerialName("hello")
    @Serializable
    data class Hello(
        val boot_id: BootId,
    val control: ControlVersion,
    val identity: DeviceIdentity
    ) : SyncBody()
    @SerialName("control_snapshot")
    @Serializable
    data class ControlSnapshot(
        val control: ControlVersion,
    val purges: List<DevicePurge>,
    val sources: List<SourceControl>
    ) : SyncBody()
    @SerialName("control_applied")
    @Serializable
    data class ControlApplied(
        val boot_id: BootId,
    val control: ControlVersion,
    val positions: List<StopPosition>,
    val purge_receipts: List<RunId>
    ) : SyncBody()
    @SerialName("manifest")
    @Serializable
    data class Manifest(
        val known_storage_receipt: RunId? = null,
    val manifest: SourceManifest
    ) : SyncBody()
    @SerialName("missing_chunks")
    @Serializable
    data class MissingChunks(
        val indices: List<Long>,
    val manifest_sha256: String,
    val source: SourceRef
    ) : SyncBody()
    @SerialName("chunk")
    @Serializable
    data class Chunk(
        val bytes: Long,
    val index: Long,
    val manifest_sha256: String,
    val sha256: String,
    val source: SourceRef
    ) : SyncBody()
    @SerialName("receipt")
    @Serializable
    data class Receipt(
        val receipt: SourceReceipt
    ) : SyncBody()
    @SerialName("work_query")
    @Serializable
    data class WorkQuery(
        val request_id: RunId,
    val sources: List<SourceRef>
    ) : SyncBody()
    @SerialName("work_snapshot")
    @Serializable
    data class WorkSnapshot(
        @EncodeDefault(EncodeDefault.Mode.ALWAYS) val as_of: TimeMark,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val control: ControlVersion,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val memory_seq: Long,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val readable_until: TimeMark? = null,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val request_id: RunId,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val tasks: List<PhoneTaskView>,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val truncated: Boolean
    ) : SyncBody()
    @SerialName("timeline_query")
    @Serializable
    data class TimelineQuery(
        val day: TimelineDay,
    val request_id: RunId
    ) : SyncBody()
    @SerialName("timeline_snapshot")
    @Serializable
    data class TimelineSnapshot(
        @EncodeDefault(EncodeDefault.Mode.ALWAYS) val as_of: TimeMark,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val control: ControlVersion,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val day: TimelineDay,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val events: List<PhoneTimelineEvent>,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val memory_seq: Long,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val readable_until: TimeMark? = null,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val request_id: RunId,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS) val truncated: Boolean
    ) : SyncBody()
    @SerialName("clock_probe")
    @Serializable
    data class ClockProbe(
        val probe_id: RunId,
    val sender_boot: BootId,
    val sender_time: TimeMark
    ) : SyncBody()
    @SerialName("clock_reply")
    @Serializable
    data class ClockReply(
        val probe_id: RunId,
    val receiver_boot: BootId,
    val receiver_monotonic: MonotonicStamp? = null,
    val receiver_received: TimeMark,
    val receiver_sent: TimeMark,
    val sender_time: TimeMark
    ) : SyncBody()
    @SerialName("mobile_chat_send")
    @Serializable
    data class MobileChatSend(
        val message: String,
    val reference_date: String? = null,
    val request_id: RunId,
    val session_id: String
    ) : SyncBody()
    @SerialName("mobile_chat_reply")
    @Serializable
    data class MobileChatReply(
        val action_summary: String? = null,
    val provider: String,
    val replied_at: TimeMark,
    val reply: String,
    val request_id: RunId,
    val session_id: String
    ) : SyncBody()
    @SerialName("mobile_draft_sync")
    @Serializable
    data class MobileDraftSync(
        val drafts: List<MobileDraftItem>,
    val request_id: RunId
    ) : SyncBody()
    @SerialName("mobile_draft_sync_ack")
    @Serializable
    data class MobileDraftSyncAck(
        val profile_id: String? = null,
    val recent_sessions: List<MobileChatSessionSummary>,
    val request_id: RunId,
    val synced_at: TimeMark,
    val synced_ids: List<String>
    ) : SyncBody()
    @SerialName("mobile_work_query")
    @Serializable
    data class MobileWorkQuery(
        val request_id: RunId
    ) : SyncBody()
    @SerialName("mobile_work_snapshot")
    @Serializable
    data class MobileWorkSnapshot(
        val as_of: TimeMark,
    val owner_ready: Boolean,
    val request_id: RunId,
    val status_hint: String? = null,
    val tasks: List<MobileTaskItem>
    ) : SyncBody()
    @SerialName("mobile_kb_query")
    @Serializable
    data class MobileKbQuery(
        val archive_mode: String? = null,
    val date: String? = null,
    val month: String? = null,
    val query: String? = null,
    val request_id: RunId
    ) : SyncBody()
    @SerialName("mobile_kb_snapshot")
    @Serializable
    data class MobileKbSnapshot(
        val active_dates: List<String>,
    val archived_count: Long,
    val as_of: TimeMark,
    val duplicate_suggestions_count: Long,
    val edges: List<MobileKbEdge>,
    val nodes: List<MobileKbNode>,
    val profile_id: String,
    val request_id: RunId,
    val timeline_entries: List<MobileTimelineItem>
    ) : SyncBody()
    @SerialName("mobile_kb_mutate")
    @Serializable
    data class MobileKbMutate(
        val op: String,
    val payload_json: String,
    val request_id: RunId
    ) : SyncBody()
    @SerialName("mobile_kb_mutate_ack")
    @Serializable
    data class MobileKbMutateAck(
        val item_id: String? = null,
    val ok: Boolean,
    val request_id: RunId,
    val snapshot: MobileKbSnapshotData? = null,
    val summary: String
    ) : SyncBody()
}

@Serializable
data class TimelineDay(
    val date: String,
    val timezone: String
)

@Serializable
sealed class UseScope {
    @SerialName("long_term")
    @Serializable
    data object LongTerm : UseScope()
    @SerialName("run_only")
    @Serializable
    data class RunOnly(
        val run_id: RunId
    ) : UseScope()
}

@Serializable
data class SyncMessage(
    val body: SyncBody,
    val device_id: DeviceId,
    val message_id: RunId,
    val required_features: List<String>,
    val schema_version: Long,
    val session_id: RunId
)
