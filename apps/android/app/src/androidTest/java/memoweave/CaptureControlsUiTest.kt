package memoweave

import android.Manifest
import android.app.KeyguardManager
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.*
import memoweave.capture.*
import memoweave.contracts.*
import memoweave.sync.*
import memoweave.syncwire.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.time.Instant

@RunWith(AndroidJUnit4::class)
class CaptureControlsUiTest {
    private val instrumentation=InstrumentationRegistry.getInstrumentation();private val context=instrumentation.targetContext;private val device=UiDevice.getInstance(instrumentation)
    private fun await(predicate: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + 10000
        do {
            if (predicate()) return
            SystemClock.sleep(20)
        } while (SystemClock.elapsedRealtime() < deadline)
        fail("state=${CaptureState.state.value} capture_open=${CaptureState.captureOpen.get()}")
    }
    private fun open(){device.wakeUp();context.startActivity(Intent(context,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));device.waitForIdle()}
    private fun begin() {
        open()
        val previous = CaptureState.state.value
        val label = if (previous.phase == CapturePhase.Paused) "继续收音" else "开始收音"
        val button = device.wait(Until.findObject(By.text(label).enabled(true)), 7000)
        assertNotNull(button)
        button.click()
        await {
            val capture = CaptureState.state.value
            CaptureState.captureOpen.get() && capture.startedElapsedMs != null &&
                capture.startedElapsedMs != previous.startedElapsedMs &&
                capture.sampleFrames >= 512
        }
    }
    private fun notifyAction(label: String, locked: Boolean): Long {
        device.openNotification()
        val title = By.text(java.util.regex.Pattern.compile("织记(?: · 收音状态|正在运行)"))
        val rowSelector = By.res("com.android.systemui", "expandableNotificationRow").hasDescendant(title)
        var row = device.wait(Until.findObject(rowSelector), 6000)
        var button = row?.findObject(By.text(label))
        val expander = row?.findObject(By.res("android", "expand_button"))
        if (button == null && expander != null) {
            expander.click()
            row = device.wait(Until.findObject(rowSelector), 4000)
            button = row?.wait(Until.findObject(By.text(label)), 4000)
        }
        if (button == null) {
            val bytes = java.io.ByteArrayOutputStream()
            device.dumpWindowHierarchy(bytes)
            instrumentation.sendStatus(2, android.os.Bundle().apply {
                putString("notification_diagnostic", bytes.toString("UTF-8"))
            })
            device.takeScreenshot(java.io.File(context.cacheDir, "control-notification-failure.png"))
            throw AssertionError("Missing capture notification action $label, locked=$locked")
        }
        val started = SystemClock.elapsedRealtime()
        button.click()
        return started
    }
    private fun pinUnlock(){
        device.wakeUp();device.pressHome();device.pressMenu()
        if(!context.getSystemService(KeyguardManager::class.java).isKeyguardLocked)return
        var entry=device.wait(Until.findObject(By.res("com.android.systemui","pinEntry")),2000)
        if(entry==null){device.swipe(device.displayWidth/2,device.displayHeight-150,device.displayWidth/2,200,20);entry=device.wait(Until.findObject(By.res("com.android.systemui","pinEntry")),4000)}
        if(entry==null){val bytes=java.io.ByteArrayOutputStream();device.dumpWindowHierarchy(bytes);instrumentation.sendStatus(2,android.os.Bundle().apply {putString("unlock_diagnostic",bytes.toString("UTF-8"))})}
        assertNotNull(entry)
        for(digit in "193746"){val key=device.wait(Until.findObject(By.res("com.android.systemui","key$digit")),2000);assertNotNull(key);key.click()}
        device.findObject(By.res("com.android.systemui","key_enter"))?.click()?:device.pressEnter()
        await {!context.getSystemService(KeyguardManager::class.java).isKeyguardLocked}
    }
    @Test fun actualAppNotificationAndLockedNotificationPauseStopEachFiveRounds() {
        instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.RECORD_AUDIO);instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.POST_NOTIFICATIONS)
        device.wakeUp();device.pressMenu();var actions=0
        var testPinSet = false
        val oldSilent=device.executeShellCommand("settings get secure lock_screen_show_silent_notifications").trim()
        val oldLockTimeout=device.executeShellCommand("settings get secure lock_screen_lock_after_timeout").trim()
        try {
            val selected=InstrumentationRegistry.getArguments().getString("control-entry")
            val modes=selected?.let {listOf(it)}?:listOf("app","notification","locked")
            for(mode in modes) {
                if (mode == "locked") {
                    device.executeShellCommand("settings put secure lock_screen_show_silent_notifications 1")
                    device.executeShellCommand("settings put secure lock_screen_lock_after_timeout 0")
                    assertTrue(device.executeShellCommand("locksettings set-pin 193746").contains("set"))
                    testPinSet = true
                }
                repeat(5) {
                    for(stop in listOf(false,true)) {
                        instrumentation.sendStatus(2,android.os.Bundle().apply {putString("control_case","mode=$mode completed_actions=$actions next_stop=$stop")})
                        begin()
                        if(mode=="locked"){device.sleep();device.wakeUp();assertTrue(context.getSystemService(KeyguardManager::class.java).isKeyguardLocked)}
                        val start=if(mode=="app"){val started=SystemClock.elapsedRealtime();device.findObject(By.text(if(stop)"停止收音" else "暂停收音")).click();started} else notifyAction(if(stop)"停止" else "暂停", mode=="locked")
                        await {if(stop)CaptureState.state.value.phase==CapturePhase.Stopped else CaptureState.state.value.phase==CapturePhase.Paused}
                        assertFalse(CaptureState.captureOpen.get());val samples=CaptureState.state.value.sampleFrames;SystemClock.sleep(70);assertEquals(samples,CaptureState.state.value.sampleFrames)
                        assertTrue(SystemClock.elapsedRealtime()-start<5000);actions++
                        if(mode=="locked")pinUnlock() else device.pressBack()
                        val notifications=context.getSystemService(NotificationManager::class.java).activeNotifications
                        for(n in notifications)assertFalse(n.notification.extras.toString().contains("PRIVATE_BUSINESS_CANARY"))
                    }
                }
                if (mode == "locked") {
                    device.executeShellCommand("locksettings clear --old 193746")
                    testPinSet = false
                }
            }
            instrumentation.addResults(android.os.Bundle().apply {putString("ui_control_metrics","AND_UI_CONTROLS entries=${modes.joinToString(",")} pause_rounds_per_entry=5 stop_rounds_per_entry=5 actions=$actions actual_audio_record=true post_stop_samples=0 public_notification_business_text=0")})
        }finally {
            CaptureService.stopFromRemote(context);context.stopService(Intent(context,CaptureService::class.java))
            if (device.hasObject(By.res("com.android.systemui", "notification_panel"))) device.pressBack()
            if (testPinSet) {
                runCatching { pinUnlock() }
                device.executeShellCommand("locksettings clear --old 193746")
            }
            if(oldSilent=="null")device.executeShellCommand("settings delete secure lock_screen_show_silent_notifications") else device.executeShellCommand("settings put secure lock_screen_show_silent_notifications $oldSilent")
            if(oldLockTimeout=="null")device.executeShellCommand("settings delete secure lock_screen_lock_after_timeout") else device.executeShellCommand("settings put secure lock_screen_lock_after_timeout $oldLockTimeout")
        }
    }
    @Test fun duplicateActiveControlDoesNotInterruptLiveAudioAndNewPauseActuallyStopsIt() {
        instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.RECORD_AUDIO);instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.POST_NOTIFICATIONS)
        device.wakeUp();device.pressMenu();val previous=PhoneControls.current(context).version;val boot=PhoneIds.boot(context);val sourceId="phone-microphone:${PhoneIds.device(context)}"
        val active=SyncBody.ControlSnapshot(ControlVersion(Epochs(previous.epochs.deletion,previous.epochs.policy+1),previous.version+1),emptyList(),listOf(SourceControl(TimeMark("UTC",0,Instant.now().plusSeconds(300).toString()),DesiredState.ACTIVE,sourceId)))
        val clock=ClockEstimate(0,1,SystemClock.elapsedRealtime(),boot);val hash=ManifestCodec.snapshotHash(active)
        try {
            PhoneControls.apply(context,active,hash,clock){};begin();val before=CaptureState.state.value.sampleFrames
            repeat(5){val ack=PhoneControls.apply(context,active,hash,clock){};assertEquals(ObservedState.ACTIVE,ack.positions.single().observed);assertTrue(CaptureState.captureOpen.get())}
            await {CaptureState.state.value.sampleFrames>before}
            val startedBeforeRevision = CaptureState.state.value.startedElapsedMs
            val previousDeadline = requireNotNull(PhoneControls.current(context).activeUntilElapsedMs)
            val revised = active.copy(control = active.control.copy(version = active.control.version + 1))
            val revisedClock = clock.copy(offsetMs = clock.offsetMs - 1000)
            val revisedAck = PhoneControls.apply(context, revised, ManifestCodec.snapshotHash(revised), revisedClock) {}
            assertEquals(ObservedState.ACTIVE, revisedAck.positions.single().observed)
            assertEquals(startedBeforeRevision, CaptureState.state.value.startedElapsedMs)
            assertTrue(requireNotNull(PhoneControls.current(context).activeUntilElapsedMs) <= previousDeadline)
            val afterRevision = CaptureState.state.value.sampleFrames
            await { CaptureState.state.value.sampleFrames > afterRevision }
            val pause=active.copy(control=ControlVersion(Epochs(previous.epochs.deletion,previous.epochs.policy+2),previous.version+3),sources=listOf(SourceControl(null,DesiredState.PAUSED,sourceId)))
            val started=SystemClock.elapsedRealtime();val ack=PhoneControls.apply(context,pause,ManifestCodec.snapshotHash(pause),clock){};val latency=SystemClock.elapsedRealtime()-started
            assertFalse(CaptureState.captureOpen.get());assertEquals(ObservedState.PAUSED,ack.positions.single().observed);assertNotNull(ack.positions.single().stopped_at)
            instrumentation.addResults(android.os.Bundle().apply {putString("live_control_metrics","AND_LIVE_CONTROL repeated_active_acks=5 revision_only_ack=1 capture_interruptions=0 real_pause_stopped=true pause_ms=$latency")})
        }finally{
            context.getSharedPreferences("remote-controls",Context.MODE_PRIVATE).edit().clear().commit()
            // Instrumentation-only isolation of the process cache after restoring this test's private preferences.
            val field=PhoneControls::class.java.getDeclaredField("states");field.isAccessible=true;(field.get(PhoneControls) as MutableMap<*,*>).clear()
            CaptureService.stopFromRemote(context);context.stopService(Intent(context,CaptureService::class.java))
        }
    }
    private fun findNode(root:AccessibilityNodeInfo?,text:String):AccessibilityNodeInfo? {
        if(root==null)return null
        if(root.text?.toString()==text)return root
        for(i in 0 until root.childCount)findNode(root.getChild(i),text)?.let {return it};return null
    }
    @Test fun largeFontAndActualSystemAccessibilityServiceCanReachCaptureControls() {
        instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.RECORD_AUDIO);instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.POST_NOTIFICATIONS)
        val old=device.executeShellCommand("settings get system font_scale").trim()
        try {
            device.executeShellCommand("settings put system font_scale 1.5");device.wakeUp();device.pressMenu();open();SystemClock.sleep(500)
            fun action(label:String) {
                var node=findNode(instrumentation.uiAutomation.rootInActiveWindow,label)
                if(node==null){device.swipe(device.displayWidth/2,device.displayHeight-150,device.displayWidth/2,200,20);node=findNode(instrumentation.uiAutomation.rootInActiveWindow,label)}
                assertNotNull("accessible $label",node);var button=node!!;while(!button.isClickable && button.parent!=null)button=button.parent
                button.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_ON_SCREEN.id);assertTrue(button.isEnabled);assertTrue(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            }
            action(if(CaptureState.state.value.phase==CapturePhase.Paused)"继续收音" else "开始收音");await {CaptureState.captureOpen.get()};action("暂停收音");await {CaptureState.state.value.phase==CapturePhase.Paused};device.waitForIdle();action("继续收音");await {CaptureState.captureOpen.get()};action("停止收音");await {CaptureState.state.value.phase==CapturePhase.Stopped}
            instrumentation.addResults(android.os.Bundle().apply {putString("a11y_metrics","AND_A11Y font_scale=1.5 actual_system_accessibility_service=true start_pause_resume_stop_reachable=true talkback_speech_or_gesture_claim=false")})
        }finally{device.executeShellCommand("settings put system font_scale $old");CaptureService.stopFromRemote(context);context.stopService(Intent(context,CaptureService::class.java))}
    }
}
