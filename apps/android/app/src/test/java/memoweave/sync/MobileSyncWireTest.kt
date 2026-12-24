package memoweave.sync

import memoweave.contracts.TimeMark
import memoweave.syncwire.*
import memoweave.ui.chat.formatMobileTaskStateLabel
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.util.UUID

class MobileSyncWireTest {
    private val codec: SyncWireCodec by lazy {
        val schema = File(System.getProperty("memoweave.workspaceRoot"), "specs/sync/messages.schema.json").readText()
        SyncWireCodec(schema)
    }

    private val baselineFeatures = listOf(
        "source-manifest-v1",
        "control-before-content-v1",
        "durable-receipts-v1",
        "audio-core-v1",
        "receipt-state-v1",
        "primary-clock-v1",
        MOBILE_CHAT_FEATURE,
    )

    private fun wrap(body: SyncBody, features: List<String> = baselineFeatures) = SyncMessage(
        body = body,
        device_id = UUID.randomUUID().toString(),
        message_id = UUID.randomUUID().toString(),
        required_features = features,
        schema_version = 1,
        session_id = UUID.randomUUID().toString(),
    )

    @Test
    fun roundTripsAllMobileCompanionMessagesThroughRealSchemaValidator() {
        val now = TimeMark("UTC", 1, "2026-12-15T10:30:00Z")

        val chatSend = wrap(
            SyncBody.MobileChatSend(
                message = "切换电脑为深色模式",
                reference_date = "2026-12-15",
                request_id = UUID.randomUUID().toString(),
                session_id = "mobile-sess-1",
            ),
        )
        assertEquals(chatSend, codec.decode(codec.encode(chatSend)))

        val chatReply = wrap(
            SyncBody.MobileChatReply(
                action_summary = "电脑外观 -> 深色模式",
                provider = "织记桌面控制",
                replied_at = now,
                reply = "已将电脑端织记外观切换为「深色模式」。",
                request_id = (chatSend.body as SyncBody.MobileChatSend).request_id,
                session_id = "mobile-sess-1",
            ),
        )
        assertEquals(chatReply, codec.decode(codec.encode(chatReply)))

        val draftSync = wrap(
            SyncBody.MobileDraftSync(
                drafts = listOf(
                    MobileDraftItem(
                        id = "d-1",
                        reference_date = "2026-12-15",
                        text = "MOBILE_CHAT_HANDOFF_TOKEN_7749",
                        updated_at = "2026-12-15T10:31:00Z",
                    ),
                    MobileDraftItem(
                        id = "d-2",
                        reference_date = null,
                        text = "Second draft without ref date",
                        updated_at = "2026-12-15T10:32:00Z",
                    ),
                ),
                request_id = UUID.randomUUID().toString(),
            ),
        )
        assertEquals(draftSync, codec.decode(codec.encode(draftSync)))

        val draftAck = wrap(
            SyncBody.MobileDraftSyncAck(
                recent_sessions = listOf(
                    MobileChatSessionSummary(
                        backend = "mobile",
                        id = "mobile-handoff-inbox",
                        preview = "MOBILE_CHAT_HANDOFF_TOKEN_7749",
                        title = "来自手机的备忘与对话",
                        turn_count = 2,
                        updated_at_ms = 1_765_794_720_000L,
                    ),
                ),
                request_id = (draftSync.body as SyncBody.MobileDraftSync).request_id,
                synced_at = now,
                synced_ids = listOf("d-1", "d-2"),
            ),
        )
        assertEquals(draftAck, codec.decode(codec.encode(draftAck)))

        val workQuery = wrap(SyncBody.MobileWorkQuery(request_id = UUID.randomUUID().toString()))
        assertEquals(workQuery, codec.decode(codec.encode(workQuery)))

        val workNotReady = wrap(
            SyncBody.MobileWorkSnapshot(
                as_of = now,
                owner_ready = false,
                request_id = (workQuery.body as SyncBody.MobileWorkQuery).request_id,
                status_hint = "请先在电脑端「设置 → 个人与提醒」设置你的称呼，即可同步个人待办。",
                tasks = emptyList(),
            ),
        )
        val decodedNotReady = codec.decode(codec.encode(workNotReady))
        assertEquals(workNotReady, decodedNotReady)
        assertFalse((decodedNotReady.body as SyncBody.MobileWorkSnapshot).owner_ready)

        val workReady = wrap(
            SyncBody.MobileWorkSnapshot(
                as_of = now,
                owner_ready = true,
                request_id = UUID.randomUUID().toString(),
                status_hint = null,
                tasks = listOf(
                    MobileTaskItem(
                        due_display = "12-18",
                        id = "task-1",
                        is_candidate = false,
                        state = "pending",
                        title = "核对阿波罗三号本周进展",
                    ),
                    MobileTaskItem(
                        due_display = null,
                        id = "cand-1",
                        is_candidate = true,
                        state = "candidate",
                        title = "确认星海光电报价",
                    ),
                ),
            ),
        )
        assertEquals(workReady, codec.decode(codec.encode(workReady)))
        assertEquals("待处理", formatMobileTaskStateLabel("pending", false))
        assertEquals("待确认", formatMobileTaskStateLabel("candidate", true))
    }

    @Test(expected = IllegalArgumentException::class)
    fun rejectsMobileChatWithoutRequiredFeatureFlag() {
        val bad = wrap(
            SyncBody.MobileWorkQuery(request_id = UUID.randomUUID().toString()),
            features = baselineFeatures.filterNot { it == MOBILE_CHAT_FEATURE },
        )
        codec.encode(bad)
    }
}
