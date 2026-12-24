package memoweave.sync

import android.content.Context
import android.os.SystemClock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import memoweave.syncwire.SyncBody
import memoweave.syncwire.TimelineDay
import java.time.LocalDate

@Serializable
data class LocalTimelineSnapshot(
    val hostFingerprint: String,
    val primaryDeviceId: String,
    val bootId: String,
    val expiresAtElapsedMs: Long?,
    val snapshot: SyncBody.TimelineSnapshot,
)

/** Retain recently checked days as distinct snapshots under current local controls. */
class PhoneTimelineStore(private val context: Context) {
    private val file = PairedSnapshotFile(
        context, "phone-timeline.mwt", "memoweave.phone-timeline.aes256.v1", "MWT001",
        512 * 1024, ListSerializer(LocalTimelineSnapshot.serializer()),
    )

    fun load(day: TimelineDay): LocalTimelineSnapshot? = synchronized(lock) {
        current().firstOrNull { it.snapshot.day == day }
    }

    fun loadAllCached(): List<LocalTimelineSnapshot> = synchronized(lock) {
        current()
    }

    fun activeDates(): Set<LocalDate> = synchronized(lock) {
        current()
            .filter { it.snapshot.events.isNotEmpty() }
            .mapNotNull { runCatching { LocalDate.parse(it.snapshot.day.date) }.getOrNull() }
            .toSet()
    }

    internal fun save(host: PairedHost, snapshot: SyncBody.TimelineSnapshot, started: Long) = synchronized(lock) {
        val until = snapshotDeadline(snapshot.readable_until, snapshot.as_of, started)
        val next = LocalTimelineSnapshot(host.fingerprint, requireNotNull(host.primaryDeviceId),
            PhoneIds.boot(context), until, snapshot)
        require(isCurrent(next))
        val previous = runCatching { current() }.getOrDefault(emptyList())
        require(previous.all { it.snapshot.memory_seq <= snapshot.memory_seq })
        file.write((listOf(next) + previous.filterNot { it.snapshot.day == snapshot.day }).take(14))
        mutableChanges.value++
    }

    internal fun clear() = synchronized(lock) {
        file.delete()
        mutableChanges.value++
    }

    internal fun verifyCurrentCache(): Boolean = synchronized(lock) {
        file.verifyCurrent { it.all(::isCurrent) }
    }

    private fun current(): List<LocalTimelineSnapshot> {
        val saved = file.read().orEmpty()
        val current = saved.filter(::isCurrent)
        if (current.size < saved.size) {
            if (current.isEmpty()) file.delete() else file.write(current)
        }
        return current
    }

    private fun isCurrent(value: LocalTimelineSnapshot): Boolean =
        snapshotPeerCurrent(context, value.hostFingerprint, value.primaryDeviceId, value.bootId, value.snapshot.control) &&
            (value.expiresAtElapsedMs?.let { SystemClock.elapsedRealtime() < it } ?: value.snapshot.events.isEmpty())

    companion object {
        private val lock = Any()
        private val mutableChanges = MutableStateFlow(0L)
        val changes = mutableChanges.asStateFlow()
    }
}
