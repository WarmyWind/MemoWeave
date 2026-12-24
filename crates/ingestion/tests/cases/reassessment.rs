//! Actual ING/SQLCipher. Parsed bodies, state and authority are explicit controls.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;
#[test]
fn authorized_source_not_stored_locally_can_finish_local_cleanup_without_claiming_a_remote_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let existing = source(&store, "authored independent local source");
    let port = SourceLifecyclePort::new(Arc::new(store), Arc::new(|_| true));
    let mut c = command(&existing, false);
    c.targets[0].stream_id = StreamId::new();
    c.scope.allowed_sources = c.targets.clone();
    assert!(port.apply(&c).unwrap().complete);
    assert!(port.apply(&c).unwrap().complete);
    let local = db
        .read_view()
        .query(|db| {
            db.query_row("SELECT COUNT(*) FROM ing_sources", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(local, 1);
    c.operation_id = RunId::new();
    c.action = LifecycleAction::Reindex;
    assert!(port.apply(&c).is_err());
}
#[test]
fn reindex_rechecks_retained_evidence_and_invalidates_direct_and_transitive_processing_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let a = source(&store, "authored parent A");
    let b = source(&store, "authored original B");
    let independent = source(&store, "authored independent C");
    let current = store.current(&b.source, &UseScope::LongTerm).unwrap();
    let derived = publish(&store, &current, "authored derived A in B", vec![a.clone()]);
    for r in [&a, &derived, &independent] {
        store
            .mark_understood(&r.source, &r.source_revision)
            .unwrap();
    }
    let a_receipt = store
        .processing_receipt(&a.source, &UseScope::LongTerm)
        .unwrap();
    let b_receipt = store
        .processing_receipt(&derived.source, &UseScope::LongTerm)
        .unwrap();
    let c_receipt = store
        .processing_receipt(&independent.source, &UseScope::LongTerm)
        .unwrap();
    let store = Arc::new(store);
    let port = SourceLifecyclePort::new(store.clone(), Arc::new(|_| true));
    assert!(port.capabilities().reassess);
    assert!(!store.capabilities().reassess);
    let mut c = command(&a, false);
    c.action = LifecycleAction::Reindex;
    assert!(port.apply(&c).unwrap().complete);
    let seq = db.memory_seq().unwrap();
    assert!(port.apply(&c).unwrap().complete);
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert!(
        store
            .verify_processing_receipt(&a_receipt, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        store
            .verify_processing_receipt(&b_receipt, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        store
            .verify_processing_receipt(&c_receipt, &UseScope::LongTerm)
            .is_ok()
    );
    assert_eq!(
        store
            .current(&a.source, &UseScope::LongTerm)
            .unwrap()
            .revision,
        a.source_revision
    );
    assert_eq!(
        store
            .resolve(&a, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("authored parent A")
    );
    assert_eq!(
        store.raw_bytes(&a.source, &UseScope::LongTerm).unwrap(),
        b"authored parent A"
    );
    let raw = db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT snapshots_json FROM ing_reassessment_ops WHERE operation_id=?1",
                [c.operation_id.to_string()],
                |r| r.get::<_, String>(0),
            )
        })
        .unwrap();
    let snapshots: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(snapshots.as_array().unwrap().len(), 2);
    assert!(!raw.contains("authored parent A"));
    assert!(
        snapshots
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["source"] == serde_json::json!(derived.source)
                && s["representation_sha256"].is_null())
    );
    let mut conflict = c.clone();
    conflict.action = LifecycleAction::Delete;
    assert!(port.apply(&conflict).is_err());
    assert!(store.current(&a.source, &UseScope::LongTerm).is_ok());
}
#[test]
fn binary_exclusion_changes_native_availability_without_purging_retained_text_or_blob() {
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let r = source(&store, "authored retained text");
    let blob = db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT blob_json FROM ing_sources WHERE source_key=?1",
                [r.source.idempotency_key()],
                |r| r.get::<_, String>(0),
            )
        })
        .unwrap();
    let blob: BlobReceipt = serde_json::from_str(&blob).unwrap();
    let path = dir.path().join("blobs").join(blob.relative_path);
    let store = Arc::new(store);
    let port = SourceLifecyclePort::new(store.clone(), Arc::new(|_| true));
    let mut c = command(&r, true);
    c.action = LifecycleAction::Exclude;
    assert!(port.apply(&c).unwrap().complete);
    assert!(path.exists());
    assert!(store.raw_bytes(&r.source, &UseScope::LongTerm).is_err());
    assert_eq!(
        store
            .resolve(&r, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some("authored retained text")
    );
    let current = store.current(&r.source, &UseScope::LongTerm).unwrap();
    assert_eq!(current.lifecycle, SourceLifecycle::Active);
    assert_eq!(
        current.availability.raw,
        Availability::Unavailable {
            reason: UnavailableReason::Excluded
        }
    );
    let mut conflict = c.clone();
    conflict.action = LifecycleAction::Reindex;
    assert!(port.apply(&conflict).is_err());
    c.operation_id = RunId::new();
    c.action = LifecycleAction::Delete;
    assert!(port.apply(&c).unwrap().complete);
    assert!(!path.exists());
    assert!(store.resolve(&r, &UseScope::LongTerm).is_ok());
}
#[test]
fn scope_closed_run_and_final_writer_authority_cannot_be_bypassed() {
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let r = source(&store, "authored final authority");
    store
        .mark_understood(&r.source, &r.source_revision)
        .unwrap();
    let store = Arc::new(store);
    let gate = Arc::new(AtomicBool::new(true));
    let allowed = gate.clone();
    let port = SourceLifecyclePort::new(
        store.clone(),
        Arc::new(move |_| allowed.load(Ordering::Acquire)),
    );
    let mut c = command(&r, false);
    c.action = LifecycleAction::Reindex;
    let mut wrong = c.clone();
    wrong.scope.allowed_sources.clear();
    assert!(port.apply(&wrong).is_err());
    wrong = c.clone();
    wrong.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(port.apply(&wrong).is_err());
    gate.store(false, Ordering::Release);
    assert!(port.inspect(&c).is_err());
    gate.store(true, Ordering::Release);
    let checks = Arc::new(AtomicUsize::new(0));
    let checked = checks.clone();
    let denied = SourceLifecyclePort::new(
        store.clone(),
        Arc::new(move |_| checked.fetch_add(1, Ordering::SeqCst) < 2),
    );
    assert!(denied.apply(&c).is_err());
    assert!(
        checks.load(Ordering::SeqCst) >= 3,
        "fault must reach final writer authority, not an earlier SQL error"
    );
    assert_eq!(
        store
            .current(&r.source, &UseScope::LongTerm)
            .unwrap()
            .processing,
        ProcessingState::Understood
    );
    assert_eq!(
        db.read_view()
            .query(
                |db| db.query_row("SELECT COUNT(*) FROM ing_reassessment_ops", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    let mut temporary = store.current(&r.source, &UseScope::LongTerm).unwrap();
    temporary.source.stream_id = StreamId::new();
    temporary.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    temporary.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    temporary.purpose = ImportPurpose::ThisRun;
    let before = db.memory_seq().unwrap();
    let temporary = store
        .accept(temporary, b"authored final authority")
        .unwrap();
    let mut r1 = c;
    r1.operation_id = RunId::new();
    r1.targets = vec![temporary.source.clone()];
    r1.scope.allowed_sources = r1.targets.clone();
    assert!(port.apply(&r1).is_err());
    assert_eq!(db.memory_seq().unwrap(), before);
}
#[cfg(windows)]
#[test]
fn full_source_port_retains_actual_locked_blob_pending_then_finishes_the_same_operation() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let r = source(&store, "authored locked blob");
    let blob = db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT blob_json FROM ing_sources WHERE source_key=?1",
                [r.source.idempotency_key()],
                |r| r.get::<_, String>(0),
            )
        })
        .unwrap();
    let blob: BlobReceipt = serde_json::from_str(&blob).unwrap();
    let path = dir.path().join("blobs").join(blob.relative_path);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let port = SourceLifecyclePort::new(Arc::new(store), Arc::new(|_| true));
    let c = command(&r, false);
    let pending = port.apply(&c).unwrap();
    assert!(!pending.complete);
    assert_eq!(pending.remaining, 1);
    assert!(path.exists());
    drop(file);
    assert!(port.apply(&c).unwrap().complete);
    assert!(!path.exists());
}
#[test]
#[ignore = "isolated actual SQLCipher source metadata measurement; explicit invocation"]
fn actual_source_reassessment_metadata_performance() {
    let dir = tempfile::tempdir().unwrap();
    let (db, store) = setup(dir.path());
    let started = Instant::now();
    let mut targets = Vec::new();
    let mut first = None;
    for n in 0..100 {
        let r = source(&store, &format!("authored source reassessment record {n}"));
        store
            .mark_understood(&r.source, &r.source_revision)
            .unwrap();
        targets.push(r.source.clone());
        first.get_or_insert(r);
    }
    let seed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut c = command(&first.unwrap(), false);
    c.action = LifecycleAction::Reindex;
    c.targets = targets.clone();
    c.scope.allowed_sources = targets;
    let port = SourceLifecyclePort::new(Arc::new(store), Arc::new(|_| true));
    let mut samples = Vec::new();
    for _ in 0..30 {
        let at = Instant::now();
        assert_eq!(port.inspect(&c).unwrap().len(), 200);
        samples.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    let at = Instant::now();
    assert!(port.apply(&c).unwrap().complete);
    let reassess_ms = at.elapsed().as_secs_f64() * 1000.0;
    let pending=db.read_view().query(|db|db.query_row("SELECT COUNT(*) FROM ing_sources WHERE json_extract(current_json,'$.processing')='memory_pending'",[],|r|r.get::<_,i64>(0))).unwrap();
    assert_eq!(pending, 100);
    println!(
        "SOURCE_REASSESSMENT_PERF {}",
        serde_json::json!({"actual_sqlcipher":true,"model_called":false,"build":"debug","seed_sources":100,"seed_ms":seed_ms,"inspect_samples":30,"inspect_p50_ms":samples[14],"inspect_p95_ms":samples[28],"reassess_single_ms":reassess_ms,"memory_pending_sources":pending,"parser_rerun":false})
    );
}
