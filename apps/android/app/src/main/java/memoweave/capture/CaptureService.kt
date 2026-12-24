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
import kotlin.math.abs

/** AudioRecord is opened only by a one-use visible-activity start grant. START_NOT_STICKY on every path. */
class CaptureService: Service() {
    private val running=AtomicBoolean(false)
    @Volatile private var proactiveMode=false
    @Volatile private var vadSpeechActive=false
    @Volatile private var recorder:AudioRecord?=null
    private var worker:Thread?=null
    @Volatile private var sessionTag:String?=null
    @Volatile private var lastManualMicroClipDiscarded=false
    @Volatile private var scheduleDecision=ScheduleDecision(active = true, reason = ScheduleReason.DISABLED)
    private val scheduleWaitLock=Object()
    private val ioGate=java.util.concurrent.locks.ReentrantLock()
    private val controlHandler = Handler(Looper.getMainLooper())
    private val controlCheck = object : Runnable {
        override fun run() {
            if (!running.get() || !CaptureState.captureOpen.get()) return
            SyncCoordinator.requestCaptureControl(this@CaptureService) { running.get() && CaptureState.captureOpen.get() }
            controlHandler.postDelayed(this, SyncCoordinator.CAPTURE_CONTROL_INTERVAL_MS)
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
            START -> {val grant=intent.getLongExtra("visible-grant",-1);if(!StartGrant.consume(grant)){stopSelf();return START_NOT_STICKY};startCapture(proactive = false)}
            START_PROACTIVE -> {val grant=intent.getLongExtra("visible-grant",-1);if(!StartGrant.consume(grant)){stopSelf();return START_NOT_STICKY};startCapture(proactive = true)}
            PAUSE -> stopCapture(CapturePhase.Paused, if (proactiveMode) "已暂停主动感知" else "已暂停收音")
            RESUME_SNOOZE -> if (running.get() && proactiveMode) {
                PerceptionScheduleRepository.get(this).clearSnooze()
                evaluateAndApplySchedule()
            }
            STOP -> {CaptureState.setProactiveEnabled(this, false);stopCapture(CapturePhase.Stopped,"已停止收音");stopSelf()}
            else -> {stopCapture(CapturePhase.Interrupted,"未恢复收音，请手动开始");stopSelf()}
        }
        return START_NOT_STICKY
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
            .apply { if (primaryAct != null) addAction(primaryAct); addAction(stopAct) }.build()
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
    private fun startCapture(proactive: Boolean) {
        if (running.get()) {
            if (proactiveMode == proactive) return
            stopCapture(CapturePhase.Stopped, "正在切换收音模式", notifyDesktop = false)
        }
        val denied = denialReason(onStart = true)
        if (denied != null) {
            CaptureState.update { it.copy(phase = CapturePhase.Unavailable, reason = denied) }
            stopSelf()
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
                    runCatching {
                        getSystemService(NotificationManager::class.java).notify(
                            NOTIFICATION,
                            notification(
                                if (speaking) "检测到人声 · 正在自动录制，停顿后自动保存同步" else "监听待机中 · 说话自动开始，静音不存空片",
                                speakingOverride = speaking,
                            ),
                        )
                    }
                },
            ) { error ->
                CaptureState.update {it.copy(cacheError=if(error is memoweave.cache.CacheFull)"手机缓存不足，部分片段未保存" else "部分片段未保存，请检查控制状态与缓存")}
                if(running.get() && sessionTag==tag){stopCapture(CapturePhase.Unavailable,if(error is memoweave.cache.CacheFull)"手机缓存不足，请先同步电脑" else "本机音频整理未完成，请检查缓存后重试");stopSelf()}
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
            val audioRouter = AudioInputRouterRepository.get(this)
            val routeSnapshot = audioRouter.activateForCapture(audio) { updatedRoute ->
                CaptureState.update { it.copy(route = updatedRoute.shortRouteLabel) }
                notifyExternalSurfaces()
            }
            if (!startsSleeping) {
                audio.startRecording();require(audio.recordingState==AudioRecord.RECORDSTATE_RECORDING)
            }
            CaptureState.captureOpen.set(true)
            getSharedPreferences("capture-control",MODE_PRIVATE).edit().putBoolean("was-running",true).commit()
            val prior = CaptureState.state.value
            val baseFrames = if (prior.phase == CapturePhase.Paused) prior.sampleFrames else 0L
            val start=SystemClock.elapsedRealtime()
            if (!startsSleeping) pipeline.beginAt(System.currentTimeMillis(),start,256)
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
            worker=Thread({readLoop(audio,pipeline,baseFrames,proactive,!startsSleeping)},"memoweave-audio").also {it.start()}
            controlHandler.removeCallbacks(controlCheck)
            controlHandler.postDelayed(controlCheck, SyncCoordinator.CAPTURE_CONTROL_INTERVAL_MS)
            controlHandler.removeCallbacks(scheduleCheck)
            if (proactive) controlHandler.postDelayed(scheduleCheck, SCHEDULE_CHECK_INTERVAL_MS)
            pendingPipeline=null
            }finally{ioGate.unlock()}
            SyncCoordinator.pushCaptureStatusNow(applicationContext)
            notifyExternalSurfaces()
        }catch(_:Exception){try{pendingPipeline?.close()}catch(_:Exception){};stopCapture(CapturePhase.Unavailable,"本机收音未就绪，请检查麦克风、模型与缓存");stopSelf()}
    }
    private fun readLoop(audio:AudioRecord,pipeline:AudioPipeline,baseFrames:Long,proactive:Boolean,initiallyStarted:Boolean) {
        val samples=ShortArray(512);var sessionFrames=0L;var proactiveRecordedFrames=0L;var currentSpeechFrames=0L;var lastNotify=0L;var lastNotifiedPhase:CapturePhase?=null;var lastNotifiedText:String?=null;var lastUiUpdate=0L;var lastPublishedPhase:CapturePhase?=null;var quietSinceMs=0L;var smoothAmp=0f;var micStarted=initiallyStarted
        try {
            while(running.get()) {
                val loopDenied = denialReason(onStart = false)
                if(loopDenied != null){stopCapture(CapturePhase.Unavailable,loopDenied);stopSelf();break}
                val sched = if (proactive) scheduleDecision else null
                if (proactive && sched != null && !sched.active) {
                    if (micStarted) {
                        pipeline.discardAndResetForSleep()
                        runCatching { audio.stop() }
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
                    audio.startRecording()
                    require(audio.recordingState == AudioRecord.RECORDSTATE_RECORDING)
                    if (proactive) {
                        pipeline.resetForNewStreamWindow(System.currentTimeMillis(), SystemClock.elapsedRealtime(), 256L)
                    }
                    micStarted = true;lastNotifiedText = null;lastNotifiedPhase = null
                }
                val read=audio.read(samples,0,samples.size,AudioRecord.READ_BLOCKING)
                if(read<=0) {if(running.get()){stopCapture(CapturePhase.Unavailable,"音频设备已中断");stopSelf()};break}
                if(!running.get()){samples.fill(0);break}
                val postReadDenied = denialReason(onStart = false)
                if(postReadDenied != null){samples.fill(0);stopCapture(CapturePhase.Unavailable,postReadDenied);stopSelf();break}
                if(proactive && !scheduleDecision.active){samples.fill(0);continue}
                sessionFrames+=read;val now=SystemClock.elapsedRealtime()
                var peak=0;for(i in 0 until read)peak=maxOf(peak,abs(samples[i].toInt()))
                val norm=(peak / 12000f).coerceIn(0f, 1f)
                smoothAmp = smoothAmp * 0.65f + norm * 0.35f
                val silenced=audio.activeRecordingConfiguration?.isClientSilenced==true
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
                    CapturePhase.Unavailable -> "系统暂未向织记提供音频"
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
                if(phase != lastNotifiedPhase || now-lastNotify>1200){
                    val notifyText = when (phase) {
                        CapturePhase.Unavailable -> "输入不可用，请检查"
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
        }catch(_:Exception){if(running.get()){stopCapture(CapturePhase.Unavailable,"音频输入已中断");stopSelf()}}
        finally {
            samples.fill(0)
            try {
                pipeline.close()
                lastManualMicroClipDiscarded = !proactive && pipeline.discardedMicroClipOnClose
            } catch (_: Exception) {
                CaptureState.update { it.copy(reason = "本次末尾音频未保存，请检查缓存") }
            }
        }
    }
    private fun stopCapture(phase:CapturePhase,reason:String,notifyDesktop:Boolean = true) {
        running.set(false)
        vadSpeechActive = false
        synchronized(scheduleWaitLock) {
            scheduleDecision = ScheduleDecision(active = true, reason = ScheduleReason.DISABLED)
            scheduleWaitLock.notifyAll()
        }
        controlHandler.removeCallbacks(controlCheck)
        controlHandler.removeCallbacks(scheduleCheck)
        ioGate.lock()
        val (audio,thread)=try {
            val pair=Pair(recorder,worker);recorder=null;worker=null
            try{pair.first?.stop()}catch(_:Exception){}
            CaptureState.captureOpen.set(false);pair
        }finally{ioGate.unlock()}
        if(thread!=Thread.currentThread())thread?.join(1500)
        try{audio?.release()}catch(_:Exception){}
        runCatching { AudioInputRouterRepository.get(this).deactivateAfterCapture() }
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
        stopForeground(STOP_FOREGROUND_REMOVE)
        notifyExternalSurfaces()
        if (notifyDesktop) {
            SyncCoordinator.pushCaptureStatusNow(applicationContext)
        }
    }
    override fun onDestroy(){
        controlHandler.removeCallbacks(controlCheck)
        controlHandler.removeCallbacks(scheduleCheck)
        if(running.get())stopCapture(CapturePhase.Interrupted,"收音服务已中断，请手动开始") else runCatching { AudioInputRouterRepository.get(this).deactivateAfterCapture() }
        memoweave.sync.LanReconnectMonitor.release()
        if(instance?.get()===this)instance=null
        super.onDestroy()
    }
    companion object {
        @Volatile private var instance:java.lang.ref.WeakReference<CaptureService>?=null
        fun stopFromRemote(context:android.content.Context, revoked:Boolean = false):memoweave.contracts.MonotonicStamp {
            instance?.get()?.let { service ->
                if (revoked) {
                    service.stopCapture(CapturePhase.Unavailable, "电脑尚未授权手机采集，请在电脑「设置 → 采集与设备」授权后重试", notifyDesktop = false)
                    service.stopSelf()
                } else {
                    service.stopCapture(CapturePhase.Paused, "已按电脑控制暂停，请在手机确认后继续", notifyDesktop = false)
                }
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
                val updatedRoute = service.recorder?.routedDevice?.let { service.routeName(it) }
                    ?: router.state.value.shortRouteLabel
                CaptureState.update { it.copy(route = updatedRoute) }
                service.notifyExternalSurfaces()
            }
        }
        const val SCHEDULE_CHECK_INTERVAL_MS = 15_000L
        const val START="memoweave.capture.START";const val START_PROACTIVE="memoweave.capture.START_PROACTIVE";const val PAUSE="memoweave.capture.PAUSE";const val RESUME_SNOOZE="memoweave.capture.RESUME_SNOOZE";const val STOP="memoweave.capture.STOP";const val CHANNEL="capture-status";const val NOTIFICATION=10
    }
}
object StartGrant {
    private var issued:Long?=null
    @Synchronized fun issue():Long {val token=java.security.SecureRandom().nextLong();issued=token;return token}
    @Synchronized fun consume(token:Long):Boolean {val valid=issued==token;issued=null;return valid}
}
