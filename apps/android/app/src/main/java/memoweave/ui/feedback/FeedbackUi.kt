package memoweave.ui.feedback

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars

@Composable
fun FeedbackSettingsCard(
    onOpenFeedback: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    "用户体验反馈",
                    style = MaterialTheme.typography.titleMedium.copy(
                        fontWeight = FontWeight.SemiBold,
                        color = colors.textPrimary,
                    ),
                )
                Text(
                    "提交问题反馈、界面优化或功能建议；支持 GitHub Issues 预填与免登录中转，绝不上传个人记忆与录音。",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.textMuted,
                )
            }
            OutlinedButton(
                onClick = onOpenFeedback,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, colors.brandBorder),
            ) {
                Text(
                    "填写反馈",
                    style = MaterialTheme.typography.labelMedium.copy(color = colors.brandDark),
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FeedbackBottomSheet(
    context: Context,
    darkTheme: Boolean,
    paired: Boolean,
    proactiveEnabled: Boolean,
    onDismiss: () -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    var category by remember { mutableStateOf(FeedbackCategory.UX) }
    var title by remember { mutableStateOf("") }
    var description by remember { mutableStateOf("") }
    var contact by remember { mutableStateOf("") }
    var includeDiagnostics by remember { mutableStateOf(true) }
    var showRelayConfig by remember { mutableStateOf(false) }
    var endpointUrl by remember { mutableStateOf(FeedbackPreferences.loadEndpoint(context)) }
    var submitting by remember { mutableStateOf(false) }
    var statusMessage by remember { mutableStateOf<String?>(null) }
    var errorMessage by remember { mutableStateOf<String?>(null) }

    val diagnosticsText = remember(darkTheme, paired, proactiveEnabled) {
        buildSanitizedAndroidDiagnostics(
            darkTheme = darkTheme,
            paired = paired,
            proactiveEnabled = proactiveEnabled,
        )
    }
    val hasDirectEndpoint = isValidFeedbackEndpoint(endpointUrl)
    val canSubmit = title.trim().length >= 2 && description.trim().length >= 4 && !submitting

    fun currentDraft() = FeedbackDraft(
        category = category,
        title = title,
        description = description,
        contact = contact,
        includeDiagnostics = includeDiagnostics,
        diagnosticsText = diagnosticsText,
    )

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.surface,
        contentColor = colors.textPrimary,
    ) {
        SyncDialogSystemBars(darkTheme = darkTheme)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 18.dp)
                .padding(bottom = 22.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        "用户体验反馈",
                        style = MaterialTheme.typography.titleLarge.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                    )
                    Text(
                        "支持 GitHub Issues 预填直达、免登录中转与一键复制脱敏内容",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textMuted,
                    )
                }
                IconButton(onClick = onDismiss) {
                    Icon(MemoWeaveIcons.Close, contentDescription = "关闭", tint = colors.textMuted)
                }
            }

            LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(FeedbackCategory.entries, key = { it.id }) { opt ->
                    val selected = category == opt
                    Surface(
                        onClick = { category = opt },
                        shape = RoundedCornerShape(99.dp),
                        color = if (selected) colors.brandSoft else colors.surfaceMuted,
                        border = BorderStroke(1.dp, if (selected) colors.brand else colors.border),
                    ) {
                        Text(
                            opt.label,
                            style = MaterialTheme.typography.labelMedium.copy(
                                color = if (selected) colors.brandDark else colors.textSecondary,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                        )
                    }
                }
            }

            OutlinedTextField(
                value = title,
                onValueChange = { title = it.take(100); errorMessage = null },
                label = { Text("反馈标题") },
                placeholder = { Text("一句话概括你的建议或遇到的问题") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )

            OutlinedTextField(
                value = description,
                onValueChange = { description = it.take(3000); errorMessage = null },
                label = { Text("详细描述") },
                placeholder = { Text(category.placeholder) },
                minLines = 3,
                maxLines = 6,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
            )

            OutlinedTextField(
                value = contact,
                onValueChange = { contact = it.take(100) },
                label = { Text("联系称呼或邮箱（可选）") },
                placeholder = { Text("留空则完全匿名") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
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
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                "附带脱敏运行环境信息",
                                style = MaterialTheme.typography.labelLarge.copy(
                                    fontWeight = FontWeight.Medium,
                                    color = colors.textPrimary,
                                ),
                            )
                            Text(
                                "仅含版本号、系统 API 与主题，绝不含记忆、IP 或录音内容",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                            )
                        }
                        Switch(
                            checked = includeDiagnostics,
                            onCheckedChange = { includeDiagnostics = it },
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = colors.onBrand,
                                checkedTrackColor = colors.brand,
                                uncheckedThumbColor = colors.surface,
                                uncheckedTrackColor = colors.switchUncheckedTrack,
                            ),
                        )
                    }
                    if (includeDiagnostics) {
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(8.dp),
                            color = colors.surface,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Text(
                                diagnosticsText,
                                style = MaterialTheme.typography.labelSmall.copy(
                                    fontFamily = FontFamily.Monospace,
                                    color = colors.textSecondary,
                                ),
                                modifier = Modifier.padding(8.dp),
                            )
                        }
                    }
                }
            }

            Surface(
                onClick = { showRelayConfig = !showRelayConfig },
                shape = RoundedCornerShape(10.dp),
                color = colors.surfaceMuted,
                border = BorderStroke(1.dp, colors.border),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        "免登录直交接口（可选 Cloudflare Worker）",
                        style = MaterialTheme.typography.labelMedium.copy(color = colors.textSecondary),
                    )
                    Icon(
                        if (showRelayConfig) MemoWeaveIcons.ChevronUp else MemoWeaveIcons.ChevronDown,
                        contentDescription = null,
                        tint = colors.textMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }

            if (showRelayConfig) {
                OutlinedTextField(
                    value = endpointUrl,
                    onValueChange = {
                        endpointUrl = it
                        FeedbackPreferences.saveEndpoint(context, it)
                    },
                    label = { Text("Cloudflare Worker HTTPS 地址") },
                    placeholder = { Text("https://memoweave-feedback-relay.your-name.workers.dev") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                )
            }

            statusMessage?.let { msg ->
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.greenSurface,
                    border = BorderStroke(1.dp, colors.greenBorder),
                ) {
                    Text(msg, style = MaterialTheme.typography.bodySmall.copy(color = colors.green), modifier = Modifier.padding(10.dp))
                }
            }
            errorMessage?.let { err ->
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.amberSurface,
                    border = BorderStroke(1.dp, colors.amberBorder),
                ) {
                    Text(err, style = MaterialTheme.typography.bodySmall.copy(color = colors.amberText), modifier = Modifier.padding(10.dp))
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedButton(
                    onClick = {
                        val md = "# ${category.issueTag} ${title.trim().ifEmpty { "用户体验反馈" }}\n\n${buildFeedbackMarkdown(currentDraft())}"
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                        cm?.setPrimaryClip(ClipData.newPlainText("MemoWeave Feedback", md))
                        statusMessage = "已复制脱敏反馈内容到剪贴板"
                        errorMessage = null
                    },
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Text("复制内容", color = colors.textPrimary)
                }

                Button(
                    onClick = {
                        if (!canSubmit) {
                            errorMessage = "请先填写简短标题（至少 2 字）和反馈内容（至少 4 字）。"
                            return@Button
                        }
                        if (hasDirectEndpoint) {
                            submitting = true
                            errorMessage = null
                            statusMessage = null
                            val draftSnap = currentDraft()
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    submitFeedbackToEndpoint(endpointUrl, draftSnap)
                                }
                                submitting = false
                                if (res.ok) {
                                    statusMessage = res.issueNumber?.let { "反馈已提交成功（Issue #$it）！" }
                                        ?: "反馈已提交成功，感谢支持！"
                                    title = ""
                                    description = ""
                                } else {
                                    errorMessage = res.error ?: "直接提交失败，可点击复制或改用 GitHub Issues。"
                                }
                            }
                        } else {
                            val url = buildGitHubIssueUrl(currentDraft())
                            runCatching {
                                val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
                                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                }
                                context.startActivity(intent)
                                statusMessage = "已打开预填好的 GitHub Issue 页面"
                                errorMessage = null
                            }.onFailure {
                                errorMessage = "无法打开浏览器，请先点击「复制内容」手动提交。"
                            }
                        }
                    },
                    enabled = !submitting,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.brand,
                        contentColor = colors.onBrand,
                    ),
                ) {
                    Text(
                        when {
                            submitting -> "正在提交…"
                            hasDirectEndpoint -> "免登录直接提交"
                            else -> "通过 GitHub Issues 提交"
                        },
                    )
                }
            }
        }
    }
}
