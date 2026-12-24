package memoweave.ui.chat

import kotlinx.serialization.Serializable
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@Serializable
enum class ChatItemRole {
    USER,
    ASSISTANT,
    SYSTEM_RECEIPT,
}

@Serializable
enum class ChatSyncState {
    PENDING_SYNC,
    SYNCED_DESKTOP,
    LOCAL_ONLY,
    SENDING,
    VOICE_MEMO,
}

@Serializable
data class MobileChatItem(
    val id: String,
    val role: ChatItemRole,
    val text: String,
    val referenceDate: String? = null,
    val createdAtIso: String,
    val updatedAtIso: String,
    val syncState: ChatSyncState,
    val provider: String? = null,
    val actionSummary: String? = null,
)

@Serializable
data class DesktopSessionCard(
    val id: String,
    val title: String,
    val backend: String,
    val turnCount: Int,
    val updatedAtMs: Long,
    val preview: String? = null,
)

@Serializable
data class MobileChatPersistenceState(
    val sessionId: String,
    val items: List<MobileChatItem> = emptyList(),
    val recentDesktopSessions: List<DesktopSessionCard> = emptyList(),
    val desktopProfileId: String? = null,
    val legacyDraftMigrated: Boolean = false,
)

fun formatClockTime(iso: String, zone: ZoneId = ZoneId.systemDefault()): String =
    runCatching {
        Instant.parse(iso).atZone(zone).format(DateTimeFormatter.ofPattern("HH:mm"))
    }.getOrDefault("")

fun formatMobileTaskStateLabel(state: String, isCandidate: Boolean): String {
    if (isCandidate || state == "candidate") return "待确认"
    return when (state) {
        "awaiting_clarification" -> "待澄清"
        "pending" -> "待处理"
        "in_progress" -> "进行中"
        "waiting_others" -> "等待他人"
        "blocked" -> "受阻"
        "awaiting_acceptance" -> "待验收"
        "completed" -> "已完成"
        "cancelled" -> "已取消"
        else -> state
    }
}
