package memoweave.sync

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import memoweave.syncwire.SyncBody

@Serializable
data class CachedMobileWork(
    val hostFingerprint: String,
    val primaryDeviceId: String? = null,
    val snapshot: SyncBody.MobileWorkSnapshot,
)

class MobileWorkStore(private val context: Context) {
    private val json = Json { classDiscriminator = "kind"; ignoreUnknownKeys = true }
    private val prefs
        get() = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun load(host: PairedHost?): SyncBody.MobileWorkSnapshot? = synchronized(lock) {
        val raw = prefs.getString(KEY_SNAPSHOT, null) ?: return@synchronized null
        val cached = runCatching { json.decodeFromString<CachedMobileWork>(raw) }.getOrNull()
            ?: return@synchronized null
        if (host != null && cached.hostFingerprint != host.fingerprint) {
            return@synchronized null
        }
        cached.snapshot
    }

    fun save(host: PairedHost, snapshot: SyncBody.MobileWorkSnapshot) = synchronized(lock) {
        val payload = json.encodeToString(CachedMobileWork(host.fingerprint, host.primaryDeviceId, snapshot))
        prefs.edit().putString(KEY_SNAPSHOT, payload).apply()
        mutableChanges.value = mutableChanges.value + 1L
    }

    fun clear() = synchronized(lock) {
        prefs.edit().remove(KEY_SNAPSHOT).apply()
        mutableChanges.value = mutableChanges.value + 1L
    }

    companion object {
        private const val PREFS_NAME = "mobile-work-snapshot"
        private const val KEY_SNAPSHOT = "snapshot"
        private val lock = Any()
        private val mutableChanges = MutableStateFlow(0L)
        val changes = mutableChanges.asStateFlow()
    }
}
