package memoweave.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AudioInputRouterTest {
    private val builtin = AudioInputDeviceDescriptor(
        id = 1,
        kind = AudioInputKind.BUILTIN_MIC,
        displayName = "Phone Mic",
        isCommunicationCapable = false,
    )
    private val btSco = AudioInputDeviceDescriptor(
        id = 10,
        kind = AudioInputKind.BLUETOOTH_SCO,
        displayName = "AirPods Pro",
        isCommunicationCapable = true,
    )
    private val bleHeadset = AudioInputDeviceDescriptor(
        id = 11,
        kind = AudioInputKind.BLE_HEADSET,
        displayName = "Redmi Buds 5",
        isCommunicationCapable = true,
    )
    private val usbMic = AudioInputDeviceDescriptor(
        id = 12,
        kind = AudioInputKind.USB_HEADSET,
        displayName = "Rode USB-C",
        isCommunicationCapable = true,
    )
    private val wiredHeadset = AudioInputDeviceDescriptor(
        id = 13,
        kind = AudioInputKind.WIRED_HEADSET,
        displayName = "Wired Headset",
        isCommunicationCapable = true,
    )

    @Test
    fun defaultsToAutoPreferBluetoothAndPersistsPreferenceChanges() {
        val store = InMemoryAudioInputPreferenceStore()
        val controller = AudioInputRouterController(store)

        assertEquals(AudioInputPreference.AUTO_PREFER_BLUETOOTH, controller.preference())
        assertEquals("当前收音：手机内置麦克风", controller.state.value.routeBadgeText)

        val btState = controller.evaluate(
            candidates = listOf(builtin, btSco),
            bluetoothPermissionGranted = true,
        )
        assertEquals(AudioInputKind.BLUETOOTH_SCO, btState.activeKind)
        assertEquals("当前收音：蓝牙麦克风 (AirPods Pro)", btState.routeBadgeText)
        assertEquals("蓝牙麦克风 (AirPods Pro)", btState.shortRouteLabel)
        assertNull(btState.fallbackNotice)

        // Switching to BUILTIN_MIC_ONLY persists and clears external communication device
        val appliedTargets = mutableListOf<AudioInputDeviceDescriptor?>()
        val builtinState = controller.setPreference(
            preference = AudioInputPreference.BUILTIN_MIC_ONLY,
            candidates = listOf(builtin, btSco, usbMic),
            bluetoothPermissionGranted = true,
            communicationApplier = { target ->
                appliedTargets.add(target)
                true
            },
        )
        assertEquals(AudioInputPreference.BUILTIN_MIC_ONLY, store.load())
        assertEquals(AudioInputKind.BUILTIN_MIC, builtinState.activeKind)
        assertEquals("当前收音：手机内置麦克风", builtinState.routeBadgeText)
        assertEquals(listOf<AudioInputDeviceDescriptor?>(null), appliedTargets)
    }

    @Test
    fun prioritizesBleThenScoThenUsbThenWired() {
        val all = listOf(builtin, wiredHeadset, usbMic, btSco, bleHeadset)
        val pickBle = AudioInputRoutingPolicy.selectRoute(AudioInputPreference.AUTO_PREFER_BLUETOOTH, all, true)
        assertEquals(AudioInputKind.BLE_HEADSET, pickBle.activeKind)
        assertTrue(pickBle.useCommunicationDevice)
        assertEquals("当前收音：蓝牙麦克风 (Redmi Buds 5)", AudioInputRoutingPolicy.formatRouteBadge(pickBle.activeKind, pickBle.activeDeviceName))

        val pickSco = AudioInputRoutingPolicy.selectRoute(
            AudioInputPreference.AUTO_PREFER_BLUETOOTH,
            listOf(builtin, wiredHeadset, usbMic, btSco),
            true,
        )
        assertEquals(AudioInputKind.BLUETOOTH_SCO, pickSco.activeKind)

        val pickUsb = AudioInputRoutingPolicy.selectRoute(
            AudioInputPreference.AUTO_PREFER_BLUETOOTH,
            listOf(builtin, wiredHeadset, usbMic),
            true,
        )
        assertEquals(AudioInputKind.USB_HEADSET, pickUsb.activeKind)
        assertEquals("当前收音：USB 麦克风 (Rode USB-C)", AudioInputRoutingPolicy.formatRouteBadge(pickUsb.activeKind, pickUsb.activeDeviceName))

        val pickWired = AudioInputRoutingPolicy.selectRoute(
            AudioInputPreference.AUTO_PREFER_BLUETOOTH,
            listOf(builtin, wiredHeadset),
            true,
        )
        assertEquals(AudioInputKind.WIRED_HEADSET, pickWired.activeKind)
    }

    @Test
    fun missingBluetoothPermissionFallsBackGracefullyWithoutCrashing() {
        val store = InMemoryAudioInputPreferenceStore()
        val controller = AudioInputRouterController(store)
        val appliedTargets = mutableListOf<AudioInputDeviceDescriptor?>()

        // Only Bluetooth + built-in available, permission denied -> must fall back to built-in mic
        val state = controller.evaluate(
            candidates = listOf(builtin, btSco),
            bluetoothPermissionGranted = false,
            communicationApplier = { target ->
                appliedTargets.add(target)
                true
            },
        )
        assertEquals(AudioInputKind.BUILTIN_MIC, state.activeKind)
        assertEquals("当前收音：手机内置麦克风", state.routeBadgeText)
        assertFalse(state.bluetoothPermissionGranted)
        assertNotNull(state.fallbackNotice)
        assertTrue(state.fallbackNotice!!.contains("蓝牙连接权限"))
        assertEquals(listOf<AudioInputDeviceDescriptor?>(null), appliedTargets)

        // When USB mic is also connected while BT permission is denied -> selects USB mic cleanly
        val withUsb = controller.evaluate(
            candidates = listOf(builtin, btSco, usbMic),
            bluetoothPermissionGranted = false,
        )
        assertEquals(AudioInputKind.USB_HEADSET, withUsb.activeKind)
    }

    @Test
    fun midCaptureBluetoothDisconnectFallsBackToBuiltinMicAndClearsCommDevice() {
        val store = InMemoryAudioInputPreferenceStore()
        val controller = AudioInputRouterController(store)
        val calls = mutableListOf<AudioInputDeviceDescriptor?>()

        val activeBt = controller.evaluate(
            candidates = listOf(builtin, btSco),
            bluetoothPermissionGranted = true,
            communicationApplier = { target -> calls.add(target); true },
            trackDisconnect = false,
        )
        assertEquals(AudioInputKind.BLUETOOTH_SCO, activeBt.activeKind)
        assertEquals(btSco.id, activeBt.activeDeviceId)

        // Bluetooth headset disconnects mid-recording
        val afterDisconnect = controller.evaluate(
            candidates = listOf(builtin),
            bluetoothPermissionGranted = true,
            communicationApplier = { target -> calls.add(target); true },
            trackDisconnect = true,
        )
        assertEquals(AudioInputKind.BUILTIN_MIC, afterDisconnect.activeKind)
        assertEquals("当前收音：手机内置麦克风", afterDisconnect.routeBadgeText)
        assertNotNull(afterDisconnect.fallbackNotice)
        assertTrue(afterDisconnect.fallbackNotice!!.contains("蓝牙麦克风已断开"))
        assertEquals(listOf(btSco, null), calls)
    }

    @Test
    fun hardwareCommunicationRoutingFailureFallsBackToBuiltinSafely() {
        val store = InMemoryAudioInputPreferenceStore()
        val controller = AudioInputRouterController(store)
        val calls = mutableListOf<AudioInputDeviceDescriptor?>()

        val state = controller.evaluate(
            candidates = listOf(builtin, btSco),
            bluetoothPermissionGranted = true,
            communicationApplier = { target ->
                calls.add(target)
                false
            },
            trackDisconnect = false,
        )
        assertEquals(AudioInputKind.BUILTIN_MIC, state.activeKind)
        assertNotNull(state.fallbackNotice)
        assertTrue(state.fallbackNotice!!.contains("自动回退手机内置麦克风"))
        assertEquals(listOf(btSco, null), calls)
    }
}
