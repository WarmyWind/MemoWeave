use memoweave_domain::*;
use memoweave_sync::mobile_hotwords::{MAX_MOBILE_HOTWORDS, MOBILE_HOTWORDS_FEATURE};
use memoweave_sync::mobile_schedule::MOBILE_SCHEDULE_FEATURE;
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

#[test]
fn mobile_hotwords_wire_roundtrip_and_validation() {
    let q = envelope(
        MOBILE_HOTWORDS_FEATURE,
        SyncBody::MobileHotwordsQuery {
            request_id: RunId::new(),
        },
    );
    let q_bytes = q.encode().unwrap();
    let q_json: serde_json::Value = serde_json::from_slice(&q_bytes).unwrap();
    assert_eq!(q_json["body"]["kind"], "mobile_hotwords_query");
    assert_eq!(SyncMessage::decode(&q_bytes).unwrap().encode().unwrap(), q_bytes);

    assert!(
        envelope(
            MOBILE_SCHEDULE_FEATURE,
            SyncBody::MobileHotwordsQuery {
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
        MOBILE_HOTWORDS_FEATURE,
        SyncBody::MobileHotwordsSnapshot {
            request_id: RunId::new(),
            as_of: as_of.clone(),
            hotword_correction_enabled: true,
            hotword_use_kb_names: true,
            hotword_fuzzy_pinyin: false,
            hotwords: vec!["灯塔计划".into(), "林芝威 => 林知微".into()],
            kb_term_count: 42,
            revision: 7,
            updated_at_ms: 1_800_000_000_000,
        },
    );
    let s_bytes = snap.encode().unwrap();
    let s_json: serde_json::Value = serde_json::from_slice(&s_bytes).unwrap();
    assert_eq!(s_json["body"]["kind"], "mobile_hotwords_snapshot");
    assert_eq!(s_json["body"]["kb_term_count"], 42);
    assert_eq!(s_json["body"]["revision"], 7);
    assert_eq!(SyncMessage::decode(&s_bytes).unwrap().encode().unwrap(), s_bytes);

    let mut_msg = envelope(
        MOBILE_HOTWORDS_FEATURE,
        SyncBody::MobileHotwordsMutate {
            request_id: RunId::new(),
            hotword_correction_enabled: true,
            hotword_use_kb_names: false,
            hotword_fuzzy_pinyin: true,
            hotwords: vec!["星云检索引擎".into()],
            client_updated_at_ms: 1_800_000_001_234,
        },
    );
    let m_bytes = mut_msg.encode().unwrap();
    let m_json: serde_json::Value = serde_json::from_slice(&m_bytes).unwrap();
    assert_eq!(m_json["body"]["kind"], "mobile_hotwords_mutate");
    assert_eq!(SyncMessage::decode(&m_bytes).unwrap().encode().unwrap(), m_bytes);
}

#[test]
fn mobile_hotwords_rejects_oversized_empty_control_and_negative_timestamps() {
    let as_of = TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "UTC".into(),
        uncertainty_ms: 0,
    };
    let too_many: Vec<String> = (0..=MAX_MOBILE_HOTWORDS)
        .map(|i| format!("term-{i}"))
        .collect();
    let too_long = "a".repeat(129);
    for bad_words in [
        too_many,
        vec!["".into()],
        vec!["   ".into()],
        vec![too_long],
        vec!["abc\ndef".into()],
        vec!["abc\x00def".into()],
    ] {
        assert!(
            envelope(
                MOBILE_HOTWORDS_FEATURE,
                SyncBody::MobileHotwordsMutate {
                    request_id: RunId::new(),
                    hotword_correction_enabled: true,
                    hotword_use_kb_names: true,
                    hotword_fuzzy_pinyin: true,
                    hotwords: bad_words.clone(),
                    client_updated_at_ms: 1000,
                },
            )
            .encode()
            .is_err()
        );
        assert!(
            envelope(
                MOBILE_HOTWORDS_FEATURE,
                SyncBody::MobileHotwordsSnapshot {
                    request_id: RunId::new(),
                    as_of: as_of.clone(),
                    hotword_correction_enabled: true,
                    hotword_use_kb_names: true,
                    hotword_fuzzy_pinyin: true,
                    hotwords: bad_words,
                    kb_term_count: 0,
                    revision: 1,
                    updated_at_ms: 1000,
                },
            )
            .encode()
            .is_err()
        );
    }
    assert!(
        envelope(
            MOBILE_HOTWORDS_FEATURE,
            SyncBody::MobileHotwordsMutate {
                request_id: RunId::new(),
                hotword_correction_enabled: true,
                hotword_use_kb_names: true,
                hotword_fuzzy_pinyin: true,
                hotwords: vec!["灯塔计划".into()],
                client_updated_at_ms: -1,
            },
        )
        .encode()
        .is_err()
    );
    assert!(
        envelope(
            MOBILE_HOTWORDS_FEATURE,
            SyncBody::MobileHotwordsSnapshot {
                request_id: RunId::new(),
                as_of,
                hotword_correction_enabled: true,
                hotword_use_kb_names: true,
                hotword_fuzzy_pinyin: true,
                hotwords: vec!["灯塔计划".into()],
                kb_term_count: 1,
                revision: 0,
                updated_at_ms: -5,
            },
        )
        .encode()
        .is_err()
    );
}
