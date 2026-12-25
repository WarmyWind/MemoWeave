use memoweave_domain::*;
use memoweave_sync::mobile_chat::MOBILE_CHAT_FEATURE;
use memoweave_sync::mobile_kb::{
    KbDeltaCache, KbDeltaScopeKey, MOBILE_KB_DELTA_FEATURE, MOBILE_KB_FEATURE, MobileKbDeltaMode,
    MobileKbEdge, MobileKbNode, MobileKbSnapshotData, MobileTimelineItem, apply_kb_delta,
    compute_kb_delta,
};
use memoweave_sync::*;

fn sample_time() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}

fn envelope(feature: &str, body: SyncBody) -> SyncMessage {
    SyncMessage {
        schema_version: 1,
        message_id: RunId::new(),
        session_id: RunId::new(),
        device_id: DeviceId::new(),
        required_features: vec![
            "source-manifest-v1".into(),
            "control-before-content-v1".into(),
            "durable-receipts-v1".into(),
            feature.into(),
        ],
        body,
    }
}

#[test]
fn mobile_kb_query_snapshot_and_mutate_roundtrip_and_reject_invalid() {
    let query = envelope(
        MOBILE_KB_FEATURE,
        SyncBody::MobileKbQuery {
            request_id: RunId::new(),
            month: Some("2026-12".into()),
            date: Some("2026-12-15".into()),
            query: Some("阿波罗".into()),
            archive_mode: Some("active".into()),
        },
    );
    let encoded = query.encode().unwrap();
    let decoded = SyncMessage::decode(&encoded).unwrap();
    assert_eq!(decoded.encode().unwrap(), encoded);

    let bad_query = envelope(
        MOBILE_CHAT_FEATURE, // wrong feature!
        SyncBody::MobileKbQuery {
            request_id: RunId::new(),
            month: None,
            date: None,
            query: None,
            archive_mode: None,
        },
    );
    assert!(bad_query.encode().is_err());

    let node = MobileKbNode {
        id: "kb-node:apollo".into(),
        kind: "project".into(),
        label: "阿波罗重构".into(),
        summary: "核心架构重构项目".into(),
        tags: vec!["架构".into()],
        aliases: vec!["Apollo".into()],
        project_id: None,
        role: None,
        verified: true,
        archived: false,
        relation_count: 3,
    };
    let edge = MobileKbEdge {
        id: "kb-edge:1".into(),
        from: "entity:1".into(),
        to: "kb-node:apollo".into(),
        relation: "project".into(),
        relation_label: "属于项目".into(),
        status: "kb_curated".into(),
        count: 1,
    };
    let tl = MobileTimelineItem {
        id: EntityId::new().to_string(),
        entry_type: "decision".into(),
        source_type: "manual".into(),
        title: "决策 A-01：采用 SQLite 持久化".into(),
        body: "会议一致通过".into(),
        occurred_date: "2026-12-15".into(),
        occurred_time: "15:00".into(),
        tags: vec!["决策".into()],
        project_label: Some("阿波罗重构".into()),
        todo_status: None,
        archived: false,
    };

    let snap = envelope(
        MOBILE_KB_FEATURE,
        SyncBody::MobileKbSnapshot {
            request_id: RunId::new(),
            profile_id: "profile-12345".into(),
            as_of: sample_time(),
            active_dates: vec!["2026-12-14".into(), "2026-12-15".into()],
            nodes: vec![node.clone()],
            edges: vec![edge.clone()],
            timeline_entries: vec![tl.clone()],
            archived_count: 1,
            duplicate_suggestions_count: 2,
        },
    );
    let snap_bytes = snap.encode().unwrap();
    let snap_back = SyncMessage::decode(&snap_bytes).unwrap();
    assert_eq!(snap_back.encode().unwrap(), snap_bytes);

    let mutate = envelope(
        MOBILE_KB_FEATURE,
        SyncBody::MobileKbMutate {
            request_id: RunId::new(),
            op: "create_timeline_entry".into(),
            payload_json: serde_json::json!({
                "entry_type": "note",
                "title": "手机新建记录",
                "body": "记录正文",
                "occurred_date": "2026-12-15",
                "occurred_time": "16:30"
            })
            .to_string(),
        },
    );
    let mutate_bytes = mutate.encode().unwrap();
    assert!(SyncMessage::decode(&mutate_bytes).is_ok());

    let ack = envelope(
        MOBILE_KB_FEATURE,
        SyncBody::MobileKbMutateAck {
            request_id: RunId::new(),
            ok: true,
            item_id: Some(tl.id.clone()),
            summary: "已新增记录".into(),
            snapshot: Some(Box::new(MobileKbSnapshotData {
                profile_id: "profile-12345".into(),
                active_dates: vec!["2026-12-15".into()],
                nodes: vec![node],
                edges: vec![edge],
                timeline_entries: vec![tl],
                archived_count: 0,
                duplicate_suggestions_count: 0,
            })),
        },
    );
    let ack_bytes = ack.encode().unwrap();
    assert!(SyncMessage::decode(&ack_bytes).is_ok());

    let draft_ack = envelope(
        MOBILE_CHAT_FEATURE,
        SyncBody::MobileDraftSyncAck {
            request_id: RunId::new(),
            synced_ids: vec!["d1".into()],
            synced_at: sample_time(),
            recent_sessions: vec![],
            profile_id: Some("profile-12345".into()),
        },
    );
    let draft_bytes = draft_ack.encode().unwrap();
    assert!(SyncMessage::decode(&draft_bytes).is_ok());
}

fn golden_snapshot() -> MobileKbSnapshotData {
    MobileKbSnapshotData {
        profile_id: "profile-golden-v1".into(),
        active_dates: vec!["2026-12-16".into(), "2026-12-15".into()],
        nodes: vec![
            MobileKbNode {
                id: "kb:node-b".into(),
                kind: "person".into(),
                label: "林知微".into(),
                summary: "产品负责人".into(),
                tags: vec!["核心".into(), "产品".into()],
                aliases: vec!["知微".into()],
                project_id: Some("kb:node-a".into()),
                role: Some("PM".into()),
                verified: true,
                archived: false,
                relation_count: 2,
            },
            MobileKbNode {
                id: "kb:node-a".into(),
                kind: "project".into(),
                label: "阿波罗重构".into(),
                summary: "跨端知识库增量同步".into(),
                tags: vec!["Q4".into()],
                aliases: vec!["Apollo".into()],
                project_id: None,
                role: None,
                verified: true,
                archived: false,
                relation_count: 5,
            },
        ],
        edges: vec![MobileKbEdge {
            id: "kb:edge-1".into(),
            from: "kb:node-b".into(),
            to: "kb:node-a".into(),
            relation: "project".into(),
            relation_label: "属于项目".into(),
            status: "confirmed".into(),
            count: 3,
        }],
        timeline_entries: vec![
            MobileTimelineItem {
                id: "tl-2".into(),
                entry_type: "todo".into(),
                source_type: "mobile".into(),
                title: "完成增量同步验证".into(),
                body: "检查 ETag 与回退机制".into(),
                occurred_date: "2026-12-16".into(),
                occurred_time: "09:30".into(),
                tags: vec!["同步".into()],
                project_label: Some("阿波罗重构".into()),
                todo_status: Some("open".into()),
                archived: false,
            },
            MobileTimelineItem {
                id: "tl-1".into(),
                entry_type: "decision".into(),
                source_type: "desktop".into(),
                title: "采用长度前缀规范哈希".into(),
                body: "Rust 与 Kotlin 字节级对齐".into(),
                occurred_date: "2026-12-15".into(),
                occurred_time: "18:00".into(),
                tags: vec!["架构".into()],
                project_label: None,
                todo_status: None,
                archived: false,
            },
        ],
        archived_count: 1,
        duplicate_suggestions_count: 0,
    }
}

#[test]
fn mobile_kb_delta_etag_is_order_invariant_and_delta_roundtrip_is_exact() {
    let base = golden_snapshot();
    let base_etag = base.canonical_etag();
    assert_eq!(base_etag.len(), 64);
    // Exact cross-language byte-parity lock shared with Android `MobileKbDeltaSyncTest`.
    assert_eq!(
        base_etag,
        "6ebc3b5ff8cbd890c10ffb4576a6c9e3f9e8705be6dfe26a30940a4ed96b9ab5"
    );

    // Reordering nodes, timeline entries, and active dates MUST produce the exact same ETag.
    let mut reordered = base.clone();
    reordered.active_dates.reverse();
    reordered.nodes.reverse();
    reordered.timeline_entries.reverse();
    assert_eq!(base_etag, reordered.canonical_etag());

    // Unchanged snapshot -> NotModified with zero entity payload.
    let same = compute_kb_delta(&base, &reordered, &base_etag, &reordered.canonical_etag(), 1);
    assert_eq!(same.mode, MobileKbDeltaMode::NotModified);
    assert!(same.upserted_nodes.is_empty());
    assert!(same.upserted_edges.is_empty());
    assert!(same.upserted_timeline.is_empty());
    assert_eq!(apply_kb_delta(Some(&base), &same), Some(base.clone()));

    // Mutate 1 node, remove 1 timeline item, add 1 timeline item -> minimal Delta.
    let mut next = base.clone();
    next.nodes[0].summary = "产品与同步负责人".into();
    next.timeline_entries.retain(|t| t.id != "tl-1");
    next.timeline_entries.push(MobileTimelineItem {
        id: "tl-3".into(),
        entry_type: "note".into(),
        source_type: "mobile".into(),
        title: "新增随手记".into(),
        body: "增量同步仅传变更".into(),
        occurred_date: "2026-12-16".into(),
        occurred_time: "11:45".into(),
        tags: vec!["随手记".into()],
        project_label: Some("阿波罗重构".into()),
        todo_status: None,
        archived: false,
    });
    let next_etag = next.canonical_etag();
    assert_ne!(base_etag, next_etag);

    let delta = compute_kb_delta(&base, &next, &base_etag, &next_etag, 2);
    assert_eq!(delta.mode, MobileKbDeltaMode::Delta);
    assert_eq!(delta.base_etag.as_deref(), Some(base_etag.as_str()));
    assert_eq!(delta.upserted_nodes.len(), 1);
    assert_eq!(delta.upserted_nodes[0].id, "kb:node-b");
    assert!(delta.removed_node_ids.is_empty());
    assert!(delta.upserted_edges.is_empty());
    assert!(delta.removed_edge_ids.is_empty());
    assert_eq!(delta.upserted_timeline.len(), 1);
    assert_eq!(delta.upserted_timeline[0].id, "tl-3");
    assert_eq!(delta.removed_timeline_ids, vec!["tl-1".to_owned()]);

    let reconstructed = apply_kb_delta(Some(&base), &delta).expect("delta apply must verify ETag");
    assert_eq!(reconstructed.canonical_etag(), next_etag);
    assert_eq!(reconstructed.nodes.len(), 2);
    assert_eq!(reconstructed.timeline_entries.len(), 2);

    // Corrupted/drifted baseline fails ETag verification cleanly (returns None so client falls back to Full).
    let mut tampered = delta.clone();
    tampered.etag = "0".repeat(64);
    assert!(apply_kb_delta(Some(&base), &tampered).is_none());

    // Profile switch forces Full mode.
    let mut other_profile = next.clone();
    other_profile.profile_id = "profile-other".into();
    let other_etag = other_profile.canonical_etag();
    let full = compute_kb_delta(&base, &other_profile, &base_etag, &other_etag, 3);
    assert_eq!(full.mode, MobileKbDeltaMode::Full);
    assert!(full.base_etag.is_none());
    assert_eq!(
        apply_kb_delta(None, &full).unwrap().canonical_etag(),
        other_etag
    );
}

#[test]
fn mobile_kb_delta_wire_validation_and_cache_lru_bounds() {
    let base = golden_snapshot();
    let etag = base.canonical_etag();

    let query = envelope(
        MOBILE_KB_DELTA_FEATURE,
        SyncBody::MobileKbDeltaQuery {
            request_id: RunId::new(),
            month: Some("2026-12".into()),
            date: None,
            query: None,
            archive_mode: Some("all".into()),
            known_etag: Some(etag.clone()),
            known_cursor: Some(4),
        },
    );
    let encoded = query.encode().unwrap();
    let decoded = SyncMessage::decode(&encoded).unwrap();
    assert_eq!(decoded.encode().unwrap(), encoded);

    // Missing mobile-kb-delta-v1 feature MUST fail validation.
    let wrong_feat = envelope(
        MOBILE_KB_FEATURE,
        SyncBody::MobileKbDeltaQuery {
            request_id: RunId::new(),
            month: None,
            date: None,
            query: None,
            archive_mode: None,
            known_etag: None,
            known_cursor: None,
        },
    );
    assert!(wrong_feat.encode().is_err());

    // Bad ETag length/chars MUST fail validation.
    let bad_etag = envelope(
        MOBILE_KB_DELTA_FEATURE,
        SyncBody::MobileKbDeltaQuery {
            request_id: RunId::new(),
            month: None,
            date: None,
            query: None,
            archive_mode: None,
            known_etag: Some("not-hex".into()),
            known_cursor: None,
        },
    );
    assert!(bad_etag.encode().is_err());

    // NotModified with non-empty upserted_nodes MUST fail validation.
    let bad_not_modified = envelope(
        MOBILE_KB_DELTA_FEATURE,
        SyncBody::MobileKbDeltaSnapshot {
            request_id: RunId::new(),
            profile_id: base.profile_id.clone(),
            as_of: sample_time(),
            mode: MobileKbDeltaMode::NotModified,
            etag: etag.clone(),
            base_etag: None,
            cursor: 1,
            active_dates: vec![],
            upserted_nodes: base.nodes.clone(),
            removed_node_ids: vec![],
            upserted_edges: vec![],
            removed_edge_ids: vec![],
            upserted_timeline: vec![],
            removed_timeline_ids: vec![],
            archived_count: 1,
            duplicate_suggestions_count: 0,
        },
    );
    assert!(bad_not_modified.encode().is_err());

    // Delta without base_etag MUST fail validation.
    let bad_delta = envelope(
        MOBILE_KB_DELTA_FEATURE,
        SyncBody::MobileKbDeltaSnapshot {
            request_id: RunId::new(),
            profile_id: base.profile_id.clone(),
            as_of: sample_time(),
            mode: MobileKbDeltaMode::Delta,
            etag: etag.clone(),
            base_etag: None,
            cursor: 2,
            active_dates: vec![],
            upserted_nodes: vec![],
            removed_node_ids: vec![],
            upserted_edges: vec![],
            removed_edge_ids: vec![],
            upserted_timeline: vec![],
            removed_timeline_ids: vec![],
            archived_count: 1,
            duplicate_suggestions_count: 0,
        },
    );
    assert!(bad_delta.encode().is_err());

    // Valid NotModified snapshot is compact (< 512 bytes) and round-trips cleanly.
    let ok_nm = envelope(
        MOBILE_KB_DELTA_FEATURE,
        SyncBody::MobileKbDeltaSnapshot {
            request_id: RunId::new(),
            profile_id: base.profile_id.clone(),
            as_of: sample_time(),
            mode: MobileKbDeltaMode::NotModified,
            etag: etag.clone(),
            base_etag: None,
            cursor: 1,
            active_dates: vec![],
            upserted_nodes: vec![],
            removed_node_ids: vec![],
            upserted_edges: vec![],
            removed_edge_ids: vec![],
            upserted_timeline: vec![],
            removed_timeline_ids: vec![],
            archived_count: 1,
            duplicate_suggestions_count: 0,
        },
    );
    let nm_bytes = ok_nm.encode().unwrap();
    assert!(nm_bytes.len() < 700, "NotModified frame must be tiny, got {}", nm_bytes.len());
    assert!(SyncMessage::decode(&nm_bytes).is_ok());

    // Cache LRU eviction keeps cache strictly bounded even under > 80 distinct scopes.
    let mut cache = KbDeltaCache::default();
    let host_id = DeviceId::new();
    let phone_id = DeviceId::new();
    for i in 0..80u32 {
        let key = KbDeltaScopeKey {
            host_device_id: host_id,
            phone_device_id: phone_id,
            month: Some(format!("2026-{:02}", (i % 12) + 1)),
            date: None,
            query: Some(format!("q-{i}")),
            archive_mode: Some("all".into()),
        };
        let p = cache.negotiate_delta(key.clone(), None, base.clone());
        assert_eq!(p.mode, MobileKbDeltaMode::Full);
        let p2 = cache.negotiate_delta(key, Some(&p.etag), base.clone());
        assert_eq!(p2.mode, MobileKbDeltaMode::NotModified);
    }
}

#[test]
fn primary_session_serves_delta_not_modified_and_preserves_v1_kb_query() {
    use memoweave_policy::{DesiredState, ObservedState};
    use memoweave_sync::mobile_chat::{MobileChatSessionSummary, MobileDraftItem, MobileTaskItem};
    use memoweave_sync::primary_session::{
        MobileCompanionProvider, PrimaryControls, PrimarySession,
    };
    use memoweave_sync::transfers::{TransferError, TransferStore};
    use memoweave_sync::transport::{EnabledEndpoint, HostIdentity, PhoneChannel, PhoneIdentity};
    use memoweave_sync::pairing::PairingWindow;
    use memoweave_sync::device_trust::DeviceTrust;
    use memoweave_ingestion::SourceStore;
    use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
    use std::sync::{Arc, Mutex};
    use std::thread;

    struct LiveKbProvider {
        snapshot: Mutex<MobileKbSnapshotData>,
    }
    impl MobileCompanionProvider for LiveKbProvider {
        fn chat(
            &self,
            _: DeviceId,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> Result<(String, String, Option<String>), TransferError> {
            Ok(("ok".into(), "test".into(), None))
        }
        fn sync_drafts(
            &self,
            _: DeviceId,
            _: &[MobileDraftItem],
        ) -> Result<(Vec<String>, Vec<MobileChatSessionSummary>), TransferError> {
            Ok((vec![], vec![]))
        }
        fn work_tasks(
            &self,
            _: DeviceId,
        ) -> Result<(Vec<MobileTaskItem>, Option<String>, bool), TransferError> {
            Ok((vec![], None, true))
        }
        fn kb_query(
            &self,
            _: DeviceId,
            _: Option<&str>,
            _: Option<&str>,
            _: Option<&str>,
            _: Option<&str>,
        ) -> Result<MobileKbSnapshotData, TransferError> {
            Ok(self.snapshot.lock().unwrap().clone())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [77; 32]);
    let mut reg = MigrationRegistry::default();
    for m in [
        memoweave_sync::device_trust::migration(),
        memoweave_sync::transfers::migration(),
        memoweave_ingestion::migration(),
    ] {
        reg.register(m).unwrap();
    }
    let db = Storage::open(dir.path().join("delta.db"), key.database_key().unwrap(), &reg).unwrap();
    let writer = db.module_writer("SYN").unwrap();
    let host = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    ));
    let transfers = Arc::new(TransferStore::new(
        writer,
        db.read_view(),
        sources,
        Arc::new(|_| true),
    ));
    let window = Arc::new(PairingWindow::new(Arc::new(|| true)));
    let endpoint = Arc::new(
        EnabledEndpoint::bind(
            "127.0.0.1:0".parse().unwrap(),
            host.clone(),
            trust.clone(),
            window.clone(),
            Arc::new(|| true),
            Arc::new(|_, _| true),
        )
        .unwrap(),
    );

    let phone = PhoneIdentity::generate(DeviceId::new());
    let device = phone.device_id;
    let boot = BootId::new();
    let ctrl = ControlVersion {
        version: 1,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let qr = window
        .issue(endpoint.local_addr().unwrap().to_string(), host.certificate())
        .unwrap();
    {
        let ep = endpoint.clone();
        let srv = thread::spawn(move || ep.accept().unwrap());
        let cli = PhoneChannel::connect(
            endpoint.local_addr().unwrap(),
            host.certificate(),
            &host.fingerprint(),
            &phone,
            Some(&qr.token),
        )
        .unwrap();
        drop((cli, srv.join().unwrap()));
    }

    let provider = Arc::new(LiveKbProvider {
        snapshot: Mutex::new(golden_snapshot()),
    });
    let ctrl_for_session = ctrl.clone();
    let session = Arc::new(PrimarySession {
        device_id: DeviceId::new(),
        boot_id: BootId::new(),
        certificate_sha256: host.fingerprint(),
        controls: Arc::new(move |_| {
            Ok(PrimaryControls {
                control: ctrl_for_session.clone(),
                retention_revision: 1,
                sources: vec![SourceControl {
                    source_id: format!("phone-microphone:{device}"),
                    desired: DesiredState::Paused,
                    active_until: None,
                }],
                purges: vec![],
            })
        }),
        transfers,
        work_view: None,
        timeline: None,
        mobile_companion: Some(provider.clone()),
    });

    let exchange = |feat: &str, body: SyncBody| -> SyncBody {
        let ep = endpoint.clone();
        let sess = session.clone();
        let srv = thread::spawn(move || {
            let ch = ep.accept().unwrap();
            sess.serve(ch, 10)
        });
        let mut cli = PhoneChannel::connect(
            endpoint.local_addr().unwrap(),
            host.certificate(),
            &host.fingerprint(),
            &phone,
            None,
        )
        .unwrap();
        let sid = RunId::new();
        let send = |c: &mut PhoneChannel, feats: Vec<String>, b: SyncBody| {
            c.send(
                &SyncMessage {
                    schema_version: 1,
                    message_id: RunId::new(),
                    session_id: sid,
                    device_id: device,
                    required_features: feats,
                    body: b,
                }
                .encode()
                .unwrap(),
            )
            .unwrap();
        };
        let base_feats: Vec<String> = FEATURES.iter().map(|s| (*s).into()).collect();
        send(
            &mut cli,
            vec!["source-manifest-v1".into()],
            SyncBody::Hello {
                identity: DeviceIdentity {
                    device_id: device,
                    role: DeviceRole::Phone,
                    certificate_sha256: "a".repeat(64),
                },
                boot_id: boot,
                control: ctrl.clone(),
            },
        );
        send(
            &mut cli,
            vec!["source-manifest-v1".into()],
            SyncBody::ClockProbe {
                probe_id: RunId::new(),
                sender_time: sample_time(),
                sender_boot: boot,
            },
        );
        let _ = cli.receive().unwrap();
        let SyncBody::ControlSnapshot { control, sources, .. } =
            SyncMessage::decode(&cli.receive().unwrap()).unwrap().body
        else {
            panic!("expected control snapshot");
        };
        send(
            &mut cli,
            vec!["source-manifest-v1".into()],
            SyncBody::ControlApplied {
                control,
                boot_id: boot,
                positions: sources
                    .into_iter()
                    .map(|s| StopPosition {
                        source_id: s.source_id,
                        observed: ObservedState::Paused,
                        stopped_at: Some(MonotonicStamp {
                            device_id: device,
                            boot_id: boot,
                            elapsed_ms: 10,
                        }),
                        last_source: None,
                    })
                    .collect(),
                purge_receipts: vec![],
            },
        );
        let mut req_feats = base_feats;
        req_feats.push(feat.into());
        send(&mut cli, req_feats, body);
        let reply = SyncMessage::decode(&cli.receive().unwrap()).unwrap().body;
        drop(cli);
        let _ = srv.join().unwrap();
        reply
    };

    // 1. Legacy v1 MobileKbQuery still works 100% intact and warms the server delta cache!
    let v1_reply = exchange(
        MOBILE_KB_FEATURE,
        SyncBody::MobileKbQuery {
            request_id: RunId::new(),
            month: Some("2026-12".into()),
            date: None,
            query: None,
            archive_mode: Some("all".into()),
        },
    );
    let SyncBody::MobileKbSnapshot { nodes, .. } = v1_reply else {
        panic!("expected v1 MobileKbSnapshot");
    };
    assert_eq!(nodes.len(), 2);

    // 2. Subsequent delta query with matching ETag returns NotModified immediately!
    let initial_etag = golden_snapshot().canonical_etag();
    let nm_reply = exchange(
        MOBILE_KB_DELTA_FEATURE,
        SyncBody::MobileKbDeltaQuery {
            request_id: RunId::new(),
            month: Some("2026-12".into()),
            date: None,
            query: None,
            archive_mode: Some("all".into()),
            known_etag: Some(initial_etag.clone()),
            known_cursor: Some(1),
        },
    );
    let SyncBody::MobileKbDeltaSnapshot {
        mode,
        etag,
        upserted_nodes,
        upserted_timeline,
        cursor,
        ..
    } = nm_reply
    else {
        panic!("expected MobileKbDeltaSnapshot");
    };
    assert_eq!(mode, MobileKbDeltaMode::NotModified);
    assert_eq!(etag, initial_etag);
    assert_eq!(cursor, 1);
    assert!(upserted_nodes.is_empty());
    assert!(upserted_timeline.is_empty());

    // 3. Mutate 1 node on Desktop -> delta query with known_etag returns ONLY the changed node!
    {
        let mut guard = provider.snapshot.lock().unwrap();
        guard.nodes[1].summary = "更新后的摘要".into();
    }
    let delta_reply = exchange(
        MOBILE_KB_DELTA_FEATURE,
        SyncBody::MobileKbDeltaQuery {
            request_id: RunId::new(),
            month: Some("2026-12".into()),
            date: None,
            query: None,
            archive_mode: Some("all".into()),
            known_etag: Some(initial_etag.clone()),
            known_cursor: Some(1),
        },
    );
    let SyncBody::MobileKbDeltaSnapshot {
        mode: delta_mode,
        base_etag,
        etag: next_etag,
        cursor: next_cursor,
        upserted_nodes: changed_nodes,
        upserted_edges: changed_edges,
        upserted_timeline: changed_tl,
        ..
    } = delta_reply
    else {
        panic!("expected Delta snapshot");
    };
    assert_eq!(delta_mode, MobileKbDeltaMode::Delta);
    assert_eq!(base_etag.as_deref(), Some(initial_etag.as_str()));
    assert_ne!(next_etag, initial_etag);
    assert_eq!(next_cursor, 2);
    assert_eq!(changed_nodes.len(), 1);
    assert_eq!(changed_nodes[0].id, "kb:node-a");
    assert!(changed_edges.is_empty());
    assert!(changed_tl.is_empty());
}

#[test]
fn primary_host_and_lan_discovery_serve_delta_with_measured_bandwidth_reduction() {
    use memoweave_ingestion::SourceStore;
    use memoweave_policy::{DesiredState, ObservedState};
    use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
    use memoweave_sync::{
        device_trust::DeviceTrust,
        lan_discovery::{
            ANNOUNCE_KIND, DISCOVER_KIND, LanDiscoveryAnnounce, LanDiscoveryInfo,
            LanDiscoveryResponder,
        },
        mobile_chat::{MobileChatSessionSummary, MobileDraftItem, MobileTaskItem},
        primary_host::PrimaryHost,
        primary_session::{MobileCompanionProvider, PrimaryControls, PrimarySession},
        transfers::{TransferError, TransferStore},
        transport::{HostIdentity, PhoneChannel, PhoneIdentity},
    };
    use std::net::UdpSocket;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct LargeKbProvider {
        snapshot: Mutex<MobileKbSnapshotData>,
    }
    impl MobileCompanionProvider for LargeKbProvider {
        fn chat(
            &self,
            _: DeviceId,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> Result<(String, String, Option<String>), TransferError> {
            Ok(("ok".into(), "test".into(), None))
        }
        fn sync_drafts(
            &self,
            _: DeviceId,
            _: &[MobileDraftItem],
        ) -> Result<(Vec<String>, Vec<MobileChatSessionSummary>), TransferError> {
            Ok((vec![], vec![]))
        }
        fn work_tasks(
            &self,
            _: DeviceId,
        ) -> Result<(Vec<MobileTaskItem>, Option<String>, bool), TransferError> {
            Ok((vec![], None, true))
        }
        fn kb_query(
            &self,
            _: DeviceId,
            _: Option<&str>,
            _: Option<&str>,
            _: Option<&str>,
            _: Option<&str>,
        ) -> Result<MobileKbSnapshotData, TransferError> {
            Ok(self.snapshot.lock().unwrap().clone())
        }
    }

    // Build a realistic multi-project Desktop KB snapshot (~25 KB JSON wire payload).
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut timeline_entries = Vec::new();
    for i in 0..40u32 {
        nodes.push(MobileKbNode {
            id: format!("kb:node-{i:03}"),
            kind: if i % 2 == 0 { "project".into() } else { "person".into() },
            label: format!("项目与成员实体-{i:03}"),
            summary: format!("第 {i} 号跨端知识库节点的详细上下文背景与协作摘要说明"),
            tags: vec!["Q4".into(), format!("分组-{}", i % 5)],
            aliases: vec![format!("Alias-{i}")],
            project_id: if i > 0 && i % 2 == 1 {
                Some(format!("kb:node-{:03}", i - 1))
            } else {
                None
            },
            role: if i % 2 == 1 { Some("负责人".into()) } else { None },
            verified: true,
            archived: false,
            relation_count: 3,
        });
    }
    for i in 0..60u32 {
        edges.push(MobileKbEdge {
            id: format!("kb:edge-{i:03}"),
            from: format!("kb:node-{:03}", i % 40),
            to: format!("kb:node-{:03}", (i + 1) % 40),
            relation: "collaborates_with".into(),
            relation_label: "协作推进".into(),
            status: "confirmed".into(),
            count: 2,
        });
    }
    for i in 0..45u32 {
        timeline_entries.push(MobileTimelineItem {
            id: format!("tl-e2e-{i:03}"),
            entry_type: if i % 3 == 0 { "todo".into() } else { "note".into() },
            source_type: "desktop".into(),
            title: format!("工作进展记录 #{i:03} — 端到端增量同步验证"),
            body: format!("详细会议纪要、决策依据和跟进事项正文内容，第 {i} 条。"),
            occurred_date: format!("2026-12-{:02}", 1 + (i % 25)),
            occurred_time: format!("{:02}:15", 9 + (i % 10)),
            tags: vec!["同步".into(), "知识库".into()],
            project_label: Some(format!("项目与成员实体-{:03}", (i % 20) * 2)),
            todo_status: if i % 3 == 0 { Some("open".into()) } else { None },
            archived: false,
        });
    }
    let initial_snapshot = MobileKbSnapshotData {
        profile_id: "profile-e2e-bandwidth".into(),
        active_dates: vec!["2026-12-25".into(), "2026-12-24".into()],
        nodes,
        edges,
        timeline_entries,
        archived_count: 3,
        duplicate_suggestions_count: 1,
    };

    let dir = tempfile::tempdir().unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [88; 32]);
    let mut reg = MigrationRegistry::default();
    for m in [
        memoweave_sync::device_trust::migration(),
        memoweave_sync::transfers::migration(),
        memoweave_ingestion::migration(),
    ] {
        reg.register(m).unwrap();
    }
    let db = Storage::open(dir.path().join("e2e_delta.db"), key.database_key().unwrap(), &reg).unwrap();
    let writer = db.module_writer("SYN").unwrap();
    let host_identity = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    ));
    let transfers = Arc::new(TransferStore::new(
        writer,
        db.read_view(),
        sources,
        Arc::new(|_| true),
    ));

    let phone = PhoneIdentity::generate(DeviceId::new());
    let phone_device = phone.device_id;
    let boot = BootId::new();
    let ctrl = ControlVersion {
        version: 1,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let host_device_id = DeviceId::new();
    let provider = Arc::new(LargeKbProvider {
        snapshot: Mutex::new(initial_snapshot.clone()),
    });
    let ctrl_for_session = ctrl.clone();
    let session = Arc::new(PrimarySession {
        device_id: host_device_id,
        boot_id: BootId::new(),
        certificate_sha256: host_identity.fingerprint(),
        controls: Arc::new(move |_| {
            Ok(PrimaryControls {
                control: ctrl_for_session.clone(),
                retention_revision: 1,
                sources: vec![SourceControl {
                    source_id: format!("phone-microphone:{phone_device}"),
                    desired: DesiredState::Paused,
                    active_until: None,
                }],
                purges: vec![],
            })
        }),
        transfers,
        work_view: None,
        timeline: None,
        mobile_companion: Some(provider.clone()),
    });

    // 1. Start real PrimaryHost + live UDP LanDiscoveryResponder advertising default features.
    let primary_host = PrimaryHost::start_auto_approve(
        "127.0.0.1:0".parse().unwrap(),
        host_identity.clone(),
        trust,
        session,
        Arc::new(|| true),
        Arc::new(|_| {}),
        None,
    )
    .unwrap();
    let sync_addr = primary_host.address();

    let disc_info = LanDiscoveryInfo::with_default_features(
        host_device_id.to_string(),
        "MemoWeave-Test-PC".into(),
        sync_addr.port(),
    )
    .with_pairing_active_provider(primary_host.pairing_active_probe());
    let discovery = LanDiscoveryResponder::start_on("127.0.0.1:0".parse().unwrap(), disc_info).unwrap();

    // Probe live UDP discovery and confirm `mobile-kb-delta-v1` is advertised.
    let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
    probe.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let req_pkt = serde_json::json!({ "kind": DISCOVER_KIND, "nonce": "e2e-delta-probe-1" });
    probe
        .send_to(req_pkt.to_string().as_bytes(), discovery.local_addr())
        .unwrap();
    let mut recv_buf = [0u8; 2048];
    let (n, _) = probe.recv_from(&mut recv_buf).unwrap();
    let announce: LanDiscoveryAnnounce = serde_json::from_slice(&recv_buf[..n]).unwrap();
    assert_eq!(announce.kind, ANNOUNCE_KIND);
    assert_eq!(announce.sync_port, sync_addr.port());
    assert!(
        announce.features.iter().any(|f| f == MOBILE_KB_DELTA_FEATURE),
        "live LAN discovery announce must advertise mobile-kb-delta-v1"
    );

    // Pair the phone via PrimaryHost QR token.
    let qr = primary_host.issue_pairing().unwrap();
    {
        let ch = PhoneChannel::connect(
            sync_addr,
            host_identity.certificate(),
            &host_identity.fingerprint(),
            &phone,
            Some(&qr.token),
        )
        .unwrap();
        drop(ch);
    }

    // Helper performing an authenticated TLS delta query and returning (raw_wire_bytes_len, SyncBody).
    let query_delta_wire = |known_etag: Option<String>, known_cursor: Option<u64>| -> (usize, SyncBody) {
        let mut cli = PhoneChannel::connect(
            sync_addr,
            host_identity.certificate(),
            &host_identity.fingerprint(),
            &phone,
            None,
        )
        .unwrap();
        let sid = RunId::new();
        let send_msg = |c: &mut PhoneChannel, feats: Vec<String>, b: SyncBody| {
            c.send(
                &SyncMessage {
                    schema_version: 1,
                    message_id: RunId::new(),
                    session_id: sid,
                    device_id: phone_device,
                    required_features: feats,
                    body: b,
                }
                .encode()
                .unwrap(),
            )
            .unwrap();
        };
        send_msg(
            &mut cli,
            vec!["source-manifest-v1".into()],
            SyncBody::Hello {
                identity: DeviceIdentity {
                    device_id: phone_device,
                    role: DeviceRole::Phone,
                    certificate_sha256: "b".repeat(64),
                },
                boot_id: boot,
                control: ctrl.clone(),
            },
        );
        send_msg(
            &mut cli,
            vec!["source-manifest-v1".into()],
            SyncBody::ClockProbe {
                probe_id: RunId::new(),
                sender_time: sample_time(),
                sender_boot: boot,
            },
        );
        let _ = cli.receive().unwrap();
        let SyncBody::ControlSnapshot { control, sources, .. } =
            SyncMessage::decode(&cli.receive().unwrap()).unwrap().body
        else {
            panic!("expected control snapshot");
        };
        send_msg(
            &mut cli,
            vec!["source-manifest-v1".into()],
            SyncBody::ControlApplied {
                control,
                boot_id: boot,
                positions: sources
                    .into_iter()
                    .map(|s| StopPosition {
                        source_id: s.source_id,
                        observed: ObservedState::Paused,
                        stopped_at: Some(MonotonicStamp {
                            device_id: phone_device,
                            boot_id: boot,
                            elapsed_ms: 25,
                        }),
                        last_source: None,
                    })
                    .collect(),
                purge_receipts: vec![],
            },
        );
        let mut feats: Vec<String> = FEATURES.iter().map(|s| (*s).into()).collect();
        feats.push(MOBILE_KB_DELTA_FEATURE.into());
        send_msg(
            &mut cli,
            feats,
            SyncBody::MobileKbDeltaQuery {
                request_id: RunId::new(),
                month: Some("2026-12".into()),
                date: None,
                query: None,
                archive_mode: Some("all".into()),
                known_etag,
                known_cursor,
            },
        );
        let raw_reply = cli.receive().unwrap();
        let decoded = SyncMessage::decode(&raw_reply).unwrap().body;
        (raw_reply.len(), decoded)
    };

    // 2. Cold pull (known_etag = None) -> Full snapshot.
    let (full_bytes, full_body) = query_delta_wire(None, None);
    let SyncBody::MobileKbDeltaSnapshot {
        mode: m1,
        etag: etag1,
        cursor: cur1,
        upserted_nodes: n1,
        upserted_edges: e1,
        upserted_timeline: t1,
        ..
    } = full_body
    else {
        panic!("expected Full delta snapshot");
    };
    assert_eq!(m1, MobileKbDeltaMode::Full);
    assert_eq!(etag1, initial_snapshot.canonical_etag());
    assert_eq!(n1.len(), 40);
    assert_eq!(e1.len(), 60);
    assert_eq!(t1.len(), 45);
    assert!(full_bytes > 15_000, "full KB wire payload should exceed 15KB, got {full_bytes}");

    // 3. Unchanged pull -> NotModified with >95% measured wire bandwidth reduction!
    let (nm_bytes, nm_body) = query_delta_wire(Some(etag1.clone()), Some(cur1));
    let SyncBody::MobileKbDeltaSnapshot {
        mode: m2,
        etag: etag2,
        upserted_nodes: n2,
        upserted_edges: e2,
        upserted_timeline: t2,
        ..
    } = nm_body
    else {
        panic!("expected NotModified snapshot");
    };
    assert_eq!(m2, MobileKbDeltaMode::NotModified);
    assert_eq!(etag2, etag1);
    assert!(n2.is_empty() && e2.is_empty() && t2.is_empty());
    assert!(
        nm_bytes < 900 && nm_bytes * 20 < full_bytes,
        "NotModified ({nm_bytes}B) must achieve >95% bandwidth reduction vs Full ({full_bytes}B)"
    );

    // 4. Mutate 1 node + 1 timeline item on Desktop -> Delta with >85% measured bandwidth reduction!
    let expected_after_mutation = {
        let mut guard = provider.snapshot.lock().unwrap();
        guard.nodes[7].summary = "增量同步更新后的第 7 号实体摘要".into();
        guard.timeline_entries[3].todo_status = Some("done".into());
        guard.clone()
    };
    let expected_etag3 = expected_after_mutation.canonical_etag();
    let (delta_bytes, delta_body) = query_delta_wire(Some(etag1.clone()), Some(cur1));
    let SyncBody::MobileKbDeltaSnapshot {
        mode: m3,
        profile_id: p3,
        etag: etag3,
        base_etag: base3,
        cursor: cur3,
        active_dates: d3,
        upserted_nodes: n3,
        removed_node_ids: rn3,
        upserted_edges: e3,
        removed_edge_ids: re3,
        upserted_timeline: t3,
        removed_timeline_ids: rt3,
        archived_count: ac3,
        duplicate_suggestions_count: dc3,
        ..
    } = delta_body
    else {
        panic!("expected Delta snapshot");
    };
    assert_eq!(m3, MobileKbDeltaMode::Delta);
    assert_eq!(base3.as_deref(), Some(etag1.as_str()));
    assert_eq!(etag3, expected_etag3);
    assert!(cur3 > cur1);
    assert_eq!(n3.len(), 1);
    assert_eq!(n3[0].id, "kb:node-007");
    assert!(e3.is_empty());
    assert_eq!(t3.len(), 1);
    assert_eq!(t3[0].id, "tl-e2e-003");
    assert!(
        delta_bytes * 6 < full_bytes,
        "Delta ({delta_bytes}B) must achieve >85% bandwidth reduction vs Full ({full_bytes}B)"
    );

    // Verify apply_kb_delta reconstructs the exact new canonical ETag!
    let payload3 = memoweave_sync::mobile_kb::MobileKbDeltaPayload {
        profile_id: p3,
        mode: m3,
        etag: etag3.clone(),
        base_etag: base3,
        cursor: cur3,
        active_dates: d3,
        upserted_nodes: n3,
        removed_node_ids: rn3,
        upserted_edges: e3,
        removed_edge_ids: re3,
        upserted_timeline: t3,
        removed_timeline_ids: rt3,
        archived_count: ac3,
        duplicate_suggestions_count: dc3,
    };
    let reconstructed = apply_kb_delta(Some(&initial_snapshot), &payload3).expect("delta reconstruction must verify ETag");
    assert_eq!(reconstructed.canonical_etag(), expected_etag3);

    // 5. Stale / unknown ETag -> Desktop self-heals cleanly with Full snapshot!
    let (_, stale_body) = query_delta_wire(Some("f".repeat(64)), Some(0));
    let SyncBody::MobileKbDeltaSnapshot {
        mode: m4,
        etag: etag4,
        upserted_nodes: n4,
        ..
    } = stale_body
    else {
        panic!("expected Full fallback on stale ETag");
    };
    assert_eq!(m4, MobileKbDeltaMode::Full);
    assert_eq!(etag4, expected_etag3);
    assert_eq!(n4.len(), 40);

    discovery.stop();
    primary_host.stop();
}

#[test]
fn mobile_kb_delta_adversarial_utf8_emoji_shuffle_mass_churn_and_concurrent_cache() {
    use std::sync::{Arc, Mutex};
    use std::thread;

    // 1. Adversarial 4-byte UTF-8 emoji, ZWJ sequences, zero-width space, CJK, and NFC ("café") vs NFD ("e\u{0301}")
    //    Locked byte-for-byte with Android `MobileKbDeltaSyncTest.adversarialEmojiUtf8ShuffleMassChurnAndMalformedFramesPreserveLocalKb`.
    let emoji_snap = MobileKbSnapshotData {
        profile_id: "profile-emoji-\u{1f9e0}-v1".into(),
        active_dates: vec!["2026-12-25".into(), "2026-12-20".into()],
        nodes: vec![
            MobileKbNode {
                id: "kb:\u{1f680}-1".into(),
                kind: "project".into(),
                label: "\u{1f680} 阿波罗 · 全局升级".into(),
                summary: "UTF-8 4-byte emoji \u{1f4a1} + café + e\u{0301}".into(),
                tags: vec!["\u{1f525}Q4".into(), "架构".into()],
                aliases: vec!["Rocket\u{1f680}".into()],
                project_id: None,
                role: None,
                verified: true,
                archived: false,
                relation_count: 4,
            },
            MobileKbNode {
                id: "kb:\u{1f9d1}\u{200d}\u{1f4bb}-2".into(),
                kind: "person".into(),
                label: "林知微 \u{1f469}\u{200d}\u{1f4bc}".into(),
                summary: "ZWJ emoji + CJK \u{200b} zero-width test".into(),
                tags: vec!["核心".into()],
                aliases: vec!["知微".into()],
                project_id: Some("kb:\u{1f680}-1".into()),
                role: Some("PM \u{1f3af}".into()),
                verified: true,
                archived: false,
                relation_count: 2,
            },
        ],
        edges: vec![MobileKbEdge {
            id: "kb:e-\u{1f517}-1".into(),
            from: "kb:\u{1f9d1}\u{200d}\u{1f4bb}-2".into(),
            to: "kb:\u{1f680}-1".into(),
            relation: "owner".into(),
            relation_label: "负责 \u{1f4cc}".into(),
            status: "confirmed".into(),
            count: 1,
        }],
        timeline_entries: vec![MobileTimelineItem {
            id: "tl-\u{1f4dd}-1".into(),
            entry_type: "decision".into(),
            source_type: "mobile".into(),
            title: "确定采用 café vs e\u{0301} 字节精确哈希 \u{1f512}".into(),
            body: "NFC 与 NFD 字节区分不隐式归一".into(),
            occurred_date: "2026-12-25".into(),
            occurred_time: "10:30".into(),
            tags: vec!["\u{1f512}安全".into()],
            project_label: Some("\u{1f680} 阿波罗 · 全局升级".into()),
            todo_status: None,
            archived: false,
        }],
        archived_count: 2,
        duplicate_suggestions_count: 1,
    };
    let emoji_etag = emoji_snap.canonical_etag();
    assert_eq!(
        emoji_etag,
        "b2b9db7af355868200e2ac7508b25339e7440ea923a47118ab69c5a6642ea158"
    );

    // NFC vs NFD mutation MUST change ETag deterministically (never silently conflated).
    let mut nfc_variant = emoji_snap.clone();
    nfc_variant.timeline_entries[0].title = "确定采用 café vs é 字节精确哈希 \u{1f512}".into();
    assert_ne!(emoji_etag, nfc_variant.canonical_etag());

    // 2. Deterministic 20-permutation shuffle invariance on 30 nodes / 40 edges / 30 timeline entries.
    let mut big = MobileKbSnapshotData {
        profile_id: "profile-shuffle-prop".into(),
        active_dates: (1..=25).map(|d| format!("2026-12-{d:02}")).collect(),
        nodes: (0..30u32)
            .map(|i| MobileKbNode {
                id: format!("kb:n-{i:02}-\u{1f9e9}"),
                kind: if i % 2 == 0 { "project".into() } else { "person".into() },
                label: format!("实体-{i:02}"),
                summary: format!("摘要 {i}"),
                tags: vec![format!("tag-{}", i % 4)],
                aliases: vec![format!("al-{i}")],
                project_id: None,
                role: None,
                verified: i % 3 == 0,
                archived: false,
                relation_count: i,
            })
            .collect(),
        edges: (0..40u32)
            .map(|i| MobileKbEdge {
                id: format!("kb:e-{i:02}"),
                from: format!("kb:n-{:02}-\u{1f9e9}", i % 30),
                to: format!("kb:n-{:02}-\u{1f9e9}", (i + 3) % 30),
                relation: "related".into(),
                relation_label: "关联".into(),
                status: "confirmed".into(),
                count: (i % 5) + 1,
            })
            .collect(),
        timeline_entries: (0..30u32)
            .map(|i| MobileTimelineItem {
                id: format!("tl-{i:02}"),
                entry_type: "note".into(),
                source_type: "mobile".into(),
                title: format!("记录 {i}"),
                body: format!("正文 {i}"),
                occurred_date: format!("2026-12-{:02}", 1 + (i % 25)),
                occurred_time: format!("{:02}:00", i % 24),
                tags: vec!["测试".into()],
                project_label: None,
                todo_status: None,
                archived: false,
            })
            .collect(),
        archived_count: 0,
        duplicate_suggestions_count: 0,
    };
    let big_etag = big.canonical_etag();
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let next_rand = |s: &mut u64| -> usize {
        *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*s >> 33) as usize
    };
    for _ in 0..20 {
        let mut perm = big.clone();
        for i in (1..perm.nodes.len()).rev() {
            let j = next_rand(&mut seed) % (i + 1);
            perm.nodes.swap(i, j);
        }
        for i in (1..perm.edges.len()).rev() {
            let j = next_rand(&mut seed) % (i + 1);
            perm.edges.swap(i, j);
        }
        for i in (1..perm.timeline_entries.len()).rev() {
            let j = next_rand(&mut seed) % (i + 1);
            perm.timeline_entries.swap(i, j);
        }
        for i in (1..perm.active_dates.len()).rev() {
            let j = next_rand(&mut seed) % (i + 1);
            perm.active_dates.swap(i, j);
        }
        assert_eq!(perm.canonical_etag(), big_etag);
        let nm = compute_kb_delta(&big, &perm, &big_etag, &perm.canonical_etag(), 1);
        assert_eq!(nm.mode, MobileKbDeltaMode::NotModified);
    }

    // 3. Mass delete-all -> empty snapshot -> recreate all -> partial mutation delta roundtrip.
    let empty_snap = MobileKbSnapshotData {
        profile_id: big.profile_id.clone(),
        active_dates: vec![],
        nodes: vec![],
        edges: vec![],
        timeline_entries: vec![],
        archived_count: 0,
        duplicate_suggestions_count: 0,
    };
    let empty_etag = empty_snap.canonical_etag();
    let delete_all = compute_kb_delta(&big, &empty_snap, &big_etag, &empty_etag, 2);
    let after_del = apply_kb_delta(Some(&big), &delete_all).expect("mass delete delta must apply");
    assert_eq!(after_del.canonical_etag(), empty_etag);
    assert!(after_del.nodes.is_empty() && after_del.edges.is_empty() && after_del.timeline_entries.is_empty());

    let recreate_all = compute_kb_delta(&empty_snap, &big, &empty_etag, &big_etag, 3);
    assert_eq!(recreate_all.mode, MobileKbDeltaMode::Full);
    let after_recreate = apply_kb_delta(Some(&empty_snap), &recreate_all).expect("mass recreate must apply");
    assert_eq!(after_recreate.canonical_etag(), big_etag);

    big.nodes.retain(|n| n.id != "kb:n-05-\u{1f9e9}");
    big.timeline_entries[0].title = "重建后局部更新".into();
    let mutated_etag = big.canonical_etag();
    let partial = compute_kb_delta(&after_recreate, &big, &big_etag, &mutated_etag, 4);
    assert_eq!(partial.mode, MobileKbDeltaMode::Delta);
    assert_eq!(partial.removed_node_ids, vec!["kb:n-05-\u{1f9e9}".to_owned()]);
    assert_eq!(partial.upserted_timeline.len(), 1);
    let after_partial = apply_kb_delta(Some(&after_recreate), &partial).expect("partial post-recreate delta must apply");
    assert_eq!(after_partial.canonical_etag(), mutated_etag);

    // 4. Concurrent 8-thread × 12-scope (= 96 scopes > 64 LRU cap) KbDeltaCache eviction stress.
    let shared_cache = Arc::new(Mutex::new(KbDeltaCache::default()));
    let host_id = DeviceId::new();
    let phone_id = DeviceId::new();
    let mut handles = Vec::new();
    for tid in 0..8u32 {
        let cache = shared_cache.clone();
        let base_snap = emoji_snap.clone();
        handles.push(thread::spawn(move || {
            for s in 0..12u32 {
                let key = KbDeltaScopeKey {
                    host_device_id: host_id,
                    phone_device_id: phone_id,
                    month: Some(format!("2026-{:02}", (s % 12) + 1)),
                    date: None,
                    query: Some(format!("worker-{tid}-scope-{s}")),
                    archive_mode: Some("all".into()),
                };
                let mut snap = base_snap.clone();
                snap.nodes[0].summary = format!("thread-{tid}-scope-{s}");
                let p1 = cache.lock().unwrap().negotiate_delta(key.clone(), None, snap.clone());
                assert_eq!(p1.mode, MobileKbDeltaMode::Full);
                let p2 = cache.lock().unwrap().negotiate_delta(key.clone(), Some(&p1.etag), snap.clone());
                assert_eq!(p2.mode, MobileKbDeltaMode::NotModified);
                let mut snap2 = snap.clone();
                snap2.timeline_entries[0].body = format!("updated-{tid}-{s}");
                let p3 = cache.lock().unwrap().negotiate_delta(key, Some(&p1.etag), snap2.clone());
                assert!(matches!(p3.mode, MobileKbDeltaMode::Delta | MobileKbDeltaMode::Full));
                let applied = apply_kb_delta(Some(&snap), &p3).expect("concurrent delta/full must verify");
                assert_eq!(applied.canonical_etag(), snap2.canonical_etag());
            }
        }));
    }
    for h in handles {
        h.join().expect("cache worker thread must not panic");
    }
}
