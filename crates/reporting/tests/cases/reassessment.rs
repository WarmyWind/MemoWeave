use super::*;
use memoweave_domain::ports::*;
use std::sync::atomic::AtomicUsize;

fn command(a: &EvidenceRef) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Reindex,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: vec![a.source.clone()],
            purpose: "controlled-report-reassessment".into(),
        },
        targets: vec![a.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}

#[test]
fn report_text_expiry_preserves_independent_transcript_and_external_export() {
    let directory = tempfile::tempdir().unwrap();
    let target = Arc::new(std::sync::OnceLock::new());
    let elapsed = Arc::new(AtomicBool::new(false));
    let text_gate: SourceTextRetentionGate = {
        let (target, elapsed) = (target.clone(), elapsed.clone());
        Arc::new(move |record| {
            !elapsed.load(Ordering::SeqCst) || target.get() != Some(&record.source)
        })
    };
    let s = Setup::with_text_gate(directory.path(), text_gate.clone());
    let scope = UseScope::LongTerm;
    let parent_text = "REPORT_EXPIRED_PARENT 核对计划金额为1200元";
    let parent = authored_report_input(&s, scope.clone(), parent_text);
    target.set(parent.source.clone()).unwrap();
    let original = s.source(
        "独立保存的报告原件",
        OccurrenceTime::Known {
            at: at("2026-10-15T02:00:00Z"),
        },
        SourceKind::ImportedDocument,
        scope.clone(),
    );
    let expired_excerpt = "REPORT_EXPIRED_EXCERPT 计划金额为1500元";
    let independent_transcript = "REPORT_INDEPENDENT_TRANSCRIPT 计划金额为1800元";
    let speech = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let mixed = s
        .sources
        .publish_representation(
            &original.source,
            &original.source_revision,
            RepresentationView {
                source: original.source.clone(),
                revision: original.source_revision.clone(),
                units: vec![
                    ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: expired_excerpt.into(),
                        audio_range: None,
                    },
                    ParsedUnit {
                        unit: speech.clone(),
                        text: independent_transcript.into(),
                        audio_range: None,
                    },
                ],
                gaps: vec![],
                image_layout: None,
                audio_layout: Some(AudioLayout {
                    samples_per_channel: 16000,
                    sample_rate: 16000,
                    channels: 1,
                }),
                extensions: vec![RepresentationExtension {
                    namespace: "report_text_expiry".into(),
                    schema_version: 1,
                    artifact: TextArtifact::Excerpt,
                    payload: json!({"copy":expired_excerpt}),
                    dependencies: vec![parent.clone()],
                }],
            },
            false,
        )
        .unwrap();
    let reference = |unit, text: &str| EvidenceRef {
        source: mixed.source.clone(),
        source_revision: mixed.revision.clone(),
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let borrow = reference(DocumentUnit::Text, expired_excerpt);
    let speech = reference(speech, independent_transcript);
    for evidence in [&borrow, &speech] {
        s.adopt(
            evidence.clone(),
            None,
            None,
            scope.clone(),
            WorkStage::Planned,
            "unknown",
            None,
        );
    }
    let repo = report_repository(&s);
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    let id = EntityId::new();
    let prior = repo
        .create(
            &report_context(id, scope.clone(), 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
    let initial = serde_json::to_string(&prior.current().ast).unwrap();
    assert!(
        initial.contains(parent_text)
            && initial.contains(expired_excerpt)
            && initial.contains(independent_transcript)
    );
    let export = directory.path().join("independent-archive.md");
    let preserved = render_markdown(&prior.current().ast).unwrap().bytes;
    std::fs::write(&export, &preserved).unwrap();
    let old_revision = prior.current().revision.clone();
    elapsed.store(true, Ordering::SeqCst);
    assert!(repo.load(id, &scope, &epochs()).is_err());
    let deadline = at("2026-11-20T02:00:00Z").utc.timestamp_millis();
    let exact = |source: &SourceRef, end| {
        *source == parent.source && end == deadline && elapsed.load(Ordering::SeqCst)
    };
    s.sources
        .expire_text_if_due(&parent.source, deadline, epochs(), exact)
        .unwrap();
    let receipt = s
        .sources
        .expire_dependent_text_if_due(&parent.source, deadline, epochs(), exact)
        .unwrap();
    assert_eq!(receipt.affected.len(), 1);
    assert!(receipt.affected[0].matches_reference(&borrow));
    assert!(!receipt.affected[0].matches_reference(&speech));
    let affected = [(parent.source.clone(), deadline, receipt.affected.as_slice())];
    let seq = s.db.memory_seq().unwrap();
    let checks = std::cell::Cell::new(0);
    assert!(
        repo.expire_text_if_due(&affected, epochs(), || {
            checks.set(checks.get() + 1);
            checks.get() < 5
        })
        .is_err()
    );
    assert_eq!(checks.get(), 5);
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    let started = std::time::Instant::now();
    repo.expire_text_if_due(&affected, epochs(), || true)
        .unwrap();
    let cleanup_ms = started.elapsed().as_secs_f64() * 1000.0;
    let after = s.db.memory_seq().unwrap();
    repo.expire_text_if_due(&affected, epochs(), || true)
        .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), after);
    assert_eq!(
        s.sources.display_raw_bytes(&mixed.source, &scope).unwrap(),
        "独立保存的报告原件".as_bytes()
    );
    drop(repo);
    drop(engine);
    drop(s);
    let reopened = Setup::with_text_gate(directory.path(), text_gate);
    let cold = report_repository(&reopened);
    let revised = cold.load(id, &scope, &epochs()).unwrap();
    assert!(revised.version(&old_revision).is_err());
    assert_eq!(
        revised.current().check_state,
        ReportCheckState::NeedsRecheck
    );
    let text = serde_json::to_string(&revised.current().ast).unwrap();
    assert!(
        text.contains(independent_transcript)
            && !text.contains(parent_text)
            && !text.contains(expired_excerpt)
    );
    assert_eq!(std::fs::read(&export).unwrap(), preserved);
    let stored: String = reopened
        .db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT body_json FROM rpt_documents WHERE report_id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
        })
        .unwrap();
    assert!(!stored.contains("REPORT_EXPIRED_"));
    println!(
        "RPT_TEXT_EXPIRY direct_and_derived_removed=true independent_transcript_kept=true export_preserved=true raw_preserved=true rollback=true replay_writes=0 cold_reopen=true cleanup_ms={cleanup_ms:.3}"
    );
}
#[test]
fn reindex_withdraws_old_body_but_fresh_report_and_exact_replay_remain_valid() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let a = authored_report_input(
        &s,
        UseScope::LongTerm,
        "REASSESS_ALPHA：计划核对1200元，尚未完成。",
    );
    let b = authored_report_input(
        &s,
        UseScope::LongTerm,
        "REASSESS_BETA：计划核对1500元，尚未完成。",
    );
    let repo = report_repository(&s).with_lifecycle_authority(Arc::new(|_| true));
    assert!(repo.capabilities().reassess);
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    let id = EntityId::new();
    let old = repo
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
    let file = temp.path().join("independent-report.md");
    let bytes = render_markdown(&old.current().ast).unwrap().bytes;
    std::fs::write(&file, &bytes).unwrap();
    let c = command(&a);
    assert!(repo.apply(&c).unwrap().complete);
    let next = repo.load(id, &UseScope::LongTerm, &epochs()).unwrap();
    let text = serde_json::to_string(&next.current().ast).unwrap();
    assert!(!text.contains("REASSESS_ALPHA"));
    assert!(text.contains("REASSESS_BETA"));
    assert_eq!(next.current().check_state, ReportCheckState::NeedsRecheck);
    assert!(next.version(&old.current().revision).is_err());
    assert!(s.sources.resolve(&a, &UseScope::LongTerm).is_ok());
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    let fresh_id = EntityId::new();
    let fresh = repo
        .create(
            &report_context(fresh_id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T03:00:00Z"),
        )
        .unwrap();
    assert!(
        serde_json::to_string(&fresh.current().ast)
            .unwrap()
            .contains("REASSESS_ALPHA")
    );
    let seq = s.db.memory_seq().unwrap();
    repo.apply(&c).unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    let mut conflict = c.clone();
    conflict.action = LifecycleAction::Delete;
    conflict.targets = vec![b.source.clone()];
    conflict.scope.allowed_sources = conflict.targets.clone();
    assert!(repo.apply(&conflict).is_err());
    assert!(repo.load(fresh_id, &UseScope::LongTerm, &epochs()).is_ok());
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    let cold = report_repository(&s).with_lifecycle_authority(Arc::new(|_| true));
    cold.apply(&c).unwrap();
    assert!(cold.load(fresh_id, &UseScope::LongTerm, &epochs()).is_ok());
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    let mut export = c;
    export.action = LifecycleAction::Export;
    export.targets.push(b.source.clone());
    export.scope.allowed_sources = export.targets.clone();
    assert!(!cold.export(&export, None, 128).unwrap().objects.is_empty());
    println!(
        "RPT_REASSESS actual_sqlcipher=true authored_business_input=true managed_history_withdrawn=true independent_quote_retained=true permanent_source_denial=false fresh_report_valid=true cold_replay_writes=0 conflicting_replay_mutations=0 independent_file_preserved=true"
    );
}
#[test]
fn lifecycle_authority_is_checked_at_final_report_commit() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let a = authored_report_input(&s, UseScope::LongTerm, "FINAL_GATE_ALPHA：计划核对1200元。");
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let repo = report_repository(&s)
        .with_lifecycle_authority(Arc::new(move |_| n.fetch_add(1, Ordering::SeqCst) < 5));
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    let id = EntityId::new();
    let old = repo
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
    let c = command(&a);
    assert!(repo.apply(&c).is_err());
    assert!(calls.load(Ordering::SeqCst) >= 6);
    let current = repo.load(id, &UseScope::LongTerm, &epochs()).unwrap();
    assert_eq!(current.current().revision, old.current().revision);
    let done: bool =
        s.db.read_view()
            .query(|db| {
                db.query_row(
                    "SELECT complete FROM rpt_lifecycle_ops WHERE operation_id=?1",
                    [c.operation_id.to_string()],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert!(!done);
    let allowed = report_repository(&s).with_lifecycle_authority(Arc::new(|_| true));
    assert!(allowed.apply(&c).unwrap().complete);
    assert_eq!(
        allowed
            .load(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .current()
            .check_state,
        ReportCheckState::SourceWithdrawn
    );
    let legacy = report_repository(&s);
    assert!(!legacy.capabilities().reassess);
    assert!(legacy.apply(&command(&a)).is_err());
}
#[test]
#[ignore = "independent debug storage measurement; controlled report corpus"]
fn report_reassessment_debug_storage_cost() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let start = std::time::Instant::now();
    let a = authored_report_input(&s, UseScope::LongTerm, "性能受控来源A：计划核对1200元。");
    let _b = authored_report_input(&s, UseScope::LongTerm, "性能独立来源B：计划核对1500元。");
    let repo = report_repository(&s).with_lifecycle_authority(Arc::new(|_| true));
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    let mut ids = vec![];
    for _ in 0..100 {
        let id = EntityId::new();
        repo.create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
        ids.push(id);
    }
    let seed_ms = start.elapsed().as_secs_f64() * 1000.;
    let c = command(&a);
    let mut timings = vec![];
    for _ in 0..30 {
        let start = std::time::Instant::now();
        assert_eq!(repo.inspect(&c).unwrap().len(), 100);
        timings.push(start.elapsed().as_secs_f64() * 1000.);
    }
    timings.sort_by(f64::total_cmp);
    let start = std::time::Instant::now();
    repo.apply(&c).unwrap();
    let reassess_ms = start.elapsed().as_secs_f64() * 1000.;
    for id in ids {
        assert_eq!(
            repo.load(id, &UseScope::LongTerm, &epochs())
                .unwrap()
                .current()
                .check_state,
            ReportCheckState::NeedsRecheck
        );
    }
    println!(
        "RPT_REASSESS_PERF {}",
        serde_json::json!({"reports":100,"sources":2,"inspect_samples":30,"inspect_p50_ms":timings[14],"inspect_p95_ms":timings[28],"reassess_ms":reassess_ms,"seed_ms":seed_ms,"profile":"debug","model_inference":false})
    );
}
