package memoweave.ui.graph

import androidx.compose.ui.graphics.Color
import java.util.Locale
import memoweave.syncwire.MobileKbNode
import memoweave.ui.theme.MemoWeavePalette

data class GraphKindBadge(
    val label: String,
    val bg: Color,
    val fg: Color,
)

val GRAPH_PRIMARY_KINDS = listOf(
    "all" to "全部",
    "project" to "项目",
    "person" to "人物",
    "topic" to "主题",
    "decision" to "决策",
    "note" to "笔记",
)

private fun normalizeGraphKind(kind: String): String = kind.trim().lowercase(Locale.ROOT)

private fun isChineseOrNonAscii(value: String): Boolean = value.any { it.code > 0x7F }

fun canonicalGraphKind(kind: String): String = when (normalizeGraphKind(kind)) {
    "project" -> "project"
    "person" -> "person"
    "topic", "theme" -> "topic"
    "decision" -> "decision"
    "note", "memo" -> "note"
    "document", "doc", "file", "pdf" -> "document"
    "event", "work_event", "meeting", "milestone" -> "event"
    "observation", "speech_observation", "raw_observation" -> "observation"
    "audio", "recording", "voice", "voice_note", "mobile_audio",
    "mic", "microphone", "system_audio", "imported_audio" -> "audio"
    "transcript" -> "transcript"
    "screen", "window" -> "screen"
    "image", "screenshot", "picture", "imported_image" -> "image"
    "source" -> "source"
    "task", "todo" -> "task"
    "fact" -> "fact"
    "chat", "message" -> "chat"
    "organization", "org" -> "organization"
    "location", "place" -> "location"
    "concept" -> "concept"
    "mobile" -> "mobile"
    else -> "other"
}

val GRAPH_EDITABLE_KINDS = listOf(
    "project" to "项目",
    "person" to "人物",
    "topic" to "主题",
    "decision" to "决策",
    "note" to "笔记",
)

fun graphKindLabel(kind: String): String {
    val trimmed = kind.trim()
    return when (trimmed.lowercase(Locale.ROOT)) {
        "project" -> "项目"
        "person" -> "人物"
        "topic", "theme" -> "主题"
        "decision" -> "决策"
        "note", "memo" -> "笔记"
        "document", "doc", "file", "pdf" -> "文档"
        "event" -> "事件"
        "work_event" -> "记录"
        "meeting" -> "会议"
        "milestone" -> "里程碑"
        "observation" -> "观察"
        "speech_observation", "raw_observation" -> "原话观察"
        "audio", "recording", "system_audio", "imported_audio" -> "录音"
        "voice", "voice_note", "mobile_audio", "mic", "microphone" -> "语音"
        "transcript" -> "转录"
        "screen", "window" -> "屏幕"
        "image", "screenshot", "picture", "imported_image" -> "图片"
        "source" -> "资料"
        "task", "todo" -> "任务"
        "fact" -> "记忆"
        "chat", "message" -> "对话"
        "organization", "org" -> "组织"
        "location", "place" -> "地点"
        "concept" -> "概念"
        "mobile" -> "手机"
        "other", "unknown", "" -> "其他"
        else -> if (isChineseOrNonAscii(trimmed)) trimmed else "其他"
    }
}

fun graphKindBadge(kind: String, colors: MemoWeavePalette): GraphKindBadge {
    val label = graphKindLabel(kind)
    val normalized = normalizeGraphKind(kind)
    val (bg, fg) = when {
        normalized == "meeting" -> colors.indigoSoft to colors.indigo
        normalized == "milestone" -> colors.violetSoft to colors.violet
        else -> when (canonicalGraphKind(normalized)) {
            "project", "task", "chat", "mobile" -> colors.brandSoft to colors.brandDark
            "person", "screen", "organization" -> colors.indigoSoft to colors.indigo
            "topic", "fact", "concept" -> colors.violetSoft to colors.violet
            "decision", "observation" -> colors.amberSurface to colors.amberText
            "note", "audio" -> colors.cyanSoft to colors.cyan
            "event", "location" -> colors.greenSurface to colors.green
            else -> colors.surfaceMuted to colors.textSecondary
        }
    }
    return GraphKindBadge(label, bg, fg)
}

fun MobileKbNode.matchesGraphFilter(kindFilter: String, showArchived: Boolean, queryLower: String): Boolean {
    if (archived != showArchived) return false
    val normalizedFilter = normalizeGraphKind(kindFilter)
    if (normalizedFilter != "all" && canonicalGraphKind(kind) != canonicalGraphKind(normalizedFilter)) return false
    if (queryLower.isEmpty()) return true
    return label.lowercase().contains(queryLower) ||
        summary.lowercase().contains(queryLower) ||
        (role?.lowercase()?.contains(queryLower) == true) ||
        aliases.any { it.lowercase().contains(queryLower) } ||
        tags.any { it.lowercase().contains(queryLower) }
}

private val GRAPH_RELATION_LABELS = mapOf(
    "speaker" to "发言",
    "mentioned_in" to "提及",
    "mentions" to "提及",
    "assigned_by" to "交办人",
    "assigned_to" to "承接人",
    "co_participant" to "共同参与",
    "participant" to "参与",
    "project" to "属于项目",
    "depends_on" to "依赖",
    "decision" to "决策",
    "task" to "任务关联",
    "subject" to "主题关联",
    "evidence" to "来源依据",
    "observed_in" to "原始观察",
    "candidate_fact" to "事实候选",
    "confirmed_fact" to "已确认事实",
    "historical_fact" to "历史事实",
    "version_candidate" to "版本候选",
    "related_work" to "关联工作",
    "shared_evidence" to "共同依据",
    "work_requirement" to "需求关联",
    "work_action" to "动作关联",
    "work_product" to "产物关联",
    "work_feedback" to "反馈关联",
    "work_change" to "变更关联",
)

fun graphRelationLabel(relationLabel: String, relation: String = ""): String {
    val explicit = relationLabel.trim()
    if (explicit.isNotEmpty()) {
        return GRAPH_RELATION_LABELS[explicit.lowercase(Locale.ROOT)] ?: explicit
    }
    val key = relation.trim()
    if (key.isNotEmpty()) {
        return GRAPH_RELATION_LABELS[key.lowercase(Locale.ROOT)]
            ?: if (isChineseOrNonAscii(key)) key else "关联"
    }
    return "关联"
}
