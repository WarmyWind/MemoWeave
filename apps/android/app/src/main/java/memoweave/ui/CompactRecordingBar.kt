package memoweave.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.capture.AudioHealthTone
import memoweave.capture.AudioSensitivityPreset
import memoweave.capture.CapturePhase
import memoweave.capture.CaptureStatus
import memoweave.capture.LiveAudioMeter
import memoweave.capture.LiveAudioMeterState
import memoweave.capture.SCHEDULE_STATE_SNOOZED
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCategory
import memoweave.capture.formatScheduleSleepBadge
import memoweave.capture.resolveAudioHealthPresentation
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

@Composable
private fun CompactLivePulseIndicator(
    meter: LiveAudioMeterState,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val health = remember(meter) { resolveAudioHealthPresentation(meter) }
    val barBrush = when (health.tone) {
        AudioHealthTone.WARNING -> Brush.verticalGradient(listOf(colors.amber, colors.amber))
        AudioHealthTone.SPEAKING -> Brush.verticalGradient(listOf(colors.weave, colors.brand))
        AudioHealthTone.STANDBY -> Brush.verticalGradient(listOf(colors.weave.copy(alpha = 0.65f), colors.brand.copy(alpha = 0.55f)))
    }
    val tail = remember(meter.bars) {
        val src = meter.bars
        if (src.size >= 4) src.takeLast(4) else List(4) { 0.18f }
    }
    Row(
        modifier = modifier
            .width(18.dp)
            .height(14.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        tail.forEachIndexed { idx, lvl ->
            val target = lvl.coerceIn(0.22f, 1f)
            val anim by animateFloatAsState(
                targetValue = target,
                animationSpec = spring(dampingRatio = 0.72f, stiffness = 460f),
                label = "compact-bar-$idx",
            )
            Box(
                Modifier
                    .weight(1f)
                    .fillMaxHeight(anim)
                    .clip(RoundedCornerShape(99.dp))
                    .background(barBrush),
            )
        }
    }
}

@Composable
private fun CompactLiveSubtitle(
    isLive: Boolean,
    isSleeping: Boolean,
    savedOnPhone: Int,
    processedOnPrimary: Int,
    externalMeter: LiveAudioMeterState?,
) {
    val colors = MemoWeaveTheme.colors
    val collectedMeter by LiveAudioMeter.state.collectAsState()
    val meter = externalMeter ?: collectedMeter
    Text(
        when {
            isSleeping -> "本机 $savedOnPhone · 非感知时段不录音 · 展开控制"
            isLive && meter.active -> {
                val health = resolveAudioHealthPresentation(meter)
                "${health.pillText} · 展开控制"
            }
            else -> "本机 $savedOnPhone · 电脑整理 $processedOnPrimary · 展开控制"
        },
        style = MaterialTheme.typography.labelSmall,
        color = if (isLive && meter.active && (meter.clipping || meter.highAmbientNoise)) {
            colors.amberText
        } else {
            colors.textMuted
        },
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}

@Composable
private fun CompactLivePulseSlot(
    isLive: Boolean,
    isSleeping: Boolean,
    externalMeter: LiveAudioMeterState?,
) {
    if (!isLive || isSleeping) return
    val collectedMeter by LiveAudioMeter.state.collectAsState()
    val meter = externalMeter ?: collectedMeter
    if (meter.active) {
        CompactLivePulseIndicator(meter = meter)
    }
}

@Composable
private fun CompactCaptureButtons(
    isLive: Boolean,
    isActive: Boolean,
    isStandby: Boolean,
    startLabel: String,
    startEnabled: Boolean,
    onStart: () -> Unit,
    onPause: () -> Unit,
    onStop: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val currentOnStart by rememberUpdatedState(onStart)
    val currentOnPause by rememberUpdatedState(onPause)
    val currentOnStop by rememberUpdatedState(onStop)

    if (isLive) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            FilledTonalButton(
                onClick = { currentOnPause() },
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp),
                modifier = Modifier.heightIn(min = 38.dp),
                shape = RoundedCornerShape(10.dp),
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = if (isActive) colors.liveRed else colors.brand,
                    contentColor = if (isActive) Color.White else colors.onBrand,
                ),
            ) {
                Text(if (isStandby) "暂停监听" else "暂停收音", style = MaterialTheme.typography.labelMedium, maxLines = 1)
            }
            OutlinedButton(
                onClick = { currentOnStop() },
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp),
                modifier = Modifier.heightIn(min = 38.dp),
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, if (isActive) colors.liveRedBorder else colors.border),
                colors = ButtonDefaults.outlinedButtonColors(
                    contentColor = if (isActive) colors.liveRed else colors.textPrimary,
                ),
            ) {
                Text("停止收音", style = MaterialTheme.typography.labelMedium, maxLines = 1)
            }
        }
    } else {
        Button(
            onClick = { currentOnStart() },
            enabled = startEnabled,
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
            modifier = Modifier.heightIn(min = 44.dp),
            shape = RoundedCornerShape(10.dp),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.brand,
                contentColor = colors.onBrand,
                disabledContainerColor = colors.disabledContainer,
                disabledContentColor = colors.disabledContent,
            ),
        ) {
            Icon(MemoWeaveIcons.Mic, contentDescription = null, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(6.dp))
            Text(startLabel, style = MaterialTheme.typography.labelMedium, maxLines = 1)
        }
    }
}

/**
 * Sleek 1-row expandable recording & VAD control bar living inside the Timeline LazyColumn
 * so scrolling unlocks 80%+ full-screen reading area while keeping capture 1 tap away.
 */
@Composable
fun CompactRecordingBar(
    status: CaptureStatus,
    startLabel: String,
    startEnabled: Boolean,
    onStart: () -> Unit,
    onPause: () -> Unit,
    onStop: () -> Unit,
    onToggleProactive: ((Boolean) -> Unit)? = null,
    onSnoozeToday: (() -> Unit)? = null,
    onResumeSnooze: (() -> Unit)? = null,
    liveMeter: LiveAudioMeterState? = null,
    sensitivityPreset: AudioSensitivityPreset? = null,
    onSelectSensitivity: ((AudioSensitivityPreset) -> Unit)? = null,
    recentBookmarks: List<VoiceBookmark> = emptyList(),
    onAddBookmark: ((VoiceBookmarkCategory, Long) -> VoiceBookmark?)? = null,
    onDeleteBookmark: ((String) -> Unit)? = null,
    onSelectBookmark: ((VoiceBookmark) -> Unit)? = null,
    onSyncStatsClick: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    var expanded by rememberSaveable { mutableStateOf(false) }

    val isStandby = status.phase == CapturePhase.Standby
    val isSleeping = isStandby && status.isScheduleSleeping
    val isSnoozed = isStandby && status.scheduleState == SCHEDULE_STATE_SNOOZED
    val isAutoRecording = status.phase == CapturePhase.AutoRecording
    val isManualActive = status.phase == CapturePhase.Recording || status.phase == CapturePhase.Quiet
    val isActive = isManualActive || isAutoRecording
    val isLive = isActive || isStandby
    val isPaused = status.phase == CapturePhase.Paused
    val elapsedSec = if (isAutoRecording) status.speechFrames / 16000L else status.sampleFrames / 16000L
    val hasGuidance = !isLive && !isPaused && status.reason.length > 12

    val containerColor by animateColorAsState(
        targetValue = when {
            isActive -> colors.liveRedSurface
            isSleeping -> colors.indigoSoft
            isStandby -> colors.standbySurface
            isPaused -> colors.amberSurface
            else -> colors.surface
        },
        animationSpec = tween(220),
        label = "compact-rec-container",
    )
    val borderColor by animateColorAsState(
        targetValue = when {
            isActive -> colors.liveRedBorder
            isSleeping -> colors.border
            isStandby -> colors.weaveBorder
            isPaused -> colors.amberBorder
            else -> colors.border
        },
        animationSpec = tween(220),
        label = "compact-rec-border",
    )

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (!expanded) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(14.dp),
                color = containerColor,
                border = BorderStroke(1.dp, borderColor),
            ) {
                Column(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (isSleeping) {
                        CompactSleepingContent(
                            status = status,
                            isSnoozed = isSnoozed,
                            onExpand = { expanded = true },
                            onSnoozeToday = onSnoozeToday,
                            onResume = { onResumeSnooze?.invoke() ?: onStart() },
                            onStop = onStop,
                        )
                    } else Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Row(
                            modifier = Modifier
                                .weight(1f)
                                .semantics { contentDescription = "收音状态栏，点击展开详细控制" }
                                .clickable { expanded = true }
                                .padding(vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(7.dp),
                        ) {
                            when {
                                isActive -> PulsingLiveDot(active = true, color = colors.liveRed)
                                isSleeping -> PulsingLiveDot(active = false, color = colors.indigo)
                                isStandby -> PulsingLiveDot(active = true, color = colors.brand)
                                isPaused -> PulsingLiveDot(active = false, color = colors.amber)
                                else -> Icon(
                                    MemoWeaveIcons.Mic,
                                    contentDescription = null,
                                    tint = colors.brand,
                                    modifier = Modifier.size(17.dp),
                                )
                            }
                            Column(Modifier.weight(1f, fill = false)) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Text(
                                        when {
                                            isAutoRecording -> "自动录制中"
                                            isSleeping -> memoweave.capture.formatScheduleSleepBadge(status.scheduleState, status.nextScheduleTransitionMs)
                                            isStandby -> "主动感知待机"
                                            isManualActive -> "正在收音"
                                            isPaused -> "已暂停收音"
                                            else -> "随身收音"
                                        },
                                        style = MaterialTheme.typography.titleSmall.copy(
                                            fontWeight = FontWeight.SemiBold,
                                            color = when {
                                                isActive -> colors.liveRed
                                                isSleeping -> colors.indigo
                                                isStandby -> colors.brandDark
                                                isPaused -> colors.amberText
                                                else -> colors.textPrimary
                                            },
                                        ),
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f, fill = false),
                                    )
                                    if (isActive || (isPaused && elapsedSec > 0L)) {
                                        Text(
                                            formatClockDuration(elapsedSec),
                                            style = MaterialTheme.typography.labelMedium.copy(
                                                fontFamily = FontFamily.Monospace,
                                                fontWeight = FontWeight.SemiBold,
                                                color = if (isActive) colors.liveRed else colors.amberText,
                                            ),
                                            maxLines = 1,
                                        )
                                    } else if (status.proactiveEnabled && !isSleeping) {
                                        Surface(
                                            shape = RoundedCornerShape(99.dp),
                                            color = colors.brandSoft,
                                        ) {
                                            Text(
                                                "自动",
                                                style = MaterialTheme.typography.labelSmall.copy(color = colors.brandDark),
                                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                                            )
                                        }
                                    }
                                }
                                CompactLiveSubtitle(
                                    isLive = isLive,
                                    isSleeping = isSleeping,
                                    savedOnPhone = status.savedOnPhone,
                                    processedOnPrimary = status.processedOnPrimary,
                                    externalMeter = liveMeter,
                                )
                            }
                            CompactLivePulseSlot(
                                isLive = isLive,
                                isSleeping = isSleeping,
                                externalMeter = liveMeter,
                            )
                            Icon(
                                MemoWeaveIcons.ChevronDown,
                                contentDescription = "展开收音与主动感知面板",
                                tint = colors.textMuted,
                                modifier = Modifier.size(16.dp),
                            )
                        }

                        CompactCaptureButtons(
                            isLive = isLive,
                            isActive = isActive,
                            isStandby = isStandby,
                            startLabel = startLabel,
                            startEnabled = startEnabled,
                            onStart = onStart,
                            onPause = onPause,
                            onStop = onStop,
                        )
                    }

                    if (isLive && !isSleeping && onAddBookmark != null) {
                        VoiceBookmarkLiveActionStrip(
                            status = status,
                            onAddBookmark = onAddBookmark,
                            compact = true,
                        )
                    }

                    if (hasGuidance) {
                        Text(
                            status.reason,
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.amberText,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }

        AnimatedVisibility(visible = expanded) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                RecordingCard(
                    status = status,
                    startLabel = startLabel,
                    startEnabled = startEnabled,
                    onStart = onStart,
                    onPause = onPause,
                    onStop = onStop,
                    onToggleProactive = onToggleProactive,
                    onSnoozeToday = onSnoozeToday,
                    onResumeSnooze = onResumeSnooze,
                    liveMeter = liveMeter,
                    sensitivityPreset = sensitivityPreset,
                    onSelectSensitivity = onSelectSensitivity,
                    recentBookmarks = recentBookmarks,
                    onAddBookmark = onAddBookmark,
                    onDeleteBookmark = onDeleteBookmark,
                    onSelectBookmark = onSelectBookmark,
                    onSyncStatsClick = onSyncStatsClick,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(
                        onClick = { expanded = false },
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                        modifier = Modifier.height(30.dp),
                    ) {
                        Icon(MemoWeaveIcons.ChevronUp, contentDescription = null, tint = colors.textMuted, modifier = Modifier.size(15.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("收起收音面板", style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted))
                    }
                }
            }
        }
    }
}

@Composable
private fun CompactSleepingContent(
    status: CaptureStatus,
    isSnoozed: Boolean,
    onExpand: () -> Unit,
    onSnoozeToday: (() -> Unit)?,
    onResume: () -> Unit,
    onStop: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val title = if (isSnoozed) {
        "今日已暂停"
    } else {
        formatScheduleSleepBadge(status.scheduleState, status.nextScheduleTransitionMs)
    }
    val subtitle = if (isSnoozed) {
        "本机 ${status.savedOnPhone} · 已暂停至明日，期间不录音 · 展开控制"
    } else {
        "本机 ${status.savedOnPhone} · 非感知时段不录音 · 展开控制"
    }
    Row(
        modifier = Modifier.fillMaxWidth().clickable(onClick = onExpand).padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        PulsingLiveDot(active = false, color = colors.indigo)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                title,
                style = MaterialTheme.typography.titleSmall.copy(
                    fontWeight = FontWeight.SemiBold,
                    color = colors.indigo,
                ),
                maxLines = 2,
                softWrap = true,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                subtitle,
                style = MaterialTheme.typography.labelSmall,
                color = colors.textMuted,
                maxLines = 2,
                softWrap = true,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Icon(
            MemoWeaveIcons.ChevronDown,
            contentDescription = "展开收音与主动感知面板",
            tint = colors.textMuted,
            modifier = Modifier.size(16.dp),
        )
    }
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (isSnoozed) {
            FilledTonalButton(
                onClick = onResume,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 0.dp),
                modifier = Modifier.weight(1f).heightIn(min = 38.dp),
                shape = RoundedCornerShape(10.dp),
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = colors.brand,
                    contentColor = colors.onBrand,
                ),
            ) { Text("恢复", style = MaterialTheme.typography.labelMedium, maxLines = 1) }
        } else if (onSnoozeToday != null) {
            OutlinedButton(
                onClick = onSnoozeToday,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 0.dp),
                modifier = Modifier.weight(1f).heightIn(min = 38.dp),
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, colors.border),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.textPrimary),
            ) { Text("今天暂停", style = MaterialTheme.typography.labelMedium, maxLines = 1) }
        }
        OutlinedButton(
            onClick = onStop,
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 0.dp),
            modifier = Modifier.weight(1f).heightIn(min = 38.dp),
            shape = RoundedCornerShape(10.dp),
            border = BorderStroke(1.dp, colors.border),
            colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.textPrimary),
        ) { Text("停止监听", style = MaterialTheme.typography.labelMedium, maxLines = 1) }
    }
}
