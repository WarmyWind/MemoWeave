package memoweave.ui.chat

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.sp
import memoweave.ui.theme.MemoWeavePalette
import memoweave.ui.theme.MemoWeaveTheme

data class MarkdownStylePalette(
    val textPrimary: Color,
    val codeText: Color,
    val codeBackground: Color,
    val codeBlockBackground: Color,
    val quoteText: Color,
    val mutedDivider: Color,
    val linkText: Color,
) {
    companion object {
        fun fromTheme(colors: MemoWeavePalette): MarkdownStylePalette =
            if (colors.isDark) {
                MarkdownStylePalette(
                    textPrimary = colors.textPrimary,
                    codeText = Color(0xFFE2E8F0),
                    codeBackground = Color(0xFF2D313B),
                    codeBlockBackground = Color(0xFF252831),
                    quoteText = colors.textSecondary,
                    mutedDivider = colors.textMuted,
                    linkText = colors.brand,
                )
            } else {
                MarkdownStylePalette(
                    textPrimary = colors.textPrimary,
                    codeText = Color(0xFF0F172A),
                    codeBackground = Color(0xFFEEF2F7),
                    codeBlockBackground = Color(0xFFF1F5F9),
                    quoteText = colors.textSecondary,
                    mutedDivider = colors.textMuted,
                    linkText = colors.brand,
                )
            }
    }
}

@Composable
fun MarkdownAnnotatedText(
    markdown: String,
    modifier: Modifier = Modifier,
    style: TextStyle = MaterialTheme.typography.bodyLarge,
) {
    val colors = MemoWeaveTheme.colors
    val palette = remember(colors) { MarkdownStylePalette.fromTheme(colors) }
    val annotated = remember(markdown, palette) {
        parseMarkdownToAnnotatedString(markdown, palette)
    }
    Text(
        text = annotated,
        style = style.copy(color = colors.textPrimary),
        modifier = modifier,
    )
}

private val headingRegex = Regex("^(#{1,6})\\s+(.+)$")
private val horizontalRuleRegex = Regex("^\\s*(?:[-*_]\\s*){3,}$")
private val blockquoteRegex = Regex("^>\\s?(.*)$")
private val taskListRegex = Regex("^(\\s*)[-*+]\\s+\\[([ xX])]\\s+(.+)$")
private val unorderedListRegex = Regex("^(\\s*)[-*+]\\s+(.+)$")
private val orderedListRegex = Regex("^(\\s*)(\\d+[.)])\\s+(.+)$")

fun parseMarkdownToAnnotatedString(
    raw: String,
    palette: MarkdownStylePalette = MarkdownStylePalette(
        textPrimary = Color(0xFF0F172A),
        codeText = Color(0xFF0F172A),
        codeBackground = Color(0xFFEEF2F7),
        codeBlockBackground = Color(0xFFF1F5F9),
        quoteText = Color(0xFF475569),
        mutedDivider = Color(0xFF64748B),
        linkText = Color(0xFF1D6FD8),
    ),
): AnnotatedString {
    val normalized = raw.replace("\r\n", "\n").replace('\r', '\n')
    val lines = normalized.split('\n')

    return buildAnnotatedString {
        var inCodeBlock = false
        var fenceChar = '`'
        var fenceLen = 3
        var emittedAnyLine = false

        fun beginNewLine() {
            if (emittedAnyLine) append('\n')
            emittedAnyLine = true
        }

        for (line in lines) {
            val trimmed = line.trim()

            // Handle fenced code block open/close (``` or ~~~)
            if (!inCodeBlock) {
                val fence = detectOpeningFence(trimmed)
                if (fence != null) {
                    inCodeBlock = true
                    fenceChar = fence.first
                    fenceLen = fence.second
                    continue
                }
            } else {
                if (isClosingFence(trimmed, fenceChar, fenceLen)) {
                    inCodeBlock = false
                    continue
                }
                beginNewLine()
                withStyle(
                    SpanStyle(
                        fontFamily = FontFamily.Monospace,
                        fontSize = 13.sp,
                        color = palette.codeText,
                        background = palette.codeBlockBackground,
                    ),
                ) {
                    append("  ")
                    append(line)
                }
                continue
            }

            // Preserve paragraph spacing blank lines (skip leading blank lines)
            if (trimmed.isEmpty()) {
                if (emittedAnyLine) {
                    append('\n')
                }
                continue
            }

            // Headings: # / ## / ###
            val headingMatch = headingRegex.matchEntire(trimmed)
            if (headingMatch != null) {
                beginNewLine()
                val level = headingMatch.groupValues[1].length
                val content = headingMatch.groupValues[2].trimEnd('#').trim()
                val headingSize = when (level) {
                    1 -> 18.sp
                    2 -> 17.sp
                    else -> 16.sp
                }
                withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, fontSize = headingSize)) {
                    appendInlineMarkdown(content, palette)
                }
                continue
            }

            // Horizontal rule: --- / *** / ___
            if (horizontalRuleRegex.matches(trimmed)) {
                beginNewLine()
                withStyle(SpanStyle(color = palette.mutedDivider)) {
                    append("────────")
                }
                continue
            }

            // Blockquote: > text
            val quoteMatch = blockquoteRegex.matchEntire(trimmed)
            if (quoteMatch != null) {
                beginNewLine()
                withStyle(SpanStyle(color = palette.quoteText)) {
                    append("▎ ")
                    appendInlineMarkdown(quoteMatch.groupValues[1], palette)
                }
                continue
            }

            // Task list item: - [x] / - [ ]
            val taskMatch = taskListRegex.matchEntire(line)
            if (taskMatch != null) {
                beginNewLine()
                val indent = if (taskMatch.groupValues[1].length >= 2) "  " else ""
                val checked = taskMatch.groupValues[2].equals("x", ignoreCase = true)
                append(indent)
                append(if (checked) "☑ " else "☐ ")
                appendInlineMarkdown(taskMatch.groupValues[3], palette)
                continue
            }

            // Unordered list item: - / * / +
            val ulMatch = unorderedListRegex.matchEntire(line)
            if (ulMatch != null) {
                beginNewLine()
                val nested = ulMatch.groupValues[1].length >= 2
                append(if (nested) "  ◦ " else "• ")
                appendInlineMarkdown(ulMatch.groupValues[2], palette)
                continue
            }

            // Ordered list item: 1. / 2)
            val olMatch = orderedListRegex.matchEntire(line)
            if (olMatch != null) {
                beginNewLine()
                val indent = if (olMatch.groupValues[1].length >= 2) "  " else ""
                append(indent)
                withStyle(SpanStyle(fontWeight = FontWeight.Medium)) {
                    append(olMatch.groupValues[2])
                    append(' ')
                }
                appendInlineMarkdown(olMatch.groupValues[3], palette)
                continue
            }

            // Regular line with inline Markdown
            beginNewLine()
            appendInlineMarkdown(line, palette)
        }
    }
}

private fun detectOpeningFence(trimmed: String): Pair<Char, Int>? {
    if (trimmed.length < 3) return null
    val ch = trimmed[0]
    if (ch != '`' && ch != '~') return null
    var count = 0
    while (count < trimmed.length && trimmed[count] == ch) count++
    if (count < 3) return null
    // Backtick info strings must not contain backticks (otherwise it's inline triple-backtick code)
    val rest = trimmed.substring(count)
    if (ch == '`' && rest.contains('`')) return null
    return ch to count
}

private fun isClosingFence(trimmed: String, fenceChar: Char, minLen: Int): Boolean {
    if (trimmed.length < minLen) return false
    return trimmed.all { it == fenceChar }
}

private fun AnnotatedString.Builder.appendInlineMarkdown(
    text: String,
    palette: MarkdownStylePalette,
) {
    var i = 0
    val n = text.length
    while (i < n) {
        val ch = text[i]

        // 1. Backslash escape
        if (ch == '\\' && i + 1 < n && text[i + 1] in "\\`*_~[]()#>+-") {
            append(text[i + 1])
            i += 2
            continue
        }

        // 2. Inline code: `code` or ``code`` (verbatim interior)
        if (ch == '`') {
            var tickCount = 0
            while (i + tickCount < n && text[i + tickCount] == '`') tickCount++
            val closeIdx = findClosingBackticks(text, i + tickCount, tickCount)
            if (closeIdx > i + tickCount) {
                var code = text.substring(i + tickCount, closeIdx)
                if (code.length >= 2 && code.startsWith(' ') && code.endsWith(' ') && code.any { it != ' ' }) {
                    code = code.substring(1, code.length - 1)
                }
                withStyle(
                    SpanStyle(
                        fontFamily = FontFamily.Monospace,
                        fontSize = 13.5.sp,
                        color = palette.codeText,
                        background = palette.codeBackground,
                    ),
                ) {
                    append(code)
                }
                i = closeIdx + tickCount
                continue
            }
        }

        // 3. Bold + Italic: ***...***
        if (text.startsWith("***", i)) {
            val closeIdx = findInlineDelimiter(text, i + 3, "***")
            if (closeIdx > i + 3) {
                withStyle(SpanStyle(fontWeight = FontWeight.Bold, fontStyle = FontStyle.Italic)) {
                    appendInlineMarkdown(text.substring(i + 3, closeIdx), palette)
                }
                i = closeIdx + 3
                continue
            }
        }

        // 4. Bold: **...** (supports nested **`code`** cleanly!)
        if (text.startsWith("**", i)) {
            val closeIdx = findInlineDelimiter(text, i + 2, "**")
            if (closeIdx > i + 2) {
                withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
                    appendInlineMarkdown(text.substring(i + 2, closeIdx), palette)
                }
                i = closeIdx + 2
                continue
            }
        }

        // 5. Bold: __...__ (identifier-boundary safe so snake_case is preserved)
        if (text.startsWith("__", i) && isIdentifierBoundary(text, i - 1)) {
            val closeIdx = findUnderscoreBoldClose(text, i + 2)
            if (closeIdx > i + 2) {
                withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
                    appendInlineMarkdown(text.substring(i + 2, closeIdx), palette)
                }
                i = closeIdx + 2
                continue
            }
        }

        // 6. Strikethrough: ~~...~~
        if (text.startsWith("~~", i)) {
            val closeIdx = findInlineDelimiter(text, i + 2, "~~")
            if (closeIdx > i + 2) {
                withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                    appendInlineMarkdown(text.substring(i + 2, closeIdx), palette)
                }
                i = closeIdx + 2
                continue
            }
        }

        // 7. Italic: *...* (skips whitespace-padded math like `17 * 23` and bold `**`)
        if (ch == '*' && i + 1 < n && text[i + 1] != '*' && !text[i + 1].isWhitespace()) {
            val closeIdx = findItalicClose(text, i + 1)
            if (closeIdx > i + 1) {
                withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                    appendInlineMarkdown(text.substring(i + 1, closeIdx), palette)
                }
                i = closeIdx + 1
                continue
            }
        }

        // 8. Markdown link: [label](url)
        if (ch == '[') {
            val link = parseMarkdownLink(text, i)
            if (link != null) {
                withStyle(
                    SpanStyle(
                        color = palette.linkText,
                        textDecoration = TextDecoration.Underline,
                    ),
                ) {
                    appendInlineMarkdown(link.first, palette)
                }
                i = link.second
                continue
            }
        }

        append(ch)
        i++
    }
}

private fun findClosingBackticks(text: String, start: Int, tickCount: Int): Int {
    var j = start
    val n = text.length
    while (j < n) {
        if (text[j] == '`') {
            var run = 0
            while (j + run < n && text[j + run] == '`') run++
            if (run == tickCount) return j
            j += run
        } else {
            j++
        }
    }
    return -1
}

private fun findInlineDelimiter(text: String, start: Int, delim: String): Int {
    var j = start
    val n = text.length
    val delimLen = delim.length
    while (j <= n - delimLen) {
        if (text[j] == '\\' && j + 1 < n) {
            j += 2
            continue
        }
        // Skip over inline backtick code spans so delimiters inside `...` never split outer bold
        if (text[j] == '`') {
            var ticks = 0
            while (j + ticks < n && text[j + ticks] == '`') ticks++
            val codeEnd = findClosingBackticks(text, j + ticks, ticks)
            if (codeEnd > j + ticks) {
                j = codeEnd + ticks
                continue
            }
        }
        if (text.startsWith(delim, j)) {
            return j
        }
        j++
    }
    return -1
}

private fun isIdentifierBoundary(text: String, index: Int): Boolean {
    if (index < 0 || index >= text.length) return true
    val ch = text[index]
    return !(ch in 'a'..'z' || ch in 'A'..'Z' || ch in '0'..'9' || ch == '_')
}

private fun findUnderscoreBoldClose(text: String, start: Int): Int {
    var j = start
    val n = text.length
    while (j <= n - 2) {
        if (text[j] == '\\' && j + 1 < n) {
            j += 2
            continue
        }
        if (text[j] == '`') {
            var ticks = 0
            while (j + ticks < n && text[j + ticks] == '`') ticks++
            val codeEnd = findClosingBackticks(text, j + ticks, ticks)
            if (codeEnd > j + ticks) {
                j = codeEnd + ticks
                continue
            }
        }
        if (text.startsWith("__", j) && !text[j - 1].isWhitespace() && isIdentifierBoundary(text, j + 2)) {
            return j
        }
        j++
    }
    return -1
}

private fun findItalicClose(text: String, start: Int): Int {
    var j = start
    val n = text.length
    while (j < n) {
        if (text[j] == '\\' && j + 1 < n) {
            j += 2
            continue
        }
        if (text[j] == '`') {
            var ticks = 0
            while (j + ticks < n && text[j + ticks] == '`') ticks++
            val codeEnd = findClosingBackticks(text, j + ticks, ticks)
            if (codeEnd > j + ticks) {
                j = codeEnd + ticks
                continue
            }
        }
        if (text[j] == '*') {
            if (j + 1 < n && text[j + 1] == '*') {
                // Skip over `**` pairs inside italic spans
                j += 2
                continue
            }
            if (!text[j - 1].isWhitespace()) {
                return j
            }
        }
        j++
    }
    return -1
}

private fun parseMarkdownLink(text: String, start: Int): Pair<String, Int>? {
    val closeBracket = text.indexOf(']', start + 1)
    if (closeBracket <= start + 1 || closeBracket + 1 >= text.length || text[closeBracket + 1] != '(') {
        return null
    }
    val closeParen = text.indexOf(')', closeBracket + 2)
    if (closeParen <= closeBracket + 2) return null
    val url = text.substring(closeBracket + 2, closeParen).trim()
    if (url.isEmpty() || url.contains(' ')) return null
    val label = text.substring(start + 1, closeBracket)
    return label to (closeParen + 1)
}
