package memoweave.ui.chat

import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import org.junit.Assert.*
import org.junit.Test

class MarkdownAnnotatedTextTest {
    @Test
    fun rendersNestedBoldInlineCodeAndPlainBoldAndCodeWithZeroRawDelimiters() {
        val raw =
            "阿波罗计划的精确项目代号为 **`APOLLO-9472-OMEGA`**，批准预算为 **48万元人民币** [S2]，备注编码：`BUDGET-EXT-30K` [S4]。"
        val annotated = parseMarkdownToAnnotatedString(raw)

        assertFalse("Must not contain literal **", annotated.text.contains("**"))
        assertFalse("Must not contain literal backticks", annotated.text.contains("`"))
        assertTrue(annotated.text.contains("APOLLO-9472-OMEGA"))
        assertTrue(annotated.text.contains("48万元人民币"))
        assertTrue(annotated.text.contains("BUDGET-EXT-30K"))
        assertTrue(annotated.text.contains("[S2]"))
        assertTrue(annotated.text.contains("[S4]"))

        val codeStart = annotated.text.indexOf("APOLLO-9472-OMEGA")
        val codeEnd = codeStart + "APOLLO-9472-OMEGA".length
        val hasBoldOnCode = annotated.spanStyles.any { span ->
            span.start <= codeStart && span.end >= codeEnd && span.item.fontWeight == FontWeight.Bold
        }
        val hasMonoOnCode = annotated.spanStyles.any { span ->
            span.start <= codeStart && span.end >= codeEnd && span.item.fontFamily == FontFamily.Monospace
        }
        assertTrue("Expected Bold span on nested **`APOLLO-9472-OMEGA`**", hasBoldOnCode)
        assertTrue("Expected Monospace span on nested **`APOLLO-9472-OMEGA`**", hasMonoOnCode)

        val budgetStart = annotated.text.indexOf("48万元人民币")
        val budgetEnd = budgetStart + "48万元人民币".length
        assertTrue(
            "Expected Bold span on **48万元人民币**",
            annotated.spanStyles.any { it.start <= budgetStart && it.end >= budgetEnd && it.item.fontWeight == FontWeight.Bold },
        )

        val extStart = annotated.text.indexOf("BUDGET-EXT-30K")
        val extEnd = extStart + "BUDGET-EXT-30K".length
        assertTrue(
            "Expected Monospace span on `BUDGET-EXT-30K`",
            annotated.spanStyles.any { it.start <= extStart && it.end >= extEnd && it.item.fontFamily == FontFamily.Monospace },
        )
    }

    @Test
    fun rendersHeadingsBulletsItalicFencedCodeAndProtectsMathAndSnakeCase() {
        val raw = """
            ### 关键结论
            - 使用 `@media (prefers-color-scheme: dark)` 检测系统主题
            - __重点说明__：*自动适配* 不会破坏 snake_case_value 或 17 * 23 = 391
            ```css
            @media (prefers-color-scheme: dark) {
              body { color: #fff; }
            }
            ```
        """.trimIndent()

        val annotated = parseMarkdownToAnnotatedString(raw)

        assertFalse("Must strip heading hashes", annotated.text.contains("###"))
        assertFalse("Must strip fenced backticks", annotated.text.contains("```"))
        assertFalse("Must strip inline backticks", annotated.text.contains("`"))
        assertFalse("Must strip __ bold markers", annotated.text.contains("__"))
        assertTrue("Heading text preserved", annotated.text.contains("关键结论"))
        assertTrue("Unordered list renders bullet prefix", annotated.text.contains("• 使用 @media (prefers-color-scheme: dark)"))
        assertTrue("Preserves snake_case verbatim", annotated.text.contains("snake_case_value"))
        assertTrue("Preserves spaced multiplication verbatim", annotated.text.contains("17 * 23 = 391"))
        assertTrue("Fenced code body preserved", annotated.text.contains("body { color: #fff; }"))

        val italicStart = annotated.text.indexOf("自动适配")
        val italicEnd = italicStart + "自动适配".length
        assertTrue(
            "Expected Italic span on *自动适配*",
            annotated.spanStyles.any { it.start <= italicStart && it.end >= italicEnd && it.item.fontStyle == FontStyle.Italic },
        )

        val fencedStart = annotated.text.indexOf("body { color: #fff; }")
        val fencedEnd = fencedStart + "body { color: #fff; }".length
        assertTrue(
            "Expected Monospace span on fenced code block",
            annotated.spanStyles.any { it.start <= fencedStart && it.end >= fencedEnd && it.item.fontFamily == FontFamily.Monospace },
        )
    }
}
