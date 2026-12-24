#[path = "../../memory/tests/common/mod.rs"]
mod common;
#[path = "cases/context_handoff.rs"]
mod context_handoff;
#[path = "cases/hybrid_fusion.rs"]
mod fusion_cases;
#[path = "cases/related_content.rs"]
mod related_content_cases;
#[path = "cases/hybrid_scale.rs"]
mod hybrid_scale;
#[path = "cases/vector_scale_fixture.rs"]
mod vector_scale_fixture;
use common::at;
use memoweave_domain::*;
use memoweave_ingestion::{canonical_links::*, duplicates::DuplicateDetector, *};
use memoweave_memory::*;
use memoweave_policy::{Stage, UseScope};
use memoweave_retrieval::{hybrid::*, period_scan::*, *};
use memoweave_storage::*;
use memoweave_tasks::*;
use memoweave_understanding::{
    contributions::*, episodes::*, outcomes::*, work_threads::EpisodeStore, *,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};
#[test]
fn actual_project_review_invalidates_current_hybrid_but_preserves_explicit_as_known_period_selection()
 {
    use memoweave_understanding::project_reviews::*;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    let reference = s.source(
        "项目归属的明确背景",
        OccurrenceTime::Known { at: at(10) },
        scope.clone(),
    );
    let event = s.event(reference, scope.clone(), vec![]);
    let hybrid = s.hybrid();
    let mut q = s.hybrid_query(scope.clone());
    q.work_events = vec![event.id];
    let cached = hybrid.search(&q, None).unwrap();
    assert!(cached.events.iter().any(|e| e.id == event.id));
    let intent = ProjectReviewIntent {
        operation: RunId::new(),
        event: event.id,
        expected_fingerprint: event.fingerprint.clone(),
        expected_review: None,
        project: None,
        use_scope: scope.clone(),
        epochs: epochs(),
        known_at: at(13),
    };
    let confirmation = common::source(
        &s.sources,
        &project_review_confirmation(&intent),
        13,
        scope.clone(),
    );
    s.outcomes
        .correct_project(
            ProjectReviewCommand {
                intent,
                confirmation,
            },
            &|| true,
        )
        .unwrap();
    assert!(hybrid.check_result(&q, &cached).is_err());
    let mut historic = q.clone();
    historic.lexical.query.known_at = Some(at(12));
    historic.known_at = at(12);
    let selected = hybrid.search(&historic, None).unwrap();
    assert_eq!(
        selected
            .events
            .iter()
            .find(|e| e.id == event.id)
            .unwrap()
            .event
            .project,
        Some(s.project)
    );
    hybrid.check_result(&historic, &selected).unwrap();
    let scanner = s.scanner();
    let mut before = s.scan_request(scope.clone());
    before.known_at = at(12);
    let start = scanner.begin(before.clone()).unwrap();
    assert_eq!(start.candidate_count, 1);
    let page = scanner
        .next(start.scan_id, &start.cursor, &scope, &epochs(), 100)
        .unwrap();
    assert_eq!(page.events[0].event.event.project, Some(s.project));
    let mut after = before;
    after.known_at = at(13);
    let excluded = scanner.begin(after.clone()).unwrap();
    assert_eq!(excluded.candidate_count, 0);
    after.query.project_hint = None;
    let updated = scanner.begin(after).unwrap();
    assert_eq!(updated.candidate_count, 1);
    let page = scanner
        .next(updated.scan_id, &updated.cursor, &scope, &epochs(), 100)
        .unwrap();
    assert_eq!(page.events[0].event.event.project, None);
    println!(
        "PROJECT_RET actual_hybrid_stale_after_review=true historical_project_preserved=true actual_period_counts_before_after=1_0 same_event_id=true"
    );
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
    outcomes: Arc<OutcomeStore>,
    episodes: Arc<EpisodeStore>,
    tasks: Arc<TaskRepository>,
    lexical: Arc<FulltextIndex>,
    clock: Arc<Mutex<TimeMark>>,
    allowed: Arc<AtomicBool>,
    project: EntityId,
    object: RevisionRef,
}
impl Setup {
    fn new(path: &std::path::Path) -> Self {
        Self::observing_sources(path, |_, _| {})
    }

    fn observing_sources(
        path: &std::path::Path,
        observe_source: impl Fn(&SourceRecord, Stage) + Send + Sync + 'static,
    ) -> Self {
        let mut registry = MigrationRegistry::default();
        for m in [
            memoweave_ingestion::migration(),
            binary_retention_migration(),
            canonical_links_migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            proposal_migration(),
            memoweave_understanding::work_threads::migration(),
            outcome_migration(),
            memoweave_understanding::project_reviews::project_review_migration(),
            memoweave_understanding::lifecycle::lifecycle_migration(),
            memoweave_understanding::import_analysis::migration(),
            memoweave_understanding::outcomes::outcome_lookup_migration(),
            memoweave_tasks::migration(),
            user_operations_migration(),
            verification_reminder_migration(),
            memoweave_retrieval::migration(),
            memoweave_retrieval::index_generation::semantic_migration(),
            memoweave_execution::run_migration(),
        ] {
            registry.register(m).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([18; 16]), [28; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let a = allowed.clone();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
            Arc::new(move |record, stage| {
                observe_source(record, stage);
                a.load(Ordering::SeqCst)
            }),
        ));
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
        let project = EntityId::new();
        let object_id = EntityId::new();
        for (id, kind, name) in [
            (owner, EntityKind::Person, "用户"),
            (project, EntityKind::Project, "灯塔"),
            (object_id, EntityKind::Artifact, "工作文档"),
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
        let object = memory.entity(object_id).unwrap().revision;
        let episodes = Arc::new(EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        ));
        let clock = Arc::new(Mutex::new(at(12)));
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
                Arc::new(|_| {
                    Ok(OutcomeFacts {
                        activity: OutcomeActivity::Reported,
                        actor: None,
                        participation: Participation::Unknown,
                        creator: CreationOrigin::Unknown,
                        extent: "公开资料的仿真时间回放，非用户真实成果".into(),
                    })
                }),
                Arc::new(move || c.lock().unwrap().clone()),
            )
            .with_project_reviews(reviews),
        );
        let canonical = Arc::new(CanonicalLinks::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            sources.clone(),
            DuplicateDetector::new(sources.clone(), Arc::new(|_| true)),
            Arc::new(|_| true),
        ));
        let tasks = Arc::new(TaskRepository::new(
            db.module_writer("TSK").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            canonical,
            Arc::new(|_| true),
        ));
        let lexical = Arc::new(FulltextIndex::new(
            db.module_writer("RET").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            Arc::new(|_| true),
            Arc::new(|_| true),
        ));
        Self {
            db,
            sources,
            memory,
            outcomes,
            episodes,
            tasks,
            lexical,
            clock,
            allowed,
            project,
            object,
        }
    }
    fn source(&self, text: &str, occurred: OccurrenceTime, scope: UseScope) -> EvidenceRef {
        let now = self.clock.lock().unwrap().clone();
        let no = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        };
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
                    kind: SourceKind::ImportedDocument,
                    resource: memoweave_policy::Resource {
                        channel: memoweave_policy::Channel::File,
                        id: "public-or-authored-replay-not-real-user-work".into(),
                    },
                    display_name: "公开/规则夹具；仿真发生时间与原文发布日期无关".into(),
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
        let parsed = self
            .sources
            .publish_representation(
                &saved.source,
                &saved.revision,
                RepresentationView {
                    source: saved.source.clone(),
                    revision: saved.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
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
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        }
    }
    fn event(
        &self,
        reference: EvidenceRef,
        scope: UseScope,
        links: Vec<EventLink>,
    ) -> WorkEventRecord {
        let text = self
            .sources
            .resolve(&reference, &scope)
            .unwrap()
            .exact_text
            .unwrap();
        let logical_action = RunId::new();
        let e = self
            .episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: logical_action.to_string(),
                evidence: reference.clone(),
                origin: ObservationOrigin::ImportedMaterial,
                lane: logical_action.to_string(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: scope.clone(),
                processing_epochs: epochs(),
            })
            .unwrap();
        self.outcomes
            .adopt(OutcomeCommand {
                operation: JobId::new(),
                logical_action,
                proposal: WorkEventProposal {
                    schema_version: 1,
                    proposal_id: RunId::new(),
                    episode_id: e.episode_id,
                    thread_id: None,
                    project: Some(self.project),
                    actor: None,
                    stage: WorkStage::Planned,
                    level: EvidenceLevel::Reported,
                    origin: ObservationOrigin::ImportedMaterial,
                    model_generated: true,
                    contribution: Contribution::Unknown,
                    evidence: vec![FieldEvidence {
                        field: "reported".into(),
                        reference,
                        exact_quote: Some(text),
                    }],
                    claimed_receipt: None,
                    use_scope: scope,
                },
                object: Some(self.object.clone()),
                links,
                epochs: epochs(),
            })
            .unwrap()
    }
    fn query(&self, scope: UseScope) -> QuerySpec {
        QuerySpec {
            schema_version: 1,
            query_id: RunId::new(),
            revision: 1,
            text: "灯塔工作".into(),
            event_refs: vec![],
            project_hint: Some(self.project),
            period: None,
            known_at: None,
            use_scope: scope,
        }
    }
    fn scanner(&self) -> PeriodScanner {
        let a = self.allowed.clone();
        let reader = self.db.read_view();
        PeriodScanner::new(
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
        )
    }
    fn scan_request(&self, scope: UseScope) -> ScanRequest {
        let mut query = self.query(scope);
        query.period = Some(TimeRange {
            start: at(10),
            end: at(14),
        });
        ScanRequest {
            query,
            known_at: at(20),
            epochs: epochs(),
        }
    }
    fn hybrid(&self) -> HybridSearch {
        let a = self.allowed.clone();
        HybridSearch::new(
            self.sources.clone(),
            self.memory.clone(),
            self.tasks.clone(),
            self.outcomes.clone(),
            self.lexical.clone(),
            None,
            Arc::new(move |_| a.load(Ordering::SeqCst)),
        )
    }
    fn hybrid_query(&self, scope: UseScope) -> HybridQuery {
        HybridQuery {
            operation_use_scope: None,
            input_use_scope: None,
            lexical: FulltextQuery {
                query: self.query(scope),
                processing_epochs: epochs(),
                limit: 20,
            },
            valid_at: at(20),
            known_at: at(20),
            task_ids: vec![],
            object_ids: vec![],
            work_events: vec![],
            relation_hops: 2,
            query_source: None,
            ephemeral_query: false,
        }
    }
}

#[test]
fn dated_recall_uses_local_occurrence_and_keeps_undated_text_as_topic_evidence() {
    use memoweave_domain::calendar::mentions::DayWindow;

    let directory = tempfile::tempdir().unwrap();
    let s = Setup::new(directory.path());
    let scope = UseScope::LongTerm;
    let timestamp = |utc: &str| TimeMark {
        utc: utc.parse().unwrap(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    *s.clock.lock().unwrap() = timestamp("2024-03-16T04:00:00Z");
    let target = s.source("灯塔报价 82400 元已确认。", OccurrenceTime::Known {
        at: timestamp("2024-03-15T16:30:00Z"),
    }, scope.clone());
    let undated = s.source("灯塔报价 77500 元待复核。", OccurrenceTime::Unknown {
        reason: UnknownTimeReason::NotProvided,
    }, scope.clone());
    let earlier = s.source("灯塔报价 80100 元交给销售。", OccurrenceTime::Known {
        at: timestamp("2024-03-15T15:30:00Z"),
    }, scope.clone());
    let other_project = EntityId::new();
    s.memory.create_entity(Entity {
        id: other_project, kind: EntityKind::Project, name: "同日异项目".into(),
        scope_project: None, aliases: vec![], redirected_to: None,
    }, epochs()).unwrap();
    let other = s.source("异项目灯塔报价 99999 元。", OccurrenceTime::Known {
        at: timestamp("2024-03-16T02:00:00Z"),
    }, scope.clone());
    for (key, reference, project) in [
        ("a-confirmed", &target, s.project), ("b-undated", &undated, s.project),
        ("c-earlier", &earlier, s.project), ("d-other", &other, other_project),
    ] {
        s.lexical.upsert(IndexRequest {
            operation: RunId::new(), document_key: key.into(), reference: reference.clone(),
            project: Some(project), catalog_ids: vec![project], use_scope: scope.clone(),
            processing_epochs: epochs(),
        }).unwrap();
    }
    let day = DayWindow::day("2024-03-16".parse().unwrap());
    let (sources, partial) = s.sources.occurrence_candidates(day, 16).unwrap();
    assert_eq!(sources, [target.source.clone(), other.source.clone()]);
    assert!(!partial);
    let mut query = s.hybrid_query(scope);
    query.lexical.query.text = "2024年3月16日 灯塔报价".into();
    let result = s.hybrid().search(&query, None).unwrap();
    assert_eq!(result.evidence[0].reference.source, target.source);
    assert!(result.evidence[0].retrievers.contains("occurrence_text"));
    assert!(result.evidence.iter().all(|hit| hit.reference.source != other.source));
    let other = result.evidence.iter().find(|hit| hit.reference.source == undated.source).unwrap();
    assert!(!other.retrievers.contains("occurrence_text"));
    let mut date_only = query.clone();
    date_only.lexical.query.text = "2024-03-16".into();
    let by_day = s.hybrid().search(&date_only, None).unwrap();
    assert_eq!(by_day.evidence.len(), 1);
    assert_eq!(by_day.evidence[0].reference.source, target.source);
    assert!(by_day.evidence[0].retrievers.contains("occurrence_text"));
    s.allowed.store(false, Ordering::SeqCst);
    assert!(s.sources.occurrence_candidates(day, 16).unwrap().0.is_empty());
    assert!(s.hybrid().check_result(&query, &result).is_err());
}

#[test]
fn repeated_literal_references_do_not_repeat_source_reads_or_hide_mismatched_text() {
    let dir = tempfile::tempdir().unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let observed = reads.clone();
    let setup = Setup::observing_sources(dir.path(), move |_, stage| {
        if stage == Stage::QueryDisplay {
            observed.fetch_add(1, Ordering::Relaxed);
        }
    });
    let scope = UseScope::LongTerm;
    let reference = setup.source(
        "灯塔预算初稿的保留金额",
        OccurrenceTime::Known { at: at(10) },
        scope.clone(),
    );
    setup
        .lexical
        .upsert(IndexRequest {
            operation: RunId::new(),
            document_key: "budget-draft".into(),
            reference,
            project: Some(setup.project),
            catalog_ids: vec![setup.project],
            use_scope: scope.clone(),
            processing_epochs: epochs(),
        })
        .unwrap();
    let mut query = setup.hybrid_query(scope);
    query.lexical.query.text = "灯塔".into();
    let hybrid = setup.hybrid();
    let mut result = hybrid.search(&query, None).unwrap();
    assert_eq!(result.evidence.len(), 1);

    reads.store(0, Ordering::Relaxed);
    hybrid.check_result(&query, &result).unwrap();
    let single = reads.swap(0, Ordering::Relaxed);
    let hit = result.evidence[0].clone();
    result.evidence.resize(32, hit);
    hybrid.check_result(&query, &result).unwrap();
    let repeated = reads.load(Ordering::Relaxed);
    println!("HYBRID_SOURCE_READS single={single} identical_citations_32={repeated}");
    assert!(single > 0);
    assert_eq!(repeated, single);

    result.evidence.last_mut().unwrap().exact_text.push_str("错误内容");
    assert!(matches!(hybrid.check_result(&query, &result), Err(RetrievalError::Stale)));
}

#[test]
fn full_period_reconciles_778_public_replay_ids_without_topk_and_is_stable_during_late_insert() {
    let require_public = std::env::var_os("MEMOWEAVE_PUBLIC_PERIOD").is_some();
    verify_period_reconciliation(4, require_public);
}

#[test]
#[ignore = "hash-pinned public work excerpts distributed across 180 simulated days"]
fn six_months_of_public_work_keeps_full_period_coverage() {
    verify_period_reconciliation(180, true);
}

fn verify_period_reconciliation(days: u32, require_public: bool) {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let docs = root.join("data/public/raw/retrieval-kubernetes-zh");
    if require_public {
        let lock: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join("evals/fixtures/public/retrieval-docs.lock.json")).unwrap(),
        )
        .unwrap();
        for asset in lock["assets"].as_array().unwrap() {
            let bytes = std::fs::read(root.join(asset["relative_path"].as_str().unwrap())).unwrap();
            assert_eq!(
                format!("{:x}", Sha256::digest(&bytes)),
                asset["sha256"].as_str().unwrap()
            );
        }
    }
    fn markdowns(dir: &std::path::Path, paths: &mut Vec<std::path::PathBuf>) {
        for p in std::fs::read_dir(dir).unwrap() {
            let p = p.unwrap().path();
            if p.is_dir() {
                markdowns(&p, paths);
            } else if p.extension().is_some_and(|e| e == "md") {
                paths.push(p);
            }
        }
    }
    let texts: Vec<String> = if docs.exists() {
        let mut paths = vec![];
        markdowns(&docs, &mut paths);
        paths.sort();
        paths
            .into_iter()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect()
    } else {
        assert!(!require_public, "acquire pinned public corpus first");
        vec!["虚构的数据库备份、故障恢复与部署工作资料。".repeat(16000)]
    };
    let chars = texts.join("\n").chars().collect::<Vec<_>>();
    assert!(chars.len() > 777 * 300);
    let end = at(14);
    let date_at = |offset: i64| TimeMark {
        utc: end.utc + chrono::Duration::days(offset - i64::from(days)),
        ..end.clone()
    };
    let mut expected = BTreeSet::new();
    let mut covered_days = BTreeSet::new();
    let setup_started = Instant::now();
    for i in 0..777 {
        *s.clock.lock().unwrap() = if i >= 770 { at(17) } else { at(12) };
        let text = chars[i * 300..(i + 1) * 300].iter().collect::<String>();
        let day = date_at((i % days as usize) as i64);
        covered_days.insert(day.utc.date_naive());
        let reference = s.source(
            &text,
            OccurrenceTime::Known { at: day },
            scope.clone(),
        );
        expected.insert(s.event(reference, scope.clone(), vec![]).id);
    }
    assert_eq!(covered_days.len(), days as usize);
    *s.clock.lock().unwrap() = at(12);
    for day in [date_at(-1), end.clone()] {
        let r = s.source(
            "范围边界外",
            OccurrenceTime::Known { at: day },
            scope.clone(),
        );
        s.event(r, scope.clone(), vec![]);
    }
    for _ in 0..3 {
        let r = s.source(
            "缺少原发生时间",
            OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            scope.clone(),
        );
        s.event(r, scope.clone(), vec![]);
    }
    let r = s.source(
        "发生时间区间横跨边界",
        OccurrenceTime::Interval {
            range: TimeRange {
                start: date_at(-1),
                end: date_at(1),
            },
        },
        scope.clone(),
    );
    expected.insert(s.event(r, scope.clone(), vec![]).id);
    let scanner = s.scanner();
    let setup_ms = setup_started.elapsed().as_secs_f64() * 1000.;
    let mut request = s.scan_request(scope.clone());
    request.query.period = Some(TimeRange {
        start: date_at(0),
        end: end.clone(),
    });
    let scan_started = Instant::now();
    let start = scanner.begin(request).unwrap();
    let admission_ms = scan_started.elapsed().as_secs_f64() * 1000.;
    assert_eq!(start.candidate_count, 778);
    assert_eq!(start.unknown_occurrence_count, 3);
    // New writes do not invalidate or silently extend the fixed ID set.
    let r = s.source(
        "扫描建立后才写入的期间记录",
        OccurrenceTime::Known { at: date_at(1) },
        scope.clone(),
    );
    let new_id = s.event(r, scope.clone(), vec![]).id;
    let mut cursor = Some(start.cursor);
    let mut ids = BTreeSet::new();
    let mut late = 0;
    let mut gap_count = 0;
    let mut pages = 0;
    let mut times = vec![];
    while let Some(token) = cursor {
        let before = Instant::now();
        let page = scanner
            .next(start.scan_id, &token, &scope, &epochs(), 73)
            .unwrap();
        scanner.serialized_batch(&page).unwrap();
        times.push(before.elapsed().as_secs_f64() * 1000.);
        assert!(
            scanner
                .next(start.scan_id, &token, &scope, &epochs(), 73)
                .is_err()
        );
        for e in &page.events {
            assert!(ids.insert(e.event.id));
            late += usize::from(e.late);
        }
        gap_count += page.gaps.len();
        pages += 1;
        if page.enumeration_complete {
            assert!(!page.evidence_complete);
            assert_eq!(page.scanned_count, 781);
        }
        cursor = page.next_cursor;
    }
    assert_eq!(ids, expected);
    assert!(!ids.contains(&new_id));
    assert_eq!(late, 7);
    assert_eq!(gap_count, 4);
    assert_eq!(pages, 11);
    times.sort_by(f64::total_cmp);
    let report = json!({
        "schema_version":1,"corpus":if require_public{"pinned-public-kubernetes-zh"}else{"available-public-or-authored-fallback"},
        "simulated_days":days,"distinct_days_with_events":covered_days.len(),"expected_ids":778,"returned_ids":ids.len(),
        "duplicate_ids":0,"unknown_occurrence":3,"interval_overlap":1,"late":late,"pages":pages,"page_size":73,
        "setup_ms":setup_ms,"admission_ms":admission_ms,"page_p50_ms":times[times.len()/2],
        "page_p95_ms":times[((times.len() as f64*0.95).ceil() as usize)-1],"sum_page_ms":times.iter().sum::<f64>(),
        "scope":"Native SQLCipher and structured-period enumeration over simulated dates. No model calls."
    });
    if require_public {
        std::fs::create_dir_all(root.join("artifacts/retrieval")).unwrap();
        let output = if days == 4 { "period-results.json" } else { "period-180-days.json" };
        std::fs::write(
            root.join("artifacts/retrieval").join(output),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
    }
    println!("PERIOD_RECONCILIATION {report}");
}

#[test]
fn two_hop_relations_expand_both_directions_and_same_source_is_one_independent_support() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    let r = s.source(
        "灯塔需求、实际核对和产物属于同一资料",
        OccurrenceTime::Known { at: at(12) },
        scope.clone(),
    );
    let a = s.event(r.clone(), scope.clone(), vec![]);
    let b = s.event(
        r.clone(),
        scope.clone(),
        vec![EventLink {
            previous: a.id,
            relation: EventRelation::Action,
        }],
    );
    let c = s.event(
        r.clone(),
        scope.clone(),
        vec![EventLink {
            previous: b.id,
            relation: EventRelation::Product,
        }],
    );
    let (neighbors, truncated) = s.outcomes.bounded_event_neighbor_ids(b.id, &scope, &at(30), &epochs(), 2).unwrap();
    assert_eq!(neighbors.into_iter().collect::<std::collections::BTreeSet<_>>(), [a.id, c.id].into());
    assert!(!truncated);
    let seeds = s.outcomes.event_candidates_for_sources(std::slice::from_ref(&r.source), &at(30), 6).unwrap();
    assert_eq!(seeds.into_iter().collect::<std::collections::BTreeSet<_>>(), [a.id, b.id, c.id].into());
    s.lexical
        .upsert(IndexRequest {
            operation: RunId::new(),
            document_key: "one-source".into(),
            reference: r.clone(),
            project: Some(s.project),
            catalog_ids: vec![s.project],
            use_scope: scope.clone(),
            processing_epochs: epochs(),
        })
        .unwrap();
    let hybrid = s.hybrid();
    let mut q = s.hybrid_query(scope.clone());
    q.work_events = vec![a.id];
    q.lexical.query.text = "灯塔".into();
    let result = hybrid.search(&q, None).unwrap();
    assert_eq!(result.events.len(), 3);
    assert_eq!(result.independent_source_groups, 1);
    assert_eq!(result.evidence.len(), 1);
    assert!(result.events.iter().all(|e| !e.adds_independent_support));
    q.work_events = vec![c.id];
    assert_eq!(hybrid.search(&q, None).unwrap().events.len(), 3);
    q.relation_hops = 1;
    assert_eq!(hybrid.search(&q, None).unwrap().events.len(), 2);
    s.allowed.store(false, Ordering::SeqCst);
    assert!(hybrid.check_result(&q, &result).is_err());
    assert!(hybrid.serialized_search(&q, None).is_err());
}

#[test]
fn current_history_conflicts_and_withdrawn_sources_never_fall_back_to_old_fact() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    let original = "原定截止2026-11-20";
    let ev = common::source(&s.sources, original, 10, scope.clone());
    let mut proposal = common::proposal(ev, original, "2026-11-20", 10, scope.clone());
    proposal.candidate.project = Some(s.project);
    let first = s.memory.confirm_user(proposal, at(10)).unwrap();
    let changed = "13日决定改期2026-11-23";
    let ev = common::source(&s.sources, changed, 13, scope.clone());
    let mut p = common::proposal(ev.clone(), changed, "2026-11-23", 13, scope.clone());
    p.kind = ProposalKind::BusinessChange;
    p.expected_revision = Some(first.revision.clone());
    p.candidate.project = Some(s.project);
    let second = s.memory.confirm_user(p, at(13)).unwrap();
    let hybrid = s.hybrid();
    let mut q = s.hybrid_query(scope.clone());
    let now = hybrid.search(&q, None).unwrap();
    assert_eq!(
        now.facts[0].primary.as_ref().unwrap().claim.body.fields["deadline"],
        json!("2026-11-23")
    );
    q.lexical.query.known_at = Some(at(12));
    q.known_at = at(12);
    q.lexical.query.text = "当时截止".into();
    let old = hybrid.search(&q, None).unwrap();
    assert_eq!(
        old.facts[0].primary.as_ref().unwrap().claim.body.fields["deadline"],
        json!("2026-11-20")
    );
    q.lexical.query.known_at = Some(at(20));
    q.known_at = at(20);
    q.valid_at = at(11);
    assert_eq!(
        hybrid.search(&q, None).unwrap().facts[0]
            .primary
            .as_ref()
            .unwrap()
            .claim
            .body
            .fields["deadline"],
        json!("2026-11-20")
    );
    let conflict = "另一个来源声称截止2026-11-25";
    let conflict_source = common::source(&s.sources, conflict, 14, scope.clone());
    let mut p = common::proposal(conflict_source, conflict, "2026-11-25", 13, scope.clone());
    p.kind = ProposalKind::Conflict;
    p.expected_revision = Some(second.revision);
    p.candidate.project = Some(s.project);
    s.memory.confirm_user(p, at(14)).unwrap();
    q.valid_at = at(20);
    let paired = hybrid.search(&q, None).unwrap();
    assert_eq!(paired.facts.len(), 1);
    assert_eq!(paired.facts[0].conflicts.len(), 1);
    let mut values = vec![
        paired.facts[0].primary.as_ref().unwrap().claim.body.fields["deadline"].clone(),
        paired.facts[0].conflicts[0].claim.body.fields["deadline"].clone(),
    ];
    values.sort_by_key(|v| v.to_string());
    assert_eq!(values, vec![json!("2026-11-23"), json!("2026-11-25")]);
    s.sources
        .set_lifecycle(&ev.source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(hybrid.check_result(&q, &paired).is_err());
    let after = hybrid.search(&q, None).unwrap();
    assert!(
        after
            .gaps
            .iter()
            .any(|g| g.code == "conflict_counterpart_currently_unavailable"
                || g.code == "primary_fact_currently_unavailable")
    );
    assert!(
        after
            .facts
            .iter()
            .flat_map(|g| g.primary.iter().chain(&g.conflicts))
            .all(|f| f.claim.body.fields["deadline"] != json!("2026-11-20"))
    );
}

#[test]
fn source_revocation_between_pages_marks_gap_and_run_only_scan_has_no_sql_rows() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let watermark = s.db.memory_seq().unwrap();
    let mut refs = vec![];
    for i in 0..5 {
        let r = s.source(
            &format!("本次临时工作{i}"),
            OccurrenceTime::Known { at: at(11) },
            scope.clone(),
        );
        s.event(r.clone(), scope.clone(), vec![]);
        refs.push(r);
    }
    let scanner = s.scanner();
    let start = scanner.begin(s.scan_request(scope.clone())).unwrap();
    let first = scanner
        .next(start.scan_id, &start.cursor, &scope, &epochs(), 2)
        .unwrap();
    assert_eq!(first.events.len(), 2);
    s.allowed.store(false, Ordering::SeqCst);
    assert!(scanner.serialized_batch(&first).is_err());
    assert!(
        scanner
            .next(
                start.scan_id,
                first.next_cursor.as_ref().unwrap(),
                &scope,
                &epochs(),
                2
            )
            .is_err()
    );
    s.allowed.store(true, Ordering::SeqCst);
    let wrong = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    assert!(
        scanner
            .next(
                start.scan_id,
                first.next_cursor.as_ref().unwrap(),
                &wrong,
                &epochs(),
                2
            )
            .is_err()
    );
    assert_eq!(s.db.memory_seq().unwrap(), watermark);
    assert_eq!(
        s.db.read_view()
            .query(
                |c| c.query_row("SELECT COUNT(*) FROM und_work_events", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    if let UseScope::RunOnly { run_id } = scope {
        scanner.end_run(run_id).unwrap();
        s.outcomes.end_run(run_id).unwrap();
        s.episodes.end_run(run_id).unwrap();
        s.sources.end_run(run_id).unwrap();
        assert!(scanner.serialized_batch(&first).is_err());
    }
}
