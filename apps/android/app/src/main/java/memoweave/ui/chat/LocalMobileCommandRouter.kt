package memoweave.ui.chat

import memoweave.ui.theme.AppThemeMode

data class LocalCommandReceipt(
    val reply: String,
    val provider: String = "本机执行",
    val actionSummary: String,
)

interface LocalMobileActions {
    fun setProactiveVad(enabled: Boolean): String
    fun startRecording(): String
    fun pauseRecording(): String
    fun stopRecording(): String
    fun setTheme(mode: AppThemeMode): String
    fun inspectStatus(): String
    fun triggerSync(): String
}

object LocalMobileCommandRouter {
    private val explanatoryRegex = Regex(
        "(写一段|生成一段|写个|帮我写|代码示例|对比表格|请直接用中文回复|设计规范|重构|解释|原理|什么是|为什么|为何|区别|对比|差异|介绍|如何实现|怎么实现|怎么工作|工作原理|概念|定义|教程|优缺点|分析一下|总结一下|如何|怎么|怎样|用[一二两三四五六七八九十\\d]+句话|不要执行|不要调用|伪代码|\\bexplain\\b|\\bhow\\s+does\\b|\\bhow\\s+to\\b|\\bwhat\\s+is\\b|\\bwhy\\s+does\\b|\\bcompare\\b|\\bdifference\\b)",
        RegexOption.IGNORE_CASE,
    )

    private val technicalTopicRegex = Regex(
        "(prefers-color-scheme|@media|media\\s+query|\\bcss\\b|\\bhtml\\b|\\bjavascript\\b|\\btypescript\\b|\\breact\\b|\\bvue\\b|\\bsqlite\\b|\\bkotlin\\b|\\bjava\\b|\\brust\\b|\\bpython\\b|\\bhttp/3\\b|\\bquic\\b|function\\s+|const\\s+|interface\\s+|class\\s+|代码|网页|浏览器|前端)",
        RegexOption.IGNORE_CASE,
    )

    private val themeControlVerbRegex = Regex(
        "(切换|切到|切回|改成|改为|换成|换回|调成|设为|设置|开启|打开|启用|使用|变成|\\bswitch\\b|\\bset\\b|\\benable\\b|\\bturn\\s+on\\b|\\bchange\\b)",
        RegexOption.IGNORE_CASE,
    )

    private val standaloneThemeCommandRegex = Regex(
        "^(深色模式|浅色模式|暗色模式|暗黑模式|亮色模式|夜间模式|日间模式|白天模式|跟随系统|外观跟随系统|主题跟随系统|系统主题|dark\\s*mode|light\\s*mode|system\\s*theme)[。！!]*$",
        RegexOption.IGNORE_CASE,
    )

    private val statusInspectVerbRegex = Regex(
        "(查看|检查|看看|确认|当前|显示|读取|\\bcheck\\b|\\bshow\\b|\\binspect\\b)",
        RegexOption.IGNORE_CASE,
    )

    private val standaloneStatusCommandRegex = Regex(
        "^(连接状态|采集状态|同步状态|收音状态|手机状态|capture\\s*status|sync\\s*status)[。！!]*$",
        RegexOption.IGNORE_CASE,
    )

    fun tryHandle(rawMessage: String, actions: LocalMobileActions): LocalCommandReceipt? {
        val text = rawMessage.trim()
        if (text.isEmpty()) return null
        val lower = text.lowercase()

        // Guard: NEVER hijack explanatory, conceptual, coding, or technical knowledge questions!
        if (looksLikeExplanatoryOrTechnicalQuestion(text, lower)) {
            return null
        }

        // Sync triggers targeting Desktop are initiated locally on the phone!
        if (isSyncTrigger(text, lower)) {
            val detail = actions.triggerSync()
            return LocalCommandReceipt(
                reply = detail,
                provider = "本机同步",
                actionSummary = "已触发立即同步",
            )
        }

        // Commands explicitly mentioning Desktop/PC should route over LAN to Desktop!
        if (targetsDesktop(text, lower)) {
            return null
        }

        // 1. Phone Proactive VAD
        if (text.contains("主动感知") || lower.contains("proactive vad") || text.contains("自动收音") || lower.contains("vad")) {
            val disable = text.contains("关闭") || text.contains("停止") || text.contains("停用") || text.contains("禁用") || lower.contains("off") || lower.contains("disable")
            val enable = !disable && (text.contains("开启") || text.contains("打开") || text.contains("启用") || lower.contains("on") || lower.contains("enable"))
            if (enable || disable) {
                val detail = actions.setProactiveVad(enable)
                val badge = if (enable) "手机主动感知：已开启" else "手机主动感知：已关闭"
                return LocalCommandReceipt(reply = detail, actionSummary = badge)
            }
        }

        // 2. Phone Audio Capture Control
        if (matchesAny(text, "开始录音", "开始收音", "启动录音", "启动收音", "继续录音", "继续收音")) {
            val detail = actions.startRecording()
            return LocalCommandReceipt(reply = detail, actionSummary = "手机收音：启动")
        }
        if (matchesAny(text, "暂停录音", "暂停收音", "暂停监听")) {
            val detail = actions.pauseRecording()
            return LocalCommandReceipt(reply = detail, actionSummary = "手机收音：已暂停")
        }
        if (matchesAny(text, "停止录音", "停止收音", "结束录音", "结束收音")) {
            val detail = actions.stopRecording()
            return LocalCommandReceipt(reply = detail, actionSummary = "手机收音：已停止")
        }

        // 3. Phone App Theme Control
        if (isThemeCommand(text, lower)) {
            val mode = when {
                text.contains("深色") || text.contains("暗色") || text.contains("暗黑") || text.contains("夜间") || lower.contains("dark") -> AppThemeMode.DARK
                text.contains("浅色") || text.contains("亮色") || text.contains("日间") || text.contains("白天") || lower.contains("light") -> AppThemeMode.LIGHT
                text.contains("跟随系统") || text.contains("系统主题") || lower.contains("system") -> AppThemeMode.SYSTEM
                else -> null
            }
            if (mode != null) {
                val detail = actions.setTheme(mode)
                return LocalCommandReceipt(reply = detail, actionSummary = "外观 -> ${mode.label}")
            }
        }

        // 4. Inspect live phone pairing/auth/capture/sync status
        if (isStatusCommand(text, lower)) {
            val detail = actions.inspectStatus()
            return LocalCommandReceipt(reply = detail, actionSummary = "已读取本机状态")
        }

        return null
    }

    private fun looksLikeExplanatoryOrTechnicalQuestion(text: String, lower: String): Boolean {
        if (text.length > 100) return true
        if (text.contains('\n') || text.contains("```")) return true
        if (explanatoryRegex.containsMatchIn(text)) return true
        if (technicalTopicRegex.containsMatchIn(lower)) return true
        if ((text.endsWith("?") || text.endsWith("？")) && !isStatusCommand(text, lower)) {
            return true
        }
        return false
    }

    private fun targetsDesktop(text: String, lower: String): Boolean =
        text.contains("电脑") || text.contains("桌面") || lower.contains("desktop") || lower.contains("pc")

    private fun isSyncTrigger(text: String, lower: String): Boolean {
        if (text.length > 24) return false
        return matchesAny(text, "现在同步", "立即同步", "马上同步", "同步到电脑", "同步草稿", "同步备忘", "同步手机") ||
            lower == "sync now" || lower == "sync"
    }

    private fun isThemeCommand(text: String, lower: String): Boolean {
        if (standaloneThemeCommandRegex.matches(text)) return true
        val hasThemeCue = text.contains("深色") || text.contains("暗色") || text.contains("暗黑") || text.contains("夜间") ||
            text.contains("浅色") || text.contains("亮色") || text.contains("日间") || text.contains("白天") ||
            text.contains("跟随系统") || text.contains("系统主题") ||
            lower.contains("dark mode") || lower.contains("light mode")
        if (!hasThemeCue) return false
        // Require an explicit control verb so conversational/informational mentions NEVER hijack!
        return themeControlVerbRegex.containsMatchIn(text)
    }

    private fun isStatusCommand(text: String, lower: String): Boolean {
        if (standaloneStatusCommandRegex.matches(text)) return true
        val hasStatusTarget = matchesAny(text, "连接状态", "采集状态", "同步状态", "收音状态", "手机状态") ||
            lower.contains("capture status") || lower.contains("sync status")
        if (!hasStatusTarget) return false
        return statusInspectVerbRegex.containsMatchIn(text)
    }

    private fun matchesAny(text: String, vararg phrases: String): Boolean =
        phrases.any { text.contains(it) }
}
