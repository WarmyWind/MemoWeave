use memoweave_domain::RunId;
use memoweave_notifications::*;
use std::sync::{Arc, Mutex};

#[test]
fn cancellation_waits_for_acknowledgement_and_old_callbacks_cannot_revive_it() {
    let center = Arc::new(Mutex::new(Center::new(4).unwrap()));
    let task = RunId::new();
    let p = Producer::begin(
        center.clone(),
        task,
        Category::Agent,
        Title::AgentWorking,
        Some(Action::OpenConversation),
    )
    .unwrap();
    for state in [
        State::Running,
        State::WaitingApproval,
        State::Running,
        State::Cancelling,
        State::Running,
        State::Completed,
    ] {
        p.report(state, Some(Action::OpenConversation)).unwrap();
    }
    assert_eq!(
        center.lock().unwrap().snapshot().items[0].state,
        State::Cancelling
    );
    p.report(State::Cancelled, Some(Action::OpenConversation))
        .unwrap();
    let before = center.lock().unwrap().snapshot().revision;
    for state in [State::Running, State::Completed, State::Failed] {
        p.report(state, Some(Action::OpenConversation)).unwrap();
    }
    let snapshot = center.lock().unwrap().snapshot();
    assert_eq!(snapshot.revision, before);
    assert_eq!(snapshot.items[0].state, State::Cancelled);
    assert_eq!(snapshot.items[0].attempt, 1);
}

#[test]
fn only_a_new_native_attempt_can_retry_and_old_handle_cannot_replace_it() {
    let center = Arc::new(Mutex::new(Center::new(4).unwrap()));
    let task = RunId::new();
    let old = Producer::begin(
        center.clone(),
        task,
        Category::Transcription,
        Title::Transcribing,
        Some(Action::OpenImports),
    )
    .unwrap();
    let retry = Producer::begin(
        center.clone(),
        task,
        Category::Transcription,
        Title::Transcribing,
        Some(Action::OpenImports),
    )
    .unwrap();
    retry
        .report(State::Running, Some(Action::OpenImports))
        .unwrap();
    old.report(State::Failed, Some(Action::OpenSettings))
        .unwrap();
    let snapshot = center.lock().unwrap().snapshot();
    assert_eq!(snapshot.items.len(), 1);
    assert_eq!(snapshot.items[0].attempt, 2);
    assert_eq!(snapshot.items[0].state, State::Running);
    retry
        .report(State::Completed, Some(Action::OpenImports))
        .unwrap();
}

#[test]
fn unchanged_producer_state_does_not_rewrite_a_read_or_dismissed_notice() {
    let center = Arc::new(Mutex::new(Center::new(4).unwrap()));
    let task = RunId::new();
    let p = Producer::begin(
        center.clone(),
        task,
        Category::System,
        Title::ModelUnavailable,
        Some(Action::OpenSettings),
    )
    .unwrap();
    p.report(State::WaitingInput, Some(Action::OpenSettings))
        .unwrap();
    center.lock().unwrap().acknowledge(task, true).unwrap();
    let before = center.lock().unwrap().snapshot().revision;
    for _ in 0..100 {
        p.report(State::WaitingInput, Some(Action::OpenSettings))
            .unwrap();
    }
    let snapshot = center.lock().unwrap().snapshot();
    assert_eq!(snapshot.revision, before);
    assert!(snapshot.items.is_empty());
}
