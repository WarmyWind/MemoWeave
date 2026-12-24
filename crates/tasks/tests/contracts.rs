use memoweave_domain::calendar::CalendarResolution;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use memoweave_tasks::*;
#[test]
fn explicit_assignment_is_pending_without_inventing_acceptance() {
    let assigned = initial_disposition(true, true, true, false, Acceptance::Unknown).unwrap();
    assert_eq!(assigned.state, TaskState::Pending);
    assert_eq!(assigned.acceptance, Acceptance::Unknown);
    let accepted = initial_disposition(true, true, true, false, Acceptance::Accepted).unwrap();
    assert_eq!(accepted.state, TaskState::Pending);
    assert_eq!(accepted.acceptance, Acceptance::Accepted);
    let suggested = initial_disposition(false, true, true, false, Acceptance::Unknown).unwrap();
    assert_eq!(suggested.state, TaskState::AwaitingClarification);
    assert_eq!(suggested.acceptance, Acceptance::Unknown);
    assert!(initial_state(true, true, false, false).is_none());
    assert_eq!(
        initial_state(true, true, true, true),
        Some(TaskState::WaitingOthers)
    );
}
#[test]
fn opening_a_document_and_file_existence_do_not_complete_an_assignment() {
    for standard in [
        CompletionStandard::DraftReady,
        CompletionStandard::NewFileSaved,
        CompletionStandard::VerifiedDelivery,
        CompletionStandard::VerifiedAcceptance,
    ] {
        assert!(!completion_satisfied(
            &standard,
            &CompletionProof::ObservedOpening
        ));
        assert!(!completion_satisfied(
            &standard,
            &CompletionProof::FileExists
        ));
    }
    assert!(!completion_satisfied(
        &CompletionStandard::VerifiedAcceptance,
        &CompletionProof::VerifiedDelivery
    ));
    assert!(completion_satisfied(
        &CompletionStandard::NewFileSaved,
        &CompletionProof::VerifiedNewFile
    ));
}
#[test]
fn scope_owner_and_title_changes_keep_one_task_id_and_previous_requirements() {
    let id = EntityId::new();
    let task = Task {
        schema_version: 1,
        task_id: id,
        revision: RevisionRef {
            entity_id: id,
            revision_id: RevisionId::new(),
            number: 1,
        },
        title: "预算核对".into(),
        project: None,
        requester: None,
        assignee: None,
        explicit_assignment: true,
        acceptance: Acceptance::Unknown,
        state: TaskState::Pending,
        due_original: None,
        due: CalendarResolution::Unknown {
            reason: "not specified".into(),
        },
        requirements: vec!["核对原始依据".into()],
        dependencies: vec![],
        completion_standard: CompletionStandard::Unspecified,
        outcome_known: false,
        sources: vec![],
        use_scope: UseScope::LongTerm,
    };
    let revised = task
        .revised(
            Some("预算重新核对".into()),
            Some(EntityId::new()),
            Some(EntityId::new()),
        )
        .unwrap();
    assert_eq!(task.task_id, revised.task_id);
    assert_eq!(revised.revision.number, 2);
    assert_eq!(task.requirements, revised.requirements);
    assert_eq!(task.title, "预算核对");
}
