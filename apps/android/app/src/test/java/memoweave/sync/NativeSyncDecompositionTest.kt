package memoweave.sync

import memoweave.contracts.*
import memoweave.syncwire.*
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.EOFException
import java.net.ConnectException
import java.net.InetAddress
import java.net.NoRouteToHostException
import java.net.SocketException
import java.net.SocketTimeoutException

class NativeSyncDecompositionTest {
    @Test
    fun lanAddressParserAcceptsPrivateLoopbackUlaAndRejectsPublicIps() {
        val lan = SyncWireTransport.parseLanSocketAddress("192.168.5.53:48721", InetAddress::getByName)
        assertEquals(48721, lan.port)

        val loopback = SyncWireTransport.parseLanSocketAddress("127.0.0.1:40000", InetAddress::getByName)
        assertEquals(40000, loopback.port)

        val ula = SyncWireTransport.parseLanSocketAddress("[fd12:3456:789a::1]:51234", InetAddress::getByName)
        assertEquals(51234, ula.port)

        try {
            SyncWireTransport.parseLanSocketAddress("8.8.8.8:443", InetAddress::getByName)
            fail("Public IP must be rejected for LAN sync")
        } catch (_: IllegalArgumentException) {
            // expected
        }
        try {
            SyncWireTransport.parseLanSocketAddress("192.168.1.10:0", InetAddress::getByName)
            fail("Port 0 must be rejected")
        } catch (_: IllegalArgumentException) {
            // expected
        }
    }

    @Test
    fun relocatableErrorsAndFeatureSetsMatchWireContract() {
        assertTrue(SyncWireTransport.isRelocatableConnectError(ConnectException("refused")))
        assertTrue(SyncWireTransport.isRelocatableConnectError(SocketTimeoutException("timeout")))
        assertTrue(SyncWireTransport.isRelocatableConnectError(NoRouteToHostException("no route")))
        assertTrue(SyncWireTransport.isRelocatableConnectError(SocketException("unreachable")))
        assertFalse(SyncWireTransport.isRelocatableConnectError(EOFException("eof")))

        val workFeatures = SyncWireTransport.featuresForBody(SyncBody.WorkQuery("req-1", emptyList()))
        assertTrue(workFeatures.containsAll(BASELINE_SYNC_FEATURES))
        assertTrue(workFeatures.contains(WORK_VIEW_FEATURE))

        val timelineFeatures = SyncWireTransport.featuresForBody(
            SyncBody.TimelineQuery(TimelineDay("2026-12-20", "Asia/Shanghai"), "req-2"),
        )
        assertTrue(timelineFeatures.contains(TIMELINE_VIEW_FEATURE))

        val chatFeatures = SyncWireTransport.featuresForBody(SyncBody.MobileWorkQuery("req-3"))
        assertTrue(chatFeatures.contains(MOBILE_CHAT_FEATURE))

        val kbFeatures = SyncWireTransport.featuresForBody(
            SyncBody.MobileKbQuery(null, null, null, "all", "req-4"),
        )
        assertTrue(kbFeatures.contains(MOBILE_KB_FEATURE))

        val controlFeatures = SyncWireTransport.featuresForBody(
            SyncBody.ControlApplied("boot-1", ControlVersion(Epochs(1, 1), 1), emptyList(), emptyList()),
            cacheReceipts = listOf(TASK_CACHE_RECEIPT),
        )
        assertTrue(controlFeatures.contains(TASK_CACHE_RECEIPT))

        assertTrue(SyncWireTransport.featuresWithExtra(MOBILE_SCHEDULE_FEATURE).contains(MOBILE_SCHEDULE_FEATURE))
        assertTrue(SyncWireTransport.featuresWithExtra(MOBILE_HOTWORDS_FEATURE).contains(MOBILE_HOTWORDS_FEATURE))
        assertTrue(SyncWireTransport.featuresWithExtra(MOBILE_SPEAKER_CLAIM_FEATURE).contains(MOBILE_SPEAKER_CLAIM_FEATURE))
    }

    @Test
    fun clockEstimateComputesMidpointOffsetAndRejectsInvalidBounds() {
        val est = SyncWireTransport.computeClockEstimate(
            t1Ms = 1000L,
            t2Ms = 1520L,
            t3Ms = 1540L,
            t4Ms = 1060L,
            rttMs = 60L,
            receivedUncertaintyMs = 10L,
            sentUncertaintyMs = 10L,
            elapsedMs = 5000L,
            bootId = "boot-a",
        )
        assertEquals(500L, est.offsetMs)
        assertEquals(41L, est.uncertaintyMs)
        assertEquals("boot-a", est.bootId)

        try {
            SyncWireTransport.computeClockEstimate(
                t1Ms = 1000L, t2Ms = 1500L, t3Ms = 1490L, t4Ms = 1060L,
                rttMs = 60L, receivedUncertaintyMs = 0L, sentUncertaintyMs = 0L,
                elapsedMs = 5000L, bootId = "boot-a",
            )
            fail("t3 < t2 must be rejected")
        } catch (_: IllegalArgumentException) {
            // expected
        }
    }

    @Test
    fun companionAnnounceRulesAndUploadStatusSummaryStringsPreserved() {
        assertFalse(SyncCompanionRpc.shouldAnnounceControlCheck(controlOnly = true, companion = null))
        assertTrue(SyncCompanionRpc.shouldAnnounceControlCheck(controlOnly = false, companion = null))
        assertFalse(
            SyncCompanionRpc.shouldAnnounceControlCheck(
                controlOnly = false,
                companion = CompanionRequest.Chat("s1", "hi", null),
            ),
        )
        assertFalse(
            SyncCompanionRpc.shouldAnnounceControlCheck(
                controlOnly = false,
                companion = CompanionRequest.ScheduleQuery(),
            ),
        )
        assertFalse(
            SyncCompanionRpc.shouldAnnounceControlCheck(
                controlOnly = false,
                companion = CompanionRequest.HotwordsQuery(),
            ),
        )
        assertTrue(
            SyncCompanionRpc.shouldAnnounceControlCheck(
                controlOnly = false,
                companion = CompanionRequest.KbQuery(null, null, null, "all"),
            ),
        )

        assertEquals(
            "本次同步已结束，仍有 1 段未取得电脑保存回执",
            SyncUploadSession.formatUploadSummaryStatus(1, 1, 0, true, 0),
        )
        assertEquals(
            "本次同步已完成，电脑整理状态已更新，已同步 2 条手机备忘",
            SyncUploadSession.formatUploadSummaryStatus(0, 1, 0, false, 2),
        )
        assertEquals(
            "已上传到电脑，等待电脑完成转写整理回执",
            SyncUploadSession.formatUploadSummaryStatus(0, 1, 0, true, 0),
        )
        assertEquals(
            "已核对控制状态；本机有 3 段原电脑录音仅保留在本机，新录制片段将自动同步",
            SyncUploadSession.formatUploadSummaryStatus(0, 0, 3, false, 0),
        )
    }
}
