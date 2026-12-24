package memoweave.sync

import android.content.Context
import android.content.SharedPreferences
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.Json
import memoweave.capture.CaptureState
import memoweave.contracts.SourceRef
import memoweave.syncwire.*

@Serializable
data class ReceiptRow(val source:SourceRef,val manifestHash:String,val storageReceipt:String?=null,val processedSeq:Long?=null,val manifest:SourceManifest?=null,val localId:String?=null)

internal data class ReceiptRebindDecision(
    val shouldRebind: Boolean,
    val resetReceipts: Boolean,
    val formerOwnerKey: String?,
)

internal fun decideReceiptRebind(
    boundPrimary: String?,
    newPrimary: String,
    previousPairedPrimary: String?,
    previousHostFingerprint: String?,
    newHostFingerprint: String?,
    approvedPairing: Boolean,
): ReceiptRebindDecision {
    val hostFingerprintChanged = approvedPairing &&
        !previousHostFingerprint.isNullOrBlank() &&
        !newHostFingerprint.isNullOrBlank() &&
        previousHostFingerprint != newHostFingerprint
    val former = boundPrimary ?: previousPairedPrimary
    if (!approvedPairing && boundPrimary == newPrimary) {
        return ReceiptRebindDecision(
            shouldRebind = false,
            resetReceipts = false,
            formerOwnerKey = null,
        )
    }
    val primaryChanged = former != newPrimary
    val resetReceipts = approvedPairing || primaryChanged
    val formerOwnerKey = when {
        hostFingerprintChanged && (former == null || former == newPrimary) ->
            "$newPrimary:$previousHostFingerprint"
        primaryChanged -> former
        approvedPairing && former == newPrimary ->
            "$newPrimary:prev-gen"
        else -> null
    }
    return ReceiptRebindDecision(
        shouldRebind = true,
        resetReceipts = resetReceipts,
        formerOwnerKey = formerOwnerKey,
    )
}

/** Authenticated transport is necessary; only source+manifest+receipt-bound acknowledgments advance the view. */
class ReceiptLedger internal constructor(
    private val prefs: SharedPreferences,
    private val deviceIdProvider: () -> String,
    private val allowsSourceCheck: (SourceRef) -> Boolean,
    private val allowsBinaryCheck: (SourceRef) -> Boolean,
    private val warmControls: () -> Unit,
    private val onProcessedSupersede: (localId: String?, sourceKey: String) -> Unit,
) {
    constructor(context: Context) : this(
        prefs = context.getSharedPreferences("sync-receipts", Context.MODE_PRIVATE),
        deviceIdProvider = { PhoneIds.device(context) },
        allowsSourceCheck = { source -> PhoneControls.allowsSource(context, source) },
        allowsBinaryCheck = { source -> PhoneControls.allowsBinary(context, source) },
        warmControls = { PhoneControls.current(context) },
        onProcessedSupersede = { localId, sourceKey ->
            try {
                memoweave.capture.OfflineDraftRepository.get(context).supersedeFromDesktopTranscripts(
                    processedClipIds = setOfNotNull(localId),
                    processedSourceIds = setOf(sourceKey),
                )
            } catch (_: Throwable) {
            }
        },
    )

    private val json = Json { classDiscriminator = "kind" }
    private fun key(source: SourceRef) = "${source.device_id}:${source.stream_id}:${source.sequence}"

    private fun currentLocked(source: SourceRef): ReceiptRow? =
        prefs.getString(key(source), null)?.let { json.decodeFromString(it) }

    fun current(source: SourceRef): ReceiptRow? = synchronized(lock) {
        currentLocked(source)
    }

    fun bind(source: SourceRef, manifestHash: String, manifest: SourceManifest? = null, localId: String? = null) {
        warmControls()
        synchronized(lock) {
            require(source.device_id == deviceIdProvider() && Regex("[a-f0-9]{64}").matches(manifestHash))
            val old = currentLocked(source)
            require(old == null || old.manifestHash == manifestHash)
            require(allowsSourceCheck(source))
            if (manifest != null) require(manifest.source == source && ManifestCodec.hash(manifest) == manifestHash)
            val next = old?.copy(manifest = manifest ?: old.manifest, localId = localId ?: old.localId)
                ?: ReceiptRow(source, manifestHash, manifest = manifest, localId = localId)
            check(prefs.edit().putString(key(source), json.encodeToString(next)).commit())
            refreshLocked()
        }
    }

    fun apply(receipt: SourceReceipt) {
        warmControls()
        val superseded: Pair<String?, String>? = synchronized(lock) {
            require(allowsSourceCheck(receipt.source))
            val previous = requireNotNull(currentLocked(receipt.source))
            require(previous.manifestHash == receipt.manifest_sha256)
            val next = when (val ack = receipt.receipt) {
                ReceiptKind.SavedOnPhone -> previous // Remote peer cannot grant this local durable state.
                is ReceiptKind.StoredOnPrimary -> {
                    require(previous.storageReceipt == null || previous.storageReceipt == ack.storage_receipt)
                    previous.copy(storageReceipt = ack.storage_receipt)
                }
                is ReceiptKind.ProcessedAtMemorySeq -> {
                    require(previous.storageReceipt == ack.storage_receipt)
                    require(ack.memory_seq > 0)
                    previous.copy(processedSeq = maxOf(previous.processedSeq ?: 0, ack.memory_seq))
                }
            }
            check(prefs.edit().putString(key(next.source), json.encodeToString(next)).commit())
            refreshLocked()
            if (receipt.receipt is ReceiptKind.ProcessedAtMemorySeq) {
                next.localId to key(next.source)
            } else {
                null
            }
        }
        superseded?.let { (localId, sourceKey) ->
            onProcessedSupersede(localId, sourceKey)
        }
    }

    fun purge(sources: List<SourceRef>) {
        warmControls()
        synchronized(lock) {
            val edit = prefs.edit()
            sources.forEach { edit.remove(key(it)) }
            check(edit.commit())
            refreshLocked()
        }
    }

    private fun refreshLocked() {
        val rows = rowsLocked()
        val foreign = foreignLocalIdsLocked()
        val pendingUploads = rows.count { row ->
            row.localId !in foreign &&
                row.storageReceipt == null &&
                row.manifest != null &&
                allowsBinaryCheck(row.source)
        }
        CaptureState.update {
            it.copy(
                storedOnPrimary = rows.count { row -> row.storageReceipt != null },
                processedOnPrimary = rows.count { row -> row.processedSeq != null },
                pendingAudioUploads = pendingUploads,
                receiptRevision = it.receiptRevision + 1L,
            )
        }
    }

    fun refresh() {
        warmControls()
        synchronized(lock) {
            refreshLocked()
        }
    }

    private fun readRows(): List<ReceiptRow> = prefs.all.entries
        .filter { it.key != PRIMARY && it.key != CLIP_ORIGINS }
        .mapNotNull { it.value as? String }
        .map { json.decodeFromString<ReceiptRow>(it) }

    internal fun bindPrimary(
        primary: String,
        previousPairedPrimary: String?,
        presentClips: () -> Collection<String>,
    ) = bindPrimary(
        primary = primary,
        previousPairedPrimary = previousPairedPrimary,
        presentClips = presentClips,
        previousHostFingerprint = null,
        newHostFingerprint = null,
        approvedPairing = false,
    )

    internal fun bindPrimary(
        primary: String,
        previousPairedPrimary: String?,
        presentClips: () -> Collection<String>,
        previousHostFingerprint: String? = null,
        newHostFingerprint: String? = null,
        approvedPairing: Boolean = false,
    ) {
        warmControls()
        synchronized(lock) {
            // Older readers decode only String values in this preferences file.
            val bound = prefs.getStringSet(PRIMARY, null)?.singleOrNull()
            val decision = decideReceiptRebind(
                boundPrimary = bound,
                newPrimary = primary,
                previousPairedPrimary = previousPairedPrimary,
                previousHostFingerprint = previousHostFingerprint,
                newHostFingerprint = newHostFingerprint,
                approvedPairing = approvedPairing,
            )
            if (!decision.shouldRebind) return
            val edit = prefs.edit().putStringSet(PRIMARY, setOf(primary))
            if (decision.resetReceipts) {
                decision.formerOwnerKey?.let { ownerKey ->
                    val present = presentClips().toSet()
                    val origins = clipOrigins().filterKeys { it in present }.toMutableMap()
                    for (id in present) origins.putIfAbsent(id, ownerKey)
                    edit.putStringSet(CLIP_ORIGINS, origins.map { (id, owner) -> "$id:$owner" }.toSet())
                }
                for (row in readRows()) {
                    if (row.storageReceipt != null || row.processedSeq != null) {
                        val local = row.copy(storageReceipt = null, processedSeq = null)
                        edit.putString(key(row.source), json.encodeToString(local))
                    }
                }
            }
            check(edit.commit())
            refreshLocked()
        }
    }

    private fun clipOrigins(): Map<String, String> = prefs.getStringSet(CLIP_ORIGINS, emptySet()).orEmpty()
        .associate { entry -> entry.substringBefore(':') to entry.substringAfter(':') }

    private fun foreignLocalIdsLocked(): Set<String> {
        val primary = prefs.getStringSet(PRIMARY, null)?.singleOrNull()
        return clipOrigins().filterValues { it != primary }.keys
    }

    internal data class Snapshot(
        val primary: Set<String>?,
        val clipOrigins: Set<String>?,
        val rows: Map<String, String>,
    )

    internal fun snapshot(): Snapshot = synchronized(lock) {
        val primary = prefs.getStringSet(PRIMARY, null)?.toSet()
        val clipOrigins = prefs.getStringSet(CLIP_ORIGINS, null)?.toSet()
        val rows = prefs.all.entries
            .filter { it.key != PRIMARY && it.key != CLIP_ORIGINS }
            .mapNotNull { (key, value) -> (value as? String)?.let { key to it } }
            .toMap()
        Snapshot(
            primary = primary,
            clipOrigins = clipOrigins,
            rows = rows,
        )
    }

    internal fun restore(snapshot: Snapshot) {
        warmControls()
        synchronized(lock) {
            val edit = prefs.edit().clear()
            snapshot.primary?.let { edit.putStringSet(PRIMARY, it.toSet()) }
            snapshot.clipOrigins?.let { edit.putStringSet(CLIP_ORIGINS, it.toSet()) }
            for ((key, value) in snapshot.rows) {
                edit.putString(key, value)
            }
            check(edit.commit())
            refreshLocked()
        }
    }

    internal fun foreignLocalIds(): Set<String> = synchronized(lock) {
        foreignLocalIdsLocked()
    }

    private fun rowsLocked(): List<ReceiptRow> = readRows().filter { allowsSourceCheck(it.source) }

    fun rows(): List<ReceiptRow> {
        warmControls()
        return synchronized(lock) {
            rowsLocked()
        }
    }

    fun pending(): Boolean {
        warmControls()
        return synchronized(lock) {
            val foreign = foreignLocalIdsLocked()
            rowsLocked().any { row ->
                row.localId !in foreign && row.processedSeq == null && row.manifest != null &&
                    (row.storageReceipt != null || allowsBinaryCheck(row.source))
            }
        }
    }

    private companion object {
        val lock = Any()
        const val PRIMARY = "primary-device"
        const val CLIP_ORIGINS = "clip-origins"
    }
}
