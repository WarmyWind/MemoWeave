mod common;
use common::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::*;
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
fn entity(repo: &MemoryRepository, kind: EntityKind, name: &str) -> EntityId {
    let id = EntityId::new();
    repo.create_entity(
        Entity {
            id,
            kind,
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
fn base(
    scope: MeaningScope,
    value: RuleValue,
    use_scope: UseScope,
    intent: LearningIntent,
) -> RuleWrite {
    RuleWrite {
        operation: RunId::new(),
        expected_revision: None,
        update: RuleUpdate::Set,
        scope,
        value,
        intent,
        enabled: true,
        valid: BusinessValidity::Known {
            from: at(1),
            until: None,
        },
        known_at: at(12),
        use_scope,
        epochs: epochs(),
    }
}
fn save(repo: &MemoryRepository, sources: &SourceStore, command: RuleWrite) -> ScopedRuleView {
    let confirmation = source(
        sources,
        &command.confirmation().unwrap(),
        12,
        command.use_scope.clone(),
    );
    repo.write_rule(command, confirmation).unwrap()
}
fn project_scope(project: EntityId) -> MeaningScope {
    MeaningScope::Scoped {
        project: Some(project),
        organization: None,
        person: None,
        audience: None,
    }
}
fn meaning(r: &ScopedRuleView) -> &str {
    let RuleValue::Term { meaning, .. } = &r.command.value else {
        panic!("term");
    };
    meaning
}
#[test]
fn twenty_project_time_meanings_survive_reopen_and_general_meaning_stays_separate() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let a = entity(&repo, EntityKind::Project, "灯塔");
    let b = entity(&repo, EntityKind::Project, "青禾");
    save(
        &repo,
        &sources,
        base(
            MeaningScope::General,
            RuleValue::Term {
                expression: "灰度包".into(),
                meaning: "通用候选：灰度发布软件包".into(),
            },
            UseScope::LongTerm,
            LearningIntent::RememberDefinition,
        ),
    );
    for day in 1..=10 {
        for (project, label) in [(a, "评审材料"), (b, "安装程序")] {
            let mut c = base(
                project_scope(project),
                RuleValue::Term {
                    expression: "灰度包".into(),
                    meaning: format!("第{day}阶段{label}"),
                },
                UseScope::LongTerm,
                LearningIntent::RememberDefinition,
            );
            c.valid = BusinessValidity::Known {
                from: at(day),
                until: Some(at(day + 1)),
            };
            save(&repo, &sources, c);
        }
    }
    drop(repo);
    drop(sources);
    drop(db);
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let mut cases = 0;
    for day in 1..=10 {
        for (project, label) in [(a, "评审材料"), (b, "安装程序")] {
            let found = repo
                .lookup_term(
                    "灰度包",
                    &RuleContext {
                        project: Some(project),
                        ..Default::default()
                    },
                    at(day),
                    at(20),
                    &UseScope::LongTerm,
                )
                .unwrap();
            assert!(!found.ambiguous);
            assert_eq!(found.meanings.len(), 2);
            assert_eq!(meaning(&found.meanings[0]), format!("第{day}阶段{label}"));
            assert_eq!(found.meanings[0].command.scope, project_scope(project));
            assert_eq!(found.meanings[1].command.scope, MeaningScope::General);
            assert!(!meaning(&found.meanings[0]).contains(if project == a {
                "安装程序"
            } else {
                "评审材料"
            }));
            cases += 1;
        }
    }
    assert_eq!(cases, 20);
    let no_project = repo
        .lookup_term(
            "灰度包",
            &RuleContext::default(),
            at(5),
            at(20),
            &UseScope::LongTerm,
        )
        .unwrap();
    assert_eq!(no_project.meanings.len(), 1);
    assert_eq!(no_project.meanings[0].command.scope, MeaningScope::General);
    let _ = sources;
    println!("SCOPED_TERM_TRUTH cases={cases} cross_scope_uses=0 reopened=true");
}
#[test]
fn organization_person_audience_and_alias_conditions_are_conjunctive_and_conflicts_visible() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let org = entity(&repo, EntityKind::Organization, "本组织");
    let p = entity(&repo, EntityKind::Person, "王主任");
    let a = entity(&repo, EntityKind::Project, "灯塔");
    let alias = entity(&repo, EntityKind::Project, "灯塔旧名");
    let scope = MeaningScope::Scoped {
        project: Some(a),
        organization: Some(org),
        person: Some(p),
        audience: Some("汇报受众".into()),
    };
    for label in ["评审材料", "验收材料"] {
        save(
            &repo,
            &sources,
            base(
                scope.clone(),
                RuleValue::Term {
                    expression: "灰度包".into(),
                    meaning: label.into(),
                },
                UseScope::LongTerm,
                LearningIntent::RememberDefinition,
            ),
        );
    }
    let current = repo.entity(alias).unwrap();
    repo.merge_entities(&current.revision, a, epochs()).unwrap();
    let ctx = RuleContext {
        project: Some(alias),
        organization: Some(org),
        person: Some(p),
        audience: Some("汇报受众".into()),
        task_type: None,
    };
    let found = repo
        .lookup_term("灰度包", &ctx, at(13), at(20), &UseScope::LongTerm)
        .unwrap();
    assert_eq!(found.meanings.len(), 2);
    assert!(found.ambiguous);
    let mut wrong = ctx.clone();
    wrong.person = None;
    assert!(
        repo.lookup_term("灰度包", &wrong, at(13), at(20), &UseScope::LongTerm)
            .unwrap()
            .meanings
            .is_empty()
    );
    wrong = ctx;
    wrong.audience = Some("其他受众".into());
    assert!(
        repo.lookup_term("灰度包", &wrong, at(13), at(20), &UseScope::LongTerm)
            .unwrap()
            .meanings
            .is_empty()
    );
}
#[test]
fn this_run_one_page_never_becomes_future_preference_and_incidental_feedback_never_writes() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let audience = entity(&repo, EntityKind::Person, "王主任");
    let context = RuleContext {
        person: Some(audience),
        task_type: Some("work_report".into()),
        ..Default::default()
    };
    let scope = MeaningScope::Scoped {
        project: None,
        organization: None,
        person: Some(audience),
        audience: None,
    };
    let permanent = save(
        &repo,
        &sources,
        base(
            scope,
            RuleValue::Preference {
                key: "报告结构".into(),
                instruction: "成果—风险—下一步".into(),
                condition: "以后发给王主任的工作报告".into(),
                task_type: Some("work_report".into()),
            },
            UseScope::LongTerm,
            LearningIntent::ExplicitFuturePreference,
        ),
    );
    let seq = db.memory_seq().unwrap();
    for feedback in [
        IncidentalFeedback::Viewed,
        IncidentalFeedback::AdoptedOnce,
        IncidentalFeedback::RejectedOnce,
        IncidentalFeedback::Silence,
        IncidentalFeedback::RepeatedClick,
    ] {
        for _ in 0..10 {
            assert!(!repo.observe_incidental_feedback(feedback.clone()).persisted);
        }
    }
    assert_eq!(db.memory_seq().unwrap(), seq);
    let run = RunId::new();
    let run_scope = UseScope::RunOnly { run_id: run };
    let one_page = base(
        MeaningScope::General,
        RuleValue::Preference {
            key: "本次长度".into(),
            instruction: "只要一页".into(),
            condition: "仅本次草稿".into(),
            task_type: None,
        },
        run_scope.clone(),
        LearningIntent::ThisRun,
    );
    let temporary = save(&repo, &sources, one_page.clone());
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert_eq!(
        repo.applicable_preferences(&context, at(13), at(20), &run_scope)
            .unwrap()
            .len(),
        1
    );
    let global = repo
        .applicable_preferences(&context, at(13), at(20), &UseScope::LongTerm)
        .unwrap();
    assert_eq!(global.len(), 1);
    let mut other_context = context.clone();
    other_context.task_type = Some("email".into());
    assert!(
        repo.applicable_preferences(&other_context, at(13), at(20), &UseScope::LongTerm)
            .unwrap()
            .is_empty()
    );
    other_context.task_type = None;
    assert!(
        repo.applicable_preferences(&other_context, at(13), at(20), &UseScope::LongTerm)
            .unwrap()
            .is_empty()
    );
    assert_eq!(global[0].fact.claim.revision, permanent.fact.claim.revision);
    let mut invalid = one_page;
    invalid.operation = RunId::new();
    invalid.use_scope = UseScope::LongTerm;
    let proof = source(
        &sources,
        &invalid.confirmation().unwrap(),
        12,
        UseScope::LongTerm,
    );
    let before = db.memory_seq().unwrap();
    assert!(matches!(
        repo.write_rule(invalid, proof),
        Err(MemoryError::ReviewRequired)
    ));
    assert_eq!(db.memory_seq().unwrap(), before);
    repo.end_run(run).unwrap();
    sources.end_run(run).unwrap();
    assert!(
        repo.read_rule(&temporary.fact.claim.revision, &run_scope, false)
            .is_err()
    );
    assert!(
        repo.applicable_preferences(&context, at(13), at(20), &run_scope)
            .unwrap()
            .is_empty()
    );
    println!("PREFERENCE_INTENT feedback_replays=50 accidental_persist=0 run_only_sql_writes=0");
}
#[test]
fn later_edit_blocks_earlier_undo_and_explicit_disable_and_undo_keep_history() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let scope = UseScope::LongTerm;
    let a = entity(&repo, EntityKind::Project, "灯塔");
    let first = save(
        &repo,
        &sources,
        base(
            project_scope(a),
            RuleValue::Term {
                expression: "灰度包".into(),
                meaning: "软件包".into(),
            },
            scope.clone(),
            LearningIntent::RememberDefinition,
        ),
    );
    let mut correction = first.command.clone();
    correction.operation = RunId::new();
    correction.expected_revision = Some(first.fact.claim.revision.clone());
    correction.update = RuleUpdate::Correct;
    correction.known_at = at(13);
    correction.value = RuleValue::Term {
        expression: "灰度包".into(),
        meaning: "评审材料".into(),
    };
    let second = save(&repo, &sources, correction);
    let prepared_undo = repo
        .preview_rule_undo(&second.fact.claim.revision, &scope, at(15), epochs())
        .unwrap();
    let mut later = second.command.clone();
    later.operation = RunId::new();
    later.expected_revision = Some(second.fact.claim.revision.clone());
    later.update = RuleUpdate::Correct;
    later.known_at = at(14);
    later.value = RuleValue::Term {
        expression: "灰度包".into(),
        meaning: "本轮验收材料".into(),
    };
    let third = save(&repo, &sources, later);
    let proof = source(
        &sources,
        &prepared_undo.confirmation().unwrap(),
        15,
        scope.clone(),
    );
    assert!(matches!(
        repo.write_rule(prepared_undo, proof),
        Err(MemoryError::Conflict)
    ));
    assert!(matches!(
        repo.preview_rule_undo(&second.fact.claim.revision, &scope, at(15), epochs()),
        Err(MemoryError::Conflict)
    ));
    let context = RuleContext {
        project: Some(a),
        ..Default::default()
    };
    assert_eq!(
        meaning(
            &repo
                .lookup_term("灰度包", &context, at(20), at(20), &scope)
                .unwrap()
                .meanings[0]
        ),
        "本轮验收材料"
    );
    let undo = repo
        .preview_rule_undo(&third.fact.claim.revision, &scope, at(15), epochs())
        .unwrap();
    let restored = save(&repo, &sources, undo);
    assert_eq!(meaning(&restored), "评审材料");
    let mut disable = restored.command.clone();
    disable.operation = RunId::new();
    disable.update = RuleUpdate::Correct;
    disable.expected_revision = Some(restored.fact.claim.revision.clone());
    disable.known_at = at(16);
    disable.enabled = false;
    let disabled = save(&repo, &sources, disable);
    assert!(
        !repo
            .read_rule(&disabled.fact.claim.revision, &scope, false)
            .unwrap()
            .command
            .enabled
    );
    assert!(
        repo.lookup_term("灰度包", &context, at(20), at(20), &scope)
            .unwrap()
            .meanings
            .is_empty()
    );
    assert_eq!(
        meaning(
            &repo
                .lookup_term("灰度包", &context, at(20), at(14), &scope)
                .unwrap()
                .meanings[0]
        ),
        "本轮验收材料"
    );
    let undo = repo
        .preview_rule_undo(&disabled.fact.claim.revision, &scope, at(17), epochs())
        .unwrap();
    assert!(save(&repo, &sources, undo).command.enabled);
}
#[test]
fn lost_scoped_evidence_never_silently_promotes_general_meaning_or_accepts_model_learning() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_, sources, repo) = setup(temp.path(), allowed.clone());
    let a = entity(&repo, EntityKind::Project, "灯塔");
    let global = base(
        MeaningScope::General,
        RuleValue::Term {
            expression: "灰度包".into(),
            meaning: "通用软件包".into(),
        },
        UseScope::LongTerm,
        LearningIntent::RememberDefinition,
    );
    save(&repo, &sources, global);
    let scoped = save(
        &repo,
        &sources,
        base(
            project_scope(a),
            RuleValue::Term {
                expression: "灰度包".into(),
                meaning: "本项目评审材料".into(),
            },
            UseScope::LongTerm,
            LearningIntent::RememberDefinition,
        ),
    );
    let context = RuleContext {
        project: Some(a),
        ..Default::default()
    };
    sources
        .set_lifecycle(
            &scoped.fact.claim.body.evidence[0].source,
            SourceLifecycle::Deleted,
        )
        .unwrap();
    assert!(matches!(
        repo.lookup_term("灰度包", &context, at(13), at(20), &UseScope::LongTerm),
        Err(MemoryError::Unavailable)
    ));
    let text = "以后偏好只要一页";
    let ev = source(&sources, text, 12, UseScope::LongTerm);
    let mut model = proposal(ev, text, "2026-11-20", 12, UseScope::LongTerm);
    model.candidate.origin = AssertionOrigin::ModelSuggestion;
    model.candidate.confirmed_by_user = false;
    model.producer_identity = "test-model".into();
    model.candidate.predicate = RULE_PREDICATE.into();
    assert!(matches!(
        repo.submit_model(model, "test-model", at(13)),
        Err(MemoryError::ReviewRequired)
    ));
    allowed.store(false, Ordering::SeqCst);
    assert!(
        repo.read_rule(&scoped.fact.claim.revision, &UseScope::LongTerm, true)
            .is_err()
    );
}
