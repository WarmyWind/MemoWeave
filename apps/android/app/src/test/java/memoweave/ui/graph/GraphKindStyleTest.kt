package memoweave.ui.graph

import memoweave.syncwire.MobileKbNode
import memoweave.ui.theme.DarkMemoWeavePalette
import memoweave.ui.theme.LightMemoWeavePalette
import memoweave.ui.theme.ThemeContrast
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class GraphKindStyleTest {
    private val asciiLetters = Regex("[A-Za-z]")

    private val expectedLabels = mapOf(
        "observation" to "观察",
        "speech_observation" to "原话观察",
        "raw_observation" to "原话观察",
        "audio" to "录音",
        "recording" to "录音",
        "system_audio" to "录音",
        "imported_audio" to "录音",
        "voice" to "语音",
        "voice_note" to "语音",
        "mobile_audio" to "语音",
        "mic" to "语音",
        "microphone" to "语音",
        "transcript" to "转录",
        "screen" to "屏幕",
        "window" to "屏幕",
        "image" to "图片",
        "screenshot" to "图片",
        "picture" to "图片",
        "imported_image" to "图片",
        "document" to "文档",
        "doc" to "文档",
        "file" to "文档",
        "pdf" to "文档",
        "note" to "笔记",
        "memo" to "笔记",
        "work_event" to "记录",
        "event" to "事件",
        "meeting" to "会议",
        "milestone" to "里程碑",
        "source" to "资料",
        "chat" to "对话",
        "message" to "对话",
        "task" to "任务",
        "todo" to "任务",
        "decision" to "决策",
        "fact" to "记忆",
        "person" to "人物",
        "project" to "项目",
        "topic" to "主题",
        "theme" to "主题",
        "organization" to "组织",
        "org" to "组织",
        "location" to "地点",
        "place" to "地点",
        "concept" to "概念",
        "mobile" to "手机",
        "other" to "其他",
        "unknown" to "其他",
    )

    @Test
    fun mapsAllKnownKindsCaseInsensitivelyToChinese() {
        for ((kind, expected) in expectedLabels) {
            for (variant in listOf(kind, kind.uppercase(), "  ${kind.replaceFirstChar { it.uppercase() }}  ")) {
                val actual = graphKindLabel(variant)
                assertEquals("kind=$variant", expected, actual)
                assertTrue("non-empty for $variant", actual.isNotEmpty())
                assertFalse("no ASCII English for $variant: $actual", asciiLetters.containsMatchIn(actual))
            }
        }
    }

    @Test
    fun neverLeaksUnknownAsciiAndPreservesChineseCustomKinds() {
        assertEquals("其他", graphKindLabel(""))
        assertEquals("其他", graphKindLabel("   "))
        assertEquals("其他", graphKindLabel("mystery_kind_v2"))
        assertEquals("自定义类型", graphKindLabel("  自定义类型  "))
    }

    @Test
    fun badgesMatchLabelsAndMeetContrastInBothThemes() {
        val palettes = listOf("light" to LightMemoWeavePalette, "dark" to DarkMemoWeavePalette)
        for ((themeName, palette) in palettes) {
            for (kind in expectedLabels.keys + listOf("unknown_raw")) {
                val badge = graphKindBadge(kind, palette)
                assertEquals(graphKindLabel(kind), badge.label)
                val cr = ThemeContrast.contrastRatio(badge.fg, badge.bg)
                assertTrue("$themeName $kind badge CR >= 4.5, was $cr", cr >= 4.5)
            }
        }
        assertEquals(LightMemoWeavePalette.amberSurface, graphKindBadge("observation", LightMemoWeavePalette).bg)
        assertEquals(LightMemoWeavePalette.cyanSoft, graphKindBadge("audio", LightMemoWeavePalette).bg)
        assertEquals(LightMemoWeavePalette.violetSoft, graphKindBadge("topic", LightMemoWeavePalette).bg)
    }

    @Test
    fun filterMatchesCanonicalKindAliasesAndPrimaryChipsAlign() {
        for ((code, label) in GRAPH_PRIMARY_KINDS.filter { it.first != "all" } + GRAPH_EDITABLE_KINDS) {
            assertEquals("chip=$code", graphKindLabel(code), label)
        }
        fun node(kind: String) = MobileKbNode(
            aliases = emptyList(), archived = false, id = "n-$kind", kind = kind,
            label = "测试节点", project_id = null, relation_count = 0,
            role = null, summary = "", tags = emptyList(), verified = false,
        )
        assertTrue(node(" DOC ").matchesGraphFilter("document", false, ""))
        assertTrue(node("pdf").matchesGraphFilter("document", false, ""))
        assertTrue(node("work_event").matchesGraphFilter("event", false, ""))
        assertTrue(node("memo").matchesGraphFilter("note", false, ""))
        assertTrue(node("theme").matchesGraphFilter("topic", false, ""))
        assertFalse(node("audio").matchesGraphFilter("document", false, ""))
    }

    @Test
    fun relationLabelLocalizesRawKeysAndKeepsCustomChinese() {
        assertEquals("来源依据", graphRelationLabel("来源依据", "evidence"))
        assertEquals("主导推进", graphRelationLabel("主导推进", "custom_rel"))
        assertEquals("需求关联", graphRelationLabel("work_requirement", "work_requirement"))
        assertEquals("原始观察", graphRelationLabel("", "observed_in"))
        assertEquals("历史事实", graphRelationLabel("  HISTORICAL_FACT ", ""))
        assertEquals("关联", graphRelationLabel("", "unknown_edge_type"))
        assertEquals("关联", graphRelationLabel("", ""))
    }
}
