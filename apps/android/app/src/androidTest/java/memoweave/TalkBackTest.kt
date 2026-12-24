package memoweave

import android.Manifest
import android.app.UiAutomation
import android.accessibilityservice.AccessibilityServiceInfo
import android.content.Intent
import android.graphics.Rect
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.accessibility.*
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import memoweave.capture.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.FileInputStream

/** Actual installed TalkBack remains enabled; no UiAutomator connection suppresses its touch exploration. */
@RunWith(AndroidJUnit4::class)
class TalkBackTest {
    @Test fun talkBackFocusAndDoubleTapCanStartPauseAndStopAtLargeFont() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val context=instrumentation.targetContext
        val automation=instrumentation.getUiAutomation(UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES)
        fun shell(command:String)=automation.executeShellCommand(command).use {fd->FileInputStream(fd.fileDescriptor).bufferedReader().use {it.readText()}}
        val oldServices=shell("settings get secure enabled_accessibility_services").trim();val oldEnabled=shell("settings get secure accessibility_enabled").trim();val oldFont=shell("settings get system font_scale").trim()
        val audio=context.getSystemService(android.media.AudioManager::class.java);val oldMusic=audio.getStreamVolume(3);val oldAccessibility=audio.getStreamVolume(10)
        val component="com.google.android.marvin.talkback/com.google.android.marvin.talkback.TalkBackService"
        fun await(predicate:()->Boolean){val end=SystemClock.elapsedRealtime()+12000;while(!predicate()&&SystemClock.elapsedRealtime()<end)SystemClock.sleep(40);assertTrue(predicate())}
        fun find(root:AccessibilityNodeInfo?,label:String):AccessibilityNodeInfo? {if(root==null)return null;if(root.text?.toString()==label)return root;for(i in 0 until root.childCount)find(root.getChild(i),label)?.let {return it};return null}
        fun tap(x:Float,y:Float) {val at=SystemClock.uptimeMillis();val down=MotionEvent.obtain(at,at,MotionEvent.ACTION_DOWN,x,y,0);down.source=InputDevice.SOURCE_TOUCHSCREEN;automation.injectInputEvent(down,true);down.recycle();SystemClock.sleep(35);val up=MotionEvent.obtain(at,SystemClock.uptimeMillis(),MotionEvent.ACTION_UP,x,y,0);up.source=InputDevice.SOURCE_TOUCHSCREEN;automation.injectInputEvent(up,true);up.recycle()}
        fun activate(label:String) {
            var node=find(automation.rootInActiveWindow,label)
            if(node==null){
                val labels=mutableListOf<String>();fun visit(root:AccessibilityNodeInfo?){if(root==null||labels.size>=100)return;if(root.text!=null)labels+=root.text.toString();for(i in 0 until root.childCount)visit(root.getChild(i))};visit(automation.rootInActiveWindow)
                instrumentation.sendStatus(2,android.os.Bundle().apply {putString("talkback_diagnostic","package=${automation.rootInActiveWindow?.packageName}; labels=$labels")})
            }
            assertNotNull("TalkBack target $label",node);while(!node!!.isClickable&&node.parent!=null)node=node.parent
            node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_ON_SCREEN.id);SystemClock.sleep(300)
            node=find(automation.rootInActiveWindow,label);while(!node!!.isClickable&&node.parent!=null)node=node.parent
            node.performAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);SystemClock.sleep(200)
            val bounds=Rect();node.getBoundsInScreen(bounds);assertFalse(bounds.isEmpty)
            tap(bounds.exactCenterX(),bounds.exactCenterY());SystemClock.sleep(80);tap(bounds.exactCenterX(),bounds.exactCenterY())
        }
        try {
            shell("cmd media_session volume --stream 3 --set 0");shell("cmd media_session volume --stream 10 --set 0")
            shell("svc wifi disable");shell("svc data disable")
            automation.grantRuntimePermission(context.packageName,Manifest.permission.RECORD_AUDIO);automation.grantRuntimePermission(context.packageName,Manifest.permission.POST_NOTIFICATIONS)
            shell("settings put secure enabled_accessibility_services $component");shell("settings put secure accessibility_enabled 1");shell("settings put system font_scale 1.5")
            val manager=context.getSystemService(AccessibilityManager::class.java)
            await{manager.isTouchExplorationEnabled && manager.getEnabledAccessibilityServiceList(AccessibilityServiceInfo.FEEDBACK_SPOKEN).any {it.id.contains("talkback",true)}}
            shell("input keyevent 224");shell("input keyevent 82");context.startActivity(Intent(context,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));SystemClock.sleep(1800)
            // First-run TalkBack tutorial, when present, is dismissed with the system Back action.
            if(find(automation.rootInActiveWindow,"开始收音")==null){automation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK);context.startActivity(Intent(context,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));SystemClock.sleep(800)}
            activate(if(CaptureState.state.value.phase==CapturePhase.Paused)"继续收音" else "开始收音");await {CaptureState.captureOpen.get()};activate("暂停收音");await {CaptureState.state.value.phase==CapturePhase.Paused};SystemClock.sleep(400);activate("继续收音");await {CaptureState.captureOpen.get()};activate("停止收音");await {CaptureState.state.value.phase==CapturePhase.Stopped}
            instrumentation.addResults(android.os.Bundle().apply {putString("talkback_metrics","AND_TALKBACK actual_service=true touch_exploration=true real_double_tap_start_pause_resume_stop=true font_scale=1.5 offline=true speech_intelligibility_not_evaluated=true")})
        }finally {
            CaptureService.stopFromRemote(context);context.stopService(Intent(context,CaptureService::class.java))
            if(oldServices=="null")shell("settings delete secure enabled_accessibility_services") else shell("settings put secure enabled_accessibility_services $oldServices")
            if(oldEnabled=="null")shell("settings delete secure accessibility_enabled") else shell("settings put secure accessibility_enabled $oldEnabled")
            shell("settings put system font_scale $oldFont");shell("svc wifi enable");shell("svc data enable")
            shell("cmd media_session volume --stream 3 --set $oldMusic");shell("cmd media_session volume --stream 10 --set $oldAccessibility")
        }
    }
}
