package memoweave.ui.timeline

import android.content.Context
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.util.Locale
import java.util.concurrent.Executors

data class ExtractedQuickCaptureResult(
    val cleanTitle: String,
    val cleanBody: String,
    val tags: List<String>,
)

@Serializable
data class QuickCaptureDraft(
    val entryType: String = "note",
    val title: String = "",
    val body: String = "",
    val dateText: String = "",
    val tagsText: String = "",
    val updatedAtMs: Long = 0L,
) {
    val hasContent: Boolean
        get() = title.isNotBlank() || body.isNotBlank() || tagsText.isNotBlank()
}

private val INLINE_HASHTAG_REGEX = Regex("""(?:^|\s)#([^\s#，,。.;；!！?？、()（）\[\]【】]{1,24})""")
private val MANUAL_TAG_SPLIT_REGEX = Regex("""[,\uFF0C\s\u3000、]+""")
private val MULTI_SPACE_REGEX = Regex("""[ \t]{2,}""")
private val SPACE_BEFORE_PUNCT_REGEX = Regex("""\s+([，,。.;；!！?？、])""")

/**
 * Desktop-parity inline `#标签` extractor matching `timelineQuickCaptureHelpers.ts`.
 * Extracts `#tag` tokens from both [titleInput] and [bodyInput], strips them cleanly from the title
 * (preserving raw trimmed title if it consisted solely of hashtags), and merges with [manualTagsInput].
 */
fun extractQuickCaptureHashtags(
    titleInput: String,
    bodyInput: String = "",
    manualTagsInput: String = "",
    maxTags: Int = 8,
): ExtractedQuickCaptureResult {
    val tags = mutableListOf<String>()
    val seen = HashSet<String>()

    fun addTag(raw: String) {
        val clean = raw.trim().removePrefix("#").trim()
        if (clean.isEmpty() || clean.length > 24) return
        val key = clean.lowercase(Locale.ROOT)
        if (seen.add(key)) {
            tags.add(clean)
        }
    }

    val strippedTitle = INLINE_HASHTAG_REGEX.replace(titleInput) { match ->
        addTag(match.groupValues[1])
        " "
    }.replace(MULTI_SPACE_REGEX, " ").replace(SPACE_BEFORE_PUNCT_REGEX, "$1").trim()

    // Extract inline hashtags from body as well while keeping body prose intact.
    INLINE_HASHTAG_REGEX.findAll(bodyInput).forEach { match ->
        addTag(match.groupValues[1])
    }

    if (manualTagsInput.isNotBlank()) {
        manualTagsInput.split(MANUAL_TAG_SPLIT_REGEX).forEach { token ->
            addTag(token)
        }
    }

    val finalTitle = strippedTitle.ifEmpty { titleInput.trim() }.take(160)
    return ExtractedQuickCaptureResult(
        cleanTitle = finalTitle,
        cleanBody = bodyInput.trim(),
        tags = tags.take(maxTags.coerceAtLeast(1)),
    )
}

/**
 * Pure-JVM atomic file store preserving unsent quick-capture drafts across accidental sheet
 * dismissals, configuration changes, or process death. Cleared immediately on submit.
 */
class FileQuickCaptureDraftStore(private val file: File) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val lock = Any()

    fun load(): QuickCaptureDraft? = synchronized(lock) {
        if (!file.exists()) return null
        val parsed = runCatching { json.decodeFromString<QuickCaptureDraft>(file.readText()) }.getOrNull()
        parsed?.takeIf { it.hasContent }
    }

    fun save(draft: QuickCaptureDraft) = synchronized(lock) {
        if (!draft.hasContent) {
            clearUnlocked()
            return
        }
        val parent = file.parentFile
        if (parent != null && !parent.exists()) parent.mkdirs()
        val tmp = File(file.parentFile, "${file.name}.tmp")
        tmp.writeText(json.encodeToString(draft.copy(updatedAtMs = System.currentTimeMillis())))
        if (!tmp.renameTo(file)) {
            file.writeText(tmp.readText())
            tmp.delete()
        }
    }

    fun clear() = synchronized(lock) {
        clearUnlocked()
    }

    /**
     * Enqueues an off-main-thread serialized disk write so rapid typing and sheet dismissal
     * never perform synchronous I/O on the UI thread and never reorder save/clear operations.
     */
    fun saveAsync(draft: QuickCaptureDraft) {
        ioExecutor.execute { runCatching { save(draft) } }
    }

    fun clearAsync() {
        ioExecutor.execute { runCatching { clear() } }
    }

    /** Loads after draining any prior queued `saveAsync`/`clearAsync` on the same FIFO IO thread. */
    fun loadSerialized(): QuickCaptureDraft? =
        runCatching { ioExecutor.submit<QuickCaptureDraft?> { load() }.get() }.getOrNull()

    private fun clearUnlocked() {
        runCatching { if (file.exists()) file.delete() }
    }

    companion object {
        private val ioExecutor = Executors.newSingleThreadExecutor { r ->
            Thread(r, "memoweave-draft-io").apply { isDaemon = true }
        }
    }
}

object QuickCaptureDraftRepository {
    @Volatile
    private var instance: FileQuickCaptureDraftStore? = null

    fun get(context: Context): FileQuickCaptureDraftStore {
        val app = context.applicationContext
        return instance ?: synchronized(this) {
            instance ?: FileQuickCaptureDraftStore(File(app.filesDir, "quick_capture_draft_v1.json")).also {
                instance = it
            }
        }
    }
}
