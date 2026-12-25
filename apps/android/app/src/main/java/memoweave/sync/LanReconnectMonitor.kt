package memoweave.sync

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import java.net.Inet4Address
import java.net.InetAddress
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

internal interface CancellableHandle {
    fun cancel()
}

/**
 * Returns true strictly for a usable non-loopback site-local / private IPv4 address
 * (RFC 1918: 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16), rejecting 127.x loopback,
 * 169.254.x link-local APIPA, 0.0.0.0, multicast, and non-IPv4 addresses.
 */
internal fun isUsableLanIpv4Address(address: InetAddress): Boolean {
    if (address !is Inet4Address) return false
    if (address.isLoopbackAddress || address.isAnyLocalAddress || address.isLinkLocalAddress || address.isMulticastAddress) {
        return false
    }
    return address.isSiteLocalAddress
}

/**
 * Pure, deterministic state machine for Wi-Fi / LAN reconnect detection & DHCP-settle debouncing.
 * Separated from Android ConnectivityManager so unit tests verify every transition directly.
 */
internal class LanReconnectController(
    private val debounceMs: Long = DEFAULT_DEBOUNCE_MS,
    private val minTriggerIntervalMs: Long = DEFAULT_MIN_TRIGGER_INTERVAL_MS,
    private val nowMs: () -> Long = { System.currentTimeMillis() },
    private val scheduleTask: (delayMs: Long, action: () -> Unit) -> CancellableHandle,
    private val onReconnectReady: () -> Unit,
    private val retryBackoffDelaysMs: LongArray = DEFAULT_RETRY_BACKOFF_MS,
) {
    private val lock = Any()
    private var currentWifiNetworkKey: String? = null
    private var activeWifiNetworkKey: String? = null
    private var ipv4ReadyNetworkKey: String? = null
    private var pendingHandle: CancellableHandle? = null
    private var retryHandle: CancellableHandle? = null
    private var pendingSeq: Long = 0L
    private var retrySeq: Long = 0L
    private var retryAttemptsForActiveWifi: Int = 0
    private var lastTriggerAtMs: Long = Long.MIN_VALUE

    internal fun activeNetworkKeyForTest(): String? = synchronized(lock) { activeWifiNetworkKey }

    internal fun scheduledRetryAttemptCount(): Int = synchronized(lock) { retryAttemptsForActiveWifi }

    private fun cancelRetryLocked() {
        retrySeq++
        retryHandle?.cancel()
        retryHandle = null
        retryAttemptsForActiveWifi = 0
    }

    /**
     * Records the current default network state without triggering an immediate sync
     * (prevents spurious reconnect triggers on initial callback registration when already on Wi-Fi
     * with a valid private IPv4 lease). If Wi-Fi is still awaiting DHCP IPv4 (`hasPrivateIpv4 = false`),
     * `activeWifiNetworkKey` is NOT latched so arrival of IPv4 triggers reconnect cleanly.
     */
    fun seedInitialState(networkKey: String?, hasWifi: Boolean, hasPrivateIpv4: Boolean = true) {
        synchronized(lock) {
            if (hasWifi && networkKey != null) {
                currentWifiNetworkKey = networkKey
                ipv4ReadyNetworkKey = if (hasPrivateIpv4) networkKey else null
                activeWifiNetworkKey = if (hasPrivateIpv4) networkKey else null
            } else {
                currentWifiNetworkKey = null
                ipv4ReadyNetworkKey = null
                activeWifiNetworkKey = null
            }
        }
    }

    fun onNetworkCapabilitiesObserved(
        networkKey: String,
        hasWifi: Boolean,
        hasPrivateIpv4: Boolean? = null,
    ) {
        synchronized(lock) {
            if (!hasWifi) {
                currentWifiNetworkKey = null
                ipv4ReadyNetworkKey = null
                activeWifiNetworkKey = null
                pendingSeq++
                pendingHandle?.cancel()
                pendingHandle = null
                cancelRetryLocked()
                return
            }
            currentWifiNetworkKey = networkKey
            if (hasPrivateIpv4 == true) {
                ipv4ReadyNetworkKey = networkKey
            }
            val ipv4Ready = when (hasPrivateIpv4) {
                null -> true
                true -> true
                false -> ipv4ReadyNetworkKey == networkKey
            }
            if (!ipv4Ready) {
                // Slow DHCP: TRANSPORT_WIFI arrived before a usable private IPv4 lease.
                // Do not latch activeWifiNetworkKey yet so onLinkPropertiesObserved triggers cleanly once IPv4 arrives!
                if (activeWifiNetworkKey != null) {
                    activeWifiNetworkKey = null
                    pendingSeq++
                    pendingHandle?.cancel()
                    pendingHandle = null
                    cancelRetryLocked()
                }
                return
            }
            latchAndScheduleLocked(networkKey)
        }
    }

    fun onLinkPropertiesObserved(networkKey: String, hasPrivateIpv4: Boolean) {
        synchronized(lock) {
            if (!hasPrivateIpv4) {
                if (ipv4ReadyNetworkKey == networkKey) ipv4ReadyNetworkKey = null
                if (activeWifiNetworkKey == networkKey) {
                    activeWifiNetworkKey = null
                    pendingSeq++
                    pendingHandle?.cancel()
                    pendingHandle = null
                    cancelRetryLocked()
                }
                return
            }
            ipv4ReadyNetworkKey = networkKey
            if (currentWifiNetworkKey == networkKey) {
                latchAndScheduleLocked(networkKey)
            }
        }
    }

    private fun latchAndScheduleLocked(networkKey: String) {
        val previousKey = activeWifiNetworkKey
        activeWifiNetworkKey = networkKey
        // Trigger on offline/cellular -> Wi-Fi, IPv4 arrival after slow DHCP, OR Wi-Fi SSID/network handoff.
        val shouldSchedule = previousKey == null || previousKey != networkKey
        if (!shouldSchedule) return
        pendingHandle?.cancel()
        cancelRetryLocked()
        val scheduledSeq = ++pendingSeq
        pendingHandle = scheduleTask(debounceMs) {
            fireIfStillPending(scheduledSeq)
        }
    }

    /**
     * Records the result of a reconnect sync attempt. If Desktop was temporarily unreachable
     * (e.g., laptop still waking from sleep when the phone entered Wi-Fi), schedules bounded
     * exponential wake-up retries while remaining on the same Wi-Fi network with valid IPv4.
     * Immediately resets retries upon success or network loss.
     */
    fun onReconnectAttemptOutcome(
        networkKey: String?,
        succeeded: Boolean,
        hostUnreachable: Boolean,
    ) {
        synchronized(lock) {
            val active = activeWifiNetworkKey
            if (active == null || (networkKey != null && active != networkKey)) {
                cancelRetryLocked()
                return
            }
            if (succeeded || !hostUnreachable) {
                cancelRetryLocked()
                return
            }
            if (retryAttemptsForActiveWifi >= retryBackoffDelaysMs.size) {
                retryHandle?.cancel()
                retryHandle = null
                return
            }
            val delayMs = retryBackoffDelaysMs[retryAttemptsForActiveWifi]
            retryAttemptsForActiveWifi++
            retryHandle?.cancel()
            val seq = ++retrySeq
            retryHandle = scheduleTask(delayMs) {
                fireRetryIfStillCurrent(seq, active)
            }
        }
    }

    private fun fireRetryIfStillCurrent(seq: Long, expectedNetworkKey: String) {
        val shouldFire = synchronized(lock) {
            if (seq != retrySeq || activeWifiNetworkKey != expectedNetworkKey) {
                false
            } else {
                retryHandle = null
                lastTriggerAtMs = nowMs()
                true
            }
        }
        if (shouldFire) {
            onReconnectReady()
        }
    }

    fun onNetworkLost(networkKey: String?) {
        synchronized(lock) {
            if (networkKey == null || currentWifiNetworkKey == networkKey) {
                currentWifiNetworkKey = null
            }
            if (networkKey == null || ipv4ReadyNetworkKey == networkKey) {
                ipv4ReadyNetworkKey = null
            }
            if (networkKey == null || activeWifiNetworkKey == networkKey) {
                activeWifiNetworkKey = null
                pendingSeq++
                pendingHandle?.cancel()
                pendingHandle = null
                cancelRetryLocked()
            }
        }
    }

    fun reset() {
        synchronized(lock) {
            currentWifiNetworkKey = null
            ipv4ReadyNetworkKey = null
            activeWifiNetworkKey = null
            pendingSeq++
            pendingHandle?.cancel()
            pendingHandle = null
            cancelRetryLocked()
        }
    }

    private fun fireIfStillPending(seq: Long) {
        val shouldFire = synchronized(lock) {
            if (seq != pendingSeq || activeWifiNetworkKey == null) {
                false
            } else {
                pendingHandle = null
                val now = nowMs()
                if (lastTriggerAtMs != Long.MIN_VALUE && now - lastTriggerAtMs < minTriggerIntervalMs) {
                    false
                } else {
                    lastTriggerAtMs = now
                    true
                }
            }
        }
        if (shouldFire) {
            onReconnectReady()
        }
    }

    companion object {
        const val DEFAULT_DEBOUNCE_MS = 1_800L
        const val DEFAULT_MIN_TRIGGER_INTERVAL_MS = 5_000L
        val DEFAULT_RETRY_BACKOFF_MS = longArrayOf(2_500L, 6_000L, 14_000L, 28_000L)
    }
}

/**
 * Monitors Android default-network transitions back onto Wi-Fi / LAN and automatically
 * discovers the paired Desktop (handling DHCP IP relocation) + triggers `SyncCoordinator.syncNow()`
 * so all offline recordings, timeline notes, and hotwords sync with zero user taps.
 *
 * Reference-counted (`acquire`/`release`) so `MainActivity` and `CaptureService` can share one
 * callback cleanly with zero leaks and zero crashes even if `SecurityException` is thrown by OEM ROMs.
 */
object LanReconnectMonitor {
    private val lock = Any()
    private val scheduler: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { r ->
        Thread(r, "memoweave-lan-reconnect").apply { isDaemon = true }
    }
    private val discoveryExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "memoweave-lan-reconnect-sync").apply { isDaemon = true }
    }

    private var refCount = 0
    private var appContext: Context? = null
    private var connectivityManager: ConnectivityManager? = null
    private var activeCallback: ConnectivityManager.NetworkCallback? = null
    private var controller: LanReconnectController? = null

    fun acquire(context: Context) {
        val app = context.applicationContext
        synchronized(lock) {
            refCount++
            appContext = app
            if (activeCallback != null) return
            registerLocked(app)
        }
    }

    fun release() {
        synchronized(lock) {
            if (refCount <= 0) return
            refCount--
            if (refCount > 0) return
            unregisterLocked()
        }
    }

    fun register(context: Context) = acquire(context)

    fun unregister() = release()

    private fun hasUsableLanIpv4(linkProperties: LinkProperties?): Boolean {
        val addresses = linkProperties?.linkAddresses ?: return false
        return addresses.any { linkAddress -> isUsableLanIpv4Address(linkAddress.address) }
    }

    private fun registerLocked(app: Context) {
        val cm = runCatching { app.getSystemService(ConnectivityManager::class.java) }.getOrNull() ?: return
        val ctrl = LanReconnectController(
            debounceMs = LanReconnectController.DEFAULT_DEBOUNCE_MS,
            minTriggerIntervalMs = LanReconnectController.DEFAULT_MIN_TRIGGER_INTERVAL_MS,
            scheduleTask = { delayMs, action ->
                val future: ScheduledFuture<*> = scheduler.schedule(action, delayMs, TimeUnit.MILLISECONDS)
                object : CancellableHandle {
                    override fun cancel() {
                        future.cancel(false)
                    }
                }
            },
            onReconnectReady = {
                triggerReconnectSync(app)
            },
        )
        runCatching {
            val currentNet = cm.activeNetwork
            val caps = currentNet?.let { cm.getNetworkCapabilities(it) }
            val hasWifi = caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
            val hasIpv4 = hasWifi && hasUsableLanIpv4(currentNet?.let { cm.getLinkProperties(it) })
            ctrl.seedInitialState(currentNet?.toString(), hasWifi = hasWifi, hasPrivateIpv4 = hasIpv4)
        }
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                val hasWifi = runCatching {
                    cm.getNetworkCapabilities(network)?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
                }.getOrDefault(false)
                if (hasWifi) {
                    val hasIpv4 = runCatching { hasUsableLanIpv4(cm.getLinkProperties(network)) }.getOrDefault(false)
                    ctrl.onNetworkCapabilitiesObserved(network.toString(), hasWifi = true, hasPrivateIpv4 = hasIpv4)
                }
            }

            override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
                val hasWifi = networkCapabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                val hasIpv4 = if (hasWifi) {
                    runCatching { hasUsableLanIpv4(cm.getLinkProperties(network)) }.getOrDefault(false)
                } else {
                    false
                }
                ctrl.onNetworkCapabilitiesObserved(network.toString(), hasWifi = hasWifi, hasPrivateIpv4 = hasIpv4)
            }

            override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
                val hasIpv4 = hasUsableLanIpv4(linkProperties)
                val hasWifi = runCatching {
                    cm.getNetworkCapabilities(network)?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
                }.getOrDefault(false)
                if (hasWifi && hasIpv4) {
                    ctrl.onNetworkCapabilitiesObserved(network.toString(), hasWifi = true, hasPrivateIpv4 = true)
                } else {
                    ctrl.onLinkPropertiesObserved(network.toString(), hasPrivateIpv4 = hasIpv4)
                }
            }

            override fun onLost(network: Network) {
                ctrl.onNetworkLost(network.toString())
            }

            override fun onUnavailable() {
                ctrl.onNetworkLost(null)
            }
        }
        val registered = runCatching {
            cm.registerDefaultNetworkCallback(callback)
            true
        }.getOrDefault(false)
        if (registered) {
            connectivityManager = cm
            activeCallback = callback
            controller = ctrl
        } else {
            ctrl.reset()
        }
    }

    private fun unregisterLocked() {
        val cm = connectivityManager
        val cb = activeCallback
        val ctrl = controller
        connectivityManager = null
        activeCallback = null
        controller = null
        ctrl?.reset()
        if (cm != null && cb != null) {
            runCatching { cm.unregisterNetworkCallback(cb) }
        }
    }

    private fun triggerReconnectSync(app: Context) {
        if (!app.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host")) return
        val decision = SyncPowerAndNetworkPolicy.evaluateAutoSync(
            env = SyncPowerAndNetworkPolicy.inspect(app),
            isUrgentFlush = true,
        )
        if (!decision.shouldRunAutoSync) return
        val activeKey = synchronized(lock) { controller?.activeNetworkKeyForTest() }
        discoveryExecutor.execute {
            runCatching {
                val client = NativeSyncClient(app)
                if (client.paired() == null) return@execute
                // Proactively discover Desktop on LAN (unicast last-known IP + broadcast) in case DHCP changed.
                runCatching { client.tryRelocatePairedHostOnLan(timeoutMs = 1_800L, force = true) }
                // Unified bidirectional sync: flush offline notes & bookmarks, upload audio, pull delta KB & Timeline.
                val report = SyncCoordinator.runUnifiedSyncBlocking(
                    context = app,
                    day = SyncCoordinator.todayDay(),
                    silent = true,
                    scheduleFollowUp = true,
                )
                if (report != null) {
                    synchronized(lock) {
                        controller?.onReconnectAttemptOutcome(
                            networkKey = activeKey,
                            succeeded = report.anyOk && !report.hostUnreachable,
                            hostUnreachable = report.hostUnreachable,
                        )
                    }
                }
            }
        }
    }
}
