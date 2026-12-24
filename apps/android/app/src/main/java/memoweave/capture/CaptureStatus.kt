package memoweave.capture

import android.content.Context
import android.os.SystemClock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

const val TRANSIENT_SHORT_AUDIO_NOTICE = "录音时间过短或未检测到人声，已自动忽略"

fun isTransientCaptureNotice(reason: String): Boolean =
    reason == TRANSIENT_SHORT_AUDIO_NOTICE ||
        reason.contains("录音时间过短") ||
        reason.contains("未检测到人声")

enum class CapturePhase { Stopped, Recording, Quiet, Standby, AutoRecording, Paused, Unavailable, Interrupted }
data class CaptureStatus(
    val phase: CapturePhase=CapturePhase.Stopped,
    val reason: String="尚未开始收音",
    val sampleFrames: Long=0,
    val speechFrames: Long=0,
    val proactiveEnabled: Boolean=false,
    val startedElapsedMs: Long?=null,
    val lastHeartbeatElapsedMs: Long?=null,
    val route: String="未连接输入",
    val savedOnPhone: Int=0,
    val storedOnPrimary: Int=0,
    val processedOnPrimary: Int=0,
    val pendingAudioUploads: Int=0,
    val receiptRevision: Long=0L,
    val cacheReady:Boolean=false,
    val cacheBytes:Long=0,
    val cacheError:String?=null,
    val amplitude: Float = 0f,
    val levels: List<Float> = List(16) { 0f },
    val scheduleState: String = SCHEDULE_STATE_ACTIVE,
    val nextScheduleTransitionMs: Long? = null,
    val noticeIssuedAtMs: Long? = null,
) {
    val isScheduleSleeping: Boolean
        get() = scheduleState == SCHEDULE_STATE_SLEEPING || scheduleState == SCHEDULE_STATE_SNOOZED
}
object CaptureState {
    private const val PREFS_NAME = "capture-control"
    private const val KEY_PROACTIVE_VAD = "proactive_vad_enabled"
    internal val captureOpen=java.util.concurrent.atomic.AtomicBoolean(false)
    private val mutable=MutableStateFlow(CaptureStatus())
    val state=mutable.asStateFlow()
    private val authGrantSeqMutable = MutableStateFlow(0L)
    val authGrantSeq = authGrantSeqMutable.asStateFlow()
    private val controlStateSeqMutable = MutableStateFlow(0L)
    val controlStateSeq = controlStateSeqMutable.asStateFlow()

    @Synchronized fun update(change:(CaptureStatus)->CaptureStatus) {mutable.value=change(mutable.value)}

    fun clearTransientNoticeIfUnchanged(expectedReason: String? = null) {
        update { current ->
            if (current.phase == CapturePhase.Stopped &&
                isTransientCaptureNotice(current.reason) &&
                (expectedReason == null || current.reason == expectedReason)
            ) {
                current.copy(reason = "尚未开始收音", noticeIssuedAtMs = null)
            } else {
                current
            }
        }
    }

    fun isProactiveEnabled(context: Context): Boolean =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_PROACTIVE_VAD, false)

    fun setProactiveEnabled(context: Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit().putBoolean(KEY_PROACTIVE_VAD, enabled).commit()
        update { it.copy(proactiveEnabled = enabled) }
    }

    fun notifyAuthorizationGranted() {
        if (!captureOpen.get()) {
            update { current ->
                if (current.phase == CapturePhase.Unavailable || current.reason.contains("授权")) {
                    current.copy(
                        phase = CapturePhase.Stopped,
                        reason = if (current.proactiveEnabled) "已获电脑授权，准备进入主动感知" else "电脑已授权，可开始收音",
                    )
                } else {
                    current
                }
            }
        }
        authGrantSeqMutable.value = authGrantSeqMutable.value + 1L
        controlStateSeqMutable.value = controlStateSeqMutable.value + 1L
    }

    fun notifyControlStateChanged(captureAllowed: Boolean) {
        if (captureAllowed) {
            notifyAuthorizationGranted()
            return
        }
        if (!captureOpen.get()) {
            update { current ->
                if (current.reason.contains("已授权") || current.reason.contains("已获电脑授权")) {
                    current.copy(
                        reason = "电脑尚未授权手机采集，请在电脑「设置 → 采集与设备」授权并同步",
                    )
                } else {
                    current
                }
            }
        }
        controlStateSeqMutable.value = controlStateSeqMutable.value + 1L
    }

    fun recover(context: Context) {
        val preferences=context.getSharedPreferences(PREFS_NAME,Context.MODE_PRIVATE)
        val proactive = preferences.getBoolean(KEY_PROACTIVE_VAD, false)
        update { it.copy(proactiveEnabled = proactive) }
        if(captureOpen.get())return
        if(preferences.getBoolean("was-running",false)) {
            preferences.edit().putBoolean("was-running",false).commit()
            update {it.copy(phase=CapturePhase.Interrupted,reason=if (proactive) "上次主动感知已中断，回到应用后自动恢复" else "上次收音已中断，请手动重新开始",startedElapsedMs=null,lastHeartbeatElapsedMs=SystemClock.elapsedRealtime())}
        }
    }
}
