package memoweave.ui.feedback

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FeedbackModelsTest {
    @Test
    fun buildsSanitizedAndroidDiagnosticsAndPrefilledGitHubIssueUrl() {
        val diag = buildSanitizedAndroidDiagnostics(
            appVersion = "0.1.30",
            versionCode = 30,
            sdkInt = 35,
            manufacturer = "Xiaomi",
            darkTheme = true,
            paired = true,
            proactiveEnabled = true,
        )
        assertTrue(diag.contains("v0.1.30 (30)"))
        assertTrue(diag.contains("API 35"))
        assertTrue(diag.contains("dark"))
        assertFalse("Must never contain local LAN IP", diag.contains("192.168."))

        val url = buildGitHubIssueUrl(
            FeedbackDraft(
                category = FeedbackCategory.UX,
                title = "深色模式很好看",
                description = "希望图谱支持双指缩放",
                includeDiagnostics = true,
                diagnosticsText = diag,
            ),
        )
        assertTrue(url.startsWith("https://github.com/WarmyWind/MemoWeave/issues/new?"))
        assertTrue(url.contains("user-feedback"))
        assertTrue(url.contains("v0.1.30"))
    }

    @Test
    fun validatesHttpsFeedbackEndpointsOnly() {
        assertTrue(isValidFeedbackEndpoint("https://memoweave-feedback-relay.example.workers.dev"))
        assertFalse(isValidFeedbackEndpoint("http://insecure.example.com"))
        assertFalse(isValidFeedbackEndpoint(""))
    }
}
