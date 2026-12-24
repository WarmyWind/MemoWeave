use memoweave_capture_screen_windows::{triggers::*, visibility::*, *};
use memoweave_domain::{Epochs, RunId};
fn window() -> WindowSession {
    WindowSession {
        session_id: RunId::new(),
        hwnd: 100,
        process_id: 42,
        process_created_100ns: "134000000000000000".into(),
        instance_nonce: "123456789abcdef0123456789abcdef0".into(),
    }
}
#[test]
fn thirty_virtual_minutes_have_health_coverage_without_repeated_business_parsing() {
    let mut sampling = CaptureCoalescer::default();
    let admission = FrameAdmission::default();
    let permit = admission
        .activate(
            window(),
            Epochs {
                policy: 1,
                deletion: 1,
            },
        )
        .unwrap();
    let mut slot = LatestFrameSlot::default();
    let mut parses = 0;
    sampling.trigger(0, ChangeKind::ExplicitRequest).unwrap();
    for now in (0..=1_800_000).step_by(1000) {
        if sampling.due(now).unwrap().is_some()
            && slot
                .offer(&admission, permit.clone(), b"stable public pixel fixture")
                .unwrap()
        {
            let frame = slot.take(&admission).unwrap();
            slot.parsed(&admission, &frame).unwrap();
            parses += 1;
        }
    }
    assert_eq!(slot.health_samples, 61);
    assert_eq!(parses, 1);
    assert_eq!(slot.pending_bytes(), 0);
    println!("virtual_minutes=30 health_samples=61 business_parses=1");
}
#[test]
fn latest_only_pending_frame_and_undo_preserve_bounded_memory_and_stop_drops_late_frame() {
    let admission = FrameAdmission::default();
    let target = window();
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let permit = admission.activate(target.clone(), epochs.clone()).unwrap();
    let mut slot = LatestFrameSlot::default();
    slot.offer(&admission, permit.clone(), b"A").unwrap();
    let first = slot.take(&admission).unwrap();
    slot.parsed(&admission, &first).unwrap();
    slot.offer(&admission, permit.clone(), b"B").unwrap();
    assert!(!slot.offer(&admission, permit.clone(), b"A").unwrap());
    assert!(slot.take(&admission).is_none());
    for n in 0..1000 {
        slot.offer(&admission, permit.clone(), format!("latest-{n}").as_bytes())
            .unwrap();
        assert!(slot.pending_bytes() < 32)
    }
    let latest = slot.take(&admission).unwrap();
    assert_eq!(&*latest.bytes, b"latest-999");
    admission.stop().unwrap();
    slot.stop();
    assert!(!admission.eligible(&permit));
    assert!(
        slot.offer(&admission, permit.clone(), b"late raw pixels")
            .is_err()
    );
    assert!(slot.parsed(&admission, &latest).is_err());
    let fresh = admission.activate(target, epochs).unwrap();
    assert!(!admission.eligible(&permit));
    assert!(slot.offer(&admission, fresh, b"A").unwrap());
}
#[test]
fn verified_clock_region_is_noise_but_one_character_change_in_body_is_not() {
    let mut pixels = vec![255; 100 * 80 * 4];
    let clock = PixelRect {
        left: 80,
        top: 0,
        width: 20,
        height: 10,
    };
    let original = content_pixel_hash(&pixels, 100, 80, &[clock]).unwrap();
    pixels[(3 * 100 + 90) * 4] = 0;
    assert_eq!(
        original,
        content_pixel_hash(&pixels, 100, 80, &[clock]).unwrap()
    );
    pixels[(40 * 100 + 20) * 4] = 0;
    assert_ne!(
        original,
        content_pixel_hash(&pixels, 100, 80, &[clock]).unwrap()
    );
    assert!(
        CaptureCoalescer::new(SamplingConfig {
            debounce_ms: 800,
            minimum_parse_interval_ms: 100,
            fallback_ms: 30_000
        })
        .is_err()
    );
}
