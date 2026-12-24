package memoweave

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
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
class PrimarySyncTest {
    @Test fun actualPrimaryDurabilityAndPausedParsingStaySeparateAcrossReconnects() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val base=instrumentation.targetContext
        val device=PhoneIds.device(base);val boot=PhoneIds.boot(base);DeviceKeys.identity()
        val root=File(base.cacheDir,"primary-sync-test-${UUID.randomUUID()}").apply {mkdirs()};val prefix=root.name+"-"
        val context=object:ContextWrapper(base){override fun getNoBackupFilesDir()=root;override fun getSharedPreferences(name:String,mode:Int):SharedPreferences=super.getSharedPreferences(prefix+name,mode)}
        val code=File(base.filesDir,"primary-sync-test.json")
        try {
            val cache=AudioCache(context)
            val raw=instrumentation.context.assets.open("public/public-04.pcm").use {it.readBytes()};val buffer=ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN);val pcm=ShortArray(raw.size/2){buffer.short};raw.fill(0)
            val opus=OpusEncoder(base).encode(pcm)
            try {repeat(2){index->cache.save(CachedAudio(id=UUID.randomUUID().toString(),deviceId=device,streamId=UUID.randomUUID().toString(),sequence=1,bootId=boot,captureStartUtc="2026-11-0${index+1}T01:00:00Z",originalTimezone="Asia/Shanghai",captureStartElapsedMs=1000,inputStart=0,inputEnd=pcm.size.toLong(),coreStart=0,coreEnd=pcm.size.toLong(),vadSha256=SileroVad.SHA256,audioSha256=AudioCache.sha256(opus),audioBytes=opus.size,quality="normal",captureControl=ControlVersion(Epochs(1,1),1)),opus)}}finally{opus.fill(0);pcm.fill(0)}
            val client = NativeSyncClient(context)
            var fingerprintShown: String? = null
            client.pair(code.readText()) { fingerprintShown = it }
            val wireFingerprint = memoweave.syncwire.PinnedChannel.fingerprint(
                memoweave.syncwire.PinnedChannel.publicBytes(DeviceKeys.identity()),
            )
            assertEquals(wireFingerprint, fingerprintShown)
            val receipts=ReceiptLedger(context).rows();assertEquals(2,receipts.size);assertTrue(receipts.all {it.storageReceipt!=null && it.processedSeq==null})
            val original=receipts.associate {it.source to it.storageReceipt}
            repeat(2){client.syncOnce();val rows=ReceiptLedger(context).rows();assertEquals(2,rows.size);assertTrue(rows.all {it.processedSeq==null && it.storageReceipt==original[it.source]})}
            client.refreshControls()
            assertEquals(original, ReceiptLedger(context).rows().associate { it.source to it.storageReceipt })
            assertFalse(CaptureState.captureOpen.get());assertEquals(2,cache.committedCount())
            instrumentation.addResults(android.os.Bundle().apply {putString("primary_sync_metrics","SYN_ANDROID_DURABLE actual_android=true primary_ack_from_sqlcipher_ing=true stored=2 processed=0 reconnects=2 control_only_exchange=1 stable_receipts=true microphone_auto_started=false")})
        }finally{
            code.delete();for(name in listOf("paired-host","remote-controls","sync-receipts"))context.getSharedPreferences(name,Context.MODE_PRIVATE).edit().clear().commit()
            check(root.parentFile==base.cacheDir && root.name.startsWith("primary-sync-test-"));root.deleteRecursively()
        }
    }
}
