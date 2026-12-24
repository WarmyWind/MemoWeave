//! Authored business truth replay through real ING/UND/RET/SQLCipher providers.
#[cfg(windows)]
#[path = "../../execution/tests/common/mod.rs"]
mod output_fixture;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_reporting::{claim_verifier::*, *};
use memoweave_retrieval::{ContextGap, period_scan::PeriodScanner};
use memoweave_storage::*;
use memoweave_understanding::{
    contributions::*, episodes::*, outcomes::*, work_threads::EpisodeStore, *,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};
fn at(s: &str) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(s).unwrap().to_utc(),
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
    memory: Arc<MemoryRepository>,
    episodes: Arc<EpisodeStore>,
    outcomes: Arc<OutcomeStore>,
    clock: Arc<Mutex<TimeMark>>,
    retention_clock: Arc<AtomicI64>,
    facts: Arc<Mutex<BTreeMap<RunId, OutcomeFacts>>>,
    allowed: Arc<AtomicBool>,
    owner: EntityId,
}
impl Setup {
    fn new(path: &std::path::Path) -> Self {
        Self::with_text_gate(path, Arc::new(|_| true))
    }
    fn with_text_gate(path: &std::path::Path, text_gate: SourceTextRetentionGate) -> Self {
        let mut registry = MigrationRegistry::default();
        for m in [
            memoweave_ingestion::migration(),
            binary_retention_migration(),
            memoweave_ingestion::canonical_links::canonical_links_migration(),
            memoweave_ingestion::lifecycle_migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            proposal_migration(),
            memoweave_understanding::work_threads::migration(),
            outcome_migration(),
            memoweave_understanding::project_reviews::project_review_migration(),
            report_migration(),
            report_lifecycle_migration(),
            report_reassessment_migration(),
            memoweave_execution::run_migration(),
            memoweave_execution::artifact_migration(),
        ] {
            registry.register(m).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([87; 16]), [88; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let a = allowed.clone();
        let retention_clock = Arc::new(AtomicI64::new(100));
        let rc = retention_clock.clone();
        let sources = Arc::new(
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
                Arc::new(move |_, _| a.load(Ordering::SeqCst)),
            )
            .with_text_retention_gate(text_gate)
            .with_binary_retention(Arc::new(move || rc.load(Ordering::SeqCst)))
            .unwrap(),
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
        memory
            .create_entity(
                Entity {
                    id: owner,
                    kind: EntityKind::Person,
                    name: "虚构用户".into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                epochs(),
            )
            .unwrap();
        let episodes = Arc::new(EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        ));
        let facts = Arc::new(Mutex::new(BTreeMap::<RunId, OutcomeFacts>::new()));
        let f = facts.clone();
        let clock = Arc::new(Mutex::new(at("2026-11-13T00:00:00Z")));
        let c = clock.clone();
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
                Arc::new(move |cmd| {
                    f.lock()
                        .unwrap()
                        .get(&cmd.logical_action)
                        .cloned()
                        .ok_or(UnderstandingError::Unavailable)
                }),
                Arc::new(move || c.lock().unwrap().clone()),
            )
            .with_project_reviews(reviews),
        );
        Self {
            db,
            sources,
            memory,
            episodes,
            outcomes,
            clock,
            retention_clock,
            facts,
            allowed,
            owner,
        }
    }
    fn entity(&self, kind: EntityKind, name: &str) -> RevisionRef {
        let id = EntityId::new();
        self.memory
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
        self.memory.entity(id).unwrap().revision
    }
    fn source(
        &self,
        text: &str,
        occurred: OccurrenceTime,
        kind: SourceKind,
        scope: UseScope,
    ) -> EvidenceRef {
        let audio = matches!(kind, SourceKind::ImportedAudio | SourceKind::Microphone);
        let no = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        };
        let now = self.clock.lock().unwrap().clone();
        let saved = self
            .sources
            .accept(
                SourceRecord {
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
                    resource: Resource {
                        channel: if kind == SourceKind::ImportedAudio {
                            Channel::ImportedAudio
                        } else if kind == SourceKind::UserCorrection {
                            Channel::TextInput
                        } else {
                            Channel::File
                        },
                        id: "authored-report-truth-not-native-work".into(),
                    },
                    kind: kind.clone(),
                    display_name: "明确编写的报告规则真值".into(),
                    mime_type: "text/plain".into(),
                    content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
                    content_bytes: text.len() as u64,
                    time: TemporalContext {
                        occurred,
                        captured_at: now.clone(),
                        received_at: now.clone(),
                        recorded_at: now,
                        valid: None,
                        monotonic: None,
                    },
                    provenance: None,
                    purpose: if matches!(scope, UseScope::RunOnly { .. }) {
                        ImportPurpose::ThisRun
                    } else {
                        ImportPurpose::Background
                    },
                    use_scope: scope,
                    availability: SourceAvailability {
                        raw: Availability::Available,
                        transcript: no.clone(),
                        excerpt: no.clone(),
                        image: no,
                    },
                    processing: ProcessingState::Received,
                    lifecycle: SourceLifecycle::Active,
                    epochs: epochs(),
                },
                text.as_bytes(),
            )
            .unwrap();
        let unit = if audio {
            DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            }
        } else if kind == SourceKind::UserCorrection {
            DocumentUnit::UserStatement
        } else {
            DocumentUnit::Text
        };
        let parsed = self
            .sources
            .publish_representation(
                &saved.source,
                &saved.revision,
                RepresentationView {
                    source: saved.source.clone(),
                    revision: saved.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: unit.clone(),
                        text: text.into(),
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
    #[allow(clippy::too_many_arguments)]
    fn adopt(
        &self,
        reference: EvidenceRef,
        project: Option<EntityId>,
        object: Option<RevisionRef>,
        scope: UseScope,
        stage: WorkStage,
        contribution: &str,
        receipt_scope: Option<VerificationScope>,
    ) -> WorkEventRecord {
        let logical_action = RunId::new();
        let resolved = self.sources.resolve(&reference, &scope).unwrap();
        let origin = if receipt_scope.is_some() {
            ObservationOrigin::ToolReceipt
        } else if matches!(
            resolved.source_kind,
            SourceKind::ImportedAudio | SourceKind::Microphone
        ) {
            ObservationOrigin::Utterance
        } else {
            ObservationOrigin::ImportedMaterial
        };
        let episode = self
            .episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: logical_action.to_string(),
                evidence: reference.clone(),
                origin: origin.clone(),
                lane: logical_action.to_string(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: scope.clone(),
                processing_epochs: epochs(),
            })
            .unwrap();
        let receipt = receipt_scope.map(|s| RegisteredReceipt {
            id: RunId::new(),
            scope: s,
            evidence: reference.clone(),
        });
        let actor = if contribution == "self" {
            Some(self.owner)
        } else {
            None
        };
        self.facts.lock().unwrap().insert(
            logical_action,
            OutcomeFacts {
                activity: if let Some(r) = &receipt {
                    OutcomeActivity::Artifact { receipt: r.clone() }
                } else if contribution == "team" {
                    OutcomeActivity::TeamResult
                } else {
                    OutcomeActivity::Reported
                },
                actor,
                participation: if contribution == "team" {
                    Participation::TeamResult
                } else if receipt.is_some() && contribution == "self" {
                    Participation::DraftCreation
                } else {
                    Participation::Unknown
                },
                creator: if receipt.is_some() && contribution == "self" {
                    CreationOrigin::Agent
                } else {
                    CreationOrigin::Unknown
                },
                extent: "仅本次记录对应环节；非整个团队工作".into(),
            },
        );
        self.outcomes
            .adopt(OutcomeCommand {
                operation: JobId::new(),
                logical_action,
                proposal: WorkEventProposal {
                    schema_version: 1,
                    proposal_id: RunId::new(),
                    episode_id: episode.episode_id,
                    thread_id: None,
                    project,
                    actor,
                    stage,
                    level: EvidenceLevel::Reported,
                    origin,
                    model_generated: receipt.is_none(),
                    contribution: Contribution::Unknown,
                    evidence: vec![FieldEvidence {
                        field: "record".into(),
                        reference,
                        exact_quote: resolved.exact_text,
                    }],
                    claimed_receipt: receipt.map(|r| r.id),
                    use_scope: scope,
                },
                object,
                links: vec![],
                epochs: epochs(),
            })
            .unwrap()
    }
    fn engine(&self) -> ReportEngine {
        let a = self.allowed.clone();
        let b = a.clone();
        let reader = self.db.read_view();
        let scanner = Arc::new(PeriodScanner::new(
            self.outcomes.clone(),
            self.memory.clone(),
            Arc::new(move |_| a.load(Ordering::SeqCst)),
            Arc::new(move || {
                reader
                    .query(|c| {
                        c.query_row(
                            "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
                            [],
                            |r| r.get::<_, i64>(0),
                        )
                    })
                    .unwrap() as u64
            }),
        ));
        ReportEngine::new(
            scanner,
            self.outcomes.clone(),
            self.sources.clone(),
            Arc::new(move |_| b.load(Ordering::SeqCst)),
        )
    }
    fn request(&self) -> SheetRequest {
        SheetRequest {
            spec: ReportSpec {
                schema_version: 1,
                report_id: RunId::new(),
                question_id: RunId::new(),
                project: None,
                period: TimeRange {
                    start: at("2026-09-30T16:00:00Z"),
                    end: at("2026-10-31T16:00:00Z"),
                },
                timezone: "Asia/Shanghai".into(),
                business_as_of: at("2026-10-31T16:00:00Z"),
                knowledge_as_of: at("2026-11-13T00:00:00Z"),
                audience: None,
                instruction: "按工作线整理期间事实，保留计划、初稿和贡献边界".into(),
            },
            use_scope: UseScope::LongTerm,
            epochs: epochs(),
            capture_gaps: vec![ContextGap {
                code: "fixture_partial_coverage".into(),
                description: "仿真记录不证明整日覆盖".into(),
                relevant_sources: vec![],
                competing_objects: vec![],
            }],
        }
    }
}
#[path = "cases/reassessment.rs"]
mod reassessment;
fn report_repository(s: &Setup) -> ReportRepository {
    let allowed = s.allowed.clone();
    ReportRepository::new(
        s.db.module_writer("RPT").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        Arc::new(move |_, _, _| allowed.load(Ordering::SeqCst)),
    )
    .unwrap()
}

#[test]
fn project_correction_changes_new_report_enumeration_without_rewriting_an_explicit_past_knowledge_cut()
 {
    use memoweave_understanding::project_reviews::*;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let project = s.entity(EntityKind::Project, "纠正前的报告项目").entity_id;
    let scope = UseScope::LongTerm;
    let source = s.source(
        "计划核对期间预算，尚未完成",
        OccurrenceTime::Known {
            at: at("2026-10-15T02:00:00Z"),
        },
        SourceKind::ImportedDocument,
        scope.clone(),
    );
    let event = s.adopt(
        source,
        Some(project),
        None,
        scope.clone(),
        WorkStage::Planned,
        "unknown",
        None,
    );
    let engine = s.engine();
    let mut request = s.request();
    request.spec.project = Some(project);
    let old = engine.enumerate(request.clone()).unwrap();
    assert_eq!(old.facts().len(), 1);
    let reviewed_at = at("2026-11-14T02:00:00Z");
    *s.clock.lock().unwrap() = reviewed_at.clone();
    let intent = ProjectReviewIntent {
        operation: RunId::new(),
        event: event.id,
        expected_fingerprint: event.fingerprint.clone(),
        expected_review: None,
        project: None,
        use_scope: scope.clone(),
        epochs: epochs(),
        known_at: reviewed_at.clone(),
    };
    let proof = s.source(
        &project_review_confirmation(&intent),
        OccurrenceTime::Known {
            at: reviewed_at.clone(),
        },
        SourceKind::UserCorrection,
        scope,
    );
    s.outcomes
        .correct_project(
            ProjectReviewCommand {
                intent,
                confirmation: proof,
            },
            &|| true,
        )
        .unwrap();
    engine.check(&old).unwrap();
    assert_eq!(engine.enumerate(request.clone()).unwrap().facts().len(), 1);
    request.spec.knowledge_as_of = reviewed_at;
    assert_eq!(engine.enumerate(request).unwrap().facts().len(), 0);
    println!(
        "PROJECT_REPORT actual_report_engine=true earlier_cut_retains_one=true current_project_cut_zero=true prior_basis_not_silently_rewritten=true"
    );
}
fn report_context(id: EntityId, scope: UseScope, generation: u64) -> ReportWriteContext {
    ReportWriteContext {
        operation: JobId::new(),
        id,
        use_scope: scope,
        epochs: epochs(),
        expected_generation: generation,
    }
}
fn authored_report_input(s: &Setup, scope: UseScope, text: &str) -> EvidenceRef {
    let source = s.source(
        text,
        OccurrenceTime::Known {
            at: at("2026-10-15T02:00:00Z"),
        },
        SourceKind::ImportedDocument,
        scope.clone(),
    );
    s.adopt(
        source.clone(),
        None,
        None,
        scope,
        WorkStage::Planned,
        "unknown",
        None,
    );
    source
}
#[test]
fn month_reader_separates_late_prior_events_and_only_linked_after_period_progress() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let related = s.entity(EntityKind::Artifact, "本期核对的报表");
    let unrelated = s.entity(EntityKind::Artifact, "下月的其他报表");
    let add = |quote: &str, occurred: &str, known: &str, object: &RevisionRef| {
        *s.clock.lock().unwrap() = at(known);
        let evidence = s.source(
            quote,
            OccurrenceTime::Known { at: at(occurred) },
            SourceKind::ImportedDocument,
            UseScope::LongTerm,
        );
        s.adopt(
            evidence,
            None,
            Some(object.clone()),
            UseScope::LongTerm,
            WorkStage::Planned,
            "unknown",
            None,
        )
    };
    let october = add(
        "10 月底稿曾记录 1200 元",
        "2026-10-20T04:00:00Z",
        "2026-10-20T07:00:00Z",
        &related,
    );
    let late = add(
        "迟到的 10 月补记 1250 元",
        "2026-10-24T03:00:00Z",
        "2026-11-02T05:00:00Z",
        &related,
    );
    let progress = add(
        "11 月同一报表进展 1280 元",
        "2026-11-05T02:00:00Z",
        "2026-11-05T05:00:00Z",
        &related,
    );
    let other = add(
        "11 月不相关报表 10000 元",
        "2026-11-06T02:00:00Z",
        "2026-11-06T05:00:00Z",
        &unrelated,
    );
    let future = add(
        "统计截点后才可知 1300 元",
        "2026-11-07T02:00:00Z",
        "2026-11-15T05:00:00Z",
        &related,
    );
    let mut request = s.request();
    request.spec.business_as_of = request.spec.knowledge_as_of.clone();
    let engine = s.engine();
    let sheet = engine.enumerate(request).unwrap();
    assert_eq!(sheet.candidate_count(), 2);
    assert_eq!(
        sheet
            .facts()
            .iter()
            .filter(|fact| fact.after_period)
            .map(|fact| fact.event_id)
            .collect::<Vec<_>>(),
        [progress.id]
    );
    assert!(
        sheet
            .facts()
            .iter()
            .any(|fact| fact.event_id == late.id && fact.late_recorded && !fact.after_period)
    );
    assert!(
        !sheet
            .facts()
            .iter()
            .any(|fact| [other.id, future.id].contains(&fact.event_id))
    );
    let repository = report_repository(&s);
    let id = EntityId::new();
    let report = repository
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
    let basis = report.body_basis();
    assert_eq!(basis.coverage.as_ref().unwrap().candidate_count, 2);
    assert_eq!(
        basis.generated.calculations[0]
            .operands
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        [october.id, late.id].into()
    );
    let markdown = String::from_utf8(
        render_version(report.current(), ReportOutputFormat::Markdown)
            .unwrap()
            .bytes,
    )
    .unwrap();
    let (inside, after) = markdown.split_once("期外相关进展").unwrap();
    assert!(
        inside.contains("1250 元") && inside.contains("期后补录") && !inside.contains("1280 元")
    );
    assert!(after.contains("1280 元") && !after.contains("10000 元") && !after.contains("1300 元"));
    let page = repository.long_term_page(&epochs(), None, 1).unwrap();
    assert_eq!(page.reports.len(), 1);
    assert_eq!(page.reports[0].id, id);
    assert_eq!(
        page.reports[0].period.as_ref().unwrap().end.utc,
        sheet.spec().period.end.utc
    );
    assert!(page.next.is_none());
    assert!(
        repository
            .long_term_page(&epochs(), Some(id), 1)
            .unwrap()
            .reports
            .is_empty()
    );
    s.allowed.store(false, Ordering::SeqCst);
    assert!(
        repository
            .long_term_page(&epochs(), None, 1)
            .unwrap()
            .reports
            .is_empty()
    );
    assert!(repository.load(id, &UseScope::LongTerm, &epochs()).is_err());
    println!(
        "RPT_READER in_period=2 late_recorded=1 linked_after_period=1 unrelated_excluded=1 knowledge_cutoff_excluded=1 accessible_list=1 revoked_list=0"
    );
}
#[test]
fn edited_amount_loses_verification_new_basis_never_overwrites_and_restart_keeps_same_body() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let _source = authored_report_input(
        &s,
        UseScope::LongTerm,
        "明确编写：计划核对1200.00元，尚未完成。",
    );
    let tool = s.source(
        "明确编写的工具回执真值：本机副本金额1200.00元，字节已核对；不证明业务交付。",
        OccurrenceTime::Known {
            at: at("2026-10-16T02:00:00Z"),
        },
        SourceKind::AgentArtifact,
        UseScope::LongTerm,
    );
    s.adopt(
        tool,
        None,
        None,
        UseScope::LongTerm,
        WorkStage::SavedCopy,
        "self",
        Some(VerificationScope::FileBytesMatch),
    );
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    assert!(
        sheet
            .facts()
            .iter()
            .any(|f| f.level == EvidenceLevel::ToolVerified)
    );
    let repo = report_repository(&s);
    let id = EntityId::new();
    let created = repo
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
    assert_eq!(
        created.current().check_state,
        ReportCheckState::VerifiedFromBasis
    );
    let mut ast = created.current().ast.clone();
    ast.blocks = vec![ReportBlock::Paragraph {
        text: "用户手工改为2400.00元，待核对".into(),
        sources: vec![],
    }];
    let proof_text = created
        .edit_confirmation(&created.current().revision, &ast)
        .unwrap();
    let witness = s.source(
        &proof_text,
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        },
        SourceKind::UserCorrection,
        UseScope::LongTerm,
    );
    let ctx = report_context(id, UseScope::LongTerm, created.storage_generation());
    let edited = repo
        .edit(
            &ctx,
            ast.clone(),
            witness.clone(),
            at("2026-11-13T02:01:00Z"),
        )
        .unwrap();
    assert_eq!(edited.current().check_state, ReportCheckState::NeedsRecheck);
    assert!(edited.current().edited_by_user);
    let markdown = render_version(edited.current(), ReportOutputFormat::Markdown).unwrap();
    let markdown = std::str::from_utf8(&markdown.bytes).unwrap();
    assert!(markdown.starts_with("# 待重核｜") && markdown.contains(r"2400\.00"));
    let word = render_version(edited.current(), ReportOutputFormat::Docx).unwrap();
    let word = readback_docx(&word.bytes).unwrap();
    assert!(
        word.paragraphs
            .iter()
            .any(|paragraph| paragraph.text.starts_with("待重核｜"))
    );
    assert!(
        word.paragraphs
            .iter()
            .any(|paragraph| paragraph.text.contains("2400.00"))
    );
    assert_eq!(
        repo.edit(&ctx, ast, witness, at("2026-11-13T02:01:00Z"))
            .unwrap()
            .current()
            .revision,
        edited.current().revision
    );
    let _new = authored_report_input(
        &s,
        UseScope::LongTerm,
        "明确编写的新增事实：计划核对1500.00元，尚未完成。",
    );
    let sheet = engine.enumerate(s.request()).unwrap();
    let offered = repo
        .offer_basis(
            &report_context(id, UseScope::LongTerm, edited.storage_generation()),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:02:00Z"),
        )
        .unwrap();
    assert!(offered.has_new_facts());
    assert_eq!(
        ast_hash(&offered.current().ast).unwrap(),
        ast_hash(&edited.current().ast).unwrap()
    );
    assert_eq!(offered.current().revision, edited.current().revision);
    let expected = offered.current().revision.clone();
    drop(repo);
    drop(engine);
    drop(s);
    let s = Setup::new(temp.path());
    let repo = report_repository(&s);
    let loaded = repo.load(id, &UseScope::LongTerm, &epochs()).unwrap();
    assert_eq!(loaded.current().revision, expected);
    assert!(loaded.has_new_facts());
    assert_eq!(loaded.current().check_state, ReportCheckState::NeedsRecheck);
    assert!(
        serde_json::to_string(&loaded.current().ast)
            .unwrap()
            .contains("2400.00")
    );
    println!(
        "RPT_EDIT actual_sqlcipher=true body_versions=2 basis_versions=2 restarted=true edited_badge=needs_recheck background_overwrite=false"
    );
}
#[test]
fn run_only_report_store_writes_no_sql_and_cannot_reappear_after_explicit_end() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    authored_report_input(
        &s,
        scope.clone(),
        "明确编写的临时报告事实：计划核对1200.00元。",
    );
    let mut request = s.request();
    request.use_scope = scope.clone();
    let engine = s.engine();
    let sheet = engine.enumerate(request).unwrap();
    let repo = report_repository(&s);
    let id = EntityId::new();
    let ctx = report_context(id, scope.clone(), 0);
    let before = s.db.memory_seq().unwrap();
    repo.create(
        &ctx,
        &engine,
        &sheet,
        &ReportPlan::chronological(&sheet),
        at("2026-11-13T02:00:00Z"),
    )
    .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert_eq!(
        s.db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM rpt_documents", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    assert_eq!(repo.end_run(run).unwrap(), 1);
    assert!(repo.load(id, &scope, &epochs()).is_err());
    assert!(
        repo.create(
            &ctx,
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z")
        )
        .is_err()
    );
    assert_eq!(s.db.memory_seq().unwrap(), before);
}
#[test]
fn hidden_new_basis_permission_loss_and_forged_same_revision_output_never_leak_or_gain_export_badge()
 {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    authored_report_input(&s, UseScope::LongTerm, "明确编写：计划核对1200.00元。");
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    let repo = report_repository(&s);
    let id = EntityId::new();
    let report = repo
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
    let mut forged = report.current().clone();
    forged.ast.blocks = vec![ReportBlock::Paragraph {
        text: "同版本号下伪造金额9999.00元".into(),
        sources: vec![],
    }];
    let fake_bytes = render_version(&forged, ReportOutputFormat::Markdown)
        .unwrap()
        .bytes;
    let fake = ReportOutputReadback::from_root_readback(
        &forged,
        ReportOutputFormat::Markdown,
        EntityId::new(),
        &fake_bytes,
        at("2026-11-13T02:00:00Z"),
    )
    .unwrap();
    assert!(
        repo.record_output(
            &report_context(id, UseScope::LongTerm, report.storage_generation()),
            fake
        )
        .is_err()
    );
    assert!(
        repo.load(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .disk_versions()
            .is_empty()
    );
    let next = authored_report_input(
        &s,
        UseScope::LongTerm,
        "只存在于新底稿的受控资料：计划核对1500.00元。",
    );
    let sheet = engine.enumerate(s.request()).unwrap();
    repo.offer_basis(
        &report_context(id, UseScope::LongTerm, report.storage_generation()),
        &engine,
        &sheet,
        &ReportPlan::chronological(&sheet),
        at("2026-11-13T02:01:00Z"),
    )
    .unwrap();
    let mut availability = s
        .sources
        .current(&next.source, &UseScope::LongTerm)
        .unwrap()
        .availability;
    availability.excerpt = Availability::Unavailable {
        reason: UnavailableReason::PermissionDenied,
    };
    s.sources
        .set_availability(&next.source, availability)
        .unwrap();
    assert!(repo.load(id, &UseScope::LongTerm, &epochs()).is_err());
}
#[test]
fn deleting_sources_purges_all_managed_body_history_rebuilds_remaining_quotes_and_preserves_independent_file()
 {
    use memoweave_domain::ports::*;
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let a = authored_report_input(
        &s,
        UseScope::LongTerm,
        "RPT_DELETE_ONLY_ALPHA：计划核对1200.00元，尚未完成。",
    );
    let engine = s.engine();
    let single_sheet = engine.enumerate(s.request()).unwrap();
    let repo = report_repository(&s);
    let unique_id = EntityId::new();
    repo.create(
        &report_context(unique_id, UseScope::LongTerm, 0),
        &engine,
        &single_sheet,
        &ReportPlan::chronological(&single_sheet),
        at("2026-11-13T02:00:00Z"),
    )
    .unwrap();
    let b = authored_report_input(
        &s,
        UseScope::LongTerm,
        "RPT_REMAIN_BETA：计划核对1500.00元，尚未完成。",
    );
    let c = authored_report_input(
        &s,
        UseScope::LongTerm,
        "RPT_REMAIN_GAMMA：计划核对1800.00元，尚未完成。",
    );
    let sheet = engine.enumerate(s.request()).unwrap();
    let id = EntityId::new();
    let initial = repo
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-11-13T02:00:00Z"),
        )
        .unwrap();
    let old = initial.current().clone();
    let independent = temp.path().join("explicit-independent-user-copy.md");
    std::fs::write(&independent, render_markdown(&old.ast).unwrap().bytes).unwrap();
    let file_bytes = std::fs::read(&independent).unwrap();
    let artifact = EntityId::new();
    let proof = ReportOutputReadback::from_root_readback(
        &old,
        ReportOutputFormat::Markdown,
        artifact,
        &file_bytes,
        at("2026-11-13T02:00:00Z"),
    )
    .unwrap();
    repo.record_output(
        &report_context(id, UseScope::LongTerm, initial.storage_generation()),
        proof,
    )
    .unwrap();
    let command = |source: &SourceRef| LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: vec![a.source.clone(), b.source.clone(), c.source.clone()],
            purpose: "authored report lifecycle test".into(),
        },
        targets: vec![source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let delete = command(&a.source);
    assert_eq!(repo.inspect(&delete).unwrap().len(), 2);
    assert!(repo.apply(&delete).unwrap().complete);
    s.sources.apply(&delete).unwrap();
    let unique = repo
        .load(unique_id, &UseScope::LongTerm, &epochs())
        .unwrap();
    assert_eq!(
        unique.current().check_state,
        ReportCheckState::SourceWithdrawn
    );
    let current = repo.load(id, &UseScope::LongTerm, &epochs()).unwrap();
    assert_eq!(
        current.current().check_state,
        ReportCheckState::NeedsRecheck
    );
    let text = serde_json::to_string(&current.current().ast).unwrap();
    assert!(!text.contains("RPT_DELETE_ONLY_ALPHA"));
    assert!(text.contains("RPT_REMAIN_BETA") && text.contains("RPT_REMAIN_GAMMA"));
    assert!(current.version(&old.revision).is_err());
    let generation = current.storage_generation();
    for _ in 0..10 {
        assert!(repo.apply(&delete).unwrap().complete)
    }
    assert_eq!(
        repo.load(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .storage_generation(),
        generation
    );
    assert_eq!(s.db.read_view().query(|db|db.query_row("SELECT count(*) FROM rpt_documents WHERE instr(body_json,'RPT_DELETE_ONLY_ALPHA')>0",[],|r|r.get::<_,u32>(0))).unwrap(),0);
    assert_eq!(std::fs::read(&independent).unwrap(), file_bytes);
    let late_proof = ReportOutputReadback::from_root_readback(
        &old,
        ReportOutputFormat::Markdown,
        artifact,
        &file_bytes,
        at("2026-11-13T02:00:00Z"),
    )
    .unwrap();
    assert!(
        repo.record_output(
            &report_context(id, UseScope::LongTerm, generation),
            late_proof
        )
        .is_err()
    );
    let delete_b = command(&b.source);
    repo.apply(&delete_b).unwrap();
    s.sources.apply(&delete_b).unwrap();
    let current = repo.load(id, &UseScope::LongTerm, &epochs()).unwrap();
    let text = serde_json::to_string(&current.current().ast).unwrap();
    assert!(!text.contains("RPT_REMAIN_BETA"));
    assert!(text.contains("RPT_REMAIN_GAMMA"));
    assert_eq!(
        current.current().check_state,
        ReportCheckState::NeedsRecheck
    );
    assert_eq!(std::fs::read(&independent).unwrap(), file_bytes);
    let mut export = command(&c.source);
    export.action = LifecycleAction::Export;
    let page = repo.export(&export, None, 128).unwrap();
    assert_eq!(page.objects.len(), 1);
    assert!(page.next.is_none());
    assert!(
        page.objects
            .iter()
            .all(|o| o.sources.iter().all(|source| *source == c.source))
    );
    assert!(
        !serde_json::to_string(&page)
            .unwrap()
            .contains("RPT_DELETE_ONLY_ALPHA")
    );
    println!(
        "RPT_LIFECYCLE actual_ing_sqlcipher=true unique_claim_withdrawn=true managed_history_marker_rows=0 remaining_quotes_rebuilt_twice=true old_export_late_receipt_rejected=true independent_file_preserved=true"
    );
}
#[test]
#[cfg(windows)]
fn actual_docx_success_md_failure_then_edit_retries_only_old_missing_format_without_claiming_new_body_exported()
 {
    use memoweave_execution::{ArtifactStore, BackendDraft, BoundOutputRoot, OutputFormat};
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    authored_report_input(
        &s,
        UseScope::LongTerm,
        "明确编写：计划核对1200.00元，尚未完成。",
    );
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    let repo = report_repository(&s);
    let id = EntityId::new();
    let created = repo
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            output_fixture::now(),
        )
        .unwrap();
    let v1 = created.current().clone();
    let output = temp.path().join("explicit-output");
    std::fs::create_dir(&output).unwrap();
    let request = output_fixture::request();
    let root = BoundOutputRoot::register(request.scope.output_root.clone(), &output).unwrap();
    let wrong = BoundOutputRoot::register(
        Resource {
            channel: Channel::OutputDirectory,
            id: "unselected-output-resource".into(),
        },
        &output,
    )
    .unwrap();
    let store = ArtifactStore::new(
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(output_fixture::now),
    );
    let draft = BackendDraft {
        input_package: request.context.package_id,
        uncertainty: vec![],
        ast: v1.ast.clone(),
    };
    let action = RunId::new();
    let docx = store
        .save(&request, &draft, action, OutputFormat::Docx, &root, &|| {
            true
        })
        .unwrap();
    let bytes = store.read_verified(&docx, &root, &|| true).unwrap();
    assert!(!readback_docx(&bytes).unwrap().paragraphs.is_empty());
    let proof = ReportOutputReadback::from_root_readback(
        &v1,
        ReportOutputFormat::Docx,
        docx.receipt().artifact,
        &bytes,
        output_fixture::now(),
    )
    .unwrap();
    let saved = repo
        .record_output(
            &report_context(id, UseScope::LongTerm, created.storage_generation()),
            proof,
        )
        .unwrap();
    assert!(
        store
            .save(
                &request,
                &draft,
                action,
                OutputFormat::Markdown,
                &wrong,
                &|| true
            )
            .is_err()
    );
    let mut ast = v1.ast.clone();
    ast.blocks = vec![ReportBlock::Paragraph {
        text: "用户修改数字为2400.00元，尚未核对".into(),
        sources: vec![],
    }];
    let text = saved.edit_confirmation(&v1.revision, &ast).unwrap();
    let witness = s.source(
        &text,
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        },
        SourceKind::UserCorrection,
        UseScope::LongTerm,
    );
    let edited = repo
        .edit(
            &report_context(id, UseScope::LongTerm, saved.storage_generation()),
            ast,
            witness,
            output_fixture::now(),
        )
        .unwrap();
    assert_eq!(
        edited
            .pending_formats(
                &v1.revision,
                &[ReportOutputFormat::Markdown, ReportOutputFormat::Docx]
            )
            .unwrap(),
        vec![ReportOutputFormat::Markdown]
    );
    let md = store
        .save(
            &request,
            &draft,
            action,
            OutputFormat::Markdown,
            &root,
            &|| true,
        )
        .unwrap();
    let md_bytes = store.read_verified(&md, &root, &|| true).unwrap();
    assert!(
        ReportOutputReadback::from_root_readback(
            edited.current(),
            ReportOutputFormat::Markdown,
            md.receipt().artifact,
            &md_bytes,
            output_fixture::now()
        )
        .is_err()
    );
    let old_proof = ReportOutputReadback::from_root_readback(
        &v1,
        ReportOutputFormat::Markdown,
        md.receipt().artifact,
        &md_bytes,
        output_fixture::now(),
    )
    .unwrap();
    let complete = repo
        .record_output(
            &report_context(id, UseScope::LongTerm, edited.storage_generation()),
            old_proof,
        )
        .unwrap();
    assert!(
        complete
            .pending_formats(
                &v1.revision,
                &[ReportOutputFormat::Markdown, ReportOutputFormat::Docx]
            )
            .unwrap()
            .is_empty()
    );
    assert!(complete.has_unexported_changes(ReportOutputFormat::Markdown));
    assert!(complete.has_unexported_changes(ReportOutputFormat::Docx));
    assert_eq!(std::fs::read_dir(&output).unwrap().count(), 2);
    assert_eq!(
        store
            .read_verified(&docx, &root, &|| true)
            .unwrap()
            .as_slice(),
        bytes.as_slice()
    );
    assert!(
        complete
            .disk_versions()
            .iter()
            .all(|d| d.body_revision == v1.revision)
    );
    println!(
        "RPT_OUTPUT actual_native_exe=true docx_v1_preserved=true md_v1_only_retried=true body_v2_unexported=true files=2"
    );
}
#[test]
fn three_projects_thirty_days_twelve_specs_reconcile_actual_provider_sets_and_all_claims() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let input: Vec<Value> = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/lighthouse/work-events.json")).unwrap(),
    )
    .unwrap();
    let specs: Vec<Value> = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/lighthouse/report-specs.json")).unwrap(),
    )
    .unwrap();
    let mut projects = BTreeMap::new();
    let mut objects = BTreeMap::new();
    let mut truth = vec![];
    for row in &input {
        let p = row["project_id"].as_str().unwrap();
        let o = row["object_id"].as_str().unwrap();
        let project = *projects
            .entry(p.to_owned())
            .or_insert_with(|| s.entity(EntityKind::Project, p).entity_id);
        let object = objects
            .entry(o.to_owned())
            .or_insert_with(|| s.entity(EntityKind::Artifact, o))
            .clone();
        let occurred = at(row["occurred_at"].as_str().unwrap());
        let known = at(row["recorded_at"].as_str().unwrap());
        *s.clock.lock().unwrap() = known.clone();
        let scope = if row["use_scope"] == "run_only" {
            UseScope::RunOnly {
                run_id: RunId::new(),
            }
        } else {
            UseScope::LongTerm
        };
        let (stage, proof) = match row["action"].as_str().unwrap() {
            "verified_delivered" => (
                WorkStage::Delivered,
                Some(VerificationScope::DeliveryReceipt),
            ),
            "accepted" => (
                WorkStage::Accepted,
                Some(VerificationScope::AcceptanceReceipt),
            ),
            "draft_created" => (WorkStage::DraftCreated, None),
            "planned" => (WorkStage::Planned, None),
            "reviewed" => (WorkStage::Viewed, None),
            _ => (WorkStage::UnknownResult, None),
        };
        // Receipt authority is explicitly authored test truth, NOT an actual send/accept operation.
        let r = s.source(
            row["text"].as_str().unwrap(),
            OccurrenceTime::Known {
                at: occurred.clone(),
            },
            if proof.is_some() {
                SourceKind::AgentArtifact
            } else {
                SourceKind::ImportedDocument
            },
            scope.clone(),
        );
        let event = s.adopt(
            r.clone(),
            Some(project),
            Some(object),
            scope.clone(),
            stage,
            row["contribution"].as_str().unwrap(),
            proof,
        );
        if row["source_available"] == false {
            s.sources
                .set_lifecycle(&r.source, SourceLifecycle::Deleted)
                .unwrap();
        }
        truth.push((
            event.id,
            project,
            occurred,
            known,
            scope,
            row["source_available"] == true,
        ));
    }
    let engine = s.engine();
    let mut checked = 0usize;
    let mut summaries = vec![];
    for spec in &specs {
        let mut req = s.request();
        req.spec.project = spec["project_id"].as_str().map(|p| projects[p]);
        req.spec.period = TimeRange {
            start: at(spec["period"]["utc_start"].as_str().unwrap()),
            end: at(spec["period"]["utc_end"].as_str().unwrap()),
        };
        req.spec.knowledge_as_of = at(spec["as_of"].as_str().unwrap());
        req.spec.business_as_of = req.spec.period.end.clone();
        let expected: BTreeSet<_> = truth
            .iter()
            .filter(|(_, p, t, k, scope, available)| {
                *available
                    && *scope == UseScope::LongTerm
                    && req.spec.project.is_none_or(|id| *p == id)
                    && req.spec.in_period(t)
                    && k.utc <= req.spec.knowledge_as_of.utc
            })
            .map(|x| x.0)
            .collect();
        let sheet = engine.enumerate(req).unwrap();
        let report = engine
            .generate(&sheet, &ReportPlan::chronological(&sheet))
            .unwrap();
        let actual: BTreeSet<_> = report
            .claims
            .iter()
            .flat_map(|c| c.fact_ids.iter().copied())
            .collect();
        assert_eq!(actual, expected);
        for c in &report.claims {
            verify_claim(&sheet, c).unwrap();
            assert!(!c.evidence_ids.is_empty());
            checked += 1;
        }
        assert_eq!(report.calculations[0].value, expected.len());
        assert_eq!(report.calculations[0].operands.len(), expected.len());
        for f in sheet.facts() {
            if f.level == EvidenceLevel::Reported || f.contribution == Contribution::TeamOutcome {
                assert!(!verified_personal_delivery(f));
            }
        }
        render_markdown(&report.ast).unwrap();
        render_docx(&report.ast).unwrap();
        summaries.push(json!({"id":spec["id"],"truth_count":expected.len(),"returned_count":actual.len(),"gaps":sheet.gaps().len()}));
    }
    assert_eq!(specs.len(), 12);
    assert!(checked > 100);
    std::fs::create_dir_all(root.join("artifacts/reporting")).unwrap();
    std::fs::write(root.join("artifacts/reporting/fact-replay.json"),serde_json::to_vec_pretty(&json!({"scope":"authored-business-truth-real-provider-integration-no-model-or-human-quality-score","projects":3,"days":30,"specs":summaries,"claims_checked":checked,"coverage":1.0,"evidence_binding":1.0,"false_personal_completion":0})).unwrap()).unwrap();
    println!(
        "REPORT_TRUTH projects=3 days=30 specs=12 coverage=1.0 binding=1.0 claims={checked} false_personal_completion=0"
    );
}
#[test]
fn unsupported_prose_dates_amounts_contributions_and_incomplete_plans_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let r = s.source(
        "计划10月20日完成预算核对1200.50元；初稿已暂停，团队尚未提交。",
        OccurrenceTime::Known {
            at: at("2026-10-12T00:00:00Z"),
        },
        SourceKind::ImportedDocument,
        UseScope::LongTerm,
    );
    s.adopt(
        r,
        None,
        None,
        UseScope::LongTerm,
        WorkStage::Planned,
        "team",
        None,
    );
    // An out-of-period launch cannot be dragged back into October.
    let r = s.source(
        "11月正式上线",
        OccurrenceTime::Known {
            at: at("2026-11-01T00:00:00Z"),
        },
        SourceKind::ImportedDocument,
        UseScope::LongTerm,
    );
    s.adopt(
        r,
        None,
        None,
        UseScope::LongTerm,
        WorkStage::Delivered,
        "team",
        None,
    );
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    assert_eq!(sheet.facts().len(), 1);
    let claim = canonical_claim(&sheet.facts()[0]);
    verify_claim(&sheet, &claim).unwrap();
    for prose in [
        "本人完成交付",
        "预算节约12000元",
        "10月已正式上线",
        "团队成果全由本人完成",
    ] {
        let mut bad = claim.clone();
        bad.text = prose.into();
        assert!(verify_claim(&sheet, &bad).is_err());
    }
    let mut bad = claim.clone();
    bad.uncertainty = None;
    assert!(verify_claim(&sheet, &bad).is_err());
    let mut bad = claim.clone();
    bad.evidence_ids.clear();
    assert!(verify_claim(&sheet, &bad).is_err());
    assert!(
        engine
            .generate(
                &sheet,
                &ReportPlan {
                    ordered_facts: vec![]
                }
            )
            .is_err()
    );
    assert!(
        engine
            .generate(
                &sheet,
                &ReportPlan {
                    ordered_facts: vec![sheet.facts()[0].event_id; 2]
                }
            )
            .is_err()
    );
    s.allowed.store(false, Ordering::SeqCst);
    assert!(
        engine
            .generate(&sheet, &ReportPlan::chronological(&sheet))
            .is_err()
    );
}
#[test]
fn expired_original_audio_keeps_authorized_text_but_never_a_playback_or_image_link() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let r = s.source(
        "会议记录：预算1200.50元待复核，尚未交付。",
        OccurrenceTime::Known {
            at: at("2026-10-12T00:00:00Z"),
        },
        SourceKind::ImportedAudio,
        UseScope::LongTerm,
    );
    s.adopt(
        r.clone(),
        None,
        None,
        UseScope::LongTerm,
        WorkStage::Planned,
        "team",
        None,
    );
    let engine = s.engine();
    let old = engine.enumerate(s.request()).unwrap();
    assert!(old.facts()[0].sources[0].can_play_audio);
    s.sources
        .schedule_binary_expiry(&r.source, &r.source_revision, 200, |_| true)
        .unwrap();
    s.retention_clock.store(201, Ordering::SeqCst);
    assert!(s.sources.expire_binary_if_due(&r.source, 201).unwrap());
    assert!(engine.check(&old).is_err());
    let sheet = engine.enumerate(s.request()).unwrap();
    assert_eq!(sheet.facts().len(), 1);
    let source = &sheet.facts()[0].sources[0];
    assert!(!source.can_play_audio && !source.can_view_image);
    assert!(source.exact_text.as_ref().unwrap().contains("1200.50元"));
    let report = engine
        .generate(&sheet, &ReportPlan::chronological(&sheet))
        .unwrap();
    assert!(report.ast.source_index[0].label.contains("原音不可用"));
    s.sources
        .set_lifecycle(&r.source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(engine.check(&sheet).is_err());
    println!(
        "REPORT_AUDIO physically_expired=true text_retained=true false_media_links=0 revoked_old_report=true"
    );
}

#[test]
fn duplicate_reported_facts_sharing_same_source_are_deduplicated_and_excerpts_stay_clean() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let r = s.source(
        "# 会议纪要\n\n- 决议：完成双端主动感知验收",
        OccurrenceTime::Known {
            at: at("2026-10-12T00:00:00Z"),
        },
        SourceKind::ImportedAudio,
        UseScope::LongTerm,
    );
    // Adopt two separate Reported events pointing to the exact same EvidenceRef (e.g. legacy double-adoption)
    s.adopt(
        r.clone(),
        None,
        None,
        UseScope::LongTerm,
        WorkStage::Mentioned,
        "unknown",
        None,
    );
    s.adopt(
        r,
        None,
        None,
        UseScope::LongTerm,
        WorkStage::Mentioned,
        "unknown",
        None,
    );
    let engine = s.engine();
    let sheet = engine.enumerate(s.request()).unwrap();
    assert_eq!(sheet.facts().len(), 1);
    assert_eq!(sheet.candidate_count(), 1);
    let repository = report_repository(&s);
    let id = EntityId::new();
    let report = repository
        .create(
            &report_context(id, UseScope::LongTerm, 0),
            &engine,
            &sheet,
            &ReportPlan::chronological(&sheet),
            at("2026-10-12T01:00:00Z"),
        )
        .unwrap();
    let rendered = String::from_utf8(
        render_version(report.current(), ReportOutputFormat::Markdown)
            .unwrap()
            .bytes,
    )
    .unwrap();
    assert!(!rendered.contains("\\n"));
    assert!(rendered.contains("完成双端主动感知验收"));
}
