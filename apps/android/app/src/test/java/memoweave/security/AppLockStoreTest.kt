package memoweave.security

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AppLockStoreTest {
    @Test
    fun defaultsDisabledAndRefusesEnableWhenDeviceHasNoScreenLock() {
        val backing = InMemoryAppLockBackingStore()
        val store = AppLockStore(backing) { 10_000L }

        assertFalse("App lock must be opt-in (default OFF)", store.current().enabled)
        assertFalse(store.current().locked)

        val refused = store.setEnabled(enabled = true, deviceSecure = false)
        assertTrue(refused is AppLockToggleResult.DeviceNotSecure)
        assertFalse(store.current().enabled)
        assertFalse(store.current().locked)
        assertFalse(backing.isEnabled())
    }

    @Test
    fun enablesPersistsAndLocksOnColdLaunchAndBackgroundReturn() {
        var now = 100_000L
        val backing = InMemoryAppLockBackingStore()
        val store = AppLockStore(backing) { now }

        val updated = store.setEnabled(enabled = true, deviceSecure = true)
        assertEquals(AppLockToggleResult.Updated(true), updated)
        assertTrue(store.current().enabled)
        assertFalse("Enabling in Settings should not immediately lock active session", store.current().locked)

        // Simulate cold restart reading same persisted backing store
        val coldStore = AppLockStore(backing) { now }
        coldStore.onColdLaunch(deviceSecure = true)
        assertTrue(coldStore.current().enabled)
        assertTrue("Cold launch with app lock enabled must start locked", coldStore.current().locked)

        // Unlock succeeds
        coldStore.markAuthPromptStarted()
        // Brief pause while system Biometric/PIN UI displays must NOT trigger re-lock
        coldStore.onEnterBackground(isChangingConfigurations = false)
        coldStore.onAuthSucceeded()
        assertFalse(coldStore.current().locked)
        assertFalse(coldStore.current().authInFlight)

        // Configuration change (rotation) must NOT re-lock
        coldStore.onEnterBackground(isChangingConfigurations = true)
        coldStore.onReturnForeground(deviceSecure = true)
        assertFalse(coldStore.current().locked)

        // Real backgrounding re-locks immediately (default 0ms timeout)
        coldStore.onEnterBackground(isChangingConfigurations = false)
        assertTrue(coldStore.current().locked)
        now += 500L
        coldStore.onReturnForeground(deviceSecure = true)
        assertTrue(coldStore.current().locked)

        // Cancelling auth keeps app locked
        coldStore.markAuthPromptStarted()
        coldStore.onAuthCancelledOrFailed()
        assertTrue(coldStore.current().locked)
        assertFalse(coldStore.current().authInFlight)
    }

    @Test
    fun neverTrapsUserIfOsScreenLockRemovedLaterAndRespectsGraceTimeout() {
        var now = 50_000L
        val backing = InMemoryAppLockBackingStore(initialEnabled = true, initialTimeoutMs = 5_000L)
        val store = AppLockStore(backing) { now }

        // If user removed OS PIN later, cold launch & foreground return fail open safely
        store.onColdLaunch(deviceSecure = false)
        assertFalse(store.current().locked)

        // Re-enabled with 5s grace window
        store.onColdLaunch(deviceSecure = true)
        assertTrue(store.current().locked)
        store.onAuthSucceeded()
        assertFalse(store.current().locked)

        store.onEnterBackground()
        now += 2_000L
        store.onReturnForeground(deviceSecure = true)
        assertFalse("Within 5s grace window should stay unlocked", store.current().locked)

        store.onEnterBackground()
        now += 6_000L
        store.onReturnForeground(deviceSecure = true)
        assertTrue("Beyond 5s grace window must re-lock", store.current().locked)

        // Disabling clears lock cleanly
        store.setEnabled(enabled = false, deviceSecure = true)
        assertFalse(store.current().enabled)
        assertFalse(store.current().locked)
    }
}
