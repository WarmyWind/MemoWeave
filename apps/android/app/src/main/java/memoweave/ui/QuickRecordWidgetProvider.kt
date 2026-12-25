package memoweave.ui

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.widget.RemoteViews
import memoweave.R
import memoweave.capture.CapturePermissions
import memoweave.capture.CapturePhase
import memoweave.capture.CaptureQuickActions
import memoweave.capture.CaptureService
import memoweave.capture.CaptureState
import memoweave.capture.CaptureStatus
import memoweave.capture.RecordingTileService
import memoweave.capture.StartGrant
import memoweave.sync.PhoneControls

data class QuickRecordWidgetPresentation(
    val active: Boolean,
    val paused: Boolean,
    val statusText: String,
    val primaryButtonText: String,
    val secondaryButtonText: String,
    val routeSummary: String,
)

fun resolveQuickRecordWidgetPresentation(status: CaptureStatus): QuickRecordWidgetPresentation {
    val isRecording = status.phase == CapturePhase.Recording ||
        status.phase == CapturePhase.Quiet ||
        status.phase == CapturePhase.AutoRecording
    val isStandbyListening = status.phase == CapturePhase.Standby && !status.isScheduleSleeping
    val isSleeping = status.phase == CapturePhase.Standby && status.isScheduleSleeping
    val active = isRecording || isStandbyListening
    val paused = status.phase == CapturePhase.Paused

    val statusText = when {
        status.phase == CapturePhase.AutoRecording -> "织记 · 检测到人声录制中"
        isRecording -> "织记 · 正在录音"
        isStandbyListening -> "织记 · 主动监听中"
        isSleeping -> "织记 · 非感知时段休眠"
        paused -> "织记 · 已暂停录音"
        else -> "织记 · 待机就绪"
    }
    val primaryButton = if (active) "暂停录音" else "开始录音"
    val route = status.route
        .takeIf { it.isNotBlank() && it != "未连接输入" }
        ?: "手机内置麦克风"

    return QuickRecordWidgetPresentation(
        active = active,
        paused = paused,
        statusText = statusText,
        primaryButtonText = primaryButton,
        secondaryButtonText = "快速语音备忘",
        routeSummary = route,
    )
}

/**
 * Non-exported (`android:exported="false"`) internal broadcast receiver for Home Screen widget
 * toggle clicks. Enforces BOTH OS-level non-exported isolation AND constant-time verification of
 * the persisted 128-bit app-private token attached to widget `PendingIntent`s.
 */
class QuickRecordWidgetActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != QuickRecordWidgetProvider.ACTION_TOGGLE_RECORDING) return
        val token = intent.getStringExtra(CaptureQuickActions.EXTRA_QUICK_ACTION_TOKEN)
        if (!CaptureQuickActions.verifyIntentToken(context, token)) return
        QuickRecordWidgetProvider.handleToggleAction(context.applicationContext)
    }
}

class QuickRecordWidgetProvider : AppWidgetProvider() {
    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray,
    ) {
        val status = CaptureState.state.value
        for (widgetId in appWidgetIds) {
            appWidgetManager.updateAppWidget(widgetId, buildRemoteViews(context, status))
        }
    }

    companion object {
        const val ACTION_TOGGLE_RECORDING = "memoweave.widget.ACTION_TOGGLE_RECORDING"

        internal fun handleToggleAction(app: Context) {
            val currentlyOpen = CaptureState.captureOpen.get() ||
                resolveQuickRecordWidgetPresentation(CaptureState.state.value).active
            if (currentlyOpen) {
                runCatching {
                    app.startService(Intent(app, CaptureService::class.java).setAction(CaptureService.PAUSE))
                }
                refreshAll(app)
                RecordingTileService.requestRefresh(app)
                return
            }

            val canStartDirectly = !CaptureQuickActions.shouldRouteQuickStartViaActivity(
                sdkInt = Build.VERSION.SDK_INT,
                alreadyCapturing = false,
                appInForeground = CaptureQuickActions.isProcessInForeground(),
            ) && CapturePermissions.ready(app) && PhoneControls.captureAllowed(app)

            val startedDirectly = if (canStartDirectly) {
                runCatching {
                    val startIntent = Intent(app, CaptureService::class.java)
                        .setAction(CaptureService.START)
                        .putExtra("visible-grant", StartGrant.issue())
                    app.startForegroundService(startIntent)
                    true
                }.getOrDefault(false)
            } else {
                false
            }

            if (!startedDirectly) {
                val action = if (CapturePermissions.ready(app) && PhoneControls.captureAllowed(app)) {
                    CaptureQuickActions.ACTION_START_RECORD
                } else {
                    CaptureQuickActions.ACTION_OPEN_CAPTURE
                }
                runCatching {
                    app.startActivity(CaptureQuickActions.buildMainActivityIntent(app, action))
                }
            }
            refreshAll(app)
            RecordingTileService.requestRefresh(app)
        }

        fun buildRemoteViews(context: Context, status: CaptureStatus): RemoteViews {
            val presentation = resolveQuickRecordWidgetPresentation(status)
            val views = RemoteViews(context.packageName, R.layout.widget_quick_record)
            views.setTextViewText(R.id.widget_status_text, presentation.statusText)
            views.setTextViewText(R.id.widget_route_text, presentation.routeSummary)
            views.setTextViewText(R.id.widget_btn_toggle, presentation.primaryButtonText)
            views.setTextViewText(R.id.widget_btn_voice_memo, presentation.secondaryButtonText)

            val toggleBg = if (presentation.active) {
                R.drawable.widget_btn_recording_bg
            } else {
                R.drawable.widget_btn_primary_bg
            }
            views.setInt(R.id.widget_btn_toggle, "setBackgroundResource", toggleBg)

            val iconTint = when {
                presentation.active -> 0xFFDC2626.toInt()
                presentation.paused -> 0xFFD97706.toInt()
                else -> 0xFF0F766E.toInt()
            }
            views.setInt(R.id.widget_mic_icon, "setColorFilter", iconTint)

            val togglePending = if (!presentation.active && Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                PendingIntent.getActivity(
                    context,
                    101,
                    CaptureQuickActions.buildMainActivityIntent(context, CaptureQuickActions.ACTION_START_RECORD),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
            } else {
                val toggleIntent = Intent(context, QuickRecordWidgetActionReceiver::class.java)
                    .setAction(ACTION_TOGGLE_RECORDING)
                    .putExtra(
                        CaptureQuickActions.EXTRA_QUICK_ACTION_TOKEN,
                        CaptureQuickActions.getOrCreateAppPrivateToken(context),
                    )
                PendingIntent.getBroadcast(
                    context,
                    101,
                    toggleIntent,
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
            }
            views.setOnClickPendingIntent(R.id.widget_btn_toggle, togglePending)

            val voiceMemoPending = PendingIntent.getActivity(
                context,
                102,
                CaptureQuickActions.buildMainActivityIntent(context, CaptureQuickActions.ACTION_VOICE_MEMO),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            views.setOnClickPendingIntent(R.id.widget_btn_voice_memo, voiceMemoPending)

            val openCapturePending = PendingIntent.getActivity(
                context,
                103,
                CaptureQuickActions.buildMainActivityIntent(context, CaptureQuickActions.ACTION_OPEN_CAPTURE),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            views.setOnClickPendingIntent(R.id.widget_header, openCapturePending)

            return views
        }

        fun refreshAll(context: Context) {
            val app = context.applicationContext
            runCatching {
                val manager = AppWidgetManager.getInstance(app) ?: return
                val ids = manager.getAppWidgetIds(ComponentName(app, QuickRecordWidgetProvider::class.java))
                if (ids.isEmpty()) return
                val views = buildRemoteViews(app, CaptureState.state.value)
                for (id in ids) {
                    manager.updateAppWidget(id, views)
                }
            }
        }
    }
}
