package memoweave.ui.timeline

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.SystemClock
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import memoweave.capture.AudioSensitivityRepository
import memoweave.capture.CaptureState
import memoweave.capture.CaptureStatus
import memoweave.capture.OFFLINE_DRAFT_TAG
import memoweave.capture.OfflineDraftRepository
import memoweave.capture.SpeakerClaimRepository
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCorrelation
import memoweave.capture.VoiceBookmarkRepository
import memoweave.capture.VoiceBookmarkStore
import memoweave.capture.buildOfflineDraftSearchDocument
import memoweave.capture.buildVoiceBookmarkSearchDocument
import memoweave.sync.*
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTimelineItem
import memoweave.syncwire.SyncBody
import memoweave.syncwire.TimelineDay
import memoweave.ui.CompactRecordingBar
import memoweave.ui.LocalSearchDocument
import memoweave.ui.LocalSearchScope
import memoweave.ui.OfflineProjectFilter
import memoweave.ui.OfflineProjectFilterStrip
import memoweave.ui.SyncQueueStatusBanner
import memoweave.ui.TimelineLocalSearchBar
import memoweave.ui.chat.MobileChatRepository
import memoweave.ui.graph.GraphNodeDetailSheet
import memoweave.ui.graph.GraphNodeEditorSheet
import memoweave.ui.graph.SmartArchivePreviewSheet
import memoweave.ui.graph.graphKindBadge
import memoweave.ui.matchLocalSearchDocument
import memoweave.ui.rankGraphNodesForSearch
import memoweave.ui.resolveOfflineSearchEmptyState
import memoweave.ui.resolveSyncQueueSummary
import memoweave.ui.tokenizeLocalSearchQuery
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TimelinePanel(
    context: Context,
    selected: LocalDate,
    onDay: (LocalDate) -> Unit,
    modifier: Modifier = Modifier,
    today: LocalDate = LocalDate.now(ZoneId.systemDefault()),
    captureStatus: CaptureStatus = CaptureState.state.value,
    startLabel: String = "开始收音",
    startEnabled: Boolean = captureStatus.cacheReady,
    onStart: () -> Unit = {},
    onPause: () -> Unit = {},
    onStop: () -> Unit = {},
    onToggleProactive: ((Boolean) -> Unit)? = null,
    onSnoozeToday: (() -> Unit)? = null,
    onResumeSnooze: (() -> Unit)? = null,
    scrollToTopTick: Int = 0,
) {
    val zone = remember { ZoneId.systemDefault() }
    val colors = MemoWeaveTheme.colors
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    val snackbarHostState = remember { SnackbarHostState() }

    val kbStore = remember(context) { MobileKbRepository.get(context) }
    val kbState by kbStore.state.collectAsState()
    val lastKbMutationError by kbStore.lastMutationError.collectAsState()
    val chatStore = remember(context) { MobileChatRepository.get(context) }
    val pendingChatDrafts by chatStore.pendingCount.collectAsState()
    val speakerClaimStore = remember(context) { SpeakerClaimRepository.get(context) }
    val speakerClaimState by speakerClaimStore.state.collectAsState()
    val offlineDraftStore = remember(context) { OfflineDraftRepository.get(context) }
    val offlineDraftState by offlineDraftStore.state.collectAsState()
    val sensitivityStore = remember(context) { AudioSensitivityRepository.get(context) }
    val sensitivityPreset by sensitivityStore.state.collectAsState()
    val voiceBookmarkStore = remember(context) { VoiceBookmarkRepository.get(context) }
    val allBookmarks by voiceBookmarkStore.state.collectAsState()
    val mobileWorkStore = remember(context) { MobileWorkStore(context.applicationContext) }
    val timelineStore = remember(context) { PhoneTimelineStore(context.applicationContext) }
    val day = remember(selected, zone) { TimelineDay(date = selected.toString(), timezone = zone.id) }
    val mobileWorkChanges by MobileWorkStore.changes.collectAsState()
    val timelineChanges by PhoneTimelineStore.changes.collectAsState()
    val sync by PhoneSyncView.state.collectAsState()
    val capture by CaptureState.state.collectAsState()

    var calendarOpen by remember { mutableStateOf(false) }
    var localRefreshTick by remember { mutableIntStateOf(0) }
    var userPullRefreshing by remember { mutableStateOf(false) }
    var toolbarRefreshing by remember { mutableStateOf(false) }
    var curating by remember { mutableStateOf(false) }
    var searchExpanded by remember { mutableStateOf(false) }
    var searchQuery by remember { mutableStateOf("") }
    var searchScope by remember { mutableStateOf(LocalSearchScope.ALL) }
    var activeFilter by remember { mutableStateOf(TimelineFilter.ALL) }
    var selectedProjectKey by remember { mutableStateOf<String?>(null) }
    var openTodosFocusMode by remember { mutableStateOf(false) }
    var openTodosIncludeCompleted by remember { mutableStateOf(false) }
    var activeGraphDetailNode by remember { mutableStateOf<MobileKbNode?>(null) }
    var editingGraphNode by remember { mutableStateOf<MobileKbNode?>(null) }
    var rows by remember { mutableStateOf(emptyList<LocalTimelineRow>()) }
    var recordedDates by remember { mutableStateOf<Set<LocalDate>>(emptySet()) }
    var desktopEventDates by remember { mutableStateOf<Set<LocalDate>>(emptySet()) }
    var cachedDesktopSnapshots by remember { mutableStateOf<List<LocalTimelineSnapshot>>(emptyList()) }
    var loadedDay by remember { mutableStateOf<LocalDate?>(null) }
    var page by remember { mutableStateOf<LocalTimelinePage?>(null) }
    var requestedOffset by remember { mutableIntStateOf(0) }
    var reader by remember { mutableStateOf<LocalTimelineReader?>(null) }
    var localBusy by remember { mutableStateOf(false) }
    var mobileWork by remember { mutableStateOf<SyncBody.MobileWorkSnapshot?>(null) }
    var timeline by remember { mutableStateOf<LocalTimelineSnapshot?>(null) }
    var desktopTaskOverrides by remember { mutableStateOf<Map<String, Boolean>>(emptyMap()) }
    var detailTarget by remember { mutableStateOf<TimelineDetailTarget?>(null) }
    var activeVoiceBookmark by remember { mutableStateOf<VoiceBookmark?>(null) }
    var editorOpen by remember { mutableStateOf(false) }
    var editingItem by remember { mutableStateOf<MobileTimelineItem?>(null) }
    var prefillTitle by remember { mutableStateOf("") }
    var prefillBody by remember { mutableStateOf("") }
    var prefillEntryType by remember { mutableStateOf<String?>(null) }
    var smartArchiveOpen by remember { mutableStateOf(false) }
    var smartArchiveLoading by remember { mutableStateOf(false) }
    var smartArchiveApplying by remember { mutableStateOf(false) }
    var smartArchiveOffline by remember { mutableStateOf(false) }
    var smartArchiveCandidates by remember { mutableStateOf<List<SmartArchiveCandidate>>(emptyList()) }

    val scrolled by remember {
        derivedStateOf { listState.firstVisibleItemIndex > 0 || listState.firstVisibleItemScrollOffset > 8 }
    }

    LaunchedEffect(scrollToTopTick) {
        if (scrollToTopTick > 0) {
            listState.animateScrollToItem(0)
        }
    }

    LaunchedEffect(calendarOpen, editorOpen, detailTarget, activeVoiceBookmark, smartArchiveOpen, activeGraphDetailNode, editingGraphNode) {
        if (calendarOpen || editorOpen || detailTarget != null || activeVoiceBookmark != null || smartArchiveOpen || activeGraphDetailNode != null || editingGraphNode != null) {
            userPullRefreshing = false
        }
    }

    fun showToast(msg: String) {
        scope.launch {
            snackbarHostState.currentSnackbarData?.dismiss()
            snackbarHostState.showSnackbar(message = msg, duration = SnackbarDuration.Short)
        }
    }

    fun shareFormattedPayload(payload: FormattedSharePayload) {
        if (!launchAndroidShareSheet(context, payload)) {
            val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            cb?.setPrimaryClip(ClipData.newPlainText(payload.subject, payload.text))
            showToast("未能打开系统分享，已复制到剪贴板")
        }
    }

    fun triggerUnifiedRefresh(silent: Boolean = false, fromPullGesture: Boolean = false) {
        localRefreshTick++
        if (!sync.paired) {
            userPullRefreshing = false
            toolbarRefreshing = false
            return
        }
        if (fromPullGesture) userPullRefreshing = true
        if (!silent) toolbarRefreshing = true
        scope.launch {
            try {
                val result = CompletableDeferred<Pair<Boolean, String?>>()
                SyncCoordinator.syncAllWithDesktop(context, day, silent = silent) { ok, msg ->
                    result.complete(ok to msg)
                }
                val outcome = withTimeoutOrNull(15_000L) { result.await() }
                if (outcome != null && !silent && !outcome.first && !outcome.second.isNullOrBlank()) {
                    showToast(outcome.second!!)
                }
            } finally {
                userPullRefreshing = false
                toolbarRefreshing = false
            }
        }
    }

    fun openSmartArchivePreview() {
        smartArchiveOpen = true
        smartArchiveApplying = false
        if (!sync.paired) {
            smartArchiveLoading = false
            smartArchiveOffline = true
            smartArchiveCandidates = kbStore.suggestLocalSmartArchive()
            return
        }
        smartArchiveLoading = true
        smartArchiveOffline = false
        smartArchiveCandidates = emptyList()
        SyncCoordinator.mutateKbDetailed(context, null, "suggest_smart_archive", "{}") { ok, itemId, _, networkErr ->
            scope.launch {
                smartArchiveLoading = false
                if (ok && !networkErr) {
                    smartArchiveOffline = false
                    smartArchiveCandidates = MobileKbPayloadJson.parseSmartArchiveCandidates(itemId)
                } else {
                    smartArchiveOffline = true
                    smartArchiveCandidates = kbStore.suggestLocalSmartArchive()
                }
            }
        }
    }

    fun applySmartArchiveSelection(chosen: List<SmartArchiveCandidate>) {
        if (chosen.isEmpty()) return
        if (!sync.paired || smartArchiveOffline) {
            chosen.forEach { kbStore.setArchived(it.kind, it.id, true) }
            smartArchiveOpen = false
            showToast("已归档 ${chosen.size} 项（连上电脑后自动同步）")
            return
        }
        smartArchiveApplying = true
        val payload = MobileKbPayloadJson.applySmartArchive(chosen)
        SyncCoordinator.mutateKbDetailed(context, null, "apply_smart_archive", payload) { ok, _, summary, networkErr ->
            scope.launch {
                if (ok) {
                    smartArchiveApplying = false
                    smartArchiveOpen = false
                    showToast(summary)
                } else if (!networkErr) {
                    val fallback = MobileKbPayloadJson.archiveTargets(chosen.map { ArchiveTargetPayload(it.kind, it.id) }, "智能归档", "用户确认智能归档")
                    SyncCoordinator.mutateKbDetailed(context, null, "archive_items", fallback) { ok2, _, summary2, _ ->
                        scope.launch {
                            smartArchiveApplying = false
                            smartArchiveOpen = false
                            showToast(if (ok2) summary2 else summary)
                        }
                    }
                } else {
                    chosen.forEach { kbStore.setArchived(it.kind, it.id, true) }
                    smartArchiveApplying = false
                    smartArchiveOpen = false
                    showToast("已在本机归档 ${chosen.size} 项，连上电脑后将自动同步")
                }
            }
        }
    }

    // Auto-hydrate whenever date changes or pairing completes (zero manual refresh buttons!)
    LaunchedEffect(selected, sync.paired) {
        if (sync.paired) {
            SyncCoordinator.refreshCompanionAll(context, day, silent = true)
        }
    }

    LaunchedEffect(mobileWorkChanges, sync.paired) {
        mobileWork = withContext(Dispatchers.IO) {
            runCatching {
                val host = NativeSyncClient(context.applicationContext).paired()
                mobileWorkStore.load(host)
            }.getOrNull()
        }
    }
    LaunchedEffect(day, timelineChanges, sync.paired) {
        val (result, cachedDates, allCached) = withContext(Dispatchers.IO) {
            val snap = runCatching { timelineStore.load(day) }.getOrNull()
            val dates = runCatching { timelineStore.activeDates() }.getOrDefault(emptySet())
            val all = runCatching { timelineStore.loadAllCached() }.getOrDefault(emptyList())
            Triple(snap, dates, all)
        }
        timeline = result
        desktopEventDates = cachedDates
        cachedDesktopSnapshots = allCached
        result?.expiresAtElapsedMs?.let { expiry ->
            delay((expiry - SystemClock.elapsedRealtime()).coerceAtLeast(0))
            timeline = null
        }
    }
    LaunchedEffect(
        selected,
        localRefreshTick,
        capture.savedOnPhone,
        capture.storedOnPrimary,
        capture.processedOnPrimary,
        capture.receiptRevision,
    ) {
        if (loadedDay != selected) {
            localBusy = true
            rows = emptyList()
            page = null
            reader = null
        }
        requestedOffset = 0
        try {
            val res = withContext(Dispatchers.IO) {
                val r = LocalTimelineReader(context.applicationContext)
                Triple(r, r.page(selected, zone), r.recordedDates(zone))
            }
            reader = res.first
            rows = res.second.rows
            page = res.second
            recordedDates = res.third
            loadedDay = selected
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
        } finally {
            localBusy = false
        }
    }
    LaunchedEffect(requestedOffset) {
        if (requestedOffset > 0 && reader != null) {
            localBusy = true
            try {
                val next = withContext(Dispatchers.IO) { reader!!.page(selected, zone, requestedOffset) }
                rows = (rows + next.rows).distinctBy { it.source }.sortedByDescending { it.occurred }
                page = next
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
            } finally {
                localBusy = false
            }
        }
    }

    val allActiveDates = remember(recordedDates, kbState.activeDates, kbState.timelineEntries, desktopEventDates, timeline, offlineDraftState, allBookmarks) {
        val currentSnapDate = timeline?.snapshot
            ?.takeIf { it.events.isNotEmpty() }
            ?.let { runCatching { LocalDate.parse(it.day.date) }.getOrNull() }
        val draftDates = offlineDraftState.drafts.values
            .mapNotNull { runCatching { LocalDate.parse(it.occurredDate) }.getOrNull() }
            .toSet()
        val bookmarkDates = allBookmarks
            .mapNotNull { runCatching { LocalDate.parse(VoiceBookmarkStore.dayKeyOf(it.createdMs, zone)) }.getOrNull() }
            .toSet()
        recordedDates + kbStore.activeLocalDates() + desktopEventDates + draftDates + bookmarkDates + setOfNotNull(currentSnapDate)
    }
    val latestActiveDate = remember(allActiveDates, selected) {
        allActiveDates.filter { it != selected }.maxOrNull()
    }

    if (smartArchiveOpen) {
        SmartArchivePreviewSheet(
            loading = smartArchiveLoading,
            applying = smartArchiveApplying,
            candidates = smartArchiveCandidates,
            offlineFallback = smartArchiveOffline,
            onConfirmArchive = ::applySmartArchiveSelection,
            onDismiss = { smartArchiveOpen = false },
        )
    }

    if (calendarOpen) {
        CalendarDialog(
            selected = selected,
            today = today,
            recordedDates = allActiveDates,
            onDay = { onDay(it); calendarOpen = false },
            onDismiss = { calendarOpen = false },
        )
    }

    if (editorOpen) {
        TimelineEntryEditorSheet(
            initialDate = selected,
            editing = editingItem,
            prefillTitle = prefillTitle,
            prefillBody = prefillBody,
            prefillEntryType = prefillEntryType,
            paired = sync.paired,
            draftStore = QuickCaptureDraftRepository.get(context),
            onSave = { title, body, entryType, dateStr, tags ->
                val targetEdit = editingItem
                editorOpen = false
                editingItem = null
                prefillTitle = ""
                prefillBody = ""
                prefillEntryType = null
                if (targetEdit == null) {
                    val (_, mutation) = kbStore.createTimelineEntry(title, body, entryType, dateStr, tags = tags)
                    runCatching { LocalDate.parse(dateStr) }.getOrNull()?.let { if (it != selected) onDay(it) }
                    SyncCoordinator.mutateKb(context, mutation.id, mutation.op, mutation.payloadJson) { _, msg ->
                        scope.launch { showToast(msg) }
                    }
                } else {
                    val mutation = kbStore.updateTimelineEntry(targetEdit.id, title, body, entryType, dateStr, tags)
                    SyncCoordinator.mutateKb(context, mutation.id, mutation.op, mutation.payloadJson) { _, msg ->
                        scope.launch { showToast(msg) }
                    }
                }
            },
            onDismiss = { editorOpen = false; editingItem = null; prefillTitle = ""; prefillBody = ""; prefillEntryType = null },
        )
    }

    activeGraphDetailNode?.let { detailNode ->
        val freshNode = kbState.nodes.firstOrNull { it.id == detailNode.id } ?: detailNode
        GraphNodeDetailSheet(
            node = freshNode,
            allNodes = kbState.nodes,
            allEdges = kbState.edges,
            timelineEntries = kbState.timelineEntries,
            onJumpToNode = { next -> activeGraphDetailNode = next },
            onEdit = { n ->
                activeGraphDetailNode = null
                editingGraphNode = n
            },
            onToggleArchive = { n, arch ->
                val m = kbStore.setArchived("node", n.id, arch)
                SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                    scope.launch { showToast(msg) }
                }
            },
            onDelete = { n ->
                val backup = kbStore.deleteNode(n.id) ?: return@GraphNodeDetailSheet
                backup.queuedMutationId?.let { mid ->
                    SyncCoordinator.mutateKb(context, mid, "delete_node", MobileKbPayloadJson.deleteNode(n.id))
                }
                showToast("已删除节点「${n.label}」")
            },
            onDismiss = { activeGraphDetailNode = null },
            onOpenTimelineEntry = { entry ->
                activeGraphDetailNode = null
                detailTarget = TimelineDetailTarget.KbEntry(entry)
            },
        )
    }

    editingGraphNode?.let { targetNode ->
        GraphNodeEditorSheet(
            editing = targetNode,
            paired = sync.paired,
            onSave = { kind, title, summary, tags, aliases, role ->
                editingGraphNode = null
                val m = kbStore.updateNode(targetNode.id, kind, title, summary, tags, aliases, role)
                SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                    scope.launch { showToast(msg) }
                }
            },
            onDismiss = { editingGraphNode = null },
        )
    }

    detailTarget?.let { target ->
        TimelineDetailSheet(
            target = target,
            onEditKb = { item -> editingItem = item; prefillTitle = ""; prefillBody = ""; editorOpen = true },
            onToggleTodoKb = { item, done ->
                val m = kbStore.toggleTodo(item.id, done)
                SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                    scope.launch { showToast(msg) }
                }
            },
            onToggleArchiveKb = { item, archived ->
                val m = kbStore.setArchived("timeline", item.id, archived)
                SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                    scope.launch { showToast(msg) }
                }
            },
            onDeleteKb = { item ->
                val backup = kbStore.deleteTimelineEntry(item.id) ?: return@TimelineDetailSheet
                scope.launch {
                    snackbarHostState.currentSnackbarData?.dismiss()
                    val res = withTimeoutOrNull(5_000L) {
                        snackbarHostState.showSnackbar("已删除记录「${item.title}」", actionLabel = "撤销", duration = SnackbarDuration.Indefinite)
                    }
                    if (res == SnackbarResult.ActionPerformed) {
                        kbStore.restoreTimelineEntry(backup)
                    } else {
                        snackbarHostState.currentSnackbarData?.dismiss()
                        backup.queuedMutationId?.let { mid ->
                            SyncCoordinator.mutateKb(context, mid, "delete_timeline_entry", MobileKbPayloadJson.deleteTimeline(item.id))
                        }
                    }
                }
            },
            onToggleDesktopTask = { task ->
                val currentDone = desktopTaskOverrides[task.id] ?: (task.state == "completed" || task.state == "done")
                val nextDone = !currentDone
                desktopTaskOverrides = desktopTaskOverrides + (task.id to nextDone)
                val matchedKb = kbState.timelineEntries.firstOrNull { it.id == task.id || it.title == task.title }
                if (matchedKb != null) {
                    val m = kbStore.toggleTodo(matchedKb.id, nextDone)
                    SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg -> scope.launch { showToast(msg) } }
                } else {
                    val (_, m) = kbStore.createTimelineEntry(
                        title = parseTaskHeadline(task.title).headline,
                        body = task.title,
                        entryType = "todo",
                        occurredDate = selected.toString(),
                    )
                    if (nextDone) kbStore.toggleTodo(m.localItemId!!, true)
                    SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson)
                    showToast(if (nextDone) "已标记为已完成" else "已恢复为待处理")
                }
            },
            onCopyText = { text ->
                val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                cb?.setPrimaryClip(ClipData.newPlainText("MemoWeave", text))
                showToast("已复制到剪贴板")
            },
            onAddFollowupNote = { title, body ->
                editingItem = null; prefillTitle = title; prefillBody = body; prefillEntryType = "note"; editorOpen = true
            },
            onConvertToTodo = { title, body ->
                editingItem = null; prefillTitle = title; prefillBody = body; prefillEntryType = "todo"; editorOpen = true
            },
            onSharePayload = ::shareFormattedPayload,
            onDismiss = { detailTarget = null },
            speakerClaims = speakerClaimState.claims,
            onClaimSpeaker = { sourceId, personName, enrollVoiceprint ->
                SyncCoordinator.submitSpeakerClaim(
                    context = context,
                    sourceId = sourceId,
                    personName = personName,
                    enrollVoiceprint = enrollVoiceprint,
                ) { _, msg ->
                    scope.launch { showToast(msg) }
                }
            },
            allNodes = kbState.nodes,
            onSelectGraphNode = { node ->
                detailTarget = null
                activeGraphDetailNode = node
            },
        )
    }

    activeVoiceBookmark?.let { selectedBm ->
        val freshBm = allBookmarks.firstOrNull { it.id == selectedBm.id } ?: selectedBm
        val bookmarkDate = remember(freshBm.createdMs, zone) {
            Instant.ofEpochMilli(freshBm.createdMs).atZone(zone).toLocalDate()
        }
        var crossDateRows by remember(freshBm.id, bookmarkDate) {
            mutableStateOf<List<LocalTimelineRow>>(emptyList())
        }
        LaunchedEffect(freshBm.id, bookmarkDate, selected) {
            crossDateRows = if (bookmarkDate == selected) {
                emptyList()
            } else {
                withContext(Dispatchers.IO) {
                    runCatching { LocalTimelineReader(context.applicationContext).page(bookmarkDate, zone).rows }
                        .getOrDefault(emptyList())
                }
            }
        }
        val candidateAudioRows = if (bookmarkDate == selected) rows else crossDateRows
        val correlatedMoment = remember(freshBm, candidateAudioRows, offlineDraftState.drafts, kbState.timelineEntries, zone) {
            VoiceBookmarkCorrelation.correlateToMoment(
                bookmark = freshBm,
                localAudioRows = candidateAudioRows,
                offlineDrafts = offlineDraftState.drafts,
                timelineEntries = kbState.timelineEntries,
                zone = zone,
            )
        }
        VoiceBookmarkDetailSheet(
            bookmark = freshBm,
            zone = zone,
            correlatedMoment = correlatedMoment,
            onSave = { category, label, note ->
                val targetId = freshBm.id
                activeVoiceBookmark = null
                scope.launch {
                    val saved = withContext(Dispatchers.IO) {
                        VoiceBookmarkRepository.updateAndRefreshPending(
                            context = context,
                            id = targetId,
                            category = category,
                            label = label,
                            note = note,
                        )
                    }
                    if (saved != null) {
                        showToast("已更新语音重点标记")
                    }
                }
            },
            onJumpToTranscript = { item ->
                activeVoiceBookmark = null
                detailTarget = TimelineDetailTarget.KbEntry(item)
            },
            onJumpToLocalAudio = { row ->
                activeVoiceBookmark = null
                val sid = "${row.source.device_id}:${row.source.stream_id}:${row.source.sequence}"
                val timeLabel = row.occurred?.atZone(zone)?.format(DateTimeFormatter.ofPattern("HH:mm:ss")) ?: "时间待核对"
                val dur = formatSegmentDuration(row.durationMs)
                val statusLabel = when {
                    row.processed -> "电脑已整理"
                    row.onComputer -> "电脑已保存"
                    row.isForeign -> "原电脑录音"
                    else -> "待同步电脑"
                }
                val draft = offlineDraftState.draftFor(row.localId) ?: offlineDraftState.draftFor(sid)
                detailTarget = TimelineDetailTarget.LocalAudio(
                    sourceId = sid,
                    timeLabel = timeLabel,
                    durationText = dur,
                    statusLabel = statusLabel,
                    onPhone = row.onPhone,
                    offlineDraftText = draft?.draftText,
                )
            },
            onConvertToTodo = { title, body ->
                activeVoiceBookmark = null
                editingItem = null
                prefillTitle = title
                prefillBody = body
                prefillEntryType = "todo"
                editorOpen = true
            },
            onConvertToNote = { title, body ->
                activeVoiceBookmark = null
                editingItem = null
                prefillTitle = title
                prefillBody = body
                prefillEntryType = "note"
                editorOpen = true
            },
            onDelete = {
                val targetId = freshBm.id
                activeVoiceBookmark = null
                scope.launch {
                    val deleted = withContext(Dispatchers.IO) { voiceBookmarkStore.delete(targetId) }
                    if (deleted) {
                        showToast("已删除重点标记")
                    }
                }
            },
            onSharePayload = ::shareFormattedPayload,
            onDismiss = { activeVoiceBookmark = null },
        )
    }

    val searchTokens = remember(searchQuery) { tokenizeLocalSearchQuery(searchQuery) }
    val searching = searchTokens.isNotEmpty()
    val effectiveScope = if (searchExpanded || searching) searchScope else LocalSearchScope.ALL
    val dateKey = selected.toString()
    val topProjects = remember(kbState.timelineEntries, kbState.nodes) {
        OfflineProjectFilter.extractTopSyncedProjects(kbState.timelineEntries, kbState.nodes)
    }
    val activeProject = remember(topProjects, selectedProjectKey) {
        topProjects.firstOrNull { it.key == selectedProjectKey }
    }
    val openTodoFocusState = remember(kbState.timelineEntries, today) {
        resolveOpenTodoFocusView(kbState.timelineEntries, today.toString())
    }
    val dayKbMatched = remember(
        kbState.timelineEntries,
        dateKey,
        activeFilter,
        activeProject,
        openTodosFocusMode,
        openTodosIncludeCompleted,
        searchQuery,
        effectiveScope,
        speakerClaimState,
    ) {
        val deduped = dedupeMobileMemoTimelineEntries(
            kbState.timelineEntries.filter { entry ->
                val matchesScope = when {
                    openTodosFocusMode && activeFilter == TimelineFilter.TODO && !searching -> {
                        !entry.archived &&
                            entry.entry_type == "todo" &&
                            (openTodosIncludeCompleted || (entry.todo_status != "done" && entry.todo_status != "completed"))
                    }
                    else -> {
                        (searching || activeProject != null || activeFilter == TimelineFilter.ARCHIVED || entry.occurred_date == dateKey) &&
                            entry.matchesFilter(activeFilter, "") &&
                            OfflineProjectFilter.itemMatchesProject(entry, activeProject)
                    }
                }
                matchesScope
            },
        )
        val matched = deduped.mapNotNull { entry ->
            val isVoice = isVoiceTimelineItem(entry)
            val resolvedSpeaker = resolveSpeakerDisplay(speakerClaimState.claimFor(entry.id), extractSpeakerTrackMeta(entry))?.label
            val doc = LocalSearchDocument(
                id = entry.id,
                title = entry.title,
                summary = entry.project_label.orEmpty(),
                transcriptExcerpt = entry.body,
                speakerLabel = resolvedSpeaker,
                sourceLabel = "${sourceTypeLabel(entry.source_type)} ${timelineEntryBadgeLabel(entry)}",
                tags = visibleTimelineTags(entry.tags),
                isVoice = isVoice,
                isDocument = !isVoice,
            )
            val m = matchLocalSearchDocument(doc, searchQuery, effectiveScope)
            if (m.matched) entry to m else null
        }
        if (searching) {
            matched.sortedWith(
                compareByDescending<Pair<MobileTimelineItem, memoweave.ui.LocalSearchMatch>> { it.second.score }
                    .thenByDescending { it.first.occurred_date }
                    .thenByDescending { it.first.occurred_time },
            )
        } else if ((openTodosFocusMode && activeFilter == TimelineFilter.TODO) || activeProject != null) {
            matched.sortedWith(
                compareByDescending<Pair<MobileTimelineItem, memoweave.ui.LocalSearchMatch>> { it.first.occurred_date }
                    .thenByDescending { it.first.occurred_time },
            )
        } else {
            matched
        }
    }
    val matchedGraphNodes = remember(kbState.nodes, searchQuery, searching) {
        if (!searching) emptyList()
        else rankGraphNodesForSearch(kbState.nodes, kindFilter = "all", showArchived = false, query = searchQuery).take(8)
    }
    val dayKbEntries = remember(dayKbMatched) { dayKbMatched.map { it.first } }
    val archivedTimelineCount = remember(kbState.timelineEntries) { kbState.timelineEntries.count { it.archived } }
    val desktopEventsMatched = remember(timeline, cachedDesktopSnapshots, day, activeFilter, activeProject, searchQuery, effectiveScope, dayKbEntries) {
        if (activeProject != null || activeFilter == TimelineFilter.ARCHIVED || activeFilter == TimelineFilter.AUDIO || activeFilter == TimelineFilter.TODO || activeFilter == TimelineFilter.MANUAL) {
            emptyList()
        } else {
            val rawEvents = if (searching) {
                cachedDesktopSnapshots.flatMap { it.snapshot.events }.distinctBy { it.id }
            } else {
                timeline?.snapshot?.takeIf { it.day == day }?.events.orEmpty()
            }
            rawEvents.mapNotNull { ev ->
                if (isDuplicateDesktopEvent(ev, dayKbEntries)) return@mapNotNull null
                val title = ev.stage.zhTitle()
                val doc = LocalSearchDocument(
                    id = ev.id,
                    title = title,
                    summary = ev.summary.orEmpty(),
                    sourceLabel = "电脑事件",
                    isVoice = false,
                    isDocument = true,
                )
                val m = matchLocalSearchDocument(doc, searchQuery, effectiveScope)
                if (m.matched) ev to m else null
            }
        }
    }
    val desktopTasks = remember(mobileWork, activeFilter, activeProject, openTodosFocusMode, openTodosIncludeCompleted, desktopTaskOverrides, searchQuery, effectiveScope) {
        if (activeFilter != TimelineFilter.ALL && activeFilter != TimelineFilter.TODO && activeFilter != TimelineFilter.DESKTOP) {
            emptyList()
        } else {
            mobileWork?.takeIf { it.owner_ready }?.tasks.orEmpty().filter { t ->
                if (!OfflineProjectFilter.textMatchesProject(t.title, activeProject)) {
                    return@filter false
                }
                if (openTodosFocusMode && activeFilter == TimelineFilter.TODO && !openTodosIncludeCompleted && !searching) {
                    val isDone = desktopTaskOverrides[t.id] ?: (t.state == "completed" || t.state == "done")
                    if (isDone) return@filter false
                }
                val doc = LocalSearchDocument(
                    id = t.id,
                    title = t.title,
                    summary = t.due_display.orEmpty(),
                    sourceLabel = "电脑待办",
                    isVoice = false,
                    isDocument = true,
                )
                matchLocalSearchDocument(doc, searchQuery, effectiveScope).matched
            }
        }
    }
    val visibleAudioMatched = remember(rows, loadedDay, selected, activeFilter, activeProject, searchQuery, effectiveScope, speakerClaimState, offlineDraftState) {
        if (activeProject != null || (activeFilter != TimelineFilter.ALL && activeFilter != TimelineFilter.AUDIO)) {
            emptyList()
        } else {
            rows.mapNotNull { row ->
                if (loadedDay != selected || !PhoneControls.allowsSource(context, row.source)) return@mapNotNull null
                val sid = "${row.source.device_id}:${row.source.stream_id}:${row.source.sequence}"
                val claim = speakerClaimState.claimFor(sid)
                val draft = offlineDraftState.draftFor(row.localId) ?: offlineDraftState.draftFor(sid)
                val doc = LocalSearchDocument(
                    id = sid,
                    title = "语音录音片段",
                    summary = draft?.badge.orEmpty(),
                    transcriptExcerpt = draft?.draftText.orEmpty(),
                    speakerLabel = claim?.personName,
                    sourceLabel = if (draft != null) "本机加密录音 手机语音 手机草稿" else "本机加密录音 手机语音",
                    tags = if (draft != null) listOf("语音", "录音", OFFLINE_DRAFT_TAG, draft.badge) else listOf("语音", "录音"),
                    isVoice = true,
                    isDocument = false,
                )
                val m = matchLocalSearchDocument(doc, searchQuery, effectiveScope)
                if (m.matched) Triple(row, draft, m) else null
            }
        }
    }
    val attachedDraftClipIds = remember(visibleAudioMatched) {
        visibleAudioMatched.mapNotNull { it.second?.clipId }.toSet()
    }
    val standaloneDraftsMatched = remember(offlineDraftState, dateKey, searching, activeFilter, activeProject, searchQuery, effectiveScope, attachedDraftClipIds) {
        if (activeFilter != TimelineFilter.ALL && activeFilter != TimelineFilter.AUDIO) {
            emptyList()
        } else {
            offlineDraftState.drafts.values
                .asSequence()
                .filter { it.clipId !in attachedDraftClipIds }
                .filter { searching || activeProject != null || it.occurredDate == dateKey }
                .filter { draft -> OfflineProjectFilter.textMatchesProject(draft.draftText, activeProject) }
                .sortedByDescending { it.updatedAtMs }
                .mapNotNull { draft ->
                    val m = matchLocalSearchDocument(buildOfflineDraftSearchDocument(draft), searchQuery, effectiveScope)
                    if (m.matched) draft to m else null
                }
                .toList()
        }
    }
    val visibleBookmarksMatched = remember(allBookmarks, dateKey, searching, activeFilter, activeProject, searchQuery, effectiveScope) {
        if (activeFilter != TimelineFilter.ALL && activeFilter != TimelineFilter.AUDIO) {
            emptyList()
        } else {
            allBookmarks
                .asSequence()
                .filter { searching || activeProject != null || VoiceBookmarkStore.dayKeyOf(it.createdMs, zone) == dateKey }
                .filter { bookmark ->
                    if (activeProject != null &&
                        !OfflineProjectFilter.textMatchesProject(bookmark.label, activeProject) &&
                        !OfflineProjectFilter.textMatchesProject(bookmark.note, activeProject)
                    ) {
                        return@filter false
                    }
                    matchLocalSearchDocument(
                        buildVoiceBookmarkSearchDocument(bookmark),
                        searchQuery,
                        effectiveScope,
                    ).matched
                }
                .toList()
        }
    }
    val totalMatchedCount = dayKbMatched.size + desktopTasks.size + desktopEventsMatched.size + visibleAudioMatched.size + standaloneDraftsMatched.size + visibleBookmarksMatched.size + matchedGraphNodes.size
    val syncQueueSummary = remember(
        kbState.pendingMutations,
        capture.pendingAudioUploads,
        pendingChatDrafts,
        sync.paired,
        sync.busy,
        sync.lastSyncFailed,
        sync.lastSyncClock,
        lastKbMutationError,
    ) {
        val powerDecision = runCatching {
            SyncPowerAndNetworkPolicy.evaluateAutoSync(SyncPowerAndNetworkPolicy.inspect(context))
        }.getOrNull()
        resolveSyncQueueSummary(
            pendingMutations = kbState.pendingMutations,
            pendingAudioUploads = capture.pendingAudioUploads,
            pendingChatDrafts = pendingChatDrafts,
            paired = sync.paired,
            syncBusy = sync.busy,
            lastSyncFailed = sync.lastSyncFailed,
            lastSyncClock = sync.lastSyncClock,
            lastMutationError = lastKbMutationError,
            powerDecision = powerDecision,
        )
    }

    val dailyPulseSummary = remember(
        kbState,
        today,
        capture.pendingAudioUploads,
        pendingChatDrafts,
        sync.paired,
    ) {
        computeDailyPulseSummary(
            kbState = kbState,
            todayDate = today.toString(),
            pendingAudioUploads = capture.pendingAudioUploads,
            pendingChatDrafts = pendingChatDrafts,
            paired = sync.paired,
        )
    }

    val onSmartCurateAction: () -> Unit = {
        if (!sync.paired) {
            showToast("连接电脑后可一键汇总当日记录并提炼要点")
        } else {
            curating = true
            SyncCoordinator.mutateKb(context, null, "smart_curate_timeline", MobileKbPayloadJson.curateTimeline(dateKey)) { _, msg ->
                scope.launch { curating = false; showToast(msg) }
            }
        }
    }

    Box(modifier = modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            TimelineDateBar(
                selected = selected,
                today = today,
                scrolled = scrolled,
                syncing = toolbarRefreshing || localBusy,
                onPrevDay = { onDay(selected.minusDays(1)) },
                onNextDay = { if (selected.isBefore(today)) onDay(selected.plusDays(1)) },
                onOpenCalendar = { calendarOpen = true },
                onToday = { onDay(today) },
                onRefresh = { triggerUnifiedRefresh(silent = false, fromPullGesture = false) },
                searchActive = searchExpanded || searchQuery.isNotEmpty(),
                onToggleSearch = {
                    if (searchExpanded) {
                        searchQuery = ""
                        searchExpanded = false
                    } else {
                        searchExpanded = true
                    }
                },
                paired = sync.paired,
                curating = curating,
                onSmartCurate = onSmartCurateAction,
                onSmartArchive = ::openSmartArchivePreview,
            )

            AnimatedVisibility(visible = searchExpanded || searchQuery.isNotEmpty()) {
                TimelineLocalSearchBar(
                    query = searchQuery,
                    onQueryChange = { searchQuery = it },
                    scope = searchScope,
                    onScopeChange = { searchScope = it },
                    resultCount = totalMatchedCount,
                    showScopeChips = true,
                    onDismissSearch = {
                        searchQuery = ""
                        searchScope = LocalSearchScope.ALL
                        searchExpanded = false
                    },
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                )
            }

            PullToRefreshBox(
                isRefreshing = userPullRefreshing,
                onRefresh = { triggerUnifiedRefresh(silent = false, fromPullGesture = true) },
                modifier = Modifier.fillMaxWidth().weight(1f),
            ) {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 84.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    item(key = "compact-recording") {
                        CompactRecordingBar(
                            status = captureStatus,
                            startLabel = startLabel,
                            startEnabled = startEnabled,
                            onStart = onStart,
                            onPause = onPause,
                            onStop = onStop,
                            onToggleProactive = onToggleProactive,
                            onSnoozeToday = onSnoozeToday,
                            onResumeSnooze = onResumeSnooze,
                            sensitivityPreset = sensitivityPreset,
                            onSelectSensitivity = { sensitivityStore.setPreset(it) },
                            recentBookmarks = allBookmarks.take(5),
                            onAddBookmark = { cat, offsetMs ->
                                VoiceBookmarkRepository.addAndSync(
                                    context = context,
                                    offsetMs = offsetMs,
                                    category = cat.key,
                                )
                            },
                            onDeleteBookmark = { id ->
                                if (voiceBookmarkStore.delete(id)) {
                                    showToast("已删除重点标记")
                                }
                            },
                            onSelectBookmark = { bm -> activeVoiceBookmark = bm },
                            onSyncStatsClick = { triggerUnifiedRefresh(silent = false, fromPullGesture = false) },
                        )
                    }

                    item(key = "filter-strip") {
                        TimelineFilterStrip(
                            query = searchQuery,
                            onQueryChange = { searchQuery = it },
                            activeFilter = activeFilter,
                            onFilterChange = { next ->
                                activeFilter = next
                                if (next != TimelineFilter.TODO) {
                                    openTodosFocusMode = false
                                    openTodosIncludeCompleted = false
                                }
                            },
                            archivedCount = archivedTimelineCount,
                            paired = sync.paired,
                            curating = curating,
                            showSearchInput = false,
                        )
                    }

                    if (topProjects.isNotEmpty() && !openTodosFocusMode) {
                        item(key = "project-filter-strip") {
                            OfflineProjectFilterStrip(
                                projects = topProjects,
                                selectedProjectKey = selectedProjectKey,
                                onSelectProject = { next -> selectedProjectKey = next?.key },
                            )
                        }
                    }

                    if (!searching && openTodosFocusMode && activeFilter == TimelineFilter.TODO) {
                        item(key = "open-todos-focus-banner") {
                            OpenTodosFocusBanner(
                                openCount = openTodoFocusState.openTodos.size,
                                includeCompleted = openTodosIncludeCompleted,
                                onToggleIncludeCompleted = { openTodosIncludeCompleted = !openTodosIncludeCompleted },
                                onExitFocus = {
                                    openTodosFocusMode = false
                                    openTodosIncludeCompleted = false
                                    activeFilter = TimelineFilter.ALL
                                },
                            )
                        }
                    }

                    if (!searching && selected == today && activeFilter != TimelineFilter.ARCHIVED && !openTodosFocusMode && dailyPulseSummary.shouldShow) {
                        item(key = "daily-pulse-card") {
                            DailyPulseSummaryCard(
                                summary = dailyPulseSummary,
                                todoFilterActive = activeFilter == TimelineFilter.TODO && openTodosFocusMode,
                                onToggleTodoFilter = {
                                    if (activeFilter == TimelineFilter.TODO && openTodosFocusMode) {
                                        openTodosFocusMode = false
                                        openTodosIncludeCompleted = false
                                        activeFilter = TimelineFilter.ALL
                                    } else {
                                        activeFilter = TimelineFilter.TODO
                                        openTodosFocusMode = true
                                        openTodosIncludeCompleted = false
                                    }
                                },
                                onToggleTodoItem = { todo, done ->
                                    val m = kbStore.toggleTodo(todo.id, done)
                                    SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                                        scope.launch { showToast(msg) }
                                    }
                                },
                                onOpenTodoDetail = { todo ->
                                    detailTarget = TimelineDetailTarget.KbEntry(todo)
                                },
                                onSelectEntity = { node ->
                                    activeGraphDetailNode = node
                                },
                            )
                        }
                    }

                    if (syncQueueSummary != null) {
                        item(key = "sync-queue-banner") {
                            SyncQueueStatusBanner(
                                summary = syncQueueSummary,
                                onSyncNow = { triggerUnifiedRefresh(silent = false, fromPullGesture = false) },
                                onDismissError = { kbStore.clearLastMutationError() },
                            )
                        }
                    } else if (sync.paired && kbState.asOfIso != null) {
                        item(key = "sync-stamp") {
                            val clock = runCatching {
                                Instant.parse(kbState.asOfIso).atZone(zone).format(DateTimeFormatter.ofPattern("MM-dd HH:mm"))
                            }.getOrNull()
                            Text(
                                "下拉同步 · 上次更新 ${clock ?: "刚刚"}",
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.textMuted,
                            )
                        }
                    }

                    if (searching && matchedGraphNodes.isNotEmpty()) {
                        item(key = "search-graph-hits") {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(
                                    "知识图谱相关实体 (${matchedGraphNodes.size})",
                                    style = MaterialTheme.typography.labelMedium.copy(
                                        color = colors.textSecondary,
                                        fontWeight = FontWeight.SemiBold,
                                    ),
                                )
                                LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    items(matchedGraphNodes, key = { "g-hit-${it.first.id}" }) { (node, _) ->
                                        val badge = graphKindBadge(node.kind, colors)
                                        Surface(
                                            onClick = { activeGraphDetailNode = node },
                                            shape = RoundedCornerShape(10.dp),
                                            color = colors.surface,
                                            border = BorderStroke(1.dp, colors.brandBorder),
                                        ) {
                                            Row(
                                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                            ) {
                                                Surface(shape = RoundedCornerShape(99.dp), color = badge.bg) {
                                                    Text(
                                                        badge.label,
                                                        style = MaterialTheme.typography.labelSmall.copy(color = badge.fg),
                                                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                                                    )
                                                }
                                                Text(
                                                    node.label,
                                                    style = MaterialTheme.typography.labelMedium.copy(
                                                        color = colors.textPrimary,
                                                        fontWeight = FontWeight.SemiBold,
                                                    ),
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis,
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    items(dayKbMatched, key = { "kb-${it.first.id}" }) { (entry, match) ->
                        KbTimelineCard(
                            item = entry,
                            onClick = { detailTarget = TimelineDetailTarget.KbEntry(entry) },
                            onToggleTodo = if (entry.entry_type == "todo") { done ->
                                val m = kbStore.toggleTodo(entry.id, done)
                                SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                                    scope.launch { showToast(msg) }
                                }
                            } else null,
                            speakerClaim = speakerClaimState.claimFor(entry.id),
                            searchTokens = searchTokens,
                            searchPreview = match.previewText,
                        )
                    }

                    items(desktopTasks, key = { "mtask-${it.id}" }) { task ->
                        val done = desktopTaskOverrides[task.id] ?: (task.state == "completed" || task.state == "done")
                        DesktopTodoCard(
                            task = task,
                            doneOverride = desktopTaskOverrides[task.id],
                            onClick = { detailTarget = TimelineDetailTarget.DesktopTask(task, done) },
                            onToggleDone = {
                                val nextDone = !done
                                desktopTaskOverrides = desktopTaskOverrides + (task.id to nextDone)
                                val matched = kbState.timelineEntries.firstOrNull { it.id == task.id || it.title == task.title }
                                if (matched != null) {
                                    val m = kbStore.toggleTodo(matched.id, nextDone)
                                    SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson)
                                }
                                showToast(if (nextDone) "已标记完成" else "已恢复待处理")
                            },
                            searchTokens = searchTokens,
                        )
                    }

                    items(desktopEventsMatched, key = { "devent-${it.first.id}" }) { (ev, match) ->
                        val title = ev.stage.zhTitle()
                        val timeLabel = ev.occurred.formatClock(zone)
                        SyncedDesktopEventCard(
                            title = title,
                            summary = ev.summary,
                            timeLabel = timeLabel,
                            onClick = { detailTarget = TimelineDetailTarget.DesktopEvent(title, ev.summary, timeLabel) },
                            searchTokens = searchTokens,
                            searchPreview = match.previewText,
                        )
                    }

                    items(visibleBookmarksMatched, key = { "vbm-${it.id}" }) { bookmark ->
                        VoiceBookmarkTimelineCard(
                            bookmark = bookmark,
                            zone = zone,
                            onDelete = {
                                if (voiceBookmarkStore.delete(bookmark.id)) {
                                    showToast("已删除重点标记")
                                }
                            },
                            searchTokens = searchTokens,
                            onClick = { activeVoiceBookmark = bookmark },
                        )
                    }

                    items(visibleAudioMatched, key = { "aud-${it.first.source.device_id}:${it.first.source.stream_id}:${it.first.source.sequence}" }) { (row, draft, match) ->
                        val sid = "${row.source.device_id}:${row.source.stream_id}:${row.source.sequence}"
                        val timeLabel = row.occurred?.atZone(zone)?.format(DateTimeFormatter.ofPattern("HH:mm:ss")) ?: "时间待核对"
                        val dur = formatSegmentDuration(row.durationMs)
                        val statusLabel = when {
                            row.processed -> "电脑已整理"
                            row.onComputer -> "电脑已保存"
                            row.isForeign -> "原电脑录音"
                            else -> "待同步电脑"
                        }
                        LocalAudioRowCard(
                            row = row,
                            zone = zone,
                            durationText = dur,
                            onClick = { detailTarget = TimelineDetailTarget.LocalAudio(sid, timeLabel, dur, statusLabel, row.onPhone, draft?.draftText) },
                            speakerClaim = speakerClaimState.claimFor(sid),
                            offlineDraft = draft,
                            searchTokens = searchTokens,
                            searchPreview = match.previewText,
                        )
                    }

                    items(standaloneDraftsMatched, key = { "odraft-${it.first.clipId}" }) { (draft, match) ->
                        val sid = draft.sourceId ?: draft.clipId
                        OfflineDraftTimelineCard(
                            draft = draft,
                            onClick = {
                                detailTarget = TimelineDetailTarget.LocalAudio(
                                    sourceId = sid,
                                    timeLabel = draft.occurredTime,
                                    durationText = "",
                                    statusLabel = "待桌面精校",
                                    onPhone = true,
                                    offlineDraftText = draft.draftText,
                                )
                            },
                            searchTokens = searchTokens,
                            searchPreview = match.previewText,
                        )
                    }

                    val openTodoFocusAllCleared = !searching &&
                        openTodosFocusMode &&
                        activeFilter == TimelineFilter.TODO &&
                        !openTodosIncludeCompleted &&
                        openTodoFocusState.allCleared &&
                        dayKbMatched.isEmpty() &&
                        desktopTasks.isEmpty()

                    if (openTodoFocusAllCleared) {
                        item(key = "open-todos-cleared-celebration") {
                            AllTodosClearedCelebrationCard(
                                title = openTodoFocusState.celebrationTitle,
                                subtitle = openTodoFocusState.celebrationSubtitle,
                                onReturnFullTimeline = {
                                    openTodosFocusMode = false
                                    openTodosIncludeCompleted = false
                                    activeFilter = TimelineFilter.ALL
                                },
                                onAddNewTodo = {
                                    editingItem = null
                                    prefillTitle = ""
                                    prefillBody = ""
                                    prefillEntryType = "todo"
                                    editorOpen = true
                                },
                            )
                        }
                    }

                    val nothingVisible = totalMatchedCount == 0 && !localBusy && !openTodoFocusAllCleared
                    if (nothingVisible) {
                        val emptyCopy = if (searching) {
                            val offlineEmpty = resolveOfflineSearchEmptyState(searchQuery, effectiveScope)
                            TimelineEmptyStateCopy(
                                title = offlineEmpty.title,
                                subtitle = offlineEmpty.subtitle,
                                actionLabel = offlineEmpty.actionLabel,
                                action = TimelineEmptyAction.CLEAR_SEARCH,
                            )
                        } else if (activeProject != null) {
                            TimelineEmptyStateCopy(
                                title = "项目「${activeProject.label}」暂无匹配记录",
                                subtitle = "当前类型筛选下暂无该项目记录，可切回全部项目查看。",
                                actionLabel = "查看全部项目",
                                action = TimelineEmptyAction.RESET_FILTER,
                            )
                        } else {
                            resolveTimelineEmptyState(
                                activeFilter = activeFilter,
                                searchQuery = searchQuery,
                                selected = selected,
                                today = today,
                                latestActiveDate = latestActiveDate,
                            )
                        }
                        item(key = "empty-day") {
                            Card(
                                Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(16.dp),
                                colors = CardDefaults.cardColors(containerColor = colors.surface),
                                border = BorderStroke(1.dp, colors.border),
                            ) {
                                Column(
                                    Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 20.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Box(
                                        Modifier.size(42.dp).clip(CircleShape).background(colors.brandSoft),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Icon(
                                            when {
                                                searching -> MemoWeaveIcons.Search
                                                activeFilter == TimelineFilter.ARCHIVED -> MemoWeaveIcons.Archive
                                                else -> MemoWeaveIcons.Timeline
                                            },
                                            contentDescription = null,
                                            tint = colors.brand,
                                            modifier = Modifier.size(21.dp),
                                        )
                                    }
                                    Text(
                                        emptyCopy.title,
                                        style = MaterialTheme.typography.titleMedium.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold),
                                    )
                                    Text(
                                        emptyCopy.subtitle,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.textMuted,
                                    )
                                    if (!searching && activeFilter != TimelineFilter.ARCHIVED) {
                                        Row(
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            listOf(
                                                "note" to "记一笔",
                                                "todo" to "加待办",
                                                "decision" to "记决策",
                                            ).forEach { (typeCode, chipText) ->
                                                Surface(
                                                    onClick = {
                                                        editingItem = null
                                                        prefillTitle = ""
                                                        prefillBody = ""
                                                        prefillEntryType = typeCode
                                                        editorOpen = true
                                                    },
                                                    shape = RoundedCornerShape(99.dp),
                                                    color = colors.brandSoft,
                                                    border = BorderStroke(1.dp, colors.brandBorder),
                                                ) {
                                                    Text(
                                                        chipText,
                                                        style = MaterialTheme.typography.labelMedium.copy(
                                                            color = colors.brandDark,
                                                            fontWeight = FontWeight.SemiBold,
                                                        ),
                                                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                                    )
                                                }
                                            }
                                        }
                                    }
                                    emptyCopy.actionLabel?.let { ctaLabel ->
                                        OutlinedButton(
                                            onClick = {
                                                when (emptyCopy.action) {
                                                    TimelineEmptyAction.RESET_FILTER -> {
                                                        activeFilter = TimelineFilter.ALL
                                                        selectedProjectKey = null
                                                    }
                                                    TimelineEmptyAction.CLEAR_SEARCH -> {
                                                        searchQuery = ""
                                                        searchScope = LocalSearchScope.ALL
                                                        searchExpanded = false
                                                    }
                                                    TimelineEmptyAction.JUMP_TO_DATE -> latestActiveDate?.let(onDay)
                                                    TimelineEmptyAction.NONE -> Unit
                                                }
                                            },
                                            shape = RoundedCornerShape(10.dp),
                                        ) { Text(ctaLabel) }
                                    }
                                }
                            }
                        }
                    }

                    page?.nextOffset?.let { next ->
                        item(key = "load-more-audio") {
                            OutlinedButton(onClick = { requestedOffset = next }, enabled = !localBusy, modifier = Modifier.fillMaxWidth()) {
                                Text("加载更多本机录音")
                            }
                        }
                    }
                }
            }
        }

        if (activeFilter != TimelineFilter.ARCHIVED) {
            FloatingActionButton(
                onClick = {
                    editingItem = null
                    prefillTitle = ""
                    prefillBody = ""
                    editorOpen = true
                },
                containerColor = colors.brand,
                contentColor = colors.onBrand,
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(end = 18.dp, bottom = 18.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Plus,
                    contentDescription = "新建记录",
                    modifier = Modifier.size(22.dp),
                )
            }
        }

        SnackbarHost(
            hostState = snackbarHostState,
            modifier = Modifier.align(Alignment.BottomCenter).padding(horizontal = 16.dp, vertical = 82.dp),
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

internal enum class TimelineEmptyAction {
    RESET_FILTER,
    CLEAR_SEARCH,
    JUMP_TO_DATE,
    NONE,
}

internal data class TimelineEmptyStateCopy(
    val title: String,
    val subtitle: String,
    val actionLabel: String?,
    val action: TimelineEmptyAction,
)

internal fun resolveTimelineEmptyState(
    activeFilter: TimelineFilter,
    searchQuery: String,
    selected: LocalDate,
    today: LocalDate,
    latestActiveDate: LocalDate?,
): TimelineEmptyStateCopy {
    val trimmed = searchQuery.trim()
    return when {
        activeFilter == TimelineFilter.ARCHIVED -> TimelineEmptyStateCopy(
            title = "暂无已归档时间线记录",
            subtitle = "归档的历史记录与已完成待办会收纳在此，随时可恢复。",
            actionLabel = "查看全部记录",
            action = TimelineEmptyAction.RESET_FILTER,
        )
        trimmed.isNotEmpty() -> TimelineEmptyStateCopy(
            title = "未找到匹配「$trimmed」的记录",
            subtitle = "试试其他关键词，或清空搜索查看全部记录。",
            actionLabel = "清除搜索",
            action = TimelineEmptyAction.CLEAR_SEARCH,
        )
        activeFilter != TimelineFilter.ALL -> TimelineEmptyStateCopy(
            title = "当前筛选下暂无记录",
            subtitle = "「${activeFilter.label}」筛选条件下暂无记录，可切换回全部查看当天其他记录。",
            actionLabel = "查看全部记录",
            action = TimelineEmptyAction.RESET_FILTER,
        )
        else -> TimelineEmptyStateCopy(
            title = if (selected == today) "今天还没有记录" else "$selected 暂无记录",
            subtitle = "点击右下角「+」随时补录笔记、决策或待办，或下拉刷新同步电脑记录。",
            actionLabel = latestActiveDate?.let { "前往 $it" },
            action = if (latestActiveDate != null) TimelineEmptyAction.JUMP_TO_DATE else TimelineEmptyAction.NONE,
        )
    }
}
