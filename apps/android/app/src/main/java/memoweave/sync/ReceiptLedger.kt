package memoweave.sync

import android.content.Context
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
    if (boundPrimary == newPrimary && !hostFingerprintChanged) {
        return ReceiptRebindDecision(
            shouldRebind = false,
            resetReceipts = false,
            formerOwnerKey = null,
        )
    }
    val former = boundPrimary ?: previousPairedPrimary
    val primaryChanged = former != newPrimary
    val resetReceipts = primaryChanged || hostFingerprintChanged
    val formerOwnerKey = when {
        hostFingerprintChanged && (former == null || former == newPrimary) ->
            "$newPrimary:$previousHostFingerprint"
        primaryChanged -> former
        else -> null
    }
    return ReceiptRebindDecision(
        shouldRebind = true,
        resetReceipts = resetReceipts,
        formerOwnerKey = formerOwnerKey,
    )
}

/** Authenticated transport is necessary; only source+manifest+receipt-bound acknowledgments advance the view. */
class ReceiptLedger(private val context:Context) {
    private val prefs=context.getSharedPreferences("sync-receipts",Context.MODE_PRIVATE)
    private val json=Json {classDiscriminator="kind"}
    private fun key(source:SourceRef)="${source.device_id}:${source.stream_id}:${source.sequence}"
    @Synchronized fun current(source:SourceRef):ReceiptRow?=prefs.getString(key(source),null)?.let {json.decodeFromString(it)}
    @Synchronized fun bind(source:SourceRef,manifestHash:String,manifest:SourceManifest?=null,localId:String?=null) {
        require(source.device_id==PhoneIds.device(context) && Regex("[a-f0-9]{64}").matches(manifestHash))
        val old=current(source);require(old==null || old.manifestHash==manifestHash)
        require(PhoneControls.allowsSource(context,source))
        if(manifest!=null)require(manifest.source==source && ManifestCodec.hash(manifest)==manifestHash)
        val next=old?.copy(manifest=manifest?:old.manifest,localId=localId?:old.localId)?:ReceiptRow(source,manifestHash,manifest=manifest,localId=localId)
        check(prefs.edit().putString(key(source),json.encodeToString(next)).commit())
        refresh()
    }
    @Synchronized fun apply(receipt:SourceReceipt) {
        require(PhoneControls.allowsSource(context,receipt.source))
        val previous=requireNotNull(current(receipt.source));require(previous.manifestHash==receipt.manifest_sha256)
        val next=when(val ack=receipt.receipt) {
            ReceiptKind.SavedOnPhone -> previous // Remote peer cannot grant this local durable state.
            is ReceiptKind.StoredOnPrimary -> {require(previous.storageReceipt==null || previous.storageReceipt==ack.storage_receipt);previous.copy(storageReceipt=ack.storage_receipt)}
            is ReceiptKind.ProcessedAtMemorySeq -> {require(previous.storageReceipt==ack.storage_receipt);require(ack.memory_seq>0);previous.copy(processedSeq=maxOf(previous.processedSeq?:0,ack.memory_seq))}
        }
        check(prefs.edit().putString(key(next.source),json.encodeToString(next)).commit());refresh()
        if (receipt.receipt is ReceiptKind.ProcessedAtMemorySeq) {
            runCatching {
                memoweave.capture.OfflineDraftRepository.get(context).supersedeFromDesktopTranscripts(
                    processedClipIds = setOfNotNull(next.localId),
                    processedSourceIds = setOf(key(next.source)),
                )
            }
        }
    }
    @Synchronized fun purge(sources:List<SourceRef>) {val edit=prefs.edit();sources.forEach {edit.remove(key(it))};check(edit.commit());refresh()}
    @Synchronized fun refresh() {
        val rows=rows()
        val foreign=foreignLocalIds()
        val pendingUploads=rows.count { row ->
            row.localId !in foreign &&
                row.storageReceipt == null &&
                row.manifest != null &&
                PhoneControls.allowsBinary(context, row.source)
        }
        CaptureState.update {
            it.copy(
                storedOnPrimary=rows.count { row -> row.storageReceipt!=null },
                processedOnPrimary=rows.count { row -> row.processedSeq!=null },
                pendingAudioUploads=pendingUploads,
                receiptRevision=it.receiptRevision+1L,
            )
        }
    }
    private fun readRows(): List<ReceiptRow> = prefs.all.entries
        .filter { it.key != PRIMARY }
        .mapNotNull { it.value as? String }
        .map { json.decodeFromString<ReceiptRow>(it) }

    @Synchronized internal fun bindPrimary(
        primary: String,
        previousPairedPrimary: String?,
        presentClips: () -> Collection<String>,
        previousHostFingerprint: String? = null,
        newHostFingerprint: String? = null,
        approvedPairing: Boolean = false,
    ) {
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
        refresh()
    }

    private fun clipOrigins(): Map<String, String> = prefs.getStringSet(CLIP_ORIGINS, emptySet()).orEmpty()
        .associate { entry -> entry.substringBefore(':') to entry.substringAfter(':') }

    @Synchronized internal fun foreignLocalIds(): Set<String> {
        val primary = prefs.getStringSet(PRIMARY, null)?.singleOrNull()
        return clipOrigins().filterValues { it != primary }.keys
    }

    @Synchronized fun rows():List<ReceiptRow> = readRows().filter { PhoneControls.allowsSource(context,it.source) }
    @Synchronized fun pending(): Boolean {
        val foreign = foreignLocalIds()
        return rows().any { row ->
            row.localId !in foreign && row.processedSeq == null && row.manifest != null &&
                (row.storageReceipt != null || PhoneControls.allowsBinary(context, row.source))
        }
    }

    private companion object {
        const val PRIMARY = "primary-device"
        const val CLIP_ORIGINS = "clip-origins"
    }
}
