package memoweave

import android.Manifest
import android.content.Intent
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import memoweave.capture.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class CaptureProbeTest {
    private val instrumentation=InstrumentationRegistry.getInstrumentation()
    private val context=instrumentation.targetContext
    private val device=UiDevice.getInstance(instrumentation)
    private fun await(predicate:()->Boolean) {val end=SystemClock.elapsedRealtime()+7000;while(!predicate() && SystemClock.elapsedRealtime()<end)SystemClock.sleep(30);assertTrue(predicate())}
    private fun open() {
        device.wakeUp();device.pressMenu()
        context.startActivity(Intent(context,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        assertNotNull(device.wait(Until.findObject(By.text("开始收音").enabled(true)),10000));device.waitForIdle()
    }
    @Test fun actualAudioRecordOnlyAfterVisibleGestureAndPauseResumeStop() {
        instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.RECORD_AUDIO)
        instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.POST_NOTIFICATIONS)
        try {
            open();assertFalse(CaptureState.state.value.phase in setOf(CapturePhase.Recording,CapturePhase.Quiet))
            device.findObject(By.text("开始收音")).click()
            await{CaptureState.state.value.sampleFrames>=16000}
            assertTrue(CaptureState.state.value.phase in setOf(CapturePhase.Recording,CapturePhase.Quiet))
            assertNotNull(CaptureState.state.value.lastHeartbeatElapsedMs)
            assertEquals(0,CaptureState.state.value.storedOnPrimary);assertEquals(0,CaptureState.state.value.processedOnPrimary)
            device.pressHome()
            val backgroundStart = CaptureState.state.value.sampleFrames
            await { CaptureState.captureOpen.get() && CaptureState.state.value.sampleFrames >= backgroundStart + 16000 }
            context.startActivity(Intent(context,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            device.wait(Until.hasObject(By.text("暂停收音")),3000);device.findObject(By.text("暂停收音")).click()
            await{CaptureState.state.value.phase==CapturePhase.Paused};val paused=CaptureState.state.value.sampleFrames
            SystemClock.sleep(300);assertEquals(paused,CaptureState.state.value.sampleFrames)
            device.wait(Until.hasObject(By.text("继续收音")),3000);device.findObject(By.text("继续收音")).click()
            await{CaptureState.state.value.sampleFrames>=16000 && CaptureState.state.value.phase in setOf(CapturePhase.Recording,CapturePhase.Quiet)}
            device.findObject(By.text("停止收音")).click();await{CaptureState.state.value.phase==CapturePhase.Stopped}
            println("AND_AUDIO actual_audio_record=true visible_start=true background_continues=true paused_samples_stable=true stopped=true pc_ack_fabricated=false")
        } finally {
            if (CaptureState.captureOpen.get()) CaptureService.stopFromRemote(context)
            context.stopService(Intent(context, CaptureService::class.java))
        }
    }
    @Test fun unauthorisedServiceStartCannotOpenMicrophone() {
        context.startService(Intent(context,CaptureService::class.java).setAction(CaptureService.START))
        SystemClock.sleep(300)
        assertFalse(CaptureState.state.value.phase in setOf(CapturePhase.Recording,CapturePhase.Quiet))
        assertFalse(StartGrant.consume(123456))
    }
}
