package memoweave.speech

/** Shared with the Android client. All coordinates refer to original PCM samples. */
data class VadFrame(val start: Long, val valid: Int, val probability: Float)
data class AudioSegment(val coreStart: Long, val coreEnd: Long, val inputStart: Long, var inputEnd: Long, val forced: Boolean, val quality: String)

class Segmenter {
    private var next = 0L
    private var start: Long? = null
    private var lastVoice = 0L
    private var voiced = 0L
    private var finished = false
    private var shortFrame = false
    private var continuation = false
    private val pending = ArrayDeque<AudioSegment>()
    private fun close(end: Long, forced: Boolean) {
        val from = requireNotNull(start)
        pending.addLast(AudioSegment(from, end, maxOf(0, from - 2560), end + 2560, forced, if (voiced < 4000) "too_short" else "normal"))
        start = null; voiced = 0
    }
    private fun ready(flush: Boolean): List<AudioSegment> {
        val output = mutableListOf<AudioSegment>()
        while (pending.firstOrNull()?.let { flush || it.inputEnd <= next } == true) {
            val segment = pending.removeFirst()
            if (flush) segment.inputEnd = minOf(segment.inputEnd, next)
            output.add(segment)
        }
        return output
    }
    fun push(frame: VadFrame): List<AudioSegment> {
        require(!finished && !shortFrame && frame.start == next && frame.valid in 1..512 && frame.probability.isFinite() && frame.probability in 0f..1f && next <= 9007199254740991L - 512 - 2560)
        shortFrame = frame.valid < 512
        next += frame.valid
        val voice = frame.probability >= if (start != null || continuation) 0.35f else 0.5f
        continuation = false
        if (voice) {
            if (start == null) start = frame.start
            lastVoice = next; voiced += frame.valid
        }
        start?.let { from ->
            val silence = next - lastVoice
            if (silence >= 10240 || (lastVoice - from >= 240000 && silence >= 2560)) close(lastVoice, false)
            else if (next - from >= 474624) { close(next, true); continuation = voice }
        }
        return ready(false)
    }
    fun finish(): List<AudioSegment> {
        require(!finished); finished = true
        if (start != null) close(lastVoice, false)
        return ready(true)
    }
}
