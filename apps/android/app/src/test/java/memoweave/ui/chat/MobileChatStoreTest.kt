package memoweave.ui.chat

import memoweave.syncwire.MobileChatSessionSummary
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.time.Instant

class MobileChatStoreTest {
    private class MemoryComposerBackend(initial: String = "") : ComposerDraftBackend {
        var value: String = initial
        override fun readComposerDraft(): String = value
        override fun writeComposerDraft(text: String) { value = text }
    }

    @Test
    fun persistsMultipleDraftsWithoutOverwriteAndSupportsUndoAndColdRestart() {
        val dir = Files.createTempDirectory("memoweave-chat-store-test").toFile()
        try {
            val stateFile = File(dir, "mobile-chat-thread.json")
            val composer = MemoryComposerBackend()
            val store = FileMobileChatStore(stateFile, composer)

            val now = Instant.now().toString()
            val draft1 = MobileChatItem(
                id = "draft-1",
                role = ChatItemRole.USER,
                text = "Apollo_Q4_Draft1_Check_VAD",
                referenceDate = "2026-12-15",
                createdAtIso = now,
                updatedAtIso = now,
                syncState = ChatSyncState.PENDING_SYNC,
            )
            val draft2 = MobileChatItem(
                id = "draft-2",
                role = ChatItemRole.USER,
                text = "Draft2_Switch_Dark_Mode",
                referenceDate = "2026-12-15",
                createdAtIso = now,
                updatedAtIso = now,
                syncState = ChatSyncState.PENDING_SYNC,
            )

            store.addItem(draft1)
            store.addItem(draft2)
            assertEquals(2, store.state.value.items.size)
            assertEquals(2, store.pendingCount.value)
            assertEquals(listOf("draft-1", "draft-2"), store.pendingDraftItems().map { it.id })

            // Auto-persist unsaved composer draft across force-stop
            store.saveComposerDraft("UNSAVED_COMPOSER_TEXT_999")
            assertEquals("UNSAVED_COMPOSER_TEXT_999", composer.value)

            // Undo delete restores item at exact index
            val removed = store.removeItem("draft-1")
            assertNotNull(removed)
            assertEquals(0, removed!!.first)
            assertEquals(1, store.state.value.items.size)

            store.restoreItem(removed.first, removed.second)
            assertEquals(listOf("draft-1", "draft-2"), store.state.value.items.map { it.id })

            // Simulate process restart with new FileMobileChatStore reading same file & backend
            val restarted = FileMobileChatStore(stateFile, composer)
            assertEquals(2, restarted.state.value.items.size)
            assertEquals("UNSAVED_COMPOSER_TEXT_999", restarted.loadComposerDraft())
            // Cold-restore notice fires ONCE after cold launch, never repeatedly on tab switches
            assertTrue(restarted.consumeColdRestoreNotice())
            assertFalse(restarted.consumeColdRestoreNotice())

            // Mark drafts synced & attach Desktop recent sessions
            restarted.markDraftsSynced(
                syncedIds = listOf("draft-1", "draft-2"),
                recentSessions = listOf(
                    MobileChatSessionSummary(
                        id = "mobile-handoff-inbox",
                        title = "来自手机的备忘与对话",
                        backend = "mobile",
                        turn_count = 2,
                        updated_at_ms = 1_765_000_000_000L,
                        preview = "Draft2_Switch_Dark_Mode",
                    ),
                ),
            )
            assertEquals(0, restarted.pendingCount.value)
            assertTrue(restarted.state.value.items.all { it.syncState == ChatSyncState.SYNCED_DESKTOP })
            assertEquals(1, restarted.state.value.recentDesktopSessions.size)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun clearsStaleDesktopRepliesOnProfileSwitchAndFreshPairingWhilePreservingUnsentDrafts() {
        val dir = Files.createTempDirectory("memoweave-chat-profile-switch-test").toFile()
        try {
            val stateFile = File(dir, "mobile-chat-thread.json")
            val store = FileMobileChatStore(stateFile, MemoryComposerBackend())
            val now = Instant.now().toString()
            val initialSessionId = store.sessionId()

            // Seed Profile A thread with synced user turn, Desktop assistant reply, receipt, and an unsent local draft
            store.addItem(
                MobileChatItem(
                    id = "old-user-1",
                    role = ChatItemRole.USER,
                    text = "阿波罗压测结论是什么？",
                    referenceDate = "2026-12-15",
                    createdAtIso = now,
                    updatedAtIso = now,
                    syncState = ChatSyncState.SYNCED_DESKTOP,
                ),
            )
            store.addItem(
                MobileChatItem(
                    id = "old-assistant-1",
                    role = ChatItemRole.ASSISTANT,
                    text = "[S1] fixtures_apollo_extra\\08_阿波罗重构_压测结论.md",
                    referenceDate = "2026-12-15",
                    createdAtIso = now,
                    updatedAtIso = now,
                    syncState = ChatSyncState.SYNCED_DESKTOP,
                    provider = "memory",
                ),
            )
            store.addItem(
                MobileChatItem(
                    id = "old-receipt-1",
                    role = ChatItemRole.SYSTEM_RECEIPT,
                    text = "已开启主动感知",
                    referenceDate = "2026-12-15",
                    createdAtIso = now,
                    updatedAtIso = now,
                    syncState = ChatSyncState.LOCAL_ONLY,
                ),
            )
            store.addItem(
                MobileChatItem(
                    id = "unsent-local-draft",
                    role = ChatItemRole.USER,
                    text = "Offline_Unsent_Draft_Keep_Me",
                    referenceDate = "2026-12-16",
                    createdAtIso = now,
                    updatedAtIso = now,
                    syncState = ChatSyncState.PENDING_SYNC,
                ),
            )
            store.markDraftsSynced(
                syncedIds = emptyList(),
                recentSessions = listOf(
                    MobileChatSessionSummary(
                        id = "profile-a-session",
                        title = "旧 Profile 对话",
                        backend = "desktop",
                        turn_count = 4,
                        updated_at_ms = 1_765_000_000_000L,
                        preview = "旧摘要",
                    ),
                ),
                profileId = "profile-r16",
            )
            assertEquals(4, store.state.value.items.size)
            assertEquals(1, store.state.value.recentDesktopSessions.size)

            // Switching to Profile B must wipe old Desktop replies, old synced turns, receipts & pills,
            // rotate sessionId, and keep ONLY the unsent local draft!
            store.resetForDesktopProfile("profile-r17")
            assertEquals("profile-r17", store.state.value.desktopProfileId)
            assertNotEquals(initialSessionId, store.sessionId())
            assertTrue(store.state.value.recentDesktopSessions.isEmpty())
            assertEquals(listOf("unsent-local-draft"), store.state.value.items.map { it.id })
            assertTrue(store.state.value.items.none { it.role == ChatItemRole.ASSISTANT })

            // Same profile id must NOT clear active replies
            store.addItem(
                MobileChatItem(
                    id = "new-assistant-r17",
                    role = ChatItemRole.ASSISTANT,
                    text = "Round 17 新回复",
                    referenceDate = "2026-12-16",
                    createdAtIso = now,
                    updatedAtIso = now,
                    syncState = ChatSyncState.SYNCED_DESKTOP,
                ),
            )
            store.resetForDesktopProfile("profile-r17")
            assertEquals(2, store.state.value.items.size)

            // Direct markDraftsSynced reporting profile C also clears Profile B assistant reply
            store.markDraftsSynced(
                syncedIds = listOf("unsent-local-draft"),
                recentSessions = emptyList(),
                profileId = "profile-r18",
            )
            assertEquals("profile-r18", store.state.value.desktopProfileId)
            assertEquals(listOf("unsent-local-draft"), store.state.value.items.map { it.id })
            assertTrue(store.state.value.items.none { it.role == ChatItemRole.ASSISTANT })

            // Fresh QR pairing (`resetForDesktopProfile(null)`) wipes synced messages even across re-pair
            store.addItem(
                MobileChatItem(
                    id = "r18-reply",
                    role = ChatItemRole.ASSISTANT,
                    text = "R18 reply",
                    referenceDate = "2026-12-16",
                    createdAtIso = now,
                    updatedAtIso = now,
                    syncState = ChatSyncState.SYNCED_DESKTOP,
                ),
            )
            store.resetForDesktopProfile(null)
            assertNull(store.state.value.desktopProfileId)
            assertTrue(store.state.value.items.isEmpty())
        } finally {
            dir.deleteRecursively()
        }
    }
}
