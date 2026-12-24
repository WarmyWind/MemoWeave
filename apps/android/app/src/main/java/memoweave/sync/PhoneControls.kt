package memoweave.sync

import android.content.Context
import android.os.SystemClock
import kotlinx.serialization.Serializable
import kotlinx.serialization.Transient
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.Json
import memoweave.contracts.*
import memoweave.syncwire.*
import java.time.Instant

internal val INITIAL_CONTROL_VERSION = ControlVersion(Epochs(1, 1), 1)

@Serializable
data class PrimaryControlWatermark(val version: ControlVersion, val snapshotHash: String?)

@Serializable
private data class PrimaryControlBinding(
    val active: String,
    val previous: Map<String, PrimaryControlWatermark>,
)

@Serializable
data class LocalControls(
    val paired:Boolean=false,val version:ControlVersion=INITIAL_CONTROL_VERSION,
    val snapshotHash:String?=null,val desired:DesiredState=DesiredState.PAUSED,
    val bootId:String?=null,val activeUntilElapsedMs:Long?=null,
    val denied:List<SourceRef> = emptyList(),val completedPurges:List<String> = emptyList(),
    val binaryDenied:List<SourceRef> = emptyList(),
    val pendingPurges:List<DevicePurge> = emptyList(),
    val activeUntilEpochMs:Long?=null,
    val persistentGrant:Boolean=false,
    @Transient val primaryDeviceId: String? = null,
    @Transient val previousPrimaries: Map<String, PrimaryControlWatermark> = emptyMap(),
)
data class ClockEstimate(val offsetMs:Long,val uncertaintyMs:Long,val measuredElapsedMs:Long,val bootId:String)

/** Only trusted pinned-channel control messages call apply. Restriction is persisted before stop/cleanup/ACK. */
object PhoneControls {
    private val json=Json {classDiscriminator="kind";encodeDefaults=true;ignoreUnknownKeys=true}
    private const val PERSISTENT_GRANT_CAP_MS = 3650L * 24L * 60L * 60L * 1000L
    private const val PERSISTENT_GRANT_THRESHOLD_MS = 24L * 60L * 60L * 1000L
    private val serial=Any()
    private data class CachedState(val state:LocalControls,val denied:Set<SourceRef>,val binaries:Set<SourceRef>)
    private fun indexed(state:LocalControls)=CachedState(state,state.denied.toHashSet(),(state.denied+state.binaryDenied).toHashSet())
    private val states=java.util.concurrent.ConcurrentHashMap<android.content.SharedPreferences,CachedState>()
    private fun preferences(context:Context)=context.getSharedPreferences("remote-controls",Context.MODE_PRIVATE)
    private const val PRIMARY_BINDING = "primary-binding"
    fun current(context:Context):LocalControls {
        val prefs=preferences(context);states[prefs]?.let {return it.state}
        return synchronized(serial) {
            states[prefs]?.state ?: run {
                val control = prefs.getString("state", null)?.let { json.decodeFromString<LocalControls>(it) } ?: LocalControls()
                val binding = prefs.getString(PRIMARY_BINDING, null)?.let { json.decodeFromString<PrimaryControlBinding>(it) }
                control.copy(primaryDeviceId = binding?.active, previousPrimaries = binding?.previous.orEmpty())
                    .also { states[prefs] = indexed(it) }
            }
        }
    }
    private fun save(context: Context, state: LocalControls, restrictFirst: Boolean = false) {
        val prefs = preferences(context)
        val next = indexed(state)
        if (restrictFirst) states[prefs] = next
        val edit = prefs.edit().putString("state", json.encodeToString(state))
        // Commit the binding and watermarks together while keeping the existing state readable.
        state.primaryDeviceId?.let { primary ->
            edit.putString(PRIMARY_BINDING, json.encodeToString(PrimaryControlBinding(primary, state.previousPrimaries)))
        }
        check(edit.commit())
        states[prefs] = next
    }
    fun markPaired(context:Context)=synchronized(serial) {
        val previous=current(context)
        // Pairing/re-pairing is never a microphone resume action. Preserve all deletion denials.
        save(context,previous.copy(paired=true,desired=DesiredState.PAUSED,activeUntilElapsedMs=null,activeUntilEpochMs=null,persistentGrant=false),true)
        memoweave.capture.CaptureState.notifyControlStateChanged(false)
    }
    internal data class PrimaryBindingTransition(
        val state: LocalControls,
        val persist: Boolean,
        val restrictFirst: Boolean,
        val notifyControlReset: Boolean,
    )

    internal fun transitionPrimaryBinding(
        previous: LocalControls,
        primary: String,
        previousPairedPrimary: String?,
        approvedPairing: Boolean,
    ): PrimaryBindingTransition {
        val active = previous.primaryDeviceId ?: previousPairedPrimary
        if (approvedPairing) {
            // Explicit user-initiated pairing/re-pairing (QR / 6-digit code / full credential):
            // Start a clean control baseline for `primary` so re-pairing to a reinstalled,
            // restored, or reset Desktop sharing the same host_device_id cleanly accepts fresh v1
            // control snapshots, while strictly preserving all deletion denials and completed purges.
            val withoutPrimary = previous.previousPrimaries - primary
            val history = if (active != null && active != primary) {
                withoutPrimary + (active to PrimaryControlWatermark(previous.version, previous.snapshotHash))
            } else {
                withoutPrimary
            }
            return PrimaryBindingTransition(
                state = previous.copy(
                    paired = true,
                    primaryDeviceId = primary,
                    previousPrimaries = history,
                    version = INITIAL_CONTROL_VERSION,
                    snapshotHash = null,
                    desired = DesiredState.PAUSED,
                    bootId = null,
                    activeUntilElapsedMs = null,
                    activeUntilEpochMs = null,
                    persistentGrant = false,
                ),
                persist = true,
                restrictFirst = true,
                notifyControlReset = true,
            )
        }
        // Normal non-pairing sync reconnect: keep strict primary authority & monotonic watermarks.
        if (active == null || active == primary) {
            val needsPersist = previous.primaryDeviceId != primary
            return PrimaryBindingTransition(
                state = if (needsPersist) previous.copy(primaryDeviceId = primary) else previous,
                persist = needsPersist,
                restrictFirst = false,
                notifyControlReset = false,
            )
        }
        throw IllegalArgumentException("Primary device mismatch without approved pairing")
    }

    internal fun bindPrimary(
        context: Context,
        primary: String,
        previousPairedPrimary: String?,
        approvedPairing: Boolean,
    ) = synchronized(serial) {
        val transition = transitionPrimaryBinding(
            previous = current(context),
            primary = primary,
            previousPairedPrimary = previousPairedPrimary,
            approvedPairing = approvedPairing,
        )
        if (transition.persist) {
            save(context, transition.state, transition.restrictFirst)
        }
        if (transition.notifyControlReset) {
            memoweave.capture.CaptureState.notifyControlStateChanged(false)
        }
    }

    internal fun transitionRestoreAfterFailedPairing(
        current: LocalControls,
        previousBeforeAttempt: LocalControls,
    ): LocalControls {
        val mergedCompleted = (previousBeforeAttempt.completedPurges + current.completedPurges).distinct()
        val mergedPending = (previousBeforeAttempt.pendingPurges + current.pendingPurges)
            .distinctBy { it.operation_id }
            .filterNot { it.operation_id in mergedCompleted }
        return previousBeforeAttempt.copy(
            denied = (previousBeforeAttempt.denied + current.denied).distinct(),
            binaryDenied = (previousBeforeAttempt.binaryDenied + current.binaryDenied).distinct(),
            completedPurges = mergedCompleted,
            pendingPurges = mergedPending,
        )
    }

    internal fun restoreAfterFailedPairing(
        context: Context,
        previousBeforeAttempt: LocalControls,
    ) = synchronized(serial) {
        val restored = transitionRestoreAfterFailedPairing(current(context), previousBeforeAttempt)
        val prefs = preferences(context)
        val edit = prefs.edit().putString("state", json.encodeToString(restored))
        val primary = restored.primaryDeviceId
        if (primary != null) {
            edit.putString(PRIMARY_BINDING, json.encodeToString(PrimaryControlBinding(primary, restored.previousPrimaries)))
        } else {
            edit.remove(PRIMARY_BINDING)
        }
        check(edit.commit())
        states[prefs] = indexed(restored)
        memoweave.capture.CaptureState.notifyControlStateChanged(
            evaluateCaptureAllowed(restored, PhoneIds.boot(context), SystemClock.elapsedRealtime()),
        )
    }
    internal fun evaluateCaptureAllowed(
        state: LocalControls,
        currentBootId: String,
        nowElapsedMs: Long,
        nowEpochMs: Long = System.currentTimeMillis(),
    ): Boolean {
        if (!state.paired) return true // Explicit standalone local start; never an automatic startup.
        if (state.snapshotHash == null || state.pendingPurges.isNotEmpty() || state.desired != DesiredState.ACTIVE) {
            return false
        }
        if (state.bootId == currentBootId) {
            return state.activeUntilElapsedMs?.let { nowElapsedMs < it } == true
        }
        // Persistent desktop authorization survives offline phone reboots while away from LAN
        // until explicitly paused or revoked by Desktop.
        return state.persistentGrant && state.activeUntilEpochMs?.let { nowEpochMs < it } == true
    }
    fun captureAllowed(context:Context):Boolean =
        evaluateCaptureAllowed(current(context), PhoneIds.boot(context), SystemClock.elapsedRealtime())
    fun allowsSource(context:Context,source:SourceRef):Boolean {current(context);return source !in requireNotNull(states[preferences(context)]).denied}
    fun allowsBinary(context:Context,source:SourceRef):Boolean {current(context);return source !in requireNotNull(states[preferences(context)]).binaries}
    fun recoverPending(context:Context)=synchronized(serial) {
        var state=current(context)
        val cache=memoweave.cache.AudioCache(context)
        for(operation in state.pendingPurges) {
            cache.purge(operation.sources)
            if(operation.scope==PurgeScope.ALL_ARTIFACTS)ReceiptLedger(context).purge(operation.sources)
            state=state.copy(pendingPurges=state.pendingPurges.filterNot {it.operation_id==operation.operation_id},completedPurges=(state.completedPurges+operation.operation_id).distinct())
            save(context,state,true)
        }
    }
    internal fun resolveObservedState(
        captureOpen: Boolean,
        phase: memoweave.capture.CapturePhase,
        desired: DesiredState?,
    ): ObservedState = when {
        captureOpen -> if (phase == memoweave.capture.CapturePhase.Unavailable) {
            ObservedState.UNAVAILABLE
        } else {
            ObservedState.ACTIVE
        }
        desired == DesiredState.STOPPED || phase == memoweave.capture.CapturePhase.Stopped ->
            ObservedState.STOPPED
        desired == DesiredState.ACTIVE && phase == memoweave.capture.CapturePhase.Unavailable ->
            ObservedState.UNAVAILABLE
        else -> ObservedState.PAUSED
    }

    internal fun isControlUnchangedForCapture(
        previous: LocalControls,
        snapshot: SyncBody.ControlSnapshot,
        canonicalHash: String,
    ): Boolean {
        val incoming = snapshot.control
        if (previous.snapshotHash == canonicalHash) return true
        if (previous.snapshotHash == null) return false
        if (incoming.version <= previous.version.version) return false
        // A desktop policy/version bump (e.g. toggling PC proactive VAD or PC capture) does not
        // alter this phone's capture authorization or deletion epoch when sources & purges match.
        if (incoming.epochs.deletion != previous.version.epochs.deletion) return false
        if (snapshot.purges.isNotEmpty()) return false
        return ManifestCodec.snapshotHash(snapshot.copy(control = previous.version)) == previous.snapshotHash
    }

    internal data class AppliedSnapshotResult(
        val state: LocalControls,
        val ack: SyncBody.ControlApplied,
    )

    internal fun applySnapshot(
        previous: LocalControls,
        snapshot: SyncBody.ControlSnapshot,
        canonicalHash: String,
        clock: ClockEstimate?,
        primary: String?,
        device: String,
        boot: String,
        nowElapsedMs: Long,
        nowEpochMs: Long = System.currentTimeMillis(),
        captureOpen: () -> Boolean,
        capturePhase: () -> memoweave.capture.CapturePhase,
        saveState: (LocalControls, Boolean) -> Unit,
        stopCapture: (Boolean) -> MonotonicStamp?,
        purge: (DevicePurge) -> Unit,
        onControlChanged: (Boolean) -> Unit,
    ): AppliedSnapshotResult {
        val incoming = snapshot.control
        require(primary == previous.primaryDeviceId) { "Control snapshot primary device mismatch" }
        require(
            incoming.version >= previous.version.version &&
                incoming.epochs.policy >= previous.version.epochs.policy &&
                incoming.epochs.deletion >= previous.version.epochs.deletion,
        ) { "Control snapshot version rollback rejected" }
        require(
            incoming.version != previous.version.version ||
                previous.snapshotHash == null ||
                canonicalHash == previous.snapshotHash,
        ) { "Control snapshot hash mismatch for unchanged version" }
        require(snapshot.purges.all { p -> p.sources.all { it.device_id == device } }) {
            "Control snapshot purge targets foreign device"
        }
        val sourceId = "phone-microphone:$device"
        val source = snapshot.sources.singleOrNull { it.source_id == sourceId }
        val expiryEpochMs = if (
            source?.desired == DesiredState.ACTIVE &&
            clock != null &&
            clock.bootId == boot &&
            nowElapsedMs - clock.measuredElapsedMs in 0..60000 &&
            clock.uncertaintyMs in 0..5000
        ) {
            Instant.parse(requireNotNull(source.active_until).utc).toEpochMilli()
        } else {
            null
        }
        val remainingMs = expiryEpochMs?.let {
            it - (nowEpochMs + requireNotNull(clock).offsetMs) - clock.uncertaintyMs
        }
        val deadline = if (remainingMs != null && remainingMs > 0L) {
            nowElapsedMs + minOf(remainingMs, PERSISTENT_GRANT_CAP_MS, Long.MAX_VALUE - nowElapsedMs)
        } else {
            null
        }
        val isPersistentGrant = remainingMs != null && remainingMs > PERSISTENT_GRANT_THRESHOLD_MS
        val allPurges = (previous.pendingPurges + snapshot.purges)
            .distinctBy { it.operation_id }
            .filterNot { it.operation_id in previous.completedPurges }
        val denied = (previous.denied + allPurges.filter { it.scope == PurgeScope.ALL_ARTIFACTS }.flatMap { it.sources }).distinct()
        val binaryDenied = (previous.binaryDenied + allPurges.flatMap { it.sources }).distinct()
        // A newer version or desktop-only policy epoch bump leaves phone capture uninterrupted
        // when this phone's wire sources, purges, and deletion epoch remain identical.
        val sameInputs = isControlUnchangedForCapture(previous, snapshot, canonicalHash)
        val needsStop = !sameInputs || previous.bootId != boot || allPurges.isNotEmpty() ||
            source?.desired != DesiredState.ACTIVE || deadline == null ||
            previous.activeUntilElapsedMs?.let { it <= nowElapsedMs } != false
        var state = previous.copy(
            paired = true,
            version = incoming,
            snapshotHash = canonicalHash,
            desired = if (needsStop) DesiredState.PAUSED else previous.desired,
            activeUntilElapsedMs = if (needsStop) null else previous.activeUntilElapsedMs,
            activeUntilEpochMs = if (needsStop) null else previous.activeUntilEpochMs,
            persistentGrant = if (needsStop) false else previous.persistentGrant,
            bootId = boot,
            denied = denied,
            binaryDenied = binaryDenied,
            pendingPurges = allPurges,
        )
        saveState(state, needsStop)
        val revokedByDesktop = source?.desired != DesiredState.ACTIVE || deadline == null
        val stopped = if (needsStop) stopCapture(revokedByDesktop) else null
        for (operation in allPurges) {
            purge(operation)
            state = state.copy(
                pendingPurges = state.pendingPurges.filterNot { it.operation_id == operation.operation_id },
                completedPurges = (state.completedPurges + operation.operation_id).distinct(),
            )
            saveState(state, false)
        }
        // Reconnect in the same boot must not extend the previous grant's monotonic deadline.
        val boundedDeadline = if (sameInputs && previous.bootId == boot && previous.activeUntilElapsedMs != null && deadline != null) {
            minOf(previous.activeUntilElapsedMs, deadline)
        } else {
            deadline
        }
        val boundedEpoch = if (sameInputs && previous.bootId == boot && previous.activeUntilEpochMs != null && expiryEpochMs != null) {
            minOf(previous.activeUntilEpochMs, expiryEpochMs)
        } else {
            expiryEpochMs
        }
        state = state.copy(
            desired = source?.desired ?: DesiredState.PAUSED,
            activeUntilElapsedMs = boundedDeadline,
            activeUntilEpochMs = if (boundedDeadline != null) boundedEpoch else null,
            persistentGrant = boundedDeadline != null && isPersistentGrant,
        )
        saveState(state, false)
        val allowedNow = evaluateCaptureAllowed(state, boot, nowElapsedMs, nowEpochMs)
        onControlChanged(allowedNow)
        val open = captureOpen()
        val observed = resolveObservedState(open, capturePhase(), source?.desired)
        val stopStamp = if (open) null else stopped ?: MonotonicStamp(boot, device, nowElapsedMs)
        val appliedPurges = snapshot.purges.map { it.operation_id }.filter { it in state.completedPurges }
        val ack = SyncBody.ControlApplied(
            boot,
            incoming,
            listOf(StopPosition(last_source = null, observed = observed, source_id = sourceId, stopped_at = stopStamp)),
            appliedPurges,
        )
        return AppliedSnapshotResult(state, ack)
    }

    fun apply(
        context: Context,
        snapshot: SyncBody.ControlSnapshot,
        canonicalHash: String,
        clock: ClockEstimate?,
        primary: String? = current(context).primaryDeviceId,
        purge: (DevicePurge) -> Unit,
    ): SyncBody.ControlApplied = synchronized(serial) {
        val now = SystemClock.elapsedRealtime()
        applySnapshot(
            previous = current(context),
            snapshot = snapshot,
            canonicalHash = canonicalHash,
            clock = clock,
            primary = primary,
            device = PhoneIds.device(context),
            boot = PhoneIds.boot(context),
            nowElapsedMs = now,
            captureOpen = { memoweave.capture.CaptureState.captureOpen.get() },
            capturePhase = { memoweave.capture.CaptureState.state.value.phase },
            saveState = { state, restrictFirst -> save(context, state, restrictFirst) },
            stopCapture = { revoked -> memoweave.capture.CaptureService.stopFromRemote(context, revoked = revoked) },
            purge = purge,
            onControlChanged = { allowed ->
                // Notify reactive UI and capture state on EVERY ControlSnapshot (both grant AND pause/revoke)
                // so PhoneWorkspace immediately updates the connection indicator between Green and Amber,
                // and Proactive VAD auto-arms when authorization is granted.
                memoweave.capture.CaptureState.notifyControlStateChanged(allowed)
            },
        ).ack
    }
}
