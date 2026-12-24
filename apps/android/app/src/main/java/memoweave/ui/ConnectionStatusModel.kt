package memoweave.ui

import memoweave.capture.CapturePhase
import memoweave.capture.CaptureStatus
import memoweave.capture.SCHEDULE_STATE_SNOOZED
import memoweave.capture.formatScheduleSleepBadge
import memoweave.sync.PhoneSyncStatus

enum class ConnectionIndicatorTone {
    RECORDING_RED,
    STANDBY_BLUE,
    SLEEPING_SLATE,
    HEALTHY_GREEN,
    WARNING_AMBER,
    UNPAIRED_GREY,
}

data class ConnectionPillState(
    val tone: ConnectionIndicatorTone,
    val label: String,
    val detail: String,
    val isAuthorized: Boolean,
    val pendingDrafts: Int,
)

enum class PairedSyncBannerTone {
    HEALTHY_GREEN,
    WARNING_AMBER,
}

data class PairedSyncBannerState(
    val tone: PairedSyncBannerTone,
    val headline: String,
    val detail: String?,
)

const val PERSISTENT_PAIRED_HEADLINE = "已持久配对 · 离线照常收音，回局域网自动同步"
const val PERSISTENT_PAIRED_FAILED_HEADLINE = "已持久配对 · 最近一次同步未完成"
const val PERSISTENT_PAIRED_REMOTE_PAUSED_HEADLINE = "电脑端已暂停采集授权（恢复授权后自动继续同步）"

fun computeTotalPendingSyncCount(
    pendingChatDrafts: Int = 0,
    pendingKbMutations: Int = 0,
    pendingAudioUploads: Int = 0,
): Int = pendingChatDrafts.coerceAtLeast(0) +
    pendingKbMutations.coerceAtLeast(0) +
    pendingAudioUploads.coerceAtLeast(0)

fun resolvePairedSyncBannerState(
    sync: PhoneSyncStatus,
    captureAllowed: Boolean = true,
    pendingSyncCount: Int = 0,
): PairedSyncBannerState {
    if (!captureAllowed) {
        val detail = sync.lastSyncClock?.let { "上次核对 $it · 请在电脑「设置 → 采集与设备」恢复授权" }
            ?: "请在电脑「设置 → 采集与设备」恢复手机采集授权"
        return PairedSyncBannerState(
            tone = PairedSyncBannerTone.WARNING_AMBER,
            headline = PERSISTENT_PAIRED_REMOTE_PAUSED_HEADLINE,
            detail = detail,
        )
    }
    if (sync.lastSyncFailed) {
        val failureDetail = sync.text.takeIf {
            it.isNotBlank() &&
                it != PERSISTENT_PAIRED_HEADLINE &&
                it != "已配对，等待同步"
        } ?: "请确认电脑已开启局域网监听且在同一 Wi-Fi 下，可点击「立即同步」重试"
        val enrichedDetail = if (pendingSyncCount > 0) {
            "当前有 $pendingSyncCount 条待同步 · $failureDetail"
        } else {
            failureDetail
        }
        return PairedSyncBannerState(
            tone = PairedSyncBannerTone.WARNING_AMBER,
            headline = PERSISTENT_PAIRED_FAILED_HEADLINE,
            detail = enrichedDetail,
        )
    }
    if (pendingSyncCount > 0) {
        val detail = sync.lastSyncClock?.let { "上次同步 $it · 点击「立即同步」或回局域网自动同步" }
            ?: "点击「立即同步」或回到局域网后自动同步"
        return PairedSyncBannerState(
            tone = PairedSyncBannerTone.WARNING_AMBER,
            headline = "有 $pendingSyncCount 条待同步",
            detail = detail,
        )
    }
    val secondaryNote = sync.text.takeIf {
        it.isNotBlank() &&
            it != PERSISTENT_PAIRED_HEADLINE &&
            it != "已配对，等待同步"
    } ?: sync.lastSyncClock?.let { "上次同步 $it" }
    return PairedSyncBannerState(
        tone = PairedSyncBannerTone.HEALTHY_GREEN,
        headline = PERSISTENT_PAIRED_HEADLINE,
        detail = secondaryNote,
    )
}

fun resolveConnectionPillState(
    status: CaptureStatus,
    sync: PhoneSyncStatus,
    captureAllowed: Boolean,
    pendingDrafts: Int = 0,
    nowMs: Long = System.currentTimeMillis(),
    zoneId: java.time.ZoneId = java.time.ZoneId.systemDefault(),
    pendingKbMutations: Int = 0,
    pendingAudioUploads: Int = status.pendingAudioUploads,
): ConnectionPillState {
    val totalPending = computeTotalPendingSyncCount(
        pendingChatDrafts = pendingDrafts,
        pendingKbMutations = pendingKbMutations,
        pendingAudioUploads = pendingAudioUploads,
    )
    val isRecording = status.phase == CapturePhase.Recording ||
        status.phase == CapturePhase.Quiet ||
        status.phase == CapturePhase.AutoRecording
    val isStandby = status.phase == CapturePhase.Standby
    val isPaused = status.phase == CapturePhase.Paused
    val needsAuth = sync.paired && (
        !captureAllowed ||
            status.reason.contains("尚未授权") ||
            status.reason.contains("等待电脑授权")
        )

    if (isRecording) {
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.RECORDING_RED,
            label = "正在收音",
            detail = if (sync.paired) "正在本地加密收音，联网后自动同步电脑" else "本地收音中（未配对电脑）",
            isAuthorized = captureAllowed,
            pendingDrafts = totalPending,
        )
    }

    if (!sync.paired) {
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.UNPAIRED_GREY,
            label = "未配对电脑",
            detail = "扫码或输入电脑 6 位同步码一键配对；未配对也可本地收音",
            isAuthorized = false,
            pendingDrafts = totalPending,
        )
    }

    if (needsAuth) {
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.WARNING_AMBER,
            label = "等待电脑授权",
            detail = PERSISTENT_PAIRED_REMOTE_PAUSED_HEADLINE,
            isAuthorized = false,
            pendingDrafts = totalPending,
        )
    }

    if (isStandby) {
        if (status.isScheduleSleeping) {
            val isSnoozed = status.scheduleState == SCHEDULE_STATE_SNOOZED
            val detail = if (isSnoozed) {
                "已暂停至明日，期间不录音"
            } else {
                formatScheduleSleepBadge(status.scheduleState, status.nextScheduleTransitionMs, zoneId, nowMs)
            }
            return ConnectionPillState(
                tone = ConnectionIndicatorTone.SLEEPING_SLATE,
                label = if (isSnoozed) "今日已暂停" else "非感知时段休眠",
                detail = detail,
                isAuthorized = true,
                pendingDrafts = totalPending,
            )
        }
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.STANDBY_BLUE,
            label = "主动感知监听中",
            detail = "检测到人声自动录制，静音不存空片",
            isAuthorized = true,
            pendingDrafts = totalPending,
        )
    }

    if (isPaused) {
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.WARNING_AMBER,
            label = "已暂停收音",
            detail = "收音已暂停，可随时恢复或停止",
            isAuthorized = true,
            pendingDrafts = totalPending,
        )
    }

    if (sync.lastSyncFailed || sync.workError != null || sync.timelineError != null) {
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.WARNING_AMBER,
            label = "电脑暂未连通",
            detail = sync.text.ifBlank { "请确认电脑已开启局域网监听且在同一 Wi-Fi 下" },
            isAuthorized = true,
            pendingDrafts = totalPending,
        )
    }

    if (totalPending > 0) {
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.WARNING_AMBER,
            label = "有 $totalPending 条待同步",
            detail = "点击「立即同步」将手机记录与录音同步到电脑",
            isAuthorized = true,
            pendingDrafts = totalPending,
        )
    }

    if (!sync.connected && sync.lastSuccessElapsedMs == null) {
        return ConnectionPillState(
            tone = ConnectionIndicatorTone.WARNING_AMBER,
            label = "已配对 · 待核对",
            detail = sync.text.ifBlank { "尚未在本次会话核对电脑在线状态，点击「立即同步」检查连接" },
            isAuthorized = true,
            pendingDrafts = 0,
        )
    }

    val clockSuffix = sync.lastSyncClock?.let { " · $it" } ?: ""
    return ConnectionPillState(
        tone = ConnectionIndicatorTone.HEALTHY_GREEN,
        label = "电脑已连接",
        detail = "已持久配对 · 离线照常收音，回局域网自动同步$clockSuffix",
        isAuthorized = true,
        pendingDrafts = 0,
    )
}
