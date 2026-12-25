package memoweave.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.syncwire.MobileKbNode
import memoweave.ui.graph.canonicalGraphKind
import memoweave.ui.graph.graphKindLabel
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import java.util.Locale

enum class LocalSearchScope(val label: String) {
    ALL("全部"),
    VOICE("语音"),
    DOCUMENT("文档"),
}

data class LocalSearchDocument(
    val id: String,
    val title: String,
    val summary: String = "",
    val transcriptExcerpt: String = "",
    val speakerLabel: String? = null,
    val sourceLabel: String = "",
    val tags: List<String> = emptyList(),
    val isVoice: Boolean = false,
    val isDocument: Boolean = false,
)

data class LocalSearchMatch(
    val matched: Boolean,
    val tokens: List<String>,
    val previewText: String?,
    val matchedFieldLabel: String?,
    val score: Int,
)

data class OfflineSearchEmptyCopy(
    val title: String,
    val subtitle: String,
    val actionLabel: String,
)

private val SEARCH_SPLIT_WHITESPACE = Regex("[\\s\\u3000,，、]+")

fun tokenizeLocalSearchQuery(raw: String): List<String> {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return emptyList()
    return trimmed
        .split(SEARCH_SPLIT_WHITESPACE)
        .map { it.trim().lowercase(Locale.ROOT) }
        .filter { it.isNotEmpty() }
        .distinct()
        .take(16)
}

fun matchGraphNodeSearch(
    node: MobileKbNode,
    query: String,
): LocalSearchMatch {
    val tokens = tokenizeLocalSearchQuery(query)
    if (tokens.isEmpty()) {
        return LocalSearchMatch(true, emptyList(), null, null, 0)
    }
    val labelLower = node.label.lowercase(Locale.ROOT)
    val summaryLower = node.summary.lowercase(Locale.ROOT)
    val roleLower = node.role.orEmpty().lowercase(Locale.ROOT)
    val aliasesJoined = node.aliases.joinToString(" ") { it.trim() }
    val aliasesLower = aliasesJoined.lowercase(Locale.ROOT)
    val tagsJoined = node.tags.joinToString(" ") { it.trim() }
    val tagsLower = tagsJoined.lowercase(Locale.ROOT)
    val kindLower = "${node.kind.lowercase(Locale.ROOT)} ${graphKindLabel(node.kind).lowercase(Locale.ROOT)}"

    var score = 0
    for (token in tokens) {
        var hit = false
        if (labelLower == token) { score += 10; hit = true }
        else if (labelLower.startsWith(token)) { score += 7; hit = true }
        else if (labelLower.contains(token)) { score += 5; hit = true }
        if (aliasesLower.contains(token)) { score += 5; hit = true }
        if (roleLower.contains(token)) { score += 4; hit = true }
        if (tagsLower.contains(token)) { score += 3; hit = true }
        if (summaryLower.contains(token)) { score += 2; hit = true }
        if (kindLower.contains(token)) { score += 1; hit = true }
        if (!hit) return LocalSearchMatch(false, tokens, null, null, 0)
    }

    val (fieldLabel, previewSource) = when {
        tokens.any { aliasesLower.contains(it) } && aliasesJoined.isNotBlank() ->
            "别名" to "别名：${node.aliases.joinToString(" / ")}"
        tokens.any { roleLower.contains(it) } && !node.role.isNullOrBlank() ->
            "角色" to "角色：${node.role}"
        tokens.any { tagsLower.contains(it) } && tagsJoined.isNotBlank() ->
            "标签" to node.tags.joinToString(" ") { "#${it.trim()}" }
        tokens.any { summaryLower.contains(it) } && node.summary.isNotBlank() ->
            "摘要" to node.summary
        else -> "名称" to node.label
    }
    val preview = extractMatchPreview(previewSource, tokens)
    return LocalSearchMatch(true, tokens, preview, fieldLabel, score)
}

fun rankGraphNodesForSearch(
    nodes: List<MobileKbNode>,
    kindFilter: String,
    showArchived: Boolean,
    query: String,
): List<Pair<MobileKbNode, LocalSearchMatch>> {
    val normalizedKind = kindFilter.trim().lowercase(Locale.ROOT)
    val tokens = tokenizeLocalSearchQuery(query)
    val matched = nodes.mapNotNull { node ->
        if (node.archived != showArchived) return@mapNotNull null
        if (normalizedKind != "all" && canonicalGraphKind(node.kind) != canonicalGraphKind(normalizedKind)) {
            return@mapNotNull null
        }
        val m = matchGraphNodeSearch(node, query)
        if (m.matched) node to m else null
    }
    if (tokens.isEmpty()) return matched
    return matched.sortedWith(
        compareByDescending<Pair<MobileKbNode, LocalSearchMatch>> { it.second.score }
            .thenByDescending { it.first.relation_count }
            .thenBy { it.first.label.lowercase(Locale.ROOT) },
    )
}

fun matchLocalSearchDocument(
    doc: LocalSearchDocument,
    query: String,
    scope: LocalSearchScope = LocalSearchScope.ALL,
): LocalSearchMatch {
    val scopeOk = when (scope) {
        LocalSearchScope.ALL -> true
        LocalSearchScope.VOICE -> doc.isVoice
        LocalSearchScope.DOCUMENT -> doc.isDocument
    }
    if (!scopeOk) {
        return LocalSearchMatch(false, emptyList(), null, null, 0)
    }
    val tokens = tokenizeLocalSearchQuery(query)
    if (tokens.isEmpty()) {
        return LocalSearchMatch(true, emptyList(), null, null, 0)
    }
    val titleLower = doc.title.lowercase(Locale.ROOT)
    val summaryLower = doc.summary.lowercase(Locale.ROOT)
    val transcriptLower = doc.transcriptExcerpt.lowercase(Locale.ROOT)
    val speakerLower = doc.speakerLabel.orEmpty().lowercase(Locale.ROOT)
    val sourceLower = doc.sourceLabel.lowercase(Locale.ROOT)
    val tagsJoined = doc.tags.joinToString(" ") { it.trim() }
    val tagsLower = tagsJoined.lowercase(Locale.ROOT)

    var score = 0
    for (token in tokens) {
        var hit = false
        if (titleLower == token) { score += 8; hit = true }
        else if (titleLower.startsWith(token)) { score += 6; hit = true }
        else if (titleLower.contains(token)) { score += 4; hit = true }
        if (speakerLower.contains(token)) { score += 4; hit = true }
        if (tagsLower.contains(token)) { score += 3; hit = true }
        if (transcriptLower.contains(token)) { score += 2; hit = true }
        if (summaryLower.contains(token)) { score += 2; hit = true }
        if (sourceLower.contains(token)) { score += 1; hit = true }
        if (!hit) return LocalSearchMatch(false, tokens, null, null, 0)
    }

    val (fieldLabel, previewSource) = when {
        tokens.any { transcriptLower.contains(it) } && doc.transcriptExcerpt.isNotBlank() ->
            "转写" to doc.transcriptExcerpt
        tokens.any { summaryLower.contains(it) } && doc.summary.isNotBlank() ->
            "摘要" to doc.summary
        tokens.any { speakerLower.contains(it) } && !doc.speakerLabel.isNullOrBlank() ->
            "说话人" to "说话人：${doc.speakerLabel}"
        tokens.any { tagsLower.contains(it) } && tagsJoined.isNotBlank() ->
            "标签" to doc.tags.joinToString(" ") { "#${it.trim()}" }
        tokens.any { sourceLower.contains(it) } && doc.sourceLabel.isNotBlank() ->
            "来源" to doc.sourceLabel
        else -> "标题" to doc.title
    }
    val preview = extractMatchPreview(previewSource, tokens)
    return LocalSearchMatch(true, tokens, preview, fieldLabel, score)
}

fun extractMatchPreview(text: String, tokens: List<String>, maxChars: Int = 96): String {
    val compact = text.trim().replace(SEARCH_SPLIT_WHITESPACE, " ")
    if (compact.isEmpty() || tokens.isEmpty()) return compact.take(maxChars)
    val lower = compact.lowercase(Locale.ROOT)
    val firstPos = tokens.mapNotNull { t -> lower.indexOf(t).takeIf { it >= 0 } }.minOrNull() ?: 0
    if (compact.length <= maxChars) return compact
    val start = (firstPos - 24).coerceAtLeast(0)
    val end = (start + maxChars).coerceAtMost(compact.length)
    val prefix = if (start > 0) "…" else ""
    val suffix = if (end < compact.length) "…" else ""
    return prefix + compact.substring(start, end).trim() + suffix
}

fun buildHighlightedSearchText(
    text: String,
    tokens: List<String>,
    highlightBg: Color,
    highlightFg: Color,
): AnnotatedString {
    if (text.isEmpty() || tokens.isEmpty()) return AnnotatedString(text)
    val lower = text.lowercase(Locale.ROOT)
    val spans = mutableListOf<IntRange>()
    for (token in tokens) {
        if (token.isEmpty()) continue
        var from = 0
        while (from < lower.length) {
            val idx = lower.indexOf(token, startIndex = from)
            if (idx < 0) break
            spans.add(idx until (idx + token.length).coerceAtMost(text.length))
            from = idx + token.length
        }
    }
    if (spans.isEmpty()) return AnnotatedString(text)
    val sorted = spans.sortedWith(compareBy<IntRange> { it.first }.thenBy { it.last })
    val merged = mutableListOf<IntRange>()
    for (r in sorted) {
        if (merged.isEmpty() || r.first > merged.last().last + 1) {
            merged.add(r)
        } else {
            val prev = merged.removeAt(merged.lastIndex)
            merged.add(prev.first..maxOf(prev.last, r.last))
        }
    }
    return buildAnnotatedString {
        append(text)
        val style = SpanStyle(
            background = highlightBg,
            color = highlightFg,
            fontWeight = FontWeight.SemiBold,
        )
        for (r in merged) {
            addStyle(style, r.first, r.last + 1)
        }
    }
}

fun resolveOfflineSearchEmptyState(
    query: String,
    scope: LocalSearchScope = LocalSearchScope.ALL,
): OfflineSearchEmptyCopy {
    val trimmed = query.trim()
    val subtitle = if (scope != LocalSearchScope.ALL) {
        "已检索本机「${scope.label}」离线缓存，可切换「全部」或更换关键词重试。"
    } else {
        "已检索本机缓存的标题、摘要、转写、说话人与标签（无需联网）。"
    }
    return OfflineSearchEmptyCopy(
        title = "未找到匹配「$trimmed」的离线记录",
        subtitle = subtitle,
        actionLabel = "清除搜索",
    )
}

@Composable
fun TimelineLocalSearchBar(
    query: String,
    onQueryChange: (String) -> Unit,
    scope: LocalSearchScope,
    onScopeChange: (LocalSearchScope) -> Unit,
    resultCount: Int,
    modifier: Modifier = Modifier,
    showScopeChips: Boolean = true,
    onDismissSearch: (() -> Unit)? = null,
) {
    val colors = MemoWeaveTheme.colors
    val searchActive = query.trim().isNotEmpty() || (showScopeChips && scope != LocalSearchScope.ALL)

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(12.dp),
            color = colors.surface,
            border = BorderStroke(1.dp, if (query.isNotBlank()) colors.brandBorder else colors.border),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 9.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Search,
                    contentDescription = null,
                    tint = if (query.isNotBlank()) colors.brand else colors.textMuted,
                    modifier = Modifier.size(16.dp),
                )
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (query.isEmpty()) {
                        Text(
                            "离线搜索标题、转写、说话人或标签…",
                            style = MaterialTheme.typography.bodyMedium.copy(color = colors.textMuted),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    BasicTextField(
                        value = query,
                        onValueChange = onQueryChange,
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.textPrimary),
                        cursorBrush = SolidColor(colors.brand),
                        modifier = Modifier
                            .fillMaxWidth()
                            .semantics { contentDescription = "离线搜索时间线记录、转写、说话人或标签" },
                    )
                }
                if (searchActive) {
                    Surface(
                        shape = RoundedCornerShape(99.dp),
                        color = if (resultCount > 0) colors.brandSoft else colors.surfaceMuted,
                    ) {
                        Text(
                            "命中 $resultCount 条",
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = if (resultCount > 0) colors.brandDark else colors.textMuted,
                                fontWeight = FontWeight.SemiBold,
                            ),
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                            maxLines = 1,
                        )
                    }
                }
                if (query.isNotEmpty() || onDismissSearch != null) {
                    IconButton(
                        onClick = {
                            if (query.isNotEmpty()) {
                                onQueryChange("")
                            } else {
                                onDismissSearch?.invoke()
                            }
                        },
                        modifier = Modifier.size(24.dp),
                    ) {
                        Icon(
                            MemoWeaveIcons.Close,
                            contentDescription = if (query.isNotEmpty()) "清除搜索" else "收起搜索",
                            tint = colors.textMuted,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }
        }

        if (showScopeChips) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                LocalSearchScope.entries.forEach { option ->
                    val selected = option == scope
                    Surface(
                        onClick = { onScopeChange(option) },
                        shape = RoundedCornerShape(99.dp),
                        color = if (selected) colors.brand else colors.surface,
                        border = BorderStroke(1.dp, if (selected) colors.brand else colors.border),
                    ) {
                        Text(
                            option.label,
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = if (selected) colors.onBrand else colors.textSecondary,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 11.dp, vertical = 5.dp),
                            maxLines = 1,
                        )
                    }
                }
                if (query.trim().isNotEmpty()) {
                    Text(
                        "离线检索",
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.textMuted,
                        modifier = Modifier.padding(start = 4.dp),
                    )
                }
            }
        }
    }
}
