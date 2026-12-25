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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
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
import memoweave.sync.DiscoveredDesktop
import memoweave.sync.LanDesktopDiscovery
import memoweave.sync.LanReconnectMonitor
import memoweave.sync.MobileKbRepository
import memoweave.sync.NativeSyncClient
import memoweave.sync.PhoneControls
import memoweave.sync.SyncCoordinator
import memoweave.sync.SyncWireTransport
import memoweave.ui.AudioInputRoutingCard
import memoweave.ui.SyncDiagnosticsCard
import memoweave.ui.formatStorageBytes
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

internal data class PendingDeepLinkPair(
    val rawUri: String,
    val endpoint: String,
    val fingerprintPrefix: String,
    val fullFingerprint: String,
    val alreadyPaired: Boolean,
    val currentPairedEndpoint: String?,
)

internal sealed class DeepLinkPairResolution {
    data class NeedsConfirmation(val pending: PendingDeepLinkPair) : DeepLinkPairResolution()
    data class Invalid(val rawUri: String, val errorMessage: String) : DeepLinkPairResolution()
}

internal fun resolveIncomingDeepLinkPair(
    rawUri: String,
    currentlyPaired: Boolean,
    currentPairedEndpoint: String?,
): DeepLinkPairResolution {
    val trimmed = rawUri.trim()
    val validationError = NativeSyncClient.validatePairingCode(trimmed)
    if (validationError != null) {
        return DeepLinkPairResolution.Invalid(trimmed, validationError)
    }
    return try {
        val parsed = NativeSyncClient.parsePairingCode(trimmed)
        val fp = parsed.host.fingerprint.trim().lowercase()
        DeepLinkPairResolution.NeedsConfirmation(
            PendingDeepLinkPair(
                rawUri = trimmed,
                endpoint = parsed.host.endpoint,
                fingerprintPrefix = SyncWireTransport.formatFingerprintPrefix(fp, 16),
                fullFingerprint = fp,
                alreadyPaired = currentlyPaired,
                currentPairedEndpoint = currentPairedEndpoint?.trim()?.takeIf { it.isNotEmpty() },
            ),
        )
    } catch (_: Exception) {
        DeepLinkPairResolution.Invalid(
            trimmed,
            "配对码格式无效，请在电脑「设置 → 采集与设备 → 手机配对与同步」重新生成并复制",
        )
    }
}

internal data class ShortCodeHostOption(
    val desktop: DiscoveredDesktop,
    val hostName: String,
    val endpoint: String,
    val fingerprintPrefix: String,
    val fullFingerprint: String,
    val pairingActive: Boolean,
)

internal data class PendingShortCodePair(
    val sixDigits: String,
    val candidates: List<ShortCodeHostOption>,
    val alreadyPaired: Boolean,
    val currentPairedEndpoint: String?,
) {
    val isAmbiguous: Boolean get() = candidates.size > 1
}

internal sealed class ShortCodeDiscoveryResolution {
    data class ReadyForConfirmation(val pending: PendingShortCodePair) : ShortCodeDiscoveryResolution()
    data class Error(val message: String) : ShortCodeDiscoveryResolution()
}

internal fun resolveShortCodeDiscovery(
    rawCode: String,
    discovered: List<DiscoveredDesktop>,
    currentlyPaired: Boolean,
    currentPairedEndpoint: String?,
    parseNumericIp: (String) -> java.net.InetAddress = { ipText ->
        android.net.InetAddresses.parseNumericAddress(ipText)
    },
): ShortCodeDiscoveryResolution {
    val sixDigits = SyncWireTransport.normalizeSixDigitCode(rawCode)
        ?: return ShortCodeDiscoveryResolution.Error("请输入电脑端显示的 6 位数字同步码")
    if (discovered.isEmpty()) {
        return ShortCodeDiscoveryResolution.Error(
            "未在局域网发现织记电脑端，请确认手机和电脑在同一 Wi-Fi 且电脑端已开启同步",
        )
    }
    val pairingList = LanDesktopDiscovery.pairingCandidates(discovered)
    if (pairingList.isEmpty()) {
        return ShortCodeDiscoveryResolution.Error(
            "已发现局域网电脑，但电脑端未广播配对证书；请升级电脑端或改用扫码/粘贴完整配对码",
        )
    }
    val verifiedOptions = pairingList.mapNotNull { candidate ->
        val verified = runCatching {
            SyncWireTransport.verifyShortCodeCandidate(candidate, sixDigits, parseNumericIp)
        }.getOrNull() ?: return@mapNotNull null
        ShortCodeHostOption(
            desktop = candidate,
            hostName = candidate.hostName.trim().ifEmpty { candidate.hostAddress },
            endpoint = verified.host.endpoint,
            fingerprintPrefix = SyncWireTransport.formatFingerprintPrefix(verified.host.fingerprint, 16),
            fullFingerprint = verified.host.fingerprint,
            pairingActive = candidate.pairingActive,
        )
    }
    if (verifiedOptions.isEmpty()) {
        return ShortCodeDiscoveryResolution.Error("发现的电脑证书指纹校验未通过，请改用扫码配对")
    }
    return ShortCodeDiscoveryResolution.ReadyForConfirmation(
        PendingShortCodePair(
            sixDigits = sixDigits,
            candidates = verifiedOptions,
            alreadyPaired = currentlyPaired,
            currentPairedEndpoint = currentPairedEndpoint?.trim()?.takeIf { it.isNotEmpty() },
        ),
    )
}

class MainActivity : ComponentActivity() {
    private var visible = false
    private var activityVisible by mutableStateOf(false)
    private var resumeSeq by mutableIntStateOf(0)
    private var capturePermissionsReady by mutableStateOf(false)
    private var permissionRequestPending by mutableStateOf(false)
    private var pendingProactiveAfterPermission = false
    private var incomingPairUri by mutableStateOf<String?>(null)
    private var pendingDeepLinkPair by mutableStateOf<PendingDeepLinkPair?>(null)
    private var pendingShortCodePair by mutableStateOf<PendingShortCodePair?>(null)
    private var shortCodeDiscovering by mutableStateOf(false)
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
        val quickAction = CaptureQuickActions.extractVerifiedQuickAction(this, intent)
        if (!quickAction.isNullOrBlank()) {
            pendingQuickAction = quickAction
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
                        intent?.data = null
                        companionSettingsOpen = false
                        workspace = false
                        pairScrollSeq++
                        val existingHost = runCatching { NativeSyncClient(this@MainActivity).paired() }.getOrNull()
                        when (
                            val resolution = resolveIncomingDeepLinkPair(
                                rawUri = uri,
                                currentlyPaired = existingHost != null || sync.paired,
                                currentPairedEndpoint = existingHost?.endpoint ?: pairedEndpoint,
                            )
                        ) {
                            is DeepLinkPairResolution.NeedsConfirmation -> {
                                pendingDeepLinkPair = resolution.pending
                                pairError = null
                            }
                            is DeepLinkPairResolution.Invalid -> {
                                pendingDeepLinkPair = null
                                showRepairPanel = true
                                showLegacyCodePaste = true
                                pairCode = resolution.rawUri
                                pairError = resolution.errorMessage
                            }
                        }
                    }
                }

                pendingDeepLinkPair?.let { pending ->
                    DeepLinkPairConfirmDialog(
                        pending = pending,
                        darkTheme = darkTheme,
                        onCancel = { pendingDeepLinkPair = null },
                        onConfirm = {
                            pendingDeepLinkPair = null
                            showRepairPanel = false
                            shortCodeError = null
                            pairError = null
                            SyncCoordinator.pair(this@MainActivity, pending.rawUri)
                        },
                    )
                }

                pendingShortCodePair?.let { pending ->
                    ShortCodeHostConfirmDialog(
                        pending = pending,
                        darkTheme = darkTheme,
                        onCancel = { pendingShortCodePair = null },
                        onUseQrScanner = {
                            pendingShortCodePair = null
                            showQrScanner = true
                        },
                        onConfirmHost = { option ->
                            val pinnedPayload = runCatching {
                                SyncWireTransport.encodePinnedShortCodePairing(option.desktop, pending.sixDigits)
                            }.getOrNull()
                            pendingShortCodePair = null
                            if (pinnedPayload != null) {
                                showRepairPanel = false
                                shortCodeError = null
                                pairError = null
                                shortCodeInput = ""
                                SyncCoordinator.pair(this@MainActivity, pinnedPayload)
                            } else {
                                shortCodeError = "目标电脑证书校验未通过，请改用扫码配对"
                            }
                        },
                    )
                }

                BackHandler(enabled = !workspace) {
                    if (companionSettingsOpen) {
                        companionSettingsOpen = false
                    } else {
                        workspace = true
                    }
                }

                BackHandler(enabled = workspace && tab != 0) {
                    tab = 0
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
                                .imePadding()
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
                                .imePadding()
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
                                            modifier = Modifier.weight(1f).padding(end = 8.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Icon(MemoWeaveIcons.Link, contentDescription = null, tint = colors.brand, modifier = Modifier.size(18.dp))
                                            Text(
                                                "电脑连接与同步",
                                                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold, color = colors.textPrimary),
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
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
                                            color = if (sync.lastSyncFailed) colors.amberText else colors.textSecondary,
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
                                        } else if (!shortCodeDiscovering && !sync.busy) {
                                            shortCodeError = null
                                            shortCodeDiscovering = true
                                            lifecycleScope.launch {
                                                val discovered = withContext(Dispatchers.IO) {
                                                    LanDesktopDiscovery.discoverPairingDesktopsOnLan(
                                                        context = this@MainActivity,
                                                    )
                                                }
                                                val existingHost = withContext(Dispatchers.IO) {
                                                    runCatching { NativeSyncClient(this@MainActivity).paired() }.getOrNull()
                                                }
                                                shortCodeDiscovering = false
                                                when (
                                                    val resolution = resolveShortCodeDiscovery(
                                                        rawCode = normalized,
                                                        discovered = discovered,
                                                        currentlyPaired = existingHost != null || sync.paired,
                                                        currentPairedEndpoint = existingHost?.endpoint ?: pairedEndpoint,
                                                    )
                                                ) {
                                                    is ShortCodeDiscoveryResolution.ReadyForConfirmation -> {
                                                        pendingShortCodePair = resolution.pending
                                                    }
                                                    is ShortCodeDiscoveryResolution.Error -> {
                                                        shortCodeError = resolution.message
                                                    }
                                                }
                                            }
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
                                                            "在电脑端「织记 → 设置 → 手机配对与同步」查看 6 位数字，核对目标电脑后一键连接",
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
                                                        Text(err, color = colors.amberText, style = MaterialTheme.typography.bodySmall)
                                                    }
                                                    val shortCodeReady = NativeSyncClient.isSixDigitPairingCode(shortCodeInput)
                                                    Button(
                                                        onClick = submitShortCode,
                                                        enabled = shortCodeReady && !sync.busy && !shortCodeDiscovering,
                                                        modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp),
                                                        shape = RoundedCornerShape(10.dp),
                                                        colors = ButtonDefaults.buttonColors(
                                                            containerColor = colors.brand,
                                                            contentColor = colors.onBrand,
                                                            disabledContainerColor = colors.disabledContainer,
                                                            disabledContentColor = colors.disabledContent,
                                                        ),
                                                    ) {
                                                        if (shortCodeDiscovering) {
                                                            CircularProgressIndicator(
                                                                modifier = Modifier.size(16.dp),
                                                                strokeWidth = 2.dp,
                                                                color = colors.disabledContent,
                                                            )
                                                            Spacer(Modifier.width(8.dp))
                                                            Text("正在局域网查找电脑…")
                                                        } else {
                                                            Text("一键连接并同步")
                                                        }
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
                                                        Text(it, color = colors.amberText, style = MaterialTheme.typography.bodySmall)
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
                                    color = colors.amberSurface,
                                    border = BorderStroke(1.dp, colors.amberBorder),
                                ) {
                                    Text(it, color = colors.amberText, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(12.dp))
                                }
                            }

                            // 3. Calm Sync Diagnostics & Safe Synced-Audio Cleanup Card
                            var storageStats by remember {
                                mutableStateOf(
                                    memoweave.cache.SyncedAudioStorageStats(
                                        totalClips = status.savedOnPhone,
                                        totalBytes = status.cacheBytes,
                                        cleanableSyncedClips = 0,
                                        cleanableSyncedBytes = 0L,
                                        preservedUnsyncedClips = status.savedOnPhone,
                                        quarantinedFiles = 0,
                                    ),
                                )
                            }
                            var cleaningCache by remember { mutableStateOf(false) }
                            var cleanupFeedback by remember { mutableStateOf<String?>(null) }
                            var diagClockTick by remember { mutableLongStateOf(android.os.SystemClock.elapsedRealtime()) }
                            LaunchedEffect(Unit) {
                                while (true) {
                                    delay(30_000L)
                                    diagClockTick = android.os.SystemClock.elapsedRealtime()
                                }
                            }
                            LaunchedEffect(
                                status.savedOnPhone,
                                status.storedOnPrimary,
                                status.processedOnPrimary,
                                status.receiptRevision,
                                sync.lastSuccessElapsedMs,
                            ) {
                                diagClockTick = android.os.SystemClock.elapsedRealtime()
                                val inspected = withContext(Dispatchers.IO) {
                                    runCatching {
                                        memoweave.cache.SyncedAudioCleanup.inspect(
                                            memoweave.cache.AudioCache(this@MainActivity),
                                            memoweave.sync.ReceiptLedger(this@MainActivity),
                                        )
                                    }.getOrNull()
                                }
                                if (inspected != null) {
                                    storageStats = inspected
                                }
                            }
                            SyncDiagnosticsCard(
                                sync = sync,
                                nowElapsedMs = diagClockTick,
                                storageStats = storageStats,
                                cleaning = cleaningCache,
                                cleanupFeedback = cleanupFeedback,
                                onCleanupSyncedAudio = {
                                    if (cleaningCache) return@SyncDiagnosticsCard
                                    cleaningCache = true
                                    cleanupFeedback = null
                                    lifecycleScope.launch {
                                        val result = withContext(Dispatchers.IO) {
                                            runCatching {
                                                val cache = memoweave.cache.AudioCache(this@MainActivity)
                                                val ledger = memoweave.sync.ReceiptLedger(this@MainActivity)
                                                val cleaned = memoweave.cache.SyncedAudioCleanup.cleanupConfirmedSynced(cache, ledger)
                                                val refreshed = memoweave.cache.SyncedAudioCleanup.inspect(cache, ledger)
                                                cleaned to refreshed
                                            }.getOrNull()
                                        }
                                        cleaningCache = false
                                        if (result != null) {
                                            val (cleaned, refreshed) = result
                                            storageStats = refreshed
                                            CaptureState.update {
                                                it.copy(
                                                    savedOnPhone = cleaned.remainingClips,
                                                    cacheBytes = cleaned.remainingBytes,
                                                )
                                            }
                                            cleanupFeedback = if (cleaned.removedClips > 0) {
                                                "已安全清理 ${cleaned.removedClips} 段已整理录音，释放 ${formatStorageBytes(cleaned.freedBytes)}"
                                            } else {
                                                "暂无可清理的已整理缓存"
                                            }
                                        }
                                    }
                                },
                            )

                            // 4. Clean Capture Hero Card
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

@Composable
private fun DeepLinkPairConfirmDialog(
    pending: PendingDeepLinkPair,
    darkTheme: Boolean,
    onCancel: () -> Unit,
    onConfirm: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    AlertDialog(
        onDismissRequest = onCancel,
        properties = DialogProperties(
            dismissOnBackPress = true,
            dismissOnClickOutside = false,
        ),
        containerColor = colors.surface,
        shape = RoundedCornerShape(18.dp),
        title = {
            SyncDialogSystemBars(darkTheme)
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Shield,
                    contentDescription = null,
                    tint = colors.brand,
                    modifier = Modifier.size(20.dp),
                )
                Text(
                    "确认配对电脑",
                    style = MaterialTheme.typography.titleMedium.copy(
                        fontWeight = FontWeight.SemiBold,
                        color = colors.textPrimary,
                    ),
                )
            }
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    "收到外部配对链接，请核对以下电脑地址与安全指纹，确认是你的织记电脑端后再继续：",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.textSecondary,
                )
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = colors.surfaceMuted,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                "目标电脑地址",
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.textMuted,
                            )
                            Text(
                                pending.endpoint,
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                            )
                        }
                        HorizontalDivider(color = colors.border)
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                "电脑安全指纹（前 16 位）",
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.textMuted,
                            )
                            Text(
                                pending.fingerprintPrefix,
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                            )
                        }
                    }
                }
                if (pending.alreadyPaired) {
                    val currentTarget = pending.currentPairedEndpoint?.let { "（$it）" }.orEmpty()
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.amberSurface,
                        border = BorderStroke(1.dp, colors.amberBorder),
                    ) {
                        Row(
                            modifier = Modifier.padding(10.dp),
                            verticalAlignment = Alignment.Top,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                MemoWeaveIcons.AlertCircle,
                                contentDescription = null,
                                tint = colors.amber,
                                modifier = Modifier.size(16.dp).padding(top = 1.dp),
                            )
                            Text(
                                "当前手机已配对电脑$currentTarget。确认后将切换到新的电脑，并将待同步的本地录音与记录上传到新电脑。",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.amberText,
                            )
                        }
                    }
                }
            }
        },
        dismissButton = {
            OutlinedButton(
                onClick = onCancel,
                shape = RoundedCornerShape(10.dp),
            ) {
                Text("取消")
            }
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                shape = RoundedCornerShape(10.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.brand,
                    contentColor = colors.onBrand,
                ),
            ) {
                Text("确认配对")
            }
        },
    )
}

@Composable
private fun ShortCodeHostConfirmDialog(
    pending: PendingShortCodePair,
    darkTheme: Boolean,
    onCancel: () -> Unit,
    onUseQrScanner: () -> Unit,
    onConfirmHost: (ShortCodeHostOption) -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    var selectedIndex by remember(pending) {
        mutableIntStateOf(if (pending.isAmbiguous) -1 else 0)
    }
    AlertDialog(
        onDismissRequest = onCancel,
        properties = DialogProperties(
            dismissOnBackPress = true,
            dismissOnClickOutside = false,
        ),
        containerColor = colors.surface,
        shape = RoundedCornerShape(18.dp),
        title = {
            SyncDialogSystemBars(darkTheme)
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    if (pending.isAmbiguous) MemoWeaveIcons.AlertCircle else MemoWeaveIcons.Shield,
                    contentDescription = null,
                    tint = if (pending.isAmbiguous) colors.amber else colors.brand,
                    modifier = Modifier.size(20.dp),
                )
                Text(
                    if (pending.isAmbiguous) "发现多台可配对电脑" else "核对目标电脑并配对",
                    style = MaterialTheme.typography.titleMedium.copy(
                        fontWeight = FontWeight.SemiBold,
                        color = colors.textPrimary,
                    ),
                )
            }
        },
        text = {
            val scrollState = rememberScrollState()
            Column(
                modifier = Modifier.verticalScroll(scrollState),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (pending.isAmbiguous) {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.amberSurface,
                        border = BorderStroke(1.dp, colors.amberBorder),
                    ) {
                        Row(
                            modifier = Modifier.padding(10.dp),
                            verticalAlignment = Alignment.Top,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                MemoWeaveIcons.AlertCircle,
                                contentDescription = null,
                                tint = colors.amber,
                                modifier = Modifier.size(16.dp).padding(top = 1.dp),
                            )
                            Text(
                                "局域网中发现 ${pending.candidates.size} 台可配对电脑，可能存在多台设备同时开启配对或网络干扰。请核对电脑名称、地址与安全指纹，仅选择你本人的电脑后再确认（或改用扫码配对）。",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.amberText,
                            )
                        }
                    }
                } else {
                    Text(
                        "发送 6 位同步码前，请核对已发现电脑的名称、地址与安全指纹：",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textSecondary,
                    )
                }

                pending.candidates.forEachIndexed { idx, option ->
                    val selected = idx == selectedIndex
                    Surface(
                        onClick = { selectedIndex = idx },
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = if (selected) colors.brandSoft else colors.surfaceMuted,
                        border = BorderStroke(
                            width = if (selected) 1.5.dp else 1.dp,
                            color = if (selected) colors.brand else colors.border,
                        ),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Text(
                                    option.hostName,
                                    style = MaterialTheme.typography.titleSmall.copy(
                                        fontWeight = FontWeight.SemiBold,
                                        color = colors.textPrimary,
                                    ),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f).padding(end = 8.dp),
                                )
                                if (option.pairingActive) {
                                    Surface(
                                        shape = RoundedCornerShape(99.dp),
                                        color = colors.greenSurface,
                                        border = BorderStroke(1.dp, colors.greenBorder),
                                    ) {
                                        Text(
                                            "配对中",
                                            style = MaterialTheme.typography.labelSmall.copy(color = colors.green),
                                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                        )
                                    }
                                }
                            }
                            Text(
                                "地址：${option.endpoint}",
                                style = MaterialTheme.typography.bodySmall.copy(
                                    fontFamily = FontFamily.Monospace,
                                    color = colors.textSecondary,
                                ),
                            )
                            Text(
                                "安全指纹：${option.fingerprintPrefix}",
                                style = MaterialTheme.typography.bodySmall.copy(
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = FontWeight.Medium,
                                    color = colors.textPrimary,
                                ),
                            )
                        }
                    }
                }

                if (pending.alreadyPaired) {
                    val currentTarget = pending.currentPairedEndpoint?.let { "（$it）" }.orEmpty()
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.amberSurface,
                        border = BorderStroke(1.dp, colors.amberBorder),
                    ) {
                        Row(
                            modifier = Modifier.padding(10.dp),
                            verticalAlignment = Alignment.Top,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                MemoWeaveIcons.AlertCircle,
                                contentDescription = null,
                                tint = colors.amber,
                                modifier = Modifier.size(16.dp).padding(top = 1.dp),
                            )
                            Text(
                                "当前手机已配对电脑$currentTarget。确认后将切换到选定电脑，并将待同步的本地录音与记录上传到新电脑。",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.amberText,
                            )
                        }
                    }
                }

                if (pending.isAmbiguous) {
                    TextButton(
                        onClick = onUseQrScanner,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("改用扫码配对（更安全）", color = colors.brand)
                    }
                }
            }
        },
        dismissButton = {
            OutlinedButton(
                onClick = onCancel,
                shape = RoundedCornerShape(10.dp),
            ) {
                Text("取消")
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    val chosen = pending.candidates.getOrNull(selectedIndex) ?: return@Button
                    onConfirmHost(chosen)
                },
                enabled = selectedIndex in pending.candidates.indices,
                shape = RoundedCornerShape(10.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.brand,
                    contentColor = colors.onBrand,
                    disabledContainerColor = colors.disabledContainer,
                    disabledContentColor = colors.disabledContent,
                ),
            ) {
                Text("确认配对")
            }
        },
    )
}
