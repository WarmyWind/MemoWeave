use super::*;
fn pending(s: &Setup, scope: UseScope) -> (AssignmentBatch, TaskCandidate) {
    let mut batch = s.batch(
        "主任说：明天请你核对灯塔预算。",
        "明天",
        ExtractionIntent::Assignment,
        scope.clone(),
    );
    batch.extraction.proposals[0].disposition = TaskDisposition::Review;
    batch.extraction.proposals[0]
        .review_reasons
        .push("explicit_background_review".into());
    let receipt = s.repo.adopt(batch.clone()).unwrap();
    let candidate = s
        .repo
        .review_candidate_input(receipt.items[0].candidate_id.unwrap(), &scope)
        .unwrap();
    (batch, candidate)
}
fn review(s: &Setup, c: &TaskCandidate, decision: CandidateDecision) -> CandidateReviewCommand {
    let intent = CandidateReviewIntent {
        operation: RunId::new(),
        actor: s.user,
        candidate: c.candidate_id,
        expected_sha256: candidate_fingerprint(c).unwrap(),
        use_scope: c.use_scope.clone(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        decision,
    };
    let confirmation = common::source(
        &s.sources,
        &candidate_review_confirmation(&intent),
        13,
        c.use_scope.clone(),
    );
    CandidateReviewCommand {
        intent,
        confirmation,
    }
}
#[test]
fn human_confirmation_is_atomic_preserves_evidence_and_does_not_claim_acceptance_or_completion() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), Arc::new(|_| true));
    let (batch, c) = pending(&s, UseScope::LongTerm);
    let command = review(&s, &c, CandidateDecision::ConfirmCurrentTask);
    let receipt = s
        .repo
        .review_candidate(command.clone(), Arc::new(|_| true))
        .unwrap();
    let task = s
        .repo
        .task(receipt.task.clone().unwrap().entity_id, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(s.count("tsk_tasks"), 1);
    assert_eq!(task.task.state, TaskState::Pending);
    assert_eq!(task.task.acceptance, Acceptance::Unknown);
    assert!(!task.task.outcome_known);
    assert_eq!(
        task.task.completion_standard,
        CompletionStandard::Unspecified
    );
    assert!(
        task.task.sources.contains(&command.confirmation)
            && task.task.sources.contains(&c.proposal.quote.evidence)
    );
    assert_eq!(task.task.title, c.proposal.goal.text);
    assert!(s.repo.candidates(&UseScope::LongTerm).unwrap().is_empty());
    let replay = s
        .repo
        .review_candidate(command, Arc::new(|_| true))
        .unwrap();
    assert_eq!(
        serde_json::to_value(replay).unwrap(),
        serde_json::to_value(&receipt).unwrap()
    );
    let mut next = batch;
    next.operation = RunId::new();
    s.repo.adopt(next).unwrap();
    assert!(s.repo.candidates(&UseScope::LongTerm).unwrap().is_empty());
    assert_eq!(s.count("tsk_tasks"), 1);
    assert!(
        s.repo
            .review_candidate_input(c.candidate_id, &UseScope::LongTerm)
            .unwrap()
            .resolution
            .is_some()
    );
}
#[test]
fn dismissal_survives_model_replay_and_reading_with_closed_gate_never_reapplies_it() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), Arc::new(|_| true));
    let (mut batch, c) = pending(&s, UseScope::LongTerm);
    let command = review(&s, &c, CandidateDecision::Dismiss);
    let receipt = s
        .repo
        .review_candidate(command.clone(), Arc::new(|_| true))
        .unwrap();
    assert!(receipt.task.is_none());
    batch.operation = RunId::new();
    s.repo.adopt(batch).unwrap();
    assert!(s.repo.candidates(&UseScope::LongTerm).unwrap().is_empty());
    assert_eq!(s.count("tsk_tasks"), 0);
    assert!(
        s.repo
            .review_candidate(command, Arc::new(|_| false))
            .is_err()
    );
    let competing = review(&s, &c, CandidateDecision::ConfirmCurrentTask);
    assert!(
        s.repo
            .review_candidate(competing, Arc::new(|_| true))
            .is_err()
    );
}
#[test]
fn stale_candidate_changed_command_and_transaction_revoke_leave_no_task_or_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), Arc::new(|_| true));
    let (_, c) = pending(&s, UseScope::LongTerm);
    let mut command = review(&s, &c, CandidateDecision::ConfirmCurrentTask);
    command.intent.expected_sha256 = "f".repeat(64);
    assert!(
        s.repo
            .review_candidate(command, Arc::new(|_| true))
            .is_err()
    );
    let mut altered = review(&s, &c, CandidateDecision::Dismiss);
    altered.intent.decision = CandidateDecision::ConfirmCurrentTask;
    assert!(
        s.repo
            .review_candidate(altered, Arc::new(|_| true))
            .is_err()
    );
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let command = review(&s, &c, CandidateDecision::ConfirmCurrentTask);
    assert!(
        s.repo
            .review_candidate(
                command,
                Arc::new(move |_| counter.fetch_add(1, Ordering::SeqCst) == 0)
            )
            .is_err()
    );
    assert!(calls.load(Ordering::SeqCst) >= 2);
    assert_eq!(s.count("tsk_tasks"), 0);
    assert!(
        s.repo
            .review_candidate_input(c.candidate_id, &UseScope::LongTerm)
            .unwrap()
            .resolution
            .is_none()
    );
}
#[test]
fn run_only_human_review_creates_no_long_term_task_rows_and_end_run_erases_decision() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), Arc::new(|_| true));
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let (_, c) = pending(&s, scope.clone());
    let before = s.db.memory_seq().unwrap();
    let command = review(&s, &c, CandidateDecision::ConfirmCurrentTask);
    let receipt = s
        .repo
        .review_candidate(command, Arc::new(|_| true))
        .unwrap();
    assert!(receipt.task.is_some());
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert_eq!(s.count("tsk_tasks"), 0);
    assert_eq!(s.repo.list(&scope, 0, 20).unwrap().len(), 1);
    assert!(
        s.repo
            .review_candidate_input(c.candidate_id, &UseScope::LongTerm)
            .is_err()
    );
    s.repo.end_run(run).unwrap();
    assert!(
        s.repo
            .review_candidate_input(c.candidate_id, &scope)
            .is_err()
    );
}

#[test]
fn queue_cursors_advance_past_unreadable_rows_and_resolved_candidates_without_omission() {
    for temporary in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let s = Setup::new(dir.path(), Arc::new(|_| true));
        let scope = if temporary {
            UseScope::RunOnly {
                run_id: RunId::new(),
            }
        } else {
            UseScope::LongTerm
        };
        let mut candidates = vec![];
        for _ in 0..17 {
            candidates.push(pending(&s, scope.clone()).1)
        }
        candidates.sort_by_key(|c| c.candidate_id);
        for c in &candidates[..4] {
            s.repo
                .review_candidate(
                    review(&s, c, CandidateDecision::Dismiss),
                    Arc::new(|_| true),
                )
                .unwrap();
        }
        for c in &candidates[4..7] {
            s.sources
                .set_lifecycle(&c.source.source, SourceLifecycle::Deleted)
                .unwrap();
        }
        let first = s.repo.candidate_queue_page(&scope, None, 3).unwrap();
        assert!(
            first.candidates.is_empty() && first.next.is_some(),
            "a denied full page must still permit forward progress"
        );
        let mut seen = vec![];
        let mut cursor = first.next;
        loop {
            let page = s.repo.candidate_queue_page(&scope, cursor, 3).unwrap();
            seen.extend(page.candidates.iter().map(|c| c.candidate_id));
            if page.next.is_none() {
                break;
            }
            assert_ne!(cursor, page.next);
            cursor = page.next;
        }
        assert_eq!(
            seen,
            candidates[7..]
                .iter()
                .map(|c| c.candidate_id)
                .collect::<Vec<_>>()
        );
        for c in &candidates[7..] {
            s.repo
                .review_candidate(
                    review(&s, c, CandidateDecision::ConfirmCurrentTask),
                    Arc::new(|_| true),
                )
                .unwrap();
        }
        let mut tasks = s.repo.list(&scope, 0, 100).unwrap();
        tasks.sort_by_key(|t| t.task.task_id);
        for t in &tasks[..3] {
            s.sources
                .set_lifecycle(&t.origins[0].source.source, SourceLifecycle::Deleted)
                .unwrap();
        }
        let first = s.repo.task_queue_page(&scope, None, 3).unwrap();
        assert!(first.tasks.is_empty() && first.next.is_some());
        let mut cursor = first.next;
        let mut seen = vec![];
        loop {
            let page = s.repo.task_queue_page(&scope, cursor, 3).unwrap();
            seen.extend(page.tasks.iter().map(|t| t.task.task_id));
            if page.next.is_none() {
                break;
            }
            assert_ne!(cursor, page.next);
            cursor = page.next;
        }
        assert_eq!(
            seen,
            tasks[3..]
                .iter()
                .map(|t| t.task.task_id)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_change_or_cancellation_candidate_without_a_bound_task_cannot_create_another_task() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), Arc::new(|_| true));
    for intent in [
        ExtractionIntent::ReviseDue,
        ExtractionIntent::Correction,
        ExtractionIntent::Cancel,
    ] {
        let (mut batch, _) = pending(&s, UseScope::LongTerm);
        batch.operation = RunId::new();
        batch.extraction.proposals[0].intent = intent;
        let receipt = s.repo.adopt(batch).unwrap();
        let c = s
            .repo
            .review_candidate_input(receipt.items[0].candidate_id.unwrap(), &UseScope::LongTerm)
            .unwrap();
        assert!(
            s.repo
                .review_candidate(
                    review(&s, &c, CandidateDecision::ConfirmCurrentTask),
                    Arc::new(|_| true)
                )
                .is_err()
        );
        assert_eq!(s.count("tsk_tasks"), 0);
        assert!(
            s.repo
                .review_candidate_input(c.candidate_id, &UseScope::LongTerm)
                .unwrap()
                .resolution
                .is_none()
        );
    }
}
