package memoweave.update

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import memoweave.BuildConfig
import memoweave.MainActivity
import memoweave.R
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean

data class AppUpdateUiState(
    val autoCheckEnabled: Boolean = true,
    val checking: Boolean = false,
    val downloading: Boolean = false,
    val downloadProgress: Int = 0,
    val info: AppUpdateInfo? = null,
    val downloadedApkPath: String? = null,
    val dismissedVersion: String? = null,
    val lastCheckedAtMs: Long = 0L,
    val error: String? = null,
    val statusNotice: String? = null,
    val mirrorMode: String = "auto",
    val activeMirrorLabel: String = "自动优选（中国大陆加速）",
    val activeMirrorLatencyMs: Long? = null,
    val mirrorNodes: List<MirrorNodeInfo> = DownloadMirrorRouter.builtinNodes,
    val probingMirrors: Boolean = false,
) {
    val hasPendingUpdate: Boolean
        get() = info?.updateAvailable == true && !info.latestVersion.isBlank()

    val bannerVisible: Boolean
        get() {
            val latest = normalizeVersionTag(info?.latestVersion)
            if (!hasPendingUpdate || latest.isEmpty()) return false
            val dismissed = normalizeVersionTag(dismissedVersion)
            return dismissed.isEmpty() || latest != dismissed
        }
}

object AppUpdateManager {
    private const val PREFS_NAME = "memoweave-app-update"
    private const val KEY_AUTO_CHECK = "auto_check_enabled"
    private const val KEY_DISMISSED_VER = "dismissed_version"
    private const val KEY_LAST_CHECKED_MS = "last_checked_at_ms"
    private const val KEY_NOTIFIED_VER = "notified_version"
    private const val AUTO_CHECK_INTERVAL_MS = 6L * 60L * 60L * 1000L
    private const val NOTIF_CHANNEL_ID = "memoweave_app_updates"
    private const val NOTIF_ID = 4409

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val initialized = AtomicBoolean(false)
    private val checkInFlight = AtomicBoolean(false)
    private val downloadInFlight = AtomicBoolean(false)

    private val mutableState = MutableStateFlow(AppUpdateUiState())
    val state = mutableState.asStateFlow()

    fun ensureLoaded(context: Context) {
        if (!initialized.compareAndSet(false, true)) return
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val nodes = DownloadMirrorRouter.loadCatalog(context, allowRemoteRefresh = false)
        val mode = DownloadMirrorRouter.readMode(context)
        val (activeLabel, activeLat) = DownloadMirrorRouter.currentActiveLabel(context, nodes)
        mutableState.update {
            it.copy(
                autoCheckEnabled = prefs.getBoolean(KEY_AUTO_CHECK, true),
                dismissedVersion = prefs.getString(KEY_DISMISSED_VER, null),
                lastCheckedAtMs = prefs.getLong(KEY_LAST_CHECKED_MS, 0L),
                mirrorMode = mode,
                activeMirrorLabel = activeLabel,
                activeMirrorLatencyMs = activeLat,
                mirrorNodes = nodes,
            )
        }
    }

    fun setMirrorMode(context: Context, mode: String, customPrefix: String? = null) {
        ensureLoaded(context)
        DownloadMirrorRouter.saveMode(context, mode, customPrefix)
        val nodes = DownloadMirrorRouter.loadCatalog(context, allowRemoteRefresh = false)
        val (activeLabel, activeLat) = DownloadMirrorRouter.currentActiveLabel(context, nodes)
        mutableState.update {
            it.copy(
                mirrorMode = mode,
                activeMirrorLabel = activeLabel,
                activeMirrorLatencyMs = activeLat,
                mirrorNodes = nodes,
                statusNotice = "下载加速模式已切换：$activeLabel",
            )
        }
        if (mode == "auto") {
            probeMirrors(context)
        }
    }

    fun probeMirrors(context: Context) {
        ensureLoaded(context)
        val appCtx = context.applicationContext
        mutableState.update { it.copy(probingMirrors = true) }
        scope.launch {
            runCatching {
                val (nodes, snap) = DownloadMirrorRouter.probeNodes(appCtx, force = true)
                val (activeLabel, activeLat) = DownloadMirrorRouter.currentActiveLabel(appCtx, nodes, snap)
                mutableState.update {
                    it.copy(
                        probingMirrors = false,
                        mirrorNodes = nodes,
                        activeMirrorLabel = activeLabel,
                        activeMirrorLatencyMs = activeLat,
                        statusNotice = "已优选下载节点：$activeLabel${activeLat?.let { ms -> "（${ms}ms）" } ?: ""}",
                    )
                }
            }.onFailure {
                mutableState.update { it.copy(probingMirrors = false) }
            }
        }
    }

    fun setAutoCheckEnabled(context: Context, enabled: Boolean) {
        ensureLoaded(context)
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_AUTO_CHECK, enabled)
            .apply()
        mutableState.update {
            it.copy(
                autoCheckEnabled = enabled,
                statusNotice = if (enabled) "已开启自动检查并推送新版本" else "已关闭自动检查，仍可随时手动检查",
            )
        }
    }

    fun dismissCurrentVersion(context: Context) {
        ensureLoaded(context)
        val latest = normalizeVersionTag(mutableState.value.info?.latestVersion)
        if (latest.isEmpty()) return
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_DISMISSED_VER, latest)
            .apply()
        mutableState.update { it.copy(dismissedVersion = latest) }
    }

    fun checkIfDueInBackground(context: Context) {
        ensureLoaded(context)
        val snap = mutableState.value
        if (!snap.autoCheckEnabled) return
        val now = System.currentTimeMillis()
        if (snap.lastCheckedAtMs > 0L && now - snap.lastCheckedAtMs < AUTO_CHECK_INTERVAL_MS) return
        checkForUpdates(context, silent = true)
    }

    fun checkForUpdates(context: Context, silent: Boolean = false) {
        ensureLoaded(context)
        if (!checkInFlight.compareAndSet(false, true)) return
        val appCtx = context.applicationContext
        mutableState.update {
            it.copy(
                checking = true,
                error = if (silent) it.error else null,
                statusNotice = if (silent) it.statusNotice else null,
            )
        }
        scope.launch {
            try {
                val info = fetchLatestUpdateInfo(
                    context = appCtx,
                    currentVersion = BuildConfig.VERSION_NAME,
                    currentVersionCode = BuildConfig.VERSION_CODE,
                )
                val now = System.currentTimeMillis()
                val prefs = appCtx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                prefs.edit().putLong(KEY_LAST_CHECKED_MS, now).apply()
                val nodes = DownloadMirrorRouter.loadCatalog(appCtx, allowRemoteRefresh = false)
                val (activeLabel, activeLat) = DownloadMirrorRouter.currentActiveLabel(appCtx, nodes)
                mutableState.update {
                    it.copy(
                        checking = false,
                        info = info,
                        lastCheckedAtMs = now,
                        activeMirrorLabel = info.mirrorNodeLabel ?: activeLabel,
                        activeMirrorLatencyMs = activeLat,
                        error = null,
                        statusNotice = if (!silent) info.message else it.statusNotice,
                    )
                }
                if (info.updateAvailable) {
                    val ver = normalizeVersionTag(info.latestVersion)
                    val alreadyNotified = prefs.getString(KEY_NOTIFIED_VER, null)
                    if (ver.isNotEmpty() && ver != alreadyNotified) {
                        prefs.edit().putString(KEY_NOTIFIED_VER, ver).apply()
                        postUpdatePushNotification(appCtx, info)
                    }
                }
            } catch (e: Exception) {
                mutableState.update {
                    it.copy(
                        checking = false,
                        error = if (silent) it.error else "检查更新失败：${e.message ?: "请检查网络连接"}",
                    )
                }
            } finally {
                checkInFlight.set(false)
            }
        }
    }

    internal sealed class ApkDownloadOutcome {
        data class ReadyToInstall(
            val apkFile: File,
            val routeLabel: String,
            val verifiedSha256: String,
        ) : ApkDownloadOutcome()

        data class RefusedBrowserFallback(
            val reasonMessage: String,
            val releasePageUrl: String,
        ) : ApkDownloadOutcome()
    }

    internal fun computeFileSha256Hex(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buf = ByteArray(32 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    internal fun downloadAndVerifyApk(
        info: AppUpdateInfo,
        updatesDir: File,
        routesProvider: (String) -> List<ResolvedMirrorRoute>,
        routeDownloader: (route: ResolvedMirrorRoute, partFile: File, onProgress: (Int) -> Unit) -> Unit,
        onRouteChanged: (ResolvedMirrorRoute, Int) -> Unit = { _, _ -> },
        onProgress: (Int) -> Unit = {},
        onLaunchInstaller: (File, String) -> Unit,
    ): ApkDownloadOutcome {
        val preflight = evaluateInAppInstallPreflight(info)
        if (preflight is InAppInstallPreflight.RefusedOpenBrowser) {
            return ApkDownloadOutcome.RefusedBrowserFallback(
                reasonMessage = preflight.reasonMessage,
                releasePageUrl = preflight.releasePageUrl,
            )
        }
        val allowed = preflight as InAppInstallPreflight.Allowed
        updatesDir.mkdirs()
        val partFile = File(updatesDir, "memoweave-update.apk.part")
        val finalFile = File(updatesDir, "memoweave-update.apk")
        if (partFile.exists()) partFile.delete()

        val routes = routesProvider(allowed.apkDownloadUrl).filter { route ->
            // Defense in depth: non-direct mirror routes require both verified signature and 64-hex SHA-256.
            route.isDirect || (info.signatureVerified && extractSha256Digest(info.expectedSha256) != null)
        }
        var succeededRoute: ResolvedMirrorRoute? = null
        var verifiedSha: String? = null
        var lastErr: Exception? = null
        for ((idx, route) in routes.withIndex()) {
            try {
                onRouteChanged(route, idx)
                routeDownloader(route, partFile, onProgress)
                if (!partFile.isFile) {
                    lastErr = IllegalStateException("未找到已下载的安装包临时文件")
                    continue
                }
                val actualSha = computeFileSha256Hex(partFile)
                if (!actualSha.equals(allowed.expectedSha256, ignoreCase = true)) {
                    partFile.delete()
                    lastErr = IllegalStateException(
                        if (idx < routes.lastIndex) {
                            "镜像文件 SHA-256 校验失败，正在切换备用节点..."
                        } else {
                            "安装包 SHA-256 校验不匹配，已删除临时文件并取消安装"
                        },
                    )
                    if (idx < routes.lastIndex) {
                        onProgress(0)
                    }
                    continue
                }
                succeededRoute = route
                verifiedSha = actualSha
                break
            } catch (e: Exception) {
                lastErr = e
            }
        }
        if (succeededRoute == null || verifiedSha == null) {
            partFile.delete()
            throw lastErr ?: IllegalStateException("所有加速节点与官方源均下载失败")
        }
        if (finalFile.exists()) finalFile.delete()
        if (!partFile.renameTo(finalFile)) {
            partFile.delete()
            throw IllegalStateException("无法保存已下载的 APK")
        }
        onLaunchInstaller(finalFile, succeededRoute.nodeLabel)
        return ApkDownloadOutcome.ReadyToInstall(
            apkFile = finalFile,
            routeLabel = succeededRoute.nodeLabel,
            verifiedSha256 = verifiedSha,
        )
    }

    private fun downloadRouteToFile(
        route: ResolvedMirrorRoute,
        partFile: File,
        expectedSizeBytes: Long?,
        onProgress: (Int) -> Unit,
    ) {
        val existingBytes = if (partFile.exists()) partFile.length() else 0L
        val headers = if (existingBytes > 0L) {
            mapOf("Range" to "bytes=$existingBytes-")
        } else {
            emptyMap()
        }
        val conn = openSecureConnection(route.url, headers)
        val status = conn.responseCode
        if (status == 416 && existingBytes > 0L) {
            conn.disconnect()
            return
        }
        if (status !in listOf(200, 206)) {
            conn.disconnect()
            throw IllegalStateException("HTTP $status")
        }
        val append = status == 206 && existingBytes > 0L
        var readTotal = if (append) existingBytes else 0L
        val contentLen = conn.contentLengthLong
        val totalBytes = when {
            append && contentLen > 0L -> existingBytes + contentLen
            !append && contentLen > 0L -> contentLen
            else -> expectedSizeBytes ?: -1L
        }
        try {
            conn.inputStream.use { input ->
                java.io.FileOutputStream(partFile, append).use { out ->
                    val buf = ByteArray(32 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        out.write(buf, 0, n)
                        readTotal += n
                        if (totalBytes > 0L) {
                            val pct = ((readTotal * 100L) / totalBytes).toInt().coerceIn(0, 99)
                            onProgress(pct)
                        }
                    }
                }
            }
        } finally {
            conn.disconnect()
        }
    }

    fun downloadAndInstall(context: Context) {
        ensureLoaded(context)
        val info = mutableState.value.info ?: return
        val preflight = evaluateInAppInstallPreflight(info)
        if (preflight is InAppInstallPreflight.RefusedOpenBrowser) {
            mutableState.update {
                it.copy(
                    downloading = false,
                    error = preflight.reasonMessage,
                    statusNotice = null,
                )
            }
            return
        }
        if (!downloadInFlight.compareAndSet(false, true)) return
        val appCtx = context.applicationContext
        mutableState.update {
            it.copy(
                downloading = true,
                downloadProgress = 0,
                error = null,
                statusNotice = "正在准备下载已校验的官方更新包…",
            )
        }
        scope.launch {
            try {
                val updatesDir = File(appCtx.cacheDir, "updates").apply { mkdirs() }
                val outcome = downloadAndVerifyApk(
                    info = info,
                    updatesDir = updatesDir,
                    routesProvider = { apkUrl ->
                        DownloadMirrorRouter.buildRoutesForUrl(appCtx, apkUrl, allowProbe = true)
                    },
                    routeDownloader = { route, partFile, onProgress ->
                        downloadRouteToFile(route, partFile, info.apkSizeBytes, onProgress)
                    },
                    onRouteChanged = { route, idx ->
                        val resuming = idx > 0 && File(updatesDir, "memoweave-update.apk.part").length() > 0L
                        val notice = when {
                            idx == 0 -> "正在通过 ${route.nodeLabel} 下载更新包…"
                            resuming -> "已自动切换至 ${route.nodeLabel} 断点续传…"
                            else -> "已自动切换至 ${route.nodeLabel} 重新下载…"
                        }
                        mutableState.update {
                            it.copy(
                                activeMirrorLabel = route.nodeLabel,
                                statusNotice = notice,
                            )
                        }
                    },
                    onProgress = { pct ->
                        mutableState.update { it.copy(downloadProgress = pct) }
                    },
                    onLaunchInstaller = { finalFile, routeLabel ->
                        mutableState.update {
                            it.copy(
                                downloading = false,
                                downloadProgress = 100,
                                downloadedApkPath = finalFile.absolutePath,
                                statusNotice = "已通过 $routeLabel 下载并校验完成，正在拉起安装程序…",
                            )
                        }
                        launchApkInstaller(appCtx, finalFile)
                    },
                )
                if (outcome is ApkDownloadOutcome.RefusedBrowserFallback) {
                    mutableState.update {
                        it.copy(
                            downloading = false,
                            error = outcome.reasonMessage,
                            statusNotice = null,
                        )
                    }
                }
            } catch (e: Exception) {
                mutableState.update {
                    it.copy(
                        downloading = false,
                        error = "下载或安装失败：${e.message ?: "请尝试打开 GitHub 页面下载"}",
                    )
                }
            } finally {
                downloadInFlight.set(false)
            }
        }
    }

    fun openReleasePage(context: Context) {
        val url = mutableState.value.info?.releasePageUrl?.takeIf(::isSafeHttpsUrl)
            ?: OfficialUpdateChannel.DEFAULT_RELEASES_PAGE_URL
        runCatching {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(intent)
        }
    }

    private fun launchApkInstaller(appCtx: Context, apkFile: File) {
        if (!appCtx.packageManager.canRequestPackageInstalls()) {
            mutableState.update {
                it.copy(statusNotice = "请在系统设置中允许织记安装更新包，授权后再次点击安装。")
            }
            runCatching {
                val permIntent = Intent(
                    Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:${appCtx.packageName}"),
                ).apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
                appCtx.startActivity(permIntent)
            }
            return
        }
        val uri = FileProvider.getUriForFile(appCtx, "${appCtx.packageName}.fileprovider", apkFile)
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        appCtx.startActivity(installIntent)
    }

    internal fun resolveLatestUpdateFromRoutes(
        routes: List<ResolvedMirrorRoute>,
        currentVersion: String,
        currentVersionCode: Int,
        httpGet: (String) -> Pair<Int, String?>,
        fallbackReleasesApiUrl: String = OfficialUpdateChannel.DEFAULT_RELEASES_API_URL,
        pubKeyB64: String = OfficialUpdateChannel.OFFICIAL_ED25519_PUBKEY_B64,
    ): AppUpdateInfo {
        for (route in routes) {
            val res = runCatching { httpGet(route.url) }.getOrNull() ?: continue
            if (res.first in 200..299 && res.second != null) {
                val parsed = runCatching {
                    parseAndroidUpdatePayload(
                        rawJson = res.second!!,
                        currentVersion = currentVersion,
                        currentVersionCode = currentVersionCode,
                        pubKeyB64 = pubKeyB64,
                    )
                }.getOrNull() ?: continue
                // Reject invalid/tampered signatures from any source (including direct).
                if (parsed.signature != null && !parsed.signatureVerified) {
                    continue
                }
                // Unconditionally reject ALL non-direct mirror responses unless Ed25519 signature verified,
                // so a compromised mirror returning unsigned {"version":"0.1.0","platforms":{}} cannot freeze updates.
                if (!route.isDirect && !parsed.signatureVerified) {
                    continue
                }
                return parsed.copy(
                    mirrorNodeLabel = route.nodeLabel,
                    message = "${parsed.message}（节点：${route.nodeLabel}）",
                )
            }
        }
        val fallback = httpGet(fallbackReleasesApiUrl)
        if (fallback.first == 404) {
            return buildUpToDateInfo(currentVersion, currentVersionCode)
        }
        if (fallback.first in 200..299 && fallback.second != null) {
            return parseAndroidUpdatePayload(
                rawJson = fallback.second!!,
                currentVersion = currentVersion,
                currentVersionCode = currentVersionCode,
                pubKeyB64 = pubKeyB64,
            ).copy(mirrorNodeLabel = "GitHub 官方 API")
        }
        throw IllegalStateException("HTTP ${fallback.first}")
    }

    private fun fetchLatestUpdateInfo(
        context: Context,
        currentVersion: String,
        currentVersionCode: Int,
    ): AppUpdateInfo {
        val routes = DownloadMirrorRouter.buildRoutesForUrl(
            context,
            OfficialUpdateChannel.DEFAULT_FEED_URL,
            allowProbe = true,
        )
        return resolveLatestUpdateFromRoutes(
            routes = routes,
            currentVersion = currentVersion,
            currentVersionCode = currentVersionCode,
            httpGet = ::httpGetJson,
        )
    }

    private fun httpGetJson(url: String): Pair<Int, String?> {
        val conn = openSecureConnection(
            url,
            mapOf(
                "Accept" to "application/vnd.github+json, application/json",
                "X-GitHub-Api-Version" to "2022-11-28",
            ),
        )
        return try {
            val code = conn.responseCode
            val body = if (code in 200..299) {
                conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
            } else {
                null
            }
            code to body
        } finally {
            conn.disconnect()
        }
    }

    private fun openSecureConnection(
        urlStr: String,
        headers: Map<String, String> = emptyMap(),
    ): HttpURLConnection {
        var current = urlStr
        repeat(5) {
            val conn = (URL(current).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = 12_000
                readTimeout = 25_000
                requestMethod = "GET"
                setRequestProperty("User-Agent", "MemoWeave-Android/${BuildConfig.VERSION_NAME}")
                headers.forEach { (k, v) -> setRequestProperty(k, v) }
            }
            val code = conn.responseCode
            if (code in listOf(301, 302, 303, 307, 308)) {
                val loc = conn.getHeaderField("Location")
                conn.disconnect()
                if (loc.isNullOrBlank() || !loc.startsWith("https://")) {
                    throw IllegalStateException("不安全的重定向地址")
                }
                current = loc
            } else {
                return conn
            }
        }
        throw IllegalStateException("重定向次数过多")
    }

    private fun postUpdatePushNotification(appCtx: Context, info: AppUpdateInfo) {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(appCtx, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val nm = appCtx.getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            NOTIF_CHANNEL_ID,
            "软件更新推送",
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = "发现织记手机端新版本时自动推送通知"
        }
        nm.createNotificationChannel(channel)
        val tapIntent = Intent(appCtx, MainActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        }
        val pi = PendingIntent.getActivity(
            appCtx,
            NOTIF_ID,
            tapIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = NotificationCompat.Builder(appCtx, NOTIF_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_memoweave_mic)
            .setContentTitle("发现织记新版本 v${info.latestVersion}")
            .setContentText("点击打开织记查看更新说明并一键升级")
            .setAutoCancel(true)
            .setContentIntent(pi)
            .build()
        nm.notify(NOTIF_ID, notif)
    }
}
