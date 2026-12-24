package memoweave.capture

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.syncwire.MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES
import memoweave.syncwire.MAX_SPEAKER_CLAIM_SOURCE_ID_BYTES
import memoweave.syncwire.MobileSpeakerClaimAckWire
import memoweave.syncwire.MobileSpeakerClaimWire
import memoweave.syncwire.isValidSpeakerClaimPersonName
import memoweave.syncwire.isValidSpeakerClaimSourceId
import java.io.File
import java.io.FileOutputStream
import java.util.UUID

@Serializable
data class SpeakerClaimRecord(
    val sourceId: String,
    val unitIndex: Int = 0,
    val speakerClusterId: String? = null,
    val personName: String,
    val enrollVoiceprint: Boolean = true,
    val claimedAtMs: Long,
    val pending: Boolean = true,
    val lastRequestId: String? = null,
    val syncedAtMs: Long? = null,
    val enrolledVoiceprint: Boolean = false,
    val updatedUnits: Int = 0,
    val syncMessage: String? = null,
) {
    fun toWire(requestId: String = lastRequestId ?: UUID.randomUUID().toString()): MobileSpeakerClaimWire =
        MobileSpeakerClaimWire(
            request_id = requestId,
            source_id = sourceId,
            unit_index = unitIndex.coerceAtLeast(0),
            speaker_cluster_id = speakerClusterId?.trim()?.takeIf { it.isNotEmpty() },
            person_name = personName,
            enroll_voiceprint = enrollVoiceprint,
            claimed_at_ms = claimedAtMs.coerceAtLeast(0L),
        )
}

@Serializable
data class SpeakerClaimState(
    val claims: Map<String, SpeakerClaimRecord> = emptyMap(),
) {
    fun claimFor(sourceId: String): SpeakerClaimRecord? = claims[sourceId.trim()]
    fun pendingCount(): Int = claims.values.count { it.pending }
}

sealed class SpeakerClaimSaveResult {
    data class Saved(val record: SpeakerClaimRecord) : SpeakerClaimSaveResult()
    data class Rejected(val reason: String) : SpeakerClaimSaveResult()
}

class FileSpeakerClaimStore(
    private val stateFile: File,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state: StateFlow<SpeakerClaimState> = mutableState.asStateFlow()

    fun current(): SpeakerClaimState = mutableState.value

    fun claimFor(sourceId: String): SpeakerClaimRecord? = mutableState.value.claimFor(sourceId)

    fun pendingClaims(): List<SpeakerClaimRecord> =
        mutableState.value.claims.values.filter { it.pending }.sortedBy { it.claimedAtMs }

    fun saveLocalClaim(
        sourceId: String,
        personName: String,
        unitIndex: Int = 0,
        speakerClusterId: String? = null,
        enrollVoiceprint: Boolean = true,
        requestId: String = UUID.randomUUID().toString(),
    ): SpeakerClaimSaveResult = synchronized(lock) {
        if (!isValidSpeakerClaimSourceId(sourceId)) {
            return SpeakerClaimSaveResult.Rejected("记录来源标识无效（长度不超过 $MAX_SPEAKER_CLAIM_SOURCE_ID_BYTES 字节）")
        }
        if (!isValidSpeakerClaimPersonName(personName)) {
            return SpeakerClaimSaveResult.Rejected("请输入有效说话人名称（不超过 $MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES 字节且不含控制字符）")
        }
        val cleanSource = sourceId.trim()
        val cleanName = personName.trim()
        val cleanCluster = speakerClusterId?.trim()?.takeIf { it.isNotEmpty() }
        val existing = mutableState.value.claims[cleanSource]
        val now = maxOf(clockMs(), (existing?.claimedAtMs ?: 0L) + 1L).coerceAtLeast(0L)
        val record = SpeakerClaimRecord(
            sourceId = cleanSource,
            unitIndex = unitIndex.coerceAtLeast(0),
            speakerClusterId = cleanCluster,
            personName = cleanName,
            enrollVoiceprint = enrollVoiceprint,
            claimedAtMs = now,
            pending = true,
            lastRequestId = requestId,
            syncedAtMs = null,
            enrolledVoiceprint = false,
            updatedUnits = 0,
            syncMessage = null,
        )
        val next = SpeakerClaimState(mutableState.value.claims + (cleanSource to record))
        mutableState.value = next
        persistAtomic(next)
        SpeakerClaimSaveResult.Saved(record)
    }

    fun applyAck(sourceId: String, requestId: String, ack: MobileSpeakerClaimAckWire): Boolean = synchronized(lock) {
        val cleanSource = sourceId.trim()
        val cur = mutableState.value.claims[cleanSource] ?: return false
        if (cur.lastRequestId != null && cur.lastRequestId != requestId) return false
        val updated = if (ack.applied) {
            cur.copy(
                personName = ack.speaker_label.trim().ifEmpty { cur.personName },
                pending = false,
                syncedAtMs = clockMs(),
                enrolledVoiceprint = ack.enrolled_voiceprint,
                updatedUnits = ack.updated_units.coerceAtLeast(0),
                syncMessage = ack.message.ifBlank { "已同步说话人认领" },
            )
        } else {
            cur.copy(
                pending = true,
                syncMessage = ack.message.ifBlank { "桌面端暂未匹配到该语音，稍后将自动重试" },
            )
        }
        val next = SpeakerClaimState(mutableState.value.claims + (cleanSource to updated))
        mutableState.value = next
        persistAtomic(next)
        true
    }

    fun markSyncDeferred(sourceId: String, reason: String) = synchronized(lock) {
        val cleanSource = sourceId.trim()
        val cur = mutableState.value.claims[cleanSource] ?: return
        val next = SpeakerClaimState(
            mutableState.value.claims + (cleanSource to cur.copy(pending = true, syncMessage = reason)),
        )
        mutableState.value = next
        persistAtomic(next)
    }

    fun clearAll() = synchronized(lock) {
        if (mutableState.value.claims.isEmpty()) return
        val empty = SpeakerClaimState()
        mutableState.value = empty
        persistAtomic(empty)
    }

    private fun loadOrInit(): SpeakerClaimState {
        if (!stateFile.exists()) return SpeakerClaimState()
        val raw = runCatching { stateFile.readText(Charsets.UTF_8) }.getOrNull()
        return decodeOrDefault(raw)
    }

    private fun persistAtomic(state: SpeakerClaimState) {
        runCatching {
            stateFile.parentFile?.mkdirs()
            val payload = encode(state).toByteArray(Charsets.UTF_8)
            val tmp = File(stateFile.parentFile, "${stateFile.name}.tmp")
            FileOutputStream(tmp).use { out ->
                out.write(payload); out.flush(); runCatching { out.fd.sync() }
            }
            if (!tmp.renameTo(stateFile)) {
                if (stateFile.exists() && stateFile.delete() && tmp.renameTo(stateFile)) return
                FileOutputStream(stateFile).use { out ->
                    out.write(payload); out.flush(); runCatching { out.fd.sync() }
                }
                tmp.delete()
            }
        }
    }

    companion object {
        const val FILE_NAME = "speaker-claims.json"
        private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }

        fun encode(state: SpeakerClaimState): String = json.encodeToString(state)

        fun decodeOrDefault(raw: String?): SpeakerClaimState {
            if (raw.isNullOrBlank()) return SpeakerClaimState()
            val parsed = runCatching { json.decodeFromString<SpeakerClaimState>(raw) }.getOrNull()
                ?: return SpeakerClaimState()
            val cleaned = LinkedHashMap<String, SpeakerClaimRecord>()
            parsed.claims.forEach { (k, v) ->
                val sid = v.sourceId.trim().ifEmpty { k.trim() }
                if (isValidSpeakerClaimSourceId(sid) && isValidSpeakerClaimPersonName(v.personName)) {
                    cleaned[sid] = v.copy(
                        sourceId = sid,
                        personName = v.personName.trim(),
                        unitIndex = v.unitIndex.coerceAtLeast(0),
                        claimedAtMs = v.claimedAtMs.coerceAtLeast(0L),
                    )
                }
            }
            return SpeakerClaimState(cleaned)
        }
    }
}

object SpeakerClaimRepository {
    private val lock = Any()

    @Volatile
    private var instance: FileSpeakerClaimStore? = null

    fun get(context: Context): FileSpeakerClaimStore = instance ?: synchronized(lock) {
        instance ?: FileSpeakerClaimStore(
            File(context.applicationContext.filesDir, FileSpeakerClaimStore.FILE_NAME),
        ).also { instance = it }
    }
}
