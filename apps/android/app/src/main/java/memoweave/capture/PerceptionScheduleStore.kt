package memoweave.capture

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.io.FileOutputStream
import java.time.ZoneId
import java.util.UUID

/**
 * Atomic JSON-backed store for `PerceptionSchedulePolicy`.
 * Pure-JVM testable via `FilePerceptionScheduleStore(file)`; survives `am force-stop` and reboot,
 * and safely falls back to defaults on missing, empty, or corrupt JSON.
 */
class FilePerceptionScheduleStore(
    private val stateFile: File,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow(loadOrInit())
    val state: StateFlow<PerceptionSchedulePolicy> = mutableState.asStateFlow()

    fun current(): PerceptionSchedulePolicy = mutableState.value

    fun setScheduleEnabled(enabled: Boolean): PerceptionSchedulePolicy = mutateLocal { cur ->
        cur.copy(scheduleEnabled = enabled)
    }

    fun snoozeToday(zoneId: ZoneId = ZoneId.systemDefault()): PerceptionSchedulePolicy = mutateLocal { cur ->
        val until = PerceptionScheduleEvaluator.snoozeUntilTomorrowMorning(clockMs(), zoneId)
        cur.copy(snoozeUntilMs = until)
    }

    fun clearSnooze(): PerceptionSchedulePolicy = mutateLocal { cur ->
        cur.copy(snoozeUntilMs = null)
    }

    fun upsertRule(rule: PerceptionScheduleRule): PerceptionSchedulePolicy = mutateLocal { cur ->
        val clean = sanitizeRule(rule) ?: return@mutateLocal cur
        val idx = cur.schedules.indexOfFirst { it.id == clean.id }
        val updated = if (idx >= 0) {
            cur.schedules.toMutableList().apply { set(idx, clean) }
        } else {
            (cur.schedules + clean).take(MAX_RULES)
        }
        cur.copy(schedules = updated)
    }

    fun toggleRule(id: String, enabled: Boolean): PerceptionSchedulePolicy = mutateLocal { cur ->
        cur.copy(schedules = cur.schedules.map { if (it.id == id) it.copy(enabled = enabled) else it })
    }

    fun deleteRule(id: String): PerceptionSchedulePolicy = mutateLocal { cur ->
        cur.copy(schedules = cur.schedules.filterNot { it.id == id })
    }

    fun applyPreset(preset: PerceptionScheduleRule): PerceptionSchedulePolicy = mutateLocal { cur ->
        val clean = sanitizeRule(preset) ?: return@mutateLocal cur
        val exists = cur.schedules.any { it.id == clean.id }
        val updated = if (exists) {
            cur.schedules.map { if (it.id == clean.id) clean else it }
        } else {
            (cur.schedules + clean).take(MAX_RULES)
        }
        cur.copy(scheduleEnabled = true, schedules = updated)
    }

    fun replacePolicy(policy: PerceptionSchedulePolicy): PerceptionSchedulePolicy = synchronized(lock) {
        val clean = sanitizePolicy(policy)
        mutableState.value = clean
        persistAtomic(clean)
        clean
    }

    /**
     * Resets the Desktop sync baseline when re-pairing or switching Desktop profiles/hosts,
     * preserving the current local rules until the first snapshot arrives from the new Desktop.
     */
    fun resetSyncBaseline(): PerceptionSchedulePolicy = synchronized(lock) {
        val cur = mutableState.value
        val next = cur.copy(
            revision = 0L,
            updatedAtMs = 0L,
            syncedFromDesktop = false,
            lastSyncedAtMs = null,
        )
        if (next == cur) return cur
        mutableState.value = next
        persistAtomic(next)
        next
    }

    /**
     * Adopts a Desktop `mobile-schedule-v1` snapshot when the local baseline is unanchored
     * (`!syncedFromDesktop && revision == 0 && updatedAtMs == 0`), or when `snapshot.revision > local.revision`
     * or `snapshot.updatedAtMs > local.updatedAtMs`. Returns true when the effective policy changed.
     */
    fun applyDesktopSnapshot(snapshot: DesktopScheduleSnapshot): Boolean = synchronized(lock) {
        val cur = mutableState.value
        val now = clockMs()
        val isUnanchored = !cur.syncedFromDesktop && cur.revision == 0L && cur.updatedAtMs == 0L
        val isNewer = isUnanchored || snapshot.revision > cur.revision || snapshot.updatedAtMs > cur.updatedAtMs
        if (!isNewer) {
            if (cur.syncedFromDesktop && snapshot.revision == cur.revision && snapshot.updatedAtMs == cur.updatedAtMs) {
                val refreshed = cur.copy(lastSyncedAtMs = now)
                mutableState.value = refreshed
                persistAtomic(refreshed)
            }
            return false
        }
        val filteredRules = snapshot.schedules
            .filter { it.scope == "audio" || it.scope == "both" }
            .mapNotNull(::sanitizeRule)
            .take(MAX_RULES)
        val next = PerceptionSchedulePolicy(
            scheduleEnabled = snapshot.scheduleEnabled,
            snoozeUntilMs = snapshot.snoozeUntilMs?.takeIf { it >= 0L },
            schedules = filteredRules,
            revision = snapshot.revision.coerceAtLeast(0L),
            updatedAtMs = snapshot.updatedAtMs.coerceAtLeast(0L),
            syncedFromDesktop = true,
            lastSyncedAtMs = now,
        )
        mutableState.value = next
        persistAtomic(next)
        true
    }

    private fun mutateLocal(transform: (PerceptionSchedulePolicy) -> PerceptionSchedulePolicy): PerceptionSchedulePolicy =
        synchronized(lock) {
            val cur = mutableState.value
            val transformed = transform(cur)
            if (transformed == cur) return cur
            val nextTs = maxOf(clockMs(), cur.updatedAtMs + 1L)
            val next = sanitizePolicy(
                transformed.copy(
                    updatedAtMs = nextTs,
                    syncedFromDesktop = false,
                ),
            )
            mutableState.value = next
            persistAtomic(next)
            next
        }

    private fun loadOrInit(): PerceptionSchedulePolicy {
        if (!stateFile.exists()) return PerceptionSchedulePolicy()
        val raw = runCatching { stateFile.readText(Charsets.UTF_8) }.getOrNull()
        return decodeOrDefault(raw)
    }

    private fun persistAtomic(policy: PerceptionSchedulePolicy) {
        runCatching {
            stateFile.parentFile?.mkdirs()
            val payload = encode(policy).toByteArray(Charsets.UTF_8)
            val tmp = File(stateFile.parentFile, "${stateFile.name}.tmp")
            FileOutputStream(tmp).use { out ->
                out.write(payload)
                out.flush()
                runCatching { out.fd.sync() }
            }
            if (!tmp.renameTo(stateFile)) {
                if (stateFile.exists() && stateFile.delete() && tmp.renameTo(stateFile)) {
                    return
                }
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
        const val MAX_RULES = 64
        const val FILE_NAME = "perception-schedule.json"
        private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }

        fun encode(policy: PerceptionSchedulePolicy): String = json.encodeToString(policy)

        fun decodeOrDefault(raw: String?): PerceptionSchedulePolicy {
            if (raw.isNullOrBlank()) return PerceptionSchedulePolicy()
            val parsed = runCatching { json.decodeFromString<PerceptionSchedulePolicy>(raw) }.getOrNull()
                ?: return PerceptionSchedulePolicy()
            return sanitizePolicy(parsed)
        }

        fun sanitizeRule(rule: PerceptionScheduleRule): PerceptionScheduleRule? {
            val id = rule.id.trim().ifEmpty { UUID.randomUUID().toString() }.take(128)
            val label = rule.label.trim().take(128)
            if (label.isEmpty()) return null
            val days = rule.daysOfWeek.filter { it in 1..7 }.distinct().sorted()
            if (days.isEmpty()) return null
            if (!isValidHm(rule.startHm) || !isValidHm(rule.endHm)) return null
            val scope = if (rule.scope in setOf("both", "audio", "screen")) rule.scope else "both"
            return PerceptionScheduleRule(
                id = id,
                label = label,
                enabled = rule.enabled,
                daysOfWeek = days,
                startHm = rule.startHm,
                endHm = rule.endHm,
                scope = scope,
            )
        }

        fun sanitizePolicy(policy: PerceptionSchedulePolicy): PerceptionSchedulePolicy =
            policy.copy(
                snoozeUntilMs = policy.snoozeUntilMs?.takeIf { it >= 0L },
                schedules = policy.schedules.mapNotNull(::sanitizeRule).take(MAX_RULES),
                revision = policy.revision.coerceAtLeast(0L),
                updatedAtMs = policy.updatedAtMs.coerceAtLeast(0L),
            )
    }
}

object PerceptionScheduleRepository {
    private val lock = Any()

    @Volatile
    private var instance: FilePerceptionScheduleStore? = null

    fun get(context: Context): FilePerceptionScheduleStore = instance ?: synchronized(lock) {
        instance ?: FilePerceptionScheduleStore(
            File(context.applicationContext.filesDir, FilePerceptionScheduleStore.FILE_NAME),
        ).also { instance = it }
    }
}
