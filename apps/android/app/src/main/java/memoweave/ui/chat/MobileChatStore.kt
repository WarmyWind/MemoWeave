package memoweave.ui.chat

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.syncwire.MobileChatSessionSummary
import memoweave.syncwire.MobileDraftItem
import java.io.File
import java.time.Instant
import java.util.UUID

interface ComposerDraftBackend {
    fun readComposerDraft(): String
    fun writeComposerDraft(text: String)
}

class FileMobileChatStore(
    private val stateFile: File,
    private val composerBackend: ComposerDraftBackend,
) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val lock = Any()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state = mutableState.asStateFlow()

    private val mutablePendingCount = MutableStateFlow(countPending(mutableState.value.items))
    val pendingCount = mutablePendingCount.asStateFlow()

    private var coldStartDraft: String = composerBackend.readComposerDraft()
    private var coldNoticeConsumed: Boolean = coldStartDraft.isBlank()

    fun loadComposerDraft(): String = synchronized(lock) {
        composerBackend.readComposerDraft()
    }

    fun saveComposerDraft(text: String) = synchronized(lock) {
        composerBackend.writeComposerDraft(text)
    }

    fun consumeColdRestoreNotice(): Boolean = synchronized(lock) {
        if (!coldNoticeConsumed && coldStartDraft.isNotBlank()) {
            coldNoticeConsumed = true
            true
        } else {
            false
        }
    }

    fun sessionId(): String = mutableState.value.sessionId

    fun addItem(item: MobileChatItem) = updateState { current ->
        val nextItems = (current.items + item).takeLast(MAX_ITEMS)
        current.copy(items = nextItems)
    }

    fun updateItem(id: String, transform: (MobileChatItem) -> MobileChatItem) = updateState { current ->
        current.copy(items = current.items.map { if (it.id == id) transform(it) else it })
    }

    fun removeItem(id: String): Pair<Int, MobileChatItem>? {
        var removed: Pair<Int, MobileChatItem>? = null
        updateState { current ->
            val idx = current.items.indexOfFirst { it.id == id }
            if (idx < 0) return@updateState current
            removed = idx to current.items[idx]
            current.copy(items = current.items.filterNot { it.id == id })
        }
        return removed
    }

    fun restoreItem(index: Int, item: MobileChatItem) = updateState { current ->
        if (current.items.any { it.id == item.id }) return@updateState current
        val mutable = current.items.toMutableList()
        val target = index.coerceIn(0, mutable.size)
        mutable.add(target, item)
        current.copy(items = mutable.takeLast(MAX_ITEMS))
    }

    fun pendingDraftItems(): List<MobileDraftItem> = mutableState.value.items
        .filter { it.role == ChatItemRole.USER && (it.syncState == ChatSyncState.PENDING_SYNC || it.syncState == ChatSyncState.VOICE_MEMO) }
        .takeLast(64)
        .map { item ->
            MobileDraftItem(
                id = item.id,
                text = item.text,
                reference_date = item.referenceDate,
                updated_at = item.updatedAtIso,
            )
        }

    fun markDraftsSynced(
        syncedIds: List<String>,
        recentSessions: List<MobileChatSessionSummary>,
        syncedAtIso: String = Instant.now().toString(),
        profileId: String? = null,
    ) = updateState { current ->
        val syncedSet = syncedIds.toSet()
        val updatedItems = current.items.map { item ->
            if (item.id in syncedSet) {
                item.copy(syncState = ChatSyncState.SYNCED_DESKTOP, updatedAtIso = syncedAtIso)
            } else {
                item
            }
        }
        val mappedSessions = recentSessions.take(12).map { s ->
            DesktopSessionCard(
                id = s.id,
                title = s.title,
                backend = s.backend,
                turnCount = s.turn_count.toInt(),
                updatedAtMs = s.updated_at_ms,
                preview = s.preview,
            )
        }
        val profileChanged = profileId != null && current.desktopProfileId != null && current.desktopProfileId != profileId
        val nextItems = if (profileChanged) {
            updatedItems.filter { item ->
                item.role == ChatItemRole.USER && (
                    item.id in syncedSet ||
                        item.syncState == ChatSyncState.PENDING_SYNC ||
                        item.syncState == ChatSyncState.VOICE_MEMO
                    )
            }
        } else {
            updatedItems
        }
        val nextSessions = when {
            profileChanged -> mappedSessions
            profileId != null -> mappedSessions
            mappedSessions.isNotEmpty() -> mappedSessions
            else -> current.recentDesktopSessions
        }
        current.copy(
            sessionId = if (profileChanged) "mobile-${UUID.randomUUID()}" else current.sessionId,
            items = nextItems,
            recentDesktopSessions = nextSessions,
            desktopProfileId = profileId ?: current.desktopProfileId,
        )
    }

    /**
     * Clears the active chat thread and cached Desktop session pills whenever the paired
     * Desktop profile changes or the user completes a fresh QR pairing, while retaining
     * only unsent local drafts so zero messages from a prior profile ever leak across profiles.
     */
    fun clearConversationForProfileSwitch(newProfileId: String? = null) = updateState { current ->
        val keepUnsentDrafts = current.items.filter {
            it.role == ChatItemRole.USER &&
                (it.syncState == ChatSyncState.PENDING_SYNC || it.syncState == ChatSyncState.VOICE_MEMO)
        }
        current.copy(
            sessionId = "mobile-${UUID.randomUUID()}",
            items = keepUnsentDrafts,
            recentDesktopSessions = emptyList(),
            desktopProfileId = newProfileId,
        )
    }

    fun resetForDesktopProfile(newProfileId: String?) {
        val currentProfile = mutableState.value.desktopProfileId
        if (newProfileId != null && currentProfile == newProfileId) {
            return
        }
        clearConversationForProfileSwitch(newProfileId)
    }

    fun startNewSession() = updateState { current ->
        val keepPending = current.items.filter {
            it.role == ChatItemRole.USER && it.syncState == ChatSyncState.PENDING_SYNC
        }
        current.copy(
            sessionId = "mobile-${UUID.randomUUID()}",
            items = keepPending,
        )
    }

    fun migrateLegacyDraftIfNeeded(legacy: QuestionDraft?) {
        if (legacy == null || legacy.text.isBlank()) return
        updateState { current ->
            if (current.legacyDraftMigrated || current.items.any { it.id == legacy.id }) {
                return@updateState if (current.legacyDraftMigrated) current else current.copy(legacyDraftMigrated = true)
            }
            val item = MobileChatItem(
                id = legacy.id,
                role = ChatItemRole.USER,
                text = legacy.text,
                referenceDate = legacy.selectedDate,
                createdAtIso = legacy.updatedAt,
                updatedAtIso = legacy.updatedAt,
                syncState = ChatSyncState.PENDING_SYNC,
            )
            current.copy(items = listOf(item) + current.items, legacyDraftMigrated = true)
        }
    }

    private fun updateState(transform: (MobileChatPersistenceState) -> MobileChatPersistenceState) = synchronized(lock) {
        val next = transform(mutableState.value)
        mutableState.value = next
        mutablePendingCount.value = countPending(next.items)
        persistAtomic(next)
    }

    private fun loadOrInit(): MobileChatPersistenceState {
        if (stateFile.exists()) {
            val loaded = runCatching {
                json.decodeFromString<MobileChatPersistenceState>(stateFile.readText(Charsets.UTF_8))
            }.getOrNull()
            if (loaded != null && loaded.sessionId.isNotBlank()) {
                // Recover any mid-flight SENDING items from a crash back to PENDING_SYNC
                val recovered = loaded.items.map {
                    if (it.syncState == ChatSyncState.SENDING) it.copy(syncState = ChatSyncState.PENDING_SYNC) else it
                }
                return loaded.copy(items = recovered)
            }
        }
        return MobileChatPersistenceState(sessionId = "mobile-${UUID.randomUUID()}")
    }

    private fun persistAtomic(state: MobileChatPersistenceState) {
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
        private const val MAX_ITEMS = 120
        private fun countPending(items: List<MobileChatItem>): Int =
            items.count { it.role == ChatItemRole.USER && (it.syncState == ChatSyncState.PENDING_SYNC || it.syncState == ChatSyncState.VOICE_MEMO) }
    }
}

object MobileChatRepository {
    private const val PREFS_NAME = "mobile-chat-composer"
    private const val KEY_DRAFT = "composer_draft"
    private val lock = Any()

    @Volatile
    private var instance: FileMobileChatStore? = null

    fun get(context: Context): FileMobileChatStore = instance ?: synchronized(lock) {
        instance ?: run {
            val app = context.applicationContext
            val prefs = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            val backend = object : ComposerDraftBackend {
                override fun readComposerDraft(): String = prefs.getString(KEY_DRAFT, "") ?: ""
                override fun writeComposerDraft(text: String) {
                    prefs.edit().putString(KEY_DRAFT, text).apply()
                }
            }
            val store = FileMobileChatStore(File(app.noBackupFilesDir, "mobile-chat-thread.json"), backend)
            runCatching {
                val legacy = QuestionDraftStore(app).load()
                store.migrateLegacyDraftIfNeeded(legacy)
            }
            store.also { instance = it }
        }
    }
}
