package memoweave.sync

import android.content.Context
import android.net.ConnectivityManager
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequest
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequest
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import java.io.IOException
import java.net.SocketException
import java.net.SocketTimeoutException
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.concurrent.TimeUnit

data class BackgroundSyncConfig(
    val uniqueWorkName: String = BackgroundSyncWorker.UNIQUE_WORK_NAME,
    val repeatIntervalMinutes: Long = BackgroundSyncWorker.REPEAT_INTERVAL_MINUTES,
    val existingWorkPolicy: ExistingPeriodicWorkPolicy = ExistingPeriodicWorkPolicy.KEEP,
    val requiredNetworkType: NetworkType = NetworkType.UNMETERED,
    val requiresBatteryNotLow: Boolean = true,
    val backoffPolicy: BackoffPolicy = BackoffPolicy.EXPONENTIAL,
    val backoffDelaySeconds: Long = 30L,
)

data class BackgroundSyncStatus(
    val enabled: Boolean = true,
    val lastRunAtMs: Long? = null,
    val lastRunClock: String? = null,
    val lastSummary: String? = null,
)

object BackgroundSyncScheduler {
    private const val PREFS_NAME = "memoweave-bg-sync"
    private const val KEY_ENABLED = "auto_sync_enabled"
    private const val KEY_LAST_RUN_MS = "last_run_at_ms"
    private const val KEY_LAST_SUMMARY = "last_summary"

    private val mutableStatus = MutableStateFlow(BackgroundSyncStatus())
    val status: StateFlow<BackgroundSyncStatus> = mutableStatus.asStateFlow()

    const val ONE_TIME_WORK_NAME = "memoweave-lan-unmetered-once"

    val defaultConfig: BackgroundSyncConfig = BackgroundSyncConfig()

    fun buildPeriodicWorkRequest(config: BackgroundSyncConfig = defaultConfig): PeriodicWorkRequest {
        val constraints = Constraints.Builder()
            .setRequiredNetworkType(config.requiredNetworkType)
            .setRequiresBatteryNotLow(config.requiresBatteryNotLow)
            .build()
        return PeriodicWorkRequestBuilder<BackgroundSyncWorker>(
            config.repeatIntervalMinutes,
            TimeUnit.MINUTES,
        )
            .setConstraints(constraints)
            .setBackoffCriteria(config.backoffPolicy, config.backoffDelaySeconds, TimeUnit.SECONDS)
            .addTag(config.uniqueWorkName)
            .build()
    }

    fun buildOneTimeUnmeteredWorkRequest(config: BackgroundSyncConfig = defaultConfig): OneTimeWorkRequest {
        val constraints = Constraints.Builder()
            .setRequiredNetworkType(NetworkType.UNMETERED)
            .build()
        return OneTimeWorkRequestBuilder<BackgroundSyncWorker>()
            .setConstraints(constraints)
            .setBackoffCriteria(config.backoffPolicy, config.backoffDelaySeconds, TimeUnit.SECONDS)
            .addTag(ONE_TIME_WORK_NAME)
            .build()
    }

    fun enqueueOneTimeUnmeteredSync(context: Context) {
        val app = context.applicationContext
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return
        runCatching {
            WorkManager.getInstance(app).enqueueUniqueWork(
                ONE_TIME_WORK_NAME,
                ExistingWorkPolicy.REPLACE,
                buildOneTimeUnmeteredWorkRequest(defaultConfig),
            )
        }
    }

    fun loadStatus(context: Context): BackgroundSyncStatus {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val enabled = prefs.getBoolean(KEY_ENABLED, true)
        val lastMs = prefs.getLong(KEY_LAST_RUN_MS, -1L).takeIf { it > 0L }
        val summary = prefs.getString(KEY_LAST_SUMMARY, null)?.takeIf { it.isNotBlank() }
        val clock = lastMs?.let { formatClock(it) }
        return BackgroundSyncStatus(enabled, lastMs, clock, summary).also { mutableStatus.value = it }
    }

    fun isEnabled(context: Context): Boolean = loadStatus(context).enabled

    fun setEnabled(context: Context, enabled: Boolean): BackgroundSyncStatus {
        val app = context.applicationContext
        val prefs = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putBoolean(KEY_ENABLED, enabled).apply()
        val updated = loadStatus(app)
        if (enabled) ensureScheduled(app) else cancel(app)
        return updated
    }

    fun recordRun(context: Context, summary: String, nowMs: Long = System.currentTimeMillis()) {
        val app = context.applicationContext
        val prefs = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putLong(KEY_LAST_RUN_MS, nowMs).putString(KEY_LAST_SUMMARY, summary).apply()
        loadStatus(app)
    }

    fun ensureScheduled(context: Context) {
        val app = context.applicationContext
        if (!isEnabled(app)) return
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return
        runCatching {
            WorkManager.getInstance(app).enqueueUniquePeriodicWork(
                defaultConfig.uniqueWorkName,
                defaultConfig.existingWorkPolicy,
                buildPeriodicWorkRequest(defaultConfig),
            )
        }
    }

    fun cancel(context: Context) {
        runCatching {
            val wm = WorkManager.getInstance(context.applicationContext)
            wm.cancelUniqueWork(defaultConfig.uniqueWorkName)
            wm.cancelUniqueWork(ONE_TIME_WORK_NAME)
        }
    }

    private fun formatClock(epochMs: Long): String = runCatching {
        Instant.ofEpochMilli(epochMs).atZone(ZoneId.systemDefault())
            .format(DateTimeFormatter.ofPattern("HH:mm"))
    }.getOrDefault("")
}

/**
 * Silent periodic & one-time background LAN auto-sync (WorkManager, UNMETERED Wi-Fi/LAN network).
 * Avoids waking on cellular data and accumulating multi-hour exponential backoff.
 * Automatically runs UDP/NSD LAN discovery if the paired Desktop IP changed via DHCP,
 * uploads pending encrypted audio clips, syncs hotwords & pending speaker claims, and
 * refreshes KB snapshot (which also supersedes any local offline drafts once transcribed).
 */
class BackgroundSyncWorker(
    appContext: Context,
    params: WorkerParameters,
) : CoroutineWorker(appContext, params) {

    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val app = applicationContext
        val isOneTimePendingSync = tags.contains(BackgroundSyncScheduler.ONE_TIME_WORK_NAME)
        if (!isOneTimePendingSync && !BackgroundSyncScheduler.isEnabled(app)) {
            return@withContext Result.success()
        }
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) {
            return@withContext Result.success()
        }
        val net = app.getSystemService(ConnectivityManager::class.java)?.activeNetwork
        if (net == null) return@withContext Result.retry()

        val powerDecision = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            env = SyncPowerAndNetworkPolicy.inspect(app),
            isUrgentFlush = isOneTimePendingSync,
        )
        if (!powerDecision.shouldRunAutoSync) {
            powerDecision.calmNotice?.let { BackgroundSyncScheduler.recordRun(app, it) }
            return@withContext if (isOneTimePendingSync) Result.retry() else Result.success()
        }

        val outcome: Result = try {
            val report = SyncCoordinator.runUnifiedSyncBlocking(
                context = app,
                day = SyncCoordinator.todayDay(),
                silent = true,
                scheduleFollowUp = true,
            ) ?: return@withContext Result.retry()
            val pendingMutations = MobileKbRepository.get(app).state.value.pendingMutations.isNotEmpty()
            val pending = report.receiptsPending || pendingMutations
            BackgroundSyncScheduler.recordRun(
                app,
                when {
                    report.hostUnreachable -> "暂未连通电脑，等待下次自动重试"
                    pending -> "已上传待桌面整理"
                    else -> "后台静默同步完成"
                },
            )
            if (report.hostUnreachable || pending) Result.retry() else Result.success()
        } catch (_: SocketException) {
            Result.retry()
        } catch (_: SocketTimeoutException) {
            Result.retry()
        } catch (_: IOException) {
            Result.retry()
        } catch (_: Exception) {
            BackgroundSyncScheduler.recordRun(app, "等待下次局域网自动重试")
            Result.success()
        }
        outcome
    }

    companion object {
        const val UNIQUE_WORK_NAME = "memoweave-lan-autosync"
        const val REPEAT_INTERVAL_MINUTES = 15L
    }
}
