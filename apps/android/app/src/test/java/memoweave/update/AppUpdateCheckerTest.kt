package memoweave.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AppUpdateCheckerTest {
    @Test
    fun parsesUnifiedLatestJsonAndroidBlockWithoutConfusingDesktopVersion() {
        val sha = "a".repeat(64)
        val raw = """
            {
              "version": "0.1.65",
              "notes": "Precision Aero & Auto-Update",
              "pub_date": "2026-12-24T08:00:00Z",
              "platforms": {
                "windows-x86_64": {
                  "url": "https://github.com/WarmyWind/MemoWeave/releases/latest/download/MemoWeave_0.1.65_x64-setup.exe",
                  "sha256": "${"b".repeat(64)}"
                },
                "android-arm64-v8a": {
                  "version": "0.1.30",
                  "version_code": 30,
                  "url": "https://github.com/WarmyWind/MemoWeave/releases/latest/download/app-arm64-v8a-release.apk",
                  "sha256": "$sha",
                  "size_bytes": 31300000
                }
              }
            }
        """.trimIndent()

        val newer = parseAndroidUpdatePayload(raw, "0.1.29", 29)
        assertTrue(newer.updateAvailable)
        assertEquals("0.1.30", newer.latestVersion)
        assertEquals(30, newer.latestVersionCode)
        assertEquals(sha, newer.expectedSha256)
        assertEquals("https://github.com/WarmyWind/MemoWeave/releases/latest/download/app-arm64-v8a-release.apk", newer.apkDownloadUrl)

        val same = parseAndroidUpdatePayload(raw, "0.1.30", 30)
        assertFalse(same.updateAvailable)
    }

    @Test
    fun ignoresDesktopOnlyLatestJsonWhenAndroidPlatformMissing() {
        val raw = """
            {
              "version": "0.9.0",
              "platforms": {
                "windows-x86_64": {
                  "url": "https://github.com/WarmyWind/MemoWeave/releases/latest/download/MemoWeave_0.9.0_x64-setup.exe"
                }
              }
            }
        """.trimIndent()
        val info = parseAndroidUpdatePayload(raw, "0.1.29", 29)
        assertFalse(info.updateAvailable)
        assertNull(info.apkDownloadUrl)
    }

    @Test
    fun parsesGitHubReleasesApiPayloadAndDigest() {
        val sha = "d".repeat(64)
        val raw = """
            {
              "tag_name": "v0.1.31",
              "body": "Android release notes",
              "published_at": "2026-12-25T00:00:00Z",
              "html_url": "https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.31",
              "assets": [
                {
                  "name": "MemoWeave-android-0.1.31-arm64-v8a.apk",
                  "browser_download_url": "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.31/MemoWeave-android-0.1.31-arm64-v8a.apk",
                  "digest": "sha256:$sha",
                  "size": 31000000
                }
              ]
            }
        """.trimIndent()
        val info = parseAndroidUpdatePayload(raw, "0.1.29", 29)
        assertTrue(info.updateAvailable)
        assertEquals("0.1.31", info.latestVersion)
        assertEquals(sha, info.expectedSha256)
        assertEquals("https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.31", info.releasePageUrl)
    }

    @Test
    fun bannerRespectsDismissedVersion() {
        val info = AppUpdateInfo(
            currentVersion = "0.1.29",
            currentVersionCode = 29,
            latestVersion = "0.1.30",
            latestVersionCode = 30,
            updateAvailable = true,
            pubDate = null,
            releaseNotes = null,
            apkDownloadUrl = "https://github.com/WarmyWind/MemoWeave/releases/latest/download/app-arm64-v8a-release.apk",
            releasePageUrl = OfficialUpdateChannel.DEFAULT_RELEASES_PAGE_URL,
            expectedSha256 = null,
            apkSizeBytes = null,
            message = "发现新版本",
        )
        assertTrue(AppUpdateUiState(info = info, dismissedVersion = null).bannerVisible)
        assertFalse(AppUpdateUiState(info = info, dismissedVersion = "v0.1.30").bannerVisible)
        assertTrue(AppUpdateUiState(info = info, dismissedVersion = "0.1.29").bannerVisible)
    }

    @Test
    fun downloadMirrorRouterRewritesGithubAndSelectsFastestChinaNode() {
        val cnNode = DownloadMirrorRouter.builtinNodes.first { it.id == "cn-edgeone" }
        val apkUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.67/MemoWeave_0.1.31_android-arm64-v8a.apk"
        assertEquals(
            "https://edgeone.gh-proxy.org/$apkUrl",
            DownloadMirrorRouter.rewriteUrlForNode(apkUrl, cnNode),
        )
        assertNull(DownloadMirrorRouter.rewriteUrlForNode("https://intranet.corp.example/app.apk", cnNode))

        val bucketNode = MirrorNodeInfo("cn-oss", "OSS", "cn", "release_base", "https://dl.memoweave.cn/releases/", 1)
        assertEquals(
            "https://dl.memoweave.cn/releases/v0.1.67/MemoWeave_0.1.31_android-arm64-v8a.apk",
            DownloadMirrorRouter.rewriteUrlForNode(apkUrl, bucketNode),
        )

        // Direct < 650ms wins; slow direct in China selects fastest China mirror
        assertEquals(
            "github-direct",
            DownloadMirrorRouter.selectBestAutoNode(
                DownloadMirrorRouter.builtinNodes,
                mapOf("github-direct" to 250L, "cn-hk" to 200L),
                chinaHint = true,
            ),
        )
        assertEquals(
            "cn-hk",
            DownloadMirrorRouter.selectBestAutoNode(
                DownloadMirrorRouter.builtinNodes,
                mapOf("github-direct" to 5100L, "cn-edgeone" to 880L, "cn-hk" to 390L),
                chinaHint = true,
            ),
        )
    }

    @Test
    fun ed25519VerifierRejectsInvalidSignature() {
        val badSig = java.util.Base64.getEncoder().encodeToString(ByteArray(64) { 1 })
        assertFalse(
            Ed25519ManifestVerifier.verifyBase64(
                OfficialUpdateChannel.OFFICIAL_ED25519_PUBKEY_B64,
                "0.1.31",
                "a".repeat(64),
                "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.67/MemoWeave_0.1.31_android-arm64-v8a.apk",
                badSig,
            ),
        )
    }
}
