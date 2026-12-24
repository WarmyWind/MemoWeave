package memoweave.update

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull

object OfficialUpdateChannel {
    const val GITHUB_REPO = "WarmyWind/MemoWeave"
    const val OFFICIAL_ED25519_PUBKEY_B64 = "VQP7e5R1aZuVQDsgY5TW/Xay89jdfgieK3eyKQbLwJI="
    const val DEFAULT_FEED_URL = "https://github.com/WarmyWind/MemoWeave/releases/latest/download/latest.json"
    const val DEFAULT_RELEASES_API_URL = "https://api.github.com/repos/WarmyWind/MemoWeave/releases/latest"
    const val DEFAULT_RELEASES_PAGE_URL = "https://github.com/WarmyWind/MemoWeave/releases/latest"
}

data class AppUpdateInfo(
    val currentVersion: String,
    val currentVersionCode: Int,
    val latestVersion: String,
    val latestVersionCode: Int?,
    val updateAvailable: Boolean,
    val pubDate: String?,
    val releaseNotes: String?,
    val apkDownloadUrl: String?,
    val releasePageUrl: String,
    val expectedSha256: String?,
    val apkSizeBytes: Long?,
    val message: String,
    val signature: String? = null,
    val signatureVerified: Boolean = false,
    val mirrorNodeLabel: String? = null,
) {
    val canAutoInstallInApp: Boolean
        get() = evaluateInAppInstallPreflight(this) is InAppInstallPreflight.Allowed
}

sealed class InAppInstallPreflight {
    data class Allowed(
        val apkDownloadUrl: String,
        val expectedSha256: String,
    ) : InAppInstallPreflight()

    data class RefusedOpenBrowser(
        val reasonMessage: String,
        val releasePageUrl: String,
    ) : InAppInstallPreflight()
}

fun evaluateInAppInstallPreflight(info: AppUpdateInfo): InAppInstallPreflight {
    val releaseUrl = info.releasePageUrl.trim().takeIf(::isSafeHttpsUrl)
        ?: OfficialUpdateChannel.DEFAULT_RELEASES_PAGE_URL
    val apkUrl = info.apkDownloadUrl?.trim()?.takeIf(::isSafeHttpsUrl)
        ?: return InAppInstallPreflight.RefusedOpenBrowser(
            reasonMessage = "当前版本暂不支持应用内自动安装，请前往 GitHub 官方发布页在浏览器中下载安装。",
            releasePageUrl = releaseUrl,
        )
    val expectedSha = extractSha256Digest(info.expectedSha256)
        ?: return InAppInstallPreflight.RefusedOpenBrowser(
            reasonMessage = "更新清单缺少有效的 SHA-256 完整性校验值，已暂停应用内自动安装。请前往 GitHub 官方发布页在浏览器中下载安装。",
            releasePageUrl = releaseUrl,
        )
    if (!info.signatureVerified) {
        return InAppInstallPreflight.RefusedOpenBrowser(
            reasonMessage = "更新清单未通过官方数字签名校验，已暂停应用内自动安装。请前往 GitHub 官方发布页在浏览器中下载安装。",
            releasePageUrl = releaseUrl,
        )
    }
    return InAppInstallPreflight.Allowed(
        apkDownloadUrl = apkUrl,
        expectedSha256 = expectedSha,
    )
}

private val jsonParser = Json { ignoreUnknownKeys = true }
private val apkVersionRegex = Regex("""(\d+\.\d+\.\d+)""")
private val shaHexRegex = Regex("""^[0-9a-fA-F]{64}$""")

fun normalizeVersionTag(raw: String?): String =
    raw.orEmpty().trim().removePrefix("v").removePrefix("V")

fun parseSemverTriple(raw: String?): Triple<Long, Long, Long>? {
    val clean = normalizeVersionTag(raw).substringBefore('-').substringBefore('+').trim()
    if (clean.isEmpty()) return null
    val parts = clean.split('.')
    if (parts.size < 2 || parts.size > 3) return null
    val major = parts[0].toLongOrNull() ?: return null
    val minor = parts[1].toLongOrNull() ?: return null
    val patch = parts.getOrNull(2)?.toLongOrNull() ?: 0L
    return Triple(major, minor, patch)
}

fun compareSemver(a: Triple<Long, Long, Long>, b: Triple<Long, Long, Long>): Int {
    if (a.first != b.first) return a.first.compareTo(b.first)
    if (a.second != b.second) return a.second.compareTo(b.second)
    return a.third.compareTo(b.third)
}

fun isNewerAndroidVersion(
    latestVersion: String?,
    latestVersionCode: Int?,
    currentVersion: String,
    currentVersionCode: Int,
): Boolean {
    if (latestVersionCode != null && latestVersionCode > 0 && currentVersionCode > 0) {
        if (latestVersionCode > currentVersionCode) return true
        if (latestVersionCode < currentVersionCode) return false
    }
    val l = parseSemverTriple(latestVersion) ?: return false
    val c = parseSemverTriple(currentVersion) ?: return false
    return compareSemver(l, c) > 0
}

fun extractSha256Digest(raw: String?): String? {
    val trimmed = raw?.trim().orEmpty()
    if (trimmed.isEmpty()) return null
    val candidate = trimmed.removePrefix("sha256:").removePrefix("SHA256:").trim()
    return candidate.lowercase().takeIf { shaHexRegex.matches(it) }
}

fun isSafeHttpsUrl(raw: String?): Boolean {
    val s = raw?.trim().orEmpty()
    return s.startsWith("https://") && s.length > 10
}

fun buildUpToDateInfo(
    currentVersion: String,
    currentVersionCode: Int,
    message: String = "当前已是最新版本（v$currentVersion），GitHub 官方仓库暂无更高版本发布。",
    signature: String? = null,
    signatureVerified: Boolean = false,
): AppUpdateInfo = AppUpdateInfo(
    currentVersion = currentVersion,
    currentVersionCode = currentVersionCode,
    latestVersion = currentVersion,
    latestVersionCode = currentVersionCode,
    updateAvailable = false,
    pubDate = null,
    releaseNotes = null,
    apkDownloadUrl = null,
    releasePageUrl = OfficialUpdateChannel.DEFAULT_RELEASES_PAGE_URL,
    expectedSha256 = null,
    apkSizeBytes = null,
    message = message,
    signature = signature,
    signatureVerified = signatureVerified,
)

/**
 * Parses either MemoWeave unified `latest.json` (reading `platforms["android-arm64-v8a"]` / `android`)
 * or raw GitHub Releases API JSON (`tag_name`, `assets`, `body`, `html_url`).
 */
fun parseAndroidUpdatePayload(
    rawJson: String,
    currentVersion: String,
    currentVersionCode: Int,
    pubKeyB64: String = OfficialUpdateChannel.OFFICIAL_ED25519_PUBKEY_B64,
): AppUpdateInfo {
    val root = jsonParser.parseToJsonElement(rawJson).jsonObject

    // 1. Unified MemoWeave latest.json format
    val platforms = root["platforms"] as? JsonObject
    if (platforms != null || root["version"] != null) {
        val topVer = normalizeVersionTag(root["version"]?.jsonPrimitive?.contentOrNull)
        val topUrl = root["url"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf(::isSafeHttpsUrl)
        val topSha = extractSha256Digest(root["sha256"]?.jsonPrimitive?.contentOrNull)
        val topSig = root["signature"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }

        val androidEntry = (platforms?.get("android-arm64-v8a") as? JsonObject)
            ?: (platforms?.get("android") as? JsonObject)
            ?: (root["android"] as? JsonObject)
        if (androidEntry == null) {
            val topSigVerified = if (topVer.isNotEmpty() && topUrl != null && topSha != null && topSig != null) {
                Ed25519ManifestVerifier.verifyBase64(
                    pubKeyB64,
                    topVer,
                    topSha,
                    topUrl,
                    topSig,
                )
            } else {
                false
            }
            return buildUpToDateInfo(
                currentVersion = currentVersion,
                currentVersionCode = currentVersionCode,
                message = "当前已是最新手机端版本（v$currentVersion），最新桌面发布未包含手机端更新包。",
                signature = topSig,
                signatureVerified = topSigVerified,
            )
        }
        val latestVer = normalizeVersionTag(
            androidEntry["version"]?.jsonPrimitive?.contentOrNull
                ?: root["android_version"]?.jsonPrimitive?.contentOrNull
                ?: root["version"]?.jsonPrimitive?.contentOrNull,
        ).ifEmpty { currentVersion }
        val latestCode = androidEntry["version_code"]?.jsonPrimitive?.intOrNull
        val apkUrl = androidEntry["url"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf(::isSafeHttpsUrl)
        val sha = extractSha256Digest(androidEntry["sha256"]?.jsonPrimitive?.contentOrNull)
        val androidSig = androidEntry["signature"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }
        val (effectiveSig, sigVerified) = when {
            androidSig != null -> {
                val ok = apkUrl != null && sha != null && Ed25519ManifestVerifier.verifyBase64(
                    pubKeyB64,
                    latestVer,
                    sha,
                    apkUrl,
                    androidSig,
                )
                androidSig to ok
            }
            topSig != null && apkUrl != null && sha != null && Ed25519ManifestVerifier.verifyBase64(
                pubKeyB64,
                latestVer,
                sha,
                apkUrl,
                topSig,
            ) -> topSig to true
            else -> null to false
        }
        val sizeBytes = androidEntry["size_bytes"]?.jsonPrimitive?.longOrNull
        val notes = androidEntry["notes"]?.jsonPrimitive?.contentOrNull
            ?: root["notes"]?.jsonPrimitive?.contentOrNull
        val pubDate = root["pub_date"]?.jsonPrimitive?.contentOrNull
        val newer = isNewerAndroidVersion(latestVer, latestCode, currentVersion, currentVersionCode)
        return AppUpdateInfo(
            currentVersion = currentVersion,
            currentVersionCode = currentVersionCode,
            latestVersion = latestVer,
            latestVersionCode = latestCode,
            updateAvailable = newer,
            pubDate = pubDate,
            releaseNotes = notes,
            apkDownloadUrl = apkUrl,
            releasePageUrl = OfficialUpdateChannel.DEFAULT_RELEASES_PAGE_URL,
            expectedSha256 = sha,
            apkSizeBytes = sizeBytes,
            message = if (newer) "发现手机端新版本 v$latestVer（当前 v$currentVersion）"
            else "当前已是最新版本（v$currentVersion）",
            signature = effectiveSig,
            signatureVerified = sigVerified,
        )
    }

    // 2. GitHub Releases API JSON format
    val tagName = root["tag_name"]?.jsonPrimitive?.contentOrNull.orEmpty()
    val htmlUrl = root["html_url"]?.jsonPrimitive?.contentOrNull?.takeIf(::isSafeHttpsUrl)
        ?: OfficialUpdateChannel.DEFAULT_RELEASES_PAGE_URL
    val body = root["body"]?.jsonPrimitive?.contentOrNull
    val pubDate = root["published_at"]?.jsonPrimitive?.contentOrNull
    val assets = root["assets"]?.jsonArray?.mapNotNull { it as? JsonObject }.orEmpty()
    val apkAsset = assets.firstOrNull { asset ->
        val name = asset["name"]?.jsonPrimitive?.contentOrNull.orEmpty().lowercase()
        name.endsWith(".apk") && name.contains("arm64")
    } ?: assets.firstOrNull { asset ->
        asset["name"]?.jsonPrimitive?.contentOrNull.orEmpty().lowercase().endsWith(".apk")
    }

    if (apkAsset == null) {
        return buildUpToDateInfo(
            currentVersion = currentVersion,
            currentVersionCode = currentVersionCode,
            message = "当前已是最新手机端版本（v$currentVersion），GitHub 最新 Release 未附带 Android APK。",
        )
    }

    val apkName = apkAsset["name"]?.jsonPrimitive?.contentOrNull.orEmpty()
    val apkUrl = apkAsset["browser_download_url"]?.jsonPrimitive?.contentOrNull?.takeIf(::isSafeHttpsUrl)
    val sha = extractSha256Digest(apkAsset["digest"]?.jsonPrimitive?.contentOrNull)
    val sizeBytes = apkAsset["size"]?.jsonPrimitive?.longOrNull
    val inferredVersion = apkVersionRegex.find(apkName)?.groupValues?.getOrNull(1)
        ?: normalizeVersionTag(tagName).takeIf { parseSemverTriple(it) != null }
        ?: currentVersion
    val newer = isNewerAndroidVersion(inferredVersion, null, currentVersion, currentVersionCode)
    return AppUpdateInfo(
        currentVersion = currentVersion,
        currentVersionCode = currentVersionCode,
        latestVersion = inferredVersion,
        latestVersionCode = null,
        updateAvailable = newer,
        pubDate = pubDate,
        releaseNotes = body,
        apkDownloadUrl = apkUrl,
        releasePageUrl = htmlUrl,
        expectedSha256 = sha,
        apkSizeBytes = sizeBytes,
        message = if (newer) "发现手机端新版本 v$inferredVersion（当前 v$currentVersion）"
        else "当前已是最新版本（v$currentVersion）",
    )
}
