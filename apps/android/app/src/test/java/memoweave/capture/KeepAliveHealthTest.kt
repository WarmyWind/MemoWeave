package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeepAliveHealthTest {
    @Test
    fun detectsAllSupportedOemsAndHyperOsVsMiui() {
        assertEquals(
            DeviceOem.XIAOMI_HYPEROS,
            detectDeviceOem("Xiaomi", "Redmi", display = "UKQ1.230804.001", miOsVersionName = "OS1.0.9.0", sdkInt = 34),
        )
        assertEquals(
            DeviceOem.XIAOMI_HYPEROS,
            detectDeviceOem("Xiaomi", "POCO", display = "HyperOS 2.0", sdkInt = 35),
        )
        assertEquals(
            DeviceOem.XIAOMI_MIUI,
            detectDeviceOem("Xiaomi", "Redmi", display = "MIUI V14.0.4.0", miOsVersionName = null, sdkInt = 33),
        )
        assertEquals(DeviceOem.HUAWEI_HONOR, detectDeviceOem("HUAWEI", "HUAWEI"))
        assertEquals(DeviceOem.HUAWEI_HONOR, detectDeviceOem("HONOR", "HONOR"))
        assertEquals(DeviceOem.OPPO_COLOROS, detectDeviceOem("OPPO", "OPPO"))
        assertEquals(DeviceOem.OPPO_COLOROS, detectDeviceOem("OnePlus", "OnePlus"))
        assertEquals(DeviceOem.OPPO_COLOROS, detectDeviceOem("realme", "realme"))
        assertEquals(DeviceOem.VIVO_ORIGINOS, detectDeviceOem("vivo", "vivo"))
        assertEquals(DeviceOem.VIVO_ORIGINOS, detectDeviceOem("vivo", "iQOO"))
        assertEquals(DeviceOem.SAMSUNG_ONEUI, detectDeviceOem("samsung", "samsung"))
        assertEquals(DeviceOem.GENERIC_ANDROID, detectDeviceOem("Google", "google"))
        assertEquals(DeviceOem.GENERIC_ANDROID, detectDeviceOem(null, ""))
    }

    @Test
    fun providesXiaomiAutoStartAndPowerHideTargetsAndThreeStepChecklists() {
        val xiaomiTargets = buildOemPowerIntentTargets(DeviceOem.XIAOMI_HYPEROS, "org.memoweave.app")
        assertTrue(xiaomiTargets.any { it.pkg == "com.miui.securitycenter" && it.activityClass.endsWith("AutoStartManagementActivity") })
        assertTrue(xiaomiTargets.any { it.pkg == "com.miui.securitycenter" && it.activityClass.endsWith("PowerHideModeActivity") })
        assertTrue(buildOemPowerIntentTargets(DeviceOem.HUAWEI_HONOR, "org.memoweave.app").isNotEmpty())
        assertTrue(buildOemPowerIntentTargets(DeviceOem.OPPO_COLOROS, "org.memoweave.app").isNotEmpty())
        assertTrue(buildOemPowerIntentTargets(DeviceOem.VIVO_ORIGINOS, "org.memoweave.app").isNotEmpty())
        assertTrue(buildOemPowerIntentTargets(DeviceOem.SAMSUNG_ONEUI, "org.memoweave.app").isNotEmpty())
        assertTrue(buildOemPowerIntentTargets(DeviceOem.GENERIC_ANDROID, "org.memoweave.app").isEmpty())

        for (oem in DeviceOem.entries) {
            assertEquals("Expected 3 checklist steps for $oem", 3, oem.checklistSteps.size)
            assertTrue(oem.displayLabel.isNotBlank())
        }

        val restricted = KeepAliveSnapshot(DeviceOem.XIAOMI_HYPEROS, "Xiaomi", "Redmi", false, true)
        assertFalse(restricted.isHealthy)
        assertEquals("Xiaomi / HyperOS 后台保活建议", restricted.oemLabel)
        val healthy = restricted.copy(ignoringBatteryOptimizations = true)
        assertTrue(healthy.isHealthy)
    }
}
