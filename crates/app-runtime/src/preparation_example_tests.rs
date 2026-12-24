use super::*;
use crate::artifact_registration::{ArtifactRegistrationServices, RootArtifactRegistrar};
use memoweave_domain::ports::*;
use memoweave_execution::{OutputFormat, copy_proof::*, handoff::*, native_files::OutputRoot};
use memoweave_memory::{Entity, EntityKind, MemoryRepository};
use memoweave_policy::Resource;
use memoweave_reporting::{ReportAst, ReportBlock};
use memoweave_retrieval::{ContextPackage, QueryMode, SelectedEvidence, TokenMeasure};
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use memoweave_understanding::work_threads::EpisodeStore;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, time::Instant};

fn now() -> TimeMark {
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
fn note(
    sources: &SourceStore,
    device: DeviceId,
    text: &str,
    extensions: Vec<RepresentationExtension>,
) -> EvidenceRef {
    let at = now();
    let pending = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let record = sources
        .accept(
            SourceRecord {
                schema_version: 1,
                source: SourceRef {
                    device_id: device,
                    stream_id: StreamId::new(),
                    sequence: 1,
                },
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                kind: SourceKind::UserCorrection,
                resource: Resource {
                    channel: Channel::TextInput,
                    id: "controlled-preparation-example".into(),
                },
                display_name: "准备实例验证".into(),
                mime_type: "text/plain".into(),
                content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
                content_bytes: text.len() as u64,
                time: TemporalContext {
                    occurred: OccurrenceTime::Known { at: at.clone() },
                    captured_at: at.clone(),
                    received_at: at.clone(),
                    recorded_at: at,
                    valid: None,
                    monotonic: None,
                },
                provenance: None,
                purpose: ImportPurpose::Background,
                use_scope: UseScope::LongTerm,
                availability: SourceAvailability {
                    raw: pending.clone(),
                    transcript: pending.clone(),
                    excerpt: pending.clone(),
                    image: pending,
                },
                processing: ProcessingState::Received,
                lifecycle: SourceLifecycle::Active,
                epochs: epochs(),
            },
            text.as_bytes(),
        )
        .unwrap();
    let stored = sources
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
                extensions,
            },
            false,
        )
        .unwrap();
    EvidenceRef {
        source: stored.source,
        source_revision: stored.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}

#[test]
fn native_files_register_distinct_turns_and_deletion_retires_the_dependent_trace() {
    exercise_native_examples(false);
}

#[test]
#[ignore = "Uses the pinned Pi runtime and authenticated openai-codex/gpt-6.1-sol with isolated test traces"]
fn actual_sol_extracts_native_preparation_instances_for_separate_review() {
    exercise_native_examples(true);
}

fn exercise_actual_pi(
    key: &ProfileKey,
    path: &std::path::Path,
    sources: Arc<SourceStore>,
    examples: Arc<ExampleRepository>,
    methods: &MethodRepository,
    ids: Vec<EntityId>,
    device: DeviceId,
) -> EntityId {
    use crate::{structured_pi::PiStructuredProvider, work_registry::RootWorkRegistry};
    use memoweave_model_gateway::{llm_settings::*, pi_probe::PiProbeClient};
    use std::sync::atomic::{AtomicBool, Ordering};

    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|path| path.join("workers/agent/host.mjs").is_file())
        .unwrap();
    let endpoint = std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT")
        .unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into());
    let model = std::env::var("MEMOWEAVE_TEST_LLM_MODEL")
        .unwrap_or_else(|_| "qianfan-code-latest".into());
    let secret = std::env::var("MEMOWEAVE_TEST_LLM_API_KEY")
        .unwrap_or_else(|_| "explicit-test-api-key".into());
    let store = Arc::new(
        LlmSettingsStore::open(
            key.protected_document(path.join("model.aead"), "native-example-pi-test")
                .unwrap(),
        )
        .unwrap(),
    );
    let settings = store
        .save(
            store.snapshot().unwrap().revision,
            LlmChoice {
                provider: LlmProvider::OpenaiCompatible,
                endpoint,
                model,
                route: LlmRoute::ExternalHttps,
                ..Default::default()
            },
            CredentialChange::Replace { secret },
        )
        .unwrap();
    let runtime = Arc::new(
        PiProbeClient::open(workspace, &workspace.join(".tools/agent-node/node.exe")).unwrap(),
    );
    let revision = settings.revision;
    let checking = store.clone();
    let authority = Arc::new(move || {
        checking
            .snapshot()
            .is_ok_and(|settings| settings.revision == revision)
    });
    let request = MethodExtractionRequest {
        operation: JobId::new(),
        examples: ids,
        scope: MethodScope {
            project: None,
            audience: None,
            purpose: "准备和核对工作草稿".into(),
        },
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
        at: now(),
    };
    let allowed = Arc::new(AtomicBool::new(false));
    RootWorkRegistry::new(1).unwrap().execute_agent(UseScope::LongTerm, authority, |work| {
        let source_flag = allowed.clone();
                let provider = Arc::new(PiStructuredProvider::new(
            runtime, store, &settings, work, Arc::new(move || source_flag.load(Ordering::Acquire)),
        ).unwrap());
        let permit = provider.clone();
        let extractor = MethodExtractor::new(
            provider.clone(), examples.clone(), sources.clone(), Arc::new(move |_| permit.is_live()),
        ).unwrap();
        assert!(extractor.extract(&request).is_err());
        assert!(examples.candidate_for_operation(request.operation, &request.use_scope, &request.epochs).unwrap().is_none());
        allowed.store(true, Ordering::Release);
        let start = Instant::now();
        let result = extractor.extract(&request).expect("live Pi must return a source-checked candidate");
        let elapsed = start.elapsed().as_millis();
        assert_eq!(result.model_identity, "pi-ai/openai_codex/gpt-6.1-sol");
        assert_eq!(result.independent_executed_instances, 3);
        assert_eq!(result.candidate.state, ProcedureState::Candidate);
        assert_eq!(result.candidate.draft.steps.iter().map(|step| step.instruction.as_str()).collect::<Vec<_>>(),
            SAVED_COPY_TRACE.lines().collect::<Vec<_>>());
        assert!(result.candidate.draft.steps.iter().all(|step| step.evidence.len() == 2));
        assert_eq!(result.candidate.draft.exceptions[0].condition, MISSING_FILE_TRACE);
        assert_eq!(result.candidate.draft.exceptions[0].evidence.len(), 1);
        assert!(result.candidate.draft.exceptions[0].reason.is_none());
        let id = result.candidate.revision.entity_id;
        let attempts = std::cell::Cell::new(0);
        assert!(examples.save_candidate_guarded(request.operation, result.clone(), &request.epochs, &|| {
            attempts.set(attempts.get() + 1);
            attempts.get() == 1
        }).is_err());
        assert!(examples.candidate_for_operation(request.operation, &request.use_scope, &request.epochs).unwrap().is_none());
        let active = || provider.is_live();
        examples.save_candidate_guarded(request.operation, result, &request.epochs, &active).unwrap();
        let saved = methods.adopt_candidate_guarded(request.operation, id, &request.use_scope, &request.epochs, &active).unwrap();
        assert!(methods.confirmed(id, &request.use_scope, &request.epochs).is_err());
        let proof = note(&sources, device, &saved.procedure.confirmation_text(), vec![]);
        methods.change(MethodChange {
            operation: JobId::new(),
            expected: saved.procedure.revision,
            use_scope: request.use_scope.clone(),
            epochs: request.epochs.clone(),
            action: MethodChangeAction::Confirm { proof },
        }).unwrap();
        assert!(methods.confirmed(id, &request.use_scope, &request.epochs).is_ok());
        eprintln!("prc_live_pi model=pi-ai/openai_codex/gpt-6.1-sol extraction_ms={elapsed} steps=2 normal_sources_per_step=2 exception_sources=1 separate_confirmation=1");
        id
    }).unwrap()
}

fn exercise_native_examples(use_actual_pi: bool) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut schema = MigrationRegistry::default();
    for entry in [
        memoweave_ingestion::migration(),
        memoweave_ingestion::binary_retention_migration(),
        memoweave_ingestion::canonical_links::canonical_links_migration(),
        memoweave_ingestion::lifecycle_migration(),
        memoweave_memory::migration(),
        memoweave_memory::lifecycle::lifecycle_migration(),
        memoweave_understanding::work_threads::migration(),
        memoweave_understanding::outcomes::outcome_migration(),
        memoweave_procedures::migration(),
        memoweave_procedures::candidate_migration(),
        memoweave_procedures::method_migration(),
        memoweave_procedures::lifecycle::lifecycle_migration(),
    ] {
        schema.register(entry).unwrap();
    }
    let key = ProfileKey::from_bytes(EntityId::new().as_uuid(), [219; 32]);
    let store = Storage::open(path.join("main.db"), key.database_key().unwrap(), &schema).unwrap();
    let proof_document = || {
        key.protected_document(path.join("prepared-copies.aead"), "example-proof-fixture")
            .unwrap()
    };
    let proofs = SavedProofRegistry::open(proof_document()).unwrap();
    let sources = Arc::new_cyclic(|weak| {
        SourceStore::new(
            store.module_writer("ING").unwrap(),
            store.read_view(),
            Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
            Arc::new(|_, _| true),
        )
        .with_binary_access_gate(proofs.binary_gate(weak.clone(), Arc::new(|_| true)))
    });
    let memory = Arc::new(
        MemoryRepository::new(
            store.module_writer("MEM").unwrap(),
            store.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let owner = EntityId::new();
    memory
        .create_entity(
            Entity {
                id: owner,
                kind: EntityKind::Person,
                name: "测试资料所有者".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let episodes = Arc::new(EpisodeStore::new(
        store.module_writer("UND").unwrap(),
        store.read_view(),
        sources.clone(),
        Arc::new(|_| true),
    ));
    let outcomes = Arc::new(OutcomeStore::new(
        store.module_writer("UND").unwrap(),
        store.read_view(),
        sources.clone(),
        episodes.clone(),
        memory.clone(),
        owner,
        Arc::new(|_| true),
        proofs.authority(),
        Arc::new(now),
    ));
    let device = DeviceId::new();
    let registrar = RootArtifactRegistrar::new(
        ArtifactRegistrationServices {
            sources: sources.clone(),
            memory,
            episodes,
            outcomes: outcomes.clone(),
            tasks: None,
            proofs,
        },
        device,
        owner,
        Arc::new(|_| true),
        Arc::new(now),
    );
    std::fs::create_dir(path.join("exports")).unwrap();
    let output = OutputRoot::register(&path.join("exports")).unwrap();
    let brief = note(
        &sources,
        device,
        "核对本期工作资料后准备可审阅草稿。",
        vec![],
    );
    let save = |turn: RunId, leaf: &str, format: OutputFormat, native: bool| {
        let markdown = "模型正文中的操作声称，不能用作已执行动作。";
        let docx = memoweave_reporting::render_docx(&ReportAst {
            schema_version: 1,
            title: "本期草稿".into(),
            blocks: vec![ReportBlock::Paragraph {
                text: markdown.into(),
                sources: vec![],
            }],
            source_index: vec![],
        })
        .unwrap();
        let bytes = match format {
            OutputFormat::Markdown => markdown.as_bytes(),
            OutputFormat::Docx => docx.bytes.as_slice(),
        };
        let mut stage = output.pin().unwrap().create("writing.partial").unwrap();
        stage.write(bytes, &|| true).unwrap();
        stage.readback().unwrap();
        let (identity, actual) = stage.commit(leaf, &|| true).unwrap();
        let proof = verify_copy(&output, leaf, &identity, bytes, &|| true).unwrap();
        let action = RunId::new();
        let at = now();
        let context = ContextPackage {
            schema_version: 1,
            package_id: action,
            query_id: turn,
            query_revision: 1,
            mode: QueryMode::Current,
            goal: "准备本期草稿".into(),
            project: None,
            facts: vec![],
            work_events: vec![],
            evidence: vec![SelectedEvidence {
                canonical_group: "brief".into(),
                reference: brief.clone(),
                exact_text: None,
                uncertainty: None,
            }],
            gaps: vec![],
            conflicts: vec![],
            token_measure: TokenMeasure::Unknown,
            created_at: at.clone(),
            expires_at: TimeMark {
                utc: at.utc + chrono::Duration::minutes(3),
                ..at.clone()
            },
            epochs: epochs(),
            memory_seq: store.memory_seq().unwrap(),
            use_scope: UseScope::LongTerm,
            temporal_basis: None,
        };
        let seal = seal_inputs(&context, &|| true).unwrap();
        let bound = bind_copy(
            &proof,
            CopyRegistration {
                native_input_binding_sha256: native.then(|| seal.sha256()),
                artifact: EntityId::try_from(action.as_uuid()).unwrap(),
                run: RunId::new(),
                action,
                context: &context,
                scope_revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::try_from(turn.as_uuid()).unwrap(),
                    number: 1,
                },
                root_resource: Resource {
                    channel: Channel::OutputDirectory,
                    id: "controlled-output".into(),
                },
                format,
                created_at: at,
            },
            &|| true,
        )
        .unwrap();
        let registered = registrar
            .register(
                ArtifactRegistrationInput {
                    proof: &bound,
                    bytes: &actual,
                    context: &context,
                    citation_bindings: &BTreeMap::new(),
                    task: PreparationTask::Unlinked,
                },
                &|| true,
            )
            .unwrap();
        assert_eq!(
            std::fs::read(path.join("exports").join(leaf)).unwrap(),
            bytes
        );
        registered.saved_work_event
    };
    let turn = RunId::new();
    let first_event = save(turn, "first.md", OutputFormat::Markdown, true);
    let extra_format = save(turn, "first.docx", OutputFormat::Docx, true);
    let next_event = save(RunId::new(), "next.md", OutputFormat::Markdown, true);
    let legacy = save(RunId::new(), "legacy.md", OutputFormat::Markdown, false);
    let proofs = SavedProofRegistry::open(proof_document()).unwrap();
    let read = |id| PreparationExample::read(id, &epochs(), &outcomes, &sources, &proofs);
    let first = read(first_event).unwrap();
    assert_eq!(
        read(extra_format).unwrap().logical_instance(),
        first.logical_instance()
    );
    let next = read(next_event).unwrap();
    assert_ne!(next.logical_instance(), first.logical_instance());
    assert!(read(legacy).is_err());
    assert!(read(EntityId::new()).is_err());
    let examples = Arc::new(ExampleRepository::new(
        store.module_writer("PRC").unwrap(),
        store.read_view(),
        sources.clone(),
        authority(sources.clone(), outcomes.clone(), proofs.clone()),
        Arc::new(|_| true),
        Arc::new(now),
    ));
    let input = |evidence: &PreparationExample, trace| ExampleInput {
        operation: JobId::new(),
        event_ids: vec![evidence.event],
        evidence: vec![trace],
        parameters: evidence.parameters(),
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
    };
    let unsupported = note(&sources, device, SAVED_COPY_TRACE, vec![]);
    assert!(examples.record(input(&first, unsupported)).is_err());
    assert!(examples.record(input(&first, first.copy.clone())).is_err());
    let cancelled = note(&sources, device, SAVED_COPY_TRACE, vec![first.extension()]);
    let calls = std::cell::Cell::new(0);
    assert!(
        examples
            .record_guarded(input(&first, cancelled), &|| {
                let old = calls.get();
                calls.set(old + 1);
                old == 0
            })
            .is_err()
    );
    assert!(
        examples
            .by_instance(&first.logical_instance(), &UseScope::LongTerm, &epochs())
            .unwrap()
            .is_none()
    );
    let register = |evidence: &PreparationExample| {
        let trace = note(
            &sources,
            device,
            SAVED_COPY_TRACE,
            vec![evidence.extension()],
        );
        examples.record(input(evidence, trace)).unwrap()
    };
    let started = Instant::now();
    let first_example = register(&first);
    let first_ms = started.elapsed().as_secs_f64() * 1000.0;
    let next_example = register(&next);
    let scope = UseScope::LongTerm;
    let block = PreparationBlock {
        turn: RunId::new(),
        method: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 2,
        },
        checked_at: now(),
        project: None,
    };
    let exception_input = |trace| ExampleInput {
        operation: JobId::new(),
        event_ids: vec![],
        evidence: vec![trace],
        parameters: vec![],
        use_scope: scope.clone(),
        epochs: epochs(),
    };
    assert!(
        examples
            .record(exception_input(note(
                &sources,
                device,
                MISSING_FILE_TRACE,
                vec![]
            )))
            .is_err()
    );
    let exception_trace = note(
        &sources,
        device,
        MISSING_FILE_TRACE,
        vec![block.extension(vec![brief.clone()])],
    );
    let exception = examples.record(exception_input(exception_trace)).unwrap();
    assert_eq!(exception.kind, ExampleKind::ExecutedException);
    assert_eq!(exception.logical_instance, block.logical_instance());
    assert_eq!(
        examples
            .by_instance(
                &read(extra_format).unwrap().logical_instance(),
                &scope,
                &epochs()
            )
            .unwrap()
            .unwrap()
            .id,
        first_example.id
    );
    assert_ne!(next_example.id, first_example.id);
    let methods = Arc::new(MethodRepository::new(
        store.module_writer("PRC").unwrap(),
        store.read_view(),
        examples.clone(),
        sources.clone(),
        Arc::new(|_, _, _| true),
        Arc::new(now),
    ));
    let (executed, next) = examples.executed_library(None, &epochs()).unwrap();
    assert_eq!(executed.len(), 3);
    assert!(next.is_none());
    let pi_method = use_actual_pi.then(|| {
        exercise_actual_pi(
            &key,
            path,
            sources.clone(),
            examples.clone(),
            &methods,
            vec![first_example.id, next_example.id, exception.id],
            device,
        )
    });
    let lifecycle =
        lifecycle::ProcedureLifecycle::new(examples.clone(), methods.clone(), Arc::new(|_| true));
    let target = first.copy.source;
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: vec![target.clone()],
            purpose: "删除本次样本".into(),
        },
        targets: vec![target],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    assert!(lifecycle.apply(&command).unwrap().complete);
    assert!(sources.apply(&command).unwrap().complete);
    assert!(examples.get(first_example.id, &scope, &epochs()).is_err());
    assert!(examples.get(next_example.id, &scope, &epochs()).is_ok());
    assert!(examples.get(exception.id, &scope, &epochs()).is_ok());
    assert_eq!(
        examples.executed_library(None, &epochs()).unwrap().0.len(),
        2
    );
    if let Some(method) = pi_method {
        assert!(methods.confirmed(method, &scope, &epochs()).is_err());
    }
    assert!(path.join("exports/first.md").is_file());
    eprintln!(
        "prc_native_example registration_ms={first_ms:.3} physical_copies=4 normal_examples=2 controlled_block_receipts=1"
    );
}
