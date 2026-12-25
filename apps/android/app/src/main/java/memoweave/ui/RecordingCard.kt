package memoweave.ui

import android.os.SystemClock
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import kotlin.math.PI
import kotlin.math.sin
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import memoweave.capture.AudioHealthTone
import memoweave.capture.AudioSensitivityPreset
import memoweave.capture.CapturePhase
import memoweave.capture.CaptureStatus
import memoweave.capture.LiveAudioMeter
import memoweave.capture.LiveAudioMeterState
import memoweave.capture.SCHEDULE_STATE_SNOOZED
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCategory
import memoweave.capture.formatBookmarkOffset
import memoweave.capture.formatHm
import memoweave.capture.formatScheduleSleepBadge
import memoweave.capture.resolveAudioHealthPresentation
import memoweave.ui.theme.*
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

fun computeLiveBookmarkOffsetMs(
    status: CaptureStatus,
    nowElapsedMs: Long = SystemClock.elapsedRealtime(),
    currentSegmentSampleFrames: Long? = memoweave.capture.CaptureService.currentSegmentSampleFramesFor(status.startedElapsedMs),
): Long = when {
    status.phase == CapturePhase.AutoRecording && status.speechFrames > 0L ->
        status.speechFrames * 1000L / 16_000L
    status.phase == CapturePhase.Standby ->
        0L
    currentSegmentSampleFrames != null && currentSegmentSampleFrames >= 0L ->
        currentSegmentSampleFrames * 1000L / 16_000L
    status.startedElapsedMs != null ->
        (nowElapsedMs - status.startedElapsedMs).coerceAtLeast(0L)
    status.sampleFrames > 0L ->
        status.sampleFrames * 1000L / 16_000L
    else -> 0L
}

@Composable
fun voiceBookmarkCategoryColors(category: VoiceBookmarkCategory): Pair<Color, Color> {
    val colors = MemoWeaveTheme.colors
    return when (category) {
        VoiceBookmarkCategory.HIGHLIGHT -> colors.amberSurface to colors.amberText
        VoiceBookmarkCategory.DECISION -> colors.indigoSoft to colors.indigo
        VoiceBookmarkCategory.ACTION -> colors.brandSoft to colors.brandDark
        VoiceBookmarkCategory.QUESTION -> colors.violetSoft to colors.violet
    }
}

@Composable
fun LiveAudioHealthWaveformBar(
    meter: LiveAudioMeterState,
    active: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val health = remember(meter) { resolveAudioHealthPresentation(meter) }
    val barColor = when (health.tone) {
        AudioHealthTone.WARNING -> colors.amber
        AudioHealthTone.SPEAKING -> colors.brand
        AudioHealthTone.STANDBY -> colors.textMuted.copy(alpha = 0.55f)
    }
    val pillBg = when (health.tone) {
        AudioHealthTone.WARNING -> colors.amberSurface
        AudioHealthTone.SPEAKING -> colors.brandSoft
        AudioHealthTone.STANDBY -> colors.surfaceMuted
    }
    val pillFg = when (health.tone) {
        AudioHealthTone.WARNING -> colors.amberText
        AudioHealthTone.SPEAKING -> colors.brandDark
        AudioHealthTone.STANDBY -> colors.textSecondary
    }
    val cardBorder = when (health.tone) {
        AudioHealthTone.WARNING -> colors.amberBorder
        AudioHealthTone.SPEAKING -> colors.brandBorder
        AudioHealthTone.STANDBY -> colors.border
    }

    val breathTransition = rememberInfiniteTransition(label = "live-health-wave")
    val breathPhase by breathTransition.animateFloat(
        initialValue = 0f,
        targetValue = (2.0 * PI).toFloat(),
        animationSpec = infiniteRepeatable(tween(2000, easing = LinearEasing), RepeatMode.Restart),
        label = "live-health-phase",
    )

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = colors.surface.copy(alpha = 0.94f),
        border = BorderStroke(1.dp, cardBorder),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Surface(
                    shape = RoundedCornerShape(99.dp),
                    color = pillBg,
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                    ) {
                        Box(
                            Modifier
                                .size(6.dp)
                                .clip(CircleShape)
                                .background(barColor),
                        )
                        Text(
                            text = health.pillText,
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = pillFg,
                                fontWeight = FontWeight.SemiBold,
                            ),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                Text(
                    text = health.levelDbText,
                    style = MaterialTheme.typography.labelSmall.copy(
                        fontFamily = FontFamily.Monospace,
                        fontFeatureSettings = "tnum",
                        color = if (health.tone == AudioHealthTone.WARNING) colors.amberText else colors.textMuted,
                    ),
                    maxLines = 1,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(26.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val rawBars = if (meter.bars.size == LiveAudioMeter.BAR_COUNT) {
                    meter.bars
                } else {
                    List(LiveAudioMeter.BAR_COUNT) { i -> meter.bars.getOrElse(i) { 0f } }
                }
                rawBars.forEachIndexed { index, level ->
                    val targetHeight = if (active) {
                        if (level <= 0.14f) {
                            val wave = ((sin((breathPhase + index * 0.58f).toDouble()) + 1.0) * 0.5).toFloat()
                            0.14f + wave * 0.10f
                        } else {
                            level.coerceIn(0.18f, 1f)
                        }
                    } else {
                        0.15f
                    }
                    val animatedHeight by animateFloatAsState(
                        targetValue = targetHeight,
                        animationSpec = tween(durationMillis = 85),
                        label = "live-bar-$index",
                    )
                    val barAlpha = if (active) 0.94f else 0.36f
                    val waveBrush = when (health.tone) {
                        AudioHealthTone.SPEAKING -> Brush.verticalGradient(
                            listOf(colors.weave.copy(alpha = barAlpha), colors.brand.copy(alpha = barAlpha)),
                        )
                        AudioHealthTone.WARNING -> Brush.verticalGradient(
                            listOf(colors.amber.copy(alpha = barAlpha), colors.amber.copy(alpha = barAlpha)),
                        )
                        AudioHealthTone.STANDBY -> Brush.verticalGradient(
                            listOf(colors.weave.copy(alpha = barAlpha * 0.7f), colors.brand.copy(alpha = barAlpha * 0.6f)),
                        )
                    }
                    Box(
                        Modifier
                            .weight(1f)
                            .fillMaxHeight(animatedHeight)
                            .clip(RoundedCornerShape(99.dp))
                            .background(waveBrush),
                    )
                }
            }
        }
    }
}

const val VOICE_BOOKMARK_BUTTON_LABEL = "标记重点"
const val PROACTIVE_PERCEPTION_TOGGLE_LABEL = "主动感知（人声自动收音）"

@Composable
fun LiveAudioMeterWaveformSection(
    active: Boolean,
    modifier: Modifier = Modifier,
) {
    val liveMeter by LiveAudioMeter.state.collectAsState()
    LiveAudioHealthWaveformBar(
        meter = liveMeter,
        active = active,
        modifier = modifier,
    )
}

@Composable
fun VoiceBookmarkLiveActionStrip(
    status: CaptureStatus,
    onAddBookmark: (VoiceBookmarkCategory, Long) -> VoiceBookmark?,
    compact: Boolean = false,
    sessionBookmarkCount: Int = 0,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val haptics = LocalHapticFeedback.current
    val sessionKey = status.startedElapsedMs
    var showCategories by remember(sessionKey) { mutableStateOf(false) }
    var confirmationText by remember(sessionKey) { mutableStateOf<String?>(null) }
    var markedCount by remember(sessionKey) {
        mutableStateOf(sessionBookmarkCount.coerceAtLeast(0))
    }

    LaunchedEffect(sessionKey, sessionBookmarkCount) {
        val safeCount = sessionBookmarkCount.coerceAtLeast(0)
        if (safeCount > markedCount) {
            markedCount = safeCount
        }
    }

    LaunchedEffect(confirmationText) {
        if (confirmationText != null) {
            delay(3_200L)
            confirmationText = null
        }
    }

    fun triggerBookmark(category: VoiceBookmarkCategory) {
        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
        val offsetMs = computeLiveBookmarkOffsetMs(status)
        val saved = onAddBookmark(category, offsetMs)
        val displayOffset = formatBookmarkOffset(saved?.offsetMs ?: offsetMs)
        markedCount++
        confirmationText = "${category.confirmPrefix} $displayOffset · 已加入同步队列"
        showCategories = true
    }

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            FilledTonalButton(
                onClick = { triggerBookmark(VoiceBookmarkCategory.HIGHLIGHT) },
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = if (compact) 38.dp else 44.dp),
                shape = RoundedCornerShape(10.dp),
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = colors.amberSurface,
                    contentColor = colors.amberText,
                ),
            ) {
                Icon(
                    MemoWeaveIcons.StarFilled,
                    contentDescription = null,
                    tint = colors.amber,
                    modifier = Modifier.size(15.dp),
                )
                Spacer(Modifier.width(5.dp))
                Text(
                    VOICE_BOOKMARK_BUTTON_LABEL,
                    style = MaterialTheme.typography.labelLarge.copy(
                        fontWeight = FontWeight.SemiBold,
                        color = colors.amberText,
                    ),
                    maxLines = 1,
                )
                if (markedCount > 0) {
                    Spacer(Modifier.width(6.dp))
                    Surface(
                        shape = RoundedCornerShape(99.dp),
                        color = colors.amber.copy(alpha = 0.18f),
                    ) {
                        Text(
                            "$markedCount",
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = colors.amberText,
                                fontWeight = FontWeight.Bold,
                                fontFeatureSettings = "tnum",
                            ),
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                        )
                    }
                }
            }
            OutlinedButton(
                onClick = { showCategories = !showCategories },
                modifier = Modifier.heightIn(min = if (compact) 38.dp else 44.dp),
                shape = RoundedCornerShape(10.dp),
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
                border = BorderStroke(1.dp, if (showCategories) colors.brandBorder else colors.border),
                colors = ButtonDefaults.outlinedButtonColors(
                    contentColor = if (showCategories) colors.brandDark else colors.textSecondary,
                ),
            ) {
                Text(
                    if (showCategories) "收起分类" else "决策/待办",
                    style = MaterialTheme.typography.labelMedium,
                    maxLines = 1,
                )
            }
        }

        AnimatedVisibility(visible = confirmationText != null) {
            confirmationText?.let { msg ->
                Surface(
                    shape = RoundedCornerShape(99.dp),
                    color = colors.greenSurface,
                    border = BorderStroke(1.dp, colors.greenBorder),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                    ) {
                        Icon(
                            MemoWeaveIcons.Check,
                            contentDescription = null,
                            tint = colors.green,
                            modifier = Modifier.size(13.dp),
                        )
                        Text(
                            msg,
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = colors.green,
                                fontWeight = FontWeight.SemiBold,
                                fontFeatureSettings = "tnum",
                            ),
                            maxLines = 1,
                        )
                    }
                }
            }
        }

        AnimatedVisibility(visible = showCategories) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                VoiceBookmarkCategory.entries.forEach { cat ->
                    val (bg, fg) = voiceBookmarkCategoryColors(cat)
                    Surface(
                        onClick = { triggerBookmark(cat) },
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = 34.dp),
                        shape = RoundedCornerShape(8.dp),
                        color = bg,
                        border = BorderStroke(1.dp, fg.copy(alpha = 0.25f)),
                    ) {
                        Box(
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 6.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = cat.label,
                                style = MaterialTheme.typography.labelSmall.copy(
                                    color = fg,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                                maxLines = 1,
                                softWrap = false,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun RecentVoiceBookmarksList(
    bookmarks: List<VoiceBookmark>,
    onDelete: (String) -> Unit,
    modifier: Modifier = Modifier,
    onSelectBookmark: ((VoiceBookmark) -> Unit)? = null,
) {
    if (bookmarks.isEmpty()) return
    val colors = MemoWeaveTheme.colors
    val zone = remember { ZoneId.systemDefault() }
    val clockFmt = remember { DateTimeFormatter.ofPattern("HH:mm:ss") }

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = colors.surface.copy(alpha = 0.94f),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.StarFilled,
                        contentDescription = null,
                        tint = colors.amber,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        "近期重点标记",
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                    )
                }
                Text(
                    "${bookmarks.size} 条",
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.textMuted,
                )
            }
            bookmarks.take(5).forEach { bookmark ->
                val cat = bookmark.categoryEnum
                val (catBg, catFg) = voiceBookmarkCategoryColors(cat)
                val offset = formatBookmarkOffset(bookmark.offsetMs)
                val timeStr = runCatching {
                    Instant.ofEpochMilli(bookmark.createdMs).atZone(zone).format(clockFmt)
                }.getOrDefault("")
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    val infoModifier = if (onSelectBookmark != null) {
                        Modifier
                            .weight(1f)
                            .clip(RoundedCornerShape(8.dp))
                            .semantics { contentDescription = "打开语音重点标记 ${cat.label} $offset 详情" }
                            .clickable { onSelectBookmark(bookmark) }
                            .padding(vertical = 3.dp)
                    } else {
                        Modifier.weight(1f)
                    }
                    Row(
                        modifier = infoModifier,
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Surface(shape = RoundedCornerShape(6.dp), color = catBg) {
                            Text(
                                cat.label,
                                style = MaterialTheme.typography.labelSmall.copy(
                                    color = catFg,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                maxLines = 1,
                            )
                        }
                        Text(
                            offset,
                            style = MaterialTheme.typography.labelSmall.copy(
                                fontFamily = FontFamily.Monospace,
                                fontFeatureSettings = "tnum",
                                fontWeight = FontWeight.SemiBold,
                                color = colors.textPrimary,
                            ),
                            maxLines = 1,
                        )
                        Text(
                            text = bookmark.note.ifBlank { timeStr },
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.textMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    IconButton(
                        onClick = { onDelete(bookmark.id) },
                        modifier = Modifier.size(28.dp),
                    ) {
                        Icon(
                            MemoWeaveIcons.Close,
                            contentDescription = "删除重点标记",
                            tint = colors.textMuted,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }
        }
    }
}

fun formatClockDuration(seconds: Long): String {
    val safe = seconds.coerceAtLeast(0L)
    val mins = safe / 60
    val secs = safe % 60
    return String.format(Locale.ROOT, "%02d:%02d", mins, secs)
}

@Composable
fun PulsingLiveDot(active: Boolean, color: Color = MemoWeaveTheme.colors.liveRed) {
    val transition = rememberInfiniteTransition(label = "live-dot")
    val alpha by transition.animateFloat(
        initialValue = if (active) 1f else 0.7f,
        targetValue = if (active) 0.28f else 0.7f,
        animationSpec = infiniteRepeatable(tween(750), RepeatMode.Reverse),
        label = "dot-alpha",
    )
    Box(
        Modifier
            .size(10.dp)
            .alpha(if (active) alpha else 1f)
            .clip(CircleShape)
            .background(color),
    )
}

@Composable
fun WaveformBars(levels: List<Float>, active: Boolean, color: Color, modifier: Modifier = Modifier) {
    val breathTransition = rememberInfiniteTransition(label = "wave-breath")
    val breathPhase by breathTransition.animateFloat(
        initialValue = 0f,
        targetValue = (2.0 * PI).toFloat(),
        animationSpec = infiniteRepeatable(tween(1800, easing = LinearEasing), RepeatMode.Restart),
        label = "wave-phase",
    )
    Row(
        modifier = modifier.height(28.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val bars = if (levels.isEmpty()) List(16) { 0.1f } else levels
        bars.forEachIndexed { index, level ->
            val clamped = if (active) {
                if (level <= 0.16f) {
                    val wave = ((sin((breathPhase + index * 0.55f).toDouble()) + 1.0) * 0.5).toFloat()
                    0.12f + wave * 0.15f
                } else {
                    level.coerceIn(0.16f, 1f)
                }
            } else {
                0.14f
            }
            Box(
                Modifier
                    .weight(1f)
                    .fillMaxHeight(clamped)
                    .clip(RoundedCornerShape(99.dp))
                    .background(color.copy(alpha = if (active) 0.85f else 0.35f)),
            )
        }
    }
}

@Composable
fun RecordingStatsGrid(
    status: CaptureStatus,
    modifier: Modifier = Modifier,
    onSyncClick: (() -> Unit)? = null,
) {
    val content: @Composable () -> Unit = {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            StatPill("手机保存", status.savedOnPhone, Modifier.weight(1f), onClick = onSyncClick)
            StatPill("电脑保存", status.storedOnPrimary, Modifier.weight(1f), onClick = onSyncClick)
            StatPill("电脑整理", status.processedOnPrimary, Modifier.weight(1f), onClick = onSyncClick)
        }
    }
    Box(modifier = modifier.fillMaxWidth()) { content() }
}

@Composable
private fun StatPill(
    label: String,
    count: Int,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
) {
    val colors = MemoWeaveTheme.colors
    if (onClick != null) {
        Surface(
            onClick = onClick,
            modifier = modifier,
            shape = RoundedCornerShape(10.dp),
            color = colors.surface.copy(alpha = 0.88f),
            border = BorderStroke(1.dp, colors.border),
        ) {
            StatPillContent(label, count)
        }
    } else {
        Surface(
            modifier = modifier,
            shape = RoundedCornerShape(10.dp),
            color = colors.surface.copy(alpha = 0.88f),
            border = BorderStroke(1.dp, colors.border),
        ) {
            StatPillContent(label, count)
        }
    }
}

@Composable
private fun StatPillContent(label: String, count: Int) {
    val colors = MemoWeaveTheme.colors
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 7.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            count.toString(),
            style = MaterialTheme.typography.titleMedium.copy(
                fontWeight = FontWeight.SemiBold,
                color = colors.textPrimary,
                fontFeatureSettings = "tnum",
            ),
            maxLines = 1,
        )
        Text(
            label,
            style = MaterialTheme.typography.labelSmall,
            color = colors.textMuted,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun RecordingCardActionButtons(
    isSnoozed: Boolean,
    isSleeping: Boolean,
    isStandby: Boolean,
    isActive: Boolean,
    isAutoRecording: Boolean,
    canStop: Boolean,
    proactiveEnabled: Boolean,
    hasSnoozeToday: Boolean,
    startLabel: String,
    startEnabled: Boolean,
    onStart: () -> Unit,
    onPause: () -> Unit,
    onStop: () -> Unit,
    onSnoozeToday: (() -> Unit)?,
    onResumeSnooze: (() -> Unit)?,
) {
    val colors = MemoWeaveTheme.colors
    val currentOnStart by rememberUpdatedState(onStart)
    val currentOnPause by rememberUpdatedState(onPause)
    val currentOnStop by rememberUpdatedState(onStop)
    val currentOnSnoozeToday by rememberUpdatedState(onSnoozeToday)
    val currentOnResumeSnooze by rememberUpdatedState(onResumeSnooze)

    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (isSnoozed) {
            Button(
                onClick = { currentOnResumeSnooze?.invoke() ?: currentOnStart() },
                modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
            ) {
                Icon(MemoWeaveIcons.Mic, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text("恢复感知", maxLines = 1)
            }
        } else if (isSleeping) {
            if (hasSnoozeToday) {
                OutlinedButton(
                    onClick = { currentOnSnoozeToday?.invoke() },
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(1.dp, colors.border),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.textPrimary),
                ) {
                    Icon(MemoWeaveIcons.Pause, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("今天暂停", maxLines = 1)
                }
            }
        } else if (isStandby) {
            Button(
                onClick = { currentOnPause() },
                modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.brand,
                    contentColor = colors.onBrand,
                ),
            ) {
                Icon(MemoWeaveIcons.Pause, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text("暂停监听", maxLines = 1)
            }
        } else if (isActive) {
            Button(
                onClick = { currentOnPause() },
                modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.liveRed,
                    contentColor = Color.White,
                ),
            ) {
                Icon(MemoWeaveIcons.Pause, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(if (isAutoRecording) "暂停" else "暂停收音", maxLines = 1)
            }
        } else {
            Button(
                onClick = { currentOnStart() },
                enabled = startEnabled,
                modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.brand,
                    contentColor = colors.onBrand,
                    disabledContainerColor = colors.disabledContainer,
                    disabledContentColor = colors.disabledContent,
                ),
            ) {
                Icon(MemoWeaveIcons.Mic, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(startLabel, maxLines = 1)
            }
        }
        // Hide disabled Stop button when idle so the primary Start button spans cleanly full width.
        if (canStop) {
            OutlinedButton(
                onClick = { currentOnStop() },
                enabled = true,
                modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(
                    1.dp,
                    if (isActive) colors.liveRedBorder else if (isStandby) colors.brandBorder else colors.border,
                ),
                colors = ButtonDefaults.outlinedButtonColors(
                    containerColor = Color.Transparent,
                    contentColor = if (isActive) colors.liveRed else colors.textPrimary,
                ),
            ) {
                Icon(MemoWeaveIcons.Stop, contentDescription = null, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(6.dp))
                Text(
                    when {
                        isSleeping -> "停止监听"
                        proactiveEnabled || isStandby || isAutoRecording -> "停止"
                        else -> "停止收音"
                    },
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
fun RecordingCard(
    status: CaptureStatus,
    startLabel: String,
    startEnabled: Boolean,
    onStart: () -> Unit,
    onPause: () -> Unit,
    onStop: () -> Unit,
    onToggleProactive: ((Boolean) -> Unit)? = null,
    onSnoozeToday: (() -> Unit)? = null,
    onResumeSnooze: (() -> Unit)? = null,
    showRoute: Boolean = false,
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
    val isStandby = status.phase == CapturePhase.Standby
    val isSleeping = isStandby && status.isScheduleSleeping
    val isSnoozed = isStandby && status.scheduleState == SCHEDULE_STATE_SNOOZED
    val sleepBadge = if (isSleeping) formatScheduleSleepBadge(status.scheduleState, status.nextScheduleTransitionMs) else ""
    val isAutoRecording = status.phase == CapturePhase.AutoRecording
    val isManualActive = status.phase == CapturePhase.Recording || status.phase == CapturePhase.Quiet
    val isActive = isManualActive || isAutoRecording
    val isLiveSession = isActive || isStandby
    val isPaused = status.phase == CapturePhase.Paused
    val canStop = isLiveSession || isPaused
    val elapsedSec = if (isAutoRecording) status.speechFrames / 16000L else status.sampleFrames / 16000L

    val containerColor = when {
        isActive -> colors.liveRedSurface
        isSleeping -> colors.indigoSoft
        isStandby -> colors.standbySurface
        isPaused -> colors.amberSurface
        else -> colors.surface
    }
    val borderColor = when {
        isActive -> colors.liveRedBorder
        isSleeping -> colors.border
        isStandby -> colors.brandBorder
        isPaused -> colors.amberBorder
        else -> colors.border
    }
    val hasGuidanceCallout = !isLiveSession && !isPaused && status.reason.length > 12
    val headlineText = when {
        isAutoRecording -> "检测到人声 · 自动录制"
        isSleeping && status.scheduleState == memoweave.capture.SCHEDULE_STATE_SNOOZED -> "今日已暂停"
        isSleeping -> "主动感知 · 休眠中"
        isStandby -> "主动感知 · 监听待机"
        isManualActive -> "正在收音"
        isPaused && status.proactiveEnabled -> "已暂停主动感知"
        isPaused -> "已暂停收音"
        hasGuidanceCallout && status.reason.contains("授权") -> "等待电脑授权"
        hasGuidanceCallout && status.reason.contains("权限") -> "需要收音权限"
        hasGuidanceCallout && status.phase == CapturePhase.Unavailable -> "暂不可收音"
        hasGuidanceCallout -> "等待收音"
        else -> status.reason
    }

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = containerColor),
        border = BorderStroke(1.dp, borderColor),
        elevation = CardDefaults.cardElevation(defaultElevation = 0.dp),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    when {
                        isActive -> PulsingLiveDot(active = true, color = colors.liveRed)
                        isSleeping -> PulsingLiveDot(active = false, color = colors.indigo)
                        isStandby -> PulsingLiveDot(active = true, color = colors.brand)
                        isPaused -> PulsingLiveDot(active = false, color = colors.amber)
                        else -> Icon(
                            MemoWeaveIcons.Mic,
                            contentDescription = null,
                            tint = if (hasGuidanceCallout) colors.amber else colors.brand,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    Text(
                        headlineText,
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = when {
                                isActive -> colors.liveRed
                                isSleeping -> colors.indigo
                                isStandby -> colors.brandDark
                                isPaused -> colors.amber
                                else -> colors.textPrimary
                            },
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (!isSleeping && isStandby) {
                        Surface(
                            shape = RoundedCornerShape(99.dp),
                            color = colors.surface,
                            border = BorderStroke(1.dp, colors.brandBorder),
                        ) {
                            Text(
                                "说话自动开始",
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.brandDark),
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                maxLines = 1,
                            )
                        }
                    } else if (status.phase == CapturePhase.Quiet) {
                        Surface(
                            shape = RoundedCornerShape(99.dp),
                            color = colors.surface,
                            border = BorderStroke(1.dp, colors.liveRedBorder),
                        ) {
                            Text(
                                "环境较安静",
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary),
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                maxLines = 1,
                            )
                        }
                    }
                }
                val showClock = isActive || (isPaused && (elapsedSec > 0L || !status.proactiveEnabled))
                if (showClock) {
                    Text(
                        formatClockDuration(elapsedSec),
                        style = MaterialTheme.typography.titleLarge.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.SemiBold,
                            fontFeatureSettings = "tnum",
                            color = if (isActive) colors.liveRed else if (isPaused) colors.amber else colors.textPrimary,
                        ),
                    )
                }
            }

            if (isSleeping) {
                Text(
                    if (isSnoozed) "已暂停至明日，期间不录音" else sleepBadge,
                    style = MaterialTheme.typography.bodySmall.copy(color = colors.indigo),
                    maxLines = 2,
                    softWrap = true,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.fillMaxWidth().padding(start = 18.dp),
                )
            }

            if (hasGuidanceCallout) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.amberSurface,
                    border = BorderStroke(1.dp, colors.amberBorder),
                ) {
                    Text(
                        status.reason,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.amberText,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 9.dp),
                    )
                }
            }

            if (isLiveSession && !isSleeping) {
                if (liveMeter != null) {
                    LiveAudioHealthWaveformBar(
                        meter = liveMeter,
                        active = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                } else {
                    LiveAudioMeterWaveformSection(
                        active = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            } else if (isLiveSession || isPaused) {
                WaveformBars(
                    levels = status.levels,
                    active = false,
                    color = if (isSleeping) colors.indigo else colors.amber,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            if (isLiveSession && !isSleeping && onAddBookmark != null) {
                VoiceBookmarkLiveActionStrip(
                    status = status,
                    onAddBookmark = onAddBookmark,
                    compact = false,
                )
            }

            if (onSelectSensitivity != null && sensitivityPreset != null) {
                AudioSensitivityPresetSelector(
                    selected = sensitivityPreset,
                    onSelect = onSelectSensitivity,
                )
            }

            if (onToggleProactive != null) {
                val toggleTileBorder = when {
                    !status.proactiveEnabled -> colors.border
                    isActive -> colors.liveRedBorder
                    isPaused -> colors.amberBorder
                    else -> colors.brandBorder
                }
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = colors.surface.copy(alpha = 0.92f),
                    border = BorderStroke(1.dp, toggleTileBorder),
                ) {
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                PROACTIVE_PERCEPTION_TOGGLE_LABEL,
                                style = MaterialTheme.typography.labelLarge.copy(
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                "检测到人声自动录制，静音期间不保存",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        Switch(
                            checked = status.proactiveEnabled,
                            onCheckedChange = onToggleProactive,
                            enabled = startEnabled,
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = colors.onBrand,
                                checkedTrackColor = colors.brand,
                                uncheckedThumbColor = Color.White,
                                uncheckedTrackColor = colors.switchUncheckedTrack,
                                uncheckedBorderColor = Color.Transparent,
                            ),
                        )
                    }
                }
            }

            if (showRoute) {
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        buildString {
                            append("音频输入：${status.route}")
                            if (sensitivityPreset != null && onSelectSensitivity == null) {
                                append(" · ${sensitivityPreset.chipLabel}")
                            }
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false).padding(end = 8.dp),
                    )
                    Text(
                        when {
                            isSnoozed -> status.nextScheduleTransitionMs?.let { "次日 ${formatHm(it)} 恢复" } ?: "今日已暂停不录音"
                            isSleeping -> "非感知时段不录音"
                            isStandby -> "低功耗监听中"
                            isActive || isPaused -> "输入时长 $elapsedSec 秒"
                            status.proactiveEnabled -> "静音不存空片"
                            else -> "点击下方统计可同步"
                        },
                        style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"),
                        color = colors.textMuted,
                        maxLines = 1,
                    )
                }
            }

            RecordingStatsGrid(status, onSyncClick = onSyncStatsClick)

            RecordingCardActionButtons(
                isSnoozed = isSnoozed,
                isSleeping = isSleeping,
                isStandby = isStandby,
                isActive = isActive,
                isAutoRecording = isAutoRecording,
                canStop = canStop,
                proactiveEnabled = status.proactiveEnabled,
                hasSnoozeToday = onSnoozeToday != null,
                startLabel = startLabel,
                startEnabled = startEnabled,
                onStart = onStart,
                onPause = onPause,
                onStop = onStop,
                onSnoozeToday = onSnoozeToday,
                onResumeSnooze = onResumeSnooze,
            )

            if (recentBookmarks.isNotEmpty() && onDeleteBookmark != null) {
                RecentVoiceBookmarksList(
                    bookmarks = recentBookmarks,
                    onDelete = onDeleteBookmark,
                    onSelectBookmark = onSelectBookmark,
                )
            }
        }
    }
}

@Composable
fun ActiveRecordingMiniBar(
    status: CaptureStatus,
    onResume: () -> Unit,
    onPause: () -> Unit,
    onStop: () -> Unit,
    onSnoozeToday: (() -> Unit)? = null,
    onResumeSnooze: (() -> Unit)? = null,
    onQuickBookmark: ((Long) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val haptics = LocalHapticFeedback.current
    val isStandby = status.phase == CapturePhase.Standby
    val isSleeping = isStandby && status.isScheduleSleeping
    val isSnoozed = isStandby && status.scheduleState == SCHEDULE_STATE_SNOOZED
    val isAutoRecording = status.phase == CapturePhase.AutoRecording
    val isManualActive = status.phase == CapturePhase.Recording || status.phase == CapturePhase.Quiet
    val isActive = isManualActive || isAutoRecording
    val isLive = isActive || isStandby
    val isPaused = status.phase == CapturePhase.Paused
    if (!isLive && !isPaused) return

    var bookmarkConfirm by remember(status.startedElapsedMs) { mutableStateOf<String?>(null) }
    LaunchedEffect(bookmarkConfirm) {
        if (bookmarkConfirm != null) {
            delay(2_500L)
            bookmarkConfirm = null
        }
    }

    val bg = when {
        isActive -> colors.liveRedSurface
        isSleeping -> colors.indigoSoft
        isStandby -> colors.standbySurface
        else -> colors.amberSurface
    }
    val border = when {
        isActive -> colors.liveRedBorder
        isSleeping -> colors.border
        isStandby -> colors.brandBorder
        else -> colors.amberBorder
    }
    val accent = when {
        isActive -> colors.liveRed
        isSleeping -> colors.indigo
        isStandby -> colors.brand
        else -> colors.amber
    }
    val label = when {
        isAutoRecording -> "自动录制"
        isSleeping -> memoweave.capture.formatScheduleSleepBadge(status.scheduleState, status.nextScheduleTransitionMs)
        isStandby -> "主动感知"
        isManualActive -> "收音中"
        status.proactiveEnabled -> "已暂停感知"
        else -> "已暂停"
    }
    val clockSec = if (isAutoRecording) status.speechFrames / 16000L else status.sampleFrames / 16000L

    Surface(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        shape = RoundedCornerShape(12.dp),
        color = bg,
        border = BorderStroke(1.dp, border),
    ) {
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 7.dp),
            verticalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                PulsingLiveDot(active = isLive && !isSleeping, color = accent)
                val showMiniClock = !isStandby && (isActive || clockSec > 0L || !status.proactiveEnabled)
                if (isSnoozed) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                        Text(
                            "今日已暂停",
                            style = MaterialTheme.typography.labelLarge.copy(color = colors.indigo, fontWeight = FontWeight.SemiBold),
                            maxLines = 1,
                        )
                        Text(
                            "已暂停至明日，期间不录音",
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.textMuted,
                            maxLines = 2,
                            softWrap = true,
                        )
                    }
                } else {
                    Row(
                        modifier = Modifier.weight(1f),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                    ) {
                        Text(
                            label,
                            style = MaterialTheme.typography.labelLarge.copy(
                                color = if (isSleeping) colors.indigo else if (isStandby) colors.brandDark else accent,
                                fontWeight = FontWeight.SemiBold,
                            ),
                            maxLines = if (isSleeping) 2 else 1,
                            softWrap = isSleeping,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (showMiniClock) {
                            Text(
                                formatClockDuration(clockSec),
                                style = MaterialTheme.typography.labelMedium.copy(
                                    fontFamily = FontFamily.Monospace,
                                    fontFeatureSettings = "tnum",
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                                maxLines = 1,
                                softWrap = false,
                            )
                        }
                    }
                }
                if (isLive && !isSleeping && onQuickBookmark != null) {
                    Surface(
                        onClick = {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            val offsetMs = computeLiveBookmarkOffsetMs(status)
                            onQuickBookmark(offsetMs)
                            bookmarkConfirm = "已标记重点 ${formatBookmarkOffset(offsetMs)}"
                        },
                        shape = RoundedCornerShape(8.dp),
                        color = colors.amberSurface,
                        border = BorderStroke(1.dp, colors.amberBorder),
                        modifier = Modifier.semantics { contentDescription = "一键标记当前语音重点" },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(3.dp),
                        ) {
                            Icon(
                                MemoWeaveIcons.StarFilled,
                                contentDescription = null,
                                tint = colors.amber,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                "重点",
                                style = MaterialTheme.typography.labelSmall.copy(
                                    color = colors.amberText,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                                maxLines = 1,
                                softWrap = false,
                            )
                        }
                    }
                }
                when {
                    isSnoozed -> TextButton(
                        onClick = { onResumeSnooze?.invoke() ?: onResume() },
                        modifier = Modifier.defaultMinSize(minWidth = 1.dp, minHeight = 32.dp),
                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp),
                        colors = ButtonDefaults.textButtonColors(contentColor = colors.brand),
                    ) { Text("恢复", maxLines = 1, softWrap = false) }
                    isSleeping -> if (onSnoozeToday != null) {
                        TextButton(
                            onClick = onSnoozeToday,
                            modifier = Modifier.defaultMinSize(minWidth = 1.dp, minHeight = 32.dp),
                            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp),
                            colors = ButtonDefaults.textButtonColors(contentColor = accent),
                        ) { Text("今天暂停", maxLines = 1, softWrap = false) }
                    }
                    else -> TextButton(
                        onClick = if (isLive) onPause else onResume,
                        modifier = Modifier.defaultMinSize(minWidth = 1.dp, minHeight = 32.dp),
                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp),
                        colors = ButtonDefaults.textButtonColors(contentColor = accent),
                    ) { Text(if (isLive) "暂停" else "继续", maxLines = 1, softWrap = false) }
                }
                TextButton(
                    onClick = onStop,
                    modifier = Modifier.defaultMinSize(minWidth = 1.dp, minHeight = 32.dp),
                    contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp),
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.liveRed),
                ) {
                    Text("停止", maxLines = 1, softWrap = false)
                }
            }
            AnimatedVisibility(visible = bookmarkConfirm != null) {
                bookmarkConfirm?.let { msg ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Icon(
                            MemoWeaveIcons.Check,
                            contentDescription = null,
                            tint = colors.green,
                            modifier = Modifier.size(12.dp),
                        )
                        Text(
                            msg,
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = colors.green,
                                fontWeight = FontWeight.SemiBold,
                                fontFeatureSettings = "tnum",
                            ),
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}
