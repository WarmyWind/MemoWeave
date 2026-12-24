package memoweave

import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.hardware.display.DisplayManager
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Bundle
import android.os.PowerManager
import android.os.SystemClock
import android.view.Display
import android.view.accessibility.AccessibilityNodeInfo
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import memoweave.cache.AudioCache
import memoweave.capture.AudioPipeline
import memoweave.capture.CapturePhase
import memoweave.capture.CaptureService
import memoweave.capture.CaptureState
import memoweave.contracts.SourceRef
import memoweave.sync.ReceiptLedger
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.time.Instant

@RunWith(AndroidJUnit4::class)
class PhysicalScreenOffCaptureTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext
    private val device = UiDevice.getInstance(instrumentation)

    @Test fun physicalMicrophoneStoresSpeechWhileDisplayIsOff() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("physical-speaker-probe") == "public-fixture")
        assertEquals("org.memoweave.app.devicelab", context.packageName)
        val power = context.getSystemService(PowerManager::class.java)
        val displays = context.getSystemService(DisplayManager::class.java)
        val notifications = context.getSystemService(NotificationManager::class.java)
        val audio = context.getSystemService(AudioManager::class.java)
        assertTrue("Start with the test phone unlocked", power.isInteractive &&
            !context.getSystemService(KeyguardManager::class.java).isKeyguardLocked)
        assertFalse(context.getSharedPreferences("paired-host", Context.MODE_PRIVATE).contains("host"))
        assertFalse(CaptureState.captureOpen.get())
        assertTrue("Speaker media volume is muted", !audio.isStreamMute(AudioManager.STREAM_MUSIC))
        assertTrue(audio.getStreamVolume(AudioManager.STREAM_MUSIC) > 0)
        val speaker = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
            .first { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }

        val speech = instrumentation.context.assets.open("public/public-04.pcm").use { it.readBytes() }
        val fixtureHash = AudioCache.sha256(speech)
        assertEquals("e7d9e15abda430569078527f5e4d13eb52cc1aabf662d7576e9c00271608d723", fixtureHash)
        val playback = speech.copyOf(speech.size + SAMPLE_RATE * 2 * 12 / 10)
        val cache = AudioCache(context)
        val originalIds = cache.committedIds().toSet()
        val preroll = track(ByteArray(SAMPLE_RATE * 2), speaker)
        val player = track(playback, speaker)
        val result = JSONObject().put("fixture_pcm_sha256", fixtureHash)
        fun displayOff() = !power.isInteractive && displays.getDisplay(Display.DEFAULT_DISPLAY)?.state == Display.STATE_OFF
        var requestedAt: Long? = null
        try {
            val launched = device.executeShellCommand("am start -W -n ${context.packageName}/memoweave.MainActivity")
            assertTrue("Device Lab activity did not start", launched.contains("Status: ok"))
            requireNotNull(device.wait(Until.findObject(By.text("开始收音").enabled(true)), 8000)) {
                "The enabled capture action was not visible in Device Lab"
            }
            assertEquals(context.packageName, device.currentPackageName)
            assertEquals(AudioTrack.SUCCESS, preroll.setLoopPoints(0, SAMPLE_RATE, -1))
            preroll.play()
            await("built-in speaker selected", 2000) { preroll.routedDevice?.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
            requestedAt = SystemClock.elapsedRealtime()
            clickCaptureAction()
            await("built-in microphone producing frames", 5000) {
                val capture = CaptureState.state.value
                CaptureState.captureOpen.get() && capture.sampleFrames >= 512 && capture.route == "手机麦克风"
            }
            val start = requireNotNull(CaptureState.state.value.startedElapsedMs)
            val foreground = notifications.activeNotifications.single { it.id == CaptureService.NOTIFICATION }.notification
            assertTrue((foreground.flags and Notification.FLAG_FOREGROUND_SERVICE) != 0)
            val stop = foreground.actions.single { it.title.toString() == "停止" }.actionIntent

            device.sleep()
            await("screen off", 3000) { displayOff() }
            val screenOff = SystemClock.elapsedRealtime()
            val framesBefore = CaptureState.state.value.sampleFrames
            preroll.stop()
            val began = SystemClock.elapsedRealtime()
            player.play()
            await("speech routed to built-in speaker", 2000) { player.routedDevice?.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
            await("speech and trailing silence played", playback.size / 32L + 2500) {
                assertTrue(displayOff())
                assertTrue(CaptureState.captureOpen.get())
                player.playbackHeadPosition >= playback.size / 2
            }
            val ended = SystemClock.elapsedRealtime()
            val framesDuringPlayback = CaptureState.state.value.sampleFrames - framesBefore
            assertTrue(framesDuringPlayback >= speech.size / 2 * 9L / 10)
            assertEquals("手机麦克风", CaptureState.state.value.route)
            val stopping = SystemClock.elapsedRealtime()
            stop.send()
            await("foreground notification stop and encoder drained", 5000) {
                !CaptureState.captureOpen.get() && CaptureState.state.value.phase == CapturePhase.Stopped &&
                    AudioPipeline.outstanding.get() == 0 && notifications.activeNotifications.none { it.id == CaptureService.NOTIFICATION }
            }
            val stopped = SystemClock.elapsedRealtime()
            val finalFrames = CaptureState.state.value.sampleFrames
            SystemClock.sleep(300)
            assertEquals(finalFrames, CaptureState.state.value.sampleFrames)
            assertTrue(displayOff())

            val captured = (cache.committedIds().toSet() - originalIds).map { id ->
                cache.read(id).use { payload ->
                    val manifest = payload.manifest
                    assertEquals(start, manifest.captureStartElapsedMs)
                    assertEquals(manifest.audioSha256, AudioCache.sha256(payload.audio))
                    manifest
                }
            }
            val speechDuringScreenOff = captured.filter { manifest ->
                val coreStart = start + manifest.coreStart / 16
                val coreEnd = start + manifest.coreEnd / 16
                manifest.quality == "normal" && coreStart >= screenOff &&
                    minOf(ended, coreEnd) - maxOf(began, coreStart) >= 600
            }
            assertTrue("No authenticated normal speech segment overlaps the screen-off speaker playback", speechDuringScreenOff.isNotEmpty())
            val receipts = ReceiptLedger(context)
            for (manifest in captured) {
                val receipt = requireNotNull(receipts.current(SourceRef(manifest.deviceId, manifest.sequence, manifest.streamId)))
                assertEquals(manifest.id, receipt.localId)
                assertNull(receipt.storageReceipt)
                assertNull(receipt.processedSeq)
            }
            result.put("audio_record_frames_screen_off", framesDuringPlayback)
                .put("speaker_playback_ms", ended - began)
                .put("speaker_output", "built_in_speaker").put("microphone_input", "built_in_mic")
                .put("display_off_until_capture_stopped", true)
                .put("screen_off_monotonic_ms", screenOff).put("capture_start_utc", Instant.parse(captured.first().captureStartUtc).toString())
                .put("encrypted_cache_objects", captured.size).put("screen_off_speech_objects", speechDuringScreenOff.size)
                .put("opus_payload_bytes", captured.sumOf { it.audioBytes })
                .put("stop_ack_ms", stopped - stopping).put("added_frames_after_stop", 0).put("remote_receipts", 0)
        } finally {
            preroll.release()
            player.release()
            if (CaptureState.captureOpen.get()) CaptureService.stopFromRemote(context)
            context.stopService(Intent(context, CaptureService::class.java))
            try {
                requestedAt?.let { request ->
                    await("isolated trial encoder drained", 5000) { AudioPipeline.outstanding.get() == 0 }
                    val owned = (cache.committedIds().toSet() - originalIds).map { id ->
                        cache.read(id).use { payload ->
                            val manifest = payload.manifest
                            assertTrue(manifest.captureStartElapsedMs in request..request + 6000)
                            SourceRef(manifest.deviceId, manifest.sequence, manifest.streamId)
                        }
                    }
                    if (owned.isNotEmpty()) {
                        assertEquals(owned.size, cache.purge(owned))
                        ReceiptLedger(context).purge(owned)
                    }
                    assertEquals(originalIds, cache.committedIds().toSet())
                    result.put("removed_trial_objects", owned.size)
                }
            } finally {
                if (!power.isInteractive) device.wakeUp()
            }
        }
        instrumentation.addResults(Bundle().apply { putString("physical_screen_off_metrics", result.toString()) })
    }

    private fun clickCaptureAction() {
        val window = requireNotNull(instrumentation.uiAutomation.rootInActiveWindow)
        assertEquals(context.packageName, window.packageName.toString())
        var button = requireNotNull(captureLabel(window)) { "The visible start semantics were missing" }
        while (!button.isClickable) button = requireNotNull(button.parent)
        assertTrue(button.isVisibleToUser && button.isEnabled && button.packageName.toString() == context.packageName)
        assertTrue(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
    }

    private fun captureLabel(node: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        if (node.text?.toString() == "开始收音" && node.isVisibleToUser) return node
        for (index in 0 until node.childCount) {
            node.getChild(index)?.let(::captureLabel)?.let { return it }
        }
        return null
    }

    private fun track(pcm: ByteArray, speaker: AudioDeviceInfo): AudioTrack {
        val output = AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
            .setAudioFormat(AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(SAMPLE_RATE).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
            .setTransferMode(AudioTrack.MODE_STATIC).setBufferSizeInBytes(pcm.size).build()
        assertEquals(pcm.size, output.write(pcm, 0, pcm.size, AudioTrack.WRITE_NON_BLOCKING))
        output.setPreferredDevice(speaker)
        return output
    }

    private fun await(observation: String, timeout: Long, predicate: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + timeout
        while (SystemClock.elapsedRealtime() < deadline) {
            if (predicate()) return
            SystemClock.sleep(30)
        }
        fail("Timed out waiting for $observation. Capture state: ${CaptureState.state.value}")
    }

    private companion object {
        const val SAMPLE_RATE = 16000
    }
}
