package memoweave.sync

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.BatteryManager
import android.os.PowerManager

data class SyncEnvironmentSnapshot(
    val hasActiveNetwork: Boolean,
    val isWifiOrEthernet: Boolean,
    val isMetered: Boolean,
    val batteryPercent: Int,
    val isCharging: Boolean,
    val isPowerSaveMode: Boolean,
)

enum class AutoSyncDisposition {
    ALLOW_FULL,
    ALLOW_CONSERVATIVE,
    DEFER_METERED_CELLULAR,
    DEFER_LOW_BATTERY,
    DEFER_OFFLINE,
}

data class SyncPowerDecision(
    val disposition: AutoSyncDisposition,
    val heartbeatIntervalMs: Long,
    val foregroundPollIntervalMs: Long,
    val calmNotice: String? = null,
) {
    val shouldRunAutoSync: Boolean
        get() = disposition == AutoSyncDisposition.ALLOW_FULL ||
            disposition == AutoSyncDisposition.ALLOW_CONSERVATIVE
}

data class CaptureHeartbeatDecision(
    val shouldPollControl: Boolean,
    val intervalMs: Long,
)

/**
 * Pure-JVM testable policy governing silent background / auto-sync behavior across
 * Wi-Fi vs metered cellular networks, low-battery levels, and OS Battery Saver mode.
 *
 * Explicit user-initiated "立即同步" always remains allowed; this policy protects battery
 * and prevents pointless LAN socket timeouts on 4G/5G cellular or critical low battery.
 */
object SyncPowerAndNetworkPolicy {
    const val CRITICAL_BATTERY_PERCENT = 8
    const val LOW_BATTERY_PERCENT = 15

    const val NORMAL_HEARTBEAT_MS = 15_000L
    /**
     * Conservative heartbeat interval for Power Saver / low battery while on LAN Wi-Fi.
     * Must remain comfortably below Desktop `ACTIVE_RECEIPT_TTL_MS` (40_000ms) so live recording
     * cuts radio wakeups nearly in half without flickering Desktop's active indicator or delaying
     * Emergency Stop enforcement.
     */
    const val CONSERVATIVE_HEARTBEAT_MS = 28_000L
    const val DEFERRED_HEARTBEAT_MS = 60_000L

    const val NORMAL_FOREGROUND_POLL_MS = 6_000L
    const val CONSERVATIVE_FOREGROUND_POLL_MS = 30_000L

    const val METERED_CELLULAR_NOTICE = "当前为移动网络，已安全保存在本机，回到 Wi-Fi 后自动同步"
    const val LOW_BATTERY_DEFER_NOTICE = "电量较低，已暂停后台自动同步；录音仍安全保存在本机"

    /**
     * Policy for active-recording Desktop control heartbeats (`requestCaptureControl`).
     * Emergency Stop Iron Rule: whenever the phone is on local Wi-Fi/Ethernet, active recording
     * MUST continue polling Desktop control authority (even on critical low battery, at the
     * conservative 28s cadence < Desktop's 40s ACTIVE_RECEIPT_TTL_MS) so global Emergency Stop
     * or revocation takes effect promptly. Only offline / metered cellular defers LAN sockets.
     */
    fun evaluateCaptureControlHeartbeat(env: SyncEnvironmentSnapshot): CaptureHeartbeatDecision {
        if (!env.hasActiveNetwork || (!env.isWifiOrEthernet && env.isMetered)) {
            return CaptureHeartbeatDecision(
                shouldPollControl = false,
                intervalMs = DEFERRED_HEARTBEAT_MS,
            )
        }
        val safeBattery = env.batteryPercent.coerceIn(0, 100)
        val lowBattery = !env.isCharging && safeBattery <= LOW_BATTERY_PERCENT
        val interval = if (lowBattery || env.isPowerSaveMode) {
            CONSERVATIVE_HEARTBEAT_MS
        } else {
            NORMAL_HEARTBEAT_MS
        }
        return CaptureHeartbeatDecision(
            shouldPollControl = true,
            intervalMs = interval,
        )
    }

    fun evaluateAutoSync(
        env: SyncEnvironmentSnapshot,
        isUrgentFlush: Boolean = false,
    ): SyncPowerDecision {
        if (!env.hasActiveNetwork) {
            return SyncPowerDecision(
                disposition = AutoSyncDisposition.DEFER_OFFLINE,
                heartbeatIntervalMs = DEFERRED_HEARTBEAT_MS,
                foregroundPollIntervalMs = CONSERVATIVE_FOREGROUND_POLL_MS,
                calmNotice = null,
            )
        }
        // LAN Desktop is only reachable over local Wi-Fi/Ethernet (never metered cellular data).
        if (!env.isWifiOrEthernet && env.isMetered) {
            return SyncPowerDecision(
                disposition = AutoSyncDisposition.DEFER_METERED_CELLULAR,
                heartbeatIntervalMs = DEFERRED_HEARTBEAT_MS,
                foregroundPollIntervalMs = CONSERVATIVE_FOREGROUND_POLL_MS,
                calmNotice = METERED_CELLULAR_NOTICE,
            )
        }
        val safeBattery = env.batteryPercent.coerceIn(0, 100)
        if (!env.isCharging && safeBattery <= CRITICAL_BATTERY_PERCENT) {
            return SyncPowerDecision(
                disposition = AutoSyncDisposition.DEFER_LOW_BATTERY,
                heartbeatIntervalMs = DEFERRED_HEARTBEAT_MS,
                foregroundPollIntervalMs = CONSERVATIVE_FOREGROUND_POLL_MS,
                calmNotice = LOW_BATTERY_DEFER_NOTICE,
            )
        }
        val lowBattery = !env.isCharging && safeBattery <= LOW_BATTERY_PERCENT
        if (lowBattery || env.isPowerSaveMode) {
            if (!isUrgentFlush && lowBattery) {
                return SyncPowerDecision(
                    disposition = AutoSyncDisposition.DEFER_LOW_BATTERY,
                    heartbeatIntervalMs = DEFERRED_HEARTBEAT_MS,
                    foregroundPollIntervalMs = CONSERVATIVE_FOREGROUND_POLL_MS,
                    calmNotice = LOW_BATTERY_DEFER_NOTICE,
                )
            }
            return SyncPowerDecision(
                disposition = AutoSyncDisposition.ALLOW_CONSERVATIVE,
                heartbeatIntervalMs = CONSERVATIVE_HEARTBEAT_MS,
                foregroundPollIntervalMs = CONSERVATIVE_FOREGROUND_POLL_MS,
                calmNotice = null,
            )
        }
        return SyncPowerDecision(
            disposition = AutoSyncDisposition.ALLOW_FULL,
            heartbeatIntervalMs = NORMAL_HEARTBEAT_MS,
            foregroundPollIntervalMs = NORMAL_FOREGROUND_POLL_MS,
            calmNotice = null,
        )
    }

    /** Computes bounded exponential backoff delay for foreground pending-sync retries. */
    fun nextForegroundPollDelayMs(
        consecutiveFailures: Int,
        baseDelayMs: Long = NORMAL_FOREGROUND_POLL_MS,
        maxDelayMs: Long = 45_000L,
    ): Long {
        val safeBase = baseDelayMs.coerceAtLeast(1_000L)
        val safeMax = maxOf(safeBase, maxDelayMs)
        val shift = consecutiveFailures.coerceIn(0, 4)
        val scaled = safeBase * (1L shl shift)
        return scaled.coerceAtMost(safeMax)
    }

    fun inspect(context: Context): SyncEnvironmentSnapshot {
        val app = context.applicationContext
        val cm = runCatching { app.getSystemService(ConnectivityManager::class.java) }.getOrNull()
        val net = runCatching { cm?.activeNetwork }.getOrNull()
        val caps = runCatching { net?.let { cm?.getNetworkCapabilities(it) } }.getOrNull()
        val hasNet = net != null && caps != null
        val isWifiOrEth = caps?.let {
            it.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                it.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
        } == true
        val isMetered = when {
            caps == null -> false
            !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) -> true
            else -> runCatching { cm?.isActiveNetworkMetered == true }.getOrDefault(false)
        }

        val batteryIntent = runCatching {
            app.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        }.getOrNull()
        val level = batteryIntent?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = batteryIntent?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
        val batteryPct = if (level >= 0 && scale > 0) {
            ((level * 100) / scale).coerceIn(0, 100)
        } else {
            100
        }
        val status = batteryIntent?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
        val plugged = batteryIntent?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0
        val isCharging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL ||
            plugged > 0

        val pm = runCatching { app.getSystemService(PowerManager::class.java) }.getOrNull()
        val powerSave = runCatching { pm?.isPowerSaveMode == true }.getOrDefault(false)

        return SyncEnvironmentSnapshot(
            hasActiveNetwork = hasNet,
            isWifiOrEthernet = isWifiOrEth,
            isMetered = isMetered,
            batteryPercent = batteryPct,
            isCharging = isCharging,
            isPowerSaveMode = powerSave,
        )
    }
}
