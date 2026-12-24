use memoweave_domain::*;
use memoweave_sync::mobile_kb::MOBILE_KB_FEATURE;
use memoweave_sync::mobile_schedule::{MOBILE_SCHEDULE_FEATURE, MobileScheduleRule};
use memoweave_sync::*;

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

fn rule(scope: &str, start: &str, end: &str, days: Vec<u8>) -> MobileScheduleRule {
    MobileScheduleRule {
        id: "r1".into(),
        label: "晚班".into(),
        enabled: true,
        days_of_week: days,
        start_hm: start.into(),
        end_hm: end.into(),
        scope: scope.into(),
    }
}

#[test]
fn mobile_schedule_roundtrip_and_validation() {
    let q = envelope(
        MOBILE_SCHEDULE_FEATURE,
        SyncBody::MobileScheduleQuery {
            request_id: RunId::new(),
        },
    );
    let bytes = q.encode().unwrap();
    assert_eq!(SyncMessage::decode(&bytes).unwrap().encode().unwrap(), bytes);

    assert!(
        envelope(
            MOBILE_KB_FEATURE,
            SyncBody::MobileScheduleQuery {
                request_id: RunId::new(),
            },
        )
        .encode()
        .is_err()
    );

    let as_of = TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let snap = envelope(
        MOBILE_SCHEDULE_FEATURE,
        SyncBody::MobileScheduleSnapshot {
            request_id: RunId::new(),
            as_of: as_of.clone(),
            schedule_enabled: true,
            snooze_until_ms: Some(1_800_000_000_000),
            schedules: vec![
                rule("both", "09:00", "18:00", vec![1, 2, 3, 4, 5]),
                rule("audio", "22:00", "02:00", vec![7]),
            ],
            revision: 3,
            updated_at_ms: 1_799_999_000_000,
        },
    );
    let enc = snap.encode().unwrap();
    assert_eq!(SyncMessage::decode(&enc).unwrap().encode().unwrap(), enc);

    for bad_rule in [
        rule("screen", "09:00", "18:00", vec![1]),
        rule("audio", "24:00", "18:00", vec![1]),
        rule("audio", "09:60", "18:00", vec![1]),
        rule("audio", "09:00", "18:00", vec![0]),
        rule("audio", "09:00", "18:00", vec![8]),
        rule("audio", "09:00", "18:00", vec![]),
    ] {
        let bad = envelope(
            MOBILE_SCHEDULE_FEATURE,
            SyncBody::MobileScheduleSnapshot {
                request_id: RunId::new(),
                as_of: as_of.clone(),
                schedule_enabled: true,
                snooze_until_ms: None,
                schedules: vec![bad_rule],
                revision: 1,
                updated_at_ms: 1000,
            },
        );
        assert!(bad.encode().is_err());
    }

    let schema_text = include_str!("../../../specs/sync/mobile-schedule-v1.schema.json");
    let schema: serde_json::Value = serde_json::from_str(schema_text).unwrap();
    assert_eq!(schema["$schema"], "http://json-schema.org/draft-07/schema#");
    assert!(!schema_text.contains("\"nullable\""));
    assert_eq!(
        schema["definitions"]["MobileScheduleSnapshot"]["properties"]["snooze_until_ms"]["type"],
        serde_json::json!(["integer", "null"])
    );
}
