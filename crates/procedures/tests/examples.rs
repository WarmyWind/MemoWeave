//! Actual SQLCipher/ING storage, authored Root authority; not natural execution or extraction quality.
#[path = "cases/lifecycle.rs"]
mod lifecycle_cases;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_procedures::*;
use memoweave_storage::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
fn at() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
struct Root {
    db: Storage,
    sources: Arc<SourceStore>,
    repo: ExampleRepository,
    allowed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    cutoff: Arc<AtomicUsize>,
    witnesses: Arc<Mutex<BTreeMap<String, ExampleWitness>>>,
}
impl Root {
    fn open(path: &Path) -> Self {
        let mut migrations = MigrationRegistry::default();
        migrations
            .register(memoweave_ingestion::migration())
            .unwrap();
        for registration in [
            memoweave_ingestion::binary_retention_migration(),
            memoweave_ingestion::canonical_links::canonical_links_migration(),
            memoweave_ingestion::lifecycle_migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            memoweave_retrieval::migration(),
            memoweave_retrieval::index_generation::semantic_migration(),
            memoweave_retrieval::lifecycle::lifecycle_migration(),
        ] {
            migrations.register(registration).unwrap();
        }
        migrations
            .register(memoweave_procedures::migration())
            .unwrap();
        migrations
            .register(memoweave_procedures::candidate_migration())
            .unwrap();
        migrations
            .register(memoweave_procedures::method_migration())
            .unwrap();
        migrations
            .register(memoweave_procedures::lifecycle::lifecycle_migration())
            .unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([125; 16]), [126; 32]);
        let db = Storage::open(
            path.join("main.db"),
            key.database_key().unwrap(),
            &migrations,
        )
        .unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let flag = allowed.clone();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
            Arc::new(move |_, _| flag.load(Ordering::Acquire)),
        ));
        let witnesses: Arc<Mutex<BTreeMap<String, ExampleWitness>>> = Arc::default();
        let authority = witnesses.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let cutoff = Arc::new(AtomicUsize::new(usize::MAX));
        let c = calls.clone();
        let limit = cutoff.clone();
        let flag = allowed.clone();
        let repo = ExampleRepository::new(
            db.module_writer("PRC").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(move |input| {
                authority
                    .lock()
                    .unwrap()
                    .get(&input.evidence[0].source.idempotency_key())
                    .cloned()
                    .ok_or(ProcedureError::Unavailable)
            }),
            Arc::new(move |_| {
                flag.load(Ordering::Acquire)
                    && c.fetch_add(1, Ordering::SeqCst) < limit.load(Ordering::SeqCst)
            }),
            Arc::new(at),
        );
        Self {
            db,
            sources,
            repo,
            allowed,
            calls,
            cutoff,
            witnesses,
        }
    }
    fn input(&self, kind: ExampleKind, scope: UseScope, logical: &str) -> ExampleInput {
        let text = format!(
            "明确编写的实例契约：{logical}。真实执行分类仅由Root测试权威提供，不作为自然工作质量证据。"
        );
        self.input_text(kind, scope, logical, text)
    }
    fn input_text(
        &self,
        kind: ExampleKind,
        scope: UseScope,
        logical: &str,
        text: String,
    ) -> ExampleInput {
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let record = SourceRecord {
            schema_version: 1,
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::ImportedDocument,
            resource: Resource {
                channel: Channel::File,
                id: format!("explicit-method-contract-{logical}"),
            },
            display_name: "方法实例契约测试".into(),
            mime_type: "text/plain".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at() },
                captured_at: at(),
                received_at: at(),
                recorded_at: at(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: if matches!(scope, UseScope::RunOnly { .. }) {
                ImportPurpose::ThisRun
            } else {
                ImportPurpose::Background
            },
            use_scope: scope.clone(),
            availability: SourceAvailability {
                raw: pending.clone(),
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs(),
        };
        let source = self.sources.accept(record, text.as_bytes()).unwrap();
        let source = self
            .sources
            .publish_representation(
                &source.source,
                &source.revision,
                RepresentationView {
                    source: source.source.clone(),
                    revision: source.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: text.clone(),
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
        self.witnesses.lock().unwrap().insert(
            source.source.idempotency_key(),
            ExampleWitness {
                logical_instance: logical.into(),
                kind,
                occurred: source.time.occurred.clone(),
                native_attempt: None,
            },
        );
        ExampleInput {
            operation: JobId::new(),
            event_ids: vec![EntityId::new()],
            evidence: vec![EvidenceRef {
                source: source.source,
                source_revision: source.revision,
                locator: EvidenceLocator::Text {
                    unit: DocumentUnit::Text,
                    start_char: 0,
                    end_char: text.chars().count() as u32,
                },
            }],
            parameters: vec![],
            use_scope: scope,
            epochs: epochs(),
        }
    }
    fn count(&self) -> u32 {
        self.db
            .read_view()
            .query(|c| c.query_row("SELECT count(*) FROM prc_examples", [], |r| r.get(0)))
            .unwrap()
    }
}

struct Model {
    raw: serde_json::Value,
    calls: Arc<AtomicUsize>,
    revoke: Option<Arc<AtomicBool>>,
}
struct PublicDiagnosticProvider(Arc<dyn memoweave_model_gateway::ModelProvider>);
impl memoweave_model_gateway::ModelProvider for PublicDiagnosticProvider {
    fn capability(&self) -> memoweave_model_gateway::Capability {
        self.0.capability()
    }
    fn model_identity(&self) -> &str {
        self.0.model_identity()
    }
    fn request_epochs(&self, job: JobId, captured: &Epochs) -> Epochs {
        self.0.request_epochs(job, captured)
    }
    fn infer(
        &self,
        r: &memoweave_model_gateway::InferenceRequest,
    ) -> std::result::Result<
        memoweave_model_gateway::InferenceResult,
        memoweave_model_gateway::InferenceError,
    > {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = workspace.join("artifacts/procedures");
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(
            output.join("public-diagnostic-request.json"),
            serde_json::to_vec_pretty(r).unwrap(),
        )
        .unwrap();
        let result = self.0.infer(r);
        if let Ok(value) = &result {
            std::fs::write(
                output.join("public-diagnostic-result.json"),
                serde_json::to_vec_pretty(value).unwrap(),
            )
            .unwrap();
        }
        if let Err(error) = &result {
            eprintln!("PRC_PUBLIC_FIXTURE_INFERENCE_ERROR {error:?}");
        }
        result
    }
}
impl memoweave_model_gateway::ModelProvider for Model {
    fn capability(&self) -> memoweave_model_gateway::Capability {
        memoweave_model_gateway::Capability::StructuredGeneration
    }
    fn model_identity(&self) -> &str {
        "authored-contract-model-not-actual-inference"
    }
    fn infer(
        &self,
        r: &memoweave_model_gateway::InferenceRequest,
    ) -> std::result::Result<
        memoweave_model_gateway::InferenceResult,
        memoweave_model_gateway::InferenceError,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(flag) = &self.revoke {
            flag.store(false, Ordering::Release)
        }
        Ok(memoweave_model_gateway::InferenceResult {
            request_id: r.request_id,
            model_identity: r.model_identity.clone(),
            input_revision: r.input_revision.clone(),
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output: memoweave_model_gateway::InferenceOutput::StructuredGeneration {
                data: self.raw.clone(),
            },
            processing_ms: 1,
            warnings: vec![],
        })
    }
}
fn proposed_method() -> serde_json::Value {
    serde_json::json!({"title":"编写的阶段资料准备方法候选","steps":[
      {"action":"读取资料","sources":["S1","S2"],"verification":"检查输入版本"},
      {"action":"核对数据","sources":["S1","S2"],"verification":"核对来源与差异"},
      {"action":"生成草稿","sources":["S1","S2"],"verification":"独立回读后再交付"}],
      "exceptions":[{"condition":"输入文件缺失","response":"请求补充资料，不伪造结果","source":"S3"}]})
}
fn extraction_root() -> (tempfile::TempDir, Root, MethodExtractionRequest) {
    extraction_root_scope(UseScope::LongTerm)
}
fn extraction_root_scope(scope: UseScope) -> (tempfile::TempDir, Root, MethodExtractionRequest) {
    extraction_root_with_details(scope, ["", ""])
}
fn extraction_root_with_details(
    scope: UseScope,
    normal_details: [&str; 2],
) -> (tempfile::TempDir, Root, MethodExtractionRequest) {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let mut ids = Vec::new();
    for (logical, kind, text, detail) in [
        (
            "normal-a",
            ExampleKind::ExecutedNormal,
            "编写的常规实例A：读取资料，核对数据，生成草稿。",
            normal_details[0],
        ),
        (
            "normal-b",
            ExampleKind::ExecutedNormal,
            "编写的常规实例B：读取资料，核对数据，生成草稿。",
            normal_details[1],
        ),
        (
            "exception-c",
            ExampleKind::ExecutedException,
            "编写的例外实例C：输入文件缺失，尚未生成草稿，业务原因未知。",
            "",
        ),
    ] {
        let input = root.input_text(kind, scope.clone(), logical, format!("{text}{detail}"));
        ids.push(root.repo.record(input).unwrap().id);
    }
    let request = MethodExtractionRequest {
        operation: JobId::new(),
        examples: ids,
        scope: MethodScope {
            project: None,
            audience: None,
            purpose: "编写的资料准备契约验证".into(),
        },
        use_scope: scope,
        epochs: epochs(),
        at: at(),
    };
    (temp, root, request)
}

#[test]
fn candidate_restart_and_source_change_preserve_history_but_deny_stale_body() {
    let (temp, root, request) = extraction_root();
    let witnesses = root.witnesses.lock().unwrap().clone();
    let resolver = root.sources.clone();
    let sources = resolver.clone();
    let repo = Arc::new(root.repo);
    let model = Arc::new(Model {
        raw: proposed_method(),
        calls: Arc::new(AtomicUsize::new(0)),
        revoke: None,
    });
    let extractor =
        MethodExtractor::new(model, repo.clone(), resolver, Arc::new(|_| true)).unwrap();
    let result = extractor.extract(&request).unwrap();
    let saved = repo
        .save_candidate(request.operation, result, &epochs())
        .unwrap();
    let id = saved.result.candidate.revision.entity_id;
    let dep = saved.result.candidate.draft.steps[0].evidence[0].clone();
    assert_eq!(
        root.db
            .read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM prc_candidates", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        1
    );
    drop(extractor);
    drop(repo);
    drop(sources);
    drop(root.db);
    drop(root.sources);
    let root = Root::open(temp.path());
    *root.witnesses.lock().unwrap() = witnesses;
    assert_eq!(
        root.repo
            .candidate(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .result
            .candidate
            .revision
            .entity_id,
        id
    );
    let current = root
        .sources
        .current(&dep.source, &UseScope::LongTerm)
        .unwrap();
    let view = root.sources.view(&dep.source, &UseScope::LongTerm).unwrap();
    let mut replacement = view;
    replacement.units[0]
        .text
        .push_str(" 新修订必须重新核对方法");
    root.sources
        .publish_representation(&dep.source, &current.revision, replacement, false)
        .unwrap();
    assert!(
        root.repo
            .candidate(id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
    assert_eq!(
        root.db
            .read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM prc_candidates", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        1
    );
}
#[test]
fn temporary_candidate_with_its_examples_never_leaves_rows_and_end_run_removes_four_objects() {
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let (_temp, root, request) = extraction_root_scope(scope.clone());
    let resolver = root.sources.clone();
    let repo = Arc::new(root.repo);
    let model = Arc::new(Model {
        raw: proposed_method(),
        calls: Arc::new(AtomicUsize::new(0)),
        revoke: None,
    });
    let extractor =
        MethodExtractor::new(model, repo.clone(), resolver, Arc::new(|_| true)).unwrap();
    let result = extractor.extract(&request).unwrap();
    let saved = repo
        .save_candidate(request.operation, result, &epochs())
        .unwrap();
    let id = saved.result.candidate.revision.entity_id;
    assert_eq!(root.db.memory_seq().unwrap(), 0);
    assert_eq!(
        root.db
            .read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM prc_candidates", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        0
    );
    assert_eq!(repo.end_run(run).unwrap(), 4);
    assert!(repo.candidate(id, &scope, &epochs()).is_err());
    assert_eq!(root.sources.end_run(run).unwrap(), 3);
}

fn explicit_user_proof(
    sources: &SourceStore,
    parent: &EvidenceRef,
    scope: &UseScope,
    text: &str,
) -> EvidenceRef {
    let mut record = sources.current(&parent.source, scope).unwrap();
    record.source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    record.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    record.kind = SourceKind::UserCorrection;
    record.resource = Resource {
        channel: Channel::TextInput,
        id: "explicit-method-user-command-fixture".into(),
    };
    record.content_sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
    record.content_bytes = text.len() as u64;
    record.processing = ProcessingState::Received;
    let pending = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    record.availability = SourceAvailability {
        raw: pending.clone(),
        transcript: pending.clone(),
        excerpt: pending.clone(),
        image: pending,
    };
    let record = sources.accept(record, text.as_bytes()).unwrap();
    let record = sources
        .publish_representation(
            &record.source,
            &record.revision,
            RepresentationView {
                source: record.source.clone(),
                revision: record.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: text.into(),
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
    EvidenceRef {
        source: record.source,
        source_revision: record.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}
#[test]
fn real_method_history_confirm_edit_disable_and_replayed_confirmation_never_overwrite_new_head() {
    let (_temp, root, request) = extraction_root();
    let resolver = root.sources.clone();
    let repo = Arc::new(root.repo);
    let model = Arc::new(Model {
        raw: proposed_method(),
        calls: Arc::new(AtomicUsize::new(0)),
        revoke: None,
    });
    let extractor =
        MethodExtractor::new(model, repo.clone(), resolver.clone(), Arc::new(|_| true)).unwrap();
    let result = extractor.extract(&request).unwrap();
    let saved = repo
        .save_candidate(request.operation, result, &epochs())
        .unwrap();
    let id = saved.result.candidate.revision.entity_id;
    let parent = saved.result.candidate.draft.steps[0].evidence[0].clone();
    let methods = MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        repo.clone(),
        resolver.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(at),
    );
    let adopted = methods
        .adopt_candidate(JobId::new(), id, &UseScope::LongTerm, &epochs())
        .unwrap();
    let proof = explicit_user_proof(
        &resolver,
        &parent,
        &UseScope::LongTerm,
        &adopted.procedure.confirmation_text(),
    );
    let confirmation = MethodChange {
        operation: JobId::new(),
        expected: adopted.procedure.revision,
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
        action: MethodChangeAction::Confirm { proof },
    };
    let confirmed = methods.change(confirmation.clone()).unwrap();
    assert_eq!(confirmed.state, ProcedureState::Confirmed);
    assert_eq!(confirmed.revision.number, 2);
    for _ in 0..10 {
        assert_eq!(
            methods.change(confirmation.clone()).unwrap().revision,
            confirmed.revision
        );
    }
    let old = methods.get(id, &UseScope::LongTerm, &epochs()).unwrap();
    let mut draft = old.procedure.draft.clone();
    draft.scope.project = Some(EntityId::new());
    draft.title = "明确用户修正后的阶段方法".into();
    let mut edit = MethodChange {
        operation: JobId::new(),
        expected: old.procedure.revision,
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
        action: MethodChangeAction::Edit {
            draft: Box::new(draft),
            proof: parent.clone(),
        },
    };
    let proof = explicit_user_proof(
        &resolver,
        &parent,
        &UseScope::LongTerm,
        &MethodRepository::change_confirmation_text(&edit).unwrap(),
    );
    if let MethodChangeAction::Edit { proof: target, .. } = &mut edit.action {
        *target = proof;
    }
    let changed = methods.change(edit).unwrap();
    assert_eq!(changed.state, ProcedureState::NeedsRevalidation);
    assert_eq!(changed.revision.number, 3);
    assert_eq!(
        methods.change(confirmation).unwrap().revision,
        changed.revision
    );
    let current = methods.get(id, &UseScope::LongTerm, &epochs()).unwrap();
    assert_eq!(current.procedure.draft.title, "明确用户修正后的阶段方法");
    assert!(current.procedure.confirmation.is_none());
    let mut disable = MethodChange {
        operation: JobId::new(),
        expected: current.procedure.revision,
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
        action: MethodChangeAction::Disable {
            proof: parent.clone(),
        },
    };
    let proof = explicit_user_proof(
        &resolver,
        &parent,
        &UseScope::LongTerm,
        &MethodRepository::change_confirmation_text(&disable).unwrap(),
    );
    if let MethodChangeAction::Disable { proof: target } = &mut disable.action {
        *target = proof;
    }
    let disabled = methods.change(disable).unwrap();
    assert_eq!(disabled.state, ProcedureState::Disabled);
    assert_eq!(disabled.revision.number, 4);
    assert_eq!(
        root.db
            .read_view()
            .query(|c| c.query_row(
                "SELECT count(*) FROM prc_method_revisions WHERE method_id=?1",
                [id.to_string()],
                |r| r.get::<_, u32>(0)
            ))
            .unwrap(),
        4
    );
}
#[test]
fn source_change_and_restrictive_method_control_return_metadata_without_stale_body() {
    let (_temp, root, request) = extraction_root();
    let resolver = root.sources.clone();
    let repo = Arc::new(root.repo);
    let extractor = MethodExtractor::new(
        Arc::new(Model {
            raw: proposed_method(),
            calls: Arc::new(AtomicUsize::new(0)),
            revoke: None,
        }),
        repo.clone(),
        resolver.clone(),
        Arc::new(|_| true),
    )
    .unwrap();
    let result = extractor.extract(&request).unwrap();
    let saved = repo
        .save_candidate(request.operation, result, &epochs())
        .unwrap();
    let id = saved.result.candidate.revision.entity_id;
    let methods = MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        repo.clone(),
        resolver.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(at),
    );
    let adopted = methods
        .adopt_candidate(JobId::new(), id, &UseScope::LongTerm, &epochs())
        .unwrap();
    let parent = adopted.procedure.draft.steps[0].evidence[0].clone();
    let source = resolver
        .current(&parent.source, &UseScope::LongTerm)
        .unwrap();
    let mut view = resolver.view(&parent.source, &UseScope::LongTerm).unwrap();
    view.units[0].text.push_str(" actual new version");
    resolver
        .publish_representation(&parent.source, &source.revision, view, false)
        .unwrap();
    assert!(methods.get(id, &UseScope::LongTerm, &epochs()).is_err());
    let receipt = methods
        .change(MethodChange {
            operation: JobId::new(),
            expected: adopted.procedure.revision,
            use_scope: UseScope::LongTerm,
            epochs: epochs(),
            action: MethodChangeAction::RequireRevalidation,
        })
        .unwrap();
    assert_eq!(receipt.state, ProcedureState::NeedsRevalidation);
    let serialized = serde_json::to_string(&receipt).unwrap();
    assert!(!serialized.contains("steps"));
    assert!(!serialized.contains("instruction"));
    assert!(methods.get(id, &UseScope::LongTerm, &epochs()).is_err());
}
#[test]
fn temporary_methods_are_ram_only_and_cannot_reappear_after_end_run() {
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let (_temp, root, request) = extraction_root_scope(scope.clone());
    let resolver = root.sources.clone();
    let repo = Arc::new(root.repo);
    let extractor = MethodExtractor::new(
        Arc::new(Model {
            raw: proposed_method(),
            calls: Arc::new(AtomicUsize::new(0)),
            revoke: None,
        }),
        repo.clone(),
        resolver.clone(),
        Arc::new(|_| true),
    )
    .unwrap();
    let result = extractor.extract(&request).unwrap();
    let saved = repo
        .save_candidate(request.operation, result, &epochs())
        .unwrap();
    let id = saved.result.candidate.revision.entity_id;
    let methods = MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        repo.clone(),
        resolver,
        Arc::new(|_, _, _| true),
        Arc::new(at),
    );
    let operation = JobId::new();
    methods
        .adopt_candidate(operation, id, &scope, &epochs())
        .unwrap();
    assert_eq!(root.db.memory_seq().unwrap(), 0);
    assert_eq!(
        root.db
            .read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM prc_method_revisions", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        0
    );
    assert_eq!(methods.end_run(run).unwrap(), 1);
    assert!(methods.get(id, &scope, &epochs()).is_err());
    assert!(
        methods
            .adopt_candidate(operation, id, &scope, &epochs())
            .is_err()
    );
    assert!(
        methods
            .adopt_candidate(JobId::new(), id, &scope, &epochs())
            .is_err()
    );
    assert_eq!(root.db.memory_seq().unwrap(), 0);
}
#[test]
fn competing_method_updates_and_restart_preserve_one_current_head() {
    let (temp, root, request) = extraction_root();
    let known = root.witnesses.lock().unwrap().clone();
    let (id, expected, change) = {
        let resolver = root.sources.clone();
        let repo = Arc::new(root.repo);
        let extractor = MethodExtractor::new(
            Arc::new(Model {
                raw: proposed_method(),
                calls: Arc::new(AtomicUsize::new(0)),
                revoke: None,
            }),
            repo.clone(),
            resolver.clone(),
            Arc::new(|_| true),
        )
        .unwrap();
        let result = extractor.extract(&request).unwrap();
        let saved = repo
            .save_candidate(request.operation, result, &epochs())
            .unwrap();
        let id = saved.result.candidate.revision.entity_id;
        let methods = MethodRepository::new(
            root.db.module_writer("PRC").unwrap(),
            root.db.read_view(),
            repo,
            resolver,
            Arc::new(|_, _, _| true),
            Arc::new(at),
        );
        let adopted = methods
            .adopt_candidate(JobId::new(), id, &UseScope::LongTerm, &epochs())
            .unwrap();
        let make = || MethodChange {
            operation: JobId::new(),
            expected: adopted.procedure.revision.clone(),
            use_scope: UseScope::LongTerm,
            epochs: epochs(),
            action: MethodChangeAction::RequireRevalidation,
        };
        let a = make();
        let b = make();
        let changes = [a.clone(), b.clone()];
        let outcomes = std::thread::scope(|s| {
            let left = s.spawn(|| methods.change(a));
            let right = s.spawn(|| methods.change(b));
            [left.join().unwrap(), right.join().unwrap()]
        });
        assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
        let winner = outcomes.iter().position(|r| r.is_ok()).unwrap();
        let receipt = outcomes[winner].as_ref().unwrap();
        assert_eq!(receipt.revision.number, 2);
        (id, receipt.revision.clone(), changes[winner].clone())
    };
    drop(root.db);
    drop(root.sources);
    let root = Root::open(temp.path());
    *root.witnesses.lock().unwrap() = known;
    let repo = Arc::new(root.repo);
    let methods = MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        repo,
        root.sources.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(at),
    );
    assert_eq!(
        methods
            .get(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .procedure
            .revision,
        expected
    );
    assert_eq!(methods.change(change).unwrap().revision, expected);
    assert_eq!(
        root.db
            .read_view()
            .query(|c| c.query_row(
                "SELECT count(*) FROM prc_method_revisions WHERE method_id=?1",
                [id.to_string()],
                |r| r.get::<_, u32>(0)
            ))
            .unwrap(),
        2
    );
}
#[test]
fn three_example_candidate_has_two_independent_literal_supports_per_step_and_preserves_exception() {
    let (_temp, root, request) = extraction_root();
    let calls = Arc::new(AtomicUsize::new(0));
    let resolver = root.sources.clone();
    let examples = Arc::new(root.repo);
    let repository = examples.clone();
    let extractor = MethodExtractor::new(
        Arc::new(Model {
            raw: proposed_method(),
            calls: calls.clone(),
            revoke: None,
        }),
        examples,
        resolver,
        Arc::new(|_| true),
    )
    .unwrap();
    let result = extractor.extract(&request).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(result.candidate.state, ProcedureState::Candidate);
    assert_eq!(result.independent_executed_instances, 3);
    assert_eq!(result.candidate.draft.steps.len(), 3);
    assert!(
        result
            .candidate
            .draft
            .steps
            .iter()
            .all(|s| s.evidence.len() == 2)
    );
    assert_eq!(
        result.candidate.draft.exceptions[0].condition,
        "输入文件缺失"
    );
    assert!(result.candidate.draft.exceptions[0].reason.is_none());
    assert!(!result.candidate.draft.unknowns.is_empty());
    assert!(result.candidate.confirmation.is_none());
    let candidate = repository
        .save_candidate(request.operation, result.clone(), &epochs())
        .unwrap();
    let id = candidate.result.candidate.revision.entity_id;
    for _ in 0..20 {
        let mut replay = result.clone();
        replay.candidate.revision.entity_id = EntityId::new();
        replay.candidate.revision.revision_id = RevisionId::new();
        assert_eq!(
            repository
                .save_candidate(request.operation, replay, &epochs())
                .unwrap()
                .result
                .candidate
                .revision
                .entity_id,
            id
        );
    }
    assert_eq!(
        repository
            .candidate(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .result
            .candidate
            .state,
        ProcedureState::Candidate
    );
}
#[test]
fn generated_step_without_exact_or_independent_support_and_late_revocation_are_rejected() {
    for case in [
        "unsupported_action",
        "same_instance_twice",
        "invented_alias",
        "exception_from_normal",
        "revoked",
        "reversed_order",
    ] {
        let (_temp, root, request) = extraction_root();
        let mut raw = proposed_method();
        match case {
            "reversed_order" => raw["steps"].as_array_mut().unwrap().reverse(),
            "unsupported_action" => {
                raw["steps"][0]["action"] = serde_json::json!("已经完成对外交付")
            }
            "same_instance_twice" => raw["steps"][0]["sources"][1] = serde_json::json!("S1"),
            "invented_alias" => raw["steps"][0]["sources"][1] = serde_json::json!("S999"),
            "exception_from_normal" => raw["exceptions"][0]["source"] = serde_json::json!("S1"),
            _ => {}
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let flag = root.allowed.clone();
        let resolver = root.sources.clone();
        let examples = Arc::new(root.repo);
        let extractor = MethodExtractor::new(
            Arc::new(Model {
                raw,
                calls,
                revoke: (case == "revoked").then_some(flag),
            }),
            examples,
            resolver,
            Arc::new(|_| true),
        )
        .unwrap();
        assert!(extractor.extract(&request).is_err(), "{case}");
    }
}

#[test]
#[ignore = "Actual public-document native file workflows and local AppContainer Qwen; requires acquired corpus/models"]
fn actual_local_model_extracts_candidate_from_two_native_preparations_and_one_real_missing_input() {
    use memoweave_domain::ports::*;
    use memoweave_model_gateway::*;
    use memoweave_procedures::lifecycle::ProcedureLifecycle;
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let documents = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["kind"] == "document")
        .take(2)
        .collect::<Vec<_>>();
    assert_eq!(documents.len(), 2);
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let mut records = Vec::new();
    let mut native_traces = Vec::new();
    for (index, row) in documents.iter().enumerate() {
        let original = workspace
            .join("data/public/raw")
            .join(row["relative_path"].as_str().unwrap());
        let bytes = std::fs::read(&original).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(row["sha256"], sha);
        let text = String::from_utf8(bytes.clone()).unwrap();
        let excerpt = text.lines().take(12).collect::<Vec<_>>().join("\n");
        let artifact = temp.path().join(format!("public-preparation-{index}.md"));
        let draft = format!(
            "# 公开工程资料草稿\n\n来源：{}\n\n{excerpt}\n\n待核对，不表示业务验收或对外交付。\n",
            row["id"].as_str().unwrap()
        );
        std::fs::write(&artifact, draft.as_bytes()).unwrap();
        let readback = std::fs::read(&artifact).unwrap();
        assert_eq!(readback, draft.as_bytes());
        let output_sha = format!("{:x}", Sha256::digest(&readback));
        // This trace is generated only after real reads, hash checks, writes
        // and independent readback. It attests this program's local actions,
        // never the publisher's/human's business workflow or reasoning.
        let trace = format!(
            "本机测试程序实际执行记录{index}：读取资料，核对字节与版本，生成草稿。输入SHA256={sha}，输出SHA256={output_sha}，独立回读一致。核对仅限字节/版本，不表示业务数据已核实；业务原因未观察到。"
        );
        let mut input = root.input_text(
            ExampleKind::ExecutedNormal,
            UseScope::LongTerm,
            &format!("native-public-run-{index}"),
            trace.clone(),
        );
        let parent = input.evidence[0].clone();
        // The native producer knows its emitted action boundaries. Send exact
        // action spans, retaining the full immutable trace in ING for audit.
        input.evidence = ["读取资料", "核对字节与版本", "生成草稿"]
            .into_iter()
            .map(|action| {
                let byte = trace.find(action).unwrap();
                let start = trace[..byte].chars().count() as u32;
                EvidenceRef {
                    source: parent.source.clone(),
                    source_revision: parent.source_revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::Text,
                        start_char: start,
                        end_char: start + action.chars().count() as u32,
                    },
                }
            })
            .collect();
        let record = root.repo.record(input).unwrap();
        records.push(record);
        native_traces.push(serde_json::json!({"source_id":row["id"],"source_sha256":sha,"output_sha256":output_sha,"native_read_write_readback":true,"native_occurrence":at()}));
    }
    let missing = temp.path().join("deliberately-missing-public-input.md");
    let failure = std::fs::read(&missing).unwrap_err();
    assert_eq!(failure.kind(), std::io::ErrorKind::NotFound);
    let trace = "本机测试程序实际例外执行记录：输入文件缺失。读取操作返回NotFound，未生成草稿；业务原因未知，不能强行统一成成功步骤。";
    let input = root.input_text(
        ExampleKind::ExecutedException,
        UseScope::LongTerm,
        "native-public-missing-input",
        trace.into(),
    );
    records.push(root.repo.record(input).unwrap());
    // Opening a template does not make a fourth executed run.
    let _template = std::fs::read(
        workspace
            .join("data/public/raw")
            .join(documents[0]["relative_path"].as_str().unwrap()),
    )
    .unwrap();
    let input = root.input_text(
        ExampleKind::TemplateOnly,
        UseScope::LongTerm,
        "native-public-template-only",
        "本机程序仅打开模板查看，没有执行资料准备流程。".into(),
    );
    records.push(root.repo.record(input).unwrap());
    let python = std::path::PathBuf::from(
        std::env::var_os("MEMOWEAVE_BASE_PYTHON").expect("base Python required"),
    );
    let local = Arc::new(
        LocalProvider::open(config_for_install(&workspace, python, "understanding")).unwrap(),
    );
    let request = MethodExtractionRequest {
        operation: JobId::new(),
        examples: records.iter().map(|r| r.id).collect(),
        scope: MethodScope {
            project: None,
            audience: None,
            purpose: "公开工程资料的本地草稿准备，仅字节/版本核对".into(),
        },
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
        at: at(),
    };
    let inputs = records
        .iter()
        .flat_map(|r| {
            r.input.evidence.iter().map(|e| {
                (
                    e.source.idempotency_key(),
                    BoundModelInput {
                        source: e.source.clone(),
                        revision: e.source_revision.clone(),
                    },
                )
            })
        })
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect::<Vec<_>>();
    let source_gate = root.sources.clone();
    let model = Arc::new(
        JobBoundLocalProvider::new(
            local.clone(),
            ModelJobPermit {
                job: request.operation,
                epochs: epochs(),
                use_scope: UseScope::LongTerm,
                inputs,
            },
            Arc::new(AtomicBool::new(false)),
            Arc::new(move |p| {
                p.inputs.iter().all(|i| {
                    source_gate
                        .current(&i.source, &p.use_scope)
                        .is_ok_and(|r| r.revision == i.revision)
                })
            }),
        )
        .unwrap(),
    );
    let resolver = root.sources.clone();
    let examples = Arc::new(root.repo);
    let extractor = MethodExtractor::new(
        Arc::new(PublicDiagnosticProvider(model)),
        examples.clone(),
        resolver,
        Arc::new(|_| true),
    )
    .unwrap();
    let began = std::time::Instant::now();
    let result = extractor.extract(&request).unwrap();
    assert_eq!(result.candidate.state, ProcedureState::Candidate);
    assert_eq!(result.independent_executed_instances, 3);
    assert!(!result.candidate.draft.exceptions.is_empty());
    assert!(
        result
            .candidate
            .draft
            .exceptions
            .iter()
            .any(|e| e.condition == "输入文件缺失")
    );
    assert!(
        result
            .candidate
            .draft
            .exceptions
            .iter()
            .all(|e| e.reason.is_none())
    );
    assert!(!result.candidate.draft.unknowns.is_empty());
    let actions = result
        .candidate
        .draft
        .steps
        .iter()
        .map(|s| s.instruction.as_str())
        .collect::<Vec<_>>();
    assert!(
        actions
            .iter()
            .all(|s| ["读取资料", "核对字节与版本", "生成草稿"].contains(s))
    );
    assert!(actions.len() >= 2);
    let saved = examples
        .save_candidate(request.operation, result.clone(), &epochs())
        .unwrap();
    assert_eq!(
        saved.result.candidate.revision.entity_id,
        result.candidate.revision.entity_id
    );
    for record in &records {
        for _ in 0..10 {
            assert_eq!(examples.record(record.input.clone()).unwrap().id, record.id);
        }
    }
    let methods = Arc::new(MethodRepository::new(
        root.db.module_writer("PRC").unwrap(),
        root.db.read_view(),
        examples.clone(),
        root.sources.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(at),
    ));
    let adopted = methods
        .adopt_candidate(
            JobId::new(),
            saved.result.candidate.revision.entity_id,
            &UseScope::LongTerm,
            &epochs(),
        )
        .unwrap();
    assert_eq!(adopted.procedure.state, ProcedureState::Candidate);
    let targets = records
        .iter()
        .flat_map(|r| {
            r.input
                .evidence
                .iter()
                .map(|e| (e.source.idempotency_key(), e.source.clone()))
        })
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect::<Vec<_>>();
    let allowed = root.allowed.clone();
    let lifecycle = ProcedureLifecycle::new(
        examples.clone(),
        methods.clone(),
        Arc::new(move |c| allowed.load(Ordering::Acquire) && c.scope.epochs == epochs()),
    );
    let export = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Export,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: targets.clone(),
            purpose: "actual-local-model-public-workflow-lifecycle".into(),
        },
        targets,
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let before = root.db.memory_seq().unwrap();
    let portable = lifecycle.export(&export, None, 128).unwrap();
    assert_eq!(portable.objects.len(), 5);
    assert_eq!(root.db.memory_seq().unwrap(), before);
    let target = records[0].input.evidence[0].source.clone();
    let mut delete = export.clone();
    delete.operation_id = RunId::new();
    delete.action = LifecycleAction::Delete;
    delete.targets = vec![target.clone()];
    delete.scope.allowed_sources = vec![target];
    assert_eq!(lifecycle.inspect(&delete).unwrap().len(), 2);
    assert!(lifecycle.apply(&delete).unwrap().complete);
    assert!(
        methods
            .get(
                adopted.procedure.revision.entity_id,
                &UseScope::LongTerm,
                &epochs()
            )
            .is_err()
    );
    assert!(
        examples
            .get(records[0].id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
    for record in &records[1..] {
        assert!(
            examples
                .get(record.id, &UseScope::LongTerm, &epochs())
                .is_ok()
        );
    }
    let output = workspace.join("artifacts/procedures");
    std::fs::create_dir_all(&output).unwrap();
    let report = serde_json::json!({"actual_local_model":true,"actual_appcontainer":true,"native_normal_runs":2,"native_exception_runs":1,"template_view_only":1,"independent_executed_instances":3,"model_identity":local.model_identity(),"elapsed_ms":began.elapsed().as_millis(),"native_public_inputs":native_traces,"candidate":result.candidate,"lifecycle":{"portable_objects":5,"export_writes":false,"withdrawn_objects":2,"surviving_examples":3,"old_method_available":false,"model_called_again_after_delete":false},"scope":"Actual test-program native file operations and local Qwen; not natural human business work, inferred business rules or confirmed execution authority. Elapsed includes candidate storage, replay and lifecycle checks."});
    std::fs::write(
        output.join("native-lifecycle.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"actual":report,"portable":portable}))
            .unwrap(),
    )
    .unwrap();
    std::fs::write(
        output.join("native-workflow-candidate.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!(
        "PRC_ACTUAL native_file_preparation_runs=2 real_missing_input_runs=1 template_only_runs=1 independent_examples=3 actual_local_qwen=true actual_appcontainer=true candidate_only=true business_reasons_unknown=true no_auto_confirmation=true elapsed_ms={}",
        began.elapsed().as_millis()
    );
    println!(
        "PRC_ACTUAL_LIFECYCLE local_qwen_actual=true native_inputs_actual=true portable_objects=5 withdrawn_objects=2 surviving_examples=3 auto_confirmed=false old_method_available=false"
    );
    local.unload();
}
#[test]
fn hundred_replays_keep_one_example_and_restart_uses_same_stable_id() {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let input = root.input(
        ExampleKind::ExecutedNormal,
        UseScope::LongTerm,
        "actual-proof-key-owned-by-fixture",
    );
    let first = root.repo.record(input.clone()).unwrap();
    for _ in 0..100 {
        let mut retry = input.clone();
        retry.operation = JobId::new();
        assert_eq!(root.repo.record(retry).unwrap().id, first.id);
    }
    assert_eq!(root.count(), 1);
    let known = root.witnesses.lock().unwrap().clone();
    drop(root);
    let root = Root::open(temp.path());
    *root.witnesses.lock().unwrap() = known;
    assert_eq!(
        root.repo
            .get(first.id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .id,
        first.id
    );
    assert_eq!(root.count(), 1);
}
#[test]
fn template_view_and_explanation_remain_distinct_from_execution_and_source_revocation_blocks_read()
{
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let mut ids = Vec::new();
    for (logical, kind) in [
        ("normal-a", ExampleKind::ExecutedNormal),
        ("normal-b", ExampleKind::ExecutedNormal),
        ("exception-c", ExampleKind::ExecutedException),
        ("only-template", ExampleKind::TemplateOnly),
        ("explained", ExampleKind::Explanation),
    ] {
        let input = root.input(kind.clone(), UseScope::LongTerm, logical);
        let record = root.repo.record(input).unwrap();
        assert_eq!(record.kind, kind);
        ids.push(record.id);
    }
    let records = ids
        .iter()
        .map(|id| root.repo.get(*id, &UseScope::LongTerm, &epochs()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        records
            .iter()
            .filter(|r| r.kind == ExampleKind::ExecutedNormal)
            .count(),
        2
    );
    assert_eq!(
        records
            .iter()
            .filter(|r| r.kind == ExampleKind::ExecutedException)
            .count(),
        1
    );
    assert_eq!(
        records
            .iter()
            .filter(|r| matches!(r.kind, ExampleKind::TemplateOnly | ExampleKind::Explanation))
            .count(),
        2
    );
    root.allowed.store(false, Ordering::Release);
    assert!(
        root.repo
            .get(ids[0], &UseScope::LongTerm, &epochs())
            .is_err()
    );
}
#[test]
fn temporary_examples_never_write_sql_and_explicit_end_drops_them() {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let input = root.input(
        ExampleKind::ExecutedNormal,
        scope.clone(),
        "temporary-proof",
    );
    let before = root.db.memory_seq().unwrap();
    let record = root.repo.record(input).unwrap();
    assert_eq!(root.count(), 0);
    assert_eq!(root.db.memory_seq().unwrap(), before);
    assert!(
        root.repo
            .get(record.id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
    assert_eq!(root.repo.end_run(run).unwrap(), 1);
    assert!(root.repo.get(record.id, &scope, &epochs()).is_err());
}
#[test]
fn late_commit_revocation_and_changed_attestation_do_not_create_another_example() {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::open(temp.path());
    let input = root.input(
        ExampleKind::ExecutedNormal,
        UseScope::LongTerm,
        "unchanged-logical-instance",
    );
    root.calls.store(0, Ordering::SeqCst);
    root.cutoff.store(1, Ordering::SeqCst);
    assert!(root.repo.record(input.clone()).is_err());
    assert_eq!(root.count(), 0);
    root.cutoff.store(usize::MAX, Ordering::SeqCst);
    let record = root.repo.record(input.clone()).unwrap();
    root.witnesses
        .lock()
        .unwrap()
        .get_mut(&input.evidence[0].source.idempotency_key())
        .unwrap()
        .kind = ExampleKind::TemplateOnly;
    assert!(matches!(
        root.repo.record(input),
        Err(ProcedureError::Stale)
    ));
    assert!(
        root.repo
            .get(record.id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
    assert_eq!(root.count(), 1);
}
