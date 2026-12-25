package memoweave.capture

import android.Manifest
import android.app.*
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.*
import android.os.*
import memoweave.MainActivity
import memoweave.R
import memoweave.sync.SyncCoordinator
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.withLock
import kotlin.math.abs

/** AudioRecord is opened only by a one-use visible-activity start grant. START_NOT_STICKY on every path. */
class CaptureService: Service() {
    private val running=AtomicBoolean(false)
    @Volatile private var proactiveMode=false
    @Volatile private var vadSpeechActive=false
    @Volatile private var recorder:AudioRecord?=null
    @Volatile private var activePipeline:AudioPipeline?=null
    private var worker:Thread?=null
    @Volatile private var sessionTag:String?=null
    @Volatile private var lastManualMicroClipDiscarded=false
    @Volatile private var scheduleDecision=ScheduleDecision(active = true, reason = ScheduleReason.DISABLED)
    @Volatile private var bookmarkNoticeText:String?=null
    @Volatile private var bookmarkNoticeUntilElapsedMs:Long=0L
    private val scheduleWaitLock=Object()
    private val wakeLockGate=Any()
    private var cpuWakeLock:PowerManager.WakeLock?=null
    @Volatile private var wakeLockLastRenewElapsedMs:Long=0L
    private val silentRouteDetector=SilentRouteDisconnectDetector()
    private val ioGate=java.util.concurrent.locks.ReentrantLock()
    private val controlHandler = Handler(Looper.getMainLooper())
    private val controlCheck = object : Runnable {
        override fun run() {
            if (!running.get() || !CaptureState.captureOpen.get()) return
            SyncCoordinator.requestCaptureControl(this@CaptureService) { running.get() && CaptureState.captureOpen.get() }
            val heartbeatDecision = memoweave.sync.SyncPowerAndNetworkPolicy.evaluateCaptureControlHeartbeat(
                memoweave.sync.SyncPowerAndNetworkPolicy.inspect(applicationContext),
            )
            controlHandler.postDelayed(this, heartbeatDecision.intervalMs)
        }
    }
    private val scheduleCheck = object : Runnable {
        override fun run() {
            if (!running.get() || !proactiveMode) return
            evaluateAndApplySchedule()
            controlHandler.postDelayed(this, SCHEDULE_CHECK_INTERVAL_MS)
        }
    }
    internal fun evaluateAndApplySchedule(): ScheduleDecision {
        val policy = PerceptionScheduleRepository.get(this).current()
        val next = PerceptionScheduleEvaluator.evaluate(policy, System.currentTimeMillis(), channel = "audio")
        synchronized(scheduleWaitLock) {
            val prev = scheduleDecision
            scheduleDecision = next
            if (prev.stateName != next.stateName || prev.nextTransitionMs != next.nextTransitionMs) {
                scheduleWaitLock.notifyAll()
            }
        }
        return next
    }
    private fun routeName(device: AudioDeviceInfo?): String =
        AudioInputRouterRepository.get(this).formatRoutedDevice(device)

    private fun acquireOrRenewWakeLock(nowElapsedMs: Long = SystemClock.elapsedRealtime(), force: Boolean = false) {
        if (!force && !CaptureWakeLockPolicy.shouldRenewWakeLock(wakeLockLastRenewElapsedMs, nowElapsedMs)) return
        synchronized(wakeLockGate) {
            if (!running.get()) return
            val wl = cpuWakeLock ?: run {
                val pm = getSystemService(PowerManager::class.java) ?: return
                pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG).apply {
                    setReferenceCounted(false)
                }.also { cpuWakeLock = it }
            }
            runCatching {
                wl.acquire(CaptureWakeLockPolicy.WAKE_LOCK_TIMEOUT_MS)
                wakeLockLastRenewElapsedMs = nowElapsedMs
            }
        }
    }

    private fun releaseWakeLock() {
        synchronized(wakeLockGate) {
            wakeLockLastRenewElapsedMs = 0L
            val wl = cpuWakeLock
            if (wl != null && wl.isHeld) {
                runCatching { wl.release() }
            }
        }
    }

    private fun handleNotificationBookmarkAction() {
        if (!running.get() || !allowed()) return
        if (proactiveMode && !scheduleDecision.active) return
        val statusSnapshot = CaptureState.state.value
        val offsetMs = memoweave.ui.computeLiveBookmarkOffsetMs(statusSnapshot)
        val offsetLabel = formatBookmarkOffset(offsetMs)
        val confirmText = "已标记重点 $offsetLabel · 已加入同步队列"
        bookmarkNoticeText = confirmText
        bookmarkNoticeUntilElapsedMs = SystemClock.elapsedRealtime() + BOOKMARK_NOTICE_DURATION_MS
        runCatching {
            getSystemService(NotificationManager::class.java).notify(
                NOTIFICATION,
                notification(confirmText, speakingOverride = vadSpeechActive),
            )
        }
        val appCtx = applicationContext
        dispatchAsyncFailureStop {
            runCatching {
                VoiceBookmarkRepository.addAndSync(
                    context = appCtx,
                    offsetMs = offsetMs,
                    category = VoiceBookmarkCategory.HIGHLIGHT.key,
                )
            }
        }
    }

    private fun notifyExternalSurfaces() {
        memoweave.ui.QuickRecordWidgetProvider.refreshAll(applicationContext)
        RecordingTileService.requestRefresh(applicationContext)
    }
    override fun onBind(intent:Intent?)=null
    override fun onCreate() {
        super.onCreate()
        instance=java.lang.ref.WeakReference(this)
        createChannel()
        memoweave.sync.LanReconnectMonitor.acquire(applicationContext)
    }
    override fun onStartCommand(intent:Intent?,flags:Int,startId:Int):Int {
        when(intent?.action) {
            START -> {
                val grant = intent.getLongExtra("visible-grant", -1L)
                if (!StartGrant.consume(grant)) {
                    if (!running.get()) {
                        satisfyForegroundContractAndStop(startId, "请回到织记重新开始收音")
                    }
                    return START_NOT_STICKY
                }
                startCapture(proactive = false, startId = startId)
            }
            START_PROACTIVE -> {
                val grant = intent.getLongExtra("visible-grant", -1L)
                if (!StartGrant.consume(grant)) {
                    if (!running.get()) {
                        satisfyForegroundContractAndStop(startId, "请回到织记重新开始主动感知")
                    }
                    return START_NOT_STICKY
                }
                startCapture(proactive = true, startId = startId)
            }
            PAUSE -> stopCapture(CapturePhase.Paused, if (proactiveMode) "已暂停主动感知" else "已暂停收音")
            RESUME_SNOOZE -> if (running.get() && proactiveMode) {
                PerceptionScheduleRepository.get(this).clearSnooze()
                evaluateAndApplySchedule()
            }
            BOOKMARK_HIGHLIGHT -> {
                if (running.get()) {
                    handleNotificationBookmarkAction()
                } else {
                    stopSelf(startId)
                }
            }
            STOP -> {CaptureState.setProactiveEnabled(this, false);stopCapture(CapturePhase.Stopped,"已停止收音");stopSelf(startId)}
            else -> {
                if (running.get()) {
                    stopCapture(CapturePhase.Interrupted,"未恢复收音，请手动开始")
                } else {
                    satisfyForegroundContractAndStop(startId, "未恢复收音，请手动开始")
                }
                stopSelf(startId)
            }
        }
        return START_NOT_STICKY
    }

    /**
     * When an FGS-started `onStartCommand` must abort early (expired grant or denied permission/control),
     * briefly satisfy Android's foreground-service notification contract when eligible before stopping
     * so the OS does not terminate the app with `ForegroundServiceDidNotStartInTimeException`.
     */
    private fun satisfyForegroundContractAndStop(startId: Int, text: String) {
        if (running.get()) return
        val notif = runCatching { notification(text, speakingOverride = false) }.getOrNull()
        if (notif != null) {
            val hasMicPermission =
                checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
            val started = if (hasMicPermission) {
                runCatching {
                    startForeground(NOTIFICATION, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
                    true
                }.getOrDefault(false)
            } else if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                runCatching {
                    startForeground(NOTIFICATION, notif)
                    true
                }.getOrDefault(false)
            } else {
                false
            }
            if (started) {
                runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
            }
        }
        stopSelf(startId)
    }
    private fun createChannel() {
        val channel=NotificationChannel(CHANNEL,"织记收音状态",NotificationManager.IMPORTANCE_LOW).apply {setShowBadge(false);lockscreenVisibility=Notification.VISIBILITY_PRIVATE}
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    }
    private fun notification(text:String, speakingOverride:Boolean = vadSpeechActive, sleepState:String? = null):Notification {
        val open=PendingIntent.getActivity(this,0,Intent(this,MainActivity::class.java),PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        fun action(name:String,id:Int)=PendingIntent.getService(this,id,Intent(this,CaptureService::class.java).setAction(name),PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val title = if (proactiveMode) {
            when {
                sleepState == SCHEDULE_STATE_SNOOZED -> "织记 · 今日已暂停主动感知"
                sleepState == SCHEDULE_STATE_SLEEPING -> "织记 · 非感知时段休眠中"
                speakingOverride -> "织记 · 检测到人声自动录制中"
                else -> "织记 · 主动感知监听中"
            }
        } else {
            "织记 · 收音状态"
        }
        val brandBlue = 0xFF1D6FD8.toInt()
        val bodyText = if (sleepState == SCHEDULE_STATE_SNOOZED) "已暂停至明日，期间不录音" else text
        val stopAct = Notification.Action.Builder(null, "停止", action(STOP, 2)).build()
        val bookmarkAct = if (running.get() && sleepState == null) {
            Notification.Action.Builder(null, "标记重点", action(BOOKMARK_HIGHLIGHT, 4)).build()
        } else {
            null
        }
        val primaryAct = when (sleepState) {
            SCHEDULE_STATE_SNOOZED -> Notification.Action.Builder(null, "恢复", action(RESUME_SNOOZE, 3)).build()
            SCHEDULE_STATE_SLEEPING -> null
            else -> Notification.Action.Builder(null, "暂停", action(PAUSE, 1)).build()
        }
        val pub = Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_stat_memoweave_mic).setColor(brandBlue).setContentTitle("织记正在运行")
            .apply { if (primaryAct != null) addAction(primaryAct); addAction(stopAct) }.build()
        return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_stat_memoweave_mic).setColor(brandBlue).setContentTitle(title).setContentText(bodyText)
            .setContentIntent(open).setOngoing(running.get()).setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(pub)
            .apply {
                if (bookmarkAct != null) addAction(bookmarkAct)
                if (primaryAct != null) addAction(primaryAct)
                addAction(stopAct)
            }.build()
    }
    private fun denialReason(onStart: Boolean): String? = when {
        !CapturePermissions.ready(this) -> if (onStart) "需要麦克风权限和可见通知" else "收音权限或通知条件已失效"
        !memoweave.sync.PhoneControls.captureAllowed(this) -> "电脑尚未授权手机采集，请在电脑「设置 → 采集与设备」授权后重试"
        else -> null
    }
    private fun allowed(): Boolean = denialReason(onStart = false) == null
    private fun createAudioRecord(minBuffer: Int): AudioRecord {
        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(16000)
            .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
            .build()
        val bufBytes = maxOf(minBuffer * 2, 16000)
        // Prefer VOICE_RECOGNITION for cleaner VAD & speech capture without aggressive speaker-AEC suppression;
        // gracefully fall back to MIC if VOICE_RECOGNITION fails to initialize on any device.
        val preferredSources = intArrayOf(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            MediaRecorder.AudioSource.MIC,
        )
        var lastError: Exception? = null
        for (source in preferredSources) {
            try {
                val candidate = AudioRecord.Builder()
                    .setAudioSource(source)
                    .setAudioFormat(format)
                    .setBufferSizeInBytes(bufBytes)
                    .build()
                if (candidate.state == AudioRecord.STATE_INITIALIZED) {
                    return candidate
                }
                candidate.release()
            } catch (e: Exception) {
                lastError = e
            }
        }
        throw lastError ?: IllegalStateException("AudioRecord initialization failed")
    }
    private fun startCapture(proactive: Boolean, startId: Int = -1) {
        if (running.get()) {
            if (proactiveMode == proactive) return
            stopCapture(CapturePhase.Stopped, "正在切换收音模式", notifyDesktop = false)
        }
        val denied = denialReason(onStart = true)
        if (denied != null) {
            CaptureState.update { it.copy(phase = CapturePhase.Unavailable, reason = denied) }
            if (startId >= 0) satisfyForegroundContractAndStop(startId, denied) else stopSelf()
            return
        }
        var pendingPipeline:AudioPipeline?=null
        try {
            proactiveMode = proactive
            vadSpeechActive = false
            lastManualMicroClipDiscarded = false
            val initialSchedule = if (proactive) {
                evaluateAndApplySchedule()
            } else {
                ScheduleDecision(active = true, reason = ScheduleReason.DISABLED).also { scheduleDecision = it }
            }
            val startsSleeping = proactive && !initialSchedule.active
            val initialSleepText = formatScheduleSleepBadge(initialSchedule.stateName, initialSchedule.nextTransitionMs)
            running.set(true)
            startForeground(
                NOTIFICATION,
                notification(
                    text = when {
                        startsSleeping -> initialSleepText
                        proactive -> "监听待机中 · 检测到说话自动录制，静音不存空片"
                        else -> "正在准备收音，请稍候"
                    },
                    speakingOverride = false,
                    sleepState = if (startsSleeping) initialSchedule.stateName else null,
                ),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE,
            )
            val tag=java.util.UUID.randomUUID().toString();sessionTag=tag
            val sensitivityStore = AudioSensitivityRepository.get(applicationContext)
            val pipeline=AudioPipeline(
                context = this,
                proactiveVad = proactive,
                sensitivityProvider = { sensitivityStore.current() },
                liveMeter = LiveAudioMeter.tracker,
                onSpeechStateChanged = { speaking ->
                    if (!proactive || !running.get() || sessionTag != tag || !scheduleDecision.active) return@AudioPipeline
                    vadSpeechActive = speaking
                    CaptureState.update { prev ->
                        if (prev.phase == CapturePhase.Unavailable) prev
                        else prev.copy(
                            phase = if (speaking) CapturePhase.AutoRecording else CapturePhase.Standby,
                            reason = if (speaking) "检测到人声 · 自动录制中" else "主动感知 · 监听待机",
                            speechFrames = if (speaking) prev.speechFrames else 0L,
                        )
                    }
                    SyncCoordinator.pushCaptureStatusNow(applicationContext)
                    notifyExternalSurfaces()
                    if (SystemClock.elapsedRealtime() >= bookmarkNoticeUntilElapsedMs) {
                        runCatching {
                            getSystemService(NotificationManager::class.java).notify(
                                NOTIFICATION,
                                notification(
                                    if (speaking) "检测到人声 · 正在自动录制，停顿后自动保存同步" else "监听待机中 · 说话自动开始，静音不存空片",
                                    speakingOverride = speaking,
                                ),
                            )
                        }
                    }
                },
            ) { error ->
                val isCacheFull = error is memoweave.cache.CacheFull
                CaptureState.update {
                    it.copy(
                        cacheError = if (isCacheFull) "手机缓存不足，部分片段未保存" else "部分片段未保存，请检查控制状态与缓存",
                    )
                }
                if (running.get() && sessionTag == tag) {
                    val stopReason = if (isCacheFull) "手机缓存不足，请先同步电脑" else "本机音频整理未完成，请检查缓存后重试"
                    // Dispatch off memoweave-opus (prevents awaitDrain self-deadlock) and off main Looper (prevents ANR).
                    dispatchAsyncFailureStop {
                        if (running.get() && sessionTag == tag) {
                            stopCapture(CapturePhase.Unavailable, stopReason)
                            stopSelf()
                        }
                    }
                }
            }
            pendingPipeline=pipeline
            ioGate.lock()
            try {
            check(running.get() && allowed())
            val min=AudioRecord.getMinBufferSize(16000,AudioFormat.CHANNEL_IN_MONO,AudioFormat.ENCODING_PCM_16BIT)
            require(min>0)
            if(checkSelfPermission(Manifest.permission.RECORD_AUDIO)!=PackageManager.PERMISSION_GRANTED)throw SecurityException("microphone permission revoked")
            val audio=createAudioRecord(min)
            require(audio.state==AudioRecord.STATE_INITIALIZED);recorder=audio
            silentRouteDetector.reset()
            val audioRouter = AudioInputRouterRepository.get(this)
            val routeSnapshot = audioRouter.activateForCapture(audio) { updatedRoute ->
                if (updatedRoute.externalDisconnected) {
                    silentRouteDetector.armOnExternalDisconnect(SystemClock.elapsedRealtime())
                }
                CaptureState.update { it.copy(route = updatedRoute.shortRouteLabel) }
                notifyExternalSurfaces()
            }
            if (!startsSleeping) {
                acquireOrRenewWakeLock(force = true)
                audio.startRecording();require(audio.recordingState==AudioRecord.RECORDSTATE_RECORDING)
            } else {
                releaseWakeLock()
            }
            CaptureState.captureOpen.set(true)
            getSharedPreferences("capture-control",MODE_PRIVATE).edit().putBoolean("was-running",true).commit()
            val prior = CaptureState.state.value
            val baseFrames = if (prior.phase == CapturePhase.Paused) prior.sampleFrames else 0L
            val start = SystemClock.elapsedRealtime()
            val startUtcMs = System.currentTimeMillis()
            if (!startsSleeping) {
                pipeline.beginAt(startUtcMs, start, 256)
                beginCurrentSegment(startedElapsedMs = start, startedUtcMs = startUtcMs, trackSampleFrames = !proactive)
            } else {
                clearCurrentSegment()
            }
            val initialRoute = audio.routedDevice?.let { routeName(it) } ?: routeSnapshot.shortRouteLabel
            CaptureState.update {
                it.copy(
                    phase = if (proactive) CapturePhase.Standby else CapturePhase.Recording,
                    reason = when {
                        startsSleeping -> initialSleepText
                        proactive -> "主动感知 · 监听待机"
                        else -> "正在收音"
                    },
                    sampleFrames = baseFrames,
                    speechFrames = 0L,
                    startedElapsedMs = start,
                    lastHeartbeatElapsedMs = start,
                    route = initialRoute,
                    amplitude = 0f,
                    scheduleState = if (startsSleeping) initialSchedule.stateName else SCHEDULE_STATE_ACTIVE,
                    nextScheduleTransitionMs = if (startsSleeping) initialSchedule.nextTransitionMs else null,
                    noticeIssuedAtMs = null,
                )
            }
            activePipeline = pipeline
            val audioThread = Thread({readLoop(audio,pipeline,baseFrames,proactive,!startsSleeping)},"memoweave-audio")
            audioThread.start()
            worker = audioThread
            controlHandler.removeCallbacks(controlCheck)
            controlHandler.postDelayed(controlCheck, SyncCoordinator.CAPTURE_CONTROL_INTERVAL_MS)
            controlHandler.removeCallbacks(scheduleCheck)
            if (proactive) controlHandler.postDelayed(scheduleCheck, SCHEDULE_CHECK_INTERVAL_MS)
            pendingPipeline=null
            }finally{ioGate.unlock()}
            SyncCoordinator.pushCaptureStatusNow(applicationContext)
            notifyExternalSurfaces()
        }catch(sec:SecurityException){
            try{pendingPipeline?.close()}catch(_:Exception){}
            stopCapture(CapturePhase.Unavailable,"无法在后台启动收音，请回到织记应用后重试")
            if (startId >= 0) stopSelf(startId) else stopSelf()
        }catch(_:Exception){
            try{pendingPipeline?.close()}catch(_:Exception){}
            stopCapture(CapturePhase.Unavailable,"本机收音未就绪，请检查麦克风、模型与缓存")
            if (startId >= 0) stopSelf(startId) else stopSelf()
        }
    }
    private sealed class HotSwapResult {
        data class Recovered(val audio: AudioRecord) : HotSwapResult()
        data class Failed(val oldReleased: Boolean) : HotSwapResult()
    }

    private fun readLoop(initialAudio:AudioRecord,pipeline:AudioPipeline,baseFrames:Long,proactive:Boolean,initiallyStarted:Boolean) {
        var audio = initialAudio
        var audioReleased = false
        val recoveryTracker = AudioReadRecoveryTracker()
        val samples=ShortArray(512);var sessionFrames=0L;var proactiveRecordedFrames=0L;var currentSpeechFrames=0L;var lastNotify=0L;var lastNotifiedPhase:CapturePhase?=null;var lastNotifiedText:String?=null;var lastUiUpdate=0L;var lastPublishedPhase:CapturePhase?=null;var quietSinceMs=0L;var smoothAmp=0f;var micStarted=initiallyStarted
        try {
            while(running.get()) {
                val loopDenied = denialReason(onStart = false)
                if(loopDenied != null){stopCapture(CapturePhase.Unavailable,loopDenied);stopSelf();break}
                val sched = if (proactive) scheduleDecision else null
                if (proactive && sched != null && !sched.active) {
                    if (micStarted) {
                        pipeline.discardAndResetForSleep()
                        ioGate.withLock {
                            if (recorder === audio) {
                                runCatching { audio.stop() }
                            }
                        }
                        clearCurrentSegment()
                        releaseWakeLock()
                        micStarted = false
                    }
                    vadSpeechActive = false;currentSpeechFrames = 0L;smoothAmp = 0f
                    LiveAudioMeter.resetToIdle()
                    val now = SystemClock.elapsedRealtime()
                    val sleepText = formatScheduleSleepBadge(sched.stateName, sched.nextTransitionMs)
                    CaptureState.update { prev ->
                        prev.copy(
                            phase = CapturePhase.Standby,
                            reason = sleepText,
                            speechFrames = 0L,
                            lastHeartbeatElapsedMs = now,
                            amplitude = 0f,
                            levels = List(16) { 0f },
                            scheduleState = sched.stateName,
                            nextScheduleTransitionMs = sched.nextTransitionMs,
                        )
                    }
                    if (lastNotifiedText != sleepText || now - lastNotify > 15_000L) {
                        getSystemService(NotificationManager::class.java).notify(
                            NOTIFICATION,
                            notification(sleepText, speakingOverride = false, sleepState = sched.stateName),
                        )
                        if (lastNotifiedText != sleepText) notifyExternalSurfaces()
                        lastNotifiedText = sleepText;lastNotifiedPhase = CapturePhase.Standby;lastNotify = now
                    }
                    synchronized(scheduleWaitLock) {
                        if (running.get() && !scheduleDecision.active) {
                            runCatching { scheduleWaitLock.wait(500L) }
                        }
                    }
                    continue
                }
                if (!micStarted) {
                    val started = ioGate.withLock {
                        if (!running.get() || recorder !== audio) {
                            false
                        } else {
                            acquireOrRenewWakeLock(force = true)
                            audio.startRecording()
                            require(audio.recordingState == AudioRecord.RECORDSTATE_RECORDING)
                            true
                        }
                    }
                    if (!started) break
                    val wakeElapsed = SystemClock.elapsedRealtime()
                    val wakeUtc = System.currentTimeMillis()
                    if (proactive) {
                        pipeline.resetForNewStreamWindow(wakeUtc, wakeElapsed, 256L)
                    }
                    beginCurrentSegment(startedElapsedMs = wakeElapsed, startedUtcMs = wakeUtc, trackSampleFrames = !proactive)
                    micStarted = true;lastNotifiedText = null;lastNotifiedPhase = null
                }
                val read=audio.read(samples,0,samples.size,AudioRecord.READ_BLOCKING)
                if(read<=0) {
                    if (!running.get()) break
                    val action = recoveryTracker.evaluateReadResult(read, SystemClock.elapsedRealtime())
                    when (action) {
                        AudioReadFailureAction.CONTINUE_ZERO_GLITCH -> {
                            runCatching { Thread.sleep(25L) }
                            continue
                        }
                        AudioReadFailureAction.RECOVER_HOT_SWAP -> {
                            when (val swap = attemptHotSwapAudioRecord(audio, pipeline, proactive)) {
                                is HotSwapResult.Recovered -> {
                                    audio = swap.audio
                                    audioReleased = false
                                    lastNotifiedPhase = null
                                    lastNotifiedText = null
                                    continue
                                }
                                is HotSwapResult.Failed -> {
                                    if (swap.oldReleased) audioReleased = true
                                    if (running.get()) {
                                        stopCapture(CapturePhase.Unavailable, "麦克风线路切换后未恢复，请手动重新开始")
                                        stopSelf()
                                    }
                                    break
                                }
                            }
                        }
                        AudioReadFailureAction.STOP_UNAVAILABLE -> {
                            if (running.get()) {
                                stopCapture(CapturePhase.Unavailable, "音频输入已中断，请检查麦克风后重试")
                                stopSelf()
                            }
                            break
                        }
                    }
                }
                recoveryTracker.recordSuccessfulRead()
                if(!running.get()){samples.fill(0);break}
                val postReadDenied = denialReason(onStart = false)
                if(postReadDenied != null){samples.fill(0);stopCapture(CapturePhase.Unavailable,postReadDenied);stopSelf();break}
                if(proactive && !scheduleDecision.active){samples.fill(0);continue}
                sessionFrames+=read;val now=SystemClock.elapsedRealtime()
                acquireOrRenewWakeLock(now)
                if (!proactive) {
                    updateCurrentSegmentSampleFrames(sessionFrames)
                }
                var peak=0;for(i in 0 until read)peak=maxOf(peak,abs(samples[i].toInt()))
                val silenced=audio.activeRecordingConfiguration?.isClientSilenced==true
                if (!silenced && silentRouteDetector.observeFrame(peak, read, now)) {
                    if (recoveryTracker.requestExternalRouteRecovery(now) == AudioReadFailureAction.RECOVER_HOT_SWAP) {
                        samples.fill(0)
                        when (val swap = attemptHotSwapAudioRecord(audio, pipeline, proactive)) {
                            is HotSwapResult.Recovered -> {
                                audio = swap.audio
                                audioReleased = false
                                lastNotifiedPhase = null
                                lastNotifiedText = null
                                continue
                            }
                            is HotSwapResult.Failed -> {
                                if (swap.oldReleased) audioReleased = true
                                if (running.get()) {
                                    stopCapture(CapturePhase.Unavailable, "麦克风线路切换后未恢复，请手动重新开始")
                                    stopSelf()
                                }
                                break
                            }
                        }
                    }
                }
                val norm=(peak / 12000f).coerceIn(0f, 1f)
                smoothAmp = smoothAmp * 0.65f + norm * 0.35f
                pipeline.accept(samples,read,!silenced)
                val speakingNow = proactive && vadSpeechActive && !silenced
                if (speakingNow) {
                    currentSpeechFrames += read
                    proactiveRecordedFrames += read
                } else {
                    currentSpeechFrames = 0L
                }
                // In proactive mode, only accumulate actual speech-active frames (never silent Standby idle frames)
                // so Paused/Stopped never show a phantom wall-clock idle timer when 0s of speech was recorded.
                val total = baseFrames + if (proactive) proactiveRecordedFrames else sessionFrames
                val rawPhase = when {
                    silenced -> CapturePhase.Unavailable
                    proactive && speakingNow -> CapturePhase.AutoRecording
                    proactive -> CapturePhase.Standby
                    peak < 128 -> CapturePhase.Quiet
                    else -> CapturePhase.Recording
                }
                val phase = if (rawPhase == CapturePhase.Quiet) {
                    if (quietSinceMs == 0L) quietSinceMs = now
                    if (now - quietSinceMs >= 450L) CapturePhase.Quiet else (lastPublishedPhase ?: CapturePhase.Recording)
                } else {
                    quietSinceMs = 0L
                    rawPhase
                }
                val reason = when (phase) {
                    CapturePhase.Unavailable -> if (silenced) "通话或外部应用占用麦克风，结束后自动恢复" else "麦克风暂时不可用"
                    CapturePhase.AutoRecording -> "检测到人声 · 自动录制中"
                    CapturePhase.Standby -> "主动感知 · 监听待机"
                    else -> "正在收音"
                }
                val phaseChanged = phase != lastPublishedPhase
                val updateUi = phaseChanged || (now - lastUiUpdate >= 200L)
                if (updateUi) {
                    lastUiUpdate = now
                    lastPublishedPhase = phase
                    val currentRoute = routeName(audio.routedDevice)
                    CaptureState.update { prev ->
                        val bar = when {
                            silenced -> 0.05f
                            proactive && !speakingNow -> maxOf(0.07f, smoothAmp * 0.55f)
                            else -> maxOf(0.08f, smoothAmp)
                        }
                        val nextLevels = prev.levels.drop(1) + bar
                        prev.copy(
                            phase=phase,
                            reason=reason,
                            sampleFrames=total,
                            speechFrames=currentSpeechFrames,
                            lastHeartbeatElapsedMs=now,
                            route=currentRoute,
                            amplitude=if (silenced) 0f else smoothAmp,
                            levels=nextLevels,
                            scheduleState=SCHEDULE_STATE_ACTIVE,
                            nextScheduleTransitionMs=null,
                        )
                    }
                }
                samples.fill(0)
                val activeBookmarkNotice = bookmarkNoticeText?.takeIf { now < bookmarkNoticeUntilElapsedMs }
                if(activeBookmarkNotice == null && (phase != lastNotifiedPhase || now-lastNotify>1200)){
                    val notifyText = when (phase) {
                        CapturePhase.Unavailable -> if (silenced) "通话或外部应用占用麦克风，结束后自动恢复" else "麦克风暂时不可用，请检查"
                        CapturePhase.AutoRecording -> "检测到人声 · 正在自动录制，停顿后自动保存同步"
                        CapturePhase.Standby -> "监听待机中 · 说话自动开始，静音不存空片"
                        else -> "正在收音；可随时暂停或停止"
                    }
                    getSystemService(NotificationManager::class.java).notify(
                        NOTIFICATION,
                        notification(notifyText, speakingOverride = (phase == CapturePhase.AutoRecording)),
                    )
                    lastNotifiedPhase=phase
                    lastNotifiedText=notifyText
                    lastNotify=now
                }
            }
        }catch(_:Exception){if(running.get()){stopCapture(CapturePhase.Unavailable,"音频输入已中断，请检查麦克风后重试");stopSelf()}}
        finally {
            samples.fill(0)
            try {
                pipeline.close()
                lastManualMicroClipDiscarded = !proactive && pipeline.discardedMicroClipOnClose
            } catch (_: Exception) {
                CaptureState.update { it.copy(reason = "本次末尾音频未保存，请检查缓存") }
            }
            if (!audioReleased) {
                try {
                    if (audio.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                        audio.stop()
                    }
                } catch (_: Exception) {
                }
                try {
                    audio.release()
                } catch (_: Exception) {
                }
            }
        }
    }

    /**
     * Seamlessly rebuilds `AudioRecord` onto the fallback/next active audio input route when a
     * Bluetooth SCO / BLE headset disconnects mid-capture and tears down the active audio HAL handle.
     * - Detaches `oldAudio` from `AudioInputRouter` BEFORE calling `release()` so concurrent
     *   `AudioDeviceCallback` notifications on `mainHandler` never touch a released `AudioRecord`.
     * - Preserves all buffered PCM and active VAD utterance state via `pipeline.bridgeRouteHandoffGap(...)`
     *   so <0.9s opening syllables are never dropped and mid-sentence speech stays intact.
     */
    private fun attemptHotSwapAudioRecord(
        oldAudio: AudioRecord,
        pipeline: AudioPipeline,
        proactive: Boolean,
    ): HotSwapResult {
        if (!running.get() || denialReason(onStart = false) != null) {
            return HotSwapResult.Failed(oldReleased = false)
        }
        val swapStartedElapsedMs = SystemClock.elapsedRealtime()
        silentRouteDetector.reset()
        val detachedOld = ioGate.withLock {
            if (!running.get() || recorder !== oldAudio) {
                false
            } else {
                recorder = null
                true
            }
        }
        if (!detachedOld) return HotSwapResult.Failed(oldReleased = false)

        val router = AudioInputRouterRepository.get(this)
        router.detachRecorder(oldAudio)
        runCatching {
            if (oldAudio.recordingState == AudioRecord.RECORDSTATE_RECORDING) oldAudio.stop()
        }
        runCatching { oldAudio.release() }
        runCatching { Thread.sleep(220L) }
        if (!running.get() || denialReason(onStart = false) != null) {
            return HotSwapResult.Failed(oldReleased = true)
        }

        val min = AudioRecord.getMinBufferSize(16000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        if (min <= 0) return HotSwapResult.Failed(oldReleased = true)
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            return HotSwapResult.Failed(oldReleased = true)
        }

        val rebuilt = ioGate.withLock {
            if (!running.get() || recorder != null) return@withLock null
            val fresh = runCatching { createAudioRecord(min) }.getOrNull() ?: return@withLock null
            val routeSnapshot = runCatching {
                router.activateForCapture(fresh) { updatedRoute ->
                    if (updatedRoute.externalDisconnected) {
                        silentRouteDetector.armOnExternalDisconnect(SystemClock.elapsedRealtime())
                    }
                    CaptureState.update { it.copy(route = updatedRoute.shortRouteLabel) }
                    notifyExternalSurfaces()
                }
            }.getOrNull()
            val startedOk = runCatching {
                fresh.startRecording()
                fresh.recordingState == AudioRecord.RECORDSTATE_RECORDING
            }.getOrDefault(false)
            if (!startedOk) {
                router.detachRecorder(fresh)
                runCatching { fresh.release() }
                return@withLock null
            }
            recorder = fresh
            val resolvedRoute = fresh.routedDevice?.let { routeName(it) } ?: routeSnapshot?.shortRouteLabel ?: "手机内置麦克风"
            val preservedPhase = when {
                proactive && vadSpeechActive -> CapturePhase.AutoRecording
                proactive -> CapturePhase.Standby
                else -> CapturePhase.Recording
            }
            CaptureState.update {
                it.copy(
                    phase = preservedPhase,
                    reason = "已自动切换至 $resolvedRoute 继续收音",
                    route = resolvedRoute,
                )
            }
            notifyExternalSurfaces()
            fresh
        }
        return if (rebuilt != null) {
            val elapsedGapMs = (SystemClock.elapsedRealtime() - swapStartedElapsedMs).coerceAtLeast(32L)
            runCatching { pipeline.bridgeRouteHandoffGap(elapsedGapMs) }
            HotSwapResult.Recovered(rebuilt)
        } else {
            HotSwapResult.Failed(oldReleased = true)
        }
    }
    private fun stopCapture(
        phase:CapturePhase,
        reason:String,
        notifyDesktop:Boolean = true,
        abortPipeline:Boolean = false,
    ) {
        running.set(false)
        vadSpeechActive = false
        clearCurrentSegment()
        synchronized(scheduleWaitLock) {
            scheduleDecision = ScheduleDecision(active = true, reason = ScheduleReason.DISABLED)
            scheduleWaitLock.notifyAll()
        }
        controlHandler.removeCallbacks(controlCheck)
        controlHandler.removeCallbacks(scheduleCheck)
        ioGate.lock()
        val (audio,thread,pipe)=try {
            val triple=Triple(recorder,worker,activePipeline)
            recorder=null
            worker=null
            activePipeline=null
            if (abortPipeline) {
                triple.third?.abort()
            }
            try{triple.first?.stop()}catch(_:Exception){}
            CaptureState.captureOpen.set(false)
            triple
        }finally{ioGate.unlock()}
        if (thread != null) {
            if (thread != Thread.currentThread()) {
                runCatching { thread.join(1500) }
            }
            // readLoop owns audio.release() in its finally block to eliminate native use-after-release
            // if thread.join(1500) times out while audio.read() is still unwinding in HAL.
        } else {
            // No readLoop thread was ever started; release the initialized AudioRecord safely here.
            try { audio?.release() } catch (_: Exception) {}
        }
        // Bound-wait for in-flight memoweave-opus encode/save work before returning (critical for remote
        // emergency stop so PhoneControls does not ACK STOPPED while opus encoding/uploading is active).
        if (pipe != null) {
            pipe.awaitDrain(STOP_DRAIN_TIMEOUT_MS)
        } else {
            AudioPipeline.awaitDrain(STOP_DRAIN_TIMEOUT_MS)
        }
        runCatching { AudioInputRouterRepository.get(this).deactivateAfterCapture() }
        silentRouteDetector.reset()
        bookmarkNoticeText = null
        bookmarkNoticeUntilElapsedMs = 0L
        releaseWakeLock()
        LiveAudioMeter.resetToIdle()
        getSharedPreferences("capture-control",MODE_PRIVATE).edit().putBoolean("was-running",false).commit()
        val effectiveReason = if (phase == CapturePhase.Stopped && lastManualMicroClipDiscarded) {
            TRANSIENT_SHORT_AUDIO_NOTICE
        } else {
            reason
        }
        val noticeAt = if (isTransientCaptureNotice(effectiveReason)) System.currentTimeMillis() else null
        CaptureState.update {
            it.copy(
                phase=phase,
                reason=effectiveReason,
                sampleFrames=if (phase == CapturePhase.Stopped) 0L else it.sampleFrames,
                speechFrames=0L,
                amplitude=0f,
                levels=if (phase == CapturePhase.Stopped) List(16) { 0f } else it.levels,
                scheduleState=SCHEDULE_STATE_ACTIVE,
                nextScheduleTransitionMs=null,
                noticeIssuedAtMs=noticeAt,
            )
        }
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        notifyExternalSurfaces()
        if (notifyDesktop) {
            SyncCoordinator.pushCaptureStatusNow(applicationContext)
        }
    }
    override fun onDestroy(){
        controlHandler.removeCallbacks(controlCheck)
        controlHandler.removeCallbacks(scheduleCheck)
        if(running.get())stopCapture(CapturePhase.Interrupted,"收音服务已中断，请手动开始") else {
            runCatching { AudioInputRouterRepository.get(this).deactivateAfterCapture() }
            releaseWakeLock()
        }
        memoweave.sync.LanReconnectMonitor.release()
        if(instance?.get()===this)instance=null
        super.onDestroy()
    }
    companion object {
        private const val STOP_DRAIN_TIMEOUT_MS = 2_500L
        internal const val FAILURE_STOP_THREAD_NAME = "memoweave-capture-stop"
        private val failureStopExecutor = java.util.concurrent.ThreadPoolExecutor(
            1,
            1,
            30L,
            java.util.concurrent.TimeUnit.SECONDS,
            java.util.concurrent.LinkedBlockingQueue(),
            { r -> Thread(r, FAILURE_STOP_THREAD_NAME).apply { isDaemon = true } },
        ).apply { allowCoreThreadTimeOut(true) }

        internal fun dispatchAsyncFailureStop(action: () -> Unit) {
            failureStopExecutor.execute(action)
        }

        @Volatile private var instance:java.lang.ref.WeakReference<CaptureService>?=null
        private val segmentLock = Any()
        private var currentSegmentStartedElapsedMs: Long = -1L
        private var currentSegmentStartedUtcMs: Long = -1L
        private var currentSegmentTracksFrames: Boolean = false
        private val currentSegmentSampleFrames = AtomicLong(0L)

        internal fun beginCurrentSegment(
            startedElapsedMs: Long,
            startedUtcMs: Long,
            trackSampleFrames: Boolean,
        ) {
            synchronized(segmentLock) {
                currentSegmentStartedElapsedMs = startedElapsedMs
                currentSegmentStartedUtcMs = startedUtcMs
                currentSegmentTracksFrames = trackSampleFrames
                currentSegmentSampleFrames.set(0L)
            }
        }

        internal fun updateCurrentSegmentSampleFrames(frames: Long) {
            currentSegmentSampleFrames.set(frames.coerceAtLeast(0L))
        }

        internal fun clearCurrentSegment() {
            synchronized(segmentLock) {
                currentSegmentStartedElapsedMs = -1L
                currentSegmentStartedUtcMs = -1L
                currentSegmentTracksFrames = false
                currentSegmentSampleFrames.set(0L)
            }
        }

        /**
         * Returns the sample-frame count of the CURRENT post-resume manual audio segment when
         * [startedElapsedMs] matches the active segment, or null if no matching active segment exists.
         * Resets to 0 on every resume after Paused so voice bookmarks never drift backwards by
         * pre-pause duration.
         */
        fun currentSegmentSampleFramesFor(startedElapsedMs: Long?): Long? {
            if (startedElapsedMs == null || startedElapsedMs < 0L) return null
            return synchronized(segmentLock) {
                if (currentSegmentTracksFrames && currentSegmentStartedElapsedMs == startedElapsedMs) {
                    currentSegmentSampleFrames.get()
                } else {
                    null
                }
            }
        }

        fun currentSegmentStartedUtcMsOrNull(): Long? = synchronized(segmentLock) {
            currentSegmentStartedUtcMs.takeIf { it > 0L }
        }

        fun stopFromRemote(context:android.content.Context, revoked:Boolean = false):memoweave.contracts.MonotonicStamp {
            val service = instance?.get()
            if (service != null) {
                if (revoked) {
                    service.stopCapture(
                        CapturePhase.Unavailable,
                        "电脑尚未授权手机采集，请在电脑「设置 → 采集与设备」授权后重试",
                        notifyDesktop = false,
                        abortPipeline = true,
                    )
                    service.stopSelf()
                } else {
                    service.stopCapture(
                        CapturePhase.Paused,
                        "已按电脑控制暂停，请在手机确认后继续",
                        notifyDesktop = false,
                        abortPipeline = true,
                    )
                }
            } else {
                AudioPipeline.awaitDrain(STOP_DRAIN_TIMEOUT_MS)
            }
            check(!CaptureState.captureOpen.get())
            return memoweave.contracts.MonotonicStamp(memoweave.sync.PhoneIds.boot(context),memoweave.sync.PhoneIds.device(context),SystemClock.elapsedRealtime())
        }
        fun notifyScheduleChanged() {
            val service = instance?.get() ?: return
            if (service.running.get() && service.proactiveMode) {
                service.evaluateAndApplySchedule()
                service.notifyExternalSurfaces()
            }
        }
        fun notifyAudioInputPreferenceChanged(context: android.content.Context) {
            val router = AudioInputRouterRepository.get(context)
            router.reapplyIfActive()
            val service = instance?.get()
            if (service != null && service.running.get()) {
                val updatedRoute = runCatching {
                    service.recorder?.routedDevice?.let { service.routeName(it) }
                }.getOrNull() ?: router.state.value.shortRouteLabel
                CaptureState.update { it.copy(route = updatedRoute) }
                service.notifyExternalSurfaces()
            }
        }
        const val SCHEDULE_CHECK_INTERVAL_MS = 15_000L
        private const val WAKE_LOCK_TAG = "memoweave:capture-cpu"
        private const val BOOKMARK_NOTICE_DURATION_MS = 3_500L
        const val START="memoweave.capture.START";const val START_PROACTIVE="memoweave.capture.START_PROACTIVE";const val PAUSE="memoweave.capture.PAUSE";const val RESUME_SNOOZE="memoweave.capture.RESUME_SNOOZE";const val BOOKMARK_HIGHLIGHT="memoweave.capture.BOOKMARK_HIGHLIGHT";const val STOP="memoweave.capture.STOP";const val CHANNEL="capture-status";const val NOTIFICATION=10
    }
}

/**
 * Pure-JVM testable CPU WakeLock policy for Doze / screen-off recording continuity.
 * Holds a bounded `PARTIAL_WAKE_LOCK` ONLY during active audio capture/listening and immediately
 * releases it during schedule sleep or stop so pocket recording never drops while sleep costs 0%.
 */
internal object CaptureWakeLockPolicy {
    const val WAKE_LOCK_TIMEOUT_MS = 10L * 60L * 1000L
    const val WAKE_LOCK_RENEW_INTERVAL_MS = 5L * 60L * 1000L

    fun shouldHoldWakeLock(running: Boolean, proactive: Boolean, scheduleActive: Boolean): Boolean =
        running && (!proactive || scheduleActive)

    fun shouldRenewWakeLock(lastRenewElapsedMs: Long, nowElapsedMs: Long): Boolean =
        lastRenewElapsedMs <= 0L || (nowElapsedMs - lastRenewElapsedMs) >= WAKE_LOCK_RENEW_INTERVAL_MS
}
object StartGrant {
    internal const val MAX_TOKENS = 16
    internal const val DEFAULT_TTL_MS = 30_000L
    private val random = java.security.SecureRandom()
    private val issuedTokens = LinkedHashMap<Long, Long>()

    @Synchronized
    fun issue(nowMs: Long = System.currentTimeMillis()): Long {
        evictExpiredLocked(nowMs)
        while (issuedTokens.size >= MAX_TOKENS) {
            val oldestKey = issuedTokens.entries.iterator().next().key
            issuedTokens.remove(oldestKey)
        }
        var token: Long
        do {
            token = random.nextLong()
        } while (token == -1L || issuedTokens.containsKey(token))
        issuedTokens[token] = nowMs
        return token
    }

    @Synchronized
    fun consume(token: Long, nowMs: Long = System.currentTimeMillis()): Boolean {
        if (token == -1L) return false
        evictExpiredLocked(nowMs)
        val issuedAt = issuedTokens.remove(token) ?: return false
        return abs(nowMs - issuedAt) <= DEFAULT_TTL_MS
    }

    @Synchronized
    internal fun activeTokenCount(nowMs: Long = System.currentTimeMillis()): Int {
        evictExpiredLocked(nowMs)
        return issuedTokens.size
    }

    @Synchronized
    internal fun resetForTest() {
        issuedTokens.clear()
    }

    private fun evictExpiredLocked(nowMs: Long) {
        val it = issuedTokens.entries.iterator()
        while (it.hasNext()) {
            val issuedAt = it.next().value
            if (abs(nowMs - issuedAt) > DEFAULT_TTL_MS) {
                it.remove()
            }
        }
    }
}
