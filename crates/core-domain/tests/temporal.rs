use chrono::{TimeZone, Utc};
use memoweave_domain::*;

fn mark() -> TimeMark {
    TimeMark {
        utc: Utc.with_ymd_and_hms(2026, 10, 1, 0, 0, 0).unwrap(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 250,
    }
}

#[test]
fn monotonic_clocks_do_not_cross_boots_or_devices() {
    let a = MonotonicStamp {
        device_id: DeviceId::new(),
        boot_id: BootId::new(),
        elapsed_ms: 10,
    };
    let mut b = a.clone();
    b.elapsed_ms = 20;
    assert_eq!(a.compare(&b), Some(std::cmp::Ordering::Less));
    b.boot_id = BootId::new();
    assert_eq!(a.compare(&b), None);
    b.boot_id = a.boot_id;
    b.device_id = DeviceId::new();
    assert_eq!(a.compare(&b), None);
}

#[test]
fn unknown_time_survives_round_trip_and_is_never_receipt_time() {
    for reason in [
        UnknownTimeReason::NotProvided,
        UnknownTimeReason::UnreliableClock,
        UnknownTimeReason::ConflictingEvidence,
    ] {
        let value = OccurrenceTime::Unknown { reason };
        let round: OccurrenceTime =
            serde_json::from_value(serde_json::to_value(&value).unwrap()).unwrap();
        assert_eq!(value, round);
        round.validate().unwrap();
    }
}

#[test]
fn source_replay_keys_are_stable_and_namespaced() {
    let a = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 0,
    };
    assert_eq!(a.idempotency_key(), a.clone().idempotency_key());
    let mut b = a.clone();
    b.device_id = DeviceId::new();
    assert_ne!(a.idempotency_key(), b.idempotency_key());
    b = a.clone();
    b.stream_id = StreamId::new();
    assert_ne!(a.idempotency_key(), b.idempotency_key());
}

#[test]
fn invalid_dates_zones_epochs_and_nil_identity_are_rejected() {
    let start = mark();
    let mut end = mark();
    end.utc -= chrono::Duration::days(1);
    assert_eq!(
        TimeRange { start, end }.validate().unwrap_err().code,
        "reversed_interval"
    );
    let mut m = mark();
    m.original_timezone = "not/a/zone".into();
    assert!(m.validate().is_err());
    assert!(
        Epochs {
            policy: 0,
            deletion: 1
        }
        .validate()
        .is_err()
    );
    assert!(serde_json::from_str::<DeviceId>("\"00000000-0000-0000-0000-000000000000\"").is_err());
}

#[test]
fn late_import_retains_occurrence_and_independent_validity() {
    let old = mark();
    let mut later = mark();
    later.utc += chrono::Duration::days(32);
    let time = TemporalContext {
        occurred: OccurrenceTime::Known { at: old.clone() },
        captured_at: old.clone(),
        received_at: later.clone(),
        recorded_at: later,
        valid: None,
        monotonic: None,
    };
    time.validate().unwrap();
    let decoded: TemporalContext =
        serde_json::from_str(&serde_json::to_string(&time).unwrap()).unwrap();
    assert_eq!(decoded, time);
    assert_ne!(decoded.captured_at.utc, decoded.received_at.utc);
}
