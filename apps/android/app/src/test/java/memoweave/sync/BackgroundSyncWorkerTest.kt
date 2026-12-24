package memoweave.sync

import androidx.work.BackoffPolicy
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BackgroundSyncWorkerTest {
    @Test
    fun periodicAutoSyncConfigMatchesSpec() {
        val cfg = BackgroundSyncScheduler.defaultConfig
        assertEquals("memoweave-lan-autosync", BackgroundSyncWorker.UNIQUE_WORK_NAME)
        assertEquals("memoweave-lan-autosync", cfg.uniqueWorkName)
        assertEquals(15L, BackgroundSyncWorker.REPEAT_INTERVAL_MINUTES)
        assertEquals(15L, cfg.repeatIntervalMinutes)
        assertEquals(ExistingPeriodicWorkPolicy.KEEP, cfg.existingWorkPolicy)
        assertEquals(NetworkType.CONNECTED, cfg.requiredNetworkType)
        assertEquals(BackoffPolicy.EXPONENTIAL, cfg.backoffPolicy)
        assertEquals(30L, cfg.backoffDelaySeconds)

        val request = BackgroundSyncScheduler.buildPeriodicWorkRequest(cfg)
        assertEquals(BackgroundSyncWorker::class.java.name, request.workSpec.workerClassName)
        assertEquals(NetworkType.CONNECTED, request.workSpec.constraints.requiredNetworkType)
        assertEquals(15L * 60L * 1000L, request.workSpec.intervalDuration)
        assertTrue(request.tags.contains("memoweave-lan-autosync"))
    }
}
