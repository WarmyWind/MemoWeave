package memoweave.ui.timeline

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import memoweave.capture.OFFLINE_DRAFT_BADGE
import memoweave.capture.SpeakerClaimRecord
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCategory
import memoweave.capture.VoiceBookmarkMomentTarget
import memoweave.capture.formatBookmarkOffset
import memoweave.capture.formatVoiceBookmarkCardTitle
import memoweave.capture.resolveBookmarkLabelOnCategorySwitch
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTaskItem
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.LocalCrossLinkEngine
import memoweave.ui.graph.graphKindBadge
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars
import memoweave.ui.voiceBookmarkCategoryColors
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter

private val ENTRY_TYPES = listOf(
    "note" to "笔记",
    "decision" to "决策",
    "milestone" to "里程碑",
    "todo" to "待办",
)

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun TimelineEntryEditorSheet(
    initialDate: LocalDate,
    editing: MobileTimelineItem?,
    prefillTitle: String = "",
    prefillBody: String = "",
    prefillEntryType: String? = null,
    paired: Boolean,
    draftStore: FileQuickCaptureDraftStore? = null,
    onSave: (title: String, body: String, entryType: String, date: String, tags: List<String>) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val focusManager = LocalFocusManager.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val shouldUseDraft = editing == null && prefillTitle.isBlank() && prefillBody.isBlank()
    var draftRestoredBanner by remember(editing, prefillTitle, prefillBody) { mutableStateOf(false) }
    var userEdited by remember(editing, prefillTitle, prefillBody) { mutableStateOf(false) }
    var submitted by remember(editing, prefillTitle, prefillBody) { mutableStateOf(false) }
    var explicitlyCleared by remember(editing, prefillTitle, prefillBody) { mutableStateOf(false) }
    var title by remember(editing, prefillTitle) { mutableStateOf(editing?.title ?: prefillTitle) }
    var body by remember(editing, prefillBody) { mutableStateOf(editing?.body ?: prefillBody) }
    var entryType by remember(editing, prefillEntryType) {
        mutableStateOf(
            editing?.entry_type?.takeIf { t -> ENTRY_TYPES.any { it.first == t } }
                ?: prefillEntryType?.takeIf { t -> ENTRY_TYPES.any { it.first == t } }
                ?: "note",
        )
    }
    var dateText by remember(editing, initialDate) {
        mutableStateOf(editing?.occurred_date ?: initialDate.toString())
    }
    var tagsText by remember(editing) {
        mutableStateOf(editing?.tags?.joinToString(", ") ?: "")
    }
    var error by remember { mutableStateOf<String?>(null) }

    // Load any persisted unsent draft strictly off the main thread without overwriting early typing.
    LaunchedEffect(shouldUseDraft, draftStore) {
        if (!shouldUseDraft || draftStore == null) return@LaunchedEffect
        val loaded = withContext(Dispatchers.IO) { draftStore.loadSerialized() } ?: return@LaunchedEffect
        if (!userEdited && !submitted && !explicitlyCleared) {
            title = loaded.title
            body = loaded.body
            if (prefillEntryType == null && ENTRY_TYPES.any { it.first == loaded.entryType }) {
                entryType = loaded.entryType
            }
            if (loaded.dateText.isNotBlank()) {
                dateText = loaded.dateText
            }
            tagsText = loaded.tagsText
            draftRestoredBanner = true
        }
    }

    val currentDraftSnapshot = remember(entryType, title, body, dateText, tagsText) {
        QuickCaptureDraft(
            entryType = entryType,
            title = title,
            body = body,
            dateText = dateText,
            tagsText = tagsText,
        )
    }
    val latestDraftState = rememberUpdatedState(currentDraftSnapshot)
    val latestSubmittedState = rememberUpdatedState(submitted)
    val latestClearedState = rememberUpdatedState(explicitlyCleared)
    val latestEditedState = rememberUpdatedState(userEdited)

    // Debounced off-main-thread auto-save serialized with clearAsync/onDispose on the same FIFO IO executor.
    LaunchedEffect(shouldUseDraft, draftStore, currentDraftSnapshot, submitted, explicitlyCleared) {
        if (!shouldUseDraft || draftStore == null || submitted || explicitlyCleared) return@LaunchedEffect
        if (!userEdited && !draftRestoredBanner) return@LaunchedEffect
        delay(250L)
        draftStore.saveAsync(currentDraftSnapshot)
    }

    // Flush unsent draft off the main thread on accidental sheet dismiss (never re-saving submitted drafts).
    DisposableEffect(shouldUseDraft, draftStore) {
        onDispose {
            if (shouldUseDraft && draftStore != null && !latestSubmittedState.value && !latestClearedState.value && latestEditedState.value) {
                draftStore.saveAsync(latestDraftState.value)
            }
        }
    }

    val extractedPreview = remember(title, body, tagsText) {
        extractQuickCaptureHashtags(title, body, tagsText)
    }

    fun submitEntry() {
        val d = dateText.trim()
        val parsed = extractQuickCaptureHashtags(title, body, tagsText)
        if (parsed.cleanTitle.isEmpty()) {
            error = "请输入标题"
            return
        }
        if (runCatching { LocalDate.parse(d) }.isFailure) {
            error = "日期格式请使用 YYYY-MM-DD"
            return
        }
        submitted = true
        if (shouldUseDraft) {
            draftStore?.clearAsync()
        }
        onSave(parsed.cleanTitle, parsed.cleanBody, entryType, d, parsed.tags)
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        contentColor = colors.textPrimary,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.border) },
        contentWindowInsets = { WindowInsets(0, 0, 0, 0) },
    ) {
        SyncDialogSystemBars(darkTheme = colors.isDark)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp, vertical = 8.dp)
                .padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                if (editing == null) "新建时间线记录" else "编辑时间线记录",
                style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold, color = colors.textPrimary),
            )
            if (draftRestoredBanner) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.amberSurface,
                    border = BorderStroke(1.dp, colors.amberBorder),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            "已自动恢复上次未保存草稿",
                            style = MaterialTheme.typography.labelSmall.copy(color = colors.amberText),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(
                            onClick = {
                                title = ""
                                body = ""
                                tagsText = ""
                                dateText = initialDate.toString()
                                draftRestoredBanner = false
                                explicitlyCleared = true
                                draftStore?.clearAsync()
                            },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                            modifier = Modifier.heightIn(min = 28.dp),
                        ) {
                            Text("清空", style = MaterialTheme.typography.labelSmall, color = colors.amberText)
                        }
                    }
                }
            }
            LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(ENTRY_TYPES, key = { it.first }) { (code, label) ->
                    val selected = entryType == code
                    Surface(
                        onClick = { entryType = code; userEdited = true; explicitlyCleared = false },
                        shape = RoundedCornerShape(99.dp),
                        color = if (selected) colors.brand else colors.surfaceMuted,
                        border = BorderStroke(1.dp, if (selected) colors.brand else colors.border),
                    ) {
                        Text(
                            label,
                            style = MaterialTheme.typography.labelMedium.copy(
                                color = if (selected) colors.onBrand else colors.textSecondary,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 7.dp),
                        )
                    }
                }
            }
            OutlinedTextField(
                value = title,
                onValueChange = { title = it; error = null; userEdited = true; explicitlyCleared = false },
                label = { Text("标题（支持 #标签）") },
                placeholder = { Text("例如：完成阿波罗评审 #阿波罗 #决策") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Down) }),
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )
            OutlinedTextField(
                value = body,
                onValueChange = { body = it; userEdited = true; explicitlyCleared = false },
                label = { Text("正文与要点") },
                placeholder = { Text("记录关键结论、会议要点或后续行动…") },
                minLines = 3,
                maxLines = 6,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = dateText,
                    onValueChange = { dateText = it; error = null; userEdited = true; explicitlyCleared = false },
                    label = { Text("日期") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                    keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Next) }),
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(12.dp),
                )
                OutlinedTextField(
                    value = tagsText,
                    onValueChange = { tagsText = it; userEdited = true; explicitlyCleared = false },
                    label = { Text("补充标签") },
                    placeholder = { Text("阿波罗, 评审") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { submitEntry() }),
                    modifier = Modifier.weight(1.2f),
                    shape = RoundedCornerShape(12.dp),
                )
            }
            if (extractedPreview.tags.isNotEmpty()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    extractedPreview.tags.forEach { tag ->
                        Surface(
                            shape = RoundedCornerShape(99.dp),
                            color = colors.brandSoft,
                        ) {
                            Text(
                                "#$tag",
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.brandDark),
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
            error?.let { Text(it, color = colors.amberText, style = MaterialTheme.typography.bodySmall) }
            if (!paired) {
                Text(
                    "离线速记已安全保存在本机，连上电脑后自动同步",
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.textMuted,
                )
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedButton(
                    onClick = onDismiss,
                    modifier = Modifier.weight(1f).heightIn(min = 46.dp),
                    shape = RoundedCornerShape(12.dp),
                ) { Text("取消", maxLines = 1) }
                Button(
                    onClick = { submitEntry() },
                    modifier = Modifier.weight(1.4f).heightIn(min = 46.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
                ) {
                    Text(if (paired) "保存并同步电脑" else "保存到本机", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

sealed class TimelineDetailTarget {
    data class KbEntry(val item: MobileTimelineItem) : TimelineDetailTarget()
    data class DesktopEvent(val title: String, val summary: String?, val timeLabel: String) : TimelineDetailTarget()
    data class DesktopTask(val task: MobileTaskItem, val done: Boolean) : TimelineDetailTarget()
    data class LocalAudio(
        val sourceId: String,
        val timeLabel: String,
        val durationText: String,
        val statusLabel: String,
        val onPhone: Boolean,
        val offlineDraftText: String? = null,
    ) : TimelineDetailTarget()
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun TimelineDetailSheet(
    target: TimelineDetailTarget,
    onEditKb: (MobileTimelineItem) -> Unit,
    onToggleTodoKb: (MobileTimelineItem, Boolean) -> Unit,
    onToggleArchiveKb: (MobileTimelineItem, Boolean) -> Unit,
    onDeleteKb: (MobileTimelineItem) -> Unit,
    onToggleDesktopTask: (MobileTaskItem) -> Unit,
    onCopyText: (String) -> Unit,
    onAddFollowupNote: (title: String, body: String) -> Unit,
    onDismiss: () -> Unit,
    onConvertToTodo: ((title: String, body: String) -> Unit)? = null,
    onSharePayload: ((FormattedSharePayload) -> Unit)? = null,
    speakerClaims: Map<String, SpeakerClaimRecord> = emptyMap(),
    onClaimSpeaker: (sourceId: String, personName: String, enrollVoiceprint: Boolean) -> Unit = { _, _, _ -> },
    allNodes: List<MobileKbNode> = emptyList(),
    onSelectGraphNode: ((MobileKbNode) -> Unit)? = null,
) {
    val colors = MemoWeaveTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var claimDialogSourceId by remember { mutableStateOf<String?>(null) }
    var claimDialogInitialName by remember { mutableStateOf("") }
    var claimDialogInitialEnroll by remember { mutableStateOf(true) }
    var claimDialogIsModify by remember { mutableStateOf(false) }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        contentColor = colors.textPrimary,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.border) },
        contentWindowInsets = { WindowInsets(0, 0, 0, 0) },
    ) {
        SyncDialogSystemBars(darkTheme = colors.isDark)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 20.dp, vertical = 10.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            when (target) {
                is TimelineDetailTarget.KbEntry -> {
                    val item = target.item
                    val isTodo = item.entry_type == "todo"
                    val isDone = item.todo_status == "done" || item.todo_status == "completed"
                    val isVoice = isVoiceTimelineItem(item)
                    val isBookmark = isVoiceBookmarkTimelineItem(item)
                    val isDecision = item.entry_type.equals("decision", ignoreCase = true)
                    val isMeeting = isMeetingTimelineItem(item)
                    val (badgeBg, badgeFg) = timelineEntryBadgeColors(item)
                    val localClaim = speakerClaims[item.id]
                    val resolvedSpeaker = resolveSpeakerDisplay(localClaim, extractSpeakerTrackMeta(item))
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Surface(shape = RoundedCornerShape(99.dp), color = badgeBg) {
                            Row(
                                modifier = Modifier.padding(horizontal = 9.dp, vertical = 3.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                if (isBookmark) {
                                    Icon(
                                        MemoWeaveIcons.StarFilled,
                                        contentDescription = null,
                                        tint = colors.amber,
                                        modifier = Modifier.size(12.dp),
                                    )
                                }
                                Text(
                                    timelineEntryBadgeLabel(item),
                                    style = MaterialTheme.typography.labelSmall.copy(color = badgeFg),
                                )
                            }
                        }
                        Text(
                            "${item.occurred_date} ${item.occurred_time} · ${sourceTypeLabel(item.source_type)}",
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.textMuted,
                        )
                        resolvedSpeaker?.let { sp ->
                            Surface(
                                shape = RoundedCornerShape(99.dp),
                                color = if (sp.isRemote) colors.indigoSoft else colors.brandSoft,
                            ) {
                                Text(
                                    sp.label,
                                    style = MaterialTheme.typography.labelSmall.copy(
                                        color = if (sp.isRemote) colors.indigo else colors.brandDark,
                                    ),
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                )
                            }
                            sp.claimBadge?.let { badge ->
                                SpeakerClaimStatusBadge(badge = badge, pending = sp.isPendingSync)
                            }
                        }
                    }
                    val cleanTitle = sanitizeDisplayText(item.title).ifEmpty { item.title.trim() }
                    val cleanBody = item.body.replace(Regex("\\[\\s*]|【\\s*】"), "").trim()
                    Text(cleanTitle, style = MaterialTheme.typography.titleLarge.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold))
                    if (cleanBody.isNotBlank()) {
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(12.dp),
                            color = colors.surfaceMuted,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Text(cleanBody, style = MaterialTheme.typography.bodyMedium, color = colors.textPrimary, modifier = Modifier.padding(14.dp))
                        }
                    }
                    val displayTags = visibleTimelineTags(item.tags)
                    if (displayTags.isNotEmpty()) {
                        LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            items(displayTags) { tag ->
                                Surface(shape = RoundedCornerShape(99.dp), color = colors.surfaceMuted) {
                                    Text("#$tag", style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary), modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp))
                                }
                            }
                        }
                    }
                    val linkedGraphNodes = remember(item, allNodes) {
                        if (allNodes.isEmpty()) emptyList()
                        else LocalCrossLinkEngine.findGraphNodesForTimelineEntry(item, allNodes, maxResults = 6)
                    }
                    if (linkedGraphNodes.isNotEmpty()) {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(
                                "关联知识节点 · ${linkedGraphNodes.size}",
                                style = MaterialTheme.typography.labelLarge.copy(
                                    color = colors.textSecondary,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                            )
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                linkedGraphNodes.forEach { node ->
                                    val badge = graphKindBadge(node.kind, colors)
                                    val chipBody: @Composable () -> Unit = {
                                        Row(
                                            modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                                        ) {
                                            Text(
                                                badge.label,
                                                style = MaterialTheme.typography.labelSmall.copy(
                                                    color = badge.fg,
                                                    fontWeight = FontWeight.SemiBold,
                                                ),
                                                maxLines = 1,
                                            )
                                            Text(
                                                node.label,
                                                style = MaterialTheme.typography.labelSmall.copy(
                                                    color = colors.textPrimary,
                                                    fontWeight = FontWeight.Medium,
                                                ),
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            if (onSelectGraphNode != null) {
                                                Icon(
                                                    MemoWeaveIcons.ChevronRight,
                                                    contentDescription = null,
                                                    tint = colors.textMuted,
                                                    modifier = Modifier.size(13.dp),
                                                )
                                            }
                                        }
                                    }
                                    if (onSelectGraphNode != null) {
                                        Surface(
                                            onClick = { onSelectGraphNode(node) },
                                            shape = RoundedCornerShape(99.dp),
                                            color = badge.bg,
                                            border = BorderStroke(1.dp, colors.border.copy(alpha = 0.7f)),
                                            modifier = Modifier.semantics {
                                                contentDescription = "跳转到${badge.label}「${node.label}」"
                                            },
                                            content = chipBody,
                                        )
                                    } else {
                                        Surface(
                                            shape = RoundedCornerShape(99.dp),
                                            color = badge.bg,
                                            border = BorderStroke(1.dp, colors.border.copy(alpha = 0.7f)),
                                            content = chipBody,
                                        )
                                    }
                                }
                            }
                        }
                    }
                    if (isVoice) {
                        OutlinedButton(
                            onClick = {
                                claimDialogSourceId = item.id
                                claimDialogInitialName = localClaim?.personName ?: resolvedSpeaker?.label.orEmpty()
                                claimDialogInitialEnroll = localClaim?.enrollVoiceprint ?: true
                                claimDialogIsModify = localClaim != null
                            },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                            shape = RoundedCornerShape(12.dp),
                            border = BorderStroke(1.dp, colors.brandBorder),
                            colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                        ) {
                            Icon(MemoWeaveIcons.Person, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(if (localClaim != null) "修改说话人" else "认领说话人")
                        }
                    }
                    if (!isTodo && onConvertToTodo != null && (isDecision || isMeeting || isBookmark)) {
                        OutlinedButton(
                            onClick = { onDismiss(); onConvertToTodo(cleanTitle, cleanBody) },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                            shape = RoundedCornerShape(12.dp),
                            border = BorderStroke(1.dp, colors.brandBorder),
                            colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                        ) {
                            Icon(MemoWeaveIcons.CheckCircle, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("转为待办")
                        }
                    }
                    if (isTodo) {
                        Button(
                            onClick = { onToggleTodoKb(item, !isDone); onDismiss() },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                            shape = RoundedCornerShape(12.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
                        ) {
                            Icon(MemoWeaveIcons.CheckCircle, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(if (isDone) "重新打开待办" else "标记为已完成")
                        }
                    }
                    val sharePayload = remember(item, resolvedSpeaker, linkedGraphNodes) {
                        MobileShareFormatter.formatKbEntry(
                            item = item,
                            speakerLabel = resolvedSpeaker?.label,
                            linkedNodeLabels = linkedGraphNodes.map { it.label },
                        )
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = { onCopyText(sharePayload.text) },
                            modifier = Modifier.weight(1f).heightIn(min = 42.dp),
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                            shape = RoundedCornerShape(10.dp),
                        ) {
                            Icon(MemoWeaveIcons.Copy, contentDescription = null, modifier = Modifier.size(15.dp))
                            Spacer(Modifier.width(5.dp))
                            Text("复制摘要", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        if (onSharePayload != null) {
                            OutlinedButton(
                                onClick = { onSharePayload(sharePayload) },
                                modifier = Modifier.weight(1f).heightIn(min = 42.dp),
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                                shape = RoundedCornerShape(10.dp),
                                border = BorderStroke(1.dp, colors.brandBorder),
                                colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                            ) {
                                Icon(MemoWeaveIcons.Share, contentDescription = null, modifier = Modifier.size(15.dp))
                                Spacer(Modifier.width(5.dp))
                                Text("分享", maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = { onDismiss(); onEditKb(item) },
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                            shape = RoundedCornerShape(10.dp),
                        ) {
                            Icon(MemoWeaveIcons.Edit, contentDescription = null, modifier = Modifier.size(15.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("编辑", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        OutlinedButton(
                            onClick = { onToggleArchiveKb(item, !item.archived); onDismiss() },
                            modifier = Modifier.weight(1.1f),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                            shape = RoundedCornerShape(10.dp),
                        ) {
                            Icon(MemoWeaveIcons.Archive, contentDescription = null, modifier = Modifier.size(15.dp))
                            Spacer(Modifier.width(4.dp))
                            Text(if (item.archived) "取消归档" else "归档", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        OutlinedButton(
                            onClick = { onDeleteKb(item); onDismiss() },
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                            shape = RoundedCornerShape(10.dp),
                            colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.liveRed),
                            border = BorderStroke(1.dp, colors.liveRedBorder),
                        ) {
                            Icon(MemoWeaveIcons.Trash, contentDescription = null, modifier = Modifier.size(15.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("删除", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
                is TimelineDetailTarget.DesktopEvent -> {
                    Text("电脑工作事件 · ${target.timeLabel}", style = MaterialTheme.typography.labelMedium, color = colors.cyan)
                    Text(target.title, style = MaterialTheme.typography.titleLarge.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold))
                    target.summary?.takeIf { it.isNotBlank() }?.let { body ->
                        Surface(modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(12.dp), color = colors.surfaceMuted) {
                            Text(body, style = MaterialTheme.typography.bodyMedium, color = colors.textPrimary, modifier = Modifier.padding(14.dp))
                        }
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = { onCopyText(listOfNotNull(target.title, target.summary).joinToString("\n")); onDismiss() },
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                        ) { Text("复制内容", maxLines = 1, overflow = TextOverflow.Ellipsis) }
                        if (onSharePayload != null) {
                            OutlinedButton(
                                onClick = {
                                    onSharePayload(
                                        MobileShareFormatter.formatDesktopEvent(
                                            title = target.title,
                                            summary = target.summary,
                                            timeLabel = target.timeLabel,
                                        ),
                                    )
                                },
                                modifier = Modifier.weight(0.85f),
                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                                border = BorderStroke(1.dp, colors.brandBorder),
                                colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                            ) {
                                Icon(MemoWeaveIcons.Share, contentDescription = null, modifier = Modifier.size(15.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("分享", maxLines = 1)
                            }
                        }
                        Button(
                            onClick = { onDismiss(); onAddFollowupNote(target.title, target.summary.orEmpty()) },
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
                        ) { Text("补充手记", maxLines = 1, overflow = TextOverflow.Ellipsis) }
                    }
                }
                is TimelineDetailTarget.DesktopTask -> {
                    val parsed = parseTaskHeadline(target.task.title)
                    Text(
                        if (target.done) "已完成待办" else "电脑同步待办",
                        style = MaterialTheme.typography.labelMedium,
                        color = if (target.done) colors.green else colors.amberText,
                    )
                    Text(parsed.headline, style = MaterialTheme.typography.titleLarge.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold))
                    parsed.meta?.let { Text("相关人员/日期：$it", style = MaterialTheme.typography.bodySmall, color = colors.textSecondary) }
                    target.task.due_display?.takeIf { it.isNotBlank() }?.let { Text("截止：$it", style = MaterialTheme.typography.bodySmall, color = colors.amberText) }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            onClick = { onToggleDesktopTask(target.task); onDismiss() },
                            modifier = Modifier.weight(1.2f),
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 10.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
                        ) { Text(if (target.done) "标记待处理" else "标记完成", maxLines = 1, overflow = TextOverflow.Ellipsis) }
                        if (onSharePayload != null) {
                            OutlinedButton(
                                onClick = {
                                    onSharePayload(
                                        MobileShareFormatter.formatDesktopTask(target.task, target.done),
                                    )
                                },
                                modifier = Modifier.weight(0.85f),
                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                                border = BorderStroke(1.dp, colors.brandBorder),
                                colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                            ) {
                                Icon(MemoWeaveIcons.Share, contentDescription = null, modifier = Modifier.size(15.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("分享", maxLines = 1)
                            }
                        }
                        OutlinedButton(
                            onClick = { onDismiss(); onAddFollowupNote(parsed.headline, "来自待办：${target.task.title}") },
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                        ) { Text("转为笔记", maxLines = 1, overflow = TextOverflow.Ellipsis) }
                    }
                }
                is TimelineDetailTarget.LocalAudio -> {
                    val localClaim = speakerClaims[target.sourceId]
                    Text("本机加密录音 · ${target.statusLabel}", style = MaterialTheme.typography.labelMedium, color = colors.brand)
                    Text("时间 ${target.timeLabel}${target.durationText}", style = MaterialTheme.typography.titleLarge.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold))
                    localClaim?.let { claim ->
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Surface(shape = RoundedCornerShape(99.dp), color = colors.brandSoft) {
                                Text(
                                    claim.personName,
                                    style = MaterialTheme.typography.labelSmall.copy(color = colors.brandDark),
                                    modifier = Modifier.padding(horizontal = 9.dp, vertical = 3.dp),
                                )
                            }
                            SpeakerClaimStatusBadge(
                                badge = if (claim.pending) "已认领 · 待同步" else "已认领 · 已同步",
                                pending = claim.pending,
                            )
                        }
                    }
                    target.offlineDraftText?.takeIf { it.isNotBlank() }?.let { draftBody ->
                        Surface(shape = RoundedCornerShape(99.dp), color = colors.indigoSoft) {
                            Text(
                                OFFLINE_DRAFT_BADGE,
                                style = MaterialTheme.typography.labelSmall.copy(color = colors.indigo),
                                modifier = Modifier.padding(horizontal = 9.dp, vertical = 3.dp),
                            )
                        }
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(12.dp),
                            color = colors.surfaceMuted,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Text(draftBody, style = MaterialTheme.typography.bodyMedium, color = colors.textPrimary, modifier = Modifier.padding(14.dp))
                        }
                        OutlinedButton(
                            onClick = { onCopyText(draftBody) },
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(10.dp),
                        ) { Text("复制草稿文本") }
                    }
                    Text(
                        if (target.onPhone) "原始加密音频已保存在本机，连接电脑后自动上传转写。" else "原音已不在本机，仅保留电脑回执记录。",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.textSecondary,
                    )
                    OutlinedButton(
                        onClick = {
                            claimDialogSourceId = target.sourceId
                            claimDialogInitialName = localClaim?.personName.orEmpty()
                            claimDialogInitialEnroll = localClaim?.enrollVoiceprint ?: true
                            claimDialogIsModify = localClaim != null
                        },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(1.dp, colors.brandBorder),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                    ) {
                        Icon(MemoWeaveIcons.Person, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(if (localClaim != null) "修改说话人" else "认领说话人")
                    }
                    if (onSharePayload != null) {
                        OutlinedButton(
                            onClick = {
                                onSharePayload(
                                    MobileShareFormatter.formatLocalAudio(
                                        timeLabel = target.timeLabel,
                                        durationText = target.durationText,
                                        statusLabel = target.statusLabel,
                                        speakerLabel = localClaim?.personName,
                                        offlineDraftText = target.offlineDraftText,
                                    ),
                                )
                            },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 42.dp),
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, colors.brandBorder),
                            colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                        ) {
                            Icon(MemoWeaveIcons.Share, contentDescription = null, modifier = Modifier.size(15.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("分享此段录音摘要")
                        }
                    }
                    Button(
                        onClick = { onDismiss(); onAddFollowupNote("录音笔记（${target.timeLabel}）", "") },
                        modifier = Modifier.fillMaxWidth(),
                        colors = ButtonDefaults.buttonColors(containerColor = colors.brand, contentColor = colors.onBrand),
                    ) { Text("为此段录音补充文字笔记") }
                }
            }
        }
    }

    claimDialogSourceId?.let { sid ->
        SpeakerClaimDialog(
            initialName = claimDialogInitialName,
            initialEnrollVoiceprint = claimDialogInitialEnroll,
            isModify = claimDialogIsModify,
            onDismiss = { claimDialogSourceId = null },
            onConfirm = { name, enroll ->
                claimDialogSourceId = null
                onClaimSpeaker(sid, name, enroll)
            },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VoiceBookmarkDetailSheet(
    bookmark: VoiceBookmark,
    zone: ZoneId,
    correlatedMoment: VoiceBookmarkMomentTarget?,
    onSave: (category: String, label: String, note: String) -> Unit,
    onJumpToTranscript: (MobileTimelineItem) -> Unit,
    onJumpToLocalAudio: (LocalTimelineRow) -> Unit,
    onConvertToTodo: (title: String, body: String) -> Unit,
    onConvertToNote: (title: String, body: String) -> Unit,
    onDelete: () -> Unit,
    onDismiss: () -> Unit,
    onSharePayload: ((FormattedSharePayload) -> Unit)? = null,
) {
    val colors = MemoWeaveTheme.colors
    val focusManager = LocalFocusManager.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val offsetStr = remember(bookmark.offsetMs) { formatBookmarkOffset(bookmark.offsetMs) }
    val clockStr = remember(bookmark.createdMs, zone) {
        runCatching {
            Instant.ofEpochMilli(bookmark.createdMs).atZone(zone).format(DateTimeFormatter.ofPattern("HH:mm:ss"))
        }.getOrDefault("")
    }

    var selectedCategory by remember(bookmark.id) { mutableStateOf(bookmark.categoryEnum) }
    var labelText by remember(bookmark.id) { mutableStateOf(bookmark.label) }
    var noteText by remember(bookmark.id) { mutableStateOf(bookmark.note) }
    val isDirty = selectedCategory != bookmark.categoryEnum ||
        labelText.trim() != bookmark.label.trim() ||
        noteText.trim() != bookmark.note.trim()

    fun buildPrefillTitle(): String {
        val edited = labelText.trim()
        return if (edited.isNotEmpty()) edited else formatVoiceBookmarkCardTitle(bookmark)
    }

    fun buildPrefillBody(): String = buildString {
        val noteClean = noteText.trim()
        if (noteClean.isNotEmpty()) {
            append(noteClean)
            append("\n")
        }
        append("语音重点（偏移 $offsetStr")
        if (clockStr.isNotEmpty()) append(" · $clockStr")
        append("）")
        when (correlatedMoment) {
            is VoiceBookmarkMomentTarget.SyncedTranscript -> {
                correlatedMoment.matchedExcerpt?.takeIf { it.isNotBlank() }?.let { excerpt ->
                    append("\n关联转写：")
                    append(excerpt)
                }
            }
            is VoiceBookmarkMomentTarget.LocalRecording -> {
                correlatedMoment.draftText?.takeIf { it.isNotBlank() }?.let { draft ->
                    append("\n录音草稿：")
                    append(draft.take(120))
                }
            }
            null -> Unit
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        contentColor = colors.textPrimary,
        dragHandle = { BottomSheetDefaults.DragHandle(color = colors.border) },
        contentWindowInsets = { WindowInsets(0, 0, 0, 0) },
    ) {
        SyncDialogSystemBars(darkTheme = colors.isDark)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp, vertical = 8.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        MemoWeaveIcons.StarFilled,
                        contentDescription = null,
                        tint = colors.amber,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        "语音重点标记",
                        style = MaterialTheme.typography.titleLarge.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                    )
                }
                Surface(
                    shape = RoundedCornerShape(99.dp),
                    color = colors.amberSurface,
                    border = BorderStroke(1.dp, colors.amberBorder),
                ) {
                    Text(
                        if (clockStr.isNotEmpty()) "$offsetStr · $clockStr" else offsetStr,
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontFeatureSettings = "tnum",
                            fontWeight = FontWeight.SemiBold,
                            color = colors.amberText,
                        ),
                        modifier = Modifier.padding(horizontal = 9.dp, vertical = 3.dp),
                        maxLines = 1,
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                VoiceBookmarkCategory.entries.forEach { cat ->
                    val selected = selectedCategory == cat
                    val (catBg, catFg) = voiceBookmarkCategoryColors(cat)
                    Surface(
                        onClick = {
                            labelText = resolveBookmarkLabelOnCategorySwitch(
                                currentLabel = labelText,
                                previousCategory = selectedCategory,
                                nextCategory = cat,
                                offsetMs = bookmark.offsetMs,
                            )
                            selectedCategory = cat
                        },
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = 36.dp)
                            .semantics { contentDescription = "分类：${cat.label}${if (selected) "，已选中" else ""}" },
                        shape = RoundedCornerShape(10.dp),
                        color = if (selected) catBg else colors.surfaceMuted,
                        border = BorderStroke(1.dp, if (selected) catFg.copy(alpha = 0.55f) else colors.border),
                    ) {
                        Box(
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 7.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = cat.label,
                                style = MaterialTheme.typography.labelMedium.copy(
                                    color = if (selected) catFg else colors.textSecondary,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                ),
                                maxLines = 1,
                                softWrap = false,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }

            when (correlatedMoment) {
                is VoiceBookmarkMomentTarget.SyncedTranscript -> {
                    val cleanTitle = sanitizeDisplayText(correlatedMoment.item.title)
                        .ifEmpty { correlatedMoment.item.title.trim() }
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.surfaceMuted,
                        border = BorderStroke(1.dp, colors.brandBorder),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Surface(shape = RoundedCornerShape(99.dp), color = colors.brandSoft) {
                                    Text(
                                        "已关联电脑转写",
                                        style = MaterialTheme.typography.labelSmall.copy(
                                            color = colors.brandDark,
                                            fontWeight = FontWeight.SemiBold,
                                        ),
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                    )
                                }
                                Text(
                                    correlatedMoment.item.occurred_time,
                                    style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                                    color = colors.textMuted,
                                )
                            }
                            Text(
                                cleanTitle,
                                style = MaterialTheme.typography.titleSmall.copy(
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            correlatedMoment.matchedExcerpt?.takeIf { it.isNotBlank() }?.let { excerpt ->
                                Text(
                                    excerpt,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.textSecondary,
                                    maxLines = 3,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            Button(
                                onClick = {
                                    onDismiss()
                                    onJumpToTranscript(correlatedMoment.item)
                                },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 42.dp),
                                shape = RoundedCornerShape(10.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = colors.brand,
                                    contentColor = colors.onBrand,
                                ),
                            ) {
                                Text("定位到关联转写", maxLines = 1)
                            }
                        }
                    }
                }
                is VoiceBookmarkMomentTarget.LocalRecording -> {
                    val row = correlatedMoment.row
                    val recClock = row.occurred?.atZone(zone)?.format(DateTimeFormatter.ofPattern("HH:mm:ss"))
                        ?: "本机录音"
                    val recDur = formatSegmentDuration(row.durationMs)
                    val recStatus = when {
                        row.processed -> "电脑已整理"
                        row.onComputer -> "电脑已保存"
                        else -> "本机已加密保存"
                    }
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.surfaceMuted,
                        border = BorderStroke(1.dp, colors.brandBorder),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Surface(shape = RoundedCornerShape(99.dp), color = colors.brandSoft) {
                                    Text(
                                        "已关联本机录音",
                                        style = MaterialTheme.typography.labelSmall.copy(
                                            color = colors.brandDark,
                                            fontWeight = FontWeight.SemiBold,
                                        ),
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                    )
                                }
                                Text(
                                    recStatus,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.textMuted,
                                )
                            }
                            Text(
                                "录音时间 $recClock$recDur",
                                style = MaterialTheme.typography.titleSmall.copy(
                                    fontWeight = FontWeight.SemiBold,
                                    fontFeatureSettings = "tnum",
                                    color = colors.textPrimary,
                                ),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            correlatedMoment.draftText?.takeIf { it.isNotBlank() }?.let { draft ->
                                Text(
                                    draft,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.textSecondary,
                                    maxLines = 3,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            Button(
                                onClick = {
                                    onDismiss()
                                    onJumpToLocalAudio(row)
                                },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 42.dp),
                                shape = RoundedCornerShape(10.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = colors.brand,
                                    contentColor = colors.onBrand,
                                ),
                            ) {
                                Text("定位到关联录音", maxLines = 1)
                            }
                        }
                    }
                }
                null -> {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                        color = colors.surfaceMuted,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Text(
                            "暂未匹配到同一时段的录音或转写，仍可编辑备注、转为待办或手记。",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.textSecondary,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        )
                    }
                }
            }

            OutlinedTextField(
                value = labelText,
                onValueChange = { labelText = it },
                label = { Text("标记标题") },
                placeholder = { Text("例如：下周评审前完成架构确认") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Down) }),
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )
            OutlinedTextField(
                value = noteText,
                onValueChange = { noteText = it },
                label = { Text("补充备注") },
                placeholder = { Text("记下现场上下文、决策理由或待跟进事项…") },
                minLines = 2,
                maxLines = 5,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(
                    onDone = {
                        focusManager.clearFocus()
                        if (isDirty) {
                            onSave(selectedCategory.key, labelText, noteText)
                        }
                    },
                ),
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )

            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { onSave(selectedCategory.key, labelText, noteText) },
                    enabled = isDirty,
                    modifier = Modifier.weight(1.4f).heightIn(min = 44.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.brand,
                        contentColor = colors.onBrand,
                        disabledContainerColor = colors.disabledContainer,
                        disabledContentColor = colors.disabledContent,
                    ),
                ) {
                    Text(if (isDirty) "保存修改" else "当前内容已保存", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (onSharePayload != null) {
                    OutlinedButton(
                        onClick = {
                            val previewBookmark = bookmark.copy(
                                category = selectedCategory.key,
                                label = labelText.trim().ifEmpty { bookmark.label },
                                note = noteText.trim(),
                            )
                            onSharePayload(
                                MobileShareFormatter.formatVoiceBookmark(
                                    bookmark = previewBookmark,
                                    zone = zone,
                                    correlatedMoment = correlatedMoment,
                                ),
                            )
                        },
                        modifier = Modifier.weight(0.9f).heightIn(min = 44.dp),
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(1.dp, colors.brandBorder),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                    ) {
                        Icon(MemoWeaveIcons.Share, contentDescription = null, modifier = Modifier.size(15.dp))
                        Spacer(Modifier.width(5.dp))
                        Text("分享", maxLines = 1)
                    }
                }
            }

            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = {
                        onDismiss()
                        onConvertToTodo(buildPrefillTitle(), buildPrefillBody())
                    },
                    modifier = Modifier.weight(1.1f).heightIn(min = 42.dp),
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, colors.brandBorder),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.brandDark),
                ) {
                    Text("转为待办", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                OutlinedButton(
                    onClick = {
                        onDismiss()
                        onConvertToNote(buildPrefillTitle(), buildPrefillBody())
                    },
                    modifier = Modifier.weight(1.1f).heightIn(min = 42.dp),
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                    shape = RoundedCornerShape(10.dp),
                ) {
                    Text("转为手记", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                OutlinedButton(
                    onClick = {
                        onDismiss()
                        onDelete()
                    },
                    modifier = Modifier.weight(0.9f).heightIn(min = 42.dp),
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.liveRed),
                    border = BorderStroke(1.dp, colors.liveRedBorder),
                ) {
                    Text("删除", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}
