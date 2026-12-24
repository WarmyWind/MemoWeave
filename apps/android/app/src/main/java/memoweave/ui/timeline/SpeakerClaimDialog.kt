package memoweave.ui.timeline

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.capture.SpeakerClaimRecord
import memoweave.syncwire.MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES
import memoweave.syncwire.isValidSpeakerClaimPersonName
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars

data class ResolvedSpeakerDisplay(
    val label: String,
    val isRemote: Boolean,
    val claimBadge: String?,
    val isPendingSync: Boolean,
)

fun resolveSpeakerDisplay(
    claim: SpeakerClaimRecord?,
    fallbackMeta: SpeakerTrackMeta?,
): ResolvedSpeakerDisplay? {
    if (claim != null) {
        return ResolvedSpeakerDisplay(
            label = claim.personName,
            isRemote = false,
            claimBadge = if (claim.pending) "已认领 · 待同步" else "已认领 · 已同步",
            isPendingSync = claim.pending,
        )
    }
    if (fallbackMeta != null) {
        return ResolvedSpeakerDisplay(
            label = fallbackMeta.label,
            isRemote = fallbackMeta.isRemote,
            claimBadge = null,
            isPendingSync = false,
        )
    }
    return null
}

@Composable
fun SpeakerClaimStatusBadge(
    badge: String,
    pending: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(99.dp),
        color = if (pending) colors.amberSurface else colors.greenSurface,
    ) {
        Text(
            badge,
            style = MaterialTheme.typography.labelSmall.copy(
                color = if (pending) colors.amberText else colors.green,
                fontWeight = FontWeight.Medium,
            ),
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
fun SpeakerClaimDialog(
    initialName: String,
    initialEnrollVoiceprint: Boolean,
    isModify: Boolean,
    onDismiss: () -> Unit,
    onConfirm: (personName: String, enrollVoiceprint: Boolean) -> Unit,
) {
    val colors = MemoWeaveTheme.colors
    var personName by remember(initialName) { mutableStateOf(initialName) }
    var enrollVoiceprint by remember(initialEnrollVoiceprint) { mutableStateOf(initialEnrollVoiceprint) }
    var error by remember { mutableStateOf<String?>(null) }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        titleContentColor = colors.textPrimary,
        textContentColor = colors.textSecondary,
        title = {
            SyncDialogSystemBars(darkTheme = colors.isDark)
            Text(
                if (isModify) "修改说话人" else "认领说话人",
                style = MaterialTheme.typography.titleLarge,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    "标注该语音片段的说话人姓名，认领后将立即更新手机端显示并在连接电脑时自动同步。",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.textMuted,
                )
                OutlinedTextField(
                    value = personName,
                    onValueChange = { raw ->
                        if (raw.length <= 128) {
                            personName = raw
                            error = null
                        }
                    },
                    label = { Text("说话人姓名") },
                    placeholder = { Text("例如：林知微") },
                    isError = error != null,
                    singleLine = true,
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.fillMaxWidth(),
                )
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = colors.surfaceMuted,
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                "同步录入桌面声纹",
                                style = MaterialTheme.typography.labelLarge.copy(
                                    color = colors.textPrimary,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                            )
                            Text(
                                "后续电脑识别到同声纹语音时自动归属此人",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textMuted,
                            )
                        }
                        Switch(
                            checked = enrollVoiceprint,
                            onCheckedChange = { enrollVoiceprint = it },
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = colors.onBrand,
                                checkedTrackColor = colors.brand,
                                uncheckedThumbColor = Color.White,
                                uncheckedTrackColor = colors.switchUncheckedTrack,
                                uncheckedBorderColor = Color.Transparent,
                            ),
                        )
                    }
                }
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = colors.liveRed)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    val trimmed = personName.trim()
                    if (trimmed.isEmpty()) {
                        error = "请输入说话人姓名"
                    } else if (!isValidSpeakerClaimPersonName(personName)) {
                        error = "姓名不能包含控制字符且不超过 $MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES 字节"
                    } else {
                        onConfirm(trimmed, enrollVoiceprint)
                    }
                },
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.brand,
                    contentColor = colors.onBrand,
                ),
            ) { Text("确认认领") }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("取消") }
        },
    )
}
