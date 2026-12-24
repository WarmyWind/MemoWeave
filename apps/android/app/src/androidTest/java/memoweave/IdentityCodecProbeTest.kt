package memoweave

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import memoweave.capture.OpusEncoder
import memoweave.cache.AudioCache
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.roundToInt

/** Actual production MediaCodec/Ogg path with pinned public AMI PCM. This is
 * codec simulation, not acoustic injection into AudioRecord or a real phone. */
@RunWith(AndroidJUnit4::class)
class IdentityCodecProbeTest {
    @Test fun encodePinnedPublicIdentityClipsWithoutStartingCapture() {
        val context=InstrumentationRegistry.getInstrumentation().targetContext
        val input=File(context.cacheDir,"idn-codec-public-input")
        val request=JSONObject(File(input,"input.json").readText());val rows=request.getJSONArray("rows");require(rows.length() in 1..1500)
        val output=File(context.cacheDir,"idn-codec-public-output");assertTrue(output.mkdir())
        val encoder=OpusEncoder(context);val result=JSONArray();val started=android.os.SystemClock.elapsedRealtime()
        for(i in 0 until rows.length()) {
            val row=rows.getJSONObject(i);val leaf=row.getString("file");require(Regex("[A-Za-z0-9_-]+\\.f32").matches(leaf))
            val bytes=File(input,leaf).readBytes();require(bytes.size in 4..1920000&&bytes.size%4==0);assertEquals(row.getString("pcm_sha256"),AudioCache.sha256(bytes))
            val floats=ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asFloatBuffer();val samples=ShortArray(floats.remaining()) {val value=floats.get();require(value.isFinite());(value*32768).roundToInt().coerceIn(-32768,32767).toShort()}
            val before=android.os.SystemClock.elapsedRealtime();val encoded=try{encoder.encode(samples)}finally{samples.fill(0);bytes.fill(0)}
            val name=leaf.removeSuffix(".f32")+".ogg";FileOutputStream(File(output,name)).use {it.write(encoded);it.fd.sync()}
            result.put(JSONObject().put("id",row.getString("id")).put("file",name).put("source_pcm_sha256",row.getString("pcm_sha256")).put("encoded_sha256",AudioCache.sha256(encoded)).put("encoded_bytes",encoded.size).put("encoding_ms",android.os.SystemClock.elapsedRealtime()-before));encoded.fill(0)
        }
        val report=JSONObject().put("actual_android_media_codec",true).put("capture_started_by_test",false).put("device_fingerprint",android.os.Build.FINGERPRINT).put("rows",result).put("elapsed_ms",android.os.SystemClock.elapsedRealtime()-started)
        FileOutputStream(File(output,"result.json")).use {it.write(report.toString().toByteArray());it.fd.sync()};assertEquals(rows.length(),result.length())
    }
}
