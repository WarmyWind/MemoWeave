package memoweave.capture

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.AudioRecord
import android.os.Handler
import android.os.Looper
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class AudioInputPreference(val key: String) {
    AUTO_PREFER_BLUETOOTH("auto_prefer_bluetooth"),
    BUILTIN_MIC_ONLY("builtin_mic_only");

    companion object {
        fun fromKey(raw: String?): AudioInputPreference =
            entries.firstOrNull { it.key == raw } ?: AUTO_PREFER_BLUETOOTH
    }
}

enum class AudioInputKind {
    BLE_HEADSET,
    BLUETOOTH_SCO,
    USB_HEADSET,
    WIRED_HEADSET,
    BUILTIN_MIC,
    OTHER;

    val isBluetooth: Boolean
        get() = this == BLE_HEADSET || this == BLUETOOTH_SCO

    val isExternal: Boolean
        get() = this == BLE_HEADSET || this == BLUETOOTH_SCO || this == USB_HEADSET || this == WIRED_HEADSET
}

data class AudioInputDeviceDescriptor(
    val id: Int,
    val kind: AudioInputKind,
    val displayName: String,
    val isCommunicationCapable: Boolean = false,
)

data class AudioInputRouteDecision(
    val selected: AudioInputDeviceDescriptor?,
    val activeKind: AudioInputKind,
    val activeDeviceName: String,
    val useCommunicationDevice: Boolean,
    val fallbackNotice: String? = null,
    val externalDisconnected: Boolean = false,
)

data class AudioInputRouteState(
    val preference: AudioInputPreference = AudioInputPreference.AUTO_PREFER_BLUETOOTH,
    val activeKind: AudioInputKind = AudioInputKind.BUILTIN_MIC,
    val activeDeviceName: String = "手机内置麦克风",
    val activeDeviceId: Int? = null,
    val bluetoothPermissionGranted: Boolean = false,
    val availableExternalDevices: List<AudioInputDeviceDescriptor> = emptyList(),
    val fallbackNotice: String? = null,
    val externalDisconnected: Boolean = false,
) {
    val routeBadgeText: String
        get() = AudioInputRoutingPolicy.formatRouteBadge(activeKind, activeDeviceName)

    val shortRouteLabel: String
        get() = AudioInputRoutingPolicy.formatShortRoute(activeKind, activeDeviceName)
}

interface AudioInputPreferenceStore {
    fun load(): AudioInputPreference
    fun save(preference: AudioInputPreference)
}

class InMemoryAudioInputPreferenceStore(
    initial: AudioInputPreference = AudioInputPreference.AUTO_PREFER_BLUETOOTH,
) : AudioInputPreferenceStore {
    @Volatile
    private var current: AudioInputPreference = initial

    override fun load(): AudioInputPreference = current

    override fun save(preference: AudioInputPreference) {
        current = preference
    }
}

object AudioInputRoutingPolicy {
    fun classifyDeviceType(type: Int): AudioInputKind = when (type) {
        AudioDeviceInfo.TYPE_BLE_HEADSET -> AudioInputKind.BLE_HEADSET
        AudioDeviceInfo.TYPE_BLUETOOTH_SCO -> AudioInputKind.BLUETOOTH_SCO
        AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE -> AudioInputKind.USB_HEADSET
        AudioDeviceInfo.TYPE_WIRED_HEADSET -> AudioInputKind.WIRED_HEADSET
        AudioDeviceInfo.TYPE_BUILTIN_MIC -> AudioInputKind.BUILTIN_MIC
        else -> AudioInputKind.OTHER
    }

    fun selectRoute(
        preference: AudioInputPreference,
        candidates: List<AudioInputDeviceDescriptor>,
        bluetoothPermissionGranted: Boolean,
        previousActiveDeviceId: Int? = null,
        previousActiveKind: AudioInputKind? = null,
    ): AudioInputRouteDecision {
        val builtin = candidates.firstOrNull { it.kind == AudioInputKind.BUILTIN_MIC }
        if (preference == AudioInputPreference.BUILTIN_MIC_ONLY) {
            return AudioInputRouteDecision(
                selected = builtin,
                activeKind = AudioInputKind.BUILTIN_MIC,
                activeDeviceName = "手机内置麦克风",
                useCommunicationDevice = false,
                fallbackNotice = null,
            )
        }

        val hadExternalActive = previousActiveDeviceId != null && previousActiveKind?.isExternal == true
        val previousStillPresent = previousActiveDeviceId != null && candidates.any { it.id == previousActiveDeviceId }
        val disconnectedExternal = hadExternalActive && !previousStillPresent

        val hasBluetoothCandidate = candidates.any { it.kind.isBluetooth }
        val eligible = candidates.filter { dev ->
            when {
                dev.kind.isBluetooth -> bluetoothPermissionGranted
                dev.kind.isExternal -> true
                else -> false
            }
        }

        val preferredExternal = eligible
            .sortedBy { priorityOf(it.kind) }
            .firstOrNull()

        if (preferredExternal != null) {
            val useComm = preferredExternal.isCommunicationCapable &&
                (preferredExternal.kind.isBluetooth ||
                    preferredExternal.kind == AudioInputKind.USB_HEADSET ||
                    preferredExternal.kind == AudioInputKind.WIRED_HEADSET)
            val fallback = when {
                !bluetoothPermissionGranted && hasBluetoothCandidate ->
                    "未授予蓝牙连接权限，已改用${formatShortRoute(preferredExternal.kind, preferredExternal.displayName)}"
                disconnectedExternal && previousActiveKind?.isBluetooth == true ->
                    "蓝牙麦克风已断开，已自动切换至${formatShortRoute(preferredExternal.kind, preferredExternal.displayName)}"
                disconnectedExternal ->
                    "外接麦克风已断开，已自动切换至${formatShortRoute(preferredExternal.kind, preferredExternal.displayName)}"
                else -> null
            }
            return AudioInputRouteDecision(
                selected = preferredExternal,
                activeKind = preferredExternal.kind,
                activeDeviceName = sanitizeDeviceName(preferredExternal.kind, preferredExternal.displayName),
                useCommunicationDevice = useComm,
                fallbackNotice = fallback,
                externalDisconnected = disconnectedExternal,
            )
        }

        val fallbackNotice = when {
            disconnectedExternal && previousActiveKind?.isBluetooth == true ->
                "蓝牙麦克风已断开，已自动切回手机内置麦克风"
            disconnectedExternal ->
                "外接麦克风已断开，已自动切回手机内置麦克风"
            !bluetoothPermissionGranted && hasBluetoothCandidate ->
                "未授予蓝牙连接权限，已自动回退手机内置麦克风"
            else -> null
        }

        return AudioInputRouteDecision(
            selected = builtin,
            activeKind = AudioInputKind.BUILTIN_MIC,
            activeDeviceName = "手机内置麦克风",
            useCommunicationDevice = false,
            fallbackNotice = fallbackNotice,
            externalDisconnected = disconnectedExternal,
        )
    }

    fun formatShortRoute(kind: AudioInputKind, deviceName: String): String {
        val clean = deviceName.trim().take(48)
        return when (kind) {
            AudioInputKind.BLE_HEADSET, AudioInputKind.BLUETOOTH_SCO -> {
                if (clean.isNotEmpty() && clean != "蓝牙麦克风" && clean != "手机内置麦克风") {
                    "蓝牙麦克风 ($clean)"
                } else {
                    "蓝牙麦克风"
                }
            }
            AudioInputKind.USB_HEADSET -> {
                if (clean.isNotEmpty() && clean != "USB 麦克风") {
                    "USB 麦克风 ($clean)"
                } else {
                    "USB 麦克风"
                }
            }
            AudioInputKind.WIRED_HEADSET -> {
                if (clean.isNotEmpty() && clean != "有线耳机麦克风" && !clean.equals("headset", ignoreCase = true)) {
                    "有线耳机麦克风 ($clean)"
                } else {
                    "有线耳机麦克风"
                }
            }
            AudioInputKind.BUILTIN_MIC -> "手机内置麦克风"
            AudioInputKind.OTHER -> clean.ifEmpty { "系统默认麦克风" }
        }
    }

    fun formatRouteBadge(kind: AudioInputKind, deviceName: String): String =
        "当前收音：${formatShortRoute(kind, deviceName)}"

    /**
     * Avoids redundant HAL communication-device reconfiguration clicks when unrelated audio
     * peripherals (e.g. Bluetooth speakers or HDMI sinks) connect/disconnect during capture.
     */
    fun shouldReapplyHardwareRoute(
        previous: AudioInputRouteState,
        next: AudioInputRouteDecision,
        preferenceChanged: Boolean = false,
        forced: Boolean = false,
    ): Boolean {
        if (forced || preferenceChanged) return true
        if (previous.activeKind != next.activeKind) return true
        if (previous.activeDeviceId != next.selected?.id) return true
        return false
    }

    private fun priorityOf(kind: AudioInputKind): Int = when (kind) {
        AudioInputKind.BLE_HEADSET -> 0
        AudioInputKind.BLUETOOTH_SCO -> 1
        AudioInputKind.USB_HEADSET -> 2
        AudioInputKind.WIRED_HEADSET -> 3
        AudioInputKind.BUILTIN_MIC -> 4
        AudioInputKind.OTHER -> 5
    }

    private fun sanitizeDeviceName(kind: AudioInputKind, raw: String): String {
        val trimmed = raw.trim().take(64)
        if (trimmed.isNotEmpty()) return trimmed
        return when (kind) {
            AudioInputKind.BLE_HEADSET, AudioInputKind.BLUETOOTH_SCO -> "蓝牙麦克风"
            AudioInputKind.USB_HEADSET -> "USB 麦克风"
            AudioInputKind.WIRED_HEADSET -> "有线耳机麦克风"
            AudioInputKind.BUILTIN_MIC -> "手机内置麦克风"
            AudioInputKind.OTHER -> "系统默认麦克风"
        }
    }
}

/**
 * Pure-JVM testable state machine coordinating persisted preference, device inventory,
 * permission checks, communication device routing, and graceful mid-capture disconnect fallback.
 */
class AudioInputRouterController(
    private val store: AudioInputPreferenceStore,
) {
    private val lock = Any()
    private val mutableState = MutableStateFlow(
        AudioInputRouteState(preference = store.load()),
    )
    val state: StateFlow<AudioInputRouteState> = mutableState.asStateFlow()

    fun preference(): AudioInputPreference = synchronized(lock) { mutableState.value.preference }

    fun setPreference(
        preference: AudioInputPreference,
        candidates: List<AudioInputDeviceDescriptor>,
        bluetoothPermissionGranted: Boolean,
        communicationApplier: ((AudioInputDeviceDescriptor?) -> Boolean)? = null,
    ): AudioInputRouteState = synchronized(lock) {
        store.save(preference)
        evaluateLocked(
            preference = preference,
            candidates = candidates,
            bluetoothPermissionGranted = bluetoothPermissionGranted,
            communicationApplier = communicationApplier,
            trackDisconnect = false,
        )
    }

    fun evaluate(
        candidates: List<AudioInputDeviceDescriptor>,
        bluetoothPermissionGranted: Boolean,
        communicationApplier: ((AudioInputDeviceDescriptor?) -> Boolean)? = null,
        trackDisconnect: Boolean = true,
    ): AudioInputRouteState = synchronized(lock) {
        evaluateLocked(
            preference = mutableState.value.preference,
            candidates = candidates,
            bluetoothPermissionGranted = bluetoothPermissionGranted,
            communicationApplier = communicationApplier,
            trackDisconnect = trackDisconnect,
        )
    }

    private fun evaluateLocked(
        preference: AudioInputPreference,
        candidates: List<AudioInputDeviceDescriptor>,
        bluetoothPermissionGranted: Boolean,
        communicationApplier: ((AudioInputDeviceDescriptor?) -> Boolean)?,
        trackDisconnect: Boolean,
    ): AudioInputRouteState {
        val prev = mutableState.value
        val decision = AudioInputRoutingPolicy.selectRoute(
            preference = preference,
            candidates = candidates,
            bluetoothPermissionGranted = bluetoothPermissionGranted,
            previousActiveDeviceId = if (trackDisconnect) prev.activeDeviceId else null,
            previousActiveKind = if (trackDisconnect) prev.activeKind else null,
        )

        var activeKind = decision.activeKind
        var activeName = decision.activeDeviceName
        var activeId = decision.selected?.id
        var notice = decision.fallbackNotice

        if (communicationApplier != null) {
            val shouldApplyHardware = AudioInputRoutingPolicy.shouldReapplyHardwareRoute(
                previous = prev,
                next = decision,
                preferenceChanged = prev.preference != preference,
                forced = !trackDisconnect,
            )
            if (shouldApplyHardware) {
                if (decision.useCommunicationDevice && decision.selected != null) {
                    val ok = runCatching { communicationApplier(decision.selected) }.getOrDefault(false)
                    if (!ok) {
                        runCatching { communicationApplier(null) }
                        activeKind = AudioInputKind.BUILTIN_MIC
                        activeName = "手机内置麦克风"
                        activeId = candidates.firstOrNull { it.kind == AudioInputKind.BUILTIN_MIC }?.id
                        notice = "蓝牙/外接麦克风路由未响应，已自动回退手机内置麦克风"
                    }
                } else {
                    runCatching { communicationApplier(null) }
                }
            }
        }

        val externals = candidates.filter { it.kind.isExternal }
        val next = AudioInputRouteState(
            preference = preference,
            activeKind = activeKind,
            activeDeviceName = activeName,
            activeDeviceId = activeId,
            bluetoothPermissionGranted = bluetoothPermissionGranted,
            availableExternalDevices = externals,
            fallbackNotice = notice,
            externalDisconnected = decision.externalDisconnected,
        )
        mutableState.value = next
        return next
    }
}

/**
 * Android SDK 31+ Bluetooth & external microphone audio router.
 * Uses `AudioManager.availableCommunicationDevices`, `setCommunicationDevice`, `clearCommunicationDevice`,
 * and `AudioDeviceCallback` with safe fallback to built-in phone mic on permission denial or disconnect.
 */
class AudioInputRouter(context: Context) {
    private val app = context.applicationContext
    private val audioManager = app.getSystemService(AudioManager::class.java)
    private val prefs = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val controller = AudioInputRouterController(
        object : AudioInputPreferenceStore {
            override fun load(): AudioInputPreference =
                AudioInputPreference.fromKey(prefs.getString(KEY_PREFERENCE, null))

            override fun save(preference: AudioInputPreference) {
                prefs.edit().putString(KEY_PREFERENCE, preference.key).commit()
            }
        },
    )
    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile
    private var activeRecorder: AudioRecord? = null

    @Volatile
    private var activeRouteListener: ((AudioInputRouteState) -> Unit)? = null

    private var callbackRegistered = false
    private var communicationDeviceHeld = false

    val state: StateFlow<AudioInputRouteState> = controller.state

    private val deviceCallback = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) {
            reapplyIfActive()
        }

        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>?) {
            reapplyIfActive()
        }
    }

    fun preference(): AudioInputPreference = controller.preference()

    fun hasBluetoothConnectPermission(): Boolean =
        app.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) == PackageManager.PERMISSION_GRANTED

    fun setPreference(preference: AudioInputPreference): AudioInputRouteState {
        val next = synchronized(lock) {
            val inventory = inspectDeviceInventory()
            val recorder = activeRecorder
            val evaluated = controller.setPreference(
                preference = preference,
                candidates = inventory.descriptors,
                bluetoothPermissionGranted = hasBluetoothConnectPermission(),
                communicationApplier = if (recorder != null) { target ->
                    applyHardwareRoutingLocked(target, inventory, recorder)
                } else {
                    null
                },
            )
            evaluated
        }
        activeRouteListener?.invoke(next)
        return next
    }

    fun refreshSnapshot(): AudioInputRouteState = synchronized(lock) {
        val inventory = inspectDeviceInventory()
        val recorder = activeRecorder
        controller.evaluate(
            candidates = inventory.descriptors,
            bluetoothPermissionGranted = hasBluetoothConnectPermission(),
            communicationApplier = if (recorder != null) { target ->
                applyHardwareRoutingLocked(target, inventory, recorder)
            } else {
                null
            },
            trackDisconnect = recorder != null,
        )
    }

    fun activateForCapture(
        recorder: AudioRecord,
        onRouteChanged: (AudioInputRouteState) -> Unit = {},
    ): AudioInputRouteState {
        val evaluated = synchronized(lock) {
            activeRecorder = recorder
            activeRouteListener = onRouteChanged
            if (!callbackRegistered && audioManager != null) {
                runCatching {
                    audioManager.registerAudioDeviceCallback(deviceCallback, mainHandler)
                    callbackRegistered = true
                }
            }
            val inventory = inspectDeviceInventory()
            controller.evaluate(
                candidates = inventory.descriptors,
                bluetoothPermissionGranted = hasBluetoothConnectPermission(),
                communicationApplier = { target ->
                    applyHardwareRoutingLocked(target, inventory, recorder)
                },
                trackDisconnect = false,
            )
        }
        onRouteChanged(evaluated)
        return evaluated
    }

    fun reapplyIfActive() {
        val updated = synchronized(lock) {
            val recorder = activeRecorder
            val inventory = inspectDeviceInventory()
            controller.evaluate(
                candidates = inventory.descriptors,
                bluetoothPermissionGranted = hasBluetoothConnectPermission(),
                communicationApplier = if (recorder != null) { target ->
                    applyHardwareRoutingLocked(target, inventory, recorder)
                } else {
                    null
                },
                trackDisconnect = recorder != null,
            )
        }
        if (activeRecorder != null) {
            activeRouteListener?.invoke(updated)
        }
    }

    /**
     * Thread-safely detaches [recorder] BEFORE calling `recorder.release()` during mid-capture
     * hot-swap so a concurrent `AudioDeviceCallback` on `mainHandler` can never invoke
     * `setPreferredDevice` on a released `AudioRecord` handle.
     */
    fun detachRecorder(recorder: AudioRecord) {
        synchronized(lock) {
            if (activeRecorder === recorder) {
                activeRecorder = null
            }
        }
    }

    fun deactivateAfterCapture() {
        synchronized(lock) {
            activeRecorder = null
            activeRouteListener = null
            if (callbackRegistered && audioManager != null) {
                runCatching { audioManager.unregisterAudioDeviceCallback(deviceCallback) }
                callbackRegistered = false
            }
            if (communicationDeviceHeld && audioManager != null) {
                runCatching { audioManager.clearCommunicationDevice() }
                communicationDeviceHeld = false
            } else if (audioManager != null) {
                runCatching { audioManager.clearCommunicationDevice() }
            }
            val inventory = inspectDeviceInventory()
            controller.evaluate(
                candidates = inventory.descriptors,
                bluetoothPermissionGranted = hasBluetoothConnectPermission(),
                communicationApplier = null,
                trackDisconnect = false,
            )
        }
    }

    fun formatRoutedDevice(device: AudioDeviceInfo?): String {
        val currentState = state.value
        if (device == null) return currentState.shortRouteLabel
        val kind = AudioInputRoutingPolicy.classifyDeviceType(device.type)
        val rawName = runCatching { device.productName?.toString()?.trim().orEmpty() }.getOrDefault("")
        val resolvedName = when {
            kind == AudioInputKind.BUILTIN_MIC -> "手机内置麦克风"
            rawName.isNotEmpty() -> rawName
            currentState.activeKind == kind -> currentState.activeDeviceName
            else -> ""
        }
        return AudioInputRoutingPolicy.formatShortRoute(kind, resolvedName)
    }

    private data class DeviceInventory(
        val descriptors: List<AudioInputDeviceDescriptor>,
        val commDevicesById: Map<Int, AudioDeviceInfo>,
        val inputDevicesById: Map<Int, AudioDeviceInfo>,
        val builtinInputDevice: AudioDeviceInfo?,
    )

    private fun inspectDeviceInventory(): DeviceInventory {
        val am = audioManager ?: return DeviceInventory(emptyList(), emptyMap(), emptyMap(), null)
        val commDevices = runCatching { am.availableCommunicationDevices }.getOrDefault(emptyList())
        val inputDevices = runCatching { am.getDevices(AudioManager.GET_DEVICES_INPUTS).toList() }.getOrDefault(emptyList())

        val commById = LinkedHashMap<Int, AudioDeviceInfo>()
        for (d in commDevices) commById[d.id] = d

        val inputById = LinkedHashMap<Int, AudioDeviceInfo>()
        var builtinInput: AudioDeviceInfo? = null
        for (d in inputDevices) {
            inputById[d.id] = d
            if (d.type == AudioDeviceInfo.TYPE_BUILTIN_MIC && builtinInput == null) {
                builtinInput = d
            }
        }

        val descriptorsById = LinkedHashMap<Int, AudioInputDeviceDescriptor>()
        for (d in commDevices) {
            val kind = AudioInputRoutingPolicy.classifyDeviceType(d.type)
            if (kind.isExternal) {
                val name = runCatching { d.productName?.toString()?.trim().orEmpty() }.getOrDefault("")
                descriptorsById[d.id] = AudioInputDeviceDescriptor(
                    id = d.id,
                    kind = kind,
                    displayName = name,
                    isCommunicationCapable = true,
                )
            }
        }
        for (d in inputDevices) {
            val kind = AudioInputRoutingPolicy.classifyDeviceType(d.type)
            if (kind.isExternal || kind == AudioInputKind.BUILTIN_MIC) {
                val existing = descriptorsById[d.id]
                val name = runCatching { d.productName?.toString()?.trim().orEmpty() }.getOrDefault("")
                if (existing == null) {
                    descriptorsById[d.id] = AudioInputDeviceDescriptor(
                        id = d.id,
                        kind = kind,
                        displayName = name,
                        isCommunicationCapable = commById.containsKey(d.id),
                    )
                } else if (existing.displayName.isBlank() && name.isNotBlank()) {
                    descriptorsById[d.id] = existing.copy(displayName = name)
                }
            }
        }
        return DeviceInventory(
            descriptors = descriptorsById.values.toList(),
            commDevicesById = commById,
            inputDevicesById = inputById,
            builtinInputDevice = builtinInput,
        )
    }

    private fun applyHardwareRoutingLocked(
        target: AudioInputDeviceDescriptor?,
        inventory: DeviceInventory,
        recorder: AudioRecord,
    ): Boolean {
        val am = audioManager ?: return false
        if (target == null || target.kind == AudioInputKind.BUILTIN_MIC) {
            runCatching { am.clearCommunicationDevice() }
            communicationDeviceHeld = false
            runCatching { recorder.setPreferredDevice(inventory.builtinInputDevice) }
            return true
        }
        if (target.kind.isBluetooth && !hasBluetoothConnectPermission()) {
            runCatching { am.clearCommunicationDevice() }
            communicationDeviceHeld = false
            runCatching { recorder.setPreferredDevice(inventory.builtinInputDevice) }
            return false
        }
        val commDevice = inventory.commDevicesById[target.id]
        if (commDevice != null) {
            val ok = runCatching { am.setCommunicationDevice(commDevice) }.getOrDefault(false)
            if (!ok) {
                runCatching { am.clearCommunicationDevice() }
                communicationDeviceHeld = false
                runCatching { recorder.setPreferredDevice(inventory.builtinInputDevice) }
                return false
            }
            communicationDeviceHeld = true
            val matchingInput = inventory.inputDevicesById[target.id]
                ?: inventory.inputDevicesById.values.firstOrNull {
                    AudioInputRoutingPolicy.classifyDeviceType(it.type) == target.kind
                }
            if (matchingInput != null) {
                runCatching { recorder.setPreferredDevice(matchingInput) }
            }
            return true
        }
        val inputDevice = inventory.inputDevicesById[target.id]
        if (inputDevice != null) {
            runCatching { am.clearCommunicationDevice() }
            communicationDeviceHeld = false
            return runCatching { recorder.setPreferredDevice(inputDevice) }.getOrDefault(false)
        }
        return false
    }

    companion object {
        private const val PREFS_NAME = "audio-input-routing"
        private const val KEY_PREFERENCE = "preference"
    }
}

object AudioInputRouterRepository {
    private val lock = Any()

    @Volatile
    private var instance: AudioInputRouter? = null

    fun get(context: Context): AudioInputRouter = instance ?: synchronized(lock) {
        instance ?: AudioInputRouter(context.applicationContext).also { instance = it }
    }
}

enum class AudioReadFailureAction {
    CONTINUE_ZERO_GLITCH,
    RECOVER_HOT_SWAP,
    STOP_UNAVAILABLE,
}

/**
 * Pure-JVM testable bounded recovery controller for transient `AudioRecord.read()` failures
 * during Bluetooth SCO / BLE headset hot-swap or audio HAL route handoff.
 * Prevents abrupt session termination on single headset disconnects while strictly bounding
 * rebuild frequency so broken hardware can never spin-loop.
 */
class AudioReadRecoveryTracker(
    private val maxRecoveriesInWindow: Int = DEFAULT_MAX_RECOVERIES,
    private val windowMs: Long = DEFAULT_WINDOW_MS,
    private val maxConsecutiveZeroReads: Int = DEFAULT_MAX_ZERO_READS,
) {
    private val recoveryTimestamps = ArrayDeque<Long>()
    private var consecutiveZeroReads = 0

    fun recordSuccessfulRead() {
        consecutiveZeroReads = 0
    }

    fun evaluateReadResult(readResult: Int, nowMs: Long): AudioReadFailureAction {
        if (readResult > 0) {
            consecutiveZeroReads = 0
            return AudioReadFailureAction.CONTINUE_ZERO_GLITCH
        }
        if (readResult == 0) {
            consecutiveZeroReads++
            if (consecutiveZeroReads < maxConsecutiveZeroReads) {
                return AudioReadFailureAction.CONTINUE_ZERO_GLITCH
            }
            consecutiveZeroReads = 0
            return tryConsumeRecoveryBudget(nowMs)
        }
        consecutiveZeroReads = 0
        val isTransientRouteError = readResult == AudioRecord.ERROR_DEAD_OBJECT ||
            readResult == AudioRecord.ERROR_INVALID_OPERATION
        if (!isTransientRouteError) {
            return AudioReadFailureAction.STOP_UNAVAILABLE
        }
        return tryConsumeRecoveryBudget(nowMs)
    }

    /**
     * Shares the bounded recovery window with [SilentRouteDisconnectDetector] so a silent-PCM
     * Bluetooth SCO teardown can trigger hot-swap without ever spin-looping on broken hardware.
     */
    fun requestExternalRouteRecovery(nowMs: Long): AudioReadFailureAction =
        tryConsumeRecoveryBudget(nowMs)

    private fun tryConsumeRecoveryBudget(nowMs: Long): AudioReadFailureAction {
        while (recoveryTimestamps.isNotEmpty() && nowMs - recoveryTimestamps.first() > windowMs) {
            recoveryTimestamps.removeFirst()
        }
        if (recoveryTimestamps.size >= maxRecoveriesInWindow) {
            return AudioReadFailureAction.STOP_UNAVAILABLE
        }
        recoveryTimestamps.addLast(nowMs)
        return AudioReadFailureAction.RECOVER_HOT_SWAP
    }

    companion object {
        const val DEFAULT_MAX_RECOVERIES = 2
        const val DEFAULT_WINDOW_MS = 15_000L
        const val DEFAULT_MAX_ZERO_READS = 3
    }
}

/**
 * Pure-JVM testable detector for Android 12-15 OEM HALs where a Bluetooth SCO / BLE headset
 * disconnect causes `AudioRecord.read()` to keep returning `read == 512` of all-zero PCM frames
 * instead of `ERROR_DEAD_OBJECT`.
 *
 * Armed ONLY when [AudioInputRouter] reports an external disconnect fallback during active capture.
 * Immediately disarms on any non-zero PCM sample (`peakAbs > 0`) or after [observationWindowMs].
 * Trips at most once per disconnect after [silentThresholdSamples] (~960ms) of consecutive all-zero
 * PCM so `CaptureService` proactively hot-swaps onto the phone built-in mic without losing capture.
 */
class SilentRouteDisconnectDetector(
    private val silentThresholdSamples: Long = DEFAULT_SILENT_THRESHOLD_SAMPLES,
    private val observationWindowMs: Long = DEFAULT_OBSERVATION_WINDOW_MS,
) {
    private val lock = Any()
    private var armedAtMs: Long = -1L
    private var consecutiveZeroSamples: Long = 0L

    val isArmed: Boolean
        get() = synchronized(lock) { armedAtMs >= 0L }

    fun armOnExternalDisconnect(nowMs: Long) = synchronized(lock) {
        armedAtMs = nowMs
        consecutiveZeroSamples = 0L
    }

    fun reset() = synchronized(lock) {
        armedAtMs = -1L
        consecutiveZeroSamples = 0L
    }

    fun observeFrame(peakAbs: Int, sampleCount: Int, nowMs: Long): Boolean = synchronized(lock) {
        if (armedAtMs < 0L) return@synchronized false
        if (nowMs - armedAtMs > observationWindowMs) {
            armedAtMs = -1L
            consecutiveZeroSamples = 0L
            return@synchronized false
        }
        if (peakAbs > 0) {
            // Live audio is already flowing on the fallback route; no forced rebuild needed.
            armedAtMs = -1L
            consecutiveZeroSamples = 0L
            return@synchronized false
        }
        consecutiveZeroSamples += sampleCount.coerceAtLeast(0).toLong()
        if (consecutiveZeroSamples >= silentThresholdSamples) {
            armedAtMs = -1L
            consecutiveZeroSamples = 0L
            return@synchronized true
        }
        false
    }

    companion object {
        const val DEFAULT_SILENT_THRESHOLD_SAMPLES = 10_240L // 640 ms @ 16 kHz (20 x 512 frames; completes + 220ms swap under 1000ms hangover)
        const val DEFAULT_OBSERVATION_WINDOW_MS = 5_000L
    }
}
