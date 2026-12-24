use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn reindex(s: &EvidenceRef) -> LifecycleCommand {
    let mut c = deletion(s);
    c.action = LifecycleAction::Reindex;
    c
}
fn native_rows(db: &Storage) -> Vec<(String, String)> {
    db.read_view()
        .query(|c| {
            c.query_map(
                "SELECT revision_json,witnesses_json FROM mem_claim_revisions ORDER BY revision_id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap()
}
fn state_count(db: &Storage, usable: bool) -> i64 {
    db.read_view()
        .query(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM mem_revision_reassessments WHERE usable=?1",
                [usable],
                |r| r.get(0),
            )
        })
        .unwrap()
}
fn rule(memory: &MemoryRepository, sources: &SourceStore) -> (EvidenceRef, ScopedRuleView) {
    let command = RuleWrite {
        operation: RunId::new(),
        expected_revision: None,
        update: RuleUpdate::Set,
        scope: MeaningScope::General,
        value: RuleValue::Preference {
            key: "style".into(),
            instruction: "汇报先写结论并列依据".into(),
            condition: "生成汇报时".into(),
            task_type: Some("report".into()),
        },
        intent: LearningIntent::ExplicitFuturePreference,
        enabled: true,
        valid: BusinessValidity::Known {
            from: at(1),
            until: None,
        },
        known_at: at(12),
        use_scope: UseScope::LongTerm,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let proof = source(
        sources,
        &command.confirmation().unwrap(),
        12,
        UseScope::LongTerm,
    );
    let stored = memory.write_rule(command, proof.clone()).unwrap();
    (proof, stored)
}
#[test]
fn current_native_confirmation_and_scoped_rule_are_preserved_without_new_business_revision() {
    let dir = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup_all(dir.path());
    let memory = memory.with_lifecycle_authority(Arc::new(|_| true));
    let text = "明确用户确认：截止2026-11-20";
    let a = source(&sources, text, 10, UseScope::LongTerm);
    let old = memory
        .confirm_user(
            proposal(a.clone(), text, "2026-11-20", 10, UseScope::LongTerm),
            at(10),
        )
        .unwrap();
    let (proof, rule) = rule(&memory, &sources);
    let before = native_rows(&db);
    let mut c = reindex(&a);
    c.targets.push(proof.source);
    c.scope.allowed_sources = c.targets.clone();
    assert!(memory.capabilities().reassess);
    assert!(memory.apply(&c).unwrap().complete);
    assert_eq!(native_rows(&db), before);
    assert_eq!(state_count(&db, true), 2);
    assert_eq!(state_count(&db, false), 0);
    let current = memory
        .read_fact(&old.revision, &UseScope::LongTerm, false)
        .unwrap();
    assert_eq!(current.claim.body.origin, AssertionOrigin::UserStatement);
    assert!(current.claim.body.confirmed_by_user);
    assert_eq!(current.claim.revision, old.revision);
    let retained = memory
        .read_rule(&rule.fact.claim.revision, &UseScope::LongTerm, false)
        .unwrap();
    assert_eq!(retained.fact.claim.revision, rule.fact.claim.revision);
    assert!(retained.fact.claim.body.confirmed_by_user);
    let fresh = memory
        .confirm_user(
            proposal(a.clone(), text, "2026-11-20", 10, UseScope::LongTerm),
            at(13),
        )
        .unwrap();
    let seq = db.memory_seq().unwrap();
    memory.apply(&c).unwrap();
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert_eq!(state_count(&db, true), 2);
    assert!(
        memory
            .read_fact(&fresh.revision, &UseScope::LongTerm, false)
            .is_ok()
    );
    let mut conflict = c.clone();
    conflict.action = LifecycleAction::Delete;
    conflict.targets = vec![a.source.clone()];
    assert!(memory.apply(&conflict).is_err());
    assert!(
        memory
            .read_fact(&old.revision, &UseScope::LongTerm, false)
            .is_ok()
    );
    assert_eq!(db.memory_seq().unwrap(), seq);
    drop(memory);
    drop(sources);
    drop(db);
    let (db, _, cold) = setup_all(dir.path());
    let cold = cold.with_lifecycle_authority(Arc::new(|_| true));
    let seq = db.memory_seq().unwrap();
    cold.apply(&c).unwrap();
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert!(
        cold.read_fact(&fresh.revision, &UseScope::LongTerm, false)
            .is_ok()
    );
    println!(
        "MEM_REASSESS actual_sqlcipher=true controlled_user_confirmation=true native_business_rows_unchanged=true scoped_rule_preserved=true cold_replay_writes=0 conflict_ram_pollution=false"
    );
}
#[test]
fn stale_dependency_withdraws_whole_current_revision_but_keeps_explicit_history_and_new_confirmation()
 {
    let dir = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup_all(dir.path());
    let memory = memory.with_lifecycle_authority(Arc::new(|_| true));
    let a_text = "用户确认A：截止2026-11-20";
    let b_text = "独立确认B：截止2026-11-20";
    let a = source(&sources, a_text, 10, UseScope::LongTerm);
    let b = source(&sources, b_text, 10, UseScope::LongTerm);
    let mut p = proposal(a.clone(), a_text, "2026-11-20", 10, UseScope::LongTerm);
    p.candidate.evidence.push(b.clone());
    p.witnesses.push(FieldWitness {
        field: "deadline".into(),
        evidence: b.clone(),
        exact_quote: b_text.into(),
        literal_value: Some("2026-11-20".into()),
    });
    p.input_revisions.push(b.source_revision.clone());
    let old = memory.confirm_user(p, at(10)).unwrap();
    let next_text = "用户重新确认A：截止2026-11-25";
    let next = sources
        .publish_representation(
            &a.source,
            &a.source_revision,
            RepresentationView {
                source: a.source.clone(),
                revision: a.source_revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: next_text.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    // Prior generic support accepts B for the field while still carrying A's
    // stale dependency. Reassessment must withdraw this entire current DTO.
    assert_eq!(
        memory
            .query(&query(20, 20, UseScope::LongTerm))
            .unwrap()
            .len(),
        1
    );
    let before = native_rows(&db);
    let c = reindex(&a);
    memory.apply(&c).unwrap();
    assert_eq!(native_rows(&db), before);
    assert_eq!(state_count(&db, false), 1);
    assert!(
        memory
            .query(&query(20, 20, UseScope::LongTerm))
            .unwrap()
            .is_empty()
    );
    assert!(
        memory
            .read_fact(&old.revision, &UseScope::LongTerm, false)
            .is_err()
    );
    assert!(
        memory
            .read_fact(&old.revision, &UseScope::LongTerm, true)
            .unwrap()
            .claim
            .body
            .confirmed_by_user
    );
    let mut export = c.clone();
    export.action = LifecycleAction::Export;
    export.targets.push(b.source.clone());
    export.scope.allowed_sources = export.targets.clone();
    assert!(
        memory
            .export(&export, None, 128)
            .unwrap()
            .objects
            .is_empty()
    );
    let fresh_ref = EvidenceRef {
        source: next.source,
        source_revision: next.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: next_text.chars().count() as u32,
        },
    };
    let fresh = memory
        .confirm_user(
            proposal(fresh_ref, next_text, "2026-11-25", 10, UseScope::LongTerm),
            at(13),
        )
        .unwrap();
    assert!(fresh.body.confirmed_by_user);
    assert!(
        memory
            .read_fact(&fresh.revision, &UseScope::LongTerm, false)
            .is_ok()
    );
    println!(
        "MEM_STALE current_withdrawn=true no_silent_user_value_rewrite=true historical_explanation_preserved=true fresh_explicit_confirmation_valid=true"
    );
}
#[test]
fn reassessment_final_authority_loss_has_no_partial_proof_state_and_retry_works() {
    let dir = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup_all(dir.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let memory =
        memory.with_lifecycle_authority(Arc::new(move |_| n.fetch_add(1, Ordering::SeqCst) < 5));
    let text = "提交检查：截止2026-11-20";
    let a = source(&sources, text, 10, UseScope::LongTerm);
    let old = memory
        .confirm_user(
            proposal(a.clone(), text, "2026-11-20", 10, UseScope::LongTerm),
            at(10),
        )
        .unwrap();
    let c = reindex(&a);
    assert!(memory.apply(&c).is_err());
    assert!(calls.load(Ordering::SeqCst) >= 6);
    assert_eq!(state_count(&db, true), 0);
    assert_eq!(state_count(&db, false), 0);
    assert!(
        memory
            .read_fact(&old.revision, &UseScope::LongTerm, false)
            .is_ok()
    );
    let retry = MemoryRepository::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        sources.clone(),
        Arc::new(|_| true),
    )
    .unwrap()
    .with_lifecycle_authority(Arc::new(|_| true));
    assert!(retry.apply(&c).unwrap().complete);
    assert_eq!(state_count(&db, true), 1);
    let seq = db.memory_seq().unwrap();
    let mut invalid = c.clone();
    invalid.action = LifecycleAction::Export;
    invalid.operation_id = RunId::new();
    assert!(retry.apply(&invalid).is_err());
    invalid.action = LifecycleAction::Reindex;
    invalid.targets.clear();
    assert!(retry.apply(&invalid).is_err());
    assert_eq!(db.memory_seq().unwrap(), seq);
    let legacy = MemoryRepository::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        sources,
        Arc::new(|_| true),
    )
    .unwrap();
    assert!(!legacy.capabilities().reassess);
    assert!(legacy.apply(&reindex(&a)).is_err());
}
#[test]
fn actual_ing_transitive_dependency_is_rechecked_without_direct_memory_link_to_parent() {
    let dir = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup_all(dir.path());
    let memory = memory.with_lifecycle_authority(Arc::new(|_| true));
    let a = source(&sources, "父来源A：截止2026-11-20", 10, UseScope::LongTerm);
    let original = source(&sources, "受控派生B", 10, UseScope::LongTerm);
    let b_text = "派生来源B：截止2026-11-20";
    let b = sources
        .publish_representation(
            &original.source,
            &original.source_revision,
            RepresentationView {
                source: original.source.clone(),
                revision: original.source_revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: b_text.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![RepresentationExtension {
                    namespace: "controlled_dependency".into(),
                    schema_version: 1,
                    artifact: TextArtifact::Excerpt,
                    payload: serde_json::json!({"producer":"controlled"}),
                    dependencies: vec![a.clone()],
                }],
            },
            false,
        )
        .unwrap();
    let b_ref = EvidenceRef {
        source: b.source,
        source_revision: b.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: b_text.chars().count() as u32,
        },
    };
    let old = memory
        .confirm_user(
            proposal(b_ref, b_text, "2026-11-20", 10, UseScope::LongTerm),
            at(10),
        )
        .unwrap();
    let c = reindex(&a);
    assert_eq!(memory.inspect(&c).unwrap().len(), 1);
    memory.apply(&c).unwrap();
    assert_eq!(state_count(&db, true), 1);
    let old_a = sources.current(&a.source, &UseScope::LongTerm).unwrap();
    sources
        .publish_representation(
            &a.source,
            &old_a.revision,
            RepresentationView {
                source: a.source.clone(),
                revision: old_a.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: "父来源A：截止2026-11-25".into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    let mut fresh = c;
    fresh.operation_id = RunId::new();
    assert!(memory.apply(&fresh).unwrap().complete);
    assert_eq!(state_count(&db, false), 1);
    assert!(
        memory
            .read_fact(&old.revision, &UseScope::LongTerm, false)
            .is_err()
    );
}
#[test]
#[ignore = "independent debug proof-revalidation and current-query measurement"]
fn memory_reassessment_debug_storage_cost() {
    let dir = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup_all(dir.path());
    let memory = memory.with_lifecycle_authority(Arc::new(|_| true));
    let start = std::time::Instant::now();
    let mut refs = vec![];
    for i in 0..100 {
        let text = format!("受控用户确认{i}：截止2026-11-20");
        let a = source(&sources, &text, 10, UseScope::LongTerm);
        memory
            .confirm_user(
                proposal(a.clone(), &text, "2026-11-20", 10, UseScope::LongTerm),
                at(10),
            )
            .unwrap();
        refs.push(a);
    }
    let seed_ms = start.elapsed().as_secs_f64() * 1000.;
    let mut c = reindex(&refs[0]);
    c.targets = refs.iter().map(|r| r.source.clone()).collect();
    c.scope.allowed_sources = c.targets.clone();
    let before = native_rows(&db);
    let mut inspect = vec![];
    for _ in 0..30 {
        let start = std::time::Instant::now();
        assert_eq!(memory.inspect(&c).unwrap().len(), 100);
        inspect.push(start.elapsed().as_secs_f64() * 1000.);
    }
    let start = std::time::Instant::now();
    memory.apply(&c).unwrap();
    let reassess_ms = start.elapsed().as_secs_f64() * 1000.;
    assert_eq!(native_rows(&db), before);
    assert_eq!(state_count(&db, true), 100);
    let mut query_ms = vec![];
    for _ in 0..30 {
        let start = std::time::Instant::now();
        assert_eq!(
            memory
                .query(&query(20, 20, UseScope::LongTerm))
                .unwrap()
                .len(),
            100
        );
        query_ms.push(start.elapsed().as_secs_f64() * 1000.);
    }
    inspect.sort_by(f64::total_cmp);
    query_ms.sort_by(f64::total_cmp);
    println!(
        "MEM_REASSESS_PERF {}",
        serde_json::json!({"sources":100,"native_claims":100,"inspect_samples":30,"inspect_p50_ms":inspect[14],"inspect_p95_ms":inspect[28],"query_samples":30,"query_p50_ms":query_ms[14],"query_p95_ms":query_ms[28],"reassess_ms":reassess_ms,"seed_ms":seed_ms,"native_business_rows_changed":0,"profile":"debug","model_inference":false})
    );
}
