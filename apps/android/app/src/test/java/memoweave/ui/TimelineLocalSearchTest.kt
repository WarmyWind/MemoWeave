package memoweave.ui

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TimelineLocalSearchTest {
    private val voiceDoc = LocalSearchDocument(
        id = "aud-1",
        title = "产品架构评审语音",
        summary = "灯塔计划 Q4 预算确认",
        transcriptExcerpt = "[09:15] 我们把 Q4 预算控制在 120 万元以内，优先交付 Android 离线搜索。",
        speakerLabel = "林知微",
        sourceLabel = "手机语音 语音",
        tags = listOf("预算", "灯塔计划"),
        isVoice = true,
        isDocument = false,
    )

    private val pdfDoc = LocalSearchDocument(
        id = "doc-1",
        title = "Apollo Architecture Spec v2",
        summary = "本地知识库同步与图谱设计说明",
        transcriptExcerpt = "Contains C++ [v2] (draft) benchmark notes and sync latency budget.",
        speakerLabel = null,
        sourceLabel = "电脑同步 资料导入",
        tags = listOf("Apollo", "架构"),
        isVoice = false,
        isDocument = true,
    )

    @Test
    fun matchesCjkAndEnglishMultiTokenAcrossFields() {
        val m1 = matchLocalSearchDocument(voiceDoc, "灯塔计划 android 120")
        assertTrue(m1.matched)
        assertEquals(listOf("灯塔计划", "android", "120"), m1.tokens)
        assertNotNull(m1.previewText)
        assertTrue(m1.previewText!!.contains("Android"))

        val m2 = matchLocalSearchDocument(pdfDoc, "APOLLO 图谱")
        assertTrue(m2.matched)

        val miss = matchLocalSearchDocument(voiceDoc, "林知微 不存在的词")
        assertFalse(miss.matched)
    }

    @Test
    fun matchesSpeakerLabelAndQuickScopes() {
        val spHit = matchLocalSearchDocument(voiceDoc, "林知微", LocalSearchScope.VOICE)
        assertTrue(spHit.matched)
        assertEquals("说话人", spHit.matchedFieldLabel)

        assertFalse(matchLocalSearchDocument(voiceDoc, "林知微", LocalSearchScope.DOCUMENT).matched)
        assertFalse(matchLocalSearchDocument(pdfDoc, "Apollo", LocalSearchScope.VOICE).matched)
        assertTrue(matchLocalSearchDocument(pdfDoc, "Apollo", LocalSearchScope.DOCUMENT).matched)
    }

    @Test
    fun handlesEmptyAndSpecialRegexCharactersSafelyWithoutCrashing() {
        assertTrue(matchLocalSearchDocument(voiceDoc, "").matched)
        assertTrue(matchLocalSearchDocument(voiceDoc, "   \t\n  ").matched)

        val specialHit = matchLocalSearchDocument(pdfDoc, "C++ [v2] (draft)")
        assertTrue(specialHit.matched)

        val uglyRegex = listOf(".*", "[unclosed", "a+b?^$\\|", "(((", "🔥🚀")
        for (q in uglyRegex) {
            val res = matchLocalSearchDocument(voiceDoc, q)
            assertFalse("Unexpected hit for $q", res.matched)
        }

        val highlighted = buildHighlightedSearchText(
            text = "林知微确认 Q4 预算与 q4 里程碑",
            tokens = listOf("林知微", "q4"),
            highlightBg = Color.Yellow,
            highlightFg = Color.Black,
        )
        assertEquals(3, highlighted.spanStyles.size)

        val empty = resolveOfflineSearchEmptyState("  灯塔  ", LocalSearchScope.ALL)
        assertEquals("未找到匹配「灯塔」的离线记录", empty.title)
        assertEquals("清除搜索", empty.actionLabel)
    }
}
