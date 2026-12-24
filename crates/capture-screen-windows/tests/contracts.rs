use memoweave_capture_screen_windows::*;
use memoweave_domain::RunId;

#[test]
fn only_visible_nonpassword_ranges_fully_inside_the_physical_viewport_survive() {
    let viewport = PixelRect {
        left: -1200,
        top: 0,
        width: 1000,
        height: 800,
    };
    let good = UiaCandidate {
        text: "可见的项目预算".into(),
        bounds: PixelRect {
            left: -1100,
            top: 100,
            width: 600,
            height: 30,
        },
        provider_says_offscreen: false,
        password: false,
        hidden_attribute: false,
        from_visible_range: true,
    };
    let mut values = vec![good.clone()];
    let mut hidden = good.clone();
    hidden.hidden_attribute = true;
    values.push(hidden);
    let mut password = good.clone();
    password.password = true;
    values.push(password);
    let mut offscreen = good.clone();
    offscreen.provider_says_offscreen = true;
    values.push(offscreen);
    let mut document = good.clone();
    document.from_visible_range = false;
    values.push(document);
    let mut partial = good.clone();
    partial.bounds.left = -1250;
    values.push(partial);
    let mut outside = good.clone();
    outside.bounds.top = 900;
    values.push(outside);
    let output = visible_text_only(viewport, values);
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].text, good.text);
    assert!(!viewport.intersects(&PixelRect {
        left: 0,
        top: 0,
        width: 1,
        height: 1
    }));
    let session = WindowSession {
        session_id: RunId::new(),
        hwnd: 1200,
        process_id: 42,
        process_created_100ns: "134000000000000000".into(),
        instance_nonce: "123456789abcdef0123456789abcdef0".into(),
    };
    session.validate().unwrap();
    let encoded = serde_json::to_string(&session).unwrap();
    assert!(encoded.contains("\"134000000000000000\""));
}
#[test]
fn stable_debounce_minimum_interval_fallback_and_pause_are_distinct() {
    let mut scheduler = CaptureCoalescer::default();
    assert_eq!(scheduler.due(0).unwrap(), None);
    scheduler.trigger(100, ChangeKind::Content).unwrap();
    scheduler.trigger(500, ChangeKind::Content).unwrap();
    assert_eq!(scheduler.due(1299).unwrap(), None);
    assert_eq!(
        scheduler.due(1300).unwrap(),
        Some(CaptureReason::StableChange)
    );
    scheduler.trigger(1400, ChangeKind::Content).unwrap();
    assert_eq!(scheduler.due(3000).unwrap(), None);
    assert_eq!(
        scheduler.due(4300).unwrap(),
        Some(CaptureReason::StableChange)
    );
    for at in (4400..34300).step_by(100) {
        scheduler.trigger(at, ChangeKind::CursorOrCaret).unwrap();
        assert_eq!(scheduler.due(at).unwrap(), None)
    }
    assert_eq!(
        scheduler.due(34300).unwrap(),
        Some(CaptureReason::LowFrequencyFallback)
    );
    scheduler.trigger(34400, ChangeKind::Content).unwrap();
    scheduler.pause();
    assert_eq!(scheduler.due(40000).unwrap(), None);
    scheduler.resume(41000).unwrap();
    assert_eq!(scheduler.due(42000).unwrap(), None);
    scheduler
        .trigger(42001, ChangeKind::ExplicitRequest)
        .unwrap();
    assert_eq!(
        scheduler.due(42001).unwrap(),
        Some(CaptureReason::ExplicitRequest)
    );
    assert!(scheduler.due(41000).is_err());
}
