package memoweave.ui.graph

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.sync.SmartArchiveCandidate
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SmartArchivePreviewSheet(
    loading: Boolean,
    applying: Boolean,
    candidates: List<SmartArchiveCandidate>,
    offlineFallback: Boolean,
    onConfirmArchive: (List<SmartArchiveCandidate>) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var selectedKeys by remember(candidates) {
        mutableStateOf(candidates.map { "${it.kind}:${it.id}" }.toSet())
    }
    val selectedCandidates = remember(candidates, selectedKeys) {
        candidates.filter { "${it.kind}:${it.id}" in selectedKeys }
    }
    val allSelected = candidates.isNotEmpty() && selectedKeys.size == candidates.size

    ModalBottomSheet(
        onDismissRequest = { if (!applying) onDismiss() },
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
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        "智能归档建议",
                        style = MaterialTheme.typography.titleLarge.copy(
                            color = colors.textPrimary,
                            fontWeight = FontWeight.SemiBold,
                        ),
                    )
                    Text(
                        if (offlineFallback) {
                            "当前基于本机缓存严格筛选，确认后归档并在连上电脑时同步。"
                        } else {
                            "请勾选要归档的项目，确认后才会执行（可随时在「已归档」恢复）。"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textMuted,
                    )
                }
                if (!loading && candidates.isNotEmpty()) {
                    TextButton(
                        onClick = {
                            selectedKeys = if (allSelected) {
                                emptySet()
                            } else {
                                candidates.map { "${it.kind}:${it.id}" }.toSet()
                            }
                        },
                        enabled = !applying,
                    ) {
                        Text(
                            if (allSelected) "取消全选" else "全选",
                            style = MaterialTheme.typography.labelMedium.copy(
                                color = colors.brand,
                                fontWeight = FontWeight.SemiBold,
                            ),
                        )
                    }
                }
            }

            when {
                loading -> {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 28.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(28.dp),
                            strokeWidth = 2.5.dp,
                            color = colors.brand,
                        )
                        Text(
                            "正在扫描历史项目与已结项内容…",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.textSecondary,
                        )
                    }
                    OutlinedButton(
                        onClick = onDismiss,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp),
                        shape = RoundedCornerShape(12.dp),
                    ) { Text("取消") }
                }
                candidates.isEmpty() -> {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(14.dp),
                        color = colors.surfaceMuted,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(22.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Box(
                                Modifier.size(40.dp).clip(CircleShape).background(colors.brandSoft),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    MemoWeaveIcons.Archive,
                                    contentDescription = null,
                                    tint = colors.brand,
                                    modifier = Modifier.size(20.dp),
                                )
                            }
                            Text(
                                "当前暂无建议归档的历史项目或已结项内容",
                                style = MaterialTheme.typography.titleSmall.copy(
                                    color = colors.textPrimary,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                            )
                            Text(
                                "活跃进行中的工作记录会保持在当前视图，不会被误归档。",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                            )
                        }
                    }
                    Button(
                        onClick = onDismiss,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp),
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.brand,
                            contentColor = colors.onBrand,
                        ),
                    ) { Text("关闭") }
                }
                else -> {
                    LazyColumn(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 360.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(candidates, key = { "${it.kind}:${it.id}" }) { candidate ->
                            val key = "${candidate.kind}:${candidate.id}"
                            val checked = key in selectedKeys
                            Surface(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(12.dp))
                                    .clickable(enabled = !applying) {
                                        selectedKeys = if (checked) selectedKeys - key else selectedKeys + key
                                    },
                                shape = RoundedCornerShape(12.dp),
                                color = if (checked) colors.surfaceMuted else colors.surface,
                                border = BorderStroke(1.dp, if (checked) colors.brandBorder else colors.border),
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 10.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.Top,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Checkbox(
                                        checked = checked,
                                        onCheckedChange = { next ->
                                            if (!applying) {
                                                selectedKeys = if (next) selectedKeys + key else selectedKeys - key
                                            }
                                        },
                                        colors = CheckboxDefaults.colors(
                                            checkedColor = colors.brand,
                                            checkmarkColor = colors.onBrand,
                                            uncheckedColor = colors.textMuted,
                                        ),
                                        modifier = Modifier.size(24.dp).padding(top = 2.dp),
                                    )
                                    Column(
                                        modifier = Modifier.weight(1f),
                                        verticalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        Row(
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            Surface(
                                                shape = RoundedCornerShape(99.dp),
                                                color = if (candidate.kind == "timeline") colors.cyanSoft else colors.brandSoft,
                                            ) {
                                                Text(
                                                    if (candidate.kind == "timeline") "时间线" else "节点",
                                                    style = MaterialTheme.typography.labelSmall.copy(
                                                        color = if (candidate.kind == "timeline") colors.cyan else colors.brandDark,
                                                        fontWeight = FontWeight.SemiBold,
                                                    ),
                                                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                                )
                                            }
                                            Surface(
                                                shape = RoundedCornerShape(99.dp),
                                                color = colors.amberSurface,
                                            ) {
                                                Text(
                                                    candidate.bucket,
                                                    style = MaterialTheme.typography.labelSmall.copy(color = colors.amberText),
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis,
                                                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                                )
                                            }
                                        }
                                        Text(
                                            candidate.title,
                                            style = MaterialTheme.typography.titleSmall.copy(
                                                color = colors.textPrimary,
                                                fontWeight = FontWeight.SemiBold,
                                            ),
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        Text(
                                            candidate.reason,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.textSecondary,
                                        )
                                    }
                                }
                            }
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        OutlinedButton(
                            onClick = onDismiss,
                            enabled = !applying,
                            modifier = Modifier.weight(1f).heightIn(min = 46.dp),
                            shape = RoundedCornerShape(12.dp),
                        ) { Text("取消") }
                        Button(
                            onClick = { onConfirmArchive(selectedCandidates) },
                            enabled = selectedCandidates.isNotEmpty() && !applying,
                            modifier = Modifier.weight(1.4f).heightIn(min = 46.dp),
                            shape = RoundedCornerShape(12.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = colors.brand,
                                contentColor = colors.onBrand,
                            ),
                        ) {
                            Text(
                                if (applying) "正在归档…" else "确认归档 (${selectedCandidates.size} 项)",
                                fontWeight = FontWeight.SemiBold,
                            )
                        }
                    }
                }
            }
        }
    }
}
