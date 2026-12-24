package memoweave.ui

import memoweave.capture.CapturePhase
import memoweave.capture.CaptureStatus
import memoweave.sync.PhoneSyncStatus
import memoweave.ui.chat.DEFAULT_STARTER_PROMPTS
import memoweave.ui.chat.starterPromptsFor
import memoweave.ui.theme.AppThemeMode
import memoweave.ui.theme.resolveDarkTheme
import org.junit.Assert.*
import org.junit.Test

class ConnectionStatusModelTest {
    @Test
    fun mapsConnectionIndicatorTruthfullyAcrossAllStates() {
        val idleCapture = CaptureStatus(phase = CapturePhase.Stopped)

        // 1. Unpaired -> Grey
        val unpaired = resolveConnectionPillState(
            status = idleCapture,
            sync = PhoneSyncStatus(paired = false),
            captureAllowed = true,
        )
        assertEquals(ConnectionIndicatorTone.UNPAIRED_GREY, unpaired.tone)

        // 2. Paired but waiting for Desktop authorization -> Amber (NEVER Green!)
        val unauthorized = resolveConnectionPillState(
            status = idleCapture.copy(reason = "电脑尚未授权手机采集，请在电脑授权后重试"),
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L),
            captureAllowed = false,
        )
        assertEquals(ConnectionIndicatorTone.WARNING_AMBER, unauthorized.tone)

        // 2b. Paired + recently synced online + desktop PAUSED capture authorization (captureAllowed = false,
        // even with neutral/old reason text and 0 pending drafts) -> MUST resolve to Amber (NEVER Green!)
        val pausedOnline = resolveConnectionPillState(
            status = idleCapture.copy(reason = "尚未开始收音"),
            sync = PhoneSyncStatus(
                paired = true,
                connected = true,
                lastSuccessElapsedMs = 9999L,
                lastSyncFailed = false,
                lastSyncClock = "14:47",
            ),
            captureAllowed = false,
            pendingDrafts = 0,
        )
        assertEquals(ConnectionIndicatorTone.WARNING_AMBER, pausedOnline.tone)
        assertEquals("等待电脑授权", pausedOnline.label)
        assertFalse(pausedOnline.isAuthorized)

        // 2c. Paired + authorized + reason updated by notifyAuthorizationGranted ("电脑已授权，可开始收音")
        // -> MUST resolve to Green (must NOT falsely trigger on substring "授权")!
        val grantedAfterWarning = resolveConnectionPillState(
            status = idleCapture.copy(reason = "电脑已授权，可开始收音"),
            sync = PhoneSyncStatus(
                paired = true,
                lastSuccessElapsedMs = 10000L,
                lastSyncFailed = false,
                lastSyncClock = "14:48",
            ),
            captureAllowed = true,
            pendingDrafts = 0,
        )
        assertEquals(ConnectionIndicatorTone.HEALTHY_GREEN, grantedAfterWarning.tone)
        assertTrue(grantedAfterWarning.isAuthorized)

        // 3. Paired & authorized, but Desktop offline / sync failed -> Amber
        val offlineFailed = resolveConnectionPillState(
            status = idleCapture,
            sync = PhoneSyncStatus(paired = true, lastSyncFailed = true),
            captureAllowed = true,
        )
        assertEquals(ConnectionIndicatorTone.WARNING_AMBER, offlineFailed.tone)

        // 4. Paired & authorized, but pending unsynced drafts -> Amber
        val pendingDrafts = resolveConnectionPillState(
            status = idleCapture,
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L, lastSyncFailed = false),
            captureAllowed = true,
            pendingDrafts = 2,
        )
        assertEquals(ConnectionIndicatorTone.WARNING_AMBER, pendingDrafts.tone)

        // 5. Paired + authorized + Desktop online/verified + 0 pending -> Green!
        val healthy = resolveConnectionPillState(
            status = idleCapture,
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L, lastSyncFailed = false, lastSyncClock = "10:30"),
            captureAllowed = true,
            pendingDrafts = 0,
        )
        assertEquals(ConnectionIndicatorTone.HEALTHY_GREEN, healthy.tone)

        // 6. Actively recording -> Red
        val recording = resolveConnectionPillState(
            status = CaptureStatus(phase = CapturePhase.Recording),
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L),
            captureAllowed = true,
        )
        assertEquals(ConnectionIndicatorTone.RECORDING_RED, recording.tone)

        // 7. Proactive VAD standby -> Blue
        val standby = resolveConnectionPillState(
            status = CaptureStatus(phase = CapturePhase.Standby, proactiveEnabled = true),
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L),
            captureAllowed = true,
        )
        assertEquals(ConnectionIndicatorTone.STANDBY_BLUE, standby.tone)

        // 8. Proactive VAD sleeping (schedule / snooze) -> Slate
        val sleeping = resolveConnectionPillState(
            status = CaptureStatus(
                phase = CapturePhase.Standby,
                proactiveEnabled = true,
                scheduleState = memoweave.capture.SCHEDULE_STATE_SLEEPING,
                nextScheduleTransitionMs = 1_800_000_000_000L,
            ),
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L),
            captureAllowed = true,
        )
        assertEquals(ConnectionIndicatorTone.SLEEPING_SLATE, sleeping.tone)
        assertTrue(sleeping.detail.startsWith("非感知时段"))

        val snoozed = resolveConnectionPillState(
            status = CaptureStatus(
                phase = CapturePhase.Standby,
                proactiveEnabled = true,
                scheduleState = memoweave.capture.SCHEDULE_STATE_SNOOZED,
                nextScheduleTransitionMs = 1_800_000_000_000L,
            ),
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L),
            captureAllowed = true,
        )
        assertEquals(ConnectionIndicatorTone.SLEEPING_SLATE, snoozed.tone)
        assertEquals("今日已暂停", snoozed.label)
        assertEquals("已暂停至明日，期间不录音", snoozed.detail)

        val zone = java.time.ZoneId.of("Asia/Shanghai")
        val satMs = java.time.ZonedDateTime.of(2026, 12, 19, 5, 41, 0, 0, zone).toInstant().toEpochMilli()
        val monMs = java.time.ZonedDateTime.of(2026, 12, 21, 8, 30, 0, 0, zone).toInstant().toEpochMilli()
        val weekendSleep = resolveConnectionPillState(
            status = CaptureStatus(
                phase = CapturePhase.Standby,
                proactiveEnabled = true,
                scheduleState = memoweave.capture.SCHEDULE_STATE_SLEEPING,
                nextScheduleTransitionMs = monMs,
            ),
            sync = PhoneSyncStatus(paired = true, lastSuccessElapsedMs = 1000L),
            captureAllowed = true,
            nowMs = satMs,
            zoneId = zone,
        )
        assertEquals("非感知时段 · 下次 周一 08:30 开启", weekendSleep.detail)
    }

    @Test
    fun resolvesDarkThemeModeAccurately() {
        assertTrue(resolveDarkTheme(AppThemeMode.SYSTEM, systemDark = true))
        assertFalse(resolveDarkTheme(AppThemeMode.SYSTEM, systemDark = false))
        assertTrue(resolveDarkTheme(AppThemeMode.DARK, systemDark = false))
        assertFalse(resolveDarkTheme(AppThemeMode.LIGHT, systemDark = true))
    }

    @Test
    fun starterPromptGridAlwaysHasEvenBalancedSymmetry() {
        assertEquals(0, DEFAULT_STARTER_PROMPTS.size % 2)
        val lightPrompts = starterPromptsFor(isDark = false, proactiveEnabled = false)
        assertEquals(6, lightPrompts.size)
        assertTrue(lightPrompts.any { it.label == "切换深色模式" })
        assertTrue(lightPrompts.any { it.label == "开启主动感知" })
        assertTrue(lightPrompts.any { it.label == "同步到电脑" })

        val darkActivePrompts = starterPromptsFor(isDark = true, proactiveEnabled = true)
        assertEquals(6, darkActivePrompts.size)
        assertTrue(darkActivePrompts.any { it.label == "切换浅色模式" })
        assertTrue(darkActivePrompts.any { it.label == "关闭主动感知" })
    }

    @Test
    fun deduplicatesAndClearsStaleScheduleSyncFooter() {
        val synced = memoweave.capture.PerceptionSchedulePolicy(syncedFromDesktop = true, revision = 3L)
        val sameLine = resolveScheduleSyncFooterText(synced, "已与桌面端同步 · 修订 #3")
        assertEquals("已与桌面端同步 · 修订 #3", sameLine.primary)
        assertNull(sameLine.secondary)

        val local = memoweave.capture.PerceptionSchedulePolicy(syncedFromDesktop = false, revision = 5L)
        val stale = resolveScheduleSyncFooterText(local, "已与桌面端同步 · 修订 #5")
        assertEquals("本机独立配置", stale.primary)
        assertNull(stale.secondary)

        val err = resolveScheduleSyncFooterText(local, "暂无法同步时段，已保留本机配置")
        assertEquals("本机独立配置", err.primary)
        assertEquals("暂无法同步时段，已保留本机配置", err.secondary)
    }

    @Test
    fun formatUserFacingSyncErrorNeverLeaksRawEnglishPreconditionsAndPreservesIntentionalChinese() {
        val forbiddenEnglish = listOf(
            "Failed requirement",
            "Check failed",
            "Connection refused",
            "Handshake failed",
            "Unexpected JSON",
            "NullPointerException",
            "java.",
            "kotlin.",
        )
        val technicalCauses: List<Throwable> = listOf(
            IllegalArgumentException("Failed requirement."),
            IllegalStateException("Check failed."),
            IllegalStateException("content before controls"),
            java.net.SocketTimeoutException("failed to connect to /192.168.5.25 (port 37277) after 5000ms"),
            java.net.ConnectException("Connection refused"),
            javax.net.ssl.SSLHandshakeException("Handshake failed"),
            java.io.EOFException("Unexpected EOF"),
            kotlinx.serialization.SerializationException("Unexpected JSON token at offset 42"),
            RuntimeException("java.lang.NullPointerException: boom"),
            IllegalStateException("同步失败: java.lang.IllegalStateException"),
        )
        for (cause in technicalCauses) {
            for ((shortCode, pairing) in listOf(false to false, true to true, false to true)) {
                val formatted = memoweave.sync.SyncCoordinator.formatUserFacingSyncError(
                    cause = cause,
                    isShortCode = shortCode,
                    isPairing = pairing,
                )
                assertTrue("Expected Chinese user message for $cause, got: $formatted", formatted.any { it in '\u4E00'..'\u9FFF' })
                for (bad in forbiddenEnglish) {
                    assertFalse("Raw technical string '$bad' leaked in '$formatted'", formatted.contains(bad, ignoreCase = true))
                }
            }
        }

        // Default single-argument call must also never leak "Failed requirement."
        val defaultFormatted = memoweave.sync.SyncCoordinator.formatUserFacingSyncError(
            IllegalArgumentException("Failed requirement."),
        )
        assertFalse(defaultFormatted.contains("Failed requirement", ignoreCase = true))
        assertTrue(defaultFormatted.any { it in '\u4E00'..'\u9FFF' })

        // Intentional clean Chinese errors thrown by our own validation/discovery stay intact
        val intentionalShortCode = "请输入 6 位数字同步码"
        assertEquals(
            intentionalShortCode,
            memoweave.sync.SyncCoordinator.formatUserFacingSyncError(
                IllegalArgumentException(intentionalShortCode),
                isShortCode = true,
                isPairing = true,
            ),
        )
        val intentionalDiscovery = "未在局域网发现织记电脑端，请确认手机和电脑在同一 Wi-Fi 且电脑端已开启同步"
        assertEquals(
            intentionalDiscovery,
            memoweave.sync.SyncCoordinator.formatUserFacingSyncError(
                java.io.IOException(intentionalDiscovery),
                isShortCode = true,
                isPairing = true,
            ),
        )
    }

    @Test
    fun pairedSyncBannerDifferentiatesHealthySuccessFromSyncFailure() {
        val healthy = resolvePairedSyncBannerState(
            PhoneSyncStatus(
                paired = true,
                lastSyncFailed = false,
                lastSyncClock = "13:05",
                text = PERSISTENT_PAIRED_HEADLINE,
            ),
        )
        assertEquals(PairedSyncBannerTone.HEALTHY_GREEN, healthy.tone)
        assertEquals(PERSISTENT_PAIRED_HEADLINE, healthy.headline)
        assertEquals("上次同步 13:05", healthy.detail)

        val failedWithDetail = resolvePairedSyncBannerState(
            PhoneSyncStatus(
                paired = true,
                lastSyncFailed = true,
                text = "同步控制状态校验未通过，请点击「现在同步」重试；若电脑已重装或重置，请重新配对",
            ),
        )
        assertEquals(PairedSyncBannerTone.WARNING_AMBER, failedWithDetail.tone)
        assertEquals(PERSISTENT_PAIRED_FAILED_HEADLINE, failedWithDetail.headline)
        assertEquals(
            "同步控制状态校验未通过，请点击「现在同步」重试；若电脑已重装或重置，请重新配对",
            failedWithDetail.detail,
        )

        val failedWithStaleHeadline = resolvePairedSyncBannerState(
            PhoneSyncStatus(
                paired = true,
                lastSyncFailed = true,
                text = PERSISTENT_PAIRED_HEADLINE,
            ),
        )
        assertEquals(PairedSyncBannerTone.WARNING_AMBER, failedWithStaleHeadline.tone)
        assertEquals(PERSISTENT_PAIRED_FAILED_HEADLINE, failedWithStaleHeadline.headline)
        assertNotNull(failedWithStaleHeadline.detail)
        assertNotEquals(PERSISTENT_PAIRED_HEADLINE, failedWithStaleHeadline.detail)
    }
}
