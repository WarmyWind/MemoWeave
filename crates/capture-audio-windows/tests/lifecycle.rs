#![cfg(windows)]
use memoweave_capture_audio_windows::{
    buffer::GapReason,
    lifecycle::*,
    native::{NativeStop, select_process},
    session::*,
    *,
};
use memoweave_domain::*;
use memoweave_policy::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    },
    time::{Duration, Instant},
};
fn intent(boot: BootId, version: u64, desired: DesiredState) -> ControlIntent {
    ControlIntent {
        controller_boot: boot,
        operation_id: RunId::new(),
        source_id: "actual-self-process".into(),
        version,
        desired,
        issued_at_ms: version,
    }
}
fn active(session: &mut CaptureLifecycle) {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let state = session.poll();
        if state
            .ack
            .is_some_and(|a| a.observed == ObservedState::Active)
        {
            return;
        }
        assert!(
            Instant::now() < until,
            "native active acknowledgement timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn inactive(session: &mut CaptureLifecycle) -> u128 {
    let now = Instant::now();
    loop {
        let state = session.poll();
        if let Some(ack) = state.ack
            && matches!(ack.observed, ObservedState::Paused | ObservedState::Stopped)
        {
            assert!(!state.native_input_open);
            assert!(state.input_stopped);
            let frames = state.frames;
            let seq = state.last_captured_sequence;
            let receipt = state.stop_receipt.unwrap();
            let report = session.last_report().unwrap();
            assert_eq!(Some(receipt.stream_id), state.stream_id);
            assert_eq!(Some(receipt.last_captured_sequence), seq);
            assert!(receipt.last_submitted_sequence <= receipt.last_captured_sequence);
            assert_eq!(receipt.native_stop, NativeStop::Stopped);
            assert!(receipt.stopped_at >= report.capture_started_at);
            assert!(receipt.stopped_at <= chrono::Utc::now());
            assert!(report.native_stop_succeeded);
            std::thread::sleep(Duration::from_millis(20));
            let after = session.poll();
            assert_eq!(after.frames, frames);
            assert_eq!(after.last_captured_sequence, seq);
            assert_eq!(after.stop_receipt.unwrap().stopped_at, receipt.stopped_at);
            return now.elapsed().as_micros();
        }
        assert!(
            now.elapsed() < Duration::from_secs(2),
            "physical native off ACK timed out"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_failed_open_reports_unavailable_after_join_without_claiming_an_active_input() {
    let boot = BootId::new();
    let mut session = CaptureLifecycle::new("actual-self-process".into(), boot).unwrap();
    let (tx, rx) = sync_channel(2);
    session
        .start(
            &intent(boot, 1, DesiredState::Active),
            AudioRoute::Microphone {
                endpoint_id: "MEMOWEAVE-INTENTIONALLY-NONEXISTENT-ENDPOINT".into(),
            },
            Arc::new(|_| true),
            tx,
        )
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let observation = session.poll();
        if observation.health == CaptureHealth::Unavailable {
            assert!(!observation.native_input_open && observation.input_stopped);
            assert!(observation.stop_receipt.is_none());
            assert!(matches!(
                observation.ack.unwrap().observed,
                ObservedState::Unavailable
            ));
            assert_eq!(observation.frames, 0);
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn pause_before_native_start_has_no_false_device_failure_or_stop_receipt() {
    let boot = BootId::new();
    let mut session = CaptureLifecycle::new("actual-self-process".into(), boot).unwrap();
    let (enter, entered) = sync_channel(1);
    let (release, released) = sync_channel(1);
    let released = std::sync::Mutex::new(released);
    let first = AtomicBool::new(true);
    let gate: CaptureGate = Arc::new(move |_| {
        if first.swap(false, Ordering::AcqRel) {
            return true;
        }
        enter.send(()).unwrap();
        released
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        false
    });
    let (tx, rx) = sync_channel(2);
    session
        .start(
            &intent(boot, 1, DesiredState::Active),
            AudioRoute::Microphone {
                endpoint_id: "MEMOWEAVE-INTENTIONALLY-NONEXISTENT-ENDPOINT".into(),
            },
            gate,
            tx,
        )
        .unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    session
        .control(&intent(boot, 2, DesiredState::Paused))
        .unwrap();
    release.send(()).unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let state = session.poll();
        if state.input_stopped {
            assert_eq!(state.health, CaptureHealth::NativeOff);
            assert_eq!(state.ack.unwrap().observed, ObservedState::Paused);
            assert!(state.stop_receipt.is_none());
            assert_eq!(state.frames, 0);
            assert!(rx.try_recv().is_err());
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "Explicit actual WASAPI on this silent test process, no microphone or OS lock operation"]
fn actual_pause_and_root_revocation_ten_rounds_each_have_physical_off_receipts() {
    let boot = BootId::new();
    let mut session = CaptureLifecycle::new("actual-self-process".into(), boot).unwrap();
    let mut streams = std::collections::BTreeSet::new();
    let mut times = Vec::new();
    let mut version = 1;
    for revoke in [false, true] {
        for _ in 0..10 {
            let route = select_process(std::process::id()).unwrap();
            let exact = route.clone();
            let permission = Arc::new(AtomicBool::new(true));
            let permit = permission.clone();
            let gate: CaptureGate =
                Arc::new(move |r| *r == exact && permit.load(Ordering::Acquire));
            let (tx, _rx) = sync_channel(2);
            let stream = session
                .start(
                    &intent(boot, version, DesiredState::Active),
                    route,
                    gate,
                    tx,
                )
                .unwrap();
            assert!(streams.insert(stream));
            version += 1;
            active(&mut session);
            std::thread::sleep(Duration::from_millis(70));
            let before = session.poll();
            assert!(matches!(
                before.health,
                CaptureHealth::Silent | CaptureHealth::Live
            ));
            assert!(before.frames > 0);
            if revoke {
                permission.store(false, Ordering::Release)
            } else {
                session
                    .control(&intent(boot, version, DesiredState::Paused))
                    .unwrap();
                version += 1;
            }
            times.push(inactive(&mut session));
            assert!(
                session
                    .control(&intent(boot, version - 1, DesiredState::Stopped))
                    .is_err()
            );
        }
    }
    println!(
        "WAC_LIFECYCLE actual_native=true pause_rounds=10 revoke_rounds=10 no_source_after_off_ack=true receipt_utc_and_sequences=true unique_streams={} stop_including_20ms_stability_max_us={}",
        streams.len(),
        times.into_iter().max().unwrap()
    );
}
#[test]
#[cfg(feature = "fault-injection")]
#[ignore = "Actual WTS registration and own-window message transport with simulated lock events; does NOT lock Windows"]
fn registered_session_window_stops_real_capture_on_ten_simulated_lock_events() {
    let guard = SessionGuard::start().unwrap();
    assert!(input_desktop_is_default());
    assert!(guard.signals.allowed());
    let boot = BootId::new();
    let mut session = CaptureLifecycle::new("actual-self-process".into(), boot).unwrap();
    let mut times = Vec::new();
    for index in 0..10 {
        let route = select_process(std::process::id()).unwrap();
        let exact = route.clone();
        let signals = guard.signals.clone();
        let gate: CaptureGate = Arc::new(move |r| *r == exact && signals.allowed());
        let (tx, _rx) = sync_channel(2);
        session
            .start(
                &intent(boot, index + 1, DesiredState::Active),
                route,
                gate,
                tx,
            )
            .unwrap();
        active(&mut session);
        let generation = guard.signals.generation();
        guard
            .inject_own_window_session_event_for_test(7, guard.own_session_id_for_test() + 1)
            .unwrap();
        std::thread::sleep(Duration::from_millis(15));
        assert!(guard.signals.allowed());
        assert_eq!(guard.signals.generation(), generation);
        guard
            .inject_own_window_session_event_for_test(7, guard.own_session_id_for_test())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while guard.signals.allowed() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        times.push(inactive(&mut session));
        guard
            .inject_own_window_session_event_for_test(8, guard.own_session_id_for_test())
            .unwrap();
        while !guard.signals.allowed() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!session.poll().native_input_open);
    }
    println!(
        "WAC_WTS actual_registration=true actual_native_stop=true own_window_injected_lock_rounds=10 wrong_session_ignored=true unlock_does_not_reopen=true actual_os_lock=false max_us={}",
        times.into_iter().max().unwrap()
    );
}
#[test]
#[ignore = "Temporarily switches to a test-owned Windows desktop, restores automatically; no workstation lock or microphone"]
fn actual_private_input_desktop_stops_capture_and_allows_explicit_restart() {
    use std::sync::{Condvar, Mutex};
    use windows::{Win32::System::StationsAndDesktops::*, core::PCWSTR};
    struct Desktops {
        original: usize,
        private: usize,
    }
    impl Desktops {
        fn restore(&self) {
            unsafe {
                let _ = SwitchDesktop(HDESK(self.original as *mut _));
            }
        }
    }
    impl Drop for Desktops {
        fn drop(&mut self) {
            unsafe {
                self.restore();
                let _ = CloseDesktop(HDESK(self.private as *mut _));
                let _ = CloseDesktop(HDESK(self.original as *mut _));
            }
        }
    }
    assert!(input_desktop_is_default());
    let guard = SessionGuard::start().unwrap();
    assert!(guard.signals.allowed());
    let original = unsafe {
        OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(DESKTOP_SWITCHDESKTOP.0 | DESKTOP_READOBJECTS.0),
        )
        .unwrap()
    };
    let name = format!("MemoWeave-Owned-Desktop-Test-{}\0", RunId::new())
        .encode_utf16()
        .collect::<Vec<_>>();
    let private = match unsafe {
        CreateDesktopW(
            PCWSTR(name.as_ptr()),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            DESKTOP_SWITCHDESKTOP.0 | DESKTOP_READOBJECTS.0 | DESKTOP_CREATEWINDOW.0,
            None,
        )
    } {
        Ok(handle) => handle,
        Err(error) => {
            unsafe {
                let _ = CloseDesktop(original);
            }
            panic!("test-owned desktop unavailable: {error}")
        }
    };
    let desktops = Arc::new(Desktops {
        original: original.0 as usize,
        private: private.0 as usize,
    });
    let mut latencies = Vec::new();
    let late_unlock_rounds = if cfg!(feature = "fault-injection") {
        1
    } else {
        0
    };
    for round in 0..3 + late_unlock_rounds {
        let boot = BootId::new();
        let mut session = CaptureLifecycle::new("actual-self-process".into(), boot).unwrap();
        let route = select_process(std::process::id()).unwrap();
        let capture_gate = || -> CaptureGate {
            let exact = route.clone();
            let signals = guard.signals.clone();
            let generation = signals.generation();
            Arc::new(move |r| {
                *r == exact && signals.allowed() && signals.generation() == generation
            })
        };
        let (tx, _rx) = sync_channel(2);
        session
            .start(
                &intent(boot, 1, DesiredState::Active),
                route.clone(),
                capture_gate(),
                tx,
            )
            .unwrap();
        active(&mut session);
        let generation = guard.signals.generation();
        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        let rescue_signal = signal.clone();
        let rescue_desktops = desktops.clone();
        let rescue = std::thread::spawn(move || {
            let (lock, wake) = &*rescue_signal;
            let done = lock.lock().unwrap();
            let _ = wake
                .wait_timeout_while(done, Duration::from_secs(2), |done| !*done)
                .unwrap();
            rescue_desktops.restore();
        });
        unsafe { SwitchDesktop(HDESK(desktops.private as *mut _)).unwrap() };
        assert!(!input_desktop_is_default());
        assert!(!guard.signals.allowed());
        latencies.push(inactive(&mut session));
        let started_on_private = if round == 3 {
            let started = SessionGuard::start().unwrap();
            assert!(!started.signals.allowed());
            #[cfg(feature = "fault-injection")]
            {
                use windows::Win32::UI::WindowsAndMessaging::{
                    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
                };
                for (event, next_generation) in [
                    (WTS_SESSION_LOCK, generation + 1),
                    (WTS_SESSION_UNLOCK, generation + 2),
                ] {
                    guard
                        .inject_own_window_session_event_for_test(
                            event,
                            guard.own_session_id_for_test(),
                        )
                        .unwrap();
                    let deadline = Instant::now() + Duration::from_millis(350);
                    while guard.signals.generation() != next_generation {
                        assert!(
                            Instant::now() < deadline,
                            "test session event was not received"
                        );
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    assert!(!input_desktop_is_default());
                    assert!(!guard.signals.allowed());
                }
            }
            Some(started)
        } else {
            None
        };
        desktops.restore();
        let (lock, wake) = &*signal;
        *lock.lock().unwrap() = true;
        wake.notify_one();
        rescue.join().unwrap();
        assert!(input_desktop_is_default());
        assert!(
            guard.signals.allowed(),
            "returning to Default after unlock must allow a new capture request"
        );
        if let Some(started) = started_on_private {
            assert!(
                started.signals.allowed(),
                "a guard started on a private desktop must recover when Default returns"
            );
        }
        assert_eq!(
            guard.signals.generation(),
            generation + if round == 3 { 2 } else { 0 },
        );
        let before = session.poll();
        assert!(!before.native_input_open);
        std::thread::sleep(Duration::from_millis(40));
        let after = session.poll();
        assert!(!after.native_input_open);
        assert_eq!(before.frames, after.frames);
        if round == 3 {
            let (tx, _rx) = sync_channel(2);
            let restarted = session
                .start(
                    &intent(boot, 2, DesiredState::Active),
                    route.clone(),
                    capture_gate(),
                    tx,
                )
                .unwrap();
            assert_ne!(Some(restarted), after.stream_id);
            active(&mut session);
            session
                .control(&intent(boot, 3, DesiredState::Stopped))
                .unwrap();
            inactive(&mut session);
        }
    }
    drop(desktops);
    assert!(input_desktop_is_default());
    println!(
        "WAC_DESKTOP private_desktop_switches_without_wts=3 unlock_before_default_rounds={late_unlock_rounds} actual_wasapi_stop=true default_restored=true automatic_reopen=false actual_workstation_lock=false max_stop_including_20ms_stability_us={}",
        latencies.into_iter().max().unwrap()
    );
}
#[test]
#[ignore = "Explicit own silent child process loopback and actual process termination, no ambient audio"]
fn ended_process_is_unavailable_while_silent_packets_are_healthy() {
    use std::os::windows::process::CommandExt;
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = Child(
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ])
            .creation_flags(0x08000000)
            .spawn()
            .unwrap(),
    );
    let boot = BootId::new();
    let route = select_process(child.0.id()).unwrap();
    let exact = route.clone();
    let gate: CaptureGate = Arc::new(move |r| *r == exact);
    let (tx, _rx) = sync_channel(2);
    let mut session = CaptureLifecycle::new("actual-self-process".into(), boot).unwrap();
    session
        .start(&intent(boot, 1, DesiredState::Active), route, gate, tx)
        .unwrap();
    active(&mut session);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(session.poll().health, CaptureHealth::Silent);
    let started = Instant::now();
    let killed_at = chrono::Utc::now();
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    loop {
        let state = session.poll();
        if state.health == CaptureHealth::Unavailable {
            assert!(!state.native_input_open && state.input_stopped);
            let receipt = state.stop_receipt.unwrap();
            assert!(receipt.stopped_at >= killed_at);
            assert_eq!(Some(receipt.stream_id), state.stream_id);
            let report = session.last_report().unwrap();
            assert!(matches!(report.stop_reason, pump::PumpStop::SourceEnded));
            assert!(
                report
                    .gaps
                    .iter()
                    .any(|gap| gap.reason == GapReason::InputLost
                        && Some(gap.first_frame) == report.captured_end_frame
                        && gap.end_frame.is_none())
            );
            assert!(
                report
                    .gaps
                    .iter()
                    .any(|gap| gap.reason == GapReason::StopBoundary
                        && gap.end_frame == report.captured_end_frame)
            );
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "WAC_PROCESS_END actual_child_terminated=true silent_not_failed=true native_stop_receipt=true open_ended_loss=true bounded_discarded_tail=true unavailable_ms={}",
        started.elapsed().as_millis()
    );
}
