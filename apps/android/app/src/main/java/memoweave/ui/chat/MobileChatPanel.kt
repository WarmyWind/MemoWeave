package memoweave.ui.chat

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.speech.RecognizerIntent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import memoweave.capture.CapturePhase
import memoweave.capture.CaptureStatus
import memoweave.sync.PhoneControls
import memoweave.sync.PhoneSyncView
import memoweave.sync.SyncCoordinator
import memoweave.ui.theme.AppThemeController
import memoweave.ui.theme.AppThemeMode
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.timeline.CalendarDialog
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.UUID

@Composable
fun MobileChatPanel(
    context: Context,
    selectedDate: LocalDate,
    onDay: (LocalDate) -> Unit,
    pending: MutableState<String?>,
    captureStatus: CaptureStatus,
    onStartRecording: () -> Unit,
    onPauseRecording: () -> Unit,
    onStopRecording: () -> Unit,
    onToggleProactive: ((Boolean) -> Unit)?,
    modifier: Modifier = Modifier,
    onOpenCalendar: (() -> Unit)? = null,
) {
    val colors = MemoWeaveTheme.colors
    val focusManager = LocalFocusManager.current
    val store = remember(context) { MobileChatRepository.get(context) }
    val chatState by store.state.collectAsState()
    val pendingDraftCount by store.pendingCount.collectAsState()
    val sync by PhoneSyncView.state.collectAsState()
    val themeMode by AppThemeController.mode.collectAsState()
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    val snackbarHostState = remember { SnackbarHostState() }

    var composerText by remember {
        mutableStateOf(pending.value ?: store.loadComposerDraft())
    }
    var sending by remember { mutableStateOf(false) }
    var syncingDrafts by remember { mutableStateOf(false) }
    var calendarOpen by remember { mutableStateOf(false) }
    var feedbackBadge by remember {
        mutableStateOf(
            if (store.consumeColdRestoreNotice()) "已恢复上次未发送输入" else null,
        )
    }

    val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val isActivelyRecording = captureStatus.phase == CapturePhase.Recording ||
        captureStatus.phase == CapturePhase.Quiet ||
        captureStatus.phase == CapturePhase.AutoRecording

    fun nowClock(): String = Instant.now().atZone(ZoneId.systemDefault())
        .format(DateTimeFormatter.ofPattern("HH:mm"))

    fun updateComposer(next: String) {
        composerText = next
        pending.value = next
        store.saveComposerDraft(next)
    }

    val speechLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val spoken = result.data
                ?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)
                ?.firstOrNull()
                ?.trim()
            if (!spoken.isNullOrEmpty()) {
                val merged = if (composerText.isBlank()) spoken else "${composerText.trimEnd()} $spoken"
                updateComposer(merged)
                feedbackBadge = "已转入语音文本 · ${nowClock()}"
            }
        }
    }

    fun triggerVoiceOrMemo() {
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, "zh-CN")
            putExtra(RecognizerIntent.EXTRA_PROMPT, "说出问题或工作备忘")
        }
        val canDictate = runCatching { intent.resolveActivity(context.packageManager) != null }.getOrDefault(false)
        if (canDictate && !isActivelyRecording) {
            val launched = runCatching { speechLauncher.launch(intent) }.isSuccess
            if (launched) return
        }
        // Fallback for MIUI/HyperOS devices without Google SpeechRecognizer: toggle MemoWeave local voice memo capture!
        if (isActivelyRecording) {
            onStopRecording()
            feedbackBadge = "已停止语音备忘录音 · ${nowClock()}"
        } else {
            onStartRecording()
            val nowIso = Instant.now().toString()
            val clock = nowClock()
            store.addItem(
                MobileChatItem(
                    id = UUID.randomUUID().toString(),
                    role = ChatItemRole.USER,
                    text = "🎙 语音备忘（$clock）· 已启动本机加密收音，同步到电脑后自动转写与整理",
                    referenceDate = selectedDate.toString(),
                    createdAtIso = nowIso,
                    updatedAtIso = nowIso,
                    syncState = ChatSyncState.VOICE_MEMO,
                ),
            )
            feedbackBadge = "已启动语音备忘 · $clock"
        }
    }

    val localActions = remember(context, captureStatus, sync, themeMode, pendingDraftCount) {
        object : LocalMobileActions {
            override fun setProactiveVad(enabled: Boolean): String {
                onToggleProactive?.invoke(enabled)
                val allowed = PhoneControls.captureAllowed(context)
                return if (enabled) {
                    if (allowed) "已开启手机端「${memoweave.ui.PROACTIVE_PERCEPTION_TOGGLE_LABEL}」，检测到人声将自动录制。"
                    else "已开启「主动感知」开关；待电脑授权手机采集并同步后将自动进入低功耗监听。"
                } else {
                    "已关闭手机端「${memoweave.ui.PROACTIVE_PERCEPTION_TOGGLE_LABEL}」。"
                }
            }

            override fun startRecording(): String {
                onStartRecording()
                return if (PhoneControls.captureAllowed(context)) {
                    "已启动手机端本地加密收音。"
                } else {
                    "当前配对电脑尚未授权手机采集，请在电脑「设置 → 采集与设备」授权后重试。"
                }
            }

            override fun pauseRecording(): String {
                onPauseRecording()
                return "已暂停手机端收音。"
            }

            override fun stopRecording(): String {
                onStopRecording()
                return "已停止手机端收音并保存已完成片段。"
            }

            override fun setTheme(mode: AppThemeMode): String {
                AppThemeController.setMode(context, mode)
                return "已将手机端外观切换为「${mode.label}」并持久保存。"
            }

            override fun inspectStatus(): String {
                val pairText = if (sync.paired) "已配对电脑" else "未配对电脑"
                val authText = if (!sync.paired) "独立本地模式" else if (PhoneControls.captureAllowed(context)) "已获电脑采集授权" else "等待电脑授权"
                val vadText = if (captureStatus.proactiveEnabled) "已开启" else "未开启"
                val phaseText = when (captureStatus.phase) {
                    CapturePhase.Recording, CapturePhase.AutoRecording, CapturePhase.Quiet -> "正在收音"
                    CapturePhase.Standby -> if (captureStatus.isScheduleSleeping) {
                        memoweave.capture.formatScheduleSleepBadge(captureStatus.scheduleState, captureStatus.nextScheduleTransitionMs)
                    } else {
                        "主动感知监听待机"
                    }
                    CapturePhase.Paused -> "已暂停"
                    CapturePhase.Unavailable -> "暂不可收音"
                    CapturePhase.Interrupted -> "上次收音中断"
                    CapturePhase.Stopped -> "未在收音"
                }
                return "本机当前状态：\n" +
                    "• 电脑连接：$pairText（$authText）\n" +
                    "• 采集状态：$phaseText · 主动感知：$vadText\n" +
                    "• 外观主题：${themeMode.label}\n" +
                    "• 本地音频：手机保存 ${captureStatus.savedOnPhone} 段 / 电脑整理 ${captureStatus.processedOnPrimary} 段\n" +
                    "• 待同步备忘：$pendingDraftCount 条"
            }

            override fun triggerSync(): String {
                return if (sync.paired) {
                    SyncCoordinator.sync(context)
                    "已发起本机录音与备忘同步，正在连接局域网电脑…"
                } else {
                    "尚未配对电脑，请点右上角「收音与连接」完成扫码配对后再同步。"
                }
            }
        }
    }

    fun sendToDesktop(itemId: String, text: String, refDate: String) {
        sending = true
        SyncCoordinator.sendChatMessage(
            context = context,
            sessionId = store.sessionId(),
            message = text,
            referenceDate = refDate,
        ) { result ->
            scope.launch {
                sending = false
                result.fold(
                    onSuccess = { reply ->
                        store.updateItem(itemId) {
                            it.copy(syncState = ChatSyncState.SYNCED_DESKTOP, updatedAtIso = reply.replied_at.utc)
                        }
                        store.addItem(
                            MobileChatItem(
                                id = UUID.randomUUID().toString(),
                                role = ChatItemRole.ASSISTANT,
                                text = reply.reply,
                                referenceDate = refDate,
                                createdAtIso = reply.replied_at.utc,
                                updatedAtIso = reply.replied_at.utc,
                                syncState = ChatSyncState.SYNCED_DESKTOP,
                                provider = reply.provider,
                                actionSummary = reply.action_summary,
                            ),
                        )
                        feedbackBadge = "已同步并收到电脑回复 · ${nowClock()}"
                    },
                    onFailure = {
                        store.updateItem(itemId) { it.copy(syncState = ChatSyncState.PENDING_SYNC) }
                        feedbackBadge = "已保存本机待同步 · ${nowClock()}"
                    },
                )
            }
        }
    }

    fun submitText(raw: String) {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return
        val nowIso = Instant.now().toString()
        val refDate = selectedDate.toString()
        updateComposer("")

        val localReceipt = LocalMobileCommandRouter.tryHandle(trimmed, localActions)
        if (localReceipt != null) {
            store.addItem(
                MobileChatItem(
                    id = UUID.randomUUID().toString(),
                    role = ChatItemRole.USER,
                    text = trimmed,
                    referenceDate = refDate,
                    createdAtIso = nowIso,
                    updatedAtIso = nowIso,
                    syncState = ChatSyncState.LOCAL_ONLY,
                ),
            )
            store.addItem(
                MobileChatItem(
                    id = UUID.randomUUID().toString(),
                    role = ChatItemRole.SYSTEM_RECEIPT,
                    text = localReceipt.reply,
                    referenceDate = refDate,
                    createdAtIso = nowIso,
                    updatedAtIso = nowIso,
                    syncState = ChatSyncState.LOCAL_ONLY,
                    provider = localReceipt.provider,
                    actionSummary = localReceipt.actionSummary,
                ),
            )
            feedbackBadge = "${localReceipt.actionSummary} · ${nowClock()}"
            return
        }

        val itemId = UUID.randomUUID().toString()
        val initialSync = if (sync.paired) ChatSyncState.SENDING else ChatSyncState.PENDING_SYNC
        store.addItem(
            MobileChatItem(
                id = itemId,
                role = ChatItemRole.USER,
                text = trimmed,
                referenceDate = refDate,
                createdAtIso = nowIso,
                updatedAtIso = nowIso,
                syncState = initialSync,
            ),
        )
        if (sync.paired) {
            sendToDesktop(itemId, trimmed, refDate)
        } else {
            feedbackBadge = "已保存 · ${nowClock()}"
        }
    }

    LaunchedEffect(chatState.items.size, imeVisible) {
        if (chatState.items.isNotEmpty()) {
            listState.animateScrollToItem(chatState.items.lastIndex)
        }
    }

    if (onOpenCalendar == null && calendarOpen) {
        CalendarDialog(
            selected = selectedDate,
            today = LocalDate.now(),
            onDay = { onDay(it); calendarOpen = false },
            onDismiss = { calendarOpen = false },
        )
    }

    val starterPrompts = remember(colors.isDark, captureStatus.proactiveEnabled) {
        starterPromptsFor(isDark = colors.isDark, proactiveEnabled = captureStatus.proactiveEnabled)
    }

    Box(modifier = modifier.fillMaxSize().imePadding()) {
        Column(modifier = Modifier.fillMaxSize()) {
            // Compact context & sync strip
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedButton(
                    onClick = {
                        focusManager.clearFocus(force = true)
                        if (onOpenCalendar != null) {
                            onOpenCalendar()
                        } else {
                            calendarOpen = true
                        }
                    },
                    shape = RoundedCornerShape(99.dp),
                    border = BorderStroke(1.dp, colors.border),
                    colors = ButtonDefaults.outlinedButtonColors(
                        containerColor = colors.surface,
                        contentColor = colors.textPrimary,
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                    modifier = Modifier.heightIn(min = 38.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.Calendar,
                        contentDescription = null,
                        tint = colors.brand,
                        modifier = Modifier.size(14.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(
                        "参考日期：$selectedDate ▾",
                        style = MaterialTheme.typography.labelMedium.copy(color = colors.textPrimary),
                    )
                }

                Spacer(Modifier.weight(1f))

                if (sync.paired && pendingDraftCount > 0) {
                    FilledTonalButton(
                        onClick = {
                            if (!syncingDrafts) {
                                syncingDrafts = true
                                SyncCoordinator.syncDrafts(context) { ok, msg ->
                                    scope.launch {
                                        syncingDrafts = false
                                        feedbackBadge = if (ok) "${msg ?: "已同步"} · ${nowClock()}" else msg
                                    }
                                }
                            }
                        },
                        enabled = !syncingDrafts,
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                        modifier = Modifier.height(32.dp),
                        colors = ButtonDefaults.filledTonalButtonColors(
                            containerColor = colors.brandSoft,
                            contentColor = colors.brandDark,
                        ),
                    ) {
                        Text(
                            if (syncingDrafts) "同步中…" else "同步 $pendingDraftCount 条到电脑",
                            style = MaterialTheme.typography.labelSmall,
                        )
                    }
                } else if (chatState.items.isNotEmpty()) {
                    TextButton(
                        onClick = {
                            store.startNewSession()
                            feedbackBadge = "已开启新对话 · ${nowClock()}"
                        },
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                        modifier = Modifier.height(32.dp),
                    ) {
                        Icon(MemoWeaveIcons.Plus, contentDescription = null, tint = colors.textSecondary, modifier = Modifier.size(14.dp))
                        Spacer(Modifier.width(3.dp))
                        Text("新对话", style = MaterialTheme.typography.labelMedium.copy(color = colors.textSecondary))
                    }
                }
            }

            if (!imeVisible && chatState.recentDesktopSessions.isNotEmpty()) {
                RecentDesktopSessionsStrip(
                    sessions = chatState.recentDesktopSessions,
                    onSelectSession = { session ->
                        val prompt = "继续电脑对话「${session.title}」："
                        updateComposer(prompt)
                    },
                    modifier = Modifier.padding(bottom = 6.dp),
                )
            }

            if (chatState.items.isEmpty()) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState()),
                    contentAlignment = if (imeVisible) Alignment.TopCenter else Alignment.Center,
                ) {
                    MobileChatEmptyState(
                        paired = sync.paired,
                        prompts = starterPrompts,
                        onSelectPrompt = { prompt -> submitText(prompt) },
                    )
                }
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    items(chatState.items, key = { it.id }) { item ->
                        MobileChatBubble(
                            item = item,
                            paired = sync.paired,
                            onCopy = { value ->
                                val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                                clipboard?.setPrimaryClip(ClipData.newPlainText("MemoWeave", value))
                                feedbackBadge = "已复制到剪贴板 · ${nowClock()}"
                            },
                            onRetrySync = { target ->
                                store.updateItem(target.id) { it.copy(syncState = ChatSyncState.SENDING) }
                                sendToDesktop(target.id, target.text, target.referenceDate ?: selectedDate.toString())
                            },
                            onDelete = { target ->
                                val removed = store.removeItem(target.id) ?: return@MobileChatBubble
                                scope.launch {
                                    snackbarHostState.currentSnackbarData?.dismiss()
                                    val result = withTimeoutOrNull(5_000L) {
                                        snackbarHostState.showSnackbar(
                                            message = "已删除消息",
                                            actionLabel = "撤销",
                                            duration = SnackbarDuration.Indefinite,
                                        )
                                    }
                                    if (result == SnackbarResult.ActionPerformed) {
                                        store.restoreItem(removed.first, removed.second)
                                        feedbackBadge = "已撤销删除"
                                    } else {
                                        snackbarHostState.currentSnackbarData?.dismiss()
                                    }
                                }
                            },
                        )
                    }
                }
            }

            if (!imeVisible && chatState.items.isNotEmpty() && composerText.isEmpty()) {
                StarterPromptChipRow(
                    prompts = starterPrompts,
                    onSelect = { prompt -> submitText(prompt) },
                    modifier = Modifier.padding(top = 2.dp, bottom = 2.dp),
                )
            }

            MobileChatComposer(
                text = composerText,
                onTextChange = ::updateComposer,
                onSend = { submitText(composerText) },
                onVoiceTap = ::triggerVoiceOrMemo,
                isRecordingVoice = isActivelyRecording,
                sending = sending,
                feedbackBadge = feedbackBadge,
            )
        }

        SnackbarHost(
            hostState = snackbarHostState,
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .padding(horizontal = 16.dp, vertical = 76.dp),
        ) { data ->
            Snackbar(
                snackbarData = data,
                containerColor = if (colors.isDark) colors.surfaceElevated else colors.textPrimary,
                contentColor = if (colors.isDark) colors.textPrimary else colors.surface,
                actionColor = colors.brand,
                shape = RoundedCornerShape(12.dp),
            )
        }
    }
}
