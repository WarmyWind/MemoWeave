package memoweave

import android.accessibilityservice.AccessibilityServiceInfo
import android.app.Instrumentation
import android.app.KeyguardManager
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import androidx.test.uiautomator.UiDevice
import memoweave.capture.CaptureState

internal fun openReplayActivity(instrumentation: Instrumentation): MainActivity {
    val app = instrumentation.targetContext
    check(app.packageName in setOf("org.memoweave.app", "org.memoweave.app.devicelab"))
    check(!app.getSystemService(KeyguardManager::class.java).isDeviceLocked) { "The test device is locked" }
    val ui = UiDevice.getInstance(instrumentation)
    ui.wakeUp()
    val automation = instrumentation.uiAutomation
    automation.serviceInfo = automation.serviceInfo.apply {
        flags = flags or AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
    }
    val result = ui.executeShellCommand("am start -W -n ${app.packageName}/memoweave.MainActivity")
    check(!result.contains("Error:")) { "The Android activity could not start" }
    val end = SystemClock.elapsedRealtime() + 10_000
    do {
        var resumed: MainActivity? = null
        instrumentation.runOnMainSync {
            resumed = ActivityLifecycleMonitorRegistry.getInstance().getActivitiesInStage(Stage.RESUMED)
                .filterIsInstance<MainActivity>().firstOrNull { !it.isFinishing && !it.isDestroyed }
        }
        if (resumed != null && CaptureState.state.value.cacheReady) return requireNotNull(resumed)
        SystemClock.sleep(100)
    } while (SystemClock.elapsedRealtime() < end)
    error("The test app did not reach the resumed activity state")
}

/** Click through Android's accessibility action in the owned test application. */
internal fun activateReplayNode(
    instrumentation: Instrumentation,
    label: String,
    description: Boolean = false,
): Boolean {
    val app = instrumentation.targetContext.packageName
    fun matching(node: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        if (node.packageName?.toString() != app) return null
        val value = if (description) node.contentDescription else node.text
        if (value?.toString() == label) return node
        for (index in 0 until node.childCount) {
            val child = node.getChild(index) ?: continue
            matching(child)?.let { return it }
        }
        return null
    }
    val automation = instrumentation.uiAutomation
    val roots = listOfNotNull(automation.rootInActiveWindow) + automation.windows.mapNotNull { it.root }
    for (root in roots.filter { it.packageName?.toString() == app }) {
        var node = matching(root)
        repeat(8) {
            val current = node ?: return@repeat
            if (current.packageName?.toString() != app) return@repeat
            if (current.isEnabled && current.isVisibleToUser &&
                current.actionList.any { it.id == AccessibilityNodeInfo.ACTION_CLICK } &&
                current.performAction(AccessibilityNodeInfo.ACTION_CLICK)
            ) {
                return true
            }
            node = current.parent
        }
    }
    return false
}
