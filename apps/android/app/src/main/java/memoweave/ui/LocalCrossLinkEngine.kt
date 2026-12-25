package memoweave.ui

import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTimelineItem
import java.util.Locale

data class CrossLinkedTimelineHit(
    val item: MobileTimelineItem,
    val matchedVia: String,
    val score: Int,
)

/**
 * Pure-JVM offline bidirectional cross-linking engine between synced Knowledge Graph nodes
 * and Timeline entries. Operates 100% locally with zero network dependency.
 */
object LocalCrossLinkEngine {

    private fun isSafeSubstringNeedle(normalized: String): Boolean {
        if (normalized.isEmpty()) return false
        // Require >= 2 chars for substring matching so single-letter aliases ("A", "X") or
        // single CJK characters never trigger noisy false positives across unrelated memos.
        return normalized.length >= 2
    }

    private fun Char.isAsciiWordChar(): Boolean =
        (this in 'a'..'z') || (this in 'A'..'Z') || (this in '0'..'9') || this == '_'

    private fun isPureAscii(text: String): Boolean = text.all { it.code < 128 }

    /**
     * Matches [needleLower] inside [haystackLower] with ASCII alphanumeric word-boundary
     * enforcement whenever [needleLower] is pure ASCII (preventing `"ai"` / `"go"` / `"ui"` / `"os"`
     * from false-matching `"email"` / `"good"` / `"build"` / `"cost"` while still matching
     * `"AI 方案"`, `"AI方案"`, `"Go 服务"`, and `"Go服务"`). CJK needles match cleanly by substring.
     */
    internal fun containsSafeNeedle(haystackLower: String, needleLower: String): Boolean {
        if (!isSafeSubstringNeedle(needleLower)) return false
        if (!isPureAscii(needleLower)) return haystackLower.contains(needleLower)
        var startIndex = 0
        while (startIndex <= haystackLower.length - needleLower.length) {
            val idx = haystackLower.indexOf(needleLower, startIndex = startIndex)
            if (idx < 0) return false
            val end = idx + needleLower.length
            val leftOk = idx == 0 || !haystackLower[idx - 1].isAsciiWordChar()
            val rightOk = end == haystackLower.length || !haystackLower[end].isAsciiWordChar()
            if (leftOk && rightOk) return true
            startIndex = idx + 1
        }
        return false
    }

    private fun collectNeedles(node: MobileKbNode): Pair<String, List<String>> {
        val label = node.label.trim().lowercase(Locale.ROOT)
        val aliases = node.aliases
            .map { it.trim().lowercase(Locale.ROOT) }
            .filter { it.isNotEmpty() && it != label }
            .distinct()
        return label to aliases
    }

    /**
     * Finds non-archived Timeline entries locally mentioning [node] via project label, tags,
     * title, or body (matching both primary label and all aliases). Ranked by relevance, then recency.
     */
    fun findTimelineEntriesForGraphNode(
        node: MobileKbNode,
        timelineEntries: List<MobileTimelineItem>,
        maxResults: Int = 8,
    ): List<CrossLinkedTimelineHit> {
        val (label, aliases) = collectNeedles(node)
        if (label.isEmpty() && aliases.isEmpty()) return emptyList()

        val hits = timelineEntries.mapNotNull { entry ->
            if (entry.archived) return@mapNotNull null
            val projectLower = entry.project_label?.trim()?.lowercase(Locale.ROOT).orEmpty()
            val tagsLower = entry.tags.map { it.trim().lowercase(Locale.ROOT) }.filter { it.isNotEmpty() }
            val titleLower = entry.title.lowercase(Locale.ROOT)
            val bodyLower = entry.body.lowercase(Locale.ROOT)

            var score = 0
            var via: String? = null

            if (projectLower.isNotEmpty() && (projectLower == label || projectLower in aliases)) {
                score += 14
                via = "所属项目"
            }
            if (tagsLower.any { it == label || it in aliases }) {
                score += 11
                if (via == null) via = "标签关联"
            }
            if (containsSafeNeedle(titleLower, label)) {
                score += 8
                if (via == null) via = "标题提及"
            }
            if (containsSafeNeedle(bodyLower, label)) {
                score += 4
                if (via == null) via = "正文提及"
            }
            for (alias in aliases) {
                if (containsSafeNeedle(titleLower, alias)) {
                    score += 6
                    if (via == null) via = "别名命中"
                    break
                }
                if (containsSafeNeedle(bodyLower, alias)) {
                    score += 3
                    if (via == null) via = "别名提及"
                    break
                }
            }

            if (score > 0 && via != null) {
                CrossLinkedTimelineHit(item = entry, matchedVia = via, score = score)
            } else {
                null
            }
        }

        return hits
            .sortedWith(
                compareByDescending<CrossLinkedTimelineHit> { it.score }
                    .thenByDescending { it.item.occurred_date }
                    .thenByDescending { it.item.occurred_time },
            )
            .take(maxResults.coerceAtLeast(1))
    }

    /**
     * Finds active Knowledge Graph nodes mentioned in [entry] (via project label, tags, title, or body),
     * ranked by match strength and graph connectivity (`relation_count`).
     */
    fun findGraphNodesForTimelineEntry(
        entry: MobileTimelineItem,
        nodes: List<MobileKbNode>,
        maxResults: Int = 6,
    ): List<MobileKbNode> {
        val projectLower = entry.project_label?.trim()?.lowercase(Locale.ROOT).orEmpty()
        val tagsLower = entry.tags.map { it.trim().lowercase(Locale.ROOT) }.filter { it.isNotEmpty() }
        val titleLower = entry.title.lowercase(Locale.ROOT)
        val bodyLower = entry.body.lowercase(Locale.ROOT)

        val scored = nodes.mapNotNull { node ->
            if (node.archived) return@mapNotNull null
            val (label, aliases) = collectNeedles(node)
            if (label.isEmpty() && aliases.isEmpty()) return@mapNotNull null

            var score = 0
            if (projectLower.isNotEmpty() && (projectLower == label || projectLower in aliases)) {
                score += 14
            }
            if (tagsLower.any { it == label || it in aliases }) {
                score += 11
            }
            if (containsSafeNeedle(titleLower, label)) score += 8
            if (containsSafeNeedle(bodyLower, label)) score += 4
            for (alias in aliases) {
                if (containsSafeNeedle(titleLower, alias)) {
                    score += 6
                    break
                }
                if (containsSafeNeedle(bodyLower, alias)) {
                    score += 3
                    break
                }
            }

            if (score > 0) node to score else null
        }

        return scored
            .sortedWith(
                compareByDescending<Pair<MobileKbNode, Int>> { it.second }
                    .thenByDescending { it.first.relation_count }
                    .thenBy { it.first.label.lowercase(Locale.ROOT) },
            )
            .map { it.first }
            .take(maxResults.coerceAtLeast(1))
    }
}
