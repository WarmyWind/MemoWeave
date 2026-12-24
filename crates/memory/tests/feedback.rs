mod common;
use common::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{feedback::*, *};
use memoweave_policy::UseScope;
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
fn project(memory: &MemoryRepository, name: &str) -> EntityId {
    let id = EntityId::new();
    memory
        .create_entity(
            Entity {
                id,
                kind: EntityKind::Project,
                name: name.into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    id
}
fn rule(project: EntityId, expression: &str, meaning: &str, scope: UseScope) -> RuleWrite {
    RuleWrite {
        operation: RunId::new(),
        expected_revision: None,
        update: RuleUpdate::Set,
        scope: MeaningScope::Scoped {
            project: Some(project),
            organization: None,
            person: None,
            audience: None,
        },
        value: RuleValue::Term {
            expression: expression.into(),
            meaning: meaning.into(),
        },
        intent: if matches!(scope, UseScope::RunOnly { .. }) {
            LearningIntent::ThisRun
        } else {
            LearningIntent::RememberDefinition
        },
        enabled: true,
        valid: BusinessValidity::Known {
            from: at(1),
            until: None,
        },
        known_at: at(12),
        use_scope: scope,
        epochs: epochs(),
    }
}
fn service(memory: Arc<MemoryRepository>, active: Arc<AtomicBool>) -> FeedbackService {
    let read = memory.clone();
    FeedbackService::new(
        memory,
        Arc::new(move |intent| {
            let mut allowed = match &intent.target {
                FeedbackTarget::Evidence { reference } => vec![reference.source.clone()],
                FeedbackTarget::Record { evidence, .. } | FeedbackTarget::NewRule { evidence } => {
                    evidence.iter().map(|e| e.source.clone()).collect()
                }
            };
            let mut impacts = vec![];
            let mut revision = 1;
            if let FeedbackTarget::Record {
                owner: FeedbackOwner::Mem,
                revision: expected,
                ..
            } = &intent.target
            {
                let fact = read.read_fact(expected, &intent.use_scope, false)?;
                if fact.head_revision != *expected {
                    return Err(MemoryError::Conflict);
                };
                revision = fact.head_revision.number;
                let sources = fact
                    .claim
                    .body
                    .evidence
                    .iter()
                    .map(|e| e.source.clone())
                    .collect::<Vec<_>>();
                for s in &sources {
                    if !allowed.contains(s) {
                        allowed.push(s.clone())
                    }
                }
                impacts.push(FeedbackImpact {
                    owner: FeedbackOwner::Mem,
                    revision: expected.clone(),
                    sources,
                    effect: FeedbackEffect::InvalidateContext,
                });
            }
            Ok(FeedbackSnapshot {
                stamp: FeedbackStamp {
                    revision,
                    epochs: epochs(),
                },
                allowed_sources: allowed,
                impacts,
            })
        }),
        Arc::new(move |intent, stamp| {
            active.load(Ordering::SeqCst) && intent.epochs == stamp.epochs
        }),
    )
}
fn prepare(
    service: &FeedbackService,
    sources: &SourceStore,
    command: &RuleWrite,
) -> (PreparedFeedback, EvidenceRef) {
    let confirmation = source(
        sources,
        &command.confirmation().unwrap(),
        12,
        command.use_scope.clone(),
    );
    let evidence = vec![confirmation.clone()];
    let target = command.expected_revision.as_ref().map_or_else(
        || FeedbackTarget::NewRule {
            evidence: evidence.clone(),
        },
        |revision| FeedbackTarget::Record {
            owner: FeedbackOwner::Mem,
            revision: revision.clone(),
            evidence: evidence.clone(),
        },
    );
    let intent = FeedbackIntent {
        operation: command.operation,
        kind: FeedbackKind::TermMeaning,
        target,
        change_sha256: feedback_payload_hash(command).unwrap(),
        use_scope: command.use_scope.clone(),
        epochs: command.epochs.clone(),
        known_at: command.known_at.clone(),
        meaning_scope: Some(command.scope.clone()),
        explicit_general_scope: false,
    };
    (service.prepare(intent).unwrap(), confirmation)
}
#[test]
fn twenty_actual_scoped_corrections_survive_reopen_reject_old_extraction_and_undo_only_selected_scope()
 {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let memory = Arc::new(memory);
    let a = project(&memory, "灯塔");
    let b = project(&memory, "青禾");
    let feedback = service(memory.clone(), Arc::new(AtomicBool::new(true)));
    let mut saved = vec![];
    for index in 0..10 {
        for (project, label) in [(a, "评审材料"), (b, "安装程序")] {
            let expression = format!("专用术语{index}");
            let initial = rule(project, &expression, "旧解释", UseScope::LongTerm);
            let proof = source(
                &sources,
                &initial.confirmation().unwrap(),
                12,
                UseScope::LongTerm,
            );
            let old = memory.write_rule(initial.clone(), proof).unwrap();
            let mut change = initial;
            change.operation = RunId::new();
            change.expected_revision = Some(old.fact.head_revision);
            change.update = RuleUpdate::Correct;
            change.value = RuleValue::Term {
                expression: expression.clone(),
                meaning: format!("{label}{index}"),
            };
            let (prepared, proof) = prepare(&feedback, &sources, &change);
            assert_eq!(prepared.preview().owner, FeedbackOwner::Mem);
            assert_eq!(prepared.preview().snapshot.impacts.len(), 1);
            let corrected = feedback
                .apply_rule(&prepared, change, proof.clone())
                .unwrap();
            for _ in 0..10 {
                let mut old_model = proposal(
                    proof.clone(),
                    &sources
                        .resolve(&proof, &UseScope::LongTerm)
                        .unwrap()
                        .exact_text
                        .unwrap(),
                    "2026-11-20",
                    1,
                    UseScope::LongTerm,
                );
                old_model.candidate.predicate = RULE_PREDICATE.into();
                old_model.candidate.origin = AssertionOrigin::ModelSuggestion;
                old_model.candidate.confirmed_by_user = false;
                old_model.producer_identity = "controlled-old-extraction".into();
                assert!(matches!(
                    memory.submit_model(old_model, "controlled-old-extraction", at(13)),
                    Err(MemoryError::ReviewRequired)
                ))
            }
            saved.push((
                project,
                expression,
                format!("{label}{index}"),
                corrected.fact.head_revision,
            ));
        }
    }
    drop(feedback);
    drop(memory);
    drop(sources);
    drop(db);
    let (_, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let memory = Arc::new(memory);
    let feedback = service(memory.clone(), Arc::new(AtomicBool::new(true)));
    for (project, expression, meaning, _) in &saved {
        let found = memory
            .lookup_term(
                expression,
                &RuleContext {
                    project: Some(*project),
                    ..Default::default()
                },
                at(13),
                at(13),
                &UseScope::LongTerm,
            )
            .unwrap();
        assert_eq!(found.meanings.len(), 1);
        assert!(
            matches!(&found.meanings[0].command.value,RuleValue::Term{meaning:actual,..} if actual==meaning)
        );
        assert!(
            memory
                .lookup_term(
                    expression,
                    &RuleContext::default(),
                    at(13),
                    at(13),
                    &UseScope::LongTerm
                )
                .unwrap()
                .meanings
                .is_empty()
        )
    }
    let undo = memory
        .preview_rule_undo(&saved[0].3, &UseScope::LongTerm, at(13), epochs())
        .unwrap();
    let (prepared, proof) = prepare(&feedback, &sources, &undo);
    feedback.apply_rule(&prepared, undo, proof).unwrap();
    let query = |project| {
        memory
            .lookup_term(
                "专用术语0",
                &RuleContext {
                    project: Some(project),
                    ..Default::default()
                },
                at(14),
                at(14),
                &UseScope::LongTerm,
            )
            .unwrap()
    };
    assert!(
        matches!(&query(a).meanings[0].command.value,RuleValue::Term{meaning,..} if meaning=="旧解释")
    );
    assert!(
        matches!(&query(b).meanings[0].command.value,RuleValue::Term{meaning,..} if meaning=="安装程序0")
    );
    println!(
        "MEM_FEEDBACK actual_sqlcipher=true corrected_scoped=20 reopened_reuse=20 wrong_scope_reuse=0 old_model_attempts=200 overwritten=0 undo_one_scope=true"
    );
}
#[test]
fn stale_payload_cancelled_context_and_implicit_global_learning_cannot_write() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let memory = Arc::new(memory);
    let a = project(&memory, "灯塔");
    let active = Arc::new(AtomicBool::new(true));
    let feedback = service(memory.clone(), active.clone());
    let command = rule(a, "灰度包", "评审材料", UseScope::LongTerm);
    let (prepared, proof) = prepare(&feedback, &sources, &command);
    let before = db.memory_seq().unwrap();
    let mut tampered = command.clone();
    tampered.value = RuleValue::Term {
        expression: "灰度包".into(),
        meaning: "未经确认的其他值".into(),
    };
    assert!(
        feedback
            .apply_rule(&prepared, tampered, proof.clone())
            .is_err()
    );
    assert_eq!(db.memory_seq().unwrap(), before);
    active.store(false, Ordering::SeqCst);
    assert!(
        feedback
            .apply_rule(&prepared, command.clone(), proof.clone())
            .is_err()
    );
    assert_eq!(db.memory_seq().unwrap(), before);
    active.store(true, Ordering::SeqCst);
    let current = feedback
        .apply_rule(&prepared, command.clone(), proof)
        .unwrap();
    let mut edit = command;
    edit.operation = RunId::new();
    edit.expected_revision = Some(current.fact.head_revision);
    edit.update = RuleUpdate::Correct;
    edit.value = RuleValue::Term {
        expression: "灰度包".into(),
        meaning: "新解释".into(),
    };
    let (prepared, proof) = prepare(&feedback, &sources, &edit);
    let mut newer = edit.clone();
    newer.operation = RunId::new();
    let other = source(
        &sources,
        &newer.confirmation().unwrap(),
        12,
        UseScope::LongTerm,
    );
    memory.write_rule(newer, other).unwrap();
    assert!(matches!(
        feedback.apply_rule(&prepared, edit, proof),
        Err(MemoryError::Conflict)
    ));
    let mut global = rule(a, "灰度包", "全局解释", UseScope::LongTerm);
    global.scope = MeaningScope::General;
    let confirmation = source(
        &sources,
        &global.confirmation().unwrap(),
        12,
        UseScope::LongTerm,
    );
    let intent = FeedbackIntent {
        operation: global.operation,
        kind: FeedbackKind::TermMeaning,
        target: FeedbackTarget::NewRule {
            evidence: vec![confirmation],
        },
        change_sha256: feedback_payload_hash(&global).unwrap(),
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
        known_at: global.known_at,
        meaning_scope: Some(MeaningScope::General),
        explicit_general_scope: false,
    };
    assert!(matches!(
        feedback.prepare(intent),
        Err(MemoryError::ReviewRequired)
    ));
}
#[test]
fn run_only_feedback_stays_volatile_and_closed_root_gate_blocks_reapplication() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let memory = Arc::new(memory);
    let a = project(&memory, "灯塔");
    let active = Arc::new(AtomicBool::new(true));
    let feedback = service(memory.clone(), active.clone());
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let command = rule(a, "灰度包", "仅本次含义", scope.clone());
    let (prepared, proof) = prepare(&feedback, &sources, &command);
    let before = db.memory_seq().unwrap();
    feedback
        .apply_rule(&prepared, command.clone(), proof.clone())
        .unwrap();
    assert_eq!(db.memory_seq().unwrap(), before);
    active.store(false, Ordering::SeqCst);
    memory.end_run(run).unwrap();
    assert!(feedback.apply_rule(&prepared, command, proof).is_err());
    assert_eq!(db.memory_seq().unwrap(), before);
    assert!(
        memory
            .lookup_term(
                "灰度包",
                &RuleContext {
                    project: Some(a),
                    ..Default::default()
                },
                at(13),
                at(13),
                &scope
            )
            .unwrap()
            .meanings
            .is_empty()
    );
}

#[test]
fn fact_correction_and_real_business_change_keep_distinct_business_and_known_times() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let memory = Arc::new(memory);
    let feedback = service(memory.clone(), Arc::new(AtomicBool::new(true)));
    let text = "确认截止2026-11-20";
    let first = memory
        .confirm_user(
            proposal(
                source(&sources, text, 10, UseScope::LongTerm),
                text,
                "2026-11-20",
                10,
                UseScope::LongTerm,
            ),
            at(10),
        )
        .unwrap();
    let mut expected = first.revision;
    for (kind, change, formed, known, value, text) in [
        (
            FeedbackKind::FactCorrection,
            ProposalKind::CorrectObservation,
            10,
            12,
            "2026-11-21",
            "之前记错了，确认截止2026-11-21",
        ),
        (
            FeedbackKind::BusinessChange,
            ProposalKind::BusinessChange,
            13,
            13,
            "2026-11-23",
            "从13日起要求改为2026-11-23截止",
        ),
    ] {
        let proof = source(&sources, text, known, UseScope::LongTerm);
        let mut update = proposal(proof.clone(), text, value, formed, UseScope::LongTerm);
        update.kind = change;
        update.expected_revision = Some(expected.clone());
        let intent = FeedbackIntent {
            operation: update.proposal_id,
            kind,
            target: FeedbackTarget::Record {
                owner: FeedbackOwner::Mem,
                revision: expected,
                evidence: vec![proof],
            },
            change_sha256: feedback_payload_hash(&update).unwrap(),
            use_scope: UseScope::LongTerm,
            epochs: epochs(),
            known_at: at(known),
            meaning_scope: None,
            explicit_general_scope: false,
        };
        let prepared = feedback.prepare(intent).unwrap();
        expected = feedback.apply_fact(&prepared, update).unwrap().revision;
    }
    assert_eq!(deadline(&memory, 11, 11), "2026-11-20");
    assert_eq!(deadline(&memory, 11, 14), "2026-11-21");
    assert_eq!(deadline(&memory, 14, 14), "2026-11-23");
}
