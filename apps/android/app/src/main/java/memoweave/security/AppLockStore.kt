package memoweave.security

import android.content.Context
import android.os.SystemClock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class AppLockState(
    val enabled: Boolean = false,
    val lockTimeoutMs: Long = 0L,
    val locked: Boolean = false,
    val lastBackgroundElapsedMs: Long? = null,
    val authInFlight: Boolean = false,
)

sealed class AppLockToggleResult {
    data class Updated(val enabled: Boolean) : AppLockToggleResult()
    data class DeviceNotSecure(val message: String) : AppLockToggleResult()
}

interface AppLockBackingStore {
    fun isEnabled(): Boolean
    fun setEnabled(enabled: Boolean)
    fun lockTimeoutMs(): Long
    fun setLockTimeoutMs(timeoutMs: Long)
}

class InMemoryAppLockBackingStore(
    initialEnabled: Boolean = false,
    initialTimeoutMs: Long = 0L,
) : AppLockBackingStore {
    @Volatile
    private var enabled: Boolean = initialEnabled

    @Volatile
    private var timeoutMs: Long = initialTimeoutMs

    override fun isEnabled(): Boolean = enabled

    override fun setEnabled(enabled: Boolean) {
        this.enabled = enabled
    }

    override fun lockTimeoutMs(): Long = timeoutMs

    override fun setLockTimeoutMs(timeoutMs: Long) {
        this.timeoutMs = timeoutMs
    }
}

/**
 * Pure-JVM testable policy & state machine for MemoWeave opt-in Biometric / Device-PIN App Lock.
 * Default is OFF (`enabled = false`). When enabled, locks on cold launch and when returning from
 * background while safely ignoring configuration changes and in-flight system auth prompts.
 */
class AppLockStore(
    private val backing: AppLockBackingStore,
    private val elapsedClockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow(loadInitial())
    val state: StateFlow<AppLockState> = mutableState.asStateFlow()

    private fun loadInitial(): AppLockState {
        val enabled = backing.isEnabled()
        val timeout = backing.lockTimeoutMs().coerceIn(0L, MAX_LOCK_TIMEOUT_MS)
        return AppLockState(
            enabled = enabled,
            lockTimeoutMs = timeout,
            locked = enabled,
            lastBackgroundElapsedMs = null,
            authInFlight = false,
        )
    }

    fun current(): AppLockState = synchronized(lock) { mutableState.value }

    fun setEnabled(enabled: Boolean, deviceSecure: Boolean): AppLockToggleResult = synchronized(lock) {
        if (enabled && !deviceSecure) {
            return AppLockToggleResult.DeviceNotSecure(DEVICE_NOT_SECURE_MESSAGE)
        }
        backing.setEnabled(enabled)
        mutableState.value = mutableState.value.copy(
            enabled = enabled,
            locked = false,
            lastBackgroundElapsedMs = null,
            authInFlight = false,
        )
        AppLockToggleResult.Updated(enabled)
    }

    fun setLockTimeoutMs(timeoutMs: Long): AppLockState = synchronized(lock) {
        val clamped = timeoutMs.coerceIn(0L, MAX_LOCK_TIMEOUT_MS)
        backing.setLockTimeoutMs(clamped)
        val next = mutableState.value.copy(lockTimeoutMs = clamped)
        mutableState.value = next
        next
    }

    fun onColdLaunch(deviceSecure: Boolean): AppLockState = synchronized(lock) {
        val cur = mutableState.value
        val shouldLock = cur.enabled && deviceSecure
        val next = cur.copy(
            locked = shouldLock,
            lastBackgroundElapsedMs = null,
            authInFlight = false,
        )
        mutableState.value = next
        next
    }

    fun onEnterBackground(isChangingConfigurations: Boolean = false): AppLockState = synchronized(lock) {
        val cur = mutableState.value
        if (isChangingConfigurations || cur.authInFlight || !cur.enabled) {
            return cur
        }
        val now = elapsedClockMs()
        val next = cur.copy(
            lastBackgroundElapsedMs = now,
            locked = if (cur.lockTimeoutMs == 0L) true else cur.locked,
        )
        mutableState.value = next
        next
    }

    fun onReturnForeground(deviceSecure: Boolean): AppLockState = synchronized(lock) {
        val cur = mutableState.value
        if (!cur.enabled || !deviceSecure) {
            val next = cur.copy(locked = false, lastBackgroundElapsedMs = null, authInFlight = false)
            mutableState.value = next
            return next
        }
        if (cur.authInFlight) {
            return cur
        }
        val bgAt = cur.lastBackgroundElapsedMs
        val elapsedAway = if (bgAt != null) (elapsedClockMs() - bgAt).coerceAtLeast(0L) else null
        val shouldLock = cur.locked || (elapsedAway != null && elapsedAway >= cur.lockTimeoutMs)
        val next = cur.copy(
            locked = shouldLock,
            lastBackgroundElapsedMs = null,
        )
        mutableState.value = next
        next
    }

    fun markAuthPromptStarted(): AppLockState = synchronized(lock) {
        val next = mutableState.value.copy(authInFlight = true)
        mutableState.value = next
        next
    }

    fun onAuthSucceeded(): AppLockState = synchronized(lock) {
        val next = mutableState.value.copy(
            locked = false,
            lastBackgroundElapsedMs = null,
            authInFlight = false,
        )
        mutableState.value = next
        next
    }

    fun onAuthCancelledOrFailed(): AppLockState = synchronized(lock) {
        val cur = mutableState.value
        val next = cur.copy(
            locked = cur.enabled,
            authInFlight = false,
        )
        mutableState.value = next
        next
    }

    companion object {
        const val MAX_LOCK_TIMEOUT_MS = 300_000L
        const val DEVICE_NOT_SECURE_MESSAGE =
            "当前手机未设置锁屏密码、指纹或面容。请先在系统「设置 → 密码与安全」启用锁屏验证后再开启应用锁。"
    }
}

object AppLockRepository {
    private const val PREFS_NAME = "memoweave-app-lock"
    private const val KEY_ENABLED = "enabled"
    private const val KEY_TIMEOUT_MS = "lock_timeout_ms"

    private val lock = Any()

    @Volatile
    private var instance: AppLockStore? = null

    fun get(context: Context): AppLockStore = instance ?: synchronized(lock) {
        instance ?: run {
            val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            AppLockStore(
                backing = object : AppLockBackingStore {
                    override fun isEnabled(): Boolean = prefs.getBoolean(KEY_ENABLED, false)

                    override fun setEnabled(enabled: Boolean) {
                        prefs.edit().putBoolean(KEY_ENABLED, enabled).commit()
                    }

                    override fun lockTimeoutMs(): Long = prefs.getLong(KEY_TIMEOUT_MS, 0L)

                    override fun setLockTimeoutMs(timeoutMs: Long) {
                        prefs.edit().putLong(KEY_TIMEOUT_MS, timeoutMs).commit()
                    }
                },
                elapsedClockMs = { SystemClock.elapsedRealtime() },
            ).also { instance = it }
        }
    }
}
