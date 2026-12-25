package memoweave.capture

import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import memoweave.MainActivity
import memoweave.R
import memoweave.sync.PhoneControls
import java.security.MessageDigest
import java.security.SecureRandom

object CaptureQuickActions {
    const val EXTRA_QUICK_ACTION = "memoweave.extra.QUICK_ACTION"
    const val EXTRA_QUICK_ACTION_TOKEN = "memoweave.extra.QUICK_ACTION_TOKEN"
    const val ACTION_START_RECORD = "start_record"
    const val ACTION_VOICE_MEMO = "voice_memo"
    const val ACTION_OPEN_CAPTURE = "open_capture"

    private const val TOKEN_PREFS = "memoweave-quick-action-auth"
    private const val KEY_TOKEN = "token_hex"
    private val ALLOWED_ACTIONS = setOf(ACTION_START_RECORD, ACTION_VOICE_MEMO, ACTION_OPEN_CAPTURE)
    private val tokenLock = Any()

    internal fun generateQuickActionTokenHex(random: SecureRandom = SecureRandom()): String {
        val bytes = ByteArray(16)
        random.nextBytes(bytes)
        val sb = StringBuilder(32)
        for (b in bytes) {
            sb.append(String.format(java.util.Locale.ROOT, "%02x", b.toInt() and 0xFF))
        }
        return sb.toString()
    }

    internal fun verifyQuickActionTokenConstantTime(expected: String?, provided: String?): Boolean {
        if (expected.isNullOrBlank() || provided.isNullOrBlank()) return false
        val expectedBytes = expected.toByteArray(Charsets.UTF_8)
        val providedBytes = provided.toByteArray(Charsets.UTF_8)
        if (expectedBytes.size != providedBytes.size) return false
        return MessageDigest.isEqual(expectedBytes, providedBytes)
    }

    internal fun resolveVerifiedQuickAction(
        rawAction: String?,
        expectedToken: String?,
        providedToken: String?,
    ): String? {
        val action = rawAction?.trim().orEmpty()
        if (action !in ALLOWED_ACTIONS) return null
        if (!verifyQuickActionTokenConstantTime(expectedToken, providedToken)) return null
        return action
    }

    fun getOrCreateAppPrivateToken(context: Context): String = synchronized(tokenLock) {
        val prefs = context.applicationContext.getSharedPreferences(TOKEN_PREFS, Context.MODE_PRIVATE)
        val existing = prefs.getString(KEY_TOKEN, null)?.trim()
        if (!existing.isNullOrEmpty() && existing.length == 32) {
            return@synchronized existing
        }
        val fresh = generateQuickActionTokenHex()
        prefs.edit().putString(KEY_TOKEN, fresh).commit()
        fresh
    }

    fun verifyIntentToken(context: Context, providedToken: String?): Boolean {
        val expected = synchronized(tokenLock) {
            context.applicationContext
                .getSharedPreferences(TOKEN_PREFS, Context.MODE_PRIVATE)
                .getString(KEY_TOKEN, null)
                ?.trim()
        }
        return verifyQuickActionTokenConstantTime(expected, providedToken)
    }

    fun buildMainActivityIntent(context: Context, quickAction: String): Intent =
        Intent(context.applicationContext, MainActivity::class.java).apply {
            action = Intent.ACTION_MAIN
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            putExtra(EXTRA_QUICK_ACTION, quickAction)
            putExtra(EXTRA_QUICK_ACTION_TOKEN, getOrCreateAppPrivateToken(context))
        }

    fun extractVerifiedQuickAction(context: Context, intent: Intent?): String? {
        if (intent == null) return null
        val rawAction = intent.getStringExtra(EXTRA_QUICK_ACTION)
        val providedToken = intent.getStringExtra(EXTRA_QUICK_ACTION_TOKEN)
        intent.removeExtra(EXTRA_QUICK_ACTION)
        intent.removeExtra(EXTRA_QUICK_ACTION_TOKEN)
        if (rawAction.isNullOrBlank()) return null
        val expected = synchronized(tokenLock) {
            context.applicationContext
                .getSharedPreferences(TOKEN_PREFS, Context.MODE_PRIVATE)
                .getString(KEY_TOKEN, null)
                ?.trim()
        }
        return resolveVerifiedQuickAction(rawAction, expected, providedToken)
    }

    /**
     * On Android 14+ (API 34 / UPSIDE_DOWN_CAKE), starting a `microphone` foreground service from a
     * background BroadcastReceiver or Quick Settings TileService throws `SecurityException` or
     * `ForegroundServiceDidNotStartInTimeException`. Route quick-start through `MainActivity` instead.
     */
    fun shouldRouteQuickStartViaActivity(
        sdkInt: Int = Build.VERSION.SDK_INT,
        alreadyCapturing: Boolean = false,
        appInForeground: Boolean = false,
    ): Boolean = !alreadyCapturing && sdkInt >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && !appInForeground

    fun isProcessInForeground(): Boolean = runCatching {
        val info = android.app.ActivityManager.RunningAppProcessInfo()
        android.app.ActivityManager.getMyMemoryState(info)
        info.importance == android.app.ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND
    }.getOrDefault(false)
}

data class RecordingTilePresentation(
    val active: Boolean,
    val tileState: Int,
    val label: String,
    val subtitle: String,
)

fun resolveRecordingTilePresentation(status: CaptureStatus): RecordingTilePresentation {
    val isRecording = status.phase == CapturePhase.Recording ||
        status.phase == CapturePhase.Quiet ||
        status.phase == CapturePhase.AutoRecording
    val isStandbyListening = status.phase == CapturePhase.Standby && !status.isScheduleSleeping
    val isSleeping = status.phase == CapturePhase.Standby && status.isScheduleSleeping
    return when {
        status.phase == CapturePhase.AutoRecording -> RecordingTilePresentation(
            active = true,
            tileState = Tile.STATE_ACTIVE,
            label = "织记录音",
            subtitle = "正在录音",
        )
        isRecording -> RecordingTilePresentation(
            active = true,
            tileState = Tile.STATE_ACTIVE,
            label = "织记录音",
            subtitle = "正在录音",
        )
        isStandbyListening -> RecordingTilePresentation(
            active = true,
            tileState = Tile.STATE_ACTIVE,
            label = "织记录音",
            subtitle = "正在录音 · 主动监听",
        )
        isSleeping -> RecordingTilePresentation(
            active = false,
            tileState = Tile.STATE_INACTIVE,
            label = "织记录音",
            subtitle = "点击快速录音",
        )
        status.phase == CapturePhase.Paused -> RecordingTilePresentation(
            active = false,
            tileState = Tile.STATE_INACTIVE,
            label = "织记录音",
            subtitle = "已暂停 · 点击快速录音",
        )
        else -> RecordingTilePresentation(
            active = false,
            tileState = Tile.STATE_INACTIVE,
            label = "织记录音",
            subtitle = "点击快速录音",
        )
    }
}

class RecordingTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        syncTile()
    }

    override fun onTileAdded() {
        super.onTileAdded()
        syncTile()
    }

    override fun onClick() {
        super.onClick()
        val currentlyOpen = CaptureState.captureOpen.get() ||
            resolveRecordingTilePresentation(CaptureState.state.value).active
        if (currentlyOpen) {
            runCatching {
                startService(Intent(this, CaptureService::class.java).setAction(CaptureService.PAUSE))
            }
            applyPresentation(
                RecordingTilePresentation(
                    active = false,
                    tileState = Tile.STATE_INACTIVE,
                    label = "织记录音",
                    subtitle = "点击快速录音",
                ),
            )
            return
        }

        val canStartDirectly = !CaptureQuickActions.shouldRouteQuickStartViaActivity(
            sdkInt = Build.VERSION.SDK_INT,
            alreadyCapturing = false,
            appInForeground = false,
        ) && CapturePermissions.ready(this) && PhoneControls.captureAllowed(this)

        val startedDirectly = if (canStartDirectly) {
            runCatching {
                val startIntent = Intent(this, CaptureService::class.java)
                    .setAction(CaptureService.START)
                    .putExtra("visible-grant", StartGrant.issue())
                startForegroundService(startIntent)
                true
            }.getOrDefault(false)
        } else {
            false
        }

        if (startedDirectly) {
            applyPresentation(
                RecordingTilePresentation(
                    active = true,
                    tileState = Tile.STATE_ACTIVE,
                    label = "织记录音",
                    subtitle = "正在录音",
                ),
            )
        } else {
            val action = if (CapturePermissions.ready(this) && PhoneControls.captureAllowed(this)) {
                CaptureQuickActions.ACTION_START_RECORD
            } else {
                CaptureQuickActions.ACTION_OPEN_CAPTURE
            }
            launchMainActivityAndCollapse(action)
        }
    }

    private fun syncTile() {
        applyPresentation(resolveRecordingTilePresentation(CaptureState.state.value))
    }

    private fun applyPresentation(presentation: RecordingTilePresentation) {
        val tile = qsTile ?: return
        tile.state = presentation.tileState
        tile.label = presentation.label
        tile.subtitle = presentation.subtitle
        runCatching {
            tile.icon = Icon.createWithResource(this, R.drawable.ic_stat_memoweave_mic)
        }
        tile.updateTile()
    }

    private fun launchMainActivityAndCollapse(quickAction: String) {
        val intent = CaptureQuickActions.buildMainActivityIntent(this, quickAction)
        if (Build.VERSION.SDK_INT >= 34) {
            val pendingIntent = PendingIntent.getActivity(
                this,
                201,
                intent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            runCatching { startActivityAndCollapse(pendingIntent) }
        } else {
            @Suppress("DEPRECATION")
            runCatching { startActivityAndCollapse(intent) }
        }
    }

    companion object {
        fun requestRefresh(context: Context) {
            val app = context.applicationContext
            runCatching {
                requestListeningState(app, ComponentName(app, RecordingTileService::class.java))
            }
        }
    }
}
