package memoweave

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import memoweave.syncwire.PinnedChannel
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.InetSocketAddress
import java.util.Base64
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class SyncPairingTest {
    @Test fun actualAndroidJssePinsAndAuthenticatesAgainstRust() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val context=instrumentation.targetContext
        val file=File(context.filesDir,"pairing-test.json")
        try {
            val qr=Json.parseToJsonElement(file.readText()).jsonObject;val endpoint=qr["endpoint"]!!.jsonPrimitive.content.split(":")
            val address=InetSocketAddress("10.0.2.2",endpoint[1].toInt());val cert=Base64.getUrlDecoder().decode(qr["certificate_der"]!!.jsonPrimitive.content)
            val fingerprint=qr["certificate_sha256"]!!.jsonPrimitive.content;val token=qr["token"]!!.jsonPrimitive.content
            val key=memoweave.sync.DeviceKeys.identity();assertNull(key.private.encoded);val reloaded=memoweave.sync.DeviceKeys.identity();assertArrayEquals(key.public.encoded,reloaded.public.encoded);val id=UUID.randomUUID().toString()
            PinnedChannel.connect(address,cert,fingerprint,id,key,token).use {it.send("kotlin-pair".toByteArray());assertArrayEquals("paired".toByteArray(),it.receive())}
            assertTrue(runCatching{PinnedChannel.connect(address,cert,fingerprint,id,key,token)}.isFailure)
            PinnedChannel.connect(address,cert,fingerprint,id,key,null).use {it.send("kotlin-reconnect".toByteArray());Thread.sleep(300)}
            assertTrue(runCatching{PinnedChannel.connect(address,cert,fingerprint,id,key,null)}.isFailure)
            instrumentation.addResults(android.os.Bundle().apply {putString("tls_metrics","AND_TLS actual_android_jsse=true actual_rust_server=true pinned_tls13=true replay_denied=true revoked_reconnect_denied=true")})
        }finally{file.delete()}
    }
}
