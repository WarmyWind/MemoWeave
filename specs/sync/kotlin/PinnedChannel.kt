package memoweave.syncwire

import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.Signature
import java.security.cert.CertificateFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.TrustManagerFactory
import kotlinx.serialization.json.*

/** TLS1.3 HTTPS CONNECT to one fixed route; no redirects, system trust fallback or arbitrary proxy target. */
class PinnedChannel private constructor(private val socket: SSLSocket, val generation: Long) : AutoCloseable {
    private val input = DataInputStream(socket.inputStream)
    private val output = DataOutputStream(socket.outputStream)
    val supportsCacheReceipts: Boolean get() = socket.applicationProtocol == CACHE_RECEIPT_PROTOCOL
    fun setReadTimeout(ms: Int) { socket.soTimeout = ms.coerceIn(1000, 120_000) }
    fun send(bytes: ByteArray) { require(bytes.isNotEmpty() && bytes.size <= 327680); output.writeInt(bytes.size); output.write(bytes); output.flush() }
    fun receive(): ByteArray { val size=input.readInt(); require(size in 1..327680); return ByteArray(size).also { input.readFully(it) } }
    override fun close() = socket.close()

    companion object {
        private const val CACHE_RECEIPT_PROTOCOL = "memoweave-cache-receipts/1"
        private val open = "CONNECT /v1/sync HTTP/1.1\r\nHost: memoweave.local\r\nContent-Length: 0\r\n\r\n".toByteArray(Charsets.US_ASCII)
        private val ok = "HTTP/1.1 200 Connection Established\r\n\r\n".toByteArray(Charsets.US_ASCII)
        fun generateIdentity(): KeyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        fun publicBytes(keys: KeyPair): ByteArray {
            val encoded=keys.public.encoded
            val prefix=byteArrayOf(0x30,0x2a,0x30,0x05,0x06,0x03,0x2b,0x65,0x70,0x03,0x21,0x00)
            require(encoded.size==44 && encoded.copyOfRange(0,12).contentEquals(prefix))
            return encoded.copyOfRange(12,44)
        }
        fun fingerprint(bytes: ByteArray): String = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
        fun connect(address: InetSocketAddress, certificate: ByteArray, fingerprint: String, deviceId: String, keys: KeyPair, token: String?,onSocket:(AutoCloseable)->Unit={}): PinnedChannel {
            require(fingerprint(certificate)==fingerprint)
            val cert=CertificateFactory.getInstance("X.509").generateCertificate(certificate.inputStream())
            val store=KeyStore.getInstance(KeyStore.getDefaultType()).apply { load(null); setCertificateEntry("fixed-host",cert) }
            val managers=TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm()).apply { init(store) }
            val context=SSLContext.getInstance("TLSv1.3").apply { init(null,managers.trustManagers,null) }
            val raw=Socket()
            onSocket(raw)
            try {
                raw.connect(address,3000);raw.soTimeout=5000
                val socket=context.socketFactory.createSocket(raw,"memoweave.local",address.port,true) as SSLSocket
                onSocket(socket)
                try {
                    socket.enabledProtocols=arrayOf("TLSv1.3")
                    socket.sslParameters=socket.sslParameters.apply {
                        endpointIdentificationAlgorithm = "HTTPS"
                        applicationProtocols = arrayOf(CACHE_RECEIPT_PROTOCOL, "http/1.1")
                    }
                    socket.startHandshake()
                    require(socket.session.protocol == "TLSv1.3" &&
                        socket.applicationProtocol in listOf(CACHE_RECEIPT_PROTOCOL, "http/1.1"))
                    require(fingerprint(socket.session.peerCertificates[0].encoded)==fingerprint)
                    val input=DataInputStream(socket.inputStream);val output=DataOutputStream(socket.outputStream)
                    output.write(open);output.flush();val header=ByteArray(ok.size);input.readFully(header);require(header.contentEquals(ok))
                    val length=input.readInt();require(length in 1..16384)
                    val challengeBytes=ByteArray(length);input.readFully(challengeBytes)
                    val challenge=Json.parseToJsonElement(challengeBytes.toString(Charsets.UTF_8)).jsonObject
                    require(challenge.keys==setOf("schema_version","nonce","host_fingerprint"))
                    require(challenge["schema_version"]!!.jsonPrimitive.int==1 && challenge["host_fingerprint"]!!.jsonPrimitive.content==fingerprint)
                    val nonce=challenge["nonce"]!!.jsonArray.map { it.jsonPrimitive.int.also { n->require(n in 0..255) }.toByte() }.toByteArray();require(nonce.size==32)
                    val transcript="MemoWeave/SYN/device-proof/v1\u0000".toByteArray()+nonce+fingerprint.toByteArray(Charsets.US_ASCII)+deviceId.toByteArray(Charsets.US_ASCII)
                    val signature=Signature.getInstance("Ed25519").apply { initSign(keys.private);update(transcript) }.sign()
                    val request=buildJsonObject {
                        put("device_id",deviceId); put("public_key",JsonArray(publicBytes(keys).map { JsonPrimitive(it.toInt() and 255) }))
                        put("signature",JsonArray(signature.map { JsonPrimitive(it.toInt() and 255) }));put("pairing_token",token?.let(::JsonPrimitive)?:JsonNull)
                    }.toString().toByteArray()
                    try {output.writeInt(request.size);output.write(request);output.flush()} finally {request.fill(0)}
                    if(token!=null)socket.soTimeout=60000 // The host may wait for the user's device confirmation.
                    val ackLength=input.readInt();require(ackLength in 1..16384);val ackBytes=ByteArray(ackLength);input.readFully(ackBytes)
                    val ack=Json.parseToJsonElement(ackBytes.toString(Charsets.UTF_8)).jsonObject;require(ack.keys==setOf("generation"))
                    val generation=ack["generation"]!!.jsonPrimitive.long;require(generation in 1..9007199254740991L)
                    socket.soTimeout=5000
                    return PinnedChannel(socket,generation)
                } catch (error: Exception) {socket.close();throw error}
            } catch(error: Exception) {raw.close();throw error}
        }
    }
}
