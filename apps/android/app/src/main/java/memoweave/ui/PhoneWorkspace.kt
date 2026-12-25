package memoweave.ui

import android.content.Context
import android.os.SystemClock
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import memoweave.capture.*
import memoweave.sync.MobileKbRepository
import memoweave.sync.PhoneControls
import memoweave.sync.PhoneSyncView
import memoweave.sync.PhoneTimelineStore
import memoweave.sync.ReceiptLedger
import memoweave.sync.SyncCoordinator
import memoweave.syncwire.DesiredState
import memoweave.syncwire.TimelineDay
import memoweave.ui.chat.ChatConnectionSheet
import memoweave.ui.chat.MobileChatRepository
import memoweave.ui.chat.QuestionDraftPanel
import memoweave.ui.graph.MobileGraphPanel
import memoweave.ui.theme.*
import memoweave.ui.timeline.CalendarDialog
import memoweave.ui.timeline.LocalTimelineReader
import memoweave.ui.timeline.TimelinePanel
import memoweave.update.AppUpdateManager
import memoweave.update.AppUpdatePushBanner
import java.time.LocalDate
import java.time.ZoneId

@Composable
fun PhoneWorkspace(
    context: Context,
    status: CaptureStatus,
    tab: Int,
    onTab: (Int) -> Unit,
    date: LocalDate,
    onDay: (LocalDate) -> Unit,
    pendingQuestion: MutableState<String?>,
    onSettings: () -> Unit,
    onStart: () -> Unit,
    onPause: () -> Unit,
    onStop: () -> Unit,
    onToggleProactive: ((Boolean) -> Unit)? = null,
    onSnoozeToday: (() -> Unit)? = null,
    onResumeSnooze: (() -> Unit)? = null,
    onScanQrToPair: (() -> Unit)? = null,
    onOpenPairing: (() -> Unit)? = null,
    today: LocalDate = LocalDate.now(),
    startLabel: String = if (status.phase == CapturePhase.Paused) "继续收音" else "开始收音",
    startEnabled: Boolean = status.cacheReady,
) {
    val colors = MemoWeaveTheme.colors
    val scope = rememberCoroutineScope()
    val focusManager = LocalFocusManager.current
    val sync by PhoneSyncView.state.collectAsState()
    val themeMode by AppThemeController.mode.collectAsState()
    val updateState by AppUpdateManager.state.collectAsState()
    val controlStateSeq by CaptureState.controlStateSeq.collectAsState()
    val chatStore = remember(context) { MobileChatRepository.get(context) }
    val kbStore = remember(context) { MobileKbRepository.get(context) }
    val kbState by kbStore.state.collectAsState()
    val pendingDrafts by chatStore.pendingCount.collectAsState()
    var showChatConnectionSheet by remember { mutableStateOf(false) }
    var showChatCalendar by rememberSaveable { mutableStateOf(false) }
    var leaseExpiryTick by remember { mutableLongStateOf(0L) }
    var timelineScrollToTopTick by remember { mutableIntStateOf(0) }
    var graphScrollToTopTick by remember { mutableIntStateOf(0) }
    val triggerQuickBookmark: (Long) -> Unit = { offsetMs ->
        scope.launch(Dispatchers.IO) {
            runCatching {
                VoiceBookmarkRepository.addAndSync(
                    context = context,
                    offsetMs = offsetMs,
                    category = VoiceBookmarkCategory.HIGHLIGHT.key,
                )
            }
        }
    }

    // Cold-restart LAN auto-probe: if paired and not yet verified this process, silently probe & hydrate
    // so the top-right status dot immediately turns green when Desktop is online (`GTFUNC-R16-16`).
    LaunchedEffect(sync.paired) {
        if (sync.paired && sync.lastSuccessElapsedMs == null && !sync.busy) {
            SyncCoordinator.syncAllWithDesktop(
                context = context,
                day = TimelineDay(date = date.toString(), timezone = ZoneId.systemDefault().id),
                silent = true,
            )
        }
    }

    val pendingKbCount = kbState.pendingMutations.size
    val hasUnsyncedWork = sync.paired && (
        pendingKbCount > 0 ||
            pendingDrafts > 0 ||
            status.pendingAudioUploads > 0 ||
            status.storedOnPrimary > status.processedOnPrimary
        )
    // Polite foreground pending-sync watcher with exponential backoff (6s -> 12s -> 24s -> 45s)
    // and automatic deferral on metered cellular / critical low battery to preserve battery life.
    LaunchedEffect(hasUnsyncedWork, sync.paired, date) {
        if (!hasUnsyncedWork) return@LaunchedEffect
        var consecutiveFailures = 0
        while (true) {
            val powerDecision = withContext(Dispatchers.IO) {
                memoweave.sync.SyncPowerAndNetworkPolicy.evaluateAutoSync(
                    env = memoweave.sync.SyncPowerAndNetworkPolicy.inspect(context),
                    isUrgentFlush = true,
                )
            }
            val waitMs = memoweave.sync.SyncPowerAndNetworkPolicy.nextForegroundPollDelayMs(
                consecutiveFailures = consecutiveFailures,
                baseDelayMs = powerDecision.foregroundPollIntervalMs,
                maxDelayMs = 45_000L,
            )
            delay(waitMs)
            val stillHasPending = kbStore.state.value.pendingMutations.isNotEmpty() ||
                chatStore.pendingCount.value > 0 ||
                withContext(Dispatchers.IO) { runCatching { ReceiptLedger(context.applicationContext).pending() }.getOrDefault(false) }
            if (!stillHasPending) break
            if (!powerDecision.shouldRunAutoSync) {
                consecutiveFailures = (consecutiveFailures + 1).coerceAtMost(4)
                continue
            }
            if (!PhoneSyncView.state.value.busy) {
                val beforeSuccess = PhoneSyncView.state.value.lastSuccessElapsedMs
                SyncCoordinator.syncAllWithDesktop(
                    context = context,
                    day = TimelineDay(date = date.toString(), timezone = ZoneId.systemDefault().id),
                    silent = true,
                )
                delay(1_200L)
                val after = PhoneSyncView.state.value
                consecutiveFailures = if (after.lastSuccessElapsedMs != beforeSuccess && !after.lastSyncFailed) {
                    0
                } else {
                    (consecutiveFailures + 1).coerceAtMost(4)
                }
            }
        }
    }

    val currentControls = remember(context, sync.paired, sync.lastSuccessElapsedMs, sync.busy, controlStateSeq, leaseExpiryTick) {
        PhoneControls.current(context)
    }
    val captureAllowed = remember(context, sync.paired, sync.lastSuccessElapsedMs, sync.busy, status.phase, status.reason, controlStateSeq, leaseExpiryTick) {
        PhoneControls.captureAllowed(context)
    }
    LaunchedEffect(currentControls.paired, currentControls.desired, currentControls.activeUntilElapsedMs, controlStateSeq) {
        val expiry = currentControls.activeUntilElapsedMs ?: return@LaunchedEffect
        if (!currentControls.paired || currentControls.desired != DesiredState.ACTIVE) return@LaunchedEffect
        val remainingMs = expiry - SystemClock.elapsedRealtime()
        if (remainingMs in 1L..(24L * 60L * 60L * 1000L)) {
            delay(remainingMs + 50L)
            leaseExpiryTick++
        }
    }
    val pillState = remember(status, sync, captureAllowed, pendingDrafts, pendingKbCount) {
        resolveConnectionPillState(
            status = status,
            sync = sync,
            captureAllowed = captureAllowed,
            pendingDrafts = pendingDrafts,
            pendingKbMutations = pendingKbCount,
            pendingAudioUploads = status.pendingAudioUploads,
        )
    }
    val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val showBottomBar = !(tab == 2 && imeVisible)

    val isRecordingRimActive = status.phase == CapturePhase.Recording ||
        status.phase == CapturePhase.Quiet ||
        status.phase == CapturePhase.AutoRecording
    val rimAlpha by animateFloatAsState(
        targetValue = if (isRecordingRimActive) 1f else 0f,
        animationSpec = tween(durationMillis = 280),
        label = "living-rim-alpha",
    )
    val rimShimmer by rememberInfiniteTransition(label = "living-rim-flow").animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(tween(2200, easing = LinearEasing), RepeatMode.Restart),
        label = "living-rim-offset",
    )

    val dotColor by animateColorAsState(
        targetValue = when (pillState.tone) {
            ConnectionIndicatorTone.RECORDING_RED -> colors.liveRed
            ConnectionIndicatorTone.STANDBY_BLUE -> colors.weave
            ConnectionIndicatorTone.SLEEPING_SLATE -> colors.indigo
            ConnectionIndicatorTone.HEALTHY_GREEN -> colors.green
            ConnectionIndicatorTone.WARNING_AMBER -> colors.amber
            ConnectionIndicatorTone.UNPAIRED_GREY -> colors.greyDot
        },
        animationSpec = tween(220),
        label = "pill-dot-color",
    )
    val pillBorder by animateColorAsState(
        targetValue = when (pillState.tone) {
            ConnectionIndicatorTone.RECORDING_RED -> colors.liveRedBorder
            ConnectionIndicatorTone.STANDBY_BLUE -> colors.weaveBorder
            ConnectionIndicatorTone.SLEEPING_SLATE -> colors.border
            ConnectionIndicatorTone.HEALTHY_GREEN -> colors.greenBorder
            ConnectionIndicatorTone.WARNING_AMBER -> colors.amberBorder
            ConnectionIndicatorTone.UNPAIRED_GREY -> colors.border
        },
        animationSpec = tween(220),
        label = "pill-border-color",
    )

    if (showChatConnectionSheet) {
        ChatConnectionSheet(
            pillState = pillState,
            captureStatus = status,
            sync = sync,
            themeMode = themeMode,
            onSelectTheme = { AppThemeController.setMode(context, it) },
            onToggleProactive = onToggleProactive,
            onSyncNow = { SyncCoordinator.syncNow(context) },
            onCancelSync = { SyncCoordinator.cancel() },
            onOpenFullSettings = onSettings,
            onScanQrToPair = onScanQrToPair,
            onOpenPairing = onOpenPairing,
            onDismiss = { showChatConnectionSheet = false },
        )
    }

    if (showChatCalendar) {
        val timelineChanges by PhoneTimelineStore.changes.collectAsState()
        var localAudioDates by remember { mutableStateOf<Set<LocalDate>>(emptySet()) }
        var desktopEventDates by remember { mutableStateOf<Set<LocalDate>>(emptySet()) }
        LaunchedEffect(showChatCalendar, timelineChanges, sync.paired) {
            val zone = ZoneId.systemDefault()
            val (audioDates, syncedDates) = withContext(Dispatchers.IO) {
                val audio = runCatching { LocalTimelineReader(context.applicationContext).recordedDates(zone) }.getOrDefault(emptySet())
                val synced = runCatching { PhoneTimelineStore(context.applicationContext).activeDates() }.getOrDefault(emptySet())
                audio to synced
            }
            localAudioDates = audioDates
            desktopEventDates = syncedDates
        }
        val activeDates = remember(kbState.activeDates, kbState.timelineEntries, localAudioDates, desktopEventDates) {
            kbStore.activeLocalDates() + localAudioDates + desktopEventDates
        }
        CalendarDialog(
            selected = date,
            today = today,
            recordedDates = activeDates,
            onDay = {
                onDay(it)
                showChatCalendar = false
            },
            onDismiss = { showChatCalendar = false },
        )
    }

    Scaffold(
        containerColor = colors.background,
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        bottomBar = {
            if (showBottomBar) {
                Column {
                    HorizontalDivider(color = colors.border, thickness = 1.dp)
                    NavigationBar(
                        containerColor = colors.surface,
                        tonalElevation = 0.dp,
                        windowInsets = WindowInsets.navigationBars,
                    ) {
                        NavigationBarItem(
                            selected = tab == 0,
                            onClick = {
                                if (tab == 0) timelineScrollToTopTick++ else onTab(0)
                            },
                            icon = {
                                Icon(
                                    MemoWeaveIcons.Timeline,
                                    contentDescription = "时间线",
                                    modifier = Modifier.size(22.dp),
                                )
                            },
                            label = { Text("时间线") },
                            colors = NavigationBarItemDefaults.colors(
                                selectedIconColor = colors.brand,
                                selectedTextColor = colors.brand,
                                indicatorColor = colors.brandSoft,
                                unselectedIconColor = colors.textMuted,
                                unselectedTextColor = colors.textMuted,
                            ),
                        )
                        NavigationBarItem(
                            selected = tab == 1,
                            onClick = {
                                if (tab == 1) graphScrollToTopTick++ else onTab(1)
                            },
                            icon = {
                                Icon(
                                    MemoWeaveIcons.Graph,
                                    contentDescription = "图谱",
                                    modifier = Modifier.size(22.dp),
                                )
                            },
                            label = { Text("图谱") },
                            colors = NavigationBarItemDefaults.colors(
                                selectedIconColor = colors.brand,
                                selectedTextColor = colors.brand,
                                indicatorColor = colors.brandSoft,
                                unselectedIconColor = colors.textMuted,
                                unselectedTextColor = colors.textMuted,
                            ),
                        )
                        NavigationBarItem(
                            selected = tab == 2,
                            onClick = { onTab(2) },
                            icon = {
                                Icon(
                                    MemoWeaveIcons.Chat,
                                    contentDescription = "对话",
                                    modifier = Modifier.size(22.dp),
                                )
                            },
                            label = { Text("对话") },
                            colors = NavigationBarItemDefaults.colors(
                                selectedIconColor = colors.brand,
                                selectedTextColor = colors.brand,
                                indicatorColor = colors.brandSoft,
                                unselectedIconColor = colors.textMuted,
                                unselectedTextColor = colors.textMuted,
                            ),
                        )
                    }
                }
            }
        },
    ) { insets ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(insets)
                .statusBarsPadding(),
        ) {
            // Precision Aero Living Perception top aura rim: 100% invisible when idle, flows Indigo -> Teal during active recording
            if (rimAlpha > 0.01f) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(2.5.dp)
                        .alpha(rimAlpha)
                        .background(
                            Brush.linearGradient(
                                colors = listOf(Color.Transparent, colors.brand, colors.weave, Color.Transparent),
                                start = Offset(x = (rimShimmer - 0.5f) * 900f, y = 0f),
                                end = Offset(x = (rimShimmer + 0.7f) * 900f, y = 0f),
                            ),
                        ),
                )
            }
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    modifier = Modifier.weight(1f).padding(end = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        "织记",
                        style = MaterialTheme.typography.headlineMedium.copy(color = colors.textPrimary),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    val showCompactHeaderPill = tab == 0 &&
                        status.proactiveEnabled &&
                        status.phase == CapturePhase.Standby &&
                        status.isScheduleSleeping
                    if (showCompactHeaderPill) {
                        val isSnoozed = status.scheduleState == SCHEDULE_STATE_SNOOZED
                        Surface(
                            onClick = { focusManager.clearFocus(force = true); onSettings() },
                            shape = RoundedCornerShape(99.dp),
                            color = colors.indigoSoft,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Text(
                                if (isSnoozed) "已暂停" else "休眠中",
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.indigo),
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                maxLines = 1,
                            )
                        }
                    }
                }
                Surface(
                    onClick = {
                        focusManager.clearFocus(force = true)
                        if (tab == 2) showChatConnectionSheet = true else onSettings()
                    },
                    shape = RoundedCornerShape(99.dp),
                    color = colors.surface,
                    border = BorderStroke(1.dp, pillBorder),
                    modifier = Modifier.semantics {
                        contentDescription = "${pillState.label}，点击打开收音与连接设置"
                    },
                ) {
                    Row(
                        Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(dotColor),
                        )
                        Text(
                            "收音与连接",
                            style = MaterialTheme.typography.labelLarge.copy(color = colors.textPrimary),
                            maxLines = 1,
                        )
                    }
                }
            }

            AppUpdatePushBanner(
                state = updateState,
                onOpenUpdateSettings = {
                    focusManager.clearFocus(force = true)
                    onSettings()
                },
                onDownloadAndInstall = { AppUpdateManager.downloadAndInstall(context) },
                onDismiss = { AppUpdateManager.dismissCurrentVersion(context) },
            )

            AnimatedContent(
                targetState = tab,
                modifier = Modifier.weight(1f).fillMaxWidth(),
                transitionSpec = {
                    val forward = targetState >= initialState
                    val slideSpring = spring<IntOffset>(dampingRatio = 0.88f, stiffness = 420f)
                    (fadeIn(tween(220)) + slideInHorizontally(slideSpring) { w ->
                        if (forward) (w * 0.07f).toInt() else -(w * 0.07f).toInt()
                    }) togetherWith (fadeOut(tween(150)) + slideOutHorizontally(tween(180)) { w ->
                        if (forward) -(w * 0.05f).toInt() else (w * 0.05f).toInt()
                    })
                },
                label = "workspace-tab-transition",
            ) { activeTab ->
                Column(Modifier.fillMaxSize()) {
                    when (activeTab) {
                        0 -> {
                            TimelinePanel(
                                context = context,
                                selected = date,
                                onDay = onDay,
                                modifier = Modifier.weight(1f),
                                today = today,
                                captureStatus = status,
                                startLabel = startLabel,
                                startEnabled = startEnabled,
                                onStart = onStart,
                                onPause = onPause,
                                onStop = onStop,
                                onToggleProactive = onToggleProactive,
                                onSnoozeToday = onSnoozeToday,
                                onResumeSnooze = onResumeSnooze,
                                scrollToTopTick = timelineScrollToTopTick,
                            )
                        }
                        1 -> {
                            ActiveRecordingMiniBar(
                                status = status,
                                onResume = onStart,
                                onPause = onPause,
                                onStop = onStop,
                                onSnoozeToday = onSnoozeToday,
                                onResumeSnooze = onResumeSnooze,
                                onQuickBookmark = triggerQuickBookmark,
                            )
                            MobileGraphPanel(
                                context = context,
                                selectedDate = date,
                                modifier = Modifier.weight(1f),
                                scrollToTopTick = graphScrollToTopTick,
                            )
                        }
                        else -> {
                            ActiveRecordingMiniBar(
                                status = status,
                                onResume = onStart,
                                onPause = onPause,
                                onStop = onStop,
                                onSnoozeToday = onSnoozeToday,
                                onResumeSnooze = onResumeSnooze,
                                onQuickBookmark = triggerQuickBookmark,
                            )
                            QuestionDraftPanel(
                                context = context,
                                selectedDate = date,
                                pending = pendingQuestion,
                                modifier = Modifier.weight(1f),
                                onDay = onDay,
                                onOpenCalendar = {
                                    focusManager.clearFocus(force = true)
                                    showChatCalendar = true
                                },
                                captureStatus = status,
                                onStartRecording = onStart,
                                onPauseRecording = onPause,
                                onStopRecording = onStop,
                                onToggleProactive = onToggleProactive,
                            )
                        }
                    }
                }
            }
        }
    }
}
