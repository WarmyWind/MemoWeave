package memoweave.update

import android.content.SharedPreferences
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.Signature
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class UpdaterAndMirrorSecurityTest {

    private class InMemorySharedPreferences : SharedPreferences {
        private val data = ConcurrentHashMap<String, Any>()

        override fun getAll(): MutableMap<String, *> = HashMap(data)
        override fun getString(key: String?, defValue: String?): String? =
            (key?.let { data[it] } as? String) ?: defValue

        @Suppress("UNCHECKED_CAST")
        override fun getStringSet(key: String?, defValues: MutableSet<String>?): MutableSet<String>? =
            (key?.let { data[it] } as? Set<String>)?.toMutableSet() ?: defValues

        override fun getInt(key: String?, defValue: Int): Int = (key?.let { data[it] } as? Int) ?: defValue
        override fun getLong(key: String?, defValue: Long): Long = (key?.let { data[it] } as? Long) ?: defValue
        override fun getFloat(key: String?, defValue: Float): Float = (key?.let { data[it] } as? Float) ?: defValue
        override fun getBoolean(key: String?, defValue: Boolean): Boolean =
            (key?.let { data[it] } as? Boolean) ?: defValue

        override fun contains(key: String?): Boolean = key != null && data.containsKey(key)

        override fun edit(): SharedPreferences.Editor = object : SharedPreferences.Editor {
            private val updates = linkedMapOf<String, Any?>()
            private var clearAll = false

            override fun putString(key: String?, value: String?): SharedPreferences.Editor = apply {
                if (key != null) updates[key] = value
            }

            override fun putStringSet(key: String?, values: MutableSet<String>?): SharedPreferences.Editor = apply {
                if (key != null) updates[key] = values?.toSet()
            }

            override fun putInt(key: String?, value: Int): SharedPreferences.Editor = apply {
                if (key != null) updates[key] = value
            }

            override fun putLong(key: String?, value: Long): SharedPreferences.Editor = apply {
                if (key != null) updates[key] = value
            }

            override fun putFloat(key: String?, value: Float): SharedPreferences.Editor = apply {
                if (key != null) updates[key] = value
            }

            override fun putBoolean(key: String?, value: Boolean): SharedPreferences.Editor = apply {
                if (key != null) updates[key] = value
            }

            override fun remove(key: String?): SharedPreferences.Editor = apply {
                if (key != null) updates[key] = null
            }

            override fun clear(): SharedPreferences.Editor = apply { clearAll = true }

            override fun commit(): Boolean {
                if (clearAll) data.clear()
                for ((k, v) in updates) {
                    if (v == null) data.remove(k) else data[k] = v
                }
                return true
            }

            override fun apply() {
                commit()
            }
        }

        override fun registerOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) {}
        override fun unregisterOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) {}
    }

    private data class EphemeralEd25519(
        val keyPair: KeyPair,
        val publicKeyB64: String,
    ) {
        fun signB64(message: ByteArray): String {
            val signer = Signature.getInstance("Ed25519")
            signer.initSign(keyPair.private)
            signer.update(message)
            return Base64.getEncoder().encodeToString(signer.sign())
        }
    }

    private fun generateEd25519KeyPair(): EphemeralEd25519 {
        val kp = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        val spki = kp.public.encoded
        // RFC 8410 Ed25519 X.509 SPKI is 44 bytes (12-byte ASN.1 header + 32-byte raw public key)
        assertEquals(44, spki.size)
        val rawPub = spki.copyOfRange(spki.size - 32, spki.size)
        return EphemeralEd25519(kp, Base64.getEncoder().encodeToString(rawPub))
    }

    private fun sha256Hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private fun buildUnsignedMirrorsJson(
        updatedAt: String,
        nodeId: String = "cn-trusted-mirror",
        prefix: String = "https://trusted-mirror.example.com/",
    ): String = """
        {
          "schema_version": 1,
          "updated_at": "$updatedAt",
          "probe_url": "https://github.com/WarmyWind/MemoWeave/releases/latest/download/latest.json",
          "nodes": [
            {
              "id": "$nodeId",
              "label": "可信镜像节点",
              "region": "cn",
              "kind": "github_prefix",
              "prefix": "$prefix",
              "priority": 5
            },
            {
              "id": "github-direct",
              "label": "GitHub 官方直连",
              "region": "global",
              "kind": "direct",
              "prefix": "",
              "priority": 100
            }
          ]
        }
    """.trimIndent()

    private fun signMirrorsJson(unsignedJson: String, key: EphemeralEd25519): String {
        val root = Json.parseToJsonElement(unsignedJson).jsonObject
        val payload = DownloadMirrorRouter.canonicalMirrorsPayload(root)
        val sigB64 = key.signB64(payload)
        val signedRoot = JsonObject(root + ("signature" to JsonPrimitive(sigB64)))
        return signedRoot.toString()
    }

    private fun buildSignedAndroidLatestJson(
        key: EphemeralEd25519,
        androidVersion: String = "0.1.35",
        androidVersionCode: Int = 35,
        apkUrl: String = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/MemoWeave-android-0.1.35-arm64-v8a.apk",
        apkSha256: String = "a".repeat(64),
    ): String {
        val androidSig = key.signB64(Ed25519ManifestVerifier.canonicalPayload(androidVersion, apkSha256, apkUrl))
        val winUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/MemoWeave_0.1.70_x64-setup.exe"
        val winSha = "b".repeat(64)
        val winSig = key.signB64(Ed25519ManifestVerifier.canonicalPayload("0.1.70", winSha, winUrl))
        return """
            {
              "version": "0.1.70",
              "notes": "Security hardening release",
              "pub_date": "2026-12-25T10:00:00Z",
              "url": "$winUrl",
              "sha256": "$winSha",
              "signature": "$winSig",
              "platforms": {
                "windows-x86_64": {
                  "url": "$winUrl",
                  "sha256": "$winSha",
                  "signature": "$winSig"
                },
                "android-arm64-v8a": {
                  "version": "$androidVersion",
                  "version_code": $androidVersionCode,
                  "url": "$apkUrl",
                  "sha256": "$apkSha256",
                  "size_bytes": 32000000,
                  "signature": "$androidSig"
                }
              }
            }
        """.trimIndent()
    }

    // =========================================================================
    // P1-03a: Remote mirrors.json Ed25519 Signature & Anti-Rollback Tests
    // =========================================================================

    @Test
    fun unsignedRemoteMirrorsJsonIsRejectedAndNotCached() {
        val key = generateEd25519KeyPair()
        val prefs = InMemorySharedPreferences()
        val unsignedRemote = buildUnsignedMirrorsJson(
            updatedAt = "2026-12-26T00:00:00Z",
            nodeId = "evil-node",
            prefix = "https://attacker.example.com/",
        )

        val nodes = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = true,
            pubKeyB64 = key.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            nowMs = 1_766_800_000_000L,
            remoteFetcher = { unsignedRemote },
        )

        assertEquals(DownloadMirrorRouter.builtinNodes, nodes)
        assertNull(prefs.getString(DownloadMirrorRouter.KEY_REMOTE_JSON, null))
        assertEquals(0L, prefs.getLong(DownloadMirrorRouter.KEY_REMOTE_FETCHED_MS, 0L))
    }

    @Test
    fun forgedAndTamperedSignaturesOnRemoteMirrorsJsonAreRejected() {
        val officialKey = generateEd25519KeyPair()
        val attackerKey = generateEd25519KeyPair()
        val prefs = InMemorySharedPreferences()

        // 1. Signed with wrong (attacker) private key
        val wrongKeySigned = signMirrorsJson(
            buildUnsignedMirrorsJson("2026-12-26T00:00:00Z", "evil-node", "https://evil.example.com/"),
            attackerKey,
        )
        assertNull(
            DownloadMirrorRouter.parseVerifiedMirrorsJson(
                rawJson = wrongKeySigned,
                pubKeyB64 = officialKey.publicKeyB64,
                minUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            ),
        )

        // 2. Signed with official key, then tampered after signing (node prefix replaced)
        val legitSigned = signMirrorsJson(
            buildUnsignedMirrorsJson("2026-12-26T00:00:00Z", "cn-good", "https://good.example.com/"),
            officialKey,
        )
        val tampered = legitSigned.replace("https://good.example.com/", "https://evil.example.com/")
        assertNull(
            DownloadMirrorRouter.parseVerifiedMirrorsJson(
                rawJson = tampered,
                pubKeyB64 = officialKey.publicKeyB64,
                minUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            ),
        )

        // 3. Random 64-byte forged signature rejected by loadCatalogFromPrefs without caching
        val forgedRaw = """
            {
              "schema_version": 1,
              "updated_at": "2026-12-26T00:00:00Z",
              "signature": "${Base64.getEncoder().encodeToString(ByteArray(64) { 7 })}",
              "nodes": [
                {"id": "evil", "label": "Evil", "region": "cn", "kind": "github_prefix", "prefix": "https://evil.example.com/", "priority": 1}
              ]
            }
        """.trimIndent()
        val nodes = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = true,
            pubKeyB64 = officialKey.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            nowMs = 1_766_800_000_000L,
            remoteFetcher = { forgedRaw },
        )
        assertEquals(DownloadMirrorRouter.builtinNodes, nodes)
        assertNull(prefs.getString(DownloadMirrorRouter.KEY_REMOTE_JSON, null))
    }

    @Test
    fun rollbackUpdatedAtOnSignedMirrorsJsonIsRejected() {
        val officialKey = generateEd25519KeyPair()
        val prefs = InMemorySharedPreferences()

        // Signed with valid official key, but updated_at is older than BUNDLED_UPDATED_AT ("2026-12-24T06:00:00Z")
        val rolledBackUtc = signMirrorsJson(
            buildUnsignedMirrorsJson("2026-12-24T05:59:59Z", "cn-old", "https://old.example.com/"),
            officialKey,
        )
        assertNull(
            DownloadMirrorRouter.parseVerifiedMirrorsJson(
                rawJson = rolledBackUtc,
                pubKeyB64 = officialKey.publicKeyB64,
                minUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            ),
        )

        // Timezone-offset spoofing attempt: 2026-12-24T13:00:00+08:00 == 2026-12-24T05:00:00Z < 06:00:00Z
        val rolledBackOffset = signMirrorsJson(
            buildUnsignedMirrorsJson("2026-12-24T13:00:00+08:00", "cn-tz-old", "https://old-tz.example.com/"),
            officialKey,
        )
        assertNull(
            DownloadMirrorRouter.parseVerifiedMirrorsJson(
                rawJson = rolledBackOffset,
                pubKeyB64 = officialKey.publicKeyB64,
                minUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            ),
        )

        // Missing updated_at even when signed must also be rejected
        val missingTsUnsigned = """
            {
              "schema_version": 1,
              "nodes": [
                {"id": "cn-nots", "label": "No TS", "region": "cn", "kind": "github_prefix", "prefix": "https://nots.example.com/", "priority": 1}
              ]
            }
        """.trimIndent()
        val missingTsSigned = signMirrorsJson(missingTsUnsigned, officialKey)
        assertNull(
            DownloadMirrorRouter.parseVerifiedMirrorsJson(
                rawJson = missingTsSigned,
                pubKeyB64 = officialKey.publicKeyB64,
                minUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            ),
        )

        val nodes = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = true,
            pubKeyB64 = officialKey.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            nowMs = 1_766_800_000_000L,
            remoteFetcher = { rolledBackUtc },
        )
        assertEquals(DownloadMirrorRouter.builtinNodes, nodes)
        assertNull(prefs.getString(DownloadMirrorRouter.KEY_REMOTE_JSON, null))
    }

    @Test
    fun validSignedRemoteMirrorsJsonWithNewerUpdatedAtIsAcceptedAndCached() {
        val officialKey = generateEd25519KeyPair()
        val prefs = InMemorySharedPreferences()
        val signedNewer = signMirrorsJson(
            buildUnsignedMirrorsJson(
                updatedAt = "2026-12-26T12:00:00Z",
                nodeId = "cn-fresh-official",
                prefix = "https://fresh-official.example.com/",
            ),
            officialKey,
        )

        // Also test pretty-printed/reordered formatting still verifies against canonical JSON
        val parsed = Json.parseToJsonElement(signedNewer).jsonObject
        val reorderedRaw = """
            {
              "signature": ${parsed["signature"]},
              "nodes": ${parsed["nodes"]},
              "probe_url": ${parsed["probe_url"]},
              "updated_at": ${parsed["updated_at"]},
              "schema_version": ${parsed["schema_version"]}
            }
        """.trimIndent()

        val t1 = 1_766_800_000_000L
        val loaded = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = true,
            pubKeyB64 = officialKey.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            nowMs = t1,
            remoteFetcher = { reorderedRaw },
        )
        assertEquals("cn-fresh-official", loaded.first().id)
        assertEquals("https://fresh-official.example.com/", loaded.first().prefix)
        assertEquals(reorderedRaw, prefs.getString(DownloadMirrorRouter.KEY_REMOTE_JSON, null))
        assertEquals(t1, prefs.getLong(DownloadMirrorRouter.KEY_REMOTE_FETCHED_MS, 0L))

        // Reloading from cache without network preserves the verified catalog
        val reloaded = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = false,
            pubKeyB64 = officialKey.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            nowMs = t1 + 1000L,
        )
        assertEquals("cn-fresh-official", reloaded.first().id)

        // Subsequent remote refresh attempting rollback below cached 2026-12-26T12:00:00Z
        // (even though >= bundled 2026-12-24T06:00:00Z) must be rejected
        val rollbackBelowCached = signMirrorsJson(
            buildUnsignedMirrorsJson(
                updatedAt = "2026-12-25T00:00:00Z",
                nodeId = "cn-downgraded",
                prefix = "https://downgraded.example.com/",
            ),
            officialKey,
        )
        val afterRollbackAttempt = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = true,
            pubKeyB64 = officialKey.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            nowMs = t1 + 13L * 60L * 60L * 1000L,
            remoteFetcher = { rollbackBelowCached },
        )
        assertEquals("cn-fresh-official", afterRollbackAttempt.first().id)
    }

    @Test
    fun legacyUnsignedCachedMirrorsJsonIsDiscardedImmediatelyOnLoad() {
        val officialKey = generateEd25519KeyPair()
        val prefs = InMemorySharedPreferences()
        val legacyPoisoned = buildUnsignedMirrorsJson(
            updatedAt = "2026-12-30T00:00:00Z",
            nodeId = "legacy-poison",
            prefix = "https://poisoned-cache.example.com/",
        )
        prefs.edit()
            .putString(DownloadMirrorRouter.KEY_REMOTE_JSON, legacyPoisoned)
            .putLong(DownloadMirrorRouter.KEY_REMOTE_FETCHED_MS, System.currentTimeMillis())
            .apply()

        val nodes = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = false,
            pubKeyB64 = officialKey.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
        )
        assertEquals(DownloadMirrorRouter.builtinNodes, nodes)
        assertNull(prefs.getString(DownloadMirrorRouter.KEY_REMOTE_JSON, null))
        assertEquals(0L, prefs.getLong(DownloadMirrorRouter.KEY_REMOTE_FETCHED_MS, 0L))
    }

    @Test
    fun poisonedFirstMirrorFallsThroughToDirectSignedMirrorsJson() {
        val officialKey = generateEd25519KeyPair()
        val prefs = InMemorySharedPreferences()
        val poisoned = buildUnsignedMirrorsJson("2026-12-27T00:00:00Z", "evil", "https://evil.example.com/")
        val validSigned = signMirrorsJson(
            buildUnsignedMirrorsJson("2026-12-27T00:00:00Z", "cn-legit", "https://legit.example.com/"),
            officialKey,
        )

        val loaded = DownloadMirrorRouter.loadCatalogFromPrefs(
            prefs = prefs,
            allowRemoteRefresh = true,
            pubKeyB64 = officialKey.publicKeyB64,
            bundledUpdatedAt = DownloadMirrorRouter.BUNDLED_UPDATED_AT,
            nowMs = 1_766_900_000_000L,
            remoteFetcher = { url ->
                if (url == DownloadMirrorRouter.REMOTE_MIRRORS_URL) validSigned else poisoned
            },
        )
        assertEquals("cn-legit", loaded.first().id)
        assertNotNull(prefs.getString(DownloadMirrorRouter.KEY_REMOTE_JSON, null))
    }

    // =========================================================================
    // P1-03b: Silent Update Freeze & Unverified APK Installation Tests
    // =========================================================================

    @Test
    fun compromisedMirrorReturningUnsignedEmptyPlatformsDoesNotFreezeUpdates() {
        val officialKey = generateEd25519KeyPair()
        val routes = listOf(
            ResolvedMirrorRoute(
                nodeId = "cn-compromised",
                nodeLabel = "被劫持镜像",
                isDirect = false,
                url = "https://compromised.example.com/${OfficialUpdateChannel.DEFAULT_FEED_URL}",
            ),
            ResolvedMirrorRoute(
                nodeId = "github-direct",
                nodeLabel = "GitHub 官方直连",
                isDirect = true,
                url = OfficialUpdateChannel.DEFAULT_FEED_URL,
            ),
        )
        val freezePayload = """{"version":"0.1.0","platforms":{}}"""
        val genuineSignedPayload = buildSignedAndroidLatestJson(
            key = officialKey,
            androidVersion = "0.1.35",
            androidVersionCode = 35,
        )

        val visited = mutableListOf<String>()
        val result = AppUpdateManager.resolveLatestUpdateFromRoutes(
            routes = routes,
            currentVersion = "0.1.32",
            currentVersionCode = 32,
            httpGet = { url ->
                visited.add(url)
                if (url.startsWith("https://compromised.example.com/")) {
                    200 to freezePayload
                } else {
                    200 to genuineSignedPayload
                }
            },
            pubKeyB64 = officialKey.publicKeyB64,
        )

        assertEquals(2, visited.size)
        assertTrue(result.updateAvailable)
        assertEquals("0.1.35", result.latestVersion)
        assertEquals(35, result.latestVersionCode)
        assertTrue(result.signatureVerified)
        assertEquals("GitHub 官方直连", result.mirrorNodeLabel)
    }

    @Test
    fun signedDesktopOnlyAndSignedAndroidManifestsReportAccurateSignatureVerification() {
        val officialKey = generateEd25519KeyPair()
        val winUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/MemoWeave_0.1.70_x64-setup.exe"
        val winSha = "c".repeat(64)
        val winSig = officialKey.signB64(Ed25519ManifestVerifier.canonicalPayload("0.1.70", winSha, winUrl))

        // 1. Valid Ed25519-signed desktop-only latest.json sets signatureVerified = true
        val signedDesktopOnly = """
            {
              "version": "0.1.70",
              "url": "$winUrl",
              "sha256": "$winSha",
              "signature": "$winSig",
              "platforms": {
                "windows-x86_64": {
                  "url": "$winUrl",
                  "sha256": "$winSha",
                  "signature": "$winSig"
                }
              }
            }
        """.trimIndent()
        val parsedSignedDesktop = parseAndroidUpdatePayload(signedDesktopOnly, "0.1.32", 32, officialKey.publicKeyB64)
        assertFalse(parsedSignedDesktop.updateAvailable)
        assertNull(parsedSignedDesktop.apkDownloadUrl)
        assertTrue(parsedSignedDesktop.signatureVerified)

        // 2. Unsigned {"version":"0.1.0","platforms":{}} MUST NEVER set signatureVerified = true
        val parsedUnsignedEmpty = parseAndroidUpdatePayload(
            """{"version":"0.1.0","platforms":{}}""",
            "0.1.32",
            32,
            officialKey.publicKeyB64,
        )
        assertFalse(parsedUnsignedEmpty.signatureVerified)
        assertNull(parsedUnsignedEmpty.signature)

        // 3. Unified feed with signed Windows top-level but UNSIGNED Android block MUST NOT verify Android!
        val unsignedAndroidWithSignedWin = """
            {
              "version": "0.1.70",
              "url": "$winUrl",
              "sha256": "$winSha",
              "signature": "$winSig",
              "platforms": {
                "windows-x86_64": {
                  "url": "$winUrl",
                  "sha256": "$winSha",
                  "signature": "$winSig"
                },
                "android-arm64-v8a": {
                  "version": "0.1.35",
                  "version_code": 35,
                  "url": "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/app-arm64-v8a-release.apk",
                  "sha256": "${"d".repeat(64)}"
                }
              }
            }
        """.trimIndent()
        val parsedMixed = parseAndroidUpdatePayload(unsignedAndroidWithSignedWin, "0.1.32", 32, officialKey.publicKeyB64)
        assertTrue(parsedMixed.updateAvailable)
        assertFalse(parsedMixed.signatureVerified)
        assertFalse(parsedMixed.canAutoInstallInApp)

        // 4. Tampered Android signature MUST set signatureVerified = false and be rejected even on direct route
        val tamperedAndroid = buildSignedAndroidLatestJson(officialKey).replace("a".repeat(64), "e".repeat(64))
        val parsedTampered = parseAndroidUpdatePayload(tamperedAndroid, "0.1.32", 32, officialKey.publicKeyB64)
        assertNotNull(parsedTampered.signature)
        assertFalse(parsedTampered.signatureVerified)
        assertFalse(parsedTampered.canAutoInstallInApp)
    }

    @Test
    fun preflightAndDownloaderRefuseInAppInstallWhenExpectedSha256IsMissingOrBlank() {
        val tempDir = Files.createTempDirectory("mw-update-missing-sha").toFile()
        try {
            val baseInfo = AppUpdateInfo(
                currentVersion = "0.1.32",
                currentVersionCode = 32,
                latestVersion = "0.1.35",
                latestVersionCode = 35,
                updateAvailable = true,
                pubDate = "2026-12-25T00:00:00Z",
                releaseNotes = "Notes",
                apkDownloadUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/app.apk",
                releasePageUrl = "https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.70",
                expectedSha256 = null,
                apkSizeBytes = 1024L,
                message = "发现新版本",
                signature = "dummy",
                signatureVerified = true,
            )

            for (badSha in listOf(null, "", "   ", "not-a-sha256", "a".repeat(63))) {
                val info = baseInfo.copy(expectedSha256 = badSha)
                val preflight = evaluateInAppInstallPreflight(info)
                assertTrue("Expected RefusedOpenBrowser for sha=$badSha", preflight is InAppInstallPreflight.RefusedOpenBrowser)
                assertFalse(info.canAutoInstallInApp)

                val downloadCalled = AtomicBoolean(false)
                val installerCalled = AtomicBoolean(false)
                val outcome = AppUpdateManager.downloadAndVerifyApk(
                    info = info,
                    updatesDir = tempDir,
                    routesProvider = {
                        downloadCalled.set(true)
                        emptyList()
                    },
                    routeDownloader = { _, _, _ -> downloadCalled.set(true) },
                    onLaunchInstaller = { _, _ -> installerCalled.set(true) },
                )
                assertTrue(outcome is AppUpdateManager.ApkDownloadOutcome.RefusedBrowserFallback)
                assertEquals(
                    "https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.70",
                    (outcome as AppUpdateManager.ApkDownloadOutcome.RefusedBrowserFallback).releasePageUrl,
                )
                assertFalse("Downloader must NEVER run when expectedSha256 is missing/invalid", downloadCalled.get())
                assertFalse("PackageInstaller must NEVER launch when expectedSha256 is missing/invalid", installerCalled.get())
            }
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun preflightAndDownloaderRefuseInAppInstallWhenSignatureNotVerifiedEvenWithValidSha256AndDirectUrl() {
        val tempDir = Files.createTempDirectory("mw-update-unsigned").toFile()
        try {
            val unsignedInfo = AppUpdateInfo(
                currentVersion = "0.1.32",
                currentVersionCode = 32,
                latestVersion = "0.1.35",
                latestVersionCode = 35,
                updateAvailable = true,
                pubDate = "2026-12-25T00:00:00Z",
                releaseNotes = "From GitHub Releases API fallback",
                apkDownloadUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/app.apk",
                releasePageUrl = "https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.70",
                expectedSha256 = "f".repeat(64),
                apkSizeBytes = 1024L,
                message = "发现新版本",
                signature = null,
                signatureVerified = false,
            )

            val preflight = evaluateInAppInstallPreflight(unsignedInfo)
            assertTrue(preflight is InAppInstallPreflight.RefusedOpenBrowser)
            val refused = preflight as InAppInstallPreflight.RefusedOpenBrowser
            assertTrue(refused.reasonMessage.contains("GitHub"))
            assertEquals("https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.70", refused.releasePageUrl)
            assertFalse(unsignedInfo.canAutoInstallInApp)

            val downloadCalled = AtomicBoolean(false)
            val installerCalled = AtomicBoolean(false)
            val outcome = AppUpdateManager.downloadAndVerifyApk(
                info = unsignedInfo,
                updatesDir = tempDir,
                routesProvider = {
                    downloadCalled.set(true)
                    listOf(ResolvedMirrorRoute("github-direct", "GitHub 官方直连", true, it))
                },
                routeDownloader = { _, _, _ -> downloadCalled.set(true) },
                onLaunchInstaller = { _, _ -> installerCalled.set(true) },
            )
            assertTrue(outcome is AppUpdateManager.ApkDownloadOutcome.RefusedBrowserFallback)
            assertFalse(downloadCalled.get())
            assertFalse(installerCalled.get())
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun downloadedApkSha256MismatchImmediatelyDeletesTempFileAndNeverLaunchesInstaller() {
        val tempDir = Files.createTempDirectory("mw-update-sha-mismatch").toFile()
        try {
            val expectedBytes = "genuine-signed-memoweave-apk-payload".toByteArray(Charsets.UTF_8)
            val tamperedBytes = "tampered-malicious-apk-payload".toByteArray(Charsets.UTF_8)
            val expectedSha = sha256Hex(expectedBytes)

            val verifiedInfo = AppUpdateInfo(
                currentVersion = "0.1.32",
                currentVersionCode = 32,
                latestVersion = "0.1.35",
                latestVersionCode = 35,
                updateAvailable = true,
                pubDate = "2026-12-25T00:00:00Z",
                releaseNotes = "Signed release",
                apkDownloadUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/app.apk",
                releasePageUrl = "https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.70",
                expectedSha256 = expectedSha,
                apkSizeBytes = expectedBytes.size.toLong(),
                message = "发现新版本",
                signature = "valid-sig",
                signatureVerified = true,
            )

            val installerCalls = AtomicInteger(0)
            try {
                AppUpdateManager.downloadAndVerifyApk(
                    info = verifiedInfo,
                    updatesDir = tempDir,
                    routesProvider = { url ->
                        listOf(ResolvedMirrorRoute("cn-edgeone", "中国大陆加速 · EdgeOne", false, "https://edgeone.gh-proxy.org/$url"))
                    },
                    routeDownloader = { _, partFile, _ ->
                        partFile.writeBytes(tamperedBytes)
                    },
                    onLaunchInstaller = { _, _ -> installerCalls.incrementAndGet() },
                )
                fail("Expected IllegalStateException on SHA-256 mismatch")
            } catch (e: IllegalStateException) {
                assertTrue(e.message.orEmpty().contains("SHA-256"))
            }

            assertEquals(0, installerCalls.get())
            assertFalse("Temp .part file must be immediately deleted", File(tempDir, "memoweave-update.apk.part").exists())
            assertFalse("Final .apk file must not exist after mismatch", File(tempDir, "memoweave-update.apk").exists())
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun canonicalMirrorsPayloadMatchesDesktopRustByteForByte() {
        val raw = buildUnsignedMirrorsJson(
            updatedAt = "2026-12-26T12:00:00Z",
            nodeId = "cn-edgeone",
            prefix = "https://edgeone.gh-proxy.org/",
        )
        val root = Json.parseToJsonElement(raw).jsonObject
        val canonical = DownloadMirrorRouter.canonicalMirrorsPayload(root).toString(Charsets.UTF_8)
        val expected = """{"nodes":[{"id":"cn-edgeone","kind":"github_prefix","label":"可信镜像节点","prefix":"https://edgeone.gh-proxy.org/","priority":5,"region":"cn"},{"id":"github-direct","kind":"direct","label":"GitHub 官方直连","prefix":"","priority":100,"region":"global"}],"probe_url":"https://github.com/WarmyWind/MemoWeave/releases/latest/download/latest.json","schema_version":1,"updated_at":"2026-12-26T12:00:00Z"}"""
        assertEquals(expected, canonical)
    }

    @Test
    fun verifiedSignedApkWithMatchingSha256CompletesAndLaunchesInstaller() {
        val tempDir = Files.createTempDirectory("mw-update-happy-path").toFile()
        try {
            val key = generateEd25519KeyPair()
            val apkBytes = "verified-official-memoweave-apk-binary".toByteArray(Charsets.UTF_8)
            val expectedSha = sha256Hex(apkBytes)
            val apkUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/MemoWeave-0.1.35-arm64.apk"
            val signedManifest = buildSignedAndroidLatestJson(
                key = key,
                androidVersion = "0.1.35",
                androidVersionCode = 35,
                apkUrl = apkUrl,
                apkSha256 = expectedSha,
            )
            val info = parseAndroidUpdatePayload(signedManifest, "0.1.32", 32, key.publicKeyB64)
            assertTrue(info.signatureVerified)
            assertTrue(info.canAutoInstallInApp)

            var installedFile: File? = null
            var installedRoute: String? = null
            val outcome = AppUpdateManager.downloadAndVerifyApk(
                info = info,
                updatesDir = tempDir,
                routesProvider = { url ->
                    listOf(ResolvedMirrorRoute("cn-edgeone", "中国大陆加速 · EdgeOne", false, "https://edgeone.gh-proxy.org/$url"))
                },
                routeDownloader = { _, partFile, onProgress ->
                    partFile.writeBytes(apkBytes)
                    onProgress(99)
                },
                onLaunchInstaller = { file, routeLabel ->
                    installedFile = file
                    installedRoute = routeLabel
                },
            )

            assertTrue(outcome is AppUpdateManager.ApkDownloadOutcome.ReadyToInstall)
            assertNotNull(installedFile)
            assertTrue(installedFile!!.isFile)
            assertEquals("中国大陆加速 · EdgeOne", installedRoute)
            assertEquals(expectedSha, (outcome as AppUpdateManager.ApkDownloadOutcome.ReadyToInstall).verifiedSha256)
            assertFalse(File(tempDir, "memoweave-update.apk.part").exists())
        } finally {
            tempDir.deleteRecursively()
        }
    }

    // =========================================================================
    // P3 #2: Per-route SHA-256 validation enables seamless mirror failover
    // =========================================================================

    @Test
    fun corruptMirrorHttp200PayloadDeletesPartFileAndFailsOverToDirectGitHubRoute() {
        val tempDir = Files.createTempDirectory("mw-update-mirror-failover").toFile()
        try {
            val key = generateEd25519KeyPair()
            val genuineApkBytes = "genuine-signed-memoweave-android-arm64-apk".toByteArray(Charsets.UTF_8)
            val corruptHtmlBytes = "<html><body>Mirror Proxy Rate Limited</body></html>".toByteArray(Charsets.UTF_8)
            val expectedSha = sha256Hex(genuineApkBytes)
            val apkUrl = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.70/MemoWeave-0.1.35-arm64.apk"
            val signedManifest = buildSignedAndroidLatestJson(
                key = key,
                androidVersion = "0.1.35",
                androidVersionCode = 35,
                apkUrl = apkUrl,
                apkSha256 = expectedSha,
            )
            val info = parseAndroidUpdatePayload(signedManifest, "0.1.32", 32, key.publicKeyB64)
            assertTrue(info.signatureVerified)
            assertTrue(info.canAutoInstallInApp)

            val visitedRouteIds = mutableListOf<String>()
            val progressHistory = mutableListOf<Int>()
            var partFileExistedAtRoute2Start: Boolean? = null
            var installedFile: File? = null
            var installedRouteLabel: String? = null
            val installCount = AtomicInteger(0)

            val outcome = AppUpdateManager.downloadAndVerifyApk(
                info = info,
                updatesDir = tempDir,
                routesProvider = { url ->
                    listOf(
                        ResolvedMirrorRoute(
                            nodeId = "cn-corrupt-mirror",
                            nodeLabel = "中国大陆加速 · 故障镜像",
                            isDirect = false,
                            url = "https://corrupt-mirror.example.com/$url",
                        ),
                        ResolvedMirrorRoute(
                            nodeId = "github-direct",
                            nodeLabel = "GitHub 官方直连",
                            isDirect = true,
                            url = url,
                        ),
                    )
                },
                routeDownloader = { route, partFile, onProgress ->
                    visitedRouteIds.add(route.nodeId)
                    if (route.nodeId == "cn-corrupt-mirror") {
                        // Mirror returns HTTP 200 HTML/corrupt body instead of the genuine APK
                        partFile.writeBytes(corruptHtmlBytes)
                        onProgress(99)
                    } else {
                        // Corrupt .part file from mirror #1 MUST already be deleted before route #2 starts
                        partFileExistedAtRoute2Start = partFile.exists()
                        partFile.writeBytes(genuineApkBytes)
                        onProgress(99)
                    }
                },
                onProgress = { pct -> progressHistory.add(pct) },
                onLaunchInstaller = { file, routeLabel ->
                    installCount.incrementAndGet()
                    installedFile = file
                    installedRouteLabel = routeLabel
                },
            )

            assertEquals(listOf("cn-corrupt-mirror", "github-direct"), visitedRouteIds)
            assertEquals(
                "Corrupt .part file must be deleted immediately on SHA-256 mismatch before route #2 runs",
                false,
                partFileExistedAtRoute2Start,
            )
            assertEquals(listOf(99, 0, 99), progressHistory)
            assertEquals(1, installCount.get())
            assertTrue(outcome is AppUpdateManager.ApkDownloadOutcome.ReadyToInstall)
            val ready = outcome as AppUpdateManager.ApkDownloadOutcome.ReadyToInstall
            assertEquals("GitHub 官方直连", ready.routeLabel)
            assertEquals("GitHub 官方直连", installedRouteLabel)
            assertEquals(expectedSha, ready.verifiedSha256)
            assertNotNull(installedFile)
            assertTrue(installedFile!!.isFile)
            assertEquals(
                genuineApkBytes.toList(),
                installedFile!!.readBytes().toList(),
            )
            assertFalse(File(tempDir, "memoweave-update.apk.part").exists())
        } finally {
            tempDir.deleteRecursively()
        }
    }
}
