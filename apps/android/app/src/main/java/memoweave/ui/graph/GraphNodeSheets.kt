package memoweave.ui.graph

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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.syncwire.MobileKbEdge
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.LocalCrossLinkEngine
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars
import memoweave.ui.timeline.timelineEntryBadgeLabel

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GraphNodeDetailSheet(
    node: MobileKbNode,
    allNodes: List<MobileKbNode>,
    allEdges: List<MobileKbEdge>,
    timelineEntries: List<MobileTimelineItem>,
    onJumpToNode: (MobileKbNode) -> Unit,
    onEdit: (MobileKbNode) -> Unit,
    onToggleArchive: (MobileKbNode, Boolean) -> Unit,
    onDelete: (MobileKbNode) -> Unit,
    onDismiss: () -> Unit,
    onOpenTimelineEntry: ((MobileTimelineItem) -> Unit)? = null,
) {
    val colors = MemoWeaveTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val badge = graphKindBadge(node.kind, colors)
    val nodeMap = remember(allNodes) { allNodes.associateBy { it.id } }
    val neighbors = remember(node.id, allEdges, nodeMap) {
        allEdges.mapNotNull { edge ->
            val targetId = when {
                edge.from == node.id -> edge.to
                edge.to == node.id -> edge.from
                else -> null
            } ?: return@mapNotNull null
            val target = nodeMap[targetId] ?: return@mapNotNull null
            Triple(edge, target, graphRelationLabel(edge.relation_label, edge.relation))
        }.distinctBy { "${it.second.id}:${it.third}" }
    }
    val linkedEvents = remember(node, timelineEntries) {
        LocalCrossLinkEngine.findTimelineEntriesForGraphNode(node, timelineEntries, maxResults = 8)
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
                .navigationBarsPadding()
                .padding(horizontal = 20.dp, vertical = 10.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Surface(shape = RoundedCornerShape(99.dp), color = badge.bg) {
                    Text(badge.label, style = MaterialTheme.typography.labelSmall.copy(color = badge.fg, fontWeight = FontWeight.SemiBold), modifier = Modifier.padding(horizontal = 9.dp, vertical = 3.dp))
                }
                if (node.verified) {
                    Surface(shape = RoundedCornerShape(99.dp), color = colors.greenSurface) {
                        Text("已核对", style = MaterialTheme.typography.labelSmall.copy(color = colors.green), modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp))
                    }
                }
                if (node.archived) {
                    Surface(shape = RoundedCornerShape(99.dp), color = colors.surfaceMuted) {
                        Text("已归档", style = MaterialTheme.typography.labelSmall.copy(color = colors.textMuted), modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp))
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(node.label, style = MaterialTheme.typography.titleLarge.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold))
                node.role?.takeIf { it.isNotBlank() }?.let { role ->
                    Text(role, style = MaterialTheme.typography.bodySmall, color = colors.textSecondary)
                }
            }

            if (node.summary.isNotBlank()) {
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = colors.surfaceMuted,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Text(node.summary, style = MaterialTheme.typography.bodyMedium, color = colors.textPrimary, modifier = Modifier.padding(14.dp))
                }
            }

            if (node.aliases.isNotEmpty() || node.tags.isNotEmpty()) {
                LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(node.aliases) { alias ->
                        Surface(shape = RoundedCornerShape(99.dp), color = colors.indigoSoft) {
                            Text("别名：$alias", style = MaterialTheme.typography.labelSmall.copy(color = colors.indigo), modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp))
                        }
                    }
                    items(node.tags) { tag ->
                        Surface(shape = RoundedCornerShape(99.dp), color = colors.surfaceMuted) {
                            Text("#$tag", style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary), modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp))
                        }
                    }
                }
            }

            if (neighbors.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("关联节点 · ${neighbors.size}", style = MaterialTheme.typography.labelLarge.copy(color = colors.textSecondary, fontWeight = FontWeight.SemiBold))
                    neighbors.take(10).forEach { (edge, neighbor, relLabel) ->
                        val nBadge = graphKindBadge(neighbor.kind, colors)
                        Surface(
                            onClick = { onJumpToNode(neighbor) },
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(12.dp),
                            color = colors.surfaceMuted,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Surface(shape = RoundedCornerShape(99.dp), color = nBadge.bg) {
                                    Text(nBadge.label, style = MaterialTheme.typography.labelSmall.copy(color = nBadge.fg), modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp))
                                }
                                Text(neighbor.label, style = MaterialTheme.typography.bodyMedium.copy(color = colors.textPrimary, fontWeight = FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                Text(
                                    if (edge.count > 1) "$relLabel ×${edge.count}" else relLabel,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = colors.textMuted,
                                )
                                Icon(MemoWeaveIcons.ChevronRight, contentDescription = null, tint = colors.textMuted, modifier = Modifier.size(15.dp))
                            }
                        }
                    }
                }
            }

            if (linkedEvents.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        "本地关联记录 · ${linkedEvents.size}",
                        style = MaterialTheme.typography.labelLarge.copy(color = colors.textSecondary, fontWeight = FontWeight.SemiBold),
                    )
                    linkedEvents.forEach { hit ->
                        val ev = hit.item
                        val cardContent: @Composable () -> Unit = {
                            Row(
                                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 9.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        Surface(shape = RoundedCornerShape(99.dp), color = colors.brandSoft) {
                                            Text(
                                                timelineEntryBadgeLabel(ev),
                                                style = MaterialTheme.typography.labelSmall.copy(color = colors.brandDark),
                                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                                                maxLines = 1,
                                            )
                                        }
                                        Text(
                                            "${ev.occurred_date} ${ev.occurred_time} · ${hit.matchedVia}",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = colors.textMuted,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                    Text(
                                        ev.title,
                                        style = MaterialTheme.typography.bodyMedium.copy(
                                            color = colors.textPrimary,
                                            fontWeight = FontWeight.Medium,
                                        ),
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                                if (onOpenTimelineEntry != null) {
                                    Icon(
                                        MemoWeaveIcons.ChevronRight,
                                        contentDescription = null,
                                        tint = colors.textMuted,
                                        modifier = Modifier.size(15.dp),
                                    )
                                }
                            }
                        }
                        if (onOpenTimelineEntry != null) {
                            Surface(
                                onClick = { onOpenTimelineEntry(ev) },
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .semantics { contentDescription = "打开关联记录：${ev.title}" },
                                shape = RoundedCornerShape(12.dp),
                                color = colors.surfaceMuted,
                                border = BorderStroke(1.dp, colors.border),
                                content = cardContent,
                            )
                        } else {
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(12.dp),
                                color = colors.surfaceMuted,
                                border = BorderStroke(1.dp, colors.border),
                                content = cardContent,
                            )
                        }
                    }
                }
            }

            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = { onDismiss(); onEdit(node) },
                    modifier = Modifier.weight(1f),
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                    shape = RoundedCornerShape(10.dp),
                ) {
                    Icon(MemoWeaveIcons.Edit, contentDescription = null, modifier = Modifier.size(15.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("编辑", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                OutlinedButton(
                    onClick = { onToggleArchive(node, !node.archived); onDismiss() },
                    modifier = Modifier.weight(1.1f),
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 10.dp),
                    shape = RoundedCornerShape(10.dp),
                ) {
                    Icon(MemoWeaveIcons.Archive, contentDescription = null, modifier = Modifier.size(15.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(if (node.archived) "取消归档" else "归档", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                OutlinedButton(
                    onClick = { onDelete(node); onDismiss() },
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
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GraphNodeEditorSheet(
    editing: MobileKbNode?,
    paired: Boolean,
    onSave: (kind: String, title: String, summary: String, tags: List<String>, aliases: List<String>, role: String?) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val focusManager = LocalFocusManager.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var kind by remember(editing) { mutableStateOf(editing?.kind?.takeIf { k -> GRAPH_EDITABLE_KINDS.any { it.first == k } } ?: "project") }
    var title by remember(editing) { mutableStateOf(editing?.label ?: "") }
    var summary by remember(editing) { mutableStateOf(editing?.summary ?: "") }
    var role by remember(editing) { mutableStateOf(editing?.role ?: "") }
    var aliasesText by remember(editing) { mutableStateOf(editing?.aliases?.joinToString(", ") ?: "") }
    var tagsText by remember(editing) { mutableStateOf(editing?.tags?.joinToString(", ") ?: "") }
    var error by remember { mutableStateOf<String?>(null) }

    fun submitNode() {
        val t = title.trim()
        if (t.isEmpty()) {
            error = "请输入节点名称"
            return
        }
        val aliases = aliasesText.split(",", "，").map { it.trim() }.filter { it.isNotEmpty() }
        val tags = tagsText.split(",", "，", " ").map { it.trim().removePrefix("#") }.filter { it.isNotEmpty() }
        onSave(kind, t, summary.trim(), tags, aliases, role.trim().takeIf { it.isNotEmpty() })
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
                if (editing == null) "新建知识节点" else "编辑知识节点",
                style = MaterialTheme.typography.titleLarge.copy(color = colors.textPrimary, fontWeight = FontWeight.SemiBold),
            )
            LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(GRAPH_EDITABLE_KINDS, key = { it.first }) { (code, label) ->
                    val selected = kind == code
                    Surface(
                        onClick = { kind = code },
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
                            modifier = Modifier.padding(horizontal = 13.dp, vertical = 7.dp),
                        )
                    }
                }
            }
            OutlinedTextField(
                value = title,
                onValueChange = { title = it; error = null },
                label = { Text("节点名称") },
                placeholder = { Text("例如：阿波罗重构 / 林知微") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Down) }),
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )
            if (kind == "person") {
                OutlinedTextField(
                    value = role,
                    onValueChange = { role = it },
                    label = { Text("角色 / 身份") },
                    placeholder = { Text("例如：产品负责人") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                    keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Down) }),
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                )
            }
            OutlinedTextField(
                value = summary,
                onValueChange = { summary = it },
                label = { Text("摘要与背景") },
                placeholder = { Text("补充核心目标、决定或职责…") },
                minLines = 2,
                maxLines = 5,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = aliasesText,
                    onValueChange = { aliasesText = it },
                    label = { Text("别名") },
                    placeholder = { Text("知微, Apollo") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                    keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Next) }),
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(12.dp),
                )
                OutlinedTextField(
                    value = tagsText,
                    onValueChange = { tagsText = it },
                    label = { Text("标签") },
                    placeholder = { Text("核心, Q4") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { submitNode() }),
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(12.dp),
                )
            }
            error?.let { Text(it, color = colors.amberText, style = MaterialTheme.typography.bodySmall) }
            if (!paired) {
                Text(
                    "离线节点已安全保存在本机，连上电脑后自动同步",
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.textMuted,
                )
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedButton(onClick = onDismiss, modifier = Modifier.weight(1f).heightIn(min = 46.dp), shape = RoundedCornerShape(12.dp)) {
                    Text("取消", maxLines = 1)
                }
                Button(
                    onClick = { submitNode() },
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
