package memoweave.ui.chat

import memoweave.ui.theme.AppThemeMode
import org.junit.Assert.*
import org.junit.Test

class LocalMobileCommandRouterTest {
    private class FakeActions : LocalMobileActions {
        var vadEnabled: Boolean? = null
        var lastCapture: String? = null
        var lastTheme: AppThemeMode? = null
        var inspected = false
        var synced = false

        override fun setProactiveVad(enabled: Boolean): String {
            vadEnabled = enabled
            return if (enabled) "已开启手机主动感知" else "已关闭手机主动感知"
        }

        override fun startRecording(): String {
            lastCapture = "start"
            return "已开始录音"
        }

        override fun pauseRecording(): String {
            lastCapture = "pause"
            return "已暂停录音"
        }

        override fun stopRecording(): String {
            lastCapture = "stop"
            return "已停止录音"
        }

        override fun setTheme(mode: AppThemeMode): String {
            lastTheme = mode
            return "已切换为${mode.label}"
        }

        override fun inspectStatus(): String {
            inspected = true
            return "连接正常"
        }

        override fun triggerSync(): String {
            synced = true
            return "正在同步"
        }
    }

    @Test
    fun executesLocalPhoneControlCommandsOffline() {
        val actions = FakeActions()

        val vadOn = LocalMobileCommandRouter.tryHandle("开启主动感知", actions)
        assertNotNull(vadOn)
        assertEquals(true, actions.vadEnabled)

        val vadOff = LocalMobileCommandRouter.tryHandle("关闭主动感知", actions)
        assertNotNull(vadOff)
        assertEquals(false, actions.vadEnabled)

        assertNotNull(LocalMobileCommandRouter.tryHandle("开始录音", actions))
        assertEquals("start", actions.lastCapture)

        assertNotNull(LocalMobileCommandRouter.tryHandle("暂停录音", actions))
        assertEquals("pause", actions.lastCapture)

        assertNotNull(LocalMobileCommandRouter.tryHandle("停止录音", actions))
        assertEquals("stop", actions.lastCapture)

        assertNotNull(LocalMobileCommandRouter.tryHandle("切换深色模式", actions))
        assertEquals(AppThemeMode.DARK, actions.lastTheme)

        assertNotNull(LocalMobileCommandRouter.tryHandle("切换浅色模式", actions))
        assertEquals(AppThemeMode.LIGHT, actions.lastTheme)

        assertNotNull(LocalMobileCommandRouter.tryHandle("外观跟随系统", actions))
        assertEquals(AppThemeMode.SYSTEM, actions.lastTheme)

        assertNotNull(LocalMobileCommandRouter.tryHandle("查看采集状态", actions))
        assertTrue(actions.inspected)

        assertNotNull(LocalMobileCommandRouter.tryHandle("现在同步", actions))
        assertTrue(actions.synced)
    }

    @Test
    fun routesDesktopTargetedCommandsToLanInsteadOfInterceptingLocally() {
        val actions = FakeActions()

        assertNull(LocalMobileCommandRouter.tryHandle("切换电脑为深色模式", actions))
        assertNull(LocalMobileCommandRouter.tryHandle("查看电脑采集状态", actions))
        assertNull(LocalMobileCommandRouter.tryHandle("开启电脑主动感知", actions))
        assertNull(LocalMobileCommandRouter.tryHandle("今天有哪些待办", actions))
        assertNull(actions.lastTheme)
        assertNull(actions.vadEnabled)
        assertFalse(actions.inspected)
    }

    @Test
    fun doesNotHijackExplanatoryOrTechnicalQuestions() {
        val actions = FakeActions()
        val questions = listOf(
            "请用两句话解释 CSS prefers-color-scheme 实现深色模式的原理",
            "请用两句话解释 CSS 中 prefers-color-scheme 实现深色模式的原理（不要执行任何命令）。",
            "请解释深色模式和浅色模式的区别",
            "为什么 OLED 屏幕使用深色模式更省电？",
            "如何在网页中实现深色模式切换",
            "Explain in two sentences how CSS prefers-color-scheme enables dark mode.",
            "深色模式对眼睛真的更好吗",
            "介绍一下主动感知 VAD 的工作原理",
            "请解释手机同步到电脑的加密原理",
            "不要执行命令，聊聊夜间模式的设计规范",
        )
        for (q in questions) {
            assertNull("Expected null for explanatory question: $q", LocalMobileCommandRouter.tryHandle(q, actions))
        }
        assertNull(actions.lastTheme)
        assertNull(actions.vadEnabled)
        assertNull(actions.lastCapture)
        assertFalse(actions.inspected)
        assertFalse(actions.synced)
    }

    @Test
    fun matchesNaturalControlPhrasingCleanly() {
        val actions = FakeActions()

        assertNotNull(LocalMobileCommandRouter.tryHandle("把外观切到浅色", actions))
        assertEquals(AppThemeMode.LIGHT, actions.lastTheme)

        assertNotNull(LocalMobileCommandRouter.tryHandle("把外观切到深色", actions))
        assertEquals(AppThemeMode.DARK, actions.lastTheme)

        assertNotNull(LocalMobileCommandRouter.tryHandle("同步到电脑", actions))
        assertTrue(actions.synced)
    }
}
