package memoweave.sync

import memoweave.contracts.TimeMark
import memoweave.syncwire.*
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.util.UUID

class MobileKbWireTest {
    private val codec: SyncWireCodec by lazy {
        val schema = File(System.getProperty("memoweave.workspaceRoot"), "specs/sync/messages.schema.json").readText()
        SyncWireCodec(schema)
    }

    private val kbFeatures = listOf(
        "source-manifest-v1",
        "control-before-content-v1",
        "durable-receipts-v1",
        "audio-core-v1",
        "receipt-state-v1",
        "primary-clock-v1",
        MOBILE_KB_FEATURE,
    )

    private fun wrap(body: SyncBody, features: List<String> = kbFeatures) = SyncMessage(
        body = body,
        device_id = UUID.randomUUID().toString(),
        message_id = UUID.randomUUID().toString(),
        required_features = features,
        schema_version = 1,
        session_id = UUID.randomUUID().toString(),
    )

    @Test
    fun roundTripsMobileKbMessagesAndProfileIdThroughRealSchema() {
        val now = TimeMark("UTC", 1, "2026-12-15T12:00:00Z")
        val reqId = UUID.randomUUID().toString()

        val query = wrap(
            SyncBody.MobileKbQuery(
                archive_mode = "all",
                date = "2026-12-15",
                month = "2026-12",
                query = "阿波罗",
                request_id = reqId,
            ),
        )
        assertEquals(query, codec.decode(codec.encode(query)))

        val sampleNode = MobileKbNode(
            aliases = listOf("Apollo"),
            archived = false,
            id = "kb:proj-1",
            kind = "project",
            label = "阿波罗重构",
            project_id = null,
            relation_count = 3,
            role = null,
            summary = "核心架构升级",
            tags = listOf("Q4"),
            verified = true,
        )
        val sampleEdge = MobileKbEdge(
            count = 2,
            from = "kb:proj-1",
            id = "edge-1",
            relation = "mentions",
            relation_label = "提及",
            status = "confirmed",
            to = "person:lin",
        )
        val sampleTimeline = MobileTimelineItem(
            archived = false,
            body = "确认 SQLite WAL 同步策略",
            entry_type = "decision",
            id = UUID.randomUUID().toString(),
            occurred_date = "2026-12-15",
            occurred_time = "15:00",
            project_label = "阿波罗重构",
            source_type = "mobile",
            tags = listOf("决策"),
            title = "决策 A-01：SQLite 持久化",
            todo_status = null,
        )

        val snapshot = wrap(
            SyncBody.MobileKbSnapshot(
                active_dates = listOf("2026-12-15", "2026-12-14"),
                archived_count = 1,
                as_of = now,
                duplicate_suggestions_count = 2,
                edges = listOf(sampleEdge),
                nodes = listOf(sampleNode),
                profile_id = "desktop-profile-001",
                request_id = reqId,
                timeline_entries = listOf(sampleTimeline),
            ),
        )
        assertEquals(snapshot, codec.decode(codec.encode(snapshot)))

        val mutateId = UUID.randomUUID().toString()
        val mutate = wrap(
            SyncBody.MobileKbMutate(
                op = "create_node",
                payload_json = MobileKbPayloadJson.createNode(
                    CreateNodePayload(
                        kind = "project",
                        title = "织记知识库",
                        summary = "跨端知识库",
                        tags = listOf("MVP"),
                    ),
                ),
                request_id = mutateId,
            ),
        )
        assertEquals(mutate, codec.decode(codec.encode(mutate)))

        val ack = wrap(
            SyncBody.MobileKbMutateAck(
                item_id = "kb:proj-2",
                ok = true,
                request_id = mutateId,
                snapshot = MobileKbSnapshotData(
                    active_dates = listOf("2026-12-15"),
                    archived_count = 1,
                    duplicate_suggestions_count = 0,
                    edges = listOf(sampleEdge),
                    nodes = listOf(sampleNode),
                    profile_id = "desktop-profile-001",
                    timeline_entries = listOf(sampleTimeline),
                ),
                summary = "已创建节点：织记知识库",
            ),
        )
        assertEquals(ack, codec.decode(codec.encode(ack)))

        val draftAckWithProfile = wrap(
            SyncBody.MobileDraftSyncAck(
                profile_id = "desktop-profile-001",
                recent_sessions = emptyList(),
                request_id = UUID.randomUUID().toString(),
                synced_at = now,
                synced_ids = emptyList(),
            ),
            features = kbFeatures.filterNot { it == MOBILE_KB_FEATURE } + MOBILE_CHAT_FEATURE,
        )
        assertEquals(draftAckWithProfile, codec.decode(codec.encode(draftAckWithProfile)))
    }

    @Test(expected = IllegalArgumentException::class)
    fun rejectsMobileKbQueryWithoutFeatureFlag() {
        val bad = wrap(
            SyncBody.MobileKbQuery(request_id = UUID.randomUUID().toString()),
            features = kbFeatures.filterNot { it == MOBILE_KB_FEATURE },
        )
        codec.encode(bad)
    }

    @Test
    fun roundTripsSmartArchiveSuggestAndApplyPayloads() {
        val suggestReqId = UUID.randomUUID().toString()
        val suggestMsg = wrap(
            SyncBody.MobileKbMutate(
                op = "suggest_smart_archive",
                payload_json = "{}",
                request_id = suggestReqId,
            ),
        )
        assertEquals(suggestMsg, codec.decode(codec.encode(suggestMsg)))

        val candidatesJson = """
            [
              {"id":"kb-node-2025","kind":"node","title":"2025 旧版同步引擎","reason":"2025 年已结项项目","bucket":"2025 历史项目"},
              {"target_id":"tl-done-1","target_kind":"timeline","title":"完成年度审计","reason":"已完成待办","archive_bucket":"已完成待办","occurred_date":"2026-12-10"}
            ]
        """.trimIndent()
        val ackMsg = wrap(
            SyncBody.MobileKbMutateAck(
                item_id = candidatesJson,
                ok = true,
                request_id = suggestReqId,
                snapshot = null,
                summary = "发现 2 项建议归档内容",
            ),
        )
        val decodedAck = codec.decode(codec.encode(ackMsg)).body as SyncBody.MobileKbMutateAck
        val parsed = MobileKbPayloadJson.parseSmartArchiveCandidates(decodedAck.item_id)
        assertEquals(2, parsed.size)
        assertEquals("kb-node-2025", parsed[0].id)
        assertEquals("node", parsed[0].kind)
        assertEquals("2025 历史项目", parsed[0].bucket)
        assertEquals("tl-done-1", parsed[1].id)
        assertEquals("timeline", parsed[1].kind)
        assertEquals("已完成待办", parsed[1].bucket)
        assertEquals("2026-12-10", parsed[1].occurredDate)

        assertTrue(MobileKbPayloadJson.parseSmartArchiveCandidates("[]").isEmpty())
        assertTrue(MobileKbPayloadJson.parseSmartArchiveCandidates(null).isEmpty())

        val applyPayload = MobileKbPayloadJson.applySmartArchive(parsed)
        assertTrue(applyPayload.contains("\"ids\":[\"kb-node-2025\",\"tl-done-1\"]"))
        assertTrue(applyPayload.contains("\"target_id\":\"kb-node-2025\""))
        assertTrue(applyPayload.contains("\"target_kind\":\"timeline\""))

        val applyMsg = wrap(
            SyncBody.MobileKbMutate(
                op = "apply_smart_archive",
                payload_json = applyPayload,
                request_id = UUID.randomUUID().toString(),
            ),
        )
        assertEquals(applyMsg, codec.decode(codec.encode(applyMsg)))
    }
}
