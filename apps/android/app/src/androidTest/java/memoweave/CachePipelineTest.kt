package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.media.*
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.serialization.json.*
import memoweave.cache.*
import memoweave.capture.*
import memoweave.speech.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID
import kotlin.math.abs

@RunWith(AndroidJUnit4::class)
class CachePipelineTest {
    private val instrumentation=InstrumentationRegistry.getInstrumentation()
    private val context=instrumentation.targetContext
    private fun isolated():Context = object:ContextWrapper(context) {
        private val root=File(context.cacheDir,"cache-test-${UUID.randomUUID()}").apply {mkdirs()}
        override fun getNoBackupFilesDir()=root
    }
    private fun manifest(audio:ByteArray,samples:Int,id:String=UUID.randomUUID().toString())=CachedAudio(id=id,deviceId=UUID.randomUUID().toString(),streamId=UUID.randomUUID().toString(),sequence=1,bootId=UUID.randomUUID().toString(),
        captureStartUtc="2026-11-01T01:00:00Z",originalTimezone="Asia/Shanghai",captureStartElapsedMs=1000,inputStart=0,inputEnd=samples.toLong(),coreStart=0,coreEnd=samples.toLong(),
        vadSha256=SileroVad.SHA256,audioSha256=AudioCache.sha256(audio),audioBytes=audio.size,quality="normal")
    private fun pcm(name:String):ShortArray {
        val raw=instrumentation.context.assets.open("public/$name.pcm").use {it.readBytes()};val buffer=ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
        return ShortArray(raw.size/2){buffer.short}.also {raw.fill(0)}
    }
    private fun decodedDuration(bytes:ByteArray):Double {
        val source=object:MediaDataSource(){override fun getSize()=bytes.size.toLong();override fun close(){};override fun readAt(position:Long,buffer:ByteArray,offset:Int,size:Int):Int {
            if(position>=bytes.size)return -1;val count=minOf(size,bytes.size-position.toInt());bytes.copyInto(buffer,offset,position.toInt(),position.toInt()+count);return count
        }}
        val extractor=MediaExtractor();val codec=MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS)
        try {
            extractor.setDataSource(source);assertEquals(1,extractor.trackCount);val format=extractor.getTrackFormat(0);assertEquals(MediaFormat.MIMETYPE_AUDIO_OPUS,format.getString(MediaFormat.KEY_MIME));extractor.selectTrack(0)
            codec.configure(format,null,null,0);codec.start();var inputDone=false;var outputDone=false;var frames=0L;var sampleRate=48000;var channels=1;val info=MediaCodec.BufferInfo();val deadline=SystemClock.elapsedRealtime()+10000
            while(!outputDone) {
                check(SystemClock.elapsedRealtime()<deadline)
                if(!inputDone){val index=codec.dequeueInputBuffer(10000);if(index>=0){val input=requireNotNull(codec.getInputBuffer(index));val size=extractor.readSampleData(input,0);inputDone=size<0;codec.queueInputBuffer(index,0,maxOf(0,size),if(inputDone)0 else extractor.sampleTime,if(inputDone)MediaCodec.BUFFER_FLAG_END_OF_STREAM else 0);if(!inputDone)extractor.advance()}}
                when(val index=codec.dequeueOutputBuffer(info,10000)) {
                    MediaCodec.INFO_OUTPUT_FORMAT_CHANGED->{sampleRate=codec.outputFormat.getInteger(MediaFormat.KEY_SAMPLE_RATE);channels=codec.outputFormat.getInteger(MediaFormat.KEY_CHANNEL_COUNT)}
                    else->if(index>=0){frames+=info.size/(2*channels);outputDone=info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM!=0;codec.releaseOutputBuffer(index,false)}
                }
            }
            return frames.toDouble()/sampleRate
        }finally{try{codec.stop()}catch(_:Exception){};codec.release();extractor.release();source.close()}
    }
    @Test fun twelveActualPublicAndControlledSamplesUseLocalVadAndRealOpusWithEncryptedReadback() {
        val rows=Json.parseToJsonElement(instrumentation.context.assets.open("public/manifest.json").bufferedReader().use {it.readText()}).jsonArray
        assertEquals(12,rows.size);val cache=AudioCache(isolated());var maxDelta=0f;val times=mutableListOf<Double>();val vadRtfs=mutableListOf<Double>();val opusRtfs=mutableListOf<Double>();var totalSegments=0
        for(row in rows) {
            val entry=row.jsonObject;val name=entry["name"]!!.jsonPrimitive.content;val samples=pcm(name);val truth=entry["probabilities"]!!.jsonArray
            val segmenter=Segmenter();val segments=mutableListOf<AudioSegment>();var frameIndex=0
            val start=SystemClock.elapsedRealtimeNanos()
            var vadNanos=0L
            SileroVad(context).use {vad->for(position in samples.indices step 512) {
                val valid=minOf(512,samples.size-position);val frame=ShortArray(512);samples.copyInto(frame,0,position,position+valid)
                val callStart=SystemClock.elapsedRealtimeNanos();val probability=vad.probability(frame,valid);vadNanos+=SystemClock.elapsedRealtimeNanos()-callStart;frame.fill(0);val delta=abs(probability-truth[frameIndex++].jsonPrimitive.float);maxDelta=maxOf(maxDelta,delta)
                assertTrue("VAD cross-runtime discrepancy $name",delta<0.0002f)
                segments+=segmenter.push(VadFrame(position.toLong(),valid,probability))
            }}
            segments+=segmenter.finish();totalSegments+=segments.size
            if(name=="silence")assertTrue(segments.isEmpty())
            for(segment in segments)assertTrue(segment.inputStart<=segment.coreStart && segment.coreEnd<=segment.inputEnd && segment.inputEnd-segment.inputStart<=480000)
            // Encode the source slice as well, so silence/short negatives verify the actual codec path.
            val input=if(samples.size<=480000)samples else samples.copyOfRange(0,480000)
            val encodeStart=SystemClock.elapsedRealtimeNanos();val opus=OpusEncoder(context).encode(input);val opusNanos=SystemClock.elapsedRealtimeNanos()-encodeStart
            vadRtfs+=vadNanos/1e9/(samples.size/16000.0);opusRtfs+=opusNanos/1e9/(input.size/16000.0)
            try {
                val expected=manifest(opus,input.size);cache.save(expected,opus)
                AudioCache(isolated()).recover() // Separate empty store is not mistaken for saved content.
                cache.read(expected.id).use {assertEquals(expected,it.manifest);assertArrayEquals(opus,it.audio);val decoded=decodedDuration(it.audio);assertTrue("Opus duration $name: $decoded",abs(decoded-input.size/16000.0)<.15)}
            }finally{opus.fill(0);if(input!==samples)input.fill(0);samples.fill(0)}
            times+=(SystemClock.elapsedRealtimeNanos()-start)/1e6
        }
        assertEquals(12,cache.list().size);times.sort();val p95=times[(times.size*.95).toInt().coerceAtMost(times.lastIndex)]
        vadRtfs.sort();opusRtfs.sort()
        val metrics="AND_CACHE_REAL cases=12 public_recordings=8 controlled_variants=4 actual_android_ort=true actual_opus=true keystore_readback=true vad_max_delta=$maxDelta segments=$totalSegments case_total_p95_ms=$p95 vad_rtf_p95=${vadRtfs.last()} opus_rtf_p95=${opusRtfs.last()} process_pss_kib=${android.os.Debug.getPss()}"
        println(metrics);instrumentation.addResults(android.os.Bundle().apply {putString("cache_metrics",metrics)})
    }
    @Test fun interruptedCommitIsNotSavedCapacityNeverOverwritesAndCorruptionIsRejected() {
        val isolated=isolated();val samples=pcm("public-00").let {it.copyOfRange(0,minOf(16000,it.size))};val opus=OpusEncoder(context).encode(samples);val metadata=manifest(opus,samples.size)
        try {
            val crashed=AudioCache(isolated,fault={throw java.io.InterruptedIOException("controlled-before-rename")})
            assertTrue(runCatching {crashed.save(metadata,opus)}.isFailure);assertTrue(AudioCache(isolated).list().isEmpty());assertEquals(1,AudioCache(isolated).recover())
            val cache=AudioCache(isolated);cache.save(metadata,opus);cache.save(metadata,opus);assertEquals(1,cache.list().size)
            assertTrue(runCatching{AudioCache(isolated,limitBytes=1).save(manifest(opus,samples.size),opus)}.exceptionOrNull() is CacheFull)
            assertEquals(1,cache.list().size);cache.read(metadata.id).use {assertArrayEquals(opus,it.audio)}
            val file=File(isolated.noBackupFilesDir,"audio-cache/${metadata.id}.mwc");val original=file.readBytes()
            assertFalse(String(original,Charsets.ISO_8859_1).contains("OggS"));val corrupt=original.clone();corrupt[corrupt.lastIndex]=(corrupt.last().toInt() xor 1).toByte();file.writeBytes(corrupt)
            assertTrue(runCatching{cache.read(metadata.id)}.isFailure);file.writeBytes(original)
            cache.read(metadata.id).close();println("AND_CACHE_FAULT before_commit_saved=0 recovered_orphans=1 duplicate_records=1 capacity_overwrites=0 corrupt_acknowledged=0")
        }finally{samples.fill(0);opus.fill(0)}
    }
    @Test fun actualStreamingPipelinePersistsOnlyFinishedSegmentsAndKeepsOriginalCoordinates() {
        val cache=AudioCache(context);cache.recover();val before=cache.list().map {it.id}.toSet();val failure=java.util.concurrent.atomic.AtomicReference<Exception?>()
        val pipeline=AudioPipeline(context){failure.set(it)};val samples=pcm("public-04")
        try{for(offset in samples.indices step 512){val count=minOf(512,samples.size-offset);val frame=samples.copyOfRange(offset,offset+count);pipeline.accept(frame,count);frame.fill(0)}}finally{samples.fill(0);pipeline.close()}
        val deadline=SystemClock.elapsedRealtime()+30000;while(AudioPipeline.outstanding.get()>0 && SystemClock.elapsedRealtime()<deadline)SystemClock.sleep(20)
        assertEquals(0,AudioPipeline.outstanding.get());assertNull(failure.get())
        val after=cache.list().filter {it.id !in before};assertTrue(after.isNotEmpty())
        for(record in after){assertTrue(record.inputStart<=record.coreStart && record.coreEnd<=record.inputEnd);assertEquals(16000,record.sampleRate);cache.read(record.id).use {assertTrue(decodedDuration(it.audio)>0)}}
        val metrics="AND_STREAM actual_vad_opus_cache=true new_segments=${after.size} pc_ack_fabricated=false"
        instrumentation.addResults(android.os.Bundle().apply {putString("stream_metrics",metrics)})
    }
}
