package memoweave.ui.chat

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

@Composable
fun MobileChatComposer(
    text: String,
    onTextChange: (String) -> Unit,
    onSend: () -> Unit,
    onVoiceTap: () -> Unit,
    isRecordingVoice: Boolean,
    sending: Boolean,
    feedbackBadge: String?,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    val haptic = LocalHapticFeedback.current
    var focused by remember { mutableStateOf(false) }
    val canSend = text.isNotBlank() && !sending

    val composerBorder by animateColorAsState(
        targetValue = if (focused) colors.brand else colors.border,
        animationSpec = tween(180),
        label = "composer-border",
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.background)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (!feedbackBadge.isNullOrBlank()) {
            Row(
                modifier = Modifier.padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Check,
                    contentDescription = null,
                    tint = colors.green,
                    modifier = Modifier.size(13.dp),
                )
                Text(
                    feedbackBadge,
                    style = MaterialTheme.typography.labelSmall.copy(color = colors.textSecondary),
                )
            }
        }

        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(24.dp),
            color = colors.composerSurface,
            border = BorderStroke(if (focused) 1.5.dp else 1.dp, composerBorder),
            shadowElevation = if (colors.isDark) 0.dp else 2.dp,
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 6.dp, end = 6.dp, top = 5.dp, bottom = 5.dp),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                IconButton(
                    onClick = {
                        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onVoiceTap()
                    },
                    modifier = Modifier
                        .size(40.dp)
                        .clip(CircleShape)
                        .background(if (isRecordingVoice) colors.liveRedSurface else Color.Transparent),
                ) {
                    Icon(
                        MemoWeaveIcons.Mic,
                        contentDescription = if (isRecordingVoice) "停止语音输入" else "语音输入或录音备忘",
                        tint = if (isRecordingVoice) colors.liveRed else colors.textSecondary,
                        modifier = Modifier.size(20.dp),
                    )
                }

                Box(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 40.dp)
                        .padding(vertical = 9.dp, horizontal = 2.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (text.isEmpty()) {
                        Text(
                            "向织记提问、控制采集或记一条备忘…",
                            style = MaterialTheme.typography.bodyLarge.copy(color = colors.textMuted),
                            maxLines = 1,
                        )
                    }
                    BasicTextField(
                        value = text,
                        onValueChange = { next ->
                            if (next.toByteArray(Charsets.UTF_8).size <= 16384) {
                                onTextChange(next)
                            }
                        },
                        modifier = Modifier
                            .fillMaxWidth()
                            .onFocusChanged { focused = it.isFocused }
                            .semantics { contentDescription = "输入对话或工作备忘" },
                        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.textPrimary),
                        cursorBrush = SolidColor(colors.brand),
                        minLines = 1,
                        maxLines = 5,
                    )
                }

                if (text.isNotEmpty()) {
                    IconButton(
                        onClick = { onTextChange("") },
                        modifier = Modifier.size(34.dp),
                    ) {
                        Icon(
                            MemoWeaveIcons.Close,
                            contentDescription = "清空输入",
                            tint = colors.textMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }

                FilledIconButton(
                    onClick = {
                        if (canSend) {
                            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                            onSend()
                        }
                    },
                    enabled = canSend,
                    modifier = Modifier
                        .size(40.dp)
                        .semantics { contentDescription = "发送或保存" },
                    shape = CircleShape,
                    colors = IconButtonDefaults.filledIconButtonColors(
                        containerColor = colors.brand,
                        contentColor = colors.onBrand,
                        disabledContainerColor = colors.disabledContainer,
                        disabledContentColor = colors.disabledContent,
                    ),
                ) {
                    if (sending) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = colors.onBrand,
                        )
                    } else {
                        Icon(
                            MemoWeaveIcons.ArrowUp,
                            contentDescription = "发送",
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }
            }
        }
    }
}
