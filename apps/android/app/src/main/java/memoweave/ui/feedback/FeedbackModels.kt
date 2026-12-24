package memoweave.ui.feedback

import android.content.Context
import android.os.Build
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import memoweave.BuildConfig
import memoweave.update.OfficialUpdateChannel
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

enum class FeedbackCategory(
    val id: String,
    val label: String,
    val issueTag: String,
    val githubLabel: String,
    val placeholder: String,
) {
    UX(
        id = "ux",
        label = "体验优化",
        issueTag = "[体验优化]",
        githubLabel = "ux",
        placeholder = "请说明涉及页面（时间线 / 图谱 / 对话 / 设置）及期待的交互或视觉效果…",
    ),
    BUG(
        id = "bug",
        label = "问题反馈",
        issueTag = "[问题反馈]",
        githubLabel = "bug",
        placeholder = "请描述遇到的问题、复现步骤以及预期表现…",
    ),
    FEATURE(
        id = "feature",
        label = "功能建议",
        issueTag = "[功能建议]",
        githubLabel = "enhancement",
        placeholder = "请描述你的使用场景以及希望织记手机端增加的能力…",
    ),
    SYNC(
        id = "sync",
        label = "收音与同步",
        issueTag = "[感知与同步]",
        githubLabel = "perception-sync",
        placeholder = "请描述主动感知、录音效果或与电脑局域网同步相关体验…",
    ),
}

data class FeedbackDraft(
    val category: FeedbackCategory,
    val title: String,
    val description: String,
    val contact: String = "",
    val includeDiagnostics: Boolean = true,
    val diagnosticsText: String = "",
)

data class DirectFeedbackResult(
    val ok: Boolean,
    val issueNumber: Int? = null,
    val issueUrl: String? = null,
    val error: String? = null,
)

private val feedbackJson = Json { ignoreUnknownKeys = true }

fun isValidFeedbackEndpoint(raw: String?): Boolean {
    val s = raw?.trim().orEmpty()
    if (s.isEmpty()) return false
    return s.startsWith("https://") && s.length > 10
}

/**
 * Strictly sanitized Android diagnostics: NEVER includes local paths, IP addresses,
 * recordings, transcripts, chat history, or personal identifiers.
 */
fun buildSanitizedAndroidDiagnostics(
    appVersion: String = BuildConfig.VERSION_NAME,
    versionCode: Int = BuildConfig.VERSION_CODE,
    sdkInt: Int = Build.VERSION.SDK_INT,
    manufacturer: String = Build.MANUFACTURER.orEmpty(),
    darkTheme: Boolean = false,
    paired: Boolean = false,
    proactiveEnabled: Boolean = false,
): String {
    val brand = manufacturer.trim().take(24).ifEmpty { "Android" }
    return listOf(
        "Platform: Android Companion (API $sdkInt · $brand)",
        "App Version: v$appVersion ($versionCode)",
        "Theme: ${if (darkTheme) "dark" else "light"}",
        "Desktop Paired: ${if (paired) "yes" else "no"} · Proactive Voice: ${if (proactiveEnabled) "on" else "off"}",
    ).joinToString("\n")
}

fun buildFeedbackMarkdown(draft: FeedbackDraft): String = buildString {
    appendLine("## 反馈内容")
    appendLine(draft.description.trim())
    appendLine()
    val contact = draft.contact.trim()
    if (contact.isNotEmpty()) {
        appendLine("**联系称呼（可选）**：$contact")
        appendLine()
    }
    if (draft.includeDiagnostics && draft.diagnosticsText.isNotBlank()) {
        appendLine("## 脱敏运行环境")
        appendLine("```text")
        appendLine(draft.diagnosticsText.trim())
        appendLine("```")
        appendLine()
    }
    append("_通过织记手机端「用户体验反馈」生成（不含任何个人记忆、IP 或录音内容）_")
}

fun buildGitHubIssueUrl(
    draft: FeedbackDraft,
    repo: String = OfficialUpdateChannel.GITHUB_REPO,
): String {
    val title = "${draft.category.issueTag} ${draft.title.trim()}".take(140)
    val body = buildFeedbackMarkdown(draft).take(2800)
    val labels = "user-feedback,${draft.category.githubLabel}"
    fun enc(v: String): String = URLEncoder.encode(v, "UTF-8")
    return "https://github.com/$repo/issues/new?title=${enc(title)}&labels=${enc(labels)}&body=${enc(body)}"
}

private fun jsonString(value: String): String = buildString(value.length + 2) {
    append('"')
    for (ch in value) {
        when (ch) {
            '"' -> append("\\\"")
            '\\' -> append("\\\\")
            '\n' -> append("\\n")
            '\r' -> append("\\r")
            '\t' -> append("\\t")
            else -> if (ch.code < 0x20) append("\\u%04x".format(ch.code)) else append(ch)
        }
    }
    append('"')
}

fun submitFeedbackToEndpoint(
    endpointUrl: String,
    draft: FeedbackDraft,
    appVersion: String = BuildConfig.VERSION_NAME,
): DirectFeedbackResult {
    if (!isValidFeedbackEndpoint(endpointUrl)) {
        return DirectFeedbackResult(ok = false, error = "反馈中转接口必须是有效的 HTTPS 地址。")
    }
    val payload = buildString {
        append('{')
        append("\"category\":").append(jsonString(draft.category.id)).append(',')
        append("\"title\":").append(jsonString(draft.title.trim())).append(',')
        append("\"description\":").append(jsonString(draft.description.trim())).append(',')
        append("\"contact\":").append(jsonString(draft.contact.trim())).append(',')
        append("\"diagnostics\":").append(jsonString(if (draft.includeDiagnostics) draft.diagnosticsText.trim() else "")).append(',')
        append("\"app_version\":").append(jsonString(appVersion)).append(',')
        append("\"platform\":\"android-arm64\"")
        append('}')
    }.toByteArray(Charsets.UTF_8)

    val conn = (URL(endpointUrl.trim()).openConnection() as HttpURLConnection).apply {
        requestMethod = "POST"
        doOutput = true
        connectTimeout = 12_000
        readTimeout = 20_000
        setRequestProperty("Content-Type", "application/json; charset=utf-8")
        setRequestProperty("User-Agent", "MemoWeave-Android/$appVersion")
        setRequestProperty("Content-Length", payload.size.toString())
    }
    return try {
        conn.outputStream.use { it.write(payload) }
        val code = conn.responseCode
        val stream = if (code in 200..299) conn.inputStream else conn.errorStream
        val text = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }.orEmpty()
        val obj = runCatching { feedbackJson.parseToJsonElement(text).jsonObject }.getOrNull()
        val okFlag = obj?.get("ok")?.jsonPrimitive?.booleanOrNull
        if (code in 200..299 && okFlag != false) {
            DirectFeedbackResult(
                ok = true,
                issueNumber = obj?.get("issue_number")?.jsonPrimitive?.intOrNull,
                issueUrl = obj?.get("issue_url")?.jsonPrimitive?.contentOrNull,
            )
        } else {
            val errMsg = obj?.get("error")?.jsonPrimitive?.contentOrNull
                ?: "提交失败（HTTP $code）"
            DirectFeedbackResult(ok = false, error = errMsg)
        }
    } catch (e: Exception) {
        DirectFeedbackResult(ok = false, error = "网络请求失败：${e.message ?: "请稍后重试"}")
    } finally {
        conn.disconnect()
    }
}

object FeedbackPreferences {
    private const val PREFS_NAME = "memoweave-feedback"
    private const val KEY_ENDPOINT = "relay_endpoint"

    fun loadEndpoint(context: Context): String {
        val raw = context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_ENDPOINT, "")
            .orEmpty()
            .trim()
        return if (isValidFeedbackEndpoint(raw)) raw else ""
    }

    fun saveEndpoint(context: Context, endpoint: String) {
        val trimmed = endpoint.trim()
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_ENDPOINT, if (isValidFeedbackEndpoint(trimmed)) trimmed else "")
            .apply()
    }
}
