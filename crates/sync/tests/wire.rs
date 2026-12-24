use memoweave_domain::*;
use memoweave_sync::*;
use serde_json::Value;
#[test]
fn all_messages_roundtrip_or_reject_without_skipping_required_controls() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../specs/sync/wire-fixtures.json")).unwrap();
    let mut valid = 0;
    for c in &cases {
        let m = SyncMessage::decode(&serde_json::to_vec(&c["message"]).unwrap());
        assert_eq!(
            m.is_ok(),
            c["valid"].as_bool().unwrap(),
            "{}: {m:?}",
            c["id"]
        );
        if let Ok(m) = m {
            let round: Value = serde_json::from_slice(&m.encode().unwrap()).unwrap();
            assert_eq!(round, c["message"], "{}", c["id"]);
            valid += 1;
        }
    }
    assert_eq!(cases.len(), 50);
    assert_eq!(valid, 17);
    println!("SYNC_WIRE messages=50 valid=17 rejected=33 roundtrip_exact=true");
}
#[test]
fn natural_source_key_separates_devices_and_transport_success_never_grants_storage_or_processing() {
    let a = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 7,
    };
    let b = SourceRef {
        device_id: DeviceId::new(),
        ..a.clone()
    };
    assert_ne!(a.idempotency_key(), b.idempotency_key());
    assert_eq!(a.clone().idempotency_key(), a.idempotency_key());
    let mut p = ReceiptProgress::default();
    for _ in 0..100 {
        p.transport_sent();
    }
    assert_eq!(p, ReceiptProgress::default());
    p.apply(&ReceiptKind::SavedOnPhone {}).unwrap();
    assert!(p.saved_on_phone);
    assert!(!p.stored_on_primary);
    assert_eq!(p.processed_at_memory_seq, None);
    let id = RunId::new();
    assert!(
        p.apply(&ReceiptKind::ProcessedAtMemorySeq {
            storage_receipt: id,
            memory_seq: 42
        })
        .is_err()
    );
    p.apply(&ReceiptKind::StoredOnPrimary {
        storage_receipt: id,
    })
    .unwrap();
    assert!(p.stored_on_primary);
    assert_eq!(p.processed_at_memory_seq, None);
    assert!(
        p.apply(&ReceiptKind::ProcessedAtMemorySeq {
            storage_receipt: RunId::new(),
            memory_seq: 42
        })
        .is_err()
    );
    p.apply(&ReceiptKind::ProcessedAtMemorySeq {
        storage_receipt: id,
        memory_seq: 42,
    })
    .unwrap();
    p.apply(&ReceiptKind::ProcessedAtMemorySeq {
        storage_receipt: id,
        memory_seq: 21,
    })
    .unwrap();
    assert_eq!(p.processed_at_memory_seq, Some(42));
    println!("SYNC_RECEIPTS transport_successes=100 premature_pc_or_processed=0");
}
#[test]
fn authenticated_reconnect_still_requires_exact_control_and_deletion_watermarks() {
    let initial = ControlVersion {
        version: 1,
        epochs: Epochs {
            policy: 2,
            deletion: 3,
        },
    };
    let mut s = SessionOrder::authenticated(initial.clone()).unwrap();
    assert!(s.permit_content().is_err());
    for c in [
        ControlVersion {
            version: 1,
            epochs: Epochs {
                policy: 1,
                deletion: 3,
            },
        },
        ControlVersion {
            version: 1,
            epochs: Epochs {
                policy: 2,
                deletion: 2,
            },
        },
        ControlVersion {
            version: 2,
            ..initial.clone()
        },
    ] {
        assert!(s.acknowledge(&c).is_err());
        assert!(s.permit_content().is_err());
    }
    s.acknowledge(&initial).unwrap();
    s.permit_content().unwrap();
    let next = ControlVersion {
        version: 2,
        epochs: Epochs {
            policy: 2,
            deletion: 4,
        },
    };
    s.replace_controls(next.clone()).unwrap();
    assert!(s.permit_content().is_err());
    assert!(s.acknowledge(&initial).is_err());
    s.acknowledge(&next).unwrap();
    s.permit_content().unwrap();
    s.revoke();
    assert!(s.permit_content().is_err());
    assert!(s.acknowledge(&next).is_err());
    let resumed = SessionOrder::authenticated(next).unwrap();
    assert!(resumed.permit_content().is_err());
}
