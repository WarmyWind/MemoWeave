package memoweave.sync

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetAddress

class LanReconnectMonitorTest {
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
    fun triggersOnceAfterDebounceOnOfflineOrCellularToWifiTransition() {
        val scheduler = FakeScheduler()
        var triggers = 0
        val controller = LanReconnectController(
            debounceMs = 1_800L,
            minTriggerIntervalMs = 5_000L,
            nowMs = { scheduler.nowMs },
            scheduleTask = scheduler::schedule,
            onReconnectReady = { triggers++ },
        )

        // Start on cellular (not Wi-Fi)
        controller.onNetworkCapabilitiesObserved("net-cell-1", hasWifi = false)
        scheduler.advanceBy(3_000L)
        assertEquals(0, triggers)

        // Transition onto Wi-Fi -> waits for DHCP settle debounce (1800ms)
        controller.onNetworkCapabilitiesObserved("net-wifi-1", hasWifi = true)
        scheduler.advanceBy(1_799L)
        assertEquals(0, triggers)
        scheduler.advanceBy(1L)
        assertEquals(1, triggers)

        // Repeated capability updates on the SAME Wi-Fi network must not spam sync
        controller.onNetworkCapabilitiesObserved("net-wifi-1", hasWifi = true)
        controller.onNetworkCapabilitiesObserved("net-wifi-1", hasWifi = true)
        scheduler.advanceBy(10_000L)
        assertEquals(1, triggers)
    }

    @Test
    fun cancelsPendingTriggerIfWifiDropsBeforeDebounceAndCoalescesRapidFlaps() {
        val scheduler = FakeScheduler()
        var triggers = 0
        val controller = LanReconnectController(
            debounceMs = 1_800L,
            minTriggerIntervalMs = 5_000L,
            nowMs = { scheduler.nowMs },
            scheduleTask = scheduler::schedule,
            onReconnectReady = { triggers++ },
        )

        // Wi-Fi briefly connects then drops before 1800ms -> 0 triggers
        controller.onNetworkCapabilitiesObserved("net-wifi-a", hasWifi = true)
        scheduler.advanceBy(900L)
        controller.onNetworkLost("net-wifi-a")
        scheduler.advanceBy(5_000L)
        assertEquals(0, triggers)

        // Rapid handoff between two Wi-Fi networks coalesces into 1 clean trigger
        controller.onNetworkCapabilitiesObserved("net-wifi-b", hasWifi = true)
        scheduler.advanceBy(600L)
        controller.onNetworkCapabilitiesObserved("net-wifi-c", hasWifi = true)
        scheduler.advanceBy(1_200L)
        assertEquals(0, triggers)
        scheduler.advanceBy(600L)
        assertEquals(1, triggers)
    }

    @Test
    fun respectsInitialWifiSeedNetworkSwitchAndCooldown() {
        val scheduler = FakeScheduler()
        var triggers = 0
        val controller = LanReconnectController(
            debounceMs = 1_800L,
            minTriggerIntervalMs = 5_000L,
            nowMs = { scheduler.nowMs },
            scheduleTask = scheduler::schedule,
            onReconnectReady = { triggers++ },
        )

        // Already on Wi-Fi at startup -> seeded without spurious trigger
        controller.seedInitialState("net-wifi-home", hasWifi = true)
        controller.onNetworkCapabilitiesObserved("net-wifi-home", hasWifi = true)
        scheduler.advanceBy(5_000L)
        assertEquals(0, triggers)

        // Move to a different Wi-Fi network (e.g., office LAN) -> triggers sync!
        controller.onNetworkCapabilitiesObserved("net-wifi-office", hasWifi = true)
        scheduler.advanceBy(1_800L)
        assertEquals(1, triggers)

        // Immediate flap inside 5s cooldown is throttled
        controller.onNetworkLost("net-wifi-office")
        controller.onNetworkCapabilitiesObserved("net-wifi-office-2", hasWifi = true)
        scheduler.advanceBy(1_800L)
        assertEquals(1, triggers)

        // After cooldown elapses, next reconnect triggers cleanly
        scheduler.advanceBy(4_000L)
        controller.onNetworkLost("net-wifi-office-2")
        controller.onNetworkCapabilitiesObserved("net-wifi-home-2", hasWifi = true)
        scheduler.advanceBy(1_800L)
        assertEquals(2, triggers)
        assertTrue(LanReconnectController.DEFAULT_DEBOUNCE_MS in 1_500L..2_000L)
    }

    @Test
    fun waitsForSlowWifiDhcpIpv4AndTriggersCleanlyWhenIpv4ArrivesAfterInitialTransportWifi() {
        val scheduler = FakeScheduler()
        var triggers = 0
        val controller = LanReconnectController(
            debounceMs = 1_800L,
            minTriggerIntervalMs = 5_000L,
            nowMs = { scheduler.nowMs },
            scheduleTask = scheduler::schedule,
            onReconnectReady = { triggers++ },
        )

        // 1. TRANSPORT_WIFI arrives at t=0 BEFORE DHCP assigns an IPv4 lease (slow DHCP > 1.8s)
        controller.onNetworkCapabilitiesObserved("net-wifi-slow", hasWifi = true, hasPrivateIpv4 = false)
        scheduler.advanceBy(3_500L)
        assertEquals("Must NOT trigger or latch before private IPv4 arrives", 0, triggers)

        // 2. DHCP completes at t=3.5s -> onLinkPropertiesChanged delivers private IPv4
        controller.onLinkPropertiesObserved("net-wifi-slow", hasPrivateIpv4 = true)
        scheduler.advanceBy(1_799L)
        assertEquals(0, triggers)
        scheduler.advanceBy(1L)
        assertEquals("Must trigger cleanly once private IPv4 arrives after slow DHCP", 1, triggers)

        // 3. Subsequent link-property updates (e.g. DNS/IPv6) on the same latched Wi-Fi must not spam
        controller.onLinkPropertiesObserved("net-wifi-slow", hasPrivateIpv4 = true)
        controller.onNetworkCapabilitiesObserved("net-wifi-slow", hasWifi = true, hasPrivateIpv4 = true)
        scheduler.advanceBy(10_000L)
        assertEquals(1, triggers)

        // 4. If DHCP temporarily drops IPv4 and re-acquires it on the SAME network handle, re-triggers cleanly
        controller.onLinkPropertiesObserved("net-wifi-slow", hasPrivateIpv4 = false)
        scheduler.advanceBy(1_000L)
        controller.onLinkPropertiesObserved("net-wifi-slow", hasPrivateIpv4 = true)
        scheduler.advanceBy(1_800L)
        assertEquals(2, triggers)
    }

    @Test
    fun handlesLinkPropertiesArrivingBeforeCapabilitiesAndValidatesSiteLocalIpv4() {
        val scheduler = FakeScheduler()
        var triggers = 0
        val controller = LanReconnectController(
            debounceMs = 1_800L,
            minTriggerIntervalMs = 5_000L,
            nowMs = { scheduler.nowMs },
            scheduleTask = scheduler::schedule,
            onReconnectReady = { triggers++ },
        )

        // Startup seed on Wi-Fi that has NOT finished DHCP yet -> must trigger when IPv4 arrives!
        controller.seedInitialState("net-wifi-boot", hasWifi = true, hasPrivateIpv4 = false)
        controller.onLinkPropertiesObserved("net-wifi-boot", hasPrivateIpv4 = true)
        scheduler.advanceBy(1_800L)
        assertEquals(1, triggers)

        // Advance past cooldown; link properties arrive slightly before capabilities on next network
        scheduler.advanceBy(6_000L)
        controller.onNetworkLost("net-wifi-boot")
        controller.onLinkPropertiesObserved("net-wifi-early-lp", hasPrivateIpv4 = true)
        scheduler.advanceBy(2_000L)
        assertEquals(1, triggers)
        controller.onNetworkCapabilitiesObserved("net-wifi-early-lp", hasWifi = true, hasPrivateIpv4 = false)
        scheduler.advanceBy(1_800L)
        assertEquals(2, triggers)

        // Strict site-local/private IPv4 classification
        assertTrue(isUsableLanIpv4Address(InetAddress.getByName("192.168.1.42")))
        assertTrue(isUsableLanIpv4Address(InetAddress.getByName("10.0.0.15")))
        assertTrue(isUsableLanIpv4Address(InetAddress.getByName("172.16.8.9")))
        assertFalse(isUsableLanIpv4Address(InetAddress.getByName("127.0.0.1")))
        assertFalse(isUsableLanIpv4Address(InetAddress.getByName("169.254.10.20")))
        assertFalse(isUsableLanIpv4Address(InetAddress.getByName("0.0.0.0")))
        assertFalse(isUsableLanIpv4Address(InetAddress.getByName("8.8.8.8")))
        assertFalse(isUsableLanIpv4Address(InetAddress.getByName("fe80::1")))
        assertFalse(isUsableLanIpv4Address(InetAddress.getByName("fd00::1")))
    }
}
