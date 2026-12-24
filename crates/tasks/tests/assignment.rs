#[path = "cases/candidate_review.rs"]
mod candidate_review_cases;
#[path = "cases/commands.rs"]
mod command_cases;
#[path = "../../memory/tests/common/mod.rs"]
mod common;
#[path = "cases/identity_feedback.rs"]
mod identity_feedback_cases;
#[path = "cases/import_intent.rs"]
mod import_intent_cases;
#[path = "cases/lifecycle.rs"]
mod lifecycle_cases;
#[path = "cases/snapshots.rs"]
mod snapshot_cases;
#[path = "cases/verification_reminders.rs"]
mod verification_reminder_cases;
use memoweave_domain::*;
use memoweave_ingestion::canonical_links::*;
use memoweave_ingestion::duplicates::*;
use memoweave_ingestion::*;
use memoweave_memory::{Entity, EntityKind, MemoryRepository};
use memoweave_policy::UseScope;
use memoweave_storage::*;
use memoweave_tasks::*;
use memoweave_understanding::{association::CatalogSnapshot, extraction::*};
use memoweave_understanding::{outcomes::*, work_threads::EpisodeStore};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    canonical: Arc<CanonicalLinks>,
    repo: Arc<TaskRepository>,
    episodes: Arc<EpisodeStore>,
    outcomes: Arc<OutcomeStore>,
    outcome_facts: Arc<std::sync::Mutex<BTreeMap<RunId, OutcomeFacts>>>,
    user: EntityId,
    speaker: EntityId,
    project: EntityId,
    proof: EvidenceRef,
    clock: Arc<std::sync::Mutex<TimeMark>>,
}
impl Setup {
    fn new(path: &Path, gate: TaskCommitGate) -> Self {
        Self::with_text_gate(path, gate, Arc::new(|_| true))
    }
    fn with_text_gate(
        path: &Path,
        gate: TaskCommitGate,
        text_gate: SourceTextRetentionGate,
    ) -> Self {
        let mut registry = MigrationRegistry::default();
        for registered_migration in [
            memoweave_ingestion::migration(),
            binary_retention_migration(),
            canonical_links_migration(),
            memoweave_ingestion::lifecycle_migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            memoweave_memory::proposal_migration(),
            memoweave_tasks::migration(),
            memoweave_identity::enrollment::migration(),
            memoweave_identity::revisions::migration(),
            memoweave_identity::lifecycle::migration(),
            user_operations_migration(),
            verification_reminder_migration(),
            task_lifecycle_migration(),
            memoweave_understanding::work_threads::migration(),
            outcome_migration(),
            memoweave_retrieval::migration(),
        ] {
            registry.register(registered_migration).unwrap();
        }
        #[cfg(windows)]
        for registered_migration in [
            memoweave_execution::run_migration(),
            memoweave_execution::artifact_migration(),
        ] {
            registry.register(registered_migration).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([67; 16]), [71; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let sources = Arc::new(
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
                Arc::new(|_, _| true),
            )
            .with_text_retention_gate(text_gate),
        );
        let memory = Arc::new(
            MemoryRepository::new(
                db.module_writer("MEM").unwrap(),
                db.read_view(),
                sources.clone(),
                Arc::new(|_| true),
            )
            .unwrap(),
        );
        let user = EntityId::new();
        let speaker = EntityId::new();
        let project = EntityId::new();
        for (id, name, kind) in [
            (user, "用户", EntityKind::Person),
            (speaker, "王主任", EntityKind::Person),
            (project, "灯塔", EntityKind::Project),
        ] {
            memory
                .create_entity(
                    Entity {
                        id,
                        kind,
                        name: name.into(),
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
        }
        let canonical = Arc::new(CanonicalLinks::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            sources.clone(),
            DuplicateDetector::new(sources.clone(), Arc::new(|_| true)),
            Arc::new(|_| true),
        ));
        let episodes = Arc::new(EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        ));
        let outcome_facts: Arc<std::sync::Mutex<BTreeMap<RunId, OutcomeFacts>>> =
            Arc::new(std::sync::Mutex::new(BTreeMap::new()));
        let facts = outcome_facts.clone();
        let outcomes = Arc::new(OutcomeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            episodes.clone(),
            memory.clone(),
            user,
            Arc::new(|_| true),
            Arc::new(move |command| {
                facts
                    .lock()
                    .unwrap()
                    .get(&command.logical_action)
                    .cloned()
                    .ok_or(memoweave_understanding::UnderstandingError::UnsupportedVerification)
            }),
            Arc::new(|| common::at(13)),
        ));
        let clock = Arc::new(std::sync::Mutex::new(common::at(13)));
        let c = clock.clone();
        let repo = Arc::new(
            TaskRepository::new(
                db.module_writer("TSK").unwrap(),
                db.read_view(),
                sources.clone(),
                memory.clone(),
                canonical.clone(),
                gate,
            )
            .with_clock(Arc::new(move || c.lock().unwrap().clone()))
            .with_outcomes(
                outcomes.clone(),
                Arc::new(|| Epochs {
                    policy: 1,
                    deletion: 1,
                }),
            ),
        );
        let proof = common::source(
            &sources,
            "受控夹具角色见证，非自动声纹识别结果",
            13,
            UseScope::LongTerm,
        );
        Self {
            db,
            sources,
            memory,
            canonical,
            repo,
            episodes,
            outcomes,
            outcome_facts,
            user,
            speaker,
            project,
            proof,
            clock,
        }
    }
    fn batch(
        &self,
        text: &str,
        due: &str,
        intent: ExtractionIntent,
        scope: UseScope,
    ) -> AssignmentBatch {
        let primary = common::source(&self.sources, text, 13, scope.clone());
        self.batch_for(primary, text, due, intent, scope)
    }
    fn batch_for(
        &self,
        primary: EvidenceRef,
        text: &str,
        due: &str,
        intent: ExtractionIntent,
        scope: UseScope,
    ) -> AssignmentBatch {
        self.batch_for_goal(primary, text, "核对灯塔预算", due, intent, scope)
    }
    fn batch_for_goal(
        &self,
        primary: EvidenceRef,
        text: &str,
        goal: &str,
        due: &str,
        intent: ExtractionIntent,
        scope: UseScope,
    ) -> AssignmentBatch {
        let proof = if matches!(scope, UseScope::RunOnly { .. }) {
            common::source(&self.sources, "本次会话的受控角色见证", 13, scope.clone())
        } else {
            self.proof.clone()
        };
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary: primary.clone(),
            use_scope: scope.clone(),
            context: ExtractionContext {
                current_user: self.user,
                speaker: Some(self.speaker),
                listener: Some(self.user),
                current_project: Some(self.project),
                catalog_ids: vec![self.user, self.speaker, self.project],
                context_evidence: vec![proof],
                existing_tasks: vec![],
            },
        };
        let source = self.sources.current(&primary.source, &scope).unwrap();
        let catalog = CatalogSnapshot::read(&self.memory, &request.context.catalog_ids).unwrap();
        let raw = RawExtraction {
            intent,
            tasks: vec![RawTaskMention {
                quote: text.into(),
                goal_quote: goal.into(),
                assignee_quote: "你".into(),
                due_quote: due.into(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: "灯塔".into(),
                requirements_quote: String::new(),
            }],
        };
        let proposals = validate_extraction(&request, &source, text, raw, &catalog).unwrap();
        AssignmentBatch {
            operation: RunId::new(),
            current_user: self.user,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: request.operation_id,
                model_identity: "unit-contract-provider-not-real-inference".into(),
                input: primary,
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: scope,
            },
        }
    }
    fn count(&self, table: &str) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        self.db
            .read_view()
            .query(|c| c.query_row(&sql, [], |r| r.get(0)))
            .unwrap()
    }
    fn change(
        &self,
        ids: &[EntityId],
        text: &str,
        due: &str,
        intent: ExtractionIntent,
        bind: bool,
    ) -> AssignmentBatch {
        let primary = common::source(&self.sources, text, 13, UseScope::LongTerm);
        let mut context = ExtractionContext {
            current_user: self.user,
            speaker: Some(self.speaker),
            listener: Some(self.user),
            current_project: Some(self.project),
            catalog_ids: vec![self.user, self.speaker, self.project],
            context_evidence: vec![self.proof.clone()],
            existing_tasks: vec![],
        };
        for id in ids {
            let task = self.repo.task(*id, &UseScope::LongTerm).unwrap();
            context.existing_tasks.push(ExistingTaskHint {
                task_id: *id,
                project: task.task.project,
                description: task.task.title.clone(),
                evidence: task.task.sources.clone(),
                manual_due_protected: false,
            });
        }
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary: primary.clone(),
            use_scope: UseScope::LongTerm,
            context,
        };
        let catalog = CatalogSnapshot::read(&self.memory, &request.context.catalog_ids).unwrap();
        let source = self
            .sources
            .current(&primary.source, &UseScope::LongTerm)
            .unwrap();
        let raw = RawExtraction {
            intent,
            tasks: vec![RawTaskMention {
                quote: text.into(),
                goal_quote: "灯塔预算".into(),
                assignee_quote: "".into(),
                due_quote: due.into(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: "灯塔".into(),
                requirements_quote: String::new(),
            }],
        };
        let proposals = validate_extraction(&request, &source, text, raw, &catalog).unwrap();
        let binding = if bind {
            Some(TaskChangeBinding {
                task: self
                    .repo
                    .task(ids[0], &UseScope::LongTerm)
                    .unwrap()
                    .task
                    .revision
                    .clone(),
                evidence: vec![primary.clone()],
                context_revision: None,
            })
        } else {
            None
        };
        AssignmentBatch {
            operation: RunId::new(),
            current_user: self.user,
            change_binding: binding,
            extraction: ExtractionResult {
                operation_id: request.operation_id,
                model_identity: "unit-contract-provider".into(),
                input: primary,
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: UseScope::LongTerm,
            },
        }
    }
    fn audio_source(&self, text: &str, offset: i64) -> EvidenceRef {
        self.audio_source_for(text, offset, UseScope::LongTerm)
    }
    fn audio_source_for(&self, text: &str, offset: i64, scope: UseScope) -> EvidenceRef {
        // Text bytes with an authored audio layout test the cross-module
        // contract. This is deliberately not an acoustic/real-device claim.
        let original = common::source(&self.sources, text, 13, scope.clone());
        let mut record = self.sources.current(&original.source, &scope).unwrap();
        record.source.device_id = DeviceId::new();
        record.source.stream_id = StreamId::new();
        record.revision.entity_id = EntityId::new();
        record.revision.revision_id = RevisionId::new();
        record.revision.number = 1;
        record.kind = SourceKind::Microphone;
        record.resource.channel = memoweave_policy::Channel::Microphone;
        record.time.captured_at.utc += chrono::Duration::milliseconds(offset);
        record.time.occurred = OccurrenceTime::Known {
            at: record.time.captured_at.clone(),
        };
        let saved = self.sources.accept(record, text.as_bytes()).unwrap();
        let unit = DocumentUnit::TranscriptSegment {
            segment_zero_based: 0,
        };
        let view = RepresentationView {
            source: saved.source.clone(),
            revision: saved.revision.clone(),
            units: vec![ParsedUnit {
                unit: unit.clone(),
                text: text.into(),
                audio_range: Some(EvidenceLocator::Audio {
                    start_sample: 0,
                    end_sample: 160000,
                    sample_rate: 16000,
                    channel: 0,
                }),
            }],
            gaps: vec![],
            audio_layout: Some(AudioLayout {
                samples_per_channel: 160000,
                sample_rate: 16000,
                channels: 1,
            }),
            image_layout: None,
            extensions: vec![],
        };
        let parsed = self
            .sources
            .publish_representation(&saved.source, &saved.revision, view, false)
            .unwrap();
        EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        }
    }
}

#[test]
fn one_hundred_replays_keep_one_pending_task_unknown_acceptance_and_one_creation_event() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let batch = s.batch(
        "请你明天核对灯塔预算。",
        "明天",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    );
    let receipt = s.repo.adopt(batch.clone()).unwrap();
    let id = receipt.items[0].task_id.unwrap();
    assert_eq!(receipt.items[0].effect, AssignmentEffect::Created);
    for _ in 0..100 {
        assert_eq!(
            s.repo.adopt(batch.clone()).unwrap().items[0].task_id,
            Some(id)
        );
    }
    for _ in 0..100 {
        let mut replay = batch.clone();
        replay.operation = RunId::new();
        assert_eq!(
            s.repo.adopt(replay).unwrap().items[0].effect,
            AssignmentEffect::Duplicate
        );
    }
    assert_eq!(s.count("tsk_tasks"), 1);
    assert_eq!(s.count("tsk_task_history"), 1);
    let task = s.repo.task(id, &UseScope::LongTerm).unwrap();
    assert_eq!(task.task.state, TaskState::Pending);
    assert_eq!(task.task.acceptance, Acceptance::Unknown);
    assert!(!task.task.outcome_known);
    assert_eq!(
        task.task.due.primary_value(),
        serde_json::json!("2026-11-14")
    );
    let events: i64 =
        s.db.read_view()
            .query(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM sto_outbox WHERE topic='task.created'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert_eq!(events, 1);
}

#[test]
fn source_revision_updates_the_same_task_and_replaces_old_unprotected_requirements() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let batch = s.batch(
        "请你明天核对灯塔预算，金额是100元。",
        "明天",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    );
    let id = s.repo.adopt(batch.clone()).unwrap().items[0]
        .task_id
        .unwrap();
    let source = &batch.extraction.input;
    let mut view = s.sources.view(&source.source, &UseScope::LongTerm).unwrap();
    let text = "请你后天核对灯塔预算，金额是200元。";
    view.units[0].text = text.into();
    let new = s
        .sources
        .publish_representation(&source.source, &source.source_revision, view, false)
        .unwrap();
    let primary = EvidenceRef {
        source: new.source,
        source_revision: new.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let revised = s.batch_for(
        primary,
        text,
        "后天",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    );
    assert_eq!(s.repo.adopt(revised).unwrap().items[0].task_id, Some(id));
    let task = s.repo.task(id, &UseScope::LongTerm).unwrap();
    assert_eq!(task.task.revision.number, 2);
    assert_eq!(
        task.task.due.primary_value(),
        serde_json::json!("2026-11-15")
    );
    assert_eq!(task.task.requirements, vec![text]);
    assert_eq!(s.count("tsk_tasks"), 1);
    assert!(matches!(s.repo.adopt(batch), Err(TaskError::Unavailable)));
}

#[test]
fn conditional_material_stays_a_candidate_and_revoked_batches_are_denied() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let gate = allowed.clone();
    let s = Setup::new(temp.path(), Arc::new(move |_| gate.load(Ordering::SeqCst)));
    let batch = s.batch(
        "如果审批通过，再请你核对灯塔预算。",
        "",
        ExtractionIntent::Conditional,
        UseScope::LongTerm,
    );
    let receipt = s.repo.adopt(batch).unwrap();
    assert_eq!(receipt.items[0].effect, AssignmentEffect::Candidate);
    assert_eq!(s.count("tsk_tasks"), 0);
    assert_eq!(s.repo.candidates(&UseScope::LongTerm).unwrap().len(), 1);
    allowed.store(false, Ordering::SeqCst);
    assert!(matches!(
        s.repo.adopt(s.batch(
            "请你核对灯塔预算。",
            "",
            ExtractionIntent::Assignment,
            UseScope::LongTerm
        )),
        Err(TaskError::Unavailable)
    ));
    assert_eq!(s.count("tsk_tasks"), 0);
}

#[test]
fn source_candidate_lookup_filters_before_global_limit_and_rechecks_withdrawal() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let mut metrics = vec![];
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let mut admitted = vec![];
        for _ in 0..202 {
            let batch = s.batch(
                "如果审批通过，再请你核对灯塔预算。",
                "",
                ExtractionIntent::Conditional,
                scope.clone(),
            );
            let source = batch.extraction.input.source.clone();
            let receipt = s.repo.adopt(batch).unwrap();
            admitted.push((receipt.items[0].candidate_id.unwrap(), source));
        }
        let first = s.repo.candidates(&scope).unwrap();
        assert_eq!(first.len(), 200);
        let visible = first
            .iter()
            .map(|c| c.candidate_id)
            .collect::<std::collections::BTreeSet<_>>();
        let (id, source) = admitted
            .iter()
            .find(|(id, _)| !visible.contains(id))
            .unwrap();
        let mut samples = vec![];
        for _ in 0..80 {
            let start = std::time::Instant::now();
            let found = s.repo.candidates_for_source(&scope, source).unwrap();
            samples.push(start.elapsed().as_secs_f64() * 1000.);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].candidate_id, *id);
        }
        samples.sort_by(f64::total_cmp);
        assert!(
            samples[75] < 50.,
            "source candidate lookup p95={}ms",
            samples[75]
        );
        s.sources
            .set_lifecycle(source, SourceLifecycle::Deleted)
            .unwrap();
        assert!(
            s.repo
                .candidates_for_source(&scope, source)
                .unwrap()
                .is_empty()
        );
        metrics.push(serde_json::json!({"scope":scope,"candidates":202,"global_limit":200,"queries":80,"source_query_p95_ms":samples[75],"withdrawal_denied":true}));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::create_dir_all(root.join("artifacts/tasks")).unwrap();
    std::fs::write(
        root.join("artifacts/tasks/source-candidates.json"),
        serde_json::to_vec_pretty(&metrics).unwrap(),
    )
    .unwrap();
}

#[test]
fn run_only_task_and_candidates_stay_out_of_sql_and_disappear_at_session_end() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let batch = s.batch(
        "请你核对灯塔预算。",
        "",
        ExtractionIntent::Assignment,
        scope.clone(),
    );
    let receipt = s.repo.adopt(batch).unwrap();
    let id = receipt.items[0].task_id.unwrap();
    assert_eq!(
        s.repo.task(id, &scope).unwrap().task.state,
        TaskState::Pending
    );
    assert!(s.repo.task(id, &UseScope::LongTerm).is_err());
    assert_eq!(s.count("tsk_tasks"), 0);
    assert_eq!(s.count("tsk_operations"), 0);
    assert_eq!(s.count("tsk_task_history"), 0);
    s.repo.end_run(run).unwrap();
    s.sources.end_run(run).unwrap();
    assert!(s.repo.task(id, &scope).is_err());
    assert!(s.repo.list(&scope, 0, 200).unwrap().is_empty());
}

#[test]
fn a_policy_cut_at_the_final_commit_gate_leaves_no_operation_or_business_rows() {
    use std::sync::atomic::AtomicUsize;
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let temp = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let s = Setup::new(
            temp.path(),
            Arc::new(move |_| count.fetch_add(1, Ordering::SeqCst) == 0),
        );
        let batch = s.batch(
            "请你核对灯塔预算。",
            "",
            ExtractionIntent::Assignment,
            scope.clone(),
        );
        assert!(matches!(s.repo.adopt(batch), Err(TaskError::Unavailable)));
        assert!(calls.load(Ordering::SeqCst) >= 2);
        for table in [
            "tsk_tasks",
            "tsk_task_history",
            "tsk_origins",
            "tsk_operations",
            "tsk_candidates",
        ] {
            assert_eq!(s.count(table), 0, "{table}");
        }
        assert!(s.repo.list(&scope, 0, 200).unwrap().is_empty());
    }
}

#[test]
fn two_grouped_device_observations_form_one_task_and_add_provenance_without_executing() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let text = "请你明天核对灯塔预算，重点检查各项合同金额、付款进度与验收资料，发现差异另列一栏说明，所有数值保留原始凭证编号。";
    let a = s.audio_source(text, 0);
    let b = s.audio_source(text, 100);
    let probe = DuplicateProbe {
        operation: JobId::new(),
        left: a.clone(),
        right: b.clone(),
        left_origin: CaptureOrigin::Original,
        right_origin: CaptureOrigin::Original,
        use_scope: UseScope::LongTerm,
    };
    s.canonical
        .apply(CanonicalOperation {
            operation: RunId::new(),
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            use_scope: UseScope::LongTerm,
            action: CanonicalAction::AutoLink { probe },
        })
        .unwrap();
    let first = s
        .repo
        .adopt(s.batch_for(
            a,
            text,
            "明天",
            ExtractionIntent::Assignment,
            UseScope::LongTerm,
        ))
        .unwrap();
    let second = s
        .repo
        .adopt(s.batch_for(
            b,
            text,
            "明天",
            ExtractionIntent::Assignment,
            UseScope::LongTerm,
        ))
        .unwrap();
    assert_eq!(first.items[0].task_id, second.items[0].task_id);
    assert_eq!(second.items[0].effect, AssignmentEffect::Duplicate);
    assert_eq!(s.count("tsk_tasks"), 1);
    let task = s
        .repo
        .task(first.items[0].task_id.unwrap(), &UseScope::LongTerm)
        .unwrap();
    assert_eq!(task.origins.len(), 2);
    assert_eq!(task.task.revision.number, 2);
    assert_eq!(task.task.state, TaskState::Pending);
    let events: i64 =
        s.db.read_view()
            .query(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM sto_outbox WHERE topic LIKE 'execution.%'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert_eq!(events, 0);
}

#[test]
fn late_source_association_redirects_existing_tasks_and_does_not_create_or_restart_work() {
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let temp = tempfile::tempdir().unwrap();
        let s = Setup::new(temp.path(), Arc::new(|_| true));
        let text = "请你明天核对灯塔预算，重点检查合同金额、付款进度与验收资料，记录发现的每一项差异，所有数值保留原始凭证编号。";
        let a = s.audio_source_for(text, 0, scope.clone());
        let b = s.audio_source_for(text, 100, scope.clone());
        let first = s
            .repo
            .adopt(s.batch_for(
                a.clone(),
                text,
                "明天",
                ExtractionIntent::Assignment,
                scope.clone(),
            ))
            .unwrap()
            .items[0]
            .task_id
            .unwrap();
        let second = s
            .repo
            .adopt(s.batch_for(
                b.clone(),
                text,
                "明天",
                ExtractionIntent::Assignment,
                scope.clone(),
            ))
            .unwrap()
            .items[0]
            .task_id
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(s.repo.list(&scope, 0, 200).unwrap().len(), 2);
        let source_change = s
            .canonical
            .apply(CanonicalOperation {
                operation: RunId::new(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: scope.clone(),
                action: CanonicalAction::AutoLink {
                    probe: DuplicateProbe {
                        operation: JobId::new(),
                        left: a.clone(),
                        right: b.clone(),
                        left_origin: CaptureOrigin::Original,
                        right_origin: CaptureOrigin::Original,
                        use_scope: scope.clone(),
                    },
                },
            })
            .unwrap();
        let request = TaskReconciliationRequest {
            operation: RunId::new(),
            source_change,
            current_user: s.user,
            use_scope: scope.clone(),
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        };
        let receipt = s
            .repo
            .reconcile_sources(request.clone(), Arc::new(|_| true))
            .unwrap();
        assert_eq!(receipt.aliases.len(), 1);
        assert!(receipt.needs_review.is_empty());
        assert_eq!(s.repo.list(&scope, 0, 200).unwrap().len(), 1);
        let left = s.repo.task(first, &scope).unwrap();
        let right = s.repo.task(second, &scope).unwrap();
        assert_eq!(left.task.task_id, right.task.task_id);
        assert_eq!(left.origins.len(), 2);
        assert_eq!(left.task.state, TaskState::Pending);
        for _ in 0..100 {
            assert_eq!(
                s.repo
                    .reconcile_sources(request.clone(), Arc::new(|_| true))
                    .unwrap()
                    .aliases
                    .len(),
                1
            );
        }
        assert_eq!(s.repo.list(&scope, 0, 200).unwrap().len(), 1);
        let count:i64=s.db.read_view().query(|c|c.query_row("SELECT COUNT(*) FROM sto_outbox WHERE topic LIKE 'execution.%' OR topic LIKE 'reminder.%'",[],|r|r.get(0))).unwrap();
        assert_eq!(count, 0);
        let members = vec![b.source.clone()];
        let confirmation = common::source(
            &s.sources,
            &canonical_detach_confirmation(&a.source, &members),
            13,
            scope.clone(),
        );
        let split = s
            .canonical
            .apply(CanonicalOperation {
                operation: RunId::new(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: scope.clone(),
                action: CanonicalAction::Detach {
                    anchor: a,
                    members,
                    confirmation,
                },
            })
            .unwrap();
        let request = TaskReconciliationRequest {
            operation: RunId::new(),
            source_change: split,
            current_user: s.user,
            use_scope: scope.clone(),
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        };
        let receipt = s
            .repo
            .reconcile_sources(request.clone(), Arc::new(|_| true))
            .unwrap();
        assert_eq!(receipt.restored.len(), 1);
        assert!(receipt.aliases.is_empty());
        assert!(receipt.needs_review.is_empty());
        assert_eq!(s.repo.list(&scope, 0, 200).unwrap().len(), 2);
        assert_eq!(s.repo.task(first, &scope).unwrap().task.task_id, first);
        assert_eq!(s.repo.task(second, &scope).unwrap().task.task_id, second);
        for _ in 0..100 {
            assert_eq!(
                s.repo
                    .reconcile_sources(request.clone(), Arc::new(|_| true))
                    .unwrap()
                    .restored
                    .len(),
                1
            );
        }
        assert_eq!(s.repo.list(&scope, 0, 200).unwrap().len(), 2);
    }
}

#[test]
fn existing_due_changes_require_a_bound_revision_and_competing_tasks_stay_separate() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let first = s
        .repo
        .adopt(s.batch(
            "请你明天核对灯塔预算。",
            "明天",
            ExtractionIntent::Assignment,
            UseScope::LongTerm,
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    let second = s
        .repo
        .adopt(s.batch(
            "另一次会：请你明天核对灯塔预算。",
            "明天",
            ExtractionIntent::Assignment,
            UseScope::LongTerm,
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    assert_ne!(first, second);
    let ambiguous = s.change(
        &[first, second],
        "灯塔预算改到下周二交。",
        "下周二",
        ExtractionIntent::ReviseDue,
        false,
    );
    assert_eq!(
        s.repo.adopt(ambiguous).unwrap().items[0].effect,
        AssignmentEffect::Candidate
    );
    let unbound = s.change(
        &[first],
        "灯塔预算改到下周二交。",
        "下周二",
        ExtractionIntent::ReviseDue,
        false,
    );
    assert_eq!(
        s.repo.adopt(unbound).unwrap().items[0].effect,
        AssignmentEffect::Candidate
    );
    assert_eq!(
        s.repo
            .task(first, &UseScope::LongTerm)
            .unwrap()
            .task
            .revision
            .number,
        1
    );
    let clear = s.change(
        &[first],
        "灯塔预算改到下周二交。",
        "下周二",
        ExtractionIntent::ReviseDue,
        true,
    );
    let receipt = s.repo.adopt(clear.clone()).unwrap();
    assert_eq!(receipt.items[0].task_id, Some(first));
    assert_eq!(receipt.items[0].effect, AssignmentEffect::Updated);
    assert_eq!(
        s.repo
            .task(first, &UseScope::LongTerm)
            .unwrap()
            .task
            .due
            .primary_value(),
        serde_json::json!("2026-11-17")
    );
    assert_eq!(
        s.repo
            .task(second, &UseScope::LongTerm)
            .unwrap()
            .task
            .due
            .primary_value(),
        serde_json::json!("2026-11-14")
    );
    let mut stale = clear;
    stale.operation = RunId::new();
    assert!(matches!(s.repo.adopt(stale), Err(TaskError::Conflict)));
    assert_eq!(s.count("tsk_tasks"), 2);
}

#[test]
fn repeat_review_proposals_keep_one_candidate_and_changed_goals_do_not_create_duplicate_tasks() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let batch = s.batch(
        "如果审批通过，再请你核对灯塔预算。",
        "",
        ExtractionIntent::Conditional,
        UseScope::LongTerm,
    );
    let first = s.repo.adopt(batch.clone()).unwrap().items[0].candidate_id;
    for _ in 0..100 {
        let mut replay = batch.clone();
        replay.operation = RunId::new();
        assert_eq!(s.repo.adopt(replay).unwrap().items[0].candidate_id, first);
    }
    assert_eq!(s.count("tsk_candidates"), 1);
    let original = s.batch(
        "请你核对灯塔预算。",
        "",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    );
    let task = s.repo.adopt(original.clone()).unwrap().items[0]
        .task_id
        .unwrap();
    let primary = &original.extraction.input;
    let mut view = s
        .sources
        .view(&primary.source, &UseScope::LongTerm)
        .unwrap();
    let text = "请你整理灯塔材料。";
    view.units[0].text = text.into();
    let updated = s
        .sources
        .publish_representation(&primary.source, &primary.source_revision, view, false)
        .unwrap();
    let new = EvidenceRef {
        source: updated.source,
        source_revision: updated.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let changed = s.batch_for(
        new,
        text,
        "",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    );
    let receipt = s.repo.adopt(changed).unwrap();
    assert_eq!(receipt.items[0].effect, AssignmentEffect::Candidate);
    assert_eq!(s.count("tsk_tasks"), 1);
    let candidates = s.repo.candidates(&UseScope::LongTerm).unwrap();
    assert!(candidates.iter().any(|c| {
        c.existing_tasks.contains(&task)
            && c.reasons
                .contains(&"source_revision_changed_goal_requires_review".into())
    }));
}

#[test]
fn committed_tasks_and_origins_survive_a_real_storage_restart() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let original = s.batch(
        "请你核对灯塔预算。",
        "",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    );
    let id = s.repo.adopt(original.clone()).unwrap().items[0]
        .task_id
        .unwrap();
    let revision = s
        .repo
        .task(id, &UseScope::LongTerm)
        .unwrap()
        .task
        .revision
        .clone();
    drop(s);
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    assert_eq!(
        s.repo.task(id, &UseScope::LongTerm).unwrap().task.revision,
        revision
    );
    assert_eq!(s.repo.adopt(original).unwrap().items[0].task_id, Some(id));
    assert_eq!(s.count("tsk_tasks"), 1);
}

#[test]
fn splitting_after_a_later_due_change_requests_review_instead_of_rolling_back_the_change() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let text = "请你明天核对灯塔预算，重点检查合同金额、付款进度与验收资料，记录发现的每一项差异，所有数值保留原始凭证编号。";
    let a = s.audio_source(text, 0);
    let b = s.audio_source(text, 100);
    let first = s
        .repo
        .adopt(s.batch_for(
            a.clone(),
            text,
            "明天",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    s.repo
        .adopt(s.batch_for(
            b.clone(),
            text,
            "明天",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap();
    let merge = s
        .canonical
        .apply(CanonicalOperation {
            operation: RunId::new(),
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            use_scope: scope.clone(),
            action: CanonicalAction::AutoLink {
                probe: DuplicateProbe {
                    operation: JobId::new(),
                    left: a.clone(),
                    right: b.clone(),
                    left_origin: CaptureOrigin::Original,
                    right_origin: CaptureOrigin::Original,
                    use_scope: scope.clone(),
                },
            },
        })
        .unwrap();
    s.repo
        .reconcile_sources(
            TaskReconciliationRequest {
                operation: RunId::new(),
                source_change: merge,
                current_user: s.user,
                use_scope: scope.clone(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            },
            Arc::new(|_| true),
        )
        .unwrap();
    let canonical = s.repo.task(first, &scope).unwrap().task.task_id;
    s.repo
        .adopt(s.change(
            &[canonical],
            "灯塔预算改到下周二交。",
            "下周二",
            ExtractionIntent::ReviseDue,
            true,
        ))
        .unwrap();
    let members = vec![b.source.clone()];
    let confirmation = common::source(
        &s.sources,
        &canonical_detach_confirmation(&a.source, &members),
        13,
        scope.clone(),
    );
    let split = s
        .canonical
        .apply(CanonicalOperation {
            operation: RunId::new(),
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            use_scope: scope.clone(),
            action: CanonicalAction::Detach {
                anchor: a,
                members,
                confirmation,
            },
        })
        .unwrap();
    let receipt = s
        .repo
        .reconcile_sources(
            TaskReconciliationRequest {
                operation: RunId::new(),
                source_change: split,
                current_user: s.user,
                use_scope: scope.clone(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            },
            Arc::new(|_| true),
        )
        .unwrap();
    assert_eq!(receipt.needs_review.len(), 1);
    assert!(receipt.restored.is_empty());
    assert_eq!(
        s.repo
            .task(canonical, &scope)
            .unwrap()
            .task
            .due
            .primary_value(),
        serde_json::json!("2026-11-17")
    );
}

#[test]
#[ignore = "requires frozen actual local Qwen predictions for 240 authored cases; new Rust validation and real SQLCipher adoption, no fresh model or acoustic inference"]
fn recorded_local_predictions_enter_the_real_task_store_for_all_240_cases() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let predictions: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/understanding/extraction-local-full.json")).unwrap(),
    )
    .unwrap();
    let cases: Vec<serde_json::Value> = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/lighthouse/assignments.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(predictions["rows"].as_array().unwrap().len(), 240);
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let mut ids = BTreeMap::from([
        ("user".to_string(), s.user),
        ("wang".into(), s.speaker),
        ("lighthouse".into(), s.project),
    ]);
    for (key, name, kind) in [
        ("wang2", "王主任", EntityKind::Person),
        ("lin", "林工", EntityKind::Person),
        ("zhao", "赵经理", EntityKind::Person),
        ("chen", "陈老师", EntityKind::Person),
        ("greenfield", "青禾", EntityKind::Project),
        ("starbridge", "星桥", EntityKind::Project),
        ("ambiguous", "灯塔", EntityKind::Project),
    ] {
        let id = EntityId::new();
        s.memory
            .create_entity(
                Entity {
                    id,
                    kind,
                    name: name.into(),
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
        ids.insert(key.into(), id);
    }
    let mut rows = vec![];
    for row in predictions["rows"].as_array().unwrap() {
        let case = cases.iter().find(|c| c["id"] == row["id"]).unwrap();
        let text = case["text"].as_str().unwrap();
        let mut source: SourceRecord =
            serde_json::from_value(row["source_record"].clone()).unwrap();
        source.revision.number = 1;
        let saved = s.sources.accept(source, text.as_bytes()).unwrap();
        let unit = DocumentUnit::UserStatement;
        let view = RepresentationView {
            source: saved.source.clone(),
            revision: saved.revision.clone(),
            units: vec![ParsedUnit {
                unit: unit.clone(),
                text: text.into(),
                audio_range: None,
            }],
            gaps: vec![],
            audio_layout: None,
            image_layout: None,
            extensions: vec![],
        };
        let parsed = s
            .sources
            .publish_representation(&saved.source, &saved.revision, view, false)
            .unwrap();
        let primary = EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        };
        let ctx = &case["context"];
        let mut context = ExtractionContext {
            current_user: s.user,
            speaker: ctx["speaker_id"].as_str().map(|id| ids[id]),
            listener: ctx["listener_id"].as_str().map(|id| ids[id]),
            current_project: ctx["current_project"].as_str().map(|id| ids[id]),
            catalog_ids: ids
                .iter()
                .filter(|(key, _)| {
                    key.as_str() != "ambiguous" || ctx["project_candidates"].is_array()
                })
                .map(|(_, id)| *id)
                .collect(),
            context_evidence: vec![s.proof.clone()],
            existing_tasks: vec![],
        };
        if let Some(existing) = ctx["existing_task"].as_object() {
            let description = existing["text"].as_str().unwrap();
            context.existing_tasks.push(ExistingTaskHint {
                task_id: serde_json::from_value(existing["id"].clone()).unwrap(),
                project: existing["project_id"].as_str().map(|id| ids[id]),
                description: description.into(),
                evidence: vec![common::source(
                    &s.sources,
                    description,
                    12,
                    UseScope::LongTerm,
                )],
                manual_due_protected: existing.contains_key("confirmed_due"),
            });
        }
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary: primary.clone(),
            use_scope: UseScope::LongTerm,
            context,
        };
        let catalog = CatalogSnapshot::read(&s.memory, &request.context.catalog_ids).unwrap();
        let current = s
            .sources
            .current(&primary.source, &UseScope::LongTerm)
            .unwrap();
        let raw = serde_json::from_value(row["raw"].clone()).unwrap();
        let proposals = validate_extraction(&request, &current, text, raw, &catalog).unwrap();
        let batch = AssignmentBatch {
            operation: RunId::new(),
            current_user: s.user,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: request.operation_id,
                model_identity: predictions["model_identity"].as_str().unwrap().into(),
                input: primary,
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: UseScope::LongTerm,
            },
        };
        let start = std::time::Instant::now();
        let receipt = s.repo.adopt(batch).unwrap();
        let milliseconds = start.elapsed().as_secs_f64() * 1000.0;
        // Expected labels are consulted only after the actual store command.
        let created = receipt
            .items
            .iter()
            .filter(|r| r.effect == AssignmentEffect::Created)
            .collect::<Vec<_>>();
        let expected = case["expected"]["task_count"].as_u64().unwrap() as usize;
        let mut targets = case["expected"]["target_project_ids"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![case["expected"]["project_id"].clone(); expected]);
        let mut correct = 0;
        for item in &created {
            let task = s
                .repo
                .task(item.task_id.unwrap(), &UseScope::LongTerm)
                .unwrap();
            assert_eq!(task.task.state, TaskState::Pending);
            assert_eq!(task.task.acceptance, Acceptance::Unknown);
            assert!(!task.task.outcome_known);
            if task.task.assignee == Some(s.user)
                && let Some(at) = targets.iter().position(|p| {
                    p.as_str()
                        .is_some_and(|id| task.task.project == Some(ids[id]))
                })
            {
                targets.remove(at);
                correct += 1;
            }
        }
        rows.push(serde_json::json!({"id":case["id"],"created":created.len(),"correct":correct,"expected":expected,"adoption_ms":milliseconds,"receipt":receipt,"group":row["group"]}));
    }
    let expected: usize = rows
        .iter()
        .map(|r| r["expected"].as_u64().unwrap() as usize)
        .sum();
    let created: usize = rows
        .iter()
        .map(|r| r["created"].as_u64().unwrap() as usize)
        .sum();
    let correct: usize = rows
        .iter()
        .map(|r| r["correct"].as_u64().unwrap() as usize)
        .sum();
    let report = serde_json::json!({"rows":rows,"expected_tasks":expected,"created_tasks":created,"correct_tasks":correct,"actual_task_rows":s.count("tsk_tasks"),"actual_candidate_rows":s.count("tsk_candidates"),"model_identity":predictions["model_identity"],"limits":"Recorded actual Qwen predictions on the authored development set, fresh current-validator execution and real SQLCipher task adoption. Given simulated roles, no fresh inference, natural identity or acoustic quality claim. Earlier UND evaluation owns the inference evidence."});
    let output = root.join("artifacts/tasks");
    std::fs::create_dir_all(&output).unwrap();
    std::fs::write(
        output.join("recorded-local-adoption.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (expected, created, correct, s.count("tsk_tasks")),
        (82, 82, 82, 82)
    );
}
