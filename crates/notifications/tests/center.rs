use memoweave_domain::RunId;
use memoweave_notifications::*;

fn notice(task: RunId) -> Notice {
    Notice {
        id: task,
        task,
        attempt: 1,
        sequence: 1,
        category: Category::Import,
        state: State::Queued,
        title: Title::ImportProcessing,
        completed: Some(0),
        total: Some(10),
        action: Some(Action::OpenImports),
        detail: None,
        read: false,
        dismissed: false,
    }
}

#[test]
fn ten_thousand_progress_events_are_one_notice_and_terminal_cannot_regress() {
    let mut c = Center::new(10).unwrap();
    let mut n = notice(RunId::new());
    for seq in 1..=10000 {
        n.sequence = seq;
        n.state = State::Running;
        c.publish(n.clone()).unwrap();
    }
    assert_eq!(c.snapshot().items.len(), 1);
    n.sequence += 1;
    n.state = State::Completed;
    n.completed = n.total;
    c.publish(n.clone()).unwrap();
    n.sequence += 1;
    n.state = State::Running;
    c.publish(n).unwrap();
    assert_eq!(c.snapshot().items[0].state, State::Completed);
}

#[test]
fn dismissed_failure_is_visible_on_new_attempt_and_old_attempt_cannot_replace_it() {
    let mut c = Center::new(10).unwrap();
    let mut n = notice(RunId::new());
    n.state = State::Failed;
    c.publish(n.clone()).unwrap();
    c.acknowledge(n.id, true).unwrap();
    assert!(c.snapshot().items.is_empty());
    n.attempt = 2;
    n.sequence = 1;
    n.state = State::Running;
    c.publish(n.clone()).unwrap();
    assert_eq!(c.snapshot().unread, 1);
    n.attempt = 1;
    n.sequence = 100;
    n.state = State::Completed;
    c.publish(n).unwrap();
    assert_eq!(c.snapshot().items[0].state, State::Running);
}

#[test]
fn bounded_capacity_exposes_omissions_and_does_not_replace_unread_failures() {
    let mut c = Center::new(2).unwrap();
    let mut failure = notice(RunId::new());
    failure.state = State::Failed;
    c.publish(failure.clone()).unwrap();
    c.publish(notice(RunId::new())).unwrap();
    c.publish(notice(RunId::new())).unwrap();
    let s = c.snapshot();
    assert_eq!(s.items.len(), 2);
    assert_eq!(s.omitted, 1);
    assert!(s.items.iter().any(|n| n.id == failure.id));
}

#[test]
fn read_success_is_evicted_before_new_work_and_unknown_ids_fail() {
    let mut c = Center::new(1).unwrap();
    let mut n = notice(RunId::new());
    n.state = State::Completed;
    c.publish(n.clone()).unwrap();
    c.acknowledge(n.id, true).unwrap();
    let fresh = notice(RunId::new());
    c.publish(fresh.clone()).unwrap();
    assert_eq!(c.snapshot().items[0].id, fresh.id);
    assert_eq!(
        c.acknowledge(n.id, false).unwrap_err(),
        NoticeError::NotFound
    );
}

#[test]
fn no_raw_error_or_credential_field_is_accepted_and_progress_is_validated() {
    let n = notice(RunId::new());
    let mut v = serde_json::to_value(&n).unwrap();
    v["raw_error"] = "secret-credential-canary".into();
    assert!(serde_json::from_value::<Notice>(v).is_err());
    let mut c = Center::new(10).unwrap();
    let mut bad = n;
    bad.completed = Some(11);
    assert_eq!(c.publish(bad).unwrap_err(), NoticeError::Invalid);
    assert!(Center::new(0).is_err());
}

#[test]
fn dismissed_running_work_can_stop_without_reopening_or_inventing_a_retry() {
    let mut center = Center::new(2).unwrap();
    let task = RunId::new();
    let mut n = notice(task);
    n.state = State::Running;
    center.publish(n.clone()).unwrap();
    center.acknowledge(task, true).unwrap();
    center.request_stop(task, true).unwrap();
    assert_eq!(center.state(task), Some(State::Cancelling));
    assert!(center.snapshot().items.is_empty());
    center.request_stop(task, false).unwrap();
    assert_eq!(center.state(task), Some(State::Cancelled));
    assert!(center.snapshot().items.is_empty());
    n.sequence = 100;
    center.publish(n).unwrap();
    assert_eq!(center.state(task), Some(State::Cancelled));
}

#[test]
fn concurrent_producers_under_one_owner_keep_two_hundred_tasks_independent() {
    let center = std::sync::Arc::new(std::sync::Mutex::new(Center::new(200).unwrap()));
    let joins: Vec<_> = (0..8)
        .map(|_| {
            let center = center.clone();
            std::thread::spawn(move || {
                for _ in 0..25 {
                    let mut n = notice(RunId::new());
                    for seq in 1..=50 {
                        n.sequence = seq;
                        n.state = if seq == 50 {
                            State::Completed
                        } else {
                            State::Running
                        };
                        center.lock().unwrap().publish(n.clone()).unwrap();
                    }
                }
            })
        })
        .collect();
    for j in joins {
        j.join().unwrap();
    }
    let s = center.lock().unwrap().snapshot();
    assert_eq!((s.items.len(), s.unread, s.omitted), (200, 200, 0));
    assert!(s.items.iter().all(|n| n.state == State::Completed));
}

#[test]
fn dismiss_resolved_clears_unread_fault_without_blocking_next_attempt() {
    let center = std::sync::Arc::new(std::sync::Mutex::new(Center::new(16).unwrap()));
    let task = RunId::new();
    let p1 = Producer::begin_with_detail(
        center.clone(),
        task,
        Category::System,
        Title::ModelUnavailable,
        Some(Action::OpenSettings),
        Some("语音识别组件初始化失败"),
    )
    .unwrap();
    p1.report(State::Failed, Some(Action::OpenSettings)).unwrap();
    let snap = center.lock().unwrap().snapshot();
    assert_eq!(snap.unread, 1);
    assert_eq!(snap.items[0].detail.as_deref(), Some("语音识别组件初始化失败"));

    assert!(center.lock().unwrap().dismiss_resolved(task));
    let rev = center.lock().unwrap().snapshot().revision;
    assert_eq!(center.lock().unwrap().snapshot().unread, 0);
    assert!(center.lock().unwrap().snapshot().items.is_empty());
    assert!(!center.lock().unwrap().dismiss_resolved(task));
    assert_eq!(center.lock().unwrap().snapshot().revision, rev);

    let p2 = Producer::begin_with_detail(
        center.clone(),
        task,
        Category::System,
        Title::ModelUnavailable,
        Some(Action::OpenSettings),
        Some("语音识别组件再次失败"),
    )
    .unwrap();
    p2.report(State::Failed, Some(Action::OpenSettings)).unwrap();
    let snap2 = center.lock().unwrap().snapshot();
    assert_eq!(snap2.unread, 1);
    assert_eq!(snap2.items[0].attempt, 2);
}
