package memoweave

import android.app.NotificationManager
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import memoweave.capture.*
import memoweave.security.AppLockGate
import memoweave.security.AppLockOverlay
import memoweave.security.AppLockRepository
import memoweave.security.AppLockSettingsCard
import memoweave.security.AppLockToggleResult
import memoweave.sync.BackgroundSyncScheduler
import memoweave.sync.LanReconnectMonitor
import memoweave.sync.MobileKbRepository
import memoweave.sync.NativeSyncClient
import memoweave.sync.PhoneControls
import memoweave.sync.SyncCoordinator
import memoweave.ui.AudioInputRoutingCard
import memoweave.ui.HotwordsCard
import memoweave.ui.KeepAliveGuidanceCard
import memoweave.ui.LanAutoSyncSection
import memoweave.ui.OfflineDraftAsrCard
import memoweave.ui.PairedSyncBannerTone
import memoweave.ui.PerceptionScheduleCard
import memoweave.ui.PhoneWorkspace
import memoweave.ui.QrScannerDialog
import memoweave.ui.RecordingCard
import memoweave.ui.chat.MobileChatRepository
import memoweave.ui.computeTotalPendingSyncCount
import memoweave.ui.resolvePairedSyncBannerState
import memoweave.ui.theme.*
import memoweave.ui.timeline.resolveDayRollover
import memoweave.ui.feedback.FeedbackBottomSheet
import memoweave.ui.feedback.FeedbackSettingsCard
import memoweave.update.AppUpdateManager
import memoweave.update.AppUpdateSettingsCard

class MainActivity : ComponentActivity() {
    private var visible = false
    private var activityVisible by mutableStateOf(false)
    private var resumeSeq by mutableIntStateOf(0)
    private var capturePermissionsReady by mutableStateOf(false)
    private var permissionRequestPending by mutableStateOf(false)
    private var pendingProactiveAfterPermission = false
    private var incomingPairUri by mutableStateOf<String?>(null)
    private var pendingQuickAction by mutableStateOf<String?>(null)
    private var pairScrollSeq by mutableIntStateOf(0)
    private var keepAliveSnapshot by mutableStateOf<KeepAliveSnapshot?>(null)
    private var keepAliveFeedback by mutableStateOf<String?>(null)
    private var deviceSecure by mutableStateOf(false)
    private var appLockError by mutableStateOf<String?>(null)
    private var appLockSettingsFeedback by mutableStateOf<String?>(null)
    private var appLockPromptAutoTriggered = false

    private val bluetoothPermissionLauncher =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) {
            AudioInputRouterRepository.get(this).refreshSnapshot()
            CaptureService.notifyAudioInputPreferenceChanged(this)
        }

    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        permissionRequestPending = false
        refreshCapturePermissions()
        val wantProactive = pendingProactiveAfterPermission
        pendingProactiveAfterPermission = false
        if (capturePermissionsReady && wantProactive && CaptureState.isProactiveEnabled(this)) {
            startProactive()
            return@registerForActivityResult
        }
        if (!CaptureState.captureOpen.get()) {
            CaptureState.update { state ->
                if (!state.cacheReady) state
                else if (capturePermissionsReady) state.copy(reason = "收音权限已就绪")
                else state.copy(reason = "需要麦克风权限和可见通知")
            }
        }
    }

    private fun handleIntent(intent: Intent?) {
        val data = intent?.dataString?.trim()
        if (data != null && data.startsWith("memoweave://pair/")) {
            incomingPairUri = data
        }
        val quickAction = intent?.getStringExtra(CaptureQuickActions.EXTRA_QUICK_ACTION)
        if (!quickAction.isNullOrBlank()) {
            pendingQuickAction = quickAction
            intent.removeExtra(CaptureQuickActions.EXTRA_QUICK_ACTION)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    @OptIn(ExperimentalMaterial3Api::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        LanReconnectMonitor.acquire(applicationContext)
        AppThemeController.ensureLoaded(this)
        AppUpdateManager.ensureLoaded(this)
        AppUpdateManager.checkIfDueInBackground(this)
        BackgroundSyncScheduler.loadStatus(this)
        keepAliveSnapshot = KeepAliveHealth.inspect(this)
        deviceSecure = AppLockGate.isDeviceSecure(this)
        val appLockStore = AppLockRepository.get(this)
        if (savedInstanceState == null) {
            appLockStore.onColdLaunch(deviceSecure)
        }
        AudioInputRouterRepository.get(this).refreshSnapshot()
        enableEdgeToEdge()
        CaptureState.recover(this)
        handleIntent(intent)
        lifecycleScope.launch {
            try {
                val result = withContext(Dispatchers.IO) {
                    memoweave.sync.PhoneControls.recoverPending(this@MainActivity)
                    val cache = memoweave.cache.AudioCache(this@MainActivity)
                    cache.recover()
                    SyncCoordinator.refresh(this@MainActivity)
                    Pair(cache.committedCount(), cache.bytesUsed())
                }
                CaptureState.update { it.copy(cacheReady = true, savedOnPhone = result.first, cacheBytes = result.second) }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                CaptureState.update { it.copy(cacheReady = false, phase = CapturePhase.Unavailable, reason = "手机缓存未就绪，请检查本机存储") }
            }
        }

        setContent {
            val themeMode by AppThemeController.mode.collectAsState()
            val darkTheme = resolveDarkTheme(themeMode, isSystemInDarkTheme())
            val view = LocalView.current
            SideEffect {
                val barStyle = if (darkTheme) {
                    SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
                } else {
                    SystemBarStyle.light(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT)
                }
                enableEdgeToEdge(statusBarStyle = barStyle, navigationBarStyle = barStyle)
                val insetsController = WindowCompat.getInsetsController(window, view)
                insetsController.isAppearanceLightStatusBars = !darkTheme
                insetsController.isAppearanceLightNavigationBars = !darkTheme
            }
            MemoWeaveTheme(darkTheme = darkTheme) {
                val colors = MemoWeaveTheme.colors
                val status by CaptureState.state.collectAsState()
                val sync by memoweave.sync.PhoneSyncView.state.collectAsState()
                val authGrantSeq by CaptureState.authGrantSeq.collectAsState()
                val controlStateSeq by CaptureState.controlStateSeq.collectAsState()
                val kbStore = remember { MobileKbRepository.get(this@MainActivity) }
                val kbState by kbStore.state.collectAsState()
                val chatStore = remember { MobileChatRepository.get(this@MainActivity) }
                val pendingChatDrafts by chatStore.pendingCount.collectAsState()
                val scheduleStore = remember { PerceptionScheduleRepository.get(this@MainActivity) }
                val schedulePolicy by scheduleStore.state.collectAsState()
                var scheduleSyncing by remember { mutableStateOf(false) }
                var scheduleSyncFeedback by remember { mutableStateOf<String?>(null) }
                val hotwordStore = remember { HotwordRepository.get(this@MainActivity) }
                val hotwordState by hotwordStore.state.collectAsState()
                var hotwordsSyncing by remember { mutableStateOf(false) }
                var hotwordsSyncFeedback by remember { mutableStateOf<String?>(null) }
                val offlineDraftStore = remember { OfflineDraftRepository.get(this@MainActivity) }
                val offlineDraftState by offlineDraftStore.state.collectAsState()
                val onnxModelManager = remember { OnnxAsrModelRepository.get(this@MainActivity) }
                val onnxModelState by onnxModelManager.state.collectAsState()
                val offlineAsrAvail = remember(onnxModelState.status, onnxModelState.manifest) {
                    OfflineDraftAsr.inspectAvailability(this@MainActivity)
                }
                val audioInputRouter = remember { AudioInputRouterRepository.get(this@MainActivity) }
                val audioRouteState by audioInputRouter.state.collectAsState()
                val audioSensitivityStore = remember { AudioSensitivityRepository.get(this@MainActivity) }
                val audioSensitivityPreset by audioSensitivityStore.state.collectAsState()
                val voiceBookmarkStore = remember { VoiceBookmarkRepository.get(this@MainActivity) }
                val voiceBookmarks by voiceBookmarkStore.state.collectAsState()
                val appLockState by appLockStore.state.collectAsState()
                val bgSyncStatus by BackgroundSyncScheduler.status.collectAsState()
                var lanScanning by remember { mutableStateOf(false) }
                var lanScanFeedback by remember { mutableStateOf<String?>(null) }
                var endpointRefreshTick by remember { mutableIntStateOf(0) }
                val pairedEndpoint = remember(sync.paired, sync.lastSyncClock, endpointRefreshTick) {
                    if (sync.paired) runCatching { NativeSyncClient(this@MainActivity).paired()?.endpoint }.getOrNull() else null
                }
                val captureAllowed = remember(sync.paired, sync.lastSuccessElapsedMs, sync.busy, status.phase, status.reason, controlStateSeq) {
                    PhoneControls.captureAllowed(this@MainActivity)
                }
                val totalPendingSyncCount = computeTotalPendingSyncCount(
                    pendingChatDrafts = pendingChatDrafts,
                    pendingKbMutations = kbState.pendingMutations.size,
                    pendingAudioUploads = status.pendingAudioUploads,
                )

                // Auto-dismiss transient "录音时间过短或未检测到人声，已自动忽略" notice after 5s
                LaunchedEffect(status.phase, status.reason, status.noticeIssuedAtMs) {
                    if (status.phase == CapturePhase.Stopped && isTransientCaptureNotice(status.reason)) {
                        val elapsed = status.noticeIssuedAtMs?.let { (System.currentTimeMillis() - it).coerceAtLeast(0L) } ?: 0L
                        val remaining = (5_000L - elapsed).coerceAtLeast(0L)
                        if (remaining > 0L) delay(remaining)
                        CaptureState.clearTransientNoticeIfUnchanged(status.reason)
                    }
                }
                val triggerHotwordsPush: () -> Unit = {
                    hotwordsSyncFeedback = null
                    if (sync.paired) {
                        hotwordsSyncing = true
                        SyncCoordinator.pushHotwordsIfPaired(this@MainActivity) { ok, msg ->
                            runOnUiThread {
                                hotwordsSyncing = false
                                hotwordsSyncFeedback = if (ok && !hotwordStore.current().dirty) null else msg
                            }
                        }
                    }
                }
                LaunchedEffect(hotwordsSyncFeedback) {
                    if (hotwordsSyncFeedback != null) {
                        delay(4_000L)
                        hotwordsSyncFeedback = null
                    }
                }
                val onScheduleMutated: () -> Unit = {
                    scheduleSyncFeedback = null
                    CaptureService.notifyScheduleChanged()
                }
                val onSnoozeToday: () -> Unit = {
                    scheduleStore.snoozeToday()
                    onScheduleMutated()
                }
                val onResumeSnooze: () -> Unit = {
                    scheduleStore.clearSnooze()
                    onScheduleMutated()
                }
                LaunchedEffect(scheduleSyncFeedback) {
                    if (scheduleSyncFeedback != null) {
                        delay(4_000L)
                        scheduleSyncFeedback = null
                    }
                }
                LaunchedEffect(schedulePolicy.syncedFromDesktop) {
                    if (!schedulePolicy.syncedFromDesktop) {
                        scheduleSyncFeedback = null
                    }
                }
                val startLabel = when {
                    !capturePermissionsReady -> "设置收音权限"
                    status.phase == CapturePhase.Paused && status.proactiveEnabled -> "恢复监听"
                    status.phase == CapturePhase.Paused -> "继续收音"
                    else -> "开始收音"
                }
                val onStart: () -> Unit = when {
                    !capturePermissionsReady -> ::requestCapturePermissions
                    status.phase == CapturePhase.Paused && status.proactiveEnabled -> ::startProactive
                    else -> ::startExplicitly
                }
                val onToggleProactive: (Boolean) -> Unit = ::toggleProactive
                val startEnabled = status.cacheReady && !permissionRequestPending

                LaunchedEffect(appLockState.locked, activityVisible) {
                    if (appLockState.locked && activityVisible && !appLockState.authInFlight && !appLockPromptAutoTriggered) {
                        appLockPromptAutoTriggered = true
                        launchAppLockPrompt()
                    } else if (!appLockState.locked) {
                        appLockPromptAutoTriggered = false
                        appLockError = null
                    }
                }

                // Proactive VAD auto-arming: when enabled and Activity is visible, automatically enter
                // low-overhead Standby listening with ZERO manual Start tap (also re-arms after desktop re-authorization).
                LaunchedEffect(activityVisible, status.cacheReady, capturePermissionsReady, status.proactiveEnabled, authGrantSeq, appLockState.locked) {
                    if (
                        activityVisible &&
                        !appLockState.locked &&
                        status.cacheReady &&
                        capturePermissionsReady &&
                        status.proactiveEnabled &&
                        !CaptureState.captureOpen.get() &&
                        status.phase != CapturePhase.Paused &&
                        memoweave.sync.PhoneControls.captureAllowed(this@MainActivity)
                    ) {
                        startProactive()
                    }
                }
                var workspace by rememberSaveable { mutableStateOf(true) }
                var companionSettingsOpen by rememberSaveable { mutableStateOf(false) }
                var tab by rememberSaveable { mutableIntStateOf(0) }
                var selectedDate by rememberSaveable { mutableStateOf(java.time.LocalDate.now().toString()) }
                var lastKnownToday by rememberSaveable { mutableStateOf(java.time.LocalDate.now().toString()) }
                LaunchedEffect(resumeSeq) {
                    val currentToday = java.time.LocalDate.now()
                    val resolution = resolveDayRollover(
                        selectedDate = java.time.LocalDate.parse(selectedDate),
                        lastKnownToday = java.time.LocalDate.parse(lastKnownToday),
                        currentToday = currentToday,
                    )
                    lastKnownToday = resolution.nextLastKnownToday.toString()
                    if (resolution.advancedToNewToday) {
                        selectedDate = resolution.nextSelectedDate.toString()
                    }
                }
                val pendingQuestion = remember { mutableStateOf<String?>(null) }
                var showQrScanner by remember { mutableStateOf(false) }
                var showRepairPanel by rememberSaveable { mutableStateOf(false) }
                var shortCodeInput by rememberSaveable { mutableStateOf("") }
                var shortCodeError by remember { mutableStateOf<String?>(null) }
                var showLegacyCodePaste by rememberSaveable { mutableStateOf(false) }
                var pairCode by remember { mutableStateOf("") }
                var pairError by remember { mutableStateOf<String?>(null) }

                LaunchedEffect(pendingQuickAction, appLockState.locked, activityVisible, status.cacheReady) {
                    val action = pendingQuickAction ?: return@LaunchedEffect
                    if (appLockState.locked || !activityVisible) return@LaunchedEffect
                    when (action) {
                        CaptureQuickActions.ACTION_OPEN_CAPTURE -> {
                            pendingQuickAction = null
                            companionSettingsOpen = false
                            workspace = false
                        }
                        CaptureQuickActions.ACTION_VOICE_MEMO -> {
                            companionSettingsOpen = false
                            workspace = false
                            if (status.cacheReady) {
                                pendingQuickAction = null
                                if (capturePermissionsReady &&
                                    !CaptureState.captureOpen.get() &&
                                    memoweave.sync.PhoneControls.captureAllowed(this@MainActivity)
                                ) {
                                    startExplicitly()
                                }
                            }
                        }
                        CaptureQuickActions.ACTION_START_RECORD -> {
                            companionSettingsOpen = false
                            workspace = false
                            if (status.cacheReady) {
                                pendingQuickAction = null
                                if (!capturePermissionsReady) {
                                    requestCapturePermissions()
                                } else if (!CaptureState.captureOpen.get() &&
                                    memoweave.sync.PhoneControls.captureAllowed(this@MainActivity)
                                ) {
                                    startExplicitly()
                                }
                            }
                        }
                        else -> pendingQuickAction = null
                    }
                }

                if (appLockState.locked) {
                    AppLockOverlay(
                        errorMessage = appLockError,
                        onUnlockClick = { launchAppLockPrompt() },
                    )
                    return@MemoWeaveTheme
                }

                LaunchedEffect(incomingPairUri) {
                    val uri = incomingPairUri
                    if (uri != null) {
                        incomingPairUri = null
                        companionSettingsOpen = false
                        workspace = false
                        pairScrollSeq++
                        val validation = NativeSyncClient.validatePairingCode(uri)
                        if (validation == null) {
                            showRepairPanel = false
                            SyncCoordinator.pair(this@MainActivity, uri)
                        } else {
                            showRepairPanel = true
                            showLegacyCodePaste = true
                            pairCode = uri
                            pairError = validation
                        }
                    }
                }

                BackHandler(enabled = !workspace) {
                    if (companionSettingsOpen) {
                        companionSettingsOpen = false
                    } else {
                        workspace = true
                    }
                }

                if (showQrScanner) {
                    QrScannerDialog(
                        onQrDecoded = { payload ->
                            showQrScanner = false
                            showRepairPanel = false
                            shortCodeError = null
                            pairError = null
                            SyncCoordinator.pair(this@MainActivity, payload)
                        },
                        onUseShortCode = {
                            showQrScanner = false
                            companionSettingsOpen = false
                            workspace = false
                            showRepairPanel = true
                            pairScrollSeq++
                        },
                        onDismiss = { showQrScanner = false },
                    )
                }

                if (workspace) {
                    PhoneWorkspace(
                        this@MainActivity,
                        status,
                        tab,
                        { tab = it },
                        java.time.LocalDate.parse(selectedDate),
                        { selectedDate = it.toString() },
                        pendingQuestion,
                        { companionSettingsOpen = false; workspace = false },
                        onStart,
                        ::pauseCapture,
                        ::stopCapture,
                        onToggleProactive = onToggleProactive,
                        onSnoozeToday = onSnoozeToday,
                        onResumeSnooze = onResumeSnooze,
                        onScanQrToPair = { showQrScanner = true },
                        onOpenPairing = {
                            companionSettingsOpen = false
                            workspace = false
                            showRepairPanel = true
                            pairScrollSeq++
                        },
                        today = java.time.LocalDate.parse(lastKnownToday),
                        startLabel = startLabel,
                        startEnabled = startEnabled,
                    )
                } else if (companionSettingsOpen) {
                    // Dedicated 随身设置 sub-screen housing secondary capture & privacy configuration
                    Scaffold(
                        containerColor = colors.background,
                        topBar = {
                            Column {
                                TopAppBar(
                                    title = { Text("随身设置", style = MaterialTheme.typography.titleLarge) },
                                    navigationIcon = {
                                        IconButton(onClick = { companionSettingsOpen = false }) {
                                            Icon(MemoWeaveIcons.ArrowBack, contentDescription = "返回收音与连接", tint = colors.textPrimary)
                                        }
                                    },
                                    colors = TopAppBarDefaults.topAppBarColors(
                                        containerColor = colors.surface,
                                        titleContentColor = colors.textPrimary,
                                    ),
                                )
                                HorizontalDivider(color = colors.border)
                            }
                        },
                    ) { innerPadding ->
                        val companionSettingsScroll = rememberScrollState()
                        Column(
                            Modifier
                                .fillMaxSize()
                                .padding(innerPadding)
                                .navigationBarsPadding()
                                .verticalScroll(companionSettingsScroll)
                                .padding(horizontal = 16.dp, vertical = 14.dp)
                                .padding(bottom = 24.dp),
                            verticalArrangement = Arrangement.spacedBy(14.dp),
                        ) {
                            AudioInputRoutingCard(
                                routeState = audioRouteState,
                                onTogglePreferBluetooth = { preferBt ->
                                    audioInputRouter.setPreference(
                                        if (preferBt) AudioInputPreference.AUTO_PREFER_BLUETOOTH
                                        else AudioInputPreference.BUILTIN_MIC_ONLY,
                                    )
                                    CaptureService.notifyAudioInputPreferenceChanged(this@MainActivity)
                                },
                                onRequestBluetoothPermission = {
                                    bluetoothPermissionLauncher.launch(android.Manifest.permission.BLUETOOTH_CONNECT)
                                },
                                sensitivityPreset = audioSensitivityPreset,
                                onSelectSensitivity = { preset ->
                                    audioSensitivityStore.setPreset(preset)
                                },
                            )

                            val currentKeepAlive = keepAliveSnapshot ?: KeepAliveHealth.inspect(this@MainActivity)
                            KeepAliveGuidanceCard(
                                snapshot = currentKeepAlive,
                                feedback = keepAliveFeedback,
                                onRequestBatteryWhitelist = {
                                    keepAliveFeedback = KeepAliveHealth.requestBatteryOptimizationWhitelist(this@MainActivity)
                                },
                                onOpenOemPowerSettings = {
                                    keepAliveFeedback = KeepAliveHealth.openOemAutoStartOrPowerSettings(
                                        this@MainActivity,
                                        currentKeepAlive.oem,
                                    )
                                },
                            )

                            PerceptionScheduleCard(
                                policy = schedulePolicy,
                                paired = sync.paired,
                                syncBusy = sync.busy,
                                scheduleSyncing = scheduleSyncing,
                                syncFeedback = scheduleSyncFeedback,
                                onSetEnabled = { scheduleStore.setScheduleEnabled(it); onScheduleMutated() },
                                onSnoozeToday = onSnoozeToday,
                                onClearSnooze = onResumeSnooze,
                                onApplyPreset = { scheduleStore.applyPreset(it); onScheduleMutated() },
                                onUpsertRule = { scheduleStore.upsertRule(it); onScheduleMutated() },
                                onToggleRule = { id, on -> scheduleStore.toggleRule(id, on); onScheduleMutated() },
                                onDeleteRule = { scheduleStore.deleteRule(it); onScheduleMutated() },
                                onSyncNow = {
                                    scheduleSyncing = true
                                    scheduleSyncFeedback = null
                                    SyncCoordinator.refreshSchedule(this@MainActivity) { ok, msg ->
                                        runOnUiThread {
                                            scheduleSyncing = false
                                            scheduleSyncFeedback = if (ok && scheduleStore.current().syncedFromDesktop) null else msg
                                        }
                                    }
                                },
                            )

                            HotwordsCard(
                                state = hotwordState,
                                paired = sync.paired,
                                syncBusy = sync.busy,
                                hotwordsSyncing = hotwordsSyncing,
                                syncFeedback = hotwordsSyncFeedback,
                                onSetCorrectionEnabled = {
                                    hotwordStore.setFlags(correctionEnabled = it)
                                    triggerHotwordsPush()
                                },
                                onSetUseKbNames = {
                                    hotwordStore.setFlags(useKbNames = it)
                                    triggerHotwordsPush()
                                },
                                onSetFuzzyPinyin = {
                                    hotwordStore.setFlags(fuzzyPinyin = it)
                                    triggerHotwordsPush()
                                },
                                onAddTerm = { raw ->
                                    val result = hotwordStore.addTerm(raw)
                                    if (result is HotwordAddResult.Added) triggerHotwordsPush()
                                    result
                                },
                                onRemoveTerm = { term ->
                                    hotwordStore.removeTerm(term)
                                    triggerHotwordsPush()
                                },
                                onSyncNow = {
                                    hotwordsSyncing = true
                                    hotwordsSyncFeedback = null
                                    SyncCoordinator.syncHotwords(this@MainActivity) { ok, msg ->
                                        runOnUiThread {
                                            hotwordsSyncing = false
                                            hotwordsSyncFeedback = if (ok && !hotwordStore.current().dirty) null else msg
                                        }
                                    }
                                },
                            )

                            OfflineDraftAsrCard(
                                state = offlineDraftState,
                                availability = offlineAsrAvail,
                                onToggleEnabled = { offlineDraftStore.setEnabled(it) },
                                onnxModelState = onnxModelState,
                                onDownloadOnnxModel = { url, sha, tokUrl, tokSha ->
                                    onnxModelManager.downloadAndInstallAsync(
                                        modelUrl = url,
                                        expectedModelSha256 = sha,
                                        tokensUrl = tokUrl,
                                        expectedTokensSha256 = tokSha,
                                    )
                                },
                                onCancelOnnxDownload = { onnxModelManager.cancelDownload() },
                                onDeleteOnnxModel = { onnxModelManager.deleteModel() },
                            )

                            AppLockSettingsCard(
                                enabled = appLockState.enabled,
                                deviceSecure = deviceSecure,
                                feedbackMessage = appLockSettingsFeedback,
                                onToggleEnabled = { enableLock ->
                                    val secureNow = AppLockGate.isDeviceSecure(this@MainActivity)
                                    deviceSecure = secureNow
                                    when (val res = appLockStore.setEnabled(enableLock, secureNow)) {
                                        is AppLockToggleResult.Updated -> appLockSettingsFeedback = null
                                        is AppLockToggleResult.DeviceNotSecure -> appLockSettingsFeedback = res.message
                                    }
                                },
                            )

                            val updateState by AppUpdateManager.state.collectAsState()
                            var feedbackSheetOpen by remember { mutableStateOf(false) }
                            if (feedbackSheetOpen) {
                                FeedbackBottomSheet(
                                    context = this@MainActivity,
                                    darkTheme = darkTheme,
                                    paired = sync.paired,
                                    proactiveEnabled = status.proactiveEnabled,
                                    onDismiss = { feedbackSheetOpen = false },
                                )
                            }
                            AppUpdateSettingsCard(
                                state = updateState,
                                onToggleAutoCheck = { AppUpdateManager.setAutoCheckEnabled(this@MainActivity, it) },
                                onCheckNow = { AppUpdateManager.checkForUpdates(this@MainActivity, silent = false) },
                                onDownloadAndInstall = { AppUpdateManager.downloadAndInstall(this@MainActivity) },
                                onOpenReleasePage = { AppUpdateManager.openReleasePage(this@MainActivity) },
                                onDismissVersion = { AppUpdateManager.dismissCurrentVersion(this@MainActivity) },
                                onSelectMirrorMode = { AppUpdateManager.setMirrorMode(this@MainActivity, it) },
                                onProbeMirrors = { AppUpdateManager.probeMirrors(this@MainActivity) },
                            )

                            FeedbackSettingsCard(
                                onOpenFeedback = { feedbackSheetOpen = true },
                            )

                            Card(
                                Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(16.dp),
                                colors = CardDefaults.cardColors(containerColor = colors.surface),
                                border = BorderStroke(1.dp, colors.border),
                            ) {
                                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                    Text("外观主题", style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold, color = colors.textPrimary))
                                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        AppThemeMode.entries.forEach { option ->
                                            val selected = themeMode == option
                                            Surface(
                                                onClick = { AppThemeController.setMode(this@MainActivity, option) },
                                                modifier = Modifier.weight(1f),
                                                shape = RoundedCornerShape(10.dp),
                                                color = if (selected) colors.brandSoft else colors.surfaceMuted,
                                                border = BorderStroke(1.dp, if (selected) colors.brand else colors.border),
                                            ) {
                                                Box(Modifier.padding(vertical = 10.dp), contentAlignment = Alignment.Center) {
                                                    Text(
                                                        option.label,
                                                        style = MaterialTheme.typography.labelMedium.copy(
                                                            color = if (selected) colors.brandDark else colors.textSecondary,
                                                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                                        ),
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else {
                    // Clean, focused 收音与连接 screen: Desktop Sync elevated to TOP + Capture Hero + 1-tap 随身设置
                    Scaffold(
                        containerColor = colors.background,
                        topBar = {
                            Column {
                                TopAppBar(
                                    title = { Text("收音与连接", style = MaterialTheme.typography.titleLarge) },
                                    navigationIcon = {
                                        IconButton(onClick = { workspace = true }) {
                                            Icon(MemoWeaveIcons.ArrowBack, contentDescription = "返回时间线与对话", tint = colors.textPrimary)
                                        }
                                    },
                                    actions = {
                                        IconButton(onClick = { companionSettingsOpen = true }) {
                                            Icon(
                                                MemoWeaveIcons.Settings,
                                                contentDescription = "随身设置",
                                                tint = colors.textPrimary,
                                                modifier = Modifier.size(21.dp),
                                            )
                                        }
                                    },
                                    colors = TopAppBarDefaults.topAppBarColors(
                                        containerColor = colors.surface,
                                        titleContentColor = colors.textPrimary,
                                    ),
                                )
                                HorizontalDivider(color = colors.border)
                            }
                        },
                    ) { innerPadding ->
                        val captureScrollState = rememberScrollState()
                        var pairingCardY by remember { mutableIntStateOf(-1) }
                        LaunchedEffect(pairScrollSeq, pairingCardY) {
                            if (pairScrollSeq > 0 && pairingCardY >= 0) {
                                captureScrollState.animateScrollTo(pairingCardY)
                                pairScrollSeq = 0
                            }
                        }
                        Column(
                            Modifier
                                .fillMaxSize()
                                .padding(innerPadding)
                                .navigationBarsPadding()
                                .verticalScroll(captureScrollState)
                                .padding(horizontal = 16.dp, vertical = 14.dp)
                                .padding(bottom = 24.dp),
                            verticalArrangement = Arrangement.spacedBy(14.dp),
                        ) {
                            // 1. Desktop Connection & Sync — ELEVATED TO VERY TOP!
                            Card(
                                Modifier.fillMaxWidth().onGloballyPositioned { pairingCardY = it.positionInParent().y.toInt() },
                                shape = RoundedCornerShape(16.dp),
                                colors = CardDefaults.cardColors(containerColor = colors.surface),
                                border = BorderStroke(1.dp, colors.border),
                            ) {
                                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                    ) {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Icon(MemoWeaveIcons.Link, contentDescription = null, tint = colors.brand, modifier = Modifier.size(18.dp))
                                            Text("电脑连接与同步", style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold, color = colors.textPrimary))
                                        }
                                        if (sync.paired && totalPendingSyncCount > 0) {
                                            Surface(
                                                shape = RoundedCornerShape(99.dp),
                                                color = colors.amberSurface,
                                                border = BorderStroke(1.dp, colors.amberBorder),
                                            ) {
                                                Text(
                                                    "$totalPendingSyncCount 条待同步",
                                                    style = MaterialTheme.typography.labelSmall.copy(
                                                        color = colors.amberText,
                                                        fontWeight = FontWeight.SemiBold,
                                                    ),
                                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                                )
                                            }
                                        }
                                    }
                                    if (sync.paired && !sync.pairing) {
                                        val banner = resolvePairedSyncBannerState(
                                            sync = sync,
                                            captureAllowed = captureAllowed,
                                            pendingSyncCount = totalPendingSyncCount,
                                        )
                                        val isWarning = banner.tone == PairedSyncBannerTone.WARNING_AMBER
                                        Surface(
                                            modifier = Modifier.fillMaxWidth(),
                                            shape = RoundedCornerShape(12.dp),
                                            color = if (isWarning) colors.amberSurface else colors.greenSurface,
                                            border = BorderStroke(1.dp, if (isWarning) colors.amberBorder else colors.greenBorder),
                                        ) {
                                            Row(
                                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                            ) {
                                                Icon(
                                                    if (isWarning) MemoWeaveIcons.AlertCircle else MemoWeaveIcons.CheckCircle,
                                                    contentDescription = null,
                                                    tint = if (isWarning) colors.amber else colors.green,
                                                    modifier = Modifier.size(16.dp),
                                                )
                                                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                                    Text(
                                                        banner.headline,
                                                        style = MaterialTheme.typography.bodySmall.copy(
                                                            fontWeight = FontWeight.SemiBold,
                                                            color = if (isWarning) colors.amberText else colors.green,
                                                        ),
                                                    )
                                                    banner.detail?.let { note ->
                                                        Text(
                                                            note,
                                                            style = MaterialTheme.typography.labelSmall,
                                                            color = colors.textSecondary,
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        Text(
                                            sync.text,
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = if (sync.lastSyncFailed) colors.liveRed else colors.textSecondary,
                                        )
                                    }

                                    sync.pairingFingerprint?.let { fingerprint ->
                                        Surface(
                                            modifier = Modifier.fillMaxWidth(),
                                            shape = RoundedCornerShape(12.dp),
                                            color = colors.brandSoft,
                                            border = BorderStroke(1.dp, colors.brandBorder),
                                        ) {
                                            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                                Text(
                                                    "如电脑端弹出确认窗口，请核对本机设备指纹并批准：",
                                                    style = MaterialTheme.typography.bodySmall.copy(color = colors.brandDark),
                                                )
                                                Text(
                                                    fingerprint.chunked(8).joinToString(" "),
                                                    style = MaterialTheme.typography.bodyMedium.copy(
                                                        fontFamily = FontFamily.Monospace,
                                                        fontWeight = FontWeight.SemiBold,
                                                        color = colors.textPrimary,
                                                    ),
                                                )
                                            }
                                        }
                                    }

                                    val submitShortCode: () -> Unit = {
                                        val normalized = NativeSyncClient.normalizeSixDigitCode(shortCodeInput)
                                        if (normalized == null) {
                                            shortCodeError = "请输入电脑端显示的 6 位数字同步码"
                                        } else {
                                            shortCodeError = null
                                            showRepairPanel = false
                                            SyncCoordinator.pairWithShortCode(this@MainActivity, normalized)
                                            shortCodeInput = ""
                                        }
                                    }

                                    if (sync.busy) {
                                        Row(
                                            Modifier.fillMaxWidth(),
                                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = colors.brand)
                                            Text(
                                                sync.text.ifBlank { "正在与电脑通信…" },
                                                style = MaterialTheme.typography.bodySmall,
                                                color = colors.textMuted,
                                                modifier = Modifier.weight(1f),
                                            )
                                            OutlinedButton(onClick = { SyncCoordinator.cancel() }) { Text("取消连接") }
                                        }
                                    } else {
                                        if (sync.paired) {
                                            Button(
                                                onClick = { SyncCoordinator.syncAllWithDesktop(this@MainActivity, silent = false) },
                                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                                                shape = RoundedCornerShape(12.dp),
                                                colors = ButtonDefaults.buttonColors(
                                                    containerColor = colors.brand,
                                                    contentColor = colors.onBrand,
                                                ),
                                            ) {
                                                Icon(MemoWeaveIcons.Refresh, contentDescription = null, modifier = Modifier.size(16.dp))
                                                Spacer(Modifier.width(6.dp))
                                                Text(if (totalPendingSyncCount > 0) "立即同步（$totalPendingSyncCount 条待同步）" else "立即同步")
                                            }
                                            TextButton(
                                                onClick = {
                                                    showRepairPanel = !showRepairPanel
                                                    shortCodeError = null
                                                    pairError = null
                                                },
                                                modifier = Modifier.fillMaxWidth(),
                                            ) {
                                                Text(
                                                    if (showRepairPanel) "收起重新配对" else "重新配对 / 切换电脑",
                                                    color = colors.textSecondary,
                                                )
                                            }
                                        }

                                        if (!sync.paired || showRepairPanel) {
                                            Button(
                                                onClick = { showQrScanner = true },
                                                modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp),
                                                shape = RoundedCornerShape(12.dp),
                                                colors = ButtonDefaults.buttonColors(
                                                    containerColor = colors.brand,
                                                    contentColor = colors.onBrand,
                                                ),
                                            ) {
                                                Icon(MemoWeaveIcons.QrCode, contentDescription = null, modifier = Modifier.size(18.dp))
                                                Spacer(Modifier.width(8.dp))
                                                Text(
                                                    "扫码连接电脑",
                                                    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                                                )
                                            }

                                            Surface(
                                                modifier = Modifier.fillMaxWidth(),
                                                shape = RoundedCornerShape(12.dp),
                                                color = colors.surfaceMuted,
                                                border = BorderStroke(1.dp, colors.border),
                                            ) {
                                                Column(
                                                    modifier = Modifier.padding(12.dp),
                                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                                ) {
                                                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                                        Text(
                                                            "6 位同步码",
                                                            style = MaterialTheme.typography.labelLarge.copy(
                                                                fontWeight = FontWeight.SemiBold,
                                                                color = colors.textPrimary,
                                                            ),
                                                        )
                                                        Text(
                                                            "在电脑端「织记 → 设置 → 手机配对与同步」查看 6 位数字，无需二次确认",
                                                            style = MaterialTheme.typography.bodySmall,
                                                            color = colors.textMuted,
                                                        )
                                                    }
                                                    OutlinedTextField(
                                                        value = shortCodeInput,
                                                        onValueChange = { raw ->
                                                            val digitsOnly = buildString {
                                                                for (ch in raw) {
                                                                    when {
                                                                        ch in '0'..'9' -> append(ch)
                                                                        ch in '\uFF10'..'\uFF19' ->
                                                                            append(('0'.code + (ch.code - '\uFF10'.code)).toChar())
                                                                    }
                                                                }
                                                            }.take(6)
                                                            shortCodeInput = digitsOnly
                                                            shortCodeError = null
                                                        },
                                                        label = { Text("输入 6 位同步码") },
                                                        placeholder = { Text("例如 482916") },
                                                        singleLine = true,
                                                        isError = shortCodeError != null,
                                                        keyboardOptions = KeyboardOptions(
                                                            keyboardType = KeyboardType.Number,
                                                            imeAction = ImeAction.Done,
                                                        ),
                                                        keyboardActions = KeyboardActions(
                                                            onDone = { submitShortCode() },
                                                        ),
                                                        textStyle = MaterialTheme.typography.titleMedium.copy(
                                                            fontFamily = FontFamily.Monospace,
                                                            fontWeight = FontWeight.SemiBold,
                                                        ),
                                                        modifier = Modifier.fillMaxWidth(),
                                                        shape = RoundedCornerShape(10.dp),
                                                    )
                                                    shortCodeError?.let { err ->
                                                        Text(err, color = colors.liveRed, style = MaterialTheme.typography.bodySmall)
                                                    }
                                                    val shortCodeReady = NativeSyncClient.isSixDigitPairingCode(shortCodeInput)
                                                    Button(
                                                        onClick = submitShortCode,
                                                        enabled = shortCodeReady && !sync.busy,
                                                        modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp),
                                                        shape = RoundedCornerShape(10.dp),
                                                        colors = ButtonDefaults.buttonColors(
                                                            containerColor = colors.brand,
                                                            contentColor = colors.onBrand,
                                                            disabledContainerColor = colors.disabledContainer,
                                                            disabledContentColor = colors.disabledContent,
                                                        ),
                                                    ) {
                                                        Text("一键连接并同步")
                                                    }
                                                }
                                            }

                                            // Collapsible legacy full pairing-code fallback (cross-subnet / manual paste)
                                            Surface(
                                                onClick = { showLegacyCodePaste = !showLegacyCodePaste },
                                                modifier = Modifier.fillMaxWidth(),
                                                shape = RoundedCornerShape(10.dp),
                                                color = Color.Transparent,
                                            ) {
                                                Row(
                                                    modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp, horizontal = 2.dp),
                                                    verticalAlignment = Alignment.CenterVertically,
                                                    horizontalArrangement = Arrangement.SpaceBetween,
                                                ) {
                                                    Text(
                                                        "粘贴完整配对码（跨网段备用）",
                                                        style = MaterialTheme.typography.labelMedium,
                                                        color = colors.textMuted,
                                                    )
                                                    Icon(
                                                        if (showLegacyCodePaste) MemoWeaveIcons.ChevronUp else MemoWeaveIcons.ChevronDown,
                                                        contentDescription = null,
                                                        tint = colors.textMuted,
                                                        modifier = Modifier.size(16.dp),
                                                    )
                                                }
                                            }

                                            if (showLegacyCodePaste) {
                                                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                                    OutlinedButton(
                                                        onClick = {
                                                            val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                                                            val clip = clipboard?.primaryClip?.getItemAt(0)
                                                                ?.coerceToText(this@MainActivity)?.toString()?.trim()
                                                            if (!clip.isNullOrEmpty()) {
                                                                pairCode = clip.take(16384)
                                                                pairError = NativeSyncClient.validatePairingCode(pairCode)
                                                            } else {
                                                                pairError = "剪贴板为空，请先在电脑复制完整配对码"
                                                            }
                                                        },
                                                        modifier = Modifier.fillMaxWidth(),
                                                        shape = RoundedCornerShape(10.dp),
                                                    ) {
                                                        Icon(MemoWeaveIcons.Paste, contentDescription = null, modifier = Modifier.size(16.dp))
                                                        Spacer(Modifier.width(6.dp))
                                                        Text("从剪贴板粘贴完整配对码")
                                                    }
                                                    OutlinedTextField(
                                                        value = pairCode,
                                                        onValueChange = {
                                                            if (it.length <= 16384) {
                                                                pairCode = it
                                                                pairError = null
                                                            }
                                                        },
                                                        label = { Text("完整配对码") },
                                                        placeholder = { Text("粘贴 memoweave://pair/... 或完整 JSON") },
                                                        isError = pairError != null,
                                                        modifier = Modifier.fillMaxWidth().heightIn(max = 150.dp),
                                                        shape = RoundedCornerShape(10.dp),
                                                    )
                                                    pairError?.let {
                                                        Text(it, color = colors.liveRed, style = MaterialTheme.typography.bodySmall)
                                                    }
                                                    OutlinedButton(
                                                        onClick = {
                                                            val trimmed = pairCode.trim()
                                                            val err = NativeSyncClient.validatePairingCode(trimmed)
                                                            if (err != null) {
                                                                pairError = err
                                                            } else {
                                                                showRepairPanel = false
                                                                showLegacyCodePaste = false
                                                                SyncCoordinator.pair(this@MainActivity, trimmed)
                                                                pairCode = ""
                                                                pairError = null
                                                            }
                                                        },
                                                        enabled = pairCode.isNotBlank() && !sync.busy,
                                                        modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                                                        shape = RoundedCornerShape(10.dp),
                                                        border = BorderStroke(1.dp, colors.brandBorder),
                                                    ) {
                                                        Text("校验并连接", color = colors.brandDark)
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    LanAutoSyncSection(
                                        paired = sync.paired,
                                        pairedEndpoint = pairedEndpoint,
                                        bgSyncStatus = bgSyncStatus,
                                        scanning = lanScanning,
                                        scanFeedback = lanScanFeedback,
                                        onToggleAutoSync = { enabled ->
                                            BackgroundSyncScheduler.setEnabled(this@MainActivity, enabled)
                                        },
                                        onDiscoverLan = {
                                            lanScanning = true
                                            lanScanFeedback = null
                                            SyncCoordinator.discoverDesktopOnLan(this@MainActivity) { _, msg ->
                                                runOnUiThread {
                                                    lanScanning = false
                                                    lanScanFeedback = msg
                                                    endpointRefreshTick++
                                                }
                                            }
                                        },
                                    )
                                }
                            }

                            status.cacheError?.let {
                                Surface(
                                    shape = RoundedCornerShape(12.dp),
                                    color = colors.liveRedSurface,
                                    border = BorderStroke(1.dp, colors.liveRedBorder),
                                ) {
                                    Text(it, color = colors.liveRed, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(12.dp))
                                }
                            }

                            // 2. Clean Capture Hero Card
                            RecordingCard(
                                status = status,
                                startLabel = startLabel,
                                startEnabled = startEnabled,
                                onStart = onStart,
                                onPause = ::pauseCapture,
                                onStop = ::stopCapture,
                                onToggleProactive = onToggleProactive,
                                onSnoozeToday = onSnoozeToday,
                                onResumeSnooze = onResumeSnooze,
                                showRoute = true,
                                sensitivityPreset = audioSensitivityPreset,
                                recentBookmarks = voiceBookmarks.take(5),
                                onAddBookmark = { cat, offsetMs ->
                                    VoiceBookmarkRepository.addAndSync(
                                        context = this@MainActivity,
                                        offsetMs = offsetMs,
                                        category = cat.key,
                                    )
                                },
                                onDeleteBookmark = { id ->
                                    voiceBookmarkStore.delete(id)
                                },
                                onSyncStatsClick = if (sync.paired) {
                                    { SyncCoordinator.syncAllWithDesktop(this@MainActivity, silent = false) }
                                } else null,
                            )

                            // 3. Dedicated 随身设置 quick-entry row (also accessible via top-right ⚙ icon)
                            Card(
                                onClick = { companionSettingsOpen = true },
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(16.dp),
                                colors = CardDefaults.cardColors(containerColor = colors.surface),
                                border = BorderStroke(1.dp, colors.border),
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Icon(
                                        MemoWeaveIcons.Settings,
                                        contentDescription = null,
                                        tint = colors.brand,
                                        modifier = Modifier.size(20.dp),
                                    )
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                        Text(
                                            "随身设置",
                                            style = MaterialTheme.typography.titleSmall.copy(
                                                fontWeight = FontWeight.SemiBold,
                                                color = colors.textPrimary,
                                            ),
                                        )
                                        Text(
                                            "蓝牙与音频输入 · 灵敏度 · 防杀后台 · 感知时段 · 热词 · 应用锁 · 外观主题",
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.textMuted,
                                        )
                                    }
                                    Icon(
                                        MemoWeaveIcons.ChevronRight,
                                        contentDescription = null,
                                        tint = colors.textMuted,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }

                            Text(
                                "手机负责本地加密收音，电脑负责语音转写与工作背景整理。开启「主动感知」后回到应用即自动监听待机，检测到说话自动录制，静音不存空片。",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                                modifier = Modifier.padding(horizontal = 4.dp),
                            )
                        }
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        visible = true
        activityVisible = true
        resumeSeq++
        refreshCapturePermissions()
        keepAliveSnapshot = KeepAliveHealth.inspect(this)
        deviceSecure = AppLockGate.isDeviceSecure(this)
        AppLockRepository.get(this).onReturnForeground(deviceSecure)
        AudioInputRouterRepository.get(this).refreshSnapshot()
        CaptureState.update { it.copy(proactiveEnabled = CaptureState.isProactiveEnabled(this)) }
        val curCapture = CaptureState.state.value
        if (curCapture.phase == CapturePhase.Stopped && isTransientCaptureNotice(curCapture.reason)) {
            val ageMs = curCapture.noticeIssuedAtMs?.let { System.currentTimeMillis() - it } ?: Long.MAX_VALUE
            if (ageMs >= 5_000L) {
                CaptureState.clearTransientNoticeIfUnchanged(curCapture.reason)
            }
        }
        CaptureService.notifyScheduleChanged()
        val syncState = memoweave.sync.PhoneSyncView.state.value
        val hasPending = MobileKbRepository.get(this).state.value.pendingMutations.isNotEmpty() ||
            MobileChatRepository.get(this).pendingCount.value > 0 ||
            curCapture.pendingAudioUploads > 0
        val stale = syncState.lastSuccessElapsedMs == null ||
            (android.os.SystemClock.elapsedRealtime() - syncState.lastSuccessElapsedMs) > 45_000L
        if (syncState.paired && (stale || hasPending) && !syncState.busy) {
            SyncCoordinator.syncAllWithDesktop(
                context = this,
                day = memoweave.syncwire.TimelineDay(
                    date = java.time.LocalDate.now().toString(),
                    timezone = java.time.ZoneId.systemDefault().id,
                ),
                silent = true,
            )
        }
    }

    override fun onPause() {
        visible = false
        activityVisible = false
        super.onPause()
    }

    override fun onStop() {
        AppLockRepository.get(this).onEnterBackground(isChangingConfigurations = isChangingConfigurations)
        appLockPromptAutoTriggered = false
        super.onStop()
    }

    override fun onDestroy() {
        LanReconnectMonitor.release()
        super.onDestroy()
    }

    private fun launchAppLockPrompt() {
        val store = AppLockRepository.get(this)
        val secureNow = AppLockGate.isDeviceSecure(this)
        deviceSecure = secureNow
        if (!secureNow) {
            store.onAuthSucceeded()
            appLockError = null
            return
        }
        appLockError = null
        AppLockGate.authenticate(
            context = this,
            onStarted = { store.markAuthPromptStarted() },
            onSuccess = {
                runOnUiThread {
                    store.onAuthSucceeded()
                    appLockError = null
                }
            },
            onFailure = { message ->
                runOnUiThread {
                    store.onAuthCancelledOrFailed()
                    appLockError = message
                }
            },
        )
    }

    private fun refreshCapturePermissions() {
        capturePermissionsReady = CapturePermissions.ready(this)
    }

    private fun requestCapturePermissions() {
        if (!visible || permissionRequestPending) return
        val needed = CapturePermissions.missingRuntimePermissions(this)
        if (needed.isNotEmpty()) {
            permissionRequestPending = true
            permissions.launch(needed)
            return
        }
        refreshCapturePermissions()
        if (capturePermissionsReady) return

        val notifications = getSystemService(NotificationManager::class.java)
        val channelBlocked = notifications.areNotificationsEnabled() &&
            notifications.getNotificationChannel(CaptureService.CHANNEL)?.importance == NotificationManager.IMPORTANCE_NONE
        val settings = if (channelBlocked) {
            Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_CHANNEL_ID, CaptureService.CHANNEL)
        } else {
            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
        }
        startActivity(settings.putExtra(Settings.EXTRA_APP_PACKAGE, packageName))
    }

    private fun pauseCapture() {
        startService(Intent(this, CaptureService::class.java).setAction(CaptureService.PAUSE))
    }

    private fun stopCapture() {
        startService(Intent(this, CaptureService::class.java).setAction(CaptureService.STOP))
    }

    private fun startExplicitly() {
        if (!visible || permissionRequestPending || !CaptureState.state.value.cacheReady) return
        refreshCapturePermissions()
        if (!capturePermissionsReady) return
        if (!memoweave.sync.PhoneControls.captureAllowed(this)) {
            CaptureState.update { it.copy(reason = "电脑尚未授权手机采集，请在电脑「设置 → 采集与设备」授权后重试") }
            return
        }
        val intent = Intent(this, CaptureService::class.java)
            .setAction(CaptureService.START)
            .putExtra("visible-grant", StartGrant.issue())
        try {
            startForegroundService(intent)
        } catch (_: Exception) {
            CaptureState.update { it.copy(phase = CapturePhase.Unavailable, reason = "无法启动收音，请回到应用重试") }
        }
    }

    private fun toggleProactive(enabled: Boolean) {
        CaptureState.setProactiveEnabled(this, enabled)
        if (enabled) {
            startProactive()
        } else {
            pendingProactiveAfterPermission = false
            if (CaptureState.captureOpen.get() || CaptureState.state.value.phase == CapturePhase.Paused) {
                startService(Intent(this, CaptureService::class.java).setAction(CaptureService.STOP))
            }
        }
    }

    private fun startProactive() {
        if (!visible || permissionRequestPending || !CaptureState.state.value.cacheReady) return
        refreshCapturePermissions()
        if (!capturePermissionsReady) {
            pendingProactiveAfterPermission = true
            requestCapturePermissions()
            return
        }
        if (!memoweave.sync.PhoneControls.captureAllowed(this)) {
            CaptureState.update { it.copy(reason = "电脑尚未授权手机采集，请在电脑「设置 → 采集与设备」授权并同步后自动进入监听") }
            return
        }
        val intent = Intent(this, CaptureService::class.java)
            .setAction(CaptureService.START_PROACTIVE)
            .putExtra("visible-grant", StartGrant.issue())
        try {
            startForegroundService(intent)
        } catch (_: Exception) {
            CaptureState.update { it.copy(phase = CapturePhase.Unavailable, reason = "无法启动主动感知，请回到应用重试") }
        }
    }
}
