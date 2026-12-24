package memoweave.sync
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import memoweave.cache.CachedAudio
import memoweave.contracts.*
import memoweave.syncwire.*
import java.time.Instant

/** SHA256 over recursively sorted UTF8 JSON, matching Rust serde_json::Value serialization. */
object ManifestCodec {
    private val json=Json {classDiscriminator="kind";encodeDefaults=false}
    fun canonical(value:JsonElement):String = when(value) {
        is JsonObject->value.keys.sorted().joinToString(",","{","}"){JsonPrimitive(it).toString()+":"+canonical(value.getValue(it))}
        is JsonArray->value.joinToString(",","[","]"){canonical(it)}
        else->value.toString()
    }
    fun hash(manifest:SourceManifest)=PinnedChannel.fingerprint(canonical(json.encodeToJsonElement(manifest)).toByteArray(Charsets.UTF_8))
    fun snapshotHash(snapshot:SyncBody.ControlSnapshot)=PinnedChannel.fingerprint(canonical(json.encodeToJsonElement<SyncBody>(snapshot)).toByteArray(Charsets.UTF_8))
    fun build(cached:CachedAudio,audio:ByteArray):SourceManifest {
        require(audio.size==cached.audioBytes && PinnedChannel.fingerprint(audio)==cached.audioSha256)
        val start=Instant.parse(cached.captureStartUtc).plusNanos(cached.inputStart*62500)
        val original=TimeMark(cached.originalTimezone,cached.clockUncertaintyMs,start.toString())
        val source=SourceRef(cached.deviceId,cached.sequence,cached.streamId)
        val chunks=(audio.indices step 262144).mapIndexed {i,from->val bytes=audio.copyOfRange(from,minOf(from+262144,audio.size));try{ChunkDigest(bytes.size.toLong(),i.toLong(),PinnedChannel.fingerprint(bytes))}finally{bytes.fill(0)}}
        val coreStart=TimeMark(cached.originalTimezone,cached.clockUncertaintyMs,Instant.parse(cached.captureStartUtc).plusNanos(cached.coreStart*62500).toString())
        val coreEnd=TimeMark(cached.originalTimezone,cached.clockUncertaintyMs,Instant.parse(cached.captureStartUtc).plusNanos(cached.coreEnd*62500).toString())
        val scope=if(cached.useScope=="long_term")UseScope.LongTerm else UseScope.RunOnly(requireNotNull(cached.runId))
        return SourceManifest(chunks=chunks,content_sha256=cached.audioSha256,control=requireNotNull(cached.captureControl),kind=SourceKind.MICROPHONE,mime_type=cached.mimeType,source=source,
            time=TemporalContext(original,MonotonicStamp(cached.bootId,cached.deviceId,cached.captureStartElapsedMs+cached.inputStart/16),OccurrenceTime.Interval(TimeRange(coreEnd,coreStart)),original,original),total_bytes=audio.size.toLong(),use_scope=scope,
            audio_layout=AudioLayout(core_end=cached.coreEnd,core_start=cached.coreStart,input_end=cached.inputEnd,input_start=cached.inputStart,quality=when(cached.quality){"normal"->AudioQuality.NORMAL;"too_short"->AudioQuality.TOO_SHORT;else->AudioQuality.SOURCE_UNAVAILABLE},sample_rate=16000))
    }
}
