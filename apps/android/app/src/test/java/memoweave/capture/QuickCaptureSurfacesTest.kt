package memoweave.capture

import android.service.quicksettings.Tile
import memoweave.ui.resolveQuickRecordWidgetPresentation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class QuickCaptureSurfacesTest {
    @Test
    fun tilePresentationTracksAllCapturePhasesAccurately() {
        val stopped = resolveRecordingTilePresentation(CaptureStatus(phase = CapturePhase.Stopped))
        assertFalse(stopped.active)
        assertEquals(Tile.STATE_INACTIVE, stopped.tileState)
        assertEquals("织记录音", stopped.label)
        assertEquals("点击快速录音", stopped.subtitle)

        val recording = resolveRecordingTilePresentation(CaptureStatus(phase = CapturePhase.Recording))
        assertTrue(recording.active)
        assertEquals(Tile.STATE_ACTIVE, recording.tileState)
        assertEquals("正在录音", recording.subtitle)

        val autoRec = resolveRecordingTilePresentation(CaptureStatus(phase = CapturePhase.AutoRecording))
        assertTrue(autoRec.active)
        assertEquals(Tile.STATE_ACTIVE, autoRec.tileState)
        assertEquals("正在录音", autoRec.subtitle)

        val standby = resolveRecordingTilePresentation(
            CaptureStatus(phase = CapturePhase.Standby, scheduleState = SCHEDULE_STATE_ACTIVE),
        )
        assertTrue(standby.active)
        assertEquals(Tile.STATE_ACTIVE, standby.tileState)

        val sleeping = resolveRecordingTilePresentation(
            CaptureStatus(phase = CapturePhase.Standby, scheduleState = SCHEDULE_STATE_SLEEPING),
        )
        assertFalse(sleeping.active)
        assertEquals(Tile.STATE_INACTIVE, sleeping.tileState)
        assertEquals("点击快速录音", sleeping.subtitle)

        val paused = resolveRecordingTilePresentation(CaptureStatus(phase = CapturePhase.Paused))
        assertFalse(paused.active)
        assertEquals(Tile.STATE_INACTIVE, paused.tileState)
        assertTrue(paused.subtitle.contains("点击快速录音"))
    }

    @Test
    fun widgetPresentationFormatsToggleAndVoiceMemoActionsCleanly() {
        val idle = resolveQuickRecordWidgetPresentation(CaptureStatus(phase = CapturePhase.Stopped))
        assertFalse(idle.active)
        assertFalse(idle.paused)
        assertEquals("开始录音", idle.primaryButtonText)
        assertEquals("快速语音备忘", idle.secondaryButtonText)
        assertEquals("手机内置麦克风", idle.routeSummary)

        val activeBt = resolveQuickRecordWidgetPresentation(
            CaptureStatus(phase = CapturePhase.Recording, route = "蓝牙麦克风 (AirPods)"),
        )
        assertTrue(activeBt.active)
        assertEquals("暂停录音", activeBt.primaryButtonText)
        assertEquals("快速语音备忘", activeBt.secondaryButtonText)
        assertEquals("蓝牙麦克风 (AirPods)", activeBt.routeSummary)
        assertTrue(activeBt.statusText.contains("正在录音"))

        val paused = resolveQuickRecordWidgetPresentation(
            CaptureStatus(phase = CapturePhase.Paused, route = "手机内置麦克风"),
        )
        assertFalse(paused.active)
        assertTrue(paused.paused)
        assertEquals("开始录音", paused.primaryButtonText)
        assertTrue(paused.statusText.contains("已暂停"))

        val snoozed = resolveQuickRecordWidgetPresentation(
            CaptureStatus(phase = CapturePhase.Standby, scheduleState = SCHEDULE_STATE_SNOOZED),
        )
        assertFalse(snoozed.active)
        assertEquals("开始录音", snoozed.primaryButtonText)
    }

    @Test
    fun quickActionTokenAuthRejectsForgedMissingAndUnknownExternalIntents() {
        val tokenA = CaptureQuickActions.generateQuickActionTokenHex()
        val tokenB = CaptureQuickActions.generateQuickActionTokenHex()
        assertEquals(32, tokenA.length)
        assertTrue(tokenA.matches(Regex("^[0-9a-f]{32}$")))
        assertNotEquals("Each generated 128-bit quick-action token must be random", tokenA, tokenB)

        // Constant-time verification checks
        assertTrue(CaptureQuickActions.verifyQuickActionTokenConstantTime(tokenA, tokenA))
        assertFalse(CaptureQuickActions.verifyQuickActionTokenConstantTime(tokenA, null))
        assertFalse(CaptureQuickActions.verifyQuickActionTokenConstantTime(tokenA, ""))
        assertFalse(CaptureQuickActions.verifyQuickActionTokenConstantTime(null, tokenA))
        assertFalse(CaptureQuickActions.verifyQuickActionTokenConstantTime(tokenA, tokenB))
        val flippedLastChar = tokenA.dropLast(1) + if (tokenA.last() == 'a') 'b' else 'a'
        assertFalse(CaptureQuickActions.verifyQuickActionTokenConstantTime(tokenA, flippedLastChar))
        assertFalse(CaptureQuickActions.verifyQuickActionTokenConstantTime(tokenA, tokenA.uppercase()))
        assertFalse(CaptureQuickActions.verifyQuickActionTokenConstantTime(tokenA, tokenA + "0"))

        // Action + token allowlist resolution
        assertEquals(
            CaptureQuickActions.ACTION_START_RECORD,
            CaptureQuickActions.resolveVerifiedQuickAction(CaptureQuickActions.ACTION_START_RECORD, tokenA, tokenA),
        )
        assertEquals(
            CaptureQuickActions.ACTION_VOICE_MEMO,
            CaptureQuickActions.resolveVerifiedQuickAction(CaptureQuickActions.ACTION_VOICE_MEMO, tokenA, tokenA),
        )
        assertEquals(
            CaptureQuickActions.ACTION_OPEN_CAPTURE,
            CaptureQuickActions.resolveVerifiedQuickAction(CaptureQuickActions.ACTION_OPEN_CAPTURE, tokenA, tokenA),
        )

        // Missing/forged token or unknown action MUST be rejected
        assertNull(CaptureQuickActions.resolveVerifiedQuickAction(CaptureQuickActions.ACTION_START_RECORD, tokenA, null))
        assertNull(CaptureQuickActions.resolveVerifiedQuickAction(CaptureQuickActions.ACTION_START_RECORD, tokenA, ""))
        assertNull(CaptureQuickActions.resolveVerifiedQuickAction(CaptureQuickActions.ACTION_START_RECORD, tokenA, tokenB))
        assertNull(CaptureQuickActions.resolveVerifiedQuickAction(CaptureQuickActions.ACTION_START_RECORD, null, tokenA))
        assertNull(CaptureQuickActions.resolveVerifiedQuickAction("arbitrary_external_action", tokenA, tokenA))
    }
}
