#![cfg(windows)]
#[path = "../../execution/tests/common/mod.rs"]
mod common;
#[path = "cases/context_egress.rs"]
pub(crate) mod context_egress_cases;
#[path = "cases/event_details.rs"]
mod event_details_cases;
#[path = "cases/execution_lifecycle.rs"]
mod execution_lifecycle_cases;
#[path = "cases/feedback_dispatch.rs"]
mod feedback_cases;
#[path = "cases/native_timeline.rs"]
mod native_timeline_cases;
use common::*;
use memoweave_app_runtime::artifact_registration::*;
use memoweave_domain::*;
use memoweave_execution::{handoff::*, verification::ArtifactError, *};
use memoweave_ingestion::*;
use memoweave_memory::{Entity, EntityKind, MemoryRepository};
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_reporting::{ReportAst, ReportBlock, SourceLabel};
use memoweave_retrieval::SelectedEvidence;
use memoweave_storage::{BlobStore, ProfileKey, Storage};
use memoweave_understanding::{outcomes::*, work_threads::EpisodeStore, *};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Serializes Win32 ancestor-path pinning (`FILE_SHARE_READ`-only opens inside
/// `memoweave_execution::native_files::pin_path`) across sibling test threads in this binary
/// and isolates test sandboxes under `CARGO_TARGET_TMPDIR` instead of shared `%TEMP%`,
/// eliminating transient Windows `ERROR_SHARING_VIOLATION` flakes under parallel workspace
/// runs without weakening any contract assertion.
fn output_pin_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

pub(crate) mod tempfile {
    use std::{
        io,
        path::{Path, PathBuf},
        sync::OnceLock,
    };

    pub(crate) struct IsolatedTempDir {
        inner: Option<::tempfile::TempDir>,
        parent: PathBuf,
    }

    impl IsolatedTempDir {
        pub(crate) fn path(&self) -> &Path {
            self.inner.as_ref().expect("tempdir live").path()
        }
    }

    impl AsRef<Path> for IsolatedTempDir {
        fn as_ref(&self) -> &Path {
            self.path()
        }
    }

    impl Drop for IsolatedTempDir {
        fn drop(&mut self) {
            let _guard = super::output_pin_lock()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            drop(self.inner.take());
            let _ = std::fs::remove_dir(&self.parent);
        }
    }

    fn sandbox_parent() -> io::Result<PathBuf> {
        static ROOT: OnceLock<PathBuf> = OnceLock::new();
        let base = ROOT.get_or_init(|| {
            PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("artifact-handoff-{}", std::process::id()))
        });
        std::fs::create_dir_all(base)?;
        Ok(base.clone())
    }

    pub(crate) fn tempdir() -> io::Result<IsolatedTempDir> {
        let _guard = super::output_pin_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let parent = sandbox_parent()?;
        let inner = ::tempfile::tempdir_in(&parent)?;
        Ok(IsolatedTempDir {
            inner: Some(inner),
            parent,
        })
    }
}

fn register_output_root_resilient(
    resource: Resource,
    chosen: &std::path::Path,
) -> Result<BoundOutputRoot, ArtifactError> {
    for attempt in 0..10u32 {
        let res = {
            let _guard = output_pin_lock().lock().unwrap_or_else(|e| e.into_inner());
            BoundOutputRoot::register(resource.clone(), chosen)
        };
        match res {
            Ok(root) => return Ok(root),
            Err(ArtifactError::Native(32 | 33)) if attempt + 1 < 10 => {
                std::thread::sleep(std::time::Duration::from_millis(
                    (15 * u64::from(attempt + 1)).min(150),
                ));
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!()
}

/// Shadows `memoweave_execution::handoff::deliver_preparation` for this test binary and its
/// `cases/*` submodules, serializing Win32 path pinning and retrying ONLY transient OS
/// sharing errors (`Unknown` / `Unavailable`) while `live()` remains `true`.
pub(crate) fn deliver_preparation(
    runtime: &ExecutionRuntime,
    artifacts: &ArtifactStore,
    root: &BoundOutputRoot,
    registrar: &dyn ArtifactRegistrar,
    plan: HandoffPlan<'_>,
    live: &dyn Fn() -> bool,
) -> Result<PreparationDelivery, ExecutionError> {
    for attempt in 0..10u32 {
        let res = {
            let _guard = output_pin_lock().lock().unwrap_or_else(|e| e.into_inner());
            memoweave_execution::handoff::deliver_preparation(
                runtime,
                artifacts,
                root,
                registrar,
                HandoffPlan {
                    run: plan.run,
                    actions: plan.actions,
                    citation_bindings: plan.citation_bindings,
                    task: plan.task.clone(),
                },
                live,
            )
        };
        match res {
            Ok(delivery) => return Ok(delivery),
            Err(ExecutionError::Unknown | ExecutionError::Unavailable)
                if live() && attempt + 1 < 10 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(
                    (15 * u64::from(attempt + 1)).min(150),
                ));
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!()
}

fn save_artifact_resilient(
    artifacts: &ArtifactStore,
    request: &ExecutionRequest,
    draft: &BackendDraft,
    action: RunId,
    format: OutputFormat,
    root: &BoundOutputRoot,
    live: &dyn Fn() -> bool,
) -> Result<VerifiedArtifact, ArtifactError> {
    for attempt in 0..10u32 {
        let res = {
            let _guard = output_pin_lock().lock().unwrap_or_else(|e| e.into_inner());
            artifacts.save(request, draft, action, format, root, live)
        };
        match res {
            Ok(proof) => return Ok(proof),
            Err(ArtifactError::Native(32 | 33)) if live() && attempt + 1 < 10 => {
                std::thread::sleep(std::time::Duration::from_millis(
                    (15 * u64::from(attempt + 1)).min(150),
                ));
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!()
}

pub(crate) struct Setup {
    pub(crate) db: Storage,
    sources: Arc<SourceStore>,
    runtime: ExecutionRuntime,
    artifacts: ArtifactStore,
    root: BoundOutputRoot,
    pub(crate) registrar: RootArtifactRegistrar,
    request: ExecutionRequest,
    parent: EvidenceRef,
    allowed: Arc<AtomicBool>,
    proof_path: std::path::PathBuf,
}
impl Setup {
    pub(crate) fn new(path: &std::path::Path, temporary: bool) -> Self {
        let registry = memoweave_app_runtime::schema::registry().unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([103; 16]), [105; 32]);
        let db =
            Storage::open(path.join("root.db"), key.database_key().unwrap(), &registry).unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let a = allowed.clone();
        let proof_path = path.join("saved-proof.aead");
        let proofs = SavedProofRegistry::open(
            key.protected_document(proof_path.clone(), "root-saved-proof")
                .unwrap(),
        )
        .unwrap();
        let sources = Arc::new_cyclic(|weak| {
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
                Arc::new(move |_, _| a.load(Ordering::Acquire)),
            )
            .with_binary_access_gate(proofs.binary_gate(weak.clone(), Arc::new(|_| true)))
        });
        let memory = Arc::new(
            MemoryRepository::new(
                db.module_writer("MEM").unwrap(),
                db.read_view(),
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
                    name: "显式测试资料所有者".into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                Epochs {
                    policy: 1,
                    deletion: 1,
                },
            )
            .unwrap();
        let mut request = request();
        request.context.expires_at.utc += chrono::Duration::hours(1);
        request.scope.expires_at = request.context.expires_at.clone();
        if temporary {
            request.context.use_scope = UseScope::RunOnly {
                run_id: request.run,
            };
            request.scope.use_scope = request.context.use_scope.clone();
        }
        let text =
            "请把刚才的预算交办准备成草稿。金额1200.50元，尚未核对；文件保存后仍需另行对外交付。";
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let at = now();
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
            kind: SourceKind::UserCorrection,
            resource: Resource {
                channel: Channel::TextInput,
                id: "explicit-handoff-question-contract-fixture".into(),
            },
            display_name: "显式测试目标".into(),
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
            purpose: if temporary {
                ImportPurpose::ThisRun
            } else {
                ImportPurpose::Background
            },
            use_scope: request.scope.use_scope.clone(),
            availability: SourceAvailability {
                raw: pending.clone(),
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: request.scope.epochs.clone(),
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
        let parent = EvidenceRef {
            source: record.source,
            source_revision: record.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::UserStatement,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        };
        request.context.evidence.push(SelectedEvidence {
            reference: parent.clone(),
            exact_text: Some(text.into()),
            canonical_group: "one-explicit-question".into(),
            uncertainty: None,
        });
        let episodes = Arc::new(EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        ));
        let reviews = Arc::new(
            memoweave_understanding::project_reviews::ProjectReviewStore::new(
                db.module_writer("UND").unwrap(),
                db.read_view(),
                sources.clone(),
                memory.clone(),
                Arc::new(|_| true),
            )
            .unwrap(),
        );
        let outcomes = Arc::new(
            OutcomeStore::new(
                db.module_writer("UND").unwrap(),
                db.read_view(),
                sources.clone(),
                episodes.clone(),
                memory.clone(),
                owner,
                Arc::new(|_| true),
                proofs.authority(),
                Arc::new(now),
            )
            .with_project_reviews(reviews),
        );
        let registrar = RootArtifactRegistrar::new(
            ArtifactRegistrationServices {
                sources: sources.clone(),
                memory,
                episodes,
                outcomes,
                tasks: None,
                proofs,
            },
            DeviceId::new(),
            owner,
            Arc::new(|_| true),
            Arc::new(now),
        );
        let output = path.join("output");
        std::fs::create_dir_all(&output).unwrap();
        let root =
            register_output_root_resilient(request.scope.output_root.clone(), &output).unwrap();
        let a = allowed.clone();
        let runtime = ExecutionRuntime::new(
            BackendProbe {
                schema_version: 1,
                status: ProbeStatus::Ready,
                backend: Some(descriptor()),
                gap_codes: vec![],
                fixture_artifact_sha256: Some("a".repeat(64)),
            },
            db.module_writer("EXE").unwrap(),
            db.read_view(),
            Arc::new(move |_, _| a.load(Ordering::Acquire)),
            Arc::new(|_, _| true),
            Arc::new(now),
            Arc::new(move |r, _, _, _| {
                DispatchOutcome::Draft(BackendDraft {
                    input_package: r.context.package_id,
                    uncertainty: vec![],
                    ast: ReportAst {
                        schema_version: 1,
                        title: "预算准备草稿".into(),
                        blocks: vec![ReportBlock::Paragraph {
                            text: "计划核对1200.50元，尚未完成；保存不是对外交付。".into(),
                            sources: vec!["S1".into()],
                        }],
                        source_index: vec![SourceLabel {
                            id: "S1".into(),
                            label: "显式测试目标".into(),
                        }],
                    },
                })
            }),
            Arc::new(|_| {}),
        )
        .unwrap();
        runtime.prepare(request.clone()).unwrap();
        runtime.start(request.run).unwrap();
        let artifacts = ArtifactStore::new(
            db.module_writer("EXE").unwrap(),
            db.read_view(),
            Arc::new(now),
        );
        Self {
            db,
            sources,
            runtime,
            artifacts,
            root,
            registrar,
            request,
            parent,
            allowed,
            proof_path,
        }
    }
    pub(crate) fn deliver(
        &self,
        actions: &[(OutputFormat, RunId)],
    ) -> Result<PreparationDelivery, ExecutionError> {
        deliver_preparation(
            &self.runtime,
            &self.artifacts,
            &self.root,
            &self.registrar,
            HandoffPlan {
                run: self.request.run,
                actions,
                citation_bindings: &BTreeMap::from([("S1".into(), 0)]),
                task: PreparationTask::Unlinked,
            },
            &|| self.allowed.load(Ordering::Acquire),
        )
    }
}
#[test]
fn actual_files_register_stable_sources_saved_work_and_exact_input_dependencies_ten_replays() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    let actions = [
        (OutputFormat::Markdown, RunId::new()),
        (OutputFormat::Docx, RunId::new()),
    ];
    let first = s.deliver(&actions).unwrap();
    assert_eq!(first.verified_files.len(), 2);
    assert_eq!(first.registered.len(), 2);
    assert!(first.registration_pending.is_empty());
    assert!(!first.externally_delivered);
    for registered in &first.registered {
        let event = s
            .registrar
            .services
            .outcomes
            .event(
                registered.saved_work_event,
                &UseScope::LongTerm,
                &s.request.scope.epochs,
            )
            .unwrap();
        assert_eq!(event.event.stage, WorkStage::SavedCopy);
        assert_eq!(event.event.contribution, Contribution::AgentAssisted);
        let view = s
            .sources
            .view(&registered.source, &UseScope::LongTerm)
            .unwrap();
        assert_eq!(view.extensions[0].dependencies, vec![s.parent.clone()]);
    }
    for _ in 0..10 {
        let replay = s.deliver(&actions).unwrap();
        assert_eq!(
            replay
                .registered
                .iter()
                .map(|r| r.saved_work_event)
                .collect::<Vec<_>>(),
            first
                .registered
                .iter()
                .map(|r| r.saved_work_event)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            replay.verified_files[0].created_at,
            first.verified_files[0].created_at
        );
    }
    assert_eq!(
        std::fs::read_dir(temp.path().join("output"))
            .unwrap()
            .count(),
        2
    );
    let counts =
        s.db.read_view()
            .query(|c| {
                Ok((
                    c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
                        r.get::<_, u32>(0)
                    })?,
                    c.query_row("SELECT count(*) FROM und_work_events", [], |r| {
                        r.get::<_, u32>(0)
                    })?,
                ))
            })
            .unwrap();
    assert_eq!(counts, (3, 2));
    s.sources
        .set_lifecycle(&s.parent.source, SourceLifecycle::Deleted)
        .unwrap();
    for item in &first.registered {
        assert!(matches!(
            s.sources.view(&item.source, &UseScope::LongTerm),
            Err(IngestionError::Unavailable(UnavailableReason::Deleted))
        ));
        assert!(
            s.sources
                .raw_bytes(&item.source, &UseScope::LongTerm)
                .is_err()
        );
    }
    assert_eq!(
        std::fs::read_dir(temp.path().join("output"))
            .unwrap()
            .count(),
        2
    );
    println!(
        "ROOT_PREPARATION actual_sqlcipher_files_ing_und=true stable_files=2 stable_sources=3 saved_events=2 replay_rounds=10 external_delivery=false input_deletion_hides_derived_text=true controlled_dispatcher=true"
    );
}

#[test]
fn changed_context_under_same_package_id_cannot_register_saved_copy(){
    let temp=tempfile::tempdir().unwrap();let s=Setup::new(temp.path(),false);
    let draft=s.runtime.collect(s.request.run).unwrap();let proof=save_artifact_resilient(&s.artifacts,&s.request,&draft,RunId::new(),OutputFormat::Markdown,&s.root,&||true).unwrap();
    let mut changed=s.request.context.clone();changed.goal.push_str(" different native request");
    let bytes=memoweave_reporting::render_markdown(&draft.ast).unwrap().bytes;
    assert!(s.registrar.register(ArtifactRegistrationInput {proof:&proof,bytes:&bytes,context:&changed,citation_bindings:&BTreeMap::from([("S1".into(),0)]),task:PreparationTask::Unlinked},&||true).is_err());
    let before:i64=s.db.read_view().query(|c|c.query_row("SELECT count(*) FROM und_work_events",[],|r|r.get(0))).unwrap();assert_eq!(before,0);
}
#[test]
fn run_only_derived_artifact_has_no_durable_source_event_catalog_or_proof() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), true);
    let delivery = s
        .deliver(&[
            (OutputFormat::Markdown, RunId::new()),
            (OutputFormat::Docx, RunId::new()),
        ])
        .unwrap();
    assert_eq!(delivery.registered.len(), 2);
    assert!(!s.proof_path.exists());
    let counts =
        s.db.read_view()
            .query(|c| {
                Ok((
                    c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
                        r.get::<_, u32>(0)
                    })?,
                    c.query_row("SELECT count(*) FROM und_work_events", [], |r| {
                        r.get::<_, u32>(0)
                    })?,
                    c.query_row("SELECT count(*) FROM mem_entities", [], |r| {
                        r.get::<_, u32>(0)
                    })?,
                    c.query_row("SELECT count(*) FROM exe_artifacts", [], |r| {
                        r.get::<_, u32>(0)
                    })?,
                ))
            })
            .unwrap();
    assert_eq!(counts, (0, 0, 1, 0));
    s.registrar.services.proofs.end_run(s.request.run).unwrap();
    s.sources.end_run(s.request.run).unwrap();
    for item in delivery.registered {
        assert!(
            s.sources
                .current(&item.source, &s.request.scope.use_scope)
                .is_err()
        );
    }
}

#[test]
fn complete_preparation_moves_one_bound_task_to_acceptance_without_claiming_external_delivery() {
    use memoweave_tasks::*;
    use memoweave_understanding::{association::CatalogSnapshot, extraction::*};
    let temp = tempfile::tempdir().unwrap();
    let mut s = Setup::new(temp.path(), false);
    let memory = s.registrar.services.memory.clone();
    let canonical = Arc::new(canonical_links::CanonicalLinks::new(
        s.db.module_writer("ING").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        duplicates::DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true)),
        Arc::new(|_| true),
    ));
    let tasks = Arc::new(
        TaskRepository::new(
            s.db.module_writer("TSK").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            memory.clone(),
            canonical,
            Arc::new(|_| true),
        )
        .with_clock(Arc::new(now))
        .with_outcomes(
            s.registrar.services.outcomes.clone(),
            Arc::new(|| Epochs {
                policy: 1,
                deletion: 1,
            }),
        ),
    );
    let text = s.request.context.evidence[0].exact_text.as_ref().unwrap();
    let extraction = ExtractionRequest {
        operation_id: JobId::new(),
        primary: s.parent.clone(),
        use_scope: UseScope::LongTerm,
        context: ExtractionContext {
            current_user: s.registrar.owner,
            speaker: Some(s.registrar.owner),
            listener: Some(s.registrar.owner),
            current_project: None,
            catalog_ids: vec![s.registrar.owner],
            context_evidence: vec![s.parent.clone()],
            existing_tasks: vec![],
        },
    };
    let source = s
        .sources
        .current(&s.parent.source, &UseScope::LongTerm)
        .unwrap();
    let catalog = CatalogSnapshot::read(&memory, &[s.registrar.owner]).unwrap();
    let proposals = validate_extraction(
        &extraction,
        &source,
        text,
        RawExtraction {
            intent: ExtractionIntent::Assignment,
            tasks: vec![RawTaskMention {
                quote: text.clone(),
                goal_quote: "预算交办准备成草稿".into(),
                assignee_quote: String::new(),
                due_quote: String::new(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: String::new(),
                requirements_quote: "文件保存后仍需另行对外交付".into(),
            }],
        },
        &catalog,
    )
    .unwrap();
    let assigned = tasks
        .adopt(AssignmentBatch {
            operation: RunId::new(),
            current_user: s.registrar.owner,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: extraction.operation_id,
                model_identity: "authored-extraction-contract-not-new-model-inference".into(),
                input: s.parent.clone(),
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: s.request.scope.epochs.clone(),
                use_scope: UseScope::LongTerm,
            },
        })
        .unwrap();
    let task_id = assigned.items[0]
        .task_id
        .expect("explicit test assignment must create a task");
    let expected = tasks
        .task(task_id, &UseScope::LongTerm)
        .unwrap()
        .task
        .revision
        .clone();
    s.registrar.services.tasks = Some(tasks.clone());
    let actions = [
        (OutputFormat::Markdown, RunId::new()),
        (OutputFormat::Docx, RunId::new()),
    ];
    let delivery = deliver_preparation(
        &s.runtime,
        &s.artifacts,
        &s.root,
        &s.registrar,
        HandoffPlan {
            run: s.request.run,
            actions: &actions,
            citation_bindings: &BTreeMap::from([("S1".into(), 0)]),
            task: PreparationTask::Linked {
                task_id,
                expected_revision: expected,
                requires_external_delivery: true,
            },
        },
        &|| true,
    )
    .unwrap();
    assert_eq!(delivery.registered.len(), 2);
    assert!(matches!(
        delivery.registered[0].task,
        PreparationTaskResult::Unlinked
    ));
    assert!(matches!(
        delivery.registered[1].task,
        PreparationTaskResult::AwaitingAcceptance
    ));
    let current = tasks.task(task_id, &UseScope::LongTerm).unwrap();
    assert_eq!(current.task.state, TaskState::AwaitingAcceptance);
    assert!(!current.task.outcome_known);
    assert_eq!(current.stage_evidence.len(), 1);
    assert_eq!(current.stage_evidence[0].stage, WorkStage::SavedCopy);
    assert!(!delivery.externally_delivered);
    println!(
        "ROOT_TASK_HANDOFF actual_task_store=true formats_verified=2 task_stage_updates=1 state=awaiting_acceptance completed=false external_delivery=false extraction_is_authored_contract=true"
    );
}

#[test]
fn calendar_counts_one_logical_work_event_for_three_screen_and_two_audio_observations() {
    use memoweave_app_runtime::timeline::*;
    use memoweave_understanding::contributions::*;
    use memoweave_understanding::episodes::ObservationInput;
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    let scope = UseScope::LongTerm;
    let mut screen_evidence = Vec::new();
    let mut episode = None;
    // Authored OCR/ASR representations test aggregation, not media extraction
    // quality or automatic semantic linking. Five raw observations describe
    // the same labeled work action; only one adopted work event is published.
    for index in 0..5 {
        let audio = index >= 3;
        let text = format!(
            "显式同一工作动作的{}观察{index}：核对预算",
            if audio { "语音" } else { "窗口" }
        );
        let mut record = s.sources.current(&s.parent.source, &scope).unwrap();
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
        record.kind = if audio {
            SourceKind::Microphone
        } else {
            SourceKind::Screen
        };
        record.resource = Resource {
            channel: if audio {
                Channel::Microphone
            } else {
                Channel::Window
            },
            id: format!("explicit-ui-count-fixture-{index}"),
        };
        record.display_name = "UI计数逻辑夹具，非原生媒体采集".into();
        record.content_sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
        record.content_bytes = text.len() as u64;
        record.processing = ProcessingState::Received;
        let accepted = s.sources.accept(record, text.as_bytes()).unwrap();
        let unit = if audio {
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            }
        } else {
            DocumentUnit::OcrLine { line_zero_based: 0 }
        };
        let published = s
            .sources
            .publish_representation(
                &accepted.source,
                &accepted.revision,
                RepresentationView {
                    source: accepted.source.clone(),
                    revision: accepted.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: unit.clone(),
                        text: text.clone(),
                        audio_range: audio.then_some(EvidenceLocator::Audio {
                            start_sample: 0,
                            end_sample: 16000,
                            sample_rate: 16000,
                            channel: 0,
                        }),
                    }],
                    gaps: vec![],
                    audio_layout: audio.then_some(AudioLayout {
                        samples_per_channel: 16000,
                        sample_rate: 16000,
                        channels: 1,
                    }),
                    image_layout: None,
                    extensions: vec![],
                },
                false,
            )
            .unwrap();
        let reference = EvidenceRef {
            source: published.source,
            source_revision: published.revision,
            locator: EvidenceLocator::Text {
                unit,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        };
        let observed = s
            .registrar
            .services
            .episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: format!("one-work-fixture-{index}"),
                evidence: reference.clone(),
                origin: if audio {
                    ObservationOrigin::Utterance
                } else {
                    ObservationOrigin::VisibleState
                },
                lane: "explicit-one-work-fixture".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: scope.clone(),
                processing_epochs: s.request.scope.epochs.clone(),
            })
            .unwrap();
        if !audio {
            episode.get_or_insert(observed.episode_id);
            screen_evidence.push(FieldEvidence {
                field: "action".into(),
                reference,
                exact_quote: Some(text),
            });
        }
    }
    let outcomes = Arc::new(OutcomeStore::new(
        s.db.module_writer("UND").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.registrar.services.episodes.clone(),
        s.registrar.services.memory.clone(),
        s.registrar.owner,
        Arc::new(|_| true),
        Arc::new(|_| {
            Ok(OutcomeFacts {
                activity: OutcomeActivity::Viewed,
                actor: None,
                participation: Participation::Unknown,
                creator: CreationOrigin::Unknown,
                extent: "显式计数夹具：同一核对动作".into(),
            })
        }),
        Arc::new(now),
    ));
    let event = outcomes
        .adopt(OutcomeCommand {
            operation: JobId::new(),
            logical_action: RunId::new(),
            proposal: WorkEventProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                episode_id: episode.unwrap(),
                thread_id: None,
                project: None,
                actor: None,
                stage: WorkStage::Viewed,
                level: EvidenceLevel::Observed,
                origin: ObservationOrigin::VisibleState,
                model_generated: false,
                contribution: Contribution::Unknown,
                evidence: screen_evidence,
                claimed_receipt: None,
                use_scope: scope.clone(),
            },
            object: None,
            links: vec![],
            epochs: s.request.scope.epochs.clone(),
        })
        .unwrap();
    let timeline = TimelineService::new(
        outcomes,
        "Asia/Shanghai",
        Arc::new(move || {
            let mut today = now();
            today.utc += chrono::Duration::days(1);
            TimelineAuthority {
                scope: UseScope::LongTerm,
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                now: today,
                memory_seq: 1,
                allowed: true,
            }
        }),
    )
    .unwrap();
    let day = timeline.page("2026-11-13", None).unwrap();
    assert_eq!(day.items.len(), 1);
    assert_eq!(day.items[0].id, event.id);
    for month in [Some(11), None] {
        let calendar = timeline.calendar(2026, month).unwrap();
        assert_eq!(
            calendar
                .iter()
                .find(|d| d.date == "2026-11-13")
                .unwrap()
                .records,
            1
        );
        let empty = calendar.iter().find(|d| d.date == "2026-11-12").unwrap();
        assert_eq!(empty.records, 0);
        assert!(!empty.coverage_known);
    }
    println!(
        "ROOT_CALENDAR input_observations=5 screen=3 audio=2 adopted_work_events=1 day_month_year_count=1 zero_history_selectable=true coverage_unknown=true media_quality_claim=false automatic_semantic_linking_claim=false"
    );
}

#[test]
fn real_timeline_snapshot_pages_ignore_later_events_until_refresh_and_calendar_counts_work_actions()
{
    use memoweave_app_runtime::timeline::*;
    use std::sync::Mutex;
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    fn create(s: &Setup, index: u32) {
        let mut request = s.request.clone();
        request.run = RunId::new();
        request.context.package_id = RunId::new();
        request.context.query_id = RunId::new();
        request.scope.formats = vec![OutputFormat::Markdown];
        request.output_stem = format!("时间线契约草稿{index}");
        s.runtime.prepare(request.clone()).unwrap();
        s.runtime.start(request.run).unwrap();
        let result = deliver_preparation(
            &s.runtime,
            &s.artifacts,
            &s.root,
            &s.registrar,
            HandoffPlan {
                run: request.run,
                actions: &[(OutputFormat::Markdown, RunId::new())],
                citation_bindings: &BTreeMap::from([("S1".into(), 0)]),
                task: PreparationTask::Unlinked,
            },
            &|| true,
        )
        .unwrap();
        assert_eq!(result.registered.len(), 1);
    }
    for index in 0..35 {
        create(&s, index)
    }
    let mut today = now();
    today.utc += chrono::Duration::days(1);
    let state = Arc::new(Mutex::new(TimelineAuthority {
        scope: UseScope::LongTerm,
        epochs: s.request.scope.epochs.clone(),
        now: today,
        memory_seq: s.db.memory_seq().unwrap(),
        allowed: true,
    }));
    let access = state.clone();
    let timeline = TimelineService::new(
        s.registrar.services.outcomes.clone(),
        "Asia/Shanghai",
        Arc::new(move || access.lock().unwrap().clone()),
    )
    .unwrap();
    let first = timeline.page("2026-11-13", None).unwrap();
    assert_eq!(first.items.len(), 30);
    let cursor = first.next_cursor.as_ref().unwrap().clone();
    create(&s, 99);
    let changes = timeline.changes("2026-11-13", first.snapshot_id).unwrap();
    assert_eq!(changes.new_count, 1);
    let last = timeline.page("2026-11-13", Some(&cursor)).unwrap();
    assert_eq!(last.items.len(), 5);
    let mut ids = first
        .items
        .iter()
        .map(|e| e.id)
        .collect::<std::collections::BTreeSet<_>>();
    for item in last.items {
        assert!(ids.insert(item.id))
    }
    assert_eq!(ids.len(), 35);
    assert!(last.next_cursor.is_none());
    assert_eq!(
        timeline
            .changes("2026-11-13", first.snapshot_id)
            .unwrap()
            .new_count,
        1
    );
    let days = timeline.calendar(2026, Some(11)).unwrap();
    assert_eq!(
        days.iter()
            .find(|d| d.date == "2026-11-13")
            .unwrap()
            .records,
        36
    );
    assert!(
        !days
            .iter()
            .find(|d| d.date == "2026-11-12")
            .unwrap()
            .coverage_known
    );
    assert_eq!(timeline.page("2026-11-12", None).unwrap().items.len(), 0);
    assert!(timeline.page("2026-11-15", None).is_err());
    let refreshed = timeline.page("2026-11-13", None).unwrap();
    assert_ne!(refreshed.snapshot_id, first.snapshot_id);
    assert_eq!(
        timeline
            .changes("2026-11-13", refreshed.snapshot_id)
            .unwrap()
            .new_count,
        0
    );
    state.lock().unwrap().epochs.deletion += 1;
    assert!(matches!(
        timeline.page("2026-11-13", Some(&cursor)),
        Err(TimelineError::Expired)
    ));
    state.lock().unwrap().allowed = false;
    assert!(matches!(
        timeline.calendar(2026, None),
        Err(TimelineError::Unavailable)
    ));
    println!(
        "ROOT_TIMELINE actual_ing_und_exe=true snapshot_before=35 later=1 pages=30+5 no_duplicate=true current_calendar=36 future_rejected=true scope_change_invalidates=true coverage_unknown_preserved=true"
    );
}

#[test]
#[ignore = "Actual installed/authenticated Codex turn through production policy/budget gateway; public fictional goal only"]
fn actual_codex_gateway_preparation_registers_docx_markdown_and_saved_events() {
    use memoweave_app_runtime::codex_dispatch::*;
    use memoweave_model_gateway::{budget::*, egress::*};
    use memoweave_policy::*;
    use std::collections::BTreeSet;
    let temp = tempfile::tempdir().unwrap();
    let mut s = Setup::new(temp.path(), false);
    let workspace = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let current_handshake=std::env::var_os("MEMOWEAVE_EXE006_HANDSHAKE").map(std::path::PathBuf::from);
    let report: serde_json::Value = if let Some(path)=&current_handshake {
        assert!(path.is_absolute());let current:serde_json::Value=serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(current["model_send"],false);assert!(current["code"].is_null());assert_eq!(current["backend"]["model"],"gpt-6.1-sol");assert_eq!(current["backend"]["model_provider"],"openai");
        serde_json::json!({"cases":[{"result":{"probe":{"schema_version":1,"status":"ready","backend":current["backend"],"gap_codes":[],"fixture_artifact_sha256":format!("{:x}",Sha256::digest(std::fs::read(path).unwrap()))},"evidence":{"configuration_sha256":current["configuration_sha256"]}}}]})
    }else {serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/execution/backend-probe.json")).unwrap(),
    )
    .unwrap()};
    let probe: BackendProbe =
        serde_json::from_value(report["cases"][0]["result"]["probe"].clone()).unwrap();
    probe.validate().unwrap();
    let backend = probe.backend.as_ref().unwrap().clone();
    let driver = CodexBridge::new(CodexBridgeConfig {
        python:std::env::var_os("MEMOWEAVE_BASE_PYTHON").map(std::path::PathBuf::from).unwrap_or_else(||workspace.join(".venv/Scripts/python.exe")),
        bridge: workspace.join("workers/execution/bridge.py"),
        backend: backend.clone(),
        configuration_sha256: report["cases"][0]["result"]["evidence"]["configuration_sha256"]
            .as_str()
            .unwrap()
            .into(),
        timeout: std::time::Duration::from_secs(180),
    })
    .unwrap();
    let driver=if let Some(path)=&current_handshake {
        let current:serde_json::Value=serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        driver.with_executable(current["executable"]["executable"].as_str().unwrap(),current["executable"]["executable_sha256"].as_str().unwrap()).unwrap()
    }else{driver};
    let transport = CodexTransport::new(driver);
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([103; 16]), [105; 32]);
    let policy = Arc::new(
        PolicyService::open(
            s.db.module_writer("POL").unwrap(),
            s.db.read_view(),
            key.protected_document(temp.path().join("policy.aead"), "POL-intents")
                .unwrap(),
        )
        .unwrap(),
    );
    let source_resource = s
        .sources
        .current(&s.parent.source, &UseScope::LongTerm)
        .unwrap()
        .resource;
    let agent = Resource {
        channel: Channel::Agent,
        id: "installed-codex-root-preparation".into(),
    };
    let resources = BTreeSet::from([
        source_resource,
        agent.clone(),
        s.request.scope.output_root.clone(),
    ]);
    let grants = [Permission::Memory, Permission::Execution, Permission::Cloud]
        .into_iter()
        .map(|permission| Grant {
            id: GrantId::new(),
            permission,
            resources: resources.clone(),
            purposes: BTreeSet::from(["work_draft".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::from(["openai".into()]),
            expires_at: None,
            revoked: false,
        })
        .collect();
    policy
        .replace_grants(1, grants, "explicit-public-root-preparation-evaluation")
        .unwrap();
    let stamp = policy.cache_stamp().unwrap();
    let ledger = Arc::new(BudgetLedger::new(
        s.db.module_writer("MDL").unwrap(),
        s.db.read_view(),
    ));
    ledger
        .configure(
            "root-public-preparation-eval",
            BudgetUnit::Tokens,
            100000,
            stamp.epochs.clone(),
        )
        .unwrap();
    let gateway = Arc::new(
        EgressGateway::new(
            policy.clone(),
            ledger,
            transport.verifier(s.sources.clone()),
            EgressConfig {
                enabled: true,
                provider_id: "openai".into(),
                agent_resource: agent,
                account_id: "root-public-preparation-eval".into(),
                price: Price {
                    version: "token-admission-no-monetary-price-claim-v1".into(),
                    unit: BudgetUnit::Tokens,
                    input_micro_per_million: None,
                    output_micro_per_million: None,
                },
                protocol_token_reserve: 8192,
                instruction_templates: BTreeMap::from([(
                    "work_draft".into(),
                    PREPARATION_TEMPLATE.into(),
                )]),
            },
            transport.clone(),
        )
        .unwrap(),
    );
    let dispatch = preparation_dispatcher(gateway, transport, s.sources.clone());
    let now_real = || TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let at = now_real();
    s.artifacts = ArtifactStore::new(
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(now_real),
    );
    s.registrar.clock = Arc::new(now_real);
    s.registrar.services.outcomes = Arc::new(OutcomeStore::new(
        s.db.module_writer("UND").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.registrar.services.episodes.clone(),
        s.registrar.services.memory.clone(),
        s.registrar.owner,
        Arc::new(|_| true),
        s.registrar.services.proofs.authority(),
        Arc::new(now_real),
    ));
    let mut expires = at.clone();
    expires.utc += chrono::Duration::minutes(10);
    s.request.run = RunId::new();
    s.request.context.created_at = at;
    s.request.context.expires_at = expires.clone();
    s.request.scope.expires_at = expires;
    s.request.context.epochs = stamp.epochs.clone();
    s.request.scope.epochs = stamp.epochs.clone();
    s.request.scope.route = backend.data_route.clone();
    s.request.output_stem = "真实Codex预算准备草稿".into();
    let stamp_copy = stamp.clone();
    s.runtime = ExecutionRuntime::new(
        probe,
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(move |_, _| policy.cache_is_current(&stamp_copy)),
        Arc::new(|_, _| true),
        Arc::new(now_real),
        dispatch,
        Arc::new(|_| {}),
    )
    .unwrap();
    s.runtime.prepare(s.request.clone()).unwrap();
    let start = std::time::Instant::now();
    let state = s.runtime.start(s.request.run).unwrap();
    assert_eq!(
        state.status,
        RunStatus::Running,
        "actual result: {:?}",
        state.gaps
    );
    let result = s
        .deliver(&[
            (OutputFormat::Markdown, RunId::new()),
            (OutputFormat::Docx, RunId::new()),
        ])
        .unwrap();
    assert_eq!(result.verified_files.len(), 2);
    assert_eq!(result.registered.len(), 2);
    assert!(result.registration_pending.is_empty());
    assert!(!result.externally_delivered);
    for registered in &result.registered {
        let event = s
            .registrar
            .services
            .outcomes
            .event(
                registered.saved_work_event,
                &UseScope::LongTerm,
                &s.request.scope.epochs,
            )
            .unwrap();
        assert_eq!(event.event.stage, WorkStage::SavedCopy);
        assert_eq!(event.event.level, EvidenceLevel::ToolVerified);
        assert_eq!(event.event.contribution, Contribution::AgentAssisted);
    }
    let artifact=if current_handshake.is_some(){
        let attempt=std::env::var("MEMOWEAVE_EXE006_ATTEMPT").unwrap_or_else(|_|"external-current".into());
        assert!(!attempt.is_empty()&&attempt.len()<=64&&attempt.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-'));
        let out=workspace.join("artifacts/execution/unified-delivery").join(attempt);assert!(!out.exists(),"preserve the original model run");std::fs::create_dir_all(&out).unwrap();
        for receipt in &result.verified_files {
            assert!(receipt.input_binding_sha256.as_ref().is_some_and(|h|h.len()==64));
            let original=temp.path().join("output").join(&receipt.leaf_name);
            // The owning root's actual directory is fixed by Setup; preserve
            // independently read bytes for review before the TempDir closes.
            let actual=std::fs::read(&original).unwrap();assert_eq!(format!("{:x}",Sha256::digest(&actual)),receipt.sha256);
            std::fs::write(out.join(&receipt.leaf_name),actual).unwrap();
        }
        out.join("result.json")
    }else {workspace.join("artifacts/execution/root-preparation.json")};
    std::fs::write(artifact,serde_json::to_vec_pretty(&serde_json::json!({"actual_codex":true,"actual_policy_budget_gateway":true,"actual_sqlcipher_ing_und":true,"verified_files":result.verified_files,"registered":result.registered,"elapsed_seconds":start.elapsed().as_secs_f64(),"externally_delivered":false,"scope":"Public fictional explicit goal; initial setup dispatcher is a contract fixture, the separately identified final run uses actual installed Codex and production Root dispatcher. No real user work sent; does not count full OPS readiness or live UI."})).unwrap()).unwrap();
    println!(
        "ROOT_ACTUAL_CODEX preparation=true verified_files=2 registered_sources=2 saved_work_events=2 externally_delivered=false elapsed_ms={}",
        start.elapsed().as_millis()
    );
}
