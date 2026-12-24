//! Real EXE/STO metadata. Impact and driver are explicit contract controls;
//! actual ING affected revisions are tested by the Root consumer separately.
use super::*;
use memoweave_domain::ports::*;
use memoweave_ingestion::{
    DependentTextImpact, DocumentUnit, EvidenceLocator, EvidenceRef, WorkTextExpiryScope,
};
fn input(source: SourceRef) -> ExecutionRequest {
    let mut request = common::request();
    request
        .context
        .evidence
        .push(memoweave_retrieval::SelectedEvidence {
            reference: EvidenceRef {
                source,
                source_revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                locator: EvidenceLocator::Text {
                    unit: DocumentUnit::UserStatement,
                    start_char: 0,
                    end_char: 10,
                },
            },
            exact_text: Some("authored lifecycle input".into()),
            canonical_group: "authored-direct-impact-control".into(),
            uncertainty: None,
        });
    request
}
fn source() -> SourceRef {
    SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    }
}
fn command(target: SourceRef, action: LifecycleAction) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            allowed_sources: vec![target.clone()],
            purpose: "execution-lifecycle-contract".into(),
        },
        targets: vec![target],
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}
fn port(s: &Setup, gate: ExecutionLifecycleGate) -> ExecutionLifecyclePort {
    ExecutionLifecyclePort::new(
        s.runtime.clone(),
        Arc::new(ArtifactStore::new(
            s.db.module_writer("EXE").unwrap(),
            s.db.read_view(),
            Arc::new(now),
        )),
        gate,
        Arc::new(|c, deps| Ok(deps.iter().any(|d| c.targets.contains(&d.source)))),
    )
}
fn count(s: &Setup, table: &str) -> i64 {
    s.db.read_view()
        .query(|c| c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}

#[test]
fn text_expiry_retires_only_matched_execution_proofs_and_leaves_the_saved_file() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(
        dir.path(),
        Arc::new(|r, _, _, _| DispatchOutcome::Draft(draft(r))),
    );
    let original = source();
    let descendant = source();
    let direct = input(original.clone());
    let affected = input(descendant.clone());
    let reference = &affected.context.evidence[0].reference;
    let mut transcript = input(descendant.clone());
    transcript.context.evidence[0].reference.source_revision = reference.source_revision.clone();
    transcript.context.evidence[0].reference.locator = EvidenceLocator::Text {
        unit: DocumentUnit::TranscriptSegment {
            segment_zero_based: 0,
        },
        start_char: 0,
        end_char: 10,
    };
    let mut raw = input(original.clone());
    raw.context.evidence[0].reference.locator = EvidenceLocator::Audio {
        start_sample: 0,
        end_sample: 16000,
        sample_rate: 16000,
        channel: 0,
    };
    raw.context.evidence[0].exact_text = None;
    let legacy_hit = input(descendant.clone());
    let legacy_unrelated = input(source());
    let older_independent = input(descendant.clone());
    for request in [
        &direct,
        &affected,
        &transcript,
        &raw,
        &legacy_hit,
        &legacy_unrelated,
        &older_independent,
    ] {
        s.runtime.prepare(request.clone()).unwrap();
    }

    let artifacts = Arc::new(ArtifactStore::new(
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(now),
    ));
    let output = dir.path().join("output");
    std::fs::create_dir(&output).unwrap();
    let root = BoundOutputRoot::register(direct.scope.output_root.clone(), &output).unwrap();
    let saved = artifacts
        .save(
            &direct,
            &draft(&direct),
            RunId::new(),
            OutputFormat::Markdown,
            &root,
            &|| true,
        )
        .unwrap();
    let path = output.join(&saved.receipt().leaf_name);
    let original_bytes = std::fs::read(&path).unwrap();
    assert_eq!(count(&s, "exe_artifacts"), 1);
    s.db.module_writer("EXE").unwrap().command(&CommandSpec {
        idempotency_key: "test:older-execution-dependency-records".into(),
        input_hash: "b".repeat(64), epochs: direct.scope.epochs.clone(), compare_and_swap: vec![],
    }, || Ok(()), |tx| {
        for id in [legacy_hit.run, legacy_unrelated.run] {
            tx.execute("UPDATE exe_runs SET metadata_json=json_remove(metadata_json,'$.dependencies') WHERE run_id=?1", [id.to_string()])?;
        }
        tx.execute("UPDATE exe_runs SET metadata_json=json_remove(metadata_json,'$.dependencies[0].locator') WHERE run_id=?1", [older_independent.run.to_string()])?;
        Ok(serde_json::json!(true))
    }).unwrap();
    let runtime = Arc::new(
        ExecutionRuntime::open_metadata(
            s.db.module_writer("EXE").unwrap(),
            s.db.read_view(),
            Arc::new(now),
            Arc::new(|_| {}),
        )
        .unwrap(),
    );
    let port = ExecutionLifecyclePort::new(
        runtime.clone(),
        artifacts,
        Arc::new(|_| false),
        Arc::new(|_, _| panic!("text expiry uses exact text impact")),
    );
    let impact = [DependentTextImpact {
        source: descendant,
        revision: reference.source_revision.clone(),
        transcript: false,
        excerpt: true,
    }];
    let targets = [(original, now().utc.timestamp_millis(), impact.as_slice())];
    let scope = WorkTextExpiryScope::new(&targets).unwrap();
    let hit =
        |source: &SourceRef, rev: Option<&RevisionRef>, locator: Option<&EvidenceLocator>| match (
            rev, locator,
        ) {
            (Some(rev), Some(locator)) => scope.affects_locator(source, rev, locator),
            _ => scope.may_affect(source, rev),
        };
    let seq = s.db.memory_seq().unwrap();
    let checks = std::cell::Cell::new(0);
    assert!(
        port.expire_text_if_due(direct.scope.epochs.clone(), hit, || {
            checks.set(checks.get() + 1);
            checks.get() < 3
        })
        .is_err()
    );
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(count(&s, "exe_retired_runs"), 0);
    port.expire_text_if_due(direct.scope.epochs.clone(), hit, || true)
        .unwrap();
    for removed in [direct.run, affected.run, legacy_hit.run] {
        assert!(runtime.inspect(removed).is_err());
    }
    for kept in [
        transcript.run,
        raw.run,
        legacy_unrelated.run,
        older_independent.run,
    ] {
        assert!(runtime.inspect(kept).is_ok());
    }
    assert_eq!(count(&s, "exe_source_denials"), 0);
    assert_eq!(count(&s, "exe_artifacts"), 0);
    assert_eq!(std::fs::read(path).unwrap(), original_bytes);
    let seq = s.db.memory_seq().unwrap();
    port.expire_text_if_due(direct.scope.epochs, hit, || true)
        .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
}

#[test]
fn expired_live_run_keeps_its_cleanup_pending_until_the_worker_returns() {
    let dir = tempfile::tempdir().unwrap();
    let entered = Arc::new(AtomicBool::new(false));
    let (return_worker, released) = std::sync::mpsc::channel();
    let e = entered.clone();
    let released = Mutex::new(released);
    let s = Setup::new(
        dir.path(),
        Arc::new(move |_, _, cancel, _| {
            e.store(true, Ordering::Release);
            released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            assert!(cancel.load(Ordering::Acquire));
            DispatchOutcome::StoppedAcknowledged
        }),
    );
    let target = source();
    let request = input(target.clone());
    s.runtime.prepare(request.clone()).unwrap();
    let cancelled = s.runtime.cancellation(request.run).unwrap();
    let runtime = s.runtime.clone();
    let worker = std::thread::spawn(move || runtime.start(request.run));
    let start = Instant::now();
    while !entered.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) {
        std::thread::yield_now();
    }
    assert!(entered.load(Ordering::Acquire));
    let port = port(&s, Arc::new(|_| true));
    let hit =
        |src: &SourceRef, _: Option<&RevisionRef>, _: Option<&EvidenceLocator>| *src == target;
    assert!(matches!(
        port.expire_text_if_due(request.scope.epochs.clone(), hit, || true),
        Err(ExecutionError::Unavailable)
    ));
    assert!(cancelled.load(Ordering::Acquire));
    assert!(s.runtime.collect(request.run).is_err());
    assert_eq!(count(&s, "exe_runs"), 1);
    return_worker.send(()).unwrap();
    worker.join().unwrap().unwrap();
    port.expire_text_if_due(request.scope.epochs, hit, || true)
        .unwrap();
    assert_eq!(count(&s, "exe_runs"), 0);
    assert!(s.runtime.inspect(request.run).is_err());
}

#[test]
fn cold_execution_metadata_is_cleanable_without_codex_probe_and_cannot_prepare_or_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    let s = Setup::new(
        dir.path(),
        Arc::new(move |r, _, _, _| {
            called.fetch_add(1, Ordering::SeqCst);
            DispatchOutcome::Draft(draft(r))
        }),
    );
    let source = source();
    let mut request = input(source.clone());
    request.scope.use_scope = UseScope::LongTerm;
    s.runtime.prepare(request.clone()).unwrap();
    assert_eq!(count(&s, "exe_runs"), 1);
    let cold = Arc::new(
        ExecutionRuntime::open_metadata(
            s.db.module_writer("EXE").unwrap(),
            s.db.read_view(),
            Arc::new(now),
            Arc::new(|_| {}),
        )
        .unwrap(),
    );
    let probe = cold.probe().unwrap();
    assert_eq!(probe.status, ProbeStatus::Unavailable);
    assert!(probe.backend.is_none());
    let seq = s.db.memory_seq().unwrap();
    assert!(matches!(
        cold.prepare(request.clone()),
        Err(ExecutionError::Unavailable)
    ));
    assert!(cold.start(request.run).is_err());
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let port = ExecutionLifecyclePort::new(
        cold,
        Arc::new(ArtifactStore::new(
            s.db.module_writer("EXE").unwrap(),
            s.db.read_view(),
            Arc::new(now),
        )),
        Arc::new(|_| true),
        Arc::new(|c, deps| Ok(deps.iter().any(|d| c.targets.contains(&d.source)))),
    );
    let c = command(source, LifecycleAction::Delete);
    assert!(port.capabilities().cleanup);
    assert_eq!(port.inspect(&c).unwrap().len(), 1);
    assert!(port.apply(&c).unwrap().complete);
    assert_eq!(count(&s, "exe_runs"), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let seq = s.db.memory_seq().unwrap();
    port.apply(&c).unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    println!(
        "EXE_METADATA actual_sqlcipher=true backend_ready=false prepare_denied=true dispatch_calls=0 old_run_retired=true replay_writes=0"
    );
}
#[test]
fn deleting_an_input_retires_its_run_without_dispatch_and_durable_denial_survives_reconstruction() {
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    let s = Setup::new(
        dir.path(),
        Arc::new(move |r, _, _, _| {
            called.fetch_add(1, Ordering::SeqCst);
            DispatchOutcome::Draft(draft(r))
        }),
    );
    let target = source();
    let request = input(target.clone());
    s.runtime.prepare(request.clone()).unwrap();
    let other = input(source()); // Different source must remain independent.
    s.runtime.prepare(other.clone()).unwrap();
    let p = port(&s, Arc::new(|_| true));
    let c = command(target, LifecycleAction::Delete);
    assert_eq!(p.inspect(&c).unwrap().len(), 1);
    assert!(p.apply(&c).unwrap().complete);
    assert!(p.apply(&c).unwrap().complete);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(s.runtime.prepare(request.clone()).is_err());
    assert!(s.runtime.collect(request.run).is_err());
    assert_eq!(
        s.runtime.inspect(other.run).unwrap().status,
        RunStatus::Prepared
    );
    assert_eq!(count(&s, "exe_retired_runs"), 1);
    assert_eq!(count(&s, "exe_source_denials"), 1);
    assert_eq!(count(&s, "exe_runs"), 1);
    let gate = Arc::new(|_: &ExecutionRequest, _: &[SourceRef]| true);
    let reopened = ExecutionRuntime::new(
        s.runtime.probe().unwrap(),
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        gate,
        Arc::new(|_, _| true),
        Arc::new(now),
        Arc::new(|r, _, _, _| DispatchOutcome::Draft(draft(r))),
        Arc::new(|_| {}),
    )
    .unwrap();
    assert!(reopened.prepare(request.clone()).is_err());
    let mut new = request;
    new.run = RunId::new();
    assert!(reopened.prepare(new).is_err());
}
#[test]
fn active_dispatch_stays_pending_until_it_returns_and_never_pretends_cleanup_joined() {
    let dir = tempfile::tempdir().unwrap();
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let e = entered.clone();
    let r = release.clone();
    let s = Setup::new(
        dir.path(),
        Arc::new(move |_, _, cancel, _| {
            e.store(true, Ordering::Release);
            let at = Instant::now();
            while !r.load(Ordering::Acquire) && at.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(cancel.load(Ordering::Acquire));
            DispatchOutcome::StoppedAcknowledged
        }),
    );
    let source = source();
    let request = input(source.clone());
    s.runtime.prepare(request.clone()).unwrap();
    let control = s.runtime.cancellation(request.run).unwrap();
    let runtime = s.runtime.clone();
    let run = request.run;
    let worker = std::thread::spawn(move || runtime.start(run));
    let at = Instant::now();
    while !entered.load(Ordering::Acquire) && at.elapsed() < Duration::from_secs(5) {
        std::thread::yield_now();
    }
    assert!(entered.load(Ordering::Acquire));
    let p = port(&s, Arc::new(|_| true));
    let c = command(source, LifecycleAction::Delete);
    let receipt = p.apply(&c).unwrap();
    assert!(!receipt.complete);
    assert_eq!(receipt.remaining, 1);
    assert!(control.load(Ordering::Acquire));
    assert!(s.runtime.collect(run).is_err());
    release.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
    assert!(p.apply(&c).unwrap().complete);
    assert_eq!(count(&s, "exe_runs"), 0);
    assert!(s.runtime.prepare(request).is_err());
}
#[test]
fn reindex_allows_only_a_fresh_run_and_conflicting_replay_cannot_deny_another_source() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(
        dir.path(),
        Arc::new(|r, _, _, _| DispatchOutcome::Draft(draft(r))),
    );
    let a = source();
    let b = source();
    let request = input(a.clone());
    s.runtime.prepare(request.clone()).unwrap();
    let p = port(&s, Arc::new(|_| true));
    let c = command(a, LifecycleAction::Reindex);
    p.apply(&c).unwrap();
    assert!(s.runtime.prepare(request.clone()).is_err());
    let mut fresh = request;
    fresh.run = RunId::new();
    assert!(s.runtime.prepare(fresh).is_ok());
    assert_eq!(count(&s, "exe_source_denials"), 0);
    let mut conflict = command(b.clone(), LifecycleAction::Delete);
    conflict.operation_id = c.operation_id;
    assert!(p.apply(&conflict).is_err());
    assert!(s.runtime.prepare(input(b)).is_ok());
}
#[test]
fn scope_actions_export_and_final_writer_authority_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(
        dir.path(),
        Arc::new(|r, _, _, _| DispatchOutcome::Draft(draft(r))),
    );
    let target = source();
    s.runtime.prepare(input(target.clone())).unwrap();
    let c = command(target.clone(), LifecycleAction::Delete);
    let p = port(&s, Arc::new(|_| true));
    let mut wrong = c.clone();
    wrong.scope.allowed_sources.clear();
    assert!(p.apply(&wrong).is_err());
    wrong = c.clone();
    wrong.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(p.apply(&wrong).is_err());
    assert!(p.export(&c, None, 128).is_err());
    let export = command(target, LifecycleAction::Export);
    assert!(p.export(&export, None, 128).unwrap().objects.is_empty());
    assert!(p.export(&export, Some("cursor"), 1).is_err());
    assert!(p.export(&export, None, 129).is_err());
    let checks = Arc::new(AtomicUsize::new(0));
    let checked = checks.clone();
    let denied = port(
        &s,
        Arc::new(move |_| checked.fetch_add(1, Ordering::SeqCst) == 0),
    );
    assert!(denied.apply(&c).is_err());
    assert_eq!(count(&s, "exe_retired_runs"), 0);
    assert_eq!(count(&s, "exe_source_denials"), 0);
    assert_eq!(count(&s, "exe_lifecycle_operations"), 0);
}
