use memoweave_domain::*;
use memoweave_sync::clock_watermark::*;
fn mark(ms: i64) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::from_timestamp_millis(ms).unwrap(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 1,
    }
}
#[test]
fn clock_offsets_preserve_dates_and_reject_boot_changes_or_wall_jumps() {
    let device_id = DeviceId::new();
    let boot_id = BootId::new();
    let sent = MonotonicStamp {
        device_id,
        boot_id,
        elapsed_ms: 1000,
    };
    let received = MonotonicStamp {
        elapsed_ms: 1100,
        ..sent.clone()
    };
    let estimate = ClockEstimate::from_exchange(
        &mark(10000),
        &mark(15100),
        &mark(15120),
        &mark(10100),
        &sent,
        &received,
    )
    .unwrap();
    assert_eq!(estimate.primary_minus_phone_ms, 5060);
    assert_eq!(estimate.uncertainty_ms, 44);
    let original = mark(10000);
    let corrected = estimate.correct(&original, &sent).unwrap();
    assert_eq!((corrected.utc - original.utc).num_milliseconds(), 5060);
    assert_eq!(original.uncertainty_ms, 1);
    assert_eq!(corrected.original_timezone, "Asia/Shanghai");
    assert_eq!(corrected.uncertainty_ms, 46);
    assert!(
        estimate
            .correct(
                &original,
                &MonotonicStamp {
                    boot_id: BootId::new(),
                    ..sent.clone()
                }
            )
            .is_none()
    );
    assert!(
        estimate
            .correct(
                &original,
                &MonotonicStamp {
                    elapsed_ms: 86_402_000,
                    ..sent.clone()
                }
            )
            .is_none()
    );
    assert!(estimate.correct(&mark(3_610_000), &sent).is_none());
    assert!(
        ClockEstimate::from_exchange(
            &mark(10000),
            &mark(15100),
            &mark(15120),
            &mark(50100),
            &sent,
            &received
        )
        .is_none()
    );
}
#[test]
fn separate_watermarks_keep_holes_without_enumerating_unseen_sequences() {
    let received = StreamWatermark::from_sequences(vec![5, 2, 1, 2, 4]).unwrap();
    assert_eq!(received.contiguous, 2);
    assert_eq!(received.highest_seen, 5);
    assert_eq!(received.gaps, vec![SequenceGap { first: 3, last: 3 }]);
    let processed = StreamWatermark::from_sequences(vec![1, 4]).unwrap();
    assert_eq!(processed.contiguous, 1);
    assert_eq!(processed.gaps, vec![SequenceGap { first: 2, last: 3 }]);
    let huge = StreamWatermark::from_sequences(vec![MAX_WIRE_INTEGER]).unwrap();
    assert_eq!(huge.gaps.len(), 1);
    assert_eq!(huge.contiguous, 0);
    assert!(StreamWatermark::from_sequences(vec![0]).is_none());
    assert_eq!(
        StreamWatermark::from_sequences(vec![])
            .unwrap()
            .highest_seen,
        0
    );
}
