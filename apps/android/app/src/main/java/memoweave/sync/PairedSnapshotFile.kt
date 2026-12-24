package memoweave.sync

import android.content.Context
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import kotlinx.serialization.KSerializer
import kotlinx.serialization.json.Json
import memoweave.contracts.TimeMark
import memoweave.syncwire.ControlVersion
import java.io.File
import java.io.FileNotFoundException
import java.nio.file.Files
import java.security.KeyStore
import java.time.Instant
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal class PairedSnapshotFile<T>(
    context: Context,
    name: String,
    private val alias: String,
    signature: String,
    private val maxBytes: Int,
    private val serializer: KSerializer<T>,
) {
    private val base = File(context.noBackupFilesDir, name)
    private val file = AtomicFile(base)
    private val header = signature.toByteArray(Charsets.UTF_8)
    private val json = Json { classDiscriminator = "kind" }

    fun read(): T? {
        val input = try { file.openRead() } catch (_: FileNotFoundException) { return null }
        val data = ByteArray(maxBytes + 1)
        val size = input.use { stream ->
            var offset = 0
            while (offset < data.size) {
                val count = stream.read(data, offset, data.size - offset)
                if (count < 0) break
                offset += count
            }
            offset
        }
        val start = header.size + 12
        require(size in (start + 17)..maxBytes && data.copyOfRange(0, header.size).contentEquals(header))
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, requireNotNull(key(create = false)),
            GCMParameterSpec(128, data, header.size, 12))
        cipher.updateAAD(header)
        val plaintext = cipher.doFinal(data, start, size - start)
        return try {
            json.decodeFromString(serializer, plaintext.toString(Charsets.UTF_8))
        } finally {
            plaintext.fill(0)
        }
    }

    fun write(value: T) {
        val data = json.encodeToString(serializer, value).toByteArray(Charsets.UTF_8)
        try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, key(create = true))
            cipher.updateAAD(header)
            val payload = header + cipher.iv + cipher.doFinal(data)
            require(payload.size <= maxBytes)
            val out = file.startWrite()
            try {
                out.write(payload)
                file.finishWrite(out)
            } catch (error: Exception) {
                file.failWrite(out)
                throw error
            }
        } finally {
            data.fill(0)
        }
    }

    fun delete() = file.delete()

    // The store holds its lock while checking the authenticated view and
    // removing superseded bytes, including AtomicFile recovery files.
    fun verifyCurrent(keep: (T) -> Boolean): Boolean {
        val current = runCatching { read()?.let(keep) == true }.getOrDefault(false)
        return runCatching {
            if (!current) Files.deleteIfExists(base.toPath())
            Files.deleteIfExists(base.resolveSibling(base.name + ".bak").toPath())
            Files.deleteIfExists(base.resolveSibling(base.name + ".new").toPath())
        }.isSuccess
    }

    private fun key(create: Boolean): SecretKey? {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val existing = store.getKey(alias, null) as? SecretKey
        if (existing != null || !create) return existing
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply {
            init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true)
                .build())
        }.generateKey()
    }
}

internal fun snapshotDeadline(until: TimeMark?, asOf: TimeMark, queryStartedMs: Long): Long? =
    until?.let {
        // Use the earliest possible monotonic position at the primary's as-of time.
        val duration = Instant.parse(it.utc).toEpochMilli() - Instant.parse(asOf.utc).toEpochMilli()
        val deadline = queryStartedMs + duration - it.uncertainty_ms - asOf.uncertainty_ms
        require(deadline > SystemClock.elapsedRealtime())
        deadline
    }

internal fun snapshotPeerCurrent(
    context: Context,
    fingerprint: String,
    primaryDevice: String,
    boot: String,
    control: ControlVersion,
): Boolean {
    val host = context.getSharedPreferences("paired-host", Context.MODE_PRIVATE)
        .getString("host", null)?.let { Json.decodeFromString(PairedHost.serializer(), it) }
        ?: return false
    val current = PhoneControls.current(context)
    return host.fingerprint == fingerprint && host.primaryDeviceId == primaryDevice &&
        current.paired && current.pendingPurges.isEmpty() && current.version == control &&
        boot == PhoneIds.boot(context)
}
