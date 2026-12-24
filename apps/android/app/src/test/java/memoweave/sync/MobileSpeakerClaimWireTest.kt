package memoweave.sync

import memoweave.syncwire.DecodedSpeakerClaimMessage
import memoweave.syncwire.MOBILE_HOTWORDS_FEATURE
import memoweave.syncwire.MOBILE_KB_FEATURE
import memoweave.syncwire.MOBILE_SCHEDULE_FEATURE
import memoweave.syncwire.MOBILE_SPEAKER_CLAIM_FEATURE
import memoweave.syncwire.MobileSpeakerClaimWire
import memoweave.syncwire.SyncBody
import memoweave.syncwire.SyncMessage
import memoweave.syncwire.SyncWireCodec
import memoweave.syncwire.supportsSpeakerClaimFeature
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.util.UUID

class MobileSpeakerClaimWireTest {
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
    fun encodesSpeakerClaimAndDecodesAckInBothAsOfFormats() {
        val dev = UUID.randomUUID().toString()
        val msg = UUID.randomUUID().toString()
        val ses = UUID.randomUUID().toString()
        val req = UUID.randomUUID().toString()

        val claim = MobileSpeakerClaimWire(
            request_id = req,
            source_id = "  timeline-audio-42  ",
            unit_index = 0,
            speaker_cluster_id = null,
            person_name = "  林知微  ",
            enroll_voiceprint = true,
            claimed_at_ms = 1_797_700_000_000L,
        )
        val wireJson = codec.encodeMobileSpeakerClaim(dev, msg, ses, claim, baseFeatures + MOBILE_SPEAKER_CLAIM_FEATURE)
        assertTrue(wireJson.contains("\"kind\":\"mobile_speaker_claim\""))
        assertTrue(wireJson.contains("\"$MOBILE_SPEAKER_CLAIM_FEATURE\""))
        assertTrue(wireJson.contains("\"source_id\":\"timeline-audio-42\""))
        assertTrue(wireJson.contains("\"person_name\":\"林知微\""))
        assertTrue(wireJson.contains("\"speaker_cluster_id\":null"))
        assertTrue(wireJson.contains("\"enroll_voiceprint\":true"))
        assertTrue(wireJson.contains("\"unit_index\":0"))
        assertTrue(wireJson.contains("\"claimed_at_ms\":1797700000000"))

        val ackFrozenContract = """
            {
              "schema_version": 1,
              "message_id": "${UUID.randomUUID()}",
              "session_id": "$ses",
              "device_id": "${UUID.randomUUID()}",
              "required_features": ["source-manifest-v1","control-before-content-v1","durable-receipts-v1","mobile-speaker-claim-v1"],
              "body": {
                "kind": "mobile_speaker_claim_ack",
                "request_id": "$req",
                "as_of": { "utc": "2026-12-19T18:56:30Z", "offset_minutes": 480, "zone": "Asia/Shanghai", "source": "wall_clock" },
                "applied": true,
                "source_id": "timeline-audio-42",
                "speaker_label": "林知微",
                "updated_units": 1,
                "enrolled_voiceprint": false,
                "message": "已同步说话人认领"
              }
            }
        """.trimIndent()
        val decoded = codec.decodeSpeakerClaimOrMessage(ackFrozenContract) as DecodedSpeakerClaimMessage.ClaimAck
        assertTrue(decoded.ack.applied)
        assertEquals("timeline-audio-42", decoded.ack.source_id)
        assertEquals("林知微", decoded.ack.speaker_label)
        assertEquals(1, decoded.ack.updated_units)
        assertFalse(decoded.ack.enrolled_voiceprint)
        assertEquals("Asia/Shanghai", decoded.ack.as_of.original_timezone)

        val ackRustTimeMark = ackFrozenContract.replace(
            """{ "utc": "2026-12-19T18:56:30Z", "offset_minutes": 480, "zone": "Asia/Shanghai", "source": "wall_clock" }""",
            """{ "utc": "2026-12-19T18:56:30Z", "original_timezone": "Asia/Shanghai", "uncertainty_ms": 0 }""",
        )
        val decoded2 = codec.decodeSpeakerClaimOrMessage(ackRustTimeMark) as DecodedSpeakerClaimMessage.ClaimAck
        assertEquals("已同步说话人认领", decoded2.ack.message)
    }

    @Test
    fun validatesBoundsControlCharsAndPreservesLegacyAndKbGuards() {
        val dev = UUID.randomUUID().toString()
        val msg = UUID.randomUUID().toString()
        val ses = UUID.randomUUID().toString()
        val req = UUID.randomUUID().toString()

        fun assertRejected(label: String, block: () -> Unit) {
            var rejected = false
            try { block() } catch (_: IllegalArgumentException) { rejected = true }
            assertTrue("Expected rejection for $label", rejected)
        }

        val valid = MobileSpeakerClaimWire(
            request_id = req,
            source_id = "src-1",
            unit_index = 0,
            speaker_cluster_id = null,
            person_name = "林知微",
            enroll_voiceprint = true,
            claimed_at_ms = 1_797_700_000_000L,
        )

        assertRejected("missing feature") {
            codec.encodeMobileSpeakerClaim(dev, msg, ses, valid, baseFeatures)
        }
        assertRejected("blank source_id") {
            codec.encodeMobileSpeakerClaim(dev, msg, ses, valid.copy(source_id = "   "), baseFeatures + MOBILE_SPEAKER_CLAIM_FEATURE)
        }
        assertRejected("source_id > 256 bytes") {
            codec.encodeMobileSpeakerClaim(dev, msg, ses, valid.copy(source_id = "a".repeat(257)), baseFeatures + MOBILE_SPEAKER_CLAIM_FEATURE)
        }
        assertRejected("person_name > 128 UTF-8 bytes") {
            codec.encodeMobileSpeakerClaim(dev, msg, ses, valid.copy(person_name = "字".repeat(43)), baseFeatures + MOBILE_SPEAKER_CLAIM_FEATURE)
        }
        assertRejected("person_name control char") {
            codec.encodeMobileSpeakerClaim(dev, msg, ses, valid.copy(person_name = "林\n知微"), baseFeatures + MOBILE_SPEAKER_CLAIM_FEATURE)
        }
        assertRejected("negative claimed_at_ms") {
            codec.encodeMobileSpeakerClaim(dev, msg, ses, valid.copy(claimed_at_ms = -1L), baseFeatures + MOBILE_SPEAKER_CLAIM_FEATURE)
        }
        assertRejected("negative unit_index") {
            codec.encodeMobileSpeakerClaim(dev, msg, ses, valid.copy(unit_index = -1), baseFeatures + MOBILE_SPEAKER_CLAIM_FEATURE)
        }

        val legacyFeatures = baseFeatures + MOBILE_SCHEDULE_FEATURE + MOBILE_HOTWORDS_FEATURE + MOBILE_KB_FEATURE
        assertFalse(supportsSpeakerClaimFeature(legacyFeatures))
        assertTrue(supportsSpeakerClaimFeature(legacyFeatures + MOBILE_SPEAKER_CLAIM_FEATURE))

        // Regression guard: MobileKbMutateAck 65,536-byte item_id cap still passes cleanly
        val kbAck = SyncMessage(
            body = SyncBody.MobileKbMutateAck(
                item_id = "k".repeat(65536),
                ok = true,
                request_id = UUID.randomUUID().toString(),
                summary = "ok",
            ),
            device_id = dev,
            message_id = msg,
            required_features = baseFeatures + MOBILE_KB_FEATURE,
            schema_version = 1,
            session_id = ses,
        )
        val env = codec.decodeSpeakerClaimOrMessage(codec.encode(kbAck)) as DecodedSpeakerClaimMessage.Envelope
        assertEquals(kbAck, env.message)
    }
}
