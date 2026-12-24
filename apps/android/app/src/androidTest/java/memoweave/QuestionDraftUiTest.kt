package memoweave

import android.Manifest
import android.content.Intent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.*
import memoweave.capture.*
import memoweave.ui.chat.QuestionDraftStore
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

/** Explicit public-test question. The host force-stops between the two methods. */
@RunWith(AndroidJUnit4::class)
class QuestionDraftUiTest {
    private val instrumentation=InstrumentationRegistry.getInstrumentation()
    private val context=instrumentation.targetContext
    private val device=UiDevice.getInstance(instrumentation)
    private fun find(selector:BySelector):UiObject2=device.wait(Until.findObject(selector),10000)?:throw AssertionError("Missing draft UI: $selector")
    private fun tap(text:String){repeat(3){try{val candidate=device.wait(Until.findObject(By.text(text)),8000);if(candidate!=null)candidate.click() else {UiScrollable(UiSelector().scrollable(true)).scrollIntoView(UiSelector().text(text));find(By.text(text)).click()};device.waitForIdle();return}catch(stale:StaleObjectException){if(it==2)throw stale}}}
    private fun open(){device.wakeUp();device.pressMenu();context.startActivity(Intent(context,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK));device.waitForIdle()}
    @Test fun savePublicQuestionPauseAndSwitchWithoutDispatch() {
        val existing=QuestionDraftStore(context).load()
        if(existing?.text==TEXT)QuestionDraftStore(context).delete(existing.revision)
        else assertNull("Refuse to overwrite any non-test draft",existing)
        instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.RECORD_AUDIO)
        instrumentation.uiAutomation.grantRuntimePermission(context.packageName,Manifest.permission.POST_NOTIFICATIONS)
        open();tap("开始收音");find(By.text("暂停收音"));tap("对话")
        val field=find(By.clazz("android.widget.EditText"));assertTrue(field.isEnabled);field.text=TEXT
        if(device.executeShellCommand("dumpsys input_method").contains("mInputShown=true"))device.pressBack()
        device.waitForIdle()
        tap("保存未发送草稿");find(By.text("草稿已保存在这部手机，尚未发送"));assertEquals(TEXT,QuestionDraftStore(context).load()!!.text)
        tap("暂停收音");find(By.text("继续收音"));assertEquals(CapturePhase.Paused,CaptureState.state.value.phase)
        val frames=CaptureState.state.value.sampleFrames
        tap("时间线");tap("对话");assertEquals(TEXT,find(By.clazz("android.widget.EditText")).text)
        assertEquals(frames,CaptureState.state.value.sampleFrames);assertFalse(CaptureState.captureOpen.get())
        val previous=device.executeShellCommand("settings get global wifi_on").trim()
        try{device.executeShellCommand("svc wifi disable");device.executeShellCommand("svc wifi enable");assertEquals(TEXT,QuestionDraftStore(context).load()!!.text);assertFalse(CaptureState.captureOpen.get())}
        finally{device.executeShellCommand("svc wifi ${if(previous=="1"||previous=="2")"enable" else "disable"}")}
        instrumentation.addResults(android.os.Bundle().apply {putString("draft_stage","saved_public_question=true actual_pause=true tabs_preserved=true reconnect_no_capture=true remote_request_capability=false")})
    }
    @Test fun recoverPublicDraftAfterHostForceStopAndDeleteExplicitly() {
        assertEquals(TEXT,QuestionDraftStore(context).load()!!.text);open();assertFalse(CaptureState.captureOpen.get());tap("对话")
        assertEquals(TEXT,find(By.clazz("android.widget.EditText")).text)
        find(By.text("已恢复本机未发送草稿"));assertFalse(CaptureState.captureOpen.get())
        assertTrue(device.hasObject(By.textContains("连接恢复后也不会自动发送")))
        tap("删除本机草稿");find(By.text("本机草稿已删除"));assertNull(QuestionDraftStore(context).load());assertFalse(CaptureState.captureOpen.get())
        instrumentation.addResults(android.os.Bundle().apply {putString("draft_stage","actual_process_restart=true saved_draft_preserved=true auto_send=false auto_capture=false explicit_delete=true")})
    }
    companion object {const val TEXT="公开测试草稿：继续核对灯塔预算，尚未发送。MW_DRAFT_UI_20261114"}
}
