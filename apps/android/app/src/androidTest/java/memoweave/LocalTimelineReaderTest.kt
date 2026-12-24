package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import memoweave.cache.*
import memoweave.capture.*
import memoweave.contracts.*
import memoweave.sync.*
import memoweave.syncwire.*
import memoweave.ui.timeline.LocalTimelineReader
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.time.LocalDate
import java.time.ZoneId
import java.util.UUID

/** 300 explicit time simulations of ONE real public excerpt; not 300 natural
 * recordings. Keystore, cache fsync/readback, Opus and paging are actual. */
@RunWith(AndroidJUnit4::class)
class LocalTimelineReaderTest {
    @Test fun actualEncryptedPagesPreserveDatesReceiptsAndBoundWriterContention() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val base=instrumentation.targetContext
        val root=File(base.cacheDir,"timeline-public-${UUID.randomUUID()}").apply {mkdirs()};val prefix=root.name+"-"
        val scoped=object:ContextWrapper(base){override fun getNoBackupFilesDir()=root;override fun getSharedPreferences(name:String,mode:Int):SharedPreferences=super.getSharedPreferences(prefix+name,mode);override fun getApplicationContext():Context=this}
        val device=PhoneIds.device(scoped);val cache=AudioCache(scoped);val ledger=ReceiptLedger(scoped);val manifests=mutableListOf<CachedAudio>()
        val bytes=instrumentation.context.assets.open("public/public-04.pcm").use {it.readBytes()};val raw=ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN);val pcm=ShortArray(bytes.size/2){raw.short};bytes.fill(0)
        val encoded=try{OpusEncoder(base).encode(pcm)}finally{pcm.fill(0)}
        fun manifest(index:Int)=CachedAudio(id=UUID.randomUUID().toString(),deviceId=device,streamId=UUID.randomUUID().toString(),sequence=1,bootId=PhoneIds.boot(scoped),captureStartUtc=if(index%3==0)"2026-10-31T23:30:00Z" else "2026-11-01T03:00:00Z",originalTimezone="Asia/Shanghai",captureStartElapsedMs=1000,inputStart=0,inputEnd=(bytes.size/2).toLong(),coreStart=0,coreEnd=(bytes.size/2).toLong(),vadSha256=SileroVad.SHA256,audioSha256=AudioCache.sha256(encoded),audioBytes=encoded.size,quality="normal",captureControl=ControlVersion(Epochs(1,1),1))
        try {
            repeat(300){i->val m=cache.save(manifest(i),encoded);manifests.add(m);if(i<2){val wire=ManifestCodec.build(m,encoded);val hash=ManifestCodec.hash(wire);val stored=UUID.randomUUID().toString();ledger.bind(wire.source,hash,wire,m.id);ledger.apply(SourceReceipt(hash,ReceiptKind.StoredOnPrimary(stored),wire.source));if(i==0)ledger.apply(SourceReceipt(hash,ReceiptKind.ProcessedAtMemorySeq(17,stored),wire.source))}}
            val zone=ZoneId.of("Asia/Shanghai");val date=LocalDate.of(2026,11,1);val reader=LocalTimelineReader(scoped);val all=mutableListOf<memoweave.ui.timeline.LocalTimelineRow>();var offset=0
            do{val page=reader.page(date,zone,offset);assertTrue(page.scanned-offset<=100);assertEquals(300,page.totalSnapshotIds);all.addAll(page.rows);offset=page.nextOffset?:-1}while(offset>=0)
            assertEquals(300,all.map {it.source}.distinct().size);assertTrue(all.all {it.occurred!!.atZone(zone).toLocalDate()==date});assertEquals(2,all.count {it.onComputer});assertEquals(1,all.count {it.processed});assertTrue(all.all {it.onPhone})
            assertEquals(100,listOf(0,100,200).sumOf {reader.page(LocalDate.of(2026,10,31),ZoneId.of("UTC"),it).rows.size})
            assertEquals(200,listOf(0,100,200).sumOf {reader.page(date,ZoneId.of("UTC"),it).rows.size})
            val pageMs=mutableListOf<Double>();val writerMs=mutableListOf<Double>()
            repeat(6){i->val writer=Thread {val begin=SystemClock.elapsedRealtimeNanos();cache.save(manifest(300+i),encoded);synchronized(writerMs){writerMs.add((SystemClock.elapsedRealtimeNanos()-begin)/1e6)}};writer.start();val begin=SystemClock.elapsedRealtimeNanos();val page=reader.page(date,zone);pageMs.add((SystemClock.elapsedRealtimeNanos()-begin)/1e6);assertTrue(page.rows.size<=102);writer.join(10000);assertFalse(writer.isAlive)}
            val p95=pageMs.sorted()[5];val maxWriter=writerMs.max();assertTrue("page100 p95=$p95 ms",p95<2500);assertTrue("writer contention=$maxWriter ms",maxWriter<2500)
            assertEquals(6,writerMs.size)
            val victim=manifests[0];val source=SourceRef(victim.deviceId,victim.sequence,victim.streamId);assertEquals(1,cache.purge(listOf(source)));val after=LocalTimelineReader(scoped);val pages=(0..3).flatMap {page->after.page(date,zone,page*100).rows};val receiptOnly=pages.first {it.source==source};assertFalse(receiptOnly.onPhone);assertTrue(receiptOnly.onComputer&&receiptOnly.processed)
            instrumentation.addResults(android.os.Bundle().apply {putString("timeline_metrics","AND_TIMELINE actual_keystore=true actual_public_opus=true simulated_copies=300 snapshot_page=100 page_ms=$pageMs concurrent_writer_ms=$writerMs receipt_states=stored2_processed1 evicted_original_keeps_receipt=true original_time_not_file_mtime=true")})
        }finally{encoded.fill(0);for(name in listOf("sync-receipts","device-identity","remote-controls"))scoped.getSharedPreferences(name,Context.MODE_PRIVATE).edit().clear().commit();check(root.parentFile==base.cacheDir&&root.name.startsWith("timeline-public-"));root.deleteRecursively()}
    }
}
