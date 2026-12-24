package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.serialization.json.*
import memoweave.cache.*
import memoweave.capture.*
import memoweave.contracts.*
import memoweave.sync.*
import memoweave.syncwire.ControlVersion
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class NativeSyncTest {
    @Test fun actualClientUploadsOnlyAfterControlsAndKeepsReceiptLevelsSeparate() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val base=instrumentation.targetContext
        val device=PhoneIds.device(base);val boot=PhoneIds.boot(base);DeviceKeys.identity()
        val root=File(base.cacheDir,"native-sync-test-${UUID.randomUUID()}").apply {mkdirs()};val prefix=root.name+"-"
        val context=object:ContextWrapper(base){override fun getNoBackupFilesDir()=root;override fun getSharedPreferences(name:String,mode:Int):SharedPreferences=super.getSharedPreferences(prefix+name,mode)}
        val codeFile=File(base.filesDir,"native-sync-test.json")
        try {
            val cache=AudioCache(context)
            val raw=instrumentation.context.assets.open("public/public-04.pcm").use {it.readBytes()};val buffer=ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN);val pcm=ShortArray(raw.size/2){buffer.short};raw.fill(0)
            val opus=OpusEncoder(base).encode(pcm)
            try {repeat(2){index->
                val metadata=CachedAudio(id=UUID.randomUUID().toString(),deviceId=device,streamId=UUID.randomUUID().toString(),sequence=1,bootId=boot,captureStartUtc="2026-11-0${index+1}T01:00:00Z",originalTimezone="Asia/Shanghai",captureStartElapsedMs=1000,
                    inputStart=0,inputEnd=pcm.size.toLong(),coreStart=0,coreEnd=pcm.size.toLong(),vadSha256=SileroVad.SHA256,audioSha256=AudioCache.sha256(opus),audioBytes=opus.size,quality="normal",captureControl=ControlVersion(Epochs(1,1),1))
                cache.save(metadata,opus)
            }}finally{opus.fill(0);pcm.fill(0)}
            val client=NativeSyncClient(context);client.pair(codeFile.readText())
            val first=ReceiptLedger(context).rows();assertEquals(2,first.size);assertTrue(first.all {it.storageReceipt!=null && it.processedSeq==null})
            assertFalse(CaptureState.captureOpen.get())
            client.syncOnce() // Authenticated snapshot purges one source before any resend.
            assertEquals(1,cache.committedCount());val second=ReceiptLedger(context).rows();assertEquals(1,second.size);assertEquals(42L,second.single().processedSeq)
            client.syncOnce();assertEquals(1,cache.committedCount());assertFalse(CaptureState.captureOpen.get())
            instrumentation.addResults(android.os.Bundle().apply {putString("native_sync_metrics","AND_NATIVE_CLIENT actual_tls=true actual_ogg_upload=true stored_without_processed=2 after_purge_sources=1 processed_seq=42 old_source_not_resent=true microphone_auto_started=false ack_origin=explicit_contract_fixture_not_primary_storage")})
        }finally{
            codeFile.delete();for(name in listOf("paired-host","remote-controls","sync-receipts"))context.getSharedPreferences(name,Context.MODE_PRIVATE).edit().clear().commit()
            check(root.parentFile==base.cacheDir && root.name.startsWith("native-sync-test-"));root.deleteRecursively()
        }
    }
}
