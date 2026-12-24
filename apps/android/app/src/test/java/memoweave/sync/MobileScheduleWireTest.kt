package memoweave.sync

import memoweave.syncwire.DecodedScheduleMessage
import memoweave.syncwire.MOBILE_KB_FEATURE
import memoweave.syncwire.MOBILE_SCHEDULE_FEATURE
import memoweave.syncwire.SyncBody
import memoweave.syncwire.SyncMessage
import memoweave.syncwire.SyncWireCodec
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.util.UUID

class MobileScheduleWireTest {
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
    fun encodesQueryAndDecodesSnapshotAgainstRealSchema() {
        val dev = UUID.randomUUID().toString()
        val msg = UUID.randomUUID().toString()
        val ses = UUID.randomUUID().toString()
        val req = UUID.randomUUID().toString()

        val encoded = codec.encodeMobileScheduleQuery(dev, msg, ses, req, baseFeatures + MOBILE_SCHEDULE_FEATURE)
        assertTrue(encoded.contains("\"kind\":\"mobile_schedule_query\""))
        assertTrue(encoded.contains("\"request_id\":\"$req\""))
        assertTrue(encoded.contains("\"$MOBILE_SCHEDULE_FEATURE\""))

        val snapWithSnooze = """
            {
              "schema_version": 1,
              "message_id": "${UUID.randomUUID()}",
              "session_id": "$ses",
              "device_id": "${UUID.randomUUID()}",
              "required_features": ["source-manifest-v1","control-before-content-v1","durable-receipts-v1","mobile-schedule-v1"],
              "body": {
                "kind": "mobile_schedule_snapshot",
                "request_id": "$req",
                "as_of": {"utc": "2026-12-18T20:00:00Z", "original_timezone": "Asia/Shanghai", "uncertainty_ms": 0},
                "schedule_enabled": true,
                "snooze_until_ms": 1799999999000,
                "schedules": [
                  {"id": "r1", "label": "工作日", "enabled": true, "days_of_week": [1,2,3,4,5], "start_hm": "09:00", "end_hm": "18:00", "scope": "both"},
                  {"id": "r2", "label": "周日晚班", "enabled": true, "days_of_week": [7], "start_hm": "22:00", "end_hm": "02:00", "scope": "audio"}
                ],
                "revision": 3,
                "updated_at_ms": 1799999000000
              }
            }
        """.trimIndent()
        val decoded = codec.decodeScheduleOrMessage(snapWithSnooze) as DecodedScheduleMessage.ScheduleSnapshot
        assertEquals(3L, decoded.snapshot.revision)
        assertEquals(1799999999000L, decoded.snapshot.snooze_until_ms)
        assertEquals(2, decoded.snapshot.schedules.size)

        val snapOmittedSnooze = snapWithSnooze.replace("\"snooze_until_ms\": 1799999999000,", "")
        val d2 = codec.decodeScheduleOrMessage(snapOmittedSnooze) as DecodedScheduleMessage.ScheduleSnapshot
        assertNull(d2.snapshot.snooze_until_ms)

        val snapNullSnooze = snapWithSnooze.replace("1799999999000", "null")
        val d3 = codec.decodeScheduleOrMessage(snapNullSnooze) as DecodedScheduleMessage.ScheduleSnapshot
        assertNull(d3.snapshot.snooze_until_ms)
    }

    @Test(expected = IllegalArgumentException::class)
    fun rejectsQueryWithoutScheduleFeature() {
        codec.encodeMobileScheduleQuery(
            UUID.randomUUID().toString(),
            UUID.randomUUID().toString(),
            UUID.randomUUID().toString(),
            UUID.randomUUID().toString(),
            baseFeatures,
        )
    }

    @Test
    fun rejectsInvalidScheduleRulesAndMissingFeature() {
        val badSnippets = listOf(
            """{"id":"r","label":"x","enabled":true,"days_of_week":[1],"start_hm":"09:00","end_hm":"18:00","scope":"screen"}""",
            """{"id":"r","label":"x","enabled":true,"days_of_week":[1],"start_hm":"24:00","end_hm":"18:00","scope":"audio"}""",
            """{"id":"r","label":"x","enabled":true,"days_of_week":[1],"start_hm":"09:60","end_hm":"18:00","scope":"audio"}""",
            """{"id":"r","label":"x","enabled":true,"days_of_week":[0],"start_hm":"09:00","end_hm":"18:00","scope":"audio"}""",
            """{"id":"r","label":"x","enabled":true,"days_of_week":[8],"start_hm":"09:00","end_hm":"18:00","scope":"audio"}""",
            """{"id":"r","label":"x","enabled":true,"days_of_week":[],"start_hm":"09:00","end_hm":"18:00","scope":"audio"}""",
        )
        for (ruleJson in badSnippets) {
            val raw = """
                {
                  "schema_version": 1,
                  "message_id": "${UUID.randomUUID()}",
                  "session_id": "${UUID.randomUUID()}",
                  "device_id": "${UUID.randomUUID()}",
                  "required_features": ["source-manifest-v1","control-before-content-v1","durable-receipts-v1","mobile-schedule-v1"],
                  "body": {
                    "kind": "mobile_schedule_snapshot",
                    "request_id": "${UUID.randomUUID()}",
                    "as_of": {"utc": "2026-12-18T20:00:00Z", "original_timezone": "UTC", "uncertainty_ms": 0},
                    "schedule_enabled": true,
                    "schedules": [$ruleJson],
                    "revision": 1,
                    "updated_at_ms": 1000
                  }
                }
            """.trimIndent()
            var rejected = false
            try {
                codec.decodeScheduleOrMessage(raw)
            } catch (_: IllegalArgumentException) {
                rejected = true
            }
            assertTrue("Expected rejection for rule $ruleJson", rejected)
        }
    }

    @Test
    fun preservesMobileKbMutateAck65536ByteCap() {
        val ack = SyncMessage(
            body = SyncBody.MobileKbMutateAck(
                item_id = "a".repeat(65536),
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
        assertEquals(ack, codec.decode(codec.encode(ack)))
    }
}
