//! WGC capture worker loop with multi-signal perceptual deduplication, episode tracking,
//! streaming zero-allocation binary integrity checks, and sleep/wake clock anchor rotation.
use super::*;
use crate::desktop_audio::{ClockDriftDetector, MAX_CLOCK_ANCHOR_AGE_SECS};
use std::io::{ErrorKind, Read};

pub(super) struct ScreenGates {
    pub(super) capture: WorkGate,
    pub(super) processing: WorkGate,
}

/// Verifies `path` SHA-256 against `expected_hex` using a fixed 64 KiB stack buffer
/// (zero multi-MB heap `Vec<u8>` churn on every captured frame; identical byte integrity).
pub(super) fn verify_file_sha256_streaming(path: &Path, expected_hex: &str) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    format!("{:x}", hasher.finalize()) == expected_hex
}

pub(super) fn should_refresh_screen_clock(wake_jump: bool, anchor_age: Duration) -> bool {
    wake_jump || anchor_age >= Duration::from_secs(MAX_CLOCK_ANCHOR_AGE_SECS)
}

pub(super) fn run(
    window: Arc<NativeWindowSession>,
    binary: &Path,
    binary_sha: &str,
    mut identity: ScreenIdentity,
    sink: &ScreenSink,
    stop: &AtomicBool,
    gates: ScreenGates,
    episode_tracker: &Mutex<memoweave_capture_screen_windows::episode::ScreenEpisodeTracker>,
) -> Result<(), UiError> {
    let ScreenGates {
        capture: authority,
        processing,
    } = gates;
    let client = CaptureWorkerClient::new(binary.to_path_buf(), Duration::from_secs(5))
        .map_err(|_| failed())?;
    let admission = FrameAdmission::default();
    let mut slot = LatestFrameSlot::default();
    let mut coalescer = CaptureCoalescer::default();
    let start = Instant::now();
    let mut sequence = 0u64;
    let mut watch: Option<NativeWindowWatch> = None;
    let mut permit = None;
    let mut dedup = perceptual::PerceptualDeduplicator::default();
    // Use 60s suspend-gap threshold for the screen worker loop and re-anchor after blocking
    // `sink.process()` OCR so slow OCR never falsely flushes screen dedup/sessions while
    // genuine Windows S3/Modern Standby/S4 sleep always refreshes `identity.clock`.
    let mut clock_drift = ClockDriftDetector::with_max_tick_gap_ms(60_000);
    let mut anchor_refreshed_at = Instant::now();
    while !stop.load(Ordering::Acquire) && authority() {
        let now = start.elapsed().as_millis() as u64;
        let wake_jump = clock_drift.observe_now();
        if should_refresh_screen_clock(wake_jump, anchor_refreshed_at.elapsed()) {
            if let Ok(fresh) = clock_anchor(
                identity.clock.device_id,
                identity.clock.boot_id,
                identity.clock.at.original_timezone.clone(),
            ) {
                identity.clock = fresh;
                anchor_refreshed_at = Instant::now();
            }
            if wake_jump {
                dedup = perceptual::PerceptualDeduplicator::default();
                coalescer.pause();
                let _ = coalescer.resume(now);
                if let Some(c) = &sink.coalescer {
                    c.flush_screen();
                }
            }
        }
        if window.check_identity().is_err() {
            return if identity.auto_context.is_some() {
                Ok(())
            } else {
                Err(failed())
            };
        }
        let visible = window
            .visibility()
            .is_ok_and(|(v, _)| v == Visibility::Foreground);
        if !visible || permit.as_ref().is_some_and(|p| !admission.eligible(p)) {
            watch.take();
            let _ = admission.stop();
            permit = None;
            slot.stop();
            coalescer.pause();
            *sink.progress.state.lock().map_err(|_| failed())? = "waiting_window";
            if !visible {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        }
        if permit.is_none() {
            let p = admission
                .activate(window.identity().clone(), identity.epochs.clone())
                .map_err(|_| failed())?;
            match NativeWindowWatch::start(window.clone(), admission.clone(), p.clone()) {
                Ok(w) => watch = Some(w),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            }
            permit = Some(p);
            coalescer.resume(now).map_err(|_| failed())?;
            coalescer
                .trigger(now, ChangeKind::WindowChanged)
                .map_err(|_| failed())?;
        }
        if let Some(w) = &watch {
            while let Ok(event) = w.events.try_recv() {
                match event {
                    WindowSignal::Content | WindowSignal::Geometry => coalescer
                        .trigger(now, ChangeKind::Content)
                        .map_err(|_| failed())?,
                    WindowSignal::ScopeLost => {
                        coalescer.pause();
                        slot.stop();
                    }
                }
            }
        }
        let Some(p) = permit.as_ref() else { continue };
        *sink.progress.state.lock().map_err(|_| failed())? = "observing";
        if coalescer.due(now).map_err(|_| failed())?.is_some() {
            if !verify_file_sha256_streaming(binary, binary_sha) {
                return Err(failed());
            }
            let live = admission.clone();
            let ticket = p.clone();
            let parent = authority.clone();
            let exact = window.identity().clone();
            let captured = identity.epochs.clone();
            let gate: ScreenGate = Arc::new(move |w, e| {
                *w == exact && *e == captured && live.eligible(&ticket) && parent()
            });
            match client.capture(window.identity(), &identity.epochs, gate.clone(), stop) {
                Ok(image) => {
                    sink.progress.frames.fetch_add(1, Ordering::Relaxed);
                    // Foreground can change after the helper returns. Discard
                    // that frame and wait for a fresh permit on return.
                    let offered = match slot.offer(&admission, p.clone(), &image.png) {
                        Ok(value) => value,
                        Err(ScreenError::Revoked) => false,
                        Err(_) => return Err(failed()),
                    };
                    if offered && let Some(frame) = slot.take(&admission) {
                        let sig_opt = perceptual::FrameSignature::from_png(&image.png).ok();
                        let wall_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                        let transition = sig_opt.as_ref().map(|sig| dedup.evaluate(sig, now));
                        if let Some(tr) = transition {
                            if let Ok(mut tracker) = episode_tracker.try_lock() {
                                tracker.note_frame(tr, wall_ms);
                            }
                            if tr.should_skip() {
                                coalescer.note_static_frame();
                                let _ = slot.parsed(&admission, &frame);
                                continue;
                            }
                        }
                        let visual_delta = transition.is_none_or(|tr| tr.is_visual_delta());
                        sequence = sequence.checked_add(1).ok_or_else(failed)?;
                        *sink.progress.state.lock().map_err(|_| failed())? = "processing";
                        let process_result = sink.process(
                            &identity,
                            sequence,
                            &image,
                            processing.clone(),
                            visual_delta,
                        );
                        clock_drift.reset_baseline();
                        match process_result {
                            Ok(_) => {
                                if let Some(sig) = sig_opt {
                                    dedup.commit_accepted(sig, now);
                                }
                                coalescer.note_changed_frame();
                                let _ = slot.parsed(&admission, &frame);
                            }
                            Err(error) => {
                                if !stop.load(Ordering::Acquire) && authority() {
                                    sink.progress.failures.fetch_add(1, Ordering::Relaxed);
                                }
                                if CapacityError::blocked_capture(&error) {
                                    return Err(error);
                                }
                            }
                        }
                    }
                }
                Err(_) => {
                    if !stop.load(Ordering::Acquire) && authority() && admission.eligible(p) {
                        sink.progress.failures.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    watch.take();
    admission.stop().map_err(|_| failed())?;
    slot.stop();
    window.revoke().map_err(|_| failed())?;
    Ok(())
}
