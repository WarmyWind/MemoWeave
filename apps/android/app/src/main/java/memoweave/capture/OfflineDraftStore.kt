package memoweave.capture

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.LocalSearchDocument
import java.io.File
import java.io.FileOutputStream

const val OFFLINE_DRAFT_BADGE = "手机草稿 · 待桌面精校"
const val OFFLINE_DRAFT_TAG = "手机草稿"
const val OFFLINE_DRAFT_DESCRIPTION =
    "离线无电脑时利用本机语音识别生成草稿并立即支持本地搜索，连回电脑后自动由桌面 SenseVoice + 热词纠偏精校替换"

private const val MAX_OFFLINE_DRAFTS = 500
private const val MAX_OFFLINE_DRAFT_CHARS = 8192

private val DESKTOP_VOICE_SOURCES = setOf(
    "audio", "voice", "microphone", "system_audio", "imported_audio", "mobile_audio",
)
private val DESKTOP_VOICE_ENTRIES = setOf("audio", "voice", "voice_note")

@Serializable
data class OfflineDraftRecord(
    val clipId: String,
    val sourceId: String? = null,
    val occurredDate: String,
    val occurredTime: String,
    val draftText: String,
    val badge: String = OFFLINE_DRAFT_BADGE,
    val createdAtMs: Long,
    val updatedAtMs: Long,
    val languageTag: String = "zh-CN",
    val engine: String = "android-speech-recognizer",
)

@Serializable
data class OfflineDraftState(
    val enabled: Boolean = false,
    val drafts: Map<String, OfflineDraftRecord> = emptyMap(),
) {
    fun draftFor(clipOrSourceId: String?): OfflineDraftRecord? {
        if (clipOrSourceId.isNullOrBlank()) return null
        drafts[clipOrSourceId]?.let { return it }
        return drafts.values.firstOrNull { it.sourceId == clipOrSourceId }
    }

    fun draftsForDate(date: String): List<OfflineDraftRecord> =
        drafts.values.filter { it.occurredDate == date }.sortedByDescending { it.updatedAtMs }
}

fun buildOfflineDraftSearchDocument(
    record: OfflineDraftRecord,
    speakerLabel: String? = null,
): LocalSearchDocument = LocalSearchDocument(
    id = record.clipId,
    title = "语音草稿（${record.occurredTime}）",
    summary = record.badge,
    transcriptExcerpt = record.draftText,
    speakerLabel = speakerLabel,
    sourceLabel = "手机草稿 本机语音识别 待桌面精校",
    tags = listOf("语音", "录音", OFFLINE_DRAFT_TAG, record.badge),
    isVoice = true,
    isDocument = false,
)

/**
 * Atomic JSON-backed store (`offline-drafts.json`) for opt-in on-device offline speech drafts.
 * Pure-JVM unit testable via `FileOfflineDraftStore(file)`; drafts are explicitly tagged with
 * `手机草稿 · 待桌面精校`, searchable via `TimelineLocalSearch`, and automatically superseded
 * once Desktop SenseVoice + hotword-corrected transcripts arrive.
 */
class FileOfflineDraftStore(
    private val stateFile: File,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state: StateFlow<OfflineDraftState> = mutableState.asStateFlow()

    fun current(): OfflineDraftState = mutableState.value

    fun setEnabled(enabled: Boolean): OfflineDraftState = synchronized(lock) {
        val cur = mutableState.value
        if (cur.enabled == enabled) return cur
        val next = cur.copy(enabled = enabled)
        mutableState.value = next
        persistAtomic(next)
        next
    }

    fun upsertDraft(
        clipId: String,
        text: String,
        occurredDate: String,
        occurredTime: String,
        sourceId: String? = null,
        languageTag: String = "zh-CN",
        engine: String = "android-speech-recognizer",
    ): OfflineDraftRecord? = synchronized(lock) {
        val cleanClip = clipId.trim()
        val cleanText = text.trim().take(MAX_OFFLINE_DRAFT_CHARS)
        if (cleanClip.isEmpty() || cleanText.isEmpty()) return null
        val cur = mutableState.value
        val now = clockMs()
        val existing = cur.drafts[cleanClip]
        val record = OfflineDraftRecord(
            clipId = cleanClip,
            sourceId = sourceId?.trim()?.takeIf { it.isNotEmpty() } ?: existing?.sourceId,
            occurredDate = occurredDate.trim(),
            occurredTime = occurredTime.trim(),
            draftText = cleanText,
            badge = OFFLINE_DRAFT_BADGE,
            createdAtMs = existing?.createdAtMs ?: now,
            updatedAtMs = now,
            languageTag = languageTag.ifBlank { "zh-CN" },
            engine = engine.ifBlank { "android-speech-recognizer" },
        )
        val updated = LinkedHashMap(cur.drafts)
        updated[cleanClip] = record
        val trimmed = trimDrafts(updated)
        val next = cur.copy(drafts = trimmed)
        mutableState.value = next
        persistAtomic(next)
        record
    }

    fun draftFor(clipOrSourceId: String?): OfflineDraftRecord? =
        mutableState.value.draftFor(clipOrSourceId)

    fun draftsForDate(date: String): List<OfflineDraftRecord> =
        mutableState.value.draftsForDate(date)

    fun allDrafts(): List<OfflineDraftRecord> =
        mutableState.value.drafts.values.sortedByDescending { it.updatedAtMs }

    fun supersedeByClipIds(clipIds: Collection<String>): Int =
        supersedeFromDesktopTranscripts(processedClipIds = clipIds.toSet())

    fun supersedeBySourceIds(sourceIds: Collection<String>): Int =
        supersedeFromDesktopTranscripts(processedSourceIds = sourceIds.toSet())

    fun supersedeFromDesktopTranscripts(
        processedClipIds: Set<String> = emptySet(),
        processedSourceIds: Set<String> = emptySet(),
        desktopTimelineItems: List<MobileTimelineItem> = emptyList(),
    ): Int = synchronized(lock) {
        val cur = mutableState.value
        if (cur.drafts.isEmpty()) return 0
        val voiceItems = desktopTimelineItems.filter { item ->
            val src = item.source_type.lowercase()
            val et = item.entry_type.lowercase()
            val isVoice = src in DESKTOP_VOICE_SOURCES || et in DESKTOP_VOICE_ENTRIES
            isVoice && (item.body.isNotBlank() || item.title.isNotBlank())
        }
        val voiceItemIds = voiceItems.map { it.id }.toSet()
        val voiceItemTags = voiceItems.flatMap { it.tags }.toSet()
        val voiceDateMinutes = voiceItems
            .mapNotNull { item ->
                val hm = item.occurred_time.trim().take(5)
                if (item.occurred_date.isNotBlank() && hm.length == 5) "${item.occurred_date}::$hm" else null
            }
            .toSet()

        val remaining = LinkedHashMap<String, OfflineDraftRecord>()
        var removed = 0
        for ((key, draft) in cur.drafts) {
            val matchedProcessed = key in processedClipIds ||
                (draft.sourceId != null && draft.sourceId in processedSourceIds)
            val matchedItemId = key in voiceItemIds ||
                (draft.sourceId != null && draft.sourceId in voiceItemIds) ||
                key in voiceItemTags ||
                (draft.sourceId != null && draft.sourceId in voiceItemTags)
            val draftHm = draft.occurredTime.trim().take(5)
            val matchedTimeSlot = draftHm.length == 5 &&
                "${draft.occurredDate}::$draftHm" in voiceDateMinutes
            if (matchedProcessed || matchedItemId || matchedTimeSlot) {
                removed++
            } else {
                remaining[key] = draft
            }
        }
        if (removed > 0) {
            val next = cur.copy(drafts = remaining)
            mutableState.value = next
            persistAtomic(next)
        }
        removed
    }

    fun removeDraft(clipId: String): Boolean = synchronized(lock) {
        val cur = mutableState.value
        if (!cur.drafts.containsKey(clipId)) return false
        val next = cur.copy(drafts = cur.drafts - clipId)
        mutableState.value = next
        persistAtomic(next)
        true
    }

    fun clearAll() = synchronized(lock) {
        val cur = mutableState.value
        if (cur.drafts.isEmpty()) return
        val next = cur.copy(drafts = emptyMap())
        mutableState.value = next
        persistAtomic(next)
    }

    private fun trimDrafts(map: LinkedHashMap<String, OfflineDraftRecord>): Map<String, OfflineDraftRecord> {
        if (map.size <= MAX_OFFLINE_DRAFTS) return map.toMap()
        val keep = map.values.sortedByDescending { it.updatedAtMs }.take(MAX_OFFLINE_DRAFTS)
        return keep.associateBy { it.clipId }
    }

    private fun loadOrInit(): OfflineDraftState {
        if (!stateFile.exists()) return OfflineDraftState()
        val raw = runCatching { stateFile.readText(Charsets.UTF_8) }.getOrNull()
        return decodeOrDefault(raw)
    }

    private fun persistAtomic(state: OfflineDraftState) {
        runCatching {
            stateFile.parentFile?.mkdirs()
            val bytes = encode(state).toByteArray(Charsets.UTF_8)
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
        const val FILE_NAME = "offline-drafts.json"
        private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }

        fun encode(state: OfflineDraftState): String = json.encodeToString(state)

        fun decodeOrDefault(raw: String?): OfflineDraftState {
            if (raw.isNullOrBlank()) return OfflineDraftState()
            val parsed = runCatching { json.decodeFromString<OfflineDraftState>(raw) }.getOrNull()
                ?: return OfflineDraftState()
            val normalized = parsed.drafts
                .filter { (k, v) -> k.isNotBlank() && v.draftText.isNotBlank() }
                .mapValues { (_, v) -> v.copy(badge = OFFLINE_DRAFT_BADGE) }
            return parsed.copy(drafts = normalized)
        }
    }
}

object OfflineDraftRepository {
    private val lock = Any()

    @Volatile
    private var instance: FileOfflineDraftStore? = null

    fun get(context: Context): FileOfflineDraftStore = instance ?: synchronized(lock) {
        instance ?: FileOfflineDraftStore(
            File(context.applicationContext.filesDir, FileOfflineDraftStore.FILE_NAME),
        ).also { instance = it }
    }
}
