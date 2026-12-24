package memoweave.ui.chat

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.ui.Modifier
import memoweave.capture.CaptureStatus
import java.time.LocalDate

@Composable
fun QuestionDraftPanel(
    context: Context,
    selectedDate: LocalDate,
    pending: MutableState<String?>,
    modifier: Modifier = Modifier,
    onDay: (LocalDate) -> Unit = {},
    onOpenCalendar: (() -> Unit)? = null,
    captureStatus: CaptureStatus = CaptureStatus(),
    onStartRecording: () -> Unit = {},
    onPauseRecording: () -> Unit = {},
    onStopRecording: () -> Unit = {},
    onToggleProactive: ((Boolean) -> Unit)? = null,
) {
    MobileChatPanel(
        context = context,
        selectedDate = selectedDate,
        onDay = onDay,
        onOpenCalendar = onOpenCalendar,
        pending = pending,
        captureStatus = captureStatus,
        onStartRecording = onStartRecording,
        onPauseRecording = onPauseRecording,
        onStopRecording = onStopRecording,
        onToggleProactive = onToggleProactive,
        modifier = modifier,
    )
}
