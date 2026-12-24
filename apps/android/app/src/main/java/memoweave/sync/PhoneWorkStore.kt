package memoweave.sync

import android.content.Context
import android.os.SystemClock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.Serializable
import memoweave.contracts.SourceRef
import memoweave.syncwire.SyncBody

@Serializable
data class LocalWorkSnapshot(
    val hostFingerprint: String,
    val primaryDeviceId: String,
    val bootId: String,
    val requested: List<SourceRef>,
    val expiresAtElapsedMs: Long?,
    val snapshot: SyncBody.WorkSnapshot,
)

/** The last verified primary task view can be read offline under the same controls. */
class PhoneWorkStore(private val context: Context) {
    private val file = PairedSnapshotFile(
        context, "phone-work.mww", "memoweave.phone-work.aes256.v1", "MWW001",
        384 * 1024, LocalWorkSnapshot.serializer(),
    )

    fun load(): LocalWorkSnapshot? = synchronized(lock) {
        val work = file.read() ?: return@synchronized null
        if (!isCurrent(work)) {
            file.delete()
            return@synchronized null
        }
        work
    }

    internal fun save(
        host: PairedHost,
        requested: List<SourceRef>,
        snapshot: SyncBody.WorkSnapshot,
        queryStartedMs: Long,
    ) = synchronized(lock) {
        val until = snapshotDeadline(snapshot.readable_until, snapshot.as_of, queryStartedMs)
        val work = LocalWorkSnapshot(host.fingerprint, requireNotNull(host.primaryDeviceId),
            PhoneIds.boot(context), requested, until, snapshot)
        require(isCurrent(work))
        val previous = runCatching { load() }.getOrNull()
        require(previous == null || snapshot.memory_seq >= previous.snapshot.memory_seq)
        file.write(work)
        mutableChanges.value++
    }

    internal fun clear() = synchronized(lock) {
        file.delete()
        mutableChanges.value++
    }

    internal fun controlsChanged() = synchronized(lock) {
        // A stale result cannot delay capture controls or purge acknowledgments.
        runCatching { load() }
        mutableChanges.value++
    }

    internal fun verifyCurrentCache(): Boolean = synchronized(lock) {
        file.verifyCurrent(::isCurrent)
    }

    private fun isCurrent(work: LocalWorkSnapshot): Boolean {
        val ledger = ReceiptLedger(context)
        return snapshotPeerCurrent(context, work.hostFingerprint, work.primaryDeviceId, work.bootId, work.snapshot.control) &&
            (work.expiresAtElapsedMs?.let { SystemClock.elapsedRealtime() < it } ?: work.snapshot.tasks.isEmpty()) &&
            work.requested.all { source ->
                PhoneControls.allowsSource(context, source) &&
                    ledger.current(source)?.processedSeq?.let { it <= work.snapshot.memory_seq } == true
            }
    }

    companion object {
        private val lock = Any()
        private val mutableChanges = MutableStateFlow(0L)
        val changes = mutableChanges.asStateFlow()
    }
}
