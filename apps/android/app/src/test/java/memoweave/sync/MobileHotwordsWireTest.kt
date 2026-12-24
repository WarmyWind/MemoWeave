package memoweave.sync

import memoweave.syncwire.DecodedHotwordsMessage
import memoweave.syncwire.MAX_MOBILE_HOTWORDS
import memoweave.syncwire.MOBILE_HOTWORDS_FEATURE
import memoweave.syncwire.MOBILE_KB_FEATURE
import memoweave.syncwire.MOBILE_SCHEDULE_FEATURE
import memoweave.syncwire.MobileHotwordsMutateWire
import memoweave.syncwire.SyncBody
import memoweave.syncwire.SyncMessage
import memoweave.syncwire.SyncWireCodec
import memoweave.syncwire.supportsHotwordsFeature
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.util.UUID

class MobileHotwordsWireTest {
    private val codec: SyncWireCodec by lazy {
        val schema = File(System.getProperty("memoweave.workspaceRoot"), "specs/sync/messages.schema.json").readText()
        SyncWireCodec(schema)
    }

    private val baseFeatures = listOf(
        "source-manifest-v1",
        "control-before-content-v1",
        "durable-receipts-v1",
        "audio-core-v1",
        "receipt-state-v1",
        "primary-clock-v1",
    )

    @Test
    fun encodesQueryAndMutateAndDecodesSnapshots() {
        val dev = UUID.randomUUID().toString()
        val msg = UUID.randomUUID().toString()
        val ses = UUID.randomUUID().toString()
        val req = UUID.randomUUID().toString()

        val queryJson = codec.encodeMobileHotwordsQuery(dev, msg, ses, req, baseFeatures + MOBILE_HOTWORDS_FEATURE)
        assertTrue(queryJson.contains("\"kind\":\"mobile_hotwords_query\""))
        assertTrue(queryJson.contains("\"request_id\":\"$req\""))
        assertTrue(queryJson.contains("\"$MOBILE_HOTWORDS_FEATURE\""))

        val mutate = MobileHotwordsMutateWire(
            request_id = req,
            hotword_correction_enabled = true,
            hotword_use_kb_names = true,
            hotword_fuzzy_pinyin = true,
            hotwords = listOf("林知微", "Q4", "星云检索引擎", "林芝威 => 林知微"),
            client_updated_at_ms = 1_797_660_005_000L,
        )
        val mutateJson = codec.encodeMobileHotwordsMutate(dev, msg, ses, mutate, baseFeatures + MOBILE_HOTWORDS_FEATURE)
        assertTrue(mutateJson.contains("\"kind\":\"mobile_hotwords_mutate\""))
        assertTrue(mutateJson.contains("\"client_updated_at_ms\":1797660005000"))
        assertTrue(mutateJson.contains("林芝威 => 林知微"))

        val snapRustTimeMark = """
            {
              "schema_version": 1,
              "message_id": "${UUID.randomUUID()}",
              "session_id": "$ses",
              "device_id": "${UUID.randomUUID()}",
              "required_features": ["source-manifest-v1","control-before-content-v1","durable-receipts-v1","mobile-hotwords-v1"],
              "body": {
                "kind": "mobile_hotwords_snapshot",
                "request_id": "$req",
                "as_of": {"utc": "2026-12-19T12:00:00Z", "original_timezone": "Asia/Shanghai", "uncertainty_ms": 0},
                "hotword_correction_enabled": true,
                "hotword_use_kb_names": true,
                "hotword_fuzzy_pinyin": true,
                "hotwords": ["林知微", "Q4", "灯塔计划", "林芝威 => 林知微"],
                "kb_term_count": 12,
                "revision": 3,
                "updated_at_ms": 1797660000000
              }
            }
        """.trimIndent()
        val decoded = codec.decodeHotwordsOrMessage(snapRustTimeMark) as DecodedHotwordsMessage.HotwordsSnapshot
        assertEquals(3L, decoded.snapshot.revision)
        assertEquals(12, decoded.snapshot.kb_term_count)
        assertEquals(4, decoded.snapshot.hotwords.size)
        assertEquals("林芝威 => 林知微", decoded.snapshot.hotwords[3])

        val snapZoneAsOf = snapRustTimeMark.replace(
            """{"utc": "2026-12-19T12:00:00Z", "original_timezone": "Asia/Shanghai", "uncertainty_ms": 0}""",
            """{"utc": "2026-12-19T12:00:00Z", "offset_minutes": 480, "zone": "Asia/Shanghai", "source": "wall_clock"}""",
        )
        val decoded2 = codec.decodeHotwordsOrMessage(snapZoneAsOf) as DecodedHotwordsMessage.HotwordsSnapshot
        assertEquals("Asia/Shanghai", decoded2.snapshot.as_of.original_timezone)
        assertEquals(12, decoded2.snapshot.kb_term_count)
    }

    @Test
    fun rejectsInvalidFeatureAndInvalidTermsAndOversizedLists() {
        val dev = UUID.randomUUID().toString()
        val msg = UUID.randomUUID().toString()
        val ses = UUID.randomUUID().toString()
        val req = UUID.randomUUID().toString()

        fun assertRejected(label: String, block: () -> Unit) {
            var rejected = false
            try {
                block()
            } catch (_: IllegalArgumentException) {
                rejected = true
            }
            assertTrue("Expected rejection for $label", rejected)
        }

        assertRejected("query missing feature") {
            codec.encodeMobileHotwordsQuery(dev, msg, ses, req, baseFeatures)
        }
        assertRejected("mutate missing feature") {
            codec.encodeMobileHotwordsMutate(
                dev, msg, ses,
                MobileHotwordsMutateWire(request_id = req, hotword_correction_enabled = true, hotword_use_kb_names = true, hotword_fuzzy_pinyin = true, hotwords = listOf("林知微"), client_updated_at_ms = 1000L),
                baseFeatures,
            )
        }
        assertRejected("mutate > 512 terms") {
            val words = (1..(MAX_MOBILE_HOTWORDS + 1)).map { "term-$it" }
            codec.encodeMobileHotwordsMutate(
                dev, msg, ses,
                MobileHotwordsMutateWire(request_id = req, hotword_correction_enabled = true, hotword_use_kb_names = true, hotword_fuzzy_pinyin = true, hotwords = words, client_updated_at_ms = 1000L),
                baseFeatures + MOBILE_HOTWORDS_FEATURE,
            )
        }
        assertRejected("mutate > 128 UTF-8 bytes") {
            codec.encodeMobileHotwordsMutate(
                dev, msg, ses,
                MobileHotwordsMutateWire(request_id = req, hotword_correction_enabled = true, hotword_use_kb_names = true, hotword_fuzzy_pinyin = true, hotwords = listOf("字".repeat(43)), client_updated_at_ms = 1000L),
                baseFeatures + MOBILE_HOTWORDS_FEATURE,
            )
        }
        assertRejected("mutate control char") {
            codec.encodeMobileHotwordsMutate(
                dev, msg, ses,
                MobileHotwordsMutateWire(request_id = req, hotword_correction_enabled = true, hotword_use_kb_names = true, hotword_fuzzy_pinyin = true, hotwords = listOf("bad\nword"), client_updated_at_ms = 1000L),
                baseFeatures + MOBILE_HOTWORDS_FEATURE,
            )
        }
        assertRejected("mutate negative timestamp") {
            codec.encodeMobileHotwordsMutate(
                dev, msg, ses,
                MobileHotwordsMutateWire(request_id = req, hotword_correction_enabled = true, hotword_use_kb_names = true, hotword_fuzzy_pinyin = true, hotwords = listOf("Q4"), client_updated_at_ms = -1L),
                baseFeatures + MOBILE_HOTWORDS_FEATURE,
            )
        }
    }

    @Test
    fun rejectsMalformedSnapshotsAndSupportsLegacyPeersWithoutHotwordsFeature() {
        val badSnapshots = listOf(
            // Missing mobile-hotwords-v1 feature
            """{"schema_version":1,"message_id":"${UUID.randomUUID()}","session_id":"${UUID.randomUUID()}","device_id":"${UUID.randomUUID()}","required_features":["source-manifest-v1","mobile-schedule-v1"],"body":{"kind":"mobile_hotwords_snapshot","request_id":"${UUID.randomUUID()}","as_of":{"utc":"2026-12-19T12:00:00Z","original_timezone":"UTC","uncertainty_ms":0},"hotword_correction_enabled":true,"hotword_use_kb_names":true,"hotword_fuzzy_pinyin":true,"hotwords":["Q4"],"kb_term_count":0,"revision":1,"updated_at_ms":1000}}""",
            // Negative revision
            """{"schema_version":1,"message_id":"${UUID.randomUUID()}","session_id":"${UUID.randomUUID()}","device_id":"${UUID.randomUUID()}","required_features":["source-manifest-v1","mobile-hotwords-v1"],"body":{"kind":"mobile_hotwords_snapshot","request_id":"${UUID.randomUUID()}","as_of":{"utc":"2026-12-19T12:00:00Z","original_timezone":"UTC","uncertainty_ms":0},"hotword_correction_enabled":true,"hotword_use_kb_names":true,"hotword_fuzzy_pinyin":true,"hotwords":["Q4"],"kb_term_count":0,"revision":-1,"updated_at_ms":1000}}""",
            // Negative updated_at_ms
            """{"schema_version":1,"message_id":"${UUID.randomUUID()}","session_id":"${UUID.randomUUID()}","device_id":"${UUID.randomUUID()}","required_features":["source-manifest-v1","mobile-hotwords-v1"],"body":{"kind":"mobile_hotwords_snapshot","request_id":"${UUID.randomUUID()}","as_of":{"utc":"2026-12-19T12:00:00Z","original_timezone":"UTC","uncertainty_ms":0},"hotword_correction_enabled":true,"hotword_use_kb_names":true,"hotword_fuzzy_pinyin":true,"hotwords":["Q4"],"kb_term_count":0,"revision":1,"updated_at_ms":-5}}""",
            // Blank hotword
            """{"schema_version":1,"message_id":"${UUID.randomUUID()}","session_id":"${UUID.randomUUID()}","device_id":"${UUID.randomUUID()}","required_features":["source-manifest-v1","mobile-hotwords-v1"],"body":{"kind":"mobile_hotwords_snapshot","request_id":"${UUID.randomUUID()}","as_of":{"utc":"2026-12-19T12:00:00Z","original_timezone":"UTC","uncertainty_ms":0},"hotword_correction_enabled":true,"hotword_use_kb_names":true,"hotword_fuzzy_pinyin":true,"hotwords":["   "],"kb_term_count":0,"revision":1,"updated_at_ms":1000}}""",
        )
        for (raw in badSnapshots) {
            var rejected = false
            try {
                codec.decodeHotwordsOrMessage(raw)
            } catch (_: IllegalArgumentException) {
                rejected = true
            }
            assertTrue("Expected rejection for snapshot: $raw", rejected)
        }

        // Legacy peer without mobile-hotwords-v1 still negotiates mobile-schedule-v1 & mobile-kb-v1 cleanly
        val legacyPeerFeatures = baseFeatures + MOBILE_SCHEDULE_FEATURE + MOBILE_KB_FEATURE
        assertFalse(supportsHotwordsFeature(legacyPeerFeatures))
        assertTrue(supportsHotwordsFeature(legacyPeerFeatures + MOBILE_HOTWORDS_FEATURE))

        val kbAck = SyncMessage(
            body = SyncBody.MobileKbMutateAck(
                item_id = "x".repeat(65536),
                ok = true,
                request_id = UUID.randomUUID().toString(),
                summary = "ok",
            ),
            device_id = UUID.randomUUID().toString(),
            message_id = UUID.randomUUID().toString(),
            required_features = baseFeatures + MOBILE_KB_FEATURE,
            schema_version = 1,
            session_id = UUID.randomUUID().toString(),
        )
        val envelope = codec.decodeHotwordsOrMessage(codec.encode(kbAck)) as DecodedHotwordsMessage.Envelope
        assertEquals(kbAck, envelope.message)
    }
}
