package memoweave.capture

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.syncwire.MAX_MOBILE_HOTWORDS
import memoweave.syncwire.MAX_MOBILE_HOTWORD_BYTES
import memoweave.syncwire.isValidHotwordTerm
import java.io.File
import java.io.FileOutputStream

@Serializable
data class HotwordState(
    val hotwordCorrectionEnabled: Boolean = true,
    val hotwordUseKbNames: Boolean = true,
    val hotwordFuzzyPinyin: Boolean = true,
    val hotwords: List<String> = emptyList(),
    val kbTermCount: Int = 0,
    val revision: Long = 0L,
    val updatedAtMs: Long = 0L,
    val dirty: Boolean = false,
    val lastSyncedAtMs: Long? = null,
)

data class RemoteHotwordsSnapshot(
    val hotwordCorrectionEnabled: Boolean,
    val hotwordUseKbNames: Boolean,
    val hotwordFuzzyPinyin: Boolean,
    val hotwords: List<String>,
    val kbTermCount: Int,
    val revision: Long,
    val updatedAtMs: Long,
)

sealed class HotwordAddResult {
    data class Added(val term: String, val state: HotwordState) : HotwordAddResult()
    data class Rejected(val reason: String) : HotwordAddResult()
}

/**
 * Atomic JSON-backed store for speech hotwords & fuzzy-pinyin correction settings.
 * Pure-JVM testable via `FileHotwordStore(file)`; survives process restart and falls back
 * cleanly to defaults on missing, empty, or corrupt JSON.
 */
class FileHotwordStore(
    private val stateFile: File,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state: StateFlow<HotwordState> = mutableState.asStateFlow()

    fun current(): HotwordState = mutableState.value

    fun addTerm(raw: String): HotwordAddResult = synchronized(lock) {
        val normalized = normalizeTermOrError(raw)
        if (normalized.second != null) return HotwordAddResult.Rejected(normalized.second!!)
        val term = normalized.first!!
        val cur = mutableState.value
        if (cur.hotwords.any { it.equals(term, ignoreCase = true) }) {
            return HotwordAddResult.Rejected("该热词已存在")
        }
        if (cur.hotwords.size >= MAX_MOBILE_HOTWORDS) {
            return HotwordAddResult.Rejected("热词数量已达上限（$MAX_MOBILE_HOTWORDS 条）")
        }
        val next = persistLocalEdit(cur.copy(hotwords = cur.hotwords + term))
        HotwordAddResult.Added(term, next)
    }

    fun removeTerm(term: String): HotwordState = synchronized(lock) {
        val cur = mutableState.value
        val filtered = cur.hotwords.filterNot { it == term }
        if (filtered.size == cur.hotwords.size) return cur
        persistLocalEdit(cur.copy(hotwords = filtered))
    }

    fun setFlags(
        correctionEnabled: Boolean? = null,
        useKbNames: Boolean? = null,
        fuzzyPinyin: Boolean? = null,
    ): HotwordState = synchronized(lock) {
        val cur = mutableState.value
        val updated = cur.copy(
            hotwordCorrectionEnabled = correctionEnabled ?: cur.hotwordCorrectionEnabled,
            hotwordUseKbNames = useKbNames ?: cur.hotwordUseKbNames,
            hotwordFuzzyPinyin = fuzzyPinyin ?: cur.hotwordFuzzyPinyin,
        )
        if (updated == cur) return cur
        persistLocalEdit(updated)
    }

    fun resetSyncBaseline(): HotwordState = synchronized(lock) {
        val cur = mutableState.value
        val next = cur.copy(
            kbTermCount = 0,
            revision = 0L,
            updatedAtMs = 0L,
            dirty = false,
            lastSyncedAtMs = null,
        )
        if (next == cur) return cur
        mutableState.value = next
        persistAtomic(next)
        next
    }

    /**
     * Applies an authoritative Desktop `mobile-hotwords-v1` snapshot.
     * When `fromMutationPush` is true, always adopts the snapshot and clears `dirty`.
     * On passive pulls (`fromMutationPush == false`), preserves pending local edits (`dirty == true`)
     * and otherwise adopts when unanchored or when `revision` / `updatedAtMs` advances.
     */
    fun applyRemoteSnapshot(
        snapshot: RemoteHotwordsSnapshot,
        fromMutationPush: Boolean = false,
    ): Boolean = synchronized(lock) {
        val cur = mutableState.value
        val now = clockMs()
        if (!fromMutationPush && cur.dirty) return false
        val isUnanchored = cur.lastSyncedAtMs == null && cur.revision == 0L && cur.updatedAtMs == 0L
        val isNewer = fromMutationPush ||
            isUnanchored ||
            snapshot.revision > cur.revision ||
            snapshot.updatedAtMs > cur.updatedAtMs
        if (!isNewer) {
            if (snapshot.revision == cur.revision && snapshot.updatedAtMs == cur.updatedAtMs) {
                val refreshed = cur.copy(
                    kbTermCount = snapshot.kbTermCount.coerceAtLeast(0),
                    lastSyncedAtMs = now,
                )
                if (refreshed != cur) {
                    mutableState.value = refreshed
                    persistAtomic(refreshed)
                }
            }
            return false
        }
        val next = sanitizeState(
            HotwordState(
                hotwordCorrectionEnabled = snapshot.hotwordCorrectionEnabled,
                hotwordUseKbNames = snapshot.hotwordUseKbNames,
                hotwordFuzzyPinyin = snapshot.hotwordFuzzyPinyin,
                hotwords = snapshot.hotwords,
                kbTermCount = snapshot.kbTermCount.coerceAtLeast(0),
                revision = snapshot.revision.coerceAtLeast(0L),
                updatedAtMs = snapshot.updatedAtMs.coerceAtLeast(0L),
                dirty = false,
                lastSyncedAtMs = now,
            ),
        )
        mutableState.value = next
        persistAtomic(next)
        true
    }

    private fun persistLocalEdit(updated: HotwordState): HotwordState {
        val nextTs = maxOf(clockMs(), updated.updatedAtMs + 1L)
        val next = sanitizeState(updated.copy(updatedAtMs = nextTs, dirty = true))
        mutableState.value = next
        persistAtomic(next)
        return next
    }

    private fun loadOrInit(): HotwordState {
        if (!stateFile.exists()) return HotwordState()
        val raw = runCatching { stateFile.readText(Charsets.UTF_8) }.getOrNull()
        return decodeOrDefault(raw)
    }

    private fun persistAtomic(state: HotwordState) {
        runCatching {
            stateFile.parentFile?.mkdirs()
            val payload = encode(state).toByteArray(Charsets.UTF_8)
            val tmp = File(stateFile.parentFile, "${stateFile.name}.tmp")
            FileOutputStream(tmp).use { out ->
                out.write(payload)
                out.flush()
                runCatching { out.fd.sync() }
            }
            if (!tmp.renameTo(stateFile)) {
                if (stateFile.exists() && stateFile.delete() && tmp.renameTo(stateFile)) return
                FileOutputStream(stateFile).use { out ->
                    out.write(payload)
                    out.flush()
                    runCatching { out.fd.sync() }
                }
                tmp.delete()
            }
        }
    }

    companion object {
        const val FILE_NAME = "speech-hotwords.json"
        private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }

        fun encode(state: HotwordState): String = json.encodeToString(state)

        fun decodeOrDefault(raw: String?): HotwordState {
            if (raw.isNullOrBlank()) return HotwordState()
            val parsed = runCatching { json.decodeFromString<HotwordState>(raw) }.getOrNull()
                ?: return HotwordState()
            return sanitizeState(parsed)
        }

        fun normalizeTermOrError(raw: String): Pair<String?, String?> {
            if (raw.any { ch -> ch.code < 0x20 || ch.code == 0x7F }) {
                return null to "热词不能包含换行或控制字符"
            }
            val trimmed = raw.trim()
            if (trimmed.isEmpty()) return null to "请输入热词或别名"
            val canonical = if (trimmed.contains("=>")) {
                val parts = trimmed.split("=>", limit = 2)
                val wrong = parts[0].trim()
                val right = parts[1].trim()
                if (wrong.isEmpty() || right.isEmpty()) {
                    return null to "别名格式请使用「误识别词 => 正确词」"
                }
                "$wrong => $right"
            } else {
                trimmed
            }
            if (canonical.toByteArray(Charsets.UTF_8).size > MAX_MOBILE_HOTWORD_BYTES) {
                return null to "单条热词不能超过 $MAX_MOBILE_HOTWORD_BYTES 字节"
            }
            if (!isValidHotwordTerm(canonical)) return null to "热词格式无效"
            return canonical to null
        }

        fun sanitizeState(state: HotwordState): HotwordState {
            val seen = HashSet<String>()
            val cleaned = ArrayList<String>()
            for (raw in state.hotwords) {
                val term = normalizeTermOrError(raw).first ?: continue
                if (seen.add(term.lowercase())) {
                    cleaned.add(term)
                    if (cleaned.size >= MAX_MOBILE_HOTWORDS) break
                }
            }
            return state.copy(
                hotwords = cleaned,
                kbTermCount = state.kbTermCount.coerceAtLeast(0),
                revision = state.revision.coerceAtLeast(0L),
                updatedAtMs = state.updatedAtMs.coerceAtLeast(0L),
            )
        }
    }
}

object HotwordRepository {
    private val lock = Any()

    @Volatile
    private var instance: FileHotwordStore? = null

    fun get(context: Context): FileHotwordStore = instance ?: synchronized(lock) {
        instance ?: FileHotwordStore(
            File(context.applicationContext.filesDir, FileHotwordStore.FILE_NAME),
        ).also { instance = it }
    }
}
