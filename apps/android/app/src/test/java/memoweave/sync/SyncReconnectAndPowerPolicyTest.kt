package memoweave.sync

import androidx.work.NetworkType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SyncReconnectAndPowerPolicyTest {

    private class FakeScheduler {
        var nowMs: Long = 10_000L

        private data class Entry(val runAtMs: Long, val action: () -> Unit, var cancelled: Boolean = false)

        private val entries = mutableListOf<Entry>()

        fun schedule(delayMs: Long, action: () -> Unit): CancellableHandle {
            val entry = Entry(nowMs + delayMs, action)
            entries.add(entry)
            return object : CancellableHandle {
                override fun cancel() {
                    entry.cancelled = true
                }
            }
        }

        fun advanceBy(deltaMs: Long) {
            nowMs += deltaMs
            while (true) {
                val ready = entries.filter { !it.cancelled && it.runAtMs <= nowMs }.minByOrNull { it.runAtMs } ?: break
                entries.remove(ready)
                ready.action()
            }
        }
    }

    @Test
    fun reconnectControllerPerformsBoundedExponentialWakeupRetriesAndStopsOnSuccessOrDrop() {
        val scheduler = FakeScheduler()
        var triggers = 0
        val controller = LanReconnectController(
            debounceMs = 1_800L,
            minTriggerIntervalMs = 5_000L,
            nowMs = { scheduler.nowMs },
            scheduleTask = scheduler::schedule,
            onReconnectReady = { triggers++ },
            retryBackoffDelaysMs = longArrayOf(2_000L, 5_000L, 12_000L),
        )

        // Initial Wi-Fi reconnect triggers attempt #1 after 1.8s debounce
        controller.onNetworkCapabilitiesObserved("net-wifi-1", hasWifi = true, hasPrivateIpv4 = true)
        scheduler.advanceBy(1_800L)
        assertEquals(1, triggers)

        // Desktop still waking from sleep -> hostUnreachable schedules retry #1 at +2.0s
        controller.onReconnectAttemptOutcome("net-wifi-1", succeeded = false, hostUnreachable = true)
        assertEquals(1, controller.scheduledRetryAttemptCount())
        scheduler.advanceBy(1_999L)
        assertEquals(1, triggers)
        scheduler.advanceBy(1L)
        assertEquals(2, triggers)

        // Still unreachable -> retry #2 at +5.0s
        controller.onReconnectAttemptOutcome("net-wifi-1", succeeded = false, hostUnreachable = true)
        assertEquals(2, controller.scheduledRetryAttemptCount())
        scheduler.advanceBy(5_000L)
        assertEquals(3, triggers)

        // Desktop woke up and synced! Counter resets and no further retries fire.
        controller.onReconnectAttemptOutcome("net-wifi-1", succeeded = true, hostUnreachable = false)
        assertEquals(0, controller.scheduledRetryAttemptCount())
        scheduler.advanceBy(60_000L)
        assertEquals(3, triggers)

        // New network drop cancels any pending retry cleanly
        controller.onReconnectAttemptOutcome("net-wifi-1", succeeded = false, hostUnreachable = true)
        assertEquals(1, controller.scheduledRetryAttemptCount())
        controller.onNetworkLost("net-wifi-1")
        assertEquals(0, controller.scheduledRetryAttemptCount())
        scheduler.advanceBy(60_000L)
        assertEquals(3, triggers)
    }

    @Test
    fun reconnectControllerCapsWakeupRetriesAtBackoffScheduleLength() {
        val scheduler = FakeScheduler()
        var triggers = 0
        val controller = LanReconnectController(
            debounceMs = 1_000L,
            minTriggerIntervalMs = 1_000L,
            nowMs = { scheduler.nowMs },
            scheduleTask = scheduler::schedule,
            onReconnectReady = { triggers++ },
            retryBackoffDelaysMs = longArrayOf(2_000L, 4_000L),
        )

        controller.onNetworkCapabilitiesObserved("net-wifi-cap", hasWifi = true, hasPrivateIpv4 = true)
        scheduler.advanceBy(1_000L)
        assertEquals(1, triggers)

        // 2 retries scheduled & executed
        controller.onReconnectAttemptOutcome("net-wifi-cap", succeeded = false, hostUnreachable = true)
        scheduler.advanceBy(2_000L)
        assertEquals(2, triggers)

        controller.onReconnectAttemptOutcome("net-wifi-cap", succeeded = false, hostUnreachable = true)
        scheduler.advanceBy(4_000L)
        assertEquals(3, triggers)

        // 3rd failure hits cap -> no more wake-up retries (defers to WorkManager)
        controller.onReconnectAttemptOutcome("net-wifi-cap", succeeded = false, hostUnreachable = true)
        scheduler.advanceBy(120_000L)
        assertEquals(3, triggers)
    }

    @Test
    fun broadcastTargetsPrioritizePrivateLastKnownUnicastAndRejectPublicIps() {
        val withPrivate = LanDesktopDiscovery.collectBroadcastTargets("192.168.10.25:37277")
        assertTrue(withPrivate.isNotEmpty())
        assertEquals("192.168.10.25", withPrivate.first().hostAddress)

        val withPublic = LanDesktopDiscovery.collectBroadcastTargets("203.0.113.99:37277")
        assertFalse("Public IP must never be probed via LAN UDP discovery", withPublic.any { it.hostAddress == "203.0.113.99" })

        // Strict zero-DNS numeric IPv4 validation: hostnames, IPv6, bad octets, bad ports must return null immediately.
        assertEquals("192.168.10.25", LanDesktopDiscovery.parseNumericLanIpv4Endpoint("192.168.10.25:37277")?.hostAddress)
        assertEquals("127.0.0.1", LanDesktopDiscovery.parseNumericLanIpv4Endpoint("127.0.0.1:37277")?.hostAddress)
        assertNull(LanDesktopDiscovery.parseNumericLanIpv4Endpoint("desktop.nonexistent.invalid:37277"))
        assertNull(LanDesktopDiscovery.parseNumericLanIpv4Endpoint("fe80::1"))
        assertNull(LanDesktopDiscovery.parseNumericLanIpv4Endpoint("[fe80::1]:37277"))
        assertNull(LanDesktopDiscovery.parseNumericLanIpv4Endpoint("192.168.10.999:37277"))
        assertNull(LanDesktopDiscovery.parseNumericLanIpv4Endpoint("192.168.10.25:99999"))
        assertNull(LanDesktopDiscovery.parseNumericLanIpv4Endpoint("203.0.113.99:37277"))
    }

    @Test
    fun powerAndNetworkPolicyHandlesMeteredCellularLowBatteryChargingAndPowerSaveGracefully() {
        // 1. Healthy Wi-Fi -> full cadence
        val wifiOk = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = true,
                isMetered = false,
                batteryPercent = 65,
                isCharging = false,
                isPowerSaveMode = false,
            ),
        )
        assertEquals(AutoSyncDisposition.ALLOW_FULL, wifiOk.disposition)
        assertTrue(wifiOk.shouldRunAutoSync)
        assertEquals(SyncPowerAndNetworkPolicy.NORMAL_HEARTBEAT_MS, wifiOk.heartbeatIntervalMs)
        assertNull(wifiOk.calmNotice)

        // 2. Metered 5G cellular -> defer auto-sync cleanly without LAN socket spam
        val cellular = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = false,
                isMetered = true,
                batteryPercent = 80,
                isCharging = false,
                isPowerSaveMode = false,
            ),
            isUrgentFlush = true,
        )
        assertEquals(AutoSyncDisposition.DEFER_METERED_CELLULAR, cellular.disposition)
        assertFalse(cellular.shouldRunAutoSync)
        assertNotNull(cellular.calmNotice)
        assertTrue(cellular.calmNotice!!.contains("移动网络"))

        // 3. Critical low battery (6% unplugged) -> defer silent auto-sync
        val criticalBattery = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = true,
                isMetered = false,
                batteryPercent = 6,
                isCharging = false,
                isPowerSaveMode = false,
            ),
            isUrgentFlush = true,
        )
        assertEquals(AutoSyncDisposition.DEFER_LOW_BATTERY, criticalBattery.disposition)
        assertFalse(criticalBattery.shouldRunAutoSync)
        assertNotNull(criticalBattery.calmNotice)

        // 4. Low battery WHILE CHARGING -> full cadence allowed!
        val chargingLow = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = true,
                isMetered = false,
                batteryPercent = 5,
                isCharging = true,
                isPowerSaveMode = false,
            ),
        )
        assertEquals(AutoSyncDisposition.ALLOW_FULL, chargingLow.disposition)
        assertTrue(chargingLow.shouldRunAutoSync)

        // 5. Moderate low battery (12% unplugged): periodic deferred, urgent flush allowed at conservative cadence
        val lowPeriodic = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = true,
                isMetered = false,
                batteryPercent = 12,
                isCharging = false,
                isPowerSaveMode = false,
            ),
            isUrgentFlush = false,
        )
        assertEquals(AutoSyncDisposition.DEFER_LOW_BATTERY, lowPeriodic.disposition)

        val lowUrgent = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = true,
                isMetered = false,
                batteryPercent = 12,
                isCharging = false,
                isPowerSaveMode = false,
            ),
            isUrgentFlush = true,
        )
        assertEquals(AutoSyncDisposition.ALLOW_CONSERVATIVE, lowUrgent.disposition)
        assertEquals(SyncPowerAndNetworkPolicy.CONSERVATIVE_HEARTBEAT_MS, lowUrgent.heartbeatIntervalMs)
        assertTrue(
            "Conservative heartbeat must stay below Desktop ACTIVE_RECEIPT_TTL_MS (40s)",
            lowUrgent.heartbeatIntervalMs < 40_000L,
        )

        // 6. Exponential foreground poll backoff stays bounded
        assertEquals(6_000L, SyncPowerAndNetworkPolicy.nextForegroundPollDelayMs(0))
        assertEquals(12_000L, SyncPowerAndNetworkPolicy.nextForegroundPollDelayMs(1))
        assertEquals(24_000L, SyncPowerAndNetworkPolicy.nextForegroundPollDelayMs(2))
        assertEquals(45_000L, SyncPowerAndNetworkPolicy.nextForegroundPollDelayMs(3))
        assertEquals(45_000L, SyncPowerAndNetworkPolicy.nextForegroundPollDelayMs(10))

        // 7. Emergency Stop Iron Rule: active recording control heartbeat ALWAYS runs on LAN Wi-Fi
        // even at critical low battery (<= 8%), at conservative 28s cadence (< Desktop 40s TTL),
        // while metered cellular skips unreachable LAN sockets.
        val criticalWifiHb = SyncPowerAndNetworkPolicy.evaluateCaptureControlHeartbeat(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = true,
                isMetered = false,
                batteryPercent = 5,
                isCharging = false,
                isPowerSaveMode = true,
            ),
        )
        assertTrue(criticalWifiHb.shouldPollControl)
        assertEquals(SyncPowerAndNetworkPolicy.CONSERVATIVE_HEARTBEAT_MS, criticalWifiHb.intervalMs)
        assertTrue(criticalWifiHb.intervalMs < 40_000L)

        val cellularHb = SyncPowerAndNetworkPolicy.evaluateCaptureControlHeartbeat(
            SyncEnvironmentSnapshot(
                hasActiveNetwork = true,
                isWifiOrEthernet = false,
                isMetered = true,
                batteryPercent = 90,
                isCharging = false,
                isPowerSaveMode = false,
            ),
        )
        assertFalse(cellularHb.shouldPollControl)

        // 8. Periodic BackgroundSyncWorkRequest enforces UNMETERED + batteryNotLow
        val periodic = BackgroundSyncScheduler.buildPeriodicWorkRequest()
        assertEquals(NetworkType.UNMETERED, periodic.workSpec.constraints.requiredNetworkType)
        assertTrue(periodic.workSpec.constraints.requiresBatteryNotLow())
    }
}
