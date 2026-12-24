package memoweave

import android.os.Bundle
import android.os.Process
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import memoweave.cache.*
import memoweave.capture.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

/** Deliberately terminates only the test application's process after recording a noncontent marker. */
@RunWith(AndroidJUnit4::class)
class CacheCrashTest {
    @Test fun killAtActualCodecOrPreCommitBoundary() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val context=instrumentation.targetContext
        val stage=requireNotNull(InstrumentationRegistry.getArguments().getString("fault-stage"));require(stage in setOf("encoding","before_manifest_commit"))
        val cache=AudioCache(context);cache.recover();val count=cache.committedCount();val pid=Process.myPid()
        val id=UUID.randomUUID().toString()
        val marker=buildJsonObject{put("stage",stage);put("before_count",count);put("pid",pid);put("id",id)}.toString().toByteArray()
        fun kill(point:String) {if(point==stage){FileOutputStream(File(context.noBackupFilesDir,"cache-crash-marker.json")).use {it.write(marker);it.fd.sync()};Process.killProcess(pid);Thread.sleep(10000);error("process was not terminated")}}
        val raw=instrumentation.context.assets.open("public/public-04.pcm").use {it.readBytes()};val buffer=ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
        val samples=ShortArray(raw.size/2){buffer.short};raw.fill(0)
        val audio=OpusEncoder(context,::kill).encode(samples)
        val metadata=CachedAudio(id=id,deviceId=UUID.randomUUID().toString(),streamId=UUID.randomUUID().toString(),sequence=1,bootId=UUID.randomUUID().toString(),captureStartUtc="2026-11-01T01:00:00Z",originalTimezone="Asia/Shanghai",captureStartElapsedMs=1000,inputStart=0,inputEnd=samples.size.toLong(),coreStart=0,coreEnd=samples.size.toLong(),vadSha256=SileroVad.SHA256,audioSha256=AudioCache.sha256(audio),audioBytes=audio.size,quality="normal")
        AudioCache(context,fault=::kill).save(metadata,audio)
        error("fault boundary was not reached")
    }
}
@RunWith(AndroidJUnit4::class)
class CacheCrashRecoveryTest {
    @Test fun differentProcessRecoversWithoutAcknowledgingUncommittedAudio() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val context=instrumentation.targetContext
        val file=File(context.noBackupFilesDir,"cache-crash-marker.json");val marker=Json.parseToJsonElement(file.readText()).jsonObject
        assertNotEquals(marker["pid"]!!.jsonPrimitive.int,Process.myPid())
        val cache=AudioCache(context);val orphans=cache.recover();assertEquals(marker["before_count"]!!.jsonPrimitive.int,cache.committedCount())
        assertFalse(cache.list().any {it.id==marker["id"]!!.jsonPrimitive.content})
        assertFalse(context.cacheDir.listFiles().orEmpty().any {it.name.startsWith("opus-") && it.length()>0})
        if(marker["stage"]!!.jsonPrimitive.content=="before_manifest_commit")assertEquals(1,orphans)
        assertFalse(CaptureState.state.value.phase in setOf(CapturePhase.Recording,CapturePhase.Quiet))
        instrumentation.addResults(Bundle().apply {putString("crash_metrics","AND_PROCESS_DEATH stage=${marker["stage"]!!.jsonPrimitive.content} actual_process_killed=true changed_pid=true uncommitted_saved=0 plaintext_orphans=0 recovered_orphans=$orphans")})
        file.delete()
    }
}
