package memoweave.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.syncwire.MobileKbEdge
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileTimelineItem
import memoweave.ui.graph.canonicalGraphKind
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.timeline.visibleTimelineTags

data class ProjectFilterOption(
    val key: String,
    val label: String,
    val timelineCount: Int,
    val relationCount: Int,
    val aliases: List<String> = emptyList(),
)

/**
 * Pure-JVM offline project extraction and filtering helpers for Timeline & Knowledge Graph.
 * Ranks top synced projects by active timeline mentions + graph relation centrality so mobile users
 * can slice their Pocket Second Brain by project in 1 tap with zero network calls.
 */
object OfflineProjectFilter {
    private fun isPureAscii(text: String): Boolean = text.all { it.code < 128 }

    private fun containsTokenSafely(haystack: String, needle: String): Boolean {
        val term = needle.trim()
        if (term.length < 2 || haystack.isBlank()) return false
        if (!isPureAscii(term)) {
            return haystack.contains(term, ignoreCase = true)
        }
        val escaped = Regex.escape(term)
        val regex = Regex("(?<![A-Za-z0-9_])$escaped(?![A-Za-z0-9_])", RegexOption.IGNORE_CASE)
        return regex.containsMatchIn(haystack)
    }

    fun extractTopSyncedProjects(
        timelineEntries: List<MobileTimelineItem>,
        nodes: List<MobileKbNode>,
        maxProjects: Int = 8,
    ): List<ProjectFilterOption> {
        if (maxProjects <= 0) return emptyList()
        data class MutableProj(
            val key: String,
            var label: String,
            var timelineCount: Int = 0,
            var relationCount: Int = 0,
            val aliases: LinkedHashSet<String> = linkedSetOf(),
        )

        val buckets = LinkedHashMap<String, MutableProj>()

        for (node in nodes) {
            if (node.archived) continue
            if (canonicalGraphKind(node.kind) != "project") continue
            val clean = node.label.trim()
            if (clean.isEmpty() || clean.length > 36) continue
            val key = clean.lowercase()
            val entry = buckets.getOrPut(key) { MutableProj(key = key, label = clean) }
            entry.relationCount = maxOf(entry.relationCount, node.relation_count.coerceAtLeast(0L).toInt())
            node.aliases.forEach { alias ->
                val trimmed = alias.trim()
                if (trimmed.length >= 2 && !trimmed.equals(clean, ignoreCase = true)) {
                    entry.aliases.add(trimmed)
                }
            }
        }

        for (item in timelineEntries) {
            if (item.archived) continue
            val proj = item.project_label?.trim().orEmpty()
            if (proj.isEmpty() || proj.length > 36) continue
            val key = proj.lowercase()
            val entry = buckets.getOrPut(key) { MutableProj(key = key, label = proj) }
            entry.timelineCount++
        }

        return buckets.values
            .sortedWith(
                compareByDescending<MutableProj> { it.timelineCount * 3 + it.relationCount }
                    .thenByDescending { it.timelineCount }
                    .thenByDescending { it.relationCount }
                    .thenBy { it.label.lowercase() },
            )
            .take(maxProjects)
            .map {
                ProjectFilterOption(
                    key = it.key,
                    label = it.label,
                    timelineCount = it.timelineCount,
                    relationCount = it.relationCount,
                    aliases = it.aliases.toList(),
                )
            }
    }

    fun textMatchesProject(
        text: String?,
        project: ProjectFilterOption?,
    ): Boolean {
        if (project == null) return true
        val content = text?.trim().orEmpty()
        if (content.isEmpty()) return false
        if (content.equals(project.label.trim(), ignoreCase = true)) return true
        if (project.aliases.any { it.equals(content, ignoreCase = true) }) return true
        val terms = listOf(project.label) + project.aliases
        return terms.any { term -> containsTokenSafely(content, term) }
    }

    fun itemMatchesProject(
        item: MobileTimelineItem,
        project: ProjectFilterOption?,
    ): Boolean {
        if (project == null) return true
        val targetKey = project.key
        val itemProj = item.project_label?.trim()?.lowercase().orEmpty()
        if (itemProj == targetKey) return true
        if (project.aliases.any { it.equals(itemProj, ignoreCase = true) }) return true

        val tags = visibleTimelineTags(item.tags)
        if (tags.any { tag ->
                tag.equals(project.label, ignoreCase = true) ||
                    project.aliases.any { it.equals(tag, ignoreCase = true) }
            }
        ) {
            return true
        }

        return textMatchesProject(item.title, project) || textMatchesProject(item.body, project)
    }

    fun filterGraphNodesByProject(
        rankedNodes: List<Pair<MobileKbNode, LocalSearchMatch>>,
        allNodes: List<MobileKbNode>,
        allEdges: List<MobileKbEdge>,
        project: ProjectFilterOption?,
    ): List<Pair<MobileKbNode, LocalSearchMatch>> {
        if (project == null) return rankedNodes
        val terms = (listOf(project.label) + project.aliases)
            .map { it.trim() }
            .filter { it.isNotEmpty() }

        val matchedProjectIds = HashSet<String>()
        for (node in allNodes) {
            if (node.archived) continue
            val labelMatches = terms.any { it.equals(node.label.trim(), ignoreCase = true) }
            val aliasMatches = node.aliases.any { alias -> terms.any { it.equals(alias.trim(), ignoreCase = true) } }
            if (labelMatches || (canonicalGraphKind(node.kind) == "project" && aliasMatches)) {
                matchedProjectIds.add(node.id)
            }
        }

        val oneHopNeighborIds = HashSet<String>()
        if (matchedProjectIds.isNotEmpty()) {
            for (edge in allEdges) {
                if (edge.from in matchedProjectIds) oneHopNeighborIds.add(edge.to)
                if (edge.to in matchedProjectIds) oneHopNeighborIds.add(edge.from)
            }
        }

        return rankedNodes.filter { (node, _) ->
            if (node.id in matchedProjectIds || node.id in oneHopNeighborIds) return@filter true
            if (node.tags.any { tag -> terms.any { it.equals(tag.trim(), ignoreCase = true) } }) return@filter true
            terms.any { term ->
                containsTokenSafely(node.label, term) || containsTokenSafely(node.summary, term)
            }
        }
    }
}

@Composable
fun OfflineProjectFilterStrip(
    projects: List<ProjectFilterOption>,
    selectedProjectKey: String?,
    onSelectProject: (ProjectFilterOption?) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (projects.isEmpty()) return
    val colors = MemoWeaveTheme.colors
    LazyRow(
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(end = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        item(key = "proj-all") {
            val selected = selectedProjectKey == null
            val bg by animateColorAsState(
                if (selected) colors.indigoSoft else colors.surface,
                tween(180),
                label = "proj-all-bg",
            )
            val border by animateColorAsState(
                if (selected) colors.indigo else colors.border,
                tween(180),
                label = "proj-all-border",
            )
            Surface(
                onClick = { onSelectProject(null) },
                shape = RoundedCornerShape(99.dp),
                color = bg,
                border = BorderStroke(1.dp, border),
                modifier = Modifier.semantics {
                    contentDescription = "显示全部项目${if (selected) "，已选中" else ""}"
                },
            ) {
                Text(
                    "全部项目",
                    style = MaterialTheme.typography.labelSmall.copy(
                        color = if (selected) colors.indigo else colors.textSecondary,
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    ),
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                    maxLines = 1,
                )
            }
        }
        items(projects, key = { "proj-${it.key}" }) { option ->
            val selected = selectedProjectKey == option.key
            val bg by animateColorAsState(
                if (selected) colors.indigoSoft else colors.surface,
                tween(180),
                label = "proj-bg-${option.key}",
            )
            val border by animateColorAsState(
                if (selected) colors.indigo else colors.border,
                tween(180),
                label = "proj-border-${option.key}",
            )
            val fg by animateColorAsState(
                if (selected) colors.indigo else colors.textSecondary,
                tween(180),
                label = "proj-fg-${option.key}",
            )
            Surface(
                onClick = { onSelectProject(if (selected) null else option) },
                shape = RoundedCornerShape(99.dp),
                color = bg,
                border = BorderStroke(1.dp, border),
                modifier = Modifier.semantics {
                    contentDescription = "按项目「${option.label}」筛选${if (selected) "，已选中，点击取消" else ""}"
                },
            ) {
                Row(
                    modifier = Modifier
                        .widthIn(max = 180.dp)
                        .padding(horizontal = 10.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        option.label,
                        style = MaterialTheme.typography.labelSmall.copy(
                            color = fg,
                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (option.timelineCount > 0) {
                        Text(
                            "${option.timelineCount}",
                            style = MaterialTheme.typography.labelSmall.copy(
                                color = if (selected) colors.indigo else colors.textMuted,
                                fontFeatureSettings = "tnum",
                            ),
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}
