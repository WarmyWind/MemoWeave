package memoweave.cache

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.system.Os
import android.system.OsConstants
import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.security.KeyStore
import java.security.MessageDigest
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.serialization.*
import kotlinx.serialization.json.Json

@Serializable
data class CachedAudio(
    val schemaVersion:Int=1,val id:String,val deviceId:String,val streamId:String,val sequence:Long,
    val bootId:String,val captureStartUtc:String,val originalTimezone:String,val captureStartElapsedMs:Long,
    val inputStart:Long,val inputEnd:Long,val coreStart:Long,val coreEnd:Long,
    val sampleRate:Int=16000,val mimeType:String="audio/ogg",val codec:String="opus",val vadSha256:String,
    val audioSha256:String,val audioBytes:Int,val quality:String,val useScope:String="long_term",
    val runId:String?=null,val captureControl:memoweave.syncwire.ControlVersion?=null,
    val clockUncertaintyMs:Long=1000,
)
class CacheFull:Exception("手机缓存不足，请先同步电脑或调整记录范围")
class CachedPayload(val manifest:CachedAudio,val audio:ByteArray):AutoCloseable {override fun close(){audio.fill(0)}}

/** One AEAD file contains manifest+audio. ACK follows fsync+rename+directory fsync+authenticated readback. */
class AudioCache(context:Context,private val limitBytes:Long=512L*1024*1024,private val fault:((String)->Unit)?=null) {
    private val appContext=context
    private val directory=File(context.noBackupFilesDir,"audio-cache").apply {mkdirs()}
    private val key:SecretKey
    init {
        val store=KeyStore.getInstance("AndroidKeyStore").apply {load(null)}
        key=(store.getKey(ALIAS,null) as? SecretKey)?:KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES,"AndroidKeyStore").apply {
            init(KeyGenParameterSpec.Builder(ALIAS,KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).setRandomizedEncryptionRequired(true).build())
        }.generateKey()
    }
    private fun file(id:String):File {require(UUID.fromString(id).toString()==id);return File(directory,"$id.mwc")}
    private fun totalBytes()=directory.listFiles().orEmpty().filter {it.isFile}.sumOf {it.length()}
    fun recover():Int=synchronized(LOCK) {
        var removed=0
        directory.listFiles().orEmpty().filter {it.name.endsWith(".new")}.forEach {check(it.delete());removed++}
        // Invalid committed objects are not acknowledged or silently replaced.
        directory.listFiles().orEmpty().filter {it.name.endsWith(".mwc")}.forEach {readUnchecked(it.name.removeSuffix(".mwc")).close()};removed
    }
    fun list():List<CachedAudio> = synchronized(LOCK) {
        directory.listFiles().orEmpty().filter {it.name.endsWith(".mwc")}.map {entry->readUnchecked(entry.name.removeSuffix(".mwc")).use {it.manifest}}.filter {memoweave.sync.PhoneControls.allowsBinary(appContext,memoweave.contracts.SourceRef(it.deviceId,it.sequence,it.streamId))}.sortedBy {it.captureStartUtc}
    }
    fun save(manifest:CachedAudio,audio:ByteArray):CachedAudio=synchronized(LOCK) {
        validate(manifest,audio);val source=memoweave.contracts.SourceRef(manifest.deviceId,manifest.sequence,manifest.streamId)
        require(memoweave.sync.PhoneControls.allowsBinary(appContext,source))
        manifest.captureControl?.let {require(it.epochs.deletion==memoweave.sync.PhoneControls.current(appContext).version.epochs.deletion)}
        val target=file(manifest.id)
        if(target.exists())return@synchronized read(manifest.id).use {require(it.manifest==manifest && it.audio.contentEquals(audio));it.manifest}
        val metadata=Json.encodeToString(manifest).toByteArray();val plain=ByteBuffer.allocate(4+metadata.size+audio.size).putInt(metadata.size).put(metadata).put(audio).array()
        try {
            val cipher=Cipher.getInstance("AES/GCM/NoPadding");cipher.init(Cipher.ENCRYPT_MODE,key);cipher.updateAAD(manifest.id.toByteArray())
            val encrypted=cipher.doFinal(plain);val blob="MWAC001\u0000".toByteArray()+cipher.iv+encrypted
            if(totalBytes()+blob.size>limitBytes || directory.usableSpace<blob.size+4L*1024*1024)throw CacheFull()
            val temporary=File(directory,"${manifest.id}.new")
            FileOutputStream(temporary).use {it.write(blob);it.fd.sync()}
            fault?.invoke("before_manifest_commit")
            Os.rename(temporary.absolutePath,target.absolutePath)
            val fd=Os.open(directory.absolutePath,OsConstants.O_RDONLY,0);try{Os.fsync(fd)}finally{Os.close(fd)}
            read(manifest.id).use {require(it.manifest==manifest && it.audio.contentEquals(audio));it.manifest}
        }finally{plain.fill(0)}
    }
    fun read(id:String):CachedPayload=synchronized(LOCK) {
        val payload=readUnchecked(id)
        if(!memoweave.sync.PhoneControls.allowsBinary(appContext,memoweave.contracts.SourceRef(payload.manifest.deviceId,payload.manifest.sequence,payload.manifest.streamId))){payload.close();throw SecurityException("audio scope revoked")}
        payload
    }
    private fun readUnchecked(id:String):CachedPayload {
        val target=file(id);require(target.length() in 37..3_000_000)
        val blob=target.readBytes();require(blob.copyOfRange(0,8).contentEquals("MWAC001\u0000".toByteArray()))
        val cipher=Cipher.getInstance("AES/GCM/NoPadding");cipher.init(Cipher.DECRYPT_MODE,key,GCMParameterSpec(128,blob.copyOfRange(8,20)));cipher.updateAAD(id.toByteArray())
        val plain=cipher.doFinal(blob,20,blob.size-20)
        return try {
            val buffer=ByteBuffer.wrap(plain);val metadataBytes=buffer.int;require(metadataBytes in 1..16384 && metadataBytes<=buffer.remaining())
            val metadata=ByteArray(metadataBytes);buffer.get(metadata);val manifest=Json.decodeFromString<CachedAudio>(metadata.toString(Charsets.UTF_8));require(manifest.id==id)
            val audio=ByteArray(buffer.remaining());buffer.get(audio)
            try{validate(manifest,audio)}catch(error:Exception){audio.fill(0);throw error};CachedPayload(manifest,audio)
        }finally{plain.fill(0)}
    }
    fun purge(sources:List<memoweave.contracts.SourceRef>):Int=synchronized(LOCK) {
        val targets=sources.toSet();var removed=0
        for(entry in directory.listFiles().orEmpty().filter {it.name.endsWith(".mwc")} ) {
            val metadata=readUnchecked(entry.name.removeSuffix(".mwc")).use {it.manifest}
            if(memoweave.contracts.SourceRef(metadata.deviceId,metadata.sequence,metadata.streamId) in targets){check(entry.delete());removed++}
        }
        val fd=Os.open(directory.absolutePath,OsConstants.O_RDONLY,0);try{Os.fsync(fd)}finally{Os.close(fd)}
        removed
    }
    fun bytesUsed():Long=synchronized(LOCK){totalBytes()}
    fun committedIds():List<String> = synchronized(LOCK){directory.listFiles().orEmpty().filter {it.name.endsWith(".mwc")}.map {it.name.removeSuffix(".mwc")}}
    /** Frozen IDs for a bounded UI scan. Save order is only an IO traversal
     * order; the timeline displays authenticated occurrence time, never mtime. */
    fun timelineSnapshotIds():List<String> = synchronized(LOCK) {directory.listFiles().orEmpty().filter {it.name.endsWith(".mwc")}.sortedWith(compareByDescending<File> {it.lastModified()}.thenBy {it.name}).take(10000).map {it.name.removeSuffix(".mwc")}}
    /** Count of atomically committed files, after startup recovery; not a PC/processed receipt. */
    fun committedCount():Int=synchronized(LOCK){directory.listFiles().orEmpty().count {it.name.endsWith(".mwc")}}
    private fun validate(m:CachedAudio,audio:ByteArray) {
        require(m.schemaVersion==1 && m.sampleRate==16000 && m.mimeType=="audio/ogg" && m.codec=="opus" && m.useScope in setOf("long_term","run_only"))
        listOf(m.id,m.deviceId,m.streamId,m.bootId).forEach {require(UUID.fromString(it).toString()==it)}
        require(listOf(m.id,m.deviceId,m.streamId,m.bootId).none {it=="00000000-0000-0000-0000-000000000000"})
        java.time.Instant.parse(m.captureStartUtc);java.time.ZoneId.of(m.originalTimezone)
        require(m.captureStartElapsedMs>=0 && m.quality in setOf("normal","too_short","source_unavailable"))
        require(m.sequence in 1..9007199254740991L && m.inputStart>=0 && m.inputStart<=m.coreStart && m.coreStart<m.coreEnd && m.coreEnd<=m.inputEnd && m.inputEnd-m.inputStart<=480000)
        require(m.audioBytes==audio.size && audio.isNotEmpty() && audio.size<=2_000_000 && sha256(audio)==m.audioSha256)
        require(audio.size>=4 && audio.copyOfRange(0,4).contentEquals("OggS".toByteArray()))
        require(m.vadSha256==memoweave.capture.SileroVad.SHA256)
        if(m.useScope=="run_only")require(m.runId!=null && java.util.UUID.fromString(m.runId).toString()==m.runId && m.runId!="00000000-0000-0000-0000-000000000000")
    }
    companion object {private const val ALIAS="memoweave.audio-cache.aes256.v1";private val LOCK=Any();fun sha256(bytes:ByteArray)=MessageDigest.getInstance("SHA-256").digest(bytes).joinToString(""){"%02x".format(it)}}
}
