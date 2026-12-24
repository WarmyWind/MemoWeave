package memoweave.sync

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import memoweave.capture.CapturePhase
import memoweave.capture.CaptureStatus
import memoweave.capture.TRANSIENT_SHORT_AUDIO_NOTICE
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCategory
import memoweave.capture.formatVoiceBookmarkCardTitle
import memoweave.capture.isTransientCaptureNotice
import memoweave.syncwire.TimelineDay
import memoweave.ui.ConnectionIndicatorTone
import memoweave.ui.PERSISTENT_PAIRED_REMOTE_PAUSED_HEADLINE
import memoweave.ui.PROACTIVE_PERCEPTION_TOGGLE_LABEL
import memoweave.ui.PairedSyncBannerTone
import memoweave.ui.VOICE_BOOKMARK_BUTTON_LABEL
import memoweave.ui.chat.DesktopSessionCard
import memoweave.ui.chat.formatDesktopSessionSubtitle
import memoweave.ui.resolveConnectionPillState
import memoweave.ui.resolvePairedSyncBannerState
import memoweave.ui.timeline.TimelineFilter
import memoweave.ui.timeline.resolveDayRollover
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime

class Round56SyncAndUxTest {

    @Test
    fun unifiedSyncUploadsPendingAudioBeforeVoiceBookmarksWhileFlushingNotesAndReceipts() {
        val dir = Files.createTempDirectory("mw-r56-unified-sync").toFile()
        try {
            val kbStore = FileMobileKbStore(File(dir, "kb.json"))
            val (_, noteMut) = kbStore.createTimelineEntry(
                title = "OfflineNoteR56",
                body = "Created while Desktop offline",
                entryType = "note",
                occurredDate = "2026-12-23",
                occurredTime = "12:28",
            )
            val bookmark = VoiceBookmark(
                id = "bm-r56-1",
                createdMs = 1766464062000L,
                offsetMs = 7000L,
                category = VoiceBookmarkCategory.HIGHLIGHT.key,
                label = "重点 · 00:07",
                note = "",
            )
            val bmMut = kbStore.enqueueVoiceBookmark(bookmark)
            assertEquals(2, kbStore.state.value.pendingMutations.size)

            val steps = mutableListOf<String>()
            val gateway = object : UnifiedSyncGateway {
                override fun isPaired(): Boolean = true
                override fun pendingKbMutations(): List<QueuedKbMutation> =
                    kbStore.state.value.pendingMutations.toList()

                override fun flushKbMutation(mutation: QueuedKbMutation) {
                    steps.add("flush:${mutation.op}")
                    kbStore.reconcileMutationAck(mutation.id, ackOk = true)
                }

                override fun uploadAudioAndSyncDrafts() {
                    steps.add("uploadAudioAndSyncDrafts")
                }

                override fun pullKbSnapshot(day: TimelineDay) {
                    steps.add("pullKbSnapshot:${day.date}")
                }

                override fun pullTimelineDay(day: TimelineDay) {
                    steps.add("pullTimelineDay:${day.date}")
                }

                override fun pullTodos() {
                    steps.add("pullTodos")
                }

                override fun pullScheduleOptional() {
                    steps.add("pullSchedule")
                }

                override fun syncHotwordsOptional() {
                    steps.add("syncHotwords")
                }

                override fun flushSpeakerClaimsOptional() {
                    steps.add("flushSpeakerClaims")
                }

                override fun refreshLocalReceiptsAndControls() {
                    steps.add("refreshLocalReceiptsAndControls")
                }

                override fun hasPendingReceipts(): Boolean = false
            }

            val day = TimelineDay(date = "2026-12-23", timezone = "Asia/Shanghai")
            val report = UnifiedSyncOrchestrator.execute(gateway, day)

            assertTrue(report.succeeded)
            assertTrue(report.anyOk)
            assertFalse(report.hostUnreachable)
            assertEquals(2, report.flushedMutations)
            assertTrue(kbStore.state.value.pendingMutations.isEmpty())
            val audioIdx = steps.indexOf("uploadAudioAndSyncDrafts")
            val bookmarkIdx = steps.indexOf("flush:${bmMut.op}")
            assertTrue(
                "Pending audio chunks MUST upload BEFORE add_voice_bookmark mutations (steps=$steps)",
                audioIdx >= 0 && bookmarkIdx > audioIdx,
            )
            assertEquals(
                listOf(
                    "flush:${noteMut.op}",
                    "uploadAudioAndSyncDrafts",
                    "flush:${bmMut.op}",
                    "pullKbSnapshot:2026-12-23",
                    "pullTimelineDay:2026-12-23",
                    "pullTodos",
                    "pullSchedule",
                    "syncHotwords",
                    "flushSpeakerClaims",
                    "refreshLocalReceiptsAndControls",
                ),
                steps,
            )
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun unifiedSyncPreservesOutboxAndMarksUnreachableWhenOffline() {
        val dir = Files.createTempDirectory("mw-r56-unified-offline").toFile()
        try {
            val kbStore = FileMobileKbStore(File(dir, "kb.json"))
            kbStore.createTimelineEntry(
                title = "StayQueuedOffline",
                body = "Body",
                entryType = "note",
                occurredDate = "2026-12-23",
                occurredTime = "13:00",
            )
            var audioCalled = false
            val gateway = object : UnifiedSyncGateway {
                override fun isPaired(): Boolean = true
                override fun pendingKbMutations(): List<QueuedKbMutation> =
                    kbStore.state.value.pendingMutations.toList()

                override fun flushKbMutation(mutation: QueuedKbMutation) {
                    throw IOException("Connection refused")
                }

                override fun uploadAudioAndSyncDrafts() {
                    audioCalled = true
                }

                override fun pullKbSnapshot(day: TimelineDay) {}
                override fun pullTimelineDay(day: TimelineDay) {}
                override fun pullTodos() {}
                override fun refreshLocalReceiptsAndControls() {}
                override fun hasPendingReceipts(): Boolean = true
            }

            val report = UnifiedSyncOrchestrator.execute(gateway, TimelineDay("2026-12-23", "Asia/Shanghai"))
            assertFalse(report.succeeded)
            assertFalse(report.anyOk)
            assertTrue(report.hostUnreachable)
            assertEquals(0, report.flushedMutations)
            assertFalse("Should short-circuit once Desktop is unreachable", audioCalled)
            assertEquals(1, kbStore.state.value.pendingMutations.size)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun voiceBookmarkOutboxSerializationMatchesExactDesktopWireContract() {
        val dir = Files.createTempDirectory("mw-r56-vbm-wire").toFile()
        try {
            val file = File(dir, "kb.json")
            val store = FileMobileKbStore(file)

            val cases = listOf(
                Triple(VoiceBookmarkCategory.HIGHLIGHT.key, "highlight", "重点"),
                Triple(VoiceBookmarkCategory.DECISION.key, "decision", "决策"),
                Triple(VoiceBookmarkCategory.ACTION.key, "todo", "待办"),
                Triple("todo", "todo", "待办"),
                Triple(VoiceBookmarkCategory.QUESTION.key, "question", "疑问"),
            )

            cases.forEachIndexed { idx, (inputCat, expectedWireCat, expectedLabel) ->
                assertEquals(expectedWireCat, mapVoiceBookmarkCategoryToWire(inputCat))
                val createdMs = 1766464062000L + idx * 1000L
                val offsetMs = 7000L
                val bm = VoiceBookmark(
                    id = "bm-wire-$idx",
                    createdMs = createdMs,
                    offsetMs = offsetMs,
                    category = inputCat,
                    label = "$expectedLabel · 00:07",
                    note = "",
                )
                val mut = store.enqueueVoiceBookmark(bm)
                assertEquals("add_voice_bookmark", mut.op)
                val obj = Json.parseToJsonElement(mut.payloadJson).jsonObject
                assertEquals("bm-wire-$idx", obj["client_bookmark_id"]?.jsonPrimitive?.content)
                assertEquals(createdMs, obj["created_at_ms"]?.jsonPrimitive?.long)
                assertEquals(offsetMs, obj["offset_ms"]?.jsonPrimitive?.long)
                assertEquals(createdMs - offsetMs, obj["recording_started_ms"]?.jsonPrimitive?.long)
                assertEquals(expectedWireCat, obj["category"]?.jsonPrimitive?.content)
                assertEquals(expectedLabel, obj["label"]?.jsonPrimitive?.content)
                assertEquals("", obj["note"]?.jsonPrimitive?.content)
            }

            // Clamps recording_started_ms safely at 0L if offset exceeds createdMs
            val clampedMut = store.enqueueVoiceBookmark(
                VoiceBookmark(
                    id = "bm-clamp-zero",
                    createdMs = 1000L,
                    offsetMs = 5000L,
                    category = "highlight",
                    label = "重点 · 00:05",
                    note = "",
                ),
            )
            val clampedObj = Json.parseToJsonElement(clampedMut.payloadJson).jsonObject
            assertEquals(0L, clampedObj["recording_started_ms"]?.jsonPrimitive?.long)
            store.removeMutation(clampedMut.id)

            // Re-enqueuing the same bookmark ID is idempotent
            val duplicate = store.enqueueVoiceBookmark(
                VoiceBookmark(
                    id = "bm-wire-0",
                    createdMs = 1766464062000L,
                    offsetMs = 7000L,
                    category = "highlight",
                    label = "重点 · 00:07",
                    note = "",
                ),
            )
            assertEquals(cases.size, store.state.value.pendingMutations.size)
            assertEquals("bm-wire-0", duplicate.localItemId)

            // Persists across reload and clears cleanly on ack
            val reloaded = FileMobileKbStore(file)
            assertEquals(cases.size, reloaded.state.value.pendingMutations.size)
            reloaded.reconcileMutationAck(duplicate.id, ackOk = true)
            assertEquals(cases.size - 1, reloaded.state.value.pendingMutations.size)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun honestStatusPillAndBannerReflectPendingKbAudioOfflineAndRemotePause() {
        val idle = CaptureStatus(phase = CapturePhase.Stopped)
        val syncedOk = PhoneSyncStatus(
            paired = true,
            lastSuccessElapsedMs = 5000L,
            lastSyncFailed = false,
            lastSyncClock = "12:30",
            text = "已与电脑完成最新同步",
        )

        // Pending offline manual note / voice bookmark -> AMBER (never Green!)
        val pendingKbPill = resolveConnectionPillState(
            status = idle,
            sync = syncedOk,
            captureAllowed = true,
            pendingDrafts = 0,
            pendingKbMutations = 1,
            pendingAudioUploads = 0,
        )
        assertEquals(ConnectionIndicatorTone.WARNING_AMBER, pendingKbPill.tone)
        assertEquals(1, pendingKbPill.pendingDrafts)

        // Pending audio upload -> AMBER (never Green!)
        val pendingAudioPill = resolveConnectionPillState(
            status = idle.copy(pendingAudioUploads = 4),
            sync = syncedOk,
            captureAllowed = true,
            pendingDrafts = 0,
            pendingKbMutations = 0,
        )
        assertEquals(ConnectionIndicatorTone.WARNING_AMBER, pendingAudioPill.tone)
        assertEquals(4, pendingAudioPill.pendingDrafts)

        // Remote paused by Desktop -> AMBER pill AND exact calm amber banner in Sync card!
        val pausedPill = resolveConnectionPillState(
            status = idle,
            sync = syncedOk,
            captureAllowed = false,
        )
        assertEquals(ConnectionIndicatorTone.WARNING_AMBER, pausedPill.tone)
        assertEquals(PERSISTENT_PAIRED_REMOTE_PAUSED_HEADLINE, pausedPill.detail)

        val pausedBanner = resolvePairedSyncBannerState(
            sync = syncedOk,
            captureAllowed = false,
            pendingSyncCount = 0,
        )
        assertEquals(PairedSyncBannerTone.WARNING_AMBER, pausedBanner.tone)
        assertEquals("电脑端已暂停采集授权（恢复授权后自动继续同步）", pausedBanner.headline)

        // Pending sync banner -> AMBER
        val pendingBanner = resolvePairedSyncBannerState(
            sync = syncedOk,
            captureAllowed = true,
            pendingSyncCount = 3,
        )
        assertEquals(PairedSyncBannerTone.WARNING_AMBER, pendingBanner.tone)
        assertTrue(pendingBanner.headline.contains("3 条待同步"))

        // Healthy: paired + captureAllowed + !lastSyncFailed + 0 pending -> GREEN!
        val healthyPill = resolveConnectionPillState(
            status = idle.copy(pendingAudioUploads = 0),
            sync = syncedOk,
            captureAllowed = true,
            pendingDrafts = 0,
            pendingKbMutations = 0,
        )
        assertEquals(ConnectionIndicatorTone.HEALTHY_GREEN, healthyPill.tone)

        val healthyBanner = resolvePairedSyncBannerState(
            sync = syncedOk,
            captureAllowed = true,
            pendingSyncCount = 0,
        )
        assertEquals(PairedSyncBannerTone.HEALTHY_GREEN, healthyBanner.tone)
    }

    @Test
    fun dayRolloverAutoAdvancesOnlyWhenViewingOldTodayAndKeepsHistoricalSelection() {
        val dec22 = LocalDate.of(2026, 12, 22)
        val dec23 = LocalDate.of(2026, 12, 23)
        val dec18 = LocalDate.of(2026, 12, 18)

        // Viewing yesterday ("old today") when calendar rolls over to Dec 23 -> auto-advance to Dec 23!
        val advanced = resolveDayRollover(
            selectedDate = dec22,
            lastKnownToday = dec22,
            currentToday = dec23,
        )
        assertTrue(advanced.advancedToNewToday)
        assertEquals(dec23, advanced.nextSelectedDate)
        assertEquals(dec23, advanced.nextLastKnownToday)

        // Manually browsing historical Dec 18 when calendar rolls over -> stay on Dec 18!
        val keptHistory = resolveDayRollover(
            selectedDate = dec18,
            lastKnownToday = dec22,
            currentToday = dec23,
        )
        assertFalse(keptHistory.advancedToNewToday)
        assertEquals(dec18, keptHistory.nextSelectedDate)
        assertEquals(dec23, keptHistory.nextLastKnownToday)

        // Same day resume -> no change
        val sameDay = resolveDayRollover(
            selectedDate = dec23,
            lastKnownToday = dec23,
            currentToday = dec23,
        )
        assertFalse(sameDay.advancedToNewToday)
        assertEquals(dec23, sameDay.nextSelectedDate)
    }

    @Test
    fun singleStarLabelUnifiedFiltersBookmarkCopyAndChatSessionSubtitleAreClean() {
        // [FN P3-1] Single star: button text has ZERO literal "★" prefix since StarFilled icon is rendered!
        assertEquals("标记重点", VOICE_BOOKMARK_BUTTON_LABEL)
        assertFalse(VOICE_BOOKMARK_BUTTON_LABEL.contains("★"))

        // [UX P2-6] Non-repetitive voice bookmark card title
        val defaultBm = VoiceBookmark(
            id = "bm-1",
            createdMs = 1766464062000L,
            offsetMs = 4000L,
            category = "highlight",
            label = "重点 · 00:04",
        )
        assertEquals("语音重点 · 00:04", formatVoiceBookmarkCardTitle(defaultBm))

        val customBm = VoiceBookmark(
            id = "bm-2",
            createdMs = 1766464062000L,
            offsetMs = 12000L,
            category = "decision",
            label = "采用方案 B",
        )
        assertEquals("采用方案 B · 00:12", formatVoiceBookmarkCardTitle(customBm))

        // [UX P1-8] Single unified Timeline filter row labels & order
        assertEquals(
            listOf("全部", "语音", "手记", "文档", "待办", "已归档"),
            TimelineFilter.entries.map { it.label },
        )

        // [UX P1-8] Transient short-audio notice detection
        assertTrue(isTransientCaptureNotice(TRANSIENT_SHORT_AUDIO_NOTICE))
        assertFalse(isTransientCaptureNotice("尚未开始收音"))

        // [UX P2-6] Recent Desktop Chat card never repeats line 1 verbatim on line 2
        val zone = ZoneId.of("Asia/Shanghai")
        val updatedMs = ZonedDateTime.of(2026, 12, 22, 11, 20, 0, 0, zone).toInstant().toEpochMilli()
        val duplicateSession = DesktopSessionCard(
            id = "s-1",
            title = "添加热词 星云检索引擎",
            backend = "local",
            turnCount = 1,
            updatedAtMs = updatedMs,
            preview = "添加热词 星云检索引擎",
        )
        assertEquals("更新于 12-22 11:20", formatDesktopSessionSubtitle(duplicateSession, zone))

        val distinctSession = duplicateSession.copy(preview = "已将「星云检索引擎」加入专属热词表。")
        assertEquals("已将「星云检索引擎」加入专属热词表。", formatDesktopSessionSubtitle(distinctSession, zone))

        // [56-UX P3] Harmonized plain-Chinese proactive perception toggle label (zero raw "VAD")
        assertEquals("主动感知（人声自动收音）", PROACTIVE_PERCEPTION_TOGGLE_LABEL)
        assertFalse(PROACTIVE_PERCEPTION_TOGGLE_LABEL.contains("VAD", ignoreCase = true))
    }

    @Test
    fun postPairingSyncErrorsNeverBlameSixDigitCodeAndRetryBrieflyAfterApproval() {
        val causes = listOf(
            IllegalArgumentException("Failed requirement."),
            javax.net.ssl.SSLHandshakeException("Handshake failed"),
            java.io.EOFException("EOF"),
            IOException("Connection reset"),
            IllegalStateException("Peer approval commit race"),
            RuntimeException("Transient error"),
        )

        // 1. Once pairing already succeeded, NO error ever blames the 6-digit sync code!
        for (cause in causes) {
            val formatted = SyncCoordinator.formatUserFacingSyncError(
                cause = cause,
                isShortCode = true,
                isPairing = true,
                pairingAlreadySucceeded = true,
            )
            assertEquals(SyncCoordinator.POST_PAIR_SYNC_PENDING_MESSAGE, formatted)
            assertFalse(
                "Post-pair error must NEVER mention 6 位同步码校验未通过: $formatted",
                formatted.contains("6 位同步码"),
            )
            assertFalse(formatted.contains("校验未通过"))
        }

        // 2. Non-pairing sync errors must NEVER emit 6-digit sync code errors even if isShortCode is accidentally set
        val nonPairingErr = SyncCoordinator.formatUserFacingSyncError(
            cause = IllegalArgumentException("Failed requirement."),
            isShortCode = true,
            isPairing = false,
            pairingAlreadySucceeded = false,
        )
        assertFalse(nonPairingErr.contains("6 位同步码"))

        // 3. Genuine short-code pairing handshake rejection still reports the 6-digit code error accurately
        val realCodeRejection = SyncCoordinator.formatUserFacingSyncError(
            cause = java.io.EOFException("EOF"),
            isShortCode = true,
            isPairing = true,
            pairingAlreadySucceeded = false,
        )
        assertTrue(realCodeRejection.contains("6 位同步码"))

        // 4. executePostPairInitialSync retries once after 250ms if first poll races Desktop approval commit
        val slept = mutableListOf<Long>()
        var callCount = 0
        val recovered = SyncCoordinator.executePostPairInitialSync(
            retryDelayMs = 250L,
            sleep = { slept.add(it) },
        ) {
            callCount++
            if (callCount == 1) {
                UnifiedSyncReport(
                    succeeded = false,
                    anyOk = false,
                    hostUnreachable = true,
                    flushedMutations = 0,
                    receiptsPending = false,
                    lastError = IOException("Connection reset during commit"),
                )
            } else {
                UnifiedSyncReport(
                    succeeded = true,
                    anyOk = true,
                    hostUnreachable = false,
                    flushedMutations = 0,
                    receiptsPending = false,
                )
            }
        }
        assertTrue(recovered.synced)
        assertEquals(2, recovered.attempts)
        assertEquals(listOf(250L), slept)

        // 5. If both initial sync attempts transiently fail, return calm pending message (never 6-digit error!)
        val sleptFail = mutableListOf<Long>()
        val pending = SyncCoordinator.executePostPairInitialSync(
            retryDelayMs = 250L,
            sleep = { sleptFail.add(it) },
        ) {
            throw IllegalArgumentException("Failed requirement.")
        }
        assertFalse(pending.synced)
        assertEquals(2, pending.attempts)
        assertEquals(listOf(250L), sleptFail)
        assertEquals(SyncCoordinator.POST_PAIR_SYNC_PENDING_MESSAGE, pending.message)
        assertFalse(pending.message!!.contains("6 位同步码"))
    }

    @Test
    fun receiptRebindResetsStaleReceiptsOnApprovedRepairWithChangedCertFingerprintEvenForSamePrimaryId() {
        // Explicit re-pair to a fresh/cloned Desktop sharing the same primaryDeviceId but new TLS cert
        val changedCertRepair = decideReceiptRebind(
            boundPrimary = "primary-a",
            newPrimary = "primary-a",
            previousPairedPrimary = "primary-a",
            previousHostFingerprint = "fp-old-profile",
            newHostFingerprint = "fp-new-profile",
            approvedPairing = true,
        )
        assertTrue(changedCertRepair.shouldRebind)
        assertTrue(changedCertRepair.resetReceipts)
        assertEquals("primary-a:fp-old-profile", changedCertRepair.formerOwnerKey)

        // Explicit re-pair to the exact same Desktop cert MUST still reset & quarantine prior-gen clips
        // so stale-generation manifests from an older trust generation never cause head-of-line sync deadlock (P0-06).
        val sameCertRepair = decideReceiptRebind(
            boundPrimary = "primary-a",
            newPrimary = "primary-a",
            previousPairedPrimary = "primary-a",
            previousHostFingerprint = "fp-same",
            newHostFingerprint = "fp-same",
            approvedPairing = true,
        )
        assertTrue(sameCertRepair.shouldRebind)
        assertTrue(sameCertRepair.resetReceipts)
        assertEquals("primary-a:prev-gen", sameCertRepair.formerOwnerKey)

        // Normal non-pairing reconnect to same primary does not reset receipts
        val normalReconnect = decideReceiptRebind(
            boundPrimary = "primary-a",
            newPrimary = "primary-a",
            previousPairedPrimary = "primary-a",
            previousHostFingerprint = null,
            newHostFingerprint = "fp-same",
            approvedPairing = false,
        )
        assertFalse(normalReconnect.shouldRebind)
        assertFalse(normalReconnect.resetReceipts)

        // Switching to a different primaryDeviceId resets receipts and records previous primary as owner
        val primaryHandoff = decideReceiptRebind(
            boundPrimary = "primary-a",
            newPrimary = "primary-b",
            previousPairedPrimary = "primary-a",
            previousHostFingerprint = "fp-a",
            newHostFingerprint = "fp-b",
            approvedPairing = true,
        )
        assertTrue(primaryHandoff.shouldRebind)
        assertTrue(primaryHandoff.resetReceipts)
        assertEquals("primary-a", primaryHandoff.formerOwnerKey)
    }
}
