package memoweave.sync

import android.content.SharedPreferences
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import memoweave.cache.CachedAudio
import memoweave.capture.VoiceBookmark
import memoweave.capture.VoiceBookmarkCategory
import memoweave.contracts.Epochs
import memoweave.contracts.SourceRef
import memoweave.syncwire.ControlVersion
import memoweave.syncwire.DesiredState
import memoweave.syncwire.MobileKbEdge
import memoweave.syncwire.MobileKbNode
import memoweave.syncwire.MobileKbSnapshotData
import memoweave.syncwire.MobileTimelineItem
import memoweave.syncwire.PinnedChannel
import memoweave.syncwire.ReceiptKind
import memoweave.syncwire.SourceReceipt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File
import java.io.IOException
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.nio.file.Files
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class Sprint1SecurityAndSyncReliabilityTest {

    private class InMemorySharedPreferences(
        private val onCommitHook: (() -> Unit)? = null,
    ) : SharedPreferences {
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
                onCommitHook?.invoke()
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

    private fun makeCert(seed: Int): Pair<String, String> {
        val bytes = ByteArray(200) { (it * 17 + seed).toByte() }
        return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes) to PinnedChannel.fingerprint(bytes)
    }

    // -------------------------------------------------------------------------
    // P0-04 (Android): Multi-host UDP discovery non-early-exit & MITM rejection
    // -------------------------------------------------------------------------

    @Test
    fun udpPairingDiscoveryCollectsAllMultiplePairingActiveRespondersWithoutEarlyExit() {
        val (certA, fpA) = makeCert(1)
        val (certB, fpB) = makeCert(2)
        val (certSpoofSameId, fpSpoofSameId) = makeCert(3)

        val loopback = InetAddress.getByName("127.0.0.1")
        val server = DatagramSocket(0, loopback)
        val port = server.localPort
        val ready = CountDownLatch(1)
        val responder = Thread {
            try {
                server.soTimeout = 2000
                ready.countDown()
                val buf = ByteArray(512)
                val req = DatagramPacket(buf, buf.size)
                server.receive(req)
                val probe = Json.parseToJsonElement(String(req.data, 0, req.length, Charsets.UTF_8)).jsonObject
                val nonce = probe["nonce"]!!.jsonPrimitive.content

                // 1. Fast responder (e.g. LAN attacker) answers immediately with pairing_active=true
                val reply1 = """{"kind":"memoweave_announce_v1","nonce":"$nonce","host_device_id":"pc-fast","host_name":"FastAttacker","sync_port":37277,"protocol_version":1,"features":[],"certificate_der":"$certA","certificate_sha256":"$fpA","pairing_active":true}""".toByteArray(Charsets.UTF_8)
                server.send(DatagramPacket(reply1, reply1.size, req.address, req.port))
                // Duplicate packet from same responder should deduplicate cleanly
                server.send(DatagramPacket(reply1, reply1.size, req.address, req.port))

                // 2. Legitimate PC responds 120ms later with pairing_active=true
                Thread.sleep(120L)
                val reply2 = """{"kind":"memoweave_announce_v1","nonce":"$nonce","host_device_id":"pc-legit","host_name":"MyDesktop","sync_port":37278,"protocol_version":1,"features":[],"certificate_der":"$certB","certificate_sha256":"$fpB","pairing_active":true}""".toByteArray(Charsets.UTF_8)
                server.send(DatagramPacket(reply2, reply2.size, req.address, req.port))

                // 3. Another spoofing responder reusing pc-legit's host_device_id with a different cert/port
                Thread.sleep(80L)
                val reply3 = """{"kind":"memoweave_announce_v1","nonce":"$nonce","host_device_id":"pc-legit","host_name":"MyDesktopSpoof","sync_port":37279,"protocol_version":1,"features":[],"certificate_der":"$certSpoofSameId","certificate_sha256":"$fpSpoofSameId","pairing_active":true}""".toByteArray(Charsets.UTF_8)
                server.send(DatagramPacket(reply3, reply3.size, req.address, req.port))
            } catch (_: Exception) {
            } finally {
                server.close()
            }
        }
        responder.start()
        assertTrue(ready.await(1, TimeUnit.SECONDS))

        val discovered = LanDesktopDiscovery.discoverDesktopsUdp(
            expectedDeviceId = null,
            timeoutMs = 2000L,
            udpPort = port,
            targets = listOf(loopback),
            stopOnPairingActive = true,
            pairingCollectionWindowMs = 500L,
        )
        responder.join(2000)

        // All 3 distinct responders MUST be collected (duplicate collapsed, spoofed same-ID NOT collapsed!)
        assertEquals("Must collect all 3 distinct pairing_active responders", 3, discovered.size)
        assertEquals(setOf(fpA, fpB, fpSpoofSameId), discovered.map { it.certificateSha256 }.toSet())

        // selectPairingCandidate MUST NOT silently pick first() when >1 active hosts exist!
        assertNull(LanDesktopDiscovery.selectPairingCandidate(discovered))

        // resolveShortCodePairTarget MUST throw AmbiguousPairingHostException with user-readable host details!
        try {
            SyncWireTransport.resolveShortCodePairTarget("482916", discovered, InetAddress::getByName)
            fail("Multiple pairing_active hosts MUST fail with AmbiguousPairingHostException")
        } catch (err: AmbiguousPairingHostException) {
            assertEquals(3, err.candidates.size)
            val msg = err.message.orEmpty()
            assertTrue("Message must mention count: $msg", msg.contains("3 台"))
            assertTrue("Message must include host name: $msg", msg.contains("FastAttacker"))
            assertTrue("Message must include fingerprint prefix: $msg", msg.contains(fpA.uppercase().take(8)))
            assertTrue("Message must fit single-line <=160 chars for SyncCoordinator sanitizer", msg.length <= 160 && !msg.contains('\n'))
            val formatted = SyncCoordinator.formatUserFacingSyncError(err, isShortCode = true, isPairing = true)
            assertEquals("SyncCoordinator must preserve the specific multi-host warning verbatim", msg, formatted)
        }
    }

    @Test
    fun pinnedShortCodePairingRoundTripsCleanlyAndIsRejectedByExternalPairingParser() {
        val (certDer, fp) = makeCert(42)
        val desktop = DiscoveredDesktop(
            hostAddress = "192.168.10.42",
            syncPort = 37277,
            hostDeviceId = "pc-pinned-42",
            hostName = "LabPC",
            certificateDer = certDer,
            certificateSha256 = fp,
            pairingActive = true,
        )

        val encoded = SyncWireTransport.encodePinnedShortCodePairing(desktop, "482 916", InetAddress::getByName)
        assertFalse(SyncWireTransport.isSixDigitPairingCode(encoded))
        assertNotNull("External validatePairingCode must reject internal pinned short-code format", SyncWireTransport.validatePairingCode(encoded))

        val parsed = SyncWireTransport.tryParsePinnedShortCodePairing(encoded, InetAddress::getByName)
        assertNotNull(parsed)
        assertEquals("192.168.10.42:37277", parsed!!.host.endpoint)
        assertEquals("pc-pinned-42", parsed.host.primaryDeviceId)
        assertEquals(fp, parsed.host.fingerprint)
        assertEquals("482916", parsed.token)
    }

    // -------------------------------------------------------------------------
    // P0-06 (Android): MobileKbStore.resetForDesktopProfile preserves offline work
    // -------------------------------------------------------------------------

    @Test
    fun mobileKbResetForDesktopProfilePreservesPendingMutationsAndLocalItemsWhileClearingRemoteSnapshots() {
        val dir = Files.createTempDirectory("mw-p006-kb-reset").toFile()
        try {
            val file = File(dir, "mobile-kb-store.json")
            val store = FileMobileKbStore(file)

            // 1. Seed remote snapshot from old Desktop profile A
            store.applyServerSnapshot(
                MobileKbSnapshotData(
                    active_dates = listOf("2026-12-10", "2026-12-11"),
                    archived_count = 3L,
                    duplicate_suggestions_count = 4L,
                    edges = listOf(
                        MobileKbEdge(
                            count = 2L,
                            from = "remote-node-1",
                            id = "remote-edge-1",
                            relation = "works_on",
                            relation_label = "参与",
                            status = "active",
                            to = "remote-node-2",
                        ),
                    ),
                    nodes = listOf(
                        MobileKbNode(
                            aliases = emptyList(),
                            archived = false,
                            id = "remote-node-1",
                            kind = "person",
                            label = "旧电脑远程人物",
                            relation_count = 1L,
                            summary = "来自旧电脑",
                            tags = emptyList(),
                            verified = true,
                        ),
                    ),
                    profile_id = "profile-old-desktop",
                    timeline_entries = listOf(
                        MobileTimelineItem(
                            archived = false,
                            body = "旧电脑远程事件",
                            entry_type = "note",
                            id = "remote-tl-1",
                            occurred_date = "2026-12-10",
                            occurred_time = "09:00",
                            source_type = "desktop",
                            tags = emptyList(),
                            title = "旧电脑远程记录",
                        ),
                    ),
                ),
                asOfIso = "2026-12-11T10:00:00Z",
            )
            assertEquals(1, store.state.value.nodes.size)
            assertEquals(1, store.state.value.edges.size)
            assertEquals(1, store.state.value.timelineEntries.size)

            // 2. Create unsynced offline work on phone: note, todo, node, voice bookmark
            val (localNote, noteMut) = store.createTimelineEntry(
                title = "离线手记不能丢",
                body = "配对前写下的重要想法",
                entryType = "note",
                occurredDate = "2026-12-24",
                occurredTime = "10:15",
            )
            val (localTodo, todoMut) = store.createTimelineEntry(
                title = "离线待办事项",
                body = "检查同步链路",
                entryType = "todo",
                occurredDate = "2026-12-24",
                occurredTime = "10:20",
            )
            val toggleMut = store.toggleTodo(localTodo.id, done = true)
            val (localNode, nodeMut) = store.createNode(
                kind = "project",
                title = "离线新建项目节点",
                summary = "本地乐观节点",
                tags = listOf("offline"),
                aliases = emptyList(),
                role = null,
            )
            val bmMut = store.enqueueVoiceBookmark(
                VoiceBookmark(
                    id = "offline-bm-1",
                    createdMs = 1766550000000L,
                    offsetMs = 5000L,
                    category = VoiceBookmarkCategory.HIGHLIGHT.key,
                    label = "重点 · 00:05",
                ),
            )
            assertEquals(5, store.state.value.pendingMutations.size)

            // 3. Pairing invokes resetForDesktopProfile(null)
            store.resetForDesktopProfile(null)

            val afterReset = store.state.value
            assertNull("profileId must be cleared", afterReset.profileId)
            assertNull("asOfIso (lastSyncedAt) must be cleared", afterReset.asOfIso)
            assertTrue("Remote edges must be cleared", afterReset.edges.isEmpty())
            assertEquals(0L, afterReset.duplicateSuggestionsCount)

            // Remote node & remote timeline entry cleared; local optimistic items strictly preserved!
            assertEquals(listOf(localNode.id), afterReset.nodes.map { it.id })
            assertEquals(setOf(localNote.id, localTodo.id), afterReset.timelineEntries.map { it.id }.toSet())
            assertEquals("done", afterReset.timelineEntries.first { it.id == localTodo.id }.todo_status)
            assertEquals(listOf("2026-12-24"), afterReset.activeDates)
            assertEquals(
                listOf(noteMut.id, todoMut.id, toggleMut.id, nodeMut.id, bmMut.id),
                afterReset.pendingMutations.map { it.id },
            )

            // 4. Persists cleanly across cold restart
            val reloaded = FileMobileKbStore(file)
            assertEquals(5, reloaded.state.value.pendingMutations.size)
            assertEquals(listOf(localNode.id), reloaded.state.value.nodes.map { it.id })
            assertEquals(setOf(localNote.id, localTodo.id), reloaded.state.value.timelineEntries.map { it.id }.toSet())

            // 5. First server snapshot from newly paired Desktop MUST keep pending mutations & local items!
            reloaded.applyServerSnapshot(
                MobileKbSnapshotData(
                    active_dates = listOf("2026-12-24"),
                    archived_count = 0L,
                    duplicate_suggestions_count = 0L,
                    edges = emptyList(),
                    nodes = emptyList(),
                    profile_id = "profile-new-desktop",
                    timeline_entries = emptyList(),
                ),
            )
            assertEquals("profile-new-desktop", reloaded.state.value.profileId)
            assertEquals(5, reloaded.state.value.pendingMutations.size)
            assertEquals(listOf(localNode.id), reloaded.state.value.nodes.map { it.id })
            assertEquals(setOf(localNote.id, localTodo.id), reloaded.state.value.timelineEntries.map { it.id }.toSet())

            // 6. Calling resetForDesktopProfile with the SAME non-null profileId is a safe no-op
            reloaded.resetForDesktopProfile("profile-new-desktop")
            assertEquals("profile-new-desktop", reloaded.state.value.profileId)
            assertEquals(5, reloaded.state.value.pendingMutations.size)
        } finally {
            dir.deleteRecursively()
        }
    }

    // -------------------------------------------------------------------------
    // P0-06 (Android): ReceiptLedger same-host re-pair quarantine & deadlock fix
    // -------------------------------------------------------------------------

    @Test
    fun receiptLedgerQuarantinesPriorGenClipsOnSameHostRepairWhilePreservingSteadyStateAndFirstPair() {
        // 1. Same primary + unchanged cert + approvedPairing=true -> resets & quarantines under "$primary:prev-gen"
        val sameHostRepair = decideReceiptRebind(
            boundPrimary = "primary-a",
            newPrimary = "primary-a",
            previousPairedPrimary = "primary-a",
            previousHostFingerprint = "fp-same",
            newHostFingerprint = "fp-same",
            approvedPairing = true,
        )
        assertTrue(sameHostRepair.shouldRebind)
        assertTrue(sameHostRepair.resetReceipts)
        assertEquals("primary-a:prev-gen", sameHostRepair.formerOwnerKey)

        // 2. Steady-state reconnect (approvedPairing=false) on same primary -> preserves receipts untouched!
        val steadyState = decideReceiptRebind(
            boundPrimary = "primary-a",
            newPrimary = "primary-a",
            previousPairedPrimary = "primary-a",
            previousHostFingerprint = "fp-same",
            newHostFingerprint = "fp-same",
            approvedPairing = false,
        )
        assertFalse(steadyState.shouldRebind)
        assertFalse(steadyState.resetReceipts)
        assertNull(steadyState.formerOwnerKey)

        // 3. Brand-new first-time pairing (no prior primary) -> does NOT quarantine standalone offline clips
        val firstPair = decideReceiptRebind(
            boundPrimary = null,
            newPrimary = "primary-a",
            previousPairedPrimary = null,
            previousHostFingerprint = null,
            newHostFingerprint = "fp-a",
            approvedPairing = true,
        )
        assertTrue(firstPair.shouldRebind)
        assertTrue(firstPair.resetReceipts)
        assertNull("Standalone clips recorded before first pairing must NOT be quarantined", firstPair.formerOwnerKey)

        // 4. End-to-end ReceiptLedger.bindPrimary with in-memory prefs proves quarantine eliminates head-of-line deadlock
        val prefs = InMemorySharedPreferences()
        val deviceId = "11111111-1111-4111-8111-111111111111"
        val ledger = ReceiptLedger(
            prefs = prefs,
            deviceIdProvider = { deviceId },
            allowsSourceCheck = { true },
            allowsBinaryCheck = { true },
            warmControls = {},
            onProcessedSupersede = { _, _ -> },
        )
        val hash1 = "a".repeat(64)
        val source1 = SourceRef(deviceId, 1L, "stream-gen1")
        ledger.bindPrimary("primary-a", null, { emptyList() }, null, "fp-same", approvedPairing = true)
        ledger.bind(source1, hash1, localId = "clip-gen1")
        ledger.apply(SourceReceipt(hash1, ReceiptKind.StoredOnPrimary("rcpt-gen1"), source1))
        assertEquals("rcpt-gen1", ledger.current(source1)?.storageReceipt)
        assertTrue(ledger.foreignLocalIds().isEmpty())

        // Same-host re-pair with unchanged fingerprint
        ledger.bindPrimary(
            primary = "primary-a",
            previousPairedPrimary = "primary-a",
            presentClips = { listOf("clip-gen1") },
            previousHostFingerprint = "fp-same",
            newHostFingerprint = "fp-same",
            approvedPairing = true,
        )
        assertNull("Old storage receipt must be cleared on re-pair", ledger.current(source1)?.storageReceipt)
        assertTrue("Prior-generation clip must be quarantined in foreignLocalIds()", "clip-gen1" in ledger.foreignLocalIds())

        // New clip recorded after re-pair is NOT quarantined
        val hash2 = "b".repeat(64)
        val source2 = SourceRef(deviceId, 2L, "stream-gen2")
        ledger.bind(source2, hash2, localId = "clip-gen2")
        assertFalse("New clip after re-pair must upload normally", "clip-gen2" in ledger.foreignLocalIds())
        assertTrue("Prior-generation clip remains quarantined", "clip-gen1" in ledger.foreignLocalIds())
    }

    // -------------------------------------------------------------------------
    // P1-14 (part): Process-wide companion lock across distinct ReceiptLedger instances
    // -------------------------------------------------------------------------

    @Test
    fun distinctReceiptLedgerInstancesAreMutuallyExcludedByCompanionLock() {
        val deviceId = "22222222-2222-4222-8222-222222222222"
        val enteredFirstCommit = CountDownLatch(1)
        val releaseFirstCommit = CountDownLatch(1)
        val secondEnteredWhileFirstHeld = AtomicBoolean(false)
        val activeInCriticalSection = AtomicInteger(0)
        val hookArmed = AtomicBoolean(true)

        val sharedPrefs = InMemorySharedPreferences(
            onCommitHook = {
                val concurrent = activeInCriticalSection.incrementAndGet()
                try {
                    if (concurrent > 1) {
                        secondEnteredWhileFirstHeld.set(true)
                    }
                    if (hookArmed.compareAndSet(true, false)) {
                        enteredFirstCommit.countDown()
                        releaseFirstCommit.await(2, TimeUnit.SECONDS)
                    }
                } finally {
                    activeInCriticalSection.decrementAndGet()
                }
            },
        )

        fun newInstance() = ReceiptLedger(
            prefs = sharedPrefs,
            deviceIdProvider = { deviceId },
            allowsSourceCheck = { true },
            allowsBinaryCheck = { true },
            warmControls = {},
            onProcessedSupersede = { _, _ -> },
        )

        val instanceA = newInstance()
        val instanceB = newInstance()
        val srcA = SourceRef(deviceId, 1L, "stream-a")
        val srcB = SourceRef(deviceId, 2L, "stream-b")
        val secondFinished = CountDownLatch(1)

        val t1 = Thread { instanceA.bind(srcA, "c".repeat(64), localId = "clip-a") }
        val t2 = Thread {
            assertTrue(enteredFirstCommit.await(2, TimeUnit.SECONDS))
            instanceB.bind(srcB, "d".repeat(64), localId = "clip-b")
            secondFinished.countDown()
        }
        t1.start()
        t2.start()

        assertTrue("Thread 1 must enter critical section", enteredFirstCommit.await(2, TimeUnit.SECONDS))
        // While Thread 1 holds companion lock inside instanceA.bind(), Thread 2 on distinct instanceB MUST block!
        assertFalse("Distinct ReceiptLedger instance B must NOT overlap with instance A!", secondFinished.await(150, TimeUnit.MILLISECONDS))

        releaseFirstCommit.countDown()
        t1.join(2000)
        t2.join(2000)
        assertTrue(secondFinished.await(2, TimeUnit.SECONDS))
        assertFalse("Zero overlap allowed between distinct ReceiptLedger instances", secondEnteredWhileFirstHeld.get())
        assertNotNull(newInstance().current(srcA))
        assertNotNull(newInstance().current(srcB))

        // Parallel stress test: concurrent bind + purge across ephemeral instances produces zero errors
        val stressPrefs = InMemorySharedPreferences()
        val pool = Executors.newFixedThreadPool(4)
        val errors = AtomicInteger(0)
        try {
            val done = CountDownLatch(40)
            for (i in 1..40) {
                pool.execute {
                    try {
                        val ephemeral = ReceiptLedger(
                            prefs = stressPrefs,
                            deviceIdProvider = { deviceId },
                            allowsSourceCheck = { true },
                            allowsBinaryCheck = { true },
                            warmControls = {},
                            onProcessedSupersede = { _, _ -> },
                        )
                        val src = SourceRef(deviceId, i.toLong(), "stress-stream")
                        ephemeral.bind(src, "e".repeat(64), localId = "clip-$i")
                        if (i % 2 == 0) {
                            ephemeral.purge(listOf(src))
                        }
                    } catch (_: Throwable) {
                        errors.incrementAndGet()
                    } finally {
                        done.countDown()
                    }
                }
            }
            assertTrue(done.await(5, TimeUnit.SECONDS))
            assertEquals(0, errors.get())
            val verifier = ReceiptLedger(
                prefs = stressPrefs,
                deviceIdProvider = { deviceId },
                allowsSourceCheck = { true },
                allowsBinaryCheck = { true },
                warmControls = {},
                onProcessedSupersede = { _, _ -> },
            )
            assertEquals(20, verifier.rows().size)
        } finally {
            pool.shutdownNow()
        }
    }

    // -------------------------------------------------------------------------
    // P0-06 (Android): Mid-handshake pairing failure never locks out standalone capture
    //                  & SpeakerClaimRepository cleared only on cross-host switch after success
    // -------------------------------------------------------------------------

    @Test
    fun midHandshakePairingFailureWhenUnpairedRollsBackPhoneControlsAndPreservesStandaloneCapture() {
        val boot = "boot-unpaired-1"
        val initialUnpaired = LocalControls(paired = false, desired = DesiredState.PAUSED)
        assertTrue("Unpaired phone allows standalone capture", PhoneControls.evaluateCaptureAllowed(initialUnpaired, boot, 1000L))

        var savedHost: PairedHost? = null
        var currentControls = initialUnpaired
        var speakerClaimsCleared = false
        var onBindRan = false

        // Simulate pairing attempt that connects, receives Hello (onBindPrimary runs), then drops before ControlSnapshot!
        try {
            NativeSyncClient.runApprovedPairingTransaction(
                previousHost = null,
                onBindPrimaryOccurred = { onBindRan },
                resolvedNewPrimary = { "primary-a" },
                restoreHost = { prev -> savedHost = prev },
                restoreControls = {
                    currentControls = PhoneControls.transitionRestoreAfterFailedPairing(currentControls, initialUnpaired)
                },
                clearSpeakerClaimsOnHostSwitch = { speakerClaimsCleared = true },
            ) {
                onBindRan = true
                currentControls = PhoneControls.transitionPrimaryBinding(
                    previous = currentControls,
                    primary = "primary-a",
                    previousPairedPrimary = null,
                    approvedPairing = true,
                ).state
                savedHost = PairedHost("192.168.10.20:37277", "cert", "fp", "primary-a")
                // Mid-handshake controls are paired=true, snapshotHash=null -> captureAllowed=false during handshake
                assertTrue(currentControls.paired)
                assertFalse(PhoneControls.evaluateCaptureAllowed(currentControls, boot, 1000L))
                throw IOException("Desktop disconnected before ControlSnapshot")
            }
            fail("Expected IOException to propagate")
        } catch (_: IOException) {
            // expected
        }

        assertNull("Uncommitted host must be cleared on failed initial pair", savedHost)
        assertFalse("PhoneControls must NOT stay stuck in paired=true after failed initial pair!", currentControls.paired)
        assertNull(currentControls.primaryDeviceId)
        assertTrue(
            "Standalone local recording MUST remain allowed after mid-handshake failure!",
            PhoneControls.evaluateCaptureAllowed(currentControls, boot, 2000L),
        )
        assertFalse("Speaker claims must NOT be cleared on failed pairing", speakerClaimsCleared)
    }

    @Test
    fun speakerClaimsPreservedOnFirstPairAndSameHostRepairAndClearedOnlyAfterCrossHostSuccess() {
        assertFalse(NativeSyncClient.shouldClearSpeakerClaimsAfterPair(null, "primary-a"))
        assertFalse(NativeSyncClient.shouldClearSpeakerClaimsAfterPair("primary-a", "primary-a"))
        assertTrue(NativeSyncClient.shouldClearSpeakerClaimsAfterPair("primary-a", "primary-b"))

        // 1. First-time pair success: speaker claims NOT cleared
        var clearedFirst = false
        NativeSyncClient.runApprovedPairingTransaction(
            previousHost = null,
            onBindPrimaryOccurred = { true },
            resolvedNewPrimary = { "primary-a" },
            restoreHost = {},
            restoreControls = {},
            clearSpeakerClaimsOnHostSwitch = { clearedFirst = true },
        ) { "ok" }
        assertFalse(clearedFirst)

        // 2. Same-host re-pair success: speaker claims NOT cleared
        var clearedSameHost = false
        NativeSyncClient.runApprovedPairingTransaction(
            previousHost = PairedHost("192.168.10.10:37277", "c", "fp", "primary-a"),
            onBindPrimaryOccurred = { true },
            resolvedNewPrimary = { "primary-a" },
            restoreHost = {},
            restoreControls = {},
            clearSpeakerClaimsOnHostSwitch = { clearedSameHost = true },
        ) { "ok" }
        assertFalse(clearedSameHost)

        // 3. Cross-host switch failure: speaker claims NOT cleared & previous host/controls restored!
        val prevHost = PairedHost("192.168.10.10:37277", "c-a", "fp-a", "primary-a")
        val deniedSrc = SourceRef("11111111-1111-4111-8111-111111111111", 9L, "stream-del")
        val prevControls = LocalControls(
            paired = true,
            primaryDeviceId = "primary-a",
            version = ControlVersion(Epochs(2, 3), 5),
            snapshotHash = "hash-a5",
            desired = DesiredState.ACTIVE,
            bootId = "boot-1",
            activeUntilElapsedMs = 999_999L,
            denied = listOf(deniedSrc),
        )
        var restoredHost: PairedHost? = null
        var restoredControls: LocalControls? = null
        var clearedOnFailedSwitch = false
        try {
            NativeSyncClient.runApprovedPairingTransaction(
                previousHost = prevHost,
                onBindPrimaryOccurred = { true },
                resolvedNewPrimary = { "primary-b" },
                restoreHost = { restoredHost = it },
                restoreControls = {
                    val mid = PhoneControls.transitionPrimaryBinding(prevControls, "primary-b", "primary-a", approvedPairing = true).state
                    restoredControls = PhoneControls.transitionRestoreAfterFailedPairing(mid, prevControls)
                },
                clearSpeakerClaimsOnHostSwitch = { clearedOnFailedSwitch = true },
            ) {
                throw IOException("Handshake aborted")
            }
            fail("Expected IOException")
        } catch (_: IOException) {
            // expected
        }
        assertFalse(clearedOnFailedSwitch)
        assertEquals(prevHost, restoredHost)
        assertEquals("primary-a", restoredControls?.primaryDeviceId)
        assertEquals("hash-a5", restoredControls?.snapshotHash)
        assertTrue(deniedSrc in restoredControls!!.denied)

        // 4. Cross-host switch success: speaker claims cleared ONLY after block() finishes!
        val events = mutableListOf<String>()
        NativeSyncClient.runApprovedPairingTransaction(
            previousHost = prevHost,
            onBindPrimaryOccurred = { true },
            resolvedNewPrimary = { "primary-b" },
            restoreHost = {},
            restoreControls = {},
            clearSpeakerClaimsOnHostSwitch = { events.add("clear_speaker_claims") },
        ) {
            events.add("exchange_succeeded")
            "ok"
        }
        assertEquals(listOf("exchange_succeeded", "clear_speaker_claims"), events)
    }

    // -------------------------------------------------------------------------
    // Blocker #3 [P1]: Roll back ReceiptLedger on failed re-pairing handshake
    // -------------------------------------------------------------------------

    @Test
    fun failedSameDesktopRepairRollsBackReceiptLedgerWithoutStrandingPreExistingClips() {
        val prefs = InMemorySharedPreferences()
        val deviceId = "33333333-3333-4333-8333-333333333333"
        val ledger = ReceiptLedger(
            prefs = prefs,
            deviceIdProvider = { deviceId },
            allowsSourceCheck = { true },
            allowsBinaryCheck = { true },
            warmControls = {},
            onProcessedSupersede = { _, _ -> },
        )

        fun buildManifest(localId: String, seq: Long, streamId: String): Pair<memoweave.syncwire.SourceManifest, String> {
            val audio = "opus-clip-$localId".toByteArray(Charsets.UTF_8)
            val cached = CachedAudio(
                id = localId,
                deviceId = deviceId,
                streamId = streamId,
                sequence = seq,
                bootId = "boot-1",
                captureStartUtc = "2026-12-24T08:00:00Z",
                originalTimezone = "UTC",
                captureStartElapsedMs = 10_000L,
                inputStart = 0L,
                inputEnd = 16_000L,
                coreStart = 0L,
                coreEnd = 16_000L,
                vadSha256 = "0".repeat(64),
                audioSha256 = PinnedChannel.fingerprint(audio),
                audioBytes = audio.size,
                quality = "normal",
                captureControl = ControlVersion(Epochs(1, 1), 1),
            )
            val manifest = ManifestCodec.build(cached, audio)
            return manifest to ManifestCodec.hash(manifest)
        }

        // 1. Seed steady-state pairing with desk-A: one already-processed clip + one pending local clip
        ledger.bindPrimary(
            primary = "desk-A",
            previousPairedPrimary = null,
            presentClips = { emptyList() },
            previousHostFingerprint = null,
            newHostFingerprint = "fp-desk-a",
            approvedPairing = true,
        )
        val (manifestSynced, hashSynced) = buildManifest("clip-synced", 1L, "stream-a1")
        val (manifestPending, hashPending) = buildManifest("clip-local-pending", 2L, "stream-a2")
        ledger.bind(manifestSynced.source, hashSynced, manifest = manifestSynced, localId = "clip-synced")
        ledger.apply(SourceReceipt(hashSynced, ReceiptKind.StoredOnPrimary("rcpt-a1"), manifestSynced.source))
        ledger.apply(SourceReceipt(hashSynced, ReceiptKind.ProcessedAtMemorySeq(42L, "rcpt-a1"), manifestSynced.source))
        ledger.bind(manifestPending.source, hashPending, manifest = manifestPending, localId = "clip-local-pending")

        assertTrue("Pre-pair: no clips should be foreign", ledger.foreignLocalIds().isEmpty())
        assertTrue("Pre-pair: pending local clip must be eligible for upload", ledger.pending())
        assertEquals("rcpt-a1", ledger.current(manifestSynced.source)?.storageReceipt)
        assertEquals(42L, ledger.current(manifestSynced.source)?.processedSeq)

        val prevHost = PairedHost("192.168.10.10:37277", "cert-a", "fp-desk-a", "desk-A")
        val prevControls = LocalControls(
            paired = true,
            primaryDeviceId = "desk-A",
            version = ControlVersion(Epochs(1, 1), 3),
            snapshotHash = "hash-a3",
            desired = DesiredState.ACTIVE,
            bootId = "boot-1",
            activeUntilElapsedMs = 999_999L,
        )
        var savedHost: PairedHost? = prevHost
        var currentControls = prevControls
        var onBindRan = false

        // 2. Capture ReceiptLedger snapshot BEFORE same-desktop re-pair (desk-A -> desk-A) runs onBindPrimary
        val ledgerSnapshot = ledger.snapshot()

        try {
            NativeSyncClient.runApprovedPairingTransaction(
                previousHost = prevHost,
                onBindPrimaryOccurred = { onBindRan },
                resolvedNewPrimary = { "desk-A" },
                restoreHost = { savedHost = it },
                restoreControls = {
                    currentControls = PhoneControls.transitionRestoreAfterFailedPairing(currentControls, prevControls)
                },
                restoreLedger = { ledger.restore(ledgerSnapshot) },
                clearSpeakerClaimsOnHostSwitch = {},
            ) {
                onBindRan = true
                currentControls = PhoneControls.transitionPrimaryBinding(
                    previous = currentControls,
                    primary = "desk-A",
                    previousPairedPrimary = "desk-A",
                    approvedPairing = true,
                ).state
                // onBindPrimary quarantines present clips under "desk-A:prev-gen" and wipes receipts!
                ledger.bindPrimary(
                    primary = "desk-A",
                    previousPairedPrimary = "desk-A",
                    presentClips = { listOf("clip-synced", "clip-local-pending") },
                    previousHostFingerprint = "fp-desk-a",
                    newHostFingerprint = "fp-desk-a",
                    approvedPairing = true,
                )
                savedHost = prevHost.copy(endpoint = "192.168.10.99:37277")

                // Sanity check: mid-handshake, local clips WERE quarantined & receipts wiped before rollback
                assertEquals(setOf("clip-synced", "clip-local-pending"), ledger.foreignLocalIds())
                assertNull(ledger.current(manifestSynced.source)?.storageReceipt)
                assertNull(ledger.current(manifestSynced.source)?.processedSeq)
                assertFalse("Mid-handshake clip is quarantined", ledger.pending())

                throw IOException("ControlSnapshot never arrived after Hello")
            }
            fail("Expected IOException to propagate")
        } catch (_: IOException) {
            // expected
        }

        // 3. Rollback MUST restore PRIMARY, CLIP_ORIGINS, and all receipt rows atomically!
        assertEquals(prevHost, savedHost)
        assertEquals("hash-a3", currentControls.snapshotHash)
        assertEquals(setOf("desk-A"), prefs.getStringSet("primary-device", null))
        assertNull("Pre-existing empty CLIP_ORIGINS must be restored cleanly", prefs.getStringSet("clip-origins", null))
        assertTrue(
            "foreignLocalIds() MUST NOT permanently strand pre-existing local clips after failed desk-A -> desk-A re-pair!",
            ledger.foreignLocalIds().isEmpty(),
        )
        assertEquals("rcpt-a1", ledger.current(manifestSynced.source)?.storageReceipt)
        assertEquals(42L, ledger.current(manifestSynced.source)?.processedSeq)
        assertEquals("clip-local-pending", ledger.current(manifestPending.source)?.localId)
        assertTrue("Pre-existing local pending clip must remain uploadable after rollback", ledger.pending())

        // 4. Also verify CLIP_ORIGINS preservation when a genuine pre-existing foreign clip already existed
        prefs.edit().putStringSet("clip-origins", setOf("clip-from-old-pc:desk-OLD")).commit()
        assertEquals(setOf("clip-from-old-pc"), ledger.foreignLocalIds())
        val snapshotWithLegacyForeign = ledger.snapshot()

        ledger.bindPrimary(
            primary = "desk-A",
            previousPairedPrimary = "desk-A",
            presentClips = { listOf("clip-from-old-pc", "clip-local-pending") },
            previousHostFingerprint = "fp-desk-a",
            newHostFingerprint = "fp-desk-a",
            approvedPairing = true,
        )
        assertEquals(setOf("clip-from-old-pc", "clip-local-pending"), ledger.foreignLocalIds())

        ledger.restore(snapshotWithLegacyForeign)
        assertEquals(
            "Restore must keep genuine older foreign clip while un-stranding active desk-A clip",
            setOf("clip-from-old-pc"),
            ledger.foreignLocalIds(),
        )
        assertEquals("rcpt-a1", ledger.current(manifestSynced.source)?.storageReceipt)
        assertTrue(ledger.pending())
    }
}
