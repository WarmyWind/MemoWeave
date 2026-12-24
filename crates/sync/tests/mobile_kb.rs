use memoweave_domain::*;
use memoweave_sync::mobile_chat::MOBILE_CHAT_FEATURE;
use memoweave_sync::mobile_kb::{
    MOBILE_KB_FEATURE, MobileKbEdge, MobileKbNode, MobileKbSnapshotData, MobileTimelineItem,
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
