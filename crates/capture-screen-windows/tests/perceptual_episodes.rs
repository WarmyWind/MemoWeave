use memoweave_capture_screen_windows::{
    CaptureCoalescer, CaptureReason, ChangeKind, SamplingConfig,
    episode::{EpisodeDecision, ScreenEpisodeTracker, WorkContextKind},
    perceptual::{FrameSignature, FrameTransition, PerceptualDeduplicator},
};
use std::time::Instant;

fn solid_rgba(w: u32, h: u32, bg: u8) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&[bg, bg, bg, 255]);
    }
    buf
}

fn fill_rect(rgba: &mut [u8], w: u32, h: u32, x0: u32, y0: u32, rw: u32, rh: u32, v: u8) {
    for y in y0..(y0 + rh).min(h) {
        for x in x0..(x0 + rw).min(w) {
            let i = ((y * w + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
}

fn slide_frame(w: u32, h: u32, bg: u8, accent: u8, variant: u32) -> Vec<u8> {
    let mut rgba = solid_rgba(w, h, bg);
    // Top titlebar + bottom taskbar
    fill_rect(&mut rgba, w, h, 0, 0, w, h / 12, 30);
    fill_rect(&mut rgba, w, h, 0, h - h / 14, w, h / 14, 24);
    // Distinct content blocks per variant
    match variant % 3 {
        0 => {
            fill_rect(&mut rgba, w, h, w / 8, h / 5, w / 2, h / 4, accent);
            fill_rect(&mut rgba, w, h, w / 8, h / 2, (w * 3) / 4, h / 5, accent / 2);
        }
        1 => {
            fill_rect(&mut rgba, w, h, w / 10, h / 5, w / 3, (h * 3) / 5, accent);
            fill_rect(&mut rgba, w, h, w / 2, h / 4, (w * 2) / 5, h / 2, 220);
        }
        _ => {
            for r in 0..4 {
                fill_rect(
                    &mut rgba,
                    w,
                    h,
                    w / 6,
                    h / 5 + r * (h / 7),
                    (w * 2) / 3,
                    h / 12,
                    accent.wrapping_add((r * 25) as u8),
                );
            }
        }
    }
    rgba
}

#[test]
fn perceptual_dedup_and_episode_tracker_suppress_noise_and_preserve_real_transitions() {
    let w = 960u32;
    let h = 540u32;
    let doc_a = slide_frame(w, h, 245, 45, 0);
    let slide_b = slide_frame(w, h, 24, 185, 1);
    let table_c = slide_frame(w, h, 238, 90, 2);

    let mut dedup = PerceptualDeduplicator::default();
    let mut episodes = ScreenEpisodeTracker::new(15_000, 300_000);
    let mut coalescer = CaptureCoalescer::new(SamplingConfig::default()).unwrap();

    // Start IDE work episode
    let d0 = episodes.on_window_focus("Code.exe", "desktop_screen.rs - MemoWeave - Visual Studio Code", 1_000);
    assert!(matches!(d0, EpisodeDecision::Transition { .. }));

    let sig_start = Instant::now();
    // 1. Initial frame accepted as MajorVisualShift
    let sig_a = FrameSignature::from_rgba(&doc_a, w, h).unwrap();
    let tr0 = dedup.evaluate(&sig_a, 1_000);
    assert!(matches!(tr0, FrameTransition::MajorVisualShift(_)));
    dedup.commit_accepted(sig_a, 1_000);
    episodes.note_frame(tr0, 1_000);

    // 2. Simulate 40 static / cursor-blink / statusbar-clock ticks -> ALL must be suppressed!
    for i in 1..=40u64 {
        let mut frame = doc_a.clone();
        // Blink caret at (240, 200) and tick clock at bottom-right statusbar
        if i % 2 == 0 {
            fill_rect(&mut frame, w, h, 240, 200, 2, 16, 15);
        }
        fill_rect(&mut frame, w, h, w - 65, h - 22, 50, 14, ((i * 19) % 240) as u8);
        let sig = FrameSignature::from_rgba(&frame, w, h).unwrap();
        let tr = dedup.evaluate(&sig, 1_000 + i * 1_000);
        assert!(tr.should_skip(), "tick {i} cursor/clock flicker must be skipped, got {tr:?}");
        episodes.note_frame(tr, 1_000 + i * 1_000);
        coalescer.note_static_frame();
    }
    // Coalescer adaptive fallback stretches to 4x (120s) on sustained static screen!
    assert_eq!(coalescer.effective_fallback_ms(), 120_000);

    // 3. Real switch to Slide B -> accepted as MajorVisualShift, resets coalescer backoff!
    let sig_b = FrameSignature::from_rgba(&slide_b, w, h).unwrap();
    let tr_b = dedup.evaluate(&sig_b, 45_000);
    assert!(matches!(tr_b, FrameTransition::MajorVisualShift(_)));
    dedup.commit_accepted(sig_b, 45_000);
    episodes.note_frame(tr_b, 45_000);
    coalescer.note_changed_frame();
    assert_eq!(coalescer.effective_fallback_ms(), 30_000);

    // 4. Rapid bounce back to Doc A -> suppressed as RecentDuplicate!
    let tr_bounce = dedup.evaluate(&sig_a, 50_000);
    assert!(matches!(tr_bounce, FrameTransition::RecentDuplicate { .. }));
    episodes.note_frame(tr_bounce, 50_000);

    // 5. Genuine new content Table C -> accepted!
    let sig_c = FrameSignature::from_rgba(&table_c, w, h).unwrap();
    let tr_c = dedup.evaluate(&sig_c, 55_000);
    assert!(!tr_c.should_skip());
    dedup.commit_accepted(sig_c, 55_000);
    episodes.note_frame(tr_c, 55_000);

    let elapsed_ms = sig_start.elapsed().as_millis();
    let telem = dedup.telemetry();
    assert_eq!(telem.evaluated, 44);
    assert_eq!(telem.suppressed_static, 40);
    assert_eq!(telem.suppressed_recent_duplicate, 1);
    assert!(telem.dedup_ratio() > 0.90, "expected >90% dedup ratio on noisy session, got {}", telem.dedup_ratio());

    // 6. Brief glance at Feishu (<15s) keeps MemoWeave IDE episode alive!
    let glance = episodes.on_window_focus("Feishu.exe", "(4) 项目群", 60_000);
    assert!(matches!(glance, EpisodeDecision::HoldDuringGlance { .. }));
    let back = episodes.on_window_focus("Code.exe", "*kb_store.rs - MemoWeave - Visual Studio Code", 68_000);
    assert!(matches!(back, EpisodeDecision::Continue { resumed_after_glance: true, .. }));

    // 7. Sustained switch to WPS document (>15s) closes IDE episode and starts OfficeDoc episode!
    let hold_wps = episodes.on_window_focus("wps.exe", "Q4复盘.docx - WPS 文字", 75_000);
    assert!(matches!(hold_wps, EpisodeDecision::HoldDuringGlance { .. }));
    let trans_wps = episodes.on_window_focus("wps.exe", "Q4复盘.docx - WPS 文字", 92_000);
    match trans_wps {
        EpisodeDecision::Transition { closed, context, .. } => {
            let closed = closed.expect("IDE episode must close cleanly");
            assert_eq!(closed.context.kind, WorkContextKind::Ide);
            assert_eq!(closed.observed_frames, 44);
            assert_eq!(closed.deduped_frames, 41);
            assert_eq!(closed.stored_frames, 3);
            assert_eq!(context.kind, WorkContextKind::OfficeDoc);
            assert_eq!(context.topic_stem, "Q4复盘.docx");
        }
        other => panic!("expected Transition, got {other:?}"),
    }

    // Verify coalescer still honors explicit request immediately even when backed off
    coalescer.note_static_frame();
    coalescer.note_static_frame();
    coalescer.trigger(100_000, ChangeKind::ExplicitRequest).unwrap();
    assert_eq!(coalescer.due(100_000).unwrap(), Some(CaptureReason::ExplicitRequest));
    assert_eq!(coalescer.effective_fallback_ms(), 30_000);

    println!(
        "SCREEN_PERCEPTUAL_BENCH frames=44 dedup_ratio={:.3} elapsed_ms={} stored=3",
        telem.dedup_ratio(),
        elapsed_ms
    );
}
