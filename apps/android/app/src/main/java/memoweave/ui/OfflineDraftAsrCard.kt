package memoweave.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.capture.OFFLINE_DRAFT_BADGE
import memoweave.capture.OFFLINE_DRAFT_DESCRIPTION
import memoweave.capture.OfflineAsrAvailability
import memoweave.capture.OfflineDraftState
import memoweave.capture.OnnxAsrModelManager
import memoweave.capture.OnnxAsrModelState
import memoweave.capture.OnnxAsrModelStatus
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun OfflineDraftAsrCard(
    state: OfflineDraftState,
    availability: OfflineAsrAvailability,
    onToggleEnabled: (Boolean) -> Unit,
    onnxModelState: OnnxAsrModelState = OnnxAsrModelState(),
    onDownloadOnnxModel: ((modelUrl: String, modelSha256: String, tokensUrl: String?, tokensSha256: String?) -> Unit)? = null,
    onCancelOnnxDownload: (() -> Unit)? = null,
    onDeleteOnnxModel: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val draftCount = state.drafts.size
    val isDownloading = onnxModelState.status == OnnxAsrModelStatus.DOWNLOADING
    val isOnnxReady = onnxModelState.isReady
    var managerExpanded by rememberSaveable { mutableStateOf(false) }
    var modelUrl by rememberSaveable { mutableStateOf("") }
    var modelSha256 by rememberSaveable { mutableStateOf("") }
    var tokensUrl by rememberSaveable { mutableStateOf("") }
    var tokensSha256 by rememberSaveable { mutableStateOf("") }

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, if (state.enabled) colors.brandBorder else colors.border),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Sparkles,
                    contentDescription = null,
                    tint = if (state.enabled) colors.brand else colors.textMuted,
                    modifier = Modifier.size(18.dp),
                )
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        "离线手机草稿转写（实验性）",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Switch(
                    checked = state.enabled,
                    onCheckedChange = onToggleEnabled,
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = colors.onBrand,
                        checkedTrackColor = colors.brand,
                        uncheckedThumbColor = Color.White,
                        uncheckedTrackColor = colors.switchUncheckedTrack,
                        uncheckedBorderColor = Color.Transparent,
                    ),
                )
            }

            Text(
                OFFLINE_DRAFT_DESCRIPTION,
                style = MaterialTheme.typography.bodySmall,
                color = colors.textSecondary,
            )

            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Surface(
                    shape = RoundedCornerShape(99.dp),
                    color = if (isOnnxReady) colors.greenSurface else colors.surfaceMuted,
                    border = if (isOnnxReady) null else BorderStroke(1.dp, colors.border),
                ) {
                    Text(
                        onnxModelState.statusLabel,
                        style = MaterialTheme.typography.labelSmall.copy(
                            color = if (isOnnxReady) colors.green else colors.textSecondary,
                            fontWeight = FontWeight.Medium,
                        ),
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (!isOnnxReady) {
                    Surface(
                        shape = RoundedCornerShape(99.dp),
                        color = if (availability.usable) colors.greenSurface else colors.amberSurface,
                    ) {
                        Text(
                            availability.summary,
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = if (availability.usable) colors.green else colors.amberText,
                                fontWeight = FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                if (draftCount > 0) {
                    Surface(shape = RoundedCornerShape(99.dp), color = colors.indigoSoft) {
                        Text(
                            "$OFFLINE_DRAFT_BADGE · $draftCount 条",
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = colors.indigo,
                                fontWeight = FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                            maxLines = 1,
                        )
                    }
                }
            }

            if (isDownloading) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (onnxModelState.totalBytes > 0L) {
                        LinearProgressIndicator(
                            progress = { (onnxModelState.progressPercent / 100f).coerceIn(0f, 1f) },
                            modifier = Modifier.fillMaxWidth(),
                            color = colors.brand,
                            trackColor = colors.surfaceMuted,
                        )
                    } else {
                        LinearProgressIndicator(
                            modifier = Modifier.fillMaxWidth(),
                            color = colors.brand,
                            trackColor = colors.surfaceMuted,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            "已下载 ${OnnxAsrModelManager.formatByteSize(onnxModelState.bytesDownloaded)}",
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.textMuted,
                        )
                        if (onCancelOnnxDownload != null) {
                            OutlinedButton(
                                onClick = onCancelOnnxDownload,
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                                shape = RoundedCornerShape(8.dp),
                            ) {
                                Text("取消", style = MaterialTheme.typography.labelSmall)
                            }
                        }
                    }
                }
            }

            onnxModelState.errorMessage?.takeIf { it.isNotBlank() }?.let { err ->
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.liveRedSurface,
                    border = BorderStroke(1.dp, colors.liveRedBorder),
                ) {
                    Text(
                        err,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.liveRed,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                    )
                }
            }

            if (onDownloadOnnxModel != null || onDeleteOnnxModel != null) {
                HorizontalDivider(color = colors.border)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { managerExpanded = !managerExpanded }
                        .padding(vertical = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            MemoWeaveIcons.Download,
                            contentDescription = null,
                            tint = colors.brand,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            if (isOnnxReady) "管理本地 INT8 ONNX 模型" else "可选：下载 SHA-256 校验的 INT8 ONNX 模型",
                            style = MaterialTheme.typography.labelMedium.copy(
                                color = colors.textSecondary,
                                fontWeight = FontWeight.SemiBold,
                            ),
                        )
                    }
                    Icon(
                        if (managerExpanded) MemoWeaveIcons.ChevronUp else MemoWeaveIcons.ChevronDown,
                        contentDescription = if (managerExpanded) "收起模型管理" else "展开模型管理",
                        tint = colors.textMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }

                AnimatedVisibility(visible = managerExpanded) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        onnxModelState.manifest?.let { mf ->
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(10.dp),
                                color = colors.surfaceMuted,
                                border = BorderStroke(1.dp, colors.border),
                            ) {
                                Column(
                                    modifier = Modifier.padding(10.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Text(
                                        "${mf.displayName} · ${OnnxAsrModelManager.formatByteSize(mf.modelBytes)}",
                                        style = MaterialTheme.typography.labelMedium.copy(
                                            fontWeight = FontWeight.SemiBold,
                                            color = colors.textPrimary,
                                        ),
                                    )
                                    Text(
                                        "SHA-256: ${mf.modelSha256.take(16)}…${mf.modelSha256.takeLast(8)}",
                                        style = MaterialTheme.typography.labelSmall.copy(
                                            fontFamily = FontFamily.Monospace,
                                            color = colors.textMuted,
                                        ),
                                    )
                                    if (onDeleteOnnxModel != null) {
                                        OutlinedButton(
                                            onClick = onDeleteOnnxModel,
                                            enabled = !isDownloading,
                                            modifier = Modifier.fillMaxWidth().heightIn(min = 38.dp),
                                            shape = RoundedCornerShape(10.dp),
                                            border = BorderStroke(1.dp, colors.liveRedBorder),
                                        ) {
                                            Icon(
                                                MemoWeaveIcons.Trash,
                                                contentDescription = null,
                                                tint = colors.liveRed,
                                                modifier = Modifier.size(14.dp),
                                            )
                                            Spacer(Modifier.width(6.dp))
                                            Text(
                                                "删除本地 ONNX 模型（恢复系统语音识别回退）",
                                                style = MaterialTheme.typography.labelSmall.copy(color = colors.liveRed),
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        if (onDownloadOnnxModel != null) {
                            Text(
                                "仅通过 HTTPS 流式下载并在本地严格比对 SHA-256 与 ONNX Runtime 会话后原子安装；未安装时自动回退 Android 系统语音识别。",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                            )
                            OutlinedTextField(
                                value = modelUrl,
                                onValueChange = { if (it.length <= 2048) modelUrl = it },
                                label = { Text("INT8 ONNX 模型链接 (HTTPS)") },
                                placeholder = { Text("https://.../model.int8.onnx") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(10.dp),
                            )
                            OutlinedTextField(
                                value = modelSha256,
                                onValueChange = { if (it.length <= 128) modelSha256 = it },
                                label = { Text("预期 SHA-256（64 位十六进制）") },
                                placeholder = { Text("例如 e3b0c44298fc1c14...") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(10.dp),
                            )
                            OutlinedTextField(
                                value = tokensUrl,
                                onValueChange = { if (it.length <= 2048) tokensUrl = it },
                                label = { Text("可选：tokens.txt 词表链接 (HTTPS)") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(10.dp),
                            )
                            if (tokensUrl.isNotBlank()) {
                                OutlinedTextField(
                                    value = tokensSha256,
                                    onValueChange = { if (it.length <= 128) tokensSha256 = it },
                                    label = { Text("tokens.txt SHA-256") },
                                    singleLine = true,
                                    modifier = Modifier.fillMaxWidth(),
                                    shape = RoundedCornerShape(10.dp),
                                )
                            }
                            Button(
                                onClick = {
                                    onDownloadOnnxModel(
                                        modelUrl.trim(),
                                        modelSha256.trim(),
                                        tokensUrl.trim().takeIf { it.isNotEmpty() },
                                        tokensSha256.trim().takeIf { it.isNotEmpty() },
                                    )
                                },
                                enabled = !isDownloading && modelUrl.isNotBlank() && modelSha256.isNotBlank(),
                                modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                                shape = RoundedCornerShape(10.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = colors.brand,
                                    contentColor = colors.onBrand,
                                    disabledContainerColor = colors.disabledContainer,
                                    disabledContentColor = colors.disabledContent,
                                ),
                            ) {
                                Icon(MemoWeaveIcons.Download, contentDescription = null, modifier = Modifier.size(16.dp))
                                Spacer(Modifier.width(6.dp))
                                Text(
                                    if (isDownloading) "下载与校验中…" else "下载并校验安装",
                                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}
