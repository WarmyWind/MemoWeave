package memoweave

import android.Manifest
import android.content.*
import android.os.*
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.*
import memoweave.cache.AudioCache
import memoweave.capture.*
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID
import java.util.concurrent.atomic.AtomicReference

/** Real elapsed-time FGS + VAD run. Public PCM is a separate simulated input, never host microphone audio. */
@RunWith(AndroidJUnit4::class)
class EnduranceTest {
    @Test fun foregroundCaptureAndPublicLocalPipelineStayBoundedForRequestedWallTime() {
        val instrumentation=InstrumentationRegistry.getInstrumentation();val base=instrumentation.targetContext;val device=UiDevice.getInstance(instrumentation)
        val args=InstrumentationRegistry.getArguments();val minutes=args.getString("duration_minutes","480")!!.toInt();require(minutes in 1..480)
        val run=UUID.fromString(args.getString("run_id",UUID.randomUUID().toString())).toString()
        val progress=File(base.cacheDir,"endurance-$run.jsonl");val root=File(base.cacheDir,"endurance-public-$run").apply {mkdirs()};val prefix=root.name+"-"
        val scoped=object:ContextWrapper(base){override fun getApplicationContext():Context=this;override fun getNoBackupFilesDir()=root;override fun getSharedPreferences(name:String,mode:Int)=super.getSharedPreferences(prefix+name,mode)}
        fun record(value:JSONObject){FileOutputStream(progress,true).use {it.write((value.toString()+"\n").toByteArray());it.fd.sync()}}
        fun await(predicate:()->Boolean){val deadline=SystemClock.elapsedRealtime()+15000;while(!predicate()&&SystemClock.elapsedRealtime()<deadline)SystemClock.sleep(30);assertTrue("${CaptureState.state.value}",predicate())}
        val oldWifi=device.executeShellCommand("settings get global wifi_on").trim();val oldData=device.executeShellCommand("settings get global mobile_data").trim()
        val failure=AtomicReference<Exception?>(null);var simulated=0;var samplesStart=0L;var previousSamples=0L;var start=0L
        val rows=JSONArrayCounter()
        try {
            instrumentation.uiAutomation.grantRuntimePermission(base.packageName,Manifest.permission.RECORD_AUDIO);instrumentation.uiAutomation.grantRuntimePermission(base.packageName,Manifest.permission.POST_NOTIFICATIONS)
            device.wakeUp();device.pressMenu();base.startActivity(Intent(base,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));device.waitForIdle()
            val label=if(CaptureState.state.value.phase==CapturePhase.Paused)"继续收音" else "开始收音";val button=device.wait(Until.findObject(By.text(label).enabled(true)),10000);assertNotNull(button);button.click()
            await {CaptureState.captureOpen.get()&&CaptureState.state.value.sampleFrames>=512};start=SystemClock.elapsedRealtime();samplesStart=CaptureState.state.value.sampleFrames;previousSamples=samplesStart
            device.pressHome();device.sleep()
            record(JSONObject().put("kind","start").put("run_id",run).put("minutes",minutes).put("pid",Process.myPid()).put("host_microphone",false).put("public_input_separate_from_audio_record",true))
            var next=0L;var tick=0
            while(SystemClock.elapsedRealtime()-start<minutes*60000L) {
                val elapsed=SystemClock.elapsedRealtime()-start
                if(elapsed>=next) {
                    val state=CaptureState.state.value;assertTrue("capture stopped: $state",CaptureState.captureOpen.get());assertTrue(state.phase==CapturePhase.Recording||state.phase==CapturePhase.Quiet);assertTrue(state.sampleFrames>=previousSamples);previousSamples=state.sampleFrames
                    assertNull(failure.get())
                    if(tick%5==0) {
                        val bytes=instrumentation.context.assets.open("public/public-%02d.pcm".format(tick/5%8)).use {it.readBytes()};val buffer=ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN);val pcm=ShortArray(bytes.size/2){buffer.short};bytes.fill(0)
                        AudioPipeline(scoped){failure.compareAndSet(null,it)}.use {pipeline->
                            pipeline.beginAt(System.currentTimeMillis(),SystemClock.elapsedRealtime(),256);var from=0
                            while(from<pcm.size){val end=minOf(from+512,pcm.size);val frame=pcm.copyOfRange(from,end);pipeline.accept(frame,frame.size);frame.fill(0);from=end}
                        };pcm.fill(0);await {AudioPipeline.outstanding.get()==0};assertNull(failure.get());simulated++
                    }
                    val memory=Debug.MemoryInfo();Debug.getMemoryInfo(memory);val power=base.getSystemService(PowerManager::class.java)
                    record(JSONObject().put("kind","sample").put("elapsed_ms",elapsed).put("audio_frames",state.sampleFrames).put("phase",state.phase.name).put("route",state.route).put("heartbeat_age_ms",state.lastHeartbeatElapsedMs?.let {SystemClock.elapsedRealtime()-it}?:-1L).put("pss_kib",memory.totalPss).put("public_replays",simulated).put("public_saved",AudioCache(scoped).committedCount()).put("cache_bytes",AudioCache(scoped).bytesUsed()).put("doze",power.isDeviceIdleMode).put("interactive",power.isInteractive).put("encoder_outstanding",AudioPipeline.outstanding.get()))
                    rows.increment();next+=60000;tick++
                    // Actual emulator network and idle state changes; no app restart or covert capture recovery.
                    if(tick==90){device.executeShellCommand("svc wifi disable");device.executeShellCommand("svc data disable");record(JSONObject().put("kind","network_off").put("elapsed_ms",elapsed))}
                    if(tick==120){device.executeShellCommand("svc wifi enable");device.executeShellCommand("svc data enable");record(JSONObject().put("kind","network_on").put("elapsed_ms",elapsed))}
                    if(tick==180){val response=device.executeShellCommand("dumpsys deviceidle force-idle");record(JSONObject().put("kind","force_doze").put("elapsed_ms",elapsed).put("result",response.trim()))}
                    if(tick==210){device.executeShellCommand("dumpsys deviceidle unforce");record(JSONObject().put("kind","unforce_doze").put("elapsed_ms",elapsed))}
                }
                SystemClock.sleep(1000)
            }
            val elapsed=SystemClock.elapsedRealtime()-start;val frames=CaptureState.state.value.sampleFrames-samplesStart;val coverage=frames/16.0/elapsed;assertTrue("sample coverage=$coverage",coverage in .98..1.02)
            record(JSONObject().put("kind","complete").put("elapsed_ms",elapsed).put("coverage_by_audio_frames",coverage).put("public_replays",simulated).put("public_saved",AudioCache(scoped).committedCount()).put("samples",rows.count))
            instrumentation.addResults(Bundle().apply {putString("endurance_metrics","AND_ENDURANCE actual_wall_ms=$elapsed audio_record_frames=$frames coverage=$coverage samples=${rows.count} public_replays=$simulated actual_vad_opus_keystore=true host_microphone=false battery_claim=false")})
        }finally {
            CaptureService.stopFromRemote(base);base.stopService(Intent(base,CaptureService::class.java));device.executeShellCommand("dumpsys deviceidle unforce")
            device.executeShellCommand("svc wifi ${if(oldWifi=="1"||oldWifi=="2")"enable" else "disable"}");device.executeShellCommand("svc data ${if(oldData=="1")"enable" else "disable"}")
            for(name in listOf("capture-control","remote-controls","sync-receipts","device-identity"))scoped.getSharedPreferences(name,Context.MODE_PRIVATE).edit().clear().commit()
            check(root.parentFile==base.cacheDir && root.name=="endurance-public-$run");root.deleteRecursively()
        }
    }
    private class JSONArrayCounter {var count=0;fun increment(){count++}}
}
