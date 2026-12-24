package memoweave.ui.chat

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.Json
import java.io.File
import java.security.KeyStore
import java.time.Instant
import java.time.LocalDate
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

@Serializable
data class QuestionDraft(val id:String,val revision:Long,val text:String,val selectedDate:String?,val updatedAt:String)

/** A local unsent draft. This class has no networking, task dispatch or model API. */
class QuestionDraftStore(context:Context) {
    private val file=AtomicFile(File(context.noBackupFilesDir,"question-draft.mwd"))
    private val key:SecretKey
    init {
        val store=KeyStore.getInstance("AndroidKeyStore").apply {load(null)}
        key=(store.getKey(ALIAS,null) as? SecretKey)?:KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES,"AndroidKeyStore").apply {
            init(KeyGenParameterSpec.Builder(ALIAS,KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT).setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).setRandomizedEncryptionRequired(true).build())
        }.generateKey()
    }
    fun load():QuestionDraft?=synchronized(LOCK) {
        if(!file.baseFile.exists()&&!File(file.baseFile.path+".bak").exists())return@synchronized null
        val bytes=file.openRead().use {input->val out=java.io.ByteArrayOutputStream();val buffer=ByteArray(4096);while(true){val n=input.read(buffer);if(n<0)break;require(out.size()+n<=131072);out.write(buffer,0,n)};out.toByteArray()};require(bytes.size in 37..131072&&bytes.copyOfRange(0,8).contentEquals(HEADER))
        val cipher=Cipher.getInstance("AES/GCM/NoPadding");cipher.init(Cipher.DECRYPT_MODE,key,GCMParameterSpec(128,bytes.copyOfRange(8,20)));cipher.updateAAD(HEADER)
        val plain=cipher.doFinal(bytes,20,bytes.size-20)
        try{Json.decodeFromString<QuestionDraft>(plain.toString(Charsets.UTF_8)).also {validate(it)}}finally{plain.fill(0)}
    }
    fun save(text:String,date:LocalDate?,expectedRevision:Long?):QuestionDraft=synchronized(LOCK) {
        val old=load();require(old?.revision==expectedRevision)
        val draft=QuestionDraft(old?.id?:UUID.randomUUID().toString(),(old?.revision?:0)+1,text,date?.toString(),Instant.now().toString());validate(draft)
        val plain=Json.encodeToString(draft).toByteArray(Charsets.UTF_8)
        try {
            val cipher=Cipher.getInstance("AES/GCM/NoPadding");cipher.init(Cipher.ENCRYPT_MODE,key);cipher.updateAAD(HEADER);val payload=HEADER+cipher.iv+cipher.doFinal(plain)
            var output:java.io.FileOutputStream?=null
            try{output=file.startWrite();output.write(payload);file.finishWrite(output)}catch(error:Exception){output?.let {file.failWrite(it)};throw error}
            load()!!.also {check(it==draft)}
        }finally{plain.fill(0)}
    }
    fun delete(expectedRevision:Long?)=synchronized(LOCK) {require(load()?.revision==expectedRevision);file.delete()}
    private fun validate(draft:QuestionDraft) {require(UUID.fromString(draft.id).toString()==draft.id&&draft.revision in 1..9007199254740991L&&draft.text.toByteArray(Charsets.UTF_8).size<=16384);draft.selectedDate?.let {LocalDate.parse(it)};Instant.parse(draft.updatedAt)}
    companion object {private const val ALIAS="memoweave.unsent-question.aes256.v1";private val HEADER="MWQD001\u0000".toByteArray();private val LOCK=Any()}
}
