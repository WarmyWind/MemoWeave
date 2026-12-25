package memoweave.sync

import android.content.Context
import android.net.ConnectivityManager
import android.os.SystemClock
import androidx.work.*
import memoweave.contracts.SourceRef
import memoweave.syncwire.TimelineDay
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.*
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

object SyncCoordinator {
    const val CAPTURE_CONTROL_INTERVAL_MS = 15_000L
    private val busy=AtomicBoolean(false)
    private val generation=AtomicLong(0)
    private val socket=AtomicReference<AutoCloseable?>(null)
    private val worker=Executors.newSingleThreadExecutor {Thread(it,"memoweave-sync").apply {isDaemon=true}}
    private val chatWorker=Executors.newSingleThreadExecutor {Thread(it,"memoweave-chat-sync").apply {isDaemon=true}}
    private val receiptScheduler=Executors.newSingleThreadScheduledExecutor {Thread(it,"memoweave-receipt-poll").apply {isDaemon=true}}
    private val pendingUpload=AtomicReference<java.util.concurrent.ScheduledFuture<*>?>(null)
    private val connection = ReentrantLock()
    private val capturePollQueued = AtomicBoolean(false)
    private val nextCapturePollMs = AtomicLong(0)
    private var capturePollDelayMs = CAPTURE_CONTROL_INTERVAL_MS
    private var captureControlClient: NativeSyncClient? = null
    private val statusPushPending = AtomicBoolean(false)
    private val statusPushScheduled = AtomicBoolean(false)
    private val statusPushRetries = AtomicInteger(0)
    private val silentSweepQueued = AtomicBoolean(false)

    internal fun <T> tryConnection(run: () -> T): T? {
        if (!connection.tryLock()) return null
        return try { run() } finally { connection.unlock() }
    }

    fun requestCaptureControl(context: Context, stillRecording: () -> Boolean) {
        if (busy.get() || SystemClock.elapsedRealtime() < nextCapturePollMs.get() || !capturePollQueued.compareAndSet(false, true)) return
        val app = context.applicationContext
        worker.execute {
            try {
                if (busy.get() || !stillRecording() || app.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) return@execute
                if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return@execute
                val heartbeatDecision = SyncPowerAndNetworkPolicy.evaluateCaptureControlHeartbeat(
                    SyncPowerAndNetworkPolicy.inspect(app),
                )
                if (!heartbeatDecision.shouldPollControl) {
                    nextCapturePollMs.set(SystemClock.elapsedRealtime() + heartbeatDecision.intervalMs)
                    return@execute
                }
                val exchanged = tryConnection {
                    val client = captureControlClient ?: NativeSyncClient(app).also { captureControlClient = it }
                    client.refreshControls()
                }
                if (exchanged != null) {
                    capturePollDelayMs = heartbeatDecision.intervalMs
                    nextCapturePollMs.set(SystemClock.elapsedRealtime() + capturePollDelayMs)
                    if (exchanged) schedule(app)
                }
            } catch (_: Exception) {
                capturePollDelayMs = (capturePollDelayMs * 2).coerceAtMost(120_000L)
                nextCapturePollMs.set(SystemClock.elapsedRealtime() + capturePollDelayMs)
            } finally {
                capturePollQueued.set(false)
            }
        }
    }

    /**
     * Immediately pushes the phone's current capture phase (e.g. Stopped/Paused/Active/Unavailable)
     * to the paired Desktop over LAN. Safe to invoke after CaptureService.stopSelf() via applicationContext,
     * never crashes when offline/unpaired, and coalesces cleanly with any in-flight sync.
     */
    fun pushCaptureStatusNow(context: Context) {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return
        statusPushPending.set(true)
        statusPushRetries.set(0)
        drainCaptureStatusPush(app, delayMs = 0L)
    }

    private fun drainCaptureStatusPush(app: Context, delayMs: Long) {
        if (!statusPushScheduled.compareAndSet(false, true)) return
        val submit: () -> Unit = {
            worker.execute {
                statusPushScheduled.set(false)
                if (!statusPushPending.getAndSet(false)) return@execute
                if (app.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) return@execute
                if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return@execute
                if (busy.get()) {
                    statusPushPending.set(true)
                    return@execute
                }
                try {
                    val exchanged = tryConnection {
                        val client = captureControlClient ?: NativeSyncClient(app).also { captureControlClient = it }
                        client.refreshControls()
                    }
                    if (exchanged == null) {
                        if (statusPushRetries.incrementAndGet() <= 5) {
                            statusPushPending.set(true)
                            drainCaptureStatusPush(app, delayMs = 400L)
                        }
                        return@execute
                    }
                    statusPushRetries.set(0)
                    capturePollDelayMs = CAPTURE_CONTROL_INTERVAL_MS
                    nextCapturePollMs.set(SystemClock.elapsedRealtime() + capturePollDelayMs)
                    if (exchanged) schedule(app)
                } catch (_: Exception) {
                    // Best-effort status push when offline or desktop listener is closed.
                }
                if (statusPushPending.get()) {
                    drainCaptureStatusPush(app, delayMs = 150L)
                }
            }
        }
        if (delayMs <= 0L) {
            submit()
        } else {
            receiptScheduler.schedule(submit, delayMs, TimeUnit.MILLISECONDS)
        }
    }
    internal const val POST_PAIR_SYNC_PENDING_MESSAGE = "已配对成功，正在等待首次同步（可点击「立即同步」刷新）"
    internal const val POST_PAIR_SYNC_RETRY_DELAY_MS = 250L

    internal data class PostPairInitialSyncOutcome(
        val synced: Boolean,
        val attempts: Int,
        val message: String?,
    )

    internal fun executePostPairInitialSync(
        retryDelayMs: Long = POST_PAIR_SYNC_RETRY_DELAY_MS,
        isCurrent: () -> Boolean = { true },
        sleep: (Long) -> Unit = { Thread.sleep(it) },
        runSync: () -> UnifiedSyncReport?,
    ): PostPairInitialSyncOutcome {
        var attempts = 0
        var lastError: Throwable? = null
        while (attempts < 2 && isCurrent()) {
            if (attempts > 0 && retryDelayMs > 0L) {
                try {
                    sleep(retryDelayMs)
                } catch (_: InterruptedException) {
                    Thread.currentThread().interrupt()
                    break
                }
                if (!isCurrent()) break
            }
            attempts++
            val res = runCatching { runSync() }
            if (res.isSuccess) {
                val report = res.getOrNull()
                if (report != null && report.anyOk && !report.hostUnreachable) {
                    return PostPairInitialSyncOutcome(
                        synced = true,
                        attempts = attempts,
                        message = null,
                    )
                }
                lastError = report?.lastError
            } else {
                lastError = res.exceptionOrNull()
            }
        }
        if (!isCurrent()) {
            return PostPairInitialSyncOutcome(synced = false, attempts = attempts, message = null)
        }
        val calmMessage = formatUserFacingSyncError(
            cause = lastError ?: IllegalStateException("post-pair initial sync pending"),
            isShortCode = false,
            isPairing = false,
            pairingAlreadySucceeded = true,
        )
        return PostPairInitialSyncOutcome(
            synced = false,
            attempts = attempts,
            message = calmMessage,
        )
    }

    internal fun formatUserFacingSyncError(
        cause: Throwable,
        isShortCode: Boolean = false,
        isPairing: Boolean = false,
        pairingAlreadySucceeded: Boolean = false,
    ): String {
        if (pairingAlreadySucceeded) {
            return POST_PAIR_SYNC_PENDING_MESSAGE
        }
        val effectiveShortCode = isShortCode && isPairing
        val cleanChinese = sanitizeChineseUserMessage(cause.message)
        return when (cause) {
            is java.net.SocketTimeoutException ->
                "连接电脑超时，请确认手机与电脑在同一 Wi-Fi 且电脑已开启局域网监听"
            is java.net.ConnectException ->
                "无法连接到电脑，请确认手机与电脑在同一 Wi-Fi 且电脑已开启局域网监听"
            is java.net.NoRouteToHostException, is java.net.UnknownHostException ->
                "无法访问局域网中的电脑，请确认手机与电脑连接在同一 Wi-Fi"
            is javax.net.ssl.SSLException -> when {
                effectiveShortCode -> "6 位同步码无效、已过期或安全校验未通过，请在电脑端重新获取后重试"
                isPairing -> "配对安全校验未通过，二维码或配对码可能已过期，请在电脑端重新生成"
                else -> "安全连接校验未通过，如电脑已重装或切换，请点击「重新配对 / 切换电脑」"
            }
            is java.io.EOFException -> when {
                effectiveShortCode -> "6 位同步码无效或已过期，请在电脑端重新获取后重试"
                isPairing -> "电脑已断开配对连接，二维码或配对码可能已过期，请重新生成后重试"
                else -> "与电脑的连接已中断，请稍后点击「立即同步」重试"
            }
            is java.io.IOException -> cleanChinese ?: when {
                effectiveShortCode -> "未在局域网找到电脑或连接中断，请确认手机与电脑在同一 Wi-Fi"
                isPairing -> "与电脑连接中断，请确认电脑已开启局域网监听且在同一 Wi-Fi 下"
                else -> "暂未完成同步，请确认电脑已开启局域网监听且在同一 Wi-Fi 下"
            }
            is kotlinx.serialization.SerializationException -> when {
                isPairing && !effectiveShortCode ->
                    "配对码格式无效，请在电脑「设置 → 采集与设备 → 手机配对与同步」重新生成"
                else ->
                    "同步数据格式校验失败，请确认手机与电脑客户端均为最新版本后重试"
            }
            is IllegalArgumentException -> cleanChinese ?: when {
                effectiveShortCode -> "同步状态或 6 位同步码校验未通过，请在电脑端重新获取后重试"
                isPairing -> "配对码或同步状态校验未通过，请在电脑「设置 → 采集与设备 → 手机配对与同步」重新生成"
                else -> "同步控制状态校验未通过，请点击「立即同步」重试；若电脑已重装或重置，请重新配对"
            }
            is IllegalStateException -> cleanChinese ?: when {
                effectiveShortCode -> "电脑端暂未完成配对响应，请确认电脑已开启同步后重试"
                isPairing -> "配对流程未完成，请在电脑端重新生成配对信息后重试"
                else -> "同步流程未完成，请稍后点击「立即同步」重试"
            }
            else -> cleanChinese ?: when {
                effectiveShortCode -> "6 位同步码无效或已过期，请在电脑端重新获取后重试"
                isPairing -> "配对未完成，二维码或配对码可能已过期，请在电脑端重新生成"
                else -> "暂未完成同步，请确认电脑已开启局域网监听且在同一 Wi-Fi 下"
            }
        }
    }

    private fun sanitizeChineseUserMessage(raw: String?): String? {
        val trimmed = raw?.trim()?.takeIf { it.isNotEmpty() && it.length <= 160 } ?: return null
        if (trimmed.contains('\n') || trimmed.contains('\r')) return null
        val hasCjk = trimmed.any { ch -> ch in '\u4E00'..'\u9FFF' }
        if (!hasCjk) return null
        val technicalTokens = listOf(
            "Exception",
            "Error",
            "Throwable",
            "Failed requirement",
            "Check failed",
            "Required value was null",
            "java.",
            "kotlin.",
            "kotlinx.",
            "javax.",
            "android.",
        )
        if (technicalTokens.any { trimmed.contains(it, ignoreCase = true) }) return null
        return trimmed
    }

    fun refresh(context:Context) {
        val paired=context.getSharedPreferences("paired-host",Context.MODE_PRIVATE).contains("host")
        PhoneSyncView.update { current ->
            // UI-R3-05 / R42-03: Never clobber an active handshake or a visible sync failure detail with idle text.
            if (busy.get() || current.busy || current.pairing || current.pairingFingerprint != null || (paired && current.lastSyncFailed && current.text.isNotBlank())) {
                current.copy(paired = paired)
            } else {
                current.copy(
                    paired = paired,
                    text = if (paired) "已持久配对 · 离线照常收音，回局域网自动同步" else "尚未配对电脑",
                )
            }
        }
        ReceiptLedger(context).refresh()
        if (paired) BackgroundSyncScheduler.ensureScheduled(context)
    }
    fun pair(context:Context,code:String)=launch(context,code)
    fun pairWithShortCode(context: Context, rawCode: String) = launch(context, rawCode)
    fun sync(context:Context) = syncAllWithDesktop(context, silent = false)
    fun syncNow(context: Context) = syncAllWithDesktop(context, silent = false)
    fun refreshWork(context: Context, sources: List<SourceRef>) = launch(context, null, sources)
    fun refreshMobileWork(context: Context) = launch(context, null, mobileWork = true)
    fun refreshTimeline(context: Context, day: TimelineDay) = syncAllWithDesktop(context, day = day, silent = false)

    internal fun todayDay(): TimelineDay = TimelineDay(
        date = java.time.LocalDate.now().toString(),
        timezone = java.time.ZoneId.systemDefault().id,
    )

    fun discoverDesktopOnLan(
        context: Context,
        autoSyncIfPaired: Boolean = true,
        onComplete: ((Boolean, String) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        if (app.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) {
            onComplete?.invoke(false, "当前未连接局域网，请确认 Wi-Fi 已开启")
            return
        }
        chatWorker.execute {
            val pairedHost = runCatching { NativeSyncClient(app).paired() }.getOrNull()
            if (pairedHost != null) {
                val expectedId = pairedHost.primaryDeviceId
                val found = if (!expectedId.isNullOrBlank()) {
                    LanDesktopDiscovery.discoverDesktopOnLan(
                        expectedDeviceId = expectedId,
                        timeoutMs = 2000L,
                        context = app,
                        lastKnownEndpoint = pairedHost.endpoint,
                    )
                } else {
                    LanDesktopDiscovery.discoverDesktopOnLan(
                        expectedDeviceId = null,
                        timeoutMs = 2000L,
                        context = app,
                        lastKnownEndpoint = pairedHost.endpoint,
                    )
                }
                if (found != null) {
                    val relocation = LanDesktopDiscovery.applyEndpointRelocation(pairedHost, found)
                    val updated = if (relocation.matched && relocation.changed) {
                        runCatching { NativeSyncClient(app).updatePairedEndpoint(relocation.host.endpoint) }.getOrNull()
                    } else pairedHost
                    val ep = updated?.endpoint ?: found.endpoint
                    val note = if (relocation.changed) {
                        "已发现电脑「${found.hostName}」，地址已更新为 $ep"
                    } else {
                        "已确认局域网电脑「${found.hostName}」($ep) 在线"
                    }
                    if (autoSyncIfPaired && !busy.get()) sync(app)
                    onComplete?.invoke(true, note)
                    return@execute
                }
                val others = LanDesktopDiscovery.discoverAllDesktopsOnLan(context = app, timeoutMs = 1200L)
                val msg = if (others.isNotEmpty()) {
                    "发现局域网电脑「${others.first().hostName}」，但与已配对设备不同；如需切换请重新配对"
                } else {
                    "未在局域网发现已配对电脑，请确认电脑已开启局域网监听且在同一 Wi-Fi"
                }
                onComplete?.invoke(false, msg)
            } else {
                val found = LanDesktopDiscovery.discoverAllDesktopsOnLan(context = app, timeoutMs = 2000L)
                if (found.isNotEmpty()) {
                    val first = found.first()
                    onComplete?.invoke(true, "已发现电脑「${first.hostName}」(${first.endpoint})，可直接扫码或输入 6 位同步码一键连接")
                } else {
                    onComplete?.invoke(false, "未在局域网发现织记电脑端，请确认同一 Wi-Fi 并已开启局域网监听")
                }
            }
        }
    }

    fun refreshSchedule(
        context: Context,
        onComplete: ((Boolean, String) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) {
            onComplete?.invoke(false, "尚未配对电脑")
            return
        }
        chatWorker.execute {
            val result = runCatching {
                connection.withLock {
                    val client = NativeSyncClient(app)
                    requireNotNull(client.paired()) { "尚未配对电脑" }
                    client.queryMobileSchedule()
                }
            }
            result.fold(
                onSuccess = { snap ->
                    val policy = memoweave.capture.PerceptionScheduleRepository.get(app).current()
                    val msg = if (policy.syncedFromDesktop) {
                        "已与桌面端同步 · 修订 #${policy.revision}"
                    } else {
                        "已检查桌面端（修订 #${snap.revision}），本机配置更新"
                    }
                    onComplete?.invoke(true, msg)
                },
                onFailure = {
                    onComplete?.invoke(false, "暂无法同步时段，已保留本机配置")
                },
            )
        }
    }

    fun syncHotwords(
        context: Context,
        onComplete: ((Boolean, String) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) {
            onComplete?.invoke(false, "尚未配对电脑")
            return
        }
        chatWorker.execute {
            val result = runCatching {
                connection.withLock {
                    val client = NativeSyncClient(app)
                    requireNotNull(client.paired()) { "尚未配对电脑" }
                    client.syncMobileHotwords()
                }
            }
            result.fold(
                onSuccess = { snap ->
                    val cur = memoweave.capture.HotwordRepository.get(app).current()
                    val msg = if (!cur.dirty && cur.lastSyncedAtMs != null) {
                        "已与桌面端同步 · 修订 #${snap.revision}"
                    } else {
                        "已检查桌面端热词（修订 #${snap.revision}）"
                    }
                    onComplete?.invoke(true, msg)
                },
                onFailure = {
                    onComplete?.invoke(false, "暂无法同步热词，已保存在本机")
                },
            )
        }
    }

    fun pushHotwordsIfPaired(
        context: Context,
        onComplete: ((Boolean, String) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) {
            onComplete?.invoke(false, "尚未配对电脑")
            return
        }
        if (app.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) {
            onComplete?.invoke(false, "已保存在本机，连上局域网后自动同步")
            return
        }
        syncHotwords(app, onComplete)
    }

    fun submitSpeakerClaim(
        context: Context,
        sourceId: String,
        personName: String,
        unitIndex: Int = 0,
        speakerClusterId: String? = null,
        enrollVoiceprint: Boolean = true,
        onComplete: ((Boolean, String) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        val store = memoweave.capture.SpeakerClaimRepository.get(app)
        val saved = when (
            val res = store.saveLocalClaim(
                sourceId = sourceId,
                personName = personName,
                unitIndex = unitIndex,
                speakerClusterId = speakerClusterId,
                enrollVoiceprint = enrollVoiceprint,
            )
        ) {
            is memoweave.capture.SpeakerClaimSaveResult.Saved -> res.record
            is memoweave.capture.SpeakerClaimSaveResult.Rejected -> {
                onComplete?.invoke(false, res.reason)
                return
            }
        }
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) {
            onComplete?.invoke(false, "已认领「${saved.personName}」（未配对，配对后自动同步）")
            return
        }
        if (app.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) {
            onComplete?.invoke(false, "已认领「${saved.personName}」（离线暂存，连网后自动同步）")
            return
        }
        chatWorker.execute {
            val result = runCatching {
                connection.withLock {
                    val client = NativeSyncClient(app)
                    requireNotNull(client.paired()) { "尚未配对电脑" }
                    client.sendMobileSpeakerClaim(saved.toWire())
                }
            }
            result.fold(
                onSuccess = { ack ->
                    val msg = ack.message.ifBlank {
                        if (ack.applied) "已同步说话人「${ack.speaker_label}」" else "已暂存本机，等待电脑匹配"
                    }
                    onComplete?.invoke(ack.applied, msg)
                },
                onFailure = {
                    store.markSyncDeferred(saved.sourceId, "待电脑同步")
                    onComplete?.invoke(false, "已认领「${saved.personName}」（待电脑同步）")
                },
            )
        }
    }

    fun sendChatMessage(
        context: Context,
        sessionId: String,
        message: String,
        referenceDate: String?,
        onResult: (Result<memoweave.syncwire.SyncBody.MobileChatReply>) -> Unit,
    ) {
        val app = context.applicationContext
        chatWorker.execute {
            val result = runCatching {
                connection.withLock {
                    val client = NativeSyncClient(app)
                    requireNotNull(client.paired()) { "尚未配对电脑" }
                    client.sendMobileChat(sessionId, message, referenceDate)
                }
            }
            if (result.isFailure) {
                PhoneSyncView.update { it.copy(connected = false, lastSyncFailed = true) }
            }
            onResult(result)
        }
    }

    fun syncDrafts(
        context: Context,
        onComplete: ((Boolean, String?) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        chatWorker.execute {
            val result = runCatching {
                connection.withLock {
                    val client = NativeSyncClient(app)
                    requireNotNull(client.paired()) { "尚未配对电脑" }
                    val pending = memoweave.ui.chat.MobileChatRepository.get(app).pendingDraftItems()
                    client.syncMobileDrafts(pending)
                }
            }
            result.fold(
                onSuccess = { ack ->
                    val msg = if (ack.synced_ids.isNotEmpty()) {
                        "已同步 ${ack.synced_ids.size} 条备忘到电脑"
                    } else {
                        "已与电脑完成对话同步"
                    }
                    onComplete?.invoke(true, msg)
                },
                onFailure = {
                    PhoneSyncView.update { it.copy(connected = false, lastSyncFailed = true) }
                    onComplete?.invoke(false, "暂时无法连接电脑，草稿已安全保存在本机")
                },
            )
        }
    }

    /**
     * Single unified bidirectional sync routine shared by `立即同步` (`现在同步`),
     * Timeline top-right refresh, pull-to-refresh, `LanReconnectMonitor`, `SyncWorker`,
     * `BackgroundSyncWorker`, post-pairing initial sync, and post-upload receipt follow-ups:
     * 1. Flushes non-bookmark offline KB mutations (`create_timeline_entry`, edits, todos, etc.),
     * 2. Uploads pending audio chunks + pulls receipts + syncs chat drafts (BEFORE voice bookmarks),
     * 3. Flushes queued `add_voice_bookmark` mutations (carrying `recording_started_ms`),
     * 4. Pulls fresh Desktop KB snapshot + Timeline + Todos + schedule/hotwords/claims,
     * 5. Emits reactive StateFlow updates for foreground Compose UI immediately.
     */
    fun syncAllWithDesktop(
        context: Context,
        day: TimelineDay = todayDay(),
        silent: Boolean = false,
        onComplete: ((Boolean, String?) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) {
            onComplete?.invoke(false, "尚未配对电脑")
            return
        }
        if (silent) {
            val powerDecision = SyncPowerAndNetworkPolicy.evaluateAutoSync(
                env = SyncPowerAndNetworkPolicy.inspect(app),
                isUrgentFlush = true,
            )
            if (!powerDecision.shouldRunAutoSync) {
                onComplete?.invoke(false, powerDecision.calmNotice)
                return
            }
            if (busy.get() || !silentSweepQueued.compareAndSet(false, true)) {
                onComplete?.invoke(false, null)
                return
            }
            worker.execute {
                silentSweepQueued.set(false)
                val report = runUnifiedSyncBlocking(
                    context = app,
                    day = day,
                    silent = true,
                    scheduleFollowUp = true,
                )
                if (report == null) {
                    onComplete?.invoke(false, null)
                } else if (report.succeeded) {
                    onComplete?.invoke(true, "已与电脑完成最新同步")
                } else if (report.anyOk && report.failedMutations > 0) {
                    onComplete?.invoke(false, "部分离线修改待重试，其余内容已同步")
                } else {
                    onComplete?.invoke(false, "暂时无法连接电脑，已展示本机缓存数据")
                }
            }
            return
        }
        if (!busy.compareAndSet(false, true)) {
            onComplete?.invoke(false, "正在与电脑同步，请稍候")
            return
        }
        val ticket = generation.incrementAndGet()
        PhoneSyncView.update {
            it.copy(
                busy = true,
                pairing = false,
                connected = false,
                workError = null,
                timelineError = null,
                text = "正在连接电脑并同步…",
            )
        }
        worker.execute {
            var report: UnifiedSyncReport? = null
            var cancelled = false
            try {
                report = runUnifiedSyncBlocking(
                    context = app,
                    day = day,
                    silent = false,
                    scheduleFollowUp = true,
                    ticket = ticket,
                )
                cancelled = generation.get() != ticket
                if (!cancelled && report != null) {
                    if (report.anyOk) {
                        BackgroundSyncScheduler.ensureScheduled(app)
                    } else {
                        val failureText = report.lastError?.let {
                            formatUserFacingSyncError(it, isShortCode = false, isPairing = false)
                        } ?: "暂未完成同步，请确认电脑已开启局域网监听且在同一 Wi-Fi 下"
                        PhoneSyncView.update {
                            it.copy(
                                connected = false,
                                text = failureText,
                                lastSyncFailed = true,
                                timelineError = "暂时无法连接电脑，请确认电脑已开启局域网监听",
                            )
                        }
                    }
                }
            } catch (error: Exception) {
                cancelled = generation.get() != ticket
                if (!cancelled) {
                    runCatching { android.util.Log.w("MemoWeaveSync", "Unified sync failed (${error.javaClass.simpleName})", error) }
                }
                val failureText = if (cancelled) {
                    "连接已取消"
                } else {
                    formatUserFacingSyncError(error, isShortCode = false, isPairing = false)
                }
                PhoneSyncView.update {
                    it.copy(
                        connected = false,
                        text = failureText,
                        lastSyncFailed = !cancelled,
                        timelineError = if (!cancelled) "暂时无法连接电脑，请确认电脑已开启局域网监听" else it.timelineError,
                    )
                }
            } finally {
                try { socket.getAndSet(null)?.close() } catch (_: Exception) {}
                PhoneSyncView.update { it.copy(busy = false, pairing = false, connected = false, pairingFingerprint = null) }
                busy.set(false)
                if (statusPushPending.get()) {
                    drainCaptureStatusPush(app, delayMs = 150L)
                }
                memoweave.capture.CaptureState.notifyControlStateChanged(PhoneControls.captureAllowed(app))
                val rep = report
                if (!cancelled && rep != null && rep.anyOk) {
                    onComplete?.invoke(true, "已与电脑完成最新同步")
                } else if (cancelled) {
                    onComplete?.invoke(false, "连接已取消")
                } else {
                    onComplete?.invoke(false, "暂时无法连接电脑，已展示本机缓存数据")
                }
            }
        }
    }

    internal fun runUnifiedSyncBlocking(
        context: Context,
        day: TimelineDay = todayDay(),
        silent: Boolean = true,
        scheduleFollowUp: Boolean = true,
        ticket: Long? = null,
        updateFailureUi: Boolean = true,
    ): UnifiedSyncReport? {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return null
        val isCurrent: () -> Boolean = { ticket == null || generation.get() == ticket }
        val onSock: (AutoCloseable) -> Unit = { value ->
            if (ticket != null) {
                socket.set(value)
                if (generation.get() != ticket) value.close()
            }
        }
        val runBlock: () -> UnifiedSyncReport = {
            val client = NativeSyncClient(app, onSock, isCurrent)
            val kbStore = MobileKbRepository.get(app)
            val ledger = ReceiptLedger(app)
            val gateway = object : UnifiedSyncGateway {
                override fun isPaired(): Boolean = client.paired() != null

                override fun pendingKbMutations(): List<QueuedKbMutation> =
                    kbStore.state.value.pendingMutations.toList()

                override fun flushKbMutation(mutation: QueuedKbMutation) {
                    // Re-read the latest queued payload from kbStore so any tempId -> createdItemId
                    // rewrite applied by an earlier Create mutation in this loop takes effect immediately,
                    // and already-flushed mutations are skipped cleanly.
                    val latest = kbStore.pendingMutationById(mutation.id) ?: return
                    client.mutateMobileKb(latest.op, latest.payloadJson, mutationId = latest.id)
                }

                override fun isMutationStillPending(mutationId: String): Boolean =
                    kbStore.hasPendingMutation(mutationId)

                override fun uploadAudioAndSyncDrafts() {
                    client.syncOnce(syncCompanion = true)
                }

                override fun pullKbSnapshot(day: TimelineDay) {
                    client.queryMobileKbSmart(
                        month = day.date.take(7),
                        date = null,
                        query = null,
                        archiveMode = "all",
                    )
                }

                override fun pullTimelineDay(day: TimelineDay) {
                    client.refreshTimeline(day)
                }

                override fun pullTodos() {
                    client.refreshMobileWork()
                }

                override fun pullScheduleOptional() {
                    client.queryMobileSchedule()
                }

                override fun syncHotwordsOptional() {
                    client.syncMobileHotwords()
                }

                override fun flushSpeakerClaimsOptional() {
                    val claimStore = memoweave.capture.SpeakerClaimRepository.get(app)
                    for (pendingClaim in claimStore.pendingClaims()) {
                        val res = runCatching { client.sendMobileSpeakerClaim(pendingClaim.toWire()) }
                        if (res.isFailure) break
                    }
                }

                override fun refreshLocalReceiptsAndControls() {
                    ledger.refresh()
                    memoweave.capture.CaptureState.notifyControlStateChanged(PhoneControls.captureAllowed(app))
                }

                override fun hasPendingReceipts(): Boolean =
                    runCatching { ledger.pending() }.getOrDefault(false)
            }
            UnifiedSyncOrchestrator.execute(gateway, day)
        }
        val report = if (silent && ticket == null) {
            tryConnection(runBlock) ?: return null
        } else {
            connection.withLock(runBlock)
        }

        if (report.anyOk) {
            val hasMutationFailures = report.failedMutations > 0
            PhoneSyncView.update {
                it.copy(
                    paired = true,
                    connected = false,
                    lastSuccessElapsedMs = SystemClock.elapsedRealtime(),
                    lastSyncFailed = report.hostUnreachable || hasMutationFailures,
                    lastSyncClock = SyncWireTransport.clockNowHHmm(),
                    timelineError = null,
                    workError = null,
                    text = when {
                        hasMutationFailures -> "部分离线修改待重试，其余内容已同步"
                        report.receiptsPending -> "已上传到电脑，等待电脑完成转写整理回执"
                        report.flushedMutations > 0 -> "已同步 ${report.flushedMutations} 条记录与电脑最新内容"
                        else -> "已与电脑完成最新同步"
                    },
                )
            }
            val hasRemainingMutations = MobileKbRepository.get(app).state.value.pendingMutations.isNotEmpty()
            if (scheduleFollowUp && (report.receiptsPending || hasRemainingMutations)) {
                if (report.receiptsPending) scheduleReceiptFollowUp(app)
                schedule(app)
                BackgroundSyncScheduler.enqueueOneTimeUnmeteredSync(app)
            }
        } else if (report.hostUnreachable) {
            if (updateFailureUi) {
                PhoneSyncView.update {
                    it.copy(
                        connected = false,
                        lastSyncFailed = true,
                    )
                }
            }
            val hasPending = report.receiptsPending ||
                MobileKbRepository.get(app).state.value.pendingMutations.isNotEmpty() ||
                memoweave.ui.chat.MobileChatRepository.get(app).pendingDraftItems().isNotEmpty()
            if (hasPending) {
                schedule(app)
                BackgroundSyncScheduler.enqueueOneTimeUnmeteredSync(app)
            }
        }
        return report
    }

    /**
     * Unified companion sweep: delegates directly to `syncAllWithDesktop()` so every caller
     * flushes offline notes & bookmarks, uploads pending audio, pulls organized receipts,
     * and refreshes Desktop KB/Timeline/Todos/Drafts/Schedule/Hotwords reactively.
     */
    fun refreshCompanionAll(
        context: Context,
        day: TimelineDay,
        silent: Boolean = false,
        onComplete: ((Boolean, String?) -> Unit)? = null,
    ) = syncAllWithDesktop(
        context = context,
        day = day,
        silent = silent,
        onComplete = onComplete,
    )

    /**
     * Dispatches a Knowledge Base mutation (`mobile-kb-v1`) immediately over LAN when paired.
     * If offline, leaves the mutation queued in `MobileKbStore` for automatic replay on reconnect.
     */
    fun mutateKb(
        context: Context,
        mutationId: String?,
        op: String,
        payloadJson: String,
        onComplete: ((Boolean, String) -> Unit)? = null,
    ) {
        mutateKbDetailed(context, mutationId, op, payloadJson) { ok, _, summary, _ ->
            onComplete?.invoke(ok, summary)
        }
    }

    internal fun <T> dispatchKbMutationLockedIfStillPending(
        kbStore: FileMobileKbStore,
        mutationId: String?,
        fallbackOp: String,
        fallbackPayloadJson: String,
        execute: (op: String, payloadJson: String, mutationId: String?) -> T,
    ): T? {
        if (mutationId != null) {
            val latest = kbStore.pendingMutationById(mutationId) ?: return null
            return execute(latest.op, latest.payloadJson, mutationId)
        }
        return execute(fallbackOp, fallbackPayloadJson, null)
    }

    fun mutateKbDetailed(
        context: Context,
        mutationId: String?,
        op: String,
        payloadJson: String,
        onComplete: ((ok: Boolean, itemId: String?, summary: String, networkError: Boolean) -> Unit)? = null,
    ) {
        val app = context.applicationContext
        val kbStore = MobileKbRepository.get(app)
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) {
            onComplete?.invoke(false, null, "已保存在本机", true)
            return
        }
        chatWorker.execute {
            val result = runCatching {
                connection.withLock {
                    dispatchKbMutationLockedIfStillPending(
                        kbStore = kbStore,
                        mutationId = mutationId,
                        fallbackOp = op,
                        fallbackPayloadJson = payloadJson,
                    ) { effectiveOp, effectivePayload, effectiveId ->
                        val client = NativeSyncClient(app)
                        requireNotNull(client.paired()) { "尚未配对电脑" }
                        client.mutateMobileKb(effectiveOp, effectivePayload, mutationId = effectiveId)
                    }
                }
            }
            result.fold(
                onSuccess = { ack ->
                    if (ack == null) {
                        // Already flushed by UnifiedSyncOrchestrator on worker; skip cleanly without creating a duplicate.
                        onComplete?.invoke(true, null, "已同步到电脑知识库", false)
                        return@fold
                    }
                    // SyncCompanionRpc.executeKbMutate already reconciled the ack with retry classification;
                    // if a retryable failure kept the mutation queued, schedule an UNMETERED retry cleanly.
                    if (!ack.ok && mutationId != null && kbStore.hasPendingMutation(mutationId)) {
                        schedule(app)
                        BackgroundSyncScheduler.enqueueOneTimeUnmeteredSync(app)
                    }
                    onComplete?.invoke(ack.ok, ack.item_id, ack.summary.ifBlank { "已同步到电脑知识库" }, false)
                },
                onFailure = {
                    PhoneSyncView.update { it.copy(connected = false, lastSyncFailed = true) }
                    schedule(app)
                    BackgroundSyncScheduler.enqueueOneTimeUnmeteredSync(app)
                    onComplete?.invoke(false, null, "已保存在本机，连上电脑后将自动同步", true)
                },
            )
        }
    }

    private fun launch(
        context: Context,
        code: String?,
        workSources: List<SourceRef>? = null,
        day: TimelineDay? = null,
        mobileWork: Boolean = false,
    ) {
        if (!busy.compareAndSet(false, true)) return
        val ticket = generation.incrementAndGet()
        val app = context.applicationContext
        val isPairing = code != null
        val isShortCode = code != null && SyncWireTransport.isSixDigitPairingCode(code)
        val isWork = workSources != null || mobileWork
        PhoneSyncView.update {
            it.copy(
                busy = true,
                pairing = isPairing,
                connected = false,
                workError = if (isWork) null else it.workError,
                timelineError = if (day != null) null else it.timelineError,
                text = when {
                    isShortCode -> "正在局域网查找电脑并一键连接…"
                    isPairing -> "正在连接电脑并同步…"
                    else -> "正在连接电脑"
                },
            )
        }
        worker.execute {
            var pairingSucceeded = false
            try {
                if (code != null) {
                    // Phase 1: Actual pairing handshake + control baseline establishment ONLY.
                    // Errors here are genuine pairing/code rejections; once this succeeds, pairing
                    // is committed and any follow-up sync failure must NEVER blame the 6-digit code.
                    connection.withLock {
                        check(generation.get() == ticket)
                        val client = NativeSyncClient(
                            app,
                            { value -> socket.set(value); if (generation.get() != ticket) value.close() },
                            { generation.get() == ticket },
                        )
                        client.pair(code, uploadDuringPair = false) { fingerprint ->
                            if (generation.get() == ticket) {
                                PhoneSyncView.update { it.copy(pairingFingerprint = fingerprint) }
                            }
                        }
                    }
                    pairingSucceeded = true
                    // Clear any cached socket/client/error state from a prior pairing before initial sync.
                    try { socket.getAndSet(null)?.close() } catch (_: Exception) {}
                    captureControlClient = null
                    capturePollDelayMs = CAPTURE_CONTROL_INTERVAL_MS
                    nextCapturePollMs.set(0L)
                    PhoneSyncView.update {
                        it.copy(
                            paired = true,
                            pairing = false,
                            connected = false,
                            pairingFingerprint = null,
                            lastSyncFailed = false,
                            workError = null,
                            timelineError = null,
                            text = "已配对成功，正在首次同步…",
                        )
                    }
                    BackgroundSyncScheduler.ensureScheduled(app)

                    // Phase 2: Run full unified initial sync on a fresh TLS session, retrying once
                    // after 250ms if the first poll races Desktop's peer-approval commit.
                    val outcome = executePostPairInitialSync(
                        retryDelayMs = POST_PAIR_SYNC_RETRY_DELAY_MS,
                        isCurrent = { generation.get() == ticket },
                    ) {
                        runUnifiedSyncBlocking(
                            context = app,
                            day = todayDay(),
                            silent = false,
                            scheduleFollowUp = true,
                            ticket = ticket,
                            updateFailureUi = false,
                        )
                    }
                    if (!outcome.synced && generation.get() == ticket) {
                        PhoneSyncView.update {
                            it.copy(
                                paired = true,
                                pairing = false,
                                connected = false,
                                pairingFingerprint = null,
                                lastSyncFailed = false,
                                workError = null,
                                timelineError = null,
                                text = outcome.message ?: POST_PAIR_SYNC_PENDING_MESSAGE,
                            )
                        }
                        schedule(app)
                    }
                } else {
                    connection.withLock {
                        check(generation.get() == ticket)
                        val client = NativeSyncClient(
                            app,
                            { value -> socket.set(value); if (generation.get() != ticket) value.close() },
                            { generation.get() == ticket },
                        )
                        if (day != null) {
                            client.refreshTimeline(day)
                        } else if (mobileWork) {
                            client.refreshMobileWork()
                        } else if (workSources != null) {
                            client.refreshWork(workSources)
                        } else {
                            client.syncOnce(syncCompanion = true)
                        }
                    }
                    if (day == null && !mobileWork && workSources == null) {
                        BackgroundSyncScheduler.ensureScheduled(app)
                    }
                }
            } catch (error: Exception) {
                val cancelled = generation.get() != ticket
                if (!cancelled) {
                    runCatching { android.util.Log.w("MemoWeaveSync", "Sync/pair failed (${error.javaClass.simpleName})", error) }
                }
                val failureText = if (cancelled) {
                    "连接已取消"
                } else {
                    formatUserFacingSyncError(
                        cause = error,
                        isShortCode = isShortCode,
                        isPairing = isPairing,
                        pairingAlreadySucceeded = pairingSucceeded,
                    )
                }
                PhoneSyncView.update {
                    it.copy(
                        paired = if (pairingSucceeded) true else it.paired,
                        connected = false,
                        text = failureText,
                        lastSyncFailed = if (pairingSucceeded) false else !cancelled,
                        workError = if (isWork && !cancelled) "暂时无法连接电脑核对待办，请确认电脑已开启局域网监听" else it.workError,
                        timelineError = if (day != null && !cancelled) "暂时无法连接电脑核对事件" else it.timelineError,
                    )
                }
            } finally {
                try { socket.getAndSet(null)?.close() } catch (_: Exception) {}
                PhoneSyncView.update { it.copy(busy = false, pairing = false, connected = false, pairingFingerprint = null) }
                busy.set(false)
                if (statusPushPending.get()) {
                    drainCaptureStatusPush(app, delayMs = 150L)
                }
                memoweave.capture.CaptureState.notifyControlStateChanged(PhoneControls.captureAllowed(app))
                if (generation.get() == ticket && runCatching { ReceiptLedger(app).pending() }.getOrDefault(false)) {
                    scheduleReceiptFollowUp(app)
                    schedule(app)
                }
            }
        }
    }
    /**
     * Immediately triggers a lightweight debounced unified LAN sync whenever a new Opus segment
     * (proactive VAD or manual) is committed locally, flushing pending audio + notes + bookmarks
     * and pulling organized receipts & Timeline updates without waiting on WorkManager deferral.
     */
    fun triggerUploadNow(context: Context, delayMs: Long = 1500L) {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return
        val scheduled = receiptScheduler.schedule({
            if (app.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) return@schedule
            if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return@schedule
            val powerDecision = SyncPowerAndNetworkPolicy.evaluateAutoSync(
                env = SyncPowerAndNetworkPolicy.inspect(app),
                isUrgentFlush = true,
            )
            if (!powerDecision.shouldRunAutoSync) {
                BackgroundSyncScheduler.enqueueOneTimeUnmeteredSync(app)
                return@schedule
            }
            val hasPending = runCatching { ReceiptLedger(app).pending() }.getOrDefault(false) ||
                MobileKbRepository.get(app).state.value.pendingMutations.isNotEmpty()
            if (!hasPending) return@schedule
            if (busy.get()) {
                triggerUploadNow(app, delayMs = 2000L)
                return@schedule
            }
            worker.execute {
                runUnifiedSyncBlocking(
                    context = app,
                    day = todayDay(),
                    silent = true,
                    scheduleFollowUp = true,
                )
            }
        }, delayMs, TimeUnit.MILLISECONDS)
        pendingUpload.getAndSet(scheduled)?.cancel(false)
    }

    private fun scheduleReceiptFollowUp(app: Context) {
        for (delaySeconds in longArrayOf(3L, 8L, 16L, 28L)) {
            receiptScheduler.schedule({
                if (busy.get()) return@schedule
                if (app.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) return@schedule
                if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return@schedule
                val powerDecision = SyncPowerAndNetworkPolicy.evaluateAutoSync(
                    env = SyncPowerAndNetworkPolicy.inspect(app),
                    isUrgentFlush = true,
                )
                if (!powerDecision.shouldRunAutoSync) return@schedule
                val stillNeeded = runCatching { ReceiptLedger(app).pending() }.getOrDefault(false) ||
                    MobileKbRepository.get(app).state.value.pendingMutations.isNotEmpty() ||
                    memoweave.ui.chat.MobileChatRepository.get(app).pendingDraftItems().isNotEmpty()
                if (!stillNeeded) return@schedule
                worker.execute {
                    runUnifiedSyncBlocking(
                        context = app,
                        day = todayDay(),
                        silent = true,
                        scheduleFollowUp = false,
                    )
                }
            }, delaySeconds, TimeUnit.SECONDS)
        }
    }
    fun cancel(){generation.incrementAndGet();try{socket.getAndSet(null)?.close()}catch(_:Exception){};PhoneSyncView.update {it.copy(pairing=false,text="已取消连接",pairingFingerprint=null)}}
    fun schedule(context:Context) {
        val app = context.applicationContext
        if(!app.getSharedPreferences("paired-host",Context.MODE_PRIVATE).contains("host"))return
        val request=OneTimeWorkRequestBuilder<SyncWorker>()
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.UNMETERED).build())
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL,30,TimeUnit.SECONDS)
            .build()
        runCatching {
            WorkManager.getInstance(app).enqueueUniqueWork("memoweave-sync",ExistingWorkPolicy.KEEP,request)
        }
    }
}
class SyncWorker(context:Context,parameters:WorkerParameters):Worker(context,parameters) {
    override fun doWork():Result {
        return try {
            val report = SyncCoordinator.runUnifiedSyncBlocking(
                context = applicationContext,
                day = SyncCoordinator.todayDay(),
                silent = true,
                scheduleFollowUp = true,
            ) ?: return Result.retry()
            val pendingMutations = MobileKbRepository.get(applicationContext).state.value.pendingMutations.isNotEmpty()
            val pendingDrafts = memoweave.ui.chat.MobileChatRepository.get(applicationContext).pendingDraftItems().isNotEmpty()
            if (report.hostUnreachable || report.receiptsPending || pendingMutations || pendingDrafts) {
                Result.retry()
            } else {
                Result.success()
            }
        }
        catch(_:java.net.SocketException){Result.retry()}
        catch(_:java.net.SocketTimeoutException){Result.retry()}
        catch(_:Exception){PhoneSyncView.update {it.copy(connected=false,lastSyncFailed=true,text="同步等待核对，请打开织记查看")};Result.failure()}
    }
}
