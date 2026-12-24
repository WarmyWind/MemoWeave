package memoweave.ui.timeline

import android.content.Context
import memoweave.cache.AudioCache
import memoweave.contracts.*
import memoweave.sync.*
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

data class LocalTimelineRow(val source:SourceRef,val occurred:Instant?,val durationMs:Long?,val onPhone:Boolean,val onComputer:Boolean,val processed:Boolean,val isForeign:Boolean=false,val localId:String?=null)
data class LocalTimelinePage(val rows:List<LocalTimelineRow>,val scanned:Int,val totalSnapshotIds:Int,val nextOffset:Int?,val unreadable:Int)
class LocalTimelineReader(private val context:Context) {
    private val cache=AudioCache(context)
    private val ids=cache.timelineSnapshotIds()
    fun page(date:LocalDate,zone:ZoneId,offset:Int=0,limit:Int=100):LocalTimelinePage {
        require(offset in 0..ids.size&&limit in 1..100)
        val ledger=ReceiptLedger(context)
        val receipts=ledger.rows().associateBy {it.source}
        val foreign=ledger.foreignLocalIds()
        val rows=linkedMapOf<SourceRef,LocalTimelineRow>();var unreadable=0
        // Release the cache lock between objects; UI reads never hold the
        // single cache writer behind an entire day/library decryption.
        for(id in ids.drop(offset).take(limit)) {
            try {cache.read(id).use {payload->val m=payload.manifest;val source=SourceRef(m.deviceId,m.sequence,m.streamId);val receipt=receipts[source];val occurred=Instant.parse(m.captureStartUtc).plusNanos(m.coreStart*62500);if(occurred.atZone(zone).toLocalDate()==date)rows[source]=LocalTimelineRow(source,occurred,(m.coreEnd-m.coreStart)*1000/16000,true,receipt?.storageReceipt!=null,receipt?.processedSeq!=null,id in foreign,localId=m.id)}}
            catch(_:java.io.FileNotFoundException){}catch(_:SecurityException){}catch(_:Exception){unreadable++}
        }
        // Metadata receipts remain meaningful when the original is no longer
        // on this phone. No summary/transcript is invented from an ACK.
        if(offset==0)for(receipt in receipts.values) {
            if(receipt.storageReceipt==null||receipt.source in rows)continue
            val manifest=receipt.manifest?:continue
            val occurrence=when(val time=manifest.time.occurred){is OccurrenceTime.Known->Instant.parse(time.at.utc);is OccurrenceTime.Interval->Instant.parse(time.range.start.utc);is OccurrenceTime.Unknown->null}
            if(occurrence?.atZone(zone)?.toLocalDate()!=date)continue
            if(receipt.localId!=null&&receipt.localId in ids&&PhoneControls.allowsBinary(context,receipt.source))continue
            val layout=manifest.audio_layout
            rows[receipt.source]=LocalTimelineRow(receipt.source,occurrence,layout?.let {(it.core_end-it.core_start)*1000/it.sample_rate},false,true,receipt.processedSeq!=null,localId=receipt.localId)
        }
        val end=minOf(offset+limit,ids.size)
        return LocalTimelinePage(rows.values.sortedByDescending {it.occurred},end,ids.size,if(end<ids.size)end else null,unreadable)
    }

    fun recordedDates(zone: ZoneId): Set<LocalDate> {
        val dates = linkedSetOf<LocalDate>()
        for (id in ids.take(200)) {
            try {
                cache.read(id).use { payload ->
                    val m = payload.manifest
                    val source = SourceRef(m.deviceId, m.sequence, m.streamId)
                    if (PhoneControls.allowsSource(context, source)) {
                        val occurred = Instant.parse(m.captureStartUtc).plusNanos(m.coreStart * 62500)
                        dates.add(occurred.atZone(zone).toLocalDate())
                    }
                }
            } catch (_: Exception) {
            }
        }
        return dates
    }
}
