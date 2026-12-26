//! Actual business adapters and encrypted storage. Optional native BGE run is
//! required for acceptance, separately from deterministic scheduling tests.
#[path = "../../memory/tests/common/mod.rs"]
mod memory_fixture;
#[path = "cases/retrieval_reassessment.rs"]
mod retrieval_reassessment;
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::*;
use memoweave_lifecycle::*;
use memoweave_memory::*;
use memoweave_model_gateway::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_retrieval::{
    index_generation::*, lifecycle::RetrievalLifecycle, period_scan::*, semantic::*, *,
};
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use memoweave_understanding::{
    context::*, contributions::*, episodes::*, lifecycle::UnderstandingLifecycle, outcomes::*,
    work_threads::EpisodeStore, *,
};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
type LifeSlot = Arc<Mutex<Option<Weak<DeletionCoordinator>>>>;
#[derive(Clone)]
struct CleanupPause {
    released: Arc<(Mutex<bool>, std::sync::Condvar)>,
    entered: std::sync::mpsc::Sender<()>,
}
struct PausedIngestion {
    source: Arc<SourceStore>,
    pause: CleanupPause,
    first: AtomicBool,
}
impl LifecycleParticipant for PausedIngestion {
    fn module_id(&self) -> &'static str {
        "ING"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        self.source.capabilities()
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.source.inspect(c)
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        if self.first.swap(false, Ordering::SeqCst) {
            self.pause.entered.send(()).unwrap();
            let (lock, cv) = self.pause.released.as_ref();
            let (ready, _) = cv
                .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(30), |ready| {
                    !*ready
                })
                .unwrap();
            assert!(*ready, "test did not release paused ingestion cleanup");
        }
        self.source.apply(c)
    }
}
fn epochs(slot: &LifeSlot) -> Epochs {
    Epochs {
        policy: 1,
        deletion: slot
            .lock()
            .unwrap()
            .as_ref()
            .and_then(Weak::upgrade)
            .map_or(1, |l| l.deletion_epoch()),
    }
}
struct Root {
    db: Storage,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    episodes: Arc<EpisodeStore>,
    outcomes: Arc<OutcomeStore>,
    lexical: Arc<FulltextIndex>,
    semantic: Arc<SemanticIndex>,
    context: Arc<ContextTracker>,
    boot: BootId,
    life: Arc<DeletionCoordinator>,
    slot: LifeSlot,
    cancel: Arc<AtomicBool>,
}
impl Root {
    fn new(path: &Path) -> Self {
        Self::with_pause(path, None)
    }
    fn with_pause(path: &Path, pause: Option<CleanupPause>) -> Self {
        let mut r = MigrationRegistry::default();
        for m in [
            memoweave_ingestion::migration(),
            binary_retention_migration(),
            canonical_links::canonical_links_migration(),
            lifecycle_migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            proposal_migration(),
            memoweave_memory::lifecycle::cleanup_migration(),
            memoweave_understanding::work_threads::migration(),
            outcome_migration(),
            memoweave_understanding::project_reviews::project_review_migration(),
            memoweave_understanding::lifecycle::lifecycle_migration(),
            memoweave_retrieval::migration(),
            semantic_migration(),
            memoweave_retrieval::lifecycle::lifecycle_migration(),
            memoweave_lifecycle::migration(),
        ] {
            r.register(m).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([105; 16]), [106; 32]);
        let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &r).unwrap();
        let slot: LifeSlot = Arc::new(Mutex::new(None));
        let g = slot.clone();
        let binary = slot.clone();
        let sources = Arc::<SourceStore>::new_cyclic(|weak_source| {
            let own = weak_source.clone();
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
                Arc::new(move |record, _| {
                    let life = g.lock().unwrap().as_ref().and_then(Weak::upgrade);
                    life.is_none_or(|l| {
                        l.allows_source(&record.source)
                            && own
                                .upgrade()
                                .and_then(|s| s.lifecycle_identity(&record.source).ok())
                                .is_none_or(|id| l.allows_canonical_group(&id.canonical_group))
                    })
                }),
            )
            .with_binary_access_gate(Arc::new(move |record| {
                binary
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .is_none_or(|l| l.allows_binary(&record.source))
            }))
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
        let episodes = Arc::new(EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| true),
        ));
        let owner = EntityId::new();
        let outcomes = Arc::new(OutcomeStore::new(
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
                    extent: "公开资料的仿真工作记录；不代表用户真实成果".into(),
                })
            }),
            Arc::new(|| memory_fixture::at(12)),
        ));
        let boot = BootId::new();
        let context = Arc::new(ContextTracker::new(
            sources.clone(),
            memory.clone(),
            Arc::new(move || ContextInstant {
                boot,
                monotonic_ms: 1,
                wall: memory_fixture::at(12),
            }),
            Arc::new(|_| true),
            Arc::new(|_| true),
        ));
        let gate = slot.clone();
        let query = slot.clone();
        let lexical = Arc::new(FulltextIndex::new(
            db.module_writer("RET").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            Arc::new(move |r| r.processing_epochs == epochs(&gate)),
            Arc::new(move |r| r.processing_epochs == epochs(&query)),
        ));
        let plan_gate = slot.clone();
        let index_gate = slot.clone();
        let query_gate = slot.clone();
        let semantic = Arc::new(SemanticIndex::new(
            db.module_writer("RET").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            Arc::new(move |r| r.processing_epochs == epochs(&plan_gate)),
            Arc::new(move |r| r.processing_epochs == epochs(&index_gate)),
            Arc::new(move |r| r.processing_epochs == epochs(&query_gate)),
        ));
        let mut ports = ParticipantRegistry::default();
        if let Some(pause) = pause {
            ports
                .register(Arc::new(PausedIngestion {
                    source: sources.clone(),
                    pause,
                    first: AtomicBool::new(true),
                }))
                .unwrap();
        } else {
            ports.register(sources.clone()).unwrap();
        }
        ports.register(memory.clone()).unwrap();
        let und_gate = slot.clone();
        ports
            .register(Arc::new(
                UnderstandingLifecycle::new(episodes.clone(), outcomes.clone(), context.clone())
                    .with_authority(Arc::new(move |c| {
                        let current = epochs(&und_gate);
                        c.scope.epochs == current
                            || c.scope.epochs.policy == current.policy
                                && und_gate
                                    .lock()
                                    .unwrap()
                                    .as_ref()
                                    .and_then(Weak::upgrade)
                                    .is_some_and(|life| life.permits_cleanup(c))
                    })),
            ))
            .unwrap();
        ports
            .register(Arc::new(RetrievalLifecycle::new(
                lexical.clone(),
                semantic.clone(),
            )))
            .unwrap();
        let ctx = context.clone();
        let sem = semantic.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let life = Arc::new(
            DeletionCoordinator::new(
                db.module_writer("LIF").unwrap(),
                db.read_view(),
                Arc::new(ports),
                Arc::new(|p, scope| p.targets.iter().all(|s| scope.allowed_sources.contains(s))),
                Arc::new(move |c| {
                    token.store(true, Ordering::SeqCst);
                    ctx.invalidate_all().map_err(|_| DomainError {
                        code: ErrorCode::Internal,
                        message_key: "fixture.context.invalidate".into(),
                        retryable: true,
                        trace_id: c.operation_id,
                        field: None,
                    })?;
                    sem.invalidate_vector_cache().map_err(|_| DomainError {
                        code: ErrorCode::Internal,
                        message_key: "fixture.vector.invalidate".into(),
                        retryable: true,
                        trace_id: c.operation_id,
                        field: None,
                    })
                }),
            )
            .unwrap(),
        );
        *slot.lock().unwrap() = Some(Arc::downgrade(&life));
        Self {
            db,
            sources,
            memory,
            episodes,
            outcomes,
            lexical,
            semantic,
            context,
            boot,
            life,
            slot,
            cancel,
        }
    }
    fn source(&self, text: &str, sequence: u64) -> EvidenceRef {
        let t = memory_fixture::at(10);
        let no = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        };
        let raw = self
            .sources
            .accept(
                SourceRecord {
                    schema_version: 1,
                    source: SourceRef {
                        device_id: DeviceId::new(),
                        stream_id: StreamId::new(),
                        sequence,
                    },
                    revision: RevisionRef {
                        entity_id: EntityId::new(),
                        revision_id: RevisionId::new(),
                        number: 1,
                    },
                    kind: SourceKind::ImportedDocument,
                    resource: Resource {
                        channel: Channel::File,
                        id: "public-work-replay".into(),
                    },
                    display_name: "公开材料加仿真任务前缀".into(),
                    mime_type: "text/plain".into(),
                    content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
                    content_bytes: text.len() as u64,
                    time: TemporalContext {
                        occurred: OccurrenceTime::Known { at: t.clone() },
                        captured_at: t.clone(),
                        received_at: t.clone(),
                        recorded_at: t,
                        valid: None,
                        monotonic: None,
                    },
                    provenance: None,
                    purpose: ImportPurpose::Background,
                    use_scope: UseScope::LongTerm,
                    availability: SourceAvailability {
                        raw: Availability::Available,
                        transcript: no.clone(),
                        excerpt: no.clone(),
                        image: no,
                    },
                    processing: ProcessingState::Received,
                    lifecycle: SourceLifecycle::Active,
                    epochs: epochs(&self.slot),
                },
                text.as_bytes(),
            )
            .unwrap();
        let record = self
            .sources
            .publish_representation(
                &raw.source,
                &raw.revision,
                RepresentationView {
                    source: raw.source.clone(),
                    revision: raw.revision.clone(),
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
            source: record.source,
            source_revision: record.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        }
    }
    fn proposal(&self, r: &EvidenceRef, text: &str) -> MemoryProposal {
        let mut p = memory_fixture::proposal(r.clone(), text, "2026-11-20", 10, UseScope::LongTerm);
        p.candidate.origin = AssertionOrigin::ModelSuggestion;
        p.candidate.confirmed_by_user = false;
        p.producer_identity = "lifecycle-typed-result-fixture".into();
        p.epochs = epochs(&self.slot);
        p
    }
    fn event(&self, r: &EvidenceRef, text: &str) -> WorkEventRecord {
        let logical = RunId::new();
        let audio = matches!(
            self.sources
                .current(&r.source, &UseScope::LongTerm)
                .unwrap()
                .kind,
            SourceKind::ImportedAudio | SourceKind::Microphone
        );
        let origin = if audio {
            ObservationOrigin::Utterance
        } else {
            ObservationOrigin::ImportedMaterial
        };
        let e = self
            .episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: logical.to_string(),
                evidence: r.clone(),
                origin: origin.clone(),
                lane: "public-material-replay".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(&self.slot),
            })
            .unwrap();
        self.outcomes
            .adopt(OutcomeCommand {
                operation: JobId::new(),
                logical_action: logical,
                proposal: WorkEventProposal {
                    schema_version: 1,
                    proposal_id: RunId::new(),
                    episode_id: e.episode_id,
                    thread_id: None,
                    project: None,
                    actor: None,
                    stage: WorkStage::Planned,
                    level: EvidenceLevel::Reported,
                    origin,
                    model_generated: true,
                    contribution: Contribution::Unknown,
                    evidence: vec![FieldEvidence {
                        field: "recorded_statement".into(),
                        reference: r.clone(),
                        exact_quote: Some(text.into()),
                    }],
                    claimed_receipt: None,
                    use_scope: UseScope::LongTerm,
                },
                object: None,
                links: vec![],
                epochs: epochs(&self.slot),
            })
            .unwrap()
    }
    fn index_request(&self, r: &EvidenceRef, key: &str) -> IndexRequest {
        IndexRequest {
            operation: RunId::new(),
            document_key: key.into(),
            reference: r.clone(),
            project: None,
            catalog_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: epochs(&self.slot),
        }
    }
    fn delete(&self, r: &EvidenceRef) -> DeletionProgress {
        self.change_source_lifecycle(
            r,
            LifecycleSelector::OneSource {
                source: r.source.clone(),
            },
        )
    }
    fn change_source_lifecycle(
        &self,
        r: &EvidenceRef,
        selector: LifecycleSelector,
    ) -> DeletionProgress {
        let identity = self.sources.lifecycle_identity(&r.source).unwrap();
        let inventory = ScopeInventory {
            revision: self.db.memory_seq().unwrap().max(1),
            epochs: epochs(&self.slot),
            sources: vec![SourceMembership {
                source: r.source.clone(),
                use_scope: Some(identity.use_scope),
                canonical_group: identity.canonical_group,
                event_ids: vec![],
            }],
            copies: vec![],
        };
        let p = inventory.preview(RunId::new(), selector).unwrap();
        let approval = AccessScope {
            grant_id: GrantId::new(),
            epochs: p.epochs.clone(),
            allowed_sources: p.targets.clone(),
            purpose: "user-approved-simulation-lifecycle".into(),
        };
        self.life.begin(&inventory, &p, &approval).unwrap()
    }
    fn assert_marker_gone(&self, marker: &str) {
        for (table, column) in [
            ("ing_revisions", "view_json"),
            ("ing_revisions", "record_json"),
            ("mem_claim_revisions", "revision_json"),
            ("mem_claim_revisions", "witnesses_json"),
            ("mem_proposal_commits", "revision_json"),
            ("und_observations", "record_json"),
            ("und_observation_history", "record_json"),
            ("und_episodes", "record_json"),
            ("und_threads", "record_json"),
            ("und_summaries", "record_json"),
            ("und_summary_history", "record_json"),
            ("und_group_history", "record_json"),
            ("und_work_events", "record_json"),
            ("ret_search_documents", "document_json"),
            ("ret_exact_terms", "term"),
        ] {
            let count = self
                .db
                .read_view()
                .query(|db| {
                    db.query_row(
                        &format!("SELECT count(*) FROM {table} WHERE instr({column},?1)>0"),
                        [marker],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .unwrap();
            assert_eq!(count, 0, "{table}.{column}");
        }
    }
}
#[test]
fn actual_retrieval_port_explicitly_excludes_rebuildable_indexes_and_rechecks_source_access() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::new(dir.path());
    let evidence = root.source("PUBLIC_REBUILDABLE_INDEX 预算差异尚未提交", 1);
    root.lexical
        .upsert(root.index_request(&evidence, "portable-exclusion-index"))
        .unwrap();
    let port = Arc::new(
        RetrievalLifecycle::new(root.lexical.clone(), root.semantic.clone())
            .with_authority(Arc::new(|_| true)),
    );
    assert!(port.capabilities().export);
    let mut registry = ParticipantRegistry::default();
    registry.register(port.clone()).unwrap();
    registry
        .enable_persistent_type(DerivedType {
            name: "ret.rebuildable_index".into(),
            owner: "RET",
            includes_original_binary: false,
        })
        .unwrap();
    registry
        .require_persistent("ret.rebuildable_index")
        .unwrap();
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Export,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(&root.slot),
            allowed_sources: vec![evidence.source.clone()],
            purpose: "explicit-public-portable-test".into(),
        },
        targets: vec![evidence.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let seq = root.db.memory_seq().unwrap();
    let page = port.export(&command, None, 128).unwrap();
    assert!(page.objects.is_empty() && page.next.is_none());
    assert_eq!(root.db.memory_seq().unwrap(), seq);
    let mut invalid = command.clone();
    invalid.action = LifecycleAction::Delete;
    assert!(port.export(&invalid, None, 128).is_err());
    let mut unauthorized = command.clone();
    unauthorized.scope.allowed_sources.clear();
    assert!(port.export(&unauthorized, None, 128).is_err());
    assert!(port.export(&command, Some("unexpected"), 128).is_err());
    root.delete(&evidence);
    assert!(port.export(&command, None, 128).is_err());
    println!(
        "RET_PORTABLE actual_sqlcipher_index=true explicit_rebuildable_exclusion=true exported_objects=0 scope_rechecked=true wrong_action_denied=true export_writes=0 revoked_source_denied=true"
    );
}
#[test]
fn four_actual_adapters_remove_all_source_copies_and_leave_independent_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::new(dir.path());
    let a_text = "PRIVATE_PIPELINE_A_7139 预算核对，截止2026-11-20";
    let c_text = "独立工作材料：部署流程与备份，截止2026-11-20";
    let a = root.source(a_text, 1);
    let c = root.source(c_text, 2);
    let a_event = root.event(&a, a_text);
    let c_event = root.event(&c, c_text);
    let session = RunId::new();
    root.context
        .replace(ContextUpdate {
            operation: RunId::new(),
            session,
            expected: None,
            foreground_generation: 1,
            captured: ContextInstant {
                boot: root.boot,
                monotonic_ms: 1,
                wall: memory_fixture::at(12),
            },
            project: None,
            task: None,
            object: None,
            goal: Some(a_text.into()),
            evidence: vec![a.clone()],
            unknowns: vec![],
            origin: duplicates::CaptureOrigin::Original,
            use_scope: UseScope::LongTerm,
            epochs: epochs(&root.slot),
        })
        .unwrap();
    let old_context = ContextRead {
        session,
        foreground_generation: 1,
        use_scope: UseScope::LongTerm,
        epochs: epochs(&root.slot),
    };
    assert!(root.context.read(&old_context).unwrap().is_some());
    root.memory
        .submit_model(
            root.proposal(&a, a_text),
            "lifecycle-typed-result-fixture",
            memory_fixture::at(12),
        )
        .unwrap();
    root.lexical
        .upsert(root.index_request(&a, "source-a"))
        .unwrap();
    root.lexical
        .upsert(root.index_request(&c, "source-c"))
        .unwrap();
    let gate = root.slot.clone();
    let scanner = PeriodScanner::new(
        root.outcomes.clone(),
        root.memory.clone(),
        Arc::new(move |r| r.epochs == epochs(&gate)),
        Arc::new(|| 1),
    );
    let req = ScanRequest {
        query: QuerySpec {
            schema_version: 1,
            query_id: RunId::new(),
            revision: 1,
            text: "期间工作汇报".into(),
            event_refs: vec![],
            project_hint: None,
            period: Some(TimeRange {
                start: memory_fixture::at(9),
                end: memory_fixture::at(11),
            }),
            known_at: None,
            use_scope: UseScope::LongTerm,
        },
        known_at: memory_fixture::at(20),
        epochs: epochs(&root.slot),
    };
    let start = scanner.begin(req).unwrap();
    let old = scanner
        .next(
            start.scan_id,
            &start.cursor,
            &UseScope::LongTerm,
            &epochs(&root.slot),
            100,
        )
        .unwrap();
    assert_eq!(old.events.len(), 2);
    scanner.serialized_batch(&old).unwrap();
    let late = root.proposal(&a, a_text);
    let late_index = root.index_request(&a, "late-source-a");
    let result = root.delete(&a);
    assert!(result.local_complete, "{:?}", result.pending_modules);
    assert_eq!(result.receipts.len(), 4);
    assert!(root.cancel.load(Ordering::SeqCst));
    assert!(root.context.read(&old_context).unwrap().is_none());
    assert!(
        root.sources
            .raw_bytes(&a.source, &UseScope::LongTerm)
            .is_err()
    );
    assert!(root.sources.resolve(&a, &UseScope::LongTerm).is_err());
    assert!(
        root.memory
            .submit_model(
                late,
                "lifecycle-typed-result-fixture",
                memory_fixture::at(20)
            )
            .is_err()
    );
    assert!(root.lexical.upsert(late_index).is_err());
    assert!(scanner.serialized_batch(&old).is_err());
    assert!(
        root.outcomes
            .event(a_event.id, &UseScope::LongTerm, &epochs(&root.slot))
            .is_err()
    );
    assert!(
        root.outcomes
            .event(c_event.id, &UseScope::LongTerm, &epochs(&root.slot))
            .is_ok()
    );
    assert_eq!(
        root.sources
            .resolve(&c, &UseScope::LongTerm)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(c_text)
    );
    root.assert_marker_gone("PRIVATE_PIPELINE_A_7139");
    println!(
        "LIF_ACTUAL four_adapters=true marker_rows=0 late_model_rejected=true late_index_rejected=true old_scan_rejected=true independent_event_kept=true"
    );
}
#[test]
fn one_hundred_actual_adoption_index_delete_schedules_never_resurrect_removed_content() {
    let dir = tempfile::tempdir().unwrap();
    let root = Arc::new(Root::new(dir.path()));
    let mut pending = vec![];
    let mut adopted = 0;
    let mut indexed = 0;
    let mut seed = 20_261_114u64;
    let mut schedule = (0..100).map(|i| i % 3).collect::<Vec<_>>();
    for i in (1..schedule.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        schedule.swap(i, (seed as usize) % (i + 1));
    }
    let begin = Instant::now();
    for round in 0..100 {
        let mode = schedule[round as usize];
        let text = format!("LIF_RACE_PRIVATE_{round:03} 预算核对截止2026-11-20");
        let r = root.source(&text, round);
        let proposal = root.proposal(&r, &text);
        let req = root.index_request(&r, &format!("race-{round}"));
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let m = root.clone();
        let b = barrier.clone();
        let model = std::thread::spawn(move || {
            b.wait();
            if mode == 0 {
                std::thread::yield_now();
            }
            m.memory
                .submit_model(
                    proposal,
                    "lifecycle-typed-result-fixture",
                    memory_fixture::at(12),
                )
                .is_ok()
        });
        let i = root.clone();
        let b = barrier.clone();
        let index = std::thread::spawn(move || {
            b.wait();
            if mode == 1 {
                std::thread::yield_now();
            }
            i.lexical.upsert(req).is_ok()
        });
        barrier.wait();
        let (p, model_done, index_done) = if mode == 0 {
            let model_done = model.join().unwrap();
            let index_done = index.join().unwrap();
            (root.delete(&r), model_done, index_done)
        } else {
            if mode == 2 {
                std::thread::sleep(std::time::Duration::from_millis((round * 7) % 4));
            }
            let p = root.delete(&r);
            (p, model.join().unwrap(), index.join().unwrap())
        };
        adopted += usize::from(model_done);
        indexed += usize::from(index_done);
        if !p.local_complete {
            pending.push(p.operation_id);
        }
        root.assert_marker_gone(&format!("LIF_RACE_PRIVATE_{round:03}"));
        let rows = root
            .db
            .read_view()
            .query(|db| {
                db.query_row(
                    "SELECT count(*) FROM ret_search_documents WHERE source_key=?1",
                    [r.source.idempotency_key()],
                    |r| r.get::<_, i64>(0),
                )
            })
            .unwrap();
        assert_eq!(rows, 0);
    }
    for id in pending {
        assert!(root.life.resume(id).unwrap().local_complete);
    }
    root.assert_marker_gone("LIF_RACE_PRIVATE_");
    assert!(adopted >= 34 && indexed >= 34);
    println!(
        "LIF_RACES rounds=100 seed=20261114 resurrected=0 accepted_before_deletion={adopted} indexed_before_deletion={indexed} elapsed_ms={:.1} model=typed-output-adoption-replay-not-new-inference",
        begin.elapsed().as_secs_f64() * 1000.
    );
}

#[test]
fn excluded_or_deleted_sources_rebuild_shared_facts_from_live_independent_evidence() {
    for exclude in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let former = "原始评审记录 A，截止 2026-11-20。";
        let independent = "独立复核记录 B，截止 2026-11-20。";
        let a = memory_fixture::source(&root.sources, former, 10, UseScope::LongTerm);
        let b = memory_fixture::source(&root.sources, independent, 10, UseScope::LongTerm);
        let single =
            memory_fixture::proposal(a.clone(), former, "2026-11-20", 10, UseScope::LongTerm);
        let mut shared = single.clone();
        shared.proposal_id = RunId::new();
        shared.candidate.evidence.push(b.clone());
        shared.input_revisions.push(b.source_revision.clone());
        shared.witnesses.push(FieldWitness {
            field: "deadline".into(),
            evidence: b.clone(),
            exact_quote: independent.into(),
            literal_value: Some("2026-11-20".into()),
        });
        let single = root
            .memory
            .confirm_user(single, memory_fixture::at(10))
            .unwrap();
        let shared = root
            .memory
            .confirm_user(shared, memory_fixture::at(10))
            .unwrap();
        let mut query = memory_fixture::query(20, 20, UseScope::LongTerm);
        query.include_unknown = true;
        assert_eq!(root.memory.query(&query).unwrap().len(), 2);

        let result = if exclude {
            root.change_source_lifecycle(
                &a,
                LifecycleSelector::RevokeMemory {
                    sources: vec![a.source.clone()],
                },
            )
        } else {
            root.delete(&a)
        };
        assert!(result.local_complete, "{:?}", result.pending_modules);
        query.known_at.utc =
            query.known_at.utc.max(chrono::Utc::now()) + chrono::Duration::seconds(1);
        let verify = |root: &Root| {
            assert!(!root.life.allows_source(&a.source));
            assert!(root.sources.resolve(&a, &UseScope::LongTerm).is_err());
            assert!(root.sources.resolve(&b, &UseScope::LongTerm).is_ok());
            let encoded_blob: Option<String> = root
                .db
                .read_view()
                .query(|db| {
                    db.query_row(
                        "SELECT blob_json FROM ing_sources WHERE source_key=?1",
                        [a.source.idempotency_key()],
                        |row| row.get(0),
                    )
                })
                .unwrap();
            assert_eq!(encoded_blob.is_some(), exclude);
            let facts = root.memory.query(&query).unwrap();
            assert_eq!(facts.len(), 1, "exclude={exclude}");
            let retained = &facts[0].claim;
            assert_eq!(retained.revision.entity_id, shared.revision.entity_id);
            assert_ne!(retained.revision.entity_id, single.revision.entity_id);
            assert_eq!(retained.revision.number, shared.revision.number + 1);
            assert_eq!(retained.body.fields["deadline"], "2026-11-20");
            assert_eq!(retained.body.evidence, vec![b.clone()]);
            assert!(!retained.body.confirmed_by_user);
            retained.revision.clone()
        };
        let revision = verify(&root);
        drop(root);
        assert_eq!(verify(&Root::new(dir.path())), revision);
        println!(
            "LIF_SHARED_FACT action={} denied_sources=1 withdrawn_unique_facts=1 independent_citations=1 inherited_confirmation=false cold_reopen=true original_blob_retained={exclude}",
            if exclude { "exclude" } else { "delete" }
        );
    }
}

#[test]
fn blocked_actual_cleanup_cannot_delay_read_denial_or_another_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let released = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (sent, entered) = std::sync::mpsc::channel();
    let root = Arc::new(Root::with_pause(
        dir.path(),
        Some(CleanupPause {
            released: released.clone(),
            entered: sent,
        }),
    ));
    let a = root.source("BLOCKED_PRIVATE_SOURCE_A_2103", 1);
    let b = root.source("another independent source B", 2);
    let worker = root.clone();
    let target = a.clone();
    let deleting = std::thread::spawn(move || worker.delete(&target));
    entered
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    // ING has not yet changed its own row or unlinked bytes. The global gate
    // must deny real SourceStore reads immediately after the durable tombstone.
    assert!(
        root.sources
            .current(&a.source, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        root.sources
            .raw_bytes(&a.source, &UseScope::LongTerm)
            .is_err()
    );
    let active=root.db.read_view().query(|db|db.query_row("SELECT json_extract(current_json,'$.lifecycle') FROM ing_sources WHERE source_key=?1",[a.source.idempotency_key()],|r|r.get::<_,String>(0))).unwrap();
    assert_eq!(active, "active");
    assert!(root.delete(&b).local_complete);
    *released.0.lock().unwrap() = true;
    released.1.notify_all();
    let first = deleting.join().unwrap();
    assert!(first.local_complete);
    let raw = root
        .db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT command_json FROM lif_operations WHERE operation_id=?1",
                [first.operation_id.to_string()],
                |r| r.get::<_, String>(0),
            )
        })
        .unwrap();
    let stored: LifecycleCommand = serde_json::from_str(&raw).unwrap();
    assert!(stored.scope.epochs.deletion < root.life.deletion_epoch());
    assert!(root.life.permits_cleanup(&stored));
    let mut forged = stored.clone();
    forged.scope.grant_id = GrantId::new();
    assert!(!root.life.permits_cleanup(&forged));
    forged = stored.clone();
    forged.targets = vec![b.source.clone()];
    assert!(!root.life.permits_cleanup(&forged));
    forged = stored;
    forged.action = LifecycleAction::Export;
    assert!(!root.life.permits_cleanup(&forged));
    root.assert_marker_gone("BLOCKED_PRIVATE_SOURCE_A_2103");
    println!(
        "LIF_BLOCKED actual_ing_adapter=true deny_before_physical=true second_deletion_not_blocked=true"
    );
}

#[test]
fn whole_event_removes_both_actual_canonical_aliases_from_a_controlled_speech_replay() {
    use memoweave_ingestion::{canonical_links::*, duplicates::*};
    let dir = tempfile::tempdir().unwrap();
    let root = Root::new(dir.path());
    // Existing authored Chinese TTS asset, two gain variants representing a
    // controlled device replay. This is not natural dual-microphone quality.
    // On bare CI checkouts where gitignored `design/` is absent, synthesize a
    // deterministic 6s 16kHz mono multi-harmonic modulated waveform in memory.
    let wav_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/ui/prototype-v5/assets/sample-voice.wav");
    let mut pcm = vec![];
    let mut sample_rate: u32 = 16_000;
    let mut channels: u16 = 1;
    if std::env::var_os("MEMOWEAVE_TEST_SYNTH_WAV").is_none() && wav_path.is_file() {
        let wav = std::fs::read(&wav_path).unwrap();
        let mut pos = 12;
        while pos + 8 <= wav.len() {
            let size = u32::from_le_bytes(wav[pos + 4..pos + 8].try_into().unwrap()) as usize;
            let end = pos + 8 + size;
            assert!(end <= wav.len());
            if &wav[pos..pos + 4] == b"fmt " {
                channels = u16::from_le_bytes(wav[pos + 10..pos + 12].try_into().unwrap());
                sample_rate = u32::from_le_bytes(wav[pos + 12..pos + 16].try_into().unwrap());
                assert_eq!(
                    u16::from_le_bytes(wav[pos + 22..pos + 24].try_into().unwrap()),
                    16
                );
            }
            if &wav[pos..pos + 4] == b"data" {
                pcm = wav[pos + 8..end].to_vec();
            }
            pos = end + (size % 2);
        }
    } else {
        let total_samples = sample_rate as usize * 6;
        pcm.reserve(total_samples * 2);
        for i in 0..total_samples {
            let t = i as f64 / sample_rate as f64;
            let env = 0.5 + 0.45 * (2.0 * std::f64::consts::PI * 1.7 * t).sin();
            let sig = 0.55 * (2.0 * std::f64::consts::PI * (220.0 + 45.0 * (2.0 * std::f64::consts::PI * 0.6 * t).sin()) * t).sin()
                + 0.30 * (2.0 * std::f64::consts::PI * 523.25 * t).sin()
                + 0.15 * (2.0 * std::f64::consts::PI * 987.77 * t).sin();
            let sample = (env * sig * 24_000.0).clamp(i16::MIN as f64, i16::MAX as f64) as i16;
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
    }
    assert_eq!(channels, 1);
    assert!(pcm.len() / 2 / sample_rate as usize >= 5);
    let quote = "周五前把灯塔项目阶段情况整理一下，重点讲清需求调整和交付风险，先给我看初稿。客户的最终交付日期还需要确认。";
    let mut refs = vec![];
    for variant in 0..2 {
        let data = if variant == 0 {
            pcm.clone()
        } else {
            pcm.as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| (i16::from_le_bytes([p[0], p[1]]) / 2).to_le_bytes())
                .collect()
        };
        let t = memory_fixture::at(10);
        let no = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        };
        let saved = root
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
                    kind: SourceKind::ImportedAudio,
                    resource: Resource {
                        channel: Channel::ImportedAudio,
                        id: "controlled-speech-replay".into(),
                    },
                    display_name: "编写的TTS语音双端回放；非自然双麦质量".into(),
                    mime_type: "audio/L16".into(),
                    content_sha256: format!("{:x}", Sha256::digest(&data)),
                    content_bytes: data.len() as u64,
                    time: TemporalContext {
                        occurred: OccurrenceTime::Known { at: t.clone() },
                        captured_at: t.clone(),
                        received_at: t.clone(),
                        recorded_at: t,
                        valid: None,
                        monotonic: None,
                    },
                    provenance: None,
                    purpose: ImportPurpose::Background,
                    use_scope: UseScope::LongTerm,
                    availability: SourceAvailability {
                        raw: Availability::Available,
                        transcript: no.clone(),
                        excerpt: no.clone(),
                        image: no,
                    },
                    processing: ProcessingState::Received,
                    lifecycle: SourceLifecycle::Active,
                    epochs: epochs(&root.slot),
                },
                &data,
            )
            .unwrap();
        let unit = DocumentUnit::TranscriptSegment {
            segment_zero_based: 0,
        };
        let samples = (data.len() / 2) as u64;
        let parsed = root
            .sources
            .publish_representation(
                &saved.source,
                &saved.revision,
                RepresentationView {
                    source: saved.source.clone(),
                    revision: saved.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: unit.clone(),
                        text: quote.into(),
                        audio_range: Some(EvidenceLocator::Audio {
                            start_sample: 0,
                            end_sample: samples,
                            sample_rate,
                            channel: 0,
                        }),
                    }],
                    gaps: vec![],
                    audio_layout: Some(AudioLayout {
                        samples_per_channel: samples,
                        sample_rate,
                        channels: 1,
                    }),
                    image_layout: None,
                    extensions: vec![],
                },
                false,
            )
            .unwrap();
        refs.push(EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit,
                start_char: 0,
                end_char: quote.chars().count() as u32,
            },
        });
    }
    let links = CanonicalLinks::new(
        root.db.module_writer("ING").unwrap(),
        root.db.read_view(),
        root.sources.clone(),
        DuplicateDetector::new(root.sources.clone(), Arc::new(|_| true)),
        Arc::new(|_| true),
    );
    links
        .apply(CanonicalOperation {
            operation: RunId::new(),
            processing_epochs: epochs(&root.slot),
            use_scope: UseScope::LongTerm,
            action: CanonicalAction::AutoLink {
                probe: DuplicateProbe {
                    operation: JobId::new(),
                    left: refs[0].clone(),
                    right: refs[1].clone(),
                    left_origin: CaptureOrigin::Original,
                    right_origin: CaptureOrigin::Original,
                    use_scope: UseScope::LongTerm,
                },
            },
        })
        .unwrap();
    let event = root.event(&refs[0], quote);
    let sources = refs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let id = root.sources.lifecycle_identity(&r.source).unwrap();
            SourceMembership {
                source: r.source.clone(),
                use_scope: Some(id.use_scope),
                canonical_group: id.canonical_group,
                event_ids: if i == 0 { vec![event.id] } else { vec![] },
            }
        })
        .collect();
    let inventory = ScopeInventory {
        revision: root.db.memory_seq().unwrap(),
        epochs: epochs(&root.slot),
        sources,
        copies: vec![],
    };
    let p = inventory
        .preview(
            RunId::new(),
            LifecycleSelector::ForgetEvent { event_id: event.id },
        )
        .unwrap();
    assert_eq!(p.targets.len(), 2);
    let approval = AccessScope {
        grant_id: GrantId::new(),
        epochs: p.epochs.clone(),
        allowed_sources: p.targets.clone(),
        purpose: "explicit-controlled-event-deletion".into(),
    };
    assert!(
        root.life
            .begin(&inventory, &p, &approval)
            .unwrap()
            .local_complete
    );
    for r in &refs {
        assert!(root.sources.resolve(r, &UseScope::LongTerm).is_err());
        assert!(
            root.sources
                .raw_bytes(&r.source, &UseScope::LongTerm)
                .is_err()
        );
    }
    assert!(
        !root
            .life
            .allows_canonical_group(&inventory.sources[0].canonical_group)
    );
    root.assert_marker_gone("周五前把灯塔");
    println!(
        "LIF_CANONICAL actual_link_adapter=true controlled_speech_aliases=2 both_removed=true natural_dual_mic_quality_claim=false"
    );
}

struct HeldModelResponse<'a> {
    inner: &'a JobBoundLocalProvider,
    observed: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
    attempts: AtomicUsize,
}

impl ModelProvider for HeldModelResponse<'_> {
    fn capability(&self) -> Capability {
        self.inner.capability()
    }

    fn model_identity(&self) -> &str {
        self.inner.model_identity()
    }

    fn infer(&self, request: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        let result = self.inner.infer(request)?;
        self.observed
            .send(())
            .map_err(|_| InferenceError::Cancelled)?;
        self.release
            .lock()
            .map_err(|_| InferenceError::Cancelled)?
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| InferenceError::Cancelled)?;
        Ok(result)
    }
}

#[test]
#[ignore = "requires acquired public corpus and actual local AppContainer BGE"]
fn actual_local_bge_vectors_are_physically_removed_and_affected_generation_is_retired() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = tempfile::tempdir().unwrap();
    let release_cleanup = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (entered, cleanup_paused) = mpsc::channel();
    let root = Root::with_pause(
        dir.path(),
        Some(CleanupPause {
            released: release_cleanup.clone(),
            entered,
        }),
    );
    let input: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/retrieval/semantic-public-input.json")).unwrap(),
    )
    .unwrap();
    let d = &input["documents"][0];
    let bytes = std::fs::read(workspace.join(d["relative_path"].as_str().unwrap())).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        d["sha256"].as_str().unwrap()
    );
    let public = std::str::from_utf8(&bytes)
        .unwrap()
        .chars()
        .take(220)
        .collect::<String>();
    let a = root.source(&format!("PRIVATE_VECTOR_A_6142 {public}"), 1);
    let independent = format!("独立来源C {public}");
    let c = root.source(&independent, 2);
    let cfg = std::fs::read_to_string(workspace.join(".venv/pyvenv.cfg")).unwrap();
    let python =
        std::path::PathBuf::from(cfg.lines().find_map(|l| l.strip_prefix("home = ")).unwrap())
            .join("python.exe");
    let local =
        Arc::new(LocalProvider::open(config_for_install(&workspace, python, "embedding")).unwrap());
    let space = VectorSpace::from_manifest(local.manifest()).unwrap();
    let documents = [
        GenerationDocument {
            key: "real-a".into(),
            reference: a.clone(),
            project: None,
        },
        GenerationDocument {
            key: "real-c".into(),
            reference: c.clone(),
            project: None,
        },
    ];
    let plan = |docs: &[GenerationDocument]| GenerationPlan {
        generation: RunId::new(),
        space: space.clone(),
        expected_documents: docs.len() as u64,
        expected_manifest_sha256: generation_manifest(docs).unwrap(),
        use_scope: UseScope::LongTerm,
        processing_epochs: epochs(&root.slot),
    };
    let request = |plan: &GenerationPlan, document: &GenerationDocument| SemanticIndexRequest {
        operation: JobId::new(),
        generation: plan.generation,
        document: document.clone(),
        use_scope: UseScope::LongTerm,
        processing_epochs: plan.processing_epochs.clone(),
    };
    let bind = |request: &SemanticIndexRequest| {
        let sources = root.sources.clone();
        let slot = root.slot.clone();
        JobBoundLocalProvider::new(
            local.clone(),
            ModelJobPermit {
                job: request.operation,
                epochs: request.processing_epochs.clone(),
                use_scope: request.use_scope.clone(),
                inputs: vec![BoundModelInput {
                    source: request.document.reference.source.clone(),
                    revision: request.document.reference.source_revision.clone(),
                }],
            },
            Arc::new(AtomicBool::new(false)),
            Arc::new(move |p| {
                p.epochs == epochs(&slot)
                    && p.inputs.iter().all(|i| {
                        sources
                            .current(&i.source, &p.use_scope)
                            .is_ok_and(|r| r.revision == i.revision)
                    })
            }),
        )
        .unwrap()
    };
    let activate = |docs: &[GenerationDocument]| {
        let plan = plan(docs);
        root.semantic.begin(plan.clone()).unwrap();
        for document in docs {
            let job = request(&plan, document);
            root.semantic.upsert(&job, &bind(&job)).unwrap();
        }
        root.semantic
            .activate(plan.generation, &UseScope::LongTerm)
            .unwrap();
    };
    let rebuild_start = Instant::now();
    for round in 0..2 {
        activate(&documents);
        if round == 0 {
            let c = LifecycleCommand {
                operation_id: RunId::new(),
                action: LifecycleAction::Reindex,
                scope: AccessScope {
                    grant_id: GrantId::new(),
                    epochs: epochs(&root.slot),
                    allowed_sources: vec![a.source.clone()],
                    purpose: "actual-local-bge-reassessment".into(),
                },
                targets: vec![a.source.clone()],
                artifacts: LifecycleArtifacts::AllArtifacts,
            };
            let port = RetrievalLifecycle::new(root.lexical.clone(), root.semantic.clone())
                .with_authority(Arc::new(|_| true));
            let start = Instant::now();
            assert!(port.apply(&c).unwrap().complete);
            println!(
                "RET_BGE_REASSESS cleanup_ms={} actual_appcontainer=true controlled_authority=true source_preserved={} inactive_generation={}",
                start.elapsed().as_secs_f64() * 1000.,
                root.sources.resolve(&a, &UseScope::LongTerm).is_ok(),
                root.semantic.active(&UseScope::LongTerm).is_err()
            );
            assert!(root.sources.resolve(&a, &UseScope::LongTerm).is_ok());
            assert!(root.semantic.active(&UseScope::LongTerm).is_err());
        }
    }
    println!(
        "RET_BGE_REBUILD two_generations_ms={} actual_embedding_jobs=4",
        rebuild_start.elapsed().as_secs_f64() * 1000.
    );
    let make_query = |root: &Root| SemanticQuery {
        operation_use_scope: None,
        input_use_scope: None,
        query: QuerySpec {
            schema_version: 1,
            query_id: RunId::new(),
            revision: 1,
            text: independent.clone(),
            event_refs: vec![],
            project_hint: None,
            period: None,
            known_at: None,
            use_scope: UseScope::LongTerm,
        },
        query_source: c.clone(),
        processing_epochs: epochs(&root.slot),
        limit: 10,
        ephemeral_query: false,
    };
    let hot = make_query(&root);
    for _ in 0..2 {
        let visible = root.semantic.search(&hot, local.as_ref()).unwrap();
        assert!(
            visible
                .hits
                .iter()
                .any(|hit| hit.reference.source == a.source)
        );
        assert!(
            visible
                .hits
                .iter()
                .any(|hit| hit.reference.source == c.source)
        );
    }
    let pending = plan(&documents[..1]);
    root.semantic.begin(pending.clone()).unwrap();
    let late = request(&pending, &documents[0]);
    let queued = request(&pending, &documents[0]);
    let provider = bind(&late);
    let (observed, model_returned) = mpsc::channel();
    let (release_model, model_can_publish) = mpsc::channel();
    let held = HeldModelResponse {
        inner: &provider,
        observed,
        release: Mutex::new(model_can_publish),
        attempts: AtomicUsize::new(0),
    };
    std::thread::scope(|threads| {
        let inference = threads.spawn(|| root.semantic.upsert(&late, &held));
        model_returned
            .recv_timeout(Duration::from_secs(15))
            .unwrap();
        let deleting = threads.spawn(|| root.delete(&a));
        cleanup_paused
            .recv_timeout(Duration::from_secs(15))
            .unwrap();
        assert!(root.semantic.search(&hot, local.as_ref()).is_err());
        if let Ok(current) = root.semantic.search(&make_query(&root), local.as_ref()) {
            assert!(
                current
                    .hits
                    .iter()
                    .all(|hit| hit.reference.source != a.source)
            );
        }
        release_model.send(()).unwrap();
        assert!(inference.join().unwrap().is_err());
        assert!(root.semantic.upsert(&queued, &held).is_err());
        assert_eq!(held.attempts.load(Ordering::Relaxed), 1);
        *release_cleanup.0.lock().unwrap() = true;
        release_cleanup.1.notify_all();
        assert!(deleting.join().unwrap().local_complete);
    });
    let a_rows = root
        .db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT count(*) FROM ret_embeddings WHERE document_key='real-a'",
                [],
                |r| r.get::<_, i64>(0),
            )
        })
        .unwrap();
    let c_rows = root
        .db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT count(*) FROM ret_embeddings WHERE document_key='real-c'",
                [],
                |r| r.get::<_, i64>(0),
            )
        })
        .unwrap();
    assert_eq!(a_rows, 0);
    assert!(c_rows > 0);
    assert!(root.semantic.active(&UseScope::LongTerm).is_err());
    activate(&documents[1..]);
    drop(root);
    let cold = Root::new(dir.path());
    let visible = cold
        .semantic
        .search(&make_query(&cold), local.as_ref())
        .unwrap();
    assert!(!visible.hits.is_empty());
    assert!(
        visible
            .hits
            .iter()
            .all(|hit| hit.reference.source == c.source)
    );
    println!(
        "LIF_BGE actual_appcontainer=true cached_query_revoked_before_physical=true held_model_result_dropped=true queued_model_calls=0 removed_source_vectors=0 independent_vectors={c_rows} rebuilt_independent_generation_cold_verified=true"
    );
}
