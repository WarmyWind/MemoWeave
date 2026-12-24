use memoweave_app_runtime::work_registry::*;
use memoweave_domain::RunId;
use memoweave_policy::UseScope;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

#[test]
fn cancellation_is_pending_until_actual_owner_returns_and_late_result_is_suppressed() {
    let work = RootWorkRegistry::new(1).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let owned = work.clone();
    let worker = std::thread::spawn(move || {
        owned.execute(UseScope::LongTerm, Arc::new(|| true), |permit| {
            ready_tx.send(permit.clone()).unwrap();
            release_rx.recv().unwrap();
            assert!(!permit.is_live());
            "late-result"
        })
    });
    let permit = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(work.active_count().unwrap(), 1);
    assert_eq!(
        work.cancel_all_and_wait(Duration::ZERO),
        Err(WorkError::Pending)
    );
    assert!(!permit.is_live());
    assert_eq!(work.active_count().unwrap(), 1);
    assert_eq!(
        work.execute(UseScope::LongTerm, Arc::new(|| true), |_| ()),
        Err(WorkError::Cancelled)
    );
    release_tx.send(()).unwrap();
    assert_eq!(worker.join().unwrap(), Err(WorkError::Cancelled));
    work.cancel_all_and_wait(Duration::from_secs(1)).unwrap();
    assert_eq!(work.active_count().unwrap(), 0);
    assert_eq!(
        work.execute(UseScope::LongTerm, Arc::new(|| true), |_| 42)
            .unwrap(),
        42
    );
}
#[test]
fn closing_a_run_waits_for_its_owner_and_never_reopens_or_cancels_independent_work() {
    let work = RootWorkRegistry::new(2).unwrap();
    let run = RunId::new();
    let (ready_tx, ready_rx) = mpsc::channel();
    let mut releases = vec![];
    let mut workers = vec![];
    for scope in [UseScope::RunOnly { run_id: run }, UseScope::LongTerm] {
        let (tx, rx) = mpsc::channel();
        let ready = ready_tx.clone();
        let registry = work.clone();
        releases.push(tx);
        workers.push(std::thread::spawn(move || {
            registry.execute(scope, Arc::new(|| true), |permit| {
                ready.send(permit).unwrap();
                rx.recv().unwrap();
                7
            })
        }));
    }
    let _one = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let _two = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(work.active_count().unwrap(), 2);
    assert_eq!(
        work.close_run_and_wait(run, Duration::ZERO),
        Err(WorkError::Pending)
    );
    releases[0].send(()).unwrap();
    assert_eq!(workers.remove(0).join().unwrap(), Err(WorkError::Cancelled));
    work.close_run_and_wait(run, Duration::from_secs(1))
        .unwrap();
    assert_eq!(work.active_count().unwrap(), 1);
    assert_eq!(
        work.execute(UseScope::RunOnly { run_id: run }, Arc::new(|| true), |_| ()),
        Err(WorkError::Cancelled)
    );
    releases[1].send(()).unwrap();
    assert_eq!(workers.remove(0).join().unwrap().unwrap(), 7);
}
#[test]
fn capacity_authority_loss_and_panicking_owner_do_not_leave_false_completion_or_leaked_entries() {
    assert!(RootWorkRegistry::new(0).is_err());
    let work = RootWorkRegistry::new(1).unwrap();
    assert_eq!(
        work.execute(UseScope::LongTerm, Arc::new(|| false), |_| ()),
        Err(WorkError::Cancelled)
    );
    let gate = Arc::new(AtomicBool::new(true));
    let input = gate.clone();
    assert_eq!(
        work.execute(
            UseScope::LongTerm,
            Arc::new(move || input.load(Ordering::Acquire)),
            |_| {
                gate.store(false, Ordering::Release);
                9
            }
        ),
        Err(WorkError::Cancelled)
    );
    assert_eq!(work.active_count().unwrap(), 0);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        work.execute(UseScope::LongTerm, Arc::new(|| true), |_| {
            panic!("controlled owned-work panic")
        })
    }));
    assert!(result.is_err());
    assert_eq!(work.active_count().unwrap(), 0);
    work.cancel_all_and_wait(Duration::ZERO).unwrap();
    work.execute(UseScope::LongTerm, Arc::new(|| true), |_| {
        assert_eq!(
            work.execute(UseScope::LongTerm, Arc::new(|| true), |_| ()),
            Err(WorkError::Capacity)
        );
    })
    .unwrap();
}
