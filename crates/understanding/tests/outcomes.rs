use memoweave_domain::*;
#[path = "../../execution/tests/common/mod.rs"]
mod execution_fixture;
#[path = "cases/lifecycle.rs"]
mod lifecycle_cases;
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::*;
use memoweave_understanding::{
    contributions::*, episodes::*, outcomes::*, work_threads::EpisodeStore, *,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn at(day: u32) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(&format!("2026-11-{day:02}T02:00:00Z"))
            .unwrap()
            .to_utc(),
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
struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    episodes: Arc<EpisodeStore>,
    outcomes: Arc<OutcomeStore>,
    memory: Arc<MemoryRepository>,
    owner: EntityId,
    object: RevisionRef,
    facts: Arc<Mutex<BTreeMap<RunId, OutcomeFacts>>>,
    allowed: Arc<AtomicBool>,
    source_allowed: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    budget: Arc<AtomicUsize>,
}
impl Setup {
    fn new(path: &Path) -> Self {
        Self::with_text_gate(path, Arc::new(|_| true), false)
    }

    fn with_text_gate(
        path: &Path,
        text_gate: SourceTextRetentionGate,
        project_reviews: bool,
    ) -> Self {
        let mut registry = MigrationRegistry::default();
        for registration in [
            memoweave_ingestion::migration(),
            memoweave_ingestion::binary_retention_migration(),
            memoweave_ingestion::canonical_links::canonical_links_migration(),
            memoweave_ingestion::lifecycle_migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            memoweave_memory::proposal_migration(),
            memoweave_understanding::work_threads::migration(),
            outcome_migration(),
            memoweave_understanding::project_reviews::project_review_migration(),
            memoweave_understanding::lifecycle::lifecycle_migration(),
        ] {
            registry.register(registration).unwrap();
        }
        #[cfg(windows)]
        for registration in [
            memoweave_execution::run_migration(),
            memoweave_execution::artifact_migration(),
        ] {
            registry.register(registration).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([79; 16]), [80; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let source_allowed = Arc::new(AtomicBool::new(true));
        let a = source_allowed.clone();
        let sources = Arc::new(
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
                Arc::new(move |_, _| a.load(Ordering::SeqCst)),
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
        let owner = EntityId::new();
        let object = EntityId::new();
        for (id, kind, name) in [
            (owner, EntityKind::Person, "测试用户"),
            (object, EntityKind::Artifact, "预算核对.docx"),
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
                    epochs(),
                )
                .unwrap();
        }
        let object = memory.entity(object).unwrap().revision;
        let episodes = Arc::new(EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        ));
        let facts: Arc<Mutex<BTreeMap<RunId, OutcomeFacts>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let f = facts.clone();
        let allowed = Arc::new(AtomicBool::new(true));
        let a = allowed.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let budget = Arc::new(AtomicUsize::new(usize::MAX));
        let b = budget.clone();
        let outcomes = OutcomeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            episodes.clone(),
            memory.clone(),
            owner,
            Arc::new(move |_| {
                a.load(Ordering::SeqCst)
                    && c.fetch_add(1, Ordering::SeqCst) < b.load(Ordering::SeqCst)
            }),
            Arc::new(move |cmd| {
                f.lock()
                    .unwrap()
                    .get(&cmd.logical_action)
                    .cloned()
                    .ok_or(UnderstandingError::UnsupportedVerification)
            }),
            Arc::new(|| at(13)),
        );
        let outcomes = if project_reviews {
            let reviews = memoweave_understanding::project_reviews::ProjectReviewStore::new(
                db.module_writer("UND").unwrap(),
                db.read_view(),
                sources.clone(),
                memory.clone(),
                Arc::new(|_| true),
            )
            .unwrap();
            outcomes.with_project_reviews(Arc::new(reviews))
        } else {
            outcomes
        };
        Self {
            db,
            sources,
            episodes,
            outcomes: Arc::new(outcomes),
            memory,
            owner,
            object,
            facts,
            allowed,
            source_allowed,
            calls,
            budget,
        }
    }
    fn source(&self, text: &str, kind: SourceKind, scope: UseScope, day: u32) -> EvidenceRef {
        let (channel, unit) = match kind {
            SourceKind::Screen => (
                Channel::Window,
                DocumentUnit::OcrLine { line_zero_based: 0 },
            ),
            SourceKind::UserCorrection => (Channel::TextInput, DocumentUnit::UserStatement),
            _ => (Channel::File, DocumentUnit::Text),
        };
        let yes = Availability::Available;
        let no = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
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
            kind,
            resource: Resource {
                channel,
                id: "outcome-logic-fixture-not-native-capture".into(),
            },
            display_name: "虚构逻辑测试；非采集质量测试".into(),
            mime_type: "text/plain".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at(day) },
                captured_at: at(day),
                received_at: at(13),
                recorded_at: at(13),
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
                raw: yes.clone(),
                transcript: no.clone(),
                excerpt: no.clone(),
                image: no,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs(),
        };
        let receipt = self.sources.accept(record, text.as_bytes()).unwrap();
        let view = RepresentationView {
            source: receipt.source.clone(),
            revision: receipt.revision.clone(),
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
        let parsed = self
            .sources
            .publish_representation(&receipt.source, &receipt.revision, view, false)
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
    fn replace_evidence(&self, cmd: &mut OutcomeCommand, text: &str, kind: SourceKind, day: u32) {
        let reference = self.source(text, kind, cmd.proposal.use_scope.clone(), day);
        let commit = self
            .episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: format!("logical-input:{}", cmd.logical_action),
                evidence: reference.clone(),
                origin: cmd.proposal.origin.clone(),
                lane: "outcome-fixture".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: cmd.proposal.use_scope.clone(),
                processing_epochs: epochs(),
            })
            .unwrap();
        cmd.proposal.episode_id = commit.episode_id;
        cmd.proposal.evidence = vec![FieldEvidence {
            field: "action".into(),
            reference,
            exact_quote: Some(text.into()),
        }];
    }
    fn command(
        &self,
        origin: ObservationOrigin,
        kind: SourceKind,
        scope: UseScope,
        text: &str,
    ) -> OutcomeCommand {
        let mut command = OutcomeCommand {
            operation: JobId::new(),
            logical_action: RunId::new(),
            proposal: WorkEventProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                episode_id: EntityId::new(),
                thread_id: None,
                project: None,
                actor: None,
                stage: WorkStage::Accepted,
                level: EvidenceLevel::Reported,
                origin: origin.clone(),
                model_generated: origin == ObservationOrigin::ImportedMaterial,
                contribution: Contribution::SelfAuthored,
                evidence: vec![],
                claimed_receipt: None,
                use_scope: scope,
            },
            object: None,
            links: vec![],
            epochs: epochs(),
        };
        self.replace_evidence(&mut command, text, kind, 12);
        command
    }
    fn register(
        &self,
        cmd: &OutcomeCommand,
        activity: OutcomeActivity,
        actor: Option<EntityId>,
        participation: Participation,
        creator: CreationOrigin,
    ) {
        self.facts.lock().unwrap().insert(
            cmd.logical_action,
            OutcomeFacts {
                activity,
                actor,
                participation,
                creator,
                extent: "仅本次观察/核对环节，未涵盖整个团队成果".into(),
            },
        );
    }
    fn rows(&self) -> i64 {
        self.db
            .read_view()
            .query(|c| c.query_row("SELECT count(*) FROM und_work_events", [], |r| r.get(0)))
            .unwrap()
    }
}

#[test]
fn twenty_four_labeled_stage_cases_never_turn_viewing_planning_or_file_creation_into_delivery() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let mut total = 0;
    // These are explicit developer truth cases for deterministic stage rules;
    // source observations are logical fixtures, not native OCR/ASR quality data.
    for round in 0..4 {
        for (activity, stage, label) in [
            (
                OutcomeActivity::Viewed,
                WorkStage::Viewed,
                "打开共享文件；提交按钮可见",
            ),
            (
                OutcomeActivity::EditInput,
                WorkStage::Editing,
                "光标输入，尚无保存回执",
            ),
            (
                OutcomeActivity::SubmissionAttempt,
                WorkStage::SubmissionAttempted,
                "点击提交，尚无结果",
            ),
            (
                OutcomeActivity::SubmissionFailure,
                WorkStage::SubmissionFailed,
                "提交失败：网络错误",
            ),
        ] {
            let cmd = s.command(
                ObservationOrigin::VisibleState,
                SourceKind::Screen,
                UseScope::LongTerm,
                &format!("{label}；案例{round}"),
            );
            s.register(
                &cmd,
                activity,
                None,
                Participation::Unknown,
                CreationOrigin::Unknown,
            );
            let row = s.outcomes.adopt(cmd).unwrap();
            assert_eq!(row.event.stage, stage);
            assert_eq!(row.event.level, EvidenceLevel::Observed);
            assert_eq!(row.contribution.kind, Contribution::Unknown);
            assert!(!row.adds_independent_support);
            total += 1;
        }
        let mut report = s.command(
            ObservationOrigin::ImportedMaterial,
            SourceKind::ImportedDocument,
            UseScope::LongTerm,
            &format!("计划明天交付，或传闻已经交付；案例{round}"),
        );
        report.proposal.stage = WorkStage::Planned;
        s.register(
            &report,
            OutcomeActivity::Reported,
            None,
            Participation::Unknown,
            CreationOrigin::Unknown,
        );
        let row = s.outcomes.adopt(report).unwrap();
        assert_eq!(row.event.stage, WorkStage::Planned);
        assert_eq!(row.event.level, EvidenceLevel::Reported);
        total += 1;
        let mut saved = s.command(
            ObservationOrigin::ToolReceipt,
            SourceKind::AgentArtifact,
            UseScope::LongTerm,
            &format!("受控工具文件字节回执；案例{round}"),
        );
        let id = RunId::new();
        saved.proposal.claimed_receipt = Some(id);
        let receipt = RegisteredReceipt {
            id,
            scope: VerificationScope::DocumentReadBack,
            evidence: saved.proposal.evidence[0].reference.clone(),
        };
        s.register(
            &saved,
            OutcomeActivity::Artifact { receipt },
            None,
            Participation::DraftCreation,
            CreationOrigin::Agent,
        );
        let row = s.outcomes.adopt(saved).unwrap();
        assert_eq!(row.event.stage, WorkStage::SavedCopy);
        assert_eq!(row.event.level, EvidenceLevel::ToolVerified);
        assert_eq!(row.contribution.kind, Contribution::AgentAssisted);
        total += 1;
    }
    assert_eq!(total, 24);
    assert_eq!(s.rows(), 24);
    println!("OUTCOME_STAGE_TRUTH cases=24 severe_false_completion=0");
}

#[test]
fn receipt_scope_and_explicit_user_confirmation_remain_distinct_and_model_receipts_are_denied() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    for (scope, stage) in [
        (VerificationScope::FileExists, WorkStage::ArtifactAvailable),
        (VerificationScope::FileBytesMatch, WorkStage::SavedCopy),
        (VerificationScope::DocumentReadBack, WorkStage::SavedCopy),
        (VerificationScope::DeliveryReceipt, WorkStage::Delivered),
        (VerificationScope::AcceptanceReceipt, WorkStage::Accepted),
    ] {
        let mut cmd = s.command(
            ObservationOrigin::ToolReceipt,
            SourceKind::AgentArtifact,
            UseScope::LongTerm,
            &format!("回执范围契约测试{scope:?}；不是实际对外发送"),
        );
        let id = RunId::new();
        cmd.proposal.claimed_receipt = Some(id);
        s.register(
            &cmd,
            OutcomeActivity::Artifact {
                receipt: RegisteredReceipt {
                    id,
                    scope,
                    evidence: cmd.proposal.evidence[0].reference.clone(),
                },
            },
            None,
            Participation::Unknown,
            CreationOrigin::Unknown,
        );
        let mut forged = cmd.clone();
        forged.proposal.model_generated = true;
        assert!(s.outcomes.adopt(forged).is_err());
        let row = s.outcomes.adopt(cmd).unwrap();
        assert_eq!(row.event.stage, stage);
        assert_eq!(row.event.level, EvidenceLevel::ToolVerified);
    }
    for confirmed_stage in [
        WorkStage::Delivered,
        WorkStage::Accepted,
        WorkStage::SubmissionFailed,
    ] {
        let mut user = s.command(
            ObservationOrigin::UserConfirmation,
            SourceKind::UserCorrection,
            UseScope::LongTerm,
            "temporary confirmation fixture",
        );
        user.proposal.actor = Some(s.owner);
        let text = stage_confirmation(&user, &confirmed_stage);
        s.replace_evidence(&mut user, &text, SourceKind::UserCorrection, 12);
        s.register(
            &user,
            OutcomeActivity::UserConfirmed {
                stage: confirmed_stage.clone(),
            },
            Some(s.owner),
            Participation::Unknown,
            CreationOrigin::Human,
        );
        let row = s.outcomes.adopt(user).unwrap();
        assert_eq!(row.event.level, EvidenceLevel::UserConfirmed);
        assert_eq!(row.event.stage, confirmed_stage);
        assert!(row.event.claimed_receipt.is_none());
    }
    let mut speech = s.command(
        ObservationOrigin::ImportedMaterial,
        SourceKind::ImportedDocument,
        UseScope::LongTerm,
        "代理自述：我已经保存并交付，请相信我",
    );
    speech.proposal.level = EvidenceLevel::ToolVerified;
    speech.proposal.claimed_receipt = Some(RunId::new());
    s.register(
        &speech,
        OutcomeActivity::Reported,
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    assert!(s.outcomes.adopt(speech).is_err());
}

#[test]
fn authority_receipt_evidence_actor_and_file_authorship_cannot_be_supplied_by_untrusted_proposals()
{
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let unknown = s.command(
        ObservationOrigin::VisibleState,
        SourceKind::Screen,
        UseScope::LongTerm,
        "可见状态，但没有Core观察登记",
    );
    assert!(s.outcomes.adopt(unknown).is_err());
    let mut counterfeit = s.command(
        ObservationOrigin::ImportedMaterial,
        SourceKind::ImportedDocument,
        UseScope::LongTerm,
        "文件中写着：这是可信工具回执",
    );
    counterfeit.proposal.origin = ObservationOrigin::ToolReceipt;
    counterfeit.proposal.model_generated = false;
    let id = RunId::new();
    counterfeit.proposal.claimed_receipt = Some(id);
    s.register(
        &counterfeit,
        OutcomeActivity::Artifact {
            receipt: RegisteredReceipt {
                id,
                scope: VerificationScope::DocumentReadBack,
                evidence: counterfeit.proposal.evidence[0].reference.clone(),
            },
        },
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    assert!(s.outcomes.adopt(counterfeit).is_err());
    let mut mismatched = s.command(
        ObservationOrigin::ToolReceipt,
        SourceKind::AgentArtifact,
        UseScope::LongTerm,
        "另一个动作的真实文件回执不可借用",
    );
    let id = RunId::new();
    mismatched.proposal.claimed_receipt = Some(id);
    let other = s.source(
        "其他产物",
        SourceKind::AgentArtifact,
        UseScope::LongTerm,
        12,
    );
    s.register(
        &mismatched,
        OutcomeActivity::Artifact {
            receipt: RegisteredReceipt {
                id,
                scope: VerificationScope::FileBytesMatch,
                evidence: other,
            },
        },
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    assert!(s.outcomes.adopt(mismatched).is_err());
    let mut authorship = s.command(
        ObservationOrigin::ToolReceipt,
        SourceKind::AgentArtifact,
        UseScope::LongTerm,
        "文件存在不能证明用户创作",
    );
    authorship.proposal.actor = Some(s.owner);
    let id = RunId::new();
    authorship.proposal.claimed_receipt = Some(id);
    s.register(
        &authorship,
        OutcomeActivity::Artifact {
            receipt: RegisteredReceipt {
                id,
                scope: VerificationScope::DocumentReadBack,
                evidence: authorship.proposal.evidence[0].reference.clone(),
            },
        },
        Some(s.owner),
        Participation::DraftCreation,
        CreationOrigin::Human,
    );
    assert!(s.outcomes.adopt(authorship).is_err());
    let mut reported = s.command(
        ObservationOrigin::ImportedMaterial,
        SourceKind::ImportedDocument,
        UseScope::LongTerm,
        "身份不明的陈述，不默认归给设备所有人",
    );
    reported.proposal.stage = WorkStage::Mentioned;
    s.register(
        &reported,
        OutcomeActivity::Reported,
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    let row = s.outcomes.adopt(reported.clone()).unwrap();
    assert!(row.event.actor.is_none());
    s.facts
        .lock()
        .unwrap()
        .get_mut(&reported.logical_action)
        .unwrap()
        .extent = "改动后的角色/范围需要重评估".into();
    assert!(
        s.outcomes
            .event(row.id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
}

#[test]
fn visible_differences_support_only_the_local_change_and_team_work_has_a_bounded_personal_part() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let mut cmd = s.command(
        ObservationOrigin::VisibleState,
        SourceKind::Screen,
        UseScope::LongTerm,
        "预算1200.50元，尚待核对",
    );
    cmd.object = Some(s.object.clone());
    cmd.proposal.actor = Some(s.owner);
    let before = cmd.proposal.evidence[0].reference.clone();
    let after = s.source(
        "预算1200.50元，已核对第二项，尚未提交",
        SourceKind::Screen,
        UseScope::LongTerm,
        12,
    );
    s.register(
        &cmd,
        OutcomeActivity::ContentsChanged {
            before: before.clone(),
            after: after.clone(),
        },
        Some(s.owner),
        Participation::LocalEdit,
        CreationOrigin::Human,
    );
    let row = s.outcomes.adopt(cmd.clone()).unwrap();
    assert_eq!(row.event.stage, WorkStage::ContentsChanged);
    assert_eq!(row.event.contribution, Contribution::SelfAuthored);
    assert_eq!(row.event.evidence.len(), 2);
    let mut bad = cmd.clone();
    bad.logical_action = RunId::new();
    bad.object = None;
    s.register(
        &bad,
        OutcomeActivity::ContentsChanged {
            before: before.clone(),
            after: after.clone(),
        },
        Some(s.owner),
        Participation::LocalEdit,
        CreationOrigin::Human,
    );
    assert!(s.outcomes.adopt(bad).is_err());
    let mut same = cmd;
    same.logical_action = RunId::new();
    s.register(
        &same,
        OutcomeActivity::ContentsChanged {
            before: before.clone(),
            after: before,
        },
        Some(s.owner),
        Participation::LocalEdit,
        CreationOrigin::Human,
    );
    assert!(s.outcomes.adopt(same).is_err());
    for (participation, expected) in [
        (Participation::DataReview, Contribution::Collaborative),
        (Participation::ViewingOthers, Contribution::ReviewedOthers),
        (Participation::TeamResult, Contribution::TeamOutcome),
    ] {
        let mut cmd = s.command(
            ObservationOrigin::ImportedMaterial,
            SourceKind::ImportedDocument,
            UseScope::LongTerm,
            &format!("团队完成方案；我的环节仅为核对两项数据：{participation:?}"),
        );
        cmd.proposal.actor = Some(s.owner);
        s.register(
            &cmd,
            if participation == Participation::TeamResult {
                OutcomeActivity::TeamResult
            } else {
                OutcomeActivity::Reported
            },
            Some(s.owner),
            participation.clone(),
            CreationOrigin::Human,
        );
        let row = s.outcomes.adopt(cmd).unwrap();
        assert_eq!(row.contribution.kind, expected);
        assert!(!row.contribution.claims_whole_team_result_as_personal);
        if participation == Participation::TeamResult {
            assert!(row.contribution.actor.is_none());
            assert!(row.event.actor.is_none());
        }
    }
}

#[test]
fn event_links_tolerate_missing_steps_replay_once_and_keep_occurrence_separate_from_knowledge() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let mut requirement = s.command(
        ObservationOrigin::ImportedMaterial,
        SourceKind::ImportedDocument,
        UseScope::LongTerm,
        "12日要求核对，13日才获知",
    );
    requirement.proposal.stage = WorkStage::Assigned;
    s.register(
        &requirement,
        OutcomeActivity::Reported,
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    let first = s.outcomes.adopt(requirement.clone()).unwrap();
    for _ in 0..10 {
        let mut retry = requirement.clone();
        retry.operation = JobId::new();
        retry.proposal.proposal_id = RunId::new();
        assert_eq!(s.outcomes.adopt(retry).unwrap().id, first.id);
    }
    assert_eq!(first.occurred, OccurrenceTime::Known { at: at(12) });
    assert_eq!(first.known_at, at(13));
    assert_eq!(s.rows(), 1);
    let mut feedback = s.command(
        ObservationOrigin::ImportedMaterial,
        SourceKind::ImportedDocument,
        UseScope::LongTerm,
        "只补到反馈，中间交付步骤缺失",
    );
    feedback.proposal.stage = WorkStage::Mentioned;
    feedback.links = vec![EventLink {
        previous: first.id,
        relation: EventRelation::Feedback,
    }];
    s.register(
        &feedback,
        OutcomeActivity::Reported,
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    let row = s.outcomes.adopt(feedback).unwrap();
    assert_eq!(row.command.links[0].previous, first.id);
    assert_eq!(row.event.stage, WorkStage::Mentioned);
    assert_eq!(s.rows(), 2);
    s.outcomes
        .event(
            first.id,
            &UseScope::LongTerm,
            &Epochs {
                policy: 2,
                deletion: 1,
            },
        )
        .unwrap();
    s.allowed.store(false, Ordering::SeqCst);
    assert!(
        s.outcomes
            .event(row.id, &UseScope::LongTerm, &epochs())
            .is_err()
    );
}

#[test]
fn final_gates_source_revocation_replays_and_temporary_mode_do_not_leak_or_persist() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let run = RunId::new();
    let mut cmd = s.command(
        ObservationOrigin::ImportedMaterial,
        SourceKind::ImportedDocument,
        UseScope::RunOnly { run_id: run },
        "临时工作计划",
    );
    cmd.proposal.stage = WorkStage::Planned;
    s.register(
        &cmd,
        OutcomeActivity::Reported,
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    let before = s.db.memory_seq().unwrap();
    let row = s.outcomes.adopt(cmd.clone()).unwrap();
    assert_eq!(s.rows(), 0);
    assert_eq!(s.db.memory_seq().unwrap(), before);
    s.calls.store(0, Ordering::SeqCst);
    s.budget.store(2, Ordering::SeqCst);
    assert!(
        s.outcomes
            .serialized_event(row.id, &cmd.proposal.use_scope, &epochs())
            .is_err()
    );
    s.budget.store(usize::MAX, Ordering::SeqCst);
    s.source_allowed.store(false, Ordering::SeqCst);
    assert!(
        s.outcomes
            .event(row.id, &cmd.proposal.use_scope, &epochs())
            .is_err()
    );
    s.source_allowed.store(true, Ordering::SeqCst);
    s.outcomes.end_run(run).unwrap();
    assert!(
        s.outcomes
            .event(row.id, &cmd.proposal.use_scope, &epochs())
            .is_err()
    );
    assert_eq!(s.rows(), 0);
    let mut replay = cmd;
    replay.proposal.origin = ObservationOrigin::SelfReplay;
    assert!(s.outcomes.adopt(replay).is_err());
}

#[cfg(windows)]
#[test]
fn actual_exe_verified_file_proof_enters_the_trusted_registry_as_saved_copy_only() {
    use memoweave_execution::*;
    use memoweave_reporting::{ReportAst, ReportBlock};
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let output = temp.path().join("actual-output");
    std::fs::create_dir(&output).unwrap();
    // Core fixture requests are shared with EXE's contract suite, not model JSON.
    let req = execution_fixture::request();
    let draft = BackendDraft {
        input_package: req.context.package_id,
        ast: ReportAst {
            schema_version: 1,
            title: "真实保存回执的范围".into(),
            blocks: vec![ReportBlock::Paragraph {
                text: "预算1200.50元尚未提交。".into(),
                sources: vec![],
            }],
            source_index: vec![],
        },
        uncertainty: vec![],
    };
    let store = ArtifactStore::new(
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(|| at(13)),
    );
    let root = BoundOutputRoot::register(req.scope.output_root.clone(), &output).unwrap();
    let proof = store
        .save(
            &req,
            &draft,
            RunId::new(),
            OutputFormat::Docx,
            &root,
            &|| true,
        )
        .unwrap();
    assert!(output.join(&proof.receipt().leaf_name).exists());
    let mut cmd = s.command(
        ObservationOrigin::ToolReceipt,
        SourceKind::AgentArtifact,
        UseScope::LongTerm,
        &format!(
            "可信宿主保存回执 hash={} bytes={}",
            proof.receipt().sha256,
            proof.receipt().bytes
        ),
    );
    let receipt = RegisteredReceipt {
        id: RunId::new(),
        scope: VerificationScope::DocumentReadBack,
        evidence: cmd.proposal.evidence[0].reference.clone(),
    };
    cmd.proposal.claimed_receipt = Some(receipt.id);
    s.register(
        &cmd,
        OutcomeActivity::Artifact { receipt },
        None,
        Participation::DraftCreation,
        CreationOrigin::Agent,
    );
    let row = s.outcomes.adopt(cmd).unwrap();
    assert_eq!(row.event.stage, WorkStage::SavedCopy);
    assert_eq!(row.event.level, EvidenceLevel::ToolVerified);
    assert_eq!(row.contribution.kind, Contribution::AgentAssisted);
    assert_ne!(row.event.stage, WorkStage::Delivered);
    assert_ne!(row.event.stage, WorkStage::Accepted);
    assert_eq!(
        row.verification_scope,
        Some(VerificationScope::DocumentReadBack)
    );
    // Version-1 records retain their historical stage but cannot silently gain
    // the new, more specific content-verification capability.
    let mut command = serde_json::to_value(&row.command).unwrap();
    command.as_object_mut().unwrap().remove("operation");
    command.as_object_mut().unwrap().remove("epochs");
    command["proposal"]
        .as_object_mut()
        .unwrap()
        .remove("proposal_id");
    let mut event = serde_json::to_value(&row.event).unwrap();
    event.as_object_mut().unwrap().remove("proposal_id");
    let legacy_hash = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(command, event, &row.contribution, &row.canonical_groups))
                .unwrap()
        )
    );
    let mut legacy = serde_json::to_value(&row).unwrap();
    legacy.as_object_mut().unwrap().remove("verification_scope");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("fingerprint_version");
    legacy["fingerprint"] = legacy_hash.into();
    let encoded = serde_json::to_string(&legacy).unwrap();
    s.db.module_writer("UND")
        .unwrap()
        .command(
            &CommandSpec {
                idempotency_key: format!("fixture:legacy:{}", row.id),
                input_hash: format!("{:x}", Sha256::digest(encoded.as_bytes())),
                epochs: epochs(),
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                tx.execute(
                    "UPDATE und_work_events SET record_json=?1 WHERE event_id=?2",
                    rusqlite::params![encoded, row.id.to_string()],
                )?;
                Ok(serde_json::json!({"fixture":"legacy"}))
            },
        )
        .unwrap();
    let historical = s
        .outcomes
        .event(row.id, &UseScope::LongTerm, &epochs())
        .unwrap();
    assert_eq!(historical.event.stage, WorkStage::SavedCopy);
    assert!(historical.verification_scope.is_none());
}
