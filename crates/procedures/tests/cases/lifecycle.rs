//! Actual PRC/ING/SQLCipher/LIF consumer. Model and native execution witness
//! are explicit authored contract controls, not a new model-quality result.
use super::*;
use memoweave_domain::ports::*;
use memoweave_lifecycle::{
    export::{ExportPlan, import_isolated},
    participants::{DerivedType, ParticipantRegistry},
};
use memoweave_procedures::lifecycle::*;
use memoweave_procedures::recovery::{ProcedureRecoveryControl, procedure_recovery_migration};
use memoweave_retrieval::{
    FulltextIndex, FulltextQuery, FulltextResult, IndexRequest, QuerySpec,
    lifecycle::RetrievalLifecycle, semantic::SemanticIndex,
};
use serde_json::json;
use std::time::Instant;
#[test]
#[ignore = "isolated actual SQLCipher metadata performance; explicit invocation"]
fn actual_procedure_lifecycle_metadata_performance() {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let started = Instant::now();
    let mut targets = Vec::new();
    for n in 0..200 {
        let input = root.input(
            ExampleKind::TemplateOnly,
            UseScope::LongTerm,
            &format!("perf-template-{n}"),
        );
        targets.push(input.evidence[0].source.clone());
        root.repo.record(input).unwrap();
    }
    let seed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let examples = Arc::new(root.repo);
    let methods = Arc::new(MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        examples.clone(),
        root.sources,
        Arc::new(|_, _, _| true),
        Arc::new(at),
    ));
    let port = ProcedureLifecycle::new(examples, methods, Arc::new(|_| true));
    let c = command(targets.clone(), LifecycleAction::Export);
    let seq = root.db.memory_seq().unwrap();
    let mut inspect = Vec::new();
    for _ in 0..30 {
        let started = Instant::now();
        assert_eq!(port.inspect(&c).unwrap().len(), 200);
        inspect.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    let mut export = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        let mut cursor = None;
        let mut count = 0;
        loop {
            let page = port.export(&c, cursor.as_deref(), 128).unwrap();
            count += page.objects.len();
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(count, 200);
        export.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    assert_eq!(root.db.memory_seq().unwrap(), seq);
    inspect.sort_by(f64::total_cmp);
    export.sort_by(f64::total_cmp);
    let c = command(targets[..100].to_vec(), LifecycleAction::Delete);
    let started = Instant::now();
    assert!(port.apply(&c).unwrap().complete);
    let cleanup_ms = started.elapsed().as_secs_f64() * 1000.0;
    let remaining = root
        .db
        .read_view()
        .query(|db| {
            db.query_row("SELECT COUNT(*) FROM prc_examples", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(remaining, 100);
    println!(
        "PRC_LIFECYCLE_PERF {}",
        serde_json::json!({"actual_sqlcipher":true,"actual_ing":true,"model_called":false,"example_kind":"authored_template_only_not_executed_work","build":"debug","seed_examples":200,"seed_ms":seed_ms,"inspect_samples":30,"inspect_p50_ms":inspect[14],"inspect_p95_ms":inspect[28],"export_full_scan_samples":10,"export_full_scan_p50_ms":export[4],"export_full_scan_p95_ms":export[9],"export_writes":false,"cleanup_targets":100,"cleanup_single_ms":cleanup_ms,"surviving_examples":remaining})
    );
}
struct Setup {
    temp: tempfile::TempDir,
    db: Storage,
    sources: Arc<SourceStore>,
    examples: Arc<ExampleRepository>,
    methods: Arc<MethodRepository>,
    saved: StoredCandidate,
    witnesses: Arc<Mutex<BTreeMap<String, ExampleWitness>>>,
}
#[test]
fn file_parameter_is_an_actual_deletion_dependency_even_when_it_is_not_action_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let mut input = root.input(
        ExampleKind::TemplateOnly,
        UseScope::LongTerm,
        "authored-template-with-file-parameter",
    );
    let file = root.input(
        ExampleKind::TemplateOnly,
        UseScope::LongTerm,
        "authored-file-value-only",
    );
    let target = file.evidence[0].source.clone();
    assert!(!input.evidence.iter().any(|e| e.source == target));
    input.parameters.push(BoundParameter {
        key: "input_document".into(),
        value: ParameterValue::FileReference {
            value: file.evidence[0].clone(),
        },
    });
    let stored = root.repo.record(input).unwrap();
    let examples = Arc::new(root.repo);
    let methods = Arc::new(MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        examples.clone(),
        root.sources,
        Arc::new(|_, _, _| true),
        Arc::new(at),
    ));
    let port = ProcedureLifecycle::new(examples.clone(), methods, Arc::new(|_| true));
    let c = command(vec![target], LifecycleAction::Delete);
    let dependencies = port.inspect(&c).unwrap();
    assert_eq!(dependencies.len(), 1);
    assert_eq!(dependencies[0].object_id, stored.id);
    assert!(port.apply(&c).unwrap().complete);
    assert!(
        examples
            .get(stored.id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
}

#[test]
fn work_text_expiry_prunes_only_unsupported_history_of_an_independent_method() {
    let s = Setup::new(UseScope::LongTerm);
    let scope = UseScope::LongTerm;
    let expired = s.targets().remove(0);
    let original = s.sources.display_raw_bytes(&expired, &scope).unwrap();
    let adopted = s.confirm();
    let id = adopted.revision.entity_id;
    let replacement = independent_definition(&s, &adopted.revision);
    let method = s.methods.get(id, &scope, &epochs()).unwrap();
    let proof = explicit_user_proof(
        &s.sources,
        &method.procedure.draft.steps[0].evidence[0],
        &scope,
        &method.procedure.confirmation_text(),
    );
    let confirmed = s
        .methods
        .change(MethodChange {
            operation: JobId::new(),
            expected: replacement.revision.clone(),
            use_scope: scope.clone(),
            epochs: epochs(),
            action: MethodChangeAction::Confirm { proof },
        })
        .unwrap();
    assert_eq!(s.count("prc_method_revisions"), 4);

    let ingress = expire_procedure_fixture_text(&s, &expired);
    let targets = [(expired, ingress.deadline_ms, ingress.affected.as_slice())];
    let participant = s.port(Arc::new(|_| true));
    let seq = s.db.memory_seq().unwrap();
    let calls = std::cell::Cell::new(0);
    assert!(
        participant
            .expire_text_if_due(&targets, epochs(), || {
                calls.set(calls.get() + 1);
                calls.get() < 3
            })
            .is_err()
    );
    assert_eq!(calls.get(), 3);
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(s.count("prc_method_revisions"), 4);
    assert_eq!(s.count("prc_candidates"), 1);

    participant
        .expire_text_if_due(&targets, epochs(), || true)
        .unwrap();
    let remaining: Vec<i64> = s
        .db
        .read_view()
        .query(|db| {
            db.query_map("SELECT number FROM prc_method_revisions ORDER BY number", [], |row| {
                row.get(0)
            })
        })
        .unwrap();
    assert_eq!(
        remaining,
        [replacement.revision.number as i64, confirmed.revision.number as i64]
    );
    assert_eq!(s.count("prc_examples"), 2);
    assert_eq!(s.count("prc_candidates"), 0);
    assert_eq!(s.count("prc_source_denials"), 0);
    assert_eq!(s.sources.display_raw_bytes(&targets[0].0, &scope).unwrap(), original);
    let current = s.methods.get(id, &scope, &epochs()).unwrap();
    assert_eq!(current.procedure.revision, confirmed.revision);
    assert_eq!(current.procedure.state, ProcedureState::Confirmed);
    let seq = s.db.memory_seq().unwrap();
    participant
        .expire_text_if_due(&targets, epochs(), || true)
        .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
}

#[test]
fn expiry_of_current_confirmation_withdraws_the_method_and_its_adopted_candidate() {
    let s = Setup::new(UseScope::LongTerm);
    let confirmed = s.confirm();
    let id = confirmed.revision.entity_id;
    let method = s.methods.get(id, &UseScope::LongTerm, &epochs()).unwrap();
    let proof = method.procedure.confirmation.unwrap().reference;
    assert!(!s.targets().contains(&proof.source));
    assert_eq!(s.count("prc_method_revisions"), 2);
    assert_eq!(s.count("prc_candidates"), 1);
    let ingress = expire_procedure_fixture_text(&s, &proof.source);
    let targets = [(proof.source, ingress.deadline_ms, ingress.affected.as_slice())];
    s.port(Arc::new(|_| true))
        .expire_text_if_due(&targets, epochs(), || true)
        .unwrap();
    assert_eq!(s.count("prc_method_heads"), 0);
    assert_eq!(s.count("prc_method_revisions"), 0);
    assert_eq!(s.count("prc_candidates"), 0);
    assert_eq!(s.count("prc_examples"), 3);
    assert!(s.methods.get(id, &UseScope::LongTerm, &epochs()).is_err());
}

fn expire_procedure_fixture_text(s: &Setup, expired: &SourceRef) -> DependentTextExpiryReceipt {
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([125; 16]), [126; 32]);
    let due_source = expired.clone();
    let owning_sources = SourceStore::new(
        s.db.module_writer("ING").unwrap(),
        s.db.read_view(),
        Arc::new(BlobStore::new(s.temp.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    )
    .with_text_retention_gate(Arc::new(move |record| record.source != due_source));
    let deadline = at().utc.timestamp_millis();
    let due = |source: &SourceRef, at| source == expired && at == deadline;
    owning_sources
        .expire_text_if_due(expired, deadline, epochs(), due)
        .unwrap();
    owning_sources
        .expire_dependent_text_if_due(expired, deadline, epochs(), due)
        .unwrap()
}

impl Setup {
    fn new(scope: UseScope) -> Self {
        Self::with_proposal(scope, proposed_method())
    }
    fn with_proposal(scope: UseScope, raw: serde_json::Value) -> Self {
        let (temp, root, request) = extraction_root_scope(scope);
        Self::from_examples(temp, root, request, raw)
    }
    fn from_examples(
        temp: tempfile::TempDir,
        root: Root,
        request: MethodExtractionRequest,
        raw: serde_json::Value,
    ) -> Self {
        let Root {
            db,
            sources,
            repo,
            witnesses,
            ..
        } = root;
        let examples = Arc::new(repo);
        let extractor = MethodExtractor::new(
            Arc::new(Model {
                raw,
                calls: Arc::new(AtomicUsize::new(0)),
                revoke: None,
            }),
            examples.clone(),
            sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap();
        let result = extractor.extract(&request).unwrap();
        let saved = examples
            .save_candidate(request.operation, result, &epochs())
            .unwrap();
        let methods = Arc::new(MethodRepository::new(
            db.module_writer("PRC").unwrap(),
            db.read_view(),
            examples.clone(),
            sources.clone(),
            Arc::new(|_, _, _| true),
            Arc::new(at),
        ));
        methods
            .adopt_candidate(
                JobId::new(),
                saved.result.candidate.revision.entity_id,
                &request.use_scope,
                &epochs(),
            )
            .unwrap();
        Self {
            temp,
            db,
            sources,
            examples,
            methods,
            saved,
            witnesses,
        }
    }
    fn port(&self, gate: ProcedureLifecycleGate) -> Arc<ProcedureLifecycle> {
        Arc::new(ProcedureLifecycle::new(
            self.examples.clone(),
            self.methods.clone(),
            gate,
        ))
    }
    fn targets(&self) -> Vec<SourceRef> {
        self.saved
            .result
            .examples
            .iter()
            .map(|id| {
                self.examples
                    .get(*id, &self.saved.result.candidate.draft.use_scope, &epochs())
                    .unwrap()
                    .input
                    .evidence[0]
                    .source
                    .clone()
            })
            .collect()
    }
    fn confirm(&self) -> MethodChangeReceipt {
        let id = self.saved.result.candidate.revision.entity_id;
        let current = self
            .methods
            .get(id, &self.saved.result.candidate.draft.use_scope, &epochs())
            .unwrap();
        let parent = &self.saved.result.candidate.draft.steps[0].evidence[0];
        let proof = explicit_user_proof(
            &self.sources,
            parent,
            &current.procedure.draft.use_scope,
            &current.procedure.confirmation_text(),
        );
        self.methods
            .change(MethodChange {
                operation: JobId::new(),
                expected: current.procedure.revision,
                use_scope: current.procedure.draft.use_scope,
                epochs: epochs(),
                action: MethodChangeAction::Confirm { proof },
            })
            .unwrap()
    }
    fn count(&self, table: &str) -> i64 {
        self.db
            .read_view()
            .query(|db| db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)))
            .unwrap()
    }
}

#[test]
fn recovered_method_requires_new_user_proof_before_it_can_be_reused() {
    let source = Setup::new(UseScope::LongTerm);
    let confirmed = source.confirm();
    let id = confirmed.revision.entity_id;
    let scope = UseScope::LongTerm;
    let archived = source.methods.get(id, &scope, &epochs()).unwrap();
    let old_proof = archived.procedure.confirmation.unwrap();
    let mut targets = source.targets();
    targets.push(old_proof.reference.source.clone());
    let export = command(targets, LifecycleAction::Export);
    let owner = source.port(Arc::new(|_| true));
    let archive = owner.export(&export, None, 128).unwrap();
    let control = ProcedureRecoveryControl::collect(&owner, &export, |_| true, |_| true).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut migrations = MigrationRegistry::default();
    for registration in [
        memoweave_procedures::migration(),
        candidate_migration(),
        method_migration(),
        memoweave_procedures::lifecycle::lifecycle_migration(),
        procedure_recovery_migration(),
    ] {
        migrations.register(registration).unwrap();
    }
    let open = || {
        Storage::open(
            directory.path().join("receiver.db"),
            DatabaseKey::from_bytes([123; 32]),
            &migrations,
        )
        .unwrap()
    };
    let event_access = Arc::new(AtomicBool::new(true));
    let repositories = |db: &Storage| {
        let readable = event_access.clone();
        let examples = Arc::new(
            ExampleRepository::new(
                db.module_writer("PRC").unwrap(),
                db.read_view(),
                source.sources.clone(),
                Arc::new(|_| Err(ProcedureError::Unavailable)),
                Arc::new(|_| true),
                Arc::new(at),
            )
            .with_restored_event_gate(Arc::new(move |_, _| readable.load(Ordering::SeqCst))),
        );
        let methods = Arc::new(MethodRepository::new(
            db.module_writer("PRC").unwrap(),
            db.read_view(),
            examples.clone(),
            source.sources.clone(),
            Arc::new(|_, _, _| true),
            Arc::new(at),
        ));
        (examples, methods)
    };
    {
        let db = open();
        let (examples, methods) = repositories(&db);
        let receiver = ProcedureLifecycle::new(examples, methods, Arc::new(|_| true));
        let mut altered = archive.objects.clone();
        altered[0].body["restored_execution_authority"] = json!(true);
        assert!(
            receiver
                .prepare_recovery(altered, &control, &epochs(), |_| true, |_| true)
                .is_err()
        );
        let mut legacy = archive.objects;
        for object in &mut legacy {
            object
                .body
                .as_object_mut()
                .unwrap()
                .remove("candidate_snapshot");
        }
        let prepared = receiver
            .prepare_recovery(legacy, &control, &epochs(), |_| true, |_| true)
            .unwrap();
        let receipt = receiver
            .restore_candidate(RunId::new(), &prepared, &epochs(), || true, |_| true)
            .unwrap();
        assert_eq!(receipt.methods_pending_review, 1);
        assert_eq!(receipt.candidates, 1);
        assert_eq!(receipt.method_revisions, 2);
    }
    let db = open();
    let (examples, methods) = repositories(&db);
    let historical = methods
        .archived_method_revision(&confirmed.revision, &epochs())
        .unwrap();
    assert_eq!(
        historical.procedure.confirmation.unwrap().reference,
        old_proof.reference
    );
    let pending = methods.get(id, &scope, &epochs()).unwrap().procedure;
    assert_eq!(pending.revision, confirmed.revision);
    assert_eq!(pending.state, ProcedureState::NeedsRevalidation);
    assert!(pending.confirmation.is_none());
    assert!(
        methods
            .current_confirmed_revision(id, &scope, &epochs())
            .is_err()
    );
    assert!(methods.confirmed(id, &scope, &epochs()).is_err());
    assert!(
        methods
            .confirmed_in_project(None, &epochs())
            .unwrap()
            .methods
            .is_empty()
    );

    let sequence = db.memory_seq().unwrap();
    let old_operation = MethodChange {
        operation: confirmed.operation,
        expected: old_proof.at_revision,
        use_scope: scope.clone(),
        epochs: epochs(),
        action: MethodChangeAction::Confirm {
            proof: old_proof.reference.clone(),
        },
    };
    assert_eq!(
        methods.change(old_operation).unwrap().state,
        ProcedureState::NeedsRevalidation
    );
    let confirm = |proof| MethodChange {
        operation: JobId::new(),
        expected: pending.revision.clone(),
        use_scope: scope.clone(),
        epochs: epochs(),
        action: MethodChangeAction::Confirm { proof },
    };
    assert!(methods.change(confirm(old_proof.reference)).is_err());
    assert_eq!(db.memory_seq().unwrap(), sequence);

    let parent = &pending.draft.steps[0].evidence[0];
    let proof = explicit_user_proof(
        &source.sources,
        parent,
        &scope,
        &pending.confirmation_text(),
    );
    let operation = confirm(proof);
    let receipt = methods.change(operation.clone()).unwrap();
    assert_eq!(receipt.revision.number, pending.revision.number + 1);
    assert_eq!(receipt.state, ProcedureState::Confirmed);
    assert_eq!(
        methods
            .current_confirmed_revision(id, &scope, &epochs())
            .unwrap(),
        receipt.revision
    );
    assert_eq!(
        methods
            .confirmed_in_project(None, &epochs())
            .unwrap()
            .methods
            .len(),
        1
    );
    assert_eq!(
        methods.change(operation).unwrap().revision,
        receipt.revision
    );
    assert_eq!(db.memory_seq().unwrap(), sequence + 1);
    drop(methods);
    drop(examples);
    drop(db);

    let db = open();
    let (_, methods) = repositories(&db);
    assert_eq!(
        methods
            .confirmed(id, &scope, &epochs())
            .unwrap()
            .procedure
            .revision,
        receipt.revision
    );
    event_access.store(false, Ordering::SeqCst);
    assert!(methods.confirmed(id, &scope, &epochs()).is_err());
    println!(
        "PRC_NATIVE_REREVIEW legacy_candidate_rebuilt=true cold_review_required=true restored_authority_rejected=true replayed_confirmation_cannot_enable=true old_proof_rejected=true new_user_confirmation_commits=1 cold_confirmed=true event_revocation_blocks_reuse=true"
    );
}

#[test]
fn confirmed_catalog_respects_project_current_state_and_every_extraction_dependency() {
    let scope = UseScope::LongTerm;
    let project = EntityId::new();
    let (temp, root, mut request) = extraction_root_scope(scope.clone());
    request.scope.project = Some(project);
    let extra = root.input_text(
        ExampleKind::ExecutedNormal,
        scope.clone(),
        "normal-d",
        "另一份已执行准备实例，正文中的动作出处使用前两份。".into(),
    );
    let extra_source = extra.evidence[0].source.clone();
    request.examples.push(root.repo.record(extra).unwrap().id);
    let s = Setup::from_examples(temp, root, request, proposed_method());
    let find = |project| {
        s.methods
            .confirmed_in_project(project, &epochs())
            .unwrap()
            .methods
    };
    assert!(find(Some(project)).is_empty());
    let confirmed = s.confirm();
    assert!(find(None).is_empty());
    assert!(find(Some(EntityId::new())).is_empty());
    let started = Instant::now();
    let mut found = find(Some(project));
    let catalog_read_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(found.len(), 1);
    let current = found.pop().unwrap();
    let id = confirmed.revision.entity_id;
    assert_eq!(current.procedure.revision, confirmed.revision);
    assert_eq!(
        s.methods
            .current_confirmed_revision(id, &scope, &epochs())
            .unwrap(),
        confirmed.revision
    );
    assert!(
        current
            .procedure
            .draft
            .references()
            .iter()
            .all(|r| r.source != extra_source)
    );
    assert!(current.references.iter().any(|r| r.source == extra_source));

    let request = ContextRequest {
        query: "这次按以前方式准备".into(),
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: current
                .references
                .iter()
                .filter(|r| r.source != extra_source)
                .map(|r| r.source.clone())
                .collect(),
            purpose: "本轮已确认方法".into(),
        },
        period: None,
        token_budget: 4096,
    };
    let issued = at();
    let mut expires = issued.clone();
    expires.utc += chrono::Duration::seconds(30);
    let reuse = ReuseRequest {
        expected_revision: confirmed.revision,
        use_scope: scope.clone(),
        project: Some(project),
        audience: None,
        parameters: vec![],
        prerequisites: vec![],
        exceptions: vec![ConditionCheck {
            key: exception_key(0),
            truth: ConditionTruth::False,
        }],
        component_versions: BTreeMap::new(),
        epochs: epochs(),
        foreground_generation: 1,
        at: issued,
        expires_at: expires,
    };
    let contributor = ProcedureContextContributor::for_repository(s.methods.clone(), move |_| {
        Ok(Some((
            reuse.clone(),
            ReuseAuthority {
                now: at(),
                epochs: epochs(),
                foreground_generation: 1,
            },
        )))
    });
    assert!(contributor.contribute(&request).is_err());
    let mut allowed = request;
    allowed.scope.allowed_sources.push(extra_source.clone());
    let items = contributor.contribute(&allowed).unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].sources.contains(&extra_source));
    let deletion = command(vec![extra_source], LifecycleAction::Delete);
    assert!(
        s.port(Arc::new(|_| true))
            .apply(&deletion)
            .unwrap()
            .complete
    );
    assert!(find(Some(project)).is_empty());
    assert!(contributor.contribute(&allowed).is_err());
    assert!(
        s.methods
            .current_confirmed_revision(id, &scope, &epochs())
            .is_err()
    );
    eprintln!("prc_catalog project_catalog_ms={catalog_read_ms:.3} examples=4");
}

fn independent_definition(s: &Setup, old: &RevisionRef) -> MethodChangeReceipt {
    let scope = UseScope::LongTerm;
    let surviving = s
        .examples
        .get(s.saved.result.examples[1], &scope, &epochs())
        .unwrap();
    let normal = surviving.input.evidence[0].clone();
    let exception = s
        .examples
        .get(s.saved.result.examples[2], &scope, &epochs())
        .unwrap();
    let draft = ProcedureDraft {
        schema_version: 1,
        title: "项目月报准备".into(),
        scope: MethodScope {
            project: None,
            audience: None,
            purpose: "整理当前项目与月份资料".into(),
        },
        parameters: vec![
            ParameterDefinition {
                key: "project".into(),
                label: "本次项目".into(),
                value_type: ParameterType::Entity,
                required: true,
            },
            ParameterDefinition {
                key: "month".into(),
                label: "本次月份".into(),
                value_type: ParameterType::Period,
                required: true,
            },
            ParameterDefinition {
                key: "input_file".into(),
                label: "本次文件".into(),
                value_type: ParameterType::FileReference,
                required: true,
            },
        ],
        steps: vec![MethodStep {
            key: "review".into(),
            instruction: "核对项目 ${project}、月份 ${month} 与文件 ${input_file}，生成草稿".into(),
            inputs: vec!["project".into(), "month".into(), "input_file".into()],
            outputs: vec!["reviewable_draft".into()],
            verification: "核对项目、月份和来源".into(),
            evidence: vec![normal.clone()],
        }],
        prerequisites: vec![MethodCondition {
            key: "current_input".into(),
            description: "已核对本次输入".into(),
            evidence: vec![normal.clone()],
        }],
        exceptions: vec![MethodException {
            condition: "缺少本次输入".into(),
            response: "先补充文件".into(),
            reason: None,
            evidence: exception.input.evidence,
        }],
        versions: vec![],
        unknowns: vec![],
        use_scope: scope.clone(),
    };
    let mut change = MethodChange {
        operation: JobId::new(),
        expected: old.clone(),
        use_scope: scope.clone(),
        epochs: epochs(),
        action: MethodChangeAction::Edit {
            draft: Box::new(draft.clone()),
            proof: normal.clone(),
        },
    };
    let other_intent = explicit_user_proof(
        &s.sources,
        &normal,
        &scope,
        &MethodRepository::change_confirmation_text(&change).unwrap(),
    );
    change.action = MethodChangeAction::ReplaceFromIndependentEvidence {
        draft: Box::new(draft.clone()),
        proof: other_intent,
    };
    assert!(matches!(
        s.methods.change(change.clone()),
        Err(ProcedureError::ConfirmationRequired)
    ));
    let proof = explicit_user_proof(
        &s.sources,
        &normal,
        &scope,
        &MethodRepository::change_confirmation_text(&change).unwrap(),
    );
    change.action = MethodChangeAction::ReplaceFromIndependentEvidence {
        draft: Box::new(draft),
        proof,
    };
    let replacement = s.methods.change(change).unwrap();
    assert_eq!(replacement.state, ProcedureState::NeedsRevalidation);
    replacement
}

fn retrieval(db: &Storage, sources: &Arc<SourceStore>) -> (Arc<FulltextIndex>, RetrievalLifecycle) {
    let memory = Arc::new(
        memoweave_memory::MemoryRepository::new(
            db.module_writer("MEM").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let lexical = Arc::new(FulltextIndex::new(
        db.module_writer("RET").unwrap(),
        db.read_view(),
        sources.clone(),
        memory.clone(),
        Arc::new(|r| r.processing_epochs == epochs()),
        Arc::new(|r| r.processing_epochs == epochs()),
    ));
    let semantic = Arc::new(SemanticIndex::new(
        db.module_writer("RET").unwrap(),
        db.read_view(),
        sources.clone(),
        memory,
        Arc::new(|_| true),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let port =
        RetrievalLifecycle::new(lexical.clone(), semantic).with_authority(Arc::new(|_| true));
    (lexical, port)
}

fn search(index: &FulltextIndex, keyword: &str) -> FulltextResult {
    index
        .search(&FulltextQuery {
            query: QuerySpec {
                schema_version: 1,
                query_id: RunId::new(),
                revision: 1,
                text: keyword.into(),
                event_refs: vec![],
                project_hint: None,
                period: None,
                known_at: None,
                use_scope: UseScope::LongTerm,
            },
            processing_epochs: epochs(),
            limit: 8,
        })
        .unwrap()
}

#[test]
fn independently_confirmed_current_method_remains_reusable_after_example_deletion_and_restart() {
    const OLD_DETAIL: &str = "MWOLDNORTHA202609";
    const INDEPENDENT_DETAIL: &str = "MWKEPT202611";
    let mut proposal = proposed_method();
    proposal["title"] = json!(format!("{OLD_DETAIL} 的资料准备方式"));
    let scope = UseScope::LongTerm;
    let (temp, root, request) =
        extraction_root_with_details(scope.clone(), [OLD_DETAIL, INDEPENDENT_DETAIL]);
    let s = Setup::from_examples(temp, root, request, proposal);
    let (lexical, retrieval_port) = retrieval(&s.db, &s.sources);
    for (i, example) in s.saved.result.examples.iter().take(2).enumerate() {
        let example = s.examples.get(*example, &scope, &epochs()).unwrap();
        lexical
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: format!("preparation-example-{i}"),
                reference: example.input.evidence[0].clone(),
                project: None,
                catalog_ids: vec![],
                use_scope: scope.clone(),
                processing_epochs: epochs(),
            })
            .unwrap();
    }
    assert_eq!(search(&lexical, OLD_DETAIL).hits.len(), 1);
    assert_eq!(search(&lexical, INDEPENDENT_DETAIL).hits.len(), 1);
    let old = s.confirm();
    let id = old.revision.entity_id;
    let replacement = independent_definition(&s, &old.revision);
    let current = s.methods.get(id, &scope, &epochs()).unwrap();
    let source = current.procedure.draft.steps[0].evidence[0].clone();
    let proof = explicit_user_proof(
        &s.sources,
        &source,
        &scope,
        &current.procedure.confirmation_text(),
    );
    let confirmed = s
        .methods
        .change(MethodChange {
            operation: JobId::new(),
            expected: replacement.revision,
            use_scope: scope.clone(),
            epochs: epochs(),
            action: MethodChangeAction::Confirm {
                proof: proof.clone(),
            },
        })
        .unwrap();
    let history = || {
        s.db.read_view()
            .query(|read| {
                read.query_map(
                    "SELECT body_json FROM prc_method_revisions ORDER BY number",
                    [],
                    |row| row.get::<_, String>(0),
                )
            })
            .unwrap()
    };
    assert_eq!(history().len(), 4);
    assert!(history()[0].contains(OLD_DETAIL));
    let targets = s.targets();
    let remove = command(vec![targets[0].clone()], LifecycleAction::Delete);
    assert_eq!(retrieval_port.inspect(&remove).unwrap().len(), 1);
    let port = s.port(Arc::new(|_| true));
    let preview = port.inspect(&remove).unwrap();
    assert_eq!(preview.len(), 2);
    assert!(
        preview
            .iter()
            .any(|d| d.object_id == id && d.revision.as_ref() != Some(&confirmed.revision))
    );
    let started = Instant::now();
    assert!(port.apply(&remove).unwrap().complete);
    assert!(retrieval_port.apply(&remove).unwrap().complete);
    assert!(s.sources.apply(&remove).unwrap().complete);
    assert!(port.apply(&remove).unwrap().complete);
    let cleanup_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(history().len(), 1);
    assert!(!history()[0].contains(OLD_DETAIL));
    assert_eq!(s.count("prc_candidates"), 0);
    assert_eq!(s.count("prc_examples"), 2);
    assert_eq!(s.count("ret_search_documents"), 1);
    assert!(search(&lexical, OLD_DETAIL).hits.is_empty());
    assert_eq!(search(&lexical, INDEPENDENT_DETAIL).hits.len(), 1);
    let exact_terms =
        s.db.read_view()
            .query(|db| {
                db.query_row(
                    "SELECT count(*) FROM ret_exact_terms WHERE term=?1",
                    [OLD_DETAIL.to_ascii_lowercase()],
                    |row| row.get::<_, u32>(0),
                )
            })
            .unwrap();
    assert_eq!(exact_terms, 0);
    assert!(s.sources.current(&targets[0], &scope).is_err());
    let retained = s.methods.get(id, &scope, &epochs()).unwrap();
    assert_eq!(retained.procedure.revision, confirmed.revision);
    assert!(retained.independently_authored);
    let catalog = s.methods.confirmed_in_project(None, &epochs()).unwrap();
    assert!(!catalog.incomplete);
    assert_eq!(catalog.methods.len(), 1);
    assert_eq!(catalog.methods[0].procedure.revision, confirmed.revision);
    assert!(
        !catalog.methods[0]
            .procedure
            .draft
            .title
            .contains(OLD_DETAIL)
    );
    let mut approved = retained
        .procedure
        .draft
        .references()
        .into_iter()
        .map(|r| (r.source.idempotency_key(), r.source.clone()))
        .collect::<BTreeMap<_, _>>();
    approved.insert(proof.source.idempotency_key(), proof.source.clone());
    let approved: Vec<_> = approved.into_values().collect();
    let export = command(approved.clone(), LifecycleAction::Export);
    let bundle = port.export(&export, None, 128).unwrap();
    assert!(
        !serde_json::to_string(&bundle.objects)
            .unwrap()
            .contains(OLD_DETAIL)
    );
    assert_eq!(
        bundle
            .objects
            .iter()
            .filter(|o| o.kind == PortableKind::Procedure)
            .count(),
        1
    );
    assert!(
        bundle
            .objects
            .iter()
            .any(|o| o.revision == confirmed.revision && o.related_entities.is_empty())
    );

    let Setup {
        temp,
        db,
        sources,
        examples,
        methods,
        witnesses,
        saved: _,
    } = s;
    drop((
        db,
        sources,
        examples,
        methods,
        port,
        lexical,
        retrieval_port,
    ));
    let cold = Root::open(temp.path());
    *cold.witnesses.lock().unwrap() = witnesses.lock().unwrap().clone();
    let (cold_index, _) = retrieval(&cold.db, &cold.sources);
    assert!(search(&cold_index, OLD_DETAIL).hits.is_empty());
    assert_eq!(search(&cold_index, INDEPENDENT_DETAIL).hits.len(), 1);
    let temporary_run = RunId::new();
    let file_scope = UseScope::RunOnly {
        run_id: temporary_run,
    };
    let seq = cold.db.memory_seq().unwrap();
    let file = cold
        .input_text(
            ExampleKind::TemplateOnly,
            file_scope.clone(),
            "current-november",
            "本轮选择的新项目 11 月工作资料。".into(),
        )
        .evidence
        .remove(0);
    assert_eq!(cold.db.memory_seq().unwrap(), seq);
    let cold_examples = Arc::new(cold.repo);
    let cold_methods = Arc::new(MethodRepository::new(
        cold.db.module_writer("PRC").unwrap(),
        cold.db.read_view(),
        cold_examples.clone(),
        cold.sources.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(at),
    ));
    let mut start = at();
    start.utc = chrono::DateTime::parse_from_rfc3339("2026-11-01T00:00:00+08:00")
        .unwrap()
        .to_utc();
    let mut end = start.clone();
    end.utc += chrono::Duration::days(30);
    let project = EntityId::new();
    let issued = at();
    let mut expires = issued.clone();
    expires.utc += chrono::Duration::seconds(30);
    let reuse = Arc::new(Mutex::new(ReuseRequest {
        expected_revision: confirmed.revision.clone(),
        use_scope: scope,
        project: Some(project),
        audience: None,
        parameters: vec![
            BoundParameter {
                key: "project".into(),
                value: ParameterValue::Entity { value: project },
            },
            BoundParameter {
                key: "month".into(),
                value: ParameterValue::Period {
                    value: TimeRange { start, end },
                },
            },
            BoundParameter {
                key: "input_file".into(),
                value: ParameterValue::FileReference {
                    value: file.clone(),
                },
            },
        ],
        prerequisites: vec![ConditionCheck {
            key: "current_input".into(),
            truth: ConditionTruth::True,
        }],
        exceptions: vec![ConditionCheck {
            key: exception_key(0),
            truth: ConditionTruth::False,
        }],
        component_versions: BTreeMap::new(),
        epochs: epochs(),
        foreground_generation: 2,
        at: issued,
        expires_at: expires,
    }));
    let bind = |scopes| {
        let binding = reuse.clone();
        ProcedureContextContributor::for_repository_with_files(
            cold_methods.clone(),
            scopes,
            move |_| {
                Ok(Some((
                    binding.lock().unwrap().clone(),
                    ReuseAuthority {
                        now: at(),
                        epochs: epochs(),
                        foreground_generation: 2,
                    },
                )))
            },
        )
    };
    let contributor = bind(vec![(file.source.clone(), file_scope)]);
    let mut context = ContextRequest {
        query: "这次按以前方式准备".into(),
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: approved,
            purpose: "本次项目的准备上下文".into(),
        },
        period: None,
        token_budget: 8192,
    };
    assert!(contributor.contribute(&context).is_err());
    context.scope.allowed_sources.push(file.source.clone());
    assert!(bind(vec![]).contribute(&context).is_err());
    let other_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    assert!(
        bind(vec![(file.source.clone(), other_scope)])
            .contribute(&context)
            .is_err()
    );
    let reading = Instant::now();
    let item = contributor.contribute(&context).unwrap().pop().unwrap();
    let context_ms = reading.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(item.revision, confirmed.revision);
    assert!(!item.text.contains(OLD_DETAIL));
    let knowledge: serde_json::Value = serde_json::from_str(&item.text).unwrap();
    assert_eq!(knowledge["applicability"]["state"], "applicable");
    assert!(item.sources.contains(&file.source));
    assert!(
        knowledge["steps"][0]["instruction"]
            .as_str()
            .unwrap()
            .contains(&project.to_string())
    );
    assert!(
        knowledge["steps"][0]["instruction"]
            .as_str()
            .unwrap()
            .contains("2026-11-30T16:00:00Z")
    );
    let mut unauthorized = context.clone();
    unauthorized
        .scope
        .allowed_sources
        .retain(|s| *s != proof.source);
    assert!(contributor.contribute(&unauthorized).is_err());
    {
        reuse.lock().unwrap().exceptions[0].truth = ConditionTruth::True;
    }
    let item = contributor.contribute(&context).unwrap().pop().unwrap();
    let exception: serde_json::Value = serde_json::from_str(&item.text).unwrap();
    assert_eq!(exception["steps"], json!([]));
    assert_eq!(exception["applicability"]["state"], "needs_clarification");
    assert!(item.text.contains("先补充文件"));
    cold.sources.end_run(temporary_run).unwrap();
    assert!(contributor.contribute(&context).is_err());
    // Rechecking a retired method is independent of the temporary file.
    reuse
        .lock()
        .unwrap()
        .parameters
        .retain(|p| p.key != "input_file");
    {
        reuse.lock().unwrap().expected_revision = old.revision;
    }
    assert!(contributor.contribute(&context).is_err());
    let remove_support = command(vec![targets[1].clone()], LifecycleAction::Delete);
    let second_port = ProcedureLifecycle::new(cold_examples, cold_methods, Arc::new(|_| true));
    assert!(second_port.apply(&remove_support).unwrap().complete);
    {
        reuse.lock().unwrap().expected_revision = confirmed.revision;
    }
    assert!(contributor.contribute(&context).is_err());
    eprintln!("prc_independent_reuse cleanup_ms={cleanup_ms:.3} cold_context_ms={context_ms:.3}");
}

#[test]
fn independent_replacement_without_its_own_confirmation_is_withdrawn() {
    let scope = UseScope::LongTerm;
    let s = Setup::new(scope.clone());
    let old = s.confirm();
    independent_definition(&s, &old.revision);
    let first = s.targets().remove(0);
    let command = command(vec![first], LifecycleAction::Delete);
    assert!(s.port(Arc::new(|_| true)).apply(&command).unwrap().complete);
    assert_eq!(s.count("prc_method_heads"), 0);
    assert_eq!(s.count("prc_method_revisions"), 0);
    assert_eq!(s.count("prc_examples"), 2);
}
fn command(targets: Vec<SourceRef>, action: LifecycleAction) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: targets.clone(),
            purpose: "authored-prc-lifecycle-contract".into(),
        },
        targets,
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}

#[test]
fn explicit_explanation_is_reviewable_revisions_bind_confirmation_and_old_details_are_removed() {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let scope = UseScope::LongTerm;
    let parent = root
        .input_text(
            ExampleKind::TemplateOnly,
            scope.clone(),
            "authorship-source",
            "明确编写的存储验证资料。".into(),
        )
        .evidence
        .remove(0);
    let open = |root: Root| {
        let Root {
            db, sources, repo, ..
        } = root;
        let examples = Arc::new(repo);
        let methods = Arc::new(MethodRepository::new(
            db.module_writer("PRC").unwrap(),
            db.read_view(),
            examples.clone(),
            sources.clone(),
            Arc::new(|_, _, _| true),
            Arc::new(at),
        ));
        (db, sources, examples, methods)
    };
    let (db, sources, examples, methods) = open(root);
    let id = EntityId::new();
    let mut explanation = MethodExplanation {
        operation: JobId::new(),
        method: id,
        expected: None,
        definition: ProcedureDraft {
            schema_version: 1,
            title: "自己讲解的阶段材料流程".into(),
            scope: MethodScope {
                project: None,
                audience: None,
                purpose: "当前项目资料准备".into(),
            },
            parameters: vec![ParameterDefinition {
                key: "project".into(),
                label: "本次项目".into(),
                value_type: ParameterType::Entity,
                required: true,
            }],
            steps: vec![MethodStep {
                key: "check".into(),
                instruction: "核对项目 ${project} 与旧备忘 TEST-OLD-17".into(),
                inputs: vec!["project".into()],
                outputs: vec![],
                verification: "逐一回读".into(),
                evidence: vec![],
            }],
            prerequisites: vec![],
            exceptions: vec![MethodException {
                condition: "当前原表未找到".into(),
                response: "等待补充资料".into(),
                reason: None,
                evidence: vec![],
            }],
            versions: vec![],
            unknowns: vec![],
            use_scope: scope.clone(),
        },
    };
    let mut invalid = explanation.clone();
    invalid.definition.steps[0].instruction = "使用 ${missing}".into();
    assert!(MethodRepository::explanation_text(&invalid).is_err());
    let text = MethodRepository::explanation_text(&explanation).unwrap();
    assert!(
        methods
            .explain(explanation.clone(), parent.clone(), &epochs())
            .is_err()
    );
    let old_explanation = explicit_user_proof(&sources, &parent, &scope, &text);
    let started = Instant::now();
    let draft = methods
        .explain(explanation.clone(), old_explanation.clone(), &epochs())
        .unwrap();
    let record_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(draft.procedure.state, ProcedureState::AwaitingReview);
    assert_eq!(draft.procedure.revision.number, 1);
    assert_eq!(
        methods
            .explain(explanation.clone(), old_explanation.clone(), &epochs())
            .unwrap()
            .procedure
            .revision,
        draft.procedure.revision
    );
    assert_eq!(methods.library(None, &epochs()).unwrap().0.len(), 1);
    assert!(
        methods
            .confirmed_in_project(None, &epochs())
            .unwrap()
            .methods
            .is_empty()
    );
    let old_confirmation = explicit_user_proof(
        &sources,
        &parent,
        &scope,
        &draft.procedure.confirmation_text(),
    );
    let confirm = |expected: RevisionRef, proof: EvidenceRef| MethodChange {
        operation: JobId::new(),
        expected,
        use_scope: scope.clone(),
        epochs: epochs(),
        action: MethodChangeAction::Confirm { proof },
    };
    let old = methods
        .change(confirm(draft.procedure.revision, old_confirmation.clone()))
        .unwrap();
    assert_eq!(old.state, ProcedureState::Confirmed);
    assert_eq!(
        methods
            .confirmed(id, &scope, &epochs())
            .unwrap()
            .references
            .len(),
        2
    );
    drop((db, sources, examples, methods));

    let (db, sources, examples, methods) = open(Root::open(temp.path()));
    assert_eq!(
        methods.library(None, &epochs()).unwrap().0[0]
            .procedure
            .revision,
        old.revision
    );
    explanation.operation = JobId::new();
    explanation.expected = Some(old.revision.clone());
    explanation.definition.steps[0].instruction = "按本次项目 ${project} 核对当前数据".into();
    let updated = explicit_user_proof(
        &sources,
        &parent,
        &scope,
        &MethodRepository::explanation_text(&explanation).unwrap(),
    );
    let revised = methods
        .explain(explanation, updated.clone(), &epochs())
        .unwrap();
    assert_eq!(revised.procedure.state, ProcedureState::NeedsRevalidation);
    assert_eq!(revised.procedure.revision.number, 3);
    assert!(
        methods
            .confirmed_in_project(None, &epochs())
            .unwrap()
            .methods
            .is_empty()
    );
    assert!(
        methods
            .change(confirm(old.revision, old_confirmation.clone()))
            .is_err()
    );
    assert!(matches!(
        methods.change(confirm(
            revised.procedure.revision.clone(),
            old_confirmation
        )),
        Err(ProcedureError::ConfirmationRequired)
    ));
    let new_confirmation = explicit_user_proof(
        &sources,
        &parent,
        &scope,
        &revised.procedure.confirmation_text(),
    );
    let confirmed = methods
        .change(confirm(
            revised.procedure.revision,
            new_confirmation.clone(),
        ))
        .unwrap();
    let port = ProcedureLifecycle::new(examples, methods.clone(), Arc::new(|_| true));
    let delete = command(
        vec![old_explanation.source.clone()],
        LifecycleAction::Delete,
    );
    assert!(port.apply(&delete).unwrap().complete);
    assert!(sources.apply(&delete).unwrap().complete);
    assert_eq!(
        methods
            .confirmed(id, &scope, &epochs())
            .unwrap()
            .procedure
            .revision,
        confirmed.revision
    );
    let history = db
        .read_view()
        .query(|read| {
            read.query_map("SELECT body_json FROM prc_method_revisions", [], |row| {
                row.get::<_, String>(0)
            })
        })
        .unwrap();
    assert_eq!(history.len(), 1);
    assert!(!history[0].contains("TEST-OLD-17"));
    let mut disable = MethodChange {
        operation: JobId::new(),
        expected: confirmed.revision,
        use_scope: scope.clone(),
        epochs: epochs(),
        action: MethodChangeAction::Disable {
            proof: new_confirmation,
        },
    };
    let proof = explicit_user_proof(
        &sources,
        &parent,
        &scope,
        &MethodRepository::change_confirmation_text(&disable).unwrap(),
    );
    disable.action = MethodChangeAction::Disable { proof };
    let saved = methods.change(disable).unwrap();
    assert_eq!(saved.state, ProcedureState::Disabled);
    assert_eq!(
        methods.library(None, &epochs()).unwrap().0[0]
            .procedure
            .revision,
        saved.revision
    );
    assert!(
        methods
            .confirmed_in_project(None, &epochs())
            .unwrap()
            .methods
            .is_empty()
    );
    eprintln!("prc_explanation record_single_ms={record_ms:.3} retained_revision_before_disable=4");
}
#[test]
fn actual_native_method_and_immutable_example_revisions_page_export_and_enter_lif_isolation() {
    let s = Setup::new(UseScope::LongTerm);
    let confirmed = s.confirm();
    let method = s
        .methods
        .get(confirmed.revision.entity_id, &UseScope::LongTerm, &epochs())
        .unwrap();
    let mut targets = s.targets();
    targets.push(
        method
            .procedure
            .confirmation
            .as_ref()
            .unwrap()
            .reference
            .source
            .clone(),
    );
    let c = command(targets, LifecycleAction::Export);
    let port = s.port(Arc::new(|_| true));
    let mut registry = ParticipantRegistry::default();
    registry.register(port.clone()).unwrap();
    registry
        .enable_persistent_type(DerivedType {
            name: "method.knowledge".into(),
            owner: "PRC",
            includes_original_binary: false,
        })
        .unwrap();
    let seq = s.db.memory_seq().unwrap();
    let all = port.export(&c, None, 128).unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(all.objects.len(), 5);
    assert_eq!(
        all.objects
            .iter()
            .filter(|o| o.kind == PortableKind::ProcedureExample)
            .count(),
        3
    );
    assert_eq!(
        all.objects
            .iter()
            .filter(|o| o.kind == PortableKind::Procedure)
            .count(),
        2
    );
    for object in &all.objects {
        assert_eq!(object.body["restored_execution_authority"], false);
        if object.kind == PortableKind::ProcedureExample {
            assert_eq!(
                object.revision.revision_id.as_uuid(),
                object.revision.entity_id.as_uuid()
            );
            assert_eq!(object.revision.number, 1);
        } else {
            assert_eq!(object.body["requires_review_after_restore"], true);
            assert!(object.body.get("operation").is_none());
        }
    }
    let mut ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = port.export(&c, cursor.as_deref(), 1).unwrap();
        ids.extend(page.objects.iter().map(|o| o.revision.revision_id));
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        ids,
        all.objects
            .iter()
            .map(|o| o.revision.revision_id)
            .collect::<Vec<_>>()
    );
    let providers: Vec<Arc<dyn LifecycleParticipant>> = vec![port.clone()];
    let plan =
        ExportPlan::collect(c.clone(), &providers, seq, vec![], at(), Arc::new(|_| true)).unwrap();
    let written = plan.write(s.temp.path()).unwrap();
    assert!(written.complete);
    let mut migrations = MigrationRegistry::default();
    for m in memoweave_lifecycle::migrations() {
        migrations.register(m).unwrap();
    }
    let isolated = Storage::open(
        s.temp.path().join("isolated.db"),
        DatabaseKey::from_bytes([197; 32]),
        &migrations,
    )
    .unwrap();
    assert_eq!(import_isolated(&written.directory, &isolated).unwrap(), 5);
    let witnesses = s.witnesses.lock().unwrap().clone();
    let path = s.temp.path().to_path_buf();
    let Setup {
        temp,
        db,
        sources,
        examples,
        methods,
        ..
    } = s;
    drop(plan);
    drop(providers);
    drop(registry);
    drop(port);
    drop(methods);
    drop(examples);
    drop(sources);
    drop(db);
    let root = Root::open(&path);
    *root.witnesses.lock().unwrap() = witnesses;
    let examples = Arc::new(root.repo);
    let methods = Arc::new(MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        examples.clone(),
        root.sources.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(at),
    ));
    let port = ProcedureLifecycle::new(examples, methods, Arc::new(|_| true));
    let cold = port.export(&c, None, 128).unwrap();
    assert_eq!(
        serde_json::to_value(cold.objects).unwrap(),
        serde_json::to_value(all.objects).unwrap()
    );
    drop(temp);
    println!(
        "PRC_PORTABLE actual_sqlcipher_ing_prc_lif=true native_method_history=2 immutable_examples=3 portable_objects=5 isolated_objects=5 cold_reopen_same_revisions=true model_is_authored_control=true restored_execution_authority=false"
    );
}
#[test]
fn deleting_or_excluding_one_example_withdraws_its_entire_candidate_and_confirmed_method_only() {
    for action in [LifecycleAction::Delete, LifecycleAction::Exclude] {
        let s = Setup::new(UseScope::LongTerm);
        s.confirm();
        let targets = s.targets();
        let removed = s
            .examples
            .get(s.saved.result.examples[0], &UseScope::LongTerm, &epochs())
            .unwrap();
        let independent = s.saved.result.examples[1];
        let port = s.port(Arc::new(|_| true));
        let c = command(vec![targets[0].clone()], action);
        assert_eq!(port.inspect(&c).unwrap().len(), 2);
        assert!(port.apply(&c).unwrap().complete);
        assert!(port.apply(&c).unwrap().complete);
        assert_eq!(s.count("prc_examples"), 2);
        assert_eq!(s.count("prc_candidates"), 0);
        assert_eq!(s.count("prc_method_heads"), 0);
        assert_eq!(s.count("prc_method_revisions"), 0);
        assert_eq!(s.count("prc_retired_objects"), 2);
        assert!(
            s.examples
                .get(removed.id, &UseScope::LongTerm, &epochs())
                .is_err()
        );
        assert!(
            s.examples
                .get(independent, &UseScope::LongTerm, &epochs())
                .is_ok()
        );
        assert!(s.sources.current(&targets[0], &UseScope::LongTerm).is_ok());
        let mut input = removed.input.clone();
        input.operation = JobId::new();
        assert!(s.examples.record(input).is_err());
        assert!(
            s.methods
                .get(
                    s.saved.result.candidate.revision.entity_id,
                    &UseScope::LongTerm,
                    &epochs()
                )
                .is_err()
        );
        assert!(
            s.examples
                .candidate(
                    s.saved.result.candidate.revision.entity_id,
                    &UseScope::LongTerm,
                    &epochs()
                )
                .is_err()
        );
        let mut conflict = c.clone();
        conflict.targets = vec![targets[1].clone()];
        conflict.scope.allowed_sources = conflict.targets.clone();
        assert!(port.apply(&conflict).is_err());
        assert!(
            s.examples
                .get(independent, &UseScope::LongTerm, &epochs())
                .is_ok()
        );
        let export = command(
            vec![targets[1].clone(), targets[2].clone()],
            LifecycleAction::Export,
        );
        assert_eq!(port.export(&export, None, 128).unwrap().objects.len(), 2);
        let cold = Root::open(s.temp.path());
        assert!(
            cold.repo
                .get(removed.id, &UseScope::LongTerm, &epochs())
                .is_err()
        );
        assert!(cold.repo.record(removed.input.clone()).is_err());
    }
}
#[test]
fn reindex_can_rebuild_one_logical_instance_under_new_proof_without_reviving_its_old_method() {
    let s = Setup::new(UseScope::LongTerm);
    s.confirm();
    let targets = s.targets();
    let old = s
        .examples
        .get(s.saved.result.examples[0], &UseScope::LongTerm, &epochs())
        .unwrap();
    let port = s.port(Arc::new(|_| true));
    let c = command(vec![targets[0].clone()], LifecycleAction::Reindex);
    port.apply(&c).unwrap();
    assert_eq!(s.count("prc_source_denials"), 0);
    let mut input = old.input.clone();
    input.operation = JobId::new();
    let fresh = s.examples.record(input).unwrap();
    assert_ne!(fresh.id, old.id);
    assert_eq!(fresh.logical_instance, old.logical_instance);
    assert!(
        s.examples
            .get(old.id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
    assert!(
        s.methods
            .get(
                s.saved.result.candidate.revision.entity_id,
                &UseScope::LongTerm,
                &epochs()
            )
            .is_err()
    );
    let mut examples = s.saved.result.examples.clone();
    examples[0] = fresh.id;
    let extractor = MethodExtractor::new(
        Arc::new(Model {
            raw: proposed_method(),
            calls: Arc::new(AtomicUsize::new(0)),
            revoke: None,
        }),
        s.examples.clone(),
        s.sources.clone(),
        Arc::new(|_| true),
    )
    .unwrap();
    let request = MethodExtractionRequest {
        operation: JobId::new(),
        examples,
        scope: s.saved.result.candidate.draft.scope.clone(),
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
        at: at(),
    };
    let result = extractor.extract(&request).unwrap();
    assert_eq!(result.independent_executed_instances, 3);
    let saved = s
        .examples
        .save_candidate(request.operation, result, &epochs())
        .unwrap();
    let adopted = s
        .methods
        .adopt_candidate(
            JobId::new(),
            saved.result.candidate.revision.entity_id,
            &UseScope::LongTerm,
            &epochs(),
        )
        .unwrap();
    assert_ne!(
        adopted.procedure.revision.entity_id,
        s.saved.result.candidate.revision.entity_id
    );
    assert_eq!(adopted.procedure.state, ProcedureState::Candidate);
    assert!(adopted.procedure.confirmation.is_none());
}
#[test]
fn exact_scope_changed_cursors_final_authority_and_r1_export_fail_closed() {
    let s = Setup::new(UseScope::LongTerm);
    let targets = s.targets();
    let port = s.port(Arc::new(|_| true));
    let c = command(targets.clone(), LifecycleAction::Export);
    let first = port.export(&c, None, 1).unwrap();
    assert!(port.export(&c, None, 0).is_err());
    assert!(port.export(&c, None, 129).is_err());
    assert!(port.export(&c, Some("invalid"), 1).is_err());
    let mut wrong = c.clone();
    wrong.scope.allowed_sources.clear();
    assert!(port.inspect(&wrong).is_err());
    wrong = c.clone();
    wrong.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(port.apply(&wrong).is_err());
    let confirmed = s.confirm();
    // The new confirmation source is outside this export selection, so the
    // selected historical projection may remain unchanged.
    s.methods
        .change(MethodChange {
            operation: JobId::new(),
            expected: confirmed.revision,
            use_scope: UseScope::LongTerm,
            epochs: epochs(),
            action: MethodChangeAction::RequireRevalidation,
        })
        .unwrap();
    assert!(port.export(&c, first.next.as_deref(), 1).is_err());
    let checks = Arc::new(AtomicUsize::new(0));
    let checked = checks.clone();
    let port = s.port(Arc::new(move |_| {
        checked.fetch_add(1, Ordering::SeqCst) == 0
    }));
    let delete = command(vec![targets[0].clone()], LifecycleAction::Delete);
    assert!(port.apply(&delete).is_err());
    assert_eq!(s.count("prc_lifecycle_operations"), 0);
    assert_eq!(s.count("prc_source_denials"), 0);
    assert_eq!(s.count("prc_retired_objects"), 0);
    assert_eq!(s.count("prc_examples"), 3);
    let scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let r1 = Setup::new(scope.clone());
    let port = r1.port(Arc::new(|_| true));
    let c = command(r1.targets(), LifecycleAction::Export);
    let seq = r1.db.memory_seq().unwrap();
    assert!(port.export(&c, None, 128).unwrap().objects.is_empty());
    assert_eq!(r1.db.memory_seq().unwrap(), seq);
    assert_eq!(seq, 0);
    if let UseScope::RunOnly { run_id } = scope {
        r1.methods.end_run(run_id).unwrap();
        r1.examples.end_run(run_id).unwrap();
    }
    assert!(
        r1.methods
            .get(
                r1.saved.result.candidate.revision.entity_id,
                &scope,
                &epochs()
            )
            .is_err()
    );
}
