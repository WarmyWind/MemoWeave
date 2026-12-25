package memoweave.capture

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.ui.LocalSearchDocument
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.time.ZoneId
import java.util.Locale
import java.util.UUID

enum class VoiceBookmarkCategory(
    val key: String,
    val label: String,
    val confirmPrefix: String,
) {
    HIGHLIGHT("highlight", "重点", "已标记重点"),
    DECISION("decision", "决策", "已标记决策"),
    ACTION("action", "待办", "已标记待办"),
    QUESTION("question", "疑问", "已标记疑问");

    companion object {
        fun fromKey(raw: String?): VoiceBookmarkCategory = when (raw?.trim()?.lowercase()) {
            "decision" -> DECISION
            "action", "todo" -> ACTION
            "question" -> QUESTION
            else -> HIGHLIGHT
        }
    }
}

fun formatVoiceBookmarkCardTitle(bookmark: VoiceBookmark): String {
    val cat = bookmark.categoryEnum
    val offset = formatBookmarkOffset(bookmark.offsetMs)
    val autoLabel = "${cat.label} · $offset"
    val cleanLabel = bookmark.label.trim()
    return if (cleanLabel.isEmpty() || cleanLabel == autoLabel || cleanLabel == cat.label) {
        "语音${cat.label} · $offset"
    } else if (cleanLabel.contains(offset)) {
        cleanLabel
    } else {
        "$cleanLabel · $offset"
    }
}

/**
 * Keeps default auto-generated labels (e.g. `"重点 · 01:23"`) in sync when the user switches
 * bookmark category in `VoiceBookmarkDetailSheet`, while preserving any custom user-entered title.
 */
fun resolveBookmarkLabelOnCategorySwitch(
    currentLabel: String,
    previousCategory: VoiceBookmarkCategory,
    nextCategory: VoiceBookmarkCategory,
    offsetMs: Long,
): String {
    val offset = formatBookmarkOffset(offsetMs)
    val trimmed = currentLabel.trim()
    val isAutoDefault = trimmed.isEmpty() ||
        trimmed == previousCategory.label ||
        trimmed == "${previousCategory.label} · $offset"
    return if (isAutoDefault) "${nextCategory.label} · $offset" else currentLabel
}

@Serializable
data class VoiceBookmark(
    val id: String,
    val createdMs: Long,
    val offsetMs: Long,
    val category: String = VoiceBookmarkCategory.HIGHLIGHT.key,
    val label: String = "",
    val note: String = "",
) {
    val categoryEnum: VoiceBookmarkCategory
        get() = VoiceBookmarkCategory.fromKey(category)
}

@Serializable
private data class VoiceBookmarkFileEnvelope(
    val version: Int = 1,
    val bookmarks: List<VoiceBookmark> = emptyList(),
)

fun formatBookmarkOffset(offsetMs: Long): String {
    val totalSec = (offsetMs.coerceAtLeast(0L) / 1000L)
    val hours = totalSec / 3600L
    val mins = (totalSec % 3600L) / 60L
    val secs = totalSec % 60L
    return if (hours > 0L) {
        String.format(Locale.ROOT, "%d:%02d:%02d", hours, mins, secs)
    } else {
        String.format(Locale.ROOT, "%02d:%02d", mins, secs)
    }
}

fun buildVoiceBookmarkSearchDocument(bookmark: VoiceBookmark): LocalSearchDocument {
    val cat = bookmark.categoryEnum
    val offset = formatBookmarkOffset(bookmark.offsetMs)
    return LocalSearchDocument(
        id = bookmark.id,
        title = bookmark.label.ifBlank { "语音${cat.label}标记 ($offset)" },
        summary = "${cat.label} · 录音偏移 $offset",
        transcriptExcerpt = bookmark.note,
        speakerLabel = null,
        sourceLabel = "语音重点标记 标记重点 ${cat.label}",
        tags = listOf("语音", "重点标记", cat.label, offset),
        isVoice = true,
        isDocument = false,
    )
}

/**
 * Thread-safe, atomic JSON-backed persistent store (`filesDir/voice_bookmarks.json`)
 * for one-tap live voice highlight bookmarks (`★ 标记重点`).
 * Pure-JVM testable by passing a temp [File].
 */
class VoiceBookmarkStore(
    private val stateFile: File,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    private val zoneId: () -> ZoneId = { ZoneId.systemDefault() },
) {
    constructor(context: Context) : this(
        File(context.applicationContext.filesDir, FILE_NAME),
    )

    private val lock = Any()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state: StateFlow<List<VoiceBookmark>> = mutableState.asStateFlow()

    fun add(
        offsetMs: Long,
        category: String = VoiceBookmarkCategory.HIGHLIGHT.key,
        label: String = "",
        note: String = "",
        id: String = UUID.randomUUID().toString(),
        createdMs: Long = clockMs(),
    ): VoiceBookmark = synchronized(lock) {
        val cat = VoiceBookmarkCategory.fromKey(category)
        val safeOffset = offsetMs.coerceAtLeast(0L)
        val cleanId = id.trim().ifEmpty { UUID.randomUUID().toString() }
        val cleanLabel = label.trim().take(MAX_LABEL_CHARS).ifEmpty {
            "${cat.label} · ${formatBookmarkOffset(safeOffset)}"
        }
        val cleanNote = note.trim().take(MAX_NOTE_CHARS)
        val bookmark = VoiceBookmark(
            id = cleanId,
            createdMs = createdMs,
            offsetMs = safeOffset,
            category = cat.key,
            label = cleanLabel,
            note = cleanNote,
        )
        val updated = (listOf(bookmark) + mutableState.value.filterNot { it.id == cleanId })
            .sortedByDescending { it.createdMs }
            .take(MAX_BOOKMARKS)
        mutableState.value = updated
        persistAtomic(updated)
        bookmark
    }

    fun listRecent(limit: Int = 20): List<VoiceBookmark> {
        val cap = limit.coerceAtLeast(0)
        if (cap == 0) return emptyList()
        return mutableState.value.take(cap)
    }

    fun listForDay(dayKey: String): List<VoiceBookmark> {
        val key = dayKey.trim()
        if (key.isEmpty()) return emptyList()
        val zone = zoneId()
        return mutableState.value.filter { dayKeyOf(it.createdMs, zone) == key }
    }

    fun update(
        id: String,
        category: String,
        label: String,
        note: String,
    ): VoiceBookmark? = synchronized(lock) {
        val cur = mutableState.value
        val existing = cur.firstOrNull { it.id == id } ?: return@synchronized null
        val cat = VoiceBookmarkCategory.fromKey(category)
        val cleanLabel = label.trim().take(MAX_LABEL_CHARS).ifEmpty {
            "${cat.label} · ${formatBookmarkOffset(existing.offsetMs)}"
        }
        val cleanNote = note.trim().take(MAX_NOTE_CHARS)
        val updatedBookmark = existing.copy(
            category = cat.key,
            label = cleanLabel,
            note = cleanNote,
        )
        val next = cur.map { if (it.id == id) updatedBookmark else it }
        mutableState.value = next
        persistAtomic(next)
        updatedBookmark
    }

    fun delete(id: String): Boolean = synchronized(lock) {
        val cur = mutableState.value
        val next = cur.filterNot { it.id == id }
        if (next.size == cur.size) return false
        mutableState.value = next
        persistAtomic(next)
        true
    }

    fun countForDay(dayKey: String): Int {
        val key = dayKey.trim()
        if (key.isEmpty()) return 0
        val zone = zoneId()
        return mutableState.value.count { dayKeyOf(it.createdMs, zone) == key }
    }

    fun activeDates(): Set<String> {
        val zone = zoneId()
        return mutableState.value.mapTo(LinkedHashSet()) { dayKeyOf(it.createdMs, zone) }
    }

    private fun loadOrInit(): List<VoiceBookmark> {
        if (!stateFile.exists()) return emptyList()
        val raw = runCatching { stateFile.readText(Charsets.UTF_8) }.getOrNull()
        return decodeOrEmpty(raw)
    }

    private fun persistAtomic(bookmarks: List<VoiceBookmark>) {
        runCatching {
            stateFile.parentFile?.mkdirs()
            val bytes = encode(bookmarks).toByteArray(Charsets.UTF_8)
            val tmp = File(stateFile.parentFile, "${stateFile.name}.tmp")
            FileOutputStream(tmp).use { out ->
                out.write(bytes)
                out.flush()
                runCatching { out.fd.sync() }
            }
            if (!tmp.renameTo(stateFile)) {
                if (stateFile.exists() && stateFile.delete() && tmp.renameTo(stateFile)) return
                FileOutputStream(stateFile).use { out ->
                    out.write(bytes)
                    out.flush()
                    runCatching { out.fd.sync() }
                }
                tmp.delete()
            }
        }
    }

    companion object {
        const val FILE_NAME = "voice_bookmarks.json"
        private const val MAX_BOOKMARKS = 500
        private const val MAX_LABEL_CHARS = 120
        private const val MAX_NOTE_CHARS = 500
        private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }

        fun dayKeyOf(createdMs: Long, zone: ZoneId = ZoneId.systemDefault()): String =
            Instant.ofEpochMilli(createdMs).atZone(zone).toLocalDate().toString()

        fun encode(bookmarks: List<VoiceBookmark>): String =
            json.encodeToString(VoiceBookmarkFileEnvelope(version = 1, bookmarks = bookmarks))

        fun decodeOrEmpty(raw: String?): List<VoiceBookmark> {
            if (raw.isNullOrBlank()) return emptyList()
            val parsed = runCatching { json.decodeFromString<VoiceBookmarkFileEnvelope>(raw) }.getOrNull()
                ?: return emptyList()
            return parsed.bookmarks
                .asSequence()
                .filter { it.id.isNotBlank() }
                .map { b ->
                    val cat = VoiceBookmarkCategory.fromKey(b.category)
                    b.copy(
                        offsetMs = b.offsetMs.coerceAtLeast(0L),
                        category = cat.key,
                    )
                }
                .sortedByDescending { it.createdMs }
                .take(MAX_BOOKMARKS)
                .toList()
        }
    }
}

object VoiceBookmarkRepository {
    private val lock = Any()

    @Volatile
    private var instance: VoiceBookmarkStore? = null

    fun get(context: Context): VoiceBookmarkStore = instance ?: synchronized(lock) {
        instance ?: VoiceBookmarkStore(context.applicationContext).also { instance = it }
    }

    /**
     * Persists a live voice bookmark locally AND enqueues a durable `add_voice_bookmark`
     * mutation into the KB outbox. Triggers immediate async flush when paired (and queues
     * cleanly for automatic `syncAllWithDesktop()` replay when offline).
     */
    fun addAndSync(
        context: Context,
        offsetMs: Long,
        category: String = VoiceBookmarkCategory.HIGHLIGHT.key,
        label: String = "",
        note: String = "",
    ): VoiceBookmark {
        val app = context.applicationContext
        val bookmark = get(app).add(
            offsetMs = offsetMs,
            category = category,
            label = label,
            note = note,
        )
        val mutation = memoweave.sync.MobileKbRepository.get(app).enqueueVoiceBookmark(bookmark)
        memoweave.sync.SyncCoordinator.mutateKb(app, mutation.id, mutation.op, mutation.payloadJson)
        return bookmark
    }

    /**
     * Updates an existing voice bookmark locally and guarantees Desktop convergence:
     * - If an offline `add_voice_bookmark` is still pending, updates its payload in-place
     *   (preserving mutation ID & FIFO order) and triggers async sync.
     * - If the bookmark was already synced to Desktop, re-enqueues an idempotent
     *   `add_voice_bookmark` carrying the same `client_bookmark_id` so Desktop updates in place.
     */
    fun updateAndRefreshPending(
        context: Context,
        id: String,
        category: String,
        label: String,
        note: String,
    ): VoiceBookmark? {
        val app = context.applicationContext
        val updated = get(app).update(id = id, category = category, label = label, note = note)
            ?: return null
        val mutation = memoweave.sync.MobileKbRepository.get(app).upsertVoiceBookmarkMutation(updated)
        memoweave.sync.SyncCoordinator.mutateKb(app, mutation.id, mutation.op, mutation.payloadJson)
        return updated
    }
}
