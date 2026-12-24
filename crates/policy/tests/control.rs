use memoweave_policy::*;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

fn ack(intent: &ControlIntent, observed: ObservedState) -> ControlAck {
    ControlAck {
        controller_boot: intent.controller_boot,
        source_id: intent.source_id.clone(),
        version: intent.version,
        observed,
        error_key: None,
    }
}

#[test]
fn online_sources_confirm_and_offline_phone_remains_pending() {
    let mut book = ControlBook::default();
    for (id, local) in [("pc-mic", true), ("pc-window", true), ("phone-mic", false)] {
        book.register(id, local).unwrap();
    }
    for id in ["pc-mic", "pc-window", "phone-mic"] {
        book.issue(id, DesiredState::Active, 0).unwrap();
    }
    let intents = book.pause_all(100).unwrap();
    for intent in &intents {
        assert_eq!(
            book.source(&intent.source_id).unwrap().observed,
            ObservedState::Unknown
        );
        if intent.source_id != "phone-mic" {
            book.acknowledge(ack(intent, ObservedState::Paused), 120)
                .unwrap();
        }
    }
    assert!(!book.source("pc-mic").unwrap().pending());
    assert!(book.source("phone-mic").unwrap().pending());
    assert_eq!(
        book.source("phone-mic").unwrap().observed,
        ObservedState::Unknown
    );
}

#[test]
fn global_resume_does_not_enable_an_individually_stopped_source() {
    let mut book = ControlBook::default();
    book.register("selected", true).unwrap();
    book.register("off", true).unwrap();
    book.issue("selected", DesiredState::Active, 0).unwrap();
    assert_eq!(book.pause_all(1).unwrap().len(), 1);
    assert_eq!(book.resume_paused(2).unwrap().len(), 1);
    assert_eq!(book.source("off").unwrap().desired, DesiredState::Stopped);
}

#[test]
fn stopping_execution_does_not_change_capture_and_emergency_stop_is_explicit() {
    let mut book = ControlBook::default();
    book.register("pc", true).unwrap();
    book.issue("pc", DesiredState::Active, 0).unwrap();
    let run = memoweave_domain::RunId::new();
    let stop = book
        .global(GlobalControl::StopExecution { run_id: run }, 1)
        .unwrap();
    assert_eq!(stop.stop_run, Some(run));
    assert!(stop.capture_intents.is_empty());
    assert!(!stop.stop_all_execution);
    assert_eq!(book.source("pc").unwrap().desired, DesiredState::Active);
    let emergency = book.global(GlobalControl::EmergencyStop, 2).unwrap();
    assert!(emergency.stop_all_execution && emergency.block_new_processing);
    assert_eq!(book.source("pc").unwrap().desired, DesiredState::Stopped);
    assert!(book.source("pc").unwrap().pending());
}

#[test]
fn twenty_reverse_deliveries_cannot_revert_latest_target() {
    let mut book = ControlBook::default();
    book.register("pc", true).unwrap();
    for i in 0..20 {
        let pause = book.issue("pc", DesiredState::Paused, i * 10).unwrap();
        let resume = book.issue("pc", DesiredState::Active, i * 10 + 1).unwrap();
        assert!(
            book.acknowledge(ack(&resume, ObservedState::Active), i * 10 + 2)
                .unwrap()
        );
        assert!(
            !book
                .acknowledge(ack(&pause, ObservedState::Paused), i * 10 + 3)
                .unwrap()
        );
        assert_eq!(book.source("pc").unwrap().desired, DesiredState::Active);
        assert!(book.source("pc").unwrap().confirmed_active(i * 10 + 3));
    }
    assert_eq!(book.ignored_acks(), 20);
}

#[test]
fn heartbeat_expiry_and_restore_never_claim_active() {
    let mut book = ControlBook::default();
    book.register("pc", true).unwrap();
    let intent = book.issue("pc", DesiredState::Active, 0).unwrap();
    book.acknowledge(ack(&intent, ObservedState::Active), 1)
        .unwrap();
    assert_eq!(
        book.source("pc")
            .unwrap()
            .effective_observation(15_002, 15_000),
        ObservedState::Unknown
    );
    let mut restored = ControlBook::restore(book.all_sources().cloned().collect());
    assert_eq!(restored.source("pc").unwrap().desired, DesiredState::Active);
    assert!(!restored.source("pc").unwrap().confirmed_active(2));
    assert!(
        !restored
            .acknowledge(ack(&intent, ObservedState::Active), 3)
            .unwrap()
    );
}

#[test]
fn control_path_runs_while_model_queue_is_blocked() {
    let blocker = Arc::new((Mutex::new(false), Condvar::new()));
    let copy = blocker.clone();
    let model = std::thread::spawn(move || {
        let (lock, signal) = &*copy;
        let mut done = lock.lock().unwrap();
        while !*done {
            done = signal.wait(done).unwrap();
        }
    });
    let (send, receive) = mpsc::channel::<ControlIntent>();
    let (acked, results) = mpsc::channel();
    let control = std::thread::spawn(move || {
        for intent in receive {
            acked.send(ack(&intent, ObservedState::Paused)).unwrap();
        }
    });
    let mut book = ControlBook::default();
    book.register("local", true).unwrap();
    let mut times = vec![];
    for i in 0..100 {
        let start = Instant::now();
        let intent = book.issue("local", DesiredState::Paused, i).unwrap();
        send.send(intent).unwrap();
        let result = results.recv_timeout(Duration::from_secs(2)).unwrap();
        book.acknowledge(result, i + 1).unwrap();
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    assert!(times[94] <= 500.0);
    println!(
        "control_unit_p50_ms={}, control_unit_p95_ms={}",
        times[49], times[94]
    );
    drop(send);
    control.join().unwrap();
    let (lock, signal) = &*blocker;
    *lock.lock().unwrap() = true;
    signal.notify_all();
    model.join().unwrap();
}
