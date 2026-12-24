use memoweave_domain::*;
use memoweave_storage::*;
use memoweave_understanding::import_analysis::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn open(path: &std::path::Path, allowed: Arc<AtomicBool>) -> (Storage, ImportAnalysisQueue) {
    let db = Storage::open(
        path.join("analysis.db"),
        DatabaseKey::from_bytes([29; 32]),
        &memoweave_app_runtime::schema::registry().unwrap(),
    )
    .unwrap();
    let queue = ImportAnalysisQueue::new(
        db.module_writer("UND").unwrap(),
        db.read_view(),
        Arc::new(move |_, _| allowed.load(Ordering::SeqCst)),
    );
    (db, queue)
}
fn source() -> (SourceRef, RevisionRef) {
    (
        SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
    )
}
#[test]
fn cold_recovery_keeps_success_and_only_retries_interrupted_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let batch = RunId::new();
    let item = RunId::new();
    let (s, r) = source();
    let (db, q) = open(temp.path(), allowed.clone());
    let row = q
        .enqueue(batch, item, s.clone(), r.clone(), &epochs())
        .unwrap();
    let running = q
        .transition(&row, AnalysisState::Running, None, &epochs())
        .unwrap();
    drop(q);
    drop(db);
    let (db, q) = open(temp.path(), allowed.clone());
    assert_eq!(q.batch(batch).unwrap(), vec![running.clone()]);
    let retry = q
        .transition(&running, AnalysisState::Queued, None, &epochs())
        .unwrap();
    assert_eq!(retry.attempt, 2);
    assert_ne!(retry.operation, running.operation);
    let active = q
        .transition(&retry, AnalysisState::Running, None, &epochs())
        .unwrap();
    let result = AnalysisResult {
        job: JobId::new(),
        processed_units: 1,
        skipped_units: 0,
        candidates: 0,
        processing_warnings: vec![],
        complete: true,
        elapsed_ms: 12,
    };
    let done = q
        .transition(&active, AnalysisState::Completed, Some(result), &epochs())
        .unwrap();
    drop(q);
    drop(db);
    let (_db, q) = open(temp.path(), allowed);
    assert_eq!(q.enqueue(batch, item, s, r, &epochs()).unwrap(), done);
    assert!(
        q.transition(&done, AnalysisState::Queued, None, &epochs())
            .is_err()
    );
}
#[test]
fn stale_completion_cannot_revive_cancelled_or_replaced_revision() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_db, q) = open(temp.path(), allowed);
    let batch = RunId::new();
    let item = RunId::new();
    let (s, r) = source();
    let queued = q
        .enqueue(batch, item, s.clone(), r.clone(), &epochs())
        .unwrap();
    let running = q
        .transition(&queued, AnalysisState::Running, None, &epochs())
        .unwrap();
    let cancelled = q
        .transition(&running, AnalysisState::Cancelled, None, &epochs())
        .unwrap();
    let result = AnalysisResult {
        job: JobId::new(),
        processed_units: 1,
        skipped_units: 0,
        candidates: 1,
        processing_warnings: vec![],
        complete: true,
        elapsed_ms: 1,
    };
    assert!(
        q.transition(&running, AnalysisState::Completed, Some(result), &epochs())
            .is_err()
    );
    assert!(
        q.transition(&cancelled, AnalysisState::Queued, None, &epochs())
            .is_err()
    );
    let newer = RevisionRef {
        revision_id: RevisionId::new(),
        number: 2,
        ..r
    };
    let next = q.enqueue(batch, item, s.clone(), newer, &epochs()).unwrap();
    assert_eq!(next.state, AnalysisState::Queued);
    assert!(next.result.is_none());
    assert!(
        q.enqueue(
            RunId::new(),
            item,
            s,
            next.source_revision.clone(),
            &epochs()
        )
        .is_err()
    );
}
#[test]
fn withdrawal_blocks_work_receipts_but_allows_content_free_cancel() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_db, q) = open(temp.path(), allowed.clone());
    let batch = RunId::new();
    let (s, r) = source();
    let row = q.enqueue(batch, RunId::new(), s, r, &epochs()).unwrap();
    let running = q
        .transition(&row, AnalysisState::Running, None, &epochs())
        .unwrap();
    allowed.store(false, Ordering::SeqCst);
    assert!(q.batch(batch).unwrap().is_empty());
    let result = AnalysisResult {
        job: JobId::new(),
        processed_units: 1,
        skipped_units: 0,
        candidates: 1,
        processing_warnings: vec![],
        complete: true,
        elapsed_ms: 1,
    };
    assert!(
        q.transition(&running, AnalysisState::Completed, Some(result), &epochs())
            .is_err()
    );
    let cancelled = q
        .transition(&running, AnalysisState::Cancelled, None, &epochs())
        .unwrap();
    allowed.store(true, Ordering::SeqCst);
    assert_eq!(q.batch(batch).unwrap(), vec![cancelled]);
}
#[test]
fn waiting_does_not_increment_attempt_and_skipped_units_cannot_be_complete() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_db, q) = open(temp.path(), allowed);
    let (s, r) = source();
    let row = q
        .enqueue(RunId::new(), RunId::new(), s, r, &epochs())
        .unwrap();
    let waiting = q
        .transition(&row, AnalysisState::WaitingModel, None, &epochs())
        .unwrap();
    assert_eq!(waiting.attempt, 1);
    assert_eq!(waiting.operation, row.operation);
    assert_eq!(
        q.transition(&waiting, AnalysisState::WaitingModel, None, &epochs())
            .unwrap(),
        waiting
    );
    let running = q
        .transition(&waiting, AnalysisState::Running, None, &epochs())
        .unwrap();
    let result = AnalysisResult {
        job: JobId::new(),
        processed_units: 1,
        skipped_units: 1,
        candidates: 0,
        processing_warnings: vec![],
        complete: true,
        elapsed_ms: 1,
    };
    assert!(
        q.transition(&running, AnalysisState::Completed, Some(result), &epochs())
            .is_err()
    );
}
