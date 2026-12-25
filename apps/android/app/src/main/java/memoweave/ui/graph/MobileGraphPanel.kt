package memoweave.ui.graph

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import memoweave.sync.ArchiveTargetPayload
import memoweave.sync.MobileKbPayloadJson
import memoweave.sync.MobileKbRepository
import memoweave.sync.PhoneSyncView
import memoweave.sync.SmartArchiveCandidate
import memoweave.sync.SyncCoordinator
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTimelineItem
import memoweave.syncwire.TimelineDay
import memoweave.ui.LocalSearchMatch
import memoweave.ui.OfflineProjectFilter
import memoweave.ui.OfflineProjectFilterStrip
import memoweave.ui.buildHighlightedSearchText
import memoweave.ui.rankGraphNodesForSearch
import memoweave.ui.tokenizeLocalSearchQuery
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.timeline.FormattedSharePayload
import memoweave.ui.timeline.QuickCaptureDraftRepository
import memoweave.ui.timeline.TimelineDetailSheet
import memoweave.ui.timeline.TimelineDetailTarget
import memoweave.ui.timeline.TimelineEntryEditorSheet
import memoweave.ui.timeline.launchAndroidShareSheet
import java.time.LocalDate
import java.time.ZoneId

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MobileGraphPanel(
    context: Context,
    selectedDate: LocalDate,
    modifier: Modifier = Modifier,
    scrollToTopTick: Int = 0,
) {
    val colors = MemoWeaveTheme.colors
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    val kbStore = remember(context) { MobileKbRepository.get(context) }
    val kbState by kbStore.state.collectAsState()
    val sync by PhoneSyncView.state.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }

    var searchQuery by remember { mutableStateOf("") }
    var selectedKind by remember { mutableStateOf("all") }
    var selectedProjectKey by remember { mutableStateOf<String?>(null) }
    var showArchived by remember { mutableStateOf(false) }
    var userPullRefreshing by remember { mutableStateOf(false) }
    var curating by remember { mutableStateOf(false) }
    var activeDetailNode by remember { mutableStateOf<MobileKbNode?>(null) }
    var activeTimelineDetailItem by remember { mutableStateOf<MobileTimelineItem?>(null) }
    var editingTimelineItem by remember { mutableStateOf<MobileTimelineItem?>(null) }
    var editorOpen by remember { mutableStateOf(false) }
    var editingNode by remember { mutableStateOf<MobileKbNode?>(null) }
    var smartArchiveOpen by remember { mutableStateOf(false) }
    var smartArchiveLoading by remember { mutableStateOf(false) }
    var smartArchiveApplying by remember { mutableStateOf(false) }
    var smartArchiveOffline by remember { mutableStateOf(false) }
    var smartArchiveCandidates by remember { mutableStateOf<List<SmartArchiveCandidate>>(emptyList()) }

    LaunchedEffect(activeDetailNode, activeTimelineDetailItem, editingTimelineItem, editorOpen, smartArchiveOpen) {
        if (activeDetailNode != null || activeTimelineDetailItem != null || editingTimelineItem != null || editorOpen || smartArchiveOpen) {
            userPullRefreshing = false
        }
    }

    LaunchedEffect(scrollToTopTick) {
        if (scrollToTopTick > 0) {
            listState.animateScrollToItem(0)
        }
    }

    fun showToast(msg: String) {
        scope.launch {
            snackbarHostState.currentSnackbarData?.dismiss()
            snackbarHostState.showSnackbar(msg, duration = SnackbarDuration.Short)
        }
    }

    fun shareFormattedPayload(payload: FormattedSharePayload) {
        if (!launchAndroidShareSheet(context, payload)) {
            val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            cb?.setPrimaryClip(ClipData.newPlainText(payload.subject, payload.text))
            showToast("未能打开系统分享，已复制到剪贴板")
        }
    }

    fun triggerRefresh() {
        if (!sync.paired) {
            userPullRefreshing = false
            showToast("配对电脑后即可同步完整知识图谱")
            return
        }
        userPullRefreshing = true
        val day = TimelineDay(selectedDate.toString(), ZoneId.systemDefault().id)
        scope.launch {
            try {
                val done = CompletableDeferred<Pair<Boolean, String?>>()
                SyncCoordinator.refreshCompanionAll(context, day, silent = false) { ok, msg ->
                    done.complete(ok to msg)
                }
                val outcome = withTimeoutOrNull(6_000L) { done.await() }
                if (outcome != null && !outcome.first && !outcome.second.isNullOrBlank()) {
                    showToast(outcome.second!!)
                }
            } finally {
                userPullRefreshing = false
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

    LaunchedEffect(sync.paired) {
        if (sync.paired && kbState.nodes.isEmpty()) {
            val day = TimelineDay(selectedDate.toString(), ZoneId.systemDefault().id)
            SyncCoordinator.refreshCompanionAll(context, day, silent = true)
        }
    }

    val archivedNodeCount = remember(kbState.nodes) { kbState.nodes.count { it.archived } }
    val pendingGraphMutationCount = remember(kbState.pendingMutations) {
        kbState.pendingMutations.count { it.op in setOf("create_node", "update_node", "delete_node", "archive_items", "unarchive_items") }
    }
    val kindChips = remember(kbState.nodes) {
        val extras = buildList {
            if (kbState.nodes.any { canonicalGraphKind(it.kind) == "event" }) add("event" to graphKindLabel("event"))
            if (kbState.nodes.any { canonicalGraphKind(it.kind) == "document" }) add("document" to graphKindLabel("document"))
        }
        GRAPH_PRIMARY_KINDS + extras
    }
    val searchTokens = remember(searchQuery) { tokenizeLocalSearchQuery(searchQuery) }
    val q = searchQuery.trim().lowercase()
    val topProjects = remember(kbState.timelineEntries, kbState.nodes) {
        OfflineProjectFilter.extractTopSyncedProjects(kbState.timelineEntries, kbState.nodes)
    }
    val activeProject = remember(topProjects, selectedProjectKey, showArchived) {
        if (showArchived) null else topProjects.firstOrNull { it.key == selectedProjectKey }
    }
    val rankedNodes = remember(kbState.nodes, kbState.edges, selectedKind, showArchived, searchQuery, activeProject) {
        val base = rankGraphNodesForSearch(kbState.nodes, selectedKind, showArchived, searchQuery)
        OfflineProjectFilter.filterGraphNodesByProject(base, kbState.nodes, kbState.edges, activeProject)
    }
    val filteredNodes = remember(rankedNodes) { rankedNodes.map { it.first } }

    activeDetailNode?.let { detail ->
        val fresh = kbState.nodes.firstOrNull { it.id == detail.id } ?: detail
        GraphNodeDetailSheet(
            node = fresh,
            allNodes = kbState.nodes,
            allEdges = kbState.edges,
            timelineEntries = kbState.timelineEntries,
            onJumpToNode = { next -> activeDetailNode = next },
            onEdit = { n -> editingNode = n; editorOpen = true },
            onToggleArchive = { n, arch ->
                val m = kbStore.setArchived("node", n.id, arch)
                SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                    scope.launch { showToast(msg) }
                }
            },
            onDelete = { n ->
                val backup = kbStore.deleteNode(n.id) ?: return@GraphNodeDetailSheet
                scope.launch {
                    snackbarHostState.currentSnackbarData?.dismiss()
                    val res = withTimeoutOrNull(5_000L) {
                        snackbarHostState.showSnackbar("已删除节点「${n.label}」", actionLabel = "撤销", duration = SnackbarDuration.Indefinite)
                    }
                    if (res == SnackbarResult.ActionPerformed) {
                        kbStore.restoreNode(backup)
                    } else {
                        snackbarHostState.currentSnackbarData?.dismiss()
                        backup.queuedMutationId?.let { mid ->
                            SyncCoordinator.mutateKb(context, mid, "delete_node", MobileKbPayloadJson.deleteNode(n.id))
                        }
                    }
                }
            },
            onDismiss = { activeDetailNode = null },
            onOpenTimelineEntry = { entry ->
                activeDetailNode = null
                activeTimelineDetailItem = entry
            },
        )
    }

    activeTimelineDetailItem?.let { detailItem ->
        val freshItem = kbState.timelineEntries.firstOrNull { it.id == detailItem.id } ?: detailItem
        TimelineDetailSheet(
            target = TimelineDetailTarget.KbEntry(freshItem),
            onEditKb = { item ->
                activeTimelineDetailItem = null
                editingTimelineItem = item
            },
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
                backup.queuedMutationId?.let { mid ->
                    SyncCoordinator.mutateKb(context, mid, "delete_timeline_entry", MobileKbPayloadJson.deleteTimeline(item.id))
                }
                showToast("已删除记录「${item.title}」")
            },
            onToggleDesktopTask = {},
            onCopyText = { text ->
                val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                cb?.setPrimaryClip(ClipData.newPlainText("MemoWeave", text))
                showToast("已复制到剪贴板")
            },
            onAddFollowupNote = { _, _ -> },
            onSharePayload = ::shareFormattedPayload,
            onDismiss = { activeTimelineDetailItem = null },
            allNodes = kbState.nodes,
            onSelectGraphNode = { nextNode ->
                activeTimelineDetailItem = null
                activeDetailNode = nextNode
            },
        )
    }

    editingTimelineItem?.let { targetItem ->
        TimelineEntryEditorSheet(
            initialDate = selectedDate,
            editing = targetItem,
            paired = sync.paired,
            draftStore = QuickCaptureDraftRepository.get(context),
            onSave = { title, body, entryType, dateStr, tags ->
                editingTimelineItem = null
                val m = kbStore.updateTimelineEntry(targetItem.id, title, body, entryType, dateStr, tags)
                SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                    scope.launch { showToast(msg) }
                }
            },
            onDismiss = { editingTimelineItem = null },
        )
    }

    if (editorOpen) {
        GraphNodeEditorSheet(
            editing = editingNode,
            paired = sync.paired,
            onSave = { kind, title, summary, tags, aliases, role ->
                val target = editingNode
                editorOpen = false
                editingNode = null
                if (target == null) {
                    val (_, m) = kbStore.createNode(kind, title, summary, tags, aliases, role)
                    SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                        scope.launch { showToast(msg) }
                    }
                } else {
                    val m = kbStore.updateNode(target.id, kind, title, summary, tags, aliases, role)
                    SyncCoordinator.mutateKb(context, m.id, m.op, m.payloadJson) { _, msg ->
                        scope.launch { showToast(msg) }
                    }
                }
            },
            onDismiss = { editorOpen = false; editingNode = null },
        )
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

    Box(modifier = modifier.fillMaxSize()) {
        PullToRefreshBox(
            isRefreshing = userPullRefreshing,
            onRefresh = ::triggerRefresh,
            modifier = Modifier.fillMaxSize(),
        ) {
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 6.dp, bottom = 28.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                item(key = "graph-header") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(
                            modifier = Modifier.weight(1f).padding(end = 8.dp),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Text(
                                if (showArchived) {
                                    "已归档 · ${filteredNodes.size} 个节点"
                                } else {
                                    "${filteredNodes.size} 个节点 · ${kbState.edges.size} 条关系"
                                },
                                style = MaterialTheme.typography.titleSmall.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (!showArchived && pendingGraphMutationCount > 0) {
                                Text(
                                    "$pendingGraphMutationCount 项图谱修改待同步 · 离线照常可浏览",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.amberText,
                                )
                            } else if (!showArchived && kbState.duplicateSuggestionsCount > 0) {
                                Text(
                                    "检测到 ${kbState.duplicateSuggestionsCount} 组疑似重复实体，可点「智能梳理」合并",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.amberText,
                                )
                            }
                        }
                        Row(
                            modifier = Modifier
                                .height(40.dp)
                                .clip(RoundedCornerShape(12.dp))
                                .background(colors.surfaceMuted)
                                .border(1.dp, colors.border, RoundedCornerShape(12.dp))
                                .padding(3.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            ArchiveTogglePill("活跃", !showArchived) { showArchived = false }
                            ArchiveTogglePill(
                                if (archivedNodeCount > 0) "已归档 $archivedNodeCount" else "已归档",
                                showArchived,
                            ) { showArchived = true }
                        }
                    }
                }

                item(key = "graph-search") {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.surface,
                        border = BorderStroke(1.dp, if (searchTokens.isNotEmpty()) colors.brandBorder else colors.border),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 9.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                MemoWeaveIcons.Search,
                                contentDescription = null,
                                tint = if (searchTokens.isNotEmpty()) colors.brand else colors.textMuted,
                                modifier = Modifier.size(16.dp),
                            )
                            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                                if (searchQuery.isEmpty()) {
                                    Text("离线搜索节点名称、别名、角色或标签（空格分隔多词）…", style = MaterialTheme.typography.bodyMedium.copy(color = colors.textMuted), maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                                BasicTextField(
                                    value = searchQuery,
                                    onValueChange = { searchQuery = it },
                                    singleLine = true,
                                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                                    textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.textPrimary),
                                    cursorBrush = SolidColor(colors.brand),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .semantics { contentDescription = "离线搜索知识图谱节点" },
                                )
                            }
                            if (searchTokens.isNotEmpty()) {
                                Surface(
                                    shape = RoundedCornerShape(99.dp),
                                    color = if (rankedNodes.isNotEmpty()) colors.brandSoft else colors.surfaceMuted,
                                ) {
                                    Text(
                                        "命中 ${rankedNodes.size} 个",
                                        style = MaterialTheme.typography.labelSmall.copy(
                                            color = if (rankedNodes.isNotEmpty()) colors.brandDark else colors.textMuted,
                                            fontWeight = FontWeight.SemiBold,
                                        ),
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                        maxLines = 1,
                                    )
                                }
                            }
                            if (searchQuery.isNotEmpty()) {
                                IconButton(onClick = { searchQuery = "" }, modifier = Modifier.size(24.dp)) {
                                    Icon(MemoWeaveIcons.Close, contentDescription = "清除", tint = colors.textMuted, modifier = Modifier.size(14.dp))
                                }
                            }
                        }
                    }
                }

                item(key = "graph-kinds") {
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        items(kindChips, key = { it.first }) { (code, label) ->
                            val selected = selectedKind == code
                            val chipBg by animateColorAsState(
                                if (selected) colors.brand else colors.surface,
                                tween(180),
                                label = "graph-chip-bg-$code",
                            )
                            val chipBorder by animateColorAsState(
                                if (selected) colors.brand else colors.border,
                                tween(180),
                                label = "graph-chip-border-$code",
                            )
                            val chipFg by animateColorAsState(
                                if (selected) colors.onBrand else colors.textSecondary,
                                tween(180),
                                label = "graph-chip-fg-$code",
                            )
                            Surface(
                                onClick = { selectedKind = code },
                                shape = RoundedCornerShape(99.dp),
                                color = chipBg,
                                border = BorderStroke(1.dp, chipBorder),
                            ) {
                                Text(
                                    label,
                                    style = MaterialTheme.typography.labelMedium.copy(
                                        color = chipFg,
                                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                    ),
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                )
                            }
                        }
                    }
                }

                if (!showArchived && topProjects.isNotEmpty()) {
                    item(key = "graph-projects") {
                        OfflineProjectFilterStrip(
                            projects = topProjects,
                            selectedProjectKey = selectedProjectKey,
                            onSelectProject = { next -> selectedProjectKey = next?.key },
                        )
                    }
                }

                if (!showArchived) {
                    item(key = "graph-actions") {
                        LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            item {
                                Surface(
                                    onClick = { editingNode = null; editorOpen = true },
                                    shape = RoundedCornerShape(10.dp),
                                    color = colors.brandSoft,
                                    border = BorderStroke(1.dp, colors.brandBorder),
                                ) {
                                    Row(Modifier.padding(horizontal = 11.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                                        Icon(MemoWeaveIcons.Plus, contentDescription = null, tint = colors.brandDark, modifier = Modifier.size(14.dp))
                                        Text("新建节点", style = MaterialTheme.typography.labelMedium.copy(color = colors.brandDark, fontWeight = FontWeight.SemiBold))
                                    }
                                }
                            }
                            item {
                                Surface(
                                    onClick = {
                                        if (!sync.paired) {
                                            showToast("连接电脑后可一键智能梳理项目、决策与人物关系")
                                        } else {
                                            curating = true
                                            SyncCoordinator.mutateKb(context, null, "smart_curate_graph", "{}") { _, msg ->
                                                scope.launch { curating = false; showToast(msg) }
                                            }
                                        }
                                    },
                                    enabled = !curating,
                                    shape = RoundedCornerShape(10.dp),
                                    color = colors.surface,
                                    border = BorderStroke(1.dp, colors.border),
                                ) {
                                    Row(Modifier.padding(horizontal = 11.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                                        Icon(MemoWeaveIcons.Sparkles, contentDescription = null, tint = colors.brand, modifier = Modifier.size(14.dp))
                                        Text(if (curating) "梳理中…" else "智能梳理", style = MaterialTheme.typography.labelMedium.copy(color = colors.textPrimary))
                                    }
                                }
                            }
                            item {
                                Surface(
                                    onClick = ::openSmartArchivePreview,
                                    enabled = !curating,
                                    shape = RoundedCornerShape(10.dp),
                                    color = colors.surface,
                                    border = BorderStroke(1.dp, colors.border),
                                ) {
                                    Row(Modifier.padding(horizontal = 11.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                                        Icon(MemoWeaveIcons.Archive, contentDescription = null, tint = colors.textSecondary, modifier = Modifier.size(14.dp))
                                        Text("智能归档", style = MaterialTheme.typography.labelMedium.copy(color = colors.textPrimary))
                                    }
                                }
                            }
                        }
                    }
                }

                items(rankedNodes, key = { it.first.id }) { (node, match) ->
                    GraphEntityCard(
                        node = node,
                        searchTokens = searchTokens,
                        searchMatch = if (searchTokens.isNotEmpty()) match else null,
                        onClick = { activeDetailNode = node },
                    )
                }

                if (filteredNodes.isEmpty()) {
                    item(key = "graph-empty") {
                        Card(
                            Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(16.dp),
                            colors = CardDefaults.cardColors(containerColor = colors.surface),
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Column(
                                Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 20.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Box(
                                    Modifier.size(42.dp).clip(CircleShape).background(colors.brandSoft),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(
                                        if (showArchived) MemoWeaveIcons.Archive else MemoWeaveIcons.Graph,
                                        contentDescription = null,
                                        tint = colors.brand,
                                        modifier = Modifier.size(22.dp),
                                    )
                                }
                                Text(
                                    when {
                                        showArchived -> "暂无已归档节点"
                                        q.isNotEmpty() -> "未找到匹配「$searchQuery」的节点"
                                        activeProject != null -> "项目「${activeProject.label}」暂无匹配节点"
                                        selectedKind != "all" -> "暂无该类型节点"
                                        else -> "知识图谱待同步或新建"
                                    },
                                    style = MaterialTheme.typography.titleMedium.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold),
                                )
                                Text(
                                    when {
                                        showArchived -> "归档的历史项目或已结项知识会收纳在此，随时可恢复为活跃节点。"
                                        q.isNotEmpty() -> "换个关键词或别名试试，也可清空搜索浏览全部节点。"
                                        activeProject != null -> "可切回「全部项目」或切换实体类型浏览更多关联知识。"
                                        selectedKind != "all" -> "可切换至「全部」浏览其他节点，或点击上方「+ 新建节点」添加。"
                                        sync.paired -> "下拉即可从电脑同步项目、人物、决策与关系网络，或点击上方「+ 新建节点」添加。"
                                        else -> "点击上方「+ 新建节点」即可建立项目、人物或决策节点，配对电脑后自动双向同步。"
                                    },
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.textMuted,
                                )
                                when {
                                    showArchived -> {
                                        OutlinedButton(
                                            onClick = { showArchived = false; selectedKind = "all"; selectedProjectKey = null; searchQuery = "" },
                                            shape = RoundedCornerShape(10.dp),
                                        ) { Text("查看活跃节点") }
                                    }
                                    q.isNotEmpty() -> {
                                        OutlinedButton(
                                            onClick = { searchQuery = "" },
                                            shape = RoundedCornerShape(10.dp),
                                        ) { Text("清除搜索") }
                                    }
                                    activeProject != null -> {
                                        OutlinedButton(
                                            onClick = { selectedProjectKey = null },
                                            shape = RoundedCornerShape(10.dp),
                                        ) { Text("查看全部项目") }
                                    }
                                    selectedKind != "all" -> {
                                        OutlinedButton(
                                            onClick = { selectedKind = "all" },
                                            shape = RoundedCornerShape(10.dp),
                                        ) { Text("查看全部类型") }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        SnackbarHost(
            hostState = snackbarHostState,
            modifier = Modifier.align(Alignment.BottomCenter).padding(horizontal = 16.dp, vertical = 14.dp),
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

@Composable
private fun ArchiveTogglePill(label: String, selected: Boolean, onClick: () -> Unit) {
    val colors = MemoWeaveTheme.colors
    val bg by animateColorAsState(if (selected) colors.surface else Color.Transparent, tween(180), label = "arch-pill-bg")
    val fg by animateColorAsState(if (selected) colors.brandDark else colors.textMuted, tween(180), label = "arch-pill-fg")
    Box(
        modifier = Modifier
            .fillMaxHeight()
            .clip(RoundedCornerShape(9.dp))
            .background(bg)
            .then(
                if (selected) Modifier.border(0.5.dp, colors.border, RoundedCornerShape(9.dp))
                else Modifier,
            )
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            style = MaterialTheme.typography.labelMedium.copy(
                color = fg,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            ),
            maxLines = 1,
        )
    }
}

@Composable
private fun GraphEntityCard(
    node: MobileKbNode,
    searchTokens: List<String> = emptyList(),
    searchMatch: LocalSearchMatch? = null,
    onClick: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val badge = graphKindBadge(node.kind, colors)
    val isHub = !node.archived && node.relation_count >= 5
    Card(
        onClick = onClick,
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(
            width = if (isHub) 1.25.dp else 1.dp,
            color = when {
                node.archived -> colors.disabledBorder
                isHub -> colors.brandBorder
                else -> colors.border
            },
        ),
    ) {
        Column(Modifier.fillMaxWidth()) {
            // Precision Aero Top-Rim accent matching Desktop Knowledge Graph hybrid card hierarchy
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(2.5.dp)
                    .background(
                        if (node.archived) {
                            Brush.horizontalGradient(listOf(colors.disabledBorder, colors.disabledBorder))
                        } else if (isHub) {
                            Brush.horizontalGradient(listOf(colors.brand, colors.weave))
                        } else {
                            Brush.horizontalGradient(listOf(badge.fg.copy(alpha = 0.9f), badge.fg.copy(alpha = 0.45f)))
                        },
                    ),
            )
            Column(Modifier.padding(start = 14.dp, end = 14.dp, top = 11.dp, bottom = 13.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Surface(shape = RoundedCornerShape(99.dp), color = badge.bg) {
                    Text(
                        badge.label,
                        style = MaterialTheme.typography.labelSmall.copy(color = badge.fg, fontWeight = FontWeight.SemiBold),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        buildHighlightedSearchText(node.label, searchTokens, colors.brandSoft, colors.brandDark),
                        style = MaterialTheme.typography.titleMedium.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    node.role?.takeIf { it.isNotBlank() }?.let { role ->
                        Text(
                            buildHighlightedSearchText(role, searchTokens, colors.brandSoft, colors.brandDark),
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.textMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                Surface(shape = RoundedCornerShape(99.dp), color = colors.surfaceMuted) {
                    Text(
                        "${node.relation_count} 条关系",
                        style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
            }

            val summaryDisplay = searchMatch?.previewText?.takeIf { searchMatch.matchedFieldLabel != "名称" } ?: node.summary
            if (summaryDisplay.isNotBlank()) {
                Text(
                    buildHighlightedSearchText(summaryDisplay, searchTokens, colors.brandSoft, colors.brandDark),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.textSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (node.aliases.isNotEmpty() || node.tags.isNotEmpty()) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    node.aliases.take(2).forEach { alias ->
                        Surface(shape = RoundedCornerShape(99.dp), color = colors.indigoSoft) {
                            Text(
                                buildHighlightedSearchText(alias, searchTokens, colors.brandSoft, colors.brandDark),
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.indigo),
                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                            )
                        }
                    }
                    node.tags.take(3).forEach { tag ->
                        Surface(shape = RoundedCornerShape(99.dp), color = colors.surfaceMuted) {
                            Text(
                                buildHighlightedSearchText("#$tag", searchTokens, colors.brandSoft, colors.brandDark),
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary),
                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                            )
                        }
                    }
                }
            }
        }
        }
    }
}
